//! Native Oblivion Living World (`Game`-gated wrappers and integration tests).
//!
//! Pure-Rust formulas, constants, perks, stealth, horses, vampirism, flora, chapel,
//! and wayshrine state live in `fnv_oblivion::living_world`.

use crate::game::Game;
use crate::oblivion_rpg::{OblivionCharacterState, OblivionSkill};
use crate::oblivion_systems::{
    dismount_horse, is_guard_actor, mount_horse, own_horse, record_stolen_item, resolve_arrest,
    ArrestChoice, ArrestOutcome,
};
use fnv_sim::FormId;
use std::collections::BTreeMap;

pub use fnv_oblivion::living_world::*;

/// Applies scaled continuous XP (e.g., per-second Athletics running/swimming or Sneak movement)
/// directly onto `game.player.oblivion`, strictly gated on `game.is_oblivion()`.
pub fn record_oblivion_skill_xp_on_game(
    game: &mut Game<'_>,
    event: SkillUseEvent,
    scale: f32,
) -> Option<(OblivionSkill, u8)> {
    if !game.is_oblivion() || !scale.is_finite() || scale <= 0.0 {
        return None;
    }
    let state = game.player.oblivion.get_or_insert_with(OblivionCharacterState::default);
    let (skill, base_xp) = skill_use_xp(event);
    let gained = add_skill_xp_uesp(state, skill, base_xp * scale);
    Some((skill, gained))
}

/// `evidence` on [`ArrestChoice::GoToJail`] (or clearing them on [`ArrestChoice::PayGold`]).
///
/// Strictly gated on `game.is_oblivion()`. Returns [`ArrestOutcome::NotOblivion`] with zero
/// mutations for Fallout: New Vegas / TTW.
#[allow(clippy::too_many_arguments)]
pub fn arrest_flow(
    game: &mut Game<'_>,
    guard: FormId,
    choice: ArrestChoice,
    disposition: u8,
    fame: i32,
    infamy: i32,
    stolen: &mut StolenInventory,
    evidence: &mut EvidenceChest,
    guards_nearby: &[FormId],
    rng_seed: u64,
) -> ArrestOutcome {
    if !game.is_oblivion() {
        return ArrestOutcome::NotOblivion;
    }

    // Guard classification check kept explicit for caller contracts [design].
    let _is_guard = is_guard_actor(game, guard);
    game.oblivion_scripts.fame = fame;
    game.oblivion_scripts.infamy = infamy;

    // Sync any stolen items tracked externally into game.oblivion_scripts before resolving.
    let before_stolen = game.oblivion_scripts.stolen_items.clone();
    let pending: Vec<(FormId, u32)> = stolen.iter().map(|(&id, &cnt)| (id, cnt)).collect();
    for (item, cnt) in pending {
        let already = game.oblivion_scripts.stolen_items.get(&item).copied().unwrap_or(0);
        let target = i32::try_from(cnt).unwrap_or(i32::MAX);
        if target > already {
            record_stolen_item(game, item, target - already);
        }
    }

    let outcome = resolve_arrest(game, guard, choice, disposition, guards_nearby, rng_seed);
    match &outcome {
        ArrestOutcome::WentToJail { .. } => {
            // Only move units that `resolve_arrest` actually confiscated from `stolen_items`.
            let all_tracked = stolen.take_all();
            let mut confiscated = BTreeMap::new();
            for (item, count) in all_tracked {
                let remaining = game.oblivion_scripts.stolen_items.get(&item).copied().unwrap_or(0).max(0) as u32;
                let had_before = before_stolen.get(&item).copied().unwrap_or(0).max(0) as u32;
                let delta_removed = count.max(had_before).saturating_sub(remaining);
                if delta_removed > 0 {
                    confiscated.insert(item, delta_removed.min(count));
                }
            }
            if !confiscated.is_empty() {
                evidence.store(confiscated);
            }
        }
        ArrestOutcome::PaidFine {
            half_bounty_thief: false,
            ..
        } => {
            let _ = stolen.take_all();
        }
        ArrestOutcome::PaidFine {
            half_bounty_thief: true,
            ..
        }
        | ArrestOutcome::InsufficientGold { .. }
        | ArrestOutcome::ResistedArrest { .. }
        | ArrestOutcome::YieldSucceeded { .. }
        | ArrestOutcome::YieldRefused { .. }
        | ArrestOutcome::NotOblivion => {}
    }
    outcome
}

/// Registers a horse in canonical `game.oblivion_world.horses` (and marks ownership if owned).
pub fn register_horse_on_game(game: &mut Game<'_>, horse: HorseState) -> bool {
    if !game.is_oblivion() {
        return false;
    }
    let id = horse.form_id;
    let owned = horse.owned;
    game.oblivion_world.horses.insert(id, horse);
    if owned {
        own_horse(game, id);
    }
    true
}

/// Mounts `horse` inside an Oblivion game session, reusing `oblivion_systems::mount_horse`
/// and keeping canonical `game.oblivion_world.horses` in sync.
pub fn try_mount_horse(game: &mut Game<'_>, horse: &mut HorseState) -> bool {
    if !game.is_oblivion() {
        return false;
    }
    if horse.owned {
        own_horse(game, horse.form_id);
    }
    if mount_horse(game, horse.form_id) {
        horse.mounted = true;
        game.oblivion_world.horses.insert(horse.form_id, horse.clone());
        true
    } else {
        false
    }
}

/// Dismounts `horse` inside an Oblivion game session, reusing `oblivion_systems::dismount_horse`
/// and keeping canonical `game.oblivion_world.horses` in sync.
pub fn try_dismount_horse(game: &mut Game<'_>, horse: &mut HorseState) -> bool {
    if !game.is_oblivion() {
        return false;
    }
    if dismount_horse(game) {
        horse.mounted = false;
        if let Some(stored) = game.oblivion_world.horses.get_mut(&horse.form_id) {
            stored.mounted = false;
        }
        true
    } else {
        false
    }
}

fn set_pc_vampire_global(game: &mut Game<'_>, value: f32) {
    if let Some((id, _)) = game.world.forms.global_by_edid("PCVampire") {
        let _ = game.world.set_global(id, value);
    }
}

/// Synchronizes `game.oblivion_world.vampirism` and `game.oblivion_scripts` from the
/// Oblivion `PCVampire` global (`0` = none, `1..=4` = vampirism stage, `-1` = permanently
/// cured) `[documented: UESP CS PCVampire]`. Strictly gated on `game.is_oblivion()`.
pub fn sync_pc_vampire_from_global(game: &mut Game<'_>, value: f32) {
    if !game.is_oblivion() || !value.is_finite() {
        return;
    }
    if value < 0.0 {
        game.oblivion_scripts.is_vampire = false;
        game.oblivion_scripts.vampire_has_fed = false;
        game.oblivion_world.vampirism.stage = VampirismStage::None;
        game.oblivion_world.vampirism.hours_since_feed = 0.0;
        game.oblivion_world.vampirism.permanently_cured = true;
    } else if value >= 1.0 {
        let stage = if value >= 4.0 {
            VampirismStage::Stage4_100
        } else if value >= 3.0 {
            VampirismStage::Stage3_75
        } else if value >= 2.0 {
            VampirismStage::Stage2_50
        } else {
            VampirismStage::Stage1_25
        };
        game.oblivion_scripts.is_vampire = true;
        game.oblivion_world.vampirism.stage = stage;
        game.oblivion_world.vampirism.permanently_cured = false;
    } else {
        game.oblivion_scripts.is_vampire = false;
        game.oblivion_scripts.vampire_has_fed = false;
        game.oblivion_world.vampirism.stage = VampirismStage::None;
        game.oblivion_world.vampirism.hours_since_feed = 0.0;
    }
}

/// Canonical vampire feeding on `Game`, shared by `OP_VAMPIRE_FEED`, sleeping-NPC feeding,
/// and Vile Lair cattle feeding. Resets `game.oblivion_world.vampirism` to `Stage1_25` and
/// increments `game.oblivion_scripts.vampire_feed_count`.
pub fn feed_vampire_on_game(game: &mut Game<'_>) -> bool {
    if !game.is_oblivion() {
        return false;
    }
    if game.oblivion_world.vampirism.stage == VampirismStage::None && game.oblivion_scripts.is_vampire {
        game.oblivion_world.vampirism.stage = VampirismStage::Stage1_25;
    }
    if game.oblivion_world.vampirism.stage != VampirismStage::None {
        feed_on_sleeping_npc(&mut game.oblivion_world.vampirism);
        game.oblivion_scripts.is_vampire = true;
        game.oblivion_scripts.vampire_has_fed = true;
        game.oblivion_scripts.vampire_feed_count =
            game.oblivion_scripts.vampire_feed_count.saturating_add(1);
        set_pc_vampire_global(game, 1.0);
        true
    } else {
        // Still bump script counter if a script explicitly invoked VampireFeed while non-vampire.
        game.oblivion_scripts.vampire_has_fed = true;
        game.oblivion_scripts.vampire_feed_count =
            game.oblivion_scripts.vampire_feed_count.saturating_add(1);
        false
    }
}

/// Permanently cures vampirism on `Game` (`PCVampire = -1`), clearing active stage and
/// blocking re-infection `[documented: UESP Oblivion:Vampirism]`.
pub fn cure_vampirism_on_game(game: &mut Game<'_>) -> bool {
    if !game.is_oblivion() {
        return false;
    }
    let was_vampire = game.oblivion_scripts.is_vampire
        || game.oblivion_world.vampirism.stage != VampirismStage::None;
    game.oblivion_scripts.is_vampire = false;
    game.oblivion_scripts.vampire_has_fed = false;
    game.oblivion_world.vampirism.stage = VampirismStage::None;
    game.oblivion_world.vampirism.hours_since_feed = 0.0;
    game.oblivion_world.vampirism.permanently_cured = true;
    set_pc_vampire_global(game, -1.0);
    was_vampire
}

/// Canonical Chapel Altar prayer on `Game`: blocks when `infamy > fame` OR `crime_gold > 0`
/// `[documented: UESP Oblivion:Chapels]`, cures all standard diseases, and restores pools.
pub fn pray_at_chapel_altar_on_game(game: &mut Game<'_>) -> Option<ChapelPrayerOutcome> {
    if !game.is_oblivion() {
        return None;
    }
    let infamy = game.oblivion_scripts.infamy;
    let fame = game.oblivion_scripts.fame;
    if game.oblivion_scripts.crime_gold > 0 {
        return Some(ChapelPrayerOutcome::BlockedByInfamy { infamy, fame });
    }
    let obl = game.player.oblivion.as_mut()?;
    let outcome = pray_at_chapel_altar(
        &mut game.oblivion_world.chapel_altar,
        infamy,
        fame,
        obl,
        &mut game.oblivion_world.vampirism,
    );
    if matches!(outcome, ChapelPrayerOutcome::Blessed { .. }) {
        game.oblivion_scripts.pending_disease_cure = true;
    }
    Some(outcome)
}

/// Phase B single-call dispatch alias for Chapel Altar activation (strictly `is_oblivion()`-gated).
pub fn dispatch_chapel_altar_activation(game: &mut Game<'_>) -> Option<ChapelPrayerOutcome> {
    pray_at_chapel_altar_on_game(game)
}

impl From<crate::oblivion_dlc::WayshrineDeity> for NineDivine {
    fn from(d: crate::oblivion_dlc::WayshrineDeity) -> Self {
        use crate::oblivion_dlc::WayshrineDeity as W;
        match d {
            W::Akatosh => Self::Akatosh,
            W::Arkay => Self::Arkay,
            W::Dibella => Self::Dibella,
            W::Julianos => Self::Julianos,
            W::Kynareth => Self::Kynareth,
            W::Mara => Self::Mara,
            W::Stendarr => Self::Stendarr,
            W::TiberSeptim => Self::Talos,
            W::Zenithar => Self::Zenithar,
        }
    }
}

impl From<NineDivine> for crate::oblivion_dlc::WayshrineDeity {
    fn from(d: NineDivine) -> Self {
        use crate::oblivion_dlc::WayshrineDeity as W;
        match d {
            NineDivine::Akatosh => W::Akatosh,
            NineDivine::Arkay => W::Arkay,
            NineDivine::Dibella => W::Dibella,
            NineDivine::Julianos => W::Julianos,
            NineDivine::Kynareth => W::Kynareth,
            NineDivine::Mara => W::Mara,
            NineDivine::Stendarr => W::Stendarr,
            NineDivine::Talos => W::TiberSeptim,
            NineDivine::Zenithar => W::Zenithar,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::oblivion_rpg::{MasteryTier, OblivionAttribute};
    use crate::oblivion_systems::{FastTravelCheck, HorseDef};
    use fnv_esm::raw::{write_subrecords, Node, Record, Subrecord};
    use fnv_esm::{HeaderFormat, LoadOrder, Plugin, Schema};
    use fnv_script::FunctionTable;
    use fnv_sim::{FormStore, RefTable, SimConfig, World};
    use std::collections::BTreeSet;
    use std::path::Path;

    fn push_tes4_header(out: &mut Vec<u8>, record_count: i32) {
        let mut hedr = Vec::new();
        hedr.extend_from_slice(&1.0f32.to_le_bytes());
        hedr.extend_from_slice(&record_count.to_le_bytes());
        hedr.extend_from_slice(&0x800u32.to_le_bytes());
        let mut payload = Vec::new();
        payload.extend_from_slice(b"HEDR");
        payload.extend_from_slice(&(hedr.len() as u16).to_le_bytes());
        payload.extend_from_slice(&hedr);
        out.extend_from_slice(b"TES4");
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out.extend_from_slice(&1u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&payload);
    }

    fn push_raw_record(out: &mut Vec<u8>, sig: [u8; 4], form_id: u32, tes4: bool, subs: &[Subrecord]) {
        let raw = write_subrecords(subs);
        out.extend_from_slice(&sig);
        out.extend_from_slice(&(raw.len() as u32).to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&form_id.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        if !tes4 {
            out.extend_from_slice(&15u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
        }
        out.extend_from_slice(&raw);
    }

    fn push_grup(out: &mut Vec<u8>, label: &[u8; 4], gtype: u32, tes4: bool, body: &[u8]) {
        let hdr_len = if tes4 { 20 } else { 24 };
        out.extend_from_slice(b"GRUP");
        out.extend_from_slice(&((hdr_len + body.len()) as u32).to_le_bytes());
        out.extend_from_slice(label);
        out.extend_from_slice(&gtype.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        if !tes4 {
            out.extend_from_slice(&0u32.to_le_bytes());
        }
        out.extend_from_slice(body);
    }

    fn make_record(sig: [u8; 4], form_id: u32, subs: Vec<Subrecord>) -> Record {
        let mut buf = Vec::new();
        push_tes4_header(&mut buf, 1);
        push_raw_record(&mut buf, sig, form_id, true, &subs);
        let plugin = Plugin::parse(&buf, "test.esp".into()).unwrap();
        match plugin.nodes.into_iter().nth(1).unwrap() {
            Node::Record(r) => r,
            Node::Group(_) => panic!("expected single record node"),
        }
    }

    fn synthetic_game_env(tes4: bool) -> (crate::GameData, FormStore, RefTable) {
        let mut out = Vec::new();
        let mut hedr = Vec::new();
        hedr.extend_from_slice(&(if tes4 { 1.0f32 } else { 1.34f32 }).to_le_bytes());
        hedr.extend_from_slice(&4i32.to_le_bytes());
        hedr.extend_from_slice(&0x800u32.to_le_bytes());
        let mut payload = Vec::new();
        payload.extend_from_slice(b"HEDR");
        payload.extend_from_slice(&(hedr.len() as u16).to_le_bytes());
        payload.extend_from_slice(&hedr);
        out.extend_from_slice(b"TES4");
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out.extend_from_slice(&1u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        if !tes4 {
            out.extend_from_slice(&15u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
        }
        out.extend_from_slice(&payload);

        let mut misc_body = Vec::new();
        let mut val1 = [0u8; 8];
        val1[0..4].copy_from_slice(&1i32.to_le_bytes());
        push_raw_record(
            &mut misc_body,
            *b"MISC",
            0x0000_000F,
            tes4,
            &[
                Subrecord { sig: *b"EDID", data: b"Gold001\0".to_vec(), extended: false },
                Subrecord { sig: *b"DATA", data: val1.to_vec(), extended: false },
            ],
        );
        push_raw_record(
            &mut misc_body,
            *b"MISC",
            0x0000_7001,
            tes4,
            &[
                Subrecord { sig: *b"EDID", data: b"StolenCup\0".to_vec(), extended: false },
                Subrecord { sig: *b"DATA", data: val1.to_vec(), extended: false },
            ],
        );
        push_grup(&mut out, b"MISC", 0, tes4, &misc_body);

        let mut npc_body = Vec::new();
        push_raw_record(
            &mut npc_body,
            *b"NPC_",
            0x0000_0007,
            tes4,
            &[Subrecord { sig: *b"EDID", data: b"Player\0".to_vec(), extended: false }],
        );
        push_grup(&mut out, b"NPC_", 0, tes4, &npc_body);

        let mut cell_body = Vec::new();
        push_raw_record(
            &mut cell_body,
            *b"CELL",
            0x0000_1000,
            tes4,
            &[
                Subrecord { sig: *b"EDID", data: b"TestCell\0".to_vec(), extended: false },
                Subrecord { sig: *b"DATA", data: vec![1u8], extended: false },
            ],
        );
        let mut achr_body = Vec::new();
        push_raw_record(
            &mut achr_body,
            *b"ACHR",
            0x0000_0014,
            tes4,
            &[
                Subrecord { sig: *b"NAME", data: 0x0000_0007u32.to_le_bytes().to_vec(), extended: false },
                Subrecord { sig: *b"DATA", data: vec![0u8; 24], extended: false },
            ],
        );
        let mut persist = Vec::new();
        push_grup(&mut persist, &0x0000_1000u32.to_le_bytes(), 8, tes4, &achr_body);
        push_grup(&mut cell_body, &0x0000_1000u32.to_le_bytes(), 6, tes4, &persist);
        push_grup(&mut out, b"CELL", 0, tes4, &cell_body);

        let name = if tes4 { "Oblivion.esm" } else { "FalloutNV.esm" };
        let plugin = Plugin::parse(&out, name.into()).unwrap();
        let plugins = [plugin];
        let lo = LoadOrder::new(&plugins).unwrap();
        let schema_dir = fnv_esm::schema::schema_dir_for(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas"),
            if tes4 { HeaderFormat::Tes4 } else { HeaderFormat::Fallout },
        );
        let schema = Schema::load_dir(&schema_dir).unwrap();
        let mut forms = FormStore::build(&lo, &schema);
        forms.globals.insert(FormId(0x39), 8.0);
        forms.edids.insert("gamehour".into(), FormId(0x39));
        forms.globals.insert(FormId(0x3A), 1.0);
        forms.edids.insert("gamedayspassed".into(), FormId(0x3A));
        let refs = RefTable::build(&lo, &schema);
        let table = FunctionTable::builtin().unwrap();
        let functions: serde_json::Value =
            serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).unwrap();
        let data = crate::GameData::build(&lo, &schema, table, &functions, &refs);
        (data, forms, refs)
    }

    #[test]
    fn dlc_dispatch_consumption_and_tick_are_tes4_only() {
        use crate::oblivion_dlc::*;
        for tes4 in [false, true] {
            let (data, forms, refs) = synthetic_game_env(tes4);
            let world = World::new(&forms, &refs, SimConfig::default());
            let mut game = Game::new(&data, world, crate::GameConfig::default());
            assert!(!dispatch_isles_event(&mut game, IslesEvent::Killed(INGR_SE04_FELLDEW)));
            assert_eq!(dispatch_isles_event(&mut game, IslesEvent::Used(INGR_SE04_FELLDEW)), tes4);
            tick_live_dlc(&mut game, FELLDEW_EUPHORIA_DURATION_SECS, 1., 1.);
            let dlc = &game.oblivion_world.dlc;
            assert_eq!(dlc.shivering_isles.felldew_phase == FelldewPhase::Withdrawal, tes4);
            assert_eq!(dlc.battlehorn.forge_buff_active, tes4);
            assert_eq!(dlc.frostcrag.alchemy_buff_active, tes4);
            tick_live_dlc(&mut game, 1., 5000., 5000.);
            assert!(!game.oblivion_world.dlc.battlehorn.forge_buff_active);
        }
    }

    #[test]
    fn leveled_list_decode_12_and_8_byte_and_resolve() {
        let mut lvlo_12 = Vec::new();
        lvlo_12.extend_from_slice(&1u16.to_le_bytes());
        lvlo_12.extend_from_slice(&0u16.to_le_bytes());
        lvlo_12.extend_from_slice(&0x0001_0001u32.to_le_bytes());
        lvlo_12.extend_from_slice(&2u16.to_le_bytes());
        lvlo_12.extend_from_slice(&0u16.to_le_bytes());

        let mut lvlo_8 = Vec::new();
        lvlo_8.extend_from_slice(&5u16.to_le_bytes());
        lvlo_8.extend_from_slice(&0u16.to_le_bytes());
        lvlo_8.extend_from_slice(&0x0001_0002u32.to_le_bytes());

        let rec = make_record(
            *b"LVLC",
            0x0008_F032,
            vec![
                Subrecord { sig: *b"LVLD", data: vec![0], extended: false },
                Subrecord { sig: *b"LVLF", data: vec![LeveledListFlags::CALC_ALL_LEVELS], extended: false },
                Subrecord { sig: *b"LVLO", data: lvlo_12, extended: false },
                Subrecord { sig: *b"LVLO", data: lvlo_8, extended: false },
            ],
        );

        let def = decode_leveled_list(&rec, None).unwrap();
        assert_eq!(def.kind, LeveledListKind::Creature);
        assert_eq!(def.entries.len(), 2);
        assert_eq!(def.entries[0].count, 2);
        assert_eq!(def.entries[1].count, 1);

        let pick_l1 = resolve_leveled_list(&def, 1, 42);
        assert_eq!(pick_l1, vec![(FormId(0x0001_0001), 2)]);

        let pick_l10_a = resolve_leveled_list(&def, 10, 99);
        let pick_l10_b = resolve_leveled_list(&def, 10, 99);
        assert_eq!(pick_l10_a, pick_l10_b);
        assert_eq!(pick_l10_a.len(), 1);

        let mut all_def = def.clone();
        all_def.flags = LeveledListFlags::CALC_ALL_LEVELS | LeveledListFlags::USE_ALL;
        assert_eq!(resolve_leveled_list(&all_def, 10, 1).len(), 2);

        let mut never_def = def;
        never_def.chance_none = 100;
        assert!(resolve_leveled_list(&never_def, 10, 1).is_empty());
    }

    #[test]
    fn cell_respawn_73_hours() {
        let mut tracker = CellRespawnTracker::new();
        let cell = FormId(0x0000_1234);
        assert!(!tracker.should_respawn(cell, 100.0, f64::from(DEFAULT_HOURS_TO_RESPAWN_CELL)));
        tracker.mark_cleared(cell, 10.0);
        assert!(tracker.is_cleared(cell));
        assert!(!tracker.should_respawn(cell, 82.9, f64::from(DEFAULT_HOURS_TO_RESPAWN_CELL)));
        assert!(tracker.should_respawn(cell, 83.0, f64::from(DEFAULT_HOURS_TO_RESPAWN_CELL)));
        tracker.mark_respawned(cell, 83.0);
        assert!(!tracker.is_cleared(cell));
    }

    #[test]
    fn fact_aidt_decode_and_real_hostility() {
        let mut xnam = Vec::new();
        xnam.extend_from_slice(&0x0003_486Fu32.to_le_bytes());
        xnam.extend_from_slice(&(-50i32).to_le_bytes());
        let fact_rec = make_record(
            *b"FACT",
            0x0001_F1A6,
            vec![
                Subrecord { sig: *b"DATA", data: vec![0x02], extended: false },
                Subrecord { sig: *b"XNAM", data: xnam, extended: false },
            ],
        );
        let fact = decode_faction(&fact_rec, None).unwrap();
        assert_eq!(fact.flags, 0x02);
        assert_eq!(fact.reactions.len(), 1);
        assert_eq!(fact.reactions[0].modifier, -50);

        let mut aidt_bytes = [0u8; 12];
        aidt_bytes[0] = 5; // aggression
        aidt_bytes[1] = 80; // confidence
        aidt_bytes[2] = 50; // energy
        aidt_bytes[3] = 50; // responsibility
        aidt_bytes[4..8].copy_from_slice(&0x0001u32.to_le_bytes());
        aidt_bytes[8] = 14; // teaches Blade
        aidt_bytes[9] = 75; // max_training
        let ai = decode_aidt(&aidt_bytes).unwrap();
        assert_eq!(ai.teaches, Some(14));
        assert_eq!(ai.max_training, 75);

        assert_eq!(
            evaluate_hostility(&ai, std::slice::from_ref(&fact), &[FormId(0x0003_486F)], 50, 0, false, false, 1.0),
            HostilityVerdict::Hostile
        );
        assert_eq!(
            evaluate_hostility(&ai, &[fact], &[FormId(0x0009_9999)], 70, 0, false, false, 1.0),
            HostilityVerdict::Friendly
        );

        let coward = AiData { confidence: 10, ..ai };
        assert_eq!(
            evaluate_hostility(&coward, &[], &[], 50, 100, true, false, 0.5),
            HostilityVerdict::Neutral
        );
        assert_eq!(
            evaluate_hostility(&coward, &[], &[], 50, I_CRIME_GOLD_ATTACK_MIN, true, false, 0.5),
            HostilityVerdict::Flee
        );
    }

    #[test]
    fn essential_knockout_escort_chatter_and_shop_hours() {
        let mut ess = EssentialNpcState::Conscious;
        let hp = damage_essential_npc(&mut ess, 50.0, 999.0, 10.0);
        assert_eq!(hp, 1.0);
        assert!(matches!(ess, EssentialNpcState::Unconscious { .. }));
        assert!(!tick_essential_knockout(&mut ess, 5.0));
        assert!(tick_essential_knockout(&mut ess, 6.0));
        assert_eq!(ess, EssentialNpcState::Conscious);

        let mut escort = EscortFollowerState::Following;
        assert!(update_escort_across_door(&mut escort, 2, 1, false));
        assert_eq!(escort, EscortFollowerState::FollowingThroughDoor { target_cell: 2 });
        assert!(update_escort_across_door(&mut escort, 2, 2, true));
        assert_eq!(escort, EscortFollowerState::Following);

        let mut waiting = EscortFollowerState::Waiting;
        assert!(!update_escort_across_door(&mut waiting, 5, 1, false));
        assert_eq!(waiting, EscortFollowerState::Waiting);

        let mut chatter = ChatterScheduler::new(10.0);
        let topics = ["Mudcrabs", "Imperial City", "Kvatch"];
        let first = chatter.tick(0.0, &topics, 7).unwrap();
        assert!(chatter.tick(3.0, &topics, 7).is_none());
        let second = chatter.tick(10.0, &topics, 7).unwrap();
        assert_ne!(first, second);

        let shop = ShopHours::default();
        assert!(shop.is_open(12.0));
        assert!(!shop.is_open(23.0));
        assert!(shop.is_trespassing(23.0, true, false));
        assert!(!shop.is_trespassing(23.0, true, true));
    }

    #[test]
    fn all_21_skills_xp_level_up_quotes_and_84_perks() {
        let events = [
            SkillUseEvent::BladeHit,
            SkillUseEvent::BluntHit,
            SkillUseEvent::HandToHandHit,
            SkillUseEvent::BowHit,
            SkillUseEvent::BlockSuccess,
            SkillUseEvent::HeavyArmorHit,
            SkillUseEvent::LightArmorHit,
            SkillUseEvent::ArmorerRepair,
            SkillUseEvent::AthleticsRunTick,
            SkillUseEvent::AthleticsSwimTick,
            SkillUseEvent::AcrobaticsJump,
            SkillUseEvent::AcrobaticsFall,
            SkillUseEvent::DestructionHit,
            SkillUseEvent::RestorationCast,
            SkillUseEvent::AlterationCast,
            SkillUseEvent::ConjurationCast,
            SkillUseEvent::IllusionCast,
            SkillUseEvent::MysticismCast,
            SkillUseEvent::AlchemyCraft,
            SkillUseEvent::MercantileTrade,
            SkillUseEvent::SecurityPickSuccess,
            SkillUseEvent::SecurityBreak,
            SkillUseEvent::SneakAvoidTick,
            SkillUseEvent::SneakPickpocket,
            SkillUseEvent::SpeechcraftPersuade,
        ];
        let mut seen = BTreeSet::new();
        for ev in events {
            let (skill, xp) = skill_use_xp(ev);
            if ev == SkillUseEvent::SecurityBreak {
                assert_eq!(xp, 0.0);
            } else {
                assert!(xp > 0.0);
            }
            seen.insert(skill);
        }
        assert_eq!(seen.len(), 21);
        assert_eq!(skill_use_xp(SkillUseEvent::SecurityAutoAttempt), (OblivionSkill::Security, 1.5));
        assert_eq!(skill_use_xp(SkillUseEvent::AlchemyEatIngredient), (OblivionSkill::Alchemy, 0.5));

        // Exact UESP 0.25883 * level^1.5 curve check.
        let minor_lvl20 = uesp_required_skill_xp(20, false, false);
        let expected_lvl20 = 1.25 * (0.35_f32 * 20.0).powf(1.5);
        assert!((minor_lvl20 - expected_lvl20).abs() < 1e-4);
        assert!((uesp_required_skill_xp(20, true, true) - expected_lvl20 * 0.45).abs() < 1e-4);

        // GAP-21: Luck offset on 18 skills vs exempt Acrobatics/Athletics/Speechcraft (>100 scaling).
        assert_eq!(effective_skill_with_luck(OblivionSkill::Blade, 50, 100, 0), 70.0);
        assert_eq!(effective_skill_with_luck(OblivionSkill::Acrobatics, 100, 100, 50), 150.0);
        assert!(armorer_master_unlocked(80, 100, 0));

        // GAP-19: zero passive HP regen, constant 10/s standing Fatigue regen, Athletics running perks,
        // non-retroactive floor(Endurance/10) level-up HP gain.
        let mut vitals = OblivionCharacterState { health: 50.0, fatigue: 10.0, magicka: 10.0, ..Default::default() };
        tick_oblivion_vitals(&mut vitals, 10.0, false, false);
        assert_eq!(vitals.health, 50.0, "Original 2006 Oblivion has ZERO passive HP regen");
        assert!((vitals.fatigue - 110.0).abs() < 1e-3, "Standing Fatigue regen is constant 10/s");
        assert!(vitals.magicka > 10.0);
        let mag_before = vitals.magicka;
        tick_oblivion_vitals(&mut vitals, 10.0, false, true);
        assert_eq!(vitals.magicka, mag_before, "Stunted Magicka stops regen");
        assert_eq!(non_retroactive_level_up_health_gain(49), 4.0);
        assert_eq!(non_retroactive_level_up_health_gain(50), 5.0);
        assert_eq!(npc_drain_endurance_health_delta(-20), 0.0);

        // GAP-09: WornWeight + RaceHeight movement speed & over-encumbrance root.
        let naked = OblivionMovementInputs {
            carry_weight: 180.0,
            strength: 40.0,
            race_height: race_height_multiplier("High Elf", false),
            ..Default::default()
        };
        let encumbered = OblivionMovementInputs { carry_weight: 201.0, ..naked };
        let armored = OblivionMovementInputs { worn_heavy_weight: 100.0, ..naked };
        let heavy_master = OblivionMovementInputs { heavy_armor_skill: 100, ..armored };
        assert_eq!(compute_oblivion_movement_speed(&encumbered), 0.0);
        assert!(compute_oblivion_movement_speed(&naked) > compute_oblivion_movement_speed(&armored));
        assert!((compute_oblivion_movement_speed(&heavy_master) - compute_oblivion_movement_speed(&naked)).abs() < 1e-3);
        let bosmer = OblivionMovementInputs {
            race_height: race_height_multiplier("Wood Elf", false),
            ..naked
        };
        assert!(compute_oblivion_movement_speed(&naked) > compute_oblivion_movement_speed(&bosmer));

        // 84 Mastery perks & Acrobatics tier fixes (25 mid-air normal, 50 dodge/power, 75 half fatigue, 100 water jump).
        assert!(!acrobatics_can_attack_midair(24, false));
        assert!(acrobatics_can_attack_midair(25, false));
        assert!(!acrobatics_can_attack_midair(25, true));
        assert!(acrobatics_can_attack_midair(50, true));
        assert_eq!(acrobatics_jump_fatigue_cost(74), 30.0);
        assert_eq!(acrobatics_jump_fatigue_cost(75), 15.0);
        assert_eq!(light_armor_set_bonus_mult(100, true), 1.5);
        assert_eq!(light_armor_set_bonus_mult(100, false), 1.0);
        assert_eq!(security_tumblers_kept_on_break(100), 5);

        assert_eq!(MASTERY_PERKS.len(), 84);
        for skill in OblivionSkill::ALL {
            assert!(mastery_perk(skill, 24).is_none());
            assert_eq!(mastery_perk(skill, 25).unwrap().tier, MasteryTier::Apprentice);
            assert_eq!(mastery_perk(skill, 50).unwrap().tier, MasteryTier::Journeyman);
            assert_eq!(mastery_perk(skill, 75).unwrap().tier, MasteryTier::Expert);
            assert_eq!(mastery_perk(skill, 100).unwrap().tier, MasteryTier::Master);
            assert_eq!(unlocked_mastery_perks(skill, 100).len(), 4);
        }

        let mut quotes = BTreeSet::new();
        for lvl in 2..=20 {
            let q = level_up_lore_quote(lvl);
            assert!(!q.is_empty());
            assert!(quotes.insert(q), "duplicate level-up quote at level {lvl}");
        }
        assert!(!level_up_lore_quote(21).is_empty());

        let mut st = OblivionCharacterState::default();
        let (_, _) = apply_skill_use_event(&mut st, SkillUseEvent::BladeHit);
        st.major_skill_ups_since_level = 10;
        assert_eq!(
            SleepLevelUpSession::begin_sleep(&mut st, false, false, 8),
            Err(SleepLevelUpError::NotABed)
        );
        assert_eq!(
            SleepLevelUpSession::begin_sleep(&mut st, true, true, 8),
            Err(SleepLevelUpError::EnemiesNearby)
        );
        let session = SleepLevelUpSession::begin_sleep(&mut st, true, false, 8).unwrap();
        assert!(session.ready_to_level_up);
        assert_eq!(session.pending_new_level, 2);
        let new_lvl = session
            .commit(
                &mut st,
                [
                    OblivionAttribute::Strength,
                    OblivionAttribute::Endurance,
                    OblivionAttribute::Luck,
                ],
            )
            .unwrap();
        assert_eq!(new_lvl, 2);
    }

    #[test]
    fn stealth_pickpocket_fences_evidence_and_arrest_fnv_guard() {
        assert_eq!(sneak_attack_multiplier(SneakAttackKind::OneHandedMelee, 24), 4.0);
        assert_eq!(sneak_attack_multiplier(SneakAttackKind::OneHandedMelee, 25), 6.0);
        assert_eq!(sneak_attack_multiplier(SneakAttackKind::HandToHand, 25), 6.0);
        assert_eq!(sneak_attack_multiplier(SneakAttackKind::Bow, 24), 2.0);
        assert_eq!(sneak_attack_multiplier(SneakAttackKind::Bow, 25), 3.0);
        assert_eq!(sneak_attack_multiplier(SneakAttackKind::TwoHandedMelee, 100), 1.0);
        assert_eq!(sneak_attack_multiplier(SneakAttackKind::Spell, 100), 1.0);
        assert_eq!(effective_sneak_or_power_attack_multiplier(6.0, 3.0), 6.0);

        let hidden_in = StealthEyeInputs {
            light_level: 10.0,
            boot_weight: 0.0,
            moving: false,
            running: false,
            sneaking: true,
            target_sleeping: true,
            target_in_combat: false,
            distance: 500.0,
            has_los: false,
            sneak_skill: 80,
            chameleon_pct: 25.0,
            ..Default::default()
        };
        assert_eq!(compute_stealth_detection(&hidden_in).1, StealthStatus::Hidden);

        // Exterior range is 3000 (2x interior 1500); sound ignores walls (fSneakSoundLosMult = 1.0).
        let loud_in = StealthEyeInputs {
            light_level: 100.0,
            boot_weight: 30.0,
            wearing_boots: true,
            moving: true,
            running: true,
            sneaking: true,
            target_sleeping: false,
            target_in_combat: true,
            distance: 100.0,
            has_los: true,
            sneak_skill: 10,
            chameleon_pct: 0.0,
            ..Default::default()
        };
        assert_eq!(compute_stealth_detection(&loud_in).1, StealthStatus::Detected);
        let wall_sound = StealthEyeInputs {
            light_level: 0.0,
            has_los: false,
            boot_weight: 30.0,
            wearing_boots: true,
            moving: true,
            running: true,
            sneaking: true,
            distance: 100.0,
            sneak_skill: 10,
            ..Default::default()
        };
        assert_eq!(compute_stealth_detection(&wall_sound).1, StealthStatus::Detected);
        let ext_far = StealthEyeInputs { exterior: true, distance: 2000.0, ..loud_in };
        assert!(compute_stealth_detection(&ext_far).0 != 0.0);
        let int_far = StealthEyeInputs { exterior: false, distance: 2000.0, ..loud_in };
        assert_eq!(compute_stealth_detection(&int_far), (0.0, StealthStatus::Hidden));

        // Pickpocket [5%, 85%], 100% paralyzed non-Essential, reverse-pickpocket 0-weight rule.
        let pp_max = pickpocket_success_chance(100, 5, 1, 0.0, true);
        assert!((pp_max - F_PICKPOCKET_MAX_CHANCE).abs() < 1e-4);
        let pp_min = pickpocket_success_chance(5, 100, 1000, 50.0, false);
        assert!((pp_min - F_PICKPOCKET_MIN_CHANCE).abs() < 1e-4);
        assert_eq!(pickpocket_effective_chance(5, 100, 1000, 50.0, false, true, false), 100.0);
        assert!(pickpocket_effective_chance(5, 100, 1000, 50.0, false, true, true) < 100.0);
        assert!(can_reverse_pickpocket_item(0.0));
        assert!(!can_reverse_pickpocket_item(0.1));
        let mut pp_cd = PickpocketCooldownTracker::default();
        pp_cd.record_caught(FormId(0x42), 3);
        assert!(pp_cd.is_blocked_until_midnight(FormId(0x42), 3));
        assert!(!pp_cd.is_blocked_until_midnight(FormId(0x42), 4));

        assert!(!fence_sell_allowed(true, false, 100, 600));
        assert!(fence_sell_allowed(true, true, 100, 600));
        assert!(!fence_sell_allowed(true, true, 700, 600));
        assert_eq!(FenceTier::unlocked_for_total(100), Some(FenceTier::LucianaGalena));

        let mut stolen = StolenInventory::new();
        stolen.add(FormId(0x0005_0001), 3);
        let mut evidence = EvidenceChest::new();
        evidence.store(stolen.take_all());
        assert_eq!(evidence.count(FormId(0x0005_0001)), 3);
        let reclaimed = evidence.reclaim_evidence();
        assert_eq!(reclaimed.get(&FormId(0x0005_0001)), Some(&3));
        assert!(evidence.is_empty());

        // Zero FNV state change: non-Oblivion arrest_flow must be a strict no-op.
        let (fnv_data, fnv_forms, fnv_refs) = synthetic_game_env(false);
        let fnv_world = World::new(&fnv_forms, &fnv_refs, SimConfig::default());
        let mut fnv_game = Game::new(&fnv_data, fnv_world, crate::GameConfig::default());
        let mut stolen2 = StolenInventory::new();
        stolen2.add(FormId(0x0000_7001), 1);
        let mut ev2 = EvidenceChest::new();
        let outcome = arrest_flow(
            &mut fnv_game,
            FormId(0x0001),
            ArrestChoice::GoToJail,
            50,
            10,
            0,
            &mut stolen2,
            &mut ev2,
            &[],
            1,
        );
        assert_eq!(outcome, ArrestOutcome::NotOblivion);
        assert_eq!(stolen2.count(FormId(0x0000_7001)), 1);
        assert!(ev2.is_empty());

        // Oblivion GoToJail preserves confiscated stolen items in EvidenceChest for reclaim.
        let (obl_data, obl_forms, obl_refs) = synthetic_game_env(true);
        let mut obl_world = World::new(&obl_forms, &obl_refs, SimConfig::default());
        let _ = obl_world.add_item(FormId::PLAYER_REF, FormId(0x0000_7001), 2);
        let mut obl_game = Game::new(&obl_data, obl_world, crate::GameConfig::default());
        obl_game.player.oblivion = Some(OblivionCharacterState::default());
        obl_game.oblivion_scripts.crime_gold = 250;
        let mut obl_stolen = StolenInventory::new();
        obl_stolen.add(FormId(0x0000_7001), 2);
        let mut obl_ev = EvidenceChest::new();
        let jail = arrest_flow(
            &mut obl_game,
            FormId(0x0000_9999),
            ArrestChoice::GoToJail,
            50,
            10,
            2,
            &mut obl_stolen,
            &mut obl_ev,
            &[],
            7,
        );
        assert!(matches!(jail, ArrestOutcome::WentToJail { days_served: 3, .. }));
        assert_eq!(obl_stolen.total_units(), 0);
        assert_eq!(obl_ev.count(FormId(0x0000_7001)), 2);
        let got_back = obl_ev.reclaim_evidence();
        assert_eq!(got_back.get(&FormId(0x0000_7001)), Some(&2));
    }

    #[test]
    fn horse_armor_and_bounty_and_bone_constants() {
        assert_eq!(HORSE_ATTACH_BONE, "Bip02 Spine1");
        assert_eq!(steal_horse_bounty(), 250);
        let def = HorseDef {
            form_id: FormId(0x0003_2BF4),
            name: "Shadowmere".to_string(),
            speed_mult: 1.8,
        };
        let mut horse = HorseState::from_def(&def, 500.0, true, true);
        equip_horse_armor(&mut horse, HorseArmorKind::Elven);
        assert_eq!(horse.max_health, HORSE_ARMOR_MAX_HEALTH_CAP);
        assert!(can_open_shadowmere_storage(&horse, true));
        assert!(!can_open_shadowmere_storage(&horse, false));
        assert!(can_mount_while_encumbered(200.0, 40.0));
        assert!(!can_mount_while_encumbered(200.5, 40.0));
        assert_eq!(horse.armor.mesh_path(), Some(HORSE_ARMOR_ELVEN_NIF));
        assert!(horse_effective_speed(&horse, 50) > 1.8);
        assert_eq!(
            mounted_fast_travel_check(&FastTravelCheck {
                mounted: true,
                ..FastTravelCheck::default()
            }),
            Ok(())
        );
    }

    #[test]
    fn interactive_world_flora_stones_traps_fall_vamp_altars_wayshrines() {
        let mut nirn = FloraNode {
            form_id: FORM_NIRNROOT_PLANT,
            ingredient: FORM_NIRNROOT_INGREDIENT,
            is_nirnroot: true,
            harvested: false,
            respawn_hour: None,
            position: [0.0, 0.0, 0.0],
        };
        assert_eq!(NirnrootTracker::hum_sfx_for_distance(&nirn, 500.0), Some(SFX_NIRNROOT_HUM));
        assert_eq!(nirn.harvest(0.0, 73.0), Some(FORM_NIRNROOT_INGREDIENT));
        assert_eq!(nirn.harvest(500.0, 73.0), None);
        assert_eq!(NirnrootTracker::hum_sfx_for_distance(&nirn, 10.0), None);

        let mut st = OblivionCharacterState { magicka: 5.0, ..Default::default() };
        assert!(use_welkynd_stone(&mut st) > 0.0);
        assert_eq!(st.magicka, st.max_magicka());

        let mut charges = [(10.0, 100.0), (50.0, 50.0)];
        assert_eq!(use_varla_stone(&mut charges), 1);
        assert_eq!(charges[0].0, 100.0);

        let mut trap = AyleidTrapState::new(AyleidTrapKind::SwingingBlade, 35.0, 5.0);
        assert_eq!(trap.trigger(), Some(35.0));
        assert_eq!(trap.trigger(), None);
        assert!(!trap.tick_reset(2.0));
        assert!(trap.tick_reset(3.5));
        assert!(trap.armed);

        let mut elev = MovingMechanism::new(MovingMechanismKind::Elevator, 0.5);
        elev.activate();
        assert!((elev.tick(1.0) - 0.5).abs() < 1e-4);
        assert!((elev.tick(2.0) - 1.0).abs() < 1e-4);

        assert_eq!(fall_damage(0.5, 50, 1.0), 0.0);
        assert!(fall_damage(2.0, 10, 1.0) > fall_damage(2.0, 90, 1.0));

        let drop = ItemDropDescriptor::new(
            FORM_WELKYND_STONE,
            1,
            [1.0, 2.0, 3.0],
            [0.0, 0.0, -1.0],
            DropMaterial::Stone,
            DropWeightClass::Light,
        );
        assert_eq!(
            drop.physics_sfx,
            "sound\\fx\\phy\\genericcollisions\\stone\\light\\phy_stone_l_01.wav"
        );

        let mut vd = VampireDiseaseState {
            diseases: vec![ActiveDisease {
                form_id: FORM_VAMP_DISEASE,
                name: "Porphyric Hemophilia".to_string(),
                incubation_hours: 0.0,
                drained_attrs: Vec::new(),
            }],
            ..VampireDiseaseState::default()
        };
        advance_disease_hours(&mut vd, 72.0, true);
        assert_eq!(vd.stage, VampirismStage::Stage1_25);
        assert_eq!(vd.stage.sun_damage_per_sec(), 0.0);
        advance_disease_hours(&mut vd, 72.0, false);
        assert_eq!(vd.stage, VampirismStage::Stage4_100);
        assert_eq!(vd.stage.sun_damage_per_sec(), 8.0);
        assert_eq!(vd.stage.attribute_bonus(), 20);
        assert!(feed_on_sleeping_npc(&mut vd));
        assert_eq!(vd.stage, VampirismStage::Stage1_25);

        let mut altar = ChapelAltarState::default();
        assert!(matches!(
            pray_at_chapel_altar(&mut altar, 10, 5, &mut st, &mut vd),
            ChapelPrayerOutcome::BlockedByInfamy { .. }
        ));
        vd.diseases.push(ActiveDisease {
            form_id: FORM_DISEASE_ROCKJOINT,
            name: "Rockjoint".to_string(),
            incubation_hours: 1.0,
            drained_attrs: vec![(OblivionAttribute::Agility, 10)],
        });
        assert!(matches!(
            pray_at_chapel_altar(&mut altar, 2, 10, &mut st, &mut vd),
            ChapelPrayerOutcome::Blessed { diseases_cured: 1, blessing_spell: FORM_ALTAR_NINE_BLESSING }
        ));

        let mut ws = WayshrineTracker::new();
        for div in NineDivine::ALL {
            assert!(!ws.all_nine_visited());
            ws.visit(div);
        }
        assert!(ws.all_nine_visited());

        // GAP-30: 35 Ayleid Wells, 20 Doomstones (night-only), 3 Runestones.
        let mut wells = AyleidWellTracker::new();
        st.magicka = 0.0;
        let well_ok = wells.activate_well(FormId(0x9001), 1, &mut st, 1.0, 0.0, 50.0);
        assert!(matches!(well_ok, AyleidWellOutcome::Blessed { fortify_magicka: 50.0, .. }));
        assert_eq!(
            wells.activate_well(FormId(0x9001), 1, &mut st, 1.0, 0.0, 50.0),
            AyleidWellOutcome::AlreadyUsedToday
        );
        assert!(matches!(
            wells.activate_well(FormId(0x9001), 2, &mut st, 1.0, 50.0, 10.0),
            AyleidWellOutcome::Blessed { absorbed_by_spell_absorption: true, .. }
        ));

        assert_eq!(DoomstoneKind::ALL_20.len(), 20);
        let mut doom = DoomstoneTracker::new();
        assert_eq!(doom.activate(DoomstoneKind::Tower, 12.0, 0, 0), DoomstoneOutcome::DaytimeRejected);
        assert_eq!(
            doom.activate(DoomstoneKind::Tower, 22.0, 0, 0),
            DoomstoneOutcome::GrantedPower { stone: DoomstoneKind::Tower, replaced_birthsign_stone: None }
        );
        assert_eq!(
            doom.activate(DoomstoneKind::Dragon, 22.0, 30, 10),
            DoomstoneOutcome::InsufficientRenown { have: 40, required: 70 }
        );
        assert_eq!(
            doom.activate(DoomstoneKind::Dragon, 22.0, 50, 20),
            DoomstoneOutcome::GrantedPower { stone: DoomstoneKind::Dragon, replaced_birthsign_stone: None }
        );

        let mut runes = RunestoneTracker::new();
        st.skills[OblivionSkill::Blade.index()] = 40;
        st.skills[OblivionSkill::Blunt.index()] = 40;
        assert!(matches!(
            runes.activate(RunestoneKind::Hestra, 1, &mut st),
            RunestoneOutcome::Conjured { weapon: RunestoneWeaponChoice::Blunt, .. }
        ));
        assert_eq!(runes.activate(RunestoneKind::Hestra, 1, &mut st), RunestoneOutcome::AlreadyUsedToday);
    }
}
