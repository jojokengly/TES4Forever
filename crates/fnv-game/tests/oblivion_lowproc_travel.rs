use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_game::data::GameData;
use fnv_game::game::{Game, GameConfig, GameSnapshot};
use fnv_script::FunctionTable;
use fnv_sim::{FormId, FormStore, RefTable, SimConfig, World};
use std::path::Path;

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
fn build_env_from_plugins(tes4: bool, plugins: Vec<Plugin>) -> (GameData, FormStore, RefTable) {
    build_env_with_trace(tes4, plugins, false)
}

fn build_env_with_trace(tes4: bool, plugins: Vec<Plugin>, trace: bool) -> (GameData, FormStore, RefTable) {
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
    let build = if trace { GameData::build_tracing_idles } else { GameData::build };
    let data = build(&lo, &schema, table, &fns, &refs);
    (data, forms, refs)
}

#[derive(Clone, Copy, Default)]
struct Case {
    companion: Option<u8>,
    navigation: bool,
    long_edge: Option<&'static str>,
    portal: bool,
    interior_peer: bool,
    sleep: bool,
    seam: Option<&'static str>,
    wall: Option<f32>,
    editor: bool,
    find_actor: bool,
    meeting: bool,
    follow_base: bool,
    shift: u32,
    rename: bool,
    fallout: bool,
    prefix: bool,
    patch: Option<&'static str>,
    // Extra idle residents that sort before the traveller.
    filler: u32,
    travelling_filler: bool,
    // Extra dead-end doors placed in source cell to test EDGE_BUDGET parity.
    dead_end_doors: u32,
    // Nearer dead-end sibling space D with N outgoing doors to sink X, alongside farther Q -> G.
    nearer_dead_end_sibling_doors: u32,
}

fn fixture(c: Case, run: impl FnOnce(&mut Game<'_>, &dyn Fn(u32) -> FormId)) {
    let tes4 = !c.fallout;
    let raw = |i: u32| 0x6000 + c.shift + i;
    let id = |i| FormId(raw(i) | (u32::from(c.prefix) << 24));
    let mut plugins = Vec::new();
    if c.prefix {
        plugins.push(Plugin::parse(&tes4_header(tes4, &[]), "Prior.esm".into()).unwrap());
    }
    for patch in [false, true] {
        if patch && c.patch.is_none() {
            break;
        }
        let mut bytes = tes4_header(tes4, if patch { &["Source.esm"] } else { &[] });
        let flag = |kind: &str| patch && c.patch == Some(kind);
        let r = |tag: &[u8; 4], i, flags, body: &[u8]| rec(tag, raw(i), flags, body, tes4);
        let label = |i| {
            sub(
                b"EDID",
                format!("{}{i}\0", if c.rename { "Bleu" } else { "Ochre" }).as_bytes(),
            )
        };
        let mut globals = vec![];
        for (n, (key, v)) in [
            ("GameYear", 11f32),
            ("GameMonth", 2.),
            ("GameDay", 4.),
            ("GameDaysPassed", 3.),
            ("GameHour", if c.editor { 7.983333 } else { 22.9 }),
        ]
        .into_iter()
        .enumerate()
        {
            globals.extend(r(
                b"GLOB",
                100 + n as u32,
                0,
                &[
                    sub(b"EDID", format!("{key}\0").as_bytes()),
                    sub(b"FNAM", b"f"),
                    sub(b"FLTV", &v.to_le_bytes()),
                ]
                .concat(),
            ));
        }
        bytes.extend(grup_top(b"GLOB", &globals, tes4));
        let mut acbs = [0; 16];
        if flag("no_low") {
            acbs[..4].copy_from_slice(&32u32.to_le_bytes());
        }
        let mut actor = [label(1), sub(b"ACBS", &acbs)].concat();
        if tes4 {
            let scda = build_blocks_scda(&[(fnv_game::game::event::ON_PACKAGE_DONE, vec![])]);
            bytes.extend(grup_top(
                b"SCPT",
                &scpt_rec(raw(7), "TripCounter", &scda, &[], true),
                true,
            ));
            if !flag("no_script") {
                actor.extend(sub(b"SCRI", &raw(7).to_le_bytes()));
            }
        }
        if c.editor {
            bytes.extend(grup_top(b"FACT", &r(b"FACT", 8, 0, &label(8)), tes4));
            if !flag("outsider") && !flag("key_only") && !flag("no_key") && !flag("key") {
                actor.extend(sub(b"SNAM", &[raw(8).to_le_bytes(), [1, 0, 0, 0]].concat()));
            }
        }
        if flag("priority") {
            actor.extend(sub(b"PKID", &raw(6).to_le_bytes()));
        }
        actor.extend(sub(b"PKID", &raw(5).to_le_bytes()));
        if c.editor && !flag("priority") {
            actor.extend(sub(b"PKID", &raw(6).to_le_bytes()));
        }
        let mut idle = r(b"NPC_", 14, 0, &label(14));
        if c.follow_base && !patch {
            idle.extend(rec(b"NPC_", FormId::PLAYER_BASE.0, 0, &label(100), tes4));
        }
        bytes.extend(grup_top(b"NPC_", &[r(b"NPC_", 1, 0, &actor), idle].concat(), tes4));
        for (sig, i) in [(b"DOOR", 2), (b"STAT", 3), (b"KEYM", 4)] {
            let mut def = label(i);
            if i == 2 && flag("script") {
                def.extend(sub(b"SCRI", &raw(99).to_le_bytes()));
            }
            bytes.extend(grup_top(sig, &r(sig, i, 0, &def), tes4));
        }
        if c.sleep {
            let mut body=label(15);
            let mask = if flag("sit") { 0x4000_0008u32 } else if flag("mask") { 0x8000_0001 } else { 0x8000_0008 };
            body.extend(sub(b"MNAM",&mask.to_le_bytes()));
            if flag("scripted") { body.extend(sub(b"SCRI",&raw(7).to_le_bytes())); }
            bytes.extend(grup_top(b"FURN", &r(b"FURN",15,0,&body),tes4));
        }
        if c.meeting && tes4 && c.patch != Some("no_opener") {
            let quest = r(b"QUST", 81, 0, &[label(81), sub(b"DATA", &[1, 50])].concat());
            bytes.extend(grup_top(b"QUST", &quest, true));
            let mut topics = vec![];
            for (i, name, ty) in [(82, "HELLO", 1), (84, "GREETING", 0)] {
                let topic = r(b"DIAL", i, 0, &[
                    sub(b"EDID", format!("{name}\0").as_bytes()), sub(b"DATA", &[ty]),
                ].concat());
                let result = if flag("replace") {
                    // Compiled AddScriptPackage with one SCRO argument.
                    let mut header = [0u8; 20];
                    header[4..8].copy_from_slice(&1u32.to_le_bytes());
                    let call = [0x97, 0x10, 5, 0, 1, 0, b'r', 1, 0];
                    header[8..12].copy_from_slice(&(call.len() as u32).to_le_bytes());
                    [sub(b"SCHR", &header), sub(b"SCDA", &call), sub(b"SCRO", &raw(6).to_le_bytes())].concat()
                } else { vec![] };
                let line = r(b"INFO", i+1, if flag("withdraw") {32} else {0}, &[
                    sub(b"DATA", &[ty, 0, 0]), sub(b"QSTI", &raw(81).to_le_bytes()),
                    sub(b"TRDT", &[0;16]), sub(b"NAM1", if c.rename { b"Salut\0" } else { b"Ready\0" }), result,
                ].concat());
                topics.extend(topic);
                topics.extend(grup_children(raw(i), 7, &line, true));
            }
            bytes.extend(grup_top(b"DIAL", &topics, true));
        }
        let pack = |i, kind, hour| {
            let find = i == 5 && c.find_actor;
            let meeting = i == 5 && c.meeting;
            let follow = c.follow_base && i == 5;
            let kind = if let Some(ty) = c.companion.filter(|_| i == 5) {
                ty
            } else if follow {
                1
            } else if meeting {
                9
            } else if find {
                0
            } else {
                kind
            };
            let mut loc = [0; 12];
            loc[4..8].copy_from_slice(&raw(21).to_le_bytes());
            let mut pkdt = [0, 0, 0, 0, kind, 0, 0, 0];
            if c.portal && flag("mandatory") { pkdt[0] = 4; }
            if c.sleep && i==5 {
                pkdt[4]=4;
                loc[4..8].copy_from_slice(&raw(30).to_le_bytes());
                if flag("other_kind") { loc[0]=4; }
            }
            if c.navigation && find {
                loc[8..].copy_from_slice(&32u32.to_le_bytes());
                if flag("mandatory") { pkdt[0] = 4; }
            }
            if i == 5 && flag("live_player") {
                loc[4..8].copy_from_slice(&FormId::PLAYER_REF.0.to_le_bytes());
                loc[8..].copy_from_slice(&12i32.to_le_bytes());
            }
            if i == 5 && flag("origin") {
                loc = [0; 12];
                loc[0] = 3;
            }
            if i == 5 && flag("negative_radius") {
                loc[0] = 3;
                loc[8..].copy_from_slice(&(-1i32).to_le_bytes());
            }
            if meeting && flag("wide") {
                loc[8..].copy_from_slice(&500i32.to_le_bytes());
            }
            let mut duration = 4;
            let mut start = hour;
            if c.editor {
                start = if i == 5 || flag("priority") { 8 } else { 20 };
                duration = 12;
                loc = [0; 12];
                loc[0] = 3; // NearEditor
                if i == 5 {
                    let flags = if flag("service_only") { 1u32 } else { 0x311 };
                    pkdt[..4].copy_from_slice(&flags.to_le_bytes());
                }
            }
            r(
                b"PACK",
                i,
                if i == 5 && flag("package") { 32 } else { 0 },
                &[
                    label(i),
                    sub(b"PKDT", &pkdt),
                    if i == 5 && c.companion == Some(1) {
                        Vec::new()
                    } else {
                        sub(if find || (c.sleep && flag("target_only")) { b"PTDT" } else { b"PLDT" }, &loc)
                    },
                    if i == 5 && c.companion.is_some() {
                        let spacing = if flag("zero") { 0u32 } else if c.portal && flag("player") { 200u32 } else if flag("short_leash") { 8u32 } else { 16 };
                        let other = if flag("self") {
                            raw(20)
                        } else if flag("absent_other") {
                            raw(30)
                        } else if flag("player") {
                            FormId::PLAYER_REF.0
                        } else {
                            raw(29)
                        };
                        sub(b"PTDT", &[[0; 4], other.to_le_bytes(), spacing.to_le_bytes()].concat())
                    } else if follow {
                        let base = if flag("other") { raw(14) } else { FormId::PLAYER_BASE.0 };
                        sub(b"PTDT", &[1u32.to_le_bytes(), base.to_le_bytes(), [0; 4]].concat())
                    } else if meeting {
                        sub(
                            b"PTDT",
                            &[
                                [0; 4],
                                FormId::PLAYER_REF.0.to_le_bytes(),
                                (if flag("zero_player") { 0u32 } else { 100 }).to_le_bytes(),
                            ]
                            .concat(),
                        )
                    } else {
                        vec![]
                    },
                    sub(b"PSDT", &[255, 255, 0, start, duration, 0, 0, 0]),
                ]
                .concat(),
            )
        };
        bytes.extend(grup_top(
            b"PACK",
            &[
                pack(5, 6, if flag("hours") { 7 } else { 23 }),
                pack(6, 5, 23),
            ]
            .concat(),
            tes4,
        ));
        let placed = |i, base, x: f32, to: u32| {
            let mut v = [0; 24];
            v[..4].copy_from_slice(&x.to_le_bytes());
            if c.editor && i == 20 {
                v[20..].copy_from_slice(&1.25f32.to_le_bytes());
            }
            let mut body = [
                label(i),
                sub(b"NAME", &raw(base).to_le_bytes()),
                sub(b"DATA", &v),
            ]
            .concat();
            if c.sleep && i==30 && flag("owner") {
                body.extend(sub(b"XOWN",&raw(14).to_le_bytes()));
            }
            if flag("parent") && i == 22 {
                body.extend(sub(b"XAPD", &[1]));
            }
            if to != 0 && !(flag("broken") && i == 22) {
                let mut dest = [0; 28];
                dest[..4].copy_from_slice(&raw(to).to_le_bytes());
                dest[4..8].copy_from_slice(
                    &(if i == 22 {
                        450f32
                    } else if flag("multi") && i == 23 {
                        470f32
                    } else {
                        80f32
                    })
                    .to_le_bytes(),
                );
                body.extend(sub(b"XTEL", &dest));
            }
            if c.editor && (i == 22 || (i == 23 && flag("paired"))) {
                let mut lock = [0; 12];
                lock[0] = if flag("key_only") || flag("no_key") { 255 } else { 62 };
                lock[4..8].copy_from_slice(&raw(4).to_le_bytes());
                body.extend(sub(b"XLOC", &lock));
                body.extend(sub(b"XOWN", &raw(8).to_le_bytes()));
            }
            if i == 23 && (flag("lock") || flag("detour")) {
                let mut lock = [0; 12];
                lock[0] = 100;
                lock[4..8].copy_from_slice(&raw(4).to_le_bytes());
                body.extend(sub(b"XLOC", &lock));
            }
            let flags = if (flag("off") && i == 22) || (flag("partner") && i == 23) {
                0x800
            } else if (flag("missing") && i == 23) || (flag("target") && i == 21) {
                32
            } else {
                0
            };
            r(if base == 1 { b"ACHR" } else { b"REFR" }, i, flags, &body)
        };
        let cell = |i, body: Vec<u8>, inside: bool| {
            [
                r(
                    b"CELL",
                    i,
                    0,
                    &[label(i), sub(b"DATA", &[inside as u8])].concat(),
                ),
                grup_children(raw(i), 6, &grup_children(raw(i), 8, &body, tes4), tes4),
            ]
            .concat()
        };
        let multi = flag("multi");
        let alternate = flag("detour");
        let mut source = [
            placed(20, 1, 0., 0),
            placed(22, 2, 90., if multi { 25 } else { 23 }),
        ]
        .concat();
        if c.companion.is_some() {
            let mut pos = [0; 24];
            pos[..4].copy_from_slice(&12f32.to_le_bytes());
            source.extend(r(b"ACHR", 29, 0, &[sub(b"NAME", &raw(14).to_le_bytes()), sub(b"DATA", &pos)].concat()));
        }
        if c.sleep { source.extend(placed(30,15,84.,0)); }
        if flag("second") {
            source.extend(placed(28, 1, 12., 0));
        }
        if !patch {
            for k in 0..c.filler {
                let body = [
                    sub(b"NAME", &raw(if c.travelling_filler { 1 } else { 14 }).to_le_bytes()),
                    sub(b"DATA", &[0; 24]),
                ]
                .concat();
                source.extend(rec(b"ACHR", 0x4000 + k, 0, &body, tes4));
            }
        }
        if alternate {
            source.extend(placed(26, 2, 180., 27));
        }
        let mut dead_end_cell_body = Vec::new();
        if !patch && c.dead_end_doors > 0 {
            let partner_id = 0x50000u32;
            let mut partner_body = [
                sub(b"NAME", &raw(2).to_le_bytes()),
                sub(b"DATA", &[0; 24]),
            ]
            .concat();
            let mut p_dest = [0; 28];
            p_dest[..4].copy_from_slice(&0x50001u32.to_le_bytes());
            partner_body.extend(sub(b"XTEL", &p_dest));
            dead_end_cell_body.extend(rec(b"REFR", partner_id, 0, &partner_body, tes4));
            for k in 0..c.dead_end_doors {
                let mut body = [
                    sub(b"NAME", &raw(2).to_le_bytes()),
                    sub(b"DATA", &[0; 24]),
                ]
                .concat();
                let mut dest = [0; 28];
                dest[..4].copy_from_slice(&partner_id.to_le_bytes());
                body.extend(sub(b"XTEL", &dest));
                source.extend(rec(b"REFR", 0x50001 + k, 0, &body, tes4));
            }
        }
        let mut cells = cell(10, source, true);
        if !dead_end_cell_body.is_empty() {
            cells.extend(cell(14, dead_end_cell_body, true));
        }
        if multi {
            cells.extend(cell(
                13,
                [placed(25, 2, 430., 22), placed(26, 2, 480., 23)].concat(),
                true,
            ));
        }
        if !patch && c.nearer_dead_end_sibling_doors > 0 {
            // Re-build S (cell 10) with two exits: nearer D (x=40 -> cell 15) and farther Q (x=120 -> cell 16).
            // D has `nearer_dead_end_sibling_doors` exits to dead-end sink X (cell 17); Q has 1 exit to goal cell 11.
            let s_body = [
                placed(20, 1, 0., 0),
                placed(30, 2, 40., 31),  // nearer exit S -> D
                placed(22, 2, 120., 25), // farther exit S -> Q
            ]
            .concat();
            let sink_partner = 0x60000u32;
            let mut sink_partner_body = [
                sub(b"NAME", &raw(2).to_le_bytes()),
                sub(b"DATA", &[0; 24]),
            ]
            .concat();
            let mut sp_dest = [0; 28];
            sp_dest[..4].copy_from_slice(&0x60001u32.to_le_bytes());
            sink_partner_body.extend(sub(b"XTEL", &sp_dest));
            let sink_body = rec(b"REFR", sink_partner, 0, &sink_partner_body, tes4);

            // Dead-end sibling D (cell 15): arrival door 31 (no XTEL so it doesn't add an extra exit)
            // plus `nearer_dead_end_sibling_doors` exits to sink X!
            let mut d_body = placed(31, 2, 0., 0);
            for k in 0..c.nearer_dead_end_sibling_doors {
                let mut body = [
                    sub(b"NAME", &raw(2).to_le_bytes()),
                    sub(b"DATA", &[0; 24]),
                ]
                .concat();
                let mut dest = [0; 28];
                dest[..4].copy_from_slice(&sink_partner.to_le_bytes());
                body.extend(sub(b"XTEL", &dest));
                d_body.extend(rec(b"REFR", 0x60001 + k, 0, &body, tes4));
            }
            // Route sibling Q (cell 16): arrival door 25 (no XTEL) + 1 exit door 26 -> goal door 23!
            let q_body = [placed(25, 2, 0., 0), placed(26, 2, 50., 23)].concat();

            cells = [
                cell(10, s_body, true),
                cell(15, d_body, true),
                cell(16, q_body, true),
                cell(17, sink_body, true),
            ]
            .concat();
        }
        let exterior = cell(
            11,
            [
                placed(
                    23,
                    2,
                    420.,
                    if multi || c.nearer_dead_end_sibling_doors > 0 {
                        26
                    } else {
                        22
                    },
                ),
                placed(21, if c.find_actor { 1 } else { 3 }, 540., 0),
                if alternate {
                    placed(27, 2, 625., 26)
                } else {
                    vec![]
                },
            ]
            .concat(),
            c.interior_peer,
        );
        if c.interior_peer {
            cells.extend_from_slice(&exterior);
        }
        bytes.extend(grup_top(b"CELL", &cells, tes4));
        let exterior = if c.interior_peer {
            vec![]
        } else if c.portal {
            grup_children(0, 4, &grup_children(0, 5, &exterior, tes4), tes4)
        } else { exterior };
        bytes.extend(grup_top(
            b"WRLD",
            &[
                r(b"WRLD", 12, 0, &label(12)),
                grup_children(raw(12), 1, &exterior, tes4),
            ]
            .concat(),
            tes4,
        ));
        plugins.push(
            Plugin::parse(
                &bytes,
                if patch { "Change.esp" } else { "Source.esm" }.into(),
            )
            .unwrap(),
        );
    }
    let (mut data, forms, mut refs) = build_env_from_plugins(tes4, plugins);
    if let Some(mode) = c.seam {
        refs.cell_world.insert(id(10), id(12));
        refs.world_grid.insert(id(12), [((-1, 0), id(10)), ((0, 0), id(11))].into());
        data.headless_navigation = Some(std::sync::Arc::new(seams::floor(id(10), id(11), mode)));
    } else if c.sleep {
        data.headless_navigation=Some(std::sync::Arc::new(sleep_package::Room(TestFloor::new(id(10),c.wall,0.),c.patch)));
    } else if c.portal {
        if c.meeting {
            // A persistent cell in the same world stores the meeting marker.
            refs.cell_world.insert(id(13), id(12));
        }
        if !c.interior_peer {
            assert_eq!(refs.exterior_cell_at(id(11), [450., 0., 0.]), Some(id(11)));
        }
        let mut other = TestFloor::new(id(11), None, 0.);
        for p in &mut other.grid.points {
            p.pos[0] += 450.;
        }
        let mut middle = TestFloor::new(id(13), None, 0.);
        for p in &mut middle.grid.points { p.pos[0] += 450.; }
        data.headless_navigation = Some(std::sync::Arc::new(PortalFloor(TestFloor::new(id(10), c.wall, 0.), other, c.patch, middle)));
    } else if c.navigation {
        let mut floor = TestFloor::new(id(10), c.wall, 0.);
        if let Some(mode) = c.long_edge {
            edge_floor(&mut floor, mode);
        }
        if c.patch == Some("rotate") {
            for node in &mut floor.grid.points {
                node.pos.swap(0, 1);
            }
        }
        floor.grid.ref_links.push(fnv_world::pathgrid::PathGridRefLink {
            reference: id(22).0, points: vec![1],
        });
        if c.patch == Some("origin") {
            floor.grid.adjacency = vec![vec![1], vec![0, 2], vec![1]];
        }
        data.headless_navigation = Some(std::sync::Arc::new(floor));
    }
    let mut game = Game::new(
        &data,
        World::new(&forms, &refs, SimConfig::default()),
        config(),
    );
    assert_eq!(game.is_oblivion(), tes4);
    assert_eq!(game.cell_of(id(20)), Some(id(10)));
    if c.interior_peer {
        assert_eq!(refs.world_of(id(11)), None);
    } else if tes4 {
        assert_eq!(refs.cell_world.get(&id(11)), Some(&id(12)));
    }
    if c.meeting && tes4 && c.patch != Some("no_opener") { game.start_quest(id(81)); }
    run(&mut game, &id)
}

fn config() -> GameConfig {
    GameConfig {
        package_interval: Some(1.),
        ..Default::default()
    }
}
fn advance(g: &mut Game<'_>, hours: f64) {
    g.world.advance_hours(hours).unwrap();
    g.choose_packages_now();
}

#[test]
fn overnight_travel_uses_the_exit_before_the_marker() {
    for case in [
        Case::default(),
        Case {
            rename: true,
            shift: 200,
            prefix: true,
            ..Default::default()
        },
    ] {
        fixture(case, |g, id| {
            let player = g.cell_of(FormId::PLAYER_REF);
            g.choose_packages_now();
            assert!(g
                .extra
                .get(&id(20))
                .and_then(|e| e.current_package)
                .is_none());
            advance(g, 1.1);
            assert_eq!(g.package_list(id(20)), vec![id(5)]);
            assert_eq!(
                g.check_package(id(20), id(5)),
                fnv_game::package::PackageCheck::Valid
            );
            assert_eq!(
                g.extra.get(&id(20)).and_then(|e| e.current_package),
                Some(id(5))
            );
            assert_eq!(g.cell_of(id(20)), Some(id(10)));
            advance(g, 0.25);
            assert_eq!(g.cell_of(id(20)), Some(id(11)));
            assert_eq!(g.world.peek(id(20)).unwrap().pos[0], 450.);
            assert!(!g.extra.get(&id(20)).unwrap().package_goal_met);
            let save: GameSnapshot =
                serde_json::from_slice(&serde_json::to_vec(&g.snapshot()).unwrap()).unwrap();
            let w = World::restore(g.world.forms, g.world.placed, &save.sim).unwrap();
            let mut cold = Game::restore(g.data, w, config(), &save).unwrap();
            advance(&mut cold, 0.25);
            assert_eq!(cold.world.peek(id(20)).unwrap().pos[0], 540.);
            assert!(cold.extra.get(&id(20)).unwrap().package_goal_met);
            let done = cold.extra.get(&id(20)).unwrap().package_goal_met_at;
            cold.time += 2.;
            advance(&mut cold, 0.25);
            assert_eq!(cold.extra.get(&id(20)).unwrap().package_goal_met_at, done);
            assert_eq!(cold.cell_of(FormId::PLAYER_REF), player);
            assert_eq!(cold.events.iter().filter(|e|matches!(&e.kind,fnv_game::trace::EventKind::BlockRun {on:Some(who),..} if *who==id(20))).count(),1);
        });
    }
}

#[test]
fn winning_overrides_and_missing_inputs_defer() {
    for patch in [
        "off", "partner", "lock", "no_low", "missing", "target", "package", "hours", "priority",
        "script", "parent", "broken",
    ] {
        fixture(
            Case {
                patch: Some(patch),
                ..Default::default()
            },
            |g, id| {
                if patch == "no_low" {
                    assert!(g.no_low_level_processing(id(20)));
                }
                if patch == "lock" {
                    assert!(g.world.locked_against(id(20), id(22)));
                }
                advance(g, 1.1);
                advance(g, 0.5);
                assert_eq!(g.cell_of(id(20)), Some(id(10)), "{patch}");
                assert!(
                    !g.extra.get(&id(20)).is_some_and(|e| e.package_goal_met),
                    "{patch}"
                );
            },
        );
    }
}

#[test]
fn residency_and_live_actor_gates_cancel_departure() {
    for gate in [
        "dead",
        "disabled",
        "restrained",
        "unconscious",
        "combat",
        "loaded",
        "ai_off",
        "closed",
        "moved",
        "locked",
        "script-package",
    ] {
        fixture(Case::default(), |g, id| {
            advance(g, 1.1);
            let actor = id(20);
            match gate {
                "dead" => g.extra.entry(actor).or_default().dead = true,
                "disabled" => g.world.set_enabled(actor, false).unwrap(),
                "restrained" => g.extra.entry(actor).or_default().restrained = true,
                "unconscious" => g.extra.entry(actor).or_default().unconscious = true,
                "combat" => {
                    assert!(g.start_combat(actor, FormId::PLAYER_REF));
                }
                "loaded" => {
                    g.loaded_cells.insert(id(10));
                }
                "ai_off" => g.extra.entry(actor).or_default().ai_off = true,
                "closed" => {
                    g.oblivion_world.gates.closed_gates.insert(id(23));
                }
                "moved" => g
                    .set_actor_place(actor, Some(id(10)), [17., 0., 0.], 0.)
                    .unwrap(),
                "locked" => g.world.lock(id(23), Some(90)).unwrap(),
                "script-package" => g.extra.entry(actor).or_default().script_package = Some(id(6)),
                _ => unreachable!(),
            }
            advance(g, 0.5);
            assert_eq!(g.cell_of(actor), Some(id(10)), "{gate}");
            assert!(!g.extra.get(&actor).unwrap().package_goal_met, "{gate}");
        });
    }
}

#[test]
fn matching_key_and_newly_enabled_resident_use_tick() {
    fixture(
        Case {
            patch: Some("lock"),
            ..Default::default()
        },
        |g, id| {
            let actor = id(20);
            g.world.set_enabled(actor, false).unwrap();
            advance(g, 1.1);
            assert!(!g
                .extra
                .get(&actor)
                .is_some_and(|e| e.current_package.is_some()));
            g.world.set_enabled(actor, true).unwrap();
            g.world.add_item(actor, id(4), 1).unwrap();
            assert!(!g.world.locked_against(actor, id(22)));
            g.tick();
            assert_eq!(
                g.extra.get(&actor).and_then(|e| e.current_package),
                Some(id(5))
            );
            g.world.advance_hours(0.5).unwrap();
            g.time += 2.;
            g.tick();
            assert_eq!(g.cell_of(actor), Some(id(11)));
            g.loaded_cells.insert(id(11));
            advance(g, 0.5);
            assert_eq!(g.world.peek(actor).unwrap().pos[0], 450.);
        },
    );
}

#[test]
fn fallout_header_never_adds_an_unloaded_package_candidate() {
    fixture(
        Case {
            fallout: true,
            ..Default::default()
        },
        |g, id| {
            assert!(!g.package_list(id(20)).is_empty());
            advance(g, 1.1);
            advance(g, 0.5);
            assert_eq!(g.cell_of(id(20)), Some(id(10)));
            assert!(g.extra.get(&id(20)).is_none());
        },
    );
}

#[test]
fn directed_hops_do_not_ping_pong_or_skip_a_space() {
    fixture(
        Case {
            patch: Some("multi"),
            ..Default::default()
        },
        |g, id| {
            advance(g, 1.1);
            for expected in [13, 11, 11] {
                advance(g, 0.25);
                assert_eq!(g.cell_of(id(20)), Some(id(expected)));
            }
            assert!(g.extra.get(&id(20)).unwrap().package_goal_met);
        },
    );
}

#[test]
fn locked_near_exit_does_not_hide_an_authorized_alternative() {
    fixture(
        Case {
            patch: Some("detour"),
            ..Default::default()
        },
        |g, id| {
            assert!(g.world.locked_against(id(20), id(22)));
            advance(g, 1.1);
            advance(g, 0.25);
            assert_eq!(g.cell_of(id(20)), Some(id(11)));
            assert_eq!(g.world.peek(id(20)).unwrap().pos[0], 80.);
        },
    );
}

#[test]
fn independent_residents_and_clock_boundaries() {
    fixture(
        Case {
            patch: Some("second"),
            prefix: true,
            shift: 700,
            rename: true,
            ..Default::default()
        },
        |g, id| {
            let other = id(28);
            g.extra.entry(other).or_default().restrained = true;
            g.choose_packages_now();
            advance(g, 0.3);
            advance(g, 0.0);
            assert_eq!(g.cell_of(id(20)), Some(id(10)));
            advance(g, 0.1);
            assert_eq!(g.cell_of(id(20)), Some(id(11)));
            assert_eq!(g.cell_of(other), Some(id(10)));
            g.extra.entry(other).or_default().restrained = false;
            advance(g, 0.2);
            advance(g, 5.0);
            assert_eq!(g.cell_of(other), Some(id(10)));
            advance(g, 19.);
            advance(g, 0.1);
            assert_eq!(g.cell_of(other), Some(id(11)));
        },
    );
}

#[test]
fn newly_loaded_source_hands_off_even_between_ticks() {
    fixture(Case::default(), |g, id| {
        advance(g, 1.1);
        assert!(g.extra.get(&id(20)).unwrap().low_trip.is_some());
        g.set_loaded([id(10)].into_iter().collect());
        assert!(g.extra.get(&id(20)).unwrap().low_trip.is_none());
        advance(g, 0.5);
        assert_eq!(g.cell_of(id(20)), Some(id(10)));
    });
}

#[test]
fn cold_index_covers_residents_beyond_one_scan_batch() {
    // More idle residents than several scan batches sort ahead of the traveller.
    fixture(
        Case {
            filler: 600,
            ..Default::default()
        },
        |g, id| {
            g.choose_packages_now();
            advance(g, 1.1);
            advance(g, 0.25);
            assert_eq!(g.cell_of(id(20)), Some(id(11)));
            assert_eq!(g.world.peek(id(20)).unwrap().pos[0], 450.);
        },
    );
}

#[test]
fn edge_budget_parity_at_and_above_cap() {
    // 4095 dead-end exits + 1 direct exit == 4096 (exact EDGE_BUDGET): must succeed.
    fixture(
        Case {
            dead_end_doors: 4095,
            ..Default::default()
        },
        |g, id| {
            g.choose_packages_now();
            advance(g, 1.1);
            advance(g, 0.25);
            assert_eq!(
                g.cell_of(id(20)),
                Some(id(11)),
                "4096 total exits from origin must stay within EDGE_BUDGET"
            );
        },
    );
    // 4096 dead-end exits + 1 direct exit == 4097 (> EDGE_BUDGET): must exhaust budget,
    // matching exact unindexed scan accounting.
    fixture(
        Case {
            dead_end_doors: 4096,
            ..Default::default()
        },
        |g, id| {
            g.choose_packages_now();
            advance(g, 1.1);
            advance(g, 0.25);
            assert_eq!(
                g.cell_of(id(20)),
                Some(id(10)),
                "4097 total exits from origin must hit EDGE_BUDGET and stay in origin cell"
            );
        },
    );
}

#[test]
fn edge_budget_parity_across_nearer_dead_end_sibling() {
    // T94-C2 M6: S has 2 exits -> nearer dead-end sibling D (4093 vs 4094 exits to sink X)
    // and farther sibling Q (1 exit to goal G).
    // With D = 4093: S(2) + D(4093) + Q(1) = 4096 == EDGE_BUDGET -> succeeds and reaches Q/G!
    fixture(
        Case {
            nearer_dead_end_sibling_doors: 4093,
            ..Default::default()
        },
        |g, id| {
            g.choose_packages_now();
            advance(g, 1.1);
            advance(g, 0.25);
            assert_eq!(
                g.cell_of(id(20)),
                Some(id(16)),
                "S(2) + D(4093) + Q(1) = 4096 must stay within EDGE_BUDGET and cross S -> Q"
            );
            advance(g, 0.5);
            assert_eq!(
                g.cell_of(id(20)),
                Some(id(11)),
                "second hop must complete Q -> G"
            );
        },
    );
    // With D = 4094: S(2) + D(4094) + Q(1) = 4097 > EDGE_BUDGET -> base charges S=2, D=4094,
    // then fails on Q's exit with `edge budget`. Candidate must match exact failure!
    fixture(
        Case {
            nearer_dead_end_sibling_doors: 4094,
            ..Default::default()
        },
        |g, id| {
            g.choose_packages_now();
            advance(g, 1.1);
            advance(g, 0.5);
            assert_eq!(
                g.cell_of(id(20)),
                Some(id(10)),
                "S(2) + D(4094) + Q(1) = 4097 must exhaust EDGE_BUDGET on Q and stay in S"
            );
        },
    );
}

#[test]
fn t97_find_live_actor_and_winning_door() {
    for patch in [None, Some("lock"), Some("target"), Some("package")] {
        fixture(
            Case {
                find_actor: true,
                prefix: true,
                rename: true,
                shift: 320,
                patch,
                ..Default::default()
            },
            |g, id| {
                g.choose_packages_now();
                advance(g, 1.1);
                // Turning and walking within the destination does not restart the door leg.
                if patch != Some("target") {
                    g.set_actor_place(id(21), Some(id(11)), [580., 0., 0.], 1.)
                        .unwrap();
                }
                advance(g, 0.25);
                assert_eq!(
                    g.cell_of(id(20)),
                    Some(id(if patch.is_none() { 11 } else { 10 })),
                    "{patch:?}"
                );
                if patch.is_none() {
                    assert_eq!(g.world.peek(id(20)).unwrap().pos[0], 450.);
                    assert!(!g.extra[&id(20)].package_goal_met);
                }
            },
        );
    }
}

#[test]
fn t97_observer_sight_respects_walls_and_game() {
    use fnv_game::detection::{Settings, Situation};
    for (fallout, patch) in [(true, None), (false, None), (false, Some("no_script"))] {
        fixture(
            Case {
                fallout,
                patch,
                shift: 710,
                rename: true,
                ..Default::default()
            },
            |g, id| {
                let settings = Settings::read(g);
                for (clear, facing) in [(false, true), (true, false), (true, true)] {
                    let (m, _) = g.detect(
                        &settings,
                        FormId::PLAYER_REF,
                        id(20),
                        &Situation {
                            distance: 100.,
                            in_view: facing,
                            line_of_sight: clear,
                            camera_sight: Some(false),
                            ..Default::default()
                        },
                    );
                    let expected = !fallout && clear && facing;
                    assert_eq!(m.seen, expected);
                    let query = format!("Player.GetLineOfSight 0x{:08X}", id(20).0);
                    assert_eq!(
                        fnv_game::runner::call_value(g, &query).unwrap(),
                        if expected { 1.0 } else { 0.0 }
                    );
                }
                if !fallout {
                    g.extra.entry(id(20)).or_default().current_package = Some(id(5));
                    g.package_goal_met(id(20));
                    g.package_goal_met(id(20));
                    let runs = g.events.iter().filter(|event| matches!(
                        &event.kind,
                        fnv_game::trace::EventKind::BlockRun { on: Some(actor), block, .. }
                            if *actor == id(20) && block.eq_ignore_ascii_case("OnPackageDone")
                    )).count();
                    assert_eq!(runs, usize::from(patch.is_none()));
                }
            },
        );
    }
}

#[test]
fn t98_c2_h1_h2_all_due_oblivion_quests_run_in_exact_order_without_starvation() {
    struct MapEnv<'a>(&'a [(&'a str, u32, [u8; 4])]);
    impl<'a> fnv_script::compile::Env for MapEnv<'a> {
        fn form(&self, name: &str) -> Option<fnv_script::compile::FormInfo> {
            self.0
                .iter()
                .find(|(n, _, _)| n.eq_ignore_ascii_case(name))
                .map(|(_, f, s)| fnv_script::compile::FormInfo { form: *f, sig: *s })
        }
        fn info(&self, _: u32) -> Option<fnv_script::compile::FormInfo> {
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

    let cstr = |s: &str| -> Vec<u8> {
        let mut v = s.as_bytes().to_vec();
        v.push(0);
        v
    };
    let compile_quest_script = |tes4: bool,
                                table: &FunctionTable,
                                fid: u32,
                                edid: &str,
                                src: &str,
                                forms_map: &[(&str, u32, [u8; 4])]|
     -> Vec<u8> {
        let compiled = fnv_script::compile::compile(src, table, &MapEnv(forms_map), None);
        assert!(
            compiled.errors().next().is_none(),
            "compile error in {edid}: {:?}",
            compiled.diags
        );
        let mut schr = [0u8; 20];
        if !tes4 {
            schr[18] = 1;
        }
        schr[4..8].copy_from_slice(&(compiled.refs.len() as u32).to_le_bytes());
        schr[8..12].copy_from_slice(&(compiled.bytes.len() as u32).to_le_bytes());
        schr[12..16].copy_from_slice(&(compiled.variables.len() as u32).to_le_bytes());
        schr[16..18].copy_from_slice(&1u16.to_le_bytes());
        let mut body = Vec::new();
        body.extend(sub(b"EDID", &cstr(edid)));
        body.extend(sub(b"SCHR", &schr));
        body.extend(sub(b"SCDA", &compiled.bytes));
        body.extend(sub(b"SCTX", src.as_bytes()));
        for v in &compiled.variables {
            let mut slsd = [0u8; 24];
            slsd[0..4].copy_from_slice(&v.index.to_le_bytes());
            slsd[16] = match v.ty {
                fnv_script::VarType::Int => 1,
                _ => 0,
            };
            body.extend(sub(b"SLSD", &slsd));
            body.extend(sub(b"SCVR", &cstr(&v.name)));
        }
        for r in &compiled.refs {
            match r {
                fnv_script::unit::RefSlot::Form(f) | fnv_script::unit::RefSlot::Unmapped(f) => {
                    body.extend(sub(b"SCRO", &f.to_le_bytes()));
                }
                fnv_script::unit::RefSlot::Local(v) => {
                    body.extend(sub(b"SCRV", &v.to_le_bytes()));
                }
            }
        }
        rec(b"SCPT", fid, 0, &body, tes4)
    };

    // Part A (H1 counterexample): 20 default-delay quests under a short GMST override
    // `fQuestScriptDelayTime = 0.05` and `dt = 0.1` — ALL 20 (including #17..#20) must
    // execute every tick with zero starvation!
    {
        let table = FunctionTable::builtin().expect("builtin table");
        let g_all = 0x1001u32;
        let g_last = 0x1002u32;
        let gmsts = rec(
            b"GMST",
            0x0901,
            0,
            &[
                sub(b"EDID", &cstr("fQuestScriptDelayTime")),
                sub(b"DATA", &0.05f32.to_le_bytes()),
            ]
            .concat(),
            true,
        );
        let globs = [
            rec(
                b"GLOB",
                g_all,
                0,
                &[
                    sub(b"EDID", &cstr("SynthAllRuns")),
                    sub(b"FNAM", b"f"),
                    sub(b"FLTV", &0.0f32.to_le_bytes()),
                ]
                .concat(),
                true,
            ),
            rec(
                b"GLOB",
                g_last,
                0,
                &[
                    sub(b"EDID", &cstr("SynthLastRuns")),
                    sub(b"FNAM", b"f"),
                    sub(b"FLTV", &0.0f32.to_le_bytes()),
                ]
                .concat(),
                true,
            ),
        ]
        .concat();
        let scpt_all = compile_quest_script(
            true,
            &table,
            0x2001,
            "SynthAllQScpt",
            "scn SynthAllQScpt\nBegin GameMode\n  set SynthAllRuns to SynthAllRuns + 1\nEnd\n",
            &[("SynthAllRuns", g_all, *b"GLOB")],
        );
        let scpt_last = compile_quest_script(
            true,
            &table,
            0x2002,
            "SynthLastQScpt",
            "scn SynthLastQScpt\nBegin GameMode\n  set SynthAllRuns to SynthAllRuns + 1\n  set SynthLastRuns to SynthLastRuns + 1\nEnd\n",
            &[("SynthAllRuns", g_all, *b"GLOB"), ("SynthLastRuns", g_last, *b"GLOB")],
        );
        let mut qusts = Vec::new();
        for i in 0..20u32 {
            let qid = 0x3000 + i;
            let edid = format!("SynthFastQ{i:02}");
            let scpt = if i == 19 { 0x2002u32 } else { 0x2001u32 };
            qusts.extend(rec(
                b"QUST",
                qid,
                0,
                &[
                    sub(b"EDID", &cstr(&edid)),
                    sub(b"SCRI", &scpt.to_le_bytes()),
                    sub(b"DATA", &[0x01, 50]),
                ]
                .concat(),
                true,
            ));
        }
        let mut bytes = tes4_header(true, &[]);
        bytes.extend_from_slice(&grup_top(b"GMST", &gmsts, true));
        bytes.extend_from_slice(&grup_top(b"GLOB", &globs, true));
        bytes.extend_from_slice(&grup_top(b"SCPT", &[scpt_all, scpt_last].concat(), true));
        bytes.extend_from_slice(&grup_top(b"QUST", &qusts, true));
        let plugins = [Plugin::parse(&bytes, "FastGmst.esm".into()).expect("parse")];
        let lo = LoadOrder::new(&plugins).expect("lo");
        let schema_dir = fnv_esm::schema::schema_dir_for(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas"),
            fnv_esm::HeaderFormat::Tes4,
        );
        let schema = Schema::load_dir(&schema_dir).expect("schema");
        let forms = FormStore::build(&lo, &schema);
        let refs = RefTable::build(&lo, &schema);
        let data = GameData::build(
            &lo,
            &schema,
            FunctionTable::builtin().expect("table"),
            &serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).expect("json"),
            &refs,
        );
        let world = World::new(&forms, &refs, SimConfig::default());
        let mut g = Game::new(&data, world, GameConfig { frame_seconds: 0.1, ..Default::default() });
        g.new_game();
        for _ in 0..5 {
            g.tick();
        }
        assert_eq!(
            g.world.global(FormId(g_all)).unwrap(),
            100.0,
            "all 20 due defaults under short GMST override must execute every tick (20 * 5)"
        );
        assert_eq!(
            g.world.global(FormId(g_last)).unwrap(),
            5.0,
            "quest #20 must never starve behind quests #1..#16"
        );
    }

    // Part B (H2 counterexample): 17 default quests (`0x3000..=0x3010`) where #17 writes
    // `SynthShared = 7`, plus an explicit stopper quest that reads `SynthShared` into
    // `SynthObserved` and executes `StopQuest SynthDefQ16`. Exercise BOTH ID orders
    // (`stopper_id > #17` AND `stopper_id < #17`) in BOTH TES4 and FNV!
    let run_order_case = |tes4: bool, stopper_higher_id: bool| -> (f32, f32, bool) {
        let table = FunctionTable::builtin().expect("builtin table");
        let g_shared = 0x1010u32;
        let g_observed = 0x1011u32;
        let target_qid = 0x3010u32; // #17 (0x3000..=0x3010)
        let stopper_qid = if stopper_higher_id { 0x4000u32 } else { 0x2F00u32 };
        let globs = [
            rec(
                b"GLOB",
                g_shared,
                0,
                &[
                    sub(b"EDID", &cstr("SynthShared")),
                    sub(b"FNAM", b"f"),
                    sub(b"FLTV", &0.0f32.to_le_bytes()),
                ]
                .concat(),
                tes4,
            ),
            rec(
                b"GLOB",
                g_observed,
                0,
                &[
                    sub(b"EDID", &cstr("SynthObserved")),
                    sub(b"FNAM", b"f"),
                    sub(b"FLTV", &0.0f32.to_le_bytes()),
                ]
                .concat(),
                tes4,
            ),
        ]
        .concat();
        let scpt_noop = compile_quest_script(
            tes4,
            &table,
            0x2010,
            "SynthNoopQScpt",
            "scn SynthNoopQScpt\nBegin GameMode\nEnd\n",
            &[],
        );
        let scpt_q17 = compile_quest_script(
            tes4,
            &table,
            0x2011,
            "SynthQ17Scpt",
            "scn SynthQ17Scpt\nBegin GameMode\n  set SynthShared to SynthShared + 7\nEnd\n",
            &[("SynthShared", g_shared, *b"GLOB")],
        );
        let scpt_stopper = compile_quest_script(
            tes4,
            &table,
            0x2012,
            "SynthStopperScpt",
            "scn SynthStopperScpt\nBegin GameMode\n  set SynthObserved to SynthShared\n  StopQuest SynthDefQ16\nEnd\n",
            &[
                ("SynthShared", g_shared, *b"GLOB"),
                ("SynthObserved", g_observed, *b"GLOB"),
                ("SynthDefQ16", target_qid, *b"QUST"),
            ],
        );

        let mut qusts = Vec::new();
        for i in 0..17u32 {
            let qid = 0x3000 + i;
            let edid = format!("SynthDefQ{i:02}");
            let scpt = if i == 16 { 0x2011u32 } else { 0x2010u32 };
            let data = if tes4 {
                vec![0x01, 50]
            } else {
                let mut d = vec![0x01, 50, 0, 0];
                d.extend_from_slice(&0.0f32.to_le_bytes());
                d
            };
            qusts.extend(rec(
                b"QUST",
                qid,
                0,
                &[
                    sub(b"EDID", &cstr(&edid)),
                    sub(b"SCRI", &scpt.to_le_bytes()),
                    sub(b"DATA", &data),
                ]
                .concat(),
                tes4,
            ));
        }
        let stopper_data = if tes4 {
            vec![0x01, 50]
        } else {
            let mut d = vec![0x01, 50, 0, 0];
            d.extend_from_slice(&5.0f32.to_le_bytes());
            d
        };
        qusts.extend(rec(
            b"QUST",
            stopper_qid,
            0,
            &[
                sub(b"EDID", &cstr("SynthStopperQ")),
                sub(b"SCRI", &0x2012u32.to_le_bytes()),
                sub(b"DATA", &stopper_data),
            ]
            .concat(),
            tes4,
        ));
        let mut bytes = tes4_header(tes4, &[]);
        bytes.extend_from_slice(&grup_top(b"GLOB", &globs, tes4));
        bytes.extend_from_slice(
            &grup_top(b"SCPT", &[scpt_noop, scpt_q17, scpt_stopper].concat(), tes4),
        );
        bytes.extend_from_slice(&grup_top(b"QUST", &qusts, tes4));
        let plugins = [Plugin::parse(&bytes, "Order.esm".into()).expect("parse")];
        let lo = LoadOrder::new(&plugins).expect("lo");
        let schema_dir = fnv_esm::schema::schema_dir_for(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas"),
            if tes4 { fnv_esm::HeaderFormat::Tes4 } else { fnv_esm::HeaderFormat::Fallout },
        );
        let schema = Schema::load_dir(&schema_dir).expect("schema");
        let forms = FormStore::build(&lo, &schema);
        let refs = RefTable::build(&lo, &schema);
        let data = GameData::build(
            &lo,
            &schema,
            FunctionTable::builtin().expect("table"),
            &serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).expect("json"),
            &refs,
        );
        let world = World::new(&forms, &refs, SimConfig::default());
        let mut g = Game::new(&data, world, GameConfig { frame_seconds: 0.1, ..Default::default() });
        g.new_game();
        // Give the stopper an explicit 5.0s runtime delay so it is an explicit-delay quest
        // due on the exact same t=5.0s frame as the 17 default-delay quests.
        g.quests.get_mut(&FormId(stopper_qid)).unwrap().delay = Some(5.0);
        for _ in 0..50 {
            g.tick();
        }
        (
            g.world.global(FormId(g_shared)).unwrap(),
            g.world.global(FormId(g_observed)).unwrap(),
            g.quests.get(&FormId(target_qid)).is_some_and(|q| q.running),
        )
    };

    for tes4 in [true, false] {
        // Higher-ID explicit stopper: #17 MUST run FIRST (writes 7), then stopper sees 7 and stops #17.
        let (shared_hi, obs_hi, still_running_hi) = run_order_case(tes4, true);
        assert_eq!(shared_hi, 7.0, "tes4={tes4}: #17 must execute before higher-ID stopper");
        assert_eq!(obs_hi, 7.0, "tes4={tes4}: higher-ID stopper must observe #17's shared write");
        assert!(!still_running_hi, "tes4={tes4}: stopper must stop #17");

        // Lower-ID explicit stopper: stopper runs FIRST (observes 0) and stops #17 before it runs.
        let (shared_lo, obs_lo, still_running_lo) = run_order_case(tes4, false);
        assert_eq!(shared_lo, 0.0, "tes4={tes4}: lower-ID stopper must prevent #17 from running");
        assert_eq!(obs_lo, 0.0, "tes4={tes4}: lower-ID stopper must observe 0 before #17");
        assert!(!still_running_lo, "tes4={tes4}: stopper must stop #17");
    }
}

#[test]
fn t115_meeting_exit_rechecks_authority_and_hands_off() {
    for (patch, key, allowed) in [
        (Some("lock"), true, true),
        (Some("lock"), false, false),
        (Some("broken"), true, false),
        (Some("parent"), true, false),
        (Some("target"), true, false),
        (Some("package"), true, false),
    ] {
        fixture(
            Case {
                meeting: true,
                rename: true,
                shift: 680,
                patch,
                ..Default::default()
            },
            |g, id| {
                let actor = id(20);
                if key {
                    g.world.add_item(actor, id(4), 1).unwrap();
                }
                g.choose_packages_now();
                advance(g, 1.1);
                advance(g, 0.25);
                assert_eq!(
                    g.cell_of(actor),
                    Some(id(if allowed { 11 } else { 10 })),
                    "{patch:?} {key}"
                );
                if allowed {
                    assert_eq!(g.world.peek(actor).unwrap().pos[0], 450.);
                    assert!(!g.extra[&actor].package_goal_met);
                    assert!(g.extra[&actor].low_trip.is_none());
                    assert!(g.dialogue.is_none());
                    assert!(g.world.lock_of(id(22)).unwrap().locked);
                }
            },
        );
    }
}

#[test]
fn t125_follow_base_obeys_winner_and_actor_state() {
    for (shift, patch, fallout) in [(0, None, false), (410, Some("other"), false), (810, None, true), (1800, Some("no_script"), false)] {
        fixture(Case { shift, patch, fallout, follow_base: true, rename: shift != 0, ..Default::default() }, |g, id| {
            let actor = id(20);
            let pkg = id(5);
            let player = FormId::PLAYER_REF;
            g.extra.entry(actor).or_default().current_package = Some(pkg);
            g.world.get(player).unwrap().cell = Some(id(11));
            let from = Some((Some(id(10)), [0.; 3]));
            let follows = !fallout && patch != Some("other");
            assert_eq!(g.follows_player(actor), follows);
            if follows {
                g.extra.entry(actor).or_default().unconscious = true;
                assert!(g.bring_teammates(from).is_empty());
                g.extra.entry(actor).or_default().unconscious = false;
                g.world.set_enabled(actor, false).unwrap();
                assert!(g.bring_teammates(from).is_empty());
                g.world.set_enabled(actor, true).unwrap();
            }
            assert_eq!(g.bring_teammates(from).contains(&actor), follows);
            assert_eq!(g.cell_of(actor), Some(id(if follows { 11 } else { 10 })));
            assert!(g.bring_teammates(from).is_empty());
        });
    }
}

#[test]
fn t128_flora_winner_and_default_activation() {
    use fnv_game::game::{event, ActMode};
    use fnv_game::snapshot_serde::{snapshot_from_slice, snapshot_to_vec};
    for (b, tes4, patch, chance, suppress) in [
        (4100u32, true, false, 100u8, false),
        (6200, true, true, 100, false),
        (7600, true, true, 0, false),
        (8700, true, false, 100, true),
        (9700, false, false, 100, false),
        (10900, true, true, 100, false),
    ] {
        let plant = FormId(b + 3);
        let player = FormId::PLAYER_REF;
        let mut plugins = Vec::new();
        for over in [false, true].into_iter().take(1 + usize::from(patch)) {
            let mut bytes = tes4_header(tes4, if over { &["Field.esm"] } else { &[] });
            if !over {
                bytes.extend(grup_top(
                    b"NPC_",
                    &rec(
                        b"NPC_",
                        FormId::PLAYER_BASE.0,
                        0,
                        &sub(b"FULL", b"Visitor\0"),
                        tes4,
                    ),
                    tes4,
                ));
                let mut ingred = Vec::new();
                for i in [1, 2] {
                    ingred.extend(rec(b"INGR", b + i, 0, &sub(b"FULL", b"Feuille\0"), tes4));
                }
                bytes.extend(grup_top(b"INGR", &ingred, tes4));
                if suppress {
                    let code = build_blocks_scda(&[(event::ON_ACTIVATE, vec![])]);
                    bytes.extend(grup_top(
                        b"SCPT",
                        &scpt_rec(b + 6, "Still", &code, &[], tes4),
                        tes4,
                    ));
                }
                let cell = rec(b"CELL", b + 4, 0, &sub(b"DATA", &[1]), tes4);
                let leaf = rec(
                    b"REFR",
                    plant.0,
                    0,
                    &[sub(b"NAME", &(b + 5).to_le_bytes()), sub(b"DATA", &[0; 24])].concat(),
                    tes4,
                );
                let child = grup_children(b + 4, 6, &grup_children(b + 4, 9, &leaf, tes4), tes4);
                bytes.extend(grup_top(b"CELL", &[cell, child].concat(), tes4));
            }
            let mut body = sub(b"FULL", if over { b"Fleur\0" } else { b"Stem\0" });
            if !(over && b == 10900) {
                body.extend(sub(b"PFIG", &(b + 1 + u32::from(over)).to_le_bytes()));
            }
            body.extend(sub(b"PFPC", &[if over { chance } else { 100 }; 4]));
            if suppress {
                body.extend(sub(b"SCRI", &(b + 6).to_le_bytes()));
            }
            bytes.extend(grup_top(
                b"FLOR",
                &rec(b"FLOR", b + 5, 0, &body, tes4),
                tes4,
            ));
            plugins.push(
                Plugin::parse(&bytes, if over { "Change.esp" } else { "Field.esm" }.into())
                    .unwrap(),
            );
        }
        let (data, forms, refs) = build_env_from_plugins(tes4, plugins);
        let mut g = Game::new(
            &data,
            World::new(&forms, &refs, SimConfig::default()),
            config(),
        );
        let press = |g: &mut Game<'_>| {
            let result = g.activate(player, plant, ActMode::Hand);
            if tes4 {
                let result = result.unwrap();
                if suppress {
                    assert_eq!(result["result"], "script");
                }
            }
        };
        let check = |g: &mut Game<'_>| {
            let expected = tes4 && !suppress && chance == 100 && b != 10900;
            for i in [1, 2] {
                assert_eq!(
                    g.world.item_count(player, FormId(b + i)).unwrap(),
                    i32::from(expected && i == 1 + u32::from(patch)),
                    "fixture {b} item {i}"
                );
            }
        };
        if tes4 {
            let _ = g.activate(plant, plant, ActMode::Default);
            assert!(g.oblivion_world.flora.is_empty());
        }
        press(&mut g);
        press(&mut g);
        check(&mut g);
        let save = snapshot_from_slice(&snapshot_to_vec(&g.snapshot()).unwrap()).unwrap();
        let mut cold = Game::restore(
            &data,
            World::restore(&forms, &refs, &save.sim).unwrap(),
            config(),
            &save,
        )
        .unwrap();
        press(&mut cold);
        check(&mut cold);
    }
}

#[test]
fn t131_low_travel_two_hop_cutoff_and_closed_gate_invalidation_preserve_exact_parity() {
    // Verify 2-hop EDGE_BUDGET boundary (4093 pass vs 4094 fail) still holds under
    // `PrecheckedDoor` + origin distance cutoff, AND closing an Oblivion gate on a
    // previously-untouched door immediately blocks low-process travel (zero stale cache!).
    fixture(
        Case {
            nearer_dead_end_sibling_doors: 4093,
            shift: 740,
            ..Default::default()
        },
        |g, id| {
            assert!(
                g.world.placed.indexes_current(),
                "RefTable::from_index must produce current derived indexes"
            );
            assert!(!g.world.placed.actor_refs().unwrap().is_empty());
            g.choose_packages_now();
            advance(g, 1.1);
            advance(g, 0.25);
            assert_eq!(g.cell_of(id(20)), Some(id(16)));
            // Now close the Q -> G gate (`id(26)`) mid-trip before the second hop!
            g.oblivion_world.gates.closed_gates.insert(id(26));
            advance(g, 0.5);
            assert_eq!(
                g.cell_of(id(20)),
                Some(id(16)),
                "closed Oblivion gate on an untouched door must immediately block PrecheckedDoor fast-path"
            );
        },
    );
    fixture(
        Case {
            nearer_dead_end_sibling_doors: 4094,
            shift: 750,
            ..Default::default()
        },
        |g, id| {
            g.choose_packages_now();
            advance(g, 1.1);
            advance(g, 0.5);
            assert_eq!(
                g.cell_of(id(20)),
                Some(id(10)),
                "4094 nearer dead-end sibling must still exhaust EDGE_BUDGET under 2-hop cutoff"
            );
        },
    );
}

#[test]
fn t136_prechecked_low_travel_enforces_unified_faction_script_lock_and_key_policy() {
    // Joint T131 + T134 regression: verify T131's PrecheckedDoor fast-path and scan-scoped
    // `static_exits` cache ALWAYS enforce T134's unified `npc_door_locked_against` policy
    // across same-batch faction members vs outsiders, runtime script `Lock 100`, keyed doors,
    // and inherited CELL-only ownership.
    const FACT: u32 = 0x7100;
    const DOOR_BASE: u32 = 0x7101;
    const STAT_BASE: u32 = 0x7102;
    const KEY_BASE: u32 = 0x7103;
    const NPC_MEMBER: u32 = 0x7104;
    const NPC_OUTSIDER: u32 = 0x7105;
    const PKG_FACTION: u32 = 0x7106;
    const PKG_KEYED: u32 = 0x7107;
    const PKG_CELL_ONLY: u32 = 0x7108;

    const CELL_ORIGIN: u32 = 0x7110;
    const CELL_FACTION_DST: u32 = 0x7111;
    const CELL_KEYED_DST: u32 = 0x7112;
    const CELL_INHERITED_DST: u32 = 0x7113;

    const MARK_FACTION: u32 = 0x7120;
    const MARK_KEYED: u32 = 0x7121;
    const MARK_INHERITED: u32 = 0x7122;

    const DOOR_FACTION_OUT: u32 = 0x7130;
    const DOOR_FACTION_IN: u32 = 0x7131;
    const DOOR_KEYED_OUT: u32 = 0x7132;
    const DOOR_KEYED_IN: u32 = 0x7133;
    const DOOR_INHERITED_OUT: u32 = 0x7134;
    const DOOR_INHERITED_IN: u32 = 0x7135;

    const ACT_MEMBER_1: u32 = 0x7140;
    const ACT_OUTSIDER_1: u32 = 0x7141;
    const ACT_MEMBER_LOCKED: u32 = 0x7142;
    const ACT_MEMBER_KEYED: u32 = 0x7143;
    const ACT_MEMBER_INHERITED: u32 = 0x7144;

    let cstr = |s: &str| {
        let mut v = s.as_bytes().to_vec();
        v.push(0);
        v
    };
    let mut bytes = tes4_header(true, &[]);

    let mut globals = Vec::new();
    for (n, (key, v)) in [
        ("GameYear", 11f32),
        ("GameMonth", 2.),
        ("GameDay", 4.),
        ("GameDaysPassed", 3.),
        ("GameHour", 22.9),
    ]
    .into_iter()
    .enumerate()
    {
        globals.extend(rec(
            b"GLOB",
            0x7190 + n as u32,
            0,
            &[
                sub(b"EDID", &cstr(key)),
                sub(b"FNAM", b"f"),
                sub(b"FLTV", &v.to_le_bytes()),
            ]
            .concat(),
            true,
        ));
    }
    bytes.extend(grup_top(b"GLOB", &globals, true));
    bytes.extend(grup_top(
        b"FACT",
        &rec(b"FACT", FACT, 0, &sub(b"EDID", &cstr("T136Guild")), true),
        true,
    ));
    for (sig, id, edid) in [
        (b"DOOR", DOOR_BASE, "T136Door"),
        (b"STAT", STAT_BASE, "T136Mark"),
        (b"KEYM", KEY_BASE, "T136Key"),
    ] {
        bytes.extend(grup_top(
            sig,
            &rec(sig, id, 0, &sub(b"EDID", &cstr(edid)), true),
            true,
        ));
    }

    let make_pkg = |id: u32, edid: &str, marker: u32, hour: u8| {
        let mut loc = [0u8; 12];
        loc[4..8].copy_from_slice(&marker.to_le_bytes());
        rec(
            b"PACK",
            id,
            0,
            &[
                sub(b"EDID", &cstr(edid)),
                sub(b"PKDT", &[0, 0, 0, 0, 6, 0, 0, 0]),
                sub(b"PLDT", &loc),
                sub(b"PSDT", &[255, 255, 0, hour, 4, 0, 0, 0]),
            ]
            .concat(),
            true,
        )
    };
    bytes.extend(grup_top(
        b"PACK",
        &[
            make_pkg(PKG_FACTION, "T136PkgFaction", MARK_FACTION, 23),
            make_pkg(PKG_KEYED, "T136PkgKeyed", MARK_KEYED, 23),
            make_pkg(PKG_CELL_ONLY, "T136PkgCellOnly", MARK_INHERITED, 23),
        ]
        .concat(),
        true,
    ));

    let mut snam = [0u8; 8];
    snam[0..4].copy_from_slice(&FACT.to_le_bytes());
    snam[4] = 1; // rank 1
    let npc_member = rec(
        b"NPC_",
        NPC_MEMBER,
        0,
        &[
            sub(b"EDID", &cstr("T136MemberBase")),
            sub(b"ACBS", &[0; 16]),
            sub(b"SNAM", &snam),
        ]
        .concat(),
        true,
    );
    let npc_outsider = rec(
        b"NPC_",
        NPC_OUTSIDER,
        0,
        &[
            sub(b"EDID", &cstr("T136OutsiderBase")),
            sub(b"ACBS", &[0; 16]),
        ]
        .concat(),
        true,
    );
    bytes.extend(grup_top(b"NPC_", &[npc_member, npc_outsider].concat(), true));

    let door_ref = |id: u32, edid: &str, x: f32, partner: u32, lock: Option<(u8, u32)>, owner: Option<(u32, i32)>| {
        let mut pos = [0u8; 24];
        pos[..4].copy_from_slice(&x.to_le_bytes());
        let mut dest = [0u8; 28];
        dest[..4].copy_from_slice(&partner.to_le_bytes());
        dest[4..8].copy_from_slice(&120f32.to_le_bytes());
        let mut body = [
            sub(b"EDID", &cstr(edid)),
            sub(b"NAME", &DOOR_BASE.to_le_bytes()),
            sub(b"DATA", &pos),
            sub(b"XTEL", &dest),
        ]
        .concat();
        if let Some((lvl, key)) = lock {
            let mut xloc = [0u8; 12];
            xloc[0] = lvl;
            xloc[4..8].copy_from_slice(&key.to_le_bytes());
            body.extend(sub(b"XLOC", &xloc));
        }
        if let Some((own, rank)) = owner {
            body.extend(sub(b"XOWN", &own.to_le_bytes()));
            body.extend(sub(b"XRNK", &rank.to_le_bytes()));
        }
        rec(b"REFR", id, 0, &body, true)
    };
    let actor_ref = |id: u32, edid: &str, base: u32, x: f32| {
        let mut pos = [0u8; 24];
        pos[..4].copy_from_slice(&x.to_le_bytes());
        rec(
            b"ACHR",
            id,
            0,
            &[
                sub(b"EDID", &cstr(edid)),
                sub(b"NAME", &base.to_le_bytes()),
                sub(b"DATA", &pos),
            ]
            .concat(),
            true,
        )
    };
    let marker_ref = |id: u32, x: f32| {
        let mut pos = [0u8; 24];
        pos[..4].copy_from_slice(&x.to_le_bytes());
        rec(
            b"REFR",
            id,
            0,
            &[sub(b"NAME", &STAT_BASE.to_le_bytes()), sub(b"DATA", &pos)].concat(),
            true,
        )
    };
    let make_cell = |id: u32, edid: &str, cell_owner: Option<u32>, children: Vec<u8>| {
        let mut cbody = [sub(b"EDID", &cstr(edid)), sub(b"DATA", &[1])].concat();
        if let Some(own) = cell_owner {
            cbody.extend(sub(b"XOWN", &own.to_le_bytes()));
        }
        [
            rec(b"CELL", id, 0, &cbody, true),
            grup_children(id, 6, &grup_children(id, 8, &children, true), true),
        ]
        .concat()
    };

    let origin_children = [
        actor_ref(ACT_MEMBER_1, "T136Member1", NPC_MEMBER, 0.),
        actor_ref(ACT_OUTSIDER_1, "T136Outsider1", NPC_OUTSIDER, 10.),
        actor_ref(ACT_MEMBER_LOCKED, "T136MemberLocked", NPC_MEMBER, 20.),
        actor_ref(ACT_MEMBER_KEYED, "T136MemberKeyed", NPC_MEMBER, 30.),
        actor_ref(ACT_MEMBER_INHERITED, "T136MemberInherited", NPC_MEMBER, 40.),
        // Untouched PrecheckedDoor: direct XOWN=FACT, XRNK=1, XLOC=(100, key=0)
        door_ref(
            DOOR_FACTION_OUT,
            "T136FactionDoor",
            80.,
            DOOR_FACTION_IN,
            Some((100, 0)),
            Some((FACT, 1)),
        ),
        // Untouched PrecheckedDoor: direct XOWN=FACT, XRNK=1, but XLOC=(100, key=KEY_BASE)
        door_ref(
            DOOR_KEYED_OUT,
            "T136KeyedDoor",
            90.,
            DOOR_KEYED_IN,
            Some((100, KEY_BASE)),
            Some((FACT, 1)),
        ),
        // Untouched PrecheckedDoor: NO direct XOWN on door, only inherited CELL XOWN=FACT!
        door_ref(
            DOOR_INHERITED_OUT,
            "T136InheritedDoor",
            100.,
            DOOR_INHERITED_IN,
            Some((100, 0)),
            None,
        ),
    ]
    .concat();

    let cells = [
        make_cell(CELL_ORIGIN, "T136Origin", Some(FACT), origin_children),
        make_cell(
            CELL_FACTION_DST,
            "T136FactionDst",
            None,
            [
                door_ref(DOOR_FACTION_IN, "T136FactionDoorIn", 0., DOOR_FACTION_OUT, None, None),
                marker_ref(MARK_FACTION, 140.),
            ]
            .concat(),
        ),
        make_cell(
            CELL_KEYED_DST,
            "T136KeyedDst",
            None,
            [
                door_ref(DOOR_KEYED_IN, "T136KeyedDoorIn", 0., DOOR_KEYED_OUT, None, None),
                marker_ref(MARK_KEYED, 140.),
            ]
            .concat(),
        ),
        make_cell(
            CELL_INHERITED_DST,
            "T136InheritedDst",
            Some(FACT),
            [
                door_ref(DOOR_INHERITED_IN, "T136InheritedDoorIn", 0., DOOR_INHERITED_OUT, None, None),
                marker_ref(MARK_INHERITED, 140.),
            ]
            .concat(),
        ),
    ]
    .concat();
    let block = grup_children(0, 2, &grup_children(0, 3, &cells, true), true);
    bytes.extend(grup_top(b"CELL", &block, true));

    let plugin = Plugin::parse(&bytes, "T136JointDoor.esm".into()).unwrap();
    let (data, forms, refs) = build_env_from_plugins(true, vec![plugin]);
    let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), config());
    g.new_game();

    // Assign script packages so all 4 actors enter the exact same low_travel_scan batch.
    for (actor, pkg) in [
        (ACT_MEMBER_1, PKG_FACTION),
        (ACT_OUTSIDER_1, PKG_FACTION),
        (ACT_MEMBER_KEYED, PKG_KEYED),
        (ACT_MEMBER_INHERITED, PKG_CELL_ONLY),
    ] {
        g.extra.entry(FormId(actor)).or_default().script_package = Some(FormId(pkg));
    }
    // Confirm the door starts completely untouched so PrecheckedDoor fast-path triggers.
    assert!(g.world.peek(FormId(DOOR_FACTION_OUT)).is_none());
    assert!(g.extra.get(&FormId(DOOR_FACTION_OUT)).is_none());

    g.choose_packages_now();
    advance(&mut g, 1.1);
    advance(&mut g, 0.25);

    // 1. Authorized rank-1 member crosses untouched PrecheckedDoor.
    assert_eq!(
        g.cell_of(FormId(ACT_MEMBER_1)),
        Some(FormId(CELL_FACTION_DST)),
        "rank-1 faction member must cross untouched PrecheckedDoor faction exit"
    );
    // 2. Outsider in the SAME scan batch (hitting cached static_exits) stays blocked!
    assert_eq!(
        g.cell_of(FormId(ACT_OUTSIDER_1)),
        Some(FormId(CELL_ORIGIN)),
        "cached static_exits must never bypass npc_door_locked_against for an outsider"
    );
    // 3. Keyed door blocks owning faction member without the physical key!
    assert_eq!(
        g.cell_of(FormId(ACT_MEMBER_KEYED)),
        Some(FormId(CELL_ORIGIN)),
        "keyed door must stay blocked for faction member lacking physical key"
    );
    // 4. Inherited CELL-only XOWN never authorizes an unkeyed RequiresKey door!
    assert_eq!(
        g.cell_of(FormId(ACT_MEMBER_INHERITED)),
        Some(FormId(CELL_ORIGIN)),
        "inherited CELL-only ownership must not authorize PrecheckedDoor unkeyed lock"
    );

    // 5. Runtime OBScript `Lock 100` on DOOR_FACTION_OUT blocks a second rank-1 member,
    //    while granting KEY_BASE lets ACT_MEMBER_KEYED cross!
    g.run_query(
        "Begin Function { }\nT136FactionDoor.Lock 100\nEnd\n",
        Default::default(),
    )
    .unwrap();
    assert!(
        g.oblivion_scripts
            .script_locked_refs
            .contains(&FormId(DOOR_FACTION_OUT)),
        "runtime Lock 100 must record DOOR_FACTION_OUT in script_locked_refs"
    );
    g.world
        .add_item(FormId(ACT_MEMBER_KEYED), FormId(KEY_BASE), 1)
        .unwrap();
    g.extra
        .entry(FormId(ACT_MEMBER_LOCKED))
        .or_default()
        .script_package = Some(FormId(PKG_FACTION));
    advance(&mut g, 0.5);
    advance(&mut g, 0.5);

    assert_eq!(
        g.cell_of(FormId(ACT_MEMBER_LOCKED)),
        Some(FormId(CELL_ORIGIN)),
        "runtime script Lock 100 must block owning faction member in low_travel"
    );
    assert_eq!(
        g.cell_of(FormId(ACT_MEMBER_KEYED)),
        Some(FormId(CELL_KEYED_DST)),
        "faction member carrying physical key must cross keyed PrecheckedDoor"
    );
}

#[test]
fn receiver_winning_tes4_idle_owns_target_flag() {
    use fnv_game::cond::RunOn;
    use fnv_game::trace::EventKind;

    for (shift, override_wins) in [(false, false), (true, false), (true, true)] {
        let mut plugins = Vec::new();
        let npc = grup_top(b"NPC_", &rec(b"NPC_", FormId::PLAYER_BASE.0, 0, &sub(b"EDID", b"Volunteer\0"), true), true);
        if shift {
            plugins.push(Plugin::parse(&[tes4_header(true, &[]), npc.clone()].concat(), "Prior.esm".into()).unwrap());
        }
        let local = if shift { 0x963 } else { 0x815 };
        for patch in [false, true].into_iter().take(1 + usize::from(override_wins)) {
            let mut bytes = if patch { tes4_header(true, &["Motion.esm"]) } else { tes4_header(true, &[]) };
            if !shift && !patch {
                bytes.extend_from_slice(&npc);
            }
            let mut ctda = [0u8; 24];
            ctda[0] = if patch { 0 } else { 2 };
            ctda[4..8].copy_from_slice(&1f32.to_le_bytes());
            ctda[8..10].copy_from_slice(&353u16.to_le_bytes());
            let mut body = sub(b"EDID", if shift { b"Verbe\0" } else { b"Motion\0" });
            body.extend(sub(b"CTDA", &ctda));
            bytes.extend(grup_top(b"IDLE", &rec(b"IDLE", local, 0, &body, true), true));
            plugins.push(Plugin::parse(&bytes, if patch { "Change.esp" } else { "Motion.esm" }.into()).unwrap());
        }
        let (data, forms, refs) = build_env_from_plugins(true, plugins);
        let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), config());
        let id = FormId(local | (u32::from(shift) << 24));
        let conditions = data.idles[&id].conditions.as_ref().unwrap();
        assert_eq!(conditions.len(), 1);
        assert_eq!(conditions[0].run_on, if override_wins { RunOn::Subject } else { RunOn::Target });
        // Only the winning subject condition can use the actor.
        assert_eq!(g.idle_allowed(FormId::PLAYER_REF, id), override_wins);
        assert!(!g.idle_allowed(FormId::PLAYER_REF, FormId(id.0 + 1)));
        assert_eq!(g.events.iter().filter(|e| matches!(e.kind, EventKind::Skipped { .. })).count(), usize::from(!override_wins));
        assert!(!g.events.iter().any(|e| matches!(e.kind, EventKind::CallFailed { .. })));
    }
}

mod idle_trace_tests {
    use super::*;
    use serde_json::Value;

    fn fixture(shift: bool, patch: bool, trace: bool) -> (GameData, FormStore, RefTable, FormId) {
        let mut plugins = Vec::new();
        let local = if shift { 0x984 } else { 0x846 };
        let npc = grup_top(b"NPC_", &rec(b"NPC_", FormId::PLAYER_BASE.0, 0, &sub(b"EDID", b"Reader\0"), true), true);
        if shift {
            plugins.push(Plugin::parse(&[tes4_header(true, &[]), npc.clone()].concat(), "Early.esm".into()).unwrap());
        }
        for override_record in [false, true].into_iter().take(1 + usize::from(patch)) {
            let mut plugin = if override_record { tes4_header(true, &["Sequence.esm"]) } else { tes4_header(true, &[]) };
            if !shift && !override_record { plugin.extend(&npc); }
            let mut body = sub(b"EDID", if shift { b"Geste\0" } else { b"Wave\0" });
            body.extend(sub(b"MODL", b"Motion\\Root.kf\0"));
            let mut order = [(46u16, 2, 0u32), (143, 0, 1), (46, 0, 0), (353, 2, 0)];
            if override_record { order.swap(0, 2); }
            for (function, flags, tail) in order {
                let mut bytes = [0; 24];
                bytes[0] = flags;
                bytes[8..10].copy_from_slice(&function.to_le_bytes());
                bytes[20..].copy_from_slice(&tail.to_le_bytes());
                body.extend(sub(b"CTDA", &bytes));
            }
            plugin.extend(grup_top(b"IDLE", &rec(b"IDLE", local, 0, &body, true), true));
            let name = if override_record { "Replace.esp" } else { "Sequence.esm" };
            plugins.push(Plugin::parse(&plugin, name.into()).unwrap());
        }
        let (data, forms, refs) = build_env_with_trace(true, plugins, trace);
        (data, forms, refs, FormId(local | (u32::from(shift) << 24)))
    }

    fn run(shift: bool, patch: bool, trace: bool) -> (bool, Vec<fnv_game::trace::Event>, Vec<Value>) {
        let (data, forms, refs, id) = fixture(shift, patch, trace);
        let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), config());
        let pass = g.idle_allowed(FormId::PLAYER_REF, id);
        let rows = g.take_idle_trace();
        (pass, g.events.clone(), rows)
    }

    #[test]
    fn idle_trace_matches_uninstrumented_dispatch() {
        let (result, events, rows) = run(false, false, true);
        let plain = run(false, false, false);
        assert_eq!((result, events), (plain.0, plain.1));
        assert!(plain.2.is_empty());
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0]["failure"], "no calling reference");
        assert_eq!(rows[1]["index"], 1);
        assert_eq!(rows[1]["tail"], 1);
        assert_eq!(rows[1]["type"], 0);
        assert_eq!(rows[1]["length"], 24);
        assert_eq!(rows[1]["run_on"], "subject");
        assert_eq!(rows[1]["on"], FormId::PLAYER_REF.0);
        assert_eq!(rows[1]["self_ref"], rows[1]["actor"]);
        assert!(rows[1]["failure"].is_null());
        assert_eq!(rows[2]["on"], FormId::PLAYER_REF.0);
        assert_eq!(rows[3]["skipped"], true);
    }

    #[test]
    fn idle_trace_translated_and_remapped() {
        let left = run(false, false, true).2;
        let right = run(true, false, true).2;
        assert_eq!(right.len(), 4);
        assert_ne!(left[0]["idle"], right[0]["idle"]);
        for (a, b) in left.iter().zip(right) {
            for field in ["index", "opcode", "run_on", "result", "failure"] { assert_eq!(a[field], b[field]); }
        }
    }

    #[test]
    fn idle_trace_winner_reorders_duplicate_opcode() {
        let rows = run(true, true, true).2;
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0]["winner"], "Replace.esp");
        assert_eq!(rows[0]["run_on"], "subject");
        assert_eq!(rows[2]["run_on"], "target");
        assert_eq!(rows[0]["opcode"], rows[2]["opcode"]);
    }

    #[test]
    fn idle_trace_absence_repeat_and_restore() {
        let (data, forms, refs, id) = fixture(false, false, true);
        let world = || World::new(&forms, &refs, SimConfig::default());
        let mut g = Game::new(&data, world(), config());
        assert!(!g.idle_allowed(FormId::PLAYER_REF, FormId(id.0 + 1)));
        assert!(g.take_idle_trace().is_empty());
        for _ in 0..2 { g.idle_allowed(FormId::PLAYER_REF, id); }
        let rows = g.take_idle_trace();
        assert_eq!(rows.len(), 8);
        assert_ne!(rows[0]["request"], rows[4]["request"]);
        assert!(rows.iter().all(|r| r["partner"].is_null()));
        let save = g.snapshot();
        let cold = World::restore(&forms, &refs, &save.sim).unwrap();
        let mut restored = Game::restore(&data, cold, config(), &save).unwrap();
        assert!(restored.take_idle_trace().is_empty());
        restored.idle_allowed(FormId::PLAYER_REF, id);
        assert_eq!(restored.take_idle_trace().len(), 4);
    }

    #[test]
    fn idle_trace_paired_walk_and_unpaired_pick() {
        let (mut data, forms, refs, id) = fixture(false, false, true);
        data.idle_children.insert(None, vec![id]);
        data.idle_children.insert(Some(id), vec![]);
        let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), config());
        let actor = FormId(id.0 + 2);
        g.extra.entry(FormId::PLAYER_REF).or_default().dead = true;
        g.talk_gesture(actor, FormId::PLAYER_REF, "", &|_| false);
        g.pick_idle(actor, "", &|_| false);
        g.fidget(actor, "", fnv_game::idles::FidgetKind::Calm, &|_| false);
        let rows = g.take_idle_trace();
        assert_eq!(rows.len(), 12);
        assert_eq!(rows[8]["source"], "fidget");
        assert_eq!(rows[0]["result"]["value"], 1.0);
        assert_eq!(rows[2]["result"]["value"], 0.0);
        assert_eq!(rows[0]["source"], "talk_gesture");
        assert_eq!(rows[0]["on"], FormId::PLAYER_REF.0);
        assert_eq!(rows[2]["on"], actor.0);
        assert_eq!(rows[4]["source"], "pick_idle");
        assert!(rows[4]["partner"].is_null());
        assert!(rows[4]["optional_target_absent"].as_bool().unwrap());
    }

    #[test]
    fn idle_trace_activation_keeps_one_request_across_loaded_children() {
        let root = 0x952u32;
        let child = root + 1;
        let faction = child + 1;
        let mut bytes = tes4_header(true, &[]);
        let mut records = Vec::new();
        for (id, file, parent) in [(root, "Paths\\Start.kf", 0u32), (child, "Paths\\Finish.kf", root)] {
            let mut body = sub(b"MODL", format!("{file}\0").as_bytes());
            body.extend(sub(b"DATA", &[parent.to_le_bytes(), [0; 4]].concat()));
            let mut add = |op: u16, flags, operand: u32, rhs: f32| {
                let mut c = [0; 20];
                c[0] = flags;
                c[4..8].copy_from_slice(&rhs.to_le_bytes());
                c[8..10].copy_from_slice(&op.to_le_bytes());
                c[12..16].copy_from_slice(&operand.to_le_bytes());
                body.extend(sub(b"CTDA", &c));
            };
            if id == root {
                add(259, 0, 0, 1.0);
            } else {
                add(71, 1, faction, 1.0);
                add(71, 2, faction, 1.0);
                add(46, 2, 0, 0.0);
            }
            records.extend(rec(b"IDLE", id, 0, &body, true));
        }
        bytes.extend(grup_top(b"IDLE", &records, true));
        bytes.extend(grup_top(b"FACT", &rec(b"FACT", faction, 0, &sub(b"EDID", b"Group\0"), true), true));
        let mut baseline = None;
        for trace in [false, true] {
            let plugin = Plugin::parse(&bytes, "Steps.esm".into()).unwrap();
            let (data, forms, refs) = build_env_with_trace(true, vec![plugin], trace);
            let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), config());
            let actor = FormId::PLAYER_REF;
            let partner = FormId(child + 2);
            g.extra.entry(partner).or_default().factions.insert(FormId(faction), 1);
            g.note_activating(actor, partner);
            let pick = g.activate_idle(actor, "", &|_| false);
            assert_eq!(pick, Some((FormId(child), vec![FormId(root), FormId(child)])));
            let rows = g.take_idle_trace();
            if trace {
                assert_eq!(rows.len(), 4);
                assert!(rows.iter().all(|r| r["source"] == "activate_idle" && r["request"] == rows[0]["request"]));
                assert_eq!(rows[1]["length"], 20);
                assert!(rows[1]["tail"].is_null());
                assert_eq!(rows[1]["result"]["value"], 0.0);
                assert_eq!(rows[2]["result"]["value"], 1.0);
                assert_eq!(rows[2]["self_ref"], partner.0);
                assert_eq!(baseline.as_ref(), Some(&g.events));
            } else {
                assert!(rows.is_empty());
                baseline = Some(g.events.clone());
            }
        }
    }
}

fn t160c_cold(g: &mut Game<'_>) {
    let save: GameSnapshot =
        serde_json::from_slice(&serde_json::to_vec(&g.snapshot()).unwrap()).unwrap();
    let world = World::restore(g.world.forms, g.world.placed, &save.sim).unwrap();
    *g = Game::restore(g.data, world, config(), &save).unwrap();
}

#[test]
fn t160c_editor_trip_uses_original_pose_and_schedule_once() {
    for (patch, prefix) in [(None, false), (Some("key"), true), (Some("paired"), false)] {
        fixture(
            Case {
                editor: true,
                patch,
                rename: prefix,
                prefix,
                shift: if prefix { 300 } else { 0 },
                ..Default::default()
            },
            |g, id| {
                let actor = id(20);
                g.set_actor_place(actor, Some(id(11)), [540., 0., 0.], -1.)
                    .unwrap();
                if prefix {
                    g.world.add_item(actor, id(4), 1).unwrap();
                }
                t160c_cold(g);
                g.choose_packages_now(); // 07:59
                assert!(g.world.lock_of(id(23)).unwrap().locked);
                advance(g, 0.02);
                assert_eq!(
                    g.extra.get(&actor).and_then(|e| e.current_package),
                    Some(id(5))
                );
                advance(g, 0.02);
                assert_eq!(g.cell_of(actor), Some(id(11)));
                t160c_cold(g);
                advance(g, 0.015);
                assert_eq!(g.cell_of(actor), Some(id(10)));
                assert_eq!(g.world.peek(actor).unwrap().pos[0], 80.);
                assert!(!g.extra[&actor].package_goal_met);
                t160c_cold(g);
                let serial = g.world.lock_serial();
                advance(g, 0.03);
                let leaves = if patch == Some("paired") { 2 } else { 1 };
                assert_eq!(g.world.lock_serial() - serial, leaves);
                let at = g.world.peek(actor).unwrap();
                assert_eq!((at.pos, at.rot[2]), ([0.; 3], 1.25));
                assert!(g.extra[&actor].package_goal_met);
                assert!(!g.world.lock_of(id(22)).unwrap().locked);
                assert!(!g.world.lock_of(id(23)).unwrap().locked);
                let done = |game: &Game<'_>| {
                    game.events.iter().filter(|e| matches!(
                &e.kind, fnv_game::trace::EventKind::BlockRun { on: Some(who), .. } if *who == actor
            )).count()
                };
                assert_eq!(done(g), 1);
                t160c_cold(g);
                let serial = g.world.lock_serial();
                advance(g, 11.91);
                assert_eq!(g.world.lock_serial(), serial);
                assert!(!g.world.lock_of(id(23)).unwrap().locked);
                assert_eq!(done(g), 0);
                advance(g, 0.1);
                assert_eq!(g.world.lock_serial() - serial, leaves);
                assert!(g.world.lock_of(id(22)).unwrap().locked);
                assert!(g.world.lock_of(id(23)).unwrap().locked);
                t160c_cold(g);
                advance(g, 0.1);
                assert!(g.world.lock_of(id(23)).unwrap().locked);
                assert_eq!(done(g), 0);
            },
        );
    }
}

#[test]
fn t160c_editor_eligibility_and_winning_package() {
    for gate in [
        "outsider",
        "key_only",
        "no_key",
        "script",
        "missing",
        "dead",
        "deleted",
        "disabled",
        "restrained",
        "combat",
        "priority",
        "service_only",
        "fallout",
        "key",
        "loaded",
        "closed",
    ] {
        fixture(
            Case {
                editor: true,
                patch: Some(gate),
                fallout: gate == "fallout",
                ..Default::default()
            },
            |g, id| {
                let actor = id(20);
                g.set_actor_place(actor, Some(id(11)), [540., 0., 0.], 0.)
                    .unwrap();
                if matches!(gate, "key" | "key_only") {
                    g.world.add_item(actor, id(4), 1).unwrap();
                }
                advance(g, 0.1);
                match gate {
                    "dead" => g.extra.entry(actor).or_default().dead = true,
                    "disabled" => g.world.set_enabled(actor, false).unwrap(),
                    "deleted" => g.world.set_deleted(actor, true).unwrap(),
                    "restrained" => g.extra.entry(actor).or_default().restrained = true,
                    "combat" => assert!(g.start_combat(actor, FormId::PLAYER_REF)),
                    "loaded" => {
                        g.loaded_cells.insert(id(11));
                    }
                    "closed" => {
                        g.oblivion_world.gates.closed_gates.insert(id(23));
                    }
                    "key" => {
                        g.world.remove_item(actor, id(4), 1).unwrap();
                    }
                    _ => {}
                }
                advance(g, 0.2);
                advance(g, 0.2);
                assert!(g.world.lock_of(id(22)).unwrap().locked, "{gate}");
                assert_eq!(
                    g.cell_of(actor),
                    Some(id(if matches!(gate, "service_only" | "key_only") {
                        10
                    } else {
                        11
                    })),
                    "{gate}"
                );
            },
        );
    }
}

#[test]
fn t160c_editor_continue_near_holds_until_player_leaves() {
    fixture(
        Case {
            editor: true,
            ..Default::default()
        },
        |g, id| {
            let actor = id(20);
            g.set_actor_place(actor, Some(id(11)), [540., 0., 0.], 0.)
                .unwrap();
            for _ in 0..3 {
                advance(g, 0.1);
            }
            assert!(!g.world.lock_of(id(23)).unwrap().locked);
            g.set_actor_place(FormId::PLAYER_REF, Some(id(10)), [0.; 3], 0.)
                .unwrap();
            advance(g, 12.);
            assert_eq!(g.package_held(actor), Some("continue if PC near"));
            assert!(!g.world.lock_of(id(23)).unwrap().locked);
            g.set_actor_place(FormId::PLAYER_REF, Some(id(11)), [0.; 3], 0.)
                .unwrap();
            advance(g, 0.1);
            assert!(g.world.lock_of(id(23)).unwrap().locked);
        },
    );
}

#[test]
fn t160c_editor_origin_must_exist_and_be_finite() {
    fixture(
        Case {
            editor: true,
            ..Default::default()
        },
        |g, id| {
            let actor = id(20);
            g.set_actor_place(actor, Some(id(11)), [540., 0., 0.], 0.)
                .unwrap();
            let save = g.snapshot();
            for missing in ["placement", "cell", "position", "heading"] {
                let mut refs = RefTable::default();
                refs.refs = g.world.placed.refs.clone();
                refs.by_cell = g.world.placed.by_cell.clone();
                refs.cell_world = g.world.placed.cell_world.clone();
                match missing {
                    "placement" => {
                        refs.refs.remove(&actor);
                    }
                    "cell" => refs.refs.get_mut(&actor).unwrap().cell = None,
                    "position" => refs.refs.get_mut(&actor).unwrap().pos[0] = f32::NAN,
                    _ => refs.refs.get_mut(&actor).unwrap().rot[2] = f32::INFINITY,
                }
                let world = World::restore(g.world.forms, &refs, &save.sim).unwrap();
                let mut cold = Game::restore(g.data, world, config(), &save).unwrap();
                advance(&mut cold, 0.1);
                advance(&mut cold, 0.1);
                assert_eq!(cold.cell_of(actor), Some(id(11)), "{missing}");
                assert!(cold.world.lock_of(id(23)).unwrap().locked);
            }
        },
    );
}

#[test]
fn t160c_installed_service_returns_from_market_to_editor_location() {
    let Some(root) = std::env::var_os("NVF_OBLIVION_DATA") else {
        return;
    };
    let mut dir = std::path::PathBuf::from(root);
    if !dir.join("Oblivion.esm").is_file() {
        dir.push("Data");
    }
    let plugin = Plugin::open(dir.join("Oblivion.esm")).unwrap();
    let (data, forms, refs) = build_env_from_plugins(true, vec![plugin]);
    let mut g = Game::new(
        &data,
        World::new(&forms, &refs, SimConfig::default()),
        config(),
    );
    let actor = FormId(0x1d211);
    let door = FormId(0x2c3d3);
    let home = refs.get(actor).unwrap();
    let outside = [30531., 69667., 3591.];
    let market = refs.get(door).unwrap().cell.unwrap();
    let cell = refs.exterior_cell_at(market, outside).unwrap();
    g.set_actor_place(actor, Some(cell), outside, 0.).unwrap();
    g.world.advance_to_hour(9.797).unwrap();
    assert!(g.world.lock_of(door).unwrap().locked);
    g.choose_packages_now();
    assert_eq!(g.extra[&actor].current_package, Some(FormId(0x23637)));
    assert_eq!(g.cell_of(actor), Some(cell));
    advance(&mut g, 0.75);
    assert_eq!(g.cell_of(actor), home.cell);
    advance(&mut g, 0.25);
    assert_eq!(g.world.peek(actor).unwrap().pos, home.pos);
    assert!(g.extra[&actor].package_goal_met);
    assert!(!g.world.lock_of(door).unwrap().locked);
}

#[test]
fn t160c_editor_handoff_from_travelling_arrives_only_after_last_leg() {
    use fnv_game::ai::AiPhase;
    fixture(
        Case {
            editor: true,
            ..Default::default()
        },
        |g, id| {
            let actor = id(20);
            g.set_actor_place(actor, Some(id(11)), [540., 0., 0.], 0.)
                .unwrap();
            g.set_ai_phase(actor, Some(AiPhase::Travelling));
            advance(g, 0.1);
            advance(g, 0.1);
            assert_eq!(g.cell_of(actor), Some(id(10)));
            assert!(g.world.lock_of(id(23)).unwrap().locked);
            advance(g, 0.1);
            assert!(g.extra[&actor].package_goal_met);
            assert!(!g.world.lock_of(id(23)).unwrap().locked);
            assert_eq!(g.extra[&actor].ai_phase, Some(AiPhase::There));
        },
    );
}

// This flat collision scene is synthetic, even when exercising a real
// plugin's package and dialogue. The runner has no implicit line-of-sight.
struct TestFloor {
    grid: fnv_world::pathgrid::PathGrid,
    wall: Option<f32>,
    z: f32,
}

impl TestFloor {
    fn new(cell: FormId, wall: Option<f32>, z: f32) -> Self {
        use fnv_world::pathgrid::{PathGrid, PathGridPoint};
        let points = [0., 32., 64.].map(|x| PathGridPoint {
            pos: [x, 0., z],
            connection_count: 1,
            auto_generated: false,
            enabled: true,
        });
        let grid = PathGrid {
            form_id: 50,
            cell: cell.0,
            points: points.to_vec(),
            adjacency: vec![vec![1], vec![2], vec![]],
            inter_cell: vec![],
            ref_links: vec![],
        };
        Self { grid, wall, z }
    }
}

impl fnv_game::ai::headless::Navigation for TestFloor {
    fn grid(&self, cell: FormId) -> Option<&fnv_world::pathgrid::PathGrid> {
        (cell.0 == self.grid.cell).then_some(&self.grid)
    }

    fn speed(&self, _: &Game<'_>, _: FormId) -> f32 {
        60.
    }

    fn walkable(&self, _: &Game<'_>, _: FormId, from: [f32; 3], to: [f32; 3]) -> bool {
        [from, to].iter().all(|p| (p[2] - self.z).abs() <= 3.)
            && !self.wall.is_some_and(|x| (from[0] - x) * (to[0] - x) <= 0.)
    }

    fn contact(&self, g: &Game<'_>, actor: FormId, target: FormId) -> bool {
        let pos = |id| g.world.peek(id).map(|s| s.pos).or_else(|| g.world.placed.get(id).map(|p| p.pos));
        g.cell_of(actor).is_some_and(|cell| {
            let at = g.world.placed.exterior_cell_at(cell, pos(actor).unwrap()).unwrap_or(cell);
            self.grid(at).is_some()
        }) && self.walkable(g, actor, pos(actor).unwrap(), pos(target).unwrap())
    }
}

struct PortalFloor(TestFloor, TestFloor, Option<&'static str>, TestFloor);

impl fnv_game::ai::headless::Navigation for PortalFloor {
    fn door_contact(&self, g: &Game<'_>, a: FormId, door: FormId) -> bool {
        self.2 != Some("sight") && self.contact(g, a, door)
    }
    fn remote_landing_clear(&self, game: &Game<'_>, actor: FormId, cell: FormId, feet: [f32; 3]) -> bool {
        // Simulate occupancy changing when the activation hook publishes the actor,
        // and simulate a provider without remote exterior/interior coverage for "detached".
        self.2 != Some("detached")
            && (self.2 != Some("occupied_after_hook") || !game.action_refs.values().any(|id| *id == actor))
            && self.landing_clear(game, actor, cell, feet)
    }
    fn landing_clear(&self, _: &Game<'_>, _: FormId, cell: FormId, feet: [f32; 3]) -> bool {
        self.2 != Some("landing") && self.grid(cell).is_some() && (feet == [450., 0., 0.] || (self.2 == Some("multi") && feet == [80., 0., 0.]))
    }
    fn grid(&self, cell: FormId) -> Option<&fnv_world::pathgrid::PathGrid> {
        self.0.grid(cell).or_else(|| self.1.grid(cell)).or_else(|| self.3.grid(cell))
    }
    fn speed(&self, _: &Game<'_>, _: FormId) -> f32 { 60. }
    fn walkable(&self, g: &Game<'_>, a: FormId, from: [f32; 3], to: [f32; 3]) -> bool {
        self.0.walkable(g, a, from, to)
    }
    fn contact(&self, g: &Game<'_>, a: FormId, target: FormId) -> bool {
        self.0.contact(g, a, target) || self.1.contact(g, a, target) || self.3.contact(g, a, target)
    }
}

#[test]
fn headless_portal_rechecks_permissions_and_coverage() {
    for mode in ["off", "lock", "script", "parent", "broken", "partner", "missing", "wall", "late", "landing", "sight", "cold", "detached", "combat", "target"] {
        fixture(Case { portal: true, patch: Some(mode), wall: (mode == "wall").then_some(15.), ..Default::default() }, |g, id| {
            g.cfg.headless_packages = true;
            let actor = id(20);
            g.set_loaded([id(10), id(11)].into_iter().collect());
            advance(g, 1.1);
            g.frames(6);
            match mode {
                "late" => g.world.lock(id(22), Some(100)).unwrap(),
                "detached" => g.set_loaded([id(10)].into_iter().collect()),
                "combat" => { assert!(g.start_combat(actor, FormId::PLAYER_REF)); }
                "cold" => {
                    g.world.set_enabled(id(23), false).unwrap();
                    t160c_cold(g);
                    g.cfg.headless_packages = true;
                }
                _ => {}
            }
            g.frames(150);
            assert_eq!(g.cell_of(actor), Some(id(10)), "{mode}");
            assert!(!g.extra.get(&actor).is_some_and(|e| e.package_goal_met), "{mode}");
        });
    }
}

#[test]
fn headless_portal_remapped_cold_and_follow() {
    for follow in [false, true] {
        fixture(Case { portal: true, rename: true, shift: 730, prefix: true, companion: follow.then_some(1), ..Default::default() }, |g, id| {
            let actor = id(20);
            g.cfg.headless_packages = true;
            g.set_loaded([id(10), id(11)].into_iter().collect());
            if follow {
                g.set_actor_place(id(29), Some(id(11)), [540., 0., 0.], 0.).unwrap();
            }
            advance(g, 1.1);
            g.frames(15);
            let x = g.world.peek(actor).unwrap().pos[0];
            assert!(x > 0. && x < 64., "{x}");
            t160c_cold(g);
            g.cfg.headless_packages = true;
            // The activation counter is session-local. Verify the restored package
            // identity and hold that activation through the crossing.
            assert_eq!(g.extra[&actor].current_package, Some(id(5)));
            let generation = g.extra[&actor].package_activation_gen;
            for _ in 0..180 {
                g.tick();
                if g.cell_of(actor) == Some(id(11)) { break; }
            }
            assert_eq!(g.world.peek(actor).unwrap().pos, [450., 0., 0.]);
            assert!(!g.extra[&actor].package_goal_met);
            assert_eq!(g.extra[&actor].package_activation_gen, generation);
            t160c_cold(g);
            g.cfg.headless_packages = true;
            g.frames(180);
            assert_eq!(g.extra[&actor].package_goal_met, !follow);
            assert!(g.world.peek(actor).unwrap().pos[0] > 500.);
            assert!(!g.take_teleported().contains(&actor));
        });
    }
}

#[test]
fn headless_portal_player_leg_requires_actual_crossing() {
    for kind in [1, 2] {
        for portal in [false, true] {
            fixture(Case { portal: true, companion: Some(kind), patch: Some("player"), ..Default::default() }, |g, id| {
                let (actor, pc) = (id(20), FormId::PLAYER_REF);
                g.cfg.headless_packages = true;
                g.set_actor_place(pc, Some(id(10)), [58., 0., 0.], 0.).unwrap();
                g.set_loaded([id(10), id(11)].into_iter().collect());
                advance(g, 1.1);
                assert_eq!(g.extra[&actor].current_package, Some(id(5)));
                if kind == 2 {
                    g.frames(90);
                    assert_eq!(g.cell_of(actor), Some(id(10)));
                    assert_eq!(g.world.peek(actor).unwrap().pos[0], 64.);
                }
                if portal {
                    g.activate(pc, id(22), fnv_game::game::ActMode::Hand).unwrap();
                    assert!(g.oblivion_scripts.companion_arrivals.contains_key(&actor));
                }
                g.set_actor_place(pc, Some(id(11)), [520., 0., 0.], 0.).unwrap();
                g.set_loaded([id(10), id(11)].into_iter().collect());
                for _ in 0..160 {
                    g.tick();
                    if g.cell_of(actor) == Some(id(11)) { break; }
                }
                assert_eq!(g.cell_of(actor), Some(id(if portal { 11 } else { 10 })), "{kind} {portal}");
                assert!(!g.extra[&actor].package_goal_met);
                assert!(!g.oblivion_scripts.companion_arrivals.contains_key(&actor));
            });
        }
    }
}

#[test]
fn headless_portal_key_and_must_complete() {
    for mode in ["lock", "mandatory"] {
        fixture(Case { portal: true, patch: Some(mode), ..Default::default() }, |g, id| {
            let actor = id(20);
            g.cfg.headless_packages = true;
            g.set_loaded([id(10), id(11)].into_iter().collect());
            advance(g, 1.1);
            if mode == "lock" {
                assert!(g.npc_door_locked_against(actor, id(22)));
                g.world.add_item(actor, id(4), 1).unwrap();
            }
            for _ in 0..150 {
                g.tick();
                if g.cell_of(actor) == Some(id(11)) { break; }
            }
            assert_eq!(g.cell_of(actor), Some(id(11)), "{mode}");
            assert!(!g.extra[&actor].package_goal_met);
            if mode == "mandatory" { assert_eq!(g.package_held(actor), Some("must complete")); }
        });
    }
}

#[test]
fn headless_portal_two_directed_legs() {
    fixture(Case { portal: true, patch: Some("multi"), ..Default::default() }, |g, id| {
        let actor = id(20);
        g.cfg.headless_packages = true;
        g.set_loaded([id(10), id(11), id(13)].into_iter().collect());
        advance(g, 1.1);
        let mut legs = vec![];
        for _ in 0..180 {
            g.tick();
            if g.take_teleported().contains(&actor) {
                legs.push((g.cell_of(actor).unwrap(), g.world.peek(actor).unwrap().pos[0]));
                assert!(!g.extra[&actor].package_goal_met);
            }
        }
        assert_eq!(legs, [(id(13), 450.), (id(11), 80.)]);
    });
}

#[test]
fn headless_portal_travel() {
    fixture(Case { portal: true, ..Default::default() }, |g, id| {
        g.cfg.headless_packages = true;
        let actor = id(20);
        g.set_loaded([id(10), id(11)].into_iter().collect());
        advance(g, 1.1);
        assert_eq!(g.extra[&actor].current_package, Some(id(5)));
        for _ in 0..180 {
            g.tick();
            if g.cell_of(actor) == Some(id(11)) { break; }
        }
        assert_eq!(g.cell_of(actor), Some(id(11)));
        assert_eq!(g.world.peek(actor).unwrap().pos, [450., 0., 0.]);
        assert!(!g.extra[&actor].package_relocated);
        assert!(!g.extra[&actor].package_goal_met);
    });
}

#[test]
fn headless_pkg_travel_steps_and_finishes_once() {
    fixture(Case { navigation: true, ..Default::default() }, |g, id| {
        g.cfg.headless_packages = true;
        let actor = id(20);
        g.set_loaded([id(10)].into_iter().collect());
        let marker = g.world.get(id(21)).unwrap();
        marker.cell = Some(id(10));
        marker.pos = [64., 0., 0.];
        advance(g, 1.1);
        assert_eq!(g.extra[&actor].current_package, Some(id(5)));
        g.tick();
        let x = g.world.get(actor).unwrap().pos[0];
        assert!(x > 0. && x < 64., "first step {x}");
        assert!(!g.extra[&actor].package_goal_met);
        for _ in 0..100 {
            g.tick();
        }
        assert!(g.extra[&actor].package_goal_met);
        assert_eq!(
            g.events
                .iter()
                .filter(|e| matches!(&e.kind,
            fnv_game::trace::EventKind::BlockRun { on: Some(who), .. } if *who == actor))
                .count(),
            1
        );
    });
}

#[test]
fn headless_pkg_installed_mandatory_find() {
    let Some(root) = std::env::var_os("NVF_OBLIVION_DATA") else { return };
    let plugin = Plugin::open(Path::new(&root).join("Data/Oblivion.esm")).unwrap();
    let (mut data, forms, refs) = build_env_from_plugins(true, vec![plugin]);
    data.headless_navigation = Some(std::sync::Arc::new(TestFloor::new(FormId(0x173ad), None, -267.)));
    let mut game = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), config());
    game.cfg.headless_packages = true;
    let actor = FormId(0x26d9c);
    let target = FormId(0x26d9e);
    let cell = FormId(0x173ad);
    game.world.advance_to_hour(10.).unwrap();
    game.set_actor_place(actor, Some(cell), [-320., 470., -267.], 0.).unwrap();
    game.set_loaded([cell].into_iter().collect());
    assert!(game.set_stage(FormId(0x35ca8), 90));
    game.evaluate_package(actor);
    assert_eq!(game.extra[&actor].current_package, Some(FormId(0x363d4)));
    game.tick();
    assert!(game.events.iter().any(|e| matches!(e.kind,
        fnv_game::trace::EventKind::ActorConversationStarted { speaker, target: listener, .. }
            if speaker == actor && listener == target)));
    assert_eq!(game.quest_state(FormId(0x35ca8)).stage(), 91);
    game.frames(10);
    assert_eq!(
        game.events
            .iter()
            .filter(|e| matches!(e.kind,
        fnv_game::trace::EventKind::ActorConversationStarted { speaker, .. } if speaker == actor))
            .count(),
        1
    );
    assert!(game.events.iter().any(|e| matches!(&e.kind,
        fnv_game::trace::EventKind::LineStarted { info, .. } if *info == FormId(0x36607))));
    drop(game);
    // The script runner must also opt in when supplied a verified scene.
    // Use the speaker's own cell so this does not rely on reindexing Given::Place.
    let home = refs.get(actor).unwrap();
    let cell = home.cell.unwrap();
    let mut near = home.pos;
    near[0] += 38.;
    let input = fnv_game::runner::parse_input_value(&serde_json::json!({
        "format": "fnv.script.actions/1",
        "new_game": false,
        "given": [
            {"kind":"quest","quest":"MS26","stage":90,"running":true,"done":[90]},
            {"kind":"global","name":"GameHour","value":10.0},
            {"kind":"place","ref":"AudensAvidiusRef","cell":cell.to_string(),"pos":near},
            {"kind":"place","ref":"player","cell":cell.to_string(),"pos":home.pos}
        ],
        "actions": [
            {"op":"wait_frames","frames":12},
            {"op":"get_quest","quest":"MS26","fields":["stage"],"label":"readback"}
        ]
    }))
    .unwrap();
    for wall in [Some(home.pos[0] + 15.), None] {
        data.headless_navigation = Some(std::sync::Arc::new(TestFloor::new(cell, wall, home.pos[2])));
        let trace = fnv_game::runner::run(&data, &forms, &refs, &input).unwrap();
        assert_eq!(trace["given_errors"], serde_json::json!([]));
        assert_eq!(trace["observations"][0]["stage"], if wall.is_some() { 90 } else { 91 });
    }
}

#[test]
fn headless_pkg_denies_unknown_blocked_or_inactive() {
    for mode in [
        "off",
        "unknown",
        "wall",
        "layer",
        "cell",
        "hours",
        "deleted",
        "disabled",
        "combat",
        "absent",
        "reverse",
        "restrained",
        "fallout",
        "menu",
        "link",
    ] {
        let case = Case {
            navigation: mode != "unknown",
            fallout: mode == "fallout",
            wall: (mode == "wall").then_some(12.),
            patch: match mode {
                "hours" => Some("hours"),
                "absent" => Some("target"),
                _ => None,
            },
            ..Default::default()
        };
        fixture(case, |g, id| {
            g.cfg.headless_packages = mode != "off";
            let actor = id(20);
            g.set_loaded([id(10)].into_iter().collect());
            let start = if mode == "reverse" { 64. } else { 0. };
            g.set_actor_place(actor, Some(id(10)), [start, 0., 0.], 0.).unwrap();
            if mode != "absent" {
                let marker = g.world.get(id(21)).unwrap();
                if mode != "cell" {
                    marker.cell = Some(id(10));
                }
                marker.pos = [64. - start, 0., if mode == "layer" { 3872. } else { 0. }];
            }
            match mode {
                "disabled" => g.world.set_enabled(id(21), false).unwrap(),
                "deleted" => g.world.set_deleted(id(21), true).unwrap(),
                "restrained" => g.extra.entry(actor).or_default().restrained = true,
                "link" => {
                    g.oblivion_scripts.linked_pathpoints_enabled.insert(id(22), false);
                }
                _ => {}
            }
            advance(g, 1.1);
            if mode == "combat" {
                assert!(g.start_combat(actor, FormId::PLAYER_REF));
            }
            if mode == "menu" {
                g.open_menu(1001);
            }
            for _ in 0..5 {
                g.tick();
            }
            assert_eq!(g.world.get(actor).unwrap().pos[0], start, "{mode}");
            assert!(!g.extra.get(&actor).is_some_and(|e| e.package_goal_met), "{mode}");
        });
    }
}

#[test]
fn headless_pkg_remapped_cold_travel() {
    fixture(Case { navigation: true, rename: true, shift: 730, prefix: true, ..Default::default() }, |g, id| {
        let actor = id(20);
        g.cfg.headless_packages = true;
        g.set_loaded([id(10)].into_iter().collect());
        g.set_actor_place(id(21), Some(id(10)), [64., 0., 0.], 0.).unwrap();
        advance(g, 1.1);
        g.frames(12);
        let before = g.world.get(actor).unwrap().pos;
        assert!(before[0] > 0. && before[0] < 32.);
        t160c_cold(g);
        g.cfg.headless_packages = true;
        g.tick();
        assert_eq!(g.world.get(actor).unwrap().pos[0], before[0] + 1.);
        g.frames(80);
        assert!(g.extra[&actor].package_goal_met);
        assert!(g.extra[&actor].package_goal_met_at.is_some());
        t160c_cold(g);
        g.cfg.headless_packages = true;
        g.frames(10);
        assert!(g.extra[&actor].package_goal_met);
        // The session timestamp is deliberately absent after cold restore.
        assert_eq!(g.extra[&actor].package_goal_met_at, None);
        assert!(!g.events.iter().any(|e| matches!(&e.kind,
            fnv_game::trace::EventKind::BlockRun { on: Some(who), .. } if *who == actor)));
    });
}

#[test]
fn headless_pkg_find_requires_live_clear_target_and_mandatory_hello() {
    for mode in ["clear", "dead", "disabled", "wall", "no_line", "too_far", "absent"] {
        let case = Case {
            navigation: true,
            find_actor: true,
            wall: (mode == "wall").then_some(10.),
            patch: if mode == "absent" {
                Some("target")
            } else if mode == "no_line" {
                Some("mandatory")
            } else {
                None
            },
            ..Default::default()
        };
        fixture(case, |g, id| {
            g.cfg.headless_packages = true;
            g.set_loaded([id(10)].into_iter().collect());
            let (actor, target) = (id(20), id(21));
            if mode != "absent" {
                let x = if mode == "too_far" { 500. } else { 24. };
                g.set_actor_place(target, Some(id(10)), [x, 0., 0.], 0.).unwrap();
            }
            if mode == "dead" {
                g.extra.entry(target).or_default().dead = true;
            }
            if mode == "disabled" {
                g.world.set_enabled(target, false).unwrap();
            }
            advance(g, 1.1);
            g.tick();
            assert_eq!(g.extra[&actor].package_goal_met, mode == "clear", "{mode}");
        });
    }
}

#[test]
fn headless_pkg_installed_travel_uses_grid_and_real_dialogue() {
    let Some(root) = std::env::var_os("NVF_OBLIVION_DATA") else { return };
    let plugins = [Plugin::open(Path::new(&root).join("Data/Oblivion.esm")).unwrap()];
    let lo = LoadOrder::new(&plugins).unwrap();
    let cell = FormId(0x19a52);
    let grid = fnv_world::pathgrid::PathGrid::from_load_order(&lo).remove(&cell.0).unwrap();
    let (mut data, forms, refs) = build_env_from_plugins(true, Vec::from(plugins));
    data.headless_navigation = Some(std::sync::Arc::new(TestFloor { grid, z: 3163.5, wall: None }));
    let mut game = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), config());
    game.cfg.headless_packages = true;
    game.cfg.modal_message_boxes = false;
    let actor = FormId(0x133d4);
    let quest = FormId(0x133bf);
    game.set_loaded([cell].into_iter().collect());
    assert!(game.set_stage(quest, 20));
    assert_eq!(game.start_dialogue(actor, Some(FormId(0x133ad))).unwrap(), FormId(0x5e371));
    game.end_dialogue();
    assert_eq!(game.quest_state(quest).stage(), 200);
    game.evaluate_package(actor);
    assert_eq!(game.extra[&actor].current_package, Some(FormId(0x5de6b)));
    game.frames(240);
    let feet = game.world.get(actor).unwrap().pos;
    let goal = refs.get(FormId(0x5ddda)).unwrap().pos;
    assert!((feet[0] - goal[0]).hypot(feet[1] - goal[1]).hypot(feet[2] - goal[2]) <= 8., "{feet:?}");
    assert!(game.events.iter().any(|e| matches!(&e.kind,
        fnv_game::trace::EventKind::BlockRun { on: Some(who), block, .. }
            if *who == actor && block == "OnPackageDone")));
    game.cfg.frame_seconds = 0.25;
    game.frames(150);
    assert_eq!(game.quest_state(quest).stage(), 201);
}

#[test]
fn headless_pkg_installed_knights_layer_and_end_script() {
    let Some(root) = std::env::var_os("NVF_OBLIVION_DATA") else { return };
    let plugins =
        ["Oblivion.esm", "Knights.esp"].map(|name| Plugin::open(Path::new(&root).join("Data").join(name)).unwrap());
    let lo = LoadOrder::new(&plugins).unwrap();
    let cell = FormId(0x0100_1c58);
    let actor = FormId(0x0100_1c79);
    let grid = fnv_world::pathgrid::PathGrid::from_load_order(&lo).remove(&cell.0).unwrap();
    let (mut data, forms, refs) = build_env_from_plugins(true, Vec::from(plugins));
    let start = grid.points[15].pos;
    data.headless_navigation = Some(std::sync::Arc::new(TestFloor { grid, z: -160., wall: None }));
    let mut game = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), config());
    game.cfg.headless_packages = true;
    game.cfg.modal_message_boxes = false;
    game.world.set_enabled(FormId(0x0100_1c84), true).unwrap();
    game.set_loaded([cell].into_iter().collect());
    let fin = FormId(0x0100_2d37);
    assert!(game.set_stage(fin, 90));
    game.evaluate_package(actor);
    assert_eq!(game.extra[&actor].current_package, Some(FormId(0x0100_2d88)));
    let original = game.world.get(actor).unwrap().pos;
    game.frames(10);
    assert_eq!(game.world.get(actor).unwrap().pos, original);
    assert_eq!(game.quest_state(fin).stage(), 90);
    // Synthetic precondition on the reachable deck. Never join the buried pose.
    game.set_actor_place(actor, Some(cell), start, 0.).unwrap();
    game.frames(210);
    assert_eq!(game.quest_state(fin).stage(), 200);
    assert_eq!(
        game.events
            .iter()
            .filter(|e| matches!(&e.kind,
        fnv_game::trace::EventKind::BlockRun { on: Some(who), block, .. }
            if *who == actor && block == "OnPackageDone"))
            .count(),
        1
    );
}

#[path = "oblivion_lowproc_travel/companions.rs"]
mod companions;

#[path = "oblivion_lowproc_travel/destinations.rs"]
mod destinations;

#[path = "oblivion_lowproc_travel/seams.rs"]
mod seams;

// The aggregate scan has a minimum step independent of the per-actor deadlines.
#[test]
fn package_clock_cold_scan_matches_uninterrupted() {
    fn round_trip(g: &Game<'_>) -> GameSnapshot {
        use fnv_game::snapshot_serde::{snapshot_from_slice, snapshot_to_vec};
        let s = g.checked_snapshot().unwrap();
        let decoded = snapshot_from_slice(&snapshot_to_vec(&s).unwrap()).unwrap();
        assert_eq!(decoded.package_scan_due, s.package_scan_due);
        decoded
    }

    for case in [
        Case::default(),
        Case { rename: true, shift: 730, prefix: true, ..Default::default() },
        Case { patch: Some("hours"), ..Default::default() },
        Case { filler: 600, ..Default::default() },
    ] {
        fixture(case, |g, id| {
            g.cfg.package_interval = Some(0.125);
            g.cfg.frame_seconds = 0.0625;
            g.set_loaded([id(10)].into_iter().collect());
            g.frames(2);
            let save = round_trip(g);
            assert_eq!(save.package_scan_due, Some(0.3125));
            let world = World::restore(g.world.forms, g.world.placed, &save.sim).unwrap();
            let mut cold = Game::restore(g.data, world, g.cfg, &save).unwrap();
            g.events.clear();
            cold.events.clear();
            for i in 0..360 {
                if (2..=4).contains(&i) {
                    let s = round_trip(&cold);
                    let w = World::restore(g.world.forms, g.world.placed, &s.sim).unwrap();
                    cold = Game::restore(g.data, w, g.cfg, &s).unwrap();
                }
                if i < 6 {
                    assert_eq!(cold.snapshot().package_scan_due, g.snapshot().package_scan_due);
                }
                g.tick();
                cold.tick();
                assert_eq!(cold.time, g.time);
                assert_eq!(cold.extra[&id(20)].package_due, g.extra[&id(20)].package_due, "tick {i}");
                assert_eq!(cold.events, g.events);
                cold.events.clear();
                g.events.clear();
            }
        });
    }
}

#[test]
fn package_clock_host_bounds_and_cell_invalidation() {
    fixture(Case::default(), |g, id| {
        g.time = 10.0;
        let mut s = g.checked_snapshot().unwrap();
        let mut cfg = config();
        cfg.package_interval = Some(0.125);
        for (due, expected) in [
            (None, 0.0),
            (Some(-1.0), 0.0),
            (Some(f64::NAN), 0.0),
            (Some(f64::INFINITY), 0.0),
            (Some(0.0), 0.0),
            (Some(9.0), 9.0),
            (Some(10.25), 10.25),
            (Some(10.25_f64.next_up()), 0.0),
            (Some(11.0), 0.0),
        ] {
            s.package_scan_due = due;
            let w = World::restore(g.world.forms, g.world.placed, &s.sim).unwrap();
            let mut cold = Game::restore(g.data, w, cfg, &s).unwrap();
            assert_eq!(cold.snapshot().package_scan_due, Some(expected));
            cold.set_loaded([id(10)].into_iter().collect());
            assert_eq!(cold.snapshot().package_scan_due, Some(0.0));
            cold.tick();
            assert!(cold.extra[&id(20)].package_due.is_some());
        }
    });
}

#[test]
fn package_clock_legacy_and_unscheduled_saves() {
    for fallout in [false, true] {
        fixture(Case { fallout, ..Default::default() }, |g, _| {
            for interval in [None, Some(0.0), Some(-1.0), Some(1.0)] {
                g.cfg.package_interval = interval;
                let mut json = serde_json::to_value(g.checked_snapshot().unwrap()).unwrap();
                let enabled = !fallout && interval == Some(1.0);
                assert_eq!(json.get("package_scan_due").is_some(), enabled);
                json.as_object_mut().unwrap().remove("package_scan_due");
                let mut s: GameSnapshot = serde_json::from_value(json).unwrap();
                assert_eq!(s.package_scan_due, None);
                if !enabled {
                    s.package_scan_due = Some(s.time + 0.5);
                }
                let w = World::restore(g.world.forms, g.world.placed, &s.sim).unwrap();
                let cold = Game::restore(g.data, w, g.cfg, &s).unwrap();
                assert_eq!(cold.snapshot().package_scan_due, enabled.then_some(0.0));
            }
        });
    }
}

#[path = "oblivion_lowproc_travel/ordinary_tnam.rs"]
mod ordinary_tnam;

#[path = "oblivion_lowproc_travel/sleep_package.rs"]
mod sleep_package;

#[path = "oblivion_lowproc_travel/phase_resume.rs"]
mod phase_resume;

#[path = "oblivion_lowproc_travel/doors_122.rs"]
mod doors_122;
#[path = "oblivion_lowproc_travel/wander_129b.rs"]
mod wander_129b;
#[path = "oblivion_lowproc_travel/portal_approach_138.rs"]
mod portal_approach_138;
#[path = "oblivion_lowproc_travel/ambush_portal_152.rs"]
mod ambush_portal_152;

#[test]
fn meeting_116_low_npc_travels_only_to_marker_space() {
    fixture(Case { companion: Some(9), navigation: true, ..Default::default() }, |g, id| {
        g.cfg.headless_packages = true;
        let actor = id(20);
        advance(g, 1.1);
        assert_eq!(g.select_package(actor), Some(id(5)));
        advance(g, 0.25);
        assert_eq!(g.cell_of(actor), Some(id(11)));
        assert!(!g.extra[&actor].package_goal_met);
    });
}

#[test]
fn meeting_116_loaded_npc() {
    meeting_116_marker(Some(9));
}

#[test]
fn meeting_116_loaded_player() {
    meeting_116_marker(None);
}

fn meeting_116_marker(kind: Option<u8>) {
    fixture(Case { navigation: true, meeting: true, companion: kind, ..Default::default() }, |g, id| {
        let actor = id(20);
        g.cfg.headless_packages = true;
        g.set_loaded([id(10)].into_iter().collect());
        g.set_actor_place(id(21), Some(id(10)), [64., 0., 0.], 0.).unwrap();
        g.set_actor_place(FormId::PLAYER_REF, Some(id(10)), [480., 0., 0.], 0.).unwrap();
        advance(g, 1.1);
        assert_eq!(g.extra[&actor].current_package, Some(id(5)));
        g.frames(12);
        assert!(g.world.get(actor).unwrap().pos[0] > 0.);
        assert!(!g.extra[&actor].package_goal_met);
    });
}

fn meeting_done_count(g: &Game<'_>, actor: FormId) -> usize {
    g.events
        .iter()
        .filter(|e| {
            matches!(&e.kind,
                fnv_game::trace::EventKind::BlockRun { on: Some(who), block, .. }
                if *who == actor && block.eq_ignore_ascii_case("OnPackageDone")
            )
        })
        .count()
}

#[test]
fn meeting_116_cold_and_translated_dialogue() {
    for player in [false, true] {
        for remap in [false, true] {
            fixture(
                Case {
                    navigation: true,
                    meeting: true,
                    companion: (!player).then_some(9),
                    rename: remap,
                    shift: if remap { 707 } else { 0 },
                    prefix: remap && !player,
                    ..Default::default()
                },
                |g, id| {
                    let actor = id(20);
                    let listener = if player { FormId::PLAYER_REF } else { id(29) };
                    g.cfg.headless_packages = true;
                    g.set_loaded([id(10)].into_iter().collect());
                    g.set_actor_place(id(21), Some(id(10)), [64., 0., 0.], 0.).unwrap();
                    g.set_actor_place(FormId::PLAYER_REF, Some(id(10)), [60., 0., 0.], 0.).unwrap();
                    g.set_actor_place(listener, Some(id(10)), [450., 0., 0.], 0.).unwrap();
                    advance(g, 1.1);
                    g.frames(12);
                    assert_eq!(g.world.peek(actor).unwrap().pos[0], 12., "player={player} remap={remap}");
                    t160c_cold(g);
                    g.cfg.headless_packages = true;
                    g.frames(85);
                    assert_eq!(g.world.get(actor).unwrap().pos[0], 64.);
                    assert!(!g.extra[&actor].package_goal_met);
                    t160c_cold(g);
                    g.cfg.headless_packages = true;
                    g.set_actor_place(listener, Some(id(10)), [80., 0., 0.], 0.).unwrap();
                    g.tick();
                    assert_eq!(meeting_done_count(g, actor), 1);
                    assert!(g.extra[&actor].package_goal_met);
                    if player {
                        assert_eq!(g.dialogue_actor(), Some(actor));
                    } else {
                        assert!(g.events.iter().any(|e| matches!(e.kind,
                        fnv_game::trace::EventKind::ActorConversationStarted {speaker,target,..}
                        if speaker==actor && target==listener)));
                    }
                    t160c_cold(g);
                    g.cfg.headless_packages = true;
                    g.frames(30);
                    assert_eq!(meeting_done_count(g, actor), 0);
                    assert!(g.extra[&actor].package_goal_met);
                },
            );
        }
    }
}

#[test]
fn meeting_116_refusals() {
    for mode in [
        "wall",
        "blocked_contact",
        "far",
        "disabled",
        "dead",
        "self",
        "absent_other",
        "no_opener",
        "withdraw",
        "zero",
        "stack",
        "hours",
        "off_provider",
        "fallout",
        "remote",
        "target",
        "occupied",
    ] {
        fixture(
            Case {
                navigation: mode != "off_provider",
                meeting: true,
                companion: Some(9),
                wall: match mode {
                    "wall" => Some(20.),
                    "blocked_contact" => Some(68.),
                    _ => None,
                },
                patch: Some(mode),
                fallout: mode == "fallout",
                ..Default::default()
            },
            |g, id| {
                let actor = id(20);
                g.cfg.headless_packages = true;
                g.set_loaded([id(10)].into_iter().collect());
                if mode != "target" && mode != "remote" {
                    g.set_actor_place(id(21), Some(id(10)), [64., 0., 0.], 0.).unwrap();
                }
                g.set_actor_place(
                    id(29),
                    Some(id(10)),
                    [if mode == "far" { 81. } else { 72. }, 0., if mode == "stack" { 12. } else { 0. }],
                    0.,
                )
                .unwrap();
                match mode {
                    "dead" => g.extra.entry(id(29)).or_default().dead = true,
                    "disabled" => g.world.set_enabled(id(29), false).unwrap(),
                    "occupied" => {
                        g.force_greet(id(29), None).unwrap();
                    }
                    _ => {}
                }
                advance(g, 1.1);
                g.frames(100);
                assert_eq!(meeting_done_count(g, actor), 0, "{mode}");
                assert!(!g.events.iter().any(|e|matches!(e.kind,fnv_game::trace::EventKind::ActorConversationStarted{speaker,..} if speaker==actor)),"{mode}");
                if mode == "wall" || mode == "off_provider" || mode == "fallout" {
                    assert_eq!(g.world.get(actor).unwrap().pos[0], 0.);
                }
            },
        );
    }
}

#[test]
fn meeting_116_winning_geometry_and_reentrant_result() {
    for mode in ["rotate", "wide", "replace", "player"] {
        fixture(
            Case {
                meeting: true,
                navigation: true,
                companion: Some(9),
                patch: Some(mode),
                ..Default::default()
            },
            |g, id| {
                let actor = id(20);
                let xyz = |x| if mode == "rotate" { [0., x, 0.] } else { [x, 0., 0.] };
                g.cfg.headless_packages = true;
                g.set_loaded([id(10)].into_iter().collect());
                g.set_actor_place(id(21), Some(id(10)), xyz(64.), 0.).unwrap();
                g.set_actor_place(id(29), Some(id(10)), xyz(if mode == "wide" { 32. } else { 72. }), 0.)
                    .unwrap();
                g.set_actor_place(FormId::PLAYER_REF, Some(id(10)), xyz(76.), 0.).unwrap();
                advance(g, 1.1);
                g.frames(12);
                assert_eq!(meeting_done_count(g, actor), 0);
                g.frames(if mode == "wide" { 4 } else { 52 });
                if mode == "replace" {
                    assert_eq!(g.extra[&actor].current_package, Some(id(6)));
                    assert!(!g.extra[&actor].package_goal_met);
                    assert_eq!(meeting_done_count(g, actor), 0);
                } else {
                    assert_eq!(meeting_done_count(g, actor), 1, "{mode}");
                    assert_eq!(g.dialogue_actor() == Some(actor), mode == "player");
                }
            },
        );
    }
}

#[test]
fn meeting_116_low_permission_and_opt_in() {
    for patch in
        ["lock", "script", "hours", "no_nav", "off", "broken", "target", "package", "absent_other", "self"]
    {
        fixture(
            Case {
                companion: Some(9),
                navigation: patch != "no_nav",
                patch: Some(patch),
                ..Default::default()
            },
            |g, id| {
                g.cfg.headless_packages = true;
                advance(g, 1.1);
                advance(g, 0.25);
                assert_eq!(g.cell_of(id(20)), Some(id(10)), "{patch}");
                assert_eq!(meeting_done_count(g, id(20)), 0);
            },
        );
    }
}

#[test]
fn meeting_116_persistent_marker_after_cold_door_leg() {
    fixture(Case { meeting: true, portal: true, companion: Some(9), ..Default::default() }, |g, id| {
        g.cfg.headless_packages = true;
        let actor = id(20);
        let marker = id(21);
        g.world.get(marker).unwrap().cell = Some(id(13));
        g.set_actor_place(id(29), Some(id(11)), [550., 0., 0.], 0.).unwrap();
        advance(g, 1.1);
        t160c_cold(g);
        g.cfg.headless_packages = true;
        advance(g, 0.25);
        assert_eq!(g.cell_of(actor), Some(id(11)));
        assert_eq!(g.world.get(actor).unwrap().pos[0], 450.);
        assert_eq!(meeting_done_count(g, actor), 0);
        g.set_loaded([id(11)].into_iter().collect());
        g.frames(110);
        assert_eq!(g.cell_of(marker), Some(id(13)));
        assert_eq!(meeting_done_count(g, actor), 1);
    });
}

#[test]
fn meeting_116_zero_player_distance_still_has_a_boundary() {
    fixture(Case { meeting: true, navigation: true, patch: Some("zero_player"), ..Default::default() }, |g, id| {
        let actor = id(20);
        g.cfg.headless_packages = true;
        g.set_loaded([id(10)].into_iter().collect());
        g.set_actor_place(id(21), Some(id(10)), [64., 0., 0.], 0.).unwrap();
        g.set_actor_place(FormId::PLAYER_REF, Some(id(10)), [385., 0., 0.], 0.).unwrap();
        advance(g, 1.1);
        g.frames(80);
        assert_eq!(meeting_done_count(g, actor), 0);
        g.set_actor_place(FormId::PLAYER_REF, Some(id(10)), [384., 0., 0.], 0.).unwrap();
        g.tick();
        assert_eq!(meeting_done_count(g, actor), 1);
    });
}

// Long walk segments use the same real package scheduling as the short test floor.
fn edge_floor(floor: &mut TestFloor, mode: &str) {
    let grid = &mut floor.grid;
    grid.points[1].pos[0] = 320.;
    grid.points[2].pos[0] = 400.;
    grid.adjacency[1].push(0);
    match mode {
        "one_way" => grid.adjacency[1].truncate(1),
        "backwards" => grid.adjacency[0].clear(),
        "no_route" => grid.adjacency[1] = vec![0],
        "tilt" => grid.points[1].pos[2] = 2.,
        "rise" => grid.points[1].pos[2] = 32.,
        "rotate" => {
            for (i, node) in grid.points.iter_mut().enumerate() {
                node.pos = [50., node.pos[0] - 75., 2.];
                if i == 1 {
                    grid.adjacency[i].reverse();
                }
            }
        }
        "cross" | "duplicate" | "isolated" => {
            for (x, y) in if mode == "cross" {
                [(160., -200.), (160., 200.)]
            } else if mode == "duplicate" {
                [(0., 0.), (320., 0.)]
            } else {
                [(160., 1.), (160., 4.)]
            } {
                let mut node = grid.points[0];
                node.pos = [x, y, 0.];
                grid.points.push(node);
                grid.adjacency.push(Vec::new());
            }
            if mode != "isolated" {
                grid.adjacency[3].push(4);
            }
        }
        "no_grid" => grid.cell = 0,
        "void" => floor.z = 10.,
        "invalid" => grid.adjacency[0].push(99),
        "budget" => grid.adjacency[0].resize(4097, 1),
        "nonfinite" => grid.points[1].pos[1] = f32::NAN,
        _ => {}
    }
}

fn on_edge(g: &mut Game<'_>, id: &dyn Fn(u32) -> FormId, feet: [f32; 3], goal: [f32; 3]) {
    g.cfg.headless_packages = true;
    g.set_loaded([id(10)].into_iter().collect());
    g.set_actor_place(id(20), Some(id(10)), feet, 0.).unwrap();
    g.set_actor_place(id(21), Some(id(10)), goal, 0.).unwrap();
    advance(g, 1.1);
    assert_eq!(g.extra[&id(20)].current_package, Some(id(5)));
}

#[test]
fn long_edge_124_real_strides_and_cold_recovery() {
    for mode in ["uninterrupted", "two_way", "one_way", "rotate"] {
        let rotate = mode == "rotate";
        fixture(
            Case {
                navigation: true,
                long_edge: Some(mode),
                rename: rotate,
                prefix: rotate,
                shift: if rotate { 270 } else { 0 },
                ..Default::default()
            },
            |g, id| {
                let actor = id(20);
                let at = |x| if rotate { [50., x - 75., 2.] } else { [x, 0., 0.] };
                on_edge(g, id, at(0.), at(400.));
                for step in 1..=400 {
                    if mode != "uninterrupted" && (step == 144 || step == 177) {
                        t160c_cold(g);
                        g.cfg.headless_packages = true;
                    }
                    g.tick();
                    // The existing Travel minimum radius is eight, including after restore.
                    let expected = at(step.min(392) as f32);
                    let pos = g.world.peek(actor).unwrap().pos;
                    assert!(pos.into_iter().zip(expected).all(|(a, b)| (a - b).abs() < 0.0001),
                        "{mode} step {step}: {pos:?}");
                    assert_eq!(g.extra[&actor].package_goal_met, step >= 392);
                }
                assert_eq!(meeting_done_count(g, actor), 1);
            },
        );
    }
}

#[test]
fn long_edge_124_rejects_invalid_or_ambiguous_geometry() {
    for mode in [
        "cross",
        "duplicate",
        "isolated",
        "backwards",
        "no_route",
        "rise",
        "disabled",
        "invalid",
        "budget",
        "nonfinite",
        "side",
        "above",
        "wall",
        "missing_goal",
        "no_grid",
        "no_nav",
        "void",
        "normal_blocked",
    ] {
        fixture(
            Case {
                navigation: mode != "no_nav",
                long_edge: Some(mode),
                wall: (mode == "wall").then_some(290.),
                ..Default::default()
            },
            |g, id| {
                let feet = [
                    if mode == "normal_blocked" { 128. } else { 160. },
                    if mode == "side" { 0.13 } else { 0. },
                    match mode {
                        "above" => 0.13,
                        "rise" => 16.,
                        _ => 0.,
                    },
                ];
                let goal = [if mode == "missing_goal" { 600. } else { 400. }, 0., 0.];
                on_edge(g, id, feet, goal);
                if mode == "disabled" || mode == "normal_blocked" {
                    g.oblivion_scripts.linked_pathpoints_enabled.insert(id(22), false);
                }
                g.frames(3);
                assert_eq!(g.world.peek(id(20)).unwrap().pos, feet, "{mode}");
                assert!(!g.extra[&id(20)].package_goal_met);
            },
        );
    }
}

#[test]
fn long_edge_124_rechecks_active_winner_and_direction() {
    for mode in ["tilt", "forward", "live_player"] {
        fixture(
            Case { navigation: true, long_edge: Some(mode), patch: Some(mode), ..Default::default() },
            |g, id| {
                let actor = id(20);
                g.set_actor_place(FormId::PLAYER_REF, Some(id(10)), [0.; 3], 0.).unwrap();
                let feet = [160., 0., if mode == "tilt" { 1. } else { 0. }];
                on_edge(g, id, feet, [400., 0., 0.]);
                t160c_cold(g);
                g.cfg.headless_packages = true;
                g.oblivion_scripts.linked_pathpoints_enabled.insert(id(22), false);
                g.tick();
                assert_eq!(g.world.peek(actor).unwrap().pos, feet);
                g.oblivion_scripts.linked_pathpoints_enabled.insert(id(22), true);
                g.tick();
                let pos = g.world.peek(actor).unwrap().pos;
                assert_eq!(pos[0] < 160., mode == "live_player");
                assert!(((pos[0] - 160.).hypot(pos[2] - feet[2]) - 1.).abs() < 0.001, "{mode} {pos:?}");
            },
        );
    }
}

#[test]
fn remote_129a_travel_hands_off_once() {
    for shifted in [false, true] {
        fixture(Case { portal: true, interior_peer: true, rename: shifted, prefix: shifted, shift: if shifted { 730 } else { 0 }, ..Default::default() }, |g, id| {
            g.cfg.headless_packages = true;
            let actor = id(20);
            g.set_loaded([id(10)].into_iter().collect());
            advance(g, 1.1);
            assert_eq!(g.extra[&actor].current_package, Some(id(5)));
            g.frames(12);
            let x = g.world.peek(actor).unwrap().pos[0];
            assert!(x > 0. && x < 90.);
            assert!(g.extra[&actor].low_trip.is_none());
            if shifted {
                t160c_cold(g);
                g.cfg.headless_packages = true;
            }
            for _ in 0..180 {
                g.tick();
                if g.cell_of(actor) == Some(id(11)) { break; }
            }
            assert_eq!(g.cell_of(actor), Some(id(11)));
            assert_eq!(g.world.peek(actor).unwrap().pos, [450., 0., 0.]);
            assert_eq!(g.action_refs.get(&id(22)), Some(&actor));
            assert!(!g.loaded_cells.contains(&id(11)));
            assert!(g.extra[&actor].low_trip.is_some());
            assert!(!g.extra[&actor].package_relocated);
            assert!(!g.extra[&actor].package_goal_met);
            if shifted { t160c_cold(g); }
            advance(g, 0.001);
            assert_eq!(g.world.peek(actor).unwrap().pos[0], 450.);
            assert_eq!(meeting_done_count(g, actor), 0);
            advance(g, 0.5);
            assert_eq!(g.world.peek(actor).unwrap().pos[0], 540.);
            assert_eq!(meeting_done_count(g, actor), 1);
            advance(g, 0.1);
            assert_eq!(meeting_done_count(g, actor), 1);
            assert!(g.extra[&actor].low_trip.is_none());
            assert!(g.extra[&actor].package_goal_met);
        });
    }
}

#[test]
fn remote_129a_rejects_invalid_exits_and_other_processes() {
    for mode in ["off", "partner", "missing", "target", "broken", "script", "parent", "lock",
                 "landing", "sight", "wall", "late", "no_low", "provider", "fallout", "occupied_after_hook"] {
        fixture(Case {
            portal: mode != "provider" && mode != "fallout",
            interior_peer: true,
            fallout: mode == "fallout",
            patch: Some(mode),
            wall: (mode == "wall").then_some(15.),
            ..Default::default()
        }, |g, id| {
            g.cfg.headless_packages = true;
            let actor = id(20);
            g.set_loaded([id(10)].into_iter().collect());
            advance(g, 1.1);
            g.frames(6);
            if mode == "late" { g.world.lock(id(22), Some(100)).unwrap(); }
            g.frames(160);
            if mode == "occupied_after_hook" {
                assert_eq!(g.action_refs.get(&id(22)), Some(&actor));
            }
            assert_eq!(g.cell_of(actor), Some(id(10)), "{mode}");
            assert!(!g.extra.get(&actor).is_some_and(|e| e.low_trip.is_some() || e.package_goal_met), "{mode}");
        });
    }
}

mod approach_147 {
    use super::*;
    use fnv_game::ai::headless::Navigation;
    type Pos = [f32; 3];
    use fnv_world::pathgrid::{PathGrid, PathGridPoint};
    use std::sync::Arc;

    struct ReachNav {
        src_cell: FormId,
        dst_cell: FormId,
        src_grid: PathGrid,
        dst_grid: PathGrid,
        door_id: FormId,
        door_pos: Pos,
        wall_x: Option<f32>,
        reach: f32,
        speed: f32,
    }

    impl Navigation for ReachNav {
        fn grid(&self, cell: FormId) -> Option<&PathGrid> {
            if cell == self.src_cell {
                Some(&self.src_grid)
            } else if cell == self.dst_cell {
                Some(&self.dst_grid)
            } else {
                None
            }
        }
        fn speed(&self, _: &Game<'_>, _: FormId) -> f32 {
            self.speed
        }
        fn walkable(&self, _: &Game<'_>, _: FormId, from: Pos, to: Pos) -> bool {
            if let Some(wx) = self.wall_x {
                let lo = from[0].min(to[0]);
                let hi = from[0].max(to[0]);
                if lo <= wx && wx <= hi {
                    return false;
                }
            }
            (to[2] - from[2]).abs() <= 30.0
        }
        fn door_contact(&self, g: &Game<'_>, actor: FormId, door: FormId) -> bool {
            if door != self.door_id {
                return false;
            }
            let Some(pos) = g.world.peek(actor).map(|s| s.pos).or_else(|| g.world.placed.get(actor).map(|p| p.pos)) else {
                return false;
            };
            let d = (pos[0] - self.door_pos[0])
                .hypot(pos[1] - self.door_pos[1])
                .hypot(pos[2] - self.door_pos[2]);
            d <= self.reach && self.walkable(g, actor, pos, self.door_pos)
        }
        fn landing_clear(&self, _: &Game<'_>, _: FormId, cell: FormId, feet: Pos) -> bool {
            cell == self.dst_cell && feet[0] >= 400.0
        }
        fn remote_landing_clear(&self, _: &Game<'_>, _: FormId, cell: FormId, feet: Pos) -> bool {
            cell == self.dst_cell && feet[0] >= 400.0
        }
        fn contact(&self, g: &Game<'_>, actor: FormId, target: FormId) -> bool {
            let p = |id| g.world.peek(id).map(|s| s.pos).or_else(|| g.world.placed.get(id).map(|r| r.pos));
            match (p(actor), p(target)) {
                (Some(a), Some(b)) => {
                    a[0].hypot(0.0).is_finite()
                        && (a[0] - b[0]).hypot(a[1] - b[1]).hypot(a[2] - b[2]) <= self.reach
                        && self.walkable(g, actor, a, b)
                }
                _ => false,
            }
        }
    }

    fn two_node_grid(cell: u32, pos: Pos) -> PathGrid {
        PathGrid {
            form_id: cell + 0x900,
            cell,
            points: vec![
                PathGridPoint {
                    pos: [pos[0] - 40.0, pos[1], pos[2]],
                    connection_count: 1,
                    auto_generated: false,
                    enabled: true,
                },
                PathGridPoint {
                    pos,
                    connection_count: 1,
                    auto_generated: false,
                    enabled: true,
                },
            ],
            adjacency: vec![vec![1], vec![0]],
            inter_cell: Vec::new(),
            ref_links: Vec::new(),
        }
    }

    fn build_147(
        rev_xtel: Option<Pos>,
        door_pos: Pos,
        wall_x: Option<f32>,
        reach: f32,
        remap: bool,
        with_player_leash: Option<f32>,
    ) -> (GameData, FormStore, RefTable, impl Fn(u32) -> FormId) {
        let base_off = if remap { 0x4000u32 } else { 0x0800u32 };
        let id = move |n: u32| FormId(base_off + n);
        let ed = |s: &str| {
            let mut v = if remap { format!("Alt{s}") } else { s.to_string() }.into_bytes();
            v.push(0);
            sub(b"EDID", &v)
        };
        let pose_bytes = |p: Pos| {
            let mut b = [0u8; 24];
            for i in 0..3 {
                b[i * 4..i * 4 + 4].copy_from_slice(&p[i].to_le_bytes());
            }
            b
        };
        let xtel = |peer: u32, p: Pos| {
            let mut b = [0u8; 28];
            b[..4].copy_from_slice(&peer.to_le_bytes());
            for i in 0..3 {
                b[4 + i * 4..8 + i * 4].copy_from_slice(&p[i].to_le_bytes());
            }
            sub(b"XTEL", &b)
        };
        let pack_rec = {
            // TES4 PKDT is 8 bytes with PackageType at byte 4; PSDT date=0 hour=12 dur=24.
            let pkdt = [0u8, 0, 0, 0, if with_player_leash.is_some() { 2 } else { 6 }, 0, 0, 0];
            let psdt = [255u8, 255, 0, 12, 24, 0, 0, 0];
            let mut pldt = [0u8; 12];
            pldt[0..4].copy_from_slice(&0i32.to_le_bytes()); // NearReference
            pldt[4..8].copy_from_slice(&id(24).0.to_le_bytes()); // marker in dst cell
            pldt[8..12].copy_from_slice(&64i32.to_le_bytes());
            let mut body = [ed("Pkg147"), sub(b"PKDT", &pkdt), sub(b"PSDT", &psdt), sub(b"PLDT", &pldt)].concat();
            if let Some(leash) = with_player_leash {
                let mut ptdt = [0u8; 12];
                ptdt[4..8].copy_from_slice(&FormId::PLAYER_REF.0.to_le_bytes());
                ptdt[8..12].copy_from_slice(&(leash as i32).to_le_bytes());
                body.extend(sub(b"PTDT", &ptdt));
            }
            rec(b"PACK", id(5).0, 0, &body, true)
        };
        let npc_rec = rec(
            b"NPC_",
            id(1).0,
            0,
            &[ed("Npc147"), sub(b"ACBS", &[0u8; 16]), sub(b"PKID", &id(5).0.to_le_bytes())].concat(),
            true,
        );
        let door_base = rec(b"DOOR", id(2).0, 0, &ed("Door147"), true);
        let stat_base = rec(b"STAT", id(3).0, 0, &ed("Mark147"), true);

        let src_door = {
            let body = [
                sub(b"NAME", &id(2).0.to_le_bytes()),
                sub(b"DATA", &pose_bytes(door_pos)),
                xtel(id(23).0, [450.0, 0.0, 0.0]),
            ]
            .concat();
            rec(b"REFR", id(22).0, 0, &body, true)
        };
        let dst_door = {
            let mut body = [
                sub(b"NAME", &id(2).0.to_le_bytes()),
                sub(b"DATA", &pose_bytes([450.0, 0.0, 0.0])),
            ]
            .concat();
            if let Some(rp) = rev_xtel {
                body.extend(xtel(id(22).0, rp));
            }
            rec(b"REFR", id(23).0, 0, &body, true)
        };
        let marker = rec(
            b"REFR",
            id(24).0,
            0,
            &[sub(b"NAME", &id(3).0.to_le_bytes()), sub(b"DATA", &pose_bytes([480.0, 0.0, 0.0]))].concat(),
            true,
        );
        let actor_ref = rec(
            b"ACHR",
            id(20).0,
            0,
            &[sub(b"NAME", &id(1).0.to_le_bytes()), sub(b"DATA", &pose_bytes([0.0, 0.0, 0.0]))].concat(),
            true,
        );
        let cell_rec = |cid: u32, name: &str, children: Vec<u8>| {
            let c = rec(b"CELL", cid, 0, &[ed(name), sub(b"DATA", &[1u8])].concat(), true);
            [c, grup_children(cid, 6, &grup_children(cid, 8, &children, true), true)].concat()
        };
        let mut globals = Vec::new();
        for (k, (key, v)) in [
            ("GameYear", 11.0f32),
            ("GameMonth", 2.0),
            ("GameDay", 4.0),
            ("GameDaysPassed", 3.0),
            ("GameHour", 12.0),
        ]
        .into_iter()
        .enumerate()
        {
            let mut ek = key.as_bytes().to_vec();
            ek.push(0);
            globals.extend(rec(
                b"GLOB",
                id(50 + k as u32).0,
                0,
                &[sub(b"EDID", &ek), sub(b"FNAM", b"f"), sub(b"FLTV", &v.to_le_bytes())].concat(),
                true,
            ));
        }
        let mut bytes = tes4_header(true, &[]);
        bytes.extend(grup_top(b"GLOB", &globals, true));
        bytes.extend(grup_top(b"STAT", &stat_base, true));
        bytes.extend(grup_top(b"DOOR", &door_base, true));
        bytes.extend(grup_top(b"NPC_", &npc_rec, true));
        bytes.extend(grup_top(b"PACK", &pack_rec, true));
        bytes.extend(grup_top(
            b"CELL",
            &[
                cell_rec(id(10).0, "Src147", [actor_ref, src_door].concat()),
                cell_rec(id(11).0, "Dst147", [dst_door, marker].concat()),
            ]
            .concat(),
            true,
        ));
        let plugin = Plugin::parse(&bytes, "Door147.esm".into()).unwrap();
        let (mut data, forms, refs) = build_env_from_plugins(true, vec![plugin]);
        data.headless_navigation = Some(Arc::new(ReachNav {
            src_cell: id(10),
            dst_cell: id(11),
            src_grid: two_node_grid(id(10).0, [0.0, 0.0, 0.0]),
            dst_grid: two_node_grid(id(11).0, [450.0, 0.0, 0.0]),
            door_id: id(22),
            door_pos,
            wall_x,
            reach,
            speed: 60.0,
        }));
        (data, forms, refs, id)
    }

    #[test]
    fn door_approach_147_walks_stance_to_rev_xtel_and_resumes_cold() {
        for remap in [false, true] {
            // Matching 135 MS23: stance=(0,0,0), rev_XTEL=(68,0,0), DOOR.DATA=(132,0,0), reach=128.0.
            let (data, forms, refs, id) = build_147(Some([68.0, 0.0, 0.0]), [132.0, 0.0, 0.0], None, 128.0, remap, None);
            let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), config());
            g.cfg.headless_packages = true;
            g.set_loaded([id(10), id(11)].into_iter().collect());
            let actor = id(20);
            advance(&mut g, 1.1);
            assert_eq!(g.extra[&actor].current_package, Some(id(5)));
            // Advance a few ticks onto the final leg stance -> rev_XTEL (past x=0, before x=4).
            g.frames(3);
            let mid_x = g.world.peek(actor).unwrap().pos[0];
            assert!(mid_x > 0.0 && mid_x < 4.0, "expected forward progress onto final leg (remap={remap}), got x={mid_x}");
            // Cold SaveLoad mid-way along stance -> rev_XTEL: must NOT snap back to x=0.0!
            let save = g.snapshot();
            let mut cold = Game::restore(&data, World::restore(&forms, &refs, &save.sim).unwrap(), config(), &save).unwrap();
            cold.cfg.headless_packages = true;
            cold.set_loaded([id(10), id(11)].into_iter().collect());
            cold.tick();
            let next_x = cold.world.peek(actor).unwrap().pos[0];
            assert!(next_x > mid_x, "cold restore snapped back or stalled: mid={mid_x}, next={next_x}");
            // Keep ticking until actor enters lawful 128.0u reach (x >= 4.0) and activates the door once.
            for _ in 0..30 {
                cold.tick();
                if cold.cell_of(actor) == Some(id(11)) {
                    break;
                }
            }
            assert_eq!(cold.cell_of(actor), Some(id(11)), "actor failed to cross door after closing stance->rev_XTEL gap");
            assert!(cold.world.peek(actor).unwrap().pos[0] >= 450.0);
        }
    }

    #[test]
    fn door_approach_147_refuses_unsafe_and_preserves_existing_stance() {
        // 1. No reciprocal XTEL (only DOOR.DATA fallback) -> never walks toward DOOR.DATA.
        {
            let (data, forms, refs, id) = build_147(None, [132.0, 0.0, 0.0], None, 128.0, false, None);
            let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), config());
            g.cfg.headless_packages = true;
            g.set_loaded([id(10), id(11)].into_iter().collect());
            advance(&mut g, 1.1);
            assert_eq!(g.extra[&id(20)].current_package, Some(id(5)));
            g.frames(20);
            assert_eq!(g.cell_of(id(20)), Some(id(10)));
            assert_eq!(g.world.peek(id(20)).map(|s| s.pos[0]).unwrap_or(0.0), 0.0);
        }
        // 2. Wall blocking stance -> rev_XTEL -> refuses and stays at stance.
        {
            let (data, forms, refs, id) = build_147(Some([68.0, 0.0, 0.0]), [132.0, 0.0, 0.0], Some(34.0), 128.0, false, None);
            let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), config());
            g.cfg.headless_packages = true;
            g.set_loaded([id(10), id(11)].into_iter().collect());
            advance(&mut g, 1.1);
            assert_eq!(g.extra[&id(20)].current_package, Some(id(5)));
            g.frames(20);
            assert_eq!(g.cell_of(id(20)), Some(id(10)));
            assert_eq!(g.world.peek(id(20)).map(|s| s.pos[0]).unwrap_or(0.0), 0.0);
        }
        // 3. |rev_XTEL.z - stance.z| > 30.0 -> refuses.
        {
            let (data, forms, refs, id) = build_147(Some([68.0, 0.0, 35.0]), [132.0, 0.0, 35.0], None, 128.0, false, None);
            let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), config());
            g.cfg.headless_packages = true;
            g.set_loaded([id(10), id(11)].into_iter().collect());
            advance(&mut g, 1.1);
            assert_eq!(g.extra[&id(20)].current_package, Some(id(5)));
            g.frames(20);
            assert_eq!(g.cell_of(id(20)), Some(id(10)));
        }
        // 4. Door already reachable from stance (door_pos x=100 <= 128) -> activates immediately.
        {
            let (data, forms, refs, id) = build_147(Some([68.0, 0.0, 0.0]), [100.0, 0.0, 0.0], None, 128.0, false, None);
            let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), config());
            g.cfg.headless_packages = true;
            g.set_loaded([id(10), id(11)].into_iter().collect());
            advance(&mut g, 1.1);
            assert_eq!(g.extra[&id(20)].current_package, Some(id(5)));
            g.tick();
            assert_eq!(g.cell_of(id(20)), Some(id(11)));
        }
        // 5. Participant leash breach on final leg (Escort with tight leash=1.0, player at [0,0,0] in dst/same cell).
        {
            let (data, forms, refs, id) = build_147(Some([68.0, 0.0, 0.0]), [132.0, 0.0, 0.0], None, 128.0, false, Some(1.0));
            let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), config());
            g.cfg.headless_packages = true;
            g.set_actor_place(FormId::PLAYER_REF, Some(id(10)), [0.0, 0.0, 0.0], 0.0).unwrap();
            g.set_loaded([id(10), id(11)].into_iter().collect());
            advance(&mut g, 1.1);
            g.frames(20);
            assert_eq!(g.cell_of(id(20)), Some(id(10)));
            assert!(g.world.peek(id(20)).map(|s| s.pos[0]).unwrap_or(0.0) <= 1.0);
        }
    }
}

mod cross_space_154a {
    use super::*;
    use fnv_game::ai::headless::Navigation;
    use fnv_world::pathgrid::{PathGrid, PathGridPoint};
    use std::sync::Arc;

    type Pos = [f32; 3];

    struct MultiNav {
        src_cell: FormId,
        src_grid: PathGrid,
        allow_remote: bool,
        allow_segment: bool,
        door_id: FormId,
        ext_cells: Vec<FormId>,
    }

    impl Navigation for MultiNav {
        fn grid(&self, cell: FormId) -> Option<&PathGrid> {
            (cell == self.src_cell).then_some(&self.src_grid)
        }
        fn speed(&self, _: &Game<'_>, _: FormId) -> f32 {
            120.0
        }
        fn walkable(&self, _: &Game<'_>, _: FormId, _: Pos, _: Pos) -> bool {
            true
        }
        fn contact(&self, _: &Game<'_>, _: FormId, _: FormId) -> bool {
            true
        }
        fn door_contact(&self, _: &Game<'_>, _: FormId, door: FormId) -> bool {
            door == self.door_id
        }
        fn landing_clear(&self, _: &Game<'_>, _: FormId, _: FormId, _: Pos) -> bool {
            true
        }
        fn remote_landing_clear(&self, _: &Game<'_>, _: FormId, _: FormId, _: Pos) -> bool {
            self.allow_remote
        }
        fn remote_segment_clear(&self, _: &Game<'_>, _: FormId, cell: FormId, _: Pos, _: Pos) -> bool {
            self.allow_segment && !self.ext_cells.contains(&cell)
        }
    }

    fn make_grid(cell: u32, pts: Vec<Pos>) -> PathGrid {
        let adjacency = if pts.len() == 2 {
            vec![vec![1], vec![0]]
        } else {
            vec![vec![]; pts.len()]
        };
        PathGrid {
            form_id: cell + 500,
            cell,
            points: pts
                .into_iter()
                .map(|pos| PathGridPoint {
                    pos,
                    connection_count: 0,
                    auto_generated: false,
                    enabled: true,
                })
                .collect(),
            adjacency,
            inter_cell: vec![],
            ref_links: vec![],
        }
    }

    fn pos24(x: f32, y: f32, z: f32) -> Vec<u8> {
        [x, y, z, 0., 0., 0.]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect()
    }

    fn xtel_bytes(peer: u32, p: Pos) -> Vec<u8> {
        let mut b = [0u8; 32];
        b[..4].copy_from_slice(&peer.to_le_bytes());
        for k in 0..3 {
            b[4 + k * 4..8 + k * 4].copy_from_slice(&p[k].to_le_bytes());
        }
        sub(b"XTEL", &b)
    }

    fn xloc_bytes(key: u32) -> Vec<u8> {
        let mut b = [0u8; 12];
        b[0] = 50;
        b[4..8].copy_from_slice(&key.to_le_bytes());
        sub(b"XLOC", &b)
    }

    fn build_154a_fixture(
        shift: u32,
        prefix: bool,
        rename: bool,
        persistent_ext_marker: bool,
        two_hop_int: bool,
        lock_hop2: bool,
        give_key: bool,
        too_many_hops: bool,
        wander_ext: bool,
    ) -> (GameData, FormStore, RefTable, impl Fn(u32) -> FormId) {
        let raw = move |i: u32| 0x8000 + shift + i;
        let id = move |i: u32| FormId(raw(i) | (u32::from(prefix) << 24));
        let lbl = |en: &str, fr: &str| {
            let s = if rename { fr } else { en };
            sub(b"EDID", format!("{s}\0").as_bytes())
        };
        let mut plugins = Vec::new();
        if prefix {
            plugins.push(Plugin::parse(&tes4_header(true, &[]), "Prior.esm".into()).unwrap());
        }
        let mut bytes = tes4_header(true, &[]);
        let mut globs = Vec::new();
        for (i, (k, v)) in [
            ("GameYear", 433f32),
            ("GameMonth", 7.),
            ("GameDay", 12.),
            ("GameHour", 10.),
            ("GameDaysPassed", 2.),
        ]
        .into_iter()
        .enumerate()
        {
            globs.extend(rec(
                b"GLOB",
                raw(100 + i as u32),
                0,
                &[
                    sub(b"EDID", format!("{k}\0").as_bytes()),
                    sub(b"FNAM", b"f"),
                    sub(b"FLTV", &v.to_le_bytes()),
                ]
                .concat(),
                true,
            ));
        }
        bytes.extend(grup_top(b"GLOB", &globs, true));
        bytes.extend(grup_top(b"KEYM", &rec(b"KEYM", raw(4), 0, &lbl("Hop2Key", "Cle2"), true), true));
        bytes.extend(grup_top(b"DOOR", &rec(b"DOOR", raw(2), 0, &lbl("CrossDoor", "Porte"), true), true));
        bytes.extend(grup_top(b"STAT", &rec(b"STAT", raw(3), 0, &lbl("GoalMark", "Balise"), true), true));

        let scda = build_blocks_scda(&[(fnv_game::game::event::ON_PACKAGE_DONE, vec![])]);
        bytes.extend(grup_top(b"SCPT", &scpt_rec(raw(7), "DoneCounter", &scda, &[], true), true));
        let mut npc_body = [
            lbl("Traveler", "Voyageur"),
            sub(b"ACBS", &[0u8; 16]),
            sub(b"DATA", &[5u8; 33]),
            sub(b"SCRI", &raw(7).to_le_bytes()),
            sub(b"PKID", &raw(5).to_le_bytes()),
        ]
        .concat();
        if give_key {
            npc_body.extend(sub(b"CNTO", &[raw(4).to_le_bytes(), 1u32.to_le_bytes()].concat()));
        }
        bytes.extend(grup_top(b"NPC_", &rec(b"NPC_", raw(1), 0, &npc_body, true), true));

        let pk_ty = if wander_ext { 5u8 } else { 6u8 };
        let pk_flags = if wander_ext { 0u32 } else { 4u32 };
        let pkdt = [pk_flags.to_le_bytes().as_slice(), &[pk_ty, 0, 0, 0]].concat();
        let mut pldt = [0u8; 12];
        pldt[0..4].copy_from_slice(&0u32.to_le_bytes());
        pldt[4..8].copy_from_slice(&raw(21).to_le_bytes());
        pldt[8..12].copy_from_slice(&0i32.to_le_bytes());
        let pack_body = [
            lbl("MainPack", "Paquet"),
            sub(b"PKDT", &pkdt),
            sub(b"PSDT", &[0xFF, 0xFF, 0xFF, 0xFF, 10, 0, 5, 0]),
            sub(b"PLDT", &pldt),
        ]
        .concat();
        bytes.extend(grup_top(b"PACK", &rec(b"PACK", raw(5), 0, &pack_body, true), true));

        let placed = |i: u32, base: u32, p: Pos, sig: &[u8; 4], flags: u32, extra: &[u8]| {
            rec(
                sig,
                raw(i),
                flags,
                &[sub(b"NAME", &raw(base).to_le_bytes()), extra.to_vec(), sub(b"DATA", &pos24(p[0], p[1], p[2]))].concat(),
                true,
            )
        };

        // Origin interior cell 10: actor 20 at [0,0,0], door 22 at [90,0,0] -> ext door 23 at [500,0,0].
        let cell10_refs = [
            placed(20, 1, [0., 0., 0.], b"ACHR", 0, &[]),
            placed(22, 2, [90., 0., 0.], b"REFR", 0x400, &xtel_bytes(raw(23), [500., 0., 0.])),
        ]
        .concat();
        let mut int_cells = [
            rec(b"CELL", raw(10), 0, &[lbl("OriginRoom", "Origine"), sub(b"DATA", &[1])].concat(), true),
            grup_children(raw(10), 6, &grup_children(raw(10), 8, &cell10_refs, true), true),
        ]
        .concat();

        let mut ext_refs = placed(23, 2, [500., 0., 0.], b"REFR", 0x400, &xtel_bytes(raw(22), [90., 0., 0.]));
        let mut persist_refs: Vec<u8> = vec![];
        if too_many_hops {
            // 5-hop chain: 10 -> ext 13 -> int 30 -> int 31 -> int 32 -> int 11 (exceeds HOPS=4!).
            ext_refs.extend(placed(24, 2, [600., 0., 0.], b"REFR", 0x400, &xtel_bytes(raw(40), [0., 0., 0.])));
            let hop_cell = |cid: u32, d_in: u32, in_to: u32, d_out: u32, out_to: u32| {
                let r = [
                    placed(d_in, 2, [0., 0., 0.], b"REFR", 0x400, &xtel_bytes(raw(in_to), [0., 0., 0.])),
                    placed(d_out, 2, [100., 0., 0.], b"REFR", 0x400, &xtel_bytes(raw(out_to), [0., 0., 0.])),
                ]
                .concat();
                [
                    rec(b"CELL", raw(cid), 0, &sub(b"DATA", &[1]), true),
                    grup_children(raw(cid), 6, &grup_children(raw(cid), 8, &r, true), true),
                ]
                .concat()
            };
            int_cells.extend(hop_cell(30, 40, 24, 41, 42));
            int_cells.extend(hop_cell(31, 41, 40, 43, 44));
            int_cells.extend(hop_cell(32, 43, 42, 45, 25));
            let cell11_refs = [
                placed(25, 2, [0., 0., 0.], b"REFR", 0x400, &xtel_bytes(raw(45), [100., 0., 0.])),
                placed(21, 3, [200., 0., 0.], b"REFR", 0x400, &[]),
            ]
            .concat();
            int_cells.extend([
                rec(b"CELL", raw(11), 0, &sub(b"DATA", &[1]), true),
                grup_children(raw(11), 6, &grup_children(raw(11), 8, &cell11_refs, true), true),
            ].concat());
        } else if two_hop_int {
            let d24_extra = if lock_hop2 {
                [xtel_bytes(raw(25), [0., 0., 0.]), xloc_bytes(raw(4))].concat()
            } else {
                xtel_bytes(raw(25), [0., 0., 0.])
            };
            ext_refs.extend(placed(24, 2, [2548., 0., 0.], b"REFR", 0x400, &d24_extra));
            let cell11_refs = [
                placed(25, 2, [0., 0., 0.], b"REFR", 0x400, &xtel_bytes(raw(24), [2548., 0., 0.])),
                placed(21, 3, [2048., 0., 0.], b"REFR", 0x400, &[]),
            ]
            .concat();
            int_cells.extend([
                rec(b"CELL", raw(11), 0, &[lbl("TargetRoom", "Cible"), sub(b"DATA", &[1])].concat(), true),
                grup_children(raw(11), 6, &grup_children(raw(11), 8, &cell11_refs, true), true),
            ].concat());
        } else {
            // 1-hop Int -> Ext (marker at [2548, 0, 0] in world 12 grid (0,0)).
            let m = placed(21, 3, [2548., 0., 0.], b"REFR", 0x400, &[]);
            if persistent_ext_marker {
                persist_refs.extend(m);
            } else {
                ext_refs.extend(m);
            }
        }
        bytes.extend(grup_top(b"CELL", &int_cells, true));

        let mut wrld_children = Vec::new();
        if !persist_refs.is_empty() {
            wrld_children.extend([
                rec(b"CELL", raw(14), 0, &sub(b"DATA", &[0]), true),
                grup_children(raw(14), 6, &grup_children(raw(14), 8, &persist_refs, true), true),
            ].concat());
        }
        let ext_cell13 = [
            rec(
                b"CELL",
                raw(13),
                0,
                &[
                    lbl("ExtCell", "Exterieur"),
                    sub(b"DATA", &[0]),
                    sub(b"XCLC", &[0i32.to_le_bytes(), 0i32.to_le_bytes()].concat()),
                ]
                .concat(),
                true,
            ),
            grup_children(raw(13), 6, &grup_children(raw(13), 8, &ext_refs, true), true),
        ]
        .concat();
        wrld_children.extend(grup_children(0, 4, &grup_children(0, 5, &ext_cell13, true), true));
        bytes.extend(grup_top(
            b"WRLD",
            &[rec(b"WRLD", raw(12), 0, &lbl("TestWorld", "Monde"), true), grup_children(raw(12), 1, &wrld_children, true)].concat(),
            true,
        ));
        plugins.push(Plugin::parse(&bytes, "Cross154A.esm".into()).unwrap());

        let lo = LoadOrder::new(&plugins).unwrap();
        let schema = Schema::load_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/oblivion")).unwrap();
        let forms = FormStore::build(&lo, &schema);
        let mut refs = RefTable::build(&lo, &schema);
        // Ensure persistent marker cell 14 belongs to world 12 (matching Oblivion worldspace persistent cell).
        if persistent_ext_marker {
            refs.cell_world.insert(id(14), id(12));
        }
        refs.cell_world.insert(id(13), id(12));
        let mut data = GameData::build(
            &lo,
            &schema,
            fnv_script::FunctionTable::builtin().unwrap(),
            &serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).unwrap(),
            &refs,
        );
        data.headless_navigation = Some(Arc::new(MultiNav {
            src_cell: id(10),
            src_grid: make_grid(id(10).0, vec![[0., 0., 0.], [90., 0., 0.]]),
            allow_remote: true,
            allow_segment: true,
            door_id: id(22),
            ext_cells: vec![id(13)],
        }));
        (data, forms, refs, id)
    }

    #[test]
    fn cross_space_154a_exterior_and_multi_modes_complete_once() {
        for mode in ["exterior", "multi"] {
            fixture(
                Case {
                    portal: true,
                    interior_peer: mode != "exterior",
                    patch: Some(mode),
                    ..Default::default()
                },
                |g, id| {
                    g.cfg.headless_packages = true;
                    let actor = id(20);
                    g.set_loaded([id(10)].into_iter().collect());
                    advance(g, 1.1);
                    let mut exited = false;
                    for _ in 0..180 {
                        g.tick();
                        if g.cell_of(actor) != Some(id(10)) {
                            exited = true;
                            break;
                        }
                    }
                    assert!(exited, "{mode}: must exit origin interior via portal");
                    assert!(g.extra[&actor].low_trip.is_some(), "{mode}: must hand off to low_trip");
                    assert!(!g.extra[&actor].package_goal_met, "{mode}: must not complete at door landing");
                    // Advance in distinct low-travel steps so each leg pays its 4096 u/h cost.
                    advance(g, 0.2);
                    advance(g, 0.5);
                    advance(g, 0.5);
                    assert_eq!(g.cell_of(actor), Some(id(11)), "{mode}");
                    assert!(g.extra[&actor].package_goal_met, "{mode}");
                    assert_eq!(meeting_done_count(g, actor), 1, "{mode}");
                },
            );
        }
    }

    #[test]
    fn cross_space_154a_persistent_ext_marker_renamed_remapped_and_cold_save() {
        for shifted in [false, true] {
            let (data, forms, refs, id) = build_154a_fixture(
                if shifted { 640 } else { 0 },
                shifted,
                shifted,
                true,
                false,
                false,
                false,
                false,
                false,
            );
            let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), config());
            g.cfg.headless_packages = true;
            let actor = id(20);
            g.set_loaded([id(10)].into_iter().collect());
            advance(&mut g, 1.1);
            for _ in 0..180 {
                g.tick();
                if g.cell_of(actor) == Some(id(13)) {
                    break;
                }
            }
            assert_eq!(
                g.cell_of(actor),
                Some(id(13)),
                "shifted={shifted} pos={:?} pkg={:?} low_trip={:?} d22={:?} d23={:?} m21={:?}",
                g.world.peek(actor).map(|s| s.pos),
                g.extra.get(&actor).and_then(|e| e.current_package),
                g.extra.get(&actor).and_then(|e| e.low_trip.clone()),
                g.world.placed.get(id(22)).and_then(|r| r.teleport),
                g.world.placed.get(id(23)).and_then(|r| r.teleport),
                g.world.placed.get(id(21)).map(|r| (r.cell, r.pos, g.world.placed.world_of(r.cell.unwrap()))),
            );
            assert_eq!(g.loaded_cells, [id(10)].into_iter().collect());
            assert!(g.extra[&actor].low_trip.is_some());
            assert!(!g.extra[&actor].package_goal_met);
            if shifted {
                t160c_cold(&mut g);
                g.cfg.headless_packages = true;
            }
            // Guardrail #1: real 4096 u/h travel time (distance 2048u = 0.5h).
            advance(&mut g, 0.2);
            assert!(!g.extra[&actor].package_goal_met);
            assert_eq!(meeting_done_count(&g, actor), 0);
            advance(&mut g, 0.5);
            assert!(g.extra[&actor].package_goal_met);
            assert_eq!(meeting_done_count(&g, actor), 1);
            advance(&mut g, 0.2);
            assert_eq!(meeting_done_count(&g, actor), 1);
        }
    }

    #[test]
    fn cross_space_154a_two_hop_key_overrides_hops_and_wander_refusal() {
        // 1. 2-hop Int -> Ext -> Int with authored key for hop-2 locked door (Guardrail #1).
        {
            let (data, forms, refs, id) = build_154a_fixture(0, false, false, false, true, true, true, false, false);
            let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), config());
            g.cfg.headless_packages = true;
            let actor = id(20);
            g.set_loaded([id(10)].into_iter().collect());
            advance(&mut g, 1.1);
            for _ in 0..180 {
                g.tick();
                if g.cell_of(actor) == Some(id(13)) {
                    break;
                }
            }
            assert_eq!(g.cell_of(actor), Some(id(13)));
            assert!(g.extra[&actor].low_trip.is_some());
            // Cold SaveLoad mid-low_trip in exterior resumes cleanly.
            t160c_cold(&mut g);
            g.cfg.headless_packages = true;
            // Distance 500 -> 2548 is 2048u = 0.5h; must NOT complete after 0.2h.
            advance(&mut g, 0.2);
            assert_eq!(g.cell_of(actor), Some(id(13)));
            assert!(!g.extra[&actor].package_goal_met);
            // After 0.5h crosses hop-2 locked door using authored key -> lands in int 11.
            advance(&mut g, 0.45);
            assert_eq!(g.cell_of(actor), Some(id(11)));
            assert!(!g.extra[&actor].package_goal_met);
            // Final leg 0 -> 2048 is 0.5h.
            advance(&mut g, 0.6);
            assert!(g.extra[&actor].package_goal_met);
            assert_eq!(meeting_done_count(&g, actor), 1);
        }

        // 2. Locked hop-2 door WITHOUT key fails closed cleanly (zero teleport).
        {
            let (data, forms, refs, id) = build_154a_fixture(0, false, false, false, true, true, false, false, false);
            let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), config());
            g.cfg.headless_packages = true;
            let actor = id(20);
            g.set_loaded([id(10)].into_iter().collect());
            advance(&mut g, 1.1);
            g.frames(180);
            assert_eq!(g.cell_of(actor), Some(id(10)));
            assert!(!g.extra.get(&actor).is_some_and(|e| e.low_trip.is_some() || e.package_goal_met));
        }

        // 3. Route exceeding HOPS=4 (5 doors) fails closed cleanly.
        {
            let (data, forms, refs, id) = build_154a_fixture(0, false, false, false, false, false, false, true, false);
            let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), config());
            g.cfg.headless_packages = true;
            let actor = id(20);
            g.set_loaded([id(10)].into_iter().collect());
            advance(&mut g, 1.1);
            g.frames(180);
            assert_eq!(g.cell_of(actor), Some(id(10)));
            assert!(!g.extra.get(&actor).is_some_and(|e| e.low_trip.is_some() || e.package_goal_met));
        }

        // 4. Wander (#129B) to exterior cell stays strictly refused.
        {
            let (data, forms, refs, id) = build_154a_fixture(0, false, false, false, false, false, false, false, true);
            let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), config());
            g.cfg.headless_packages = true;
            let actor = id(20);
            g.set_loaded([id(10)].into_iter().collect());
            advance(&mut g, 1.1);
            g.frames(180);
            assert_eq!(g.cell_of(actor), Some(id(10)));
            assert!(!g.extra.get(&actor).is_some_and(|e| e.low_trip.is_some() || e.package_goal_met));
        }
    }
}
