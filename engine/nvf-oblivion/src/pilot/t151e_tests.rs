use super::*;
#[test]
fn t151e_bypass() {
    let (mut phys, start, door) = super::nav3_tests::field(9000.);
    let dest = Place {
        pos: [18000., 2048., 3.5],
        ..start
    };
    let hall = Place {
        space: Space::Interior(514),
        pos: [0.; 3],
    };
    let mut grid = PathGrids::default();
    super::nav4_tests::edge(&mut grid, door, hall, 661);
    super::nav4_tests::edge(&mut grid, hall, dest, 662);
    let nav = NavGraph::default();
    let files = [super::nav3_tests::plugin(73, "Tal", false, 4)];
    let lo = fnv_esm::LoadOrder::new(&files).unwrap();
    let schema = fnv_esm::Schema::load_dir(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../schemas/oblivion"
    ))
    .unwrap();
    let index = fnv_world::WorldIndex::build(&lo, &schema);
    for mode in [Hybrid, RuntimeNavMesh] {
        let params = PathParams::default();
        let mut q = PlannedPortalQueue {
            bypass_active: true,
            ..default()
        };
        for from_space in [start.space, hall.space] {
            let (to_space, door) = grid.outgoing(from_space, &params, &nav).next().unwrap();
            q.remaining.push_back(PlannedPortalStep {
                from_space,
                to_space,
                door,
            });
        }
        let tail = q.remaining.clone();
        let mut planner = ExteriorTravel::default();
        for frame in 0..1801 {
            let mut failed = None;
            let result = planner.plan(
                &mut q,
                mode,
                &lo,
                &schema,
                &index,
                &grid,
                start,
                dest,
                &params,
                &nav,
                &mut phys,
                &[],
                &mut failed,
            );
            assert!(
                failed.is_none() && tail == q.remaining,
                "frame {frame} {failed:?} {result:?}"
            );
            if matches!(result, Err(RouteFailure::Pending(_))) {
                assert!(frame < 1800);
                continue;
            }
            assert!(
                matches!(result,Ok(RouteProgress::Frontier{destination,..}) if destination==dest),
                "{result:?}"
            );
            break;
        }
    }
}

use fnv_nav::{pathgrid::PathGrids, NavGraph};
#[test]
fn t151e_installed() {
    let Ok(root) = std::env::var("NVF_OBLIVION_DATA") else {
        return;
    };
    let data = std::path::Path::new(&root).to_path_buf();
    let data = if data.join("Oblivion.esm").is_file() {
        data
    } else {
        data.join("Data")
    };
    let schemas = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    nvf_assets::data::set_oblivion_game(true);
    let plugins = Box::leak(Box::new([fnv_esm::Plugin::open(
        &data.join("Oblivion.esm"),
    )
    .unwrap()]));
    let lo = Box::leak(Box::new(fnv_esm::LoadOrder::new(plugins).unwrap()));
    let schema = Box::leak(Box::new(
        fnv_esm::Schema::load_dir(schemas.join("oblivion")).unwrap(),
    ));
    let index = Box::leak(Box::new(fnv_world::WorldIndex::build(lo, schema)));
    let assets = nvf_assets::data::GameData::open_for_plugins(
        &data,
        &["Oblivion.esm"],
        &schemas.join("nif"),
    )
    .unwrap();
    let mut nav = NavGraph::default();
    let grid = PathGrids::load(lo, schema, index, &mut nav);
    let sim = nvf_play::sim::SimState::new_with_mod_roots(lo, schema, index, &[]);

    use fnv_nav::Space::World;

    let sc = nvf_play::script::ScriptState::over_plugins(plugins);
    let initial = &sc.rt.as_ref().unwrap().game;
    use fnv_game::snapshot_serde::{snapshot_from_slice, snapshot_to_vec};
    let snap = snapshot_from_slice(&snapshot_to_vec(&initial.snapshot()).unwrap()).unwrap();
    let restored =
        fnv_sim::World::restore(initial.world.forms, initial.world.placed, &snap.sim).unwrap();
    let game =
        &fnv_game::Game::restore(initial.data, restored, initial.cfg.clone(), &snap).unwrap();

    let mut failures = vec![];
    for (case, pos, dest, to) in [
        (
            "departure",
            [17816.008, 44587.69, 316.70016],
            World(60),
            [17295.072, 27357.086, 97.74219],
        ),
        (
            "underpass",
            [17816.008, 44587.69, 316.70016],
            World(60),
            [17100.877, 27019.205, 28.98413],
        ),
        (
            "ridge",
            [-62547.215, -1418.8007, 8793.493],
            World(60),
            [-33713.51, -2657.6636, 5653.063],
        ),
        (
            "connector",
            [125346.04, -83215.44, 6173.3545],
            Space::Interior(181615),
            [-894.12134, 942.9511, 24.250837],
        ),
        (
            "limit",
            [111494.2, 137427.72, 21850.088],
            Space::Interior(211806),
            [-344.4562, 88.775475, 2011.7207],
        ),
    ] {
        let world = 60;
        let mut phys = PhysState::default();
        phys.world = nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(
            Default::default(),
        ));
        let play = nvf_play::PlayData {
            lo,
            schema,
            index,
            world,
            interior: None,
            eye: pos,
            heading_deg: 0.,
            pitch_deg: 0.,
            auto_walk: 0.,
            start_at_cell_spot: false,
            packages: false,
        };
        phys.set_world(&play, world);
        let ctx = nvf_play::phys::LoadCtx {
            d: &play,
            sim: &sim,
            data: Some(&assets),
        };

        for (x, y) in nvf_play::phys::cells::wanted(fnv_world::cell_of(pos[0], pos[1])) {
            phys.load(&ctx, nvf_play::phys::cells::PhysCell::Exterior(x, y));
        }
        phys.player = Some(phys.world.add_character(0, default(), pos));
        phys.world.update_queries();
        let start = Place {
            space: World(world),
            pos,
        };
        let goal = Place {
            space: dest,
            pos: to,
        };

        for mode in [Hybrid, RuntimeNavMesh] {
            if let Some(c) = phys.player.take() {
                phys.world.remove_character(c);
            }
            phys.player = Some(phys.world.add_character(0, default(), pos));
            phys.world.update_queries();
            crate::navmesh::clear_shared_nav_cache();
            let mut params = PathParams {
                opens_doors: true,
                ..default()
            };
            let open = collect_openable_doors(game, &phys);
            let mut plan = ExteriorTravel::default();
            plan.filter_doors(mode, &grid, &nav, game, start, goal, &[], &mut params);
            let mut q = PlannedPortalQueue::default();
            let mut failed = None;
            let mut start = start;
            let mut windows = 0;
            let mut seen = vec![];
            let mut rejected = false;
            let mut last = None;
            let mut ok = false;
            eprintln!(
                "{case} {mode:?} start={start:?} goal={goal:?} owners={:?}/{:?}",
                grid.subspace_at(start),
                grid.subspace_at(goal)
            );
            for frame in 0..3000 {
                let result = plan.plan(
                    &mut q,
                    mode,
                    lo,
                    schema,
                    index,
                    &grid,
                    start,
                    goal,
                    &params,
                    &nav,
                    &mut phys,
                    &open,
                    &mut failed,
                );
                let step = q.next_step();
                match result {
                    Err(RouteFailure::Pending(kind)) => {
                        rejected |= kind == "obstructed directed exit";
                        if last != Some(kind) {
                            eprintln!("{frame} {kind} step={step:?}");
                            last = Some(kind);
                        }
                    }
                    Err(err) => {
                        if case == "ridge"
                            && matches!(&err, RouteFailure::Recovery{original,outcome:"directed exit approach exhausted"|"no directed subspace approach"} if matches!(**original,RouteFailure::Blocked{cause:BlockCause::DirectedGraph,..}))
                        {
                            assert!(windows > 0 && rejected && step.is_none() && failed.is_none());
                            assert!(grid.subspace_at(start).is_some());
                            ok = true;
                        }
                        if case == "limit" {
                            assert!(
                                matches!(&err, RouteFailure::Recovery{original,outcome:"LAND corridor exhausted"|"exterior recovery budget"} if matches!(**original,RouteFailure::SearchLimited{expanded:5000,budget:4999}))
                            );
                            assert!(step.is_some() && failed.is_none());
                            ok = true;
                        }
                        eprintln!("terminal {frame} {err:?} first={step:?} failed={failed:?}");
                        break;
                    }
                    Ok(p) => {
                        eprintln!(
                            "success {frame} frontier={} end={:?} step={step:?}",
                            matches!(p, RouteProgress::Frontier { .. }),
                            p.path().end()
                        );
                        assert!(
                            matches!(&p, RouteProgress::Frontier{destination,..} if *destination == goal)
                        );
                        if case == "connector" {
                            assert_eq!(step.unwrap().door.door, 95659);
                        }
                        let reached = super::nav3_tests::follow_join(
                            &mut phys,
                            p.path().clone(),
                            &plan,
                            grid.subspaces_in(start.space),
                            16.,
                        );
                        eprintln!(
                            "reached={reached} feet={:?}",
                            phys.player.as_ref().unwrap().feet
                        );
                        let feet = phys.player.as_ref().unwrap().feet;
                        windows += 1;
                        assert!(windows <= 64, "loop at {feet:?}");
                        if !reached {
                            let _ = plan.stalled(&mut phys, feet);
                            start.pos = feet;
                            continue;
                        }
                        assert!(
                            !seen.iter().any(|&pos| distance(pos, feet) < 32.),
                            "repeated landing {feet:?}"
                        );
                        seen.push(feet);
                        start.pos = feet;
                        assert_ne!(plan.land_arrival(start), Some(false));
                        if grid.subspace_at(start).is_some() {
                            continue;
                        }
                        ok = true;
                        break;
                    }
                }
            }
            if !ok {
                failures.push((case, mode));
            }
        }
    }
    assert!(failures.is_empty(), "{failures:?}");
}
use crate::nav::OblivionNavMode::{ClassicPgrd, Hybrid, RuntimeNavMesh};
use fnv_nav::PathParams;

#[test]
fn t151e_short_and_runtime_dispatch() {
    let mut results = vec![];
    for (mode, len) in [
        (RuntimeNavMesh, 9000.),
        (Hybrid, 1900.),
        (RuntimeNavMesh, 1900.),
    ] {
        let (mut phys, start, goal) = super::nav3_tests::field(len);
        crate::navmesh::clear_shared_nav_cache();
        // A wide fence around which the ordinary short chord has no clearance.
        assert!(phys
            .world
            .add_static_box(902, [1450., 2048., 128.], [24., 550., 128.]));
        phys.world.update_queries();
        let files = [super::nav3_tests::plugin(73, "Tal", false, 4)];
        let lo = fnv_esm::LoadOrder::new(&files).unwrap();
        let schema = fnv_esm::Schema::load_dir(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../schemas/oblivion"
        ))
        .unwrap();
        let index = fnv_world::WorldIndex::build(&lo, &schema);
        let grid = PathGrids::default();
        let nav = NavGraph::default();
        for m in [ClassicPgrd, mode] {
            let mut planner = ExteriorTravel::default();
            let mut q = PlannedPortalQueue::default();
            let mut ok = false;
            for _ in 0..1801 {
                match planner.plan(
                    &mut q,
                    m,
                    &lo,
                    &schema,
                    &index,
                    &grid,
                    start,
                    goal,
                    &default(),
                    &nav,
                    &mut phys,
                    &[],
                    &mut None,
                ) {
                    Err(RouteFailure::Pending(_)) => continue,
                    Err(e) => {
                        eprintln!("{m:?} {len} {e:?}");
                        break;
                    }
                    Ok(p) => {
                        eprintln!("{m:?} {len} end={:?}", p.path().end());
                        ok = true;
                        break;
                    }
                }
            }
            results.push((m, len, ok));
        }
    }
    assert!(
        results.iter().all(|(m, _, ok)| *ok != (*m == ClassicPgrd)),
        "{results:?}"
    );
}

#[test]
fn t151e_short_local_limit() {
    let (mut phys, start, goal) = super::nav3_tests::field(1900.);
    let files = [super::nav3_tests::plugin(73, "Rivage", false, 4)];
    let lo = fnv_esm::LoadOrder::new(&files).unwrap();
    let schema = fnv_esm::Schema::load_dir(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../schemas/oblivion"
    ))
    .unwrap();
    let index = fnv_world::WorldIndex::build(&lo, &schema);
    let nav = NavGraph::default();
    let mut q = PlannedPortalQueue::default();
    let mut planner = ExteriorTravel::default();
    let mut points = vec![];
    let mut edges = vec![];
    for i in 0..=5001u16 {
        points.push([
            start.pos[0] + 1900. * f32::from(i) / 5001.,
            start.pos[1],
            start.pos[2],
        ]);
        edges.push(if i == 5001 { vec![5000] } else { vec![i + 1] });
    }
    // One unsupported authored span forces the strict graph search.
    points[2000][2] += 600.;
    // Refuse the final sealed span even after the native local rejoin.
    assert!(phys
        .world
        .add_static_box(923, [2140., 2048., 150.], [32., 3000., 150.]));
    phys.world.update_queries();
    let grid = super::nav2_tests::graph(start.space, points, edges);
    let params = PathParams {
        max_expanded: 4999,
        ..default()
    };
    let mut failed = None;
    let raw = route_with_portal_queue(
        &mut q,
        Hybrid,
        &index,
        &grid,
        start,
        goal,
        &params,
        &nav,
        &mut phys,
        None,
        &[],
        &mut failed,
    );
    assert!(
        matches!(
            raw,
            Err(RouteFailure::SearchLimited {
                expanded: 5000,
                budget: 4999
            })
        ),
        "{raw:?}"
    );
    for _ in 0..100 {
        match planner.plan(
            &mut q,
            Hybrid,
            &lo,
            &schema,
            &index,
            &grid,
            start,
            goal,
            &params,
            &nav,
            &mut phys,
            &[],
            &mut failed,
        ) {
            Err(RouteFailure::Pending(_)) => continue,
            Ok(RouteProgress::Frontier {
                path,
                objective,
                destination,
            }) => {
                assert_eq!(destination, goal);
                assert_eq!(Some(objective), q.surface_frontier());
                assert!(objective.pos[0] < 2100.);
                assert!(super::nav3_tests::follow_join(
                    &mut phys,
                    path,
                    &planner,
                    &[],
                    16.
                ));
                return;
            }
            other => panic!("{other:?}"),
        }
    }
    panic!("no bounded short approach");
}

#[test]
fn t151e_pending_policy_change() {
    for (world, title, id) in [(73, "Nord", 791), (93, "Passage", 891)] {
        let (mut phys, mut start, mut door) = super::nav3_tests::field(9000.);
        phys.worldspace = world;
        start.space = Space::World(world);
        door.space = start.space;
        let goal = Place {
            space: Space::Interior(world + 108),
            pos: [-111.; 3],
        };
        let files = [super::nav3_tests::plugin(world, title, false, 4)];
        let lo = fnv_esm::LoadOrder::new(&files).unwrap();
        let schema = fnv_esm::Schema::load_dir(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../schemas/oblivion"
        ))
        .unwrap();
        let index = fnv_world::WorldIndex::build(&lo, &schema);
        let nav = NavGraph::default();
        let mut grid = PathGrids::default();
        super::nav4_tests::edge(&mut grid, door, goal, id);
        let mut q = PlannedPortalQueue::default();
        let mut planner = ExteriorTravel::default();
        let mut failed = None;
        let mut params = PathParams {
            refused_doors: vec![id + 99],
            ..default()
        };
        let mut plan = |planner: &mut ExteriorTravel,
                        q: &mut PlannedPortalQueue,
                        params: &PathParams,
                        grid: &PathGrids| {
            for _ in 0..128 {
                let r = planner.plan(
                    q,
                    Hybrid,
                    &lo,
                    &schema,
                    &index,
                    grid,
                    start,
                    goal,
                    params,
                    &nav,
                    &mut phys,
                    &[],
                    &mut failed,
                );
                if !matches!(
                    r,
                    Err(RouteFailure::Pending("regional search" | "regional price"))
                ) {
                    return r;
                }
            }
            panic!("topology did not settle")
        };
        let initial = plan(&mut planner, &mut q, &params, &grid);
        assert!(
            matches!(
                initial,
                Err(RouteFailure::Pending(_)) | Ok(RouteProgress::Frontier { .. })
            ),
            "{initial:?}"
        );
        assert_eq!(q.next_step().unwrap().door.door, id);
        params.refused_doors.push(id);
        assert!(matches!(
            plan(&mut planner, &mut q, &params, &grid),
            Err(RouteFailure::Blocked { .. } | RouteFailure::NoTransition { .. })
        ));
        params.refused_doors.pop();
        assert!(matches!(
            plan(&mut default(), &mut default(), &params, &default()),
            Err(RouteFailure::NoTransition { .. } | RouteFailure::Blocked { .. })
        ));
    }
}

#[test]
fn t151e_distant_exit() {
    use fnv_nav::pathgrid::SubSpaceVolume;
    for (world, label, mode) in [(73, "Tal", Hybrid), (96, "Passage", RuntimeNavMesh)] {
        let (mut phys, mut start, mut goal) = super::nav3_tests::field(8800.);
        phys.worldspace = world;
        start.space = Space::World(world);
        goal.space = start.space;
        let files = [super::nav3_tests::plugin(world, label, false, 4)];
        let lo = fnv_esm::LoadOrder::new(&files).unwrap();
        let schema = fnv_esm::Schema::load_dir(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../schemas/oblivion"
        ))
        .unwrap();
        let index = fnv_world::WorldIndex::build(&lo, &schema);
        let nav = NavGraph::default();
        let a = [3240., 2048., 1.];
        let b = [3560., 2048., 1.];
        let mut grid = super::nav2_tests::graph(start.space, vec![a, b], vec![vec![1], vec![]]);
        grid.add_subspace(SubSpaceVolume::axis_aligned(
            world + 500,
            start.space,
            [1700., 2048., 0.],
            [1700., 1100., 360.],
        ));
        let mut q = PlannedPortalQueue::default();
        let mut planner = ExteriorTravel::default();
        let mut count = 0;
        for _ in 0..150 {
            let result = planner.plan(
                &mut q,
                mode,
                &lo,
                &schema,
                &index,
                &grid,
                start,
                goal,
                &default(),
                &nav,
                &mut phys,
                &[],
                &mut None,
            );
            if matches!(result, Err(RouteFailure::Pending(_))) {
                continue;
            }
            let Ok(RouteProgress::Frontier {
                path,
                objective,
                destination,
            }) = result
            else {
                panic!("{result:?}")
            };
            assert_eq!(destination, goal);
            assert_ne!(objective, goal);
            count += 1;
            assert!(super::nav3_tests::follow_join(
                &mut phys,
                path,
                &planner,
                grid.subspaces_in(start.space),
                16.
            ));
            start.pos = phys.player.as_ref().unwrap().feet;
            assert_eq!(planner.land_arrival(start), Some(true));
            if grid.subspace_at(start).is_none() {
                break;
            }
            // Fresh transient state from the observed landing.
            planner = default();
            q = default();
        }
        assert_eq!(grid.subspace_at(start), None);
        assert!(count >= 2 && distance(start.pos, b) < 20.);
    }
}
