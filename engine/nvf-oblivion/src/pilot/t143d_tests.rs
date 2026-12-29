use super::*;
use fnv_nav::{pathgrid::PathGrids, NavGraph};
#[test]
fn t143d_installed() {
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
    let sc = nvf_play::script::ScriptState::over_plugins(plugins);
    let initial = &sc.rt.as_ref().unwrap().game;

    let mut return_uses = 0;
    let spawn = [33597.09, 72011.31, 3330.8408];
    for (world, pos, id, dest, to) in [
        (
            180488,
            spawn,
            0x2c3db,
            World(180488),
            sim.refs.get(FormId(0x2c3db)).unwrap().pos,
        ),
        (
            180488,
            spawn,
            0x2c3db,
            Interior(180592),
            [51.5234, -944.4369, 203.69241],
        ),
        (
            180488,
            spawn,
            0x2c3cf,
            Interior(180580),
            [268.32718, -2.9350166, -212.],
        ),
        (
            180492,
            [23709.625, 54773.18, 3546.2305],
            0x2c3fb,
            Interior(86968),
            [127.705696, -559.2056, -541.99994],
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
        let mut params = fnv_nav::PathParams {
            opens_doors: true,
            max_expanded: 5000,
            ..default()
        };

        assert!(phys.world.fixed_bounds().is_some() && phys.ready_at(pos));

        let id = FormId(id);
        let door = sim.refs.get(id).unwrap();
        let pivot = Place {
            space: start.space,
            pos: door.pos,
        };
        let peer = door.teleport.unwrap().door;

        let stance =
            crate::navmesh::load_door_approach(&sim.world, &mut phys, &grid, start, pivot, id);
        let goal = if dest == start.space {
            stance.expect("loaded doorstep")
        } else {
            goal
        };
        let run = |phys: &mut PhysState, params: &fnv_nav::PathParams| {
            route_for_mode_with_portal_queue(
                &mut Default::default(),
                crate::nav::OblivionNavMode::Hybrid,
                &grid,
                start,
                goal,
                params,
                &nav,
                phys,
                Some(&mut crate::navmesh::OblivionRuntimeNavCache::default()),
                &[],
                &mut None,
            )
        };
        let key = sim
            .world
            .lock_of(id)
            .filter(|l| l.locked)
            .and_then(|l| l.key);
        if let Some(k) = key {
            if dest != start.space {
                assert!(run(&mut phys, &params).is_err());
            }
            params.keys.push(k.0);
        }
        if dest != start.space {
            let mut refused = params.clone();
            refused.refused_doors.push(id.0);
            assert!(run(&mut phys, &refused).is_err());
        }
        let raw = route(&grid, start, goal, &params, &nav).unwrap();
        if world == 180488 {
            let stair = raw.legs[0]
                .points
                .windows(2)
                .find(|p| (p[1][2] - p[0][2] - 184.).abs() < 1.)
                .unwrap();
            let (a, b) = (stair[0], stair[1]);
            assert!(grid.has_directed_edge(start.space, a, b));
            assert!(crate::steering::los_walkable_clear(&mut phys, a, b, &[]));
            assert!(crate::navmesh::ramp_profile(
                &mut phys,
                a,
                b,
                (22., 128.),
                &[],
                grid.subspaces_in(start.space),
                64
            )
            .is_some());
        }
        let (expected, _) = run(&mut phys, &params).unwrap();
        // The exterior dispatcher must prefer an existing legal transfer.
        let mut queue = PlannedPortalQueue::default();
        let mut planner=ExteriorTravel::default();
        let progress = (0..1800).find_map(|_| match planner.plan(
                &mut queue, crate::nav::OblivionNavMode::Hybrid, lo, schema, index, &grid, start, goal,
                &params, &nav, &mut phys, &[], &mut None,
            ) {
                Err(RouteFailure::Pending(_)) => None,
                complete => Some(complete),
            }).expect("portal scan must finish").unwrap();
        assert_eq!(queue.frontier_radius(), None);
        let mut execution = Traversal::default();
        match &progress {
            RouteProgress::Complete(path) => {
                assert_eq!(dest, start.space);
                assert_eq!(path.end(), expected.end());
            }
            RouteProgress::Frontier { path, objective, destination } => {
                // The follower ends at the reciprocal landing. The interior
                // destination is retained for a fresh plan after the crossing.
                assert_ne!(dest, start.space);
                assert_eq!(*destination, goal);
                assert_eq!(Some(destination.pos), expected.end());
                assert_eq!(objective.space, start.space);
                assert_eq!(Some(&objective.pos), expected.legs[0].points.last());
                assert_eq!(path.legs[0].points.last(), Some(&objective.pos));
                assert_eq!(path.end(), Some(expected.legs[0].door.unwrap().arrival));
            }
        }
        let path = execution.install(start, goal, progress, true);
        let last = *path.legs[0].points.last().unwrap();
        assert!(distance(last, pivot.pos) <= 80.1);
        if dest != start.space {
            let edge = path.legs[0].door.unwrap();
            assert_eq!(edge.door, id.0);
            assert_eq!(edge.door_at, Some(pivot.pos));
            assert_eq!(path.legs[1].space, dest);
        }
        crate::navmesh::follow(&mut phys, path);
        let feet = phys.player.as_ref().unwrap().feet;
        assert!(distance(feet, pivot.pos) <= 128.);
        assert!(crate::navmesh::bridge::first_hit_door(
            &mut phys, feet, pivot.pos, id
        ));
        let player = FormId::PLAYER_REF;
        let cell = sim.refs.world_cell_at(FormId(world), feet).unwrap();
        let restore = |game: &fnv_game::Game<'static>| {
            use fnv_game::snapshot_serde::{snapshot_from_slice, snapshot_to_vec};
            let snap = snapshot_from_slice(&snapshot_to_vec(&game.snapshot()).unwrap()).unwrap();
            let w =
                fnv_sim::World::restore(game.world.forms, game.world.placed, &snap.sim).unwrap();
            fnv_game::Game::restore(game.data, w, game.cfg.clone(), &snap).unwrap()
        };
        let mut g = restore(initial);
        g.set_actor_place(player, Some(cell), feet, 0.).unwrap();
        let mut g = restore(&g);
        assert_eq!(g.world.peek(player).unwrap().pos, feet);
        if let Some(k) = key {
            let refused = g
                .activate(player, id, fnv_game::game::ActMode::Hand)
                .unwrap();
            assert_eq!(refused["result"], "locked");
            assert_eq!(g.cell_of(player), Some(cell));
            g.world.add_item(player, k, 1).unwrap();
        }
        let answer = g
            .activate(player, id, fnv_game::game::ActMode::Hand)
            .unwrap();
        assert_eq!(answer["result"], "teleported");
        assert_eq!(g.cell_of(player), g.cell_of(peer));
        if dest != start.space {
            queue.on_crossed(Some(id.0), dest).unwrap();
            assert!(execution.crossed(Some(id.0), dest));
            assert!(!execution.crossed(Some(id.0), dest));
            if let Interior(room) = dest {
                let mut inside = PhysState::default();
                inside.world = nvf_play::phys::deferred::DeferredWorld::new(
                    fnv_phys::PhysWorld::new(default()),
                );
                inside.reset(nvf_play::phys::cells::Space::Interior(room));
                inside.load(&ctx, nvf_play::phys::cells::PhysCell::Interior(room));
                inside.world.update_queries();
                let landing = g.world.peek(player).unwrap().pos;
                let pivot = sim.refs.get(peer).unwrap().pos;
                if crate::navmesh::first_hit_door(&mut inside, landing, pivot, peer) {
                    let mut back = restore(&g);
                    let used = back.activate(player, peer, fnv_game::game::ActMode::Hand).unwrap();
                    assert_eq!(used["result"], "teleported");
                    assert_eq!(back.cell_of(player), Some(cell));
                    return_uses += 1;
                }
            }
        }
        assert_eq!(
            g.world.peek(player).unwrap().pos,
            door.teleport.unwrap().pos
        );
    }
    assert!(return_uses > 0, "expected a usable reciprocal door from the actual landing");
}

#[test]
fn t143d_remapped_threshold_authority() {
    use crate::navmesh::load_door_approach;
    use fnv_world::pathgrid::{PathGrid, PathGridPoint};
    use nvf_play::phys::cells::PhysCell;
    for (base, dir, title) in [(0x5800u32, 1f32, "Atelier"), (0x8100, -1., "Werkstatt")] {
        let world = base + 1;
        let cell = base + 2;
        let room = base + 3;
        let door = base + 4;
        let peer = base + 5;
        let space = Space::World(world);
        let at = |x: f32, z: f32| [2048. + dir * x, 1700., z];
        let start = Place {
            space,
            pos: at(-600., 0.),
        };
        let pivot = Place {
            space,
            pos: at(0., 160.),
        };
        let anchor = at(-200., 0.);
        let plugin = |patch: bool| {
            let mut data = if patch {
                header(true, &["Steps.esm"])
            } else {
                header(true, &[])
            };
            let pos = |p: [f32; 3]| {
                [p[0], p[1], p[2], 0., 0., 0.]
                    .into_iter()
                    .flat_map(f32::to_le_bytes)
                    .collect::<Vec<_>>()
            };
            let placed = |id: u32, origin, partner: u32, landing| {
                let body = [
                    sub(b"NAME", &base.to_le_bytes()),
                    sub(
                        b"XTEL",
                        &[partner.to_le_bytes().to_vec(), pos(landing)].concat(),
                    ),
                    sub(b"DATA", &pos(origin)),
                ]
                .concat();
                group(
                    id,
                    6,
                    &group(
                        id,
                        8,
                        &rec(b"REFR", if id == room { peer } else { door }, &body, true),
                        true,
                    ),
                    true,
                )
            };
            if !patch {
                data.extend(grup_top(
                    b"DOOR",
                    &rec(
                        b"DOOR",
                        base,
                        &sub(b"FULL", format!("{title}\0").as_bytes()),
                        true,
                    ),
                    true,
                ));
                let exterior = [
                    rec(
                        b"CELL",
                        cell,
                        &[sub(b"DATA", &[0]), sub(b"XCLC", &[0; 8])].concat(),
                        true,
                    ),
                    placed(cell, pivot.pos, peer, [0.; 3]),
                ]
                .concat();
                data.extend(grup_top(
                    b"WRLD",
                    &[
                        rec(b"WRLD", world, &sub(b"EDID", b"Island\0"), true),
                        group(world, 1, &exterior, true),
                    ]
                    .concat(),
                    true,
                ));
            }
            let landing = at(-180., if patch { 320. } else { 0. });
            data.extend(grup_top(
                b"CELL",
                &[
                    rec(b"CELL", room, &sub(b"DATA", &[1]), true),
                    placed(room, [0.; 3], door, landing),
                ]
                .concat(),
                true,
            ));
            fnv_esm::Plugin::parse(&data, if patch { "Upper.esp" } else { "Steps.esm" }.into())
                .unwrap()
        };
        let road = |enabled: bool, connected: bool| {
            let pts = [start.pos, at(-400., 0.), anchor, at(-160., 0.)];
            let grid = PathGrid {
                cell,
                form_id: base + 6,
                points: pts
                    .into_iter()
                    .enumerate()
                    .map(|(i, pos)| PathGridPoint {
                        pos,
                        connection_count: 1,
                        auto_generated: false,
                        enabled: enabled || i != 1,
                    })
                    .collect(),
                adjacency: vec![
                    vec![1],
                    if connected { vec![2] } else { vec![0] },
                    vec![3],
                    vec![2],
                ],
                inter_cell: vec![],
                ref_links: vec![],
            };
            PathGrids::assemble([(cell, grid)].into_iter().collect(), |_| Some(space))
        };
        let mut phys = scene();
        phys.worldspace = world;
        phys.cells.insert(PhysCell::Exterior(0, 0), default());
        phys.world.add_static_box(door, at(0., 90.), [4., 70., 90.]);
        phys.world.update_queries();
        let mut sc = ScriptState::over_plugins(&[plugin(false)]);
        let sim = &mut sc.rt.as_mut().unwrap().game.world;
        let grid = road(true, true);
        let approach = |phys: &mut PhysState, world: &fnv_sim::World<'_>, grid: &PathGrids| {
            load_door_approach(world, phys, grid, start, pivot, FormId(door))
        };
        assert!(approach(&mut phys, sim, &grid).is_none(), "void");
        phys.world
            .add_static_box(base + 7, at(-320., -5.), [400., 300., 5.]);
        phys.world.update_queries();
        assert!(crate::navmesh::offset_door(sim, FormId(door)));
        let stand = approach(&mut phys, sim, &grid).expect("supported offset threshold");
        assert!(crate::navmesh::first_hit_door(
            &mut phys,
            stand.pos,
            pivot.pos,
            FormId(door)
        ));
        assert!(!crate::navmesh::first_hit_door(
            &mut phys,
            anchor,
            pivot.pos,
            FormId(door)
        ));
        assert!(!crate::navmesh::first_hit_door(
            &mut phys,
            stand.pos,
            pivot.pos,
            FormId(peer)
        ));
        let live = sim.get(FormId(peer)).unwrap();
        let original = live.pos;
        live.pos[2] += 50.;
        assert!(approach(&mut phys, sim, &grid).is_none());
        sim.get(FormId(peer)).unwrap().pos = original;
        assert!(distance(stand.pos, pivot.pos) <= 80.);
        assert!(
            approach(&mut phys, sim, &road(false, true)).is_none(),
            "disabled connector"
        );
        assert!(
            approach(&mut phys, sim, &road(true, false)).is_none(),
            "disconnected"
        );
        let mut split = road(true, true);
        split.add_subspace(fnv_nav::pathgrid::SubSpaceVolume::axis_aligned(
            base + 8,
            space,
            at(-115., 60.),
            [4., 200., 200.],
        ));
        assert!(approach(&mut phys, sim, &split).is_none());
        sim.set_enabled(FormId(peer), false).unwrap();
        assert!(approach(&mut phys, sim, &grid).is_none());
        sim.set_enabled(FormId(peer), true).unwrap();
        let changed = ScriptState::over_plugins(&[plugin(false), plugin(true)]);
        let patched = &changed.rt.as_ref().unwrap().game.world;
        assert_eq!(
            patched
                .placed
                .get(FormId(peer))
                .unwrap()
                .teleport
                .unwrap()
                .pos[2],
            320.
        );
        assert!(
            approach(&mut phys, patched, &grid).is_none(),
            "winning landing is upstairs"
        );
        for x in [-15., -120.] {
            phys.world
                .add_static_box(base + 9, at(x, 90.), [3., 200., 90.]);
            phys.world.update_queries();
            assert!(approach(&mut phys, sim, &grid).is_none(), "blocked at {x}");
            phys.world.remove_ref(base + 9);
            phys.world.update_queries();
        }
    }
}
