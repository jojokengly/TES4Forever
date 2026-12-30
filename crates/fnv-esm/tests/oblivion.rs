use fnv_esm::decode::{decode_sub, Coverage, DecodeCtx, SubStatus};
use fnv_esm::raw::{visit_groups, visit_records, HeaderFormat, Subrecord};
use fnv_esm::{schema_dir_for, LoadOrder, Plugin, Schema};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

const OFFICIAL_DLCS: &[&str] = &[
    "DLCBattlehornCastle.esp",
    "DLCFrostcrag.esp",
    "DLCHorseArmor.esp",
    "DLCMehrunesRazor.esp",
    "DLCOrrery.esp",
    "DLCShiveringIsles.esp",
    "DLCSpellTomes.esp",
    "DLCThievesDen.esp",
    "DLCVileLair.esp",
    "Knights.esp",
];

fn schemas_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas")
}

fn find_data_dir(root: &Path) -> PathBuf {
    let sub = root.join("Data");
    if sub.is_dir() {
        sub
    } else {
        root.to_path_buf()
    }
}

fn rec20(sig: &[u8; 4], fid: u32, payload: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(20 + payload.len());
    v.extend_from_slice(sig);
    v.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    v.extend_from_slice(&0u32.to_le_bytes());
    v.extend_from_slice(&fid.to_le_bytes());
    v.extend_from_slice(&0x0102_0304u32.to_le_bytes());
    v.extend_from_slice(payload);
    v
}

fn sub(sig: &[u8; 4], data: &[u8]) -> Subrecord {
    Subrecord { sig: *sig, data: data.to_vec(), extended: false }
}

fn grp20(label: &[u8; 4], group_type: i32, stamp: u32, body: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(20 + body.len());
    v.extend_from_slice(b"GRUP");
    v.extend_from_slice(&((20 + body.len()) as u32).to_le_bytes());
    v.extend_from_slice(label);
    v.extend_from_slice(&group_type.to_le_bytes());
    v.extend_from_slice(&stamp.to_le_bytes());
    v.extend_from_slice(body);
    v
}

#[test]
fn oblivion_schema_loads_and_validates() {
    let dir = schema_dir_for(schemas_root(), HeaderFormat::Tes4);
    assert!(dir.ends_with("oblivion"));
    let schema = Schema::load_dir(&dir).expect("schemas/oblivion must load and validate");
    for sig in [
        b"APPA", b"BSGN", b"CLOT", b"FLOR", b"INGR", b"LVSP", b"PGRD", b"ROAD", b"SBSP", b"SGST",
        b"SKIL", b"SLGM",
    ] {
        assert!(schema.records.contains_key(sig), "missing Oblivion-only record {:?}", sig);
    }
    assert!(schema.common.contains_key(b"CTDA"));
    assert!(schema.common.contains_key(b"CTDT"));
    assert!(schema.common.contains_key(b"EFIT"));
    assert!(schema.common.contains_key(b"SCIT"));
}

#[test]
fn synthetic_tes4_plugin_roundtrip_and_decode() {
    let schema = Schema::load_dir(schema_dir_for(schemas_root(), HeaderFormat::Tes4)).unwrap();

    let hedr = [1.0f32.to_le_bytes(), 3i32.to_le_bytes(), 0x800u32.to_le_bytes()].concat();
    let mut file = rec20(b"TES4", 0, &fnv_esm::raw::write_subrecords(&[sub(b"HEDR", &hedr)]));

    // NPC_ with 16-byte ACBS, 12-byte AIDT, 33-byte DATA
    let npc_subs = [
        sub(b"EDID", b"TestNpc\0"),
        sub(b"ACBS", &[0u8; 16]),
        sub(b"AIDT", &[0u8; 12]),
        sub(b"DATA", &[0u8; 33]),
        sub(b"FNAM", &[0u8; 2]),
    ];
    let npc_rec = rec20(b"NPC_", 0x100, &fnv_esm::raw::write_subrecords(&npc_subs));
    file.extend_from_slice(&grp20(b"NPC_", 0, 0xCAFE_BABE, &npc_rec));

    // QUST with 24-byte CTDA and 20-byte CTDT
    let mut ctda24 = vec![0u8; 24];
    ctda24[0] = 0x20; // !=
    ctda24[8] = 14; // GetStage-ish
    let ctdt20 = vec![0u8; 20];
    let qust_subs = [
        sub(b"EDID", b"TestQust\0"),
        sub(b"CTDA", &ctda24),
        sub(b"CTDT", &ctdt20),
    ];
    let qust_rec = rec20(b"QUST", 0x200, &fnv_esm::raw::write_subrecords(&qust_subs));
    file.extend_from_slice(&grp20(b"QUST", 0, 0x1234_5678, &qust_rec));

    let plugin = Plugin::parse(&file, "Test.esp".into()).expect("parse synthetic TES4 plugin");
    assert_eq!(plugin.format, HeaderFormat::Tes4);
    assert_eq!(plugin.header.form_version, 0);
    assert_eq!(plugin.to_bytes(), file);

    let lo = LoadOrder::new(std::slice::from_ref(&plugin)).expect("load order");
    assert!(lo.exists(0x100));
    assert!(lo.exists(0x200));

    let mut ctx = DecodeCtx { schema: &schema, on_formid: None };
    visit_records(&plugin.nodes[1..], &mut |r, _| {
        for s in r.subrecords().unwrap() {
            let d = decode_sub(&r.header.sig, &s, &mut ctx);
            assert_eq!(
                d.status,
                SubStatus::Ok,
                "{}.{} failed: {:?}",
                r.sig_str(),
                s.sig_str(),
                d.error
            );
        }
    });
}

#[test]
fn oblivion_official_plugins_parse_and_schema_decode() {
    let Ok(env_root) = std::env::var("NVF_OBLIVION_DATA") else {
        eprintln!("skipping: NVF_OBLIVION_DATA not set");
        return;
    };
    let data_dir = find_data_dir(Path::new(&env_root));
    let schema = Schema::load_dir(schema_dir_for(schemas_root(), HeaderFormat::Tes4))
        .expect("schemas/oblivion load");

    let mut names = vec!["Oblivion.esm"];
    names.extend_from_slice(OFFICIAL_DLCS);

    let mut cov = Coverage::default();
    let mut missing_rec_types = BTreeSet::new();
    let mut total_recs = 0u64;
    let mut total_groups = 0u64;
    let mut saw_tamriel_ofst = false;

    for name in names {
        let path = data_dir.join(name);
        let p = Plugin::open(&path).unwrap_or_else(|e| panic!("failed to open {name}: {e}"));
        assert_eq!(p.format, HeaderFormat::Tes4, "{name} should detect as HeaderFormat::Tes4");

        let mut recs = Vec::new();
        let mut rec_count = 0u64;
        visit_records(&p.nodes, &mut |r, _| {
            rec_count += 1;
            if &r.header.sig != b"TES4" {
                if !schema.records.contains_key(&r.header.sig) {
                    missing_rec_types.insert(r.sig_str());
                }
                if name == "Oblivion.esm" && &r.header.sig == b"WRLD" && r.header.form_id == 0x0000_003C {
                    for s in r.subrecords().expect("Tamriel WRLD subrecords") {
                        if &s.sig == b"OFST" {
                            assert!(s.extended, "Tamriel WRLD.OFST should use XXXX extension");
                            assert_eq!(s.data.len(), 70_200, "Tamriel WRLD.OFST expected 70,200 bytes");
                            saw_tamriel_ofst = true;
                        }
                    }
                }
                recs.push(r);
            }
        });
        let mut grp_count = 0u64;
        visit_groups(&p.nodes, &mut |_, _| grp_count += 1);
        assert_eq!(
            p.header.num_records as i64,
            (rec_count + grp_count) as i64 - 1,
            "{name}: HEDR.num_records mismatch"
        );
        if name == "Oblivion.esm" {
            assert_eq!(rec_count, 1_167_017, "Oblivion.esm record count");
            assert_eq!(grp_count, 85_079, "Oblivion.esm group count");
            assert_eq!(p.header.num_records, 1_252_095, "Oblivion.esm HEDR.num_records");
        }
        if name == "DLCShiveringIsles.esp" {
            assert_eq!(p.file_size, 85, "DLCShiveringIsles.esp dummy size");
            assert_eq!(rec_count, 1, "DLCShiveringIsles.esp record count");
            assert_eq!(grp_count, 0, "DLCShiveringIsles.esp group count");
        }
        cov.add_records_par(&recs, &schema);
        total_recs += rec_count;
        total_groups += grp_count;
        println!(
            "parsed {name}: size={} recs={rec_count} grps={grp_count} hedr={}",
            p.file_size, p.header.num_records
        );
    }

    assert!(saw_tamriel_ofst, "did not observe Tamriel WRLD.OFST (XXXX)");
    assert!(missing_rec_types.is_empty(), "missing record types in schema: {missing_rec_types:?}");

    let report = cov.to_json(40);
    println!("OBLIVION_COVERAGE={}", serde_json::to_string_pretty(&report).unwrap());
    println!("TOTAL_RECS={total_recs} TOTAL_GROUPS={total_groups}");

    let (total_subs, ok, unknown, trailing, error) = cov.totals();
    assert_eq!(unknown, 0, "unknown subrecords remaining: {unknown}");
    assert_eq!(trailing, 0, "trailing-byte subrecords remaining: {trailing}");
    assert_eq!(error, 0, "decode errors remaining: {error}");
    assert_eq!(ok, total_subs, "expected 100% ok subrecords");
    assert!(cov.record_errors.is_empty(), "record payload errors: {:?}", cov.record_errors);
}

#[test]
fn fallout_nv_master_regression_guard() {
    let Ok(env_root) = std::env::var("NVF_FNV_DATA") else {
        eprintln!("skipping: NVF_FNV_DATA not set");
        return;
    };
    let data_dir = find_data_dir(Path::new(&env_root));
    let path = data_dir.join("FalloutNV.esm");
    let p = Plugin::open(&path).expect("FalloutNV.esm must parse");
    assert_eq!(p.format, HeaderFormat::Fallout);
    assert_eq!(schema_dir_for(schemas_root(), p.format), schemas_root().join("fnv"));
    let mut recs = 0u64;
    let mut grps = 0u64;
    visit_records(&p.nodes, &mut |_, _| recs += 1);
    visit_groups(&p.nodes, &mut |_, _| grps += 1);
    assert_eq!(p.header.num_records as i64, (recs + grps) as i64 - 1);
    println!("FNV_OK recs={recs} grps={grps} hedr={}", p.header.num_records);
}
