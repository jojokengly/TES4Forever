//! Wave 13 parity tests updated for T285 / Phase 3A: verifies that the shrine and
//! official-DLC dispatch shims still called by unowned engine code are no-ops
//! with zero hardcoded side effects, plus FNV isolation.

use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_game::data::GameData;
use fnv_game::game::{Game, GameConfig};
use fnv_game::oblivion_quests_dlc::*;
use fnv_game::oblivion_rpg::OblivionCharacterState;
use fnv_script::FunctionTable;
use fnv_sim::{FormId, FormStore, RefTable, SimConfig, World};
use std::collections::BTreeSet;
use std::path::Path;

const TEST_SPELL_TOME: FormId = FormId(0x0000_127E);
const TEST_SPELL_ID: FormId = FormId(0x0000_1218);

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
    push_record(&mut misc, b"MISC", TEST_SPELL_TOME.0, tes4, &[(b"EDID", b"TestTome\0")]);
    push_grup(&mut out, b"MISC", 0, tes4, &misc);

    let name = if tes4 { "Oblivion.esm" } else { "FalloutNV.esm" };
    let plugin = Plugin::parse(&out, name.into()).expect("parse");
    let plugins = [plugin];
    let lo = LoadOrder::new(&plugins).expect("load order");
    let schema_dir = fnv_esm::schema::schema_dir_for(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas"),
        if tes4 { fnv_esm::HeaderFormat::Tes4 } else { fnv_esm::HeaderFormat::Fallout },
    );
    let schema = Schema::load_dir(&schema_dir).expect("schema");
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let table = FunctionTable::builtin().expect("fn table");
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
fn shrine_and_quest_dispatch_shims_have_no_hardcoded_effects() {
    let (data, forms, refs) = synthetic_game_data(true);
    let mut g = make_game(&data, World::new(&forms, &refs, SimConfig::default()));
    let done = BTreeSet::new();
    for prince in DaedricPrince::ALL {
        assert_eq!(dispatch_shrine_activation(&mut g, prince, 20, 50, 6.0, true, &done), None);
    }
    assert!(g.quests.is_empty());
    assert_eq!(g.world.item_count(FormId::PLAYER_REF, TEST_SPELL_TOME).unwrap_or(0), 0);
}

#[test]
fn dlc_dispatch_shims_have_no_hardcoded_effects_and_fnv_isolated() {
    let (data, forms, refs) = synthetic_game_data(true);
    let mut g = make_game(&data, World::new(&forms, &refs, SimConfig::default()));
    let mut staff = StaffOfSheogorathState::default();
    assert_eq!(cast_staff_of_sheogorath_on_game(&g, &mut staff, &[]), None);
    assert!(staff.frozen_actors.is_empty());
    assert_eq!(consume_beating_heart_on_game(&mut g), None);
    assert_eq!(dispatch_spell_tome_read(&mut g, TEST_SPELL_TOME, TEST_SPELL_ID), None);
    assert_eq!(brewing_alchemy_skill_on_game(&g, 40, 50, true), Some(40));
    assert!(g.quests.is_empty());

    let (fdata, fforms, frefs) = synthetic_game_data(false);
    let fg = make_game(&fdata, World::new(&fforms, &frefs, SimConfig::default()));
    assert_eq!(brewing_alchemy_skill_on_game(&fg, 40, 50, true), None);
}