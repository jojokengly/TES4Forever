//! Real-ESM headless Oblivion quest walkthroughs & `SCDA`/`CTDA` coverage verification.
//!
//! All tests here require `NVF_OBLIVION_DATA` (pointing at the Oblivion install root
//! containing `Data/Oblivion.esm` and official DLC `.esp`s) and are marked `#[ignore]`
//! so regular CI stays self-contained with zero private paths.

use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_game::data::GameData;
use fnv_game::functions::Ctx;
use fnv_game::game::{Game, GameConfig};
use fnv_game::oblivion_rpg::{OblivionCharacterState, OblivionSpecialization, CLASS_FLAG_GUARD};
use fnv_script::oblivion as obl;
use fnv_script::vm::{ArgValue, Value};
use fnv_script::FunctionTable;
use fnv_sim::{FormId, FormStore, RefTable, SimConfig, World};
use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;

const OFFICIAL_PLUGINS: &[&str] = &[
    "Oblivion.esm",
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

fn load_official_oblivion() -> Option<(Vec<Plugin>, Schema, FunctionTable, serde_json::Value)> {
    let root = std::env::var("NVF_OBLIVION_DATA").ok()?;
    let data_dir = Path::new(&root).join("Data");
    let mut plugins = Vec::new();
    for name in OFFICIAL_PLUGINS {
        let p = data_dir.join(name);
        if p.exists() {
            plugins.push(Plugin::open(&p).unwrap_or_else(|e| panic!("open {name}: {e}")));
        }
    }
    let schema_dir = fnv_esm::schema::schema_dir_for(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas"),
        fnv_esm::HeaderFormat::Tes4,
    );
    let schema = Schema::load_dir(&schema_dir).expect("oblivion schema loads");
    let table = FunctionTable::builtin().expect("builtin table");
    let functions: serde_json::Value = serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).expect("functions.json");
    Some((plugins, schema, table, functions))
}

fn ctx(opcode: u16, on: Option<FormId>) -> Ctx {
    Ctx {
        unit: Arc::from("walkthrough|oblivion"),
        opcode,
        on,
        self_ref: on,
        action_ref: None,
        quest: None,
        inst: None,
        in_condition: false,
    }
}

fn find_quest_by_edid(data: &GameData, edid: &str) -> Option<FormId> {
    data.by_edid(edid).filter(|id| data.quests.contains_key(id))
}

fn collect_stmt_calls(stmt: &fnv_script::ir::Stmt, out: &mut BTreeSet<u16>) {
    use fnv_script::ir::Stmt;
    match stmt {
        Stmt::Call { call } => {
            out.insert(call.opcode);
        }
        Stmt::Set { expr, .. } => collect_expr_calls(expr, out),
        Stmt::If { arms, otherwise } => {
            for arm in arms {
                collect_expr_calls(&arm.cond, out);
                for s in &arm.body {
                    collect_stmt_calls(s, out);
                }
            }
            if let Some(body) = otherwise {
                for s in body {
                    collect_stmt_calls(s, out);
                }
            }
        }
        Stmt::While { body, .. } | Stmt::ForEach { body, .. } => {
            for s in body {
                collect_stmt_calls(s, out);
            }
        }
        Stmt::Unmatched { cond: Some(expr), .. } => collect_expr_calls(expr, out),
        _ => {}
    }
}

fn collect_expr_calls(expr: &fnv_script::ir::Expr, out: &mut BTreeSet<u16>) {
    for tok in &expr.0 {
        if let fnv_script::ir::Token::Call { call } = tok {
            out.insert(call.opcode);
        }
    }
}

#[test]
#[ignore = "requires NVF_OBLIVION_DATA pointing at an official Oblivion install"]
fn real_esm_headless_quest_walkthroughs_and_coverage() {
    let Some((plugins, schema, table, functions)) = load_official_oblivion() else {
        eprintln!("skipping (NVF_OBLIVION_DATA unset)");
        return;
    };
    let lo = LoadOrder::new(&plugins).expect("load order builds");
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let data = GameData::build(&lo, &schema, table, &functions, &refs);
    assert!(data.is_oblivion());

    // Confirm class_flags are loaded from real Oblivion.esm CLAS records (IsGuard support).
    let guard_classes = data.class_flags.values().filter(|&&f| f & CLASS_FLAG_GUARD != 0).count();
    eprintln!("Loaded {} CLAS records ({guard_classes} with CLASS_FLAG_GUARD)", data.class_flags.len());
    assert!(guard_classes >= 1, "expected at least 1 guard class in Oblivion.esm");

    // Verify all collision opcodes resolve to Oblivion names in real TES4 GameData::table.
    for (op, want) in [
        (0x1068, "IsYielding"),
        (0x1075, "SetCrimeGold"),
        (0x1076, "ModCrimeGold"),
        (0x1078, "PosWorld"),
        (0x107C, "PayFineThief"),
        (0x107E, "GotoJail"),
        (0x10AB, "IsPlayerInJail"),
        (0x10C0, "CloseCurrentOblivionGate"),
        (0x10C5, "GetPCFactionSteal"),
        (0x10C6, "SetPCFactionSteal"),
        (0x10E2, "VampireFeed"),
        (0x10EB, "ShowEnchantment"),
        (0x1130, "SetInvestmentGold"),
        (0x116B, "PurgeCellBuffers"),
        (0x116C, "SetPlayerInSEWorld"),
        (0x116D, "GetPlayerInSEWorld"),
        (0x116F, "SetActorsAI"),
        (0x1170, "ClearOwnership"),
    ] {
        assert_eq!(data.table.get(op).map(|f| f.name.as_str()), Some(want), "0x{op:04X}");
    }

    // Verify source_compile::unknown_functions reports 0 unknown functions on official Oblivion plugins!
    let unknown_source = fnv_game::source_compile::unknown_functions(&data.source_units);
    eprintln!("source_compile::unknown_functions = {unknown_source:?}");
    assert!(unknown_source.is_empty(), "expected 0 unknown source functions, got {unknown_source:?}");

    // Check decode/coverage across all loaded scripts, quests, INFOs, and packages.
    let mut handled_ops = BTreeSet::new();
    let mut unhandled_ops = BTreeSet::new();
    let mut ctda_total = 0usize;
    let mut ctda_handled = 0usize;
    let mut ctda_unhandled = std::collections::BTreeMap::<u16, usize>::new();
    for info in data.infos.values() {
        for c in &info.conditions {
            ctda_total += 1;
            let op = 0x1000u16.saturating_add(c.function);
            if obl::is_override_opcode(op) || fnv_game::functions::lookup(op).is_some() || c.function == fnv_game::cond::GET_USED_ITEM_LEVEL {
                ctda_handled += 1;
            } else {
                *ctda_unhandled.entry(c.function).or_default() += 1;
            }
        }
    }
    for pack in data.package_defs.values() {
        for c in &pack.conditions {
            ctda_total += 1;
            let op = 0x1000u16.saturating_add(c.function);
            if obl::is_override_opcode(op) || fnv_game::functions::lookup(op).is_some() || c.function == fnv_game::cond::GET_USED_ITEM_LEVEL {
                ctda_handled += 1;
            } else {
                *ctda_unhandled.entry(c.function).or_default() += 1;
            }
        }
    }
    eprintln!("INFO+PACK CTDA coverage: {ctda_handled}/{ctda_total} unhandled={ctda_unhandled:?}");

    // Run real script execution walkthroughs.
    let world = World::new(&forms, &refs, SimConfig::default());
    let mut g = Game::new(&data, world, GameConfig::default());
    g.player.oblivion = Some(OblivionCharacterState {
        birthsign: Some(FormId(0x0001_FD93)), // The Mage
        class: Some(FormId(0x0002_37A8)),     // Acrobat
        specialization: OblivionSpecialization::Stealth,
        ..Default::default()
    });

    // 1. CharacterGen (Imperial Prison -> Sewer Exit)
    let cg = FormId(0x0002_466E);
    assert!(data.quests.contains_key(&cg));
    g.start_quest(cg);
    g.set_stage(cg, 87);
    g.set_stage(cg, 88);
    let _ = g.call_function(&ctx(obl::OP_SET_CRIME_GOLD, None), &[ArgValue::Value(Value::Num(0.0))]);

    // 2. Main Quest (MQ01 -> MQ02 -> MQ04/MQ05 Kvatch -> MQ06 -> MQ14/MQ15/MQ16)
    for (edid, stage) in [
        ("MQ01", 100),
        ("MQ02", 100),
        ("MQ04", 100),
        ("MQ05", 10),
        ("MQ06", 100),
        ("MQ14", 50),
        ("MQ15", 100),
        ("MQ16", 14),
    ] {
        let q = find_quest_by_edid(&data, edid).unwrap_or_else(|| panic!("missing quest {edid}"));
        g.start_quest(q);
        g.set_stage(q, stage);
    }
    // Sigil stone closes current Oblivion Gate (MQ04/MQ10)
    let _ = g.call_function(&ctx(obl::OP_CLOSE_CURRENT_OBLIVION_GATE, None), &[ArgValue::Value(Value::Num(1.0))]);
    assert!(g.oblivion_scripts.current_gate_closed_count >= 1);

    // 3. Guilds + Arena
    for (edid, stage) in [
        ("FG00Expulsion", 10),
        ("FGC01Rats", 100),
        ("MG00General", 10),
        ("MGExpulsion01", 10),
        ("TG02Taxes", 10),
        ("TG03Elven", 10),
        ("TG04Mistake", 10),
        ("TGExpelled", 10),
        ("TGStolenGoods", 25),
        ("Dark01Knife", 100),
        ("DarkExileControl", 10),
        ("ArenaDialogue", 10),
    ] {
        let q = find_quest_by_edid(&data, edid).unwrap_or_else(|| panic!("missing quest {edid}"));
        g.start_quest(q);
        g.set_stage(q, stage);
    }

    // 4. Knights of the Nine (Knights.esp)
    for edid in ["ND01", "ND02", "ND04", "ND10"] {
        let q = find_quest_by_edid(&data, edid).unwrap_or_else(|| panic!("missing KotN quest {edid}"));
        g.start_quest(q);
        g.set_stage(q, 200);
    }

    // 5. Shivering Isles (SE* inside Oblivion.esm)
    for (edid, stage) in [("SE02", 200), ("SE06", 200), ("SE13", 200), ("SE45", 200)] {
        let q = find_quest_by_edid(&data, edid).unwrap_or_else(|| panic!("missing SI quest {edid}"));
        g.start_quest(q);
        g.set_stage(q, stage);
    }

    // 6. MS26 (Other quest using SetClass) + Small DLC startup quests
    let ms26 = find_quest_by_edid(&data, "MS26").expect("missing quest MS26");
    g.start_quest(ms26);
    g.set_stage(ms26, 100);
    let fg_faction = data.by_edid("FightersGuild").unwrap_or(FormId(0x0002_2296));
    let _ = g.call_function(&ctx(obl::OP_SET_PC_FACTION_STEAL, None), &[ArgValue::Value(Value::Ref(fg_faction.0)), ArgValue::Value(Value::Num(1.0))]);
    assert_eq!(g.call_function(&ctx(obl::OP_GET_PC_FACTION_STEAL, None), &[ArgValue::Value(Value::Ref(fg_faction.0))]), Value::Num(1.0));
    let audens_class = FormId(0x0002_3784);
    let audens_ref = data.by_edid("AudensAvidiusRef").unwrap_or(FormId(0x0002_8000));
    let _ = g.call_function(&ctx(obl::OP_SET_CLASS, Some(audens_ref)), &[ArgValue::Value(Value::Ref(audens_class.0))]);
    let _ = g.call_function(&ctx(obl::OP_SET_PLAYER_IN_SE_WORLD, None), &[ArgValue::Value(Value::Num(1.0))]);
    assert_eq!(g.call_function(&ctx(obl::OP_GET_PLAYER_IN_SE_WORLD, None), &[]), Value::Num(1.0));

    // Save/Reload round-trip across the playthrough stress chain!
    let saved_attributes = g.player.oblivion.as_ref().map(|o| o.attributes);
    let saved_skills = g.player.oblivion.as_ref().map(|o| o.skills);
    let saved_closed = g.oblivion_scripts.current_gate_closed_count;
    let snap_bytes = serde_json::to_vec(&g.checked_snapshot().expect("playthrough snapshot")).expect("serialize snapshot");
    let snap: fnv_game::game::GameSnapshot = serde_json::from_slice(&snap_bytes).expect("deserialize snapshot");
    let reload_world = World::new(&forms, &refs, SimConfig::default());
    let mut g = Game::restore(&data, reload_world, GameConfig::default(), &snap).expect("restore playthrough snapshot");
    assert_eq!(g.player.oblivion.as_ref().map(|o| o.attributes), saved_attributes, "attributes survive reload");
    assert_eq!(g.player.oblivion.as_ref().map(|o| o.skills), saved_skills, "skills survive reload");
    assert!(g.quests.contains_key(&ms26), "MS26 quest survives reload");
    assert_eq!(g.oblivion_scripts.current_gate_closed_count, saved_closed, "closed gates survive reload");
    assert_eq!(g.call_function(&ctx(obl::OP_GET_PC_FACTION_STEAL, None), &[ArgValue::Value(Value::Ref(fg_faction.0))]), Value::Num(1.0), "faction steal survives reload");
    assert_eq!(g.oblivion_scripts.actor_class_overrides.get(&audens_ref), Some(&audens_class), "SetClass override survives reload");
    assert_eq!(g.call_function(&ctx(obl::OP_GET_PLAYER_IN_SE_WORLD, None), &[]), Value::Num(1.0), "SE world flag survives reload");

    for edid in [
        "DLCBattlehornCastle",
        "DLCFrostcragSpire",
        "DLCHorseArmor",
        "DL9MehrunesQuest",
        "DLCOrrery",
        "DLC06ThievesDen",
        "DLCDeepscorn",
    ] {
        let q = find_quest_by_edid(&data, edid).unwrap_or_else(|| panic!("missing DLC quest {edid}"));
        g.start_quest(q);
    }

    for _ in 0..5 {
        g.tick();
    }

    // Count decode errors in real Oblivion scripts & DLCOrrery PosWorld specifically.
    let orrery_uid = data.by_edid("DLCOrreryQuestScript").and_then(|id| data.scripts.get(&id)).copied();
    assert!(orrery_uid.is_some(), "DLCOrreryQuestScript must be loaded");
    let orrery_raw = orrery_uid.map_or(0, |uid| data.units[uid].raw);
    let mut all_ops = BTreeSet::new();
    let mut total_raw = 0usize;
    for unit in &data.units {
        total_raw += unit.raw;
        for block in &unit.program.blocks {
            for stmt in &block.body {
                collect_stmt_calls(stmt, &mut all_ops);
            }
        }
        for stmt in &unit.program.top {
            collect_stmt_calls(stmt, &mut all_ops);
        }
    }
    for op in all_ops {
        if obl::is_override_opcode(op) || fnv_game::functions::lookup(op).is_some() {
            handled_ops.insert(op);
        } else {
            unhandled_ops.insert(op);
        }
    }
    assert_eq!(orrery_raw, 0, "DLCOrreryQuestScript PosWorld must decode with zero raw pieces");
    eprintln!("Real-plugin SCDA decode: {} units, total_raw={total_raw}, orrery_raw={orrery_raw}", data.units.len());

    // None of our 14 collision opcodes or key P0/P1 opcodes may appear in g.unhandled.
    let must_handle = [
        obl::OP_SET_CRIME_GOLD,
        obl::OP_MOD_CRIME_GOLD,
        obl::OP_POS_WORLD,
        obl::OP_PAY_FINE,
        obl::OP_PAY_FINE_THIEF,
        obl::OP_GOTO_JAIL,
        obl::OP_CLOSE_CURRENT_OBLIVION_GATE,
        obl::OP_CLOSE_OBLIVION_GATE,
        obl::OP_FORCE_CLOSE_OBLIVION_GATE,
        obl::OP_MOD_PC_FAME,
        obl::OP_MOD_PC_INFAMY,
        obl::OP_MOD_PC_SKILL,
        obl::OP_MOD_FACTION_REACTION,
        obl::OP_GET_GOLD,
        obl::OP_GET_AMOUNT_SOLD_STOLEN,
        obl::OP_MOD_AMOUNT_SOLD_STOLEN,
        obl::OP_SET_PC_EXPELLED,
        obl::OP_GET_PC_FACTION_MURDER,
        obl::OP_SET_PC_FACTION_MURDER,
        obl::OP_GET_PC_FACTION_STEAL,
        obl::OP_SET_PC_FACTION_STEAL,
        obl::OP_GET_CRIME_KNOWN,
        obl::OP_IS_ACTOR_USING_A_TORCH,
        obl::OP_SET_CLASS,
        obl::OP_IS_PLAYER_IN_JAIL,
        obl::OP_GET_PLAYER_IN_SE_WORLD,
        obl::OP_GET_DISEASE,
        obl::OP_IS_SHIELD_OUT,
        obl::OP_IS_YIELDING,
        obl::OP_GET_CRIME,
        obl::OP_GET_BRIBE_AMOUNT,
        obl::OP_GET_INVESTMENT_GOLD,
        obl::OP_GET_LAST_PERSUASION,
        obl::OP_IS_CONTINUING_PACKAGE_PC_NEAR,
        obl::OP_GET_SERVICE_REFUSAL,
        obl::OP_GET_PC_FACTION_ATTACK,
        obl::OP_SET_PC_FACTION_ATTACK,
        obl::OP_SET_FORCE_RUN,
        obl::OP_ENABLE_LINKED_PATH_POINTS,
        obl::OP_DISABLE_LINKED_PATH_POINTS,
        obl::OP_IS_RIDING_HORSE,
        obl::OP_IS_PLAYERS_LAST_RIDDEN_HORSE,
        obl::OP_PLAY_MAGIC_SHADER_VISUALS,
        obl::OP_STOP_MAGIC_SHADER_VISUALS,
        obl::OP_PURGE_CELL_BUFFERS,
        obl::OP_SET_PLAYER_IN_SE_WORLD,
        obl::OP_SET_ACTORS_AI,
        obl::OP_CLEAR_OWNERSHIP,
        obl::OP_SHOW_ENCHANTMENT,
        obl::OP_SET_INVESTMENT_GOLD,
        obl::OP_VAMPIRE_FEED,
    ];
    for op in must_handle {
        assert!(!g.unhandled.contains_key(&op), "opcode 0x{op:04X} landed in g.unhandled!");
    }

    eprintln!(
        "W2.3 Real-ESM Walkthrough complete: fame={} infamy={} crime_gold={} closed_gates={} current_closed={} | unhandled_during_walkthrough={:?} | ctda_handled={ctda_handled}/{ctda_total} | scpt_op_handled={} scpt_op_unhandled={} ({:?})",
        g.oblivion_scripts.fame,
        g.oblivion_scripts.infamy,
        g.oblivion_scripts.crime_gold,
        g.oblivion_scripts.closed_gates.len(),
        g.oblivion_scripts.current_gate_closed_count,
        g.unhandled.keys().map(|o| format!("0x{o:04X}")).collect::<Vec<_>>(),
        handled_ops.len(),
        unhandled_ops.len(),
        unhandled_ops.iter().map(|o| format!("0x{o:04X}")).collect::<Vec<_>>(),
    );
    assert!(ctda_unhandled.is_empty(), "expected 0 unhandled INFO+PACK CTDAs, got {ctda_unhandled:?}");
    assert!(unhandled_ops.is_empty(), "expected 0 unhandled SCPT opcodes, got {:?}", unhandled_ops.iter().map(|o| format!("0x{o:04X}")).collect::<Vec<_>>());
}
