//! #133: TES4 `GetScriptVariable` (`0x1035`) on an existing non-deleted scriptless reference
//! inside a `CTDA` condition returns `0.0` without emitting `CallFailed`.
//! Absent FormIDs, deleted refs (runtime or winning `DELETED` flag), invalid var-index args,
//! non-CTDA script VM calls, and non-TES4 (FNV/F3) games all remain unchanged / fail closed.
use crate::cond::{self, ParamTypes};
use crate::functions::Ctx;
use crate::game::{Game, GameConfig};
use crate::trace::EventKind;
use crate::GameData;
use fnv_esm::raw::record_flags;
use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_script::vm::{ArgValue, Value};
use fnv_script::FunctionTable;
use fnv_sim::{FormId, FormStore, RefTable, SimConfig, World};
use serde_json::{json, Value as Json};
use std::path::Path;

const OPCODE_GET_SCRIPT_VAR: u16 = 0x1035;
const FN_GET_SCRIPT_VAR: u32 = 0x0035;
const FLAG_INITIALLY_DISABLED: u32 = 0x0800;

fn sub(sig: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(6 + data.len());
    out.extend_from_slice(sig);
    out.extend_from_slice(&(data.len() as u16).to_le_bytes());
    out.extend_from_slice(data);
    out
}

fn z(s: &str) -> Vec<u8> {
    let mut v = s.as_bytes().to_vec();
    v.push(0);
    v
}

fn tes4_rec(sig: &[u8; 4], flags: u32, id: u32, subs: &[Vec<u8>]) -> Vec<u8> {
    let body: Vec<u8> = subs.iter().flatten().copied().collect();
    let mut out = Vec::with_capacity(20 + body.len());
    out.extend_from_slice(sig);
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&id.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&body);
    out
}

fn tes4_grup(label: &[u8; 4], gtype: u32, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(20 + body.len());
    out.extend_from_slice(b"GRUP");
    out.extend_from_slice(&((20 + body.len()) as u32).to_le_bytes());
    out.extend_from_slice(label);
    out.extend_from_slice(&gtype.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(body);
    out
}

fn tes4_cell_grup(cell_id: u32, cell_rec: &[u8], persistent_children: &[u8]) -> Vec<u8> {
    let children = tes4_grup(&cell_id.to_le_bytes(), 8, persistent_children);
    let children_wrap = tes4_grup(&cell_id.to_le_bytes(), 6, &children);
    let mut block = Vec::new();
    block.extend_from_slice(cell_rec);
    block.extend_from_slice(&children_wrap);
    let subblock = tes4_grup(&0u32.to_le_bytes(), 3, &block);
    let block_wrap = tes4_grup(&0u32.to_le_bytes(), 2, &subblock);
    tes4_grup(b"CELL", 0, &block_wrap)
}

fn tes4_header(masters: &[&str]) -> Vec<u8> {
    let mut hedr = Vec::new();
    hedr.extend_from_slice(&1.0f32.to_le_bytes());
    hedr.extend_from_slice(&0u32.to_le_bytes());
    hedr.extend_from_slice(&0x800u32.to_le_bytes());
    let mut subs = vec![sub(b"HEDR", &hedr)];
    for m in masters {
        subs.push(sub(b"MAST", &z(m)));
        subs.push(sub(b"DATA", &0u64.to_le_bytes()));
    }
    tes4_rec(b"TES4", 0, 0, &subs)
}

fn npc(id: u32, edid: &str, script: Option<u32>) -> Vec<u8> {
    let mut subs = vec![sub(b"EDID", &z(edid))];
    if let Some(s) = script {
        subs.push(sub(b"SCRI", &s.to_le_bytes()));
    }
    tes4_rec(b"NPC_", 0, id, &subs)
}

fn achr(id: u32, edid: &str, base: u32, flags: u32) -> Vec<u8> {
    let mut data = vec![0u8; 24];
    data[0..4].copy_from_slice(&0.0f32.to_le_bytes());
    let subs = vec![sub(b"EDID", &z(edid)), sub(b"NAME", &base.to_le_bytes()), sub(b"DATA", &data)];
    tes4_rec(b"ACHR", flags, id, &subs)
}

fn cell(id: u32, edid: &str) -> Vec<u8> {
    tes4_rec(b"CELL", 0, id, &[sub(b"EDID", &z(edid)), sub(b"DATA", &[1u8])])
}

fn scpt(id: u32, edid: &str, src: &str) -> Vec<u8> {
    let mut schr = vec![0u8; 20];
    schr[4..8].copy_from_slice(&1u32.to_le_bytes());
    tes4_rec(b"SCPT", 0, id, &[sub(b"EDID", &z(edid)), sub(b"SCHR", &schr), sub(b"SCTX", src.as_bytes())])
}

struct Built {
    data: GameData,
    forms: FormStore,
    refs: RefTable,
    types: ParamTypes,
}

fn build_tes4(plugins_raw: &[(&str, Vec<u8>)]) -> Built {
    let plugins: Vec<Plugin> = plugins_raw
        .iter()
        .map(|(name, bytes)| Plugin::parse(bytes, (*name).into()).unwrap())
        .collect();
    let lo = LoadOrder::new(&plugins).unwrap();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    let schema = Schema::load_dir(root.join("oblivion")).unwrap();
    let cat_path = root.join("script/functions.json");
    let catalogue: Json = serde_json::from_str(&std::fs::read_to_string(&cat_path).unwrap()).unwrap();
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let data = GameData::build(&lo, &schema, FunctionTable::load(&cat_path).unwrap(), &catalogue, &refs);
    assert!(data.is_oblivion());
    Built { data, forms, refs, types: ParamTypes::from_catalogue(&catalogue) }
}

fn ctda_get_script_var(types: &ParamTypes, target: FormId, var_idx: u32, want: f32) -> cond::Condition {
    let v = json!({
        "type": 0,
        "function": FN_GET_SCRIPT_VAR,
        "comparison_value_raw": want.to_bits(),
        "parameter1_raw": target.0,
        "parameter2_raw": var_idx,
    });
    cond::parse(&v, types, &|local| Some(local)).unwrap()
}

fn call_failed_count(g: &Game) -> usize {
    g.events.iter().filter(|e| matches!(e.kind, EventKind::CallFailed { .. })).count()
}

fn tes4_fixture(
    cell_id: u32,
    cell_edid: &str,
    live_base: u32,
    live_base_edid: &str,
    live_ref: u32,
    live_ref_edid: &str,
    disabled_ref: u32,
    deleted_ref: u32,
    scripted_base: u32,
    scripted_ref: u32,
    script_id: u32,
    with_override_script: bool,
) -> Built {
    let script_src = "scn TestVarScn\nshort a0\nshort a1\nshort a2\nshort a3\nshort flag4\n";
    let mut npcs = npc(live_base, live_base_edid, None);
    npcs.extend(npc(scripted_base, "ScriptedNpc", Some(script_id)));
    npcs.extend(npc(FormId::PLAYER_BASE.0, "Player", None));

    let mut kids = achr(live_ref, live_ref_edid, live_base, 0);
    kids.extend(achr(disabled_ref, "DisabledScriptlessRef", live_base, FLAG_INITIALLY_DISABLED));
    kids.extend(achr(deleted_ref, "DeletedScriptlessRef", live_base, 0));
    kids.extend(achr(scripted_ref, "ScriptedRef", scripted_base, 0));

    let mut base_bytes = tes4_header(&[]);
    base_bytes.extend(tes4_grup(b"SCPT", 0, &scpt(script_id, "TestVarScn", script_src)));
    base_bytes.extend(tes4_grup(b"NPC_", 0, &npcs));
    base_bytes.extend(tes4_cell_grup(cell_id, &cell(cell_id, cell_edid), &kids));

    let mut ovr_bytes = tes4_header(&["Base.esm"]);
    if with_override_script {
        ovr_bytes.extend(tes4_grup(b"NPC_", 0, &npc(live_base, live_base_edid, Some(script_id))));
    }
    // Winning DELETED record flag (0x20) on `deleted_ref`.
    ovr_bytes.extend(tes4_cell_grup(cell_id, &cell(cell_id, cell_edid), &achr(deleted_ref, "DeletedScriptlessRef", live_base, record_flags::DELETED)));

    build_tes4(&[("Base.esm", base_bytes), ("Override.esp", ovr_bytes)])
}

/// Controls 1, 5, 7: live/disabled scriptless ref in TES4 CTDA returns 0.0 with zero CallFailed;
/// non-CTDA script VM call still errors; invalid var-index arg errors ahead of fallback;
/// absent, runtime-deleted, and winning-DELETED refs all fail closed; SaveLoad is idempotent.
#[test]
fn tes4_ctda_scriptless_ref_and_fail_closed_controls() {
    let f = tes4_fixture(0x900, "TestCell", 0x910, "PlainNpc", 0x920, "PlainRef", 0x921, 0x922, 0x911, 0x923, 0x930, false);
    let mut g = Game::new(&f.data, World::new(&f.forms, &f.refs, SimConfig::default()), GameConfig::default());

    // 1a. Live existing scriptless ref in CTDA -> 0.0, zero CallFailed.
    let c_live = ctda_get_script_var(&f.types, FormId(0x920), 4, 1.0);
    assert_eq!(g.condition_value(&c_live, Some(FormId::PLAYER_REF), "PACK 0x00050967"), 0.0);
    assert_eq!(call_failed_count(&g), 0, "live scriptless ref in TES4 CTDA must not emit CallFailed");

    // 1b. Initially disabled scriptless ref in CTDA -> 0.0, zero CallFailed.
    let c_dis = ctda_get_script_var(&f.types, FormId(0x921), 4, 1.0);
    assert_eq!(g.condition_value(&c_dis, Some(FormId::PLAYER_REF), "PACK dis"), 0.0);
    assert_eq!(call_failed_count(&g), 0, "disabled scriptless ref in TES4 CTDA must not emit CallFailed");

    // 1c. Runtime disabled scriptless ref in CTDA -> 0.0, zero CallFailed.
    g.world.set_enabled(FormId(0x920), false).unwrap();
    assert_eq!(g.condition_value(&c_live, Some(FormId::PLAYER_REF), "PACK rt_dis"), 0.0);
    assert_eq!(call_failed_count(&g), 0, "runtime-disabled scriptless ref in TES4 CTDA must not emit CallFailed");
    g.world.set_enabled(FormId(0x920), true).unwrap();

    // 1d. Non-CTDA script VM call on the same existing scriptless ref -> MUST still emit CallFailed.
    let vm_ctx = Ctx { unit: "SCPT test".into(), opcode: OPCODE_GET_SCRIPT_VAR, on: None, self_ref: None, action_ref: None, quest: None, inst: None, in_condition: false };
    let vm_args = [ArgValue::Value(Value::Ref(0x920)), ArgValue::Int32(4)];
    assert_eq!(g.call_function(&vm_ctx, &vm_args).num(), 0.0);
    assert_eq!(call_failed_count(&g), 1, "non-CTDA VM call on scriptless ref must still emit CallFailed");
    let vm_err = match &g.events.last().unwrap().kind {
        EventKind::CallFailed { error, .. } => error.clone(),
        other => panic!("expected CallFailed, got {other:?}"),
    };
    assert!(vm_err.contains("runs no script"), "unexpected VM error: {vm_err}");

    // 1e. Invalid variable-index argument MUST still error ahead of fallback (even in TES4 CTDA).
    let before = call_failed_count(&g);
    let ctda_ctx = Ctx { in_condition: true, ..vm_ctx };
    let bad_args = [ArgValue::Value(Value::Ref(0x920))];
    assert_eq!(g.call_function(&ctda_ctx, &bad_args).num(), 0.0);
    assert_eq!(call_failed_count(&g), before + 1, "missing var index must error ahead of fallback");

    // 5a. Absent non-null FormID in TES4 CTDA -> MUST fail closed (emit CallFailed).
    let before = call_failed_count(&g);
    let c_abs = ctda_get_script_var(&f.types, FormId(0x999), 4, 1.0);
    assert_eq!(g.condition_value(&c_abs, Some(FormId::PLAYER_REF), "PACK absent"), 0.0);
    assert_eq!(call_failed_count(&g), before + 1, "absent ref in TES4 CTDA must fail closed with CallFailed");

    // 5b. Winning DELETED record flag (0x20) in TES4 CTDA -> MUST fail closed (emit CallFailed).
    let before = call_failed_count(&g);
    let c_del_rec = ctda_get_script_var(&f.types, FormId(0x922), 4, 1.0);
    assert_eq!(g.condition_value(&c_del_rec, Some(FormId::PLAYER_REF), "PACK del_rec"), 0.0);
    assert_eq!(call_failed_count(&g), before + 1, "winning DELETED ref in TES4 CTDA must fail closed with CallFailed");

    // 5c. Runtime-deleted ref in TES4 CTDA -> MUST fail closed (emit CallFailed).
    g.world.set_deleted(FormId(0x920), true).unwrap();
    let before = call_failed_count(&g);
    assert_eq!(g.condition_value(&c_live, Some(FormId::PLAYER_REF), "PACK rt_del"), 0.0);
    assert_eq!(call_failed_count(&g), before + 1, "runtime-deleted ref in TES4 CTDA must fail closed with CallFailed");
    g.world.set_deleted(FormId(0x920), false).unwrap();

    // 5d. Scripted ref with uninitialized var index -> 0.0, zero CallFailed.
    let before = call_failed_count(&g);
    let c_uninit = ctda_get_script_var(&f.types, FormId(0x923), 99, 1.0);
    assert_eq!(g.condition_value(&c_uninit, Some(FormId::PLAYER_REF), "PACK uninit"), 0.0);
    assert_eq!(call_failed_count(&g), before);

    // 7. Repeat + Save/Load round-trip idempotency (scriptless ref still 0.0, zero CallFailed; scripted var preserved).
    g.store_raw(crate::InstKey::Ref { reference: FormId(0x923) }, Some(FormId(0x930)), 4, Value::Num(7.0));
    let snap = g.snapshot();
    let mut g2 = Game::restore(&f.data, World::new(&f.forms, &f.refs, SimConfig::default()), GameConfig::default(), &snap).unwrap();
    let before = call_failed_count(&g2);
    let c_scr = ctda_get_script_var(&f.types, FormId(0x923), 4, 7.0);
    assert_eq!(g2.condition_value(&c_live, Some(FormId::PLAYER_REF), "PACK reload_live"), 0.0);
    assert_eq!(g2.condition_value(&c_live, Some(FormId::PLAYER_REF), "PACK reload_live2"), 0.0);
    assert_eq!(g2.condition_value(&c_scr, Some(FormId::PLAYER_REF), "PACK reload_scr"), 7.0);
    assert_eq!(call_failed_count(&g2), before);
}

/// Controls 2, 3, 4: renamed EDIDs, remapped FormIDs, and winning override attaching SCRI
/// immediately return the real live variable without recompiling.
#[test]
fn tes4_ctda_rename_remap_and_override_attaching_script() {
    let f = tes4_fixture(0xB00, "RenamedCell", 0xB10, "TranslatedNpc", 0xB20, "TranslatedRef", 0xB21, 0xB22, 0xB11, 0xB23, 0xB30, true);
    let mut g = Game::new(&f.data, World::new(&f.forms, &f.refs, SimConfig::default()), GameConfig::default());
    g.store_raw(crate::InstKey::Ref { reference: FormId(0xB20) }, Some(FormId(0xB30)), 4, Value::Num(3.0));
    let c = ctda_get_script_var(&f.types, FormId(0xB20), 4, 3.0);
    assert_eq!(g.condition_value(&c, Some(FormId::PLAYER_REF), "PACK ovr"), 3.0);
    assert_eq!(call_failed_count(&g), 0);
}

/// Control 6: Non-TES4 (FNV) isolation — existing scriptless ref in an FNV CTDA
/// MUST still fail with CallFailed ("runs no script").
#[test]
fn fnv_ctda_scriptless_ref_remains_call_failed() {
    use crate::common::*;
    let npc_rec = record(b"NPC_", 0, 0x910, &[sub(b"EDID", z("FnvPlainNpc"))]);
    let ref_rec = record(
        b"ACHR",
        0,
        0x920,
        &[sub(b"EDID", z("FnvPlainRef")), sub(b"NAME", 0x910u32.to_le_bytes().to_vec()), sub(b"DATA", vec![0u8; 24])],
    );
    let cell_rec = record(b"CELL", 0, 0x900, &[sub(b"EDID", z("FnvCell")), sub(b"DATA", vec![1u8])]);
    let pers = group(0x900u32.to_le_bytes(), 8, &ref_rec);
    let wrap = group(0x900u32.to_le_bytes(), 6, &pers);
    let mut block = cell_rec;
    block.extend(wrap);
    let subblock = group(0u32.to_le_bytes(), 3, &block);
    let block_wrap = group(0u32.to_le_bytes(), 2, &subblock);
    let cells = group(*b"CELL", 0, &block_wrap);
    let bytes = [tes4(), top(b"NPC_", &npc_rec), cells].concat();
    let plugins = vec![Plugin::parse(&bytes, "FnvIso.esm".into()).unwrap()];
    let lo = LoadOrder::new(&plugins).unwrap();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    let schema = Schema::load_dir(root.join("fnv")).unwrap();
    let cat_path = root.join("script/functions.json");
    let catalogue: Json = serde_json::from_str(&std::fs::read_to_string(&cat_path).unwrap()).unwrap();
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let data = GameData::build(&lo, &schema, FunctionTable::load(&cat_path).unwrap(), &catalogue, &refs);
    assert!(!data.is_oblivion());
    let types = ParamTypes::from_catalogue(&catalogue);
    let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());

    let c = ctda_get_script_var(&types, FormId(0x920), 4, 1.0);
    assert_eq!(g.condition_value(&c, Some(FormId::PLAYER_REF), "PACK fnv"), 0.0);
    assert_eq!(call_failed_count(&g), 1, "FNV CTDA scriptless ref MUST remain CallFailed");
}
