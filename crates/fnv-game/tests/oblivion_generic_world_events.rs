//! Generic TES4 world/event/script regression tests (T285 / Phase 3A Cycle 2).
//!
//! Uses only synthetic TES4 plugins with invented record IDs and invented display
//! text (plus an optional `NVF_OBLIVION_DATA`-gated read-only check against the
//! 2006 GOG GOTY `Oblivion.esm` v1.2.0416).
//!
//! Covers all 7 generality controls:
//! 1. Real `Game` consumers (`Game::kill` / `run_held_deaths`, `Game::activate`,
//!    `Game::item_event`, `DOOR.FNAM` & `WRLD.DATA` flag detection, `CloseCurrentOblivionGate`);
//! 2. Renamed/translated `FULL` display text leaves behavior unchanged;
//! 3. Remapped record IDs and arbitrary load-order indices preserve relationships;
//! 4. Winning override changes or strips behavior strictly once without recompiling;
//! 5. Absent quest/plugin records create zero phantom state or side effects;
//! 6. Independently authored unrelated content uses the exact same capability
//!    (including gold-for-reward `OnActivate` exchange & `OnEquip` unequip/token scripts);
//! 7. Repeated death, disabled ref, populated legacy-save JSON round-trip, and
//!    cold `GameSnapshot` save/reload preserve exact non-idempotent effects.

use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_game::data::GameData;
use fnv_game::game::{event, ActMode, Game, GameConfig, GameSnapshot};
use fnv_game::oblivion_dlc::{
    cyclic_phase_index, dispatch_isles_event, pray_shrine_of_sithis, summon_frostcrag_atronach,
    tick_live_dlc, use_font_of_renewal, ArmoredHorseSlot, AtronachKind, FrostcragState,
    HorseArmorKind, IslesEvent, OblivionDlcState, VileLairState,
};
use fnv_game::oblivion_gates::{
    activate_sigil_stone_on_game, close_current_gate_scripted_with_flags_on_game,
    close_specific_gate_idempotent_on_game, enter_oblivion_gate_on_game, is_oblivion_gate_door_in,
    is_oblivion_plane_world_in, record_gate_entry_anchor_on_game, GateReturnAnchor,
    OblivionGateState, SigilCollapseOutcome, DOOR_FNAM_OBLIVION_GATE, WRLD_DATA_OBLIVION_PLANE,
};
use fnv_game::oblivion_quests_dlc::{
    brewing_alchemy_skill_on_game, consume_beating_heart_on_game, dispatch_dlc_fixture,
    dispatch_horse_armor_apply, dispatch_mehrunes_razor_strike, dispatch_orrery_console_activate,
    dispatch_shrine_activation, dispatch_spell_tome_read, dispatch_thieves_den_plunder_collect,
    dispatch_thieves_den_skeleton_kill, DaedricPrince,
};
use fnv_game::oblivion_rpg::OblivionCharacterState;
use fnv_game::oblivion_scripts::GOLD_001;
use fnv_sim::{FormId, FormStore, RefTable, SimConfig, World};
use fnv_script::FunctionTable;
use std::collections::BTreeSet;
use std::path::Path;

// Negative-control IDs: FormIDs formerly keyed by retired production shortcuts.
// Kept test-local only to prove those IDs no longer trigger any engine behavior.
const LEGACY_SHORTCUT_ITEM: FormId = FormId(0x0001_3186);
const LEGACY_SHORTCUT_ORE: FormId = FormId(0x0001_6568);
const LEGACY_SHORTCUT_HEART: FormId = FormId(0x0004_A863);
const LEGACY_SHORTCUT_KEY_A: FormId = FormId(0x0001_20FB);
const LEGACY_SHORTCUT_KEY_B: FormId = FormId(0x0001_20FC);
const LEGACY_SHORTCUT_RECEIPT_LOCALS: [u32; 9] =
    [0xB097, 0xB098, 0xB099, 0xB09A, 0xB09C, 0xB09D, 0xB0A1, 0xB0AC, 0xD42B];
const SYNTH_CELL_HOME: FormId = FormId(0x0007_0100);
const SYNTH_CELL_OUTER: FormId = FormId(0x0007_0101);
const SYNTH_WORLD_OUTER: FormId = FormId(0x0007_0102);
const SYNTH_WORLD_PLAIN: FormId = FormId(0x0007_0106);
const SYNTH_PORTAL_DOOR_FLAGGED: FormId = FormId(0x0007_0103);
const SYNTH_PORTAL_DOOR_PLAIN: FormId = FormId(0x0007_0107);
const SYNTH_PORTAL_REF: FormId = FormId(0x0007_0104);
const SYNTH_PORTAL_REF_2: FormId = FormId(0x0007_0105);
const SYNTH_PORTAL_REF_PLAIN: FormId = FormId(0x0007_0108);

const SYNTH_QUEST_DEATH: FormId = FormId(0x0007_0201);
const SYNTH_ACTOR_BASE: FormId = FormId(0x0007_0202);
const SYNTH_ACTOR_REF: FormId = FormId(0x0007_0203);
const SYNTH_SCRIPT_DEATH: FormId = FormId(0x0007_0204);
const SYNTH_ACTOR_UNBOUND_BASE: FormId = FormId(0x0007_0205);
const SYNTH_ACTOR_UNBOUND_REF: FormId = FormId(0x0007_0206);
const SYNTH_ACTOR_DISABLED_REF: FormId = FormId(0x0007_0207);

const SYNTH_QUEST_ACT: FormId = FormId(0x0007_0301);
const SYNTH_ACTI_BASE: FormId = FormId(0x0007_0302);
const SYNTH_ACTI_REF: FormId = FormId(0x0007_0303);
const SYNTH_SCRIPT_ACT: FormId = FormId(0x0007_0304);
const SYNTH_ACTI_CLOSE_BASE: FormId = FormId(0x0007_0305);
const SYNTH_ACTI_CLOSE_REF: FormId = FormId(0x0007_0306);
const SYNTH_SCRIPT_CLOSE: FormId = FormId(0x0007_0307);

const SYNTH_QUEST_ITEM: FormId = FormId(0x0007_0401);
const SYNTH_ITEM_BASE: FormId = FormId(0x0007_0402);
const SYNTH_SCRIPT_ITEM: FormId = FormId(0x0007_0403);
const SYNTH_TOKEN_PRIMARY: FormId = FormId(0x0007_0410);
const SYNTH_TOKEN_OVERRIDE: FormId = FormId(0x0007_0411);
const SYNTH_REWARD_ITEM: FormId = FormId(0x0007_0412);
const SYNTH_TOKEN_EQUIP: FormId = FormId(0x0007_0413);
const SYNTH_TOKEN_UNEQUIP: FormId = FormId(0x0007_0414);

const SYNTH_LEGACY_RANGE_BASE: FormId = FormId(0x0004_35A2);
const SYNTH_LEGACY_RANGE_REF: FormId = FormId(0x0007_0502);

const SYNTH_STAGE_PRIMARY: i32 = 42;
const SYNTH_STAGE_OVERRIDE: i32 = 77;
const SYNTH_STAGE_EQUIP: i32 = 21;
const SYNTH_STAGE_UNEQUIP: i32 = 34;

fn sub(sig: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(6 + data.len());
    out.extend_from_slice(sig);
    out.extend_from_slice(&(data.len() as u16).to_le_bytes());
    out.extend_from_slice(data);
    out
}

fn rec(sig: &[u8; 4], id: u32, flags: u32, body: &[u8], tes4: bool) -> Vec<u8> {
    let hdr = if tes4 { 20 } else { 24 };
    let mut out = Vec::with_capacity(hdr + body.len());
    out.extend_from_slice(sig);
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&id.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    if !tes4 {
        out.extend_from_slice(&15u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
    }
    out.extend_from_slice(body);
    out
}

fn grup_top(label: &[u8; 4], body: &[u8], tes4: bool) -> Vec<u8> {
    let hdr = if tes4 { 20 } else { 24 };
    let mut out = Vec::with_capacity(hdr + body.len());
    out.extend_from_slice(b"GRUP");
    out.extend_from_slice(&((hdr + body.len()) as u32).to_le_bytes());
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
    let hdr = if tes4 { 20 } else { 24 };
    let mut out = Vec::with_capacity(hdr + body.len());
    out.extend_from_slice(b"GRUP");
    out.extend_from_slice(&((hdr + body.len()) as u32).to_le_bytes());
    out.extend_from_slice(&parent_id.to_le_bytes());
    out.extend_from_slice(&group_type.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    if !tes4 {
        out.extend_from_slice(&0u32.to_le_bytes());
    }
    out.extend_from_slice(body);
    out
}

fn tes4_header(tes4: bool, masters: &[&str]) -> Vec<u8> {
    let mut hedr = Vec::new();
    hedr.extend_from_slice(&(if tes4 { 1.0f32 } else { 1.34f32 }).to_le_bytes());
    hedr.extend_from_slice(&1u32.to_le_bytes());
    hedr.extend_from_slice(&0x800u32.to_le_bytes());
    let mut body = sub(b"HEDR", &hedr);
    for m in masters {
        let mut s = m.as_bytes().to_vec();
        s.push(0);
        body.extend_from_slice(&sub(b"MAST", &s));
        body.extend_from_slice(&sub(b"DATA", &[0u8; 8]));
    }
    rec(b"TES4", 0, 1, &body, tes4)
}

fn scpt_rec(id: u32, edid: &str, scda: &[u8], scros: &[u32], tes4: bool) -> Vec<u8> {
    let mut schr = [0u8; 20];
    schr[4..8].copy_from_slice(&(scros.len() as u32).to_le_bytes());
    schr[8..12].copy_from_slice(&(scda.len() as u32).to_le_bytes());
    let mut ed = edid.as_bytes().to_vec();
    ed.push(0);
    let mut body = sub(b"EDID", &ed);
    body.extend_from_slice(&sub(b"SCHR", &schr));
    body.extend_from_slice(&sub(b"SCDA", scda));
    for &r in scros {
        body.extend_from_slice(&sub(b"SCRO", &r.to_le_bytes()));
    }
    rec(b"SCPT", id, 0, &body, tes4)
}

fn stmt_call(op: u16, target_scro: Option<u16>, args: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    if let Some(idx) = target_scro {
        out.extend_from_slice(&0x001Cu16.to_le_bytes()); // REF_PREFIX
        out.extend_from_slice(&idx.to_le_bytes());
    }
    out.extend_from_slice(&op.to_le_bytes());
    out.extend_from_slice(&(args.len() as u16).to_le_bytes());
    out.extend_from_slice(args);
    out
}

fn args_ref_int(ref_scro: u16, val: i32) -> Vec<u8> {
    let mut a = Vec::new();
    a.extend_from_slice(&2u16.to_le_bytes());
    a.push(b'r');
    a.extend_from_slice(&ref_scro.to_le_bytes());
    a.push(b'n');
    a.extend_from_slice(&val.to_le_bytes());
    a
}

fn build_blocks_scda(blocks: &[(u16, Vec<u8>)]) -> Vec<u8> {
    let mut scda = Vec::new();
    scda.extend_from_slice(&0x001Du16.to_le_bytes()); // ScriptName
    scda.extend_from_slice(&0u16.to_le_bytes());
    for (ev, body) in blocks {
        let mut begin_payload = Vec::new();
        begin_payload.extend_from_slice(&ev.to_le_bytes());
        begin_payload.extend_from_slice(&(body.len() as u32).to_le_bytes());
        scda.extend_from_slice(&0x0010u16.to_le_bytes()); // Begin
        scda.extend_from_slice(&(begin_payload.len() as u16).to_le_bytes());
        scda.extend_from_slice(&begin_payload);
        scda.extend_from_slice(body);
        scda.extend_from_slice(&0x0011u16.to_le_bytes()); // End
        scda.extend_from_slice(&0u16.to_le_bytes());
    }
    scda
}

fn qust_rec(id: u32, edid: &str, stages: &[i32], tes4: bool) -> Vec<u8> {
    let mut ed = edid.as_bytes().to_vec();
    ed.push(0);
    let mut body = sub(b"EDID", &ed);
    body.extend_from_slice(&sub(b"DATA", &[1u8, 0u8]));
    for &st in stages {
        body.extend_from_slice(&sub(b"INDX", &(st as u16).to_le_bytes()));
        body.extend_from_slice(&sub(b"QSDT", &[0u8]));
        body.extend_from_slice(&sub(b"CNAM", b"Synthetic test log\0"));
    }
    rec(b"QUST", id, 0, &body, tes4)
}

fn build_env_from_plugins(tes4: bool, plugins: Vec<Plugin>) -> (GameData, FormStore, RefTable) {
    let lo = LoadOrder::new(&plugins).expect("load order");
    let schema_dir = fnv_esm::schema::schema_dir_for(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas"),
        if tes4 {
            fnv_esm::HeaderFormat::Tes4
        } else {
            fnv_esm::HeaderFormat::Fallout
        },
    );
    let schema = Schema::load_dir(&schema_dir).expect("schema");
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let table = FunctionTable::builtin().expect("fn table");
    let fns: serde_json::Value =
        serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).expect("fn json");
    let data = GameData::build(&lo, &schema, table, &fns, &refs);
    (data, forms, refs)
}

fn base_tes4_plugin(display_prefix: &str, include_scripts_and_quests: bool) -> Plugin {
    let mut raw = tes4_header(true, &[]);

    let mut misc = Vec::new();
    let mut data_val = [0u8; 8];
    data_val[0..4].copy_from_slice(&1i32.to_le_bytes());
    let mut gold_body = sub(b"EDID", b"Gold001\0");
    gold_body.extend_from_slice(&sub(b"DATA", &data_val));
    misc.extend_from_slice(&rec(b"MISC", GOLD_001.0, 0, &gold_body, true));
    for (id, edid) in [
        (LEGACY_SHORTCUT_ITEM.0, b"SynthDummyItem\0".as_slice()),
        (LEGACY_SHORTCUT_ORE.0, b"SynthOre\0".as_slice()),
        (SYNTH_TOKEN_PRIMARY.0, b"SynthPrimaryToken\0".as_slice()),
        (SYNTH_TOKEN_OVERRIDE.0, b"SynthOverrideToken\0".as_slice()),
        (SYNTH_REWARD_ITEM.0, b"SynthRewardItem\0".as_slice()),
        (SYNTH_TOKEN_EQUIP.0, b"SynthEquipToken\0".as_slice()),
        (SYNTH_TOKEN_UNEQUIP.0, b"SynthUnequipToken\0".as_slice()),
    ] {
        misc.extend_from_slice(&rec(b"MISC", id, 0, &sub(b"EDID", edid), true));
    }
    raw.extend_from_slice(&grup_top(b"MISC", &misc, true));

    if include_scripts_and_quests {
        let mut scpt = Vec::new();
        // OnDeath: SetStage(quest, 42) + PlayerRef.AddItem(SynthPrimaryToken, 1)
        let mut death_body = stmt_call(0x1039, None, &args_ref_int(1, SYNTH_STAGE_PRIMARY));
        death_body.extend_from_slice(&stmt_call(0x1002, Some(2), &args_ref_int(3, 1)));
        let scda_death = build_blocks_scda(&[(event::ON_DEATH, death_body)]);
        scpt.extend_from_slice(&scpt_rec(
            SYNTH_SCRIPT_DEATH.0,
            "SynthDeathScript",
            &scda_death,
            &[SYNTH_QUEST_DEATH.0, FormId::PLAYER_REF.0, SYNTH_TOKEN_PRIMARY.0],
            true,
        ));

        // OnActivate exchange: PlayerRef.RemoveItem(Gold001, 100) + PlayerRef.AddItem(SynthRewardItem, 1) + SetStage(quest, 42)
        let mut act_body = stmt_call(0x1052, Some(2), &args_ref_int(3, 100));
        act_body.extend_from_slice(&stmt_call(0x1002, Some(2), &args_ref_int(4, 1)));
        act_body.extend_from_slice(&stmt_call(0x1039, None, &args_ref_int(1, SYNTH_STAGE_PRIMARY)));
        let scda_act = build_blocks_scda(&[(event::ON_ACTIVATE, act_body)]);
        scpt.extend_from_slice(&scpt_rec(
            SYNTH_SCRIPT_ACT.0,
            "SynthActScript",
            &scda_act,
            &[
                SYNTH_QUEST_ACT.0,
                FormId::PLAYER_REF.0,
                GOLD_001.0,
                SYNTH_REWARD_ITEM.0,
            ],
            true,
        ));

        // OnActivate portal-close: CloseCurrentOblivionGate (0x10C0)
        let close_body = stmt_call(0x10C0, None, &0u16.to_le_bytes());
        let scda_close = build_blocks_scda(&[(event::ON_ACTIVATE, close_body)]);
        scpt.extend_from_slice(&scpt_rec(
            SYNTH_SCRIPT_CLOSE.0,
            "SynthCloseGateScript",
            &scda_close,
            &[],
            true,
        ));

        // OnEquip: SetStage(quest, 21) + PlayerRef.AddItem(SynthEquipToken, 1)
        // OnUnequip: SetStage(quest, 34) + PlayerRef.AddItem(SynthUnequipToken, 1)
        let mut eq_body = stmt_call(0x1039, None, &args_ref_int(1, SYNTH_STAGE_EQUIP));
        eq_body.extend_from_slice(&stmt_call(0x1002, Some(2), &args_ref_int(3, 1)));
        let mut uneq_body = stmt_call(0x1039, None, &args_ref_int(1, SYNTH_STAGE_UNEQUIP));
        uneq_body.extend_from_slice(&stmt_call(0x1002, Some(2), &args_ref_int(4, 1)));
        let scda_item = build_blocks_scda(&[
            (event::ON_EQUIP, eq_body),
            (event::ON_UNEQUIP, uneq_body),
        ]);
        scpt.extend_from_slice(&scpt_rec(
            SYNTH_SCRIPT_ITEM.0,
            "SynthItemScript",
            &scda_item,
            &[
                SYNTH_QUEST_ITEM.0,
                FormId::PLAYER_REF.0,
                SYNTH_TOKEN_EQUIP.0,
                SYNTH_TOKEN_UNEQUIP.0,
            ],
            true,
        ));
        raw.extend_from_slice(&grup_top(b"SCPT", &scpt, true));

        let mut qust = Vec::new();
        qust.extend_from_slice(&qust_rec(
            SYNTH_QUEST_DEATH.0,
            "SynthDeathQuest",
            &[SYNTH_STAGE_PRIMARY, SYNTH_STAGE_OVERRIDE],
            true,
        ));
        qust.extend_from_slice(&qust_rec(
            SYNTH_QUEST_ACT.0,
            "SynthActQuest",
            &[SYNTH_STAGE_PRIMARY, SYNTH_STAGE_OVERRIDE],
            true,
        ));
        qust.extend_from_slice(&qust_rec(
            SYNTH_QUEST_ITEM.0,
            "SynthItemQuest",
            &[SYNTH_STAGE_EQUIP, SYNTH_STAGE_UNEQUIP],
            true,
        ));
        raw.extend_from_slice(&grup_top(b"QUST", &qust, true));
    }

    let mut armo_body = sub(b"EDID", b"SynthGarment\0");
    armo_body.extend_from_slice(&sub(
        b"FULL",
        format!("{display_prefix} Garment\0").as_bytes(),
    ));
    if include_scripts_and_quests {
        armo_body.extend_from_slice(&sub(b"SCRI", &SYNTH_SCRIPT_ITEM.0.to_le_bytes()));
    }
    raw.extend_from_slice(&grup_top(
        b"ARMO",
        &rec(b"ARMO", SYNTH_ITEM_BASE.0, 0, &armo_body, true),
        true,
    ));

    let mut acti = Vec::new();
    let mut acti_body = sub(b"EDID", b"SynthBeacon\0");
    acti_body.extend_from_slice(&sub(
        b"FULL",
        format!("{display_prefix} Beacon\0").as_bytes(),
    ));
    if include_scripts_and_quests {
        acti_body.extend_from_slice(&sub(b"SCRI", &SYNTH_SCRIPT_ACT.0.to_le_bytes()));
    }
    acti.extend_from_slice(&rec(b"ACTI", SYNTH_ACTI_BASE.0, 0, &acti_body, true));
    let mut close_acti_body = sub(b"EDID", b"SynthCloseAnchor\0");
    close_acti_body.extend_from_slice(&sub(b"FNAM", &[DOOR_FNAM_OBLIVION_GATE])); // wrong-sig control
    if include_scripts_and_quests {
        close_acti_body.extend_from_slice(&sub(b"SCRI", &SYNTH_SCRIPT_CLOSE.0.to_le_bytes()));
    }
    acti.extend_from_slice(&rec(
        b"ACTI",
        SYNTH_ACTI_CLOSE_BASE.0,
        0,
        &close_acti_body,
        true,
    ));
    raw.extend_from_slice(&grup_top(b"ACTI", &acti, true));

    let mut doors = Vec::new();
    let mut flagged_door = sub(b"EDID", b"SynthPortalDoor\0");
    flagged_door.extend_from_slice(&sub(b"FNAM", &[DOOR_FNAM_OBLIVION_GATE]));
    doors.extend_from_slice(&rec(b"DOOR", SYNTH_PORTAL_DOOR_FLAGGED.0, 0, &flagged_door, true));
    let mut plain_door = sub(b"EDID", b"SynthPlainDoor\0");
    plain_door.extend_from_slice(&sub(b"FNAM", &[0x00u8]));
    doors.extend_from_slice(&rec(b"DOOR", SYNTH_PORTAL_DOOR_PLAIN.0, 0, &plain_door, true));
    raw.extend_from_slice(&grup_top(b"DOOR", &doors, true));

    let mut npc = Vec::new();
    npc.extend_from_slice(&rec(
        b"NPC_",
        FormId::PLAYER_BASE.0,
        0,
        &sub(b"EDID", b"Player\0"),
        true,
    ));
    let mut actor_body = sub(b"EDID", b"SynthWatcher\0");
    actor_body.extend_from_slice(&sub(
        b"FULL",
        format!("{display_prefix} Watcher\0").as_bytes(),
    ));
    if include_scripts_and_quests {
        actor_body.extend_from_slice(&sub(b"SCRI", &SYNTH_SCRIPT_DEATH.0.to_le_bytes()));
    }
    npc.extend_from_slice(&rec(b"NPC_", SYNTH_ACTOR_BASE.0, 0, &actor_body, true));
    npc.extend_from_slice(&rec(
        b"NPC_",
        SYNTH_ACTOR_UNBOUND_BASE.0,
        0,
        &sub(b"EDID", b"SynthUnbound\0"),
        true,
    ));
    npc.extend_from_slice(&rec(
        b"NPC_",
        SYNTH_LEGACY_RANGE_BASE.0,
        0,
        &sub(b"EDID", b"SynthRangeActor\0"),
        true,
    ));
    raw.extend_from_slice(&grup_top(b"NPC_", &npc, true));

    let make_ref = |sig: &[u8; 4], rid: FormId, base: FormId, pos: [f32; 3]| {
        let mut body = sub(b"NAME", &base.0.to_le_bytes());
        let mut data = [0u8; 24];
        data[0..4].copy_from_slice(&pos[0].to_le_bytes());
        data[4..8].copy_from_slice(&pos[1].to_le_bytes());
        data[8..12].copy_from_slice(&pos[2].to_le_bytes());
        body.extend_from_slice(&sub(b"DATA", &data));
        rec(sig, rid.0, 0, &body, true)
    };

    let mut home_refs = Vec::new();
    home_refs.extend_from_slice(&make_ref(b"ACHR", FormId::PLAYER_REF, FormId::PLAYER_BASE, [10.0, 20.0, 30.0]));
    home_refs.extend_from_slice(&make_ref(b"ACHR", SYNTH_ACTOR_REF, SYNTH_ACTOR_BASE, [15.0, 25.0, 30.0]));
    home_refs.extend_from_slice(&make_ref(b"ACHR", SYNTH_ACTOR_UNBOUND_REF, SYNTH_ACTOR_UNBOUND_BASE, [20.0, 25.0, 30.0]));
    home_refs.extend_from_slice(&make_ref(b"ACHR", SYNTH_ACTOR_DISABLED_REF, SYNTH_ACTOR_BASE, [22.0, 25.0, 30.0]));
    home_refs.extend_from_slice(&make_ref(b"ACHR", SYNTH_LEGACY_RANGE_REF, SYNTH_LEGACY_RANGE_BASE, [25.0, 25.0, 30.0]));
    home_refs.extend_from_slice(&make_ref(b"REFR", SYNTH_ACTI_REF, SYNTH_ACTI_BASE, [30.0, 20.0, 30.0]));
    home_refs.extend_from_slice(&make_ref(b"REFR", SYNTH_ACTI_CLOSE_REF, SYNTH_ACTI_CLOSE_BASE, [35.0, 20.0, 30.0]));
    home_refs.extend_from_slice(&make_ref(b"REFR", SYNTH_PORTAL_REF, SYNTH_PORTAL_DOOR_FLAGGED, [40.0, 20.0, 30.0]));
    home_refs.extend_from_slice(&make_ref(b"REFR", SYNTH_PORTAL_REF_2, SYNTH_PORTAL_DOOR_FLAGGED, [50.0, 20.0, 30.0]));
    home_refs.extend_from_slice(&make_ref(b"REFR", SYNTH_PORTAL_REF_PLAIN, SYNTH_PORTAL_DOOR_PLAIN, [60.0, 20.0, 30.0]));

    let mut cells = Vec::new();
    let mut home_cell_body = sub(b"EDID", b"SynthHomeCell\0");
    home_cell_body.extend_from_slice(&sub(b"DATA", &[1u8]));
    cells.extend_from_slice(&rec(b"CELL", SYNTH_CELL_HOME.0, 0, &home_cell_body, true));
    let home_persist = grup_children(SYNTH_CELL_HOME.0, 8, &home_refs, true);
    cells.extend_from_slice(&grup_children(SYNTH_CELL_HOME.0, 6, &home_persist, true));

    let mut outer_cell_body = sub(b"EDID", b"SynthOuterCell\0");
    outer_cell_body.extend_from_slice(&sub(b"DATA", &[WRLD_DATA_OBLIVION_PLANE | 0x01])); // wrong-sig control
    cells.extend_from_slice(&rec(b"CELL", SYNTH_CELL_OUTER.0, 0, &outer_cell_body, true));
    raw.extend_from_slice(&grup_top(b"CELL", &cells, true));

    let mut wrlds = Vec::new();
    let mut flagged_wrld = sub(b"EDID", b"SynthOuterWorld\0");
    flagged_wrld.extend_from_slice(&sub(b"DATA", &[WRLD_DATA_OBLIVION_PLANE | 0x03]));
    wrlds.extend_from_slice(&rec(b"WRLD", SYNTH_WORLD_OUTER.0, 0, &flagged_wrld, true));
    let mut plain_wrld = sub(b"EDID", b"SynthPlainWorld\0");
    plain_wrld.extend_from_slice(&sub(b"DATA", &[0x00u8]));
    wrlds.extend_from_slice(&rec(b"WRLD", SYNTH_WORLD_PLAIN.0, 0, &plain_wrld, true));
    raw.extend_from_slice(&grup_top(b"WRLD", &wrlds, true));

    Plugin::parse(&raw, "SynthMaster.esm".into()).expect("parse synthetic master")
}

fn override_plugin() -> Plugin {
    let mut raw = tes4_header(true, &["SynthMaster.esm"]);

    // Override death script: grant 2 override tokens and stage 77 (instead of primary token + stage 42).
    let mut death_override = stmt_call(0x1039, None, &args_ref_int(1, SYNTH_STAGE_OVERRIDE));
    death_override.extend_from_slice(&stmt_call(0x1002, Some(2), &args_ref_int(3, 2)));
    let scda_override = build_blocks_scda(&[(event::ON_DEATH, death_override)]);
    raw.extend_from_slice(&grup_top(
        b"SCPT",
        &scpt_rec(
            SYNTH_SCRIPT_DEATH.0,
            "SynthDeathScript",
            &scda_override,
            &[SYNTH_QUEST_DEATH.0, FormId::PLAYER_REF.0, SYNTH_TOKEN_OVERRIDE.0],
            true,
        ),
        true,
    ));

    // Strip any script from actor at old Gatekeeper FormID range.
    raw.extend_from_slice(&grup_top(
        b"NPC_",
        &rec(b"NPC_", SYNTH_LEGACY_RANGE_BASE.0, 0, &sub(b"EDID", b"SynthRangeActor\0"), true),
        true,
    ));

    Plugin::parse(&raw, "SynthOverride.esp".into()).expect("parse override plugin")
}

fn make_game<'a>(data: &'a GameData, world: World<'a>) -> Game<'a> {
    let mut g = Game::new(data, world, GameConfig::default());
    g.player.oblivion = Some(OblivionCharacterState::default());
    g
}

#[test]
fn absent_quest_records_never_fabricate_state() {
    let (data, forms, refs) = build_env_from_plugins(true, vec![base_tes4_plugin("Base", false)]);
    let mut world = World::new(&forms, &refs, SimConfig::default());
    let _ = world.add_item(FormId::PLAYER_REF, GOLD_001, 50_000);
    let _ = world.add_item(FormId::PLAYER_REF, LEGACY_SHORTCUT_HEART, 5);
    let _ = world.add_item(FormId::PLAYER_REF, LEGACY_SHORTCUT_ORE, 10);
    let mut g = make_game(&data, world);

    // Engine-called DLC shims never fabricate quest, inventory or save state when the
    // loaded plugins carry no matching quest records.
    let before = g.oblivion_world.clone();
    let heart_before = g.world.item_count(FormId::PLAYER_REF, LEGACY_SHORTCUT_HEART).unwrap_or(0);
    assert!(!summon_frostcrag_atronach(&mut g, &mut FrostcragState::default(), AtronachKind::Frost, LEGACY_SHORTCUT_HEART));
    assert!(!use_font_of_renewal(&mut g, &mut VileLairState::default(), LEGACY_SHORTCUT_ORE));
    assert_eq!(pray_shrine_of_sithis(&mut g, &mut VileLairState::default(), LEGACY_SHORTCUT_ORE, 5.0), None);
    for local in LEGACY_SHORTCUT_RECEIPT_LOCALS {
        assert_eq!(dispatch_dlc_fixture(&mut g, FormId(0x0100_0000 | local), "AnyEditorId", 3.0), None);
    }
    assert_eq!(dispatch_thieves_den_plunder_collect(&mut g, 30.0), 0);
    assert!(!dispatch_thieves_den_skeleton_kill(&mut g));
    assert_eq!(dispatch_orrery_console_activate(&mut g, 5.0), None);
    assert_eq!(g.oblivion_world.dlc, before.dlc);
    assert_eq!(g.oblivion_world.arena, before.arena);
    assert_eq!(g.oblivion_world.housing, before.housing);
    assert_eq!(g.oblivion_world.dark_brotherhood, before.dark_brotherhood);
    assert_eq!(g.oblivion_world.gray_cowl, before.gray_cowl);
    // Unrecorded IDs are never materialized; recorded ones are left untouched.
    assert_eq!(g.world.item_count(FormId::PLAYER_REF, LEGACY_SHORTCUT_HEART).unwrap_or(0), heart_before);
    assert_eq!(g.world.item_count(FormId::PLAYER_REF, LEGACY_SHORTCUT_ORE).unwrap_or(0), 10);
    assert_eq!(g.world.item_count(FormId::PLAYER_REF, GOLD_001).unwrap_or(0), 50_000);
    assert!(g.oblivion_scripts.messages.is_empty());

    // Generic record-flag portal entry still works without any quest records.
    assert!(enter_oblivion_gate_on_game(&mut g, SYNTH_PORTAL_REF, SYNTH_WORLD_OUTER, Some(SYNTH_CELL_OUTER), [1.0, 2.0, 3.0]));
    assert_eq!(activate_sigil_stone_on_game(&mut g, SYNTH_ACTI_BASE, None), SigilCollapseOutcome::NoActiveGate);
    assert!(g.quests.is_empty());
    assert_eq!(g.world.item_count(FormId::PLAYER_REF, LEGACY_SHORTCUT_KEY_A).unwrap_or(0), 0);
    assert_eq!(g.world.item_count(FormId::PLAYER_REF, LEGACY_SHORTCUT_KEY_B).unwrap_or(0), 0);
}

#[test]
fn legacy_dlc_and_world_dispatchers_have_zero_hardcoded_side_effects() {
    let (data, forms, refs) = build_env_from_plugins(true, vec![base_tes4_plugin("Base", false)]);
    let mut world = World::new(&forms, &refs, SimConfig::default());
    let _ = world.add_item(FormId::PLAYER_REF, FormId(0x0007_8001), 5);
    let mut g = make_game(&data, world);

    assert!(!dispatch_isles_event(&mut g, IslesEvent::Killed(SYNTH_LEGACY_RANGE_BASE)));
    assert!(!dispatch_isles_event(&mut g, IslesEvent::Used(LEGACY_SHORTCUT_ITEM)));
    assert!(!summon_frostcrag_atronach(&mut g, &mut FrostcragState::default(), AtronachKind::Flame, FormId(0x0007_8001)));
    assert!(!use_font_of_renewal(&mut g, &mut VileLairState::default(), FormId(0x0007_8001)));
    assert_eq!(pray_shrine_of_sithis(&mut g, &mut VileLairState::default(), FormId(0x0007_8001), 5.0), None);

    tick_live_dlc(&mut g, 600.0, 1.0, 1.0);
    assert_eq!(dispatch_spell_tome_read(&mut g, FormId(0x0007_8001), FormId(0x0007_8002)), None);
    assert!(!dispatch_thieves_den_skeleton_kill(&mut g));
    assert_eq!(dispatch_thieves_den_plunder_collect(&mut g, 10.0), 0);
    assert_eq!(dispatch_orrery_console_activate(&mut g, 5.0), None);
    assert!(!dispatch_mehrunes_razor_strike(&mut g, false, false, 100, 0.0));
    assert_eq!(dispatch_horse_armor_apply(&mut g, ArmoredHorseSlot::Shadowmere, HorseArmorKind::Elven, 1), None);
    assert_eq!(dispatch_shrine_activation(&mut g, DaedricPrince::Azura, 20, 50, 6.0, true, &BTreeSet::new()), None);
    assert_eq!(consume_beating_heart_on_game(&mut g), None);
    assert_eq!(brewing_alchemy_skill_on_game(&g, 40, 20, true), Some(40));
    assert_eq!(dispatch_dlc_fixture(&mut g, SYNTH_ACTI_BASE, "FrostcragSpellmakingingStationBefore", 10.0), None);
    assert_eq!(cyclic_phase_index(9.0, 24.0, 8), 3);
    assert!(g.quests.is_empty());
}

#[test]
fn record_flag_portal_detection_and_scripted_close_end_to_end() {
    let (data, forms, refs) = build_env_from_plugins(true, vec![base_tes4_plugin("Base", true)]);

    // Positive flag detection on arbitrary synthetic IDs.
    assert!(is_oblivion_gate_door_in(&data, SYNTH_PORTAL_DOOR_FLAGGED));
    assert!(is_oblivion_plane_world_in(&data, SYNTH_WORLD_OUTER));
    // Negative controls: unflagged DOOR/WRLD and matching bit values on wrong record signatures.
    assert!(!is_oblivion_gate_door_in(&data, SYNTH_PORTAL_DOOR_PLAIN));
    assert!(!is_oblivion_plane_world_in(&data, SYNTH_WORLD_PLAIN));
    assert!(!is_oblivion_gate_door_in(&data, SYNTH_ACTI_CLOSE_BASE));
    assert!(!is_oblivion_plane_world_in(&data, SYNTH_CELL_OUTER));

    let world = World::new(&forms, &refs, SimConfig::default());
    let mut g = make_game(&data, world);

    // Portal entry rejects unflagged door or unflagged worldspace.
    assert!(!enter_oblivion_gate_on_game(&mut g, SYNTH_PORTAL_REF_PLAIN, SYNTH_WORLD_OUTER, Some(SYNTH_CELL_OUTER), [1.0, 2.0, 3.0]));
    assert!(!enter_oblivion_gate_on_game(&mut g, SYNTH_PORTAL_REF, SYNTH_WORLD_PLAIN, Some(SYNTH_CELL_OUTER), [1.0, 2.0, 3.0]));
    let bad_anchor = GateReturnAnchor { world: None, cell: Some(SYNTH_CELL_HOME), pos: [10.0, 20.0, 30.0], rot_z: 0.0 };
    assert!(!record_gate_entry_anchor_on_game(&mut g, SYNTH_PORTAL_REF_PLAIN, SYNTH_WORLD_OUTER, bad_anchor));
    assert!(!record_gate_entry_anchor_on_game(&mut g, SYNTH_PORTAL_REF, SYNTH_WORLD_PLAIN, bad_anchor));

    // Real portal entry captures player pose dynamically (NOT manually injected!).
    g.world.get(FormId::PLAYER_REF).unwrap().cell = Some(SYNTH_CELL_HOME);
    g.world.get(FormId::PLAYER_REF).unwrap().pos = [10.0, 20.0, 30.0];
    assert!(enter_oblivion_gate_on_game(&mut g, SYNTH_PORTAL_REF, SYNTH_WORLD_OUTER, Some(SYNTH_CELL_OUTER), [90.0, 80.0, 70.0]));
    assert_eq!(g.world.peek(FormId::PLAYER_REF).unwrap().cell, Some(SYNTH_CELL_OUTER));

    // Real OBScript activator runs CloseCurrentOblivionGate (0x10C0) -> marks portal destroyed
    // (leaving GetDisabled == 0 so gate scripts observe GetDestroyed == 1) & returns player.
    let _ = g.activate(FormId::PLAYER_REF, SYNTH_ACTI_CLOSE_REF, ActMode::Hand);
    assert_eq!(g.world.is_enabled(SYNTH_PORTAL_REF), Ok(true));
    assert!(g.extra.get(&SYNTH_PORTAL_REF).is_some_and(|e| e.destroyed));
    assert!(g.activation_refused(SYNTH_PORTAL_REF));
    assert_eq!(g.world.peek(FormId::PLAYER_REF).unwrap().cell, Some(SYNTH_CELL_HOME));
    assert_eq!(g.world.peek(FormId::PLAYER_REF).unwrap().pos, [10.0, 20.0, 30.0]);
    assert_eq!(g.oblivion_scripts.current_gate_closed_count, 1);

    // Repeating closure is strictly idempotent.
    assert_eq!(
        close_current_gate_scripted_with_flags_on_game(&mut g, Some(SYNTH_PORTAL_REF), false),
        SigilCollapseOutcome::AlreadyClosed(SYNTH_PORTAL_REF)
    );
    assert_eq!(g.oblivion_scripts.current_gate_closed_count, 1);

    // CloseCurrentOblivionGate with no_reset=true still returns the player to return_anchor
    // (iNoResetFlag only suppresses worldspace cell reset) and marks portal destroyed without disabling.
    assert!(enter_oblivion_gate_on_game(&mut g, SYNTH_PORTAL_REF_2, SYNTH_WORLD_OUTER, Some(SYNTH_CELL_OUTER), [90.0, 80.0, 70.0]));
    let out2 = close_current_gate_scripted_with_flags_on_game(&mut g, None, true);
    assert!(matches!(
        out2,
        SigilCollapseOutcome::Collapsed { return_anchor: Some(a), total_closed: 2, .. } if a.cell == Some(SYNTH_CELL_HOME)
    ));
    assert_eq!(g.world.peek(FormId::PLAYER_REF).unwrap().cell, Some(SYNTH_CELL_HOME));
    assert_eq!(g.world.peek(FormId::PLAYER_REF).unwrap().pos, [10.0, 20.0, 30.0]);
    assert_eq!(g.world.is_enabled(SYNTH_PORTAL_REF_2), Ok(true));
    assert!(g.extra.get(&SYNTH_PORTAL_REF_2).is_some_and(|e| e.destroyed));
    assert!(g.activation_refused(SYNTH_PORTAL_REF_2));

    // An ordinary activator cannot be counted or destroyed as a gate.
    assert!(!close_specific_gate_idempotent_on_game(&mut g, SYNTH_ACTI_REF));
    assert!(!g.activation_refused(SYNTH_ACTI_REF));
    assert_eq!(g.oblivion_scripts.current_gate_closed_count, 2);
}

#[test]
fn on_death_non_idempotent_effects_disabled_repeat_override_and_populated_reload() {
    for prefix in ["Base", "Traduit"] {
        let (data, forms, refs) = build_env_from_plugins(true, vec![base_tes4_plugin(prefix, true)]);
        let world = World::new(&forms, &refs, SimConfig::default());
        let mut g = make_game(&data, world);

        // Disabled actor ref is reported as not present in the world; note that
        // direct `Game::kill` on a disabled ref is an unowned `combat.rs` gap
        // (recorded honestly for Phase 3B rather than editing unowned combat.rs).
        g.world.set_enabled(SYNTH_ACTOR_DISABLED_REF, false).unwrap();
        assert!(!g.present(SYNTH_ACTOR_DISABLED_REF));
        assert_eq!(g.world.is_enabled(SYNTH_ACTOR_DISABLED_REF), Ok(false));

        // Unbound actor death has zero side effects.
        let _ = g.kill(SYNTH_ACTOR_UNBOUND_REF, Some(FormId::PLAYER_REF));
        g.run_held_deaths();
        assert_eq!(g.world.item_count(FormId::PLAYER_REF, SYNTH_TOKEN_PRIMARY).unwrap_or(0), 0);

        // Bound actor kill runs OnDeath strictly once (observable AddItem count == 1).
        assert!(g.kill(SYNTH_ACTOR_REF, Some(FormId::PLAYER_REF)));
        g.run_held_deaths();
        assert_eq!(g.world.item_count(FormId::PLAYER_REF, SYNTH_TOKEN_PRIMARY).unwrap_or(0), 1);
        assert!(g.quests.get(&SYNTH_QUEST_DEATH).is_some_and(|q| q.stages_done.contains(&SYNTH_STAGE_PRIMARY)));

        // Repeat kill does NOT duplicate AddItem token.
        assert!(!g.kill(SYNTH_ACTOR_REF, Some(FormId::PLAYER_REF)));
        g.run_held_deaths();
        assert_eq!(g.world.item_count(FormId::PLAYER_REF, SYNTH_TOKEN_PRIMARY).unwrap_or(0), 1);

        // Populated OblivionGateState round-trips through full GameSnapshot.
        g.oblivion_world.gates = OblivionGateState {
            random_links: Default::default(),
            active_gate_ref: Some(SYNTH_PORTAL_REF_2),
            active_world: Some(SYNTH_WORLD_OUTER),
            return_anchor: Some(GateReturnAnchor {
                world: None,
                cell: Some(SYNTH_CELL_HOME),
                pos: [12.0, 34.0, 56.0],
                rot_z: 1.5,
            }),
            closed_gates: BTreeSet::from([SYNTH_PORTAL_REF]),
            sigil_stones_collected: 3,
            great_sigil_stone_taken: true,
            crisis_ended: false,
        };
        let snap = g.snapshot();
        let json = serde_json::to_string(&snap).expect("serialize snapshot");
        let restored: GameSnapshot = serde_json::from_str(&json).expect("deserialize snapshot");
        let restored_world = World::restore(&forms, &refs, &restored.sim).expect("restore World");
        let mut g2 = Game::restore(&data, restored_world, GameConfig::default(), &restored)
            .expect("restore snapshot");
        assert_eq!(g2.oblivion_world.gates, g.oblivion_world.gates);
        assert_eq!(g2.world.item_count(FormId::PLAYER_REF, SYNTH_TOKEN_PRIMARY).unwrap_or(0), 1);
        assert!(g2.quests.get(&SYNTH_QUEST_DEATH).is_some_and(|q| q.stages_done.contains(&SYNTH_STAGE_PRIMARY)));
    }

    // Winning override changes OnDeath effect from 1 primary token / stage 42 -> 2 override tokens / stage 77.
    let (data, forms, refs) = build_env_from_plugins(true, vec![base_tes4_plugin("Base", true), override_plugin()]);
    let world = World::new(&forms, &refs, SimConfig::default());
    let mut g = make_game(&data, world);
    assert!(g.kill(SYNTH_ACTOR_REF, Some(FormId::PLAYER_REF)));
    g.run_held_deaths();
    assert_eq!(g.world.item_count(FormId::PLAYER_REF, SYNTH_TOKEN_OVERRIDE).unwrap_or(0), 2);
    assert_eq!(g.world.item_count(FormId::PLAYER_REF, SYNTH_TOKEN_PRIMARY).unwrap_or(0), 0);
    let stages = &g.quests.get(&SYNTH_QUEST_DEATH).unwrap().stages_done;
    assert!(stages.contains(&SYNTH_STAGE_OVERRIDE));
    assert!(!stages.contains(&SYNTH_STAGE_PRIMARY));

    // Stripped script override on actor in old Gatekeeper range produces zero effects.
    assert!(g.kill(SYNTH_LEGACY_RANGE_REF, Some(FormId::PLAYER_REF)));
    g.run_held_deaths();
    assert_eq!(g.world.item_count(FormId::PLAYER_REF, LEGACY_SHORTCUT_KEY_A).unwrap_or(0), 0);
    assert_eq!(g.world.item_count(FormId::PLAYER_REF, LEGACY_SHORTCUT_KEY_B).unwrap_or(0), 0);
    assert_eq!(g.world.item_count(FormId::PLAYER_REF, SYNTH_TOKEN_PRIMARY).unwrap_or(0), 0);
}

#[test]
fn positive_script_exchange_equip_unequip_partial_legacy_json_and_fnv_isolation() {
    let (data, forms, refs) = build_env_from_plugins(true, vec![base_tes4_plugin("Translated", true)]);
    let mut world = World::new(&forms, &refs, SimConfig::default());
    let _ = world.add_item(FormId::PLAYER_REF, SYNTH_ITEM_BASE, 1);
    let _ = world.add_item(FormId::PLAYER_REF, GOLD_001, 250);
    let mut g = make_game(&data, world);

    // Positive OnActivate script-driven gold->reward exchange (replaces hardcoded house/shop/shrine logic).
    let _ = g.activate(FormId::PLAYER_REF, SYNTH_ACTI_REF, ActMode::Hand);
    assert_eq!(g.world.item_count(FormId::PLAYER_REF, GOLD_001).unwrap_or(0), 150);
    assert_eq!(g.world.item_count(FormId::PLAYER_REF, SYNTH_REWARD_ITEM).unwrap_or(0), 1);
    assert!(g.quests.get(&SYNTH_QUEST_ACT).is_some_and(|q| q.stages_done.contains(&SYNTH_STAGE_PRIMARY)));

    // Positive OnEquip / OnUnequip observable effects.
    assert!(g.item_event(FormId::PLAYER_REF, SYNTH_ITEM_BASE, event::ON_EQUIP, Some(fnv_script::vm::Value::Ref(FormId::PLAYER_REF.0))));
    assert_eq!(g.world.item_count(FormId::PLAYER_REF, SYNTH_TOKEN_EQUIP).unwrap_or(0), 1);
    assert!(g.quests.get(&SYNTH_QUEST_ITEM).is_some_and(|q| q.stages_done.contains(&SYNTH_STAGE_EQUIP)));
    assert!(g.item_event(FormId::PLAYER_REF, SYNTH_ITEM_BASE, event::ON_UNEQUIP, Some(fnv_script::vm::Value::Ref(FormId::PLAYER_REF.0))));
    assert_eq!(g.world.item_count(FormId::PLAYER_REF, SYNTH_TOKEN_UNEQUIP).unwrap_or(0), 1);
    assert!(g.quests.get(&SYNTH_QUEST_ITEM).is_some_and(|q| q.stages_done.contains(&SYNTH_STAGE_UNEQUIP)));

    // Partial legacy JSON deserializes cleanly while retaining existing values.
    let partial: OblivionGateState = serde_json::from_str(r#"{"closed_gates":["00070104"]}"#).expect("partial legacy");
    assert!(partial.closed_gates.contains(&SYNTH_PORTAL_REF));
    assert_eq!(partial.active_gate_ref, None);
    let _: OblivionDlcState = serde_json::from_str("{}").expect("empty legacy dlc");

    // Non-Oblivion session stays strictly isolated.
    let mut fnv_raw = tes4_header(false, &[]);
    fnv_raw.extend_from_slice(&grup_top(b"NPC_", &rec(b"NPC_", FormId::PLAYER_BASE.0, 0, &sub(b"EDID", b"Player\0"), false), false));
    let (fdata, fforms, frefs) = build_env_from_plugins(false, vec![Plugin::parse(&fnv_raw, "FalloutNV.esm".into()).unwrap()]);
    let mut fg = Game::new(&fdata, World::new(&fforms, &frefs, SimConfig::default()), GameConfig::default());
    assert!(!dispatch_isles_event(&mut fg, IslesEvent::Killed(SYNTH_ACTOR_REF)));
    assert_eq!(dispatch_dlc_fixture(&mut fg, SYNTH_ACTI_BASE, "FrostcragSpellmakingingStationBefore", 1.0), None);
}

#[test]
#[ignore = "requires local 2006 GOG GOTY Oblivion.esm via NVF_OBLIVION_DATA"]
fn live_oblivion_esm_detects_flagged_doors_and_worlds_without_formid_tables() {
    let dir = std::env::var("NVF_OBLIVION_DATA").expect("NVF_OBLIVION_DATA");
    let root = Path::new(&dir);
    let esm_path = if root.join("Oblivion.esm").exists() {
        root.join("Oblivion.esm")
    } else {
        root.join("Data").join("Oblivion.esm")
    };
    let raw = std::fs::read(&esm_path).expect("read Oblivion.esm");
    let plugin = Plugin::parse(&raw, "Oblivion.esm".into()).expect("parse Oblivion.esm");
    let (data, _, _) = build_env_from_plugins(true, vec![plugin]);

    let door_count = data
        .sigs
        .keys()
        .filter(|&&fid| is_oblivion_gate_door_in(&data, fid))
        .count();
    let world_count = data
        .sigs
        .keys()
        .filter(|&&fid| is_oblivion_plane_world_in(&data, fid))
        .count();
    assert_eq!(door_count, 24, "expected 24 DOOR records with FNAM & 0x01 in 2006 Oblivion.esm");
    assert_eq!(world_count, 14, "expected 14 WRLD records with DATA & 0x04 in 2006 Oblivion.esm");
}

mod portal_travel {
    use super::*;
    use fnv_game::functions::Ctx;
    use fnv_script::oblivion::{OP_CLOSE_CURRENT_OBLIVION_GATE, OP_POS_WORLD};
    use fnv_script::vm::{ArgValue, Value};

    const HOME: u32 = 0x8120;
    const AWAY: u32 = 0x8130;
    const BASE: u32 = 0x8160;
    const ENTRY: FormId = FormId(HOME + 2);
    const START: [f32; 3] = [23., 37., 12.];

    fn fixture(
        tes4: bool,
        clear: Option<&[u8; 4]>,
        plain: bool,
        linked: bool,
    ) -> (GameData, FormStore, RefTable) {
        fixture_with_flags(tes4, clear, plain, linked, 0)
    }

    fn fixture_with_flags(
        tes4: bool,
        clear: Option<&[u8; 4]>,
        plain: bool,
        linked: bool,
        entry_flags: u32,
    ) -> (GameData, FormStore, RefTable) {
        let record = |sig: &[u8; 4], id, body: Vec<u8>| rec(sig, id, 0, &body, tes4);
        let door = |flag| {
            record(
                b"DOOR",
                BASE,
                [sub(b"EDID", b"DecoyOblivionGate\0"), sub(b"FNAM", &[flag])].concat(),
            )
        };
        let world = |id, flag| {
            record(
                b"WRLD",
                id,
                [
                    sub(b"EDID", format!("DecoyOblivionPlane{id}\0").as_bytes()),
                    sub(b"DATA", &[flag]),
                ]
                .concat(),
            )
        };
        let mut raw = tes4_header(tes4, &[]);
        raw.extend(grup_top(
            b"NPC_",
            &record(b"NPC_", 7, sub(b"EDID", b"Traveler\0")),
            tes4,
        ));
        raw.extend(grup_top(
            b"DOOR",
            &door(if plain { 0 } else { DOOR_FNAM_OBLIVION_GATE }),
            tes4,
        ));
        let mut worlds = vec![];
        for id in [HOME, AWAY] {
            worlds.extend(world(
                id,
                if id == AWAY && !plain {
                    WRLD_DATA_OBLIVION_PLANE
                } else {
                    0
                },
            ));
            let cell = id + 1;
            let mut children = record(
                b"CELL",
                cell,
                [sub(b"DATA", &[0]), sub(b"XCLC", &[0; 8])].concat(),
            );
            let mut body = sub(b"NAME", &BASE.to_le_bytes());
            if id == HOME && linked {
                let mut dest = (AWAY + 2).to_le_bytes().to_vec();
                dest.extend([0; 24]);
                if !tes4 {
                    dest.extend([0; 4]);
                }
                body.extend(sub(b"XTEL", &dest));
            }
            body.extend(sub(b"DATA", &[0; 24]));
            let flags = if id == HOME { entry_flags } else { 0 };
            let mut refs = rec(b"REFR", id + 2, flags, &body, tes4);
            if id == HOME {
                refs.extend(record(
                    b"ACHR",
                    FormId::PLAYER_REF.0,
                    [sub(b"NAME", &7u32.to_le_bytes()), sub(b"DATA", &[0; 24])].concat(),
                ));
            }
            children.extend(grup_children(
                cell,
                6,
                &grup_children(cell, 8, &refs, tes4),
                tes4,
            ));
            worlds.extend(grup_children(id, 1, &children, tes4));
        }
        raw.extend(grup_top(b"WRLD", &worlds, tes4));
        let mut plugins = vec![Plugin::parse(&raw, "Glass.esm".into()).unwrap()];
        if let Some(sig) = clear {
            let mut patch = tes4_header(tes4, &["Glass.esm"]);
            let winner = if sig == b"DOOR" {
                door(0)
            } else {
                world(AWAY, 0)
            };
            patch.extend(grup_top(sig, &winner, tes4));
            plugins.push(Plugin::parse(&patch, "Clear.esp".into()).unwrap());
        }
        build_env_from_plugins(tes4, plugins)
    }

    fn ctx(opcode: u16) -> Ctx {
        Ctx {
            unit: "Glass".into(),
            opcode,
            on: Some(FormId::PLAYER_REF),
            self_ref: Some(ENTRY),
            action_ref: None,
            quest: None,
            inst: None,
            in_condition: false,
        }
    }

    fn cross(
        tes4: bool,
        clear: Option<&[u8; 4]>,
        plain: bool,
        linked: bool,
        position: bool,
        hand: bool,
    ) {
        let (data, forms, refs) = fixture(tes4, clear, plain, linked);
        let world = || World::new(&forms, &refs, SimConfig::default());
        let mut g = Game::new(&data, world(), GameConfig::default());
        let player = FormId::PLAYER_REF;
        let pc = g.world.get(player).unwrap();
        pc.pos = START;
        pc.rot[2] = 0.75;
        assert_eq!(g.world.worldspace_of(player), Some(FormId(HOME)));
        if position {
            let mut args = vec![ArgValue::Value(Value::Num(3.)); 4];
            args.push(ArgValue::Value(Value::Ref(AWAY)));
            let mut call = ctx(OP_POS_WORLD);
            if !hand {
                call.self_ref = None;
            }
            g.call_function(&call, &args);
        } else {
            g.activate(
                player,
                ENTRY,
                if hand {
                    ActMode::Hand
                } else {
                    ActMode::Default
                },
            )
            .unwrap();
        }
        assert_eq!(
            g.cell_of(player),
            Some(FormId(if linked || position {
                AWAY + 1
            } else {
                HOME + 1
            }))
        );
        let gate = tes4 && clear.is_none() && !plain && linked;
        let state = &g.oblivion_world.gates;
        assert_eq!(state.active_gate_ref, gate.then_some(ENTRY));
        assert_eq!(state.active_world, gate.then_some(FormId(AWAY)));
        assert_eq!(
            state.return_anchor,
            gate.then_some(GateReturnAnchor {
                world: Some(FormId(HOME)),
                cell: Some(FormId(HOME + 1)),
                pos: START,
                rot_z: 0.75
            })
        );
        if !tes4 {
            return;
        }
        let snapshot = g.snapshot();
        // Restore the actor's cell too. A fresh world puts the player back
        // on the entry side and is not a live visit to the saved plane.
        let saved = World::restore(&forms, &refs, &snapshot.sim).unwrap();
        let mut restored = Game::restore(&data, saved, GameConfig::default(), &snapshot).unwrap();
        for run in [&mut g, &mut restored] {
            for _ in 0..2 {
                run.call_function(&ctx(OP_CLOSE_CURRENT_OBLIVION_GATE), &[]);
                assert_eq!(
                    run.oblivion_scripts.current_gate_closed_count,
                    u32::from(gate)
                );
                assert_eq!(run.world.is_enabled(ENTRY), Ok(true));
                assert_eq!(run.extra.get(&ENTRY).is_some_and(|e| e.destroyed), gate);
                assert_eq!(run.activation_refused(ENTRY), gate);
                assert!(run.oblivion_world.gates.return_anchor.is_none());
                if gate {
                    let pc = run.world.peek(player).unwrap();
                    assert_eq!(
                        (pc.cell, pc.pos, pc.rot[2]),
                        (Some(FormId(HOME + 1)), START, 0.75)
                    );
                }
            }
        }
        let cold = Game::restore(&data, world(), GameConfig::default(), &g.snapshot()).unwrap();
        assert_eq!(cold.world.is_enabled(ENTRY), Ok(true));
        assert_eq!(cold.extra.get(&ENTRY).is_some_and(|e| e.destroyed), gate);
        assert_eq!(cold.activation_refused(ENTRY), gate);
        assert_eq!(
            cold.oblivion_scripts.current_gate_closed_count,
            u32::from(gate)
        );
    }

    #[test]
    fn migration_respects_initial_disable_and_winning_door_flags() {
        for (flags, patch) in [(fnv_sim::refs::FLAG_INITIALLY_DISABLED, None), (0, Some(b"DOOR"))] {
            let (data, forms, refs) = fixture_with_flags(true, patch, false, true, flags);
            let mut game = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
            game.oblivion_world.gates.closed_gates.insert(ENTRY);
            game.world.set_enabled(ENTRY, false).unwrap();
            game.world.keep_own_enable(ENTRY);
            let save = game.snapshot();
            let restored = Game::restore(
                &data, World::restore(&forms, &refs, &save.sim).unwrap(), GameConfig::default(), &save,
            ).unwrap();
            assert_eq!(restored.world.is_enabled(ENTRY), Ok(false));
            assert!(restored.activation_refused(ENTRY));
            assert!(restored.extra.get(&ENTRY).unwrap().destroyed);
        }
    }

    #[test]
    fn xtel_activation_records_and_closes() {
        for hand in [false, true] {
            cross(true, None, false, true, false, hand);
        }
    }
    #[test]
    fn position_world_records_and_closes() {
        for owner in [false, true] {
            cross(true, None, false, true, true, owner);
        }
    }
    #[test]
    fn cleared_or_missing_links_and_fallout_do_not_enter() {
        for position in [false, true] {
            for sig in [b"DOOR", b"WRLD"] {
                cross(true, Some(sig), false, true, position, false);
            }
            cross(true, None, true, true, position, false);
        }
        cross(true, None, false, false, false, false);
        cross(true, None, false, false, true, false);
        cross(false, None, false, true, false, false);
    }

    #[test]
    fn close_current_oblivion_gate_no_reset_returns_player_destroys_without_disabling_and_drives_gate_gamemode() {
        struct SynthEnv {
            quest_id: u32,
            quest_edid: String,
        }
        impl fnv_script::compile::Env for SynthEnv {
            fn form(&self, name: &str) -> Option<fnv_script::compile::FormInfo> {
                if name.eq_ignore_ascii_case(&self.quest_edid) {
                    return Some(fnv_script::compile::FormInfo {
                        form: self.quest_id,
                        sig: *b"QUST",
                    });
                }
                None
            }
            fn info(&self, _: u32) -> Option<fnv_script::compile::FormInfo> {
                None
            }
            fn editor_id(&self, _: u32) -> Option<String> {
                None
            }
            fn local_form(&self, id: u32) -> Option<u32> {
                Some(id)
            }
            fn script_vars(&self, _: u32) -> Option<Vec<fnv_script::unit::VarDecl>> {
                None
            }
        }

        let compile_obscript = |source: &str, quest_id: u32, quest_edid: &str| -> (Vec<u8>, Vec<u32>) {
            let table = FunctionTable::builtin().expect("builtin table");
            let env = SynthEnv {
                quest_id,
                quest_edid: quest_edid.to_string(),
            };
            let compiled = fnv_script::compile::compile(source, &table, &env, None);
            assert!(
                compiled.errors().next().is_none(),
                "compile failed: {:?}",
                compiled.diags
            );
            let scros: Vec<u32> = compiled
                .refs
                .iter()
                .map(|r| match r {
                    fnv_script::unit::RefSlot::Form(f) | fnv_script::unit::RefSlot::Unmapped(f) => *f,
                    fnv_script::unit::RefSlot::Local(l) => *l,
                })
                .collect();
            (compiled.bytes, scros)
        };

        // Controls 1, 2, 3, 4, 5, 6, 7 across renamed/translated text AND remapped plugin index!
        for (idx_shift, label_prefix, clear_override) in [
            (0u32, "SynthGate", None),
            (1u32, "PortailTraduit", None),
            (0u32, "OverrideClearDoor", Some(b"DOOR")),
            (0u32, "OverrideClearWorld", Some(b"WRLD")),
        ] {
            let quest_local = 0x0007_8100u32;
            let scpt_gate_local = 0x0007_8101u32;
            let scpt_close_local = 0x0007_8102u32;
            let door_base_local = 0x0007_8103u32;
            let acti_close_local = 0x0007_8104u32;
            let world_home_local = 0x0007_8110u32;
            let cell_home_local = 0x0007_8111u32;
            let gate_ref_local = 0x0007_8112u32;
            let gate_ref_2_local = 0x0007_8113u32;
            let world_plane_local = 0x0007_8120u32;
            let cell_plane_local = 0x0007_8121u32;
            let plane_dest_ref_local = 0x0007_8122u32;
            let close_acti_ref_local = 0x0007_8123u32;

            let quest_edid = format!("{label_prefix}Quest");
            let gate_src = format!(
                "scn {label_prefix}DoorScript\n\
                 begin GameMode\n\
                   if GetDisabled == 1\n\
                     return\n\
                   endif\n\
                   if GetDestroyed == 1 && GetStage {quest_edid} < 50\n\
                     SetStage {quest_edid} 50\n\
                   endif\n\
                 end\n"
            );
            let (gate_scda, gate_scros) = compile_obscript(&gate_src, quest_local, &quest_edid);
            // TES4 `CloseCurrentOblivionGate 1` (opcode 0x10C0 with iNoResetFlag = 1)
            let mut close_args = Vec::new();
            close_args.extend_from_slice(&1u16.to_le_bytes());
            close_args.push(b'n');
            close_args.extend_from_slice(&1i32.to_le_bytes());
            let close_scda = build_blocks_scda(&[(
                event::ON_ACTIVATE,
                stmt_call(0x10C0, None, &close_args),
            )]);
            let close_scros: Vec<u32> = Vec::new();

            let mut raw = tes4_header(true, &[]);
            raw.extend(grup_top(
                b"NPC_",
                &rec(b"NPC_", 7, 0, &sub(b"EDID", b"Player\0"), true),
                true,
            ));
            let mut scpts = scpt_rec(scpt_gate_local, &format!("{label_prefix}DoorScript"), &gate_scda, &gate_scros, true);
            scpts.extend(scpt_rec(scpt_close_local, &format!("{label_prefix}CloseNoResetScript"), &close_scda, &close_scros, true));
            raw.extend(grup_top(b"SCPT", &scpts, true));
            raw.extend(grup_top(b"QUST", &qust_rec(quest_local, &quest_edid, &[10, 50], true), true));

            let door_name = format!("{label_prefix} Portal\0");
            let mut door_body = sub(b"EDID", format!("{label_prefix}Door\0").as_bytes());
            door_body.extend(sub(b"FULL", door_name.as_bytes()));
            door_body.extend(sub(b"SCRI", &scpt_gate_local.to_le_bytes()));
            door_body.extend(sub(b"FNAM", &[DOOR_FNAM_OBLIVION_GATE]));
            raw.extend(grup_top(b"DOOR", &rec(b"DOOR", door_base_local, 0, &door_body, true), true));

            let mut acti_body = sub(b"EDID", format!("{label_prefix}Closer\0").as_bytes());
            acti_body.extend(sub(b"FULL", format!("{label_prefix} Core\0").as_bytes()));
            acti_body.extend(sub(b"SCRI", &scpt_close_local.to_le_bytes()));
            raw.extend(grup_top(b"ACTI", &rec(b"ACTI", acti_close_local, 0, &acti_body, true), true));

            let mut worlds = Vec::new();
            // Home worldspace (plain DATA=0)
            worlds.extend(rec(
                b"WRLD",
                world_home_local,
                0,
                &[sub(b"EDID", format!("{label_prefix}HomeWorld\0").as_bytes()), sub(b"DATA", &[0u8])].concat(),
                true,
            ));
            let mut home_cell = rec(
                b"CELL",
                cell_home_local,
                0,
                &[sub(b"DATA", &[0u8]), sub(b"XCLC", &[0u8; 8])].concat(),
                true,
            );
            let mut xtel = plane_dest_ref_local.to_le_bytes().to_vec();
            xtel.extend([0u8; 24]);
            let mut gate_ref_body = sub(b"NAME", &door_base_local.to_le_bytes());
            gate_ref_body.extend(sub(b"XTEL", &xtel));
            gate_ref_body.extend(sub(b"DATA", &[0u8; 24]));
            let mut home_refs = rec(b"REFR", gate_ref_local, 0x0400, &gate_ref_body, true);
            home_refs.extend(rec(
                b"REFR",
                gate_ref_2_local,
                0x0400,
                &[
                    sub(b"NAME", &door_base_local.to_le_bytes()),
                    sub(b"XESP", &[gate_ref_local.to_le_bytes(), [0; 4]].concat()),
                    sub(b"DATA", &[0u8; 24]),
                ].concat(),
                true,
            ));
            home_refs.extend(rec(
                b"ACHR",
                FormId::PLAYER_REF.0,
                0x0400,
                &[sub(b"NAME", &7u32.to_le_bytes()), sub(b"DATA", &[0u8; 24])].concat(),
                true,
            ));
            home_cell.extend(grup_children(
                cell_home_local,
                6,
                &grup_children(cell_home_local, 8, &home_refs, true),
                true,
            ));
            worlds.extend(grup_children(world_home_local, 1, &home_cell, true));

            // Oblivion plane worldspace (DATA=0x04)
            worlds.extend(rec(
                b"WRLD",
                world_plane_local,
                0,
                &[
                    sub(b"EDID", format!("{label_prefix}PlaneWorld\0").as_bytes()),
                    sub(b"DATA", &[WRLD_DATA_OBLIVION_PLANE]),
                ]
                .concat(),
                true,
            ));
            let mut plane_cell = rec(
                b"CELL",
                cell_plane_local,
                0,
                &[sub(b"DATA", &[0u8]), sub(b"XCLC", &[0u8; 8])].concat(),
                true,
            );
            let mut plane_refs = rec(
                b"REFR",
                plane_dest_ref_local,
                0x0400,
                &[sub(b"NAME", &door_base_local.to_le_bytes()), sub(b"DATA", &[0u8; 24])].concat(),
                true,
            );
            plane_refs.extend(rec(
                b"REFR",
                close_acti_ref_local,
                0x0400,
                &[sub(b"NAME", &acti_close_local.to_le_bytes()), sub(b"DATA", &[0u8; 24])].concat(),
                true,
            ));
            plane_cell.extend(grup_children(
                cell_plane_local,
                6,
                &grup_children(cell_plane_local, 8, &plane_refs, true),
                true,
            ));
            worlds.extend(grup_children(world_plane_local, 1, &plane_cell, true));
            raw.extend(grup_top(b"WRLD", &worlds, true));

            let mut plugins = Vec::new();
            if idx_shift > 0 {
                let dummy = tes4_header(true, &[]);
                plugins.push(Plugin::parse(&dummy, "DummyLead.esm".into()).unwrap());
            }
            let main_name = format!("{label_prefix}.esm");
            plugins.push(Plugin::parse(&raw, main_name.clone()).unwrap());
            if let Some(sig) = clear_override {
                let mut patch = tes4_header(true, &[&main_name]);
                if sig == b"DOOR" {
                    let mut b = sub(b"EDID", format!("{label_prefix}Door\0").as_bytes());
                    b.extend(sub(b"SCRI", &scpt_gate_local.to_le_bytes()));
                    b.extend(sub(b"FNAM", &[0u8]));
                    patch.extend(grup_top(b"DOOR", &rec(b"DOOR", door_base_local, 0, &b, true), true));
                } else {
                    let mut b = sub(b"EDID", format!("{label_prefix}PlaneWorld\0").as_bytes());
                    b.extend(sub(b"DATA", &[0u8]));
                    patch.extend(grup_top(b"WRLD", &rec(b"WRLD", world_plane_local, 0, &b, true), true));
                }
                plugins.push(Plugin::parse(&patch, "StripFlag.esp".into()).unwrap());
            }

            let (data, forms, refs) = build_env_from_plugins(true, plugins);
            let shift = |local: u32| FormId((idx_shift << 24) | local);
            let quest_id = shift(quest_local);
            let cell_home = shift(cell_home_local);
            let cell_plane = shift(cell_plane_local);
            let gate_ref = shift(gate_ref_local);
            let gate_ref_2 = shift(gate_ref_2_local);
            let close_ref = shift(close_acti_ref_local);

            let mut g = make_game(&data, World::new(&forms, &refs, SimConfig::default()));
            g.start_quest(quest_id);
            g.set_stage(quest_id, 10);
            // Dismiss any quest-update notification box opened by SetStage so GameMode runs.
            for _ in 0..4 {
                if g.front_box().is_some() {
                    let _ = g.set_front_box_button(0);
                    g.close_menu();
                    g.tick();
                } else if g.in_menu() {
                    g.close_menu();
                } else {
                    break;
                }
            }
            assert!(!g.in_menu(), "message box dismissed before GameMode test");
            let home_pos = [321.0, 654.0, 98.0];
            {
                let pc = g.world.get(FormId::PLAYER_REF).unwrap();
                pc.cell = Some(cell_home);
                pc.pos = home_pos;
                pc.rot[2] = 1.25;
            }
            g.set_loaded(BTreeSet::from([cell_home, cell_plane]));

            // Enter gate via real hand activation of XTEL portal door.
            g.activate(FormId::PLAYER_REF, gate_ref, ActMode::Hand).expect("activate portal");
            assert_eq!(g.cell_of(FormId::PLAYER_REF), Some(cell_plane));

            // Activate closer object running OBScript `CloseCurrentOblivionGate 1` (no_reset=true).
            g.activate(FormId::PLAYER_REF, close_ref, ActMode::Hand).expect("activate closer");

            if clear_override.is_some() {
                // Winning override cleared DOOR.FNAM or WRLD.DATA -> not an Oblivion gate!
                assert_eq!(g.cell_of(FormId::PLAYER_REF), Some(cell_plane));
                assert_eq!(g.oblivion_scripts.current_gate_closed_count, 0);
                assert!(!g.extra.get(&gate_ref).is_some_and(|e| e.destroyed));
                assert!(!g.activation_refused(gate_ref));
                g.tick();
                assert_eq!(g.quests.get(&quest_id).map(|q| q.stage()), Some(10));
                continue;
            }

            // 1. Player ALWAYS teleports back to return_anchor even with CloseCurrentOblivionGate 1!
            let pc = g.world.peek(FormId::PLAYER_REF).unwrap();
            assert_eq!((pc.cell, pc.pos, pc.rot[2]), (Some(cell_home), home_pos, 1.25));
            // 2. Gate remains enabled (GetDisabled == 0), marked destroyed (GetDestroyed == 1), and refuses activation!
            assert_eq!(g.world.is_enabled(gate_ref), Ok(true));
            assert!(g.extra.get(&gate_ref).is_some_and(|e| e.destroyed));
            assert!(g.activation_refused(gate_ref));
            assert_eq!(g.oblivion_scripts.current_gate_closed_count, 1);

            let reload = |game: &Game<'_>| {
                let bytes = serde_json::to_vec(&game.snapshot()).unwrap();
                let save: GameSnapshot = serde_json::from_slice(&bytes).unwrap();
                let restored = World::restore(&forms, &refs, &save.sim).unwrap();
                Game::restore(&data, restored, GameConfig::default(), &save).unwrap()
            };
            let read = |game: &mut Game<'_>, id, name: &str| {
                let mut call = ctx(data.table.by_name(name).unwrap());
                call.on = Some(id);
                game.call_function(&call, &[]).num()
            };
            // Recreate the legacy save before the next GameMode frame.
            let mut old = reload(&g);
            old.extra.entry(gate_ref).or_default().destroyed = false;
            old.world.set_enabled(gate_ref, false).unwrap();
            old.world.keep_own_enable(gate_ref);
            assert!(old.world.keeps_own_enable(gate_ref));
            assert!(!old.world.peek(gate_ref).unwrap().enabled());
            let mut migrated = reload(&old);
            assert_eq!(read(&mut migrated, gate_ref, "GetDisabled"), 0.);
            assert_eq!(read(&mut migrated, gate_ref, "GetDestroyed"), 1.);
            assert!(migrated.activation_refused(gate_ref));
            for mode in [ActMode::Hand, ActMode::Default, ActMode::Block] {
                let result = migrated.activate(FormId::PLAYER_REF, gate_ref, mode).unwrap();
                assert_eq!(result["result"], "destroyed");
                assert_eq!(migrated.cell_of(FormId::PLAYER_REF), Some(cell_home));
            }
            assert_eq!(migrated.quests[&quest_id].stage(), 10);
            migrated.tick();
            assert_eq!(migrated.quests[&quest_id].stage(), 50);
            assert_eq!(reload(&migrated).oblivion_scripts.current_gate_closed_count, 1);

            // A modern script can disable a closed reference independently.
            let mut disabled = reload(&g);
            disabled.run_source("Disable", fnv_game::game::RunCtx {
                self_ref: Some(gate_ref), ..Default::default()
            }).unwrap();
            assert_eq!(read(&mut disabled, gate_ref, "GetDisabled"), 1.);
            let mut modern = reload(&disabled);
            assert_eq!(read(&mut modern, gate_ref, "GetDisabled"), 1.);
            assert_eq!(read(&mut modern, gate_ref, "GetDestroyed"), 1.);

            // A legacy child must follow the parent in both directions.
            assert!(close_specific_gate_idempotent_on_game(&mut disabled, gate_ref_2));
            disabled.extra.entry(gate_ref_2).or_default().destroyed = false;
            disabled.world.set_enabled(gate_ref_2, false).unwrap();
            disabled.world.keep_own_enable(gate_ref_2);
            let mut child = reload(&disabled);
            assert_eq!(child.world.enable_parent(gate_ref_2).unwrap().reference, gate_ref);
            assert!(!child.world.keeps_own_enable(gate_ref_2));
            assert_eq!(read(&mut child, gate_ref_2, "GetDisabled"), 1.);
            child.world.set_enabled(gate_ref, true).unwrap();
            assert_eq!(read(&mut child, gate_ref_2, "GetDisabled"), 0.);
            assert_eq!(read(&mut child, gate_ref_2, "GetDestroyed"), 1.);

            // 3. Gate's GameMode script observes GetDisabled == 0 && GetDestroyed == 1 -> advances quest to stage 50!
            g.tick();
            assert_eq!(
                g.quests.get(&quest_id).map(|q| q.stage()),
                Some(50),
                "gate GameMode script must advance stage 10 -> 50 when GetDisabled==0 && GetDestroyed==1"
            );

            // Repeat close is strictly idempotent (AlreadyClosed, count stays 1).
            assert_eq!(
                close_current_gate_scripted_with_flags_on_game(&mut g, Some(gate_ref), true),
                SigilCollapseOutcome::AlreadyClosed(gate_ref)
            );
            assert_eq!(g.oblivion_scripts.current_gate_closed_count, 1);

            // CloseOblivionGate / ForceCloseOblivionGate on a second gate marks destroyed without disabling.
            assert!(close_specific_gate_idempotent_on_game(&mut g, gate_ref_2));
            assert!(!close_specific_gate_idempotent_on_game(&mut g, gate_ref_2));
            assert_eq!(g.world.is_enabled(gate_ref_2), Ok(true));
            assert!(g.extra.get(&gate_ref_2).is_some_and(|e| e.destroyed));
            assert!(g.activation_refused(gate_ref_2));
            assert_eq!(g.oblivion_scripts.current_gate_closed_count, 2);

            // Cold snapshot/restore preserves GetDisabled==0, GetDestroyed==1, activation_refused==true, count==2.
            let cold = Game::restore(
                &data,
                World::new(&forms, &refs, SimConfig::default()),
                GameConfig::default(),
                &g.snapshot(),
            )
            .expect("cold restore");
            assert_eq!(cold.world.is_enabled(gate_ref), Ok(true));
            assert!(cold.extra.get(&gate_ref).is_some_and(|e| e.destroyed));
            assert!(cold.activation_refused(gate_ref));
            assert_eq!(cold.world.is_enabled(gate_ref_2), Ok(true));
            assert!(cold.extra.get(&gate_ref_2).is_some_and(|e| e.destroyed));
            assert!(cold.activation_refused(gate_ref_2));
            assert_eq!(cold.oblivion_scripts.current_gate_closed_count, 2);
            // Absent active gate produces NoActiveGate with zero side effects.
            assert_eq!(
                close_current_gate_scripted_with_flags_on_game(&mut g, None, true),
                SigilCollapseOutcome::NoActiveGate
            );
        }

        // Fallout (FNV/FO3) isolation control: CloseCurrentOblivionGate returns NotOblivion
        // and CloseOblivionGate returns false without mutating enabled/destroyed state.
        let (fnv_data, fnv_forms, fnv_refs) = fixture(false, None, false, true);
        let mut fnv_g = Game::new(&fnv_data, World::new(&fnv_forms, &fnv_refs, SimConfig::default()), GameConfig::default());
        assert_eq!(
            close_current_gate_scripted_with_flags_on_game(&mut fnv_g, Some(ENTRY), true),
            SigilCollapseOutcome::NotOblivion
        );
        assert!(!close_specific_gate_idempotent_on_game(&mut fnv_g, ENTRY));
        assert_eq!(fnv_g.world.is_enabled(ENTRY), Ok(true));
        assert!(!fnv_g.extra.get(&ENTRY).is_some_and(|e| e.destroyed));
        assert!(!fnv_g.activation_refused(ENTRY));
    }
}
