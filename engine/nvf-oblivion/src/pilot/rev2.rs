//! [TES4-3A-ASSISTED-REV2] Destination-only assisted navigation.
use super::{AssistanceConfig, InterventionKind as Kind, MovementSupervisor, Place, Space};
use bevy::prelude::*;
use fnv_sim::FormId;
use nvf_play::{phys::PhysState, script_events::TriggerShape};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    Long,
    Hard,
    Pending,
    Snag,
    Aim,
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct Tuning {
    pub pending_seconds: f64,
    pub stall_seconds: f64,
    pub stall_min_progress: f32,
    pub load_seconds: f64,
    pub obstacle_commits: usize,
}
impl Default for Tuning {
    fn default() -> Self {
        Self {
            pending_seconds: 2.,
            stall_seconds: 4.,
            stall_min_progress: 24.,
            load_seconds: 8.,
            obstacle_commits: 3,
        }
    }
}

#[derive(Default)]
pub struct Clock {
    pending: f64,
    motion: f64,
    origin: Option<[f32; 3]>,
}

impl Clock {
    pub fn advance(
        &mut self,
        wall: f64,
        sim: f64,
        playable: bool,
        actionable: bool,
        feet: [f32; 3],
        cfg: &Tuning,
    ) -> Option<Reason> {
        if !playable {
            return None;
        }
        let origin = self.origin.get_or_insert(feet);
        self.motion += sim.max(0.);
        if Vec3::from(feet).distance(Vec3::from(*origin)) >= cfg.stall_min_progress {
            *origin = feet;
            self.motion = 0.;
        }
        if !actionable {
            self.pending += wall.max(0.);
            if self.pending >= cfg.pending_seconds {
                return Some(Reason::Pending);
            }
            return (self.motion >= cfg.stall_seconds).then_some(Reason::Snag);
        }
        self.pending = 0.;
        (self.motion >= cfg.stall_seconds).then_some(Reason::Snag)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Landing {
    step: usize,
    leg: usize,
    space: String,
    pos: [u32; 3],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    from: Option<[u32; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    target: Option<u32>,
}

#[derive(Default)]
pub struct State {
    pub tuning: Tuning,
    pub(crate) committed: Vec<Landing>,
    clock: Clock,
    key: Option<(usize, usize, Space)>,
    wall: f64,
    simulation: f64,
    pub playable: bool,
    loading: Option<(Reason, std::time::Instant, String)>,
    attempted_cut: bool,
    pub settle: bool,
}

fn same_target(recorded: Option<u32>, queried: Option<u32>) -> bool {
    match (recorded, queried) {
        (Some(a), Some(b)) => a == b,
        _ => true,
    }
}

impl State {
    #[cfg(test)]
    pub(crate) fn record(&mut self, step: usize, leg: usize, space: String, pos: [f32; 3]) {
        self.record_obstacle(step, leg, space, None, pos, None);
    }

    pub(crate) fn record_obstacle(
        &mut self,
        step: usize,
        leg: usize,
        space: String,
        from: Option<[f32; 3]>,
        pos: [f32; 3],
        target: Option<u32>,
    ) {
        self.committed.push(Landing {
            step,
            leg,
            space,
            pos: pos.map(f32::to_bits),
            from: from.map(|p| p.map(f32::to_bits)),
            target,
        });
        self.clock = Clock::default();
        self.loading = None;
        self.settle = true;
    }

    pub(crate) fn count(&self, step: usize, leg: usize, space: &str) -> usize {
        self.committed
            .iter()
            .filter(|x| x.step == step && x.leg == leg && x.space == space)
            .count()
    }

    pub(crate) fn count_for(
        &self,
        step: usize,
        leg: usize,
        space: &str,
        target: Option<u32>,
    ) -> usize {
        self.committed
            .iter()
            .filter(|x| {
                x.step == step
                    && x.leg == leg
                    && x.space == space
                    && same_target(x.target, target)
            })
            .count()
    }

    pub(crate) fn obstacle_exhausted(
        &self,
        step: usize,
        leg: usize,
        space: &str,
        target: Option<u32>,
    ) -> bool {
        let limit = self.tuning.obstacle_commits.min(3);
        self.count(step, leg, space) >= limit.saturating_mul(3)
            || self.count_for(step, leg, space, target) >= limit
    }

    pub(crate) fn distinct(&self, step: usize, leg: usize, space: &str, pos: [f32; 3]) -> bool {
        self.committed
            .iter()
            .filter(|x| x.step == step && x.leg == leg && x.space == space)
            .all(|x| Vec3::from(x.pos.map(f32::from_bits)).distance(Vec3::from(pos)) >= 24.)
    }

    pub(crate) fn distinct_for(
        &self,
        step: usize,
        leg: usize,
        space: &str,
        target: Option<u32>,
        pos: [f32; 3],
    ) -> bool {
        self.distinct(step, leg, space, pos)
            && self
                .committed
                .iter()
                .filter(|x| {
                    x.step == step
                        && x.leg == leg
                        && x.space == space
                        && same_target(x.target, target)
                })
                .all(|x| {
                    x.from.is_none_or(|orig| {
                        Vec3::from(orig.map(f32::from_bits)).distance(Vec3::from(pos)) >= 24.
                    })
                })
    }
}

pub fn long_leg(from: Place, goal: Place, length: f32, cfg: &AssistanceConfig) -> bool {
    matches!(from.space, Space::World(_))
        && from.space == goal.space
        && (Vec3::from(goal.pos).distance(from.pos.into()) > cfg.long_cut_min_route_len
            || (length.is_finite() && length > cfg.long_cut_min_route_len))
}

pub fn tail(points: &[[f32; 3]], mut remaining: f32) -> Option<[f32; 3]> {
    for w in points.windows(2).rev() {
        let (a, b) = (Vec3::from(w[0]), Vec3::from(w[1]));
        let len = a.distance(b);
        if len > 0. && len >= remaining {
            return Some(b.lerp(a, remaining / len).to_array());
        }
        remaining -= len;
    }
    None
}

pub fn near_side(from: [f32; 3], boundary: [f32; 3], at: [f32; 3]) -> bool {
    let b = Vec3::from(boundary).truncate();
    (Vec3::from(from).truncate() - b).dot(Vec3::from(at).truncate() - b) > 0.
}

pub fn trigger_margin(radius: f32, height: f32) -> f32 {
    // The swept-volume witness uses the circumscribed capsule radius.
    // Include the short final stride plus a support tolerance.
    radius.hypot(height * 0.5) + 16.
}

pub fn trigger_edge(shape: &TriggerShape, from: [f32; 3]) -> [f32; 3] {
    shape.nearest_inside(from, 0.)
}

// The vertical query intentionally matches Hands::put_audited. Reject a
// different snap, even if another floor at the same XY looks walkable.
pub(super) fn same_support(fixed: fnv_phys::Owner, snap: fnv_phys::Owner) -> bool {
    fixed == snap
}

pub(super) fn waiting_box(why: Reason) -> Result<Decision, String> {
    // Yield without spending the long-leg opportunity or restarting any load deadline.
    if why == Reason::Long {
        return Ok(Decision::Walk);
    }
    Err("furniture or modal input owns the player".into())
}

#[derive(Default)]
struct Rejections {
    ready: usize,
    stand: usize,
    height: usize,
    water: usize,
    support: usize,
    owner: usize,
    occupied: usize,
    boundary: usize,
    repeat: usize,
    route: usize,
    sight: usize,
    side: usize,
    layer: usize,
    overhead: usize,
    progress: usize,
    hints: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum OverheadCheck {
    /// Default open-sky guard for elevated exterior landings: rejects any roof,
    /// bridge, or upper slab within `body.height + (expected_z - feet[2]).max(0)`.
    OpenSky,
    /// Used only for the wide-footprint exterior non-door pass where the caller
    /// additionally proves a direct unobstructed first-hit ray on the target
    /// within activation reach (`<= 128u`) and verifies no horizontal slab
    /// separates `feet` from that verified hit point [design].
    TargetCanopy,
}

pub fn footing(
    phys: &mut PhysState,
    at: [f32; 3],
    expected_z: f32,
    not_on: Option<u32>,
) -> Option<[f32; 3]> {
    probe_footing(
        phys,
        at,
        expected_z,
        not_on,
        false,
        TERRAIN_RANGE,
        false,
        OverheadCheck::OpenSky,
        &mut Rejections::default(),
    )
}

const TERRAIN_RANGE: f32 = 256.;
const NON_DOOR_REF_MAX_DZ: f32 = 128.;

#[allow(clippy::too_many_arguments)]
fn probe_footing(
    phys: &mut PhysState,
    at: [f32; 3],
    expected_z: f32,
    not_on: Option<u32>,
    terrain: bool,
    max_dz: f32,
    allow_submerged_safe: bool,
    overhead: OverheadCheck,
    rejected: &mut Rejections,
) -> Option<[f32; 3]> {
    let body = phys.player.as_ref()?.params;
    if !expected_z.is_finite()
        || !at.iter().all(|x| x.is_finite())
        || !phys.ready_near(at, body.radius + 4.)
    {
        rejected.ready += 1;
        return None;
    }
    let feet = nvf_play::player::safe::stand(phys, at, not_on).or_else(|| {
        rejected.stand += 1;
        None
    })?;
    let step = body.stair_step_height.max(body.step_height) + body.skin;
    let dz = (feet[2] - expected_z).abs();
    let elevated = dz > step;
    if !dz.is_finite() || (elevated && (!terrain || dz > max_dz)) {
        rejected.layer += 1;
        rejected.height += 1;
        return None;
    }
    if !phys.water_safe(feet, feet)
        || (!allow_submerged_safe
            && phys
                .world
                .water_surface_for(feet)
                .is_some_and(|level| level - feet[2] >= body.swim_depth))
    {
        rejected.water += 1;
        return None;
    }
    let snap = phys.ground_below(feet, 60., 1000.).or_else(|| {
        rejected.support += 1;
        None
    })?;
    if (snap.point[2] + body.rest_gap(snap.shell) - feet[2]).abs() > body.skin + 0.5
        || snap.normal[2] < body.max_slope_deg.to_radians().cos()
    {
        rejected.support += 1;
        return None;
    }
    match snap.owner {
        fnv_phys::Owner::Terrain { .. } => {}
        fnv_phys::Owner::Ref {
            form_id, object, ..
        } if (!elevated || (terrain && feet[2] <= expected_z + step))
            && !phys.world.ref_object_keyframed(form_id, object)
            && !phys.doors.contains_key(&form_id) => {}
        _ => {
            rejected.support += 1;
            if elevated {
                rejected.layer += 1;
            }
            return None;
        }
    }
    // Only relax the anchor height under open sky. A bridge, roof, ceiling or
    // upper slab (even on the same static mesh) invalidates the wider search.
    if elevated && overhead == OverheadCheck::OpenSky {
        let headroom = body.height + (expected_z - feet[2]).max(0.);
        let mut ceil_filter = super::player_filter(phys);
        ceil_filter.no_dynamic = true;
        let ceil_start = [feet[0], feet[1], feet[2] + body.radius];
        let ceil_reach = (headroom - body.radius).max(body.skin);
        if phys.ground_below(feet, headroom, 12.).is_none_or(|top| {
            !same_support(top.owner, snap.owner)
                || (top.point[2] - snap.point[2]).abs() > body.skin + 0.5
        }) || phys
            .ray(ceil_start, [0., 0., 1.], ceil_reach, ceil_filter)
            .is_some()
        {
            rejected.overhead += 1;
            rejected.height += 1;
            return None;
        }
    }
    let mut filter = super::player_filter(phys);
    filter.no_dynamic = true;
    let origin = [feet[0], feet[1], feet[2] + 4.];
    if phys
        .ray(origin, [0., 0., -1.], 12., filter)
        .is_none_or(|fixed| !same_support(fixed.owner, snap.owner))
    {
        rejected.owner += 1;
        return None;
    }
    let c = phys.player.as_ref()?;
    let cap = fnv_collide::Shape::Capsule {
        a: [0., 0., body.radius + 2. * body.skin],
        b: [0., 0., body.height - body.radius],
        radius: body.radius,
    };
    let pose = fnv_collide::Iso {
        translation: feet,
        ..fnv_collide::Iso::IDENTITY
    };
    let filter = fnv_phys::Filter::excluding(c.key());
    if phys
        .world
        .queries()
        .overlap(&cap, &pose, &filter)
        .ok()
        .or_else(|| {
            rejected.occupied += 1;
            None
        })?
        .iter()
        .any(|o| {
            matches!(
                o,
                fnv_phys::Owner::Character { .. } | fnv_phys::Owner::Actor { .. }
            )
        })
    {
        rejected.occupied += 1;
        return None;
    }
    Some(feet)
}

#[derive(Clone, Copy, Debug)]
pub struct Boundary {
    pub at: Place,
    pub target: Option<FormId>,
    pub door: bool,
    pub trigger: bool,
    pub route_length: f32,
    pub tail: Option<[f32; 3]>,
}

pub struct Objective<'a> {
    pub here: Place,
    pub goal: Place,
    pub target: Option<FormId>,
    pub trigger: Option<FormId>,
    pub grid: Option<&'a fnv_nav::PathGrids>,
    pub graph: Option<&'a fnv_nav::NavGraph>,
    pub follower: Option<&'a fnv_nav::Follower>,
    pub queued: Option<super::PlannedPortalStep>,
    pub refused: &'a [(u32, String)],
}

fn point_space(game: &fnv_game::Game<'_>, id: FormId) -> Option<Place> {
    if !game.world.present(id) {
        return None;
    }
    let (cell, pos) = super::route_pose(game, id)?;
    let cell = cell?;
    let space = game
        .world
        .placed
        .world_of(cell)
        .map_or(Space::Interior(cell.0), |w| Space::World(w.0));
    pos.iter()
        .all(|v| v.is_finite())
        .then_some(Place { space, pos })
}

/// A known closed hinged door on the direct side of the objective is an
/// access ambiguity. This is a record/side test, never a sweep of the trip.
fn separates(from: [f32; 3], goal: [f32; 3], gate: [f32; 3]) -> bool {
    let a = Vec3::from(from);
    let delta = Vec3::from(goal) - a;
    let point = Vec3::from(gate);
    let t = (point - a).truncate().dot(delta.truncate()) / delta.truncate().length_squared();
    if !(0.0..=1.).contains(&t) {
        return false;
    }
    let gap = point - (a + delta * t);
    gap.truncate().length() < 96. && gap.z.abs() < 160.
}

/// Returns `true` when `from` and `to` share the same `SBSP` volume or, in an
/// interior cell, an authored enabled `PGRD` path proves directed reachability
/// across the interior subspace boundary (preserving sealed-chamber isolation) [design].
fn interior_subspace_connected(
    grid: &fnv_nav::PathGrids,
    from: Place,
    to: Place,
) -> bool {
    grid.same_subspace_places(from, to)
        || (matches!(from.space, Space::Interior(_))
            && grid.is_locally_reachable(from, to, 4096))
}

/// Resolves a dead TES4 actor's resting ragdoll center in the current space.
/// Returns `None` for non-TES4 games, living actors, cross-space targets,
/// non-finite coordinates, or unready physics cells.
pub fn resolved_dead_ragdoll_pos(
    is_oblivion: bool,
    is_dead: bool,
    same_space: bool,
    phys: &PhysState,
    id: FormId,
) -> Option<[f32; 3]> {
    if !is_oblivion || !is_dead || !same_space {
        return None;
    }
    phys.world
        .ragdoll_center(id.0)
        .filter(|c| c.iter().all(|v| v.is_finite()) && phys.ready_at(*c))
}

impl Objective<'_> {
    pub fn resolve(
        &self,
        game: &fnv_game::Game<'_>,
        phys: &PhysState,
        cfg: &AssistanceConfig,
    ) -> Result<Boundary, &'static str> {
        self.resolve_for(game, phys, cfg, false)
    }

    pub(crate) fn resolve_for(
        &self,
        game: &fnv_game::Game<'_>,
        phys: &PhysState,
        cfg: &AssistanceConfig,
        for_aim: bool,
    ) -> Result<Boundary, &'static str> {
        if game.furniture_use(FormId::PLAYER_REF).is_some()
            || game.menu.is_some()
            || game.dialogue.is_some()
            || game.front_box_state().is_some_and(|b| b.waiting())
        {
            return Err("furniture or modal input owns the player");
        }
        if !game.is_oblivion() {
            return Err("unresolved door refusal");
        }
        let refused_door = |id: FormId| self.refused.iter().any(|(d, _)| *d == id.0);
        // Refused non-teleport (hinged) `DOOR` records in the active space, or
        // unresolved refused entries, can physically separate rooms and must never
        // be bypassed. Refused load doors are passed into portal selection so an
        // unrefused alternate entrance can still be approached; refused non-door
        // barriers (e.g. traps or scripted `ACTI` gates) are checked below against
        // the resolved approach segment so a distant already-passed trap does not
        // poison unrelated rooms while separating or nearby gates still fail closed.
        if self.refused.iter().any(|(raw, _)| {
            let id = FormId(*raw);
            match game.world.placed.get(id) {
                Some(placed) => {
                    placed.teleport.is_none()
                        && game.world.forms.sig(placed.base) == Some(*b"DOOR")
                        && point_space(game, id).is_none_or(|p| p.space == self.here.space)
                }
                None => true,
            }
        }) {
            return Err("unresolved door refusal");
        }
        let here = self.here;
        let id = self.trigger.or(self.target);
        if id.is_some_and(&refused_door) {
            return Err("unresolved door refusal");
        }
        let goal = match id {
            Some(id) => {
                let mut p = point_space(game, id).ok_or("missing live target")?;
                if let Some(rag) = resolved_dead_ragdoll_pos(
                    game.is_oblivion(),
                    game.is_dead(id),
                    p.space == here.space,
                    phys,
                    id,
                ) {
                    p.pos = rag;
                }
                p
            }
            None => self.goal,
        };
        // A stance retry during `Phase::Aim` must never silently swap the target
        // to an exit load door when the target actor has already left this space.
        if for_aim && here.space != goal.space {
            return Err("target left current space");
        }
        let leg = self
            .follower
            .and_then(|f| f.path.legs.get(f.leg).map(|l| (l, f)))
            .filter(|(l, _)| l.space == here.space);
        let mut target = id;
        let mut at = goal;
        let stop = leg.and_then(|(l, f)| l.door_stops.get(f.stop).map(|s| FormId(s.door)));
        if stop.is_some_and(&refused_door) {
            return Err("unresolved door refusal");
        }
        let next = leg
            .and_then(|(l, _)| l.door)
            .or_else(|| {
                self.queued
                    .filter(|s| s.from_space == here.space)
                    .map(|s| s.door)
            })
            .filter(|d| !refused_door(FormId(d.door)));
        let source = if let Some(stop) = stop {
            Some(stop)
        } else if let Some(d) = next {
            Some(FormId(d.door))
        } else if here.space != goal.space {
            let (grid, graph) = self
                .grid
                .zip(self.graph)
                .ok_or("no directed transition evidence")?;
            let mut params = fnv_nav::PathParams {
                open_locked: true,
                opens_doors: true,
                refused_doors: self.refused.iter().map(|(d, _)| *d).collect(),
                ..default()
            };
            let secondary = super::player_portal_policy(
                grid,
                graph,
                game,
                &game.world,
                here,
                goal,
                &mut params,
                false,
            );
            let chain = if secondary.is_empty() {
                crate::navmesh::find_portal_chain(grid, graph, here, goal, &params)
            } else {
                let mut ordinary = params.clone();
                ordinary.refused_doors.extend(&secondary);
                crate::navmesh::find_portal_chain(grid, graph, here, goal, &ordinary)
                    .or_else(|| crate::navmesh::find_portal_chain(grid, graph, here, goal, &params))
            }
            .ok_or("no permitted transition")?;
            Some(FormId(chain.first().ok_or("no source door")?.1.door))
        } else {
            None
        };
        if let Some(door) = source {
            if refused_door(door) {
                return Err("unresolved door refusal");
            }
            let placed = game.world.placed.get(door).ok_or("missing source door")?;
            if placed.parent_activate_only
                || game.activation_refused(door)
                || game.player_interaction_disabled(door)
                || game.world.forms.sig(placed.base) != Some(*b"DOOR")
                || self
                    .graph
                    .is_some_and(|g| g.disabled_doors.contains(&door.0))
                || (stop.is_none()
                    && placed
                        .teleport
                        .is_none_or(|tp| !game.world.present(tp.door)))
            {
                return Err("inactive or refused source door");
            }
            target = Some(door);
            at = point_space(game, door).ok_or("unresolved live source door")?;
        }
        if at.space != here.space {
            return Err("cannot relocate across a transition");
        }
        let door = target.is_some_and(|id| {
            game.world
                .placed
                .get(id)
                .is_some_and(|r| game.world.forms.sig(r.base) == Some(*b"DOOR"))
        });
        if let Some(id) = target {
            if game.activation_refused(id) || game.player_interaction_disabled(id) {
                return Err("target interaction refused");
            }
        }
        if matches!(here.space, Space::Interior(_))
            && self
                .grid
                .is_some_and(|g| !interior_subspace_connected(g, here, at))
        {
            return Err("unresolved directed subspace boundary");
        }
        for (&raw, d) in &phys.doors {
            let gate = FormId(raw);
            if Some(gate) == target || crate::navmesh::posed_door_is_passable(d) {
                continue;
            }
            if let Some(p) = point_space(game, gate) {
                if p.space == here.space && separates(here.pos, at.pos, p.pos) {
                    return Err("closed gate on approach");
                }
            }
        }
        for &(raw, _) in self.refused {
            let barrier = FormId(raw);
            let Some(placed) = game.world.placed.get(barrier) else {
                return Err("unresolved door refusal");
            };
            if placed.teleport.is_some()
                || game.world.forms.sig(placed.base) == Some(*b"DOOR")
            {
                continue;
            }
            let Some(p) = point_space(game, barrier) else {
                return Err("unresolved door refusal");
            };
            if p.space == here.space
                && (Some(barrier) == target
                    || separates(here.pos, at.pos, p.pos)
                    || Vec3::from(p.pos).distance(here.pos.into()) < 160.
                    || Vec3::from(p.pos).distance(at.pos.into()) < 160.)
            {
                return Err("unresolved door refusal");
            }
        }
        let mut route_length = Vec3::from(here.pos).distance(at.pos.into());
        let mut last = None;
        if let Some((l, f)) = leg {
            let end = l.door_stops.get(f.stop).map_or(l.points.len(), |s| {
                s.point.saturating_add(1).min(l.points.len())
            });
            if let Some(rest) = l.points.get(f.next..end) {
                let points: Vec<_> = std::iter::once(here.pos)
                    .chain(rest.iter().copied())
                    .collect();
                let len = points
                    .windows(2)
                    .map(|w| Vec3::from(w[0]).distance(w[1].into()))
                    .sum::<f32>();
                route_length = route_length.max(len);
                if len > cfg.long_cut_min_route_len && !l.hops.iter().any(|hop| hop.point >= f.next)
                {
                    last = tail(&points, cfg.long_cut_preserve_tail);
                }
            }
        }
        Ok(Boundary {
            at,
            target,
            door,
            trigger: source.is_none() && self.trigger.is_some(),
            route_length,
            tail: last,
        })
    }
}

#[derive(Clone, Debug)]
pub struct Proposal {
    pub kind: Kind,
    pub at: Place,
    pub face: [f32; 3],
    pub reason: String,
    pub boundary: Boundary,
    pub pending_secs: f64,
}

#[derive(Debug)]
pub enum Decision {
    Walk,
    Loading,
    Refuse(String),
    Place(Proposal),
}

pub fn recoverable(error: &super::RouteFailure) -> bool {
    use super::RouteFailure::*;
    match error {
        Recovery { original, .. } => recoverable(original),
        RuntimeMiss { fallback, .. } => recoverable(fallback),
        SearchLimited { .. } | NoValidApproach { .. } | Native(_) => true,
        Blocked { .. } => error.walk_miss(),
        NoTransition { .. } | Pending(_) => false,
    }
}

/// Like [`recoverable`], but also admits an exhausted planner wait
/// (`RouteFailure::Pending`) once the caller's bounded wait budget is spent.
pub fn recoverable_wait_exhausted(error: &super::RouteFailure) -> bool {
    use super::RouteFailure::*;
    match error {
        Pending(_) => true,
        Recovery { original, .. } => recoverable_wait_exhausted(original),
        RuntimeMiss { fallback, .. } => recoverable_wait_exhausted(fallback),
        other => recoverable(other),
    }
}

/// Returns the winning plugin's verified reciprocal `XTEL` standing point in
/// `here.space` for load door `id` (requiring present `DOOR` records on both
/// sides, live pose agreement, reciprocal `XTEL -> id`, and finite coordinates).
fn verified_reciprocal_xtel(
    world: &fnv_sim::World<'_>,
    id: FormId,
    here: Place,
    door_pos: [f32; 3],
) -> Option<[f32; 3]> {
    if !world.present(id) {
        return None;
    }
    let r = world.placed.get(id)?;
    if world.forms.sig(r.base) != Some(*b"DOOR") || r.pos != door_pos {
        return None;
    }
    let cell = r.cell?;
    let placed_space = world
        .placed
        .world_of(cell)
        .map_or(Space::Interior(cell.0), |w| Space::World(w.0));
    if placed_space != here.space
        || world
            .peek(id)
            .is_some_and(|live| live.cell != r.cell || live.pos != r.pos)
    {
        return None;
    }
    let peer = r.teleport?.door;
    if !world.present(peer) {
        return None;
    }
    let other = world.placed.get(peer)?;
    if world.forms.sig(other.base) != Some(*b"DOOR")
        || world
            .peek(peer)
            .is_some_and(|live| live.cell != other.cell || live.pos != other.pos)
    {
        return None;
    }
    let reverse = other.teleport.filter(|t| t.door == id)?;
    let at = reverse.pos;
    at.iter().all(|v| v.is_finite()).then_some(at)
}

/// Returns `true` when `grid` proves `from` and `to` belong to the same enabled
/// connected `PGRD` component in `from.space`, preventing `snap_query` from
/// jumping across a sealed barrier onto a far component when the departure or
/// destination node was isolated by `DisableLinkedPathPoints` [design].
fn interior_pgrd_connected(
    grid: Option<&fnv_nav::PathGrids>,
    from: Place,
    to: Place,
) -> bool {
    let Some(g) = grid else {
        return false;
    };
    let Some(anchor) = g.nearest_point_in_space(to, 512.) else {
        return false;
    };
    crate::navmesh::bridge::door_component_connected(g, from, anchor)
}

/// Returns `true` when an interior load door's verified reciprocal `XTEL`
/// landing is either on the player's direct `near_side` or proven reachable
/// from `here` by the cell's authored enabled `PGRD` graph (handling wraparound
/// interior staircases without bypassing disconnected rooms or sealed chambers)
/// [design].
fn interior_reciprocal_side_ok(
    grid: Option<&fnv_nav::PathGrids>,
    here: Place,
    door_pos: [f32; 3],
    landing: [f32; 3],
) -> bool {
    near_side(here.pos, door_pos, landing)
        || interior_pgrd_connected(
            grid,
            here,
            Place {
                space: here.space,
                pos: landing,
            },
        )
}

/// Returns `true` when a static horizontal ceiling/floor slab directly above
/// `origin` blocks vertical ascent up to `top_z` [design].
fn overhead_slab_between(phys: &mut PhysState, origin: [f32; 3], top_z: f32) -> bool {
    let body = nvf_play::player::safe::params(phys);
    let start_z = origin[2] + body.skin + 1.0;
    let reach = top_z - start_z;
    if reach <= body.skin {
        return false;
    }
    let mut ceil_filter = super::player_filter(phys);
    ceil_filter.no_dynamic = true;
    phys.ray([origin[0], origin[1], start_z], [0., 0., 1.], reach, ceil_filter)
        .is_some()
}

/// Returns the winning plugin's reciprocal `XTEL` standing landing on this
/// side of a load door when its pivot sits above floor height:
/// - exterior load doors up to `TALL_EXTERIOR_DOOR_MAX_RISE` (`560u`) and `260u` horizontal;
/// - interior load doors up to `2 * body_height` and `128u` horizontal, either on the
///   player's `near_side` of the doorway or proven reachable from `here` via the cell's
///   authored enabled `PGRD` graph,
/// without bypassing live collision, subspace, or sightline checks [design].
fn reciprocal_door_landing(
    world: &fnv_sim::World<'_>,
    grid: Option<&fnv_nav::PathGrids>,
    id: FormId,
    here: Place,
    door_pos: [f32; 3],
    stair_step: f32,
    body_height: f32,
) -> Option<[f32; 3]> {
    let at = verified_reciprocal_xtel(world, id, here, door_pos)?;
    let rise = door_pos[2] - at[2];
    let horiz = (door_pos[0] - at[0]).hypot(door_pos[1] - at[1]);
    let (max_rise, max_horiz, side_ok) = match here.space {
        Space::World(_) => (super::routing::TALL_EXTERIOR_DOOR_MAX_RISE, 260.0, true),
        Space::Interior(_) => (
            2.0 * body_height,
            128.0,
            interior_reciprocal_side_ok(grid, here, door_pos, at),
        ),
    };
    (side_ok && rise > stair_step && rise <= max_rise && horiz <= max_horiz).then_some(at)
}

/// Returns the player's verified floor elevation when a nearby interior
/// non-door interaction reference sits on a raised surface (table, counter,
/// beam, pedestal, or hollow well rim) within standing interaction height
/// (`stair_step < dz <= 96u`) above `here.pos[2]`, backed by either:
/// 1. Solid support directly beneath `center` within `36u` above the player's
///    own floor (`support_z > here.pos[2] + stair_step * 0.5`), or
/// 2. Real physical collision belonging to `target_id` overlapping the local
///    neighborhood of `center`.
///
/// Strictly rejects floating unsupported references, distant references
/// (`> 512u`), upper-storey references (`dz > 96u`), and targets separated
/// from `here` by an overhead floor slab [design].
fn interior_raised_ref_floor(
    phys: &mut PhysState,
    here: Place,
    center: [f32; 3],
    target_id: FormId,
    stair_step: f32,
) -> Option<f32> {
    if !matches!(here.space, Space::Interior(_)) {
        return None;
    }
    let dz = center[2] - here.pos[2];
    if !(dz > stair_step && dz <= 96.0)
        || Vec3::from(here.pos).distance(Vec3::from(center)) > 512.0
        || !phys.ready_at(here.pos)
        || !phys.ready_at(center)
    {
        return None;
    }
    let body = nvf_play::player::safe::params(phys);
    let player_floor = phys.ground_below(here.pos, 16.0, 24.0)?;
    if (player_floor.point[2] + body.rest_gap(player_floor.shell) - here.pos[2]).abs()
        > body.skin + 4.0
    {
        return None;
    }
    if overhead_slab_between(phys, here.pos, center[2]) {
        return None;
    }
    let supported_above_floor = phys
        .ground_below(center, 16.0, 36.0)
        .is_some_and(|hit| hit.point[2] > here.pos[2] + stair_step * 0.5);
    let has_target_collider = phys.world.ref_collision_box(target_id.0).is_some_and(|(lo, hi)| {
        lo.iter().all(|v| v.is_finite())
            && hi.iter().all(|v| v.is_finite())
            && (lo[0] - 32.0..=hi[0] + 32.0).contains(&center[0])
            && (lo[1] - 32.0..=hi[1] + 32.0).contains(&center[1])
            && lo[2] <= center[2] + 32.0
            && hi[2] >= here.pos[2]
    });
    (supported_above_floor || has_target_collider).then_some(here.pos[2])
}

/// Verifies that a wide-footprint or tall exterior non-door reference (such as
/// a shrine, altar, or monument) exposes its own physical collision surface
/// within player activation reach (`<= 128u`) from `feet`, returning the
/// unobstructed first-hit world point to aim at without ignoring any walls,
/// closed doors, or actors [design].
fn wide_exterior_target_surface(
    phys: &mut PhysState,
    feet: [f32; 3],
    center: [f32; 3],
    id: FormId,
    body_height: f32,
) -> Option<[f32; 3]> {
    const REACH: f32 = 128.0;
    let dir2 = (Vec3::from(center) - Vec3::from(feet))
        .truncate()
        .try_normalize()?;
    let mut filter = fnv_phys::Filter::default();
    filter.exclude_layers.insert(fnv_phys::layers::TRIGGER);
    let eye = [feet[0], feet[1], feet[2] + nvf_play::player::EYE_HEIGHT];
    let chest = [feet[0], feet[1], feet[2] + 60.0];
    let low_target = [center[0], center[1], feet[2] + 36.0];
    let mid_probe = phys.world.ref_collision_middle(id.0).map(|mid| {
        let clamped = [
            mid[0],
            mid[1],
            mid[2].clamp(feet[2] + 24.0, feet[2] + body_height),
        ];
        (
            eye,
            (Vec3::from(clamped) - Vec3::from(eye))
                .normalize_or(dir2.extend(0.))
                .to_array(),
        )
    });
    let probes = [
        (eye, [dir2.x, dir2.y, 0.0]),
        (chest, [dir2.x, dir2.y, 0.0]),
        (
            eye,
            (Vec3::from(center) - Vec3::from(eye))
                .normalize_or(dir2.extend(0.))
                .to_array(),
        ),
        (
            chest,
            (Vec3::from(center) - Vec3::from(chest))
                .normalize_or(dir2.extend(0.))
                .to_array(),
        ),
        (
            eye,
            (Vec3::from(low_target) - Vec3::from(eye))
                .normalize_or(dir2.extend(0.))
                .to_array(),
        ),
    ];
    for (origin, dir) in probes.into_iter().chain(mid_probe) {
        if let Some(hit) = phys.ray(origin, dir, REACH, filter.clone()).filter(|hit| {
            matches!(hit.owner, fnv_phys::Owner::Ref { form_id, .. } if form_id == id.0)
                && hit.point.iter().all(|v| v.is_finite())
                && hit.point[2] - feet[2] <= body_height + 48.0
        }) {
            return Some(hit.point);
        }
    }
    None
}

struct CandidateRing {
    raw: Vec3,
    dir: Vec2,
    support_z: f32,
    lifts: &'static [f32],
    terrain: bool,
    max_dz: f32,
    wide_exterior: bool,
}

impl MovementSupervisor {
    pub fn rev2_frame(&mut self, wall: f64, sim: f64, playable: bool) {
        if let Some(state) = &mut self.rev2 {
            state.wall = if playable { wall } else { 0. };
            state.simulation = if playable { sim } else { 0. };
            state.playable = playable;
        }
    }
    pub fn rev2_reason(
        &mut self,
        step: usize,
        leg: usize,
        here: Place,
        goal: Place,
        actionable: bool,
        eligible: bool,
    ) -> Option<Reason> {
        let cfg = *self.config();
        let state = self.rev2.as_mut()?;
        let key = (step, leg, here.space);
        if state.key != Some(key) {
            state.key = Some(key);
            state.clock = Clock::default();
            state.loading = None;
            state.attempted_cut = false;
        }
        if !eligible || !state.playable {
            return None;
        }
        if let Some((why, _, _)) = &state.loading {
            return Some(*why);
        }
        if !state.attempted_cut
            && matches!(here.space, Space::World(_))
            && (here.space != goal.space || long_leg(here, goal, 0., &cfg) || actionable)
        {
            return Some(Reason::Long);
        }
        state.clock.advance(
            std::mem::take(&mut state.wall),
            std::mem::take(&mut state.simulation),
            true,
            actionable,
            here.pos,
            &state.tuning,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn destination(
        &mut self,
        step: usize,
        leg: usize,
        why: Reason,
        cause: &str,
        here: Place,
        goal: Boundary,
        phys: &mut PhysState,
        grid: Option<&fnv_nav::PathGrids>,
        triggers: &nvf_play::script_trigger::Triggers,
    ) -> Decision {
        self.destination_in_world(
            step, leg, why, cause, here, goal, phys, grid, triggers, None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn destination_in_world(
        &mut self,
        step: usize,
        leg: usize,
        why: Reason,
        cause: &str,
        here: Place,
        goal: Boundary,
        phys: &mut PhysState,
        grid: Option<&fnv_nav::PathGrids>,
        triggers: &nvf_play::script_trigger::Triggers,
        world: Option<&fnv_sim::World<'_>>,
    ) -> Decision {
        self.destination_with_actors(
            step, leg, why, cause, here, goal, phys, grid, triggers, world, &[],
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn destination_with_actors(
        &mut self,
        step: usize,
        leg: usize,
        why: Reason,
        cause: &str,
        here: Place,
        goal: Boundary,
        phys: &mut PhysState,
        grid: Option<&fnv_nav::PathGrids>,
        triggers: &nvf_play::script_trigger::Triggers,
        world: Option<&fnv_sim::World<'_>>,
        live_actors: &[[f32; 3]],
    ) -> Decision {
        let cfg = *self.config();
        let Some(state) = self.rev2.as_mut() else {
            return Decision::Walk;
        };
        if !state.playable
            || here.space != goal.at.space
            || phys.player.is_none()
            || phys.moved_within
            || phys.player_script_vel.axes.iter().any(Option::is_some)
        {
            return Decision::Refuse("not in freely controlled play".into());
        }
        let space = super::supervisor::space_label(here.space);
        let target_id = goal.target.map(|id| id.0);
        let committed = state.count_for(step, leg, &space, target_id);
        if state.obstacle_exhausted(step, leg, &space, target_id) {
            return Decision::Refuse("unchanged obstacle commit limit".into());
        }
        if why == Reason::Long {
            if !long_leg(here, goal.at, goal.route_length, &cfg) {
                state.attempted_cut = true;
                return Decision::Walk;
            }
            state.attempted_cut = true;
        }
        let (_, since, original) = state
            .loading
            .get_or_insert_with(|| (why, std::time::Instant::now(), cause.to_owned()));
        let elapsed = since.elapsed().as_secs_f64();
        let original = original.clone();
        if elapsed > state.tuning.load_seconds {
            state.loading = None;
            return Decision::Refuse(format!("{original}: local collision load deadline"));
        }
        let mut kind = match why {
            Reason::Long => Kind::TravelCut,
            Reason::Aim => Kind::StanceRetry,
            _ => Kind::ApproachRelocation,
        };
        let mut anchors = Vec::with_capacity(2);
        if why == Reason::Long {
            if let Some(tail) = goal.tail {
                anchors.push((tail, true));
            }
        }
        anchors.push((goal.at.pos, false));
        let mut rejected = Rejections::default();
        for (mut center, is_tail) in anchors {
            if !center.iter().all(|v| v.is_finite() && v.abs() < 1.0e8) {
                continue;
            }
            if let Space::World(world) = here.space {
                if !phys.request_actor_collision(world, center, 384.) {
                    if is_tail && elapsed > state.tuning.load_seconds * 0.5 {
                        kind = Kind::ApproachRelocation;
                        continue;
                    }
                    return Decision::Loading;
                }
            }
            if !is_tail && goal.trigger {
                let Some(shapes) = goal.target.and_then(|id| triggers.shapes_of(id)) else {
                    return Decision::Loading;
                };
                let Some(edge) = shapes
                    .iter()
                    .map(|s| trigger_edge(s, here.pos))
                    .min_by(|a, b| {
                        Vec3::from(*a)
                            .distance_squared(here.pos.into())
                            .total_cmp(&Vec3::from(*b).distance_squared(here.pos.into()))
                    })
                else {
                    return Decision::Loading;
                };
                center = edge;
            }
            let mut boundary = goal;
            if is_tail {
                boundary.target = None;
                boundary.door = false;
                boundary.trigger = false;
            }
            let at = Place {
                pos: center,
                ..here
            };
            // On a fresh close-range miss the known player floor, not a
            // shelf or raised handle, identifies the approach layer.
            let support_z =
                if why == Reason::Aim && Vec3::from(center).distance(here.pos.into()) <= 512. {
                    here.pos[2]
                } else {
                    center[2]
                };
            let body = nvf_play::player::safe::params(phys);
            let stair_step = body.stair_step_height.max(body.step_height) + body.skin;
            let margin = trigger_margin(body.radius, body.height);
            let coordinate = boundary.target.is_none()
                && !boundary.door
                && !boundary.trigger
                && why != Reason::Aim;
            let non_door_ref = boundary.target.is_some()
                && !boundary.door
                && !boundary.trigger
                && why != Reason::Aim;
            let terrain =
                matches!(here.space, Space::World(_)) && why != Reason::Aim && !boundary.trigger;
            let max_dz = if non_door_ref {
                if (here.pos[2] - center[2]).abs() <= 48. {
                    64.
                } else {
                    NON_DOOR_REF_MAX_DZ
                }
            } else {
                TERRAIN_RANGE
            };
            let lifts: &'static [f32] = if terrain && non_door_ref {
                &[0., 32., -32., 96., -96.]
            } else if terrain {
                &[0., 32., -32., 96., -96., 192., -192.]
            } else {
                &[0., 24., -24.]
            };
            let radii: &[f32] = if is_tail {
                &[0., 48., 96.]
            } else if coordinate {
                &[0., 40., 72., 96., 140.]
            } else if goal.trigger {
                &[margin, margin + 32., margin + 64.]
            } else if goal.door {
                &[56., 80., 108., 136.]
            } else if why == Reason::Aim {
                &[76., 96., 120., 56.]
            } else {
                // Stay outside `body.radius * 2` (44u) so unspawned actor targets
                // never trip `live_landing`'s logical occupancy guard on ring 0.
                &[56., 72., 96., 140.]
            };
            let delta = (Vec3::from(here.pos) - Vec3::from(center))
                .truncate()
                .try_normalize()
                .unwrap_or(Vec2::X);
            // A reciprocal landing or collision-derived stance is only a candidate.
            // Keep the live pivot for access, side, sight, and facing.
            let hint = boundary
                .target
                .zip(grid)
                .filter(|_| !boundary.trigger && why != Reason::Aim)
                .and_then(|(id, g)| {
                    if boundary.door {
                        crate::navmesh::load_door_approach(world?, phys, g, here, at, id)
                    } else {
                        // For a raised interaction pivot, require independent evidence
                        // of the local layer. A target surface alone cannot select a storey.
                        let p = crate::navmesh::interaction_approach(phys, g, here, at, id, 100.)?;
                        ((p.pos[2] - center[2]).abs() <= stair_step
                            || (Vec3::from(here.pos).distance(Vec3::from(p.pos)) <= 512.
                                && (p.pos[2] - here.pos[2]).abs() <= stair_step))
                            .then_some(p)
                    }
                })
                .filter(|p| p.space == here.space && p.pos.iter().all(|v| v.is_finite()));
            let reciprocal_landing = (!boundary.trigger && why != Reason::Aim && boundary.door)
                .then(|| boundary.target.zip(world))
                .flatten()
                .and_then(|(id, w)| {
                    reciprocal_door_landing(w, grid, id, here, center, stair_step, body.height)
                });
            let raised_interior_floor = (non_door_ref && hint.is_none())
                .then_some(boundary.target)
                .flatten()
                .and_then(|id| interior_raised_ref_floor(phys, here, center, id, stair_step));
            let ring_support_z = reciprocal_landing
                .map(|pos| pos[2])
                .or(raised_interior_floor)
                .unwrap_or(support_z);
            let is_load_door = boundary.door
                && world.is_some_and(|w| {
                    boundary
                        .target
                        .and_then(|id| w.placed.get(id))
                        .is_some_and(|r| r.teleport.is_some())
                });
            let exterior_load_door = matches!(here.space, Space::World(_)) && is_load_door;
            let submerged_load_door = is_load_door
                && !boundary.trigger
                && !is_tail
                && phys.water_safe(center, center)
                && phys
                    .world
                    .water_surface_for(center)
                    .is_some_and(|level| level - center[2] >= body.swim_depth);
            let enforce_near_side = boundary.trigger || (boundary.door && !exterior_load_door);
            let side_anchor = if matches!(here.space, Space::Interior(_))
                && is_load_door
                && !boundary.trigger
                && why != Reason::Aim
            {
                boundary
                    .target
                    .zip(world)
                    .and_then(|(id, w)| verified_reciprocal_xtel(w, id, here, center))
                    .filter(|&pos| {
                        (center[0] - pos[0]).hypot(center[1] - pos[1]) <= 128.0
                            && (center[2] - pos[2]).abs() <= 2.0 * body.height
                            && interior_reciprocal_side_ok(grid, here, center, pos)
                    })
                    .unwrap_or(here.pos)
            } else {
                here.pos
            };
            let ring_delta = (Vec3::from(side_anchor) - Vec3::from(center))
                .truncate()
                .try_normalize()
                .unwrap_or(delta);
            rejected.hints += usize::from(hint.is_some() || reciprocal_landing.is_some());
            let rings = radii.iter().flat_map(|&radius| {
                [0., 1., -1., 2., -2., 3., -3., 4., -4., 5., -5., 6.]
                    .into_iter()
                    .filter(move |&turn| radius != 0. || turn == 0.)
                    .map(move |turn| {
                        let dir =
                            Vec2::from_angle(turn * std::f32::consts::FRAC_PI_6).rotate(ring_delta);
                        CandidateRing {
                            raw: Vec3::from(center) + (dir * radius).extend(0.),
                            dir,
                            support_z: ring_support_z,
                            lifts,
                            terrain,
                            max_dz,
                            wide_exterior: false,
                        }
                    })
            });
            let seed = hint
                .map(|p| {
                    let raw = Vec3::from(p.pos);
                    let dir = (raw - Vec3::from(center))
                        .truncate()
                        .normalize_or(ring_delta);
                    CandidateRing {
                        raw,
                        dir,
                        support_z: p.pos[2],
                        lifts: &[0.][..],
                        terrain: false,
                        max_dz: TERRAIN_RANGE,
                        wide_exterior: false,
                    }
                })
                .or_else(|| {
                    reciprocal_landing.map(|pos| {
                        let raw = Vec3::from(pos);
                        let dir = (raw - Vec3::from(center))
                            .truncate()
                            .normalize_or(ring_delta);
                        CandidateRing {
                            raw,
                            dir,
                            support_z: pos[2],
                            lifts: &[0., 24., -24.][..],
                            terrain: matches!(here.space, Space::World(_)),
                            max_dz: TERRAIN_RANGE,
                            wide_exterior: false,
                        }
                    })
                });
            let wide_exterior_collider = (terrain && non_door_ref)
                .then_some(boundary.target)
                .flatten()
                .and_then(|id| phys.world.ref_collision_box(id.0))
                .is_some_and(|(lo, hi)| {
                    lo.iter().all(|v| v.is_finite())
                        && hi.iter().all(|v| v.is_finite())
                        && ((hi[0] - lo[0]).max(hi[1] - lo[1]) > 96.0
                            || center[2] - lo[2] > stair_step)
                });
            const WIDE_EXTERIOR_RADII: &[f32] = &[96., 128., 164., 200., 240., 288., 340.];
            const WIDE_EXTERIOR_LIFTS: &[f32] = &[0., -64., -128., -256., -384., -480.];
            let wide_rings = wide_exterior_collider
                .then_some(WIDE_EXTERIOR_RADII)
                .into_iter()
                .flatten()
                .flat_map(|&radius| {
                    [0., 1., -1., 2., -2., 3., -3., 4., -4., 5., -5., 6.]
                        .into_iter()
                        .map(move |turn| {
                            let dir =
                                Vec2::from_angle(turn * std::f32::consts::FRAC_PI_6).rotate(delta);
                            CandidateRing {
                                raw: Vec3::from(center) + (dir * radius).extend(0.),
                                dir,
                                support_z: center[2],
                                lifts: WIDE_EXTERIOR_LIFTS,
                                terrain: true,
                                max_dz: super::routing::TALL_EXTERIOR_DOOR_MAX_RISE,
                                wide_exterior: true,
                            }
                        })
                });
            for cand in seed.into_iter().chain(rings).chain(wide_rings) {
                if enforce_near_side && !near_side(side_anchor, center, cand.raw.to_array()) {
                    rejected.side += 1;
                    rejected.boundary += 1;
                    continue;
                }
                let overhead = if cand.wide_exterior {
                    OverheadCheck::TargetCanopy
                } else {
                    OverheadCheck::OpenSky
                };
                for &lift in cand.lifts {
                    let trial = cand.raw.with_z(cand.support_z + lift).to_array();
                    let Some(feet) = probe_footing(
                        phys,
                        trial,
                        cand.support_z,
                        boundary.target.map(|id| id.0),
                        cand.terrain,
                        cand.max_dz,
                        submerged_load_door,
                        overhead,
                        &mut rejected,
                    ) else {
                        continue;
                    };
                    if live_actors.iter().any(|&actor| {
                        let d = Vec3::from(actor) - Vec3::from(feet);
                        d.truncate().length() < body.radius * 2. && d.z.abs() < body.height
                    }) {
                        rejected.occupied += 1;
                        continue;
                    }
                    let landed = Place { pos: feet, ..here };
                    if grid.is_some_and(|g| {
                        (matches!(here.space, Space::Interior(_))
                            && !interior_subspace_connected(g, here, landed))
                            || !g.segment_respects_subspaces_places(landed, at)
                    }) {
                        rejected.boundary += 1;
                        continue;
                    }
                    if matches!(here.space, Space::Interior(_))
                        && feet[2] > here.pos[2] + stair_step
                        && !interior_pgrd_connected(grid, here, landed)
                        && overhead_slab_between(phys, here.pos, feet[2])
                    {
                        rejected.overhead += 1;
                        rejected.layer += 1;
                        continue;
                    }
                    let delta = Vec3::from(feet) - Vec3::from(here.pos);
                    if delta.truncate().length() < 24.
                        || !state.distinct_for(step, leg, &space, target_id, feet)
                    {
                        rejected.repeat += 1;
                        continue;
                    }
                    // Distinct bearings around the same pivot need not advance a pending walk.
                    if why == Reason::Pending && committed > 0 {
                        let distance = |pos: [f32; 3]| {
                            (Vec3::from(pos) - Vec3::from(center)).truncate().length()
                        };
                        let next = distance(feet) + state.tuning.stall_min_progress;
                        if next > distance(here.pos)
                            || state.committed.iter().any(|old| {
                                old.step == step
                                    && old.leg == leg
                                    && old.space == space
                                    && same_target(old.target, target_id)
                                    && next > distance(old.pos.map(f32::from_bits))
                            })
                        {
                            rejected.progress += 1;
                            continue;
                        }
                    }
                    let body = nvf_play::player::safe::params(phys);
                    let feet_submerged = submerged_load_door
                        && phys
                            .world
                            .water_surface_for(feet)
                            .is_some_and(|level| level - feet[2] >= body.swim_depth);
                    let stride_ok = |phys: &mut PhysState, step: Vec2| {
                        let end = (Vec3::from(feet) + (step * 8.).extend(0.)).to_array();
                        if !phys.ready_near(end, body.radius)
                            || !phys.water_safe(feet, end)
                            || triggers.volumes().any(|s| {
                                super::swept_trigger_intersects(
                                    s,
                                    feet,
                                    end,
                                    body.radius,
                                    body.height,
                                )
                            })
                        {
                            return false;
                        }
                        if super::safe_walk(phys, feet, end) {
                            return true;
                        }
                        if feet_submerged
                            && phys
                                .world
                                .water_surface_for(end)
                                .is_some_and(|level| level - end[2] >= body.swim_depth)
                        {
                            let mut filter = super::player_filter(phys);
                            filter.no_dynamic = false;
                            return phys
                                .world
                                .queries_no_hitvol()
                                .sweep_capsule(feet, end, body.radius, body.height, &filter)
                                .is_none();
                        }
                        false
                    };
                    let dir = cand.dir;
                    let forward_end = (Vec3::from(feet) - (dir * 8.).extend(0.)).to_array();
                    let forward_trigger_hit = triggers.volumes().any(|s| {
                        super::swept_trigger_intersects(
                            s,
                            feet,
                            forward_end,
                            body.radius,
                            body.height,
                        )
                    });
                    let mobile = if forward_trigger_hit {
                        false
                    } else if stride_ok(phys, -dir) {
                        true
                    } else if !boundary.trigger && !coordinate && !is_tail {
                        let left = Vec2::new(-dir.y, dir.x);
                        stride_ok(phys, left) || stride_ok(phys, -left)
                    } else {
                        false
                    };
                    if !mobile {
                        rejected.route += 1;
                        continue;
                    }
                    let face = if cand.wide_exterior {
                        let Some(hit_point) = boundary.target.and_then(|id| {
                            wide_exterior_target_surface(phys, feet, center, id, body.height)
                        }) else {
                            rejected.sight += 1;
                            continue;
                        };
                        let slab_top = hit_point[2].max(feet[2] + body.height);
                        let slab_reach = (slab_top - (feet[2] + body.radius)).max(0.0);
                        if slab_reach > body.skin {
                            let mut ceil_filter = super::player_filter(phys);
                            ceil_filter.no_dynamic = true;
                            if phys
                                .ray(
                                    [feet[0], feet[1], feet[2] + body.radius],
                                    [0., 0., 1.],
                                    slab_reach,
                                    ceil_filter,
                                )
                                .is_some()
                            {
                                rejected.overhead += 1;
                                rejected.height += 1;
                                continue;
                            }
                        }
                        hit_point
                    } else {
                        let direct_clear =
                            crate::steering::interaction_clear(phys, feet, center, boundary.target);
                        let tall_door_clear = exterior_load_door
                            && center[2] - feet[2] > stair_step
                            && boundary.target.is_some_and(|id| {
                                super::routing::tall_door_first_hit(phys, feet, center, id)
                            });
                        if !coordinate
                            && !is_tail
                            && !boundary.trigger
                            && !direct_clear
                            && !tall_door_clear
                            && !boundary.target.is_some_and(|id| {
                                let eye = (Vec3::from(feet)
                                    + Vec3::Z * nvf_play::player::EYE_HEIGHT)
                                    .to_array();
                                // Keep intervening actors and solids in the query. Only a real
                                // first hit can nominate this stance for the ordinary picker.
                                if boundary.door {
                                    why == Reason::Aim && super::has_surface(phys, id, eye, None)
                                } else {
                                    let mut filter = fnv_phys::Filter::default();
                                    filter.exclude_layers.insert(fnv_phys::layers::TRIGGER);
                                    crate::navmesh::visible_interaction_surface(
                                        phys,
                                        id,
                                        eye,
                                        center,
                                        180.,
                                        filter,
                                    )
                                }
                            })
                        {
                            rejected.sight += 1;
                            continue;
                        }
                        if tall_door_clear && !direct_clear && center[2] - feet[2] > 144. {
                            [center[0], center[1], feet[2] + 60.]
                        } else {
                            center
                        }
                    };
                    state.loading = None;
                    return Decision::Place(Proposal {
                        kind,
                        at: Place { pos: feet, ..here },
                        face,
                        reason: original,
                        boundary: goal,
                        pending_secs: state.clock.pending,
                    });
                }
            }
            if is_tail {
                kind = Kind::ApproachRelocation;
            }
        }
        state.loading = None;
        let Rejections {
            ready,
            stand,
            height,
            water,
            support,
            owner,
            occupied,
            boundary,
            repeat,
            route,
            sight,
            side,
            layer,
            overhead,
            progress,
            hints,
        } = rejected;
        let subspace = boundary - side;
        let anchor = if goal.trigger {
            "trigger"
        } else if goal.door {
            "door"
        } else if goal.target.is_some() {
            "reference"
        } else {
            "coordinate"
        };
        Decision::Refuse(format!("{original}: no supported permitted approach (ready={ready} stand={stand} height={height} water={water} support={support} owner={owner} occupied={occupied} boundary={boundary} repeat={repeat} route={route} sight={sight}) anchor={anchor} hints={hints} side={side} subspace={subspace} layer={layer} overhead={overhead} progress={progress}"))
    }
}

impl Reason {
    pub fn description(self) -> &'static str {
        match self {
            Self::Long => "long exterior leg after native travel opportunity",
            Self::Snag => "insufficient net physical progress",
            Self::Hard => "no actionable route",
            Self::Pending => "planner pending without an actionable segment",
            Self::Aim => "fresh target occlusion",
        }
    }
}

impl Proposal {
    pub fn witness(&self, before: u64, after: u64) -> super::supervised::SegmentWitness {
        super::supervised::SegmentWitness {
            geometry_loaded: true,
            geometry_revision_matches: before != 0 && before == after,
            sweep_and_landing_safe: true,
            crosses_door_or_portal: false,
            crosses_protected_boundary: false,
            crosses_final_interaction_stance: false,
            dangerous_water_or_hazard: false,
            landing: self.at,
        }
    }
}

/// A delegated walk owns its own update. The parent must not interpret
/// its missing follower as pending work or measure the child's motion.
pub fn owns_walk_clock(errand: bool, side: bool, step: bool, exit_to_world: bool) -> bool {
    !(errand || side || step || exit_to_world)
}

impl MovementSupervisor {
    /// Only the caller that already failed ordinary navigation can terminate
    /// the walk. A load started by a hard failure may finish on a proactive poll.
    pub fn walk_refusal(
        &mut self,
        hard: Option<&str>,
        why: Reason,
        error: String,
    ) -> Option<String> {
        if hard.is_some() {
            return Some(error);
        }
        if let Some(state) = &mut self.rev2 {
            state.loading = None;
            state.clock = Clock::default();
            state.wall = 0.;
            state.simulation = 0.;
            state.attempted_cut |= why == Reason::Long;
        }
        info!("pilot: proactive {why:?} relocation refused, resuming ordinary walk: {error}");
        None
    }

    pub fn drop_cut(&mut self) {
        if let Some(s) = &mut self.rev2 {
            s.loading = None;
            s.attempted_cut = true;
        }
    }
    pub fn settle_rev2(&mut self) -> bool {
        self.rev2
            .as_mut()
            .is_some_and(|s| std::mem::take(&mut s.settle))
    }
    #[allow(clippy::too_many_arguments)]
    pub fn authorize_destination(
        &mut self,
        step: usize,
        leg: usize,
        op: &str,
        secs: f64,
        here: Place,
        prop: &Proposal,
        revision: u64,
        hp: Option<f32>,
        safety: &super::SafetyContext,
    ) -> Result<super::InterventionIntent, String> {
        let b = prop.boundary;
        self.request_intervention(step,leg,op,prop.kind,&prop.reason,secs,here,prop.at,
            Some(b.route_length),revision,hp,safety,serde_json::json!({
                "policy_revision":2, "boundary_pos":b.at.pos,"target_ref":b.target.map(|r|r.0),
                "permitted_side":if b.door {"source_door"} else if b.trigger {"outside_trigger"} else {"same_space"},
                "pending_seconds":prop.pending_secs,"route_length":b.route_length,
                "local_checks":["ready_cells","walkable_static_floor","placement_snap","capsule","actors","water","triggers","local_stride"],
                "facing":prop.face
            })).map_err(|e|format!("{}: destination refused {e:?}",prop.reason))
    }
}

/// Collision can stream ahead of script and actor updates. Do not infer an
/// empty destination from a yet-unpublished trigger or actor volume.
/// Classifies whether `id` is a live, present, living actor using the same
/// runtime rule as `SimState::is_actor` (placed `ACHR`/`ACRE`, materialized
/// TES4 `REFR -> LVLC`, or dynamically created `0xFF...` actor via live
/// `world.peek(id)` base signature) without requiring a static `placed` entry.
fn is_live_actor(game: &fnv_game::Game<'_>, id: FormId) -> bool {
    if id == FormId::PLAYER_REF || !game.world.present(id) || game.is_dead(id) {
        return false;
    }
    let placed = game.world.placed.get(id);
    let created = id
        .is_dynamic()
        .then(|| game.world.peek(id).and_then(|s| game.world.forms.sig(s.base)))
        .flatten();
    nvf_play::sim::actor_ref(placed.map(|p| p.sig), created)
        || placed
            .and_then(|p| nvf_play::sim::SimState::materialized_lvlc_actor(&game.world, p))
            .is_some()
}

/// Collision can stream ahead of script and actor updates. Do not infer an
/// empty destination from a yet-unpublished trigger or actor volume.
pub fn live_landing(
    rt: &nvf_play::script::Runtime,
    phys: &PhysState,
    here: Place,
    proposal: &Proposal,
) -> Result<(), String> {
    let game = &rt.game;
    let at = proposal.at;
    let refs = game.world.placed;
    let cell = match at.space {
        Space::Interior(cell) => FormId(cell),
        Space::World(world) => refs
            .world_cell_at(FormId(world), at.pos)
            .ok_or("missing destination cell")?,
    };
    let body = nvf_play::player::safe::params(phys);
    for pos in collect_live_actors(game, at.space, &[at.pos], proposal.boundary.target) {
        let delta = Vec3::from(pos) - Vec3::from(at.pos);
        if delta.truncate().length() < body.radius * 2. && delta.z.abs() < body.height {
            return Err("occupied actor stance".into());
        }
    }
    for &id in refs.by_cell.get(&cell).into_iter().flatten() {
        if id == FormId::PLAYER_REF || !game.world.present(id) {
            continue;
        }
        let Some(reference) = refs.get(id) else {
            continue;
        };
        let Some(pos) = point_space(game, id).filter(|p| p.space == at.space) else {
            continue;
        };
        if Some(id) != proposal.boundary.target
            && game.world.forms.sig(reference.base) == Some(*b"DOOR")
            && reference.teleport.is_none()
            && separates(here.pos, at.pos, pos.pos)
            && !phys
                .doors
                .get(&id.0)
                .is_some_and(crate::navmesh::posed_door_is_passable)
            && !game.world.peek(id).is_some_and(|s| s.open)
        {
            return Err("closed door separates destination".into());
        }
    }
    for &id in game.data.scripted_by_cell.get(&cell).into_iter().flatten() {
        if game.world.present(id)
            && super::TriggerContact::for_move(rt, id).target.is_some()
            && rt.triggers.shapes_of(id).is_none()
        {
            return Err("unresolved destination trigger".into());
        }
    }
    Ok(())
}

/// Shared runtime actor collector used identically by `plan_live` ring search
/// and `live_landing`. Merges static `placed.by_cell` with runtime moved-in and
/// dynamically created (`0xFF...`) references from `world.changed_in_cell`,
/// deduplicates IDs, and excludes moved-out, disabled, deleted, and dead actors.
fn collect_live_actors(
    game: &fnv_game::Game<'_>,
    space: Space,
    anchors: &[[f32; 3]],
    target: Option<FormId>,
) -> Vec<[f32; 3]> {
    let refs = game.world.placed;
    let mut cells = Vec::new();
    let mut push_cell = |cell: FormId| {
        if !cells.contains(&cell) {
            cells.push(cell);
        }
    };
    match space {
        Space::Interior(cell) => push_cell(FormId(cell)),
        Space::World(world) => {
            let w = FormId(world);
            if let Some(&pers) = refs.world_persistent.get(&w) {
                push_cell(pers);
            }
            for &anchor in anchors {
                if !anchor.iter().all(|v| v.is_finite()) {
                    continue;
                }
                for dx in [-4096., 0., 4096.] {
                    for dy in [-4096., 0., 4096.] {
                        if let Some(cell) =
                            refs.world_cell_at(w, [anchor[0] + dx, anchor[1] + dy, anchor[2]])
                        {
                            push_cell(cell);
                        }
                    }
                }
            }
        }
    }
    let mut seen_ids = std::collections::HashSet::new();
    let mut out = Vec::new();
    let mut record_actor = |id: FormId, expected_cell: Option<FormId>| {
        if seen_ids.contains(&id) || !is_live_actor(game, id) {
            return;
        }
        let Some((Some(live_cell), pos)) = super::route_pose(game, id) else {
            return;
        };
        if expected_cell.is_some_and(|want| live_cell != want) {
            return;
        }
        if !pos.iter().all(|v| v.is_finite()) {
            return;
        }
        let live_space = refs
            .world_of(live_cell)
            .map_or(Space::Interior(live_cell.0), |w| Space::World(w.0));
        if live_space == space && seen_ids.insert(id) {
            out.push(pos);
        }
    };
    if let Some(tid) = target {
        record_actor(tid, None);
    }
    let mut changed = Vec::new();
    for cell in cells {
        changed.clear();
        game.world.changed_in_cell(cell, &mut changed);
        for &id in refs.by_cell.get(&cell).into_iter().flatten() {
            record_actor(id, Some(cell));
        }
        for &id in &changed {
            record_actor(id, Some(cell));
        }
    }
    out
}

impl MovementSupervisor {
    /// Resolve again on each load poll against the winning records. Never
    /// carry a saved candidate or a copied world over a streaming boundary.
    #[allow(clippy::too_many_arguments)]
    pub fn plan_live(
        &mut self,
        step: usize,
        leg: usize,
        why: Reason,
        cause: &str,
        obj: &Objective<'_>,
        rt: &mut nvf_play::script::Runtime,
        sim: &mut nvf_play::sim::SimState,
        index: &'static fnv_world::WorldIndex,
        phys: &mut PhysState,
    ) -> Result<Decision, String> {
        use nvf_play::script::with_world;
        if !self.rev2_enabled() || !rt.game.is_oblivion() {
            return Ok(Decision::Walk);
        }
        if rt.game.front_box_state().is_some_and(|b| b.waiting()) {
            return waiting_box(why).map_err(|e| format!("{cause}: {e}"));
        }
        let (boundary, live_actors) = with_world(rt, sim, |rt| {
            let boundary = obj.resolve_for(&rt.game, phys, self.config(), why == Reason::Aim)?;
            let mut anchors = vec![obj.here.pos, boundary.at.pos];
            if let Some(tail) = boundary.tail {
                anchors.push(tail);
            }
            let actors = collect_live_actors(&rt.game, obj.here.space, &anchors, boundary.target);
            Ok::<_, &'static str>((boundary, actors))
        })
        .map_err(|e| format!("{cause}: {e}"))?;
        let water =
            nvf_play::radiation::WaterPolicy::for_player(index, &rt.game, rt.session_epoch(), phys);
        let old = std::mem::replace(&mut phys.route_water, water);
        let decision = self.destination_with_actors(
            step,
            leg,
            why,
            cause,
            obj.here,
            boundary,
            phys,
            obj.grid,
            &rt.triggers,
            Some(&sim.world),
            &live_actors,
        );
        phys.route_water = old;
        if let Decision::Place(proposal) = &decision {
            with_world(rt, sim, |rt| live_landing(rt, phys, obj.here, proposal))?;
        }
        Ok(decision)
    }
}
