//! TES4 low process owns only unloaded, placed residents. The loaded controller
//! retains authority over collision, visible locomotion and scripted doors.
use super::Game;
use crate::package::{LocationKind, PackageCheck, PackageType};
use fnv_sim::FormId;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap, VecDeque};

// [design] Limit work per package scan and bound the search even for cyclic mods.
const BATCH: usize = 128;
const HOPS: usize = 4;
const EDGE_BUDGET: usize = 4096;

#[cfg(test)]
mod phase_tests;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct Pose {
    pub(super) cell: FormId,
    pub(super) pos: [f32; 3],
    pub(super) heading: f32,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Meeting {
    pub(super) marker: FormId,
    pub(super) listener: FormId,
    pub(super) radius: f32,
    pub(super) reach: f32,
}

/// A placed origin is fixed even while its owner is moving. Keep the
/// reference identity in the saved leg and resolve its pose from the PACK.
#[derive(Clone, Copy)]
pub(super) enum Destination {
    Reference(FormId),
    Editor,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Leg {
    base: FormId,
    package: FormId,
    target: FormId,
    goal: Pose,
    start: Pose,
    // A final approach exists only after a validated load-door crossing.
    exit: Option<(FormId, FormId, Pose)>,
    end: Pose,
}

impl Leg {
    fn continuation(mut self, source: FormId, mut visited: Vec<FormId>, departed: f64) -> Trip {
        visited.push(source);
        self.start = self.end;
        self.exit = None;
        self.end = self.goal;
        Trip { leg: self, departed, visited }
    }
}

/// Only a pending trip is saved. Rebuild indices from the restoring load order.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Trip {
    leg: Leg,
    departed: f64,
    visited: Vec<FormId>,
}

#[cfg(test)]
mod tests {
    use super::hours_crossed;

    #[test]
    fn same_hour_bucket_a_day_later_crosses_every_hour() {
        // 22.9 -> 22.4 on the next day: 23 whole hours and a half elapsed.
        assert_eq!(hours_crossed(0, 22, (23, 22)), 24);
        assert_eq!(hours_crossed(0, 22, (24, 22)), 24);
    }

    #[test]
    fn ordinary_steps_cross_the_hours_between() {
        assert_eq!(hours_crossed(5, 22, (5, 22)), 0);
        assert_eq!(hours_crossed(5, 22, (6, 23)), 1);
        assert_eq!(hours_crossed(5, 22, (7, 0)), 2);
        assert_eq!(hours_crossed(5, 22, (40, 5)), 24);
    }

    #[test]
    fn t98_low_travel_cache_updates_on_package_list_change() {
        let mut idx = super::Index::default();
        let actor = super::FormId(0x9801);
        idx.bucket(actor, true, (1 << 8) | (1 << 18));
        assert!(idx.boundaries[8].contains(&actor));
        assert!(idx.boundaries[18].contains(&actor));
        assert!(!idx.boundaries[12].contains(&actor));
        // Unchanged call is an exact no-op.
        idx.bucket(actor, true, (1 << 8) | (1 << 18));
        assert!(idx.boundaries[8].contains(&actor));
        // Mutated hours immediately move the actor to the new buckets.
        idx.bucket(actor, true, 1 << 12);
        assert!(!idx.boundaries[8].contains(&actor));
        assert!(!idx.boundaries[18].contains(&actor));
        assert!(idx.boundaries[12].contains(&actor));
        // Dropping Travel removes all boundaries.
        idx.bucket(actor, false, 1 << 12);
        assert!(idx.boundaries.iter().all(|b| !b.contains(&actor)));
    }
}

/// Immutable ESM fields pre-validated once per placed `DOOR -> DOOR` teleport pair so
/// `static_exit` avoids repeated `placed.get`, `forms.sig`, `form_script`, and `teleport_cell`
/// lookups on untouched doors while still checking all live runtime state authoritatively.
#[derive(Clone, Copy)]
struct PrecheckedDoor {
    door: FormId,
    partner: FormId,
    base: FormId,
    partner_base: FormId,
    approach: Pose,
    end: Pose,
    /// `true` when neither door nor partner is initially disabled or has an enable/activate
    /// parent, so `world.peek(id).is_none()` immediately certifies `present && cell && base`.
    untouched_fast_ok: bool,
}

#[derive(Default)]
pub(crate) struct Index {
    // Topology readiness is independent of the in-session scheduling phase.
    // Before the first scan after a resume, only the resident queues are warm.
    ready: bool,
    residents: VecDeque<FormId>,
    moving: VecDeque<FormId>,
    queued: BTreeSet<FormId>,
    // Schedule buckets are hints only. Re-read live PKID and script priorities
    // at dispatch. A rotating background slice also catches changed packages.
    boundaries: [BTreeSet<FormId>; 24],
    /// Cached `(has_travel, hours_mask)` per actor so unchanged residents skip mutating
    /// all 24 `boundaries` BTreeSets on every periodic scan.
    actor_travel_cache: HashMap<FormId, (bool, u32)>,
    last_hour: Option<(i64, usize)>,
    due: BTreeSet<FormId>,
    /// All placed teleport refs per `src_space` (retained for exact fallback when a
    /// reachable space neighborhood's total exit count exceeds `EDGE_BUDGET`).
    exits: HashMap<FormId, Vec<FormId>>,
    /// Total count of placed teleport refs per `src_space` (`exits[space].len()`).
    total_exits_by_space: HashMap<FormId, usize>,
    /// Static `DOOR -> DOOR` `XTEL` refs grouped by `(src_space, dst_space)`.
    by_space_dest: HashMap<(FormId, FormId), Vec<FormId>>,
    /// Pre-validated immutable metadata for placed `DOOR -> DOOR` exits (populated on index build).
    prechecked_doors: HashMap<FormId, PrecheckedDoor>,
    /// Unique static destination spaces reachable in 1 `XTEL` hop from `src_space`.
    out_neighbors: HashMap<FormId, Vec<FormId>>,
    /// Unique static source spaces having at least one `XTEL` edge into `dst_space`.
    reverse_by_dest: HashMap<FormId, Vec<FormId>>,
}

impl Index {
    fn bucket(&mut self, actor: FormId, travel: bool, hours: u32) {
        if self.actor_travel_cache.get(&actor).copied() == Some((travel, hours)) {
            return;
        }
        self.actor_travel_cache.insert(actor, (travel, hours));
        for (h, bucket) in self.boundaries.iter_mut().enumerate() {
            if travel && hours & (1 << h) != 0 {
                bucket.insert(actor);
            } else {
                bucket.remove(&actor);
            }
        }
    }
}

/// Hour boundaries passed between two scans. Hours skipped by waiting share one
/// evaluation at the new time. A whole day later in the same hour passed all 24.
fn hours_crossed(before: i64, previous: usize, stamp: (i64, usize)) -> usize {
    let elapsed = stamp.0.saturating_sub(before);
    if !(0..24).contains(&elapsed) || (elapsed > 0 && stamp.1 == previous) {
        24
    } else {
        (stamp.1 + 24 - previous) % 24
    }
}

fn distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1]).hypot(a[2] - b[2])
}

impl Game<'_> {
    /// Resume only the bounded scheduler of an immediate standalone round trip.
    /// The destination still has to build its own door graph. A cold disk load
    /// never has a predecessor to supply this phase.
    pub(crate) fn resume_low_travel(&mut self, previous: &mut Self) {
        if !self.is_oblivion() || !self.cfg.headless_packages
            || !self.cfg.package_interval.is_some_and(|s| s.is_finite() && s > 0.)
            || self.data.headless_navigation.is_none() || self.cfg != previous.cfg
            || !std::ptr::eq(self.data, previous.data)
            || !std::ptr::eq(self.world.forms, previous.world.forms)
            || !std::ptr::eq(self.world.placed, previous.world.placed)
            || !self.coop_cells.is_empty() || !previous.coop_cells.is_empty()
            || self.frame != previous.frame || self.time != previous.time
            || self.low_travel.ready || !self.low_travel.residents.is_empty()
        {
            return;
        }
        let old = &previous.low_travel;
        let Some(actors) = self.world.placed.actor_refs() else { return };
        // Each periodic scan rotates this sorted roster. Never adopt stale
        // members, duplicates or a queue with a missing participant.
        let Some(&front) = old.residents.front() else { return };
        let Ok(start) = actors.binary_search(&front) else { return };
        let roster = actors[start..].iter().chain(&actors[..start]).copied()
            .filter(|&id| id != FormId::PLAYER_REF);
        if !roster.eq(old.residents.iter().copied())
            || old.moving.len() != old.queued.len()
            || old.moving.iter().copied().collect::<BTreeSet<_>>() != old.queued
            || old.queued.iter().chain(&old.due).any(|id| *id == FormId::PLAYER_REF || actors.binary_search(id).is_err())
        {
            return;
        }

        // Retain fresh work from restore, including enable and move edges
        // that occurred before there was a ready index to receive them.
        let mut fresh = std::mem::take(&mut self.low_travel.due);
        for &id in &old.residents {
            if self.present(id) != previous.present(id) || self.travel_pose(id) != previous.travel_pose(id)
                || self.travel_hours(id) != previous.travel_hours(id)
            {
                fresh.insert(id);
            }
        }
        let Index { residents, moving, queued, boundaries, actor_travel_cache, last_hour, mut due, .. } =
            std::mem::take(&mut previous.low_travel);
        due.append(&mut fresh);
        self.low_travel = Index {
            residents, moving, queued, boundaries, actor_travel_cache, last_hour, due,
            ..Index::default()
        };
    }

    // Script moves and enable edges can happen between two clock boundaries.
    pub(crate) fn queue_travel_check(&mut self, id: FormId) {
        if (self.low_travel.ready || !self.low_travel.residents.is_empty())
            && id != FormId::PLAYER_REF
            && self
                .world
                .placed
                .get(id)
                .is_some_and(|r| matches!(&r.sig, b"ACHR" | b"ACRE"))
        {
            self.low_travel.due.insert(id);
        }
    }

    pub(crate) fn handoff_travel(&mut self) {
        // A loaded controller owns the next movement, even on a brief visit.
        for actor in self.running_package_actors(|_| true) {
            if self.extra.get(&actor).is_some_and(|e| e.low_trip.is_some())
                && !self.owns_unloaded_trip(actor)
            {
                self.extra.entry(actor).or_default().low_trip = None;
            }
        }
    }

    pub(super) fn travel_deleted(&self, id: FormId) -> bool {
        self.data
            .form_flags
            .get(&id)
            .is_some_and(|f| f & fnv_esm::raw::record_flags::DELETED != 0)
    }

    pub(super) fn travel_space(&self, cell: FormId) -> FormId {
        self.world.placed.world_of(cell).unwrap_or(cell)
    }

    pub(super) fn travel_pose(&self, id: FormId) -> Option<Pose> {
        let (pos, heading) = match self.world.peek(id) {
            Some(s) => (s.pos, s.rot[2]),
            None => {
                let p = self.world.placed.get(id)?;
                (p.pos, p.rot[2])
            }
        };
        let cell = self.cell_of(id)?;
        (pos.iter().all(|v| v.is_finite()) && heading.is_finite()).then_some(Pose {
            cell,
            pos,
            heading,
        })
    }

    pub(super) fn destination_pose(&self, actor: FormId, dest: Destination) -> Option<Pose> {
        match dest {
            Destination::Reference(id) => {
                if id == actor || self.travel_deleted(id) || !self.present(id) {
                    return None;
                }
                self.travel_pose(id)
            }
            Destination::Editor => {
                let placed = self.world.placed.get(actor)?;
                if self.travel_deleted(actor)
                    || !placed.pos.iter().all(|v| v.is_finite())
                    || !placed.rot[2].is_finite()
                {
                    return None;
                }
                Some(Pose {
                    cell: placed.cell?,
                    pos: placed.pos,
                    heading: placed.rot[2],
                })
            }
        }
    }

    fn high_process_owns(&self, actor: FormId) -> bool {
        let Some(pose) = self.travel_pose(actor) else {
            return true;
        };
        let grid = self
            .world
            .placed
            .exterior_cell_at(pose.cell, pose.pos)
            .unwrap_or(pose.cell);
        self.loaded_cells.contains(&pose.cell)
            || self.loaded_cells.contains(&grid)
            || self
                .cell_of(FormId::PLAYER_REF)
                .is_some_and(|cell| cell == pose.cell || cell == grid)
    }

    pub(super) fn owns_unloaded_trip(&self, actor: FormId) -> bool {
        self.is_oblivion()
            && self.extra.get(&actor).is_some_and(|e| e.low_trip.is_some())
            && !self.high_process_owns(actor)
    }

    pub(super) fn low_resident(&self, actor: FormId) -> bool {
        !self.high_process_owns(actor)
            && !self.no_low_level_processing(actor)
            && self.resident_can_walk(actor)
    }

    pub(super) fn resident_can_walk(&self, actor: FormId) -> bool {
        !self.oblivion_scripts.companion_arrivals.contains_key(&actor)
            && self.walker_ready(actor)
    }

    pub(super) fn walker_ready(&self, actor: FormId) -> bool {
        self.present(actor)
            && !self.ai_off(actor)
            && !self.is_dead(actor)
            && !self.starts_dead(actor)
            && !self.is_immobile(actor)
            && !self.paralysis_holds(actor)
            && !self.oblivion_world.dlc.staff.frozen_actors.contains(&actor)
            && !self.awareness.state(actor).in_combat()
            && self.combat_target_of(actor).is_none()
            && self.dialogue_actor() != Some(actor)
            && !self
                .extra
                .get(&actor)
                .is_some_and(|e| e.restrained || e.unconscious || e.knocked_out.is_some())
    }

    /// TES4 reference-directed Find without a search area. Object searches
    /// and activation remain the loaded controller's responsibility.
    pub fn find_actor_goal(&self, actor: FormId, def: &crate::package::PackageDef) -> Option<FormId> {
        if def.ty != PackageType::Find || def.location.is_some() || !self.is_oblivion() {
            return None;
        }
        let target = self.package_target(actor, def)?;
        let base = crate::functions::base_of(self, target)?;
        (target != actor
            && super::is_actor_base(self.world.forms, base)
            && !self.travel_deleted(base)
            && !self.travel_deleted(target)
            && self.present(target)
            && !self.is_dead(target))
            .then_some(target)
    }

    /// TES4 type 9 pairs a dialogue target with a separate meeting
    /// location. Low process owns only the journey to its space.
    pub fn player_meeting_marker(&self, def: &crate::package::PackageDef) -> Option<FormId> {
        use crate::package::TargetKind;
        if !self.is_oblivion() || def.ty != PackageType::Ambush
            || !matches!(def.target?.kind, TargetKind::Reference(Some(FormId::PLAYER_REF)))
        {
            return None;
        }
        let LocationKind::NearReference(marker) = def.location?.kind else { return None };
        marker
    }

    // Only a concrete TES4 marker/participant pair describes a meeting.
    // Keep the marker distinct from the listener, even while the latter moves.
    fn meeting_shape(&self, actor: FormId, def: &crate::package::PackageDef) -> Option<Meeting> {
        use crate::package::TargetKind;
        if !self.is_oblivion() || def.ty != PackageType::Ambush {
            return None;
        }
        let location = def.location?;
        let LocationKind::NearReference(Some(marker)) = location.kind else { return None };
        let target = def.target?;
        let TargetKind::Reference(Some(listener)) = target.kind else { return None };
        let base = self.world.placed.get(marker)?.base;
        if location.radius < 0 || target.count_distance < 0 || listener == actor
            || self.world.forms.sig(base) != Some(*b"STAT") || self.travel_deleted(base)
            || self.travel_deleted(marker) || self.travel_deleted(listener)
        {
            return None;
        }
        if listener != FormId::PLAYER_REF {
            let base = crate::functions::base_of(self, listener)?;
            if target.count_distance == 0 || self.travel_deleted(base)
                || !super::is_actor_base(self.world.forms, base)
            {
                return None;
            }
        }
        Some(Meeting {
            marker, listener, radius: location.radius as f32,
            reach: if target.count_distance == 0 { 320. } else { target.count_distance as f32 },
        })
    }

    pub(super) fn meeting(&self, actor: FormId, def: &crate::package::PackageDef) -> Option<Meeting> {
        let m = self.meeting_shape(actor, def)?;
        (self.present(m.marker) && self.present(m.listener)
            && !self.is_dead(m.listener) && !self.starts_dead(m.listener))
            .then_some(m)
    }

    fn meeting_trip(&self, actor: FormId, def: &crate::package::PackageDef) -> bool {
        if self.cfg.headless_packages && self.data.headless_navigation.is_some() {
            self.meeting(actor, def).is_some()
        } else {
            self.player_meeting_marker(def).is_some()
        }
    }

    /// Whether an actor can travel, and the hours its packages start or end.
    fn travel_hours(&self, actor: FormId) -> (bool, u32) {
        let mut hours = 0u32;
        let mut travel = false;
        for &package in self.package_list_slice(actor) {
            if let Some(def) = self.package_def(&package) {
                travel |= def.ty == PackageType::Travel
                    || self.player_meeting_marker(def).is_some()
                    // Index the shape, not a transient enable/disable state.
                    || (self.cfg.headless_packages && self.data.headless_navigation.is_some()
                        && self.meeting_shape(actor, def).is_some())
                    || (def.ty == PackageType::Find && def.location.is_none()
                        && self.package_target(actor, def).is_some());
                if let start @ 0..=23 = def.schedule.hour {
                    let dur = def.schedule.effective_duration(self.is_oblivion());
                    hours |= 1u32 << start;
                    hours |= 1u32 << ((start as u32 + dur % 24) % 24);
                }
            }
        }
        (travel, hours)
    }

    fn seed_resident(&self, index: &mut Index, actor: FormId) {
        index.residents.push_back(actor);
        let (travel, hours) = self.travel_hours(actor);
        index.bucket(actor, travel, hours);
        if travel || self.extra.get(&actor).is_some_and(|e| e.low_trip.is_some()) {
            index.due.insert(actor);
        }
    }

    /// Ensure the read-only door topology index is built (without running resident scans).
    pub(super) fn ensure_low_travel_index(&mut self) {
        if self.low_travel.ready {
            return;
        }
        // A resumed phase has residents but no topology. Rebuild only the
        // latter, without re-enqueueing every travel-capable resident.
        let mut index = std::mem::take(&mut self.low_travel);
            let resumed = !index.residents.is_empty();
            let placed = self.world.placed;
            let forms = self.world.forms;
            let record_door = |index: &mut Index, id: FormId, p: &fnv_sim::refs::PlacedRef| {
                if let (Some(tp), Some(cell)) = (p.teleport, p.cell) {
                    let src = self.travel_space(cell);
                    index.exits.entry(src).or_default().push(id);
                    *index.total_exits_by_space.entry(src).or_insert(0) += 1;
                    if forms.sig(p.base) == Some(*b"DOOR") {
                        if let Some(partner) = placed
                            .get(tp.door)
                            .filter(|partner| forms.sig(partner.base) == Some(*b"DOOR"))
                        {
                            if let Some(end_cell) = placed.teleport_cell(&tp) {
                                let dst = self.travel_space(end_cell);
                                index.by_space_dest.entry((src, dst)).or_default().push(id);
                                // Pre-validate immutable ESM fields once so runtime `static_exit`
                                // skips repeated static checks on untouched doors.
                                let ok_immutable = |rid: FormId, pr: &fnv_sim::refs::PlacedRef| {
                                    !self.travel_deleted(rid)
                                        && !self.travel_deleted(pr.base)
                                        && pr.cell.is_some_and(|c| !self.travel_deleted(c))
                                        && !self.data.form_script.get(&pr.base).copied().is_some_and(
                                            |s| {
                                                self.travel_deleted(s)
                                                    || self.data.script(s).is_none_or(|u| {
                                                        u.has_block(crate::game::event::ON_ACTIVATE)
                                                    })
                                            },
                                        )
                                };
                                if ok_immutable(id, p)
                                    && ok_immutable(tp.door, partner)
                                    && tp.pos.iter().chain(&tp.rot).all(|v| v.is_finite())
                                    && p.pos.iter().all(|v| v.is_finite())
                                    && p.rot[2].is_finite()
                                {
                                    let untouched = |pr: &fnv_sim::refs::PlacedRef| {
                                        (pr.flags & fnv_esm::edit::INITIALLY_DISABLED) == 0
                                            && pr.enable_parent.is_none()
                                            && !pr.parent_activate_only
                                    };
                                    index.prechecked_doors.insert(
                                        id,
                                        PrecheckedDoor {
                                            door: id,
                                            partner: tp.door,
                                            base: p.base,
                                            partner_base: partner.base,
                                            approach: Pose {
                                                cell,
                                                pos: p.pos,
                                                heading: p.rot[2],
                                            },
                                            end: Pose {
                                                cell: end_cell,
                                                pos: tp.pos,
                                                heading: tp.rot[2],
                                            },
                                            untouched_fast_ok: untouched(p) && untouched(partner),
                                        },
                                    );
                                }
                            }
                        }
                    }
                }
            };
            if let (Some(actor_refs), Some(teleport_refs)) =
                (placed.actor_refs(), placed.indexed_teleport_refs())
            {
                if !resumed {
                    for &id in actor_refs {
                        if id != FormId::PLAYER_REF {
                            self.seed_resident(&mut index, id);
                        }
                    }
                }
                for (cell, doors) in teleport_refs {
                    if !placed.by_cell.contains_key(cell) {
                        continue;
                    }
                    for &id in doors {
                        if let Some(p) = placed.get(id) {
                            record_door(&mut index, id, p);
                        }
                    }
                }
                // Preserve exact FormID order matching `placed.iter()` for `EDGE_BUDGET` parity.
                for doors in index.exits.values_mut() {
                    doors.sort_unstable();
                }
            } else {
                for (&id, p) in placed.iter() {
                    if matches!(&p.sig, b"ACHR" | b"ACRE") && id != FormId::PLAYER_REF {
                        if !resumed {
                            self.seed_resident(&mut index, id);
                        }
                    } else if p.teleport.is_some() {
                        record_door(&mut index, id, p);
                    }
                }
            }
            let mut out_sets: HashMap<FormId, BTreeSet<FormId>> = HashMap::new();
            let mut rev_sets: HashMap<FormId, BTreeSet<FormId>> = HashMap::new();
            for (&(src, dst), doors) in &mut index.by_space_dest {
                doors.sort_unstable();
                doors.dedup();
                out_sets.entry(src).or_default().insert(dst);
                rev_sets.entry(dst).or_default().insert(src);
            }
            index.out_neighbors = out_sets
                .into_iter()
                .map(|(k, v)| (k, v.into_iter().collect()))
                .collect();
            index.reverse_by_dest = rev_sets
                .into_iter()
                .map(|(k, v)| (k, v.into_iter().collect()))
                .collect();
            index.ready = true;
            self.low_travel = index;
    }

    /// Scan unloaded residents. `drain` (a clock jump or wait) handles every actor already
    /// due; the periodic tick stays bounded by the batch size.
    pub(super) fn low_travel_scan(&mut self, drain: bool) {
        let Ok(clock) = self.world.calendar() else {
            return;
        };
        let now = f64::from(clock.days_passed) * 24.;
        if !now.is_finite() || !clock.hour.is_finite() {
            return;
        }
        self.ensure_low_travel_index();
        let hour = clock.hour.rem_euclid(24.).floor() as usize;
        let stamp = (now.floor() as i64, hour);
        let index = &mut self.low_travel;
        if let Some((before, previous)) = index.last_hour.replace(stamp) {
            // Hours skipped by waiting share one evaluation at the new time.
            // Never synthesize events for schedules that expired while away.
            let crossed = hours_crossed(before, previous, stamp);
            for step in 1..=crossed {
                index.due.extend(&index.boundaries[(previous + step) % 24]);
            }
        }
        let mut batch = BTreeSet::new();
        // Reserve at least half of each batch for the fair background scan.
        let moving = if drain { index.moving.len() } else { (BATCH / 4).min(index.moving.len()) };
        let due = if drain { index.due.len() } else { BATCH / 4 };
        for _ in 0..moving {
            if let Some(actor) = index.moving.pop_front() {
                index.queued.remove(&actor);
                batch.insert(actor);
            }
        }
        for _ in 0..due {
            let Some(actor) = index.due.pop_first() else {
                break;
            };
            batch.insert(actor);
        }
        for _ in 0..BATCH.saturating_sub(batch.len()).min(index.residents.len()) {
            let Some(actor) = index.residents.pop_front() else {
                break;
            };
            index.residents.push_back(actor);
            index.due.remove(&actor);
            batch.insert(actor);
        }
        // Scan-scoped actor-independent exit validation cache (dropped at scan return and
        // cleared immediately on any package-script or placement mutation).
        let mut static_exits: HashMap<FormId, Option<(FormId, FormId, Pose, Pose)>> =
            HashMap::new();
        for actor in batch {
            let (travel, hours) = self.travel_hours(actor);
            self.low_travel.bucket(actor, travel, hours);
            if !travel
                && !self.extra.get(&actor).is_some_and(|e| {
                    e.script_package.is_some()
                        || e.current_package.is_some()
                        || e.low_trip.is_some()
                })
            {
                continue;
            }
            let old = if self.extra.get(&actor).is_some_and(|e| e.low_trip.is_some()) {
                self.extra.get_mut(&actor).and_then(|e| e.low_trip.take())
            } else {
                None
            };
            if !self.low_resident(actor) {
                continue;
            }
            if let Err(reason) =
                self.advance_low_travel(actor, now, old, travel, &mut static_exits)
            {
                tracing::trace!(?actor, reason, "deferred unloaded travel");
            }
            if self.extra.get(&actor).is_some_and(|e| e.low_trip.is_some())
                && self.low_travel.queued.insert(actor)
            {
                self.low_travel.moving.push_back(actor);
            }
        }
    }

    fn advance_low_travel(
        &mut self,
        actor: FormId,
        now: f64,
        old: Option<Trip>,
        has_travel: bool,
        static_exits: &mut HashMap<FormId, Option<(FormId, FormId, Pose, Pose)>>,
    ) -> Result<(), &'static str> {
        let extra = self.extra.get(&actor);
        let script = extra.and_then(|e| e.script_package);
        let current = extra.and_then(|e| e.current_package);
        let travel = |g: &Self, p: FormId| {
            g.package_def(&p)
                .is_some_and(|d| d.ty == PackageType::Travel || g.meeting_trip(actor, d) || g.find_actor_goal(actor, d).is_some())
        };
        if !current.is_some_and(|p| travel(self, p))
            && !script.is_some_and(|p| travel(self, p))
            && !has_travel
        {
            return Ok(());
        }
        // Do not start unrelated packages for cold actors merely because
        // their package stack includes an inactive Travel alternative.
        let chosen = if self.package_held(actor).is_some() {
            current
        } else {
            self.select_package(actor)
        };
        if !chosen.is_some_and(|p| travel(self, p)) {
            if current.is_some_and(|p| travel(self, p)) {
                self.set_package(actor, chosen);
                static_exits.clear();
            }
            return Ok(());
        }
        let package = chosen.ok_or("missing package")?;
        if self.travel_deleted(package) {
            return Err("deleted package");
        }
        if script != Some(package)
            && self.package_held(actor).is_none()
            && self.check_package(actor, package) != PackageCheck::Valid
        {
            return Err("inactive schedule");
        }
        let def = self
            .package_def(&package)
            .ok_or("missing package definition")?;
        let find = def.ty == PackageType::Find;
        let handoff = find || self.meeting_trip(actor, def);
        let destination = if find {
            Destination::Reference(self.find_actor_goal(actor, def).ok_or("missing actor")?)
        } else {
            match def.location.map(|l| l.kind) {
                Some(LocationKind::NearReference(Some(id))) => Destination::Reference(id),
                Some(LocationKind::NearEditor) if def.ty == PackageType::Travel && self.is_oblivion() => {
                    Destination::Editor
                }
                _ => return Err("unsupported destination"),
            }
        };
        let target = match destination {
            Destination::Reference(id) => id,
            Destination::Editor => actor,
        };
        let start = self.travel_pose(actor).ok_or("missing origin")?;
        let goal = self.destination_pose(actor, destination).ok_or("missing destination")?;
        let base = crate::functions::base_of(self, actor).ok_or("missing base")?;
        if self.travel_deleted(base)
            || self.travel_deleted(start.cell)
            || self.travel_deleted(goal.cell)
        {
            return Err("deleted participant");
        }
        // Pursuit pays for the approach to a door, not a stationary target.
        // A turn or step in the same destination space cannot reset that clock.
        let previous = old.filter(|t| {
            t.leg.package == package
                && t.leg.base == base
                && t.leg.start == start
                && t.leg.target == target
                && (t.leg.goal == goal
                    || (find && self.travel_space(t.leg.goal.cell) == self.travel_space(goal.cell)))
                && t.departed <= now
                && current == Some(package)
        });
        let visited = previous
            .as_ref()
            .map(|t| t.visited.clone())
            .unwrap_or_default();
        if (handoff || visited.is_empty()) && self.travel_space(start.cell) == self.travel_space(goal.cell) {
            return Err("no cross-space journey");
        }
        if current != Some(package)
            || self
                .extra
                .get(&actor)
                .is_some_and(|e| e.package_invalidated)
        {
            self.set_package(actor, Some(package));
            static_exits.clear();
        }
        // Package begin/change handlers may disable, move or retask the actor.
        if !self.low_resident(actor)
            || (def.ty == PackageType::Ambush && !self.meeting_trip(actor, def))
            || self.travel_pose(actor) != Some(start)
            || self.destination_pose(actor, destination) != Some(goal)
            || crate::functions::base_of(self, actor) != Some(base)
            || !self
                .extra
                .get(&actor)
                .is_some_and(|e| e.current_package == Some(package) && !e.package_goal_met)
        {
            return Err("stale travel");
        }
        let mut leg = Leg {
            base,
            package,
            target,
            goal,
            start,
            exit: None,
            end: goal,
        };
        if self.travel_space(start.cell) != self.travel_space(goal.cell) {
            // Materialize authored inventory before the shared key check.
            let _ = self.world.inventory_mut(actor);
            let (door, partner, approach, landing) =
                self.next_exit(actor, start, goal, &visited, static_exits)?;
            leg.exit = Some((door, partner, approach));
            leg.end = landing;
        }
        let departed = previous
            .filter(|t| t.leg == leg || (find && t.leg.exit == leg.exit))
            .map_or(now, |t| t.departed);
        // [design] One exterior cell per game hour for abstract walking;
        // a positive minimum cost prevents zero-time chains. No speculative
        // transform is published between an approach and its authored landing.
        let approach = leg.exit.map_or(goal.pos, |(_, _, p)| p.pos);
        let hours = f64::from(distance(start.pos, approach).max(1.)) / 4096.;
        if now - departed < hours {
            self.extra.entry(actor).or_default().low_trip = Some(Trip {
                leg,
                departed,
                visited,
            });
            return Ok(());
        }
        let end = leg.end;
        self.set_actor_place(actor, Some(end.cell), end.pos, end.heading)
            .map_err(|_| "placement failed")?;
        static_exits.clear();
        self.moved.insert(actor);
        // Mark the authored cell change for consumers that cache a resident pose.
        if leg.exit.is_some() {
            self.teleported.insert(actor);
        }
        if leg.exit.is_none() {
            // A resident handed off while Travelling must reach There before
            // the at-location action. The XTEL landing alone is not arrival.
            if matches!(destination, Destination::Editor) {
                self.set_ai_phase(actor, Some(super::AiPhase::There));
            }
            self.package_goal_met(actor);
            static_exits.clear();
        } else if handoff && self.travel_space(end.cell) == self.travel_space(goal.cell) {
            // Hand off at the landing. Never stack actors or manufacture a
            // Find activation, greeting or OnPackageDone in low process.
            return Ok(());
        } else if self.low_resident(actor) {
            let mut trip = leg.continuation(self.travel_space(start.cell), visited, now);
            if self.travel_space(end.cell) != self.travel_space(goal.cell) {
                let (door, partner, approach, landing) =
                    self.next_exit(actor, end, goal, &trip.visited, static_exits)?;
                trip.leg.exit = Some((door, partner, approach));
                trip.leg.end = landing;
            }
            self.extra.entry(actor).or_default().low_trip = Some(trip);
        }
        Ok(())
    }

    /// Only after an ordinary NPC teleport. Preserve the crossed space so the
    /// next low scan recognizes a final approach or multi-hop continuation,
    /// even after a cold restore (#154A).
    pub(super) fn continue_from_portal(&mut self, actor: FormId, source: FormId, target: FormId, goal: Pose) {
        let (Some(base), Some(start), Ok(clock)) = (
            crate::functions::base_of(self, actor), self.travel_pose(actor), self.world.calendar(),
        ) else { return };
        let Some(package) = self.extra.get(&actor).and_then(|e| e.current_package) else { return };
        let now = f64::from(clock.days_passed) * 24.;
        let source_space = self.travel_space(source);
        if !now.is_finite()
            || !self.low_resident(actor)
            || self.travel_space(start.cell) == source_space
        {
            return;
        }
        let leg = Leg { base, package, target, goal, start, exit: None, end: start };
        let mut trip = leg.continuation(source_space, Vec::new(), now);
        if self.travel_space(start.cell) != self.travel_space(goal.cell) {
            // Materialize authored inventory before hop-2 key checks (#154A Guardrail #1).
            let _ = self.world.inventory_mut(actor);
            let Ok((door, partner, approach, landing)) =
                self.next_exit(actor, start, goal, &trip.visited, &mut Default::default())
            else {
                return;
            };
            trip.leg.exit = Some((door, partner, approach));
            trip.leg.end = landing;
        }
        self.extra.entry(actor).or_default().low_trip = Some(trip);
        self.queue_travel_check(actor);
    }

    fn static_exit(&self, door: FormId) -> Option<(FormId, FormId, Pose, Pose)> {
        // Ultra-fast path for untouched doors when no runtime SetScript override is active
        // and neither endpoint has runtime world/extra state.
        if let Some(&pre) = self.low_travel.prechecked_doors.get(&door) {
            let closed_gates = &self.oblivion_world.gates.closed_gates;
            if pre.untouched_fast_ok
                && self.world.peek(pre.door).is_none()
                && self.world.peek(pre.partner).is_none()
                && self.extra.get(&pre.door).is_none()
                && self.extra.get(&pre.partner).is_none()
                && (closed_gates.is_empty()
                    || (!closed_gates.contains(&pre.door)
                        && !closed_gates.contains(&pre.partner)))
                && (self.other.scripts.is_empty()
                    || (!self.other.scripts.contains_key(&pre.base)
                        && !self.other.scripts.contains_key(&pre.partner_base)))
            {
                return Some((pre.door, pre.partner, pre.approach, pre.end));
            }
        }
        let placed = self.world.placed;
        let source = placed.get(door)?;
        let tp = source.teleport?;
        let partner = placed.get(tp.door)?;
        for (id, p) in [(door, source), (tp.door, partner)] {
            if self.travel_deleted(id)
                || self.travel_deleted(p.base)
                || !self.present(id)
                || self.cell_of(id) != p.cell
                || p.cell.is_none_or(|cell| self.travel_deleted(cell))
                || crate::functions::base_of(self, id) != Some(p.base)
                || self.activation_refused(id)
                || self.parent_activate_only(id)
                || self.world.forms.sig(p.base) != Some(*b"DOOR")
                || self
                    .other
                    .scripts
                    .get(&p.base)
                    .copied()
                    .unwrap_or_else(|| self.data.form_script.get(&p.base).copied())
                    .is_some_and(|s| {
                        self.travel_deleted(s)
                            || self
                                .data
                                .script(s)
                                .is_none_or(|u| u.has_block(crate::game::event::ON_ACTIVATE))
                    })
            {
                return None;
            }
        }
        if !tp.pos.iter().chain(&tp.rot).all(|v| v.is_finite()) {
            return None;
        }
        let end = Pose {
            cell: placed.teleport_cell(&tp)?,
            pos: tp.pos,
            heading: tp.rot[2],
        };
        Some((door, tp.door, self.travel_pose(door)?, end))
    }

    pub(super) fn permitted_exit(
        &self,
        actor: FormId,
        door: FormId,
        static_exits: &mut HashMap<FormId, Option<(FormId, FormId, Pose, Pose)>>,
    ) -> Option<(FormId, FormId, Pose, Pose)> {
        let edge = (*static_exits
            .entry(door)
            .or_insert_with(|| self.static_exit(door)))?;
        // [design] Unified effective lock policy shared with loaded TES4 NPCs and activation.
        if self.npc_door_locked_against(actor, door) {
            return None;
        }
        Some(edge)
    }

    /// Sound upper bound on total exits expanded by the unpruned BFS up to relative depth
    /// `max_rel_depth` from `origin` (excluding `visited` and `goal_space`). Whenever this
    /// returns `true`, reverse-pruned BFS is mathematically guaranteed never to diverge
    /// from unpruned `EDGE_BUDGET` exhaustion across any sibling.
    fn static_budget_within_cap(
        &self,
        origin: FormId,
        goal_space: FormId,
        visited: &[FormId],
        max_rel_depth: usize,
    ) -> bool {
        let mut seen: BTreeSet<FormId> = visited.iter().copied().collect();
        seen.insert(origin);
        let mut q = VecDeque::from([(origin, 0usize)]);
        let mut sum = 0usize;
        while let Some((space, d)) = q.pop_front() {
            let exits = self
                .low_travel
                .total_exits_by_space
                .get(&space)
                .copied()
                .unwrap_or(0);
            sum = sum.saturating_add(exits);
            if sum > EDGE_BUDGET {
                return false;
            }
            if d >= max_rel_depth {
                continue;
            }
            if let Some(out) = self.low_travel.out_neighbors.get(&space) {
                for &next in out {
                    if next != goal_space && seen.insert(next) {
                        q.push_back((next, d + 1));
                    }
                }
            }
        }
        true
    }

    /// Exact unpruned BFS verification when `next_exit` found a route at `target_depth`
    /// but the static neighborhood exit sum exceeded `EDGE_BUDGET`. Preserves bit-for-bit
    /// identical `EDGE_BUDGET` exhaustion across nearer dead-end siblings while:
    /// - skipping origin doors strictly farther than `(winning_first_dist, winning_first_door)`
    ///   for 2-hop (`target_depth == visited.len() + 1`) journeys (such doors are enqueued
    ///   strictly after the winning 1-hop space and can never affect `EDGE_BUDGET` or `seen`
    ///   before it finishes), and
    /// - skipping non-goal `permitted_exit` calls at the final `target_depth` layer while
    ///   charging each popped space's exact `doors.len()` against `budget`.
    #[allow(clippy::too_many_arguments)]
    fn next_exit_unpruned_at_depth(
        &self,
        actor: FormId,
        start: Pose,
        goal_space: FormId,
        visited: &[FormId],
        target_depth: usize,
        winning_first: (FormId, FormId, Pose, Pose),
        static_exits: &mut HashMap<FormId, Option<(FormId, FormId, Pose, Pose)>>,
    ) -> Result<(FormId, FormId, Pose, Pose), &'static str> {
        let origin = self.travel_space(start.cell);
        let mut seen: BTreeSet<_> = visited.iter().copied().collect();
        seen.insert(origin);
        let mut todo = VecDeque::from([(origin, start, None, visited.len())]);
        let mut budget = EDGE_BUDGET;
        let two_hop_cutoff = (target_depth == visited.len() + 1)
            .then_some((distance(start.pos, winning_first.2.pos), winning_first.0));
        while let Some((space, at, first, depth)) = todo.pop_front() {
            if depth >= HOPS || depth > target_depth {
                continue;
            }
            let Some(doors) = self.low_travel.exits.get(&space) else {
                continue;
            };
            if depth == target_depth {
                budget = budget.checked_sub(doors.len()).ok_or("edge budget")?;
                if let Some(goal_doors) = self.low_travel.by_space_dest.get(&(space, goal_space)) {
                    let mut choices = Vec::new();
                    for &door in goal_doors {
                        if let Some(edge) = self.permitted_exit(actor, door, static_exits) {
                            if self.travel_space(edge.3.cell) == goal_space {
                                choices.push(edge);
                            }
                        }
                    }
                    if !choices.is_empty() {
                        choices.sort_by(|a, b| {
                            distance(at.pos, a.2.pos)
                                .total_cmp(&distance(at.pos, b.2.pos))
                                .then(a.0.cmp(&b.0))
                        });
                        return Ok(first.unwrap_or(choices[0]));
                    }
                }
                continue;
            }
            budget = budget.checked_sub(doors.len()).ok_or("edge budget")?;
            let origin_cutoff = (depth == visited.len()).then_some(two_hop_cutoff).flatten();
            let placed = self.world.placed;
            let mut choices = Vec::new();
            for &door in doors {
                if let Some((max_dist, max_id)) = origin_cutoff {
                    let door_pos = self
                        .world
                        .peek(door)
                        .map(|s| s.pos)
                        .or_else(|| placed.get(door).map(|p| p.pos));
                    if let Some(dp) = door_pos {
                        let d = distance(at.pos, dp);
                        if d.total_cmp(&max_dist).then(door.cmp(&max_id)).is_gt() {
                            continue;
                        }
                    }
                }
                if let Some(edge) = self.permitted_exit(actor, door, static_exits) {
                    if !seen.contains(&self.travel_space(edge.3.cell)) {
                        choices.push(edge);
                    }
                }
            }
            choices.sort_by(|a, b| {
                distance(at.pos, a.2.pos)
                    .total_cmp(&distance(at.pos, b.2.pos))
                    .then(a.0.cmp(&b.0))
            });
            for edge in choices {
                let next = self.travel_space(edge.3.cell);
                if !seen.insert(next) {
                    continue;
                }
                let entry = first.unwrap_or(edge);
                if next == goal_space {
                    return Ok(entry);
                }
                todo.push_back((next, edge.3, Some(entry), depth + 1));
            }
        }
        Err("no authorized route or unresolved activation")
    }

    pub(super) fn next_exit(
        &self,
        actor: FormId,
        start: Pose,
        goal: Pose,
        visited: &[FormId],
        static_exits: &mut HashMap<FormId, Option<(FormId, FormId, Pose, Pose)>>,
    ) -> Result<(FormId, FormId, Pose, Pose), &'static str> {
        self.next_exit_to_space(actor, start, self.travel_space(goal.cell), visited, static_exits)
    }

    pub(super) fn next_exit_to_space(
        &self,
        actor: FormId,
        start: Pose,
        goal_space: FormId,
        visited: &[FormId],
        static_exits: &mut HashMap<FormId, Option<(FormId, FormId, Pose, Pose)>>,
    ) -> Result<(FormId, FormId, Pose, Pose), &'static str> {
        if self.cant_open_doors(actor) {
            return Err("actor cannot use doors");
        }
        let max_rem = HOPS.saturating_sub(visited.len());
        if max_rem == 0 {
            return Err("no authorized route or unresolved activation");
        }
        let origin = self.travel_space(start.cell);

        // Reverse BFS over static DOOR -> DOOR adjacency up to `max_rem - 1` hops so
        // world hubs like Tamriel only inspect doors that can actually reach `goal_space`
        // within the remaining hop budget while preserving exact live authorization,
        // distance tie-breaking, and exact `EDGE_BUDGET` semantics.
        let max_rev = max_rem.saturating_sub(1).min(HOPS - 1);
        let mut goal_dists: HashMap<FormId, u8> = HashMap::new();
        goal_dists.insert(goal_space, 0);
        let mut layers: Vec<Vec<FormId>> = vec![vec![goal_space]];
        for d in 1..=max_rev {
            let mut next_layer = Vec::new();
            for &u in &layers[d - 1] {
                if let Some(preds) = self.low_travel.reverse_by_dest.get(&u) {
                    for &s in preds {
                        if let std::collections::hash_map::Entry::Vacant(v) = goal_dists.entry(s) {
                            v.insert(d as u8);
                            next_layer.push(s);
                        }
                    }
                }
            }
            layers.push(next_layer);
        }

        // Fast O(1) static unreachability guard: every edge accepted by `permitted_exit`
        // is a subset of `by_space_dest`, so if `origin` has no static neighbor within
        // `max_rev` hops of `goal_space`, unpruned BFS is guaranteed to fail too.
        let origin_can_reach = self
            .low_travel
            .out_neighbors
            .get(&origin)
            .is_some_and(|out| out.iter().any(|n| goal_dists.contains_key(n)));
        if !origin_can_reach {
            return Err("no authorized route or unresolved activation");
        }

        let mut seen: BTreeSet<_> = visited.iter().copied().collect();
        seen.insert(origin);
        let mut todo = VecDeque::from([(origin, start, None, visited.len())]);
        let mut budget = EDGE_BUDGET;
        while let Some((space, at, first, depth)) = todo.pop_front() {
            if depth >= HOPS {
                continue;
            }
            let Some(&space_exit_count) = self.low_travel.total_exits_by_space.get(&space) else {
                continue;
            };
            budget = budget.checked_sub(space_exit_count).ok_or("edge budget")?;
            let Some(out) = self.low_travel.out_neighbors.get(&space) else {
                continue;
            };
            let max_next_dist = (HOPS - 1 - depth).min(layers.len().saturating_sub(1));
            let cand_count: usize = layers[..=max_next_dist].iter().map(Vec::len).sum();
            let mut choices = Vec::new();
            if out.len() <= cand_count {
                for &next in out {
                    if seen.contains(&next)
                        || !goal_dists.get(&next).is_some_and(|&d| usize::from(d) <= max_next_dist)
                    {
                        continue;
                    }
                    if let Some(doors) = self.low_travel.by_space_dest.get(&(space, next)) {
                        for &door in doors {
                            if let Some(edge) = self.permitted_exit(actor, door, static_exits) {
                                if !seen.contains(&self.travel_space(edge.3.cell)) {
                                    choices.push(edge);
                                }
                            }
                        }
                    }
                }
            } else {
                for layer in &layers[..=max_next_dist] {
                    for &next in layer {
                        if seen.contains(&next) {
                            continue;
                        }
                        if let Some(doors) = self.low_travel.by_space_dest.get(&(space, next)) {
                            for &door in doors {
                                if let Some(edge) = self.permitted_exit(actor, door, static_exits) {
                                    if !seen.contains(&self.travel_space(edge.3.cell)) {
                                        choices.push(edge);
                                    }
                                }
                            }
                        }
                    }
                }
            }
            choices.sort_by(|a, b| {
                distance(at.pos, a.2.pos)
                    .total_cmp(&distance(at.pos, b.2.pos))
                    .then(a.0.cmp(&b.0))
            });
            for edge in choices {
                let next = self.travel_space(edge.3.cell);
                if !seen.insert(next) {
                    continue;
                }
                let entry = first.unwrap_or(edge);
                if next == goal_space {
                    let rel_depth = depth.saturating_sub(visited.len());
                    if self.static_budget_within_cap(origin, goal_space, visited, rel_depth) {
                        return Ok(entry);
                    }
                    return self.next_exit_unpruned_at_depth(
                        actor,
                        start,
                        goal_space,
                        visited,
                        depth,
                        entry,
                        static_exits,
                    );
                }
                todo.push_back((next, edge.3, Some(entry), depth + 1));
            }
        }
        // Reverse-pruned BFS explores every space capable of reaching `goal_space` within
        // `HOPS` and never charges more budget than unpruned BFS, so if it found no route,
        // unpruned BFS is guaranteed to fail too (avoiding 4,096-door wasted fallback scans).
        Err("no authorized route or unresolved activation")
    }
}
