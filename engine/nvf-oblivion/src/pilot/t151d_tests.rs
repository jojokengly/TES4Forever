use super::*;
use crate::nav::OblivionNavMode::Hybrid;
use fnv_nav::{NavGraph, PathGrids, PathParams};
#[test]
fn t151d_installed_chair_frontier() {
    let Some(root) = std::env::var_os("NVF_OBLIVION_DATA") else {
        return;
    };
    let mut dir = std::path::PathBuf::from(root);
    if !dir.join("Oblivion.esm").exists() {
        dir.push("Data");
    }
    nvf_assets::data::set_oblivion_game(true);
    let schemas = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    let names = ["Oblivion.esm", "DLCShiveringIsles.esp"];
    let files = Box::leak(Box::new(
        names.map(|n| fnv_esm::Plugin::open(&dir.join(n)).unwrap()),
    ));
    let lo = Box::leak(Box::new(fnv_esm::LoadOrder::new(files).unwrap()));
    let schema = Box::leak(Box::new(
        fnv_esm::Schema::load_dir(schemas.join("oblivion")).unwrap(),
    ));
    let index = Box::leak(Box::new(fnv_world::WorldIndex::build(lo, schema)));
    let assets =
        nvf_assets::GameData::open_for_plugins(&dir, &names, &schemas.join("nif")).unwrap();
    let sim = nvf_play::sim::SimState::new_with_mod_roots(lo, schema, index, &[]);
    let mut sc = ScriptState::over_plugins(files);
    let chair = FormId(0x5c401);
    let pc = FormId::PLAYER_REF;
    let cell = sim.refs.get(chair).unwrap().cell.unwrap();
    let world = sim.refs.world_of(cell).unwrap().0;
    let feet = [-54762.4, -9109.79, 3163.4895];
    let play = nvf_play::PlayData {
        lo,
        schema,
        index,
        world,
        eye: feet,
        interior: None,
        heading_deg: 0.,
        pitch_deg: 0.,
        auto_walk: 0.,
        start_at_cell_spot: false,
        packages: false,
    };
    let mut phys = PhysState::default();
    phys.set_world(&play, world);
    let ctx = nvf_play::phys::LoadCtx {
        d: &play,
        sim: &sim,
        data: Some(&assets),
    };
    phys.load(&ctx, nvf_play::phys::cells::PhysCell::Exterior(-14, -3));
    let g = &mut sc.rt.as_mut().unwrap().game;
    let mut nav = NavGraph::default();
    let grid = PathGrids::load(lo, schema, index, &mut nav);
    let id = chair;
    let space = Space::World(world);
    let here = Place { space, pos: feet };
    let goal = Place {
        space,
        pos: sim.refs.get(id).unwrap().pos,
    };
    g.set_actor_place(pc, Some(cell), feet, 0.).unwrap();
    phys.player = Some(phys.world.add_character(0, default(), feet));
    phys.player.as_mut().unwrap().grounded = true;
    phys.world.update_queries();
    let eye = (Vec3::from(feet) + Vec3::Z * 112.).to_array();
    let mut cache = crate::navmesh::OblivionRuntimeNavCache::default();
    let params = PathParams {
        opens_doors: true,
        max_expanded: 5000,
        ..default()
    };
    let raw = route_with_portal_queue(
        &mut default(),
        Hybrid,
        index,
        &grid,
        here,
        goal,
        &params,
        &nav,
        &mut phys,
        Some(&mut cache),
        &[],
        &mut None,
    );
    let probe = target_reach_probe(g, id, feet, 100.);
    eprintln!(
        "raw={raw:?} probe={probe:?} box={:?} visible={}",
        phys.world.ref_collision_box(id.0),
        has_surface(&mut phys, id, eye, None)
    );
    assert!(matches!(raw, Err(RouteFailure::Blocked { .. })));
    assert!(
        surface_stance(&mut phys, &grid, here, goal, id, eye, None, false),
        "no independent chair interaction proof at the frontier"
    );
    assert!(g.present(id));
    assert!(seat_target(Hybrid, &sim, g, id));
    for mode in [
        crate::nav::OblivionNavMode::ClassicPgrd,
        crate::nav::OblivionNavMode::RuntimeNavMesh,
    ] {
        assert!(!seat_target(mode, &sim, g, id));
    }
    assert!(!seat_target(Hybrid, &sim, g, FormId(u32::MAX)));
    let initial = Place {
        pos: [-54605., -9115., 3163.],
        ..here
    };
    let mut queue = PlannedPortalQueue::default();
    let (progress, _) = route_with_portal_queue(
        &mut queue,
        Hybrid,
        index,
        &grid,
        initial,
        goal,
        &params,
        &nav,
        &mut phys,
        Some(&mut cache),
        &[],
        &mut None,
    )
    .unwrap();
    assert_eq!(queue.frontier_radius(), Some(16.));
    let mut run = Traversal::default();
    run.install(initial, goal, progress, true);
    assert!(!surface_handoff(&queue, false, true));
    // A cold request has no prior queue or acknowledgement.
    use fnv_game::snapshot_serde::{snapshot_from_slice, snapshot_to_vec};
    let snap = snapshot_from_slice(&snapshot_to_vec(&g.snapshot()).unwrap()).unwrap();
    let restored = fnv_sim::World::restore(g.world.forms, g.world.placed, &snap.sim).unwrap();
    let cold = fnv_game::Game::restore(g.data, restored, g.cfg.clone(), &snap).unwrap();
    let fresh = Place {
        space,
        pos: cold.world.peek(pc).unwrap().pos,
    };
    assert_eq!(fresh, here);
    assert!(cold.furniture_use(pc).is_none());
    assert!(surface_handoff(
        &default(),
        false,
        surface_stance(&mut phys, &grid, fresh, goal, id, eye, None, false)
    ));
    let ack = run.acknowledge(here, goal, &queue, None);
    assert!(surface_handoff(
        &queue,
        ack,
        surface_stance(&mut phys, &grid, here, goal, id, eye, None, false)
    ));
    assert!(!surface_handoff(&queue, ack, false));
    queue.waiting_link = Some(1);
    assert!(!surface_handoff(&queue, ack, true));
    queue.waiting_link = None;
    queue.pending_dive = Some(goal);
    assert!(!surface_handoff(&queue, ack, true));
    let path = seat_path(
        &mut phys,
        &grid,
        &nav,
        &params,
        initial,
        goal,
        id,
        [-54605., -9115., 3275.],
        None,
        &mut cache,
    )
    .expect("connected stand");
    assert_ne!(path.end(), Some(goal.pos));
    phys.world.remove_character(phys.player.take().unwrap());
    phys.player = Some(phys.world.add_character(0, default(), initial.pos));
    phys.world.update_queries();
    assert!(super::t147c_tests::walk_to_pick(
        &mut phys,
        path.clone(),
        60,
        id
    ));
    let follower = fnv_nav::Follower::new(path);
    assert_eq!(
        PlannedPortalQueue::default().walk_goal_radius(&follower, follower.destination(), 100.),
        4.
    );

    // Cold and already-baked routes must admit the first walking leg
    // after the held body has left the chair and the animated walls move.
    let root = [-54729.73, -9197.059, 3165.7178];
    let waypoint = [-54777.043, -9113.602, 3162.];
    let mut warm = crate::navmesh::OblivionRuntimeNavCache::default();
    assert!(warm.ensure_baked(space, root, waypoint, &mut phys, &[]).is_some());
    phys.pose_animated(None, |r| (r == 0x5c3b2).then_some("Forward"));
    phys.world.update_queries();
    let wall = phys.world.ref_collision_box(0x5c3b2).unwrap();
    assert!(wall.1[2] < waypoint[2]);
    let reference = sim.refs.get(chair).unwrap();
    use fnv_actor::furniture as furn;
    let record = furn::furniture(lo, schema, &mut default()).into_iter()
        .find(|r| r.id == reference.base).unwrap();
    let bytes = assets.read(record.model.as_deref().unwrap()).unwrap();
    let file = fnv_nif::file::NifFile::parse(&bytes, Some(&assets.schema)).unwrap();
    let dec = fnv_nif::scene::Decoded::new(&file, &bytes, &assets.schema);
    let points = furn::entry_points(&furn::markers(&file, &dec), reference.pos, reference.rot[2], 1.);
    let saved = fnv_game::game::FurnitureUse { reference: chair, marker_id: 12, state: furn::state::ON };
    let mut gate = nvf_play::furniture::Departure::default();
    let mut seat = nvf_play::furniture::PlayerSeat {
        on: Some(chair.0), hold: Some(root), seated: true, ..default()
    };
    let mut usage = furn::Use::begin(chair, record.id, points[1], 0.5);
    assert_eq!(usage.advance(0.5), Some(furn::UseEvent::GotOn));
    assert_eq!(gate.pending(&mut seat, Some(saved), 0., false, |_| panic!()), Ok(true));
    assert!(seat.leave && usage.leave());
    usage.begin_leaving(0.5);
    seat.getting_off = true;
    let leaving = fnv_game::game::FurnitureUse { state: usage.state(), ..saved };
    assert_eq!(gate.pending(&mut seat, Some(leaving), 0.2, false, |_| panic!()), Ok(true));
    assert_eq!(usage.advance(0.5), Some(furn::UseEvent::GotOff));
    let exit = nvf_play::player::safe::chair_exit(&mut phys, root, saved, &record, &points, |pos| {
        grid.segment_respects_subspaces_places(Place {space,pos:root}, Place {space,pos})
    }).unwrap();
    phys.place_player(exit, 4., 8.).unwrap();
    assert_eq!(gate.pending(&mut default(), None, 0.5, false, |id| {
        nvf_play::player::safe::stand(&mut phys, exit, Some(id)).is_some()
    }), Ok(false));
    let destination = Place {space, pos: [-40783.66, -1940.7479, 44.060303]};
    for cache in [&mut warm, &mut crate::navmesh::OblivionRuntimeNavCache::default()] {
        let result = route_with_portal_queue(&mut default(), Hybrid, index, &grid,
            Place {space, pos:exit}, destination, &params, &nav, &mut phys,
            Some(cache), &[], &mut None);
        assert!(result.is_ok(), "exit {exit:?} route {result:?}");
    }
}

#[test]
fn t151d_bench_stance_is_independent_of_the_pivot() {
    use nvf_play::phys::cells::{PhysCell, Space as Loaded};
    for (world, rotate) in [(813, false), (8821, true)] {
        let mut phys = scene();
        phys.reset(Loaded::Exterior);
        phys.worldspace = world;
        phys.cells.insert(PhysCell::Exterior(0, 0), default());
        let space = Space::World(world);
        let xy = |x: f32, y: f32, z: f32| {
            if rotate {
                [2200. - y, 1700. + x, z]
            } else {
                [800. + x, 800. + y, z]
            }
        };
        let size = |x, y, z| if rotate { [y, x, z] } else { [x, y, z] };
        let id = FormId(world + 1);
        let here = Place {
            space,
            pos: xy(-96., 0., 1.),
        };
        let goal = Place {
            space,
            pos: xy(0., 0., 44.),
        };
        let eye = xy(-96., 0., 113.);
        let mut body = phys.world.add_character(0, default(), here.pos);
        body.grounded = true;
        phys.player = Some(body);
        let grid = PathGrids::default();
        let check = |ph: &mut PhysState, grid: &PathGrids| {
            ph.world.update_queries();
            surface_stance(ph, grid, here, goal, id, eye, None, false)
        };
        assert!(!check(&mut phys, &grid));
        assert!(phys
            .world
            .add_static_box(id.0, goal.pos, size(20., 55., 44.)));
        assert!(!check(&mut phys, &grid));
        assert!(phys
            .world
            .add_static_box(world + 2, xy(0., 0., -6.), [640., 640., 6.]));
        assert!(check(&mut phys, &grid));
        let mut partition = PathGrids::default();
        partition.add_subspace(fnv_nav::pathgrid::SubSpaceVolume::axis_aligned(
            world + 4,
            space,
            goal.pos,
            [45.; 3],
        ));
        assert!(!check(&mut phys, &partition));
        let mut cache = crate::navmesh::OblivionRuntimeNavCache::default();
        let from = Place {
            space,
            pos: xy(-350., 0., 1.),
        };
        let path = seat_path(
            &mut phys,
            &grid,
            &NavGraph::default(),
            &default(),
            from,
            goal,
            id,
            xy(-350., 0., 113.),
            None,
            &mut cache,
        )
        .expect("supported approach");
        assert_ne!(path.end(), Some(goal.pos));
        assert!(phys
            .world
            .add_static_box(world + 3, xy(-50., 0., 120.), size(5., 800., 130.)));
        assert!(!check(&mut phys, &grid));
        assert!(seat_path(
            &mut phys,
            &grid,
            &NavGraph::default(),
            &default(),
            from,
            goal,
            id,
            xy(-350., 0., 113.),
            None,
            &mut cache
        )
        .is_none());
    }
}
