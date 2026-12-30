//! Integration tests closing all 8 blockers discovered in the 271-Quest & 47-Catalog
//! UESP Parity Audit (`NEW-P0-1`..`NEW-P0-4`, `NEW-P0-7`, `NEW-P1-1`).
//!
//! Covers:
//! - `NEW-P0-1` part 1: TES4 4-char ASCII `EFID` -> canonical `MGEF` `FormId` resolution
//!   and `Begin OnMagicEffectHit <MGEF>` dispatch (real `Oblivion.esm` `Arg::Ref` SCRO style).
//! - `NEW-P0-1` part 2: TES4 `SCIT` scripted magic effects (`SPEL`/`ENCH`/`ALCH`/`INGR`) ->
//!   `Begin ScriptEffectStart` execution via both `OP_CAST` and `Game::consume`.
//! - `NEW-P0-2`, `NEW-P0-3`, `NEW-P0-4`, `NEW-P1-1`: `GetCrimeGold` (`0x1074`/`CI 116`),
//!   `CanPayCrimeGold` (`0x107F`/`CI 127`), `IsTurnArrest` (`0x1149`/`CI 329`),
//!   `GetVampire` (`0x1028`/`CI 40`), `HasVampireFed` (`0x10E3`), and
//!   `GetWeaponAnimType` (`0x106D`/`CI 109`), PLUS strict FNV zero-regression guard.
//! - `NEW-P0-7`: All 9 non-SI official DLC plugins resolve dynamically by runtime load-order
//!   mod index with zero `0x01xxxxxx` collisions when loaded simultaneously.

#[path = "oblivion_parity_271/item_spatial.rs"]
mod item_spatial;

#[path = "oblivion_parity_271/offcell_97c.rs"]
mod offcell_97c;

#[path = "oblivion_parity_271/picklock_99a.rs"]
mod picklock_99a;

#[path = "oblivion_parity_271/putitem_99b.rs"]
mod putitem_99b;

#[path = "oblivion_parity_271/scroll_91c.rs"]
mod scroll_91c;

#[path = "oblivion_parity_271/corpse_101a.rs"]
mod corpse_101a;

#[path = "oblivion_parity_271/drop_101b.rs"]
mod drop_101b;

#[path = "oblivion_parity_271/identity_103.rs"]
mod identity_103;

#[path = "oblivion_parity_271/crime_106a.rs"]
mod crime_106a;

#[path = "oblivion_parity_271/sell_110.rs"]
mod sell_110;

#[path = "oblivion_parity_271/disabled_112.rs"]
mod disabled_112;

use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_game::cond::{Cmp, Condition, Operand, RunOn};
use fnv_game::data::GameData;
use fnv_game::functions::Ctx;
use fnv_game::game::{Game, GameConfig};
use fnv_game::oblivion_dlc::{
    dlc_mod_index, pray_shrine_of_sithis, ArmoredHorseSlot, HorseArmorKind, VileLairState,
    WayshrineDeity, PLUGIN_BATTLEHORN, PLUGIN_FROSTCRAG,
    PLUGIN_HORSE_ARMOR, PLUGIN_KNIGHTS, PLUGIN_MEHRUNES_RAZOR, PLUGIN_ORRERY, PLUGIN_THIEVES_DEN,
    PLUGIN_VILE_LAIR, QUST_BATTLEHORN, QUST_FROSTCRAG, QUST_HORSE_ARMOR, QUST_MEHRUNES_RAZOR,
    QUST_ND_PILGRIM, QUST_ORRERY, QUST_THIEVES_DEN, QUST_VILE_LAIR,
};
use fnv_game::oblivion_living_world::{cure_vampirism_on_game, VampirismStage};
use fnv_game::oblivion_rpg::OblivionCharacterState;
use fnv_game::oblivion_scripts::GOLD_001;
use fnv_script::oblivion as obl;
use fnv_script::vm::{ArgValue, Value};
use fnv_script::FunctionTable;
use fnv_sim::{FormId, FormStore, RefTable, SimConfig, World};
use std::path::Path;
use std::sync::Arc;

fn sub(sig: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(6 + data.len());
    out.extend_from_slice(sig);
    out.extend_from_slice(&(data.len() as u16).to_le_bytes());
    out.extend_from_slice(data);
    out
}

fn rec(sig: &[u8; 4], id: u32, flags: u32, body: &[u8], tes4: bool) -> Vec<u8> {
    let hdr_len = if tes4 { 20 } else { 24 };
    let mut out = Vec::with_capacity(hdr_len + body.len());
    out.extend_from_slice(sig);
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&id.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    if !tes4 {
        out.extend_from_slice(&0u32.to_le_bytes());
    }
    out.extend_from_slice(body);
    out
}

fn grup_top(label: &[u8; 4], body: &[u8], tes4: bool) -> Vec<u8> {
    let hdr_len = if tes4 { 20 } else { 24 };
    let mut out = Vec::with_capacity(hdr_len + body.len());
    out.extend_from_slice(b"GRUP");
    out.extend_from_slice(&((hdr_len + body.len()) as u32).to_le_bytes());
    out.extend_from_slice(label);
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    if !tes4 {
        out.extend_from_slice(&0u32.to_le_bytes());
    }
    out.extend_from_slice(body);
    out
}

fn grup_children(parent_id: u32, group_type: u32, body: &[u8], tes4: bool) -> Vec<u8> {
    let hdr_len = if tes4 { 20 } else { 24 };
    let mut out = Vec::with_capacity(hdr_len + body.len());
    out.extend_from_slice(b"GRUP");
    out.extend_from_slice(&((hdr_len + body.len()) as u32).to_le_bytes());
    out.extend_from_slice(&parent_id.to_le_bytes());
    out.extend_from_slice(&group_type.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    if !tes4 {
        out.extend_from_slice(&0u32.to_le_bytes());
    }
    out.extend_from_slice(body);
    out
}

fn tes4_header_with_masters(tes4: bool, num_records: u32, masters: &[&str]) -> Vec<u8> {
    let mut body = Vec::new();
    let mut hedr = Vec::new();
    hedr.extend_from_slice(&(if tes4 { 1.0f32 } else { 1.34f32 }).to_le_bytes());
    hedr.extend_from_slice(&num_records.to_le_bytes());
    hedr.extend_from_slice(&0x0000_0800u32.to_le_bytes());
    body.extend_from_slice(&sub(b"HEDR", &hedr));
    for m in masters {
        let mut s = m.as_bytes().to_vec();
        s.push(0);
        body.extend_from_slice(&sub(b"MAST", &s));
        body.extend_from_slice(&sub(b"DATA", &0u64.to_le_bytes()));
    }
    let flags = if masters.is_empty() { 1 } else { 0 };
    rec(b"TES4", 0, flags, &body, tes4)
}

fn scpt_rec(id: u32, edid: &str, scda: &[u8], scros: &[u32], script_type: u16, tes4: bool) -> Vec<u8> {
    let mut body = Vec::new();
    let mut edid_z = edid.as_bytes().to_vec();
    edid_z.push(0);
    body.extend_from_slice(&sub(b"EDID", &edid_z));
    let mut schr = Vec::new();
    schr.extend_from_slice(&0u32.to_le_bytes());
    schr.extend_from_slice(&(scros.len() as u32).to_le_bytes());
    schr.extend_from_slice(&(scda.len() as u32).to_le_bytes());
    schr.extend_from_slice(&0u32.to_le_bytes());
    schr.extend_from_slice(&script_type.to_le_bytes());
    schr.extend_from_slice(&1u16.to_le_bytes());
    body.extend_from_slice(&sub(b"SCHR", &schr));
    body.extend_from_slice(&sub(b"SCDA", scda));
    for &r in scros {
        body.extend_from_slice(&sub(b"SCRO", &r.to_le_bytes()));
    }
    rec(b"SCPT", id, 0, &body, tes4)
}

/// Builds `Begin <event> <event_params> -> SetStage <SCRO[quest_scro_idx]> <stage> -> End`.
fn build_event_setstage_scda(event_code: u16, event_params: &[u8], quest_scro_idx: u16, stage: i32) -> Vec<u8> {
    let mut inner = Vec::new();
    // Call SetStage (0x1039) with 2 params: r<quest_scro_idx:u16> + n<stage:i32>
    let mut call_args = Vec::new();
    call_args.extend_from_slice(&2u16.to_le_bytes());
    call_args.push(b'r');
    call_args.extend_from_slice(&quest_scro_idx.to_le_bytes());
    call_args.push(b'n');
    call_args.extend_from_slice(&stage.to_le_bytes());
    inner.extend_from_slice(&0x1039u16.to_le_bytes());
    inner.extend_from_slice(&(call_args.len() as u16).to_le_bytes());
    inner.extend_from_slice(&call_args);

    let mut begin_payload = Vec::new();
    begin_payload.extend_from_slice(&event_code.to_le_bytes());
    begin_payload.extend_from_slice(&(inner.len() as u32).to_le_bytes());
    begin_payload.extend_from_slice(event_params);

    let mut scda = Vec::new();
    scda.extend_from_slice(&0x001Du16.to_le_bytes()); // ScriptName
    scda.extend_from_slice(&0u16.to_le_bytes());
    scda.extend_from_slice(&0x0010u16.to_le_bytes()); // Begin
    scda.extend_from_slice(&(begin_payload.len() as u16).to_le_bytes());
    scda.extend_from_slice(&begin_payload);
    scda.extend_from_slice(&inner);
    scda.extend_from_slice(&0x0011u16.to_le_bytes()); // End
    scda.extend_from_slice(&0u16.to_le_bytes());
    scda
}

fn load_env(tes4: bool) -> (Schema, FunctionTable, serde_json::Value) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let schema = Schema::load_dir(if tes4 {
        root.join("schemas/oblivion")
    } else {
        root.join("schemas/fnv")
    })
    .expect("schema loads");
    let table = FunctionTable::builtin().expect("builtin FunctionTable");
    let functions: serde_json::Value =
        serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).expect("functions json");
    (schema, table, functions)
}

fn build_from_plugins(tes4: bool, plugins: Vec<Plugin>) -> (GameData, FormStore, RefTable) {
    let (schema, table, functions) = load_env(tes4);
    let lo = LoadOrder::new(&plugins).expect("load order builds");
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let data = GameData::build(&lo, &schema, table, &functions, &refs);
    (data, forms, refs)
}

fn player_groups(tes4: bool) -> Vec<Vec<u8>> {
    let player_npc = sub(b"EDID", b"Player\0");
    let mut pcell = Vec::new();
    pcell.extend_from_slice(&sub(b"EDID", b"PlayerTestCell\0"));
    pcell.extend_from_slice(&sub(b"DATA", &[1u8]));
    let mut achr = Vec::new();
    achr.extend_from_slice(&sub(b"NAME", &0x0000_0007u32.to_le_bytes()));
    achr.extend_from_slice(&sub(b"DATA", &[0u8; 24]));
    let pcell_id = 0x0000_0900u32;
    let pcell_group = [
        rec(b"CELL", pcell_id, 0, &pcell, tes4),
        grup_children(
            pcell_id,
            6,
            &grup_children(pcell_id, 8, &rec(b"ACHR", 0x0000_0014, 0, &achr, tes4), tes4),
            tes4,
        ),
    ]
    .concat();
    vec![
        grup_top(b"NPC_", &rec(b"NPC_", 0x0000_0007, 0, &player_npc, tes4), tes4),
        grup_top(b"CELL", &pcell_group, tes4),
    ]
}

fn build_single(tes4: bool, groups: &[Vec<u8>]) -> (GameData, FormStore, RefTable) {
    let mut raw = tes4_header_with_masters(tes4, 16, &[]);
    for g in player_groups(tes4) {
        raw.extend_from_slice(&g);
    }
    for g in groups {
        raw.extend_from_slice(g);
    }
    let name = if tes4 { "Oblivion.esm" } else { "FalloutNV.esm" };
    let plugin = Plugin::parse(&raw, name.into()).expect("plugin parses");
    build_from_plugins(tes4, vec![plugin])
}

fn make_ctx(opcode: u16, on: Option<FormId>) -> Ctx {
    Ctx {
        opcode,
        on,
        self_ref: on,
        action_ref: None,
        quest: None,
        inst: None,
        unit: Arc::from("parity_271"),
        in_condition: false,
    }
}

fn eval_cond(g: &mut Game<'_>, function: u16, on: Option<FormId>, rhs: f64) -> bool {
    let cond = Condition {
        cmp: Cmp::Eq,
        or: false,
        run_on: RunOn::Subject,
        function,
        params: Vec::new(),
        rhs: Operand::Value(rhs),
    };
    g.eval_conditions(&[cond], on, None, "parity_271")
        .first()
        .is_some_and(|r| r.passed)
}

fn make_tes4_weap(edid: &[u8], wtype: u32) -> Vec<u8> {
    let mut w = Vec::new();
    w.extend_from_slice(&sub(b"EDID", edid));
    w.extend_from_slice(&sub(b"MODL", b"Weapons\\Iron\\Test.nif\0"));
    let mut d = Vec::new();
    d.extend_from_slice(&wtype.to_le_bytes());
    d.extend_from_slice(&1.0f32.to_le_bytes());
    d.extend_from_slice(&1.0f32.to_le_bytes());
    d.extend_from_slice(&0u32.to_le_bytes());
    d.extend_from_slice(&50i32.to_le_bytes());
    d.extend_from_slice(&100i32.to_le_bytes());
    d.extend_from_slice(&5.0f32.to_le_bytes());
    d.extend_from_slice(&10u16.to_le_bytes());
    w.extend_from_slice(&sub(b"DATA", &d));
    w
}

// ---- NEW-P0-1 (Part 1): 4CC EFID -> MGEF FormId & OnMagicEffectHit SCRO -----

#[test]
fn tes4_efid_4cc_resolves_mgef_and_fires_on_magic_effect_hit() {
    let mgef_fidg = 0x0000_1872u32;
    let quest_id = 0x0000_2100u32;
    let pillar_script = 0x0000_2101u32;
    let pillar_base = 0x0000_2102u32;
    let pillar_ref = 0x0000_2103u32;
    let fire_spell = 0x0000_2104u32;
    let cell_id = 0x0000_2105u32;

    // MGEF record with EDID "FIDG" (real Oblivion.esm MGEF FormID 0x00001872)
    let mgef = sub(b"EDID", b"FIDG\0");

    // QUST with stage 50
    let mut qust = Vec::new();
    qust.extend_from_slice(&sub(b"EDID", b"MG10Vahtacen\0"));
    qust.extend_from_slice(&sub(b"INDX", &50i16.to_le_bytes()));
    qust.extend_from_slice(&sub(b"QSDT", &[0u8]));

    // SPEL with 4-byte ASCII EFID = "FIDG"
    let mut spel = Vec::new();
    spel.extend_from_slice(&sub(b"EDID", b"MG10FireSpell\0"));
    spel.extend_from_slice(&sub(b"EFID", b"FIDG"));

    // Pillar script matching real Oblivion.esm MG10ColumnScript encoding:
    // `Begin OnMagicEffectHit <SCRO[1] = MGEF FIDG 0x00001872>` -> `SetStage <SCRO[2]> 50`
    let mut hit_param = Vec::new();
    hit_param.extend_from_slice(&1u16.to_le_bytes());
    hit_param.push(b'r');
    hit_param.extend_from_slice(&1u16.to_le_bytes()); // SCRO[1] = mgef_fidg
    let scda = build_event_setstage_scda(fnv_game::game::event::ON_MAGIC_EFFECT_HIT, &hit_param, 2, 50);

    let mut acti = Vec::new();
    acti.extend_from_slice(&sub(b"EDID", b"MG10GiantColumn\0"));
    acti.extend_from_slice(&sub(b"SCRI", &pillar_script.to_le_bytes()));

    let mut cell_body = Vec::new();
    cell_body.extend_from_slice(&sub(b"EDID", b"Vahtacen02\0"));
    cell_body.extend_from_slice(&sub(b"DATA", &[1u8]));
    let refr_body = sub(b"NAME", &pillar_base.to_le_bytes());
    let cell_group = [
        rec(b"CELL", cell_id, 0, &cell_body, true),
        grup_children(
            cell_id,
            6,
            &grup_children(cell_id, 8, &rec(b"REFR", pillar_ref, 0, &refr_body, true), true),
            true,
        ),
    ]
    .concat();

    let groups = [
        grup_top(b"MGEF", &rec(b"MGEF", mgef_fidg, 0, &mgef, true), true),
        grup_top(b"QUST", &rec(b"QUST", quest_id, 0, &qust, true), true),
        grup_top(b"SPEL", &rec(b"SPEL", fire_spell, 0, &spel, true), true),
        grup_top(
            b"SCPT",
            &scpt_rec(pillar_script, "MG10ColumnScript", &scda, &[mgef_fidg, quest_id], 0, true),
            true,
        ),
        grup_top(b"ACTI", &rec(b"ACTI", pillar_base, 0, &acti, true), true),
        grup_top(b"CELL", &cell_group, true),
    ];

    let (data, forms, refs) = build_single(true, &groups);

    // 4-char ASCII EFID "FIDG" must resolve to canonical MGEF FormID 0x00001872!
    assert_eq!(data.mgef_by_fourcc.get(b"FIDG"), Some(&FormId(mgef_fidg)));
    assert_eq!(
        data.effect_items.get(&FormId(fire_spell)).and_then(|v| v.first()).map(|e| e.effect),
        Some(FormId(mgef_fidg)),
        "TES4 4CC EFID FIDG must resolve to MGEF FormID"
    );

    let world = World::new(&forms, &refs, SimConfig::default());
    let mut g = Game::new(&data, world, GameConfig::default());

    let res = g.call_function(
        &make_ctx(obl::OP_CAST, Some(FormId::PLAYER_REF)),
        &[
            ArgValue::Value(Value::Ref(fire_spell)),
            ArgValue::Value(Value::Ref(pillar_ref)),
        ],
    );
    assert_eq!(res, Value::Num(1.0));
    assert_eq!(
        g.quests.get(&FormId(quest_id)).map(|q| q.stage()),
        Some(50),
        "OP_CAST must fire real Oblivion SCRO-ref Begin OnMagicEffectHit FIDG"
    );
}

// ---- NEW-P0-1 (Part 2): SCIT scripted magic effects (SPEL & ALCH) -----------

#[test]
fn tes4_scit_script_effect_runs_script_effect_start() {
    let mgef_seff = 0x0000_189Au32;
    let nd10_quest = 0x0000_2200u32;
    let ms40_quest = 0x0000_2201u32;
    let talos_script = 0x0000_2202u32;
    let cure_script = 0x0000_2203u32;
    let talos_spell = 0x0000_2204u32;
    let cure_potion = 0x0000_2205u32;

    let mgef = sub(b"EDID", b"SEFF\0");

    let make_quest = |edid: &[u8], stage: i16| {
        let mut q = Vec::new();
        q.extend_from_slice(&sub(b"EDID", edid));
        q.extend_from_slice(&sub(b"INDX", &stage.to_le_bytes()));
        q.extend_from_slice(&sub(b"QSDT", &[0u8]));
        q
    };

    // Effect scripts (`type = 256` Effect): `Begin ScriptEffectStart -> SetStage quest stage`
    let talos_scda = build_event_setstage_scda(fnv_game::game::event::SCRIPT_EFFECT_START, &[], 1, 70);
    let cure_scda = build_event_setstage_scda(fnv_game::game::event::SCRIPT_EFFECT_START, &[], 1, 100);

    // SPEL with EFID "SEFF" + SCIT (16 bytes: script, school=5 Restoration, vis="STRP", flags=1 Hostile)
    let mut spel = Vec::new();
    spel.extend_from_slice(&sub(b"EDID", b"ND10BlessingOfTalos\0"));
    spel.extend_from_slice(&sub(b"EFID", b"SEFF"));
    let mut scit_spel = Vec::new();
    scit_spel.extend_from_slice(&talos_script.to_le_bytes());
    scit_spel.extend_from_slice(&5u32.to_le_bytes()); // school
    scit_spel.extend_from_slice(b"STRP"); // visual_effect
    scit_spel.extend_from_slice(&[1u8, 0, 0, 0]); // flags = Hostile
    spel.extend_from_slice(&sub(b"SCIT", &scit_spel));

    // ALCH (Vampire Cure potion) with EFID "SEFF" + SCIT pointing to cure_script
    let mut alch = Vec::new();
    alch.extend_from_slice(&sub(b"EDID", b"MS40VampireCurePotion\0"));
    alch.extend_from_slice(&sub(b"DATA", &0.5f32.to_le_bytes()));
    let mut enit = Vec::new();
    enit.extend_from_slice(&100i32.to_le_bytes());
    enit.extend_from_slice(&[1u8, 0, 0, 0]);
    alch.extend_from_slice(&sub(b"ENIT", &enit));
    alch.extend_from_slice(&sub(b"EFID", b"SEFF"));
    let mut scit_alch = Vec::new();
    scit_alch.extend_from_slice(&cure_script.to_le_bytes());
    scit_alch.extend_from_slice(&0u32.to_le_bytes());
    scit_alch.extend_from_slice(&[0u8; 4]);
    scit_alch.extend_from_slice(&[0u8; 4]);
    alch.extend_from_slice(&sub(b"SCIT", &scit_alch));

    let groups = [
        grup_top(b"MGEF", &rec(b"MGEF", mgef_seff, 0, &mgef, true), true),
        grup_top(
            b"QUST",
            &[
                rec(b"QUST", nd10_quest, 0, &make_quest(b"ND10\0", 70), true),
                rec(b"QUST", ms40_quest, 0, &make_quest(b"MS40\0", 100), true),
            ]
            .concat(),
            true,
        ),
        grup_top(
            b"SCPT",
            &[
                scpt_rec(talos_script, "ND10BlessingScript", &talos_scda, &[nd10_quest], 256, true),
                scpt_rec(cure_script, "MS40CureScript", &cure_scda, &[ms40_quest], 256, true),
            ]
            .concat(),
            true,
        ),
        grup_top(b"SPEL", &rec(b"SPEL", talos_spell, 0, &spel, true), true),
        grup_top(b"ALCH", &rec(b"ALCH", cure_potion, 0, &alch, true), true),
    ];

    let (data, forms, refs) = build_single(true, &groups);

    // Verify SCIT metadata parsed accurately.
    let sc = data.script_effects.get(&(FormId(talos_spell), 0)).expect("SPEL SCIT parsed");
    assert_eq!(sc.script, FormId(talos_script));
    assert_eq!(sc.school, 5);
    assert_eq!(sc.visual_effect, *b"STRP");
    assert_eq!(sc.flags, 1);

    let sc_alch = data.script_effects.get(&(FormId(cure_potion), 0)).expect("ALCH SCIT parsed");
    assert_eq!(sc_alch.script, FormId(cure_script));

    let world = World::new(&forms, &refs, SimConfig::default());
    let mut g = Game::new(&data, world, GameConfig::default());

    // 1. Cast Blessing of Talos (SPEL SCIT) -> ScriptEffectStart advances ND10 to stage 70.
    let _ = g.call_function(
        &make_ctx(obl::OP_CAST, Some(FormId::PLAYER_REF)),
        &[
            ArgValue::Value(Value::Ref(talos_spell)),
            ArgValue::Value(Value::Ref(FormId::PLAYER_REF.0)),
        ],
    );
    assert_eq!(
        g.quests.get(&FormId(nd10_quest)).map(|q| q.stage()),
        Some(70),
        "SPEL SCIT ScriptEffectStart must execute on OP_CAST"
    );

    // 2. Drink Vampire Cure potion (ALCH SCIT) -> ScriptEffectStart advances MS40 to stage 100.
    g.world.add_item(FormId::PLAYER_REF, FormId(cure_potion), 1).unwrap();
    g.consume(FormId::PLAYER_REF, FormId(cure_potion)).unwrap();
    assert_eq!(
        g.quests.get(&FormId(ms40_quest)).map(|q| q.stage()),
        Some(100),
        "ALCH SCIT ScriptEffectStart must execute on Game::consume"
    );
}

// ---- NEW-P0-2, NEW-P0-3, NEW-P0-4, NEW-P1-1: Opcode/CTDA Collision Fixes ----

#[test]
fn tes4_crime_and_vampire_opcodes_do_not_collide_with_fnv() {
    let gold_id = GOLD_001.0;
    let sword_1h = 0x0000_2301u32;
    let mace_2h = 0x0000_2302u32;
    let staff_id = 0x0000_2303u32;
    let bow_id = 0x0000_2304u32;

    let mut gold = Vec::new();
    gold.extend_from_slice(&sub(b"EDID", b"Gold001\0"));
    let mut gdata = Vec::new();
    gdata.extend_from_slice(&1i32.to_le_bytes());
    gdata.extend_from_slice(&0.0f32.to_le_bytes());
    gold.extend_from_slice(&sub(b"DATA", &gdata));

    let groups = [
        grup_top(b"MISC", &rec(b"MISC", gold_id, 0, &gold, true), true),
        grup_top(
            b"WEAP",
            &[
                rec(b"WEAP", sword_1h, 0, &make_tes4_weap(b"Blade1H\0", 0), true),
                rec(b"WEAP", mace_2h, 0, &make_tes4_weap(b"Blunt2H\0", 3), true),
                rec(b"WEAP", staff_id, 0, &make_tes4_weap(b"StaffWeap\0", 4), true),
                rec(b"WEAP", bow_id, 0, &make_tes4_weap(b"BowWeap\0", 5), true),
            ]
            .concat(),
            true,
        ),
    ];

    let (data, forms, refs) = build_single(true, &groups);

    // Verify Oblivion table names & override registry for all 6 fixed opcodes.
    for (op_code, name) in [
        (0x1028, "GetVampire"),
        (0x106D, "GetWeaponAnimType"),
        (0x1074, "GetCrimeGold"),
        (0x107F, "CanPayCrimeGold"),
        (0x10E3, "HasVampireFed"),
        (0x1149, "IsTurnArrest"),
    ] {
        let f = data.table.get(op_code).expect("Oblivion override registered");
        assert_eq!(f.name, name, "opcode 0x{op_code:04X} name mismatch");
        assert!(obl::is_override_opcode(op_code));
    }

    let world = World::new(&forms, &refs, SimConfig::default());
    let mut g = Game::new(&data, world, GameConfig::default());
    g.player.oblivion = Some(OblivionCharacterState::default());

    // NEW-P0-2: 0x1074 / CI 116 GetCrimeGold
    g.oblivion_scripts.crime_gold = 500;
    assert_eq!(g.call_function(&make_ctx(obl::OP_GET_CRIME_GOLD, None), &[]), Value::Num(500.0));
    assert!(eval_cond(&mut g, obl::CTDA_GET_CRIME_GOLD, Some(FormId::PLAYER_REF), 500.0));

    // NEW-P0-3: 0x107F / CI 127 CanPayCrimeGold vs 0x1149 / CI 329 IsTurnArrest
    // 0 gold vs 500 bounty -> cannot pay
    assert_eq!(g.call_function(&make_ctx(obl::OP_CAN_PAY_CRIME_GOLD, None), &[]), Value::Num(0.0));
    assert!(eval_cond(&mut g, obl::CTDA_CAN_PAY_CRIME_GOLD, Some(FormId::PLAYER_REF), 0.0));
    // Give 600 gold -> can pay
    g.world.add_item(FormId::PLAYER_REF, GOLD_001, 600).unwrap();
    assert_eq!(g.call_function(&make_ctx(obl::OP_CAN_PAY_CRIME_GOLD, None), &[]), Value::Num(1.0));
    assert!(eval_cond(&mut g, obl::CTDA_CAN_PAY_CRIME_GOLD, Some(FormId::PLAYER_REF), 1.0));
    // Bounty >= 5000g lockout (UESP Oblivion:Crime GAP-25): cannot pay even with 10000 gold!
    g.world.add_item(FormId::PLAYER_REF, GOLD_001, 10_000).unwrap();
    g.oblivion_scripts.crime_gold = 5000;
    assert_eq!(g.call_function(&make_ctx(obl::OP_CAN_PAY_CRIME_GOLD, None), &[]), Value::Num(0.0));
    assert!(eval_cond(&mut g, obl::CTDA_CAN_PAY_CRIME_GOLD, Some(FormId::PLAYER_REF), 0.0));

    // IsTurnArrest (0x1149 / CI 329): independent of gold!
    g.oblivion_scripts.crime_gold = 500;
    assert_eq!(g.call_function(&make_ctx(obl::OP_IS_TURN_ARREST, None), &[]), Value::Num(0.0));
    assert!(eval_cond(&mut g, obl::CTDA_IS_TURN_ARREST, Some(FormId::PLAYER_REF), 0.0));
    g.oblivion_scripts.turn_arrest = true;
    assert_eq!(g.call_function(&make_ctx(obl::OP_IS_TURN_ARREST, None), &[]), Value::Num(1.0));
    assert!(eval_cond(&mut g, obl::CTDA_IS_TURN_ARREST, Some(FormId::PLAYER_REF), 1.0));
    g.oblivion_scripts.turn_arrest = false;
    g.set_actor_yielding(FormId::PLAYER_REF, true);
    assert!(eval_cond(&mut g, obl::CTDA_IS_TURN_ARREST, Some(FormId::PLAYER_REF), 1.0));

    // NEW-P0-4: CTDA 40 GetVampire & 0x10E3 HasVampireFed
    assert!(eval_cond(&mut g, obl::CTDA_GET_VAMPIRE, Some(FormId::PLAYER_REF), 0.0));
    assert_eq!(g.call_function(&make_ctx(obl::OP_HAS_VAMPIRE_FED, Some(FormId::PLAYER_REF)), &[]), Value::Num(0.0));
    g.oblivion_world.vampirism.stage = VampirismStage::Stage4_100;
    assert!(eval_cond(&mut g, obl::CTDA_GET_VAMPIRE, Some(FormId::PLAYER_REF), 1.0));
    assert_eq!(g.call_function(&make_ctx(obl::OP_GET_VAMPIRE, Some(FormId::PLAYER_REF)), &[]), Value::Num(1.0));
    // Feed -> HasVampireFed returns 1.0 once then clears to 0.0 (exact CS Wiki rule),
    // and returns 0.0 on non-player actors without clearing player flag.
    let _ = g.call_function(&make_ctx(obl::OP_VAMPIRE_FEED, Some(FormId::PLAYER_REF)), &[ArgValue::Value(Value::Ref(0x0001_2345))]);
    assert_eq!(g.call_function(&make_ctx(obl::OP_HAS_VAMPIRE_FED, Some(FormId(0x0001_2345))), &[]), Value::Num(0.0));
    assert_eq!(g.call_function(&make_ctx(obl::OP_HAS_VAMPIRE_FED, Some(FormId::PLAYER_REF)), &[]), Value::Num(1.0));
    assert_eq!(g.call_function(&make_ctx(obl::OP_HAS_VAMPIRE_FED, Some(FormId::PLAYER_REF)), &[]), Value::Num(0.0));
    assert!(cure_vampirism_on_game(&mut g));
    assert!(eval_cond(&mut g, obl::CTDA_GET_VAMPIRE, Some(FormId::PLAYER_REF), 0.0));

    // NEW-P1-1: 0x106D / CI 109 GetWeaponAnimType (0=H2H/Staff, 1=1H, 2=2H, 3=Bow)
    assert!(eval_cond(&mut g, obl::CTDA_GET_WEAPON_ANIM_TYPE, Some(FormId::PLAYER_REF), 0.0));
    for (weap, expected_anim) in [
        (sword_1h, 1.0),
        (mace_2h, 2.0),
        (staff_id, 0.0),
        (bow_id, 3.0),
    ] {
        g.world.add_item(FormId::PLAYER_REF, FormId(weap), 1).unwrap();
        g.world.equip(FormId::PLAYER_REF, FormId(weap)).unwrap();
        assert_eq!(
            g.call_function(&make_ctx(obl::OP_GET_WEAPON_ANIM_TYPE, Some(FormId::PLAYER_REF)), &[]),
            Value::Num(expected_anim)
        );
        assert!(eval_cond(&mut g, obl::CTDA_GET_WEAPON_ANIM_TYPE, Some(FormId::PLAYER_REF), expected_anim));
    }

    // ---- Mandatory FNV Zero-Regression Guard ----
    let (fnv_data, fnv_forms, fnv_refs) = build_single(false, &[]);
    assert!(!fnv_data.is_oblivion());
    assert_eq!(fnv_data.table.get(0x1074).unwrap().name, "GetMinorCrimeCount");
    assert_eq!(fnv_data.table.get(0x107F).unwrap().name, "HasBeenEaten");
    assert_eq!(fnv_data.table.get(0x10E3).unwrap().name, "GetCannibal");
    assert_eq!(fnv_data.table.get(0x106D).unwrap().name, "IsWeaponSkillType");
    let fnv_world = World::new(&fnv_forms, &fnv_refs, SimConfig::default());
    let mut fnv_g = Game::new(&fnv_data, fnv_world, GameConfig::default());
    // In FNV mode, Oblivion crime_gold must NOT leak into 0x1074 GetMinorCrimeCount!
    fnv_g.oblivion_scripts.crime_gold = 999;
    assert_eq!(fnv_g.call_function(&make_ctx(0x1074, Some(FormId::PLAYER_REF)), &[]), Value::Num(0.0));
}

// ---- NEW-P0-7: Multi-DLC Dynamic Mod-Index Resolution -----------------------

#[test]
fn tes4_multi_dlc_formids_resolve_by_plugin_load_order() {
    // Load Oblivion.esm (0x00) + SI (0x01) + all 8 content DLCs at indices 0x02..0x09 simultaneously!
    let make_plugin = |name: &str, masters: &[&str]| {
        let mut raw = tes4_header_with_masters(true, 0, masters);
        if masters.is_empty() {
            for g in player_groups(true) {
                raw.extend_from_slice(&g);
            }
        }
        Plugin::parse(&raw, name.into()).expect("synthetic DLC parses")
    };
    let plugins = vec![
        make_plugin("Oblivion.esm", &[]),
        make_plugin("DLCShiveringIsles.esp", &["Oblivion.esm"]),
        make_plugin(PLUGIN_KNIGHTS, &["Oblivion.esm"]),       // 0x02
        make_plugin(PLUGIN_FROSTCRAG, &["Oblivion.esm"]),     // 0x03
        make_plugin(PLUGIN_BATTLEHORN, &["Oblivion.esm"]),    // 0x04
        make_plugin(PLUGIN_VILE_LAIR, &["Oblivion.esm"]),     // 0x05
        make_plugin(PLUGIN_THIEVES_DEN, &["Oblivion.esm"]),   // 0x06
        make_plugin(PLUGIN_ORRERY, &["Oblivion.esm"]),        // 0x07
        make_plugin(PLUGIN_MEHRUNES_RAZOR, &["Oblivion.esm"]),// 0x08
        make_plugin(PLUGIN_HORSE_ARMOR, &["Oblivion.esm"]),   // 0x09
    ];

    let (data, forms, refs) = build_from_plugins(true, plugins);

    // Every DLC must resolve to its exact runtime load-order index with 0 collisions!
    assert_eq!(dlc_mod_index(&data, PLUGIN_KNIGHTS), Some(2));
    assert_eq!(dlc_mod_index(&data, PLUGIN_FROSTCRAG), Some(3));
    assert_eq!(dlc_mod_index(&data, PLUGIN_BATTLEHORN), Some(4));
    assert_eq!(dlc_mod_index(&data, PLUGIN_VILE_LAIR), Some(5));
    assert_eq!(dlc_mod_index(&data, PLUGIN_THIEVES_DEN), Some(6));
    assert_eq!(dlc_mod_index(&data, PLUGIN_ORRERY), Some(7));
    assert_eq!(dlc_mod_index(&data, PLUGIN_MEHRUNES_RAZOR), Some(8));
    assert_eq!(dlc_mod_index(&data, PLUGIN_HORSE_ARMOR), Some(9));

    let resolved_quests = [
        QUST_ND_PILGRIM.resolve_in(&data).unwrap(),
        QUST_FROSTCRAG.resolve_in(&data).unwrap(),
        QUST_BATTLEHORN.resolve_in(&data).unwrap(),
        QUST_VILE_LAIR.resolve_in(&data).unwrap(),
        QUST_THIEVES_DEN.resolve_in(&data).unwrap(),
        QUST_ORRERY.resolve_in(&data).unwrap(),
        QUST_MEHRUNES_RAZOR.resolve_in(&data).unwrap(),
        QUST_HORSE_ARMOR.resolve_in(&data).unwrap(),
    ];
    assert_eq!(resolved_quests[0], FormId(0x0200_2D41));
    assert_eq!(resolved_quests[1], FormId(0x0300_0D53));
    assert_eq!(resolved_quests[2], FormId(0x0400_B089));
    assert_eq!(resolved_quests[3], FormId(0x0500_41C4));
    assert_eq!(resolved_quests[4], FormId(0x0600_3E84));
    assert_eq!(resolved_quests[5], FormId(0x0711_B9FB));
    assert_eq!(resolved_quests[6], FormId(0x0800_0ED9));
    assert_eq!(resolved_quests[7], FormId(0x0900_0CEC));
    let unique: std::collections::BTreeSet<FormId> = resolved_quests.into_iter().collect();
    assert_eq!(unique.len(), 8, "all 8 DLC quest FormIDs must be distinct");

    // Loaded DLC plugins add no engine-side quest/inventory state on their own.
    let world = World::new(&forms, &refs, SimConfig::default());
    let mut g = Game::new(&data, world, GameConfig::default());
    g.player.oblivion = Some(OblivionCharacterState::default());
    assert!(g.quests.is_empty());

    // Engine-called shim stays inert even with every DLC plugin loaded.
    let mut vl = VileLairState { ichor_activated: true, ..Default::default() };
    assert_eq!(pray_shrine_of_sithis(&mut g, &mut vl, FormId(0), 5.0), None);
    assert!(g.quests.is_empty());

    // Generic save control: DLC save-state shapes survive snapshot/restore exactly once,
    // keyed by load-order-resolved IDs rather than fixed indices.
    let synth_receipt = FormId((u32::from(dlc_mod_index(&data, PLUGIN_BATTLEHORN).unwrap()) << 24) | 0x00_7001);
    g.oblivion_world.dlc.battlehorn.purchased_upgrades.insert(synth_receipt);
    g.oblivion_world.dlc.thieves_den.skeletons_killed = 3;
    g.oblivion_world.dlc.orrery.delivered_parts.insert(FormId(0x0711_BEE5));
    g.oblivion_world.dlc.knights.prayed_wayshrines.insert(WayshrineDeity::Akatosh);
    g.oblivion_world
        .dlc
        .horse_armor
        .equipped_armor
        .insert(ArmoredHorseSlot::Shadowmere, HorseArmorKind::Steel);
    let snap = g.snapshot();
    let restored = Game::restore(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default(), &snap)
        .expect("restore");
    assert_eq!(restored.oblivion_world.dlc, g.oblivion_world.dlc);
    assert_eq!(restored.oblivion_world.dlc.battlehorn.purchased_upgrades.len(), 1);
    let again = Game::restore(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default(), &restored.snapshot())
        .expect("second restore");
    assert_eq!(again.oblivion_world.dlc, g.oblivion_world.dlc, "no lost or duplicated state on repeat");

    // Positive generic cyclic phase math works across arbitrary period/bucket inputs.
    assert_eq!(fnv_game::oblivion_dlc::cyclic_phase_index(0.0, 24.0, 8), 0);
    assert_eq!(fnv_game::oblivion_dlc::cyclic_phase_index(9.0, 24.0, 8), 3);
    assert_eq!(fnv_game::oblivion_dlc::cyclic_phase_index(23.9, 24.0, 8), 7);
    assert_eq!(fnv_game::oblivion_dlc::cyclic_phase_index(-3.0, 24.0, 8), 7);
    assert_eq!(fnv_game::oblivion_dlc::cyclic_phase_index(5.0, 0.0, 8), 0);
}

// ---- DlcFormId exact-plugin resolution (T285 Cycle 4 regression) -------------

fn synth_load_order(names: &[&str]) -> (GameData, FormStore, RefTable) {
    let plugins = names
        .iter()
        .enumerate()
        .map(|(i, name)| {
            let masters: &[&str] = if i == 0 { &[] } else { &["Oblivion.esm"] };
            let mut raw = tes4_header_with_masters(true, 0, masters);
            if i == 0 {
                for g in player_groups(true) {
                    raw.extend_from_slice(&g);
                }
            }
            Plugin::parse(&raw, (*name).into()).expect("synthetic plugin parses")
        })
        .collect();
    build_from_plugins(true, plugins)
}

#[test]
fn dlc_form_id_never_invents_index_or_matches_unrelated_plugin_when_owner_absent() {
    use fnv_game::oblivion_dlc::{DlcFormId, ACTI_FROSTCRAG_ATRONACH_ALTAR};
    const SYNTH_OWNER: &str = "SynthOwnerPlugin.esp";
    const SYNTH_UNRELATED: &str = "SynthUnrelatedPlugin.esp";
    let rec = DlcFormId::new(SYNTH_OWNER, 0x00_1234);

    // Owner absent; an unrelated plugin occupies index 1 and could carry the same local ID.
    let (data, _, _) = synth_load_order(&["Oblivion.esm", SYNTH_UNRELATED]);
    assert_eq!(dlc_mod_index(&data, SYNTH_OWNER), None);
    assert_eq!(rec.resolve_in(&data), None);
    assert_eq!(rec.resolve_or_default(&data), FormId(0), "no invented 0x01xxxxxx index");
    assert!(!rec.matches(&data, FormId(0x0100_1234)), "unrelated index-1 record must not match");
    assert!(!rec.matches(&data, FormId(0x0000_1234)));
    assert!(!rec.matches(&data, FormId(0x0700_1234)));
    assert!(!rec.matches(&data, rec.resolve_or_default(&data)), "null sentinel never matches");
    // Same contract for a constant consumed by unowned engine dispatch.
    let altar_local = ACTI_FROSTCRAG_ATRONACH_ALTAR.local_id;
    assert_eq!(ACTI_FROSTCRAG_ATRONACH_ALTAR.resolve_or_default(&data), FormId(0));
    assert!(!ACTI_FROSTCRAG_ATRONACH_ALTAR.matches(&data, FormId(0x0100_0000 | altar_local)));

    // Owner present at index 2 behind the unrelated plugin: only the owner's index matches.
    let (data, _, _) = synth_load_order(&["Oblivion.esm", SYNTH_UNRELATED, SYNTH_OWNER]);
    assert_eq!(rec.resolve_in(&data), Some(FormId(0x0200_1234)));
    assert_eq!(rec.resolve_or_default(&data), FormId(0x0200_1234));
    assert!(rec.matches(&data, FormId(0x0200_1234)));
    assert!(!rec.matches(&data, FormId(0x0100_1234)), "unrelated plugin, same local ID");
    assert!(!rec.matches(&data, FormId(0x0200_1235)), "owner plugin, different local ID");

    // Remapped load order (owner moves to index 1): resolution follows the plugin, not a constant.
    let (data, _, _) = synth_load_order(&["Oblivion.esm", SYNTH_OWNER, SYNTH_UNRELATED]);
    assert_eq!(rec.resolve_in(&data), Some(FormId(0x0100_1234)));
    assert!(rec.matches(&data, FormId(0x0100_1234)));
    assert!(!rec.matches(&data, FormId(0x0200_1234)));
}


// [observed] Stock 2006 GOG 1.2.0416, independent StartGameEnabled quests,
// five GameMode passes with sparse autosave-local readback. An unset or
// cleared receiver tests false and reaches the next statement. A bound
// actor with the queried effect takes the true branch.
mod vm_parity_magic {
    use super::*;
    use fnv_game::game::InstKey;
    use fnv_game::trace::EventKind;

    fn command(op: u16, body: &[u8]) -> Vec<u8> {
        [op.to_le_bytes().as_slice(), &(body.len() as u16).to_le_bytes(), body].concat()
    }

    fn assign(index: u8, expr: &[u8]) -> Vec<u8> {
        command(21, &[&[b'f', index, 0][..], &(expr.len() as u16).to_le_bytes(), expr].concat())
    }

    fn fixture(tes4: bool, base: u32, init: &[u8], effect: Option<u32>, opcode: u16) -> (GameData, FormStore, RefTable) {
        let mut body = Vec::new();
        if !init.is_empty() {
            body.extend(assign(1, b" Z\x03\0"));
            body.extend(assign(1, init));
        }
        // Set answer to receiver.HasMagicEffect effect, then count continuations.
        let mut call = b" r\x01\0X".to_vec();
        call.extend(command(opcode, b"\x01\0r\x02\0"));
        body.extend(assign(2, &call));
        body.extend(assign(3, b" f\x03\0 1 +"));
        body.extend(command(17, &[]));
        let begin = command(16, &[&[0, 0][..], &(body.len() as u32).to_le_bytes()].concat());
        let code = [command(29, &[]), begin, body].concat();
        let kind = if tes4 { 1 } else { 1 | (1 << 16) }; // Fallout SCHR Enabled flag
        let header: Vec<_> = [0, 3, code.len() as u32, 3, kind].into_iter().flat_map(u32::to_le_bytes).collect();
        let mut script = [sub(b"EDID", b"QueryLogic\0"), sub(b"SCHR", &header), sub(b"SCDA", &code)].concat();
        for (i, name) in ["receiver", "answer", "continued"].iter().enumerate() {
            let mut local = [0; 24];
            local[0] = i as u8 + 1;
            script.extend(sub(b"SLSD", &local));
            script.extend(sub(b"SCVR", format!("{name}\0").as_bytes()));
        }
        script.extend(sub(b"SCRV", &1u32.to_le_bytes()));
        script.extend(sub(b"SCRO", &(base + 2).to_le_bytes()));
        script.extend(sub(b"SCRO", &FormId::PLAYER_REF.0.to_le_bytes()));
        let label = if base % 2 == 0 { b"Signal\0".as_slice() } else { b"Seuil\0" };
        let quest = [sub(b"EDID", label), sub(b"SCRI", &(base + 1).to_le_bytes()), sub(b"DATA", &[1, 20])].concat();
        let mut groups = vec![
            grup_top(b"SCPT", &rec(b"SCPT", base + 1, 0, &script, tes4), tes4),
            grup_top(b"QUST", &rec(b"QUST", base, 0, &quest, tes4), tes4),
        ];
        let effect_group = |flags| {
            grup_top(b"MGEF", &rec(b"MGEF", base + 2, flags, &sub(b"EDID", b"ZVFX\0"), tes4), tes4)
        };
        if effect.is_some() {
            groups.push(effect_group(0));
        }
        if let Some(flags) = effect.filter(|&flags| flags != 0) {
            // The original is valid. A later plugin deletes the winning effect.
            let mut origin = tes4_header_with_masters(tes4, 6, &[]);
            origin.extend(player_groups(tes4).concat());
            origin.extend(groups.concat());
            let mut patch = tes4_header_with_masters(tes4, 1, &["First.esm"]);
            patch.extend(effect_group(flags));
            return build_from_plugins(tes4, vec![
                Plugin::parse(&origin, "First.esm".into()).unwrap(),
                Plugin::parse(&patch, "Override.esp".into()).unwrap(),
            ]);
        }
        build_single(tes4, &groups)
    }

    fn check_query(tes4: bool, base: u32, init: &[u8], effect: Option<u32>, opcode: u16, fails: bool) {
        let (data, forms, refs) = fixture(tes4, base, init, effect, opcode);
        let cfg = || GameConfig { frame_seconds: 5.0, trace_locals: true, ..Default::default() };
        let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), cfg());
        g.new_game();
        let key = InstKey::Quest { quest: FormId(base) };
        for tick in 1..=5 {
            g.tick();
            assert_eq!(g.var(key, 3).num(), f64::from(tick), "tes4={tes4} init={init:?} effect={effect:?} op={opcode}");
            assert!(g.events.iter().any(|e| e.frame == g.frame && matches!(
                e.kind, EventKind::VarSet { index: 2, .. }
            )));
            assert_eq!(g.var(key, 2).num(), 0.0);
        }
        let assert_dispatch = |game: &Game<'_>| {
            let errors: Vec<_> = game.events.iter().filter_map(|e| match &e.kind {
                EventKind::CallFailed { error, .. } => Some(error.as_str()),
                EventKind::ScriptError { error, .. } => panic!("{error}"),
                _ => None,
            }).collect();
            if fails {
                assert_eq!(errors, ["called on an empty reference"]);
            } else {
                assert!(errors.is_empty(), "{errors:?}");
            }
        };
        assert_dispatch(&g);
        let save = g.snapshot();
        let world = World::restore(&forms, &refs, &save.sim).unwrap();
        let mut cold = Game::restore(&data, world, cfg(), &save).unwrap();
        cold.tick();
        assert_eq!(cold.var(key, 3).num(), 6.0);
        assert_dispatch(&cold);
    }

    #[test]
    fn vm_parity_unset_and_cleared_predicate_continue_without_failed_dispatch() {
        check_query(true, 0x2850, b"", Some(0), 0x10D6, false);
        check_query(true, 0x3071, b" 0", Some(0), 0x10D6, false);
        check_query(true, 0x3071, b" Z\x03\0", Some(0), 0x10D6, false);
    }

    #[test]
    fn vm_parity_preserves_other_failure_paths() {
        check_query(false, 0x2850, b"", Some(0), 0x10D6, true);
        check_query(true, 0x2850, b" 0.5", Some(0), 0x10D6, true);
        check_query(true, 0x2850, b"", None, 0x10D6, true);
        check_query(true, 0x2850, b"", Some(fnv_esm::raw::record_flags::DELETED), 0x10D6, true);
        check_query(true, 0x2850, b"", Some(0), 0x1048, true);
    }
}

// [observed] Stock TES4 1.2.0416 SayTo, four synthetic INFOs. With opposite
// speaker/listener identity results, only flag 0x02 changed which response ran.
mod vm_parity_conditions {
    use super::*;

    fn predicate(flags: u8, tail: u32, width: usize) -> Vec<u8> {
        let mut bytes = [0; 28];
        bytes[0] = flags;
        bytes[4..8].copy_from_slice(&1f32.to_le_bytes());
        bytes[8..12].copy_from_slice(&72u32.to_le_bytes());
        bytes[12..16].copy_from_slice(&FormId::PLAYER_BASE.0.to_le_bytes());
        bytes[20..24].copy_from_slice(&tail.to_le_bytes());
        bytes[24..28].copy_from_slice(&FormId::PLAYER_REF.0.to_le_bytes());
        sub(b"CTDA", &bytes[..width])
    }

    #[test]
    fn vm_parity_dialogue_routes_only_by_flag() {
        for (topic, text) in [(0x2710u32, "Wave"), (0x3500, "Salut")] {
            let mut lines = Vec::new();
            for (i, (flag, tail)) in [(0, 0), (2, 0), (0, 1), (2, 1)].into_iter().enumerate() {
                let body = [
                    sub(b"DATA", &[0; 3]), sub(b"TRDT", &[0; 16]),
                    sub(b"NAM1", format!("{text}\0").as_bytes()), predicate(flag, tail, 24),
                ].concat();
                lines.extend(rec(b"INFO", topic + i as u32 + 1, 0, &body, true));
            }
            let dialogue = [
                rec(b"DIAL", topic, 0, &sub(b"DATA", &[0]), true),
                grup_children(topic, 7, &lines, true),
            ].concat();
            let (data, forms, refs) = build_single(true, &[grup_top(b"DIAL", &dialogue, true)]);
            let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
            let other = FormId(topic + 10);
            for offset in 1..=4 {
                let info = FormId(topic + offset);
                let target = offset % 2 == 0;
                assert_eq!(g.can_say(other, Some(FormId::PLAYER_REF), info), target, "listener, row {offset}");
                assert_eq!(g.can_say(FormId::PLAYER_REF, Some(other), info), !target, "speaker, row {offset}");
                assert_eq!(data.infos[&info].conditions[0].run_on, if target { RunOn::Target } else { RunOn::Subject });
            }
            assert!(!g.can_say(other, Some(FormId::PLAYER_REF), FormId(topic + 5)));
        }
    }

    #[test]
    fn vm_parity_wire_width_and_winning_override() {
        let id = 0x2930u32;
        for (tes4, width) in [(false, 28), (false, 24), (true, 20), (true, 24)] {
            let mut plugins = Vec::new();
            for (name, masters, flags) in [("Origin.esm", vec![], 2), ("Change.esp", vec!["Origin.esm"], 0)] {
                let mut bytes = tes4_header_with_masters(tes4, 1, &masters);
                let body: Vec<_> = [0, 1, 2, 3, 4, 9].into_iter().flat_map(|mode| predicate(flags, mode, width)).collect();
                bytes.extend(grup_top(b"IDLE", &rec(b"IDLE", id, 0, &body, tes4), tes4));
                plugins.push(Plugin::parse(&bytes, name.into()).unwrap());
            }
            let (data, _, _) = build_from_plugins(tes4, plugins);
            let got: Vec<_> = data.idles[&FormId(id)].conditions.as_ref().unwrap().iter().map(|c| c.run_on).collect();
            if tes4 {
                assert_eq!(got, vec![RunOn::Subject; 6]);
            } else {
                let reference = (width == 28).then_some(FormId::PLAYER_REF.0);
                assert_eq!(got, [RunOn::Subject, RunOn::Target, RunOn::Reference(reference),
                    RunOn::CombatTarget, RunOn::LinkedReference, RunOn::Other(9)]);
            }
        }
    }
}

// ---- Optional Live 11 Official Plugins Verification -------------------------

#[test]
#[ignore = "requires local Oblivion + 10 official DLCs via NVF_OBLIVION_DATA"]
fn real_official_11_plugins_271_quest_zero_decode_errors() {
    let root = std::env::var("NVF_OBLIVION_DATA").expect("set NVF_OBLIVION_DATA to Oblivion root or Data dir");
    let root_path = Path::new(&root);
    let data_dir = if root_path.join("Oblivion.esm").is_file() {
        root_path.to_path_buf()
    } else {
        root_path.join("Data")
    };
    let official_plugins = [
        "Oblivion.esm",
        "DLCShiveringIsles.esp",
        PLUGIN_KNIGHTS,
        PLUGIN_FROSTCRAG,
        PLUGIN_BATTLEHORN,
        PLUGIN_VILE_LAIR,
        PLUGIN_THIEVES_DEN,
        PLUGIN_ORRERY,
        PLUGIN_MEHRUNES_RAZOR,
        "DLCSpellTomes.esp",
        PLUGIN_HORSE_ARMOR,
    ];
    let mut plugins = Vec::with_capacity(official_plugins.len());
    for name in official_plugins {
        let p = Path::new(&data_dir).join(name);
        let bytes = std::fs::read(&p).unwrap_or_else(|e| panic!("failed reading {}: {e}", p.display()));
        plugins.push(Plugin::parse(&bytes, name.into()).unwrap_or_else(|e| panic!("parse {name}: {e}")));
    }

    let (data, _forms, _refs) = build_from_plugins(true, plugins);

    assert!(data.quests.len() >= 414, "expected >=414 QUST, got {}", data.quests.len());
    let total_qsta: usize = data.quests.values().map(|q| q.targets.len()).sum();
    assert!(total_qsta >= 1228, "expected >=1228 QSTA, got {total_qsta}");
    assert!(data.scripts.len() >= 3000, "expected >=3000 SCPTs, got {}", data.scripts.len());
    // All 158 executable SCIT entries across the 11 official plugins (161 raw SCIT
    // subrecords minus 3 null-script 0x00000000 placeholders: DarkNightBless,
    // RitualofDeactivation, DASheogorathRatPoison).
    assert_eq!(data.script_effects.len(), 158, "expected 158 executable official SCIT entries, got {}", data.script_effects.len());
    assert!(data.mgef_by_fourcc.len() >= 140, "expected >=140 MGEF 4CCs, got {}", data.mgef_by_fourcc.len());

    // Confirm every DLC quest resolves directly to a real loaded QUST record!
    for q in [
        QUST_ND_PILGRIM,
        QUST_FROSTCRAG,
        QUST_BATTLEHORN,
        QUST_VILE_LAIR,
        QUST_THIEVES_DEN,
        QUST_ORRERY,
        QUST_MEHRUNES_RAZOR,
        QUST_HORSE_ARMOR,
    ] {
        let resolved = q.resolve_in(&data).unwrap_or_else(|| panic!("missing plugin {}", q.plugin));
        assert!(data.quests.contains_key(&resolved), "resolved DLC quest {resolved} ({}) not found in GameData.quests", q.plugin);
    }
}

mod headless_ops {
    use super::*;
    use fnv_game::{game::event, runner};
    use serde_json::json;

    pub(super) fn placed(id: u32, base: u32, actor: bool) -> Vec<u8> {
        let cell = id + 1;
        let pos = [sub(b"NAME", &base.to_le_bytes()), sub(b"DATA", &[0; 24])].concat();
        let child = rec(if actor { b"ACHR" } else { b"REFR" }, id, 0, &pos, true);
        let room = [
            rec(b"CELL", cell, 0, &sub(b"DATA", &[1]), true),
            grup_children(cell, 6, &grup_children(cell, 8, &child, true), true),
        ]
        .concat();
        grup_top(b"CELL", &room, true)
    }

    #[test]
    fn take_all_moves_visible_stacks_and_dispatches_once_per_copy() {
        for (b, text, patch) in [(0x4200u32, b"Box\0".as_slice(), false), (0x6800, b"Caisse\0", true)] {
            let (item, hidden, chest, quest, script) = (b + 2, b + 3, b + 4, b + 5, b + 6);
            let scda = build_event_setstage_scda(event::ON_ADD, &[], 1, 20);
            let mut bytes = tes4_header_with_masters(true, 12, &[]);
            bytes.extend(player_groups(true).concat());
            bytes.extend(grup_top(b"SCPT", &scpt_rec(script, "UponReceipt", &scda, &[quest], 0, true), true));
            let q = [sub(b"EDID", b"Delivery\0"), sub(b"INDX", &20i16.to_le_bytes()), sub(b"QSDT", &[0])].concat();
            bytes.extend(grup_top(b"QUST", &rec(b"QUST", quest, 0, &q, true), true));
            let body = [sub(b"FULL", text), sub(b"SCRI", &script.to_le_bytes()), sub(b"DATA", &[0; 8])].concat();
            bytes.extend(grup_top(
                b"MISC",
                &[
                    rec(b"MISC", item, 0, &body, true),
                    rec(b"MISC", hidden, 0, &sub(b"DATA", &[0; 8]), true),
                ]
                .concat(),
                true,
            ));
            let container = |count: i32| {
                let stack = |id: u32, n: i32| sub(b"CNTO", &[id.to_le_bytes(), n.to_le_bytes()].concat());
                let body = [sub(b"FULL", text), sub(b"DATA", &[0; 5]), stack(item, count), stack(hidden, 1)].concat();
                grup_top(b"CONT", &rec(b"CONT", chest, 0, &body, true), true)
            };
            bytes.extend(container(2));
            bytes.extend(placed(b, chest, false));
            let mut plugins = vec![Plugin::parse(&bytes, "Origin.esm".into()).unwrap()];
            if patch {
                let mut extra = tes4_header_with_masters(true, 1, &["Origin.esm"]);
                extra.extend(container(5));
                plugins.push(Plugin::parse(&extra, "Amend.esp".into()).unwrap());
            }
            let (data, forms, refs) = build_from_plugins(true, plugins);
            let target = FormId(b).to_string();
            let count = |of: &str, id: u32| json!({"op":"get_item_count","of":of,"item":FormId(id).to_string(),"label":"units"});
            let input = runner::parse_input_value(&json!({"format":runner::ACTIONS_FORMAT,"actions":[
                {"op":"player_activate","target":target,"label":"opened"},{"op":"take_all"},{"op":"take_all"},
                count("player",item),count(&target,item),count(&target,hidden),
                {"op":"get_quest","quest":"Delivery","fields":["stage"],"label":"result"}
            ]}))
            .unwrap();
            let t = runner::run(&data, &forms, &refs, &input).unwrap();
            assert_eq!(t["observations"][0]["opened"], target, "{t}");
            assert!(t["steps"][1]["error"].is_null(), "{t}");
            assert!(t["steps"][2]["error"].is_string());
            assert_eq!(t["observations"][1]["count"], if patch { 5 } else { 2 });
            assert_eq!(t["observations"][2]["count"], 0);
            assert_eq!(t["observations"][3]["count"], 1);
            assert_eq!(t["observations"][4]["stage"], 20, "{t}");
            let events = t["events"].as_array().unwrap();
            // The TES4 transfer consumer runs one item script for each moved copy.
            let adds: Vec<_> = events.iter().enumerate().filter(|(_, e)| e["block"] == "OnAdd").collect();
            assert_eq!(adds.len(), if patch { 5 } else { 2 });
            let opened = events.iter().position(|e| e["kind"] == "menu_opened" && e["menu"] == 1008).unwrap();
            let closed = events.iter().position(|e| e["kind"] == "menu_closed" && e["menu"] == 1008).unwrap();
            assert!(adds.iter().all(|(i, _)| opened < *i && *i < closed));
            assert!(!events.iter().any(|e| e["kind"] == "call_failed" || e["kind"] == "script_error"));

            // An intervening action leaves the original auto-close behavior in place.
            let legacy = runner::parse_input_value(&json!({"format":runner::ACTIONS_FORMAT,"actions":[
                {"op":"player_activate","target":target},count("player",item),{"op":"take_all"}
            ]})).unwrap();
            let t = runner::run(&data, &forms, &refs, &legacy).unwrap();
            assert_eq!(t["observations"][0]["count"], 0);
            assert_eq!(t["steps"][2]["error"], "no container open");
        }
    }

    #[test]
    fn take_all_requires_an_opened_container() {
        for tes4 in [true, false] {
            let (data, forms, refs) = build_single(tes4, &[]);
            let input = runner::parse_input_value(&json!({"format":runner::ACTIONS_FORMAT,"actions":[{"op":"take_all"}]})).unwrap();
            assert!(!runner::applies_now(&input.actions[0]));
            let t = runner::run(&data, &forms, &refs, &input).unwrap();
            assert_eq!(
                t["steps"][0]["error"],
                if tes4 {
                    "no container open"
                } else {
                    "this action requires live pilot input"
                }
            );
        }
    }

    #[test]
    fn faction_seeds_only_the_named_reference_and_survives_reload() {
        let (data, forms, refs) = build_single(
            true,
            &[
                grup_top(b"FACT", &rec(b"FACT", 0x3140, 0, &sub(b"EDID", b"Guild\0"), true), true),
                grup_top(b"NPC_", &rec(b"NPC_", 0x3150, 0, &sub(b"EDID", b"Member\0"), true), true),
                placed(0x3160, 0x3150, true),
            ],
        );
        let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
        let p = FormId::PLAYER_REF;
        let npc = FormId(0x3160);
        let check = |g: &mut Game<'_>, r, rank: f64| {
            let arg = ArgValue::Value(Value::Ref(0x3140));
            assert_eq!(
                g.call_function(&make_ctx(0x1047, Some(r)), std::slice::from_ref(&arg)).num(),
                f64::from(rank >= 0.0)
            );
            assert_eq!(g.call_function(&make_ctx(0x1049, Some(r)), &[arg]).num(), rank);
        };
        check(&mut g, p, -1.0);
        let seed = json!({"kind":"faction","faction":"Guild","rank":3});
        assert!(
            runner::apply_given_entries(
                &mut g,
                &[
                    seed.clone(),
                    seed,
                    json!({"kind":"faction","of":"0x3160","faction":"Guild","rank":0})
                ]
            )
            .is_empty()
        );
        check(&mut g, p, 3.0);
        check(&mut g, npc, 0.0);
        let invalid = json!({"kind":"faction","of":"0x3160","faction":"Guild","rank":4,"expelled":true});
        assert_eq!(runner::apply_given_entries(&mut g, &[invalid]).len(), 1);
        check(&mut g, npc, 0.0);
        assert!(!g.is_pc_expelled(FormId(0x3140)));
        assert_eq!(
            runner::apply_given_entries(
                &mut g,
                &[
                    json!({"kind":"faction","faction":"Member","rank":1}),
                    json!({"kind":"faction","faction":"Guild","of":"0xABC","rank":1}),
                    json!({"kind":"faction","faction":"Guild","rank":-2})
                ]
            )
            .len(),
            3
        );
        let save = g.snapshot();
        let mut cold = Game::restore(
            &data,
            World::restore(&forms, &refs, &save.sim).unwrap(),
            GameConfig::default(),
            &save,
        )
        .unwrap();
        check(&mut cold, p, 3.0);
        assert!(runner::apply_given_entries(&mut cold, &[json!({"kind":"faction","faction":"Guild","rank":-1})]).is_empty());
        check(&mut cold, p, -1.0);
        check(&mut cold, npc, 0.0);
    }

    #[test]
    fn stat_seed_is_absolute_and_queried_by_the_vm() {
        let (data, forms, refs) = build_single(true, &[]);
        let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
        let read = |g: &mut Game<'_>, code| {
            g.call_function(&make_ctx(obl::OP_GET_PC_MISC_STAT, None), &[ArgValue::Enum(code)])
                .num()
        };
        let seed = json!({"kind":"misc_stat","stat":15,"value":12});
        assert!(runner::apply_given_entries(&mut g, &[seed.clone(), seed]).is_empty());
        assert_eq!(read(&mut g, 15), 12.0);
        assert_eq!(read(&mut g, 14), 0.0);
        let name = data.table.enum_name("misc_stat", 4).unwrap();
        assert!(runner::apply_given_entries(&mut g, &[json!({"kind":"misc_stat","stat":name,"value":7})]).is_empty());
        assert_eq!(read(&mut g, 4), 7.0);
        assert_eq!(
            runner::apply_given_entries(
                &mut g,
                &[
                    json!({"kind":"misc_stat","stat":-1,"value":1}),
                    json!({"kind":"misc_stat","stat":65536,"value":1}),
                    json!({"kind":"misc_stat","stat":"missing","value":1}),
                    json!({"kind":"misc_stat","stat":15,"value":-1})
                ]
            )
            .len(),
            4
        );
        let save = g.snapshot();
        let mut cold = Game::restore(
            &data,
            World::restore(&forms, &refs, &save.sim).unwrap(),
            GameConfig::default(),
            &save,
        )
        .unwrap();
        assert_eq!(read(&mut cold, 15), 12.0);
    }

    #[test]
    fn fallout_and_ttw_load_orders_reject_new_seeds() {
        for names in [&["FalloutNV.esm"][..], &["FalloutNV.esm", "Fallout3.esm", "TaleOfTwoWastelands.esm"][..]] {
            let mut plugins = Vec::new();
            for (i, name) in names.iter().enumerate() {
                let mut bytes = tes4_header_with_masters(false, 5, &names[..i]);
                if i == 0 {
                    bytes.extend(player_groups(false).concat());
                    bytes.extend(grup_top(b"FACT", &rec(b"FACT", 0x3140, 0, &sub(b"EDID", b"Guild\0"), false), false));
                }
                plugins.push(Plugin::parse(&bytes, (*name).into()).unwrap());
            }
            let (data, forms, refs) = build_from_plugins(false, plugins);
            let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
            let errors = runner::apply_given_entries(&mut g, &[
                json!({"kind":"faction","faction":"Guild","rank":1}),
                json!({"kind":"misc_stat","stat":15,"value":1}),
            ]);
            assert_eq!(errors.len(), 2);
            assert_eq!(runner::apply_given_entries(&mut g, &[json!({"kind":"faction","faction":"Guild","rank":1,"expelled":true})]).len(), 1);
            assert!(!g.is_pc_expelled(FormId(0x3140)));
            assert_eq!(g.misc_stat(15), 0.0);
            let input = runner::parse_input_value(&json!({"format":runner::ACTIONS_FORMAT,"actions":[{"op":"take_all"},{"op":"buy_item","index":0}]})).unwrap();
            let t = runner::run(&data, &forms, &refs, &input).unwrap();
            assert_eq!(t["steps"][0]["error"], "this action requires live pilot input");
            assert_eq!(t["steps"][1]["error"], "this action requires live pilot input");
        }
    }
}

mod headless_ops_2 {
    use super::*;
    use fnv_game::{game::event, runner};
    use serde_json::{Value as Json, json};

    pub(super) fn room(cell: u32, children: &[u8]) -> Vec<u8> {
        let body = [
            rec(b"CELL", cell, 0, &sub(b"DATA", &[1]), true),
            grup_children(cell, 6, &grup_children(cell, 8, children, true), true),
        ]
        .concat();
        grup_top(b"CELL", &body, true)
    }
    pub(super) fn placed(actor: bool, id: u32, base: u32, extra: &[u8]) -> Vec<u8> {
        let mut body = sub(b"NAME", &base.to_le_bytes());
        body.extend(extra);
        body.extend(sub(b"DATA", &[0; 24]));
        rec(if actor { b"ACHR" } else { b"REFR" }, id, 0, &body, true)
    }
    pub(super) fn effect(b: u32, block: u16) -> Vec<u8> {
        let q = [sub(b"EDID", b"Signal\0"), sub(b"INDX", &23i16.to_le_bytes()), sub(b"QSDT", &[0])].concat();
        let scda = build_event_setstage_scda(block, &[], 1, 23);
        [
            grup_top(b"QUST", &rec(b"QUST", b, 0, &q, true), true),
            grup_top(b"SCPT", &scpt_rec(b + 1, "Observe", &scda, &[b], 0, true), true),
        ]
        .concat()
    }
    fn run(f: &(GameData, FormStore, RefTable), given: Json, actions: Json) -> Json {
        let input = runner::parse_input_value(&json!({"format":runner::ACTIONS_FORMAT,"given":given,"actions":actions})).unwrap();
        let t = runner::run(&f.0, &f.1, &f.2, &input).unwrap();
        assert_eq!(t["given_errors"], json!([]), "{t}");
        t
    }
    #[test]
    fn placed_actor_ticks_only_in_loaded_destination() {
        let b = 0x6120u32;
        let f = build_single(
            true,
            &[
                effect(b, event::GAME_MODE),
                grup_top(b"NPC_", &rec(b"NPC_", b + 2, 0, &sub(b"SCRI", &(b + 1).to_le_bytes()), true), true),
                room(b + 3, &placed(true, b + 4, b + 2, &[])),
                room(b + 5, &placed(false, b + 6, b + 7, &[])),
                grup_top(b"STAT", &rec(b"STAT", b + 7, 0, &sub(b"EDID", b"Marker\0"), true), true),
            ],
        );
        for (cell, expected) in [(b + 3, 0), (b + 5, 23)] {
            let t = run(
                &f,
                json!([{"kind":"place","ref":"player","cell":FormId(b+5).to_string(),"pos":[0,0,0]},
                {"kind":"place","ref":FormId(b+4).to_string(),"cell":FormId(cell).to_string(),"pos":[1,2,3]}]),
                json!([{"op":"wait_frames","frames":0},{"op":"save_load"},{"op":"wait_frames","frames":2},{"op":"get_quest","quest":"Signal","fields":["stage"],"label":"result"}]),
            );
            assert!(t["steps"][1]["error"].is_null(), "{t}");
            assert_eq!(t["observations"].as_array().unwrap().last().unwrap()["stage"], expected, "{t}");
        }
    }

    #[test]
    fn expulsion_is_saved_independent_of_rank() {
        let (data, forms, refs) = build_single(
            true,
            &[grup_top(b"FACT", &rec(b"FACT", 0x6250, 0, &sub(b"EDID", b"Circle\0"), true), true)],
        );
        let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
        let query = |g: &mut Game<'_>, op| {
            g.call_function(&make_ctx(op, Some(FormId::PLAYER_REF)), &[ArgValue::Value(Value::Ref(0x6250))])
                .num()
        };
        let seed = |flag| json!({"kind":"faction","faction":"Circle","rank":2,"expelled":flag});
        assert_eq!(query(&mut g, 0x10c1), 0.0);
        assert!(runner::apply_given_entries(&mut g, &[seed(true), seed(true)]).is_empty());
        assert!(runner::apply_given_entries(&mut g, &[json!({"kind":"faction","faction":"Circle","rank":3})]).is_empty());
        let save = g.snapshot();
        let mut cold = Game::restore(
            &data,
            World::restore(&forms, &refs, &save.sim).unwrap(),
            GameConfig::default(),
            &save,
        )
        .unwrap();
        assert_eq!(query(&mut cold, 0x10c1), 1.0);
        assert_eq!(query(&mut cold, 0x1049), 3.0);
        assert_eq!(
            runner::apply_given_entries(&mut cold, &[json!({"kind":"faction","faction":"0x6666","rank":0,"expelled":false})]).len(),
            1
        );
        assert_eq!(query(&mut cold, 0x10c1), 1.0);
        assert!(runner::apply_given_entries(&mut cold, &[seed(false)]).is_empty());
        assert_eq!(query(&mut cold, 0x10c1), 0.0);
        assert_eq!(query(&mut cold, 0x1049), 2.0);
    }

    #[test]
    fn set_item_value_requires_item_and_preserves_explicit_receiver() {
        use fnv_game::{game::InstKey, trace::EventKind};
        let b = 0x7620u32;
        let (data, forms, refs) = vendor(b, true, false, false);
        let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
        let mut ctx = make_ctx(0x1155, None);
        let value = [ArgValue::Value(Value::Num(13.0))];
        g.call_function(&ctx, &value);
        let key = |item| InstKey::Item { holder: FormId::PLAYER_REF, item };
        ctx.inst = Some(key(FormId(b + 3)));
        g.call_function(&ctx, &[]);
        ctx.inst = Some(key(FormId(b + 90)));
        g.call_function(&ctx, &value);
        ctx.inst = Some(key(FormId(b + 2)));
        g.call_function(&ctx, &value);
        assert_eq!(g.events.iter().filter(|e| matches!(e.kind, EventKind::CallFailed { .. })).count(), 4);
        assert!(g.forms.item_values.is_empty());
        ctx.inst = Some(key(FormId(b + 3)));
        ctx.on = Some(GOLD_001);
        g.call_function(&ctx, &value);
        assert_eq!(g.forms.item_values.get(&GOLD_001), Some(&13));
        assert_eq!(g.forms.item_values.len(), 1);
    }

    #[test]
    fn set_item_value_fallout_keeps_reference_requirement() {
        use fnv_game::{game::InstKey, trace::EventKind};
        for names in [&["FalloutNV.esm"][..], &["FalloutNV.esm", "Fallout3.esm", "TaleOfTwoWastelands.esm"][..]] {
            let mut plugins = Vec::new();
            let item = FormId(0x7780);
            for (i, name) in names.iter().enumerate() {
                let mut bytes = tes4_header_with_masters(false, 5, &names[..i]);
                if i == 0 {
                    bytes.extend(player_groups(false).concat());
                    bytes.extend(grup_top(b"MISC", &rec(b"MISC", item.0, 0, &sub(b"DATA", &[0; 8]), false), false));
                }
                plugins.push(Plugin::parse(&bytes, (*name).into()).unwrap());
            }
            let (data, forms, refs) = build_from_plugins(false, plugins);
            assert!(forms.item(item).is_some());
            let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
            let mut ctx = make_ctx(0x1155, None);
            ctx.inst = Some(InstKey::Item { holder: FormId::PLAYER_REF, item });
            let value = [ArgValue::Value(Value::Num(17.0))];
            g.call_function(&ctx, &value);
            assert!(g.events.iter().any(|e| matches!(&e.kind, EventKind::CallFailed { error, .. } if error == "no calling reference")));
            assert!(g.forms.item_values.is_empty());
            ctx.on = Some(item);
            g.call_function(&ctx, &value);
            assert_eq!(g.forms.item_values.get(&item), Some(&17));
        }
    }

    #[test]
    fn set_item_value_installed_receipt_transfers() {
        let Some(root) = std::env::var_os("NVF_OBLIVION_DATA") else { return };
        let mut dir = Path::new(&root).to_path_buf();
        if dir.join("Data").is_dir() {
            dir.push("Data");
        }
        let plugins = ["Oblivion.esm", PLUGIN_BATTLEHORN, PLUGIN_FROSTCRAG]
            .into_iter()
            .map(|name| Plugin::open(dir.join(name)).unwrap())
            .collect();
        let (data, forms, refs) = build_from_plugins(true, plugins);
        let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
        g.new_game();
        for (stock, item) in [(0x0100b095, 0x0100b09c), (0x0200124f, 0x02000d5a)] {
            let (stock, item) = (FormId(stock), FormId(item));
            assert_eq!(g.world.item_count(stock, item).unwrap(), 1);
            assert!(!g.forms.item_values.contains_key(&item));
            assert_eq!(g.world.transfer(stock, FormId::PLAYER_REF, item, 1).unwrap(), 1);
            g.transferred_item_events(stock, FormId::PLAYER_REF, item, 1);
            assert_eq!(g.forms.item_values.get(&item), Some(&0));
        }
    }

    fn value_script(id: u32, value: i32) -> Vec<u8> {
        let mut body = Vec::new();
        body.extend(0x1155u16.to_le_bytes());
        body.extend(7u16.to_le_bytes());
        body.extend(1u16.to_le_bytes());
        body.push(b'n');
        body.extend(value.to_le_bytes());
        let mut code = Vec::new();
        for word in [0x1du16, 0, 0x10, 6, event::ON_ADD] {
            code.extend(word.to_le_bytes());
        }
        code.extend((body.len() as u32).to_le_bytes());
        code.extend(body);
        code.extend(0x11u32.to_le_bytes());
        grup_top(b"SCPT", &scpt_rec(id, "Reprice", &code, &[], 0, true), true)
    }

    #[test]
    fn set_item_value_on_add_reprices_next_purchase() {
        for (b, patch) in [(0x7520u32, false), (0x8190, true)] {
            let f = shop(b, true, patch, false, true);
            let t = run(
                &f,
                json!([{"kind":"item_count","of":"player","item":"Coin","count":500}]),
                json!([
                    {"op":"talk","actor":FormId(b+6).to_string(),"topic":FormId(b+8).to_string()},
                    {"op":"buy_item","name":if patch {"Jeton"} else {"Token"}},
                    {"op":"get_item_count","of":"player","item":"Coin","label":"first"},
                    {"op":"buy_item","item":FormId(b+3).to_string()},
                    {"op":"get_item_count","of":"player","item":"Coin","label":"second"}
                ]),
            );
            let events = t["events"].as_array().unwrap();
            assert!(events.iter().all(|e| e["kind"] != "call_failed"), "{events:?}");
            assert!(t["steps"].as_array().unwrap().iter().all(|s| s["error"].is_null()));
            assert_eq!(events.iter().filter(|e| e["block"] == "OnAdd").count(), 2);
            let counts: Vec<_> = t["observations"].as_array().unwrap().iter().filter_map(|o| o["count"].as_i64()).collect();
            assert_eq!(counts.len(), 2);
            assert!(500 - counts[0] > counts[0] - counts[1]);
            assert!(counts[0] > counts[1]);
            let mut g = Game::new(&f.0, World::new(&f.1, &f.2, SimConfig::default()), GameConfig::default());
            g.new_game();
            let item = FormId(b + 3);
            g.world.add_item(FormId::PLAYER_REF, item, 2).unwrap();
            g.transferred_item_events(FormId(b + 7), FormId::PLAYER_REF, item, 2);
            assert_eq!(g.forms.item_values.get(&item), Some(&0));
            assert_eq!(g.forms.item_values.len(), 1);
            let save = g.snapshot();
            let cold = Game::restore(&f.0, World::restore(&f.1, &f.2, &save.sim).unwrap(), GameConfig::default(), &save).unwrap();
            assert_eq!(cold.forms.item_values, g.forms.item_values);
        }
    }
    fn vendor(b: u32, service: bool, patch: bool, additional: bool) -> (GameData, FormStore, RefTable) {
        shop(b, service, patch, additional, false)
    }

    fn shop(b: u32, service: bool, patch: bool, additional: bool, reprice: bool) -> (GameData, FormStore, RefTable) {
        let mut bytes = tes4_header_with_masters(true, 24, &[]);
        bytes.extend(player_groups(true).concat());
        bytes.extend(if reprice { value_script(b + 1, if patch { 99 } else { 0 }) } else { effect(b, event::ON_ADD) });
        let mut ai = [0u8; 12];
        if service {
            ai[4..8].copy_from_slice(&(1u32 << 10).to_le_bytes());
        }
        let mut stats = [0u8; 33];
        stats[17] = 63;
        stats[21] = 97;
        stats[32] = 41;
        let npc = [sub(b"FULL", b"Clerk\0"), sub(b"AIDT", &ai), sub(b"DATA", &stats)].concat();
        bytes.extend(grup_top(b"NPC_", &rec(b"NPC_", b + 2, 0, &npc, true), true));
        let item = [
            sub(b"EDID", b"Token\0"),
            sub(b"FULL", if patch { b"Jeton\0" } else { b"Token\0" }),
            sub(b"SCRI", &(b + 1).to_le_bytes()),
            sub(b"DATA", &[10, 0, 0, 0, 0, 0, 0, 0]),
        ]
        .concat();
        let gold = [
            sub(b"EDID", b"Coin\0"),
            sub(b"FULL", b"Coin\0"),
            sub(b"DATA", &[1, 0, 0, 0, 0, 0, 0, 0]),
        ]
        .concat();
        bytes.extend(grup_top(
            b"MISC",
            &[rec(b"MISC", GOLD_001.0, 0, &gold, true), rec(b"MISC", b + 3, 0, &item, true)].concat(),
            true,
        ));
        let stock = |n: i32| {
            let body = [
                sub(b"DATA", &[0; 5]),
                sub(b"CNTO", &[(b + 3).to_le_bytes(), n.to_le_bytes()].concat()),
            ]
            .concat();
            grup_top(b"CONT", &rec(b"CONT", b + 4, 0, &body, true), true)
        };
        bytes.extend(stock(2));
        let mut children = placed(true, b + 6, b + 2, &sub(b"XMRC", &(b + 7).to_le_bytes()));
        children.extend(placed(false, b + 7, b + 4, &[]));
        if additional {
            children.extend(placed(false, b + 10, b + 4, &sub(b"XOWN", &(b + 2).to_le_bytes())));
            children.extend(placed(false, b + 11, b + 4, &[]));
        }
        bytes.extend(room(b + 5, &children));
        let info = [sub(b"DATA", &[0; 3]), sub(b"TRDT", &[0; 16]), sub(b"NAM1", b"Welcome\0")].concat();
        bytes.extend(grup_top(
            b"DIAL",
            &[
                rec(b"DIAL", b + 8, 0, &sub(b"DATA", &[0]), true),
                grup_children(b + 8, 7, &rec(b"INFO", b + 9, 0, &info, true), true),
            ]
            .concat(),
            true,
        ));
        let mut plugins = vec![Plugin::parse(&bytes, "Shop.esm".into()).unwrap()];
        if patch {
            let mut extra = tes4_header_with_masters(true, 1, &["Shop.esm"]);
            if reprice {
                extra.extend(value_script(b + 1, 0));
            } else {
                extra.extend(stock(1));
            }
            plugins.push(Plugin::parse(&extra, "Update.esp".into()).unwrap());
        }
        build_from_plugins(true, plugins)
    }

    #[test]
    fn buy_exact_stock_and_charge_once_per_copy() {
        for (b, patch, service, money, n) in [
            (0x6510u32, false, true, 500, 2),
            (0x6810, true, true, 500, 1),
            (0x6510, false, false, 500, 0),
            (0x6510, false, true, 0, 0),
        ] {
            let f = vendor(b, service, patch, false);
            let actor = FormId(b + 6).to_string();
            let stock = FormId(b + 7).to_string();
            let name = if patch { "Jeton" } else { "Token" };
            let t = run(
                &f,
                json!([{"kind":"item_count","of":"player","item":"Coin","count":money}]),
                json!([
                    {"op":"buy_item","item":"Token"},{"op":"talk","actor":actor,"topic":FormId(b+8).to_string()},
                    {"op":"buy_item","name":name},{"op":"buy_item","item":"Token"},{"op":"buy_item","index":0},
                    {"op":"get_item_count","of":"player","item":"Token","label":"bought"},
                    {"op":"get_item_count","of":stock,"item":"Token","label":"stock"},
                    {"op":"get_item_count","of":"player","item":"Coin","label":"gold"},
                    {"op":"get_quest","quest":"Signal","fields":["stage"],"label":"result"}
                ]),
            );
            assert!(t["steps"][0]["error"].is_string());
            assert!(t["steps"][1]["error"].is_null(), "{t}");
            for i in 0..3 {
                assert_eq!(t["steps"][i + 2]["error"].is_null(), i < n, "{t}");
            }
            let obs = &t["observations"];
            assert_eq!(obs[0]["count"], n);
            assert_eq!(obs[1]["count"], if patch { 1 - n } else { 2 - n });
            let left = obs[2]["count"].as_i64().unwrap();
            if n == 0 {
                assert_eq!(left, money);
            } else {
                assert!(left < money && left >= 0);
            }
            assert_eq!(obs[3]["stage"], if n == 0 { 0 } else { 23 });
            assert_eq!(t["events"].as_array().unwrap().iter().filter(|e| e["block"] == "OnAdd").count(), n);
        }
    }
    #[test]
    fn enabled_owned_stock_is_disambiguated_and_retained_across_load() {
        let b = 0x7200u32;
        let f = vendor(b, true, false, true);
        let actor = FormId(b + 6).to_string();
        let stock = FormId(b + 7).to_string();
        let sibling = FormId(b + 10).to_string();
        let unrelated = FormId(b + 11).to_string();
        let count = |of: &str| json!({"op":"get_item_count","of":of,"item":"Token","label":"count"});
        for disabled in [false, true] {
            let t = run(
                &f,
                json!([
                    {"kind":"item_count","of":"player","item":"Coin","count":500},
                    {"kind":"disabled","of":sibling,"disabled":disabled}
                ]),
                json!([
                    {"op":"talk","actor":actor,"topic":FormId(b+8).to_string()},
                    {"op":"buy_item","item":"Token"},
                    {"op":"buy_item","index":1},
                    {"op":"end_talk"},{"op":"save_load"},
                    count("player"),count(&stock),count(&sibling),count(&unrelated)
                ]),
            );
            assert!(t["steps"][0]["error"].is_null(), "{t}");
            assert_eq!(t["steps"][1]["error"].is_null(), disabled, "{t}");
            assert_eq!(t["steps"][2]["error"].is_null(), !disabled, "{t}");
            assert!(t["steps"][4]["error"].is_null(), "{t}");
            let counts: Vec<_> = t["observations"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|e| e["count"].as_u64())
                .collect();
            assert_eq!(counts, if disabled { [1, 1, 2, 2] } else { [1, 2, 1, 2] });
            assert_eq!(t["events"].as_array().unwrap().iter().filter(|e| e["block"] == "OnAdd").count(), 1);
        }
    }

    #[test]
    fn failed_delivery_refunds_and_missing_stock_cannot_charge() {
        let b = 0x7100u32;
        let f = vendor(b, true, false, false);
        let actor = FormId(b + 6).to_string();
        let stock = FormId(b + 7).to_string();
        let t = run(
            &f,
            json!([
                {"kind":"item_count","of":"player","item":"Coin","count":500},
                {"kind":"item_count","of":"player","item":"Token","count":i32::MAX}
            ]),
            json!([
                {"op":"talk","actor":actor,"topic":FormId(b+8).to_string()},
                {"op":"buy_item","name":"missing"},
                {"op":"buy_item","item":"Token"},
                {"op":"get_item_count","of":"player","item":"Coin","label":"gold"},
                {"op":"get_item_count","of":stock,"item":"Token","label":"left"}
            ]),
        );
        assert_eq!(t["steps"][1]["error"], "item absent from eligible barter stock");
        assert_eq!(t["steps"][2]["error"], "barter transfer failed");
        assert_eq!(t["observations"][0]["count"], 500);
        assert_eq!(t["observations"][1]["count"], 2);
        assert!(!t["events"].as_array().unwrap().iter().any(|e| e["block"] == "OnAdd"));
    }

    #[test]
    fn merchant_inventory_uses_the_skill_quote_even_with_disabled_chest() {
        use fnv_game::oblivion_gmst::{OblivionGmstGameExt, OblivionGmstTable};
        use fnv_game::oblivion_rpg::OblivionSkill;
        let b = 0x7300;
        let f = vendor(b, true, false, false);
        let actor = FormId(b + 6);
        let mut game = Game::new(&f.0, World::new(&f.1, &f.2, SimConfig::default()), GameConfig::default());
        game.new_game();
        let skill = game.player.oblivion.as_ref().map_or(25, |p| p.skill(OblivionSkill::Mercantile));
        let disposition = fnv_game::oblivion_scripts::effective_disposition(&game, actor, FormId::PLAYER_REF).round() as u8;
        let gmst = OblivionGmstTable::from_game(&game).unwrap();
        let (buy, _) = fnv_game::oblivion_economy_social::oblivion_barter_price_multipliers(skill, 63, 41., disposition, 0., 1., &gmst);
        let price = (10. * buy).ceil() as i32;
        for coins in [price - 1, price] {
            let t = run(&f, json!([
                {"kind":"item_count","of":"player","item":"Coin","count":coins},
                {"kind":"item_count","of":actor.to_string(),"item":"Token","count":1},
                {"kind":"disabled","of":FormId(b+7).to_string(),"disabled":true}
            ]), json!([
                {"op":"talk","actor":actor.to_string(),"topic":FormId(b+8).to_string()},
                {"op":"buy_item","item":"Token"},
                {"op":"get_item_count","of":"player","item":"Coin","label":"gold"},
                {"op":"get_item_count","of":actor.to_string(),"item":"Token","label":"remaining"}
            ]));
            assert_eq!(t["steps"][1]["error"].is_null(), coins == price, "{t}");
            assert_eq!(t["observations"][0]["count"], if coins == price { 0 } else { coins });
            assert_eq!(t["observations"][1]["count"], i32::from(coins < price));
        }
    }
}

mod parent_activation {
    use super::*;
    use fnv_game::{
        game::{InstKey, event},
        trace::EventKind,
    };

    fn op(code: u16, body: &[u8]) -> Vec<u8> {
        [code.to_le_bytes().as_slice(), &(body.len() as u16).to_le_bytes(), body].concat()
    }
    fn set(index: u8, expr: &[u8]) -> Vec<u8> {
        op(21, &[&[b'f', index, 0][..], &(expr.len() as u16).to_le_bytes(), expr].concat())
    }
    fn send(slot: u8, flag: Option<i32>) -> Vec<u8> {
        let mut args = vec![if flag.is_some() { 2 } else { 1 }, 0, b'r', slot, 0];
        if let Some(x) = flag {
            args.push(b'n');
            args.extend(x.to_le_bytes());
        }
        [vec![28, 0, 1, 0], op(0x100d, &args)].concat()
    }
    fn script(base: u32, tes4: bool, receiver: &[u8], calls: &[u8], quest: bool) -> Vec<u8> {
        let body = [
            set(1, receiver),
            set(2, b" X\xce\x10\0\0"),
            set(3, b" f\x03\0 1 +"),
            calls.to_vec(),
            set(4, b" f\x04\0 1 +"),
            op(17, &[]),
        ]
        .concat();
        let begin = op(16, &[&[0, 0][..], &(body.len() as u32).to_le_bytes()].concat());
        let code = [op(29, &[]), begin, body].concat();
        let kind = u32::from(quest) | (u32::from(!tes4) << 16);
        let header: Vec<_> = [0, 3, code.len() as u32, 4, kind].into_iter().flat_map(u32::to_le_bytes).collect();
        let mut data = [sub(b"EDID", b"ForwardLogic\0"), sub(b"SCHR", &header), sub(b"SCDA", &code)].concat();
        for (i, name) in ["destination", "caller", "before", "after"].iter().enumerate() {
            let mut bytes = [0; 24];
            bytes[0] = i as u8 + 1;
            data.extend(sub(b"SLSD", &bytes));
            data.extend(sub(b"SCVR", format!("{name}\0").as_bytes()));
        }
        for i in [1u32, 2] {
            data.extend(sub(b"SCRV", &i.to_le_bytes()));
        }
        data.extend(sub(b"SCRO", &FormId::PLAYER_REF.0.to_le_bytes()));
        grup_top(b"SCPT", &rec(b"SCPT", base, 0, &data, tes4), tes4)
    }
    const PARENT: &[u8] = b" X\x13\x11\0\0";
    fn fixture(base: u32, tes4: bool, ttw: bool, link: bool, receiver: &[u8], calls: &[u8]) -> (GameData, FormStore, RefTable) {
        let cell = base + 1;
        let placed = |id: u32, parent: bool| {
            let mut data = sub(b"NAME", &(base + 2).to_le_bytes());
            if parent {
                data.extend(sub(b"XESP", &[(base + 4).to_le_bytes(), [0; 4]].concat()));
            }
            data.extend(sub(b"DATA", &[0; 24]));
            rec(b"REFR", id, 1024, &data, tes4)
        };
        let room = |refs: &[u8]| {
            grup_top(
                b"CELL",
                &[
                    rec(b"CELL", cell, 0, &sub(b"DATA", &[1]), tes4),
                    grup_children(cell, 6, &grup_children(cell, 8, refs, tes4), tes4),
                ]
                .concat(),
                tes4,
            )
        };
        let mut origin = tes4_header_with_masters(tes4, 12, &[]);
        origin.extend(player_groups(tes4).concat());
        origin.extend(script(base, tes4, receiver, calls, false));
        let label = if base % 2 == 0 { b"Relay\0".as_slice() } else { b"Relais\0" };
        let act = [sub(b"FULL", label), sub(b"SCRI", &base.to_le_bytes())].concat();
        origin.extend(grup_top(b"ACTI", &rec(b"ACTI", base + 2, 0, &act, tes4), tes4));
        origin.extend(room(&[placed(base + 3, false), placed(base + 4, false)].concat()));
        let name = if tes4 { "Source.esm" } else { "FalloutNV.esm" };
        let mut plugins = vec![Plugin::parse(&origin, name.into()).unwrap()];
        if link {
            let mut patch = tes4_header_with_masters(tes4, 2, &[name]);
            patch.extend(room(&placed(base + 3, true)));
            plugins.push(Plugin::parse(&patch, "Revision.esp".into()).unwrap());
        }
        if ttw {
            for addon in ["Fallout3.esm", "TaleOfTwoWastelands.esm"] {
                plugins.push(Plugin::parse(&tes4_header_with_masters(false, 0, &[name]), addon.into()).unwrap());
            }
        }
        build_from_plugins(tes4, plugins)
    }
    fn failures(g: &Game<'_>) -> Vec<String> {
        g.events
            .iter()
            .filter_map(|e| match &e.kind {
                EventKind::CallFailed { opcode, error, .. } => {
                    assert_eq!(error, "called on an empty reference");
                    Some(opcode.clone())
                }
                EventKind::ScriptError { error, .. } => panic!("{error}"),
                _ => None,
            })
            .collect()
    }
    fn drive(f: &(GameData, FormStore, RefTable), base: u32, linked: bool) -> Vec<String> {
        let (data, forms, refs) = f;
        let child = FormId(base + 3);
        let key = InstKey::Ref { reference: child };
        let mut game = Game::new(data, World::new(forms, refs, SimConfig::default()), GameConfig::default());
        let perform = |g: &mut Game<'_>, n: f64| {
            assert!(g.ref_event(child, event::GAME_MODE, None, None));
            assert_eq!(g.var(key, 2), Value::Ref(child.0));
            assert_eq!(g.var(key, 3).num(), n);
            assert_eq!(g.var(key, 4).num(), n);
        };
        perform(&mut game, 1.);
        let snapshot = game.snapshot();
        let world = World::restore(forms, refs, &snapshot.sim).unwrap();
        let mut cold = Game::restore(data, world, GameConfig::default(), &snapshot).unwrap();
        perform(&mut cold, 2.);
        for g in [&game, &cold] {
            let activated: Vec<_> = g
                .events
                .iter()
                .filter_map(|e| match &e.kind {
                    EventKind::Activated { reference, by, .. } => Some((*reference, *by)),
                    _ => None,
                })
                .collect();
            if linked {
                assert_eq!(activated, [(FormId(base + 4), child)]);
            } else {
                assert!(activated.is_empty());
            }
        }
        let errors = failures(&game);
        assert_eq!(errors, failures(&cold));
        errors
    }

    #[test]
    fn parentless_explicit_self_send_continues_without_a_failed_call() {
        // [observed] Stock TES4 1.2.0416 placed GameMode relay. Both flags
        // reached the next statement and the next pass. The absence of a
        // failure diagnostic is the engine's classification of that result.
        for (base, flag) in [(0x5100, 1), (0x5301, 0)] {
            let f = fixture(base, true, false, false, PARENT, &send(2, Some(flag)));
            assert!(drive(&f, base, false).is_empty());
        }
    }

    #[test]
    fn winning_enable_parent_dispatches_to_the_actual_target() {
        let base = 0x5400;
        let f = fixture(base, true, false, true, PARENT, &send(2, Some(1)));
        assert!(drive(&f, base, true).is_empty());
    }

    #[test]
    fn invalid_sends_remain_visible_even_after_a_benign_send() {
        let base = 0x5600;
        let valid = send(2, Some(1));
        for (linked, receiver, calls) in [
            (false, PARENT, send(3, Some(1))),
            (false, PARENT, send(2, None)),
            (false, PARENT, send(2, Some(2))),
            (false, b" 0".as_slice(), valid.clone()),
            (true, b" 0".as_slice(), valid.clone()),
            (false, PARENT, [valid, send(3, Some(0))].concat()),
        ] {
            let f = fixture(base, true, false, linked, receiver, &calls);
            assert_eq!(drive(&f, base, false), ["0x100D"]);
        }
        let f = fixture(base, true, false, false, PARENT, &[vec![28, 0, 1, 0], op(0x1022, &[])].concat());
        assert_eq!(drive(&f, base, false), ["0x1022"]);
    }

    #[test]
    fn fallout_and_ttw_keep_empty_object_diagnostics() {
        for ttw in [false, true] {
            let base = 0x5510;
            let f = fixture(base, false, ttw, false, PARENT, &send(2, Some(1)));
            assert_eq!(drive(&f, base, false), ["0x100D"]);
        }
    }

    #[test]
    fn quest_with_no_self_still_reports_empty_activation() {
        let base = 0x5900u32;
        let body = [sub(b"EDID", b"Remote\0"), sub(b"SCRI", &base.to_le_bytes()), sub(b"DATA", &[1, 20])].concat();
        let (data, forms, refs) = build_single(
            true,
            &[
                script(base, true, b" 0", &send(3, Some(0)), true),
                grup_top(b"QUST", &rec(b"QUST", base + 1, 0, &body, true), true),
            ],
        );
        let mut game = Game::new(
            &data,
            World::new(&forms, &refs, SimConfig::default()),
            GameConfig {
                frame_seconds: 5.0,
                ..Default::default()
            },
        );
        game.new_game();
        game.tick();
        assert_eq!(failures(&game), ["0x100D"]);
    }

    #[test]
    fn missing_activator_or_unrelated_null_with_parent_is_not_optional() {
        let base = 0x5a10;
        let missing = [vec![28, 0, 1, 0], op(0x100d, &[0, 0])].concat();
        let f = fixture(base, true, false, false, PARENT, &missing);
        assert_eq!(drive(&f, base, false), ["0x100D"]);

        // The local is typed NONE but this placement has a real parent.
        // A different missing input must still be diagnosed.
        let (data, forms, refs) = fixture(base, true, false, true, b" f\x01\0", &send(2, Some(1)));
        let child = FormId(base + 3);
        let key = InstKey::Ref { reference: child };
        let mut game = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
        game.store(key, Some(FormId(base)), 1, Value::NONE, "fixture", false);
        assert!(game.ref_event(child, event::GAME_MODE, None, None));
        assert_eq!(game.var(key, 1), Value::NONE);
        assert_eq!(failures(&game), ["0x100D"]);
    }

    #[test]
    fn absent_script_and_deleted_or_mismatched_self_do_not_get_a_benign_send() {
        let base = 0x5b10;
        let (data, forms, refs) = fixture(base, true, false, false, PARENT, &send(2, Some(0)));
        let child = FormId(base + 3);
        let key = InstKey::Ref { reference: child };
        for deleted in [false, true] {
            let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
            let r = if deleted { child } else { FormId(base + 4) };
            if deleted { g.world.set_deleted(child, true).unwrap(); }
            let ctx = fnv_game::game::RunCtx { self_ref: Some(r), ..Default::default() };
            assert!(g.run_event(key, FormId(base), event::GAME_MODE, None, ctx));
            assert_eq!(failures(&g), ["0x100D"]);
        }
        let (data, forms, refs) = build_single(true, &[]);
        let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
        assert!(!g.ref_event(child, event::GAME_MODE, None, None));
        assert!(failures(&g).is_empty());
    }
}

mod combat_style_reset {
    use super::*;
    use fnv_game::trace::EventKind;

    const SET_STYLE: u16 = 0x10B1;

    fn fixture(tes4: bool, id: u32, patch: bool) -> (GameData, FormStore, RefTable) {
        let actor = |style: u32| {
            let body = [
                sub(b"EDID", if patch { b"Veilleur\0" } else { b"Lookout\0" }),
                sub(b"ZNAM", &style.to_le_bytes()),
                sub(b"SCRI", &(id + 6).to_le_bytes()),
            ].concat();
            grup_top(b"NPC_", &rec(b"NPC_", id, 0, &body, tes4), tes4)
        };
        let placed = |r| {
            let body = [sub(b"NAME", &id.to_le_bytes()), sub(b"DATA", &[0; 24])].concat();
            rec(b"ACHR", r, 0, &body, tes4)
        };
        let cell = id + 5;
        let children = [placed(id + 1), placed(id + 2)].concat();
        let cells = [
            rec(b"CELL", cell, 0, &sub(b"DATA", &[1]), tes4),
            grup_children(cell, 6, &grup_children(cell, 8, &children, tes4), tes4),
        ].concat();
        let mut styles = Vec::new();
        for (offset, label) in [(3, "Quiet"), (4, "Alert"), (7, "Vigilant")] {
            styles.extend(rec(b"CSTY", id + offset, 0, &sub(b"EDID", format!("{label}\0").as_bytes()), tes4));
        }
        // GameMode with a single SetCombatStyle command and an empty argument list.
        let code: Vec<_> = [29u16, 0, 16, 6, 0, 10, 0, SET_STYLE, 2, 0, 17, 0]
            .into_iter().flat_map(u16::to_le_bytes).collect();
        let mut raw = tes4_header_with_masters(tes4, 12, &[]);
        raw.extend(player_groups(tes4).concat());
        raw.extend(actor(id + 3));
        raw.extend(grup_top(b"CSTY", &styles, tes4));
        raw.extend(grup_top(b"CELL", &cells, tes4));
        raw.extend(grup_top(b"SCPT", &scpt_rec(id + 6, "ResumeStyle", &code, &[], 0, tes4), tes4));
        let master = if tes4 { "Oblivion.esm" } else { "FalloutNV.esm" };
        let mut plugins = vec![Plugin::parse(&raw, master.into()).unwrap()];
        if patch {
            let mut change = tes4_header_with_masters(tes4, 1, &[master]);
            change.extend(actor(id + 7));
            plugins.push(Plugin::parse(&change, "Replacement.esp".into()).unwrap());
        }
        build_from_plugins(tes4, plugins)
    }

    fn errors(g: &Game<'_>) -> usize {
        g.events.iter().filter(|e| matches!(e.kind,
            EventKind::CallFailed { .. } | EventKind::ScriptError { .. })).count()
    }

    #[test]
    fn combat_style_reset_vm_and_cold_restore() {
        for (id, patch) in [(0x3800, false), (0x4510, true)] {
            let (data, forms, refs) = fixture(true, id, patch);
            let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
            let cold = |game: &Game<'_>| {
                let save = game.snapshot();
                let world = World::restore(&forms, &refs, &save.sim).unwrap();
                Game::restore(&data, world, GameConfig::default(), &save).unwrap()
            };
            let base = Some(FormId(id + if patch { 7 } else { 3 }));
            let a = FormId(id + 1);
            let b = FormId(id + 2);
            for r in [a, b] {
                assert_eq!(g.combat_style_id(r), base);
                g.call_function(&make_ctx(SET_STYLE, Some(r)), &[ArgValue::Value(Value::Ref(id + 4))]);
                assert_eq!(g.combat_style_id(r), Some(FormId(id + 4)));
            }
            let mut g = cold(&g);
            assert_eq!(g.combat_style_id(a), Some(FormId(id + 4)));
            assert!(g.ref_event(a, 0, None, None));
            assert_eq!(g.combat_style_id(a), base, "{:?}", g.events);
            g.call_function(&make_ctx(SET_STYLE, Some(a)), &[]);
            assert_eq!(errors(&g), 0);
            let g = cold(&g);
            assert_eq!(g.combat_style_id(a), base);
            assert_eq!(g.combat_style_id(b), Some(FormId(id + 4)));
        }
    }

    #[test]
    fn combat_style_reset_preserves_invalid_calls_and_fallout() {
        for tes4 in [true, false] {
            let id = 0x3700;
            let (data, forms, refs) = fixture(tes4, id, false);
            let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
            let actor = FormId(id + 1);
            let ctx = make_ctx(SET_STYLE, Some(actor));
            g.call_function(&ctx, &[ArgValue::Value(Value::Ref(id + 4))]);
            assert_eq!(errors(&g), 0);
            for bad in [0, id, id + 99] {
                let before = errors(&g);
                g.call_function(&ctx, &[ArgValue::Value(Value::Ref(bad))]);
                assert_eq!(errors(&g), before + 1);
                assert_eq!(g.combat_style_id(actor), Some(FormId(id + 4)));
            }
            g.call_function(&make_ctx(SET_STYLE, None), &[]);
            assert_eq!(errors(&g), 4);
            if !tes4 {
                g.call_function(&ctx, &[]);
                assert_eq!(errors(&g), 5);
                assert_eq!(g.combat_style_id(actor), Some(FormId(id + 4)));
            }
        }
    }
}

mod headless_self_cast {
    use super::*;
    use fnv_game::runner;
    use serde_json::json;

    #[test]
    fn cast_requires_explicit_catalog_and_keeps_live_input_separate() {
        for tes4 in [true, false] {
            let (data, forms, refs) = build_single(tes4, &[]);
            let input = runner::parse_input_value(&json!({"format":runner::ACTIONS_FORMAT,"actions":[
                {"op":"cast_spell","spell":"Arc"},{"op":"cast_scroll","item":"Page"},{"op":"buy_spell","spell":"Arc"}
            ]}))
            .unwrap();
            assert!(input.actions.iter().all(|action| !runner::applies_now(action)));
            let t = runner::run(&data, &forms, &refs, &input).unwrap();
            assert_eq!(
                t["steps"][0]["error"],
                if tes4 {
                    "TES4 spell catalog unavailable"
                } else {
                    "spells require live cast_spell input"
                }
            );
            assert_eq!(t["steps"][1]["error"], "enchanted scrolls require live cast_scroll input");
            assert_eq!(t["steps"][2]["error"], "buy_spell requires live spell merchant input");
        }
    }
    use fnv_game::oblivion_magic::OblivionMagicData;
    use serde_json::Value as Json;

    fn fixture(b: u32, known: bool, patch: bool) -> (GameData, FormStore, RefTable) {
        let mut raw = tes4_header_with_masters(true, 20, &[]);
        raw.extend(super::headless_rest::calendar(true));
        let mut actor = [sub(b"EDID", b"Player\0"), sub(b"SCRI", &(b + 11).to_le_bytes())].concat();
        if known {
            for i in 0..10 {
                actor.extend(sub(b"SPLO", &(b + i).to_le_bytes()));
            }
        }
        raw.extend(grup_top(b"NPC_", &rec(b"NPC_", FormId::PLAYER_BASE.0, 0, &actor, true), true));
        raw.extend_from_slice(&player_groups(true)[1]);
        let creature = b + 17;
        let base = b + 20;
        let cell = b + 21;
        let placed = |id| {
            let body = [sub(b"NAME", &base.to_le_bytes()), sub(b"DATA", &[0; 24])].concat();
            rec(b"ACHR", id, 0, &body, true)
        };
        let children = [placed(b + 22), placed(b + 23)].concat();
        let cells = [
            rec(b"CELL", cell, 0, &sub(b"DATA", &[1]), true),
            grup_children(cell, 6, &grup_children(cell, 8, &children, true), true),
        ].concat();
        raw.extend(grup_top(b"NPC_", &rec(b"NPC_", base, 0, &sub(b"EDID", b"Tisseur\0"), true), true));
        raw.extend(grup_top(b"CELL", &cells, true));
        raw.extend(grup_top(
            b"CREA",
            &rec(b"CREA", creature, 0, &sub(b"EDID", b"Visitor\0"), true),
            true,
        ));
        let effect = |id: u32, sig: &[u8; 4], assoc: u32| {
            let mut data = [0u8; 64];
            data[4..8].copy_from_slice(&1f32.to_le_bytes());
            data[8..12].copy_from_slice(&assoc.to_le_bytes());
            data[12] = 1;
            rec(
                b"MGEF",
                id,
                0,
                &[sub(b"EDID", &[sig.as_slice(), &[0]].concat()), sub(b"DATA", &data)].concat(),
                true,
            )
        };
        raw.extend(grup_top(
            b"MGEF",
            &[effect(b + 18, b"ZSKE", creature), effect(b + 19, b"SEFF", 0)].concat(),
            true,
        ));
        let script = build_event_setstage_scda(fnv_game::game::event::SCRIPT_EFFECT_START, &[], 1, 17);
        let hit = build_event_setstage_scda(fnv_game::game::event::ON_MAGIC_EFFECT_HIT, &[], 1, 21);
        raw.extend(grup_top(
            b"SCPT",
            &[
                scpt_rec(b + 10, "Pulse", &script, &[b + 12], 256, true),
                scpt_rec(b + 11, "Listener", &hit, &[b + 13], 0, true),
            ]
            .concat(),
            true,
        ));
        let quest = |id, stage: i16| {
            rec(
                b"QUST",
                id,
                0,
                &[
                    sub(b"EDID", format!("Marker{id}\0").as_bytes()),
                    sub(b"INDX", &stage.to_le_bytes()),
                    sub(b"QSDT", &[0]),
                ]
                .concat(),
                true,
            )
        };
        raw.extend(grup_top(b"QUST", &[quest(b + 12, 17), quest(b + 13, 21)].concat(), true));
        let spell = |i: u32, price: u32, range: u8| {
            let sig = if i == 2 || i == 6 { b"SEFF" } else { b"ZSKE" };
            let mut info = [0u8; 16];
            info[4..8].copy_from_slice(&price.to_le_bytes());
            info[12] = 1;
            if i == 4 {
                info[8] = 4;
            }
            if i == 7 {
                info[0] = 2;
            }
            if i == 9 {
                info[0] = 4;
            }
            let mut slot = [0u8; 24];
            slot[..4].copy_from_slice(sig);
            slot[12] = 4;
            slot[16] = range;
            let mut body = [
                sub(b"EDID", format!("Sounding{i}\0").as_bytes()),
                sub(b"FULL", if b % 2 == 0 { b"Call\0" } else { b"Appel\0" }),
                sub(b"SPIT", &info),
                sub(b"EFID", sig),
                sub(b"EFIT", &slot),
            ]
            .concat();
            if i == 2 {
                let mut scit = [0u8; 16];
                scit[..4].copy_from_slice(&(b + 10).to_le_bytes());
                body.extend(sub(b"SCIT", &scit));
            }
            if i == 8 {
                // A valid first slot must not allow partial payment or dispatch.
                slot[16] = 2;
                body.extend(sub(b"EFID", sig));
                body.extend(sub(b"EFIT", &slot));
            }
            rec(b"SPEL", b + i, 0, &body, true)
        };
        let mut spells = vec![];
        for i in 0..10 {
            spells.extend(spell(i, if i == 3 { 1000 } else { 10 }, if i == 5 { 1 } else { 0 }));
        }
        raw.extend(grup_top(b"SPEL", &spells, true));
        let mut plugins = vec![Plugin::parse(&raw, "Source.esm".into()).unwrap()];
        if patch {
            let mut bytes = tes4_header_with_masters(true, 2, &["Source.esm"]);
            bytes.extend(grup_top(b"SPEL", &[spell(0, 20, 0), spell(1, 10, 2)].concat(), true));
            plugins.push(Plugin::parse(&bytes, "Revision.esp".into()).unwrap());
        }
        let lo = LoadOrder::new(&plugins).unwrap();
        let catalog = OblivionMagicData::load_from_load_order(&lo).unwrap();
        let (mut data, forms, refs) = build_from_plugins(true, plugins);
        data.headless_magic = Some(Arc::new(catalog));
        (data, forms, refs)
    }

    fn play(f: &(GameData, FormStore, RefTable), actions: Json) -> Json {
        let input =
            runner::parse_input_value(&json!({"format":runner::ACTIONS_FORMAT,"frame_seconds":0.25,"actions":actions})).unwrap();
        runner::run(&f.0, &f.1, &f.2, &input).unwrap()
    }
    fn cast(i: u32) -> Json {
        json!({"op":"cast_spell","spell":format!("Sounding{i}")})
    }
    fn native(t: &Json) -> &Json {
        &t["final"]["player"]["oblivion_magic"]
    }
    fn mana(t: &Json) -> f64 {
        t["final"]["player"]["oblivion"]["magicka"].as_f64().unwrap()
    }
    fn clean(t: &Json) {
        for s in t["steps"].as_array().unwrap() {
            assert!(s["error"].is_null(), "{s}");
        }
        assert!(!t["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| matches!(e["kind"].as_str(), Some("call_failed" | "script_error"))));
    }

    fn attribute_fixture(b: u32, name: &str, revision: bool, omit_drain: bool) -> (GameData, FormStore, RefTable) {
        let mut raw = tes4_header_with_masters(true, 12, &[]);
        raw.extend(super::headless_rest::calendar(true));
        let mut actor = sub(b"EDID", b"Player\0");
        for id in b..b + 4 {
            actor.extend(sub(b"SPLO", &id.to_le_bytes()));
        }
        raw.extend(grup_top(b"NPC_", &rec(b"NPC_", FormId::PLAYER_BASE.0, 0, &actor, true), true));
        raw.extend_from_slice(&player_groups(true)[1]);
        for (i, sig) in [b"FOAT", b"DRAT"].into_iter().enumerate() {
            if omit_drain && i == 1 {
                continue;
            }
            let mut data = [0; 64];
            data[4..8].copy_from_slice(&1f32.to_le_bytes());
            let body = [sub(b"EDID", &[sig.as_slice(), &[0]].concat()), sub(b"DATA", &data)].concat();
            raw.extend(grup_top(b"MGEF", &rec(b"MGEF", b + 8 + i as u32, 0, &body, true), true));
        }
        let spell = |n: u32, patch: bool| {
            let mut info = [0; 16];
            info[4] = 5;
            info[12] = 1;
            let mut body = [
                sub(b"EDID", format!("Pitch{n}\0").as_bytes()),
                sub(b"FULL", format!("{name}\0").as_bytes()),
                sub(b"SPIT", &info),
            ].concat();
            let mut slots = vec![(b"FOAT", 0, 7, 10), (b"FOAT", 5, 6, 10), (b"DRAT", 3, 4, 8)];
            if b % 2 == 1 {
                slots.swap(0, 1);
            }
            if patch {
                slots = vec![(b"FOAT", 5, 9, 3)];
            }
            for (sig, av, magnitude, duration) in slots {
                let mut slot = [0; 24];
                slot[..4].copy_from_slice(sig);
                slot[4] = magnitude;
                slot[12] = if n == 2 && sig == b"DRAT" { 0 } else { duration };
                slot[16] = u8::from(n == 3 && sig == b"DRAT");
                slot[20] = if n == 1 && sig == b"DRAT" { 99 } else { av };
                body.extend(sub(b"EFID", sig));
                body.extend(sub(b"EFIT", &slot));
            }
            rec(b"SPEL", b + n, 0, &body, true)
        };
        for n in 0..4 {
            raw.extend(grup_top(b"SPEL", &spell(n, false), true));
        }
        let mut plugins = vec![Plugin::parse(&raw, "Chime.esm".into()).unwrap()];
        if revision {
            let mut bytes = tes4_header_with_masters(true, 1, &["Chime.esm"]);
            bytes.extend(grup_top(b"SPEL", &spell(0, true), true));
            plugins.push(Plugin::parse(&bytes, "Tune.esp".into()).unwrap());
        }
        let catalog = OblivionMagicData::load_from_load_order(&LoadOrder::new(&plugins).unwrap()).unwrap();
        let (mut data, forms, refs) = build_from_plugins(true, plugins);
        data.headless_magic = Some(Arc::new(catalog));
        (data, forms, refs)
    }

    fn attributes(t: &Json) -> Vec<i64> {
        serde_json::from_value(t["final"]["player"]["oblivion"]["attributes"].clone()).unwrap()
    }

    #[test]
    fn self_attr_siblings_rename_override_recast_and_restore() {
        let cast = json!({"op":"cast_spell","spell":"Pitch0"});
        let load = json!({"op":"save_load"});
        for (id, name, patch) in [(4200,"Pitch",false),(4200,"Ton",false),(8511,"Ton",false),(8511,"Ton",true)] {
            let f = attribute_fixture(id, name, patch, false);
            let base = play(&f, json!([{"op":"wait_frames","frames":1}]));
            let mut expected = attributes(&base);
            if patch {
                expected[5] += 9;
            } else {
                expected[0] += 7;
                expected[5] += 6;
                expected[3] -= 4;
            }
            let t = play(&f, json!([cast,cast,load,{"op":"menu","menu":1008},{"op":"wait_frames","frames":44}]));
            clean(&t);
            assert_eq!(attributes(&t), expected);
            let rows = native(&t)["active_effects"].as_array().unwrap();
            assert_eq!(rows.len(), if patch { 1 } else { 3 });
            for (i, row) in rows.iter().enumerate() {
                assert_eq!(row["effect_index"],i);
            }
            assert_eq!(rows[0]["remaining_secs"], if patch { 2.75 } else { 9.75 });
            for end in [
                json!({"op":"wait_frames","frames":45}),
                json!({"op":"wait_hours","hours":1}),
                json!({"op":"call","line":"player.Dispel Pitch0","label":"clear"}),
            ] {
                let done = play(&f, json!([cast,load,end,load]));
                clean(&done);
                assert_eq!(attributes(&done), attributes(&base));
                assert!(native(&done)["active_effects"].as_array().is_none_or(Vec::is_empty));
            }
            let av = play(&f, json!([cast,{"op":"get_av","name":"Endurance","label":"read"}]));
            clean(&av);
            assert_eq!(av["observations"].as_array().unwrap().last().unwrap()["value"].as_f64(), Some(expected[5] as f64));
        }
    }

    #[test]
    fn self_attr_base_change_survives_expiry() {
        let f = attribute_fixture(4200, "Reed", false, false);
        let t = play(&f, json!([
            {"op":"cast_spell","spell":"Pitch0"},
            {"op":"set_av","name":"Strength","value":61},
            {"op":"get_av","name":"Strength","label":"read"},
            {"op":"save_load"},{"op":"wait_frames","frames":45}
        ]));
        clean(&t);
        let read = t["observations"].as_array().unwrap().iter().find(|o| o["label"] == "read").unwrap();
        assert_eq!(read["value"].as_f64(), Some(68.));
        assert_eq!(attributes(&t)[0], 61);
    }

    #[test]
    fn self_attr_invalid_final_slot_is_atomic() {
        for missing in [true,false] {
            let f = attribute_fixture(6100, "Bell", false, missing);
            let base = play(&f, json!([{"op":"wait_frames","frames":1}]));
            for spell in ["Pitch1","Pitch2","Pitch3","Absent","Pitch0"] {
                if !missing && spell == "Pitch0" {
                    continue;
                }
                let t = play(&f, json!([{"op":"cast_spell","spell":spell}]));
                assert!(t["steps"][0]["error"].is_string(), "{spell}");
                assert_eq!(attributes(&t), attributes(&base));
                assert_eq!(native(&t),native(&base));
                assert_eq!(mana(&t),mana(&base));
            }
        }
    }


    #[test]
    fn audit93_literal_anim() {
        let player = FormId::PLAYER_REF;
        for base in [0x3210, 0x5600] {
            let mut weapons = Vec::new();
            for i in 0..6 {
                let name = format!("Outil{base}_{i}\0");
                weapons.extend(rec(b"WEAP", base + i, 0, &make_tes4_weap(name.as_bytes(), i), true));
            }
            let (data, forms, refs) = build_single(true, &[grup_top(b"WEAP", &weapons, true)]);
            let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
            for (i, expected) in [0., 1., 2., 1., 2., 0., 3.].into_iter().enumerate() {
                if i != 0 {
                    let w = FormId(base + i as u32 - 1);
                    g.world.add_item(player, w, 1).unwrap();
                    g.world.equip(player, w).unwrap();
                }
                for opcode in [0x106C, 0x106D] {
                    assert_eq!(g.call_function(&make_ctx(opcode, Some(player)), &[]), Value::Num(expected));
                }
                assert!(eval_cond(&mut g, 108, Some(player), expected));
                assert!(eval_cond(&mut g, 109, Some(player), expected));
            }
        }
    }

    #[test]
    fn audit93_literal_condition() {
        let (data, forms, refs) = build_single(true, &[]);
        let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
        assert!(eval_cond(&mut g, 108, Some(FormId::PLAYER_REF), 0.));
        assert!(!eval_cond(&mut g, 108, Some(FormId::PLAYER_REF), 1.));
    }

    #[test]
    fn audit93_learn_does_not_cast() {
        for (b, patch) in [(0x3800, false), (0x4821, true)] {
            let (data, forms, refs) = fixture(b, false, patch);
            let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
            let p = FormId::PLAYER_REF;
            let arg = |id| [ArgValue::Value(Value::Ref(id))];
            for id in [b, b + 7] {
                assert_eq!(g.call_function(&make_ctx(0x101C, Some(p)), &arg(id)), Value::Num(1.));
                assert_eq!(g.call_function(&make_ctx(0x101C, Some(p)), &arg(id)), Value::Num(0.));
                assert_eq!(g.call_function(&make_ctx(0x10D6, Some(p)), &arg(b + 18)), Value::Num(0.));
                assert!(!g.effects.iter().any(|e| e.source == FormId(id)));
            }
        }
    }

    #[test]
    fn audit93_npc_base_sync_and_passive_types() {
        let b = 0x3700;
        let (mut data, forms, refs) = fixture(b, false, false);
        for (i, ty) in [Some(0), Some(2), Some(3), None, Some(99), Some(1), Some(4), Some(5)].into_iter().enumerate() {
            let id = FormId(b + i as u32);
            if let Some(kind) = ty {
                data.spell_types.insert(id, kind);
            } else {
                data.spell_types.remove(&id);
            }
        }
        let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
        for i in 0..8 {
            g.call_function(&make_ctx(0x101C, Some(FormId(b + 22))), &[ArgValue::Value(Value::Ref(b + i))]);
        }
        for _ in 0..2 {
            g.set_loaded([FormId(b + 21)].into());
            for actor in [FormId(b + 23), FormId(b + 22)] {
                g.sync_actor_effects(actor);
                g.sync_actor_effects(actor);
                for i in 0..8 {
                    let s = FormId(b + i);
                    assert!(g.extra[&actor].spells.contains(&s));
                    let count = g.effects.iter().filter(|e| e.target == actor && e.source == s).count();
                    assert_eq!(count, usize::from(i >= 5), "{actor} spell {i}");
                }
            }
            let save = g.snapshot();
            let world = World::restore(&forms, &refs, &save.sim).unwrap();
            g = Game::restore(&data, world, GameConfig::default(), &save).unwrap();
        }
    }

    #[test]
    fn audit93_learn_restore_cast_expire() {
        let f = fixture(0x4020, false, true);
        let learn = json!({"op":"add_spell","spell":"Sounding0"});
        let restore = json!({"op":"save_load"});
        let idle = play(&f, json!([learn,restore,learn]));
        clean(&idle);
        assert!(native(&idle)["active_summon"].is_null());
        let active = play(&f, json!([learn,restore,cast(0),learn,restore]));
        clean(&active);
        assert!(mana(&active) < mana(&idle));
        assert_eq!(native(&active)["active_effects"].as_array().unwrap().len(), 1);
        let ended = play(&f, json!([learn,restore,cast(0),restore,{"op":"wait_frames","frames":24},restore]));
        clean(&ended);
        assert!(native(&ended)["active_summon"].is_null());
        let removed = play(&f, json!([learn,{"op":"remove_spell","spell":"Sounding0"},restore,cast(0)]));
        assert!(removed["steps"][3]["error"].as_str().unwrap().contains("does not know"));
    }

    #[test]
    fn audit93_winning_records_and_sibling_games() {
        let weapon = |ty| grup_top(b"WEAP", &rec(b"WEAP", 0x4000, 0, &make_tes4_weap(b"Objet\0", ty), true), true);
        let spell = |ty: u32| {
            let mut info = [0u8; 16];
            info[..4].copy_from_slice(&ty.to_le_bytes());
            let body = [sub(b"SPIT", &info), sub(b"EFID", b"SEFF"), sub(b"EFIT", &[0; 24])].concat();
            grup_top(b"SPEL", &rec(b"SPEL", 0x4001, 0, &body, true), true)
        };
        for patch in [false, true] {
            let mut raw = tes4_header_with_masters(true, 6, &[]);
            raw.extend(player_groups(true).concat());
            raw.extend(weapon(0));
            raw.extend(spell(0));
            for (id, spit) in [(0x4003, vec![]), (0x4004, sub(b"SPIT", &[4]))] {
                let body = [spit, sub(b"EFID", b"SEFF"), sub(b"EFIT", &[0; 24])].concat();
                raw.extend(grup_top(b"SPEL", &rec(b"SPEL", id, 0, &body, true), true));
            }
            raw.extend(grup_top(b"MGEF", &rec(b"MGEF", 0x4002, 0, &sub(b"EDID", b"SEFF\0"), true), true));
            let mut plugins = vec![Plugin::parse(&raw, "Original.esm".into()).unwrap()];
            if patch {
                let mut bytes = tes4_header_with_masters(true, 2, &["Original.esm"]);
                bytes.extend(weapon(5));
                bytes.extend(spell(4));
                plugins.push(Plugin::parse(&bytes, "Second.esp".into()).unwrap());
            }
            let (data, forms, refs) = build_from_plugins(true, plugins);
            let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
            let player = FormId::PLAYER_REF;
            let held = FormId(0x4000);
            for id in [FormId(0x4003), FormId(0x4004)] {
                assert_eq!(g.spell_type(id), None);
                assert!(g.add_spell(player, id));
                assert!(!g.effects.iter().any(|e| e.source == id));
            }
            let npc = FormId(0x4020);
            g.set_held_weapon(npc, Some(held));
            assert_eq!(g.weapon_anim_type(npc), if patch { 3 } else { 1 });
            g.set_held_weapon(npc, None);
            assert_eq!(g.weapon_anim_type(npc), 0);
            g.set_held_weapon(player, Some(held));
            assert_eq!(g.weapon_anim_type(player), 0);
            g.world.add_item(player, held, 1).unwrap();
            g.world.equip(player, held).unwrap();
            assert_eq!(g.weapon_anim_type(player), if patch { 3 } else { 1 });
            assert_eq!(g.spell_type(FormId(0x4001)), Some(if patch { 4 } else { 0 }));
            assert!(g.add_spell(player, FormId(0x4001)));
            g.sync_actor_effects(player);
            assert_eq!(g.effects.iter().filter(|e| e.source == FormId(0x4001)).count(), usize::from(patch));
        }
        let (data, forms, refs) = build_single(false, &[]);
        let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
        assert_eq!(g.call_function(&make_ctx(0x106C, Some(FormId::PLAYER_REF)), &[]), Value::Num(1.));
        assert_eq!(data.table.get(0x106D).unwrap().name, "IsWeaponSkillType");
    }

    #[test]
    fn audit93_installed_unarmed_and_learning() {
        let Some(root) = std::env::var_os("NVF_OBLIVION_DATA") else { return };
        let mut dir = Path::new(&root).to_path_buf();
        if dir.join("Data").is_dir() {
            dir.push("Data");
        }
        let (data, forms, refs) = build_from_plugins(true, vec![Plugin::open(dir.join("Oblivion.esm")).unwrap()]);
        let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
        g.new_game();
        let call = |g: &mut Game<'_>, op, id| {
            g.call_function(&make_ctx(op, Some(FormId::PLAYER_REF)), &[ArgValue::Value(Value::Ref(id))])
        };
        let effect = data.mgef_by_fourcc[b"ZWRA"].0;
        assert_eq!(call(&mut g, 0x101C, 0xaa062), Value::Num(1.));
        assert_eq!(call(&mut g, 0x10D6, effect), Value::Num(0.));
        let mut actions = vec![];
        for (actor, topic) in [(0x3ab4f, 0x3c159), (0x3628b, 0x62442), (0x3628b, 0x62441)] {
            actions.extend([
                json!({"op":"move_player","to":FormId(actor).to_string()}),
                json!({"op":"talk","actor":FormId(actor).to_string(),"topic":FormId(topic).to_string()}),
                json!({"op":"dismiss_message_boxes","max":8,"wait_frames":4}),
                json!({"op":"wait_talk","max_frames":6500}),
                json!({"op":"end_talk"}),
            ]);
        }
        let run = |mut actions: Vec<Json>| {
            actions.extend([
                json!({"op":"wait_frames","frames":180}),
                json!({"op":"get_quest","quest":"TrainingHandtoHand","fields":["stage"],"label":"result"}),
            ]);
            let input = runner::parse_input_value(&json!({
                "format":runner::ACTIONS_FORMAT,"new_game":true,
                "given":[{"kind":"actor_value","of":"player","av":"HandToHand","value":75},
                         {"kind":"global","name":"GameHour","value":12}],
                "actions":actions
            })).unwrap();
            let t = runner::run(&data, &forms, &refs, &input).unwrap();
            clean(&t);
            t["observations"].as_array().unwrap().last().unwrap()["stage"].clone()
        };
        // The trainer initiates the result greeting after the challenge.
        assert_eq!(run(actions.clone()), 20);
        actions.push(json!({"op":"hit","attacker":"player","target":"0x0003628B","damage":80}));
        actions.push(json!({"op":"wait_frames","frames":90}));
        assert_eq!(run(actions), 100);
    }


    #[test]
    fn headless_rest_expires_native_and_script_effects_once() {
        let f = fixture(0x5210, true, false);
        let t = play(&f, json!([cast(0),cast(2),{"op":"wait_hours","hours":1},{"op":"save_load"}]));
        clean(&t);
        assert!(native(&t)["active_summon"].is_null());
        assert!(native(&t)["active_effects"].as_array().is_none_or(Vec::is_empty));
        let events = t["events"].as_array().unwrap();
        assert_eq!(events.iter().filter(|e| e["kind"] == "effect_finished").count(), 1);
        assert_eq!(events.iter().filter(|e| e["kind"] == "time_passed").count(), 1);
    }
    #[test]
    fn audit93b_installed_purchase() {
        let Some(root) = std::env::var_os("NVF_OBLIVION_DATA") else { return };
        let mut dir = Path::new(&root).to_path_buf();
        if dir.join("Data").is_dir() {
            dir.push("Data");
        }
        let plugins = vec![Plugin::open(dir.join("Oblivion.esm")).unwrap()];
        let catalog = OblivionMagicData::load_from_load_order(&LoadOrder::new(&plugins).unwrap()).unwrap();
        let (mut data, forms, refs) = build_from_plugins(true, plugins);
        data.headless_magic = Some(Arc::new(catalog));
        let run = |seller: &str, gold: i32| {
            let input = runner::parse_input_value(&json!({
                "format":runner::ACTIONS_FORMAT,"new_game":true,
                "given":[{"kind":"item_count","of":"player","item":"0x0000000F","count":gold},
                         {"kind":"global","name":"GameHour","value":12}],
                "actions":[
                    {"op":"move_player","to":seller},
                    {"op":"talk","actor":seller,"topic":"0x000000C8"},
                    {"op":"wait_talk","max_frames":6500},
                    {"op":"buy_spell","spell":"0x000AA062"},
                    {"op":"get_item_count","of":"player","item":"0x0000000F","label":"balance"}
                ]
            })).unwrap();
            runner::run(&data, &forms, &refs, &input).unwrap()
        };
        use fnv_game::oblivion_magic::purchase::{offers, purchase, Quote, Refusal};
        let magic = data.headless_magic.as_deref().unwrap();
        let player = FormId::PLAYER_REF;
        let seller = FormId(0x23506);
        let spell = FormId(0xaa062);
        let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
        g.new_game();
        let conversation = || fnv_game::dialogue::Conversation {
            actor: seller, through: None, line: None, choices: vec![], topic_list: true,
            lines: 1, then: None, ending: false,
        };
        g.dialogue = Some(conversation());
        let quote = Quote { seller, spell, cost: 1050, serial: g.dialogue_serial };
        assert_eq!(offers(&g, &g.world, seller, magic).iter().filter(|r| r.0 == spell).count(), 1);
        g.world.add_item(player, GOLD_001, 2100).unwrap();
        let start = g.world.item_count(player, GOLD_001).unwrap();
        let mut g = {
            let snap = g.snapshot();
            let world = World::restore(&forms, &refs, &snap.sim).unwrap();
            Game::restore(&data, world, GameConfig::default(), &snap).unwrap()
        };
        g.dialogue = Some(conversation());
        let quote = Quote { serial: g.dialogue_serial, ..quote };
        assert_eq!(purchase(&mut g, None, magic, quote).unwrap().after, start - 1050);
        assert_eq!(purchase(&mut g, None, magic, quote).unwrap_err(), Refusal::Known);
        let snap = g.snapshot();
        let world = World::restore(&forms, &refs, &snap.sim).unwrap();
        let mut g = Game::restore(&data, world, GameConfig::default(), &snap).unwrap();
        assert_eq!(g.world.item_count(player, GOLD_001).unwrap(), start - 1050);
        assert!(g.player.oblivion.as_ref().unwrap().known_spells.contains(&spell));
        assert!(g.extra[&player].spells.contains(&spell));
        assert!(!g.effects.iter().any(|e| e.source == spell));
        g.call_function(&make_ctx(0x101D, Some(player)), &[ArgValue::Value(Value::Ref(spell.0))]);
        assert!(g.extra[&player].removed_spells.contains(&spell));
        assert!(!g.player.oblivion.as_ref().unwrap().known_spells.contains(&spell));
        assert!(!g.extra[&player].spells.contains(&spell));
        g.dialogue = Some(conversation());
        let quote = Quote { serial: g.dialogue_serial, ..quote };
        let left = start - 1050;
        g.world.inventory_mut(player).unwrap().set_live_count(GOLD_001, left - 1);
        assert_eq!(purchase(&mut g, None, magic, quote).unwrap_err(), Refusal::Funds);
        assert_eq!(g.world.item_count(player, GOLD_001).unwrap(), left);
        assert!(g.extra[&player].removed_spells.contains(&spell));
        g.world.inventory_mut(player).unwrap().set_live_count(GOLD_001, 0);
        assert_eq!(purchase(&mut g, None, magic, Quote { serial: quote.serial + 1, ..quote }).unwrap_err(), Refusal::Changed);
        assert_eq!(purchase(&mut g, None, magic, Quote { cost: 1, ..quote }).unwrap_err(), Refusal::Changed);
        assert_eq!(purchase(&mut g, None, magic, quote).unwrap().after, left - 1050);
        assert!(!g.extra[&player].removed_spells.contains(&spell));
        assert_eq!(g.player.oblivion.as_ref().unwrap().known_spells.iter().filter(|&&s| s == spell).count(), 1);
        assert_eq!(g.extra[&player].spells.iter().filter(|&&s| s == spell).count(), 1);
        for seller in ["0x00023506", "0x00034EBF"] {
            let t = run(seller, 1050);
            clean(&t);
            let obs = t["observations"].as_array().unwrap();
            let receipt = obs.iter().find(|o| o["label"] == "buy_spell").unwrap();
            assert_eq!(receipt["cost"], 1050);
            assert_eq!(receipt["applies_now"], false);
            assert_eq!(obs.last().unwrap()["count"], 0);
        }
        for (seller, gold) in [("0x00023506", 1049), ("0x00034EAE", 1050)] {
            let t = run(seller, gold);
            assert!(t["steps"][1]["error"].is_null(), "{}", t["steps"][1]);
            assert!(t["steps"][3]["error"].is_string());
            assert_eq!(t["observations"].as_array().unwrap().last().unwrap()["count"], gold);
        }
        // A paid spell must survive a save and remain inert until a real cast.
        let training = |cast: bool| {
            let mut actions = vec![];
            for (actor, topic) in [(0x23506, 0xc8), (0x3626a, 0x3c159), (0x5d52f, 0x3c159)] {
                actions.extend([
                    json!({"op":"move_player","to":FormId(actor).to_string()}),
                    json!({"op":"talk","actor":FormId(actor).to_string(),"topic":FormId(topic).to_string()}),
                    json!({"op":"dismiss_message_boxes","max":8,"wait_frames":4}),
                    json!({"op":"wait_talk","max_frames":6500}),
                ]);
                if actor == 0x23506 {
                    actions.push(json!({"op":"buy_spell","spell":"0x000AA062"}));
                }
                actions.push(json!({"op":"end_talk"}));
                if actor == 0x23506 {
                    actions.push(json!({"op":"save_load"}));
                }
            }
            actions.push(json!({"op":"get_quest","quest":"TrainingConjuration","fields":["stage"],"label":"task"}));
            if cast {
                actions.push(json!({"op":"cast_spell","spell":"0x000AA062"}));
            }
            actions.extend([
                json!({"op":"wait_frames","frames":60}),
                json!({"op":"talk","actor":"0x0005D52F","topic":"0x0003C159"}),
                json!({"op":"dismiss_message_boxes","max":8,"wait_frames":4}),
                json!({"op":"wait_frames","frames":90}),
                json!({"op":"get_quest","quest":"TrainingConjuration","fields":["stage"],"label":"result"}),
            ]);
            let input = runner::parse_input_value(&json!({
                "format":runner::ACTIONS_FORMAT,"new_game":true,
                "given":[{"kind":"item_count","of":"player","item":"0x0000000F","count":1050},
                         {"kind":"global","name":"GameHour","value":12},
                         {"kind":"actor_value","of":"player","av":"Conjuration","value":75},
                         {"kind":"actor_value","of":"player","av":"Magicka","value":250}],
                "actions":actions
            })).unwrap();
            let t = runner::run(&data, &forms, &refs, &input).unwrap();
            clean(&t);
            let rows = t["observations"].as_array().unwrap();
            assert_eq!(rows.iter().find(|o| o["label"] == "task").unwrap()["stage"], 20);
            assert_eq!(rows.last().unwrap()["stage"], if cast { 100 } else { 20 });
        };
        training(false);
        training(true);
    }

    #[test]
    fn paid_summon_replace_pause_restore_expire_and_dispel() {
        for b in [0x3310u32, 0x4511] {
            let f = fixture(b, true, false);
            let idle = play(&f, json!([]));
            let t = play(
                &f,
                json!([cast(0),{"op":"save_load"},{"op":"menu","menu":1008},{"op":"wait_frames","frames":20}]),
            );
            clean(&t);
            assert_eq!(
                native(&t)["active_summon"]["source_spell"],
                FormId(b).to_string(),
                "{:?}",
                native(&t)
            );
            assert_eq!(native(&t)["active_summon"]["creature_id"], FormId(b + 17).to_string());
            assert_eq!(native(&t)["active_summon"]["remaining_secs"], 3.75);
            assert_eq!(native(&t)["active_effects"][0]["remaining_secs"], 3.75);
            let paid = t["observations"][0]["magicka_cost"].as_f64().unwrap();
            assert!(paid > 0.0);
            assert_eq!(mana(&idle) - mana(&t), paid);
            let replaced = play(&f, json!([cast(0),cast(1),cast(1),{"op":"save_load"}]));
            clean(&replaced);
            assert_eq!(native(&replaced)["active_summon"]["source_spell"], FormId(b + 1).to_string());
            assert_eq!(native(&replaced)["active_effects"].as_array().unwrap().len(), 1);
            assert_eq!(mana(&idle) - mana(&replaced), paid * 3.0);
            for end in [
                json!({"op":"wait_frames","frames":15}),
                json!({"op":"call","line":"player.Dispel Sounding0","label":"clear"}),
            ] {
                let done = play(&f, json!([cast(0),{"op":"save_load"},end]));
                clean(&done);
                assert!(native(&done)["active_summon"].is_null(), "{:?}", native(&done));
                assert!(native(&done)["active_effects"].as_array().is_none_or(Vec::is_empty));
            }
        }
    }

    #[test]
    fn script_and_hit_listeners_run_once_through_save_load() {
        let f = fixture(0x5210, true, false);
        let t = play(&f, json!([cast(2),{"op":"save_load"},{"op":"wait_frames","frames":20}]));
        clean(&t);
        let events = t["events"].as_array().unwrap();
        // Effect start has no block_run trace. Observe the two scripts' own results.
        for stage in [17, 21] {
            assert_eq!(
                events
                    .iter()
                    .filter(|e| e["kind"] == "stage_set" && e["stage"] == stage)
                    .count(),
                1
            );
        }
        assert_eq!(events.iter().filter(|e| e["block"] == "onMagicEffectHit").count(), 1);
        assert_eq!(events.iter().find(|e| e["kind"] == "effect_finished").unwrap()["frame"], 16);
        assert!(!events.iter().any(|e| e["kind"] == "stage_ignored"));
        // The unrelated passive ability in the base spellbook also starts.
        let starts: Vec<_> = events.iter().filter(|e| e["kind"] == "effect_started").collect();
        assert_eq!(starts.len(), 2, "{events:?}");
        assert_eq!(starts.iter().filter(|e| e["source"] == FormId(0x5219).to_string()).count(), 1);
        let scripted = starts.iter().find(|e| e["source"] == FormId(0x5212).to_string()).unwrap();
        assert_eq!(
            events
                .iter()
                .filter(|e| e["kind"] == "effect_finished" && e["id"] == scripted["id"])
                .count(),
            1
        );
    }

    #[test]
    fn preflight_rejects_before_any_payment_or_effect() {
        for known in [false, true] {
            let f = fixture(0x6901, known, true);
            let idle = play(&f, json!([]));
            let err = play(
                &f,
                json!([cast(if known{1}else{0}),cast(3),cast(4),cast(5),cast(6),cast(8),cast(9),
                {"op":"cast_spell","spell":"Missing"},{"op":"cast_spell","spell":"Sounding0","target":"player"}]),
            );
            for s in err["steps"].as_array().unwrap() {
                assert!(s["error"].is_string(), "{s}");
            }
            assert_eq!(mana(&idle), mana(&err));
            assert_eq!(native(&idle), native(&err));
            if known {
                let t = play(&f, json!([cast(0)]));
                clean(&t);
                let old = play(&fixture(0x6901, true, false), json!([cast(0)]));
                clean(&old);
                assert!(mana(&t) < mana(&old));
            }
        }
    }

    #[test]
    fn aimed_spell_requires_geometry_and_never_falls_back_to_self() {
        let f = fixture(0x5400, true, false);
        let before = play(&f, json!([]));
        let t = play(&f, json!([{"op":"cast_spell","spell":"Sounding5","target":"0x5416"}]));
        assert_eq!(t["steps"][0]["error"], "aimed spell geometry unavailable");
        assert_eq!(mana(&before), mana(&t));
        assert!(native(&t)["active_summon"].is_null());
    }

    #[test]
    fn power_cooldown_and_missing_records_are_transactional() {
        let b = 0x7400;
        let mut f = fixture(b, true, false);
        let t = play(&f, json!([cast(7),{"op":"save_load"},cast(7)]));
        assert!(t["steps"][0]["error"].is_null(), "{:?}", t["steps"]);
        assert_eq!(t["steps"][2]["error"], "power on cooldown");
        assert_eq!(t["observations"][0]["magicka_cost"], 0.0);
        let idle = play(&f, json!([]));
        for id in [b + 17, b + 18, b] {
            f.0.form_flags.insert(FormId(id), fnv_esm::raw::record_flags::DELETED);
            let denied = play(&f, json!([cast(0)]));
            assert!(denied["steps"][0]["error"].is_string());
            assert_eq!(mana(&idle), mana(&denied));
            assert_eq!(native(&idle), native(&denied));
            f.0.form_flags.remove(&FormId(id));
        }
        let menu = play(&f, json!([{"op":"menu","menu":1008},cast(0)]));
        assert_eq!(menu["steps"][1]["error"], "player cannot cast now");
        assert_eq!(mana(&idle), mana(&menu));
    }
    #[test]
    fn equip104_sibling_orders_refuse_inventory_actions() {
        for names in [
            &["FalloutNV.esm"][..],
            &["Fallout3.esm"][..],
            &["FalloutNV.esm", "Fallout3.esm", "TaleOfTwoWastelands.esm"][..],
        ] {
            let mut plugins = Vec::new();
            for (idx, name) in names.iter().enumerate() {
                let mut bytes = tes4_header_with_masters(false, 5, &names[..idx]);
                if idx == 0 {
                    bytes.extend(player_groups(false).concat());
                }
                plugins.push(Plugin::parse(&bytes, (*name).into()).unwrap());
            }
            let f = build_from_plugins(false, plugins);
            let t = play(&f, json!([
                {"op":"equip_item","item":"Vest"},
                {"op":"unequip_item","item":"Vest"},
                {"op":"sneak_activate","target":"player"},
                {"op":"pickpocket_item","item":"Vest","count":1}
            ]));
            for i in [2, 3] {
                assert_eq!(t["steps"][i]["error"], "pickpocket input requires standalone TES4");
            }
            assert_eq!(t["steps"][0]["error"], "equip_item requires live inventory input");
            assert_eq!(t["steps"][1]["error"], "unequip_item requires TES4 headless inventory input");
            assert!(!t["events"].as_array().unwrap().iter().any(|e| e["kind"] == "item_equipped"));
        }
    }

    #[test]
    fn sibling_orders_keep_the_live_only_cast_route() {
        for names in [
            &["FalloutNV.esm"][..],
            &["Fallout3.esm"][..],
            &["FalloutNV.esm", "Fallout3.esm", "TaleOfTwoWastelands.esm"][..],
        ] {
            let mut plugins = Vec::new();
            for (idx, name) in names.iter().enumerate() {
                let mut bytes = tes4_header_with_masters(false, 5, &names[..idx]);
                if idx == 0 {
                    bytes.extend(player_groups(false).concat());
                }
                plugins.push(Plugin::parse(&bytes, (*name).into()).unwrap());
            }
            let mut f = build_from_plugins(false, plugins);
            f.0.headless_magic = Some(Arc::new(OblivionMagicData::default()));
            let t = play(&f, json!([cast(0), {"op":"cast_spell","spell":"Trial","target":"Surface"}]));
            assert_eq!(t["steps"][1]["error"], "spells require live cast_spell input");
            assert_eq!(t["steps"][0]["error"], "spells require live cast_spell input");
        }
    }
}

mod empty_shader {
    use super::*;
    use fnv_game::{
        game::{event, InstKey, RunCtx},
        trace::EventKind,
    };
    fn command(code: u16, data: &[u8]) -> Vec<u8> {
        [code.to_le_bytes().as_slice(), &(data.len() as u16).to_le_bytes(), data].concat()
    }
    fn assign(index: u8, expr: &[u8]) -> Vec<u8> {
        command(21, &[&[b'f', index, 0][..], &(expr.len() as u16).to_le_bytes(), expr].concat())
    }
    fn play(slot: u8, timed: bool) -> Vec<u8> {
        let mut args = vec![if timed { 2 } else { 1 }, 0, b'r', slot, 0];
        if timed {
            args.extend(b"n\x03\0\0\0");
        }
        [vec![28, 0, 1, 0], command(0x1123, &args)].concat()
    }
    fn unit(id: u32, shader: u32, calls: &[u8], tes4: bool, quest: bool) -> Vec<u8> {
        let body = [
            assign(2, b" f\x02\0 1 +"),
            calls.to_vec(),
            assign(3, b" f\x03\0 1 +"),
            command(17, &[]),
        ]
        .concat();
        let begin = command(16, &[&[0, 0][..], &(body.len() as u32).to_le_bytes()].concat());
        let code = [command(29, &[]), begin, body].concat();
        let kind = u32::from(quest) | (u32::from(!tes4) << 16);
        let header: Vec<_> = [0, 3, code.len() as u32, 3, kind].into_iter().flat_map(u32::to_le_bytes).collect();
        let mut data = [sub(b"EDID", b"GlowTrial\0"), sub(b"SCHR", &header), sub(b"SCDA", &code)].concat();
        for (i, n) in ["receiver", "before", "after"].iter().enumerate() {
            let mut local = [0; 24];
            local[0] = i as u8 + 1;
            data.extend(sub(b"SLSD", &local));
            data.extend(sub(b"SCVR", format!("{n}\0").as_bytes()));
        }
        data.extend(sub(b"SCRV", &1u32.to_le_bytes()));
        data.extend(sub(b"SCRO", &shader.to_le_bytes()));
        data.extend(sub(b"SCRO", &FormId::PLAYER_REF.0.to_le_bytes()));
        grup_top(b"SCPT", &rec(b"SCPT", id, 0, &data, tes4), tes4)
    }
    #[derive(Clone, Copy)]
    enum Winner {
        Original,
        Redirect,
        Delete,
        Absent,
    }
    fn scene(b: u32, calls: &[u8], winner: Winner, order: &[&str]) -> (GameData, FormStore, RefTable) {
        let tes4 = order.is_empty();
        let name = order.first().copied().unwrap_or("Light.esm");
        let mut raw = tes4_header_with_masters(tes4, 12, &[]);
        raw.extend(player_groups(tes4).concat());
        raw.extend(unit(b, b + 1, calls, tes4, false));
        let effect = |id, flags| {
            grup_top(
                b"EFSH",
                &rec(b"EFSH", id, flags, &sub(b"EDID", format!("Tint{id}\0").as_bytes()), tes4),
                tes4,
            )
        };
        if !matches!(winner, Winner::Absent) {
            raw.extend(effect(b + 1, 0));
        }
        let text = if b % 2 == 0 { b"Lamp\0".as_slice() } else { b"Lampe\0" };
        let container = [sub(b"FULL", text), sub(b"SCRI", &b.to_le_bytes()), sub(b"DATA", &[0; 5])].concat();
        raw.extend(grup_top(b"CONT", &rec(b"CONT", b + 2, 0, &container, tes4), tes4));
        let contents = [sub(b"NAME", &(b + 2).to_le_bytes()), sub(b"DATA", &[0; 24])].concat();
        let child = rec(b"REFR", b + 3, 1024, &contents, tes4);
        let room = [
            rec(b"CELL", b + 4, 0, &sub(b"DATA", &[1]), tes4),
            grup_children(b + 4, 6, &grup_children(b + 4, 8, &child, tes4), tes4),
        ]
        .concat();
        raw.extend(grup_top(b"CELL", &room, tes4));
        let mut plugins = vec![Plugin::parse(&raw, name.into()).unwrap()];
        for (i, addon) in order.iter().enumerate().skip(1) {
            plugins.push(Plugin::parse(&tes4_header_with_masters(false, 0, &order[..i]), (*addon).into()).unwrap());
        }
        if matches!(winner, Winner::Redirect | Winner::Delete) {
            let mut patch = tes4_header_with_masters(true, 2, &[name]);
            if matches!(winner, Winner::Redirect) {
                let replacement = (1 << 24) + b + 5;
                patch.extend(effect(replacement, 0));
                patch.extend(unit(b, replacement, calls, true, false));
            } else {
                patch.extend(effect(b + 1, fnv_esm::raw::record_flags::DELETED));
            }
            plugins.push(Plugin::parse(&patch, "LightChange.esp".into()).unwrap());
        }
        build_from_plugins(tes4, plugins)
    }
    fn failures(g: &Game<'_>) -> Vec<String> {
        g.events
            .iter()
            .filter_map(|e| match &e.kind {
                EventKind::CallFailed { opcode, .. } => Some(opcode.clone()),
                EventKind::ScriptError { error, .. } => panic!("{error}"),
                _ => None,
            })
            .collect()
    }
    fn run(f: &(GameData, FormStore, RefTable), b: u32, value: Option<Value>, error: bool) {
        let (data, forms, refs) = f;
        let r = FormId(b + 3);
        let key = InstKey::Ref { reference: r };
        let mut game = Game::new(data, World::new(forms, refs, SimConfig::default()), GameConfig::default());
        if let Some(v) = value {
            game.store(key, Some(FormId(b)), 1, v, "fixture", false);
        }
        let check = |g: &mut Game<'_>, n: f64| {
            let rng = g.rng.get_word_pos();
            let generation = g.script_looks.generation;
            assert!(g.ref_event(r, event::GAME_MODE, None, None));
            assert_eq!(g.var(key, 2).num(), n);
            assert_eq!(g.var(key, 3).num(), n);
            assert_eq!(g.rng.get_word_pos(), rng);
            assert_eq!(generation, g.script_looks.generation);
            assert!(g.script_looks.shaders.is_empty());
            assert_eq!(failures(g), if error { vec!["0x1123"] } else { vec![] });
        };
        check(&mut game, 1.);
        let save = game.snapshot();
        let mut cold = Game::restore(data, World::restore(forms, refs, &save.sim).unwrap(), GameConfig::default(), &save).unwrap();
        check(&mut cold, 2.);
    }
    #[test]
    fn zero_receivers_continue_without_visuals_or_diagnostic() {
        for (b, timed) in [(0x7100, false), (0x7201, true)] {
            let f = scene(b, &play(2, timed), Winner::Original, &[]);
            run(&f, b, None, false);
            run(&f, b, Some(Value::NONE), false);
            run(&f, b, Some(Value::Num(-1.5)), true);
            let clear = [assign(1, b" X\xce\x10\0\0"), assign(1, b" 0"), play(2, timed)].concat();
            run(&scene(b, &clear, Winner::Original, &[]), b, None, false);
        }
    }
    #[test]
    fn bound_shader_and_winning_script_are_applied_once() {
        let b = 0x7300;
        let calls = [assign(1, b" X\xce\x10\0\0"), play(2, true)].concat();
        for (winner, expected) in [(Winner::Original, b + 1), (Winner::Redirect, (1 << 24) + b + 5)] {
            let (data, forms, refs) = scene(b, &calls, winner, &[]);
            let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
            let r = FormId(b + 3);
            assert!(g.ref_event(r, event::GAME_MODE, None, None));
            assert!(failures(&g).is_empty());
            assert_eq!(g.script_looks.generation, 1);
            let [row] = g.script_looks.shaders.as_slice() else {
                panic!("one shader expected")
            };
            assert_eq!((row.on, row.shader, row.duration), (r, FormId(expected), Some(3.0)));
        }
    }
    #[test]
    fn invalid_inputs_and_later_errors_remain_visible() {
        let b = 0x7400;
        for winner in [Winner::Delete, Winner::Absent] {
            run(&scene(b, &play(2, false), winner, &[]), b, None, true);
        }
        let calls = [play(2, false), play(3, false), play(3, false)].concat();
        run(&scene(b, &calls, Winner::Original, &[]), b, None, true);
        let stop = [vec![28, 0, 1, 0], command(0x1125, b"\x01\0r\x02\0")].concat();
        let (data, forms, refs) = scene(b, &stop, Winner::Original, &[]);
        let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
        assert!(g.ref_event(FormId(b + 3), event::GAME_MODE, None, None));
        assert_eq!(failures(&g), ["0x1125"]);
    }
    #[test]
    fn only_matching_placed_object_instances_are_eligible() {
        let b = 0x7500;
        let (data, forms, refs) = scene(b, &play(2, false), Winner::Original, &[]);
        let owner = FormId(b + 3);
        let key = InstKey::Ref { reference: owner };
        for (k, r, deleted) in [
            (key, None, false),
            (key, Some(FormId::PLAYER_REF), false),
            (key, Some(owner), true),
            (InstKey::Quest { quest: FormId(b + 6) }, Some(owner), false),
            (InstKey::Effect { id: 1 }, Some(owner), false),
            (InstKey::Ref { reference: FormId(b + 7) }, Some(FormId(b + 7)), false),
        ] {
            let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
            if deleted {
                g.world.set_deleted(owner, true).unwrap();
            }
            assert!(g.run_event(
                k,
                FormId(b),
                event::GAME_MODE,
                None,
                RunCtx {
                    self_ref: r,
                    ..Default::default()
                }
            ));
            assert_eq!(failures(&g), ["0x1123"]);
        }
        let (data, forms, refs) = build_single(true, &[]);
        let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
        assert!(!g.ref_event(owner, event::GAME_MODE, None, None));
        assert!(failures(&g).is_empty());
    }
    #[test]
    fn quest_and_fallout_keep_the_original_diagnostic() {
        let b = 0x7600u32;
        let body = [
            sub(b"EDID", b"RemoteLight\0"),
            sub(b"SCRI", &b.to_le_bytes()),
            sub(b"DATA", &[1, 20]),
        ]
        .concat();
        let (data, forms, refs) = build_single(
            true,
            &[
                unit(b, b + 1, &play(2, false), true, true),
                grup_top(b"EFSH", &rec(b"EFSH", b + 1, 0, &sub(b"EDID", b"Shade\0"), true), true),
                grup_top(b"QUST", &rec(b"QUST", b + 6, 0, &body, true), true),
            ],
        );
        let mut game = Game::new(
            &data,
            World::new(&forms, &refs, SimConfig::default()),
            GameConfig {
                frame_seconds: 5.,
                ..Default::default()
            },
        );
        game.new_game();
        game.tick();
        assert_eq!(failures(&game), ["0x1123"]);
        for order in [
            &["FalloutNV.esm"][..],
            &["Fallout3.esm"][..],
            &["FalloutNV.esm", "Fallout3.esm", "TaleOfTwoWastelands.esm"][..],
        ] {
            run(&scene(b, &play(2, false), Winner::Original, order), b, None, true);
        }
    }

    #[test]
    fn console_empty_local_and_implicit_object_receiver_keep_their_paths() {
        let b = 0x7700;
        let calls = command(0x1123, b"\x01\0r\x02\0");
        let (data, forms, refs) = scene(b, &calls, Winner::Original, &[]);
        let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
        let r = FormId(b + 3);
        let ctx = RunCtx { self_ref: Some(r), ..Default::default() };
        g.run_console_line("ref unusedReceiver", ctx).unwrap();
        g.run_console_line(&format!("unusedReceiver.PlayMagicShaderVisuals Tint{}", b + 1), ctx).unwrap();
        assert_eq!(failures(&g), ["0x1123"]);
        assert!(g.script_looks.shaders.is_empty());
        assert!(g.ref_event(r, event::GAME_MODE, None, None));
        let [row] = g.script_looks.shaders.as_slice() else { panic!("implicit receiver did not play once") };
        assert_eq!((row.on, row.shader), (r, FormId(b + 1)));
    }
}

mod headless_rest {
    use super::*;
    use fnv_game::runner;
    use serde_json::{json, Value as Json};

    pub(super) fn calendar(tes4: bool) -> Vec<u8> {
        let mut records = vec![];
        for (i, (name, value)) in [
            ("GameYear", 1f32),
            ("GameMonth", 11.),
            ("GameDay", 31.),
            ("GameHour", 23.5),
            ("GameDaysPassed", 10.25),
            ("TimeScale", 30.),
        ]
        .into_iter()
        .enumerate()
        {
            let body = [
                sub(b"EDID", format!("{name}\0").as_bytes()),
                sub(b"FNAM", b"f"),
                sub(b"FLTV", &value.to_le_bytes()),
            ]
            .concat();
            records.extend(rec(b"GLOB", 0x8810 + i as u32, 0, &body, tes4));
        }
        grup_top(b"GLOB", &records, tes4)
    }
    fn bed(b: u32, sleep: bool, owner: Option<u32>) -> Vec<u8> {
        let mask = if sleep { 0x80000001u32 } else { 0x40000001 };
        let name = if b % 2 == 0 { b"Bed\0".as_slice() } else { b"Lit\0" };
        let body = [sub(b"FULL", name), sub(b"MNAM", &mask.to_le_bytes())].concat();
        let mut pos = sub(b"NAME", &b.to_le_bytes());
        if let Some(id) = owner {
            pos.extend(sub(b"XOWN", &id.to_le_bytes()));
        }
        pos.extend(sub(b"DATA", &[0; 24]));
        let cell = b + 2;
        let child = grup_children(cell, 8, &rec(b"REFR", b + 1, 0, &pos, true), true);
        let room = [
            rec(b"CELL", cell, 0, &sub(b"DATA", &[1]), true),
            grup_children(cell, 6, &child, true),
        ]
        .concat();
        [
            grup_top(b"FURN", &rec(b"FURN", b, 0, &body, true), true),
            grup_top(b"CELL", &room, true),
        ]
        .concat()
    }
    fn place(b: u32) -> Json {
        json!({"kind":"place","ref":"player","cell":FormId(b+2).to_string(),"pos":[0,0,0]})
    }
    fn activate(b: u32) -> Json {
        json!({"op":"player_activate","target":FormId(b+1).to_string()})
    }
    fn play(f: &(GameData, FormStore, RefTable), given: Json, actions: Json) -> Json {
        let input = runner::parse_input_value(&json!({"format":runner::ACTIONS_FORMAT,"given":given,"actions":actions})).unwrap();
        let t = runner::run(&f.0, &f.1, &f.2, &input).unwrap();
        assert_eq!(t["given_errors"], json!([]));
        t
    }
    fn passed(t: &Json) -> Vec<&Json> {
        t["events"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["kind"] == "time_passed")
            .collect()
    }
    #[test]
    fn accepted_wait_uses_hourly_clock_and_rolls_the_year() {
        let f = build_single(true, &[calendar(true)]);
        let t = play(&f, json!([]), json!([{"op":"wait_hours","hours":2}]));
        assert!(t["steps"][0]["error"].is_null(), "{t}");
        let hours = passed(&t);
        assert_eq!(hours.len(), 2);
        assert!(hours.iter().all(|e| e["sleeping"] == false && e["seconds"] == 120.));
        let end = &t["observations"][0]["after"];
        assert_eq!(end["hour"], 1.5);
        assert_eq!(end["day"], 1.);
        assert_eq!(end["month"], 0.);
        assert_eq!(end["year"], 2.);
    }
    #[test]
    fn accepted_bed_sleeps_and_closes_once() {
        for b in [0x6200u32, 0x6701] {
            let f = build_single(true, &[calendar(true), bed(b, true, None)]);
            let t = play(&f, json!([place(b)]), json!([activate(b),{"op":"confirm_sleep","hours":2}]));
            assert!(t["steps"][1]["error"].is_null(), "{:?}", t["steps"]);
            assert_eq!(passed(&t).len(), 2);
            assert!(passed(&t).iter().all(|e| e["sleeping"] == true));
            for kind in ["menu_opened", "menu_closed"] {
                assert_eq!(
                    t["events"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .filter(|e| e["kind"] == kind && e["menu"] == 1012)
                        .count(),
                    1
                );
            }
        }
    }
    #[test]
    fn wait_bounds_and_cold_calendar() {
        let f = build_single(true, &[calendar(true)]);
        let day = json!({"op":"wait_hours","hours":24});
        let t = play(&f, json!([]), json!(vec![day.clone(); 8]));
        assert_eq!(passed(&t).len(), 192);
        assert!(t["steps"][7]["frame"].as_u64().unwrap() < 10000);
        let one = play(&f, json!([]), json!([day]));
        let half = json!({"op":"wait_hours","hours":12});
        let split = play(&f, json!([]), json!([half,{"op":"save_load"},half]));
        assert!(split["steps"][1]["error"].is_null());
        assert_eq!(passed(&split).len(), 24);
        assert_eq!(one["observations"][0]["after"], split["observations"][1]["after"]);
        assert_eq!(t["observations"][7]["after"]["day"], 8.);
        let refused = play(
            &f,
            json!([]),
            json!([{"op":"wait_hours","hours":0},{"op":"wait_hours","hours":25},{"op":"menu","menu":1008},day]),
        );
        for i in [0, 1, 3] {
            assert!(refused["steps"][i]["error"].is_string());
        }
        assert!(passed(&refused).is_empty());
        let missing = play(&build_single(true, &[]), json!([]), json!([day]));
        assert!(missing["steps"][0]["error"].is_string());
        assert!(passed(&missing).is_empty());
    }
    #[test]
    fn bed_permission_is_adjacent_and_consumed_on_failure() {
        let b = 0x6210;
        let f = build_single(true, &[calendar(true), bed(b, true, None)]);
        let confirm = json!({"op":"confirm_sleep"});
        let t = play(
            &f,
            json!([place(b)]),
            json!([confirm,activate(b),{"op":"wait_frames","frames":1},confirm,activate(b),{"op":"confirm_sleep","hours":0},confirm,{"op":"wait_hours","hours":1}]),
        );
        for i in [0, 3, 5, 6] {
            assert!(t["steps"][i]["error"].is_string());
        }
        assert_eq!(passed(&t).len(), 1);
        assert_eq!(passed(&t)[0]["sleeping"], false);
        for (sleep, owner, distance) in [(false, None, 0), (true, Some(0x9371), 0), (true, None, 600)] {
            let f = build_single(true, &[calendar(true), bed(b, sleep, owner)]);
            let mut p = place(b);
            p["pos"][0] = json!(distance);
            let t = play(&f, json!([p]), json!([activate(b), confirm]));
            assert!(passed(&t).is_empty(), "{sleep} {owner:?} {distance}");
        }
    }
    #[test]
    fn load_order_and_winning_chair_override() {
        let b = 0x6521;
        let mut master = tes4_header_with_masters(true, 16, &[]);
        master.extend(player_groups(true).concat());
        master.extend(calendar(true));
        let mut source = tes4_header_with_masters(true, 3, &["Oblivion.esm"]);
        source.extend(bed(0x01000000 + b, true, None));
        let mut patch = tes4_header_with_masters(true, 1, &["Oblivion.esm", "Source.esp"]);
        patch.extend(grup_top(
            b"FURN",
            &rec(b"FURN", 0x01000000 + b, 0, &sub(b"MNAM", &0x40000001u32.to_le_bytes()), true),
            true,
        ));
        for changed in [false, true] {
            let mut order = vec![
                Plugin::parse(&master, "Oblivion.esm".into()).unwrap(),
                Plugin::parse(&tes4_header_with_masters(true, 0, &[]), "Gap.esp".into()).unwrap(),
                Plugin::parse(&source, "Source.esp".into()).unwrap(),
            ];
            if changed {
                order.push(Plugin::parse(&patch, "Chair.esp".into()).unwrap());
            }
            let id = 0x02000000 + b;
            let t = play(
                &build_from_plugins(true, order),
                json!([place(id)]),
                json!([activate(id),{"op":"confirm_sleep"}]),
            );
            assert_eq!(passed(&t).len(), usize::from(!changed), "{:?}", t["steps"]);
        }
    }
    #[test]
    fn sleep_observer_wakes_before_second_hour() {
        let b = 0x6200;
        let code = [29, 0, 0, 0, 16, 0, 6, 0, 1, 0, 4, 0, 0, 0, 0xae, 0x10, 0, 0, 17, 0, 0, 0];
        let script = grup_top(b"SCPT", &scpt_rec(b + 3, "WakeObserver", &code, &[], 1, true), true);
        let data = [
            sub(b"EDID", b"Observer\0"),
            sub(b"SCRI", &(b + 3).to_le_bytes()),
            sub(b"DATA", &[1, 20]),
        ]
        .concat();
        let quest = grup_top(b"QUST", &rec(b"QUST", b + 4, 0, &data, true), true);
        let f = build_single(true, &[calendar(true), bed(b, true, None), script, quest]);
        let t = play(&f, json!([place(b)]), json!([activate(b),{"op":"confirm_sleep","hours":3}]));
        assert_eq!(t["observations"][0]["reason"], "wake", "{:?}", t["observations"]);
        assert_eq!(passed(&t).len(), 1);
    }
    #[test]
    fn sibling_games_keep_rest_live_only() {
        for names in [
            &["FalloutNV.esm"][..],
            &["Fallout3.esm"][..],
            &["FalloutNV.esm", "Fallout3.esm", "TaleOfTwoWastelands.esm"][..],
        ] {
            let mut order = vec![];
            for (i, name) in names.iter().enumerate() {
                let mut raw = tes4_header_with_masters(false, 10, &names[..i]);
                if i == 0 {
                    raw.extend(player_groups(false).concat());
                    raw.extend(calendar(false));
                }
                order.push(Plugin::parse(&raw, (*name).into()).unwrap());
            }
            let f = build_from_plugins(false, order);
            let t = play(
                &f,
                json!([]),
                json!([{"op":"wait_hours","hours":1},{"op":"confirm_sleep","hours":1}]),
            );
            assert!(t["steps"].as_array().unwrap().iter().all(|s| s["error"].is_string()));
            assert!(passed(&t).is_empty());
        }
    }

    #[test]
    fn forced_sleep_restarts_are_bounded_and_menu_replacement_stops_rest() {
        let b = 0x6200;
        for (op, value, reason, hours) in [
            (0x10bdu16, 0u8, "cancelled", 1),
            (0x10bd, 1, "limit", 24),
            (0x1279, 1, "menu_requested", 1),
        ] {
            // MenuMode 1012, one integer operand. No action on ordinary GameMode.
            let mut code = vec![29, 0, 0, 0, 16, 0, 13, 0, 1, 0, 11, 0, 0, 0, 1, 0, b'n', 0xf4, 3, 0, 0];
            code.extend(op.to_le_bytes());
            code.extend([7, 0, 1, 0, b'n', value, 0, 0, 0, 17, 0, 0, 0]);
            let script = grup_top(b"SCPT", &scpt_rec(b + 3, "RestObserver", &code, &[], 1, true), true);
            let data = [
                sub(b"EDID", b"HourObserver\0"),
                sub(b"SCRI", &(b + 3).to_le_bytes()),
                sub(b"DATA", &[1, 20]),
            ]
            .concat();
            let quest = grup_top(b"QUST", &rec(b"QUST", b + 4, 0, &data, true), true);
            let f = build_single(true, &[calendar(true), bed(b, true, None), script, quest]);
            let t = play(&f, json!([place(b)]), json!([activate(b),{"op":"confirm_sleep","hours":3}]));
            assert_eq!(t["observations"][0]["reason"], reason, "{:?}", t["observations"]);
            assert_eq!(passed(&t).len(), hours);
            assert_eq!(
                t["events"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|e| e["kind"] == "menu_closed" && e["menu"] == 1012)
                    .count(),
                1
            );
        }
    }
    #[test]
    fn ordinary_frame_time_and_live_inputs_stay_separate() {
        for action in [json!({"op":"confirm_sleep"}), json!({"op":"wait_hours","hours":1})] {
            assert!(!runner::applies_now(&runner::parse_action_value(&action).unwrap()));
        }
        let t = play(
            &build_single(true, &[calendar(true)]),
            json!([]),
            json!([{"op":"advance_seconds","seconds":1.},{"op":"wait_hours","hours":1}]),
        );
        assert_eq!(t["steps"][1]["frame"], 60);
        assert_eq!(passed(&t).len(), 1);
    }
}
#[path = "oblivion_parity_271/book_av.rs"]
mod book_av;

#[path = "oblivion_parity_271/weapon_111.rs"]
mod weapon_111;

#[path = "oblivion_parity_271/null_109.rs"]
mod null_109;
#[path = "oblivion_parity_271/pocket.rs"]
mod pocket;

#[path = "oblivion_parity_271/moveto_onload_137.rs"]
mod moveto_onload_137;
#[path = "oblivion_parity_271/door_lock_key_123a.rs"]
mod door_lock_key_123a;
