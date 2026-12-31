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
