//! Regression tests for `oblivion_magic::sync_oblivion_frenzy_states` (`B105`):
//! overlapping Frenzy sources, expiry, dispel, hydration round-trip, and legacy
//! single-slot `ai_effects` `MagicAiEvent::Frenzy`.

use crate::oblivion_magic::{
    hydrate_oblivion_magic_actor_effects, snapshot_oblivion_magic_state_with_actors,
    sync_oblivion_frenzy_states, OblivionMagicActorEffects, OblivionMagicRuntime,
};
use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_game::data::GameData;
use fnv_game::game::{Game, GameConfig};
use fnv_oblivion::magic::MagicAiEvent;
use fnv_script::FunctionTable;
use fnv_sim::{FormId, FormStore, RefTable, SimConfig, World};
use std::path::Path;

fn sub(sig: &[u8; 4], data: Vec<u8>) -> Vec<u8> {
    let mut out = Vec::with_capacity(6 + data.len());
    out.extend_from_slice(sig);
    out.extend_from_slice(&(data.len() as u16).to_le_bytes());
    out.extend_from_slice(&data);
    out
}

fn cstr(s: &str) -> Vec<u8> {
    let mut v = s.as_bytes().to_vec();
    v.push(0);
    v
}

fn rec(sig: &[u8; 4], flags: u32, fid: u32, body: Vec<u8>) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(sig);
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&fid.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&body);
    out
}

fn grup(label: [u8; 4], gtype: u32, body: Vec<u8>) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"GRUP");
    out.extend_from_slice(&(20u32 + body.len() as u32).to_le_bytes());
    out.extend_from_slice(&label);
    out.extend_from_slice(&gtype.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&body);
    out
}

fn synthetic_tes4_kin_pair() -> (GameData, FormStore, RefTable, FormId, FormId, FormId) {
    let f_fact: u32 = 0x0000_0850;
    let b_a: u32 = 0x0000_0860;
    let b_b: u32 = 0x0000_0861;
    let f_cell: u32 = 0x0000_0870;
    let r_a: u32 = 0x0000_0880;
    let r_b: u32 = 0x0000_0881;

    let mut hedr = Vec::new();
    hedr.extend_from_slice(&1.0f32.to_le_bytes());
    hedr.extend_from_slice(&0i32.to_le_bytes());
    hedr.extend_from_slice(&0x800u32.to_le_bytes());
    let mut bytes = rec(b"TES4", 1, 0, sub(b"HEDR", hedr));

    let mut xnam = Vec::with_capacity(8);
    xnam.extend_from_slice(&f_fact.to_le_bytes());
    xnam.extend_from_slice(&100i32.to_le_bytes());
    let fact_body = [sub(b"EDID", cstr("SynKin")), sub(b"DATA", vec![0x02]), sub(b"XNAM", xnam)].concat();
    bytes.extend(grup(*b"FACT", 0, rec(b"FACT", 0, f_fact, fact_body)));

    let npc = |fid: u32, edid: &str| {
        let mut snam = Vec::with_capacity(8);
        snam.extend_from_slice(&f_fact.to_le_bytes());
        snam.extend_from_slice(&[0u8; 4]);
        let mut aidt = [0u8; 12];
        aidt[0] = 100;
        aidt[1] = 80;
        aidt[2] = 50;
        let body = [sub(b"EDID", cstr(edid)), sub(b"SNAM", snam), sub(b"AIDT", aidt.to_vec())].concat();
        rec(b"NPC_", 0, fid, body)
    };
    bytes.extend(grup(*b"NPC_", 0, [npc(b_a, "SynKinA"), npc(b_b, "SynKinB")].concat()));

    let achr = |fid: u32, base: u32, pos: [f32; 3]| {
        let mut data = Vec::with_capacity(24);
        for c in pos {
            data.extend_from_slice(&c.to_le_bytes());
        }
        data.extend_from_slice(&[0u8; 12]);
        rec(b"ACHR", 0x0000_0400, fid, [sub(b"NAME", base.to_le_bytes().to_vec()), sub(b"DATA", data)].concat())
    };
    let p_grup = grup(f_cell.to_le_bytes(), 8, [achr(r_a, b_a, [0.0; 3]), achr(r_b, b_b, [64.0, 0.0, 0.0])].concat());
    let c_grup = grup(f_cell.to_le_bytes(), 6, p_grup);
    let cell_body = [sub(b"EDID", cstr("SynFrenzyCell")), sub(b"DATA", vec![0x01])].concat();
    bytes.extend(grup(*b"CELL", 0, [rec(b"CELL", 0, f_cell, cell_body), c_grup].concat()));

    let plugin = Plugin::parse(&bytes, "Oblivion.esm".into()).expect("parse plugin");
    let plugins = [plugin];
    let lo = LoadOrder::new(&plugins).expect("load order");
    let schema_dir = fnv_esm::schema::schema_dir_for(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas"),
        fnv_esm::HeaderFormat::Tes4,
    );
    let schema = Schema::load_dir(&schema_dir).expect("schema");
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let table = FunctionTable::builtin().expect("builtin table");
    let functions: serde_json::Value =
        serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).expect("functions json");
    let data = GameData::build(&lo, &schema, table, &functions, &refs);
    (data, forms, refs, FormId(f_cell), FormId(r_a), FormId(r_b))
}

#[test]
fn overlapping_frenzy_sources_hydration_expiry_and_dispel() {
    let (data, forms, refs, cell, r_a, r_b) = synthetic_tes4_kin_pair();
    let world = World::new(&forms, &refs, SimConfig::default());
    let mut g = Game::new(&data, world, GameConfig::default());
    g.loaded_cells.insert(cell);
    for r in [r_a, r_b] {
        let s = g.world.get(r).expect("actor state");
        s.cell = Some(cell);
    }

    assert!(!g.is_frenzied(r_a));
    assert!(!g.would_attack(r_a, r_b));

    let rt = OblivionMagicRuntime::default();
    let mut ae = OblivionMagicActorEffects::default();
    let spell_1 = FormId(0x0000_0901);
    let spell_2 = FormId(0x0000_0902);

    // Apply two overlapping Frenzy sources.
    ae.add_frenzy_source(r_a, spell_1, 5.0);
    ae.add_frenzy_source(r_a, spell_2, 12.0);
    assert_eq!(ae.active_frenzy_count(r_a), 2);
    sync_oblivion_frenzy_states(&ae, &mut g);
    assert!(g.is_frenzied(r_a));
    assert!(g.would_attack(r_a, r_b));

    // Hydrate round-trip preserves both independent Frenzy lifetimes.
    let snap = snapshot_oblivion_magic_state_with_actors(&rt, Some(&ae));
    let mut hydrated = OblivionMagicActorEffects::default();
    hydrate_oblivion_magic_actor_effects(&mut hydrated, &snap);
    assert_eq!(hydrated.active_frenzy_count(r_a), 2);
    g.set_oblivion_frenzied(r_a, false);
    sync_oblivion_frenzy_states(&hydrated, &mut g);
    assert!(g.is_frenzied(r_a));
    assert!(g.would_attack(r_a, r_b));

    // First source expires: actor remains frenzied & hostile to kin.
    hydrated.tick(6.0);
    assert_eq!(hydrated.active_frenzy_count(r_a), 1);
    sync_oblivion_frenzy_states(&hydrated, &mut g);
    assert!(g.is_frenzied(r_a));
    assert!(g.would_attack(r_a, r_b));

    // Last source expires: actor returns to peaceful kin.
    hydrated.tick(7.0);
    assert_eq!(hydrated.active_frenzy_count(r_a), 0);
    sync_oblivion_frenzy_states(&hydrated, &mut g);
    assert!(!g.is_frenzied(r_a));
    assert!(!g.would_attack(r_a, r_b));

    // Dispel clears overlapping sources immediately.
    hydrated.add_frenzy_source(r_a, spell_1, 10.0);
    hydrated.add_frenzy_source(r_a, spell_2, 20.0);
    sync_oblivion_frenzy_states(&hydrated, &mut g);
    assert!(g.is_frenzied(r_a));
    hydrated.dispel_frenzies(r_a);
    sync_oblivion_frenzy_states(&hydrated, &mut g);
    assert!(!g.is_frenzied(r_a));
    assert!(!g.would_attack(r_a, r_b));

    // Legacy single-slot ai_effects Frenzy also syncs cleanly through expiry.
    hydrated.ai_effects.insert(
        r_a,
        (MagicAiEvent::Frenzy { max_level: 10, duration_secs: 4.0 }, 4.0),
    );
    sync_oblivion_frenzy_states(&hydrated, &mut g);
    assert!(g.is_frenzied(r_a));
    assert!(g.would_attack(r_a, r_b));
    hydrated.tick(5.0);
    sync_oblivion_frenzy_states(&hydrated, &mut g);
    assert!(!g.is_frenzied(r_a));
    assert!(!g.would_attack(r_a, r_b));
}
