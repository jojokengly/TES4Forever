//! Clean-room TES4 Oblivion `.ess` -> [`GameSnapshot`] converter.
//!
//! Bridges [`fnv_save::ess::EssLoadedSave`] into a live Layer 4 [`fnv_sim::World`] +
//! Layer 5 [`Game`] / [`GameSnapshot`] so classic 2006 Oblivion saves load directly
//! through NVForever's standard restore pipeline (`Game::restore`).
//!
//! Strictly additive and Oblivion-focused: Fallout: New Vegas / TTW `.fos` conversion
//! (`crate::fos_convert`) and native `.nvfsave` snapshots are completely untouched.

use fnv_game::data::GameData;
use fnv_game::game::{Game, GameConfig, GameSnapshot, InstKey};
use fnv_game::oblivion_magic::OblivionMagicState;
use fnv_game::oblivion_rpg::{starting_health, OblivionAttribute, OblivionCharacterState};
use fnv_save::ess::{
    check_required_masters, encode_rgb_png, remap_form_id_for_load_order, EssLoadWarning,
    EssLoadedSave, EssScriptVarValue, EssWarningCode,
};
use fnv_save::{PluginEntry, SaveHeader};
use fnv_script::unit::VarType;
use fnv_script::vm::{to_int_storage, Value};
use fnv_sim::{FormId, World};
use serde::{Deserialize, Serialize};

/// Schema version tag emitted in [`EssConversionReport`].
pub const ESS_CONVERT_REPORT_FORMAT: &str = "fnv.save.ess_convert/1";

/// TES4 `QUST` change-record flag bit: quest completed `[documented: UESP Tes4Mod:Save_File_Format]`.
const ESS_QUST_FLAG_COMPLETED: u8 = 0x01;
/// TES4 `QUST` change-record flag bit: quest active/running `[documented: UESP Tes4Mod:Save_File_Format]`.
const ESS_QUST_FLAG_ACTIVE: u8 = 0x02;

/// Options controlling [`ess_to_game_snapshot`].
#[derive(Debug, Clone, Default)]
pub struct EssConvertOptions {
    /// Current load order plugin list (used to remap FormIDs when mod indices shifted and
    /// to stamp [`SaveHeader::plugins`]). Leave empty to keep `.ess` FormIDs as-is.
    pub plugins: Vec<PluginEntry>,
    /// Encode the `.ess` uncompressed RGB screenshot into a PNG thumbnail.
    pub include_thumbnail: bool,
}

/// Truthful summary of what was converted from an `.ess` save into [`GameSnapshot`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EssConversionReport {
    pub schema: String,
    pub missing_plugins: Vec<String>,
    pub remapped_form_ids: usize,
    pub dropped_form_ids: usize,
    pub globals_applied: usize,
    pub quests_applied: usize,
    pub quest_vars_applied: usize,
    #[serde(default)]
    pub quest_vars_unresolved: usize,
    pub player_items_applied: usize,
    pub player_factions_applied: usize,
    pub player_spells_applied: usize,
    pub ref_changes_applied: usize,
    pub warnings: Vec<EssLoadWarning>,
}

/// Output of converting an [`EssLoadedSave`] into NVForever's native snapshot format.
#[derive(Debug, Clone)]
pub struct EssConversionResult {
    pub header: SaveHeader,
    pub thumbnail_png: Vec<u8>,
    pub snapshot: GameSnapshot,
    pub report: EssConversionReport,
}

struct Remapper<'a> {
    save_plugins: &'a [String],
    installed: Vec<&'a str>,
    remapped: usize,
    dropped: usize,
}

impl<'a> Remapper<'a> {
    fn new(save_plugins: &'a [String], opts: &'a EssConvertOptions) -> Self {
        let installed: Vec<&str> = opts.plugins.iter().map(|p| p.name.as_str()).collect();
        Self {
            save_plugins,
            installed,
            remapped: 0,
            dropped: 0,
        }
    }

    fn map(&mut self, raw: u32) -> Option<FormId> {
        if raw == 0 {
            return None;
        }
        if self.installed.is_empty() || self.save_plugins.is_empty() {
            return Some(FormId(raw));
        }
        match remap_form_id_for_load_order(raw, self.save_plugins, &self.installed) {
            (Some(id), shifted) => {
                if shifted {
                    self.remapped += 1;
                }
                Some(FormId(id))
            }
            (None, _) => {
                self.dropped += 1;
                None
            }
        }
    }
}

/// Converts a parsed TES4 Oblivion [`EssLoadedSave`] into a full, validated
/// [`GameSnapshot`] backed by `data` and `world`.
///
/// Maps player identity, attributes (8), skills (21), health/magicka/fatigue pools,
/// known spells, inventory, factions, placement (cell/worldspace/pos/rot), globals,
/// quest stages/flags/script variables, and non-player reference changes (`REFR`/`ACHR`/`ACRE`).
pub fn ess_to_game_snapshot(
    ess: &EssLoadedSave,
    data: &GameData,
    world: World<'_>,
    opts: &EssConvertOptions,
) -> Result<EssConversionResult, String> {
    let installed_names: Vec<&str> = opts.plugins.iter().map(|p| p.name.as_str()).collect();
    if !installed_names.is_empty() {
        check_required_masters(&ess.header.plugins, &installed_names)?;
    }

    let mut game = Game::new(data, world, GameConfig::default());
    let mut remapper = Remapper::new(&ess.header.plugins, opts);
    let mut report = EssConversionReport {
        schema: ESS_CONVERT_REPORT_FORMAT.to_string(),
        missing_plugins: ess.missing_plugins.clone(),
        warnings: ess.warnings.clone(),
        ..Default::default()
    };

    // 1. Game clock from `.ess` tick count (milliseconds -> seconds).
    game.time = f64::from(ess.header.game_ticks) / 1000.0;

    // 2. Globals (`GLOB` header table + change records).
    for g in &ess.globals {
        if let Some(id) = remapper.map(g.form_id) {
            if game.world.set_global(id, g.value).is_ok() {
                report.globals_applied += 1;
            }
        }
    }

    // 3. Player RPG, Magic, Name, Placement, Inventory & Factions.
    if !ess.player.name.is_empty() {
        game.player.name = Some(ess.player.name.clone());
    }
    let mut obl = OblivionCharacterState {
        level: u32::from(ess.player.level).max(1),
        ..Default::default()
    };
    if let Some(attrs) = ess.player.attributes {
        obl.attributes = attrs;
        obl.max_health = starting_health(attrs[OblivionAttribute::Endurance.index()]);
    }
    if let Some(skills) = ess.player.skills {
        obl.skills = skills;
    }
    if let Some(hp) = ess.player.health {
        if hp.is_finite() && hp >= 0.0 {
            obl.health = hp;
            if hp > obl.max_health {
                obl.max_health = hp;
            }
        }
    } else {
        obl.health = obl.max_health;
    }
    if let Some(mp) = ess.player.magicka {
        if mp.is_finite() && mp >= 0.0 {
            obl.magicka = mp;
        }
    } else {
        obl.magicka = obl.max_magicka();
    }
    if let Some(fp) = ess.player.fatigue {
        if fp.is_finite() && fp >= 0.0 {
            obl.fatigue = fp;
        }
    } else {
        obl.fatigue = obl.max_fatigue();
    }
    for &raw_spell in &ess.player.known_spells {
        if let Some(spell) = remapper.map(raw_spell) {
            if !obl.known_spells.contains(&spell) {
                obl.known_spells.push(spell);
                report.player_spells_applied += 1;
            }
        }
    }
    game.player.oblivion = Some(obl);
    game.player.oblivion_magic = Some(OblivionMagicState::default());

    let mapped_cell = ess.player.cell_form_id.and_then(|c| remapper.map(c));
    let mapped_world = ess.player.world_form_id.and_then(|w| remapper.map(w));
    if ess.player.world_form_id.is_some_and(|w| w != 0) && mapped_world.is_none() {
        return Err(format!(
            "save player worldspace {:#010X} could not be mapped to the current load order",
            ess.player.world_form_id.unwrap_or(0)
        ));
    }
    if ess.player.cell_form_id.is_some_and(|c| c != 0)
        && mapped_cell.is_none()
        && mapped_world.is_none()
    {
        return Err(format!(
            "save player cell {:#010X} could not be mapped to the current load order",
            ess.player.cell_form_id.unwrap_or(0)
        ));
    }
    let player_cell = mapped_cell.or_else(|| {
        mapped_world.and_then(|w| game.world.placed.world_cell_at(w, ess.player.position))
    });
    let Some(resolved_cell) = player_cell else {
        return Err(format!(
            "save player placement (cell={:?}, world={:?}) did not resolve to any loaded cell",
            ess.player.cell_form_id, ess.player.world_form_id
        ));
    };
    if let Ok(pc) = game.world.get(FormId::PLAYER_REF) {
        pc.cell = Some(resolved_cell);
        pc.pos = ess.player.position;
        pc.rot = ess.player.rotation;
    }
    game.player_heading = Some(ess.player.rotation[2]);
    game.loaded_cells.insert(resolved_cell);

    for item in &ess.player.inventory {
        if let Some(item_id) = remapper.map(item.item_form_id) {
            if item.count > 0 {
                if game.world.add_item(FormId::PLAYER_REF, item_id, item.count).is_ok() {
                    report.player_items_applied += 1;
                }
            } else if item.count < 0 {
                let qty = (-i64::from(item.count)).min(i64::from(i32::MAX)) as i32;
                if qty > 0 {
                    match game.world.remove_item(FormId::PLAYER_REF, item_id, qty) {
                        Ok(removed) if removed > 0 => {
                            report.player_items_applied += 1;
                            if removed < qty {
                                report.warnings.push(EssLoadWarning {
                                    code: EssWarningCode::SkippedChangeRecordPayload,
                                    detail: format!(
                                        "player item {:#010X}: requested removal {qty}, removed {removed}",
                                        item_id.0
                                    ),
                                });
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
    }

    for &(raw_faction, rank) in &ess.player.factions {
        if let Some(faction_id) = remapper.map(raw_faction) {
            game.extra
                .entry(FormId::PLAYER_REF)
                .or_default()
                .factions
                .insert(faction_id, rank);
            report.player_factions_applied += 1;
        }
    }

    // 4. Quests (`QUST` flags, current stage, completed stages, and script variables).
    for q in &ess.quests {
        let Some(quest_id) = remapper.map(q.form_id) else {
            continue;
        };
        // Preserve absent quest flags instead of emitting an explicit `running=false`
        // stop that suppresses startup-enabled scripted quests (`B131`). When a stage
        // delta arrives without explicit flags, initialize `running` from the winning
        // quest's startup-enabled policy so `Game::restore` does not suppress it or
        // re-run start rewards.
        let has_stage_delta = !q.completed_stages.is_empty() || q.current_stage > 0;
        if q.has_flags || has_stage_delta {
            let start_enabled = game
                .data
                .quests
                .get(&quest_id)
                .is_some_and(|qd| qd.start_enabled());
            let state = game.quest(quest_id);
            if q.has_flags {
                state.completed = q.flags & ESS_QUST_FLAG_COMPLETED != 0;
                state.running = q.flags & ESS_QUST_FLAG_ACTIVE != 0;
            } else if start_enabled {
                state.running = true;
            }
            for &st in &q.completed_stages {
                state.stages_done.insert(i32::from(st));
            }
            if q.current_stage > 0 {
                let cur = i32::from(q.current_stage);
                state.stages_done.insert(cur);
                state.current_stage = Some(cur);
            }
            report.quests_applied += 1;
        }

        // Only apply quest script locals that carry BOTH verified slot identity and a
        // compatible declared variable type on the winning compiled quest script, binding
        // `script: Some(sid)` on the quest instance so `Game::restore` resumes with the
        // owning script attached (`B131`). Unverified raw `.ess` ordinal segments stay
        // explicitly unresolved instead of matching coincident indices.
        if !q.verified_script_vars.is_empty() {
            let quest_script = game
                .data
                .quests
                .get(&quest_id)
                .and_then(|qd| qd.script)
                .or_else(|| game.data.form_script.get(&quest_id).copied())
                .filter(|sid| game.data.script(*sid).is_some());
            let mut matched: Vec<(u16, Value)> = Vec::new();
            for entry in &q.verified_script_vars {
                let decl = quest_script
                    .and_then(|sid| game.data.script(sid))
                    .and_then(|c| c.var_type(entry.slot));
                let converted = match (decl, entry.value) {
                    (Some(VarType::Int), EssScriptVarValue::Int(n)) => {
                        Some(Value::Num(f64::from(n)))
                    }
                    (Some(VarType::Int), EssScriptVarValue::Float(f)) if f.is_finite() => {
                        Some(Value::Num(f64::from(to_int_storage(f))))
                    }
                    (Some(VarType::FloatOrRef), EssScriptVarValue::Float(f)) if f.is_finite() => {
                        Some(Value::Num(f))
                    }
                    (Some(VarType::FloatOrRef), EssScriptVarValue::Int(n)) => {
                        Some(Value::Num(f64::from(n)))
                    }
                    (Some(VarType::FloatOrRef), EssScriptVarValue::Ref(raw)) => {
                        if raw == 0 {
                            Some(Value::Ref(0))
                        } else {
                            remapper.map(raw).map(|f| Value::Ref(f.0))
                        }
                    }
                    _ => None,
                };
                if let Some(val) = converted {
                    matched.push((entry.slot, val));
                } else {
                    report.quest_vars_unresolved += 1;
                    report.warnings.push(EssLoadWarning {
                        code: EssWarningCode::SkippedChangeRecordPayload,
                        detail: format!(
                            "QUST {:#010X}: skipped unresolved or incompatible script local slot {}",
                            quest_id.0, entry.slot
                        ),
                    });
                }
            }
            if let (Some(sid), false) = (quest_script, matched.is_empty()) {
                let key = InstKey::Quest { quest: quest_id };
                let inst = game
                    .instances
                    .entry(key)
                    .or_insert_with(|| fnv_game::game::Instance {
                        script: Some(sid),
                        ..Default::default()
                    });
                if inst.script.is_none() {
                    inst.script = Some(sid);
                }
                for (slot, val) in matched {
                    inst.vars.insert(slot, val);
                    report.quest_vars_applied += 1;
                }
            }
        }
        for &(ordinal, val) in &q.script_vars {
            report.quest_vars_unresolved += 1;
            report.warnings.push(EssLoadWarning {
                code: EssWarningCode::SkippedChangeRecordPayload,
                detail: format!(
                    "QUST {:#010X}: skipped unverified raw ESS script local ordinal {ordinal} (val={val})",
                    quest_id.0
                ),
            });
        }
    }

    // 5. Non-player reference deltas (`REFR`, `ACHR`, `ACRE`).
    for rc in &ess.ref_changes {
        let Some(ref_id) = remapper.map(rc.form_id) else {
            continue;
        };
        let mut applied = false;
        let mapped_rc_cell = rc.cell_form_id.and_then(|c| remapper.map(c));
        if let Ok(state) = game.world.get(ref_id) {
            if let Some(cell) = mapped_rc_cell {
                state.cell = Some(cell);
                applied = true;
            }
            if let Some(pos) = rc.position {
                state.pos = pos;
                applied = true;
            }
            if let Some(rot) = rc.rotation {
                state.rot = rot;
                applied = true;
            }
            if let Some(scale) = rc.scale {
                if scale.is_finite() && scale > 0.0 {
                    state.scale = Some(scale);
                    applied = true;
                }
            }
        }
        if let Some(enabled) = rc.enabled {
            if game.world.set_enabled(ref_id, enabled).is_ok() {
                applied = true;
            }
        }
        if let Some(lock_level) = rc.lock_level {
            if lock_level > 0 {
                let _ = game.world.lock(ref_id, Some(lock_level));
            } else {
                let _ = game.world.unlock(ref_id);
            }
            applied = true;
        }
        for item in &rc.inventory {
            if let Some(item_id) = remapper.map(item.item_form_id) {
                if item.count > 0 {
                    if game.world.add_item(ref_id, item_id, item.count).is_ok() {
                        applied = true;
                    }
                } else if item.count < 0 {
                    let qty = (-i64::from(item.count)).min(i64::from(i32::MAX)) as i32;
                    if qty > 0 {
                        if let Ok(removed) = game.world.remove_item(ref_id, item_id, qty) {
                            if removed > 0 {
                                applied = true;
                                if removed < qty {
                                    report.warnings.push(EssLoadWarning {
                                        code: EssWarningCode::SkippedChangeRecordPayload,
                                        detail: format!(
                                            "ref {:#010X} item {:#010X}: requested removal {qty}, removed {removed}",
                                            ref_id.0, item_id.0
                                        ),
                                    });
                                }
                            }
                        }
                    }
                }
            }
        }
        if applied {
            report.ref_changes_applied += 1;
        }
    }

    report.remapped_form_ids = remapper.remapped;
    report.dropped_form_ids = remapper.dropped;

    let snapshot = game.snapshot();
    snapshot.check()?;

    let mut header = ess.to_save_header();
    // Keep header.place aligned with the remapped FormIDs used by `snapshot` so downstream
    // callers never apply a second identity remap onto original unmapped IDs.
    header.place.world = mapped_world.map(|w| w.0);
    header.place.interior = if mapped_world.is_some() {
        None
    } else {
        player_cell.map(|c| c.0)
    };
    if !opts.plugins.is_empty() {
        header.plugins = opts.plugins.clone();
    }
    let thumbnail_png = if opts.include_thumbnail {
        encode_rgb_png(
            ess.header.screenshot_width,
            ess.header.screenshot_height,
            &ess.header.screenshot_rgb,
        )
        .unwrap_or_default()
    } else {
        Vec::new()
    };

    Ok(EssConversionResult {
        header,
        thumbnail_png,
        snapshot,
        report,
    })
}

/// Convenience wrapper converting an [`EssLoadedSave`] directly into a [`GameSnapshot`]
/// backed by `data` and `world` using default options (no plugin remapping).
pub fn ess_to_snapshot(
    ess: &EssLoadedSave,
    data: &GameData,
    world: World<'_>,
) -> Result<GameSnapshot, String> {
    Ok(ess_to_game_snapshot(ess, data, world, &EssConvertOptions::default())?.snapshot)
}
