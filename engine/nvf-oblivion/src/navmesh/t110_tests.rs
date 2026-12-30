use super::*;
use nvf_play::phys::{cells::PhysCell, LoadCtx};

fn route(
    grid: &PathGrids,
    nav: &NavGraph,
    phys: &mut PhysState,
    from: Place,
    goal: Place,
    params: &PathParams,
) -> Result<Path, crate::pilot::RouteFailure> {
    let mut cache = OblivionRuntimeNavCache::default();
    let result = crate::pilot::route_for_mode_with_portal_queue(
        &mut Default::default(),
        crate::nav::OblivionNavMode::Hybrid,
        grid,
        from,
        goal,
        params,
        nav,
        phys,
        Some(&mut cache),
        &[],
        &mut None,
    );
    result.map(|(p, source)| {
        eprintln!(
            "source={source} legs={} points={} len={}",
            p.legs.len(),
            p.legs[0].points.len(),
            p.length
        );
        p
    })
}

#[test]
fn t110_installed() {
    let Some(root) = std::env::var_os("NVF_OBLIVION_DATA") else {
        return;
    };
    use std::path::Path as FsPath;
    let dir = FsPath::new(&root).join("Data");
    let schemas = FsPath::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    nvf_assets::data::set_oblivion_game(true);
    let mut names = vec!["Oblivion.esm"];
    if dir.join("Knights.esp").is_file() {
        names.push("Knights.esp");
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
    let space = Space::World(60);
    let cave = Place {
        space: Space::Interior(217769),
        pos: [26.113441, -291.7161, 31.00703],
    };
    let mut cases = vec![
        ("shore1", [52037.266, 74398.01, 727.96356], cave),
        ("shore2", [53181.38, 73785.96, 247.84746], cave),
        (
            "island",
            [36242.9, 50292.242, 3172.7],
            Place {
                space,
                pos: [56369.168, 27466.967, 890.8237],
            },
        ),
    ];
    if names.len() > 1 {
        let door = index.placement(lo, schema, 0x010026a4).unwrap();
        assert!(door.teleport);
        cases.push((
            "dive",
            [56302.492, 27449.137, 1607.5284],
            Place {
                space,
                pos: door.position,
            },
        ));
    }
    let mut failed = vec![];
    for (label, pos, goal) in cases {
        let from = Place { space, pos };
        let mut phys = PhysState::default();
        phys.world = nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(
            Default::default(),
        ));
        let play = nvf_play::PlayData {
            lo,
            schema,
            index,
            world: 60,
            interior: None,
            eye: pos,
            heading_deg: 0.,
            pitch_deg: 0.,
            auto_walk: 0.,
            start_at_cell_spot: false,
            packages: false,
        };
        phys.set_world(&play, 60);
        let ctx = LoadCtx {
            d: &play,
            sim: &sim,
            data: Some(&assets),
        };
        let (x, y) = fnv_world::cell_of(pos[0], pos[1]);
        for gx in x - 1..=x + 1 {
            for gy in y - 1..=y + 1 {
                phys.load(&ctx, PhysCell::Exterior(gx, gy));
            }
        }
        phys.world.oblivion_materials = true;
        phys.player = Some(phys.world.add_character(0, default(), pos));
        phys.world.update_queries();
        let params = PathParams::default();
        match route(&grid, &nav, &mut phys, from, goal, &params) {
            Ok(p) => {
                assert_eq!(p.legs[0].space, space);
                assert_eq!(p.legs[0].points[0], from.pos);
                assert_eq!(p.legs.last().unwrap().space, goal.space);
                assert!(p.length.is_finite() && p.length > 0.);
                for pair in p.legs.windows(2) {
                    let exit = pair[0].door.unwrap();
                    assert!(!portal_locked(&nav, &params, exit));
                    assert_eq!(pair[1].points.first(), Some(&exit.arrival));
                    assert!(grid
                        .outgoing(pair[0].space, &params, &nav)
                        .any(|(dst, d)| dst == pair[1].space && d.door == exit.door));
                }
                if label == "dive" {
                    let end = p.end().unwrap();
                    assert!(Vec3::from(end).distance(goal.pos.into()) <= 128.01);
                    assert!(crate::steering::interaction_clear(
                        &mut phys,
                        end,
                        goal.pos,
                        Some(fnv_sim::FormId(0x010026a4))
                    ));
                    assert!(p.legs[0]
                        .points
                        .iter()
                        .any(|at| at[2] < -100. && at[2] > goal.pos[2]));
                } else {
                    assert_eq!(p.end(), Some(goal.pos));
                    assert!(p.legs.len() >= if label == "island" { 3 } else { 2 });
                    for leg in &p.legs {
                        assert!(leg
                            .points
                            .windows(2)
                            .all(|w| Vec3::from(w[0]).distance(w[1].into())
                                <= crate::steering::SHORTCUT_RANGE));
                    }
                    if label == "island" {
                        let mut blocked = params.clone();
                        blocked.refused_doors.push(p.legs[0].door.unwrap().door);
                        assert!(route(&grid, &nav, &mut phys, from, goal, &blocked).is_err());
                    }
                }
            }
            Err(e) => failed.push((label, e)),
        }
    }
    assert!(failed.is_empty(), "{failed:?}");
}

#[test]
fn t110_submerged_interior_and_solid_controls() {
    let space = Space::Interior(701);
    let from = Place {
        space,
        pos: [0., 0., -90.],
    };
    let goal = Place {
        space,
        pos: [600., 0., -380.],
    };
    let mut phys = PhysState::default();
    phys.world = nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(default()));
    phys.reset(nvf_play::phys::cells::Space::Interior(701));
    phys.world
        .add_static_box(10, [300., 0., -510.], [900., 900., 10.]);
    phys.player = Some(phys.world.add_character(0, default(), from.pos));
    phys.world.update_queries();
    let grid = PathGrids::default();
    let nav = NavGraph::default();
    let params = PathParams::default();
    assert!(route(&grid, &nav, &mut phys, from, goal, &params).is_err());
    phys.world
        .set_water(fnv_phys::WaterArea::Interior, Some(0.));
    assert!(route(&grid, &nav, &mut phys, from, goal, &params).is_ok());
    let dry = PathParams {
        water: false,
        ..params.clone()
    };
    assert!(route(&grid, &nav, &mut phys, from, goal, &dry).is_err());
    let mut grid = grid;
    let arrival = Place {
        space: Space::Interior(704),
        pos: [0.; 3],
    };
    let door = DoorEdge {
        door: 102,
        to_door: 103,
        door_at: Some(goal.pos),
        arrival: arrival.pos,
        arrival_heading: 0.,
        to: 0,
    };
    grid.connect(goal, arrival, door);
    let mut nav = nav;
    assert!(route(&grid, &nav, &mut phys, from, goal, &params).is_ok());
    nav.door_locks.insert(
        102,
        fnv_nav::graph::DoorLock {
            level: 60,
            key: Some(400),
        },
    );
    let locked = PathParams {
        open_locked: false,
        ..params.clone()
    };
    assert!(route(&grid, &nav, &mut phys, from, arrival, &locked).is_err());
    assert!(route(&grid, &nav, &mut phys, from, goal, &locked).is_err());
    nav.door_locks.clear();
    phys.world.add_static_box(12, goal.pos, [64., 64., 150.]);
    phys.world.update_queries();
    assert!(route(&grid, &nav, &mut phys, from, goal, &locked).is_err());
    phys.world.remove_ref(12);
    phys.world
        .add_static_box(11, [300., 0., -100.], [12., 2000., 600.]);
    phys.world.update_queries();
    assert!(route(&grid, &nav, &mut phys, from, goal, &params).is_err());
}

#[test]
fn t110_split_surface_keeps_walls_cliffs_and_subspaces() {
    let space = Space::World(517);
    let from = Place {
        space,
        pos: [400., 420., 0.],
    };
    let to = Place {
        space,
        pos: [3200., 420., 0.],
    };
    let mut phys = PhysState::default();
    phys.world = nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(default()));
    phys.worldspace = 517;
    phys.cells.insert(PhysCell::Exterior(0, 0), default());
    phys.world
        .add_static_box(1, [800., 450., -5.], [800., 500., 5.]);
    phys.world
        .add_static_box(2, [2600., 450., -5.], [800., 500., 5.]);
    phys.player = Some(phys.world.add_character(0, default(), from.pos));
    phys.world.update_queries();
    let mut grid = PathGrids::default();
    let nav = NavGraph::default();
    let params = PathParams::default();
    let bridge = |grid: &PathGrids, phys: &mut PhysState| {
        super::bridge::reconnect(grid, &nav, from, to, &params, phys)
    };
    assert!(bridge(&grid, &mut phys).is_none());
    phys.world
        .add_static_box(3, [1700., 450., -5.], [100., 500., 5.]);
    phys.world.update_queries();
    assert!(bridge(&grid, &mut phys).is_some());
    phys.world
        .add_static_box(4, [1650., 450., 110.], [5., 600., 110.]);
    phys.world.update_queries();
    assert!(bridge(&grid, &mut phys).is_none());
    phys.world.remove_ref(4);
    phys.world.update_queries();
    grid.add_subspace(fnv_nav::pathgrid::SubSpaceVolume::axis_aligned(
        20,
        space,
        [1650., 450., 80.],
        [20., 650., 160.],
    ));
    assert!(bridge(&grid, &mut phys).is_none());
}

#[test]
fn t117_routes() {
    let Some(root) = std::env::var_os("NVF_OBLIVION_DATA") else {
        return;
    };
    use std::path::Path as FsPath;
    let dir = FsPath::new(&root).join("Data");
    let schemas = FsPath::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    nvf_assets::data::set_oblivion_game(true);
    let mut names = vec!["Oblivion.esm"];
    if dir.join("Knights.esp").is_file() {
        names.push("Knights.esp");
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
    let mut grid = PathGrids::load(lo, schema, index, &mut nav);
    let sim = nvf_play::sim::SimState::new_with_mod_roots(lo, schema, index, &[]);

    for (space, pos, end) in [
        (
            Space::World(180487),
            [37222.64, 48589.03, 3216.7],
            [37168.7, 46250.4, 3216.],
        ),
        (
            Space::World(180487),
            [36444.4, 49886.9, 3172.7],
            [37222.64, 48589.03, 3216.7],
        ),
        (
            Space::Interior(0x1001850),
            [138.64, 7.536, 651.856],
            [6384., 536., 696.],
        ),
    ] {
        let (world, interior) = match space {
            Space::World(w) => (w, None),
            Space::Interior(c) => (60, Some(c)),
        };
        if interior.is_some() && names.len() == 1 {
            continue;
        }
        let mut phys = PhysState::default();
        phys.world =
            nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(default()));
        let play = nvf_play::PlayData {
            lo,
            schema,
            index,
            world,
            interior,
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
        if let Some(c) = interior {
            phys.reset(nvf_play::phys::cells::Space::Interior(c));
            phys.load(&ctx, PhysCell::Interior(c));
        } else {
            phys.set_world(&play, world);
            let (x, y) = fnv_world::cell_of(pos[0], pos[1]);
            for gx in x - 1..=x + 1 {
                for gy in y - 1..=y + 1 {
                    phys.load(&ctx, PhysCell::Exterior(gx, gy));
                }
            }
        }
        phys.player = Some(phys.world.add_character(0, default(), pos));
        phys.world.update_queries();
        let start = Place { space, pos };
        let goal = Place { space, pos: end };
        let params = PathParams {
            opens_doors: true,
            max_expanded: 5000,
            ..default()
        };

        if let Some(c) = interior {
            let mut sc = nvf_play::script::ScriptState::over_plugins(plugins);
            let g = &mut sc.rt.as_mut().unwrap().game;
            use fnv_sim::FormId;
            g.world.get(FormId::PLAYER_REF).unwrap().cell = Some(FormId(c));
            g.set_loaded([FormId(c)].into_iter().collect());
            g.cfg.answer_ok_boxes = true;
            g.frames(4);
            let mut ai = crate::ai::OblivionAiSystemState::default();
            for id in [0, 0x1001868] {
                if id != 0 {
                    g.activate(
                        FormId::PLAYER_REF,
                        FormId(id),
                        fnv_game::game::ActMode::Hand,
                    )
                    .unwrap();
                    g.frames(4);
                }
                crate::ai::sync_linked_pathpoints_with_world_grids(g, &mut ai, Some(&mut grid));
                phys.pose_scripted_groups(None, Some(g));
                phys.world.update_queries();

                let p = route(&grid, &nav, &mut phys, start, goal, &params);
                if id == 0 {
                    assert!(grid.route(start, goal, &params, &nav).is_err());
                    assert!(p.is_err() || p.unwrap().legs[0].points.last().unwrap()[0] < 248.);
                } else {
                    assert_eq!(
                        g.oblivion_scripts
                            .linked_pathpoints_enabled
                            .get(&FormId(0x1001854)),
                        Some(&true)
                    );
                    assert!(p.is_ok());
                    let helmet = Place {
                        space: Space::Interior(0x1001e1a),
                        pos: [-568., 176., 272.],
                    };
                    let path = route(&grid, &nav, &mut phys, start, helmet, &params).unwrap();
                    assert_eq!(path.legs[0].door.unwrap().door, 0x1001857);
                    let denied = PathParams {
                        refused_doors: vec![0x1001857],
                        ..params.clone()
                    };
                    assert!(route(&grid, &nav, &mut phys, start, helmet, &denied).is_err());
                }
            }
        } else {
            let path = route(&grid, &nav, &mut phys, start, goal, &params).unwrap();

            if end[1] < 47000. {
                assert_eq!(path.legs[0].door_stops[0].door, 0x6ee2a);
                let mut prefix = path.clone();
                prefix.legs[0]
                    .points
                    .truncate(path.legs[0].door_stops[0].point + 1);
                prefix.legs[0].door_stops.clear();
                super::island_tests::follow_to(&mut phys, prefix, 48.);
                let denied = PathParams {
                    refused_doors: vec![0x6ee2a],
                    ..params.clone()
                };
                assert!(route(&grid, &nav, &mut phys, start, goal, &denied).is_err());
            } else {
                super::island_tests::follow(&mut phys, path);
                let room = Place {
                    space: Space::Interior(180597),
                    pos: [-63., 279., -202.],
                };
                let allowed = PathParams {
                    owned_doors: vec![0x2c40b],
                    ..params.clone()
                };
                // A real key/ownership check is required before attempting the XTEL.
                assert!(route(&grid, &nav, &mut phys, start, room, &params).is_err());
                let across = route(&grid, &nav, &mut phys, start, room, &allowed).unwrap();
                assert_eq!(across.legs[0].door.unwrap().door, 0x2c40b);
                assert_eq!(across.legs[0].door_stops[0].door, 0x6ee2a);
            }
        }
    }
}

#[test]
fn t117_interior_water_crossing_needs_a_clear_swim_span() {
    let space = Space::Interior(7813);
    let mut phys = PhysState::default();
    phys.world = nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(default()));
    phys.reset(nvf_play::phys::cells::Space::Interior(7813));
    let start = Place {
        space,
        pos: [0., 0., 0.],
    };
    let end = Place {
        space,
        pos: [800., 0., 0.],
    };
    phys.world
        .add_static_box(44, [0., 0., -6.], [200., 500., 6.]);
    phys.world
        .add_static_box(45, [800., 0., -6.], [200., 500., 6.]);
    for j in 1..=4 {
        let z = -(j as f32) * 24.;
        for (id, x) in [
            (50 + j, 180. + j as f32 * 40.),
            (60 + j, 620. - j as f32 * 40.),
        ] {
            phys.world
                .add_static_box(id, [x, 0., z - 6.], [20., 500., 6.]);
        }
    }
    phys.player = Some(phys.world.add_character(0, default(), start.pos));
    phys.world.update_queries();
    let p = PathParams::default();
    let run = |phys: &mut PhysState, p: &PathParams| {
        bridge::reconnect(
            &PathGrids::default(),
            &NavGraph::default(),
            start,
            end,
            p,
            phys,
        )
    };
    assert!(run(&mut phys, &p).is_none());
    phys.world
        .set_water(fnv_phys::WaterArea::Interior, Some(0.));
    assert!(run(&mut phys, &p).is_some());
    assert!(run(
        &mut phys,
        &PathParams {
            water: false,
            ..p.clone()
        }
    )
    .is_none());
    phys.world
        .add_static_box(99, [400., 0., 0.], [8., 600., 300.]);
    phys.world.update_queries();
    assert!(run(&mut phys, &p).is_none());
}
