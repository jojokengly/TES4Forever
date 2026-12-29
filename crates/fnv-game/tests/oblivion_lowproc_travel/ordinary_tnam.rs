use super::*;
use fnv_game::game::ActMode;

const PLAYER: FormId = FormId::PLAYER_REF;

#[derive(Default, Clone, Copy)]
struct Doors {
    prefix: bool,
    translated: bool,
    shift: u32,
    redirect: bool,
    missing: bool,
    fixed: bool,
    gate: bool,
    fallout: bool,
    no_return: bool,
    bad_pose: bool,
}

fn scene(opts: Doors, run: impl FnOnce(&mut Game<'_>, &dyn Fn(u32) -> FormId)) {
    let tes4 = !opts.fallout;
    let raw = |n| 0x3100u32 + opts.shift + n;
    let id = |n| FormId(raw(n) | (u32::from(opts.prefix) << 24));
    let mut plugins = Vec::new();
    if opts.prefix {
        plugins.push(Plugin::parse(&tes4_header(tes4, &[]), "Blank.esm".into()).unwrap());
    }
    let r = |tag, n, body: &[u8]| rec(tag, raw(n), 0, body, tes4);
    let field = |tag, n| sub(tag, &raw(n).to_le_bytes());
    let door = |n, targets: &[u32]| {
        let mut def = sub(b"FNAM", &[u8::from(opts.gate)]);
        def.extend(sub(
            b"FULL",
            if opts.translated {
                b"Passage nord\0"
            } else {
                b"North hatch\0"
            },
        ));
        for &to in targets {
            def.extend(field(b"TNAM", to));
        }
        r(b"DOOR", n, &def)
    };
    let mut bytes = tes4_header(tes4, &[]);
    bytes.extend(grup_top(
        b"DOOR",
        &[
            door(1, &[11, 12]),
            door(2, if opts.no_return { &[13] } else { &[10] }),
            door(3, &[]),
        ]
        .concat(),
        tes4,
    ));
    bytes.extend(grup_top(b"STAT", &r(b"STAT", 4, &[]), tes4));
    let placed = |n, base, marker, x: f32| {
        let mut body = field(b"NAME", base);
        if marker != 0 {
            body.extend(field(b"XRTM", marker));
        }
        let mut pose = [0; 24];
        pose[..4].copy_from_slice(&x.to_le_bytes());
        pose[4..8].copy_from_slice(&340f32.to_le_bytes());
        pose[20..].copy_from_slice(&0.5f32.to_le_bytes());
        if opts.fixed && n == 21 {
            body.extend(sub(
                b"XTEL",
                &[raw(31).to_le_bytes().as_slice(), &pose].concat(),
            ));
        }
        if opts.bad_pose && base == 4 {
            pose[..4].copy_from_slice(&f32::NAN.to_le_bytes());
        }
        body.extend(sub(b"DATA", &pose));
        r(b"REFR", n, &body)
    };
    let cell = |n, room: bool, children: Vec<u8>| {
        [
            r(b"CELL", n, &sub(b"DATA", &[u8::from(room)])),
            grup_children(raw(n), 6, &grup_children(raw(n), 8, &children, tes4), tes4),
        ]
        .concat()
    };
    let inside = |n, door, x| {
        let mut children = placed(door, 2, door + 1, 90.);
        if !opts.missing {
            children.extend(placed(door + 1, 4, 0, x));
        }
        cell(n, true, children)
    };
    bytes.extend(grup_top(
        b"CELL",
        &[inside(11, 31, 510.), inside(12, 41, 710.)].concat(),
        tes4,
    ));
    let outside = cell(
        13,
        false,
        [
            placed(21, 1, 22, 180.),
            placed(22, 4, 0, 248.),
            placed(23, 3, 0, 207.),
        ]
        .concat(),
    );
    let grid = grup_children(0, 4, &grup_children(0, 5, &outside, tes4), tes4);
    bytes.extend(grup_top(
        b"WRLD",
        &[
            r(b"WRLD", 10, &sub(b"DATA", &[4])),
            grup_children(raw(10), 1, &grid, tes4),
        ]
        .concat(),
        tes4,
    ));
    plugins.push(Plugin::parse(&bytes, "Hatches.esm".into()).unwrap());
    if opts.redirect {
        let mut patch = tes4_header(tes4, &["Hatches.esm"]);
        patch.extend(grup_top(b"DOOR", &door(1, &[12]), tes4));
        plugins.push(Plugin::parse(&patch, "Redirect.esp".into()).unwrap());
    }
    let (data, forms, refs) = build_env_from_plugins(tes4, plugins);
    let mut g = Game::new(
        &data,
        World::new(&forms, &refs, SimConfig::default()),
        GameConfig::default(),
    );
    g.cfg.headless_random_doors = true;
    g.set_actor_place(PLAYER, Some(id(13)), [155., 340., 0.], 0.)
        .unwrap();
    run(&mut g, &id)
}

fn use_door(g: &mut Game<'_>, door: FormId) -> serde_json::Value {
    g.activate(PLAYER, door, ActMode::Hand).unwrap()
}

#[test]
fn ordinary_tnam_round_trip() {
    scene(Doors::default(), |g, id| {
        let before = g.rng.get_word_pos();
        let a = use_door(g, id(21));
        assert_eq!(a["result"], "teleported", "{a}");
        let (peer, x) = if g.cell_of(PLAYER) == Some(id(11)) {
            (31, 510.)
        } else {
            assert_eq!(g.cell_of(PLAYER), Some(id(12)));
            (41, 710.)
        };
        assert_eq!(g.world.peek(PLAYER).unwrap().pos, [x, 340., 0.]);
        assert_eq!(g.rng.get_word_pos(), before + 2);
        assert_eq!(use_door(g, id(peer))["result"], "teleported");
        assert_eq!(g.cell_of(PLAYER), Some(id(13)));
        assert_eq!(g.world.peek(PLAYER).unwrap().pos, [248., 340., 0.]);
        assert_eq!(g.world.peek(PLAYER).unwrap().rot[2], 0.5);
        assert_eq!(use_door(g, id(21)), a);
        assert_eq!(g.rng.get_word_pos(), before + 2);
    });
}

fn cold(g: &mut Game<'_>) {
    let save: GameSnapshot =
        serde_json::from_slice(&serde_json::to_vec(&g.snapshot()).unwrap()).unwrap();
    let w = World::restore(g.world.forms, g.world.placed, &save.sim).unwrap();
    *g = Game::restore(g.data, w, g.cfg, &save).unwrap();
}

#[test]
fn ordinary_tnam_cold_visit_override_and_remap() {
    for prefix in [false, true] {
        scene(
            Doors {
                prefix,
                translated: prefix,
                shift: if prefix { 270 } else { 0 },
                redirect: true,
                ..Doors::default()
            },
            |g, id| {
                let gates = &mut g.oblivion_world.gates;
                gates.active_world = Some(id(10));
                gates.active_gate_ref = Some(id(61));
                gates.random_links.insert(id(61), id(62));
                gates.return_anchor = Some(fnv_game::oblivion_gates::GateReturnAnchor {
                    world: Some(id(63)),
                    cell: Some(id(64)),
                    pos: [42., 1., 3.],
                    rot_z: 0.,
                });
                let original = serde_json::to_value(&g.oblivion_world.gates).unwrap();
                let before = g.rng.get_word_pos();
                cold(g);
                assert_eq!(use_door(g, id(21))["result"], "teleported");
                assert_eq!(g.cell_of(PLAYER), Some(id(12)));
                assert_eq!(g.world.peek(PLAYER).unwrap().pos[0], 710.);
                assert_eq!(
                    serde_json::to_value(&g.oblivion_world.gates).unwrap(),
                    original
                );
                assert_eq!(g.oblivion_scripts.random_doors.len(), 1);
                cold(g);
                assert_eq!(use_door(g, id(41))["result"], "teleported");
                assert_eq!(g.cell_of(PLAYER), Some(id(13)));
                cold(g);
                assert_eq!(g.rng.get_word_pos(), before + 2);
                assert_eq!(
                    serde_json::to_value(&g.oblivion_world.gates).unwrap(),
                    original
                );
                let pair = g.oblivion_scripts.random_doors[0];
                assert_eq!((pair.exterior, pair.interior), (id(21), id(41)));
                if !prefix {
                    let mut v = serde_json::to_value(&g.oblivion_scripts.random_doors).unwrap();
                    let map = fnv_save::PluginRemap::from_names(
                        &[fnv_save::PluginEntry {
                            name: "Hatches.esm".into(),
                            size: 0,
                        }],
                        &["Blank.esm".into(), "Hatches.esm".into()],
                    );
                    fnv_save::remap_json(&mut v, &map);
                    for (name, n) in [("exterior", 21), ("interior", 41)] {
                        assert_eq!(v[0][name], FormId(id(n).0 | 0x0100_0000).to_string());
                    }
                }
                for missing in [id(21), id(41)] {
                    let mut snap = g.snapshot();
                    snap.drop_gone(|v| v == missing);
                    assert!(snap.oblivion_scripts.random_doors.is_empty());
                }
                g.oblivion_scripts.random_doors.push(pair);
                cold(g);
                assert!(g.oblivion_scripts.random_doors.is_empty());
            },
        );
    }
}

#[test]
fn ordinary_tnam_refusal_does_not_draw_or_toggle() {
    for missing in [true, false] {
        scene(
            Doors {
                missing,
                ..Doors::default()
            },
            |g, id| {
                let before = g.rng.get_word_pos();
                if !missing {
                    g.world.lock(id(21), Some(80)).unwrap();
                    assert_eq!(use_door(g, id(21))["result"], "locked");
                    g.world.unlock(id(21)).unwrap();
                    g.world.set_enabled(id(32), false).unwrap();
                    g.world.set_deleted(id(41), true).unwrap();
                }
                assert_eq!(use_door(g, id(21))["result"], "no_default");
                assert_eq!(g.cell_of(PLAYER), Some(id(13)));
                assert!(!g.world.peek(id(21)).unwrap().open);
                assert!(g.oblivion_scripts.random_doors.is_empty());
                assert_eq!(g.rng.get_word_pos(), before);
            },
        );
    }
}

#[test]
fn ordinary_tnam_fixed_gate_hinge_and_host_isolation() {
    scene(
        Doors {
            fixed: true,
            ..Doors::default()
        },
        |g, id| {
            let before = g.rng.get_word_pos();
            assert_eq!(use_door(g, id(21))["result"], "teleported");
            assert_eq!(g.world.peek(PLAYER).unwrap().pos[0], 180.);
            assert!(g.oblivion_scripts.random_doors.is_empty());
            assert_eq!(g.rng.get_word_pos(), before);
        },
    );
    scene(
        Doors {
            gate: true,
            ..Doors::default()
        },
        |g, id| {
            assert_eq!(use_door(g, id(21))["result"], "no_default");
            assert!(g.oblivion_scripts.random_doors.is_empty());
        },
    );
    for fallout in [false, true] {
        scene(
            Doors {
                fallout,
                ..Doors::default()
            },
            |g, id| {
                assert_eq!(use_door(g, id(23))["result"], "door_toggled");
                g.cfg.headless_random_doors = fallout;
                assert_eq!(use_door(g, id(21))["result"], "door_toggled");
                assert!(g.oblivion_scripts.random_doors.is_empty());
            },
        );
    }
}

#[test]
fn ordinary_tnam_stale_pair_deferred_and_bad_topology() {
    for opts in [
        Doors {
            no_return: true,
            ..Default::default()
        },
        Doors {
            bad_pose: true,
            ..Default::default()
        },
    ] {
        scene(opts, |g, id| {
            let before = g.rng.get_word_pos();
            assert_eq!(use_door(g, id(21))["result"], "no_default");
            assert_eq!(g.rng.get_word_pos(), before);
        });
    }
    scene(Doors::default(), |g, id| {
        let before = g.rng.get_word_pos();
        g.default_activation_by_hand_with(id(21), true).unwrap();
        assert_eq!(g.cell_of(PLAYER), Some(id(13)));
        assert!(g.oblivion_scripts.random_doors.is_empty());
        assert_eq!(g.rng.get_word_pos(), before);
        let cold_start = g.snapshot();
        let first = use_door(g, id(21));
        let end = g.rng.get_word_pos();
        let w = World::restore(g.world.forms, g.world.placed, &cold_start.sim).unwrap();
        *g = Game::restore(g.data, w, g.cfg, &cold_start).unwrap();
        assert_eq!(use_door(g, id(21)), first);
        assert_eq!(g.rng.get_word_pos(), end);
        let peer = g.oblivion_scripts.random_doors[0].interior;
        g.world.set_deleted(id(22), true).unwrap();
        assert_eq!(use_door(g, peer)["result"], "no_default");
        assert_eq!(g.rng.get_word_pos(), end);
        cold(g);
        assert!(g.oblivion_scripts.random_doors.is_empty());
    });
}

#[test]
fn ordinary_tnam_seeded_pool_and_unavailable_peer() {
    scene(Doors::default(), |g, id| {
        let mut seen = std::collections::BTreeSet::new();
        for seed in 0..12 {
            let mut run = Game::new(
                g.data,
                World::new(g.world.forms, g.world.placed, SimConfig::default()),
                GameConfig { seed, ..g.cfg },
            );
            run.set_actor_place(PLAYER, Some(id(13)), [155., 340., 0.], 0.)
                .unwrap();
            assert_eq!(use_door(&mut run, id(21))["result"], "teleported");
            let chosen = run.oblivion_scripts.random_doors[0].interior;
            seen.insert(chosen);
            let (other, room) = if chosen == id(31) { (41, 12) } else { (31, 11) };
            run.set_actor_place(PLAYER, Some(id(room)), [130., 340., 0.], 0.)
                .unwrap();
            let before = run.rng.get_word_pos();
            assert_eq!(use_door(&mut run, id(other))["result"], "no_default");
            assert_eq!(run.rng.get_word_pos(), before);
        }
        assert_eq!(seen.len(), 2);
    });
}
