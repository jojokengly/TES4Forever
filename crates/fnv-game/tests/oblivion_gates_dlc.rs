//! Tests for the generic record-flag portal / return-anchor APIs, the inert DLC
//! shims still called by engine code, and save-state round trips.

use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_game::data::GameData;
use fnv_game::game::{Game, GameConfig};
use fnv_game::oblivion_dlc::{
    cyclic_phase_index, pray_shrine_of_sithis, summon_frostcrag_atronach, use_font_of_renewal,
    ArmoredHorseSlot, AtronachKind, FelldewPhase, FrostcragState, HorseArmorKind, OblivionDlcState,
    SiCourtChoice, VileLairState, WayshrineDeity,
};
use fnv_game::oblivion_gates::{
    activate_sigil_stone, activate_sigil_stone_on_game, close_current_gate_scripted_on_game,
    close_current_gate_scripted_with_flags_on_game, close_specific_gate_idempotent_on_game,
    enter_oblivion_gate, enter_oblivion_gate_on_game, is_oblivion_gate_door_in,
    is_oblivion_plane_world_in, record_gate_entry_anchor_on_game, ArenaTeam, GateReturnAnchor,
    OblivionGateState, PlayerHouseId, SigilCollapseOutcome, SpectatorBet,
};
use fnv_game::oblivion_rpg::OblivionCharacterState;
use fnv_script::FunctionTable;
use fnv_sim::{FormId, FormStore, RefTable, SimConfig, World};
use std::path::Path;

const TEST_CELL: FormId = FormId(0x0000_1000);
const TEST_CELL_DEST: FormId = FormId(0x0000_1001);
const TEST_WORLD_DEST: FormId = FormId(0x0008_0001);
const TEST_WORLD_PLAIN: FormId = FormId(0x0008_0002);
const TEST_DOOR_GATE: FormId = FormId(0x0008_0003);
const TEST_DOOR_PLAIN: FormId = FormId(0x0008_0004);
const TEST_GATE_REF: FormId = FormId(0x0009_0002);
const TEST_GATE_REF_2: FormId = FormId(0x0009_0003);
const TEST_OBELISK_REF: FormId = FormId(0x0009_0004);
const TEST_ITEM: FormId = FormId(0x0009_0005);

fn push_record(out: &mut Vec<u8>, sig: &[u8; 4], form_id: u32, tes4: bool, subs: &[(&[u8; 4], &[u8])]) {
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

fn synthetic_game_data(tes4: bool) -> (GameData, FormStore, RefTable) {
    let mut out = Vec::new();
    let mut hedr = Vec::new();
    hedr.extend_from_slice(&(if tes4 { 1.0f32 } else { 1.34f32 }).to_le_bytes());
    hedr.extend_from_slice(&1u32.to_le_bytes());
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

    let mut npc = Vec::new();
    push_record(&mut npc, b"NPC_", FormId::PLAYER_BASE.0, tes4, &[(b"EDID", b"Player\0")]);
    push_grup(&mut out, b"NPC_", 0, tes4, &npc);

    let mut misc = Vec::new();
    push_record(&mut misc, b"MISC", TEST_ITEM.0, tes4, &[(b"EDID", b"TestItem\0")]);
    push_grup(&mut out, b"MISC", 0, tes4, &misc);

    let mut acti = Vec::new();
    push_record(&mut acti, b"ACTI", TEST_OBELISK_REF.0, tes4, &[(b"EDID", b"TestActivator\0")]);
    push_grup(&mut out, b"ACTI", 0, tes4, &acti);

    let mut doors = Vec::new();
    push_record(&mut doors, b"DOOR", TEST_DOOR_GATE.0, tes4, &[(b"EDID", b"TestFlaggedDoor\0"), (b"FNAM", &[0x01u8])]);
    push_record(&mut doors, b"DOOR", TEST_DOOR_PLAIN.0, tes4, &[(b"EDID", b"TestPlainDoor\0"), (b"FNAM", &[0x00u8])]);
    push_grup(&mut out, b"DOOR", 0, tes4, &doors);

    let mut wrlds = Vec::new();
    push_record(&mut wrlds, b"WRLD", TEST_WORLD_DEST.0, tes4, &[(b"EDID", b"TestFlaggedWorld\0"), (b"DATA", &[0x07u8])]);
    push_record(&mut wrlds, b"WRLD", TEST_WORLD_PLAIN.0, tes4, &[(b"EDID", b"TestPlainWorld\0"), (b"DATA", &[0x00u8])]);
    push_grup(&mut out, b"WRLD", 0, tes4, &wrlds);

    let mut cells = Vec::new();
    push_record(&mut cells, b"CELL", TEST_CELL.0, tes4, &[(b"EDID", b"TestCell\0"), (b"DATA", &[1u8])]);
    let mut persist_refs = Vec::new();
    let mut player_data = [0u8; 24];
    player_data[0..4].copy_from_slice(&120.0f32.to_le_bytes());
    player_data[4..8].copy_from_slice(&240.0f32.to_le_bytes());
    player_data[8..12].copy_from_slice(&32.0f32.to_le_bytes());
    push_record(
        &mut persist_refs,
        b"ACHR",
        FormId::PLAYER_REF.0,
        tes4,
        &[(b"NAME", &FormId::PLAYER_BASE.0.to_le_bytes()), (b"DATA", &player_data)],
    );
    push_record(
        &mut persist_refs,
        b"REFR",
        TEST_GATE_REF.0,
        tes4,
        &[(b"NAME", &TEST_DOOR_GATE.0.to_le_bytes()), (b"DATA", &[0u8; 24])],
    );
    push_record(
        &mut persist_refs,
        b"REFR",
        TEST_GATE_REF_2.0,
        tes4,
        &[(b"NAME", &TEST_DOOR_GATE.0.to_le_bytes()), (b"DATA", &[0u8; 24])],
    );
    let mut persist = Vec::new();
    push_grup(&mut persist, &TEST_CELL.0.to_le_bytes(), 8, tes4, &persist_refs);
    push_grup(&mut cells, &TEST_CELL.0.to_le_bytes(), 6, tes4, &persist);
    push_record(&mut cells, b"CELL", TEST_CELL_DEST.0, tes4, &[(b"EDID", b"DestCell\0"), (b"DATA", &[1u8])]);
    push_grup(&mut out, b"CELL", 0, tes4, &cells);

    let name = if tes4 { "Oblivion.esm" } else { "FalloutNV.esm" };
    let plugin = Plugin::parse(&out, name.into()).expect("parse plugin");
    let plugins = [plugin];
    let lo = LoadOrder::new(&plugins).expect("load order");
    let schema_dir = fnv_esm::schema::schema_dir_for(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas"),
        if tes4 { fnv_esm::HeaderFormat::Tes4 } else { fnv_esm::HeaderFormat::Fallout },
    );
    let schema = Schema::load_dir(&schema_dir).expect("schema");
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let table = FunctionTable::builtin().expect("builtin fn table");
    let fns: serde_json::Value = serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).expect("fns");
    let data = GameData::build(&lo, &schema, table, &fns, &refs);
    (data, forms, refs)
}

fn make_game<'a>(data: &'a GameData, world: World<'a>) -> Game<'a> {
    let mut g = Game::new(data, world, GameConfig::default());
    g.player.oblivion = Some(OblivionCharacterState::default());
    g
}

#[test]
fn generic_portal_anchor_and_idempotent_close_transaction() {
    let (data, forms, refs) = synthetic_game_data(true);
    assert!(is_oblivion_gate_door_in(&data, TEST_DOOR_GATE));
    assert!(!is_oblivion_gate_door_in(&data, TEST_DOOR_PLAIN));
    assert!(is_oblivion_plane_world_in(&data, TEST_WORLD_DEST));
    assert!(!is_oblivion_plane_world_in(&data, TEST_WORLD_PLAIN));
    let mut g = make_game(&data, World::new(&forms, &refs, SimConfig::default()));

    assert_eq!(close_current_gate_scripted_on_game(&mut g, None), SigilCollapseOutcome::NoActiveGate);
    assert_eq!(activate_sigil_stone_on_game(&mut g, TEST_OBELISK_REF, None), SigilCollapseOutcome::NoActiveGate);

    let anchor = GateReturnAnchor {
        world: None,
        cell: Some(TEST_CELL),
        pos: [120.0, 240.0, 32.0],
        rot_z: 0.5,
    };
    assert!(!record_gate_entry_anchor_on_game(&mut g, TEST_GATE_REF, TEST_WORLD_PLAIN, anchor));
    assert!(record_gate_entry_anchor_on_game(&mut g, TEST_GATE_REF, TEST_WORLD_DEST, anchor));
    g.world.get(FormId::PLAYER_REF).unwrap().cell = Some(TEST_CELL_DEST);
    g.world.get(FormId::PLAYER_REF).unwrap().pos = [500.0, 600.0, 700.0];

    let out = close_current_gate_scripted_with_flags_on_game(&mut g, Some(TEST_OBELISK_REF), false);
    assert!(matches!(
        out,
        SigilCollapseOutcome::Collapsed { gate_ref, fame_awarded: 0, total_closed: 1, .. } if gate_ref == TEST_GATE_REF
    ));
    assert_eq!(g.world.is_enabled(TEST_GATE_REF), Ok(true));
    assert!(g.extra.get(&TEST_GATE_REF).is_some_and(|e| e.destroyed));
    assert!(g.activation_refused(TEST_GATE_REF));
    assert_eq!(g.world.peek(FormId::PLAYER_REF).unwrap().cell, Some(TEST_CELL));
    assert_eq!(g.world.peek(FormId::PLAYER_REF).unwrap().pos, [120.0, 240.0, 32.0]);
    assert_eq!(
        close_current_gate_scripted_on_game(&mut g, Some(TEST_GATE_REF)),
        SigilCollapseOutcome::AlreadyClosed(TEST_GATE_REF)
    );
    assert_eq!(g.oblivion_scripts.current_gate_closed_count, 1);

    assert!(close_specific_gate_idempotent_on_game(&mut g, TEST_GATE_REF_2));
    assert!(!close_specific_gate_idempotent_on_game(&mut g, TEST_GATE_REF_2));
    assert_eq!(g.world.is_enabled(TEST_GATE_REF_2), Ok(true));
    assert!(g.extra.get(&TEST_GATE_REF_2).is_some_and(|e| e.destroyed));
    assert!(g.activation_refused(TEST_GATE_REF_2));
    assert_eq!(g.oblivion_scripts.current_gate_closed_count, 2);

    let restored = Game::restore(
        &data,
        World::new(&forms, &refs, SimConfig::default()),
        GameConfig::default(),
        &g.snapshot(),
    )
    .expect("restore");
    assert_eq!(restored.oblivion_world.gates.closed_gates, g.oblivion_world.gates.closed_gates);
    assert_eq!(restored.world.is_enabled(TEST_GATE_REF), Ok(true));
    assert!(restored.extra.get(&TEST_GATE_REF).is_some_and(|e| e.destroyed));
    assert!(restored.activation_refused(TEST_GATE_REF));
    assert_eq!(restored.world.is_enabled(TEST_GATE_REF_2), Ok(true));
    assert!(restored.extra.get(&TEST_GATE_REF_2).is_some_and(|e| e.destroyed));
    assert!(restored.activation_refused(TEST_GATE_REF_2));
}

#[test]
fn engine_called_dlc_shims_are_inert_and_save_state_round_trips() {
    let (data, forms, refs) = synthetic_game_data(true);
    let mut g = make_game(&data, World::new(&forms, &refs, SimConfig::default()));
    let _ = g.world.add_item(FormId::PLAYER_REF, TEST_ITEM, 3);

    // Shims still called by unowned engine code never touch quests, inventory or state.
    let mut frost = FrostcragState::default();
    assert!(!summon_frostcrag_atronach(&mut g, &mut frost, AtronachKind::Flame, TEST_ITEM));
    let mut vl = VileLairState::default();
    assert!(!use_font_of_renewal(&mut g, &mut vl, TEST_ITEM));
    assert_eq!(pray_shrine_of_sithis(&mut g, &mut vl, TEST_ITEM, 10.0), None);
    assert_eq!(frost, FrostcragState::default());
    assert_eq!(vl, VileLairState::default());
    assert_eq!(g.world.item_count(FormId::PLAYER_REF, TEST_ITEM).unwrap_or(0), 3);
    assert!(g.quests.is_empty());
    assert!(g.oblivion_scripts.messages.is_empty());
    // Generic helper: every input supplied by the caller, no content constants.
    assert_eq!(cyclic_phase_index(0.0, 10.0, 4), 0);
    assert_eq!(cyclic_phase_index(3.0, 10.0, 4), 1);

    // Generic save control: every retained save shape survives snapshot/restore unchanged,
    // and a repeated cold restore neither loses nor duplicates state.
    g.oblivion_world.arena.matches_won = 2;
    g.oblivion_world.arena.active_bet = Some(SpectatorBet { team: ArenaTeam::Blue, wager: 7 });
    g.oblivion_world.housing.owned_houses.insert(PlayerHouseId::Bruma);
    g.oblivion_world.housing.register_safe_storage(TEST_ITEM);
    g.oblivion_world.dark_brotherhood.murderer = true;
    g.oblivion_world.gray_cowl.pc_fame = 4;
    let dlc = &mut g.oblivion_world.dlc;
    dlc.shivering_isles.court_choice = SiCourtChoice::Dementia;
    dlc.shivering_isles.felldew_phase = FelldewPhase::Withdrawal;
    dlc.knights.prayed_wayshrines.insert(WayshrineDeity::Mara);
    dlc.frostcrag.active_atronach = Some(AtronachKind::Storm);
    dlc.battlehorn.purchased_upgrades.insert(TEST_ITEM);
    dlc.thieves_den.skeletons_killed = 2;
    dlc.orrery.delivered_parts.insert(TEST_ITEM);
    dlc.mehrunes_razor.soul_total = 5;
    dlc.spell_tomes.used_tomes.insert(TEST_ITEM);
    dlc.horse_armor.equipped_armor.insert(ArmoredHorseSlot::Shadowmere, HorseArmorKind::Elven);
    let expected_world = g.oblivion_world.clone();

    let restored = Game::restore(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default(), &g.snapshot())
        .expect("restore");
    assert_eq!(restored.oblivion_world.dlc, expected_world.dlc);
    assert_eq!(restored.oblivion_world.arena, expected_world.arena);
    assert_eq!(restored.oblivion_world.housing, expected_world.housing);
    assert!(restored.oblivion_world.housing.is_safe_storage_container(TEST_ITEM));
    assert!(restored.oblivion_world.housing.owns_house(PlayerHouseId::Bruma));
    assert_eq!(restored.oblivion_world.dark_brotherhood, expected_world.dark_brotherhood);
    assert_eq!(restored.oblivion_world.gray_cowl, expected_world.gray_cowl);
    let again = Game::restore(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default(), &restored.snapshot())
        .expect("second restore");
    assert_eq!(again.oblivion_world.dlc, expected_world.dlc);
    assert_eq!(again.oblivion_world.dlc.battlehorn.purchased_upgrades.len(), 1);

    let json = serde_json::to_string(&OblivionDlcState::default()).expect("ser");
    let decoded: OblivionDlcState = serde_json::from_str(&json).expect("de");
    assert_eq!(decoded, OblivionDlcState::default());
    let legacy: OblivionDlcState = serde_json::from_str("{}").expect("legacy empty");
    assert_eq!(legacy, OblivionDlcState::default());
}

#[test]
fn fnv_games_are_strictly_no_op() {
    let (data, forms, refs) = synthetic_game_data(false);
    let mut g = make_game(&data, World::new(&forms, &refs, SimConfig::default()));
    let mut gates = OblivionGateState::default();
    assert!(!enter_oblivion_gate(&mut g, &mut gates, TEST_GATE_REF, TEST_WORLD_DEST, None, [0.0; 3]));
    assert_eq!(activate_sigil_stone(&mut g, &mut gates, TEST_OBELISK_REF, None), SigilCollapseOutcome::NotOblivion);
    assert!(!enter_oblivion_gate_on_game(&mut g, TEST_GATE_REF, TEST_WORLD_DEST, None, [0.0; 3]));
    assert!(!summon_frostcrag_atronach(&mut g, &mut FrostcragState::default(), AtronachKind::Frost, TEST_ITEM));
    assert!(g.quests.is_empty());
}

#[test]
fn t147a_close_requires_gate_and_repairs_split_save_once() {
    let (data, forms, refs) = synthetic_game_data(true);
    let mut g = make_game(&data, World::new(&forms, &refs, SimConfig::default()));
    assert!(!close_specific_gate_idempotent_on_game(&mut g, TEST_OBELISK_REF));
    g.oblivion_scripts.closed_gates.insert(TEST_GATE_REF);
    g.oblivion_scripts.current_gate_closed_count = 1;
    assert!(!close_specific_gate_idempotent_on_game(&mut g, TEST_GATE_REF));
    assert!(g.oblivion_world.gates.closed_gates.contains(&TEST_GATE_REF));
    assert!(g.activation_refused(TEST_GATE_REF));
    assert_eq!(g.oblivion_scripts.current_gate_closed_count, 1);
}

#[test]
fn t147a_explicit_script_closes_only_flagged_doors_once() {
    let (data, forms, refs) = synthetic_game_data(true);
    let mut g = make_game(&data, World::new(&forms, &refs, SimConfig::default()));
    for (opcode, gate) in [
        (fnv_script::oblivion::OP_CLOSE_OBLIVION_GATE, TEST_GATE_REF),
        (fnv_script::oblivion::OP_FORCE_CLOSE_OBLIVION_GATE, TEST_GATE_REF_2),
    ] {
        let ctx = fnv_game::functions::Ctx {
            unit: "control".into(), opcode, on: Some(gate), self_ref: None,
            action_ref: None, quest: None, inst: None, in_condition: false,
        };
        for _ in 0..2 {
            g.call_function(&ctx, &[]);
            assert!(g.activation_refused(gate));
            assert!(g.oblivion_scripts.closed_gates.contains(&gate));
            assert!(g.extra[&gate].destroyed);
        }
    }
    assert_eq!(g.oblivion_scripts.current_gate_closed_count, 2);
}
