//! TES4 point navigation. Keep point indices separate from NAVM triangle IDs.
use crate::{
    graph::{door_lock, DoorEdge},
    Leg, NavGraph, Path, PathError, PathParams, Place, Space,
};
use fnv_esm::{LoadOrder, Schema};
use fnv_world::{
    fields::{winner, Fields},
    pathgrid::PathGrid,
    transform::{ref_rotation, transpose, Mat3},
    WorldIndex,
};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap, HashMap, HashSet};

/// Traversal cost multiplier favoring hand-placed / road points (`PGAG == 0`) over
/// Region Editor auto-generated wilderness points (`PGAG == 1`) [design].
pub const HAND_PLACED_COST_MULT: f32 = 0.85;

/// Traversal cost penalty for Region Editor auto-generated wilderness points
/// (`PGAG == 1`) so exterior travelers follow roads and bridges when available [design].
pub const AUTO_GENERATED_COST_MULT: f32 = 1.18;

/// Primary inter-cell `PGRI` border snap tolerance (matches 99.5% of links in
/// `Oblivion.esm`) [observed].
const PGRI_PRIMARY_SNAP_RADIUS: f32 = 16.0;

/// Fallback inter-cell `PGRI` border snap tolerance recovering slightly drifted
/// neighbor border points when no exact `< 16u` neighbor exists [design].
const PGRI_FALLBACK_SNAP_RADIUS: f32 = 32.0;

/// Extended door attachment fallback radius for large rooms or distant exterior
/// doors whose nearest `PGRD` point sits past `1024u` [design].
const DOOR_EXTENDED_SNAP_RADIUS: f32 = 2048.0;

type Pos = [f32; 3];
fn distance(a: Pos, b: Pos) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1]).hypot(a[2] - b[2])
}

fn distance_f64(a: Pos, b: Pos) -> f64 {
    let dx = f64::from(a[0]) - f64::from(b[0]);
    let dy = f64::from(a[1]) - f64::from(b[1]);
    let dz = f64::from(a[2]) - f64::from(b[2]);
    (dx * dx + dy * dy + dz * dz).sqrt()
}

/// Safe universal lower bound on quantized `PathGrids` edge cost per game unit for
/// `EdgePolicy::Allow` (`floor(max(13.6 * d, 1.0)) >= 6.79 * d` for every `d >= 0`).
const MIN_UNIVERSAL_COST_PER_UNIT: f64 = 6.79;
/// Tight upper cap on admissible single-space A* heuristic scale (`< 16 * 0.85 = 13.6`).
const MAX_ADMISSIBLE_COST_PER_UNIT: f64 = 13.58;

fn on_departing_edge(feet: Pos, seed: Pos, next: Pos) -> bool {
    // [design] Limit drift to eight game units in 3D, less than a body
    // radius. Require at least that much progress away from the anchor.
    const DRIFT: f32 = 8.;
    let length = distance(seed, next);
    if !length.is_finite() || length <= DRIFT {
        return false;
    }
    let dir: Pos = std::array::from_fn(|i| (next[i] - seed[i]) / length);
    let along: f32 = (0..3).map(|i| (feet[i] - seed[i]) * dir[i]).sum();
    (DRIFT..length).contains(&along)
        && distance(feet, std::array::from_fn(|i| seed[i] + along * dir[i])) <= DRIFT
}

fn bucket(p: Place) -> (Space, i32, i32) {
    (
        p.space,
        (p.pos[0] / 512.).floor() as i32,
        (p.pos[1] / 512.).floor() as i32,
    )
}

/// Per-edge routing decision returned by caller-supplied edge policies (e.g.
/// temporary `blocked_edges` avoidance or soft tight-corridor penalties) without
/// mutating or cloning the shared [`PathGrids`] graph [design].
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum EdgePolicy {
    /// Traverse with normal cost (`1.0x`).
    Allow,
    /// Traverse with an extra cost multiplier (`> 0.0`, e.g. `1.5` for a tight passage).
    Penalty(f32),
    /// Exclude this edge for the current search only.
    Block,
}

/// Placed TES4 `SBSP` SubSpace oriented bounding volume isolating pathgrid snapping
/// between disconnected chambers, balconies, and towers [documented: CS Wiki SubSpace].
///
/// [hypothesis: `SBSP` `DNAM` `(x, y, z)` stores full box dimensions centered at the
/// placed `REFR` position so `half_extents = 0.5 * DNAM * scale`; supported by a 42-cell
/// generic `Oblivion.esm` placement boundary check where `1.0 * DNAM` swallows entire
/// multi-room cells (`11/11`, `127/127` points) while `0.5 * DNAM * scale` cleanly
/// partitions rooms (`5/11`, `63/127`, `5/10`, `6/12`, `3/8` points)].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SubSpaceVolume {
    /// Unique identifier (placed `REFR` FormID or synthetic test ID).
    pub id: u32,
    pub space: Space,
    pub center: [f32; 3],
    /// Half-extents `(hx, hy, hz)` = `0.5 * DNAM * scale` [hypothesis].
    pub half_extents: [f32; 3],
    /// Inverse rotation matrix (`transpose(ref_rotation(angles))`) taking world delta -> local.
    pub inv_rotation: Mat3,
}

impl SubSpaceVolume {
    /// Constructs an oriented [`SubSpaceVolume`] from a placed `SBSP` reference's
    /// position, full `DNAM` dimensions, Euler rotation (radians), and scale.
    pub fn from_placement(
        id: u32,
        space: Space,
        center: [f32; 3],
        full_dims: [f32; 3],
        rotation_rad: [f32; 3],
        scale: f32,
    ) -> Self {
        let s = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        };
        let half_extents = [
            (full_dims[0].abs() * 0.5 * s).max(0.0),
            (full_dims[1].abs() * 0.5 * s).max(0.0),
            (full_dims[2].abs() * 0.5 * s).max(0.0),
        ];
        Self {
            id,
            space,
            center,
            half_extents,
            inv_rotation: transpose(&ref_rotation(rotation_rad)),
        }
    }

    /// Constructs an unrotated axis-aligned [`SubSpaceVolume`] from center and half-extents.
    pub const fn axis_aligned(
        id: u32,
        space: Space,
        center: [f32; 3],
        half_extents: [f32; 3],
    ) -> Self {
        Self {
            id,
            space,
            center,
            half_extents,
            inv_rotation: fnv_world::transform::IDENTITY,
        }
    }

    fn local_point(&self, pos: [f32; 3]) -> [f32; 3] {
        let d = [
            pos[0] - self.center[0],
            pos[1] - self.center[1],
            pos[2] - self.center[2],
        ];
        let m = &self.inv_rotation;
        [
            m[0] * d[0] + m[1] * d[1] + m[2] * d[2],
            m[3] * d[0] + m[4] * d[1] + m[5] * d[2],
            m[6] * d[0] + m[7] * d[1] + m[8] * d[2],
        ]
    }

    /// Returns `true` when world-space `pos` lies inside this SubSpace volume.
    pub fn contains(&self, pos: [f32; 3]) -> bool {
        if !pos.iter().all(|v| v.is_finite()) {
            return false;
        }
        let [lx, ly, lz] = self.local_point(pos);
        lx.abs() <= self.half_extents[0]
            && ly.abs() <= self.half_extents[1]
            && lz.abs() <= self.half_extents[2]
    }

    /// Returns `true` when the closed 3D segment `[a, b]` intersects this oriented box
    /// (Kay-Kajiya slab test in local rotated coordinates).
    pub fn intersects_segment(&self, a: [f32; 3], b: [f32; 3]) -> bool {
        if !a.iter().all(|v| v.is_finite()) || !b.iter().all(|v| v.is_finite()) {
            return false;
        }
        let la = self.local_point(a);
        let lb = self.local_point(b);
        let mut tmin = 0.0_f32;
        let mut tmax = 1.0_f32;
        for axis in 0..3 {
            let p0 = la[axis];
            let dir = lb[axis] - la[axis];
            let h = self.half_extents[axis];
            if dir.abs() < 1e-6 {
                if p0.abs() > h {
                    return false;
                }
            } else {
                let inv = 1.0 / dir;
                let mut t1 = (-h - p0) * inv;
                let mut t2 = (h - p0) * inv;
                if t1 > t2 {
                    std::mem::swap(&mut t1, &mut t2);
                }
                tmin = tmin.max(t1);
                tmax = tmax.min(t2);
                if tmin > tmax {
                    return false;
                }
            }
        }
        tmax >= 0.0 && tmin <= 1.0
    }

    fn volume_measure(&self) -> f32 {
        self.half_extents[0] * self.half_extents[1] * self.half_extents[2]
    }
}

#[derive(Default)]
pub struct PathGrids {
    nodes: Vec<Place>,
    edges: Vec<Vec<usize>>,
    reverse_edges: Vec<Vec<usize>>,
    /// Per node: whether it participates in at least one currently-enabled PGRD edge
    /// (incoming or outgoing) or load door, so start/goal snapping prefers connected
    /// nodes over isolated scraps.
    connected: Vec<bool>,
    /// Per node: `PGAG` auto-generated flag (`true` = wilderness auto-generated,
    /// `false` = hand-placed / road point).
    auto_generated: Vec<bool>,
    /// Per node: baseline enabled state from `PGRD` assembly (before runtime `PGRL` toggles).
    baseline_enabled: Vec<bool>,
    /// Per node: effective runtime enabled state after applying `PGRL` toggles.
    node_enabled: Vec<bool>,
    /// Per node: enclosing placed `SBSP` SubSpace ID, if any.
    subspace: Vec<Option<u32>>,
    /// Placed `SBSP` SubSpace volumes per [`Space`].
    subspaces: HashMap<Space, Vec<SubSpaceVolume>>,
    /// `PGRL` reference FormID -> global node indices controlled by that reference.
    pgrl_links: HashMap<u32, Vec<usize>>,
    /// Reverse map: global node index -> `PGRL` reference FormIDs linked to this node.
    node_pgrl_refs: HashMap<usize, Vec<u32>>,
    /// Active runtime `PGRL` reference toggle overrides (`ref_id -> enabled`).
    ref_toggles: HashMap<u32, bool>,
    /// Spaces that contain at least one authored `PGRD` node.
    space_has_pgrd: HashSet<Space>,
    /// Virtual portal nodes synthesized in `PGRD`-less spaces when load doors connect.
    virtual_portal_nodes: HashMap<Space, Vec<usize>>,
    buckets: HashMap<(Space, i32, i32), Vec<usize>>,
    doors: HashMap<usize, Vec<DoorEdge>>,
    transitions: HashMap<Space, Vec<(Place, Space, DoorEdge)>>,
    topology: std::sync::OnceLock<PortalTopology>,
    seams: usize,
    /// Weakly connected component ID per node over undirected `edges` + `reverse_edges`
    /// (ignoring runtime `PGRL` disable toggles). A sound superset for `!p.doors` reachability:
    /// differing IDs prove `Unreachable` in `O(1)` without searching the whole worldspace.
    wcc: Vec<u32>,
    /// Tarjan strongly connected component ID per node over directed `edges` (ignoring
    /// runtime `PGRL` disable toggles), emitted in reverse topological order so every
    /// directed edge `u -> v` satisfies `scc[u] >= scc[v]`. When `scc_valid` is true and
    /// `scc[start] < scc[end]`, no directed path can exist (`O(1)` rejection even for
    /// one-way `PGRI` border seams).
    scc: Vec<u32>,
    scc_valid: bool,
    /// Per-space admissible A* lower bound `scale` such that `scale * d_f64(u, v) <= cost(u, v)`
    /// for every directed edge `(u, v)` in that space under `EdgePolicy::Allow`.
    space_heuristic_scale: HashMap<Space, f64>,
    /// Monotonic generation bumped on every `PGRL` toggle, `SBSP` subspace, or `link_points`
    /// mutation so callers caching `PGRD` local legs can invalidate authoritatively.
    toggle_gen: u64,
}

/// One authored direction. No permissions, generated reverse exits or runtime state.
#[derive(Debug, Clone, Copy)]
pub struct PortalArc {
    pub source: Place,
    pub destination: Space,
    pub door: DoorEdge,
}

impl PortalArc {
    pub fn allowed(&self, p: &PathParams, nav: &NavGraph) -> bool {
        PathGrids::allowed(&self.door, p, nav)
    }
}

pub struct PortalTopology {
    pub epoch: u64,
    pub arcs: Vec<PortalArc>,
    outgoing: HashMap<Space, Vec<usize>>,
    incoming: HashMap<Space, Vec<usize>>,
}
impl PortalTopology {
    pub fn outgoing(&self, space: Space) -> &[usize] {
        self.outgoing.get(&space).map_or(&[], Vec::as_slice)
    }
    pub fn incoming(&self, space: Space) -> &[usize] {
        self.incoming.get(&space).map_or(&[], Vec::as_slice)
    }
}

impl PathGrids {
    /// This index lives exactly as long as the transition table. Dynamic
    /// point/partition changes invalidate prices via toggle_generation.
    pub fn portal_topology(&self) -> &PortalTopology {
        self.topology.get_or_init(|| {
            use std::sync::atomic::{AtomicU64, Ordering};
            static NEXT: AtomicU64 = AtomicU64::new(1);
            let mut arcs: Vec<_> = self
                .transitions
                .values()
                .flatten()
                .filter(|(a, _, d)| {
                    a.pos.iter().chain(&d.arrival).all(|x| x.is_finite())
                        && d.door_at.is_some_and(|p| p.iter().all(|x| x.is_finite()))
                })
                .map(|&(source, destination, door)| PortalArc {
                    source,
                    destination,
                    door,
                })
                .collect();
            arcs.sort_by_key(|a| (a.source.space, a.door.door, a.destination, a.door.to_door));
            let mut out = PortalTopology {
                epoch: NEXT.fetch_add(1, Ordering::Relaxed),
                arcs,
                outgoing: HashMap::new(),
                incoming: HashMap::new(),
            };
            for (i, a) in out.arcs.iter().enumerate() {
                out.outgoing.entry(a.source.space).or_default().push(i);
                out.incoming.entry(a.destination).or_default().push(i);
            }
            out
        })
    }

    /// Negative evidence only for directed, authored walking. A missing
    /// label (e.g. a virtual anchor) carries no connectivity information.
    pub fn regional_hint(&self, p: Place) -> Option<(u32, Option<u32>)> {
        let n = self.snap_query(p, "start").ok()?;
        Some((
            *self.wcc.get(n)?,
            self.scc.get(n).copied().filter(|_| self.scc_valid),
        ))
    }
}

#[cfg(test)]
#[test]
fn nav4_directed_topology_is_independent_of_admission() {
    let mut g = PathGrids::default();
    let a = Place {
        space: Space::World(100),
        pos: [0.; 3],
    };
    let b = Place {
        space: Space::World(101),
        pos: [0.; 3],
    };
    let d = DoorEdge {
        door: 300,
        to_door: 301,
        arrival: b.pos,
        arrival_heading: 0.,
        to: 0,
        door_at: Some(a.pos),
    };
    g.connect(a, b, d);
    let t = g.portal_topology();
    assert_eq!(t.outgoing(a.space), t.incoming(b.space));
    assert_eq!(t.arcs.len(), 1);
    assert!(t.incoming(a.space).is_empty());
    let epoch = t.epoch;
    let p = PathParams {
        refused_doors: vec![d.door],
        ..Default::default()
    };
    assert_eq!(g.outgoing(a.space, &p, &NavGraph::default()).count(), 0);
    assert_eq!(g.portal_topology().epoch, epoch);
    g.connect(
        b,
        a,
        DoorEdge {
            door: 301,
            to_door: 300,
            ..d
        },
    );
    assert_ne!(g.portal_topology().epoch, epoch);
    assert_eq!(g.portal_topology().arcs.len(), 2);
}

impl PathGrids {
    /// Monotonic counter incremented whenever `PGRL` toggles, `SBSP` subspaces, or explicit
    /// off-grid point links mutate this graph.
    pub fn toggle_generation(&self) -> u64 {
        self.toggle_gen
    }

    pub fn has_space_pgrd(&self, space: Space) -> bool {
        self.space_has_pgrd.contains(&space)
    }

    /// Admissible single-space A* heuristic scale computed for `space`.
    pub fn heuristic_scale(&self, space: Space) -> f64 {
        self.space_heuristic_scale
            .get(&space)
            .copied()
            .unwrap_or(MIN_UNIVERSAL_COST_PER_UNIT)
    }

    fn record_edge_scale(&mut self, i: usize, j: usize) {
        let space = self.nodes[i].space;
        if self.nodes[j].space != space {
            return;
        }
        let d_f64 = distance_f64(self.nodes[i].pos, self.nodes[j].pos);
        if !d_f64.is_finite() || d_f64 <= 0.0 {
            return;
        }
        let w = distance(self.nodes[i].pos, self.nodes[j].pos) * self.edge_auto_multiplier(i, j);
        let step_cost = (w * 16.0).max(1.0) as u64;
        let ratio = ((step_cost as f64) / d_f64 * 0.999)
            .clamp(MIN_UNIVERSAL_COST_PER_UNIT, MAX_ADMISSIBLE_COST_PER_UNIT);
        let entry = self
            .space_heuristic_scale
            .entry(space)
            .or_insert(MAX_ADMISSIBLE_COST_PER_UNIT);
        if ratio < *entry {
            *entry = ratio;
        }
    }

    fn rebuild_wcc_and_scales(&mut self) {
        let n = self.nodes.len();
        self.wcc.clear();
        self.wcc.resize(n, u32::MAX);
        self.space_heuristic_scale.clear();
        let mut stack = Vec::new();
        let mut comp = 0u32;
        for start in 0..n {
            if self.wcc[start] != u32::MAX {
                continue;
            }
            self.wcc[start] = comp;
            stack.push(start);
            while let Some(u) = stack.pop() {
                for &v in self.edges[u].iter().chain(self.reverse_edges[u].iter()) {
                    if self.wcc[v] == u32::MAX {
                        self.wcc[v] = comp;
                        stack.push(v);
                    }
                }
            }
            comp = comp.wrapping_add(1);
        }
        for i in 0..n {
            let edges_len = self.edges[i].len();
            for k in 0..edges_len {
                let j = self.edges[i][k];
                self.record_edge_scale(i, j);
            }
        }
        // Iterative Tarjan SCC in reverse topological order (`u -> v` implies `scc[u] >= scc[v]`).
        self.scc.clear();
        self.scc.resize(n, u32::MAX);
        let mut index_of = vec![0u32; n];
        let mut lowlink = vec![0u32; n];
        let mut on_stack = vec![false; n];
        let mut tarjan_stack: Vec<usize> = Vec::new();
        let mut dfs: Vec<(usize, usize)> = Vec::new();
        let mut next_index = 1u32;
        let mut scc_id = 0u32;
        for root in 0..n {
            if index_of[root] != 0 {
                continue;
            }
            index_of[root] = next_index;
            lowlink[root] = next_index;
            next_index += 1;
            tarjan_stack.push(root);
            on_stack[root] = true;
            dfs.push((root, 0));
            while let Some((u, ei)) = dfs.last_mut() {
                let u_node = *u;
                if *ei < self.edges[u_node].len() {
                    let v = self.edges[u_node][*ei];
                    *ei += 1;
                    if index_of[v] == 0 {
                        index_of[v] = next_index;
                        lowlink[v] = next_index;
                        next_index += 1;
                        tarjan_stack.push(v);
                        on_stack[v] = true;
                        dfs.push((v, 0));
                    } else if on_stack[v] && index_of[v] < lowlink[u_node] {
                        lowlink[u_node] = index_of[v];
                    }
                } else {
                    if lowlink[u_node] == index_of[u_node] {
                        while let Some(w) = tarjan_stack.pop() {
                            on_stack[w] = false;
                            self.scc[w] = scc_id;
                            if w == u_node {
                                break;
                            }
                        }
                        scc_id = scc_id.wrapping_add(1);
                    }
                    dfs.pop();
                    if let Some(&(parent, _)) = dfs.last() {
                        if lowlink[u_node] < lowlink[parent] {
                            lowlink[parent] = lowlink[u_node];
                        }
                    }
                }
            }
        }
        self.scc_valid = true;
    }

    fn merge_wcc(&mut self, a: usize, b: usize) {
        self.scc_valid = false;
        if a >= self.wcc.len() || b >= self.wcc.len() {
            return;
        }
        let ca = self.wcc[a];
        let cb = self.wcc[b];
        if ca == cb {
            return;
        }
        let (keep, replace) = if ca < cb { (ca, cb) } else { (cb, ca) };
        for c in &mut self.wcc {
            if *c == replace {
                *c = keep;
            }
        }
    }
    pub fn enabled_points(&self) -> impl Iterator<Item = Place> + '_ {
        self.buckets
            .values()
            .flatten()
            .copied()
            .filter(|&i| self.node_enabled[i])
            .map(|i| self.nodes[i])
    }

    /// Returns `true` when global node `idx` is currently enabled.
    pub fn is_node_enabled(&self, idx: usize) -> bool {
        self.node_enabled.get(idx).copied().unwrap_or(false)
    }

    /// Returns `true` when global node `idx` carries the `PGAG` auto-generated bit.
    pub fn is_node_auto_generated(&self, idx: usize) -> bool {
        self.auto_generated.get(idx).copied().unwrap_or(false)
    }

    /// Returns the enclosing `SBSP` SubSpace ID at `p`, preferring the smallest enclosing
    /// volume when nested.
    pub fn subspace_at(&self, p: Place) -> Option<u32> {
        Self::subspace_id_for_pos(self.subspaces_in(p.space), p.pos)
    }

    /// Returns all placed `SBSP` SubSpace volumes registered in `space`.
    pub fn subspaces_in(&self, space: Space) -> &[SubSpaceVolume] {
        self.subspaces.get(&space).map_or(&[], Vec::as_slice)
    }

    /// Returns the enclosing `SBSP` SubSpace ID for `pos` among `vols`, preferring the
    /// smallest enclosing volume when nested.
    pub fn subspace_id_for_pos(vols: &[SubSpaceVolume], pos: [f32; 3]) -> Option<u32> {
        vols.iter()
            .filter(|v| v.contains(pos))
            .min_by(|a, b| {
                a.volume_measure()
                    .total_cmp(&b.volume_measure())
                    .then_with(|| a.id.cmp(&b.id))
            })
            .map(|v| v.id)
    }

    /// Returns `true` when `a` and `b` share the same `SBSP` SubSpace ownership (both
    /// outside any subspace or both inside the exact same smallest enclosing subspace).
    pub fn same_subspace(vols: &[SubSpaceVolume], a: [f32; 3], b: [f32; 3]) -> bool {
        vols.is_empty() || Self::subspace_id_for_pos(vols, a) == Self::subspace_id_for_pos(vols, b)
    }

    /// Returns `true` when the straight segment `[a, b]` stays strictly within a single
    /// consistent `SBSP` SubSpace ownership — rejecting both cross-subspace endpoints AND
    /// chords between outside points that cut through an isolated `SBSP` box!
    pub fn segment_respects_subspaces(vols: &[SubSpaceVolume], a: [f32; 3], b: [f32; 3]) -> bool {
        if vols.is_empty() {
            return true;
        }
        let sa = Self::subspace_id_for_pos(vols, a);
        let sb = Self::subspace_id_for_pos(vols, b);
        if sa != sb {
            return false;
        }
        for vol in vols {
            if Some(vol.id) != sa
                && !(vol.contains(a) && vol.contains(b))
                && vol.intersects_segment(a, b)
            {
                return false;
            }
        }
        true
    }

    /// Returns `true` when places `a` and `b` are in the same [`Space`] and share the
    /// same `SBSP` SubSpace ownership.
    pub fn same_subspace_places(&self, a: Place, b: Place) -> bool {
        a.space == b.space && Self::same_subspace(self.subspaces_in(a.space), a.pos, b.pos)
    }

    /// Returns `true` when places `a` and `b` are in the same [`Space`] and the straight
    /// segment `[a.pos, b.pos]` strictly respects every `SBSP` SubSpace volume in that space.
    pub fn segment_respects_subspaces_places(&self, a: Place, b: Place) -> bool {
        a.space == b.space
            && Self::segment_respects_subspaces(self.subspaces_in(a.space), a.pos, b.pos)
    }

    /// Registers a placed `SBSP` SubSpace volume and updates subspace ownership for
    /// all nodes in `vol.space`, pruning any auto-synthesized virtual-portal peer edges
    /// that would otherwise cross or penetrate any `SBSP` boundary without an authored link.
    pub fn add_subspace(&mut self, vol: SubSpaceVolume) {
        let space = vol.space;
        self.subspaces.entry(space).or_default().push(vol);
        for i in 0..self.nodes.len() {
            if self.nodes[i].space == space {
                self.subspace[i] = self.subspace_at(self.nodes[i]);
            }
        }
        if let Some(vnodes) = self.virtual_portal_nodes.get(&space).cloned() {
            let vset: HashSet<usize> = vnodes.iter().copied().collect();
            let vols = self.subspaces.get(&space).cloned().unwrap_or_default();
            for &u in &vnodes {
                let u_sub = self.subspace[u];
                let u_pos = self.nodes[u].pos;
                self.edges[u].retain(|&v| {
                    !vset.contains(&v)
                        || (self.subspace[v] == u_sub
                            && Self::segment_respects_subspaces(&vols, u_pos, self.nodes[v].pos))
                });
                self.reverse_edges[u].retain(|&v| {
                    !vset.contains(&v)
                        || (self.subspace[v] == u_sub
                            && Self::segment_respects_subspaces(&vols, u_pos, self.nodes[v].pos))
                });
                self.refresh_connected_node(u);
            }
        }
        self.toggle_gen = self.toggle_gen.wrapping_add(1);
    }

    /// Returns the global node indices linked to `reference` via `PGRL`.
    pub fn linked_points_for_ref(&self, reference: u32) -> &[usize] {
        self.pgrl_links
            .get(&reference)
            .map_or(&[], Vec::as_slice)
    }

    /// Enables or disables all `PGRD` nodes linked to `reference` via `PGRL`.
    ///
    /// When multiple `PGRL` references link to the same node, any active `false`
    /// toggle takes precedence ("disable wins") [design]. Returns `true` if any
    /// node's effective enabled state changed.
    pub fn set_linked_points_enabled(&mut self, reference: u32, enabled: bool) -> bool {
        self.ref_toggles.insert(reference, enabled);
        self.recompute_linked_ref(reference)
    }

    /// Removes a runtime `PGRL` toggle override for `reference`, restoring affected
    /// nodes to their remaining active overrides or baseline enabled state.
    pub fn clear_linked_point_toggle(&mut self, reference: u32) -> bool {
        if self.ref_toggles.remove(&reference).is_none() {
            return false;
        }
        self.recompute_linked_ref(reference)
    }

    /// Reconciles the complete active runtime `PGRL` toggle map (`ref_id -> enabled`),
    /// inserting/updating present entries AND removing entries absent from `desired`
    /// (for example after loading an earlier snapshot without that toggle) so affected
    /// nodes return to their baseline `PGRD` enabled state [documented: CS Wiki
    /// DisableLinkedPathPoints / EnableLinkedPathPoints; design: disable wins among
    /// conflicting linked references]. Returns every [`Space`] whose node enable state
    /// changed so callers invalidate both interior and exterior routes cleanly.
    pub fn sync_linked_point_toggles(&mut self, desired: &BTreeMap<u32, bool>) -> BTreeSet<Space> {
        let mut affected_refs: HashSet<u32> = HashSet::new();
        let stale: Vec<u32> = self
            .ref_toggles
            .keys()
            .copied()
            .filter(|r| !desired.contains_key(r))
            .collect();
        for r in stale {
            self.ref_toggles.remove(&r);
            affected_refs.insert(r);
        }
        for (&r, &enabled) in desired {
            if self.ref_toggles.get(&r).copied() != Some(enabled) {
                self.ref_toggles.insert(r, enabled);
                affected_refs.insert(r);
            }
        }
        let mut changed_spaces = BTreeSet::new();
        let mut dirty_nodes = HashSet::new();
        for r in affected_refs {
            let Some(indices) = self.pgrl_links.get(&r) else {
                continue;
            };
            for &idx in indices {
                let new_enabled = self.effective_node_enabled(idx);
                if self.node_enabled[idx] != new_enabled {
                    self.node_enabled[idx] = new_enabled;
                    changed_spaces.insert(self.nodes[idx].space);
                    dirty_nodes.insert(idx);
                    dirty_nodes.extend(self.edges[idx].iter().copied());
                    dirty_nodes.extend(self.reverse_edges[idx].iter().copied());
                }
            }
        }
        for idx in dirty_nodes {
            self.refresh_connected_node(idx);
        }
        if !changed_spaces.is_empty() {
            self.toggle_gen = self.toggle_gen.wrapping_add(1);
        }
        changed_spaces
    }

    fn recompute_linked_ref(&mut self, reference: u32) -> bool {
        let Some(indices) = self.pgrl_links.get(&reference).cloned() else {
            return false;
        };
        let mut changed_nodes = Vec::new();
        for idx in indices {
            let new_enabled = self.effective_node_enabled(idx);
            if self.node_enabled[idx] != new_enabled {
                self.node_enabled[idx] = new_enabled;
                changed_nodes.push(idx);
            }
        }
        if changed_nodes.is_empty() {
            return false;
        }
        let mut dirty = HashSet::new();
        for idx in changed_nodes {
            dirty.insert(idx);
            dirty.extend(self.edges[idx].iter().copied());
            dirty.extend(self.reverse_edges[idx].iter().copied());
        }
        for idx in dirty {
            self.refresh_connected_node(idx);
        }
        self.toggle_gen = self.toggle_gen.wrapping_add(1);
        true
    }

    fn effective_node_enabled(&self, idx: usize) -> bool {
        let Some(refs) = self.node_pgrl_refs.get(&idx) else {
            return self.baseline_enabled[idx];
        };
        let mut override_val: Option<bool> = None;
        for r in refs {
            if let Some(&val) = self.ref_toggles.get(r) {
                override_val = Some(override_val.unwrap_or(true) && val);
            }
        }
        override_val.unwrap_or(self.baseline_enabled[idx])
    }

    fn refresh_connected_node(&mut self, idx: usize) {
        self.connected[idx] = self.node_enabled[idx]
            && (self.edges[idx].iter().any(|&j| self.node_enabled[j])
                || self.reverse_edges[idx].iter().any(|&j| self.node_enabled[j])
                || self.doors.get(&idx).is_some_and(|d| !d.is_empty()));
    }

    fn refresh_connected_all(&mut self) {
        for i in 0..self.nodes.len() {
            self.refresh_connected_node(i);
        }
    }

    /// Nearest enabled point in `p.space` anywhere in the loaded grid, preferring
    /// same-subspace, connected PGRD nodes (and same-floor nodes within `|dz| <= 128u`
    /// in multi-level interiors) and using a vertical-tolerant metric for underwater
    /// or elevated targets.
    pub fn nearest_point_any(&self, p: Place) -> Option<Place> {
        if !p.pos.iter().all(|v| v.abs() < crate::graph::MAX_COORD) {
            return None;
        }
        let p_sub = self.subspace_at(p);
        let vols = self.subspaces_in(p.space);
        let has_subs = !vols.is_empty();
        let metric = |q: [f32; 3]| {
            (q[0] - p.pos[0])
                .hypot(q[1] - p.pos[1])
                .hypot((q[2] - p.pos[2]) * 0.25)
        };
        let best_of = |connected_only: bool, same_floor_only: bool, match_subspace: bool| {
            self.buckets
                .values()
                .flatten()
                .copied()
                .filter(|&i| {
                    self.node_enabled[i]
                        && self.nodes[i].space == p.space
                        && (!connected_only || self.connected[i])
                        && (!same_floor_only
                            || (self.nodes[i].pos[2] - p.pos[2]).abs() <= 128.0)
                        && (!match_subspace
                            || (self.subspace[i] == p_sub
                                && Self::segment_respects_subspaces(vols, p.pos, self.nodes[i].pos)))
                })
                .min_by(|&a, &b| {
                    metric(self.nodes[a].pos)
                        .total_cmp(&metric(self.nodes[b].pos))
                        .then_with(|| a.cmp(&b))
                })
                .map(|i| self.nodes[i])
        };
        let try_tiers = |match_sub: bool| {
            if matches!(p.space, Space::Interior(_)) {
                best_of(true, true, match_sub)
                    .or_else(|| best_of(true, false, match_sub))
                    .or_else(|| best_of(false, false, match_sub))
            } else {
                best_of(true, false, match_sub).or_else(|| best_of(false, false, match_sub))
            }
        };
        if has_subs {
            try_tiers(true)
        } else {
            try_tiers(false)
        }
    }

    pub fn assemble(grids: BTreeMap<u32, PathGrid>, space: impl Fn(u32) -> Option<Space>) -> Self {
        let mut g = Self::default();
        let mut links = Vec::new();
        for (cell, grid) in grids {
            let Some(space) = space(cell) else { continue };
            let base = g.nodes.len();
            let mut added_valid_in_cell = false;
            for (i, pt) in grid.points.iter().enumerate() {
                let p = Place { space, pos: pt.pos };
                let valid_coords = pt.pos.iter().all(|v| v.abs() < crate::graph::MAX_COORD);
                g.nodes.push(p);
                g.edges.push(Vec::new());
                g.reverse_edges.push(Vec::new());
                g.connected.push(false);
                g.auto_generated.push(pt.auto_generated);
                g.baseline_enabled.push(pt.enabled && valid_coords);
                g.node_enabled.push(pt.enabled && valid_coords);
                g.subspace.push(None);
                if !valid_coords {
                    continue;
                }
                added_valid_in_cell = true;
                g.buckets.entry(bucket(p)).or_default().push(base + i);
            }
            if added_valid_in_cell {
                g.space_has_pgrd.insert(space);
            }
            for (i, nbrs) in grid.adjacency.iter().enumerate() {
                let u = base + i;
                if !g.nodes[u].pos.iter().all(|v| v.abs() < crate::graph::MAX_COORD) {
                    continue;
                }
                for &raw_j in nbrs {
                    let j = base + raw_j as usize;
                    if j >= g.nodes.len()
                        || !g.nodes[j].pos.iter().all(|v| v.abs() < crate::graph::MAX_COORD)
                    {
                        continue;
                    }
                    g.edges[u].push(j);
                    g.reverse_edges[j].push(u);
                }
            }
            for link in grid.ref_links {
                let entry = g.pgrl_links.entry(link.reference).or_default();
                for pt_idx in link.points {
                    let gid = base + pt_idx as usize;
                    if gid >= g.nodes.len() {
                        continue;
                    }
                    if !entry.contains(&gid) {
                        entry.push(gid);
                    }
                    let rev = g.node_pgrl_refs.entry(gid).or_default();
                    if !rev.contains(&link.reference) {
                        rev.push(link.reference);
                    }
                }
            }
            if matches!(space, Space::World(_)) {
                for link in grid.inter_cell {
                    let u = base + link.point_index as usize;
                    if u < g.nodes.len() {
                        links.push((
                            u,
                            Place {
                                space,
                                pos: link.target_pos,
                            },
                            base..g.nodes.len(),
                        ));
                    }
                }
            }
        }
        // Stitch PGRI inter-cell border links: prefer exact/tight match within 16u,
        // falling back to 32u for drifted border points without crossing cells twice.
        for (i, p, own) in links {
            let target = g
                .nearest_raw(p, PGRI_PRIMARY_SNAP_RADIUS, 1.0, |j| {
                    !own.contains(&j) && g.node_enabled[j]
                })
                .or_else(|| g.nearest_raw(p, PGRI_PRIMARY_SNAP_RADIUS, 1.0, |j| !own.contains(&j)))
                .or_else(|| {
                    g.nearest_raw(p, PGRI_FALLBACK_SNAP_RADIUS, 1.0, |j| {
                        !own.contains(&j) && g.node_enabled[j]
                    })
                })
                .or_else(|| {
                    g.nearest_raw(p, PGRI_FALLBACK_SNAP_RADIUS, 1.0, |j| !own.contains(&j))
                });
            if let Some(j) = target {
                if !g.edges[i].contains(&j) {
                    g.edges[i].push(j);
                    g.reverse_edges[j].push(i);
                    g.seams += 1;
                }
            }
        }
        g.refresh_connected_all();
        g.rebuild_wcc_and_scales();
        g
    }

    fn nearest(&self, p: Place, r: f32, accept: impl Fn(usize) -> bool) -> Option<usize> {
        self.nearest_weighted(p, r, 1.0, accept)
    }

    fn nearest_weighted(
        &self,
        p: Place,
        r: f32,
        z_weight: f32,
        accept: impl Fn(usize) -> bool,
    ) -> Option<usize> {
        self.nearest_raw(p, r, z_weight, |i| self.node_enabled[i] && accept(i))
    }

    fn nearest_raw(
        &self,
        p: Place,
        r: f32,
        z_weight: f32,
        accept: impl Fn(usize) -> bool,
    ) -> Option<usize> {
        if !p.pos.iter().all(|v| v.abs() < crate::graph::MAX_COORD) {
            return None;
        }
        let (s, x, y) = bucket(p);
        let span = (r / 512.).ceil().max(1.) as i32;
        let mut best = None;
        let mut d = r;
        for a in x - span..=x + span {
            for b in y - span..=y + span {
                for &i in self.buckets.get(&(s, a, b)).into_iter().flatten() {
                    let q = self.nodes[i].pos;
                    let next = (q[0] - p.pos[0])
                        .hypot(q[1] - p.pos[1])
                        .hypot((q[2] - p.pos[2]) * z_weight);
                    if next <= d && accept(i) {
                        best = Some(i);
                        d = next
                    }
                }
            }
        }
        best
    }

    /// Join two existing path points for an authored off-grid traversal.
    /// Refuse stale coordinates instead of attaching to arbitrary nearby nodes.
    pub fn link_points(&mut self, a: Place, b: Place) -> bool {
        if a.space != b.space {
            return false;
        }
        let (Some(i), Some(j)) = (self.nearest(a, 1., |_| true), self.nearest(b, 1., |_| true))
        else {
            return false;
        };
        if i == j {
            return false;
        }
        for (from, to) in [(i, j), (j, i)] {
            if !self.edges[from].contains(&to) {
                self.edges[from].push(to);
                self.reverse_edges[to].push(from);
                self.record_edge_scale(from, to);
            }
        }
        self.merge_wcc(i, j);
        self.scc_valid = false;
        self.refresh_connected_node(i);
        self.refresh_connected_node(j);
        self.toggle_gen = self.toggle_gen.wrapping_add(1);
        true
    }

    fn snap_door_endpoint(&self, p: Place) -> Option<usize> {
        let p_sub = self.subspace_at(p);
        let vols = self.subspaces_in(p.space);
        let has_subs = !vols.is_empty();
        let try_with_sub = |match_sub: bool| -> Option<usize> {
            let sub_ok = |i: usize| {
                !match_sub
                    || (self.subspace[i] == p_sub
                        && Self::segment_respects_subspaces(vols, p.pos, self.nodes[i].pos))
            };
            // Prefer same-elevation connected nodes first in both interiors and exteriors
            // so vertically stacked doors (e.g. ground front door vs elevated balcony)
            // anchor to their own level whenever one exists [design].
            for radius in [512.0, 1024.0, DOOR_EXTENDED_SNAP_RADIUS] {
                if let Some(i) = self.nearest(p, radius, |i| {
                    self.connected[i]
                        && sub_ok(i)
                        && (self.nodes[i].pos[2] - p.pos[2]).abs() <= 128.0
                }) {
                    return Some(i);
                }
            }
            for radius in [512.0, 1024.0, DOOR_EXTENDED_SNAP_RADIUS] {
                if let Some(i) = self.nearest(p, radius, |i| self.connected[i] && sub_ok(i)) {
                    return Some(i);
                }
            }
            for radius in [1024.0, DOOR_EXTENDED_SNAP_RADIUS] {
                if let Some(i) =
                    self.nearest_weighted(p, radius, 0.25, |i| self.connected[i] && sub_ok(i))
                {
                    return Some(i);
                }
            }
            for radius in [512.0, 1024.0, DOOR_EXTENDED_SNAP_RADIUS] {
                if let Some(i) = self.nearest(p, radius, sub_ok) {
                    return Some(i);
                }
            }
            None
        };
        if has_subs {
            try_with_sub(true)
        } else {
            try_with_sub(false)
        }
    }

    /// Resolves a load-door endpoint to an existing `PGRD` node (preferring connected
    /// same-floor nodes up to `2048u`), OR synthesizes a virtual portal node when
    /// `p.space` has NO authored `PGRD` nodes at all (`213` vanilla interiors + mods).
    fn ensure_door_anchor(&mut self, p: Place) -> Option<usize> {
        if !p.pos.iter().all(|v| v.abs() < crate::graph::MAX_COORD) {
            return None;
        }
        if self.space_has_pgrd.contains(&p.space) {
            return self.snap_door_endpoint(p);
        }
        // `PGRD`-less space: reuse an existing nearby virtual portal node in the SAME `SBSP`
        // subspace (with segment-clear chord), or synthesize one.
        let sub = self.subspace_at(p);
        let vols = self.subspaces.get(&p.space).cloned().unwrap_or_default();
        if let Some(existing) = self
            .virtual_portal_nodes
            .get(&p.space)
            .and_then(|list| {
                list.iter().copied().find(|&i| {
                    self.subspace[i] == sub
                        && distance(self.nodes[i].pos, p.pos) <= 16.0
                        && Self::segment_respects_subspaces(&vols, p.pos, self.nodes[i].pos)
                })
            })
        {
            return Some(existing);
        }
        let id = self.nodes.len();
        self.nodes.push(p);
        self.edges.push(Vec::new());
        self.reverse_edges.push(Vec::new());
        self.connected.push(true);
        self.auto_generated.push(false);
        self.baseline_enabled.push(true);
        self.node_enabled.push(true);
        self.subspace.push(sub);
        self.wcc.push(id as u32);
        self.scc.push(id as u32);
        self.scc_valid = false;
        self.buckets.entry(bucket(p)).or_default().push(id);

        // Interconnect multiple doors inside the same `PGRD`-less interior ONLY when they
        // share the same `SBSP` SubSpace ownership AND their connecting chord does not
        // penetrate any isolated `SBSP` volume!
        if matches!(p.space, Space::Interior(_)) {
            let peers = self.virtual_portal_nodes.entry(p.space).or_default().clone();
            for peer in peers {
                if self.subspace[peer] != sub
                    || !Self::segment_respects_subspaces(&vols, p.pos, self.nodes[peer].pos)
                {
                    continue;
                }
                self.edges[id].push(peer);
                self.reverse_edges[peer].push(id);
                self.edges[peer].push(id);
                self.reverse_edges[id].push(peer);
                self.record_edge_scale(id, peer);
                self.record_edge_scale(peer, id);
                self.merge_wcc(id, peer);
            }
            self.virtual_portal_nodes.entry(p.space).or_default().push(id);
        } else {
            self.virtual_portal_nodes.entry(p.space).or_default().push(id);
        }
        Some(id)
    }

    pub fn connect(&mut self, source: Place, dest: Place, mut door: DoorEdge) {
        self.topology.take();
        self.transitions
            .entry(source.space)
            .or_default()
            .push((source, dest.space, door));
        // Advance topology revision immediately so cached routes/failures invalidate
        // even on early exits after transition or virtual-anchor insertion.
        self.toggle_gen = self.toggle_gen.wrapping_add(1);
        let Some(a) = self.ensure_door_anchor(source) else {
            return;
        };
        let Some(b) = self.ensure_door_anchor(dest) else {
            return;
        };
        door.to = b as u32;
        self.doors.entry(a).or_default().push(door);
        self.refresh_connected_node(a);
        self.refresh_connected_node(b);
    }

    /// Decodes all placed non-deleted, non-initially-disabled TES4 `SBSP` SubSpace volumes
    /// from the winning load order, grouped by [`Space`].
    pub fn load_subspaces(
        lo: &LoadOrder,
        schema: &Schema,
        ix: &WorldIndex,
    ) -> HashMap<Space, Vec<SubSpaceVolume>> {
        let space = |id| {
            let c = ix.cells.get(&id)?;
            Some(c.world.map_or(Space::Interior(id), Space::World))
        };
        let mut sbsp_dims: HashMap<u32, [f32; 3]> = HashMap::new();
        for (&fid, defs) in &lo.index {
            let Some(last) = defs.last() else { continue };
            let rec = &lo.records[last.plugin as usize][last.ordinal as usize];
            if &rec.header.sig != b"SBSP" {
                continue;
            }
            if let Ok(subs) = rec.subrecords() {
                if let Some(dnam) = subs.iter().find(|s| &s.sig == b"DNAM" && s.data.len() >= 12) {
                    let x = f32::from_le_bytes(dnam.data[0..4].try_into().unwrap());
                    let y = f32::from_le_bytes(dnam.data[4..8].try_into().unwrap());
                    let z = f32::from_le_bytes(dnam.data[8..12].try_into().unwrap());
                    if x.is_finite()
                        && y.is_finite()
                        && z.is_finite()
                        && x > 0.0
                        && y > 0.0
                        && z > 0.0
                    {
                        sbsp_dims.insert(fid, [x, y, z]);
                    }
                }
            }
        }
        let mut out: HashMap<Space, Vec<SubSpaceVolume>> = HashMap::new();
        if sbsp_dims.is_empty() {
            return out;
        }
        for (&id, e) in &ix.refs {
            if &e.sig != b"REFR" {
                continue;
            }
            let Some((pi, rec)) = winner(lo, id) else {
                continue;
            };
            let Ok(f) = Fields::new(rec, pi, schema) else {
                continue;
            };
            let Some(base) = f
                .raw(b"NAME")
                .filter(|s| s.data.len() >= 4)
                .and_then(|s| lo.to_global(pi, u32::from_le_bytes(s.data[..4].try_into().unwrap())))
            else {
                continue;
            };
            let Some(&dims) = sbsp_dims.get(&base) else {
                continue;
            };
            let (Some(source), Some(pl)) = (
                space(e.cell),
                fnv_world::placed::placement(lo, schema, id)
                    .filter(|p| !p.deleted() && !p.initially_disabled()),
            ) else {
                continue;
            };
            out.entry(source)
                .or_default()
                .push(SubSpaceVolume::from_placement(
                    id,
                    source,
                    pl.position,
                    dims,
                    pl.rotation,
                    pl.scale,
                ));
        }
        out
    }

    pub fn load(lo: &LoadOrder, schema: &Schema, ix: &WorldIndex, nav: &mut NavGraph) -> Self {
        let space = |id| {
            let c = ix.cells.get(&id)?;
            Some(c.world.map_or(Space::Interior(id), Space::World))
        };
        let mut g = Self::assemble(PathGrid::from_load_order(lo), space);
        for (_, vols) in Self::load_subspaces(lo, schema, ix) {
            for vol in vols {
                g.add_subspace(vol);
            }
        }

        let mut pending_doors: Vec<(Place, Place, DoorEdge)> = Vec::new();
        for (&id, e) in &ix.refs {
            if &e.sig != b"REFR" {
                continue;
            }
            let Some((pi, rec)) = winner(lo, id) else {
                continue;
            };
            let Ok(f) = Fields::new(rec, pi, schema) else {
                continue;
            };
            // TES4 XTEL lacks the later games' trailing flags.
            let Some(x) = f.raw(b"XTEL").map(|s| &s.data).filter(|x| x.len() >= 28) else {
                continue;
            };
            let Some(to) = lo.to_global(pi, u32::from_le_bytes(x[..4].try_into().unwrap())) else {
                continue;
            };
            let Some(target) = ix.refs.get(&to).and_then(|r| space(r.cell)) else {
                continue;
            };
            let Some(source) = space(e.cell) else {
                continue;
            };
            let Some(pl) = fnv_world::placed::placement(lo, schema, id).filter(|p| !p.deleted())
            else {
                continue;
            };
            let val = |i: usize| f32::from_le_bytes(x[i..i + 4].try_into().unwrap());
            let arrival = [val(4), val(8), val(12)];
            pending_doors.push((
                Place {
                    space: source,
                    pos: pl.position,
                },
                Place {
                    space: target,
                    pos: arrival,
                },
                DoorEdge {
                    door: id,
                    to_door: to,
                    arrival,
                    arrival_heading: val(24),
                    to: 0,
                    door_at: Some(pl.position),
                },
            ));
            if let Some(lock) = door_lock(lo, schema, id) {
                nav.door_locks.insert(id, lock);
            }
        }
        for (source, dest, door) in pending_doors {
            g.connect(source, dest, door);
        }
        g.portal_topology();
        g
    }

    pub fn summary(&self) -> String {
        format!(
            "nav: TES4 PGRD {} points, {} inter-cell links, {} load doors",
            self.nodes.len(),
            self.seams,
            self.doors.values().map(Vec::len).sum::<usize>()
        )
    }

    fn allowed(d: &DoorEdge, p: &PathParams, nav: &NavGraph) -> bool {
        if !p.doors
            || !p.opens_doors
            || p.refused_doors.contains(&d.door)
            || (!p.through_disabled && nav.disabled_doors.contains(&d.door))
        {
            return false;
        }
        if !p.open_locked
            && !p.owned_doors.contains(&d.door)
            && nav
                .door_locks
                .get(&d.door)
                .is_some_and(|l| !l.key.is_some_and(|k| p.keys.contains(&k)))
        {
            return false;
        }
        true
    }

    /// Directed, usable load transitions at authored positions, even without snapped endpoints.
    pub fn portals<'a>(
        &'a self,
        p: &'a PathParams,
        nav: &'a NavGraph,
    ) -> impl Iterator<Item = (Place, Space, u32)> + 'a {
        self.transitions
            .values()
            .flatten()
            .filter(move |(_, _, d)| Self::allowed(d, p, nav))
            .map(|&(src, dst, d)| (src, dst, d.door))
    }

    /// Directed, usable load door edges `(from_space, to_space, DoorEdge)` for cross-space
    /// portal planning in `Hybrid` and `RuntimeNavMesh` modes.
    pub fn portal_edges<'a>(
        &'a self,
        p: &'a PathParams,
        nav: &'a NavGraph,
    ) -> impl Iterator<Item = (Space, Space, DoorEdge)> + 'a {
        self.transitions
            .values()
            .flatten()
            .filter(move |(_, _, d)| Self::allowed(d, p, nav))
            .map(|&(src, dst, d)| (src.space, dst, d))
    }

    /// Only inspect XTELs leaving the space currently being expanded.
    pub fn outgoing<'a>(
        &'a self,
        space: Space,
        p: &'a PathParams,
        nav: &'a NavGraph,
    ) -> impl Iterator<Item = (Space, DoorEdge)> + 'a {
        self.transitions
            .get(&space)
            .into_iter()
            .flatten()
            .filter(move |(_, _, d)| Self::allowed(d, p, nav))
            .map(|&(_, dst, d)| (dst, d))
    }

    /// The opposite XTEL describes where an actor stands on this side.
    /// This is placement metadata only, never permission to traverse either door.
    pub fn reciprocal_landing(&self, source: Space, dest: Space, door: DoorEdge) -> Option<Pos> {
        self.transitions.get(&dest)?.iter().find_map(|&(_, space, back)| {
            (space == source && back.door == door.to_door && back.to_door == door.door)
                .then_some(back.arrival)
        })
    }

    /// Returns `true` when `door_pos` is the placement pivot of an outgoing load
    /// door in `space`. Placement metadata only, never permission to traverse.
    pub fn is_door_pivot(&self, space: Space, door_pos: Pos) -> bool {
        self.transitions
            .get(&space)
            .is_some_and(|edges| edges.iter().any(|&(src, _, _)| src.pos == door_pos))
    }

    /// Reciprocal `XTEL` landing on this side for a load door placed at `door_pos`,
    /// when that landing lies within `max_dz` vertically of `anchor_z`.
    /// Placement metadata only, never permission to traverse either door.
    pub fn door_landing_near(
        &self,
        space: Space,
        door_pos: Pos,
        anchor_z: f32,
        max_dz: f32,
    ) -> Option<Pos> {
        self.transitions.get(&space)?.iter().find_map(|&(src, dst, door)| {
            (src.pos == door_pos)
                .then(|| self.reciprocal_landing(space, dst, door))
                .flatten()
                .filter(|land| (land[2] - anchor_z).abs() <= max_dz)
        })
    }

    /// Live directed pathgrid edges with both ends inside a local search ball.
    /// Door transitions and synthetic portal peers have separate admission.
    pub fn local_edges(&self, center: Place, radius: f32) -> Vec<(Place, Place)> {
        let mut out = Vec::new();
        if !self.has_space_pgrd(center.space) || !(0.0..=4096.).contains(&radius)
            || !center.pos.iter().all(|v| v.abs() < crate::graph::MAX_COORD)
        {
            return out;
        }
        let (space, x, y) = bucket(center);
        let span = (radius / 512.).ceil() as i32;
        let nearby = |i: usize| self.node_enabled[i]
            && self.nodes[i].space == space && distance(center.pos, self.nodes[i].pos) <= radius;
        for a in x - span..=x + span {
            for b in y - span..=y + span {
                for &i in self.buckets.get(&(space, a, b)).into_iter().flatten() {
                    if nearby(i) {
                        for &j in &self.edges[i] {
                            if nearby(j) {
                                out.push((self.nodes[i], self.nodes[j]));
                            }
                        }
                    }
                }
            }
        }
        out
    }

    /// Exact directed adjacency for validating a flattened route. Coincident
    /// enabled nodes are ambiguous once the route has discarded node IDs.
    pub fn has_directed_edge(&self, space: Space, a: Pos, b: Pos) -> bool {
        let unique = |pos| {
            let mut ids = self.buckets.get(&bucket(Place { space, pos }))?.iter().copied()
                .filter(|&i| self.is_node_enabled(i) && self.nodes[i].pos == pos);
            let id = ids.next()?;
            ids.next().is_none().then_some(id)
        };
        matches!((unique(a), unique(b)), (Some(i), Some(j)) if self.edges[i].contains(&j))
    }

    /// Nearest enabled `PGRD` point in `q.space` within `max_radius` game units, strictly
    /// respecting `SBSP` SubSpace membership and segment clearance when subspaces exist.
    pub fn nearest_point_in_space(&self, q: Place, max_radius: f32) -> Option<Place> {
        let q_sub = self.subspace_at(q);
        let vols = self.subspaces_in(q.space);
        if !vols.is_empty() {
            self.nearest(q, max_radius, |i| {
                self.subspace[i] == q_sub
                    && Self::segment_respects_subspaces(vols, q.pos, self.nodes[i].pos)
            })
            .map(|i| self.nodes[i])
        } else {
            self.nearest(q, max_radius, |_| true).map(|i| self.nodes[i])
        }
    }

    /// Nearest connected `PGRD` point in `q.space` within `max_radius` game units,
    /// strictly enforcing `SBSP` SubSpace membership and segment clearance when subspaces
    /// exist in `q.space`, preferring same-floor nodes (`|dz| <= 128u`) in interiors.
    pub fn nearest_connected_in_space(&self, q: Place, max_radius: f32) -> Option<Place> {
        self.nearest_connected_in_space_matching(q, max_radius, |_| true)
    }

    /// Like [`Self::nearest_connected_in_space`], additionally requiring `pred(node.pos)`
    /// (for example, that the snapped exterior node lies inside a currently loaded cell)
    /// and strictly requiring a connected node (never falling back to an isolated point) [design].
    pub fn nearest_connected_in_space_matching(
        &self,
        q: Place,
        max_radius: f32,
        pred: impl Fn([f32; 3]) -> bool,
    ) -> Option<Place> {
        let q_sub = self.subspace_at(q);
        let vols = self.subspaces_in(q.space);
        let has_subs = !vols.is_empty();
        let try_sub = |match_sub: bool| -> Option<usize> {
            let ok = |i: usize| {
                self.connected[i]
                    && pred(self.nodes[i].pos)
                    && (!match_sub
                        || (self.subspace[i] == q_sub
                            && Self::segment_respects_subspaces(vols, q.pos, self.nodes[i].pos)))
            };
            if matches!(q.space, Space::Interior(_)) {
                if let Some(i) = self.nearest(q, max_radius, |i| {
                    ok(i) && (self.nodes[i].pos[2] - q.pos[2]).abs() <= 128.0
                }) {
                    return Some(i);
                }
            }
            self.nearest(q, max_radius, ok)
        };
        let idx = if has_subs {
            try_sub(true)
        } else {
            try_sub(false)
        };
        idx.map(|i| self.nodes[i])
    }

    /// Proves whether a directed single-space `PGRD` path exists from `from` to `to`
    /// without crossing load doors, within `max_expanded` node expansions.
    ///
    /// Uses pure greedy best-first search over enabled directed edges (no road-weight
    /// penalty inflating cross-province exterior cones), returning `true` ONLY when `end`
    /// is genuinely reached; missing space grids, disconnected islands, one-way dead ends,
    /// and capped `max_expanded` searches all return `false` [design].
    pub fn is_locally_reachable(&self, from: Place, to: Place, max_expanded: usize) -> bool {
        if from.space != to.space || !self.has_space_pgrd(from.space) {
            return false;
        }
        let Ok(start) = self.snap_query(from, "start") else {
            return false;
        };
        let Ok(end) = self.snap_query(to, "goal") else {
            return false;
        };
        if start == end {
            return true;
        }
        if start < self.wcc.len()
            && end < self.wcc.len()
            && self.wcc[start] != self.wcc[end]
        {
            return false;
        }
        if self.scc_valid
            && start < self.scc.len()
            && end < self.scc.len()
            && self.scc[start] < self.scc[end]
        {
            return false;
        }
        let goal_pos = self.nodes[end].pos;
        let h = |i: usize| (distance(self.nodes[i].pos, goal_pos) * 16.0) as u64;
        let mut seen = HashSet::from([start]);
        let mut queue = BinaryHeap::from([Reverse((h(start), start))]);
        let mut expanded = 0usize;
        while let Some(Reverse((_, i))) = queue.pop() {
            if i == end {
                return true;
            }
            expanded += 1;
            if expanded > max_expanded {
                return false;
            }
            for &j in &self.edges[i] {
                if !self.node_enabled[j] {
                    continue;
                }
                if j == end {
                    return true;
                }
                if seen.insert(j) {
                    queue.push(Reverse((h(j), j)));
                }
            }
        }
        false
    }

    /// Shortest-path search on the TES4 `PGRD` graph. Uses an exact admissible &
    /// consistent Euclidean A* heuristic to the snapped goal node when searching a single
    /// space with `doors: false` (eliminating full-worldspace Dijkstra flood-fills while
    /// preserving exact optimal path cost), and unguided Dijkstra across load doors.
    pub fn route(
        &self,
        from: Place,
        to: Place,
        p: &PathParams,
        nav: &NavGraph,
    ) -> Result<Path, PathError> {
        if !p.doors && from.space == to.space {
            // Preserve exact `"start"`-before-`"goal"` snap error precedence.
            let _ = self.snap_query(from, "start")?;
            let end = self.snap_query(to, "goal")?;
            let goal_pos = self.nodes[end].pos;
            let scale = self
                .space_heuristic_scale
                .get(&from.space)
                .copied()
                .unwrap_or(MIN_UNIVERSAL_COST_PER_UNIT);
            return self.search_with_policy(
                from,
                to,
                p,
                nav,
                move |q| {
                    let d = distance_f64(q.pos, goal_pos);
                    let est = if d.is_finite() {
                        (d * scale).floor() as u64
                    } else {
                        0
                    };
                    (0, est)
                },
                false,
                |_, _| EdgePolicy::Allow,
            );
        }
        self.route_guided(from, to, p, nav, |_| (0, 0))
    }

    /// Order the frontier by caller-defined region rank, then estimated total cost
    /// in sixteenths of a unit. A non-admissible guide trades optimality for speed.
    pub fn route_guided(
        &self,
        from: Place,
        to: Place,
        p: &PathParams,
        nav: &NavGraph,
        guide: impl Fn(Place) -> (usize, u64),
    ) -> Result<Path, PathError> {
        self.search_with_policy(from, to, p, nav, guide, false, |_, _| EdgePolicy::Allow)
    }

    /// Routes from `from` to `to` while applying a caller-provided per-edge policy
    /// (for temporary `blocked_edges` avoidance or soft tight-corridor penalties)
    /// without mutating or cloning the global [`PathGrids`] graph.
    pub fn route_with_policy(
        &self,
        from: Place,
        to: Place,
        p: &PathParams,
        nav: &NavGraph,
        guide: impl Fn(Place) -> (usize, u64),
        edge_policy: impl Fn(Place, Place) -> EdgePolicy,
    ) -> Result<Path, PathError> {
        self.search_with_policy(from, to, p, nav, guide, false, edge_policy)
    }

    /// Convenience alias for [`Self::route_with_policy`] using default unguided ordering.
    pub fn find_path_with_policy(
        &self,
        from: Place,
        to: Place,
        p: &PathParams,
        nav: &NavGraph,
        edge_policy: impl Fn(Place, Place) -> EdgePolicy,
    ) -> Result<Path, PathError> {
        self.search_with_policy(from, to, p, nav, |_| (0, 0), false, edge_policy)
    }

    /// Propose short gaps between disconnected directed runs. These pairs
    /// are NOT edges. A caller must separately prove every crossing against
    /// live collision and reconstruct the intervening authored routes.
    pub fn interior_gaps(
        &self,
        from: Place,
        to: Place,
        budget: usize,
        rejected: &[(Place, Place)],
    ) -> Option<Vec<(Place, Place)>> {
        self.interior_gaps_avoiding(from, to, budget, rejected, |_, _| false)
    }

    /// Apply the same temporary physical barrier to weak components,
    /// directed traversal and candidate spans. Never mutate cached labels.
    pub fn interior_gaps_avoiding(
        &self,
        from: Place,
        to: Place,
        budget: usize,
        rejected: &[(Place, Place)],
        mut blocked: impl FnMut(Place, Place) -> bool,
    ) -> Option<Vec<(Place, Place)>> {
        if from.space != to.space || !matches!(from.space, Space::Interior(_)) {
            return None;
        }
        let start = self.snap_query(from, "start").ok()?;
        let end = self.snap_query(to, "goal").ok()?;
        let mut queue = BinaryHeap::from([Reverse((0u32, 0u64, start))]);
        let mut best = HashMap::from([(start, (0, 0, start, false))]);
        let mut seen = HashSet::new();
        // Tag weak components using the original graph, including disabled
        // points. A disabled link or one-way edge is not a missing span.
        let mut components = HashMap::new();
        let mut probes = budget.min(5000) * 128;
        while let Some(Reverse((count, cost, i))) = queue.pop() {
            if !seen.insert(i) {
                continue;
            }
            if seen.len() > budget || count > 6 {
                return None;
            }
            if i == end {
                let mut gaps = Vec::new();
                let mut cur = i;
                while cur != start {
                    let (_, _, parent, gap) = best[&cur];
                    if gap {
                        gaps.push((self.nodes[parent], self.nodes[cur]));
                    }
                    cur = parent;
                }
                gaps.reverse();
                return (!gaps.is_empty()).then_some(gaps);
            }
            if !components.contains_key(&i) {
                let mut todo = vec![i];
                while let Some(k) = todo.pop() {
                    if components.insert(k, i).is_some() {
                        continue;
                    }
                    if components.len() > budget.min(5000) {
                        return None;
                    }
                    for &j in self.edges[k].iter().chain(&self.reverse_edges[k]) {
                        if !components.contains_key(&j) && !blocked(self.nodes[k], self.nodes[j])
                        {
                            todo.push(j);
                        }
                    }
                }
            }
            let (s, x, y) = bucket(self.nodes[i]);
            let mut offer = |j: usize, gap: bool| {
                if seen.contains(&j) || !self.node_enabled[j] {
                    return;
                }
                let d = distance(self.nodes[i].pos, self.nodes[j].pos);
                if gap
                    && (!self.connected[i]
                        || !self.connected[j]
                        || components.contains_key(&j)
                        || rejected.contains(&(self.nodes[i], self.nodes[j]))
                        || d > 480.
                        || !(-212.0..=128.)
                            .contains(&(self.nodes[j].pos[2] - self.nodes[i].pos[2]))
                        || !self.segment_respects_subspaces_places(self.nodes[i], self.nodes[j]))
                {
                    return;
                }
                if blocked(self.nodes[i], self.nodes[j]) {
                    return;
                }
                let rank = (
                    count + u32::from(gap),
                    cost + if gap { (d * 16.) as u64 } else { 0 },
                );
                if best.get(&j).is_none_or(|v| rank < (v.0, v.1)) {
                    best.insert(j, (rank.0, rank.1, i, gap));
                    queue.push(Reverse((rank.0, rank.1, j)));
                }
            };
            for &j in &self.edges[i] {
                offer(j, false);
            }
            for a in x - 1..=x + 1 {
                for b in y - 1..=y + 1 {
                    for &j in self.buckets.get(&(s, a, b)).into_iter().flatten() {
                        probes = probes.checked_sub(1)?;
                        offer(j, true);
                    }
                }
            }
        }
        None
    }

    /// For a disconnected TES4 interior, find the last reachable point before
    /// a disabled PGRL link on a directed continuation to the requested goal.
    /// Dormant nodes participate only in the reverse connectivity probe. They
    /// are never returned as walkable points or enabled by this query.
    pub fn linked_frontier(&self, from: Place, goal: Place, budget: usize) -> Option<(Place, usize)> {
        if from.space != goal.space || !matches!(from.space, Space::Interior(_))
            || !self.ref_toggles.iter().any(|(&id, &enabled)| !enabled
                && self.linked_points_for_ref(id).iter().any(|&i| self.nodes[i].space == from.space))
        {
            return None;
        }
        let start = self.snap_query(from, "start").ok()?;
        let end = self.snap_query(goal, "goal").ok()?;
        let mut reached = HashSet::from([start]);
        let mut queue = std::collections::VecDeque::from([start]);
        while let Some(i) = queue.pop_front() {
            if i == end || reached.len() > budget {
                return None;
            }
            for &j in &self.edges[i] {
                if self.node_enabled[j] && reached.insert(j) {
                    queue.push_back(j);
                }
            }
        }
        let mut seen = HashSet::from([end]);
        queue.push_back(end);
        while let Some(i) = queue.pop_front() {
            if seen.len() > budget {
                return None;
            }
            for &j in &self.reverse_edges[i] {
                if reached.contains(&j) {
                    return Some((self.nodes[j], i));
                }
                if (self.node_enabled[j] || self.node_pgrl_refs.contains_key(&j)) && seen.insert(j) {
                    queue.push_back(j);
                }
            }
        }
        None
    }

    /// [design] Walk only this space. On a disconnected island retain the best
    /// reachable approach and let collision-aware steering cover the last gap.
    pub fn local_approach(
        &self,
        from: Place,
        to: Place,
        p: &PathParams,
        nav: &NavGraph,
    ) -> Result<Path, PathError> {
        self.local_approach_with_policy(from, to, p, nav, |_, _| EdgePolicy::Allow)
    }

    /// Like [`Self::local_approach`], consulting `edge_policy` on every candidate edge.
    pub fn local_approach_with_policy(
        &self,
        from: Place,
        to: Place,
        p: &PathParams,
        nav: &NavGraph,
        edge_policy: impl Fn(Place, Place) -> EdgePolicy,
    ) -> Result<Path, PathError> {
        if from.space != to.space {
            return Err(PathError::Unreachable { expanded: 0 });
        }
        self.search_with_policy(
            from,
            to,
            p,
            nav,
            |q| (0, (distance(q.pos, to.pos) * 24.) as u64),
            true,
            edge_policy,
        )
    }

    fn edge_auto_multiplier(&self, u: usize, v: usize) -> f32 {
        match (self.auto_generated[u], self.auto_generated[v]) {
            (false, false) => HAND_PLACED_COST_MULT,
            (true, true) => AUTO_GENERATED_COST_MULT,
            _ => 1.0,
        }
    }

    fn snap_query(&self, q: Place, which: &'static str) -> Result<usize, PathError> {
        let q_sub = self.subspace_at(q);
        let vols = self.subspaces_in(q.space);
        let has_subs = !vols.is_empty();

        if !self.space_has_pgrd.contains(&q.space) {
            // `PGRD`-less space: snap to synthesized virtual portal nodes strictly honoring
            // BOTH `SBSP` membership AND full segment clearance (so an outside point on the
            // far side of an isolated `SBSP` box never snaps straight across it)!
            let sub_ok = |i: usize| {
                !has_subs
                    || (self.subspace[i] == q_sub
                        && Self::segment_respects_subspaces(vols, q.pos, self.nodes[i].pos))
            };
            return self
                .nearest(q, 512.0, sub_ok)
                .or_else(|| self.nearest(q, 1024.0, sub_ok))
                .or_else(|| self.nearest(q, DOOR_EXTENDED_SNAP_RADIUS, sub_ok))
                .or_else(|| {
                    self.virtual_portal_nodes.get(&q.space).and_then(|nodes| {
                        nodes
                            .iter()
                            .copied()
                            .filter(|&i| self.node_enabled[i] && sub_ok(i))
                            .min_by(|&a, &b| {
                                distance(self.nodes[a].pos, q.pos)
                                    .total_cmp(&distance(self.nodes[b].pos, q.pos))
                            })
                    })
                })
                .ok_or(PathError::NoTriangle { which, at: q.pos });
        }

        let is_interior = matches!(q.space, Space::Interior(_));

        // TES4 load-door pivots can be above the entry tread. Use the
        // same snap as connect() for the local walk to that portal. The
        // tighter ordinary floor band can otherwise prefer a distant
        // balcony and append an unwalkable final segment across a railing.
        if is_interior && self.transitions.get(&q.space).is_some_and(|edges|
            edges.iter().any(|(source, _, _)| source.pos == q.pos))
        {
            if let Some(anchor) = self.snap_door_endpoint(q) {
                return Ok(anchor);
            }
        }

        let try_snap = |match_sub: bool| -> Option<usize> {
            let sub_ok = |i: usize| {
                !match_sub
                    || (self.subspace[i] == q_sub
                        && Self::segment_respects_subspaces(vols, q.pos, self.nodes[i].pos))
            };
            // In multi-level interiors, prefer strict same-floor connected nodes
            // (`|dz| <= 72u`, then `<= 128u`) so upper-story targets never snap
            // through the ceiling or onto a mid-stair landing below the target level.
            let same_floor = is_interior
                .then(|| {
                    self.nearest(q, 512., |i| {
                        self.connected[i]
                            && sub_ok(i)
                            && (self.nodes[i].pos[2] - q.pos[2]).abs() <= 72.0
                    })
                    .or_else(|| {
                        self.nearest(q, 1024., |i| {
                            self.connected[i]
                                && sub_ok(i)
                                && (self.nodes[i].pos[2] - q.pos[2]).abs() <= 72.0
                        })
                    })
                    .or_else(|| {
                        self.nearest(q, 512., |i| {
                            self.connected[i]
                                && sub_ok(i)
                                && (self.nodes[i].pos[2] - q.pos[2]).abs() <= 128.0
                        })
                    })
                    .or_else(|| {
                        self.nearest(q, 1024., |i| {
                            self.connected[i]
                                && sub_ok(i)
                                && (self.nodes[i].pos[2] - q.pos[2]).abs() <= 128.0
                        })
                    })
                })
                .flatten();
            // A nearby bridge deck can win the 3D search even when the bank below
            // is in the next bucket. Keep a good local match and only widen the
            // search for a connected point on the requested layer on a large Z miss.
            // An exterior load door whose pivot sits above its reciprocal XTEL
            // landing is already on its requested floor when `closest` matches
            // that landing — do not steal it onto a distant hillside node.
            let closest = same_floor
                .or_else(|| self.nearest(q, 512., |i| self.connected[i] && sub_ok(i)));
            if !is_interior
                && closest.is_none_or(|i| {
                    (self.nodes[i].pos[2] - q.pos[2]).abs() > 128.
                        && self
                            .door_landing_near(q.space, q.pos, self.nodes[i].pos[2], 128.)
                            .is_none()
                })
            {
                if let Some(i) = self.nearest(q, 1024., |i| {
                    self.connected[i] && sub_ok(i) && (self.nodes[i].pos[2] - q.pos[2]).abs() <= 128.
                }) {
                    return Some(i);
                }
            }
            closest
                .or_else(|| self.nearest(q, 1024., |i| self.connected[i] && sub_ok(i)))
                .or_else(|| {
                    self.nearest_weighted(q, 1024., 0.25, |i| self.connected[i] && sub_ok(i))
                })
                .or_else(|| self.nearest(q, 512., sub_ok))
                .or_else(|| self.nearest(q, 1024., sub_ok))
        };

        let found = if has_subs {
            try_snap(true)
        } else {
            try_snap(false)
        };
        found.ok_or(PathError::NoTriangle { which, at: q.pos })
    }

    #[allow(clippy::too_many_arguments)]
    fn search_with_policy(
        &self,
        from: Place,
        to: Place,
        p: &PathParams,
        nav: &NavGraph,
        guide: impl Fn(Place) -> (usize, u64),
        local: bool,
        edge_policy: impl Fn(Place, Place) -> EdgePolicy,
    ) -> Result<Path, PathError> {
        let start = self.snap_query(from, "start")?;
        let mut end = self.snap_query(to, "goal")?;
        if !local && !p.doors && start != end {
            if start < self.wcc.len()
                && end < self.wcc.len()
                && self.wcc[start] != self.wcc[end]
            {
                return Err(PathError::Unreachable { expanded: 0 });
            }
            if self.scc_valid
                && start < self.scc.len()
                && end < self.scc.len()
                && self.scc[start] < self.scc[end]
            {
                return Err(PathError::Unreachable { expanded: 0 });
            }
        }
        let mut closest = start;
        let mut queue = BinaryHeap::from([Reverse((0usize, 0u64, 0u64, start))]);
        let mut prev = HashMap::from([(start, (0u64, start, None))]);
        let mut expanded = 0;
        let mut closed = HashSet::new();
        while let Some(Reverse((_, _, cost, i))) = queue.pop() {
            if cost != prev[&i].0 || !closed.insert(i) {
                continue;
            }
            if i == end {
                break;
            }
            if local {
                if distance(self.nodes[i].pos, to.pos) < distance(self.nodes[closest].pos, to.pos) {
                    closest = i;
                }
                if expanded >= p.max_expanded.min(4999) {
                    break;
                }
            }
            expanded += 1;
            if expanded > p.max_expanded {
                return Err(PathError::TooFar { expanded });
            }
            let mut relax = |j, weight: f32, door: Option<DoorEdge>| {
                let next = cost + (weight * 16.).max(1.) as u64;
                if !closed.contains(&j) && prev.get(&j).is_none_or(|v| next < v.0) {
                    prev.insert(j, (next, i, door));
                    let (rank, estimate) = guide(self.nodes[j]);
                    queue.push(Reverse((rank, next.saturating_add(estimate), next, j)));
                }
            };
            for &j in &self.edges[i] {
                if !self.node_enabled[j] {
                    continue;
                }
                let policy_mult = match edge_policy(self.nodes[i], self.nodes[j]) {
                    EdgePolicy::Allow => 1.0,
                    EdgePolicy::Penalty(m) if m.is_finite() && m > 0.0 => m,
                    EdgePolicy::Penalty(_) | EdgePolicy::Block => continue,
                };
                let w = distance(self.nodes[i].pos, self.nodes[j].pos)
                    * self.edge_auto_multiplier(i, j)
                    * policy_mult;
                relax(j, w, None);
            }
            if local {
                continue;
            }
            for &d in self.doors.get(&i).into_iter().flatten() {
                if !Self::allowed(&d, p, nav) {
                    continue;
                }
                let j = d.to as usize;
                if !self.node_enabled[j] {
                    continue;
                }
                relax(
                    j,
                    p.door_cost
                        + distance(self.nodes[i].pos, d.door_at.unwrap())
                        + distance(d.arrival, self.nodes[j].pos),
                    Some(d),
                );
            }
        }
        if local && !closed.contains(&end) {
            // A nearby, connected interior anchor on another island is
            // evidence against a blind final chord. Leave that join to
            // collision-aware routing. Keep best-effort exterior searches.
            if matches!(to.space, Space::Interior(_))
                && self.space_has_pgrd.contains(&to.space)
                && self.connected[end]
                && distance(self.nodes[end].pos, to.pos) <= 128.
            {
                return Err(PathError::Unreachable { expanded });
            }
            // Never bridge a best-effort local approach across or through an isolated `SBSP`
            // SubSpace volume when no authored path reached `to`'s subspace!
            if self.subspace[closest] != self.subspace[end]
                || !Self::segment_respects_subspaces(
                    self.subspaces_in(to.space),
                    self.nodes[closest].pos,
                    to.pos,
                )
            {
                return Err(PathError::Unreachable { expanded });
            }
            end = closest;
        }
        let mut route = Vec::new();
        let mut i = end;
        loop {
            let &(_, parent, door) = prev.get(&i).ok_or(PathError::Unreachable { expanded })?;
            route.push((self.nodes[i], door));
            if i == start {
                break;
            }
            i = parent;
        }
        // [design] Interior anchors can sit inside in-place hinges too.
        // Those doors have no XTEL edge in this graph. Only trim the
        // already-walked prefix of the searched directed edge, never a
        // portal, an off-grid goal chord or an edge on another floor.
        if let [.., (next, None), (seed, None)] = route.as_slice() {
            if matches!(from.space, Space::Interior(_))
                && self.space_has_pgrd.contains(&from.space)
                && on_departing_edge(from.pos, seed.pos, next.pos)
                && self.segment_respects_subspaces_places(from, *next)
                && edge_policy(from, *next) == EdgePolicy::Allow
            {
                route.pop();
            }
        }
        let leg = |space, pos| Leg {
            space,
            points: vec![pos],
            corridor: vec![],
            door: None,
            door_stops: vec![],
            hops: vec![],
        };
        let mut current = leg(from.space, from.pos);
        let mut legs = Vec::new();
        for (node, door) in route.into_iter().rev() {
            if let Some(d) = door {
                current.points.push(d.door_at.unwrap());
                current.door = Some(d);
                legs.push(current);
                current = leg(node.space, d.arrival);
            }
            current.points.push(node.pos);
        }
        current.points.push(to.pos);
        legs.push(current);
        let length = legs
            .iter()
            .flat_map(|l| l.points.windows(2))
            .map(|w| distance(w[0], w[1]))
            .sum();
        Ok(Path {
            legs,
            length,
            expanded,
            start_snap: 0.,
            goal_snap: 0.,
        })
    }
}

#[cfg(test)]
mod dungeon_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Follower, Steer};
    use fnv_world::pathgrid::{InterCellConnection, PathGridPoint, PathGridRefLink};
    fn grid(cell: u32, x: f32) -> PathGrid {
        PathGrid {
            cell,
            form_id: cell + 100,
            points: [x, x + 100., x + 200.]
                .map(|x| PathGridPoint {
                    pos: [x, 0., 0.],
                    connection_count: 1,
                    auto_generated: false,
                    enabled: true,
                })
                .to_vec(),
            adjacency: vec![vec![1], vec![2], vec![]],
            inter_cell: vec![],
            ref_links: vec![],
        }
    }
    fn at(space: Space, x: f32) -> Place {
        Place {
            space,
            pos: [x, 0., 0.],
        }
    }
    #[test]
    fn t141d_installed_exterior_endpoint_layers() {
        let Some(root) = std::env::var_os("NVF_OBLIVION_DATA") else {
            return;
        };
        let plugins =
            [
                fnv_esm::Plugin::open(&std::path::Path::new(&root).join("Data/Oblivion.esm"))
                    .unwrap(),
            ];
        let lo = LoadOrder::new(&plugins).unwrap();
        let schema = Schema::load_dir(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/oblivion"),
        )
        .unwrap();
        let ix = WorldIndex::build(&lo, &schema);
        let g = PathGrids::load(&lo, &schema, &ix, &mut NavGraph::default());
        let placed = |id| {
            let (pi, rec) = winner(&lo, id).unwrap();
            let data = Fields::new(rec, pi, &schema).unwrap().get(b"DATA").unwrap();
            Place {
                space: Space::World(60),
                pos: fnv_world::fields::vec3(&data["position"]).unwrap(),
            }
        };
        let bank = placed(0x51f87);
        let box_goal = placed(0x191f4);
        let lower = g.nodes[g.snap_query(box_goal, "goal").unwrap()];
        let start = g.nodes[g.snap_query(bank, "start").unwrap()];
        let deck = Place {
            pos: [box_goal.pos[0], box_goal.pos[1], 351.],
            ..box_goal
        };
        let upper = g.nodes[g.snap_query(deck, "goal").unwrap()];
        assert!(
            (lower.pos[2] - box_goal.pos[2]).abs() <= 128.,
            "from={bank:?} start={start:?} goal={box_goal:?} lower={lower:?} upper={upper:?}"
        );
        assert!((start.pos[2] - bank.pos[2]).abs() <= 128.);
        assert!((upper.pos[2] - deck.pos[2]).abs() <= 72.);
    }

    #[test]
    fn t141d_stacked_exterior_both_ends() {
        for cell in [10, 980] {
            let s = Space::World(cell);
            let mut lower = grid(cell, 600.);
            lower.points.iter_mut().for_each(|p| p.pos[2] = 10.);
            let mut upper = grid(cell, 0.);
            upper.points.iter_mut().for_each(|p| p.pos[2] = 330.);
            let g = PathGrids::assemble(BTreeMap::from([(cell, lower), (cell + 1, upper)]), |_| {
                Some(s)
            });
            for which in ["start", "goal"] {
                for z in [10., 330.] {
                    let q = Place {
                        space: s,
                        pos: [0., 0., z],
                    };
                    assert_eq!(g.nodes[g.snap_query(q, which).unwrap()].pos[2], z);
                }
            }
        }
    }

    #[test]
    fn t141d_t141r_elevated_exterior_door_keeps_doorstep_matching_reciprocal_landing() {
        for base in [10u32, 980u32] {
            let ext = Space::World(base);
            let room = Space::Interior(base + 1);
            let mut doorstep = grid(base, 0.);
            doorstep.points.iter_mut().for_each(|p| p.pos[2] = 0.);
            let mut hillside = grid(base + 2, 650.);
            hillside.points.iter_mut().for_each(|p| p.pos[2] = 120.);
            let inside = grid(base + 1, 0.);
            let mut g = PathGrids::assemble(
                BTreeMap::from([
                    (base, doorstep),
                    (base + 2, hillside),
                    (base + 1, inside),
                ]),
                |c| Some(if c == base + 1 { room } else { ext }),
            );
            let door_pivot = Place {
                space: ext,
                pos: [0., 60., 190.],
            };
            let room_door = Place {
                space: room,
                pos: [0., 0., 0.],
            };
            // Ground-floor tall exterior door: elevated pivot (z=190) with reciprocal
            // XTEL landing on the doorstep (z=0). Must keep the doorstep node (z=0),
            // not widen to the 650u hillside node (z=120).
            g.connect(
                door_pivot,
                room_door,
                DoorEdge {
                    door: base + 100,
                    to_door: base + 101,
                    arrival: room_door.pos,
                    arrival_heading: 0.,
                    to: 0,
                    door_at: Some(door_pivot.pos),
                },
            );
            g.connect(
                room_door,
                door_pivot,
                DoorEdge {
                    door: base + 101,
                    to_door: base + 100,
                    arrival: [0., 20., 0.],
                    arrival_heading: 0.,
                    to: 0,
                    door_at: Some(room_door.pos),
                },
            );
            assert_eq!(g.nodes[g.snap_query(door_pivot, "goal").unwrap()].pos[2], 0.);

            // Control 1: Stacked balcony door whose reciprocal landing is on the
            // balcony (z=220) must NOT treat the ground doorstep (z=0) as its layer.
            let balcony_pivot = Place {
                space: ext,
                pos: [0., 60., 220.],
            };
            g.connect(
                balcony_pivot,
                room_door,
                DoorEdge {
                    door: base + 200,
                    to_door: base + 201,
                    arrival: room_door.pos,
                    arrival_heading: 0.,
                    to: 0,
                    door_at: Some(balcony_pivot.pos),
                },
            );
            g.connect(
                room_door,
                balcony_pivot,
                DoorEdge {
                    door: base + 201,
                    to_door: base + 200,
                    arrival: [0., 20., 220.],
                    arrival_heading: 0.,
                    to: 0,
                    door_at: Some(room_door.pos),
                },
            );
            assert_eq!(
                g.nodes[g.snap_query(balcony_pivot, "goal").unwrap()].pos[2],
                120.
            );

            // Control 2: Non-door exterior query at the same height still widens to
            // the same-layer hillside node (preserving T141D under-bridge/layer snap).
            let non_door = Place {
                space: ext,
                pos: [10., 60., 190.],
            };
            assert_eq!(g.nodes[g.snap_query(non_door, "goal").unwrap()].pos[2], 120.);
        }
    }

    #[test]
    fn t146b_refusal_partitions_only_this_query() {
        for (cell, offset, rotate) in [(100, 0., false), (750, 2300., true)] {
            let space = Space::Interior(cell);
            let mut raw = grid(cell, offset);
            let mut far = grid(cell, offset + 400.);
            raw.points.append(&mut far.points);
            raw.adjacency = vec![
                vec![1],
                vec![0, 2],
                vec![1, 3],
                vec![2, 4],
                vec![3, 5],
                vec![4],
            ];
            if rotate {
                for p in &mut raw.points {
                    p.pos.swap(0, 1);
                }
            }
            let point = |i: usize| Place {
                space,
                pos: raw.points[i].pos,
            };
            let [a, b, c, d] = [0, 2, 3, 5].map(point);
            let g = PathGrids::assemble([(cell, raw)].into(), |_| Some(space));
            let deny = |u, v| (u, v) == (b, c) || (u, v) == (c, b);
            assert!(g.interior_gaps(a, d, 100, &[]).is_none());
            let gaps = g.interior_gaps_avoiding(a, d, 100, &[], deny).unwrap();
            assert_eq!(gaps.len(), 1);
            assert!(!deny(gaps[0].0, gaps[0].1));
            assert!(g
                .interior_gaps_avoiding(a, d, 100, &[], |_, _| true)
                .is_none());
            assert!(g.interior_gaps(a, d, 100, &[]).is_none());
        }
    }

    #[test]
    fn t129_candidates_are_local_and_never_reverse_an_authored_edge() {
        for cell in [220, 761] {
            let room = Space::Interior(cell);
            let mut far = grid(cell + 1, 400.);
            far.form_id += 7;
            let g = PathGrids::assemble(
                BTreeMap::from([(cell, grid(cell, 0.)), (cell + 1, far)]),
                |_| Some(room),
            );
            let a = at(room, 0.);
            let b = at(room, 600.);
            let blocked = [(at(room, 200.), at(room, 400.))];
            assert_ne!(g.interior_gaps(a, b, 100, &blocked).unwrap(), blocked);
            assert!(g.interior_gaps(a, b, 0, &[]).is_none());
            assert!(g.interior_gaps(at(room, 200.), a, 100, &[]).is_none());
            assert_eq!(g.interior_gaps(a, b, 100, &[]).unwrap(), vec![(at(room, 200.), at(room, 400.))]);
            assert!(g.route(a, b, &PathParams::default(), &NavGraph::default()).is_err());
        }
    }

    #[test]
    fn t151b_local_edges_follow_direction_and_live_toggles() {
        let s = Space::World(87);
        let mut raw = grid(3, 0.);
        raw.ref_links.push(fnv_world::pathgrid::PathGridRefLink { reference: 41, points: vec![1] });
        let mut g = PathGrids::assemble(BTreeMap::from([(3, raw)]), |_| Some(s));
        let local = |g: &PathGrids| g.local_edges(at(s, 0.), 101.);
        assert_eq!(local(&g), [(at(s, 0.), at(s, 100.))]);
        assert!(g.local_edges(at(Space::World(1), 0.), 101.).is_empty());
        g.set_linked_points_enabled(41, false);
        assert!(local(&g).is_empty());
        g.set_linked_points_enabled(41, true);
        assert_eq!(local(&g).len(), 1);
    }

    #[test]
    fn off_grid_crossing_requires_exact_existing_endpoints() {
        let space = Space::World(1);
        let mut g = PathGrids::assemble(
            BTreeMap::from([(1, grid(1, 0.)), (2, grid(2, 5000.))]),
            |_| Some(space),
        );
        let a = at(space, 200.);
        let b = at(space, 5000.);
        let nav = NavGraph::default();
        let params = PathParams::default();
        assert!(!g.link_points(a, at(space, 5005.)));
        assert!(!g.link_points(a, at(Space::World(2), 5000.)));
        assert!(g.route(a, b, &params, &nav).is_err());
        assert!(g.link_points(a, b));
        for (start, end) in [(a, b), (b, a)] {
            let path = g.route(start, end, &params, &nav).unwrap();
            assert_eq!(path.length, 4800.);
            assert!(path.legs[0].door.is_none());
        }
    }

    #[test]
    fn walks_directed_points_from_actual_feet() {
        let s = Space::Interior(1);
        let g = PathGrids::assemble(BTreeMap::from([(1, grid(1, 0.))]), |_| Some(s));
        let plan = |a, b| {
            g.route(
                at(s, a),
                at(s, b),
                &PathParams::default(),
                &NavGraph::default(),
            )
        };
        let path = plan(-50., 230.).unwrap();
        assert_eq!(
            path.legs[0].points,
            [-50., 0., 100., 200., 230.].map(|x| at(s, x).pos)
        );
        assert!(matches!(
            plan(230., -50.),
            Err(PathError::Unreachable { .. })
        ));
    }
    #[test]
    fn door_connect_and_snap_fall_back_past_512_up_to_1024() {
        let a = Space::World(1);
        let b = Space::Interior(2);
        let mut g =
            PathGrids::assemble(BTreeMap::from([(1, grid(1, 0.)), (2, grid(2, 0.))]), |c| {
                Some(if c == 1 { a } else { b })
            });
        // 696u away from point (200, 0, 0) in World(1) exceeds 512u (single bucket ring)
        // but succeeds via the 1024u fallback without shifting closer doors.
        let src = Place {
            space: a,
            pos: [896., 0., 0.],
        };
        let dst = Place {
            space: b,
            pos: [10., 0., 0.],
        };
        g.connect(
            src,
            dst,
            DoorEdge {
                door: 0x120B2,
                to_door: 0x59692,
                arrival: dst.pos,
                arrival_heading: 0.,
                to: 0,
                door_at: Some(src.pos),
            },
        );
        let nav = NavGraph::default();
        let params = PathParams::default();
        let path = g.route(src, at(b, 200.), &params, &nav).unwrap();
        assert!(g.local_approach(src, dst, &params, &nav).is_err());
        let mut limited = params.clone();
        limited.max_expanded = 0;
        assert_eq!(
            g.local_approach(at(a, 0.), src, &limited, &nav)
                .unwrap()
                .expanded,
            0
        );
        assert_eq!(path.legs[0].door.unwrap().door, 0x120B2);
        assert_eq!(path.legs.last().unwrap().space, b);
    }
    #[test]
    fn pgri_stays_in_world_and_crosses_cell() {
        let mut a = grid(1, 0.);
        a.inter_cell.push(InterCellConnection {
            point_index: 2,
            target_pos: [401., 0., 0.],
        });
        let g = PathGrids::assemble(
            BTreeMap::from([(1, a), (2, grid(2, 400.)), (3, grid(3, 401.))]),
            |id| Some(Space::World(if id == 3 { 9 } else { 8 })),
        );
        let plan = |world| {
            g.route(
                at(Space::World(8), 0.),
                at(Space::World(world), 600.),
                &PathParams::default(),
                &NavGraph::default(),
            )
        };
        assert_eq!(plan(8).unwrap().legs[0].points[4][0], 400.);
        assert!(plan(9).is_err());
    }

    #[test]
    fn pgri_fallback_bridges_16_to_32u_border_drift_while_preferring_tight_match() {
        let space = Space::World(42);
        // Cell 1 ends at x=200 with a PGRI link targeting x=424 (24u drift from cell 2's x=400).
        let mut c1 = grid(1, 0.);
        c1.inter_cell.push(InterCellConnection {
            point_index: 2,
            target_pos: [424., 0., 0.],
        });
        // Cell 3 ends at x=2000 with a PGRI link targeting x=2500 (50u drift -> must NOT link).
        let mut c3 = grid(3, 2000.);
        c3.inter_cell.push(InterCellConnection {
            point_index: 2,
            target_pos: [2450., 0., 0.],
        });
        let g = PathGrids::assemble(
            BTreeMap::from([
                (1, c1),
                (2, grid(2, 400.)),
                (3, c3),
                (4, grid(4, 2500.)),
            ]),
            |_| Some(space),
        );
        let nav = NavGraph::default();
        let params = PathParams::default();
        // 24u drift (inside 16..32u fallback) connects seamlessly across cells!
        let ok = g
            .route(at(space, 0.), at(space, 600.), &params, &nav)
            .expect("PGRI 16..32u fallback must connect drifted border seam");
        assert!(ok.legs[0].points.contains(&[400., 0., 0.]));
        // 50u drift (> 32u) must not spuriously connect unrelated cells.
        assert!(g.route(at(space, 2000.), at(space, 2700.), &params, &nav).is_err());
    }

    #[test]
    fn pgag_prefers_hand_placed_road_over_auto_generated_wilderness() {
        // Two routes from start (0,0,0) to goal (400,0,0):
        // - Wilderness shortcut via auto-generated nodes (1,2): length ~416u
        // - Hand-placed road via nodes (3,4) curved slightly north: length ~448u (only 7.7% longer)
        // With HAND_PLACED_COST_MULT (0.85) vs AUTO_GENERATED_COST_MULT (1.18), the hand-placed road wins!
        let pg = PathGrid {
            cell: 10,
            form_id: 110,
            points: vec![
                PathGridPoint { pos: [0., 0., 0.], connection_count: 2, auto_generated: false, enabled: true },
                PathGridPoint { pos: [130., -40., 0.], connection_count: 2, auto_generated: true, enabled: true },
                PathGridPoint { pos: [270., -40., 0.], connection_count: 2, auto_generated: true, enabled: true },
                PathGridPoint { pos: [130., 80., 0.], connection_count: 2, auto_generated: false, enabled: true },
                PathGridPoint { pos: [270., 80., 0.], connection_count: 2, auto_generated: false, enabled: true },
                PathGridPoint { pos: [400., 0., 0.], connection_count: 2, auto_generated: false, enabled: true },
            ],
            adjacency: vec![
                vec![1, 3],
                vec![0, 2],
                vec![1, 5],
                vec![0, 4],
                vec![3, 5],
                vec![2, 4],
            ],
            inter_cell: vec![],
            ref_links: vec![],
        };
        let space = Space::World(60);
        let g = PathGrids::assemble(BTreeMap::from([(10, pg)]), |_| Some(space));
        let path = g
            .route(at(space, 0.), at(space, 400.), &PathParams::default(), &NavGraph::default())
            .expect("road route");
        assert!(
            path.legs[0].points.contains(&[130., 80., 0.])
                && path.legs[0].points.contains(&[270., 80., 0.]),
            "hand-placed road (PGAG=0) must be preferred over auto-generated shortcut (PGAG=1): {:?}",
            path.legs[0].points
        );
    }

    #[test]
    fn sbsp_isolates_snapping_across_floors_and_walls() {
        // Multi-story tower with two PGRD chains directly above each other (only 90u apart in Z,
        // normally close enough to risk cross-floor snap):
        // - Lower chain at z=0: (0,0,0) <-> (200,0,0)
        // - Upper chain at z=90: (0,0,90) <-> (200,0,90) enclosed in an SBSP SubSpace!
        let pg = PathGrid {
            cell: 20,
            form_id: 120,
            points: vec![
                PathGridPoint { pos: [0., 0., 0.], connection_count: 1, auto_generated: false, enabled: true },
                PathGridPoint { pos: [200., 0., 0.], connection_count: 1, auto_generated: false, enabled: true },
                PathGridPoint { pos: [0., 0., 90.], connection_count: 1, auto_generated: false, enabled: true },
                PathGridPoint { pos: [200., 0., 90.], connection_count: 1, auto_generated: false, enabled: true },
            ],
            adjacency: vec![vec![1], vec![0], vec![3], vec![2]],
            inter_cell: vec![],
            ref_links: vec![],
        };
        let space = Space::Interior(20);
        let mut g = PathGrids::assemble(BTreeMap::from([(20, pg)]), |_| Some(space));
        // Enclose ONLY the upper chamber [z in 60..140] inside SBSP 0x9001.
        g.add_subspace(SubSpaceVolume::axis_aligned(
            0x9001,
            space,
            [100., 0., 100.],
            [150., 100., 40.],
        ));

        // Actor inside the upper SBSP at z=65 (closer vertically to z=90? Actually 65 is only 65u from z=0
        // and 25u from z=90; test z=62 near an upper wall where x=20 is inside SBSP!):
        let in_upper = Place { space, pos: [20., 0., 62.] };
        let goal_upper = Place { space, pos: [190., 0., 62.] };
        assert_eq!(g.subspace_at(in_upper), Some(0x9001));
        let upper_path = g
            .route(in_upper, goal_upper, &PathParams::default(), &NavGraph::default())
            .expect("upper SBSP route");
        assert!(
            upper_path.legs[0].points.iter().any(|p| (p[2] - 90.).abs() < 1.),
            "actor inside SBSP must snap to nodes inside the same SBSP: {:?}",
            upper_path.legs[0].points
        );

        // Actor outside SBSP at z=55 (closer in Z to z=90 than z=0! 35u vs 55u!) MUST stay outside
        // the SBSP and snap to the lower floor (z=0), NOT penetrate into SBSP 0x9001!
        let outside = Place { space, pos: [20., 0., 55.] };
        let outside_goal = Place { space, pos: [190., 0., 55.] };
        assert_eq!(g.subspace_at(outside), None);
        let lower_path = g
            .route(outside, outside_goal, &PathParams::default(), &NavGraph::default())
            .expect("outside SBSP route");
        assert!(
            lower_path.legs[0].points.iter().any(|p| p[2].abs() < 1.),
            "actor outside SBSP must snap to non-SBSP nodes even when an SBSP node is closer: {:?}",
            lower_path.legs[0].points
        );
    }

    #[test]
    fn pgrl_sync_reconciles_disable_restore_enable_and_world_invalidation() {
        // Diamond graph in an exterior World space:
        // 0 -> 1 (short, linked to TWO refs 0x7001 and 0x7002) -> 3; 0 -> 2 (detour) -> 3.
        let pg = PathGrid {
            cell: 30,
            form_id: 130,
            points: vec![
                PathGridPoint { pos: [0., 0., 0.], connection_count: 2, auto_generated: false, enabled: true },
                PathGridPoint { pos: [100., 0., 0.], connection_count: 2, auto_generated: false, enabled: true },
                PathGridPoint { pos: [100., 200., 0.], connection_count: 2, auto_generated: false, enabled: true },
                PathGridPoint { pos: [200., 0., 0.], connection_count: 2, auto_generated: false, enabled: true },
            ],
            adjacency: vec![vec![1, 2], vec![0, 3], vec![0, 3], vec![1, 2]],
            inter_cell: vec![],
            ref_links: vec![
                PathGridRefLink {
                    reference: 0x7001,
                    points: vec![1],
                },
                PathGridRefLink {
                    reference: 0x7002,
                    points: vec![1],
                },
            ],
        };
        let space = Space::World(30);
        let mut g = PathGrids::assemble(BTreeMap::from([(30, pg)]), |_| Some(space));
        let nav = NavGraph::default();
        let params = PathParams::default();

        // Initially node 1 is enabled -> routes straight through (100, 0, 0).
        let p0 = g.route(at(space, 0.), at(space, 200.), &params, &nav).unwrap();
        assert!(p0.legs[0].points.contains(&[100., 0., 0.]));

        // Step 1: Conflicting refs — 0x7001 disabled, 0x7002 enabled -> disable wins!
        let toggles_dis = BTreeMap::from([(0x7001, false), (0x7002, true)]);
        let changed = g.sync_linked_point_toggles(&toggles_dis);
        assert_eq!(changed, BTreeSet::from([space]));
        assert!(!g.is_node_enabled(1));
        let p1 = g.route(at(space, 0.), at(space, 200.), &params, &nav).unwrap();
        assert!(p1.legs[0].points.contains(&[100., 200., 0.]));
        assert!(!p1.legs[0].points.contains(&[100., 0., 0.]));
        // Re-syncing identical map is idempotent (no spurious invalidation).
        assert!(g.sync_linked_point_toggles(&toggles_dis).is_empty());

        // Step 2: Load earlier snapshot WITHOUT the toggle -> stale override removed -> baseline restored!
        let changed_restore = g.sync_linked_point_toggles(&BTreeMap::new());
        assert_eq!(changed_restore, BTreeSet::from([space]));
        assert!(g.is_node_enabled(1));
        let p2 = g.route(at(space, 0.), at(space, 200.), &params, &nav).unwrap();
        assert!(p2.legs[0].points.contains(&[100., 0., 0.]));

        // Step 3: Disable then explicit enable -> restores cleanly!
        assert_eq!(
            g.sync_linked_point_toggles(&BTreeMap::from([(0x7001, false)])),
            BTreeSet::from([space])
        );
        assert!(!g.is_node_enabled(1));
        assert_eq!(
            g.sync_linked_point_toggles(&BTreeMap::from([(0x7001, true)])),
            BTreeSet::from([space])
        );
        assert!(g.is_node_enabled(1));
    }

    #[test]
    fn rotated_scaled_sbsp_strictly_blocks_outside_fallback_until_inside_anchor_and_link_exist() {
        // Rotated 45° around Z and scaled 2.0x SubSpace box centered at (200, 0, 100)
        // with full DNAM dimensions (100, 100, 80) -> half_extents (100, 100, 80) after scale 2.0.
        let space = Space::Interior(0x5B50);
        let box_center = [200.0, 0.0, 100.0];
        let vol = SubSpaceVolume::from_placement(
            0x9099,
            space,
            box_center,
            [100.0, 100.0, 80.0],
            [0.0, 0.0, std::f32::consts::FRAC_PI_4],
            2.0,
        );
        assert!(vol.contains(box_center));
        // Point outside the rotated diamond corner (dx=110, dy=110 -> local lx=155.6 > 100) is outside!
        assert!(!vol.contains([310.0, 110.0, 100.0]));
        // Point along the rotated diagonal (dx=80, dy=80 -> local lx=113.1 > 100 -> outside;
        // dx=60, dy=60 -> local lx=84.85 <= 100 -> inside!).
        assert!(vol.contains([260.0, 60.0, 100.0]));

        // Case A: ONLY outside nodes exist — no enabled node inside the rotated/scaled SBSP!
        let pg_outside_only = PathGrid {
            cell: 0x5B50,
            form_id: 0x5B51,
            points: vec![
                PathGridPoint { pos: [0., 0., 100.], connection_count: 1, auto_generated: false, enabled: true },
                PathGridPoint { pos: [50., 0., 100.], connection_count: 1, auto_generated: false, enabled: true },
            ],
            adjacency: vec![vec![1], vec![0]],
            inter_cell: vec![],
            ref_links: vec![],
        };
        let mut g_empty_box = PathGrids::assemble(BTreeMap::from([(0x5B50, pg_outside_only)]), |_| Some(space));
        g_empty_box.add_subspace(vol);
        let inside_pt = Place { space, pos: [260.0, 60.0, 100.0] };
        let outside_pt = Place { space, pos: [0.0, 0.0, 100.0] };
        assert_eq!(g_empty_box.subspace_at(inside_pt), Some(0x9099));
        assert_eq!(g_empty_box.subspace_at(outside_pt), None);
        // Strict isolation: MUST NOT fall back to outside points!
        assert!(g_empty_box.nearest_point_any(inside_pt).is_none());
        assert!(g_empty_box.nearest_point_in_space(inside_pt, 1024.0).is_none());
        assert!(g_empty_box.nearest_connected_in_space(inside_pt, 1024.0).is_none());
        assert!(g_empty_box
            .route(inside_pt, outside_pt, &PathParams::default(), &NavGraph::default())
            .is_err());

        // Case B: Add an inside anchor WITH an explicit authored PGRR crossing link -> succeeds!
        let pg_linked = PathGrid {
            cell: 0x5B50,
            form_id: 0x5B52,
            points: vec![
                PathGridPoint { pos: [0., 0., 100.], connection_count: 1, auto_generated: false, enabled: true },
                PathGridPoint { pos: [50., 0., 100.], connection_count: 2, auto_generated: false, enabled: true },
                PathGridPoint { pos: [240., 40., 100.], connection_count: 1, auto_generated: false, enabled: true },
            ],
            adjacency: vec![vec![1], vec![0, 2], vec![1]],
            inter_cell: vec![],
            ref_links: vec![],
        };
        let mut g_linked = PathGrids::assemble(BTreeMap::from([(0x5B50, pg_linked)]), |_| Some(space));
        g_linked.add_subspace(vol);
        let path = g_linked
            .route(inside_pt, outside_pt, &PathParams::default(), &NavGraph::default())
            .expect("inside SBSP anchor with explicit authored link must route across boundary");
        assert!(path.legs[0].points.contains(&[240., 40., 100.]));
        assert!(path.legs[0].points.contains(&[50., 0., 100.]));
    }

    #[test]
    fn identical_disconnected_worlds_with_changed_ids_never_link_without_authored_edge() {
        // Generic F1 control: two identical disconnected island layouts under different world IDs
        // never create any cross-island link until an explicit authored link is added, and deleting
        // that authored link disconnects them again!
        for world_id in [60u32, 0x9999u32] {
            let space = Space::World(world_id);
            let nav = NavGraph::default();
            let params = PathParams::default();
            let make_disconnected = || {
                PathGrids::assemble(
                    BTreeMap::from([(10, grid(10, 0.)), (20, grid(20, 4000.))]),
                    |_| Some(space),
                )
            };
            let g_raw = make_disconnected();
            assert!(
                g_raw.route(at(space, 0.), at(space, 4200.), &params, &nav).is_err(),
                "world {world_id} must remain disconnected without an authored link"
            );

            // Adding an explicit authored PGRI inter-cell link connects the two cells.
            let mut c1 = grid(10, 0.);
            c1.inter_cell.push(InterCellConnection {
                point_index: 2,
                target_pos: [4000., 0., 0.],
            });
            let g_authored = PathGrids::assemble(
                BTreeMap::from([(10, c1), (20, grid(20, 4000.))]),
                |_| Some(space),
            );
            assert!(
                g_authored.route(at(space, 0.), at(space, 4200.), &params, &nav).is_ok(),
                "world {world_id} must connect when an authored PGRI link is present"
            );

            // Removing the authored link disconnects again.
            let g_removed = make_disconnected();
            assert!(g_removed.route(at(space, 0.), at(space, 4200.), &params, &nav).is_err());
        }
    }

    #[test]
    fn pgrd_less_interior_synthesizes_virtual_portal_nodes_for_load_doors() {
        // World(1) has a normal PGRD; Interior(99) has ZERO PGRD nodes (like 213 vanilla interiors)
        // with TWO load doors: Front Door -> World(1), Back Door -> Interior(2).
        let ext = Space::World(1);
        let no_pgrd_room = Space::Interior(99);
        let back_room = Space::Interior(2);
        let mut g = PathGrids::assemble(
            BTreeMap::from([(1, grid(1, 0.)), (2, grid(2, 0.))]),
            |c| Some(if c == 1 { ext } else { back_room }),
        );
        let front_ext = Place { space: ext, pos: [200., 0., 0.] };
        let front_in = Place { space: no_pgrd_room, pos: [0., 0., 0.] };
        let back_in = Place { space: no_pgrd_room, pos: [300., 0., 0.] };
        let back_dst = Place { space: back_room, pos: [0., 0., 0.] };

        g.connect(
            front_ext,
            front_in,
            DoorEdge { door: 0xA001, to_door: 0xA002, arrival: front_in.pos, arrival_heading: 0., to: 0, door_at: Some(front_ext.pos) },
        );
        g.connect(
            back_in,
            back_dst,
            DoorEdge { door: 0xA003, to_door: 0xA004, arrival: back_dst.pos, arrival_heading: 0., to: 0, door_at: Some(back_in.pos) },
        );

        let nav = NavGraph::default();
        let params = PathParams::default();
        // Route from World(1) THROUGH the PGRD-less Interior(99) into Interior(2)!
        let path = g
            .route(at(ext, 0.), at(back_room, 200.), &params, &nav)
            .expect("PGRD-less interior must route via synthesized virtual portal nodes");
        assert_eq!(path.legs.len(), 3);
        assert_eq!(path.legs[0].door.unwrap().door, 0xA001);
        assert_eq!(path.legs[1].space, no_pgrd_room);
        assert_eq!(path.legs[1].door.unwrap().door, 0xA003);
        assert_eq!(path.legs[2].space, back_room);
    }

    #[test]
    fn door_connect_prefers_connected_nodes_over_isolated_scraps_and_supports_2048u() {
        // Space Interior(5) has an isolated scrap at (0,0,0) RIGHT next to the door,
        // and a connected PGRD graph starting at (1400, 0, 0) -> (1600, 0, 0) (past 1024u!).
        let pg = PathGrid {
            cell: 5,
            form_id: 105,
            points: vec![
                PathGridPoint { pos: [0., 0., 0.], connection_count: 0, auto_generated: false, enabled: true },
                PathGridPoint { pos: [1400., 0., 0.], connection_count: 1, auto_generated: false, enabled: true },
                PathGridPoint { pos: [1600., 0., 0.], connection_count: 1, auto_generated: false, enabled: true },
            ],
            adjacency: vec![vec![], vec![2], vec![1]],
            inter_cell: vec![],
            ref_links: vec![],
        };
        let room = Space::Interior(5);
        let ext = Space::World(1);
        let mut g = PathGrids::assemble(
            BTreeMap::from([(5, pg), (1, grid(1, 0.))]),
            |c| Some(if c == 5 { room } else { ext }),
        );
        let door_in = Place { space: room, pos: [20., 0., 0.] };
        let door_out = Place { space: ext, pos: [10., 0., 0.] };
        g.connect(
            door_in,
            door_out,
            DoorEdge { door: 0xB001, to_door: 0xB002, arrival: door_out.pos, arrival_heading: 0., to: 0, door_at: Some(door_in.pos) },
        );

        let nav = NavGraph::default();
        let params = PathParams::default();
        // Actor standing on the connected network at x=1600 must reach the door and exit to World(1),
        // because connect() attached the door to connected node (1400,0,0) instead of isolated scrap (0,0,0)!
        let path = g
            .route(at(room, 1600.), at(ext, 200.), &params, &nav)
            .expect("connect() must prefer connected nodes up to 2048u over isolated scraps");
        assert_eq!(path.legs[0].door.unwrap().door, 0xB001);
        assert_eq!(path.legs.last().unwrap().space, ext);
    }

    #[test]
    fn route_with_policy_avoids_temporarily_blocked_edges_without_mutating_graph() {
        let pg = PathGrid {
            cell: 40,
            form_id: 140,
            points: vec![
                PathGridPoint { pos: [0., 0., 0.], connection_count: 2, auto_generated: false, enabled: true },
                PathGridPoint { pos: [100., 0., 0.], connection_count: 2, auto_generated: false, enabled: true },
                PathGridPoint { pos: [100., 180., 0.], connection_count: 2, auto_generated: false, enabled: true },
                PathGridPoint { pos: [200., 0., 0.], connection_count: 2, auto_generated: false, enabled: true },
            ],
            adjacency: vec![vec![1, 2], vec![0, 3], vec![0, 3], vec![1, 2]],
            inter_cell: vec![],
            ref_links: vec![],
        };
        let space = Space::Interior(40);
        let g = PathGrids::assemble(BTreeMap::from([(40, pg)]), |_| Some(space));
        let nav = NavGraph::default();
        let params = PathParams::default();

        // Block edge (0 -> 1) ONLY for this query via EdgePolicy::Block -> detours via node 2.
        let detoured = g
            .find_path_with_policy(at(space, 0.), at(space, 200.), &params, &nav, |a, b| {
                if (a.pos[0] - 0.).abs() < 1. && (b.pos[0] - 100.).abs() < 1. && b.pos[1].abs() < 1. {
                    EdgePolicy::Block
                } else {
                    EdgePolicy::Allow
                }
            })
            .expect("policy detour");
        assert!(detoured.legs[0].points.contains(&[100., 180., 0.]));
        assert!(!detoured.legs[0].points.contains(&[100., 0., 0.]));

        // Global graph is untouched: an ordinary query still takes the shorter path through node 1!
        let normal = g.route(at(space, 0.), at(space, 200.), &params, &nav).unwrap();
        assert!(normal.legs[0].points.contains(&[100., 0., 0.]));
    }

    #[test]
    fn follower_requires_activation_before_next_space() {
        let mut g =
            PathGrids::assemble(BTreeMap::from([(1, grid(1, 0.)), (2, grid(2, 0.))]), |id| {
                Some(Space::Interior(id))
            });
        let a = at(Space::Interior(1), 220.);
        let b = at(Space::Interior(2), -20.);
        g.connect(
            a,
            b,
            DoorEdge {
                door: 10,
                to_door: 11,
                arrival: b.pos,
                arrival_heading: 0.,
                door_at: Some(a.pos),
                to: 0,
            },
        );
        let plan =
            |p: &PathParams| g.route(at(a.space, 0.), at(b.space, 200.), p, &NavGraph::default());
        let mut p = PathParams {
            opens_doors: true,
            ..Default::default()
        };
        let mut f = Follower::new(plan(&p).unwrap());
        for x in [0., 100., 200.] {
            let _ = f.steer(at(a.space, x).pos);
        }
        assert_eq!(f.space(), Some(a.space));
        assert!(matches!(f.steer(a.pos), Steer::Door(_)));
        f.door_used();
        assert_eq!(f.space(), Some(b.space));
        assert_eq!(f.path.legs[1].points[0], b.pos);
        p.refused_doors.push(10);
        assert!(plan(&p).is_err());
    }

    #[test]
    fn snap_prefers_connected_nodes_and_handles_underwater_and_far_spaces() {
        // Node 0 at (0,0,0) is isolated; nodes 1..=2 at (150,0,0) <-> (400,0,0) are connected.
        let pg = PathGrid {
            cell: 7,
            form_id: 107,
            points: vec![
                PathGridPoint { pos: [0., 0., 0.], connection_count: 0, auto_generated: false, enabled: true },
                PathGridPoint { pos: [150., 0., 0.], connection_count: 1, auto_generated: false, enabled: true },
                PathGridPoint { pos: [400., 0., 0.], connection_count: 1, auto_generated: false, enabled: true },
            ],
            adjacency: vec![vec![], vec![2], vec![1]],
            inter_cell: vec![],
            ref_links: vec![],
        };
        let space = Space::World(60);
        let g = PathGrids::assemble(BTreeMap::from([(7, pg)]), |_| Some(space));
        let nav = NavGraph::default();
        let params = PathParams::default();

        // Start right next to isolated node 0: must snap to connected node 1 instead of
        // returning Unreachable { expanded: 0 } from the isolated scrap!
        let from = Place { space, pos: [10., 0., 0.] };
        // Underwater goal 1045u below connected node 2: vertical-weighted snap reaches it!
        let underwater = Place { space, pos: [400., 0., -1045.] };
        let path = g.local_approach(from, underwater, &params, &nav).expect("connected & underwater snap must route");
        assert!(path.legs[0].points.contains(&[150., 0., 0.]));
        assert!(path.legs[0].points.contains(&[400., 0., 0.]));
        assert_eq!(path.legs[0].points.last(), Some(&underwater.pos));

        // Far off-grid coordinate (e.g. post-fast-travel landing) resolves via nearest_point_any
        // to the nearest connected node rather than the isolated node.
        let far = Place { space, pos: [5000., 0., 0.] };
        assert_eq!(g.nearest_point_any(far).map(|p| p.pos), Some([400., 0., 0.]));
    }

    #[test]
    fn pgrd_absent_virtual_anchors_strictly_enforce_sbsp_membership_and_isolation() {
        // Space::Interior(0x9050) carries NO PGRD records at all (`space_has_pgrd` does not contain it),
        // ONLY placed SBSP SubSpace isolation + XTEL load doors synthesized into virtual anchors.
        let int_space = Space::Interior(0x9050);
        let ext_a = Space::Interior(0x9051);
        let ext_b = Space::Interior(0x9052);
        let mut g = PathGrids::assemble(
            BTreeMap::from([
                (0x9051, grid(0x9051, 0.0)),
                (0x9052, grid(0x9052, 0.0)),
            ]),
            |cell| Some(Space::Interior(cell)),
        );
        // Rotated & scaled SBSP box centered at (200, 0, 0), full dims 100x100x200, scale 1.5, yaw 45 deg.
        let vol = SubSpaceVolume::from_placement(
            0x7701,
            int_space,
            [200.0, 0.0, 0.0],
            [100.0, 100.0, 200.0],
            [0.0, 0.0, std::f32::consts::FRAC_PI_4],
            1.5,
        );
        assert!(vol.contains([220.0, 0.0, 0.0]));
        assert!(!vol.contains([20.0, 0.0, 0.0]));
        assert!(!PathGrids::segment_respects_subspaces(
            &[vol],
            [20.0, 0.0, 0.0],
            [380.0, 0.0, 0.0],
        ));
        assert!(PathGrids::segment_respects_subspaces(
            &[vol],
            [20.0, 200.0, 0.0],
            [380.0, 200.0, 0.0],
        ));
        g.add_subspace(vol);

        // Connect ONLY an outside door in the PGRD-less interior (`ext_a <-> int_space @ (20, 0, 0)`).
        let outside_door = Place { space: int_space, pos: [20.0, 0.0, 0.0] };
        let ext_a_pt = Place { space: ext_a, pos: [0.0, 0.0, 0.0] };
        g.connect(
            outside_door,
            ext_a_pt,
            DoorEdge {
                door: 0x8001,
                to_door: 0x8002,
                arrival: ext_a_pt.pos,
                arrival_heading: 0.0,
                door_at: Some(outside_door.pos),
                to: 0,
            },
        );
        let nav = NavGraph::default();
        let params = PathParams { opens_doors: true, ..Default::default() };

        // Query starting INSIDE the rotated SBSP box must NOT snap to the outside virtual anchor!
        let inside_pos = Place { space: int_space, pos: [220.0, 0.0, 0.0] };
        assert!(
            g.route(inside_pos, ext_a_pt, &params, &nav).is_err(),
            "PGRD-less virtual anchor outside SBSP must never satisfy an inside-SBSP query"
        );
        // Outside query snaps cleanly to the outside virtual anchor and crosses into ext_a.
        assert!(
            g.route(Place { space: int_space, pos: [40.0, 0.0, 0.0] }, ext_a_pt, &params, &nav).is_ok(),
            "outside query must reach ext_a via the outside virtual anchor"
        );

        // Now add a second door INSIDE the rotated SBSP box (`int_space @ (215, 0, 0) <-> ext_b`).
        // Auto-interconnection MUST respect SBSP membership so the outside & inside virtual
        // anchors stay isolated without an authored crossing link!
        let inside_door = Place { space: int_space, pos: [215.0, 0.0, 0.0] };
        let ext_b_pt = Place { space: ext_b, pos: [0.0, 0.0, 0.0] };
        g.connect(
            inside_door,
            ext_b_pt,
            DoorEdge {
                door: 0x8003,
                to_door: 0x8004,
                arrival: ext_b_pt.pos,
                arrival_heading: 0.0,
                door_at: Some(inside_door.pos),
                to: 0,
            },
        );
        assert!(
            g.route(inside_pos, ext_b_pt, &params, &nav).is_ok(),
            "inside query must reach ext_b via its own in-SBSP virtual anchor"
        );
        assert!(
            g.route(inside_pos, ext_a_pt, &params, &nav).is_err(),
            "inside virtual anchor must NOT auto-link across SBSP boundary to outside virtual anchor"
        );
        assert!(
            g.route(Place { space: int_space, pos: [40.0, 0.0, 0.0] }, ext_b_pt, &params, &nav).is_err(),
            "outside query must NOT auto-link across SBSP boundary to inside virtual anchor"
        );

        // Far outside query at x=380 (same outside owner as door at x=20, but straight chord
        // 380->20 penetrates the rotated SBSP box centered at (200,0,0)): MUST be rejected!
        let far_outside = Place { space: int_space, pos: [380.0, 0.0, 0.0] };
        assert!(!vol.contains(far_outside.pos));
        assert!(
            g.route(far_outside, ext_a_pt, &params, &nav).is_err(),
            "outside x=380 must NOT snap straight across the rotated SBSP box to x=20"
        );

        // Pair of outside virtual peers separated by the rotated SBSP box:
        // Connect a third door at far outside (380, 0, 0) <-> ext_c: MUST NOT auto-link
        // to the opposite-side outside door at (20, 0, 0) across the rotated volume!
        let ext_c = Space::Interior(0x9053);
        let far_outside_door = Place { space: int_space, pos: [380.0, 0.0, 0.0] };
        let ext_c_pt = Place { space: ext_c, pos: [0.0, 0.0, 0.0] };
        g.connect(
            far_outside_door,
            ext_c_pt,
            DoorEdge {
                door: 0x8005,
                to_door: 0x8006,
                arrival: ext_c_pt.pos,
                arrival_heading: 0.0,
                door_at: Some(far_outside_door.pos),
                to: 0,
            },
        );
        assert!(
            g.route(far_outside, ext_a_pt, &params, &nav).is_err(),
            "outside virtual peer at x=380 must NOT auto-interconnect across the rotated SBSP box to x=20"
        );
        assert!(
            g.route(Place { space: int_space, pos: [40.0, 0.0, 0.0] }, far_outside, &params, &nav).is_err(),
            "same-owner virtual peers separated by rotated SBSP must remain disconnected without an authored link"
        );
        // Meanwhile, an outside virtual peer at (20, 200, 0) whose chord to (20, 0, 0) stays
        // clear of the rotated SBSP box DOES interconnect cleanly!
        let clear_peer = Place { space: int_space, pos: [20.0, 200.0, 0.0] };
        g.connect(
            clear_peer,
            ext_c_pt,
            DoorEdge {
                door: 0x8007,
                to_door: 0x8008,
                arrival: ext_c_pt.pos,
                arrival_heading: 0.0,
                door_at: Some(clear_peer.pos),
                to: 0,
            },
        );
        assert!(
            g.route(Place { space: int_space, pos: [40.0, 0.0, 0.0] }, clear_peer, &params, &nav).is_ok(),
            "unobstructed outside virtual peers whose chord clears SBSP must interconnect"
        );
    }

    #[test]
    fn t131_single_space_astar_matches_unguided_dijkstra_on_micro_and_macro_edges() {
        let world = Space::World(0x3C);
        let mut pts = Vec::new();
        let mut adj = Vec::new();
        // Path A: 20 adversarial 0.146u collinear micro-steps (where floor(13.6 * 0.146) == 1)
        // followed by a 300_000f32 macro hop to the goal.
        for i in 0..=20 {
            pts.push(PathGridPoint {
                pos: [i as f32 * 0.146, 0.0, 0.0],
                connection_count: 0,
                auto_generated: false,
                enabled: true,
            });
            adj.push(Vec::new());
        }
        // Goal at (300_002.92, 0, 0)
        let goal_idx = pts.len();
        pts.push(PathGridPoint {
            pos: [300_002.92, 0.0, 0.0],
            connection_count: 0,
            auto_generated: false,
            enabled: true,
        });
        adj.push(Vec::new());
        // Path B: slightly longer hand-placed detour via y=500.
        let detour_idx = pts.len();
        pts.push(PathGridPoint {
            pos: [150_000.0, 500.0, 0.0],
            connection_count: 0,
            auto_generated: false,
            enabled: true,
        });
        adj.push(Vec::new());
        // Path C: auto-generated direct shortcut (1.18x penalty) -> should lose to Path A!
        let auto_idx = pts.len();
        pts.push(PathGridPoint {
            pos: [150_000.0, 0.0, 0.0],
            connection_count: 0,
            auto_generated: true,
            enabled: true,
        });
        adj.push(Vec::new());

        for i in 0..20 {
            adj[i].push((i + 1) as u16);
            adj[i + 1].push(i as u16);
        }
        adj[20].push(goal_idx as u16);
        adj[goal_idx].push(20);
        adj[0].push(detour_idx as u16);
        adj[detour_idx].push(goal_idx as u16);
        adj[0].push(auto_idx as u16);
        adj[auto_idx].push(goal_idx as u16);

        let mut grids = BTreeMap::new();
        grids.insert(
            0x100,
            PathGrid {
                cell: 0x100,
                form_id: 0x101,
                points: pts,
                adjacency: adj,
                inter_cell: Vec::new(),
                ref_links: Vec::new(),
            },
        );
        let g = PathGrids::assemble(grids, |_| Some(world));
        assert!(
            g.heuristic_scale(world) < 8.0,
            "0.146u micro-edge must clamp admissible scale down, got {}",
            g.heuristic_scale(world)
        );
        let nav = NavGraph::default();
        let params = PathParams {
            doors: false,
            ..Default::default()
        };
        let from = Place { space: world, pos: [0.0, 0.0, 0.0] };
        let to = Place { space: world, pos: [300_002.92, 0.0, 0.0] };
        let astar = g.route(from, to, &params, &nav).unwrap();
        let dijk = g.route_guided(from, to, &params, &nav, |_| (0, 0)).unwrap();
        assert_eq!(astar.legs[0].points, dijk.legs[0].points);
        assert!((astar.length - dijk.length).abs() < 1e-3);

        // Also test a 25x25 macro grid (128u spacing) verifying A* keeps high scale ~13.5 and
        // expands strictly fewer nodes than unguided Dijkstra while matching optimal length.
        let mut gpts = Vec::new();
        let mut gadj = Vec::new();
        let side = 25usize;
        for y in 0..side {
            for x in 0..side {
                gpts.push(PathGridPoint {
                    pos: [x as f32 * 128.0, y as f32 * 128.0, 0.0],
                    connection_count: 0,
                    auto_generated: false,
                    enabled: true,
                });
                let mut nbrs = Vec::new();
                if x + 1 < side { nbrs.push((y * side + x + 1) as u16); }
                if x > 0 { nbrs.push((y * side + x - 1) as u16); }
                if y + 1 < side { nbrs.push(((y + 1) * side + x) as u16); }
                if y > 0 { nbrs.push(((y - 1) * side + x) as u16); }
                gadj.push(nbrs);
            }
        }
        let mut grid2 = BTreeMap::new();
        grid2.insert(
            0x200,
            PathGrid {
                cell: 0x200,
                form_id: 0x201,
                points: gpts,
                adjacency: gadj,
                inter_cell: Vec::new(),
                ref_links: Vec::new(),
            },
        );
        let g2 = PathGrids::assemble(grid2, |_| Some(world));
        assert!(g2.heuristic_scale(world) > 13.0, "macro grid scale {}", g2.heuristic_scale(world));
        let p_from = Place { space: world, pos: [12.0 * 128.0, 12.0 * 128.0, 0.0] };
        let p_to = Place { space: world, pos: [24.0 * 128.0, 12.0 * 128.0, 0.0] };
        let r_astar = g2.route(p_from, p_to, &params, &nav).unwrap();
        let r_dijk = g2.route_guided(p_from, p_to, &params, &nav, |_| (0, 0)).unwrap();
        assert!((r_astar.length - r_dijk.length).abs() < 1e-3);
        assert!(
            r_astar.expanded < r_dijk.expanded / 3,
            "A* ({}) must expand far fewer nodes than Dijkstra ({})",
            r_astar.expanded,
            r_dijk.expanded
        );

        // Control: when both endpoints fail to snap, `route` preserves exact `"start"`-first error order.
        let nowhere = Place { space: Space::World(0x9999), pos: [0.0, 0.0, 0.0] };
        assert_eq!(
            g2.route(nowhere, nowhere, &params, &nav),
            g2.route_guided(nowhere, nowhere, &params, &nav, |_| (0, 0)),
        );
    }

    #[test]
    fn t131_wcc_and_scc_early_out_respects_one_way_edges_doors_and_local_approach() {
        let world = Space::World(0x3C);
        let pt = |x: f32| PathGridPoint {
            pos: [x, 0.0, 0.0],
            connection_count: 0,
            auto_generated: false,
            enabled: true,
        };
        // Nodes 0 -> 1 (one-way directed edge!) and disconnected island node 2 (at x=5000).
        let mut grids = BTreeMap::new();
        grids.insert(
            0x300,
            PathGrid {
                cell: 0x300,
                form_id: 0x301,
                points: vec![pt(0.0), pt(200.0), pt(5000.0)],
                adjacency: vec![vec![1], vec![], vec![]],
                inter_cell: Vec::new(),
                ref_links: Vec::new(),
            },
        );
        let mut g = PathGrids::assemble(grids, |_| Some(world));
        let nav = NavGraph::default();
        let no_doors = PathParams { doors: false, ..Default::default() };
        let p0 = Place { space: world, pos: [0.0, 0.0, 0.0] };
        let p1 = Place { space: world, pos: [200.0, 0.0, 0.0] };
        let p2 = Place { space: world, pos: [5000.0, 0.0, 0.0] };

        // Forward 0 -> 1 succeeds; reverse 1 -> 0 rejected in O(1) by SCC (`expanded == 0`);
        // disconnected 0 -> 2 rejected in O(1) by WCC (`expanded == 0`).
        assert!(g.route(p0, p1, &no_doors, &nav).is_ok());
        assert_eq!(g.route(p1, p0, &no_doors, &nav), Err(PathError::Unreachable { expanded: 0 }));
        assert_eq!(g.route(p0, p2, &no_doors, &nav), Err(PathError::Unreachable { expanded: 0 }));

        // `local_approach` must STILL return best-effort on start's component (never WCC-pruned!).
        assert!(g.local_approach(p0, p2, &no_doors, &nav).is_ok());

        // Connecting a load door between 1 and 2 must work when `doors: true`.
        let with_doors = PathParams { doors: true, opens_doors: true, ..Default::default() };
        g.connect(
            p1,
            p2,
            DoorEdge {
                door: 0x9001,
                to_door: 0x9002,
                arrival: p2.pos,
                arrival_heading: 0.0,
                door_at: Some(p1.pos),
                to: 0,
            },
        );
        assert!(g.route(p0, p2, &with_doors, &nav).is_ok());

        // Explicit `link_points` merges WCC, invalidates SCC, and bumps `toggle_generation`.
        let gen0 = g.toggle_generation();
        assert!(g.link_points(p1, p0));
        assert!(g.toggle_generation() > gen0);
        assert!(g.route(p1, p0, &no_doors, &nav).is_ok());
    }
}
