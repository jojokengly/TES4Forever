//! TES4 static speaker selection and legacy Fallout sweep isolation.
//! Each synthetic result requires a real caller. Contradictory speaker gates
//! must preserve both the unmatched diagnosis and the failed call.

use fnv_esm::raw::{write_subrecords, Subrecord};
use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_game::GameData;
use fnv_script::compile::{Env, FormInfo};
use fnv_script::FunctionTable;
use fnv_sim::{FormStore, RefTable};
use serde_json::Value as Json;
use std::path::Path;

const FLAG_PERSISTENT: u32 = 0x0000_0400;

fn sub(sig: &[u8; 4], data: Vec<u8>) -> Subrecord {
    Subrecord {
        sig: *sig,
        data,
        extended: false,
    }
}

fn z(s: &str) -> Vec<u8> {
    [s.as_bytes(), &[0]].concat()
}

fn rec(sig: &[u8; 4], fid: u32, flags: u32, subs: &[Subrecord]) -> Vec<u8> {
    let payload = write_subrecords(subs);
    [
        &sig[..],
        &(payload.len() as u32).to_le_bytes(),
        &flags.to_le_bytes(),
        &fid.to_le_bytes(),
        &[0; 4],
        &15u16.to_le_bytes(),
        &[0; 2],
        &payload,
    ]
    .concat()
}

fn grup(label: [u8; 4], gtype: i32, body: &[u8]) -> Vec<u8> {
    [
        &b"GRUP"[..],
        &((24 + body.len()) as u32).to_le_bytes(),
        &label,
        &gtype.to_le_bytes(),
        &[0; 8],
        body,
    ]
    .concat()
}

fn top(sig: &[u8; 4], body: &[u8]) -> Vec<u8> {
    grup(*sig, 0, body)
}

fn header(masters: &[&str], master_flag: bool) -> Vec<u8> {
    let mut subs = vec![sub(
        b"HEDR",
        [1.34f32.to_le_bytes(), 0i32.to_le_bytes(), 0x900u32.to_le_bytes()].concat(),
    )];
    for m in masters {
        subs.push(sub(b"MAST", z(m)));
        subs.push(sub(b"DATA", vec![0u8; 8]));
    }
    rec(b"TES4", 0, u32::from(master_flag), &subs)
}

fn ctda_eq(func: u16, p1: u32, value: f32) -> Subrecord {
    let mut d = vec![0u8; 28];
    d[0] = 0; // == 0x00 (Eq)
    d[4..8].copy_from_slice(&value.to_le_bytes());
    d[8..10].copy_from_slice(&func.to_le_bytes());
    d[12..16].copy_from_slice(&p1.to_le_bytes());
    // run_on = 0 (Subject) at byte 20
    sub(b"CTDA", d)
}

struct NoNames;
impl Env for NoNames {
    fn form(&self, _: &str) -> Option<FormInfo> {
        None
    }
    fn info(&self, _: u32) -> Option<FormInfo> {
        None
    }
    fn editor_id(&self, _: u32) -> Option<String> {
        None
    }
    fn local_form(&self, _: u32) -> Option<u32> {
        None
    }
    fn script_vars(&self, _: u32) -> Option<Vec<fnv_script::VarDecl>> {
        None
    }
}

fn info_result(table: &FunctionTable, src: &str) -> Vec<Subrecord> {
    let c = fnv_script::compile::compile(src, table, &NoNames, None);
    assert!(c.errors().next().is_none(), "{src}: {:?}", c.diags);
    let refs: Vec<u32> = c
        .refs
        .iter()
        .filter_map(|r| {
            if let fnv_script::unit::RefSlot::Form(f) = r {
                Some(*f)
            } else {
                None
            }
        })
        .collect();
    let mut schr = vec![0u8; 4];
    schr.extend_from_slice(&(refs.len() as u32).to_le_bytes());
    schr.extend_from_slice(&(c.bytes.len() as u32).to_le_bytes());
    schr.extend_from_slice(&[0u8; 8]);
    let mut subs = vec![
        sub(b"SCHR", schr),
        sub(b"SCDA", c.bytes),
        sub(b"SCTX", src.as_bytes().to_vec()),
    ];
    for r in refs {
        subs.push(sub(b"SCRO", r.to_le_bytes().to_vec()));
    }
    subs
}

fn build_sweep(files: Vec<(&str, Vec<u8>)>) -> Json {
    let plugins: Vec<Plugin> = files
        .into_iter()
        .map(|(n, b)| Plugin::parse(&b, n.to_string()).unwrap())
        .collect();
    let lo = LoadOrder::new(&plugins).unwrap();
    let schema = Schema::load_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join(
        if plugins[0].format == fnv_esm::HeaderFormat::Tes4 {
            "../../schemas/oblivion"
        } else {
            "../../schemas/fnv"
        },
    ))
    .unwrap();
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let table = FunctionTable::builtin().unwrap();
    let functions: Json = serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).unwrap();
    let data = GameData::build(&lo, &schema, table, &functions, &refs);
    fnv_game::sweep::sweep(&data, &forms, &refs, 5).0
}

#[test]
fn fallout_sweep_keeps_legacy_line_actor_policy() {
    let table = FunctionTable::builtin().unwrap();
    let mut p = header(&[], true);
    let race_a = 0x0000_1100;
    let fact_a = 0x0000_1200;
    let voice_a = 0x0000_1300;
    let npc_a = 0x0000_1400;
    let npc_missing_fact = 0x0000_1500;
    let cell = 0x0000_1600;
    let ref_a = 0x0000_1700;
    let dial = 0x0000_1800;

    p.extend_from_slice(&top(b"RACE", &rec(b"RACE", race_a, 0, &[sub(b"EDID", z("SynthRace"))])));
    p.extend_from_slice(&top(
        b"FACT",
        &rec(b"FACT", fact_a, 0, &[sub(b"EDID", z("SynthFaction"))]),
    ));
    p.extend_from_slice(&top(
        b"VTYP",
        &rec(b"VTYP", voice_a, 0, &[sub(b"EDID", z("SynthVoice"))]),
    ));
    p.extend_from_slice(&top(
        b"NPC_",
        &rec(
            b"NPC_",
            npc_a,
            0,
            &[
                sub(b"EDID", z("SynthSpeaker")),
                sub(b"ACBS", {
                    let mut b = vec![0u8; 24];
                    b[0] = 1; // Female bit 0
                    b
                }),
                sub(b"RNAM", race_a.to_le_bytes().to_vec()),
                sub(b"VTCK", voice_a.to_le_bytes().to_vec()),
                sub(b"SNAM", [fact_a.to_le_bytes().as_slice(), &[0, 0, 0, 0]].concat()),
            ],
        ),
    ));
    let cell_body = [
        rec(b"CELL", cell, 0, &[sub(b"EDID", z("SynthCell"))]),
        grup(
            cell.to_le_bytes(),
            6,
            &grup(
                cell.to_le_bytes(),
                8,
                &rec(
                    b"ACHR",
                    ref_a,
                    FLAG_PERSISTENT,
                    &[sub(b"NAME", npc_a.to_le_bytes().to_vec())],
                ),
            ),
        ),
    ]
    .concat();
    p.extend_from_slice(&top(
        b"CELL",
        &grup(0u32.to_le_bytes(), 2, &grup(0u32.to_le_bytes(), 3, &cell_body)),
    ));

    // These filters alone did not supply a caller to the legacy Fallout sweep.
    let mut infos = Vec::new();
    for (ifid, conds) in [
        (0x0000_2001, vec![ctda_eq(0x47, fact_a, 1.0)]), // GetInFaction
        (0x0000_2002, vec![ctda_eq(0x45, race_a, 1.0), ctda_eq(0x46, 1, 1.0)]), // GetIsRace + GetIsSex Female
        (0x0000_2003, vec![ctda_eq(0x1AB, voice_a, 1.0)]), // GetIsVoiceType
        (0x0000_2004, vec![ctda_eq(0x88, ref_a, 1.0)]),  // GetIsReference
    ] {
        let mut subs = conds;
        subs.extend(info_result(&table, "ModDisposition player 5"));
        infos.extend_from_slice(&rec(b"INFO", ifid, 0, &subs));
    }
    // A missing faction and a line without conditions also have no caller.
    let mut unmatched_subs = vec![ctda_eq(0x47, npc_missing_fact, 1.0)];
    unmatched_subs.extend(info_result(&table, "ModDisposition player 5"));
    infos.extend_from_slice(&rec(b"INFO", 0x0000_2005, 0, &unmatched_subs));

    let uncond_subs = info_result(&table, "ModDisposition player 5");
    infos.extend_from_slice(&rec(b"INFO", 0x0000_2006, 0, &uncond_subs));

    let mut dial_body = rec(b"DIAL", dial, 0, &[sub(b"EDID", z("SynthTopic"))]);
    dial_body.extend_from_slice(&grup(dial.to_le_bytes(), 7, &infos));
    p.extend_from_slice(&top(b"DIAL", &dial_body));

    let out = build_sweep(vec![("FalloutNV.esm", p)]);
    let cf = out["summary"]["problems"]["call_failed"]["scripts"]
        .as_u64()
        .unwrap_or(0);
    let um = out["summary"]["problems"]["unmatched_speaker"]["scripts"]
        .as_u64()
        .unwrap_or(0);
    assert_eq!(cf, 6, "legacy sweep only binds GetIsID or ANAM: {out}");
    assert_eq!(um, 0);
}

fn tes4_report(gates: Vec<Subrecord>, remap: bool, override_sex: bool) -> Json {
    fn record(sig: &[u8; 4], id: u32, subs: &[Subrecord]) -> Vec<u8> {
        let mut bytes = rec(sig, id, 0, subs);
        bytes.drain(20..24);
        bytes
    }
    fn group(sig: [u8; 4], kind: i32, body: &[u8]) -> Vec<u8> {
        let mut bytes = grup(sig, kind, body);
        bytes.drain(20..24);
        bytes[4..8].copy_from_slice(&((body.len() + 20) as u32).to_le_bytes());
        bytes
    }
    let header = |master: bool| {
        let mut fields = vec![sub(
            b"HEDR",
            [1f32.to_le_bytes(), 0u32.to_le_bytes(), 4096u32.to_le_bytes()].concat(),
        )];
        if !master {
            fields.extend([sub(b"MAST", z("Glass.esm")), sub(b"DATA", vec![0; 8])]);
        }
        record(b"TES4", 0, &fields)
    };
    let npc = |id, sex| {
        let mut acbs = vec![0; 16];
        acbs[0] = sex;
        record(
            b"NPC_",
            id,
            &[
                sub(b"EDID", z(&format!("Voice{id}"))),
                sub(b"FULL", z(if remap { "Verre" } else { "Glass" })),
                sub(b"ACBS", acbs),
                sub(b"RNAM", 3601u32.to_le_bytes().to_vec()),
                sub(b"SNAM", [3602u32.to_le_bytes(), [0; 4]].concat()),
            ],
        )
    };
    let mut bytes = header(true);
    bytes.extend(group(*b"RACE", 0, &record(b"RACE", 3601, &[sub(b"EDID", z("Cloud"))])));
    bytes.extend(group(*b"FACT", 0, &record(b"FACT", 3602, &[sub(b"EDID", z("Wind"))])));
    bytes.extend(group(*b"NPC_", 0, &[npc(3101, 0), npc(3102, 1)].concat()));
    bytes.extend(group(*b"ACTI", 0, &record(b"ACTI", 3103, &[sub(b"EDID", z("Lamp"))])));
    for (list, item) in [(3301, 3101u32), (3302, 3201u32)] {
        bytes.extend(group(
            *b"FLST",
            0,
            &record(b"FLST", list, &[sub(b"LNAM", item.to_le_bytes().to_vec())]),
        ));
    }
    let mut refs = Vec::new();
    for id in 3101u32..=3103 {
        refs.extend(record(
            if id == 3103 { b"REFR" } else { b"ACHR" },
            id + 100,
            &[sub(b"NAME", id.to_le_bytes().to_vec())],
        ));
    }
    let cell = 3401u32;
    let cells = [
        record(b"CELL", cell, &[sub(b"EDID", z("Court"))]),
        group(cell.to_le_bytes(), 6, &group(cell.to_le_bytes(), 8, &refs)),
    ]
    .concat();
    bytes.extend(group(*b"CELL", 0, &group([0; 4], 2, &group([0; 4], 3, &cells))));
    let mut fields = gates;
    fields.extend(info_result(
        &FunctionTable::builtin().unwrap(),
        "ModDisposition player 5",
    ));
    let topic = 3501u32;
    let body = [
        record(b"DIAL", topic, &[sub(b"EDID", z("Tide"))]),
        group(topic.to_le_bytes(), 7, &record(b"INFO", 3502, &fields)),
    ]
    .concat();
    bytes.extend(group(*b"DIAL", 0, &body));
    let mut files = Vec::new();
    if remap {
        files.push(("Before.esm", header(true)));
    }
    files.push(("Glass.esm", bytes));
    if override_sex {
        let mut patch = header(false);
        patch.extend(group(*b"NPC_", 0, &npc(3101, 1)));
        files.push(("Later.esp", patch));
    }
    build_sweep(files)
}

fn check(report: Json, matched: bool) {
    assert_eq!(report["summary"]["scripts"]["info"]["run"], 1, "{report}");
    for cause in ["unmatched_speaker", "call_failed"] {
        assert_eq!(
            report["summary"]["problems"][cause]["scripts"]
                .as_u64()
                .unwrap_or_default(),
            u64::from(!matched),
            "{report}"
        );
    }
}

#[test]
fn tes4_rejects_conflicting_and_unplaced_speakers() {
    let eq = |f, p| ctda_eq(f, p, 1.);
    for gates in [
        vec![eq(0x48, 3101), eq(0x48, 3102)],
        vec![eq(0x88, 3201), eq(0x46, 1)],
        vec![eq(0x88, 3203)],
        vec![eq(0x48, 3103)],
        vec![eq(0x88, 3999)],
        vec![sub(b"ANAM", 3101u32.to_le_bytes().to_vec()), eq(0x46, 1)],
        vec![sub(b"ANAM", 3103u32.to_le_bytes().to_vec())],
    ] {
        check(tes4_report(gates, false, false), false);
    }
}

#[test]
fn tes4_list_uses_the_actor_base_only() {
    check(tes4_report(vec![ctda_eq(0x174, 3301, 1.)], false, false), true);
    check(tes4_report(vec![ctda_eq(0x174, 3302, 1.)], false, false), false);
}

#[test]
fn tes4_speaker_gates_follow_remapping_and_winning_traits() {
    for remap in [false, true] {
        let gates = || vec![ctda_eq(0x48, 3101, 1.), ctda_eq(0x46, 1, 1.)];
        check(tes4_report(gates(), remap, false), false);
        check(tes4_report(gates(), remap, true), true);
        check(tes4_report(vec![ctda_eq(0x88, 3202, 1.)], remap, false), true);
        check(
            tes4_report(vec![sub(b"ANAM", 3101u32.to_le_bytes().to_vec())], remap, false),
            true,
        );
    }
}

#[test]
fn tes4_filtered_speakers_respect_or_groups_and_absence() {
    check(tes4_report(vec![], false, false), false);
    check(
        tes4_report(
            vec![ctda_eq(0x47, 3602, 1.), ctda_eq(0x45, 3601, 1.), ctda_eq(0x46, 1, 1.)],
            true,
            false,
        ),
        true,
    );
    let mut either = ctda_eq(0x48, 3101, 1.);
    either.data[0] |= 1;
    check(
        tes4_report(
            vec![either, ctda_eq(0x48, 3102, 1.), ctda_eq(0x46, 1, 1.)],
            false,
            false,
        ),
        true,
    );
}
