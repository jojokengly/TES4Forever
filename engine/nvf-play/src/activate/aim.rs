//! Bounded input hints. Only the normal activation picker can confirm a target.
use super::*;

/// Eligibility for bounded aim hints, not permission to interact.
pub fn assisted_target(sim: &SimState, id: u32) -> bool {
    sim.forms.is_tes4
        && (sim.is_actor(id)
            || sim.base_of(id).is_some_and(|base| {
                sim.forms.sig(base) == Some(*b"ACTI")
                    || sim
                        .forms
                        .get(base)
                        .is_some_and(|b| matches!(b.data, BaseData::Item(_) | BaseData::Container(_)))
            }))
}

/// Hold Talk only while the same ordinary seat is entering. The caller
/// opts in for Hybrid and retires this state with the current action.
#[derive(Default)]
pub struct SeatEntryWait(Option<(FormId, f64)>);

impl SeatEntryWait {
    pub fn pending(&mut self, sim: &SimState, script: &crate::script::ScriptState,
        now: f64, intent: &mut crate::player::MoveIntent) -> Result<bool, &'static str> {
        use fnv_actor::furniture::{is_bed, is_work_spot, state};
        let seat = script.rt.as_ref().and_then(|rt| rt.game.furniture_use(FormId::PLAYER_REF))
            .filter(|s| sim.forms.is_tes4 && !is_bed(s.marker_id) && !is_work_spot(s.marker_id)
                && sim.world.present(s.reference));
        if self.0.is_none() && !seat.is_some_and(|s| s.state == state::GETTING_ON) {
            return Ok(false);
        }
        (intent.forward, intent.right, intent.jump) = (0., 0., false);
        let seat = seat.ok_or("seat entry cancelled")?;
        let (reference, since) = *self.0.get_or_insert((seat.reference, now));
        if reference != seat.reference || !matches!(seat.state, state::GETTING_ON | state::ON) {
            return Err("seat entry changed");
        }
        if seat.state == state::ON {
            self.0 = None;
            Ok(false)
        } else if now - since >= 10. {
            Err("seat entry timed out")
        } else {
            Ok(true)
        }
    }
}

/// Try the current seated view before generating walking input. This
/// changes only the order of pilot actions. The picker still owns reach.
pub fn seated_turn(
    sim: &SimState,
    script: &crate::script::ScriptState,
    step: &fnv_game::runner::Action,
    target: FormId,
    intent: &mut crate::player::MoveIntent,
) -> bool {
    use fnv_actor::furniture::{is_bed, is_work_spot, state};
    use fnv_game::runner::Action as Step;
    if !sim.forms.is_tes4 || !matches!(step, Step::Talk { .. } | Step::PlayerActivate { .. }) {
        return false;
    }
    let Some(seat) = script.rt.as_ref().and_then(|rt| rt.game.furniture_use(FormId::PLAYER_REF)) else {
        return false;
    };
    if seat.state != state::ON || is_bed(seat.marker_id) || is_work_spot(seat.marker_id)
        || !sim.world.present(seat.reference) || !sim.world.present(target)
        || !(sim.is_actor(target.0) || sim.base_of(target.0).and_then(|id| sim.forms.sig(id)) == Some(*b"ACTI"))
    {
        return false;
    }
    // Even a single frame of movement requests an exit from furniture.
    (intent.forward, intent.right, intent.jump) = (0., 0., false);
    true
}

fn owns_hit(owner: Owner, id: u32) -> bool {
    matches!(owner, Owner::Ref { form_id, .. } | Owner::Actor { form_id, .. } if form_id == id)
}

pub fn samples(
    phys: &mut PhysState,
    visuals: Option<&crate::PickVisuals>,
    id: u32,
    eye: [f32; 3],
    cross: Option<&crate::control::Crosshair>,
) -> Vec<[f32; 3]> {
    let mut out = Vec::new();
    let mut filter = Filter::default();
    filter.exclude_layers.insert(layers::TRIGGER);
    filter.exclude_layers.insert(layers::INVISIBLE_WALL);
    let bounds = phys.world.ref_collision_box(id);
    // The logical origin and bind pose need not follow a seated actor or
    // a falling body. Probe the current, widest/heaviest parts first.
    let mut parts = phys.world.ragdoll_body_centers(id);
    if parts.is_empty() {
        parts = phys.world.actor_part_centers(id);
        if parts.is_empty() {
            parts.extend(phys.world.actor_aim_point(id));
        }
    }
    let mut probe = |point: [f32; 3], visual: bool| {
        if out.len() >= 12 {
            return;
        }
        let d = Vec3::from(point) - Vec3::from(eye);
        let len = d.length();
        if !len.is_finite() || len < 0.01 {
            return;
        }
        // A shoulder camera cannot put a point inside its lateral offset
        // on the centre ray. Try the outer face, then a different stance.
        if cross.is_some_and(|c| (point[0] - c.pivot[0]).hypot(point[1] - c.pivot[1]) < c.shoulder[0].abs()) {
            return;
        }
        let visible = match phys.ray(eye, (d / len).to_array(), len.min(REACH), filter.clone()) {
            Some(hit) => owns_hit(hit.owner, id),
            None => visual && len <= REACH,
        };
        if !visible || out.contains(&point) {
            return;
        }
        if let Some(c) = cross {
            use crate::control::{third_person_spot, Crosshair};
            let (heading, pitch) = Crosshair::aim_at(Some(c), eye, point);
            if pitch.abs() > crate::player::MAX_PITCH {
                return;
            }
            let (_, cam) = third_person_spot(c.pivot, heading, pitch, c.shoulder, 150.);
            let proposed = Crosshair::placed(cam, heading, pitch, c.pivot);
            let (origin, dir) = Crosshair::ray(Some(&proposed), eye, proposed.dir);
            let travel = (Vec3::from(point) - Vec3::from(origin)).dot(Vec3::from(dir));
            if travel <= 0. {
                return;
            }
            match phys.ray(origin, dir, REACH.min(travel + 1.), filter.clone()) {
                Some(hit) if owns_hit(hit.owner, id) => {}
                None if visual && travel <= REACH => {}
                _ => return,
            }
        }
        out.push(point);
    };
    if !parts.is_empty() {
        for point in parts.into_iter().take(32) {
            probe(point, false);
        }
        return out;
    }
    let offsets = [
        Vec3::ZERO,
        Vec3::Z,
        -Vec3::Z,
        Vec3::X,
        -Vec3::X,
        Vec3::Y,
        -Vec3::Y,
        Vec3::new(1., 1., 0.),
        Vec3::new(1., -1., 0.),
        Vec3::new(-1., 1., 0.),
        Vec3::new(-1., -1., 0.),
        Vec3::new(1., 0., 1.),
        Vec3::new(-1., 0., 1.),
        Vec3::new(0., 1., 1.),
        Vec3::new(0., -1., 1.),
    ];
    if let Some((lo, hi)) = bounds {
        let (lo, hi) = (Vec3::from(lo), Vec3::from(hi));
        for v in offsets {
            probe(((lo + hi) * 0.5 + (hi - lo) * 0.45 * v).to_array(), false);
        }
    }
    if let Some(visuals) = visuals {
        for (_, a, gt, _) in visuals.iter().filter(|(r, _, _, vis)| r.0 == id && vis.get()).take(4) {
            for v in offsets {
                let local = Vec3::from(a.center) + Vec3::from(a.half_extents) * 0.9 * v;
                probe(space::to_game(gt.affine().transform_point3(local)), true);
            }
        }
    }
    out
}

/// Preview a short walk with a copy of the live character. A candidate
/// changes only the requested view position, never the world or the pick.
pub fn retry_stance(
    phys: &mut PhysState,
    id: u32,
    eye: [f32; 3],
    cross: Option<&crate::control::Crosshair>,
    mut admits: impl FnMut(&mut PhysState, [f32; 3]) -> bool,
) -> Option<[f32; 3]> {
    let center = if let Some(at) = phys.world.ragdoll_center(id).or_else(|| phys.world.actor_aim_point(id)) {
        Vec3::from(at)
    } else {
        let (lo, hi) = phys.world.ref_collision_box(id)?;
        (Vec3::from(lo) + Vec3::from(hi)) * 0.5
    };
    let body = phys.player.as_ref()?.clone();
    let feet = Vec3::from(body.feet);
    if !phys.ready_at(body.feet) || (!body.grounded && !body.swimming) {
        return None;
    }
    let away = (feet - center).truncate().try_normalize().unwrap_or(Vec2::X);
    // Keep the original short retreat first. A side step or a short
    // approach can expose a recessed surface or a displaced corpse.
    let angles =
        [0_f32, -45., 45., -90., 90., -22.5, 22.5, -67.5, 67.5, 180., -135., 135., -112.5, 112.5, -157.5, 157.5];
    for (scale, angle) in [2.5, 1.5, 4.].into_iter().flat_map(|s| angles.map(|a| (s, a))) {
        let dir = Vec2::from_angle(angle.to_radians()).rotate(away);
        let desired = feet + (dir * body.params.radius * scale).extend(0.);
        if !phys.ready_at(desired.into()) {
            continue;
        }
        let mut trial = body.clone();
        for _ in 0..60 {
            let delta = (desired - Vec3::from(trial.feet)).truncate();
            if delta.length() <= 3. {
                break;
            }
            phys.world.plan_move(
                &mut trial,
                fnv_phys::CharacterInput { velocity: (delta.normalize() * 110.).into(), ..default() },
            );
        }
        let at = trial.feet;
        if (desired - Vec3::from(at)).truncate().length() > 3.
            || trial.swimming != body.swimming
            || (!trial.grounded && !trial.swimming)
        {
            continue;
        }
        let shift = Vec3::from(at) - feet;
        let view = cross.copied().map(|mut c| {
            c.pivot = (Vec3::from(c.pivot) + shift).into();
            c
        });
        if !samples(phys, None, id, (Vec3::from(eye) + shift).into(), view.as_ref()).is_empty() && admits(phys, at)
        {
            return Some(at);
        }
    }
    None
}

/// Only world acquisition needs a running picker. UI steps and observation
/// of a conversation that has already started can run while play is held.
pub fn picker_held(
    tes4: bool,
    state: crate::PlayState,
    step: &fnv_game::runner::Action,
    part: u8,
) -> bool {
    use fnv_game::runner::Action as Step;
    tes4 && state != crate::PlayState::Playing
        && (matches!(step, Step::PlayerActivate { .. })
            || (part == 0 && matches!(step, Step::Talk { .. })))
}

#[derive(Debug, PartialEq, Eq)]
pub enum Observation {
    Pending,
    Ready,
    Expired,
}

/// Per-attempt, never serialized. An empty ray is evidence, a skipped
/// Activation update is not. Do not extend the deadline on reissue.
#[derive(Default)]
pub struct PickWindow {
    issued: Option<(u32, [f32; 3])>,
    missing_since: Option<f64>,
}

impl PickWindow {
    pub fn issue(&mut self, frame: u32, direction: [f32; 3]) {
        self.issued = Some((frame, direction));
    }

    pub fn poll(
        &mut self,
        now: f64,
        view: Option<PickView>,
        eye: [f32; 3],
        look: [f32; 3],
        cross: Option<&crate::control::Crosshair>,
    ) -> Observation {
        if self.issued.take().zip(view).is_some_and(|((frame, direction), view)| {
            view.frame == frame
            && Vec3::from(direction).distance_squared(view.dir.into()) <= 0.000001
            && view.matches_ray(eye, look, cross)
        }) {
            self.missing_since = None;
            return Observation::Ready;
        }
        if now - *self.missing_since.get_or_insert(now) >= 2.0 {
            Observation::Expired
        } else {
            Observation::Pending
        }
    }
}

/// Only installed by the TES4 pilot. Input precedes Activation, so the
/// previous frame's pick must travel with its own ray, not the next view.
#[derive(Resource, Default, Clone, Copy)]
pub struct PickView {
    pick: Option<(u32, f32, Source)>,
    frame: u32,
    origin: [f32; 3],
    dir: [f32; 3],
    actor: Option<[f32; 3]>,
}

#[derive(Debug)]
pub enum AimMiss {
    None,
    DifferentRef {
        id: u32,
        name: String,
        distance: f32,
    },
    MatchingOutOfEyeReach(f32),
    MatchingBlocked,
    StaleView,
}

impl PickView {
    pub(super) fn capture(
        frame: u32,
        target: Option<&Targeted>,
        origin: [f32; 3],
        dir: [f32; 3],
        phys: Option<&PhysState>,
    ) -> Self {
        Self {
            frame,
            origin,
            dir,
            pick: target.map(|t| (t.form_id, t.distance, t.source)),
            actor: target.and_then(|t| phys?.world.actor_volume(t.form_id).map(|v| v.feet)),
        }
    }

    pub fn previous(&self, now: u32) -> Option<Self> {
        (self.frame.wrapping_add(1) == now).then_some(*self)
    }

    /// Classify only the published target for this decision. Nothing
    /// from a previous attempt is carried into an empty observation.
    pub fn check(
        view: Option<Self>,
        phys: &mut PhysState,
        picked: Option<&Targeted>,
        wanted: u32,
        eye: [f32; 3],
        look: [f32; 3],
        cross: Option<&crate::control::Crosshair>,
    ) -> Result<(), AimMiss> {
        let view = view.ok_or(AimMiss::StaleView)?;
        if picked.is_none() && !view.matches_ray(eye, look, cross) {
            return Err(AimMiss::StaleView);
        }
        let t = picked.ok_or(AimMiss::None)?;
        if view.pick != Some((t.form_id, t.distance, t.source)) {
            return Err(AimMiss::StaleView);
        }
        if t.form_id != wanted {
            return Err(AimMiss::DifferentRef {
                id: t.form_id,
                name: t.name.clone(),
                distance: t.distance,
            });
        }
        view.confirm(phys, t, eye, look, cross)
    }

    fn matches_ray(
        &self,
        eye: [f32; 3],
        look: [f32; 3],
        cross: Option<&crate::control::Crosshair>,
    ) -> bool {
        let (origin, dir) = crate::control::Crosshair::ray(cross, eye, look);
        Vec3::from(dir).distance_squared(self.dir.into()) <= 0.000001
            && Vec3::from(origin).distance_squared(self.origin.into()) <= 1.
    }

    pub(super) fn confirm(
        &self,
        phys: &mut PhysState,
        target: &Targeted,
        eye: [f32; 3],
        look: [f32; 3],
        cross: Option<&crate::control::Crosshair>,
    ) -> Result<(), AimMiss> {
        if self.actor != phys.world.actor_volume(target.form_id).map(|v| v.feet)
            || !self.matches_ray(eye, look, cross)
        {
            return Err(AimMiss::StaleView);
        }
        eye_check(phys, target, eye, self.origin, self.dir)
    }
}

pub fn reachable_pick(
    phys: &mut PhysState,
    target: &Targeted,
    eye: [f32; 3],
    look: [f32; 3],
    cross: Option<&crate::control::Crosshair>,
) -> bool {
    let (o, d) = crate::control::Crosshair::ray(cross, eye, look);
    eye_check(phys, target, eye, o, d).is_ok()
}

fn eye_check(
    phys: &mut PhysState,
    target: &Targeted,
    eye: [f32; 3],
    o: [f32; 3],
    d: [f32; 3],
) -> Result<(), AimMiss> {
    let delta = Vec3::from(o) + Vec3::from(d) * target.distance - Vec3::from(eye);
    let len = delta.length();
    if !len.is_finite() || !target.distance.is_finite() || target.distance < 0. {
        return Err(AimMiss::StaleView);
    }
    if len > REACH || target.distance > REACH {
        return Err(AimMiss::MatchingOutOfEyeReach(len));
    }
    if len <= 0.001 {
        return Ok(());
    }
    let mut filter = Filter::default();
    filter.exclude_layers.insert(layers::TRIGGER);
    filter.exclude_layers.insert(layers::INVISIBLE_WALL);
    if phys
        .ray(eye, (delta / len).into(), len, filter)
        .is_some_and(|h| !owns_hit(h.owner, target.form_id))
    {
        return Err(AimMiss::MatchingBlocked);
    }
    Ok(())
}
