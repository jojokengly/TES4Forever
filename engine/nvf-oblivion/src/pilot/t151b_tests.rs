use super::*;
use fnv_nav::{pathgrid::PathGrids, NavGraph};
#[test]
fn t151b_installed() {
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
    let mut results = vec![];
    for (world, pos, id) in [
        (60, [36125.25, 76288.73, 3172.7], 0x3b36a),
        (115482, [-194830.03, -30596.78, 520.96], 0x308d6),
    ] {
        crate::navmesh::clear_shared_nav_cache();
        let dest = World(world);
        let to = sim.refs.get(FormId(id)).unwrap().pos;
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

        let mut params = fnv_nav::PathParams {
            opens_doors: true,
            ..default()
        };
        let open = collect_openable_doors(game, &phys);
        exclude_unusable_oblivion_doors(&grid, &nav, game, start, goal, &[], &mut params);
        let mode = crate::nav::OblivionNavMode::Hybrid;
        let peer = sim.refs.get(FormId(id)).unwrap().teleport.map(|d| d.door.0);
        let locks = peer.and_then(|id| nav.door_locks.get(&id));
        eprintln!(
            "goal access={} approach={:?} peer={peer:?} key={:?} refused={} owned={}",
            frontier_accessible(&grid, &nav, goal, &params),
            crate::navmesh::load_door_approach(
                &sim.world,
                &mut phys,
                &grid,
                start,
                goal,
                FormId(id)
            ),
            locks.and_then(|l| l.key),
            params.refused_doors.contains(&id),
            params.owned_doors.contains(&id)
        );
        if let Some(key) = locks.and_then(|l| l.key) {
            assert!(!frontier_accessible(&grid, &nav, goal, &params));
            let mut keyed = params.clone();
            keyed.keys.push(key);
            assert!(frontier_accessible(&grid, &nav, goal, &keyed));
            assert!(!frontier_accessible(&grid, &nav, goal, &params));
        }
        let original = goal;
        let goal = crate::navmesh::load_door_approach(
            &sim.world,
            &mut phys,
            &grid,
            start,
            goal,
            FormId(id),
        )
        .unwrap_or(goal);
        eprintln!("stance {goal:?}");
        let mut queue = PlannedPortalQueue::default();
        let mut planner = ExteriorTravel::default();
        let mut from = start;
        eprintln!(
            "world={world} owner={:?} dest={:?} refused={}",
            grid.subspace_at(from),
            grid.subspace_at(goal),
            params.refused_doors.len()
        );
        let raw = grid.local_approach(from, goal, &params, &nav).unwrap();
        eprintln!(
            "seed {:?} {}",
            &raw.legs[0].points[..3],
            crate::steering::diagnose_los_walkable_failure(
                &mut phys,
                pos,
                raw.legs[0].points[1],
                &open
            )
        );
        let mut reached = false;
        let mut execution = Traversal::default();
        let mut seen = Vec::<Place>::new();
        for turn in 0..2000 {
            let result = planner.plan(
                &mut queue, mode, lo, schema, index, &grid, from, goal, &params, &nav, &mut phys,
                &open, &mut None,
            );
            let progress = match result {
                Err(RouteFailure::Pending(_)) => continue,
                Err(err) => {
                    eprintln!("{world} at {turn} {from:?} {err:?}");
                    break;
                }
                Ok(p) => p,
            };
            let complete = matches!(progress, RouteProgress::Complete(_));
            let path = execution.install(from, goal, progress, true);
            eprintln!(
                "{world} turn={turn} complete={complete} end={:?} points={}",
                path.end(),
                path.legs[0].points.len()
            );
            if world == 60 && grid.subspace_at(from).is_none() {
                assert!(!complete && queue.surface_frontier().is_some());
                assert!(grid.same_subspace_places(from, goal));
                reached = true;
                break;
            }
            assert!(
                !seen.iter().any(
                    |p| distance(p.pos, from.pos) < 32. && (p.pos[2] - from.pos[2]).abs() < 32.
                ),
                "recycled {from:?}"
            );
            seen.push(from);
            assert!(seen.len() < 16);
            let radius =
                queue.walk_goal_radius(&fnv_nav::Follower::new(path.clone()), Some(goal), 96.);
            if !super::nav3_tests::follow_join(
                &mut phys,
                path,
                &planner,
                grid.subspaces_in(from.space),
                radius,
            ) {
                break;
            }
            from.pos = phys.player.as_ref().unwrap().feet;
            if !complete {
                let landed = planner.land_arrival(from);
                assert_eq!(landed, Some(true));
                assert!(execution.acknowledge(from, goal, &queue, landed));
            }
            if complete {
                eprintln!(
                    "final feet {:?} to door {:?} visible={}",
                    from.pos,
                    original.pos,
                    crate::navmesh::first_hit_door(&mut phys, from.pos, original.pos, FormId(id))
                );
                let eye = [from.pos[0], from.pos[1], from.pos[2] + 112.];
                let samples = nvf_play::activate::aim::samples(&mut phys, None, id, eye, None);
                eprintln!("first-hit eye samples {}", samples.len());
                assert!(!frontier_accessible(&grid, &nav, original, &params));
                reached = !samples.is_empty() && distance(from.pos, goal.pos) <= 4.1;
                break;
            }
            if turn > 1000 && world != 60 {
                break;
            }
        }
        results.push((world, reached));
    }
    assert!(results.iter().all(|(_, ok)| *ok), "{results:?}");
}

// Physical join under a renamed, translated world and a rotated one-way gate.
#[test]
fn t151b_rotated_exit_policy() {
    use fnv_nav::pathgrid::SubSpaceVolume;
    use fnv_world::pathgrid::{PathGrid, PathGridPoint, PathGridRefLink};
    use nvf_play::phys::cells::{PhysCell, Space as Active};
    for (world, title, rotate) in [(73, "Strasse", false), (93, "Sortie", true)] {
        let files = [super::nav3_tests::plugin(world, title, false, 4)];
        let lo = fnv_esm::LoadOrder::new(&files).unwrap();
        let schema = fnv_esm::Schema::load_dir(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../schemas/oblivion"
        ))
        .unwrap();
        let index = fnv_world::WorldIndex::build(&lo, &schema);
        let at = |x: f32| Place {
            space: Space::World(world),
            pos: if rotate {
                [1760., 800. + x, 1.]
            } else {
                [512. + x, 2048., 1.]
            },
        };
        let start = at(0.);
        let goal = at(5000.);
        let points = [0., 240., 480., 710.]
            .into_iter()
            .map(|x| PathGridPoint {
                pos: at(x).pos,
                enabled: true,
                auto_generated: false,
                connection_count: 1,
            })
            .collect();
        let mut grid = PathGrids::assemble(
            std::collections::BTreeMap::from([(
                world,
                PathGrid {
                    cell: world,
                    form_id: world + 1,
                    points,
                    adjacency: vec![vec![1], vec![2], vec![3], vec![]],
                    inter_cell: vec![],
                    ref_links: vec![PathGridRefLink {
                        reference: world + 7,
                        points: vec![2],
                    }],
                },
            )]),
            |_| Some(start.space),
        );
        grid.add_subspace(SubSpaceVolume::from_placement(
            world + 2,
            start.space,
            at(100.).pos,
            [520., 360., 300.],
            [
                0.,
                0.,
                if rotate {
                    std::f32::consts::FRAC_PI_2
                } else {
                    0.
                },
            ],
            1.,
        ));
        let mut phys = scene();
        phys.reset(Active::Exterior);
        phys.worldspace = world;
        if let Some(c) = phys.player.take() {
            phys.world.remove_character(c);
        }
        phys.player = Some(phys.world.add_character(0, default(), start.pos));
        phys.cells.insert(PhysCell::Exterior(0, 0), default());
        assert!(phys
            .world
            .add_static_box(701, [1800., 1800., -25.], [1790., 1790., 25.]));
        phys.world.update_queries();
        let nav = NavGraph::default();
        let mut planner = ExteriorTravel::default();
        let mut queue = PlannedPortalQueue::default();
        let mut plan = |phys: &mut PhysState, grid: &PathGrids, mode| {
            for _ in 0..64 {
                let r = planner.plan(
                    &mut queue,
                    mode,
                    &lo,
                    &schema,
                    &index,
                    grid,
                    start,
                    goal,
                    &default(),
                    &nav,
                    phys,
                    &[],
                    &mut None,
                );
                if !matches!(r, Err(RouteFailure::Pending(_))) {
                    return r;
                }
            }
            panic!("unbounded")
        };
        use crate::nav::OblivionNavMode::{ClassicPgrd, Hybrid};
        let ordinary = plan(&mut phys, &grid, ClassicPgrd);
        assert!(!matches!(ordinary, Ok(RouteProgress::Frontier { .. })));
        grid.set_linked_points_enabled(world + 7, false);
        assert!(plan(&mut phys, &grid, Hybrid).is_err());
        grid.set_linked_points_enabled(world + 7, true);
        let RouteProgress::Frontier {
            path,
            objective,
            destination,
        } = plan(&mut phys, &grid, Hybrid).unwrap()
        else {
            panic!("no frontier")
        };
        assert_eq!(destination, goal);
        assert_eq!(grid.subspace_at(objective), None);
        assert!(distance(objective.pos, at(480.).pos) < 5.);
        assert_ne!(path.end(), Some(goal.pos));
        let [x, y, _] = at(360.).pos;
        assert!(phys
            .world
            .add_static_box(702, [x, y, 100.], [32., 32., 100.]));
        phys.world.update_queries();
        assert!(plan(&mut phys, &grid, Hybrid).is_err());
        assert!(phys.world.remove_ref(702));
        phys.world.update_queries();
        assert!(plan(&mut phys, &grid, Hybrid).is_ok());
        // A third volume between endpoints is not authorized by this edge.
        grid.add_subspace(SubSpaceVolume::axis_aligned(
            world + 9,
            start.space,
            at(390.).pos,
            [12., 12., 60.],
        ));
        assert!(plan(&mut phys, &grid, Hybrid).is_err());
    }
}

// Exercise join feedback without a LAND fallback hiding a rejected candidate.
#[test]
fn t151b_alt_join_requires_suffix_support_and_fresh_state() {
    use nvf_play::phys::cells::{PhysCell, Space as Active};
    for (world, rotated) in [(570, false), (760, true)] {
        crate::navmesh::clear_shared_nav_cache();
        let place = |x: f32| Place {
            space: Space::World(world),
            pos: if rotated {
                [1760., 800. + x, 1.]
            } else {
                [512. + x, 2048., 1.]
            },
        };
        let start = place(0.);
        let anchor = place(240.);
        let goal = place(900.);
        let graph =
            |edges| super::nav2_tests::graph(start.space, vec![anchor.pos, goal.pos], edges);
        let grid = graph(vec![vec![1], vec![]]);
        let reverse = graph(vec![vec![], vec![0]]);
        let mut phys = scene();
        phys.reset(Active::Exterior);
        phys.worldspace = world;
        if let Some(c) = phys.player.take() {
            phys.world.remove_character(c);
        }
        phys.player = Some(phys.world.add_character(0, default(), start.pos));
        phys.cells.insert(PhysCell::Exterior(0, 0), default());
        assert!(phys
            .world
            .add_static_box(90, [1800., 1800., -24.], [1799., 1799., 24.]));
        phys.world.update_queries();
        let nav = NavGraph::default();
        let mut joins = joins::Joins::default();
        let failure = RouteFailure::connector([start.pos, anchor.pos], RouteFailure::blocked("strict", &[]));
        let params = fnv_nav::PathParams {
            opens_doors: true,
            ..default()
        };
        let probe = |state: &mut joins::Joins,
                     phys: &mut PhysState,
                     g: &PathGrids,
                     dest,
                     params: &fnv_nav::PathParams| {
            for _ in 0..40 {
                match state.attempt(g, &nav, start, dest, params, phys, &failure) {
                    Err(RouteFailure::Pending(_)) => continue,
                    Err(RouteFailure::Blocked {
                        reason: "exterior join cycle",
                        ..
                    }) => return None,
                    r => return r.unwrap(),
                }
            }
            panic!("probe starved")
        };
        assert!(probe(&mut joins, &mut phys, &reverse, goal, &params).is_none());
        assert!(probe(&mut joins, &mut phys, &PathGrids::default(), goal, &params).is_none());
        let path = probe(&mut joins, &mut phys, &grid, goal, &params).unwrap();
        assert!(distance(path.end().unwrap(), anchor.pos) < 1.);
        assert!(joins.stalled());
        assert!(matches!(
            joins.attempt(&grid, &nav, start, goal, &params, &mut phys, &failure),
            Err(RouteFailure::Blocked {
                reason: "exterior join cycle",
                ..
            })
        ));
        assert!(probe(&mut joins, &mut phys, &grid, goal, &params).is_none());
        assert!(probe(&mut joins, &mut phys, &grid, place(910.), &params).is_some());
        assert_eq!(joins.arrived(start), Some(false));
        assert!(probe(&mut joins, &mut phys, &grid, place(910.), &params).is_none());
        // Cold navigation state has no pending transfer or false arrival.
        joins = default();
        assert_eq!(joins.arrived(anchor), None);
        assert!(probe(&mut joins, &mut phys, &grid, goal, &params).is_some());
        let [x, y, _] = place(120.).pos;
        let wall = if rotated {
            [1800., 12., 240.]
        } else {
            [12., 1800., 240.]
        };
        assert!(phys.world.add_static_box(91, [x, y, 120.], wall));
        phys.world.update_queries();
        let refused = fnv_nav::PathParams {
            refused_doors: vec![91],
            ..params.clone()
        };
        assert!(probe(&mut joins, &mut phys, &grid, goal, &refused).is_none());
        assert!(probe(&mut joins, &mut phys, &grid, goal, &params).is_none());
        assert!(phys.world.remove_ref(91));
        phys.world.update_queries();
        assert!(probe(&mut joins, &mut phys, &grid, goal, &params).is_some());
        phys.cells.clear();
        assert!(probe(&mut joins, &mut phys, &grid, goal, &params).is_none());
        phys.cells.insert(PhysCell::Exterior(0, 0), default());
        assert!(phys.world.remove_ref(90));
        phys.world.update_queries();
        assert!(probe(&mut joins, &mut phys, &grid, goal, &params).is_none());
        assert_eq!(phys.player.as_ref().unwrap().feet, start.pos);
    }
}
