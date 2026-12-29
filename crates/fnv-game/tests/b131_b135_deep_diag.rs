//! Synthetic end-to-end controls for T328 deep-diagnosis fixes (`B131`–`B135`).

use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_game::data::GameData;
use fnv_save_convert::ess_convert::{ess_to_game_snapshot, EssConvertOptions};
use fnv_game::functions::Ctx;
use fnv_game::game::{Game, GameConfig, InstKey};
use fnv_save::ess::{
    parse_ess_save, EssQuestScriptVar, EssScriptVarValue, EssWarningCode,
};
use fnv_script::vm::{ArgValue, Value};
use fnv_script::FunctionTable;
use fnv_sim::{FormId, FormStore, RefTable, SimConfig, World};
use std::path::Path;

fn sub(sig: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(6 + data.len());
    out.extend_from_slice(sig);
    out.extend_from_slice(&(data.len() as u16).to_le_bytes());
    out.extend_from_slice(data);
    out
}

fn cstr(s: &str) -> Vec<u8> {
    let mut b = s.as_bytes().to_vec();
    b.push(0);
    b
}

fn rec(sig: &[u8; 4], id: u32, flags: u32, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(20 + body.len());
    out.extend_from_slice(sig);
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&id.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(body);
    out
}

fn grup_typed(label: &[u8; 4], kind: u32, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(20 + body.len());
    out.extend_from_slice(b"GRUP");
    out.extend_from_slice(&((20 + body.len()) as u32).to_le_bytes());
    out.extend_from_slice(label);
    out.extend_from_slice(&kind.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(body);
    out
}

fn grup(label: &[u8; 4], body: &[u8]) -> Vec<u8> {
    grup_typed(label, 0, body)
}

fn tes4_header(masters: &[&str]) -> Vec<u8> {
    let mut hedr = Vec::new();
    hedr.extend_from_slice(&1.0f32.to_le_bytes());
    hedr.extend_from_slice(&1u32.to_le_bytes());
    hedr.extend_from_slice(&0x800u32.to_le_bytes());
    let mut body = sub(b"HEDR", &hedr);
    for m in masters {
        body.extend_from_slice(&sub(b"MAST", &cstr(m)));
        body.extend_from_slice(&sub(b"DATA", &[0u8; 8]));
    }
    rec(b"TES4", 0, if masters.is_empty() { 1 } else { 0 }, &body)
}

fn build_tes4_world(plugins: &[Plugin]) -> (GameData, FormStore, RefTable) {
    let schema_dir = fnv_esm::schema::schema_dir_for(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas"),
        fnv_esm::HeaderFormat::Tes4,
    );
    let schema = Schema::load_dir(&schema_dir).expect("schema");
    let lo = LoadOrder::new(plugins).expect("load order");
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let table = FunctionTable::builtin().expect("builtin fn table");
    let catalog: serde_json::Value =
        serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).expect("fn json");
    let data = GameData::build(&lo, &schema, table, &catalog, &refs);
    (data, forms, refs)
}

fn push_bstring(out: &mut Vec<u8>, s: &str) {
    out.push((s.len() + 1) as u8);
    out.extend_from_slice(s.as_bytes());
    out.push(0);
}

fn build_synthetic_ess_with_quests(records: &[(u32, u32, &[u8])]) -> Vec<u8> {
    let mut b = Vec::new();
    // File header
    b.extend_from_slice(b"TES4SAVEGAME");
    b.push(0); // major
    b.push(125); // minor
    b.extend_from_slice(&[0u8; 16]); // exeTime (SYSTEMTIME)
    // Save header
    b.extend_from_slice(&125u32.to_le_bytes()); // headerVersion
    let hdr_size_pos = b.len();
    b.extend_from_slice(&0u32.to_le_bytes()); // saveHeaderSize placeholder
    let hdr_start = b.len();
    b.extend_from_slice(&1u32.to_le_bytes()); // saveNum
    push_bstring(&mut b, "Tester"); // pcName
    b.extend_from_slice(&1u16.to_le_bytes()); // pcLevel
    push_bstring(&mut b, "TestCell"); // pcLocation
    b.extend_from_slice(&1.0f32.to_le_bytes()); // gameDays
    b.extend_from_slice(&1000u32.to_le_bytes()); // gameTicks
    b.extend_from_slice(&[0u8; 16]); // gameTime
    b.extend_from_slice(&8u32.to_le_bytes()); // screenshot size = 8 + 3*0*0
    b.extend_from_slice(&0u32.to_le_bytes()); // width
    b.extend_from_slice(&0u32.to_le_bytes()); // height
    let hdr_size = (b.len() - hdr_start) as u32;
    b[hdr_size_pos..hdr_size_pos + 4].copy_from_slice(&hdr_size.to_le_bytes());
    // Plugins table (no NUL byte on plugin names in TES4 .ess)
    b.push(1);
    let plug = b"Oblivion.esm";
    b.push(plug.len() as u8);
    b.extend_from_slice(plug);
    // Global section
    let form_ids_offset_pos = b.len();
    b.extend_from_slice(&0u32.to_le_bytes()); // formIdsOffset placeholder
    b.extend_from_slice(&(records.len() as u32).to_le_bytes()); // recordsNum
    b.extend_from_slice(&0u32.to_le_bytes()); // nextObjectId
    b.extend_from_slice(&0u32.to_le_bytes()); // worldId
    b.extend_from_slice(&0i32.to_le_bytes()); // worldX
    b.extend_from_slice(&0i32.to_le_bytes()); // worldY
    b.extend_from_slice(&0x0000_0F00u32.to_le_bytes()); // pcLocationCell
    b.extend_from_slice(&[0u8; 12]); // pcLocationXYZ
    b.extend_from_slice(&0u16.to_le_bytes()); // globalsNum
    // Post-global sized blocks (tesClass, processes, specEvent, weather)
    b.extend_from_slice(&0u16.to_le_bytes()); // tesClassSize
    b.extend_from_slice(&0u16.to_le_bytes()); // processesSize
    b.extend_from_slice(&0u16.to_le_bytes()); // specEventSize
    b.extend_from_slice(&0u16.to_le_bytes()); // weatherSize
    b.extend_from_slice(&0u32.to_le_bytes()); // playerCombatCount
    b.extend_from_slice(&0u32.to_le_bytes()); // createdNum
    b.extend_from_slice(&0u16.to_le_bytes()); // quickKeysSize
    b.extend_from_slice(&0u16.to_le_bytes()); // reticleDataSize
    b.extend_from_slice(&0u16.to_le_bytes()); // interfaceDataSize
    b.extend_from_slice(&0u16.to_le_bytes()); // regionsSize
    // Change records
    for &(fid, flags, payload) in records {
        b.extend_from_slice(&fid.to_le_bytes());
        b.push(59); // TES4 QUST change record form type (EssFormType::Qust)
        b.extend_from_slice(&flags.to_le_bytes());
        b.push(0); // version
        b.extend_from_slice(&(payload.len() as u16).to_le_bytes());
        b.extend_from_slice(payload);
    }
    // tempEffects (empty: u32 byte length)
    b.extend_from_slice(&0u32.to_le_bytes());
    let fi_off = b.len() as u32;
    b[form_ids_offset_pos..form_ids_offset_pos + 4].copy_from_slice(&fi_off.to_le_bytes());
    b.extend_from_slice(&0u32.to_le_bytes()); // formIdsNum
    b.extend_from_slice(&0u32.to_le_bytes()); // worldSpacesNum
    b
}

#[test]
fn b132_b133_b134_b135_tes4_end_to_end_controls() {
    let mut m0 = tes4_header(&[]);
    let mgef_body = [sub(b"EDID", &cstr("CUDI"))].concat();
    m0.extend_from_slice(&grup(b"MGEF", &rec(b"MGEF", 0x0000_0100, 0, &mgef_body)));
    let base_pack = [sub(b"EDID", &cstr("BasePack")), sub(b"PKDT", &[0, 0, 0, 0])].concat();
    m0.extend_from_slice(&grup(b"PACK", &rec(b"PACK", 0x0000_0500, 0, &base_pack)));

    let mut m1 = tes4_header(&["Oblivion.esm"]);
    let mut enit = [0u8; 16];
    enit[0..4].copy_from_slice(&3u32.to_le_bytes()); // Apparel
    let ench_body = [
        sub(b"EDID", &cstr("SynthEnch")),
        sub(b"ENIT", &enit),
        sub(b"EFID", b"CUDI"),
        sub(b"EFIT", &[0u8; 24]),
    ]
    .concat();
    m1.extend_from_slice(&grup(b"ENCH", &rec(b"ENCH", 0x0100_0100, 0, &ench_body)));
    m1.extend_from_slice(&grup(
        b"ARMO",
        &rec(b"ARMO", 0x0100_0200, 0, &[sub(b"EDID", &cstr("SynthArmo")), sub(b"ENAM", &0x0100_0100u32.to_le_bytes())].concat()),
    ));
    m1.extend_from_slice(&grup(
        b"CLOT",
        &rec(b"CLOT", 0x0100_0201, 0, &[sub(b"EDID", &cstr("SynthClot")), sub(b"ENAM", &0x0100_0100u32.to_le_bytes())].concat()),
    ));
    m1.extend_from_slice(&grup(
        b"WEAP",
        &rec(b"WEAP", 0x0100_0202, 0, &[sub(b"EDID", &cstr("SynthWeap")), sub(b"ENAM", &0x0100_0100u32.to_le_bytes())].concat()),
    ));
    m1.extend_from_slice(&grup(
        b"SGST",
        &rec(b"SGST", 0x0100_0300, 0, &[sub(b"EDID", &cstr("SynthSigil")), sub(b"EFID", b"CUDI"), sub(b"EFIT", &[0u8; 24])].concat()),
    ));
    let spel_group = [
        rec(b"SPEL", 0x0006_4C9D, 0, &sub(b"EDID", &cstr("UnrelatedName"))),
        rec(b"SPEL", 0x0100_0600, 0, &[sub(b"EDID", &cstr("RenamedBlessing")), sub(b"EFID", b"CUDI"), sub(b"EFIT", &[0u8; 24])].concat()),
    ]
    .concat();
    m1.extend_from_slice(&grup(b"SPEL", &spel_group));
    m1.extend_from_slice(&grup(b"PACK", &rec(b"PACK", 0x0000_0500, 0x0000_0020, &[])));

    let mut acbs = [0u8; 16];
    let crea_flags: u32 = (1 << 4) | (1 << 5) | (1 << 6) | (1 << 18); // Swims | Flies | Walks | NoCombatInWater
    acbs[0..4].copy_from_slice(&crea_flags.to_le_bytes());
    let mut crea_data = [0u8; 17];
    crea_data[0] = 2; // Undead
    m1.extend_from_slice(&grup(
        b"CREA",
        &rec(b"CREA", 0x0100_0400, 0, &[sub(b"EDID", &cstr("SynthCrea")), sub(b"ACBS", &acbs), sub(b"DATA", &crea_data)].concat()),
    ));

    let p0 = Plugin::parse(&m0, "Oblivion.esm".into()).unwrap();
    let p1 = Plugin::parse(&m1, "Mod.esp".into()).unwrap();
    let (data, forms, refs) = build_tes4_world(&[p0, p1]);

    // B134: ENAM on ARMO, CLOT, WEAP remapped to global 0x0100_0100.
    assert_eq!(data.armor_enchantments.get(&FormId(0x0100_0200)), Some(&FormId(0x0100_0100)));
    assert_eq!(data.armor_enchantments.get(&FormId(0x0100_0201)), Some(&FormId(0x0100_0100)));
    assert_eq!(data.armor_enchantments.get(&FormId(0x0100_0202)), Some(&FormId(0x0100_0100)));
    assert!(data.effect_items.contains_key(&FormId(0x0100_0300)), "SGST must reach decoder");
    assert!(!data.package_defs.contains_key(&FormId(0x0000_0500)), "DELETED PACK must be removed");

    // B135: CREA raw ACBS flags + DATA[0] creature type.
    let crea = data.actors.get(&FormId(0x0100_0400)).expect("CREA decoded");
    assert!(crea.swims && crea.flies && crea.walks && crea.no_combat_in_water);
    assert_eq!(crea.creature_type, Some(2));

    let world = World::new(&forms, &refs, SimConfig::default());
    let mut game = Game::new(&data, world, GameConfig::default());
    assert!(game.is_oblivion());
    assert_eq!(game.object_effect(FormId(0x0100_0201)), Some(FormId(0x0100_0100)));

    // B132: Fame / Infamy / Encumbrance via GetActorValue.
    game.player.oblivion = Some(fnv_game::oblivion_rpg::OblivionCharacterState {
        health: 10.0,
        max_health: 100.0,
        ..Default::default()
    });
    game.oblivion_scripts.fame = 17;
    game.oblivion_scripts.infamy = 5;
    let av_ctx = |opcode: u16, quest: Option<FormId>| Ctx {
        unit: std::sync::Arc::from("test"),
        opcode,
        on: Some(FormId::PLAYER_REF),
        self_ref: None,
        action_ref: None,
        quest,
        inst: None,
        in_condition: false,
    };
    assert_eq!(game.call_function(&av_ctx(0x100E, None), &[ArgValue::Enum(0x4000 | 38)]), Value::Num(17.0));
    assert_eq!(game.call_function(&av_ctx(0x100E, None), &[ArgValue::Enum(0x4000 | 39)]), Value::Num(5.0));
    assert_eq!(game.call_function(&av_ctx(0x100E, None), &[ArgValue::Enum(0x4000 | 11)]), Value::Num(0.0));

    // B133: ShowMap preserves DisablePlayerControls holds.
    let quest = FormId(0x0003_0001);
    let marker = FormId(0x0003_0002);
    game.player.controls_disabled = [true; 7];
    game.call_function(&av_ctx(0x1055, Some(quest)), &[ArgValue::Value(Value::Ref(marker.0)), ArgValue::Value(Value::Num(1.0))]);
    assert!(game.player.map_markers.contains(&marker));
    assert!(game.player.travel_markers.contains(&marker));
    assert!(game.player.controls_disabled[0], "ShowMap must not lift DisablePlayerControls");

    // B133: Scripted Cast cures strictly on winning CUDI effect (never ID or name).
    let cast_ctx = av_ctx(fnv_script::oblivion::OP_CAST, None);
    game.call_function(&cast_ctx, &[ArgValue::Value(Value::Ref(0x0006_4C9D)), ArgValue::Value(Value::Ref(FormId::PLAYER_REF.0))]);
    assert!(!game.oblivion_scripts.pending_disease_cure, "removed CUDI must suppress cure");
    assert!((game.player.oblivion.as_ref().unwrap().health - 10.0).abs() < 1e-4);

    game.call_function(&cast_ctx, &[ArgValue::Value(Value::Ref(0x0100_0600)), ArgValue::Value(Value::Ref(FormId::PLAYER_REF.0))]);
    assert!(game.oblivion_scripts.pending_disease_cure, "renamed CUDI spell must still cure");
}

#[test]
fn b131_ess_convert_preserves_absent_flags_and_skips_undeclared_locals() {
    let mut m0 = tes4_header(&[]);
    let cell_body = [sub(b"EDID", &cstr("TestCell")), sub(b"DATA", &[1u8])].concat();
    m0.extend_from_slice(&grup(b"CELL", &rec(b"CELL", 0x0000_0F00, 0, &cell_body)));
    let p0 = Plugin::parse(&m0, "Oblivion.esm".into()).unwrap();
    let (data, forms, refs) = build_tes4_world(&[p0]);
    let world = World::new(&forms, &refs, SimConfig::default());

    // Quest 1 (0x1001): absent flags + 1 undeclared script local var (0x0800_0000 = CHANGE_QUST_SCRIPT_VARS)
    let mut vars_payload = vec![1u8, 0u8, 0u8]; // count=1, pad=0
    vars_payload.extend_from_slice(&[0xFF, 0xFF, 0x00, 0x00]); // raw prefix
    vars_payload.extend_from_slice(&42.0f64.to_le_bytes());
    // Quest 2 (0x1002): explicit flags=0x00 (CHANGE_QUST_FLAGS = 0x0000_0004)
    // Quest 3 (0x1003): explicit flags=0x03 (completed+running) + stage 30 completed (CHANGE_QUST_STAGES = 0x1000_0000)
    let q3_payload = vec![0x03, 1, 30, 0x01, 0];
    let bytes = build_synthetic_ess_with_quests(&[
        (0x0000_1001, 0x0800_0000, &vars_payload),
        (0x0000_1002, 0x0000_0004, &[0x00]),
        (0x0000_1003, 0x1000_0004, &q3_payload),
    ]);
    // B131: H1 + H2 thorough checks below in dedicated tests.
    let mut ess = parse_ess_save(&bytes, Some("b131.ess"), &["Oblivion.esm"]).unwrap();
    let res = ess_to_game_snapshot(&ess, &data, world, &EssConvertOptions::default()).unwrap();
    assert_eq!(res.report.quest_vars_applied, 0);
    assert_eq!(res.report.quest_vars_unresolved, 1);
    assert!(!res.snapshot.quests.contains_key(&FormId(0x0000_1001)), "absent flags must not force running=false");
    assert!(
        !res.snapshot.instances.iter().any(|(k, _)| *k == InstKey::Quest { quest: FormId(0x0000_1001) }),
        "unverified raw locals must not create bogus instance"
    );
    assert!(!res.snapshot.quests[&FormId(0x0000_1002)].running);
    assert!(res.snapshot.quests[&FormId(0x0000_1003)].running);
    assert!(res.snapshot.quests[&FormId(0x0000_1003)].completed);
    assert_eq!(res.snapshot.quests[&FormId(0x0000_1003)].current_stage, Some(30));

    // Also verify raw unverified ordinal coincidence with a real script is still skipped.
    ess.quests[0].verified_script_vars = vec![EssQuestScriptVar {
        slot: 1,
        value: EssScriptVarValue::Int(7),
    }];
    let world2 = World::new(&forms, &refs, SimConfig::default());
    let res2 = ess_to_game_snapshot(&ess, &data, world2, &EssConvertOptions::default()).unwrap();
    assert_eq!(res2.report.quest_vars_applied, 0);
    assert_eq!(res2.report.quest_vars_unresolved, 2);
}

fn fnv_rec(sig: &[u8; 4], id: u32, flags: u32, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(24 + body.len());
    out.extend_from_slice(sig);
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&id.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(body);
    out
}

fn fnv_grup(label: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(24 + body.len());
    out.extend_from_slice(b"GRUP");
    out.extend_from_slice(&((24 + body.len()) as u32).to_le_bytes());
    out.extend_from_slice(label);
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(body);
    out
}

fn fnv_header(masters: &[&str]) -> Vec<u8> {
    let mut hedr = Vec::new();
    hedr.extend_from_slice(&1.34f32.to_le_bytes());
    hedr.extend_from_slice(&1u32.to_le_bytes());
    hedr.extend_from_slice(&0x800u32.to_le_bytes());
    let mut body = sub(b"HEDR", &hedr);
    for m in masters {
        body.extend_from_slice(&sub(b"MAST", &cstr(m)));
        body.extend_from_slice(&sub(b"DATA", &[0u8; 8]));
    }
    fnv_rec(b"TES4", 0, if masters.is_empty() { 1 } else { 0 }, &body)
}

fn build_scpt(id: u32, edid: &str, vars: &[(u32, u8, &str)], source: &str) -> Vec<u8> {
    // TES4 SCPT: EDID, SCHR (20 bytes: unused, ref_count, compiled_size, var_count, script_type),
    // SLSD + SCVR pairs, SCTX.
    let mut body = sub(b"EDID", &cstr(edid));
    let mut schr = [0u8; 20];
    schr[12..16].copy_from_slice(&(vars.len() as u32).to_le_bytes());
    schr[16..20].copy_from_slice(&1u32.to_le_bytes()); // Quest script type
    body.extend_from_slice(&sub(b"SCHR", &schr));
    for &(idx, vtype, name) in vars {
        let mut slsd = [0u8; 24];
        slsd[0..4].copy_from_slice(&idx.to_le_bytes());
        slsd[16] = vtype; // 0 = float/ref, 1 = int (TES4 SLSD flags/type)
        body.extend_from_slice(&sub(b"SLSD", &slsd));
        body.extend_from_slice(&sub(b"SCVR", &cstr(name)));
    }
    body.extend_from_slice(&sub(b"SCTX", source.as_bytes()));
    rec(b"SCPT", id, 0, &body)
}

#[test]
fn b131_h1_stage_only_and_truncated_ess_preserve_startup_quests() {
    let mut m0 = tes4_header(&[]);
    m0.extend_from_slice(&grup(
        b"CELL",
        &rec(b"CELL", 0x0000_0F00, 0, &[sub(b"EDID", &cstr("TestCell")), sub(b"DATA", &[1u8])].concat()),
    ));
    let scpt = build_scpt(0x0000_2000, "StartupQScript", &[(1, 1, "ticks")], "scn StartupQScript\nshort ticks\nBegin GameMode\nset ticks to ticks + 1\nEnd\n");
    m0.extend_from_slice(&grup(b"SCPT", &scpt));
    let mk_qust = |id: u32, edid: &str| {
        let mut body = sub(b"EDID", &cstr(edid));
        body.extend_from_slice(&sub(b"DATA", &[0x01, 0x00])); // Start Game Enabled
        body.extend_from_slice(&sub(b"SCRI", &0x0000_2000u32.to_le_bytes()));
        rec(b"QUST", id, 0, &body)
    };
    let q_group = [
        mk_qust(0x0000_1010, "QStageOnly"),
        mk_qust(0x0000_1011, "QTruncStages"),
        mk_qust(0x0000_1012, "QStop"),
        mk_qust(0x0000_1013, "QDoneRunning"),
        mk_qust(0x0000_1014, "QStopTrunc"),
    ]
    .concat();
    m0.extend_from_slice(&grup(b"QUST", &q_group));

    let p0 = Plugin::parse(&m0, "Oblivion.esm".into()).unwrap();
    let (data, forms, refs) = build_tes4_world(&[p0]);

    // (a) No flags + completed stage 10 -> stays running=true
    let stage_only = vec![1u8, 10, 0x01, 0];
    // (b) Declares 2 stages, truncates after 1 -> rejected atomically, stays running=true
    let trunc_stages = vec![2u8, 10, 0x01, 0];
    // (c) Explicit flags=0 -> stopped
    let stop_only = vec![0x00u8];
    // (d) Explicit flags=3 -> completed + running
    let done_running = vec![0x03u8, 1, 20, 0x01, 0];
    // (e) Valid flags=0 followed by truncated stage list -> rejected atomically (NOT stopped!)
    let stop_trunc = vec![0x00u8, 2, 10, 0x01, 0];

    let bytes = build_synthetic_ess_with_quests(&[
        (0x0000_1010, 0x1000_0000, &stage_only),
        (0x0000_1011, 0x1000_0000, &trunc_stages),
        (0x0000_1012, 0x0000_0004, &stop_only),
        (0x0000_1013, 0x1000_0004, &done_running),
        (0x0000_1014, 0x1000_0004, &stop_trunc),
    ]);
    let ess = parse_ess_save(&bytes, Some("h1.ess"), &["Oblivion.esm"]).unwrap();
    assert!(
        ess.warnings.iter().any(|w| w.code == EssWarningCode::SkippedChangeRecordPayload),
        "truncated payloads must warn"
    );

    let conv = ess_to_game_snapshot(&ess, &data, World::new(&forms, &refs, SimConfig::default()), &EssConvertOptions::default()).unwrap();
    let world = World::restore(&forms, &refs, &conv.snapshot.sim).unwrap();
    let mut restored = Game::restore(&data, world, GameConfig::default(), &conv.snapshot).unwrap();

    assert!(restored.quest_state(FormId(0x0000_1010)).running, "stage-only startup quest must stay running");
    assert_eq!(restored.quest_state(FormId(0x0000_1010)).current_stage, Some(10));
    assert!(restored.quest_state(FormId(0x0000_1011)).running, "truncated stages must not suppress startup");
    assert!(!restored.quest_state(FormId(0x0000_1012)).running, "explicit flags=0 must stop");
    assert!(restored.quest_state(FormId(0x0000_1013)).running);
    assert!(restored.quest_state(FormId(0x0000_1013)).completed);
    assert!(restored.quest_state(FormId(0x0000_1014)).running, "flags=0 + truncated stages must be rejected atomically");

    // First natural tick + second cold restore preserve running states.
    restored.tick();
    let snap2 = restored.snapshot();
    let world2 = World::restore(&forms, &refs, &snap2.sim).unwrap();
    let restored2 = Game::restore(&data, world2, GameConfig::default(), &snap2).unwrap();
    assert!(restored2.quest_state(FormId(0x0000_1010)).running);
    assert!(!restored2.quest_state(FormId(0x0000_1012)).running);
    assert!(restored2.quest_state(FormId(0x0000_1013)).completed);
    assert!(restored2.quest_state(FormId(0x0000_1014)).running);
}

#[test]
fn b131_h2_verified_sparse_typed_locals_and_script_binding() {
    let mut m0 = tes4_header(&[]);
    m0.extend_from_slice(&grup(
        b"CELL",
        &rec(b"CELL", 0x0000_0F00, 0, &[sub(b"EDID", &cstr("TestCell")), sub(b"DATA", &[1u8])].concat()),
    ));
    let scpt = build_scpt(
        0x0000_2001,
        "TypedQScript",
        &[(1, 1, "counter"), (7, 0, "ratio"), (9, 0, "targetRef"), (11, 1, "zeroFlag")],
        "scn TypedQScript\nshort counter\nfloat ratio\nref targetRef\nshort zeroFlag\n",
    );
    m0.extend_from_slice(&grup(b"SCPT", &scpt));
    let mut qbody = sub(b"EDID", &cstr("TypedQuest"));
    qbody.extend_from_slice(&sub(b"DATA", &[0x01, 0x00]));
    qbody.extend_from_slice(&sub(b"SCRI", &0x0000_2001u32.to_le_bytes()));
    m0.extend_from_slice(&grup(b"QUST", &rec(b"QUST", 0x0000_1020, 0, &qbody)));

    // Pad plugin at slot 0x01, target mod shifted from save index 1 -> installed index 2.
    let m1 = tes4_header(&["Oblivion.esm"]);
    let m2 = tes4_header(&["Oblivion.esm"]);
    let p0 = Plugin::parse(&m0, "Oblivion.esm".into()).unwrap();
    let p1 = Plugin::parse(&m1, "Pad.esp".into()).unwrap();
    let p2 = Plugin::parse(&m2, "Shifted.esp".into()).unwrap();
    let (data, forms, refs) = build_tes4_world(&[p0, p1, p2]);

    // Raw payload has 3 segments at ordinals 0,1,2 — coincident ordinal 1 must stay UNRESOLVED!
    let mut raw_vars = vec![3u8, 0u8, 0u8];
    for val in [11.0f64, 19.75f64, 33.0f64] {
        raw_vars.extend_from_slice(&0u32.to_le_bytes());
        raw_vars.extend_from_slice(&val.to_le_bytes());
    }
    let bytes = build_synthetic_ess_with_quests(&[(0x0000_1020, 0x0800_0000, &raw_vars)]);
    let mut ess = parse_ess_save(&bytes, Some("h2.ess"), &["Oblivion.esm"]).unwrap();
    ess.header.plugins = vec!["Oblivion.esm".into(), "Shifted.esp".into()];
    // Attach verified typed locals in arbitrary order (including sparse slot 7, remapped ref, zero, float->int norm).
    ess.quests[0].verified_script_vars = vec![
        EssQuestScriptVar { slot: 11, value: EssScriptVarValue::Int(0) },
        EssQuestScriptVar { slot: 7, value: EssScriptVarValue::Float(19.75) },
        EssQuestScriptVar { slot: 9, value: EssScriptVarValue::Ref(0x0100_0ABC) },
        EssQuestScriptVar { slot: 1, value: EssScriptVarValue::Float(5.9) },
        EssQuestScriptVar { slot: 99, value: EssScriptVarValue::Int(1) }, // undeclared -> unresolved
    ];
    let opts = EssConvertOptions {
        plugins: vec![
            fnv_save::PluginEntry { name: "Oblivion.esm".into(), size: 0 },
            fnv_save::PluginEntry { name: "Pad.esp".into(), size: 0 },
            fnv_save::PluginEntry { name: "Shifted.esp".into(), size: 0 },
        ],
        include_thumbnail: false,
    };
    let conv = ess_to_game_snapshot(&ess, &data, World::new(&forms, &refs, SimConfig::default()), &opts).unwrap();
    assert_eq!(conv.report.quest_vars_applied, 4);
    assert_eq!(conv.report.quest_vars_unresolved, 4); // 3 raw unverified ordinals + 1 undeclared slot 99

    let world = World::restore(&forms, &refs, &conv.snapshot.sim).unwrap();
    let mut restored = Game::restore(&data, world, GameConfig::default(), &conv.snapshot).unwrap();
    let key = InstKey::Quest { quest: FormId(0x0000_1020) };
    let inst = restored.instances.get(&key).expect("quest instance created");
    assert_eq!(inst.script, Some(FormId(0x0000_2001)), "compiled owning script must be bound");
    assert_eq!(restored.var(key, 1), Value::Num(5.0), "Int local must truncate float");
    assert_eq!(restored.var(key, 7), Value::Num(19.75));
    assert_eq!(restored.var(key, 9), Value::Ref(0x0200_0ABC), "Ref local must remap across load order");
    assert_eq!(restored.var(key, 11), Value::Num(0.0));

    // Confirm VM GetQuestVariable (opcode 0x104F) reads the restored values cleanly.
    let gqv_ctx = Ctx {
        unit: std::sync::Arc::from("test"),
        opcode: 0x104F,
        on: None,
        self_ref: None,
        action_ref: None,
        quest: None,
        inst: None,
        in_condition: true,
    };
    assert_eq!(
        restored.call_function(&gqv_ctx, &[ArgValue::Value(Value::Ref(0x0000_1020)), ArgValue::Value(Value::Num(7.0))]),
        Value::Num(19.75)
    );
}

#[test]
fn b132_h3_npc_encumbrance_reads_via_getav_info_and_pack() {
    let mut m0 = tes4_header(&[]);
    let cell_body = [sub(b"EDID", &cstr("TestCell")), sub(b"DATA", &[1u8])].concat();
    let npc_body = [sub(b"EDID", &cstr("CarrierNpc")), sub(b"ACBS", &[0u8; 16])].concat();
    let mut misc_data = [0u8; 8];
    misc_data[4..8].copy_from_slice(&2.5f32.to_le_bytes()); // weight = 2.5
    let misc_body = [sub(b"EDID", &cstr("HeavyStone")), sub(b"DATA", &misc_data)].concat();
    // CTDA: GetActorValue (0x000E) Encumbrance (11) == 5.0
    let mut ctda = [0u8; 24];
    ctda[0] = 0x00; // ==
    ctda[4..8].copy_from_slice(&5.0f32.to_le_bytes());
    ctda[8..10].copy_from_slice(&0x000Eu16.to_le_bytes());
    ctda[12..14].copy_from_slice(&11u16.to_le_bytes());
    let pack_body = [sub(b"EDID", &cstr("CarryPack")), sub(b"PKDT", &[0, 0, 0, 0]), sub(b"CTDA", &ctda)].concat();
    let info_body = [sub(b"CTDA", &ctda)].concat();
    let dial_body = sub(b"EDID", &cstr("TestTopic"));
    let dial_grup = [rec(b"DIAL", 0x0000_0700, 0, &dial_body), grup(&0x0000_0700u32.to_le_bytes(), &rec(b"INFO", 0x0000_0701, 0, &info_body))].concat();
    let mut placed = Vec::new();
    placed.extend_from_slice(&sub(b"NAME", &0x0000_0300u32.to_le_bytes()));
    placed.extend_from_slice(&sub(b"DATA", &[0u8; 24]));
    let cell_label = 0x0000_0F00u32.to_le_bytes();
    let cell_children = [
        rec(b"CELL", 0x0000_0F00, 0, &cell_body),
        grup_typed(&cell_label, 6, &grup_typed(&cell_label, 8, &rec(b"ACHR", 0x0000_0301, 0, &placed))),
    ]
    .concat();

    m0.extend_from_slice(&grup(b"NPC_", &rec(b"NPC_", 0x0000_0300, 0, &npc_body)));
    m0.extend_from_slice(&grup(b"MISC", &rec(b"MISC", 0x0000_0400, 0, &misc_body)));
    m0.extend_from_slice(&grup(b"PACK", &rec(b"PACK", 0x0000_0500, 0, &pack_body)));
    m0.extend_from_slice(&grup(b"DIAL", &dial_grup));
    m0.extend_from_slice(&grup(b"CELL", &cell_children));

    let p0 = Plugin::parse(&m0, "Oblivion.esm".into()).unwrap();
    let (data, forms, refs) = build_tes4_world(&[p0]);
    let world = World::new(&forms, &refs, SimConfig::default());
    let mut game = Game::new(&data, world, GameConfig::default());
    let npc = FormId(0x0000_0301);
    let stone = FormId(0x0000_0400);
    let get_ctx = Ctx {
        unit: std::sync::Arc::from("test"),
        opcode: 0x100E,
        on: Some(npc),
        self_ref: None,
        action_ref: None,
        quest: None,
        inst: None,
        in_condition: false,
    };

    // Before carrying items: weight == 0
    assert_eq!(game.call_function(&get_ctx, &[ArgValue::Enum(0x4000 | 11)]), Value::Num(0.0));
    assert!(!game.eval_conditions(&data.infos[&FormId(0x0000_0701)].conditions, Some(npc), None, "INFO")[0].passed);
    assert!(!game.eval_conditions(&data.package_defs[&FormId(0x0000_0500)].conditions, Some(npc), None, "PACK")[0].passed);

    // After adding 2 x 2.5 = 5.0 weight: GetAV, INFO, and PACK all see 5.0
    game.world.add_item(npc, stone, 2).unwrap();
    assert_eq!(game.call_function(&get_ctx, &[ArgValue::Enum(0x4000 | 11)]), Value::Num(5.0));
    assert!(game.eval_conditions(&data.infos[&FormId(0x0000_0701)].conditions, Some(npc), None, "INFO")[0].passed);
    assert!(game.eval_conditions(&data.package_defs[&FormId(0x0000_0500)].conditions, Some(npc), None, "PACK")[0].passed);
    // Non-player Fame/Infamy remain 0.0
    assert_eq!(game.call_function(&get_ctx, &[ArgValue::Enum(0x4000 | 38)]), Value::Num(0.0));
    assert_eq!(game.call_function(&get_ctx, &[ArgValue::Enum(0x4000 | 39)]), Value::Num(0.0));

    // After removing 1 stone: weight == 2.5 -> == 5.0 fails again
    game.world.remove_item(npc, stone, 1).unwrap();
    assert_eq!(game.call_function(&get_ctx, &[ArgValue::Enum(0x4000 | 11)]), Value::Num(2.5));
    assert!(!game.eval_conditions(&data.infos[&FormId(0x0000_0701)].conditions, Some(npc), None, "INFO")[0].passed);
}

#[test]
fn b134_h4_deleted_pack_is_tes4_only() {
    let mut f0 = fnv_header(&[]);
    let base_pack = [sub(b"EDID", &cstr("BaseFnvPack")), sub(b"PKDT", &[0u8; 12])].concat();
    f0.extend_from_slice(&fnv_grup(b"PACK", &fnv_rec(b"PACK", 0x0000_0500, 0, &base_pack)));
    let mut f1 = fnv_header(&["FalloutNV.esm"]);
    f1.extend_from_slice(&fnv_grup(b"PACK", &fnv_rec(b"PACK", 0x0000_0500, 0x0000_0020, &[])));

    let p0 = Plugin::parse(&f0, "FalloutNV.esm".into()).unwrap();
    let p1 = Plugin::parse(&f1, "Patch.esp".into()).unwrap();
    let schema_dir = fnv_esm::schema::schema_dir_for(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas"),
        fnv_esm::HeaderFormat::Fallout,
    );
    let schema = Schema::load_dir(&schema_dir).expect("fnv schema");
    let fnv_plugins = [p0, p1];
    let lo = LoadOrder::new(&fnv_plugins).expect("fnv load order");
    let refs = RefTable::build(&lo, &schema);
    let table = FunctionTable::builtin().expect("fn table");
    let catalog: serde_json::Value = serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).expect("fn json");
    let fnv_data = GameData::build(&lo, &schema, table, &catalog, &refs);
    assert!(fnv_data.package_defs.contains_key(&FormId(0x0000_0500)), "Fallout DELETED PACK behavior must stay unchanged");
}

#[test]
fn b134_m1_tes4_clot_enchantment_effect_text_and_equip_modifier() {
    let mut m0 = tes4_header(&[]);
    let cell_body = [sub(b"EDID", &cstr("TestCell")), sub(b"DATA", &[1u8])].concat();
    let npc_body = [sub(b"EDID", &cstr("PlayerBase")), sub(b"ACBS", &[0u8; 16])].concat();
    m0.extend_from_slice(&grup(b"NPC_", &rec(b"NPC_", 0x0000_0007, 0, &npc_body)));
    m0.extend_from_slice(&grup(b"CELL", &rec(b"CELL", 0x0000_0F00, 0, &cell_body)));
    // FOAT: Fortify Attribute (recover=0x2)
    let mut foat_data = [0u8; 44];
    foat_data[0..4].copy_from_slice(&0x02u32.to_le_bytes()); // RECOVER
    m0.extend_from_slice(&grup(
        b"MGEF",
        &[
            rec(b"MGEF", 0x0000_0100, 0, &[sub(b"EDID", &cstr("FOAT")), sub(b"DATA", &foat_data)].concat()),
            rec(b"MGEF", 0x0000_0101, 0, &sub(b"EDID", &cstr("CUDI"))),
        ]
        .concat(),
    ));
    let mut m1 = tes4_header(&["Oblivion.esm"]);
    let mut enit = [0u8; 16];
    enit[0..4].copy_from_slice(&3u32.to_le_bytes()); // Apparel
    let mut efit_str = [0u8; 24];
    efit_str[0..4].copy_from_slice(b"FOAT");
    efit_str[4..8].copy_from_slice(&5u32.to_le_bytes()); // magnitude = 5
    efit_str[20..24].copy_from_slice(&0i32.to_le_bytes()); // TES4 AV 0 = Strength
    let ench_str = [sub(b"EDID", &cstr("StrEnch")), sub(b"ENIT", &enit), sub(b"EFID", b"FOAT"), sub(b"EFIT", &efit_str)].concat();
    let ench_cudi = [sub(b"EDID", &cstr("CudiEnch")), sub(b"ENIT", &enit), sub(b"EFID", b"CUDI"), sub(b"EFIT", &[0u8; 24])].concat();
    m1.extend_from_slice(&grup(
        b"ENCH",
        &[rec(b"ENCH", 0x0100_0100, 0, &ench_str), rec(b"ENCH", 0x0100_0101, 0, &ench_cudi)].concat(),
    ));
    let mut bmdt = [0u8; 8];
    bmdt[0..4].copy_from_slice(&0x0000_0004u32.to_le_bytes()); // upper body biped slot
    let clot_str = [sub(b"EDID", &cstr("StrShirt")), sub(b"BMDT", &bmdt), sub(b"ENAM", &0x0100_0100u32.to_le_bytes())].concat();
    let clot_cudi = [sub(b"EDID", &cstr("CudiShirt")), sub(b"BMDT", &bmdt), sub(b"ENAM", &0x0100_0101u32.to_le_bytes())].concat();
    m1.extend_from_slice(&grup(
        b"CLOT",
        &[rec(b"CLOT", 0x0100_0200, 0, &clot_str), rec(b"CLOT", 0x0100_0201, 0, &clot_cudi)].concat(),
    ));

    let p0 = Plugin::parse(&m0, "Oblivion.esm".into()).unwrap();
    let p1 = Plugin::parse(&m1, "ClothMod.esp".into()).unwrap();
    let (data, forms, refs) = build_tes4_world(&[p0, p1]);
    let world = World::new(&forms, &refs, SimConfig::default());
    let mut game = Game::new(&data, world, GameConfig::default());
    game.player.oblivion = Some(fnv_game::oblivion_rpg::OblivionCharacterState::default());
    let clot = FormId(0x0100_0200);
    let non_value_clot = FormId(0x0100_0201);
    let str_code = fnv_game::oblivion_rpg::OblivionAv::Attribute(fnv_game::oblivion_rpg::OblivionAttribute::Strength).to_game_av_code();

    assert_eq!(game.item_effect_text(FormId::PLAYER_REF, clot), "Strength +5");
    assert_eq!(game.item_effect_text(FormId::PLAYER_REF, non_value_clot), "");

    let before = fnv_game::functions::inspect_actor_value(&game, FormId::PLAYER_REF, str_code).unwrap();
    game.world.add_item(FormId::PLAYER_REF, clot, 1).unwrap();
    game.world.equip(FormId::PLAYER_REF, clot).unwrap();
    game.sync_worn(FormId::PLAYER_REF);
    let equipped = fnv_game::functions::inspect_actor_value(&game, FormId::PLAYER_REF, str_code).unwrap();
    assert!((equipped - (before + 5.0)).abs() < 1e-4, "expected +5 Strength, got {before} -> {equipped}");

    game.world.unequip(FormId::PLAYER_REF, clot).unwrap();
    game.sync_worn(FormId::PLAYER_REF);
    let after = fnv_game::functions::inspect_actor_value(&game, FormId::PLAYER_REF, str_code).unwrap();
    assert!((after - before).abs() < 1e-4, "expected Strength restored, got {before} -> {after}");
}

#[test]
fn b131_c3_overlimit_vars_and_compiled_gamemode_startup_ticks() {
    struct NoNames;
    impl fnv_script::compile::Env for NoNames {
        fn form(&self, _: &str) -> Option<fnv_script::compile::FormInfo> { None }
        fn info(&self, _: u32) -> Option<fnv_script::compile::FormInfo> { None }
        fn editor_id(&self, _: u32) -> Option<String> { None }
        fn local_form(&self, _: u32) -> Option<u32> { None }
        fn script_vars(&self, _: u32) -> Option<Vec<fnv_script::VarDecl>> { None }
    }
    let src = "scn StartupQScript\nshort ticks\nBegin GameMode\nset ticks to ticks + 1\nEnd\n";
    let compiled = fnv_script::compile::compile(src, &FunctionTable::builtin().unwrap(), &NoNames, None);
    assert!(compiled.errors().next().is_none(), "{:?}", compiled.diags);

    let mut scpt_body = sub(b"EDID", &cstr("StartupQScript"));
    let mut schr = [0u8; 20];
    schr[8..12].copy_from_slice(&(compiled.bytes.len() as u32).to_le_bytes());
    schr[12..16].copy_from_slice(&1u32.to_le_bytes()); // 1 local var
    schr[16..18].copy_from_slice(&1u16.to_le_bytes()); // Quest script type
    schr[18..20].copy_from_slice(&1u16.to_le_bytes()); // Enabled flag
    scpt_body.extend_from_slice(&sub(b"SCHR", &schr));
    let mut slsd = [0u8; 24];
    slsd[0..4].copy_from_slice(&1u32.to_le_bytes());
    slsd[16] = 1; // short / int
    scpt_body.extend_from_slice(&sub(b"SLSD", &slsd));
    scpt_body.extend_from_slice(&sub(b"SCVR", &cstr("ticks")));
    scpt_body.extend_from_slice(&sub(b"SCDA", &compiled.bytes));
    scpt_body.extend_from_slice(&sub(b"SCTX", src.as_bytes()));

    let mut m0 = tes4_header(&[]);
    m0.extend_from_slice(&grup(
        b"CELL",
        &rec(b"CELL", 0x0000_0F00, 0, &[sub(b"EDID", &cstr("TestCell")), sub(b"DATA", &[1u8])].concat()),
    ));
    m0.extend_from_slice(&grup(b"SCPT", &rec(b"SCPT", 0x0000_2010, 0, &scpt_body)));
    let mk_qust = |id: u32, edid: &str| {
        let mut body = sub(b"EDID", &cstr(edid));
        body.extend_from_slice(&sub(b"DATA", &[0x01, 0x00])); // Start Game Enabled
        body.extend_from_slice(&sub(b"SCRI", &0x0000_2010u32.to_le_bytes()));
        rec(b"QUST", id, 0, &body)
    };
    let q_group = [
        mk_qust(0x0000_1030, "QStageOnly"),
        mk_qust(0x0000_1031, "QExplicitStop"),
        mk_qust(0x0000_1032, "QOverLimitShort"),
        mk_qust(0x0000_1033, "QOverLimitFull"),
        mk_qust(0x0000_1034, "QExactLimitStop"),
    ]
    .concat();
    m0.extend_from_slice(&grup(b"QUST", &q_group));

    let p0 = Plugin::parse(&m0, "Oblivion.esm".into()).unwrap();
    let (data, forms, refs) = build_tes4_world(&[p0]);

    let mk_vars_stop = |declared: u16, present: usize| {
        let mut d = vec![0x00u8]; // explicit stop
        d.extend_from_slice(&declared.to_le_bytes());
        d.push(0); // pad
        for i in 0..present {
            d.extend_from_slice(&0u32.to_le_bytes());
            d.extend_from_slice(&(i as f64).to_le_bytes());
        }
        d
    };
    let stage_only = vec![1u8, 30, 0x01, 0];
    let stop_only = vec![0x00u8];
    let over_short = mk_vars_stop(4097, 4096);
    let over_full = mk_vars_stop(4097, 4097);
    let exact_stop = mk_vars_stop(4096, 4096);

    let bytes = build_synthetic_ess_with_quests(&[
        (0x0000_1030, 0x1000_0000, &stage_only),
        (0x0000_1031, 0x0000_0004, &stop_only),
        (0x0000_1032, 0x0800_0004, &over_short),
        (0x0000_1033, 0x0800_0004, &over_full),
        (0x0000_1034, 0x0800_0004, &exact_stop),
    ]);
    let ess = parse_ess_save(&bytes, Some("c3_h1.ess"), &["Oblivion.esm"]).unwrap();
    assert_eq!(
        ess.warnings.iter().filter(|w| w.code == EssWarningCode::SkippedChangeRecordPayload).count(),
        2,
        "only over-limit short and over-limit full must emit parse warnings"
    );

    let cfg = GameConfig { frame_seconds: 0.1, ..Default::default() };
    let conv = ess_to_game_snapshot(&ess, &data, World::new(&forms, &refs, SimConfig::default()), &EssConvertOptions::default()).unwrap();
    let world = World::restore(&forms, &refs, &conv.snapshot.sim).unwrap();
    let mut restored = Game::restore(&data, world, cfg, &conv.snapshot).unwrap();

    let ticks_of = |g: &Game<'_>, q: u32| g.var(InstKey::Quest { quest: FormId(q) }, 1).num();
    for q in [0x0000_1030, 0x0000_1031, 0x0000_1032, 0x0000_1033, 0x0000_1034] {
        assert_eq!(ticks_of(&restored, q), 0.0, "no duplicate startup tick on restore for {q:#x}");
    }
    assert_eq!(restored.quest_state(FormId(0x0000_1030)).current_stage, Some(30));

    for _ in 0..51 {
        restored.tick();
    }
    assert_eq!(ticks_of(&restored, 0x0000_1030), 1.0, "stage-only startup quest must tick");
    assert_eq!(ticks_of(&restored, 0x0000_1031), 0.0, "explicit stop must stay 0");
    assert_eq!(ticks_of(&restored, 0x0000_1032), 1.0, "over-limit short must not stop quest");
    assert_eq!(ticks_of(&restored, 0x0000_1033), 1.0, "over-limit complete must not stop quest");
    assert_eq!(ticks_of(&restored, 0x0000_1034), 0.0, "exact-limit explicit stop must stay 0");

    // Cold JSON snapshot round-trip preserves counts with no duplicate startup action.
    let json = serde_json::to_vec(&restored.snapshot()).unwrap();
    let snap2: fnv_game::game::GameSnapshot = serde_json::from_slice(&json).unwrap();
    let world2 = World::restore(&forms, &refs, &snap2.sim).unwrap();
    let mut restored2 = Game::restore(&data, world2, cfg, &snap2).unwrap();
    assert_eq!(ticks_of(&restored2, 0x0000_1030), 1.0);
    assert_eq!(ticks_of(&restored2, 0x0000_1031), 0.0);
    assert_eq!(ticks_of(&restored2, 0x0000_1032), 1.0);
    assert_eq!(ticks_of(&restored2, 0x0000_1033), 1.0);
    assert_eq!(ticks_of(&restored2, 0x0000_1034), 0.0);

    for _ in 0..51 {
        restored2.tick();
    }
    assert_eq!(ticks_of(&restored2, 0x0000_1030), 2.0);
    assert_eq!(ticks_of(&restored2, 0x0000_1031), 0.0);
    assert_eq!(ticks_of(&restored2, 0x0000_1032), 2.0);
    assert_eq!(ticks_of(&restored2, 0x0000_1033), 2.0);
    assert_eq!(ticks_of(&restored2, 0x0000_1034), 0.0);
}

#[test]
fn b134_c3_fixed_vital_mgef_ignores_efit_selector_and_updates_pool() {
    use fnv_game::oblivion_rpg::{OblivionAttribute, OblivionAv, OblivionCharacterState};

    let mut m0 = tes4_header(&[]);
    let cell_body = [sub(b"EDID", &cstr("TestCell")), sub(b"DATA", &[1u8])].concat();
    let npc_body = [sub(b"EDID", &cstr("PlayerBase")), sub(b"ACBS", &[0u8; 16])].concat();
    m0.extend_from_slice(&grup(b"NPC_", &rec(b"NPC_", 0x0000_0007, 0, &npc_body)));
    m0.extend_from_slice(&grup(b"CELL", &rec(b"CELL", 0x0000_0F00, 0, &cell_body)));

    let mut recover_data = [0u8; 44];
    recover_data[0..4].copy_from_slice(&0x02u32.to_le_bytes()); // RECOVER
    m0.extend_from_slice(&grup(
        b"MGEF",
        &[
            rec(b"MGEF", 0x0000_0110, 0, &[sub(b"EDID", &cstr("FOHE")), sub(b"DATA", &recover_data)].concat()),
            rec(b"MGEF", 0x0000_0111, 0, &[sub(b"EDID", &cstr("FOSP")), sub(b"DATA", &recover_data)].concat()),
            rec(b"MGEF", 0x0000_0112, 0, &[sub(b"EDID", &cstr("FOFA")), sub(b"DATA", &recover_data)].concat()),
        ]
        .concat(),
    ));

    let mut m1 = tes4_header(&["Oblivion.esm"]);
    let mut enit = [0u8; 16];
    enit[0..4].copy_from_slice(&3u32.to_le_bytes()); // Apparel
    let mut bmdt = [0u8; 8];
    bmdt[0..4].copy_from_slice(&0x0000_0004u32.to_le_bytes()); // upper body biped slot

    let cases: [(&[u8; 4], u32, i32, &str, OblivionAv); 6] = [
        (b"FOHE", 9, 0, "Health +9", OblivionAv::Health),
        (b"FOHE", 9, 4, "Health +9", OblivionAv::Health),
        (b"FOSP", 11, 0, "Magicka +11", OblivionAv::Magicka),
        (b"FOSP", 11, 4, "Magicka +11", OblivionAv::Magicka),
        (b"FOFA", 13, 0, "Fatigue +13", OblivionAv::Fatigue),
        (b"FOFA", 13, 4, "Fatigue +13", OblivionAv::Fatigue),
    ];
    let mut enchs = Vec::new();
    let mut clots = Vec::new();
    for (idx, &(sig, mag, raw_av, _text, _av)) in cases.iter().enumerate() {
        let ench_id = 0x0100_0100 + idx as u32;
        let clot_id = 0x0100_0200 + idx as u32;
        let mut efit = [0u8; 24];
        efit[0..4].copy_from_slice(sig);
        efit[4..8].copy_from_slice(&mag.to_le_bytes());
        efit[20..24].copy_from_slice(&raw_av.to_le_bytes());
        enchs.extend_from_slice(&rec(
            b"ENCH",
            ench_id,
            0,
            &[sub(b"EDID", &cstr(&format!("Ench{idx}"))), sub(b"ENIT", &enit), sub(b"EFID", sig), sub(b"EFIT", &efit)].concat(),
        ));
        clots.extend_from_slice(&rec(
            b"CLOT",
            clot_id,
            0,
            &[sub(b"EDID", &cstr(&format!("Clot{idx}"))), sub(b"BMDT", &bmdt), sub(b"ENAM", &ench_id.to_le_bytes())].concat(),
        ));
    }
    m1.extend_from_slice(&grup(b"ENCH", &enchs));
    m1.extend_from_slice(&grup(b"CLOT", &clots));

    let p0 = Plugin::parse(&m0, "Oblivion.esm".into()).unwrap();
    let p1 = Plugin::parse(&m1, "VitalMod.esp".into()).unwrap();
    let (data, forms, refs) = build_tes4_world(&[p0, p1]);
    let world = World::new(&forms, &refs, SimConfig::default());
    let mut game = Game::new(&data, world, GameConfig::default());
    game.player.oblivion = Some(OblivionCharacterState {
        attributes: [40; 8],
        health: 80.0,
        max_health: 100.0,
        magicka: 50.0,
        fatigue: 100.0,
        ..Default::default()
    });

    let str_code = OblivionAv::Attribute(OblivionAttribute::Strength).to_game_av_code();
    let spd_code = OblivionAv::Attribute(OblivionAttribute::Speed).to_game_av_code();
    for (idx, &(sig, mag, raw_av, expected_text, target_av)) in cases.iter().enumerate() {
        let clot = FormId(0x0100_0200 + idx as u32);
        let label = format!("{} (efit_av={raw_av})", std::str::from_utf8(sig).unwrap());
        assert_eq!(game.item_effect_text(FormId::PLAYER_REF, clot), expected_text, "{label}");

        let target_code = target_av.to_game_av_code();
        let vital_before = fnv_game::functions::inspect_actor_value(&game, FormId::PLAYER_REF, target_code).unwrap();
        let str_before = fnv_game::functions::inspect_actor_value(&game, FormId::PLAYER_REF, str_code).unwrap();
        let spd_before = fnv_game::functions::inspect_actor_value(&game, FormId::PLAYER_REF, spd_code).unwrap();

        game.world.add_item(FormId::PLAYER_REF, clot, 1).unwrap();
        game.world.equip(FormId::PLAYER_REF, clot).unwrap();
        game.sync_worn(FormId::PLAYER_REF);
        let vital_eq = fnv_game::functions::inspect_actor_value(&game, FormId::PLAYER_REF, target_code).unwrap();
        let str_eq = fnv_game::functions::inspect_actor_value(&game, FormId::PLAYER_REF, str_code).unwrap();
        let spd_eq = fnv_game::functions::inspect_actor_value(&game, FormId::PLAYER_REF, spd_code).unwrap();
        assert!((vital_eq - (vital_before + f64::from(mag))).abs() < 1e-4, "{label}: {vital_before} -> {vital_eq}");
        assert!((str_eq - str_before).abs() < 1e-4, "{label} must not touch Strength: {str_before} -> {str_eq}");
        assert!((spd_eq - spd_before).abs() < 1e-4, "{label} must not touch Speed: {spd_before} -> {spd_eq}");

        game.world.unequip(FormId::PLAYER_REF, clot).unwrap();
        game.sync_worn(FormId::PLAYER_REF);
        let vital_after = fnv_game::functions::inspect_actor_value(&game, FormId::PLAYER_REF, target_code).unwrap();
        assert!((vital_after - vital_before).abs() < 1e-4, "{label} unequip restore: {vital_before} -> {vital_after}");
    }
}

#[test]
fn b134_c4_fortified_vital_damage_restore_and_cold_reload() {
    use fnv_game::oblivion_rpg::{OblivionAv, OblivionCharacterState};

    let mut m0 = tes4_header(&[]);
    let cell_body = [sub(b"EDID", &cstr("TestCell")), sub(b"DATA", &[1u8])].concat();
    let npc_body = [sub(b"EDID", &cstr("PlayerBase")), sub(b"ACBS", &[0u8; 16])].concat();
    m0.extend_from_slice(&grup(b"NPC_", &rec(b"NPC_", 0x0000_0007, 0, &npc_body)));
    m0.extend_from_slice(&grup(b"CELL", &rec(b"CELL", 0x0000_0F00, 0, &cell_body)));
    let mut recover_data = [0u8; 44];
    recover_data[0..4].copy_from_slice(&0x02u32.to_le_bytes()); // RECOVER
    m0.extend_from_slice(&grup(
        b"MGEF",
        &[
            rec(b"MGEF", 0x0000_0110, 0, &[sub(b"EDID", &cstr("FOHE")), sub(b"DATA", &recover_data)].concat()),
            rec(b"MGEF", 0x0000_0111, 0, &[sub(b"EDID", &cstr("FOSP")), sub(b"DATA", &recover_data)].concat()),
            rec(b"MGEF", 0x0000_0112, 0, &[sub(b"EDID", &cstr("FOFA")), sub(b"DATA", &recover_data)].concat()),
        ]
        .concat(),
    ));

    // Insert unrelated plugin at slot 1 so the garment plugin lands at global slot 2.
    let m_pad = tes4_header(&["Oblivion.esm"]);
    let mut m2 = tes4_header(&["Oblivion.esm"]);
    let mut enit = [0u8; 16];
    enit[0..4].copy_from_slice(&3u32.to_le_bytes()); // Apparel
    let mut bmdt = [0u8; 8];
    bmdt[0..4].copy_from_slice(&0x0000_0004u32.to_le_bytes()); // upper body biped slot
    let specs: [(&[u8; 4], u32, OblivionAv); 3] = [
        (b"FOHE", 9, OblivionAv::Health),
        (b"FOSP", 11, OblivionAv::Magicka),
        (b"FOFA", 13, OblivionAv::Fatigue),
    ];
    let mut enchs = Vec::new();
    let mut clots = Vec::new();
    for (idx, &(sig, mag, _av)) in specs.iter().enumerate() {
        let ench_id = 0x0200_0100 + idx as u32;
        let clot_id = 0x0200_0200 + idx as u32;
        let mut efit = [0u8; 24];
        efit[0..4].copy_from_slice(sig);
        efit[4..8].copy_from_slice(&mag.to_le_bytes());
        efit[20..24].copy_from_slice(&6i32.to_le_bytes()); // unrelated selector (Personality)
        enchs.extend_from_slice(&rec(
            b"ENCH",
            ench_id,
            0,
            &[sub(b"EDID", &cstr(&format!("C4Ench{idx}"))), sub(b"ENIT", &enit), sub(b"EFID", sig), sub(b"EFIT", &efit)].concat(),
        ));
        clots.extend_from_slice(&rec(
            b"CLOT",
            clot_id,
            0,
            &[sub(b"EDID", &cstr(&format!("C4Clot{idx}"))), sub(b"BMDT", &bmdt), sub(b"ENAM", &ench_id.to_le_bytes())].concat(),
        ));
    }
    m2.extend_from_slice(&grup(b"ENCH", &enchs));
    m2.extend_from_slice(&grup(b"CLOT", &clots));

    let p0 = Plugin::parse(&m0, "Oblivion.esm".into()).unwrap();
    let p1 = Plugin::parse(&m_pad, "Pad.esp".into()).unwrap();
    let p2 = Plugin::parse(&m2, "VitalC4.esp".into()).unwrap();
    let (data, forms, refs) = build_tes4_world(&[p0, p1, p2]);

    for synchronized in [true, false] {
        for (idx, &(sig, mag, av)) in specs.iter().enumerate() {
            let label = format!("{} sync={synchronized}", std::str::from_utf8(sig).unwrap());
            let mut game = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
            let mut obl = OblivionCharacterState {
                attributes: [40; 8],
                max_health: 100.0,
                health: 100.0,
                ..Default::default()
            };
            obl.magicka = obl.max_magicka();
            obl.fatigue = obl.max_fatigue();
            let code = av.to_game_av_code();
            let max_val = f64::from(match av {
                OblivionAv::Health => obl.max_health,
                OblivionAv::Magicka => obl.max_magicka(),
                OblivionAv::Fatigue => obl.max_fatigue(),
                _ => unreachable!(),
            });
            if !synchronized {
                match av {
                    OblivionAv::Health => obl.health = 3.0,
                    OblivionAv::Magicka => obl.magicka = 3.0,
                    OblivionAv::Fatigue => obl.fatigue = 3.0,
                    _ => unreachable!(),
                }
            }
            game.player.oblivion = Some(obl);
            if synchronized {
                fnv_game::functions::add_actor_value_damage(&mut game, FormId::PLAYER_REF, code, max_val - 3.0);
            }

            let get_av = |g: &mut Game<'_>| {
                let ctx = Ctx {
                    unit: std::sync::Arc::from("test"),
                    opcode: 0x100E,
                    on: Some(FormId::PLAYER_REF),
                    self_ref: None,
                    action_ref: None,
                    quest: None,
                    inst: None,
                    in_condition: false,
                };
                g.call_function(&ctx, &[ArgValue::Enum(code)]).num()
            };
            let dmg_av = |g: &mut Game<'_>, amt: f64| {
                let ctx = Ctx {
                    unit: std::sync::Arc::from("test"),
                    opcode: 0x1181,
                    on: Some(FormId::PLAYER_REF),
                    self_ref: None,
                    action_ref: None,
                    quest: None,
                    inst: None,
                    in_condition: false,
                };
                g.call_function(&ctx, &[ArgValue::Enum(code), ArgValue::Value(Value::Num(amt))]);
            };
            let res_av = |g: &mut Game<'_>, amt: f64| {
                let ctx = Ctx {
                    unit: std::sync::Arc::from("test"),
                    opcode: 0x1182,
                    on: Some(FormId::PLAYER_REF),
                    self_ref: None,
                    action_ref: None,
                    quest: None,
                    inst: None,
                    in_condition: false,
                };
                g.call_function(&ctx, &[ArgValue::Enum(code), ArgValue::Value(Value::Num(amt))]);
            };

            let clot = FormId(0x0200_0200 + idx as u32);
            let fort = f64::from(mag);
            assert!((get_av(&mut game) - 3.0).abs() < 1e-4, "{label} baseline");

            game.world.add_item(FormId::PLAYER_REF, clot, 1).unwrap();
            game.world.equip(FormId::PLAYER_REF, clot).unwrap();
            game.sync_worn(FormId::PLAYER_REF);
            game.sync_worn(FormId::PLAYER_REF); // repeated sync must be idempotent
            assert!((get_av(&mut game) - (3.0 + fort)).abs() < 1e-4, "{label} fortified");

            // Damage across unfortified zero: 3 + fort -> fort - 2 -> fort - 3
            dmg_av(&mut game, 5.0);
            assert!((get_av(&mut game) - (fort - 2.0)).abs() < 1e-4, "{label} after -5");
            dmg_av(&mut game, 1.0);
            assert!((get_av(&mut game) - (fort - 3.0)).abs() < 1e-4, "{label} after -1");

            // Cold JSON snapshot/restore while damaged inside the fortified buffer.
            let snap_json = serde_json::to_vec(&game.snapshot()).unwrap();
            let snap: fnv_game::game::GameSnapshot = serde_json::from_slice(&snap_json).unwrap();
            let w_r = World::restore(&forms, &refs, &snap.sim).unwrap();
            let mut restored = Game::restore(&data, w_r, GameConfig::default(), &snap).unwrap();
            assert!((get_av(&mut restored) - (fort - 3.0)).abs() < 1e-4, "{label} after reload");

            // Restore 6 -> back to 3 + fort, then unequip -> 3, then -1 -> 2.
            res_av(&mut restored, 6.0);
            assert!((get_av(&mut restored) - (3.0 + fort)).abs() < 1e-4, "{label} after +6");
            restored.world.unequip(FormId::PLAYER_REF, clot).unwrap();
            restored.sync_worn(FormId::PLAYER_REF);
            assert!((get_av(&mut restored) - 3.0).abs() < 1e-4, "{label} after unequip");
            dmg_av(&mut restored, 1.0);
            assert!((get_av(&mut restored) - 2.0).abs() < 1e-4, "{label} after post-unequip -1");
        }
    }

    // Zero temporary bonus control: clamping at 0 never creates phantom temp_damage.
    let mut g0 = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
    g0.player.oblivion = Some(OblivionCharacterState { attributes: [40; 8], max_health: 100.0, health: 3.0, ..Default::default() });
    let mag_code = OblivionAv::Magicka.to_game_av_code();
    g0.player.oblivion.as_mut().unwrap().magicka = 3.0;
    fnv_game::functions::add_actor_value_damage(&mut g0, FormId::PLAYER_REF, mag_code, 5.0);
    assert!(
        g0.extra.get(&FormId::PLAYER_REF).is_none_or(|e| !e.obl_temp_damage.contains_key(&mag_code)),
        "zero temp must never create obl_temp_damage"
    );
    assert_eq!(fnv_game::functions::inspect_actor_value(&g0, FormId::PLAYER_REF, mag_code).unwrap(), 0.0);
}

#[test]
fn b134_c5_health_removal_reconciles_discarded_temp_damage() {
    use fnv_game::oblivion_rpg::{OblivionAv, OblivionCharacterState};

    let mut m0 = tes4_header(&[]);
    let cell_body = [sub(b"EDID", &cstr("TestCell")), sub(b"DATA", &[1u8])].concat();
    let npc_body = [sub(b"EDID", &cstr("PlayerBase")), sub(b"ACBS", &[0u8; 16])].concat();
    m0.extend_from_slice(&grup(b"NPC_", &rec(b"NPC_", 0x0000_0007, 0, &npc_body)));
    m0.extend_from_slice(&grup(b"CELL", &rec(b"CELL", 0x0000_0F00, 0, &cell_body)));
    let mut recover_data = [0u8; 44];
    recover_data[0..4].copy_from_slice(&0x02u32.to_le_bytes()); // RECOVER
    m0.extend_from_slice(&grup(
        b"MGEF",
        &rec(b"MGEF", 0x0000_0110, 0, &[sub(b"EDID", &cstr("FOHE")), sub(b"DATA", &recover_data)].concat()),
    ));

    let m_pad = tes4_header(&["Oblivion.esm"]);
    let mut m2 = tes4_header(&["Oblivion.esm"]);
    let mut enit = [0u8; 16];
    enit[0..4].copy_from_slice(&3u32.to_le_bytes()); // Apparel
    let mk_ench = |id: u32, edid: &str, mag: u32, raw_av: i32| {
        let mut efit = [0u8; 24];
        efit[0..4].copy_from_slice(b"FOHE");
        efit[4..8].copy_from_slice(&mag.to_le_bytes());
        efit[20..24].copy_from_slice(&raw_av.to_le_bytes());
        rec(
            b"ENCH",
            id,
            0,
            &[sub(b"EDID", &cstr(edid)), sub(b"ENIT", &enit), sub(b"EFID", b"FOHE"), sub(b"EFIT", &efit)].concat(),
        )
    };
    let mk_clot = |id: u32, edid: &str, biped: u32, ench_id: u32| {
        let mut bmdt = [0u8; 8];
        bmdt[0..4].copy_from_slice(&biped.to_le_bytes());
        rec(
            b"CLOT",
            id,
            0,
            &[sub(b"EDID", &cstr(edid)), sub(b"BMDT", &bmdt), sub(b"ENAM", &ench_id.to_le_bytes())].concat(),
        )
    };
    m2.extend_from_slice(&grup(
        b"ENCH",
        &[mk_ench(0x0200_0100, "Fort9", 9, 0), mk_ench(0x0200_0101, "Fort2", 2, 6)].concat(),
    ));
    m2.extend_from_slice(&grup(
        b"CLOT",
        &[
            mk_clot(0x0200_0200, "Shirt9", 0x0000_0004, 0x0200_0100), // upper body
            mk_clot(0x0200_0201, "Ring2", 0x0000_0100, 0x0200_0101),  // ring slot
        ]
        .concat(),
    ));

    let p0 = Plugin::parse(&m0, "Oblivion.esm".into()).unwrap();
    let p1 = Plugin::parse(&m_pad, "Pad.esp".into()).unwrap();
    let p2 = Plugin::parse(&m2, "HealthC5.esp".into()).unwrap();
    let (data, forms, refs) = build_tes4_world(&[p0, p1, p2]);
    let hp_code = OblivionAv::Health.to_game_av_code();
    let shirt9 = FormId(0x0200_0200);
    let ring2 = FormId(0x0200_0201);

    let get_hp = |g: &mut Game<'_>| {
        let ctx = Ctx {
            unit: std::sync::Arc::from("test"),
            opcode: 0x100E,
            on: Some(FormId::PLAYER_REF),
            self_ref: None,
            action_ref: None,
            quest: None,
            inst: None,
            in_condition: false,
        };
        g.call_function(&ctx, &[ArgValue::Enum(hp_code)]).num()
    };
    let dmg_hp = |g: &mut Game<'_>, amt: f64| {
        let ctx = Ctx {
            unit: std::sync::Arc::from("test"),
            opcode: 0x1181,
            on: Some(FormId::PLAYER_REF),
            self_ref: None,
            action_ref: None,
            quest: None,
            inst: None,
            in_condition: false,
        };
        g.call_function(&ctx, &[ArgValue::Enum(hp_code), ArgValue::Value(Value::Num(amt))]);
    };
    let res_hp = |g: &mut Game<'_>, amt: f64| {
        let ctx = Ctx {
            unit: std::sync::Arc::from("test"),
            opcode: 0x1182,
            on: Some(FormId::PLAYER_REF),
            self_ref: None,
            action_ref: None,
            quest: None,
            inst: None,
            in_condition: false,
        };
        g.call_function(&ctx, &[ArgValue::Enum(hp_code), ArgValue::Value(Value::Num(amt))]);
    };
    let new_player_game = |synchronized: bool| {
        let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
        g.player.oblivion = Some(OblivionCharacterState {
            attributes: [40; 8],
            max_health: 100.0,
            health: if synchronized { 100.0 } else { 3.0 },
            ..Default::default()
        });
        if synchronized {
            fnv_game::functions::add_actor_value_damage(&mut g, FormId::PLAYER_REF, hp_code, 97.0);
        }
        g
    };
    let reload = |g: &Game<'_>| {
        let json = serde_json::to_vec(&g.snapshot()).unwrap();
        let snap: fnv_game::game::GameSnapshot = serde_json::from_slice(&json).unwrap();
        Game::restore(&data, World::restore(&forms, &refs, &snap.sim).unwrap(), GameConfig::default(), &snap).unwrap()
    };

    // 1. Full removal while damaged inside obl_temp_damage, then cold reload, incremental heal, and re-equip.
    let mut full_seq = [Vec::new(), Vec::new()];
    let mut reequip_seq = [0.0f64; 2];
    for (i, sync) in [true, false].into_iter().enumerate() {
        let mut g = new_player_game(sync);
        g.world.add_item(FormId::PLAYER_REF, shirt9, 1).unwrap();
        g.world.equip(FormId::PLAYER_REF, shirt9).unwrap();
        g.sync_worn(FormId::PLAYER_REF);
        assert_eq!(get_hp(&mut g), 12.0);
        dmg_hp(&mut g, 5.0);
        dmg_hp(&mut g, 1.0);
        assert_eq!(get_hp(&mut g), 6.0);

        let mut g_post = reload(&g);
        g_post.world.unequip(FormId::PLAYER_REF, shirt9).unwrap();
        g_post.sync_worn(FormId::PLAYER_REF);
        g_post.sync_worn(FormId::PLAYER_REF);
        assert_eq!(get_hp(&mut g_post), 0.0);
        assert!(g_post.extra.get(&FormId::PLAYER_REF).is_none_or(|e| !e.obl_temp_damage.contains_key(&hp_code)));
        if sync {
            assert_eq!(g_post.extra[&FormId::PLAYER_REF].av_damage.get(&hp_code).copied().unwrap_or(0.0), 100.0);
        }

        // Branch A: cold reload after removal, then re-equip +9 -> must return 9.0.
        let mut g_reeq = reload(&g_post);
        g_reeq.world.equip(FormId::PLAYER_REF, shirt9).unwrap();
        g_reeq.sync_worn(FormId::PLAYER_REF);
        reequip_seq[i] = get_hp(&mut g_reeq);

        // Branch B: incremental RestoreAV 1 then RestoreAV 2 -> 1.0 then 3.0.
        res_hp(&mut g_post, 1.0);
        let after_1 = get_hp(&mut g_post);
        res_hp(&mut g_post, 2.0);
        let after_2 = get_hp(&mut g_post);
        full_seq[i] = vec![after_1, after_2];
    }
    assert_eq!(full_seq[0], vec![1.0, 3.0], "sync full removal incremental heal");
    assert_eq!(full_seq[0], full_seq[1], "sync and independent full removal must match");
    assert_eq!(reequip_seq, [9.0, 9.0], "re-equip +9 after cold reload must return 9");

    // 2. Partial removal order A: wear +9 & +2, damage 6, remove +9 first (leaving +2 < 3 temp_dmg).
    let mut order_a = [Vec::new(), Vec::new()];
    for (i, sync) in [true, false].into_iter().enumerate() {
        let mut g = new_player_game(sync);
        g.world.add_item(FormId::PLAYER_REF, shirt9, 1).unwrap();
        g.world.add_item(FormId::PLAYER_REF, ring2, 1).unwrap();
        g.world.equip(FormId::PLAYER_REF, shirt9).unwrap();
        g.world.equip(FormId::PLAYER_REF, ring2).unwrap();
        g.sync_worn(FormId::PLAYER_REF);
        assert_eq!(get_hp(&mut g), 14.0);
        dmg_hp(&mut g, 5.0);
        dmg_hp(&mut g, 1.0);
        assert_eq!(get_hp(&mut g), 8.0);
        g.world.unequip(FormId::PLAYER_REF, shirt9).unwrap();
        g.sync_worn(FormId::PLAYER_REF);
        let after_rem = get_hp(&mut g);
        if sync {
            assert_eq!(g.extra[&FormId::PLAYER_REF].av_damage.get(&hp_code).copied().unwrap_or(0.0), 102.0);
        }
        assert_eq!(g.extra[&FormId::PLAYER_REF].obl_temp_damage.get(&hp_code).copied().unwrap_or(0.0), 2.0);
        res_hp(&mut g, 1.0);
        let after_h1 = get_hp(&mut g);
        res_hp(&mut g, 2.0);
        let after_h2 = get_hp(&mut g);
        order_a[i] = vec![after_rem, after_h1, after_h2];
    }
    assert_eq!(order_a[0], vec![0.0, 1.0, 3.0], "remove +9 leaving +2");
    assert_eq!(order_a[0], order_a[1], "sync and independent order A must match");

    // 3. Partial removal order B: wear +9 & +2, damage 6, remove +2 first (leaving +9 > 3 temp_dmg).
    let mut order_b = [Vec::new(), Vec::new()];
    for (i, sync) in [true, false].into_iter().enumerate() {
        let mut g = new_player_game(sync);
        g.world.add_item(FormId::PLAYER_REF, shirt9, 1).unwrap();
        g.world.add_item(FormId::PLAYER_REF, ring2, 1).unwrap();
        g.world.equip(FormId::PLAYER_REF, shirt9).unwrap();
        g.world.equip(FormId::PLAYER_REF, ring2).unwrap();
        g.sync_worn(FormId::PLAYER_REF);
        dmg_hp(&mut g, 5.0);
        dmg_hp(&mut g, 1.0);
        g.world.unequip(FormId::PLAYER_REF, ring2).unwrap();
        g.sync_worn(FormId::PLAYER_REF);
        let after_rem = get_hp(&mut g);
        if sync {
            assert_eq!(g.extra[&FormId::PLAYER_REF].av_damage.get(&hp_code).copied().unwrap_or(0.0), 103.0);
        }
        assert_eq!(g.extra[&FormId::PLAYER_REF].obl_temp_damage.get(&hp_code).copied().unwrap_or(0.0), 3.0);
        res_hp(&mut g, 1.0);
        let after_h1 = get_hp(&mut g);
        res_hp(&mut g, 2.0);
        let after_h2 = get_hp(&mut g);
        order_b[i] = vec![after_rem, after_h1, after_h2];
    }
    assert_eq!(order_b[0], vec![6.0, 7.0, 9.0], "remove +2 leaving +9");
    assert_eq!(order_b[0], order_b[1], "sync and independent order B must match");
}
