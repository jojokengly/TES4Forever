//! Surgical regression & parity tests for Native Oblivion P0/P1 core fixes (`T73`):
//! - P0-1 & P0-2: TES4 `QUST.QSTA` targets without `QOBJ`, legacy 20-byte `CTDT` on `QUST`,
//!   and `Game::check_quest_targets` exposure for compass/map markers (plus real `Oblivion.esm`
//!   count == 1,228 check).
//! - P0-3: Interactive `OP_MESSAGE_BOX` (`0x1000`) choice prompt (no auto-click on button 0).
//! - P0-4: `OP_CAST` (`0x101E`) -> `on_magic_effect_hit` (including TES4 4-byte `SPEL.EFID` FourCC).
//! - P0-5: `OP_POS_WORLD` (`0x1078`) exterior cell AND worldspace transfer + `EventKind::Moved`.
//! - P0-7: `OP_GOTO_JAIL` (`player_in_jail = true` + teleport + Evidence Chest), `CTDA_IS_YIELDING`,
//!   `Begin OnAlarm` (`0x000D`) runtime dispatch.
//! - P1-1: `"Quest Updated"` banners on `SetStage` for Oblivion `CNAM` logs.
//! - P1-2: TES4 `PKDT` type `11` -> `PackageType::CastMagic` (FNV unaffected) + `IsContinuingPackagePCNear`.
//! - P1-3: `GameSnapshot` round-trip persistence for ALL `OblivionWorldState` systems with zero
//!   FNV save-format footprint + `EssLoadedSave -> GameSnapshot` + `fnv_save::list()` `.ess` discovery.
//! - Consolidation: unified Crime/Arrest, Horses, Wayshrines, and Vampirism state on `Game`.

use fnv_esm::{HeaderFormat, LoadOrder, Plugin, Schema};
use fnv_game::cond::{Cmp, Condition, Operand, RunOn};
use fnv_game::data::GameData;
use fnv_save_convert::ess_convert::{ess_to_game_snapshot, EssConvertOptions};
use fnv_game::functions::Ctx;
use fnv_game::game::{Game, GameConfig, GameSnapshot, OblivionWorldState};
use fnv_game::oblivion_dlc::{
    use_font_of_renewal, WRLD_SE_WORLD,
};
use fnv_game::oblivion_gates::{
    enter_oblivion_gate_on_game, ArenaRank, PlayerHouseId,
};
use fnv_game::oblivion_living_world::{
    advance_disease_hours, equip_horse_armor, pray_at_chapel_altar_on_game,
    register_horse_on_game, ActiveDisease, ChapelPrayerOutcome, FloraNode, HorseArmorKind,
    HorseState, NineDivine, VampirismStage, FORM_NIRNROOT_INGREDIENT, FORM_NIRNROOT_PLANT,
    FORM_VAMP_DISEASE,
};
use fnv_game::oblivion_rpg::{OblivionAttribute, OblivionCharacterState, OblivionSkill};
use fnv_game::oblivion_scripts::GOLD_001;
use fnv_game::oblivion_systems::{
    record_stolen_item, report_crime, report_crime_with_alarm, resolve_arrest, ArrestChoice,
    ArrestOutcome, CrimeKind, HorseDef,
};
use fnv_game::package::{flags as pkg_flags, PackageDef, PackageType};
use fnv_game::trace::EventKind;
use fnv_save::ess::{
    load_ess, EssSystemTime, CHANGE_ACTOR_BASE_ATTRIBUTES, CHANGE_ACTOR_BASE_FACTION, CHANGE_ACTOR_BASE_SKILL,
    CHANGE_ACTOR_BASE_SPELLLIST, CHANGE_FORM_FLAGS, CHANGE_GLOB_VALUE, CHANGE_QUST_FLAGS,
    CHANGE_QUST_SCRIPT_VARS, CHANGE_QUST_STAGES, CHANGE_REFR_INVENTORY,
    ESS_MAGIC, PLAYER_BASE_FORM_ID, PLAYER_REF_FORM_ID,
};
use fnv_save::{SaveGameKind, SaveHeader, SaveKind};
use fnv_script::oblivion as obl;
use fnv_script::vm::{ArgValue, Value};
use fnv_script::FunctionTable;
use fnv_sim::{FormId, FormStore, RefTable, SimConfig, World};
use std::path::Path;
use std::sync::Arc;

// ---- Synthetic TES4 / FNV plugin builders ------------------------------------

fn sub(sig: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(6 + data.len());
    out.extend_from_slice(sig);
    out.extend_from_slice(&(data.len() as u16).to_le_bytes());
    out.extend_from_slice(data);
    out
}

fn rec(sig: &[u8; 4], form_id: u32, flags: u32, payload: &[u8], tes4: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity((if tes4 { 20 } else { 24 }) + payload.len());
    out.extend_from_slice(sig);
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&form_id.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes()); // version control
    if !tes4 {
        out.extend_from_slice(&15u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
    }
    out.extend_from_slice(payload);
    out
}

fn grup_top(label: &[u8; 4], body: &[u8], tes4: bool) -> Vec<u8> {
    let hdr = if tes4 { 20u32 } else { 24u32 };
    let mut out = Vec::with_capacity(hdr as usize + body.len());
    out.extend_from_slice(b"GRUP");
    out.extend_from_slice(&(hdr + body.len() as u32).to_le_bytes());
    out.extend_from_slice(label);
    out.extend_from_slice(&0u32.to_le_bytes()); // Top group
    out.extend_from_slice(&0u32.to_le_bytes()); // stamp
    if !tes4 {
        out.extend_from_slice(&0u32.to_le_bytes());
    }
    out.extend_from_slice(body);
    out
}

fn grup_children(parent_id: u32, group_type: u32, body: &[u8], tes4: bool) -> Vec<u8> {
    let hdr = if tes4 { 20u32 } else { 24u32 };
    let mut out = Vec::with_capacity(hdr as usize + body.len());
    out.extend_from_slice(b"GRUP");
    out.extend_from_slice(&(hdr + body.len() as u32).to_le_bytes());
    out.extend_from_slice(&parent_id.to_le_bytes());
    out.extend_from_slice(&group_type.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    if !tes4 {
        out.extend_from_slice(&0u32.to_le_bytes());
    }
    out.extend_from_slice(body);
    out
}

fn build_plugin(tes4: bool, groups: &[Vec<u8>]) -> Vec<u8> {
    let mut hedr = Vec::new();
    hedr.extend_from_slice(&(if tes4 { 1.0f32 } else { 1.34f32 }).to_le_bytes());
    hedr.extend_from_slice(&0i32.to_le_bytes());
    hedr.extend_from_slice(&0x800u32.to_le_bytes());
    let mut out = rec(b"TES4", 0, 1, &sub(b"HEDR", &hedr), tes4);
    for g in groups {
        out.extend_from_slice(g);
    }
    out
}

fn build_game_data(tes4: bool, groups: &[Vec<u8>]) -> (GameData, FormStore, RefTable) {
    build_layers(tes4, groups, &[])
}

fn build_layers(tes4: bool, groups: &[Vec<u8>], patch: &[Vec<u8>]) -> (GameData, FormStore, RefTable) {
    let mut all_groups = Vec::with_capacity(groups.len() + 2);
    // Always include Player base NPC_ (0x07) + persistent PLAYER_REF (0x14) so
    // World::add_item / item_count / inventory operations work on FormId::PLAYER_REF.
    all_groups.push(grup_top(
        b"NPC_",
        &rec(b"NPC_", 0x0000_0007, 0, &sub(b"EDID", b"Player\0"), tes4),
        tes4,
    ));
    let mut pcell = Vec::new();
    pcell.extend_from_slice(&sub(b"EDID", b"PlayerStartCell\0"));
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
    all_groups.push(grup_top(b"CELL", &pcell_group, tes4));
    all_groups.extend_from_slice(groups);

    let name = if tes4 { "Oblivion.esm" } else { "FalloutNV.esm" };
    let bytes = build_plugin(tes4, &all_groups);
    let plugin = Plugin::parse(&bytes, name.into()).expect("parse synthetic plugin");
    let mut plugins = vec![plugin];
    if !patch.is_empty() {
        let mut bytes = build_plugin(tes4, &[]);
        bytes.extend(sub(b"MAST", b"Oblivion.esm\0"));
        bytes.extend(sub(b"DATA", &[0; 8]));
        let size = (bytes.len() - 20) as u32;
        bytes[4..8].copy_from_slice(&size.to_le_bytes());
        bytes.extend(patch.concat());
        plugins.push(Plugin::parse(&bytes, "Prism.esp".into()).unwrap());
    }
    let lo = LoadOrder::new(&plugins).expect("load order");
    let schema_dir = fnv_esm::schema::schema_dir_for(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas"),
        if tes4 { HeaderFormat::Tes4 } else { HeaderFormat::Fallout },
    );
    let schema = Schema::load_dir(&schema_dir).expect("schema loads");
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let table = FunctionTable::builtin().expect("builtin table");
    let functions: serde_json::Value =
        serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).expect("functions.json");
    let data = GameData::build(&lo, &schema, table, &functions, &refs);
    (data, forms, refs)
}

fn make_ctx(opcode: u16, on: Option<FormId>) -> Ctx {
    Ctx {
        unit: Arc::from("test|oblivion_parity"),
        opcode,
        on,
        self_ref: on,
        action_ref: None,
        quest: None,
        inst: None,
        in_condition: false,
    }
}

/// Builds a 20-byte legacy TES4 `CTDT` subrecord (type=Equal, value, function, p1, p2).
fn ctdt_eq(func: u16, p1: u32, p2: u32, value: f32) -> Vec<u8> {
    let mut buf = Vec::with_capacity(20);
    buf.push(0x00); // Equal (0 << 5)
    buf.extend_from_slice(&[0u8; 3]);
    buf.extend_from_slice(&value.to_le_bytes());
    buf.extend_from_slice(&u32::from(func).to_le_bytes());
    buf.extend_from_slice(&p1.to_le_bytes());
    buf.extend_from_slice(&p2.to_le_bytes());
    sub(b"CTDT", &buf)
}

/// Builds a TES4 `QSTA` subrecord (4-byte target FormID + 1-byte flags + 3 pad bytes).
fn qsta(target: u32, ignores_locks: bool) -> Vec<u8> {
    let mut buf = Vec::with_capacity(8);
    buf.extend_from_slice(&target.to_le_bytes());
    buf.push(u8::from(ignores_locks));
    buf.extend_from_slice(&[0u8; 3]);
    sub(b"QSTA", &buf)
}

/// Builds an `SCPT` record with compiled `SCDA` bytecode and `SCRO` ref table.
fn scpt_rec(form_id: u32, edid: &str, scda: &[u8], refs: &[u32], tes4: bool) -> Vec<u8> {
    let mut schr = [0u8; 20];
    schr[4..8].copy_from_slice(&(refs.len() as u32).to_le_bytes());
    schr[8..12].copy_from_slice(&(scda.len() as u32).to_le_bytes());
    // SCHR flags bit 0 = Enabled (`GameData::enabled_script`).
    schr[18..20].copy_from_slice(&1u16.to_le_bytes());
    let mut body = Vec::new();
    body.extend_from_slice(&sub(b"EDID", format!("{edid}\0").as_bytes()));
    body.extend_from_slice(&sub(b"SCHR", &schr));
    body.extend_from_slice(&sub(b"SCDA", scda));
    for &r in refs {
        body.extend_from_slice(&sub(b"SCRO", &r.to_le_bytes()));
    }
    rec(b"SCPT", form_id, 0, &body, tes4)
}

/// Compiles a minimal `Begin <event> [<param>] \n SetStage <quest_ref_idx=1> <stage> \n End` SCDA.
fn build_event_setstage_scda(event_code: u16, param: &[u8], stage: i32) -> Vec<u8> {
    let mut inner = Vec::new();
    // Call SetStage (0x1039) with 2 params: r\x01\x00 + n<stage:i32>
    let mut call_args = Vec::new();
    call_args.extend_from_slice(&2u16.to_le_bytes());
    call_args.push(b'r');
    call_args.extend_from_slice(&1u16.to_le_bytes());
    call_args.push(b'n');
    call_args.extend_from_slice(&stage.to_le_bytes());
    inner.extend_from_slice(&0x1039u16.to_le_bytes());
    inner.extend_from_slice(&(call_args.len() as u16).to_le_bytes());
    inner.extend_from_slice(&call_args);

    let mut begin_body = Vec::new();
    begin_body.extend_from_slice(&event_code.to_le_bytes());
    begin_body.extend_from_slice(&(inner.len() as u32).to_le_bytes());
    begin_body.extend_from_slice(param);

    let mut scda = Vec::new();
    // ScriptName (0x001D, len 0)
    scda.extend_from_slice(&0x001Du16.to_le_bytes());
    scda.extend_from_slice(&0u16.to_le_bytes());
    // Begin (0x0010)
    scda.extend_from_slice(&0x0010u16.to_le_bytes());
    scda.extend_from_slice(&(begin_body.len() as u16).to_le_bytes());
    scda.extend_from_slice(&begin_body);
    // Body statements
    scda.extend_from_slice(&inner);
    // End (0x0011, len 0)
    scda.extend_from_slice(&0x0011u16.to_le_bytes());
    scda.extend_from_slice(&0u16.to_le_bytes());
    scda
}

// ---- P0-1 & P0-2: QUST.QSTA (no QOBJ) + CTDT + check_quest_targets -----------

#[test]
fn oblivion_qust_qsta_without_qobj_and_ctdt_conditions_expose_targets() {
    let quest_id = 0x0000_1100u32;
    let target_a = 0x0000_2201u32;
    let target_b = 0x0000_2202u32;

    // TES4 QUST with no QOBJ, 2 stages (10, 20), and 2 top-level QSTA targets gated by
    // legacy 20-byte CTDT GetStage (func 58) == 10 vs == 20.
    let mut qust = Vec::new();
    qust.extend_from_slice(&sub(b"EDID", b"MQTest\0"));
    qust.extend_from_slice(&sub(b"FULL", b"Deliver the Amulet\0"));
    qust.extend_from_slice(&sub(b"DATA", &[0x01, 50])); // start-enabled, priority 50
    // Quest-level legacy CTDT (GetStage MQTest >= 0 -> 58, quest, 0 == 0)
    qust.extend_from_slice(&ctdt_eq(58, quest_id, 0, 0.0));
    // Stage 10 with CNAM log
    qust.extend_from_slice(&sub(b"INDX", &10i16.to_le_bytes()));
    qust.extend_from_slice(&sub(b"QSDT", &[0u8]));
    qust.extend_from_slice(&sub(b"CNAM", b"I must bring the Amulet to Jauffre at Weynon Priory.\0"));
    // Stage 20 with CNAM log
    qust.extend_from_slice(&sub(b"INDX", &20i16.to_le_bytes()));
    qust.extend_from_slice(&sub(b"QSDT", &[0u8]));
    qust.extend_from_slice(&sub(b"CNAM", b"Jauffre asked me to find Martin in Kvatch.\0"));
    // Top-level QSTA target A (ignores_locks=true), gated on legacy CTDT GetStage(quest)==10
    qust.extend_from_slice(&qsta(target_a, true));
    qust.extend_from_slice(&ctdt_eq(58, quest_id, 0, 10.0));
    // Top-level QSTA target B (ignores_locks=false), gated on legacy CTDT GetStage(quest)==20
    qust.extend_from_slice(&qsta(target_b, false));
    qust.extend_from_slice(&ctdt_eq(58, quest_id, 0, 20.0));

    let groups = [grup_top(b"QUST", &rec(b"QUST", quest_id, 0, &qust, true), true)];
    let (data, forms, refs) = build_game_data(true, &groups);

    let qdef = data.quests.get(&FormId(quest_id)).expect("MQTest decoded");
    assert_eq!(qdef.conditions.len(), 1, "legacy quest-level CTDT decoded");
    assert_eq!(qdef.targets.len(), 2, "both top-level QSTA targets decoded without QOBJ");
    assert_eq!(qdef.targets[0].target, Some(FormId(target_a)));
    assert!(qdef.targets[0].ignores_locks);
    assert_eq!(qdef.targets[0].conditions.len(), 1, "target A legacy CTDT decoded");
    assert_eq!(qdef.targets[1].target, Some(FormId(target_b)));
    assert!(!qdef.targets[1].ignores_locks);
    assert_eq!(qdef.targets[1].conditions.len(), 1, "target B legacy CTDT decoded");

    let world = World::new(&forms, &refs, SimConfig::default());
    let mut g = Game::new(&data, world, GameConfig {
        modal_message_boxes: false,
        ..Default::default()
    });

    // Stopped quest exposes 0 targets.
    assert!(g.check_quest_targets(FormId(quest_id)).is_empty());

    // Stage 10 -> target A shown, target B hidden + P1-1 Quest Updated banner emitted!
    assert!(g.set_stage(FormId(quest_id), 10));
    let checks10 = g.check_quest_targets(FormId(quest_id));
    assert_eq!(checks10.len(), 2);
    assert_eq!(checks10[0].target, FormId(target_a));
    assert!(checks10[0].shown);
    assert!(checks10[0].ignores_locks);
    assert_eq!(checks10[1].target, FormId(target_b));
    assert!(!checks10[1].shown);

    // P1-1: Verify "Quest Updated" banner emitted on SetStage with CNAM log!
    assert_eq!(g.oblivion_scripts.quest_updates.len(), 1);
    assert_eq!(g.oblivion_scripts.quest_updates[0].quest, FormId(quest_id));
    assert_eq!(g.oblivion_scripts.quest_updates[0].stage, 10);
    assert_eq!(g.oblivion_scripts.quest_updates[0].title, "Deliver the Amulet");
    assert!(g.oblivion_scripts.quest_updates[0].log.contains("Jauffre"));
    assert!(
        g.oblivion_scripts.messages.iter().any(|m| m.text.starts_with("Quest Updated: Deliver the Amulet")),
        "Quest Updated message emitted"
    );
    assert!(
        g.events.iter().any(|e| matches!(&e.kind, EventKind::NoteShown { text, .. } if text.starts_with("Quest Updated: Deliver the Amulet"))),
        "EventKind::NoteShown emitted for Quest Updated banner"
    );

    // Stage 20 -> target A hidden, target B shown.
    assert!(g.set_stage(FormId(quest_id), 20));
    let checks20 = g.check_quest_targets(FormId(quest_id));
    assert!(!checks20[0].shown);
    assert!(checks20[1].shown);
    assert_eq!(g.oblivion_scripts.quest_updates.len(), 2);

    // Completed quest exposes 0 targets.
    g.quest(FormId(quest_id)).completed = true;
    assert!(g.check_quest_targets(FormId(quest_id)).is_empty());
}

// ---- P0-3: Interactive MessageBox (no auto-click button 0) -------------------

#[test]
fn oblivion_messagebox_interactive_vs_ok_vs_headless() {
    let (data, forms, refs) = build_game_data(true, &[]);
    let args = vec![
        ArgValue::Str("Do you wish to revise your character?".into()),
        ArgValue::Vars(vec![]),
        ArgValue::Str("Edit Race".into()),
        ArgValue::Str("Edit Birthsign".into()),
        ArgValue::Str("Exit Sewers".into()),
    ];

    // 1. Default interactive mode: waits with pressed == None until player chooses button 2.
    {
        let world = World::new(&forms, &refs, SimConfig::default());
        let mut g = Game::new(&data, world, GameConfig::default());
        g.call_function(&make_ctx(obl::OP_MESSAGE_BOX, None), &args);
        assert!(g.front_box_state().is_some_and(|b| b.waiting() && b.buttons == 3));
        assert_eq!(g.call_function(&make_ctx(0x101F, None), &[]), Value::Num(-1.0));
        g.set_front_box_button(2).expect("press button 2");
        g.close_menu();
        assert_eq!(g.call_function(&make_ctx(0x101F, None), &[]), Value::Num(2.0));
        assert_eq!(g.call_function(&make_ctx(0x101F, None), &[]), Value::Num(-1.0));
    }

    // 2. answer_ok_boxes mode: 0-button OK box auto-answers 0, multi-button choice STILL waits.
    {
        let world = World::new(&forms, &refs, SimConfig::default());
        let cfg = GameConfig { answer_ok_boxes: true, ..GameConfig::default() };
        let mut g = Game::new(&data, world, cfg);
        let ok_only = vec![ArgValue::Str("Info popup".into()), ArgValue::Vars(vec![])];
        g.call_function(&make_ctx(obl::OP_MESSAGE_BOX, None), &ok_only);
        assert!(g.front_box_state().is_none(), "OK-only box auto-answered when answer_ok_boxes=true");
        assert_eq!(g.call_function(&make_ctx(0x101F, None), &[]), Value::Num(0.0));

        g.call_function(&make_ctx(obl::OP_MESSAGE_BOX, None), &args);
        assert!(g.front_box_state().is_some_and(|b| b.waiting()), "multi-button choice still waits");
        assert_eq!(g.call_function(&make_ctx(0x101F, None), &[]), Value::Num(-1.0));
    }

    // 3. Explicit non-modal headless mode: pre-selects button 0.
    {
        let world = World::new(&forms, &refs, SimConfig::default());
        let cfg = GameConfig { modal_message_boxes: false, ..GameConfig::default() };
        let mut g = Game::new(&data, world, cfg);
        g.call_function(&make_ctx(obl::OP_MESSAGE_BOX, None), &args);
        assert_eq!(g.call_function(&make_ctx(0x101F, None), &[]), Value::Num(0.0));
        assert_eq!(g.call_function(&make_ctx(0x101F, None), &[]), Value::Num(-1.0));
    }
}

// ---- P0-4: OP_CAST (0x101E) -> on_magic_effect_hit (incl. TES4 4CC EFID) -----

#[test]
fn oblivion_op_cast_dispatches_on_magic_effect_hit_with_tes4_fourcc() {
    let quest_id = 0x0000_1200u32;
    let pillar_script = 0x0000_1201u32;
    let pillar_base = 0x0000_1202u32;
    let pillar_ref = 0x0000_1203u32;
    let flare_spell = 0x0000_1204u32;
    let cell_id = 0x0000_1205u32;

    // QUST with stage 50
    let mut qust = Vec::new();
    qust.extend_from_slice(&sub(b"EDID", b"MG10VahtacenTest\0"));
    qust.extend_from_slice(&sub(b"INDX", &50i16.to_le_bytes()));
    qust.extend_from_slice(&sub(b"QSDT", &[0u8]));

    // SPEL with TES4 4-byte ASCII EFID "FIDG" (Fire Damage)
    let mut spel = Vec::new();
    spel.extend_from_slice(&sub(b"EDID", b"StandardFireDamageTarget1Novice\0"));
    spel.extend_from_slice(&sub(b"EFID", b"FIDG"));

    // Pillar script: `Begin OnMagicEffectHit FIDG -> SetStage MG10VahtacenTest 50`
    // Param encoded as 1 param (`u16=1`), tagged int `b'n'` + 4CC `b"FIDG"` LE u32.
    let mut hit_param = Vec::new();
    hit_param.extend_from_slice(&1u16.to_le_bytes());
    hit_param.push(b'n');
    hit_param.extend_from_slice(b"FIDG");
    let scda = build_event_setstage_scda(fnv_game::game::event::ON_MAGIC_EFFECT_HIT, &hit_param, 50);

    // ACTI base with SCRI = pillar_script
    let mut acti = Vec::new();
    acti.extend_from_slice(&sub(b"EDID", b"VahtacenPillar\0"));
    acti.extend_from_slice(&sub(b"SCRI", &pillar_script.to_le_bytes()));

    // Interior CELL + placed REFR for pillar
    let mut cell_body = Vec::new();
    cell_body.extend_from_slice(&sub(b"EDID", b"Vahtacen02\0"));
    cell_body.extend_from_slice(&sub(b"DATA", &[1u8])); // Interior
    let mut refr_body = Vec::new();
    refr_body.extend_from_slice(&sub(b"NAME", &pillar_base.to_le_bytes()));
    let cell_group = [
        rec(b"CELL", cell_id, 0, &cell_body, true),
        grup_children(
            cell_id,
            6, // CellChildren
            &grup_children(cell_id, 8, &rec(b"REFR", pillar_ref, 0, &refr_body, true), true),
            true,
        ),
    ]
    .concat();

    let groups = [
        grup_top(b"QUST", &rec(b"QUST", quest_id, 0, &qust, true), true),
        grup_top(b"SPEL", &rec(b"SPEL", flare_spell, 0, &spel, true), true),
        grup_top(b"SCPT", &scpt_rec(pillar_script, "VahtacenPillarScript", &scda, &[quest_id], true), true),
        grup_top(b"ACTI", &rec(b"ACTI", pillar_base, 0, &acti, true), true),
        grup_top(b"CELL", &cell_group, true),
    ];

    let (data, forms, refs) = build_game_data(true, &groups);
    let fidg_id = FormId(u32::from_le_bytes(*b"FIDG"));
    assert_eq!(
        data.effect_items.get(&FormId(flare_spell)).and_then(|v| v.first()).map(|e| e.effect),
        Some(fidg_id),
        "TES4 SPEL 4-byte ASCII EFID FIDG decoded into GameData::effect_items"
    );

    let world = World::new(&forms, &refs, SimConfig::default());
    let mut g = Game::new(&data, world, GameConfig::default());

    assert_eq!(g.quests.get(&FormId(quest_id)).map(|q| q.stage()), None);
    let res = g.call_function(
        &make_ctx(obl::OP_CAST, Some(FormId::PLAYER_REF)),
        &[
            ArgValue::Value(Value::Ref(flare_spell)),
            ArgValue::Value(Value::Ref(pillar_ref)),
        ],
    );
    assert_eq!(res, Value::Num(1.0));
    assert_eq!(
        g.quests.get(&FormId(quest_id)).map(|q| q.stage()),
        Some(50),
        "OP_CAST fired Begin OnMagicEffectHit FIDG and advanced MG10VahtacenTest to stage 50"
    );
}

// ---- P0-5: OP_POS_WORLD (0x1078) changes cell AND worldspace -----------------

#[test]
fn oblivion_op_pos_world_changes_cell_and_worldspace() {
    let tamriel_wrld = 0x0000_003Cu32;
    let tamriel_cell = 0x0000_3001u32;
    let se_wrld = WRLD_SE_WORLD.0;
    let se_cell = 0x0000_3002u32;

    let make_wrld = |wrld_id: u32, edid: &str, cell_id: u32, gx: i32, gy: i32| -> Vec<u8> {
        let mut cell = Vec::new();
        let mut xclc = Vec::new();
        xclc.extend_from_slice(&gx.to_le_bytes());
        xclc.extend_from_slice(&gy.to_le_bytes());
        cell.extend_from_slice(&sub(b"DATA", &[0u8])); // exterior
        cell.extend_from_slice(&sub(b"XCLC", &xclc));
        let mut out = rec(b"WRLD", wrld_id, 0, &sub(b"EDID", format!("{edid}\0").as_bytes()), true);
        out.extend_from_slice(&grup_children(
            wrld_id,
            1, // WorldChildren
            &rec(b"CELL", cell_id, 0, &cell, true),
            true,
        ));
        out
    };

    let mut wrld_group_body = make_wrld(tamriel_wrld, "Tamriel", tamriel_cell, 0, 0);
    wrld_group_body.extend_from_slice(&make_wrld(se_wrld, "SEWorld", se_cell, 2, -1));
    let groups = [grup_top(b"WRLD", &wrld_group_body, true)];

    let (data, forms, refs) = build_game_data(true, &groups);
    let world = World::new(&forms, &refs, SimConfig::default());
    let mut g = Game::new(&data, world, GameConfig::default());

    // Start player in Tamriel exterior cell (0,0).
    g.world.get(FormId::PLAYER_REF).unwrap().cell = Some(FormId(tamriel_cell));
    assert_eq!(g.world.worldspace_of(FormId::PLAYER_REF), Some(FormId(tamriel_wrld)));
    assert!(!g.oblivion_scripts.in_se_world);

    // PositionWorld into SEWorld at cell (2, -1) -> x=9000, y=-2000, z=500, angle=90 deg.
    let res = g.call_function(
        &make_ctx(obl::OP_POS_WORLD, Some(FormId::PLAYER_REF)),
        &[
            ArgValue::Value(Value::Num(9000.0)),
            ArgValue::Value(Value::Num(-2000.0)),
            ArgValue::Value(Value::Num(500.0)),
            ArgValue::Value(Value::Num(90.0)),
            ArgValue::Value(Value::Ref(se_wrld)),
        ],
    );
    assert_eq!(res, Value::ZERO);
    let pc = g.world.peek(FormId::PLAYER_REF).expect("player state");
    assert_eq!(pc.cell, Some(FormId(se_cell)), "OP_POS_WORLD updated player cell to target worldspace exterior cell");
    assert_eq!(pc.pos, [9000.0, -2000.0, 500.0]);
    assert!((pc.rot[2] - 90.0f32.to_radians()).abs() < 1e-4);
    assert_eq!(g.world.worldspace_of(FormId::PLAYER_REF), Some(WRLD_SE_WORLD));
    assert!(g.oblivion_scripts.in_se_world, "SEWorld arrival updated in_se_world");
    assert!(
        g.events.iter().any(|e| matches!(
            e.kind,
            EventKind::Moved { reference, cell, .. } if reference == FormId::PLAYER_REF && cell == Some(FormId(se_cell))
        )),
        "OP_POS_WORLD emitted EventKind::Moved for engine TravelRequest"
    );
}

// ---- P0-7: OP_GOTO_JAIL, CTDA_IS_YIELDING, Begin OnAlarm (0x000D) ------------

#[test]
fn oblivion_goto_jail_yielding_and_on_alarm_dispatch() {
    let quest_id = 0x0000_1400u32;
    let guard_script = 0x0000_1401u32;
    let guard_base = 0x0000_1402u32;
    let guard_ref = 0x0000_1403u32;
    let market_cell = 0x0000_1404u32;
    let prison_cell = 0x0000_1405u32;
    let stolen_gem = FormId(0x0000_7777);

    // Quest with stage 30 triggered by Begin OnAlarm 0 (Steal)
    let mut qust = Vec::new();
    qust.extend_from_slice(&sub(b"EDID", b"AlarmQuest\0"));
    qust.extend_from_slice(&sub(b"INDX", &30i16.to_le_bytes()));
    qust.extend_from_slice(&sub(b"QSDT", &[0u8]));

    // Guard script: `Begin OnAlarm 0 -> SetStage AlarmQuest 30`
    let mut alarm_param = Vec::new();
    alarm_param.extend_from_slice(&1u16.to_le_bytes());
    alarm_param.push(b'n');
    alarm_param.extend_from_slice(&0i32.to_le_bytes()); // crime type 0 = Steal
    let scda = build_event_setstage_scda(obl::ON_ALARM_BLOCK, &alarm_param, 30);

    let mut npc = Vec::new();
    npc.extend_from_slice(&sub(b"EDID", b"ICGuard\0"));
    npc.extend_from_slice(&sub(b"SCRI", &guard_script.to_le_bytes()));

    let mut cell_body = Vec::new();
    cell_body.extend_from_slice(&sub(b"EDID", b"ICMarket\0"));
    cell_body.extend_from_slice(&sub(b"DATA", &[1u8]));
    let refr_body = sub(b"NAME", &guard_base.to_le_bytes());
    let market_group = [
        rec(b"CELL", market_cell, 0, &cell_body, true),
        grup_children(
            market_cell,
            6,
            &grup_children(market_cell, 8, &rec(b"REFR", guard_ref, 0, &refr_body, true), true),
            true,
        ),
    ]
    .concat();

    // The reserved marker base identifies a jail destination. The placed
    // reference supplies the actual destination and landing pose.
    let marker = [sub(b"NAME", &4u32.to_le_bytes()), sub(b"DATA", &[0; 24])].concat();
    let prison = [
        rec(b"CELL", prison_cell, 0, &sub(b"DATA", &[1]), true),
        grup_children(prison_cell, 6, &grup_children(
            prison_cell, 8, &rec(b"REFR", 0x1406, 0, &marker, true), true,
        ), true),
    ].concat();
    let groups = [
        grup_top(b"QUST", &rec(b"QUST", quest_id, 0, &qust, true), true),
        grup_top(b"SCPT", &scpt_rec(guard_script, "ICGuardAlarmScript", &scda, &[quest_id], true), true),
        grup_top(b"NPC_", &rec(b"NPC_", guard_base, 0, &npc, true), true),
        grup_top(b"MISC", &rec(b"MISC", stolen_gem.0, 0, &sub(b"EDID", b"StolenGem\0"), true), true),
        grup_top(b"DOOR", &rec(b"DOOR", 4, 0, &sub(b"EDID", b"SyntheticMarker\0"), true), true),
        grup_top(b"CELL", &[market_group, prison].concat(), true),
    ];

    let (data, forms, refs) = build_game_data(true, &groups);
    let mut world = World::new(&forms, &refs, SimConfig::default());
    let _ = world.add_item(FormId::PLAYER_REF, stolen_gem, 3);
    let mut g = Game::new(&data, world, GameConfig::default());
    g.world.get(FormId::PLAYER_REF).unwrap().cell = Some(FormId(market_cell));
    g.oblivion_scripts.jail_cell_override = Some(FormId(prison_cell));

    // 1. Report theft with guard witness -> dispatches Begin OnAlarm 0!
    record_stolen_item(&mut g, stolen_gem, 3);
    let bounty = report_crime_with_alarm(
        &mut g,
        CrimeKind::Theft,
        FormId::PLAYER_REF,
        200,
        None,
        &[FormId(guard_ref)],
    );
    assert_eq!(bounty, 100);
    assert_eq!(
        g.quests.get(&FormId(quest_id)).map(|q| q.stage()),
        Some(30),
        "Begin OnAlarm 0x000D executed on witness guard"
    );

    // 2. Yielding CTDA 104 + OP_IS_YIELDING (0x1068).
    let yield_cond = Condition {
        cmp: Cmp::Eq,
        or: false,
        run_on: RunOn::Subject,
        function: obl::CTDA_IS_YIELDING,
        params: vec![],
        rhs: Operand::Value(1.0),
    };
    assert!(!g.eval_conditions(std::slice::from_ref(&yield_cond), Some(FormId::PLAYER_REF), None, "y0")[0].passed);
    assert_eq!(g.call_function(&make_ctx(obl::OP_IS_YIELDING, Some(FormId::PLAYER_REF)), &[]), Value::Num(0.0));

    g.set_actor_yielding(FormId::PLAYER_REF, true);
    assert!(g.eval_conditions(std::slice::from_ref(&yield_cond), Some(FormId::PLAYER_REF), None, "y1")[0].passed);
    assert_eq!(g.call_function(&make_ctx(obl::OP_IS_YIELDING, Some(FormId::PLAYER_REF)), &[]), Value::Num(1.0));

    // Stage 4 Vampire guard Yield refusal [documented: UESP Oblivion:Vampirism].
    g.oblivion_world.vampirism.stage = VampirismStage::Stage4_100;
    let vamp_yield = resolve_arrest(&mut g, FormId(guard_ref), ArrestChoice::Yield, 100, &[], 1);
    assert_eq!(vamp_yield, ArrestOutcome::YieldRefused { guard: FormId(guard_ref) });
    assert!(!g.is_actor_yielding(FormId::PLAYER_REF));

    // 3. OP_GOTO_JAIL sets player_in_jail = true, teleports to jail cell, confiscates to EvidenceChest!
    assert!(!g.oblivion_scripts.player_in_jail);
    g.call_function(&make_ctx(obl::OP_GOTO_JAIL, None), &[]);
    assert!(g.oblivion_scripts.player_in_jail, "OP_GOTO_JAIL must set player_in_jail = true");
    assert_eq!(g.oblivion_scripts.crime_gold, 0);
    assert_eq!(g.oblivion_scripts.jailed_count, 1);
    assert_eq!(g.world.peek(FormId::PLAYER_REF).unwrap().cell, Some(FormId(prison_cell)));
    assert_eq!(g.world.item_count(FormId::PLAYER_REF, stolen_gem).unwrap_or(0), 0);
    assert_eq!(g.oblivion_world.evidence_chest.count(stolen_gem), 3);
    assert!(!g.oblivion_world.stolen_inventory.is_stolen(stolen_gem));
}

// ---- P1-2: PKDT 11 CastMagic (TES4 vs FNV) & IsContinuingPackagePCNear -------

#[test]
fn oblivion_pkdt_11_cast_magic_and_continuing_package_pc_near() {
    // PKDT 8-byte TES4 payload: flags (u32) + type (u8 = 11 CastMagic) + 3 unused bytes.
    let mut pkdt_tes4 = Vec::new();
    pkdt_tes4.extend_from_slice(&pkg_flags::CONTINUE_IF_PC_NEAR.to_le_bytes());
    pkdt_tes4.push(11u8);
    pkdt_tes4.extend_from_slice(&[0u8; 3]);
    let pack_id = 0x0000_1500u32;
    let pack_rec = rec(b"PACK", pack_id, 0, &[sub(b"EDID", b"TestCastPkg\0"), sub(b"PKDT", &pkdt_tes4)].concat(), true);

    // TES4: code 11 MUST decode as PackageType::CastMagic!
    let npc_base_id = 0x0000_1509u32;
    let npc_rec = rec(b"NPC_", npc_base_id, 0, &sub(b"EDID", b"EscortNPC\0"), true);
    let (data_tes4, forms_tes4, refs_tes4) = build_game_data(
        true,
        &[
            grup_top(b"PACK", &pack_rec, true),
            grup_top(b"NPC_", &npc_rec, true),
        ],
    );
    let pkg = data_tes4.package_defs.get(&FormId(pack_id)).expect("TES4 PACK loaded");
    assert_eq!(pkg.ty, PackageType::CastMagic);
    assert_eq!(pkg.ty.code(), 11);
    assert_eq!(pkg.ty.name(), "Cast Magic");

    // FNV: code 11 MUST stay PackageType::Other(11), NOT CastMagic or Sandbox!
    assert_eq!(PackageType::from_code_for_format(11, HeaderFormat::Fallout), PackageType::Other(11));
    assert_eq!(PackageType::from_code_for_format(12, HeaderFormat::Fallout), PackageType::Sandbox);
    assert_eq!(PackageType::from_code_for_format(11, HeaderFormat::Tes4), PackageType::CastMagic);

    // IsContinuingPackagePCNear (CTDA 318 + OP 0x113E).
    let world = World::new(&forms_tes4, &refs_tes4, SimConfig::default());
    let mut g = Game::new(&data_tes4, world, GameConfig::default());
    let cell = FormId(0x0000_1502);
    g.world.get(FormId::PLAYER_REF).unwrap().cell = Some(cell);
    g.world.get(FormId::PLAYER_REF).unwrap().pos = [0.0, 0.0, 0.0];
    let npc = g.world.place(FormId(npc_base_id), Some(cell), [150.0, 0.0, 0.0], [0.0; 3], 1).unwrap();
    g.extra.entry(npc).or_default().current_package = Some(FormId(pack_id));

    let cond = Condition {
        cmp: Cmp::Eq,
        or: false,
        run_on: RunOn::Subject,
        function: obl::CTDA_IS_CONTINUING_PACKAGE_PC_NEAR,
        params: vec![],
        rhs: Operand::Value(1.0),
    };
    assert!(g.eval_conditions(std::slice::from_ref(&cond), Some(npc), None, "near")[0].passed);
    assert_eq!(g.call_function(&make_ctx(obl::OP_IS_CONTINUING_PACKAGE_PC_NEAR, Some(npc)), &[]), Value::Num(1.0));

    // Move player far away (> 512 units) -> returns 0.0!
    g.world.get(FormId::PLAYER_REF).unwrap().pos = [2000.0, 0.0, 0.0];
    assert!(!g.eval_conditions(&[cond], Some(npc), None, "far")[0].passed);
    assert_eq!(g.call_function(&make_ctx(obl::OP_IS_CONTINUING_PACKAGE_PC_NEAR, Some(npc)), &[]), Value::Num(0.0));
    let _ = PackageDef::default();
}

// ---- P1-3: GameSnapshot round-trip persistence + zero FNV footprint ----------

#[test]
fn oblivion_world_state_persists_through_snapshot_with_zero_fnv_footprint() {
    // 1. FNV snapshot MUST omit both `oblivion_scripts` and `oblivion_world`!
    {
        let (fnv_data, fnv_forms, fnv_refs) = build_game_data(false, &[]);
        let fnv_world = World::new(&fnv_forms, &fnv_refs, SimConfig::default());
        let fnv_game = Game::new(&fnv_data, fnv_world, GameConfig::default());
        let snap = fnv_game.snapshot();
        let json = serde_json::to_string(&snap).expect("serialize FNV snapshot");
        assert!(!json.contains("oblivion_world"), "FNV snapshot must not serialize oblivion_world");
        assert!(!json.contains("oblivion_scripts"), "FNV snapshot must not serialize oblivion_scripts");
    }

    // 2. Oblivion snapshot round-trips EVERY OblivionWorldState subsystem losslessly!
    let (data, forms, refs) = build_game_data(true, &[]);
    let world = World::new(&forms, &refs, SimConfig::default());
    let mut g = Game::new(&data, world, GameConfig::default());
    g.player.oblivion = Some(OblivionCharacterState::default());

    // Populate all 13 canonical OblivionWorldState subsystems.
    g.oblivion_world.dlc.knights.pilgrims_grace_granted = true;
    g.oblivion_world.dlc.frostcrag.spellmaking_candles_lit = true;
    g.oblivion_world.gates.sigil_stones_collected = 7;
    g.oblivion_world.gates.closed_gates.insert(FormId(0x0002_6EA0));
    g.oblivion_world.arena.rank = ArenaRank::Champion;
    g.oblivion_world.arena.matches_won = 18;
    g.oblivion_world.housing.owned_houses.insert(PlayerHouseId::Anvil);
    g.oblivion_world.dark_brotherhood.murderer = true;
    g.oblivion_world.gray_cowl.equipped = true;
    g.oblivion_world.vampirism.stage = VampirismStage::Stage3_75;
    g.oblivion_world.vampirism.hours_since_feed = 54.0;
    g.oblivion_world.vampirism.diseases.push(ActiveDisease {
        form_id: FORM_VAMP_DISEASE,
        name: "Porphyric Hemophilia".into(),
        incubation_hours: 12.0,
        drained_attrs: vec![(OblivionAttribute::Endurance, 5)],
    });
    g.oblivion_world.flora.insert(
        FORM_NIRNROOT_PLANT,
        FloraNode {
            form_id: FORM_NIRNROOT_PLANT,
            ingredient: FORM_NIRNROOT_INGREDIENT,
            harvested: true,
            respawn_hour: None,
            is_nirnroot: true,
            position: [10.0, 20.0, 30.0],
        },
    );
    g.oblivion_world.stolen_inventory.add(FormId(0x0001_0001), 4);
    g.oblivion_world.evidence_chest.store([(FormId(0x0001_0002), 2)].into_iter().collect());
    let mut horse = HorseState::from_def(
        &HorseDef { form_id: FormId(0x0003_2BF4), name: "Shadowmere".into(), speed_mult: 1.8 },
        500.0,
        true,
        true,
    );
    equip_horse_armor(&mut horse, HorseArmorKind::Steel);
    register_horse_on_game(&mut g, horse);
    g.oblivion_world.chapel_altar.last_blessing = Some(FormId(0x0006_4C9D));
    g.oblivion_world.wayshrines.visit(NineDivine::Akatosh);

    let expected_world: OblivionWorldState = g.oblivion_world.clone();
    let snap = g.snapshot();
    let encoded = serde_json::to_vec(&snap).expect("encode Oblivion snapshot");
    let decoded: GameSnapshot = serde_json::from_slice(&encoded).expect("decode Oblivion snapshot");
    let restored = Game::restore(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default(), &decoded)
        .expect("restore Oblivion Game");
    assert_eq!(restored.oblivion_world, expected_world);
}

// ---- Consolidation: Vampire Feed/Cure, Wayshrines, Chapel Bounty, Gate Close -

#[test]
fn consolidated_canonical_apis_sync_vampirism_wayshrines_chapel_and_gates() {
    let salts = FormId(0x0000_1372);
    let cyrodiil_cell = FormId(0x0000_9001);
    let plane_cell = FormId(0x0000_9002);
    let gate_ref = FormId(0x0000_9003);
    let gate_door = FormId(0x0000_9004);
    let plane_world = FormId(0x0000_9005);
    let mut gate_door_body = sub(b"EDID", b"TestGateDoor\0");
    gate_door_body.extend_from_slice(&sub(b"FNAM", &[0x01u8]));
    let mut plane_wrld_body = sub(b"EDID", b"TestPlaneWorld\0");
    plane_wrld_body.extend_from_slice(&sub(b"DATA", &[0x07u8]));
    let mut ref_body = sub(b"NAME", &gate_door.0.to_le_bytes());
    ref_body.extend_from_slice(&sub(b"DATA", &[0u8; 24]));
    let mut cell_group = rec(b"CELL", cyrodiil_cell.0, 0, &sub(b"DATA", &[1u8]), true);
    let persist = grup_children(cyrodiil_cell.0, 8, &rec(b"REFR", gate_ref.0, 0, &ref_body, true), true);
    cell_group.extend_from_slice(&grup_children(cyrodiil_cell.0, 6, &persist, true));
    let (data, forms, refs) = build_game_data(
        true,
        &[
            grup_top(b"MISC", &rec(b"MISC", salts.0, 0, &sub(b"EDID", b"PurgebloodSalts\0"), true), true),
            grup_top(b"DOOR", &rec(b"DOOR", gate_door.0, 0, &gate_door_body, true), true),
            grup_top(b"WRLD", &rec(b"WRLD", plane_world.0, 0, &plane_wrld_body, true), true),
            grup_top(b"CELL", &cell_group, true),
        ],
    );
    let mut world = World::new(&forms, &refs, SimConfig::default());
    let _ = world.add_item(FormId::PLAYER_REF, salts, 1);
    let mut g = Game::new(&data, world, GameConfig::default());
    g.player.oblivion = Some(OblivionCharacterState::default());

    // 1. OP_VAMPIRE_FEED resets the vampirism stage.
    g.oblivion_scripts.is_vampire = true;
    g.oblivion_world.vampirism.stage = VampirismStage::Stage4_100;
    g.oblivion_world.vampirism.hours_since_feed = 80.0;
    g.call_function(&make_ctx(obl::OP_VAMPIRE_FEED, None), &[]);
    assert_eq!(g.oblivion_world.vampirism.stage, VampirismStage::Stage1_25);
    assert_eq!(g.oblivion_world.vampirism.hours_since_feed, 0.0);
    assert_eq!(g.oblivion_scripts.vampire_feed_count, 1);

    // Retired DLC font shortcut no longer mutates canonical state; only scripts feed/cure.
    let mut vl = std::mem::take(&mut g.oblivion_world.dlc.vile_lair);
    assert!(!use_font_of_renewal(&mut g, &mut vl, salts));
    g.oblivion_world.dlc.vile_lair = vl;
    assert_eq!(g.oblivion_scripts.vampire_feed_count, 1);

    // Generic vampirism cure still cures permanently (blocks re-infection).
    assert!(fnv_game::oblivion_living_world::cure_vampirism_on_game(&mut g));
    assert!(!g.oblivion_scripts.is_vampire);
    assert_eq!(g.oblivion_world.vampirism.stage, VampirismStage::None);
    assert!(g.oblivion_world.vampirism.permanently_cured);
    g.oblivion_world.vampirism.diseases.push(ActiveDisease {
        form_id: FORM_VAMP_DISEASE,
        name: "Porphyric Hemophilia".into(),
        incubation_hours: 72.0,
        drained_attrs: vec![],
    });
    advance_disease_hours(&mut g.oblivion_world.vampirism, 10.0, true);
    assert_eq!(g.oblivion_world.vampirism.stage, VampirismStage::None, "permanently cured blocks re-infection");

    // 3. Canonical Chapel Altar blocks on crime_gold > 0 (UESP Oblivion:Chapels).
    report_crime(&mut g, CrimeKind::Assault, 0, None);
    assert!(matches!(
        pray_at_chapel_altar_on_game(&mut g),
        Some(ChapelPrayerOutcome::BlockedByInfamy { .. })
    ));

    // 4. OP_CLOSE_CURRENT_OBLIVION_GATE disables gate and returns player to Cyrodiil anchor.
    g.world.get(FormId::PLAYER_REF).unwrap().cell = Some(cyrodiil_cell);
    g.world.get(FormId::PLAYER_REF).unwrap().pos = [123.0, 456.0, 78.0];
    assert!(enter_oblivion_gate_on_game(&mut g, gate_ref, plane_world, Some(plane_cell), [0.0, 0.0, 0.0]));
    assert_eq!(g.world.peek(FormId::PLAYER_REF).unwrap().cell, Some(plane_cell));

    g.call_function(&make_ctx(obl::OP_CLOSE_CURRENT_OBLIVION_GATE, None), &[]);
    assert!(g.oblivion_world.gates.closed_gates.contains(&gate_ref));
    assert_eq!(g.world.peek(FormId::PLAYER_REF).unwrap().cell, Some(cyrodiil_cell));
    assert_eq!(g.world.peek(FormId::PLAYER_REF).unwrap().pos, [123.0, 456.0, 78.0]);
}

// ---- P1-3: .ess listing in fnv_save::list() & EssLoadedSave -> GameSnapshot --

fn build_synthetic_ess() -> Vec<u8> {
    let mut b = Vec::new();
    // file_header
    b.extend_from_slice(ESS_MAGIC);
    b.push(0); // major
    b.push(125); // minor
    b.extend_from_slice(&EssSystemTime { year: 2006, month: 3, day: 20, ..Default::default() }.to_le_bytes());

    // save_header payload
    let mut sh = Vec::new();
    sh.extend_from_slice(&1u32.to_le_bytes()); // save_num
    let pc_name = b"HeroOfKvatch\0";
    sh.push(pc_name.len() as u8);
    sh.extend_from_slice(pc_name);
    sh.extend_from_slice(&12u16.to_le_bytes()); // pc_level
    let loc = b"Imperial City Market District\0";
    sh.push(loc.len() as u8);
    sh.extend_from_slice(loc);
    sh.extend_from_slice(&42.5f32.to_le_bytes()); // game_days
    sh.extend_from_slice(&3_600_000_u32.to_le_bytes()); // game_ticks (3600s)
    sh.extend_from_slice(
        &EssSystemTime { year: 433, month: 8, day: 27, hour: 14, minute: 30, ..Default::default() }
            .to_le_bytes(),
    );
    // 2x2 RGB screenshot (12 bytes)
    let rgb = [200u8, 120, 60, 40, 80, 160, 20, 220, 90, 255, 255, 0];
    sh.extend_from_slice(&(8 + rgb.len() as u32).to_le_bytes());
    sh.extend_from_slice(&2u32.to_le_bytes());
    sh.extend_from_slice(&2u32.to_le_bytes());
    sh.extend_from_slice(&rgb);

    b.extend_from_slice(&125u32.to_le_bytes()); // header_version
    b.extend_from_slice(&(sh.len() as u32).to_le_bytes());
    b.extend_from_slice(&sh);

    // plugins (1 plugin: Oblivion.esm)
    b.push(1u8);
    let plug = b"Oblivion.esm";
    b.push(plug.len() as u8);
    b.extend_from_slice(plug);

    // Trailing form_ids table:
    // index 0: 0 (unused), 1: PLAYER_BASE (0x07), 2: PLAYER_REF (0x14),
    // 3: MQ02 (0x0001_E724), 4: GLOB (0x0000_0037), 5: GOLD_001 (0x0000_000F),
    // 6: FACT (0x0002_2296), 7: SPEL (0x0003_C3DA)
    let form_ids: [u32; 8] = [
        0,
        PLAYER_BASE_FORM_ID,
        PLAYER_REF_FORM_ID,
        0x0001_E724,
        0x0000_0037,
        GOLD_001.0,
        0x0002_2296,
        0x0003_C3DA,
    ];

    // Change records (raw FormIDs in headers, UESP type codes: GLOB=4, QUST=59, NPC_=35, ACHR=50):
    // 1. GLOB 0x00000037 = 14.5
    let mut rec1 = Vec::new();
    rec1.extend_from_slice(&0x0000_0037u32.to_le_bytes()); // raw FormID
    rec1.push(4u8); // EssFormType::Glob
    rec1.extend_from_slice(&CHANGE_GLOB_VALUE.to_le_bytes());
    rec1.push(125u8);
    let g_data = 14.5f32.to_le_bytes();
    rec1.extend_from_slice(&(g_data.len() as u16).to_le_bytes());
    rec1.extend_from_slice(&g_data);

    // 2. QUST MQ02: active (0x02), stages 10 and 20 done (the current stage is the highest
    // done), one script variable 7.0. In the importer's v125 wire order (fnv-save's
    // ess_import.rs fixture; TES4Forever #13): QuestFlags (1B) -> QuestStages (stageNum, then
    // index, flag, entryNum per stage) -> QuestScript (u16 dataNum, u8, 12-byte variables).
    let mut q_data = Vec::new();
    q_data.push(0x02u8); // flags: active
    q_data.push(2u8); // stageNum
    for st in [10u8, 20] {
        q_data.extend_from_slice(&[st, 0x01, 0]); // stageIndex, done, no entries
    }
    q_data.extend_from_slice(&1u16.to_le_bytes()); // script dataNum
    q_data.push(0); // pad
    q_data.extend_from_slice(&0u32.to_le_bytes());
    q_data.extend_from_slice(&7.0f64.to_le_bytes());
    let mut rec2 = Vec::new();
    rec2.extend_from_slice(&0x0001_E724u32.to_le_bytes()); // raw FormID MQ02
    rec2.push(59u8); // EssFormType::Qust
    rec2.extend_from_slice(&(CHANGE_QUST_FLAGS | CHANGE_QUST_STAGES | CHANGE_QUST_SCRIPT_VARS).to_le_bytes());
    rec2.push(125u8);
    rec2.extend_from_slice(&(q_data.len() as u16).to_le_bytes());
    rec2.extend_from_slice(&q_data);

    // 3. Player NPC_ base (0x07): attrs + faction (0x22296, rank 2) + spells + skills, in the
    // importer's v125 wire order (fnv-save's ess_import.rs fixture; TES4Forever #13):
    // Attributes -> Factions -> SpellList -> Skills. The player's factions are the base's.
    let mut npc_data = Vec::new();
    let attrs: [u8; 8] = [55, 60, 45, 50, 48, 65, 40, 50];
    npc_data.extend_from_slice(&attrs);
    npc_data.extend_from_slice(&1u16.to_le_bytes()); // 1 faction
    npc_data.extend_from_slice(&6u32.to_le_bytes()); // iref 6 -> FACT
    npc_data.push(2u8); // rank 2
    npc_data.extend_from_slice(&1u16.to_le_bytes()); // 1 spell
    npc_data.extend_from_slice(&7u32.to_le_bytes()); // iref 7 -> SPEL 0x0003C3DA
    let skills: [u8; 21] = [42; 21];
    npc_data.extend_from_slice(&skills);
    let mut rec3 = Vec::new();
    rec3.extend_from_slice(&PLAYER_BASE_FORM_ID.to_le_bytes()); // raw FormID PLAYER_BASE
    rec3.push(35u8); // EssFormType::Npc
    rec3.extend_from_slice(
        &(CHANGE_ACTOR_BASE_ATTRIBUTES | CHANGE_ACTOR_BASE_FACTION | CHANGE_ACTOR_BASE_SKILL | CHANGE_ACTOR_BASE_SPELLLIST)
            .to_le_bytes(),
    );
    rec3.push(125u8);
    rec3.extend_from_slice(&(npc_data.len() as u16).to_le_bytes());
    rec3.extend_from_slice(&npc_data);

    // 4. Player ACHR (0x14): inventory (500 gold)
    let mut achr_data = Vec::new();
    achr_data.extend_from_slice(&0u32.to_le_bytes()); // CHANGE_FORM_FLAGS
    achr_data.extend_from_slice(&1u16.to_le_bytes()); // 1 inventory item
    achr_data.extend_from_slice(&5u32.to_le_bytes()); // iref 5 -> GOLD_001
    achr_data.extend_from_slice(&500i32.to_le_bytes());
    let mut rec4 = Vec::new();
    rec4.extend_from_slice(&PLAYER_REF_FORM_ID.to_le_bytes()); // raw FormID PLAYER_REF
    rec4.push(50u8); // EssFormType::Achr
    rec4.extend_from_slice(
        &(CHANGE_FORM_FLAGS | CHANGE_REFR_INVENTORY).to_le_bytes(),
    );
    rec4.push(0u8);
    rec4.extend_from_slice(&(achr_data.len() as u16).to_le_bytes());
    rec4.extend_from_slice(&achr_data);

    let all_records = [rec1, rec2, rec3, rec4].concat();

    // Body directory
    let form_ids_offset_pos = b.len();
    b.extend_from_slice(&0u32.to_le_bytes()); // placeholder form_ids_offset
    b.extend_from_slice(&4u32.to_le_bytes()); // records_num = 4
    b.extend_from_slice(&0xFF00_0001u32.to_le_bytes()); // next_object_id
    b.extend_from_slice(&0x0000_003Cu32.to_le_bytes()); // world_id = Tamriel
    b.extend_from_slice(&0i32.to_le_bytes()); // world_x
    b.extend_from_slice(&0i32.to_le_bytes()); // world_y
    b.extend_from_slice(&0x0000_3000u32.to_le_bytes()); // pc_location_cell
    b.extend_from_slice(&100.0f32.to_le_bytes()); // pc_pos.x
    b.extend_from_slice(&200.0f32.to_le_bytes()); // pc_pos.y
    b.extend_from_slice(&50.0f32.to_le_bytes()); // pc_pos.z
    b.extend_from_slice(&0u16.to_le_bytes()); // globals_num = 0
    // Empty TES4 post-global sections before change records
    b.extend_from_slice(&[0u8; 24]);
    b.extend_from_slice(&all_records);

    // Patch form_ids_offset
    let form_ids_offset = b.len() as u32;
    b[form_ids_offset_pos..form_ids_offset_pos + 4].copy_from_slice(&form_ids_offset.to_le_bytes());

    // form_ids + world_spaces tables
    b.extend_from_slice(&(form_ids.len() as u32).to_le_bytes());
    for id in form_ids {
        b.extend_from_slice(&id.to_le_bytes());
    }
    b.extend_from_slice(&0u32.to_le_bytes()); // world_spaces_num
    b
}

#[test]
fn ess_save_listed_by_fnv_save_and_converted_to_restorable_game_snapshot() {
    let tmp = std::env::temp_dir().join(format!("nvf_ess_test_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).expect("create temp dir");

    let ess_path = tmp.join("quicksave.ess");
    std::fs::write(&ess_path, build_synthetic_ess()).expect("write .ess");

    // Also write one native .nvfsave to verify list() returns BOTH cleanly.
    let nvf_path = tmp.join("native.nvfsave");
    let mut nvf_hdr = SaveHeader::new(SaveKind::Manual);
    nvf_hdr.player_name = "Courier".into();
    nvf_hdr.saved_unix = 100;
    fnv_save::write(&nvf_path, &nvf_hdr, &[], b"{}", false).expect("write .nvfsave");

    // 1. fnv_save::list() discovers both .ess and .nvfsave!
    let listed = fnv_save::list(&tmp);
    assert_eq!(listed.len(), 2, "fnv_save::list must include .ess alongside .nvfsave");
    let ess_entry = listed.iter().find(|(p, _)| p.extension().and_then(|e| e.to_str()) == Some("ess"))
        .expect(".ess listed");
    assert_eq!(ess_entry.1.game_kind, SaveGameKind::Oblivion);
    assert_eq!(ess_entry.1.kind, SaveKind::Quick);
    assert_eq!(ess_entry.1.player_name, "HeroOfKvatch");
    assert_eq!(ess_entry.1.level, 12);

    // 2. fnv_save::read_header() on .ess returns valid PNG thumbnail!
    let read_ess = fnv_save::read_header(&ess_path).expect("read_header supports .ess");
    assert_eq!(read_ess.header.player_name, "HeroOfKvatch");
    assert!(read_ess.shot.starts_with(b"\x89PNG\r\n\x1a\n"), "PNG magic on .ess thumbnail");

    // 3. EssLoadedSave -> GameSnapshot -> Game::restore round-trip!
    let loaded = load_ess(&ess_path, &["Oblivion.esm"]).expect("load_ess");
    let (data, forms, refs) = build_game_data(
        true,
        &[grup_top(b"MISC", &rec(b"MISC", GOLD_001.0, 0, &sub(b"EDID", b"Gold001\0"), true), true)],
    );
    let conv = ess_to_game_snapshot(
        &loaded,
        &data,
        World::new(&forms, &refs, SimConfig::default()),
        &EssConvertOptions { plugins: vec![], include_thumbnail: true },
    )
    .expect("ess_to_game_snapshot");

    assert!(conv.thumbnail_png.starts_with(b"\x89PNG\r\n\x1a\n"));
    assert_eq!(conv.report.quests_applied, 1);
    // Raw .ess CHANGE_QUST_SCRIPT_VARS segments lack verified declared slot identity,
    // and this fixture attaches no declaring quest script, so locals stay unresolved (B131).
    assert_eq!(conv.report.quest_vars_applied, 0);
    assert_eq!(conv.report.quest_vars_unresolved, 1);
    assert_eq!(conv.report.player_items_applied, 1);
    assert_eq!(conv.report.player_factions_applied, 1);
    assert_eq!(conv.report.player_spells_applied, 1);

    let restored_world = World::restore(&forms, &refs, &conv.snapshot.sim)
        .expect("restore World from converted .ess snapshot");
    let mut restored = Game::restore(
        &data,
        restored_world,
        GameConfig::default(),
        &conv.snapshot,
    )
    .expect("restore Game from converted .ess GameSnapshot");

    assert_eq!(restored.player.name.as_deref(), Some("HeroOfKvatch"));
    let obl = restored.player.oblivion.as_ref().expect("OblivionCharacterState populated");
    assert_eq!(obl.level, 12);
    assert_eq!(obl.attributes[OblivionAttribute::Endurance.index()], 65);
    assert_eq!(obl.skills[OblivionSkill::Blade.index()], 42);
    assert!(obl.known_spells.contains(&FormId(0x0003_C3DA)));
    assert_eq!(restored.world.item_count(FormId::PLAYER_REF, GOLD_001).unwrap_or(0), 500);
    assert_eq!(
        restored.extra.get(&FormId::PLAYER_REF).and_then(|e| e.factions.get(&FormId(0x0002_2296))),
        Some(&2)
    );
    let mq02 = restored.quests.get(&FormId(0x0001_E724)).expect("MQ02 quest restored");
    assert!(mq02.running && !mq02.completed);
    assert_eq!(mq02.stage(), 20);
    assert!(mq02.stages_done.contains(&10) && mq02.stages_done.contains(&20));

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn p0_4_ess_rejects_native_read_and_applies_negative_inventory_deltas() {
    use fnv_save::ess::{parse_ess_save, EssInventoryItem};

    assert!(fnv_save::is_ess_path(Path::new("classic.ess")));
    assert!(fnv_save::read(Path::new("classic.ess")).is_err());

    let (data, forms, refs) = build_game_data(
        true,
        &[grup_top(b"MISC", &rec(b"MISC", GOLD_001.0, 0, &sub(b"EDID", b"Gold001\0"), true), true)],
    );
    let mut ess = parse_ess_save(&build_synthetic_ess(), Some("quicksave.ess"), &["Oblivion.esm"])
        .expect("parse synthetic ess");
    // Apply +50 then -15 on GOLD_001 over whatever synthetic base exists.
    let prior_gold: i32 = ess
        .player
        .inventory
        .iter()
        .filter(|i| i.item_form_id == GOLD_001.0)
        .map(|i| i.count)
        .sum();
    ess.player.inventory.push(EssInventoryItem { item_form_id: GOLD_001.0, count: 50 });
    ess.player.inventory.push(EssInventoryItem { item_form_id: GOLD_001.0, count: -15 });
    let conv = ess_to_game_snapshot(
        &ess,
        &data,
        World::new(&forms, &refs, SimConfig::default()),
        &EssConvertOptions::default(),
    )
    .expect("ess_to_game_snapshot");
    let restored_world = World::restore(&forms, &refs, &conv.snapshot.sim)
        .expect("restore World");
    let mut restored = Game::restore(&data, restored_world, GameConfig::default(), &conv.snapshot)
        .expect("restore Game");
    assert_eq!(
        restored.world.item_count(FormId::PLAYER_REF, GOLD_001).unwrap_or(0),
        prior_gold + 35
    );
}

// ---- Real Oblivion.esm verification (env-gated via NVF_OBLIVION_DATA) --------

#[test]
#[ignore = "requires local Oblivion.esm via NVF_OBLIVION_DATA"]
fn real_oblivion_esm_decodes_all_1228_qsta_targets_ctdt_and_pkdt_cast_magic() {
    let root = std::env::var("NVF_OBLIVION_DATA").expect("set NVF_OBLIVION_DATA");
    let data_dir = Path::new(&root).join("Data");
    let official = [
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
    let mut plugins = Vec::new();
    for name in official {
        let p = data_dir.join(name);
        if p.exists() {
            plugins.push(Plugin::open(&p).unwrap_or_else(|e| panic!("open {name}: {e}")));
        }
    }
    let lo = LoadOrder::new(&plugins).expect("load order");
    let schema_dir = fnv_esm::schema::schema_dir_for(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas"),
        HeaderFormat::Tes4,
    );
    let schema = Schema::load_dir(&schema_dir).expect("oblivion schema");
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let table = FunctionTable::builtin().expect("builtin table");
    let functions: serde_json::Value = serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).unwrap();
    let data = GameData::build(&lo, &schema, table, &functions, &refs);

    let total_qsta: usize = data.quests.values().map(|q| q.targets.len()).sum();
    assert_eq!(
        total_qsta, 1228,
        "all 1,228 Oblivion QUST.QSTA targets across official plugins must be decoded"
    );

    let cast_magic_packs = data
        .package_defs
        .values()
        .filter(|p| p.ty == PackageType::CastMagic)
        .count();
    assert!(cast_magic_packs > 0, "expected real Oblivion CastMagic (PKDT 11) packages");

    let spel_with_effects = data.effect_items.len();
    assert!(spel_with_effects > 500, "expected TES4 SPEL/ENCH/ALCH/INGR 4CC EFID effects decoded, got {spel_with_effects}");

    // Verify check_quest_targets evaluates real MQ02 QSTA target (Jauffre 0x0001CB98,
    // gated by `GetStage MQ02 > 10`): hidden at stage 10, shown at stage 20!
    let mq02 = data.by_edid("MQ02").expect("MQ02 exists");
    let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
    assert!(g.set_stage(mq02, 10));
    let targets10 = g.check_quest_targets(mq02);
    assert_eq!(targets10.len(), 1, "MQ02 exposes its QSTA target");
    assert!(!targets10[0].shown, "MQ02 target is gated on GetStage > 10, so hidden at stage 10");
    assert!(g.set_stage(mq02, 20));
    let targets20 = g.check_quest_targets(mq02);
    assert_eq!(targets20.len(), 1);
    assert!(targets20[0].shown, "MQ02 target (Jauffre) must be shown at stage 20");
    assert!(!g.oblivion_scripts.quest_updates.is_empty(), "MQ02 stage 20 must emit Quest Updated banner");
}

#[test]
fn translated_chargen_quest_uses_configured_modal_policy() {
    let id = FormId(0x7312);
    for modal in [false, true] {
        let mut quest = sub(b"EDID", b"PrismRoute\0");
        quest.extend(sub(b"FULL", b"Le prisme vert\0"));
        quest.extend(sub(b"DATA", &[0, 23]));
        quest.extend(sub(b"INDX", &17i16.to_le_bytes()));
        quest.extend(sub(b"QSDT", &[0]));
        quest.extend(sub(b"CNAM", b"La lampe brille.\0"));
        let group = grup_top(b"QUST", &rec(b"QUST", id.0, 0, &quest, true), true);
        let (data, forms, refs) = build_game_data(true, &[group]);
        let world = World::new(&forms, &refs, SimConfig::default());
        let cfg = GameConfig {
            modal_message_boxes: modal,
            answer_ok_boxes: false,
            ..Default::default()
        };
        let mut g = Game::new(&data, world, cfg);
        assert!(g.start_chargen_quest(id));
        assert!(g.oblivion_scripts.menu_requests.is_empty());
        assert!(!g.in_menu());
        assert!(g.set_stage(id, 17));
        let update = g.oblivion_scripts.messages.last().expect("quest update");
        assert!(update.text.contains("Le prisme vert"));
        assert_eq!(update.is_box, modal);
        assert_eq!(g.in_menu(), modal);
    }
}

#[path = "oblivion_parity_fixes/generic_chargen_exit.rs"]
mod generic_chargen_exit;

#[path = "oblivion_parity_fixes/t147b_tests.rs"]
mod t147b_tests;
