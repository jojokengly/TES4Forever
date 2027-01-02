//! Local feeder for a submerged endpoint beyond the walking bake.
//! No new graph edges are persisted. Every non-authored span needs a
//! walkable landing, an actual controller trial, or a swept swim.
use super::*;

fn safe_fall(dz: f32) -> bool {
    dz > 0. && fnv_combat::oblivion::fall_damage_oblivion_height(dz, 0, false) == 0.
}

// Dry balconies may overlook the route down to the water. Verify a walk
// off the lip without jumping. Check support under the trajectory as well
// as collision and the actual landing, so empty shafts are never links.
pub(super) fn descent(
    phys: &mut PhysState,
    subs: &[fnv_nav::pathgrid::SubSpaceVolume],
    a: Point,
    b: Point,
) -> bool {
    trial_descent(phys, subs, a, b, false)
}

pub(super) fn trial_descent(
    phys: &mut PhysState,
    subs: &[fnv_nav::pathgrid::SubSpaceVolume],
    a: Point,
    b: Point,
    exterior: bool,
) -> bool {
    let Some(mut c) = phys.player.clone() else {
        return false;
    };
    let p = c.params;
    if !safe_fall(a[2] - b[2] + p.stair_step_height) {
        return false;
    }
    if exterior {
        // While walking off a rounded lip the live controller can be
        // supported by its rim. Re-snapping to a new flat takeoff here
        // would lose that contact on the next frame.
        if c.feet != a || !c.grounded || c.swimming { return false; }
    } else {
        let Some(stance) = rubble::stance(phys, a, p) else { return false };
        c.feet = stance;
        c.velocity = [0.; 2];
        c.vertical_speed = 0.;
        c.swimming = false;
        c.grounded = true;
    }
    let mut filter = navmesh_bake_filter(&[]);
    filter.no_dynamic = false;
    let mut last = c.feet[2];
    let mut stuck = 0;
    for _ in 0..240 {
        let d = Vec3::from(b) - Vec3::from(c.feet);
        if c.grounded && d.truncate().length() < p.radius && d.z.abs() <= p.stair_step_height {
            // The cone foot rides above its contact. Check the landing
            // at the load-bearing surface, never at an aerial point.
            let at = if exterior {
                let Some(at) = rubble::stance(phys, c.feet, p) else { return false };
                if (at[2] - c.feet[2]).abs() > p.bottom_flat + 2. * p.skin {
                    return false;
                }
                at
            } else { c.feet };
            return crate::steering::landing_clear(phys, at, p.radius, p.height, &[]);
        }
        let before = c.feet;
        let velocity = d.truncate().normalize_or_zero() * if exterior { nvf_play::player::MoveSpeeds::OBSERVED.walk } else { 168. };
        phys.world.plan_move(
            &mut c,
            fnv_phys::CharacterInput {
                velocity: velocity.into(),
                ..default()
            },
        );
        if c.swimming
            || c.feet[2] < b[2] - p.stair_step_height
            || !phys.water_safe(before, c.feet)
            || !PathGrids::segment_respects_subspaces(subs, before, c.feet)
        {
            return false;
        }
        if c.grounded {
            if last > c.feet[2] && !safe_fall(last - c.feet[2]) {
                return false;
            }
            last = c.feet[2];
        } else {
            let high = c.feet[2] + p.stair_step_height;
            if phys
                .world
                .queries_no_hitvol()
                .ray(
                    [c.feet[0], c.feet[1], high],
                    [0., 0., -1.],
                    high - b[2] + p.stair_step_height,
                    &filter,
                )
                .is_none()
            {
                return false;
            }
        }
        stuck = if dist(before, c.feet) < 0.05 {
            stuck + 1
        } else {
            0
        };
        if stuck > 5 {
            return false;
        }
    }
    false
}

fn prefix(
    phys: &mut PhysState,
    grid: &PathGrids,
    nav: &NavGraph,
    from: Place,
    bank: Place,
    params: &PathParams,
    points: &[Place],
) -> Option<Path> {
    let mut local = params.clone();
    local.doors = false;
    if let Ok(path) = grid.route(from, bank, &local, nav) {
        return Some(path);
    }
    if grid
        .linked_frontier(from, bank, params.max_expanded)
        .is_some()
    {
        return None;
    }
    let mut pairs = Vec::new();
    let body = phys.player.as_ref()?.params;
    for &a in points {
        for &b in points {
            let dz = a.pos[2] - b.pos[2];
            if dz <= 200. || !safe_fall(dz + body.stair_step_height) {
                continue;
            }
            let xy = (a.pos[0] - b.pos[0]).hypot(a.pos[1] - b.pos[1]);
            if xy < body.radius * 4.
                || xy > body.height * 4.
                || !grid.segment_respects_subspaces_places(a, b)
            {
                continue;
            }
            let rank = dist(from.pos, a.pos) + dist(a.pos, b.pos) + dist(b.pos, bank.pos);
            pairs.push((rank, a, b));
            if pairs.len() == 128 {
                pairs.select_nth_unstable_by(32, |a, b| a.0.total_cmp(&b.0));
                pairs.truncate(32);
            }
        }
    }
    pairs.sort_by(|a, b| a.0.total_cmp(&b.0));
    for (_, a, b) in pairs.into_iter().take(32) {
        let Ok(mut walk) = grid.route(from, a, &local, nav) else {
            continue;
        };
        let Ok(tail) = grid.route(b, bank, &local, nav) else {
            continue;
        };
        if !descent(phys, grid.subspaces_in(from.space), a.pos, b.pos) {
            continue;
        }
        let leg = walk.legs.first_mut()?;
        leg.hops.push(fnv_nav::LedgeHop {
            point: leg.points.len() - 1,
            up: false,
        });
        leg.points.extend_from_slice(&tail.legs.first()?.points);
        walk.expanded += tail.expanded;
        return Some(walk);
    }
    None
}

pub(super) fn inland(
    phys: &mut PhysState,
    grid: &PathGrids,
    nav: &NavGraph,
    from: Place,
    goal: Place,
    params: &PathParams,
) -> Option<Path> {
    let surface = phys.world.water_surface_for(goal.pos)?;
    let body = phys.player.as_ref()?.params;
    let points: Vec<_> = grid
        .enabled_points()
        .filter(|p| {
            p.space == from.space
                && p.pos[2] > surface - body.swim_depth
                && grid.same_subspace_places(from, *p)
        })
        .take(1025)
        .collect();
    if points.len() > 1024 {
        return None;
    }
    let mut banks: Vec<_> = points
        .iter()
        .copied()
        .filter(|p| {
            p.pos[2] >= surface - body.wade_depth
                && p.pos[2] < surface + body.height
                && dist(p.pos, goal.pos) < fnv_world::CELL_SIZE
        })
        .collect();
    banks.sort_by(|a, b| dist(a.pos, goal.pos).total_cmp(&dist(b.pos, goal.pos)));
    for bank in banks.into_iter().take(4) {
        let Some(tail) = local_dive(grid, nav, bank, goal, params, phys) else {
            continue;
        };
        let Some(mut walk) = prefix(phys, grid, nav, from, bank, params, &points) else {
            continue;
        };
        if walk.expanded.saturating_add(tail.expanded) > params.max_expanded {
            continue;
        }
        let leg = walk.legs.first_mut()?;
        leg.points
            .extend(tail.legs.first()?.points.iter().skip(1).copied());
        walk.length = leg.points.windows(2).map(|p| dist(p[0], p[1])).sum();
        walk.goal_snap = tail.goal_snap;
        walk.expanded += tail.expanded;
        return Some(walk);
    }
    None
}

/// Verify the walk off a low bank into actual deep water with a copy of
/// the live controller. A dry cliff or a wall must never authorize entry.
pub(super) fn water_entry(
    phys: &mut PhysState,
    subs: &[fnv_nav::pathgrid::SubSpaceVolume],
    a: Point,
    b: Point,
) -> Option<Point> {
    let mut c = phys.player.clone()?;
    let p = c.params;
    let z = phys.world.water_surface_for(b)?;
    if !phys.ready_at(a) || !phys.ready_at(b) {
        return None;
    }
    if a[2] > z + p.height || a[2] < z - p.wade_depth || !safe_fall(a[2] - z + p.float_depth) {
        return None;
    }
    c.feet = rubble::stance(phys, a, p)?;
    c.velocity = [0.; 2];
    c.vertical_speed = 0.;
    c.grounded = true;
    c.swimming = false;

    for _ in 0..180 {
        let prev = c.feet;
        let dir = (Vec3::from(b) - Vec3::from(prev))
            .truncate()
            .try_normalize()?;
        phys.world.plan_move(
            &mut c,
            fnv_phys::CharacterInput {
                velocity: (dir * 168.).into(),
                ..default()
            },
        );
        if !phys.ready_at(c.feet)
            || !phys.water_safe(prev, c.feet)
            || !PathGrids::segment_respects_subspaces(subs, prev, c.feet)
            || c.feet[2] < z - p.wade_depth - p.step_height
            || c.feet == prev
        {
            return None;
        }
        if c.swimming
            && c.feet[2] <= z - p.swim_depth
            && phys.world.water_surface_for(c.feet) == Some(z)
        {
            return Some(c.feet);
        }
    }
    None
}

/// A dry component ending on a low quay may have no stair-height
/// edge to the floating layer. Prove each segment independently:
/// walking prefix, controller entry, surface swim, then the dive.
pub(super) fn offshore(
    phys: &mut PhysState,
    grid: &PathGrids,
    from: Place,
    goal: Place,
    params: &PathParams,
    pts: &[Point],
) -> Option<Path> {
    let z = phys.world.water_surface_for(goal.pos)?;
    let body = phys.player.as_ref()?.params;
    let top = [goal.pos[0], goal.pos[1], z - body.float_depth];
    if !swim(phys, grid, from.space, top, goal.pos) {
        return None;
    }
    let subs = grid.subspaces_in(from.space);
    // The closest node can be on a pier or behind a rail. Include
    // neighbouring enabled banks even when the dry approach is one node.
    let mut banks: Vec<_> = grid
        .enabled_points()
        .filter(|p| {
            p.space == from.space
                && p.pos[2] >= z - body.swim_depth
                && p.pos[2] <= z + body.height
                && dist(p.pos, goal.pos) < fnv_world::CELL_SIZE
                && loaded(phys, p.space, p.pos)
                && grid.same_subspace_places(from, *p)
        })
        .map(|p| p.pos)
        .collect();
    banks.sort_by(|a, b| dist(*a, goal.pos).total_cmp(&dist(*b, goal.pos)));
    let mut tried = Vec::new();
    for bank in std::iter::once(from.pos)
        .chain(pts.iter().copied().rev().skip(1))
        .chain(banks)
    {
        if bank[2] < z - body.swim_depth
            || bank[2] > z + body.height
            || !loaded(phys, from.space, bank)
            || tried.iter().any(|&p| dist(p, bank) < body.radius)
        {
            continue;
        }
        if tried.len() == 10 {
            break;
        }
        tried.push(bank);
        let base = (Vec3::from(top) - Vec3::from(bank))
            .truncate()
            .normalize_or_zero();
        // Probe near the goal bearing first, then both sides. A slid
        // trajectory may not be reproducible when aimed at its end:
        // repeat the trial toward the actual candidate before accepting.
        for step in 0..24 {
            let angle = (if step % 2 == 0 { -1. } else { 1. }) * ((step + 1) / 2) as f32 * 15.;
            let dir = bevy::math::Vec2::from_angle(angle.to_radians()).rotate(base);
            let probe = (Vec3::from(bank) + (dir * 480.).extend(0.)).to_array();
            let Some(at) = water_entry(phys, subs, bank, probe) else {
                continue;
            };
            let Some(check) = water_entry(phys, subs, bank, at) else {
                continue;
            };
            if dist(check, at) > body.radius || !swim(phys, grid, from.space, at, top) {
                continue;
            }
            let mut walk = if bank == from.pos {
                path(from.space, vec![bank], 0)
            } else {
                let Some(local) = surface_route(phys, grid, from, bank, params) else {
                    if deferred() {
                        return None;
                    }
                    break;
                };
                path(from.space, local.points, local.expanded)
            };
            let leg = &mut walk.legs[0];
            leg.hops.push(fnv_nav::LedgeHop {
                point: leg.points.len() - 1,
                up: false,
            });
            leg.points.extend([at, top, goal.pos]);
            walk.length = leg.points.windows(2).map(|w| dist(w[0], w[1])).sum();
            return Some(walk);
        }
    }
    None
}

/// A walking input can be rejected by the generic slope probe even on
/// a supported traverse. Recheck the next stride with live collision.
pub(crate) fn bank_stride(
    phys: &mut PhysState,
    target: Point,
    subs: &[fnv_nav::pathgrid::SubSpaceVolume],
) -> Option<Vec2> {
    let mut c = phys.player.clone()?;
    let p = c.params;
    let start = c.feet;
    let goal = Vec3::from(target) - Vec3::from(start);
    if c.swimming
        || !c.grounded
        || goal.truncate().length() > p.height
        || goal.z.abs() > p.stair_step_height
        || !matches!(phys.space, nvf_play::phys::cells::Space::Exterior)
        || phys.world.water_surface_for(start).is_none()
    {
        return None;
    }
    let normal = phys
        .ground_below(start, p.skin, p.stair_step_height)?
        .normal;
    if normal[2] >= p.max_slope_deg.to_radians().cos() {
        return None;
    }
    let dir = goal.truncate().try_normalize()?;
    for _ in 0..24 {
        let prev = c.feet;
        phys.world.plan_move(
            &mut c,
            fnv_phys::CharacterInput {
                velocity: (dir * nvf_play::player::MoveSpeeds::OBSERVED.walk).into(),
                ..default()
            },
        );
        let f = c.feet;
        if c.swimming
            || !phys.ready_at(f)
            || !phys.water_safe(prev, f)
            || !PathGrids::segment_respects_subspaces(subs, prev, f)
            || (f[2] - start[2]).abs() > p.stair_step_height
        {
            return None;
        }
        let h = phys.ground_below(f, p.skin, p.stair_step_height)?;
        if !matches!(h.owner, fnv_phys::Owner::Terrain { .. })
            || h.normal[2] <= 0.
            || Vec2::new(h.normal[0], h.normal[1]).dot(dir).abs()
                > h.normal[2] * p.max_slope_deg.to_radians().tan()
        {
            return None;
        }
        if distance_xy(start, f) >= p.radius
            && distance_xy(f, target) + p.skin < goal.truncate().length()
        {
            return Some(dir);
        }
    }
    None
}

/// A controller can move along a bank whose cross-slope excludes every
/// nearby bake centre. Probe the live body without moving the player.
pub(super) fn departure(
    phys: &mut PhysState,
    grid: &PathGrids,
    mesh: &RuntimeNavMesh,
    from: Place,
    goal: Point,
) -> Option<Vec<Point>> {
    let player = phys.player.as_ref()?.clone();
    if player.feet != from.pos || player.swimming {
        return None;
    }
    let p = player.params;
    let mut filter = navmesh_bake_filter(&[]);
    filter.no_dynamic = false;
    let forward = (Vec3::from(goal) - Vec3::from(from.pos))
        .truncate()
        .try_normalize()?;
    let slope = phys.ground_below(from.pos, p.skin, p.stair_step_height)?;
    if !matches!(slope.owner, fnv_phys::Owner::Terrain { .. })
        || slope.normal[2] >= p.max_slope_deg.to_radians().cos()
    {
        return None;
    }
    let contour = Vec2::new(-slope.normal[1], slope.normal[0]).try_normalize()?;
    let tangent = contour * contour.dot(forward).signum();
    for dir in [
        forward,
        tangent,
        Vec2::from_angle(0.5).rotate(forward),
        Vec2::from_angle(-0.5).rotate(forward),
    ] {
        let mut trial = player.clone();
        let mut points = vec![from.pos];
        let mut grounded_z = from.pos[2];
        for tick in 0..128 {
            let prev = trial.feet;
            phys.world.plan_move(
                &mut trial,
                fnv_phys::CharacterInput {
                    velocity: (dir * 150.).into(),
                    ..default()
                },
            );
            let pos = trial.feet;
            if trial.swimming
                || !loaded(phys, from.space, pos)
                || !phys.water_safe(prev, pos)
                || !PathGrids::segment_respects_subspaces(grid.subspaces_in(from.space), prev, pos)
                || (pos[2] - prev[2]).abs() > p.stair_step_height
                || pos[2] < grounded_z && !safe_fall(grounded_z - pos[2])
            {
                break;
            }
            let q = phys.world.queries_no_hitvol();
            let Some(h) = q.ray(
                [pos[0], pos[1], pos[2] + p.skin],
                [0., 0., -1.],
                p.stair_step_height + p.skin,
                &filter,
            ) else {
                break;
            };
            if h.normal[2] <= 0.
                || (pos[2] - h.point[2]).abs() > p.stair_step_height
                || Vec2::new(h.normal[0], h.normal[1]).dot(dir).abs()
                    > h.normal[2] * p.max_slope_deg.to_radians().tan()
            {
                break;
            }
            if trial.grounded {
                grounded_z = pos[2];
            }
            if tick % 8 != 7 {
                continue;
            }
            if distance_xy(*points.last()?, pos) < 1. {
                break;
            }
            points.push(pos);
            if trial.grounded
                && h.normal[2] >= p.max_slope_deg.to_radians().cos()
                && dist(pos, goal) < dist(from.pos, goal)
                && mesh.snap_node(pos).is_some_and(|i| {
                    let n = mesh.nodes()[i].pos;
                    dist(pos, n) <= 48. && (pos[2] - n[2]).abs() <= p.stair_step_height
                })
            {
                return Some(points);
            }
        }
    }
    None
}

/// Search only enabled, directed spans of this already collision-checked
/// window. Reconstruct the actual reached prefix, without a goal chord.
pub(super) fn progress(
    mesh: &RuntimeNavMesh,
    from: Point,
    goal: Point,
    budget: usize,
    clear: impl Fn(Point, Point) -> bool,
) -> Option<RuntimeNavPath> {
    use std::cmp::Reverse;
    use std::collections::BinaryHeap;
    let nodes = mesh.nodes();
    let start = mesh.snap_node(from)?;
    if !clear(from, nodes[start].pos) {
        return None;
    }
    let range = |p: Point| (p[0] - goal[0]).hypot(p[1] - goal[1]);
    let mut parent = vec![usize::MAX; nodes.len()];
    parent[start] = start;
    let mut queue = BinaryHeap::from([Reverse((0u32, start))]);
    let mut best = start;
    let mut expanded = 0;
    while let Some(Reverse((_, i))) = queue.pop() {
        if expanded >= budget {
            break;
        }
        expanded += 1;
        if range(nodes[i].pos) < range(nodes[best].pos) {
            best = i;
        }
        if range(from) - range(nodes[best].pos) >= MAX_RUNTIME_EXTERIOR_RANGE {
            break;
        }
        for edge in mesh.edges_of(i) {
            let j = edge.to;
            if parent[j] != usize::MAX || !nodes[j].enabled || !clear(nodes[i].pos, nodes[j].pos) {
                continue;
            }
            parent[j] = i;
            queue.push(Reverse((range(nodes[j].pos).to_bits(), j)));
        }
    }
    if range(from) - range(nodes[best].pos) < 256. {
        return None;
    }
    let mut points = vec![nodes[best].pos];
    while best != start {
        best = parent[best];
        points.push(nodes[best].pos);
    }
    points.push(from);
    points.reverse();
    Some(RuntimeNavPath {
        expanded,
        raw_node_count: points.len(),
        length: points.windows(2).map(|w| dist(w[0], w[1])).sum(),
        points,
        start_snap: 0.,
        goal_snap: 0.,
        descents: vec![],
    })
}
