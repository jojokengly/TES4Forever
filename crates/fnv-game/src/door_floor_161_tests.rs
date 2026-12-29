use super::*;
use crate::ai::headless::{Navigation, Surface};
use crate::data::GameData;
use crate::game::{Game, GameConfig};
use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_sim::{FormId, FormStore, RefTable, SimConfig, World};
use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;

fn cstr(s: &str) -> Vec<u8> {
    let mut v = s.as_bytes().to_vec();
    v.push(0);
    v
}

fn sub(k: &[u8; 4], v: &[u8]) -> Vec<u8> {
    [k.as_slice(), &(v.len() as u16).to_le_bytes(), v].concat()
}

fn rec(k: &[u8; 4], id: u32, flags: u32, v: &[u8], tes4: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(v.len() + if tes4 { 20 } else { 24 });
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

fn pos_bytes(p: [f32; 3], rot: [f32; 3]) -> Vec<u8> {
    let mut v = Vec::with_capacity(24);
    for x in p.into_iter().chain(rot) {
        v.extend_from_slice(&x.to_le_bytes());
    }
    v
}

fn xtel_bytes(peer: u32, pos: [f32; 3], rot: [f32; 3]) -> Vec<u8> {
    let mut v = Vec::with_capacity(28);
    v.extend_from_slice(&peer.to_le_bytes());
    for x in pos.into_iter().chain(rot) {
        v.extend_from_slice(&x.to_le_bytes());
    }
    v
}

const CELL_A: u32 = 0x9101;
const CELL_B: u32 = 0x9102;
const DOOR_BASE: u32 = 0x9110;
const STAT_BASE: u32 = 0x9111;
const NPC_BASE: u32 = 0x9112;
const DOOR_A: u32 = 0x9120;
const DOOR_B: u32 = 0x9121;
const DOOR_ONEWAY: u32 = 0x9122;
const MARKER_A: u32 = 0x9123;
const FOLLOWER: u32 = 0x9130;
const PACK_FOLLOW: u32 = 0x9140;

fn build_plugin(tes4: bool) -> Plugin {
    let ver: f32 = if tes4 { 0.8 } else { 1.32 };
    let mut out = rec(
        b"TES4",
        0,
        1,
        &sub(
            b"HEDR",
            &[&ver.to_le_bytes()[..], &1u32.to_le_bytes()[..], &0x9000u32.to_le_bytes()[..]].concat(),
        ),
        tes4,
    );
    out.extend(grp(
        b"DOOR",
        0,
        &rec(b"DOOR", DOOR_BASE, 0, &sub(b"EDID", &cstr("TestDoor")), tes4),
        tes4,
    ));
    out.extend(grp(
        b"STAT",
        0,
        &rec(b"STAT", STAT_BASE, 0, &sub(b"EDID", &cstr("TestMarker")), tes4),
        tes4,
    ));
    let mut pack_body = sub(b"EDID", &cstr("FollowPlayer"));
    pack_body.extend(sub(b"PKDT", &[0, 0, 0, 0, 3, 0, 0, 0])); // Follow = 3
    pack_body.extend(sub(b"PSDT", &[0xFF, 0xFF, 0, 0xFF, 0, 0, 0, 0]));
    pack_body.extend(sub(
        b"PTDT",
        &[&0i32.to_le_bytes()[..], &0x14u32.to_le_bytes()[..], &64i32.to_le_bytes()[..]].concat(),
    ));
    out.extend(grp(b"PACK", 0, &rec(b"PACK", PACK_FOLLOW, 0, &pack_body, tes4), tes4));

    let mut npc_body = sub(b"EDID", &cstr("MateNpc"));
    npc_body.extend(sub(b"ACBS", &vec![0u8; if tes4 { 16 } else { 24 }]));
    npc_body.extend(sub(b"DATA", &vec![5u8; if tes4 { 33 } else { 11 }]));
    out.extend(grp(
        b"NPC_",
        0,
        &[
            rec(b"NPC_", 0x07, 0, &sub(b"EDID", &cstr("Player")), tes4),
            rec(b"NPC_", NPC_BASE, 0, &npc_body, tes4),
        ]
        .concat(),
        tes4,
    ));

    // DOOR_A sits mid-height at z = +100.0; reciprocal DOOR_B's XTEL lands on floor at z = 0.0.
    let cell_a_refs = [
        rec(
            b"ACHR",
            0x14,
            0,
            &[sub(b"NAME", &7u32.to_le_bytes()), sub(b"DATA", &pos_bytes([0., 0., 0.], [0., 0., 0.]))].concat(),
            tes4,
        ),
        rec(
            b"REFR",
            DOOR_A,
            0,
            &[
                sub(b"NAME", &DOOR_BASE.to_le_bytes()),
                sub(b"DATA", &pos_bytes([200., 0., 100.], [0., 0., 0.])),
                sub(b"XTEL", &xtel_bytes(DOOR_B, [20., 20., 0.], [0., 0., 0.])),
            ]
            .concat(),
            tes4,
        ),
        rec(
            b"REFR",
            DOOR_ONEWAY,
            0,
            &[
                sub(b"NAME", &DOOR_BASE.to_le_bytes()),
                sub(b"DATA", &pos_bytes([400., 0., 100.], [0., 0., 0.])),
                sub(b"XTEL", &xtel_bytes(0x9999, [20., 20., 0.], [0., 0., 0.])),
            ]
            .concat(),
            tes4,
        ),
        rec(
            b"REFR",
            MARKER_A,
            0,
            &[
                sub(b"NAME", &STAT_BASE.to_le_bytes()),
                sub(b"DATA", &pos_bytes([600., 50., 75.], [0., 0., 0.])),
            ]
            .concat(),
            tes4,
        ),
    ]
    .concat();
    let cell_b_refs = [
        rec(
            b"REFR",
            DOOR_B,
            0,
            &[
                sub(b"NAME", &DOOR_BASE.to_le_bytes()),
                sub(b"DATA", &pos_bytes([0., 0., 100.], [0., 0., 0.])),
                sub(b"XTEL", &xtel_bytes(DOOR_A, [180., 0., 0.], [0., 0., 1.5])),
            ]
            .concat(),
            tes4,
        ),
        rec(
            b"ACHR",
            FOLLOWER,
            0,
            &[
                sub(b"NAME", &NPC_BASE.to_le_bytes()),
                sub(b"DATA", &pos_bytes([10., 10., 0.], [0., 0., 0.])),
            ]
            .concat(),
            tes4,
        ),
    ]
    .concat();
    for (cid, refs) in [(CELL_A, cell_a_refs), (CELL_B, cell_b_refs)] {
        let ch = grp(&cid.to_le_bytes(), 6, &grp(&cid.to_le_bytes(), 8, &refs, tes4), tes4);
        out.extend(grp(
            b"CELL",
            0,
            &[rec(b"CELL", cid, 0, &sub(b"DATA", &[1]), tes4), ch].concat(),
            tes4,
        ));
    }
    Plugin::parse(&out, if tes4 { "DoorFloor161.esm" } else { "Fnv161.esm" }.into()).unwrap()
}

fn build_env(tes4: bool) -> (GameData, FormStore, RefTable) {
    let schema_dir = fnv_esm::schema::schema_dir_for(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas"),
        if tes4 { fnv_esm::HeaderFormat::Tes4 } else { fnv_esm::HeaderFormat::Fallout },
    );
    let schema = Schema::load_dir(&schema_dir).unwrap();
    let plugins = [build_plugin(tes4)];
    let lo = LoadOrder::new(&plugins).unwrap();
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let table = fnv_script::FunctionTable::builtin().unwrap();
    let j: serde_json::Value = serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).unwrap();
    let data = GameData::build(&lo, &schema, table, &j, &refs);
    (data, forms, refs)
}

/// Floor-aware synthetic nav: floor is z == 0.0 inside `CELL_A`, with optional blocked XY points.
struct FloorNav {
    cell: FormId,
    blocked: Vec<([f32; 2], f32)>,
    covered: bool,
}

impl Navigation for FloorNav {
    fn grid(&self, _: FormId) -> Option<&fnv_world::pathgrid::PathGrid> {
        None
    }
    fn speed(&self, _: &Game<'_>, _: FormId) -> f32 {
        180.0
    }
    fn walkable(&self, _: &Game<'_>, _: FormId, _: [f32; 3], _: [f32; 3]) -> bool {
        true
    }
    fn contact(&self, _: &Game<'_>, _: FormId, _: FormId) -> bool {
        true
    }
    fn landing_clear(&self, _: &Game<'_>, _: FormId, cell: FormId, feet: [f32; 3]) -> bool {
        if !self.covered || cell != self.cell || (feet[2] - 0.0).abs() > 1.0 {
            return false;
        }
        !self
            .blocked
            .iter()
            .any(|(xy, r)| (feet[0] - xy[0]).hypot(feet[1] - xy[1]) <= *r)
    }
    fn surface_below(&self, _: &Game<'_>, _: FormId, cell: FormId, feet: [f32; 3]) -> Surface {
        if !self.covered || cell != self.cell {
            return Surface::Uncovered;
        }
        let _ = feet;
        Surface::Solid { z: 0.0 }
    }
}

#[test]
fn move_player_to_reciprocal_door_lands_player_and_teammate_on_rev_xtel_floor() {
    let (mut data, forms, refs) = build_env(true);
    let nav = Arc::new(FloorNav {
        cell: FormId(CELL_A),
        blocked: vec![],
        covered: true,
    });
    data.headless_navigation = Some(nav.clone());
    let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
    g.new_game();
    g.set_loaded([FormId(CELL_A)].into_iter().collect());
    // Place player in CELL_B with FOLLOWER as a live teammate so MovePlayer triggers bring_teammates.
    g.set_actor_place(FormId::PLAYER_REF, Some(FormId(CELL_B)), [10., 0., 0.], 0.0).unwrap();
    g.extra.entry(FormId(FOLLOWER)).or_default().teammate = true;

    let mut st = RunState::default();
    let _ = step(
        &mut g,
        &mut st,
        &Action::MovePlayer { to: format!("{DOOR_A:#010x}") },
    )
    .unwrap();

    let p = g.world.peek(FormId::PLAYER_REF).unwrap();
    assert_eq!(p.cell, Some(FormId(CELL_A)));
    assert_eq!(p.pos, [180., 0., 0.], "player must land on rev_XTEL floor, not DOOR.DATA z=100");
    assert!(nav.landing_clear(&g, FormId::PLAYER_REF, FormId(CELL_A), p.pos));

    let f = g.world.peek(FormId(FOLLOWER)).unwrap();
    assert_eq!(f.cell, Some(FormId(CELL_A)));
    assert!((f.pos[2] - 0.0).abs() <= 1e-3, "follower must land on floor, got {:?}", f.pos);
    assert!(nav.landing_clear(&g, FormId(FOLLOWER), FormId(CELL_A), f.pos));
}

#[test]
fn place_beside_picks_alternate_clear_floor_when_default_side_blocked() {
    let (mut data, forms, refs) = build_env(true);
    // Heading 0 -> default side offset is (-160, 0, 0) from player at (0, 0, 0). Block it!
    let nav = Arc::new(FloorNav {
        cell: FormId(CELL_A),
        blocked: vec![([-160., 0.], 16.0)],
        covered: true,
    });
    data.headless_navigation = Some(nav.clone());
    let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
    g.new_game();
    g.set_loaded([FormId(CELL_A)].into_iter().collect());
    g.set_actor_place(FormId::PLAYER_REF, Some(FormId(CELL_A)), [0., 0., 0.], 0.0).unwrap();

    let placed = g.place_beside(FormId::PLAYER_REF, vec![FormId(FOLLOWER)]);
    assert_eq!(placed, vec![FormId(FOLLOWER)]);
    let f = g.world.peek(FormId(FOLLOWER)).unwrap();
    assert_ne!(f.pos, [-160., 0., 0.], "must avoid blocked default offset");
    assert!(nav.landing_clear(&g, FormId(FOLLOWER), FormId(CELL_A), f.pos));
}

#[test]
fn negative_controls_marker_oneway_non_tes4_and_no_nav_unchanged() {
    // 1. Non-door marker and non-reciprocal door keep exact DATA position.
    let (mut data, forms, refs) = build_env(true);
    data.headless_navigation = Some(Arc::new(FloorNav {
        cell: FormId(CELL_A),
        blocked: vec![],
        covered: true,
    }));
    let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
    g.new_game();
    g.set_loaded([FormId(CELL_A)].into_iter().collect());
    let mut st = RunState::default();
    step(
        &mut g,
        &mut st,
        &Action::MovePlayer { to: format!("{MARKER_A:#010x}") },
    )
    .unwrap();
    assert_eq!(g.world.peek(FormId::PLAYER_REF).unwrap().pos, [600., 50., 75.]);
    step(
        &mut g,
        &mut st,
        &Action::MovePlayer { to: format!("{DOOR_ONEWAY:#010x}") },
    )
    .unwrap();
    assert_eq!(g.world.peek(FormId::PLAYER_REF).unwrap().pos, [400., 0., 100.]);

    // 2. No headless_navigation keeps legacy place_beside offset even at z=100.
    let (d_no_nav, f2, r2) = build_env(true);
    let mut g2 = Game::new(&d_no_nav, World::new(&f2, &r2, SimConfig::default()), GameConfig::default());
    g2.new_game();
    g2.set_loaded(BTreeSet::new());
    g2.set_actor_place(FormId::PLAYER_REF, Some(FormId(CELL_A)), [0., 0., 100.], 0.0).unwrap();
    g2.place_beside(FormId::PLAYER_REF, vec![FormId(FOLLOWER)]);
    assert_eq!(g2.world.peek(FormId(FOLLOWER)).unwrap().pos, [-160., 0., 100.]);

    // 3. Non-TES4 (FNV) with headless_navigation set keeps legacy place_beside + MovePlayer untouched.
    let (mut df, ff, rf) = build_env(false);
    df.headless_navigation = Some(Arc::new(FloorNav {
        cell: FormId(CELL_A),
        blocked: vec![([-160., 0.], 16.0)],
        covered: true,
    }));
    let mut gf = Game::new(&df, World::new(&ff, &rf, SimConfig::default()), GameConfig::default());
    gf.new_game();
    gf.set_loaded([FormId(CELL_A)].into_iter().collect());
    gf.set_actor_place(FormId::PLAYER_REF, Some(FormId(CELL_A)), [0., 0., 100.], 0.0).unwrap();
    gf.place_beside(FormId::PLAYER_REF, vec![FormId(FOLLOWER)]);
    assert_eq!(gf.world.peek(FormId(FOLLOWER)).unwrap().pos, [-160., 0., 100.]);
}
