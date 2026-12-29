use super::*;
use fnv_game::ai::headless::Navigation;
use fnv_world::pathgrid::{PathGrid, PathGridPoint};
use std::sync::Arc;

struct Portal138Nav {
    grid: PathGrid,
    source: FormId,
    peer_cell: FormId,
    door: FormId,
    allow_door_contact: bool,
}

impl Navigation for Portal138Nav {
    fn door_contact(&self, _: &Game<'_>, _: FormId, door: FormId) -> bool {
        self.allow_door_contact && door == self.door
    }
    fn landing_clear(&self, _: &Game<'_>, _: FormId, cell: FormId, _: [f32; 3]) -> bool {
        cell == self.peer_cell
    }
    fn remote_landing_clear(&self, _: &Game<'_>, _: FormId, cell: FormId, _: [f32; 3]) -> bool {
        cell == self.peer_cell
    }
    fn grid(&self, cell: FormId) -> Option<&PathGrid> {
        (cell == self.source).then_some(&self.grid)
    }
    fn speed(&self, _: &Game<'_>, _: FormId) -> f32 {
        120.
    }
    fn walkable(&self, _: &Game<'_>, _: FormId, _: [f32; 3], _: [f32; 3]) -> bool {
        true
    }
    fn contact(&self, _: &Game<'_>, _: FormId, _: FormId) -> bool {
        true
    }
}

#[derive(Default)]
struct P138Case {
    shift: u32,
    prefix: bool,
    rename: bool,
    /// `door_a` REFR.DATA position (defaults to tall pivot `[90., 0., 100.]` above floor `z=0`).
    door_pos: Option<[f32; 3]>,
    /// `door_b` XTEL landing position back in `cell_a` (defaults to floor `[90., 0., 0.]`).
    peer_xtel_pos: Option<[f32; 3]>,
    /// Override `door_b` XTEL target door ID (for non-reciprocal control).
    non_reciprocal: bool,
    /// Omit `door_b` XTEL entirely.
    no_peer_xtel: bool,
    /// Point `door_b` XTEL to a third cell's door (wrong return cell).
    wrong_return_cell: bool,
    /// Non-finite landing Z in `door_b` XTEL.
    nan_peer_xtel: bool,
    /// Move `door_a` dynamically before stepping.
    move_door_at_runtime: bool,
    /// Attach an `ON_ACTIVATE` script to the door base.
    scripted_door: bool,
    /// Lock `door_a`.
    lock_door: bool,
    /// Block `door_contact`.
    block_door_contact: bool,
    /// Load both `cell_a` and `cell_b` (resident-to-resident path).
    both_loaded: bool,
    /// Distance of `marker` in `cell_b` from `door_b` landing `[450., 0., 0.]`.
    marker_offset_x: f32,
}

fn build_p138(c: P138Case, run: impl FnOnce(&mut Game<'_>, &dyn Fn(u32) -> FormId)) {
    let raw = |i: u32| 0x8000 + c.shift + i;
    let id = |i: u32| FormId(raw(i) | (u32::from(c.prefix) << 24));
    let mut plugins = Vec::new();
    if c.prefix {
        plugins.push(Plugin::parse(&tes4_header(true, &[]), "Prior.esm".into()).unwrap());
    }
    let mut bytes = tes4_header(true, &[]);
    let r = |tag: &[u8; 4], i, flags, body: &[u8]| rec(tag, raw(i), flags, body, true);
    let label = |i| {
        sub(
            b"EDID",
            format!("{}{i}\0", if c.rename { "Cobalt" } else { "Amber" }).as_bytes(),
        )
    };
    let mut globals = vec![];
    for (n, (k, v)) in [
        ("GameYear", 11f32),
        ("GameMonth", 2.),
        ("GameDay", 4.),
        ("GameDaysPassed", 3.),
        ("GameHour", 13.0),
    ]
    .into_iter()
    .enumerate()
    {
        globals.extend(r(
            b"GLOB",
            100 + n as u32,
            0,
            &[
                sub(b"EDID", format!("{k}\0").as_bytes()),
                sub(b"FNAM", b"f"),
                sub(b"FLTV", &v.to_le_bytes()),
            ]
            .concat(),
        ));
    }
    bytes.extend(grup_top(b"GLOB", &globals, true));

    let scda = build_blocks_scda(&[
        (fnv_game::game::event::ON_PACKAGE_START, vec![]),
        (fnv_game::game::event::ON_PACKAGE_DONE, vec![]),
        (fnv_game::game::event::ON_PACKAGE_CHANGE, vec![]),
    ]);
    let mut scpts = scpt_rec(raw(7), "Watch", &scda, &[], true);
    if c.scripted_door {
        let door_scda = build_blocks_scda(&[(fnv_game::game::event::ON_ACTIVATE, vec![])]);
        scpts.extend(scpt_rec(raw(8), "BlockDoor", &door_scda, &[], true));
    }
    bytes.extend(grup_top(b"SCPT", &scpts, true));

    let actor = [
        label(1),
        sub(b"ACBS", &[0u8; 16]),
        sub(b"PKID", &raw(5).to_le_bytes()),
        sub(b"SCRI", &raw(7).to_le_bytes()),
    ]
    .concat();
    bytes.extend(grup_top(b"NPC_", &r(b"NPC_", 1, 0, &actor), true));

    let mut door_base = label(2);
    if c.scripted_door {
        door_base.extend(sub(b"SCRI", &raw(8).to_le_bytes()));
    }
    bytes.extend(grup_top(b"DOOR", &r(b"DOOR", 2, 0, &door_base), true));
    bytes.extend(grup_top(b"STAT", &r(b"STAT", 3, 0, &label(3)), true));

    // Travel (type 6), PLDT NearReference marker (id(21)), radius 0, no PTDT.
    let mut loc = [0u8; 12];
    loc[0..4].copy_from_slice(&0u32.to_le_bytes());
    loc[4..8].copy_from_slice(&raw(21).to_le_bytes());
    loc[8..12].copy_from_slice(&0i32.to_le_bytes());
    let pkdt = [
        fnv_game::package::flags::MUST_COMPLETE.to_le_bytes().as_slice(),
        &[6, 0, 0, 0],
    ]
    .concat();
    let pack = [
        label(5),
        sub(b"PKDT", &pkdt),
        sub(b"PSDT", &[0xFF, 0xFF, 0xFF, 0xFF, 13, 0, 5, 0]),
        sub(b"PLDT", &loc),
    ]
    .concat();
    bytes.extend(grup_top(b"PACK", &r(b"PACK", 5, 0, &pack), true));

    let placed = |i, base, pos: [f32; 3], tag: &[u8; 4], extra: &[u8]| {
        let mut data = [0u8; 24];
        for k in 0..3 {
            data[k * 4..(k + 1) * 4].copy_from_slice(&pos[k].to_le_bytes());
        }
        r(
            tag,
            i,
            0,
            &[
                sub(b"NAME", &raw(base).to_le_bytes()),
                extra.to_vec(),
                sub(b"DATA", &data),
            ]
            .concat(),
        )
    };
    let xtel = |peer, pos: [f32; 3]| {
        let mut b = [0u8; 32];
        b[..4].copy_from_slice(&raw(peer).to_le_bytes());
        for k in 0..3 {
            b[4 + k * 4..8 + k * 4].copy_from_slice(&pos[k].to_le_bytes());
        }
        sub(b"XTEL", &b)
    };
    let xloc = |level: u8| {
        let mut b = [0u8; 12];
        b[0] = level;
        sub(b"XLOC", &b)
    };

    let door_pos = c.door_pos.unwrap_or([90., 0., 100.]);
    let peer_xtel_pos = if c.nan_peer_xtel {
        [90., 0., f32::NAN]
    } else {
        c.peer_xtel_pos.unwrap_or([90., 0., 0.])
    };
    let door_a_extra = [
        xtel(23, [450., 0., 0.]),
        if c.lock_door { xloc(50) } else { vec![] },
    ]
    .concat();
    let mut cell_a_refs = placed(20, 1, [0., 0., 0.], b"ACHR", &[]);
    cell_a_refs.extend(placed(22, 2, door_pos, b"REFR", &door_a_extra));

    let door_b_extra = if c.no_peer_xtel {
        vec![]
    } else if c.wrong_return_cell {
        xtel(25, peer_xtel_pos)
    } else if c.non_reciprocal {
        xtel(24, peer_xtel_pos)
    } else {
        xtel(22, peer_xtel_pos)
    };
    let mut cell_b_refs = placed(23, 2, [450., 0., 100.], b"REFR", &door_b_extra);
    cell_b_refs.extend(placed(
        21,
        3,
        [450. + c.marker_offset_x.max(200.), 0., 0.],
        b"REFR",
        &[],
    ));
    let mut cell_a_refs_full = cell_a_refs;
    if c.non_reciprocal {
        cell_a_refs_full.extend(placed(24, 2, [200., 200., 0.], b"REFR", &[]));
    }

    let cell_a = [
        r(b"CELL", 10, 0, &[label(10), sub(b"DATA", &[1])].concat()),
        grup_children(raw(10), 6, &grup_children(raw(10), 8, &cell_a_refs_full, true), true),
    ]
    .concat();
    let cell_b = [
        r(b"CELL", 11, 0, &[label(11), sub(b"DATA", &[1])].concat()),
        grup_children(raw(11), 6, &grup_children(raw(11), 8, &cell_b_refs, true), true),
    ]
    .concat();
    let mut cells = [cell_a, cell_b].concat();
    if c.wrong_return_cell {
        let cell_c_refs = placed(25, 2, [0., 0., 0.], b"REFR", &[]);
        cells.extend(r(b"CELL", 12, 0, &[label(12), sub(b"DATA", &[1])].concat()));
        cells.extend(grup_children(
            raw(12),
            6,
            &grup_children(raw(12), 8, &cell_c_refs, true),
            true,
        ));
    }
    bytes.extend(grup_top(b"CELL", &cells, true));

    plugins.push(Plugin::parse(&bytes, "Portal138.esm".into()).unwrap());
    let lo = LoadOrder::new(&plugins).unwrap();
    let schema = Schema::load_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/oblivion")).unwrap();
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let mut data = GameData::build(
        &lo,
        &schema,
        FunctionTable::builtin().unwrap(),
        &serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).unwrap(),
        &refs,
    );

    let grid = PathGrid {
        form_id: raw(40),
        cell: id(10).0,
        points: vec![[0., 0., 0.], [90., 0., 0.]]
            .into_iter()
            .map(|pos| PathGridPoint {
                pos,
                connection_count: 0,
                auto_generated: false,
                enabled: true,
            })
            .collect(),
        adjacency: vec![vec![1], vec![0]],
        inter_cell: vec![],
        ref_links: vec![],
    };
    let nav = Arc::new(Portal138Nav {
        grid,
        source: id(10),
        peer_cell: id(11),
        door: id(22),
        allow_door_contact: !c.block_door_contact,
    });
    data.headless_navigation = Some(nav);

    let mut g = Game::new(
        &data,
        World::new(&forms, &refs, SimConfig::default()),
        GameConfig {
            headless_packages: true,
            package_interval: Some(1.),
            ..Default::default()
        },
    );
    let loaded = if c.both_loaded {
        [id(10), id(11)].into_iter().collect()
    } else {
        [id(10)].into_iter().collect()
    };
    g.set_loaded(loaded);
    if c.move_door_at_runtime {
        g.world.get(id(22)).unwrap().pos = [90., 5., 100.];
    }
    run(&mut g, &id);
}

#[test]
fn portal_138_tall_pivot_uses_reciprocal_xtel_landing_and_completes() {
    build_p138(P138Case::default(), |g, id| {
        let actor = id(20);
        advance(g, 1.1);
        assert_eq!(g.extra[&actor].current_package, Some(id(5)));
        for _ in 0..120 {
            g.tick();
            if g.cell_of(actor) == Some(id(11)) {
                break;
            }
        }
        assert_eq!(g.cell_of(actor), Some(id(11)), "tall-pivot door must cross using reciprocal XTEL floor landing");
        assert_eq!(g.world.peek(actor).unwrap().pos, [450., 0., 0.]);
        assert_eq!(g.action_refs.get(&id(22)), Some(&actor));
        assert!(g.extra[&actor].low_trip.is_some(), "continue_from_portal must install final leg");
        assert!(!g.extra[&actor].package_goal_met);
        // Advance past the final unloaded leg (200u / 4096u/h ~ 0.049h).
        advance(g, 0.25);
        assert!(g.extra[&actor].package_goal_met, "final leg must complete via ordinary low_travel consumer");
    });
}

#[test]
fn portal_138_rename_remap_and_load_order_prefix() {
    build_p138(
        P138Case {
            shift: 910,
            prefix: true,
            rename: true,
            ..Default::default()
        },
        |g, id| {
            let actor = id(20);
            advance(g, 1.1);
            for _ in 0..120 {
                g.tick();
                if g.cell_of(actor) == Some(id(11)) {
                    break;
                }
            }
            assert_eq!(g.cell_of(actor), Some(id(11)));
            assert_eq!(g.action_refs.get(&id(22)), Some(&actor));
            assert!(g.extra[&actor].low_trip.is_some());
            advance(g, 0.25);
            assert!(g.extra[&actor].package_goal_met);
        },
    );
}

#[test]
fn portal_138_reciprocal_override_off_pgrd_fails_closed_without_fallback() {
    // Guardrail #1: door pivot IS at floor height [90, 0, 0] (would pass anchor() if used as fallback!),
    // while reciprocal peer XTEL landing is moved off-PGRD to [90, 0, 200].
    // Must return peer_tp.pos unconditionally and FAIL CLOSED at anchor(&grid, peer_tp.pos).
    build_p138(
        P138Case {
            door_pos: Some([90., 0., 0.]),
            peer_xtel_pos: Some([90., 0., 200.]),
            ..Default::default()
        },
        |g, id| {
            let actor = id(20);
            advance(g, 1.1);
            for _ in 0..120 {
                g.tick();
            }
            assert_eq!(g.cell_of(actor), Some(id(10)));
            assert_eq!(g.world.peek(actor).map_or([0., 0., 0.], |s| s.pos), [0., 0., 0.]);
            assert!(g.action_refs.get(&id(22)).is_none());
        },
    );
}

#[test]
fn portal_138_dynamic_door_move_and_absent_or_broken_inputs_refuse() {
    let refusals = [
        P138Case { move_door_at_runtime: true, ..Default::default() },
        P138Case { non_reciprocal: true, ..Default::default() },
        P138Case { no_peer_xtel: true, ..Default::default() },
        P138Case { wrong_return_cell: true, ..Default::default() },
        P138Case { nan_peer_xtel: true, ..Default::default() },
        P138Case { scripted_door: true, ..Default::default() },
        P138Case { lock_door: true, ..Default::default() },
        // Reciprocal XTEL landing also > 128u away: proves anchor() bounds are untouched.
        P138Case { peer_xtel_pos: Some([235., 0., 0.]), ..Default::default() },
    ];
    for case in refusals {
        build_p138(case, |g, id| {
            let actor = id(20);
            advance(g, 1.1);
            for _ in 0..120 {
                g.tick();
            }
            assert_eq!(g.cell_of(actor), Some(id(10)));
            assert_eq!(g.world.peek(actor).map_or([0., 0., 0.], |s| s.pos), [0., 0., 0.]);
            assert!(g.action_refs.get(&id(22)).is_none());
        });
    }
}

#[test]
fn portal_138_blocked_door_contact_stops_at_floor_stance() {
    build_p138(
        P138Case { block_door_contact: true, ..Default::default() },
        |g, id| {
            let actor = id(20);
            advance(g, 1.1);
            for _ in 0..120 {
                g.tick();
            }
            assert_eq!(g.cell_of(actor), Some(id(10)));
            assert_eq!(g.world.peek(actor).unwrap().pos, [90., 0., 0.]);
            assert!(g.action_refs.get(&id(22)).is_none());
        },
    );
}

#[test]
fn portal_138_floor_pivot_non_reciprocal_resident_control_and_both_loaded() {
    // Non-reciprocal floor-pivot door with both cells loaded preserves existing fallback behavior.
    build_p138(
        P138Case {
            door_pos: Some([90., 0., 0.]),
            non_reciprocal: true,
            both_loaded: true,
            ..Default::default()
        },
        |g, id| {
            let actor = id(20);
            advance(g, 1.1);
            for _ in 0..120 {
                g.tick();
                if g.cell_of(actor) == Some(id(11)) {
                    break;
                }
            }
            assert_eq!(g.cell_of(actor), Some(id(11)));
            assert_eq!(g.action_refs.get(&id(22)), Some(&actor));
        },
    );
    // Tall-pivot resident-to-resident door (both cells loaded) also crosses using reciprocal XTEL.
    build_p138(
        P138Case { both_loaded: true, ..Default::default() },
        |g, id| {
            let actor = id(20);
            advance(g, 1.1);
            for _ in 0..120 {
                g.tick();
                if g.cell_of(actor) == Some(id(11)) {
                    break;
                }
            }
            assert_eq!(g.cell_of(actor), Some(id(11)));
            assert_eq!(g.action_refs.get(&id(22)), Some(&actor));
        },
    );
}

#[test]
fn portal_138_save_load_mid_approach_and_post_portal_single_crossing() {
    build_p138(P138Case::default(), |g, id| {
        let actor = id(20);
        advance(g, 1.1);
        // Step partway toward the floor stance and cold-restore.
        for _ in 0..15 {
            g.tick();
        }
        assert_eq!(g.cell_of(actor), Some(id(10)));
        assert!(g.world.peek(actor).unwrap().pos[0] > 0.);
        assert!(g.world.peek(actor).unwrap().pos[0] < 90.);
        t160c_cold(g);
        g.cfg.headless_packages = true;
        for _ in 0..120 {
            g.tick();
            if g.cell_of(actor) == Some(id(11)) {
                break;
            }
        }
        assert_eq!(g.cell_of(actor), Some(id(11)));
        assert!(g.extra[&actor].low_trip.is_some());
        // Cold-restore immediately after continue_from_portal and finish final leg once.
        t160c_cold(g);
        g.cfg.headless_packages = true;
        advance(g, 0.25);
        assert!(g.extra[&actor].package_goal_met);
    });
}
