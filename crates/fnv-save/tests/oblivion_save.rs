//! Wave 1.6 tests: Oblivion native save/load round-trip (`SaveGameKind`),
//! FNV backwards compatibility, and TES4 `.ess` header/summary parser.

use fnv_save::ess::{
    parse_ess_header, parse_ess_summary, read_ess_header, read_ess_summary, EssError, EssGlobal,
    EssSystemTime, ESS_MAGIC, MAX_SCREENSHOT_DIM,
};
use fnv_save::{
    decode, encode, read_body, read_header, remap_json, write, EngineSnapshot, PluginEntry,
    PluginRemap, RemappableSaveBody, SaveBody, SaveGameKind, SaveHeader, SaveKind, BODY_FORMAT,
    ENGINE_FORMAT, HEADER_FORMAT,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::fs;
use std::path::{Path, PathBuf};

/// Mirrors `fnv_game::oblivion_rpg::OblivionCharacterState` (without introducing a
/// dev-dependency cycle from `fnv-save` onto `fnv-game`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct TestOblivionCharacterState {
    level: u32,
    attributes: [u8; 8],
    skills: [u8; 21],
    skill_xp: [f32; 21],
    specialization: String,
    major_skills: [String; 7],
    favored_attributes: [String; 2],
    #[serde(skip_serializing_if = "Option::is_none", default)]
    birthsign: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    class: Option<String>,
    health: f32,
    max_health: f32,
    magicka: f32,
    magicka_bonus: f32,
    fatigue: f32,
    major_skill_ups_since_level: u32,
    level_attr_skill_ups: [u8; 8],
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    known_spells: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct TestQuestState {
    form_id: String,
    stage: u16,
    active: bool,
    completed: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct TestOblivionGameSnapshot {
    oblivion: TestOblivionCharacterState,
    quests: Vec<TestQuestState>,
}

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("nvf-obl-save-{label}-{}", std::process::id()));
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

struct SyntheticEssOptions<'a> {
    major_version: u8,
    minor_version: u8,
    exe_time: EssSystemTime,
    header_version: u32,
    save_num: u32,
    pc_name_cp1252: &'a [u8],
    pc_level: u16,
    pc_location_cp1252: &'a [u8],
    game_days: f32,
    game_ticks: u32,
    game_time: EssSystemTime,
    screenshot_w: u32,
    screenshot_h: u32,
    screenshot_rgb: &'a [u8],
    extra_header_pad: &'a [u8],
    plugins: &'a [&'a [u8]],
    change_records_count: u32,
    next_object_id: u32,
    world_id: u32,
    world_x: i32,
    world_y: i32,
    pc_location_cell: u32,
    pc_pos: [f32; 3],
    globals: &'a [EssGlobal],
    body_filler: &'a [u8],
    form_ids: &'a [u32],
    world_spaces: &'a [u32],
}

fn build_synthetic_ess(opt: &SyntheticEssOptions<'_>) -> (Vec<u8>, usize, usize) {
    let mut out = Vec::new();
    out.extend_from_slice(ESS_MAGIC);
    out.push(opt.major_version);
    out.push(opt.minor_version);
    out.extend_from_slice(&opt.exe_time.to_le_bytes());

    out.extend_from_slice(&opt.header_version.to_le_bytes());
    let header_size_pos = out.len();
    out.extend_from_slice(&0u32.to_le_bytes()); // patched below
    let save_header_start = out.len();

    out.extend_from_slice(&opt.save_num.to_le_bytes());
    push_bstring(&mut out, opt.pc_name_cp1252, true);
    out.extend_from_slice(&opt.pc_level.to_le_bytes());
    push_bstring(&mut out, opt.pc_location_cp1252, true);
    out.extend_from_slice(&opt.game_days.to_le_bytes());
    out.extend_from_slice(&opt.game_ticks.to_le_bytes());
    out.extend_from_slice(&opt.game_time.to_le_bytes());

    let ss_size = u32::try_from(8 + opt.screenshot_rgb.len()).unwrap();
    out.extend_from_slice(&ss_size.to_le_bytes());
    out.extend_from_slice(&opt.screenshot_w.to_le_bytes());
    out.extend_from_slice(&opt.screenshot_h.to_le_bytes());
    out.extend_from_slice(opt.screenshot_rgb);
    out.extend_from_slice(opt.extra_header_pad);

    let save_header_size = u32::try_from(out.len() - save_header_start).unwrap();
    out[header_size_pos..header_size_pos + 4].copy_from_slice(&save_header_size.to_le_bytes());

    out.push(u8::try_from(opt.plugins.len()).unwrap());
    for plugin in opt.plugins {
        push_bstring(&mut out, plugin, false);
    }

    let form_ids_offset_pos = out.len();
    out.extend_from_slice(&0u32.to_le_bytes()); // patched below
    out.extend_from_slice(&opt.change_records_count.to_le_bytes());
    out.extend_from_slice(&opt.next_object_id.to_le_bytes());
    out.extend_from_slice(&opt.world_id.to_le_bytes());
    out.extend_from_slice(&opt.world_x.to_le_bytes());
    out.extend_from_slice(&opt.world_y.to_le_bytes());
    out.extend_from_slice(&opt.pc_location_cell.to_le_bytes());
    for v in opt.pc_pos {
        out.extend_from_slice(&v.to_le_bytes());
    }

    out.extend_from_slice(&u16::try_from(opt.globals.len()).unwrap().to_le_bytes());
    for g in opt.globals {
        out.extend_from_slice(&g.iref.to_le_bytes());
        out.extend_from_slice(&g.value.to_le_bytes());
    }

    out.extend_from_slice(opt.body_filler);

    let form_ids_offset = out.len();
    out[form_ids_offset_pos..form_ids_offset_pos + 4]
        .copy_from_slice(&u32::try_from(form_ids_offset).unwrap().to_le_bytes());
    out.extend_from_slice(&u32::try_from(opt.form_ids.len()).unwrap().to_le_bytes());
    for id in opt.form_ids {
        out.extend_from_slice(&id.to_le_bytes());
    }

    let world_spaces_offset = out.len();
    out.extend_from_slice(&u32::try_from(opt.world_spaces.len()).unwrap().to_le_bytes());
    for id in opt.world_spaces {
        out.extend_from_slice(&id.to_le_bytes());
    }

    (out, form_ids_offset, world_spaces_offset)
}

fn sample_ess_time(year: u16, month: u16, day: u16, hour: u16, minute: u16, second: u16) -> EssSystemTime {
    EssSystemTime {
        year,
        month,
        day_of_week: 3,
        day,
        hour,
        minute,
        second,
        milliseconds: 250,
    }
}

#[test]
fn native_oblivion_save_round_trips_full_character_and_quest_state() {
    let dir = temp_dir("roundtrip");
    let path = dir.join("0001_HeroOfKvatch.nvfsave");

    let mut skill_xp = [0.0f32; 21];
    for (i, slot) in skill_xp.iter_mut().enumerate() {
        *slot = (i as f32) * 1.25;
    }
    let game = TestOblivionGameSnapshot {
        oblivion: TestOblivionCharacterState {
            level: 7,
            attributes: [55, 60, 48, 52, 50, 65, 42, 51],
            skills: [
                28, 35, 52, 44, 30, 18, 49, 25, 31, 14, 46, 22, 19, 39, 27, 21, 33, 24, 17, 29,
                16,
            ],
            skill_xp,
            specialization: "Combat".into(),
            major_skills: [
                "Blade".into(),
                "Block".into(),
                "Armorer".into(),
                "HeavyArmor".into(),
                "Athletics".into(),
                "Destruction".into(),
                "Restoration".into(),
            ],
            favored_attributes: ["Strength".into(), "Endurance".into()],
            birthsign: Some("0x00022A6A".into()), // The Warrior
            class: Some("0x0002378B".into()),     // Battlemage
            health: 155.5,
            max_health: 169.0,
            magicka: 92.0,
            magicka_bonus: 20.0,
            fatigue: 198.25,
            major_skill_ups_since_level: 10,
            level_attr_skill_ups: [7, 3, 2, 1, 5, 10, 0, 0],
            known_spells: vec!["0x00000135".into(), "0x00000136".into(), "0x01001234".into()],
        },
        quests: vec![TestQuestState {
            form_id: "0x0002466E".into(), // CharacterGen
            stage: 80,
            active: true,
            completed: false,
        }],
    };

    let mut header = SaveHeader::new(SaveKind::Manual).with_game_kind(SaveGameKind::Oblivion);
    header.player_name = "Hero of Kvatch".into();
    header.level = 7;
    header.location = "Imperial Prison".into();
    header.plugins = vec![
        PluginEntry { name: "Oblivion.esm".into(), size: 277_504_985 },
        PluginEntry { name: "DLCShiveringIsles.esp".into(), size: 12_345 },
    ];
    let body = SaveBody::new(game.clone(), EngineSnapshot::new()).with_game_kind(SaveGameKind::Oblivion);

    let header_json = serde_json::to_string(&header).unwrap();
    assert!(header_json.contains(r#""game_kind":"oblivion""#), "{header_json}");
    let body_bytes = serde_json::to_vec(&body).unwrap();
    let body_str = std::str::from_utf8(&body_bytes).unwrap();
    assert!(body_str.contains(r#""game_kind":"oblivion""#), "{body_str}");

    write(&path, &header, b"PNG", &body_bytes, false).unwrap();

    let head_only = read_header(&path).unwrap();
    assert_eq!(head_only.header.game_kind, SaveGameKind::Oblivion);
    assert!(head_only.header.game_kind.is_oblivion());
    assert_eq!(head_only.header.player_name, "Hero of Kvatch");
    assert_eq!(head_only.header.level, 7);
    assert_eq!(head_only.header.format, HEADER_FORMAT);

    let (read_hdr, shot, decoded_body): (SaveHeader, Vec<u8>, SaveBody<TestOblivionGameSnapshot>) =
        read_body(&path).unwrap();
    assert_eq!(read_hdr.game_kind, SaveGameKind::Oblivion);
    assert_eq!(shot, b"PNG");
    assert_eq!(decoded_body.format, BODY_FORMAT);
    assert_eq!(decoded_body.game_kind, SaveGameKind::Oblivion);
    assert_eq!(decoded_body.engine.format, ENGINE_FORMAT);
    assert_eq!(decoded_body.game, game);

    let remappable: RemappableSaveBody = serde_json::from_slice(&body_bytes).unwrap();
    assert_eq!(remappable.game_kind, SaveGameKind::Oblivion);

    let mut val = serde_json::to_value(&game).unwrap();
    let old_plugins = vec![
        PluginEntry { name: "Oblivion.esm".into(), size: 0 },
        PluginEntry { name: "CustomSpells.esp".into(), size: 0 },
    ];
    let new_plugins = vec![
        PluginEntry { name: "Oblivion.esm".into(), size: 0 },
        PluginEntry { name: "Knights.esp".into(), size: 0 },
        PluginEntry { name: "CustomSpells.esp".into(), size: 0 },
    ];
    let report = remap_json(&mut val, &PluginRemap::new(&old_plugins, &new_plugins));
    assert_eq!(report.moved, 1);
    assert_eq!(val["oblivion"]["known_spells"][2], json!("0x02001234"));
    assert_eq!(val["oblivion"]["birthsign"], json!("0x00022A6A"));
    assert_eq!(val["oblivion"]["class"], json!("0x0002378B"));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn fnv_saves_omit_game_kind_and_legacy_saves_default_to_fnv() {
    let header = SaveHeader::new(SaveKind::Manual);
    assert_eq!(header.game_kind, SaveGameKind::Fnv);
    assert!(header.game_kind.is_fnv());
    assert!(!header.game_kind.is_oblivion());

    let header_json = serde_json::to_string(&header).unwrap();
    assert!(!header_json.contains("game_kind"), "FNV header must omit game_kind: {header_json}");

    let body = SaveBody::new(json!({ "special": [5, 5, 5, 5, 5, 5, 5] }), EngineSnapshot::new());
    let body_json = serde_json::to_string(&body).unwrap();
    assert!(!body_json.contains("game_kind"), "FNV body must omit game_kind: {body_json}");

    let encoded = encode(&header, b"", body_json.as_bytes());
    let decoded = decode(Path::new("legacy_fnv.nvfsave"), &encoded, true).unwrap();
    assert_eq!(decoded.header.game_kind, SaveGameKind::Fnv);

    let back_body: SaveBody<serde_json::Value> = serde_json::from_slice(&decoded.body).unwrap();
    assert_eq!(back_body.game_kind, SaveGameKind::Fnv);
    assert_eq!(back_body.game, json!({ "special": [5, 5, 5, 5, 5, 5, 5] }));

    let remappable: RemappableSaveBody = serde_json::from_slice(&decoded.body).unwrap();
    assert_eq!(remappable.game_kind, SaveGameKind::Fnv);

    assert_eq!(SaveGameKind::from(fnv_install::GameKind::FalloutNV), SaveGameKind::Fnv);
    assert_eq!(SaveGameKind::from(fnv_install::GameKind::Oblivion), SaveGameKind::Oblivion);
    assert_eq!(fnv_install::GameKind::from(SaveGameKind::Fnv), fnv_install::GameKind::FalloutNV);
    assert_eq!(
        fnv_install::GameKind::from(SaveGameKind::Oblivion),
        fnv_install::GameKind::Oblivion
    );
}

#[test]
fn parses_synthetic_tes4_ess_header_screenshot_plugins_and_summary() {
    let rgb = [
        255u8, 0, 0, 0, 255, 0, // row 0: red, green
        0, 0, 255, 128, 128, 128, // row 1: blue, grey
    ];
    let exe_time = sample_ess_time(2007, 4, 24, 15, 30, 0);
    let game_time = sample_ess_time(433, 8, 27, 9, 15, 36);
    let globals = [
        EssGlobal { iref: 0x0000_0037, value: 433.0 },
        EssGlobal { iref: 0x0000_0038, value: 12.5 },
    ];
    let form_ids = [0x0002_466E, 0x0000_0014, 0x0100_00AA];
    let world_spaces = [0x0000_003C, 0x0009_F182];
    let (bytes, fi_off, ws_off) = build_synthetic_ess(&SyntheticEssOptions {
        major_version: 0x7D,
        minor_version: 0x24,
        exe_time,
        header_version: 1,
        save_num: 42,
        // "Ren\u{00E9}" in Windows-1252 (0xE9 = é)
        pc_name_cp1252: b"Ren\xE9",
        pc_level: 12,
        // "Chorrol\u{2019}s Gate" in Windows-1252 (0x92 = ’)
        pc_location_cp1252: b"Chorrol\x92s Gate",
        game_days: 14.25,
        game_ticks: 3_600_500,
        game_time,
        screenshot_w: 2,
        screenshot_h: 2,
        screenshot_rgb: &rgb,
        extra_header_pad: &[],
        plugins: &[b"Oblivion.esm", b"Knights.esp", b"DLCShiveringIsles.esp"],
        change_records_count: 1337,
        next_object_id: 0xFF00_0123,
        world_id: 0x0000_003C,
        world_x: -12,
        world_y: 8,
        pc_location_cell: 0x0000_5A1B,
        pc_pos: [100.5, -250.25, 64.0],
        globals: &globals,
        body_filler: &[0xAA; 12],
        form_ids: &form_ids,
        world_spaces: &world_spaces,
    });

    let header = parse_ess_header(&bytes).unwrap();
    assert_eq!(header.major_version, 0x7D);
    assert_eq!(header.minor_version, 0x24);
    assert_eq!(header.exe_time, exe_time);
    assert_eq!(header.header_version, 1);
    assert_eq!(header.save_num, 42);
    assert_eq!(header.pc_name, "Ren\u{00E9}");
    assert_eq!(header.pc_level, 12);
    assert_eq!(header.pc_location, "Chorrol\u{2019}s Gate");
    assert_eq!(header.game_days, 14.25);
    assert_eq!(header.game_ticks, 3_600_500);
    assert_eq!(header.game_time, game_time);
    assert_eq!(header.screenshot_size, 8 + rgb.len() as u32);
    assert_eq!(header.screenshot_width, 2);
    assert_eq!(header.screenshot_height, 2);
    assert_eq!(header.screenshot_rgb, rgb);
    assert_eq!(header.plugins_count, 3);
    assert_eq!(
        header.plugins,
        vec!["Oblivion.esm", "Knights.esp", "DLCShiveringIsles.esp"]
    );

    let summary = parse_ess_summary(&bytes).unwrap();
    assert_eq!(summary.form_ids_offset, fi_off as u32);
    assert_eq!(summary.world_spaces_offset, Some(ws_off as u32));
    assert_eq!(summary.form_ids_count, Some(3));
    assert_eq!(summary.world_spaces_count, Some(2));
    assert_eq!(summary.change_records_count, 1337);
    assert_eq!(summary.next_object_id, 0xFF00_0123);
    assert_eq!(summary.world_id, 0x0000_003C);
    assert_eq!(summary.world_x, -12);
    assert_eq!(summary.world_y, 8);
    assert_eq!(summary.pc_location_cell, 0x0000_5A1B);
    assert_eq!(summary.pc_pos, [100.5, -250.25, 64.0]);
    assert_eq!(summary.global_count, 2);
    assert_eq!(summary.globals, globals);

    let nvf_header = summary.to_save_header();
    assert_eq!(nvf_header.game_kind, SaveGameKind::Oblivion);
    assert_eq!(nvf_header.player_name, "Ren\u{00E9}");
    assert_eq!(nvf_header.level, 12);
    assert_eq!(nvf_header.location, "Chorrol\u{2019}s Gate");
    assert_eq!(nvf_header.game_days_passed, Some(14.25));
    assert_eq!(nvf_header.place.world, Some(0x0000_003C));
    assert_eq!(nvf_header.place.interior, None);
    assert_eq!(nvf_header.place.feet, [100.5, -250.25, 64.0]);
    assert_eq!(nvf_header.plugins.len(), 3);

    let dir = temp_dir("ess-file");
    let ess_path = dir.join("save42.ess");
    fs::write(&ess_path, &bytes).unwrap();
    assert_eq!(read_ess_header(&ess_path).unwrap(), header);
    assert_eq!(read_ess_summary(&ess_path).unwrap(), summary);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn ess_handles_zero_screenshot_and_reserved_header_padding() {
    let t = sample_ess_time(433, 8, 27, 8, 0, 0);
    let (bytes, _, _) = build_synthetic_ess(&SyntheticEssOptions {
        major_version: 0x7D,
        minor_version: 0x20,
        exe_time: t,
        header_version: 1,
        save_num: 1,
        pc_name_cp1252: b"Prisoner",
        pc_level: 1,
        pc_location_cp1252: b"Imperial Prison",
        game_days: 0.0,
        game_ticks: 1000,
        game_time: t,
        screenshot_w: 0,
        screenshot_h: 0,
        screenshot_rgb: &[],
        extra_header_pad: &[0xDE, 0xAD, 0xBE, 0xEF],
        plugins: &[b"Oblivion.esm"],
        change_records_count: 5,
        next_object_id: 0xFF00_0001,
        world_id: 0,
        world_x: 0,
        world_y: 0,
        pc_location_cell: 0x0002_3210,
        pc_pos: [1.0, 2.0, 3.0],
        globals: &[],
        body_filler: &[],
        form_ids: &[0x0000_0014],
        world_spaces: &[],
    });

    let summary = parse_ess_summary(&bytes).unwrap();
    assert_eq!(summary.header.screenshot_width, 0);
    assert_eq!(summary.header.screenshot_height, 0);
    assert!(summary.header.screenshot_rgb.is_empty());
    assert_eq!(summary.header.plugins, vec!["Oblivion.esm"]);
    assert_eq!(summary.form_ids_count, Some(1));
    assert_eq!(summary.world_spaces_count, Some(0));
    let nvf_hdr = summary.to_save_header();
    assert_eq!(nvf_hdr.place.world, None);
    assert_eq!(nvf_hdr.place.interior, Some(0x0002_3210));
}

#[test]
fn ess_rejects_bad_magic_truncation_and_overflows_without_panicking() {
    assert!(matches!(parse_ess_header(b""), Err(EssError::Truncated { .. })));
    assert!(matches!(parse_ess_header(b"FO3SAVEGAME\0\0\0"), Err(EssError::BadMagic)));
    assert!(matches!(parse_ess_header(b"NOT_A_SAVE!!"), Err(EssError::BadMagic)));

    let t = sample_ess_time(433, 8, 27, 8, 0, 0);
    let rgb = [1u8, 2, 3];
    let (valid, _, _) = build_synthetic_ess(&SyntheticEssOptions {
        major_version: 0x7D,
        minor_version: 0x24,
        exe_time: t,
        header_version: 1,
        save_num: 1,
        pc_name_cp1252: b"Test",
        pc_level: 1,
        pc_location_cp1252: b"Cell",
        game_days: 1.0,
        game_ticks: 100,
        game_time: t,
        screenshot_w: 1,
        screenshot_h: 1,
        screenshot_rgb: &rgb,
        extra_header_pad: &[],
        plugins: &[b"Oblivion.esm"],
        change_records_count: 1,
        next_object_id: 0xFF00_0001,
        world_id: 0x3C,
        world_x: 0,
        world_y: 0,
        pc_location_cell: 0x100,
        pc_pos: [0.0; 3],
        globals: &[EssGlobal { iref: 1, value: 2.0 }],
        body_filler: &[],
        form_ids: &[0x14],
        world_spaces: &[0x3C],
    });

    // Truncating at any prefix must return an Err cleanly (zero panics).
    for cut in 0..valid.len() {
        assert!(parse_ess_summary(&valid[..cut]).is_err(), "cut={cut} unexpectedly succeeded");
    }

    // Overflowing screenshot dimensions.
    let mut bad_dim = valid.clone();
    // Locate screenshot_width: header ends right before plugins_count (1 byte) + 1+12 plugin bytes.
    let ss_rgb_end = valid.len() - (1 + 1 + 12 + 4 + 4 + 4 + 4 + 4 + 4 + 4 + 12 + 2 + 8 + 4 + 4 + 4 + 4);
    let ss_w_pos = ss_rgb_end - rgb.len() - 8;
    bad_dim[ss_w_pos..ss_w_pos + 4].copy_from_slice(&(MAX_SCREENSHOT_DIM + 1).to_le_bytes());
    assert!(matches!(parse_ess_header(&bad_dim), Err(EssError::InvalidScreenshot(_))));

    // Mismatched screenshot_size.
    let mut bad_ss_size = valid.clone();
    bad_ss_size[ss_w_pos - 4..ss_w_pos].copy_from_slice(&999u32.to_le_bytes());
    assert!(matches!(parse_ess_header(&bad_ss_size), Err(EssError::InvalidScreenshot(_))));

    // Overflowing / out-of-bounds save_header_size.
    let mut bad_hdr_size = valid.clone();
    bad_hdr_size[34..38].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(matches!(parse_ess_header(&bad_hdr_size), Err(EssError::InvalidHeaderSize { .. })));

    // Undersized save_header_size.
    let mut tiny_hdr_size = valid.clone();
    tiny_hdr_size[34..38].copy_from_slice(&4u32.to_le_bytes());
    assert!(matches!(parse_ess_header(&tiny_hdr_size), Err(EssError::InvalidHeaderSize { .. })));

    // Invalid form_ids_offset pointing past EOF and inside header.
    let fi_off_pos = parse_ess_header(&valid).unwrap().body_offset;
    let mut bad_fi_off = valid.clone();
    bad_fi_off[fi_off_pos..fi_off_pos + 4].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(matches!(parse_ess_summary(&bad_fi_off), Err(EssError::InvalidOffset { .. })));
    let mut overlap_fi_off = valid.clone();
    overlap_fi_off[fi_off_pos..fi_off_pos + 4].copy_from_slice(&12u32.to_le_bytes());
    assert!(matches!(parse_ess_summary(&overlap_fi_off), Err(EssError::InvalidOffset { .. })));

    // Huge form_ids_count (u32::MAX) must fail cleanly without OOM/panic.
    let fi_count_pos = parse_ess_summary(&valid).unwrap().form_ids_offset as usize;
    let mut bad_fi_count = valid.clone();
    bad_fi_count[fi_count_pos..fi_count_pos + 4].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(matches!(
        parse_ess_summary(&bad_fi_count),
        Err(EssError::Overflow(_) | EssError::CountOutOfBounds { .. })
    ));

    // Huge world_spaces_count (u32::MAX) must fail cleanly without OOM/panic.
    let ws_count_pos = parse_ess_summary(&valid).unwrap().world_spaces_offset.unwrap() as usize;
    let mut bad_ws_count = valid.clone();
    bad_ws_count[ws_count_pos..ws_count_pos + 4].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(matches!(
        parse_ess_summary(&bad_ws_count),
        Err(EssError::Overflow(_) | EssError::CountOutOfBounds { .. })
    ));

    // Huge plugins_count on a short tail.
    let mut bad_plugins = valid.clone();
    let plugins_pos = fi_off_pos - (1 + 12) - 1;
    bad_plugins[plugins_pos] = 255;
    assert!(parse_ess_header(&bad_plugins).is_err());
}
