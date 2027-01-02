use super::*;
use fnv_nav::{
    graph::DoorEdge,
    NavGraph, PathGrids, PathParams,
    Space::{Interior, World},
};

pub(super) fn edge(grid: &mut PathGrids, a: Place, b: Place, id: u32) {
    grid.connect(
        a,
        b,
        DoorEdge {
            door: id,
            to_door: id + 500,
            arrival: b.pos,
            arrival_heading: 0.,
            to: 0,
            door_at: Some(a.pos),
        },
    );
}

#[test]
fn nav4_reverse_cut() {
    let mut grid = PathGrids::default();
    let nav = NavGraph::default();
    let start = Place {
        space: World(1),
        pos: [0.; 3],
    };
    let goal = Place {
        space: Interior(20),
        pos: [0.; 3],
    };
    for i in 2..12 {
        edge(
            &mut grid,
            Place {
                space: World(i - 1),
                ..start
            },
            Place {
                space: World(i),
                ..start
            },
            i,
        );
    }
    edge(&mut grid, start, goal, 99);
    let params = PathParams {
        opens_doors: true,
        refused_doors: vec![99],
        ..default()
    };
    let raw = crate::navmesh::find_portal_chain_with_stats(&grid, &nav, start, goal, &params);
    assert!(raw.0.is_none());
    assert_eq!(raw.1, 8);
    assert!(matches!(
        select(&mut default(), &grid, &nav, start, goal, &params, None),
        Err(RouteFailure::Blocked {
            reason: "portal policy cut",
            ..
        })
    ));
    assert!(matches!(
        select(
            &mut default(),
            &PathGrids::default(),
            &nav,
            start,
            goal,
            &params,
            None
        ),
        Err(RouteFailure::NoTransition { .. })
    ));
}

#[test]
fn nav4_parallel_arrivals() {
    for (base, origin) in [(100, 0.), (801, 8000.)] {
        let start = Place {
            space: World(base),
            pos: [origin, 0., 0.],
        };
        let mid = Place {
            space: World(base + 1),
            pos: [-origin, 0., 0.],
        };
        let goal = Place {
            space: World(base + 2),
            pos: [origin, 0., 0.],
        };
        let mut grid = PathGrids::default();
        edge(
            &mut grid,
            start,
            Place {
                pos: [-origin, 0., 900.],
                ..mid
            },
            base + 5,
        );
        edge(
            &mut grid,
            Place {
                pos: [origin + 80., 0., 0.],
                ..start
            },
            mid,
            base + 6,
        );
        edge(&mut grid, mid, goal, base + 7);
        let params = PathParams {
            opens_doors: true,
            ..default()
        };
        let nav = NavGraph::default();
        let chain = crate::navmesh::find_portal_chain_with_stats(&grid, &nav, start, goal, &params)
            .0
            .unwrap();
        assert_eq!(chain[0].1.door, base + 5);
        let mut planner = regional::Regional::default();
        let selected = select(&mut planner, &grid, &nav, start, goal, &params, None).unwrap();
        assert_eq!(selected.len(), 2);
        assert_eq!(selected[0].door.door, base + 6);
        let mut locked = nav;
        locked.door_locks.insert(
            base + 6,
            fnv_nav::graph::DoorLock {
                level: 100,
                key: Some(base + 19),
            },
        );
        assert_eq!(
            select(&mut planner, &grid, &locked, start, goal, &params, None).unwrap()[0]
                .door
                .door,
            base + 5
        );
        let mut keyed = params.clone();
        keyed.keys.push(base + 19);
        assert_eq!(
            select(&mut planner, &grid, &locked, start, goal, &keyed, None).unwrap()[0]
                .door
                .door,
            base + 6
        );
        keyed.refused_doors.push(base + 7);
        assert!(select(&mut planner, &grid, &locked, start, goal, &keyed, None).is_err());
    }
}

#[test]
fn nav4_installed_city_replay() {
    let Ok(root) = std::env::var("NVF_OBLIVION_DATA") else {
        return;
    };
    let data = crate::test_fixtures::data_dir(&root);
    let schema = fnv_esm::Schema::load_dir(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../schemas/oblivion"
    ))
    .unwrap();
    let files = [fnv_esm::Plugin::open(&data.join("Oblivion.esm")).unwrap()];
    let lo = fnv_esm::LoadOrder::new(&files).unwrap();
    let index = fnv_world::WorldIndex::build(&lo, &schema);
    let mut nav = NavGraph::default();
    let grid = PathGrids::load(&lo, &schema, &index, &mut nav);
    let sc = nvf_play::script::ScriptState::over_plugins(&files);
    let game = &sc.rt.as_ref().unwrap().game;
    let mut cuts = 0;
    for (world, pos, space, to) in [
        (
            115481,
            [66239.26, -31943.377, 623.1055],
            Interior(41660),
            [292.23148, -273.30063, 0.],
        ),
        (
            115480,
            [23728.71, 151057.28, 26646.752],
            Interior(221125),
            [-1508.8085, -1371.2561, -572.95734],
        ),
        (
            115483,
            [96671.72, -139470.17, 83.50001],
            Interior(197940),
            [-138.144, -60.7752, 301.1397],
        ),
        (
            60,
            [47110.21, 83000.86, 296.10333],
            World(180490),
            [18677.04, 63427.95, 3332.4014],
        ),
        (
            180490,
            [18677.04, 63427.95, 3332.4014],
            World(60),
            [47110.21, 83000.86, 296.10333],
        ),
        (
            180488,
            [33597.09, 72011.31, 3330.8408],
            Interior(180592),
            [0.; 3],
        ),
        (
            180491,
            [23936.328, 71615., 3328.7],
            Interior(180672),
            [436.54282, -304.94244, -204.44992],
        ),
        (115485, [0.; 3], World(60), [0.; 3]),
    ] {
        let pos = if pos == [0.; 3] {
            grid.enabled_points()
                .find(|q| q.space == World(world))
                .unwrap()
                .pos
        } else {
            pos
        };
        let from = Place {
            space: World(world),
            pos,
        };
        let goal = Place { space, pos: to };
        let mut params = PathParams {
            opens_doors: true,
            max_expanded: 5000,
            ..default()
        };
        exclude_unusable_oblivion_doors(&grid, &nav, game, from, goal, &[], &mut params);
        let (chain, count) =
            crate::navmesh::find_portal_chain_with_stats(&grid, &nav, from, goal, &params);
        let raw = route(&grid, from, goal, &params, &nav);
        eprintln!(
            "city {world} -> {space:?} expanded {count} doors {:?} approach {:?}",
            chain
                .as_ref()
                .map(|c| c.iter().map(|e| e.1.door).collect::<Vec<_>>()),
            raw.as_ref().map(|p| p.expanded)
        );
        let data = crate::navmesh::terrain::Reader {
            water: None,
            lo: &lo,
            schema: &schema,
            index: &index,
        };
        let mut live = PathParams {
            max_expanded: 5000,
            ..default()
        };
        let mut planner = regional::Regional::default();
        planner.secondary =
            player_portal_policy(&grid, &nav, game, &game.world, from, goal, &mut live, false);
        let result = select(&mut planner, &grid, &nav, from, goal, &live, Some(&data));
        eprintln!(
            "regional {world} {space:?} {:?}",
            result
                .as_ref()
                .map(|steps| steps.iter().map(|s| s.door.door).collect::<Vec<_>>())
        );
        if let Some(steps) = chain {
            let selected = result.unwrap();
            assert!(!steps.is_empty());
            assert_eq!(selected.first().unwrap().from_space, from.space);
            assert_eq!(selected.last().unwrap().to_space, space);
            for s in selected {
                assert!(grid
                    .outgoing(s.from_space, &params, &nav)
                    .any(|(dest, d)| dest == s.to_space && d.door == s.door.door));
                assert!(!crate::navmesh::portal_locked(&nav, &params, s.door));
            }
        } else {
            assert_eq!(count, 8);
            assert!(matches!(
                result,
                Err(RouteFailure::Blocked {
                    reason: "locked portal chain",
                    ..
                })
            ));
            cuts += 1;
        }
    }
    assert_eq!(cuts, 3);
    // Earlier same-world 21-expansion errors are not missing portal chains.
    let from = Place {
        space: World(60),
        pos: [36242.9, 50292.242, 3172.7],
    };
    for pos in [
        [42999.32, 10811.019, 4296.],
        [43300.004, 9972.141, 4717.9756],
    ] {
        let (chain, n) = crate::navmesh::find_portal_chain_with_stats(
            &grid,
            &nav,
            from,
            Place { pos, ..from },
            &default(),
        );
        assert_eq!(n, 0);
        assert!(chain.unwrap().is_empty());
    }
}

fn select(
    planner: &mut regional::Regional,
    grid: &PathGrids,
    nav: &NavGraph,
    start: Place,
    goal: Place,
    params: &PathParams,
    data: Option<&crate::navmesh::terrain::Reader<'_>>,
) -> Result<Vec<PlannedPortalStep>, RouteFailure> {
    for tick in 0..1800 {
        let res = planner.select(grid, nav, start, goal, params, data, default(), 0);
        if !matches!(res, Err(RouteFailure::Pending(_))) {
            eprintln!("regional complete at tick {tick}");
            return res;
        }
    }
    panic!("regional request never resolved")
}

#[test]
fn nav4_plugin_redirect_lock_restore_and_absent_peer() {
    let schema = fnv_esm::Schema::load_dir(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../schemas/oblivion"
    ))
    .unwrap();
    for (base, title) in [(16000u32, "Atelier"), (32000, "Durchgang")] {
        let source = base + 10;
        let worlds = [base + 1, base + 2, base + 3];
        let file = |patch: bool, absent: bool| {
            let mut bytes = if patch {
                header(true, &["Doors.esm"])
            } else {
                header(true, &[])
            };
            if !patch {
                bytes.extend(grup_top(
                    b"DOOR",
                    &rec(
                        b"DOOR",
                        base,
                        &sub(b"FULL", format!("{title}\0").as_bytes()),
                        true,
                    ),
                    true,
                ));
            }
            let mut all = vec![];
            for (n, world) in worlds.into_iter().enumerate() {
                if patch && n != 0 || absent && n == 1 {
                    continue;
                }
                let cell = world + 20;
                let pos = [128f32, 128., 0., 0., 0., 0.]
                    .into_iter()
                    .flat_map(f32::to_le_bytes)
                    .collect::<Vec<_>>();
                let mut body = [sub(b"NAME", &base.to_le_bytes()), sub(b"DATA", &pos)].concat();
                if n == 0 {
                    let peer = source + if patch { 2 } else { 1 };
                    body.extend(sub(b"XTEL", &[peer.to_le_bytes().to_vec(), pos].concat()));
                    if patch {
                        body.extend(sub(b"XLOC", &[100, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]));
                    }
                }
                let refs = rec(b"REFR", source + n as u32, &body, true);
                let cell_data = [
                    rec(
                        b"CELL",
                        cell,
                        &[sub(b"DATA", &[0]), sub(b"XCLC", &[0; 8])].concat(),
                        true,
                    ),
                    group(cell, 6, &group(cell, 8, &refs, true), true),
                ]
                .concat();
                all.extend(rec(
                    b"WRLD",
                    world,
                    &sub(b"FULL", format!("{title}\0").as_bytes()),
                    true,
                ));
                all.extend(group(world, 1, &cell_data, true));
            }
            bytes.extend(grup_top(b"WRLD", &all, true));
            fnv_esm::Plugin::parse(
                &bytes,
                if patch { "Redirect.esp" } else { "Doors.esm" }.into(),
            )
            .unwrap()
        };
        for (patch, absent) in [(false, false), (true, false), (false, true)] {
            let mut files = vec![file(false, absent)];
            if patch {
                files.push(file(true, false));
            }
            let lo = fnv_esm::LoadOrder::new(&files).unwrap();
            let index = fnv_world::WorldIndex::build(&lo, &schema);
            let mut nav = NavGraph::default();
            let grid = PathGrids::load(&lo, &schema, &index, &mut nav);
            let topology = grid.portal_topology();
            assert_eq!(topology.arcs.len(), usize::from(!absent));
            if absent {
                continue;
            }
            let mut sc = ScriptState::over_plugins(&files);
            let game = &mut sc.rt.as_mut().unwrap().game;
            let player = FormId::PLAYER_REF;
            let start = Place {
                space: World(worlds[0]),
                pos: [128., 96., 0.],
            };
            let dest = Place {
                space: World(worlds[if patch { 2 } else { 1 }]),
                pos: [128., 128., 0.],
            };
            game.set_actor_place(player, Some(FormId(worlds[0] + 20)), start.pos, 0.)
                .unwrap();
            let mut params = PathParams::default();
            exclude_unusable_oblivion_doors(&grid, &nav, game, start, dest, &[], &mut params);
            // Rev 2 may approach only the live source, never the peer.
            let physical = nvf_play::phys::PhysState::default();
            let request = crate::pilot::rev2::Objective {
                here:start, goal:dest, target:None, trigger:None, grid:Some(&grid),
                graph:Some(&nav), follower:None, queued:None, refused:&[],
            };
            let boundary = request.resolve(game, &physical, &default());
            if patch {
                // The winning override installs a key-only lock.
                assert!(requires_missing_key(game, source));
                assert_eq!(boundary.unwrap_err(), "no permitted transition");
            } else {
                let boundary = boundary.unwrap();
                assert_eq!(boundary.at.space, start.space);
                assert_eq!(boundary.target, Some(FormId(source)));
                assert!(boundary.door);
            }
            let denied = [(source, String::from("activation refused"))];
            let refused = crate::pilot::rev2::Objective { refused:&denied, ..request };
            assert!(refused.resolve(game,&physical,&default()).is_err());
            let result = select(&mut default(), &grid, &nav, start, dest, &params, None);
            assert_eq!(topology.arcs[0].destination, dest.space);
            assert_eq!(result.is_err(), patch);
            let reply = game
                .activate(player, FormId(source), fnv_game::game::ActMode::Hand)
                .unwrap();
            assert_eq!(reply["result"], if patch { "locked" } else { "teleported" });
            use fnv_game::snapshot_serde::{snapshot_from_slice, snapshot_to_vec};
            let snap = snapshot_from_slice(&snapshot_to_vec(&game.snapshot()).unwrap()).unwrap();
            let world =
                fnv_sim::World::restore(game.world.forms, game.world.placed, &snap.sim).unwrap();
            let restored = Game::restore(game.data, world, game.cfg.clone(), &snap).unwrap();
            assert_eq!(
                restored.cell_of(player),
                Some(FormId(if patch { worlds[0] } else { worlds[1] } + 20))
            );
        }
    }
}

#[test]
fn nav4_bounded_work_and_fifth_exit() {
    let from = Place {
        space: World(11),
        pos: [0.; 3],
    };
    let goal = Place {
        space: World(12),
        pos: [0.; 3],
    };
    let nav = NavGraph::default();
    let p = PathParams::default();
    let mut g = PathGrids::default();
    for i in 1..=5 {
        edge(
            &mut g,
            Place {
                pos: [i as f32 * 100., 0., 0.],
                ..from
            },
            goal,
            i,
        );
    }
    let mut r = regional::Regional::default();
    for i in 1..=5 {
        let route = select(&mut r, &g, &nav, from, goal, &p, None).unwrap();
        assert_eq!(route[0].door.door, i);
        if i < 5 {
            assert!(r.reject(i, &g));
        }
    }
    // Rebuilding the index ends the lifetime of a failed approach.
    edge(&mut g, from, goal, 8);
    assert_eq!(
        select(&mut r, &g, &nav, from, goal, &p, None).unwrap()[0]
            .door
            .door,
        8
    );
    for i in 1000..18000 {
        edge(&mut g, from, goal, i);
    }
    let first = r.select(&g, &nav, from, goal, &p, None, default(), 1);
    assert!(matches!(first, Err(RouteFailure::Pending(_))));
    assert!(matches!(
        select(&mut r, &g, &nav, from, goal, &p, None),
        Err(RouteFailure::SearchLimited { budget: 16384, .. })
    ));
}

#[test]
fn nav4_cheaper_unlocked_pad_beats_near_lock() {
    let from = Place {
        space: World(11),
        pos: [0.; 3],
    };
    let mid = Place {
        space: World(12),
        pos: [0.; 3],
    };
    let goal = Place {
        space: World(13),
        pos: [0.; 3],
    };
    let mut g = PathGrids::default();
    let mut nav = NavGraph::default();
    edge(
        &mut g,
        from,
        Place {
            pos: [3400., 0., 0.],
            ..goal
        },
        1,
    );
    edge(
        &mut g,
        Place {
            pos: [100., 0., 0.],
            ..from
        },
        mid,
        2,
    );
    edge(&mut g, mid, goal, 3);
    edge(&mut g, from, goal, 4);
    nav.door_locks.insert(
        504,
        fnv_nav::graph::DoorLock {
            level: 80,
            key: None,
        },
    );
    let mut p = PathParams {
        open_locked: true,
        ..default()
    };
    let mut r = regional::Regional::default();
    assert_eq!(
        select(&mut r, &g, &nav, from, goal, &p, None).unwrap()[0]
            .door
            .door,
        2
    );
    p.owned_doors.push(4);
    assert_eq!(
        select(&mut r, &g, &nav, from, goal, &p, None).unwrap()[0]
            .door
            .door,
        4
    );
    nav.disabled_doors.insert(4);
    assert_eq!(
        select(&mut r, &g, &nav, from, goal, &p, None).unwrap()[0]
            .door
            .door,
        2
    );
}

#[test]
fn nav4_winning_land_reprices_first_exit() {
    let schema = fnv_esm::Schema::load_dir(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../schemas/oblivion"
    ))
    .unwrap();
    let mut planner = regional::Regional::default();
    let world = 9200;
    let start = Place {
        space: World(world),
        pos: [-3584., 512., 16.],
    };
    let goal = Place {
        space: Interior(99),
        pos: [0.; 3],
    };
    for patch in [false, true, false] {
        let mut files = vec![super::nav3_tests::plugin(world, "Atelier", false, 1)];
        if patch {
            files.push(super::nav3_tests::plugin(world, "Terrasse", true, 1));
        }
        let lo = fnv_esm::LoadOrder::new(&files).unwrap();
        let index = fnv_world::WorldIndex::build(&lo, &schema);
        let reader = crate::navmesh::terrain::Reader {
            water: None,
            lo: &lo,
            schema: &schema,
            index: &index,
        };
        let mut grid = PathGrids::default();
        edge(
            &mut grid,
            Place {
                pos: [0., 512., 16.],
                ..start
            },
            goal,
            91,
        );
        edge(
            &mut grid,
            start,
            Place {
                pos: [3712., 0., 0.],
                ..goal
            },
            92,
        );
        let out = select(
            &mut planner,
            &grid,
            &NavGraph::default(),
            start,
            goal,
            &default(),
            Some(&reader),
        )
        .unwrap();
        assert_eq!(out[0].door.door, if patch { 92 } else { 91 });
    }
}

#[test]
fn nav4_pending_and_limited_do_not_refuse_an_exit() {
    let from = Place {
        space: World(42),
        pos: [0.; 3],
    };
    let goal = Place {
        space: Interior(50),
        pos: [0.; 3],
    };
    // Two distinct connected anchors force the strict search to spend
    // an expansion. A gridless space could snap both ends to one door.
    use fnv_world::pathgrid::{PathGrid, PathGridPoint};
    let points = [0., 900., 1800.]
        .into_iter()
        .map(|x| PathGridPoint {
            pos: [x, 0., 0.],
            connection_count: 1,
            auto_generated: false,
            enabled: true,
        })
        .collect();
    let mut grid = PathGrids::assemble(
        std::collections::BTreeMap::from([(
            71,
            PathGrid {
                cell: 71,
                form_id: 72,
                points,
                adjacency: vec![vec![1], vec![2], vec![1]],
                inter_cell: vec![],
                ref_links: vec![],
            },
        )]),
        |_| Some(from.space),
    );
    edge(
        &mut grid,
        Place {
            pos: [1800., 0., 0.],
            ..from
        },
        goal,
        743,
    );
    let nav = NavGraph::default();
    let p = PathParams {
        max_expanded: 0,
        ..default()
    };
    let mut queue = PlannedPortalQueue::default();
    queue.regional = true;
    queue.remaining = select(&mut default(), &grid, &nav, from, goal, &p, None)
        .unwrap()
        .into();
    let mut failed = None;
    let mut phys = scene();
    let result = route_for_mode_with_portal_queue(
        &mut queue,
        crate::nav::OblivionNavMode::Hybrid,
        &grid,
        from,
        goal,
        &p,
        &nav,
        &mut phys,
        Some(&mut crate::navmesh::OblivionRuntimeNavCache::default()),
        &[],
        &mut failed,
    );
    assert!(
        matches!(
            result,
            Err(RouteFailure::NoValidApproach { .. } | RouteFailure::SearchLimited { .. })
        ),
        "{result:?}"
    );
    assert_eq!(failed, None);
    assert_eq!(queue.next_step().unwrap().door.door, 743);
}

#[test]
fn t07_script_may_unlock_on_activate_positive_negative_override_and_fnv() {
    use fnv_script::{
        compile::{compile, Env, FormInfo},
        unit::RefSlot,
        FunctionTable, VarDecl,
    };
    use std::path::Path;

    let table = FunctionTable::load(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/script/functions.json"),
    )
    .expect("functions.json");

    struct ScriptEnv {
        key: u32,
        marker: u32,
    }
    impl Env for ScriptEnv {
        fn form(&self, name: &str) -> Option<FormInfo> {
            match name.to_ascii_lowercase().as_str() {
                "player" => Some(FormInfo {
                    form: FormId::PLAYER_REF.0,
                    sig: *b"ACHR",
                }),
                "gatekey" => Some(FormInfo {
                    form: self.key,
                    sig: *b"KEYM",
                }),
                "exitmarker" => Some(FormInfo {
                    form: self.marker,
                    sig: *b"REFR",
                }),
                _ => None,
            }
        }
        fn info(&self, id: u32) -> Option<FormInfo> {
            if id == FormId::PLAYER_REF.0 {
                Some(FormInfo {
                    form: id,
                    sig: *b"ACHR",
                })
            } else if id == self.key {
                Some(FormInfo {
                    form: id,
                    sig: *b"KEYM",
                })
            } else if id == self.marker {
                Some(FormInfo {
                    form: id,
                    sig: *b"REFR",
                })
            } else {
                None
            }
        }
        fn editor_id(&self, id: u32) -> Option<String> {
            if id == FormId::PLAYER_REF.0 {
                Some("Player".into())
            } else if id == self.key {
                Some("GateKey".into())
            } else if id == self.marker {
                Some("ExitMarker".into())
            } else {
                None
            }
        }
        fn local_form(&self, _: u32) -> Option<u32> {
            None
        }
        fn script_vars(&self, _: u32) -> Option<Vec<VarDecl>> {
            None
        }
    }

    let build_scpt = |fid: u32, edid: &str, src: &str, env: &ScriptEnv, tes4: bool| {
        let compiled = compile(src, &table, env, None);
        assert!(
            compiled.errors().next().is_none(),
            "compile {edid}: {:?}",
            compiled.diags
        );
        let mut schr = [0u8; 20];
        schr[4..8].copy_from_slice(&(compiled.refs.len() as u32).to_le_bytes());
        schr[8..12].copy_from_slice(&(compiled.bytes.len() as u32).to_le_bytes());
        schr[12..16].copy_from_slice(&(compiled.variables.len() as u32).to_le_bytes());
        if !tes4 {
            schr[18] = 1;
        }
        let mut body = sub(b"EDID", format!("{edid}\0").as_bytes());
        body.extend(sub(b"SCHR", &schr));
        body.extend(sub(b"SCDA", &compiled.bytes));
        body.extend(sub(b"SCTX", src.as_bytes()));
        for r in &compiled.refs {
            if let RefSlot::Form(f) | RefSlot::Unmapped(f) = *r {
                body.extend(sub(b"SCRO", &f.to_le_bytes()));
            }
        }
        rec(b"SCPT", fid, &body, tes4)
    };

    for (base, label) in [(0x5100u32, "Passage"), (0x8200u32, "Portail")] {
        let key_id = base + 1;
        let marker_base = base + 2;
        let marker_ref = base + 3;
        let scpt_unlock = base + 4;
        let scpt_moveto = base + 5;
        let scpt_keyed = base + 6;
        let scpt_gamemode = base + 7;
        let scpt_plain = base + 8;
        let door_base_unlock = base + 10;
        let door_base_moveto = base + 11;
        let door_base_keyed = base + 12;
        let door_base_sealed = base + 13;
        let door_base_gamemode = base + 14;
        let door_base_plain = base + 15;
        let acti_base_unlock = base + 16;
        let door_ref_unlock = base + 20;
        let door_ref_moveto = base + 21;
        let door_ref_keyed = base + 22;
        let door_ref_sealed = base + 23;
        let door_ref_gamemode = base + 24;
        let door_ref_plain = base + 25;
        let acti_ref_unlock = base + 26;
        let peer_ref = base + 27;
        let cell_a = base + 30;
        let cell_b = base + 31;

        let env = ScriptEnv {
            key: key_id,
            marker: marker_ref,
        };

        let make_plugin = |tes4: bool| {
            let mut bytes = header(tes4, &[]);
            bytes.extend(grup_top(
                b"NPC_",
                &rec(b"NPC_", FormId::PLAYER_BASE.0, &sub(b"EDID", b"Walker\0"), tes4),
                tes4,
            ));
            bytes.extend(grup_top(
                b"KEYM",
                &rec(b"KEYM", key_id, &sub(b"EDID", b"GateKey\0"), tes4),
                tes4,
            ));
            bytes.extend(grup_top(
                b"STAT",
                &rec(b"STAT", marker_base, &sub(b"EDID", b"ExitMarkBase\0"), tes4),
                tes4,
            ));
            let mut scpts = Vec::new();
            scpts.extend(build_scpt(
                scpt_unlock,
                &format!("{label}UnlockScr"),
                &format!("scn {label}UnlockScr\nBegin OnActivate\nUnlock\nActivate\nEnd\n"),
                &env,
                tes4,
            ));
            scpts.extend(build_scpt(
                scpt_moveto,
                &format!("{label}MoveScr"),
                &format!("scn {label}MoveScr\nBegin OnActivate\nplayer.MoveTo ExitMarker\nEnd\n"),
                &env,
                tes4,
            ));
            scpts.extend(build_scpt(
                scpt_keyed,
                &format!("{label}KeyedScr"),
                &format!(
                    "scn {label}KeyedScr\nBegin OnActivate\nif player.GetItemCount GateKey > 0\nUnlock\nActivate\nendif\nEnd\n"
                ),
                &env,
                tes4,
            ));
            scpts.extend(build_scpt(
                scpt_gamemode,
                &format!("{label}ModeScr"),
                &format!("scn {label}ModeScr\nBegin GameMode\nUnlock\nEnd\n"),
                &env,
                tes4,
            ));
            scpts.extend(build_scpt(
                scpt_plain,
                &format!("{label}PlainScr"),
                &format!("scn {label}PlainScr\nBegin OnActivate\nActivate\nEnd\n"),
                &env,
                tes4,
            ));
            bytes.extend(grup_top(b"SCPT", &scpts, tes4));

            let mut doors = Vec::new();
            for (did, scpt) in [
                (door_base_unlock, Some(scpt_unlock)),
                (door_base_moveto, Some(scpt_moveto)),
                (door_base_keyed, Some(scpt_keyed)),
                (door_base_sealed, None),
                (door_base_gamemode, Some(scpt_gamemode)),
                (door_base_plain, Some(scpt_plain)),
            ] {
                let mut body = sub(b"EDID", format!("{label}Door{did}\0").as_bytes());
                if let Some(s) = scpt {
                    body.extend(sub(b"SCRI", &s.to_le_bytes()));
                }
                doors.extend(rec(b"DOOR", did, &body, tes4));
            }
            bytes.extend(grup_top(b"DOOR", &doors, tes4));

            let mut acti_body = sub(b"EDID", format!("{label}Acti\0").as_bytes());
            acti_body.extend(sub(b"SCRI", &scpt_unlock.to_le_bytes()));
            bytes.extend(grup_top(b"ACTI", &rec(b"ACTI", acti_base_unlock, &acti_body, tes4), tes4));

            let pos = [128f32, 128., 0., 0., 0., 0.]
                .into_iter()
                .flat_map(f32::to_le_bytes)
                .collect::<Vec<_>>();
            let mut lock_keyed = vec![0u8; if tes4 { 12 } else { 20 }];
            lock_keyed[0] = 100;
            lock_keyed[4..8].copy_from_slice(&key_id.to_le_bytes());
            let mut lock_unkeyed = vec![0u8; if tes4 { 12 } else { 20 }];
            lock_unkeyed[0] = 100;

            let mut refs_a = Vec::new();
            refs_a.extend(rec(
                b"REFR",
                marker_ref,
                &[sub(b"EDID", b"ExitMarker\0"), sub(b"NAME", &marker_base.to_le_bytes()), sub(b"DATA", &pos)].concat(),
                tes4,
            ));
            for (rid, dbase, xloc, xtel) in [
                (door_ref_unlock, door_base_unlock, Some(lock_keyed.as_slice()), true),
                (door_ref_moveto, door_base_moveto, Some(lock_keyed.as_slice()), true),
                (door_ref_keyed, door_base_keyed, Some(lock_keyed.as_slice()), true),
                (door_ref_sealed, door_base_sealed, Some(lock_unkeyed.as_slice()), true),
                (door_ref_gamemode, door_base_gamemode, Some(lock_keyed.as_slice()), true),
                (door_ref_plain, door_base_plain, Some(lock_keyed.as_slice()), true),
                (acti_ref_unlock, acti_base_unlock, None, false),
            ] {
                let mut body = [sub(b"NAME", &dbase.to_le_bytes()), sub(b"DATA", &pos)].concat();
                if xtel {
                    body.extend(sub(b"XTEL", &[peer_ref.to_le_bytes().to_vec(), pos.clone()].concat()));
                }
                if let Some(lock) = xloc {
                    body.extend(sub(b"XLOC", lock));
                }
                refs_a.extend(rec(b"REFR", rid, &body, tes4));
            }
            let refs_b = rec(
                b"REFR",
                peer_ref,
                &[sub(b"NAME", &door_base_sealed.to_le_bytes()), sub(b"DATA", &pos)].concat(),
                tes4,
            );
            let mut cells = Vec::new();
            cells.extend(rec(b"CELL", cell_a, &sub(b"DATA", &[1]), tes4));
            cells.extend(group(cell_a, 6, &group(cell_a, 8, &refs_a, tes4), tes4));
            cells.extend(rec(b"CELL", cell_b, &sub(b"DATA", &[1]), tes4));
            cells.extend(group(cell_b, 6, &group(cell_b, 8, &refs_b, tes4), tes4));
            bytes.extend(grup_top(b"CELL", &cells, tes4));
            fnv_esm::Plugin::parse(&bytes, "Gates.esm".into()).unwrap()
        };

        // 1. TES4 positive & negative controls.
        let base_plugin = make_plugin(true);
        let mut sc = ScriptState::over_plugins(&[base_plugin]);
        let game = &mut sc.rt.as_mut().unwrap().game;
        assert!(regional::script_may_unlock_on_activate(game, &game.world, FormId(door_ref_unlock)));
        assert!(regional::script_may_unlock_on_activate(game, &game.world, FormId(door_ref_moveto)));
        assert!(!regional::script_may_unlock_on_activate(game, &game.world, FormId(door_ref_keyed)));
        assert!(!regional::script_may_unlock_on_activate(game, &game.world, FormId(door_ref_sealed)));
        assert!(!regional::script_may_unlock_on_activate(game, &game.world, FormId(door_ref_gamemode)));
        assert!(!regional::script_may_unlock_on_activate(game, &game.world, FormId(door_ref_plain)));
        assert!(!regional::script_may_unlock_on_activate(game, &game.world, FormId(acti_ref_unlock)));
        assert!(!regional::script_may_unlock_on_activate(game, &game.world, FormId(base + 999)));

        // Adding the key satisfies the GetItemCount KEYM check on the keyed script.
        game.world.add_item(FormId::PLAYER_REF, FormId(key_id), 1).unwrap();
        assert!(regional::script_may_unlock_on_activate(game, &game.world, FormId(door_ref_keyed)));

        // Cluster 7C negative control: an unkeyed XLOC=100 door without an OnActivate unlock
        // script remains blocked by regional portal selection ("portal policy cut").
        let mut sealed_grid = PathGrids::default();
        let mut sealed_nav = NavGraph::default();
        let from_cell = Place { space: Interior(cell_a), pos: [128., 128., 0.] };
        let to_cell = Place { space: Interior(cell_b), pos: [128., 128., 0.] };
        edge(&mut sealed_grid, from_cell, to_cell, door_ref_sealed);
        sealed_nav.door_locks.insert(
            door_ref_sealed,
            fnv_nav::graph::DoorLock { level: 100, key: None },
        );
        let mut sealed_params = PathParams { opens_doors: true, ..default() };
        exclude_unusable_oblivion_doors(
            &sealed_grid,
            &sealed_nav,
            game,
            from_cell,
            to_cell,
            &[],
            &mut sealed_params,
        );
        assert!(sealed_params.refused_doors.contains(&door_ref_sealed));
        assert!(matches!(
            select(&mut default(), &sealed_grid, &sealed_nav, from_cell, to_cell, &sealed_params, None),
            Err(RouteFailure::Blocked { reason: "portal policy cut", .. })
        ));

        // 2. Winning override plugin flips script attachment on both doors.
        let mut patch_bytes = header(true, &["Gates.esm"]);
        let mut patch_doors = rec(
            b"DOOR",
            door_base_unlock,
            &sub(b"EDID", format!("{label}Door{door_base_unlock}\0").as_bytes()),
            true,
        );
        let mut sealed_patched = sub(b"EDID", format!("{label}Door{door_base_sealed}\0").as_bytes());
        sealed_patched.extend(sub(b"SCRI", &scpt_unlock.to_le_bytes()));
        patch_doors.extend(rec(b"DOOR", door_base_sealed, &sealed_patched, true));
        patch_bytes.extend(grup_top(b"DOOR", &patch_doors, true));
        let patch_plugin = fnv_esm::Plugin::parse(&patch_bytes, "Override.esp".into()).unwrap();
        let sc_override = ScriptState::over_plugins(&[make_plugin(true), patch_plugin]);
        let g_ov = &sc_override.rt.as_ref().unwrap().game;
        assert!(!regional::script_may_unlock_on_activate(g_ov, &g_ov.world, FormId(door_ref_unlock)));
        assert!(regional::script_may_unlock_on_activate(g_ov, &g_ov.world, FormId(door_ref_sealed)));

        // 3. Sibling-game isolation (FNV, tes4 = false): strictly false even with enabled Unlock script.
        let fnv_sc = ScriptState::over_plugins(&[make_plugin(false)]);
        let fnv_game = &fnv_sc.rt.as_ref().unwrap().game;
        assert!(!fnv_game.is_oblivion());
        assert!(!regional::script_may_unlock_on_activate(
            fnv_game,
            &fnv_game.world,
            FormId(door_ref_unlock)
        ));
    }
}

#[test]
fn t07_routing_departure_from_refused_door_admitted_while_crossing_blocked() {
    let mut phys = scene();
    let door_a = 4101u32;
    let door_b = 4102u32;
    assert!(phys.world.add_static_box(1, [0., 0., -8.], [400., 400., 8.]));
    // Player capsule (radius 22) stands at [0, 0, 3]; door A's +X face sits at x = -21,
    // creating 1u of initial grazing contact at t = 0.
    assert!(phys.world.add_static_box(door_a, [-27., 0., 60.], [6., 40., 60.]));
    phys.world.update_queries();

    let make_path = |pts: Vec<[f32; 3]>| fnv_nav::Path {
        length: pts.windows(2).map(|w| distance(w[0], w[1])).sum(),
        legs: vec![fnv_nav::Leg {
            space: World(7),
            points: pts,
            corridor: vec![],
            door: None,
            door_stops: vec![],
            hops: vec![],
        }],
        expanded: 1,
        start_snap: 0.,
        goal_snap: 0.,
    };
    let params = PathParams {
        refused_doors: vec![door_a, door_b],
        ..default()
    };

    // Straight departure away from refused door A: strict crosses_refusal hits t=0 graze,
    // while crosses_refusal_departing and routing::admitted allow clean separation.
    let depart_straight = vec![[0., 0., 3.], [120., 0., 3.]];
    assert!(crosses_refusal(&mut phys, &depart_straight, &[door_a]));
    assert!(!routing::crosses_refusal_departing(&mut phys, &depart_straight, &[door_a]));
    assert!(routing::admitted(&mut phys, &make_path(depart_straight), &params));

    // Oblique 45-degree departure away from door A is also admitted.
    let depart_oblique = vec![[0., 0., 3.], [90., 90., 3.]];
    assert!(!routing::crosses_refusal_departing(&mut phys, &depart_oblique, &[door_a]));

    // Negative controls: crossing INTO door A, scraping parallel along door A, or approaching
    // door A from clear ground must remain strictly blocked.
    let into_door = vec![[0., 0., 3.], [-120., 0., 3.]];
    assert!(routing::crosses_refusal_departing(&mut phys, &into_door, &[door_a]));
    assert!(!routing::admitted(&mut phys, &make_path(into_door), &params));

    let scrape_parallel = vec![[0., 0., 3.], [0., 100., 3.]];
    assert!(routing::crosses_refusal_departing(&mut phys, &scrape_parallel, &[door_a]));
    assert!(!routing::admitted(&mut phys, &make_path(scrape_parallel), &params));

    let approach_from_clear = vec![[40., 0., 3.], [-100., 0., 3.]];
    assert!(routing::crosses_refusal_departing(&mut phys, &approach_from_clear, &[door_a]));

    // Negative controls with a second refused door B ahead on segment 0 or segment 1.
    assert!(phys.world.add_static_box(door_b, [80., 0., 60.], [6., 40., 60.]));
    phys.world.update_queries();
    let into_second_same_seg = vec![[0., 0., 3.], [120., 0., 3.]];
    assert!(routing::crosses_refusal_departing(&mut phys, &into_second_same_seg, &[door_a, door_b]));

    let into_second_next_seg = vec![[0., 0., 3.], [40., 0., 3.], [120., 0., 3.]];
    assert!(routing::crosses_refusal_departing(&mut phys, &into_second_next_seg, &[door_a, door_b]));
}

#[test]
fn t07_routing_locked_retry_unloaded_connector_trims_to_frontier() {
    use nvf_play::phys::cells::{PhysCell, Space as Loaded};

    let mut phys = scene();
    phys.reset(Loaded::Exterior);
    phys.worldspace = 7;
    if let Some(c) = phys.player.take() {
        phys.world.remove_character(c);
    }
    let mut body = phys.world.add_character(0, default(), [500., 500., 1.]);
    body.grounded = true;
    phys.player = Some(body);
    // Load only exterior cell (0, 0); cell (1, 0) at x >= 4096 stays unloaded.
    phys.cells.insert(PhysCell::Exterior(0, 0), default());
    assert!(phys.world.add_static_box(701, [1500., 500., -10.], [1500., 500., 10.]));
    phys.world.update_queries();

    let from = Place { space: World(7), pos: [500., 500., 1.] };
    let mid = [800., 500., 1.];
    let unloaded = [5000., 500., 1.];
    let goal = Place { space: Interior(99), pos: [0., 0., 0.] };
    let make_locked_path = |p0: [f32; 3], p1: [f32; 3]| fnv_nav::Path {
        legs: vec![
            fnv_nav::Leg {
                space: World(7),
                points: vec![p0, p1, unloaded],
                corridor: vec![],
                door: Some(DoorEdge {
                    door: 7701,
                    to_door: 7702,
                    arrival: goal.pos,
                    arrival_heading: 0.,
                    to: 0,
                    door_at: Some(unloaded),
                }),
                door_stops: vec![],
                hops: vec![],
            },
            fnv_nav::Leg {
                space: Interior(99),
                points: vec![goal.pos],
                corridor: vec![],
                door: None,
                door_stops: vec![],
                hops: vec![],
            },
        ],
        length: 4500.,
        expanded: 2,
        start_snap: 0.,
        goal_snap: 0.,
    };
    let grid = PathGrids::default();
    let locked_params = PathParams { open_locked: true, opens_doors: true, ..default() };

    // Positive control: locked retry trims cleanly to the last loaded waypoint instead of
    // aborting with NoValidApproach("unloaded connector").
    let mut queue = PlannedPortalQueue::default();
    let progress = routing::executable(
        &mut queue,
        make_locked_path(from.pos, mid),
        from,
        goal,
        &grid,
        &locked_params,
        &mut phys,
        &[],
    )
    .expect("locked retry trims unloaded connector to loaded frontier");
    let RouteProgress::Frontier { path, objective, destination } = progress else {
        panic!("expected frontier, got {progress:?}");
    };
    assert_eq!(objective, Place { space: World(7), pos: mid });
    assert_eq!(destination, goal);
    assert!(path.legs[0].door.is_none());
    assert_eq!(queue.surface_windows, 1);

    // Negative control 1: exhausted surface_windows budget still fails closed.
    let mut capped = PlannedPortalQueue::default();
    capped.surface_windows = 32;
    assert!(matches!(
        routing::executable(
            &mut capped,
            make_locked_path(from.pos, mid),
            from,
            goal,
            &grid,
            &locked_params,
            &mut phys,
            &[],
        ),
        Err(RouteFailure::NoValidApproach { which: "unloaded connector", .. })
    ));

    // Negative control 2: zero-progress frontier (<= 16u) still fails closed.
    let mut near = PlannedPortalQueue::default();
    assert!(matches!(
        routing::executable(
            &mut near,
            make_locked_path(from.pos, [510., 500., 1.]),
            from,
            goal,
            &grid,
            &locked_params,
            &mut phys,
            &[],
        ),
        Err(RouteFailure::NoValidApproach { which: "unloaded connector", .. })
    ));

    // Negative control 3: a loaded physical obstruction on locked retry still fails closed
    // even when distance > 16u (only unloaded-connector frontier trimming is allowed with open_locked).
    assert!(phys.world.add_static_box(702, [800., 500., 60.], [12., 200., 60.]));
    phys.world.update_queries();
    let mut obstructed_path = make_locked_path(from.pos, [700., 500., 1.]);
    obstructed_path.legs[0].points = vec![from.pos, [700., 500., 1.], [900., 500., 1.], unloaded];
    let mut blocked_q = PlannedPortalQueue::default();
    assert!(matches!(
        routing::executable(
            &mut blocked_q,
            obstructed_path,
            from,
            goal,
            &grid,
            &locked_params,
            &mut phys,
            &[],
        ),
        Err(RouteFailure::Blocked { cause: BlockCause::Obstruction, .. })
    ));
}

#[test]
fn t07_rev2_alternate_load_door_admitted_when_other_load_door_refused_and_hinged_blocked() {
    let schema = fnv_esm::Schema::load_dir(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../schemas/oblivion"
    ))
    .unwrap();
    for (base, title) in [(0x6100u32, "Sanctuary"), (0x9300u32, "Refuge")] {
        let door_base = base;
        let w0 = base + 1;
        let w1 = base + 2;
        let cell_w0 = w0 + 20;
        let cell_w1 = w1 + 20;
        let door_a = base + 40;
        let door_b = base + 41;
        let peer_a = base + 42;
        let peer_b = base + 43;
        let hinge_c = base + 44;

        let pos_bytes = |p: [f32; 3]| {
            [p[0], p[1], p[2], 0., 0., 0.]
                .into_iter()
                .flat_map(f32::to_le_bytes)
                .collect::<Vec<_>>()
        };
        let p_a = pos_bytes([128., 128., 0.]);
        let p_b = pos_bytes([512., 128., 0.]);
        let p_c = pos_bytes([300., 128., 0.]);
        let p_dst = pos_bytes([64., 64., 0.]);

        let mut bytes = header(true, &[]);
        bytes.extend(grup_top(
            b"DOOR",
            &rec(b"DOOR", door_base, &sub(b"FULL", format!("{title}\0").as_bytes()), true),
            true,
        ));
        let mut refs_w0 = Vec::new();
        refs_w0.extend(rec(
            b"REFR",
            door_a,
            &[
                sub(b"NAME", &door_base.to_le_bytes()),
                sub(b"DATA", &p_a),
                sub(b"XTEL", &[peer_a.to_le_bytes().to_vec(), p_dst.clone()].concat()),
            ]
            .concat(),
            true,
        ));
        refs_w0.extend(rec(
            b"REFR",
            door_b,
            &[
                sub(b"NAME", &door_base.to_le_bytes()),
                sub(b"DATA", &p_b),
                sub(b"XTEL", &[peer_b.to_le_bytes().to_vec(), p_dst.clone()].concat()),
            ]
            .concat(),
            true,
        ));
        refs_w0.extend(rec(
            b"REFR",
            hinge_c,
            &[sub(b"NAME", &door_base.to_le_bytes()), sub(b"DATA", &p_c)].concat(),
            true,
        ));
        let mut refs_w1 = Vec::new();
        refs_w1.extend(rec(
            b"REFR",
            peer_a,
            &[sub(b"NAME", &door_base.to_le_bytes()), sub(b"DATA", &p_dst)].concat(),
            true,
        ));
        refs_w1.extend(rec(
            b"REFR",
            peer_b,
            &[sub(b"NAME", &door_base.to_le_bytes()), sub(b"DATA", &p_dst)].concat(),
            true,
        ));
        let mut wrlds = Vec::new();
        for (world, cell, refs) in [(w0, cell_w0, refs_w0), (w1, cell_w1, refs_w1)] {
            let cell_data = [
                rec(b"CELL", cell, &[sub(b"DATA", &[0]), sub(b"XCLC", &[0; 8])].concat(), true),
                group(cell, 6, &group(cell, 8, &refs, true), true),
            ]
            .concat();
            wrlds.extend(rec(b"WRLD", world, &sub(b"FULL", format!("{title}\0").as_bytes()), true));
            wrlds.extend(group(world, 1, &cell_data, true));
        }
        bytes.extend(grup_top(b"WRLD", &wrlds, true));
        let files = [fnv_esm::Plugin::parse(&bytes, "DualDoors.esm".into()).unwrap()];
        let lo = fnv_esm::LoadOrder::new(&files).unwrap();
        let index = fnv_world::WorldIndex::build(&lo, &schema);
        let mut nav = NavGraph::default();
        let grid = PathGrids::load(&lo, &schema, &index, &mut nav);
        let mut sc = ScriptState::over_plugins(&files);
        let game = &mut sc.rt.as_mut().unwrap().game;
        let start = Place { space: World(w0), pos: [128., 96., 0.] };
        let dest = Place { space: World(w1), pos: [64., 64., 0.] };
        game.set_actor_place(FormId::PLAYER_REF, Some(FormId(cell_w0)), start.pos, 0.)
            .unwrap();
        let phys = PhysState::default();

        // 1. Refusing load door A (even when stale `queued` still points to A) selects unrefused door B.
        let refused_a = [(door_a, String::from("activation refused"))];
        let stale_step = PlannedPortalStep {
            from_space: start.space,
            to_space: dest.space,
            door: DoorEdge {
                door: door_a,
                to_door: peer_a,
                arrival: dest.pos,
                arrival_heading: 0.,
                to: 0,
                door_at: Some([128., 128., 0.]),
            },
        };
        let req_alt = crate::pilot::rev2::Objective {
            here: start,
            goal: dest,
            target: None,
            trigger: None,
            grid: Some(&grid),
            graph: Some(&nav),
            follower: None,
            queued: Some(stale_step),
            refused: &refused_a,
        };
        let boundary = req_alt.resolve(game, &phys, &default()).expect("alternate load door");
        assert_eq!(boundary.target, Some(FormId(door_b)));
        assert!(boundary.door);

        // 2. Negative control: refusing BOTH load doors fails closed.
        let refused_both = [
            (door_a, String::from("activation refused")),
            (door_b, String::from("activation refused")),
        ];
        let req_none = crate::pilot::rev2::Objective { refused: &refused_both, ..req_alt };
        assert_eq!(req_none.resolve(game, &phys, &default()).unwrap_err(), "no permitted transition");

        // 3. Negative control: refusing a hinged (non-teleport) door in `here.space` fails closed.
        let refused_hinge = [(hinge_c, String::from("locked hinge"))];
        let req_hinge = crate::pilot::rev2::Objective {
            queued: None,
            refused: &refused_hinge,
            ..req_alt
        };
        assert_eq!(req_hinge.resolve(game, &phys, &default()).unwrap_err(), "unresolved door refusal");

        // 4. Negative control: refusing an unknown/unplaced FormId fails closed.
        let refused_unknown = [(base + 999, String::from("missing"))];
        let req_unknown = crate::pilot::rev2::Objective {
            queued: None,
            refused: &refused_unknown,
            ..req_alt
        };
        assert_eq!(req_unknown.resolve(game, &phys, &default()).unwrap_err(), "unresolved door refusal");

        // 5. Negative control: targeting a refused load door directly fails closed.
        let req_direct = crate::pilot::rev2::Objective {
            goal: start,
            target: Some(FormId(door_a)),
            queued: None,
            refused: &refused_a,
            ..req_alt
        };
        assert_eq!(req_direct.resolve(game, &phys, &default()).unwrap_err(), "unresolved door refusal");
    }
}

#[test]
fn t07_rev2_objective_interior_connected_subspace_vs_sealed_chamber() {
    use fnv_nav::pathgrid::SubSpaceVolume;
    use fnv_world::pathgrid::{PathGrid, PathGridPoint, PathGridRefLink};

    let cell_id = 0x6201u32;
    let gate_ref = 0x6202u32;
    let mut bytes = header(true, &[]);
    bytes.extend(grup_top(
        b"CELL",
        &rec(b"CELL", cell_id, &sub(b"DATA", &[1]), true),
        true,
    ));
    let files = [fnv_esm::Plugin::parse(&bytes, "InteriorSub.esm".into()).unwrap()];
    let mut sc = ScriptState::over_plugins(&files);
    let game = &mut sc.rt.as_mut().unwrap().game;
    let space = Interior(cell_id);
    let here = Place { space, pos: [200., 200., 1.] };
    let goal = Place { space, pos: [1600., 1600., 1.] };
    game.set_actor_place(FormId::PLAYER_REF, Some(FormId(cell_id)), here.pos, 0.)
        .unwrap();

    let make_grid = |connected: bool| {
        let points = [[200., 200., 1.], [900., 900., 1.], [1600., 1600., 1.]]
            .into_iter()
            .map(|pos| PathGridPoint {
                pos,
                connection_count: 1,
                auto_generated: false,
                enabled: true,
            })
            .collect();
        let adjacency = if connected {
            vec![vec![1], vec![0, 2], vec![1]]
        } else {
            vec![vec![], vec![], vec![]]
        };
        let mut grid = PathGrids::assemble(
            std::collections::BTreeMap::from([(
                cell_id,
                PathGrid {
                    cell: cell_id,
                    form_id: cell_id + 10,
                    points,
                    adjacency,
                    inter_cell: vec![],
                    ref_links: vec![PathGridRefLink {
                        reference: gate_ref,
                        points: vec![1],
                    }],
                },
            )]),
            |_| Some(space),
        );
        grid.add_subspace(SubSpaceVolume::from_placement(
            cell_id + 20,
            space,
            [200., 200., 0.],
            [300., 300., 120.],
            [0.; 3],
            1.,
        ));
        grid
    };

    let phys = PhysState::default();
    let nav = NavGraph::default();

    // Connected interior SBSP with enabled PGRD path succeeds.
    fn req<'a>(
        g: &'a PathGrids,
        nav: &'a NavGraph,
        here: Place,
        goal: Place,
    ) -> crate::pilot::rev2::Objective<'a> {
        crate::pilot::rev2::Objective {
            here,
            goal,
            target: None,
            trigger: None,
            grid: Some(g),
            graph: Some(nav),
            follower: None,
            queued: None,
            refused: &[],
        }
    }

    let mut connected_grid = make_grid(true);
    assert!(
        req(&connected_grid, &nav, here, goal)
            .resolve(game, &phys, &default())
            .is_ok()
    );

    // Disabling the ref-linked bridge node seals the subspace and rejects resolution.
    connected_grid.set_linked_points_enabled(gate_ref, false);
    assert_eq!(
        req(&connected_grid, &nav, here, goal)
            .resolve(game, &phys, &default())
            .unwrap_err(),
        "unresolved directed subspace boundary"
    );
    connected_grid.set_linked_points_enabled(gate_ref, true);
    assert!(
        req(&connected_grid, &nav, here, goal)
            .resolve(game, &phys, &default())
            .is_ok()
    );

    // Disconnected / sealed chamber with zero crossing PGRD edges rejects resolution.
    let sealed_grid = make_grid(false);
    assert_eq!(
        req(&sealed_grid, &nav, here, goal)
            .resolve(game, &phys, &default())
            .unwrap_err(),
        "unresolved directed subspace boundary"
    );
}

#[test]
fn t07_script_may_unlock_on_activate_receivers_and_key_operands() {
    use fnv_script::{
        compile::{compile, Env, FormInfo},
        unit::{RefSlot, VarType},
        FunctionTable, VarDecl,
    };
    use std::path::Path;

    let table = FunctionTable::load(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/script/functions.json"),
    )
    .expect("functions.json");

    struct ReceiverEnv {
        key: u32,
        other_key: u32,
        misc: u32,
        marker: u32,
        self_door: u32,
        other_door: u32,
        other_npc: u32,
    }
    impl Env for ReceiverEnv {
        fn form(&self, name: &str) -> Option<FormInfo> {
            match name.to_ascii_lowercase().as_str() {
                "player" => Some(FormInfo { form: FormId::PLAYER_REF.0, sig: *b"ACHR" }),
                "gatekey" => Some(FormInfo { form: self.key, sig: *b"KEYM" }),
                "otherkey" => Some(FormInfo { form: self.other_key, sig: *b"KEYM" }),
                "questtoken" => Some(FormInfo { form: self.misc, sig: *b"MISC" }),
                "exitmarker" => Some(FormInfo { form: self.marker, sig: *b"REFR" }),
                "selfdoor" => Some(FormInfo { form: self.self_door, sig: *b"REFR" }),
                "otherdoor" => Some(FormInfo { form: self.other_door, sig: *b"REFR" }),
                "othernpc" => Some(FormInfo { form: self.other_npc, sig: *b"ACHR" }),
                _ => None,
            }
        }
        fn info(&self, id: u32) -> Option<FormInfo> {
            let pairs = [
                (FormId::PLAYER_REF.0, *b"ACHR"),
                (self.key, *b"KEYM"),
                (self.other_key, *b"KEYM"),
                (self.misc, *b"MISC"),
                (self.marker, *b"REFR"),
                (self.self_door, *b"REFR"),
                (self.other_door, *b"REFR"),
                (self.other_npc, *b"ACHR"),
            ];
            pairs
                .into_iter()
                .find(|(fid, _)| *fid == id)
                .map(|(form, sig)| FormInfo { form, sig })
        }
        fn editor_id(&self, id: u32) -> Option<String> {
            let pairs = [
                (FormId::PLAYER_REF.0, "Player"),
                (self.key, "GateKey"),
                (self.other_key, "OtherKey"),
                (self.misc, "QuestToken"),
                (self.marker, "ExitMarker"),
                (self.self_door, "SelfDoor"),
                (self.other_door, "OtherDoor"),
                (self.other_npc, "OtherNpc"),
            ];
            pairs
                .into_iter()
                .find(|(fid, _)| *fid == id)
                .map(|(_, s)| s.into())
        }
        fn local_form(&self, _: u32) -> Option<u32> {
            None
        }
        fn script_vars(&self, _: u32) -> Option<Vec<VarDecl>> {
            None
        }
    }

    let build_scpt = |fid: u32, edid: &str, src: &str, env: &ReceiverEnv| {
        let compiled = compile(src, &table, env, None);
        assert!(
            compiled.errors().next().is_none(),
            "compile {edid}: {:?}",
            compiled.diags
        );
        let mut schr = [0u8; 20];
        schr[4..8].copy_from_slice(&(compiled.refs.len() as u32).to_le_bytes());
        schr[8..12].copy_from_slice(&(compiled.bytes.len() as u32).to_le_bytes());
        schr[12..16].copy_from_slice(&(compiled.variables.len() as u32).to_le_bytes());
        let mut body = sub(b"EDID", format!("{edid}\0").as_bytes());
        body.extend(sub(b"SCHR", &schr));
        body.extend(sub(b"SCDA", &compiled.bytes));
        body.extend(sub(b"SCTX", src.as_bytes()));
        for var in &compiled.variables {
            let mut slsd = [0u8; 24];
            slsd[0..4].copy_from_slice(&var.index.to_le_bytes());
            slsd[16] = match var.ty {
                VarType::Int => 1,
                VarType::FloatOrRef | VarType::Other(_) => 0,
            };
            body.extend(sub(b"SLSD", &slsd));
            body.extend(sub(b"SCVR", format!("{}\0", var.name).as_bytes()));
        }
        for r in &compiled.refs {
            match *r {
                RefSlot::Form(f) | RefSlot::Unmapped(f) => {
                    body.extend(sub(b"SCRO", &f.to_le_bytes()));
                }
                RefSlot::Local(v) => {
                    body.extend(sub(b"SCRV", &v.to_le_bytes()));
                }
            }
        }
        rec(b"SCPT", fid, &body, true)
    };

    for (base, label) in [(0x5400u32, "Serrure"), (0x8600u32, "Tor")] {
        let key_id = base + 1;
        let other_key_id = base + 2;
        let misc_id = base + 3;
        let marker_base = base + 4;
        let marker_ref = base + 5;
        let npc_base = base + 6;
        let npc_ref = base + 7;
        let cell_a = base + 8;
        let cell_b = base + 9;
        let peer_ref = base + 10;

        let scpt_explicit = base + 20;
        let scpt_npc_move = base + 21;
        let scpt_bare_move = base + 22;
        let scpt_other_block = base + 23;
        let scpt_key_gamemode = base + 24;
        let scpt_key_non_gic = base + 25;
        let scpt_unresolved_key = base + 26;
        let scpt_keyed_move = base + 27;

        let db_explicit = base + 30;
        let db_npc_move = base + 31;
        let db_bare_move = base + 32;
        let db_other_block = base + 33;
        let db_key_gamemode = base + 34;
        let db_key_non_gic = base + 35;
        let db_unresolved_key = base + 36;
        let db_keyed_move = base + 37;

        let door_self_ref = base + 40;
        let door_other_ref = base + 41;
        let door_npc_move = base + 42;
        let door_bare_move = base + 43;
        let door_other_block = base + 44;
        let door_key_gamemode = base + 45;
        let door_key_non_gic = base + 46;
        let door_unresolved_key = base + 47;
        let door_keyed_move = base + 48;

        let env = ReceiverEnv {
            key: key_id,
            other_key: other_key_id,
            misc: misc_id,
            marker: marker_ref,
            self_door: door_self_ref,
            other_door: door_other_ref,
            other_npc: npc_ref,
        };

        let mut bytes = header(true, &[]);
        let mut npcs = rec(b"NPC_", FormId::PLAYER_BASE.0, &sub(b"EDID", b"Walker\0"), true);
        npcs.extend(rec(b"NPC_", npc_base, &sub(b"EDID", b"OtherNpcBase\0"), true));
        bytes.extend(grup_top(b"NPC_", &npcs, true));

        let mut keys = rec(b"KEYM", key_id, &sub(b"EDID", b"GateKey\0"), true);
        keys.extend(rec(b"KEYM", other_key_id, &sub(b"EDID", b"OtherKey\0"), true));
        bytes.extend(grup_top(b"KEYM", &keys, true));
        bytes.extend(grup_top(
            b"MISC",
            &rec(b"MISC", misc_id, &sub(b"EDID", b"QuestToken\0"), true),
            true,
        ));
        bytes.extend(grup_top(
            b"STAT",
            &rec(b"STAT", marker_base, &sub(b"EDID", b"ExitMarkBase\0"), true),
            true,
        ));

        let mut scpts = Vec::new();
        scpts.extend(build_scpt(
            scpt_explicit,
            &format!("{label}ExplicitScr"),
            &format!("scn {label}ExplicitScr\nBegin OnActivate\nSelfDoor.Unlock\nActivate\nEnd\n"),
            &env,
        ));
        scpts.extend(build_scpt(
            scpt_npc_move,
            &format!("{label}NpcMoveScr"),
            &format!("scn {label}NpcMoveScr\nBegin OnActivate\nOtherNpc.MoveTo ExitMarker\nEnd\n"),
            &env,
        ));
        scpts.extend(build_scpt(
            scpt_bare_move,
            &format!("{label}BareMoveScr"),
            &format!("scn {label}BareMoveScr\nBegin OnActivate\nMoveTo ExitMarker\nEnd\n"),
            &env,
        ));
        scpts.extend(build_scpt(
            scpt_other_block,
            &format!("{label}OtherBlockScr"),
            &format!("scn {label}OtherBlockScr\nBegin OnActivate OtherNpc\nUnlock\nActivate\nEnd\n"),
            &env,
        ));
        scpts.extend(build_scpt(
            scpt_key_gamemode,
            &format!("{label}KeyModeScr"),
            &format!(
                "scn {label}KeyModeScr\nBegin OnActivate\nUnlock\nActivate\nEnd\nBegin GameMode\nif player.GetItemCount OtherKey > 0\nActivate\nendif\nEnd\n"
            ),
            &env,
        ));
        scpts.extend(build_scpt(
            scpt_key_non_gic,
            &format!("{label}KeyNonGicScr"),
            &format!(
                "scn {label}KeyNonGicScr\nBegin OnActivate\nif player.GetItemCount QuestToken >= 0\nplayer.AddItem OtherKey 1\nUnlock\nActivate\nendif\nEnd\n"
            ),
            &env,
        ));
        scpts.extend(build_scpt(
            scpt_unresolved_key,
            &format!("{label}VarKeyScr"),
            &format!(
                "scn {label}VarKeyScr\nref rKey\nBegin OnActivate\nif player.GetItemCount rKey > 0\nUnlock\nActivate\nendif\nEnd\n"
            ),
            &env,
        ));
        scpts.extend(build_scpt(
            scpt_keyed_move,
            &format!("{label}KeyMoveScr"),
            &format!(
                "scn {label}KeyMoveScr\nBegin OnActivate\nif player.GetItemCount GateKey > 0\nplayer.MoveTo ExitMarker\nendif\nEnd\n"
            ),
            &env,
        ));
        bytes.extend(grup_top(b"SCPT", &scpts, true));

        let mut doors = Vec::new();
        for (db, scpt) in [
            (db_explicit, scpt_explicit),
            (db_npc_move, scpt_npc_move),
            (db_bare_move, scpt_bare_move),
            (db_other_block, scpt_other_block),
            (db_key_gamemode, scpt_key_gamemode),
            (db_key_non_gic, scpt_key_non_gic),
            (db_unresolved_key, scpt_unresolved_key),
            (db_keyed_move, scpt_keyed_move),
        ] {
            let mut body = sub(b"EDID", format!("{label}Door{db}\0").as_bytes());
            body.extend(sub(b"SCRI", &scpt.to_le_bytes()));
            doors.extend(rec(b"DOOR", db, &body, true));
        }
        bytes.extend(grup_top(b"DOOR", &doors, true));

        let pos = [128f32, 128., 0., 0., 0., 0.]
            .into_iter()
            .flat_map(f32::to_le_bytes)
            .collect::<Vec<_>>();
        let mut lock_keyed = [0u8; 12];
        lock_keyed[0] = 100;
        lock_keyed[4..8].copy_from_slice(&key_id.to_le_bytes());

        let mut refs_a = Vec::new();
        refs_a.extend(rec(
            b"REFR",
            marker_ref,
            &[
                sub(b"EDID", b"ExitMarker\0"),
                sub(b"NAME", &marker_base.to_le_bytes()),
                sub(b"DATA", &pos),
            ]
            .concat(),
            true,
        ));
        refs_a.extend(rec(
            b"ACHR",
            npc_ref,
            &[
                sub(b"EDID", b"OtherNpc\0"),
                sub(b"NAME", &npc_base.to_le_bytes()),
                sub(b"DATA", &pos),
            ]
            .concat(),
            true,
        ));
        for (rid, dbase, edid) in [
            (door_self_ref, db_explicit, Some("SelfDoor")),
            (door_other_ref, db_explicit, Some("OtherDoor")),
            (door_npc_move, db_npc_move, None),
            (door_bare_move, db_bare_move, None),
            (door_other_block, db_other_block, None),
            (door_key_gamemode, db_key_gamemode, None),
            (door_key_non_gic, db_key_non_gic, None),
            (door_unresolved_key, db_unresolved_key, None),
            (door_keyed_move, db_keyed_move, None),
        ] {
            let mut body = Vec::new();
            if let Some(name) = edid {
                body.extend(sub(b"EDID", format!("{name}\0").as_bytes()));
            }
            body.extend(sub(b"NAME", &dbase.to_le_bytes()));
            body.extend(sub(b"DATA", &pos));
            body.extend(sub(b"XTEL", &[peer_ref.to_le_bytes().to_vec(), pos.clone()].concat()));
            body.extend(sub(b"XLOC", &lock_keyed));
            refs_a.extend(rec(b"REFR", rid, &body, true));
        }
        let refs_b = rec(
            b"REFR",
            peer_ref,
            &[sub(b"NAME", &db_explicit.to_le_bytes()), sub(b"DATA", &pos)].concat(),
            true,
        );
        let mut cells = Vec::new();
        cells.extend(rec(b"CELL", cell_a, &sub(b"DATA", &[1]), true));
        cells.extend(group(cell_a, 6, &group(cell_a, 8, &refs_a, true), true));
        cells.extend(rec(b"CELL", cell_b, &sub(b"DATA", &[1]), true));
        cells.extend(group(cell_b, 6, &group(cell_b, 8, &refs_b, true), true));
        bytes.extend(grup_top(b"CELL", &cells, true));

        let plugin = fnv_esm::Plugin::parse(&bytes, "Receivers.esm".into()).unwrap();
        let mut sc = ScriptState::over_plugins(&[plugin]);
        let game = &mut sc.rt.as_mut().unwrap().game;

        // Explicit `SelfDoor.Unlock` admits SelfDoor, but rejects OtherDoor sharing the same script.
        assert!(regional::script_may_unlock_on_activate(game, &game.world, FormId(door_self_ref)));
        assert!(!regional::script_may_unlock_on_activate(game, &game.world, FormId(door_other_ref)));

        // `OtherNpc.MoveTo`, bare `MoveTo`, and non-player `Begin OnActivate OtherNpc` all reject.
        assert!(!regional::script_may_unlock_on_activate(game, &game.world, FormId(door_npc_move)));
        assert!(!regional::script_may_unlock_on_activate(game, &game.world, FormId(door_bare_move)));
        assert!(!regional::script_may_unlock_on_activate(game, &game.world, FormId(door_other_block)));

        // Unrelated KEYM in GameMode or non-GetItemCount statement does NOT falsely reject.
        assert!(regional::script_may_unlock_on_activate(game, &game.world, FormId(door_key_gamemode)));
        assert!(regional::script_may_unlock_on_activate(game, &game.world, FormId(door_key_non_gic)));

        // Unresolved `GetItemCount rKey` fails closed even if the player carries keys.
        assert!(!regional::script_may_unlock_on_activate(game, &game.world, FormId(door_unresolved_key)));

        // `player.GetItemCount GateKey` gates `player.MoveTo` until GateKey is in inventory.
        assert!(!regional::script_may_unlock_on_activate(game, &game.world, FormId(door_keyed_move)));
        game.world.add_item(FormId::PLAYER_REF, FormId(key_id), 1).unwrap();
        game.world.add_item(FormId::PLAYER_REF, FormId(other_key_id), 1).unwrap();
        assert!(regional::script_may_unlock_on_activate(game, &game.world, FormId(door_keyed_move)));
        assert!(!regional::script_may_unlock_on_activate(game, &game.world, FormId(door_unresolved_key)));
    }
}

#[test]
fn t10_cross_space_frontier_params_admits_pickable_dest_door_and_blocks_refused_or_same_space() {
    for base in [1000u32, 9100u32] {
        let mut grid = PathGrids::default();
        let mut nav = NavGraph::default();
        let from_space = World(base + 1);
        let dest_space = World(base + 2);
        let inner_space = Interior(base + 3);
        let from = Place {
            space: from_space,
            pos: [100., 100., 1.],
        };
        let gate_at = Place {
            space: from_space,
            pos: [150., 100., 1.],
        };
        let dest_land = Place {
            space: dest_space,
            pos: [300., 200., 10.],
        };
        let dest_door_at = Place {
            space: dest_space,
            pos: [400., 200., 10.],
        };
        let inner = Place {
            space: inner_space,
            pos: [0., 0., 0.],
        };
        edge(&mut grid, gate_at, dest_land, base + 10);
        let dest_door = base + 20;
        edge(&mut grid, dest_door_at, inner, dest_door);
        nav.door_locks.insert(
            dest_door + 500,
            fnv_nav::graph::DoorLock {
                level: 38,
                key: Some(base + 99),
            },
        );
        let empty_path = fnv_nav::Path {
            legs: vec![],
            length: 0.,
            expanded: 0,
            start_snap: 0.,
            goal_snap: 0.,
        };
        let frontier = RouteProgress::Frontier {
            path: empty_path.clone(),
            objective: gate_at,
            destination: dest_door_at,
        };
        let complete = RouteProgress::Complete(empty_path);
        let params = PathParams {
            opens_doors: true,
            open_locked: false,
            ..default()
        };

        // Pass 1 raw params refuse the pickable lock on dest_door_at; cross-space
        // frontier_goal_params admits crossing the unlocked departure gate.
        assert!(!frontier_accessible(&grid, &nav, dest_door_at, &params));
        let adj = routing::frontier_goal_params(from, dest_door_at, &frontier, &params);
        assert!(adj.open_locked);
        assert!(frontier_accessible(&grid, &nav, dest_door_at, &adj));

        // Negative control 1: same-space frontier does NOT relax open_locked.
        let same_adj = routing::frontier_goal_params(dest_land, dest_door_at, &frontier, &params);
        assert!(!same_adj.open_locked);
        assert!(!frontier_accessible(&grid, &nav, dest_door_at, &same_adj));

        // Negative control 2: Complete progress never relaxes open_locked.
        let comp_adj = routing::frontier_goal_params(from, dest_door_at, &complete, &params);
        assert!(!comp_adj.open_locked);

        // Negative control 3: explicitly refused destination portal stays blocked.
        let refused = PathParams {
            refused_doors: vec![dest_door],
            ..params.clone()
        };
        let refused_adj = routing::frontier_goal_params(from, dest_door_at, &frontier, &refused);
        assert!(!frontier_accessible(&grid, &nav, dest_door_at, &refused_adj));

        // Negative control 4: disabled destination portal stays blocked.
        nav.disabled_doors.insert(dest_door);
        assert!(!frontier_accessible(&grid, &nav, dest_door_at, &adj));
    }

    assert!(RouteFailure::destination_blocked("destination portal refused", &[]).is_destination_constraint());
    assert!(!RouteFailure::blocked("destination portal refused", &[]).is_destination_constraint());
    assert!(!RouteFailure::blocked("portal policy cut", &[]).is_destination_constraint());
    assert!(!RouteFailure::obstruction("destination portal refused", &[]).is_destination_constraint());
    assert!(!RouteFailure::Pending("regional alternative").is_destination_constraint());
}

#[test]
fn t10_regional_policy_resets_rejected_gates_when_open_locked_changes() {
    for base in [2000u32, 8200u32] {
        let from = Place {
            space: World(base + 1),
            pos: [0., 0., 0.],
        };
        let goal = Place {
            space: World(base + 2),
            pos: [1000., 0., 0.],
        };
        let mut grid = PathGrids::default();
        let nav = NavGraph::default();
        let near_gate = base + 10;
        let far_gate = base + 11;
        edge(
            &mut grid,
            Place {
                pos: [60., 0., 0.],
                ..from
            },
            goal,
            near_gate,
        );
        edge(
            &mut grid,
            Place {
                pos: [400., 0., 0.],
                ..from
            },
            goal,
            far_gate,
        );
        let pass1 = PathParams {
            opens_doors: true,
            open_locked: false,
            ..default()
        };
        let pass2 = PathParams {
            open_locked: true,
            ..pass1.clone()
        };
        let mut r = regional::Regional::default();
        assert_eq!(
            select(&mut r, &grid, &nav, from, goal, &pass1, None).unwrap()[0]
                .door
                .door,
            near_gate
        );
        assert!(r.reject(near_gate, &grid));
        // Within Pass 1 (open_locked == false), rejection holds and selects far_gate.
        assert_eq!(
            select(&mut r, &grid, &nav, from, goal, &pass1, None).unwrap()[0]
                .door
                .door,
            far_gate
        );
        // Switching to Pass 2 (open_locked == true) invalidates the stale Policy and
        // re-admits the nearest gate cleanly.
        assert_eq!(
            select(&mut r, &grid, &nav, from, goal, &pass2, None).unwrap()[0]
                .door
                .door,
            near_gate
        );
        // Negative control: rejecting again under Pass 2 keeps far_gate while policy matches.
        assert!(r.reject(near_gate, &grid));
        assert_eq!(
            select(&mut r, &grid, &nav, from, goal, &pass2, None).unwrap()[0]
                .door
                .door,
            far_gate
        );
    }
}

#[test]
fn t10_direct_door_in_reach_and_trim_admit_porch_and_tall_gate_with_negative_controls() {
    use fnv_nav::pathgrid::SubSpaceVolume;
    use nvf_play::phys::cells::{PhysCell, Space as Loaded};

    let mut phys = scene();
    phys.reset(Loaded::Exterior);
    phys.worldspace = 7;
    if let Some(c) = phys.player.take() {
        phys.world.remove_character(c);
    }
    let from_pos = [500., 500., 1.];
    let mut body = phys.world.add_character(0, default(), from_pos);
    body.grounded = true;
    phys.player = Some(body);
    phys.cells.insert(PhysCell::Exterior(0, 0), default());
    assert!(phys
        .world
        .add_static_box(10, [500., 500., -10.], [400., 400., 10.]));

    // Normal elevated exterior porch door (80u XY, +94u Z) and tall arched portcullis
    // (72u XY, +314u Z) with an archway lintel blocking the eye-to-pivot ray.
    let porch_id = 5101u32;
    let porch_peer = 5102u32;
    let porch_at = [580., 500., 95.];
    let porch_dest = Place {
        space: Interior(70),
        pos: [0., 0., 0.],
    };
    assert!(phys
        .world
        .add_static_box(porch_id, [580., 500., 60.], [4., 32., 60.]));

    let gate_id = 5201u32;
    let gate_peer = 5202u32;
    let gate_at = [500., 572., 315.];
    let gate_dest = Place {
        space: World(71),
        pos: [0., 0., 0.],
    };
    assert!(phys
        .world
        .add_static_box(gate_id, [500., 572., 160.], [48., 6., 160.]));
    assert!(phys
        .world
        .add_static_box(5299, [500., 540., 225.], [60., 12., 16.]));
    phys.world.update_queries();

    let from = Place {
        space: World(7),
        pos: from_pos,
    };
    let porch_edge = DoorEdge {
        door: porch_id,
        to_door: porch_peer,
        arrival: porch_dest.pos,
        arrival_heading: 0.,
        to: 0,
        door_at: Some(porch_at),
    };
    let gate_edge = DoorEdge {
        door: gate_id,
        to_door: gate_peer,
        arrival: gate_dest.pos,
        arrival_heading: 0.,
        to: 0,
        door_at: Some(gate_at),
    };
    let mut grid = PathGrids::default();
    grid.connect(
        Place {
            space: World(7),
            pos: porch_at,
        },
        porch_dest,
        porch_edge,
    );
    grid.connect(
        porch_dest,
        Place {
            space: World(7),
            pos: [560., 500., 1.],
        },
        DoorEdge {
            door: porch_peer,
            to_door: porch_id,
            arrival: [560., 500., 1.],
            arrival_heading: 0.,
            to: 0,
            door_at: Some(porch_dest.pos),
        },
    );
    grid.connect(
        Place {
            space: World(7),
            pos: gate_at,
        },
        gate_dest,
        gate_edge,
    );
    grid.connect(
        gate_dest,
        Place {
            space: World(7),
            pos: [500., 560., 2.],
        },
        DoorEdge {
            door: gate_peer,
            to_door: gate_id,
            arrival: [500., 560., 2.],
            arrival_heading: 0.,
            to: 0,
            door_at: Some(gate_dest.pos),
        },
    );
    let mut nav = NavGraph::default();
    let params = PathParams {
        opens_doors: true,
        ..default()
    };

    // Positive control 1: porch door directly in reach returns 1-point zero-walk leg,
    // and trim_path_to_direct_door eliminates a detour back to a distant PGRD node.
    let direct =
        routing::direct_door_in_reach(&grid, &nav, from, &mut phys, porch_edge, porch_dest.space, &params)
            .expect("porch door in reach");
    assert_eq!(direct.legs.len(), 1);
    assert_eq!(direct.legs[0].points, vec![from_pos]);

    let mut detour = fnv_nav::Path {
        legs: vec![
            fnv_nav::Leg {
                space: World(7),
                points: vec![from_pos, [300., 500., 1.], porch_at],
                corridor: vec![],
                door: Some(porch_edge),
                door_stops: vec![],
                hops: vec![],
            },
            fnv_nav::Leg {
                space: porch_dest.space,
                points: vec![porch_dest.pos],
                corridor: vec![],
                door: None,
                door_stops: vec![],
                hops: vec![],
            },
        ],
        length: 480.,
        expanded: 3,
        start_snap: 0.,
        goal_snap: 0.,
    };
    assert!(routing::trim_path_to_direct_door(
        &grid, &nav, from, &mut phys, &mut detour, &params
    ));
    assert_eq!(detour.legs[0].points, vec![from_pos]);
    assert_eq!(detour.legs[0].door, Some(porch_edge));
    assert_eq!(detour.length, 0.0);

    // Positive control 2: tall portcullis succeeds via chest-height first-hit despite
    // the stone lintel blocking eye-to-pivot sightline.
    assert!(!crate::steering::interaction_clear(
        &mut phys,
        from_pos,
        gate_at,
        Some(FormId(gate_id))
    ));
    assert!(routing::tall_door_first_hit(
        &mut phys,
        from_pos,
        gate_at,
        FormId(gate_id)
    ));
    let tall =
        routing::direct_door_in_reach(&grid, &nav, from, &mut phys, gate_edge, gate_dest.space, &params)
            .expect("tall exterior portcullis in reach");
    assert_eq!(tall.legs[0].points, vec![from_pos]);

    // Negative controls: locked without open_locked, refused, disabled, far, occluded,
    // above TALL_EXTERIOR_DOOR_MAX_RISE, below floor, wrong storey, mid-air, swimming,
    // interior space, and SBSP subspace barrier.
    nav.door_locks.insert(
        porch_id,
        fnv_nav::graph::DoorLock {
            level: 50,
            key: None,
        },
    );
    assert!(routing::direct_door_in_reach(
        &grid, &nav, from, &mut phys, porch_edge, porch_dest.space, &params
    )
    .is_none());
    let unlocked_params = PathParams {
        open_locked: true,
        ..params.clone()
    };
    assert!(routing::direct_door_in_reach(
        &grid, &nav, from, &mut phys, porch_edge, porch_dest.space, &unlocked_params
    )
    .is_some());
    nav.door_locks.clear();

    let refused_params = PathParams {
        refused_doors: vec![porch_id],
        ..unlocked_params.clone()
    };
    assert!(routing::direct_door_in_reach(
        &grid, &nav, from, &mut phys, porch_edge, porch_dest.space, &refused_params
    )
    .is_none());

    nav.disabled_doors.insert(porch_id);
    assert!(routing::direct_door_in_reach(
        &grid, &nav, from, &mut phys, porch_edge, porch_dest.space, &params
    )
    .is_none());
    nav.disabled_doors.clear();

    assert!(routing::direct_door_in_reach(
        &grid,
        &nav,
        Place {
            pos: [360., 500., 1.],
            ..from
        },
        &mut phys,
        porch_edge,
        porch_dest.space,
        &params,
    )
    .is_none());

    // Occluding chest-height wall in front of the tall gate rejects both helpers.
    assert!(phys
        .world
        .add_static_box(5298, [500., 540., 60.], [60., 4., 60.]));
    phys.world.update_queries();
    assert!(!routing::tall_door_first_hit(
        &mut phys,
        from_pos,
        gate_at,
        FormId(gate_id)
    ));
    assert!(routing::direct_door_in_reach(
        &grid, &nav, from, &mut phys, gate_edge, gate_dest.space, &params
    )
    .is_none());
    assert!(phys.world.remove_ref(5298));
    phys.world.update_queries();

    let too_high = DoorEdge {
        door_at: Some([500., 572., 565.]),
        ..gate_edge
    };
    assert!(routing::direct_door_in_reach(
        &grid, &nav, from, &mut phys, too_high, gate_dest.space, &params
    )
    .is_none());

    let too_low = DoorEdge {
        door_at: Some([580., 500., -60.]),
        ..porch_edge
    };
    assert!(routing::direct_door_in_reach(
        &grid, &nav, from, &mut phys, too_low, porch_dest.space, &params
    )
    .is_none());

    let mut wrong_storey = PathGrids::default();
    wrong_storey.connect(
        Place {
            space: World(7),
            pos: porch_at,
        },
        porch_dest,
        porch_edge,
    );
    wrong_storey.connect(
        porch_dest,
        Place {
            space: World(7),
            pos: [560., 500., 140.],
        },
        DoorEdge {
            door: porch_peer,
            to_door: porch_id,
            arrival: [560., 500., 140.],
            arrival_heading: 0.,
            to: 0,
            door_at: Some(porch_dest.pos),
        },
    );
    assert!(routing::direct_door_in_reach(
        &wrong_storey,
        &nav,
        from,
        &mut phys,
        porch_edge,
        porch_dest.space,
        &params,
    )
    .is_none());

    assert!(routing::direct_door_in_reach(
        &grid,
        &nav,
        Place {
            pos: [500., 500., 50.],
            ..from
        },
        &mut phys,
        porch_edge,
        porch_dest.space,
        &params,
    )
    .is_none());

    phys.player.as_mut().unwrap().swimming = true;
    assert!(routing::direct_door_in_reach(
        &grid, &nav, from, &mut phys, porch_edge, porch_dest.space, &params
    )
    .is_none());
    phys.player.as_mut().unwrap().swimming = false;

    assert!(routing::direct_door_in_reach(
        &grid,
        &nav,
        Place {
            space: Interior(7),
            pos: from_pos,
        },
        &mut phys,
        porch_edge,
        porch_dest.space,
        &params,
    )
    .is_none());

    // One-way tall door (no reciprocal landing in grid) must NOT promote via tall_sight,
    // while a normal-height one-way porch door remains admitted via direct_sight.
    let mut one_way = PathGrids::default();
    one_way.connect(
        Place {
            space: World(7),
            pos: gate_at,
        },
        gate_dest,
        gate_edge,
    );
    one_way.connect(
        Place {
            space: World(7),
            pos: porch_at,
        },
        porch_dest,
        porch_edge,
    );
    assert!(routing::tall_door_first_hit(
        &mut phys,
        from_pos,
        gate_at,
        FormId(gate_id)
    ));
    assert!(routing::direct_door_in_reach(
        &one_way,
        &nav,
        from,
        &mut phys,
        gate_edge,
        gate_dest.space,
        &params,
    )
    .is_none());
    assert!(routing::direct_door_in_reach(
        &one_way,
        &nav,
        from,
        &mut phys,
        porch_edge,
        porch_dest.space,
        &params,
    )
    .is_some());

    // Non-finite reciprocal landing rejects even normal-height direct_sight, and a distant
    // reciprocal landing (> 260u horizontal from the pivot) rejects tall_sight promotion.
    let mut non_finite = PathGrids::default();
    non_finite.connect(
        Place {
            space: World(7),
            pos: porch_at,
        },
        porch_dest,
        porch_edge,
    );
    non_finite.connect(
        porch_dest,
        Place {
            space: World(7),
            pos: [560., 500., f32::NAN],
        },
        DoorEdge {
            door: porch_peer,
            to_door: porch_id,
            arrival: [560., 500., f32::NAN],
            arrival_heading: 0.,
            to: 0,
            door_at: Some(porch_dest.pos),
        },
    );
    assert!(routing::direct_door_in_reach(
        &non_finite,
        &nav,
        from,
        &mut phys,
        porch_edge,
        porch_dest.space,
        &params,
    )
    .is_none());

    let mut far_reciprocal = PathGrids::default();
    far_reciprocal.connect(
        Place {
            space: World(7),
            pos: gate_at,
        },
        gate_dest,
        gate_edge,
    );
    far_reciprocal.connect(
        gate_dest,
        Place {
            space: World(7),
            pos: [500., 900., 2.],
        },
        DoorEdge {
            door: gate_peer,
            to_door: gate_id,
            arrival: [500., 900., 2.],
            arrival_heading: 0.,
            to: 0,
            door_at: Some(gate_dest.pos),
        },
    );
    assert!(routing::direct_door_in_reach(
        &far_reciprocal,
        &nav,
        from,
        &mut phys,
        gate_edge,
        gate_dest.space,
        &params,
    )
    .is_none());

    grid.add_subspace(SubSpaceVolume::from_placement(
        99,
        World(7),
        [500., 500., 0.],
        [30., 30., 120.],
        [0.; 3],
        1.,
    ));
    assert!(routing::direct_door_in_reach(
        &grid, &nav, from, &mut phys, porch_edge, porch_dest.space, &params
    )
    .is_none());
}

#[test]
fn t19_crosses_refusal_departing_overhang_canopy_and_deep_graze_controls() {
    for base in [0x0009_5100u32, 0x000A_6100u32] {
        let mut phys = scene();
        let well_ref = base + 1;
        let thin_door = base + 2;
        let hanging_gate = base + 3;
        let ankle_bar = base + 4;
        assert!(phys.world.add_static_box(1, [0., 0., -8.], [600., 600., 8.]));
        // Wide curved/stepped rim extending to x = -10 (12u of initial rear-capsule
        // overlap for radius 22 at start [0, 0, 3]) plus overhanging roof canopy
        // reaching x = -5 at head height (z = 112..128): old 5.4u step stays trapped
        // while bounded < radius clearance step cleanly separates.
        assert!(phys.world.add_static_box(well_ref, [-20., 0., 40.], [10., 45., 40.]));
        let canopy_ref = base + 5;
        assert!(phys.world.add_static_box(canopy_ref, [-20., 0., 120.], [15., 45., 8.]));
        phys.world.update_queries();

        let make_path = |pts: Vec<[f32; 3]>| fnv_nav::Path {
            length: pts.windows(2).map(|w| distance(w[0], w[1])).sum(),
            legs: vec![fnv_nav::Leg {
                space: World(7),
                points: pts,
                corridor: vec![],
                door: None,
                door_stops: vec![],
                hops: vec![],
            }],
            expanded: 1,
            start_snap: 0.,
            goal_snap: 0.,
        };
        let refused_well = [well_ref, canopy_ref];
        let params = PathParams {
            refused_doors: refused_well.to_vec(),
            ..default()
        };

        // Positive controls: straight and short (~46u) departures away from deep grazing
        // rim + overhanging roof canopy are admitted by crosses_refusal_departing.
        let depart_straight = vec![[0., 0., 3.], [120., 0., 3.]];
        assert!(crosses_refusal(&mut phys, &depart_straight, &refused_well));
        assert!(!routing::crosses_refusal_departing(&mut phys, &depart_straight, &refused_well));
        assert!(routing::admitted(&mut phys, &make_path(depart_straight), &params));

        let depart_short = vec![[0., 0., 3.], [46., 0., 3.]];
        assert!(!routing::crosses_refusal_departing(&mut phys, &depart_short, &refused_well));

        // Negative control 1: parallel scrape along the refused rim remains strictly blocked.
        let scrape_parallel = vec![[0., 0., 3.], [0., 100., 3.]];
        assert!(routing::crosses_refusal_departing(&mut phys, &scrape_parallel, &refused_well));
        assert!(!routing::admitted(&mut phys, &make_path(scrape_parallel), &params));

        // Negative control 2: approaching from clear ground or grazing on segment 1 blocks.
        let approach_clear = vec![[60., 0., 3.], [0., 0., 3.]];
        assert!(routing::crosses_refusal_departing(&mut phys, &approach_clear, &refused_well));
        let re_enter_seg1 = vec![[0., 0., 3.], [60., 0., 3.], [0., 0., 3.]];
        assert!(routing::crosses_refusal_departing(&mut phys, &re_enter_seg1, &refused_well));

        // Negative control 3: thin 2u refused door right ahead (inside max_step) blocks.
        assert!(phys.world.add_static_box(thin_door, [10., 0., 64.], [1., 45., 64.]));
        phys.world.update_queries();
        assert!(routing::crosses_refusal_departing(
            &mut phys,
            &[[0., 0., 3.], [120., 0., 3.]],
            &[well_ref, thin_door],
        ));
        phys.world.remove_ref(thin_door);

        // Negative control 4: hanging head-height portcullis ahead at x = 15 (z = 108..128,
        // leaving torso & ankle rays clear) still blocks because clearance step < radius.
        assert!(phys.world.add_static_box(hanging_gate, [15., 0., 118.], [1., 45., 10.]));
        phys.world.update_queries();
        assert!(routing::crosses_refusal_departing(
            &mut phys,
            &[[0., 0., 3.], [120., 0., 3.]],
            &[well_ref, hanging_gate],
        ));
        phys.world.remove_ref(hanging_gate);

        // Negative control 5: low ankle-height refused bar ahead (z = 0..16, torso clear) blocks.
        assert!(phys.world.add_static_box(ankle_bar, [12., 0., 8.], [2., 45., 8.]));
        phys.world.update_queries();
        assert!(routing::crosses_refusal_departing(
            &mut phys,
            &[[0., 0., 3.], [120., 0., 3.]],
            &[well_ref, ankle_bar],
        ));
    }
}
