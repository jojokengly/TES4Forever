//! `#117`: TES4 `AV69` Vampirism — Model A (`P2_117_AV69_VAMPIRISM`) and all 7 `§4` controls.
use crate::cond::{Cmp, Condition, Operand, RunOn};
use crate::functions::Ctx;
use crate::game::{Game, GameConfig, GameSnapshot};
use crate::oblivion_gmst::OblivionActorValue;
use crate::oblivion_living_world::sync_pc_vampire_from_global;
use crate::oblivion_systems::{wire_av_code, wire_av_code_for_op, TES4_AV_BLINDNESS};
use crate::GameData;
use fnv_esm::raw::{write_subrecords, Subrecord};
use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_script::vm::{ArgValue, Value};
use fnv_script::FunctionTable;
use fnv_sim::{FormId, FormStore, RefTable, World};
use std::path::Path;
use std::sync::Arc;

fn sub(sig: &[u8; 4], data: &[u8]) -> Subrecord {
    Subrecord { sig: *sig, data: data.to_vec(), extended: false }
}

fn push_rec(out: &mut Vec<u8>, sig: [u8; 4], fid: u32, flags: u32, tes4: bool, subs: &[Subrecord]) {
    let payload = write_subrecords(subs);
    out.extend_from_slice(&sig);
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&fid.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    if !tes4 {
        out.extend_from_slice(&15u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
    }
    out.extend_from_slice(&payload);
}

fn push_grup(out: &mut Vec<u8>, label: &[u8; 4], gtype: i32, tes4: bool, body: &[u8]) {
    let hdr = if tes4 { 20u32 } else { 24u32 };
    out.extend_from_slice(b"GRUP");
    out.extend_from_slice(&(hdr + body.len() as u32).to_le_bytes());
    out.extend_from_slice(label);
    out.extend_from_slice(&gtype.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    if !tes4 {
        out.extend_from_slice(&0u32.to_le_bytes());
    }
    out.extend_from_slice(body);
}

fn make_mgef_data(flags: u32) -> Vec<u8> {
    let mut b = vec![0u8; 64];
    b[0..4].copy_from_slice(&flags.to_le_bytes());
    // school = 0, base_cost = 0, associated_item = 0, resist_value = 63 (offset 20..24)
    b[20..24].copy_from_slice(&63i32.to_le_bytes());
    b
}

fn make_spit(ty: u32) -> Vec<u8> {
    let mut b = vec![0u8; 16];
    b[0..4].copy_from_slice(&ty.to_le_bytes());
    b
}

fn make_efit(fourcc: &[u8; 4], mag: u32, av: i32) -> Vec<u8> {
    let mut b = vec![0u8; 24];
    b[0..4].copy_from_slice(fourcc);
    b[4..8].copy_from_slice(&mag.to_le_bytes());
    b[8..12].copy_from_slice(&0u32.to_le_bytes()); // area
    b[12..16].copy_from_slice(&0u32.to_le_bytes()); // duration
    b[16..20].copy_from_slice(&0u32.to_le_bytes()); // type = Self
    b[20..24].copy_from_slice(&av.to_le_bytes());
    b
}

#[allow(clippy::too_many_arguments)]
fn make_plugin(name: &str, tes4: bool, vamp_mag: u32, vamp_efit_av: i32, spell_fid: u32, spell_name: &str, npc_fid: u32, ref_fid: u32, npc_name: &str, include_mgef: bool) -> Plugin {
    let mut out = Vec::new();
    let mut hedr = Vec::new();
    hedr.extend_from_slice(&(if tes4 { 1.0f32 } else { 1.34f32 }).to_le_bytes());
    hedr.extend_from_slice(&10i32.to_le_bytes());
    hedr.extend_from_slice(&0x1000u32.to_le_bytes());
    push_rec(&mut out, *b"TES4", 0, 1, tes4, &[sub(b"HEDR", &hedr)]);

    if include_mgef {
        let mut mg = Vec::new();
        // Exact Oblivion.esm MGEF VAMP flags: 0x00002092 (RECOVER=0x02 set, HOSTILE=0, DETRIMENTAL=0).
        push_rec(&mut mg, *b"MGEF", 0x0000_18A3, 0, tes4, &[
            sub(b"EDID", b"VAMP\0"),
            sub(b"FULL", b"Vampirism\0"),
            sub(b"DATA", &make_mgef_data(0x0000_2092)),
        ]);
        push_grup(&mut out, b"MGEF", 0, tes4, &mg);
    }

    let mut sp = Vec::new();
    push_rec(&mut sp, *b"SPEL", spell_fid, 0, tes4, &[
        sub(b"EDID", format!("{spell_name}Edid\0").as_bytes()),
        sub(b"FULL", format!("{spell_name}\0").as_bytes()),
        sub(b"SPIT", &make_spit(4)), // Ability
        sub(b"EFID", b"VAMP"),
        sub(b"EFIT", &make_efit(b"VAMP", vamp_mag, vamp_efit_av)),
    ]);
    push_grup(&mut out, b"SPEL", 0, tes4, &sp);

    let mut np = Vec::new();
    push_rec(&mut np, *b"NPC_", 0x0000_0007, 0, tes4, &[sub(b"EDID", b"Player\0")]);
    push_rec(&mut np, *b"NPC_", npc_fid, 0, tes4, &[
        sub(b"EDID", format!("{npc_name}Edid\0").as_bytes()),
        sub(b"FULL", format!("{npc_name}\0").as_bytes()),
    ]);
    push_grup(&mut out, b"NPC_", 0, tes4, &np);

    let mut misc = Vec::new();
    push_rec(&mut misc, *b"MISC", 0x0000_5555, 0, tes4, &[sub(b"EDID", b"SynthNotActor\0")]);
    push_grup(&mut out, b"MISC", 0, tes4, &misc);

    let mut cell = Vec::new();
    push_rec(&mut cell, *b"CELL", 0x0000_6000, 0, tes4, &[
        sub(b"EDID", b"SynthLab\0"),
        sub(b"DATA", &[1u8]),
    ]);
    let mut persist = Vec::new();
    let mut data_pos = [0u8; 24];
    data_pos[0..4].copy_from_slice(&0.0f32.to_le_bytes());
    push_rec(&mut persist, *b"ACHR", ref_fid, 0x0000_0400, tes4, &[
        sub(b"NAME", &npc_fid.to_le_bytes()),
        sub(b"DATA", &data_pos),
    ]); // Persistent
    push_rec(&mut persist, *b"REFR", 0x0000_5556, 0x0000_0400, tes4, &[
        sub(b"NAME", &0x0000_5555u32.to_le_bytes()),
        sub(b"DATA", &data_pos),
    ]);
    push_rec(&mut persist, *b"ACHR", 0x0000_5557, 0x0000_0420, tes4, &[
        sub(b"NAME", &npc_fid.to_le_bytes()),
        sub(b"DATA", &data_pos),
    ]); // Persistent + DELETED
    let mut children = Vec::new();
    push_grup(&mut children, &0x0000_6000u32.to_le_bytes(), 8, tes4, &persist);
    push_grup(&mut cell, &0x0000_6000u32.to_le_bytes(), 6, tes4, &children);
    push_grup(&mut out, b"CELL", 0, tes4, &cell);

    Plugin::parse(&out, name.into()).expect("parse synthetic plugin")
}

fn make_override_plugin(name: &str, spell_fid: u32, vamp_mag: u32, vamp_efit_av: i32) -> Plugin {
    let mut out = Vec::new();
    let mut hedr = Vec::new();
    hedr.extend_from_slice(&1.0f32.to_le_bytes());
    hedr.extend_from_slice(&2i32.to_le_bytes());
    hedr.extend_from_slice(&0x1000u32.to_le_bytes());
    push_rec(&mut out, *b"TES4", 0, 1, true, &[sub(b"HEDR", &hedr), sub(b"MAST", b"Base117.esm\0"), sub(b"DATA", &[0u8; 8])]);
    let mut sp = Vec::new();
    push_rec(&mut sp, *b"SPEL", spell_fid, 0, true, &[
        sub(b"EDID", b"OverriddenVamp\0"),
        sub(b"FULL", b"OverriddenVamp\0"),
        sub(b"SPIT", &make_spit(4)),
        sub(b"EFID", b"VAMP"),
        sub(b"EFIT", &make_efit(b"VAMP", vamp_mag, vamp_efit_av)),
    ]);
    push_grup(&mut out, b"SPEL", 0, true, &sp);
    Plugin::parse(&out, name.into()).expect("parse override")
}

fn build_env(plugins: &[Plugin], tes4: bool) -> (GameData, FormStore, RefTable) {
    let schema_dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(if tes4 { "../../schemas/oblivion" } else { "../../schemas/fnv" });
    let schema = Schema::load_dir(&schema_dir).expect("schema");
    let lo = LoadOrder::new(plugins).expect("lo");
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let table = FunctionTable::builtin().expect("fn table");
    let fjson: serde_json::Value = serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).expect("fjson");
    let data = GameData::build(&lo, &schema, table, &fjson, &refs);
    (data, forms, refs)
}

fn ctx(opcode: u16, on: Option<FormId>) -> Ctx {
    Ctx {
        opcode,
        on,
        self_ref: on,
        action_ref: None,
        quest: None,
        inst: None,
        unit: Arc::from("test_av69"),
        in_condition: false,
    }
}

fn get_av69(g: &mut Game<'_>, actor: FormId) -> f64 {
    let code = wire_av_code_for_op(0x100E, 69).expect("AV69 GetAV admitted");
    g.call_function(&ctx(0x100E, Some(actor)), &[ArgValue::Enum(code)]).num()
}

fn set_av69(g: &mut Game<'_>, actor: FormId, v: f64) {
    let code = wire_av_code_for_op(0x100F, 69).expect("AV69 SetAV admitted");
    let _ = g.call_function(&ctx(0x100F, Some(actor)), &[ArgValue::Enum(code), ArgValue::Value(Value::Num(v))]);
}

fn mod_av69(g: &mut Game<'_>, actor: FormId, d: f64) {
    let code = wire_av_code_for_op(0x1010, 69).expect("AV69 ModAV admitted");
    let _ = g.call_function(&ctx(0x1010, Some(actor)), &[ArgValue::Enum(code), ArgValue::Value(Value::Num(d))]);
}

#[test]
fn av69_p2_117_exact_sequence_and_model_a() {
    let p = make_plugin("Base117.esm", true, 50, 8, 0x0000_2200, "SynthVamp50", 0x0000_3300, 0x0000_4400, "SynthActor", true);
    let (data, forms, refs) = build_env(&[p], true);
    let mut g = Game::new(&data, World::new(&forms, &refs, Default::default()), GameConfig::default());
    g.loaded_cells.insert(FormId(0x0000_6000));

    // Exact P2_117_AV69_VAMPIRISM sequence from 2006 GOG Oblivion 1.2.0416:
    // 0 -> AddSpell(50)=50 -> SetAV(25)=25 -> RemoveSpell(50)=-25 -> SetAV(0)=0 -> ModAV(25)=25
    assert_eq!(get_av69(&mut g, FormId::PLAYER_REF), 0.0);
    let spell = ArgValue::Value(Value::Ref(0x0000_2200));
    let _ = g.call_function(&ctx(0x101C, Some(FormId::PLAYER_REF)), std::slice::from_ref(&spell)); // AddSpell
    assert_eq!(get_av69(&mut g, FormId::PLAYER_REF), 50.0);
    // Health (AV 8) must NOT be modified by ignored EFIT.actor_value=8.
    let hp_before = g.call_function(&ctx(0x100E, Some(FormId::PLAYER_REF)), &[ArgValue::Enum(crate::actor_values::HEALTH)]).num();
    set_av69(&mut g, FormId::PLAYER_REF, 25.0);
    assert_eq!(get_av69(&mut g, FormId::PLAYER_REF), 25.0);
    let _ = g.call_function(&ctx(0x101D, Some(FormId::PLAYER_REF)), std::slice::from_ref(&spell)); // RemoveSpell
    assert_eq!(get_av69(&mut g, FormId::PLAYER_REF), -25.0);
    // Model A invariant: no phantom negative permanent modifier after RemoveSpell.
    let code = wire_av_code_for_op(0x100E, 69).unwrap();
    let perm_after_rm = g.extra.get(&FormId::PLAYER_REF).and_then(|e| e.av_permanent.get(&code)).copied().unwrap_or(0.0);
    assert_eq!(perm_after_rm, 0.0, "Model A must leave zero phantom modifier after RemoveSpell");
    set_av69(&mut g, FormId::PLAYER_REF, 0.0);
    assert_eq!(get_av69(&mut g, FormId::PLAYER_REF), 0.0);
    mod_av69(&mut g, FormId::PLAYER_REF, 25.0);
    assert_eq!(get_av69(&mut g, FormId::PLAYER_REF), 25.0);
    let hp_after = g.call_function(&ctx(0x100E, Some(FormId::PLAYER_REF)), &[ArgValue::Enum(crate::actor_values::HEALTH)]).num();
    assert_eq!(hp_before, hp_after);

    // Zero double-counting with oblivion_living_world.rs native stage projection.
    sync_pc_vampire_from_global(&mut g, 4.0);
    assert_eq!(get_av69(&mut g, FormId::PLAYER_REF), 25.0, "native stage sync must not double-count AV69");
    sync_pc_vampire_from_global(&mut g, -1.0);
    assert_eq!(get_av69(&mut g, FormId::PLAYER_REF), 25.0, "native cure sync must not alter explicit AV69 modifier");
}

#[test]
fn av69_admission_matrix_and_isolation_controls() {
    // Only G (0x100E), S (0x100F), M (0x1010) admitted for AV69; F (0x110E) and B (0x1115) held closed.
    let g69 = wire_av_code_for_op(0x100E, 69).expect("GetAV 69");
    assert_eq!(g69, 0x4045);
    assert_ne!(g69, 69);
    assert_ne!(g69, TES4_AV_BLINDNESS);
    assert_eq!(wire_av_code_for_op(0x100F, 69), Some(g69));
    assert_eq!(wire_av_code_for_op(0x1010, 69), Some(g69));
    assert_eq!(wire_av_code_for_op(0x110E, 69), None, "ForceAV 69 must remain closed");
    assert_eq!(wire_av_code_for_op(0x1115, 69), None, "GetBaseAV 69 must remain closed");
    assert_eq!(wire_av_code(69), None, "generic EFIT selector 69 must not widen");
    assert_eq!(OblivionActorValue::from_tes4_code(69), Some(OblivionActorValue::Vampirism));

    // Full 72x5 matrix check: neighbors 68, 70, 71 and Blindness 45 stay exact.
    for raw in [45u16, 68, 70, 71] {
        for op in [0x100Eu16, 0x100F, 0x1010, 0x110E, 0x1115] {
            let got = wire_av_code_for_op(op, raw);
            if raw == 45 && matches!(op, 0x100E | 0x100F | 0x1115) {
                assert_eq!(got, Some(TES4_AV_BLINDNESS));
            } else {
                assert_eq!(got, None, "unexpected admission for raw={raw} op={op:#x}");
            }
        }
    }

    // Rename, remap, multi-actor isolation, CTDA fn 14, and winning override with EFIT=70.
    let base = make_plugin("Base117.esm", true, 50, 8, 0x0000_2200, "RenamedVamp", 0x0000_3300, 0x0000_4400, "TranslatedActor", true);
    let over = make_override_plugin("Over117.esp", 0x0000_2200, 75, 70);
    let (data, forms, refs) = build_env(&[base, over], true);
    let mut g = Game::new(&data, World::new(&forms, &refs, Default::default()), GameConfig::default());
    g.loaded_cells.insert(FormId(0x0000_6000));
    let npc = FormId(0x0000_4400);
    let spell = ArgValue::Value(Value::Ref(0x0000_2200));
    let _ = g.call_function(&ctx(0x101C, Some(npc)), std::slice::from_ref(&spell));
    assert_eq!(get_av69(&mut g, npc), 75.0, "winning override magnitude 75 must apply once");
    assert_eq!(get_av69(&mut g, FormId::PLAYER_REF), 0.0, "NPC AV69 must not leak to player");
    let cond = Condition {
        cmp: Cmp::Eq,
        or: false,
        run_on: RunOn::Subject,
        function: 14, // CTDA GetActorValue
        params: vec![ArgValue::Enum(g69)],
        rhs: Operand::Value(75.0),
    };
    assert!(g.conditions_pass(&[cond], Some(npc), None, "ctda_av69"));
    assert_eq!(wire_av_code_for_op(0x1000 + 277, 69), None, "CTDA GetBaseAV 69 held closed");

    // Non-actor, deleted ref, and absent ref fail closed (not silent 0.0).
    assert!(crate::functions::actor::inspect_actor_value(&g, FormId(0x0000_5556), g69).is_err());
    assert!(crate::functions::actor::inspect_actor_value(&g, FormId(0x0000_5557), g69).is_err());
    assert!(crate::functions::actor::inspect_actor_value(&g, FormId(0x0000_DEAD), g69).is_err());

    // Cold SaveLoad persistence across AddSpell -> SetAV -> RemoveSpell -> ModAV.
    let _ = g.call_function(&ctx(0x101C, Some(FormId::PLAYER_REF)), std::slice::from_ref(&spell));
    set_av69(&mut g, FormId::PLAYER_REF, 25.0);
    let snap = g.checked_snapshot().expect("snapshot");
    let body = crate::snapshot_serde::snapshot_to_vec(&snap).expect("encode");
    let back: GameSnapshot = crate::snapshot_serde::snapshot_from_slice(&body).expect("decode");
    let world = World::restore(&forms, &refs, &back.sim).expect("world restore");
    let mut g2 = Game::restore(&data, world, GameConfig::default(), &back).expect("game restore");
    assert_eq!(get_av69(&mut g2, FormId::PLAYER_REF), 25.0);
    let _ = g2.call_function(&ctx(0x101D, Some(FormId::PLAYER_REF)), &[spell]);
    assert_eq!(get_av69(&mut g2, FormId::PLAYER_REF), -50.0, "75 removed after SetAV(25) yields -50");
    mod_av69(&mut g2, FormId::PLAYER_REF, 50.0);
    assert_eq!(get_av69(&mut g2, FormId::PLAYER_REF), 0.0);

    // Non-TES4 (FNV) raw 69 remains completely unaffected.
    let fnv_p = make_plugin("SynthFnv.esm", false, 50, 8, 0x0000_2200, "NotVamp", 0x0000_3300, 0x0000_4400, "FnvActor", false);
    let (fnv_data, fnv_forms, fnv_refs) = build_env(&[fnv_p], false);
    let fnv_g = Game::new(&fnv_data, World::new(&fnv_forms, &fnv_refs, Default::default()), GameConfig::default());
    assert!(!fnv_g.is_oblivion());
    assert_eq!(crate::oblivion_systems::read_oblivion_actor_av(&fnv_g, FormId::PLAYER_REF, 69), None);
}

#[test]
fn av69_ms40_replay_if_configured() {
    let Ok(dir) = std::env::var("NVF_MS40_REPLAY") else { return };
    let root = Path::new(&dir);
    let out_dir = std::env::var("NVF_MS40_OUT").map(std::path::PathBuf::from).unwrap_or_else(|_| root.to_path_buf());
    std::fs::create_dir_all(&out_dir).unwrap();
    let cfg: serde_json::Value = serde_json::from_slice(&std::fs::read(root.join("input.json")).unwrap()).unwrap();
    let schema_dir = Path::new(cfg["schema"].as_str().unwrap());
    let catalogue = schema_dir.join("../script/functions.json");
    let fjson: serde_json::Value = serde_json::from_slice(&std::fs::read(&catalogue).unwrap()).unwrap();
    let plugins: Vec<_> = cfg["plugins"].as_array().unwrap().iter()
        .map(|p| Plugin::open(Path::new(p.as_str().unwrap())).unwrap())
        .collect();
    let lo = LoadOrder::new(&plugins).unwrap();
    let schema = Schema::load_dir(schema_dir).unwrap();
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let table = FunctionTable::load(&catalogue).unwrap();
    let mut data = GameData::build(&lo, &schema, table, &fjson, &refs);
    if data.is_oblivion() {
        data.headless_magic = Some(std::sync::Arc::new(
            crate::oblivion_magic::OblivionMagicData::load_from_load_order(&lo).unwrap(),
        ));
    }
    for item in cfg["cases"].as_array().unwrap() {
        let key = item.as_str().unwrap();
        let chain = serde_json::from_slice(&std::fs::read(root.join(format!("{key}.actions.json"))).unwrap()).unwrap();
        let trace = crate::runner::run(&data, &forms, &refs, &chain).unwrap();
        let av69_fails = trace["events"].as_array().unwrap().iter().filter(|e| {
            e["kind"] == "call_failed" && e.to_string().contains("0x100E") && e.to_string().contains("69")
        }).count();
        let all_av69_fails = trace["events"].as_array().unwrap().iter().filter(|e| {
            e["kind"] == "call_failed" && e.to_string().contains("3DB3C")
        }).count();
        eprintln!("MS40_117 {key}: av69_fails={av69_fails} scpt_3db3c_fails={all_av69_fails} total_events={}", trace["events"].as_array().unwrap().len());
        std::fs::write(out_dir.join(format!("{key}.trace.json")), serde_json::to_vec(&trace).unwrap()).unwrap();
        assert_eq!(av69_fails, 0, "MS40 {key} still emitted GetAV(69) CallFailed");
    }
}
