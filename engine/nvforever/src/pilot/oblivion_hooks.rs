//! TES4 assisted-only bridge to the private Pilot, Walk and Hands types.
use super::*;
use nvf_oblivion::pilot::rev2::{self, Decision, Objective, Reason};

pub(super) fn walk(
    p: &mut Pilot,
    w: &mut Walk,
    h: &mut Hands,
    hard: Option<&str>,
) -> Option<Walked> {
    if !p.supervisor.rev2_enabled() || !nvf_assets::data::oblivion_game() {
        return None;
    }
    let here = h.here();
    w.logical_leg = w.logical_leg.max(p.supervisor.active_leg(p.i));
    p.supervisor.sync_leg(p.i, w.logical_leg);
    let base_eligible = w.door_since.is_none()
        && w.travel_since.is_none()
        && rev2::owns_walk_clock(
            w.errand.is_some(),
            w.side.is_some(),
            w.step.is_some(),
            w.exit_to_world.is_some(),
        )
        && w.opening_wait.is_none()
        && w.owner_wait.is_none()
        && w.enable_wait.is_none()
        && !w.contact.entered
        && w.portal_queue.waiting_link().is_none()
        && !h.in_menu
        && !h.locks.movement
        && !h.locks.looking
        && p.errand.is_none()
        && p.defend.is_none();
    let eligible = if hard.is_some() {
        base_eligible
    } else {
        base_eligible
            && w.scene_last.is_none_or(|last| p.now - last >= SCENE_GAP)
            && w.follower
                .as_ref()
                .is_none_or(|f| f.space() == Some(here.space) && !f.holding)
    };
    if !eligible {
        return None;
    }
    let why = if hard.is_some() {
        Reason::Hard
    } else {
        p.supervisor.rev2_reason(
            p.i,
            w.logical_leg,
            here,
            w.goal,
            w.follower.is_some(),
            eligible,
        )?
    };
    let objective = Objective {
        here,
        goal: w.goal,
        target: w.target,
        trigger: w.contact.target,
        grid: h.nav.and_then(|n| n.pathgrids.as_ref()),
        graph: h.nav.map(|n| n.graph.as_ref()),
        follower: w.follower.as_ref(),
        queued: w.portal_queue.next_step(),
        refused: &w.tried,
    };
    let result = relocate(
        p,
        h,
        objective,
        w.logical_leg,
        why,
        hard.unwrap_or(why.description()),
    );
    match result {
        Ok(false) => None,
        Ok(true) if !p.supervisor.has_unresolved_receipt() => Some(Walked::Going),
        Ok(true) => {
            w.follower = None;
            w.terrain = default();
            w.door_search.reset();
            w.portal_queue.clear();
            w.traversal = default();
            w.recovery = None;
            w.gap_recovery.reset();
            w.dodge = None;
            w.snapped = None;
            w.stuck_at = None;
            w.seen = (p.now, h.feet());
            Some(Walked::Going)
        }
        Err(e) => p.supervisor.walk_refusal(hard, why, e).map(Walked::No),
    }
}

fn relocate(
    p: &mut Pilot,
    h: &mut Hands,
    obj: Objective<'_>,
    leg: usize,
    why: Reason,
    cause: &str,
) -> Result<bool, String> {
    let here = obj.here;
    let start_rev = geom_revision(h.phys);
    let decision = p.supervisor.plan_live(
        p.i,
        leg,
        why,
        cause,
        &obj,
        h.script.rt.as_mut().ok_or("missing runtime")?,
        h.sim,
        h.world.index,
        h.phys,
    )?;
    let proposal = match decision {
        Decision::Walk => return Ok(false),
        Decision::Refuse(e) => return Err(e),
        Decision::Loading => {
            (h.intent.forward, h.intent.right, h.intent.jump) = (0., 0., false);
            return Ok(true);
        }
        Decision::Place(proposal) => proposal,
    };
    let rev = geom_revision(h.phys);
    let safety = build_safety_context(
        p,
        h,
        proposal.boundary.target,
        here,
        &proposal.witness(start_rev, rev),
        false,
    );
    let hp = h.game(|g| g.health_now_and_full(FormId::PLAYER_REF).0 as f32);
    let op = p.ops.get(p.i).map_or("", String::as_str);
    let intent = p.supervisor.authorize_destination(
        p.i,
        leg,
        op,
        p.now - p.step_from,
        here,
        &proposal,
        rev,
        hp,
        &safety,
    )?;
    (h.intent.forward, h.intent.right, h.intent.jump) = (0., 0., false);
    h.control.trigger = false;
    h.put_audited(proposal.at, &intent);
    (h.player.heading, h.player.pitch) = nvf_play::player::safe::aim(h.player.eye(), proposal.face);
    p.aim_view = None;
    p.picker_frame = None;
    p.across = None;
    p.near_since = None;
    info!(
        "pilot: revision 2 {:?} step {} leg {} receipt {}",
        intent.kind, p.i, leg, intent.id
    );
    Ok(true)
}

pub(super) fn retry_pick(p: &mut Pilot, h: &mut Hands, a: &mut Aim, miss: &AimMiss) -> bool {
    if !p.supervisor.rev2_enabled()
        || !nvf_assets::data::oblivion_game()
        || !p.strict_target
        || a.seated
        || p.picker_frame.is_none()
        || matches!(miss, AimMiss::StaleView)
    {
        return false;
    }
    let Some(view) = p.aim_view else { return false };
    let current = h.target.0.as_ref();
    let observed = PickView::check(
        Some(view),
        h.phys,
        current,
        current.map_or(a.target.0, |t| t.form_id),
        h.player.eye(),
        h.player.look_dir(),
        h.control.crosshair.as_ref(),
        |id| nvf_play::activate::is_interactive_ref(h.sim, h.world.index, id),
    );
    if matches!(observed, Err(AimMiss::StaleView)) {
        return false;
    }
    let here = h.here();
    let objective = Objective {
        here,
        goal: here,
        target: Some(a.target),
        trigger: None,
        grid: h.nav.and_then(|n| n.pathgrids.as_ref()),
        graph: h.nav.map(|n| n.graph.as_ref()),
        follower: None,
        queued: None,
        refused: &[],
    };
    let leg = p.supervisor.active_leg(p.i);
    match relocate(
        p,
        h,
        objective,
        leg,
        Reason::Aim,
        &format!("fresh pick miss: {miss:?}"),
    ) {
        Ok(true) => {
            let initial_actor = a.initial_actor;
            *a = Aim::begin(a.target, p.now, false);
            a.initial_actor = initial_actor;
            true
        }
        Err(detail) => {
            p.supervisor.record_refusal(
                p.i,
                leg,
                "aim",
                nvf_oblivion::pilot::RefusalReason::UnsupportedOrUnsafeLanding,
                detail,
            );
            false
        }
        Ok(false) => false,
    }
}

fn defense_protects_actor(p: &Pilot, h: &mut Hands, id: FormId) -> bool {
    if p.given_up.contains(&id) || h.game(|g| fleeing(g, id)).unwrap_or(false) {
        return true;
    }
    let later: Vec<&str> = p
        .actions
        .iter()
        .skip(p.i)
        .filter_map(|a| match a {
            Action::Talk { actor, .. } => Some(actor.as_str()),
            Action::SayInfo { speaker: Some(s), .. } => Some(s.as_str()),
            Action::Hit {
                target,
                weapon: Some(_),
                ..
            } => Some(target.as_str()),
            _ => None,
        })
        .collect();
    h.game(|g| later.iter().any(|n| runner::resolve(g, n).ok() == Some(id)))
        .unwrap_or(false)
}

/// Strictly TES4-gated self-defense retargeting when a hostile non-protected
/// melee attacker intercepts the player's strike line.
pub(super) fn retarget_melee_interceptor(
    p: &Pilot,
    h: &mut Hands,
    f: &mut Fight,
    w: &mut Walk,
    defending: bool,
    id: FormId,
) -> bool {
    if !nvf_assets::data::oblivion_game() || !defending || defense_protects_actor(p, h, id) {
        return false;
    }
    let hostile = h
        .game(|g| g.awareness.state(id) == fnv_game::awareness::State::Combat)
        .unwrap_or(false);
    let dead = h.game(|g| g.is_dead(id)).unwrap_or(true);
    let immune = h.game(|g| g.is_immune(id)).unwrap_or(true);
    if !nvf_oblivion::oblivion_combat::melee_intercept_retarget(defending, hostile, dead, immune) {
        return false;
    }
    f.target = id;
    f.shooting = None;
    f.blocked = None;
    f.in_the_way = None;
    f.health = None;
    f.near = false;
    w.target = Some(id);
    w.follower = None;
    if let Some((Some(cell), pos)) = h.game(|g| where_is(g, id)).flatten() {
        if let Some(space) = crate::nav::space_of_cell(h.world, cell.0) {
            w.goal = Place { space, pos };
        }
    }
    true
}

/// Strictly TES4-gated melee swing cadence synchronization. Returns `true` when
/// TES4 melee input drove `h.control.trigger`, or `false` to preserve FNV/ranged.
pub(super) fn drive_melee_trigger(p: &Pilot, h: &mut Hands, since: f64) -> bool {
    if !nvf_assets::data::oblivion_game() {
        return false;
    }
    if let Some(view) = h
        .melee
        .as_ref()
        .filter(|m| m.state.active_weapon_kind().is_melee())
    {
        h.control.weapon_out = true;
        h.control.trigger = view.state.pilot_melee_trigger();
        return true;
    }
    if matches!(p.actions.get(p.i), Some(Action::Attack { .. })) {
        nvf_oblivion::pilot::melee_input(h.control, p.now - since);
        return true;
    }
    false
}

/// Strictly TES4-gated physical lateral sidestep around a live actor occluding
/// the crosshair target. Returns `None` when not applicable, `Some(true)` when
/// a retry step was armed, or `Some(false)` when applicable but no clear view
/// step exists.
pub(super) fn actor_blocked_aim_retry(
    p: &Pilot,
    a: &mut Aim,
    h: &mut Hands,
    target: FormId,
    door: bool,
    miss: &AimMiss,
) -> Option<bool> {
    if !nvf_assets::data::oblivion_game()
        || !h.sim.forms.is_tes4
        || a.seated
        || a.retried
        || h.locks.movement
        || !matches!(*miss, AimMiss::DifferentRef { id, .. } if h.sim.is_actor(id))
    {
        return None;
    }
    let here = h.here();
    let allow_door_behind = nvf_play::activate::is_door_ref(h.sim, target.0);
    let step = h.nav.and_then(|nav| nav.pathgrids.as_ref()).and_then(|grid| {
        nvf_oblivion::pilot::DoorSearch::actor_blocked_view_step(
            h.phys,
            grid,
            here,
            target,
            h.player.eye(),
            h.control.crosshair.as_ref(),
            allow_door_behind,
            |r| nvf_play::activate::is_interactive_ref(h.sim, h.world.index, r),
        )
        .or_else(|| {
            (!door && a.points.is_some())
                .then(|| {
                    nvf_oblivion::pilot::object_view_step(
                        h.phys,
                        grid,
                        here,
                        target,
                        h.player.eye(),
                        h.control.crosshair.as_ref(),
                    )
                })
                .flatten()
        })
    });
    let Some(at) = step else {
        return Some(false);
    };
    a.retried = true;
    a.retry = Some((at, p.now + 2.0));
    a.window.reset();
    Some(true)
}
