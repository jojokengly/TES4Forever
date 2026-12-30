//! Env-gated Oblivion voice MP3/LIP verification test.
//!
//! Run with `NVF_OBLIVION_DATA=<path to ObvData or ObvData/Data>`.

use fnv_vfs::Vfs;
use fnv_voice::length::{sound_info, SoundFormat};
use fnv_voice::lip::Lip;
use fnv_voice::path::{parse_oblivion_voice_path, QUEST_TOPIC_CHARS};
use std::path::PathBuf;

fn oblivion_data_dir() -> Option<PathBuf> {
    let root = std::env::var("NVF_OBLIVION_DATA").ok()?;
    let p = PathBuf::from(root);
    let data = p.join("Data");
    if data.is_dir() {
        Some(data)
    } else {
        Some(p)
    }
}

#[test]
fn oblivion_voice_mp3_lip_and_depth_6_7_sample() {
    let Some(data_dir) = oblivion_data_dir() else {
        eprintln!("skipping oblivion_voice_mp3_lip_and_depth_6_7_sample (NVF_OBLIVION_DATA unset)");
        return;
    };
    let mut bsas = Vec::new();
    for ent in std::fs::read_dir(&data_dir).expect("read Data dir").flatten() {
        let p = ent.path();
        if !p.extension().is_some_and(|e| e.eq_ignore_ascii_case("bsa")) {
            continue;
        }
        let name = p.file_name().unwrap_or_default().to_string_lossy().to_ascii_lowercase();
        if name.starts_with("altar") {
            continue;
        }
        if name.contains("voices") || name == "knights.bsa" || name.starts_with("dlc") {
            bsas.push(p);
        }
    }
    bsas.sort();
    assert!(!bsas.is_empty(), "no Oblivion voice BSAs found in {}", data_dir.display());
    let bsa_names: Vec<String> = bsas.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
    let vfs = Vfs::open(&data_dir, &bsa_names).expect("open Oblivion voice VFS");

    let all_mp3 = vfs.paths(|p| p.starts_with("sound\\voice\\") && p.ends_with(".mp3"));
    let all_lip = vfs.paths(|p| p.starts_with("sound\\voice\\") && p.ends_with(".lip"));
    assert!(all_mp3.len() > 100_000, "expected >100k mp3s, got {}", all_mp3.len());

    let mut depth6 = 0usize;
    let mut depth7 = 0usize;
    let mut unparsed_depth = 0usize;
    let mut over_26 = 0usize;
    for p in &all_mp3 {
        match parse_oblivion_voice_path(p) {
            Some(v) => {
                if v.alt_voice.is_some() {
                    depth7 += 1;
                } else {
                    depth6 += 1;
                }
                if let Some((qt, _, _)) = v.parsed {
                    if qt.chars().count() > QUEST_TOPIC_CHARS {
                        over_26 += 1;
                    }
                }
            }
            None => unparsed_depth += 1,
        }
    }
    assert_eq!(unparsed_depth, 0, "unexpected Oblivion voice path depth in {unparsed_depth} mp3 files");
    assert!(depth6 > 0 && depth7 > 0, "expected both depth-6 and depth-7 paths");
    assert!(over_26 > 10_000, "expected >10k stems exceeding 26 chars, got {over_26}");

    // Sample 500 evenly spaced MP3 files for header duration parsing.
    let mp3_step = (all_mp3.len() / 500).max(1);
    let mut mp3_ok = 0usize;
    let mut mp3_fail = 0usize;
    let mut mp3_sample_fail = None;
    for p in all_mp3.iter().step_by(mp3_step).take(500) {
        let Some(Ok(bytes)) = vfs.read(p) else {
            mp3_fail += 1;
            continue;
        };
        match sound_info(&bytes) {
            Ok(info) if info.format == SoundFormat::Mp3 && info.seconds.is_finite() && info.seconds > 0.0 => mp3_ok += 1,
            Ok(other) => {
                mp3_fail += 1;
                mp3_sample_fail.get_or_insert_with(|| format!("{p}: unexpected {other:?}"));
            }
            Err(e) => {
                mp3_fail += 1;
                mp3_sample_fail.get_or_insert_with(|| format!("{p}: {e}"));
            }
        }
    }
    assert!(mp3_ok >= 490, "expected >=490/500 mp3 headers ok, got {mp3_ok} (fail={mp3_fail}, sample={mp3_sample_fail:?})");

    // Sample 1000 evenly spaced LIP files; corrupt files must return Err, never panic.
    let lip_step = (all_lip.len() / 1000).max(1);
    let mut lip_ok = 0usize;
    let mut lip_err = 0usize;
    for p in all_lip.iter().step_by(lip_step).take(1000) {
        if let Some(Ok(bytes)) = vfs.read(p) {
            match Lip::parse(&bytes) {
                Ok(_) => lip_ok += 1,
                Err(_) => lip_err += 1,
            }
        }
    }
    assert!(lip_ok >= 900, "expected >=900/1000 lip files ok, got {lip_ok} (err={lip_err})");

    // Specifically verify the known corrupt LIP file referenced in the audit returns Err cleanly.
    let corrupt_probe = all_lip.iter().find(|p| p.contains("daperyite_greeting_0001ebb3_1.lip"));
    if let Some(p) = corrupt_probe {
        if let Some(Ok(bytes)) = vfs.read(p) {
            assert!(Lip::parse(&bytes).is_err(), "expected corrupt lip {p} to return Err");
        }
    }

    eprintln!(
        "=== Oblivion Voice Sample === mp3_total={} depth6={} depth7={} over26={} mp3_sample={}/{} lip_total={} lip_sample_ok={} lip_sample_err={}",
        all_mp3.len(),
        depth6,
        depth7,
        over_26,
        mp3_ok,
        mp3_ok + mp3_fail,
        all_lip.len(),
        lip_ok,
        lip_err
    );
}
