use super::*;
use fnv_nav::{pathgrid::PathGrids, NavGraph};
#[test]
fn t158b_installed() {
    let Ok(root) = std::env::var("NVF_OBLIVION_DATA") else {
        return;
    };
    let data = crate::test_fixtures::data_dir(&root);
    let schemas = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    nvf_assets::data::set_oblivion_game(true);
    let names = ["Oblivion.esm", "DLCShiveringIsles.esp"];
    let plugins = Box::leak(Box::new(
        names.map(|n| fnv_esm::Plugin::open(&data.join(n)).unwrap()),
    ));
    let lo = Box::leak(Box::new(fnv_esm::LoadOrder::new(plugins).unwrap()));
    let schema = Box::leak(Box::new(
        fnv_esm::Schema::load_dir(schemas.join("oblivion")).unwrap(),
    ));
    let index = Box::leak(Box::new(fnv_world::WorldIndex::build(lo, schema)));
    let assets =
        nvf_assets::data::GameData::open_for_plugins(&data, &names, &schemas.join("nif")).unwrap();
    let mut nav = NavGraph::default();
    let grid = PathGrids::load(lo, schema, index, &mut nav);
    let sim = nvf_play::sim::SimState::new_with_mod_roots(lo, schema, index, &[]);

    use crate::nav::OblivionNavMode::Hybrid;
    let sc = nvf_play::script::ScriptState::over_plugins(plugins);
    let initial = &sc.rt.as_ref().unwrap().game;
    for raw in [0x15235, 0x90676] {
        let id = FormId(raw);
        let r = sim.refs.get(id).unwrap();
        let w = sim.refs.world_of(r.cell.unwrap()).unwrap();
        let peer = r.teleport.unwrap().door;
        eprintln!(
            "prior {id:?} peer={peer:?} landing={:?} hint={:?}",
            sim.refs.get(peer).unwrap().teleport,
            door_hint(Hybrid, &sim.world, Space::World(w.0), id)
        );
        assert_eq!(sim.forms.sig(r.base), Some(*b"DOOR"));
        assert_eq!(
            door_hint(Hybrid, &sim.world, Space::World(w.0), id),
            Ok(Some(sim.refs.get(peer).unwrap().teleport.unwrap().pos))
        );
    }
    let mut count = 0;
    for (raw, mut pos) in [
        (0x6d31b, [42335.34, 20581.207, 2901.382]),
        (0x30408, [26296.814, 150956.03, 25964.83]),
        (0x12c9c, [45000.723, 18955.023, 3717.3142]),
        (0x12ca3, [45000.723, 18955.023, 3717.3142]),
        (0x253fb, [0.; 3]),
    ] {
        let id = FormId(raw);
        let door = sim.refs.get(id).unwrap();
        let world = sim.refs.world_of(door.cell.unwrap()).unwrap().0;
        let peer = door.teleport.unwrap().door;
        let landing = sim.refs.get(peer).unwrap().teleport.unwrap().pos;
        let space = Space::World(world);
        let goal = Place {
            space,
            pos: door.pos,
        };
        let balcony = raw == 0x253fb;
        if balcony {
            pos = landing;
        }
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

        if balcony {
            let street = phys
                .ground_below([pos[0], pos[1], pos[2] - 80.], 0., 2000.)
                .unwrap();
            pos = street.point;
            pos[2] += 1.;
            phys.world
                .place_character(phys.player.as_mut().unwrap(), pos);
        }
        phys.player.as_mut().unwrap().grounded = true;
        let here = Place { space, pos };
        let eye = (Vec3::from(pos) + Vec3::Z * 112.).to_array();
        let selected =
            crate::navmesh::load_door_approach(&sim.world, &mut phys, &grid, here, goal, id);
        let queue = PlannedPortalQueue::default();
        let visible = surface_stance(&mut phys, &grid, here, goal, id, eye, None, true);
        let at_face = has_surface(&mut phys, id, eye, None);
        eprintln!("{id:?} feet={pos:?} landing={landing:?} pivot={goal:?} selected={selected:?} bounds={:?} visible={visible} face={at_face} queue={queue:?}",phys.world.ref_collision_box(raw));
        let floor = supported(&mut phys, pos, 12., 12.);
        let ray = phys.ground_below(pos, 12., 48.);
        let cp = phys.player.as_ref().unwrap().params;
        eprintln!(
            "floor={floor:?} ground={ray:?} clearance={} present={} peer={} LOS={} ",
            ray.is_some_and(|r| crate::steering::portal_landing_clear(
                &mut phys,
                r.point,
                cp.radius,
                cp.height,
                cp.stair_step_height,
                &[]
            )),
            sim.present(raw),
            sim.present(peer.0),
            crate::steering::diagnose_los_walkable_failure(&mut phys, pos, door.pos, &[])
        );
        let hint = door_hint(Hybrid, &sim.world, space, id).unwrap().unwrap();
        assert_eq!(hint, landing);

        let mut params = fnv_nav::PathParams {
            opens_doors: true,
            max_expanded: 5000,
            ..default()
        };
        exclude_unusable_oblivion_doors(&grid, &nav, initial, here, goal, &[], &mut params);
        eprintln!(
            "access={} locked={} navlock={:?} partner={:?} refused={} disabled={}",
            frontier_accessible(&grid, &nav, goal, &params),
            initial.door_locked_against(FormId::PLAYER_REF, id),
            nav.door_locks.get(&raw),
            nav.door_locks.get(&peer.0),
            params.refused_doors.contains(&raw),
            nav.disabled_doors.contains(&raw)
        );
        let mut cache = crate::navmesh::OblivionRuntimeNavCache::default();
        let local = physical_path(
            &mut phys,
            &grid,
            &nav,
            &params,
            here,
            goal,
            id,
            eye,
            None,
            &mut cache,
            true,
            Some(hint),
        );
        let raw_route = route_with_portal_queue(
            &mut default(),
            Hybrid,
            index,
            &grid,
            here,
            selected.unwrap_or(goal),
            &params,
            &nav,
            &mut phys,
            Some(&mut cache),
            &[],
            &mut None,
        );
        eprintln!(
            "local={:?} raw={:?}",
            local.as_ref().map(|p| p.end()),
            raw_route.as_ref().map(|(r, _)| r.path().end())
        );
        let mut proposal = PlannedPortalQueue::default();
        // Drive the actual multi-frame door dispatch; no physical step
        // until a verified plan has been returned. Preserve the baseline
        // full-face and raw-coordinate probes above.
        let mut search = DoorSearch::default();
        let mut travel = ExteriorTravel::default();
        let mut prefix = None;
        for frame in 0..120 {
            let (result, local) = search.advance(
                &mut travel,
                &mut proposal,
                index,
                &grid,
                &nav,
                &mut phys,
                &params,
                here,
                goal,
                goal,
                id,
                hint,
                eye,
                None,
                &[],
                |_, _, _| {
                    Err(RouteFailure::NoValidApproach {
                        which: "no prefix",
                        at: goal.pos,
                    })
                },
            );
            if matches!(result, Err(RouteFailure::Pending(_))) {
                continue;
            }
            eprintln!("door dispatch frame={frame} local={local}");
            if local {
                prefix = Some(result);
            }
            break;
        }
        assert!(search.cursor().is_none());
        eprintln!(
            "prefix={:?}",
            prefix
                .as_ref()
                .map(|p| p.as_ref().map(|r| (r.path().end(), r.path().length)))
        );
        if balcony {
            assert!(local.is_none() && !visible && prefix.is_none());
            // Independently load the upper starting pose. A visible face
            // there is not a license to reach it from the street below.
            let upper = supported(&mut phys, landing, 48., 48.).unwrap();
            phys.world
                .place_character(phys.player.as_mut().unwrap(), upper);
            phys.player.as_mut().unwrap().grounded = true;
            assert!(surface_stance(
                &mut phys,
                &grid,
                Place { pos: upper, space },
                goal,
                id,
                [upper[0], upper[1], upper[2] + 112.],
                None,
                true
            ));
            continue;
        }
        assert!(local.is_none() && raw_route.is_err());
        let Some(Ok(progress)) = prefix else { continue };
        let mut run = Traversal::default();
        let path = run.install(here, goal, progress, true);
        let mut f = fnv_nav::Follower::new(path);
        f.arrive_radius = 28.;
        f.goal_radius = proposal.frontier_radius().unwrap();
        let mut avoid = crate::steering::AvoidState::default();
        let mut reached = false;

        for _ in 0..(60 * (12 + (f.path.length / 80.) as usize)) {
            use nvf_play::player::*;
            let feet = phys.player.as_ref().unwrap().feet;
            crate::navmesh::prepare_climb(&mut f);
            let step = run.steer_player(Hybrid, &mut f, &mut phys, feet, 1. / 60.);
            let Some(fnv_nav::Steer::Walk { dir, target, .. }) = step else {
                let at = Place { space, pos: feet };
                let ack = run.acknowledge(at, goal, &proposal, None);
                let seen = surface_stance(
                    &mut phys,
                    &grid,
                    at,
                    goal,
                    id,
                    [feet[0], feet[1], feet[2] + EYE_HEIGHT],
                    None,
                    true,
                );
                eprintln!("stop={step:?} feet={feet:?} ack={ack} seen={seen}");
                reached = matches!(step, Some(fnv_nav::Steer::Arrived))
                    && ack
                    && surface_handoff(&proposal, true, seen);
                break;
            };
            let mut hd = dir[0].atan2(dir[1]);
            let mut mi = MoveIntent {
                forward: 1.,
                ..default()
            };
            if !crate::navmesh::climb_leg(&f) {
                steer_pilot_walk_with_context(
                    Hybrid,
                    feet,
                    dir,
                    target,
                    &mut phys,
                    &[],
                    &[],
                    &mut avoid,
                    1. / 60.,
                    &None,
                    0.,
                    &mut mi,
                    &mut hd,
                );
            }
            if !crate::navmesh::climb_input(&mut phys, &f, hd, &[], &mut mi) {
                constrain_route_intent(&mut phys, feet, hd, &mut mi, Some(target), &[]);
            }
            phys.world.move_character(
                phys.player.as_mut().unwrap(),
                fnv_phys::CharacterInput {
                    velocity: velocity(
                        &mi,
                        hd,
                        MoveSpeeds {
                            walk: 86.,
                            run: 150.,
                        },
                    ),
                    jump: mi.jump,
                    ..default()
                },
            );
        }
        eprintln!(
            "final={:?} next={} at={:?}",
            phys.player.as_ref().unwrap().feet,
            f.next,
            f.path.legs[0].points.get(f.next)
        );
        if reached {
            let feet = phys.player.as_ref().unwrap().feet;
            let pc = FormId::PLAYER_REF;
            let cell = sim.refs.world_cell_at(FormId(world), feet).unwrap();
            let cold = |g: &fnv_game::Game<'static>| {
                use fnv_game::snapshot_serde::{snapshot_from_slice, snapshot_to_vec};
                let snap = snapshot_from_slice(&snapshot_to_vec(&g.snapshot()).unwrap()).unwrap();
                let w = fnv_sim::World::restore(g.world.forms, g.world.placed, &snap.sim).unwrap();
                fnv_game::Game::restore(g.data, w, g.cfg, &snap).unwrap()
            };
            let mut g = cold(initial);
            g.set_actor_place(pc, Some(cell), feet, 0.).unwrap();
            let mut g = cold(&g);
            assert_eq!(door_hint(Hybrid, &g.world, space, id), Ok(Some(hint)));
            let mut denied = cold(&g);
            denied.world.lock(id, Some(100)).unwrap();
            assert_eq!(
                denied
                    .activate(pc, id, fnv_game::game::ActMode::Hand)
                    .unwrap()["result"],
                "locked"
            );
            assert_eq!(denied.cell_of(pc), Some(cell));
            let answer = g.activate(pc, id, fnv_game::game::ActMode::Hand).unwrap();
            eprintln!("{id:?} activation={answer:?}");
            if initial.door_locked_against(pc, id) {
                assert_eq!(answer["result"], "locked");
                assert_eq!(cold(&g).cell_of(pc), Some(cell));
                let mut opened = cold(initial);
                opened.set_actor_place(pc, Some(cell), feet, 0.).unwrap();
                opened.world.unlock(id).unwrap();
                opened.world.unlock(peer).unwrap();
                let transfer = opened
                    .activate(pc, id, fnv_game::game::ActMode::Hand)
                    .unwrap();
                eprintln!("unlocked={transfer:?}");
                assert_eq!(transfer["result"], "teleported");
                assert_eq!(cold(&opened).cell_of(pc), opened.cell_of(peer));
            } else {
                assert_eq!(answer["result"], "teleported");
                assert_eq!(cold(&g).cell_of(pc), g.cell_of(peer));
            }
            count += 1;
        }
    }
    assert_eq!(count, 4);
}

#[test]
fn t158b_remapped_landing_and_denials() {
    use crate::nav::OblivionNavMode::Hybrid;
    use nvf_play::phys::cells::{PhysCell, Space as Active};
    for (world, axis, label) in [(7090, 0, "Passage"), (11900, 1, "Durchgang")] {
        let space = Space::World(world);
        let id = FormId(world + 2);
        let at = |d: f32, z: f32| {
            let mut p = [3400., 3400., z];
            p[axis] += d;
            p
        };
        let goal = Place {
            space,
            pos: at(0., 125.),
        };
        let hint = at(-84., 1.);
        let base = |peer| super::t157a_tests::leaf(world, label, goal.pos, hint, peer, false);
        let mut data = ScriptState::over_plugins(&[base(true)]);
        let game = &mut data.rt.as_mut().unwrap().game;
        assert_eq!(door_hint(Hybrid, &game.world, space, id), Ok(Some(hint)));
        let mut ph = scene();
        ph.reset(Active::Exterior);
        ph.worldspace = world;
        let cell = PhysCell::Exterior(0, 0);
        ph.cells.insert(cell, default());
        let mut body = ph.world.add_character(0, default(), at(-2800., 1.));
        body.grounded = true;
        ph.player = Some(body);
        let mut size = [90., 90., 120.];
        size[axis] = 6.;
        ph.world
            .add_static_box(world + 11, at(-1450., -10.), [1800., 1800., 10.]);
        let pts: Vec<_> = (0..=12).map(|i| at(-2800. + i as f32 * 224., 1.)).collect();
        let course = super::chord_tests::course(world, &pts);
        let grid = PathGrids::assemble([(world, course)].into(), |_| Some(space));
        let plan = |p: &mut PhysState,
                    start: f32,
                    params: &fnv_nav::PathParams,
                    queue: &mut PlannedPortalQueue| {
            let here = Place {
                space,
                pos: at(start, 1.),
            };
            p.world
                .place_character(p.player.as_mut().unwrap(), here.pos);
            p.player.as_mut().unwrap().grounded = true;
            p.world.update_queries();
            door_prefix(
                queue,
                &default(),
                &grid,
                &default(),
                p,
                params,
                here,
                goal,
                id,
                hint,
                at(start, 113.),
                None,
            )
        };
        assert!(plan(&mut ph, -2800., &default(), &mut default()).is_none());
        ph.world.add_static_box(id.0, at(0., 120.), size);
        for start in [-2800., -396.] {
            let mut queue = PlannedPortalQueue::default();
            let Some(Ok(RouteProgress::Frontier {
                objective,
                destination,
                ..
            })) = plan(&mut ph, start, &default(), &mut queue)
            else {
                panic!("no frontier {start}")
            };
            assert_eq!(destination, goal);
            assert_eq!(queue.surface_frontier(), Some(objective));
            assert!(plan(&mut ph, start, &default(), &mut queue).is_none());
        }
        let airborne = Place {
            pos: at(-84., 18.),
            space,
        };
        assert!(!surface_stance(
            &mut ph,
            &grid,
            airborne,
            goal,
            id,
            at(-84., 130.),
            None,
            true
        ));
        let mut denied = fnv_nav::PathParams::default();
        denied.refused_doors.push(id.0);
        assert!(plan(&mut ph, -396., &denied, &mut default()).is_none());
        let mut blocked = PlannedPortalQueue::default();
        blocked.waiting_link = Some(1);
        assert!(plan(&mut ph, -396., &default(), &mut blocked).is_none());
        assert_eq!(blocked.waiting_link(), Some(1));
        let mut wall = [2000., 2000., 300.];
        wall[axis] = 8.;
        ph.world.add_static_box(world + 12, at(-190., 120.), wall);
        assert!(plan(&mut ph, -396., &default(), &mut default()).is_none());
        ph.world.remove_ref(world + 12);
        ph.world.remove_ref(world + 11);
        assert!(plan(&mut ph, -396., &default(), &mut default()).is_none());
        // Isolated footprint with dry air between it and the approach.
        ph.world
            .add_static_box(world + 13, at(-84., -10.), [65., 65., 10.]);
        ph.world
            .add_static_box(world + 14, at(-396., -10.), [65., 65., 10.]);
        assert!(plan(&mut ph, -396., &default(), &mut default()).is_none());
        let peer = game.world.placed.get(id).unwrap().teleport.unwrap().door;
        game.world.get(peer).unwrap().pos[0] += 100.;
        assert!(door_hint(Hybrid, &game.world, space, id).is_err());
        let one_way = ScriptState::over_plugins(&[super::t157a_tests::linked_leaf(
            world, label, goal.pos, hint, true, false, false,
        )]);
        assert_eq!(
            door_hint(Hybrid, &one_way.rt.as_ref().unwrap().game.world, space, id),
            Ok(None)
        );
        let absent = ScriptState::over_plugins(&[base(false)]);
        assert!(door_hint(Hybrid, &absent.rt.as_ref().unwrap().game.world, space, id).is_err());
        let patch = super::t157a_tests::leaf(world, label, goal.pos, hint, true, true);
        let current = ScriptState::over_plugins(&[base(true), patch]);
        let g = &current.rt.as_ref().unwrap().game;
        assert_eq!(g.world.placed.get(id).unwrap().scale, Some(2.));
        assert!(g.world.lock_of(id).unwrap().locked);
    }
}
