//! TES4 player exterior recovery. Never mutate authored connectivity, skip
//! interaction authority or substitute a partial path for final arrival.
use super::*;

pub(crate) mod physical_search;

fn steep_land(phys: &mut nvf_play::phys::PhysState, a: [f32; 3], b: [f32; 3]) -> bool {
    let delta = Vec3::from(b) - Vec3::from(a);
    let horizontal = delta.truncate().length();
    if delta.z < 24.
        || !(16.0..=crate::steering::SHORTCUT_RANGE).contains(&horizontal)
        || !phys.ready_at(a)
        || !phys.ready_at(b)
    {
        return false;
    }
    let Some(player) = phys.player.as_ref() else {
        return false;
    };
    let grade = player.params.max_slope_deg.to_radians().tan();
    let dir = delta.truncate() / horizontal;
    let filter = player_filter(phys);
    let q = phys.world.queries_no_hitvol();
    let n = (horizontal / 16.).ceil() as u32;
    (0..=n).any(|i| {
        let at = Vec3::from(a) + delta * (i as f32 / n as f32);
        q.ray([at.x, at.y, at.z + 64.], [0., 0., -1.], 128., &filter)
            .is_some_and(|hit| {
                matches!(hit.owner, fnv_phys::Owner::Terrain { .. })
                    && -Vec3::from(hit.normal).truncate().dot(dir) > hit.normal[2] * grade
            })
    })
}
/// Probe only loaded uphill LAND. A directed search can back out of a bad
/// start snap and follow another authored road without changing the grid.
#[allow(clippy::too_many_arguments)]
pub(super) fn terrain_alternate(
    path: &fnv_nav::Path,
    grid: &fnv_nav::pathgrid::PathGrids,
    nav: &fnv_nav::NavGraph,
    from: Place,
    goal: Place,
    params: &fnv_nav::PathParams,
    phys: &mut nvf_play::phys::PhysState,
    exclude: &[u32],
) -> Option<fnv_nav::Path> {
    let [leg] = path.legs.as_slice() else {
        return None;
    };
    if !matches!(from.space, Space::World(w) if phys.worldspace == w)
        || from.space != goal.space
        || !leg.hops.is_empty()
        || !leg.door_stops.is_empty()
        || leg.door.is_some()
        || phys.player.as_ref()?.swimming
    {
        return None;
    }
    // The ordinary graph path has already passed the authored-edge check.
    // Test directional support on loaded spans only. Revalidate new cells
    // on subsequent replans, without guessing the distant collision shape.
    let bad = leg
        .points
        .windows(2)
        .position(|w| steep_land(phys, w[0], w[1]))?;
    let mut seed = from;
    let subs = grid.subspaces_in(from.space);
    if bad == 0 {
        let floor = grid.nearest_connected_in_space_matching(
            from,
            crate::steering::SHORTCUT_RANGE,
            |pos| pos[2] < from.pos[2] - 32.,
        )?;
        let p = phys.player.as_ref()?.params;
        crate::navmesh::ramp_profile(
            phys,
            from.pos,
            floor.pos,
            (p.radius, p.height),
            exclude,
            subs,
            64,
        )?;
        seed = floor;
    }
    let mut local = params.clone();
    local.doors = false;
    local.max_expanded = local.max_expanded.min(4999);
    let scene = std::cell::RefCell::new(&mut *phys);
    let mut replacement = grid
        .route_with_policy(
            seed,
            goal,
            &local,
            nav,
            |q| (separation(q, goal) as usize, 0),
            |a, b| {
                use fnv_nav::pathgrid::EdgePolicy;
                if steep_land(&mut scene.borrow_mut(), a.pos, b.pos)
                    || crosses_refusal(&mut scene.borrow_mut(), &[a.pos, b.pos], &params.refused_doors)
                {
                    EdgePolicy::Block
                } else {
                    EdgePolicy::Allow
                }
            },
        )
        .ok()?;
    if replacement.legs.len() != 1
        || replacement.legs[0]
            .points
            .windows(2)
            .any(|w| steep_land(phys, w[0], w[1]))
        || !valid_exterior_approach(grid, seed, goal, &mut replacement, phys, exclude)
    {
        return None;
    }
    if seed != from {
        replacement.legs[0].points.insert(0, from.pos);
        replacement.length += separation(from, seed);
    }
    routing::admitted(phys, &replacement, params).then_some(replacement)
}
/// When a direct route input is vetoed on LAND, look for a short traverse
/// ending on ordinary walkable ground. Keep the same goal and move through
/// the normal controller. Do not turn bevel permission into a climb limit.
pub(super) fn terrain_traverse(
    phys: &mut nvf_play::phys::PhysState,
    heading: f32,
    target: [f32; 3],
    subs: &[fnv_nav::pathgrid::SubSpaceVolume],
) -> Option<(f32, f32)> {
    if !matches!(phys.space, nvf_play::phys::cells::Space::Exterior) {
        return None;
    }
    let c = phys.player.as_ref()?;
    let feet = c.feet;
    let p = c.params;
    if !c.grounded || c.swimming || target[2] == feet[2] {
        return None;
    }
    let wanted = (Vec3::from(target) - Vec3::from(feet))
        .truncate()
        .try_normalize()?;
    let forward = Vec2::new(heading.sin(), heading.cos());

    let filter = player_filter(phys);
    let min_z = p.max_slope_deg.to_radians().cos();
    let grade = p.max_slope_deg.to_radians().tan();
    let (lift, height) = crate::locomotion::npc_body_envelope(p.radius, p.height);
    let raised = |mut at: [f32; 3]| {
        at[2] += lift;
        at
    };
    let q = phys.world.queries_no_hitvol();
    let floor = |xy: Vec2, z: f32| {
        q.ray([xy.x, xy.y, z + 32.], [0., 0., -1.], 64., &filter)
            .filter(|h| matches!(h.owner, fnv_phys::Owner::Terrain { .. }) && h.normal[2] >= 0.6)
    };
    let origin = Vec3::from(feet).truncate();
    let start = floor(origin, feet[2])?;
    if start.normal[2] >= min_z {
        return None;
    }
    let mut options = Vec::new();
    let uphill = -Vec3::from(start.normal).truncate().try_normalize()?;
    let downhill = target[2] < feet[2];
    for angle in [25_f32, 30., 35., 40., 45., 55., 65., 75., 85.] {
        for sign in [-1., 1.] {
            let (right, a) = (angle.to_radians() * sign).sin_cos();
            let axis = if downhill { -uphill } else { uphill };
            let dir = axis * a + Vec2::new(axis.y, -axis.x) * right;
            if dir.dot(wanted) < 0.3 {
                continue;
            }
            let a = dir.dot(forward);
            let right = dir.dot(Vec2::new(forward.y, -forward.x));
            let mut prev = start.point;
            let mut landing = 0.;
            for i in 1..=48 {
                let Some(hit) = floor(origin + dir * (i as f32 * 8.), prev[2]) else {
                    break;
                };
                let normal = Vec3::from(hit.normal);
                if normal.truncate().dot(dir).abs() > normal.z * grade
                    || (hit.point[2] - prev[2]).abs() > 8. * grade + 0.1
                    || !fnv_nav::pathgrid::PathGrids::segment_respects_subspaces(
                        subs, prev, hit.point,
                    )
                    || q.sweep_capsule(raised(prev), raised(hit.point), p.radius, height, &filter)
                        .is_some()
                {
                    break;
                }
                landing = if normal.z >= min_z { landing + 8. } else { 0. };
                prev = hit.point;
                if landing >= p.radius && i >= 4 {
                    options.push((i, dir, a, right));
                    break;
                }
            }
        }
    }
    options.sort_by_key(|t| t.0);
    for (_, dir, a, right) in options {
        let mut probe = c.clone();
        // A descending capsule can lose contact for a frame as the
        // surface falls away. Require a short, supported re-contact
        // rather than declaring the first airborne sample a landing.
        for frame in 0..8 {
            let prev = probe.feet;
            let (step, _) = phys.world.plan_move(
                &mut probe,
                fnv_phys::CharacterInput {
                    velocity: if frame == 0 {
                        (dir * 150.).into()
                    } else {
                        [0.; 2]
                    },
                    ..default()
                },
            );
            if step.swimming
                || (step.feet[2] - feet[2]).abs() > p.stair_step_height
                || !fnv_nav::pathgrid::PathGrids::segment_respects_subspaces(subs, prev, step.feet)
            {
                break;
            }
            if step.grounded {
                if (Vec3::from(step.feet) - Vec3::from(feet))
                    .truncate()
                    .dot(dir)
                    > 0.1
                {
                    return Some((a, right));
                }
                break;
            }
            if !downhill {
                break;
            }
        }
    }
    None
}

/// Only offer a partial leg if streaming the destination can change the
/// answer. Never infer a passable door or crossing from the gap.
pub(super) fn road_prefix(
    grid: &fnv_nav::pathgrid::PathGrids,
    nav: &fnv_nav::NavGraph,
    from: Place,
    goal: Place,
    params: &fnv_nav::PathParams,
    phys: &mut nvf_play::phys::PhysState,
    exclude: &[u32],
) -> Option<fnv_nav::Path> {
    let Space::World(world) = from.space else {
        return None;
    };
    if from.space != goal.space
        || phys.worldspace != world
        || !phys.ready_at(from.pos)
        || phys.ready_at(goal.pos)
        || !grid.same_subspace_places(from, goal)
        || !params.opens_doors
        || params.through_disabled
        || !frontier_accessible(grid, nav, goal, params)
        || !matches!(phys.space, nvf_play::phys::cells::Space::Exterior)
    {
        return None;
    }
    // Do not stage an approach to a missing destination grid.
    grid.nearest_connected_in_space(goal, crate::steering::SHORTCUT_RANGE)?;
    let body = phys.player.as_ref()?;
    if body.swimming
        || phys
            .world
            .water_surface_for(from.pos)
            .is_some_and(|z| from.pos[2] < z || goal.pos[2] < z)
    {
        return None;
    }
    // Search only for a connected road outside the destination component.
    // A failed local probe is only a hint. Return only reached directed nodes.
    let probes = std::cell::Cell::new(0);
    let anchor = grid.nearest_connected_in_space_matching(
        goal,
        crate::navmesh::MAX_RUNTIME_EXTERIOR_RANGE,
        |pos| {
            if probes.get() >= 96 {
                return false;
            }
            probes.set(probes.get() + 1);
            (pos[2] - goal.pos[2]).abs() <= 192.
                && !grid.is_locally_reachable(
                    Place {
                        space: from.space,
                        pos,
                    },
                    goal,
                    128,
                )
        },
    )?;
    let gap = separation(anchor, goal);
    if !(128.0..=crate::navmesh::MAX_RUNTIME_EXTERIOR_RANGE).contains(&gap)
        || separation(from, goal) - gap < fnv_world::CELL_SIZE
        || !grid.same_subspace_places(anchor, goal)
    {
        return None;
    }
    let mut local = params.clone();
    local.doors = false;
    local.max_expanded = local.max_expanded.min(4999);
    let scene = std::cell::RefCell::new(&mut *phys);
    let mut path = grid
        .local_approach_with_policy(from, anchor, &local, nav, |a, b| {
            use fnv_nav::pathgrid::EdgePolicy;
            if grid.segment_respects_subspaces_places(a, b)
                && !crosses_refusal(&mut scene.borrow_mut(), &[a.pos, b.pos], &params.refused_doors)
                && crate::steering::verified_exterior_links(
                    Some(&mut scene.borrow_mut()),
                    a.pos,
                    &[],
                    b.pos,
                    exclude,
                    grid.subspaces_in(from.space),
                    Some((grid, from.space)),
                )
            {
                EdgePolicy::Allow
            } else {
                EdgePolicy::Block
            }
        })
        .ok()?;
    // Local searches append the requested position even at budget exhaustion.
    // Consume only reached nodes and replan at the resulting frontier.
    let [leg] = path.legs.as_mut_slice() else {
        return None;
    };
    leg.points.pop()?;
    let anchor = Place {
        pos: *leg.points.last()?,
        ..from
    };
    if separation(from, goal) - separation(anchor, goal) < fnv_world::CELL_SIZE {
        return None;
    }
    path.length = leg
        .points
        .windows(2)
        .map(|w| Vec3::from(w[0]).distance(w[1].into()))
        .sum();
    (valid_exterior_approach(grid, from, anchor, &mut path, phys, exclude)
        && routing::admitted(phys, &path, params)).then_some(path)
}

// Long exterior walks have their own lifetime. A frontier is an instruction
// to replan, never a replacement for the original goal or a portal transfer.
use crate::navmesh::{
    terrain::{self, Probe},
    OblivionRuntimeNavCache, MAX_RUNTIME_EXTERIOR_RANGE,
};
use fnv_nav::{
    terrain_corridor::{node, Node, Outcome, Search, Surface, STEP},
    NavGraph, PathGrids, PathParams,
};
use nvf_play::phys::PhysState;

#[derive(PartialEq)]
struct BakesKey {
    from: Place,
    goal: Place,
    target: Place,
    mode: crate::nav::OblivionNavMode,
    collision: (u64, u64),
    refs: (u64, u64),
    cells: Vec<nvf_play::phys::cells::PhysCell>,
    travel_serial: u64,
    water: Option<nvf_play::radiation::WaterPolicy>,
    allow_water: bool,
    open_locked: bool,
    through_disabled: bool,
    toggle_gen: u64,
}

#[derive(Default)]
pub struct ExteriorTravel {
    water: Option<nvf_play::radiation::WaterPolicy>,
    regional:super::regional::Regional,
    joins: super::joins::Joins,
    request: Option<Box<Request>>,
    recovery: Option<Box<Recovery>>,
    bakes: crate::navmesh::bridge::DoorBakes,
    bakes_key: Option<Box<BakesKey>>,
    physical: physical_search::PhysicalApproachSearch,
}

#[derive(PartialEq)]
struct LegKey {
    mode: crate::nav::OblivionNavMode,
    owner: Option<u32>,
    target: Place,
    destination: Place,
    step: Option<PlannedPortalStep>,
    access: super::regional::Policy,
}

struct Recovery {
    key: LegKey,
    original: RouteFailure,
    anchors: Vec<(Place, Place)>,
    joining: bool,
    frames: usize,
    probe: usize,
}

// Only the inner endpoint guides LAND. The loaded join owns the actual crossing.
// Cover a bounded neighbourhood at either end of a long trip (including inbound
// edges). local_edges returns only enabled nodes and honours directed adjacency.
fn anchors(grid: &PathGrids, phys: &PhysState, from: Place, target: Place) -> Vec<(Place, Place)> {
    if grid.same_subspace_places(from, target) {
        return vec![(target, target)];
    }
    let owner = grid.subspace_at(from);
    let destination = grid.subspace_at(target);
    let center = if owner.is_some() { from } else { target };
    let mut options = Vec::new();
    for x in [-4096., 0., 4096.] {
        for y in [-4096., 0., 4096.] {
            let mut sample = center;
            sample.pos[0] += x;
            sample.pos[1] += y;
            for (a, b) in grid.local_edges(sample, 4096.) {
                if grid.subspace_at(a) == owner && grid.subspace_at(b) != owner
                    && (grid.subspace_at(b).is_none() || grid.subspace_at(b) == destination)
                    // Loaded crossings in the local horizon have already
                    // been adjudicated by Joins. Do not walk to a sealed edge.
                    && (separation(from, a) > MAX_RUNTIME_EXTERIOR_RANGE
                        || separation(from, b) > MAX_RUNTIME_EXTERIOR_RANGE
                        || !phys.ready_at(a.pos) || !phys.ready_at(b.pos))
                    && distance(from.pos, a.pos) > 96.
                    && grid.has_directed_edge(from.space, a.pos, b.pos)
                {
                    options.push((distance(from.pos, a.pos) + distance(b.pos, target.pos), a, b));
                }
            }
        }
    }
    options.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut ranked = Vec::new();
    for (_, at, b) in options {
        if !ranked.contains(&(at, b)) {
            ranked.push((at, b));
            if ranked.len() == 8 {
                break;
            }
        }
    }
    ranked.reverse();
    ranked
}

#[derive(Clone, Copy)]
struct Candidate {
    index: usize,
    hint: [f32; 3],
    layer: usize,
}

struct Request {
    goal: Place,
    serial: u64,
    heights: terrain::Heights,
    search: Option<Search>,
    corridor: Vec<(Node, Surface)>,
    cursor: usize,
    candidates: Vec<Candidate>,
    rejected: Vec<(Node, Node)>,
    visits: std::collections::VecDeque<Node>,
    failures: u8,
    pending: u16,
    waiting: bool,
    flight: Option<(Candidate, [f32; 3])>,
}

pub(crate) enum Guidance {
    Pending,
    Prefix(fnv_nav::Path),
    Local,
    Exhausted,
}

impl Request {
    fn new(goal: Place, serial: u64) -> Self {
        Self {
            goal,
            serial,
            heights: default(),
            search: None,
            corridor: vec![],
            cursor: 0,
            candidates: vec![],
            rejected: vec![],
            visits: default(),
            failures: 0,
            pending: 0,
            waiting: false,
            flight: None,
        }
    }

    fn reject(&mut self, idx: usize) {
        self.failures = self.failures.saturating_add(1);
        if let Some(pair) = self.corridor.get(idx..).and_then(|p| p.get(..2)) {
            let edge = (pair[0].0, pair[1].0);
            if !self.rejected.contains(&edge) {
                if self.rejected.len() == 64 {
                    self.rejected.remove(0);
                }
                self.rejected.push(edge);
            }
        }
        self.flight = None;
        self.waiting = false;
        self.candidates.clear();
        self.corridor.clear();
        self.cursor = 0;
        self.search = None;
    }

    fn point(&self, i: usize) -> [f32; 3] {
        let ([x, y], z) = self.corridor[i];
        [
            x as f32 * STEP,
            y as f32 * STEP,
            z.z().expect("sampled route"),
        ]
    }

    // Find the first obstructed regional crossing, not the remote destination.
    fn obstruction(&self, phys: &mut PhysState, feet: [f32; 3], end: usize) -> usize {
        let mut prev = feet;
        for i in self.cursor + 1..=end {
            let at = self.point(i);
            if !crate::steering::los_walkable_clear(phys, prev, at, &[]) {
                return i - 1;
            }
            prev = at;
        }
        self.cursor
    }

    fn choices(&mut self, from: Place, short: bool) {
        let mut last = self.cursor;
        let scale = if short { (distance(from.pos, self.goal.pos) / 1800.).clamp(0.25, 1.) } else { 1. };
        for range in [1800., 1200., 600., 256.].map(|r| r * scale) {
            let mut run = 0.;
            let mut i = self.cursor;
            while i + 1 < self.corridor.len() {
                // On a retry, do not aim past the very bend which bypasses
                // the rejected face. Otherwise smoothing can recreate it.
                if !self.rejected.is_empty() && i > self.cursor {
                    let a = Vec3::from(self.point(i - 1));
                    let b = Vec3::from(self.point(i));
                    let c = Vec3::from(self.point(i + 1));
                    if (b - a)
                        .truncate()
                        .normalize()
                        .dot((c - b).truncate().normalize())
                        < 0.99
                    {
                        break;
                    }
                }
                let step = distance(self.point(i), self.point(i + 1));
                if run + step > range && i > self.cursor {
                    break;
                }
                i += 1;
                run += step;
            }
            if i == last || i == self.cursor {
                continue;
            }
            last = i;
            let at = Vec3::from(self.point(i));
            let forward = (at - Vec3::from(from.pos)).truncate().normalize_or_zero();
            let side = Vec3::new(-forward.y, forward.x, 0.);
            for offset in [0., STEP, -STEP] {
                let hint = (at + side * offset).to_array();
                if !(96.0..=MAX_RUNTIME_EXTERIOR_RANGE).contains(&distance(from.pos, hint)) {
                    continue;
                }
                for layer in 0..2 {
                    self.candidates.push(Candidate {
                        index: i,
                        hint,
                        layer,
                    });
                }
            }
        }
        self.candidates.reverse();
    }
}

/// `Regional::select` already searches with `open_locked = true` and only gates
/// the final returned chain on `!params.open_locked`, while `PathGrids` /
/// `PortalArc::allowed` never read `params.open_doors`. Normalizing both keeps
/// alternating ordinary (`open_locked = false`) and diagnostic (`open_locked = true`)
/// passes — plus unrelated world-wide NPC door-swing updates — from invalidating
/// `Regional::Policy` and livelocking cross-space planning [design].
fn regional_policy_params(params: &PathParams) -> PathParams {
    let mut normalized = params.clone();
    normalized.open_locked = true;
    normalized.open_doors.clear();
    normalized
}

/// Local exterior recovery (`LAND corridor`, `Joins`, and `PhysicalApproachSearch`)
/// inspects live loaded physics geometry directly and never reads the world-wide
/// `PathParams::open_doors` set. Clearing `open_doors` prevents unrelated NPC
/// door swings anywhere in the game world from resetting in-flight recovery,
/// heightmap caches, or approach cursors [design].
pub(super) fn exterior_policy_params(params: &PathParams) -> PathParams {
    let mut normalized = params.clone();
    normalized.open_doors.clear();
    normalized
}

impl ExteriorTravel {
    /// Inputs to all cached height samples, regional prices and rejected joins.
    pub fn bind_water(&mut self, policy: Option<nvf_play::radiation::WaterPolicy>) -> bool {
        if self.water == policy { return false; }
        *self = Self { water: policy, ..default() };
        true
    }

    /// An exterior drop is opt-in only for a planned low join. Verify live
    /// support again at the lip before permitting a straight walking input.
    pub fn constrain_walk(
        &self,
        phys: &mut PhysState,
        feet: [f32; 3],
        heading: f32,
        intent: &mut nvf_play::player::MoveIntent,
        target: Option<[f32; 3]>,
        subs: &[fnv_nav::pathgrid::SubSpaceVolume],
    ) {
        let forward = intent.forward;
        let straight = forward > 0. && intent.right == 0. && !intent.jump;
        constrain_route_intent(phys, feet, heading, intent, target, subs);
        if straight && intent.forward == 0. && target.is_some_and(|to| {
            self.joins.descending(to) && super::joins::safe_stride(phys, feet, heading, to, subs)
        }) {
            intent.forward = forward;
            intent.walk = true;
        }
    }

    pub fn clear(&mut self) {
        self.recovery = None;
        self.request = None;
        self.joins = default();
        self.bakes = default();
        self.bakes_key = None;
        self.physical.reset();
    }

    /// Keep pending exterior recovery across camera-only view changes for the
    /// supervised TES4 pilot, mirroring `DoorSearch::retain_exterior_on_view_change`.
    pub fn retain_physical_exterior_on_view_change(&mut self, enabled: bool) {
        self.physical.retain_exterior_on_view_change(enabled);
    }

    /// Reset only the active physical-approach request without disturbing
    /// unrelated exterior travel caches (mirrors `DoorSearch::reset`).
    pub fn reset_physical(&mut self) {
        self.physical.reset();
    }

    /// Cancel any active physical-approach request when the walk is no longer
    /// targeting a non-door physical activator or chair.
    pub fn cancel_physical(&mut self) {
        let had_req = self.physical.has_active_request();
        self.physical.reset();
        if had_req {
            self.clear();
        }
    }

    /// Whether a non-door physical-approach request is currently active.
    pub fn has_active_physical(&self) -> bool {
        self.physical.has_active_request()
    }

    /// Preserve the original exterior failure across a pending locked-door
    /// diagnostic retry (mirrors `DoorSearch::retry_pending`).
    pub fn retry_physical_pending(&mut self, original: RouteFailure) {
        self.physical.retry_pending(original);
    }

    /// Bound diagnostic locked retries inside the active frame budget and
    /// incremental surface bake slot. Passes `&mut Self` to `f` so callers
    /// can invoke `terrain.plan(...)` without conflicting mutable borrows.
    pub fn locked_retry(
        &mut self,
        f: impl FnOnce(&mut Self) -> Result<RouteProgress, RouteFailure>,
    ) -> Result<RouteProgress, RouteFailure> {
        let mut physical = std::mem::take(&mut self.physical);
        if physical.has_active_request() {
            let result = physical.locked_retry(|| f(self));
            self.physical = physical;
            return result;
        }
        self.physical = physical;
        let mut bakes = std::mem::take(&mut self.bakes);
        let result = crate::navmesh::door_frame(|| {
            crate::navmesh::bridge::with_bakes(&mut bakes, || f(self))
        });
        if matches!(result, Err(RouteFailure::Pending(_))) {
            self.bakes = bakes;
        } else {
            self.bakes = default();
            self.bakes_key = None;
        }
        result
    }

    /// Incremental, frame-budgeted replacement for unbounded per-frame
    /// `activator_path` / `seat_path` calls in `walk_unchecked`.
    ///
    /// Returns `(result, local)` where `local == true` means a direct local
    /// stand probe/route was attempted or succeeded, and `local == false` means
    /// control has handed off to `fallback` (`ExteriorTravel::plan`) without
    /// restarting face probes on subsequent pending frames.
    #[allow(clippy::too_many_arguments)]
    pub fn advance_physical(
        &mut self,
        queue: &mut PlannedPortalQueue,
        grid: &PathGrids,
        nav: &NavGraph,
        phys: &mut PhysState,
        params: &PathParams,
        from: Place,
        goal: Place,
        route_goal: Place,
        id: FormId,
        strict: bool,
        skip_faces: bool,
        eye: [f32; 3],
        cross: Option<&nvf_play::control::Crosshair>,
        open: &[u32],
        fallback: impl FnOnce(
            &mut ExteriorTravel,
            &mut PlannedPortalQueue,
            &mut PhysState,
        ) -> Result<RouteProgress, RouteFailure>,
    ) -> (Result<RouteProgress, RouteFailure>, bool) {
        let mut search = std::mem::take(&mut self.physical);
        let out = search.advance(
            self, queue, grid, nav, phys, params, from, goal, route_goal, id, strict, skip_faces,
            eye, cross, open, fallback,
        );
        self.physical = search;
        out
    }

    #[cfg(test)]
    pub(crate) fn physical_cursor(&self) -> Option<(usize, usize, usize, u16)> {
        self.physical.cursor()
    }

    #[cfg(test)]
    pub(crate) fn physical_in_exterior(&self) -> bool {
        self.physical.in_exterior_phase()
    }

    #[cfg(test)]
    pub(crate) fn recovery_frames(&self) -> Option<usize> {
        self.recovery.as_ref().map(|r| r.frames)
    }

    /// Player cross-space ranking handles minimal-use preference in
    /// the same reverse pass as lock costs, without a preliminary route.
    #[allow(clippy::too_many_arguments)]
    pub fn filter_doors(
        &mut self,
        mode: crate::nav::OblivionNavMode,
        grid: &PathGrids,
        nav: &NavGraph,
        game: &Game<'_>,
        from: Place,
        goal: Place,
        pending: &[(u32, u32)],
        params: &mut PathParams,
    ) {
        self.regional.secondary.clear();
        if game.is_oblivion()
            && (mode == crate::nav::OblivionNavMode::Hybrid
                || (mode == crate::nav::OblivionNavMode::RuntimeNavMesh
                    && matches!(from.space, Space::World(_))))
            && from.space != goal.space
        {
            self.regional.secondary =
                player_portal_policy(grid, nav, game, &game.world, from, goal, params, false);
        } else {
            exclude_unusable_oblivion_doors(grid, nav, game, from, goal, pending, params);
        }
    }

    /// Only a completed local probe installs a frontier. No cache handle
    /// escapes the ordinary planner or the single local probe.
    #[allow(clippy::too_many_arguments)]
    pub fn plan(
        &mut self,
        queue: &mut PlannedPortalQueue,
        mode: crate::nav::OblivionNavMode,
        lo: &fnv_esm::LoadOrder<'_>,
        schema: &fnv_esm::Schema,
        index: &fnv_world::WorldIndex,
        grid: &PathGrids,
        from: Place,
        goal: Place,
        params: &PathParams,
        nav: &NavGraph,
        phys: &mut PhysState,
        exclude: &[u32],
        failed: &mut Option<u32>,
    ) -> Result<RouteProgress, RouteFailure> {
        self.bind_water(phys.route_water);
        let ordinary = |queue: &mut PlannedPortalQueue, phys: &mut PhysState, failed: &mut Option<u32>| {
            // Outside its local horizon Runtime would only refine a
            // graph prefix. Use the validated macro planner in that case.
            let at = queue
                .next_step()
                .and_then(|s| s.door.door_at)
                .map_or(goal, |pos| Place { pos, ..from });
            let local_mode = if mode == crate::nav::OblivionNavMode::RuntimeNavMesh
                && matches!(from.space, Space::World(_))
                && at.space == from.space
                && (!grid.same_subspace_places(from, at)
                    || distance(from.pos, at.pos) > MAX_RUNTIME_EXTERIOR_RANGE)
            {
                crate::nav::OblivionNavMode::Hybrid
            } else {
                mode
            };
            route_with_portal_queue(
                queue, local_mode, index, grid, from, goal, params, nav, phys, None, exclude, failed,
            )
            .map(|r| r.0)
        };
        use crate::nav::OblivionNavMode::{ClassicPgrd, Hybrid};
        let world = matches!(from.space, Space::World(_));
        if mode == ClassicPgrd || (!world && mode != Hybrid) {
            if queue.regional {
                queue.clear();
            }
            self.regional = default();
            self.clear();
            return ordinary(queue, phys, failed);
        }
        *failed = None;
        self.joins.stalled();
        let bypass = queue.is_bypass_active() && !queue.regional && queue.next_step().is_some();
        if !bypass && from.space != goal.space && !params.through_disabled {
            // Select outside the runtime cache lock. Keep the destination
            // distinct from the current world's approach objective.
            let data = terrain::Reader { lo, schema, index, water: phys.route_water };
            let body = phys.player.as_ref().map(|c| c.params).unwrap_or_default();
            let regional_params = regional_policy_params(params);
            let steps = self.regional.select(
                grid,
                nav,
                from,
                goal,
                &regional_params,
                Some(&data),
                body,
                phys.travel_serial,
            )?;
            if !params.open_locked
                && steps
                    .iter()
                    .any(|s| crate::navmesh::portal_locked(nav, params, s.door))
            {
                return Err(RouteFailure::blocked("locked portal chain", &[]));
            }
            let first = steps[0];
            if !queue.regional || queue.next_step() != Some(first) {
                queue.clear();
                self.clear();
            }
            queue.remaining = steps.into();
            queue.regional = true;
        } else if queue.regional {
            queue.clear();
        }
        let step = queue.next_step();
        let target = step
            .and_then(|s| s.door.door_at)
            .map_or(goal, |pos| Place { pos, ..from });
        if world {
            let bkey = BakesKey {
                from,
                goal,
                target,
                mode,
                collision: phys.collision_rev(),
                refs: (phys.refs_built, phys.ref_cell_or_created_rev()),
                cells: phys.cells.keys().copied().collect(),
                travel_serial: phys.travel_serial,
                water: phys.route_water,
                allow_water: params.water,
                open_locked: params.open_locked,
                through_disabled: params.through_disabled,
                toggle_gen: grid.toggle_generation(),
            };
            if self.bakes_key.as_deref() != Some(&bkey) {
                self.bakes = default();
                self.bakes_key = Some(Box::new(bkey));
            }
        }
        let mut bakes = std::mem::take(&mut self.bakes);
        let run_body = |this: &mut Self, queue: &mut PlannedPortalQueue, phys: &mut PhysState, failed: &mut Option<u32>| {
            if !world
                || params.open_locked
                || params.through_disabled
                || params.max_expanded == 0
                || queue.waiting_link().is_some()
                || (bypass && queue.bypass_transitions() >= MAX_PORTAL_TRANSITIONS)
                || !queue.valid_suffix(grid, nav, from, goal, params)
            {
                if world {
                    this.recovery = None;
                    this.request = None;
                    this.joins = default();
                } else {
                    this.clear();
                }
                return ordinary(queue, phys, failed);
            }
            let body = phys.player.as_ref().map(|c| c.params).unwrap_or_default();
            let leg_params = exterior_policy_params(params);
            let key = LegKey {
                mode,
                owner: grid.subspace_at(from),
                target,
                destination: goal,
                step,
                access: regional::Policy::new(
                    grid,
                    nav,
                    &leg_params,
                    phys.travel_serial,
                    &this.regional.secondary,
                    body,
                ),
            };
            if this.recovery.as_ref().is_none_or(|r| r.key != key) {
                this.request = None;
                this.recovery = None;
                let original = match ordinary(queue, phys, failed) {
                    Ok(progress) => return Ok(progress),
                    Err(err) => err.classify(params.max_expanded.min(4999)),
                };
                if !original.walk_miss()
                    || failed.is_some()
                    || !frontier_accessible(grid, nav, target, params)
                    || crate::navmesh::bridge::submerged(phys, from, target)
                {
                    return Err(original);
                }
                this.recovery = Some(Box::new(Recovery {
                    key,
                    original,
                    joining: true,
                    frames: 0,
                    anchors: vec![],
                    probe: 0,
                }));
            }
            let path = this.resume(grid, nav, params, phys, from, target, lo, schema, index, body)?;
            routing::check_water(phys, &path)?;
            let objective = Place {
                pos: path.end().expect("verified prefix"),
                ..from
            };
            queue.terrain_prefix(objective);
            Ok(RouteProgress::Frontier {
                path,
                objective,
                destination: goal,
            })
        };
        let result = if world {
            crate::navmesh::door_frame(|| {
                crate::navmesh::bridge::with_bakes(&mut bakes, || {
                    run_body(self, queue, phys, failed)
                })
            })
        } else {
            run_body(self, queue, phys, failed)
        };
        if world && matches!(result, Err(RouteFailure::Pending(_))) {
            self.bakes = bakes;
        } else {
            self.bakes = default();
            self.bakes_key = None;
        }
        if let Some(first) = step.filter(|_| queue.regional) {
            if matches!(
                result,
                Err(RouteFailure::Blocked { .. }
                    | RouteFailure::NoValidApproach { .. }
                    | RouteFailure::Recovery { .. })
            ) && !result.as_ref().is_err_and(RouteFailure::is_destination_constraint)
                && self.regional.reject(first.door.door, grid)
            {
                self.clear();
                queue.clear();
                return Err(RouteFailure::Pending("regional alternative"));
            }
        }
        result
    }

    // No portal selection or graph retry while local work is outstanding.
    #[allow(clippy::too_many_arguments)]
    fn resume(
        &mut self,
        grid: &PathGrids,
        nav: &NavGraph,
        params: &PathParams,
        phys: &mut PhysState,
        from: Place,
        target: Place,
        lo: &fnv_esm::LoadOrder<'_>,
        schema: &fnv_esm::Schema,
        index: &fnv_world::WorldIndex,
        body: fnv_phys::CharacterParams,
    ) -> Result<fnv_nav::Path, RouteFailure> {
        let r = self.recovery.as_mut().unwrap();
        r.frames += 1;
        let mut outcome = "exterior recovery budget";
        if r.frames <= 1800 {
            if r.joining {
                match self
                    .joins
                    .attempt(grid, nav, from, target, params, phys, &r.original)
                {
                    Ok(Some(path)) if routing::check_water(phys, &path).is_err() => {
                        self.joins.stalled();
                    }
                    Ok(Some(path)) => {
                        self.recovery = None;
                        return Ok(path);
                    }
                    Err(err @ RouteFailure::Pending(_)) => return Err(err),
                    Err(_) => {
                        let original = Box::new(self.recovery.take().unwrap().original);
                        return Err(RouteFailure::Recovery {
                            original,
                            outcome: "exterior join cycle",
                        });
                    }
                    Ok(None) => {}
                }
                r.joining = false;
                r.anchors = anchors(grid, phys, from, target);
            }
            outcome = "no directed subspace approach";
            if let Some(&(anchor, outer)) = r.anchors.last() {
                // A loaded but obstructed crossing cannot justify even a
                // provisional approach. Unloaded crossings are only hints.
                if anchor != outer
                    && phys.ready_at(anchor.pos)
                    && phys.ready_at(outer.pos)
                    && super::joins::crossing(grid, anchor, outer, params, phys, body).is_none()
                {
                    r.anchors.pop();
                    r.probe = 0;
                    self.request = None;
                    return Err(RouteFailure::Pending("obstructed directed exit"));
                }
                // A raised departure may have no LAND at its own level.
                // Use hints only to select a loaded span. probe_at proves
                // every segment and cannot cross the ownership boundary.
                if anchor != target && r.probe < 4 && phys.player.as_ref().is_some_and(|c| !c.swimming) {
                    let span = [1600., 800., 400., 200.][r.probe];
                    let len = distance(from.pos, anchor.pos);
                    let hint = Vec3::from(from.pos)
                        .lerp(anchor.pos.into(), (span / len).min(1.))
                        .to_array();
                    if terrain::ready_for(phys, from.pos, hint, body.radius) {
                        let probe = crate::navmesh::with_shared_nav_cache(|cache| {
                            let mut frame = cache.scoped_frame_bake_budget(2.);
                            terrain::probe(&mut frame, phys, grid, from, hint, params, 0)
                        });
                        match probe {
                            Probe::Walk(path) if routing::admitted(phys, &path, params) => {
                                let objective = Place {
                                    pos: path.end().expect("verified approach"),
                                    ..from
                                };
                                if distance(objective.pos, anchor.pos) + 96. < len
                                    && self.joins.stage(from, objective)
                                {
                                    self.recovery = None;
                                    return Ok(path);
                                }
                            }
                            Probe::Pending => return Err(RouteFailure::Pending("loaded inner approach")),
                            _ => {}
                        }
                    }
                    r.probe += 1;
                    return Err(RouteFailure::Pending("next inner approach"));
                }
                match self.guide(from, anchor, grid, nav, params, phys, lo, schema, index) {
                    Guidance::Pending => return Err(RouteFailure::Pending("LAND corridor")),
                    Guidance::Prefix(path) => {
                        if !routing::admitted(phys, &path, params)
                            || (anchor != target
                                && path
                                    .end()
                                    .is_some_and(|pos| self.joins.revisit(Place { pos, ..from })))
                        {
                            self.stalled(phys, from.pos);
                            return Err(RouteFailure::Pending("LAND crossing veto"));
                        }
                        return Ok(path);
                    }
                    end => {
                        outcome = if anchor != target {
                            "directed exit approach exhausted"
                        } else if matches!(end, Guidance::Local) {
                            "no usable LAND leg"
                        } else {
                            "LAND corridor exhausted"
                        };
                        self.request = None;
                        let r = self.recovery.as_mut().unwrap();
                        r.anchors.pop();
                        r.probe = 0;
                        if !r.anchors.is_empty() {
                            return Err(RouteFailure::Pending("next directed exit"));
                        }
                    }
                }
            }
        }
        self.request = None;
        Err(RouteFailure::Recovery {
            original: Box::new(self.recovery.take().unwrap().original),
            outcome,
        })
    }

    /// Notify only after real controller movement. No cap on successful
    /// windows. A short cycle through the same regions earns no credit.
    pub fn land_arrival(&mut self, here: Place) -> Option<bool> {
        if let Some(ok) = self.joins.arrived(here) {
            return Some(ok);
        }
        let req = self.request.as_mut()?;
        let (candidate, end) = req.flight.take()?;
        let key = node(here.pos);
        if here.space != req.goal.space
            || distance(end, here.pos) > 32.
            || (end[2] - here.pos[2]).abs() > 64.
            || req.visits.contains(&key)
        {
            req.reject(req.cursor);
            Some(false)
        } else {
            if self.recovery.as_ref().is_some_and(|r| r.key.target != req.goal) {
                self.joins.observe(here);
            }
            req.visits.push_back(key);
            if req.visits.len() > 32 {
                req.visits.pop_front();
            }
            if let Some(r) = self.recovery.as_mut() {
                r.frames = 0;
                if distance(here.pos, req.goal.pos) <= MAX_RUNTIME_EXTERIOR_RANGE {
                    self.recovery = None;
                }
            }
            req.cursor = candidate.index;
            req.failures = 0;
            req.candidates.clear();
            req.waiting = false;
            Some(true)
        }
    }

    pub fn stalled(&mut self, phys: &mut PhysState, feet: [f32; 3]) -> bool {
        if self.joins.stalled() { return true; }
        let Some(req) = self.request.as_mut() else {
            return false;
        };
        let Some((candidate, _)) = req.flight else {
            return false;
        };
        let nearest = (req.cursor..candidate.index)
            .min_by(|&a, &b| distance(req.point(a), feet).total_cmp(&distance(req.point(b), feet)))
            .unwrap_or(req.cursor);
        req.cursor = nearest;
        let edge = req.obstruction(phys, feet, candidate.index);
        req.reject(edge);
        true
    }

    #[allow(clippy::too_many_arguments)]
    fn guide(
        &mut self,
        from: Place,
        goal: Place,
        grid: &PathGrids,
        nav: &NavGraph,
        params: &PathParams,
        phys: &mut PhysState,
        lo: &fnv_esm::LoadOrder<'_>,
        schema: &fnv_esm::Schema,
        index: &fnv_world::WorldIndex,
    ) -> Guidance {
        let data = terrain::Reader { lo, schema, index, water: phys.route_water };
        let Some(body) = phys.player.as_ref().map(|c| c.params) else {
            return Guidance::Local;
        };
        // Cap per-frame LAND decodes alongside the 2 ms wall-clock budget so long
        // exterior corridors decode multiple cells per frame without stalling the
        // main thread or starving distant terrain searches [design].
        let mut decodes = 16;
        let mut started = None;
        self.advance(from, goal, grid, nav, params, phys, None, |cache, w, n| {
            if started
                .get_or_insert_with(std::time::Instant::now)
                .elapsed()
                >= std::time::Duration::from_millis(2)
            {
                return None;
            }
            cache.sample(&data, w, n, body.swim_depth, params.water, &mut decodes)
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn advance(
        &mut self,
        from: Place,
        goal: Place,
        grid: &PathGrids,
        nav: &NavGraph,
        params: &PathParams,
        phys: &mut PhysState,
        cache: Option<&mut OblivionRuntimeNavCache>,
        read: impl FnMut(&mut terrain::Heights, u32, Node) -> Option<Surface>,
    ) -> Guidance {
        self.advance_for(from, goal, grid, nav, params, phys, cache, None, read)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn advance_for(
        &mut self,
        from: Place,
        goal: Place,
        grid: &PathGrids,
        nav: &NavGraph,
        params: &PathParams,
        phys: &mut PhysState,
        cache: Option<&mut OblivionRuntimeNavCache>,
        actor: Option<fnv_phys::CharacterParams>,
        mut read: impl FnMut(&mut terrain::Heights, u32, Node) -> Option<Surface>,
    ) -> Guidance {
        let Some(leg) = legal_leg(from, goal, grid, nav, params) else {
            self.request = None;
            return Guidance::Local;
        };
        let Space::World(world) = from.space else {
            self.request = None;
            return Guidance::Local;
        };
        if phys.worldspace != world
            || !matches!(phys.space, nvf_play::phys::cells::Space::Exterior)
            || ((actor.is_some() || self.recovery.is_none()) && distance(from.pos, leg.pos) <= MAX_RUNTIME_EXTERIOR_RANGE)
        {
            self.request = None;
            return Guidance::Local;
        }
        if self
            .request
            .as_ref()
            .is_none_or(|r| r.goal != leg || r.serial != phys.travel_serial)
        {
            self.request = Some(Box::new(Request::new(leg, phys.travel_serial)));
        }
        let req = self.request.as_mut().unwrap();
        if req.failures >= 16 || req.pending >= 1800 {
            return Guidance::Exhausted;
        }
        req.pending += 1;
        if !phys.ready_at(from.pos) || phys.world.fixed_bounds().is_none() {
            return Guidance::Pending;
        }
        let Some(body) = actor.or_else(|| phys.player.as_ref().map(|c| c.params)) else {
            return Guidance::Pending;
        };
        if req.flight.is_some() {
            self.stalled(phys, from.pos);
            return Guidance::Pending;
        }
        if req.corridor.is_empty() {
            let search = req.search.get_or_insert_with(|| {
                Search::new(
                    node(from.pos),
                    node(leg.pos),
                    body.max_slope_deg,
                    &req.rejected,
                )
            });
            match search.advance(if actor.is_some() { 64 } else { 256 }, |n| {
                let s = read(&mut req.heights, world, n)?;
                if actor.is_none() && self.recovery.is_some() && s.z().is_some_and(|z|
                    !grid.same_subspace_places(from, Place {pos:[n[0] as f32 * STEP,n[1] as f32 * STEP,z],..from})) {
                    return Some(Surface::Missing);
                }
                Some(s)
            }) {
                Outcome::Pending => return Guidance::Pending,
                Outcome::Exhausted => return Guidance::Exhausted,
                Outcome::Found(path) => {
                    req.corridor = path.into_iter().map(|n| (n, search.surface(n))).collect();
                    req.search = None;
                }
            }
        }
        if req.cursor + 1 >= req.corridor.len() {
            self.request = None;
            return Guidance::Local;
        }
        if req.candidates.is_empty() {
            req.choices(from, actor.is_none() && self.recovery.is_some());
            if req.candidates.is_empty() {
                return Guidance::Exhausted;
            }
        }
        // Prefer a shorter loaded probe to speculative walking into an unloaded cell.
        let Some(i) = req
            .candidates
            .iter()
            .rposition(|c| terrain::ready_for(phys, from.pos, c.hint, body.radius))
        else {
            return Guidance::Pending;
        };
        let candidate = req.candidates[i];
        let hint = candidate.hint;
        let mut local = |cache: &mut OblivionRuntimeNavCache| {
            if actor.is_some() {
                let mut frame = cache.scoped_frame_bake_budget(0.);
                return terrain::probe_body(
                    &mut frame,
                    phys,
                    grid,
                    from,
                    hint,
                    params,
                    candidate.layer,
                    actor,
                );
            }
            let mut frame = cache.scoped_frame_bake_budget(2.);
            terrain::probe(&mut frame, phys, grid, from, hint, params, candidate.layer)
        };
        // Never call the legacy portal planner under this lock.
        let result = match cache {
            Some(c) => local(c),
            None => crate::navmesh::with_shared_nav_cache(local),
        };
        let path = match result {
            Probe::Walk(path) => {
                req.candidates.remove(i);
                Some(path)
            }
            Probe::Pending => return Guidance::Pending,
            Probe::Unloaded => {
                req.candidates.remove(i);
                req.waiting = true;
                None
            }
            Probe::Blocked => {
                let water_path = if actor.is_none()
                    && candidate.layer == 1
                    && params.water
                    && req.corridor[req.cursor..=candidate.index]
                        .iter()
                        .any(|(_, s)| matches!(s, Surface::Water(_) | Surface::Uncertain(_)))
                {
                    let res = crate::navmesh::bridge::surface_prefix(
                        phys,
                        grid,
                        from,
                        Place { pos: hint, ..from },
                        params,
                    )
                    .filter(|path| {
                        !crosses_refusal(phys, &path.legs[0].points, &params.refused_doors)
                    });
                    if res.is_none() && crate::navmesh::bridge::deferred() {
                        return Guidance::Pending;
                    }
                    res
                } else {
                    None
                };
                req.candidates.remove(i);
                water_path
            }
        };
        if let Some(path) = path {
            let end = path.end().unwrap();
            if distance(from.pos, end) > 64. && !req.visits.contains(&node(end)) {
                let closest = (req.cursor + 1..=candidate.index)
                    .min_by(|&a, &b| {
                        distance(req.point(a), end).total_cmp(&distance(req.point(b), end))
                    })
                    .unwrap_or(candidate.index);
                req.flight = Some((
                    Candidate {
                        index: closest,
                        ..candidate
                    },
                    end,
                ));
                req.pending = 0;
                return Guidance::Prefix(path);
            }
        }
        if !req
            .candidates
            .iter()
            .any(|c| terrain::ready_for(phys, from.pos, c.hint, body.radius))
        {
            if req.waiting {
                req.candidates.clear();
                req.waiting = false;
            } else {
                let edge = req.obstruction(phys, from.pos, candidate.index);
                req.reject(edge);
            }
        }
        Guidance::Pending
    }
}

pub(super) fn legal_leg(
    from: Place,
    goal: Place,
    grid: &PathGrids,
    nav: &NavGraph,
    params: &PathParams,
) -> Option<Place> {
    if params.open_locked || params.through_disabled || !matches!(from.space, Space::World(_)) {
        return None;
    }
    let leg = if goal.space == from.space {
        goal
    } else {
        let chain = crate::navmesh::find_portal_chain_with_stats(grid, nav, from, goal, params).0?;
        if chain.iter().any(|(_, d)| {
            params.refused_doors.contains(&d.door) || crate::navmesh::portal_locked(nav, params, *d)
        }) {
            return None;
        }
        Place {
            pos: chain.first()?.1.door_at?,
            ..from
        }
    };
    (grid.same_subspace_places(from, leg) && frontier_accessible(grid, nav, leg, params))
        .then_some(leg)
}
