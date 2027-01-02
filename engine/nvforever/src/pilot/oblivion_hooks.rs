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
    let world = h.world;
    let target_space = h
        .game(|g| {
            where_is(g, a.target)
                .and_then(|(cell, _)| crate::nav::space_of_cell(world, cell?.0))
        })
        .flatten();
    if !nvf_oblivion::pilot::assisted_interact::retry_pick_allowed_in_space(
        here.space,
        target_space,
    ) {
        return false;
    }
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

/// Strictly assisted Oblivion cross-space actor reapproach check from `Phase::Aim`.
pub(super) fn allow_cross_space_aim_reapproach(
    p: &mut Pilot,
    here_space: Space,
    live_space: Space,
) -> bool {
    let assisted = nvf_assets::data::oblivion_game()
        && p.supervisor.rev2_enabled()
        && p.supervisor.is_active();
    p.assisted_interact
        .allow_cross_space_aim_reapproach(assisted, here_space, live_space)
}

/// Strictly assisted Oblivion hook: opens or lockpicks a freshly confirmed,
/// reachable, closed non-load door occluding a live interaction target.
pub(super) fn try_open_occluding_door(
    p: &mut Pilot,
    h: &mut Hands,
    target: FormId,
    miss: &AimMiss,
) -> bool {
    use nvf_oblivion::pilot::assisted_interact::{
        plan_occluding_non_load_door, OccluderAttemptOutcome, OccluderDoorPlan,
    };
    let assisted = nvf_assets::data::oblivion_game()
        && p.supervisor.rev2_enabled()
        && p.supervisor.is_active();
    let Some(action) = p.actions.get(p.i) else {
        return false;
    };
    let Some((plan, was_locked)) = h
        .game(|g| {
            let plan = plan_occluding_non_load_door(
                &p.assisted_interact,
                assisted,
                action,
                target,
                miss,
                g,
            )?;
            let was_locked = g.world.lock_of(plan.door()).is_some_and(|l| l.locked);
            Some((plan, was_locked))
        })
        .flatten()
    else {
        return false;
    };
    let occluder = plan.door();
    if PickView::check(
        p.aim_view,
        h.phys,
        h.target.0.as_ref(),
        occluder.0,
        h.player.eye(),
        h.player.look_dir(),
        h.control.crosshair.as_ref(),
        |id| nvf_play::activate::is_interactive_ref(h.sim, h.world.index, id),
    )
    .is_err()
    {
        return false;
    }
    let done = h.activate(occluder);
    let (is_locked_now, is_open_now) = h
        .game(|g| {
            let locked = g.world.lock_of(occluder).is_some_and(|l| l.locked);
            let open = g.world.peek(occluder).is_some_and(|s| s.open);
            (locked, open)
        })
        .unwrap_or((was_locked, false));
    match p.assisted_interact.record_occluder_door_attempt(
        plan,
        was_locked,
        is_locked_now,
        is_open_now,
        done.as_ref(),
        p.now,
    ) {
        OccluderAttemptOutcome::WaitOpen => {
            info!(
                "pilot: step {}: opened occluder {:08X} for {:08X}",
                p.i, occluder.0, target.0
            );
            true
        }
        OccluderAttemptOutcome::RetryOpenAfterUnlock => {
            info!(
                "pilot: step {}: unlocked occluder {:08X}; retrying open for {:08X}",
                p.i, occluder.0, target.0
            );
            true
        }
        OccluderAttemptOutcome::PickLockStarted => {
            let started = matches!(plan, OccluderDoorPlan::PickAndOpen(_))
                && matches!(
                    done.as_ref(),
                    Some(Ok(by))
                        if h.game(|g| p.menu_progress.begin_occluder_lockpick(g, occluder, by))
                            == Some(true)
                );
            if started {
                info!(
                    "pilot: step {}: picking locked occluder {:08X} for {:08X}",
                    p.i, occluder.0, target.0
                );
                true
            } else {
                p.assisted_interact
                    .finish_occluder_lockpick(occluder, false, p.now);
                false
            }
        }
        OccluderAttemptOutcome::Failed => {
            warn!(
                "pilot: step {}: occluder {:08X} did not open ({})",
                p.i,
                occluder.0,
                outcome(done.as_ref())
            );
            false
        }
    }
}

/// Whether TES4 lockpick occluder / close-menus progress keeps `PlayState::Menu`
/// owned by the pilot's scripted menu driver.
pub(super) fn tes4_lockpick_menu_owned(
    p: &Pilot,
    oblivion: bool,
    picking: Option<&nvf_play::lockpick::LockpickScreen>,
) -> bool {
    oblivion
        && (p.menu_progress.owns_occluder_lockpick().is_some()
            || p.menu_progress.owns_lockpick_close()
            || p.actions
                .get(p.i)
                .is_some_and(|a| nvf_oblivion::pilot::MenuProgress::close_lockpick_input(a, picking)))
}

/// Strictly TES4-gated live menu / occluder lockpick / `CloseMenus` lockpick /
/// `UseItem` drink driver invoked from `drive()`. Returns `true` when this
/// frame's step was handled by the menu driver.
pub(super) fn dispatch_tes4_menu_step(
    p: &mut Pilot,
    commands: &mut Commands,
    state: PlayState,
    oblivion: bool,
    overlay: Option<&nvf_oblivion::oblivion_menu::live_submenus::OblivionSubmenuOverlay>,
    picking: Option<&nvf_play::lockpick::LockpickScreen>,
) -> bool {
    let occluder_lock = oblivion
        .then(|| p.menu_progress.owns_occluder_lockpick())
        .flatten();
    let active = (oblivion && p.supervisor.is_active() && p.menu_progress.owns_transit_activation())
        || occluder_lock.is_some()
        || nvf_oblivion::pilot::menu_input_for_policy(
            &p.actions[p.i],
            oblivion,
            p.supervisor.is_active(),
        )
        || (state == PlayState::Dialogue
            && oblivion
            && nvf_oblivion::pilot::close_barter_input(&p.actions[p.i], overlay))
        || (oblivion
            && (p.menu_progress.owns_lockpick_close()
                || (state == PlayState::Menu
                    && nvf_oblivion::pilot::MenuProgress::close_lockpick_input(
                        &p.actions[p.i],
                        picking,
                    ))));
    if !active {
        return false;
    }
    if !oblivion || p.now - p.step_from > STEP_SECS {
        if let nvf_oblivion::pilot::MenuProgress::BuyingSpell { actor, .. } = p.menu_progress {
            commands.queue(move |world: &mut World| {
                nvf_oblivion::pilot::MenuProgress::close_spell_service(world, actor);
            });
        }
        if let Some(door) = occluder_lock {
            p.menu_progress = nvf_oblivion::pilot::MenuProgress::Ready;
            p.assisted_interact
                .finish_occluder_lockpick(door, false, p.now);
        } else if matches!(p.actions[p.i], Action::Consume { .. }) || p.menu_progress.is_drinking() {
            p.finish_drink(Err("drink input timed out".into()));
        } else {
            p.next(Some("live Oblivion menu unavailable or timed out".into()));
        }
        return true;
    }
    let stamp = (p.chains_done, p.i);
    commands.queue(move |world: &mut World| {
        world.resource_scope(|world, mut pilot: Mut<Pilot>| {
            let p = &mut *pilot;
            if !p.accepts(stamp) {
                return;
            }
            let occluder_door = p.menu_progress.owns_occluder_lockpick();
            if let Some(result) =
                nvf_oblivion::pilot::drive_menu(world, &p.actions[p.i], &mut p.menu_progress)
            {
                if let Some(door) = occluder_door {
                    p.menu_progress = nvf_oblivion::pilot::MenuProgress::Ready;
                    p.assisted_interact
                        .finish_occluder_lockpick(door, result.is_ok(), p.now);
                    if let Err(e) = result {
                        warn!(
                            "pilot: step {}: occluder {:08X} lockpick failed: {e}",
                            p.i, door.0
                        );
                    } else {
                        info!(
                            "pilot: step {}: picked occluder {:08X}; waiting to open",
                            p.i, door.0
                        );
                    }
                } else if matches!(p.actions[p.i], Action::Consume { .. })
                    || p.menu_progress.is_drinking()
                {
                    let outcome = result.and_then(|_| {
                        p.menu_progress
                            .drink_result()
                            .unwrap_or_else(|| Err("missing drink receipt".into()))
                    });
                    p.finish_drink(outcome);
                } else {
                    p.next(result.err());
                }
            }
        });
    });
    true
}
