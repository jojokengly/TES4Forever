//! Wave 14.2 (`T106`) targeted integration tests for:
//! - `M2`/`P1-19`: Retired DLC wrappers return safe no-ops; Chapel Altar remains active
//! - `P1-13`: `tick_oblivion_vitals_guarded` single-owner monotonic regen clock guard
//! - `P1-14`: `evaluate_theft_crime` unwitnessed vs witnessed alarm/bounty behavior
//! - `P1-15`/`P1-18`: `Game::is_horse_stolen` (CTDA `282`) and `Game::used_item_level` (CTDA `258`)
//! - `P1-16`: `CellRespawnTracker` departure clock (`mark_departed` / `should_respawn_after_departure`)
//! - Strict FNV/TTW isolation guards (`!is_oblivion()` returns `false` / `0.0` / `None`).

use fnv_esm::{HeaderFormat, LoadOrder, Plugin, Schema};
use fnv_game::data::GameData;
use fnv_game::game::{Game, GameConfig};
use fnv_game::oblivion_dlc::{ArmoredHorseSlot, HorseArmorKind};
use fnv_game::oblivion_living_world::{
    dispatch_chapel_altar_activation, tick_oblivion_vitals_guarded, CellRespawnTracker,
    ChapelPrayerOutcome, HorseState,
};
use fnv_game::oblivion_quests_dlc::{
    consume_beating_heart_on_game, dispatch_horse_armor_apply, dispatch_mehrunes_razor_strike,
    dispatch_orrery_console_activate, dispatch_spell_tome_read, dispatch_thieves_den_plunder_collect,
    dispatch_thieves_den_skeleton_kill,
};
use fnv_game::oblivion_rpg::OblivionCharacterState;
use fnv_game::oblivion_systems::{evaluate_theft_crime, CrimeKind};
use fnv_script::FunctionTable;
use fnv_sim::{FormId, FormStore, RefTable, SimConfig, World};
use std::path::Path;

const TEST_TOME: FormId = FormId(0x0000_2201);
const TEST_SPELL: FormId = FormId(0x0000_2202);
const TEST_HORSE: FormId = FormId(0x0000_3301);

fn push_record(
    out: &mut Vec<u8>,
    sig: &[u8; 4],
    form_id: u32,
    tes4: bool,
    subs: &[(&[u8; 4], &[u8])],
) {
    let mut payload = Vec::new();
    for (ss, sd) in subs {
        payload.extend_from_slice(*ss);
        payload.extend_from_slice(&(sd.len() as u16).to_le_bytes());
        payload.extend_from_slice(sd);
    }
    out.extend_from_slice(sig);
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&form_id.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    if !tes4 {
        out.extend_from_slice(&15u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
    }
    out.extend_from_slice(&payload);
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

fn build_plugin(tes4: bool, name: &str, extra_edid_spel: Option<(&[u8], u32)>) -> Plugin {
    let mut hedr = Vec::new();
    hedr.extend_from_slice(&(if tes4 { 1.0f32 } else { 1.34f32 }).to_le_bytes());
    hedr.extend_from_slice(&8i32.to_le_bytes());
    hedr.extend_from_slice(&0x800u32.to_le_bytes());
    let mut payload = Vec::new();
    payload.extend_from_slice(b"HEDR");
    payload.extend_from_slice(&(hedr.len() as u16).to_le_bytes());
    payload.extend_from_slice(&hedr);

    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"TES4");
    bytes.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    bytes.extend_from_slice(&1u32.to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes());
    if !tes4 {
        bytes.extend_from_slice(&15u16.to_le_bytes());
        bytes.extend_from_slice(&0u16.to_le_bytes());
    }
    bytes.extend_from_slice(&payload);

    let mut misc_body = Vec::new();
    let mut data10 = [0u8; 8];
    data10[0..4].copy_from_slice(&10i32.to_le_bytes());
    push_record(
        &mut misc_body,
        b"MISC",
        0x0000_000F,
        tes4,
        &[(b"EDID", b"Gold001\0"), (b"DATA", &data10)],
    );
    push_record(
        &mut misc_body,
        b"MISC",
        TEST_TOME.0,
        tes4,
        &[(b"EDID", b"TestTome\0"), (b"DATA", &data10)],
    );
    push_grup(&mut bytes, b"MISC", 0, tes4, &misc_body);

    if let Some((edid, fid)) = extra_edid_spel {
        let mut spel_body = Vec::new();
        push_record(
            &mut spel_body,
            b"SPEL",
            fid,
            tes4,
            &[(b"EDID", edid)],
        );
        push_grup(&mut bytes, b"SPEL", 0, tes4, &spel_body);
    }

    let mut npc_body = Vec::new();
    push_record(&mut npc_body, b"NPC_", 0x0000_0007, tes4, &[(b"EDID", b"Player\0")]);
    push_grup(&mut bytes, b"NPC_", 0, tes4, &npc_body);

    let mut cell_body = Vec::new();
    push_record(
        &mut cell_body,
        b"CELL",
        0x0000_1000,
        tes4,
        &[(b"EDID", b"TestCell\0"), (b"DATA", &[1u8])],
    );
    let mut achr_body = Vec::new();
    push_record(
        &mut achr_body,
        b"ACHR",
        0x0000_0014,
        tes4,
        &[(b"NAME", &0x0000_0007u32.to_le_bytes()), (b"DATA", &[0u8; 24])],
    );
    let mut persist = Vec::new();
    push_grup(&mut persist, &0x0000_1000u32.to_le_bytes(), 8, tes4, &achr_body);
    push_grup(&mut cell_body, &0x0000_1000u32.to_le_bytes(), 6, tes4, &persist);
    push_grup(&mut bytes, b"CELL", 0, tes4, &cell_body);

    Plugin::parse(&bytes, name.into()).unwrap()
}

fn env_for(plugins: &[Plugin], tes4: bool) -> (GameData, FormStore, RefTable) {
    let lo = LoadOrder::new(plugins).unwrap();
    let schema_dir = fnv_esm::schema::schema_dir_for(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas"),
        if tes4 { HeaderFormat::Tes4 } else { HeaderFormat::Fallout },
    );
    let schema = Schema::load_dir(&schema_dir).unwrap();
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let table = FunctionTable::builtin().unwrap();
    let functions: serde_json::Value =
        serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).unwrap();
    let data = GameData::build(&lo, &schema, table, &functions, &refs);
    (data, forms, refs)
}

#[test]
fn beating_heart_shortcut_retired_across_load_order() {
    let plugins = [
        build_plugin(true, "Oblivion.esm", None),
        build_plugin(true, "DLCMehrunesRazor.esp", Some((b"SynthDisease\0", 0x0000_0888))),
    ];
    let (data, forms, refs) = env_for(&plugins, true);
    let world = World::new(&forms, &refs, SimConfig::default());
    let mut game = Game::new(&data, world, GameConfig::default());
    // Retired hardcoded Beating Heart shortcut returns None and leaves infamy untouched.
    assert_eq!(consume_beating_heart_on_game(&mut game), None);
    assert_eq!(game.oblivion_scripts.infamy, 0);
}

#[test]
fn cell_respawn_departure_clock_waits_for_absence() {
    let mut tracker = CellRespawnTracker::new();
    let cell = FormId(0x0000_4444);
    tracker.mark_cleared(cell, 10.5);
    // Still inside cell at hour 200 -> departing now starts the 72h clock at hour 201.
    tracker.mark_departed(cell, 200.25);
    assert!(!tracker.should_respawn_after_departure(cell, 272.9, 72.0));
    assert!(tracker.should_respawn_after_departure(cell, 273.0, 72.0));
    tracker.mark_respawned(cell, 273.0);
    assert!(tracker.last_departed(cell).is_none());
    assert!(!tracker.is_cleared(cell));
}

#[test]
fn guarded_vitals_regen_prevents_double_tick_on_same_timestamp() {
    let mut st = OblivionCharacterState {
        health: 40.0,
        magicka: 10.0,
        fatigue: 10.0,
        ..Default::default()
    };
    let mut clock = None;

    // First call seeds clock only (0 regen).
    assert_eq!(tick_oblivion_vitals_guarded(&mut st, &mut clock, 5.0, false, false), 0.0);
    assert_eq!(st.magicka, 10.0);
    // Duplicate call at same timestamp performs 0 regen.
    assert_eq!(tick_oblivion_vitals_guarded(&mut st, &mut clock, 5.0, false, false), 0.0);
    assert_eq!(st.magicka, 10.0);
    // Advancing 1.0s applies regen once; passive HP regen stays 0.
    assert!((tick_oblivion_vitals_guarded(&mut st, &mut clock, 6.0, false, false) - 1.0).abs() < 1e-6);
    assert_eq!(st.health, 40.0);
    assert!(st.magicka > 10.0);
    assert!((st.fatigue - 20.0).abs() < 1e-3);
}

#[test]
fn phase_b_dispatch_helpers_and_horse_conditions_obey_oblivion_and_fnv_guards() {
    let obl_plugins = [build_plugin(true, "Oblivion.esm", None)];
    let (obl_data, obl_forms, obl_refs) = env_for(&obl_plugins, true);
    let mut obl_world = World::new(&obl_forms, &obl_refs, SimConfig::default());
    let _ = obl_world.add_item(FormId::PLAYER_REF, TEST_TOME, 1);
    let mut g = Game::new(&obl_data, obl_world, GameConfig::default());
    g.player.oblivion = Some(OblivionCharacterState::default());

    // Horse ownership condition (CTDA 282).
    g.oblivion_world.horses.insert(
        TEST_HORSE,
        HorseState {
            form_id: TEST_HORSE,
            name: "Paint Horse".to_string(),
            owned: false,
            mounted: true,
            base_health: 200.0,
            health: 200.0,
            max_health: 200.0,
            speed_mult: 1.5,
            armor: fnv_game::oblivion_living_world::HorseArmorKind::None,
            is_essential: false,
        },
    );
    g.oblivion_scripts.last_ridden_horse = Some(TEST_HORSE);
    assert!(g.is_horse_stolen(None));
    assert!(g.is_horse_stolen(Some(TEST_HORSE)));
    g.oblivion_scripts.owned_horses.insert(TEST_HORSE);
    assert!(!g.is_horse_stolen(Some(TEST_HORSE)));
    assert_eq!(g.used_item_level(None), 0.0);

    // Unwitnessed theft adds 0 bounty; witnessed theft adds bounty.
    assert_eq!(evaluate_theft_crime(&mut g, CrimeKind::Theft, FormId::PLAYER_REF, 100, None, &[]), 0);
    assert_eq!(g.oblivion_scripts.crime_gold, 0);
    assert!(evaluate_theft_crime(&mut g, CrimeKind::Theft, FormId::PLAYER_REF, 100, None, &[FormId(0x0000_9999)]) > 0);
    assert!(matches!(
        dispatch_chapel_altar_activation(&mut g),
        Some(ChapelPrayerOutcome::BlockedByInfamy { .. })
    ));

    // Retired hardcoded DLC dispatch shortcuts return safe no-ops without mutating state.
    assert_eq!(dispatch_spell_tome_read(&mut g, TEST_TOME, TEST_SPELL), None);
    assert!(!dispatch_thieves_den_skeleton_kill(&mut g));
    assert_eq!(dispatch_thieves_den_plunder_collect(&mut g, 1.0), 0);
    assert_eq!(dispatch_orrery_console_activate(&mut g, 1.0), None);
    assert!(!dispatch_mehrunes_razor_strike(&mut g, false, false, 100, 1.0));
    assert!(!dispatch_mehrunes_razor_strike(&mut g, true, false, 100, 0.0));
    assert_eq!(dispatch_horse_armor_apply(&mut g, ArmoredHorseSlot::PaintWeynon, HorseArmorKind::Elven, 2), None);

    // Strict FNV/TTW isolation guard.
    let fnv_plugins = [build_plugin(false, "FalloutNV.esm", None)];
    let (fnv_data, fnv_forms, fnv_refs) = env_for(&fnv_plugins, false);
    let fnv_world = World::new(&fnv_forms, &fnv_refs, SimConfig::default());
    let mut fg = Game::new(&fnv_data, fnv_world, GameConfig::default());
    assert!(!fg.is_horse_stolen(Some(TEST_HORSE)));
    assert_eq!(fg.used_item_level(Some(TEST_HORSE)), 0.0);
    assert_eq!(consume_beating_heart_on_game(&mut fg), None);
    assert_eq!(dispatch_chapel_altar_activation(&mut fg), None);
    assert_eq!(dispatch_spell_tome_read(&mut fg, TEST_TOME, TEST_SPELL), None);
    assert!(!dispatch_mehrunes_razor_strike(&mut fg, false, false, 100, 0.0));
}
