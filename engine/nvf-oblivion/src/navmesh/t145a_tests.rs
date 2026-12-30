use super::*;
use nvf_play::phys::{cells::PhysCell, LoadCtx};

#[test]
fn t145a_installed() {
    installed(false);
}

#[test]
fn t146b_installed_bay() {
    installed(true);
}

fn installed(batched: bool) {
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

    let sc = nvf_play::script::ScriptState::over_plugins(plugins);
    let mut game = sc.rt.unwrap().game;
    use fnv_game::snapshot_serde::{snapshot_from_slice, snapshot_to_vec};
    let initial = snapshot_to_vec(&game.snapshot()).unwrap();
    for (case, (world, pos, door, interior)) in [
        (60, [65906.86, -28276.396, 888.62], 0x133bd, false),
        (60, [70573.29, -30028.09, 514.06805], 0x133bd, false),
        (60, [70573.29, -30028.09, 497.6718], 0x133bd, false),
        (115481, [66239.26, -31943.377, 622.6242], 0x2ffa0, false),
        (115481, [66239.26, -31943.377, 622.6242], 0x2ffa0, true),
    ]
    .into_iter()
    .enumerate()
    {
        if batched && case != 1 {
            continue;
        }
        let space = Space::World(world);
        let id = FormId(door);
        let r = sim.refs.get(id).unwrap();
        let peer = r.teleport.unwrap().door;
        let pivot = Place { space, pos: r.pos };
        let player = FormId::PLAYER_REF;
        let clean = snapshot_from_slice(&initial).unwrap();
        let w = fnv_sim::World::restore(game.world.forms, game.world.placed, &clean.sim).unwrap();
        game = fnv_game::Game::restore(game.data, w, game.cfg, &clean).unwrap();
        game.set_actor_place(player, sim.refs.world_cell_at(FormId(world), pos), pos, 0.)
            .unwrap();
        let snap = snapshot_from_slice(&snapshot_to_vec(&game.snapshot()).unwrap()).unwrap();
        let w = fnv_sim::World::restore(game.world.forms, game.world.placed, &snap.sim).unwrap();
        game = fnv_game::Game::restore(game.data, w, game.cfg, &snap).unwrap();
        let pos = game.world.peek(player).unwrap().pos;
        let mut params = params.clone();
        let key = sim.world.lock_of(id).and_then(|l| l.key);
        if let Some(k) = key {
            params.keys.push(k.0);
        }
        let goal = if interior {
            let actor = sim.refs.get(FormId(0xa131)).unwrap();
            Place {
                space: Space::Interior(actor.cell.unwrap().0),
                pos: actor.pos,
            }
        } else {
            pivot
        };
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

        for k in 0..26 {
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

            let stance = load_door_approach(&sim.world, &mut phys, &grid, from, pivot, id);
            if !interior {
                destination = stance.unwrap_or(goal);
            }
            let c = phys.player.as_ref().unwrap();
            eprintln!("CASE {from:?} target {destination:?} pivot {pivot:?} peer={peer:?} lock={:?} flags {:?} water={:?} stance={stance:?}",sim.world.lock_of(id),(c.grounded,c.swimming),phys.world.water_surface_for(from.pos));
            if interior {
                assert!(crate::pilot::route(
                    &grid,
                    from,
                    destination,
                    &PathParams::default(),
                    &nav
                )
                .is_err());
                let mut refused = params.clone();
                refused.refused_doors.push(id.0);
                assert!(crate::pilot::route(&grid, from, destination, &refused, &nav).is_err());
            }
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

            eprintln!(
                "RESULT {k} {:?}",
                res.as_ref().map(|(p, s)| (s, p.end(), p.length))
            );
            let (path, source) = res.unwrap();
            let end = *path.legs[0].points.last().unwrap();
            if world != 60 {
                if interior {
                    assert_eq!(path.legs[0].door.unwrap().door, id.0);
                    assert_eq!(path.legs[1].space, destination.space);
                }
                crate::navmesh::follow(&mut phys, path);
                let feet = phys.player.as_ref().unwrap().feet;
                assert!(first_hit_door(&mut phys, feet, pivot.pos, id));
                assert_eq!(sim.refs.get(peer).unwrap().cell, Some(FormId(196423)));
                let cell = game
                    .world
                    .placed
                    .world_cell_at(FormId(world), feet)
                    .unwrap();
                game.set_actor_place(player, Some(cell), feet, 0.).unwrap();
                let snap =
                    snapshot_from_slice(&snapshot_to_vec(&game.snapshot()).unwrap()).unwrap();
                let w = fnv_sim::World::restore(game.world.forms, game.world.placed, &snap.sim)
                    .unwrap();
                game = fnv_game::Game::restore(game.data, w, game.cfg, &snap).unwrap();
                assert_eq!(game.world.peek(player).unwrap().pos, feet);
                let key = key.unwrap();
                if game.world.locked_against(player, id) {
                    let refused = game
                        .activate(player, id, fnv_game::game::ActMode::Hand)
                        .unwrap();
                    assert_eq!(refused["result"], "locked");
                    assert_eq!(game.cell_of(player), Some(cell));
                    game.world.add_item(player, key, 1).unwrap();
                }
                let outcome = game
                    .activate(player, id, fnv_game::game::ActMode::Hand)
                    .unwrap();
                assert_eq!(outcome["result"], "teleported");
                assert_eq!(game.cell_of(player), game.cell_of(peer));
                break;
            }
            if k == 0 {
                assert_eq!(source, "surface_prefix");
            }
            if queue.surface_frontier().is_some() {
                assert_eq!(queue.surface_frontier().unwrap().pos, end);
                assert!(dist(end, pivot.pos) > 128.);
            }
            if batched && phys.player.as_ref().unwrap().swimming {
                track(&mut phys, path, 4);
            } else if k == 0 || queue.surface_frontier().is_none() {
                crate::navmesh::follow(&mut phys, path);
            } else {
                for target in path.legs[0].points.iter().skip(1) {
                    for _ in 0..280 {
                        let c = phys.player.as_ref().unwrap();
                        let delta = Vec3::from(*target) - Vec3::from(c.feet);
                        if delta.truncate().length() < 10. && delta.z.abs() < 35. {
                            break;
                        }
                        phys.world.move_character(
                            phys.player.as_mut().unwrap(),
                            fnv_phys::CharacterInput {
                                velocity: (delta.truncate().normalize_or_zero() * 150.).into(),
                                ..default()
                            },
                        );
                    }
                }
            }
            from.pos = phys.player.as_ref().unwrap().feet;
            eprintln!("feet {:?} expected {end:?}", from.pos);
            assert!(dist(from.pos, end) < 120.);
            if queue.surface_frontier().is_none() {
                assert!(distance_xy(from.pos, pivot.pos) < 128.);
                assert!(crate::steering::interaction_clear(
                    &mut phys,
                    from.pos,
                    pivot.pos,
                    Some(id)
                ));
                break;
            }
            assert!(k < 25);
        }
    }
}

fn test_scene(world: u32, start: Point) -> PhysState {
    let mut phys = PhysState::default();
    phys.world = nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(default()));
    phys.worldspace = world;
    phys.cells.insert(PhysCell::Exterior(0, 0), default());
    phys.player = Some(phys.world.add_character(0, default(), start));
    phys
}

#[test]
fn t145a_supported_bank_and_barriers() {
    for (world, rotate) in [(871, false), (1082, true)] {
        let pt = |x, y, z| if rotate { [y, x, z] } else { [x, y, z] };
        let space = Space::World(world);
        let from = Place {
            space,
            pos: pt(1088., 1080., 195.),
        };
        let goal = Place {
            space,
            pos: pt(5200., 800., 80.),
        };
        let mut phys = test_scene(world, from.pos);
        let grid = PathGrids::default();
        let params = PathParams::default();
        let area = fnv_phys::WaterArea::Exterior(0, 0);
        let mut heights = vec![0.; 33 * 33];
        for i in 0..33 {
            for j in 0..33 {
                heights[if rotate { i * 33 + j } else { j * 33 + i }] = if i <= 9 && j >= 9 {
                    280.
                } else {
                    104. - (i as f32 - 10.).max(0.) * 40.
                };
            }
        }
        phys.world.add_terrain((0, 0), &heights);
        phys.world.update_queries();
        assert!(surface_prefix(&mut phys, &grid, from, goal, &params).is_none());
        use crate::t137a_ammo_pack_onadd_tests::t143a_use_tests::channel_water;
        let wet = channel_water(false);
        phys.world.set_water(area, wet);
        let p = surface_prefix(&mut phys, &grid, from, goal, &params).expect("bank departure");
        assert_eq!(phys.player.as_ref().unwrap().feet, from.pos);
        assert!(dist(p.end().unwrap(), goal.pos) < dist(from.pos, goal.pos) - 256.);
        phys.world.set_water(area, channel_water(true));
        assert!(surface_prefix(&mut phys, &grid, from, goal, &params).is_none());
        phys.world.set_water(area, wet);
        let mut split = PathGrids::default();
        split.add_subspace(fnv_nav::pathgrid::SubSpaceVolume::axis_aligned(
            44,
            space,
            pt(1120., 1100., 180.),
            pt(4., 2000., 400.),
        ));
        assert!(surface_prefix(&mut phys, &split, from, goal, &params).is_none());
        phys.world
            .add_static_box(17, pt(1120., 1100., 180.), pt(4., 2000., 400.));
        phys.world.update_queries();
        assert!(surface_prefix(&mut phys, &grid, from, goal, &params).is_none());
        phys.world.remove_ref(17);
        phys.world.add_terrain((0, 0), &vec![-500.; 33 * 33]);
        phys.world.update_queries();
        assert!(surface_prefix(&mut phys, &grid, from, goal, &params).is_none());
    }
}

#[test]
fn t145a_directed_step_detour() {
    use fnv_world::pathgrid::{PathGrid, PathGridPoint};
    for (world, rotate) in [(640, false), (790, true)] {
        let pt = |x, y, z| if rotate { [y, x, z] } else { [x, y, z] };
        let space = Space::World(world);
        let a = pt(600., 740., 0.);
        let b = pt(1112., 740., 192.);
        let mut phys = test_scene(world, a);
        for n in 0..=8 {
            phys.world.add_static_box(
                300 + n,
                pt(600. + 64. * n as f32, 740., 24. * n as f32 - 8.),
                pt(32., 240., 8.),
            );
        }
        phys.world
            .add_static_box(55, pt(840., 740., 190.), pt(10., 45., 190.));
        phys.world.update_queries();
        let road = |forward: bool, enabled: bool| {
            let g = PathGrid {
                cell: world + 1,
                form_id: world + 2,
                points: [a, b]
                    .map(|pos| PathGridPoint {
                        pos,
                        enabled: enabled || pos == a,
                        connection_count: 1,
                        auto_generated: false,
                    })
                    .to_vec(),
                adjacency: if forward {
                    vec![vec![1], vec![]]
                } else {
                    vec![vec![], vec![0]]
                },
                inter_cell: vec![],
                ref_links: vec![],
            };
            PathGrids::assemble([(g.cell, g)].into_iter().collect(), |_| Some(space))
        };
        let run = |phys: &mut PhysState, g: &PathGrids| {
            let mut p = path(space, vec![a, b], 0);
            let ok = repair_grade(phys, g, &mut p, &PathParams::default());
            assert_eq!(p.legs[0].points.first(), Some(&a));
            assert_eq!(p.end(), Some(b));
            if ok {
                assert!(p.legs[0].points.len() > 2);
            }
            ok
        };
        let mut g = road(true, true);
        assert!(run(&mut phys, &g));
        assert!(!run(&mut phys, &road(false, true)));
        assert!(!run(&mut phys, &road(true, false)));
        assert!(!run(&mut phys, &PathGrids::default()));
        g.add_subspace(fnv_nav::pathgrid::SubSpaceVolume::axis_aligned(
            99,
            space,
            pt(840., 740., 140.),
            pt(10., 400., 400.),
        ));
        assert!(!run(&mut phys, &g));
        phys.world
            .add_static_box(57, pt(840., 740., 190.), pt(10., 400., 190.));
        phys.world.update_queries();
        assert!(!run(&mut phys, &road(true, true)));
        phys.world.remove_ref(57);
        phys.world.remove_ref(304);
        phys.world.update_queries();
        assert!(!run(&mut phys, &road(true, true)));
    }
}

fn track(phys: &mut PhysState, path: Path, ticks: usize) {
    use nvf_play::player::*;
    let mut f = fnv_nav::Follower::new(path);
    f.next = 1;
    let (mut hd, mut pitch) = (std::f32::consts::FRAC_PI_2, 0.);
    let mut anchor = phys.player.as_ref().unwrap().feet;
    let mut elapsed = 0;
    for _ in 0..4000 {
        let feet = phys.player.as_ref().unwrap().feet;
        let dt = ticks as f32 / 60.;
        let Some((h, v, w)) = swim_control(phys, &mut f, feet, hd, pitch, 6. * dt) else {
            let pts = &f.path.legs[0].points;
            if dist(feet, *pts.last().unwrap()) > 10. {
                let mut tail = vec![feet];
                tail.extend_from_slice(&pts[f.next..]);
                crate::navmesh::follow(phys, super::path(f.path.legs[0].space, tail, 0));
            }
            return;
        };
        (hd, pitch) = (h, v);
        let intent = MoveIntent {
            forward: w,
            walk: swim_walk(&f, feet, dt),
            ..default()
        };
        let [x, y, z] = swim_velocity(&intent, h, v, SWIM_SPEEDS);
        for _ in 0..ticks {
            phys.world.move_character(
                phys.player.as_mut().unwrap(),
                fnv_phys::CharacterInput {
                    velocity: [x, y],
                    vertical: z,
                    ..default()
                },
            );
        }
        elapsed += ticks;
        if dist(anchor, feet) > 24. {
            anchor = feet;
            elapsed = 0;
        }
        assert!(
            elapsed <= 244,
            "ticks={ticks} anchor={anchor:?} feet={feet:?} next={} target={:?}",
            f.next,
            f.path.legs[0].points[f.next]
        );
    }
    panic!("swim did not converge");
}

#[test]
fn t146b_swim_batch() {
    assert_eq!(
        crate::tick_groups(16, true).collect::<Vec<_>>(),
        [4, 4, 4, 4]
    );
    for ticks in [1, 2, 4] {
        let start = [500., 500., -102.5];
        let mut phys = test_scene(900, start);
        phys.world
            .set_water(fnv_phys::WaterArea::Exterior(0, 0), Some(0.));
        phys.player.as_mut().unwrap().swimming = true;
        phys.world.update_queries();
        let mut points = vec![start];
        points.extend((0..=75).map(|i| [511.3 + 32. * i as f32, 500., -102.5]));
        let goal = *points.last().unwrap();
        track(&mut phys, path(Space::World(900), points, 0), ticks);
        assert!(dist(phys.player.as_ref().unwrap().feet, goal) <= 10.);
    }
}

#[test]
fn t146b_wet_stops_and_obstruction() {
    use crate::t137a_ammo_pack_onadd_tests::t143a_use_tests::channel_water;
    use nvf_play::player::*;
    let start = [750., 820., -102.5];
    let corner = [750., 842., -102.5];
    let space = Space::World(491);
    let mut phys = test_scene(491, start);
    let area = fnv_phys::WaterArea::Exterior(0, 0);
    phys.world.set_water(area, channel_water(false));
    phys.player.as_mut().unwrap().swimming = true;
    let mut f = fnv_nav::Follower::new(path(space, vec![start, corner, [915., 842., -102.5]], 0));
    f.next = 1;
    let dt = 4. / 60.;
    let command =
        |p: &PhysState, f: &mut fnv_nav::Follower| swim_control(p, f, start, 0., 0., 6. * dt);
    assert!(command(&phys, &mut f).is_some());
    assert!(swim_walk(&f, start, dt));
    assert_eq!(f.next, 1);
    f.path.legs[0].door_stops.push(fnv_nav::DoorStop {
        door: 122,
        point: 1,
    });
    assert!(command(&phys, &mut f).is_none());
    assert_eq!(f.next, 1);
    f.path.legs[0].door_stops.clear();
    phys.world.set_water(area, channel_water(true));
    assert!(command(&phys, &mut f).is_none());
    phys.world.set_water(area, channel_water(false));
    phys.world
        .add_static_box(192, [750., 854., -50.], [300., 3., 180.]);
    phys.world.update_queries();
    f.path.legs[0].points[1] = [750., 900., -102.5];
    for _ in 0..64 {
        let feet = phys.player.as_ref().unwrap().feet;
        let (h, p, w) = swim_control(&phys, &mut f, feet, 0., 0., 6. * dt).unwrap();
        let mi = MoveIntent {
            forward: w,
            walk: swim_walk(&f, feet, dt),
            ..default()
        };
        let [x, y, z] = swim_velocity(&mi, h, p, SWIM_SPEEDS);
        for _ in 0..4 {
            phys.world.move_character(
                phys.player.as_mut().unwrap(),
                fnv_phys::CharacterInput {
                    velocity: [x, y],
                    vertical: z,
                    ..default()
                },
            );
        }
        assert_eq!(f.next, 1);
        assert!(dist(start, phys.player.as_ref().unwrap().feet) < 24.);
    }
}
