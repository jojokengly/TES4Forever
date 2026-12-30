//! Loaded TES4 package execution for a headless host with navigation queries.
//! PGRD is guidance, never proof of support, sight or collision clearance.

use super::low_travel::{Destination, Meeting, Pose};
use super::AiPhase;
use crate::game::Game;
use crate::package::{flags, LocationKind, PackageCheck, PackageType, TargetKind};
use fnv_sim::FormId;
use fnv_world::pathgrid::PathGrid;

type Pos = [f32; 3];

/// Typed target split for headless TES4 `UseItemAt` (#113 Stage 1 / #149):
/// carried `MISC`/`BOOK`/`APPA` bases must never enter `Game::activate`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum UseItemAtTarget {
    WorldRef(FormId),
    CarriedItem(FormId),
}

pub(crate) mod companion;
pub(crate) mod fall;
pub(crate) mod ground_pickup;
pub(crate) mod melee;
mod portal;
pub(crate) mod sleep;
pub use fall::Surface;
pub use sleep::BedPlan;

/// An aimed ray is a geometric proposal only. The runner owns payment,
/// flight, contact revalidation and the actual effect callbacks.
#[derive(Clone, Copy, Debug)]
pub struct SpellAim {
    pub cell: FormId,
    pub eye: Pos,
    pub direction: Pos,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpellOwner {
    Object(FormId),
    Actor(FormId),
    Other,
}

#[derive(Clone, Copy, Debug)]
pub struct SpellHit {
    pub owner: SpellOwner,
    pub point: Pos,
    pub normal: Pos,
}

/// [design] Includes the direct hit. Providers must reject overflow
/// before visibility tests, even if some candidates would be occluded.
pub const MAX_EXTENDED_RECIPIENTS: usize = 32;

/// Queries must use current poses and include actor obstructions. Return
/// owned values so callers never enter the VM holding a physics lock.
pub trait SpellGeometry: Send + Sync {
    /// Owned overlap results for one impact. Unknown coverage is never
    /// equivalent to an empty set. No VM may run under a scene lock.
    fn splash(&self, _game: &Game<'_>, _cell: FormId, _hit: SpellHit, _radius: f32) -> Result<Vec<SpellOwner>, String> {
        Err("spell area coverage unavailable".into())
    }
    /// Opt in only for a fully measured single interior. Return an owned
    /// snapshot, excluding the direct owner. An error denies the whole slot.
    fn extended_splash(
        &self, _game: &Game<'_>, _cell: FormId, _hit: SpellHit, _radius: f32, _ignore_los: bool,
    ) -> Result<Vec<SpellOwner>, String> {
        Err("extended spell area coverage unavailable".into())
    }
    fn aim(&self, game: &Game<'_>, target: FormId, reach: f32) -> Result<SpellAim, String>;
    fn ray(&self, game: &Game<'_>, aim: SpellAim, from: Pos, length: f32) -> Result<Option<SpellHit>, String>;
}

/// Read-only, isolated inventory drop geometry. A refusal keeps the
/// post-script reference where it is, without retrying the transaction.
pub trait DropGeometry: Send + Sync {
    fn settle(&self, game: &Game<'_>, id: FormId) -> Result<DropPose, DropRefusal>;
    fn hand_contact(&self, _game: &Game<'_>, _actor: FormId, _id: FormId) -> Option<bool> {
        None
    }
    fn invalidate(&self);
}

#[derive(Clone, Copy, Debug)]
pub struct DropPose {
    pub position: Pos,
    pub rotation: Pos,
}

#[derive(Clone, Copy, Debug)]
pub enum DropRefusal {
    Asset, Unsupported, Coverage, Obstruction, Motion, NoSupport, NotAtRest, Changed,
}

/// The host supplies live, actor-specific geometry, never a package verdict.
/// Implementations must reject unknown space, obstructions (including closed
/// doors), unsupported ground, and crossings between disconnected layers.
pub trait Navigation: Send + Sync {
    fn drop_geometry(&self) -> Option<&dyn DropGeometry> {
        None
    }
    /// Downward vertical support beneath an eligible actor in a covered loaded cell.
    /// Defaults to [`Surface::Uncovered`] (fail closed: never fabricate ground or kill).
    fn surface_below(&self, _game: &Game<'_>, _actor: FormId, _cell: FormId, _feet: Pos) -> Surface {
        Surface::Uncovered
    }
    /// Walking clearance is insufficient for spell targeting.
    fn spell_geometry(&self) -> Option<&dyn SpellGeometry> {
        None
    }
    /// Opt in only when the entire swept footprint is checked against
    /// every touched loaded exterior cell, including overhanging obstacles.
    fn covers_seams(&self) -> bool {
        false
    }
    /// Opt in only when chord-supported sloped segments are verified against
    /// live continuous support, headroom, normals, water and obstacle sweeps.
    fn supports_smooth_slopes(&self) -> bool {
        false
    }
    /// First physical contact with this door from the current supported stance.
    fn door_contact(&self, _game: &Game<'_>, _actor: FormId, _door: FormId) -> bool {
        false
    }
    /// Default-deny read-only movement check in a detached source cell (#95B.2d Stage 1).
    /// Must never mutate `Game.loaded_cells` or hold physics locks across VM calls.
    fn detached_walkable(&self, _game: &Game<'_>, _actor: FormId, _cell: FormId, _from: Pos, _to: Pos) -> bool {
        false
    }
    /// Default-deny read-only door contact check in a detached source cell (#95B.2d Stage 1).
    fn detached_door_contact(&self, _game: &Game<'_>, _actor: FormId, _cell: FormId, _feet: Pos, _door: FormId) -> bool {
        false
    }
    /// Unloaded interiors require a complete independent occupancy proof.
    fn remote_landing_clear(&self, _game: &Game<'_>, _actor: FormId, _cell: FormId, _feet: Pos) -> bool {
        false
    }
    /// Unloaded interior segment proof in the complete peer scene (#129B B2).
    fn remote_segment_clear(&self, _game: &Game<'_>, _actor: FormId, _cell: FormId, _from: Pos, _to: Pos) -> bool {
        false
    }
    /// Test the authored landing without relocating or temporarily publishing the actor.
    fn landing_clear(&self, _game: &Game<'_>, _actor: FormId, _cell: FormId, _feet: Pos) -> bool {
        false
    }
    /// The selected enabled model entry and its authored animation endpoints.
    fn bed_plan(&self, _g: &Game<'_>, _actor: FormId, _bed: FormId) -> Option<BedPlan> {
        None
    }
    /// Check the supported entry, target-first reach and animation-only sweeps.
    fn bed_clear(&self, _g: &Game<'_>, _actor: FormId, _bed: FormId, _plan: BedPlan) -> bool {
        false
    }
    /// Winning grid for this cell, e.g. from PathGrid::from_load_order.
    /// Return None for unsupported cells. Disabled links must stay disabled.
    fn grid(&self, cell: FormId) -> Option<&PathGrid>;
    /// Current movement speed in game units per second.
    fn speed(&self, game: &Game<'_>, actor: FormId) -> f32;
    /// Check the whole supported capsule sweep, including headroom and barriers.
    fn walkable(&self, game: &Game<'_>, actor: FormId, from: Pos, to: Pos) -> bool;
    /// Check geometric walkability between two same-cell points `from -> to`
    /// when the actor is not currently standing at `from` (used by `#144`'s
    /// mid-detour `hop_clear` check). Defaults to `self.walkable` for stateless
    /// providers; live providers that enforce `live(actor).feet == from` override
    /// without weakening physics (`#158`).
    fn segment_walkable(&self, game: &Game<'_>, actor: FormId, _cell: FormId, from: Pos, to: Pos) -> bool {
        self.walkable(game, actor, from, to)
    }
    /// Opt-in bounded controller-backed verifier for a single sharp-lip directed PGRR
    /// edge (`u -> v`, same cell, no seam). Returns a verified grounded next pose (or
    /// `None` to refuse). Implementations MUST prove the entire `from -> edge_end`
    /// trajectory, audit every intermediate airborne tick, and NEVER return an airborne pose.
    #[allow(clippy::too_many_arguments)]
    fn stair_step(
        &self,
        _game: &Game<'_>,
        _actor: FormId,
        _cell: FormId,
        _from: Pos,
        _edge_start: Pos,
        _edge_end: Pos,
        _dt: f32,
    ) -> Option<Pos> {
        None
    }
    /// Opt-in read-only sight and support check for stationary mandatory NPC-to-NPC
    /// `Find` dialogue when already within authored `PTDT` radius (`#131`).
    /// Never relaxes `walkable` or `contact`.
    fn dialogue_clear(&self, _game: &Game<'_>, _speaker: FormId, _listener: FormId) -> bool {
        false
    }
    /// Check same-floor support and an unobstructed interaction at the live poses.
    fn contact(&self, game: &Game<'_>, actor: FormId, target: FormId) -> bool;
}

impl Game<'_> {
    fn find_dialogue_contact(
        &self,
        nav: &dyn Navigation,
        actor: FormId,
        target: FormId,
        def: &crate::package::PackageDef,
    ) -> bool {
        nav.contact(self, actor, target)
            || (find_dialogue_contact_allowed(def, target)
                && nav.dialogue_clear(self, actor, target))
    }
}

fn find_dialogue_contact_allowed(def: &crate::package::PackageDef, target: FormId) -> bool {
    def.ty == PackageType::Find
        && def.has(flags::MUST_COMPLETE)
        && def.location.is_none()
        && target != FormId::PLAYER_REF
}

fn distance(a: Pos, b: Pos) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1]).hypot(a[2] - b[2])
}

// [design] Bound graph work even for malformed or unusually dense plugin cells.
fn enabled_grid<'a>(game: &Game<'_>, source: &'a PathGrid) -> Option<std::borrow::Cow<'a, PathGrid>> {
    if game.travel_deleted(FormId(source.form_id))
        || source.len() > 1024
        || source.adjacency.len() != source.len()
        || source.inter_cell.len() > 1024
        || source.edge_count() > 4096
        || source.adjacency.iter().flatten().any(|&i| usize::from(i) >= source.len())
        || source.ref_links.len() > 1024
        || source.points.iter().any(|p| !p.pos.iter().all(|v| v.is_finite()))
    {
        return None;
    }
    let mut grid = std::borrow::Cow::Borrowed(source);
    if !source.ref_links.is_empty() && !game.oblivion_scripts.linked_pathpoints_enabled.is_empty() {
        if source.ref_links.iter().map(|l| l.points.len()).sum::<usize>() > 4096 {
            return None;
        }
        for link in &source.ref_links {
            if let Some(&enabled) = game.oblivion_scripts.linked_pathpoints_enabled.get(&FormId(link.reference)) {
                for &i in &link.points {
                    // A script cannot open a point the host has physically closed.
                    grid.to_mut().points.get_mut(i as usize)?.enabled &= enabled;
                }
            }
        }
    }
    Some(grid)
}

fn anchor(grid: &PathGrid, pos: Pos) -> Option<usize> {
    // Never snap past a disabled or isolated point to the far side.
    let i = grid.nearest_point_any(pos)?;
    let p = grid.points[i].pos;
    (grid.points[i].enabled && grid.is_node_connected(i)
        && (p[2] - pos[2]).abs() <= 30. && distance(p, pos) <= 128.).then_some(i)
}

fn waypoint(game: &Game<'_>, source: &PathGrid, from: Pos, goal: Pos) -> Option<Pos> {
    let grid = enabled_grid(game, source)?;
    next_point(&grid, anchor(&grid, from)?, anchor(&grid, goal)?, from, goal)
}

// [design] Numeric tolerance for accumulated stride rounding, not a join
// radius. Only an interior point of the actual 3D segment can qualify.
fn on_edge_interior(a: Pos, b: Pos, feet: Pos) -> bool {
    let [ax, ay, az] = a.map(f64::from);
    let [bx, by, bz] = b.map(f64::from);
    let [x, y, z] = feet.map(f64::from);
    let (dx, dy, dz) = (bx - ax, by - ay, bz - az);
    let len_sq = dx * dx + dy * dy + dz * dz;
    if len_sq == 0. {
        return false;
    }
    let t = ((x - ax) * dx + (y - ay) * dy + (z - az) * dz) / len_sq;
    t > 0. && t < 1.
        && (x - ax - t * dx).hypot(y - ay - t * dy) <= 0.125
        && (z - az - t * dz).abs() <= 0.125
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum WalkProposal {
    Ordinary(Pos),
    SmoothSlope(Pos),
}

// [design] #126 / #132A: bounded chord-supported smooth-slope guard.
// Design limits (not stock constants): 30 < |dz| <= 60 and |dz|/XY <= 0.25.
fn is_smooth_slope(a: Pos, b: Pos) -> bool {
    if !a.into_iter().chain(b).all(f32::is_finite) {
        return false;
    }
    let dx = f64::from(b[0]) - f64::from(a[0]);
    let dy = f64::from(b[1]) - f64::from(a[1]);
    let dz = (f64::from(b[2]) - f64::from(a[2])).abs();
    let run = dx.hypot(dy);
    run.is_finite() && run > 0. && dz.is_finite() && dz > 30. && dz <= 60. && dz / run <= 0.25
}

fn unique_segment(grid: &PathGrid, u: usize, v: usize, feet: Pos) -> bool {
    let target = (u.min(v), u.max(v));
    let mut found = false;
    for (a, links) in grid.adjacency.iter().enumerate() {
        for &b in links {
            let b = usize::from(b);
            let pair = (a.min(b), a.max(b));
            if !on_edge_interior(grid.points[a].pos, grid.points[b].pos, feet) {
                continue;
            }
            if pair != target {
                return false;
            }
            found = true;
        }
    }
    found
}

// Strictly opt-in XY-only interior match for sharp vertical stair edges (`#132 Stage B`).
// Ordinary `#124` 3D `on_edge_interior` remains 100% unchanged.
fn on_stair_edge_xy_interior(a: Pos, b: Pos, feet: Pos) -> bool {
    let [ax, ay, az] = a.map(f64::from);
    let [bx, by, bz] = b.map(f64::from);
    let [x, y, z] = feet.map(f64::from);
    let (dx, dy) = (bx - ax, by - ay);
    let len_sq = dx * dx + dy * dy;
    if len_sq == 0. || (bz - az).abs() <= 30. {
        return false;
    }
    let t = ((x - ax) * dx + (y - ay) * dy) / len_sq;
    let z_lo = az.min(bz) - 12.;
    let z_hi = az.max(bz) + 12.;
    t > 0. && t < 1.
        && (x - ax - t * dx).hypot(y - ay - t * dy) <= 0.125
        && z >= z_lo && z <= z_hi
}

// Resolve a unique directed sharp-lip PGRR edge (`|dz| > 30`, same cell, enabled endpoints)
// for the opt-in `#132 Stage B` `stair_step` path only.
fn stair_edge_for(game: &Game<'_>, source: &PathGrid, from: Pose, goal: Pos) -> Option<(Pos, Pos)> {
    let grid = enabled_grid(game, source)?;
    let end = anchor(&grid, goal)?;
    if let Some(start) = anchor(&grid, from.pos) {
        let path = grid.shortest_path_indices(start, end)?;
        if path.len() >= 2 {
            let u = grid.points[path[0]].pos;
            let v = grid.points[path[1]].pos;
            if (v[2] - u[2]).abs() > 30.
                && [u, v].into_iter().all(|pos| {
                    game.loaded_physical_pose(Pose { pos, ..from }).is_some_and(|p| p.cell == from.cell)
                })
            {
                return Some((u, v));
            }
        }
        return None;
    }
    // Scoped XY-only mid-edge re-anchor when grounded on a lower stair tread whose Z
    // sits below the 3D chord (`#132B` Guardrail #2). Unique unordered pair required.
    let feet = from.pos;
    let mut segment = None;
    for (u, links) in grid.adjacency.iter().enumerate() {
        for &v in links {
            let v = usize::from(v);
            let pair = (u.min(v), u.max(v));
            if segment == Some(pair)
                || !on_stair_edge_xy_interior(grid.points[u].pos, grid.points[v].pos, feet)
            {
                continue;
            }
            if segment.replace(pair).is_some() {
                return None;
            }
        }
    }
    let (a, b) = segment?;
    let (left, right) = (grid.points[a].pos, grid.points[b].pos);
    if !grid.points[a].enabled || !grid.points[b].enabled
        || [left, right].into_iter().any(|pos| {
            game.loaded_physical_pose(Pose { pos, ..from }).is_none_or(|p| p.cell != from.cell)
        })
    {
        return None;
    }
    let mut directed = None;
    for (u, v) in [(a, b), (b, a)] {
        let Some(path) = grid.shortest_path_indices(u, end) else { continue };
        if path.starts_with(&[u, v]) {
            let edge = (grid.points[u].pos, grid.points[v].pos);
            if directed.replace(edge).is_some() {
                return None;
            }
        }
    }
    directed
}

// Only the regular same-cell walk can resume a long stride or follow a
// provider-verified smooth slope. Keep ordinary path failures final, and
// never relax attachment of the goal.
#[cfg(test)]
fn walk_point(
    game: &Game<'_>, nav: &dyn Navigation, actor: FormId, source: &PathGrid, from: Pose, goal: Pos,
) -> Option<WalkProposal> {
    walk_point_ex(game, nav, actor, source, from, goal, false)
}

fn walk_point_ex(
    game: &Game<'_>, nav: &dyn Navigation, actor: FormId, source: &PathGrid, from: Pose, goal: Pos,
    stair_eligible: bool,
) -> Option<WalkProposal> {
    let grid = enabled_grid(game, source)?;
    let end = anchor(&grid, goal)?;
    let feet = from.pos;
    if let Some(start) = anchor(&grid, feet) {
        let mut chosen = None;
        return match next_clear_point(
            &grid,
            start,
            end,
            feet,
            goal,
            |path, next| {
                let prop = if nav.supports_smooth_slopes()
                    && path.len() >= 2
                    && next == grid.points[path[1]].pos
                    && grid.points[path[0]].enabled
                    && grid.points[path[1]].enabled
                    && is_smooth_slope(grid.points[path[0]].pos, grid.points[path[1]].pos)
                    && (feet == grid.points[path[0]].pos || unique_segment(&grid, path[0], path[1], feet))
                    && [grid.points[path[0]].pos, grid.points[path[1]].pos]
                        .into_iter()
                        .all(|pos| {
                            game.loaded_physical_pose(Pose { pos, ..from })
                                .is_some_and(|p| p.cell == from.cell)
                        }) {
                    WalkProposal::SmoothSlope(next)
                } else {
                    WalkProposal::Ordinary(next)
                };
                let len = distance(feet, next);
                let ok = len.is_finite() && nav.walkable(game, actor, feet, next);
                chosen = ok.then_some(prop);
                ok
            },
            |u, v| {
                distance(u, v).is_finite()
                    && (nav.segment_walkable(game, actor, from.cell, u, v)
                        || (stair_eligible && (v[2] - u[2]).abs() > 30.0))
            },
        ) {
            Ok(Some(next)) => chosen.filter(|p| match *p {
                WalkProposal::Ordinary(pos) | WalkProposal::SmoothSlope(pos) => pos == next,
            }),
            _ => None,
        };
    }
    let nearest = grid.nearest_point_any(feet)?;
    let node = &grid.points[nearest];
    let gap = distance(node.pos, feet);
    if !node.enabled || !grid.is_node_connected(nearest) || (node.pos[2] - feet[2]).abs() > 30.
        || !gap.is_finite() || gap <= 128.
    {
        return None;
    }

    // Identify geometry before choosing a direction. Reciprocal PGRR links
    // share one segment, but coincident links with different IDs do not.
    let mut segment = None;
    for (u, links) in grid.adjacency.iter().enumerate() {
        for &v in links {
            let v = usize::from(v);
            let pair = (u.min(v), u.max(v));
            if segment == Some(pair) || !on_edge_interior(grid.points[u].pos, grid.points[v].pos, feet) {
                continue;
            }
            if segment.replace(pair).is_some() {
                return None;
            }
        }
    }
    let (a, b) = segment?;
    let (left, right) = (grid.points[a].pos, grid.points[b].pos);
    let smooth = nav.supports_smooth_slopes() && is_smooth_slope(left, right);
    if ![a, b].contains(&nearest) || !grid.points[a].enabled || !grid.points[b].enabled
        || (!smooth && (left[2] - right[2]).abs() > 30.) || distance(left, right) <= 256.
        || [left, right].into_iter().any(|pos| {
            game.loaded_physical_pose(Pose { pos, ..from }).is_none_or(|p| p.cell != from.cell)
        })
        || !nav.walkable(game, actor, feet, feet)
    {
        return None;
    }
    // At most two ordinary directed searches. Require the measured edge to
    // be the actual first hop, even on the far half after a cold restore.
    let mut forward = None;
    for (u, v) in [(a, b), (b, a)] {
        let Some(path) = grid.shortest_path_indices(u, end) else { continue };
        if path.starts_with(&[u, v]) {
            let next = edge_point(&grid, &path, feet, goal)?;
            if next != grid.points[v].pos || forward.replace(next).is_some() {
                return None;
            }
        }
    }
    forward.map(|next| {
        if smooth {
            WalkProposal::SmoothSlope(next)
        } else {
            WalkProposal::Ordinary(next)
        }
    })
}

pub(super) const MAX_BLOCKED_EDGE_REPLANS: usize = 8;

/// Find the next waypoint along a connected `PGRD` path, transiently excluding
/// up to `MAX_BLOCKED_EDGE_REPLANS` directed first-hop edges rejected by `accept`.
/// Returns `Err(())` only when no unblocked path exists at all; returns `Ok(None)`
/// when an unblocked path exists but every replan failed `accept` or hit an
/// unskippable off-node join / final leg.
pub(super) fn next_clear_point(
    grid: &PathGrid,
    start: usize,
    end: usize,
    from: Pos,
    goal: Pos,
    mut accept: impl FnMut(&[usize], Pos) -> bool,
    mut hop_clear: impl FnMut(Pos, Pos) -> bool,
) -> Result<Option<Pos>, ()> {
    let mut blocked = Vec::new();
    loop {
        let Some(path) = grid.shortest_path_indices_excluding(start, end, &blocked) else {
            return if blocked.is_empty() { Err(()) } else { Ok(None) };
        };
        let Some(next) = edge_point(grid, &path, from, goal) else {
            return if blocked.is_empty() { Err(()) } else { Ok(None) };
        };
        if !accept(&path, next) {
            // Never bypass a blocked off-node join (`from -> path[0]`) or final leg (`end -> goal`).
            if path.len() < 2
                || next != grid.points[path[1]].pos
                || blocked.len() >= MAX_BLOCKED_EDGE_REPLANS
            {
                return Ok(None);
            }
            blocked.push((path[0], path[1]));
            continue;
        }
        // Prevent tick-2 ping-pong when already mid-stride on an alternate outgoing edge
        // `(path[0], w)` while the shorter unblocked-looking first hop `(path[0], path[1])`
        // is actually blocked. Only checked after `from -> path[0]` already passed `accept`.
        if path.len() >= 2 && next == grid.points[path[0]].pos && from != next {
            let on_other_outgoing = grid.adjacency[path[0]].iter().any(|&w| {
                let w = usize::from(w);
                w != path[1] && {
                    let wp = grid.points[w].pos;
                    distance(next, from) + distance(from, wp) <= distance(next, wp) + 0.01
                }
            });
            if on_other_outgoing
                && blocked.len() < MAX_BLOCKED_EDGE_REPLANS
                && !hop_clear(next, grid.points[path[1]].pos)
            {
                blocked.push((path[0], path[1]));
                continue;
            }
        }
        return Ok(Some(next));
    }
}

fn next_point(grid: &PathGrid, start: usize, end: usize, from: Pos, goal: Pos) -> Option<Pos> {
    let path = grid.shortest_path_indices(start, end)?;
    edge_point(grid, &path, from, goal)
}

fn edge_point(grid: &PathGrid, path: &[usize], from: Pos, goal: Pos) -> Option<Pos> {
    let first = grid.points[*path.first()?].pos;
    let next = path.get(1).map_or(goal, |&i| grid.points[i].pos);
    // Reconstruct an in-flight edge from actual feet, including after reload.
    // Join at its start unless already on the segment.
    let on_edge = distance(first, from) + distance(from, next) <= distance(first, next) + 0.01;
    Some(if on_edge { next } else { first })
}

// One directed, adjacent leg only. Resolve each anchor on its own grid,
// before joining, so a closer point across the border cannot bypass PGRI.
pub fn adjacent_waypoint(
    game: &Game<'_>, nav: &dyn Navigation, source: FormId, from: Pos, dest: FormId, goal: Pos,
) -> Option<Pos> {
    let placed = game.world.placed;
    let world = placed.world_of(source)?;
    let a = fnv_world::cell_of(from[0], from[1]);
    let b = fnv_world::cell_of(goal[0], goal[1]);
    if !game.is_oblivion() || !nav.covers_seams() || source == dest
        || !game.loaded_cells.contains(&source) || !game.loaded_cells.contains(&dest)
        || placed.world_of(dest) != Some(world)
        || placed.world_cell_at(world, from) != Some(source) || placed.world_cell_at(world, goal) != Some(dest)
        || a.0.abs_diff(b.0) > 1 || a.1.abs_diff(b.1) > 1
    {
        return None;
    }
    let left = enabled_grid(game, nav.grid(source).filter(|g| g.cell == source.0)?)?;
    let right = enabled_grid(game, nav.grid(dest).filter(|g| g.cell == dest.0)?)?;
    let offset = left.len();
    // Keep work bounded even for grids with pathological link counts.
    if left.inter_cell.is_empty() || left.inter_cell.len() * right.len() > 65536
        || left.edge_count() + right.edge_count() + left.inter_cell.len() > 4096
    {
        return None;
    }
    let start = anchor(&left, from)?;
    let end = right.nearest_point_any(goal)?;
    let mut grid = left.into_owned();
    for link in &grid.inter_cell {
        let i = usize::from(link.point_index);
        let p = link.target_pos;
        if !p.into_iter().all(f32::is_finite) || placed.world_cell_at(world, p) != Some(dest) {
            continue;
        }
        let j = right.nearest_point_any(p)?;
        let peer = &right.points[j];
        // Use only the primary TES4 border tolerance (fnv-nav pathgrid).
        if grid.points.get(i)?.enabled && peer.enabled && distance(peer.pos, p) <= 16.
            && placed.world_cell_at(world, grid.points[i].pos) == Some(source)
            && placed.world_cell_at(world, peer.pos) == Some(dest)
        {
            grid.adjacency[i].push((offset + j) as u16);
        }
    }
    grid.points.extend_from_slice(&right.points);
    grid.adjacency.extend(right.adjacency.iter().map(|edges| edges.iter().map(|&v| v + offset as u16).collect()));
    let end = offset + end;
    let last = grid.points[end].pos;
    if !grid.points[end].enabled || (goal[2] - last[2]).abs() > 30. || distance(last, goal) > 128. {
        return None;
    }
    let path = grid.shortest_path_indices(start, end)?;
    for &i in &path {
        let expected = if i < offset { source } else { dest };
        if placed.world_cell_at(world, grid.points[i].pos) != Some(expected) {
            return None;
        }
    }
    edge_point(&grid, &path, from, goal)
}

/// Default `Follow` separation when a TES4 `PACK` sets `PTDT.count_distance == 0`.
/// `[design]`: reuses the same value as `crates/fnv-ai/src/goal.rs:110` (`STANDARD_FOLLOW_DISTANCE`).
/// Stock `P6v2` proves `0` actively follows; `P6v3` is confounded for deriving an exact stock stop radius.
pub(super) const DEFAULT_FOLLOW_DISTANCE: f32 = 256.0;

pub(super) fn follow_distance(target: Option<crate::package::Target>) -> Option<f32> {
    let d = target?.count_distance;
    if d < 0 {
        return None;
    }
    Some(if d > 0 { d as f32 } else { DEFAULT_FOLLOW_DISTANCE })
}

impl Game<'_> {
    pub(crate) fn tick_headless_packages(&mut self, dt: f64) {
        if !self.is_oblivion()
            || self.in_menu()
            || !dt.is_finite()
            || dt <= 0.
            || !self.cfg.package_interval.is_some_and(|s| s.is_finite() && s > 0.)
        {
            return;
        }
        let Some(nav) = self.data.headless_navigation.as_deref() else { return };
        // Stable round robin across the currently loaded candidates. A deferred
        // turn never accrues catch-up distance or skips a collision check.
        let mut actors = self.packaged_actors();
        actors.retain(|a| {
            !self.sleepers.contains_key(a) && self.loaded_pose(*a).is_some()
                && self
                    .extra
                    .get(a)
                    .filter(|e| !e.package_goal_met)
                    .and_then(|e| e.current_package)
                    .and_then(|p| self.package_def(&p))
                    .is_some_and(|p| {
                        matches!(p.ty, PackageType::Travel | PackageType::Find | PackageType::Follow | PackageType::Escort | PackageType::Sleep)
                            || (p.ty == PackageType::Wander && self.portal_request(*a).is_some())
                            || (p.ty == PackageType::UseItemAt && self.use_item_at_s1(*a, p).is_some())
                            || self.meeting(*a, p).is_some()
                    })
        });
        // Advance only users already seated or in transition. A released
        // actor cannot reclaim the same bed in this frame.
        self.advance_sleepers(dt as f32);
        actors.sort_unstable();
        if actors.is_empty() {
            if !self.in_menu() {
                self.tick_detached_companions(nav, dt as f32);
            }
            return;
        }
        const BATCH: usize = 32;
        let start = (self.frame as usize).wrapping_mul(BATCH) % actors.len();
        let mut pending = Vec::new();
        for &actor in actors.iter().cycle().skip(start).take(BATCH.min(actors.len())) {
            if self.in_menu() {
                break;
            }
            self.step_loaded_actor(actor, nav, dt as f32, &mut pending);
        }
        // Share one bounded low-travel search across this turn. Rotate on
        // successive visits to the same batch, even for a full 32-way batch.
        if !pending.is_empty() && !self.in_menu() {
            let period = actors.len() / (actors.len() & actors.len().wrapping_neg()).min(BATCH);
            let index = (self.frame as usize / period) % pending.len();
            self.step_portal(nav, pending[index], dt as f32);
        }
        if !self.in_menu() {
            self.tick_detached_companions(nav, dt as f32);
        }
    }

    fn loaded_pose(&self, id: FormId) -> Option<Pose> {
        self.loaded_physical_pose(self.travel_pose(id)?)
    }

    fn loaded_physical_pose(&self, mut p: Pose) -> Option<Pose> {
        if self.world.placed.world_of(p.cell).is_some() {
            p.cell = self.world.placed.exterior_cell_at(p.cell, p.pos)?;
        }
        self.loaded_cells.contains(&p.cell).then_some(p)
    }

    fn loaded_goal(&self, actor: FormId, destination: Destination) -> Option<Pose> {
        self.loaded_physical_pose(self.destination_pose(actor, destination)?)
    }

    // Resolve the participant anew each turn. A marker, a cargo item and a
    // participant in an unrelated space cannot stand in for the live actor.
    fn participant(&self, actor: FormId, other: FormId) -> Option<Pose> {
        if actor == other || self.waits(actor) || self.travel_deleted(other)
            || !self.present(other) || self.is_dead(other) || self.starts_dead(other)
        {
            return None;
        }
        if other != FormId::PLAYER_REF {
            let base = crate::functions::base_of(self, other)?;
            if !super::is_actor_base(self.world.forms, base) || self.travel_deleted(base) {
                return None;
            }
            // A present list placement can still have rolled no actor.
            if self.data.leveled_actors.contains_key(&base) {
                self.leveled_spawn(base, self.pick_seed(other), self.leveled_at(other))?;
            }
        }
        self.loaded_pose(other)
    }

    fn companion_pose(&self, actor: FormId, other: FormId, from: Pose, nav: &dyn Navigation) -> Option<Pos> {
        let pose = self.participant(actor, other)?;
        if pose.cell != from.cell {
            adjacent_waypoint(self, nav, from.cell, from.pos, pose.cell, pose.pos)?;
        }
        Some(pose.pos)
    }

    fn escort_leash(&self, actor: FormId, other: FormId, def: &crate::package::PackageDef) -> Option<f32> {
        if other == FormId::PLAYER_REF {
            return self.oblivion_live_escort_player_leash_peek(actor);
        }
        let distance = def.target?.count_distance;
        Some(if distance > 0 { distance as f32 } else { 200. })
    }

    /// Whether `package` matches the admitted #113 Stage-1 / #149 TES4 headless `UseItemAt`
    /// package shape (`PLDT NearReference`/`NearLinked` + `PTDT 0` non-actor `REFR`,
    /// `PTDT 1 -> CONT`, or `PTDT 1 -> MISC | BOOK | APPA` non-deleted base). Used by
    /// `end_timed_packages` so explicit `SetPackDuration` expiry before verified use does
    /// not silently report `Done`.
    pub(super) fn is_headless_use_item_at_s1_shape(&self, package: FormId) -> bool {
        if !self.is_oblivion() || self.data.headless_navigation.is_none() {
            return false;
        }
        let Some(def) = self.package_def(&package) else { return false };
        if def.ty != PackageType::UseItemAt {
            return false;
        }
        let Some(loc) = def.location else { return false };
        if loc.radius < 0
            || !matches!(
                loc.kind,
                LocationKind::NearReference(Some(_)) | LocationKind::NearLinked
            )
        {
            return false;
        }
        match def.target.map(|t| t.kind) {
            Some(TargetKind::Reference(Some(target))) => self
                .world
                .placed
                .get(target)
                .map(|p| (p.sig, p.base))
                .or_else(|| {
                    self.world
                        .peek(target)
                        .map(|s| (self.world.forms.sig(s.base).unwrap_or([0; 4]), s.base))
                })
                .is_some_and(|(sig, base)| {
                    !matches!(&sig, b"ACHR" | b"ACRE")
                        && !super::is_actor_base(self.world.forms, base)
                }),
            Some(TargetKind::ObjectId(Some(base))) => match self.world.forms.sig(base).as_ref() {
                Some(b"CONT") => true,
                Some(b"MISC" | b"BOOK" | b"APPA") => !self.travel_deleted(base),
                _ => false,
            },
            _ => false,
        }
    }

    // Strict #113 Stage-1 / #149 allowlist: TES4 opted-in loaded AI only; PLDT
    // NearReference/NearLinked resolved in the live physical cell, paired with:
    // - WorldRef: PTDT 0 (present, enabled, non-actor REFR) or PTDT 1 -> CONT via
    //   `package_interaction_target_in`;
    // - CarriedItem: PTDT 1 -> MISC | BOOK | APPA (non-deleted base, actor carries >= 1,
    //   non-consuming, never enters `Game::activate`).
    // All other PTDT families (ALCH, SPEL, WEAP, STAT, ACTI, PTDT 2, None) stay rejected.
    fn use_item_at_s1(
        &mut self,
        actor: FormId,
        def: &crate::package::PackageDef,
    ) -> Option<(FormId, f32, UseItemAtTarget)> {
        if !self.is_oblivion() || def.ty != PackageType::UseItemAt {
            return None;
        }
        let loc = def.location?;
        if loc.radius < 0 {
            return None;
        }
        let anchor = match loc.kind {
            LocationKind::NearReference(Some(r)) => r,
            LocationKind::NearLinked => self.linked_ref(actor)?,
            _ => return None,
        };
        if anchor == actor || self.travel_deleted(anchor) || !self.present(anchor) {
            return None;
        }
        self.loaded_pose(anchor)?;
        let target = match def.target.map(|t| t.kind)? {
            TargetKind::Reference(Some(t)) => {
                if t == actor || self.travel_deleted(t) || !self.present(t) {
                    return None;
                }
                if let Some(p) = self.world.placed.get(t) {
                    if matches!(&p.sig, b"ACHR" | b"ACRE")
                        || super::is_actor_base(self.world.forms, p.base)
                    {
                        return None;
                    }
                } else {
                    let base = crate::functions::base_of(self, t)?;
                    if super::is_actor_base(self.world.forms, base) {
                        return None;
                    }
                }
                self.loaded_pose(t)?;
                UseItemAtTarget::WorldRef(t)
            }
            TargetKind::ObjectId(Some(base)) if self.world.forms.sig(base) == Some(*b"CONT") => {
                let t = self.package_interaction_target_in(&self.world, actor, def)?;
                if t == actor || self.travel_deleted(t) || !self.present(t) {
                    return None;
                }
                if let Some(p) = self.world.placed.get(t) {
                    if matches!(&p.sig, b"ACHR" | b"ACRE")
                        || super::is_actor_base(self.world.forms, p.base)
                    {
                        return None;
                    }
                } else {
                    let b = crate::functions::base_of(self, t)?;
                    if super::is_actor_base(self.world.forms, b) {
                        return None;
                    }
                }
                self.loaded_pose(t)?;
                UseItemAtTarget::WorldRef(t)
            }
            TargetKind::ObjectId(Some(base))
                if matches!(self.world.forms.sig(base).as_ref(), Some(b"MISC" | b"BOOK" | b"APPA"))
                    && !self.travel_deleted(base)
                    && self.world.item_count(actor, base).is_ok_and(|n| n > 0) =>
            {
                UseItemAtTarget::CarriedItem(base)
            }
            _ => return None,
        };
        Some((anchor, loc.radius.max(8) as f32, target))
    }

    /// Whether `package` matches the admitted #150 Stage-1 TES4 headless `Find`
    /// non-actor `ACTI` package shape (`PLDT == None`, `PTDT 0` placed `ACTI` with
    /// `count_distance > 0`). Used by `end_timed_packages` so explicit `SetPackDuration`
    /// expiry before verified activation does not silently report `Done`.
    pub(super) fn is_headless_find_acti_shape(&self, package: FormId) -> bool {
        if !self.is_oblivion() || self.data.headless_navigation.is_none() {
            return false;
        }
        let Some(def) = self.package_def(&package) else { return false };
        if def.ty != PackageType::Find || def.location.is_some() {
            return false;
        }
        let Some(t) = def.target else { return false };
        let TargetKind::Reference(Some(target)) = t.kind else { return false };
        if t.count_distance <= 0 {
            return false;
        }
        self.world
            .placed
            .get(target)
            .map(|p| (p.sig, p.base))
            .or_else(|| {
                self.world
                    .peek(target)
                    .map(|s| (self.world.forms.sig(s.base).unwrap_or([0; 4]), s.base))
            })
            .is_some_and(|(sig, base)| {
                !matches!(&sig, b"ACHR" | b"ACRE")
                    && self.world.forms.sig(base) == Some(*b"ACTI")
                    && !super::is_actor_base(self.world.forms, base)
            })
    }

    // Strict #150 Stage-1 allowlist: TES4 opted-in loaded AI only; PLDT == None,
    // PTDT 0 (present, enabled, non-deleted, non-refused, non-actor ACTI REFR with
    // count_distance > 0) in a loaded physical cell. Never gated on MUST_COMPLETE
    // because 10/15 ESM/Knights Find ACTI packages use MUST_REACH_LOCATION (0x0002).
    fn find_acti_goal(&self, actor: FormId, def: &crate::package::PackageDef) -> Option<(FormId, f32)> {
        if !self.is_oblivion() || def.ty != PackageType::Find || def.location.is_some() {
            return None;
        }
        let t = def.target?;
        let TargetKind::Reference(Some(target)) = t.kind else { return None };
        if t.count_distance <= 0
            || target == actor
            || self.travel_deleted(target)
            || !self.present(target)
            || self.activation_refused(target)
        {
            return None;
        }
        let base = if let Some(p) = self.world.placed.get(target) {
            if matches!(&p.sig, b"ACHR" | b"ACRE") {
                return None;
            }
            p.base
        } else {
            crate::functions::base_of(self, target)?
        };
        if self.world.forms.sig(base) != Some(*b"ACTI")
            || self.travel_deleted(base)
            || super::is_actor_base(self.world.forms, base)
        {
            return None;
        }
        self.loaded_pose(target)?;
        Some((target, t.count_distance as f32))
    }

    #[allow(clippy::too_many_arguments)]
    fn confirm_carried_use_item_at(
        &mut self,
        actor: FormId,
        package: FormId,
        generation: u64,
        def: &crate::package::PackageDef,
        expected_base: FormId,
        anchor: FormId,
        radius: f32,
        nav: &dyn Navigation,
    ) -> bool {
        let Some(feet) = self.loaded_pose(actor) else { return false };
        let Some(anchor_pose) = self.loaded_pose(anchor) else { return false };
        if feet.cell != anchor_pose.cell
            || distance(feet.pos, anchor_pose.pos) > radius
            || !nav.contact(self, actor, anchor)
            || !self.present(actor)
            || self.is_dead(actor)
            || self.starts_dead(actor)
            || self.in_actor_conversation(actor)
            || self.travel_deleted(actor)
            || self.travel_deleted(expected_base)
            || !self.world.item_count(actor, expected_base).is_ok_and(|n| n > 0)
            || self.check_package(actor, package) != PackageCheck::Valid
            || self.extra.get(&actor).is_none_or(|e| {
                e.current_package != Some(package)
                    || e.package_activation_gen != generation
                    || e.package_invalidated
                    || e.package_goal_met
            })
        {
            return false;
        }
        matches!(
            self.use_item_at_s1(actor, def),
            Some((a, _, UseItemAtTarget::CarriedItem(base))) if a == anchor && base == expected_base
        )
    }

    fn activate_loaded_target(
        &mut self,
        actor: FormId,
        package: FormId,
        generation: u64,
        target: FormId,
        nav: &dyn Navigation,
    ) -> bool {
        let Some(feet) = self.loaded_pose(actor) else { return false };
        if !self.present(actor)
            || self.is_dead(actor)
            || self.starts_dead(actor)
            || self.in_actor_conversation(actor)
            || self.travel_deleted(actor)
            || !self.present(target)
            || self.travel_deleted(target)
            || self.activation_refused(target)
            || self.check_package(actor, package) != PackageCheck::Valid
            || self.extra.get(&actor).is_none_or(|e| {
                e.current_package != Some(package)
                    || e.package_activation_gen != generation
                    || e.package_invalidated
                    || e.package_goal_met
            })
        {
            return false;
        }
        let Some(target_pose) = self.loaded_pose(target) else { return false };
        if target_pose.cell != feet.cell || !nav.contact(self, actor, target) {
            return false;
        }
        // Fail closed on locked targets without key or existing door authority.
        if let Some(lock) = self.world.lock_of(target).filter(|l| l.locked) {
            let has_key = lock
                .key
                .is_some_and(|k| self.world.item_count(actor, k).is_ok_and(|n| n > 0));
            let authorized = self.faction_door_authorized(actor, target)
                || self.npc_owned_door_authorized(actor, target);
            if (!has_key && !authorized) || self.npc_door_locked_against(actor, target) {
                return false;
            }
        }
        let accepted = match self.activate(actor, target, crate::game::ActMode::Hand) {
            Ok(v) => match v.get("result").and_then(serde_json::Value::as_str) {
                Some("script") => v.get("ran").and_then(serde_json::Value::as_bool) == Some(true),
                Some(
                    "destroyed"
                    | "prevented"
                    | "locked"
                    | "disabled"
                    | "no_default"
                    | "respec skipped",
                )
                | None => false,
                Some(_) => true,
            },
            Err(_) => false,
        };
        if !accepted {
            return false;
        }
        // Post-activation revalidation: a callback may replace/restart even the same PACK or kill actor.
        self.present(actor)
            && !self.is_dead(actor)
            && self.extra.get(&actor).is_some_and(|e| {
                e.current_package == Some(package)
                    && e.package_activation_gen == generation
                    && !e.package_invalidated
                    && !e.package_goal_met
            })
    }

    fn activate_use_item_at_s1(
        &mut self,
        actor: FormId,
        package: FormId,
        generation: u64,
        def: &crate::package::PackageDef,
        expected_target: FormId,
        nav: &dyn Navigation,
    ) -> bool {
        let Some((_, _, UseItemAtTarget::WorldRef(target))) = self.use_item_at_s1(actor, def) else {
            return false;
        };
        if target != expected_target {
            return false;
        }
        self.activate_loaded_target(actor, package, generation, target, nav)
    }

    #[allow(clippy::too_many_arguments)]
    fn activate_find_acti(
        &mut self,
        actor: FormId,
        package: FormId,
        generation: u64,
        def: &crate::package::PackageDef,
        expected_target: FormId,
        radius: f32,
        nav: &dyn Navigation,
    ) -> bool {
        if self.find_acti_goal(actor, def) != Some((expected_target, radius)) {
            return false;
        }
        if !self.activate_loaded_target(actor, package, generation, expected_target, nav) {
            return false;
        }
        self.loaded_pose(actor)
            .zip(self.loaded_pose(expected_target))
            .is_some_and(|(a, b)| a.cell == b.cell && distance(a.pos, b.pos) <= radius)
    }

    fn travel_goal(&self, def: &crate::package::PackageDef) -> Option<(Destination, f32)> {
        let loc = def.location?;
        if loc.radius < 0 || (def.ty == PackageType::Travel && def.target.is_some()) {
            return None;
        }
        let dest = match loc.kind {
            LocationKind::NearEditor if def.ty == PackageType::Travel => Destination::Editor,
            LocationKind::NearReference(Some(FormId::PLAYER_REF)) if def.ty == PackageType::Travel => {
                if self.is_dead(FormId::PLAYER_REF) { return None; }
                Destination::Reference(FormId::PLAYER_REF)
            }
            LocationKind::NearReference(Some(target)) => {
                let base = self.world.placed.get(target)?.base;
                if self.world.forms.sig(base) != Some(*b"STAT") || self.travel_deleted(base) {
                    return None;
                }
                Destination::Reference(target)
            }
            _ => return None,
        };
        Some((dest, loc.radius.max(8) as f32))
    }

    fn meeting_contact(&self, actor: FormId, m: Meeting, nav: &dyn Navigation) -> bool {
        let Some(feet) = self.loaded_pose(actor) else { return false };
        let Some(marker) = self.loaded_pose(m.marker) else { return false };
        let Some(other) = self.participant(actor, m.listener) else { return false };
        marker.cell == feet.cell && other.cell == feet.cell
            && distance(feet.pos, marker.pos) <= m.radius
            && (feet.pos[0] - marker.pos[0]).hypot(feet.pos[1] - marker.pos[1]) <= 48.
            && (feet.pos[2] - marker.pos[2]).abs() <= 96.
            && distance(feet.pos, other.pos) <= m.reach
            && nav.walkable(self, actor, feet.pos, feet.pos)
            && nav.contact(self, actor, m.marker)
            && nav.contact(self, actor, m.listener)
    }

    fn step_loaded_actor(&mut self, actor: FormId, nav: &dyn Navigation, dt: f32, pending: &mut Vec<portal::Request>) {
        if actor == FormId::PLAYER_REF
            || self.sleepers.contains_key(&actor)
            || !self.walker_ready(actor)
            || !crate::functions::base_of(self, actor)
                .is_some_and(|base| super::is_actor_base(self.world.forms, base) && !self.travel_deleted(base))
            || self.in_actor_conversation(actor)
            || self.travel_deleted(actor)
        {
            return;
        }
        let Some(extra) = self.extra.get(&actor) else { return };
        let Some(package) = extra.current_package else { return };
        if extra.package_goal_met || extra.package_invalidated || extra.low_trip.is_some() {
            return;
        }
        let generation = extra.package_activation_gen;
        let Some(def) = self.package_def(&package) else { return };
        let Some(from) = self.loaded_pose(actor) else { return };
        if def.ty == PackageType::Sleep {
            self.approach_bed(actor, nav, dt);
            return;
        }
        if let Some(request) = self.portal_request(actor) {
            pending.push(request);
            return;
        }
        if def.ty == PackageType::Wander {
            return;
        }
        if !self.resident_can_walk(actor) {
            return;
        }
        // Escort walks to PLDT. Its PTDT limits separation, never arrival.
        let escort = if def.ty == PackageType::Escort {
            let Some(other) = self.package_target(actor, def) else { return };
            let Some(pos) = self.companion_pose(actor, other, from, nav) else { return };
            let Some(leash) = self.escort_leash(actor, other, def) else { return };
            if distance(from.pos, pos) > leash {
                return;
            }
            Some((other, pos, leash))
        } else {
            None
        };
        let meeting = self.meeting(actor, def);
        let use_at = if def.ty == PackageType::UseItemAt {
            let Some(plan) = self.use_item_at_s1(actor, def) else { return };
            Some(plan)
        } else {
            None
        };
        let mut find_acti = None;
        let (destination, radius) = match def.ty {
            PackageType::Ambush => {
                let Some(m) = meeting else { return };
                (Destination::Reference(m.marker), m.radius.min(48.))
            }
            PackageType::Follow => {
                let Some(leader) = self.package_target(actor, def) else { return };
                let Some(radius) = follow_distance(def.target) else { return };
                if self.companion_pose(actor, leader, from, nav).is_none() {
                    return;
                }
                (Destination::Reference(leader), radius)
            }
            PackageType::Find => {
                if let Some(target) = self.find_actor_goal(actor, def) {
                    let Some(t) = def.target else { return };
                    if t.count_distance <= 0 || self.starts_dead(target) || self.in_actor_conversation(target) {
                        return;
                    }
                    (Destination::Reference(target), t.count_distance as f32)
                } else if let Some((target, radius)) = self.find_acti_goal(actor, def) {
                    find_acti = Some((target, radius));
                    (Destination::Reference(target), radius)
                } else {
                    return;
                }
            }
            PackageType::UseItemAt => {
                let Some((anchor, radius, _)) = use_at else { return };
                (Destination::Reference(anchor), radius)
            }
            PackageType::Travel | PackageType::Escort if escort.is_some() || def.target.is_none() => {
                let Some(goal) = self.travel_goal(def) else { return };
                goal
            }
            _ => return,
        };
        if self.travel_deleted(package) || self.check_package(actor, package) != PackageCheck::Valid {
            return;
        }
        let Some(goal) = self.loaded_goal(actor, destination) else { return };
        let seam = from.cell != goal.cell;
        let mut committed = from.cell;
        let crossing = if seam {
            if def.ty == PackageType::Find {
                return;
            }
            let Some(point) = adjacent_waypoint(self, nav, from.cell, from.pos, goal.cell, goal.pos) else { return };
            Some(point)
        } else {
            None
        };
        if distance(from.pos, goal.pos) > radius {
            let stair_eligible = !seam
                && ((def.ty == PackageType::Travel && def.target.is_none())
                    || (def.ty == PackageType::Ambush && meeting.is_some()));
            let try_stair = |g: &mut Self, grid: &PathGrid| -> Option<Pos> {
                if !stair_eligible {
                    return None;
                }
                let (edge_start, edge_end) = stair_edge_for(g, grid, from, goal.pos)?;
                let pos = nav.stair_step(g, actor, from.cell, from.pos, edge_start, edge_end, dt)?;
                if !pos.into_iter().all(f32::is_finite) {
                    return None;
                }
                let heading = (edge_end[0] - from.pos[0]).atan2(edge_end[1] - from.pos[1]);
                let mut dst_cell = from.cell;
                if g.world.placed.world_of(from.cell).is_some() {
                    let cell = g.world.placed.exterior_cell_at(from.cell, pos)?;
                    if cell != from.cell {
                        return None;
                    }
                    dst_cell = cell;
                }
                if g.set_actor_place(actor, Some(dst_cell), pos, heading).is_err() {
                    return None;
                }
                g.set_ai_phase(actor, Some(AiPhase::Travelling));
                Some(pos)
            };
            let mut stair_pos = None;
            let proposal = if let Some(point) = crossing {
                Some(WalkProposal::Ordinary(point))
            } else {
                let Some(grid) = nav.grid(from.cell).filter(|g| g.cell == from.cell.0) else { return };
                // Never let `walk_point`'s join-to-`edge_start` pull an actor backwards off a
                // sharp-lip stair edge it is already traversing (`#132 Stage B`).
                let back_to_stair_start = |prop: WalkProposal| {
                    let point = match prop {
                        WalkProposal::Ordinary(p) | WalkProposal::SmoothSlope(p) => p,
                    };
                    stair_eligible
                        && stair_edge_for(self, grid, from, goal.pos)
                            .is_some_and(|(u, v)| point == u && on_stair_edge_xy_interior(u, v, from.pos))
                };
                match walk_point_ex(self, nav, actor, grid, from, goal.pos, stair_eligible) {
                    Some(prop) if !back_to_stair_start(prop) => Some(prop),
                    Some(prop) => match try_stair(self, grid) {
                        Some(pos) => {
                            stair_pos = Some(pos);
                            None
                        }
                        None => Some(prop),
                    },
                    None => {
                        let Some(pos) = try_stair(self, grid) else { return };
                        stair_pos = Some(pos);
                        None
                    }
                }
            };
            if let Some(pos) = stair_pos {
                if distance(pos, goal.pos) > radius {
                    return;
                }
            } else {
                let prop = proposal.unwrap();
                let next = match prop {
                    WalkProposal::Ordinary(p) | WalkProposal::SmoothSlope(p) => p,
                };
                let dz_ok = match prop {
                    WalkProposal::Ordinary(_) => (next[2] - from.pos[2]).abs() <= 30.,
                    WalkProposal::SmoothSlope(_) => {
                        (next[2] - from.pos[2]).abs() <= 30. || is_smooth_slope(from.pos, next)
                    }
                };
                let stride = nav.speed(self, actor) * dt;
                let length = distance(from.pos, next);
                if !stride.is_finite()
                    || stride <= 0.
                    || !length.is_finite()
                    || length <= 0.
                    || !dz_ok
                    || !nav.walkable(self, actor, from.pos, next)
                {
                    let Some(grid) = nav.grid(from.cell).filter(|g| !seam && g.cell == from.cell.0) else { return };
                    let Some(pos) = try_stair(self, grid) else { return };
                    if distance(pos, goal.pos) > radius {
                        return;
                    }
                } else {
                    // Even a large time step must not run through the leader.
                    let stride = if def.ty == PackageType::Follow {
                        stride.min(distance(from.pos, goal.pos) - radius)
                    } else {
                        stride
                    };
                    let fraction = (stride / length).min(1.);
                    let pos = std::array::from_fn(|i| from.pos[i] + fraction * (next[i] - from.pos[i]));
                    if (pos[2] - from.pos[2]).abs() > 30.
                        || escort.is_some_and(|(_, other, leash)| distance(pos, other) > leash)
                        || !nav.walkable(self, actor, from.pos, pos)
                    {
                        return;
                    }
                    let heading = (next[0] - from.pos[0]).atan2(next[1] - from.pos[1]);
                    if self.world.placed.world_of(from.cell).is_some() {
                        let Some(cell) = self.world.placed.exterior_cell_at(from.cell, pos) else { return };
                        if cell != from.cell && !(seam && cell == goal.cell) {
                            return;
                        }
                        committed = cell;
                    }
                    if self.set_actor_place(actor, Some(committed), pos, heading).is_err() {
                        return;
                    }
                    self.set_ai_phase(actor, Some(AiPhase::Travelling));
                    if distance(pos, goal.pos) > radius {
                        return;
                    }
                }
            }
        }
        // Re-read both physical cells after stepping. An editor point has no
        // contact reference, so prove support and clearance all the way to it.
        let Some(feet) = self.loaded_pose(actor) else { return };
        let Some(now) = self.loaded_goal(actor, destination) else { return };
        if feet.cell != committed || now.cell != goal.cell || distance(feet.pos, now.pos) > radius
            || (now.cell != feet.cell && adjacent_waypoint(self, nav, feet.cell, feet.pos, now.cell, now.pos).is_none())
        {
            return;
        }
        match destination {
            Destination::Editor if !nav.walkable(self, actor, feet.pos, now.pos) => return,
            Destination::Reference(target) if find_acti.is_some() => {
                if !nav.contact(self, actor, target) {
                    return;
                }
            }
            Destination::Reference(target) if !self.find_dialogue_contact(nav, actor, target, def) => return,
            _ => {}
        }
        if def.ty == PackageType::Follow {
            // Continuous: reacquire the live leader on the next turn.
            self.set_ai_phase(actor, Some(AiPhase::There));
            return;
        }
        if let Some((other, _, leash)) = escort {
            let Some(pos) = self.companion_pose(actor, other, feet, nav) else { return };
            if distance(feet.pos, pos) > leash || !nav.contact(self, actor, other) {
                return;
            }
        }
        if let Some(m) = meeting {
            if self.dialogue_actor() == Some(m.listener) || self.in_actor_conversation(m.listener)
                || self.is_out_cold(m.listener) || !self.meeting_contact(actor, m, nav)
            {
                return;
            }
            let opened = self.open_meeting(actor, m.listener);
            // A result can move the participants or invalidate the package's
            // own predicates. Never finish a replacement activation.
            if !opened || !self.present(actor) || self.is_dead(actor)
                || self.meeting(actor, def) != Some(m)
                || !self.meeting_contact(actor, m, nav)
                || self.check_package(actor, package) != PackageCheck::Valid
            {
                return;
            }
        }
        if def.ty == PackageType::Find && def.has(flags::MUST_COMPLETE) && find_acti.is_none() {
            let Destination::Reference(target) = destination else { return };
            let started = if target == FormId::PLAYER_REF {
                self.force_greet(actor, None).is_ok()
            } else {
                self.start_actor_conversation(actor, target, None).is_ok()
            };
            if !started
                || !self.present(actor)
                || self.is_dead(actor)
                || self.find_actor_goal(actor, def) != Some(target)
                || !self.find_dialogue_contact(nav, actor, target, def)
                || !self
                    .loaded_pose(actor)
                    .zip(self.loaded_pose(target))
                    .is_some_and(|(a, b)| a.cell == b.cell && distance(a.pos, b.pos) <= radius)
            {
                return;
            }
        }
        if let Some((anchor, radius, target)) = use_at {
            let ok = match target {
                UseItemAtTarget::WorldRef(target) => {
                    self.activate_use_item_at_s1(actor, package, generation, def, target, nav)
                }
                UseItemAtTarget::CarriedItem(base) => {
                    self.confirm_carried_use_item_at(
                        actor, package, generation, def, base, anchor, radius, nav,
                    )
                }
            };
            if !ok {
                return;
            }
        }
        if let Some((target, radius)) = find_acti {
            if !self.activate_find_acti(actor, package, generation, def, target, radius, nav) {
                return;
            }
        }
        // A greeting or activation result script can replace or restart even the same PACK.
        let Some(e) = self.extra.get_mut(&actor) else { return };
        if e.current_package != Some(package)
            || e.package_activation_gen != generation
            || e.package_invalidated
            || e.package_goal_met
        {
            return;
        }
        // package_goal_met owns at-location actions and the end event.
        e.ai_phase = Some(AiPhase::There);
        self.package_goal_met(actor);
    }
}

#[cfg(test)]
#[path = "headless_slope_tests.rs"]
mod slope_tests;
#[cfg(test)]
#[path = "headless_stair_tests.rs"]
mod stair_tests;
#[cfg(test)]
#[path = "headless_use_item_at_tests.rs"]
mod use_item_at_tests;
#[cfg(test)]
#[path = "headless_use_item_at_misc_tests.rs"]
mod use_item_at_misc_tests;
#[cfg(test)]
#[path = "headless_find_hello_tests.rs"]
mod find_hello_tests;
#[cfg(test)]
#[path = "headless_replan_144_tests.rs"]
mod replan_144_tests;
#[cfg(test)]
#[path = "headless_zero_follow_tests.rs"]
mod zero_follow_tests;
#[cfg(test)]
#[path = "headless_find_acti_tests.rs"]
mod find_acti_tests;
#[cfg(test)]
#[path = "headless_melee_155_tests.rs"]
mod melee_155_tests;
#[cfg(test)]
#[path = "headless_multihop_follow_154b_tests.rs"]
mod multihop_follow_154b_tests;
#[cfg(test)]
#[path = "headless_persistent_fall_156_tests.rs"]
mod persistent_fall_156_tests;
#[cfg(test)]
#[path = "headless_loaded_multihop_159_tests.rs"]
mod loaded_multihop_159_tests;
