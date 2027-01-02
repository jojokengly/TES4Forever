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
    let eye_bevy = space::to_bevy(eye);
    let other_boxes: Vec<(u32, bevy::math::Affine3A, Vec3, Vec3)> = if parts.is_empty() {
        visuals
            .map(|vis| {
                let max_r = REACH
                    + cross.map_or(0.0, |c| {
                        Vec3::from(c.camera).distance(Vec3::from(eye)) + 64.0
                    });
                vis.iter()
                    .filter(|(r, _, _, v)| r.0 != id && v.get())
                    .filter_map(|(r, a, gt, _)| {
                        let affine = gt.affine();
                        if affine.matrix3.determinant().abs() < 1e-12 {
                            return None;
                        }
                        let center = Vec3::from(a.center);
                        let half = Vec3::from(a.half_extents).abs();
                        let (sc, sr) = pick::bounding_sphere(&affine, center, half);
                        (sc.distance(eye_bevy) - sr <= max_r).then_some((r.0, affine, center, half))
                    })
                    .collect()
            })
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let max_candidates = if other_boxes.is_empty() { 12 } else { 64 };
    let mut candidates: Vec<([f32; 3], usize, bool)> = Vec::new();
    let mut probe = |point: [f32; 3], visual: bool| {
        if candidates.len() >= max_candidates {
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
        let primary_hit = phys.ray(eye, (d / len).to_array(), len.min(REACH), filter.clone());
        let visible = match primary_hit {
            Some(hit) => owns_hit(hit.owner, id),
            None => visual && len <= REACH,
        };
        if !visible || candidates.iter().any(|&(p, _, _)| p == point) {
            return;
        }
        let (ray_origin, ray_dir, hit_dist) = if let Some(c) = cross {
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
                Some(hit) if owns_hit(hit.owner, id) => (origin, dir, hit.distance),
                None if visual && travel <= REACH => (origin, dir, travel),
                _ => return,
            }
        } else {
            (
                eye,
                (d / len).to_array(),
                primary_hit.map_or(len, |h| h.distance),
            )
        };
        let mut intervening_refs: Vec<u32> = Vec::new();
        if !other_boxes.is_empty() {
            let o_bevy = space::to_bevy(ray_origin);
            let d_bevy = space::to_bevy(ray_dir);
            for &(other_id, ref affine, center, half) in &other_boxes {
                if intervening_refs.contains(&other_id) {
                    continue;
                }
                if pick::ray_box(o_bevy, d_bevy, affine, center, half)
                    .is_some_and(|entry| entry < hit_dist - 1e-3)
                {
                    intervening_refs.push(other_id);
                }
            }
        }
        candidates.push((point, intervening_refs.len(), visual));
    };
    if !parts.is_empty() {
        for point in parts.into_iter().take(32) {
            probe(point, false);
        }
        return candidates.into_iter().map(|(p, _, _)| p).collect();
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
        Vec3::new(1., 0., -1.),
        Vec3::new(-1., 0., -1.),
        Vec3::new(0., 1., -1.),
        Vec3::new(0., -1., -1.),
        Vec3::new(1., 1., 1.),
        Vec3::new(1., -1., 1.),
        Vec3::new(-1., 1., 1.),
        Vec3::new(-1., -1., 1.),
        Vec3::new(1., 1., -1.),
        Vec3::new(1., -1., -1.),
        Vec3::new(-1., 1., -1.),
        Vec3::new(-1., -1., -1.),
    ];
    if let Some((lo, hi)) = bounds {
        let (lo, hi) = (Vec3::from(lo), Vec3::from(hi));
        let (lo, hi) = (lo.min(hi), lo.max(hi));
        let center = (lo + hi) * 0.5;
        let inset = ((hi - lo) * 0.5).min(Vec3::splat(2.0));
        let inner_lo = (lo + inset).min(center);
        let inner_hi = (hi - inset).max(center);
        // For tall or wide colliders (e.g., ladders, large gates, wall panels),
        // the box centre can exceed REACH even when the nearest face is directly
        // in front of the eye. Probe the closest interior point and eye-level
        // slice first; every candidate still passes the full REACH raycast check.
        probe(Vec3::from(eye).clamp(inner_lo, inner_hi).to_array(), false);
        probe([center.x, center.y, eye[2].clamp(inner_lo.z, inner_hi.z)], false);
        for v in offsets {
            probe((center + (hi - lo) * 0.45 * v).to_array(), false);
        }
    }
    if let Some(visuals) = visuals {
        for (_, a, gt, _) in visuals.iter().filter(|(r, _, _, vis)| r.0 == id && vis.get()).take(4) {
            let affine = gt.affine();
            let a_center = Vec3::from(a.center);
            let a_half = Vec3::from(a.half_extents).abs();
            if affine.matrix3.determinant().abs() >= 1e-12 {
                let local_eye = affine.inverse().transform_point3(eye_bevy);
                let inner_lo = (a_center - a_half * 0.9).min(a_center);
                let inner_hi = (a_center + a_half * 0.9).max(a_center);
                let local_near = local_eye.clamp(inner_lo, inner_hi);
                probe(space::to_game(affine.transform_point3(local_near)), true);
            }
            for v in offsets {
                let local = a_center + a_half * 0.9 * v;
                probe(space::to_game(affine.transform_point3(local)), true);
            }
        }
    }
    if !other_boxes.is_empty() {
        candidates.sort_by_key(|&(_, occluders, visual)| (occluders, visual));
    }
    candidates.truncate(12);
    candidates.into_iter().map(|(p, _, _)| p).collect()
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
    let body = phys.player.as_ref()?.clone();
    let feet = Vec3::from(body.feet);
    if !phys.ready_at(body.feet) || (!body.grounded && !body.swimming) {
        return None;
    }
    let away = if let Some(at) = phys.world.ragdoll_center(id).or_else(|| phys.world.actor_aim_point(id)) {
        (feet - Vec3::from(at)).truncate().try_normalize().unwrap_or(Vec2::X)
    } else {
        let (lo, hi) = phys.world.ref_collision_box(id)?;
        let (lo, hi) = (Vec3::from(lo), Vec3::from(hi));
        let (lo, hi) = (lo.min(hi), lo.max(hi));
        let nearest = feet.clamp(lo, hi);
        let center = (lo + hi) * 0.5;
        (feet - nearest)
            .truncate()
            .try_normalize()
            .or_else(|| (feet - center).truncate().try_normalize())
            .unwrap_or(Vec2::X)
    };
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
    settle_until: Option<f64>,
}

impl PickWindow {
    pub fn issue(&mut self, frame: u32, direction: [f32; 3]) {
        self.issued = Some((frame, direction));
    }

    /// Discard any previously issued frame, pending deadline, and settle pause
    /// after a stance adjustment or mode transition so the next observation
    /// starts fresh.
    pub fn reset(&mut self) {
        self.issued = None;
        self.missing_since = None;
        self.settle_until = None;
    }

    /// Begin a one-shot post-retry settle pause ending at `until` while
    /// discarding any pre-stance pick state. Once `now >= until`, [`Self::settling`]
    /// clears `settle_until` permanently so a subsequent `Observation::Pending`
    /// frame cannot re-enter the pause and livelock.
    pub fn reset_for_settle(&mut self, until: f64) {
        self.issued = None;
        self.missing_since = None;
        self.settle_until = until.is_finite().then_some(until);
    }

    /// Returns `true` while the one-shot post-retry settle pause is still active,
    /// discarding any pre-stance pick state. Clears the settle deadline
    /// permanently as soon as `now >= until`.
    pub fn settling(&mut self, now: f64) -> bool {
        if self.settle_until.is_some_and(|until| now < until) {
            self.issued = None;
            self.missing_since = None;
            return true;
        }
        self.settle_until = None;
        false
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

/// Unit ray direction that `control::place_camera` and `activate::find_target`
/// will publish on the current frame after `player.heading` and `player.pitch`
/// have been updated in `PlaySet::Input`.
///
/// Unlike `Crosshair::ray(control.crosshair.as_ref(), eye, look).1`, which
/// reads the *previous* frame's `Crosshair::dir` while third-person crosshair
/// is active, this computes the current frame's camera/eye look direction so
/// `PickWindow::issue` aligns with the `PickView` captured later on the same
/// frame.
pub fn expected_pick_dir(
    player: &crate::player::Player,
    control: &crate::control::PlayerControl,
) -> [f32; 3] {
    let third_view = crate::control::PlayerControl {
        talk_orbit: false,
        ..*control
    }
    .third_person_view();
    if control.portrait.is_none()
        && third_view
        && (!control.orbit.active() || control.orbit.free)
    {
        let heading = control.view_heading(player.heading);
        let pitch = (player.pitch + control.orbit.pitch)
            .clamp(-crate::player::MAX_PITCH, crate::player::MAX_PITCH);
        space::look_dir(heading, pitch)
    } else {
        player.look_dir()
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
    target_is_door: bool,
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

/// Maximum 1-frame live actor feet displacement (game units) still treated as
/// continuous motion rather than a teleport or departure. Covers walking and
/// running actors even at low frame rates while failing closed on MoveTo or despawn.
const ACTOR_FRAME_STEP: f32 = 16.0;

fn actor_frame_shift(captured: Option<[f32; 3]>, current: Option<[f32; 3]>) -> Option<Vec3> {
    match (captured, current) {
        (None, None) => Some(Vec3::ZERO),
        (Some(before), Some(after)) => {
            if !before.iter().all(|v| v.is_finite()) || !after.iter().all(|v| v.is_finite()) {
                return None;
            }
            let shift = Vec3::from(after) - Vec3::from(before);
            (shift.length_squared() <= ACTOR_FRAME_STEP * ACTOR_FRAME_STEP).then_some(shift)
        }
        _ => None,
    }
}

fn hit_owner_id(owner: Owner) -> Option<u32> {
    match owner {
        Owner::Ref { form_id, .. } | Owner::Actor { form_id, .. } => Some(form_id),
        _ => None,
    }
}

impl PickView {
    pub(super) fn capture(
        frame: u32,
        target: Option<&Targeted>,
        origin: [f32; 3],
        dir: [f32; 3],
        phys: Option<&PhysState>,
        target_is_door: bool,
    ) -> Self {
        Self {
            frame,
            origin,
            dir,
            pick: target.map(|t| (t.form_id, t.distance, t.source)),
            actor: target.and_then(|t| phys?.world.actor_volume(t.form_id).map(|v| v.feet)),
            target_is_door: target.is_some() && target_is_door,
        }
    }

    pub fn previous(&self, now: u32) -> Option<Self> {
        (self.frame.wrapping_add(1) == now).then_some(*self)
    }

    /// Classify only the published target for this decision. Nothing
    /// from a previous attempt is carried into an empty observation.
    #[allow(clippy::too_many_arguments)]
    pub fn check(
        view: Option<Self>,
        phys: &mut PhysState,
        picked: Option<&Targeted>,
        wanted: u32,
        eye: [f32; 3],
        look: [f32; 3],
        cross: Option<&crate::control::Crosshair>,
        is_interactive: impl Fn(u32) -> bool,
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
        view.confirm(phys, t, eye, look, cross, is_interactive)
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
        is_interactive: impl Fn(u32) -> bool,
    ) -> Result<(), AimMiss> {
        let Some(actor_shift) = actor_frame_shift(
            self.actor,
            phys.world.actor_volume(target.form_id).map(|v| v.feet),
        ) else {
            return Err(AimMiss::StaleView);
        };
        if !self.matches_ray(eye, look, cross) {
            return Err(AimMiss::StaleView);
        }
        eye_check(
            phys,
            target,
            eye,
            self.origin,
            self.dir,
            actor_shift,
            self.target_is_door,
            is_interactive,
        )
    }
}

pub fn reachable_pick(
    phys: &mut PhysState,
    target: &Targeted,
    eye: [f32; 3],
    look: [f32; 3],
    cross: Option<&crate::control::Crosshair>,
    target_is_door: bool,
    is_interactive: impl Fn(u32) -> bool,
) -> bool {
    let (o, d) = crate::control::Crosshair::ray(cross, eye, look);
    eye_check(phys, target, eye, o, d, Vec3::ZERO, target_is_door, is_interactive).is_ok()
}

#[allow(clippy::too_many_arguments)]
fn eye_check(
    phys: &mut PhysState,
    target: &Targeted,
    eye: [f32; 3],
    o: [f32; 3],
    d: [f32; 3],
    actor_shift: Vec3,
    target_is_door: bool,
    is_interactive: impl Fn(u32) -> bool,
) -> Result<(), AimMiss> {
    let delta = Vec3::from(o) + Vec3::from(d) * target.distance + actor_shift - Vec3::from(eye);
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
    let dir: [f32; 3] = (delta / len).into();
    let mut filter = Filter::default();
    filter.exclude_layers.insert(layers::TRIGGER);
    filter.exclude_layers.insert(layers::INVISIBLE_WALL);
    filter.exclude.extend(phys.world.held_key());
    let Some(hit) = phys.ray(eye, dir, len, filter.clone()) else {
        return Ok(());
    };
    if owns_hit(hit.owner, target.form_id) {
        return Ok(());
    }
    // `TargetPicker::at` promotes a recessed `BaseData::Door(_)` collider within
    // `pick::DOOR_SLACK` behind non-interactive doorframe/facade solids as
    // `Source::Collision` (#1339). Reuse `probe_door_behind` directly so containers,
    // `Source::Bounds`, thick walls, and interactive blockers all fail closed.
    if target.source == Source::Collision && target_is_door {
        let first_id = hit_owner_id(hit.owner);
        let probe = (hit.distance + pick::DOOR_SLACK).min(REACH);
        let hits = phys.ray_all(eye, dir, probe, filter);
        if super::probe_door_behind(
            hit.distance,
            first_id,
            hits.into_iter().map(|h| (h.distance, hit_owner_id(h.owner))),
            |id| id == target.form_id,
            is_interactive,
        )
        .is_some_and(|behind| behind.form_id == Some(target.form_id) && behind.distance <= REACH)
        {
            return Ok(());
        }
    }
    Err(AimMiss::MatchingBlocked)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(form_id: u32, distance: f32, source: Source, action: Action) -> Targeted {
        Targeted {
            form_id,
            name: "Synthetic".into(),
            action,
            distance,
            source,
            crime: false,
            empty: false,
            through: None,
        }
    }

    #[test]
    fn wave1_t02_pick_view_accepts_one_frame_actor_step_and_rejects_departures() {
        let mut phys = PhysState::default();
        let actor_id = 0x0009_0001;
        let eye = [0.0, 0.0, 112.0];
        let dir = [1.0, 0.0, 0.0];
        let vol = fnv_phys::HitVolume {
            feet: [100.0, 0.0, 0.0],
            radius: 20.0,
            height: 128.0,
            dead: false,
        };
        phys.world.set_actor_volume(actor_id, vol);
        phys.world.update_queries();
        let picked = target(actor_id, 80.0, Source::Collision, Action::Talk);
        let view = PickView::capture(10, Some(&picked), eye, dir, Some(&phys), false);

        // 1-frame live micro-step within ACTOR_FRAME_STEP and REACH confirms cleanly.
        phys.world.set_actor_volume(
            actor_id,
            fnv_phys::HitVolume {
                feet: [103.5, 1.5, 0.0],
                ..vol
            },
        );
        phys.world.update_queries();
        assert!(PickView::check(
            Some(view),
            &mut phys,
            Some(&picked),
            actor_id,
            eye,
            dir,
            None,
            |_| false,
        )
        .is_ok());

        // Teleport / large displacement (> ACTOR_FRAME_STEP) still fails closed as StaleView.
        phys.world.set_actor_volume(
            actor_id,
            fnv_phys::HitVolume {
                feet: [125.0, 0.0, 0.0],
                ..vol
            },
        );
        phys.world.update_queries();
        assert!(matches!(
            PickView::check(
                Some(view),
                &mut phys,
                Some(&picked),
                actor_id,
                eye,
                dir,
                None,
                |_| false,
            ),
            Err(AimMiss::StaleView)
        ));

        // Stepping past REACH on the next frame fails closed as MatchingOutOfEyeReach.
        let near_edge = target(actor_id, 146.0, Source::Collision, Action::Talk);
        phys.world.set_actor_volume(
            actor_id,
            fnv_phys::HitVolume {
                feet: [166.0, 0.0, 0.0],
                ..vol
            },
        );
        phys.world.update_queries();
        let edge_view = PickView::capture(11, Some(&near_edge), eye, dir, Some(&phys), false);
        phys.world.set_actor_volume(
            actor_id,
            fnv_phys::HitVolume {
                feet: [174.0, 0.0, 0.0],
                ..vol
            },
        );
        phys.world.update_queries();
        assert!(matches!(
            PickView::check(
                Some(edge_view),
                &mut phys,
                Some(&near_edge),
                actor_id,
                eye,
                dir,
                None,
                |_| false,
            ),
            Err(AimMiss::MatchingOutOfEyeReach(_))
        ));

        // Despawned / removed actor volume still fails closed as StaleView.
        phys.world.remove_actor_volume(actor_id);
        phys.world.update_queries();
        assert!(matches!(
            PickView::check(
                Some(view),
                &mut phys,
                Some(&picked),
                actor_id,
                eye,
                dir,
                None,
                |_| false,
            ),
            Err(AimMiss::StaleView)
        ));
    }

    #[test]
    fn wave1_t02_pick_window_reset_prevents_post_retry_false_expiry() {
        let eye = [0.0, 0.0, 112.0];
        let dir = [1.0, 0.0, 0.0];
        let mut window = PickWindow::default();
        // Pre-retry poll seeds missing_since at t=1.0.
        assert_eq!(window.poll(1.0, None, eye, dir, None), Observation::Pending);
        window.issue(5, dir);
        // Without reset, polling 2.5 s later with an old frame expires immediately.
        let mut stale = PickWindow::default();
        assert_eq!(stale.poll(1.0, None, eye, dir, None), Observation::Pending);
        assert_eq!(stale.poll(3.5, None, eye, dir, None), Observation::Expired);

        // After a stance retry calls reset(), the post-retry observation starts a fresh window.
        window.reset();
        assert_eq!(window.poll(3.5, None, eye, dir, None), Observation::Pending);
        window.issue(42, dir);
        let picked = target(0x0009_0002, 80.0, Source::Collision, Action::Activate);
        let view = PickView::capture(42, Some(&picked), eye, dir, None, false);
        assert_eq!(window.poll(3.6, Some(view), eye, dir, None), Observation::Ready);
    }

    #[test]
    fn wave1_t02_eye_check_allows_recessed_door_collision_and_rejects_containers_interactive_or_walls() {
        let mut phys = PhysState::default();
        let frame_id = 0x0009_0010;
        let door_id = 0x0009_0011;
        let eye = [0.0, 0.0, 112.0];
        let dir = [1.0, 0.0, 0.0];

        // Non-activatable doorframe face at x=116..118, recessed door slab at x=126..130 (gap 10 <= DOOR_SLACK 16).
        assert!(phys.world.add_static_box(frame_id, [117.0, 0.0, 112.0], [1.0, 40.0, 80.0]));
        assert!(phys.world.add_static_box(door_id, [128.0, 0.0, 112.0], [2.0, 40.0, 80.0]));
        phys.world.update_queries();

        let door_col = target(door_id, 126.0, Source::Collision, Action::Travel { to: Some("Dest".into()) });
        let view_col = PickView::capture(20, Some(&door_col), eye, dir, Some(&phys), true);
        assert!(PickView::check(
            Some(view_col),
            &mut phys,
            Some(&door_col),
            door_id,
            eye,
            dir,
            None,
            |id| id == door_id,
        )
        .is_ok());

        // Negative control 1: verified BaseData::Door(_) behind an INTERACTIVE blocker (NPC/container/door)
        // within DOOR_SLACK MUST fail closed.
        assert!(matches!(
            PickView::check(
                Some(view_col),
                &mut phys,
                Some(&door_col),
                door_id,
                eye,
                dir,
                None,
                |id| id == frame_id || id == door_id,
            ),
            Err(AimMiss::MatchingBlocked)
        ));

        // Negative control 2: containers sharing Action::Open / Unlock / Locked (`target_is_door = false`)
        // behind a non-interactive facade within DOOR_SLACK MUST fail closed.
        for container_action in [
            Action::Open,
            Action::Unlock,
            Action::Locked { level: 25 },
        ] {
            let cont = target(door_id, 126.0, Source::Collision, container_action);
            let view_cont = PickView::capture(23, Some(&cont), eye, dir, Some(&phys), false);
            assert!(matches!(
                PickView::check(
                    Some(view_cont),
                    &mut phys,
                    Some(&cont),
                    door_id,
                    eye,
                    dir,
                    None,
                    |id| id == door_id,
                ),
                Err(AimMiss::MatchingBlocked)
            ));
        }

        // Negative control 3: visual-bounds pick behind the exact same doorframe stays blocked.
        let door_bounds = target(door_id, 126.0, Source::Bounds, Action::Travel { to: Some("Dest".into()) });
        let view_bounds = PickView::capture(21, Some(&door_bounds), eye, dir, Some(&phys), true);
        assert!(matches!(
            PickView::check(
                Some(view_bounds),
                &mut phys,
                Some(&door_bounds),
                door_id,
                eye,
                dir,
                None,
                |id| id == door_id,
            ),
            Err(AimMiss::MatchingBlocked)
        ));

        // Negative control 4: non-door activator behind the exact same doorframe stays blocked.
        let acti_col = target(door_id, 126.0, Source::Collision, Action::Activate);
        let view_acti = PickView::capture(22, Some(&acti_col), eye, dir, Some(&phys), false);
        assert!(matches!(
            PickView::check(
                Some(view_acti),
                &mut phys,
                Some(&acti_col),
                door_id,
                eye,
                dir,
                None,
                |id| id == door_id,
            ),
            Err(AimMiss::MatchingBlocked)
        ));

        // Negative control 5: wall placed > DOOR_SLACK (26 u) before the door stays blocked.
        phys.world.remove_ref(frame_id);
        assert!(phys.world.add_static_box(frame_id, [99.0, 0.0, 112.0], [1.0, 40.0, 80.0]));
        phys.world.update_queries();
        assert!(matches!(
            PickView::check(
                Some(view_col),
                &mut phys,
                Some(&door_col),
                door_id,
                eye,
                dir,
                None,
                |id| id == door_id,
            ),
            Err(AimMiss::MatchingBlocked)
        ));
    }

    #[test]
    fn t06_samples_probes_nearest_surface_on_tall_or_wide_collider_within_reach() {
        let mut phys = PhysState::default();
        let tall_id = 0x0009_0020;
        let wall_id = 0x0009_0021;

        // Tall collider (x=-32..32, y=-276..-240, z=95..473): centre at [0, -258, 284] is
        // 200.6u from eye [0, -178, 100] (> REACH 150), while front face y=-240 is 62u away.
        assert!(phys.world.add_static_box(tall_id, [0.0, -258.0, 284.0], [32.0, 18.0, 189.0]));
        phys.world.update_queries();

        let near_eye = [0.0, -178.0, 100.0];
        let pts = samples(&mut phys, None, tall_id, near_eye, None);
        assert!(!pts.is_empty(), "nearest surface within REACH must yield an aim sample");
        assert!(
            Vec3::from(pts[0]).distance(Vec3::from(near_eye)) <= REACH,
            "first aim sample must lie within REACH: {:?}",
            pts[0]
        );

        // Eye inside bounds must not panic and still respects raycast rules.
        let _ = samples(&mut phys, None, tall_id, [0.0, -258.0, 150.0], None);

        // Negative control 1: beyond REACH (front face is 160u away > 150) returns empty.
        let far_eye = [0.0, -80.0, 100.0];
        assert!(samples(&mut phys, None, tall_id, far_eye, None).is_empty());

        // Negative control 2: solid wall between eye and collider returns empty (no wall bypass).
        assert!(phys.world.add_static_box(wall_id, [0.0, -210.0, 180.0], [200.0, 4.0, 200.0]));
        phys.world.update_queries();
        assert!(samples(&mut phys, None, tall_id, near_eye, None).is_empty());
    }

    #[test]
    fn t06_retry_stance_steps_away_from_nearest_face_of_wide_collider() {
        let mut phys = PhysState::default();
        phys.world = crate::phys::deferred::DeferredWorld::new(
            fnv_phys::PhysWorld::new(Default::default()),
        );
        phys.reset(crate::phys::cells::Space::Interior(1));
        phys.cells.insert(crate::phys::cells::PhysCell::Interior(1), default());

        let floor_id = 0x0009_0030;
        let wide_id = 0x0009_0031;
        let blocker_id = 0x0009_0032;

        // Wide floor and wide wall-mounted target (x=-300..300, y=88..104, z=0..200).
        assert!(phys.world.add_static_box(floor_id, [0.0, 0.0, -10.0], [600.0, 600.0, 10.0]));
        assert!(phys.world.add_static_box(wide_id, [0.0, 96.0, 100.0], [300.0, 8.0, 100.0]));
        // Narrow pillar occludes the player standing near the right edge of the wide target.
        assert!(phys.world.add_static_box(blocker_id, [220.0, 36.0, 100.0], [28.0, 4.0, 100.0]));

        let start = [220.0, 0.0, 1.0];
        let eye = [start[0], start[1], start[2] + 112.0];
        let mut body = phys.world.add_character(0, default(), start);
        body.grounded = true;
        phys.player = Some(body);
        phys.world.update_queries();

        assert!(samples(&mut phys, None, wide_id, eye, None).is_empty());
        let moved = retry_stance(&mut phys, wide_id, eye, None, |_, _| true)
            .expect("sidestep relative to nearest face should expose wide collider");
        assert!(
            !samples(&mut phys, None, wide_id, [moved[0], moved[1], moved[2] + 112.0], None).is_empty()
        );

        // Negative control: full wall blocking all nearby stances returns None.
        phys.world.remove_ref(blocker_id);
        assert!(phys.world.add_static_box(blocker_id, [0.0, 36.0, 100.0], [500.0, 4.0, 100.0]));
        phys.world.update_queries();
        assert!(retry_stance(&mut phys, wide_id, eye, None, |_, _| true).is_none());
    }

    #[test]
    fn t12_pick_window_one_shot_settle_prevents_pending_livelock_and_preserves_expiry() {
        let eye = [0.0, 0.0, 112.0];
        let dir = [1.0, 0.0, 0.0];
        let picked = target(0x0009_0040, 75.0, Source::Collision, Action::Talk);
        let mut window = PickWindow::default();

        // Simulate stale pre-retry state before arming a 0.25 s one-shot settle.
        assert_eq!(window.poll(9.0, None, eye, dir, None), Observation::Pending);
        window.issue(10, dir);
        window.reset_for_settle(10.25);

        // During the settle window, pre-stance observations stay suppressed.
        let mut now = 10.0;
        for _ in 0..14 {
            assert!(window.settling(now), "expected settle active at {now}");
            now += 1.0 / 60.0;
        }

        // First frame at/past settle deadline clears settle_until permanently.
        let frame_k = 50;
        let t_end = 10.25;
        assert!(!window.settling(t_end));
        assert_eq!(window.poll(t_end, None, eye, dir, None), Observation::Pending);
        let since = t_end; // Mirrors `pilot.rs:7119`: Pending resets candidate dwell timer.
        window.issue(frame_k, dir);

        // Next 60 Hz frame has `now - since < 0.25`, yet settle MUST NOT re-enter.
        let t_next = t_end + 1.0 / 60.0;
        assert!(t_next - since < 0.25);
        assert!(
            !window.settling(t_next),
            "one-shot settle must not re-enter after Pending updates `since`"
        );
        let view = PickView::capture(frame_k, Some(&picked), eye, dir, None, false);
        assert_eq!(
            window.poll(t_next, Some(view), eye, dir, None),
            Observation::Ready
        );

        // Negative control 1: non-finite settle deadlines never lock settling open.
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            window.reset_for_settle(bad);
            assert!(!window.settling(20.0));
        }

        // Negative control 2: if Activation stops publishing after settle ends,
        // PickWindow still expires fail-closed after 2.0 s instead of spinning.
        window.reset_for_settle(30.25);
        assert!(window.settling(30.1));
        assert!(!window.settling(30.25));
        assert_eq!(window.poll(30.25, None, eye, dir, None), Observation::Pending);
        assert_eq!(window.poll(32.24, None, eye, dir, None), Observation::Pending);
        assert_eq!(window.poll(32.25, None, eye, dir, None), Observation::Expired);
    }

    #[test]
    fn t12_expected_pick_dir_tracks_current_frame_third_person_camera_not_stale_crosshair() {
        use crate::control::{third_person_spot, Crosshair, PlayerControl, Pov};
        use crate::player::{Player, MAX_PITCH};

        let eye = [1646.0, 2240.0, 7205.0];
        let pivot = [1646.0, 2240.0, 7210.0];
        let (_, prev_cam) = third_person_spot(pivot, 0.0, 0.0, [40.0, -10.0], 150.0);
        let prev_cross = Crosshair::placed(prev_cam, 0.0, 0.0, pivot);

        let mut player = Player {
            heading: 0.0,
            pitch: 0.0,
            eye_height: 112.0,
            feet: [1646.0, 2240.0, 7093.0],
            body_eye: Some(eye),
            body_view: None,
            placed: None,
        };
        let mut control = PlayerControl {
            pov: Pov::Third,
            crosshair: Some(prev_cross),
            ..Default::default()
        };

        // Turn the player onto a shelf item in PlaySet::Input before place_camera runs.
        let shelf_item = [1599.0, 2240.0, 7145.0];
        let (h, p) = Crosshair::aim_at(control.crosshair.as_ref(), eye, shelf_item);
        player.heading = h;
        player.pitch = p.clamp(-MAX_PITCH, MAX_PITCH);

        // Old `Crosshair::ray(cross, eye, look).1` lagged on the previous frame's dir.
        let stale_dir = Crosshair::ray(control.crosshair.as_ref(), eye, player.look_dir()).1;
        let expected = expected_pick_dir(&player, &control);
        assert!(
            Vec3::from(stale_dir).distance_squared(Vec3::from(expected)) > 0.1,
            "previous crosshair dir must differ from the turned current-frame aim"
        );

        // Issue on frame 42 using `expected_pick_dir`, then simulate `place_camera`
        // pulling the camera inward against an interior wall (shrinking shoulder).
        let mut window = PickWindow::default();
        window.issue(42, expected);
        let (_, pulled_cam) = third_person_spot(pivot, player.heading, player.pitch, [7.5, -18.0], 60.0);
        let new_cross = Crosshair::placed(pulled_cam, player.heading, player.pitch, pivot);
        control.crosshair = Some(new_cross);

        // `find_target` captures the new crosshair ray on frame 42.
        let (origin, ray_dir) = Crosshair::ray(Some(&new_cross), eye, player.look_dir());
        let picked = target(0x0009_0041, 62.0, Source::Collision, Action::Take { count: 1 });
        let view = PickView::capture(42, Some(&picked), origin, ray_dir, None, false);

        // Next frame polls `Ready` on the very first observation even though shoulder changed.
        assert_eq!(
            window.poll(1.0, Some(view), eye, player.look_dir(), Some(&new_cross)),
            Observation::Ready
        );
        let mut phys = PhysState::default();
        assert!(PickView::check(
            Some(view),
            &mut phys,
            Some(&picked),
            0x0009_0041,
            eye,
            player.look_dir(),
            Some(&new_cross),
            |_| false,
        )
        .is_ok());

        // Detached camera (`orbit.free`) includes orbit yaw & pitch (clamped to MAX_PITCH).
        control.orbit.free = true;
        control.orbit.yaw = 0.45;
        control.orbit.pitch = -0.2;
        let detached_dir = expected_pick_dir(&player, &control);
        let want_detached = space::look_dir(
            control.view_heading(player.heading),
            (player.pitch + control.orbit.pitch).clamp(-MAX_PITCH, MAX_PITCH),
        );
        assert!(Vec3::from(detached_dir).distance_squared(Vec3::from(want_detached)) <= 1e-10);

        // Orbiting/returning (`orbit.active() && !orbit.free`) falls back to eye look_dir.
        control.orbit.free = false;
        control.orbit.yaw = 0.3;
        control.orbit.pitch = 0.0;
        assert_eq!(expected_pick_dir(&player, &control), player.look_dir());

        // First-person and portrait mode use player.look_dir().
        control.orbit.yaw = 0.0;
        control.pov = Pov::First;
        control.crosshair = None;
        assert_eq!(expected_pick_dir(&player, &control), player.look_dir());

        control.pov = Pov::Third;
        control.portrait = Some(crate::control::Portrait {
            yaw: 0.0,
            distance: 80.0,
            drop: 10.0,
            pitch: 0.0,
            shift: 0.0,
        });
        assert_eq!(expected_pick_dir(&player, &control), player.look_dir());

        // Negative control: issuing the stale previous-frame direction fails `poll`
        // against the newly captured frame-42 PickView and expires after 2.0 s.
        let mut lagging = PickWindow::default();
        lagging.issue(42, stale_dir);
        assert_eq!(
            lagging.poll(1.0, Some(view), eye, player.look_dir(), Some(&new_cross)),
            Observation::Pending
        );
        lagging.issue(42, stale_dir);
        assert_eq!(
            lagging.poll(3.1, Some(view), eye, player.look_dir(), Some(&new_cross)),
            Observation::Expired
        );
    }

    #[test]
    fn t20_samples_ranks_unoccluded_corner_ahead_of_neighbor_visual_box() {
        use bevy::camera::primitives::Aabb;
        use bevy::ecs::system::RunSystemOnce;

        let make_aabb = |lo: [f32; 3], hi: [f32; 3]| {
            let a = space::to_bevy(lo);
            let b = space::to_bevy(hi);
            Aabb::from_min_max(a.min(b), a.max(b))
        };

        for base in [0x0009_2000u32, 0x000A_5000u32] {
            let target_id = base + 1;
            let neighbor_id = base + 2;
            let wall_id = base + 3;
            let eye = [0.0, 0.0, 100.0];

            // Target item at x=80..90, y=-10..10, z=95..105 (center [85, 0, 100]).
            // Neighbor visual box overlaps the near/negative-Y half (x=55..75, y=-25..5, z=85..115),
            // leaving positive-Y corners (y > 5) completely clear of the neighbor's render box.
            let mut phys = PhysState::default();
            assert!(phys.world.add_static_box(target_id, [85.0, 0.0, 100.0], [5.0, 10.0, 5.0]));
            phys.world.update_queries();

            let mut world = World::new();
            world.insert_resource(phys);
            world.spawn((
                crate::RefVisual(target_id),
                make_aabb([80.0, -10.0, 95.0], [90.0, 10.0, 105.0]),
                GlobalTransform::IDENTITY,
                InheritedVisibility::VISIBLE,
            ));
            world.spawn((
                crate::RefVisual(neighbor_id),
                make_aabb([55.0, -25.0, 85.0], [75.0, 5.0, 115.0]),
                GlobalTransform::IDENTITY,
                InheritedVisibility::VISIBLE,
            ));

            let pts = world
                .run_system_once(move |mut phys: ResMut<PhysState>, visuals: crate::PickVisuals| {
                    samples(&mut phys, Some(&visuals), target_id, eye, None)
                })
                .unwrap();
            assert!(!pts.is_empty(), "base={base:#x}: must yield visible sample points");
            assert!(
                pts[0][1] > 5.0,
                "base={base:#x}: first aim point must favor the unoccluded +Y side over the neighbor OBB, got {:?}",
                pts[0]
            );

            // Negative control: solid wall between eye and target still yields zero samples.
            {
                let mut phys = world.resource_mut::<PhysState>();
                assert!(phys.world.add_static_box(wall_id, [40.0, 0.0, 100.0], [2.0, 100.0, 100.0]));
                phys.world.update_queries();
            }
            let blocked = world
                .run_system_once(move |mut phys: ResMut<PhysState>, visuals: crate::PickVisuals| {
                    samples(&mut phys, Some(&visuals), target_id, eye, None)
                })
                .unwrap();
            assert!(blocked.is_empty(), "base={base:#x}: solid wall must fail closed");
        }
    }
}
