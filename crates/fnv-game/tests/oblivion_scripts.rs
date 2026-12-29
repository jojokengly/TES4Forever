//! Oblivion (TES4) OBScript & CTDA runtime parity tests, FNV zero-collision checks,
//! and env-gated headless `CharacterGen` (`0x0002466E`) execution smoke test.

use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_game::cond::{Cmp, Condition, Operand, RunOn};
use fnv_game::data::GameData;
use fnv_game::functions::Ctx;
use fnv_game::game::{Game, GameConfig};
use fnv_game::oblivion_rpg::{OblivionCharacterState, OblivionSpecialization};
use fnv_script::oblivion as obl;
use fnv_script::vm::{ArgValue, Value};
use fnv_script::FunctionTable;
use fnv_sim::{FormId, FormStore, RefTable, SimConfig, World};
use std::path::Path;
use std::sync::Arc;

fn tes4_plugin_bytes(header_format_tes4: bool) -> Vec<u8> {
    let mut hedr = Vec::new();
    hedr.extend_from_slice(&(if header_format_tes4 { 1.0f32 } else { 1.34f32 }).to_le_bytes());
    hedr.extend_from_slice(&0i32.to_le_bytes());
    hedr.extend_from_slice(&0x800u32.to_le_bytes());

    let mut payload = Vec::new();
    payload.extend_from_slice(b"HEDR");
    payload.extend_from_slice(&(hedr.len() as u16).to_le_bytes());
    payload.extend_from_slice(&hedr);

    let mut out = Vec::new();
    out.extend_from_slice(b"TES4");
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(&1u32.to_le_bytes()); // MASTER
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    if !header_format_tes4 {
        out.extend_from_slice(&15u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
    }
    out.extend_from_slice(&payload);
    out
}

fn synthetic_game_data(tes4: bool) -> (GameData, FormStore, RefTable) {
    let name = if tes4 { "Oblivion.esm" } else { "FalloutNV.esm" };
    let plugin = Plugin::parse(&tes4_plugin_bytes(tes4), name.into()).expect("parse synthetic plugin");
    let plugins = [plugin];
    let lo = LoadOrder::new(&plugins).expect("load order builds");
    let schema_dir = fnv_esm::schema::schema_dir_for(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas"),
        if tes4 { fnv_esm::HeaderFormat::Tes4 } else { fnv_esm::HeaderFormat::Fallout },
    );
    let schema = Schema::load_dir(&schema_dir).expect("schema loads");
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let table = FunctionTable::builtin().expect("builtin table");
    let functions: serde_json::Value = serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).unwrap();
    let data = GameData::build(&lo, &schema, table, &functions, &refs);
    (data, forms, refs)
}

fn test_ctx(opcode: u16) -> Ctx {
    Ctx {
        unit: Arc::from("test|oblivion"),
        opcode,
        on: None,
        self_ref: None,
        action_ref: None,
        quest: None,
        inst: None,
        in_condition: false,
    }
}

fn eval_one(g: &mut Game, c: Condition, label: &str) -> bool {
    g.eval_conditions(&[c], None, None, label).first().is_some_and(|r| r.passed)
}

#[test]
fn oblivion_messagebox_message_menus_and_ctda_224_228_229() {
    let (data, forms, refs) = synthetic_game_data(true);
    assert!(data.is_oblivion());
    let world = World::new(&forms, &refs, SimConfig::default());
    let mut g = Game::new(&data, world, GameConfig::default());

    let mage = FormId(0x0001_FD93);
    let warrior = FormId(0x0001_FD9D);
    let acrobat = FormId(0x0002_37A8);
    let barbarian = FormId(0x0002_3788);
    let obl_state = OblivionCharacterState {
        birthsign: Some(mage),
        class: Some(acrobat),
        specialization: OblivionSpecialization::Stealth,
        ..Default::default()
    };
    g.player.oblivion = Some(obl_state);

    // 0x1000 MessageBox opens a real interactive modal choice prompt (`pressed: None`)
    // instead of auto-clicking button 0; GetButtonPressed returns -1 until the player picks.
    let mb_args = vec![
        ArgValue::Str("Revise your character?".into()),
        ArgValue::Vars(vec![]),
        ArgValue::Str("Edit Race".into()),
        ArgValue::Str("Exit Sewers".into()),
    ];
    assert_eq!(g.call_function(&test_ctx(obl::OP_MESSAGE_BOX), &mb_args), Value::ZERO);
    assert_eq!(g.oblivion_scripts.messages.len(), 1);
    assert_eq!(g.oblivion_scripts.messages[0].text, "Revise your character?");
    assert_eq!(g.oblivion_scripts.messages[0].buttons, vec!["Edit Race", "Exit Sewers"]);
    assert!(g.oblivion_scripts.messages[0].is_box);
    assert!(g.front_box_state().is_some_and(|b| b.waiting()), "interactive MessageBox must wait for player choice");
    assert_eq!(g.call_function(&test_ctx(0x101F), &[]), Value::Num(-1.0), "GetButtonPressed returns -1 while waiting");
    g.set_front_box_button(1).expect("select button 1");
    g.close_menu();
    assert_eq!(g.call_function(&test_ctx(0x101F), &[]), Value::Num(1.0), "first GetButtonPressed returns chosen button 1");
    assert_eq!(g.call_function(&test_ctx(0x101F), &[]), Value::Num(-1.0), "second GetButtonPressed returns -1");

    // 0x1059 Message records text cleanly with no MESG FormID lookup.
    assert_eq!(
        g.call_function(&test_ctx(obl::OP_MESSAGE), &[ArgValue::Str("Button = 0".into()), ArgValue::Vars(vec![]), ArgValue::Int32(0)]),
        Value::ZERO
    );
    assert_eq!(g.oblivion_scripts.messages.len(), 2);
    assert!(!g.oblivion_scripts.messages[1].is_box);

    // 0x10DB ShowBirthsignMenu & 0x10D9 ShowClassMenu emit menu requests.
    assert_eq!(g.call_function(&test_ctx(obl::OP_SHOW_BIRTHSIGN_MENU), &[]), Value::ZERO);
    assert_eq!(g.call_function(&test_ctx(obl::OP_SHOW_CLASS_MENU), &[]), Value::ZERO);
    assert_eq!(g.oblivion_scripts.menu_requests, vec!["BirthsignMenu", "ClassMenu"]);

    // CTDA 224 (GetIsBirthsign), 228 (GetIsClass), 229 (GetPCIsClassSpecialization).
    let cond = |func, p1| Condition {
        cmp: Cmp::Eq,
        or: false,
        run_on: RunOn::Subject,
        function: func,
        params: p1,
        rhs: Operand::Value(1.0),
    };
    assert!(eval_one(&mut g, cond(obl::CTDA_GET_IS_BIRTHSIGN, vec![ArgValue::Value(Value::Ref(mage.0))]), "t"));
    assert!(!eval_one(&mut g, cond(obl::CTDA_GET_IS_BIRTHSIGN, vec![ArgValue::Value(Value::Ref(warrior.0))]), "t"));
    assert!(eval_one(&mut g, cond(obl::CTDA_GET_IS_CLASS, vec![ArgValue::Value(Value::Ref(acrobat.0))]), "t"));
    assert!(!eval_one(&mut g, cond(obl::CTDA_GET_IS_CLASS, vec![ArgValue::Value(Value::Ref(barbarian.0))]), "t"));
    let spec_cond = Condition {
        cmp: Cmp::Eq,
        or: false,
        run_on: RunOn::Subject,
        function: obl::CTDA_GET_PC_IS_CLASS_SPEC,
        params: vec![],
        rhs: Operand::Value(2.0), // Stealth
    };
    assert!(eval_one(&mut g, spec_cond, "t"));

    // Fame/Infamy round-trip.
    assert_eq!(g.call_function(&test_ctx(obl::OP_SET_PC_FAME), &[ArgValue::Value(Value::Num(12.0))]), Value::ZERO);
    assert_eq!(g.call_function(&test_ctx(obl::OP_SET_PC_INFAMY), &[ArgValue::Value(Value::Num(5.0))]), Value::ZERO);
    assert!(eval_one(&mut g, Condition { cmp: Cmp::Eq, or: false, run_on: RunOn::Subject, function: obl::CTDA_GET_PC_FAME, params: vec![], rhs: Operand::Value(12.0) }, "t"));
    assert!(eval_one(&mut g, Condition { cmp: Cmp::Eq, or: false, run_on: RunOn::Subject, function: obl::CTDA_GET_PC_INFAMY, params: vec![], rhs: Operand::Value(5.0) }, "t"));
}

#[test]
fn fnv_mode_keeps_0x10db_and_ctda_224_unmodified() {
    let (data, forms, refs) = synthetic_game_data(false);
    assert!(!data.is_oblivion());
    assert_eq!(data.table.get(0x10DB).unwrap().name, "GetAnimAction");
    assert_eq!(data.table.get(0x10E0).unwrap().name, "GetVATSMode");
    assert_eq!(data.table.get(0x1059).unwrap().name, "ShowMessage");

    let world = World::new(&forms, &refs, SimConfig::default());
    let mut g = Game::new(&data, world, GameConfig::default());
    let obl_state = OblivionCharacterState {
        birthsign: Some(FormId(0x0001_FD93)),
        ..Default::default()
    };
    g.player.oblivion = Some(obl_state);

    // Calling 0x10DB in FNV mode must NOT enqueue BirthsignMenu!
    let _ = g.call_function(&test_ctx(0x10DB), &[]);
    assert!(g.oblivion_scripts.menu_requests.is_empty());

    // Calling CTDA 224 in FNV mode must NOT match birthsign FormID (returns VATS mode = 0.0)!
    let c = Condition {
        cmp: Cmp::Eq,
        or: false,
        run_on: RunOn::Subject,
        function: 224,
        params: vec![ArgValue::Value(Value::Ref(0x0001_FD93))],
        rhs: Operand::Value(1.0),
    };
    assert!(!eval_one(&mut g, c, "fnv"));
}

#[test]
fn env_gated_headless_chargen_smoke() {
    let Ok(root) = std::env::var("NVF_OBLIVION_DATA") else {
        eprintln!("skipping env_gated_headless_chargen_smoke (NVF_OBLIVION_DATA unset)");
        return;
    };
    let esm = Path::new(&root).join("Data").join("Oblivion.esm");
    let plugins = [Plugin::open(&esm).expect("open Oblivion.esm")];
    let lo = LoadOrder::new(&plugins).expect("load order builds");
    let schema_dir = fnv_esm::schema::schema_dir_for(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas"),
        fnv_esm::HeaderFormat::Tes4,
    );
    let schema = Schema::load_dir(&schema_dir).expect("oblivion schema loads");
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let table = FunctionTable::builtin().expect("builtin table");
    let functions: serde_json::Value = serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).unwrap();
    let data = GameData::build(&lo, &schema, table, &functions, &refs);
    assert!(data.is_oblivion());

    let chargen_quest = FormId(0x0002_466E);
    let chargen_script = FormId(0x0002_480B);
    assert!(data.quests.contains_key(&chargen_quest), "CharacterGen quest present");
    assert!(data.scripts.contains_key(&chargen_script), "CharGenQuest script present");

    let world = World::new(&forms, &refs, SimConfig::default());
    let mut g = Game::new(&data, world, GameConfig::default());
    let obl_state = OblivionCharacterState {
        birthsign: Some(FormId(0x0001_FD93)), // The Mage
        class: Some(FormId(0x0002_37A8)),     // Acrobat
        specialization: OblivionSpecialization::Stealth,
        ..Default::default()
    };
    g.player.oblivion = Some(obl_state);

    // Start CharacterGen, run initial frames, trigger stage 44/87 paths and menu calls.
    g.start_quest(chargen_quest);
    g.set_stage(chargen_quest, 87);
    let _ = g.call_function(&test_ctx(obl::OP_SHOW_BIRTHSIGN_MENU), &[]);
    let _ = g.call_function(&test_ctx(obl::OP_SHOW_CLASS_MENU), &[]);
    let _ = g.call_function(&test_ctx(obl::OP_MESSAGE_BOX), &[ArgValue::Str("CharGen smoke".into()), ArgValue::Vars(vec![])]);
    for _ in 0..3 {
        g.tick();
    }

    // Evaluate actual loaded CharacterGen INFO CTDA conditions for 224/228/229!
    let mut matched_224 = 0usize;
    let mut matched_228 = 0usize;
    let mut matched_229 = 0usize;
    for (&info_id, info) in &data.infos {
        if info.quest != Some(chargen_quest) {
            continue;
        }
        for c in &info.conditions {
            if matches!(c.function, obl::CTDA_GET_IS_BIRTHSIGN | obl::CTDA_GET_IS_CLASS | obl::CTDA_GET_PC_IS_CLASS_SPEC) {
                let res = g.eval_conditions(std::slice::from_ref(c), None, None, &format!("INFO:{:08X}", info_id.0));
                if res.first().is_some_and(|r| r.passed) {
                    match c.function {
                        obl::CTDA_GET_IS_BIRTHSIGN => matched_224 += 1,
                        obl::CTDA_GET_IS_CLASS => matched_228 += 1,
                        obl::CTDA_GET_PC_IS_CLASS_SPEC => matched_229 += 1,
                        _ => {}
                    }
                }
            }
        }
    }
    eprintln!("Headless CharacterGen INFO matches: CTDA224={matched_224} CTDA228={matched_228} CTDA229={matched_229}");
    assert!(matched_224 >= 1, "Mage birthsign INFO condition must pass");
    assert!(matched_228 >= 1, "Acrobat class INFO condition must pass");
    assert!(matched_229 >= 1, "Stealth specialization INFO condition must pass");

    // Verify none of the 6 CharacterGen blocker opcodes landed in unhandled.
    for blocker in [
        obl::OP_MESSAGE_BOX,
        obl::OP_MESSAGE,
        obl::OP_SHOW_CLASS_MENU,
        obl::OP_SHOW_BIRTHSIGN_MENU,
        obl::OP_GET_IS_BIRTHSIGN,
        obl::OP_GET_IS_CLASS,
        obl::OP_GET_PC_IS_CLASS_SPEC,
    ] {
        assert!(!g.unhandled.contains_key(&blocker), "blocker opcode 0x{blocker:04X} was unhandled!");
    }
    assert!(g.oblivion_scripts.menu_requests.contains(&"BirthsignMenu".to_string()));
    assert!(g.oblivion_scripts.menu_requests.contains(&"ClassMenu".to_string()));
}

#[test]
fn oblivion_w2_3_all_14_collisions_and_p0_p1_state() {
    let (data, forms, refs) = synthetic_game_data(true);
    assert!(data.is_oblivion());

    // Confirm all 14 newly fixed collision opcodes resolve to Oblivion names in the TES4 table.
    let expected = [
        (0x1075, "SetCrimeGold"),
        (0x1076, "ModCrimeGold"),
        (0x1078, "PosWorld"),
        (0x107C, "PayFineThief"),
        (0x107E, "GotoJail"),
        (0x10C0, "CloseCurrentOblivionGate"),
        (0x10C6, "SetPCFactionSteal"),
        (0x10E2, "VampireFeed"),
        (0x10EB, "ShowEnchantment"),
        (0x1130, "SetInvestmentGold"),
        (0x116B, "PurgeCellBuffers"),
        (0x116C, "SetPlayerInSEWorld"),
        (0x116F, "SetActorsAI"),
        (0x1170, "ClearOwnership"),
    ];
    for (code, name) in expected {
        let f = data.table.get(code).unwrap_or_else(|| panic!("missing override for 0x{code:04X}"));
        assert_eq!(f.name, name, "opcode 0x{code:04X} name mismatch");
        assert!(obl::is_override_opcode(code), "is_override_opcode missing 0x{code:04X}");
    }

    let world = World::new(&forms, &refs, SimConfig::default());
    let mut g = Game::new(&data, world, GameConfig::default());
    g.player.oblivion = Some(OblivionCharacterState::default());

    let faction = FormId(0x0002_228F);
    let faction2 = FormId(0x0002_2290);
    let gate = FormId(0x0003_C001);
    let horse = FormId(0x0004_1001);
    let shader = FormId(0x0005_2001);
    let world_tamriel = FormId(0x0000_003C);

    // Crime, PayFine, PayFineThief, GotoJail, CanPayCrimeGold.
    let _ = g.call_function(&test_ctx(obl::OP_SET_CRIME_GOLD), &[ArgValue::Value(Value::Num(100.0))]);
    assert_eq!(g.oblivion_scripts.crime_gold, 100);
    let _ = g.call_function(&test_ctx(obl::OP_MOD_CRIME_GOLD), &[ArgValue::Value(Value::Num(40.0))]);
    assert_eq!(g.oblivion_scripts.crime_gold, 140);
    assert_eq!(g.call_function(&test_ctx(obl::OP_CAN_PAY_CRIME_GOLD), &[]), Value::Num(0.0));
    let _ = g.call_function(&test_ctx(obl::OP_PAY_FINE), &[]);
    assert_eq!(g.oblivion_scripts.crime_gold, 0);
    assert_eq!(g.oblivion_scripts.fines_paid, 1);
    let _ = g.call_function(&test_ctx(obl::OP_SET_CRIME_GOLD), &[ArgValue::Value(Value::Num(25.0))]);
    let _ = g.call_function(&test_ctx(obl::OP_PAY_FINE_THIEF), &[]);
    assert_eq!(g.oblivion_scripts.crime_gold, 0);
    assert_eq!(g.oblivion_scripts.stolen_fines_paid, 1);
    let _ = g.call_function(&test_ctx(obl::OP_SET_CRIME_GOLD), &[ArgValue::Value(Value::Num(500.0))]);
    let _ = g.call_function(&test_ctx(obl::OP_GOTO_JAIL), &[]);
    assert_eq!(g.oblivion_scripts.crime_gold, 0);
    assert_eq!(g.oblivion_scripts.jailed_count, 1);

    // Oblivion Gates: CloseCurrentOblivionGate, CloseOblivionGate, ForceCloseOblivionGate.
    let mut gate_ctx = test_ctx(obl::OP_CLOSE_OBLIVION_GATE);
    gate_ctx.on = Some(gate);
    let _ = g.call_function(&gate_ctx, &[]);
    // This plugin contains only a header. Neither fabricated subject is
    // a gate, and there is no active visit for CloseCurrent to consume.
    assert!(!g.oblivion_scripts.closed_gates.contains(&gate));
    let _ = g.call_function(&test_ctx(obl::OP_CLOSE_CURRENT_OBLIVION_GATE), &[]);
    assert_eq!(g.oblivion_scripts.current_gate_closed_count, 0);
    let gate2 = FormId(0x0003_C002);
    let mut gate2_ctx = test_ctx(obl::OP_FORCE_CLOSE_OBLIVION_GATE);
    gate2_ctx.on = Some(gate2);
    let _ = g.call_function(&gate2_ctx, &[]);
    assert!(!g.oblivion_scripts.closed_gates.contains(&gate2));

    // Fame/Infamy mod + ModPCSkill + ModFactionReaction + Thieves Guild fencing + expulsion.
    let _ = g.call_function(&test_ctx(obl::OP_MOD_PC_FAME), &[ArgValue::Value(Value::Num(5.0))]);
    let _ = g.call_function(&test_ctx(obl::OP_MOD_PC_INFAMY), &[ArgValue::Value(Value::Num(3.0))]);
    assert_eq!(g.oblivion_scripts.fame, 5);
    assert_eq!(g.oblivion_scripts.infamy, 3);
    let before_blade = g.player.oblivion.as_ref().unwrap().skills[fnv_game::oblivion_rpg::OblivionSkill::Blade.index()];
    let _ = g.call_function(&test_ctx(obl::OP_MOD_PC_SKILL), &[ArgValue::Enum(14), ArgValue::Value(Value::Num(4.0))]);
    assert_eq!(g.player.oblivion.as_ref().unwrap().skills[fnv_game::oblivion_rpg::OblivionSkill::Blade.index()], before_blade + 4);
    let _ = g.call_function(
        &test_ctx(obl::OP_MOD_FACTION_REACTION),
        &[ArgValue::Value(Value::Ref(faction.0)), ArgValue::Value(Value::Ref(faction2.0)), ArgValue::Value(Value::Num(-50.0))],
    );
    assert_eq!(g.forms.faction_modifiers[&faction][&faction2], -50);
    let _ = g.call_function(&test_ctx(obl::OP_MOD_AMOUNT_SOLD_STOLEN), &[ArgValue::Value(Value::Num(120.0))]);
    assert_eq!(g.call_function(&test_ctx(obl::OP_GET_AMOUNT_SOLD_STOLEN), &[]), Value::Num(120.0));
    assert!(eval_one(&mut g, Condition { cmp: Cmp::Ge, or: false, run_on: RunOn::Subject, function: obl::CTDA_GET_AMOUNT_SOLD_STOLEN, params: vec![], rhs: Operand::Value(100.0) }, "tg"));

    let _ = g.call_function(&test_ctx(obl::OP_SET_PC_EXPELLED), &[ArgValue::Value(Value::Ref(faction.0)), ArgValue::Value(Value::Num(1.0))]);
    assert!(g.oblivion_scripts.expelled_factions.contains(&faction));
    let _ = g.call_function(&test_ctx(obl::OP_SET_PC_FACTION_MURDER), &[ArgValue::Value(Value::Ref(faction.0)), ArgValue::Value(Value::Num(1.0))]);
    assert_eq!(g.call_function(&test_ctx(obl::OP_GET_PC_FACTION_MURDER), &[ArgValue::Value(Value::Ref(faction.0))]), Value::Num(1.0));
    assert!(eval_one(&mut g, Condition { cmp: Cmp::Eq, or: false, run_on: RunOn::Subject, function: obl::CTDA_GET_PC_FACTION_MURDER, params: vec![ArgValue::Value(Value::Ref(faction.0))], rhs: Operand::Value(1.0) }, "fg"));
    let _ = g.call_function(&test_ctx(obl::OP_SET_PC_FACTION_STEAL), &[ArgValue::Value(Value::Ref(faction.0)), ArgValue::Value(Value::Num(2.0))]);
    assert_eq!(g.oblivion_scripts.faction_steal[&faction], 2);
    let _ = g.call_function(&test_ctx(obl::OP_SET_PC_FACTION_ATTACK), &[ArgValue::Value(Value::Ref(faction.0)), ArgValue::Value(Value::Num(1.0))]);
    assert_eq!(g.call_function(&test_ctx(obl::OP_GET_PC_FACTION_ATTACK), &[ArgValue::Value(Value::Ref(faction.0))]), Value::Num(1.0));

    // SE World, EnchantmentMenu, InvestmentGold, VampireFeed, PosWorld, Shaders, Horse, AI, PCB, linked path points.
    let _ = g.call_function(&test_ctx(obl::OP_SET_PLAYER_IN_SE_WORLD), &[ArgValue::Value(Value::Num(1.0))]);
    assert!(g.oblivion_scripts.in_se_world);
    let _ = g.call_function(&test_ctx(obl::OP_SHOW_ENCHANTMENT), &[]);
    assert!(g.oblivion_scripts.menu_requests.contains(&"EnchantmentMenu".to_string()));
    let _ = g.call_function(&test_ctx(obl::OP_SET_INVESTMENT_GOLD), &[ArgValue::Value(Value::Num(500.0))]);
    assert_eq!(g.oblivion_scripts.investment_gold, 500);
    let _ = g.call_function(&test_ctx(obl::OP_VAMPIRE_FEED), &[ArgValue::Value(Value::Ref(0x0001_0001))]);
    assert_eq!(g.oblivion_scripts.vampire_feed_count, 1);
    let _ = g.call_function(&test_ctx(obl::OP_PURGE_CELL_BUFFERS), &[]);
    let _ = g.call_function(&test_ctx(obl::OP_ENABLE_LINKED_PATH_POINTS), &[]);
    let _ = g.call_function(&test_ctx(obl::OP_DISABLE_LINKED_PATH_POINTS), &[]);
    let _ = g.call_function(&test_ctx(obl::OP_RESET_FALL_DAMAGE_TIMER), &[]);

    let _ = g.call_function(
        &test_ctx(obl::OP_POS_WORLD),
        &[
            ArgValue::Value(Value::Num(-100.0)),
            ArgValue::Value(Value::Num(200.0)),
            ArgValue::Value(Value::Num(300.0)),
            ArgValue::Value(Value::Num(90.0)),
            ArgValue::Value(Value::Ref(world_tamriel.0)),
        ],
    );
    assert_eq!(g.oblivion_scripts.pos_world_targets.get(&FormId::PLAYER_REF), Some(&world_tamriel));

    let mut sh_ctx = test_ctx(obl::OP_PLAY_MAGIC_SHADER_VISUALS);
    sh_ctx.on = Some(FormId::PLAYER_REF);
    let _ = g.call_function(&sh_ctx, &[ArgValue::Value(Value::Ref(shader.0)), ArgValue::Value(Value::Num(5.0))]);
    assert_eq!(g.oblivion_scripts.active_magic_shaders.get(&FormId::PLAYER_REF), Some(&shader));
    let mut sh_stop = test_ctx(obl::OP_STOP_MAGIC_SHADER_VISUALS);
    sh_stop.on = Some(FormId::PLAYER_REF);
    let _ = g.call_function(&sh_stop, &[ArgValue::Value(Value::Ref(shader.0))]);
    assert!(!g.oblivion_scripts.active_magic_shaders.contains_key(&FormId::PLAYER_REF));

    g.oblivion_scripts.riding_horse = true;
    g.oblivion_scripts.last_ridden_horse = Some(horse);
    assert_eq!(g.call_function(&test_ctx(obl::OP_IS_RIDING_HORSE), &[]), Value::Num(1.0));
    let mut h_ctx = test_ctx(obl::OP_IS_PLAYERS_LAST_RIDDEN_HORSE);
    h_ctx.on = Some(horse);
    assert_eq!(g.call_function(&h_ctx, &[]), Value::Num(1.0));

    let mut run_ctx = test_ctx(obl::OP_SET_FORCE_RUN);
    run_ctx.on = Some(horse);
    let _ = g.call_function(&run_ctx, &[ArgValue::Value(Value::Num(1.0))]);
    assert!(g.oblivion_scripts.force_run_actors.contains(&horse));
}

#[test]
fn fnv_mode_keeps_all_14_collision_opcodes_unmodified() {
    let (data, forms, refs) = synthetic_game_data(false);
    assert!(!data.is_oblivion());
    let fnv_expected = [
        (0x1075, "GetMajorCrimeCount"),
        (0x1076, "GetActorAggroRadiusViolated"),
        (0x1078, "SetEnemy"),
        (0x107C, "StartMisterSandman"),
        (0x107E, "StartCannibal"),
        (0x10C0, "GetIgnoreCrime"),
        (0x10C6, "SetPCEnemyOfFaction"),
        (0x10E2, "GetSandman"),
        (0x10EB, "GetVATSTargetHeight"),
        (0x1130, "IsWaterObject"),
        (0x116B, "GetLinkedRef"),
        (0x116C, "DamageObject"),
        (0x116F, "GetLastPlayerAction"),
        (0x1170, "IsPlayerActionActive"),
    ];
    for (code, name) in fnv_expected {
        assert_eq!(data.table.get(code).unwrap().name, name, "FNV opcode 0x{code:04X} was modified!");
    }

    let world = World::new(&forms, &refs, SimConfig::default());
    let mut g = Game::new(&data, world, GameConfig::default());
    let _ = g.call_function(&test_ctx(0x1075), &[ArgValue::Value(Value::Num(99.0))]);
    let _ = g.call_function(&test_ctx(0x10C0), &[]);
    let _ = g.call_function(&test_ctx(0x10EB), &[]);
    let _ = g.call_function(&test_ctx(0x116C), &[ArgValue::Value(Value::Num(1.0))]);
    assert!(g.oblivion_scripts.is_empty(), "FNV mode must not mutate OblivionScriptState!");
}

#[test]
fn oblivion_w3_3_p2_opcodes_hidden_collisions_and_ctdas() {
    let (data, forms, refs) = synthetic_game_data(true);
    assert!(data.is_oblivion());

    let world = World::new(&forms, &refs, SimConfig::default());
    let mut g = Game::new(&data, world, GameConfig::default());
    g.player.oblivion = Some(OblivionCharacterState {
        class: Some(FormId(0x0002_37A8)),
        ..Default::default()
    });

    let faction = FormId(0x0002_228F);
    let victim = FormId(0x0001_0100);
    let npc = FormId(0x0001_0200);
    let warrior_class = FormId(0x0002_3784);

    let cond = |func, params, cmp, rhs| Condition {
        cmp,
        or: false,
        run_on: RunOn::Subject,
        function: func,
        params,
        rhs: Operand::Value(rhs),
    };

    // 0x10C5 GetPCFactionSteal <-> 0x10C6 SetPCFactionSteal
    let _ = g.call_function(&test_ctx(obl::OP_SET_PC_FACTION_STEAL), &[ArgValue::Value(Value::Ref(faction.0)), ArgValue::Value(Value::Num(1.0))]);
    assert_eq!(g.call_function(&test_ctx(obl::OP_GET_PC_FACTION_STEAL), &[ArgValue::Value(Value::Ref(faction.0))]), Value::Num(1.0));
    assert!(eval_one(&mut g, cond(obl::CTDA_GET_PC_FACTION_STEAL, vec![ArgValue::Value(Value::Ref(faction.0))], Cmp::Eq, 1.0), "steal"));

    // 0x1077 GetCrimeKnown & 0x107A GetCrime
    assert_eq!(
        g.call_function(&test_ctx(obl::OP_GET_CRIME_KNOWN), &[ArgValue::Value(Value::Num(2.0)), ArgValue::Value(Value::Ref(FormId::PLAYER_REF.0)), ArgValue::Value(Value::Ref(victim.0))]),
        Value::Num(0.0)
    );
    g.oblivion_scripts.known_crimes.insert((2, FormId::PLAYER_REF, victim));
    assert_eq!(
        g.call_function(&test_ctx(obl::OP_GET_CRIME_KNOWN), &[ArgValue::Value(Value::Num(2.0)), ArgValue::Value(Value::Ref(FormId::PLAYER_REF.0)), ArgValue::Value(Value::Ref(victim.0))]),
        Value::Num(1.0)
    );
    assert!(eval_one(
        &mut g,
        cond(obl::CTDA_GET_CRIME, vec![ArgValue::Value(Value::Ref(FormId::PLAYER_REF.0)), ArgValue::Value(Value::Num(2.0))], Cmp::Eq, 1.0),
        "trespass"
    ));

    // 0x1132 IsActorUsingATorch (0.0 when no LIGH equipped)
    assert_eq!(g.call_function(&test_ctx(obl::OP_IS_ACTOR_USING_A_TORCH), &[]), Value::Num(0.0));

    // 0x10F0 SetClass per-actor override read by GetIsClass / GetPCIsClass
    let mut set_cls_ctx = test_ctx(obl::OP_SET_CLASS);
    set_cls_ctx.on = Some(npc);
    let _ = g.call_function(&set_cls_ctx, &[ArgValue::Value(Value::Ref(warrior_class.0))]);
    assert_eq!(g.oblivion_scripts.actor_class_overrides.get(&npc), Some(&warrior_class));
    let mut get_cls_ctx = test_ctx(obl::OP_GET_IS_CLASS);
    get_cls_ctx.on = Some(npc);
    assert_eq!(g.call_function(&get_cls_ctx, &[ArgValue::Value(Value::Ref(warrior_class.0))]), Value::Num(1.0));
    assert_eq!(g.call_function(&test_ctx(obl::OP_GET_PC_IS_CLASS), &[ArgValue::Value(Value::Ref(warrior_class.0))]), Value::Num(0.0));

    // 0x10AB IsPlayerInJail & 0x116D GetPlayerInSEWorld
    assert_eq!(g.call_function(&test_ctx(obl::OP_IS_PLAYER_IN_JAIL), &[]), Value::Num(0.0));
    g.oblivion_scripts.player_in_jail = true;
    assert!(eval_one(&mut g, cond(obl::CTDA_IS_PLAYER_IN_JAIL, vec![], Cmp::Eq, 1.0), "jail"));
    let _ = g.call_function(&test_ctx(obl::OP_SET_PLAYER_IN_SE_WORLD), &[ArgValue::Value(Value::Num(1.0))]);
    assert_eq!(g.call_function(&test_ctx(obl::OP_GET_PLAYER_IN_SE_WORLD), &[]), Value::Num(1.0));
    assert!(eval_one(&mut g, cond(obl::CTDA_GET_PLAYER_IN_SE_WORLD, vec![], Cmp::Eq, 1.0), "seworld"));

    // Remaining CTDA conditions: 39 GetDisease, 103 IsShieldOut, 104 IsYielding, 225 GetBribeAmount,
    // 305 GetInvestmentGold, 315 GetLastPersuasion, 318 IsContinuingPackagePCNear, 323 GetServiceRefusal.
    assert!(!eval_one(&mut g, cond(obl::CTDA_GET_DISEASE, vec![], Cmp::Eq, 1.0), "healthy"));
    g.oblivion_scripts.diseased_actors.insert(FormId::PLAYER_REF);
    assert!(eval_one(&mut g, cond(obl::CTDA_GET_DISEASE, vec![], Cmp::Eq, 1.0), "diseased"));
    assert_eq!(g.call_function(&test_ctx(obl::OP_IS_SHIELD_OUT), &[]), Value::Num(0.0));
    assert_eq!(g.call_function(&test_ctx(obl::OP_IS_YIELDING), &[]), Value::Num(0.0));
    assert_eq!(g.call_function(&test_ctx(obl::OP_IS_CONTINUING_PACKAGE_PC_NEAR), &[]), Value::Num(0.0));

    let _ = g.call_function(&test_ctx(obl::OP_SET_INVESTMENT_GOLD), &[ArgValue::Value(Value::Num(500.0))]);
    assert!(eval_one(&mut g, cond(obl::CTDA_GET_INVESTMENT_GOLD, vec![], Cmp::Eq, 500.0), "invest"));
    g.oblivion_scripts.last_bribe_amount = 10;
    assert!(eval_one(&mut g, cond(obl::CTDA_GET_BRIBE_AMOUNT, vec![], Cmp::Le, 10.0), "bribe"));
    g.oblivion_scripts.last_persuasion_delta = -3;
    assert!(eval_one(&mut g, cond(obl::CTDA_GET_LAST_PERSUASION, vec![], Cmp::Lt, 0.0), "persuasion"));
    g.oblivion_scripts.service_refusal_reason = 2;
    assert!(eval_one(&mut g, cond(obl::CTDA_GET_SERVICE_REFUSAL, vec![], Cmp::Eq, 2.0), "refusal"));

    // GameSnapshot JSON round-trip preserves OblivionScriptState.
    g.oblivion_scripts.closed_gates.insert(FormId(0x0003_C099));
    let json = serde_json::to_vec(&g.checked_snapshot().expect("snapshot")).expect("serialize");
    let snap: fnv_game::game::GameSnapshot = serde_json::from_slice(&json).expect("deserialize");
    let restored_world = World::new(&forms, &refs, SimConfig::default());
    let g2 = Game::restore(&data, restored_world, GameConfig::default(), &snap).expect("restore");
    assert!(g2.oblivion_scripts.closed_gates.contains(&FormId(0x0003_C099)));
    assert_eq!(g2.oblivion_scripts.faction_steal.get(&faction), Some(&1));
    assert_eq!(g2.oblivion_scripts.actor_class_overrides.get(&npc), Some(&warrior_class));
    assert_eq!(g2.oblivion_scripts.investment_gold, 500);
    assert!(g2.oblivion_scripts.in_se_world);
    assert!(g2.oblivion_scripts.player_in_jail);
    assert!(g2.oblivion_scripts.diseased_actors.contains(&FormId::PLAYER_REF));
    assert!(g2.oblivion_scripts.known_crimes.contains(&(2, FormId::PLAYER_REF, victim)));
}

#[test]
fn fnv_mode_keeps_w3_3_collisions_unmodified() {
    let (data, forms, refs) = synthetic_game_data(false);
    assert!(!data.is_oblivion());
    for (code, name) in [
        (0x1068, "CreateDetectionEvent"),
        (0x10AB, "IgnoreCrime"),
        (0x10C5, "GetPCEnemyOfFaction"),
        (0x116D, "IsChild"),
    ] {
        assert_eq!(data.table.get(code).unwrap().name, name, "FNV opcode 0x{code:04X} was modified!");
    }
    let world = World::new(&forms, &refs, SimConfig::default());
    let mut g = Game::new(&data, world, GameConfig::default());
    let _ = g.call_function(&test_ctx(0x10C5), &[ArgValue::Value(Value::Ref(0x1234))]);
    let _ = g.call_function(&test_ctx(0x10AB), &[]);
    let _ = g.call_function(&test_ctx(0x116D), &[]);
    let _ = g.call_function(&test_ctx(0x10F0), &[ArgValue::Value(Value::Ref(0x5678))]);
    assert!(g.oblivion_scripts.is_empty(), "FNV mode must not mutate OblivionScriptState!");
}

fn check_scripted_menu(opcode: u16, request: &str) {
    let (data, forms, refs) = synthetic_game_data(true);
    let world = World::new(&forms, &refs, SimConfig::default());
    let mut g = Game::new(&data, world, GameConfig::default());
    g.call_function(&test_ctx(opcode), &[]);
    assert!(g.in_menu(), "{request} did not pause GameMode");
    assert_eq!(g.oblivion_scripts.menu_requests, [request]);
    assert!(g.close_menu().is_some());
    assert!(!g.in_menu());
}

#[test]
fn scripted_chargen_race() {
    check_scripted_menu(0x10da, "RaceMenu");
}

#[test]
fn scripted_chargen_class() {
    check_scripted_menu(obl::OP_SHOW_CLASS_MENU, "ClassMenu");
}

#[test]
fn scripted_chargen_birthsign() {
    check_scripted_menu(obl::OP_SHOW_BIRTHSIGN_MENU, "BirthsignMenu");
}

#[test]
fn scripted_chargen_reply_is_optional_and_single_use() {
    let (data, forms, refs) = synthetic_game_data(true);
    let world = World::new(&forms, &refs, SimConfig::default());
    let mut g = Game::new(&data, world, GameConfig::default());
    let args = [
        ArgValue::Str("Choose a prism".into()),
        ArgValue::Vars(vec![]),
        ArgValue::Str("Quartz".into()),
        ArgValue::Str("Jade".into()),
    ];
    let poll = test_ctx(0x101f);
    for answer in [None, Some(1)] {
        g.call_function(&test_ctx(obl::OP_MESSAGE_BOX), &args);
        assert!(g.front_box_state().is_some_and(|b| b.waiting()));
        assert_eq!(g.call_function(&poll, &[]), Value::Num(-1.0));
        if let Some(index) = answer {
            g.set_front_box_button(index).unwrap();
            let _ = g.set_front_box_button(0); // duplicate delivery must not replace the answer
        }
        g.close_menu();
        assert_eq!(g.call_function(&poll, &[]), Value::Num(answer.unwrap_or(-1) as f64));
        assert_eq!(g.call_function(&poll, &[]), Value::Num(-1.0));
    }
}

mod pc_faction_crime_141 {
    use super::*;
    use fnv_game::oblivion_systems::{report_crime, report_crime_with_alarm_value, report_player_incident, CrimeKind};

    fn sub(sig: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(6 + data.len());
        out.extend_from_slice(sig);
        out.extend_from_slice(&(data.len() as u16).to_le_bytes());
        out.extend_from_slice(data);
        out
    }

    fn cstr(s: &str) -> Vec<u8> {
        let mut v = s.as_bytes().to_vec();
        v.push(0);
        v
    }

    fn tes4_rec(sig: &[u8; 4], fid: u32, body: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(20 + body.len());
        out.extend_from_slice(sig);
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&fid.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(body);
        out
    }

    fn tes4_grup(label: [u8; 4], gtype: u32, body: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(20 + body.len());
        out.extend_from_slice(b"GRUP");
        out.extend_from_slice(&((20 + body.len()) as u32).to_le_bytes());
        out.extend_from_slice(&label);
        out.extend_from_slice(&gtype.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(body);
        out
    }

    fn tes4_cell_children(cell_fid: u32, persistent: &[u8]) -> Vec<u8> {
        tes4_grup(cell_fid.to_le_bytes(), 6, &tes4_grup(cell_fid.to_le_bytes(), 8, persistent))
    }

    fn snam(fact: u32, rank: i8) -> Vec<u8> {
        let mut v = Vec::with_capacity(8);
        v.extend_from_slice(&fact.to_le_bytes());
        v.push(rank as u8);
        v.extend_from_slice(&[0u8; 3]);
        v
    }

    fn build_plugin(groups: Vec<Vec<u8>>, masters: &[&str]) -> Vec<u8> {
        let mut payload = Vec::new();
        let mut hedr = Vec::new();
        hedr.extend_from_slice(&1.0f32.to_le_bytes());
        hedr.extend_from_slice(&0i32.to_le_bytes());
        hedr.extend_from_slice(&0x800u32.to_le_bytes());
        payload.extend_from_slice(&sub(b"HEDR", &hedr));
        for m in masters {
            payload.extend_from_slice(&sub(b"MAST", &cstr(m)));
            payload.extend_from_slice(&sub(b"DATA", &0u64.to_le_bytes()));
        }
        let mut out = Vec::new();
        out.extend_from_slice(b"TES4");
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out.extend_from_slice(&(if masters.is_empty() { 1u32 } else { 0u32 }).to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&payload);
        for g in groups {
            out.extend_from_slice(&g);
        }
        out
    }

    fn load_plugins(defs: &[(&str, Vec<u8>)]) -> (GameData, FormStore, RefTable) {
        let plugins: Vec<Plugin> = defs
            .iter()
            .map(|(name, bytes)| Plugin::parse(bytes, (*name).into()).expect("parse plugin"))
            .collect();
        let lo = LoadOrder::new(&plugins).expect("load order");
        let schema = Schema::load_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/oblivion"))
            .expect("oblivion schema");
        let forms = FormStore::build(&lo, &schema);
        let refs = RefTable::build(&lo, &schema);
        let table = FunctionTable::builtin().expect("builtin table");
        let functions: serde_json::Value = serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).unwrap();
        let data = GameData::build(&lo, &schema, table, &functions, &refs);
        (data, forms, refs)
    }

    fn build_fixture(fact_a: u32, fact_b: u32, fact_name: &str, npc_base: u32, npc_ref: u32, witness_ref: u32, override_plugin: bool) -> (GameData, FormStore, RefTable) {
        let cell_id = 0x0001_5001;
        let master = build_plugin(
            vec![
                tes4_grup(*b"FACT", 0, &[
                    tes4_rec(b"FACT", fact_a, &[sub(b"EDID", &cstr(fact_name)), sub(b"FULL", &cstr(fact_name))].concat()),
                    tes4_rec(b"FACT", fact_b, &[sub(b"EDID", &cstr("AltOrder")), sub(b"FULL", &cstr("Alt Order"))].concat()),
                ].concat()),
                tes4_grup(*b"NPC_", 0, &tes4_rec(b"NPC_", npc_base, &[
                    sub(b"EDID", &cstr("OrderMember")),
                    sub(b"FULL", &cstr("Order Member")),
                    sub(b"SNAM", &snam(fact_a, 0)),
                ].concat())),
                tes4_grup(*b"CELL", 0, &[
                    tes4_rec(b"CELL", cell_id, &sub(b"EDID", &cstr("OrderHall"))),
                    tes4_cell_children(cell_id, &[
                        tes4_rec(b"ACHR", npc_ref, &[sub(b"NAME", &npc_base.to_le_bytes()), sub(b"DATA", &[0u8; 24])].concat()),
                        tes4_rec(b"ACHR", witness_ref, &[sub(b"NAME", &npc_base.to_le_bytes()), sub(b"DATA", &[0u8; 24])].concat()),
                    ].concat()),
                ].concat()),
            ],
            &[],
        );
        if override_plugin {
            let patch = build_plugin(
                vec![
                    tes4_grup(*b"NPC_", 0, &tes4_rec(b"NPC_", npc_base, &[
                        sub(b"EDID", &cstr("OrderMember")),
                        sub(b"FULL", &cstr("Order Member")),
                        sub(b"SNAM", &snam(fact_b, 0)),
                    ].concat())),
                ],
                &["SyntheticOrder.esm"],
            );
            load_plugins(&[("SyntheticOrder.esm", master), ("SyntheticOverride.esp", patch)])
        } else {
            load_plugins(&[("SyntheticOrder.esm", master)])
        }
    }

    #[test]
    fn repeat_crime_keeps_flag_one_and_rejects_non_faction() {
        let fact_a = 0x0001_1001;
        let fact_b = 0x0001_1002;
        let npc_base = 0x0001_2001;
        let npc_ref = 0x0001_3001;
        let witness = 0x0001_3002;
        let (data, forms, refs) = build_fixture(fact_a, fact_b, "OrderAlpha", npc_base, npc_ref, witness, false);
        let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
        g.new_game();

        // Non-FACT form passed to report_crime must NOT pollute any faction_* map.
        report_crime(&mut g, CrimeKind::Murder, 0, Some(FormId(npc_base)));
        report_crime(&mut g, CrimeKind::Assault, 0, Some(FormId(npc_ref)));
        report_crime(&mut g, CrimeKind::Theft, 40, Some(FormId(npc_base)));
        assert!(g.oblivion_scripts.faction_murder.is_empty(), "non-FACT must not enter faction_murder");
        assert!(g.oblivion_scripts.faction_attack.is_empty(), "non-FACT must not enter faction_attack");
        assert!(g.oblivion_scripts.faction_steal.is_empty(), "non-FACT must not enter faction_steal");

        // Repeat crimes via report_crime must stay 1 (matching `== 1` in TES4 scripts).
        for _ in 0..2 {
            report_crime(&mut g, CrimeKind::Murder, 0, Some(FormId(fact_a)));
            report_crime(&mut g, CrimeKind::Assault, 0, Some(FormId(fact_a)));
            report_crime(&mut g, CrimeKind::Theft, 40, Some(FormId(fact_a)));
            report_crime(&mut g, CrimeKind::HorseTheft, 0, Some(FormId(fact_a)));
        }
        assert_eq!(g.oblivion_scripts.faction_murder.get(&FormId(fact_a)), Some(&1));
        assert_eq!(g.oblivion_scripts.faction_attack.get(&FormId(fact_a)), Some(&1));
        assert_eq!(g.oblivion_scripts.faction_steal.get(&FormId(fact_a)), Some(&1));

        // Repeat crimes via report_crime_with_alarm_value must also stay 1.
        for _ in 0..2 {
            report_crime_with_alarm_value(&mut g, CrimeKind::Murder, FormId::PLAYER_REF, 1000, Some(FormId(fact_b)), &[FormId(witness)]);
            report_crime_with_alarm_value(&mut g, CrimeKind::Assault, FormId::PLAYER_REF, 40, Some(FormId(fact_b)), &[FormId(witness)]);
            report_crime_with_alarm_value(&mut g, CrimeKind::Theft, FormId::PLAYER_REF, 20, Some(FormId(fact_b)), &[FormId(witness)]);
        }
        assert_eq!(g.oblivion_scripts.faction_murder.get(&FormId(fact_b)), Some(&1));
        assert_eq!(g.oblivion_scripts.faction_attack.get(&FormId(fact_b)), Some(&1));
        assert_eq!(g.oblivion_scripts.faction_steal.get(&FormId(fact_b)), Some(&1));

        // Non-FACT passed to report_crime_with_alarm_value must stay rejected.
        report_crime_with_alarm_value(&mut g, CrimeKind::Murder, FormId::PLAYER_REF, 100, Some(FormId(npc_base)), &[FormId(witness)]);
        assert!(!g.oblivion_scripts.faction_murder.contains_key(&FormId(npc_base)));
    }

    #[test]
    fn ctda_199_obscript_10c7_and_set_zero_cleanup() {
        let fact = FormId(0x0001_4001);
        let (data, forms, refs) = build_fixture(fact.0, 0x0001_4002, "SynthCircle", 0x0001_4101, 0x0001_4201, 0x0001_4202, false);
        let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
        g.new_game();

        report_crime(&mut g, CrimeKind::Assault, 0, Some(fact));
        report_crime(&mut g, CrimeKind::Assault, 0, Some(fact));
        assert_eq!(g.call_function(&test_ctx(obl::OP_GET_PC_FACTION_ATTACK), &[ArgValue::Value(Value::Ref(fact.0))]), Value::Num(1.0));
        assert!(eval_one(
            &mut g,
            Condition { cmp: Cmp::Eq, or: false, run_on: RunOn::Subject, function: obl::CTDA_GET_PC_FACTION_ATTACK, params: vec![ArgValue::Value(Value::Ref(fact.0))], rhs: Operand::Value(1.0) },
            "ctda199_eq_1",
        ));

        // SetPCFaction* 0 clears flags; raw i32 storage (e.g. 2) stays preserved until calibrated.
        g.call_function(&test_ctx(obl::OP_SET_PC_FACTION_ATTACK), &[ArgValue::Value(Value::Ref(fact.0)), ArgValue::Value(Value::Num(0.0))]);
        assert_eq!(g.call_function(&test_ctx(obl::OP_GET_PC_FACTION_ATTACK), &[ArgValue::Value(Value::Ref(fact.0))]), Value::Num(0.0));
        assert!(!eval_one(
            &mut g,
            Condition { cmp: Cmp::Eq, or: false, run_on: RunOn::Subject, function: obl::CTDA_GET_PC_FACTION_ATTACK, params: vec![ArgValue::Value(Value::Ref(fact.0))], rhs: Operand::Value(1.0) },
            "ctda199_cleared",
        ));
        g.call_function(&test_ctx(obl::OP_SET_PC_FACTION_STEAL), &[ArgValue::Value(Value::Ref(fact.0)), ArgValue::Value(Value::Num(2.0))]);
        assert_eq!(g.oblivion_scripts.faction_steal[&fact], 2);
    }

    fn set_player_rank(g: &mut Game, faction: FormId, rank: i32) {
        let mut ctx = test_ctx(0x1089);
        ctx.on = Some(FormId::PLAYER_REF);
        let _ = g.call_function(&ctx, &[ArgValue::Value(Value::Ref(faction.0)), ArgValue::Value(Value::Num(f64::from(rank)))]);
    }

    #[test]
    fn faction_crime_controls_translate_remap_override_negative_and_saveload() {
        // Controls 2 & 3 (renamed/translated + remapped IDs) and 4 (winning override swaps SNAM to fact_b).
        for (fact_a, fact_b, label, use_override) in [
            (0x0002_1001, 0x0002_1002, "RenamedOrder_DE", false),
            (0x0005_9001, 0x0005_9002, "RemappedOrder", false),
            (0x0006_1001, 0x0006_1002, "BaseOrder", true),
        ] {
            let (data, forms, refs) = build_fixture(fact_a, fact_b, label, 0x0006_2001, 0x0006_3001, 0x0006_3002, use_override);
            let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
            g.new_game();
            let active = FormId(if use_override { fact_b } else { fact_a });
            let inactive = FormId(if use_override { fact_a } else { fact_b });

            // Control 5: unwitnessed crime and non-member (rank < 0) set no flag.
            set_player_rank(&mut g, active, 0);
            report_player_incident(&mut g, CrimeKind::Murder, 0, Some(FormId(0x0006_3001)), &[]);
            assert!(g.oblivion_scripts.faction_murder.is_empty(), "unwitnessed must not flag");
            set_player_rank(&mut g, active, -1);
            report_player_incident(&mut g, CrimeKind::Murder, 0, Some(FormId(0x0006_3001)), &[FormId(0x0006_3002)]);
            assert!(g.oblivion_scripts.faction_murder.is_empty(), "rank < 0 must not flag");

            // Join active faction and repeat witnessed murder twice -> flag stays 1, inactive untouched.
            set_player_rank(&mut g, active, 0);
            set_player_rank(&mut g, inactive, 0);
            report_player_incident(&mut g, CrimeKind::Murder, 0, Some(FormId(0x0006_3001)), &[FormId(0x0006_3002)]);
            report_player_incident(&mut g, CrimeKind::Murder, 0, Some(FormId(0x0006_3001)), &[FormId(0x0006_3002)]);
            assert_eq!(g.oblivion_scripts.faction_murder.get(&active), Some(&1));
            assert_eq!(g.oblivion_scripts.faction_murder.get(&inactive), None);

            // Script-shaped expulsion check + Control 7 (cold JSON GameSnapshot round-trip).
            if g.call_function(&test_ctx(obl::OP_GET_PC_FACTION_MURDER), &[ArgValue::Value(Value::Ref(active.0))]) == Value::Num(1.0) {
                g.call_function(&test_ctx(obl::OP_SET_PC_EXPELLED), &[ArgValue::Value(Value::Ref(active.0)), ArgValue::Value(Value::Num(1.0))]);
            }
            let json = serde_json::to_vec(&g.checked_snapshot().expect("snapshot")).expect("serialize");
            let snap: fnv_game::game::GameSnapshot = serde_json::from_slice(&json).expect("deserialize");
            let g2 = Game::restore(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default(), &snap).expect("restore");
            assert_eq!(g2.oblivion_scripts.faction_murder.get(&active), Some(&1));
            assert!(g2.oblivion_scripts.expelled_factions.contains(&active));
            assert_eq!(g2.oblivion_scripts.expelled_factions.len(), 1);
        }
    }
}
