//! Oblivion (TES4) OBScript dialect, override table, and empirical `SCDA` sweep tests.
//!
//! Real-install tests are gated behind `NVF_OBLIVION_DATA` (never hard-code machine paths).

use fnv_esm::{LoadOrder, Plugin};
use fnv_script::decode::{decode, decode_unit_with_dialect, decode_with_dialect, op, ScriptDialect};
use fnv_script::ir::{Arg, Stmt, FUNCTION_BLOCK};
use fnv_script::oblivion as obl;
use fnv_script::table::TrailerEnc;
use fnv_script::unit::{read_record, ReadIssues};
use fnv_script::FunctionTable;
use std::path::Path;

fn put16(b: &mut Vec<u8>, v: u16) {
    b.extend_from_slice(&v.to_le_bytes());
}

fn put32(b: &mut Vec<u8>, v: u32) {
    b.extend_from_slice(&v.to_le_bytes());
}

fn stmt(opcode: u16, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(4 + body.len());
    put16(&mut out, opcode);
    put16(&mut out, body.len() as u16);
    out.extend_from_slice(body);
    out
}

#[test]
fn fnv_builtin_table_has_zero_oblivion_collisions() {
    let fnv = FunctionTable::builtin().expect("FNV builtin table loads");
    assert!(fnv.get(0x1000).is_none(), "FNV must not define 0x1000");
    assert_eq!(fnv.get(0x1059).unwrap().name, "ShowMessage");
    assert_eq!(fnv.get(0x10DB).unwrap().name, "GetAnimAction");
    assert_eq!(fnv.get(0x10E0).unwrap().name, "GetVATSMode");
    assert!(fnv.get(0x10D9).is_none(), "FNV must not define 0x10D9");
    assert!(fnv.get(0x10E4).is_none(), "FNV must not define 0x10E4");
    assert!(fnv.get(0x10E5).is_none(), "FNV must not define 0x10E5");

    let ov = FunctionTable::oblivion_builtin().expect("Oblivion override table loads");
    assert_eq!(ov.get(obl::OP_MESSAGE_BOX).unwrap().name, "MessageBox");
    assert_eq!(
        ov.trailer(obl::OP_MESSAGE_BOX),
        [TrailerEnc::FormatVars, TrailerEnc::MessageBoxButtons]
    );
    assert_eq!(ov.get(obl::OP_MESSAGE).unwrap().name, "Message");
    assert_eq!(ov.trailer(obl::OP_MESSAGE), [TrailerEnc::FormatVars, TrailerEnc::Int32]);
    assert_eq!(ov.get(obl::OP_SHOW_CLASS_MENU).unwrap().name, "ShowClassMenu");
    assert_eq!(ov.get(obl::OP_SHOW_BIRTHSIGN_MENU).unwrap().name, "ShowBirthsignMenu");
    assert_eq!(ov.get(obl::OP_GET_IS_BIRTHSIGN).unwrap().name, "GetIsBirthsign");
    assert_eq!(ov.get(obl::OP_GET_IS_BIRTHSIGN).unwrap().condition_index, Some(obl::CTDA_GET_IS_BIRTHSIGN));
    assert_eq!(ov.get(obl::OP_GET_IS_CLASS).unwrap().name, "GetIsClass");
    assert_eq!(ov.get(obl::OP_GET_IS_CLASS).unwrap().condition_index, Some(obl::CTDA_GET_IS_CLASS));
    assert_eq!(ov.get(obl::OP_GET_PC_IS_CLASS_SPEC).unwrap().name, "GetPCIsClassSpecialization");
    assert_eq!(ov.get(obl::OP_GET_PC_IS_CLASS_SPEC).unwrap().condition_index, Some(obl::CTDA_GET_PC_IS_CLASS_SPEC));
    assert_eq!(ov.block_name(obl::ON_ALARM_BLOCK), Some("OnAlarm"));
    assert_eq!(ov.get(obl::OP_GET_PC_FAME).unwrap().name, "GetPCFame");
    assert_eq!(ov.get(obl::OP_SET_PC_FAME).unwrap().name, "SetPCFame");
    assert_eq!(ov.get(obl::OP_GET_PC_INFAMY).unwrap().name, "GetPCInfamy");
    assert_eq!(ov.get(obl::OP_SET_PC_INFAMY).unwrap().name, "SetPCInfamy");

    // W3.3 hidden collisions & P2 opcodes keep FNV table untouched.
    assert_eq!(fnv.get(0x1068).unwrap().name, "CreateDetectionEvent");
    assert_eq!(fnv.get(0x10AB).unwrap().name, "IgnoreCrime");
    assert_eq!(fnv.get(0x10C5).unwrap().name, "GetPCEnemyOfFaction");
    assert_eq!(fnv.get(0x116D).unwrap().name, "IsChild");
    assert!(fnv.get(0x1077).is_none(), "FNV must not define 0x1077");
    assert!(fnv.get(0x10F0).is_none(), "FNV must not define 0x10F0");
    assert!(fnv.get(0x1132).is_none(), "FNV must not define 0x1132");

    assert_eq!(ov.get(obl::OP_GET_PC_FACTION_STEAL).unwrap().name, "GetPCFactionSteal");
    assert_eq!(ov.get(obl::OP_GET_PC_FACTION_STEAL).unwrap().condition_index, Some(obl::CTDA_GET_PC_FACTION_STEAL));
    assert_eq!(ov.get(obl::OP_GET_PC_FACTION_ATTACK).unwrap().name, "GetPCFactionAttack");
    assert_eq!(ov.get(obl::OP_GET_PC_FACTION_ATTACK).unwrap().condition_index, Some(obl::CTDA_GET_PC_FACTION_ATTACK));
    assert_eq!(ov.get(obl::OP_GET_CRIME_KNOWN).unwrap().name, "GetCrimeKnown");
    assert_eq!(ov.get(obl::OP_IS_ACTOR_USING_A_TORCH).unwrap().name, "IsActorUsingATorch");
    assert_eq!(ov.get(obl::OP_SET_CLASS).unwrap().name, "SetClass");
    assert_eq!(ov.get(obl::OP_IS_PLAYER_IN_JAIL).unwrap().name, "IsPlayerInJail");
    assert_eq!(ov.get(obl::OP_IS_PLAYER_IN_JAIL).unwrap().condition_index, Some(obl::CTDA_IS_PLAYER_IN_JAIL));
    assert_eq!(ov.get(obl::OP_GET_PLAYER_IN_SE_WORLD).unwrap().name, "GetPlayerInSEWorld");
    assert_eq!(ov.get(obl::OP_GET_PLAYER_IN_SE_WORLD).unwrap().condition_index, Some(obl::CTDA_GET_PLAYER_IN_SE_WORLD));
    assert_eq!(ov.get(obl::OP_GET_DISEASE).unwrap().name, "GetDisease");
    assert_eq!(ov.get(obl::OP_IS_SHIELD_OUT).unwrap().name, "IsShieldOut");
    assert_eq!(ov.get(obl::OP_IS_YIELDING).unwrap().name, "IsYielding");
    assert_eq!(ov.get(obl::OP_GET_CRIME).unwrap().name, "GetCrime");
    assert_eq!(ov.get(obl::OP_GET_BRIBE_AMOUNT).unwrap().name, "GetBribeAmount");
    assert_eq!(ov.get(obl::OP_GET_INVESTMENT_GOLD).unwrap().name, "GetInvestmentGold");
    assert_eq!(ov.get(obl::OP_GET_LAST_PERSUASION).unwrap().name, "GetLastPersuasion");
    assert_eq!(ov.get(obl::OP_IS_CONTINUING_PACKAGE_PC_NEAR).unwrap().name, "IsContinuingPackagePCNear");
    assert_eq!(ov.get(obl::OP_GET_SERVICE_REFUSAL).unwrap().name, "GetServiceRefusal");

    // 1-for-1 JSON / Rust override parity check.
    let doc: serde_json::Value = serde_json::from_str(obl::OVERRIDES_JSON).expect("parse overrides json");
    let funcs = doc.get("functions").and_then(serde_json::Value::as_array).expect("functions array");
    for f in funcs {
        let raw = f.get("opcode").and_then(serde_json::Value::as_str).expect("opcode str");
        let code = u16::from_str_radix(raw.strip_prefix("0x").unwrap_or(raw), 16).expect("hex opcode");
        assert!(obl::is_override_opcode(code), "is_override_opcode missing JSON opcode 0x{code:04X}");
    }
    let rust_count = (0x1000u16..=0x1200).filter(|&op| obl::is_override_opcode(op)).count();
    assert_eq!(rust_count, funcs.len(), "Rust is_override_opcode count must match oblivion_overrides.json");
}

#[test]
fn decodes_oblivion_messagebox_message_and_menus_cleanly() {
    let table = FunctionTable::oblivion_builtin().unwrap();

    // 0x1000 MessageBox "Pick one %.0f" <var f1> "Yes" "No"
    let mut mb = Vec::new();
    let msg = b"Pick one %.0f";
    put16(&mut mb, 1);
    put16(&mut mb, msg.len() as u16);
    mb.extend_from_slice(msg);
    // 1 format var (local f1)
    put16(&mut mb, 1);
    mb.push(b'f');
    put16(&mut mb, 1);
    // 2 buttons: "Yes", "No"
    put16(&mut mb, 2);
    for btn in [&b"Yes"[..], &b"No"[..]] {
        put16(&mut mb, 1);
        put16(&mut mb, btn.len() as u16);
        mb.extend_from_slice(btn);
    }

    // 0x1059 Message "Hello %.0f" <var s2> <i32 0>
    let mut m = Vec::new();
    let mtxt = b"Hello %.0f";
    put16(&mut m, 1);
    put16(&mut m, mtxt.len() as u16);
    m.extend_from_slice(mtxt);
    put16(&mut m, 1);
    m.push(b's');
    put16(&mut m, 2);
    put32(&mut m, 0);

    let mut bytes = Vec::new();
    bytes.extend_from_slice(&stmt(obl::OP_MESSAGE_BOX, &mb));
    bytes.extend_from_slice(&stmt(obl::OP_MESSAGE, &m));
    bytes.extend_from_slice(&stmt(obl::OP_SHOW_BIRTHSIGN_MENU, &[]));
    bytes.extend_from_slice(&stmt(obl::OP_SHOW_CLASS_MENU, &[]));

    let d = decode_with_dialect(&bytes, &table, ScriptDialect::Oblivion);
    assert_eq!(d.report.raw_total(), 0, "issues: {:?}", d.report.issues);
    assert!(d.report.issues.is_empty(), "issues: {:?}", d.report.issues);
    assert_eq!(d.program.top.len(), 4);

    match &d.program.top[0] {
        Stmt::Call { call } => {
            assert_eq!(call.opcode, obl::OP_MESSAGE_BOX);
            assert_eq!(call.args.len(), 4);
            assert_eq!(call.args[0], Arg::String("Pick one %.0f".into()));
            assert!(matches!(&call.args[1], Arg::FormatVars(v) if v.len() == 1));
            assert_eq!(call.args[2], Arg::String("Yes".into()));
            assert_eq!(call.args[3], Arg::String("No".into()));
        }
        other => panic!("expected MessageBox call, got {other:?}"),
    }
    match &d.program.top[1] {
        Stmt::Call { call } => {
            assert_eq!(call.opcode, obl::OP_MESSAGE);
            assert_eq!(call.args.len(), 3);
            assert_eq!(call.args[0], Arg::String("Hello %.0f".into()));
            assert!(matches!(&call.args[1], Arg::FormatVars(v) if v.len() == 1));
            assert_eq!(call.args[2], Arg::Int32(0));
        }
        other => panic!("expected Message call, got {other:?}"),
    }
    assert!(matches!(&d.program.top[2], Stmt::Call { call } if call.opcode == obl::OP_SHOW_BIRTHSIGN_MENU && call.args.is_empty()));
    assert!(matches!(&d.program.top[3], Stmt::Call { call } if call.opcode == obl::OP_SHOW_CLASS_MENU && call.args.is_empty()));
}

#[test]
fn begin_0x000d_is_on_alarm_in_oblivion_and_function_block_in_fallout() {
    // Classic Oblivion `Begin OnAlarm 3 Player` payload: u16 count=2, n 3, r 4
    let mut alarm_params = Vec::new();
    put16(&mut alarm_params, 2);
    alarm_params.push(b'n');
    put32(&mut alarm_params, 3);
    alarm_params.push(b'r');
    put16(&mut alarm_params, 4);

    let end = stmt(op::END, &[]);
    let mut begin_body = Vec::new();
    put16(&mut begin_body, op::X_FUNCTION_BLOCK);
    put32(&mut begin_body, end.len() as u32);
    begin_body.extend_from_slice(&alarm_params);

    let mut bytes = stmt(op::BEGIN, &begin_body);
    bytes.extend_from_slice(&end);

    // Oblivion dialect: clean OnAlarm block with 2 decoded args, 0 issues.
    let obl_table = FunctionTable::oblivion_builtin().unwrap();
    let d_obl = decode_with_dialect(&bytes, &obl_table, ScriptDialect::Oblivion);
    assert_eq!(d_obl.report.raw_total(), 0, "issues: {:?}", d_obl.report.issues);
    assert!(d_obl.report.issues.is_empty(), "issues: {:?}", d_obl.report.issues);
    assert_eq!(d_obl.program.blocks.len(), 1);
    assert_eq!(d_obl.program.blocks[0].event, 0x000D);
    assert_ne!(d_obl.program.blocks[0].event, FUNCTION_BLOCK);
    assert_eq!(d_obl.program.blocks[0].params.as_ref().unwrap().len(), 2);

    // Fallout dialect: still routes 0x000D through xNVSE Begin Function validation (raw_params).
    let fnv_table = FunctionTable::builtin().unwrap();
    let d_fnv = decode(&bytes, &fnv_table);
    assert_eq!(d_fnv.report.raw_args, 1);
    assert!(d_fnv.report.issues.iter().any(|i| i.kind == "raw_params"));
}

const OFFICIAL_PLUGINS: &[&str] = &[
    "Oblivion.esm",
    "DLCShiveringIsles.esp",
    "Knights.esp",
    "DLCBattlehornCastle.esp",
    "DLCFrostcrag.esp",
    "DLCHorseArmor.esp",
    "DLCMehrunesRazor.esp",
    "DLCOrrery.esp",
    "DLCSpellTomes.esp",
    "DLCThievesDen.esp",
    "DLCVileLair.esp",
];

#[test]
fn env_gated_oblivion_all_scda_and_chargen_sweep() {
    let Ok(root) = std::env::var("NVF_OBLIVION_DATA") else {
        eprintln!("skipping env_gated_oblivion_all_scda_and_chargen_sweep (NVF_OBLIVION_DATA unset)");
        return;
    };
    let data_dir = Path::new(&root).join("Data");
    let schema_dir = fnv_esm::schema::schema_dir_for(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas"),
        fnv_esm::HeaderFormat::Tes4,
    );
    let schema = fnv_esm::Schema::load_dir(&schema_dir).expect("oblivion schema loads");
    let table = FunctionTable::oblivion_builtin().expect("oblivion table loads");

    let mut plugins = Vec::new();
    for name in OFFICIAL_PLUGINS {
        let path = data_dir.join(name);
        if path.exists() {
            plugins.push(Plugin::open(&path).unwrap_or_else(|e| panic!("open {name}: {e}")));
        }
    }
    assert!(!plugins.is_empty(), "no official Oblivion plugins found under {}", data_dir.display());
    let lo = LoadOrder::new(&plugins).expect("load order builds");

    let mut total_units = 0usize;
    let mut raw_stmts = 0usize;
    let mut begin_000d = 0usize;
    let mut chargen_quest_stages = 0usize;
    let mut chargen_script_ok = false;
    let mut chargen_script_unknown = 0usize;
    let mut chargen_stage_unknown = 0usize;
    let mut chargen_info_count = 0usize;
    let mut read_issues = ReadIssues::default();

    for (pi, p) in plugins.iter().enumerate() {
        for r in &lo.records[pi] {
            if !matches!(&r.header.sig, b"SCPT" | b"QUST" | b"INFO") {
                continue;
            }
            let Some(global) = lo.to_global(pi, r.header.form_id) else { continue };
            let units = read_record(r, &p.name, &|l| lo.to_global(pi, l), &schema, &mut read_issues);
            if p.name == "Oblivion.esm" && global == 0x0002_466E && &r.header.sig == b"QUST" {
                chargen_quest_stages = units.len();
            }
            for unit in &units {
                if unit.bytes.is_empty() {
                    continue;
                }
                total_units += 1;
                let dec = decode_unit_with_dialect(unit, &table, ScriptDialect::Oblivion);
                raw_stmts += dec.report.raw_statements;
                for blk in &dec.program.blocks {
                    if blk.event == 0x000D {
                        begin_000d += 1;
                    }
                }
                if p.name == "Oblivion.esm" && global == 0x0002_480B && &r.header.sig == b"SCPT" {
                    chargen_script_ok = dec.report.raw_total() == 0;
                    chargen_script_unknown = dec.report.issues.iter().filter(|i| i.kind == "unknown_opcode").count();
                }
                if p.name == "Oblivion.esm" && global == 0x0002_466E && &r.header.sig == b"QUST" {
                    chargen_stage_unknown += dec.report.issues.iter().filter(|i| i.kind == "unknown_opcode").count();
                }
            }
            if p.name == "Oblivion.esm" && &r.header.sig == b"INFO" {
                let mut is_cg = false;
                let _ = r.visit_subrecords(|sig, data| {
                    if sig == b"QSTI" && data.len() >= 4 && u32::from_le_bytes([data[0], data[1], data[2], data[3]]) == 0x0002_466E {
                        is_cg = true;
                    }
                });
                if is_cg {
                    chargen_info_count += 1;
                }
            }
        }
    }

    eprintln!(
        "Oblivion SCDA sweep: units={total_units} raw_stmts={raw_stmts} begin_0x000D={begin_000d} \
         cg_script_ok={chargen_script_ok} cg_script_unknown={chargen_script_unknown} \
         cg_stages={chargen_quest_stages} cg_stage_unknown={chargen_stage_unknown} cg_infos={chargen_info_count}"
    );
    assert!(total_units >= 10_000, "expected >= 10,000 compiled units, got {total_units}");
    assert_eq!(raw_stmts, 0, "expected 0 raw/unparsed statements across all official plugins");
    assert!(begin_000d >= 30, "expected >= 30 vanilla Begin OnAlarm (0x000D) blocks, got {begin_000d}");
    assert!(chargen_script_ok, "CharGenQuest (0x0002480B) must decode with 0 raw items");
    assert_eq!(chargen_script_unknown, 0, "CharGenQuest must have 0 unknown opcodes");
    assert_eq!(chargen_stage_unknown, 0, "CharacterGen stages must have 0 unknown opcodes");
    assert_eq!(chargen_info_count, 296, "expected 296 strict QSTI=0x0002466E INFO records");
}
