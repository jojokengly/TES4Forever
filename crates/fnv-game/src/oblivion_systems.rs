//! Oblivion (TES4) Wave 2.4 gameplay systems:
//! - Radiant AI daily schedule evaluation & `PGRD` linked-pathpoint sync
//! - Crime / bounty / guard arrest loop (`PayGold`, `PayFineThief`, `GoToJail`, `ResistArrest`, `Yield`)
//! - Disposition & Speechcraft 4-wedge Persuasion Wheel + Bribe
//! - Tumbler Lockpicking minigame (Very Easy..Very Hard, NeedsKey, Skeleton Key, Auto-Attempt)
//! - Mercantile barter/haggle, Training (`5` sessions/level cap), Sleep/Wait, Horses & Fast Travel
//!
//! Strictly gated to Oblivion (`Game::is_oblivion()` / `HeaderFormat::Tes4`).
//! Fallout: New Vegas and TTW behavior is completely untouched.

use crate::game::Game;
pub use fnv_oblivion::systems::*;
use crate::oblivion_rpg::{
    OblivionSkill, BASE_SKILL_MAX, CLASS_FLAG_GUARD, MAJOR_SKILL_UPS_PER_LEVEL,
};
use crate::oblivion_scripts::GOLD_001;
use crate::package::{Clock, PackageCheck, Schedule};
use fnv_sim::FormId;
use fnv_world::pathgrid::PathGrid;
use std::collections::BTreeSet;

// ============================================================================
// 1. Radiant AI Schedules & PGRD Linked-Pathpoint Integration
// ============================================================================

/// Candidate Oblivion AI package entry for Radiant AI schedule selection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RadiantPackageEntry {
    pub form_id: FormId,
    pub package_type: OblivionPackageType,
    pub schedule: Schedule,
    /// Higher explicit priority wins; equal priorities preserve list order (top-to-bottom).
    pub priority: i32,
    pub must_complete: bool,
    pub once_per_day: bool,
    pub offers_services: bool,
    pub conditions_pass: bool,
}

impl RadiantPackageEntry {
    pub fn is_eligible(&self, clock: &Clock, completed_today: &BTreeSet<FormId>) -> bool {
        if !self.conditions_pass {
            return false;
        }
        if self.once_per_day && completed_today.contains(&self.form_id) {
            return false;
        }
        self.schedule.allows_for(clock, true)
    }
}

/// Evaluates a Radiant AI package list at `clock`, picking the highest-priority
/// eligible package (breaking ties by list order, matching Oblivion's top-to-bottom
/// stack evaluation).
pub fn select_radiant_package<'a>(
    entries: &'a [RadiantPackageEntry],
    clock: &Clock,
    completed_today: &BTreeSet<FormId>,
) -> Option<&'a RadiantPackageEntry> {
    let mut best: Option<&'a RadiantPackageEntry> = None;
    for entry in entries {
        if !entry.is_eligible(clock, completed_today) {
            continue;
        }
        match best {
            None => best = Some(entry),
            Some(cur) if entry.priority > cur.priority => best = Some(entry),
            _ => {}
        }
    }
    best
}

/// Selects the active Oblivion AI package for `actor` from loaded `GameData`
/// using the existing `Game::package_list` / `Game::check_package` pipeline.
///
/// Returns `None` for FNV/TTW games or when no eligible package exists.
pub fn select_actor_oblivion_package(
    game: &mut Game<'_>,
    actor: FormId,
) -> Option<(FormId, OblivionPackageType)> {
    if !game.is_oblivion() {
        return None;
    }
    let list = game.package_list(actor);
    for pkg_id in list {
        if game.oblivion_scripts.completed_daily_packages.contains(&pkg_id) {
            continue;
        }
        if game.check_package(actor, pkg_id) == PackageCheck::Valid {
            let kind = game
                .package_def(&pkg_id)
                .and_then(|def| OblivionPackageType::from_oblivion_code(def.ty.code()))
                .unwrap_or(OblivionPackageType::Wander);
            return Some((pkg_id, kind));
        }
    }
    None
}

/// Applies all script-recorded `EnableLinkedPathPoints` (`0x112A`) and
/// `DisableLinkedPathPoints` (`0x112B`) toggles from `game.oblivion_scripts`
/// onto `grid`. Returns the total number of point enable flags changed.
pub fn apply_linked_pathpoint_states(game: &Game<'_>, grid: &mut PathGrid) -> usize {
    if !game.is_oblivion() {
        return 0;
    }
    let mut changed = 0usize;
    for (&reference, &enabled) in &game.oblivion_scripts.linked_pathpoints_enabled {
        changed = changed.saturating_add(grid.set_linked_points_enabled(reference.0, enabled));
    }
    changed
}

// ============================================================================
// 2. Crime / Bounty / Guard Arrest Loop
// ============================================================================


/// Returns `true` when `actor`'s class has `CLASS_FLAG_GUARD` set (`GameData::class_flags`).
pub fn is_guard_actor(game: &Game<'_>, actor: FormId) -> bool {
    if !game.is_oblivion() {
        return false;
    }
    let base = game.world.placed.get(actor).map(|p| p.base).unwrap_or(actor);
    let Some(class_id) = game.data.actors.get(&base).and_then(|d| d.class) else {
        return false;
    };
    let flags = game.data.class_flags.get(&class_id).copied().unwrap_or(0);
    flags & CLASS_FLAG_GUARD != 0
}

/// Tracks a stolen item count on canonical `Game` crime state (`oblivion_scripts.stolen_items`
/// and `oblivion_world.stolen_inventory`) so arrest confiscation strips stolen goods cleanly.
pub fn record_stolen_item(game: &mut Game<'_>, item: FormId, count: i32) {
    if !game.is_oblivion() || count <= 0 {
        return;
    }
    let entry = game.oblivion_scripts.stolen_items.entry(item).or_insert(0);
    *entry = entry.saturating_add(count);
    game.oblivion_world.stolen_inventory.add(item, count as u32);
}

/// Witnesses a crime, updates `crime_gold` and faction crime counters, and returns
/// the player's new total bounty. No-op returning `0` on FNV/TTW.
pub fn report_crime(
    game: &mut Game<'_>,
    kind: CrimeKind,
    item_value: i32,
    faction: Option<FormId>,
) -> i32 {
    if !game.is_oblivion() {
        return 0;
    }
    let added = kind.bounty(item_value);
    game.oblivion_scripts.crime_gold = game.oblivion_scripts.crime_gold.saturating_add(added).max(0);
    if let Some(f) = faction.filter(|&fid| game.data.sig(fid).is_some_and(|s| &s == b"FACT")) {
        match kind {
            CrimeKind::Murder => {
                game.oblivion_scripts.faction_murder.insert(f, 1);
            }
            CrimeKind::Assault => {
                game.oblivion_scripts.faction_attack.insert(f, 1);
            }
            CrimeKind::Theft | CrimeKind::Pickpocket | CrimeKind::HorseTheft => {
                game.oblivion_scripts.faction_steal.insert(f, 1);
            }
            CrimeKind::Trespass | CrimeKind::Jailbreak => {}
        }
    }
    game.oblivion_scripts.crime_gold
}

/// Canonical crime reporting with an explicit bounty amount and `Begin OnAlarm` (`0x000D`)
/// witness dispatch (used for horse theft and theft notes carrying resolved item values).
/// Only records `faction_*` flags when `faction` is an actual `FACT` record (`B139`).
pub fn report_crime_with_alarm_value(
    game: &mut Game<'_>,
    kind: CrimeKind,
    criminal: FormId,
    explicit_bounty: i32,
    faction: Option<FormId>,
    witnesses: &[FormId],
) -> i32 {
    if !game.is_oblivion() {
        return 0;
    }
    let added = explicit_bounty.max(0);
    game.oblivion_scripts.crime_gold = game.oblivion_scripts.crime_gold.saturating_add(added).max(0);
    if let Some(f) = faction.filter(|&fid| game.data.sig(fid).is_some_and(|s| &s == b"FACT")) {
        match kind {
            CrimeKind::Murder => {
                game.oblivion_scripts.faction_murder.insert(f, 1);
            }
            CrimeKind::Assault => {
                game.oblivion_scripts.faction_attack.insert(f, 1);
            }
            CrimeKind::Theft | CrimeKind::Pickpocket | CrimeKind::HorseTheft => {
                game.oblivion_scripts.faction_steal.insert(f, 1);
            }
            CrimeKind::Trespass | CrimeKind::Jailbreak => {}
        }
    }
    let code = kind.alarm_code();
    for &witness in witnesses {
        if !game.is_dead(witness) && !game.extra.get(&witness).is_some_and(|e| e.ignore_crime) {
            let _ = game.dispatch_on_alarm(witness, code, criminal);
        }
    }
    game.oblivion_scripts.crime_gold
}

/// Canonical crime reporting with `Begin OnAlarm` (`0x000D`) witness dispatch.
/// Updates bounty/faction counters and fires `Game::dispatch_on_alarm` for every witness.
pub fn report_crime_with_alarm(
    game: &mut Game<'_>,
    kind: CrimeKind,
    criminal: FormId,
    item_value: i32,
    faction: Option<FormId>,
    witnesses: &[FormId],
) -> i32 {
    let added = kind.bounty(item_value);
    report_crime_with_alarm_value(game, kind, criminal, added, faction, witnesses)
}


/// Skills eligible for Oblivion prison skill loss (all 21 EXCEPT `Alchemy`,
/// `Security`, and `Sneak`).
pub const fn is_jail_loss_eligible(skill: OblivionSkill) -> bool {
    !matches!(skill, OblivionSkill::Alchemy | OblivionSkill::Security | OblivionSkill::Sneak)
}

fn next_lcg(state: &mut u64) -> u64 {
    *state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
    *state
}


/// [documented: 2006 GOG GOTY 1.2.0416 Oblivion.esm DOOR 0x00000004
/// PrisonMarker; CS Wiki GoToJail]. The reserved base identifies a marker,
/// while the winning reference supplies its cell, transform and XTEL.
const PRISON_MARKER: FormId = FormId(0x0000_0004);

/// Whether `base` is the reserved engine prison marker base (`PRISON_MARKER`).
pub fn is_prison_marker_base(base: FormId) -> bool {
    base == PRISON_MARKER
}

fn exterior_cell(game: &Game<'_>, cell: FormId) -> bool {
    game.data.cells.get(&cell).map_or_else(
        || game.world.placed.cell_world.contains_key(&cell),
        |def| !def.interior,
    )
}

/// Resolve the crime scene into map coordinates. Interior coordinates are
/// local to each CELL. Prefer the nearest live exit on each level and
/// follow XTEL landings through nested interiors without crossing cycles.
pub fn crime_exterior(game: &Game<'_>, cell: FormId, pos: [f32; 3]) -> Option<(FormId, [f32; 3])> {
    if !game.is_oblivion() {
        return None;
    }
    let refs = game.world.placed;
    let mut queue = std::collections::VecDeque::from([(cell, pos)]);
    let mut seen = BTreeSet::from([cell]);
    while let Some((cell, at)) = queue.pop_front() {
        if let Some(world) = refs.world_of(cell) {
            return Some((world, at));
        }
        let mut exits: Vec<_> = refs
            .by_cell
            .get(&cell)
            .into_iter()
            .flatten()
            .filter_map(|&id| {
                let r = refs.get(id)?;
                let tp = r.teleport?;
                if game.cell_of(id) != Some(cell)
                    || !game.present(id)
                    || !game.present(tp.door)
                    || game.world.forms.sig(r.base) != Some(*b"DOOR")
                    || !tp.pos.iter().all(|v| v.is_finite())
                {
                    return None;
                }
                let dest = game.cell_of(tp.door)?;
                let p = game.world.peek(id).map_or(r.pos, |s| s.pos);
                let dist = map_distance(p, at);
                Some((dist, id, dest, tp.pos))
            })
            .collect();
        exits.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        for (_, _, dest, landing) in exits {
            if seen.insert(dest) {
                queue.push_back((dest, landing));
            }
        }
    }
    None
}

fn map_distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

fn map_root(game: &Game<'_>, mut world: FormId) -> Option<FormId> {
    let parents = &game.world.placed.world_parents;
    for _ in 0..=parents.len() {
        let Some(&parent) = parents.get(&world) else {
            return Some(world);
        };
        world = parent;
    }
    None
}

#[derive(Clone, Copy, PartialEq)]
enum PrisonDestination {
    Intake,
    Exterior,
    OccupiedExit,
}

fn prison_marker(game: &Game<'_>, destination: PrisonDestination) -> Option<(FormId, [f32; 3], f32)> {
    let refs = game.world.placed;
    let player = game.world.peek(FormId::PLAYER_REF);
    let current = player.and_then(|p| p.cell);
    let exterior = destination != PrisonDestination::Intake;
    let preferred = game.oblivion_scripts.jail_cell_override;
    let owner = current
        .and_then(|cell| game.cell_ownership(cell))
        .map(|o| o.owner);
    let distance = |pos: [f32; 3]| {
        player.map_or(0., |p| {
            pos.iter()
                .zip(p.pos)
                .map(|(x, y)| (x - y).powi(2))
                .sum::<f32>()
        })
    };
    let marker = |r: &fnv_sim::refs::PlacedRef| {
        if r.base != PRISON_MARKER || !game.present(r.id) {
            return None;
        }
        let live = game.world.peek(r.id);
        let cell = live.map_or(r.cell, |s| s.cell)?;
        let pos = live.map_or(r.pos, |s| s.pos);
        let yaw = live.map_or(r.rot, |s| s.rot)[2];
        Some((cell, pos, yaw))
    };
    let linked_exit = |r: &fnv_sim::refs::PlacedRef| {
        let tp = r.teleport?;
        let (cell, _, _) = marker(refs.get(tp.door)?)?;
        // XTEL specifies the landing transform separately from the door.
        exterior_cell(game, cell).then_some((cell, tp.pos, tp.rot[2]))
    };
    if exterior {
        // Stay with the jail the player actually occupied. PayFine can run
        // outside jail, in which case use the nearest available exit.
        if let Some(exit) = refs
            .refs
            .values()
            .filter_map(|r| {
                let (cell, pos, _) = marker(r)?;
                if Some(cell) != current || exterior_cell(game, cell) {
                    return None;
                }
                Some((distance(pos), r.id, linked_exit(r)?))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)))
        {
            return Some(exit.2);
        }
    }
    if destination == PrisonDestination::OccupiedExit {
        return None;
    }
    // Outside an occupied jail, compare *paired exit landings* in the
    // same map family. An indoor marker's own position cannot be ranked
    // against a street, or even against another interior.
    if let Some((world, at)) = current
        .zip(player)
        .and_then(|(cell, p)| crime_exterior(game, cell, p.pos))
    {
        let root = map_root(game, world)?;
        if preferred.is_none() || exterior {
            let best = refs
                .refs
                .values()
                .filter_map(|r| {
                    let intake = marker(r)?;
                    if exterior_cell(game, intake.0) {
                        return None;
                    }
                    let exit = linked_exit(r)?;
                    let exit_world = refs.world_of(exit.0)?;
                    if map_root(game, exit_world) != Some(root) {
                        return None;
                    }
                    let marker_owner = game.ownership(r.id).map(|o| o.owner);
                    let foreign = owner.is_some() && marker_owner != owner;
                    let dist = map_distance(at, exit.1);
                    if !dist.is_finite() || !exit.2.is_finite() {
                        return None;
                    }
                    Some((foreign, dist, r.id, if exterior { exit } else { intake }))
                })
                .min_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)).then(a.2.cmp(&b.2)));
            if let Some(found) = best {
                return Some(found.3);
            }
            // A standalone marker may serve as an exit in a custom world.
            // A broken link must not silently become a standalone marker.
            if !exterior {
                return None;
            }
            return refs
                .refs
                .values()
                .filter_map(|r| {
                    let exit = marker(r)?;
                    if r.teleport.is_some() || refs.world_of(exit.0) != Some(world) {
                        return None;
                    }
                    let d = map_distance(at, exit.1);
                    d.is_finite().then_some((d, r.id, exit))
                })
                .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)))
                .map(|m| m.2);
        }
    } else if preferred.is_none()
        && refs
            .cell_world
            .values()
            .any(|w| Some(w) != refs.cell_world.values().next())
    {
        // No exterior context and multiple possible jurisdictions.
        return None;
    }
    refs.refs
        .values()
        .filter_map(|r| {
            let (cell, pos, yaw) = marker(r)?;
            if exterior_cell(game, cell) != exterior
                || (!exterior && preferred.is_some_and(|id| id != cell))
            {
                return None;
            }
            let marker_owner = r
                .owner
                .or_else(|| game.cell_ownership(cell).map(|o| o.owner));
            let foreign = !exterior && owner.is_some() && marker_owner != owner;
            let from_outside = !exterior && current.is_some_and(|c| exterior_cell(game, c));
            let exit = from_outside.then(|| linked_exit(r)).flatten();
            let rank = (foreign, from_outside && exit.is_none());
            Some((
                rank,
                distance(exit.map_or(pos, |dest| dest.1)),
                r.id,
                (cell, pos, yaw),
            ))
        })
        .min_by(|a, b| {
            a.0.cmp(&b.0)
                .then_with(|| a.1.total_cmp(&b.1))
                .then(a.2.cmp(&b.2))
        })
        .map(|entry| entry.3)
}

/// Only the occupied jail's own paired marker qualifies for direct bed release.
/// Project a persistent exterior marker to the physical landing cell as put_ref does.
pub(crate) fn occupied_prison_exit(game: &Game<'_>) -> Option<(FormId, [f32; 3], f32)> {
    let here = game.cell_of(FormId::PLAYER_REF)?;
    if exterior_cell(game, here) || game.world.forms.sig(here) != Some(*b"CELL")
        || game.oblivion_scripts.jail_cell_override.is_some_and(|id| id != here)
    {
        return None;
    }
    let (cell, pos, yaw) = prison_marker(game, PrisonDestination::OccupiedExit)?;
    if !pos.iter().all(|v| v.is_finite()) || !yaw.is_finite() {
        return None;
    }
    let refs = game.world.placed;
    let landing = refs.exterior_cell_at(cell, pos)?;
    (refs.world_of(landing) == refs.world_of(cell) && exterior_cell(game, landing))
        .then_some((landing, pos, yaw))
}

pub fn resolve_prison_exterior_destination(game: &Game<'_>) -> Option<(FormId, [f32; 3], f32)> {
    prison_marker(game, PrisonDestination::Exterior)
}

/// Teleports the player to the hold's prison exterior marker on `Pay Gold` (`B44`).
pub fn teleport_player_to_prison_exterior(game: &mut Game<'_>) -> bool {
    let Some((cell, pos, rot_z)) = resolve_prison_exterior_destination(game) else {
        return false;
    };
    crate::functions::refs::put_ref(
        game,
        FormId::PLAYER_REF,
        Some(cell),
        pos,
        Some([0.0, 0.0, rot_z]),
    );
    true
}

/// Confiscates all tracked stolen items from `FormId::PLAYER_REF` into the canonical
/// `game.oblivion_world.evidence_chest`, returning the number of confiscated item stacks.
pub fn confiscate_stolen_to_evidence(game: &mut Game<'_>) -> usize {
    if !game.is_oblivion() { return 0; }
    let mut merged: std::collections::BTreeMap<FormId, i32> =
        std::mem::take(&mut game.oblivion_scripts.stolen_items);
    for (item, cnt) in game.oblivion_world.stolen_inventory.take_all() {
        let entry = merged.entry(item).or_insert(0);
        *entry = (*entry).max(i32::try_from(cnt).unwrap_or(i32::MAX));
    }
    let mut confiscated = std::collections::BTreeMap::new();
    for (item, count) in merged {
        let have = game.world.item_count(FormId::PLAYER_REF, item).unwrap_or(0);
        let take = count.min(have);
        if take <= 0 { continue; }
        // Preserve both theft ledgers while protection is in force. A
        // script can lift it later without laundering the carried stack.
        let removed = if game.world.is_quest_item(item) {
            0
        } else {
            game.world.remove_item(FormId::PLAYER_REF, item, take).unwrap_or(0)
        };
        if removed > 0 {
            confiscated.insert(item, removed as u32);
        }
        record_stolen_item(game, item, take - removed);
    }
    let removed_stacks = confiscated.len();
    if !confiscated.is_empty() {
        game.oblivion_world.evidence_chest.store(confiscated);
    }
    removed_stacks
}

pub fn resolve_jail_destination(game: &Game<'_>) -> Option<(FormId, [f32; 3], f32)> {
    prison_marker(game, PrisonDestination::Intake)
}

/// Canonical Oblivion jail entry point shared by `OP_GOTO_JAIL` (`0x107E`) and
/// `resolve_arrest(..., ArrestChoice::GoToJail, ...)`.
/// Sets `player_in_jail = true`, clears `crime_gold`, confiscates stolen items into
/// `game.oblivion_world.evidence_chest`, teleports player to prison when a jail cell is
/// resolved, records the sentence for time advancement on release,
/// and applies `1` skill point loss per day served (max `10`) (`B44`).
pub fn send_player_to_jail(game: &mut Game<'_>, rng_seed: u64) -> ArrestOutcome {
    if !game.is_oblivion() {
        return ArrestOutcome::NotOblivion;
    }
    let bounty = game.oblivion_scripts.crime_gold.max(0);
    // Idempotency guard: if a duplicate arrest trigger fires when bounty is already cleared
    // and the player is already in jail, do not double-sentence (`B44`).
    if bounty == 0 && game.oblivion_scripts.player_in_jail {
        return ArrestOutcome::WentToJail {
            days_served: 0,
            bounty_cleared: 0,
            skills_lost: Vec::new(),
            stolen_confiscated: 0,
        };
    }
    let days_mod = game
        .world
        .setting_f32("iCrimeDaysInPrisonMod")
        .map(|v| v.round() as i32)
        .unwrap_or(100)
        .max(1) as u32;
    let days_served = ((bounty.max(1) as u32).saturating_add(days_mod - 1)) / days_mod;
    let days_served = days_served.max(1);
    let stolen_confiscated = confiscate_stolen_to_evidence(game);
    game.oblivion_scripts.crime_gold = 0;
    game.oblivion_scripts.player_in_jail = true;
    game.oblivion_scripts.pending_jail_days = days_served;
    game.oblivion_scripts.jailed_count = game.oblivion_scripts.jailed_count.saturating_add(1);
    game.set_actor_yielding(FormId::PLAYER_REF, false);

    if let Some((cell, pos, rot_z)) = resolve_jail_destination(game) {
        crate::functions::refs::put_ref(
            game,
            FormId::PLAYER_REF,
            Some(cell),
            pos,
            Some([0.0, 0.0, rot_z]),
        );
    }

    let mut skills_lost = Vec::new();
    if let Some(obl) = game.player.oblivion.as_mut() {
        // Canonical Oblivion rule: 1 skill point lost per day served, capped at 10 (`B44`)
        // [documented: UESP Oblivion:Crime].
        let losses = (days_served as usize).min(10);
        let mut seed = rng_seed;
        let eligible: Vec<OblivionSkill> = OblivionSkill::ALL
            .into_iter()
            .filter(|&s| is_jail_loss_eligible(s) && obl.skill(s) > 1)
            .collect();
        if !eligible.is_empty() {
            for _ in 0..losses {
                let pick = (next_lcg(&mut seed) as usize) % eligible.len();
                let skill = eligible[pick];
                let idx = skill.index();
                if obl.skills[idx] > 1 {
                    obl.skills[idx] -= 1;
                    skills_lost.push((skill, 1));
                }
            }
        }
    }
    ArrestOutcome::WentToJail {
        days_served,
        bounty_cleared: bounty,
        skills_lost,
        stolen_confiscated,
    }
}

/// Releases an imprisoned Oblivion player after serving their sentence on the jail bed (`B44`):
/// clears `player_in_jail`, clears any jail-cell override and residual bounty, advances
/// `GameDaysPassed` / calendar by the served sentence days (`>= 1.0` day), restores
/// player vitals (sleep recovery), and teleports the player to the hold's prison exterior
/// marker (e.g. Imperial Prison District). Returns `true` when the player was in jail.
pub fn release_player_from_jail(game: &mut Game<'_>) -> bool {
    if !game.is_oblivion() || !game.oblivion_scripts.player_in_jail {
        return false;
    }
    let days_served = std::mem::take(&mut game.oblivion_scripts.pending_jail_days).max(1);
    if game
        .world
        .advance_hours(f64::from(days_served) * 24.0)
        .is_err()
    {
        if let Some((days_id, _)) = game.world.forms.global_by_edid("GameDaysPassed") {
            if let Ok(days) = game.world.global(days_id) {
                let _ = game
                    .world
                    .set_global(days_id, days + f32::from(days_served as u16));
            }
        }
    }
    game.oblivion_scripts.player_in_jail = false;
    game.oblivion_scripts.jail_cell_override = None;
    game.oblivion_scripts.crime_gold = 0;
    sync_oblivion_rest_recovery(game);
    let _ = teleport_player_to_prison_exterior(game);
    true
}

/// Resolves an Oblivion guard arrest dialog choice against canonical `game.oblivion_scripts`,
/// `game.oblivion_world`, and `game.player.oblivion`.
pub fn resolve_arrest(
    game: &mut Game<'_>,
    guard: FormId,
    choice: ArrestChoice,
    disposition: u8,
    guards_nearby: &[FormId],
    rng_seed: u64,
) -> ArrestOutcome {
    if !game.is_oblivion() {
        return ArrestOutcome::NotOblivion;
    }

    let bounty = game.oblivion_scripts.crime_gold.max(0);
    match choice {
        ArrestChoice::PayGold => {
            let have = game.world.item_count(FormId::PLAYER_REF, GOLD_001).unwrap_or(0).max(0);
            if have < bounty {
                return ArrestOutcome::InsufficientGold { owed: bounty, available: have };
            }
            if bounty > 0
                && game.world.remove_item(FormId::PLAYER_REF, GOLD_001, bounty).is_err()
            {
                return ArrestOutcome::InsufficientGold { owed: bounty, available: have };
            }
            let stolen_confiscated = confiscate_stolen_to_evidence(game);
            game.oblivion_scripts.crime_gold = 0;
            game.oblivion_scripts.fines_paid = game.oblivion_scripts.fines_paid.saturating_add(1);
            game.oblivion_scripts.hostile_guards.remove(&guard);
            let _ = teleport_player_to_prison_exterior(game);
            ArrestOutcome::PaidFine {
                gold_paid: bounty,
                stolen_confiscated,
                half_bounty_thief: false,
            }
        }
        ArrestChoice::PayFineThief => {
            let half = bounty / 2;
            let have = game.world.item_count(FormId::PLAYER_REF, GOLD_001).unwrap_or(0).max(0);
            if have < half {
                return ArrestOutcome::InsufficientGold { owed: half, available: have };
            }
            if half > 0
                && game.world.remove_item(FormId::PLAYER_REF, GOLD_001, half).is_err()
            {
                return ArrestOutcome::InsufficientGold { owed: half, available: have };
            }
            game.oblivion_scripts.crime_gold = 0;
            game.oblivion_scripts.stolen_fines_paid =
                game.oblivion_scripts.stolen_fines_paid.saturating_add(1);
            game.oblivion_scripts.hostile_guards.remove(&guard);
            ArrestOutcome::PaidFine {
                gold_paid: half,
                stolen_confiscated: 0,
                half_bounty_thief: true,
            }
        }
        ArrestChoice::GoToJail => {
            game.oblivion_scripts.hostile_guards.remove(&guard);
            send_player_to_jail(game, rng_seed ^ u64::from(guard.0))
        }
        ArrestChoice::ResistArrest => {
            game.set_actor_yielding(FormId::PLAYER_REF, false);
            let mut hostile = Vec::with_capacity(guards_nearby.len() + 1);
            game.oblivion_scripts.hostile_guards.insert(guard);
            hostile.push(guard);
            for &g in guards_nearby {
                if g != guard {
                    game.oblivion_scripts.hostile_guards.insert(g);
                    hostile.push(g);
                }
            }
            // The hostility ledger alone does not initiate combat. Use the
            // normal combat entry so actor restrictions and vetoes still apply.
            for &actor in &hostile {
                game.start_combat(actor, FormId::PLAYER_REF);
            }
            ArrestOutcome::ResistedArrest { hostile_guards: hostile }
        }
        ArrestChoice::Yield => {
            // Stage 4 (100%) Vampires are refused Yield by guards [documented: UESP Oblivion:Vampirism].
            if game.oblivion_world.vampirism.stage
                == crate::oblivion_living_world::VampirismStage::Stage4_100
            {
                game.set_actor_yielding(FormId::PLAYER_REF, false);
                game.oblivion_scripts.hostile_guards.insert(guard);
                return ArrestOutcome::YieldRefused { guard };
            }
            let chance = yield_chance(
                disposition,
                bounty,
                game.oblivion_scripts.fame,
                game.oblivion_scripts.infamy,
            );
            let mut seed = rng_seed ^ 0x5A5A_1234;
            let roll = ((next_lcg(&mut seed) >> 32) as f32) / (u32::MAX as f32);
            if roll <= chance {
                game.set_actor_yielding(FormId::PLAYER_REF, true);
                game.oblivion_scripts.hostile_guards.remove(&guard);
                ArrestOutcome::YieldSucceeded { guard }
            } else {
                game.set_actor_yielding(FormId::PLAYER_REF, false);
                game.oblivion_scripts.hostile_guards.insert(guard);
                ArrestOutcome::YieldRefused { guard }
            }
        }
    }
}

// ============================================================================
// 3. Disposition & Speechcraft Persuasion Wheel
// ============================================================================

/// Awards Speechcraft XP to `game.player.oblivion` when running Oblivion.
pub fn award_speechcraft_xp(game: &mut Game<'_>, xp: f32) -> u8 {
    if !game.is_oblivion() || xp <= 0.0 {
        return 0;
    }
    game.player
        .oblivion
        .as_mut()
        .map_or(0, |obl| obl.add_skill_xp(OblivionSkill::Speechcraft, xp))
}

// ============================================================================
// 4. Tumbler Lockpicking Minigame
// ============================================================================

/// Awards Security XP to `game.player.oblivion` when running Oblivion.
pub fn award_security_xp(game: &mut Game<'_>, xp: f32) -> u8 {
    if !game.is_oblivion() || xp <= 0.0 {
        return 0;
    }
    game.player
        .oblivion
        .as_mut()
        .map_or(0, |obl| obl.add_skill_xp(OblivionSkill::Security, xp))
}

// ============================================================================
// 5. Mercantile Barter / Haggle, Training, Sleep/Wait, Horses & Fast Travel
// ============================================================================

/// Maximum Oblivion training sessions permitted per character level.
pub const MAX_TRAINING_PER_LEVEL: u8 = 5;

/// Attempts one Oblivion training session, enforcing the `5`/level cap, trainer mastery
/// ceiling, and gold cost.
pub fn train_skill(
    game: &mut Game<'_>,
    skill: OblivionSkill,
    trainer_max_level: u8,
) -> TrainingOutcome {
    if !game.is_oblivion() {
        return TrainingOutcome::NotOblivion;
    }
    let used = game.oblivion_scripts.training_sessions_this_level;
    if used >= MAX_TRAINING_PER_LEVEL {
        return TrainingOutcome::LevelCapReached {
            used,
            max: MAX_TRAINING_PER_LEVEL,
        };
    }
    let Some(current_skill) = game.player.oblivion.as_ref().map(|o| o.skill(skill)) else {
        return TrainingOutcome::NotOblivion;
    };
    if current_skill >= BASE_SKILL_MAX {
        return TrainingOutcome::SkillMaxed;
    }
    if current_skill >= trainer_max_level {
        return TrainingOutcome::TrainerCapReached {
            current_skill,
            trainer_max: trainer_max_level,
        };
    }
    let cost = training_cost(current_skill);
    let have = game.world.item_count(FormId::PLAYER_REF, GOLD_001).unwrap_or(0).max(0);
    if have < cost {
        return TrainingOutcome::InsufficientGold {
            cost,
            available: have,
        };
    }

    let _ = game.world.remove_item(FormId::PLAYER_REF, GOLD_001, cost);
    let Some(obl) = game.player.oblivion.as_mut() else {
        return TrainingOutcome::NotOblivion;
    };
    let idx = skill.index();
    obl.skills[idx] = obl.skills[idx].saturating_add(1).min(BASE_SKILL_MAX);
    let gov = skill.governing_attribute().index();
    obl.level_attr_skill_ups[gov] = obl.level_attr_skill_ups[gov].saturating_add(1);
    if obl.is_major_skill(skill) {
        obl.major_skill_ups_since_level = obl.major_skill_ups_since_level.saturating_add(1);
    }
    let new_level = obl.skills[idx];
    game.oblivion_scripts.training_sessions_this_level = used.saturating_add(1);

    TrainingOutcome::Trained {
        skill,
        new_level,
        gold_paid: cost,
        sessions_used: game.oblivion_scripts.training_sessions_this_level,
    }
}

/// TES4 sleep eligibility and payment use the same winning setting.
pub fn major_skill_threshold(game: &Game<'_>) -> u32 {
    match game.world.setting_value("ilevelupskillcount") {
        Some(fnv_sim::settings::Setting::Int(v)) if *v > 0 => *v as u32,
        _ => MAJOR_SKILL_UPS_PER_LEVEL,
    }
}

/// Commit the three choices before publishing to GetLevel and leveled lists.
/// A rejected submission leaves both the menu and training allowance intact.
pub fn commit_sleep_level(game: &mut Game<'_>, chosen: [crate::oblivion_rpg::OblivionAttribute; 3]) -> bool {
    if !game.is_oblivion() || game.menu != Some(crate::game::menus::LEVEL_UP) {
        return false;
    }
    let threshold = major_skill_threshold(game);
    let Some(sheet) = game.player.oblivion.as_mut() else { return false };
    let Ok(result) = sheet.apply_level_up_at(chosen, threshold) else { return false };
    game.player.level = Some(result.new_level as i32);
    game.sync_player_level();
    reset_level_training_cap(game);
    true
}

/// Resets the per-level training session counter (call after completing a Sleep level-up).
pub fn reset_level_training_cap(game: &mut Game<'_>) {
    if game.is_oblivion() {
        game.oblivion_scripts.training_sessions_this_level = 0;
    }
}

/// Advances game time by `request.hours`, regenerates Health/Magicka/Fatigue, and
/// checks readiness against the same setting as the live sleep menu.
pub fn sleep_or_wait(game: &mut Game<'_>, request: SleepWaitRequest) -> SleepWaitResult {
    if !game.is_oblivion() {
        return SleepWaitResult::NotOblivion;
    }
    if request.hostile_nearby {
        return SleepWaitResult::BlockedHostiles;
    }
    if request.in_air_or_water || (request.is_sleep && !request.bed_allows_sleep) || request.hours == 0 {
        return SleepWaitResult::BlockedNotAllowed;
    }

    let hour_global = game.world.forms.global_by_edid("GameHour").map(|(id, _)| id);
    let current_hour = hour_global
        .and_then(|id| game.world.global(id).ok())
        .unwrap_or(8.0);
    let total_hours = current_hour + (request.hours as f32);
    let days_advanced = (total_hours / 24.0).floor().max(0.0) as u32;
    let new_hour = total_hours.rem_euclid(24.0);

    if let Some(id) = hour_global {
        let _ = game.world.set_global(id, new_hour);
    }
    if days_advanced > 0 {
        if let Some((days_id, _)) = game.world.forms.global_by_edid("GameDaysPassed") {
            if let Ok(days) = game.world.global(days_id) {
                let _ = game.world.set_global(days_id, days + (days_advanced as f32));
            }
        }
    }

    let (mut health_restored, mut magicka_restored, mut fatigue_restored) = (0.0, 0.0, 0.0);
    let threshold = major_skill_threshold(game);
    let mut ready_to_level_up = false;
    if let Some(obl) = game.player.oblivion.as_mut() {
        let h_before = obl.health;
        let m_before = obl.magicka;
        let f_before = obl.fatigue;
        let max_m = obl.max_magicka();
        let max_f = obl.max_fatigue();

        if request.is_sleep {
            // Sleeping restores full pools in Oblivion.
            obl.health = obl.max_health;
            obl.magicka = max_m;
            obl.fatigue = max_f;
            ready_to_level_up = obl.major_skill_ups_since_level >= threshold;
        } else {
            // Waiting restores Magicka/Fatigue fully and Health gradually (~1/3 max per hour).
            let h_gain = obl.max_health * (request.hours as f32 * 0.25).min(1.0);
            obl.health = (obl.health + h_gain).min(obl.max_health);
            obl.magicka = max_m;
            obl.fatigue = max_f;
            ready_to_level_up = false;
        }
        health_restored = (obl.health - h_before).max(0.0);
        magicka_restored = (obl.magicka - m_before).max(0.0);
        fatigue_restored = (obl.fatigue - f_before).max(0.0);
    }

    SleepWaitResult::Completed {
        hours_elapsed: request.hours,
        new_hour,
        days_advanced,
        health_restored,
        magicka_restored,
        fatigue_restored,
        ready_to_level_up,
    }
}


/// Grants ownership of a horse to the player in canonical `Game` state.
pub fn own_horse(game: &mut Game<'_>, horse: FormId) {
    if game.is_oblivion() {
        game.oblivion_scripts.owned_horses.insert(horse);
        if let Some(state) = game.oblivion_world.horses.get_mut(&horse) {
            state.owned = true;
        }
    }
}

/// Mounts `horse`, updating canonical `OblivionScriptState`, `OblivionWorldState::horses`,
/// and `other.drivables.horses.mounted`.
pub fn mount_horse(game: &mut Game<'_>, horse: FormId) -> bool {
    if !game.is_oblivion() {
        return false;
    }
    for (id, st) in &mut game.oblivion_world.horses {
        st.mounted = *id == horse;
    }
    game.oblivion_scripts.riding_horse = true;
    game.oblivion_scripts.last_ridden_horse = Some(horse);
    game.other.drivables.horses.mounted = Some(horse);
    true
}

/// Dismounts the player's active horse while keeping `last_ridden_horse` intact.
pub fn dismount_horse(game: &mut Game<'_>) -> bool {
    if !game.is_oblivion() || !game.oblivion_scripts.riding_horse {
        return false;
    }
    for st in game.oblivion_world.horses.values_mut() {
        st.mounted = false;
    }
    game.oblivion_scripts.riding_horse = false;
    game.other.drivables.horses.mounted = None;
    true
}

// ============================================================================
// 6. Phase B Boundary Helpers (Witness / Theft / Guard Yield / Radiant Package)
// ============================================================================

/// Evaluates a theft/pickpocket attempt against the detected witness set:
/// unwitnessed crimes add **0** bounty and fire **0** `OnAlarm` events; witnessed
/// crimes commit bounty, faction counters, and `OnAlarm` through [`report_crime_with_alarm`].
pub fn evaluate_theft_crime(
    game: &mut Game<'_>,
    kind: CrimeKind,
    criminal: FormId,
    item_value: i32,
    faction: Option<FormId>,
    detected_witnesses: &[FormId],
) -> i32 {
    if !game.is_oblivion() {
        return 0;
    }
    let active_witnesses = live_witnesses(game, detected_witnesses);
    if active_witnesses.is_empty() {
        return 0;
    }
    report_crime_with_alarm(game, kind, criminal, item_value, faction, &active_witnesses)
}

/// Settle the amount, owner and witnesses captured together by the crime producer.
pub fn report_crime_note(game: &mut Game<'_>, note: &crate::crime::Note) {
    use crate::crime::{Kind, Note};
    let Note::Crime { kind, victim, seen_by, theft_value, .. } = note else { return };
    let crime = match kind {
        Kind::Pickpocket => return, // Already charged at the pickpocket attempt.
        Kind::Theft | Kind::Lock => CrimeKind::Theft,
        Kind::Trespass => CrimeKind::Trespass,
        Kind::Assault => CrimeKind::Assault,
        Kind::Murder => CrimeKind::Murder,
    };
    // A forced lock carries a theft bounty without transferring an item.
    let owner = if *kind == Kind::Lock { None } else { *victim };
    report_player_incident(game, crime, *theft_value, owner, seen_by);
}

fn live_witnesses(game: &Game<'_>, observers: &[FormId]) -> Vec<FormId> {
    observers.iter().copied()
        .filter(|&w| !game.is_dead(w) && !game.extra.get(&w).is_some_and(|e| e.ignore_crime))
        .collect()
}

/// [TES4] One witnessed player incident can concern several shared factions.
/// Set flags before dispatching alarms, but charge the bounty only once.
pub fn report_player_incident(
    game: &mut Game<'_>,
    crime: CrimeKind,
    value: i32,
    victim: Option<FormId>,
    observers: &[FormId],
) {
    if !game.is_oblivion() {
        return;
    }
    let witnesses = live_witnesses(game, observers);
    if witnesses.is_empty() {
        return;
    }
    if let Some(v) = victim {
        let factions = match game.data.sig(v) {
            Some(s) if &s == b"FACT" => vec![v],
            Some(s) if matches!(&s, b"NPC_" | b"CREA") => {
                // Item ownership may name a base rather than a placed actor.
                let mut ranks: std::collections::BTreeMap<_, _> =
                    game.data.base_factions(v, v).iter().copied().collect();
                ranks.extend(game.base_rank_overrides(v));
                ranks.into_iter().filter_map(|(id, rank)| (rank >= 0).then_some(id)).collect()
            }
            _ => crate::functions::factions_of(game, v),
        };
        for faction in factions {
            if game.data.sig(faction) != Some(*b"FACT")
                || crate::functions::faction_rank(game, FormId::PLAYER_REF, faction) < 0
            {
                continue;
            }
            let flags = match crime {
                CrimeKind::Assault => &mut game.oblivion_scripts.faction_attack,
                CrimeKind::Murder => &mut game.oblivion_scripts.faction_murder,
                CrimeKind::Theft | CrimeKind::Pickpocket | CrimeKind::HorseTheft => &mut game.oblivion_scripts.faction_steal,
                CrimeKind::Trespass | CrimeKind::Jailbreak => break,
            };
            flags.insert(faction, 1);
        }
    }
    report_crime_with_alarm(game, crime, FormId::PLAYER_REF, value, None, &witnesses);
}

/// Unified Phase B guard arrest/yield dispatch wrapper over [`resolve_arrest`].
pub fn dispatch_guard_interaction(
    game: &mut Game<'_>,
    guard: FormId,
    choice: ArrestChoice,
    disposition: u8,
    guards_nearby: &[FormId],
    rng_seed: u64,
) -> ArrestOutcome {
    resolve_arrest(game, guard, choice, disposition, guards_nearby, rng_seed)
}

/// Unified Phase B Radiant AI package selection wrapper over [`select_actor_oblivion_package`].
pub fn select_next_radiant_package(
    game: &mut Game<'_>,
    actor: FormId,
) -> Option<(FormId, OblivionPackageType)> {
    select_actor_oblivion_package(game, actor)
}

// ============================================================================
// 7. B48 — Unified Game <-> OblivionCharacterState Actor-Value Bridge
// ============================================================================

/// [documented: TES4 actor-value enumeration] Only these operations take
/// an AV as their first operand. Console and runtime source already use game codes.
pub(crate) fn wire_av_operation(opcode: u16) -> bool {
    matches!(opcode, 0x100e..=0x1010 | 0x110e | 0x1115 | 0x1181 | 0x1182 | 0x11ef)
}

/// Internal sentinel-free game actor-value codes for TES4 `GetActorValue` conditions
/// and VM queries that have no Fallout counterpart (`B132`).
pub(crate) const TES4_AV_ENCUMBRANCE: u16 = 0x4000 | 11;
pub(crate) const TES4_AV_FAME: u16 = 0x4000 | 38;
pub(crate) const TES4_AV_INFAMY: u16 = 0x4000 | 39;
// TES4 wire index 45 is Blindness. Internal Fallout 45 remains Unarmed.
pub(crate) const TES4_AV_BLINDNESS: u16 = 0x4000 | crate::oblivion_gmst::OblivionActorValue::Blindness as u16;
// TES4 wire index 69 is Vampirism. Internal Fallout 69 remains Variable08.
pub(crate) const TES4_AV_VAMPIRISM: u16 = 0x4000 | crate::oblivion_gmst::OblivionActorValue::Vampirism as u16;

pub(crate) fn wire_av_code(raw: u16) -> Option<u16> {
    use crate::oblivion_gmst::OblivionActorValue;
    use crate::oblivion_rpg::OblivionAv;
    let value = OblivionActorValue::from_tes4_code(raw)?;
    match value {
        OblivionActorValue::Aggression
        | OblivionActorValue::Confidence
        | OblivionActorValue::Energy
        | OblivionActorValue::Responsibility => return value.fnv_counterpart(),
        OblivionActorValue::Encumbrance => return Some(TES4_AV_ENCUMBRANCE),
        OblivionActorValue::Fame => return Some(TES4_AV_FAME),
        OblivionActorValue::Infamy => return Some(TES4_AV_INFAMY),
        _ => {}
    }
    if !matches!(raw, 0..=10 | 12..=32) {
        return None;
    }
    OblivionAv::from_name(value.name()).map(OblivionAv::to_game_av_code)
}

/// Resolves an Oblivion actor-value name (including TES4-only attributes/skills such as
/// `Willpower`, `Speed`, `Personality`, `Magicka`, `Acrobatics`, `Blade`, `Destruction`,
/// `Restoration`, `Athletics`, etc.) to its unified `fnv-game` `u16` code (`B48`).
pub fn oblivion_av_code(name: &str) -> Option<u16> {
    if name.eq_ignore_ascii_case(crate::oblivion_gmst::OblivionActorValue::Blindness.name()) {
        return Some(TES4_AV_BLINDNESS);
    }
    if name.eq_ignore_ascii_case(crate::oblivion_gmst::OblivionActorValue::Vampirism.name()) {
        return Some(TES4_AV_VAMPIRISM);
    }
    crate::oblivion_rpg::OblivionAv::from_name(name).map(|av| av.to_game_av_code())
}

pub(crate) fn wire_av_code_for_op(opcode: u16, raw: u16) -> Option<u16> {
    use crate::oblivion_gmst::OblivionActorValue;
    if OblivionActorValue::from_tes4_code(raw) == Some(OblivionActorValue::Blindness) {
        return matches!(opcode, 0x100e | 0x100f | 0x1115).then_some(TES4_AV_BLINDNESS);
    }
    // [observed: 2006 GOG 1.2.0416 P2_117_AV69_VAMPIRISM] Admit GetAV/CTDA-14, SetAV,
    // and ModAV only; hold unmeasured ForceAV (0x110E) and GetBaseAV (0x1115) closed.
    if OblivionActorValue::from_tes4_code(raw) == Some(OblivionActorValue::Vampirism) {
        return matches!(opcode, 0x100e..=0x1010).then_some(TES4_AV_VAMPIRISM);
    }
    let code = wire_av_code(raw)?;
    // [observed: TES4 SCDA] Scripts compare the carried load (GetAV)
    // with its limit (GetBaseAV). Only the base query uses capacity.
    if opcode == 0x1115 && code == TES4_AV_ENCUMBRANCE {
        return Some(crate::oblivion_rpg::OblivionAv::CarryWeight.to_game_av_code());
    }
    if matches!(code, TES4_AV_ENCUMBRANCE | TES4_AV_FAME | TES4_AV_INFAMY) && opcode != 0x100e {
        return None;
    }
    Some(code)
}

/// Reads an Oblivion actor value for either the player or an NPC (`B48`, `B132`).
/// Returns `Some(value)` when TES4 owns the retrieval; non-player Fame and Infamy
/// return `0.0`.
pub(crate) fn read_oblivion_actor_av(game: &Game<'_>, actor: FormId, code: u16) -> Option<f64> {
    if !game.is_oblivion() {
        return None;
    }
    if actor == FormId::PLAYER_REF {
        return read_oblivion_player_av(game, code);
    }
    match code {
        TES4_AV_ENCUMBRANCE => Some(game.world.inspect_carried_weight(actor).unwrap_or(0.0)),
        TES4_AV_FAME | TES4_AV_INFAMY => Some(0.0),
        _ => None,
    }
}

/// Reads an Oblivion player actor value directly from unified `game.player.oblivion`
/// (with `Game` temporary/carry modifiers folded in) when `game.is_oblivion()` (`B48`).
pub(crate) fn read_oblivion_player_av(game: &Game<'_>, code: u16) -> Option<f64> {
    use crate::oblivion_rpg::OblivionAv;
    if !game.is_oblivion() {
        return None;
    }
    match code {
        TES4_AV_FAME => return Some(f64::from(game.oblivion_scripts.fame)),
        TES4_AV_INFAMY => return Some(f64::from(game.oblivion_scripts.infamy)),
        TES4_AV_ENCUMBRANCE => {
            return Some(game.world.inspect_carried_weight(FormId::PLAYER_REF).unwrap_or(0.0));
        }
        _ => {}
    }
    let av = OblivionAv::from_game_av_code(code)?;
    let obl = game.player.oblivion.as_ref()?;
    let temp = crate::functions::actor::temporary(game, FormId::PLAYER_REF, code);
    let perm_carry = if av == OblivionAv::CarryWeight {
        game.extra
            .get(&FormId::PLAYER_REF)
            .and_then(|e| e.av_permanent.get(&code))
            .copied()
            .unwrap_or(0.0)
    } else {
        0.0
    };
    let temp_dmg = game
        .extra
        .get(&FormId::PLAYER_REF)
        .and_then(|e| e.obl_temp_damage.get(&code))
        .copied()
        .unwrap_or(0.0)
        .min(temp.max(0.0));
    Some(match av {
        OblivionAv::Health => {
            let obl_hp = (f64::from(obl.read_av(av)) + temp - temp_dmg).max(0.0);
            let dmg = game
                .extra
                .get(&FormId::PLAYER_REF)
                .and_then(|e| e.av_damage.get(&crate::actor_values::HEALTH))
                .copied()
                .unwrap_or(0.0);
            let perm = game
                .extra
                .get(&FormId::PLAYER_REF)
                .and_then(|e| e.av_permanent.get(&crate::actor_values::HEALTH))
                .copied()
                .unwrap_or(0.0);
            let fnv_hp = (f64::from(obl.max_health.max(1.0)) + perm + temp - dmg).max(0.0);
            if dmg > 0.0 || perm < 0.0 {
                obl_hp.min(fnv_hp)
            } else {
                obl_hp
            }
        }
        OblivionAv::Magicka | OblivionAv::Fatigue => {
            (f64::from(obl.read_av(av)) + temp - temp_dmg).max(0.0)
        }
        OblivionAv::CarryWeight => f64::from(obl.carry_capacity()) + perm_carry + temp,
        OblivionAv::Attribute(_) | OblivionAv::Skill(_) => f64::from(obl.read_av(av)) + temp,
    })
}

/// Reads the Oblivion player base actor value (used by `GetBaseAV` / `GetPermanentAV`, `B48`).
pub(crate) fn read_oblivion_player_base_av(game: &Game<'_>, code: u16) -> Option<f64> {
    use crate::oblivion_rpg::OblivionAv;
    if !game.is_oblivion() {
        return None;
    }
    let av = OblivionAv::from_game_av_code(code)?;
    let obl = game.player.oblivion.as_ref()?;
    Some(match av {
        OblivionAv::Health => f64::from(obl.max_health.max(1.0)),
        OblivionAv::Magicka => f64::from(obl.max_magicka()),
        OblivionAv::Fatigue => f64::from(obl.max_fatigue()),
        OblivionAv::CarryWeight => f64::from(obl.carry_capacity()),
        OblivionAv::Attribute(attr) => game.player.oblivion_magic.as_ref().map_or_else(
            || f64::from(obl.read_av(av)),
            |state| f64::from(state.attribute_without_timed_slots(obl, attr)),
        ),
        OblivionAv::Skill(_) => f64::from(obl.read_av(av)),
    })
}

/// Synchronizes `SetAV` on `PLAYER_REF` into `game.player.oblivion` and keeps `world`
/// Strength + carry capacity unified (`B48`).
pub(crate) fn sync_oblivion_set_base(game: &mut Game<'_>, actor: FormId, code: u16, v: f64) {
    use crate::oblivion_rpg::{OblivionAttribute, OblivionAv, OblivionCharacterState};
    if !game.is_oblivion() || actor != FormId::PLAYER_REF {
        return;
    }
    let Some(av) = OblivionAv::from_game_av_code(code) else {
        return;
    };
    let obl = game.player.oblivion.get_or_insert_with(OblivionCharacterState::default);
    obl.set_av_base(av, v as f32);
    if let (OblivionAv::Attribute(attr), Some(state)) = (av, &mut game.player.oblivion_magic) {
        if v.is_finite() && state.has_timed_slot(attr) {
            let current = obl.read_av(av);
            state.reapply_attribute(obl, attr, current);
        }
    }
    if av == OblivionAv::Attribute(OblivionAttribute::Strength) {
        let s = f32::from(obl.attribute(OblivionAttribute::Strength));
        let _ = game.world.set_actor_value(FormId::PLAYER_REF, "strength", s);
        sync_oblivion_world_carry_capacity(game);
    } else if av == OblivionAv::Health {
        if let Some(e) = game.extra.get_mut(&FormId::PLAYER_REF) {
            e.av_damage.remove(&crate::actor_values::HEALTH);
            e.obl_temp_damage.remove(&crate::actor_values::HEALTH);
        }
    }
}

/// Synchronizes `ModAV` / `ForceAV` on `PLAYER_REF` into `game.player.oblivion` (`B48`).
pub(crate) fn sync_oblivion_mod_av(game: &mut Game<'_>, actor: FormId, code: u16, delta: f64) {
    use crate::oblivion_rpg::{OblivionAttribute, OblivionAv, OblivionCharacterState};
    if !game.is_oblivion() || actor != FormId::PLAYER_REF {
        return;
    }
    let Some(av) = OblivionAv::from_game_av_code(code) else {
        return;
    };
    let obl = game.player.oblivion.get_or_insert_with(OblivionCharacterState::default);
    if let (OblivionAv::Attribute(attr), Some(state)) = (av, &mut game.player.oblivion_magic) {
        if delta.is_finite() && state.has_timed_slot(attr) {
            let base = state.attribute_without_timed_slots(obl, attr);
            obl.set_av_base(av, base + delta as f32);
            let current = obl.read_av(av);
            state.reapply_attribute(obl, attr, current);
        } else {
            obl.mod_av(av, delta as f32);
        }
    } else {
        obl.mod_av(av, delta as f32);
    }
    if av == OblivionAv::Attribute(OblivionAttribute::Strength) {
        let s = f32::from(obl.attribute(OblivionAttribute::Strength));
        let _ = game.world.set_actor_value(FormId::PLAYER_REF, "strength", s);
        sync_oblivion_world_carry_capacity(game);
    }
}

/// Keeps `obl_temp_damage` bounded by the active positive temporary modifier whenever
/// temporary effects change, and subtracts any discarded portion once from `av_damage`
/// so removing fortified vital gear never leaves stale debt masking later heals or
/// re-equips (`B134`).
pub(crate) fn clamp_oblivion_temp_damage(game: &mut Game<'_>, actor: FormId, code: u16) {
    if !game.is_oblivion() || actor != FormId::PLAYER_REF {
        return;
    }
    let has_entry = game
        .extra
        .get(&FormId::PLAYER_REF)
        .is_some_and(|e| e.obl_temp_damage.contains_key(&code));
    if !has_entry {
        return;
    }
    let cap = crate::functions::actor::temporary(game, FormId::PLAYER_REF, code).max(0.0);
    if let Some(e) = game.extra.get_mut(&FormId::PLAYER_REF) {
        let old = e.obl_temp_damage.get(&code).copied().unwrap_or(0.0);
        let clamped = old.min(cap);
        let discarded = (old - clamped).max(0.0);
        if clamped > 1e-9 {
            e.obl_temp_damage.insert(code, clamped);
        } else {
            e.obl_temp_damage.remove(&code);
        }
        if discarded > 1e-9 {
            let new_dmg = (e.av_damage.get(&code).copied().unwrap_or(0.0) - discarded).max(0.0);
            if new_dmg > 1e-9 {
                e.av_damage.insert(code, new_dmg);
            } else {
                e.av_damage.remove(&code);
            }
        }
    }
}

/// Synchronizes `DamageAV` / `RestoreAV` / `apply_hit` damage-pool deltas on `PLAYER_REF`
/// into `game.player.oblivion` (`B48`). For vitals (`Health`, `Magicka`, `Fatigue`),
/// damage beyond the stored unfortified pool is tracked in `obl_temp_damage` up to the
/// active positive temporary modifier so fortified damage and restoration stay exact (`B134`).
pub(crate) fn sync_oblivion_damage_delta(
    game: &mut Game<'_>,
    actor: FormId,
    code: u16,
    old_damage: f64,
    new_damage: f64,
) {
    use crate::oblivion_rpg::{OblivionAv, OblivionCharacterState};
    if !game.is_oblivion() || actor != FormId::PLAYER_REF {
        return;
    }
    let delta = new_damage - old_damage;
    if delta.abs() <= 1e-9 {
        return;
    }
    let Some(av) = OblivionAv::from_game_av_code(code) else {
        return;
    };
    if matches!(av, OblivionAv::Health | OblivionAv::Magicka | OblivionAv::Fatigue) {
        let temp = crate::functions::actor::temporary(game, FormId::PLAYER_REF, code).max(0.0);
        let mut temp_dmg = game
            .extra
            .get(&FormId::PLAYER_REF)
            .and_then(|e| e.obl_temp_damage.get(&code))
            .copied()
            .unwrap_or(0.0)
            .min(temp);
        let obl = game.player.oblivion.get_or_insert_with(OblivionCharacterState::default);
        if delta > 0.0 {
            let cur = f64::from(obl.read_av(av)).max(0.0);
            let absorbed_by_cur = cur.min(delta);
            if absorbed_by_cur > 0.0 {
                obl.damage_av(av, absorbed_by_cur as f32);
            }
            let rem = delta - absorbed_by_cur;
            if rem > 0.0 {
                temp_dmg = (temp_dmg + rem).min(temp);
            }
        } else {
            let heal = -delta;
            let absorbed_by_temp = temp_dmg.min(heal);
            temp_dmg -= absorbed_by_temp;
            let rem = heal - absorbed_by_temp;
            if rem > 0.0 {
                obl.restore_av(av, rem as f32);
            }
        }
        let e = game.extra.entry(FormId::PLAYER_REF).or_default();
        if temp_dmg > 1e-9 {
            e.obl_temp_damage.insert(code, temp_dmg);
        } else {
            e.obl_temp_damage.remove(&code);
        }
        return;
    }
    let obl = game.player.oblivion.get_or_insert_with(OblivionCharacterState::default);
    if delta > 0.0 {
        obl.damage_av(av, delta as f32);
    } else {
        obl.restore_av(av, (-delta) as f32);
    }
}

/// Restores Oblivion player Health, Magicka, and Fatigue to full maximum on Wait or Sleep,
/// and clears matching `Game` damage pools (`B48`).
pub fn sync_oblivion_rest_recovery(game: &mut Game<'_>) {
    if !game.is_oblivion() {
        return;
    }
    if let Some(obl) = game.player.oblivion.as_mut() {
        obl.full_rest_recovery();
    }
    if let Some(e) = game.extra.get_mut(&FormId::PLAYER_REF) {
        let mag_code = crate::oblivion_rpg::OblivionAv::Magicka.to_game_av_code();
        e.av_damage.remove(&crate::actor_values::HEALTH);
        e.av_damage.remove(&crate::actor_values::FATIGUE);
        e.av_damage.remove(&mag_code);
        e.obl_temp_damage.remove(&crate::actor_values::HEALTH);
        e.obl_temp_damage.remove(&crate::actor_values::FATIGUE);
        e.obl_temp_damage.remove(&mag_code);
        // Clear any negative permanent Health modifier from console `ModAV Health -N`
        // only when it was clamping current health below max? Keep buffs (`> 0`), clear
        // only damage pools; if `av_permanent[HEALTH] < 0` also restore it on full rest
        // so `ModAV Health -50` followed by sleep matches 2006 full 80/80 recovery.
        if e.av_permanent
            .get(&crate::actor_values::HEALTH)
            .is_some_and(|&m| m < 0.0)
        {
            e.av_permanent.remove(&crate::actor_values::HEALTH);
        }
    }
}

/// Keeps `game.world`'s carry-weight capacity (`World::encumbrance`) locked to
/// `OblivionCharacterState::carry_capacity()` (`Strength * 5.0`) plus any carry modifiers (`B48`).
pub fn sync_oblivion_world_carry_capacity(game: &mut Game<'_>) {
    if !game.is_oblivion() {
        return;
    }
    let Some(obl) = game.player.oblivion.as_ref() else {
        return;
    };
    let s = f32::from(obl.attribute(crate::oblivion_rpg::OblivionAttribute::Strength));
    let _ = game.world.set_actor_value(FormId::PLAYER_REF, "strength", s);
    let target = f64::from(obl.carry_capacity())
        + game
            .extra
            .get(&FormId::PLAYER_REF)
            .and_then(|e| e.av_permanent.get(&crate::actor_values::CARRY_WEIGHT))
            .copied()
            .unwrap_or(0.0)
        + crate::functions::actor::temporary(game, FormId::PLAYER_REF, crate::actor_values::CARRY_WEIGHT);
    if let Ok(formula) = game.world.formula_capacity(FormId::PLAYER_REF) {
        game.world.set_carry_bonus(FormId::PLAYER_REF, target - f64::from(formula));
    }
}

/// Syncs `Game`'s `av_damage[HEALTH]` to reflect `game.player.oblivion.health` after
/// Oblivion-side combat, potion, or spell changes (`B48`).
pub fn sync_game_health_from_oblivion(game: &mut Game<'_>) {
    if !game.is_oblivion() {
        return;
    }
    let Some(obl) = game.player.oblivion.as_ref() else {
        return;
    };
    let missing = (obl.max_health - obl.health).max(0.0);
    let e = game.extra.entry(FormId::PLAYER_REF).or_default();
    if missing > 1e-4 {
        e.av_damage.insert(crate::actor_values::HEALTH, f64::from(missing));
    } else {
        e.av_damage.remove(&crate::actor_values::HEALTH);
    }
}

#[cfg(test)]
#[path = "oblivion_av69_117_tests.rs"]
mod av69_117_tests;


