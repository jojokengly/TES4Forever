//! Fixed-resolution tiled Runtime NavMesh cache, door-neutral live Rapier collision baker
//! with boundary capsule erosion and `DoorPortalVolume` per-actor query filtering,
//! `blocked_edges` avoidance, capsule-swept string-pulling, and multi-space portal router
//! for Native Oblivion (`T204` / `B86`).

use bevy::prelude::*;
use fnv_nav::graph::DoorEdge;
use fnv_nav::pathgrid::PathGrids;
use fnv_nav::{
    BakeConfig, DoorPortalVolume, Leg, NavGraph, Path, PathError, PathParams, Place,
    RuntimeNavMesh, RuntimeNavPath, Space, SurfaceHit, TileCoord, TiledRuntimeNavMesh,
    HARD_MAX_STEP_UP,
};
use fnv_phys::{Filter, Key};
use nvf_play::phys::PhysState;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;


// A player door request can enter several nested repair paths. Limit
// temporary grid work, climb attempts and tiled bakes together. Credits
// are shared by all callees in this thread
// for this invocation only. Never store a physics borrow or a cache lock.
#[derive(Clone, Copy, Default)]
struct DoorWork {
    columns: usize,
    climbs: usize,
    tiles: usize,
}

thread_local! {
    static DOOR_WORK: std::cell::Cell<Option<DoorWork>> = const { std::cell::Cell::new(None) };
}

pub(crate) fn door_frame<T>(f: impl FnOnce() -> T) -> T {
    struct Exit;
    impl Drop for Exit {
        fn drop(&mut self) {
            DOOR_WORK.set(None);
        }
    }
    if DOOR_WORK.get().is_some() {
        return f();
    }
    DOOR_WORK.set(Some(DoorWork::default()));
    let _exit = Exit;
    f()
}

pub(crate) fn planning_door() -> bool {
    DOOR_WORK.get().is_some()
}

fn door_credit(field: impl FnOnce(&mut DoorWork) -> &mut usize, n: usize, limit: usize) -> bool {
    let Some(mut work) = DOOR_WORK.get() else {
        return true;
    };
    let counter = field(&mut work);
    if n > limit.saturating_sub(*counter) {
        return false;
    }
    *counter += n;
    DOOR_WORK.set(Some(work));
    true
}

const SLICE: usize = 512;
pub(crate) fn door_remaining() -> usize {
    SLICE - door_work().0
}
pub(crate) fn door_columns(n: usize) -> bool {
    door_credit(|w| &mut w.columns, n, SLICE)
}
pub(crate) fn door_climb() -> bool {
    door_credit(|w| &mut w.climbs, 1, 2)
}

pub(crate) fn door_work() -> (usize, usize, usize) {
    let work = DOOR_WORK.get().unwrap_or_default();
    (work.columns, work.climbs, work.tiles)
}

/// Process-wide shared Runtime NavMesh cache accessed by both `OblivionAiPlugin` and
/// `PilotPlugin` (and invalidated by `sync_prison_wall` / `reset_runtime`), while unit
/// tests pass an isolated `OblivionRuntimeNavCache::default()` for thread safety.
static SHARED_NAV_CACHE: OnceLock<Mutex<OblivionRuntimeNavCache>> = OnceLock::new();

pub fn with_shared_nav_cache<R>(f: impl FnOnce(&mut OblivionRuntimeNavCache) -> R) -> R {
    let lock = SHARED_NAV_CACHE.get_or_init(|| Mutex::new(OblivionRuntimeNavCache::default()));
    let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    if planning_door() {
        f(&mut guard.scoped_frame_bake_budget(0.))
    } else {
        f(&mut guard)
    }
}

pub fn invalidate_shared_space(space: Space) {
    with_shared_nav_cache(|c| {
        if crate::pilot::motion_trace::enabled() {
            info!(target: "nav_trace", ?space,
                tiles = c.get_tiled(space).map_or(0, |t| t.tile_count()), "shared space discard");
        }
        c.invalidate_space(space);
    });
}

pub fn clear_shared_nav_cache() {
    with_shared_nav_cache(|c| c.clear());
}

/// Maximum horizontal distance (game units) allowed for a direct single-leg
/// `RuntimeNavMesh` route in an exterior worldspace (`Space::World(_)`).
pub const MAX_RUNTIME_EXTERIOR_RANGE: f32 = 2_400.0;

/// Fixed tile width for interior spaces (`76 × 20u = 1520u`, zero inflation in huge dungeons) [design].
const INTERIOR_TILE_SIZE: f32 = 1_520.0;
/// Fixed tile width for exterior spaces (`48 × 32u = 1536u`, stitched across tile borders) [design].
const EXTERIOR_TILE_SIZE: f32 = 1_536.0;
/// Maximum number of exterior tiles retained per worldspace before LRU eviction (`9×9`
/// tiles = `13,824u²`, covering the full `3×3` loaded exterior cell ring without thrashing) [design].
pub const MAX_EXTERIOR_TILES: usize = 81;
/// Boundary capsule erosion radius (`19.0u`): erodes `32u` table gaps (`max clear 16u < 19u`)
/// cleanly shut while keeping `72u` doorways (`>= 26u > 19u` at `20u` grid spacing) open! [design]
const EROSION_CAPSULE_RADIUS: f32 = 19.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum NavCacheKey {
    Interior(u32),
    World(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PendingBakeRequest {
    footprint: (i32, i32, i32, i32),
    last_seen_frame: u64,
}

#[inline]
fn footprint_contains(fp: (i32, i32, i32, i32), tc: TileCoord) -> bool {
    tc.tx >= fp.0 && tc.tx <= fp.2 && tc.ty >= fp.1 && tc.ty <= fp.3
}

/// Per-query outcome distinguishing a per-frame bake-budget deferral from a genuine
/// pathfinding failure (`NoTriangle` / `Unreachable`) so one actor's budget deferral
/// never bleeds into another actor's replan cooldown or silently falls through to a
/// coarse fallback route (`M1`) [design].
#[derive(Clone, Debug)]
pub enum NavRouteOutcome {
    Found(RuntimeNavPath),
    BakeDeferred,
    Failed(PathError),
}

enum EnsureTiles<'a> {
    Ready(&'a TiledRuntimeNavMesh),
    Deferred,
    Unavailable,
}

/// RAII scope guard that activates an opt-in per-frame tile-bake budget and guarantees
/// [`OblivionRuntimeNavCache::end_frame_bake_budget`] runs on scope exit, including unwind.
pub struct BakeBudgetGuard<'a> {
    cache: &'a mut OblivionRuntimeNavCache,
}

impl std::ops::Deref for BakeBudgetGuard<'_> {
    type Target = OblivionRuntimeNavCache;
    fn deref(&self) -> &Self::Target {
        self.cache
    }
}

impl std::ops::DerefMut for BakeBudgetGuard<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.cache
    }
}

impl Drop for BakeBudgetGuard<'_> {
    fn drop(&mut self) {
        self.cache.end_frame_bake_budget();
    }
}

#[derive(Clone, Debug)]
struct CachedTiledSpace {
    tiled: TiledRuntimeNavMesh,
    doors: Vec<DoorPortalVolume>,
    custom_doors: Vec<DoorPortalVolume>,
    refs_built: u64,
    travel_serial: u64,
    tile_cells_sig: HashMap<TileCoord, u64>,
    tile_last_used: HashMap<TileCoord, u64>,
    pending_bakes: std::collections::VecDeque<PendingBakeRequest>,
    baked_ms: f32,
}

/// Bevy resource caching lazily-baked, door-neutral, fixed-resolution tiled 2.5D Runtime NavMeshes.
#[derive(Resource, Default, Debug)]
pub struct OblivionRuntimeNavCache {
    entries: HashMap<NavCacheKey, CachedTiledSpace>,
    custom_space_doors: HashMap<Space, Vec<DoorPortalVolume>>,
    last_travel_serial: u64,
    access_clock: u64,
    budget_frame_seq: u64,
    /// Opt-in per-frame main-thread bake budget `(deadline, tiles_baked_this_frame)`
    /// active only during live `tick_oblivion_ai` frames so exterior cell streaming never
    /// causes multi-tile synchronous frame hitches (`None` = unlimited synchronous bake).
    frame_bake_budget: Option<(Instant, usize)>,
    /// Preserves the shared `(frame_id, deadline, tiles_baked_this_frame)` across multiple
    /// scopes (e.g. `gather` and `step`) within the same live frame so `baked_this_frame`
    /// is never reset mid-frame.
    last_budget_frame: Option<(u64, Instant, usize)>,
    /// Diagnostic mirror of the latest `ensure_tiled_baked` deferral status. Callers should
    /// consume [`NavRouteOutcome::BakeDeferred`] directly for per-actor cooldown decisions.
    last_query_bake_deferred: bool,
    pub total_bakes: u64,
    pub total_rebakes: u64,
    pub total_queries: u64,
    pub total_budget_deferrals: u64,
}

fn hash_loaded_cells_in_rect(phys: &PhysState, lo_xy: [f32; 2], hi_xy: [f32; 2]) -> u64 {
    use nvf_play::phys::cells::PhysCell;
    let gx0 = (lo_xy[0] / 4096.0).floor() as i32;
    let gx1 = (hi_xy[0] / 4096.0).floor() as i32;
    let gy0 = (lo_xy[1] / 4096.0).floor() as i32;
    let gy1 = (hi_xy[1] / 4096.0).floor() as i32;
    let mut keys: Vec<(i32, i32)> = phys
        .cells
        .keys()
        .filter_map(|c| match *c {
            PhysCell::Exterior(x, y) if x >= gx0 && x <= gx1 && y >= gy0 && y <= gy1 => {
                Some((x, y))
            }
            _ => None,
        })
        .collect();
    keys.sort_unstable();
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for (x, y) in keys {
        h ^= (x as i64 as u64) ^ ((y as i64 as u64).rotate_left(32));
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

fn navmesh_bake_filter(exclude_refs: &[u32]) -> Filter {
    let mut exclude_layers = fnv_phys::layers::character_ignores()
        .union(fnv_phys::layers::actor_volumes());
    exclude_layers.insert(fnv_phys::layers::TRIGGER);
    Filter {
        no_actors: true,
        no_dynamic: true,
        exclude: exclude_refs.iter().copied().map(Key::Ref).collect(),
        exclude_layers,
        ..Default::default()
    }
}

/// Multi-layer downward ray peel sampling every walkable floor/roof/stair surface in a
/// column — including interior floors sitting underneath roofs/ceilings inside a single
/// Oblivion NIF MOPP `TriMesh` collider.
fn sample_column_all_layers(
    queries: &fnv_phys::Queries<'_>,
    filter: &Filter,
    fixed_bounds: Option<([f32; 3], [f32; 3])>,
    wx: f32,
    wy: f32,
    z_min: f32,
    z_max: f32,
) -> Vec<SurfaceHit> {
    if let Some((lo, hi)) = fixed_bounds {
        if wx < lo[0] - 48.0 || wx > hi[0] + 48.0 || wy < lo[1] - 48.0 || wy > hi[1] + 48.0 {
            return Vec::new();
        }
    }
    const STEP_EPS: f32 = 2.0;
    const SOLID_SKIP: f32 = 16.0;
    const MAX_LAYERS: usize = 24;

    let mut out = Vec::new();
    let mut cur_z = z_max;
    for _ in 0..MAX_LAYERS {
        let rem = cur_z - z_min;
        if rem <= 1.0 {
            break;
        }
        let Some(hit) = queries.ray([wx, wy, cur_z], [0.0, 0.0, -1.0], rem, filter) else {
            break;
        };
        if hit.distance <= 0.05 {
            cur_z -= SOLID_SKIP;
            continue;
        }
        let hit_z = hit.point[2];
        if hit.normal[2].abs() >= 0.05 {
            out.push(SurfaceHit::new(hit_z, hit.normal[2]));
        }
        let next_z = hit_z - STEP_EPS;
        cur_z = if next_z < cur_z - 0.5 {
            next_z
        } else {
            cur_z - STEP_EPS
        };
    }
    out
}

/// Sloped chest-height (and flat knee-height) clearance check between neighboring navmesh
/// spans so thin walls, iron cell bars, railings, and closed secret doors narrower than
/// `cell_size` never create pass-through edges, while stairs and sloped doorways stay clear.
fn span_edge_clear(queries: &fnv_phys::Queries<'_>, filter: &Filter, u: [f32; 3], v: [f32; 3]) -> bool {
    let dx = v[0] - u[0];
    let dy = v[1] - u[1];
    let dz = v[2] - u[2];
    let seg_len = dx.hypot(dy).hypot(dz);
    if !seg_len.is_finite() || seg_len < 1.0 {
        return true;
    }
    let dir = [dx / seg_len, dy / seg_len, dz / seg_len];
    let reach = (seg_len - 2.0).max(1.0);
    if queries
        .ray([u[0], u[1], u[2] + 52.0], dir, reach, filter)
        .is_some()
    {
        return false;
    }
    if dz.abs() <= 12.0
        && queries
            .ray([u[0], u[1], u[2] + 28.0], dir, reach, filter)
            .is_some()
    {
        return false;
    }
    true
}

/// Boundary capsule-erosion probe: verifies that a human-sized capsule (`EROSION_CAPSULE_RADIUS`)
/// fits unobstructed above `pos` (step-lifted by `stair_step_height` so stair treads do not
/// self-erode while walls, pillars, table edges, and `< 38u` furniture gaps erode cleanly shut!).
fn boundary_capsule_clear(queries: &fnv_phys::Queries<'_>, filter: &Filter, pos: [f32; 3]) -> bool {
    let (step_lift, body_height) = crate::locomotion::npc_body_envelope(EROSION_CAPSULE_RADIUS, 128.0);
    let from = [pos[0], pos[1], pos[2] + step_lift];
    let to = [pos[0], pos[1], pos[2] + step_lift + 1.0];
    queries
        .sweep_capsule(from, to, EROSION_CAPSULE_RADIUS, body_height, filter)
        .is_none()
}

/// Returns `true` when a posed local door is physically passable right now:
/// - its moving leaf bodies are non-solid (`solid == Some(false)`, e.g. mid-swing),
/// - it has not yet been posed solid and defaults open (`solid.is_none() && open`), or
/// - it is resting fully open at the end of its `"Open"` sequence (`shown == Some((true, t))`
///   with `t >= open_end`), where `pose_doors` restores `solid = Some(true)` on the
///   swung-aside leaf after `DoorMotion::swinging()` returns `false`!
///
/// Crucially, a door that is mid-swing while still solid (`t < open_end` and
/// `solid == Some(true)`), or a synthetic placeholder door lacking `"Open"`/`"Close"`
/// sequences (`timing() == None`) with `solid == Some(true)`, returns `false`.
pub fn posed_door_is_passable(door: &nvf_play::phys::PosedDoor) -> bool {
    if door.solid == Some(false) {
        return true;
    }
    if door.solid.is_none() {
        return door.shown.map_or(door.open_by_default, |(open, _)| open);
    }
    matches!(door.shown, Some((true, t)) if door.timing().is_some_and(|tm| t + 1e-3 >= tm.open_end))
}

fn door_portal_key(v: &DoorPortalVolume) -> (u32, [u32; 3], u32, u32) {
    (
        v.door_ref,
        v.pos.map(f32::to_bits),
        v.radius.to_bits(),
        v.half_height.to_bits(),
    )
}

fn door_volumes_equal(a: &[DoorPortalVolume], b: &[DoorPortalVolume]) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b.iter())
            .all(|(x, y)| door_portal_key(x) == door_portal_key(y))
}

fn posed_door_volume(door_ref: u32, posed: &nvf_play::phys::PosedDoor) -> DoorPortalVolume {
    DoorPortalVolume {
        door_ref,
        pos: posed.pose.position,
        radius: 56.0,
        half_height: 104.0,
    }
}

/// Zero-allocation fast check testing whether `phys.doors` + `custom_doors` exactly matches
/// the sorted `cached` door portal volume list.
fn doors_match_cached(
    phys: &PhysState,
    custom_doors: &[DoorPortalVolume],
    cached: &[DoorPortalVolume],
) -> bool {
    if custom_doors.is_empty() {
        return phys.doors.len() == cached.len()
            && cached.iter().all(|v| {
                phys.doors
                    .get(&v.door_ref)
                    .is_some_and(|p| door_portal_key(v) == door_portal_key(&posed_door_volume(v.door_ref, p)))
            });
    }
    let (_, current) = collect_door_portal_volumes(phys, custom_doors);
    door_volumes_equal(cached, &current)
}

/// Returns every [`DoorPortalVolume`] added, removed, or modified between two sorted slices
/// (sorted by `door_ref`).
fn diff_door_volumes(old: &[DoorPortalVolume], new: &[DoorPortalVolume]) -> Vec<DoorPortalVolume> {
    let mut changed = Vec::new();
    let (mut i, mut j) = (0usize, 0usize);
    while i < old.len() && j < new.len() {
        let a = old[i];
        let b = new[j];
        match a.door_ref.cmp(&b.door_ref) {
            std::cmp::Ordering::Less => {
                changed.push(a);
                i += 1;
            }
            std::cmp::Ordering::Greater => {
                changed.push(b);
                j += 1;
            }
            std::cmp::Ordering::Equal => {
                if door_portal_key(&a) != door_portal_key(&b) {
                    changed.push(a);
                    changed.push(b);
                }
                i += 1;
                j += 1;
            }
        }
    }
    changed.extend_from_slice(&old[i..]);
    changed.extend_from_slice(&new[j..]);
    changed
}

fn collect_door_portal_volumes(
    phys: &PhysState,
    custom_doors: &[DoorPortalVolume],
) -> (Vec<u32>, Vec<DoorPortalVolume>) {
    let mut excludes = Vec::with_capacity(phys.doors.len() + custom_doors.len());
    let mut volumes = Vec::with_capacity(phys.doors.len() + custom_doors.len());
    for (&door_ref, posed) in &phys.doors {
        excludes.push(door_ref);
        volumes.push(posed_door_volume(door_ref, posed));
    }
    for &vol in custom_doors {
        if !excludes.contains(&vol.door_ref) {
            excludes.push(vol.door_ref);
            volumes.push(vol);
        }
    }
    excludes.sort_unstable();
    volumes.sort_by_key(|v| v.door_ref);
    (excludes, volumes)
}

// A supported descent is a single downward lip, not a jump over a
// hole. Require solid support at short intervals and a full clear shaft.
fn supported_descent(
    phys: &mut PhysState,
    a: [f32; 3],
    b: [f32; 3],
    radius: f32,
    height: f32,
    subs: &[fnv_nav::pathgrid::SubSpaceVolume],
) -> bool {
    if a[2] - b[2] > 200. || a[2] - b[2] <= crate::steering::MIN_DROP_HEIGHT {
        return false;
    }
    let Some((start, end)) =
        crate::ai::verified_ledge_drop_in_subspaces(phys, a, b, radius, height, &[], subs)
    else {
        return false;
    };
    if (start[2] - a[2]).abs() > 0.1
        || (end[2] - b[2]).abs() > 0.1
        || !crate::steering::landing_clear(phys, end, radius, height, &[])
    {
        return false;
    }
    let q = phys.world.queries_no_hitvol();
    let filter = crate::locomotion::npc_movement_filter(&[]);
    // A bevel or narrow intermediate tread may interrupt the lip.
    // Support may descend in stages but must never disappear or climb
    // back up the far side of a pit.
    let mut low = start[2];
    for k in 1..=10 {
        let at = Vec3::from(a).lerp(Vec3::from(b), k as f32 / 10.);
        let Some(hit) = q.ray(
            [at.x, at.y, a[2] + 16.],
            [0., 0., -1.],
            a[2] - b[2] + 32.,
            &filter,
        ) else {
            return false;
        };
        if hit.normal[2] < 0.62 || hit.point[2] > low + 16. || hit.point[2] < end[2] - 16. {
            return false;
        }
        low = low.min(hit.point[2]);
    }
    true
}

/// Recheck a lower route target against the same body and support
/// constraints as the directed tile search, including actual door poses.
/// Never apply to an arbitrary input direction or to an airborne actor.
pub(crate) fn descent_along_route(
    phys: &mut PhysState,
    feet: [f32; 3],
    heading: f32,
    target: [f32; 3],
    subs: &[fnv_nav::pathgrid::SubSpaceVolume],
) -> bool {
    let Some(c) = phys.player.as_ref() else {
        return false;
    };
    let p = c.params;
    if !matches!(phys.space, nvf_play::phys::cells::Space::Interior(_))
        || !c.grounded
        || c.swimming
        || feet[2] - target[2] <= crate::steering::MIN_DROP_HEIGHT
        || feet[2] - target[2] > 200. + p.skin * 2.
    {
        return false;
    }
    let d = (Vec3::from(target) - Vec3::from(feet)).truncate();
    let (x, y) = heading.sin_cos();
    let dir = Vec2::new(x, y);
    if d.length() > crate::steering::MAX_DROP_HORIZ_DIST || d.normalize_or_zero().dot(dir) < 0.98 {
        return false;
    }
    // On the last supported step the rounded foot may already extend
    // past the edge. Probe within the footprint back along the approach.
    [0., 0.5, 1., 1.5].into_iter().any(|fraction| {
        let origin = Vec3::from(feet) - (dir * (p.radius * fraction)).extend(0.);
        let Some((a, b)) = crate::ai::verified_ledge_drop_in_subspaces(
            phys,
            origin.into(),
            target,
            p.radius,
            p.height,
            &[],
            subs,
        ) else {
            return false;
        };
        (a[2] - feet[2]).abs() <= p.step_height.max(p.stair_step_height)
            && supported_descent(phys, a, b, p.radius, p.height, subs)
    })
}

fn space_bake_config(space: Space) -> (BakeConfig, f32) {
    match space {
        Space::Interior(_) => (
            BakeConfig {
                cell_size: 20.0,
                max_step_up: HARD_MAX_STEP_UP,
                // Align walkable drops with `CharacterParams.stair_step_height` (34u) and
                // Pilot `constrain_intent` (34.5u) so navmesh edges never route off raised
                // platforms/daises (~55u) instead of taking adjacent stairs [design].
                max_drop_down: 34.0,
                min_headroom: 80.0,
                max_columns: 8_192,
                agent_radius: 22.0,
                ..BakeConfig::default()
            },
            INTERIOR_TILE_SIZE,
        ),
        Space::World(_) => (
            BakeConfig {
                cell_size: 32.0,
                max_step_up: HARD_MAX_STEP_UP,
                max_drop_down: 34.0,
                min_headroom: 80.0,
                max_columns: 4_096,
                agent_radius: 22.0,
                ..BakeConfig::default()
            },
            EXTERIOR_TILE_SIZE,
        ),
    }
}

/// Bake a single [`RuntimeNavMesh`] directly from live Rapier static/terrain colliders in `phys`.
pub fn bake_from_phys(
    space: Space,
    phys: &mut PhysState,
    min_bounds: [f32; 3],
    max_bounds: [f32; 3],
    config: BakeConfig,
    exclude_refs: &[u32],
) -> (RuntimeNavMesh, f32) {
    let started = Instant::now();
    let fixed = phys.world.fixed_bounds();
    let (mut all_excludes, doors) = collect_door_portal_volumes(phys, &[]);
    for &id in exclude_refs {
        if !all_excludes.contains(&id) {
            all_excludes.push(id);
        }
    }
    let filter = navmesh_bake_filter(&all_excludes);
    let queries = phys.world.queries_no_hitvol();

    let mesh = RuntimeNavMesh::bake_with_clearance_and_doors(
        space,
        min_bounds,
        max_bounds,
        config,
        |wx, wy, z_min, z_max| {
            sample_column_all_layers(&queries, &filter, fixed, wx, wy, z_min, z_max)
        },
        |u, v| span_edge_clear(&queries, &filter, u, v),
        |pos| boundary_capsule_clear(&queries, &filter, pos),
        &doors,
    );
    let elapsed_ms = started.elapsed().as_secs_f32() * 1000.0;
    (mesh, elapsed_ms)
}

fn edge_matches_blocked(
    u: [f32; 3],
    v: [f32; 3],
    blocked_edges: &[([f32; 3], [f32; 3], f32)],
) -> bool {
    if blocked_edges.is_empty() {
        return false;
    }
    const TOL_SQ: f32 = 40.0 * 40.0;
    let mid = [(u[0] + v[0]) * 0.5, (u[1] + v[1]) * 0.5, (u[2] + v[2]) * 0.5];
    let close = |p: [f32; 3], q: [f32; 3]| {
        (p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2) + (p[2] - q[2]).powi(2) <= TOL_SQ
    };
    blocked_edges.iter().any(|&(ba, bb, ttl)| {
        if ttl <= 0.0 {
            return false;
        }
        let bmid = [(ba[0] + bb[0]) * 0.5, (ba[1] + bb[1]) * 0.5, (ba[2] + bb[2]) * 0.5];
        (close(u, ba) && close(v, bb))
            || (close(u, bb) && close(v, ba))
            || close(mid, bmid)
            || close(mid, bb)
    })
}

impl OblivionRuntimeNavCache {
    /// Drop all cached spaces (e.g. on save load or world reset).
    pub fn clear(&mut self) {
        self.entries.clear();
        self.custom_space_doors.clear();
        self.frame_bake_budget = None;
        self.last_budget_frame = None;
        self.last_query_bake_deferred = false;
    }

    /// Enable an opt-in main-thread tile-bake time budget (`max_ms`) for the current live
    /// frame. Guarantees at least 1 tile bakes per frame so progress never starves while
    /// bounding multi-tile exterior bakes across consecutive frames.
    pub fn begin_frame_bake_budget(&mut self, max_ms: f32) {
        self.budget_frame_seq = self.budget_frame_seq.wrapping_add(1);
        let dur = std::time::Duration::from_secs_f32(max_ms.max(0.0) / 1000.0);
        self.frame_bake_budget = Some((Instant::now() + dur, 0));
        self.last_budget_frame = None;
        self.last_query_bake_deferred = false;
    }

    /// Enable or resume a single shared per-frame bake budget keyed by `frame_id`.
    /// Subsequent scopes in the same frame reuse the existing deadline and `baked_this_frame`
    /// counter without resetting mid-frame.
    pub fn begin_frame_bake_budget_for_frame(&mut self, frame_id: u64, max_ms: f32) {
        if let Some((prev_id, deadline, baked)) = self.last_budget_frame {
            if prev_id == frame_id {
                self.frame_bake_budget = Some((deadline, baked));
                self.last_query_bake_deferred = false;
                return;
            }
        }
        self.budget_frame_seq = self.budget_frame_seq.wrapping_add(1);
        let dur = std::time::Duration::from_secs_f32(max_ms.max(0.0) / 1000.0);
        let deadline = Instant::now() + dur;
        self.frame_bake_budget = Some((deadline, 0));
        self.last_budget_frame = Some((frame_id, deadline, 0));
        self.last_query_bake_deferred = false;
    }

    /// Clear the active per-frame bake budget (restores unlimited synchronous baking).
    pub fn end_frame_bake_budget(&mut self) {
        if let Some((deadline, baked)) = self.frame_bake_budget.take() {
            if let Some((_, d, b)) = self.last_budget_frame.as_mut() {
                *d = deadline;
                *b = baked;
            }
        }
    }

    /// Activates an opt-in per-frame bake budget guarded by [`BakeBudgetGuard`] so
    /// [`Self::end_frame_bake_budget`] is guaranteed to run even on unwind.
    pub fn scoped_frame_bake_budget(&mut self, max_ms: f32) -> BakeBudgetGuard<'_> {
        self.begin_frame_bake_budget(max_ms);
        BakeBudgetGuard { cache: self }
    }

    /// Activates or resumes a single shared per-frame bake budget for `frame_id`
    /// across multiple scopes (e.g. `gather` and `step`) in the same frame.
    pub fn scoped_frame_bake_budget_for_frame(
        &mut self,
        frame_id: u64,
        max_ms: f32,
    ) -> BakeBudgetGuard<'_> {
        self.begin_frame_bake_budget_for_frame(frame_id, max_ms);
        BakeBudgetGuard { cache: self }
    }

    /// Returns the number of tiles baked so far under the active or last frame budget.
    pub fn baked_this_frame(&self) -> usize {
        self.frame_bake_budget
            .map(|(_, b)| b)
            .or_else(|| self.last_budget_frame.map(|(_, _, b)| b))
            .unwrap_or(0)
    }

    /// Returns `true` if the most recent route query stopped early due to the opt-in
    /// per-frame bake budget (callers should retry next frame without cooldown).
    pub fn last_query_bake_deferred(&self) -> bool {
        self.last_query_bake_deferred
    }

    /// Registers caller-supplied local [`DoorPortalVolume`] descriptors for `space`
    /// (for door-neutral caching when doors are supplied outside `phys.doors`, e.g. tests).
    pub fn set_space_door_volumes(&mut self, space: Space, doors: Vec<DoorPortalVolume>) {
        self.custom_space_doors.insert(space, doors);
        self.invalidate_space(space);
    }

    /// Invalidate all cached meshes in `space` so the next navigation query re-bakes them
    /// from live collision (e.g. when a dynamic secret wall or crumble wall opens).
    pub fn invalidate_space(&mut self, space: Space) -> bool {
        let key = match space {
            Space::Interior(id) => NavCacheKey::Interior(id),
            Space::World(w) => NavCacheKey::World(w),
        };
        self.entries.remove(&key).is_some()
    }

    /// Incrementally re-bake only the tile(s) intersecting `[center - half_extent, center + half_extent]`
    /// (for example after a dynamic secret wall toggles collision). Returns the number of
    /// tile columns re-baked.
    pub fn rebake_local_box(
        &mut self,
        space: Space,
        phys: &mut PhysState,
        center: [f32; 3],
        half_extent: f32,
        exclude_refs: &[u32],
    ) -> usize {
        let key = match space {
            Space::Interior(id) => NavCacheKey::Interior(id),
            Space::World(w) => NavCacheKey::World(w),
        };
        let Some(entry) = self.entries.get_mut(&key) else {
            return 0;
        };
        let Some(fixed) = phys.world.fixed_bounds() else {
            return 0;
        };
        let (mut door_excludes, doors) = collect_door_portal_volumes(phys, &entry.custom_doors);
        for &id in exclude_refs {
            if !door_excludes.contains(&id) {
                door_excludes.push(id);
            }
        }
        let filter = navmesh_bake_filter(&door_excludes);
        let queries = phys.world.queries_no_hitvol();

        let t0 = entry.tiled.tile_coord_of([
            center[0] - half_extent,
            center[1] - half_extent,
            center[2],
        ]);
        let t1 = entry.tiled.tile_coord_of([
            center[0] + half_extent,
            center[1] + half_extent,
            center[2],
        ]);
        let z_min = fixed.0[2].min(center[2]) - 128.0;
        let z_max = fixed.1[2].max(center[2]) + 256.0;

        let mut total_cols = 0usize;
        for ty in t0.ty..=t1.ty {
            for tx in t0.tx..=t1.tx {
                let tc = TileCoord { tx, ty };
                if entry.tiled.tile(tc).is_none() {
                    continue;
                }
                entry.tiled.bake_tile(
                    tc,
                    z_min,
                    z_max,
                    &mut |wx, wy, zl, zh| {
                        sample_column_all_layers(&queries, &filter, Some(fixed), wx, wy, zl, zh)
                    },
                    &mut |u, v| span_edge_clear(&queries, &filter, u, v),
                    &mut |pos| boundary_capsule_clear(&queries, &filter, pos),
                    &doors,
                );
                if let Some(t) = entry.tiled.tile(tc) {
                    total_cols += t.column_count();
                }
            }
        }
        if total_cols > 0 {
            entry.doors = doors;
            entry.refs_built = phys.refs_built;
            entry.travel_serial = phys.travel_serial;
            self.total_rebakes = self.total_rebakes.saturating_add(1);
            info!(
                "navmesh: rebaked {total_cols} tiled cols around ({:.0}, {:.0}, {:.0}) in {space:?}",
                center[0], center[1], center[2],
            );
        }
        total_cols
    }

    /// Inspect a cached tiled mesh for `space` if present.
    pub fn get_tiled(&self, space: Space) -> Option<&TiledRuntimeNavMesh> {
        let key = match space {
            Space::Interior(id) => NavCacheKey::Interior(id),
            Space::World(w) => NavCacheKey::World(w),
        };
        self.entries.get(&key).map(|c| &c.tiled)
    }

    /// Backwards-compatible accessor returning a cached tile mesh for `space` if present.
    pub fn get(&self, space: Space) -> Option<&RuntimeNavMesh> {
        let key = match space {
            Space::Interior(id) => NavCacheKey::Interior(id),
            Space::World(w) => NavCacheKey::World(w),
        };
        let entry = self.entries.get(&key)?;
        entry
            .tile_last_used
            .iter()
            .max_by_key(|(_, used)| **used)
            .and_then(|(&tc, _)| entry.tiled.tile(tc))
    }

    /// Backwards-compatible helper ensuring tiled meshes covering `(from, to)` are baked
    /// and returning the active tile covering `from` (or most recently used tile in `space`).
    pub fn ensure_baked(
        &mut self,
        space: Space,
        from: [f32; 3],
        to: [f32; 3],
        phys: &mut PhysState,
        _exclude_refs: &[u32],
    ) -> Option<&RuntimeNavMesh> {
        let tc = match self.ensure_tiled_baked(space, from, to, phys) {
            EnsureTiles::Ready(tiled) => tiled.tile_coord_of(from),
            EnsureTiles::Deferred | EnsureTiles::Unavailable => return None,
        };
        self.get_tiled(space)
            .and_then(|t| t.tile(tc))
            .or_else(|| self.get(space))
    }

    /// Ensures the door-neutral fixed-resolution tiled NavMesh for `space` has fresh
    /// stitched tiles covering `(from, to)`.
    ///
    /// **Zero `exclude_refs` cache poisoning:** every movable local door in `phys.doors`
    /// (plus any custom `DoorPortalVolume`s) is baked door-neutral and dynamically gated
    /// per caller at query time!
    fn ensure_tiled_baked(
        &mut self,
        space: Space,
        from: [f32; 3],
        to: [f32; 3],
        phys: &mut PhysState,
    ) -> EnsureTiles<'_> {
        self.last_query_bake_deferred = false;
        if self.last_travel_serial != phys.travel_serial {
            self.entries.clear();
            self.last_travel_serial = phys.travel_serial;
        }
        let Some(fixed) = phys.world.fixed_bounds() else {
            return EnsureTiles::Unavailable;
        };
        let margin = match space {
            Space::Interior(_) => 512.0,
            Space::World(_) => 256.0,
        };
        if from[0] < fixed.0[0] - margin
            || from[0] > fixed.1[0] + margin
            || from[1] < fixed.0[1] - margin
            || from[1] > fixed.1[1] + margin
        {
            return EnsureTiles::Unavailable;
        }

        self.access_clock = self.access_clock.wrapping_add(1);
        let now_tick = self.access_clock;

        let key = match space {
            Space::Interior(id) => NavCacheKey::Interior(id),
            Space::World(w) => NavCacheKey::World(w),
        };
        let (cfg, tile_size) = space_bake_config(space);
        let custom_doors = self
            .custom_space_doors
            .get(&space)
            .cloned()
            .unwrap_or_default();

        let entry = self.entries.entry(key).or_insert_with(|| CachedTiledSpace {
            tiled: TiledRuntimeNavMesh::new(space, tile_size, cfg),
            doors: Vec::new(),
            custom_doors: custom_doors.clone(),
            refs_built: 0,
            travel_serial: phys.travel_serial,
            tile_cells_sig: HashMap::new(),
            tile_last_used: HashMap::new(),
            pending_bakes: std::collections::VecDeque::new(),
            baked_ms: 0.0,
        });
        let mut collected_doors: Option<(Vec<u32>, Vec<DoorPortalVolume>)> = None;
        if entry.travel_serial != phys.travel_serial {
            entry.tiled = TiledRuntimeNavMesh::new(space, tile_size, cfg);
            entry.tile_cells_sig.clear();
            entry.tile_last_used.clear();
            entry.pending_bakes.clear();
            entry.doors.clear();
            entry.travel_serial = phys.travel_serial;
        } else if !entry.tile_cells_sig.is_empty()
            && !doors_match_cached(phys, &entry.custom_doors, &entry.doors)
        {
            // Surgical dirty-door tile invalidation: only remove tiles whose expanded XY
            // footprint overlaps an added, removed, or moved/resized door volume instead
            // of wiping the entire worldspace whenever a distant cell streams a door!
            let (excludes, current_doors) = collect_door_portal_volumes(phys, &entry.custom_doors);
            let changed = diff_door_volumes(&entry.doors, &current_doors);
            let pad = entry.tiled.config().cell_size * 2.0 + 32.0;
            for vol in changed {
                let reach = vol.radius + pad;
                let dt0 = entry.tiled.tile_coord_of([vol.pos[0] - reach, vol.pos[1] - reach, vol.pos[2]]);
                let dt1 = entry.tiled.tile_coord_of([vol.pos[0] + reach, vol.pos[1] + reach, vol.pos[2]]);
                for dty in dt0.ty..=dt1.ty {
                    for dtx in dt0.tx..=dt1.tx {
                        let tc = TileCoord { tx: dtx, ty: dty };
                        entry.tiled.remove_tile(tc);
                        entry.tile_cells_sig.remove(&tc);
                        entry.tile_last_used.remove(&tc);
                    }
                }
            }
            entry.doors = current_doors.clone();
            entry.tiled.set_door_volumes(&entry.doors);
            collected_doors = Some((excludes, current_doors));
        }

        // Compute the set of tiles required for this query.
        let (req_lo, req_hi) = match space {
            Space::Interior(_) => (
                [fixed.0[0] - 48.0, fixed.0[1] - 48.0],
                [fixed.1[0] + 48.0, fixed.1[1] + 48.0],
            ),
            Space::World(_) => {
                let pad = 256.0;
                (
                    [
                        from[0].min(to[0]).max(fixed.0[0] - 48.0) - pad,
                        from[1].min(to[1]).max(fixed.0[1] - 48.0) - pad,
                    ],
                    [
                        from[0].max(to[0]).min(fixed.1[0] + 48.0) + pad,
                        from[1].max(to[1]).min(fixed.1[1] + 48.0) + pad,
                    ],
                )
            }
        };
        let t0 = entry.tiled.tile_coord_of([req_lo[0], req_lo[1], from[2]]);
        let t1 = entry.tiled.tile_coord_of([req_hi[0], req_hi[1], to[2]]);
        let footprint = (t0.tx, t0.ty, t1.tx, t1.ty);

        let mut tiles_to_bake = Vec::new();
        let mut warm_tiles = Vec::new();
        for ty in t0.ty..=t1.ty {
            for tx in t0.tx..=t1.tx {
                let tc = TileCoord { tx, ty };
                let (b_lo, b_hi) = entry.tiled.tile_bounds_xy(tc);
                // Skip empty tiles completely outside loaded fixed collision bounds.
                if b_hi[0] < fixed.0[0] - 48.0
                    || b_lo[0] > fixed.1[0] + 48.0
                    || b_hi[1] < fixed.0[1] - 48.0
                    || b_lo[1] > fixed.1[1] + 48.0
                {
                    continue;
                }
                let sig = match space {
                    Space::Interior(_) => phys.cells.len() as u64,
                    Space::World(_) => hash_loaded_cells_in_rect(phys, b_lo, b_hi),
                };
                let stale = entry.tiled.tile(tc).is_none()
                    || entry.tile_cells_sig.get(&tc).copied() != Some(sig);
                if stale {
                    tiles_to_bake.push((tc, sig));
                } else {
                    warm_tiles.push(tc);
                }
            }
        }

        if tiles_to_bake.is_empty() {
            for tc in warm_tiles {
                entry.tile_last_used.insert(tc, now_tick);
            }
            entry.pending_bakes.retain(|r| r.footprint != footprint);
        } else {
            // Fair FIFO working-set reservation under a per-frame bake budget (`M2`):
            // only the front pending request consumes bake budget and pins its tile
            // footprint against LRU eviction until all of its tiles are baked, preventing
            // >25-tile multi-request thrash while dropping abandoned requests after 1 idle frame.
            if self.frame_bake_budget.is_some() {
                while let Some(front) = entry.pending_bakes.front() {
                    if front.footprint != footprint
                        && self.budget_frame_seq.saturating_sub(front.last_seen_frame) > 1
                    {
                        entry.pending_bakes.pop_front();
                    } else {
                        break;
                    }
                }
                if let Some(existing) = entry
                    .pending_bakes
                    .iter_mut()
                    .find(|r| r.footprint == footprint)
                {
                    existing.last_seen_frame = self.budget_frame_seq;
                } else {
                    entry.pending_bakes.push_back(PendingBakeRequest {
                        footprint,
                        last_seen_frame: self.budget_frame_seq,
                    });
                }
                let is_front = entry
                    .pending_bakes
                    .front()
                    .is_some_and(|r| r.footprint == footprint);
                if !is_front {
                    self.last_query_bake_deferred = true;
                    self.total_budget_deferrals = self.total_budget_deferrals.saturating_add(1);
                    return EnsureTiles::Deferred;
                }
                if let Some((deadline, baked_this_frame)) = self.frame_bake_budget {
                    if baked_this_frame > 0
                        && (Instant::now() >= deadline || matches!(space, Space::World(_)))
                    {
                        self.last_query_bake_deferred = true;
                        self.total_budget_deferrals = self.total_budget_deferrals.saturating_add(1);
                        return EnsureTiles::Deferred;
                    }
                }
            }

            if self.frame_bake_budget.is_some() && tiles_to_bake.len() > 1 {
                let ts = entry.tiled.tile_size();
                tiles_to_bake.sort_by(|(a, _), (b, _)| {
                    let da = ((a.tx as f32 + 0.5) * ts - from[0])
                        .hypot((a.ty as f32 + 0.5) * ts - from[1]);
                    let db = ((b.tx as f32 + 0.5) * ts - from[0])
                        .hypot((b.ty as f32 + 0.5) * ts - from[1]);
                    da.total_cmp(&db)
                });
            }
            let started = Instant::now();
            let (door_excludes, doors) = collected_doors
                .unwrap_or_else(|| collect_door_portal_volumes(phys, &entry.custom_doors));
            let filter = navmesh_bake_filter(&door_excludes);
            let queries = phys.world.queries_no_hitvol();
            let z_min = fixed.0[2].min(from[2]).min(to[2]) - 128.0;
            let z_max = fixed.1[2].max(from[2]).max(to[2]) + 256.0;

            let total_needed = tiles_to_bake.len();
            let mut baked_now = 0usize;
            for (tc, sig) in tiles_to_bake {
                if let Some((deadline, baked_this_frame)) = self.frame_bake_budget {
                    if baked_this_frame > 0
                        && (Instant::now() >= deadline || matches!(space, Space::World(_)))
                    {
                        break;
                    }
                }
                if !door_credit(|w| &mut w.tiles, 1, 1) { break; }
                entry.tiled.bake_tile_parallel(
                    tc,
                    z_min,
                    z_max,
                    |wx, wy, zl, zh| {
                        sample_column_all_layers(&queries, &filter, Some(fixed), wx, wy, zl, zh)
                    },
                    |u, v| span_edge_clear(&queries, &filter, u, v),
                    |pos| boundary_capsule_clear(&queries, &filter, pos),
                    &doors,
                );
                entry.tile_cells_sig.insert(tc, sig);
                entry.tile_last_used.insert(tc, now_tick);
                baked_now += 1;
                if let Some((_, ref mut baked_this_frame)) = self.frame_bake_budget {
                    *baked_this_frame += 1;
                }
            }
            if baked_now > 0 {
                let elapsed_ms = started.elapsed().as_secs_f32() * 1000.0;
                entry.doors = doors;
                entry.tiled.set_door_volumes(&entry.doors);
                entry.refs_built = phys.refs_built;
                entry.baked_ms = elapsed_ms;
                self.total_bakes = self.total_bakes.saturating_add(1);

                // LRU-evict distant unpinned exterior tiles when exceeding `MAX_EXTERIOR_TILES`,
                // strictly preserving every tile inside the active pinned working set (`footprint`).
                if matches!(space, Space::World(_)) {
                    while entry.tiled.tile_count() > MAX_EXTERIOR_TILES {
                        let Some((&oldest, _)) = entry
                            .tile_last_used
                            .iter()
                            .filter(|(&tc, _)| !footprint_contains(footprint, tc))
                            .min_by_key(|(_, t)| **t)
                        else {
                            break;
                        };
                        entry.tiled.remove_tile(oldest);
                        entry.tile_last_used.remove(&oldest);
                        entry.tile_cells_sig.remove(&oldest);
                    }
                }

                debug!(
                    "navmesh: baked {:?} (+{baked_now}/{total_needed} tiles, {} total, {} spans, {} seams, cs={:.0}, {:.1} ms)",
                    key,
                    entry.tiled.tile_count(),
                    entry.tiled.span_count(),
                    entry.tiled.seam_edge_count(),
                    entry.tiled.config().cell_size,
                    elapsed_ms,
                );
            }
            if baked_now < total_needed {
                self.last_query_bake_deferred = true;
                self.total_budget_deferrals = self.total_budget_deferrals.saturating_add(1);
                return EnsureTiles::Deferred;
            }
            // All required tiles for this request are ready: touch warm tiles and release
            // the front reservation so the next pending request advances fairly.
            for tc in warm_tiles {
                entry.tile_last_used.insert(tc, now_tick);
            }
            entry.pending_bakes.retain(|r| r.footprint != footprint);
        }

        match self.entries.get(&key).filter(|e| e.tiled.span_count() > 0) {
            Some(e) => EnsureTiles::Ready(&e.tiled),
            None => EnsureTiles::Unavailable,
        }
    }

    /// Plan a single-space path over the door-neutral tiled Runtime NavMesh with per-caller
    /// door-portal filtering, `blocked_edges` avoidance, and capsule-swept string-pulling!
    #[allow(clippy::too_many_arguments)]
    pub fn route_in_space_with_policy(
        &mut self,
        space: Space,
        from: [f32; 3],
        to: [f32; 3],
        phys: &mut PhysState,
        exclude_refs: &[u32],
        blocked_edges: &[([f32; 3], [f32; 3], f32)],
        max_expanded: usize,
    ) -> Result<RuntimeNavPath, PathError> {
        self.route_in_space_with_policy_in_subspaces(
            space,
            from,
            to,
            phys,
            exclude_refs,
            blocked_edges,
            max_expanded,
            &[],
        )
    }

    /// Like [`Self::route_in_space_with_policy`], also strictly enforcing TES4 `SBSP`
    /// SubSpace isolation on endpoints, mesh edges, tile seams, endpoint connectors,
    /// same-span chords, and smoothed chords (an `SBSP` is a navigation constraint even
    /// over an open physics floor!).
    #[allow(clippy::too_many_arguments)]
    pub fn route_in_space_with_policy_in_subspaces(
        &mut self,
        space: Space,
        from: [f32; 3],
        to: [f32; 3],
        phys: &mut PhysState,
        exclude_refs: &[u32],
        blocked_edges: &[([f32; 3], [f32; 3], f32)],
        max_expanded: usize,
        subspaces: &[fnv_nav::pathgrid::SubSpaceVolume],
    ) -> Result<RuntimeNavPath, PathError> {
        self.route_for_body(
            space,
            from,
            to,
            phys,
            exclude_refs,
            blocked_edges,
            max_expanded,
            subspaces,
            None,
        )
    }

    /// Like [`Self::route_in_space_with_policy_in_subspaces`], returning a typed
    /// [`NavRouteOutcome`] that separates per-query bake-budget deferrals from genuine
    /// `PathError` failures (`M1`).
    #[allow(clippy::too_many_arguments)]
    pub fn route_in_space_outcome(
        &mut self,
        space: Space,
        from: [f32; 3],
        to: [f32; 3],
        phys: &mut PhysState,
        exclude_refs: &[u32],
        blocked_edges: &[([f32; 3], [f32; 3], f32)],
        max_expanded: usize,
        subspaces: &[fnv_nav::pathgrid::SubSpaceVolume],
    ) -> NavRouteOutcome {
        self.route_for_body_checked(
            space,
            from,
            to,
            phys,
            exclude_refs,
            blocked_edges,
            max_expanded,
            subspaces,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn route_for_body(
        &mut self,
        space: Space,
        from: [f32; 3],
        to: [f32; 3],
        phys: &mut PhysState,
        exclude_refs: &[u32],
        blocked_edges: &[([f32; 3], [f32; 3], f32)],
        max_expanded: usize,
        subspaces: &[fnv_nav::pathgrid::SubSpaceVolume],
        descent_body: Option<(f32, f32)>,
    ) -> Result<RuntimeNavPath, PathError> {
        match self.route_for_body_checked(
            space,
            from,
            to,
            phys,
            exclude_refs,
            blocked_edges,
            max_expanded,
            subspaces,
            descent_body,
        ) {
            NavRouteOutcome::Found(path) => Ok(path),
            NavRouteOutcome::BakeDeferred => Err(PathError::NoTriangle {
                which: "start",
                at: from,
            }),
            NavRouteOutcome::Failed(err) => Err(err),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn route_for_body_checked(
        &mut self,
        space: Space,
        from: [f32; 3],
        to: [f32; 3],
        phys: &mut PhysState,
        exclude_refs: &[u32],
        blocked_edges: &[([f32; 3], [f32; 3], f32)],
        max_expanded: usize,
        subspaces: &[fnv_nav::pathgrid::SubSpaceVolume],
        descent_body: Option<(f32, f32)>,
    ) -> NavRouteOutcome {
        if !fnv_nav::pathgrid::PathGrids::same_subspace(subspaces, from, to) {
            self.last_query_bake_deferred = false;
            return NavRouteOutcome::Failed(PathError::Unreachable { expanded: 0 });
        }
        self.total_queries = self.total_queries.saturating_add(1);
        let tiled = match self.ensure_tiled_baked(space, from, to, phys) {
            EnsureTiles::Ready(t) => t,
            EnsureTiles::Deferred => return NavRouteOutcome::BakeDeferred,
            EnsureTiles::Unavailable => {
                return NavRouteOutcome::Failed(PathError::NoTriangle {
                    which: "start",
                    at: from,
                });
            }
        };

        // Snapshot which local `phys.doors` are physically passable (swinging non-solid OR
        // resting fully open at `open_end`) so query filtering is completely per-caller
        // (authorized doors + passable doors pass; closed OR mid-swing still-solid
        // unauthorized doors block!).
        let open_doors: Vec<u32> = phys
            .doors
            .iter()
            .filter(|(_, d)| posed_door_is_passable(d))
            .map(|(&id, _)| id)
            .collect();

        let mut smooth_excludes = exclude_refs.to_vec();
        for &d in &open_doors {
            if !smooth_excludes.contains(&d) {
                smooth_excludes.push(d);
            }
        }
        let body = descent_body.filter(|_| matches!(space, Space::Interior(_)));
        let phys_cell = std::cell::RefCell::new(phys);
        let allowed = |id| smooth_excludes.contains(&id);
        let blocked = |u, v| {
            edge_matches_blocked(u, v, blocked_edges)
                || !PathGrids::segment_respects_subspaces(subspaces, u, v)
        };
        let clear = |a, b| {
            PathGrids::segment_respects_subspaces(subspaces, a, b)
                && crate::steering::capsule_corridor_clear(
                    &mut phys_cell.borrow_mut(),
                    a,
                    b,
                    21.,
                    128.,
                    &smooth_excludes,
                )
        };
        let from_res = |r: Result<RuntimeNavPath, PathError>| match r {
            Ok(path) => NavRouteOutcome::Found(path),
            Err(err) => NavRouteOutcome::Failed(err),
        };
        let ordinary = tiled.find_path_with_policy(from, to, max_expanded, allowed, blocked, clear);
        let (Some((radius, height)), Err(PathError::Unreachable { expanded })) = (body, &ordinary)
        else {
            return from_res(ordinary);
        };
        let remaining = max_expanded.saturating_sub(*expanded);
        let descend =
            |a, b| supported_descent(&mut phys_cell.borrow_mut(), a, b, radius, height, subspaces);
        let search = |goal| {
            tiled.find_path_with_descents(
                from,
                goal,
                remaining,
                allowed,
                blocked,
                clear,
                Some(&descend),
            )
        };
        if *expanded > 0 {
            return from_res(search(to));
        }
        // A local door can have a raised hinge embedded in the jamb. Only
        // an authorized door target can use a visible floor-side approach.
        let door = phys_cell
            .borrow()
            .doors
            .iter()
            .find_map(|(&id, d)| (allowed(id) && d.pose.position == to).then_some(id));
        if let Some(door) = door {
            let toward = (Vec3::from(from) - Vec3::from(to))
                .truncate()
                .normalize_or(Vec2::Y);
            for dir in [toward, Vec2::X, Vec2::NEG_X, Vec2::Y, Vec2::NEG_Y] {
                let probe = Vec3::from(to) + (dir * (radius + 12.)).extend(0.);
                let mut phys = phys_cell.borrow_mut();
                let Some(floor) = crate::locomotion::ground_feet(
                    &mut phys,
                    probe.into(),
                    32.,
                    height,
                    dir.into(),
                    &smooth_excludes,
                ) else {
                    continue;
                };
                if !crate::steering::interaction_clear(
                    &mut phys,
                    floor.point,
                    to,
                    Some(fnv_sim::FormId(door)),
                ) {
                    continue;
                }
                drop(phys);
                if let Ok(path) = search(floor.point) {
                    return NavRouteOutcome::Found(path);
                }
            }
        }
        from_res(ordinary)
    }

    /// Plan a single-space path over the cached tiled Runtime NavMesh with capsule-swept
    /// live physics string-pulling (never 0-radius corner grazing!).
    pub fn route_in_space(
        &mut self,
        space: Space,
        from: [f32; 3],
        to: [f32; 3],
        phys: &mut PhysState,
        exclude_refs: &[u32],
        max_expanded: usize,
    ) -> Result<RuntimeNavPath, PathError> {
        self.route_in_space_with_policy_in_subspaces(
            space,
            from,
            to,
            phys,
            exclude_refs,
            &[],
            max_expanded,
            &[],
        )
    }

    /// Like [`Self::route_in_space`], strictly enforcing `SBSP` SubSpace isolation.
    #[allow(clippy::too_many_arguments)]
    pub fn route_in_space_in_subspaces(
        &mut self,
        space: Space,
        from: [f32; 3],
        to: [f32; 3],
        phys: &mut PhysState,
        exclude_refs: &[u32],
        max_expanded: usize,
        subspaces: &[fnv_nav::pathgrid::SubSpaceVolume],
    ) -> Result<RuntimeNavPath, PathError> {
        let player = phys.player.as_ref().map(|p| (p.params.radius, p.params.height));
        let result = self.route_for_body(
            space,
            from,
            to,
            phys,
            exclude_refs,
            &[],
            max_expanded,
            subspaces,
            player,
        );
        // Off-grid exterior ramps under a roof can lack either baked
        // endpoint. Never extrapolate a chord to a different storey.
        if let (Space::World(_), Some(body), Err(err)) = (space, player, &result) {
            let used = match err {
                PathError::Unreachable { expanded } => *expanded,
                PathError::NoTriangle { .. } => 0,
                _ => return result,
            };
            if PathGrids::same_subspace(subspaces, from, to) {
                if let Some(mut profile) = ramp_profile(
                    phys, from, to, body, exclude_refs, subspaces, max_expanded.saturating_sub(used),
                ) {
                    profile.expanded += used;
                    return Ok(profile);
                }
            }
        }
        result
    }

    /// Plan a single-space path over the cached Runtime NavMesh, smoothing segments only
    /// when `segment_clear` approves the full shortcut against live physics.
    #[allow(clippy::too_many_arguments)]
    pub fn route_in_space_checked(
        &mut self,
        space: Space,
        from: [f32; 3],
        to: [f32; 3],
        phys: &mut PhysState,
        exclude_refs: &[u32],
        max_expanded: usize,
        segment_clear: impl Fn(&mut PhysState, [f32; 3], [f32; 3]) -> bool,
    ) -> Result<RuntimeNavPath, PathError> {
        self.total_queries = self.total_queries.saturating_add(1);
        let tiled = match self.ensure_tiled_baked(space, from, to, phys) {
            EnsureTiles::Ready(t) => t,
            EnsureTiles::Deferred | EnsureTiles::Unavailable => {
                return Err(PathError::NoTriangle {
                    which: "start",
                    at: from,
                });
            }
        };

        let open_doors: Vec<u32> = phys
            .doors
            .iter()
            .filter(|(_, d)| posed_door_is_passable(d))
            .map(|(&id, _)| id)
            .collect();
        let phys_cell = std::cell::RefCell::new(phys);
        tiled.find_path_with_policy(
            from,
            to,
            max_expanded,
            |door_ref| exclude_refs.contains(&door_ref) || open_doors.contains(&door_ref),
            |_, _| false,
            |a, b| {
                let mut p = phys_cell.borrow_mut();
                segment_clear(&mut p, a, b)
            },
        )
    }

    /// Plan an end-to-end single- or multi-space route in `RuntimeNavMesh` mode, bridging
    /// across Oblivion load doors (`XTEL` portals) via `PathGrids` / `NavGraph` connectivity.
    #[allow(clippy::too_many_arguments)]
    pub fn route_multi_space(
        &mut self,
        grid: &PathGrids,
        nav: &NavGraph,
        from: Place,
        goal: Place,
        params: &PathParams,
        phys: &mut PhysState,
        exclude_refs: &[u32],
    ) -> Result<(Path, &'static str), PathError> {
        let from_subs = grid.subspaces_in(from.space);
        let horiz = (goal.pos[0] - from.pos[0]).hypot(goal.pos[1] - from.pos[1]);
        if from.space == goal.space
            && PathGrids::same_subspace(from_subs, from.pos, goal.pos)
            && (matches!(from.space, Space::Interior(_)) || horiz <= MAX_RUNTIME_EXTERIOR_RANGE)
        {
            if let Ok(res) = self.route_in_space_in_subspaces(
                from.space,
                from.pos,
                goal.pos,
                phys,
                exclude_refs,
                params.max_expanded.min(60_000),
                from_subs,
            ) {
                let mesh_space = from.space;
                let path = Path {
                    legs: vec![Leg {
                        space: mesh_space,
                        points: res.points,
                        corridor: Vec::new(),
                        door: None,
                        door_stops: Vec::new(),
                        hops: Vec::new(),
                    }],
                    length: res.length,
                    expanded: res.expanded,
                    start_snap: res.start_snap,
                    goal_snap: res.goal_snap,
                };
                return Ok((path, "runtime_navmesh"));
            }
        }

        if from.space == goal.space {
            let mut macro_path = crate::pilot::route(grid, from, goal, params, nav)?;
            if let Some(leg0) = macro_path.legs.first_mut() {
                if let Some((idx, local_target)) = leg0
                    .points
                    .iter()
                    .enumerate()
                    .skip(1)
                    .take_while(|(_, p)| {
                        (p[0] - from.pos[0]).hypot(p[1] - from.pos[1]) <= 1_200.0
                            && PathGrids::same_subspace(from_subs, from.pos, **p)
                    })
                    .last()
                {
                    if let Ok(local) = self.route_in_space_in_subspaces(
                        from.space,
                        from.pos,
                        *local_target,
                        phys,
                        exclude_refs,
                        20_000,
                        from_subs,
                    ) {
                        let mut combined = local.points;
                        combined.extend_from_slice(&leg0.points[idx + 1..]);
                        leg0.points = combined;
                        macro_path.length = path_length(&macro_path.legs);
                        return Ok((macro_path, "runtime_navmesh"));
                    }
                }
            }
            return Ok((macro_path, "classic_pgrd"));
        }

        if let Ok(mut macro_path) = crate::pilot::route(grid, from, goal, params, nav) {
            if let Some(leg0) = macro_path.legs.first_mut() {
                if let Some(door_edge) = leg0.door {
                    if let Some(door_pos) = door_edge.door_at {
                        let door_hd = (door_pos[0] - from.pos[0]).hypot(door_pos[1] - from.pos[1]);
                        if matches!(from.space, Space::Interior(_))
                            || door_hd <= MAX_RUNTIME_EXTERIOR_RANGE
                        {
                            // Include the target load door's own collider in approach excludes
                            // (unless refused) so the final goal connector into the door threshold
                            // isn't rejected by the destination load door's own static leaf.
                            let mut leg_excludes = exclude_refs.to_vec();
                            if door_edge.door != 0
                                && !params.refused_doors.contains(&door_edge.door)
                                && !leg_excludes.contains(&door_edge.door)
                            {
                                leg_excludes.push(door_edge.door);
                            }
                            let door_floor = crate::steering::resolve_walkable_target_pos(
                                phys,
                                from.pos,
                                door_pos,
                                &leg_excludes,
                            );
                            if PathGrids::same_subspace(from_subs, from.pos, door_floor) {
                                if let Ok(res) = self.route_in_space_in_subspaces(
                                    from.space,
                                    from.pos,
                                    door_floor,
                                    phys,
                                    &leg_excludes,
                                    30_000,
                                    from_subs,
                                ) {
                                    leg0.points = res.points;
                                    macro_path.length = path_length(&macro_path.legs);
                                    return Ok((macro_path, "runtime_navmesh"));
                                }
                            }
                        }
                    }
                }
            }
            return Ok((macro_path, "classic_pgrd"));
        }

        let (chain, expanded) = find_portal_chain_with_stats(grid, nav, from, goal, params);
        let door_chain = chain.ok_or(PathError::Unreachable { expanded })?;
        let first_door = door_chain[0].1;
        let first_door_pos = first_door.door_at.ok_or(PathError::Unreachable { expanded: 0 })?;
        let leg0_hd = (first_door_pos[0] - from.pos[0]).hypot(first_door_pos[1] - from.pos[1]);
        let leg0_points = if matches!(from.space, Space::World(_))
            && leg0_hd > MAX_RUNTIME_EXTERIOR_RANGE
        {
            let pgrd_leg = crate::pilot::route(
                grid,
                from,
                Place { space: from.space, pos: first_door_pos },
                params,
                nav,
            )?;
            pgrd_leg
                .legs
                .into_iter()
                .next()
                .map(|l| l.points)
                .ok_or(PathError::Unreachable { expanded: 0 })?
        } else {
            let mut leg_excludes = exclude_refs.to_vec();
            if first_door.door != 0
                && !params.refused_doors.contains(&first_door.door)
                && !leg_excludes.contains(&first_door.door)
            {
                leg_excludes.push(first_door.door);
            }
            let door_floor = crate::steering::resolve_walkable_target_pos(
                phys,
                from.pos,
                first_door_pos,
                &leg_excludes,
            );
            match self.route_in_space_in_subspaces(
                from.space,
                from.pos,
                door_floor,
                phys,
                &leg_excludes,
                30_000,
                from_subs,
            ) {
                Ok(res) => res.points,
                Err(_) => {
                    if let Ok(pgrd_leg) = crate::pilot::route(
                        grid,
                        from,
                        Place { space: from.space, pos: first_door_pos },
                        params,
                        nav,
                    ) {
                        pgrd_leg
                            .legs
                            .into_iter()
                            .next()
                            .map(|l| l.points)
                            .unwrap_or_else(|| vec![from.pos, first_door_pos])
                    } else if leg0_hd <= 128.0 {
                        vec![from.pos, first_door_pos]
                    } else {
                        return Err(PathError::Unreachable { expanded: 0 });
                    }
                }
            }
        };

        let mut legs = Vec::with_capacity(door_chain.len() + 1);
        legs.push(Leg {
            space: from.space,
            points: leg0_points,
            corridor: Vec::new(),
            door: Some(first_door),
            door_stops: Vec::new(),
            hops: Vec::new(),
        });
        for i in 0..door_chain.len() {
            let (next_space, prev_door) = door_chain[i];
            let (leg_end, next_door_opt) = if i + 1 < door_chain.len() {
                let next_door = door_chain[i + 1].1;
                let end_pos = next_door.door_at.unwrap_or(prev_door.arrival);
                (end_pos, Some(next_door))
            } else {
                (goal.pos, None)
            };
            let seg_hd = (leg_end[0] - prev_door.arrival[0]).hypot(leg_end[1] - prev_door.arrival[1]);
            let pts = match crate::pilot::route(
                grid,
                Place { space: next_space, pos: prev_door.arrival },
                Place { space: next_space, pos: leg_end },
                params,
                nav,
            ) {
                Ok(p) if p.legs.len() == 1 => p.legs.into_iter().next().unwrap().points,
                _ if matches!(next_space, Space::World(_)) && seg_hd > MAX_RUNTIME_EXTERIOR_RANGE => {
                    return Err(PathError::Unreachable { expanded: 0 });
                }
                _ => {
                    if seg_hd > 1.0 {
                        vec![prev_door.arrival, leg_end]
                    } else {
                        vec![prev_door.arrival]
                    }
                }
            };
            legs.push(Leg {
                space: next_space,
                points: pts,
                corridor: Vec::new(),
                door: next_door_opt,
                door_stops: Vec::new(),
                hops: Vec::new(),
            });
        }
        let length = path_length(&legs);
        Ok((
            Path {
                legs,
                length,
                expanded: 0,
                start_snap: 0.0,
                goal_snap: 0.0,
            },
            "runtime_navmesh",
        ))
    }

    pub fn last_bake_ms(&self, space: Space) -> Option<f32> {
        let key = match space {
            Space::Interior(id) => NavCacheKey::Interior(id),
            Space::World(w) => NavCacheKey::World(w),
        };
        self.entries.get(&key).map(|c| c.baked_ms)
    }
}

fn path_length(legs: &[Leg]) -> f32 {
    legs.iter()
        .flat_map(|l| l.points.windows(2))
        .map(|w| (w[0][0] - w[1][0]).hypot(w[0][1] - w[1][1]).hypot(w[0][2] - w[1][2]))
        .sum()
}

/// XTEL inherits the far leaf's lock only when the departure has none.
/// Live authorization is always attached to the direction being traversed.
pub(crate) fn portal_locked(nav: &NavGraph, params: &PathParams, d: DoorEdge) -> bool {
    !params.owned_doors.contains(&d.door)
        && nav.door_locks.get(&d.door)
            .or_else(|| nav.door_locks.get(&d.to_door))
            .is_some_and(|lock| !lock.key.is_some_and(|key| params.keys.contains(&key)))
}

/// Reverse 0-1 BFS over directed usable `Space -> Space` portal edges returning, for every
/// space that can reach `goal`, the exact minimum number of locked doors required (ignoring
/// `blocked` pairs and intra-space geometry, so it is a 100% sound lower bound for pruning).
fn min_locks_to_goal(
    grid: &PathGrids,
    nav: &NavGraph,
    params: &PathParams,
    goal: Space,
) -> HashMap<Space, u8> {
    use std::collections::VecDeque;
    let mut rev: HashMap<Space, Vec<(Space, u8)>> = HashMap::new();
    for (src, dst, d) in grid.portal_edges(params, nav) {
        if d.door_at.is_none() {
            continue;
        }
        let locked = portal_locked(nav, params, d);
        if locked && !params.open_locked {
            continue;
        }
        rev.entry(dst).or_default().push((src, u8::from(locked)));
    }
    let mut dist: HashMap<Space, u8> = HashMap::from([(goal, 0)]);
    let mut deque = VecDeque::from([goal]);
    while let Some(u) = deque.pop_front() {
        let du = dist[&u];
        if let Some(preds) = rev.get(&u) {
            for &(v, w) in preds {
                let cand = du.saturating_add(w);
                if dist.get(&v).is_none_or(|&prev| cand < prev) {
                    dist.insert(v, cand);
                    if w == 0 {
                        deque.push_front(v);
                    } else {
                        deque.push_back(v);
                    }
                }
            }
        }
    }
    dist
}

/// Minimum cumulative-cost portal search (Dijkstra) over usable load door portals
/// (`Space -> Space`). Uses `(locked_count, cumulative_distance)` so intermediate-space
/// arrival-to-next-exit distance is always included and a distant teleport shortcut can
/// never beat a closer local exit regardless of record order (`B129`).
/// Returns `(chain, expanded_spaces)`.
pub fn find_portal_chain_with_stats(
    grid: &PathGrids,
    nav: &NavGraph,
    from: Place,
    goal: Place,
    params: &PathParams,
) -> (Option<Vec<(Space, DoorEdge)>>, usize) {
    portal_chain_avoiding(grid, nav, from, goal, params, &[])
}

/// A failed walk belongs to an arrival/exit pair. The same exit can still
/// be reachable from a different landing in the same worldspace.
pub(crate) fn portal_chain_avoiding(
    grid: &PathGrids,
    nav: &NavGraph,
    from: Place,
    goal: Place,
    params: &PathParams,
    blocked: &[(u32, u32)],
) -> (Option<Vec<(Space, DoorEdge)>>, usize) {
    use std::cmp::Ordering;
    use std::collections::BinaryHeap;

    if from.space == goal.space {
        return (Some(Vec::new()), 0);
    }

    #[derive(Clone, Copy)]
    struct HeapEntry {
        est_locked: u8,
        locked: u8,
        cost: f32,
        seq: u64,
        space: Space,
        via_door: u32,
        pos: [f32; 3],
    }
    impl PartialEq for HeapEntry {
        fn eq(&self, other: &Self) -> bool {
            self.est_locked == other.est_locked
                && self.locked == other.locked
                && self.cost.to_bits() == other.cost.to_bits()
                && self.seq == other.seq
        }
    }
    impl Eq for HeapEntry {}
    impl Ord for HeapEntry {
        fn cmp(&self, other: &Self) -> Ordering {
            other
                .est_locked
                .cmp(&self.est_locked)
                .then_with(|| other.cost.total_cmp(&self.cost))
                .then_with(|| other.seq.cmp(&self.seq))
        }
    }
    impl PartialOrd for HeapEntry {
        fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
            Some(self.cmp(other))
        }
    }

    // Key Dijkstra states by `(Space, arrived_via_door)` so multiple entrances into the
    // same intermediate space (e.g. a distant shortcut pad vs a local street exit) each
    // keep their exact arrival position and compete on full cumulative distance to the
    // next exit (`B129`).
    let dist = |a: [f32; 3], b: [f32; 3]| (a[0] - b[0]).hypot(a[1] - b[1]);
    let dist_f64 = |a: [f32; 3], b: [f32; 3]| {
        (f64::from(a[0]) - f64::from(b[0])).hypot(f64::from(a[1]) - f64::from(b[1]))
    };
    // A world can be expanded once per distinct arrival. Its permitted
    // departures and locks are constant only for this particular search.
    // Share the sorted outgoing list via `Rc` (zero per-pop Vec clones) and cache
    // `(bbox_center, bbox_half_diag, max_goal_tail)` so exact IEEE-754 f32 rounding-safe
    // dominance checks run in O(1) at any coordinate scale.
    use std::rc::Rc;
    type EdgeVec = Rc<Vec<(Space, DoorEdge, [f32; 3], u8)>>;
    type SpaceDepartures = (EdgeVec, [f32; 3], f64, f64);
    let build_departures = |space: Space| -> SpaceDepartures {
        let mut edges: Vec<_> = grid
            .outgoing(space, params, nav)
            .filter_map(|(dst, d)| {
                let locked = portal_locked(nav, params, d);
                if locked && !params.open_locked {
                    return None;
                }
                Some((dst, d, d.door_at?, u8::from(locked)))
            })
            .collect();
        edges.sort_by_key(|e| e.1.door);
        if edges.is_empty() {
            return (Rc::new(edges), [0.0; 3], 0.0, 0.0);
        }
        let mut min_x = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        let mut max_goal_tail = 0.0f64;
        for &(dst, d, dep, _) in &edges {
            let x = f64::from(dep[0]);
            let y = f64::from(dep[1]);
            if x.is_finite() && y.is_finite() {
                min_x = min_x.min(x);
                max_x = max_x.max(x);
                min_y = min_y.min(y);
                max_y = max_y.max(y);
            } else {
                return (Rc::new(edges), [0.0; 3], f64::INFINITY, f64::INFINITY);
            }
            if dst == goal.space {
                let tail = dist_f64(d.arrival, goal.pos);
                if tail.is_finite() {
                    max_goal_tail = max_goal_tail.max(tail);
                } else {
                    max_goal_tail = f64::INFINITY;
                }
            }
        }
        let cx = 0.5 * (min_x + max_x);
        let cy = 0.5 * (min_y + max_y);
        let half_diag = 0.5 * (max_x - min_x).hypot(max_y - min_y);
        (Rc::new(edges), [cx as f32, cy as f32, 0.0], half_diag, max_goal_tail)
    };
    let mut departures: HashMap<Space, SpaceDepartures> = HashMap::new();
    let mut final_lock = None;
    let mut min_locks_cache: Option<HashMap<Space, u8>> = None;
    let mut heap = BinaryHeap::new();
    let mut best: HashMap<(Space, u32), (u8, f32)> = HashMap::new();
    // Settled `(locked, cost, pos)` witnesses per space used for exact IEEE-754 f32
    // rounding-bounded triangle-inequality dominance checks (only when `blocked.is_empty()`)
    // so re-entering a large world hub like Tamriel via multi-door interior detours cannot
    // trigger O(D^2) full-world re-expansions while never pruning any f32 rounding witness.
    let mut settled_in_space: HashMap<Space, Vec<(u8, f32, [f32; 3])>> = HashMap::new();
    let mut parent: HashMap<(Space, u32), ((Space, u32), DoorEdge)> = HashMap::new();
    let mut best_goal: Option<(u8, f32)> = None;
    let mut seq = 0u64;
    let mut expanded = 0usize;

    let start_key = (from.space, 0u32);
    best.insert(start_key, (0, 0.0));
    heap.push(HeapEntry {
        est_locked: 0,
        locked: 0,
        cost: 0.0,
        seq,
        space: from.space,
        via_door: 0,
        pos: from.pos,
    });

    while let Some(cur) = heap.pop() {
        let cur_key = (cur.space, cur.via_door);
        if let Some(&(bl, bc)) = best.get(&cur_key) {
            if (cur.locked, cur.cost.to_bits()) != (bl, bc.to_bits()) {
                continue;
            }
        }
        if let Some((gl, gc)) = best_goal {
            if (cur.est_locked, cur.cost) > (gl, gc) || (cur.locked, cur.cost) > (gl, gc) {
                continue;
            }
        }
        expanded += 1;
        if cur.space == goal.space {
            let mut chain = Vec::new();
            let mut k = cur_key;
            while k != start_key {
                let (prev_k, edge) = parent[&k];
                chain.push((k.0, edge));
                k = prev_k;
            }
            chain.reverse();
            return (Some(chain), expanded);
        }
        // Once a refused door disconnects a house or a locked goal would otherwise
        // expand hundreds of unrelated unlocked rooms, compute exact space-level
        // reverse 0-1 BFS minimum locked doors to `goal.space` and re-key the heap
        // with the exact admissible & consistent lower bound `locked + min_locks[space]`.
        if expanded == 8 {
            let min_locks = min_locks_cache
                .get_or_insert_with(|| min_locks_to_goal(grid, nav, params, goal.space));
            if !min_locks.contains_key(&from.space) {
                return (None, expanded);
            }
            let rekeyed: Vec<HeapEntry> = heap
                .drain()
                .filter_map(|mut entry| {
                    let &rem = min_locks.get(&entry.space)?;
                    entry.est_locked = entry.locked.saturating_add(rem);
                    Some(entry)
                })
                .collect();
            heap = BinaryHeap::from(rekeyed);
        }
        if let Some(min_locks) = min_locks_cache.as_ref() {
            let Some(&rem_locks) = min_locks.get(&cur.space) else {
                continue;
            };
            if let Some((gl, gc)) = best_goal {
                let lb = cur.locked.saturating_add(rem_locks);
                if lb > gl || (lb == gl && cur.cost > gc) {
                    continue;
                }
            }
        }
        // A goal behind a lock used to expand the entire unlocked world
        // even after finding its nearest entrance. Every remaining route
        // must cross a final edge. Ignoring blocked pairs here only makes
        // the lower bound more conservative. Keep equal-cost ties ordered
        // by the original insertion sequence.
        if let Some((locks, cost)) = best_goal {
            if cur.cost >= cost && locks > cur.locked {
                let unavoidable = *final_lock.get_or_insert_with(|| {
                    grid.portal_edges(params, nav)
                        .filter(|(_, dst, _)| *dst == goal.space)
                        .all(|(_, _, d)| portal_locked(nav, params, d))
                });
                if unavoidable && cur.locked.saturating_add(1) >= locks {
                    continue;
                }
            }
        }
        // Record settled witness before expanding `cur.space`: when `blocked` is empty,
        // every undominated outgoing continuation of `cur.space` is explored below, so
        // `(cur.locked, cur.cost, cur.pos)` is a sound complete witness for `cur.space`.
        if blocked.is_empty() {
            let witnesses = settled_in_space.entry(cur.space).or_default();
            if witnesses.len() < 16 {
                witnesses.push((cur.locked, cur.cost, cur.pos));
            }
        }
        let edges = Rc::clone(
            &departures
                .entry(cur.space)
                .or_insert_with(|| build_departures(cur.space))
                .0,
        );
        let landing = Place { space: cur.space, pos: cur.pos };
        let check_boundary = !blocked.is_empty() && grid.subspace_at(landing).is_some();
        for &(dst, d, departure, locked_step) in edges.iter() {
            if blocked.contains(&(cur.via_door, d.door)) {
                continue;
            }
            let step_cost = dist(cur.pos, departure)
                + if dst == goal.space {
                    dist(d.arrival, goal.pos)
                } else {
                    0.0
                };
            if !step_cost.is_finite() {
                continue;
            }
            let new_locked = cur.locked.saturating_add(locked_step);
            let new_cost = cur.cost + step_cost;
            let est_locked = if let Some(min_locks) = min_locks_cache.as_ref() {
                let Some(&rem_locks) = min_locks.get(&dst) else {
                    continue;
                };
                let lb = new_locked.saturating_add(rem_locks);
                if let Some((gl, gc)) = best_goal {
                    if lb > gl || (lb == gl && new_cost > gc) {
                        continue;
                    }
                }
                lb
            } else {
                new_locked
            };
            if let Some((gl, gc)) = best_goal {
                if (new_locked, new_cost) >= (gl, gc) {
                    continue;
                }
            }
            // Exact IEEE-754 f32 rounding-safe triangle-inequality dominance check against
            // already-settled arrivals in `space`, bounded by the exact door-set diameter
            // and maximum goal-tail distance of `space`. Never prunes any cheaper legal
            // path or f32 rounding witness (`300_000f32`, `1e8f32`, short reciprocal warps).
            let is_strictly_dominated = |departures: &mut HashMap<Space, SpaceDepartures>,
                                         space: Space,
                                         cand_locked: u8,
                                         cand_cost: f32,
                                         cand_pos: [f32; 3]|
             -> bool {
                let Some(witnesses) = settled_in_space.get(&space) else {
                    return false;
                };
                let (_, bbox_center, bbox_half_diag, max_goal_tail) = departures
                    .entry(space)
                    .or_insert_with(|| build_departures(space));
                let d_max = dist_f64(cand_pos, *bbox_center) + *bbox_half_diag + *max_goal_tail;
                d_max.is_finite()
                    && witnesses.iter().any(|&(wl, wc, wpos)| {
                        if wl <= cand_locked && wpos == cand_pos && wc <= cand_cost {
                            return true;
                        }
                        let d_wa = dist_f64(wpos, cand_pos);
                        let ulp_margin = (f64::from(wc)
                            + f64::from(cand_cost)
                            + d_wa
                            + 10.0 * d_max)
                            * 1e-6
                            + 1e-3;
                        wl <= cand_locked
                            && f64::from(wc) + d_wa + ulp_margin < f64::from(cand_cost)
                    })
            };
            if dst != goal.space && blocked.is_empty() {
                if is_strictly_dominated(&mut departures, dst, new_locked, new_cost, d.arrival) {
                    continue;
                }
                // Exact dead-end / dominated-leaf lookahead: skip pushing `dst` onto the
                // heap ONLY when `dst` has 0 usable exits OR (for small <=2-exit leaves)
                // EVERY usable continuation strictly fails to reach `goal.space` directly
                // AND lands in an already-settled space strictly dominated in BOTH lock
                // count and exact IEEE-754 f32-safe cost (never pruning cheaper returns!).
                let dst_edges = Rc::clone(
                    &departures
                        .entry(dst)
                        .or_insert_with(|| build_departures(dst))
                        .0,
                );
                if dst_edges.is_empty()
                    || (dst_edges.len() <= 2
                        && dst_edges.iter().all(|&(to_s, dd, dd_dep, dd_locked)| {
                            if to_s == goal.space {
                                return false;
                            }
                            let ret_step = dist(d.arrival, dd_dep);
                            if !ret_step.is_finite() {
                                return true;
                            }
                            let ret_cost = new_cost + ret_step;
                            let ret_locked = new_locked.saturating_add(dd_locked);
                            is_strictly_dominated(
                                &mut departures,
                                to_s,
                                ret_locked,
                                ret_cost,
                                dd.arrival,
                            )
                        }))
                {
                    continue;
                }
            }
            let dst_key = (dst, d.door);
            let better = best
                .get(&dst_key)
                .is_none_or(|&(bl, bc)| (new_locked, new_cost) < (bl, bc));
            if better {
                if let Some(pos) = d.door_at.filter(|_| check_boundary) {
                    let exit = Place { space: cur.space, pos };
                    if !grid.same_subspace_places(landing, exit)
                        && grid.local_approach(landing, exit, params, nav).is_err()
                    {
                        continue;
                    }
                }
                best.insert(dst_key, (new_locked, new_cost));
                parent.insert(dst_key, (cur_key, d));
                if dst == goal.space {
                    best_goal = Some((new_locked, new_cost));
                }
                seq += 1;
                heap.push(HeapEntry {
                    est_locked,
                    locked: new_locked,
                    cost: new_cost,
                    seq,
                    space: dst,
                    via_door: d.door,
                    pos: d.arrival,
                });
            }
        }
    }
    (None, expanded)
}

/// Minimum cumulative-cost portal search over usable load door portals (`Space -> Space`).
pub fn find_portal_chain(
    grid: &PathGrids,
    nav: &NavGraph,
    from: Place,
    goal: Place,
    params: &PathParams,
) -> Option<Vec<(Space, DoorEdge)>> {
    find_portal_chain_with_stats(grid, nav, from, goal, params).0
}

#[cfg(test)]
mod tests {
    use super::*;
    use fnv_phys::{PhysParams, PhysWorld};

    #[test]
    fn b116_installed_oblivion_static_interiors_route_and_se01_has_no_static_xtel() {
        let Ok(root) = std::env::var("NVF_OBLIVION_DATA") else { return };
        let data_dir = std::path::Path::new(&root).join("Data");
        let esm = data_dir.join("Oblivion.esm");
        assert!(esm.exists(), "NVF_OBLIVION_DATA must point to the installation root");
        let repo_root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap();
        let schema = fnv_esm::Schema::load_dir(repo_root.join("schemas/oblivion")).unwrap();
        let bytes = std::fs::read(&esm).unwrap();
        let plugins = [fnv_esm::Plugin::parse(&bytes, "Oblivion.esm".into()).unwrap()];
        let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
        let index = fnv_world::WorldIndex::build(&lo, &schema);
        let mut nav = NavGraph::default();
        let grid = PathGrids::load(&lo, &schema, &index, &mut nav);
        let params = PathParams {
            open_locked: true,
            through_disabled: true,
            ..Default::default()
        };

        let forms = fnv_sim::FormStore::build(&lo, &schema);
        let refs = fnv_sim::RefTable::build(&lo, &schema);
        let sim = fnv_sim::World::new(&forms, &refs, Default::default());
        for (label, from, goal, exit, locked) in [
            (
                "MS16A",
                Place { space: Space::World(222014), pos: [-71925.64, 93199.05, 14243.19] },
                Place { space: Space::Interior(2089), pos: [172.69, -3.86, -158.66] },
                0x261E2, true,
            ),
            (
                "MS31",
                Place { space: Space::Interior(49651), pos: [229.72, 30.15, 432.87] },
                Place { space: Space::Interior(83749), pos: [-108.04, 12.36, -112.13] },
                0x7BADF, true,
            ),
            (
                "MS40",
                Place { space: Space::World(60), pos: [36242.9, 50292.24, 3172.7] },
                Place { space: Space::Interior(201651), pos: [37.03, 130.47, -140.82] },
                0x31422, false,
            ),
        ] {
            // MS16A inherits the lock on the far leaf. MS31 has its own lock.
            let id = fnv_sim::FormId(exit);
            assert_eq!(sim.locked_against(fnv_sim::FormId::PLAYER_REF, id), locked);
            let mut policy = PathParams::default();
            if locked {
                assert!(crate::pilot::route(&grid, from, goal, &policy, &nav).is_err());
                let key = sim.lock_of(id).unwrap().key.unwrap();
                policy.keys.push(key.0);
            }
            let path = crate::pilot::route(&grid, from, goal, &policy, &nav)
                .unwrap_or_else(|err| panic!("{label}: {err:?}"));
            assert_eq!(path.legs.first().unwrap().points.first(), Some(&from.pos));
            assert_eq!(path.legs.last().unwrap().points.last(), Some(&goal.pos));
            assert_eq!(path.legs.iter().filter_map(|l| l.door).next_back().unwrap().door, exit);
            if label == "MS40" {
                // The cheap chain heads straight across an isolated bridge boundary.
                let direct = find_portal_chain(&grid, &nav, from, goal, &policy).unwrap();
                let door = direct[0].1;
                assert_eq!(door.door, exit);
                let threshold = Place { space: from.space, pos: door.door_at.unwrap() };
                assert!(!grid.same_subspace_places(from, threshold));
                assert!(matches!(
                    grid.local_approach(from, threshold, &policy, &nav),
                    Err(PathError::Unreachable { .. })
                ));
                assert_ne!(path.legs[0].door.unwrap().door, exit);
            }
            // Walk each leg from its actual arrival, including the final interior.
            let mut at = from;
            for leg in &path.legs {
                assert_eq!(leg.space, at.space);
                let target = leg.door.and_then(|d| d.door_at).unwrap_or(goal.pos);
                let walk = crate::pilot::approach(&grid, at, Place { space: at.space, pos: target }, &policy, &nav)
                    .unwrap_or_else(|err| panic!("{label} at {at:?}: {err:?}"));
                assert_eq!(walk.legs[0].points.last(), Some(&target));
                if let Some(door) = leg.door {
                    let (space, _) = grid.outgoing(at.space, &policy, &nav)
                        .find(|(_, d)| d.door == door.door).unwrap();
                    at = Place { space, pos: door.arrival };
                }
            }
            assert_eq!(at.space, goal.space);
        }

        // Retain the earlier reverse and basement graph controls separately.
        for (label, from, to) in [
            ("MS31", Space::Interior(49651), Space::Interior(83749)),
            ("MS16A", Space::Interior(2089), Space::World(222014)),
            ("MS16A-basement", Space::Interior(2089), Space::Interior(155695)),
            ("MS40", Space::Interior(201651), Space::World(60)),
            ("MS40-basement", Space::Interior(201651), Space::Interior(256298)),
        ] {
            let (chain, _) = find_portal_chain_with_stats(
                &grid,
                &nav,
                Place { space: from, pos: [0.0; 3] },
                Place { space: to, pos: [0.0; 3] },
                &params,
            );
            assert!(chain.is_some(), "{label} static XTEL route must exist in Oblivion.esm");
        }

        // SEWaitingRoom (0x000133A6 = 78758) has zero static XTEL doors in Oblivion.esm.
        assert_eq!(grid.portals(&params, &nav).filter(|(_, dst, _)| *dst == Space::Interior(78758)).count(), 0);
        let (se_chain, _) = find_portal_chain_with_stats(
            &grid,
            &nav,
            Place { space: Space::World(60), pos: [89406.2, -34266.4, -648.9] },
            Place { space: Space::Interior(78758), pos: [1968.7, 2265.9, 7158.9] },
            &params,
        );
        assert!(se_chain.is_none(), "SEWaitingRoom has no static XTEL door in Oblivion.esm");
    }

    #[test]
    fn b129_and_b116_dijkstra_prefers_local_exit_over_distant_shortcut_pad_regardless_of_order() {
        for reverse in [false, true] {
            let start = Space::Interior(0x0001_0001);
            let mid = Space::World(0x0002_0001);
            let goal = Space::Interior(0x0003_0001);

            let shortcut_edge = DoorEdge {
                door: if reverse { 0x0004_0002 } else { 0x0004_0001 },
                to_door: 0x0004_0011,
                arrival: [298_000.0, 0.0, 0.0], // Distant teleport pad far from local exit
                arrival_heading: 0.0,
                to: 0,
                door_at: Some([10.0, 0.0, 0.0]), // Slightly closer inside start!
            };
            let street_edge = DoorEdge {
                door: if reverse { 0x0004_0001 } else { 0x0004_0002 },
                to_door: 0x0004_0012,
                arrival: [100.0, 0.0, 0.0], // Local street exit right next to goal door
                arrival_heading: 0.0,
                to: 0,
                door_at: Some([15.0, 0.0, 0.0]),
            };
            let goal_edge = DoorEdge {
                door: 0x0004_0099,
                to_door: 0x0004_009A,
                arrival: [0.0, 0.0, 0.0],
                arrival_heading: 0.0,
                to: 0,
                door_at: Some([120.0, 0.0, 0.0]),
            };

            let mut grid = PathGrids::default();
            if reverse {
                grid.connect(Place { space: start, pos: [15.0, 0.0, 0.0] }, Place { space: mid, pos: [100.0, 0.0, 0.0] }, street_edge);
                grid.connect(Place { space: start, pos: [10.0, 0.0, 0.0] }, Place { space: mid, pos: [298_000.0, 0.0, 0.0] }, shortcut_edge);
            } else {
                grid.connect(Place { space: start, pos: [10.0, 0.0, 0.0] }, Place { space: mid, pos: [298_000.0, 0.0, 0.0] }, shortcut_edge);
                grid.connect(Place { space: start, pos: [15.0, 0.0, 0.0] }, Place { space: mid, pos: [100.0, 0.0, 0.0] }, street_edge);
            }
            grid.connect(Place { space: mid, pos: [120.0, 0.0, 0.0] }, Place { space: goal, pos: [0.0, 0.0, 0.0] }, goal_edge);

            let nav = NavGraph::default();
            let params = PathParams::default();
            let (chain, expanded) = find_portal_chain_with_stats(
                &grid,
                &nav,
                Place { space: start, pos: [0.0, 0.0, 0.0] },
                Place { space: goal, pos: [0.0, 0.0, 0.0] },
                &params,
            );
            let chain = chain.expect("must find portal chain");
            assert!(expanded >= 2);
            assert_eq!(chain.len(), 2);
            assert_eq!(
                chain[0].1.door, street_edge.door,
                "Dijkstra must pick local street exit over distant shortcut pad (reverse={reverse})"
            );
            assert_eq!(chain[1].1.door, goal_edge.door);
        }
    }

    #[test]
    fn live_rapier_bake_routes_multi_level_stairs_pillar_and_door_rebake() {
        let mut phys = PhysState::default();
        phys.world = nvf_play::phys::deferred::DeferredWorld::new(PhysWorld::new(PhysParams::default()));
        let space = Space::Interior(0x4004);

        // Ground floor: x in [0, 560], y in [0, 420], top at z=0
        assert!(phys.world.add_static_box(10, [280.0, 210.0, -8.0], [280.0, 210.0, 8.0]));
        // Upper balcony: x in [336, 560], y in [0, 420], top at z=144 (132u headroom)
        assert!(phys.world.add_static_box(11, [448.0, 210.0, 138.0], [112.0, 210.0, 6.0]));
        // Five climbable stair steps along y in [310, 420] rising 28.8u each
        for step in 0..5 {
            let top_z = (step + 1) as f32 * 28.8;
            let cx = 120.0 + step as f32 * 48.0;
            assert!(phys.world.add_static_box(
                20 + step as u32,
                [cx, 365.0, top_z * 0.5],
                [24.0, 55.0, top_z * 0.5],
            ));
        }
        // Central pillar on ground floor at (220, 140)
        assert!(phys.world.add_static_box(30, [220.0, 140.0, 90.0], [32.0, 40.0, 90.0]));
        // Secret wall blocking stairwell entrance at x=84, y in [300, 420]
        assert!(phys.world.add_static_box(40, [84.0, 365.0, 90.0], [16.0, 65.0, 90.0]));
        // Guard wall separating stairwell from south floor
        assert!(phys.world.add_static_box(41, [220.0, 295.0, 90.0], [136.0, 12.0, 90.0]));
        phys.world.update_queries();

        let mut cache = OblivionRuntimeNavCache::default();
        let start = [440.0, 140.0, 0.0];
        let goal = [440.0, 140.0, 144.0];

        let blocked = cache.route_in_space(space, start, goal, &mut phys, &[], 50_000);
        assert!(
            matches!(blocked, Err(PathError::Unreachable { .. })),
            "expected Unreachable while secret wall blocks stairs, got {blocked:?}"
        );
        assert!(cache.last_bake_ms(space).is_some_and(|ms| ms < 1500.0));

        assert!(phys.world.remove_ref(40));
        phys.world.update_queries();
        let rebaked = cache.rebake_local_box(space, &mut phys, [100.0, 365.0, 0.0], 96.0, &[]);
        assert!(rebaked > 0);

        let path = cache
            .route_in_space(space, start, goal, &mut phys, &[], 50_000)
            .expect("multi-level balcony route must succeed after opening secret wall");
        assert!(path.points.len() >= 4, "expected stair waypoints: {:?}", path.points);
        assert!((path.points.first().unwrap()[2] - 0.0).abs() < 1.0);
        assert!((path.points.last().unwrap()[2] - 144.0).abs() < 1.0);
        assert!(
            path.points.iter().any(|p| p[1] >= 320.0),
            "route must climb the north stairs: {:?}",
            path.points
        );
    }

    #[test]
    fn door_neutral_cache_isolates_keyed_vs_unkeyed_actors_without_poisoning() {
        let mut phys = PhysState::default();
        phys.world = nvf_play::phys::deferred::DeferredWorld::new(PhysWorld::new(PhysParams::default()));
        let space = Space::Interior(0x4005);

        // Floor x in [0, 480], y in [0, 340]
        assert!(phys.world.add_static_box(1, [240.0, 170.0, -8.0], [240.0, 170.0, 8.0]));
        // Dividing wall at x=240 with TWO 72u openings:
        // - North doorway y in [224, 296] (holds door ref 500)
        // - South archway y in [44, 116] (open)
        assert!(phys.world.add_static_box(2, [240.0, 22.0, 90.0], [10.0, 22.0, 90.0]));
        assert!(phys.world.add_static_box(3, [240.0, 170.0, 90.0], [10.0, 54.0, 90.0]));
        assert!(phys.world.add_static_box(4, [240.0, 318.0, 90.0], [10.0, 22.0, 90.0]));
        // Closed door collider 500 inside north doorway
        assert!(phys.world.add_static_box(500, [240.0, 260.0, 64.0], [6.0, 36.0, 64.0]));
        phys.world.update_queries();

        let mut cache = OblivionRuntimeNavCache::default();
        cache.set_space_door_volumes(
            space,
            vec![DoorPortalVolume {
                door_ref: 500,
                pos: [240.0, 260.0, 64.0],
                radius: 48.0,
                half_height: 96.0,
            }],
        );
        let start = [80.0, 260.0, 0.0];
        let goal = [400.0, 260.0, 0.0];

        // First caller (Actor B, NO key): bakes door-neutral mesh ONCE and detours via south archway!
        let unkeyed = cache
            .route_in_space(space, start, goal, &mut phys, &[], 30_000)
            .expect("unkeyed actor detours via south archway");
        assert!(
            unkeyed.points.iter().any(|p| p[1] < 130.0),
            "unkeyed actor must not pass closed locked door 500: {:?}",
            unkeyed.points
        );
        assert_eq!(cache.total_bakes, 1);

        // Second caller (Actor A, HAS key -> exclude [500]): reuses EXACT SAME bake (0 rebakes!)
        // and walks directly through the north doorway!
        let keyed = cache
            .route_in_space(space, start, goal, &mut phys, &[500], 30_000)
            .expect("keyed actor passes directly through north door on same bake");
        assert_eq!(cache.total_bakes, 1, "must reuse door-neutral bake without rebaking");
        assert!(
            keyed.points.iter().all(|p| p[1] > 180.0),
            "keyed actor must route through north door 500: {:?}",
            keyed.points
        );
    }

    #[test]
    fn t98_dirty_door_invalidation_keeps_unaffected_exterior_tiles() {
        let mut phys = PhysState::default();
        phys.world = nvf_play::phys::deferred::DeferredWorld::new(PhysWorld::new(PhysParams::default()));
        let space = Space::World(0x3C);

        // Two distant exterior platforms: tile (0, 0) around x in [100, 900] and tile (3, 0) around x in [4700, 5500].
        assert!(phys.world.add_static_box(1, [500.0, 500.0, -8.0], [400.0, 400.0, 8.0]));
        assert!(phys.world.add_static_box(2, [5100.0, 500.0, -8.0], [400.0, 400.0, 8.0]));
        phys.world.update_queries();

        let mut cache = OblivionRuntimeNavCache::default();
        // Bake tile (0, 0) and tile (3, 0).
        cache
            .route_in_space(space, [200.0, 500.0, 0.0], [800.0, 500.0, 0.0], &mut phys, &[], 20_000)
            .expect("tile (0,0) route succeeds");
        cache
            .route_in_space(space, [4800.0, 500.0, 0.0], [5400.0, 500.0, 0.0], &mut phys, &[], 20_000)
            .expect("tile (3,0) route succeeds");
        let bakes_after_init = cache.total_bakes;
        assert!(cache.get_tiled(space).unwrap().tile(TileCoord { tx: 0, ty: 0 }).is_some());
        assert!(cache.get_tiled(space).unwrap().tile(TileCoord { tx: 3, ty: 0 }).is_some());

        // Stream a distant door into tile (3, 0) ONLY: tile (0, 0) must stay cached (ZERO rebake)!
        let far_door = DoorPortalVolume {
            door_ref: 0x98D1,
            pos: [5100.0, 500.0, 32.0],
            radius: 56.0,
            half_height: 104.0,
        };
        cache
            .entries
            .get_mut(&NavCacheKey::World(0x3C))
            .unwrap()
            .custom_doors
            .push(far_door);

        // Querying tile (0, 0) after distant door change must NOT rebake tile (0, 0)!
        cache
            .route_in_space(space, [220.0, 500.0, 0.0], [780.0, 500.0, 0.0], &mut phys, &[], 20_000)
            .expect("unaffected tile (0,0) must stay cached without rebaking");
        assert_eq!(
            cache.total_bakes, bakes_after_init,
            "distant door change in tile (3,0) must not wipe or rebake unaffected tile (0,0)"
        );
        // Meanwhile tile (3, 0) WAS invalidated and re-bakes cleanly on demand!
        assert!(
            cache.get_tiled(space).unwrap().tile(TileCoord { tx: 3, ty: 0 }).is_none(),
            "dirty tile (3,0) overlapping new door must be invalidated"
        );
        cache
            .route_in_space(space, [4800.0, 500.0, 0.0], [5400.0, 500.0, 0.0], &mut phys, &[], 20_000)
            .expect("dirty tile (3,0) rebakes cleanly");
        assert_eq!(cache.total_bakes, bakes_after_init + 1);
    }

    #[test]
    fn t98_frame_bake_budget_bounds_multi_tile_bake_and_completes_without_cooldown() {
        let mut phys = PhysState::default();
        phys.world = nvf_play::phys::deferred::DeferredWorld::new(PhysWorld::new(PhysParams::default()));
        let space = Space::World(0x3C);

        // Continuous exterior floor spanning 2x2 tiles (0..3072 in X and Y).
        assert!(phys.world.add_static_box(1, [1536.0, 1536.0, -8.0], [1536.0, 1536.0, 8.0]));
        phys.world.update_queries();

        let mut cache = OblivionRuntimeNavCache::default();
        let start = [400.0, 400.0, 0.0];
        let goal = [2000.0, 2000.0, 0.0];

        // 0 ms frame budget guarantees exactly 1 tile per frame until all 4 tiles are ready.
        let mut frames = 0usize;
        let mut deferred_frames = 0usize;
        let path = loop {
            frames += 1;
            assert!(frames <= 12, "multi-tile budgeted bake must converge within a few frames");
            cache.begin_frame_bake_budget(0.0);
            let res = cache.route_in_space(space, start, goal, &mut phys, &[], 30_000);
            let deferred = cache.last_query_bake_deferred();
            cache.end_frame_bake_budget();
            if let Ok(p) = res {
                assert!(!deferred, "completed route must not report bake deferral");
                break p;
            }
            assert!(deferred, "budget-stopped frame must report last_query_bake_deferred == true");
            deferred_frames += 1;
        };
        assert!(deferred_frames >= 2, "0ms budget over 4 tiles must spread across multiple frames");
        assert!(!path.points.is_empty());
        assert_eq!(cache.get_tiled(space).unwrap().tile_count(), 4);

        // Without frame budget (default), a fresh cache bakes all 4 tiles synchronously in 1 call.
        let mut sync_cache = OblivionRuntimeNavCache::default();
        let t_sync = Instant::now();
        let sync_path = sync_cache
            .route_in_space(space, start, goal, &mut phys, &[], 30_000)
            .expect("unbudgeted query must remain 100% synchronous");
        let sync_ms = t_sync.elapsed().as_secs_f64() * 1000.0;
        assert!(!sync_cache.last_query_bake_deferred());
        assert_eq!(sync_path.points.len(), path.points.len());

        // Benchmark frame-spike comparison: 200 steady/streaming frames with 4.0ms budget vs unbudgeted.
        let mut bud_cache = OblivionRuntimeNavCache::default();
        let mut bud_ms = Vec::new();
        for _ in 0..12 {
            let t0 = Instant::now();
            bud_cache.begin_frame_bake_budget(0.0);
            let res = bud_cache.route_in_space(space, start, goal, &mut phys, &[], 30_000);
            bud_cache.end_frame_bake_budget();
            bud_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
            if res.is_ok() {
                break;
            }
        }
        bud_ms.sort_by(f64::total_cmp);
        let bud_max = *bud_ms.last().unwrap();
        let bud_avg = bud_ms.iter().sum::<f64>() / bud_ms.len() as f64;
        eprintln!(
            "T98_BENCH Exterior4TileBake: unbudgeted_1frame={sync_ms:.2}ms | budgeted_per_frame avg={bud_avg:.2}ms max={bud_max:.2}ms frames={} | spike_reduction={:.2}x",
            bud_ms.len(),
            sync_ms / bud_max.max(0.01)
        );
    }

    #[test]
    fn t98_c2_m2_three_disjoint_3x3_exterior_queries_all_complete_without_thrash() {
        let mut phys = PhysState::default();
        phys.world = nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(
            fnv_phys::PhysParams::default(),
        ));
        // Wide exterior floor covering three disjoint 3x3 tile footprints (27 > MAX_EXTERIOR_TILES=25).
        assert!(phys
            .world
            .add_static_box(1, [6800.0, 2200.0, -8.0], [7200.0, 2600.0, 8.0]));
        phys.world.update_queries();

        let space = Space::World(0x3C);
        let queries = [
            ([1400.0, 1400.0, 0.0], [3000.0, 3000.0, 0.0]),
            ([1400.0 + 4608.0, 1400.0, 0.0], [3000.0 + 4608.0, 3000.0, 0.0]),
            ([1400.0 + 9216.0, 1400.0, 0.0], [3000.0 + 9216.0, 3000.0, 0.0]),
        ];

        let mut cache = OblivionRuntimeNavCache::default();
        let mut completions = [0usize; 3];
        for _frame in 0..45 {
            let mut budgeted = cache.scoped_frame_bake_budget(0.0);
            for (idx, &(from, to)) in queries.iter().enumerate() {
                if matches!(
                    budgeted.route_in_space_outcome(space, from, to, &mut phys, &[], &[], 30_000, &[]),
                    NavRouteOutcome::Found(_)
                ) {
                    completions[idx] += 1;
                }
            }
            assert!(
                budgeted.get_tiled(space).unwrap().tile_count() <= MAX_EXTERIOR_TILES,
                "exterior tile cache must respect MAX_EXTERIOR_TILES cap"
            );
            if completions.iter().all(|&c| c >= 1) {
                break;
            }
        }
        assert!(
            completions.iter().all(|&c| c >= 1),
            "all three disjoint 3x3 queries (27 > 25 tiles) must make bounded progress and complete, got {completions:?}"
        );
    }

    #[test]
    fn t98_c2_scoped_bake_budget_clears_on_unwind() {
        let mut phys = PhysState::default();
        phys.world = nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(
            fnv_phys::PhysParams::default(),
        ));
        assert!(phys
            .world
            .add_static_box(1, [1536.0, 1536.0, -8.0], [2000.0, 2000.0, 8.0]));
        phys.world.update_queries();

        let mut cache = OblivionRuntimeNavCache::default();
        let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = cache.scoped_frame_bake_budget(0.0);
            panic!("simulated unwind inside budgeted scope");
        }));
        assert!(panicked.is_err());

        // Subsequent unbudgeted 4-tile query must bake all 4 tiles synchronously in 1 call!
        let space = Space::World(0x3C);
        let outcome = cache.route_in_space_outcome(
            space,
            [1100.0, 1100.0, 0.0],
            [2000.0, 2000.0, 0.0],
            &mut phys,
            &[],
            &[],
            30_000,
            &[],
        );
        assert!(
            matches!(outcome, NavRouteOutcome::Found(_)),
            "RAII guard must clear expired frame budget on unwind, got {outcome:?}"
        );
        assert_eq!(cache.get_tiled(space).unwrap().tile_count(), 4);
    }
}

#[cfg(test)]
#[path = "navmesh_b146_tests.rs"]
mod b146_tests;

#[cfg(test)]
mod dungeon_tests;
#[cfg(test)]
mod approach_tests;
#[cfg(test)]
mod ledge_tests;
#[cfg(test)]
mod vertical_tests;

#[cfg(test)]
#[path = "navmesh/island_tests.rs"]
mod island_tests;
#[cfg(test)]
pub(crate) use island_tests::follow;

/// A coarse route can guess an off-grid chord before trying runtime
/// navigation. Only replace a plain local leg, never a portal or door.
pub(crate) fn repair_exterior_slope(
    path: &mut fnv_nav::Path,
    from: Place,
    goal: Place,
    phys: &mut PhysState,
    excludes: &[u32],
    subs: &[fnv_nav::pathgrid::SubSpaceVolume],
    budget: usize,
) -> bool {
    let [leg] = path.legs.as_mut_slice() else { return false };
    if !matches!(from.space, Space::World(_)) || from.space != goal.space
        || leg.door.is_some() || !leg.door_stops.is_empty() || !leg.hops.is_empty()
        || !PathGrids::same_subspace(subs, from.pos, goal.pos)
    {
        return false;
    }
    let Some(p) = phys.player.as_ref().map(|p| p.params) else { return false };
    let Some(profile) = ramp_profile(
        phys, from.pos, goal.pos, (p.radius, p.height), excludes, subs,
        budget.saturating_sub(path.expanded),
    ) else { return false };
    leg.points = profile.points;
    leg.corridor.clear();
    path.expanded += profile.expanded;
    path.length = profile.length;
    path.start_snap = profile.start_snap;
    path.goal_snap = profile.goal_snap;
    true
}

/// Follow a continuous slope under a roof without pulling a straight
/// chord through it. Fail closed on another level or missing support.
pub(crate) fn ramp_profile(
    phys: &mut PhysState,
    from: [f32; 3],
    to: [f32; 3],
    (radius, height): (f32, f32),
    excludes: &[u32],
    subs: &[fnv_nav::pathgrid::SubSpaceVolume],
    budget: usize,
) -> Option<RuntimeNavPath> {
    let delta = Vec3::from(to) - Vec3::from(from);
    let span = delta.truncate().length();
    if !(48.0..=MAX_RUNTIME_EXTERIOR_RANGE).contains(&span) || delta.z.abs() < 34. {
        return None;
    }
    let n = (span / 20.).ceil() as usize;
    if n > budget { return None; }
    let filter = navmesh_bake_filter(excludes);
    let mut points = vec![from];
    let mut prev = from;
    let mut length = 0.;
    for i in 1..=n {
        let at = Vec3::from(from) + delta * (i as f32 / n as f32);
        let q = phys.world.queries_no_hitvol();
        let h = crate::steering::sample_walkable_floor(
            &q, at.x, at.y, prev[2] + 34., [delta.x, delta.y], prev[2], &filter,
        )?;
        let next = [at.x, at.y, h.point[2]];
        if h.normal[2] < 0.62 || (next[2] - prev[2]).abs() > 34.
            || !PathGrids::segment_respects_subspaces(subs, prev, next)
            || !crate::steering::capsule_corridor_clear(phys, prev, next, radius, height, excludes)
        {
            return None;
        }
        length += Vec3::from(prev).distance(next.into());
        points.push(next);
        prev = next;
    }
    let snap = (prev[2] - to[2]).abs();
    (snap <= 34.).then_some(RuntimeNavPath {
        points, length, expanded: n, start_snap: 0., goal_snap: snap,
        raw_node_count: n + 1, descents: vec![],
    })
}

#[cfg(test)]
mod keystone_tests;

#[cfg(test)]
mod pinning_tests;

pub(crate) mod bridge;
pub(crate) mod terrain;
pub use terrain::{player_water_policy, water_stride_safe};
pub use bridge::{wade_departure, SwimRecovery, swim_use_path, swim_use_reached, submerged_door, submerged_item, first_hit_door, offset_door, aquatic_goal, aquatic_hint, aquatic_arrival, swimmer_goal, swimming_target, climb_input, climb_leg, load_door_approach, prepare_climb, swim_arrival, swim_control, swim_walk};
#[cfg(test)]
mod t110_tests;

#[cfg(test)]
mod t114_tests;
pub(crate) fn visible_interaction_surface(
    phys: &mut PhysState,
    id: fnv_sim::FormId,
    eye: [f32; 3],
    target_pos: [f32; 3],
    max_distance: f32,
    filter: Filter,
) -> bool {
    use fnv_phys::Owner;
    // A hollow activator can have a pivot in empty space below its
    // visible surface. Only accept a first hit on the requested reference.
    for z in [0., 8., 16., -8., -16.] {
        let delta = Vec3::from(target_pos) + Vec3::Z * z - Vec3::from(eye);
        let len = delta.length();
        if len > 1.0 && phys.ray(
            eye,
            (delta / len).to_array(),
            (len + 16.).min(max_distance),
            filter.clone(),
        ).is_some_and(|hit| matches!(hit.owner, Owner::Ref { form_id, .. } if form_id == id.0)) {
            return true;
        }
    }
    false
}

/// A solid interaction target can have its origin inside its own collider.
/// Return a supported, visible endpoint, never a shortcut to that endpoint.
/// Callers must still route to it and recheck reach at the original target.
pub fn interaction_approach(
    phys: &mut PhysState,
    grid: &PathGrids,
    from: Place,
    goal: Place,
    target: fnv_sim::FormId,
    reach: f32,
) -> Option<Place> {
    if from.space != goal.space
        || !reach.is_finite()
        || reach < 32.
        || !bridge::loaded(phys, goal.space, goal.pos)
        || !phys.ready_at(goal.pos)
        || !phys.ready_at(from.pos)
        || !grid.same_subspace_places(from, goal)
    {
        return None;
    }
    let to = goal.pos;
    let hit = crate::locomotion::ground_feet(phys, to, 16., 32., [0.; 2], &[])?;
    if !matches!(hit.owner, fnv_phys::Owner::Ref{form_id,..} if form_id==target.0) {
        return None;
    }
    // The interaction origin can be as high as the standing player.
    // Its height is not a step or drop allowance.
    let towards = (Vec3::from(from.pos) - Vec3::from(to))
        .truncate()
        .normalize_or(Vec2::X);
    for offset in [48_f32, 72., 96.] {
        if offset > reach {
            continue;
        }
        for turn in [0, 1, -1, 2, -2, 3, -3, 4, -4, 5, -5, 6] {
            let dir = Vec2::from_angle(turn as f32 * std::f32::consts::FRAC_PI_6).rotate(towards);
            let at = [to[0] + dir.x * offset, to[1] + dir.y * offset, to[2]];
            if !phys.ready_at(at) {
                continue;
            }
            let Some(floor) = crate::locomotion::ground_feet(phys, at, 16., 128., [0.; 2], &[])
            else {
                continue;
            };
            let stand = Place {
                space: goal.space,
                pos: floor.point,
            };
            if floor.normal[2] >= 0.62
                && (floor.point[2] - to[2]).abs() <= 128.
                && !matches!(floor.owner,fnv_phys::Owner::Ref{form_id,..} if form_id==target.0)
                && grid.same_subspace_places(stand, goal)
                && crate::steering::landing_clear(phys, stand.pos, 22., 128., &[])
                && crate::steering::interaction_clear(phys, stand.pos, to, Some(target))
            {
                let eye = (Vec3::from(stand.pos) + Vec3::Z * nvf_play::player::EYE_HEIGHT).to_array();
                let mut filter = Filter { no_actors: true, ..default() };
                filter.exclude_layers.insert(fnv_phys::layers::TRIGGER);
                if visible_interaction_surface(phys, target, eye, to, 180., filter) {
                    return Some(stand);
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod t115_tests;

#[cfg(test)]
mod t121_tests;
#[cfg(test)]
mod t128_tests;
#[cfg(test)]
mod t141a_tests;

/// The centre ray may disappear at a tread seam while the capsule's
/// footprint still has support. Verify one stride with a copy of the
/// live controller, requiring progress, a supported landing and no jump.
pub(crate) fn tread_stride(
    phys: &mut PhysState,
    feet: [f32; 3],
    heading: f32,
    to: [f32; 3],
    subs: &[fnv_nav::pathgrid::SubSpaceVolume],
) -> bool {
    if !matches!(phys.space, nvf_play::phys::cells::Space::Interior(_)) {
        return false;
    }
    let Some(mut c) = phys.player.clone() else {
        return false;
    };
    if !c.grounded || c.swimming || c.feet != feet {
        return false;
    }
    let p = c.params;
    let delta = Vec3::from(to) - Vec3::from(feet);
    let (sin, cos) = heading.sin_cos();
    let dir = Vec2::new(sin, cos);
    if delta.truncate().normalize_or_zero().dot(dir) < 0.97 {
        return false;
    }
    let mut air = 0;
    for _ in 0..24 {
        let prev = c.feet;
        phys.world.plan_move(
            &mut c,
            fnv_phys::CharacterInput {
                velocity: (dir * 150.).into(),
                ..default()
            },
        );
        if !c.grounded {
            air += 1;
        }
        if air > 12
            || (c.feet[2] - feet[2]).abs() > p.stair_step_height
            || !PathGrids::segment_respects_subspaces(subs, prev, c.feet)
        {
            return false;
        }
        let moved = (Vec3::from(c.feet) - Vec3::from(feet)).truncate().dot(dir);
        if moved >= p.radius * 1.1
            && c.grounded
            && phys
                .ground_below(c.feet, p.step_height, p.step_height * 2.)
                .is_some_and(|h| h.normal[2] >= p.max_slope_deg.to_radians().cos())
        {
            return true;
        }
    }
    false
}

/// Preview a short lateral approach followed by walking along the rim.
/// A wall can guide the capsule while its centre ray misses the floor.
/// Only supply the first input. Never change the live pose or bypass collision.
fn ledge_direction(
    phys: &mut PhysState,
    target: [f32; 3],
    subs: &[fnv_nav::pathgrid::SubSpaceVolume],
) -> Option<Vec2> {
    let origin = phys.player.clone()?;
    let p = origin.params;
    let start = Vec3::from(origin.feet);
    let delta = (Vec3::from(target) - start).truncate();
    let forward = delta.try_normalize()?;
    let r = p.radius;
    let reach = delta.length().min(10. * r);
    if reach < r * 2. {
        return None;
    }
    let floor = |phys: &mut PhysState, at| {
        phys.ground_below(at, p.skin * 2., p.stair_step_height)
            .is_some_and(|h| h.normal[2] >= p.max_slope_deg.to_radians().cos())
    };
    if floor(phys, (start + (forward * r).extend(0.)).into()) {
        return None;
    }
    let speed = nvf_play::player::MoveSpeeds::OBSERVED.run;
    let tangent = forward.perp();
    // Bound the search to a few strides. A rounded foot briefly loses
    // contact on irregular edges. Reject sustained air, large drops and
    // any path that cannot regain walkable support near the forward goal.
    for side_steps in [0, 2, 4, 6, 8, 12] {
        for bias in [0.125, -0.125, 0.25, -0.25, 0.5, -0.5] {
            let along = (forward + tangent * bias).normalize();
            let across = (tangent * bias.signum() - forward * 0.25).normalize();
            let mut trial = origin.clone();
            let mut air = 0;
            for i in 0..64 {
                let dir = if i < side_steps { across } else { along };
                let prev = trial.feet;
                phys.world.plan_move(&mut trial, fnv_phys::CharacterInput {
                    velocity: (dir * speed).into(),
                    ..default()
                });
                let moved = Vec3::from(trial.feet) - start;
                air = if trial.grounded { 0 } else { air + 1 };
                if air > 4 || trial.swimming || moved.z.abs() > p.stair_step_height
                    || !PathGrids::segment_respects_subspaces(subs, prev, trial.feet)
                    || prev == trial.feet
                {
                    break;
                }
                if trial.grounded && moved.truncate().dot(forward) >= reach - r
                    && (delta - moved.truncate()).length() < delta.length() - r
                    && floor(phys, trial.feet)
                {
                    return Some(if side_steps > 0 { across } else { along });
                }
            }
        }
    }
    None
}

/// A single center ray at an edge may see a steep face even though the
/// character can walk along it. Probe real steps without moving the player.
/// Require continuous footing and progress toward the same waypoint.
pub(crate) fn recover_departure(
    phys: &mut PhysState,
    heading: f32,
    intent: &mut nvf_play::player::MoveIntent,
    target: [f32; 3],
    subs: &[fnv_nav::pathgrid::SubSpaceVolume],
) {
    use nvf_play::player::{velocity, MoveSpeeds};
    let Some(player) = phys.player.as_ref() else {
        return;
    };
    if !player.grounded || player.swimming {
        return;
    }
    let feet = player.feet;
    let params = player.params;
    let delta = (Vec3::from(target) - Vec3::from(feet)).truncate();
    if delta.length() <= params.radius {
        return;
    }
    let Some(forward) = delta.try_normalize() else {
        return;
    };
    let (s, c) = heading.sin_cos();
    let view = Vec2::new(s, c);
    let input = |mi: &nvf_play::player::MoveIntent| fnv_phys::CharacterInput {
        velocity: velocity(mi, heading, MoveSpeeds::OBSERVED),
        view: Some(view.into()),
        ..default()
    };
    // When whisker steering turns across the route it can alternate
    // between opposite tangents without gaining ground on the waypoint.
    if intent.forward != 0. && view.dot(forward) > 0.5 {
        // Don't steer a moving player or override ordinary unobstructed starts.
        if player.velocity[0].hypot(player.velocity[1]) > 1. {
            return;
        }
        let mut probe = player.clone();
        phys.world.plan_move(&mut probe, input(intent));
        if (Vec3::from(probe.feet) - Vec3::from(feet))
            .truncate()
            .length()
            > params.skin
        {
            return;
        }
    }
    let origin = player.clone();
    // A short fan can choose the wrong side of an opening: the first
    // stride is supported but the next one runs out of floor.
    if intent.forward == 0.
        && matches!(phys.space, nvf_play::phys::cells::Space::Interior(_))
        && (feet[2] - target[2]).abs() <= params.stair_step_height
    {
        if let Some(dir) = ledge_direction(phys, target, subs) {
            intent.forward = dir.dot(view);
            intent.right = dir.dot(Vec2::new(c, -s));
            return;
        }
    }
    for degrees in [0.0f32, 30., -30., 60., -60., 85., -85.] {
        let dir = Vec2::from_angle(degrees.to_radians()).rotate(forward);
        let candidate = nvf_play::player::MoveIntent {
            forward: dir.dot(view),
            right: dir.dot(Vec2::new(c, -s)),
            ..*intent
        };
        let action = input(&candidate);
        let mut trial = origin.clone();
        for _ in 0..12 {
            let prev = trial.feet;
            phys.world.plan_move(&mut trial, action);
            let moved = (Vec3::from(trial.feet) - Vec3::from(feet)).truncate();
            if !trial.grounded
                || trial.swimming
                || (trial.feet[2] - feet[2]).abs() > params.step_height
                || !PathGrids::segment_respects_subspaces(subs, prev, trial.feet)
                || (Vec3::from(trial.feet) - Vec3::from(prev))
                    .truncate()
                    .length_squared()
                    < 0.0001
            {
                break;
            }
            if moved.length() >= params.radius
                && (delta - moved).length() + params.skin < delta.length()
                && phys
                    .ground_below(trial.feet, params.skin, params.step_height)
                    .is_some_and(|h| h.normal[2] >= params.max_slope_deg.to_radians().cos())
            {
                *intent = candidate;
                return;
            }
        }
    }
}

/// A floor ray cast from the feet stops reaching a low step at the
/// apex of a jump. Check the actual arc through touchdown instead.
/// Never change the vertical impulse or accept a blind descent.
pub(crate) fn supported_arc(
    phys: &mut PhysState,
    feet: [f32; 3],
    heading: f32,
    input: (f32, f32),
    jump: bool,
    subs: &[fnv_nav::pathgrid::SubSpaceVolume],
) -> bool {
    let Some(mut c) = phys.player.clone() else {
        return false;
    };
    if c.swimming
        || c.feet != feet
        || (if c.grounded {
            !jump
        } else {
            c.get_velocity()[2] <= 0.
        })
    {
        return false;
    }
    let p = c.params;
    let (s, t) = heading.sin_cos();
    let dir = Vec2::new(input.0 * s + input.1 * t, input.0 * t - input.1 * s).normalize_or_zero();
    let initial = c.feet;
    let first = phys.ground_below(feet, p.skin, p.jump_height + p.stair_step_height * 2.);
    let Some(base) = first else {
        return false;
    };
    let mut floor = base.point[2];
    let limit = p.stair_step_height + p.skin;
    for i in 0..72 {
        let prev = c.feet;
        phys.world.plan_move(
            &mut c,
            fnv_phys::CharacterInput {
                velocity: (dir * nvf_play::player::MoveSpeeds::OBSERVED.run).into(),
                jump: jump && i == 0,
                ..default()
            },
        );
        if !PathGrids::segment_respects_subspaces(subs, prev, c.feet) || c.swimming {
            return false;
        }
        let at = [c.feet[0], c.feet[1], floor];
        let Some(h) = phys.ground_below(at, limit, limit * 2.) else {
            return false;
        };
        floor = h.point[2];
        if floor < base.point[2] - limit * 2. || floor > base.point[2] + p.jump_height + limit {
            return false;
        }
        if c.grounded {
            return (Vec3::from(c.feet) - Vec3::from(initial))
                .truncate()
                .dot(dir)
                > p.skin
                && (c.feet[2] - floor).abs() <= p.step_height
                && h.normal[2] >= p.max_slope_deg.to_radians().cos();
        }
    }
    false
}

/// A rounded foot may stand on a raised edge while its centre is
/// already above the lower floor. Verify a slow departure to that
/// floor, without relying on the supporting collider's identity.
pub(crate) fn supported_lip(
    phys: &mut PhysState,
    feet: [f32; 3],
    heading: f32,
    subs: &[fnv_nav::pathgrid::SubSpaceVolume],
) -> bool {
    let Some(mut c) = phys.player.clone() else {
        return false;
    };
    if c.feet != feet || !c.grounded || c.swimming {
        return false;
    }
    let p = c.params;
    let (x, y) = heading.sin_cos();
    let dir = Vec2::new(x, y);

    let down = 2. * p.stair_step_height + p.step_height;
    let Some(base) = phys.ground_below(feet, p.skin, down) else {
        return false;
    };
    let mut floor = base.point[2];
    let mut landing = 0.;
    let velocity = dir * nvf_play::player::MoveSpeeds::OBSERVED.walk;
    for _ in 0..72 {
        let prev = c.feet;
        phys.world.plan_move(
            &mut c,
            fnv_phys::CharacterInput {
                velocity: velocity.into(),
                ..default()
            },
        );
        if c.swimming
            || (feet[2] - c.feet[2]).abs() > down
            || !PathGrids::segment_respects_subspaces(subs, prev, c.feet)
        {
            return false;
        }
        let Some(h) = phys.ground_below([c.feet[0], c.feet[1], feet[2]], p.skin, down) else {
            return false;
        };
        if (h.point[2] - floor).abs() > p.step_height || h.normal[2] <= 0. {
            return false;
        }
        floor = h.point[2];
        if h.normal[2] >= p.max_slope_deg.to_radians().cos()
            && feet[2] - floor > p.stair_step_height
        {
            landing += (Vec3::from(c.feet) - Vec3::from(prev)).truncate().dot(dir);
        } else {
            landing = 0.;
        }
        if landing >= p.radius
            && c.grounded
            && (c.feet[2] - floor).abs() < p.step_height
            && (Vec3::from(c.feet) - Vec3::from(feet)).truncate().dot(dir) > p.radius * 1.5
        {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod w2_bug9_tests {
    use super::*;

    #[test]
    fn w2_bug9_exterior_tile_ring_and_shared_frame_budget() {
        assert_eq!(MAX_EXTERIOR_TILES, 81);
        let mut cache = OblivionRuntimeNavCache::default();
        {
            let mut g1 = cache.scoped_frame_bake_budget_for_frame(42, 2.0);
            if let Some((_, ref mut baked)) = g1.frame_bake_budget {
                *baked = 1;
            }
        }
        // Re-entering the same frame preserves baked_this_frame without resetting mid-frame.
        {
            let g2 = cache.scoped_frame_bake_budget_for_frame(42, 2.0);
            assert_eq!(g2.baked_this_frame(), 1);
        }
        // Advancing to the next frame resets baked_this_frame cleanly.
        {
            let g3 = cache.scoped_frame_bake_budget_for_frame(43, 2.0);
            assert_eq!(g3.baked_this_frame(), 0);
        }
    }
}
