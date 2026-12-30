//! Clean-room unit and empirical BSA/ESM integration tests for:
//! - `fnv_voice::oblivion_lip` (TES4 `.lip` 16-viseme parser & canonical voice/lip resolver)
//! - `fnv_voice::oblivion_sound_catalog` (`CELL.XCMT` music, `CREA.CSCR` inheritance,
//!   and 100% BSA-verified UI SFX + Music catalog)
//!
//! Empirical BSA/ESM tests run when `NVF_OBLIVION_DATA` points to an Oblivion `Data`
//! (or parent) directory.

use fnv_esm::{LoadOrder, Plugin};
use fnv_vfs::Vfs;
use fnv_voice::lip::{Lip, CHANNELS};
use fnv_voice::oblivion_lip::{
    canonical_shared_race_fallback, normalize_oblivion_race_folder, OblivionGender, OblivionLip,
    OblivionModifier, OblivionRaceVoiceMap, OblivionViseme, OblivionVoiceRequest,
    OblivionVoiceResolver, OBLIVION_VISEME_COUNT,
};
use fnv_voice::oblivion_sound_catalog::{
    all_music_track_paths, all_ui_sfx_bsa_paths, normalize_sound_fnam, resolve_cell_music_folder,
    CreatureSoundCatalog, CreatureSoundEntry, CreatureSoundProfile, CreatureSoundType,
    OblivionCellMusicMap, OblivionMusicFolder, OblivionMusicType, OblivionSoundRecord,
    OblivionSpecialTrack, OblivionUiSfx, LEVEL_UP_FANFARE_PATH, MUSIC_SPECIAL_DEATH,
    MUSIC_SPECIAL_SUCCESS, MUSIC_SPECIAL_TITLE,
};
use std::path::PathBuf;

fn oblivion_data_dir() -> Option<PathBuf> {
    let root = std::env::var("NVF_OBLIVION_DATA").ok()?;
    let p = PathBuf::from(root);
    let data = p.join("Data");
    if data.is_dir() {
        Some(data)
    } else if p.is_dir() {
        Some(p)
    } else {
        None
    }
}

fn synthetic_frame(weights: &[(usize, f32)]) -> [f32; CHANNELS] {
    let mut f = [0.0f32; CHANNELS];
    for &(idx, w) in weights {
        f[idx] = w;
    }
    f
}

#[test]
fn oblivion_lip_parses_samples_visemes_and_extracts_keyframes() {
    assert_eq!(OblivionViseme::ALL.len(), OBLIVION_VISEME_COUNT);
    assert_eq!(OblivionViseme::from_channel(0), Some(OblivionViseme::Aah));
    assert_eq!(OblivionViseme::from_channel(2), Some(OblivionViseme::Bmp));
    assert_eq!(OblivionViseme::from_channel(15), Some(OblivionViseme::W));
    assert_eq!(OblivionViseme::from_channel(16), None);
    assert_eq!(OblivionViseme::OohQ.morph_name(), "OohQ");
    assert_eq!(OblivionModifier::BlinkLeft.channel(), 16);
    assert_eq!(OblivionModifier::HeadYaw.channel(), 32);

    let raw = Lip {
        version: 1,
        flag: 1,
        start_frame: -3,
        frames: vec![
            synthetic_frame(&[]),
            synthetic_frame(&[(OblivionViseme::Bmp.channel(), 0.4)]),
            synthetic_frame(&[(OblivionViseme::BigAah.channel(), 0.9), (OblivionModifier::BlinkLeft.channel(), 1.0)]),
            synthetic_frame(&[(OblivionViseme::BigAah.channel(), 0.5)]),
            synthetic_frame(&[(OblivionViseme::Oh.channel(), 0.8)]),
            synthetic_frame(&[]),
        ],
    };
    let bytes = raw.to_bytes();
    let lip = OblivionLip::parse(&bytes).expect("parse synthetic lip");
    assert_eq!(lip.frame_count(), 6);
    assert!((lip.duration_seconds() - 0.2).abs() < 1e-9);
    assert!((lip.start_seconds() + 0.1).abs() < 1e-9);
    assert_eq!(lip.header().version, 1);
    assert_eq!(lip.header().start_frame, -3);

    // Frame 2 sits at (-3 + 2)/30 = -1/30 s: BigAah=0.9, BlinkLeft=1.0
    let pose = lip.sample_visemes(-1.0 / 30.0).expect("sample at frame 2");
    assert_eq!(pose.dominant_viseme, Some(OblivionViseme::BigAah));
    assert!((pose.viseme_weight(OblivionViseme::BigAah) - 0.9).abs() < 1e-5);
    assert!((pose.modifier_weight(OblivionModifier::BlinkLeft) - 1.0).abs() < 1e-5);
    assert!(pose.mouth_openness > 0.8);

    // Keyframe extraction captures Bmp, BigAah, and Oh peaks.
    let kfs = lip.extract_keyframes(0.2);
    assert!(kfs.iter().any(|k| k.viseme == OblivionViseme::Bmp));
    assert!(kfs.iter().any(|k| k.viseme == OblivionViseme::BigAah));
    assert!(kfs.iter().any(|k| k.viseme == OblivionViseme::Oh));

    // Corrupt inputs must return Err cleanly.
    assert!(OblivionLip::parse(&[]).is_err());
    assert!(OblivionLip::parse(&bytes[..7]).is_err());
}

#[test]
fn oblivion_voice_resolver_builds_canonical_paths_and_shared_race_fallbacks() {
    assert_eq!(normalize_oblivion_race_folder("DarkElf"), "dark elf");
    assert_eq!(normalize_oblivion_race_folder("Dunmer"), "dark elf");
    assert_eq!(normalize_oblivion_race_folder("Altmer"), "high elf");
    assert_eq!(normalize_oblivion_race_folder("Bosmer"), "wood elf");
    assert_eq!(normalize_oblivion_race_folder("Orsimer"), "orc");

    // Canonical shared-race voice fallbacks per UESP Voice Actors + Oblivion.esm RACE.VNAM.
    assert_eq!(canonical_shared_race_fallback("DarkElf", OblivionGender::Male), Some("high elf"));
    assert_eq!(canonical_shared_race_fallback("WoodElf", OblivionGender::Female), Some("high elf"));
    assert_eq!(canonical_shared_race_fallback("Khajiit", OblivionGender::Male), Some("argonian"));
    assert_eq!(canonical_shared_race_fallback("Orc", OblivionGender::Female), Some("nord"));
    assert_eq!(canonical_shared_race_fallback("Breton", OblivionGender::Female), Some("imperial"));
    assert_eq!(canonical_shared_race_fallback("Breton", OblivionGender::Male), None);
    assert_eq!(canonical_shared_race_fallback("Imperial", OblivionGender::Male), None);

    let resolver = OblivionVoiceResolver::vanilla();
    let req = OblivionVoiceRequest {
        plugin: "Oblivion.esm",
        race: "DarkElf",
        gender: OblivionGender::Female,
        quest_edid: "MS14LongQuestName",
        topic_edid: "ReturnHomeTopicName",
        info_form_id: 0x0001_C1CD,
        response_index: 1,
        preferred_alt_voice: None,
    };
    let cands = resolver.candidates(&req);
    assert_eq!(
        cands.mp3_paths[0],
        "sound\\voice\\oblivion.esm\\dark elf\\f\\ms14longquestname_returnhometopicname_0001c1cd_1.mp3"
    );
    assert_eq!(
        cands.lip_paths[0],
        "sound\\voice\\oblivion.esm\\dark elf\\f\\ms14longquestname_returnhometopicname_0001c1cd_1.lip"
    );
    assert!(
        cands.mp3_paths.iter().any(|p| p == "sound\\voice\\oblivion.esm\\high elf\\f\\ms14longquestname_returnhometopicname_0001c1cd_1.mp3"),
        "expected shared High Elf fallback in candidates"
    );
    assert!(
        cands.lip_paths.iter().any(|p| p == "sound\\voice\\oblivion.esm\\high elf\\f\\ms14longquestname_returnhometopicname_0001c1cd_1.lip"),
        "expected shared High Elf .lip fallback in candidates"
    );
}

#[test]
fn music_xcmt_routing_and_creature_sound_inheritance_work_cleanly() {
    assert_eq!(OblivionMusicType::from_xcmt(0), OblivionMusicType::Default);
    assert_eq!(OblivionMusicType::from_xcmt(1), OblivionMusicType::Public);
    assert_eq!(OblivionMusicType::from_xcmt(2), OblivionMusicType::Dungeon);

    assert_eq!(resolve_cell_music_folder(OblivionMusicType::Default, false, false), OblivionMusicFolder::Explore);
    assert_eq!(resolve_cell_music_folder(OblivionMusicType::Default, true, false), OblivionMusicFolder::Public);
    assert_eq!(resolve_cell_music_folder(OblivionMusicType::Public, true, false), OblivionMusicFolder::Public);
    assert_eq!(resolve_cell_music_folder(OblivionMusicType::Dungeon, true, false), OblivionMusicFolder::Dungeon);
    assert_eq!(resolve_cell_music_folder(OblivionMusicType::Dungeon, true, true), OblivionMusicFolder::Battle);

    assert_eq!(OblivionSpecialTrack::Title.path(), MUSIC_SPECIAL_TITLE);
    assert_eq!(OblivionSpecialTrack::Death.path(), MUSIC_SPECIAL_DEATH);
    assert_eq!(OblivionSpecialTrack::Success.path(), MUSIC_SPECIAL_SUCCESS);
    assert_eq!(LEVEL_UP_FANFARE_PATH, MUSIC_SPECIAL_SUCCESS);
    assert_eq!(all_music_track_paths().count(), 28);

    // Creature sound inheritance (multi-hop + cycle safety).
    assert_eq!(CreatureSoundType::from_csdt(0), Some(CreatureSoundType::LeftFoot));
    assert_eq!(CreatureSoundType::from_csdt(1), Some(CreatureSoundType::RightFoot));
    assert_eq!(CreatureSoundType::from_csdt(4), Some(CreatureSoundType::Idle));
    assert_eq!(CreatureSoundType::from_csdt(5), Some(CreatureSoundType::Aware));
    assert_eq!(CreatureSoundType::from_csdt(6), Some(CreatureSoundType::Attack));
    assert_eq!(CreatureSoundType::from_csdt(7), Some(CreatureSoundType::Hit));
    assert_eq!(CreatureSoundType::from_csdt(8), Some(CreatureSoundType::Death));
    assert_eq!(CreatureSoundType::from_csdt(11), Some(CreatureSoundType::ConsciousLoop));
    assert_eq!(normalize_sound_fnam("FX\\UI\\UI_Menu_OK.wav"), "sound\\fx\\ui\\ui_menu_ok.wav");

    let mut cat = CreatureSoundCatalog::default();
    cat.sounds.insert(
        0x100,
        OblivionSoundRecord {
            edid: "NPCRatAttack".to_string(),
            sound_path: "sound\\fx\\npc\\rat\\attack\\".to_string(),
        },
    );
    cat.creatures.insert(
        0x200,
        CreatureSoundProfile {
            inherits_from: None,
            entries: vec![CreatureSoundEntry {
                sound_type: CreatureSoundType::Attack,
                sound_form_id: 0x100,
                chance: 90,
            }],
        },
    );
    cat.creatures.insert(
        0x201,
        CreatureSoundProfile {
            inherits_from: Some(0x200),
            entries: Vec::new(),
        },
    );
    // Cyclic pair must terminate safely with empty entries.
    cat.creatures.insert(
        0x300,
        CreatureSoundProfile {
            inherits_from: Some(0x301),
            entries: Vec::new(),
        },
    );
    cat.creatures.insert(
        0x301,
        CreatureSoundProfile {
            inherits_from: Some(0x300),
            entries: Vec::new(),
        },
    );

    assert_eq!(cat.resolve_sound_owner(0x201), Some(0x200));
    assert_eq!(
        cat.resolve_sound_paths(0x201, CreatureSoundType::Attack),
        vec![("sound\\fx\\npc\\rat\\attack\\", 90)]
    );
    assert!(cat.resolve_entries(0x300).is_empty());

    // Every UI SFX variant has at least one BSA path.
    for cue in OblivionUiSfx::ALL {
        assert!(!cue.bsa_paths().is_empty());
        assert!(!cue.pick_path(0).is_empty());
    }
}

#[test]
fn verifies_every_ui_sfx_and_music_track_against_real_oblivion_data() {
    let Some(data_dir) = oblivion_data_dir() else {
        eprintln!("skipping verifies_every_ui_sfx_and_music_track_against_real_oblivion_data (NVF_OBLIVION_DATA unset)");
        return;
    };

    // 1. Verify EVERY SINGLE UI SFX path exists in `Oblivion - Sounds.bsa`.
    let sounds_vfs = Vfs::open(&data_dir, &["Oblivion - Sounds.bsa".to_string()])
        .expect("open Oblivion - Sounds.bsa");
    let mut sfx_checked = 0usize;
    let mut sfx_missing = Vec::new();
    for path in all_ui_sfx_bsa_paths() {
        sfx_checked += 1;
        if !sounds_vfs.exists(path) {
            sfx_missing.push(path);
        }
    }
    assert!(
        sfx_missing.is_empty(),
        "missing {} UI SFX paths in Oblivion - Sounds.bsa: {sfx_missing:?}",
        sfx_missing.len()
    );
    assert!(sfx_checked >= 55, "expected >=55 verified UI SFX wavs, got {sfx_checked}");

    // 2. Verify EVERY SINGLE Music track exists under `Data\Music\`.
    let mut music_checked = 0usize;
    let mut music_missing = Vec::new();
    for rel in all_music_track_paths() {
        music_checked += 1;
        let full = data_dir.join(rel.replace('\\', std::path::MAIN_SEPARATOR_STR));
        if !full.is_file() {
            // Case-insensitive fallback check for cross-platform safety (e.g. Dungeon_01_v2.mp3).
            let parent = full.parent().and_then(|p| std::fs::read_dir(p).ok());
            let target_name = full.file_name().and_then(|n| n.to_str()).unwrap_or("");
            let found = parent.is_some_and(|rd| {
                rd.flatten().any(|e| {
                    e.file_name()
                        .to_str()
                        .is_some_and(|n| n.eq_ignore_ascii_case(target_name))
                })
            });
            if !found {
                music_missing.push(rel);
            }
        }
    }
    assert!(
        music_missing.is_empty(),
        "missing {} music tracks under Data\\Music\\: {music_missing:?}",
        music_missing.len()
    );
    assert_eq!(music_checked, 28);

    eprintln!(
        "=== Oblivion Sound & Music Catalog Verification === ui_sfx_verified={sfx_checked}/{} music_tracks_verified={music_checked}/28",
        sfx_checked
    );
}

#[test]
fn verifies_real_oblivion_voices_bsas_and_esm_xcmt_cscr_vnam() {
    let Some(data_dir) = oblivion_data_dir() else {
        eprintln!("skipping verifies_real_oblivion_voices_bsas_and_esm_xcmt_cscr_vnam (NVF_OBLIVION_DATA unset)");
        return;
    };

    // 1. Verify Voices1 + Voices2 BSA `.lip` parsing + OblivionVoiceResolver pair resolution.
    let voice_vfs = Vfs::open(
        &data_dir,
        &["Oblivion - Voices1.bsa".to_string(), "Oblivion - Voices2.bsa".to_string()],
    )
    .expect("open Oblivion Voices1+2 BSAs");

    let all_lips = voice_vfs.paths(|p| p.starts_with("sound\\voice\\oblivion.esm\\") && p.ends_with(".lip"));
    assert!(all_lips.len() > 50_000, "expected >50k .lip files, got {}", all_lips.len());

    let step = (all_lips.len() / 200).max(1);
    let mut lip_ok = 0usize;
    let mut with_keyframes = 0usize;
    for path in all_lips.iter().step_by(step).take(200) {
        if let Some(Ok(bytes)) = voice_vfs.read(path) {
            if let Ok(lip) = OblivionLip::parse(&bytes) {
                lip_ok += 1;
                if lip.frame_count() > 0 {
                    let mid = (lip.start_seconds() + lip.end_seconds()) * 0.5;
                    let pose = lip.sample_visemes(mid).expect("midpoint sample");
                    assert!((0.0..=1.0).contains(&pose.mouth_openness));
                }
                if !lip.extract_keyframes(0.1).is_empty() {
                    with_keyframes += 1;
                }
            }
        }
    }
    assert!(lip_ok >= 180, "expected >=180/200 real .lip files parsed, got {lip_ok}");
    assert!(with_keyframes >= 150, "expected >=150 real .lip files with speech keyframes, got {with_keyframes}");

    // Verify OblivionVoiceResolver resolves a real `.mp3` + `.lip` pair from Voices1/2.
    let resolver = OblivionVoiceResolver::vanilla();
    let sample_req = OblivionVoiceRequest {
        plugin: "Oblivion.esm",
        race: "HighElf",
        gender: OblivionGender::Female,
        quest_edid: "MS10",
        topic_edid: "Fines",
        info_form_id: 0x0003_C295,
        response_index: 1,
        preferred_alt_voice: None,
    };
    let resolved = resolver.resolve_in_vfs(&voice_vfs, &sample_req);
    assert!(resolved.mp3_path.is_some(), "expected MS10_Fines_0003c295_1.mp3 in Voices BSAs");
    assert!(resolved.lip_path.is_some(), "expected MS10_Fines_0003c295_1.lip in Voices BSAs");
    assert!(!resolved.used_fallback_race);

    // 2. Load real `Oblivion.esm` and verify `CELL.XCMT`, `RACE.VNAM`, and `CREA.CSCR`.
    let esm_path = data_dir.join("Oblivion.esm");
    let plugins = vec![Plugin::open(esm_path).expect("open Oblivion.esm")];
    let lo = LoadOrder::new(&plugins).expect("build Oblivion.esm LoadOrder");

    let cell_music = OblivionCellMusicMap::from_load_order(&lo);
    assert!(cell_music.len() > 1500, "expected >1500 CELL.XCMT records in Oblivion.esm, got {}", cell_music.len());

    let race_map = OblivionRaceVoiceMap::from_load_order(&lo);
    assert_eq!(race_map.race_chain("Breton", OblivionGender::Female), vec!["breton", "imperial"]);
    assert_eq!(race_map.race_chain("Breton", OblivionGender::Male), vec!["breton"]);
    assert_eq!(race_map.race_chain("DarkElf", OblivionGender::Male), vec!["dark elf", "high elf"]);
    assert_eq!(race_map.race_chain("Khajiit", OblivionGender::Female), vec!["khajiit", "argonian"]);
    assert_eq!(race_map.race_chain("Orc", OblivionGender::Male), vec!["orc", "nord"]);

    let crea_cat = CreatureSoundCatalog::from_load_order(&lo);
    assert!(crea_cat.creatures.len() > 800, "expected >800 CREA records in Oblivion.esm");
    let inherited_ok = crea_cat
        .creatures
        .iter()
        .filter(|(_, p)| p.inherits_from.is_some())
        .filter(|(&id, _)| !crea_cat.resolve_entries(id).is_empty())
        .count();
    assert!(inherited_ok > 700, "expected >700 CSCR-inheriting creatures to resolve sounds, got {inherited_ok}");

    // Verify `CGRatMagicTutorial` (0x000CD335) inherits from `CreatureRat` (0x00025314)
    // and its resolved sound paths exist in `Oblivion - Sounds.bsa`.
    assert_eq!(crea_cat.resolve_sound_owner(0x000C_D335), Some(0x0002_5314));
    let rat_feet = crea_cat.resolve_sound_paths(0x000C_D335, CreatureSoundType::LeftFoot);
    assert!(!rat_feet.is_empty(), "expected inherited LeftFoot sound on CGRatMagicTutorial");

    eprintln!(
        "=== Oblivion Voices & ESM Verification === lip_ok={lip_ok}/200 with_keyframes={with_keyframes} cell_xcmt={} crea_cscr_resolved={inherited_ok}",
        cell_music.len()
    );
}
