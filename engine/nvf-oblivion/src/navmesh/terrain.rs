//! Effective distant heights are hints only. Never add their coordinates
//! to a walk without proving the corresponding local span in live physics.
use super::*;
use fnv_nav::terrain_corridor::{Node, Surface, STEP};
use fnv_world::land::{load_land, LandParts, SIDE};

/// Bounded request-local LAND heightmap cache capacity (~4.4 MiB worst case at
/// 1089 f32s/cell). Evicts one oldest cell on overflow instead of clearing the
/// entire cache so long cross-ridge exterior corridors never thrash [design].
const MAX_CACHED_LAND_CELLS: usize = 1024;

/// Owned by one request in one resolved space. Cache inherited LAND by
/// winning record, but always resolve water through the actual child cell.
#[derive(Default)]
pub(crate) struct Heights {
    cells: HashMap<u32, Option<Vec<f32>>>,
    order: std::collections::VecDeque<u32>,
}

#[derive(Clone, Copy)]
pub(crate) struct Reader<'a> {
    pub water: Option<nvf_play::radiation::WaterPolicy>,
    pub lo: &'a fnv_esm::LoadOrder<'a>,
    pub schema: &'a fnv_esm::Schema,
    pub index: &'a fnv_world::WorldIndex,
}

impl Heights {
    pub(crate) fn sample(
        &mut self,
        data: &Reader<'_>,
        world: u32,
        n: Node,
        depth: f32,
        swim: bool,
        budget: &mut usize,
    ) -> Option<Surface> {
        let [x, y] = n.map(|v| v as f32 * STEP);
        let key = fnv_world::cell_of(x, y);
        let Some(ws) = data.index.worldspaces.get(&world) else {
            return Some(Surface::Missing);
        };
        let Some(cell) = ws.grid.get(&key).and_then(|id| data.index.cells.get(id)) else {
            return Some(Surface::Missing);
        };
        let Some(fid) = cell.land else {
            return Some(Surface::Missing);
        };
        let cached = self.cells.contains_key(&fid);
        if !cached {
            if *budget == 0 {
                return None;
            }
            *budget -= 1;
            if self.cells.len() >= MAX_CACHED_LAND_CELLS {
                while let Some(oldest) = self.order.pop_front() {
                    if self.cells.remove(&oldest).is_some() {
                        break;
                    }
                }
            }
            let heights =
                load_land(data.lo, data.schema, fid, LandParts::HEIGHTS).and_then(|l| l.heights);
            self.cells.insert(fid, heights);
            self.order.push_back(fid);
        }
        let side = (SIDE - 1) as i32;
        let offset = n[1].rem_euclid(side) as usize * SIDE + n[0].rem_euclid(side) as usize;
        let Some(&z) = self.cells[&fid]
            .as_ref()
            .and_then(|v| v.get(offset))
            .filter(|z| z.is_finite())
        else {
            return Some(Surface::Missing);
        };
        Some(match cell.water_surface(ws.default_water_height) {
            Some(level)
                if level > z
                    && data.water.is_some_and(|w| {
                        w.damaging(world, nvf_play::phys::cells::Space::Exterior, x, y)
                    }) =>
            {
                Surface::Hazard(level)
            }
            Some(level) if level - z >= depth && swim => Surface::Water(level),
            Some(level) if level > z => Surface::Uncertain(level),
            _ => Surface::Dry(z),
        })
    }

    #[cfg(test)]
    pub(crate) fn cached_cells(&self) -> usize {
        self.cells.len()
    }
}

pub(crate) enum Probe {
    Pending,
    Unloaded,
    Blocked,
    Walk(Path),
}

/// Bake only the requested tile window. Multiple floors at the same XY
/// remain distinct. Order by live layer continuity before the height hint.
pub(crate) fn probe(
    cache: &mut OblivionRuntimeNavCache,
    phys: &mut PhysState,
    grid: &PathGrids,
    from: Place,
    hint: [f32; 3],
    params: &PathParams,
    layer: usize,
) -> Probe {
    probe_body(cache, phys, grid, from, hint, params, layer, None)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn probe_body(
    cache: &mut OblivionRuntimeNavCache,
    phys: &mut PhysState,
    grid: &PathGrids,
    from: Place,
    hint: [f32; 3],
    params: &PathParams,
    layer: usize,
    actor: Option<fnv_phys::CharacterParams>,
) -> Probe {
    let body = actor
        .or_else(|| phys.player.as_ref().map(|c| c.params))
        .unwrap_or_default();
    let at = match cache.ensure_tiled_baked(from.space, from.pos, hint, phys) {
        EnsureTiles::Deferred => return Probe::Pending,
        EnsureTiles::Unavailable => return Probe::Unloaded,
        EnsureTiles::Ready(tiled) => {
            let Some(tile) = tiled.tile(tiled.tile_coord_of(hint)) else {
                return Probe::Blocked;
            };
            let mut spans = tile
                .nodes()
                .iter()
                .filter(|s| s.enabled && (s.pos[0] - hint[0]).hypot(s.pos[1] - hint[1]) <= 96.)
                .map(|s| s.pos)
                .collect::<Vec<_>>();
            let score = |p: [f32; 3]| {
                (p[0] - hint[0]).hypot(p[1] - hint[1])
                    + 0.6 * (p[2] - from.pos[2]).abs()
                    + 0.2 * (p[2] - hint[2]).abs()
            };
            spans.sort_by(|a, b| score(*a).total_cmp(&score(*b)));
            let Some(&first) = spans.first() else {
                return Probe::Blocked;
            };
            if layer == 0 {
                first
            } else {
                let Some(second) = spans
                    .into_iter()
                    .find(|p| (p[2] - first[2]).abs() > body.height * 0.75)
                else {
                    return Probe::Blocked;
                };
                second
            }
        }
    };
    probe_at(cache, phys, grid, from, at, params, body)
}

pub(crate) fn probe_at(
    cache: &mut OblivionRuntimeNavCache,
    phys: &mut PhysState,
    grid: &PathGrids,
    from: Place,
    at: [f32; 3],
    params: &PathParams,
    body: fnv_phys::CharacterParams,
) -> Probe {
    let subs = grid.subspaces_in(from.space);
    if !phys.ready_at(at) {
        return Probe::Unloaded;
    }
    // Closed hinges stay solid. Opening or transferring is the ordinary
    // door consumer's decision, never a side effect of a terrain probe.
    match cache.route_in_space_outcome(
        from.space,
        from.pos,
        at,
        phys,
        &[],
        &[],
        params.max_expanded.min(24000),
        subs,
    ) {
        NavRouteOutcome::BakeDeferred => Probe::Pending,
        NavRouteOutcome::Failed(_) => Probe::Blocked,
        NavRouteOutcome::Found(route) => {
            let pts = route.points;
            if pts.len() < 2
                || pts.last() != Some(&at)
                || !crate::steering::landing_clear(phys, at, body.radius, body.height, &[])
                || crate::pilot::crosses_refusal(phys, &pts, &params.refused_doors)
            {
                return Probe::Blocked;
            }
            for w in pts.windows(2) {
                if !ready_for(phys, w[0], w[1], body.radius) {
                    return Probe::Unloaded;
                }
                if !PathGrids::segment_respects_subspaces(subs, w[0], w[1])
                    || !clear_segment(phys, w[0], w[1], body)
                {
                    return Probe::Blocked;
                }
            }
            Probe::Walk(bridge::path(from.space, pts, route.expanded))
        }
    }
}

pub(crate) fn ready_for(phys: &PhysState, a: [f32; 3], b: [f32; 3], r: f32) -> bool {
    let delta = Vec3::from(b) - Vec3::from(a);
    let count = (delta.truncate().length() / 64.).ceil().max(1.) as usize;

    count <= 64
        && (0..=count).all(|i| {
            let p = Vec3::from(a) + delta * (i as f32 / count as f32);
            [-r, r].iter().all(|dx| {
                [-r, r]
                    .iter()
                    .all(|dy| phys.ready_at([p.x + dx, p.y + dy, p.z]))
            })
        })
}

/// Dry clearance after verifying the loaded footprint and topology.
pub(crate) fn clear_segment(
    phys: &mut PhysState,
    a: [f32; 3],
    b: [f32; 3],
    body: fnv_phys::CharacterParams,
) -> bool {
    let d = Vec3::from(b) - Vec3::from(a);
    let samples = (d.truncate().length() / 64.).ceil().max(1.) as usize;
    phys.water_safe(a, b)
        && !(0..=samples).any(|i| {
            let pos = (Vec3::from(a) + d * (i as f32 / samples as f32)).to_array();
            phys.world
                .water_surface_for(pos)
                .is_some_and(|z| z - pos[2] >= body.swim_depth)
        })
        && crate::steering::capsule_corridor_clear(phys, a, b, body.radius, body.height, &[])
}

/// Only player-driven TES4 routes opt into avoidance. Classic keeps its original choices.
pub fn player_water_policy(
    mode: crate::nav::OblivionNavMode,
    index: &'static fnv_world::WorldIndex,
    game: &fnv_game::Game<'static>,
    epoch: u64,
    phys: &PhysState,
) -> Option<nvf_play::radiation::WaterPolicy> {
    if mode == crate::nav::OblivionNavMode::ClassicPgrd {
        return None;
    }
    nvf_play::radiation::WaterPolicy::for_player(index, game, epoch, phys)
}

/// Last check after steering, smoothing and local climb/shore assistance.
/// Use a trial body only. Never modify the actual player or the collision map.
pub fn water_stride_safe(
    phys: &PhysState,
    heading: f32,
    pitch: f32,
    intent: &nvf_play::player::MoveIntent,
    target: Option<[f32; 3]>,
) -> bool {
    if phys.route_water.is_none() || (intent.forward == 0. && intent.right == 0. && !intent.jump) {
        return true;
    }
    let Some(mut c) = phys.player.clone() else {
        return false;
    };
    if target.is_some_and(|to| !phys.water_safe(c.feet, to)) {
        return false;
    }
    use nvf_play::player::{swim_velocity, velocity, MoveSpeeds, SWIM_SPEEDS};
    let [x, y, vertical] = if c.swimming {
        swim_velocity(intent, heading, pitch, SWIM_SPEEDS)
    } else {
        let [x, y] = velocity(intent, heading, MoveSpeeds::OBSERVED);
        [x, y, 0.]
    };
    let input = fnv_phys::CharacterInput {
        velocity: [x, y],
        vertical,
        jump: intent.jump,
        view: Some([heading.sin(), heading.cos()]),
        ..Default::default()
    };
    for _ in 0..3 {
        let before = c.feet;
        phys.world.plan_move(&mut c, input);
        if !phys.water_safe(before, c.feet) {
            return false;
        }
    }
    true
}
