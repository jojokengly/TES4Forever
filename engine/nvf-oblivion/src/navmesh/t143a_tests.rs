use super::*;
use nvf_play::phys::{cells::PhysCell, LoadCtx};

#[test]
fn t143a_installed_surface() {
    let Some(root) = std::env::var_os("NVF_OBLIVION_DATA") else {
        return;
    };
    use std::path::Path as FsPath;
    let dir = crate::test_fixtures::data_dir(&root);
    let schemas = FsPath::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    nvf_assets::data::set_oblivion_game(true);
    let names = ["Oblivion.esm", "DLCShiveringIsles.esp"];
    if !names[1..].iter().all(|name| dir.join(name).is_file()) {
        panic!("required DLC missing");
    }
    let plugins = Box::leak(
        names
            .iter()
            .map(|name| fnv_esm::Plugin::open(&dir.join(name)).unwrap())
            .collect::<Vec<_>>()
            .into_boxed_slice(),
    );
    let lo = Box::leak(Box::new(fnv_esm::LoadOrder::new(plugins).unwrap()));
    let schema = Box::leak(Box::new(
        fnv_esm::Schema::load_dir(schemas.join("oblivion")).unwrap(),
    ));
    let index = Box::leak(Box::new(fnv_world::WorldIndex::build(lo, schema)));
    let assets =
        nvf_assets::GameData::open_for_plugins(&dir, &names, &schemas.join("nif")).unwrap();
    let mut nav = NavGraph::default();
    let grid = PathGrids::load(lo, schema, index, &mut nav);
    let sim = nvf_play::sim::SimState::new_with_mod_roots(lo, schema, index, &[]);

    use fnv_sim::FormId;
    let params = PathParams {
        max_expanded: 5000,
        ..default()
    };

    let world = 60;
    let space = Space::World(world);
    let goal = Place {
        space,
        pos: sim.refs.get(FormId(0x6a88d)).unwrap().pos,
    };
    let mut errors = Vec::new();
    for pos in [
        [65906.86, -28276.396, 888.62],
        [113451.14, -23764.074, 203.97],
    ] {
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
        let ctx = LoadCtx {
            d: &play,
            sim: &sim,
            data: Some(&assets),
        };
        let mut phys = PhysState::default();
        phys.world =
            nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(default()));
        phys.set_world(&play, world);
        phys.player = Some(phys.world.add_character(0, default(), pos));
        let mut from = Place { space, pos };
        let mut destination = goal;
        let mut queue = crate::pilot::PlannedPortalQueue::default();
        let mut wet = false;
        let mut restored = false;
        for k in 0..30 {
            let wanted =
                nvf_play::phys::cells::wanted(fnv_world::cell_of(from.pos[0], from.pos[1]));
            for c in phys.cells.keys().copied().collect::<Vec<_>>() {
                if matches!(c,PhysCell::Exterior(x,y) if !wanted.contains(&(x,y))) {
                    phys.unload(c);
                }
            }
            for (x, y) in wanted {
                let cell = PhysCell::Exterior(x, y);
                if !phys.cells.contains_key(&cell) {
                    phys.load(&ctx, cell);
                }
            }
            phys.world.update_queries();
            let res = crate::pilot::route_for_mode_with_portal_queue(
                &mut queue,
                crate::nav::OblivionNavMode::Hybrid,
                &grid,
                from,
                destination,
                &params,
                &nav,
                &mut phys,
                None,
                &[],
                &mut None,
            );
            let (p, src) = match res {
                Ok(r) => r,
                Err(e) => {
                    errors.push((from, e));
                    break;
                }
            };
            wet |= p.legs[0]
                .points
                .iter()
                .any(|&pos| submerged(&phys, from, Place { space, pos }));
            let end = p.end().unwrap();
            eprintln!("{k} {src} {:?} -> {end:?} wet={wet}", from.pos);
            let complete = queue.surface_frontier().is_none();
            if !complete {
                assert_eq!(queue.surface_frontier().unwrap().pos, end);
            }

            for waypoint in p.legs[0].points.iter().skip(1) {
                for _ in 0..400 {
                    let c = phys.player.as_ref().unwrap();
                    let d = Vec3::from(*waypoint) - Vec3::from(c.feet);
                    if d.truncate().length() < 10. && d.z.abs() < 35. {
                        break;
                    }
                    phys.world.move_character(
                        phys.player.as_mut().unwrap(),
                        fnv_phys::CharacterInput {
                            velocity: (d.truncate().normalize_or_zero() * 150.).into(),
                            ..default()
                        },
                    );
                }
            }
            let feet = phys.player.as_ref().unwrap().feet;
            eprintln!("actual {feet:?}");
            if complete {
                assert!(dist(end, destination.pos) < 100. && wet && restored);
                assert!(dist(feet, destination.pos) < 100., "final feet {feet:?}");
                if destination == goal {
                    let id = FormId(0x133bd);
                    let door = Place {
                        space,
                        pos: sim.refs.get(id).unwrap().pos,
                    };
                    from.pos = feet;
                    destination = load_door_approach(&sim.world, &mut phys, &grid, from, door, id)
                        .expect("reciprocal approach");
                    assert!(k < 29);
                    continue;
                }
                break;
            }
            if !restored && phys.player.as_ref().unwrap().swimming {
                let mut sc = nvf_play::script::ScriptState::over_plugins(plugins);
                let g = &mut sc.rt.as_mut().unwrap().game;
                let player = g.world.get(FormId::PLAYER_REF).unwrap();
                player.pos = feet;
                player.cell = sim.refs.world_cell_at(FormId(world), feet);
                let snap = fnv_game::snapshot_serde::snapshot_from_slice(
                    &fnv_game::snapshot_serde::snapshot_to_vec(&g.snapshot()).unwrap(),
                )
                .unwrap();
                let w = fnv_sim::World::restore(g.world.forms, g.world.placed, &snap.sim).unwrap();
                let game = fnv_game::Game::restore(g.data, w, g.cfg, &snap).unwrap();
                let saved = game.world.peek(FormId::PLAYER_REF).unwrap().pos;
                assert_eq!(saved, feet);
                queue = Default::default();
                restored = true;
            }
            if dist(feet, end) > 120. {
                errors.push((from, PathError::Unreachable { expanded: k }.into()));
                break;
            }
            from.pos = feet;
            assert!(k < 29);
        }
    }
    assert!(errors.is_empty(), "{errors:?}");
}
#[test]
fn t143a_surface_windows_and_barriers() {
    use fnv_phys::WaterArea;
    for (world, level) in [(791, 0.), (987, 240.)] {
        let space = Space::World(world);
        let mut phys = PhysState::default();
        phys.world =
            nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(default()));
        phys.worldspace = world;
        let grid = PathGrids::default();
        let start = Place {
            space,
            pos: [700., 1600., level - 102.5],
        };
        let goal = Place {
            space,
            pos: [6700., 1600., level + 60.],
        };
        phys.player = Some(phys.world.add_character(0, default(), start.pos));
        phys.cells.insert(PhysCell::Exterior(0, 0), default());
        phys.world.update_queries();
        let params = PathParams::default();
        assert!(surface_prefix(&mut phys, &grid, start, goal, &params).is_none());
        phys.world.set_water(WaterArea::Exterior(0, 0), Some(level));
        let dry = PathParams {
            water: false,
            ..default()
        };
        assert!(surface_prefix(&mut phys, &grid, start, goal, &dry).is_none());
        let p = surface_prefix(&mut phys, &grid, start, goal, &params).unwrap();
        let at = Place {
            space,
            pos: p.end().unwrap(),
        };
        assert!(at.pos[0] > 3000. && at.pos[0] < 4096.);
        assert!(p.legs[0]
            .points
            .windows(2)
            .all(|w| swim(&mut phys, &grid, space, w[0], w[1])));
        // A streamed-out cell is not a license to continue over empty space.
        assert!(surface_prefix(&mut phys, &grid, at, goal, &params).is_none());
        phys.cells.insert(PhysCell::Exterior(1, 0), default());
        phys.world.set_water(WaterArea::Exterior(1, 0), Some(level));
        let second = surface_prefix(&mut phys, &grid, at, goal, &params).unwrap();
        assert!(second.end().unwrap()[0] > 4096.);
        // A missing water column or an impassable barrier must split the route.
        phys.world
            .set_water(WaterArea::Exterior(1, 0), Some(level - 800.));
        assert!(surface_prefix(&mut phys, &grid, at, goal, &params)
            .is_none_or(|p| p.end().unwrap()[0] < 4096.));
        phys.world.set_water(WaterArea::Exterior(1, 0), Some(level));
        let mut blocked = PathGrids::default();
        blocked.add_subspace(fnv_nav::pathgrid::SubSpaceVolume::from_placement(
            7,
            space,
            [at.pos[0] + 140., 1600., level],
            [70., 6000., 2000.],
            [0.; 3],
            1.,
        ));
        assert!(surface_prefix(&mut phys, &blocked, at, goal, &params).is_none());
        assert!(phys.world.add_static_box(
            93,
            [at.pos[0] + 130., 1600., level],
            [25., 2500., 1000.]
        ));
        phys.world.update_queries();
        assert!(surface_prefix(&mut phys, &grid, at, goal, &params).is_none());
    }
}

#[test]
fn t143a_two_shores_need_water_and_a_walkable_landing() {
    let mut phys = PhysState::default();
    phys.world = nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(default()));
    phys.worldspace = 832;
    let space = Space::World(832);
    let start = Place {
        space,
        pos: [400., 1400., 0.],
    };
    let end = Place {
        space,
        pos: [5600., 1400., 0.],
    };
    phys.player = Some(phys.world.add_character(0, default(), start.pos));
    for x in 0..=1 {
        phys.cells.insert(PhysCell::Exterior(x, 0), default());
    }
    for (id, x, dir) in [(10, 400., 1.), (20, 5600., -1.)] {
        phys.world
            .add_static_box(id, [x, 1400., -6.], [192., 600., 6.]);
        for j in 1..=4 {
            phys.world.add_static_box(
                id + j,
                [
                    x + dir * (160. + 64. * j as f32),
                    1400.,
                    -6. - 24. * j as f32,
                ],
                [32., 600., 6.],
            );
        }
    }
    phys.world.update_queries();
    let grid = PathGrids::default();
    let params = PathParams::default();
    assert!(surface_prefix(&mut phys, &grid, start, end, &params).is_none());
    use crate::t137a_ammo_pack_onadd_tests::t143a_use_tests::channel_water;
    let level = channel_water(false);
    assert_eq!(level, Some(0.));
    for x in 0..=1 {
        phys.world
            .set_water(fnv_phys::WaterArea::Exterior(x, 0), level);
    }
    let first = surface_prefix(&mut phys, &grid, start, end, &params).expect("walk to water");
    let afloat = Place {
        space,
        pos: first.end().unwrap(),
    };
    assert!(submerged(&phys, start, afloat));
    let area = fnv_phys::WaterArea::Exterior(1, 0);
    let removed = channel_water(true);
    assert!(removed.is_none());
    phys.world.set_water(area, removed);
    assert!(surface_prefix(&mut phys, &grid, afloat, end, &params)
        .is_none_or(|p| p.end().unwrap()[0] < 4096.));
    phys.world.set_water(area, level);
    let second = surface_prefix(&mut phys, &grid, afloat, end, &params).expect("cross water");
    let shore = Place {
        space,
        pos: second.end().unwrap(),
    };
    let finish = |phys: &mut PhysState| surface_route(phys, &grid, shore, end.pos, &params);
    assert!(finish(&mut phys).is_some());
    for j in 1..=4 {
        phys.world.remove_ref(20 + j);
    }
    phys.world.update_queries();
    assert!(finish(&mut phys).is_none(), "sheer bank");
}

#[path = "t152a_tests.rs"]
mod t152a_tests;
