//! Clean-room synthetic `.ess` fixture and resilience tests for `fnv_save::ess`.
//!
//! **Local fixture note:** No real Classic Oblivion `.ess` sample exists locally, so all
//! fixtures in this test suite are synthesized from scratch following the public TES4 save
//! specification `[documented: UESP Tes4Mod:Save_File_Format]`. Live Classic `.ess`
//! round-trip validation (including confirming `CHANGE_RECORD_EXTENDED_SIZE_FLAG`, exact
//! numeric `EssFormType` codes, and change-record delta bitfields) awaits a real classic
//! save fixture.

use fnv_save::ess::{
    classify_iref, detect_ess_save_kind, load_ess, parse_ess_header, parse_ess_save,
    parse_ess_summary, remap_form_id_for_load_order, resolve_iref, resolve_iref_tolerant,
    EssError, EssFormType, EssGlobal, EssRefKind, EssSystemTime, EssWarningCode,
    CHANGE_ACTOR_BASE_ATTRIBUTES, CHANGE_ACTOR_BASE_DATA, CHANGE_ACTOR_BASE_FACTION,
    CHANGE_ACTOR_BASE_FULLNAME, CHANGE_ACTOR_BASE_HEALTH, CHANGE_ACTOR_BASE_SKILL,
    CHANGE_ACTOR_BASE_SPELLLIST, CHANGE_FORM_FLAGS, CHANGE_GLOB_VALUE, CHANGE_QUST_FLAGS,
    CHANGE_QUST_SCRIPT_VARS, CHANGE_QUST_STAGES, CHANGE_RECORD_EXTENDED_SIZE_FLAG,
    CHANGE_REFR_ENABLED, CHANGE_REFR_INVENTORY, CHANGE_REFR_LOCK,
    CHANGE_REFR_MOVE, CHANGE_REFR_SCALE, ESS_IMPORT_FORMAT, ESS_MAGIC, MAX_CHANGE_RECORDS,
    PLAYER_BASE_FORM_ID, PLAYER_REF_FORM_ID,
};
use fnv_save::{SaveGameKind, SaveKind};
use std::fs;
use std::path::PathBuf;

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("nvf-ess-import-{label}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn push_bstring(out: &mut Vec<u8>, text: &[u8], nul_terminated: bool) {
    let extra = usize::from(nul_terminated);
    out.push(u8::try_from(text.len() + extra).unwrap());
    out.extend_from_slice(text);
    if nul_terminated {
        out.push(0);
    }
}

struct RawChangeRecord {
    form_id: u32,
    raw_type: u8,
    flags: u32,
    version: u8,
    data: Vec<u8>,
}

struct EssFixture<'a> {
    pc_name: &'a [u8],
    pc_level: u16,
    pc_location: &'a [u8],
    plugins: &'a [&'a str],
    world_id: u32,
    world_x: i32,
    world_y: i32,
    cell_id: u32,
    pc_pos: [f32; 3],
    globals: &'a [EssGlobal],
    records: Vec<RawChangeRecord>,
    mid_trailer: &'a [u8],
    form_ids: &'a [u32],
    world_spaces: &'a [u32],
    end_trailer: &'a [u8],
}

fn sample_time(year: u16, month: u16, day: u16, hour: u16, minute: u16, second: u16) -> EssSystemTime {
    EssSystemTime {
        year,
        month,
        day_of_week: 2,
        day,
        hour,
        minute,
        second,
        milliseconds: 0,
    }
}

fn build_ess(fix: &EssFixture<'_>) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(ESS_MAGIC);
    out.push(0x7D);
    out.push(0x24);
    out.extend_from_slice(&sample_time(2007, 4, 24, 12, 0, 0).to_le_bytes());

    out.extend_from_slice(&1u32.to_le_bytes()); // header_version
    let header_size_pos = out.len();
    out.extend_from_slice(&0u32.to_le_bytes()); // patched below
    let header_start = out.len();

    out.extend_from_slice(&7u32.to_le_bytes()); // save_num
    push_bstring(&mut out, fix.pc_name, true);
    out.extend_from_slice(&fix.pc_level.to_le_bytes());
    push_bstring(&mut out, fix.pc_location, true);
    out.extend_from_slice(&12.5f32.to_le_bytes()); // game_days
    out.extend_from_slice(&7_200_000u32.to_le_bytes()); // game_ticks
    out.extend_from_slice(&sample_time(433, 8, 28, 14, 30, 0).to_le_bytes());

    let rgb = [255u8, 10, 20, 30, 200, 40, 50, 60, 220, 128, 128, 128];
    let ss_size = u32::try_from(8 + rgb.len()).unwrap();
    out.extend_from_slice(&ss_size.to_le_bytes());
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&rgb);

    let save_header_size = u32::try_from(out.len() - header_start).unwrap();
    out[header_size_pos..header_size_pos + 4].copy_from_slice(&save_header_size.to_le_bytes());

    out.push(u8::try_from(fix.plugins.len()).unwrap());
    for p in fix.plugins {
        push_bstring(&mut out, p.as_bytes(), false);
    }

    let form_ids_offset_pos = out.len();
    out.extend_from_slice(&0u32.to_le_bytes()); // patched below
    out.extend_from_slice(&u32::try_from(fix.records.len()).unwrap().to_le_bytes());
    out.extend_from_slice(&0xFF00_0100u32.to_le_bytes()); // next_object_id
    out.extend_from_slice(&fix.world_id.to_le_bytes());
    out.extend_from_slice(&fix.world_x.to_le_bytes());
    out.extend_from_slice(&fix.world_y.to_le_bytes());
    out.extend_from_slice(&fix.cell_id.to_le_bytes());
    for v in fix.pc_pos {
        out.extend_from_slice(&v.to_le_bytes());
    }

    out.extend_from_slice(&u16::try_from(fix.globals.len()).unwrap().to_le_bytes());
    for g in fix.globals {
        out.extend_from_slice(&g.iref.to_le_bytes());
        out.extend_from_slice(&g.value.to_le_bytes());
    }

    // Minimal valid TES4 post-global sections before change records
    // [documented: UESP Oblivion Mod:Save File Format].
    out.extend_from_slice(&0u16.to_le_bytes()); // tesClassSize
    out.extend_from_slice(&0u16.to_le_bytes()); // processesSize
    out.extend_from_slice(&0u16.to_le_bytes()); // specEventSize
    out.extend_from_slice(&0u16.to_le_bytes()); // weatherSize
    out.extend_from_slice(&0u32.to_le_bytes()); // playerCombatCount
    out.extend_from_slice(&0u32.to_le_bytes()); // createdNum
    out.extend_from_slice(&0u16.to_le_bytes()); // quickKeysSize
    out.extend_from_slice(&0u16.to_le_bytes()); // reticuleSize
    out.extend_from_slice(&0u16.to_le_bytes()); // interfaceSize
    out.extend_from_slice(&0u16.to_le_bytes()); // regionsSize

    for rec in &fix.records {
        out.extend_from_slice(&rec.form_id.to_le_bytes());
        out.push(rec.raw_type);
        out.extend_from_slice(&rec.flags.to_le_bytes());
        out.push(rec.version);
        out.extend_from_slice(&u16::try_from(rec.data.len()).unwrap().to_le_bytes());
        out.extend_from_slice(&rec.data);
    }

    out.extend_from_slice(fix.mid_trailer);

    let form_ids_offset = u32::try_from(out.len()).unwrap();
    out[form_ids_offset_pos..form_ids_offset_pos + 4]
        .copy_from_slice(&form_ids_offset.to_le_bytes());

    out.extend_from_slice(&u32::try_from(fix.form_ids.len()).unwrap().to_le_bytes());
    for id in fix.form_ids {
        out.extend_from_slice(&id.to_le_bytes());
    }
    out.extend_from_slice(&u32::try_from(fix.world_spaces.len()).unwrap().to_le_bytes());
    for id in fix.world_spaces {
        out.extend_from_slice(&id.to_le_bytes());
    }
    out.extend_from_slice(fix.end_trailer);
    out
}

fn full_round_trip_fixture() -> (Vec<u8>, Vec<u32>, Vec<u32>) {
    // Index 0 is unused sentinel so every valid iref index is non-zero (iref == 0 means Null).
    let form_ids = vec![
        0x0000_0000,       // 0: unused sentinel
        PLAYER_BASE_FORM_ID, // 1: player NPC_
        PLAYER_REF_FORM_ID,  // 2: player ACHR
        0x0000_0037,       // 3: GameYear GLOB
        0x0002_466E,       // 4: CharacterGen QUST
        0x0000_000F,       // 5: Gold001 MISC
        0x0300_1234,       // 6: community mod sword from MyCustomMod.esp (index 3)
        0x0000_0135,       // 7: Flare SPEL
        0x0002_228F,       // 8: FightersGuild FACT
        0x0000_5A1B,       // 9: player CELL
        0x0001_8888,       // 10: container REFR
        0x0000_000C,       // 11: RepairHammer MISC
    ];
    let world_spaces = vec![0x0000_003C, 0x0000_9F18];

    // 1) GLOB override for raw FormID 0x0000_0037
    let glob_rec = RawChangeRecord {
        form_id: 0x0000_0037,
        raw_type: EssFormType::Glob.raw(),
        flags: CHANGE_GLOB_VALUE,
        version: 1,
        data: 434.0f32.to_le_bytes().to_vec(),
    };

    // 2) QUST record for index 4 (CharacterGen) in UESP v125 wire order:
    //    FormFlags (bit 0) -> QuestFlags (bit 2, 1B) -> QuestStages (bit 28) -> QuestScript (bit 27).
    let mut qust_data = Vec::new();
    qust_data.extend_from_slice(&0x10u32.to_le_bytes()); // CHANGE_FORM_FLAGS
    qust_data.push(0x03); // quest flags (1 byte)
    qust_data.push(3); // stageNum = 3
    for st in [10u8, 40, 88] {
        qust_data.push(st); // stageIndex
        qust_data.push(0x01); // stageFlag = done
        qust_data.push(0); // stageEntryNum = 0
    }
    qust_data.extend_from_slice(&2u16.to_le_bytes()); // script dataNum = 2
    qust_data.push(0); // pad
    for val in [1.0f64, 42.5] {
        qust_data.extend_from_slice(&0u32.to_le_bytes());
        qust_data.extend_from_slice(&val.to_le_bytes());
    }
    let qust_rec = RawChangeRecord {
        form_id: 0x0002_466E,
        raw_type: EssFormType::Qust.raw(),
        flags: CHANGE_FORM_FLAGS
            | CHANGE_QUST_FLAGS
            | CHANGE_QUST_STAGES
            | CHANGE_QUST_SCRIPT_VARS,
        version: 125,
        data: qust_data,
    };

    // 3) Player NPC_ record (0x0000_0007) in UESP v125 wire order:
    //    Attributes (bit 3, 8B) -> BaseData ACBS (bit 4, 16B) -> Factions (bit 6) ->
    //    SpellList (bit 5) -> BaseHealth (bit 2, 4B u32) -> FullName (bit 7) -> Skills (bit 9, 21B).
    let attrs: [u8; 8] = [55, 60, 48, 52, 50, 65, 42, 51];
    let skills: [u8; 21] = [
        28, 35, 52, 44, 30, 18, 49, 25, 31, 14, 46, 22, 19, 39, 27, 21, 33, 24, 17, 29, 16,
    ];
    let mut npc_data = Vec::new();
    npc_data.extend_from_slice(&attrs);
    // 16-byte TES4 ACBS: flags(u32), baseMagicka(u16), baseFatigue(u16), barterGold(u16), level(i16), calcMin(u16), calcMax(u16)
    npc_data.extend_from_slice(&0u32.to_le_bytes());
    npc_data.extend_from_slice(&95u16.to_le_bytes()); // baseMagicka
    npc_data.extend_from_slice(&210u16.to_le_bytes()); // baseFatigue
    npc_data.extend_from_slice(&0u16.to_le_bytes()); // barterGold
    npc_data.extend_from_slice(&14i16.to_le_bytes()); // level = 14
    npc_data.extend_from_slice(&1u16.to_le_bytes()); // calcMin
    npc_data.extend_from_slice(&0u16.to_le_bytes()); // calcMax
    npc_data.extend_from_slice(&2u16.to_le_bytes()); // faction count
    npc_data.extend_from_slice(&8u32.to_le_bytes()); // FightersGuild (index 8)
    npc_data.push(2u8); // rank 2
    npc_data.extend_from_slice(&0xFF00_0042u32.to_le_bytes()); // dynamic faction
    npc_data.push((-1i8).to_le_bytes()[0]);
    npc_data.extend_from_slice(&1u16.to_le_bytes()); // spell count
    npc_data.extend_from_slice(&7u32.to_le_bytes()); // Flare (index 7)
    npc_data.extend_from_slice(&180u32.to_le_bytes()); // baseHealth (u32)
    push_bstring(&mut npc_data, b"Hero of Kvatch", true); // fullname
    npc_data.extend_from_slice(&skills);
    let npc_rec = RawChangeRecord {
        form_id: PLAYER_BASE_FORM_ID,
        raw_type: EssFormType::Npc.raw(),
        flags: CHANGE_ACTOR_BASE_DATA
            | CHANGE_ACTOR_BASE_ATTRIBUTES
            | CHANGE_ACTOR_BASE_SKILL
            | CHANGE_ACTOR_BASE_SPELLLIST
            | CHANGE_ACTOR_BASE_FACTION
            | CHANGE_ACTOR_BASE_FULLNAME
            | CHANGE_ACTOR_BASE_HEALTH,
        version: 125,
        data: npc_data,
    };

    // 4) Player ACHR record (0x0000_0014) in UESP v125 wire order: Moved (bit 2) -> Inventory (bit 27).
    let mut achr_data = Vec::new();
    achr_data.extend_from_slice(&9u32.to_le_bytes()); // cell iref -> 0x0000_5A1B
    for v in [100.0f32, -250.5, 64.25] {
        achr_data.extend_from_slice(&v.to_le_bytes());
    }
    for v in [0.1f32, 0.0, std::f32::consts::FRAC_PI_2] {
        achr_data.extend_from_slice(&v.to_le_bytes());
    }
    achr_data.extend_from_slice(&2u16.to_le_bytes()); // inventory count
    achr_data.extend_from_slice(&5u32.to_le_bytes()); // Gold001
    achr_data.extend_from_slice(&500i32.to_le_bytes());
    achr_data.extend_from_slice(&6u32.to_le_bytes()); // MyCustomMod sword
    achr_data.extend_from_slice(&1i32.to_le_bytes());
    let achr_rec = RawChangeRecord {
        form_id: PLAYER_REF_FORM_ID,
        raw_type: EssFormType::Achr.raw(),
        flags: CHANGE_REFR_MOVE | CHANGE_REFR_INVENTORY,
        version: 125,
        data: achr_data,
    };

    // 5) Non-player container REFR (0x0001_8888) in UESP v125 wire order:
    //    Moved (bit 2) -> Inventory (bit 27) -> Properties (0x31 ExtraLock, bit 6) -> Scale (bit 4, last 4B);
    //    Enabled/Disabled (bit 30) is 0 bytes!
    let mut refr_data = Vec::new();
    refr_data.extend_from_slice(&9u32.to_le_bytes()); // cell iref
    for v in [10.0f32, 20.0, 30.0] {
        refr_data.extend_from_slice(&v.to_le_bytes());
    }
    for v in [0.0f32, 0.0, 1.0] {
        refr_data.extend_from_slice(&v.to_le_bytes());
    }
    refr_data.extend_from_slice(&1u16.to_le_bytes()); // inventory count
    refr_data.extend_from_slice(&11u32.to_le_bytes()); // RepairHammer
    refr_data.extend_from_slice(&4i32.to_le_bytes());
    // Properties section: propCount = 1, property 0x31 (ExtraLock: u8 lock + u32 key + u8 flags)
    refr_data.extend_from_slice(&1u16.to_le_bytes());
    refr_data.push(0x31);
    refr_data.push(75); // lock_level
    refr_data.extend_from_slice(&0u32.to_le_bytes()); // key_iref
    refr_data.push(0); // lock_flags
    refr_data.extend_from_slice(&1.25f32.to_le_bytes()); // scale at end of record
    let refr_rec = RawChangeRecord {
        form_id: 0x0001_8888,
        raw_type: EssFormType::Refr.raw(),
        flags: CHANGE_REFR_MOVE
            | CHANGE_REFR_SCALE
            | CHANGE_REFR_INVENTORY
            | CHANGE_REFR_LOCK
            | CHANGE_REFR_ENABLED,
        version: 125,
        data: refr_data,
    };

    let plugins = [
        "Oblivion.esm",
        "Knights.esp",
        "DLCShiveringIsles.esp",
        "MyCustomMod.esp",
    ];
    let bytes = build_ess(&EssFixture {
        pc_name: b"Prisoner",
        pc_level: 1,
        pc_location: b"Imperial City",
        plugins: &plugins,
        world_id: 0x0000_003C,
        world_x: 2,
        world_y: -3,
        cell_id: 0x0000_5A1B,
        pc_pos: [1.0, 2.0, 3.0],
        globals: &[EssGlobal {
            iref: 3,
            value: 433.0,
        }],
        records: vec![glob_rec, qust_rec, npc_rec, achr_rec, refr_rec],
        mid_trailer: &[],
        form_ids: &form_ids,
        world_spaces: &world_spaces,
        end_trailer: &[],
    });
    (bytes, form_ids, world_spaces)
}

#[test]
fn round_trips_full_synthetic_ess_and_playable_json() {
    let (bytes, form_ids, world_spaces) = full_round_trip_fixture();
    let installed = [
        "Oblivion.esm",
        "Knights.esp",
        "DLCShiveringIsles.esp",
        "MyCustomMod.esp",
    ];

    // Backward compatibility with existing header/summary entry points.
    let hdr = parse_ess_header(&bytes).unwrap();
    let sum = parse_ess_summary(&bytes).unwrap();
    assert_eq!(hdr.plugins, installed);
    assert_eq!(sum.change_records_count, 5);
    assert_eq!(sum.form_ids_count, Some(form_ids.len() as u32));
    assert_eq!(sum.world_spaces_count, Some(world_spaces.len() as u32));

    let loaded = parse_ess_save(&bytes, Some("Save001.ess"), &installed).unwrap();
    assert_eq!(loaded.save_kind, SaveKind::Manual);
    assert_eq!(loaded.form_ids, form_ids);
    assert_eq!(loaded.world_spaces, world_spaces);
    assert_eq!(loaded.change_records.len(), 5);
    assert!(loaded.missing_plugins.is_empty());
    assert!(
        loaded.warnings.is_empty(),
        "expected zero warnings on clean fixture, got: {:?}",
        loaded.warnings
    );

    // Globals: GLOB change record overrode header global 433.0 -> 434.0.
    assert_eq!(loaded.globals.len(), 1);
    assert_eq!(loaded.globals[0].form_id, 0x0000_0037);
    assert_eq!(loaded.globals[0].value, 434.0);

    // Quest state.
    assert_eq!(loaded.quests.len(), 1);
    let q = &loaded.quests[0];
    assert_eq!(q.form_id, 0x0002_466E);
    assert_eq!(q.flags, 0x03);
    assert_eq!(q.current_stage, 88);
    assert_eq!(q.completed_stages, vec![10, 40, 88]);
    assert_eq!(q.script_vars, vec![(0, 1.0), (1, 42.5)]);

    // Player aggregated from NPC_ + ACHR (and NOT duplicated in ref_changes).
    let p = &loaded.player;
    assert_eq!(p.form_id, PLAYER_REF_FORM_ID);
    assert_eq!(p.name, "Hero of Kvatch");
    assert_eq!(p.level, 14);
    assert_eq!(p.cell_form_id, Some(0x0000_5A1B));
    assert_eq!(p.world_form_id, Some(0x0000_003C));
    assert_eq!(p.position, [100.0, -250.5, 64.25]);
    assert!((p.rotation[2] - std::f32::consts::FRAC_PI_2).abs() < 1e-5);
    assert_eq!(p.attributes, Some([55, 60, 48, 52, 50, 65, 42, 51]));
    assert_eq!(
        p.skills,
        Some([
            28, 35, 52, 44, 30, 18, 49, 25, 31, 14, 46, 22, 19, 39, 27, 21, 33, 24, 17, 29, 16,
        ])
    );
    assert_eq!(p.health, Some(180.0));
    assert_eq!(p.magicka, Some(95.0));
    assert_eq!(p.fatigue, Some(210.0));
    assert_eq!(p.known_spells, vec![0x0000_0135]);
    assert_eq!(p.inventory.len(), 2);
    assert_eq!(p.inventory[0].item_form_id, 0x0000_000F);
    assert_eq!(p.inventory[0].count, 500);
    assert_eq!(p.inventory[1].item_form_id, 0x0300_1234);
    assert_eq!(p.factions, vec![(0x0002_228F, 2), (0xFF00_0042, -1)]);

    // Non-player REFR change.
    assert_eq!(loaded.ref_changes.len(), 1);
    let rc = &loaded.ref_changes[0];
    assert_eq!(rc.form_id, 0x0001_8888);
    assert_eq!(rc.cell_form_id, Some(0x0000_5A1B));
    assert_eq!(rc.position, Some([10.0, 20.0, 30.0]));
    assert_eq!(rc.scale, Some(1.25));
    assert_eq!(rc.lock_level, Some(75));
    assert_eq!(rc.enabled, Some(true));
    assert_eq!(rc.inventory.len(), 1);
    assert_eq!(rc.inventory[0].item_form_id, 0x0000_000C);
    assert_eq!(rc.inventory[0].count, 4);

    // SaveHeader bridge + playable JSON export.
    let save_hdr = loaded.to_save_header();
    assert_eq!(save_hdr.game_kind, SaveGameKind::Oblivion);
    assert_eq!(save_hdr.kind, SaveKind::Manual);
    assert_eq!(save_hdr.player_name, "Hero of Kvatch");
    assert_eq!(save_hdr.level, 14);
    assert!((save_hdr.place.heading_deg - 90.0).abs() < 1e-3);

    let json = loaded.to_playable_json();
    assert_eq!(json["format"], ESS_IMPORT_FORMAT);
    assert_eq!(json["player"]["name"], "Hero of Kvatch");
    assert_eq!(json["quests"][0]["current_stage"], 88);
    assert_eq!(json["globals"][0]["value"], 434.0);
    assert_eq!(json["ref_changes"][0]["lock_level"], 75);
}

#[test]
fn detects_quicksave_autosave_and_loads_from_disk() {
    assert_eq!(detect_ess_save_kind("quicksave.ess"), SaveKind::Quick);
    assert_eq!(detect_ess_save_kind("QUICKSAVE.ESS"), SaveKind::Quick);
    assert_eq!(detect_ess_save_kind("saves/Quicksave.ess"), SaveKind::Quick);
    assert_eq!(detect_ess_save_kind("autosave.ess"), SaveKind::Auto);
    assert_eq!(detect_ess_save_kind("AutoSave.ESS"), SaveKind::Auto);
    assert_eq!(detect_ess_save_kind("my_quicksave.ess"), SaveKind::Manual);
    assert_eq!(detect_ess_save_kind("quicksave.ess.bak"), SaveKind::Manual);
    assert_eq!(detect_ess_save_kind("quicksave.txt"), SaveKind::Manual);

    let (bytes, _, _) = full_round_trip_fixture();
    let dir = temp_dir("disk-kinds");
    let installed = [
        "oblivion.esm",
        "KNIGHTS.ESP",
        "dlcshiveringisles.esp",
        "mycustommod.esp",
    ];

    let quick_path = dir.join("quicksave.ess");
    let auto_path = dir.join("AutoSave.ESS");
    let manual_path = dir.join("Save_042.ess");
    fs::write(&quick_path, &bytes).unwrap();
    fs::write(&auto_path, &bytes).unwrap();
    fs::write(&manual_path, &bytes).unwrap();

    assert_eq!(load_ess(&quick_path, &installed).unwrap().save_kind, SaveKind::Quick);
    assert_eq!(load_ess(&auto_path, &installed).unwrap().save_kind, SaveKind::Auto);
    assert_eq!(load_ess(&manual_path, &installed).unwrap().save_kind, SaveKind::Manual);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn handles_missing_community_plugin_and_load_order_shift_gracefully() {
    let (bytes, _, _) = full_round_trip_fixture();
    // MyCustomMod.esp removed; DLCShiveringIsles.esp and Knights.esp swapped.
    let installed = ["oblivion.esm", "DLCShiveringIsles.esp", "knights.esp"];

    let loaded = parse_ess_save(&bytes, Some("modded.ess"), &installed).unwrap();
    assert_eq!(loaded.missing_plugins, vec!["MyCustomMod.esp"]);

    let compat = loaded.check_plugin_compatibility(&installed);
    assert!(compat
        .iter()
        .any(|w| w.code == EssWarningCode::MissingPlugin && w.detail.contains("MyCustomMod.esp")));
    assert_eq!(
        compat
            .iter()
            .filter(|w| w.code == EssWarningCode::CommunityLoadOrderShift)
            .count(),
        2
    );

    // FormID load-order remapping helper.
    let save_plugins: Vec<String> = vec![
        "Oblivion.esm".into(),
        "Knights.esp".into(),
        "DLCShiveringIsles.esp".into(),
        "MyCustomMod.esp".into(),
    ];
    assert_eq!(
        remap_form_id_for_load_order(0x0000_0014, &save_plugins, &installed),
        (Some(0x0000_0014), false)
    );
    assert_eq!(
        remap_form_id_for_load_order(0x0100_0CE7, &save_plugins, &installed),
        (Some(0x0200_0CE7), true)
    );
    assert_eq!(
        remap_form_id_for_load_order(0x0300_1234, &save_plugins, &installed),
        (None, false)
    );
    assert_eq!(
        remap_form_id_for_load_order(0xFF00_9999, &save_plugins, &installed),
        (Some(0xFF00_9999), false)
    );
}

#[test]
fn enabled_disabled_flag_keeps_u16_data_size() {
    let bytes = build_ess(&EssFixture {
        pc_name: b"FlagTest",
        pc_level: 3,
        pc_location: b"Bruma",
        plugins: &["Oblivion.esm"],
        world_id: 0x0000_003C,
        world_x: 0,
        world_y: 0,
        cell_id: 0x0000_1000,
        pc_pos: [0.0; 3],
        globals: &[],
        records: vec![RawChangeRecord {
            form_id: 0x0000_0038,
            raw_type: EssFormType::Glob.raw(),
            flags: CHANGE_RECORD_EXTENDED_SIZE_FLAG | CHANGE_GLOB_VALUE,
            version: 125,
            data: 99.5f32.to_le_bytes().to_vec(),
        }],
        mid_trailer: &[],
        form_ids: &[0, 0x0000_0038],
        world_spaces: &[0x0000_003C],
        end_trailer: &[],
    });

    let loaded = parse_ess_save(&bytes, Some("flag.ess"), &["Oblivion.esm"]).unwrap();
    assert_eq!(loaded.change_records.len(), 1);
    assert_eq!(loaded.change_records[0].data.len(), 4);
    assert_eq!(loaded.globals.len(), 1);
    assert_eq!(loaded.globals[0].form_id, 0x0000_0038);
    assert_eq!(loaded.globals[0].value, 99.5);
}

#[test]
fn iref_resolution_and_form_type_round_trip() {
    let table = [0x0000_0000, 0x0000_0014, 0x0100_0CE7];
    assert_eq!(resolve_iref(0, &table), None);
    assert_eq!(resolve_iref(0xFF00_1234, &table), Some(0xFF00_1234));
    assert_eq!(resolve_iref(1, &table), Some(0x0000_0014));
    assert_eq!(resolve_iref(2, &table), Some(0x0100_0CE7));
    assert_eq!(resolve_iref(99, &table), None);

    assert_eq!(classify_iref(0, &table), EssRefKind::Null);
    assert_eq!(
        classify_iref(0xFF00_1234, &table),
        EssRefKind::Dynamic(0xFF00_1234)
    );
    assert_eq!(
        classify_iref(1, &table),
        EssRefKind::TableIndex {
            index: 1,
            resolved: Some(0x0000_0014),
        }
    );
    assert_eq!(
        classify_iref(99, &table),
        EssRefKind::TableIndex {
            index: 99,
            resolved: None,
        }
    );
    assert_eq!(
        classify_iref(0x0200_5555, &table),
        EssRefKind::Raw(0x0200_5555)
    );

    assert_eq!(resolve_iref_tolerant(0, &table), (None, false));
    assert_eq!(resolve_iref_tolerant(2, &table), (Some(0x0100_0CE7), false));
    assert_eq!(resolve_iref_tolerant(99, &table), (None, true));
    assert_eq!(
        resolve_iref_tolerant(0x0200_5555, &table),
        (Some(0x0200_5555), true)
    );

    let variants = [
        EssFormType::Glob,
        EssFormType::Clas,
        EssFormType::Fact,
        EssFormType::Acti,
        EssFormType::Armo,
        EssFormType::Book,
        EssFormType::Clot,
        EssFormType::Cont,
        EssFormType::Door,
        EssFormType::Ingr,
        EssFormType::Ligh,
        EssFormType::Misc,
        EssFormType::Stat,
        EssFormType::Weap,
        EssFormType::Ammo,
        EssFormType::Npc,
        EssFormType::Crea,
        EssFormType::Slgm,
        EssFormType::Keym,
        EssFormType::Alch,
        EssFormType::Cell,
        EssFormType::Wrld,
        EssFormType::Refr,
        EssFormType::Achr,
        EssFormType::Acre,
        EssFormType::Info,
        EssFormType::Qust,
        EssFormType::Pack,
        EssFormType::Csty,
        EssFormType::Unknown(250),
    ];
    for ft in variants {
        assert_eq!(EssFormType::from_raw(ft.raw()), ft);
        assert_eq!(ft.tag().len(), 4);
    }
}

#[test]
fn resilient_warnings_for_unknown_type_truncated_payloads_and_trailers() {
    let bytes = build_ess(&EssFixture {
        pc_name: b"WarnTest",
        pc_level: 1,
        pc_location: b"Anvil",
        plugins: &["Oblivion.esm"],
        world_id: 0,
        world_x: 0,
        world_y: 0,
        cell_id: 0x0000_2000,
        pc_pos: [0.0; 3],
        globals: &[],
        records: vec![
            // Truncated GLOB value (2 bytes instead of 4).
            RawChangeRecord {
                form_id: 1,
                raw_type: EssFormType::Glob.raw(),
                flags: CHANGE_GLOB_VALUE,
                version: 1,
                data: vec![0xAA, 0xBB],
            },
            // Truncated QUST payload.
            RawChangeRecord {
                form_id: 2,
                raw_type: EssFormType::Qust.raw(),
                flags: CHANGE_QUST_FLAGS | CHANGE_QUST_STAGES,
                version: 1,
                data: vec![0x01],
            },
            // Unknown form type.
            RawChangeRecord {
                form_id: 3,
                raw_type: 251,
                flags: 0,
                version: 1,
                data: vec![1, 2, 3],
            },
        ],
        // Mid-trailer: valid 0-byte tempEffects (u32 0) + 2 extra unparsed bytes.
        mid_trailer: &[0x00, 0x00, 0x00, 0x00, 0xCA, 0xFE],
        form_ids: &[0, 0x0000_0037, 0x0002_466E, 0x0009_9999],
        world_spaces: &[],
        end_trailer: &[0xCA, 0xFE],
    });

    let loaded = parse_ess_save(&bytes, Some("warn.ess"), &["Oblivion.esm"]).unwrap();
    assert_eq!(loaded.change_records.len(), 3);
    assert!(loaded
        .warnings
        .iter()
        .any(|w| w.code == EssWarningCode::SkippedChangeRecordPayload));
    assert!(loaded
        .warnings
        .iter()
        .any(|w| w.code == EssWarningCode::UnknownFormType));
    assert_eq!(
        loaded
            .warnings
            .iter()
            .filter(|w| w.code == EssWarningCode::UnparsedTrailer)
            .count(),
        2
    );
}

#[test]
fn rejects_truncated_and_adversarial_ess_without_panicking() {
    let (valid, _, _) = full_round_trip_fixture();

    // Every prefix truncation must return Err cleanly.
    for cut in 0..valid.len() {
        assert!(
            parse_ess_save(&valid[..cut], None, &[]).is_err(),
            "cut={cut} unexpectedly succeeded"
        );
    }

    assert!(matches!(
        parse_ess_save(b"FO3SAVEGAME\0\0\0", None, &[]),
        Err(EssError::BadMagic)
    ));

    // Zero form_ids_offset is accepted without panicking (header + 42-byte body + 24-byte empty post-globals).
    let mut no_fi = build_ess(&EssFixture {
        pc_name: b"Minimal",
        pc_level: 1,
        pc_location: b"Cell",
        plugins: &["Oblivion.esm"],
        world_id: 0,
        world_x: 0,
        world_y: 0,
        cell_id: 0,
        pc_pos: [0.0; 3],
        globals: &[],
        records: vec![],
        mid_trailer: &[],
        form_ids: &[],
        world_spaces: &[],
        end_trailer: &[],
    });
    let fi_off_pos = parse_ess_header(&no_fi).unwrap().body_offset;
    no_fi[fi_off_pos..fi_off_pos + 4].copy_from_slice(&0u32.to_le_bytes());
    let truncated_no_fi = &no_fi[..fi_off_pos + 42 + 24];
    let min_loaded = parse_ess_save(truncated_no_fi, None, &["Oblivion.esm"]).unwrap();
    assert!(min_loaded.form_ids.is_empty());
    assert!(min_loaded.world_spaces.is_empty());

    // Adversarial change_records_count exceeding MAX_CHANGE_RECORDS.
    let valid_body_pos = parse_ess_header(&valid).unwrap().body_offset;
    let mut huge_recs = valid.clone();
    huge_recs[valid_body_pos + 4..valid_body_pos + 8]
        .copy_from_slice(&((MAX_CHANGE_RECORDS as u32) + 1).to_le_bytes());
    assert!(matches!(
        parse_ess_save(&huge_recs, None, &[]),
        Err(EssError::CountExceedsCap { .. })
    ));

    // Record data_size extending past form_ids_offset must fail cleanly.
    let mut overrun_rec = build_ess(&EssFixture {
        pc_name: b"BadRec",
        pc_level: 1,
        pc_location: b"Cell",
        plugins: &["Oblivion.esm"],
        world_id: 0,
        world_x: 0,
        world_y: 0,
        cell_id: 0,
        pc_pos: [0.0; 3],
        globals: &[],
        records: vec![RawChangeRecord {
            form_id: 0x0000_0037,
            raw_type: EssFormType::Glob.raw(),
            flags: 0,
            version: 125,
            data: vec![0; 4],
        }],
        mid_trailer: &[],
        form_ids: &[0, 0x0000_0037],
        world_spaces: &[],
        end_trailer: &[],
    });
    let hdr_end = parse_ess_header(&overrun_rec).unwrap().body_offset;
    let rec_size_pos = hdr_end + 42 + 24 + 4 + 1 + 4 + 1;
    overrun_rec[rec_size_pos..rec_size_pos + 2].copy_from_slice(&500u16.to_le_bytes());
    assert!(matches!(
        parse_ess_save(&overrun_rec, None, &[]),
        Err(EssError::Truncated { .. })
    ));

    // Huge form_ids_count and world_spaces_count must fail cleanly.
    let sum = parse_ess_summary(&valid).unwrap();
    let mut huge_fi = valid.clone();
    let fi_pos = sum.form_ids_offset as usize;
    huge_fi[fi_pos..fi_pos + 4].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(parse_ess_save(&huge_fi, None, &[]).is_err());

    let mut huge_ws = valid.clone();
    let ws_pos = sum.world_spaces_offset.unwrap() as usize;
    huge_ws[ws_pos..ws_pos + 4].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(parse_ess_save(&huge_ws, None, &[]).is_err());
}
