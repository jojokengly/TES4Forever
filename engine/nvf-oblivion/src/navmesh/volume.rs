use super::*;
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};

/// A temporary lattice for a loaded swim volume. Nothing here adds edges
/// to the dry graph. Every arc, including the final splice, sweeps the body.
pub(super) fn volume(
    phys: &mut PhysState,
    grid: &PathGrids,
    space: Space,
    start: Point,
    end: Point,
    limit: usize,
    door: Option<u32>,
) -> Option<(Vec<Point>, usize)> {
    search(phys, grid, space, start, &[end], limit, door)
}

pub(super) fn to_stances(
    phys: &mut PhysState,
    grid: &PathGrids,
    space: Space,
    start: Point,
    ends: &[Point],
    limit: usize,
) -> Option<(Vec<Point>, usize)> {
    search(phys, grid, space, start, ends, limit, None)
}

fn search(
    phys: &mut PhysState,
    grid: &PathGrids,
    space: Space,
    start: Point,
    ends: &[Point],
    limit: usize,
    door: Option<u32>,
) -> Option<(Vec<Point>, usize)> {
    let &end = ends.first()?;
    if limit == 0
        || !swim(phys, grid, space, start, start)
        || !submerged(phys, Place { space, pos: start }, Place { space, pos: end })
    {
        return None;
    }
    let stride = phys.player.as_ref()?.params.radius * 2.;
    if !stride.is_finite() || stride <= 0. || !start.into_iter().chain(end).all(f32::is_finite) {
        return None;
    }
    let point = |key: [i32; 3]| std::array::from_fn(|i| start[i] + key[i] as f32 * stride);
    let origin = [0; 3];
    let mut open = BinaryHeap::from([Reverse((0usize, 0usize, origin))]);
    let mut seen = HashMap::from([(origin, (0, origin))]);
    let mut expanded = 0;
    while let Some(Reverse((_, cost, key))) = open.pop() {
        if cost != seen[&key].0 {
            continue;
        }
        if expanded >= limit.min(5000) {
            break;
        }
        expanded += 1;
        let pos = point(key);
        // Load-door origins may be embedded in the door mesh. Stop at
        // a swept node within use range, only with a clear reach to that
        // specific door. Neither the door nor any intervening mesh is omitted.
        let exact = ends.iter().copied().find(|&at| {
            (ends.len() == 1 || dist(pos, at) <= stride * 4.) && swim(phys, grid, space, pos, at)
        });
        if exact.is_some()
            || (dist(pos, end) <= 112.
                && door.is_some_and(|id| {
                    grid.segment_respects_subspaces_places(
                        Place { space, pos },
                        Place { space, pos: end },
                    ) && crate::steering::interaction_clear(
                        phys,
                        pos,
                        end,
                        Some(fnv_sim::FormId(id)),
                    )
                }))
        {
            let mut points = vec![exact.unwrap_or(pos), pos];
            let mut k = key;
            while k != origin {
                k = seen[&k].1;
                let p = point(k);
                let n = points.len();
                if swim(phys, grid, space, p, points[n - 2]) {
                    points.pop();
                }
                points.push(p);
            }
            points.reverse();
            points.dedup();
            return Some((points, expanded));
        }
        for i in 0..3 {
            for dir in [-1, 1] {
                let mut next = key;
                next[i] += dir;
                let g = cost + 1;
                if seen.get(&next).is_some_and(|v| v.0 <= g) {
                    continue;
                }
                let at = point(next);
                if swim(phys, grid, space, pos, at) {
                    seen.insert(next, (g, key));
                    // A weighted search spends the bounded expansion budget
                    // near the opening rather than flooding the open sea.
                    let estimate = (dist(at, end) / stride).ceil() as usize * 2;
                    open.push(Reverse((g.saturating_add(estimate), g, next)));
                }
            }
        }
    }
    None
}

/// The shared ground follower consumes vertically aligned corners on XY
/// alone. Hold submerged corners until the swimmer reaches their depth.
pub(super) const SWIM_CAPTURE: f32 = 10.;

/// A pilot decision can drive several physics ticks. Switch gait when
/// one run stroke could cross the waypoint between samples. The forward
/// stroke peaks below 1.25 times base speed (fnv_phys::swim).
pub fn swim_walk(f: &fnv_nav::Follower, feet: Point, dt: f32) -> bool {
    let stride = nvf_play::player::SWIM_SPEEDS.run * dt * 1.25;
    stride > SWIM_CAPTURE && f.path.legs.get(f.leg)
        .and_then(|leg| leg.points.get(f.next))
        .is_some_and(|&target| dist(feet, target) <= stride)
}

fn swim_waypoint(phys: &PhysState, f: &mut fnv_nav::Follower, feet: Point) -> Option<Point> {
    let leg = f.path.legs.get(f.leg)?;
    // A dry destination may follow a vertical ascent out of deep water.
    // Leave ordinary dry-to-dry exterior routes alone.
    let wet = |&pos: &Point| {
        let place = Place { space: leg.space, pos };
        submerged(phys, place, place)
    };
    if matches!(leg.space, Space::World(_))
        && !leg.points.first().is_some_and(wet)
        && !leg.points.last().is_some_and(wet)
    {
        return None;
    }
    if f.holding || !phys.player.as_ref()?.swimming {
        return None;
    }
    loop {
        let pos = *leg.points.get(f.next)?;
        let place = Place {
            space: leg.space,
            pos,
        };
        if !phys.water_safe(feet, pos) || !submerged(phys, place, place)
            || leg
                .door_stops
                .get(f.stop)
                .is_some_and(|stop| stop.point <= f.next)
        {
            return None;
        }
        if dist(feet, pos) > SWIM_CAPTURE {
            return Some(pos);
        }
        if f.next + 1 == leg.points.len() {
            return None;
        }
        f.next += 1;
    }
}

pub(super) fn swim_pitch(feet: Point, at: Point) -> f32 {
    let d = Vec3::from(at) - Vec3::from(feet);
    let limit = nvf_play::player::MAX_PITCH;
    d.z.atan2(d.truncate().length()).clamp(-limit, limit)
}

/// Heading, pitch and forward input for the current submerged bend.
/// Wait for alignment before stroking to avoid rounding into a ceiling.
pub fn swim_control(
    phys: &PhysState,
    f: &mut fnv_nav::Follower,
    feet: Point,
    heading: f32,
    pitch: f32,
    turn: f32,
) -> Option<(f32, f32, f32)> {
    use fnv_nav::follow::{heading_delta, heading_of, turn_towards};
    let at = swim_waypoint(phys, f, feet)?;
    let xy = [at[0] - feet[0], at[1] - feet[1]];
    let want = heading_of(xy);
    let slope = swim_pitch(feet, at);
    let hd = turn_towards(heading, want, turn);
    let tilt = turn_towards(pitch, slope, turn);
    let facing = xy[0].hypot(xy[1]) < 4. || heading_delta(hd, want).abs() < 0.15;
    let forward = if facing && (tilt - slope).abs() < 0.1 {
        1.
    } else {
        0.
    };
    Some((hd, tilt, forward))
}

/// A vertical separation can be a whole floor even when the XY goal
/// is already underfoot. Keep dry arrival and real activation separate.
pub fn swim_arrival(
    phys: &mut PhysState,
    grid: &PathGrids,
    from: Place,
    to: Place,
    radius: f32,
) -> Option<bool> {
    if !submerged(phys, from, from) || !submerged(phys, from, to) {
        return None;
    }
    Some(dist(from.pos, to.pos) <= radius && swim(phys, grid, from.space, from.pos, to.pos))
}
