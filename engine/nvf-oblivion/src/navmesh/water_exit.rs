//! Local player-only recovery. A geometric water level is not a controller state.
use super::*;
use fnv_nav::{Follower, OblivionNavMode};
use fnv_phys::CharacterInput;
use nvf_play::player::{swim_velocity, velocity, MoveIntent, MoveSpeeds, SWIM_SPEEDS};

fn wet_step(
    phys: &PhysState,
    grid: &PathGrids,
    space: Space,
    a: Point,
    b: Point,
    radius: f32,
) -> bool {
    loaded(phys, space, b)
        && crate::navmesh::terrain::ready_for(phys, a, b, radius)
        && grid.segment_respects_subspaces_places(Place { space, pos: a }, Place { space, pos: b })
        && phys.water_safe(a, b)
        && phys.world.water_surface_for(b).is_some()
}

/// Replay the pitched controls on a copy, including the real initial
/// contact. The lattice alone cannot prove the turn into the next bend.
fn strokes(phys: &PhysState, grid: &PathGrids, space: Space, points: &[Point]) -> bool {
    let Some(mut c) = phys.player.clone() else {
        return false;
    };
    let mut next = 0;
    for _ in 0..480 {
        let Some(&at) = points.get(next) else {
            return true;
        };
        let prev = c.feet;
        if dist(prev, at) <= volume::SWIM_CAPTURE {
            next += 1;
            continue;
        }
        let d = Vec3::from(at) - Vec3::from(prev);
        let hd = d.x.atan2(d.y);
        let pitch = volume::swim_pitch(prev, at);
        let [x, y, vertical] = swim_velocity(
            &MoveIntent {
                forward: 1.,
                ..default()
            },
            hd,
            pitch,
            SWIM_SPEEDS,
        );
        let _ = phys.world.plan_move(
            &mut c,
            CharacterInput {
                velocity: [x, y],
                vertical,
                view: Some([hd.sin(), hd.cos()]),
                ..default()
            },
        );
        if !c.swimming
            || c.feet == prev
            || !wet_step(phys, grid, space, prev, c.feet, c.params.radius)
        {
            return false;
        }
    }
    false
}

#[derive(Default)]
pub struct SwimRecovery {
    tried: Vec<(Space, Point, Point)>,
}

impl SwimRecovery {
    /// A confirmed stalled upward stroke may have an embedded graph corner.
    /// Rejoin at that point or the very next wet point, never past a stop.
    pub fn repair(
        &mut self,
        mode: OblivionNavMode,
        phys: &mut PhysState,
        grid: &PathGrids,
        f: &mut Follower,
    ) -> bool {
        let Some(leg) = f.path.legs.get_mut(f.leg) else {
            return false;
        };
        let space = leg.space;
        let Some(&target) = leg.points.get(f.next) else {
            return false;
        };
        let Some(c) = phys.player.as_ref() else {
            return false;
        };
        let start = c.feet;
        let p = c.params;
        let wet =
            |phys: &PhysState, pos| submerged(phys, Place { space, pos }, Place { space, pos });
        if mode != OblivionNavMode::Hybrid
            || !matches!(space, Space::Interior(_))
            || !c.swimming
            || f.holding
            || target[2] <= start[2]
            || !wet(phys, start)
            || !wet(phys, target)
            || self.tried.len() >= 3
            || self
                .tried
                .iter()
                .any(|&(s, a, b)| s == space && b == target && dist(a, start) < p.radius)
        {
            return false;
        }
        self.tried.push((space, start, target));
        for join in [f.next + 1, f.next] {
            let Some(&end) = leg.points.get(join) else {
                continue;
            };
            if !wet(phys, end)
                || dist(start, end) <= volume::SWIM_CAPTURE
                || dist(start, end) > p.height * 4.
                || leg.door_stops.iter().skip(f.stop).any(|s| s.point <= join)
                || leg
                    .hops
                    .iter()
                    .any(|h| h.point <= join && h.point + 1 >= f.next)
            {
                continue;
            }
            let Some((route, expanded)) = volume::volume(phys, grid, space, start, end, 384, None)
            else {
                continue;
            };
            let bends = &route[1..];
            if bends.is_empty()
                || (join == f.next && bends.len() == 1)
                || !strokes(phys, grid, space, bends)
            {
                continue;
            }
            let shift = |i: usize| i - join - 1 + f.next + bends.len();
            for stop in &mut leg.door_stops {
                if stop.point > join {
                    stop.point = shift(stop.point);
                }
            }
            for hop in &mut leg.hops {
                if hop.point > join {
                    hop.point = shift(hop.point);
                }
            }
            leg.points.splice(f.next..=join, bends.iter().copied());
            leg.corridor.clear();
            f.path.expanded += expanded;
            f.path.length = f
                .path
                .legs
                .iter()
                .flat_map(|l| l.points.windows(2))
                .map(|w| dist(w[0], w[1]))
                .sum();
            return true;
        }
        false
    }
}

/// Only replace a vetoed grounded input when normal controller motion can
/// actually enter safe water and connect onward to the wet waypoint.
pub fn wade_departure(
    mode: OblivionNavMode,
    phys: &mut PhysState,
    grid: &PathGrids,
    space: Space,
    heading: f32,
    target: Point,
    intent: &mut MoveIntent,
) -> bool {
    let Some(player) = phys.player.clone() else {
        return false;
    };
    let p = player.params;
    let start = player.feet;
    let Some(z) = phys.world.water_surface_for(start) else {
        return false;
    };
    let goal = Vec3::from(target) - Vec3::from(start);
    if mode != OblivionNavMode::Hybrid
        || !matches!(space, Space::World(_))
        || !player.grounded
        || player.swimming
        || !(p.swim_depth..p.wade_depth).contains(&(z - start[2]))
        || goal.length() > p.height
        || !loaded(phys, space, start)
        || phys
            .ground_below(start, p.skin, p.stair_step_height)
            .is_none()
        || !submerged(
            phys,
            Place { space, pos: start },
            Place { space, pos: target },
        )
        || !phys.water_safe(start, target)
        || !crate::navmesh::terrain::ready_for(phys, start, target, p.radius)
    {
        return false;
    }
    let Some(forward) = goal.truncate().try_normalize() else {
        return false;
    };
    let view = Vec2::new(heading.sin(), heading.cos());
    for angle in [0., 0.4, -0.4, 0.8, -0.8] {
        let dir = Vec2::from_angle(angle).rotate(forward);
        if view.dot(dir) <= 0. {
            continue;
        }
        let trial = MoveIntent {
            forward: dir.dot(view),
            right: dir.dot(Vec2::new(view.y, -view.x)),
            walk: true,
            jump: false,
            ..*intent
        };
        let input = CharacterInput {
            velocity: velocity(&trial, heading, MoveSpeeds::OBSERVED),
            view: Some(view.into()),
            ..default()
        };
        let mut c = player.clone();
        for _ in 0..48 {
            let prev = c.feet;
            let _ = phys.world.plan_move(&mut c, input);
            if c.feet == prev
                || !wet_step(phys, grid, space, prev, c.feet, p.radius)
                || (prev[2] - c.feet[2]).abs() > p.stair_step_height
            {
                break;
            }
            if c.swimming {
                if distance_xy(c.feet, target) + p.skin < goal.truncate().length()
                    && swim(phys, grid, space, c.feet, target)
                {
                    *intent = trial;
                    return true;
                }
                break;
            }
            if !c.grounded {
                break;
            }
        }
    }
    false
}
