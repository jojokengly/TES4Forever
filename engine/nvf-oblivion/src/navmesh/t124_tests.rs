use super::*;
use nvf_play::phys::PhysState;
#[test]
fn t124_installed_routes() {
    let Ok(root) = std::env::var("NVF_OBLIVION_DATA") else {
        return;
    };
    let data = std::path::Path::new(&root).join("Data");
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
    let mut sim = nvf_play::sim::SimState::new_with_mod_roots(lo, schema, index, &[]);

    use crate::nav::OblivionNavMode::Hybrid;

    use fnv_sim::FormId;
    use nvf_play::phys::cells::PhysCell;

    let mut sc = nvf_play::script::ScriptState::over_plugins(plugins);
    let g = &mut sc.rt.as_mut().unwrap().game;
    g.cfg.answer_ok_boxes = true;
    let raw = fnv_world::pathgrid::PathGrid::from_load_order(lo);
    for (cell, world, pos) in [
        (0, 60, [-5321.816, 70811.33, -102.595375]),
        (139912, 0, [1437.3455, 6507.9727, -1055.3]),
        (0, 180487, [36478.27, 49907.973, 3172.7002]),
    ] {
        let space = if world == 0 {
            Space::Interior(cell)
        } else {
            Space::World(world)
        };
        let mut phys = PhysState::default();
        phys.world =
            nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(default()));
        let play = nvf_play::PlayData {
            lo,
            schema,
            index,
            world,
            interior: (world == 0).then_some(cell),
            eye: pos,
            heading_deg: 0.,
            pitch_deg: 0.,
            auto_walk: 0.,
            start_at_cell_spot: false,
            packages: false,
        };
        let ctx = nvf_play::phys::LoadCtx {
            d: &play,
            sim: &sim,
            data: Some(&assets),
        };
        if world == 0 {
            phys.reset(nvf_play::phys::cells::Space::Interior(cell));
            phys.load(&ctx, PhysCell::Interior(cell));
        } else {
            phys.set_world(&play, world);
            let (x, y) = fnv_world::cell_of(pos[0], pos[1]);
            for gx in x - 1..=x + 1 + if world == 60 { 1 } else { 0 } {
                for gy in y - 1..=y + 1 {
                    phys.load(&ctx, PhysCell::Exterior(gx, gy));
                }
            }
        }
        phys.world.update_queries();
        let mut cache = OblivionRuntimeNavCache::default();
        let start = Place { space, pos };

        phys.player = Some(phys.world.add_character(0, default(), pos));
        let params = PathParams {
            max_expanded: 5000,
            ..default()
        };
        let pl = |pos| Place { pos, space };
        if world == 60 {
            for id in [0xa0c9, 0xa0c7, 0xa0cb, 0xa0cc, 0xa0c8] {
                let to = sim.refs.get(FormId(id)).unwrap().pos;
                let projection = aquatic_goal(&mut phys, &grid, pl(to));
                let goal = projection.expect("loaded water or supported shoal");
                let (walk, _) = crate::pilot::route_for_mode(
                    Hybrid,
                    &grid,
                    start,
                    goal,
                    &params,
                    &nav,
                    &mut phys,
                    Some(&mut cache),
                    &[],
                )
                .unwrap();
                assert!(walk.length > 0.);
                if id == 0xa0c9 {
                    assert!(goal.pos[2] > 0.);
                } else {
                    assert!(submerged(&phys, start, goal));
                }
            }
        } else if world == 0 {
            let actor = FormId(0x17734);
            let quest = FormId(0x2466e);
            g.start_quest(quest);
            g.set_stage(quest, 50);
            let target = [2880., 6561., -1184.];
            for (id, from) in [
                (actor, [3073.2722, 6979.6245, -992.]),
                (FormId(0x1774a), [3361.5938, 6728.276, -992.]),
            ] {
                let pkg = g.select_package(id);
                let allow = pkg
                    .and_then(|p| g.package_def(&p))
                    .is_some_and(|d| d.has(fnv_game::package::flags::ALLOW_FALLS));
                assert!(allow);
                let reached = crate::ai::b192_tests::pursue(
                    &mut phys,
                    &grid,
                    &raw[&cell],
                    id,
                    FormId(0x32a16),
                    from,
                    target,
                    allow,
                    None,
                );
                assert!(dist(reached, target) < 100.);
                let local = PathParams {
                    doors: false,
                    ..params.clone()
                };
                assert!(grid.route(start, pl(from), &local, &nav).is_err());
            }
            let id = FormId(0x226a2);
            let to = sim.refs.get(id).unwrap();
            let peer = to.teleport.unwrap().door;
            let landing = sim.refs.get(peer).unwrap().teleport.unwrap().pos;
            let goal = pl(to.pos);
            let endpoint =
                load_door_approach(&sim.world, &mut phys, &grid, start, goal, id).unwrap();
            assert!(dist(endpoint.pos, landing) < 1.);
            let (path, _) = crate::pilot::route_for_mode(
                Hybrid,
                &grid,
                start,
                endpoint,
                &params,
                &nav,
                &mut phys,
                Some(&mut cache),
                &[],
            )
            .unwrap();
            let marker = sim.refs.get(FormId(0x1770b)).unwrap().pos;
            // The nearby upper wall is not a shortcut to the lower passage.
            assert!(path.length > 5000.);
            assert!(dist(*path.legs[0].points.last().unwrap(), landing) < 1.);
            let (escort, _) = crate::pilot::route_for_mode(
                Hybrid,
                &grid,
                start,
                pl(marker),
                &params,
                &nav,
                &mut phys,
                Some(&mut cache),
                &[],
            )
            .unwrap();
            assert!(dist(*escort.legs[0].points.last().unwrap(), marker) < 1.);
            sim.world.set_enabled(peer, false).unwrap();
            assert!(load_door_approach(&sim.world, &mut phys, &grid, start, goal, id).is_none());
        } else {
            let id = FormId(0x2c40c);
            let door = pl(sim.refs.get(id).unwrap().pos);
            let endpoint =
                load_door_approach(&sim.world, &mut phys, &grid, start, door, id).unwrap();
            let (path, _) = crate::pilot::route_for_mode(
                Hybrid,
                &grid,
                start,
                endpoint,
                &params,
                &nav,
                &mut phys,
                Some(&mut cache),
                &[],
            )
            .unwrap();
            let stop = path.legs[0].door_stops.first().unwrap().door;
            assert_eq!(stop, 0x6ee2a);
            let denied = PathParams {
                refused_doors: vec![stop],
                ..params.clone()
            };
            assert!(hinge_route(&mut phys, &grid, &nav, start, endpoint.pos, &denied).is_none());
            nav.disabled_doors.insert(stop);
            assert!(hinge_route(&mut phys, &grid, &nav, start, endpoint.pos, &params).is_none());
        }
    }
}

#[test]
fn t124_swim_requires_a_loaded_clear_column() {
    use nvf_play::phys::cells::PhysCell;
    for world in [99, 885] {
        let mut phys = PhysState::default();
        phys.world =
            nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(default()));
        phys.worldspace = world;
        let grid = PathGrids::default();
        let start = Place {
            space: Space::World(world),
            pos: [112., 148., -208.],
        };
        phys.player = Some(phys.world.add_character(0, default(), start.pos));
        phys.world
            .set_water(fnv_phys::WaterArea::Exterior(0, 0), Some(0.));
        phys.world.update_queries();
        assert!(swimmer_start(&mut phys, &grid, start).is_none());
        phys.cells.insert(PhysCell::Exterior(0, 0), default());
        assert!(swimmer_start(&mut phys, &grid, start).unwrap().pos[2] > start.pos[2]);
        let goal = Place {
            pos: [456., 500., 120.],
            ..start
        };
        assert!(aquatic_goal(&mut phys, &grid, goal).is_some());
        phys.world
            .add_static_box(21, [112., 148., -40.], [96., 96., 8.]);
        phys.world.update_queries();
        assert!(swimmer_start(&mut phys, &grid, start).is_none());
        assert!(aquatic_goal(&mut phys, &grid, goal).is_none());
        phys.world
            .set_water(fnv_phys::WaterArea::Exterior(0, 0), None);
        assert!(swimmer_start(&mut phys, &grid, start).is_none());
    }
}
