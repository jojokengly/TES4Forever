//! Local bridges between authored paths and live walk/swim surfaces.
//! Keep the transient water layer out of the shared, actor-neutral cache.
use super::*;
type Point = [f32; 3];

#[path = "swim_use.rs"]
mod swim_use;
pub use swim_use::{swim_use_path, swim_use_reached, submerged_door, submerged_item};
#[path = "water_exit.rs"]
mod water_exit;
pub use water_exit::{wade_departure, SwimRecovery};
#[path = "volume.rs"]
mod volume;
#[path = "shore.rs"]
mod shore;
#[path = "rubble.rs"]
mod rubble;
pub(crate) use shore::bank_stride;
pub use volume::{swim_arrival, swim_control, swim_walk};

pub(super) fn loaded(phys: &PhysState, space: Space, p: Point) -> bool {
    use nvf_play::phys::cells::Space as Active;
    match (space, phys.space) {
        (Space::World(w), Active::Exterior) => w == phys.worldspace && phys.ready_at(p),
        (Space::Interior(i), Active::Interior(j)) => i == j,
        _ => false,
    }
}

fn dist(a: Point, b: Point) -> f32 {
    Vec3::from(a).distance(b.into())
}

pub(super) fn path(space: Space, points: Vec<Point>, expanded: usize) -> Path {
    Path {
        length: points.windows(2).map(|w| dist(w[0], w[1])).sum(),
        expanded,
        start_snap: 0.,
        goal_snap: 0.,
        legs: vec![Leg {
            space,
            points,
            door: None,
            corridor: vec![],
            door_stops: vec![],
            hops: vec![],
        }],
    }
}

/// A reciprocal XTEL gives the local standing side of a tall load door.
/// This is only a walking endpoint. Activation still uses the original
/// reference, including all live lock and script checks.
pub fn load_door_approach(
    world: &fnv_sim::World<'_>,
    phys: &mut PhysState,
    grid: &PathGrids,
    from: Place,
    goal: Place,
    id: fnv_sim::FormId,
) -> Option<Place> {
    if from.space != goal.space
        || !loaded(phys, goal.space, goal.pos)
        || !phys.ready_at(goal.pos)
        || !world.present(id)
    {
        return None;
    }
    let r = world.placed.get(id)?;
    if world.forms.sig(r.base) != Some(*b"DOOR") || r.pos != goal.pos {
        return None;
    }
    let cell = r.cell?;
    let space = world
        .placed
        .world_of(cell)
        .map_or(Space::Interior(cell.0), |w| Space::World(w.0));
    if space != goal.space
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
    if world.forms.sig(other.base) != Some(*b"DOOR") {
        return None;
    }
    let reverse = other.teleport.filter(|t| t.door == id)?;
    let at = reverse.pos;
    if offset_door(world, id) {
        if world
            .peek(peer)
            .is_some_and(|live| live.pos != other.pos || live.cell != other.cell)
        {
            return None;
        }
        let anchor = grid.nearest_connected_in_space(Place { pos: at, ..goal }, 512.)?;
        if !door_component_connected(grid, from, anchor) {
            return None;
        }
        return exterior_door_stand(phys, grid, goal, id, at, anchor.pos);
    }
    let body = phys.player.as_ref()?.params;
    let max_rise = if matches!(goal.space, Space::World(_)) {
        560.
    } else {
        2. * body.height
    };
    if !phys.ready_at(at)
        || goal.pos[2] - at[2] <= body.stair_step_height
        || goal.pos[2] - at[2] > max_rise
        || (at[0] - goal.pos[0]).hypot(at[1] - goal.pos[1]) > 128.
    {
        return None;
    }
    let floor = crate::locomotion::ground_feet(
        phys,
        at,
        body.stair_step_height,
        body.stair_step_height,
        [0.; 2],
        &[],
    )?;
    let stand = Place {
        pos: floor.point,
        ..goal
    };
    (grid.segment_respects_subspaces_places(stand, goal)
        && crate::steering::landing_clear(phys, stand.pos, body.radius, body.height, &[])
        && (crate::steering::interaction_clear(phys, stand.pos, goal.pos, Some(id))
            || (matches!(goal.space, Space::World(_))
                && first_hit_door(phys, stand.pos, goal.pos, id))))
    .then_some(stand)
}

/// Avoid snapping away from a newly isolated departure onto the far
/// component when the only connecting node was disabled.
pub(crate) fn door_component_connected(grid: &PathGrids, from: Place, anchor: Place) -> bool {
    let Some(origin) = grid.nearest_point_in_space(from, 512.) else {
        return false;
    };
    grid.nearest_connected_in_space(from, 512.) == Some(origin)
        && grid.nearest_connected_in_space(anchor, 1.) == Some(anchor)
        && grid.is_locally_reachable(origin, anchor, 4999)
}

/// A wide reciprocal offset is a route seed, never automatic proximity.
/// Keep this separate from ordinary door activation and from interior ladders.
pub fn offset_door(world: &fnv_sim::World<'_>, id: fnv_sim::FormId) -> bool {
    let Some(r) = world.placed.get(id) else {
        return false;
    };
    let Some(peer) = r.teleport.and_then(|d| world.placed.get(d.door)) else {
        return false;
    };
    let Some(landing) = peer.teleport.filter(|back| back.door == id) else {
        return false;
    };
    r.cell
        .and_then(|cell| world.placed.world_of(cell))
        .is_some()
        && world.forms.sig(r.base) == Some(*b"DOOR")
        && r.pos[2] - landing.pos[2] > fnv_phys::CharacterParams::default().stair_step_height
        && distance_xy(r.pos, landing.pos) > 128.
        && distance_xy(r.pos, landing.pos) <= 260.
}

fn distance_xy(a: Point, b: Point) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

/// Walk to a supported point on the reciprocal side, never up to the
/// authored door pivot. Leave room for the follower's door stop radius.
pub(crate) fn exterior_door_stand(
    phys: &mut PhysState,
    grid: &PathGrids,
    goal: Place,
    id: fnv_sim::FormId,
    landing: Point,
    anchor: Point,
) -> Option<Place> {
    let body = phys.player.as_ref()?.params;
    let pivot = goal.pos;
    let rise = pivot[2] - landing[2];
    if !matches!(goal.space, Space::World(_))
        || !loaded(phys, goal.space, anchor)
        || !phys.ready_at(landing)
        || !phys.ready_at(pivot)
        || rise <= body.stair_step_height
        || rise > 560.
        || distance_xy(landing, pivot) > 260.
        || distance_xy(anchor, landing) > 512.
        || (anchor[2] - landing[2]).abs() > 64.
        || !grid.segment_respects_subspaces_places(
            Place {
                pos: landing,
                ..goal
            },
            goal,
        )
    {
        return None;
    }
    let at = crate::locomotion::ground_feet(
        phys,
        landing,
        body.stair_step_height,
        body.stair_step_height,
        [0.; 2],
        &[],
    )?
    .point;
    if !crate::steering::landing_clear(phys, at, body.radius, body.height, &[]) {
        return None;
    }
    for seed in [at, anchor] {
        let Some(out) = (Vec3::from(seed) - Vec3::from(pivot))
            .truncate()
            .try_normalize()
        else {
            continue;
        };
        for reach in [56., 40., 72., 80.] {
            let xy = Vec3::from(pivot).truncate() + out * reach;
            // The entry marker can sit several treads below the threshold.
            // Probe a wider band, then verify every step from both seeds.
            let Some(hit) = crate::locomotion::ground_feet(
                phys,
                [xy.x, xy.y, at[2]],
                2. * body.stair_step_height,
                body.stair_step_height,
                [0.; 2],
                &[],
            ) else {
                continue;
            };
            let pos = hit.point;
            let stand = Place { pos, ..goal };
            if !phys.ready_at(pos)
                || !grid.segment_respects_subspaces_places(stand, goal)
                || !crate::steering::portal_landing_clear(
                    phys,
                    pos,
                    body.radius,
                    body.height,
                    body.stair_step_height,
                    &[],
                )
                || ![anchor, at].into_iter().all(|p| {
                    grid.segment_respects_subspaces_places(Place { pos: p, ..goal }, stand)
                        && crate::steering::los_walkable_clear(phys, p, pos, &[])
                })
            {
                continue;
            }
            if first_hit_door(phys, pos, pivot, id) {
                return Some(stand);
            }
        }
    }
    None
}

pub fn first_hit_door(
    phys: &mut PhysState,
    feet: Point,
    pivot: Point,
    id: fnv_sim::FormId,
) -> bool {
    let delta = (Vec3::from(pivot) - Vec3::from(feet)).truncate();
    let Some(dir) = delta.try_normalize() else {
        return false;
    };
    let mut filter = crate::steering::static_nav_filter(&[], &[]);
    filter.no_dynamic = false;
    delta.length() <= 128.
        && (-160.0..560.0).contains(&(pivot[2] - feet[2]))
        && phys
            .world
            .queries_no_hitvol()
            .ray(
                [feet[0], feet[1], feet[2] + 60.],
                [dir.x, dir.y, 0.],
                128.,
                &filter,
            )
            .is_some_and(|h| matches!(h.owner,fnv_phys::Owner::Ref{form_id,..} if form_id==id.0))
}

/// A swimmer can start outside the dry graph. Verify the actual body
/// up to its float plane before using that plane as a routing endpoint.
fn swimmer_start(phys: &mut PhysState, grid: &PathGrids, from: Place) -> Option<Place> {
    if !matches!(from.space, Space::World(_)) || !submerged(phys, from, from) {
        return None;
    }
    let body = phys.player.as_ref()?.params;
    let surface = phys.world.water_surface_for(from.pos)?;
    let at = [from.pos[0], from.pos[1], surface - body.float_depth];
    swim(phys, grid, from.space, from.pos, at).then_some(Place { pos: at, ..from })
}

/// Only the locally verified endpoint is eligible. A dry shoal needs a
/// clear final interaction, while an afloat endpoint requires a full sweep.
pub fn aquatic_arrival(
    phys: &mut PhysState,
    grid: &PathGrids,
    from: Place,
    at: Place,
    radius: f32,
) -> bool {
    if submerged(phys, from, at) {
        return swim_arrival(phys, grid, from, at, radius) == Some(true);
    }
    from.space == at.space
        && loaded(phys, at.space, at.pos)
        && dist(from.pos, at.pos) <= radius
        && grid.segment_respects_subspaces_places(from, at)
        && phys.water_safe(from.pos, at.pos)
        && crate::steering::interaction_clear(phys, from.pos, at.pos, None)
}

pub fn swimming_target(game: &fnv_game::Game<'_>, id: fnv_sim::FormId) -> bool {
    game.is_oblivion()
        && game.present(id)
        && (game.aquatic_actor(id) || (game.motion(id).swimming && !game.flies(id)))
}

/// A streamed-out swimmer can guide the next frontier, never prove arrival.
/// Resolve the winning cell at the actual target XY (not a coarse lattice
/// neighbour). Only the loaded column in swimmer_goal can finish the walk.
pub fn aquatic_hint(
    phys: &PhysState,
    grid: &PathGrids,
    lo: &fnv_esm::LoadOrder<'_>,
    schema: &fnv_esm::Schema,
    index: &fnv_world::WorldIndex,
    goal: Place,
) -> Option<Place> {
    use fnv_world::land::{load_land, LandParts, SIDE};
    let Space::World(world) = goal.space else {
        return None;
    };
    if world != phys.worldspace || loaded(phys, goal.space, goal.pos) {
        return None;
    }
    let [x, y, z] = goal.pos;
    let ws = index.worldspaces.get(&world)?;
    let cell = index.cells.get(ws.grid.get(&fnv_world::cell_of(x, y))?)?;
    let level = cell.water_surface(ws.default_water_height)?;
    let body = phys.player.as_ref()?.params;
    let at = Place {
        pos: [x, y, level - body.float_depth],
        ..goal
    };
    if !(level - body.swim_depth < z && z <= level + body.height + body.radius)
        || !grid.segment_respects_subspaces_places(goal, at)
        || phys
            .route_water
            .is_some_and(|w| w.damaging(world, nvf_play::phys::cells::Space::Exterior, x, y))
    {
        return None;
    }
    let heights = load_land(lo, schema, cell.land?, LandParts::HEIGHTS)?.heights?;
    let size = fnv_world::CELL_SIZE;
    let bed = fnv_world::land_surface::grid_height_at(
        &heights,
        SIDE,
        size / (SIDE - 1) as f32,
        x.rem_euclid(size),
        y.rem_euclid(size),
    )?;
    (bed < at.pos[2] - body.skin).then_some(at)
}

/// An aquatic reference may be authored at the surface with its origin
/// above the water. Route the swimmer's feet, retaining the original
/// reference for all visibility, reach and impact decisions.
pub fn aquatic_goal(phys: &mut PhysState, grid: &PathGrids, goal: Place) -> Option<Place> {
    project_actor(phys, grid, goal, false)
}

pub fn swimmer_goal(phys: &mut PhysState, grid: &PathGrids, goal: Place) -> Option<Place> {
    project_actor(phys, grid, goal, true)
}

fn project_actor(
    phys: &mut PhysState,
    grid: &PathGrids,
    goal: Place,
    shore: bool,
) -> Option<Place> {
    if !matches!(goal.space, Space::World(_)) || !loaded(phys, goal.space, goal.pos) {
        return None;
    }
    let body = phys.player.as_ref()?.params;
    let surface = phys.world.water_surface_for(goal.pos)?;
    let [x, y, z] = goal.pos;
    let from = Place {
        pos: phys.player.as_ref()?.feet,
        ..goal
    };
    let afloat = swimmer_start(phys, grid, from).is_some();
    let above = if afloat || shore {
        body.height + body.radius
    } else {
        body.height * 0.5
    };
    if z > surface + above || z <= surface - body.swim_depth {
        return None;
    }
    let projected = [x, y, surface - body.float_depth];
    if shore && !phys.water_safe(projected, projected) {
        return None;
    }
    // Do not put a swimming capsule inside a shoal. An aquatic
    // reference can be above a walkable rock breaking the surface.
    if afloat {
        if let Some(hit) =
            crate::locomotion::ground_feet(phys, goal.pos, body.skin, body.swim_depth, [0.; 2], &[])
        {
            let stand = Place {
                pos: hit.point,
                ..goal
            };
            if (hit.point[2] - surface).abs() <= body.stair_step_height
                && grid.segment_respects_subspaces_places(stand, goal)
                && crate::steering::landing_clear(phys, hit.point, body.radius, body.height, &[])
                && crate::steering::interaction_clear(phys, hit.point, goal.pos, None)
            {
                return Some(stand);
            }
        }
    }
    if shore
        && !swim(
            phys,
            grid,
            goal.space,
            projected,
            [x, y, projected[2] - body.skin],
        )
    {
        return None;
    }
    let mut filter = navmesh_bake_filter(&[]);
    filter.no_dynamic = false;
    let q = phys.world.queries_no_hitvol();
    let top = surface.max(z) + body.skin;
    if q.ray(
        [x, y, top],
        [0., 0., -1.],
        top - surface + body.wade_depth,
        &filter,
    )
    .is_some()
        || !grid.segment_respects_subspaces_places(
            goal,
            Place {
                pos: projected,
                ..goal
            },
        )
        || q.sweep_capsule(projected, [x, y, top], body.radius, body.height, &filter)
            .is_some()
    {
        return None;
    }
    Some(Place {
        pos: projected,
        ..goal
    })
}

pub(crate) fn submerged(phys: &PhysState, from: Place, goal: Place) -> bool {
    from.space == goal.space
        && loaded(phys, goal.space, goal.pos)
        && phys.player.as_ref().is_some_and(|p| {
            phys.world
                .water_surface_for(goal.pos)
                .is_some_and(|z| goal.pos[2] <= z - p.params.swim_depth)
        })
}

fn swim(phys: &mut PhysState, grid: &PathGrids, space: Space, a: Point, b: Point) -> bool {
    let Some(body) = phys.player.as_ref().map(|p| p.params) else {
        return false;
    };
    let mut filter = navmesh_bake_filter(&[]);
    filter.no_dynamic = false;
    let steps = (dist(a, b) / body.radius).ceil().max(1.) as usize;
    if steps > 512 || !phys.water_safe(a, b) || !PathGrids::segment_respects_subspaces(grid.subspaces_in(space), a, b) {
        return false;
    }
    let mut prev = a;
    for i in 0..=steps {
        let pos = Vec3::from(a)
            .lerp(b.into(), i as f32 / steps as f32)
            .to_array();
        if !loaded(phys, space, pos)
            || !phys
                .world
                .water_surface_for(pos)
                .is_some_and(|z| pos[2] <= z - body.swim_depth)
            || phys.terrain_z(pos[0], pos[1]).is_some_and(|z| z > pos[2])
            || phys
                .world
                .queries_no_hitvol()
                .sweep_capsule(prev, pos, body.radius, body.height, &filter)
                .is_some()
        {
            return false;
        }
        prev = pos;
    }
    true
}

/// A local horizon is never a substitute for the original destination.
pub(crate) fn surface_prefix(
    phys: &mut PhysState,
    grid: &PathGrids,
    from: Place,
    goal: Place,
    params: &PathParams,
) -> Option<Path> {
    surface_leg(phys, grid, from, goal, params, false)
}

/// A loaded wet endpoint may be outside the local surface bake. Only the
/// player planner can request a partial leg after a failed full dive.
pub(crate) fn dive_prefix(
    phys: &mut PhysState,
    grid: &PathGrids,
    from: Place,
    goal: Place,
    params: &PathParams,
) -> Option<Path> {
    if !submerged(phys, from, goal)
        || distance_xy(from.pos, goal.pos) <= 256.
        || !phys.water_safe(goal.pos, goal.pos)
        || params.through_disabled
    {
        return None;
    }
    surface_leg(phys, grid, from, goal, params, true)
}

fn surface_leg(
    phys: &mut PhysState,
    grid: &PathGrids,
    from: Place,
    goal: Place,
    params: &PathParams,
    diving: bool,
) -> Option<Path> {
    if !params.water
        || params.max_expanded == 0
        || !matches!(from.space, Space::World(_))
        || from.space != goal.space
        || !loaded(phys, from.space, from.pos)
        || !grid.same_subspace_places(from, goal)
    {
        return None;
    }
    if !phys.water_safe(from.pos, from.pos) { return None; }
    let water = phys.world.water_surface_for(from.pos)?;
    let body = phys.player.as_ref()?.params;
    // Keep exact local dives and deep-start ascent with the dive solver.
    if (!diving && submerged(phys, from, goal))
        || from.pos[2] < water - body.float_depth - body.stair_step_height
    {
        return None;
    }
    // An elevated dry destination may face a cliff. Approach its directed
    // water-side component rather than swimming straight at the rock face.
    let afloat = submerged(phys, from, from);
    let coast = if diving {
        None
    } else {
        grid.nearest_connected_in_space_matching(goal, fnv_world::CELL_SIZE, |p| {
            p[2] <= water && p[2] >= water - body.height * 2.
        })
        .filter(|&bank| grid.is_locally_reachable(bank, goal, params.max_expanded.min(1024)))
    };
    let aim = coast
        .filter(|bank| afloat && dist(from.pos, bank.pos) > body.height * 2.)
        .unwrap_or(goal);
    let delta = Vec3::from(aim.pos) - Vec3::from(from.pos);
    let len = delta.truncate().length();
    if !len.is_finite() || len < 256. {
        return None;
    }
    let dir = delta.truncate() / len;
    let mut at = Vec3::from(from.pos) + dir.extend(0.) * len.min(MAX_RUNTIME_EXTERIOR_RANGE);
    at.z = phys
        .terrain_z(at.x, at.y)
        .unwrap_or(water - body.float_depth)
        .max(water - body.float_depth);
    if !loaded(phys, from.space, at.into()) {
        return None;
    }
    let start = if afloat {
        swimmer_start(phys, grid, from)?
    } else {
        from
    };
    let mut local = surface_window(
        phys,
        grid,
        start,
        at.into(),
        params,
        None,
        &[],
        Some(aim.pos),
    )?;
    // Permit a dry approach only with evidence of a destination shore.
    // For a loaded dive the live submerged endpoint is the evidence;
    // every dry or floating prefix still has to make physical progress.
    if !diving && !afloat && coast.is_none() && !local.points.iter().any(|&pos| submerged(phys, from, Place { pos, ..from })) {
        return None;
    }
    if diving && local.points.last().is_none_or(|&at| distance_xy(at, goal.pos) <= body.radius) {
        return None;
    }
    if start != from {
        local.points.insert(0, from.pos);
    }
    Some(path(from.space, local.points, local.expanded))
}

/// Retry one rejected loaded road edge, preserving both authored ends
/// and all portal metadata. Never repair an off-grid goal chord.
pub(crate) fn repair_grade(
    phys: &mut PhysState,
    grid: &PathGrids,
    path: &mut Path,
    params: &PathParams,
) -> bool {
    let Some(leg) = path.legs.first_mut() else {
        return false;
    };
    let space = leg.space;
    if !matches!(space, Space::World(_)) || !leg.hops.is_empty() || !leg.door_stops.is_empty() {
        return false;
    }
    let subs = grid.subspaces_in(space);
    for i in 1..leg.points.len() {
        let (a, b) = (leg.points[i - 1], leg.points[i]);
        let rise = b[2] - a[2];
        if rise <= 64. || !grid.has_directed_edge(space, a, b) {
            continue;
        }
        let run = distance_xy(a, b);
        if run > crate::steering::SHORTCUT_RANGE
            || rise.atan2(run).to_degrees() > fnv_phys::CharacterParams::default().max_slope_deg
            || !loaded(phys, space, a)
            || !loaded(phys, space, b)
            || !PathGrids::segment_respects_subspaces(subs, a, b)
            || crate::steering::verified_exterior_links(
                Some(phys),
                a,
                &[b],
                b,
                &[],
                subs,
                Some((grid, space)),
            )
        {
            continue;
        }
        let mut local = params.clone();
        local.water = false;
        local.max_expanded = params.max_expanded.saturating_sub(path.expanded).min(1024);
        if local.max_expanded == 0 {
            return false;
        }
        let Some(repair) = local_surface(
            phys,
            grid,
            Place { space, pos: a },
            b,
            &local,
            Some(&mut None),
            &[],
        ) else {
            return false;
        };
        if repair.points.first() != Some(&a)
            || repair.points.last() != Some(&b)
            || repair.points.len() < 3
        {
            return false;
        }
        path.expanded += repair.expanded;
        leg.points.splice(i - 1..=i, repair.points);
        leg.corridor.clear();
        return true;
    }
    false
}

/// A supported interaction stance may sit below a fast travel landing.
/// Use the same controller trial as dry ledge crossings, with a fresh
/// check at takeoff. No link is added to the shared graph.
pub(crate) fn approach_descent(
    phys: &mut PhysState,
    grid: &PathGrids,
    from: Place,
    stand: Place,
) -> Option<Path> {
    if !grid.segment_respects_subspaces_places(from, stand)
        || !dry_step_down(phys, grid.subspaces_in(from.space), from.pos, stand.pos)
    {
        return None;
    }
    let mut route = path(from.space, vec![from.pos, stand.pos], 0);
    route.legs[0].hops.push(fnv_nav::LedgeHop { point: 0, up: false });
    Some(route)
}

fn dry_step_down(
    phys: &mut PhysState,
    subs: &[fnv_nav::pathgrid::SubSpaceVolume],
    feet: Point,
    landing: Point,
) -> bool {
    use crate::steering::{MAX_DROP_HORIZ_DIST, MAX_SAFE_DROP_HEIGHT, MIN_DROP_HEIGHT};
    let drop = feet[2] - landing[2];
    drop > MIN_DROP_HEIGHT && drop <= MAX_SAFE_DROP_HEIGHT
        && distance_xy(feet, landing) <= MAX_DROP_HORIZ_DIST
        && phys.world.water_surface_for(landing).is_none_or(|z| z < landing[2])
        && shore::trial_descent(phys, subs, feet, landing, true)
}

pub(crate) fn surface_route(
    phys: &mut PhysState,
    grid: &PathGrids,
    from: Place,
    to: Point,
    params: &PathParams,
) -> Option<RuntimeNavPath> {
    local_surface(phys, grid, from, to, params, None, &[])
}

fn local_surface(
    phys: &mut PhysState,
    grid: &PathGrids,
    from: Place,
    to: Point,
    params: &PathParams,
    retry: Option<&mut Option<std::sync::Arc<RuntimeNavMesh>>>,
    omit: &[u32],
) -> Option<RuntimeNavPath> {
    surface_window(phys, grid, from, to, params, retry, omit, None)
}


// Only the pilot owns the jobs. The scoped slot lets deeply nested repair
// calls borrow them synchronously, without changing PathParams or retaining
// a scene reference across frames.
#[derive(Default)]
pub(crate) struct DoorBakes {
    meshes: Vec<(Window, std::sync::Arc<RuntimeNavMesh>)>,
    building: Option<(Window, fnv_nav::runtime_navmesh::SurfaceBake)>,
    failed_climbs: Vec<(Point, Point)>,
    deferred: bool,
}

#[derive(Clone, PartialEq)]
struct Window {
    lo: Point,
    hi: Point,
    cell: f32,
    omit: Vec<u32>,
    water: bool,
}

thread_local! {
    static ACTIVE: std::cell::RefCell<Option<DoorBakes>> = const { std::cell::RefCell::new(None) };
}

pub(crate) fn with_bakes<R>(jobs: &mut DoorBakes, f: impl FnOnce() -> R) -> R {
    if ACTIVE.with_borrow(|slot| slot.is_some()) {
        return f();
    }
    struct Restore<'a>(&'a mut DoorBakes);
    impl Drop for Restore<'_> {
        fn drop(&mut self) {
            *self.0 = ACTIVE.take().expect("active door frame");
        }
    }
    jobs.deferred = false;
    ACTIVE.set(Some(std::mem::take(jobs)));
    let _guard = Restore(jobs);
    f()
}

pub(crate) fn deferred() -> bool {
    ACTIVE.with_borrow(|b| b.as_ref().is_some_and(|b| b.deferred))
}

#[allow(clippy::too_many_arguments)]
fn window_mesh(
    space: Space,
    lo: Point,
    hi: Point,
    config: BakeConfig,
    water: bool,
    omit: &[u32],
    sample: impl FnMut(f32, f32, f32, f32) -> Vec<SurfaceHit>,
    edge: impl FnMut(Point, Point) -> bool,
    span: impl FnMut(Point) -> bool,
) -> Option<std::sync::Arc<RuntimeNavMesh>> {
    use std::sync::Arc;
    if !planning_door() {
        return Some(Arc::new(RuntimeNavMesh::bake_with_clearance_and_doors(
            space,
            lo,
            hi,
            config,
            sample,
            edge,
            span,
            &[],
        )));
    }
    ACTIVE.with_borrow_mut(|slot| {
        // Face probes use the shared, fixed-size tiles. Only the landing
        // and the actual exterior leg may start temporary repair windows.
        let jobs = slot.as_mut()?;
        let key = Window {
            lo,
            hi,
            cell: config.cell_size,
            omit: omit.to_vec(),
            water,
        };
        if let Some((_, mesh)) = jobs.meshes.iter().find(|(k, _)| *k == key) {
            return Some(mesh.clone());
        }
        if jobs.deferred || jobs.meshes.len() >= 8 {
            return None;
        }
        let (active, job) = jobs.building.get_or_insert_with(|| {
            (
                key.clone(),
                RuntimeNavMesh::start_surface_bake(space, lo, hi, config),
            )
        });
        if *active != key {
            return None;
        }
        let mut left = door_remaining();
        let before = left;
        let ready = job.advance(&mut left, sample, edge, span);
        door_columns(before - left);
        if !ready {
            jobs.deferred = true;
            return None;
        }
        let (_, job) = jobs.building.take()?;
        let mesh = Arc::new(job.finish()?);
        jobs.meshes.push((key, mesh.clone()));
        Some(mesh)
    })
}

#[allow(clippy::too_many_arguments)]
fn surface_window(
    phys: &mut PhysState,
    grid: &PathGrids,
    from: Place,
    to: Point,
    params: &PathParams,
    retry: Option<&mut Option<std::sync::Arc<RuntimeNavMesh>>>,
    omit: &[u32],
    frontier: Option<Point>,
) -> Option<RuntimeNavPath> {
    let body = phys.player.as_ref()?.params;
    let space = from.space;
    if !from.pos.iter().chain(&to).all(|v| v.is_finite()) {
        return None;
    }
    let a = Vec3::from(from.pos);
    let b = Vec3::from(to);
    if a.distance(b) > fnv_world::CELL_SIZE * 1.5
        || !loaded(phys, space, from.pos)
        || !loaded(phys, space, to)
    {
        return None;
    }
    let pad = if frontier.is_some() {
        960.
    } else if a.distance(b) > MAX_RUNTIME_EXTERIOR_RANGE && !omit.is_empty() {
        640.
    } else {
        320.
    };
    let margin = Vec3::new(pad, pad, 512.);
    let lo = (a.min(b) - margin).to_array();
    let hi = (a.max(b) + margin).to_array();
    // Bounded temporary bake over the local gap. Unsupported columns
    // remain empty. Do not exclude doors or alter the shared tiled cache.
    let mut config = space_bake_config(space).0;
    if retry.is_some() {
        config.cell_size = config.cell_size.min(24.);
    }
    config.max_columns = 40000;
    config.min_headroom = body.height;
    let mut filter = navmesh_bake_filter(omit);
    filter.no_dynamic = false;
    let fixed = phys.world.fixed_bounds();
    let cells = &phys.cells;
    let policy = phys.route_water;
    // Capture the water layer before taking the exclusive scene query.
    let volumes: Vec<_> = policy.into_iter().flat_map(|_| phys.world.placed_water().copied()).collect();
    let surfaces: Vec<_> = policy.into_iter().flat_map(|_| phys.world.water()).collect();
    let safe = |a, b| policy.is_none_or(|p| p.safe(volumes.iter(), |x, y| {
        if let Some((_, z)) = surfaces.iter().find(|(area, _)| *area == fnv_phys::WaterArea::Interior) {
            return Some(*z);
        }
        volumes.iter().filter(|v| v.covers(x, y)).map(|v| v.surface).reduce(f32::max)
            .or_else(|| surfaces.iter().find(|(area, _)| area.contains(x, y)).map(|&(_, z)| z))
    }, a, b));
    let q = phys.world.queries_no_hitvol();
    let subs = grid.subspaces_in(space);
    let check = |q: &fnv_phys::Queries<'_>, u: Point, v: Point| {
        if !safe(u, v) || !PathGrids::segment_respects_subspaces(subs, u, v)
            || (u[2] - v[2]).abs() > body.stair_step_height
            || dist(u, v) > config.cell_size * 2.
        {
            return false;
        }
        // Floating spans require full clearance. Dry spans use the same
        // step-lift allowance as the permanent mesh at stair edges.
        let floating = |p: Point| {
            q.water_surface_for(p)
                .is_some_and(|z| p[2] <= z - body.swim_depth)
        };
        if floating(u)
            && floating(v)
            && q.sweep_capsule(u, v, body.radius, body.height, &filter)
                .is_some()
        {
            return false;
        }
        let lift = |mut x: Point| {
            x[2] += body.stair_step_height;
            x
        };
        span_edge_clear(q, &filter, u, v)
            && q.sweep_capsule(
                lift(u),
                lift(v),
                body.radius,
                body.height - body.stair_step_height,
                &filter,
            )
            .is_none()
    };
    let clear = |u, v| check(&q, u, v);
    let mesh = window_mesh(
        space,
        lo,
        hi,
        config,
        params.water,omit,
        |x, y, low, high| {
            let (gx, gy) = fnv_world::cell_of(x, y);
            if matches!(space, Space::World(_))
                && !cells.contains_key(&nvf_play::phys::cells::PhysCell::Exterior(gx, gy))
            {
                return vec![];
            }
            let mut hits = sample_column_all_layers(&q, &filter, fixed, x, y, low, high);
            // Filter the contact layer, not the entire column: keep dry decks.
            hits.retain(|hit| safe([x, y, hit.z], [x, y, hit.z]));
            if let Some(z) = q.water_surface_for([x, y, high]) {
                let float = z - body.float_depth;
                hits.retain(|h| h.z >= z - body.wade_depth);
                let terrain = cells
                    .get(&nvf_play::phys::cells::PhysCell::Exterior(gx, gy))
                    .and_then(|cell| cell.surface.as_ref())
                    .and_then(|s| {
                        s.height_at(
                            x - gx as f32 * fnv_world::CELL_SIZE,
                            y - gy as f32 * fnv_world::CELL_SIZE,
                        )
                    });
                if params.water
                    && safe([x, y, float], [x, y, float])
                    && terrain.is_none_or(|h| h < float)
                    && q.water_surface_for([x, y, float]) == Some(z)
                    && (low..high).contains(&float)
                    && q.ray([x, y, z], [0., 0., -1.], body.wade_depth, &filter)
                        .is_none()
                {
                    // At a submerged tread the centre ray may be clear
                    // while the foot of the capsule still rests on the rim.
                    // Locate that support instead of losing a whole column.
                    let mut feet = float;
                    if matches!(space, Space::Interior(_)) {
                        let high = float + body.stair_step_height;
                        if let Some(h) = q.sweep_capsule(
                            [x, y, high],
                            [x, y, float],
                            body.radius,
                            body.height,
                            &filter,
                        ) {
                            if h.distance <= body.skin
                                || h.normal[2] < body.max_slope_deg.to_radians().cos()
                            {
                                return hits;
                            }
                            feet = high - h.distance + body.skin;
                        }
                    }
                    if q.sweep_capsule(
                        [x, y, feet],
                        [x, y, feet + 1.],
                        body.radius,
                        body.height,
                        &filter,
                    )
                    .is_none()
                    {
                        hits.push(SurfaceHit::new(feet, 1.));
                    }
                }
            }
            hits
        },
        clear,
        |p| boundary_capsule_clear(&q, &filter, p),
    )?;
    if let Some(goal) = frontier {
        if mesh.snap_node(from.pos).is_some_and(|i| clear(from.pos, mesh.nodes()[i].pos)) {
            return shore::progress(&mesh, from.pos, goal, params.max_expanded, clear);
        }
        // The grid and controller must agree on the join. Never append the
        // raw goal or invent a chord from the player's stranded position.
        let mut prefix = shore::departure(phys, grid, &mesh, from, goal)?;
        let q = phys.world.queries_no_hitvol();
        let join = prefix.pop()?;
        let mut path = shore::progress(&mesh, join, goal, params.max_expanded, |a, b| check(&q, a, b))?;
        path.points.splice(..0, prefix);
        path.length = path.points.windows(2).map(|w| dist(w[0], w[1])).sum();
        return Some(path);
    }
    let route = mesh.find_path_with_policy(
        from.pos,
        to,
        params.max_expanded,
        |_| false,
        |u, v| !PathGrids::segment_respects_subspaces(subs, u, v),
        clear,
    );

    match route {
        Ok(route) => route
            .points
            .windows(2)
            .all(|w| clear(w[0], w[1]))
            .then_some(route),
        Err(PathError::Unreachable { expanded }) => {
            if let Some(out) = retry {
                // An obstacle can occupy the exact interaction origin. On the fine
                // exterior retry, stop on a nearby supported span instead of
                // appending an impossible last chord. Keep the real goal for use.
                let near = mesh.snap_node(to).map(|i| mesh.nodes()[i].pos);
                if let Some(at) = near.filter(|&p| {
                    dist(p, to) <= body.stair_step_height
                        && PathGrids::segment_respects_subspaces(subs, p, to)
                }) {
                    let walk = mesh.find_path_with_policy(
                        from.pos, at, params.max_expanded.saturating_sub(expanded),
                        |_| false,
                        |u, v| !PathGrids::segment_respects_subspaces(subs, u, v),
                        clear,
                    );
                    if let Ok(mut walk) = walk {
                        if walk.points.windows(2).all(|w| clear(w[0], w[1]))
                            && crate::steering::landing_clear(phys, at, body.radius, body.height, &[])
                            && crate::steering::interaction_clear(phys, at, to, None)
                        {
                            walk.expanded += expanded;
                            walk.goal_snap = dist(at, to);
                            return Some(walk);
                        }
                    }
                }
                *out = Some(mesh);
            }
            None
        }
        _ => None,
    }
}

// The first snapped node is not itself proof that the player can
// reach its component. Verify this splice even on an authored prefix.
fn clear_start(phys: &mut PhysState, grid: &PathGrids, from: Place, pts: &[Point]) -> bool {
    let Some(&at) = pts.get(1) else { return false };
    let Some(body) = phys.player.as_ref().map(|p| p.params) else {
        return false;
    };
    loaded(phys, from.space, at)
        && phys.world.fixed_bounds().is_some()
        && PathGrids::segment_respects_subspaces(grid.subspaces_in(from.space), from.pos, at)
        && crate::steering::capsule_corridor_clear(
            phys,
            from.pos,
            at,
            body.radius,
            body.height,
            &[],
        )
}

pub(crate) fn dive(
    grid: &PathGrids,
    nav: &NavGraph,
    from: Place,
    goal: Place,
    params: &PathParams,
    phys: &mut PhysState,
) -> Option<Path> {
    if !phys.water_safe(goal.pos, goal.pos) || !params.water || !submerged(phys,from,goal) || !loaded(phys,from.space,from.pos)
        || !grid.same_subspace_places(from,goal) || params.max_expanded==0 {return None;}
    local_dive(grid,nav,from,goal,params,phys).or_else(|| {
        if !matches!(from.space,Space::Interior(_)) || submerged(phys,from,from) {
            return None;
        }
        shore::inland(phys,grid,nav,from,goal,params)
    })
}

fn local_dive(
    grid:&PathGrids,nav:&NavGraph,from:Place,goal:Place,params:&PathParams,phys:&mut PhysState,
)->Option<Path>{
    if dist(from.pos, goal.pos) > fnv_world::CELL_SIZE * 2. {
        return None;
    }
    let body = phys.player.as_ref()?.params;
    let surface = phys.world.water_surface_for(goal.pos)?;
    let float = surface - body.float_depth;
    let door = grid
        .outgoing(from.space, params, nav)
        .find(|(_, d)| {
            d.door_at == Some(goal.pos) && (params.open_locked || !portal_locked(nav, params, *d))
        })
        .map(|(_, d)| d.door);
    if door.is_none() {
        let any = PathParams {
            open_locked: true,
            through_disabled: true,
            ..default()
        };
        if grid
            .outgoing(from.space, &any, nav)
            .any(|(_, d)| d.door_at == Some(goal.pos))
        {
            return None;
        }
    }
    if swim(phys, grid, from.space, from.pos, goal.pos) {
        return Some(path(from.space, vec![from.pos, goal.pos], 0));
    }
    let mut prefix = vec![from.pos];
    let mut expanded = 0;
    if from.pos[2] > surface - body.swim_depth {
        // Keep the authored dry prefix, excluding the best-effort goal
        // chord. Prove the transition to swimming with loaded collision.
        let approach = crate::pilot::approach(grid, from, goal, params, nav).ok();
        let pts = approach
            .as_ref()
            .and_then(|p| p.legs.first())
            .map_or(&[][..], |l| l.points.as_slice());
        let bank = pts.iter().take(pts.len().saturating_sub(1))
            .find(|p| p[2] <= float && phys.world.water_surface_for(**p) == Some(surface));
        let [x, y, _] = bank.copied().unwrap_or(goal.pos);
        // Close water may be on the other side of a peninsula from the
        // nearest connected dry node. Prefer an actual local shoreline.
        let mut walk = if matches!(from.space, Space::World(_)) {
            surface_route(phys, grid, from, [goal.pos[0], goal.pos[1], float], params)
        } else { None };
        if deferred() {
            return None;
        }
        for (index, &at) in pts
            .iter()
            .enumerate()
            .rev()
            .skip(1)
            .filter(|(_, p)| p[2] > float && p[2] < surface + body.height * 3.)
            .take(3)
        {
            if walk.is_some() { break; }
            if !clear_start(phys, grid, from, &pts[..=index])
                || !crate::steering::verified_exterior_links(
                    None,
                    from.pos,
                    &pts[..=index],
                    at,
                    &[],
                    grid.subspaces_in(from.space),
                    Some((grid, from.space)),
                )
            {
                continue;
            }
            if let Some(local) =
                surface_route(phys, grid, Place { pos: at, ..from }, [x, y, float], params)
            {
                prefix = pts[..index].to_vec();
                walk = Some(local);
                break;
            }
            if deferred() {
                return None;
            }
        }
        if walk.is_none() && matches!(from.space, Space::World(_)) {
            if let Some(p) = shore::offshore(phys, grid, from, goal, params, pts) {
                return Some(p);
            }
            if deferred() {
                return None;
            }
        }
        let walk = walk.or_else(|| {
            (matches!(from.space, Space::Interior(_)) || bank.is_some())
                .then(|| surface_route(phys, grid, from, [x, y, float], params))?
        })?;
        prefix.extend(walk.points);
        prefix.dedup();
        expanded = walk.expanded;
    }
    let start = *prefix.last()?;
    if swim(phys, grid, from.space, start, goal.pos) {
        prefix.push(goal.pos);
        return Some(path(from.space, prefix, expanded));
    }
    if let Some((points, count)) = volume::volume(
        phys,
        grid,
        from.space,
        start,
        goal.pos,
        params.max_expanded.saturating_sub(expanded),
        door,
    ) {
        prefix.extend(points.into_iter().skip(1));
        let snap = dist(*prefix.last()?,goal.pos);
        let mut route = path(from.space, prefix, expanded + count);
        route.goal_snap = snap;
        return Some(route);
    }
    // Dive beside an overhang and approach its opening horizontally.
    let mut remaining_detours = 3;
    for i in 0..16 {
        let (x, y) = (i as f32 * std::f32::consts::TAU / 16.).sin_cos();
        for radius in [128., 256., 384., 512.] {
            let at = |r: f32, z| [goal.pos[0] + x * r, goal.pos[1] + y * r, z];
            let top = at(radius, float);
            let bottom = at(radius, goal.pos[2]);
            if !swim(phys, grid, from.space, top, bottom) {
                continue;
            }
            for reach in [0., 64., 96., 128.] {
                let end = at(reach, goal.pos[2]);
                if swim(phys, grid, from.space, bottom, end)
                    && (reach == 0.
                        || door.is_some_and(|id| {
                            crate::steering::interaction_clear(
                                phys,
                                end,
                                goal.pos,
                                Some(fnv_sim::FormId(id)),
                            )
                        }))
                {
                    if !swim(phys, grid, from.space, start, top) {
                        if remaining_detours == 0 {
                            continue;
                        }
                        remaining_detours -= 1;
                        let Some(detour) =
                            surface_route(phys, grid, Place { pos: start, ..from }, top, params)
                        else {
                            if deferred() {
                                return None;
                            }
                            continue;
                        };
                        prefix.extend(detour.points);
                        expanded += detour.expanded;
                    }
                    prefix.extend([top, bottom, end]);
                    prefix.dedup();
                    let mut p = path(from.space, prefix, expanded);
                    p.goal_snap = reach;
                    return Some(p);
                }
            }
        }
    }
    None
}

pub(crate) fn reconnect(
    grid: &PathGrids,
    nav: &NavGraph,
    from: Place,
    goal: Place,
    params: &PathParams,
    phys: &mut PhysState,
) -> Option<Path> {
    if params.max_expanded == 0 || !loaded(phys, from.space, from.pos) || phys.player.is_none() {
        return None;
    }
    if deferred() { return None; }
    let chain = find_portal_chain_with_stats(grid, nav, from, goal, params).0?;
    let target = Place {
        pos: chain
            .first()
            .and_then(|(_, d)| d.door_at)
            .unwrap_or(goal.pos),
        ..from
    };
    if submerged(phys, from, target) && !chain.is_empty() {
        let leg = dive(grid, nav, from, target, params, phys)?;
        return continue_through(grid, nav, leg, goal, params, &chain);
    }
    if matches!(from.space, Space::Interior(_)) {
        if chain.is_empty() && phys.world.water_surface_for(from.pos).is_none()
            && grid.linked_frontier(from, target, params.max_expanded).is_none()
        {
            return rubble::route(phys, grid, nav, from, target, params);
        }
        // A flooded crossing can join two dry landings. Require an actual
        // floating span, not just a water level somewhere in the cell.
        if !params.water
            || !grid.same_subspace_places(from, target)
            || phys.world.water_surface_for(from.pos).is_none()
            || grid
                .linked_frontier(from, target, params.max_expanded)
                .is_some()
        {
            return None;
        }
        let local = surface_route(phys, grid, from, target.pos, params)?;
        if !local
            .points
            .iter()
            .any(|&pos| submerged(phys, from, Place { pos, ..from }))
        {
            return None;
        }
        return continue_through(
            grid,
            nav,
            path(from.space, local.points, local.expanded),
            goal,
            params,
            &chain,
        );
    }
    if !grid.same_subspace_places(from, target) {
        // A same-world trip may have to leave by a real exit and enter
        // again through another door. Local PGRD approach ignores XTEL.
        return leave_island(grid, nav, from, goal, params, phys);
    }
    if loaded(phys, from.space, target.pos) && chain.is_empty() {
        if let Some(local) = surface_route(phys, grid, from, target.pos, params) {
            return Some(path(from.space, local.points, local.expanded));
        }
        if deferred() {
            return None;
        }
        if params.water {
            if let Some(at) = swimmer_start(phys, grid, from).filter(|p| p.pos != from.pos) {
                if let Some(mut walk) = surface_route(phys, grid, at, target.pos, params) {
                    walk.points.insert(0, from.pos);
                    return Some(path(from.space, walk.points, walk.expanded));
                }
                if deferred() {
                    return None;
                }
            }
        }
        // The hinge bake has its own bounded footprint. The short climb
        // limit must not suppress an activation stop on a longer walk.
        if let Some(p) = hinge_route(phys, grid, nav, from, target.pos, params) {
            return Some(p);
        }
        if deferred() {
            return None;
        }
        if dist(from.pos, target.pos) <= MAX_RUNTIME_EXTERIOR_RANGE {
            let mut retry = None;
            if let Some(local) =
                local_surface(phys, grid, from, target.pos, params, Some(&mut retry), &[])
            {
                let mut result = path(from.space, local.points, local.expanded);
                result.goal_snap = dist(*result.legs[0].points.last()?, target.pos);
                return Some(result);
            }
            if deferred() {
                return None;
            }
            if let Some(uphill) = retry.as_ref().and_then(|mesh| {
                ascend(phys, grid, from, target.pos, params, mesh)
            }) {
                return Some(uphill);
            }
            if deferred() {
                return None;
            }
        }
        // A courtyard can be separated by solid masonry even without SBSP.
        // Allow a real exit and re-entry via connected XTEL nodes. A forced
        // search is not authority to traverse a locked intermediate door.
        if !params.doors || !params.opens_doors {
            return None;
        }
        let mut strict = params.clone();
        strict.open_locked = false;
        strict.max_expanded = strict.max_expanded.min(4999);
        let via = grid.route_guided(from, goal, &strict, nav, |q| {
            (usize::from(q.space != goal.space), (dist(q.pos, goal.pos) * 20.) as u64)
        }).ok()?;
        if via.legs.len() < 2 || via.legs.iter().any(|leg| {
            leg.door.is_some_and(|d| portal_locked(nav, &strict, d))
                || leg.points.windows(2).any(|w| dist(w[0], w[1]) > crate::steering::SHORTCUT_RANGE)
        }) || !clear_start(phys, grid, from, &via.legs[0].points) {
            return None;
        }
        return Some(via);
    }
    if !chain.is_empty() && loaded(phys, from.space, target.pos) {
        if let Some(leg) = hinge_route(phys, grid, nav, from, target.pos, params) {
            if let Some(full) = continue_through(grid, nav, leg, goal, params, &chain) {
                return Some(full);
            }
        }
    }
    // A remote destination isn't loaded. Join the local bank from the
    // verified float plane, keeping the original depth for the follower.
    let rise = if params.water && matches!(from.space, Space::World(_))
        && submerged(phys, from, from)
    {
        Some(swimmer_start(phys, grid, from)?)
    } else {
        None
    };
    let mut candidates: Vec<_> = grid
        .enabled_points()
        .filter(|p| {
            p.space == from.space
                && rise.is_none_or(|at| p.pos[2] > at.pos[2])
                && dist(p.pos, from.pos) < fnv_world::CELL_SIZE
                && loaded(phys, p.space, p.pos)
                && grid.same_subspace_places(from, *p)
        })
        .collect();
    candidates.sort_by(|a, b| dist(a.pos, from.pos).total_cmp(&dist(b.pos, from.pos)));
    let mut pp = params.clone();
    pp.max_expanded = pp.max_expanded.min(4999);
    pp.doors = false;
    // Sample progressively farther connected components. Bound both
    // directed searches and local bakes on malformed or isolated grids.
    let mut bakes = 3;
    let mut last = 0.;
    for near in candidates {
        let d = dist(near.pos, from.pos);
        if d < last + 128. {
            continue;
        }
        last = d;
        // Match the exterior approach heuristic, but require an actual
        // connected tail rather than appending a best-effort final chord.
        let weight = if rise.is_some() { 24. } else { 20. };
        let Ok(mut tail) = grid.route_guided(near, target, &pp, nav, |q| {
            (0, (dist(q.pos, target.pos) * weight) as u64)
        }) else {
            continue;
        };
        let subs = grid.subspaces_in(from.space);
        let tail_ok = crate::steering::verified_exterior_links(
            None,
            near.pos,
            &tail.legs[0].points,
            target.pos,
            &[],
            subs,
            Some((grid, from.space)),
        ) || (chain.is_empty()
            && matches!(
                tail.legs[0].points.as_slice(),
                [prefix @ .., anchor, end]
                    if *end == target.pos
                        && crate::steering::deferred_unloaded_goal_snap(
                            phys, grid, from.space, *anchor, target.pos, subs,
                        )
                        && crate::steering::verified_exterior_links(
                            None,
                            near.pos,
                            prefix,
                            *anchor,
                            &[],
                            subs,
                            Some((grid, from.space)),
                        )
            ));
        if !tail_ok {
            continue;
        }
        if bakes == 0 {
            break;
        }
        bakes -= 1;

        let mut local_params = params.clone();
        if rise.is_some() {
            local_params.max_expanded = params.max_expanded.saturating_sub(tail.expanded);
        }
        if local_params.max_expanded == 0 {
            continue;
        }
        let start = rise.unwrap_or(from);
        let Some(mut local) = surface_route(phys, grid, start, near.pos, &local_params) else {
            if deferred() {
                return None;
            }
            if rise.is_some() {
                continue;
            }
            if tail.legs[0].door_stops.is_empty() && tail.legs[0].hops.is_empty() {
                if let Some(mut approach) = hinge_route(phys, grid, nav, from, near.pos, params) {
                    approach.legs[0]
                        .points
                        .extend_from_slice(&tail.legs[0].points[1..]);
                    approach.length += tail.length;
                    approach.expanded += tail.expanded;
                    return continue_through(grid, nav, approach, goal, params, &chain);
                }
                if deferred() {
                    return None;
                }
            }
            continue;
        };
        if start != from {
            local.points.insert(0, from.pos);
            local.length += dist(from.pos, start.pos);
        }
        let shift = local.points.len().saturating_sub(1);
        for hop in &mut tail.legs[0].hops {
            hop.point += shift;
        }
        for stop in &mut tail.legs[0].door_stops {
            stop.point += shift;
        }
        tail.legs[0].points.splice(..1, local.points);
        tail.length += local.length;
        tail.expanded += local.expanded;
        return continue_through(grid, nav, tail, goal, params, &chain);
    }
    None
}

fn continue_through(
    grid: &PathGrids,
    nav: &NavGraph,
    mut tail: Path,
    goal: Place,
    params: &PathParams,
    chain: &[(Space, DoorEdge)],
) -> Option<Path> {
    let mut pp = params.clone();
    pp.doors = false;
    pp.max_expanded = pp.max_expanded.min(4999);
    for (i, (space, door)) in chain.iter().enumerate() {
        if !params.open_locked && portal_locked(nav, params, *door) {
            return None;
        }
        let next = chain
            .get(i + 1)
            .and_then(|(_, d)| d.door_at)
            .unwrap_or(goal.pos);
        let leg = grid
            .route_guided(
                Place {
                    space: *space,
                    pos: door.arrival,
                },
                Place {
                    space: *space,
                    pos: next,
                },
                &pp,
                nav,
                |q| (0, (dist(q.pos, next) * 20.) as u64),
            )
            .ok()?;
        if leg.legs.iter().any(|l| {
            l.points
                .windows(2)
                .any(|w| dist(w[0], w[1]) > crate::steering::SHORTCUT_RANGE)
        }) {
            return None;
        }
        tail.legs[i].door = Some(*door);
        tail.length += leg.length;
        tail.expanded += leg.expanded;
        tail.legs.extend(leg.legs);
    }
    Some(tail)
}

// Unlike space-only portal search, a trip from an isolated region back
// into the same world has to take at least two directed transitions.
fn leave_island(
    grid: &PathGrids,
    nav: &NavGraph,
    from: Place,
    goal: Place,
    params: &PathParams,
    phys: &mut PhysState,
) -> Option<Path> {
    if goal.space != from.space || grid.subspace_at(from).is_none() {
        return None;
    }
    let mut local = params.clone();
    local.doors = false;
    local.max_expanded = local.max_expanded.min(4999);
    for (dst, exit) in grid.outgoing(from.space, params, nav) {
        let Some(pos) = exit.door_at else { continue };
        let gate = Place {
            space: from.space,
            pos,
        };
        if dst == from.space
            || !grid.same_subspace_places(from, gate)
            || (!params.open_locked && portal_locked(nav, params, exit))
        {
            continue;
        }
        let Ok(mut approach) = grid.route(from, gate, &local, nav) else {
            continue;
        };
        if !clear_start(phys, grid, from, &approach.legs[0].points) {
            continue;
        }
        let landing = Place {
            space: dst,
            pos: exit.arrival,
        };
        let mut onward = params.clone();
        onward.refused_doors.push(exit.to_door);
        // Search connected nodes across spaces. A cheaper space-only
        // chain may join two doors on opposite, disconnected floors.
        // Cap the entire multi-space continuation like a local mesh query.
        onward.max_expanded = onward.max_expanded.min(24000);
        let result = grid.route_guided(landing, goal, &onward, nav, |q| {
            (
                usize::from(q.space != goal.space),
                (dist(q.pos, goal.pos) * 20.) as u64,
            )
        });
        let Ok(p) = result else { continue };
        if approach.legs.iter().chain(&p.legs).any(|l| {
            l.door
                .is_some_and(|d| !params.open_locked && portal_locked(nav, params, d))
                || l.points
                    .windows(2)
                    .any(|w| dist(w[0], w[1]) > crate::steering::SHORTCUT_RANGE)
        }) {
            continue;
        }
        approach.legs[0].door = Some(exit);
        approach.length += p.length;
        approach.expanded += p.expanded;
        approach.legs.extend(p.legs);
        return Some(approach);
    }
    None
}

/// A bounded local search for a single step-up between disconnected
/// components. A trial uses the real capsule controller on a copy. No
/// position, impulse, key or activation is committed by the planner.
fn ascend(
    phys: &mut PhysState,
    grid: &PathGrids,
    from: Place,
    to: Point,
    params: &PathParams,
    mesh: &RuntimeNavMesh,
) -> Option<Path> {
    let subs = grid.subspaces_in(from.space);
    let body = phys.player.as_ref()?.params;
    let component = |root: usize| {
        let mut seen = std::collections::BTreeSet::new();
        let mut todo = vec![root];
        while let Some(i) = todo.pop() {
            if seen.insert(i) {
                if seen.len() > params.max_expanded {
                    return None;
                }
                for edge in mesh.edges_of(i) {
                    if mesh.nodes()[edge.to].enabled {
                        todo.push(edge.to);
                    }
                }
            }
        }
        Some(seen)
    };
    let left = component(mesh.snap_node(from.pos)?)?;
    let right = component(mesh.snap_node(to)?)?;
    if !left.is_disjoint(&right) {
        return None;
    }
    let mut landings = std::collections::HashMap::<_, Vec<_>>::new();
    for j in right {
        let n = &mesh.nodes()[j];
        landings.entry((n.gx, n.gy)).or_default().push(n.pos);
    }
    let mut pairs = vec![];
    for i in left {
        let n = &mesh.nodes()[i];
        let a = n.pos;
        for x in n.gx - 4..=n.gx + 4 {
            for y in n.gy - 4..=n.gy + 4 {
                for &b in landings.get(&(x, y)).into_iter().flatten() {
                    let rise = b[2] - a[2];
                    if rise > body.stair_step_height
                        && rise <= body.jump_height + body.stair_step_height
                        && dist(a, b) <= body.height
                        && PathGrids::segment_respects_subspaces(subs, a, b)
                    {
                        if planning_door() && pairs.len() >= 512 {
                            return None;
                        }
                        pairs.push((dist(a, b), a, b));
                    }
                }
            }
        }
    }
    pairs.sort_by(|a, b| a.0.total_cmp(&b.0));
    for (_, a, b) in pairs.into_iter().take(24) {
        if planning_door() {
            if ACTIVE.with_borrow(|s| {
                s.as_ref()
                    .is_some_and(|j| j.failed_climbs.contains(&(a, b)))
            }) {
                continue;
            }
            if !door_climb() {
                ACTIVE.with_borrow_mut(|s| {
                    if let Some(j) = s {
                        j.deferred = true;
                    }
                });
                break;
            }
            ACTIVE.with_borrow_mut(|s| {
                if let Some(j) = s {
                    j.failed_climbs.push((a, b));
                }
            });
        }
        if !climb_clear(phys, a, b, subs) {
            continue;
        }
        let query = std::cell::RefCell::new(&mut *phys);
        let join = |start, end, budget| {
            mesh.find_path_with_policy(
                start,
                end,
                budget,
                |_| false,
                |u, v| !PathGrids::segment_respects_subspaces(subs, u, v),
                |u, v| {
                    dist(u, v) <= 96.
                        && crate::steering::los_walkable_clear(&mut query.borrow_mut(), u, v, &[])
                },
            )
            .ok()
        };
        let Some(mut prefix) = join(from.pos, a, params.max_expanded) else {
            continue;
        };
        let Some(suffix) = join(b, to, params.max_expanded.saturating_sub(prefix.expanded)) else {
            continue;
        };
        let point = prefix.points.len().checked_sub(1)?;
        prefix.points.extend(suffix.points);
        let mut p = path(from.space, prefix.points, prefix.expanded + suffix.expanded);
        p.legs[0].hops.push(fnv_nav::LedgeHop { point, up: true });
        if planning_door() {
            ACTIVE.with_borrow_mut(|s| {
                if let Some(j) = s {
                    j.failed_climbs.pop();
                }
            });
        }
        return Some(p);
    }
    None
}
pub(crate) fn climb_clear(
    phys: &mut PhysState,
    a: Point,
    b: Point,
    subs: &[fnv_nav::pathgrid::SubSpaceVolume],
) -> bool {
    let Some(mut c) = phys.player.clone() else {
        return false;
    };
    let p = c.params;
    // An interior run of beveled treads can be impassable on
    // foot even with less rise than one full stair step.
    let interior = matches!(phys.space, nvf_play::phys::cells::Space::Interior(_));
    let step = if interior { p.step_height } else { p.stair_step_height };
    let reach = if interior { p.height + p.radius } else { p.height };
    let dip = if interior { p.stair_step_height } else { p.step_height };
    if !a.into_iter().chain(b).all(f32::is_finite)
        || b[2] - a[2] <= step
        || b[2] - a[2] > p.jump_height + p.stair_step_height
        || dist(a, b) > reach
    {
        return false;
    }
    let filter = navmesh_bake_filter(&[]);
    let q = phys.world.queries_no_hitvol();
    for j in 0..=10 {
        let at = Vec3::from(a).lerp(b.into(), j as f32 / 10.);
        let Some(h) = q.ray(
            [at.x, at.y, b[2] + p.skin * 2.],
            [0., 0., -1.],
            b[2] - a[2] + dip,
            &filter,
        ) else {
            return false;
        };
        if h.point[2] < a[2] - dip || h.point[2] > b[2] + p.skin {
            return false;
        }
    }
    c.feet = [a[0], a[1], a[2] + p.skin];
    c.grounded = true;
    c.swimming = false;
    c.vertical_speed = 0.;
    let mut jumped = false;
    for t in 0..85 {
        let d = Vec3::from(b) - Vec3::from(c.feet);
        if jumped
            && c.grounded
            && d.truncate().length() < p.radius * 0.65
            && d.z.abs() < p.step_height
        {
            return true;
        }
        let prev = c.feet;
        let (step, _) = phys.world.plan_move(
            &mut c,
            fnv_phys::CharacterInput {
                velocity: (d.truncate().normalize_or_zero() * 160.).into(),
                jump: t == 1,
                ..default()
            },
        );
        jumped |= step.jump_started;
        if (t > 1 && !jumped)
            || c.feet[2] < a[2] - p.step_height
            || !PathGrids::segment_respects_subspaces(subs, prev, c.feet)
        {
            return false;
        }
    }
    false
}

/// Execute only a planned, still clear step-up. Actual movement and
/// collision stay with the live player controller.
pub fn climb_input(
    phys: &mut PhysState,
    follower: &fnv_nav::Follower,
    heading: f32,
    subs: &[fnv_nav::pathgrid::SubSpaceVolume],
    intent: &mut nvf_play::player::MoveIntent,
) -> bool {
    if let Some((hop, landing)) = follower.hop() {
        if !hop.up {
            let Some(c) = phys.player.as_ref() else { return false };
            let feet = c.feet;
            let dir = (Vec3::from(landing) - Vec3::from(feet)).truncate().normalize_or_zero();
            let (x, y) = heading.sin_cos();
            if !c.grounded || c.swimming || dir.dot(Vec2::new(x, y)) < 0.99 {
                return false;
            }
            let clear = match phys.space {
                nvf_play::phys::cells::Space::Exterior => {
                    let radius = c.params.radius;
                    shore::water_entry(phys, subs, feet, landing)
                        .is_some_and(|at| dist(at, landing) <= radius)
                        || dry_step_down(phys, subs, feet, landing)
                }
                nvf_play::phys::cells::Space::Interior(_) => {
                    feet[2] - landing[2] > 200. && shore::descent(phys, subs, feet, landing)
                }
            };
            if !clear {
                return false;
            }
            intent.walk=true;
            intent.jump=false;
            return true;
        }
    }
    if !climb_leg(follower) {
        return false;
    }
    let Some((hop, landing)) = follower.hop() else {
        return intent.forward > 0.
            && intent.right == 0.
            && !intent.jump
            && follower.path.legs[follower.leg]
                .points
                .get(follower.next)
                .is_some_and(|&target| supported_stride(phys, target, heading, subs));
    };
    let Some(c) = phys.player.as_ref() else {
        return false;
    };
    if !hop.up || c.swimming {
        return false;
    }
    let feet = c.feet;
    let d = Vec3::from(landing) - Vec3::from(feet);
    if d.z <= c.params.stair_step_height {
        return false;
    }
    let (sin, cos) = heading.sin_cos();
    if d.truncate().normalize_or_zero().dot(Vec2::new(sin, cos)) < 0.97 {
        return false;
    }
    if c.grounded {
        let Some(a) = follower.take_off() else {
            return false;
        };
        let space = follower.path.legs[follower.leg].space;
        if dist(a, feet) > c.params.radius || !loaded(phys, space, feet) {
            return false;
        }
        let clear = match space {
            Space::Interior(_) => rubble::can_launch(phys, space, feet, landing, subs),
            Space::World(_) => climb_clear(phys, feet, landing, subs),
        };
        if !clear {
            return false;
        }
        intent.jump = true;
    } else if c.get_velocity()[2] <= 0. {
        return false;
    }
    intent.forward = 1.;
    intent.right = 0.;
    true
}

/// Validate short spans of the local climb corridor when a longer
/// forward probe would look past a bend. The live controller remains
/// responsible for movement and collision.
fn supported_stride(
    phys: &mut PhysState,
    target: Point,
    heading: f32,
    subs: &[fnv_nav::pathgrid::SubSpaceVolume],
) -> bool {
    let Some(mut c) = phys.player.clone() else {
        return false;
    };
    let p = c.params;
    let feet = c.feet;
    let (sin, cos) = heading.sin_cos();
    let delta = Vec3::from(target) - Vec3::from(feet);
    if !c.grounded
        || delta.length() > p.height
        || delta.z.abs() > p.stair_step_height
        || delta
            .truncate()
            .normalize_or_zero()
            .dot(Vec2::new(sin, cos))
            < 0.98
    {
        return false;
    }
    for _ in 0..6 {
        let prev = c.feet;
        phys.world.plan_move(
            &mut c,
            fnv_phys::CharacterInput {
                velocity: [sin * 160., cos * 160.],
                ..default()
            },
        );
        if !c.grounded
            || (c.feet[2] - feet[2]).abs() > p.step_height
            || !PathGrids::segment_respects_subspaces(subs, prev, c.feet)
        {
            return false;
        }
    }
    dist(c.feet, target) + 1. < dist(feet, target)
}

pub fn climb_leg(f: &fnv_nav::Follower) -> bool {
    f.path
        .legs
        .get(f.leg)
        .is_some_and(|leg| leg.hops.iter().any(|h| match leg.space {
            // Keep whiskers from turning away from the verified entry
            // while approaching the bank or walking toward the water.
            Space::World(_) => h.up || h.point == f.next || h.point + 1 == f.next,
            Space::Interior(_) => h.up && h.point.abs_diff(f.next) <= 1,
        }))
}

/// A normal corner tolerance can skip the landing while the capsule is
/// still airborne. Finish the marked crossing before turning away.
pub fn prepare_climb(f: &mut fnv_nav::Follower) {
    if climb_leg(f) {
        f.arrive_radius = if f.hop().is_some() { 4. } else { 10. };
    }
}

/// A closed animated leaf can split a plaza. Bake one candidate at a
/// time and require an actual contact and an activation stop. The live
/// script and door motion still decide whether the follower may pass.
pub(crate) fn hinge_route(
    phys: &mut PhysState,
    grid: &PathGrids,
    nav: &NavGraph,
    from: Place,
    to: Point,
    params: &PathParams,
) -> Option<Path> {
    if !params.opens_doors {
        return None;
    }
    let pad = if dist(from.pos, to) > MAX_RUNTIME_EXTERIOR_RANGE {
        640.
    } else {
        320.
    };
    let eligible: Vec<_> = phys
        .doors
        .iter()
        .filter_map(|(&id, door)| {
            let at = door.pose.position;
            (!posed_door_is_passable(door)
                && !params.refused_doors.contains(&id)
                && (!nav.door_locks.contains_key(&id) || params.owned_doors.contains(&id))
                && !nav.disabled_doors.contains(&id)
                && (0..3).all(|i| {
                    at[i] >= from.pos[i].min(to[i]) - pad && at[i] <= from.pos[i].max(to[i]) + pad
                }))
            .then_some(id)
        })
        .take(4)
        .collect();
    let body = phys.player.as_ref()?.params;
    for id in eligible {
        let Some(local) = local_surface(phys, grid, from, to, params, None, &[id]) else {
            if deferred() {
                return None;
            }
            continue;
        };
        let q = phys.world.queries_no_hitvol();
        let filter = navmesh_bake_filter(&[]);
        for (i, ab) in local.points.windows(2).enumerate() {
            let a = Vec3::from(ab[0]);
            let delta = Vec3::from(ab[1]) - a;
            let Some(dir) = delta.try_normalize() else {
                continue;
            };
            let Some(hit) = q.ray(
                (a + Vec3::Z * body.height * 0.5).into(),
                dir.into(),
                delta.length(),
                &filter,
            ) else {
                continue;
            };
            if !matches!(hit.owner,fnv_phys::Owner::Ref{form_id,..} if form_id==id) {
                continue;
            }
            let near = a + dir * (hit.distance - body.radius - body.skin).max(0.);
            let mut route = path(from.space, local.points, local.expanded);
            route.legs[0].points.insert(i + 1, near.into());
            route.legs[0].door_stops.push(fnv_nav::DoorStop {
                door: id,
                point: i + 1,
            });
            return Some(route);
        }
    }
    None
}

/// Short ground-grid joins may be directly under a raised platform.
/// Prefer a connected surface to a chord through its supporting mesh.
pub(crate) fn support_first_leg(
    phys: &mut PhysState,
    grid: &PathGrids,
    from: Place,
    params: &PathParams,
    route: &mut Path,
) {
    let Some(leg) = route.legs.first_mut() else {
        return;
    };
    if !matches!(from.space, Space::World(_)) || !leg.hops.is_empty() || !leg.door_stops.is_empty()
    {
        return;
    }
    let Some(c) = phys.player.as_ref() else {
        return;
    };
    let Some(&next) = leg.points.get(1) else {
        return;
    };
    if (next[2] - from.pos[2]).abs() <= c.params.height
        || dist(from.pos, next) > crate::steering::SHORTCUT_RANGE
    {
        return;
    }
    let Some(&to) = leg.points.last() else { return };
    if dist(from.pos, to) > MAX_RUNTIME_EXTERIOR_RANGE
        || !grid.same_subspace_places(from, Place { pos: to, ..from })
    {
        return;
    }
    if let Some(local) = surface_route(phys, grid, from, to, params) {
        route.length = route.length - leg.points.windows(2).map(|w| dist(w[0], w[1])).sum::<f32>()
            + local.length;
        route.expanded += local.expanded;
        leg.points = local.points;
        leg.corridor.clear();
    }
}

pub(crate) fn reachable_exit(
    grid: &PathGrids,
    nav: &NavGraph,
    from: Place,
    dst: Space,
    first: &mut DoorEdge,
    params: &PathParams,
) {
    let current = first.door;
    let mut options = grid
        .outgoing(from.space, params, nav)
        .filter(|(space, d)| {
            *space == dst
                && d.door != current
                && d.door_at.is_some()
                && !portal_locked(nav, params, *d)
                && !params.refused_doors.contains(&d.door)
        })
        .map(|(_, d)| d)
        .peekable();
    if options.peek().is_none() {
        return;
    }
    let walk = |door: DoorEdge| {
        let end = Place {
            space: from.space,
            pos: door.door_at?,
        };
        crate::pilot::approach(grid, from, end, params, nav).ok()
    };
    if walk(*first).is_some() {
        return;
    }
    if let Some((_, d)) = options
        .take(8)
        .filter_map(|d| Some((walk(d)?.length, d)))
        .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.door.cmp(&b.1.door)))
    {
        *first = d;
    }
}

#[cfg(test)]
#[path = "t124_tests.rs"]
mod t124_tests;

#[cfg(test)]
#[path = "t127_tests.rs"]
mod t127_tests;

#[cfg(test)]
#[path = "t129_tests.rs"]
mod t129_tests;

#[cfg(test)]
#[path = "t138b_tests.rs"]
mod t138b_tests;

#[cfg(test)]
#[path = "t141c_tests.rs"]
mod t141c_tests;

#[cfg(test)]
#[path = "t143a_tests.rs"]
mod t143a_tests;

#[cfg(test)]
#[path = "t145a_tests.rs"]
mod t145a_tests;

#[cfg(test)]
#[path = "t153d_tests.rs"]
mod t153d_tests;
