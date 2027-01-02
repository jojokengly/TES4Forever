//! A candidate graph path is not permission to traverse its synthetic tail.
use super::*;
use fnv_nav::{pathgrid::PathGrids, Path, PathError, PathParams};
use nvf_play::phys::PhysState;

#[derive(Debug)]
pub enum BlockCause {
    Constraint,
    DestinationConstraint,
    Obstruction,
    DirectedGraph,
    StartConnector(Box<RouteFailure>),
}

#[derive(Debug)]
pub enum RouteFailure {
    Pending(&'static str),
    RuntimeMiss {
        native: PathError,
        fallback: Box<Self>,
    },
    Recovery {
        original: Box<Self>,
        outcome: &'static str,
    },
    SearchLimited {
        expanded: usize,
        budget: usize,
    },
    Blocked {
        reason: &'static str,
        segment: Option<[[f32; 3]; 2]>,
        expanded: Option<usize>,
        cause: BlockCause,
    },
    NoValidApproach {
        which: &'static str,
        at: [f32; 3],
    },
    NoTransition {
        from: Space,
        to: Space,
    },
    /// Keep native errors for the legacy modes and Fallout.
    Native(PathError),
}
impl From<PathError> for RouteFailure {
    fn from(error: PathError) -> Self {
        Self::Native(error)
    }
}
impl RouteFailure {
    // Called only on local walking results, never on portal selection.
    pub(super) fn walk_miss(&self) -> bool {
        if let Self::RuntimeMiss { fallback, .. } = self {
            return fallback.walk_miss();
        }
        matches!(
            self,
            Self::SearchLimited { .. }
                | Self::NoValidApproach { .. }
                | Self::Blocked {
                    cause: BlockCause::DirectedGraph
                        | BlockCause::StartConnector(_)
                        | BlockCause::Obstruction,
                    ..
                }
        )
    }

    pub(super) fn connector(segment: [[f32; 3]; 2], retry: Self) -> Self {
        Self::Blocked {
            reason: "start connector",
            segment: Some(segment),
            expanded: None,
            cause: BlockCause::StartConnector(Box::new(retry)),
        }
    }

    pub(super) fn start_rejected(&self) -> bool {
        match self {
            Self::RuntimeMiss { fallback, .. } => fallback.start_rejected(),
            Self::Blocked {
                cause: BlockCause::StartConnector(_),
                ..
            } => true,
            _ => false,
        }
    }

    pub(super) fn obstruction(reason: &'static str, points: &[[f32; 3]]) -> Self {
        Self::Blocked {
            reason,
            segment: points.last_chunk().copied(),
            expanded: None,
            cause: BlockCause::Obstruction,
        }
    }

    pub(super) fn blocked(reason: &'static str, points: &[[f32; 3]]) -> Self {
        Self::Blocked {
            reason,
            segment: points.last_chunk().copied(),
            expanded: None,
            cause: BlockCause::Constraint,
        }
    }

    pub(super) fn destination_blocked(reason: &'static str, points: &[[f32; 3]]) -> Self {
        Self::Blocked {
            reason,
            segment: points.last_chunk().copied(),
            expanded: None,
            cause: BlockCause::DestinationConstraint,
        }
    }

    /// Returns `true` when the failure is a policy/access constraint on the
    /// remote destination portal itself rather than a local failure of the
    /// current departure gate [design].
    pub(super) fn is_destination_constraint(&self) -> bool {
        matches!(
            self,
            Self::Blocked {
                cause: BlockCause::DestinationConstraint,
                ..
            }
        )
    }
    pub(super) fn classify(self, budget: usize) -> Self {
        match self {
            Self::Native(PathError::TooFar { expanded }) => Self::SearchLimited { expanded, budget },
            Self::Native(PathError::NoTriangle { which, at }) => Self::NoValidApproach { which, at },
            Self::Native(PathError::Unreachable { expanded }) => Self::Blocked {
                reason: "directed graph",
                segment: None,
                expanded: Some(expanded),
                cause: BlockCause::DirectedGraph,
            },
            other => other,
        }
    }
}

#[derive(Debug)]
pub enum RouteProgress {
    Complete(Path),
    Frontier { path: Path, objective: Place, destination: Place },
}
impl RouteProgress {
    pub fn into_path(self) -> Path {
        match self {
            Self::Complete(path) | Self::Frontier { path, .. } => path,
        }
    }
}

/// Maximum vertical rise (`pivot.z - feet.z`) admitted for tall exterior
/// load doors and city/fortress portcullises whose `REFR` pivot sits near the
/// archway apex while the door collider extends down to the threshold floor [design].
pub(super) const TALL_EXTERIOR_DOOR_MAX_RISE: f32 = 560.0;

/// Adjusts `params` when checking `frontier_accessible` for a cross-space
/// frontier leg (`from.space != goal.space`): crossing an unlocked departure
/// gate into another space does not traverse `goal`, so a pickable lock on
/// `goal` must not refuse the departure gate while disabled or policy-refused
/// destination portals remain blocked [design].
pub(super) fn frontier_goal_params<'a>(
    from: Place,
    goal: Place,
    progress: &RouteProgress,
    params: &'a PathParams,
) -> std::borrow::Cow<'a, PathParams> {
    if matches!(progress, RouteProgress::Frontier { .. })
        && from.space != goal.space
        && !params.open_locked
    {
        let mut adjusted = params.clone();
        adjusted.open_locked = true;
        std::borrow::Cow::Owned(adjusted)
    } else {
        std::borrow::Cow::Borrowed(params)
    }
}

/// Verifies that a horizontal chest-height ray (`feet.z + 60`) within
/// activation reach (`<= 128u`) hits `id` first, supporting tall exterior
/// load doors/portcullises up to [`TALL_EXTERIOR_DOOR_MAX_RISE`] while
/// rejecting intervening walls, closed gates, or wrong storeys [design].
pub(super) fn tall_door_first_hit(
    phys: &mut PhysState,
    feet: [f32; 3],
    pivot: [f32; 3],
    id: FormId,
) -> bool {
    let delta = (Vec3::from(pivot) - Vec3::from(feet)).truncate();
    let Some(dir) = delta.try_normalize() else {
        return false;
    };
    let rise = pivot[2] - feet[2];
    let mut filter = crate::steering::static_nav_filter(&[], &[]);
    filter.no_dynamic = false;
    delta.length() <= 128.0
        && (-160.0..TALL_EXTERIOR_DOOR_MAX_RISE).contains(&rise)
        && phys
            .world
            .queries_no_hitvol()
            .ray(
                [feet[0], feet[1], feet[2] + 60.0],
                [dir.x, dir.y, 0.0],
                128.0,
                &filter,
            )
            .is_some_and(|h| {
                matches!(h.owner, fnv_phys::Owner::Ref { form_id, .. } if form_id == id.0)
            })
}

/// Returns a verified zero-walk single-point approach leg when the player is
/// already standing on supported exterior ground within direct activation reach
/// of a permitted load door (`<= 120u` horizontal, unobstructed sightline or
/// chest-height first-hit on a tall door collider backed by a finite reciprocal
/// landing, respecting `SBSP` subspaces and reciprocal landing elevation) [design].
#[allow(clippy::too_many_arguments)]
pub(crate) fn direct_door_in_reach(
    grid: &PathGrids,
    nav: &fnv_nav::NavGraph,
    from: Place,
    phys: &mut PhysState,
    door: fnv_nav::graph::DoorEdge,
    to_space: Space,
    params: &PathParams,
) -> Option<Path> {
    if !matches!(from.space, Space::World(_))
        || phys.world.fixed_bounds().is_none()
        || !phys.ready_at(from.pos)
        || phys.player.as_ref().is_some_and(|c| c.swimming)
        || !phys.water_safe(from.pos, from.pos)
        || !params.doors
        || !params.opens_doors
        || params.refused_doors.contains(&door.door)
        || (!params.through_disabled && nav.disabled_doors.contains(&door.door))
        || (!params.open_locked && crate::navmesh::portal_locked(nav, params, door))
        || phys.ground_below(from.pos, 24.0, 24.0).is_none()
    {
        return None;
    }
    let at = door.door_at?;
    let reciprocal = grid.reciprocal_landing(from.space, to_space, door);
    if !phys.ready_at(at)
        || distance(from.pos, at) > 120.0
        || !grid.segment_respects_subspaces_places(from, Place { pos: at, ..from })
        || reciprocal.is_some_and(|land| {
            !land.iter().all(|v| v.is_finite()) || (land[2] - from.pos[2]).abs() > 96.0
        })
    {
        return None;
    }
    let dz = at[2] - from.pos[2];
    let id = FormId(door.door);
    let direct_sight = (-48.0..=144.0).contains(&dz)
        && crate::steering::interaction_clear(phys, from.pos, at, Some(id));
    let tall_reciprocal = reciprocal.is_some_and(|land| {
        let rise = at[2] - land[2];
        rise > 0.0 && rise <= TALL_EXTERIOR_DOOR_MAX_RISE && distance(land, at) <= 260.0
    });
    let tall_sight = tall_reciprocal
        && dz > 0.0
        && dz < TALL_EXTERIOR_DOOR_MAX_RISE
        && tall_door_first_hit(phys, from.pos, at, id);
    if !direct_sight && !tall_sight {
        return None;
    }
    Some(Path {
        legs: vec![fnv_nav::Leg {
            space: from.space,
            points: vec![from.pos],
            corridor: Vec::new(),
            door: None,
            door_stops: Vec::new(),
            hops: Vec::new(),
        }],
        length: 0.0,
        expanded: 0,
        start_snap: 0.0,
        goal_snap: 0.0,
    })
}

/// Trims a multi-leg exterior path's first leg to a verified zero-walk stand
/// at `from.pos` when the player is already within direct activation reach of
/// the leg's exit load door, preventing needless walks back to a distant PGRD
/// anchor or start-connector rejections [design].
pub(crate) fn trim_path_to_direct_door(
    grid: &PathGrids,
    nav: &fnv_nav::NavGraph,
    from: Place,
    phys: &mut PhysState,
    path: &mut Path,
    params: &PathParams,
) -> bool {
    let (Some(door), Some(dest)) = (
        path.legs.first().and_then(|l| l.door),
        path.legs.get(1),
    ) else {
        return false;
    };
    if direct_door_in_reach(grid, nav, from, phys, door, dest.space, params).is_none() {
        return false;
    }
    let first = &mut path.legs[0];
    first.points.clear();
    first.points.push(from.pos);
    first.door_stops.clear();
    first.hops.clear();
    first.corridor.clear();
    path.length = path
        .legs
        .iter()
        .flat_map(|l| l.points.windows(2))
        .map(|w| Vec3::from(w[0]).distance(Vec3::from(w[1])))
        .sum();
    true
}

pub(super) fn exclusions<'a>(ids: &'a [u32], params: &PathParams) -> std::borrow::Cow<'a, [u32]> {
    let mut open = std::borrow::Cow::Borrowed(ids);
    if ids.iter().any(|d| params.refused_doors.contains(d)) {
        open.to_mut().retain(|d| !params.refused_doors.contains(d));
    }
    open
}

/// Check the assembled first leg (including off-grid joins). Later spaces
/// are checked after real travel, with their own loaded collision.
pub fn check_water(phys: &PhysState, path: &Path) -> Result<(), RouteFailure> {
    if phys.route_water.is_some() {
        if let Some(leg) = path.legs.first() {
            let mut prev = leg.points.first().copied().unwrap_or_default();
            for &at in &leg.points {
                if !phys.water_safe(prev, at) {
                    return Err(RouteFailure::obstruction("damaging water", &[prev, at]));
                }
                prev = at;
            }
        }
    }
    Ok(())
}

/// Returns `true` when `points` crosses or approaches a refused door or barrier collider.
///
/// Segment `0` allows separating cleanly from initial grazing contact or an
/// overhanging refused canopy at the player's starting pose (for example,
/// turning away from a door, well, or trap that was just activated and refused),
/// provided:
/// 1. Neither a torso-height nor an ankle-height ray from `start` along segment `0`
///    hits a refused collider,
/// 2. The initial capsule sweep hit occurs right at the start (`distance <= skin + 1`),
/// 3. Advancing a bounded clearance step strictly smaller than `p.radius` (so the
///    capsule at `nudged` still covers `start` and can never tunnel past a thin door
///    or gate) clears BOTH the head-height ray and the full capsule sweep for the
///    remainder of segment `0`, and
/// 4. No later segment touches any refused collider [design].
pub(crate) fn crosses_refusal_departing(
    phys: &mut PhysState,
    points: &[[f32; 3]],
    refused: &[u32],
) -> bool {
    if refused.is_empty() {
        return false;
    }
    let p = phys.player.as_ref().map(|c| c.params).unwrap_or_default();
    let filter = player_filter(phys);
    let q = phys.world.queries_no_hitvol();
    let denied =
        |owner| matches!(owner, fnv_phys::Owner::Ref { form_id, .. } if refused.contains(&form_id));
    points.windows(2).enumerate().any(|(idx, pair)| {
        let start = Vec3::from_array(pair[0]);
        let end = Vec3::from_array(pair[1]);
        let delta = end - start;
        let len = delta.length();
        if !len.is_finite() {
            return true;
        }
        if len <= f32::EPSILON {
            return false;
        }
        let dir = delta / len;
        let ray_hit_from = |origin: Vec3, z_off: f32, dist: f32| {
            dist > f32::EPSILON
                && q.ray_all(
                    (origin + Vec3::Z * z_off).to_array(),
                    dir.to_array(),
                    dist,
                    &filter,
                )
                .iter()
                .any(|h| denied(h.owner))
        };
        if ray_hit_from(start, p.height * 0.5, len) {
            return true;
        }
        let Some(hit) = q
            .sweep_capsule(
                (start + Vec3::Z * p.skin).to_array(),
                (end + Vec3::Z * p.skin).to_array(),
                p.radius,
                p.height,
                &filter,
            )
            .filter(|h| denied(h.owner))
        else {
            return false;
        };
        if idx != 0 || !(hit.distance <= p.skin + 1.0) {
            return true;
        }
        if ray_hit_from(start, p.skin + 4.0, len) {
            return true;
        }
        let max_step = (p.radius * 0.9).min(len * 0.48);
        if max_step <= f32::EPSILON {
            return true;
        }
        let base_step = (p.skin * 2.0 + 4.0).min(p.radius * 0.45).min(len * 0.45);
        let mut cleared = false;
        for step in [base_step, max_step] {
            if step <= f32::EPSILON {
                continue;
            }
            let nudged = start + dir * step;
            let rem = len - step;
            if !ray_hit_from(nudged, p.height * 0.9, rem)
                && q.sweep_capsule(
                    (nudged + Vec3::Z * p.skin).to_array(),
                    (end + Vec3::Z * p.skin).to_array(),
                    p.radius,
                    p.height,
                    &filter,
                )
                .is_none_or(|h| !denied(h.owner))
            {
                cleared = true;
                break;
            }
            if (max_step - base_step).abs() <= 0.5 {
                break;
            }
        }
        !cleared
    })
}

pub(super) fn admitted(phys: &mut PhysState, path: &Path, p: &PathParams) -> bool {
    path.legs.first().is_some_and(|leg| {
        !leg.points.is_empty()
            && check_water(phys, path).is_ok()
            && leg.door.is_none_or(|d| !p.refused_doors.contains(&d.door))
            && !leg.door_stops.iter().any(|s| p.refused_doors.contains(&s.door))
            && !crosses_refusal_departing(phys, &leg.points, &p.refused_doors)
    })
}

/// Never apply the geometric bound to a search that can teleport.
/// A door-enabled retry remains available for a real island bypass.
pub(super) fn strict_retry(
    grid: &PathGrids,
    nav: &fnv_nav::NavGraph,
    from: Place,
    goal: Place,
    params: &PathParams,
    mut valid: impl FnMut(&mut Path) -> bool,
) -> Result<Path, RouteFailure> {
    let mut strict = params.clone();
    strict.max_expanded = strict.max_expanded.min(4999);
    let local = from.space == goal.space && matches!(from.space, Space::World(_));
    strict.doors &= !local;
    let mut search = |p: &PathParams| {
        let mut path =
            grid.route(from, goal, p, nav).map_err(|e| RouteFailure::from(e).classify(p.max_expanded))?;
        if valid(&mut path) {
            Ok(path)
        } else {
            Err(RouteFailure::obstruction("exterior collision or unsupported join", &path.legs[0].points))
        }
    };
    let first = search(&strict);
    if first.is_ok() || !local || !params.doors || grid.outgoing(from.space, params, nav).next().is_none() {
        return first;
    }
    strict.doors = true;
    match search(&strict) {
        Ok(path) => Ok(path),
        Err(later) => {
            debug!("bounded portal retry failed: {later:?}");
            first
        }
    }
}

fn trim(path: &mut Path, n: usize) {
    path.legs.truncate(1);
    let leg = &mut path.legs[0];
    leg.door = None;
    leg.points.truncate(n);
    leg.hops.retain(|h| h.point + 1 < n);
    leg.door_stops.retain(|s| s.point < n);
    leg.corridor.clear();
    path.length = leg.points.windows(2).map(|w| Vec3::from(w[0]).distance(w[1].into())).sum();
}

/// A strict search can fail even though a bounded directed approach
/// reaches a usable point. Keep only the contiguous, supported prefix.
pub(super) fn local_prefix(
    grid: &PathGrids,
    nav: &fnv_nav::NavGraph,
    from: Place,
    goal: Place,
    p: &PathParams,
    phys: &mut PhysState,
    open: &[u32],
) -> Option<Path> {
    if !matches!(from.space, Space::World(w) if w == phys.worldspace)
        || from.space != goal.space
        || phys.ready_at(goal.pos)
        || !phys.ready_at(from.pos)
        || !grid.same_subspace_places(from, goal)
        || !frontier_accessible(grid, nav, goal, p)
        || phys.player.as_ref()?.swimming
    {
        return None;
    }
    let mut local = p.clone();
    local.max_expanded = local.max_expanded.min(4999);
    local.doors = false;
    let mut path = grid.local_approach(from, goal, &local, nav).ok()?;
    let leg = path.legs.first()?;
    if leg.points.len() < 3 {
        return None;
    }
    // local_approach appends the literal goal, even on exhaustion.
    let mut best = None;
    for (i, w) in leg.points[..leg.points.len().checked_sub(1)?].windows(2).enumerate() {
        if !phys.ready_at(w[1])
            || !grid.segment_respects_subspaces_places(Place { pos: w[0], ..from }, Place { pos: w[1], ..from })
            || (if i == 0 {
                crosses_refusal_departing(phys, w, &p.refused_doors)
            } else {
                crosses_refusal(phys, w, &p.refused_doors)
            })
            || !clear(phys, w, open)
        {
            break;
        }
        if distance(w[1], goal.pos) + 64. < distance(from.pos, goal.pos) {
            best = Some(i + 2);
        }
    }
    if let Some(n) = best {
        trim(&mut path, n);
    } else {
        let dest = leg.points[1..leg.points.len() - 1]
            .iter()
            .take(6)
            .find(|&&q| phys.ready_at(q) && distance(q, goal.pos) + 64. < distance(from.pos, goal.pos))?;
        let route = crate::navmesh::bridge::surface_route(phys, grid, from, *dest, &local)?;
        path.legs[0].points = route.points;
        path.length = route.length;
        path.expanded += route.expanded;
    }
    admitted(phys, &path, p).then_some(path)
}

fn clear(phys: &mut PhysState, w: &[[f32; 3]], open: &[u32]) -> bool {
    crate::steering::los_walkable_clear(phys, w[0], w[1], open) || walk_clearance(phys, w[0], w[1], open)
}

/// Only the loaded portion may be executed. No terrain guesses or
/// invented transition between the last reached anchor and a remote goal.
#[allow(clippy::too_many_arguments)]
pub(super) fn executable(
    queue: &mut PlannedPortalQueue,
    mut path: Path,
    from: Place,
    goal: Place,
    grid: &PathGrids,
    p: &PathParams,
    phys: &mut PhysState,
    open: &[u32],
) -> Result<RouteProgress, RouteFailure> {
    let open = exclusions(open, p);
    if queue.pending_dive.is_some() && queue.surface_frontier.is_none() {
        // The certified bank is a remote graph objective. Rejoin the road
        // using the existing surface solver when the first snap cuts terrain.
        let mut local = p.clone();
        local.max_expanded = local.max_expanded.min(4999);
        let points = &mut path.legs[0].points;
        if points.len() >= 2 && !clear(phys, &points[..2], &open) {
            let subs = grid.subspaces_in(from.space);
            let join = points.iter().copied().enumerate().skip(1).take(4).find_map(|(i, at)| {
                if !phys.ready_at(at)
                    || !fnv_nav::pathgrid::PathGrids::segment_respects_subspaces(subs, from.pos, at)
                {
                    return None;
                }
                let pts = if clear(phys, &[from.pos, at], &open) {
                    vec![from.pos, at]
                } else {
                    let route = crate::navmesh::bridge::surface_route(phys, grid, from, at, &local)?;
                    path.expanded += route.expanded;
                    route.points
                };
                (pts.first() == Some(&from.pos)
                    && pts.last() == Some(&at)
                    && !crosses_refusal_departing(phys, &pts, &p.refused_doors))
                .then_some((i, pts))
            });
            let Some((i, pts)) = join else {
                return Err(RouteFailure::blocked("unsupported bank join", &points[..2]));
            };
            points.splice(..=i, pts);
            path.length = points.windows(2).map(|w| Vec3::from(w[0]).distance(w[1].into())).sum();
        }
    }
    let first = path.legs.first().ok_or_else(|| RouteFailure::blocked("empty route", &[]))?;
    let mut stop = first.points.len();
    let mut failure = None;
    let mut unloaded = false;
    let exterior = matches!(from.space, Space::World(_));
    let land = exterior
        && !matches!(queue.surface_frontier, Some(SurfaceStop::Shore(_)))
        && !crate::navmesh::bridge::submerged(phys, from, goal)
        && !phys.player.as_ref().is_some_and(|c| c.swimming);
    if land {
        for (i, w) in first.points.windows(2).enumerate() {
            if w[0] == w[1] {
                continue;
            }
            // The bank planner has already validated directed graph edges.
            if queue.pending_dive.is_some() && grid.has_directed_edge(from.space, w[0], w[1]) {
                continue;
            }
            if !phys.ready_at(w[0]) || !phys.ready_at(w[1]) {
                stop = i + 1;
                unloaded = true;
                failure = Some(RouteFailure::NoValidApproach { which: "unloaded connector", at: w[1] });
                break;
            }
            if first.door.is_some() && i + 2 == first.points.len() {
                continue;
            }
            if first.hops.iter().any(|h| h.point == i) {
                continue;
            }
            if !grid.segment_respects_subspaces_places(Place { pos: w[0], ..from }, Place { pos: w[1], ..from })
                || !clear(phys, w, &open)
            {
                stop = i + 1;
                failure = Some(RouteFailure::obstruction("unsupported or obstructed segment", w));
                break;
            }
        }
    }
    if let Some(reason) = failure {
        let at = first.points[stop - 1];
        if distance(from.pos, at) <= 16.
            || queue.surface_windows >= 32
            || (p.open_locked && !unloaded)
        {
            return Err(reason);
        }
        debug!("frontier at {at:?} before {reason:?}");
        trim(&mut path, stop);
        if queue.frontier_radius().is_none() {
            queue.surface_windows += 1;
        }
        queue.surface_frontier = Some(SurfaceStop::Road(Place { pos: at, ..from }));
    }
    let first = &path.legs[0];
    let at = first.points.last().copied().ok_or_else(|| RouteFailure::blocked("empty leg", &[]))?;
    if first.door.is_some() {
        // Only the local walk and real crossing belong to this follower.
        // The remaining transitions are already owned by the queue.
        path.legs.truncate(2);
        if let Some(landing) = path.legs.get_mut(1) {
            landing.points.truncate(1);
            landing.door = None;
            landing.door_stops.clear();
            landing.hops.clear();
            landing.corridor.clear();
        }
        path.length = path.legs[0].points.windows(2).map(|w| Vec3::from(w[0]).distance(w[1].into())).sum();
    } else if queue.frontier_radius().is_none() && queue.waiting_link().is_none() {
        if from.space != goal.space || at != goal.pos {
            return Err(RouteFailure::NoValidApproach { which: "goal", at: goal.pos });
        }
        return Ok(RouteProgress::Complete(path));
    }
    Ok(RouteProgress::Frontier { path, objective: Place { pos: at, ..from }, destination: goal })
}

/// Evidence is per target and expires without fresh horizontal displacement.
/// Never credit a cell change, a gap in observations, gravity or a teleport.
#[derive(Clone, Copy, Debug, Default)]
pub struct TargetMotion {
    anchor: Option<(FormId, FormId, [f32; 3], f64)>,
    last: f64,
    moving_until: Option<f64>,
}
impl TargetMotion {
    pub fn observe(&mut self, target: FormId, pose: Option<(FormId, [f32; 3])>, now: f64) -> bool {
        let Some((cell, pos)) = pose else {
            *self = Self::default();
            return false;
        };
        if let Some((r, c, start, t)) = self.anchor {
            let dt = now - t;
            let d = distance(start, pos);
            if r == target && c == cell && dt >= 0. && now - self.last <= 0.5 && d <= 8. + dt as f32 * 900. {
                self.last = now;
                if d > 4. && dt > 0. {
                    self.moving_until = Some(now + 0.6);
                    self.anchor = Some((target, cell, pos, now));
                } else if dt > 0.5 {
                    self.anchor = Some((target, cell, pos, now));
                }
                return self.moving_until.is_some_and(|end| now < end);
            }
        }
        self.anchor = Some((target, cell, pos, now));
        self.last = now;
        self.moving_until = None;
        false
    }
}

pub fn moving_actor_pose(g: &Game<'_>, id: FormId) -> Option<(FormId, [f32; 3])> {
    let placed = g.world.placed.get(id);
    let base = g.world.peek(id).map(|s| s.base).or_else(|| placed.map(|p| p.base));
    if !g.is_oblivion()
        || !nvf_play::sim::actor_ref(placed.map(|p| p.sig), base.and_then(|b| g.world.forms.sig(b)))
        || !g.present(id)
        || g.is_dead(id)
        || g.is_immobile(id)
        || g.is_out_cold(id)
        || g.extra.get(&id).is_some_and(|e| e.unconscious || e.restrained || e.knocked_out.is_some())
    {
        return None;
    }
    let (cell, pos) = route_pose(g, id)?;
    Some((cell?, pos))
}
