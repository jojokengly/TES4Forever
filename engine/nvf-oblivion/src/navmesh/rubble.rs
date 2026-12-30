//! Local, actor-specific proof for missing dry interior links.
//! Never add reciprocal edges, omit door colliders or move the real actor.
use super::*;

struct Span {
    points: Vec<Point>,
    jumps: Vec<usize>,
}

// A centre ray alone puts the low side of a capsule inside a sloping
// ramp. Settle onto the support with the same body used for the trial.
pub(super) fn stance(phys: &mut PhysState, at: Point, p: fnv_phys::CharacterParams) -> Option<Point> {
    let mut filter = navmesh_bake_filter(&[]);
    filter.no_dynamic = false;
    let q = phys.world.queries_no_hitvol();
    for rise in [p.stair_step_height, p.step_height, 8., 2.] {
        let top = [at[0], at[1], at[2] + rise];
        let bottom = [at[0], at[1], at[2] - p.stair_step_height];
        let Some(hit) = q.sweep_capsule(top, bottom, p.radius, p.height, &filter) else {
            continue;
        };
        if hit.distance > p.skin && hit.normal[2] >= p.max_slope_deg.to_radians().cos() {
            let feet = [at[0], at[1], top[2] - hit.distance + p.skin];
            if q.sweep_capsule(
                feet,
                [feet[0], feet[1], feet[2] + 1.],
                p.radius,
                p.height,
                &filter,
            )
            .is_none()
            {
                return Some(feet);
            }
        }
    }
    None
}
fn trial(
    phys: &mut PhysState,
    subs: &[fnv_nav::pathgrid::SubSpaceVolume],
    start: Place,
    end: Place,
    lateral: f32,
    run: Option<f32>,
) -> Option<Span> {
    let mut c = phys.player.clone()?;
    let p = c.params;
    // A recheck starts at the controller's actual grounded stance, not
    // at a fresh downward projection from the middle of the run-up.
    let launching = run == Some(0.);
    let a = if launching {
        if !c.grounded || c.swimming || c.feet != start.pos {
            return None;
        }
        c.feet
    } else {
        stance(phys, start.pos, p)?
    };
    // An intermediate take-off can be a narrow tread beside a riser.
    // Reuse its measured position rather than snapping to the riser.
    let b = if launching {
        end.pos
    } else {
        crate::locomotion::ground_feet(
            phys,
            end.pos,
            p.stair_step_height,
            p.stair_step_height,
            [0.; 2],
            &[],
        )?
        .point
    };
    if a[2] - b[2] > 200. + p.skin {
        return None;
    }
    let dir = (Vec3::from(b) - Vec3::from(a)).truncate().try_normalize()?;
    c.feet = a;
    c.grounded = true;
    c.vertical_speed = 0.;
    c.swimming = false;
    let mut span = Span {
        points: vec![a],
        jumps: Vec::new(),
    };
    let side = Vec3::from(a) + (dir.perp() * lateral).extend(0.);
    let mut aligning = lateral != 0.;
    let mut filter = navmesh_bake_filter(&[]);
    filter.no_dynamic = false;

    // An intermediate launch starts above the approach used at plan
    // time. Include the preceding tread in the support probe. This
    // changes neither the controller's jump nor its collision mask.
    let low = a[2].min(b[2]) - p.stair_step_height - if launching { p.step_height } else { 0. };
    let mut stalled = 0;
    for _ in 0..200 {
        let at = Vec3::from(c.feet);
        if aligning && (at - side).truncate().length() < 4. {
            aligning = false;
            span.points.push(c.feet);
        }
        let d = if aligning {
            side - at
        } else {
            Vec3::from(b) - at
        };
        if !aligning && c.grounded && d.truncate().length() < p.radius && d.z.abs() <= p.step_height
        {
            if !launching && dist(stance(phys, c.feet, p)?, c.feet) > p.step_height {
                return None;
            }
            span.points.push(c.feet);
            return Some(span);
        }
        let jump = !aligning
            && c.grounded
            && span.jumps.len() < 2
            && run.is_some_and(|r| {
                if !span.jumps.is_empty() {
                    return !launching && stalled >= 3 && d.z > p.step_height;
                }
                (at - Vec3::from(*span.points.last().unwrap()))
                    .truncate()
                    .length()
                    >= r
            });
        if jump {
            span.points.push(c.feet);
            span.jumps.push(span.points.len() - 1);
        }
        let prev = c.feet;
        phys.world.plan_move(
            &mut c,
            fnv_phys::CharacterInput {
                velocity: (d.truncate().normalize_or_zero() * 160.).into(),
                jump,
                ..default()
            },
        );
        if c.swimming
            || c.feet[2] < low
            || !PathGrids::segment_respects_subspaces(subs, prev, c.feet)
        {
            return None;
        }
        // Require actual support below the whole trajectory, including
        // the airborne section. Never jump across a missing floor.
        if !c.grounded {
            let high = c.feet[2] + p.stair_step_height;
            phys.world.queries_no_hitvol().ray(
                [c.feet[0], c.feet[1], high],
                [0., 0., -1.],
                high - low,
                &filter,
            )?;
        }
        stalled = if dist(prev, c.feet) < 0.25 {
            stalled + 1
        } else {
            0
        };
        if stalled > 6 {
            return None;
        }
    }
    None
}

pub(super) fn route(
    phys: &mut PhysState,
    grid: &PathGrids,
    nav: &NavGraph,
    from: Place,
    goal: Place,
    params: &PathParams,
) -> Option<Path> {
    let body = phys.player.as_ref()?.params;
    if !loaded(phys, from.space, from.pos)
        || phys.world.fixed_bounds().is_none()
        || !grid.same_subspace_places(from, goal)
    {
        return None;
    }
    let subs = grid.subspaces_in(from.space);
    // If the nearest pair is separated by masonry, ask for another
    // pair rather than relaxing the sweep or mutating the shared grid.
    let mut rejected = vec![];
    // A newly opened movable barrier can make an authored approach
    // usable again. Test the current collision, never the bind pose.
    let mut barriers = params.refused_doors.clone();
    if !barriers.is_empty() {
        barriers.extend(phys.animated.keys().copied());
    }
    'search: for _ in 0..3 {
        let gaps = if params.refused_doors.is_empty() {
            grid.interior_gaps(from, goal, params.max_expanded, &rejected)?
        } else {
            grid.interior_gaps_avoiding(from, goal, params.max_expanded, &rejected, |a, b| {
                crate::pilot::crosses_refusal(phys, &[a.pos, b.pos], &barriers)
            })?
        };
        let mut local = params.clone();
        local.doors = false;
        let mut pos = from;
        let mut points = vec![from.pos];
        let mut hops = Vec::new();
        for (idx, &(mut a, mut b)) in gaps.iter().enumerate() {
            let approach = grid.route(pos, a, &local, nav).ok()?;
            local.max_expanded = local.max_expanded.checked_sub(approach.expanded)?;
            let leg = approach.legs.first()?;
            points.extend(leg.points.iter().skip(1).copied());
            if stance(phys, a.pos, body).is_none() {
                let (i, prev) = points
                    .iter()
                    .enumerate()
                    .rev()
                    .find(|(_, p)| dist(**p, a.pos) > body.radius)?;
                let back = Vec3::from(*prev) - Vec3::from(a.pos);
                let at = (1..=8).find_map(|k| {
                    let p = (Vec3::from(a.pos)
                        + back.normalize() * back.length().min(k as f32 * body.radius * 0.5))
                    .to_array();
                    stance(phys, p, body)
                })?;
                points.truncate(i + 1);
                a.pos = at;
            }
            if dist(a.pos, b.pos) > body.height * 2. {
                if let Some(walk) = surface_route(phys, grid, a, b.pos, &local) {
                    local.max_expanded = local.max_expanded.checked_sub(walk.expanded)?;
                    points.extend(walk.points);
                    pos = b;
                    continue;
                }
            }
            let mut span = trial(phys, subs, a, b, 0., None);
            if span.is_none() && b.pos[2] > a.pos[2] {
                for side in [0., -2.75, 2.75] {
                    span = trial(
                        phys,
                        subs,
                        a,
                        b,
                        body.radius * side,
                        Some(body.radius * 1.2),
                    );
                    if span.is_some() {
                        break;
                    }
                }
            }
            if span.is_none() && b.pos[2] < a.pos[2] {
                // A steep tread is not necessarily a place to stop. Try
                // the next supported anchor along the same directed run.
                let next = gaps.get(idx + 1).map_or(goal, |(p, _)| *p);
                let onward = grid.route(b, next, &local, nav).ok()?;
                for &p in onward.legs.first()?.points.iter().skip(1).take(3) {
                    if dist(p, b.pos) < 4. || dist(p, a.pos) > body.height * 2.5 {
                        continue;
                    }
                    let at = Place { pos: p, ..b };
                    if let Some(down) = trial(phys, subs, a, at, 0., None) {
                        b = at;
                        span = Some(down);
                        break;
                    }
                }
            }
            let Some(span) = span else {
                rejected.push(gaps[idx]);
                continue 'search;
            };
            for j in span.jumps {
                hops.push(fnv_nav::LedgeHop {
                    point: points.len() + j,
                    up: true,
                });
            }
            points.extend(span.points);
            pos = b;
        }
        let tail = grid.route(pos, goal, &local, nav).ok()?;
        points.extend(tail.legs.first()?.points.iter().skip(1).copied());
        // Reconstructed graph runs and floor-projected joins can differ
        // from the proposal. Validate the actual returned polyline too.
        if crate::pilot::crosses_refusal(phys, &points, &barriers) {
            return None;
        }
        let mut out = path(
            from.space,
            points,
            params.max_expanded - local.max_expanded + tail.expanded,
        );
        out.legs[0].hops = hops;
        return Some(out);
    }
    None
}

/// Revalidate a take-off using the actual stance. Never assign the
/// simulated pose to the controller or force an airborne jump.
pub(super) fn can_launch(
    phys: &mut PhysState,
    space: Space,
    feet: Point,
    landing: Point,
    subs: &[fnv_nav::pathgrid::SubSpaceVolume],
) -> bool {
    trial(
        phys,
        subs,
        Place { space, pos: feet },
        Place {
            space,
            pos: landing,
        },
        0.,
        Some(0.),
    )
    .is_some_and(|span| !span.jumps.is_empty())
}

#[cfg(test)]
#[path = "t146b_tests.rs"]
mod t146b_tests;
