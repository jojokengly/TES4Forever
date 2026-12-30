use super::*;
use fnv_nav::{NavGraph, PathGrids, PathParams};
use nvf_play::phys::cells::{PhysCell, Space as Loaded};

fn courtyard(world: u32, axis: usize, wall: bool) -> (PhysState, Place, Place, FormId, [f32; 3]) {
    let mut phys = scene();
    phys.reset(Loaded::Exterior);
    phys.worldspace = world;
    phys.cells.insert(PhysCell::Exterior(0, 0), default());
    let space = Space::World(world);
    let at = |x: f32, z: f32| {
        let mut p = [1660., 1660., z];
        p[axis] = x;
        p
    };
    let from = Place {
        space,
        pos: at(330., 1.),
    };
    let goal = Place {
        space,
        pos: at(2280., 90.),
    };
    let id = FormId(world + 2);
    phys.world
        .add_static_box(world + 1, [1800., 1800., -10.], [1800., 1800., 10.]);
    let mut half = [100., 100., 100.];
    half[axis] = 6.;
    phys.world.add_static_box(id.0, at(2280., 100.), half);
    if wall {
        let mut half = [4000., 4000., 400.];
        half[axis] = 12.;
        phys.world.add_static_box(world + 3, at(1100., 200.), half);
    }
    let mut c = phys.world.add_character(0, default(), from.pos);
    c.grounded = true;
    phys.player = Some(c);
    phys.world.update_queries();
    (phys, from, goal, id, at(2200., 1.))
}

#[test]
fn t160a_shared_frame_limit() {
    let (mut phys, from, goal, id, hint) = courtyard(5012, 0, true);
    let mut cache = crate::navmesh::OblivionRuntimeNavCache::default();
    let eye = [from.pos[0], from.pos[1], 113.];
    let start = std::time::Instant::now();
    let path = physical_path(
        &mut phys,
        &PathGrids::default(),
        &NavGraph::default(),
        &PathParams::default(),
        from,
        goal,
        id,
        eye,
        None,
        &mut cache.scoped_frame_bake_budget(0.),
        true,
        Some(hint),
    );
    eprintln!(
        "face elapsed={:?} deferrals={} bakes={} route={}",
        start.elapsed(),
        cache.total_budget_deferrals,
        cache.total_bakes,
        path.is_some()
    );
    assert!(path.is_none());
    assert_eq!(
        cache.total_budget_deferrals, 1,
        "stop on the first pending face"
    );
}

#[test]
fn t160a_cursor_resume_and_invalidate() {
    for (world, axis, label) in [(5810, 0, "Path"), (6800, 1, "Sentier")] {
        let (mut phys, from, goal, id, hint) = courtyard(world, axis, true);
        let base = super::t157a_tests::leaf(world, label, goal.pos, hint, true, false);
        let sc = ScriptState::over_plugins(&[base]);
        assert_eq!(
            door_hint(
                crate::nav::OblivionNavMode::Hybrid,
                &sc.rt.as_ref().unwrap().game.world,
                from.space,
                id
            ),
            Ok(Some(hint))
        );
        let mut state = DoorSearch::default();
        let mut travel = ExteriorTravel::default();
        let mut queue = PlannedPortalQueue::default();
        let grid = PathGrids::default();
        let nav = NavGraph::default();
        let mut params = PathParams::default();
        let eye = [from.pos[0], from.pos[1], 113.];
        let resumes = std::cell::Cell::new(0);
        let mut tick = |state: &mut DoorSearch, phys: &mut PhysState, goal, params: &PathParams| {
            let (result, _) = state.advance(
                &mut travel,
                &mut queue,
                &default(),
                &grid,
                &nav,
                phys,
                params,
                from,
                goal,
                goal,
                id,
                hint,
                eye,
                None,
                &[],
                |_, _, _| {
                    resumes.set(resumes.get() + 1);
                    Err(RouteFailure::Pending("LAND corridor"))
                },
            );
            assert!(
                matches!(result, Err(RouteFailure::Pending(_))),
                "{result:?}"
            );
            assert!(!crate::navmesh::planning_door());
            crate::navmesh::with_shared_nav_cache(|_| ());
            state.cursor().unwrap()
        };
        let mut last = (0, 0, 0, 0);
        for _ in 0..600 {
            let current = tick(&mut state, &mut phys, goal, &params);
            assert!(current.0 >= last.0 && current.0 - last.0 <= 4);
            assert!(current.1 >= last.1 && current.1 - last.1 <= 6);
            assert!(current.2 >= last.2 && current.2 - last.2 <= 1);
            last = current;
            if resumes.get() > 0 {
                break;
            }
        }
        assert_eq!(resumes.get(), 1);
        assert!(last.2 > 1);
        for _ in 0..5 {
            let now = tick(&mut state, &mut phys, goal, &params);
            assert_eq!((now.0, now.1, now.2), (last.0, last.1, last.2));
        }
        assert_eq!(resumes.get(), 6);
        let mut moved = goal;
        moved.pos[axis] += 3.;
        assert_eq!(tick(&mut state, &mut phys, moved, &params).3, 1);
        assert_eq!(tick(&mut state, &mut phys, moved, &params).3, 2);
        phys.player.as_mut().unwrap().params.radius += 1.;
        assert_eq!(tick(&mut state, &mut phys, moved, &params).3, 1);
        phys.travel_serial += 1;
        assert_eq!(tick(&mut state, &mut phys, moved, &params).3, 1);
        phys.world
            .set_water(fnv_phys::WaterArea::Exterior(0, 0), Some(-120.));
        assert_eq!(tick(&mut state, &mut phys, moved, &params).3, 1);
        params.keys.push(world + 10);
        assert_eq!(tick(&mut state, &mut phys, moved, &params).3, 1);
        phys.world.remove_ref(world + 3);
        phys.world.update_queries();
        assert_eq!(tick(&mut state, &mut phys, moved, &params).3, 1);
        phys.cells.clear();
        assert_eq!(tick(&mut state, &mut phys, moved, &params).3, 1);
        state.reset();
        assert!(state.cursor().is_none());
        phys.cells.insert(PhysCell::Exterior(0, 0), default());
        params.refused_doors.push(id.0);
        assert_eq!(tick(&mut state, &mut phys, goal, &params).0, 0);
    }
}

#[test]
fn t160a_scoped_transient_credits() {
    use crate::navmesh::*;
    door_frame(|| {
        assert!(!door_columns(40000));
        assert!(door_columns(320));
        assert!(!door_columns(900));
        assert!(door_climb() && door_climb() && !door_climb());
        assert_eq!(door_work(), (320, 2, 0));
    });
    assert!(door_columns(40000) && door_climb());
}

#[test]
fn t160a_land_resumes_without_restarting_faces() {
    use crate::nav::OblivionNavMode::Hybrid;
    let (mut phys, from, mut goal) = super::nav3_tests::field(18000.);
    let world = phys.worldspace;
    let files = [super::nav3_tests::plugin(world, "Transit", false, 8)];
    let schema = fnv_esm::Schema::load_dir(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../schemas/oblivion"
    ))
    .unwrap();
    let lo = fnv_esm::LoadOrder::new(&files).unwrap();
    let index = fnv_world::WorldIndex::build(&lo, &schema);
    let mut search = DoorSearch::default();
    let mut travel = ExteriorTravel::default();
    let mut queue = PlannedPortalQueue::default();
    let grid = PathGrids::default();
    let nav = NavGraph::default();
    let params = PathParams::default();
    let hint = goal.pos;
    goal.pos[2] += 89.;
    let mut resumed = 0;
    let mut progressed = false;
    for _ in 0..24 {
        let (result, local) = search.advance(
            &mut travel,
            &mut queue,
            &index,
            &grid,
            &nav,
            &mut phys,
            &params,
            from,
            goal,
            goal,
            FormId(world + 4),
            hint,
            [512., 2048., 115.5],
            None,
            &[],
            |planner, q, scene| {
                planner.plan(
                    q,
                    Hybrid,
                    &lo,
                    &schema,
                    &index,
                    &grid,
                    from,
                    goal,
                    &params,
                    &nav,
                    scene,
                    &[],
                    &mut None,
                )
            },
        );
        eprintln!(
            "land result={:?} local={local}",
            result.as_ref().map(|r| r.path().end())
        );
        if resumed > 0 {
            assert!(!local);
        }
        if !local && matches!(result, Err(RouteFailure::Pending(_))) {
            resumed += 1;
        }
        if !matches!(result, Err(RouteFailure::Pending(_))) {
            progressed = matches!(result, Ok(RouteProgress::Frontier { .. }));
            break;
        }
    }
    assert!(resumed > 1 && progressed);
}

#[test]
fn t160a_loaded_pick_and_cold_reset() {
    let (mut phys, from, goal, id, hint) = courtyard(2098, 1, false);
    let grid = PathGrids::default();
    let mut s = DoorSearch::default();
    let mut travel = ExteriorTravel::default();
    let mut queue = PlannedPortalQueue::default();
    for i in 0..50 {
        let (r, local) = s.advance(
            &mut travel,
            &mut queue,
            &default(),
            &grid,
            &default(),
            &mut phys,
            &default(),
            from,
            goal,
            goal,
            id,
            hint,
            [from.pos[0], from.pos[1], 113.],
            None,
            &[],
            |_, _, _| panic!("missed reachable door"),
        );
        assert!(local);
        if i == 3 {
            s = default();
            travel.clear();
            queue.clear();
            continue;
        }
        match r {
            Err(RouteFailure::Pending(_)) => {}
            Ok(RouteProgress::Complete(path)) => {
                assert!(s.cursor().is_none());
                assert!(super::t147c_tests::walk_to_pick(&mut phys, path, 60, id));
                return;
            }
            other => panic!("unexpected {other:?}"),
        }
    }
    panic!("unbounded search");
}

#[test]
fn t160a_resumed_bake_matches_full_mesh() {
    use fnv_nav::{RuntimeNavMesh, SurfaceHit};
    let space = Space::World(730);
    let (lo, hi) = ([-576., -228., -120.], [360., 250., 430.]);
    let config = fnv_nav::BakeConfig::default();
    let sample = |x: f32, y: f32, _: f32, _: f32| {
        let mut hits = vec![SurfaceHit::new(0., 1.)];
        if x > 0. && y < 128. {
            hits.push(SurfaceHit::new(230., 1.));
        }
        hits
    };
    let edge = |a: [f32; 3], b: [f32; 3]| a[0] < 90. || b[1] > 32.;
    let fits = |p: [f32; 3]| p[0].abs() > 40.;
    let full = RuntimeNavMesh::bake_with_clearance_and_doors(
        space,
        lo,
        hi,
        config,
        sample,
        edge,
        fits,
        &[],
    );
    let mut pending = RuntimeNavMesh::start_surface_bake(space, lo, hi, config);
    assert!(!pending.advance(&mut 0, sample, edge, fits));
    assert!(pending.finish().is_none());
    let mut job = RuntimeNavMesh::start_surface_bake(space, lo, hi, config);
    let mut visited = 0;
    let mut frames = 0;
    loop {
        frames += 1;
        assert!(frames < 4096);
        let mut budget = 31;
        let ready = job.advance(
            &mut budget,
            |x, y, z, h| {
                visited += 1;
                sample(x, y, z, h)
            },
            edge,
            fits,
        );
        if ready {
            break;
        }
        assert_eq!(budget, 0);
    }
    assert!(frames > 1);
    let resumed = job.finish().unwrap();
    assert_eq!(visited, full.column_count());
    assert_eq!(resumed.nodes(), full.nodes());
    for i in 0..full.nodes().len() {
        assert_eq!(resumed.edges_of(i), full.edges_of(i));
    }
}

#[test]
fn t160a_locked_retry_preserves_failure_and_yields() {
    let (mut ph, from, goal, id, hint) = courtyard(4098, 0, true);
    let grid = PathGrids::default();
    let mut state = DoorSearch::default();
    let mut travel = ExteriorTravel::default();
    let mut queue = PlannedPortalQueue::default();
    let mut params = PathParams::default();
    params.refused_doors.push(id.0);
    let calls = std::cell::Cell::new(0);
    let mut tick = |search: &mut DoorSearch| {
        search
            .advance(
                &mut travel,
                &mut queue,
                &default(),
                &grid,
                &default(),
                &mut ph,
                &params,
                from,
                goal,
                goal,
                id,
                hint,
                [330., 1660., 113.],
                None,
                &[],
                |_, _, _| {
                    calls.set(calls.get() + 1);
                    Err(RouteFailure::blocked("closed crossing", &[]))
                },
            )
            .0
    };
    assert!(matches!(tick(&mut state), Err(RouteFailure::Pending(_))));
    for _ in 0..3 {
        let err = tick(&mut state).unwrap_err();
        assert!(matches!(
            err,
            RouteFailure::Blocked {
                reason: "closed crossing",
                ..
            }
        ));
        let retry = state.locked_retry(|| {
            assert!(crate::navmesh::planning_door());
            Err(RouteFailure::Pending("tile"))
        });
        assert!(matches!(retry, Err(RouteFailure::Pending(_))));
        state.retry_pending(err);
    }
    assert_eq!(calls.get(), 1);
    assert!(!crate::navmesh::planning_door());
}
