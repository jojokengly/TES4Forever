//! Wave 13.1 (`T103`) regression tests covering all 4 Oblivion Quest Pilot findings:
//! - HIGH-1: `GetVampire` (`0x1028` / `CTDA 40`) & `HasVampireFed` (`0x10E3`) parity with
//!   global `PCVampire` (`0` = none, `1..=4` = active stage, `-1` = permanently cured)
//!   and bidirectional sync in `feed_vampire_on_game` / `cure_vampirism_on_game` /
//!   `sync_pc_vampire_from_global`.
//! - HIGH-2: TES4 `SCDA` decoding & runtime dispatch for `0x111B SetCellFullName`,
//!   `0x111C SetActorFullName`, `0x1137 ModPCMiscStat`, `0x1138 GetPCMiscStat`, and
//!   `0x000D Begin OnAlarm` under `ScriptDialect::Oblivion`.
//! - MED-1: `DisablePlayerControls` / `EnablePlayerControls` 0-arg lock/release cycle.
//! - MED-2: Negative/zero-count `AddItem` & `RemoveItem` in TES4 mode (clean no-ops
//!   matching vanilla `Oblivion.esm` scripts), while preserving FNV `BadCount` errors.

use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_game::cond::{Cmp, Condition, Operand, RunOn};
use fnv_game::data::GameData;
use fnv_game::functions::Ctx;
use fnv_game::game::{Game, GameConfig};
use fnv_game::oblivion_living_world::{
    cure_vampirism_on_game, feed_vampire_on_game, sync_pc_vampire_from_global, VampirismStage,
};
use fnv_game::oblivion_rpg::OblivionCharacterState;
use fnv_script::decode::{decode_with_dialect, op, ScriptDialect};
use fnv_script::ir::{Arg, Stmt};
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

fn header(tes4: bool, num_records: u32) -> Vec<u8> {
    let mut body = Vec::new();
    let mut hedr = Vec::new();
    hedr.extend_from_slice(&(if tes4 { 1.0f32 } else { 1.34f32 }).to_le_bytes());
    hedr.extend_from_slice(&num_records.to_le_bytes());
    hedr.extend_from_slice(&0x0000_0800u32.to_le_bytes());
    body.extend_from_slice(&sub(b"HEDR", &hedr));
    rec(b"TES4", 0, 1, &body, tes4)
}

fn glob_rec(id: u32, edid: &str, value: f32, tes4: bool) -> Vec<u8> {
    let mut body = Vec::new();
    let mut ed = edid.as_bytes().to_vec();
    ed.push(0);
    body.extend_from_slice(&sub(b"EDID", &ed));
    body.extend_from_slice(&sub(b"FNAM", b"s"));
    body.extend_from_slice(&sub(b"FLTV", &value.to_le_bytes()));
    rec(b"GLOB", id, 0, &body, tes4)
}

fn misc_rec(id: u32, edid: &str, full: &str, tes4: bool) -> Vec<u8> {
    let mut body = Vec::new();
    let mut ed = edid.as_bytes().to_vec();
    ed.push(0);
    let mut fl = full.as_bytes().to_vec();
    fl.push(0);
    body.extend_from_slice(&sub(b"EDID", &ed));
    body.extend_from_slice(&sub(b"FULL", &fl));
    rec(b"MISC", id, 0, &body, tes4)
}

fn build_plugin(tes4: bool, groups: &[Vec<u8>]) -> (GameData, FormStore, RefTable) {
    let mut raw = header(tes4, 16);
    let player_npc = sub(b"EDID", b"Player\0");
    raw.extend_from_slice(&grup_top(
        b"NPC_",
        &rec(b"NPC_", 0x0000_0007, 0, &player_npc, tes4),
        tes4,
    ));

    let mut pcell = Vec::new();
    pcell.extend_from_slice(&sub(b"EDID", b"PlayerTestCell\0"));
    pcell.extend_from_slice(&sub(b"FULL", b"Test Interior\0"));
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
    raw.extend_from_slice(&grup_top(b"CELL", &pcell_group, tes4));
    for g in groups {
        raw.extend_from_slice(g);
    }

    let name = if tes4 { "Oblivion.esm" } else { "FalloutNV.esm" };
    let plugin = Plugin::parse(&raw, name.into()).expect("plugin parses");
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let schema = Schema::load_dir(if tes4 {
        root.join("schemas/oblivion")
    } else {
        root.join("schemas/fnv")
    })
    .expect("schema loads");
    let table = FunctionTable::builtin().expect("builtin table loads");
    let functions: serde_json::Value =
        serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).expect("functions json");
    let plugins = [plugin];
    let lo = LoadOrder::new(&plugins).expect("load order builds");
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let data = GameData::build(&lo, &schema, table, &functions, &refs);
    (data, forms, refs)
}

fn make_ctx(opcode: u16, on: Option<FormId>) -> Ctx {
    Ctx {
        opcode,
        on,
        self_ref: on,
        action_ref: None,
        quest: None,
        inst: None,
        unit: Arc::from("w13_pilot_fixes"),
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
    g.eval_conditions(&[cond], on, None, "w13_pilot_fixes")
        .first()
        .is_some_and(|r| r.passed)
}

fn stmt_bytes(opcode: u16, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(4 + body.len());
    out.extend_from_slice(&opcode.to_le_bytes());
    out.extend_from_slice(&(body.len() as u16).to_le_bytes());
    out.extend_from_slice(body);
    out
}

#[test]
fn high1_get_vampire_syncs_with_pc_vampire_global_and_preserves_fnv() {
    let pcv_id = FormId(0x0000_1200);
    let (data, forms, refs) = build_plugin(
        true,
        &[grup_top(b"GLOB", &glob_rec(pcv_id.0, "PCVampire", 0.0, true), true)],
    );
    let world = World::new(&forms, &refs, SimConfig::default());
    let mut g = Game::new(&data, world, GameConfig::default());
    g.player.oblivion = Some(OblivionCharacterState::default());

    // Stage 0: not a vampire.
    assert_eq!(g.call_function(&make_ctx(obl::OP_GET_VAMPIRE, Some(FormId::PLAYER_REF)), &[]), Value::Num(0.0));
    assert!(eval_cond(&mut g, obl::CTDA_GET_VAMPIRE, Some(FormId::PLAYER_REF), 0.0));

    // Set PCVampire directly (matching runner.rs `op: "set_global"` path).
    g.world.set_global(pcv_id, 4.0).unwrap();
    // [documented: UESP CS GetVampire] returns 1.0 (bool) when vampirism is active, not stage 4.
    assert_eq!(g.call_function(&make_ctx(obl::OP_GET_VAMPIRE, Some(FormId::PLAYER_REF)), &[]), Value::Num(1.0));
    assert!(eval_cond(&mut g, obl::CTDA_GET_VAMPIRE, Some(FormId::PLAYER_REF), 1.0));

    // sync_pc_vampire_from_global maps stages 1..=4 and -1 accurately.
    sync_pc_vampire_from_global(&mut g, 4.0);
    assert_eq!(g.oblivion_world.vampirism.stage, VampirismStage::Stage4_100);
    assert!(g.oblivion_scripts.is_vampire);

    // Feed resets stage to Stage1_25 and updates PCVampire global to 1.0; HasVampireFed fires once.
    assert!(feed_vampire_on_game(&mut g));
    assert_eq!(g.world.global(pcv_id).unwrap(), 1.0);
    assert_eq!(g.oblivion_world.vampirism.stage, VampirismStage::Stage1_25);
    assert_eq!(g.call_function(&make_ctx(obl::OP_HAS_VAMPIRE_FED, Some(FormId::PLAYER_REF)), &[]), Value::Num(1.0));
    assert_eq!(g.call_function(&make_ctx(obl::OP_HAS_VAMPIRE_FED, Some(FormId::PLAYER_REF)), &[]), Value::Num(0.0));

    // Cure permanently clears vampirism, sets PCVampire = -1.0, and clears HasVampireFed.
    g.oblivion_scripts.vampire_has_fed = true;
    assert!(cure_vampirism_on_game(&mut g));
    assert_eq!(g.world.global(pcv_id).unwrap(), -1.0);
    assert!(g.oblivion_world.vampirism.permanently_cured);
    assert_eq!(g.call_function(&make_ctx(obl::OP_GET_VAMPIRE, Some(FormId::PLAYER_REF)), &[]), Value::Num(0.0));
    assert!(eval_cond(&mut g, obl::CTDA_GET_VAMPIRE, Some(FormId::PLAYER_REF), 0.0));
    assert_eq!(g.call_function(&make_ctx(obl::OP_HAS_VAMPIRE_FED, Some(FormId::PLAYER_REF)), &[]), Value::Num(0.0));

    // FNV zero-regression guard: GetVampire stays NoOp (0.0).
    let (fnv_data, fnv_forms, fnv_refs) = build_plugin(
        false,
        &[grup_top(b"GLOB", &glob_rec(pcv_id.0, "PCVampire", 4.0, false), false)],
    );
    let fnv_world = World::new(&fnv_forms, &fnv_refs, SimConfig::default());
    let mut fnv_g = Game::new(&fnv_data, fnv_world, GameConfig::default());
    assert_eq!(
        fnv_g.call_function(&make_ctx(obl::OP_GET_VAMPIRE, Some(FormId::PLAYER_REF)), &[]),
        Value::Num(0.0)
    );
}

#[test]
fn high2_tes4_scda_decodes_and_executes_four_missing_opcodes() {
    let table = FunctionTable::oblivion_builtin().expect("oblivion table loads");

    // 1. 0x111C SetActorFullName "Martin Septim" (matches Oblivion.esm QUST 0x0001E72E stage 30)
    let name_bytes = b"Martin Septim";
    let mut set_actor_body = vec![1, 0];
    set_actor_body.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
    set_actor_body.extend_from_slice(name_bytes);

    // 2. 0x111B SetCellFullName cellRef "My Imperial City House" (matches QUST 0x00085485 stage 10)
    let cell_name = b"My Imperial City House";
    let mut set_cell_body = vec![2, 0, b'r', 1, 0];
    set_cell_body.extend_from_slice(&(cell_name.len() as u16).to_le_bytes());
    set_cell_body.extend_from_slice(cell_name);

    // 3. 0x1137 ModPCMiscStat 15 1 (matches QUST 0x00085485 stage 10)
    let mut mod_stat_body = vec![2, 0, b'n'];
    mod_stat_body.extend_from_slice(&15i32.to_le_bytes());
    mod_stat_body.push(b'n');
    mod_stat_body.extend_from_slice(&1i32.to_le_bytes());

    // 4. 0x1138 GetPCMiscStat 15 (matches SCPT 0x000613B3)
    let mut get_stat_body = vec![1, 0, b'n'];
    get_stat_body.extend_from_slice(&15i32.to_le_bytes());

    // 5. 0x000D Begin OnAlarm <r4> (matches Oblivion.esm SCPT 0x000171B7)
    let mut begin_body = Vec::new();
    begin_body.extend_from_slice(&obl::ON_ALARM_BLOCK.to_le_bytes());
    begin_body.extend_from_slice(&0u32.to_le_bytes());
    begin_body.extend_from_slice(&[1, 0, b'r', 1, 0]);

    let mut scda = Vec::new();
    scda.extend_from_slice(&stmt_bytes(obl::OP_SET_ACTOR_FULL_NAME, &set_actor_body));
    scda.extend_from_slice(&stmt_bytes(obl::OP_SET_CELL_FULL_NAME, &set_cell_body));
    scda.extend_from_slice(&stmt_bytes(obl::OP_MOD_PC_MISC_STAT, &mod_stat_body));
    scda.extend_from_slice(&stmt_bytes(obl::OP_GET_PC_MISC_STAT, &get_stat_body));
    scda.extend_from_slice(&stmt_bytes(op::BEGIN, &begin_body));
    scda.extend_from_slice(&stmt_bytes(op::END, &[]));

    let decoded = decode_with_dialect(&scda, &table, ScriptDialect::Oblivion);
    assert_eq!(decoded.report.raw_total(), 0, "unexpected raw pieces: {:?}", decoded.report.issues);
    assert_eq!(decoded.program.top.len(), 4);
    assert!(matches!(&decoded.program.top[0], Stmt::Call { call } if call.opcode == obl::OP_SET_ACTOR_FULL_NAME && call.args == vec![Arg::String("Martin Septim".into())]));
    assert!(matches!(&decoded.program.top[1], Stmt::Call { call } if call.opcode == obl::OP_SET_CELL_FULL_NAME && matches!(&call.args[1], Arg::String(s) if s == "My Imperial City House")));
    assert!(matches!(&decoded.program.top[2], Stmt::Call { call } if call.opcode == obl::OP_MOD_PC_MISC_STAT && call.args.len() == 2));
    assert!(matches!(&decoded.program.top[3], Stmt::Call { call } if call.opcode == obl::OP_GET_PC_MISC_STAT && call.args.len() == 1));
    assert_eq!(decoded.program.blocks.len(), 1);
    assert_eq!(decoded.program.blocks[0].event, obl::ON_ALARM_BLOCK);

    // Runtime dispatch verification on Game (TES4 mode).
    let (data, forms, refs) = build_plugin(true, &[]);
    let world = World::new(&forms, &refs, SimConfig::default());
    let mut g = Game::new(&data, world, GameConfig::default());
    let cell_id = FormId(0x0000_0900);

    g.call_function(
        &make_ctx(obl::OP_SET_ACTOR_FULL_NAME, Some(FormId::PLAYER_REF)),
        &[ArgValue::Str("Hero of Kvatch".into())],
    );
    assert_eq!(g.script_name(FormId(0x0000_0007)), Some("Hero of Kvatch"));

    g.call_function(
        &make_ctx(obl::OP_SET_CELL_FULL_NAME, None),
        &[ArgValue::Value(Value::Ref(cell_id.0)), ArgValue::Str("My Imperial City House".into())],
    );
    assert_eq!(g.script_name(cell_id), Some("My Imperial City House"));

    g.call_function(
        &make_ctx(obl::OP_MOD_PC_MISC_STAT, None),
        &[ArgValue::Value(Value::Num(15.0)), ArgValue::Value(Value::Num(3.0))],
    );
    assert_eq!(
        g.call_function(&make_ctx(obl::OP_GET_PC_MISC_STAT, None), &[ArgValue::Value(Value::Num(15.0))]),
        Value::Num(3.0)
    );
}

#[test]
fn med2_negative_add_and_remove_item_are_tes4_noops_but_fail_in_fnv() {
    let gold = FormId(0x0000_000F);
    let item_group = grup_top(b"MISC", &misc_rec(gold.0, "Gold001", "Gold", true), true);
    let (data, forms, refs) = build_plugin(true, &[item_group]);
    let world = World::new(&forms, &refs, SimConfig::default());
    let mut g = Game::new(&data, world, GameConfig::default());
    g.world.add_item(FormId::PLAYER_REF, gold, 50).unwrap();

    let add_fn = match fnv_game::functions::lookup(0x1002).expect("AddItem registered") {
        fnv_game::functions::Kind::Impl(f) => f,
        _ => panic!("expected Impl for AddItem"),
    };
    let rem_fn = match fnv_game::functions::lookup(0x1052).expect("RemoveItem registered") {
        fnv_game::functions::Kind::Impl(f) => f,
        _ => panic!("expected Impl for RemoveItem"),
    };

    let ctx_add = make_ctx(0x1002, Some(FormId::PLAYER_REF));
    let ctx_rem = make_ctx(0x1052, Some(FormId::PLAYER_REF));
    for neg in [-1.0, -3.0, -100.0] {
        assert_eq!(
            add_fn(
                &mut g,
                &ctx_add,
                &fnv_game::functions::Args(&[
                    ArgValue::Value(Value::Ref(gold.0)),
                    ArgValue::Value(Value::Num(neg)),
                ]),
            ),
            Ok(Value::ZERO)
        );
        assert_eq!(
            rem_fn(
                &mut g,
                &ctx_rem,
                &fnv_game::functions::Args(&[
                    ArgValue::Value(Value::Ref(gold.0)),
                    ArgValue::Value(Value::Num(neg)),
                ]),
            ),
            Ok(Value::ZERO)
        );
    }
    assert_eq!(g.world.item_count(FormId::PLAYER_REF, gold).unwrap(), 50);

    // FNV zero-regression guard: negative counts MUST still fail with BadCount.
    let fnv_item_group = grup_top(b"MISC", &misc_rec(gold.0, "Caps001", "Bottle Cap", false), false);
    let (fnv_data, fnv_forms, fnv_refs) = build_plugin(false, &[fnv_item_group]);
    let fnv_world = World::new(&fnv_forms, &fnv_refs, SimConfig::default());
    let mut fnv_g = Game::new(&fnv_data, fnv_world, GameConfig::default());
    let err_add = add_fn(
        &mut fnv_g,
        &ctx_add,
        &fnv_game::functions::Args(&[
            ArgValue::Value(Value::Ref(gold.0)),
            ArgValue::Value(Value::Num(-1.0)),
        ]),
    );
    assert!(err_add.unwrap_err().contains("count must be positive"));
    let err_rem = rem_fn(
        &mut fnv_g,
        &ctx_rem,
        &fnv_game::functions::Args(&[
            ArgValue::Value(Value::Ref(gold.0)),
            ArgValue::Value(Value::Num(-100.0)),
        ]),
    );
    assert!(err_rem.unwrap_err().contains("count must be positive"));
}

#[test]
fn med1_disable_and_enable_player_controls_roundtrip_in_tes4() {
    let (data, forms, refs) = build_plugin(true, &[]);
    let world = World::new(&forms, &refs, SimConfig::default());
    let mut g = Game::new(&data, world, GameConfig::default());

    let ctx_dis = make_ctx(0x1061, None);
    let ctx_en = make_ctx(0x1060, None);
    let ctx_get = make_ctx(0x1062, None);

    assert_eq!(g.call_function(&ctx_get, &[]), Value::Num(0.0));
    let _ = g.call_function(&ctx_dis, &[]);
    assert_eq!(g.call_function(&ctx_get, &[]), Value::Num(1.0));
    let _ = g.call_function(&ctx_en, &[]);
    assert_eq!(g.call_function(&ctx_get, &[]), Value::Num(0.0));
}
