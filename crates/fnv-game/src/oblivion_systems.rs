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
        self.schedule.allows(clock)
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
    if let Some(f) = faction {
        match kind {
            CrimeKind::Murder => {
                let c = game.oblivion_scripts.faction_murder.entry(f).or_insert(0);
                *c = c.saturating_add(1);
            }
            CrimeKind::Assault => {
                let c = game.oblivion_scripts.faction_attack.entry(f).or_insert(0);
                *c = c.saturating_add(1);
            }
            CrimeKind::Theft | CrimeKind::Pickpocket | CrimeKind::HorseTheft => {
                let c = game.oblivion_scripts.faction_steal.entry(f).or_insert(0);
                *c = c.saturating_add(1);
            }
            CrimeKind::Trespass | CrimeKind::Jailbreak => {}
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
    let total = report_crime(game, kind, item_value, faction);
    if !game.is_oblivion() {
        return 0;
    }
    let code = kind.alarm_code();
    for &witness in witnesses {
        let _ = game.dispatch_on_alarm(witness, code, criminal);
    }
    total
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

/// Imperial City Prison interior `CELL` FormID `[observed: Oblivion.esm]`.
pub const CELL_IC_PRISON: FormId = FormId(0x0003_8EE7);
/// Imperial City Bastion jail interior `CELL` (`0x0002C17C`) and intake coordinates
/// `[observed: Oblivion.esm / T242 Wave 9]`.
pub const CELL_IC_BASTION: FormId = FormId(0x0002_C17C);
pub const IC_BASTION_POS: [f32; 3] = [2767.51, 176.97, -817.19];
/// Imperial City Prison District exterior worldspace (`0x0002C10E`) & release coordinates
/// `[observed: Oblivion.esm / T242 Wave 9]`.
pub const WORLD_IC_PRISON_DISTRICT: FormId = FormId(0x0002_C10E);
pub const IC_PRISON_EXTERIOR_POS: [f32; 3] = [37098.34, 78022.72, 3181.46];

/// Resolves the hold prison exterior release destination `(cell, pos, rot_z)` used on
/// `Pay Gold` (and after serving a jail sentence) (`B44`).
pub fn resolve_prison_exterior_destination(game: &Game<'_>) -> Option<(FormId, [f32; 3], f32)> {
    // 1. Look for the Imperial City Prison District exterior cell in the loaded data.
    for edid in ["icprisondistrict01", "icprisondistrict", "icprisondistrict02"] {
        if let Some(&cell) = game.world.placed.cell_edids.get(edid) {
            return Some((cell, IC_PRISON_EXTERIOR_POS, 0.0));
        }
    }
    if let Some((&cell, _)) = game
        .world
        .placed
        .cell_world
        .iter()
        .find(|(_, &w)| w == WORLD_IC_PRISON_DISTRICT)
    {
        return Some((cell, IC_PRISON_EXTERIOR_POS, 0.0));
    }
    None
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
    let mut merged: std::collections::BTreeMap<FormId, i32> =
        std::mem::take(&mut game.oblivion_scripts.stolen_items);
    for (item, cnt) in game.oblivion_world.stolen_inventory.take_all() {
        let entry = merged.entry(item).or_insert(0);
        *entry = (*entry).max(i32::try_from(cnt).unwrap_or(i32::MAX));
    }
    let mut confiscated = std::collections::BTreeMap::new();
    let mut removed_stacks = 0usize;
    for (item, count) in merged {
        if count > 0 {
            let have = game.world.item_count(FormId::PLAYER_REF, item).unwrap_or(0);
            let take = count.min(have.max(0));
            if take > 0 {
                let _ = game.world.remove_item(FormId::PLAYER_REF, item, take);
                confiscated.insert(item, take as u32);
            }
            removed_stacks = removed_stacks.saturating_add(1);
        }
    }
    if !confiscated.is_empty() {
        game.oblivion_world.evidence_chest.store(confiscated);
    }
    removed_stacks
}

/// Resolves the destination `(cell, pos, rot_z)` for `GoToJail` / `OP_GOTO_JAIL`:
/// 1. Explicit `game.oblivion_scripts.jail_cell_override`
/// 2. Placed `"PrisonMarker"` / `"ICPrisonMarker"` reference in the loaded data
/// 3. `CELL_IC_BASTION` (`0x0002C17C`, Imperial City Bastion jail) if present
/// 4. `CELL_IC_PRISON` (`0x00038EE7`) if present in `world.placed`
pub fn resolve_jail_destination(game: &Game<'_>) -> Option<(FormId, [f32; 3], f32)> {
    if let Some(cell) = game.oblivion_scripts.jail_cell_override {
        return Some((cell, [0.0, 0.0, 0.0], 0.0));
    }
    for edid in ["ICPrisonMarker", "PrisonMarker", "ICPrisonPlayerMarker"] {
        if let Some(marker) = game.data.by_edid(edid) {
            if let Some(placed) = game.world.placed.get(marker) {
                if let Some(cell) = placed.cell {
                    return Some((cell, placed.pos, placed.rot[2]));
                }
            }
        }
    }
    if game.world.placed.by_cell.contains_key(&CELL_IC_BASTION) {
        return Some((CELL_IC_BASTION, IC_BASTION_POS, 0.0));
    }
    if game.world.placed.by_cell.contains_key(&CELL_IC_PRISON) {
        return Some((CELL_IC_PRISON, [0.0, 0.0, 0.0], 0.0));
    }
    None
}

/// Canonical Oblivion jail entry point shared by `OP_GOTO_JAIL` (`0x107E`) and
/// `resolve_arrest(..., ArrestChoice::GoToJail, ...)`.
/// Sets `player_in_jail = true`, clears `crime_gold`, confiscates stolen items into
/// `game.oblivion_world.evidence_chest`, teleports player to prison when a jail cell is
/// resolved, advances `GameDaysPassed` by `ceil(bounty / iCrimeDaysInPrisonMod)` (`100g -> 1 day`),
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

/// Resets the per-level training session counter (call after completing a Sleep level-up).
pub fn reset_level_training_cap(game: &mut Game<'_>) {
    if game.is_oblivion() {
        game.oblivion_scripts.training_sessions_this_level = 0;
    }
}

/// Advances game time by `request.hours`, regenerates Health/Magicka/Fatigue, and
/// checks Sleep-to-Level-Up readiness (`major_skill_ups_since_level >= 10`).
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
            ready_to_level_up = obl.major_skill_ups_since_level >= MAJOR_SKILL_UPS_PER_LEVEL;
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

/// Mounts `horse`, updating canonical `OblivionScriptState` and `OblivionWorldState::horses`.
pub fn mount_horse(game: &mut Game<'_>, horse: FormId) -> bool {
    if !game.is_oblivion() {
        return false;
    }
    for (id, st) in &mut game.oblivion_world.horses {
        st.mounted = *id == horse;
    }
    game.oblivion_scripts.riding_horse = true;
    game.oblivion_scripts.last_ridden_horse = Some(horse);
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
    if !game.is_oblivion() || detected_witnesses.is_empty() {
        return 0;
    }
    report_crime_with_alarm(game, kind, criminal, item_value, faction, detected_witnesses)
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

/// Resolves an Oblivion actor-value name (including TES4-only attributes/skills such as
/// `Willpower`, `Speed`, `Personality`, `Magicka`, `Acrobatics`, `Blade`, `Destruction`,
/// `Restoration`, `Athletics`, etc.) to its unified `fnv-game` `u16` code (`B48`).
pub fn oblivion_av_code(name: &str) -> Option<u16> {
    crate::oblivion_rpg::OblivionAv::from_name(name).map(|av| av.to_game_av_code())
}

/// Reads an Oblivion player actor value directly from unified `game.player.oblivion`
/// (with `Game` temporary/carry modifiers folded in) when `game.is_oblivion()` (`B48`).
pub(crate) fn read_oblivion_player_av(game: &Game<'_>, code: u16) -> Option<f64> {
    use crate::oblivion_rpg::OblivionAv;
    if !game.is_oblivion() {
        return None;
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
    Some(match av {
        OblivionAv::Health => {
            let obl_hp = f64::from(obl.read_av(av));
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
            let fnv_hp = (f64::from(obl.max_health.max(1.0)) + perm - dmg).max(0.0);
            if dmg > 0.0 || perm < 0.0 {
                obl_hp.min(fnv_hp)
            } else {
                obl_hp
            }
        }
        OblivionAv::Magicka | OblivionAv::Fatigue => f64::from(obl.read_av(av)),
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
        OblivionAv::Attribute(_) | OblivionAv::Skill(_) => f64::from(obl.read_av(av)),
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
    if av == OblivionAv::Attribute(OblivionAttribute::Strength) {
        let s = f32::from(obl.attribute(OblivionAttribute::Strength));
        let _ = game.world.set_actor_value(FormId::PLAYER_REF, "strength", s);
        sync_oblivion_world_carry_capacity(game);
    } else if av == OblivionAv::Health {
        if let Some(e) = game.extra.get_mut(&FormId::PLAYER_REF) {
            e.av_damage.remove(&crate::actor_values::HEALTH);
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
    obl.mod_av(av, delta as f32);
    if av == OblivionAv::Attribute(OblivionAttribute::Strength) {
        let s = f32::from(obl.attribute(OblivionAttribute::Strength));
        let _ = game.world.set_actor_value(FormId::PLAYER_REF, "strength", s);
        sync_oblivion_world_carry_capacity(game);
    }
}

/// Synchronizes `DamageAV` / `RestoreAV` / `apply_hit` damage-pool deltas on `PLAYER_REF`
/// into `game.player.oblivion` (`B48`).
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
        e.av_damage.remove(&crate::actor_values::HEALTH);
        e.av_damage.remove(&crate::actor_values::FATIGUE);
        e.av_damage.remove(&crate::oblivion_rpg::OblivionAv::Magicka.to_game_av_code());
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


