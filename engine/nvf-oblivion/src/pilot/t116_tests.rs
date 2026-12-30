use super::*;
use nvf_play::phys::PhysState;
#[test]
fn t116_installed() {
    use crate::ai::*;
    use fnv_game::oblivion_systems::OblivionPackageType as P;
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
    let sim = nvf_play::sim::SimState::new_with_mod_roots(lo, schema, index, &[]);

    use crate::nav::OblivionNavMode::Hybrid;
    use crate::navmesh::OblivionRuntimeNavCache;
    use fnv_nav::{pathgrid::PathGrids, NavGraph, PathParams};

    use fnv_sim::FormId;
    use nvf_play::phys::cells::PhysCell;

    let here = Place {
        space: Space::World(60),
        pos: [84806.19, -139389.08, 274.83173],
    };
    let dest = Place {
        space: Space::World(180487),
        pos: sim.refs.get(FormId(0x2c40c)).unwrap().pos,
    };
    let mut script = nvf_play::script::ScriptState::over_plugins(plugins);
    let mut params = PathParams {
        open_locked: true,
        ..default()
    };
    filter_player_portals(
        &grid,
        &nav,
        &script.rt.as_ref().unwrap().game,
        &sim.world,
        here,
        dest,
        &mut params,
        true,
    );
    let (anchor, child) = travel_approach(&grid, &nav, here, dest, &params, sim.refs).unwrap();
    let markers = nvf_play::pipboy::data::read::markers(lo, schema, sim.refs);
    let candidates = candidate_markers(
        &markers,
        &DataState::default(),
        sim.refs,
        60,
        here,
        anchor,
        child,
        &[],
        None,
        Some(&script),
    );
    let landing = candidates.iter().find(|c| c.1 == 0x8b70).unwrap().2;
    for pos in [here.pos, [66301.87, -31526.36, 633.1988]] {
        let origin = Place { pos, ..here };
        let choices = candidate_markers(
            &markers,
            &DataState::default(),
            sim.refs,
            60,
            origin,
            anchor,
            child,
            &[],
            None,
            Some(&script),
        );
        let best = choose_landing(
            &grid,
            &nav,
            &sim.world,
            dest,
            &params,
            child,
            distance(pos, anchor.pos),
            choices,
        );
        assert_eq!(best.map(|c| c.1), Some(0x8b70));
    }
    assert_eq!(landing.space, dest.space);

    let g = &mut script.rt.as_mut().unwrap().game;
    g.cfg.answer_ok_boxes = true;
    g.cfg.package_interval = Some(1.);
    let q = FormId(0x2466e);
    g.start_quest(q);
    let cell = FormId(139912);
    g.set_loaded([cell].into_iter().collect());
    for (j, x) in [0x32a16, 0x32a17, 0x32a18].into_iter().enumerate() {
        g.set_actor_place(
            FormId(x),
            Some(cell),
            [1566., 5460. - j as f32 * 93., -928.],
            0.,
        )
        .unwrap();
    }
    g.world.get(FormId::PLAYER_REF).unwrap().cell = Some(cell);
    assert!(g.set_stage(q, 50));
    let leader = FormId(0x32a16);
    let follower = FormId(0x32a18);
    let door = FormId(0x222a4);
    assert_eq!(g.evaluate_package(leader), Some(FormId(0x17d7e)));
    assert_eq!(g.evaluate_package(follower), Some(FormId(0x17d7c)));
    assert!(actor_can_attempt_local_door(g, leader, door));
    assert!(!actor_can_attempt_local_door(g, FormId::PLAYER_REF, door));
    g.world.set_enabled(door, false).unwrap();
    assert!(!actor_can_attempt_local_door(g, leader, door));
    g.world.set_enabled(door, true).unwrap();
    for (cell, world, pos) in [
        (139912, 0, [1535.3915, 5987.215, -991.3346]),
        (0x2c11f, 180487, landing.pos),
        (0x1bd20, 0x2c108, [34427.1, 68001.2, 3520.3]),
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
            let (cx, cy) = fnv_world::cell_of(pos[0], pos[1]);
            for x in cx - 1..=cx + 1 {
                for y in cy - 1..=cy + 1 {
                    phys.load(&ctx, PhysCell::Exterior(x, y));
                }
            }
        }
        phys.world.update_queries();
        let mut cache = OblivionRuntimeNavCache::default();
        let start = Place { space, pos };
        if space == dest.space {
            phys.player = Some(phys.world.add_character(0, default(), pos));
            // Landing in the city does not authorize passage into a walled
            // compound. Only the winning lock state may admit a portal.
            let mut access = PathParams::default();
            filter_player_portals(&grid, &nav, g, &g.world, start, dest, &mut access, false);
            let route =
                |p: &PathParams, phys: &mut PhysState, cache: &mut OblivionRuntimeNavCache| {
                    route_for_mode(Hybrid, &grid, start, dest, p, &nav, phys, Some(cache), &[])
                };
            assert!(route(&access, &mut phys, &mut cache).is_err());
            for exit in [0x71c19, 0x71c1a] {
                g.world.unlock(FormId(exit)).unwrap();
            }
            let mut access = PathParams::default();
            filter_player_portals(&grid, &nav, g, &g.world, start, dest, &mut access, false);
            let path = route(&access, &mut phys, &mut cache).unwrap().0;
            assert!(path.legs.len() >= 3);
            assert!(path
                .legs
                .iter()
                .filter_map(|l| l.door)
                .all(|d| !g.world.locked_against(FormId::PLAYER_REF, FormId(d.door))));
            assert_eq!(path.legs.last().unwrap().space, dest.space);
            continue;
        }

        let mut ai = OblivionAiSystemState {
            player_cell_id: cell,
            player_space: Some(space),
            player_in_exterior: world != 0,
            player_pos: pos,
            ..default()
        };
        if world != 0 {
            let other = [34382.6, 68011.5, 3584.2];
            let q = FormId(0x35ca8);
            g.start_quest(q);
            g.world.advance_to_hour(12.94).unwrap();
            let speaker = FormId(0x26d9c);
            let listener = FormId(0x26d9e);
            for (id, at) in [(speaker, other), (listener, pos)] {
                g.set_actor_place(id, Some(FormId(cell)), at, 0.).unwrap();
            }
            g.world.get(FormId::PLAYER_REF).unwrap().cell = Some(FormId(cell));
            g.set_loaded([FormId(cell)].into_iter().collect());
            assert!(g.set_stage(q, 90));

            let pkg = g.evaluate_package(speaker).unwrap();
            assert_eq!(pkg, FormId(0x363d4));
            assert!(!crate::steering::interaction_clear(
                &mut phys,
                other,
                pos,
                Some(listener)
            ));
            let wp = [34427., 68001., 3587.];
            let mut walker = OblivionNpcAiState {
                form_id: listener,
                cell_id: cell,
                space: Some(space),
                pos: [pos[0], pos[1], pos[2] + 5.],
                path_waypoints: vec![wp, [34550., 68000., 3585.]],
                current_package: Some(P::Wander),
                ..default()
            };
            apply_npc_live_steering_with_doors(
                Hybrid,
                &mut walker,
                pos,
                0.05,
                &mut phys,
                &[],
                &[],
                &[],
                100.,
                None,
                space,
                grid.subspaces_in(space),
            );
            assert!(walker.verified_vertical_pose && (walker.pos[2] - 3584.56).abs() < 1.);
            let at = walker.pos;
            ai.npcs.insert(
                speaker,
                OblivionNpcAiState {
                    form_id: speaker,
                    cell_id: cell,
                    space: Some(space),
                    pos: other,
                    current_package: Some(P::Find),
                    authoritative_package_id: Some(pkg),
                    package_target_ref: Some(listener),
                    package_target_pos: Some(at),
                    package_target_cell: Some(cell),
                    ..default()
                },
            );
            ai.package_actor_targets.insert(listener);
            ai.loaded_exterior_cells.insert(cell);
            step_scripted_ai_with_world_nav(
                &mut ai,
                0.05,
                |_| (false, false),
                Hybrid,
                space,
                Some(&grid),
                Some(&mut phys),
                Some(&mut cache),
                |_| &[],
                |_| &[],
                |_| &[],
            );

            {
                g.set_actor_place(listener, Some(FormId(cell)), at, 0.)
                    .unwrap();
                let done = std::mem::take(&mut ai.pending_completed_packages);
                commit_tes4_package_activations_and_completions(g, &mut ai, vec![], done);
                assert_eq!(g.quest_state(q).stage(), 91);
            }
            continue;
        }
        let end = sim.refs.get(FormId(0x1770b)).unwrap().pos;
        let marker = Place { space, pos: end };
        let raw = fnv_world::pathgrid::PathGrid::from_load_order(lo);
        ai.pathgrids.insert(cell, raw[&cell].clone());
        let orig = [1566., 5274., -928.];
        for (id, point, kind, target) in [
            (leader, [1566., 5460., -928.], P::Escort, end),
            (follower, orig, P::Travel, orig),
        ] {
            ai.npcs.insert(
                id,
                OblivionNpcAiState {
                    form_id: id,
                    cell_id: cell,
                    space: Some(space),
                    pos: point,
                    current_package: Some(kind),
                    authoritative_package_id: g.extra[&id].current_package,
                    package_target_pos: Some(target),
                    package_target_cell: Some(cell),
                    ..default()
                },
            );
        }
        derive_npc_package_state(g, &mut ai);
        assert_eq!(ai.npcs[&leader].escort_target, Some(follower));
        for _ in 0..20 {
            step_scripted_ai(&mut ai, 0.05, |_| (false, false));
        }
        assert!(ai.npcs[&follower].pos[1] > orig[1] + 30.);

        let route = grid.local_approach(start, marker, &params, &nav).unwrap();
        assert!(crosses_refusal(&mut phys, &route.legs[0].points, &[door.0]));

        for _ in 0..1800 {
            step_scripted_ai(&mut ai, 0.05, |_| (false, false));
            let requests = collect_headless_route_door_requests(g, &ai);
            if !requests.is_empty() {
                dispatch_local_doors(g, requests);
            }
            if !ai.pending_completed_packages.is_empty() {
                let done = std::mem::take(&mut ai.pending_completed_packages);

                commit_tes4_package_activations_and_completions(g, &mut ai, vec![], done);
                break;
            }
        }

        assert!(g.world.peek(door).is_some_and(|d| d.open));
        assert_eq!(g.quest_state(q).stage(), 52);
        let exit = FormId(0x226a2);
        for id in [leader, follower] {
            g.set_actor_place(id, Some(FormId(cell)), ai.npcs[&id].pos, 0.)
                .unwrap();
        }
        let tick = |g: &mut fnv_game::Game<'_>| {
            use fnv_game::game::{event, InstKey, RunCtx};
            g.run_event(
                InstKey::Quest { quest: q },
                FormId(0x2480b),
                event::GAME_MODE,
                None,
                RunCtx {
                    quest: Some(q),
                    ..default()
                },
            );
        };
        g.world.get(FormId::PLAYER_REF).unwrap().pos = pos;
        tick(g);
        assert_eq!(g.quest_state(q).stage(), 52);
        g.world.get(FormId::PLAYER_REF).unwrap().pos = end;
        tick(g);
        assert_eq!(g.quest_state(q).stage(), 54);
        assert!(!g.world.locked_against(FormId::PLAYER_REF, exit));
        let exit_goal = Place {
            space,
            pos: sim.refs.get(exit).unwrap().pos,
        };
        let entry = sim.refs.get(exit).unwrap().teleport.unwrap();
        // The pivot is high in the lintel. Check the directed path to
        // the reverse XTEL's authored standing position on this side.
        let approach = sim.refs.get(entry.door).unwrap().teleport.unwrap().pos;
        let walking = PathParams {
            doors: false,
            ..default()
        };
        assert!(distance(approach, exit_goal.pos) < 128.);
        assert!(grid
            .route(
                marker,
                Place {
                    space,
                    pos: approach
                },
                &walking,
                &nav
            )
            .is_ok());
        for (id, cell, start) in [
            (0x270e2, 139906, entry.pos),
            (
                0x4bed7,
                160498,
                sim.refs.get(FormId(0x270e2)).unwrap().teleport.unwrap().pos,
            ),
        ] {
            let space = Space::Interior(cell);
            let goal = Place {
                space,
                pos: sim.refs.get(FormId(id)).unwrap().pos,
            };
            assert!(grid
                .route(Place { space, pos: start }, goal, &walking, &nav)
                .is_ok());
        }
    }
}
#[test]
fn t116_street_recovery_requires_invalid_lower_pose_and_clear_support() {
    use crate::ai::*;
    use nvf_play::phys::cells::PhysCell;
    for (id, rise, ceiling, loaded, second, should_lift) in [
        (1400u32, 64., false, true, true, true),
        (0x070012ab, 60., false, true, true, true),
        (1500, 64., true, true, true, false),
        (1800, 64., false, false, true, false),
        (1900, 64., false, true, false, false),
        (2100, 160., false, true, true, false),
    ] {
        let mut phys = PhysState::default();
        phys.world =
            nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(default()));
        phys.worldspace = id;
        if loaded {
            phys.cells.insert(PhysCell::Exterior(0, 0), default());
        }
        phys.world.add_terrain((0, 0), &vec![0.; 33 * 33]);
        assert!(phys
            .world
            .add_static_box(id + 1, [900., 900., rise - 4.], [120., 120., 4.]));
        if ceiling {
            assert!(phys
                .world
                .add_static_box(id + 2, [900., 900., rise + 90.], [120., 120., 4.]));
        }
        phys.world.update_queries();
        let prev = [900., 900., 0.];
        let mut npc = OblivionNpcAiState {
            pos: [900., 900., 4.],
            path_waypoints: vec![[900., 900., rise]],
            ..default()
        };
        if second {
            npc.path_waypoints.push([960., 900., rise]);
        }
        apply_npc_live_steering_with_doors(
            crate::nav::OblivionNavMode::Hybrid,
            &mut npc,
            prev,
            0.05,
            &mut phys,
            &[],
            &[],
            &[],
            100.,
            None,
            Space::World(id),
            &[],
        );
        assert_eq!(npc.verified_vertical_pose, should_lift, "{id}");
        assert_eq!(npc.waypoint_idx, usize::from(should_lift));
        assert!(npc.tentative_arrival.is_none());
    }
}
