//! Cell-local and multi-tile 2.5D Runtime NavMesh builder, Chamfer distance-field
//! clearance & agent-radius erosion, door-neutral portal tagging, incremental region
//! re-baker, A* pathfinder, and line-of-sight string-pulling smoother.
//!
//! Designed primarily for Native Oblivion (`T204` / `B86`) where authored `PGRD` graphs
//! can be sparse, disconnected, or missing in interiors/exteriors, while remaining
//! completely headless, deterministic, and independent of Bevy.

use crate::path::{Leg, Path, PathError};
use crate::Space;
use serde::{Deserialize, Serialize};
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, HashSet};

/// Hard ceiling on single-step vertical climb (`30.0u`), aligned strictly below
/// `fnv_phys::character::CharacterParams::stair_step_height` (`34.0u`) so no
/// navmesh edge ever climbs onto waist-high tables, counters, beds, or crates
/// (`38..54u`) while cleanly traversing `42°–51°` staircases at `20–24u` spacing [design].
pub const HARD_MAX_STEP_UP: f32 = 30.0;

/// Selectable navigation backend for Native Oblivion NPCs and Quest Pilot.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum OblivionNavMode {
    /// Faithful 2006 Oblivion `PGRD` waypoint routing (safe default & comparison baseline).
    #[default]
    ClassicPgrd,
    /// `PGRD` macro-routing + live physics obstacle avoidance, LOS string-pulling,
    /// and off-grid physics bridging.
    Hybrid,
    /// Cell-local 2.5D walkable NavMesh baked directly from live collision geometry,
    /// bridged across load doors via portal connectivity.
    RuntimeNavMesh,
}

impl OblivionNavMode {
    pub const ALL: [Self; 3] = [Self::ClassicPgrd, Self::Hybrid, Self::RuntimeNavMesh];

    /// CLI / env / INI canonical token (`classic`, `hybrid`, `navmesh`).
    pub const fn cli_name(self) -> &'static str {
        match self {
            Self::ClassicPgrd => "classic",
            Self::Hybrid => "hybrid",
            Self::RuntimeNavMesh => "navmesh",
        }
    }

    /// Telemetry route-source tag emitted in navigation logs.
    pub const fn source_tag(self) -> &'static str {
        match self {
            Self::ClassicPgrd => "classic_pgrd",
            Self::Hybrid => "hybrid",
            Self::RuntimeNavMesh => "runtime_navmesh",
        }
    }

    /// Human-readable label shown in `TES4F Features & Tweaks`.
    pub const fn label(self) -> &'static str {
        match self {
            Self::ClassicPgrd => "Classic PGRD",
            Self::Hybrid => "Hybrid (PGRD + Physics)",
            Self::RuntimeNavMesh => "Runtime NavMesh",
        }
    }

    /// Compact u8 encoding for lock-free atomic storage.
    pub const fn to_u8(self) -> u8 {
        match self {
            Self::ClassicPgrd => 0,
            Self::Hybrid => 1,
            Self::RuntimeNavMesh => 2,
        }
    }

    /// Decode from u8 encoding (unknown values default to [`Self::ClassicPgrd`]).
    pub const fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Hybrid,
            2 => Self::RuntimeNavMesh,
            _ => Self::ClassicPgrd,
        }
    }

    /// Parse from CLI flag, environment variable, or INI string (case-insensitive).
    pub fn parse_str(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "classic" | "classic_pgrd" | "classic-pgrd" | "pgrd" | "0" => Some(Self::ClassicPgrd),
            "hybrid" | "hybrid_pgrd" | "hybrid-pgrd" | "1" => Some(Self::Hybrid),
            "navmesh" | "runtime_navmesh" | "runtime-navmesh" | "runtime" | "2" => {
                Some(Self::RuntimeNavMesh)
            }
            _ => None,
        }
    }

    /// Cycle through all three modes by `delta` (`+1` next, `-1` previous).
    pub fn step(self, delta: i32) -> Self {
        let idx = Self::ALL.iter().position(|&m| m == self).unwrap_or(0) as i32;
        Self::ALL[(idx + delta).rem_euclid(Self::ALL.len() as i32) as usize]
    }
}

/// One vertical surface hit returned by a column sampler (e.g. Rapier `ray_all`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SurfaceHit {
    /// World-space Z coordinate of the hit surface (game units).
    pub z: f32,
    /// Upward Z component of the hit normal (`>= min_walkable_normal_z` => walkable floor).
    pub normal_z: f32,
    /// Whether this surface acts as a solid headroom/ceiling blocker for spans beneath it.
    pub solid: bool,
}

impl SurfaceHit {
    pub const fn new(z: f32, normal_z: f32) -> Self {
        Self {
            z,
            normal_z,
            solid: true,
        }
    }
}

/// Local swinging/sliding door portal volume tagged onto a door-neutral
/// [`RuntimeNavMesh`] / [`TiledRuntimeNavMesh`] so multiple actors with different
/// keys/permissions share ONE baked mesh without cache poisoning or rebaking when
/// doors open or close [design].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DoorPortalVolume {
    pub door_ref: u32,
    pub pos: [f32; 3],
    /// Horizontal portal radius around `pos` (typically `48..72u`).
    pub radius: f32,
    /// Vertical half-extent around `pos[2]` (typically `96..128u`).
    pub half_height: f32,
}

impl DoorPortalVolume {
    /// Returns `true` when the 3D segment `[a, b]` intersects this door's portal cylinder.
    pub fn intersects_segment(&self, a: [f32; 3], b: [f32; 3]) -> bool {
        if !self.radius.is_finite() || self.radius <= 0.0 || !self.half_height.is_finite() {
            return false;
        }
        let z_lo = a[2].min(b[2]);
        let z_hi = a[2].max(b[2]);
        if z_hi < self.pos[2] - self.half_height || z_lo > self.pos[2] + self.half_height {
            return false;
        }
        let abx = b[0] - a[0];
        let aby = b[1] - a[1];
        let len_sq = abx * abx + aby * aby;
        let t = if len_sq > 1e-6 {
            (((self.pos[0] - a[0]) * abx + (self.pos[1] - a[1]) * aby) / len_sq).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let cx = a[0] + abx * t;
        let cy = a[1] + aby * t;
        let dx = cx - self.pos[0];
        let dy = cy - self.pos[1];
        dx * dx + dy * dy <= self.radius * self.radius
    }
}

/// Parameters controlling 2.5D runtime NavMesh baking and path queries.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BakeConfig {
    /// Horizontal sample spacing in game units (default `24.0`, placing 3 full columns
    /// across a `72u` doorway and cleanly sampling `42°` staircases within `30u` step-up).
    pub cell_size: f32,
    /// Maximum upward step height between neighboring spans (game units, default `30.0`,
    /// hard-clamped to [`HARD_MAX_STEP_UP`] so tables/counters are never climbed).
    pub max_step_up: f32,
    /// Maximum downward drop height between neighboring spans (game units, default `64.0`).
    pub max_drop_down: f32,
    /// Minimum clear vertical headroom above a walkable surface (game units, default `96.0`).
    pub min_headroom: f32,
    /// Minimum upward normal Z for a surface to be walkable (default `0.62`, ~51.7°).
    pub min_walkable_normal_z: f32,
    /// Vertical tolerance within which coplanar walkable hits in one column are merged.
    pub merge_z_eps: f32,
    /// Vertical tolerance under which a non-walkable bevel/curb directly above a floor is
    /// ignored instead of treated as a low ceiling.
    pub floor_bevel_eps: f32,
    /// Hard cap on sampled columns per single-grid bake (use [`TiledRuntimeNavMesh`] for
    /// large interiors/exteriors so `cell_size` never expands).
    pub max_columns: usize,
    /// Primary horizontal snap radius when locating start/goal spans.
    pub snap_radius_horiz: f32,
    /// Preferred vertical snap band so multi-story actors snap to their own floor.
    pub snap_radius_vert: f32,
    /// Extended horizontal snap fallback when a point sits slightly outside sampled bounds.
    pub fallback_snap_radius_horiz: f32,
    /// Agent capsule radius in game units (default `22.0`, human character width) used for
    /// boundary erosion reach and corridor-centering clearance penalties.
    pub agent_radius: f32,
    /// Traversal cost multiplier for boundary spans (`clearance_units < cell_size`) so
    /// actors naturally walk down corridor and doorway centers [design].
    pub wall_hug_penalty: f32,
    /// Traversal cost multiplier for near-wall spans (`cell_size <= clearance_units < 2 * agent_radius`)
    /// providing a smooth centering gradient away from furniture and walls [design].
    pub medium_clearance_penalty: f32,
}

impl Default for BakeConfig {
    fn default() -> Self {
        Self {
            cell_size: 24.0,
            max_step_up: HARD_MAX_STEP_UP,
            max_drop_down: 64.0,
            min_headroom: 96.0,
            min_walkable_normal_z: 0.62,
            merge_z_eps: 16.0,
            floor_bevel_eps: 8.0,
            max_columns: 8192,
            snap_radius_horiz: 384.0,
            snap_radius_vert: 112.0,
            fallback_snap_radius_horiz: 768.0,
            agent_radius: 22.0,
            wall_hug_penalty: 2.2,
            medium_clearance_penalty: 1.35,
        }
    }
}

/// One walkable 2.5D span node in a [`RuntimeNavMesh`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NavSpanNode {
    pub gx: i32,
    pub gy: i32,
    pub pos: [f32; 3],
    /// `0` = adjacent to a wall/void; `1` = away from immediate boundary (`clearance_units >= cell_size`).
    pub clearance: u8,
    /// 2.5D Chamfer distance in game units to the nearest missing/wall boundary (`0` on boundary).
    pub clearance_units: u16,
    pub enabled: bool,
}

/// One directed walkable transition between spans in a [`RuntimeNavMesh`].
#[derive(Clone, Debug, PartialEq)]
pub struct NavSpanEdge {
    pub to: usize,
    pub cost: f32,
    /// Sorted, deduplicated list of local `DOOR` reference FormIDs whose doorway volumes
    /// this edge crosses (empty for non-door edges). ALL crossing doors must be passable
    /// for the caller at query time (order-independent, zero cache poisoning) [design].
    pub door_refs: Vec<u32>,
}

/// Result of a single-space [`RuntimeNavMesh::find_path`] or [`TiledRuntimeNavMesh::find_path`] query.
#[derive(Clone, Debug, PartialEq)]
pub struct RuntimeNavPath {
    pub points: Vec<[f32; 3]>,
    pub length: f32,
    pub expanded: usize,
    pub start_snap: f32,
    pub goal_snap: f32,
    pub raw_node_count: usize,
    /// Directed transitions explicitly admitted by this query. Both
    /// endpoints are retained in points so walkers can execute them.
    pub descents: Vec<([f32; 3], [f32; 3])>,
}

/// Cached, deterministic 2.5D multi-level walkable navigation mesh for a single [`Space`]
/// or tile within a [`TiledRuntimeNavMesh`].
#[derive(Clone, Debug)]
pub struct RuntimeNavMesh {
    space: Space,
    config: BakeConfig,
    origin_x: f32,
    origin_y: f32,
    width: i32,
    height: i32,
    z_min: f32,
    z_max: f32,
    columns: Vec<Vec<usize>>,
    nodes: Vec<NavSpanNode>,
    edges: Vec<Vec<NavSpanEdge>>,
    door_volumes: Vec<DoorPortalVolume>,
}

/// Incremental equivalent of the door-neutral single-grid bake. A caller
/// must discard the job when the sampled geometry or traversal policy changes.
/// No partially connected mesh can be queried.
pub struct SurfaceBake {
    mesh: RuntimeNavMesh,
    column: usize,
    link: usize,
    erosion: Option<Vec<bool>>,
    span: usize,
}

impl SurfaceBake {
    /// Spend at most budget units (one column, outgoing span or erosion test).
    /// Reuse the exact link construction, clearance and boundary checks of a full bake.
    pub fn advance(
        &mut self,
        budget: &mut usize,
        mut sample: impl FnMut(f32, f32, f32, f32) -> Vec<SurfaceHit>,
        mut clear: impl FnMut([f32; 3], [f32; 3]) -> bool,
        mut fits: impl FnMut([f32; 3]) -> bool,
    ) -> bool {
        let m = &mut self.mesh;
        while self.column < m.columns.len() {
            if *budget == 0 {
                return false;
            }
            *budget -= 1;
            let x = self.column as i32 % m.width;
            let y = self.column as i32 / m.width;
            let (wx, wy) = (m.col_center_x(x), m.col_center_y(y));
            m.populate_column(x, y, wx, wy, sample(wx, wy, m.z_min, m.z_max));
            self.column += 1;
        }
        while self.link < m.nodes.len() {
            if *budget == 0 {
                return false;
            }
            *budget -= 1;
            let u = self.link;
            let (clearance, edges) = m.span_links(u, &mut clear);
            m.nodes[u].clearance = clearance;
            m.edges[u] = edges;
            self.link += 1;
        }
        let eroded = self.erosion.get_or_insert_with(|| {
            m.compute_chamfer_clearance(None);
            vec![false; m.nodes.len()]
        });
        let band = (m.config.agent_radius + m.config.cell_size).ceil() as u16;
        while self.span < m.nodes.len() {
            if *budget == 0 {
                return false;
            }
            *budget -= 1;
            let u = self.span;
            let n = &m.nodes[u];
            eroded[u] = n.enabled && n.clearance_units <= band && !fits(n.pos);
            self.span += 1;
        }
        true
    }

    pub fn finish(mut self) -> Option<RuntimeNavMesh> {
        let eroded = self.erosion?;
        if self.span != self.mesh.nodes.len() {
            return None;
        }
        if eroded.iter().any(|&v| v) {
            self.mesh.apply_eroded_spans(&eroded);
        }
        self.mesh.compute_chamfer_clearance(None);
        Some(self.mesh)
    }
}

fn canonicalize_doors(doors: &[DoorPortalVolume]) -> Vec<DoorPortalVolume> {
    let mut out = doors.to_vec();
    out.sort_by_key(|d| d.door_ref);
    out.dedup_by_key(|d| d.door_ref);
    out
}

fn intersecting_doors(doors: &[DoorPortalVolume], a: [f32; 3], b: [f32; 3]) -> Vec<u32> {
    let mut out: Vec<u32> = doors
        .iter()
        .filter(|d| d.intersects_segment(a, b))
        .map(|d| d.door_ref)
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

fn segment_doors_passable(
    doors: &[DoorPortalVolume],
    a: [f32; 3],
    b: [f32; 3],
    door_passable: &impl Fn(u32) -> bool,
) -> bool {
    doors
        .iter()
        .filter(|d| d.intersects_segment(a, b))
        .all(|d| door_passable(d.door_ref))
}

#[inline]
fn dist3(a: [f32; 3], b: [f32; 3]) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1]).hypot(a[2] - b[2])
}

#[inline]
fn hdist(a: [f32; 3], b: [f32; 3]) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

fn sanitize_config(mut config: BakeConfig) -> BakeConfig {
    config.cell_size = config.cell_size.max(8.0);
    config.max_step_up = config.max_step_up.clamp(1.0, HARD_MAX_STEP_UP);
    config.max_drop_down = config.max_drop_down.max(1.0);
    config.max_columns = config.max_columns.max(16);
    config.agent_radius = config.agent_radius.max(4.0);
    config.wall_hug_penalty = config.wall_hug_penalty.max(1.0);
    config.medium_clearance_penalty = config.medium_clearance_penalty.max(1.0);
    config
}

impl RuntimeNavMesh {
    /// Bake a deterministic 2.5D walkable NavMesh over `[min_bounds, max_bounds]` by
    /// querying `sample_column(wx, wy, z_min, z_max)` for each grid column.
    pub fn bake(
        space: Space,
        min_bounds: [f32; 3],
        max_bounds: [f32; 3],
        config: BakeConfig,
        sample_column: impl FnMut(f32, f32, f32, f32) -> Vec<SurfaceHit>,
    ) -> Self {
        Self::bake_with_edges(space, min_bounds, max_bounds, config, sample_column, |_, _| true)
    }

    /// Like [`Self::bake`], also consulting `edge_clear(u_pos, v_pos)` when linking
    /// neighboring spans so thin walls, closed secret doors, and railings narrower than
    /// `cell_size` are never stepped through.
    pub fn bake_with_edges(
        space: Space,
        min_bounds: [f32; 3],
        max_bounds: [f32; 3],
        config: BakeConfig,
        sample_column: impl FnMut(f32, f32, f32, f32) -> Vec<SurfaceHit>,
        edge_clear: impl FnMut([f32; 3], [f32; 3]) -> bool,
    ) -> Self {
        Self::bake_with_clearance_and_doors(
            space,
            min_bounds,
            max_bounds,
            config,
            sample_column,
            edge_clear,
            |_| true,
            &[],
        )
    }

    /// Full door-neutral NavMesh bake with exact boundary capsule erosion (`span_clear`),
    /// 2.5D Chamfer distance-field clearance, and local door-portal edge tagging (`doors`).
    ///
    /// - `span_clear(pos)` is evaluated on boundary / near-obstacle spans (within
    ///   `agent_radius` of a wall, table, pillar, or blocked edge) to erode spans where
    ///   the actor capsule cannot fit — eroding `< 38u` furniture gaps shut while
    ///   keeping `72u` doorways cleanly passable!
    /// - `doors` tags crossing edges with [`NavSpanEdge::door_ref`] so one baked mesh
    ///   serves actors with different keys/permissions via [`Self::find_path_with_policy`].
    /// - `max_step_up` is strictly clamped to [`HARD_MAX_STEP_UP`] (`30.0u`) and NEVER
    ///   inflated regardless of room bounds!
    #[allow(clippy::too_many_arguments)]
    pub fn bake_with_clearance_and_doors(
        space: Space,
        min_bounds: [f32; 3],
        max_bounds: [f32; 3],
        config: BakeConfig,
        mut sample_column: impl FnMut(f32, f32, f32, f32) -> Vec<SurfaceHit>,
        mut edge_clear: impl FnMut([f32; 3], [f32; 3]) -> bool,
        mut span_clear: impl FnMut([f32; 3]) -> bool,
        doors: &[DoorPortalVolume],
    ) -> Self {
        let mesh = Self::start_surface_bake(space, min_bounds, max_bounds, config).mesh;
        Self::populate_grid(mesh, &mut sample_column, &mut edge_clear, &mut span_clear, doors)
    }

    pub fn start_surface_bake(
        space: Space,
        min_bounds: [f32; 3],
        max_bounds: [f32; 3],
        config: BakeConfig,
    ) -> SurfaceBake {
        let mut config = sanitize_config(config);

        let min_x = min_bounds[0].min(max_bounds[0]);
        let max_x = min_bounds[0].max(max_bounds[0]);
        let min_y = min_bounds[1].min(max_bounds[1]);
        let max_y = min_bounds[1].max(max_bounds[1]);
        let z_min = min_bounds[2].min(max_bounds[2]) - 64.0;
        let z_max = min_bounds[2].max(max_bounds[2]) + 256.0;

        let span_x = (max_x - min_x).max(config.cell_size);
        let span_y = (max_y - min_y).max(config.cell_size);
        let est_cols = ((span_x / config.cell_size).ceil() as usize + 1)
            .saturating_mul((span_y / config.cell_size).ceil() as usize + 1);
        if est_cols > config.max_columns {
            // Single-grid fallback caps columns gently, but NEVER inflates `max_step_up`
            // above `HARD_MAX_STEP_UP` (use `TiledRuntimeNavMesh` for fixed-resolution large spaces).
            let scale = (est_cols as f32 / config.max_columns as f32).sqrt();
            config.cell_size = (config.cell_size * scale).ceil().max(config.cell_size);
        }

        let origin_x = (min_x / config.cell_size).floor() * config.cell_size;
        let origin_y = (min_y / config.cell_size).floor() * config.cell_size;
        let width = (((max_x - origin_x) / config.cell_size).ceil() as i32 + 1).max(1);
        let height = (((max_y - origin_y) / config.cell_size).ceil() as i32 + 1).max(1);

        SurfaceBake {
            mesh: Self::empty_grid(
                space, origin_x, origin_y, width, height, z_min, z_max, config,
            ),
            column: 0,
            link: 0,
            erosion: None,
            span: 0,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn empty_grid(
        space: Space,
        origin_x: f32,
        origin_y: f32,
        width: i32,
        height: i32,
        z_min: f32,
        z_max: f32,
        config: BakeConfig,
    ) -> Self {
        let config = sanitize_config(config);
        let width = width.max(1);
        let height = height.max(1);
        let total_cols = (width as usize).saturating_mul(height as usize);

        Self {
            space,
            config,
            origin_x,
            origin_y,
            width,
            height,
            z_min,
            z_max,
            columns: vec![Vec::new(); total_cols],
            nodes: Vec::with_capacity(total_cols),
            edges: Vec::with_capacity(total_cols),
            door_volumes: Vec::new(),
        }
    }

    /// Bakes an exact fixed-origin, fixed-dimension grid with ZERO `cell_size` or
    /// `max_step_up` inflation (used directly by [`TiledRuntimeNavMesh`] tiles).
    #[allow(clippy::too_many_arguments)]
    fn bake_exact_grid(
        space: Space,
        origin_x: f32,
        origin_y: f32,
        width: i32,
        height: i32,
        z_min: f32,
        z_max: f32,
        config: BakeConfig,
        sample_column: &mut impl FnMut(f32, f32, f32, f32) -> Vec<SurfaceHit>,
        edge_clear: &mut impl FnMut([f32; 3], [f32; 3]) -> bool,
        span_clear: &mut impl FnMut([f32; 3]) -> bool,
        doors: &[DoorPortalVolume],
    ) -> Self {
        let mesh = Self::empty_grid(space, origin_x, origin_y, width, height, z_min, z_max, config);
        Self::populate_grid(mesh, sample_column, edge_clear, span_clear, doors)
    }

    fn populate_grid(
        mut mesh: Self,
        sample_column: &mut impl FnMut(f32, f32, f32, f32) -> Vec<SurfaceHit>,
        edge_clear: &mut impl FnMut([f32; 3], [f32; 3]) -> bool,
        span_clear: &mut impl FnMut([f32; 3]) -> bool,
        doors: &[DoorPortalVolume],
    ) -> Self {
        let (z_min, z_max) = (mesh.z_min, mesh.z_max);
        let (width, height) = (mesh.width, mesh.height);
        for gy in 0..height {
            let wy = mesh.col_center_y(gy);
            for gx in 0..width {
                let wx = mesh.col_center_x(gx);
                let hits = sample_column(wx, wy, z_min, z_max);
                mesh.populate_column(gx, gy, wx, wy, hits);
            }
        }

        mesh.rebuild_edges_in_rect(0, 0, width - 1, height - 1, edge_clear);
        mesh.finish_bake(span_clear, doors);
        mesh
    }

    fn finish_bake(&mut self, span_clear: &mut impl FnMut([f32; 3]) -> bool, doors: &[DoorPortalVolume]) {
        self.compute_chamfer_clearance(None);
        self.erode_near_boundaries(span_clear);
        self.compute_chamfer_clearance(None);
        self.tag_door_portals(doors);
    }

    fn finish_bake_parallel(
        &mut self,
        span_clear: &(impl Fn([f32; 3]) -> bool + Sync),
        doors: &[DoorPortalVolume],
    ) {
        self.compute_chamfer_clearance(None);
        self.erode_near_boundaries_parallel(span_clear);
        self.compute_chamfer_clearance(None);
        self.tag_door_portals(doors);
    }

    pub fn space(&self) -> Space {
        self.space
    }

    pub fn config(&self) -> BakeConfig {
        self.config
    }

    pub fn column_count(&self) -> usize {
        self.columns.len()
    }

    pub fn span_count(&self) -> usize {
        self.nodes.iter().filter(|n| n.enabled).count()
    }

    pub fn edge_count(&self) -> usize {
        self.nodes
            .iter()
            .enumerate()
            .filter(|(_, n)| n.enabled)
            .map(|(i, _)| self.edges[i].len())
            .sum()
    }

    pub fn bounds_xy(&self) -> ([f32; 2], [f32; 2]) {
        (
            [self.origin_x, self.origin_y],
            [
                self.origin_x + self.width as f32 * self.config.cell_size,
                self.origin_y + self.height as f32 * self.config.cell_size,
            ],
        )
    }

    /// Returns `true` when world-space `(x, y)` lies within the baked grid rectangle
    /// (with `margin` tolerance).
    pub fn covers_xy(&self, pos: [f32; 3], margin: f32) -> bool {
        let (lo, hi) = self.bounds_xy();
        pos[0] >= lo[0] - margin
            && pos[0] <= hi[0] + margin
            && pos[1] >= lo[1] - margin
            && pos[1] <= hi[1] + margin
    }

    pub fn nodes(&self) -> &[NavSpanNode] {
        &self.nodes
    }

    /// Returns outgoing directed edges for node `idx`.
    pub fn edges_of(&self, idx: usize) -> &[NavSpanEdge] {
        self.edges.get(idx).map_or(&[], Vec::as_slice)
    }

    /// Tags every surviving span edge with ALL intersecting [`DoorPortalVolume`]s
    /// (sorted and deduplicated, independent of input order) and stores the canonical
    /// door volume list for direct-segment and connector policy checks. Returns the
    /// number of directed edges crossing at least one door portal.
    pub fn tag_door_portals(&mut self, doors: &[DoorPortalVolume]) -> usize {
        self.door_volumes = canonicalize_doors(doors);
        let mut tagged = 0usize;
        for u in 0..self.nodes.len() {
            if !self.nodes[u].enabled {
                continue;
            }
            let u_pos = self.nodes[u].pos;
            for edge in &mut self.edges[u] {
                let v_pos = self.nodes[edge.to].pos;
                edge.door_refs = intersecting_doors(&self.door_volumes, u_pos, v_pos);
                if !edge.door_refs.is_empty() {
                    tagged += 1;
                }
            }
        }
        tagged
    }

    #[inline]
    fn col_center_x(&self, gx: i32) -> f32 {
        self.origin_x + (gx as f32 + 0.5) * self.config.cell_size
    }

    #[inline]
    fn col_center_y(&self, gy: i32) -> f32 {
        self.origin_y + (gy as f32 + 0.5) * self.config.cell_size
    }

    #[inline]
    fn world_to_col(&self, x: f32, y: f32) -> (i32, i32) {
        (
            ((x - self.origin_x) / self.config.cell_size).floor() as i32,
            ((y - self.origin_y) / self.config.cell_size).floor() as i32,
        )
    }

    #[inline]
    fn col_index(&self, gx: i32, gy: i32) -> Option<usize> {
        if gx < 0 || gy < 0 || gx >= self.width || gy >= self.height {
            return None;
        }
        Some((gy as usize) * (self.width as usize) + (gx as usize))
    }

    /// Incrementally re-sample and re-link only the columns intersecting `[min_xy, max_xy]`
    /// (for example after a dynamic secret wall toggles collision).
    /// Returns the number of columns re-baked.
    pub fn rebake_region(
        &mut self,
        min_xy: [f32; 2],
        max_xy: [f32; 2],
        sample_column: impl FnMut(f32, f32, f32, f32) -> Vec<SurfaceHit>,
    ) -> usize {
        self.rebake_region_with_edges(min_xy, max_xy, sample_column, |_, _| true)
    }

    /// Like [`Self::rebake_region`], also consulting `edge_clear(u_pos, v_pos)` for thin walls.
    pub fn rebake_region_with_edges(
        &mut self,
        min_xy: [f32; 2],
        max_xy: [f32; 2],
        sample_column: impl FnMut(f32, f32, f32, f32) -> Vec<SurfaceHit>,
        edge_clear: impl FnMut([f32; 3], [f32; 3]) -> bool,
    ) -> usize {
        self.rebake_region_with_clearance_and_doors(
            min_xy,
            max_xy,
            sample_column,
            edge_clear,
            |_| true,
            &[],
        )
    }

    /// Like [`Self::rebake_region_with_edges`], also running boundary capsule erosion
    /// (`span_clear`) and door-portal edge tagging (`doors`).
    pub fn rebake_region_with_clearance_and_doors(
        &mut self,
        min_xy: [f32; 2],
        max_xy: [f32; 2],
        mut sample_column: impl FnMut(f32, f32, f32, f32) -> Vec<SurfaceHit>,
        mut edge_clear: impl FnMut([f32; 3], [f32; 3]) -> bool,
        mut span_clear: impl FnMut([f32; 3]) -> bool,
        doors: &[DoorPortalVolume],
    ) -> usize {
        let lo_x = min_xy[0].min(max_xy[0]);
        let hi_x = min_xy[0].max(max_xy[0]);
        let lo_y = min_xy[1].min(max_xy[1]);
        let hi_y = min_xy[1].max(max_xy[1]);

        let (gx0, gy0) = self.world_to_col(lo_x, lo_y);
        let (gx1, gy1) = self.world_to_col(hi_x, hi_y);
        let gx_min = gx0.clamp(0, self.width - 1);
        let gx_max = gx1.clamp(0, self.width - 1);
        let gy_min = gy0.clamp(0, self.height - 1);
        let gy_max = gy1.clamp(0, self.height - 1);
        if gx0 > self.width - 1 || gx1 < 0 || gy0 > self.height - 1 || gy1 < 0 {
            return 0;
        }

        let mut rebaked = 0usize;
        for gy in gy_min..=gy_max {
            let wy = self.col_center_y(gy);
            for gx in gx_min..=gx_max {
                let Some(ci) = self.col_index(gx, gy) else {
                    continue;
                };
                for old in self.columns[ci].drain(..) {
                    self.nodes[old].enabled = false;
                    self.edges[old].clear();
                }
                let wx = self.col_center_x(gx);
                let hits = sample_column(wx, wy, self.z_min, self.z_max);
                self.populate_column(gx, gy, wx, wy, hits);
                rebaked += 1;
            }
        }

        // Re-link the modified box plus a 1-column halo so neighbor edges stay symmetric/accurate.
        let r_x0 = (gx_min - 1).max(0);
        let r_y0 = (gy_min - 1).max(0);
        let r_x1 = (gx_max + 1).min(self.width - 1);
        let r_y1 = (gy_max + 1).min(self.height - 1);
        self.rebuild_edges_in_rect(r_x0, r_y0, r_x1, r_y1, &mut edge_clear);
        self.compute_chamfer_clearance(None);
        self.erode_near_boundaries(&mut span_clear);
        self.compute_chamfer_clearance(None);
        if !doors.is_empty() {
            self.tag_door_portals(doors);
        } else if !self.door_volumes.is_empty() {
            let existing = self.door_volumes.clone();
            self.tag_door_portals(&existing);
        }
        rebaked
    }

    fn populate_column(
        &mut self,
        gx: i32,
        gy: i32,
        wx: f32,
        wy: f32,
        mut hits: Vec<SurfaceHit>,
    ) {
        hits.retain(|h| h.z.is_finite() && h.normal_z.is_finite());
        // Sort descending in Z (highest hit first) for exact top-down headroom tracking.
        hits.sort_by(|a, b| {
            b.z.total_cmp(&a.z)
                .then_with(|| b.normal_z.total_cmp(&a.normal_z))
        });

        let mut accepted_zs: Vec<f32> = Vec::new();
        let mut ceiling_z: Option<f32> = None;

        for hit in hits {
            let walkable = hit.normal_z >= self.config.min_walkable_normal_z;
            if walkable {
                // Ignore near-coplanar duplicate hits on the same floor tile.
                if accepted_zs
                    .last()
                    .is_some_and(|&prev| (prev - hit.z).abs() <= self.config.merge_z_eps)
                {
                    continue;
                }
                let blocked_headroom = ceiling_z.is_some_and(|cz| {
                    let gap = cz - hit.z;
                    gap >= self.config.floor_bevel_eps && gap < self.config.min_headroom
                });
                if !blocked_headroom {
                    accepted_zs.push(hit.z);
                }
                if hit.solid {
                    ceiling_z = Some(hit.z);
                }
            } else if hit.solid {
                ceiling_z = Some(hit.z);
            }
        }

        // Store spans ascending by Z for predictable inspection and lookup.
        accepted_zs.reverse();
        let Some(ci) = self.col_index(gx, gy) else {
            return;
        };
        let mut col_ids = Vec::with_capacity(accepted_zs.len());
        for z in accepted_zs {
            let id = self.nodes.len();
            self.nodes.push(NavSpanNode {
                gx,
                gy,
                pos: [wx, wy, z],
                clearance: 0,
                clearance_units: 0,
                enabled: true,
            });
            self.edges.push(Vec::new());
            col_ids.push(id);
        }
        self.columns[ci] = col_ids;
    }

    fn compatible_step(&self, z_from: f32, z_to: f32) -> bool {
        let dz = z_to - z_from;
        dz <= self.config.max_step_up && -dz <= self.config.max_drop_down
    }

    fn column_has_compatible(&self, gx: i32, gy: i32, z_ref: f32) -> bool {
        let Some(ci) = self.col_index(gx, gy) else {
            return false;
        };
        self.columns[ci].iter().any(|&nid| {
            let n = self.nodes[nid];
            n.enabled && self.compatible_step(z_ref, n.pos[2]) && self.compatible_step(n.pos[2], z_ref)
        })
    }

    fn rebuild_edges_in_rect(
        &mut self,
        gx0: i32,
        gy0: i32,
        gx1: i32,
        gy1: i32,
        edge_clear: &mut impl FnMut([f32; 3], [f32; 3]) -> bool,
    ) {
        for gy in gy0..=gy1 {
            for gx in gx0..=gx1 {
                let Some(ci) = self.col_index(gx, gy) else {
                    continue;
                };
                let span_ids = self.columns[ci].clone();
                for u in span_ids {
                    if !self.nodes[u].enabled {
                        continue;
                    }
                    let (clearance, edges) = self.span_links(u, edge_clear);
                    self.nodes[u].clearance = clearance;
                    self.edges[u] = edges;
                }
            }
        }
    }

    fn span_links(
        &self,
        u: usize,
        edge_clear: &mut impl FnMut([f32; 3], [f32; 3]) -> bool,
    ) -> (u8, Vec<NavSpanEdge>) {
        const CARDINALS: [(i32, i32); 4] = [(1, 0), (-1, 0), (0, 1), (0, -1)];
        const DIAGONALS: [(i32, i32); 4] = [(1, 1), (1, -1), (-1, 1), (-1, -1)];

        let (gx, gy) = (self.nodes[u].gx, self.nodes[u].gy);
        let u_pos = self.nodes[u].pos;
        let mut adj: Vec<NavSpanEdge> = Vec::new();
        let mut cardinal_links = 0u8;

        for (dx, dy) in CARDINALS {
            let nx = gx + dx;
            let ny = gy + dy;
            let Some(nci) = self.col_index(nx, ny) else {
                continue;
            };
            let mut best_v: Option<(usize, f32)> = None;
            for &v in &self.columns[nci] {
                let vn = self.nodes[v];
                if !vn.enabled || !self.compatible_step(u_pos[2], vn.pos[2]) {
                    continue;
                }
                let dz = (vn.pos[2] - u_pos[2]).abs();
                if best_v.is_none_or(|(_, bdz)| dz < bdz) {
                    best_v = Some((v, dz));
                }
            }
            if let Some((v, _)) = best_v {
                let v_pos = self.nodes[v].pos;
                if edge_clear(u_pos, v_pos) {
                    adj.push(NavSpanEdge {
                        to: v,
                        cost: dist3(u_pos, v_pos),
                        door_refs: Vec::new(),
                    });
                    cardinal_links += 1;
                }
            }
        }

        for (dx, dy) in DIAGONALS {
            let nx = gx + dx;
            let ny = gy + dy;
            let Some(nci) = self.col_index(nx, ny) else {
                continue;
            };
            // Prevent diagonal corner-cutting around solid walls/pillars:
            // both orthogonal intermediate cells must also have compatible walkable spans.
            if !self.column_has_compatible(gx + dx, gy, u_pos[2])
                || !self.column_has_compatible(gx, gy + dy, u_pos[2])
            {
                continue;
            }
            let mut best_v: Option<(usize, f32)> = None;
            for &v in &self.columns[nci] {
                let vn = self.nodes[v];
                if !vn.enabled || !self.compatible_step(u_pos[2], vn.pos[2]) {
                    continue;
                }
                let dz = (vn.pos[2] - u_pos[2]).abs();
                if best_v.is_none_or(|(_, bdz)| dz < bdz) {
                    best_v = Some((v, dz));
                }
            }
            if let Some((v, _)) = best_v {
                let v_pos = self.nodes[v].pos;
                if self.column_has_compatible(gx + dx, gy, v_pos[2])
                    && self.column_has_compatible(gx, gy + dy, v_pos[2])
                    && edge_clear(u_pos, v_pos)
                {
                    adj.push(NavSpanEdge {
                        to: v,
                        cost: dist3(u_pos, v_pos),
                        door_refs: Vec::new(),
                    });
                }
            }
        }

        (u8::from(cardinal_links == 4), adj)
    }

    /// Erodes boundary and near-obstacle spans (within `agent_radius` of any missing
    /// neighbor or wall edge) whenever `span_clear(pos)` returns `false`, then prunes
    /// any edges into or diagonally skirting eroded spans.
    fn erode_near_boundaries(&mut self, span_clear: &mut impl FnMut([f32; 3]) -> bool) {
        let probe_band = (self.config.agent_radius + self.config.cell_size).ceil() as u16;
        let mut eroded = vec![false; self.nodes.len()];
        let mut any_eroded = false;
        for u in 0..self.nodes.len() {
            if !self.nodes[u].enabled {
                continue;
            }
            if self.nodes[u].clearance_units <= probe_band && !span_clear(self.nodes[u].pos) {
                eroded[u] = true;
                any_eroded = true;
            }
        }
        if any_eroded {
            self.apply_eroded_spans(&eroded);
        }
    }

    /// Parallel equivalent of [`Self::erode_near_boundaries`] evaluating pure `span_clear`
    /// probes across worker threads while keeping the mutation pass deterministic and exact.
    fn erode_near_boundaries_parallel(&mut self, span_clear: &(impl Fn([f32; 3]) -> bool + Sync)) {
        use rayon::prelude::*;
        let probe_band = (self.config.agent_radius + self.config.cell_size).ceil() as u16;
        let eroded: Vec<bool> = (0..self.nodes.len())
            .into_par_iter()
            .with_min_len(32)
            .map(|u| {
                let n = self.nodes[u];
                n.enabled && n.clearance_units <= probe_band && !span_clear(n.pos)
            })
            .collect();
        if eroded.iter().any(|&e| e) {
            self.apply_eroded_spans(&eroded);
        }
    }

    fn apply_eroded_spans(&mut self, eroded: &[bool]) {
        for (u, &is_eroded) in eroded.iter().enumerate() {
            if is_eroded {
                self.nodes[u].enabled = false;
                self.nodes[u].clearance = 0;
                self.nodes[u].clearance_units = 0;
                self.edges[u].clear();
            }
        }
        // Remove edges targeting eroded spans and prune diagonal edges that would corner-cut
        // past an eroded orthogonal neighbor.
        for u in 0..self.nodes.len() {
            if !self.nodes[u].enabled {
                continue;
            }
            let un = self.nodes[u];
            let mut kept = Vec::with_capacity(self.edges[u].len());
            for edge in &self.edges[u] {
                if eroded[edge.to] || !self.nodes[edge.to].enabled {
                    continue;
                }
                let vn = self.nodes[edge.to];
                let dx = vn.gx - un.gx;
                let dy = vn.gy - un.gy;
                if dx.abs() == 1
                    && dy.abs() == 1
                    && (!self.column_has_compatible(un.gx + dx, un.gy, un.pos[2])
                        || !self.column_has_compatible(un.gx, un.gy + dy, un.pos[2])
                        || !self.column_has_compatible(un.gx + dx, un.gy, vn.pos[2])
                        || !self.column_has_compatible(un.gx, un.gy + dy, vn.pos[2]))
                {
                    continue;
                }
                kept.push(edge.clone());
            }
            self.edges[u] = kept;
        }
    }

    /// Computes exact 2.5D Chamfer distance-field clearance (`clearance_units: u16`)
    /// from every missing/wall boundary across the span graph.
    ///
    /// When `extra_cardinal_counts` is supplied (by [`TiledRuntimeNavMesh`] after cross-tile
    /// border stitching), stitched border spans count their neighbor-tile cardinal links so
    /// tile seams never look like artificial walls!
    fn compute_chamfer_clearance(&mut self, extra_cardinal_counts: Option<&[u8]>) {
        let n = self.nodes.len();
        let card_step = self.config.cell_size.round().max(1.0) as u32;
        let diag_step = (self.config.cell_size * std::f32::consts::SQRT_2)
            .round()
            .max(1.0) as u32;
        let mut dist = vec![u32::MAX; n];
        let mut heap: BinaryHeap<Reverse<(u32, usize)>> = BinaryHeap::new();

        for u in 0..n {
            if !self.nodes[u].enabled {
                self.nodes[u].clearance = 0;
                self.nodes[u].clearance_units = 0;
                continue;
            }
            let un = self.nodes[u];
            let mut cardinal_links = extra_cardinal_counts
                .and_then(|c| c.get(u).copied())
                .unwrap_or(0);
            for e in &self.edges[u] {
                if !self.nodes[e.to].enabled {
                    continue;
                }
                let vn = self.nodes[e.to];
                if (vn.gx - un.gx).abs() + (vn.gy - un.gy).abs() == 1 {
                    cardinal_links = cardinal_links.saturating_add(1);
                }
            }
            if cardinal_links < 4 {
                dist[u] = 0;
                heap.push(Reverse((0, u)));
            }
        }

        while let Some(Reverse((d, u))) = heap.pop() {
            if d > dist[u] {
                continue;
            }
            let un = self.nodes[u];
            for e in &self.edges[u] {
                let v = e.to;
                if !self.nodes[v].enabled {
                    continue;
                }
                let vn = self.nodes[v];
                let step = if (vn.gx - un.gx).abs() + (vn.gy - un.gy).abs() == 1 {
                    card_step
                } else {
                    diag_step
                };
                let nd = d.saturating_add(step);
                if nd < dist[v] {
                    dist[v] = nd;
                    heap.push(Reverse((nd, v)));
                }
            }
        }

        let interior_thresh = card_step.min(u16::MAX as u32) as u16;
        for u in 0..n {
            if !self.nodes[u].enabled {
                continue;
            }
            let cu = if dist[u] == u32::MAX {
                // Interior-only closed island with no boundary (e.g. fully stitched interior tile)
                interior_thresh.saturating_mul(4)
            } else {
                dist[u].min(u16::MAX as u32) as u16
            };
            self.nodes[u].clearance_units = cu;
            self.nodes[u].clearance = u8::from(cu >= interior_thresh);
        }
    }

    fn clearance_cost_mult(&self, clearance_units: u16) -> f32 {
        let cell_u = self.config.cell_size.round().max(1.0) as u16;
        let med_u = (self.config.agent_radius * 2.0)
            .round()
            .max(f32::from(cell_u)) as u16;
        if clearance_units < cell_u {
            self.config.wall_hug_penalty
        } else if clearance_units < med_u {
            self.config.medium_clearance_penalty
        } else {
            1.0
        }
    }

    /// Snap a world-space point to the nearest walkable span node, preferring connected
    /// spans on the same vertical level (`|dz| <= snap_radius_vert`) so isolated clutter
    /// or alcove spans never strand a start/goal query.
    pub fn snap_node(&self, pos: [f32; 3]) -> Option<usize> {
        if !pos.iter().all(|v| v.is_finite()) {
            return None;
        }
        self.snap_within(pos, self.config.snap_radius_horiz, self.config.snap_radius_vert, true)
            .or_else(|| {
                self.snap_within(
                    pos,
                    self.config.snap_radius_horiz,
                    self.config.snap_radius_vert,
                    false,
                )
            })
            .or_else(|| self.snap_within(pos, self.config.snap_radius_horiz, f32::INFINITY, true))
            .or_else(|| {
                self.snap_within(
                    pos,
                    self.config.fallback_snap_radius_horiz,
                    self.config.snap_radius_vert * 2.0,
                    true,
                )
            })
            .or_else(|| {
                self.snap_within(
                    pos,
                    self.config.fallback_snap_radius_horiz,
                    f32::INFINITY,
                    true,
                )
            })
            .or_else(|| {
                self.snap_within(
                    pos,
                    self.config.fallback_snap_radius_horiz,
                    f32::INFINITY,
                    false,
                )
            })
    }

    fn snap_within(
        &self,
        pos: [f32; 3],
        max_horiz: f32,
        max_vert: f32,
        require_connected: bool,
    ) -> Option<usize> {
        let (cx, cy) = self.world_to_col(pos[0], pos[1]);
        let r_cols = (max_horiz / self.config.cell_size).ceil() as i32 + 1;
        let x0 = (cx - r_cols).max(0);
        let x1 = (cx + r_cols).min(self.width - 1);
        let y0 = (cy - r_cols).max(0);
        let y1 = (cy + r_cols).min(self.height - 1);
        if x0 > x1 || y0 > y1 {
            return None;
        }

        let mut best: Option<(usize, f32)> = None;
        for gy in y0..=y1 {
            for gx in x0..=x1 {
                let Some(ci) = self.col_index(gx, gy) else {
                    continue;
                };
                for &nid in &self.columns[ci] {
                    let n = self.nodes[nid];
                    if !n.enabled {
                        continue;
                    }
                    if require_connected && self.edges[nid].is_empty() {
                        continue;
                    }
                    let hd = hdist(pos, n.pos);
                    let dz = (n.pos[2] - pos[2]).abs();
                    if hd > max_horiz || dz > max_vert {
                        continue;
                    }
                    // Strongly weight vertical separation so multi-story interiors snap to
                    // the actor's own floor rather than the balcony above or cellar below.
                    let score = hd + dz * 2.5;
                    if best.is_none_or(|(_, bs)| score < bs) {
                        best = Some((nid, score));
                    }
                }
            }
        }
        best.map(|(id, _)| id)
    }

    fn snap_node_accepting(
        &self,
        pos: [f32; 3],
        accept: impl Fn([f32; 3]) -> bool,
    ) -> Option<usize> {
        if !pos.iter().all(|v| v.is_finite()) {
            return None;
        }
        let tiers = [
            (self.config.snap_radius_horiz, self.config.snap_radius_vert, true),
            (self.config.snap_radius_horiz, self.config.snap_radius_vert, false),
            (self.config.snap_radius_horiz, f32::INFINITY, true),
            (
                self.config.fallback_snap_radius_horiz,
                self.config.snap_radius_vert * 2.0,
                true,
            ),
            (self.config.fallback_snap_radius_horiz, f32::INFINITY, true),
            (self.config.fallback_snap_radius_horiz, f32::INFINITY, false),
        ];
        for (max_h, max_v, req_conn) in tiers {
            if let Some(nid) = self.snap_within_accepting(pos, max_h, max_v, req_conn, &accept) {
                return Some(nid);
            }
        }
        None
    }

    fn snap_within_accepting(
        &self,
        pos: [f32; 3],
        max_horiz: f32,
        max_vert: f32,
        require_connected: bool,
        accept: &impl Fn([f32; 3]) -> bool,
    ) -> Option<usize> {
        let (cx, cy) = self.world_to_col(pos[0], pos[1]);
        let r_cols = (max_horiz / self.config.cell_size).ceil() as i32 + 1;
        let x0 = (cx - r_cols).max(0);
        let x1 = (cx + r_cols).min(self.width - 1);
        let y0 = (cy - r_cols).max(0);
        let y1 = (cy + r_cols).min(self.height - 1);
        if x0 > x1 || y0 > y1 {
            return None;
        }

        // [design] Only the first 16 candidates can be probed. Keep that exact
        // sorted prefix while scanning, then invoke policy in rank order.
        const LIMIT: usize = 16;
        let mut best = [(0usize, 0.0f32); LIMIT];
        let mut len = 0;
        for gy in y0..=y1 {
            for gx in x0..=x1 {
                let Some(ci) = self.col_index(gx, gy) else {
                    continue;
                };
                for &nid in &self.columns[ci] {
                    let n = self.nodes[nid];
                    if !n.enabled {
                        continue;
                    }
                    if require_connected && self.edges[nid].is_empty() {
                        continue;
                    }
                    let hd = hdist(pos, n.pos);
                    let dz = (n.pos[2] - pos[2]).abs();
                    if hd > max_horiz || dz > max_vert {
                        continue;
                    }
                    let score = hd + dz * 2.5;
                    let precedes = |&(id, value): &(usize, f32)| {
                        value.total_cmp(&score).then_with(|| id.cmp(&nid)).is_lt()
                    };
                    if len == LIMIT && precedes(&best[LIMIT - 1]) {
                        continue;
                    }
                    let index = best[..len].partition_point(precedes);
                    len = (len + 1).min(LIMIT);
                    best.copy_within(index..len - 1, index + 1);
                    best[index] = (nid, score);
                }
            }
        }
        best[..len]
            .iter()
            .map(|&(nid, _)| nid)
            .find(|&nid| accept(self.nodes[nid].pos))
    }

    /// Find a smoothed 3D path from `from` to `to` over this baked NavMesh.
    ///
    /// `segment_clear(a, b)` is consulted during funnel/string-pulling smoothing so chords
    /// never cut through obstacles, pillars, or doorways. Pass `|_, _| true` when only
    /// grid-walkability continuity is needed.
    pub fn find_path(
        &self,
        from: [f32; 3],
        to: [f32; 3],
        max_expanded: usize,
        segment_clear: impl Fn([f32; 3], [f32; 3]) -> bool,
    ) -> Result<RuntimeNavPath, PathError> {
        self.find_path_with_policy(
            from,
            to,
            max_expanded,
            |_| true,
            |_, _| false,
            segment_clear,
        )
    }

    /// Per-actor policy-aware A* & string-pulling path query over a shared door-neutral
    /// [`RuntimeNavMesh`]:
    /// - `door_passable(door_ref)`: returns `true` if THIS caller may traverse `door_ref`
    ///   (door is open OR in this actor's authorized doors — eliminates cross-actor cache poisoning!).
    /// - `edge_blocked(u_pos, v_pos)`: returns `true` if this segment is temporarily in the
    ///   actor's `blocked_edges` memory — forcing clean detours instead of infinite retry loops!
    /// - `segment_clear(a, b)`: live physics clearance check for direct segments, endpoint
    ///   connectors, and string-pulling.
    pub fn find_path_with_policy(
        &self,
        from: [f32; 3],
        to: [f32; 3],
        max_expanded: usize,
        door_passable: impl Fn(u32) -> bool,
        edge_blocked: impl Fn([f32; 3], [f32; 3]) -> bool,
        segment_clear: impl Fn([f32; 3], [f32; 3]) -> bool,
    ) -> Result<RuntimeNavPath, PathError> {
        let direct_allowed = |a: [f32; 3], b: [f32; 3]| -> bool {
            dist3(a, b) <= 1.0
                || (!edge_blocked(a, b)
                    && segment_doors_passable(&self.door_volumes, a, b, &door_passable)
                    && segment_clear(a, b))
        };

        let raw_start = self.snap_node(from).ok_or(PathError::NoTriangle {
            which: "start",
            at: from,
        })?;
        let raw_goal = self.snap_node(to).ok_or(PathError::NoTriangle {
            which: "goal",
            at: to,
        })?;

        // Fast-path when both endpoints already sit on the exact same span: still MUST pass
        // `direct_allowed` (blocked-edge memory, all intersecting door portals, and `segment_clear`)!
        if raw_start == raw_goal {
            if !direct_allowed(from, to) {
                return Err(PathError::Unreachable { expanded: 0 });
            }
            let start_snap = dist3(from, self.nodes[raw_start].pos);
            let goal_snap = dist3(to, self.nodes[raw_goal].pos);
            let mut pts = vec![from];
            if dist3(from, to) > 1.0 {
                pts.push(to);
            }
            let length = pts.windows(2).map(|w| dist3(w[0], w[1])).sum();
            return Ok(RuntimeNavPath {
                points: pts,
                length,
                expanded: 0,
                start_snap,
                goal_snap,
                descents: Vec::new(),
                raw_node_count: 1,
            });
        }

        // Prefer the nearest span on the caller's accessible side of any thin wall/locked door
        // so connectors `from -> start_pos` and `goal_pos -> to` are policy-verified!
        let start = self
            .snap_node_accepting(from, |np| direct_allowed(from, np))
            .ok_or(PathError::Unreachable { expanded: 0 })?;
        let goal = self
            .snap_node_accepting(to, |np| direct_allowed(np, to))
            .ok_or(PathError::Unreachable { expanded: 0 })?;
        let start_snap = dist3(from, self.nodes[start].pos);
        let goal_snap = dist3(to, self.nodes[goal].pos);

        if start == goal {
            if !direct_allowed(from, to) {
                return Err(PathError::Unreachable { expanded: 0 });
            }
            let mut pts = vec![from];
            if dist3(from, to) > 1.0 {
                pts.push(to);
            }
            let length = pts.windows(2).map(|w| dist3(w[0], w[1])).sum();
            return Ok(RuntimeNavPath {
                points: pts,
                length,
                expanded: 0,
                start_snap,
                goal_snap,
                descents: Vec::new(),
                raw_node_count: 1,
            });
        }

        let goal_pos = self.nodes[goal].pos;
        let to_fixed = |v: f32| (v * 16.0).max(0.0) as u64;

        let mut heap: BinaryHeap<Reverse<(u64, u64, usize)>> = BinaryHeap::new();
        let mut best_g: HashMap<usize, u64> = HashMap::new();
        let mut parent: HashMap<usize, (usize, bool)> = HashMap::new();
        let mut closed: HashSet<usize> = HashSet::new();

        best_g.insert(start, 0);
        heap.push(Reverse((
            to_fixed(dist3(self.nodes[start].pos, goal_pos)),
            0,
            start,
        )));

        let mut expanded = 0usize;
        let mut reached = false;
        while let Some(Reverse((_, g, u))) = heap.pop() {
            if !closed.insert(u) {
                continue;
            }
            if u == goal {
                reached = true;
                break;
            }
            expanded += 1;
            if expanded > max_expanded {
                return Err(PathError::TooFar { expanded });
            }
            let u_pos = self.nodes[u].pos;
            for edge in &self.edges[u] {
                let v = edge.to;
                if closed.contains(&v) || !self.nodes[v].enabled {
                    continue;
                }
                if !edge.door_refs.iter().all(|&d| door_passable(d)) {
                    continue;
                }
                let v_pos = self.nodes[v].pos;
                if edge_blocked(u_pos, v_pos) {
                    continue;
                }
                let mult = self.clearance_cost_mult(self.nodes[v].clearance_units);
                let step_cost = to_fixed(edge.cost * mult).max(1);
                let ng = g.saturating_add(step_cost);
                if best_g.get(&v).is_none_or(|&old| ng < old) {
                    best_g.insert(v, ng);
                    parent.insert(v, (u, !edge.door_refs.is_empty()));
                    let h = to_fixed(dist3(v_pos, goal_pos));
                    heap.push(Reverse((ng.saturating_add(h), ng, v)));
                }
            }
        }

        if !reached {
            return Err(PathError::Unreachable { expanded });
        }

        let mut chain = Vec::new();
        let mut step_has_door = Vec::new();
        let mut cur = goal;
        chain.push(cur);
        while cur != start {
            let &(p, has_door) = parent.get(&cur).ok_or(PathError::Unreachable { expanded })?;
            step_has_door.push(has_door);
            cur = p;
            chain.push(cur);
        }
        chain.reverse();
        step_has_door.reverse();
        let raw_node_count = chain.len();

        let (smoothed_nodes, has_door_near_start, has_door_near_end) = self
            .smooth_span_chain_with_policy(
                &chain,
                &step_has_door,
                &door_passable,
                &edge_blocked,
                &segment_clear,
            );
        let mut points = Vec::with_capacity(smoothed_nodes.len() + 2);
        points.push(from);
        for (idx, &nid) in smoothed_nodes.iter().enumerate() {
            let p = self.nodes[nid].pos;
            // Preserve the verified start/goal span anchors unless within 1u so no
            // unverified chord skips past `start_pos` or `goal_pos`.
            let min_gap = if idx == 0 || idx + 1 == smoothed_nodes.len() {
                1.0
            } else {
                6.0
            };
            if points.last().is_none_or(|&last| dist3(last, p) > min_gap) {
                points.push(p);
            }
        }
        if points.last().is_none_or(|&last| dist3(last, to) > 1.0) {
            points.push(to);
        }
        // Final endpoint shortcuts only when no door portal or blocked edge is bypassed.
        if !has_door_near_start
            && points.len() >= 3
            && self.grid_line_walkable_with_policy(
                points[0],
                points[2],
                &door_passable,
                &edge_blocked,
            )
            && direct_allowed(points[0], points[2])
        {
            points.remove(1);
        }
        if !has_door_near_end && points.len() >= 3 {
            let n = points.len();
            if self.grid_line_walkable_with_policy(
                points[n - 3],
                points[n - 1],
                &door_passable,
                &edge_blocked,
            ) && direct_allowed(points[n - 3], points[n - 1])
            {
                points.remove(n - 2);
            }
        }
        if points.len() == 2 && !direct_allowed(points[0], points[1]) {
            return Err(PathError::Unreachable { expanded });
        }

        let length = points.windows(2).map(|w| dist3(w[0], w[1])).sum();
        Ok(RuntimeNavPath {
            points,
            length,
            expanded,
            start_snap,
            goal_snap,
            descents: Vec::new(),
            raw_node_count,
        })
    }

    /// Convert a [`RuntimeNavPath`] into a standard single-leg [`Path`] usable by [`crate::Follower`].
    pub fn to_nav_path(&self, res: RuntimeNavPath) -> Path {
        Path {
            legs: vec![Leg {
                space: self.space,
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
        }
    }

    /// Greedy string-pulling smoother over the A* node chain: skips redundant grid steps
    /// whenever the chord stays strictly on continuous walkable spans, does NOT bypass a
    /// door-portal transition or blocked edge, AND `segment_clear` holds.
    fn smooth_span_chain_with_policy(
        &self,
        chain: &[usize],
        step_has_door: &[bool],
        door_passable: &impl Fn(u32) -> bool,
        edge_blocked: &impl Fn([f32; 3], [f32; 3]) -> bool,
        segment_clear: &impl Fn([f32; 3], [f32; 3]) -> bool,
    ) -> (Vec<usize>, bool, bool) {
        if chain.len() <= 2 {
            let has_door = step_has_door.iter().any(|&d| d);
            return (chain.to_vec(), has_door, has_door);
        }
        let mut out = Vec::with_capacity(chain.len());
        let mut anchor = 0usize;
        out.push(chain[anchor]);
        while anchor + 1 < chain.len() {
            let a_pos = self.nodes[chain[anchor]].pos;
            let mut farthest = anchor + 1;
            let max_j = (anchor + 24).min(chain.len() - 1);
            // Stop lookahead before any door-portal step so doorway center waypoints stay intact.
            let door_limit = (anchor..max_j)
                .find(|&k| step_has_door[k])
                .unwrap_or(max_j);
            for j in (anchor + 2..=door_limit).rev() {
                let b_pos = self.nodes[chain[j]].pos;
                if self.grid_line_walkable_with_policy(a_pos, b_pos, door_passable, edge_blocked)
                    && segment_clear(a_pos, b_pos)
                {
                    farthest = j;
                    break;
                }
            }
            out.push(chain[farthest]);
            anchor = farthest;
        }
        let door_start = step_has_door.first().copied().unwrap_or(false);
        let door_end = step_has_door.last().copied().unwrap_or(false);
        (out, door_start, door_end)
    }

    /// Supercover-style grid walk verifying that every sampled point along the chord `[a, b]`
    /// stays over a continuous, step-compatible walkable span with wall clearance.
    pub fn grid_line_walkable(&self, a: [f32; 3], b: [f32; 3]) -> bool {
        self.grid_line_walkable_with_policy(a, b, &|_| true, &|_, _| false)
    }

    fn grid_line_walkable_with_policy(
        &self,
        a: [f32; 3],
        b: [f32; 3],
        door_passable: &impl Fn(u32) -> bool,
        edge_blocked: &impl Fn([f32; 3], [f32; 3]) -> bool,
    ) -> bool {
        let hd = hdist(a, b);
        if !hd.is_finite() {
            return false;
        }
        if edge_blocked(a, b) || !segment_doors_passable(&self.door_volumes, a, b, door_passable) {
            return false;
        }
        if hd <= self.config.cell_size * 0.5 {
            return (b[2] - a[2]) <= self.config.max_step_up
                && (a[2] - b[2]) <= self.config.max_drop_down;
        }
        let step_dist = (self.config.cell_size * 0.45).max(10.0);
        let steps = (hd / step_dist).ceil() as usize;
        let mut prev_pos = a;
        let mut prev_nid: Option<usize> = None;
        for i in 1..=steps {
            let t = i as f32 / steps as f32;
            let px = a[0] + (b[0] - a[0]) * t;
            let py = a[1] + (b[1] - a[1]) * t;
            let (gx, gy) = self.world_to_col(px, py);
            let Some(ci) = self.col_index(gx, gy) else {
                return false;
            };
            let found = self.columns[ci]
                .iter()
                .filter_map(|&nid| {
                    let n = self.nodes[nid];
                    if n.enabled && self.compatible_step(prev_pos[2], n.pos[2]) {
                        Some((nid, n.pos))
                    } else {
                        None
                    }
                })
                .min_by(|(_, pa), (_, pb)| {
                    (pa[2] - prev_pos[2])
                        .abs()
                        .total_cmp(&(pb[2] - prev_pos[2]).abs())
                });
            let Some((next_nid, next_pos)) = found else {
                return false;
            };
            if let Some(prev) = prev_nid {
                if prev != next_nid {
                    // Reject shortcuts that jump across a wall/unlinked neighbor, blocked
                    // edge, or any unauthorized door portal!
                    if let Some(edge) = self.edges[prev].iter().find(|e| e.to == next_nid) {
                        if !edge.door_refs.iter().all(|&d| door_passable(d)) {
                            return false;
                        }
                    } else {
                        let pn = self.nodes[prev];
                        let nn = self.nodes[next_nid];
                        if (nn.gx - pn.gx).abs() <= 1 && (nn.gy - pn.gy).abs() <= 1 {
                            return false;
                        }
                    }
                    if edge_blocked(self.nodes[prev].pos, next_pos) {
                        return false;
                    }
                }
            }
            prev_pos = next_pos;
            prev_nid = Some(next_nid);
        }
        (prev_pos[2] - b[2]).abs() <= self.config.max_drop_down
    }
}

/// Integer tile coordinate `(tx, ty)` inside a [`TiledRuntimeNavMesh`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TileCoord {
    pub tx: i32,
    pub ty: i32,
}

/// Global span identifier inside a [`TiledRuntimeNavMesh`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TileNodeId {
    pub tile: TileCoord,
    pub local: usize,
}

/// Directed border seam link connecting adjacent tiles in a [`TiledRuntimeNavMesh`].
#[derive(Clone, Debug, PartialEq)]
pub struct TileSeamEdge {
    pub to: TileNodeId,
    pub cost: f32,
    pub door_refs: Vec<u32>,
}

/// Fixed-resolution multi-tile 2.5D NavMesh with automatic cross-tile border stitching
/// and seamless border clearance sync (zero `cell_size` or `max_step_up` inflation in
/// large dungeons and multi-chunk exteriors!) [design].
#[derive(Clone, Debug)]
pub struct TiledRuntimeNavMesh {
    space: Space,
    tile_cols: i32,
    tile_size: f32,
    config: BakeConfig,
    tiles: HashMap<TileCoord, RuntimeNavMesh>,
    seam_edges: HashMap<TileNodeId, Vec<TileSeamEdge>>,
    door_volumes: Vec<DoorPortalVolume>,
}

impl TiledRuntimeNavMesh {
    /// Creates an empty [`TiledRuntimeNavMesh`] whose tiles have exact side length
    /// snapped to a whole number of `config.cell_size` columns (at least 4 columns).
    pub fn new(space: Space, approx_tile_size: f32, config: BakeConfig) -> Self {
        let config = sanitize_config(config);
        let tile_cols = (approx_tile_size / config.cell_size).round().max(4.0) as i32;
        let tile_size = tile_cols as f32 * config.cell_size;
        Self {
            space,
            tile_cols,
            tile_size,
            config,
            tiles: HashMap::new(),
            seam_edges: HashMap::new(),
            door_volumes: Vec::new(),
        }
    }

    /// Bakes all fixed-resolution tiles intersecting `[min_bounds, max_bounds]` and
    /// stitches every shared tile border cleanly.
    #[allow(clippy::too_many_arguments)]
    pub fn bake_bounds(
        space: Space,
        min_bounds: [f32; 3],
        max_bounds: [f32; 3],
        approx_tile_size: f32,
        config: BakeConfig,
        mut sample_column: impl FnMut(f32, f32, f32, f32) -> Vec<SurfaceHit>,
        mut edge_clear: impl FnMut([f32; 3], [f32; 3]) -> bool,
        mut span_clear: impl FnMut([f32; 3]) -> bool,
        doors: &[DoorPortalVolume],
    ) -> Self {
        let mut tiled = Self::new(space, approx_tile_size, config);
        let lo_x = min_bounds[0].min(max_bounds[0]);
        let hi_x = min_bounds[0].max(max_bounds[0]);
        let lo_y = min_bounds[1].min(max_bounds[1]);
        let hi_y = min_bounds[1].max(max_bounds[1]);
        let z_min = min_bounds[2].min(max_bounds[2]) - 64.0;
        let z_max = min_bounds[2].max(max_bounds[2]) + 256.0;

        let t0 = tiled.tile_coord_of([lo_x, lo_y, z_min]);
        let t1 = tiled.tile_coord_of([hi_x, hi_y, z_max]);
        for ty in t0.ty..=t1.ty {
            for tx in t0.tx..=t1.tx {
                tiled.bake_tile(
                    TileCoord { tx, ty },
                    z_min,
                    z_max,
                    &mut sample_column,
                    &mut edge_clear,
                    &mut span_clear,
                    doors,
                );
            }
        }
        tiled
    }

    pub fn space(&self) -> Space {
        self.space
    }

    pub fn config(&self) -> BakeConfig {
        self.config
    }

    pub fn tile_size(&self) -> f32 {
        self.tile_size
    }

    pub fn tile_count(&self) -> usize {
        self.tiles.len()
    }

    pub fn tile(&self, coord: TileCoord) -> Option<&RuntimeNavMesh> {
        self.tiles.get(&coord)
    }

    pub fn span_count(&self) -> usize {
        self.tiles.values().map(RuntimeNavMesh::span_count).sum()
    }

    pub fn seam_edge_count(&self) -> usize {
        self.seam_edges.values().map(Vec::len).sum()
    }

    /// Total directed walkable edges across all loaded tiles: sum of every tile's local
    /// directed edges plus all directed cross-tile seam edges (each counted once).
    pub fn total_edge_count(&self) -> usize {
        let local: usize = self.tiles.values().map(RuntimeNavMesh::edge_count).sum();
        local.saturating_add(self.seam_edge_count())
    }

    pub fn tile_coord_of(&self, pos: [f32; 3]) -> TileCoord {
        TileCoord {
            tx: (pos[0] / self.tile_size).floor() as i32,
            ty: (pos[1] / self.tile_size).floor() as i32,
        }
    }

    pub fn tile_bounds_xy(&self, coord: TileCoord) -> ([f32; 2], [f32; 2]) {
        let ox = coord.tx as f32 * self.tile_size;
        let oy = coord.ty as f32 * self.tile_size;
        ([ox, oy], [ox + self.tile_size, oy + self.tile_size])
    }

    /// Replaces the authoritative door volume set tracked by this tiled mesh (sorted by `door_ref`).
    pub fn set_door_volumes(&mut self, doors: &[DoorPortalVolume]) {
        self.door_volumes.clear();
        self.door_volumes.extend_from_slice(doors);
        self.door_volumes.sort_by_key(|d| d.door_ref);
    }

    fn merge_door_volumes(&mut self, doors: &[DoorPortalVolume]) {
        if doors.is_empty() {
            return;
        }
        for &d in doors {
            if let Some(slot) = self
                .door_volumes
                .iter_mut()
                .find(|existing| existing.door_ref == d.door_ref)
            {
                *slot = d;
            } else {
                self.door_volumes.push(d);
            }
        }
        self.door_volumes.sort_by_key(|d| d.door_ref);
    }

    /// Bakes (or replaces) a single fixed-resolution tile at `coord`, stitches its
    /// borders with any present neighbor tiles, and updates seam clearance!
    #[allow(clippy::too_many_arguments)]
    pub fn bake_tile(
        &mut self,
        coord: TileCoord,
        z_min: f32,
        z_max: f32,
        sample_column: &mut impl FnMut(f32, f32, f32, f32) -> Vec<SurfaceHit>,
        edge_clear: &mut impl FnMut([f32; 3], [f32; 3]) -> bool,
        span_clear: &mut impl FnMut([f32; 3]) -> bool,
        doors: &[DoorPortalVolume],
    ) {
        self.merge_door_volumes(doors);
        let all_doors = self.door_volumes.clone();
        let ox = coord.tx as f32 * self.tile_size;
        let oy = coord.ty as f32 * self.tile_size;
        let mesh = RuntimeNavMesh::bake_exact_grid(
            self.space,
            ox,
            oy,
            self.tile_cols,
            self.tile_cols,
            z_min,
            z_max,
            self.config,
            sample_column,
            edge_clear,
            span_clear,
            &all_doors,
        );
        self.tiles.insert(coord, mesh);
        self.restitch_around(coord, edge_clear, &all_doors);
    }

    /// Bake independent floor samples and adjacency probes on the worker pool.
    /// Callbacks must be pure. Indexed collection keeps the serial node IDs and
    /// tie breaking, and erosion, door tagging and stitching remain ordered.
    #[allow(clippy::too_many_arguments)]
    pub fn bake_tile_parallel(
        &mut self,
        coord: TileCoord,
        z_min: f32,
        z_max: f32,
        sample_column: impl Fn(f32, f32, f32, f32) -> Vec<SurfaceHit> + Sync,
        mut edge_clear: impl Fn([f32; 3], [f32; 3]) -> bool + Sync,
        span_clear: impl Fn([f32; 3]) -> bool + Sync,
        doors: &[DoorPortalVolume],
    ) {
        use rayon::prelude::*;
        self.merge_door_volumes(doors);
        let all_doors = self.door_volumes.clone();
        let (origin, _) = self.tile_bounds_xy(coord);
        let side = self.tile_cols;
        let mut mesh = RuntimeNavMesh::empty_grid(
            self.space,
            origin[0],
            origin[1],
            side,
            side,
            z_min,
            z_max,
            self.config,
        );
        let columns: Vec<_> = (0..side * side)
            .into_par_iter()
            .with_min_len(32)
            .map(|i| {
                let x = mesh.col_center_x(i % side);
                let y = mesh.col_center_y(i / side);
                sample_column(x, y, z_min, z_max)
            })
            .collect();
        for (i, hits) in columns.into_iter().enumerate() {
            let (x, y) = (i as i32 % side, i as i32 / side);
            mesh.populate_column(x, y, mesh.col_center_x(x), mesh.col_center_y(y), hits);
        }
        let links: Vec<_> = (0..mesh.nodes.len())
            .into_par_iter()
            .with_min_len(32)
            .map(|u| mesh.span_links(u, &mut &edge_clear))
            .collect();
        for (u, (clearance, edges)) in links.into_iter().enumerate() {
            mesh.nodes[u].clearance = clearance;
            mesh.edges[u] = edges;
        }
        mesh.finish_bake_parallel(&span_clear, &all_doors);
        self.tiles.insert(coord, mesh);
        self.restitch_around(coord, &mut edge_clear, &all_doors);
    }

    /// Removes tile `coord` and cleans up any seam edges referencing it.
    pub fn remove_tile(&mut self, coord: TileCoord) -> bool {
        if self.tiles.remove(&coord).is_none() {
            return false;
        }
        self.purge_seam_edges_for(coord);
        for dy in -1..=1 {
            for dx in -1..=1 {
                if dx == 0 && dy == 0 {
                    continue;
                }
                let nb = TileCoord {
                    tx: coord.tx + dx,
                    ty: coord.ty + dy,
                };
                if self.tiles.contains_key(&nb) {
                    self.recompute_tile_clearance(nb);
                }
            }
        }
        true
    }

    /// Retags ALL intersecting door portals across all loaded tiles and cross-tile seam
    /// edges (canonicalized and order-independent).
    pub fn tag_door_portals(&mut self, doors: &[DoorPortalVolume]) -> usize {
        self.door_volumes = canonicalize_doors(doors);
        let mut tagged = 0usize;
        for tile in self.tiles.values_mut() {
            tagged += tile.tag_door_portals(&self.door_volumes);
        }
        let keys: Vec<TileNodeId> = self.seam_edges.keys().copied().collect();
        for src in keys {
            let Some(u_pos) = self.node_pos(src) else {
                continue;
            };
            if let Some(edges) = self.seam_edges.get_mut(&src) {
                for edge in edges.iter_mut() {
                    let Some(v_pos) = self
                        .tiles
                        .get(&edge.to.tile)
                        .map(|t| t.nodes[edge.to.local].pos)
                    else {
                        continue;
                    };
                    edge.door_refs = intersecting_doors(&self.door_volumes, u_pos, v_pos);
                    if !edge.door_refs.is_empty() {
                        tagged += 1;
                    }
                }
            }
        }
        tagged
    }

    fn node_pos(&self, id: TileNodeId) -> Option<[f32; 3]> {
        self.tiles
            .get(&id.tile)
            .and_then(|t| t.nodes.get(id.local))
            .filter(|n| n.enabled)
            .map(|n| n.pos)
    }

    fn purge_seam_edges_for(&mut self, coord: TileCoord) {
        self.seam_edges.retain(|k, _| k.tile != coord);
        for edges in self.seam_edges.values_mut() {
            edges.retain(|e| e.to.tile != coord);
        }
        self.seam_edges.retain(|_, v| !v.is_empty());
    }

    fn restitch_around(
        &mut self,
        coord: TileCoord,
        edge_clear: &mut impl FnMut([f32; 3], [f32; 3]) -> bool,
        doors: &[DoorPortalVolume],
    ) {
        self.purge_seam_edges_for(coord);
        const CARDINALS: [(i32, i32); 4] = [(1, 0), (-1, 0), (0, 1), (0, -1)];
        let mut touched_tiles = vec![coord];

        for (dx, dy) in CARDINALS {
            let nb = TileCoord {
                tx: coord.tx + dx,
                ty: coord.ty + dy,
            };
            if !self.tiles.contains_key(&nb) {
                continue;
            }
            touched_tiles.push(nb);
            self.stitch_cardinal_pair(coord, nb, dx, dy, edge_clear, doors);
            self.stitch_cardinal_pair(nb, coord, -dx, -dy, edge_clear, doors);
        }

        for tc in touched_tiles {
            self.recompute_tile_clearance(tc);
        }
    }

    fn stitch_cardinal_pair(
        &mut self,
        a_coord: TileCoord,
        b_coord: TileCoord,
        dx: i32,
        dy: i32,
        edge_clear: &mut impl FnMut([f32; 3], [f32; 3]) -> bool,
        doors: &[DoorPortalVolume],
    ) {
        let (Some(a), Some(b)) = (self.tiles.get(&a_coord), self.tiles.get(&b_coord)) else {
            return;
        };
        let last = self.tile_cols - 1;
        let mut new_edges: Vec<(TileNodeId, TileSeamEdge)> = Vec::new();

        for i in 0..self.tile_cols {
            let (ax, ay, bx, by) = match (dx, dy) {
                (1, 0) => (last, i, 0, i),
                (-1, 0) => (0, i, last, i),
                (0, 1) => (i, last, i, 0),
                (0, -1) => (i, 0, i, last),
                _ => continue,
            };
            let (Some(aci), Some(bci)) = (a.col_index(ax, ay), b.col_index(bx, by)) else {
                continue;
            };
            for &u in &a.columns[aci] {
                if !a.nodes[u].enabled {
                    continue;
                }
                let u_pos = a.nodes[u].pos;
                // Direct cardinal seam link.
                let mut best_v: Option<(usize, f32)> = None;
                for &v in &b.columns[bci] {
                    let vn = b.nodes[v];
                    if !vn.enabled || !a.compatible_step(u_pos[2], vn.pos[2]) {
                        continue;
                    }
                    let dz = (vn.pos[2] - u_pos[2]).abs();
                    if best_v.is_none_or(|(_, bdz)| dz < bdz) {
                        best_v = Some((v, dz));
                    }
                }
                if let Some((v, _)) = best_v {
                    let v_pos = b.nodes[v].pos;
                    if edge_clear(u_pos, v_pos) {
                        let door_refs = intersecting_doors(doors, u_pos, v_pos);
                        new_edges.push((
                            TileNodeId {
                                tile: a_coord,
                                local: u,
                            },
                            TileSeamEdge {
                                to: TileNodeId {
                                    tile: b_coord,
                                    local: v,
                                },
                                cost: dist3(u_pos, v_pos),
                                door_refs,
                            },
                        ));
                    }
                }
                // Diagonal seam links along the shared border when both orthogonal spans exist.
                for shift in [-1i32, 1i32] {
                    let j = i + shift;
                    if j < 0 || j >= self.tile_cols {
                        continue;
                    }
                    let (a_mid_x, a_mid_y, b_diag_x, b_diag_y) = match (dx, dy) {
                        (1, 0) => (last, j, 0, j),
                        (-1, 0) => (0, j, last, j),
                        (0, 1) => (j, last, j, 0),
                        (0, -1) => (j, 0, j, last),
                        _ => continue,
                    };
                    if !a.column_has_compatible(a_mid_x, a_mid_y, u_pos[2])
                        || !b.column_has_compatible(bx, by, u_pos[2])
                    {
                        continue;
                    }
                    let Some(bdci) = b.col_index(b_diag_x, b_diag_y) else {
                        continue;
                    };
                    let mut best_dv: Option<(usize, f32)> = None;
                    for &v in &b.columns[bdci] {
                        let vn = b.nodes[v];
                        if !vn.enabled || !a.compatible_step(u_pos[2], vn.pos[2]) {
                            continue;
                        }
                        let dz = (vn.pos[2] - u_pos[2]).abs();
                        if best_dv.is_none_or(|(_, bdz)| dz < bdz) {
                            best_dv = Some((v, dz));
                        }
                    }
                    if let Some((v, _)) = best_dv {
                        let v_pos = b.nodes[v].pos;
                        if a.column_has_compatible(a_mid_x, a_mid_y, v_pos[2])
                            && b.column_has_compatible(bx, by, v_pos[2])
                            && edge_clear(u_pos, v_pos)
                        {
                            let door_refs = intersecting_doors(doors, u_pos, v_pos);
                            new_edges.push((
                                TileNodeId {
                                    tile: a_coord,
                                    local: u,
                                },
                                TileSeamEdge {
                                    to: TileNodeId {
                                        tile: b_coord,
                                        local: v,
                                    },
                                    cost: dist3(u_pos, v_pos),
                                    door_refs,
                                },
                            ));
                        }
                    }
                }
            }
        }

        for (src, edge) in new_edges {
            self.seam_edges.entry(src).or_default().push(edge);
        }
    }

    fn recompute_tile_clearance(&mut self, coord: TileCoord) {
        let Some(tile_len) = self.tiles.get(&coord).map(|t| t.nodes.len()) else {
            return;
        };
        let mut extra = vec![0u8; tile_len];
        for (&src, edges) in &self.seam_edges {
            if src.tile != coord || src.local >= tile_len {
                continue;
            }
            let Some(u_pos) = self.tiles.get(&coord).map(|t| t.nodes[src.local].pos) else {
                continue;
            };
            // Count cardinal seam links (horizontal distance ~1 * cell_size, not diagonals).
            let card_limit = self.config.cell_size * 1.25;
            let count = edges
                .iter()
                .filter(|e| {
                    self.tiles
                        .get(&e.to.tile)
                        .and_then(|t| t.nodes.get(e.to.local))
                        .is_some_and(|n| n.enabled && hdist(u_pos, n.pos) <= card_limit)
                })
                .count();
            extra[src.local] = count.min(4) as u8;
        }
        if let Some(tile) = self.tiles.get_mut(&coord) {
            tile.compute_chamfer_clearance(Some(&extra));
        }
    }

    fn snap_node(&self, pos: [f32; 3]) -> Option<TileNodeId> {
        if !pos.iter().all(|v| v.is_finite()) {
            return None;
        }
        let center = self.tile_coord_of(pos);
        let r_tiles = (self.config.fallback_snap_radius_horiz / self.tile_size)
            .ceil()
            .max(1.0) as i32;
        let mut best: Option<(TileNodeId, f32)> = None;
        for ty in center.ty - r_tiles..=center.ty + r_tiles {
            for tx in center.tx - r_tiles..=center.tx + r_tiles {
                let tc = TileCoord { tx, ty };
                let Some(tile) = self.tiles.get(&tc) else {
                    continue;
                };
                let Some(local) = tile.snap_node(pos) else {
                    continue;
                };
                let n = tile.nodes[local];
                let score = hdist(pos, n.pos) + (n.pos[2] - pos[2]).abs() * 2.5;
                if best.is_none_or(|(_, bs)| score < bs) {
                    best = Some((TileNodeId { tile: tc, local }, score));
                }
            }
        }
        best.map(|(id, _)| id)
    }

    fn snap_node_accepting(
        &self,
        pos: [f32; 3],
        accept: impl Fn([f32; 3]) -> bool,
    ) -> Option<TileNodeId> {
        if !pos.iter().all(|v| v.is_finite()) {
            return None;
        }
        let center = self.tile_coord_of(pos);
        let r_tiles = (self.config.fallback_snap_radius_horiz / self.tile_size)
            .ceil()
            .max(1.0) as i32;
        let mut best: Option<(TileNodeId, f32)> = None;
        for ty in center.ty - r_tiles..=center.ty + r_tiles {
            for tx in center.tx - r_tiles..=center.tx + r_tiles {
                let tc = TileCoord { tx, ty };
                let Some(tile) = self.tiles.get(&tc) else {
                    continue;
                };
                let Some(local) = tile.snap_node_accepting(pos, &accept) else {
                    continue;
                };
                let n = tile.nodes[local];
                let score = hdist(pos, n.pos) + (n.pos[2] - pos[2]).abs() * 2.5;
                if best.is_none_or(|(_, bs)| score < bs) {
                    best = Some((TileNodeId { tile: tc, local }, score));
                }
            }
        }
        best.map(|(id, _)| id)
    }

    /// Plans a smoothed 3D path across stitched tiles with default open-door policy.
    pub fn find_path(
        &self,
        from: [f32; 3],
        to: [f32; 3],
        max_expanded: usize,
        segment_clear: impl Fn([f32; 3], [f32; 3]) -> bool,
    ) -> Result<RuntimeNavPath, PathError> {
        self.find_path_with_policy(
            from,
            to,
            max_expanded,
            |_| true,
            |_, _| false,
            segment_clear,
        )
    }

    /// Plans a smoothed 3D path across stitched tiles with per-caller door-portal
    /// passability (ALL intersecting door portals required) and temporary `blocked_edges`
    /// avoidance, validating same-span segments, endpoint connectors, and smoothed chords.
    pub fn find_path_with_policy(
        &self,
        from: [f32; 3],
        to: [f32; 3],
        max_expanded: usize,
        door_passable: impl Fn(u32) -> bool,
        edge_blocked: impl Fn([f32; 3], [f32; 3]) -> bool,
        segment_clear: impl Fn([f32; 3], [f32; 3]) -> bool,
    ) -> Result<RuntimeNavPath, PathError> {
        self.find_path_with_descents(from, to, max_expanded, door_passable, edge_blocked, segment_clear, None)
    }

    /// As with ordinary routing, but a caller may certify a directed step off
    /// a lip. These links exist only for this query. Neither smoothing nor
    /// subsequent callers may treat them as ordinary walking edges.
    #[allow(clippy::too_many_arguments, clippy::type_complexity)]
    pub fn find_path_with_descents(
        &self,
        from: [f32; 3],
        to: [f32; 3],
        max_expanded: usize,
        door_passable: impl Fn(u32) -> bool,
        edge_blocked: impl Fn([f32; 3], [f32; 3]) -> bool,
        segment_clear: impl Fn([f32; 3], [f32; 3]) -> bool,
        descent: Option<&dyn Fn([f32; 3], [f32; 3]) -> bool>,
    ) -> Result<RuntimeNavPath, PathError> {
        let direct_allowed = |a: [f32; 3], b: [f32; 3]| -> bool {
            dist3(a, b) <= 1.0
                || (!edge_blocked(a, b)
                    && segment_doors_passable(&self.door_volumes, a, b, &door_passable)
                    && segment_clear(a, b))
        };

        let raw_start = self.snap_node(from).ok_or(PathError::NoTriangle {
            which: "start",
            at: from,
        })?;
        let raw_goal = self.snap_node(to).ok_or(PathError::NoTriangle {
            which: "goal",
            at: to,
        })?;

        if raw_start == raw_goal {
            if !direct_allowed(from, to) {
                return Err(PathError::Unreachable { expanded: 0 });
            }
            let sp = self.node_pos(raw_start).ok_or(PathError::NoTriangle {
                which: "start",
                at: from,
            })?;
            let gp = self.node_pos(raw_goal).ok_or(PathError::NoTriangle {
                which: "goal",
                at: to,
            })?;
            let mut pts = vec![from];
            if dist3(from, to) > 1.0 {
                pts.push(to);
            }
            let length = pts.windows(2).map(|w| dist3(w[0], w[1])).sum();
            return Ok(RuntimeNavPath {
                points: pts,
                length,
                expanded: 0,
                start_snap: dist3(from, sp),
                goal_snap: dist3(to, gp),
                descents: Vec::new(),
                raw_node_count: 1,
            });
        }

        let start = self
            .snap_node_accepting(from, |np| direct_allowed(from, np))
            .ok_or(PathError::Unreachable { expanded: 0 })?;
        let goal = self
            .snap_node_accepting(to, |np| direct_allowed(np, to))
            .ok_or(PathError::Unreachable { expanded: 0 })?;
        let start_pos = self.node_pos(start).ok_or(PathError::NoTriangle {
            which: "start",
            at: from,
        })?;
        let goal_pos = self.node_pos(goal).ok_or(PathError::NoTriangle {
            which: "goal",
            at: to,
        })?;
        let start_snap = dist3(from, start_pos);
        let goal_snap = dist3(to, goal_pos);

        if start == goal {
            if !direct_allowed(from, to) {
                return Err(PathError::Unreachable { expanded: 0 });
            }
            let mut pts = vec![from];
            if dist3(from, to) > 1.0 {
                pts.push(to);
            }
            let length = pts.windows(2).map(|w| dist3(w[0], w[1])).sum();
            return Ok(RuntimeNavPath {
                points: pts,
                length,
                expanded: 0,
                start_snap,
                goal_snap,
                descents: Vec::new(),
                raw_node_count: 1,
            });
        }

        type TiledOpenEntry = Reverse<(u64, u64, i32, i32, usize)>;
        let to_fixed = |v: f32| (v * 16.0).max(0.0) as u64;
        // Order deterministically via `(f, g, tx, ty, local)`.
        let mut heap: BinaryHeap<TiledOpenEntry> = BinaryHeap::new();
        // [design] Keep one sparse record per discovered span, scoped to this query.
        // A closed record retains its incoming edge for reconstruction.
        use std::collections::hash_map::Entry;
        struct Visit {
            cost: u64,
            parent: Option<(TileNodeId, bool)>,
            closed: bool,
        }
        let mut visits = HashMap::new();
        visits.insert(start, Visit { cost: 0, parent: None, closed: false });
        heap.push(Reverse((
            to_fixed(dist3(start_pos, goal_pos)),
            0,
            start.tile.tx,
            start.tile.ty,
            start.local,
        )));

        let mut expanded = 0usize;
        let mut reached = false;
        while let Some(Reverse((_, g, tx, ty, local))) = heap.pop() {
            let u = TileNodeId {
                tile: TileCoord { tx, ty },
                local,
            };
            let visit = visits.get_mut(&u).expect("queued span has a search record");
            if visit.closed {
                continue;
            }
            visit.closed = true;
            if u == goal {
                reached = true;
                break;
            }
            expanded += 1;
            if expanded > max_expanded {
                return Err(PathError::TooFar { expanded });
            }
            let Some(u_tile) = self.tiles.get(&u.tile) else {
                continue;
            };
            let u_pos = u_tile.nodes[u.local].pos;

            let mut try_relax = |v: TileNodeId, base_cost: f32, door_refs: &[u32]| {
                let entry = visits.entry(v);
                if matches!(&entry, Entry::Occupied(e) if e.get().closed) {
                    return;
                }
                if !door_refs.iter().all(|&d| door_passable(d)) {
                    return;
                }
                let v_tile = if v.tile == u.tile {
                    u_tile
                } else if let Some(tile) = self.tiles.get(&v.tile) {
                    tile
                } else {
                    return;
                };
                let vn = v_tile.nodes[v.local];
                if !vn.enabled {
                    return;
                }
                if edge_blocked(u_pos, vn.pos) {
                    return;
                }
                let mult = v_tile.clearance_cost_mult(vn.clearance_units);
                let step_cost = to_fixed(base_cost * mult).max(1);
                let ng = g.saturating_add(step_cost);
                if matches!(&entry, Entry::Occupied(e) if ng >= e.get().cost) {
                    return;
                }
                let pin = !door_refs.is_empty() || !u_tile.compatible_step(u_pos[2], vn.pos[2]);
                entry.insert_entry(Visit { cost: ng, parent: Some((u, pin)), closed: false });
                let h = to_fixed(dist3(vn.pos, goal_pos));
                heap.push(Reverse((
                    ng.saturating_add(h),
                    ng,
                    v.tile.tx,
                    v.tile.ty,
                    v.local,
                )));
            };

            for edge in &u_tile.edges[u.local] {
                try_relax(
                    TileNodeId {
                        tile: u.tile,
                        local: edge.to,
                    },
                    edge.cost,
                    &edge.door_refs,
                );
            }
            if let Some(seams) = self.seam_edges.get(&u) {
                for edge in seams {
                    try_relax(edge.to, edge.cost, &edge.door_refs);
                }
            }
            if let Some(can_descend) = descent {
                let node = u_tile.nodes[u.local];
                if node.clearance != 0 {
                    continue;
                }
                // Only test short, cardinal approaches from an exposed edge.
                // Probe across tile boundaries in world coordinates.
                for (dx, dy) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                    if u_tile.column_has_compatible(node.gx + dx, node.gy + dy, u_pos[2]) {
                        continue;
                    }
                    let reach = 4. * self.config.cell_size;
                    let x = u_pos[0] + dx as f32 * reach;
                    let y = u_pos[1] + dy as f32 * reach;
                    let tile = self.tile_coord_of([x, y, u_pos[2]]);
                    let Some(dst) = self.tiles.get(&tile) else { continue };
                    let (cx, cy) = dst.world_to_col(x, y);
                    let Some(col) = dst.col_index(cx, cy) else { continue };
                    for &local in &dst.columns[col] {
                        let v = dst.nodes[local];
                        if v.enabled && u_pos[2] - v.pos[2] > self.config.max_drop_down
                            && !edge_blocked(u_pos, v.pos)
                            && segment_doors_passable(&self.door_volumes, u_pos, v.pos, &door_passable)
                            && can_descend(u_pos, v.pos)
                        {
                            try_relax(TileNodeId {tile, local}, dist3(u_pos, v.pos), &[]);
                        }
                    }
                }
            }
        }

        if !reached {
            return Err(PathError::Unreachable { expanded });
        }

        let mut chain = Vec::new();
        let mut step_has_door = Vec::new();
        let mut cur = goal;
        chain.push(cur);
        while cur != start {
            let (p, has_door) = visits.get(&cur)
                .and_then(|visit| visit.parent)
                .ok_or(PathError::Unreachable { expanded })?;
            step_has_door.push(has_door);
            cur = p;
            chain.push(cur);
        }
        chain.reverse();
        step_has_door.reverse();
        let descents: Vec<_> = chain.windows(2).filter_map(|pair| {
            let (a,b) = (self.node_pos(pair[0])?,self.node_pos(pair[1])?);
            (a[2]-b[2] > self.config.max_drop_down).then_some((a,b))
        }).collect();
        let raw_node_count = chain.len();

        let smoothed = self.smooth_tiled_chain(
            &chain,
            &step_has_door,
            &door_passable,
            &edge_blocked,
            &segment_clear,
        );
        let mut points = Vec::with_capacity(smoothed.len() + 2);
        points.push(from);
        for (idx, &nid) in smoothed.iter().enumerate() {
            if let Some(p) = self.node_pos(nid) {
                let min_gap = if idx == 0 || idx + 1 == smoothed.len() {
                    1.0
                } else {
                    6.0
                };
                if points.last().is_none_or(|&last| dist3(last, p) > min_gap
                    || (p != last && descents.iter().any(|&(a, b)| p == a || p == b))) {
                    points.push(p);
                }
            }
        }
        if points.last().is_none_or(|&last| dist3(last, to) > 1.0) {
            points.push(to);
        }
        let door_start = step_has_door.first().copied().unwrap_or(false);
        let door_end = step_has_door.last().copied().unwrap_or(false);
        if !door_start
            && points.len() >= 3
            && self.tiled_line_walkable(points[0], points[2], &door_passable, &edge_blocked)
            && direct_allowed(points[0], points[2])
        {
            points.remove(1);
        }
        if !door_end && points.len() >= 3 {
            let n = points.len();
            if self.tiled_line_walkable(
                points[n - 3],
                points[n - 1],
                &door_passable,
                &edge_blocked,
            ) && direct_allowed(points[n - 3], points[n - 1])
            {
                points.remove(n - 2);
            }
        }
        if points.len() == 2 && !direct_allowed(points[0], points[1]) {
            return Err(PathError::Unreachable { expanded });
        }

        let length = points.windows(2).map(|w| dist3(w[0], w[1])).sum();
        Ok(RuntimeNavPath {
            points,
            length,
            expanded,
            start_snap,
            goal_snap,
            descents,
            raw_node_count,
        })
    }

    /// Converts a [`RuntimeNavPath`] into a standard single-leg [`Path`].
    pub fn to_nav_path(&self, res: RuntimeNavPath) -> Path {
        Path {
            legs: vec![Leg {
                space: self.space,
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
        }
    }

    fn smooth_tiled_chain(
        &self,
        chain: &[TileNodeId],
        step_has_door: &[bool],
        door_passable: &impl Fn(u32) -> bool,
        edge_blocked: &impl Fn([f32; 3], [f32; 3]) -> bool,
        segment_clear: &impl Fn([f32; 3], [f32; 3]) -> bool,
    ) -> Vec<TileNodeId> {
        if chain.len() <= 2 {
            return chain.to_vec();
        }
        let mut out = Vec::with_capacity(chain.len());
        let mut anchor = 0usize;
        out.push(chain[anchor]);
        while anchor + 1 < chain.len() {
            let Some(a_pos) = self.node_pos(chain[anchor]) else {
                break;
            };
            let mut farthest = anchor + 1;
            let max_j = (anchor + 24).min(chain.len() - 1);
            let door_limit = (anchor..max_j)
                .find(|&k| step_has_door[k])
                .unwrap_or(max_j);
            for j in (anchor + 2..=door_limit).rev() {
                let Some(b_pos) = self.node_pos(chain[j]) else {
                    continue;
                };
                if self.tiled_line_walkable(a_pos, b_pos, door_passable, edge_blocked)
                    && segment_clear(a_pos, b_pos)
                {
                    farthest = j;
                    break;
                }
            }
            out.push(chain[farthest]);
            anchor = farthest;
        }
        out
    }

    fn tiled_line_walkable(
        &self,
        a: [f32; 3],
        b: [f32; 3],
        door_passable: &impl Fn(u32) -> bool,
        edge_blocked: &impl Fn([f32; 3], [f32; 3]) -> bool,
    ) -> bool {
        let hd = hdist(a, b);
        if !hd.is_finite()
            || edge_blocked(a, b)
            || !segment_doors_passable(&self.door_volumes, a, b, door_passable)
        {
            return false;
        }
        if hd <= self.config.cell_size * 0.5 {
            return (b[2] - a[2]) <= self.config.max_step_up
                && (a[2] - b[2]) <= self.config.max_drop_down;
        }
        let step_dist = (self.config.cell_size * 0.45).max(10.0);
        let steps = (hd / step_dist).ceil() as usize;
        let mut prev_pos = a;
        let mut prev_id: Option<TileNodeId> = None;
        for i in 1..=steps {
            let t = i as f32 / steps as f32;
            let px = a[0] + (b[0] - a[0]) * t;
            let py = a[1] + (b[1] - a[1]) * t;
            let tc = self.tile_coord_of([px, py, prev_pos[2]]);
            let Some(tile) = self.tiles.get(&tc) else {
                return false;
            };
            let (gx, gy) = tile.world_to_col(px, py);
            let Some(ci) = tile.col_index(gx, gy) else {
                return false;
            };
            let found = tile.columns[ci]
                .iter()
                .filter_map(|&nid| {
                    let n = tile.nodes[nid];
                    if n.enabled && tile.compatible_step(prev_pos[2], n.pos[2]) {
                        Some((TileNodeId { tile: tc, local: nid }, n.pos))
                    } else {
                        None
                    }
                })
                .min_by(|(_, pa), (_, pb)| {
                    (pa[2] - prev_pos[2])
                        .abs()
                        .total_cmp(&(pb[2] - prev_pos[2]).abs())
                });
            let Some((next_id, next_pos)) = found else {
                return false;
            };
            if let Some(prev) = prev_id {
                if prev != next_id {
                    if prev.tile == next_id.tile {
                        let pt = &self.tiles[&prev.tile];
                        if let Some(edge) = pt.edges[prev.local].iter().find(|e| e.to == next_id.local) {
                            if !edge.door_refs.iter().all(|&d| door_passable(d)) {
                                return false;
                            }
                        } else {
                            let pn = pt.nodes[prev.local];
                            let nn = pt.nodes[next_id.local];
                            if (nn.gx - pn.gx).abs() <= 1 && (nn.gy - pn.gy).abs() <= 1 {
                                return false;
                            }
                        }
                    } else if let Some(seam) = self
                        .seam_edges
                        .get(&prev)
                        .and_then(|s| s.iter().find(|e| e.to == next_id))
                    {
                        if !seam.door_refs.iter().all(|&d| door_passable(d)) {
                            return false;
                        }
                    } else {
                        return false;
                    }
                    if edge_blocked(prev_pos, next_pos) {
                        return false;
                    }
                }
            }
            prev_pos = next_pos;
            prev_id = Some(next_id);
        }
        (prev_pos[2] - b[2]).abs() <= self.config.max_drop_down
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepting_snap_preserves_ranked_prefix_and_rejection_limit() {
        let mesh = RuntimeNavMesh::bake(
            Space::Interior(17),
            [0., 0., -20.],
            [768., 768., 300.],
            BakeConfig::default(),
            |_, _, _, _| vec![SurfaceHit::new(0., 1.), SurfaceHit::new(200., 1.)],
        );
        // Include ties between layers and positions, and a partially filled prefix.
        for radius in [0., 36., 384.] {
            let pos = [384., 384., 100.];
            let mut ranked: Vec<_> = mesh.nodes.iter().enumerate()
                .filter(|(id, n)| n.enabled && !mesh.edges[*id].is_empty() && hdist(pos, n.pos) <= radius)
                .map(|(id, n)| (id, hdist(pos, n.pos) + 2.5 * (pos[2] - n.pos[2]).abs()))
                .collect();
            ranked.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
            if radius > 100. {
                assert!(ranked.len() > 16);
            }
            // With reject == 16, the next candidate would be accepted if probed.
            ranked.truncate(16);
            assert_eq!(ranked.is_empty(), radius == 0.);
            for reject in 0..=ranked.len() {
                let seen = std::cell::Cell::new(0);
                let result = mesh.snap_within_accepting(pos, radius, 112., true, &|point| {
                    let i = seen.get();
                    assert_eq!(point, mesh.nodes[ranked[i].0].pos);
                    seen.set(i + 1);
                    i == reject
                });
                assert_eq!(result, ranked.get(reject).map(|entry| entry.0));
                assert_eq!(seen.get(), (reject + 1).min(ranked.len()));
            }
        }
    }

    #[test]
    fn tiled_search_rechecks_portals_and_limits_on_each_query() {
        let mesh = TiledRuntimeNavMesh::bake_bounds(
            Space::World(17),
            [-480., 0., 0.],
            [479., 479., 0.],
            480.,
            BakeConfig::default(),
            |_, _, _, _| vec![SurfaceHit::new(0., 1.)],
            |a, b| (a[0] < 0.) == (b[0] < 0.) || (180.0..=300.).contains(&a[1]),
            |_| true,
            &[DoorPortalVolume {
                door_ref: 42,
                pos: [0., 240., 0.],
                radius: 90.,
                half_height: 64.,
            }],
        );
        let query = |keyed, blocked, limit| {
            mesh.find_path_with_policy(
                [-372., 84., 0.],
                [372., 84., 0.],
                limit,
                |id| keyed && id == 42,
                |a, b| blocked && (a[0] < 0.) != (b[0] < 0.),
                |_, _| true,
            )
        };
        let route = query(true, false, 2048).unwrap();
        assert!(route.expanded > 1);
        assert!(route.points.windows(2).any(|w| {
            w[0][0] < 0. && w[1][0] >= 0. && (180.0..=300.).contains(&w[0][1])
        }));
        for (keyed, blocked) in [(false, false), (true, true)] {
            assert!(matches!(
                query(keyed, blocked, 2048),
                Err(PathError::Unreachable { expanded }) if expanded > 0
            ));
        }
        assert_eq!(
            query(true, false, route.expanded - 1),
            Err(PathError::TooFar { expanded: route.expanded })
        );
        assert_eq!(query(true, false, route.expanded), Ok(route));
    }

    #[test]
    fn oblivion_nav_mode_parsing_and_cycling() {
        assert_eq!(OblivionNavMode::default(), OblivionNavMode::ClassicPgrd);
        assert_eq!(OblivionNavMode::from_u8(99), OblivionNavMode::ClassicPgrd);
        assert_eq!(OblivionNavMode::parse_str("classic"), Some(OblivionNavMode::ClassicPgrd));
        assert_eq!(OblivionNavMode::parse_str("HYBRID"), Some(OblivionNavMode::Hybrid));
        assert_eq!(OblivionNavMode::parse_str("navmesh"), Some(OblivionNavMode::RuntimeNavMesh));
        assert_eq!(OblivionNavMode::parse_str("runtime-navmesh"), Some(OblivionNavMode::RuntimeNavMesh));
        assert_eq!(OblivionNavMode::parse_str("bogus"), None);

        let m = OblivionNavMode::ClassicPgrd;
        assert_eq!(m.step(1), OblivionNavMode::Hybrid);
        assert_eq!(m.step(2), OblivionNavMode::RuntimeNavMesh);
        assert_eq!(m.step(3), OblivionNavMode::ClassicPgrd);
        assert_eq!(m.step(-1), OblivionNavMode::RuntimeNavMesh);
        for mode in OblivionNavMode::ALL {
            assert_eq!(OblivionNavMode::from_u8(mode.to_u8()), mode);
            assert_eq!(OblivionNavMode::parse_str(mode.cli_name()), Some(mode));
        }
    }

    #[test]
    fn multi_level_stairs_and_balcony_route_without_flattening() {
        // Synthetic 2-story interior:
        // - Ground floor at z=0 over x in [0, 480], y in [0, 384]
        // - Upper balcony at z=160 over x in [240, 480], y in [0, 384] (overlaps ground floor!)
        // - 42° staircase along y in [288, 384], x in [48, 240] rising smoothly from z=0 to z=160
        let space = Space::Interior(0x1001);
        let cfg = BakeConfig::default();
        let mesh = RuntimeNavMesh::bake(space, [0.0, 0.0, 0.0], [480.0, 384.0, 200.0], cfg, |x, y, _, _| {
            let mut hits = vec![SurfaceHit::new(0.0, 1.0)];
            if x >= 240.0 && y <= 384.0 {
                hits.push(SurfaceHit::new(160.0, 1.0));
                hits.push(SurfaceHit::new(156.0, -1.0));
            }
            if y >= 288.0 && (48.0..=240.0).contains(&x) {
                let t = ((x - 48.0) / (240.0 - 48.0)).clamp(0.0, 1.0);
                let z = t * 160.0;
                hits.push(SurfaceHit::new(z, 0.8));
            }
            hits
        });

        let stacked_cols = (0..mesh.width)
            .flat_map(|gx| (0..mesh.height).map(move |gy| (gx, gy)))
            .filter(|&(gx, gy)| {
                mesh.col_index(gx, gy)
                    .is_some_and(|ci| mesh.columns[ci].len() >= 2)
            })
            .count();
        assert!(stacked_cols > 0, "expected 2.5D stacked multi-level spans under balcony");

        let start = [384.0, 96.0, 0.0];
        let goal = [384.0, 96.0, 160.0];
        let path = mesh
            .find_path(start, goal, 50_000, |_, _| true)
            .expect("2.5D runtime navmesh must route up 42 deg stairs to overlapping upper floor");
        assert!(path.points.len() >= 3, "must travel via stairs, not teleport straight up: {:?}", path.points);
        assert!(
            path.points.iter().any(|p| p[1] >= 260.0),
            "path must visit the northern staircase (y >= 260): {:?}",
            path.points
        );
        assert!((path.points.first().unwrap()[2] - 0.0).abs() < 1.0);
        assert!((path.points.last().unwrap()[2] - 160.0).abs() < 1.0);
    }

    #[test]
    fn pillar_narrow_doorway_and_dynamic_secret_wall_rebake() {
        let space = Space::Interior(0x2002);
        let cfg = BakeConfig {
            cell_size: 24.0,
            ..Default::default()
        };
        let sampler = |wall_closed: bool| {
            move |x: f32, y: f32, _: f32, _: f32| -> Vec<SurfaceHit> {
                let mut hits = vec![SurfaceHit::new(0.0, 1.0)];
                if (96.0..=144.0).contains(&x) && (96.0..=192.0).contains(&y) {
                    hits.push(SurfaceHit::new(180.0, 0.0));
                    hits.push(SurfaceHit::new(60.0, 0.0));
                }
                if (216.0..=264.0).contains(&x) {
                    let in_doorway = (108.0..=180.0).contains(&y);
                    if !in_doorway || wall_closed {
                        hits.push(SurfaceHit::new(180.0, 0.0));
                        hits.push(SurfaceHit::new(60.0, 0.0));
                    }
                }
                hits
            }
        };

        let mut mesh = RuntimeNavMesh::bake(
            space,
            [0.0, 0.0, 0.0],
            [480.0, 288.0, 200.0],
            cfg,
            sampler(true),
        );

        let start = [48.0, 144.0, 0.0];
        let goal = [420.0, 144.0, 0.0];
        assert!(matches!(
            mesh.find_path(start, goal, 10_000, |_, _| true),
            Err(PathError::Unreachable { .. })
        ));

        let rebaked = mesh.rebake_region([192.0, 96.0], [288.0, 192.0], sampler(false));
        assert!(rebaked > 0 && rebaked < mesh.column_count());

        let path = mesh
            .find_path(start, goal, 10_000, |a, b| {
                let steps = 8;
                for i in 1..steps {
                    let t = i as f32 / steps as f32;
                    let px = a[0] + (b[0] - a[0]) * t;
                    let py = a[1] + (b[1] - a[1]) * t;
                    if (96.0..=144.0).contains(&px) && (96.0..=192.0).contains(&py) {
                        return false;
                    }
                }
                true
            })
            .expect("opened secret doorway must become immediately pathable after rebake");
        assert!(path.points.len() >= 3);
        assert!(path.points.iter().all(|p| !((96.0..=144.0).contains(&p[0]) && (96.0..=192.0).contains(&p[1]))));
    }

    #[test]
    fn table_42u_is_never_climbed_even_in_large_room_and_no_max_step_inflation() {
        // Large room exceeding max_columns AND containing a 42u table in the center:
        // `max_step_up` must stay locked <= HARD_MAX_STEP_UP (30u) — NEVER inflating to 72u!
        let space = Space::Interior(0x3003);
        let cfg = BakeConfig {
            cell_size: 24.0,
            max_step_up: 72.0, // Attempted over-permissive value must be hard-clamped to 30u!
            max_columns: 256,  // Force single-grid cell_size expansion to prove max_step_up NEVER inflates!
            ..Default::default()
        };
        let mesh = RuntimeNavMesh::bake(
            space,
            [0.0, 0.0, 0.0],
            [800.0, 600.0, 160.0],
            cfg,
            |x, y, _, _| {
                let mut hits = vec![SurfaceHit::new(0.0, 1.0)];
                if (300.0..=500.0).contains(&x) && (200.0..=400.0).contains(&y) {
                    // 42u-tall table (higher than CharacterParams.stair_step_height 34u!)
                    hits.push(SurfaceHit::new(42.0, 1.0));
                    hits.push(SurfaceHit::new(38.0, -1.0));
                }
                hits
            },
        );
        assert!(
            mesh.config().max_step_up <= HARD_MAX_STEP_UP,
            "max_step_up must never inflate above HARD_MAX_STEP_UP: {}",
            mesh.config().max_step_up
        );

        let around = mesh
            .find_path([80.0, 300.0, 0.0], [720.0, 300.0, 0.0], 20_000, |_, _| true)
            .expect("must walk around 42u table");
        assert!(
            around.points.iter().all(|p| p[2] < 10.0),
            "must NEVER climb onto 42u table: {:?}",
            around.points
        );
    }

    #[test]
    fn erosion_keeps_72u_doorway_passable_while_sealing_32u_table_gap() {
        // Hall x in [0, 480], y in [0, 320], split by a barrier at x in [210, 270] with TWO openings:
        // - North opening (y in [224, 256]): 32u narrow gap between two tables (TOO NARROW for r=22u!)
        // - South opening (y in [44, 116]): 72u full doorway (PASSABLE for r=22u!)
        let space = Space::Interior(0x4004);
        let cfg = BakeConfig {
            cell_size: 20.0,
            agent_radius: 22.0,
            ..Default::default()
        };
        let is_solid = |x: f32, y: f32| -> bool {
            if !(210.0..=270.0).contains(&x) {
                return false;
            }
            let in_south_door = (44.0..=116.0).contains(&y);
            let in_north_gap = (224.0..=256.0).contains(&y);
            !in_south_door && !in_north_gap
        };
        // Exact capsule radius check (circle vs solid barrier slab).
        let capsule_clear = |p: [f32; 3]| -> bool {
            let r = cfg.agent_radius;
            for sy in [-r, -r * 0.5, 0.0, r * 0.5, r] {
                for sx in [-r, 0.0, r] {
                    if sx * sx + sy * sy <= r * r + 1.0 && is_solid(p[0] + sx, p[1] + sy) {
                        return false;
                    }
                }
            }
            true
        };

        let mesh = RuntimeNavMesh::bake_with_clearance_and_doors(
            space,
            [0.0, 0.0, 0.0],
            [480.0, 320.0, 128.0],
            cfg,
            |x, y, _, _| {
                let mut hits = vec![SurfaceHit::new(0.0, 1.0)];
                if is_solid(x, y) {
                    hits.push(SurfaceHit::new(160.0, 0.0));
                    hits.push(SurfaceHit::new(50.0, 0.0));
                }
                hits
            },
            |_, _| true,
            capsule_clear,
            &[],
        );

        // Start directly in front of the 32u north gap; goal directly behind it!
        // Because the 32u gap was eroded shut, the path MUST detour south through the 72u doorway!
        let path = mesh
            .find_path([120.0, 240.0, 0.0], [360.0, 240.0, 0.0], 20_000, |a, b| {
                // Reject chords crossing the solid barrier.
                for i in 1..16 {
                    let t = i as f32 / 16.0;
                    let x = a[0] + (b[0] - a[0]) * t;
                    let y = a[1] + (b[1] - a[1]) * t;
                    if !capsule_clear([x, y, 0.0]) {
                        return false;
                    }
                }
                true
            })
            .expect("72u south doorway must remain passable after erosion");

        // Verify the segment crossing the barrier at x=240 passes squarely through the 72u south
        // doorway (`y in [44, 116]`), NOT through the eroded 32u north gap (`y in [224, 256]`)!
        let crossings: Vec<f32> = path
            .points
            .windows(2)
            .filter_map(|w| {
                let (a, b) = (w[0], w[1]);
                let lo = a[0].min(b[0]);
                let hi = a[0].max(b[0]);
                if lo <= 240.0 && hi >= 240.0 && (b[0] - a[0]).abs() > 1e-3 {
                    let t = (240.0 - a[0]) / (b[0] - a[0]);
                    Some(a[1] + (b[1] - a[1]) * t)
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(crossings.len(), 1, "expected exactly one barrier crossing: {:?}", path.points);
        assert!(
            (44.0..=116.0).contains(&crossings[0]),
            "barrier crossing y={:.1} must lie inside 72u south doorway [44..116], not 32u north gap: {:?}",
            crossings[0],
            path.points
        );
        // Verify ZERO enabled spans remain inside the 32u gap [210..270, 224..256].
        let leaked_in_gap = mesh
            .nodes()
            .iter()
            .filter(|n| {
                n.enabled
                    && (210.0..=270.0).contains(&n.pos[0])
                    && (224.0..=256.0).contains(&n.pos[1])
            })
            .count();
        assert_eq!(leaked_in_gap, 0, "32u narrow gap must be completely eroded shut");
        // Verify Chamfer clearance_units grows away from walls.
        assert!(
            mesh.nodes().iter().any(|n| n.enabled && n.clearance_units >= 40),
            "open floor spans must accumulate Chamfer clearance_units"
        );
    }

    #[test]
    fn door_neutral_mesh_isolates_keyed_vs_unkeyed_actors_and_respects_blocked_edges() {
        // Two routes across a dividing wall at x in [216, 264]:
        // - North doorway (y in [216, 288]): locked door 0xD001
        // - South doorway (y in [48, 120]): open unlocked archway (no door)
        let space = Space::Interior(0x5005);
        let cfg = BakeConfig {
            cell_size: 24.0,
            ..Default::default()
        };
        let door_vol = DoorPortalVolume {
            door_ref: 0xD001,
            pos: [240.0, 252.0, 64.0],
            radius: 44.0,
            half_height: 96.0,
        };
        let mesh = RuntimeNavMesh::bake_with_clearance_and_doors(
            space,
            [0.0, 0.0, 0.0],
            [480.0, 336.0, 128.0],
            cfg,
            |x, y, _, _| {
                let mut hits = vec![SurfaceHit::new(0.0, 1.0)];
                if (216.0..=264.0).contains(&x) {
                    let north_door = (216.0..=288.0).contains(&y);
                    let south_arch = (48.0..=120.0).contains(&y);
                    if !north_door && !south_arch {
                        hits.push(SurfaceHit::new(160.0, 0.0));
                        hits.push(SurfaceHit::new(40.0, 0.0));
                    }
                }
                hits
            },
            |_, _| true,
            |_| true,
            &[door_vol],
        );

        let start = [80.0, 252.0, 0.0];
        let goal = [400.0, 252.0, 0.0];

        // 1. Actor A (HAS key for door 0xD001): walks straight through the north door!
        let path_a = mesh
            .find_path_with_policy(start, goal, 20_000, |d| d == 0xD001, |_, _| false, |_, _| true)
            .expect("keyed Actor A must traverse north door");
        assert!(
            path_a.points.iter().all(|p| p[1] > 180.0),
            "keyed Actor A should walk directly through north door: {:?}",
            path_a.points
        );

        // 2. Actor B (NO key for door 0xD001) on the EXACT SAME baked mesh: zero cache poisoning!
        //    Must detour south through the open archway!
        let path_b = mesh
            .find_path_with_policy(start, goal, 20_000, |_| false, |_, _| false, |_, _| true)
            .expect("unkeyed Actor B must detour via south arch on same shared mesh");
        assert!(
            path_b.points.iter().any(|p| p[1] < 130.0),
            "unkeyed Actor B must NOT pass locked door 0xD001: {:?}",
            path_b.points
        );

        // 3. Even for Actor A, if the north doorway segment is recorded in `blocked_edges`,
        //    retry detours cleanly through the south arch instead of infinite-looping!
        let path_retry = mesh
            .find_path_with_policy(
                start,
                goal,
                20_000,
                |d| d == 0xD001,
                |u, v| {
                    let mid_x = (u[0] + v[0]) * 0.5;
                    let mid_y = (u[1] + v[1]) * 0.5;
                    (200.0..=280.0).contains(&mid_x) && mid_y > 190.0
                },
                |_, _| true,
            )
            .expect("blocked_edges must force detour through south arch");
        assert!(
            path_retry.points.iter().any(|p| p[1] < 130.0),
            "blocked_edges must prevent re-picking blocked north passage: {:?}",
            path_retry.points
        );
    }

    #[test]
    fn parallel_tiles_preserve_order_clearance_doors_and_seams() {
        let mut serial = TiledRuntimeNavMesh::new(Space::World(111), 512., BakeConfig::default());
        let mut parallel = serial.clone();
        let doors = [DoorPortalVolume {
            door_ref: 456,
            pos: [0., 240., 0.],
            radius: 53.,
            half_height: 64.,
        }];
        let mut sample = |x: f32, y: f32, _: f32, _: f32| {
            let mut hits = vec![SurfaceHit::new(x * 0.03, 1.)];
            if y > 150. {
                hits.push(SurfaceHit::new(200., 1.));
            }
            hits
        };
        let mut edge = |a: [f32; 3], b: [f32; 3]| !(a[0] < 90. && b[0] >= 90. && a[1] < 300.);
        let mut clear = |p: [f32; 3]| p[0].abs() > 30. || p[1] > 100.;
        for tx in [-1, 0, 1, 0] {
            let tc = TileCoord { tx, ty: 0 };
            serial.bake_tile(tc, -50., 500., &mut sample, &mut edge, &mut clear, &doors);
            parallel.bake_tile_parallel(tc, -50., 500., sample, edge, clear, &doors);
            assert_eq!(serial.seam_edges, parallel.seam_edges);
            for (key, tile) in &serial.tiles {
                let other = &parallel.tiles[key];
                assert_eq!(tile.nodes, other.nodes);
                assert_eq!(tile.edges, other.edges);
                assert_eq!(tile.columns, other.columns);
            }
        }
        assert!(serial.seam_edge_count() > 0);
    }

    #[test]
    fn tiled_runtime_navmesh_stitches_borders_without_inflation_or_seam_wall_penalty() {
        // Large 2x2 tiled space covering [0..1536, 0..1536] baked at fixed 24u spacing
        // across 4 stitched tiles (tile_size = 768u, 32x32 cols each).
        // Includes a wall across x=768 (right on the tile border!) with a doorway at y in [672, 864]
        // and a 42° staircase climbing across the y=768 tile border!
        let space = Space::World(0x6006);
        let cfg = BakeConfig {
            cell_size: 24.0,
            max_step_up: 30.0,
            ..Default::default()
        };
        let tiled = TiledRuntimeNavMesh::bake_bounds(
            space,
            [0.0, 0.0, 0.0],
            [1535.0, 1535.0, 200.0],
            768.0,
            cfg,
            |x, y, _, _| {
                // Smooth gentle hill climbing along Y across the tile seam at y=768
                let z = if (600.0..=960.0).contains(&y) {
                    ((y - 600.0) / 360.0) * 144.0
                } else if y > 960.0 {
                    144.0
                } else {
                    0.0
                };
                let mut hits = vec![SurfaceHit::new(z, 0.92)];
                // Solid north-south wall sitting near x=768 except doorway y in [672, 864]
                if (744.0..=792.0).contains(&x) && !(672.0..=864.0).contains(&y) {
                    hits.push(SurfaceHit::new(z + 180.0, 0.0));
                    hits.push(SurfaceHit::new(z + 40.0, 0.0));
                }
                hits
            },
            |_, _| true,
            |_| true,
            &[],
        );

        assert_eq!(tiled.tile_count(), 4);
        assert!(tiled.seam_edge_count() > 0, "adjacent tiles must stitch seam edges");
        assert_eq!(tiled.config().cell_size, 24.0, "tiled bake must never inflate cell_size");
        assert!(tiled.config().max_step_up <= HARD_MAX_STEP_UP);

        // Verify open-floor spans on the tile seam at y=768 (e.g. x=300) were NOT falsely
        // marked as boundary walls (`clearance_units == 0`) after stitching!
        let tile_sw = tiled.tile(TileCoord { tx: 0, ty: 0 }).unwrap();
        let seam_span = tile_sw
            .nodes()
            .iter()
            .find(|n| n.enabled && (n.pos[0] - 300.0).abs() <= 24.0 && n.gy == tile_sw.height - 1)
            .expect("open seam span on north border of SW tile");
        assert!(
            seam_span.clearance_units >= 24,
            "stitched open tile seam must not receive artificial wall clearance_units=0, got {}",
            seam_span.clearance_units
        );

        // Route from SW tile (200, 200, 0) across BOTH tile borders (x=768 & y=768)
        // up the hill and through the border doorway to NE tile (1300, 1300, 144)!
        let path = tiled
            .find_path([200.0, 200.0, 0.0], [1300.0, 1300.0, 144.0], 80_000, |_, _| true)
            .expect("multi-tile path across stitched x=768 and y=768 seams must succeed");
        assert!((path.points.first().unwrap()[2] - 0.0).abs() < 1.0);
        assert!((path.points.last().unwrap()[2] - 144.0).abs() < 1.0);
        assert!(
            path.points.iter().any(|p| (700.0..=840.0).contains(&p[0]) && (650.0..=880.0).contains(&p[1])),
            "path must traverse the tile-border doorway cleanly: {:?}",
            path.points
        );
    }

    #[test]
    fn same_span_and_endpoint_connectors_enforce_clear_blocked_and_door_policies() {
        // Test BOTH `RuntimeNavMesh` and `TiledRuntimeNavMesh`:
        // 1. Two distinct endpoints snapping to the EXACT same span node must reject when
        //    `segment_clear` is false, `edge_blocked` is true, or an unauthorized door sits
        //    on the segment — and succeed on the open control!
        // 2. Endpoint connectors (`from -> start_pos` and `goal_pos -> to`) across a sealed
        //    wall or locked door must reject instead of bypassing policy!
        let space = Space::Interior(0x7007);
        let cfg = BakeConfig {
            cell_size: 24.0,
            ..Default::default()
        };
        let door = DoorPortalVolume {
            door_ref: 0xD701,
            pos: [108.0, 108.0, 64.0],
            radius: 28.0,
            half_height: 96.0,
        };
        let sampler = |_: f32, _: f32, _: f32, _: f32| vec![SurfaceHit::new(0.0, 1.0)];
        let single = RuntimeNavMesh::bake_with_clearance_and_doors(
            space,
            [0.0, 0.0, 0.0],
            [240.0, 240.0, 128.0],
            cfg,
            sampler,
            |_, _| true,
            |_| true,
            &[door],
        );
        let tiled = TiledRuntimeNavMesh::bake_bounds(
            space,
            [0.0, 0.0, 0.0],
            [240.0, 240.0, 128.0],
            144.0,
            cfg,
            sampler,
            |_, _| true,
            |_| true,
            &[door],
        );

        // Endpoints snapping to the exact same span around (108, 108, 0) (col (4,4)):
        let a = [102.0, 108.0, 0.0];
        let b = [114.0, 108.0, 0.0];
        assert_eq!(single.snap_node(a), single.snap_node(b));
        assert_eq!(tiled.snap_node(a), tiled.snap_node(b));

        // 1a. segment_clear == false -> Unreachable on both single & tiled!
        assert!(matches!(
            single.find_path_with_policy(a, b, 10_000, |_| true, |_, _| false, |_, _| false),
            Err(PathError::Unreachable { .. })
        ));
        assert!(matches!(
            tiled.find_path_with_policy(a, b, 10_000, |_| true, |_, _| false, |_, _| false),
            Err(PathError::Unreachable { .. })
        ));
        // 1b. edge_blocked == true -> Unreachable!
        assert!(matches!(
            single.find_path_with_policy(a, b, 10_000, |_| true, |_, _| true, |_, _| true),
            Err(PathError::Unreachable { .. })
        ));
        assert!(matches!(
            tiled.find_path_with_policy(a, b, 10_000, |_| true, |_, _| true, |_, _| true),
            Err(PathError::Unreachable { .. })
        ));
        // 1c. Locked door portal crossing the same-span segment -> Unreachable!
        assert!(matches!(
            single.find_path_with_policy(a, b, 10_000, |_| false, |_, _| false, |_, _| true),
            Err(PathError::Unreachable { .. })
        ));
        assert!(matches!(
            tiled.find_path_with_policy(a, b, 10_000, |_| false, |_, _| false, |_, _| true),
            Err(PathError::Unreachable { .. })
        ));
        // 1d. Open control -> Succeeds!
        assert!(single
            .find_path_with_policy(a, b, 10_000, |d| d == 0xD701, |_, _| false, |_, _| true)
            .is_ok());
        assert!(tiled
            .find_path_with_policy(a, b, 10_000, |d| d == 0xD701, |_, _| false, |_, _| true)
            .is_ok());

        // 2. Endpoint connectors across a sealed wall separating the baked mesh (`x <= 288` for tiled)
        //    from off-mesh endpoints (`sealed_start` at `x = -30` behind `wall_left = -10`, and
        //    `sealed_goal` at `x = 320` behind `wall_right = 295`) MUST reject cleanly!
        let start = [36.0, 36.0, 0.0];
        let open_goal = [228.0, 200.0, 0.0];
        let sealed_start = [-30.0, 36.0, 0.0];
        let sealed_goal = [320.0, 200.0, 0.0];
        let crosses_x = |p0: [f32; 3], p1: [f32; 3], wx: f32| {
            (p0[0] < wx && p1[0] >= wx) || (p1[0] < wx && p0[0] >= wx)
        };
        let not_crossing_walls = |p0: [f32; 3], p1: [f32; 3]| {
            !crosses_x(p0, p1, -10.0) && !crosses_x(p0, p1, 295.0)
        };
        // Positive open control succeeds.
        assert!(single
            .find_path_with_policy(
                start,
                open_goal,
                10_000,
                |_| true,
                |_, _| false,
                not_crossing_walls
            )
            .is_ok());
        assert!(tiled
            .find_path_with_policy(
                start,
                open_goal,
                10_000,
                |_| true,
                |_, _| false,
                not_crossing_walls
            )
            .is_ok());
        // Sealed goal connector fails on both single and tiled meshes!
        assert!(matches!(
            single.find_path_with_policy(
                start,
                sealed_goal,
                10_000,
                |_| true,
                |_, _| false,
                not_crossing_walls
            ),
            Err(PathError::Unreachable { .. })
        ));
        assert!(matches!(
            tiled.find_path_with_policy(
                start,
                sealed_goal,
                10_000,
                |_| true,
                |_, _| false,
                not_crossing_walls
            ),
            Err(PathError::Unreachable { .. })
        ));
        // Sealed start connector fails on both single and tiled meshes!
        assert!(matches!(
            single.find_path_with_policy(
                sealed_start,
                open_goal,
                10_000,
                |_| true,
                |_, _| false,
                not_crossing_walls
            ),
            Err(PathError::Unreachable { .. })
        ));
        assert!(matches!(
            tiled.find_path_with_policy(
                sealed_start,
                open_goal,
                10_000,
                |_| true,
                |_, _| false,
                not_crossing_walls
            ),
            Err(PathError::Unreachable { .. })
        ));
    }

    #[test]
    fn overlapping_double_door_leaves_require_both_keys_independent_of_insertion_order() {
        // Two overlapping double-door leaves in a doorway sitting directly across a tile seam (x=192):
        // Leaf A (`0xD101`) and Leaf B (`0xD102`) both overlap the center passage!
        // An actor with ONLY one key must NEVER pass, regardless of whether [A, B] or [B, A]
        // was supplied at bake/tag time (both single-grid and tiled seam)!
        let space = Space::Interior(0x8008);
        let cfg = BakeConfig {
            cell_size: 24.0,
            ..Default::default()
        };
        let leaf_a = DoorPortalVolume {
            door_ref: 0xD101,
            pos: [192.0, 144.0, 64.0],
            radius: 44.0,
            half_height: 96.0,
        };
        let leaf_b = DoorPortalVolume {
            door_ref: 0xD102,
            pos: [192.0, 144.0, 64.0],
            radius: 44.0,
            half_height: 96.0,
        };
        let sampler = |x: f32, y: f32, _: f32, _: f32| {
            let mut hits = vec![SurfaceHit::new(0.0, 1.0)];
            // Solid dividing wall at x in [168, 216] except doorway y in [108, 180]
            if (168.0..=216.0).contains(&x) && !(108.0..=180.0).contains(&y) {
                hits.push(SurfaceHit::new(160.0, 0.0));
                hits.push(SurfaceHit::new(40.0, 0.0));
            }
            hits
        };
        let start = [72.0, 144.0, 0.0];
        let goal = [312.0, 144.0, 0.0];

        for order in [[leaf_a, leaf_b], [leaf_b, leaf_a]] {
            let tiled = TiledRuntimeNavMesh::bake_bounds(
                space,
                [0.0, 0.0, 0.0],
                [383.0, 287.0, 128.0],
                192.0,
                cfg,
                sampler,
                |_, _| true,
                |_| true,
                &order,
            );
            // Key A only -> blocked by Leaf B!
            assert!(
                tiled
                    .find_path_with_policy(start, goal, 20_000, |d| d == 0xD101, |_, _| false, |_, _| true)
                    .is_err(),
                "actor with only leaf A key must be blocked by overlapping leaf B"
            );
            // Key B only -> blocked by Leaf A!
            assert!(
                tiled
                    .find_path_with_policy(start, goal, 20_000, |d| d == 0xD102, |_, _| false, |_, _| true)
                    .is_err(),
                "actor with only leaf B key must be blocked by overlapping leaf A"
            );
            // Both keys -> passes cleanly on the exact same baked mesh!
            assert!(
                tiled
                    .find_path_with_policy(
                        start,
                        goal,
                        20_000,
                        |d| d == 0xD101 || d == 0xD102,
                        |_, _| false,
                        |_, _| true
                    )
                    .is_ok(),
                "actor with both overlapping leaf keys must traverse cleanly"
            );
        }
    }

    #[test]
    fn tiled_total_edge_and_span_counts_are_invariant_across_tile_insertion_orders() {
        let space = Space::Interior(0x9009);
        let cfg = BakeConfig {
            cell_size: 24.0,
            ..Default::default()
        };
        let coords = [
            TileCoord { tx: 0, ty: 0 },
            TileCoord { tx: 1, ty: 0 },
            TileCoord { tx: 0, ty: 1 },
            TileCoord { tx: 1, ty: 1 },
        ];
        let orders = [
            [coords[0], coords[1], coords[2], coords[3]],
            [coords[3], coords[2], coords[1], coords[0]],
            [coords[1], coords[2], coords[3], coords[0]],
        ];
        let mut results = Vec::new();
        for order in orders {
            let mut tiled = TiledRuntimeNavMesh::new(space, 192.0, cfg);
            let mut sampler = |_: f32, _: f32, _: f32, _: f32| vec![SurfaceHit::new(0.0, 1.0)];
            let mut edge_clear = |_: [f32; 3], _: [f32; 3]| true;
            let mut span_clear = |_: [f32; 3]| true;
            for tc in order {
                tiled.bake_tile(
                    tc,
                    -64.0,
                    256.0,
                    &mut sampler,
                    &mut edge_clear,
                    &mut span_clear,
                    &[],
                );
            }
            let local_sum: usize = coords
                .iter()
                .map(|c| tiled.tile(*c).unwrap().edge_count())
                .sum();
            assert_eq!(tiled.total_edge_count(), local_sum + tiled.seam_edge_count());
            assert!(tiled.seam_edge_count() > 0);
            results.push((tiled.span_count(), tiled.seam_edge_count(), tiled.total_edge_count()));
        }
        assert_eq!(results[0], results[1]);
        assert_eq!(results[0], results[2]);
    }

    #[test]
    fn t98_parallel_erosion_matches_serial_bit_for_bit() {
        let space = Space::Interior(0x9098);
        let cfg = BakeConfig {
            cell_size: 20.0,
            agent_radius: 19.0,
            ..Default::default()
        };
        let tc = TileCoord { tx: 0, ty: 0 };
        let sample = |wx: f32, wy: f32, _zl: f32, _zh: f32| {
            // Leave a thin central wall and corner alcove to exercise boundary erosion.
            if (190.0..=210.0).contains(&wx) && (80.0..=320.0).contains(&wy) {
                Vec::new()
            } else {
                vec![SurfaceHit::new(0.0, 1.0)]
            }
        };
        let edge_ok = |u: [f32; 3], v: [f32; 3]| (u[2] - v[2]).abs() <= 16.0;
        let span_ok = |p: [f32; 3]| (p[0] - 200.0).abs() > 26.0 || p[1] < 60.0 || p[1] > 340.0;

        let mut serial = TiledRuntimeNavMesh::new(space, 400.0, cfg);
        let mut s_sample = sample;
        let mut s_edge = edge_ok;
        let mut s_span = span_ok;
        serial.bake_tile(tc, -64.0, 256.0, &mut s_sample, &mut s_edge, &mut s_span, &[]);

        let mut parallel = TiledRuntimeNavMesh::new(space, 400.0, cfg);
        parallel.bake_tile_parallel(tc, -64.0, 256.0, sample, edge_ok, span_ok, &[]);

        let a = serial.tile(tc).unwrap();
        let b = parallel.tile(tc).unwrap();
        assert_eq!(a.nodes.len(), b.nodes.len());
        assert_eq!(a.span_count(), b.span_count());
        assert_eq!(a.edge_count(), b.edge_count());
        for (na, nb) in a.nodes.iter().zip(b.nodes.iter()) {
            assert_eq!(na.enabled, nb.enabled);
            assert_eq!(na.clearance, nb.clearance);
            assert_eq!(na.clearance_units, nb.clearance_units);
            assert_eq!(na.pos, nb.pos);
        }
        for (ea, eb) in a.edges.iter().zip(b.edges.iter()) {
            assert_eq!(ea.len(), eb.len());
            for (x, y) in ea.iter().zip(eb.iter()) {
                assert_eq!(x.to, y.to);
                assert_eq!(x.cost.to_bits(), y.cost.to_bits());
            }
        }
    }
}
