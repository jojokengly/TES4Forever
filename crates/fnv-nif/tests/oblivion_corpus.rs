//! Env-gated Oblivion NIF/KF corpus verification test.
//!
//! Run with `NVF_OBLIVION_DATA=<path to ObvData or ObvData/Data>`.

use fnv_nif::header::version_string;
use fnv_nif::{BlockStatus, NifFile, Schema};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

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

fn official_bsas(data_dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(data_dir) else {
        return out;
    };
    for ent in rd.flatten() {
        let p = ent.path();
        if !p.extension().is_some_and(|e| e.eq_ignore_ascii_case("bsa")) {
            continue;
        }
        let name = p.file_name().unwrap_or_default().to_string_lossy().to_ascii_lowercase();
        if name.starts_with("altar") {
            continue;
        }
        if name.contains("meshes") || name.starts_with("dlc") || name == "knights.bsa" {
            out.push(p);
        }
    }
    out.sort();
    out
}

#[test]
fn oblivion_nif_kf_corpus_decodes_and_round_trips() {
    let Some(data_dir) = oblivion_data_dir() else {
        eprintln!("skipping oblivion_nif_kf_corpus_decodes_and_round_trips (NVF_OBLIVION_DATA unset)");
        return;
    };
    let schema_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../schemas/nif");
    let schema = Schema::load_dir(&schema_dir).expect("load schemas/nif");

    let bsas = official_bsas(&data_dir);
    assert!(!bsas.is_empty(), "no Oblivion BSAs found in {}", data_dir.display());

    // Optional targeted byte dump for debugging a single legacy NIF path.
    if let Ok(target) = std::env::var("NVF_OBLIVION_DUMP") {
        let target_lc = target.to_ascii_lowercase();
        for bsa_path in &bsas {
            let mut bsa = fnv_bsa::Archive::open(bsa_path).expect("open bsa");
            let found: Vec<_> = bsa
                .entries()
                .map(|e| (e.path(), e.record.clone()))
                .filter(|(p, _)| p.to_ascii_lowercase().contains(&target_lc))
                .collect();
            for (path, rec) in found {
                let data = bsa.extract(&rec).expect("extract");
                let mut cur = fnv_util::Cursor::new(&data);
                let h = fnv_nif::Header::parse(&mut cur).expect("header");
                eprintln!("DUMP {path}: ver={} uv={} bs={} nb={} header_end={:#x} len={}", version_string(h.version), h.user_version, h.bs_version(), h.num_blocks, cur.pos, data.len());
                let mut pos = cur.pos;
                for i in 0..h.num_blocks as usize {
                    let tn = h.block_type_name(i).unwrap_or_default();
                    let def = schema.block(&tn).unwrap();
                    let codec = fnv_nif::codec::Codec {
                        schema: &schema,
                        file: fnv_nif::codec::FileCtx { version: h.version, user_version: h.user_version, bs_version: h.bs_version(), strings: h.strings.as_deref() },
                        lineage: &def.lineage,
                    };
                    let mut bc = fnv_util::Cursor::new(&data[pos..]);
                    match codec.decode_fields(&def.fields, &mut bc, 0, None, &fnv_nif::codec::Path::Root(&tn)) {
                        Ok(_) => {
                            eprintln!("  [{i:2}] {tn:30} OK   start={pos:#x} size={}", bc.pos);
                            pos += bc.pos;
                        }
                        Err(e) => {
                            eprintln!("  [{i:2}] {tn:30} FAIL start={pos:#x} err={e}");
                            let end = (pos + 96).min(data.len());
                            for off in (pos..end).step_by(16) {
                                let ch = &data[off..(off + 16).min(end)];
                                let hx: Vec<_> = ch.iter().map(|b| format!("{b:02x}")).collect();
                                let asc: String = ch.iter().map(|&b| if (32..127).contains(&b) { b as char } else { '.' }).collect();
                                eprintln!("       +{:02x}: {:<47} {asc}", off - pos, hx.join(" "));
                            }
                            break;
                        }
                    }
                }
                if let Err(e) = NifFile::parse(&data, Some(&schema)) {
                    eprintln!("  parse_err: {e}");
                    let tail = data.len().saturating_sub(32);
                    let hx: Vec<_> = data[tail..].iter().map(|b| format!("{b:02x}")).collect();
                    eprintln!("  pos={pos:#x} tail({tail:#x}): {}", hx.join(" "));
                }
            }
        }
        return;
    }

    let mut total = 0usize;
    let mut passed = 0usize;
    let mut header_ok_roundtrip = 0usize;
    let mut block_reencode_ok = 0usize;
    let mut block_reencode_fail = 0usize;
    let mut by_ver: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    let mut fail_groups: BTreeMap<String, (usize, String)> = BTreeMap::new();
    let mut reencode_fail_types: BTreeMap<String, (usize, String)> = BTreeMap::new();

    let only_ver = std::env::var("NVF_OBLIVION_VER_PREFIX").ok();
    for bsa_path in &bsas {
        let mut bsa = fnv_bsa::Archive::open(bsa_path).expect("open bsa");
        let bsa_name = bsa_path.file_name().unwrap().to_string_lossy().into_owned();
        let entries: Vec<(String, fnv_bsa::FileRecord)> = bsa
            .entries()
            .map(|e| (e.path(), e.record.clone()))
            .filter(|(p, _)| {
                let lower = p.to_ascii_lowercase();
                lower.ends_with(".nif") || lower.ends_with(".kf")
            })
            .collect();

        for (path, rec) in entries {
            let data = bsa.extract(&rec).expect("extract nif/kf");
            let ver_key = {
                let mut cur = fnv_util::Cursor::new(&data);
                match fnv_nif::Header::parse(&mut cur) {
                    Ok(h) => {
                        let bs = h.bs_version();
                        format!("{} uv={} bs={}", version_string(h.version), h.user_version, bs)
                    }
                    Err(e) => {
                        let nl = data.iter().take(128).position(|&b| b == b'\n').unwrap_or(data.len().min(64));
                        let line = String::from_utf8_lossy(&data[..nl]);
                        format!("header-err({line}): {e}")
                    }
                }
            };
            if let Some(ref pref) = only_ver {
                if !ver_key.starts_with(pref.as_str()) {
                    continue;
                }
            }
            total += 1;
            let entry = by_ver.entry(ver_key.clone()).or_default();
            entry.0 += 1;

            match NifFile::parse(&data, Some(&schema)) {
                Ok(file) => {
                    passed += 1;
                    entry.1 += 1;
                    if file.rewrite(&data) == data {
                        header_ok_roundtrip += 1;
                    }
                    for i in 0..file.blocks.len() {
                        match file.reencode_block(&schema, &data, i) {
                            Ok(true) => block_reencode_ok += 1,
                            Ok(false) => {
                                block_reencode_fail += 1;
                                let tn = file.blocks[i].type_name.clone();
                                let e = reencode_fail_types.entry(tn).or_insert((0, String::new()));
                                e.0 += 1;
                                if e.1.is_empty() {
                                    e.1 = format!("{bsa_name}:{path} block {i}");
                                }
                            }
                            Err(BlockStatus::Unknown) | Err(BlockStatus::Short { .. }) | Err(BlockStatus::Error(_)) | Err(BlockStatus::Ok) => {
                                block_reencode_fail += 1;
                            }
                        }
                    }
                }
                Err(e) => {
                    let msg = e.to_string();
                    let bucket = if let Some(idx) = msg.find("): ") {
                        msg[..=idx].to_string()
                    } else if msg.len() > 80 {
                        msg[..80].to_string()
                    } else {
                        msg.clone()
                    };
                    let key = format!("{ver_key} :: {bucket}");
                    let g = fail_groups.entry(key).or_insert((0, String::new()));
                    g.0 += 1;
                    if g.1.is_empty() {
                        g.1 = format!("{bsa_name}:{path} => {msg}");
                    }
                }
            }
        }
    }

    eprintln!("=== Oblivion NIF/KF Corpus ===");
    eprintln!("total={total} passed={passed} failed={} header_roundtrip={header_ok_roundtrip}", total - passed);
    eprintln!("blocks reencode_ok={block_reencode_ok} reencode_fail={block_reencode_fail}");
    eprintln!("--- by version ---");
    for (k, (t, p)) in &by_ver {
        eprintln!("  {p:5}/{t:5}  {k}");
    }
    if !fail_groups.is_empty() {
        eprintln!("--- failures ({} buckets) ---", fail_groups.len());
        let mut items: Vec<_> = fail_groups.into_iter().collect();
        items.sort_by_key(|(_, (c, _))| std::cmp::Reverse(*c));
        for (k, (c, sample)) in items.iter().take(40) {
            eprintln!("  {c:4}x  {k}");
            eprintln!("         sample: {sample}");
        }
    }
    if !reencode_fail_types.is_empty() {
        eprintln!("--- block reencode mismatches ---");
        for (k, (c, sample)) in &reencode_fail_types {
            eprintln!("  {c:4}x  {k} ({sample})");
        }
    }
}

#[test]
fn oblivion_10_0_1_0_rigid_body_meshes_decode_cleanly() {
    let Some(data_dir) = oblivion_data_dir() else {
        eprintln!("skipping oblivion_10_0_1_0_rigid_body_meshes_decode_cleanly (NVF_OBLIVION_DATA unset)");
        return;
    };
    let schema_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../schemas/nif");
    let schema = Schema::load_dir(&schema_dir).expect("load schemas/nif");
    let bsa_path = data_dir.join("Oblivion - Meshes.bsa");
    let mut bsa = fnv_bsa::Archive::open(&bsa_path).expect("open Oblivion - Meshes.bsa");
    let targets = [
        "meshes\\clutter\\farm\\handscythe01.nif",
        "meshes\\clutter\\farm\\oar01.nif",
        "meshes\\clutter\\floorplane01.nif",
        "meshes\\architecture\\basementsections\\ungrdltraphingedoor.nif",
    ];
    let found: Vec<_> = bsa
        .entries()
        .map(|e| (e.path(), e.record.clone()))
        .filter(|(p, _)| targets.iter().any(|t| p.eq_ignore_ascii_case(t)))
        .collect();
    assert_eq!(found.len(), targets.len(), "expected all 4 10.0.1.0 rigid-body meshes");
    for (path, rec) in found {
        let data = bsa.extract(&rec).expect("extract mesh");
        let parsed = NifFile::parse(&data, Some(&schema))
            .unwrap_or_else(|e| panic!("failed to parse {path}: {e}"));
        for i in 0..parsed.blocks.len() {
            assert_eq!(
                parsed.reencode_block(&schema, &data, i),
                Ok(true),
                "block {i} ({}) of {path} did not re-encode byte-identically",
                parsed.blocks[i].type_name
            );
        }
    }
}
