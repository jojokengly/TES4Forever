//! Wave 4 Ticket T15 regression tests:
//! - 15A-1: TES4 chronological fast-travel catch-up for multi-hop unloaded schedules
//!   across authorized keyed interior doors (`Game::catch_up_fast_travel_schedules`).
//! - 15A-2: Behind-loading-screen bound placement `FURN` dais/pew snap radius
//!   (`FURN_BOUND_SNAP_RADIUS = 288 u`) keeping non-`FURN` targets fail-closed.
//! - 15A-3: Bound placement handoff for unloaded residents with an active `low_trip`,
//!   clearing `low_trip` strictly on commit and preserving it on refused/failed placement.
#![cfg(test)]

use crate::resident_schedule::{place_bound_resident, Schedule};
use fnv_esm::{raw::HeaderFormat, LoadOrder, Plugin, Schema};
use fnv_nav::{pathgrid::PathGrids, NavGraph};
use fnv_sim::FormId;
use nvf_play::script::ScriptState;
use std::path::Path;

const PK_TRAVEL: u8 = 6;

fn sub(tag: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(6 + data.len());
    out.extend_from_slice(tag);
    out.extend_from_slice(&(data.len() as u16).to_le_bytes());
    out.extend_from_slice(data);
    out
}

fn cstr(s: &str) -> Vec<u8> {
    let mut v = s.as_bytes().to_vec();
    v.push(0);
    v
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

fn grup(label: [u8; 4], kind: u32, body: &[u8], tes4: bool) -> Vec<u8> {
    let hdr = if tes4 { 20 } else { 24 };
    let mut out = Vec::with_capacity(hdr + body.len());
    out.extend_from_slice(b"GRUP");
    out.extend_from_slice(&((hdr + body.len()) as u32).to_le_bytes());
    out.extend_from_slice(&label);
    out.extend_from_slice(&kind.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    if !tes4 {
        out.extend_from_slice(&0u32.to_le_bytes());
    }
    out.extend_from_slice(body);
    out
}

fn pose_bytes(pos: [f32; 3]) -> [u8; 24] {
    let mut out = [0u8; 24];
    out[0..4].copy_from_slice(&pos[0].to_le_bytes());
    out[4..8].copy_from_slice(&pos[1].to_le_bytes());
    out[8..12].copy_from_slice(&pos[2].to_le_bytes());
    out
}

fn xtel_bytes(partner: u32, pos: [f32; 3], tes4: bool) -> Vec<u8> {
    let mut out = vec![0u8; if tes4 { 28 } else { 32 }];
    out[0..4].copy_from_slice(&partner.to_le_bytes());
    out[4..8].copy_from_slice(&pos[0].to_le_bytes());
    out[8..12].copy_from_slice(&pos[1].to_le_bytes());
    out[12..16].copy_from_slice(&pos[2].to_le_bytes());
    out
}

fn xloc_tes4(level: u8, key: u32) -> [u8; 12] {
    let mut out = [0u8; 12];
    out[0] = level;
    out[4..8].copy_from_slice(&key.to_le_bytes());
    out
}

fn pgrd_record(id: u32, pts: &[[f32; 3]], edges: &[(usize, usize)]) -> Vec<u8> {
    let mut adj = vec![Vec::<u16>::new(); pts.len()];
    for &(a, b) in edges {
        adj[a].push(b as u16);
        adj[b].push(a as u16);
    }
    let mut pgrp = Vec::with_capacity(pts.len() * 16);
    let mut pgrr = Vec::new();
    for (i, p) in pts.iter().enumerate() {
        pgrp.extend_from_slice(&p[0].to_le_bytes());
        pgrp.extend_from_slice(&p[1].to_le_bytes());
        pgrp.extend_from_slice(&p[2].to_le_bytes());
        pgrp.push(adj[i].len() as u8);
        pgrp.extend_from_slice(&[0u8; 3]);
        for &j in &adj[i] {
            pgrr.extend_from_slice(&j.to_le_bytes());
        }
    }
    let count = (pts.len() as u16).to_le_bytes();
    let mut body = sub(b"DATA", &count);
    body.extend_from_slice(&sub(b"PGRP", &pgrp));
    if !pgrr.is_empty() {
        body.extend_from_slice(&sub(b"PGRR", &pgrr));
    }
    rec(b"PGRD", id, 0, &body, true)
}

fn glob_rec(id: u32, edid: &str, val: f32, tes4: bool) -> Vec<u8> {
    rec(
        b"GLOB",
        id,
        0,
        &[
            sub(b"EDID", &cstr(edid)),
            sub(b"FNAM", b"f"),
            sub(b"FLTV", &val.to_le_bytes()),
        ]
        .concat(),
        tes4,
    )
}

fn pack_travel(
    id: u32,
    edid: &str,
    target_ref: u32,
    radius: i32,
    start_hour: u8,
    dur: u8,
    tes4: bool,
) -> Vec<u8> {
    let mut pkdt = [0u8; 8];
    pkdt[4] = PK_TRAVEL;
    let mut pldt = [0u8; 12];
    pldt[4..8].copy_from_slice(&target_ref.to_le_bytes());
    pldt[8..12].copy_from_slice(&radius.to_le_bytes());
    let psdt = [255u8, 255, 0, start_hour, dur, 0, 0, 0];
    rec(
        b"PACK",
        id,
        0,
        &[
            sub(b"EDID", &cstr(edid)),
            sub(b"PKDT", &pkdt),
            sub(b"PLDT", &pldt),
            sub(b"PSDT", &psdt),
        ]
        .concat(),
        tes4,
    )
}

fn cell_block(cid: u32, edid: &str, persistent_refs: &[u8], tes4: bool) -> Vec<u8> {
    let c = rec(
        b"CELL",
        cid,
        0,
        &[sub(b"EDID", &cstr(edid)), sub(b"DATA", &[1])].concat(),
        tes4,
    );
    let pers = grup(cid.to_le_bytes(), 8, persistent_refs, tes4);
    let kids = grup(cid.to_le_bytes(), 6, &pers, tes4);
    [c, kids].concat()
}

fn load_schema(format: HeaderFormat) -> Schema {
    let dir = fnv_esm::schema::schema_dir_for(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas"),
        format,
    );
    Schema::load_dir(&dir).unwrap()
}

struct KeepRig {
    actor: FormId,
    key_base: FormId,
    pkg_court: FormId,
    cell_private: FormId,
    cell_middle: FormId,
    cell_hall: FormId,
    cell_alt: FormId,
    cell_outside: FormId,
}

#[derive(Clone, Copy)]
struct KeepOpts {
    base: u32,
    tes4: bool,
    give_key: bool,
    target_is_furn: bool,
    target_offset_x: f32,
    isolated_node_under_target: bool,
    override_to_alt: bool,
}

impl Default for KeepOpts {
    fn default() -> Self {
        Self {
            base: 0x0061_0000,
            tes4: true,
            give_key: true,
            target_is_furn: true,
            target_offset_x: 140.0,
            isolated_node_under_target: false,
            override_to_alt: false,
        }
    }
}

fn build_keep_plugins(title: &str, o: KeepOpts) -> (Vec<Plugin>, KeepRig) {
    let b = o.base;
    let tes4 = o.tes4;
    let key_base = b + 1;
    let door_base = b + 2;
    let furn_base = b + 3;
    let stat_base = b + 4;
    let npc_base = b + 5;
    let pkg_court = b + 6;
    let actor_ref = b + 10;
    let cell_private = b + 20;
    let cell_middle = b + 21;
    let cell_hall = b + 22;
    let cell_alt = b + 23;
    let cell_outside = b + 24;
    let door_pm = b + 30;
    let door_mp = b + 31;
    let door_mh = b + 32;
    let door_hm = b + 33;
    let door_ma = b + 34;
    let door_am = b + 35;
    let seat_hall = b + 40;
    let seat_alt = b + 41;

    let make_header = |masters: &[&str]| {
        let mut hedr = Vec::new();
        hedr.extend_from_slice(&(if tes4 { 1.0f32 } else { 1.34f32 }).to_le_bytes());
        hedr.extend_from_slice(&1u32.to_le_bytes());
        hedr.extend_from_slice(&0x800u32.to_le_bytes());
        let mut body = sub(b"HEDR", &hedr);
        for m in masters {
            body.extend_from_slice(&sub(b"MAST", &cstr(m)));
            body.extend_from_slice(&sub(b"DATA", &[0u8; 8]));
        }
        let flags = if masters.is_empty() { 1 } else { 0 };
        rec(b"TES4", 0, flags, &body, tes4)
    };

    let globs = [
        glob_rec(b + 80, "GameYear", 433.0, tes4),
        glob_rec(b + 81, "GameMonth", 7.0, tes4),
        glob_rec(b + 82, "GameDay", 27.0, tes4),
        glob_rec(b + 83, "GameDaysPassed", 1.0, tes4),
        glob_rec(b + 84, "GameHour", 12.0, tes4),
        glob_rec(b + 85, "TimeScale", 30.0, tes4),
    ]
    .concat();
    let key = rec(
        b"KEYM",
        key_base,
        0,
        &[
            sub(b"EDID", &cstr(&format!("{title}Key"))),
            sub(b"FULL", &cstr("Keep Wing Key")),
        ]
        .concat(),
        tes4,
    );
    let door = rec(
        b"DOOR",
        door_base,
        0,
        &[
            sub(b"EDID", &cstr(&format!("{title}Door"))),
            sub(b"FULL", &cstr("Inner Keep Door")),
        ]
        .concat(),
        tes4,
    );
    let furn = rec(
        b"FURN",
        furn_base,
        0,
        &[
            sub(b"EDID", &cstr(&format!("{title}Seat"))),
            sub(b"FULL", &cstr("Dais Seat")),
        ]
        .concat(),
        tes4,
    );
    let stat = rec(
        b"STAT",
        stat_base,
        0,
        &[
            sub(b"EDID", &cstr(&format!("{title}Marker"))),
            sub(b"FULL", &cstr("Stone Pillar")),
        ]
        .concat(),
        tes4,
    );
    let pack = pack_travel(pkg_court, &format!("{title}Court"), seat_hall, 0, 8, 10, tes4);

    let mut npc_body = [
        sub(b"EDID", &cstr(&format!("{title}Noble"))),
        sub(b"FULL", &cstr(title)),
        sub(b"PKID", &pkg_court.to_le_bytes()),
    ]
    .concat();
    if o.give_key {
        let mut cnto = [0u8; 8];
        cnto[0..4].copy_from_slice(&key_base.to_le_bytes());
        cnto[4..8].copy_from_slice(&1i32.to_le_bytes());
        npc_body.extend_from_slice(&sub(b"CNTO", &cnto));
    }
    let npc = rec(b"NPC_", npc_base, 0, &npc_body, tes4);

    let make_door = |id: u32, partner: u32, pos: [f32; 3], land: [f32; 3]| {
        let mut body = [
            sub(b"NAME", &door_base.to_le_bytes()),
            sub(b"XTEL", &xtel_bytes(partner, land, tes4)),
            sub(b"DATA", &pose_bytes(pos)),
        ]
        .concat();
        if tes4 {
            body.extend_from_slice(&sub(b"XLOC", &xloc_tes4(60, key_base)));
        }
        rec(b"REFR", id, 0x0400, &body, tes4)
    };
    let target_base = if o.target_is_furn { furn_base } else { stat_base };
    let target_pos = [1000.0 + o.target_offset_x, 0.0, 16.0];
    let alt_pos = [900.0 + o.target_offset_x, 0.0, 16.0];

    let actor_rec = rec(
        b"ACHR",
        actor_ref,
        0x0400,
        &[
            sub(b"NAME", &npc_base.to_le_bytes()),
            sub(b"DATA", &pose_bytes([0.0, 0.0, 0.0])),
        ]
        .concat(),
        tes4,
    );
    let seat_hall_rec = rec(
        b"REFR",
        seat_hall,
        0x0400,
        &[
            sub(b"NAME", &target_base.to_le_bytes()),
            sub(b"DATA", &pose_bytes(target_pos)),
        ]
        .concat(),
        tes4,
    );
    let seat_alt_rec = rec(
        b"REFR",
        seat_alt,
        0x0400,
        &[
            sub(b"NAME", &furn_base.to_le_bytes()),
            sub(b"DATA", &pose_bytes(alt_pos)),
        ]
        .concat(),
        tes4,
    );

    // Private wing: actor at 0, keyed exit door at 2400 u (~0.586 h in low_travel).
    let mut priv_refs = [
        actor_rec,
        make_door(door_pm, door_mp, [2400.0, 0.0, 0.0], [0.0, 0.0, 0.0]),
    ]
    .concat();
    let mut mid_refs = [
        make_door(door_mp, door_pm, [0.0, 0.0, 0.0], [2400.0, 0.0, 0.0]),
        make_door(door_mh, door_hm, [2200.0, 0.0, 0.0], [0.0, 0.0, 0.0]),
        make_door(door_ma, door_am, [1800.0, 0.0, 0.0], [0.0, 0.0, 0.0]),
    ]
    .concat();
    let mut hall_refs = [
        make_door(door_hm, door_mh, [0.0, 0.0, 0.0], [2200.0, 0.0, 0.0]),
        seat_hall_rec,
    ]
    .concat();
    let mut alt_refs = [
        make_door(door_am, door_ma, [0.0, 0.0, 0.0], [1800.0, 0.0, 0.0]),
        seat_alt_rec,
    ]
    .concat();

    if tes4 {
        priv_refs.extend_from_slice(&pgrd_record(
            b + 50,
            &[[0.0, 0.0, 0.0], [1200.0, 0.0, 0.0], [2400.0, 0.0, 0.0]],
            &[(0, 1), (1, 2)],
        ));
        mid_refs.extend_from_slice(&pgrd_record(
            b + 51,
            &[
                [0.0, 0.0, 0.0],
                [1100.0, 0.0, 0.0],
                [2200.0, 0.0, 0.0],
                [1800.0, 0.0, 0.0],
            ],
            &[(0, 1), (1, 2), (1, 3)],
        ));
        if o.isolated_node_under_target {
            // Connected floor stops at x = 600 (540 u from target); node 2 at target has 0 edges.
            hall_refs.extend_from_slice(&pgrd_record(
                b + 52,
                &[[0.0, 0.0, 0.0], [600.0, 0.0, 0.0], target_pos],
                &[(0, 1)],
            ));
        } else {
            // Connected floor ends at x = 1000 (`target_offset_x` away from dais furniture).
            hall_refs.extend_from_slice(&pgrd_record(
                b + 52,
                &[[0.0, 0.0, 0.0], [500.0, 0.0, 0.0], [1000.0, 0.0, 0.0]],
                &[(0, 1), (1, 2)],
            ));
        }
        alt_refs.extend_from_slice(&pgrd_record(
            b + 53,
            &[[0.0, 0.0, 0.0], [450.0, 0.0, 0.0], [900.0, 0.0, 0.0]],
            &[(0, 1), (1, 2)],
        ));
    }

    let cells = [
        cell_block(cell_private, &format!("{title}Private"), &priv_refs, tes4),
        cell_block(cell_middle, &format!("{title}Gallery"), &mid_refs, tes4),
        cell_block(cell_hall, &format!("{title}Hall"), &hall_refs, tes4),
        cell_block(cell_alt, &format!("{title}Council"), &alt_refs, tes4),
        cell_block(cell_outside, &format!("{title}Courtyard"), &[], tes4),
    ]
    .concat();

    let mut raw = make_header(&[]);
    for (sig, body) in [
        (*b"GLOB", globs),
        (*b"KEYM", key),
        (*b"DOOR", door),
        (*b"FURN", furn),
        (*b"STAT", stat),
        (*b"PACK", pack),
        (*b"NPC_", npc),
        (*b"CELL", cells),
    ] {
        raw.extend_from_slice(&grup(sig, 0, &body, tes4));
    }
    let mut plugins = vec![Plugin::parse(&raw, "T15Keep.esm".into()).unwrap()];
    if o.override_to_alt {
        let mut ov = make_header(&["T15Keep.esm"]);
        let alt_pack = pack_travel(pkg_court, &format!("{title}Court"), seat_alt, 0, 8, 10, tes4);
        ov.extend_from_slice(&grup(*b"PACK", 0, &alt_pack, tes4));
        plugins.push(Plugin::parse(&ov, "T15KeepOverride.esp".into()).unwrap());
    }

    (
        plugins,
        KeepRig {
            actor: FormId(actor_ref),
            key_base: FormId(key_base),
            pkg_court: FormId(pkg_court),
            cell_private: FormId(cell_private),
            cell_middle: FormId(cell_middle),
            cell_hall: FormId(cell_hall),
            cell_alt: FormId(cell_alt),
            cell_outside: FormId(cell_outside),
        },
    )
}

#[test]
fn t15_bound_placement_snaps_furniture_destination_and_clears_active_low_trip() {
    use fnv_game::snapshot_serde::{snapshot_from_slice, snapshot_to_vec};
    let schema = load_schema(HeaderFormat::Tes4);

    // Remapped IDs + translated titles + varied dais offsets (140 u and 260 u within 288 u cap).
    for (base, title, offset) in [
        (0x0061_0000u32, "Magistrate", 140.0f32),
        (0x0074_0000u32, "Gouverneur", 260.0f32),
    ] {
        let (plugins, rig) = build_keep_plugins(
            title,
            KeepOpts {
                base,
                target_offset_x: offset,
                ..Default::default()
            },
        );
        let lo = LoadOrder::new(&plugins).unwrap();
        let index = fnv_world::WorldIndex::build(&lo, &schema);
        let mut nav = NavGraph::default();
        let grid = PathGrids::load(&lo, &schema, &index, &mut nav);

        let mut sc = ScriptState::over_plugins(&plugins);
        let g = &mut sc.rt.as_mut().unwrap().game;
        g.cfg.package_interval = Some(10.0);
        g.set_loaded([rig.cell_outside].into_iter().collect());

        // Short 0.25 h catch-up starts a legitimate low_trip while actor is still in Private wing.
        let before = g.world.calendar().unwrap();
        let _ = g.world.advance_hours(0.25).unwrap();
        assert_eq!(g.catch_up_fast_travel_schedules(before, 0.25), 2);
        assert_eq!(g.cell_of(rig.actor), Some(rig.cell_private));
        assert_ne!(g.cell_of(rig.actor), Some(rig.cell_middle));
        assert!(
            g.extra.get(&rig.actor).is_some_and(|e| e.low_trip.is_some()),
            "{title}: precondition requires an active low_trip before player enters hall"
        );

        // Player enters the Great Hall: Schedule::place_bound_resident_after_settling hands off
        // the active low_trip, proves the 2-hop keyed PGRD route, snaps onto the connected floor
        // node beside the dais FURN, clears low_trip on commit, and marks arrived.
        g.set_loaded([rig.cell_hall].into_iter().collect());
        let mut sched = Schedule::default();
        let (_, placed) = sched.place_bound_resident_after_settling(g, &grid, &nav, rig.actor);
        let placed = placed.expect("bound placement must place resident with active low_trip onto FURN dais PGRD");
        assert_eq!(placed.package, rig.pkg_court);
        assert_eq!(placed.from_cell, rig.cell_private);
        assert_eq!(placed.to_cell, rig.cell_hall);
        assert_eq!(placed.hops, 2);
        assert!(
            (placed.to_pos[0] - 1000.0).abs() < 1e-2,
            "{title}: expected snap to connected floor node at x=1000, got {:?}",
            placed.to_pos
        );
        assert_eq!(g.cell_of(rig.actor), Some(rig.cell_hall));
        assert!(
            g.extra.get(&rig.actor).is_some_and(|e| e.low_trip.is_none() && e.package_goal_met),
            "{title}: committed bound placement must clear low_trip and mark Travel goal met"
        );

        // Cold save/reload persistence: actor stays placed and repeat bound placement is a no-op.
        let snap = snapshot_from_slice(&snapshot_to_vec(&g.snapshot()).unwrap()).unwrap();
        let world_r = fnv_sim::World::restore(g.world.forms, g.world.placed, &snap.sim).unwrap();
        let mut restored = fnv_game::Game::restore(g.data, world_r, g.cfg, &snap).unwrap();
        restored.set_loaded([rig.cell_hall].into_iter().collect());
        assert_eq!(restored.cell_of(rig.actor), Some(rig.cell_hall));
        assert!(restored.extra.get(&rig.actor).is_some_and(|e| e.low_trip.is_none()));
        assert!(place_bound_resident(&mut restored, &grid, &nav, rig.actor).is_none());
    }
}

#[test]
fn t15_bound_placement_override_and_negative_controls() {
    let tes4_schema = load_schema(HeaderFormat::Tes4);

    // 1. Winning .esp override redirects target to Council hall without recompiling.
    {
        let (plugins, rig) = build_keep_plugins(
            "OverrideNoble",
            KeepOpts {
                base: 0x0065_0000,
                override_to_alt: true,
                ..Default::default()
            },
        );
        let lo = LoadOrder::new(&plugins).unwrap();
        let index = fnv_world::WorldIndex::build(&lo, &tes4_schema);
        let mut nav = NavGraph::default();
        let grid = PathGrids::load(&lo, &tes4_schema, &index, &mut nav);

        let mut sc = ScriptState::over_plugins(&plugins);
        let g = &mut sc.rt.as_mut().unwrap().game;
        g.cfg.package_interval = Some(10.0);

        // Loading the original Hall does NOT place the actor because override moved target to Alt.
        g.set_loaded([rig.cell_hall].into_iter().collect());
        assert!(place_bound_resident(g, &grid, &nav, rig.actor).is_none());

        // Loading Council hall places the actor at the overridden dais FURN.
        g.set_loaded([rig.cell_alt].into_iter().collect());
        let placed = place_bound_resident(g, &grid, &nav, rig.actor)
            .expect("winning override target must place resident in Council hall");
        assert_eq!(placed.to_cell, rig.cell_alt);
        assert_eq!(g.cell_of(rig.actor), Some(rig.cell_alt));
    }

    // 2. Refused bound placement (key removed after low_trip started) MUST preserve low_trip.
    {
        let (plugins, rig) = build_keep_plugins(
            "KeyRemoved",
            KeepOpts {
                base: 0x0066_0000,
                ..Default::default()
            },
        );
        let lo = LoadOrder::new(&plugins).unwrap();
        let index = fnv_world::WorldIndex::build(&lo, &tes4_schema);
        let mut nav = NavGraph::default();
        let grid = PathGrids::load(&lo, &tes4_schema, &index, &mut nav);

        let mut sc = ScriptState::over_plugins(&plugins);
        let g = &mut sc.rt.as_mut().unwrap().game;
        g.cfg.package_interval = Some(10.0);
        g.set_loaded([rig.cell_outside].into_iter().collect());

        let before = g.world.calendar().unwrap();
        let _ = g.world.advance_hours(0.25).unwrap();
        let _ = g.catch_up_fast_travel_schedules(before, 0.25);
        assert!(g.extra.get(&rig.actor).is_some_and(|e| e.low_trip.is_some()));

        // Remove the key before entering the Hall -> locked door refuses bound placement,
        // and existing low_trip MUST remain untouched!
        g.world.remove_item(rig.actor, rig.key_base, 1).unwrap();
        g.set_loaded([rig.cell_hall].into_iter().collect());
        assert!(place_bound_resident(g, &grid, &nav, rig.actor).is_none());
        assert_eq!(g.cell_of(rig.actor), Some(rig.cell_private));
        assert!(
            g.extra.get(&rig.actor).is_some_and(|e| e.low_trip.is_some()),
            "failed/refused bound placement must NOT clear an active low_trip"
        );
    }

    // 3. Non-FURN (STAT) target 140 u from PGRD stays strictly fail-closed at 48 u.
    {
        let (plugins, rig) = build_keep_plugins(
            "StatRef",
            KeepOpts {
                base: 0x0067_0000,
                target_is_furn: false,
                target_offset_x: 140.0,
                ..Default::default()
            },
        );
        let lo = LoadOrder::new(&plugins).unwrap();
        let index = fnv_world::WorldIndex::build(&lo, &tes4_schema);
        let mut nav = NavGraph::default();
        let grid = PathGrids::load(&lo, &tes4_schema, &index, &mut nav);

        let mut sc = ScriptState::over_plugins(&plugins);
        let g = &mut sc.rt.as_mut().unwrap().game;
        g.cfg.package_interval = Some(10.0);
        g.set_loaded([rig.cell_hall].into_iter().collect());
        assert!(
            place_bound_resident(g, &grid, &nav, rig.actor).is_none(),
            "non-FURN STAT destination 140 u from PGRD must remain fail-closed"
        );
        assert_eq!(g.cell_of(rig.actor), Some(rig.cell_private));
    }

    // 4. FURN beyond FURN_BOUND_SNAP_RADIUS (340 u > 288 u) stays fail-closed.
    {
        let (plugins, rig) = build_keep_plugins(
            "FarFurn",
            KeepOpts {
                base: 0x0068_0000,
                target_is_furn: true,
                target_offset_x: 340.0,
                ..Default::default()
            },
        );
        let lo = LoadOrder::new(&plugins).unwrap();
        let index = fnv_world::WorldIndex::build(&lo, &tes4_schema);
        let mut nav = NavGraph::default();
        let grid = PathGrids::load(&lo, &tes4_schema, &index, &mut nav);

        let mut sc = ScriptState::over_plugins(&plugins);
        let g = &mut sc.rt.as_mut().unwrap().game;
        g.cfg.package_interval = Some(10.0);
        g.set_loaded([rig.cell_hall].into_iter().collect());
        assert!(
            place_bound_resident(g, &grid, &nav, rig.actor).is_none(),
            "FURN beyond 288 u snap ceiling must remain fail-closed"
        );
    }

    // 5. Isolated (zero-edge) PGRD node directly under FURN is rejected fail-closed.
    {
        let (plugins, rig) = build_keep_plugins(
            "IsolatedFurn",
            KeepOpts {
                base: 0x0069_0000,
                target_is_furn: true,
                target_offset_x: 140.0,
                isolated_node_under_target: true,
                ..Default::default()
            },
        );
        let lo = LoadOrder::new(&plugins).unwrap();
        let index = fnv_world::WorldIndex::build(&lo, &tes4_schema);
        let mut nav = NavGraph::default();
        let grid = PathGrids::load(&lo, &tes4_schema, &index, &mut nav);

        let mut sc = ScriptState::over_plugins(&plugins);
        let g = &mut sc.rt.as_mut().unwrap().game;
        g.cfg.package_interval = Some(10.0);
        g.set_loaded([rig.cell_hall].into_iter().collect());
        assert!(
            place_bound_resident(g, &grid, &nav, rig.actor).is_none(),
            "isolated PGRD node under FURN must never be accepted"
        );
    }

    // 6. Sibling FNV (HeaderFormat::Fallout) negative control: both catch-up and bound placement are no-ops.
    {
        let (plugins, rig) = build_keep_plugins(
            "FalloutCtrl",
            KeepOpts {
                base: 0x006A_0000,
                tes4: false,
                give_key: false,
                ..Default::default()
            },
        );
        let mut sc = ScriptState::over_plugins(&plugins);
        let g = &mut sc.rt.as_mut().unwrap().game;
        g.cfg.package_interval = Some(20.0);
        g.set_loaded([rig.cell_outside].into_iter().collect());
        let before = g.world.calendar().unwrap();
        let _ = g.world.advance_hours(5.0).unwrap();
        assert_eq!(g.catch_up_fast_travel_schedules(before, 5.0), 0);
        g.set_loaded([rig.cell_hall].into_iter().collect());
        assert!(
            place_bound_resident(g, &PathGrids::default(), &NavGraph::default(), rig.actor)
                .is_none()
        );
        assert_eq!(g.cell_of(rig.actor), Some(rig.cell_private));
    }
}

#[test]
fn t15_fast_travel_catchup_arrives_before_player_enters_keep_hall() {
    let schema = load_schema(HeaderFormat::Tes4);
    let (plugins, rig) = build_keep_plugins(
        "Chancellerie",
        KeepOpts {
            base: 0x006C_0000,
            ..Default::default()
        },
    );
    let lo = LoadOrder::new(&plugins).unwrap();
    let index = fnv_world::WorldIndex::build(&lo, &schema);
    let mut nav = NavGraph::default();
    let grid = PathGrids::load(&lo, &schema, &index, &mut nav);

    let mut sc = ScriptState::over_plugins(&plugins);
    let g = &mut sc.rt.as_mut().unwrap().game;
    g.cfg.package_interval = Some(10.0);
    g.set_loaded([rig.cell_outside].into_iter().collect());

    // 5 h fast travel from 12:00 -> 17:00 advances the 2-hop keyed keep schedule to Hall
    // BEFORE the player ever enters the interior.
    let before = g.world.calendar().unwrap();
    let after = g.world.advance_hours(5.0).unwrap();
    assert_eq!(g.catch_up_fast_travel_schedules(before, 5.0), 6);
    assert_eq!(g.world.calendar().unwrap(), after);
    assert_eq!(g.cell_of(rig.actor), Some(rig.cell_hall));
    assert!(g
        .extra
        .get(&rig.actor)
        .is_some_and(|e| e.package_goal_met && e.low_trip.is_none()));

    // Once the player enters Hall, resident is already there so bound placement is a no-op.
    g.set_loaded([rig.cell_hall].into_iter().collect());
    assert!(place_bound_resident(g, &grid, &nav, rig.actor).is_none());
}
