//! TES4 (Oblivion) `PGRD` pathgrid decoder, graph, and A* navigation.
//!
//! Layouts were empirically verified against all 8,228 `PGRD` records in
//! `Oblivion.esm`:
//! - `DATA`: `u16` point count (2 bytes).
//! - `PGRP`: `point_count` entries of 16 bytes (`f32 x, f32 y, f32 z, u8 connections, u8[3] unused`).
//! - `PGAG`: `ceil(point_count / 8)` bytes, 1 bit per point (`1` = auto-generated).
//! - `PGRR`: `sum(point.connections)` little-endian `u16` neighbor indices (`0xFFFF` = invalid/deleted slot).
//! - `PGRI`: 16 bytes per inter-cell link (`u16 point_index, u16 unused, f32 x, f32 y, f32 z`).
//! - `PGRL`: `u32 ref_form_id` followed by zero or more `u32` point indices (`0xFFFFFFFF` = unlinked sentinel).
//!
//! Every `PGRD` sits inside a `GRUP` of type 6 (`CELL_CHILDREN`) whose label is
//! the owning `CELL`'s local FormID.

use fnv_esm::raw::{group_type, visit_records, Record};
use fnv_esm::{GroupHeader, LoadOrder};
use std::cmp::Ordering;
use std::collections::{BTreeMap, BinaryHeap};

/// Sentinel neighbor index in `PGRR` marking a deleted or invalid edge slot.
pub const INVALID_EDGE_INDEX: u16 = u16::MAX;

/// Sentinel point index in `PGRL` marking an unlinked/deleted entry.
pub const INVALID_LINK_INDEX: u32 = u32::MAX;

/// Errors returned while decoding a `PGRD` record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PathGridError {
    WrongSignature { got: String },
    Subrecords(String),
    MissingData,
    TruncatedSubrecord { sig: &'static str, needed: usize, got: usize },
}

impl std::fmt::Display for PathGridError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::WrongSignature { got } => write!(f, "expected PGRD record, got {got}"),
            Self::Subrecords(msg) => write!(f, "failed to read PGRD subrecords: {msg}"),
            Self::MissingData => write!(f, "PGRD record missing 2-byte DATA subrecord"),
            Self::TruncatedSubrecord { sig, needed, got } => {
                write!(f, "PGRD {sig} subrecord truncated: need {needed} bytes, got {got}")
            }
        }
    }
}

impl std::error::Error for PathGridError {}

/// A single navigation node decoded from `PGRP` (+ optional `PGAG` bit).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PathGridPoint {
    pub pos: [f32; 3],
    pub connection_count: u8,
    pub auto_generated: bool,
    /// Runtime enable flag toggled by `EnableLinkedPathPoints` / `DisableLinkedPathPoints`.
    pub enabled: bool,
}

/// An external/inter-cell link decoded from `PGRI` (16 bytes each).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct InterCellConnection {
    pub point_index: u16,
    pub target_pos: [f32; 3],
}

/// A reference-to-pathpoints link decoded from `PGRL`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathGridRefLink {
    /// Globalized FormID of the linked reference (local when decoded without a `LoadOrder`).
    pub reference: u32,
    /// Valid point indices belonging to this reference link.
    pub points: Vec<u32>,
}

/// Decoded pathgrid graph for one TES4 `CELL`.
#[derive(Debug, Clone, PartialEq)]
pub struct PathGrid {
    pub form_id: u32,
    pub cell: u32,
    pub points: Vec<PathGridPoint>,
    /// Outgoing adjacency list per point index (filtered of `0xFFFF` and out-of-bounds indices).
    pub adjacency: Vec<Vec<u16>>,
    pub inter_cell: Vec<InterCellConnection>,
    pub ref_links: Vec<PathGridRefLink>,
}

fn read_u16_le(buf: &[u8], off: usize) -> Option<u16> {
    let bytes: [u8; 2] = buf.get(off..off.checked_add(2)?)?.try_into().ok()?;
    Some(u16::from_le_bytes(bytes))
}

fn read_u32_le(buf: &[u8], off: usize) -> Option<u32> {
    let bytes: [u8; 4] = buf.get(off..off.checked_add(4)?)?.try_into().ok()?;
    Some(u32::from_le_bytes(bytes))
}

fn read_f32_le(buf: &[u8], off: usize) -> Option<f32> {
    read_u32_le(buf, off).map(f32::from_bits)
}

fn dist_sq(a: [f32; 3], b: [f32; 3]) -> f32 {
    let dx = a[0] - b[0];
    let dy = a[1] - b[1];
    let dz = a[2] - b[2];
    dx * dx + dy * dy + dz * dz
}

fn dist(a: [f32; 3], b: [f32; 3]) -> f32 {
    dist_sq(a, b).sqrt()
}

#[derive(Debug, Clone, Copy)]
struct HeapEntry {
    f_bits: u32,
    f_score: f32,
    node: usize,
}

impl HeapEntry {
    fn new(f_score: f32, node: usize) -> Self {
        let clamped = if f_score.is_finite() { f_score.max(0.0) } else { f32::MAX };
        Self { f_bits: clamped.to_bits(), f_score: clamped, node }
    }
}

impl PartialEq for HeapEntry {
    fn eq(&self, other: &Self) -> bool {
        self.f_bits == other.f_bits && self.node == other.node
    }
}

impl Eq for HeapEntry {}

impl PartialOrd for HeapEntry {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for HeapEntry {
    fn cmp(&self, other: &Self) -> Ordering {
        // Reverse order for min-heap via BinaryHeap.
        other
            .f_score
            .total_cmp(&self.f_score)
            .then_with(|| other.node.cmp(&self.node))
    }
}

impl PathGrid {
    /// Decodes a single TES4 `PGRD` record.
    ///
    /// `map_ref` translates local `PGRL` reference FormIDs to global FormIDs.
    pub fn from_record(
        form_id: u32,
        cell: u32,
        r: &Record,
        map_ref: impl Fn(u32) -> Option<u32>,
    ) -> Result<Self, PathGridError> {
        if &r.header.sig != b"PGRD" {
            return Err(PathGridError::WrongSignature { got: r.sig_str() });
        }
        let subs = r.subrecords().map_err(|e| PathGridError::Subrecords(e.to_string()))?;

        let mut data_bytes: Option<&[u8]> = None;
        let mut pgrp_bytes: &[u8] = &[];
        let mut pgag_bytes: &[u8] = &[];
        let mut pgrr_bytes: &[u8] = &[];
        let mut pgri_bytes: &[u8] = &[];
        let mut pgrl_subs: Vec<&[u8]> = Vec::new();

        for s in &subs {
            match &s.sig {
                b"DATA" => data_bytes = Some(&s.data),
                b"PGRP" => pgrp_bytes = &s.data,
                b"PGAG" => pgag_bytes = &s.data,
                b"PGRR" => pgrr_bytes = &s.data,
                b"PGRI" => pgri_bytes = &s.data,
                b"PGRL" => pgrl_subs.push(&s.data),
                _ => {}
            }
        }

        let data = data_bytes.ok_or(PathGridError::MissingData)?;
        let point_count = read_u16_le(data, 0).ok_or(PathGridError::MissingData)? as usize;

        let needed_pgrp = point_count.saturating_mul(16);
        if pgrp_bytes.len() < needed_pgrp {
            return Err(PathGridError::TruncatedSubrecord {
                sig: "PGRP",
                needed: needed_pgrp,
                got: pgrp_bytes.len(),
            });
        }

        let mut points = Vec::with_capacity(point_count);
        let mut total_conns = 0usize;
        for i in 0..point_count {
            let base = i * 16;
            let x = read_f32_le(pgrp_bytes, base).unwrap_or(0.0);
            let y = read_f32_le(pgrp_bytes, base + 4).unwrap_or(0.0);
            let z = read_f32_le(pgrp_bytes, base + 8).unwrap_or(0.0);
            let connection_count = pgrp_bytes.get(base + 12).copied().unwrap_or(0);
            total_conns = total_conns.saturating_add(usize::from(connection_count));
            let auto_generated = pgag_bytes
                .get(i / 8)
                .is_some_and(|byte| (byte >> (i % 8)) & 1 != 0);
            points.push(PathGridPoint {
                pos: [x, y, z],
                connection_count,
                auto_generated,
                enabled: true,
            });
        }

        let needed_pgrr = total_conns.saturating_mul(2);
        let mut adjacency = Vec::with_capacity(point_count);
        let mut edge_off = 0usize;
        if pgrr_bytes.len() >= needed_pgrr {
            for pt in &points {
                let count = usize::from(pt.connection_count);
                let mut nbrs = Vec::with_capacity(count);
                for _ in 0..count {
                    if let Some(target) = read_u16_le(pgrr_bytes, edge_off) {
                        if target != INVALID_EDGE_INDEX && (target as usize) < point_count {
                            nbrs.push(target);
                        }
                    }
                    edge_off = edge_off.saturating_add(2);
                }
                adjacency.push(nbrs);
            }
        } else {
            // Gracefully preserve points with available prefix edges if a mod truncated PGRR.
            for pt in &points {
                let count = usize::from(pt.connection_count);
                let mut nbrs = Vec::new();
                for _ in 0..count {
                    if let Some(target) = read_u16_le(pgrr_bytes, edge_off) {
                        if target != INVALID_EDGE_INDEX && (target as usize) < point_count {
                            nbrs.push(target);
                        }
                        edge_off = edge_off.saturating_add(2);
                    } else {
                        break;
                    }
                }
                adjacency.push(nbrs);
            }
        }

        let mut inter_cell = Vec::new();
        let mut ic_off = 0usize;
        while let Some(chunk_end) = ic_off.checked_add(16) {
            if chunk_end > pgri_bytes.len() {
                break;
            }
            if let (Some(point_index), Some(x), Some(y), Some(z)) = (
                read_u16_le(pgri_bytes, ic_off),
                read_f32_le(pgri_bytes, ic_off + 4),
                read_f32_le(pgri_bytes, ic_off + 8),
                read_f32_le(pgri_bytes, ic_off + 12),
            ) {
                if (point_index as usize) < point_count {
                    inter_cell.push(InterCellConnection {
                        point_index,
                        target_pos: [x, y, z],
                    });
                }
            }
            ic_off = chunk_end;
        }

        let mut ref_links = Vec::with_capacity(pgrl_subs.len());
        for raw in pgrl_subs {
            let Some(local_ref) = read_u32_le(raw, 0) else { continue };
            let Some(reference) = map_ref(local_ref) else { continue };
            let mut linked_points = Vec::new();
            let mut off = 4usize;
            while let Some(end) = off.checked_add(4) {
                if end > raw.len() {
                    break;
                }
                if let Some(idx) = read_u32_le(raw, off) {
                    if idx != INVALID_LINK_INDEX && (idx as usize) < point_count {
                        linked_points.push(idx);
                    }
                }
                off = end;
            }
            ref_links.push(PathGridRefLink {
                reference,
                points: linked_points,
            });
        }

        Ok(Self {
            form_id,
            cell,
            points,
            adjacency,
            inter_cell,
            ref_links,
        })
    }

    /// Loads all winning `PGRD` pathgrids across `lo`, keyed by globalized `CELL` FormID.
    pub fn from_load_order(lo: &LoadOrder) -> BTreeMap<u32, Self> {
        let mut out = BTreeMap::new();
        for (pi, plugin) in lo.plugins.iter().enumerate() {
            if plugin.nodes.len() <= 1 {
                continue;
            }
            visit_records(&plugin.nodes[1..], &mut |r, stack: &[&GroupHeader]| {
                if &r.header.sig != b"PGRD" {
                    return;
                }
                let Some(cell_group) = stack
                    .iter()
                    .rev()
                    .find(|g| g.group_type == group_type::CELL_CHILDREN)
                else {
                    return;
                };
                let Some(cell_gid) = lo.to_global(pi, cell_group.label_u32()) else {
                    return;
                };
                let Some(pgrd_gid) = lo.to_global(pi, r.header.form_id) else {
                    return;
                };
                if let Ok(grid) = Self::from_record(pgrd_gid, cell_gid, r, |local| lo.to_global(pi, local)) {
                    out.insert(cell_gid, grid);
                }
            });
        }
        out
    }

    /// Returns the number of points in this pathgrid.
    pub fn len(&self) -> usize {
        self.points.len()
    }

    /// Returns `true` when this pathgrid has no points.
    pub fn is_empty(&self) -> bool {
        self.points.is_empty()
    }

    /// Returns the number of currently enabled points.
    pub fn enabled_count(&self) -> usize {
        self.points.iter().filter(|p| p.enabled).count()
    }

    /// Returns `true` when point `idx` carries the `PGAG` auto-generated bit.
    pub fn is_auto_generated(&self, idx: usize) -> bool {
        self.points.get(idx).is_some_and(|p| p.auto_generated)
    }

    /// Returns the number of points marked auto-generated by `PGAG`.
    pub fn auto_generated_count(&self) -> usize {
        self.points.iter().filter(|p| p.auto_generated).count()
    }

    /// Returns the number of hand-placed / road points (`!auto_generated`).
    pub fn hand_placed_count(&self) -> usize {
        self.points.iter().filter(|p| !p.auto_generated).count()
    }

    /// Returns `true` when node `idx` participates in at least one valid intra-cell
    /// edge (outgoing or incoming) or inter-cell `PGRI` link.
    pub fn is_node_connected(&self, idx: usize) -> bool {
        if idx >= self.points.len() {
            return false;
        }
        if self.adjacency.get(idx).is_some_and(|nbrs| !nbrs.is_empty()) {
            return true;
        }
        if let Ok(target) = u16::try_from(idx) {
            if self.inter_cell.iter().any(|ic| ic.point_index == target) {
                return true;
            }
            if self.adjacency.iter().any(|nbrs| nbrs.contains(&target)) {
                return true;
            }
        }
        false
    }

    /// Returns the total number of valid directed edges.
    pub fn edge_count(&self) -> usize {
        self.adjacency.iter().map(Vec::len).sum()
    }

    /// Returns `true` if `a` has a valid directed edge to `b`.
    pub fn is_connected(&self, a: usize, b: usize) -> bool {
        let Ok(target) = u16::try_from(b) else { return false };
        self.adjacency.get(a).is_some_and(|nbrs| nbrs.contains(&target))
    }

    /// Enables or disables all pathgrid points linked to `reference` via `PGRL`.
    /// Returns the number of point assignments updated.
    pub fn set_linked_points_enabled(&mut self, reference: u32, enabled: bool) -> usize {
        let mut updated = 0usize;
        for link in &self.ref_links {
            if link.reference != reference {
                continue;
            }
            for &idx in &link.points {
                if let Some(pt) = self.points.get_mut(idx as usize) {
                    if pt.enabled != enabled {
                        pt.enabled = enabled;
                        updated = updated.saturating_add(1);
                    }
                }
            }
        }
        updated
    }

    /// Finds the nearest enabled point index to `pos`.
    pub fn nearest_point(&self, pos: [f32; 3]) -> Option<usize> {
        self.nearest_point_filtered(pos, true)
    }

    /// Finds the nearest enabled point index to `pos`, preferring connected nodes and
    /// (when `max_dz` is set) nodes on the same vertical level `|z - pos[2]| <= max_dz`.
    /// Falls back cleanly to any connected enabled node, then to [`Self::nearest_point`].
    pub fn nearest_connected_point(&self, pos: [f32; 3], max_dz: Option<f32>) -> Option<usize> {
        let best_matching = |require_connected: bool, dz_cap: Option<f32>| -> Option<usize> {
            let mut best: Option<(usize, f32)> = None;
            for (idx, pt) in self.points.iter().enumerate() {
                if !pt.enabled {
                    continue;
                }
                if require_connected && !self.is_node_connected(idx) {
                    continue;
                }
                if let Some(cap) = dz_cap {
                    if (pt.pos[2] - pos[2]).abs() > cap {
                        continue;
                    }
                }
                let d = dist_sq(pt.pos, pos);
                if !d.is_finite() {
                    continue;
                }
                if best.is_none_or(|(_, best_d)| d < best_d) {
                    best = Some((idx, d));
                }
            }
            best.map(|(idx, _)| idx)
        };
        if let Some(cap) = max_dz {
            if let Some(idx) = best_matching(true, Some(cap)) {
                return Some(idx);
            }
        }
        best_matching(true, None).or_else(|| self.nearest_point(pos))
    }

    /// Finds the nearest point index to `pos` regardless of enabled state.
    pub fn nearest_point_any(&self, pos: [f32; 3]) -> Option<usize> {
        self.nearest_point_filtered(pos, false)
    }

    fn nearest_point_filtered(&self, pos: [f32; 3], only_enabled: bool) -> Option<usize> {
        let mut best: Option<(usize, f32)> = None;
        for (idx, pt) in self.points.iter().enumerate() {
            if only_enabled && !pt.enabled {
                continue;
            }
            let d = dist_sq(pt.pos, pos);
            if !d.is_finite() {
                continue;
            }
            match best {
                None => best = Some((idx, d)),
                Some((_, best_d)) if d < best_d => best = Some((idx, d)),
                _ => {}
            }
        }
        best.map(|(idx, _)| idx)
    }

    /// Computes an A* shortest path of point indices between `start` and `goal`,
    /// traversing only enabled points. Returns `None` if either endpoint is
    /// out of bounds, disabled, or unreachable.
    pub fn shortest_path_indices(&self, start: usize, goal: usize) -> Option<Vec<usize>> {
        self.shortest_path_indices_excluding(start, goal, &[])
    }

    /// Computes an A* shortest path of point indices between `start` and `goal`,
    /// traversing only enabled points and skipping any directed edge `(u, v)`
    /// present in `blocked_edges`. Returns `None` if either endpoint is out of
    /// bounds, disabled, or unreachable.
    pub fn shortest_path_indices_excluding(
        &self,
        start: usize,
        goal: usize,
        blocked_edges: &[(usize, usize)],
    ) -> Option<Vec<usize>> {
        let n = self.points.len();
        if start >= n || goal >= n {
            return None;
        }
        if !self.points[start].enabled || !self.points[goal].enabled {
            return None;
        }
        if start == goal {
            return Some(vec![start]);
        }

        let goal_pos = self.points[goal].pos;
        let mut g_score = vec![f32::INFINITY; n];
        let mut came_from = vec![usize::MAX; n];
        let mut closed = vec![false; n];
        let mut open = BinaryHeap::new();

        g_score[start] = 0.0;
        open.push(HeapEntry::new(dist(self.points[start].pos, goal_pos), start));

        while let Some(current) = open.pop() {
            let u = current.node;
            if closed[u] {
                continue;
            }
            if u == goal {
                let mut path = Vec::new();
                let mut cur = goal;
                while cur != usize::MAX {
                    path.push(cur);
                    if cur == start {
                        break;
                    }
                    cur = came_from[cur];
                }
                path.reverse();
                return (path.first() == Some(&start)).then_some(path);
            }
            closed[u] = true;

            let Some(nbrs) = self.adjacency.get(u) else { continue };
            let u_pos = self.points[u].pos;
            let u_g = g_score[u];
            for &raw_v in nbrs {
                let v = usize::from(raw_v);
                if v >= n
                    || closed[v]
                    || !self.points[v].enabled
                    || blocked_edges.contains(&(u, v))
                {
                    continue;
                }
                let tentative_g = u_g + dist(u_pos, self.points[v].pos);
                if tentative_g < g_score[v] {
                    came_from[v] = u;
                    g_score[v] = tentative_g;
                    let f = tentative_g + dist(self.points[v].pos, goal_pos);
                    open.push(HeapEntry::new(f, v));
                }
            }
        }
        None
    }

    /// Computes world-space A* waypoints between the nearest enabled nodes to
    /// `from` and `to`.
    pub fn find_path(&self, from: [f32; 3], to: [f32; 3]) -> Option<Vec<[f32; 3]>> {
        let start = self.nearest_point(from)?;
        let goal = self.nearest_point(to)?;
        let indices = self.shortest_path_indices(start, goal)?;
        Some(indices.into_iter().map(|i| self.points[i].pos).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fnv_esm::raw::RecordHeader;

    #[test]
    fn shortest_path_indices_excluding_directed_and_empty_parity() {
        let grid = PathGrid {
            form_id: 1,
            cell: 2,
            points: vec![[0., 0., 0.], [100., 40., 0.], [100., -80., 0.], [200., 0., 0.]]
                .into_iter()
                .map(|pos| PathGridPoint {
                    pos,
                    connection_count: 0,
                    auto_generated: false,
                    enabled: true,
                })
                .collect(),
            adjacency: vec![vec![1, 2], vec![0, 3], vec![0, 3], vec![1, 2]],
            inter_cell: vec![],
            ref_links: vec![],
        };
        assert_eq!(
            grid.shortest_path_indices_excluding(0, 3, &[]),
            grid.shortest_path_indices(0, 3)
        );
        assert_eq!(grid.shortest_path_indices(0, 3), Some(vec![0, 1, 3]));
        // Directed exclusion (0, 1) detours via 2 without blocking reverse (1, 0).
        assert_eq!(grid.shortest_path_indices_excluding(0, 3, &[(0, 1)]), Some(vec![0, 2, 3]));
        assert_eq!(grid.shortest_path_indices_excluding(1, 0, &[(0, 1)]), Some(vec![1, 0]));
        assert_eq!(grid.shortest_path_indices_excluding(0, 3, &[(0, 1), (0, 2)]), None);
    }

    fn make_pgrd_record(
        points: &[(f32, f32, f32, u8)],
        edges: &[u16],
        auto_gen_bits: &[u8],
        inter_cell: &[(u16, f32, f32, f32)],
        ref_links: &[(u32, &[u32])],
    ) -> Vec<u8> {
        let mut body = Vec::new();
        let push_sub = |buf: &mut Vec<u8>, sig: &[u8; 4], data: &[u8]| {
            buf.extend_from_slice(sig);
            buf.extend_from_slice(&(data.len() as u16).to_le_bytes());
            buf.extend_from_slice(data);
        };

        let count_bytes = (points.len() as u16).to_le_bytes();
        push_sub(&mut body, b"DATA", &count_bytes);

        let mut pgrp = Vec::with_capacity(points.len() * 16);
        for &(x, y, z, conns) in points {
            pgrp.extend_from_slice(&x.to_le_bytes());
            pgrp.extend_from_slice(&y.to_le_bytes());
            pgrp.extend_from_slice(&z.to_le_bytes());
            pgrp.push(conns);
            pgrp.extend_from_slice(&[0, 0, 0]);
        }
        push_sub(&mut body, b"PGRP", &pgrp);

        if !auto_gen_bits.is_empty() {
            push_sub(&mut body, b"PGAG", auto_gen_bits);
        }

        let mut pgrr = Vec::with_capacity(edges.len() * 2);
        for &e in edges {
            pgrr.extend_from_slice(&e.to_le_bytes());
        }
        push_sub(&mut body, b"PGRR", &pgrr);

        if !inter_cell.is_empty() {
            let mut pgri = Vec::with_capacity(inter_cell.len() * 16);
            for &(idx, x, y, z) in inter_cell {
                pgri.extend_from_slice(&idx.to_le_bytes());
                pgri.extend_from_slice(&[0, 0]);
                pgri.extend_from_slice(&x.to_le_bytes());
                pgri.extend_from_slice(&y.to_le_bytes());
                pgri.extend_from_slice(&z.to_le_bytes());
            }
            push_sub(&mut body, b"PGRI", &pgri);
        }

        for &(ref_id, pts) in ref_links {
            let mut pgrl = Vec::with_capacity(4 + pts.len() * 4);
            pgrl.extend_from_slice(&ref_id.to_le_bytes());
            for &pt in pts {
                pgrl.extend_from_slice(&pt.to_le_bytes());
            }
            push_sub(&mut body, b"PGRL", &pgrl);
        }

        body
    }

    fn record_from_body(fid: u32, body: Vec<u8>) -> Record {
        Record {
            header: RecordHeader {
                sig: *b"PGRD",
                data_size: body.len() as u32,
                flags: 0,
                form_id: fid,
                vc_info: 0,
                form_version: 0,
                vc_info2: 0,
            },
            raw: body.into(),
            offset: 0,
        }
    }

    #[test]
    fn decode_pgrd_and_astar_with_linked_toggle() {
        // Diamond graph:
        //   0 (0,0,0) -> 1 (50,50,0) -> 3 (100,0,0)   [shorter via 1: ~141.4]
        //   0 (0,0,0) -> 2 (50,150,0) -> 3 (100,0,0)  [longer via 2: ~316.2]
        // Plus sentinel 0xFFFF edge on node 0 and 0xFFFFFFFF in PGRL.
        let points = [
            (0.0, 0.0, 0.0, 3),
            (50.0, 50.0, 0.0, 2),
            (50.0, 150.0, 0.0, 2),
            (100.0, 0.0, 0.0, 2),
        ];
        let edges = [1, 2, INVALID_EDGE_INDEX, 0, 3, 0, 3, 1, 2];
        let body = make_pgrd_record(
            &points,
            &edges,
            &[0b0000_0101],
            &[(3, 200.0, 0.0, 0.0)],
            &[(0x0000_1234, &[1, INVALID_LINK_INDEX])],
        );
        let rec = record_from_body(0x0000_9999, body);
        let mut grid = PathGrid::from_record(0x9999, 0x1000, &rec, Some);
        assert!(grid.is_ok());
        let Ok(ref mut grid) = grid else { return };

        assert_eq!(grid.len(), 4);
        assert_eq!(grid.edge_count(), 8);
        assert!(grid.points[0].auto_generated);
        assert!(!grid.points[1].auto_generated);
        assert!(grid.points[2].auto_generated);
        assert_eq!(grid.inter_cell.len(), 1);
        assert_eq!(grid.ref_links.len(), 1);
        assert_eq!(grid.ref_links[0].points, vec![1]);

        // Shortest path goes through node 1.
        assert_eq!(grid.shortest_path_indices(0, 3), Some(vec![0, 1, 3]));
        let world_path = grid.find_path([1.0, 1.0, 0.0], [99.0, -2.0, 0.0]);
        assert_eq!(
            world_path,
            Some(vec![[0.0, 0.0, 0.0], [50.0, 50.0, 0.0], [100.0, 0.0, 0.0]])
        );

        // Disable node 1 via linked ref 0x1234 -> reroutes through node 2.
        assert_eq!(grid.set_linked_points_enabled(0x0000_1234, false), 1);
        assert_eq!(grid.enabled_count(), 3);
        assert_eq!(grid.shortest_path_indices(0, 3), Some(vec![0, 2, 3]));
        assert_eq!(grid.shortest_path_indices(0, 1), None);

        // Re-enable node 1 -> restores shorter route through node 1.
        assert_eq!(grid.set_linked_points_enabled(0x0000_1234, true), 1);
        assert_eq!(grid.shortest_path_indices(0, 3), Some(vec![0, 1, 3]));
    }

    #[test]
    fn decode_rejects_wrong_sig_and_missing_data() {
        let wrong = Record {
            header: RecordHeader {
                sig: *b"LAND",
                data_size: 0,
                flags: 0,
                form_id: 1,
                vc_info: 0,
                form_version: 0,
                vc_info2: 0,
            },
            raw: Vec::new().into(),
            offset: 0,
        };
        assert!(matches!(
            PathGrid::from_record(1, 2, &wrong, Some),
            Err(PathGridError::WrongSignature { .. })
        ));

        let empty = record_from_body(1, Vec::new());
        assert_eq!(
            PathGrid::from_record(1, 2, &empty, Some),
            Err(PathGridError::MissingData)
        );
    }

    #[test]
    fn pgag_decoding_all_zero_all_one_mixed_short_and_absent_ignores_pgrp_padding() {
        // Build a 12-point PGRD whose PGRP trailing bytes 13..15 contain non-zero
        // uninitialized MSVC-style fill (`0xCD`, `0xFF`, `0x80`) — verifying that ONLY
        // `PGAG` controls `auto_generated` and byte 12 controls `connection_count`.
        let make_with_dirty_padding = |pgag: Option<&[u8]>| -> PathGrid {
            let mut body = Vec::new();
            let push_sub = |buf: &mut Vec<u8>, sig: &[u8; 4], data: &[u8]| {
                buf.extend_from_slice(sig);
                buf.extend_from_slice(&(data.len() as u16).to_le_bytes());
                buf.extend_from_slice(data);
            };
            push_sub(&mut body, b"DATA", &12u16.to_le_bytes());
            let mut pgrp = Vec::with_capacity(12 * 16);
            for i in 0..12u16 {
                pgrp.extend_from_slice(&(f32::from(i) * 64.0).to_le_bytes());
                pgrp.extend_from_slice(&0.0f32.to_le_bytes());
                pgrp.extend_from_slice(&0.0f32.to_le_bytes());
                pgrp.push(0); // connection_count = 0
                // Dirty padding bytes 13..15 must never be interpreted as flags.
                pgrp.extend_from_slice(&[0xCD, 0xFF, 0x80]);
            }
            push_sub(&mut body, b"PGRP", &pgrp);
            if let Some(bits) = pgag {
                push_sub(&mut body, b"PGAG", bits);
            }
            push_sub(&mut body, b"PGRR", &[]);
            let rec = record_from_body(0x4001, body);
            PathGrid::from_record(0x4001, 0x2001, &rec, Some).expect("valid synthetic PGRD")
        };

        // 1. Absent PGAG: all points default to hand-placed (`auto_generated == false`).
        let absent = make_with_dirty_padding(None);
        assert_eq!(absent.auto_generated_count(), 0);
        assert_eq!(absent.hand_placed_count(), 12);

        // 2. All-zero PGAG: all points hand-placed.
        let all_zero = make_with_dirty_padding(Some(&[0x00, 0x00]));
        assert_eq!(all_zero.auto_generated_count(), 0);
        assert_eq!(all_zero.hand_placed_count(), 12);

        // 3. All-one PGAG: all 12 points auto-generated.
        let all_one = make_with_dirty_padding(Some(&[0xFF, 0x0F]));
        assert_eq!(all_one.auto_generated_count(), 12);
        assert_eq!(all_one.hand_placed_count(), 0);
        for i in 0..12 {
            assert!(all_one.is_auto_generated(i));
        }

        // 4. Mixed multi-byte LSB-first bitset (road points 0, 1, 8, 9 hand-placed; rest auto).
        // Byte 0 = 0b1111_1100 (pts 2..=7 auto), Byte 1 = 0b0000_1100 (pts 10, 11 auto).
        let mixed = make_with_dirty_padding(Some(&[0b1111_1100, 0b0000_1100]));
        assert_eq!(mixed.auto_generated_count(), 8);
        assert_eq!(mixed.hand_placed_count(), 4);
        for i in [0, 1, 8, 9] {
            assert!(!mixed.is_auto_generated(i), "point {i} must be hand-placed");
        }
        for i in [2, 3, 4, 5, 6, 7, 10, 11] {
            assert!(mixed.is_auto_generated(i), "point {i} must be auto-generated");
        }

        // 5. Short/truncated PGAG (only 1 byte for 12 points): points 0..8 decode, 8..12 default false.
        let short = make_with_dirty_padding(Some(&[0b0000_0101]));
        assert!(short.is_auto_generated(0));
        assert!(!short.is_auto_generated(1));
        assert!(short.is_auto_generated(2));
        for i in 8..12 {
            assert!(!short.is_auto_generated(i));
        }
        assert!(!short.is_auto_generated(99));
    }

    #[test]
    fn nearest_connected_point_skips_isolated_nodes_and_prefers_same_floor() {
        // Node 0: isolated at (0, 0, 0)
        // Node 1 & 2: connected lower floor at (100, 0, 0) <-> (200, 0, 0)
        // Node 3 & 4: connected upper floor at (120, 0, 180) <-> (220, 0, 180)
        let grid = PathGrid {
            form_id: 0x5001,
            cell: 0x3001,
            points: vec![
                PathGridPoint { pos: [0.0, 0.0, 0.0], connection_count: 0, auto_generated: false, enabled: true },
                PathGridPoint { pos: [100.0, 0.0, 0.0], connection_count: 1, auto_generated: false, enabled: true },
                PathGridPoint { pos: [200.0, 0.0, 0.0], connection_count: 1, auto_generated: false, enabled: true },
                PathGridPoint { pos: [120.0, 0.0, 180.0], connection_count: 1, auto_generated: false, enabled: true },
                PathGridPoint { pos: [220.0, 0.0, 180.0], connection_count: 1, auto_generated: false, enabled: true },
            ],
            adjacency: vec![vec![], vec![2], vec![1], vec![4], vec![3]],
            inter_cell: vec![],
            ref_links: vec![],
        };

        assert!(!grid.is_node_connected(0));
        assert!(grid.is_node_connected(1));
        // Near isolated node 0 on lower floor -> picks connected lower-floor node 1.
        assert_eq!(grid.nearest_connected_point([10.0, 0.0, 0.0], Some(96.0)), Some(1));
        // On upper floor directly above node 1 -> picks upper-floor node 3, not lower-floor node 1.
        assert_eq!(grid.nearest_connected_point([105.0, 0.0, 180.0], Some(96.0)), Some(3));
    }
}
