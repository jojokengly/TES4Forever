//! Player-only, loaded joins. A successful join never consumes the final goal.
use super::*;
use crate::navmesh::terrain::{self, Probe};
use fnv_nav::{NavGraph, Path, PathGrids, PathParams};
use nvf_play::phys::PhysState;

#[derive(PartialEq)]
struct Key {
    goal: Place,
    collision: (u64, u64),
    access: regional::Policy,
}

#[derive(Default)]
pub(super) struct Joins {
    key: Option<Box<Key>>,
    failed: std::collections::VecDeque<(Place, Place)>,
    recent: Vec<Place>,
    approaches: std::collections::VecDeque<Place>,
    best: Option<f32>,
    flight: Option<(Place, Place)>,
    descent: Option<[f32; 3]>,
}

fn near(a: Place, b: Place) -> bool {
    a.space == b.space && distance(a.pos, b.pos) < 96. && (a.pos[2] - b.pos[2]).abs() < 48.
}

impl Joins {
    pub(super) fn descending(&self, target: [f32; 3]) -> bool {
        self.flight.is_some() && self.descent == Some(target)
    }

    fn remember(&mut self, from: Place, to: Place) {
        if self.failed.len() == 32 {
            self.failed.pop_front();
        }
        self.failed.push_back((from, to));
    }

    // Keep a short history across changes of the inner hint. The LAND
    // corridor tracks its own visits only for a single hint.
    pub(super) fn revisit(&self, at: Place) -> bool {
        self.approaches.iter().any(|&p| near(p, at))
    }

    pub(super) fn observe(&mut self, at: Place) {
        if self.approaches.back() == Some(&at) { return; }
        if self.approaches.len() == 32 { self.approaches.pop_front(); }
        self.approaches.push_back(at);
    }

    pub(super) fn stage(&mut self, from: Place, to: Place) -> bool {
        if self.revisit(to) || self.recent.iter().any(|&p| near(p, to))
            || self.failed.iter().any(|&(a,b)| near(a,from) && near(b,to)) {
            return false;
        }
        self.flight = Some((from,to));
        self.descent = None;
        true
    }

    pub(super) fn stalled(&mut self) -> bool {
        if let Some((a, b)) = self.flight.take() {
            self.remember(a, b);
            return true;
        }
        false
    }

    pub(super) fn arrived(&mut self, here: Place) -> Option<bool> {
        let (a, b) = self.flight.take()?;
        if !near(here, b) || distance(here.pos, b.pos) > 32. {
            self.remember(a, b);
            return Some(false);
        }
        Some(true)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn attempt(
        &mut self,
        grid: &PathGrids,
        nav: &NavGraph,
        from: Place,
        goal: Place,
        params: &PathParams,
        phys: &mut PhysState,
        err: &RouteFailure,
    ) -> Result<Option<Path>, RouteFailure> {
        let Space::World(world) = from.space else {
            return Ok(None);
        };
        let boundary = !grid.same_subspace_places(from, goal);
        if from.space != goal.space
            || params.max_expanded == 0
            || params.open_locked
            || params.through_disabled
            || !matches!(phys.space, nvf_play::phys::cells::Space::Exterior)
            || phys.worldspace != world
            || !phys.ready_at(from.pos)
            || !frontier_accessible(grid, nav, goal, params)
            || !grid.has_space_pgrd(from.space)
            || (!boundary && !err.start_rejected())
        {
            return Ok(None);
        }
        let Some(body) = phys
            .player
            .as_ref()
            .filter(|p| !p.swimming)
            .map(|p| p.params)
        else {
            return Ok(None);
        };
        let join_params = super::exterior::exterior_policy_params(params);
        let key = Key {
            goal,
            collision: phys.collision_rev(),
            access: regional::Policy::new(grid, nav, &join_params, phys.travel_serial, &[], body),
        };
        if self.key.as_deref() != Some(&key) {
            *self = Self {
                key: Some(Box::new(key)),
                ..default()
            };
        }
        // Bind rejected attempts to a departure region and floor. Do not
        // forget a detour simply because a different frontier was reached.
        if boundary {
            self.observe(from);
        }
        let remaining = distance(from.pos, goal.pos);
        if self.best.is_none_or(|d| remaining + 96. < d) {
            self.best = Some(remaining);
            self.recent.clear();
        }
        if self.recent.len() >= 8 {
            return Err(RouteFailure::blocked("exterior join cycle", &[]));
        }
        let owner = grid.subspace_at(from);
        let mut options = Vec::new();
        for (a, b) in grid.local_edges(from, crate::navmesh::MAX_RUNTIME_EXTERIOR_RANGE) {
            if grid.subspace_at(a) != owner {
                continue;
            }
            let to = if boundary {
                if grid.subspace_at(b) == owner || !grid.has_directed_edge(from.space, a.pos, b.pos)
                {
                    continue;
                }
                b
            } else {
                a
            };
            if near(from, to)
                || (!boundary && near(goal, to))
                || self.recent.iter().any(|&v| near(v, to))
                || !phys.ready_at(a.pos)
                || !phys.ready_at(to.pos)
            {
                continue;
            }
            let score = distance(to.pos, goal.pos) + 1.45 * distance(from.pos, a.pos);
            options.push((score, a, to));
        }
        options.sort_by(|a, b| a.0.total_cmp(&b.0));
        options.dedup_by_key(|(_, a, b)| (a.pos.map(f32::to_bits), b.pos.map(f32::to_bits)));
        for (_, inner, outer) in options.into_iter().take(12) {
            if self
                .failed
                .iter()
                .any(|&(v, w)| near(v, from) && w == outer)
            {
                continue;
            }
            if !boundary && !grid.is_locally_reachable(inner, goal, params.max_expanded.min(4999)) {
                continue;
            }
            let mut descent = None;
            match join(grid, from, inner, outer, params, phys, body, &mut descent) {
                Probe::Walk(path) => {
                    self.recent.push(from);
                    self.flight = Some((from, outer));
                    self.descent = descent;
                    return Ok(Some(path));
                }
                Probe::Pending => return Err(RouteFailure::Pending("loaded exterior join")),
                Probe::Blocked | Probe::Unloaded => {
                    self.remember(from, outer);
                    return Err(RouteFailure::Pending("next exterior anchor"));
                }
            }
        }
        if self.recent.iter().any(|p| near(*p, from)) {
            return Err(RouteFailure::blocked("exterior join cycle", &[]));
        }
        self.recent.push(from);
        Ok(None)
    }
}

fn support(phys: &mut PhysState, p: Place, body: fnv_phys::CharacterParams) -> Option<[f32; 3]> {
    let floor = crate::locomotion::ground_feet(
        phys,
        p.pos,
        body.step_height,
        body.stair_step_height,
        [0.; 2],
        &[],
    )?;
    let at = floor.point;
    (distance(p.pos, at) < 1.
        && crate::steering::landing_clear(phys, at, body.radius, body.height, &[]))
    .then_some(at)
}

pub(super) fn crossing(
    grid: &PathGrids,
    inner: Place,
    outer: Place,
    params: &PathParams,
    phys: &mut PhysState,
    body: fnv_phys::CharacterParams,
) -> Option<([f32; 3], [f32; 3])> {
    let a = support(phys, inner, body)?;
    let b = support(phys, outer, body)?;
    if !grid.same_subspace_places(inner, Place { pos: a, ..inner })
        || !grid.same_subspace_places(outer, Place { pos: b, ..outer })
    {
        return None;
    }
    if inner != outer {
        // Only the exact, directed edge may leave its volume. Never cross a third volume.
        let src = grid.subspace_at(inner);
        let dst = grid.subspace_at(outer);
        if grid
            .subspaces_in(inner.space)
            .iter()
            .any(|s| Some(s.id) != src && Some(s.id) != dst && s.intersects_segment(a, b))
            || !terrain::ready_for(phys, a, b, body.radius)
            || !terrain::clear_segment(phys, a, b, body)
            || crosses_refusal(phys, &[a, b], &params.refused_doors)
        {
            return None;
        }
    }
    Some((a,b))
}

#[allow(clippy::too_many_arguments)]
fn join(
    grid: &PathGrids,
    from: Place,
    inner: Place,
    outer: Place,
    params: &PathParams,
    phys: &mut PhysState,
    body: fnv_phys::CharacterParams,
    descent: &mut Option<[f32; 3]>,
) -> Probe {
    let Some((a, b)) = crossing(grid,inner,outer,params,phys,body) else {
        return Probe::Blocked;
    };
    let mut result = crate::navmesh::with_shared_nav_cache(|cache| {
        let mut frame = cache.scoped_frame_bake_budget(2.);
        terrain::probe_at(&mut frame, phys, grid, from, a, params, body)
    });
    if inner == outer && matches!(result, Probe::Blocked) {
        if let Some(at) = low_exit(phys, grid, from, params, a) {
            result = crate::navmesh::with_shared_nav_cache(|cache| {
                let mut frame = cache.scoped_frame_bake_budget(2.);
                terrain::probe_at(&mut frame, phys, grid, at, a, params, body)
            });
            if let Probe::Walk(ref mut path) = result {
                *descent = Some(at.pos);
                path.legs[0].points.insert(0, from.pos);
                path.length += separation(from, at);
            }
        }
    }
    if let Probe::Walk(mut path) = result {
        if inner != outer {
            path.legs[0].points.push(b);
            path.length += Vec3::from(a).distance(Vec3::from(b));
        }
        Probe::Walk(path)
    } else {
        result
    }
}

// A tiled walk can strand the character on a low piece of scenery.
// Try a short supported controller rollout, never jumping or editing live feet.
fn low_exit(
    phys: &mut PhysState,
    grid: &PathGrids,
    from: Place,
    params: &PathParams,
    toward: [f32; 3],
) -> Option<Place> {
    let start = Vec3::from(from.pos);
    let d = (Vec3::from(toward) - start).truncate().try_normalize()?;
    let live = phys.player.clone()?;
    let p = live.params;
    let limit = 2. * p.stair_step_height + p.step_height;
    if live.feet != from.pos || start.z - toward[2] < p.stair_step_height {
        return None;
    }
    for offset in [0_f32, 1., -1., 2., -2., 3., -3., 4., -4.] {
        let dir = Vec2::from_angle(offset * std::f32::consts::FRAC_PI_8).rotate(d);
        let mut c = live.clone();
        let mut run = 0.;
        for _ in 0..112 {
            let prev = c.feet;
            phys.world.plan_move(
                &mut c,
                fnv_phys::CharacterInput {
                    velocity: (dir * 150.).into(),
                    ..default()
                },
            );
            let delta = (Vec3::from(c.feet) - start).truncate();
            if c.swimming
                || delta.perp_dot(dir).abs() > p.skin * 3.
                || !phys.ready_at(c.feet)
                || !phys.water_safe(prev, c.feet)
                || !grid.segment_respects_subspaces_places(
                    Place { pos: prev, ..from },
                    Place {
                        pos: c.feet,
                        ..from
                    },
                )
                || !((start.z - limit)..=(start.z + p.stair_step_height)).contains(&c.feet[2])
            {
                break;
            }
            let Some(h) = phys.ground_below(c.feet, p.skin, limit) else {
                break;
            };
            if h.point[2] < start.z - limit || h.normal[2] <= 0. {
                break;
            }
            if h.normal[2] >= p.max_slope_deg.to_radians().cos()
                && start.z - h.point[2] > p.stair_step_height
                && c.grounded
            {
                run += distance(prev, c.feet);
            } else {
                run = 0.;
            }
            if run > p.radius * 2.
                && delta.dot(dir) > p.radius * 3.
                && crate::steering::landing_clear(phys, h.point, p.radius, p.height, &[])
                && terrain::ready_for(phys, from.pos, h.point, p.radius)
                && !crosses_refusal(phys, &[from.pos, h.point], &params.refused_doors)
            {
                return Some(Place {
                    pos: h.point,
                    ..from
                });
            }
        }
    }
    None
}

// A diagonal sweep to a lower tread can hit the top of the current tread.
// Only admit the actual grounded/descending controller motion if it still
// ends on the planned dry landing, with continuous support along the way.
pub(super) fn safe_stride(
    phys: &mut PhysState,
    feet: [f32; 3],
    heading: f32,
    to: [f32; 3],
    subs: &[fnv_nav::pathgrid::SubSpaceVolume],
) -> bool {
    let Some(mut c) = phys.player.clone() else {
        return false;
    };
    let p = c.params;
    let dir = Vec2::new(heading.sin(), heading.cos());
    let d = (Vec3::from(to) - Vec3::from(feet)).truncate();
    let max = 2. * p.stair_step_height + p.step_height;
    if c.feet != feet
        || c.swimming
        || d.normalize_or_zero().dot(dir) < 0.98
        || feet[2] - to[2] > max
        || !terrain::ready_for(phys, feet, to, p.radius)
    {
        return false;
    }
    for _ in 0..180 {
        let prev = c.feet;
        phys.world.plan_move(
            &mut c,
            fnv_phys::CharacterInput {
                velocity: (dir * nvf_play::player::MoveSpeeds::OBSERVED.walk).into(),
                ..default()
            },
        );
        if c.swimming
            || !phys.water_safe(prev, c.feet)
            || !PathGrids::segment_respects_subspaces(subs, prev, c.feet)
            || (feet[2] - c.feet[2]).abs() > max
        {
            return false;
        }
        let Some(h) = phys.ground_below(c.feet, p.skin, max) else {
            return false;
        };
        if h.point[2] < feet[2] - max || h.normal[2] <= 0. {
            return false;
        }
        if c.grounded
            && distance(c.feet, to) < p.radius
            && (c.feet[2] - to[2]).abs() <= p.step_height
            && h.normal[2] >= p.max_slope_deg.to_radians().cos()
        {
            return true;
        }
    }
    false
}
