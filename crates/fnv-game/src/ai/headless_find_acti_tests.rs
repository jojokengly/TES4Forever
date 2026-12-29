use super::*;
use crate::game::GameConfig;
use crate::trace::EventKind;
use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_sim::{FormStore, RefTable, SimConfig, World};
use fnv_world::pathgrid::PathGridPoint;
use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;

struct FindActiNav {
    grid: PathGrid,
    cell: FormId,
    blocked_targets: BTreeSet<FormId>,
    allow_walk: bool,
    allow_dialogue_clear: bool,
    speed: f32,
}

impl Navigation for FindActiNav {
    fn grid(&self, cell: FormId) -> Option<&PathGrid> {
        (cell == self.cell).then_some(&self.grid)
    }
    fn speed(&self, _: &Game<'_>, _: FormId) -> f32 {
        self.speed
    }
    fn walkable(&self, _: &Game<'_>, _: FormId, _: Pos, _: Pos) -> bool {
        self.allow_walk
    }
    fn contact(&self, _: &Game<'_>, _: FormId, target: FormId) -> bool {
        self.allow_walk && !self.blocked_targets.contains(&target)
    }
    fn dialogue_clear(&self, _: &Game<'_>, _: FormId, _: FormId) -> bool {
        self.allow_dialogue_clear
    }
}

fn minimal_grid(cell: u32, pts: Vec<Pos>, edges: Vec<(usize, usize)>) -> PathGrid {
    let mut adjacency = vec![Vec::new(); pts.len()];
    for (u, v) in edges {
        adjacency[u].push(v as u16);
    }
    PathGrid {
        form_id: cell + 100,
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

fn sub(k: &[u8; 4], v: &[u8]) -> Vec<u8> {
    [k.as_slice(), &(v.len() as u16).to_le_bytes(), v].concat()
}

fn rec(k: &[u8; 4], id: u32, flags: u32, v: &[u8], tes4: bool) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(k);
    out.extend_from_slice(&(v.len() as u32).to_le_bytes());
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&id.to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    if !tes4 {
        out.extend_from_slice(&[0; 4]);
    }
    out.extend_from_slice(v);
    out
}

fn grp(k: &[u8; 4], kind: u32, v: &[u8], tes4: bool) -> Vec<u8> {
    let hdr = if tes4 { 20 } else { 24 };
    let mut out = Vec::new();
    out.extend_from_slice(b"GRUP");
    out.extend_from_slice(&((v.len() + hdr) as u32).to_le_bytes());
    out.extend_from_slice(k);
    out.extend_from_slice(&kind.to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    if !tes4 {
        out.extend_from_slice(&[0; 4]);
    }
    out.extend_from_slice(v);
    out
}

fn cstr(s: &str) -> Vec<u8> {
    [s.as_bytes(), &[0]].concat()
}

fn pos_bytes(x: f32, y: f32, z: f32) -> Vec<u8> {
    [x, y, z, 0.0, 0.0, 0.0]
        .iter()
        .flat_map(|v| v.to_le_bytes())
        .collect()
}

fn le16(v: u16) -> Vec<u8> {
    v.to_le_bytes().to_vec()
}

fn le32(v: u32) -> Vec<u8> {
    v.to_le_bytes().to_vec()
}

fn pkdt(pk_flags: u32, ty: u8) -> Vec<u8> {
    [&pk_flags.to_le_bytes()[..], &[ty, 0, 0, 0]].concat()
}

fn pldt(kind: i32, form: u32, radius: i32) -> Vec<u8> {
    [
        &kind.to_le_bytes()[..],
        &form.to_le_bytes()[..],
        &radius.to_le_bytes()[..],
    ]
    .concat()
}

fn ptdt(kind: i32, form: u32, count: i32) -> Vec<u8> {
    pldt(kind, form, count)
}

fn psdt_any() -> [u8; 8] {
    [0xFF, 0xFF, 0x00, 0xFF, 0, 0, 0, 0]
}

fn header(tes4: bool, masters: &[&str]) -> Vec<u8> {
    let ver: f32 = if tes4 { 0.8 } else { 1.32 };
    let mut body = sub(
        b"HEDR",
        &[
            &ver.to_le_bytes()[..],
            &1u32.to_le_bytes()[..],
            &0x800u32.to_le_bytes()[..],
        ]
        .concat(),
    );
    for m in masters {
        body.extend(sub(b"MAST", &cstr(m)));
        body.extend(sub(b"DATA", &[0; 8]));
    }
    rec(b"TES4", if masters.is_empty() { 1 } else { 0 }, 0, &body, tes4)
}

fn build_env(
    tes4: bool,
    plugins: Vec<Plugin>,
) -> (crate::data::GameData, FormStore, RefTable) {
    let schema_dir = fnv_esm::schema::schema_dir_for(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas"),
        if tes4 {
            fnv_esm::HeaderFormat::Tes4
        } else {
            fnv_esm::HeaderFormat::Fallout
        },
    );
    let schema = Schema::load_dir(&schema_dir).unwrap();
    let lo = LoadOrder::new(&plugins).unwrap();
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let table = fnv_script::FunctionTable::builtin().unwrap();
    let j: serde_json::Value = serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).unwrap();
    let data = crate::data::GameData::build(&lo, &schema, table, &j, &refs);
    (data, forms, refs)
}

fn pack_rec(
    id: u32,
    edid: &str,
    pk_flags: u32,
    loc: Option<(i32, u32, i32)>,
    tgt: Option<(i32, u32, i32)>,
    tes4: bool,
) -> Vec<u8> {
    let mut body = sub(b"EDID", &cstr(edid));
    body.extend(sub(b"PKDT", &pkdt(pk_flags, 0)));
    if let Some((k, f, r)) = loc {
        body.extend(sub(b"PLDT", &pldt(k, f, r)));
    }
    body.extend(sub(b"PSDT", &psdt_any()));
    if let Some((k, f, c)) = tgt {
        body.extend(sub(b"PTDT", &ptdt(k, f, c)));
    }
    rec(b"PACK", id, 0, &body, tes4)
}

fn ref_arg(slot: u16) -> Vec<u8> {
    [vec![b'r'], le16(slot)].concat()
}

fn on_activate_scpt(
    scpt_id: u32,
    edid: &str,
    scros: &[u32],
    body_stmts: &[u8],
    tes4: bool,
) -> Vec<u8> {
    let end = [le16(0x11), le16(0)].concat();
    let blk_hdr = [le16(0x02), le32((body_stmts.len() + end.len()) as u32)].concat();
    let mut scda = [le16(0x1D), le16(0)].concat(); // ScriptName
    scda.extend(le16(0x10)); // Begin
    scda.extend(le16(blk_hdr.len() as u16));
    scda.extend(blk_hdr);
    scda.extend_from_slice(body_stmts);
    scda.extend(end);
    let schr = [
        le32(0),
        le32(scros.len() as u32),
        le32(scda.len() as u32),
        le32(0),
        le32(0),
    ]
    .concat();
    let mut body = [
        sub(b"EDID", &cstr(edid)),
        sub(b"SCHR", &schr),
        sub(b"SCDA", &scda),
    ]
    .concat();
    for &r in scros {
        body.extend(sub(b"SCRO", &le32(r)));
    }
    rec(b"SCPT", scpt_id, 0, &body, tes4)
}

#[derive(Clone, Copy)]
struct FIds {
    cell: u32,
    other_cell: u32,
    actor_base: u32,
    actor: u32,
    stat_base: u32,
    stat: u32,
    acti_base: u32,
    acti: u32,
    acti2: u32,
    locked_acti: u32,
    acti_reent_base: u32,
    acti_reent: u32,
    acti_kill_base: u32,
    acti_kill: u32,
    acti_remote: u32,
    acti_noop_base: u32,
    acti_noop: u32,
    cont_base: u32,
    cont: u32,
    furn_base: u32,
    furn: u32,
    door_base: u32,
    door: u32,
    weap_base: u32,
    weap: u32,
    key: u32,
    scpt_reent: u32,
    scpt_kill: u32,
    scpt_noop: u32,
    pack_reach: u32,
    pack_must: u32,
    pack_locked: u32,
    pack_reent: u32,
    pack_kill: u32,
    pack_remote: u32,
    pack_noop: u32,
    pack_travel: u32,
    pack_pldt: u32,
    pack_cnt0: u32,
    pack_stat: u32,
    pack_cont: u32,
    pack_furn: u32,
    pack_door: u32,
    pack_weap: u32,
    pack_other: u32,
}

impl FIds {
    fn at(b: u32) -> Self {
        Self {
            cell: b + 0x01,
            other_cell: b + 0x02,
            actor_base: b + 0x03,
            actor: b + 0x04,
            stat_base: b + 0x05,
            stat: b + 0x06,
            acti_base: b + 0x07,
            acti: b + 0x08,
            acti2: b + 0x09,
            locked_acti: b + 0x0A,
            acti_reent_base: b + 0x0B,
            acti_reent: b + 0x0C,
            acti_kill_base: b + 0x0D,
            acti_kill: b + 0x0E,
            acti_remote: b + 0x0F,
            acti_noop_base: b + 0x10,
            acti_noop: b + 0x11,
            cont_base: b + 0x12,
            cont: b + 0x13,
            furn_base: b + 0x14,
            furn: b + 0x15,
            door_base: b + 0x16,
            door: b + 0x17,
            weap_base: b + 0x18,
            weap: b + 0x19,
            key: b + 0x1A,
            scpt_reent: b + 0x1B,
            scpt_kill: b + 0x1C,
            scpt_noop: b + 0x1D,
            pack_reach: b + 0x20,
            pack_must: b + 0x21,
            pack_locked: b + 0x22,
            pack_reent: b + 0x23,
            pack_kill: b + 0x24,
            pack_remote: b + 0x25,
            pack_noop: b + 0x26,
            pack_travel: b + 0x27,
            pack_pldt: b + 0x28,
            pack_cnt0: b + 0x29,
            pack_stat: b + 0x2A,
            pack_cont: b + 0x2B,
            pack_furn: b + 0x2C,
            pack_door: b + 0x2D,
            pack_weap: b + 0x2E,
            pack_other: b + 0x2F,
        }
    }
}

fn build_plugin_bytes(ids: FIds, tes4: bool, translated: bool) -> Vec<u8> {
    let lbl = |en: &'static str, fr: &'static str| if translated { fr } else { en };
    let mut out = header(tes4, &[]);
    let globs = [
        ("GameYear", 433.0f32),
        ("GameMonth", 8.0),
        ("GameDay", 1.0),
        ("GameHour", 12.0),
        ("GameDaysPassed", 1.0),
    ]
    .into_iter()
    .enumerate()
    .flat_map(|(i, (name, v))| {
        rec(
            b"GLOB",
            0x900 + i as u32,
            0,
            &[
                sub(b"EDID", &cstr(name)),
                sub(b"FNAM", b"f"),
                sub(b"FLTV", &v.to_le_bytes()),
            ]
            .concat(),
            tes4,
        )
    })
    .collect::<Vec<_>>();
    out.extend(grp(b"GLOB", 0, &globs, tes4));
    out.extend(grp(
        b"KEYM",
        0,
        &rec(b"KEYM", ids.key, 0, &sub(b"EDID", &cstr(lbl("SwitchKey", "CleLevier"))), tes4),
        tes4,
    ));
    out.extend(grp(
        b"STAT",
        0,
        &rec(b"STAT", ids.stat_base, 0, &sub(b"EDID", &cstr(lbl("PlainMarker", "Balise"))), tes4),
        tes4,
    ));
    out.extend(grp(
        b"CONT",
        0,
        &rec(
            b"CONT",
            ids.cont_base,
            0,
            &[
                sub(b"EDID", &cstr(lbl("PlainChest", "Coffre"))),
                sub(b"DATA", &[&[0u8][..], &10f32.to_le_bytes()[..]].concat()),
            ]
            .concat(),
            tes4,
        ),
        tes4,
    ));
    out.extend(grp(
        b"FURN",
        0,
        &rec(b"FURN", ids.furn_base, 0, &sub(b"EDID", &cstr(lbl("PlainChair", "Chaise"))), tes4),
        tes4,
    ));
    out.extend(grp(
        b"DOOR",
        0,
        &rec(b"DOOR", ids.door_base, 0, &sub(b"EDID", &cstr(lbl("PlainDoor", "Porte"))), tes4),
        tes4,
    ));
    out.extend(grp(
        b"WEAP",
        0,
        &rec(b"WEAP", ids.weap_base, 0, &sub(b"EDID", &cstr(lbl("PlainBlade", "Lame"))), tes4),
        tes4,
    ));

    // Reentrant AddScriptPackage OnActivate script (`0x1097` AddScriptPackage)
    let call_args = [le16(1), ref_arg(2)].concat();
    let add_pkg_stmt = [
        le16(0x1C),
        le16(1),
        le16(0x1097),
        le16(call_args.len() as u16),
        call_args,
    ]
    .concat();
    // KillActor (`0x108B` KillActor) OnActivate script
    let kill_args = le16(0);
    let kill_stmt = [
        le16(0x1C),
        le16(1),
        le16(0x108B),
        le16(kill_args.len() as u16),
        kill_args,
    ]
    .concat();
    let scpts = [
        on_activate_scpt(
            ids.scpt_reent,
            "FindReentScript",
            &[ids.actor, ids.pack_travel],
            &add_pkg_stmt,
            tes4,
        ),
        on_activate_scpt(
            ids.scpt_kill,
            "FindKillScript",
            &[ids.actor],
            &kill_stmt,
            tes4,
        ),
        // Non-matching script block (empty body on empty `OnActivate`) — runs script cleanly.
        on_activate_scpt(ids.scpt_noop, "FindNoopScript", &[], &[], tes4),
    ]
    .concat();
    out.extend(grp(b"SCPT", 0, &scpts, tes4));

    let actis = [
        rec(
            b"ACTI",
            ids.acti_base,
            0,
            &[
                sub(b"EDID", &cstr(lbl("PlainLever", "LevierSimple"))),
                sub(b"FULL", &cstr(lbl("Lever", "Levier"))),
            ]
            .concat(),
            tes4,
        ),
        rec(
            b"ACTI",
            ids.acti_reent_base,
            0,
            &[
                sub(b"EDID", &cstr("ReentLever")),
                sub(b"SCRI", &le32(ids.scpt_reent)),
            ]
            .concat(),
            tes4,
        ),
        rec(
            b"ACTI",
            ids.acti_kill_base,
            0,
            &[
                sub(b"EDID", &cstr("KillLever")),
                sub(b"SCRI", &le32(ids.scpt_kill)),
            ]
            .concat(),
            tes4,
        ),
        rec(
            b"ACTI",
            ids.acti_noop_base,
            0,
            &[
                sub(b"EDID", &cstr("NoopLever")),
                sub(b"SCRI", &le32(ids.scpt_noop)),
            ]
            .concat(),
            tes4,
        ),
    ]
    .concat();
    out.extend(grp(b"ACTI", 0, &actis, tes4));

    let mut npc_body = sub(b"EDID", &cstr(lbl("SwitchNpc", "Operateur")));
    npc_body.extend(sub(b"ACBS", &vec![0u8; if tes4 { 16 } else { 24 }]));
    npc_body.extend(sub(b"DATA", &vec![5u8; if tes4 { 33 } else { 11 }]));
    out.extend(grp(b"NPC_", 0, &rec(b"NPC_", ids.actor_base, 0, &npc_body, tes4), tes4));

    let reach = flags::MUST_REACH_LOCATION;
    let must = flags::MUST_COMPLETE;
    let packs = [
        pack_rec(ids.pack_reach, lbl("FindLeverReach", "TrouveLevier"), reach, None, Some((0, ids.acti, 48)), tes4),
        pack_rec(ids.pack_must, lbl("FindLeverMust", "TrouveLevierObl"), must, None, Some((0, ids.acti, 48)), tes4),
        pack_rec(ids.pack_locked, "FindLockedLever", reach, None, Some((0, ids.locked_acti, 48)), tes4),
        pack_rec(ids.pack_reent, "FindReentLever", reach, None, Some((0, ids.acti_reent, 48)), tes4),
        pack_rec(ids.pack_kill, "FindKillLever", reach, None, Some((0, ids.acti_kill, 48)), tes4),
        pack_rec(ids.pack_remote, "FindRemoteLever", reach, None, Some((0, ids.acti_remote, 48)), tes4),
        pack_rec(ids.pack_noop, "FindNoopLever", must, None, Some((0, ids.acti_noop, 48)), tes4),
        pack_rec(ids.pack_pldt, "FindWithPldt", reach, Some((0, ids.stat, 16)), Some((0, ids.acti, 48)), tes4),
        pack_rec(ids.pack_cnt0, "FindCntZero", reach, None, Some((0, ids.acti, 0)), tes4),
        pack_rec(ids.pack_stat, "FindStat", reach, None, Some((0, ids.stat, 48)), tes4),
        pack_rec(ids.pack_cont, "FindCont", reach, None, Some((0, ids.cont, 48)), tes4),
        pack_rec(ids.pack_furn, "FindFurn", reach, None, Some((0, ids.furn, 48)), tes4),
        pack_rec(ids.pack_door, "FindDoor", reach, None, Some((0, ids.door, 48)), tes4),
        pack_rec(ids.pack_weap, "FindWeap", reach, None, Some((0, ids.weap, 48)), tes4),
        pack_rec(ids.pack_other, "OtherActi", reach, None, Some((0, ids.acti2, 48)), tes4),
    ]
    .concat();
    // Make pack_travel a Travel package (`ty = 6`) so AddScriptPackage swaps cleanly.
    let mut packs = packs;
    let travel_rec = {
        let mut body = sub(b"EDID", &cstr("HoldMarkerTravel"));
        body.extend(sub(b"PKDT", &pkdt(0, 6)));
        body.extend(sub(b"PLDT", &pldt(0, ids.stat, 16)));
        body.extend(sub(b"PSDT", &psdt_any()));
        rec(b"PACK", ids.pack_travel, 0, &body, tes4)
    };
    packs.extend(travel_rec);
    out.extend(grp(b"PACK", 0, &packs, tes4));

    let xloc = [&[50u8, 0, 0, 0][..], &ids.key.to_le_bytes()[..], &[0u8; 4]].concat();
    let refs = [
        rec(b"ACHR", ids.actor, 0, &[sub(b"NAME", &le32(ids.actor_base)), sub(b"DATA", &pos_bytes(0.0, 0.0, 0.0))].concat(), tes4),
        rec(b"REFR", ids.stat, 0, &[sub(b"NAME", &le32(ids.stat_base)), sub(b"DATA", &pos_bytes(100.0, 0.0, 0.0))].concat(), tes4),
        rec(b"REFR", ids.acti, 0, &[sub(b"NAME", &le32(ids.acti_base)), sub(b"DATA", &pos_bytes(100.0, 0.0, 0.0))].concat(), tes4),
        rec(b"REFR", ids.acti2, 0, &[sub(b"NAME", &le32(ids.acti_base)), sub(b"DATA", &pos_bytes(100.0, 0.0, 0.0))].concat(), tes4),
        rec(b"REFR", ids.locked_acti, 0, &[sub(b"NAME", &le32(ids.acti_base)), sub(b"XLOC", &xloc), sub(b"DATA", &pos_bytes(100.0, 0.0, 0.0))].concat(), tes4),
        rec(b"REFR", ids.acti_reent, 0, &[sub(b"NAME", &le32(ids.acti_reent_base)), sub(b"DATA", &pos_bytes(100.0, 0.0, 0.0))].concat(), tes4),
        rec(b"REFR", ids.acti_kill, 0, &[sub(b"NAME", &le32(ids.acti_kill_base)), sub(b"DATA", &pos_bytes(100.0, 0.0, 0.0))].concat(), tes4),
        rec(b"REFR", ids.acti_noop, 0, &[sub(b"NAME", &le32(ids.acti_noop_base)), sub(b"DATA", &pos_bytes(100.0, 0.0, 0.0))].concat(), tes4),
        rec(b"REFR", ids.cont, 0, &[sub(b"NAME", &le32(ids.cont_base)), sub(b"DATA", &pos_bytes(100.0, 0.0, 0.0))].concat(), tes4),
        rec(b"REFR", ids.furn, 0, &[sub(b"NAME", &le32(ids.furn_base)), sub(b"DATA", &pos_bytes(100.0, 0.0, 0.0))].concat(), tes4),
        rec(b"REFR", ids.door, 0, &[sub(b"NAME", &le32(ids.door_base)), sub(b"DATA", &pos_bytes(100.0, 0.0, 0.0))].concat(), tes4),
        rec(b"REFR", ids.weap, 0, &[sub(b"NAME", &le32(ids.weap_base)), sub(b"DATA", &pos_bytes(100.0, 0.0, 0.0))].concat(), tes4),
    ]
    .concat();
    let cell = rec(b"CELL", ids.cell, 0, &[sub(b"EDID", &cstr(lbl("SynthHall", "Salle"))), sub(b"DATA", &[1u8])].concat(), tes4);
    let children = grp(&ids.cell.to_le_bytes(), 6, &grp(&ids.cell.to_le_bytes(), 9, &refs, tes4), tes4);
    let r_remote = rec(b"REFR", ids.acti_remote, 0, &[sub(b"NAME", &le32(ids.acti_base)), sub(b"DATA", &pos_bytes(100.0, 0.0, 0.0))].concat(), tes4);
    let other_cell = rec(b"CELL", ids.other_cell, 0, &[sub(b"EDID", &cstr("UnloadedCell")), sub(b"DATA", &[1u8])].concat(), tes4);
    let other_children = grp(&ids.other_cell.to_le_bytes(), 6, &grp(&ids.other_cell.to_le_bytes(), 9, &r_remote, tes4), tes4);
    out.extend(grp(
        b"CELL",
        0,
        &grp(
            &0i32.to_le_bytes(),
            2,
            &grp(
                &0i32.to_le_bytes(),
                3,
                &[cell, children, other_cell, other_children].concat(),
                tes4,
            ),
            tes4,
        ),
        tes4,
    ));
    out
}

fn setup_game<'a>(
    data: &'a crate::data::GameData,
    forms: &'a FormStore,
    refs: &'a RefTable,
    ids: FIds,
    pack: u32,
) -> Game<'a> {
    let mut g = Game::new(
        data,
        World::new(forms, refs, SimConfig::default()),
        GameConfig {
            package_interval: Some(0.1),
            frame_seconds: 0.1,
            headless_packages: true,
            ..GameConfig::default()
        },
    );
    g.new_game();
    g.set_loaded([FormId(ids.cell)].into_iter().collect());
    g.extra.entry(FormId(ids.actor)).or_default().current_package = Some(FormId(pack));
    g.extra.entry(FormId(ids.actor)).or_default().script_package = Some(FormId(pack));
    g
}

fn nav_for(ids: FIds, blocked: &[u32], dialogue_clear: bool) -> Arc<dyn Navigation> {
    Arc::new(FindActiNav {
        grid: minimal_grid(
            ids.cell,
            vec![[0.0, 0.0, 0.0], [100.0, 0.0, 0.0]],
            vec![(0, 1), (1, 0)],
        ),
        cell: FormId(ids.cell),
        blocked_targets: blocked.iter().copied().map(FormId).collect(),
        allow_walk: true,
        allow_dialogue_clear: dialogue_clear,
        speed: 100.0,
    })
}

fn activated_targets(g: &Game<'_>, actor: u32) -> Vec<FormId> {
    g.events
        .iter()
        .filter_map(|e| match e.kind {
            EventKind::Activated { reference, by, .. } if by == FormId(actor) => Some(reference),
            _ => None,
        })
        .collect()
}

fn run_ticks(g: &mut Game<'_>, n: usize) {
    for _ in 0..n {
        g.frame += 1;
        g.tick_headless_packages(0.1);
    }
}

#[test]
fn find_acti_150_reaches_activates_once_for_must_reach_and_must_complete() {
    let ids = FIds::at(0x1200);
    let p = Plugin::parse(&build_plugin_bytes(ids, true, false), "FindActi.esm".into()).unwrap();
    let (mut data, forms, refs) = build_env(true, vec![p]);
    data.headless_navigation = Some(nav_for(ids, &[], false));

    for pack in [ids.pack_reach, ids.pack_must] {
        let mut g = setup_game(&data, &forms, &refs, ids, pack);
        run_ticks(&mut g, 25);
        assert_eq!(activated_targets(&g, ids.actor), vec![FormId(ids.acti)]);
        assert!(g.extra.get(&FormId(ids.actor)).is_some_and(|e| e.package_goal_met));
        // Repeated ticks must not duplicate activation or completion.
        run_ticks(&mut g, 10);
        assert_eq!(activated_targets(&g, ids.actor), vec![FormId(ids.acti)]);
    }
}

#[test]
fn find_acti_150_translated_remapped_override_and_cold_save_reload() {
    // Control 2 & 3: translated EDID/FULL + Prior.esm load-order prefix + shifted FormIDs.
    let raw_ids = FIds::at(0x2500);
    let prior = Plugin::parse(&header(true, &[]), "Prior.esm".into()).unwrap();
    let main = Plugin::parse(&build_plugin_bytes(raw_ids, true, true), "Synth.esm".into()).unwrap();
    let mut ov = header(true, &["Synth.esm"]);
    // Override pack_reach to point to acti2 instead of acti.
    // Synth.esm is master index 0 inside Patch.esp's local master table.
    ov.extend(grp(
        b"PACK",
        0,
        &pack_rec(
            raw_ids.pack_reach,
            "OverrideActi2",
            flags::MUST_REACH_LOCATION,
            None,
            Some((0, raw_ids.acti2, 48)),
            true,
        ),
        true,
    ));
    let patch = Plugin::parse(&ov, "Patch.esp".into()).unwrap();
    let ids = FIds::at(0x0100_2500);
    let (mut data, forms, refs) = build_env(true, vec![prior, main, patch]);
    data.headless_navigation = Some(nav_for(ids, &[], false));

    let mut g = setup_game(&data, &forms, &refs, ids, ids.pack_reach);
    run_ticks(&mut g, 5);
    // Cold save/reload mid-walk, then complete once on the winning override target (acti2).
    let bytes = crate::snapshot_serde::snapshot_to_vec(&g.snapshot()).unwrap();
    let snap = crate::snapshot_serde::snapshot_from_slice(&bytes).unwrap();
    let w = World::restore(&forms, &refs, &snap.sim).unwrap();
    let mut restored = Game::restore(&data, w, g.cfg, &snap).unwrap();
    restored.set_loaded([FormId(ids.cell)].into_iter().collect());
    run_ticks(&mut restored, 25);
    assert_eq!(activated_targets(&restored, ids.actor), vec![FormId(ids.acti2)]);
    assert!(restored.extra.get(&FormId(ids.actor)).is_some_and(|e| e.package_goal_met));

    // Cold save/reload after completion must not fire a second activation.
    let bytes2 = crate::snapshot_serde::snapshot_to_vec(&restored.snapshot()).unwrap();
    let snap2 = crate::snapshot_serde::snapshot_from_slice(&bytes2).unwrap();
    let w2 = World::restore(&forms, &refs, &snap2.sim).unwrap();
    let mut restored2 = Game::restore(&data, w2, g.cfg, &snap2).unwrap();
    restored2.set_loaded([FormId(ids.cell)].into_iter().collect());
    run_ticks(&mut restored2, 15);
    assert!(activated_targets(&restored2, ids.actor).is_empty());
}

#[test]
fn find_acti_150_refuses_dialogue_clear_bypass_non_acti_and_invalid_inputs() {
    let ids = FIds::at(0x3200);
    let p = Plugin::parse(&build_plugin_bytes(ids, true, false), "FindActi.esm".into()).unwrap();
    let (mut data, forms, refs) = build_env(true, vec![p]);

    // Even with MUST_COMPLETE AND dialogue_clear == true, blocked nav.contact MUST refuse.
    data.headless_navigation = Some(nav_for(ids, &[ids.acti], true));
    let mut g_block = setup_game(&data, &forms, &refs, ids, ids.pack_must);
    run_ticks(&mut g_block, 25);
    assert!(activated_targets(&g_block, ids.actor).is_empty());
    assert!(!g_block.extra.get(&FormId(ids.actor)).is_some_and(|e| e.package_goal_met));

    // Open contact for all remaining negative controls.
    data.headless_navigation = Some(nav_for(ids, &[], true));
    for pack in [
        ids.pack_pldt,
        ids.pack_cnt0,
        ids.pack_stat,
        ids.pack_cont,
        ids.pack_furn,
        ids.pack_door,
        ids.pack_weap,
        ids.pack_remote,
    ] {
        let mut g = setup_game(&data, &forms, &refs, ids, pack);
        run_ticks(&mut g, 25);
        assert!(activated_targets(&g, ids.actor).is_empty(), "pack {pack:08X} must not activate");
        assert!(!g.extra.get(&FormId(ids.actor)).is_some_and(|e| e.package_goal_met), "pack {pack:08X} must not complete");
    }

    // Disabled target fails closed.
    let mut g_dis = setup_game(&data, &forms, &refs, ids, ids.pack_reach);
    g_dis.world.set_enabled(FormId(ids.acti), false).unwrap();
    run_ticks(&mut g_dis, 25);
    assert!(activated_targets(&g_dis, ids.actor).is_empty());
    assert!(!g_dis.extra.get(&FormId(ids.actor)).is_some_and(|e| e.package_goal_met));

    // Locked ACTI without key refuses; with key activates and completes once.
    let mut g_lock = setup_game(&data, &forms, &refs, ids, ids.pack_locked);
    run_ticks(&mut g_lock, 25);
    assert!(activated_targets(&g_lock, ids.actor).is_empty());
    assert!(!g_lock.extra.get(&FormId(ids.actor)).is_some_and(|e| e.package_goal_met));

    let mut g_key = setup_game(&data, &forms, &refs, ids, ids.pack_locked);
    g_key.world.add_item(FormId(ids.actor), FormId(ids.key), 1).unwrap();
    run_ticks(&mut g_key, 25);
    assert_eq!(activated_targets(&g_key, ids.actor), vec![FormId(ids.locked_acti)]);
    assert!(g_key.extra.get(&FormId(ids.actor)).is_some_and(|e| e.package_goal_met));
}

#[test]
fn find_acti_150_reentrancy_non_tes4_and_set_pack_duration_expiry_guard() {
    let ids = FIds::at(0x4200);
    let p = Plugin::parse(&build_plugin_bytes(ids, true, false), "FindActi.esm".into()).unwrap();
    let (mut data, forms, refs) = build_env(true, vec![p]);
    data.headless_navigation = Some(nav_for(ids, &[], false));

    // Reentrant AddScriptPackage during OnActivate bumps generation & suppresses stale Done.
    let mut g_reent = setup_game(&data, &forms, &refs, ids, ids.pack_reent);
    let gen_before = g_reent.extra.get(&FormId(ids.actor)).unwrap().package_activation_gen;
    for _ in 0..25 {
        g_reent.frame += 1;
        g_reent.tick_headless_packages(0.1);
        if g_reent.extra.get(&FormId(ids.actor)).and_then(|e| e.current_package)
            == Some(FormId(ids.pack_travel))
        {
            break;
        }
    }
    assert_eq!(
        g_reent.extra.get(&FormId(ids.actor)).unwrap().current_package,
        Some(FormId(ids.pack_travel))
    );
    assert_ne!(
        g_reent.extra.get(&FormId(ids.actor)).unwrap().package_activation_gen,
        gen_before
    );
    assert!(!g_reent.extra.get(&FormId(ids.actor)).is_some_and(|e| e.package_goal_met));

    // Reentrant Kill during OnActivate suppresses stale Done.
    let mut g_kill = setup_game(&data, &forms, &refs, ids, ids.pack_kill);
    run_ticks(&mut g_kill, 25);
    assert!(g_kill.is_dead(FormId(ids.actor)));
    assert!(!g_kill.extra.get(&FormId(ids.actor)).is_some_and(|e| e.package_goal_met));

    // SetPackDuration expiry before activation must NOT emit Done.
    let mut g_dur = setup_game(&data, &forms, &refs, ids, ids.pack_reach);
    let e = g_dur.extra.entry(FormId(ids.actor)).or_default();
    e.package_ends = Some((FormId(ids.pack_reach), 0.0));
    e.package_ends_by_schedule = false;
    g_dur.extra.index.package_ends.insert(FormId(ids.actor));
    g_dur.end_timed_packages();
    assert!(!g_dur.extra.get(&FormId(ids.actor)).is_some_and(|e| e.package_goal_met));

    // Non-TES4 (Fallout) game mode refuses completely.
    let fp = Plugin::parse(&build_plugin_bytes(ids, false, false), "FindActi.esm".into()).unwrap();
    let (mut fdata, fforms, frefs) = build_env(false, vec![fp]);
    fdata.headless_navigation = Some(nav_for(ids, &[], false));
    let mut fg = setup_game(&fdata, &fforms, &frefs, ids, ids.pack_reach);
    run_ticks(&mut fg, 25);
    assert!(activated_targets(&fg, ids.actor).is_empty());
    assert!(!fg.extra.get(&FormId(ids.actor)).is_some_and(|e| e.package_goal_met));
}
