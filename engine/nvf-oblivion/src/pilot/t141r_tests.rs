use super::*;
use fnv_nav::{NavGraph, pathgrid::PathGrids};
#[test]
fn t141r_installed_exterior_routes() {
    let Ok(root) = std::env::var("NVF_OBLIVION_DATA") else {
        return;
    };
    let data = crate::test_fixtures::data_dir(&root);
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

    use fnv_nav::Space::{Interior, World};
    let mut failures = Vec::new();
    for (world, pos, dest, to) in [
        (
            232776,
            [-186740.55, -38757.527, 543.9936],
            Interior(198865),
            [340.18298, 287.33536, 0.],
        ),
        (
            60,
            [113498.32, -95963.086, 2980.8452],
            World(60),
            [124839.18, -83319.234, 5893.0986],
        ),
        (
            60,
            [113494.36, -95963.086, 2974.5942],
            World(60),
            [119192.164, -84465.05, 4453.7485],
        ),
        (
            60,
            [113494.22, -95970.08, 2974.3784],
            World(60),
            [125078., -85678.31, 6036.291],
        ),
        (
            60,
            [124767.95, -83257.164, 5897.888],
            Interior(181615),
            [-894.12134, 942.9511, 24.250837],
        ),
        (
            115484,
            [123569.53, 95428.2, 7180.9644],
            Interior(151601),
            [4378.0703, 497.94147, 6175.3135],
        ),
    ] {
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
        let params = fnv_nav::PathParams {
            opens_doors: true,
            max_expanded: 5000,
            ..default()
        };
        let mut cache = crate::navmesh::OblivionRuntimeNavCache::default();
        assert!(phys.world.fixed_bounds().is_some() && phys.ready_at(pos));
        let raw = route(&grid, start, goal, &params, &nav)
            .expect("field route must exist before validation");
        assert_eq!(raw.end(), Some(to));
        let result = route_for_mode_with_portal_queue(
            &mut Default::default(),
            crate::nav::OblivionNavMode::Hybrid,
            &grid,
            start,
            goal,
            &params,
            &nav,
            &mut phys,
            Some(&mut cache),
            &[],
            &mut None,
        );
        match result {
            Ok((path, _)) => {
                assert_eq!(path.end(), Some(to));
                assert_eq!(path.legs.last().unwrap().space, dest);
                if matches!(dest, Interior(_)) {
                    assert!(path.legs[0].door.is_some());
                }
                eprintln!("Field route passed {start:?} -> {goal:?}");
            }
            Err(e) => failures.push((world, to, e)),
        }
    }
    assert!(failures.is_empty(), "{failures:?}");
}

#[test]
fn t141r_only_enabled_directed_road_grades_can_defer_collision() {
    use fnv_world::pathgrid::{PathGrid, PathGridPoint};
    use nvf_play::phys::cells::PhysCell;

    let space = Space::World(888);
    let a = [3900., 200., 0.];
    let b = [4412., 200., 96.];
    let cliff = [4450., 200., 386.];
    let road = |enabled| {
        let grid = PathGrid {
            cell: 17,
            form_id: 23,
            points: [a, b, cliff]
                .map(|pos| PathGridPoint {
                    pos,
                    connection_count: 1,
                    auto_generated: false,
                    enabled: pos != b || enabled,
                })
                .to_vec(),
            adjacency: vec![vec![1], vec![2], vec![]],
            inter_cell: vec![],
            ref_links: vec![],
        };
        PathGrids::assemble(std::collections::BTreeMap::from([(17, grid)]), |_| {
            Some(space)
        })
    };
    let grid = road(true);
    let valid = |grid: &PathGrids, phys: Option<&mut PhysState>, start, end| {
        crate::steering::verified_exterior_links(
            phys,
            start,
            &[end],
            end,
            &[],
            &[],
            Some((grid, space)),
        )
    };
    assert!(valid(&grid, None, a, b));
    assert!(!valid(&grid, None, b, a));
    assert!(!valid(&grid, None, b, cliff));
    assert!(!valid(&grid, None, a, [4413., 200., 96.]));
    assert!(!valid(&road(false), None, a, b));

    let mut phys = scene();
    assert!(
        phys.world
            .add_static_box(44, [4200., 200., 100.], [10., 200., 150.])
    );
    phys.world.update_queries();
    phys.cells.insert(PhysCell::Exterior(0, 0), default());
    assert!(valid(&grid, Some(&mut phys), a, b));
    phys.cells.insert(PhysCell::Exterior(1, 0), default());
    assert!(!valid(&grid, Some(&mut phys), a, b));
}

#[test]
fn t141r_unloaded_exterior_goal_snap_defers_only_gentle_unloaded_same_layer() {
    use fnv_nav::pathgrid::SubSpaceVolume;
    use nvf_play::phys::cells::PhysCell;

    let space = Space::World(888);
    let room = Space::Interior(889);
    let mut grid = PathGrids::default();
    let anchor = [5000., 0., 0.];
    let gentle_goal = [5880., 0., 125.]; // 880u run, 125u rise (~8.1 deg)
    let steep_cliff = [5040., 0., 120.]; // 40u run, 120u rise (~71.6 deg)
    let tall_balcony = [5880., 0., 290.]; // 290u rise (> 128u layer band)
    let too_far = [6200., 0., 80.]; // 1200u run (> SHORTCUT_RANGE)
    let elevated_door = [5140., 0., 135.]; // 140u run, 135u rise with ground XTEL landing
    let balcony_door = [5140., 0., 220.]; // 140u run, 220u rise with balcony XTEL landing
    let low_balcony_door = [5140., 0., 120.]; // 140u run, 120u rise (40.6 deg <= 47 deg, <= 128u), balcony XTEL landing
    let low_elevated_door = [5140., -10., 120.]; // 140u run, 120u rise, ground XTEL landing
    let same_geom_hillside = [5140., 10., 120.]; // non-door hillside at identical 140u run / 120u rise

    // Register reciprocal XTEL pairs for all test doors.
    let room_pos = Place { space: room, pos: [0., 0., 0.] };
    for (id, pivot, land_z) in [
        (0x101, elevated_door, 0.),
        (0x201, balcony_door, 220.),
        (0x301, low_balcony_door, 120.),
        (0x401, low_elevated_door, 0.),
    ] {
        let ext_pos = Place { space, pos: pivot };
        grid.connect(
            ext_pos,
            room_pos,
            fnv_nav::graph::DoorEdge {
                door: id,
                to_door: id + 1,
                arrival: room_pos.pos,
                arrival_heading: 0.,
                to: 0,
                door_at: Some(pivot),
            },
        );
        grid.connect(
            room_pos,
            ext_pos,
            fnv_nav::graph::DoorEdge {
                door: id + 1,
                to_door: id,
                arrival: [5060., 0., land_z],
                arrival_heading: 0.,
                to: 0,
                door_at: Some(room_pos.pos),
            },
        );
    }

    // Empty-cell physics stub must fail closed (never weaken synthetic tests).
    let mut phys = scene();
    assert!(!crate::steering::deferred_unloaded_goal_snap(
        &phys, &grid, space, anchor, gentle_goal, &[],
    ));

    // Populated exterior scene with only (0, 0) loaded: (1, 0) is genuinely unloaded.
    phys.cells.insert(PhysCell::Exterior(0, 0), default());
    assert!(crate::steering::deferred_unloaded_goal_snap(
        &phys, &grid, space, anchor, gentle_goal, &[],
    ));
    assert!(crate::steering::deferred_unloaded_goal_snap(
        &phys, &grid, space, anchor, elevated_door, &[],
    ));
    assert!(crate::steering::deferred_unloaded_goal_snap(
        &phys, &grid, space, anchor, low_elevated_door, &[],
    ));
    assert!(crate::steering::deferred_unloaded_goal_snap(
        &phys, &grid, space, anchor, same_geom_hillside, &[],
    ));
    assert!(!crate::steering::deferred_unloaded_goal_snap(
        &phys, &grid, space, anchor, balcony_door, &[],
    ));
    assert!(!crate::steering::deferred_unloaded_goal_snap(
        &phys, &grid, space, anchor, low_balcony_door, &[],
    ));
    assert!(!crate::steering::deferred_unloaded_goal_snap(
        &phys, &grid, space, anchor, steep_cliff, &[],
    ));
    assert!(!crate::steering::deferred_unloaded_goal_snap(
        &phys, &grid, space, anchor, tall_balcony, &[],
    ));
    assert!(!crate::steering::deferred_unloaded_goal_snap(
        &phys, &grid, space, anchor, too_far, &[],
    ));

    // Crossing an SBSP boundary must stay refused even when unloaded.
    let sub = SubSpaceVolume::from_placement(
        1,
        space,
        [5000., 0., 0.],
        [400., 400., 400.],
        [0.; 3],
        1.,
    );
    assert!(!crate::steering::deferred_unloaded_goal_snap(
        &phys, &grid, space, anchor, gentle_goal, &[sub],
    ));

    // Once the goal cell loads, live collision must take over (never defer).
    phys.cells.insert(PhysCell::Exterior(1, 0), default());
    assert!(!crate::steering::deferred_unloaded_goal_snap(
        &phys, &grid, space, anchor, gentle_goal, &[],
    ));
    assert!(!crate::steering::deferred_unloaded_goal_snap(
        &phys, &grid, space, anchor, elevated_door, &[],
    ));
}
