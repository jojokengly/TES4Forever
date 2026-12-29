use super::*;
use nvf_play::phys::{cells::PhysCell, LoadCtx};

use super::t138b_tests::{route, run_tail};
#[test]
fn t141c_installed() {
    installed(Scenario::Local);
}

#[test]
fn t143c_installed() {
    installed(Scenario::Travel);
}
#[test]
fn t143c_remote_installed() {
    installed(Scenario::Remote);
}

enum Scenario {
    Local,
    Travel,
    Remote,
}
fn installed(scenario: Scenario) {
    let extend = matches!(scenario, Scenario::Travel | Scenario::Remote);
    let water = matches!(scenario, Scenario::Remote);
    let Some(root) = std::env::var_os("NVF_OBLIVION_DATA") else {
        return;
    };
    use std::path::Path as FsPath;
    let dir = crate::test_fixtures::data_dir(&root);
    let schemas = FsPath::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    nvf_assets::data::set_oblivion_game(true);
    let names = ["Oblivion.esm", "Knights.esp", "DLCVileLair.esp"];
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

    use crate::ai::*;
    use fnv_sim::FormId;
    let params = PathParams {
        max_expanded: 5000,
        ..default()
    };
    let play_data = |space: Space, pos: Point| {
        let (world, interior) = match space {
            Space::Interior(c) => (60, Some(c)),
            Space::World(w) => (w, None),
        };
        nvf_play::PlayData {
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
        }
    };
    let make_phys = |space: Space, pos: Point| {
        let play = play_data(space, pos);
        let interior = play.interior;
        let world = play.world;
        let ctx = LoadCtx {
            d: &play,
            sim: &sim,
            data: Some(&assets),
        };
        let mut phys = PhysState::default();
        phys.world =
            nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(default()));
        if let Some(c) = interior {
            phys.reset(nvf_play::phys::cells::Space::Interior(c));
            phys.load(&ctx, PhysCell::Interior(c));
        } else {
            phys.set_world(&play, world);
            for (x, y) in nvf_play::phys::cells::wanted(fnv_world::cell_of(pos[0], pos[1])) {
                phys.load(&ctx, PhysCell::Exterior(x, y));
            }
        }
        phys.player = Some(phys.world.add_character(0, default(), pos));
        phys.world.update_queries();
        phys
    };

    let space = Space::World(60);
    if !extend {
        let exit = sim
            .refs
            .get(FormId(0x1001858))
            .unwrap()
            .teleport
            .unwrap()
            .pos;
        // Rebuild the route from persisted feet, never a cached path or
        // synthetic surface teleport, after restoring a deep exterior save.
        let settled = {
            use fnv_game::snapshot_serde::{snapshot_from_slice, snapshot_to_vec};
            let mut sc = nvf_play::script::ScriptState::over_plugins(plugins);
            let game = &mut sc.rt.as_mut().unwrap().game;
            let player = game.world.get(FormId::PLAYER_REF).unwrap();
            player.pos = [56472., 31784., -1127.9454];
            player.cell = Some(FormId(0x5fd2));
            let snap = snapshot_from_slice(&snapshot_to_vec(&game.snapshot()).unwrap()).unwrap();
            let world =
                fnv_sim::World::restore(game.world.forms, game.world.placed, &snap.sim).unwrap();
            let restored = fnv_game::Game::restore(game.data, world, game.cfg, &snap).unwrap();
            restored.world.peek(FormId::PLAYER_REF).unwrap().pos
        };
        assert_eq!(settled, [56472., 31784., -1127.9454]);
        for (pos, destination) in [
            (settled, [-14437.019, -18640.393, 1213.348]),
            (exit, [58880., 32512., 32.]),
        ] {
            let mut phys = make_phys(space, pos);
            let start = Place { space, pos };
            let goal = Place {
                space,
                pos: destination,
            };
            let result = route(&grid, &nav, &mut phys, start, goal, &params).unwrap();
            assert!(result.expanded <= params.max_expanded);
            assert_eq!(result.end(), Some(destination));
            let pts = &result.legs[0].points;
            assert_eq!(pts[0], pos);
            assert!(pts[1][2] > pos[2] + 500.);
            assert!(swim(&mut phys, &grid, space, pos, pts[1]));
            let mut f = fnv_nav::Follower::new(result);
            f.next = 1;
            phys.player.as_mut().unwrap().swimming = true;
            let (mut heading, mut pitch) = (0., 0.);
            for _ in 0..900 {
                let c = phys.player.as_ref().unwrap();
                if c.feet[2] > -115. {
                    break;
                }
                let (h, v, w) = swim_control(&phys, &mut f, c.feet, heading, pitch, 0.1).unwrap();
                (heading, pitch) = (h, v);
                let [x, y, z] = nvf_play::player::swim_velocity(
                    &nvf_play::player::MoveIntent {
                        forward: w,
                        ..default()
                    },
                    h,
                    v,
                    nvf_play::player::SWIM_SPEEDS,
                );
                phys.world.move_character(
                    phys.player.as_mut().unwrap(),
                    fnv_phys::CharacterInput {
                        velocity: [x, y],
                        vertical: z,
                        ..default()
                    },
                );
            }
            assert!(phys.player.as_ref().unwrap().feet[2] > -115.);
        }

        for (pos, id) in [
            ([140700.75, -55922.477, 580.52026], 0x366cd),
            ([140511., -58197., 24.], 0x366cd),
            ([121023.21, -182234.7, 269.79153], 0x2001319),
        ] {
            let mut phys = make_phys(space, pos);
            let from = Place { space, pos };
            let goal = Place {
                space,
                pos: sim.refs.get(FormId(id)).unwrap().pos,
            };
            let mut access = params.clone();
            if let Some(lock) = sim.world.lock_of(FormId(id)).filter(|l| l.locked) {
                assert!(route(&grid, &nav, &mut phys, from, goal, &access).is_err());
                access.keys.push(lock.key.unwrap().0);
            }
            let p = route(&grid, &nav, &mut phys, from, goal, &access).unwrap();
            assert!(p.expanded <= params.max_expanded);
            if id == 0x366cd {
                let leg = &p.legs[0];
                let hop = leg.hops.first().unwrap();
                let a = leg.points[hop.point];
                let b = leg.points[hop.point + 1];
                assert!(!hop.up);
                let ch = phys.player.as_mut().unwrap();
                phys.world.place_character(ch, a);
                ch.grounded = true;
                let mut f = fnv_nav::Follower::new(p.clone());
                f.next = hop.point + 1;
                assert!(climb_leg(&f));
                let mut intent = nvf_play::player::MoveIntent {
                    forward: 1.,
                    ..default()
                };
                assert!(climb_input(
                    &mut phys,
                    &f,
                    (b[0] - a[0]).atan2(b[1] - a[1]),
                    grid.subspaces_in(space),
                    &mut intent
                ));
                assert!(intent.walk && !intent.jump);
                for _ in 0..360 {
                    let ch = phys.player.as_mut().unwrap();
                    if ch.swimming {
                        break;
                    }
                    let dir = (Vec3::from(b) - Vec3::from(ch.feet))
                        .truncate()
                        .normalize_or_zero();
                    phys.world.move_character(
                        ch,
                        fnv_phys::CharacterInput {
                            velocity: (dir * 106.).into(),
                            ..default()
                        },
                    );
                }
                let c = phys.player.as_ref().unwrap();

                assert!(c.swimming);
            }
            run_tail(&mut phys, &grid, &p, goal, id);
        }
    }
    if water {
        let remote = [115370.164, -61574.777, 146.68674];
        let mut streamed = make_phys(space, remote);
        let id = FormId(0x366cd);
        let mut sc = nvf_play::script::ScriptState::over_plugins(&plugins[..1]);
        let game = &mut sc.rt.as_mut().unwrap().game;
        assert!(!game.present(id));
        assert!(game
            .run_info(FormId(0x366cb), Some(FormId(0x366b8)), false)
            .unwrap());
        assert!(game.present(id));
        let treasure = Place {
            space,
            pos: sim.refs.get(id).unwrap().pos,
        };
        let start = Place { space, pos: remote };
        assert!(!streamed.ready_at(treasure.pos));
        assert!(matches!(
            grid.route(start, treasure, &params, &nav),
            Err(PathError::NoTriangle { which: "goal", .. })
        ));
        let mut queue = crate::pilot::PlannedPortalQueue::default();
        let plan = |queue: &mut crate::pilot::PlannedPortalQueue, from, phys: &mut PhysState| {
            let stance =
                crate::pilot::submerged_container_approach(phys, &grid, treasure, id, 100.)
                    .unwrap_or(treasure);

            if from==start {
                let proposal=crate::pilot::bank_approach(index,&grid,from,stance,&params,&nav,phys,&[]).unwrap();
                for &point in proposal.legs[0].points.iter().take(5){
                    eprintln!("bank anchor={point:?} support={:?} sweep={}",phys.ground_below(point,64.,400.).map(|h|(h.owner,h.point)),crate::steering::diagnose_los_walkable_failure(phys,from.pos,point,&[]));
                }
            }
            crate::pilot::route_with_portal_queue(
                queue,
                crate::nav::OblivionNavMode::Hybrid,
                index,
                &grid,
                from,
                stance,
                &params,
                &nav,
                phys,
                Some(&mut OblivionRuntimeNavCache::default()),
                &[],
                &mut None,
            )
            .map(|(route, source)| (route.into_path(), source))
            .unwrap()
        };

        let play = play_data(space, remote);
        // Newly streamed cells must see the enable from the dialogue script.
        let active = nvf_play::sim::SimState {
            forms: sim.forms,
            refs: sim.refs,
            world: fnv_sim::World::restore(sim.forms, sim.refs, &game.snapshot().sim).unwrap(),
        };
        assert!(active.present(id.0));
        let ctx = LoadCtx {
            d: &play,
            sim: &active,
            data: Some(&assets),
        };
        // Native collision normally streams 3x3. Also exercise a wider
        // 5x5 initial window before returning to the rolling production plan.
        let (cx, cy) = fnv_world::cell_of(remote[0], remote[1]);
        for x in cx - 2..=cx + 2 {
            for y in cy - 2..=cy + 2 {
                let cell = PhysCell::Exterior(x, y);
                if !streamed.cells.contains_key(&cell) {
                    streamed.load(&ctx, cell);
                }
            }
        }
        streamed.world.update_queries();
        assert_eq!(streamed.cells.len(), 25);
        assert!(!streamed.ready_at(treasure.pos));
        let (prefix, source) = plan(&mut queue, start, &mut streamed);
        assert_eq!(source, "swim_approach");
        assert_eq!(queue.pending_dive(), Some(treasure));
        let bank = Place {
            space,
            pos: prefix.end().unwrap(),
        };
        assert_ne!(bank, treasure);
        assert!(prefix.legs[0].points.len() > 2);
        // Replay cell streaming at the graph points. This checks the rolling
        // physics ring independently of the dry follower's steering cadence.
        let mut centers = std::collections::BTreeSet::new();
        for &at in &prefix.legs[0].points {
            if centers.insert(fnv_world::cell_of(at[0], at[1])) {
                let diff = nvf_play::phys::cells::plan(
                    streamed.space,
                    &streamed.cells.keys().copied().collect::<Vec<_>>(),
                    at,
                );
                for old in diff.unload {
                    streamed.unload(old);
                }
                for next in diff.load {
                    streamed.load(&ctx, next);
                }
            }
        }
        assert!(centers.len() >= 7 && streamed.ready_at(treasure.pos));
        streamed.world.update_queries();
        let mut loaded = streamed;
        loaded
            .world
            .place_character(loaded.player.as_mut().unwrap(), bank.pos);

        use fnv_game::snapshot_serde::{snapshot_from_slice, snapshot_to_vec};
        let player = game.world.get(FormId::PLAYER_REF).unwrap();
        player.pos = bank.pos;
        player.cell = Some(FormId(
            index.worldspaces[&60].grid[&fnv_world::cell_of(bank.pos[0], bank.pos[1])],
        ));
        let snap = snapshot_from_slice(&snapshot_to_vec(&game.snapshot()).unwrap()).unwrap();
        let world =
            fnv_sim::World::restore(game.world.forms, game.world.placed, &snap.sim).unwrap();
        *game = fnv_game::Game::restore(game.data, world, game.cfg, &snap).unwrap();
        assert!(game.present(id));
        let resumed = Place {
            space,
            pos: game.world.peek(FormId::PLAYER_REF).unwrap().pos,
        };
        assert_eq!(resumed, bank);
        let (dive, source) = plan(&mut queue, resumed, &mut loaded);

        assert_eq!(source, "swim_bridge");
        assert!(queue.pending_dive().is_none());
        let stance = Place {
            space,
            pos: dive.end().unwrap(),
        };
        assert_ne!(stance, treasure);
        assert!(dist(stance.pos, treasure.pos) <= 100.);
        let leg = &dive.legs[0];
        let hop = leg.hops.first().unwrap();
        assert!(!hop.up);
        let mut follower = fnv_nav::Follower::new(dive.clone());
        follower.next = 1;
        loaded.player.as_mut().unwrap().grounded = true;
        let (mut heading, mut pitch) = (0., 0.);
        for _ in 0..3500 {
            let c = loaded.player.as_ref().unwrap();
            let feet = c.feet;
            if dist(feet, stance.pos) < 14. {
                break;
            }
            let velocity = if c.swimming {
                let Some((h, v, w)) =
                    swim_control(&loaded, &mut follower, feet, heading, pitch, 0.1)
                else {
                    break;
                };
                (heading, pitch) = (h, v);
                nvf_play::player::swim_velocity(
                    &nvf_play::player::MoveIntent {
                        forward: w,
                        ..default()
                    },
                    h,
                    v,
                    nvf_play::player::SWIM_SPEEDS,
                )
            } else {
                while follower.next <= hop.point && dist(leg.points[follower.next], feet) < 16. {
                    follower.next += 1;
                }
                let dir = (Vec3::from(leg.points[follower.next]) - Vec3::from(feet))
                    .truncate()
                    .normalize_or_zero();
                [dir.x * 106., dir.y * 106., 0.]
            };
            loaded.world.move_character(
                loaded.player.as_mut().unwrap(),
                fnv_phys::CharacterInput {
                    velocity: [velocity[0], velocity[1]],
                    vertical: velocity[2],
                    ..default()
                },
            );
        }
        let feet = loaded.player.as_ref().unwrap().feet;
        assert!(
            swim_arrival(&mut loaded, &grid, Place { space, pos: feet }, stance, 24.) == Some(true),
            "{feet:?} next={} {:?}",
            follower.next,
            leg.points
        );
        assert!(dist(feet, treasure.pos) <= 100.);
        assert!(crate::steering::interaction_clear(
            &mut loaded,
            feet,
            treasure.pos,
            Some(id)
        ));
        let player = game.world.get(FormId::PLAYER_REF).unwrap();
        player.pos = feet;
        player.cell = Some(FormId(
            index.worldspaces[&60].grid[&fnv_world::cell_of(feet[0], feet[1])],
        ));
        let result = game
            .activate(FormId::PLAYER_REF, id, fnv_game::game::ActMode::Hand)
            .unwrap();
        assert_eq!(result["result"], "opened_container");
        return;
    }
    let cell = 139906;
    let space = Space::Interior(cell);
    let mut sc = nvf_play::script::ScriptState::over_plugins(&plugins[..1]);
    let g = &mut sc.rt.as_mut().unwrap().game;
    g.cfg.package_interval = Some(1.);
    g.new_game();
    g.cfg.answer_ok_boxes = true;
    let q = FormId(0x2466e);
    g.start_quest(q);
    assert!(g.set_stage(q, 59));
    let player = [2831., 8887., -1375.];
    let mut phys = make_phys(space, player);
    g.set_loaded([FormId(cell)].into_iter().collect());
    let actors = [
        (FormId(0x32a16), [2832., 8935., -1376.]),
        (
            FormId(0x32a17),
            if extend {
                [2891., 8742., -1376.]
            } else {
                [2862., 7590., -1184.]
            },
        ),
        (
            FormId(0x32a18),
            if extend {
                [2877., 8858., -1376.]
            } else {
                [2862., 7634., -1184.]
            },
        ),
    ];
    let mut state = OblivionAiSystemState {
        player_space: Some(space),
        player_cell_id: cell,
        player_pos: player,
        ..default()
    };
    let raw = fnv_world::pathgrid::PathGrid::from_load_order(lo);
    state.pathgrids.insert(cell, raw[&cell].clone());
    for (id, pos) in actors.into_iter().chain([(FormId::PLAYER_REF, player)]) {
        let x = g.world.get(id).unwrap();
        x.cell = Some(FormId(cell));
        x.pos = pos;
    }
    for (id, pos) in actors {
        let mut npc = OblivionNpcAiState {
            form_id: id,
            pos,
            cell_id: cell,
            space: Some(space),
            move_speed: 73.,
            ..default()
        };
        sync_loaded_actor_profile(g, &mut npc, sim.refs.get(id).unwrap().base, false);
        let pid = g.evaluate_package(id);
        let pkg = pid.expect("installed package");
        let def = g.package_def(&pkg).unwrap();
        let loc = match def.location.map(|l| l.kind) {
            Some(fnv_game::package::LocationKind::NearReference(r)) => r,
            _ => None,
        };
        let (target, dest, _) =
            classify_package_refs(def.ty, follow_radius(def), g.package_target(id, def), loc);
        let end = dest.and_then(|r| {
            g.world
                .peek(r)
                .map(|v| v.pos)
                .or_else(|| sim.refs.get(r).map(|v| v.pos))
        });
        apply_authoritative_game_sync(
            &mut npc,
            pid,
            map_package_type(def.ty),
            target,
            Some(cell),
            end,
            None,
        );
        state.npcs.insert(id, npc);
    }
    assert_eq!(g.extra[&actors[0].0].current_package, Some(FormId(0xbf24)));
    let mut cache = OblivionRuntimeNavCache::default();
    assert_eq!(g.quest_state(q).stage(), 59);
    let marker = sim.refs.get(FormId(0xbf0a)).unwrap().pos;
    let mut after = false;
    let mut completions = 0;
    let mut fired = 0;
    for tick in 0..if extend { 700 } else { 90 } {
        for (id, _) in actors {
            let npc = state.npcs.get_mut(&id).unwrap();
            let pid = g.extra[&id].current_package;
            if pid != npc.authoritative_package_id {
                if let Some(def) = pid.and_then(|p| g.package_def(&p)) {
                    let loc = match def.location.map(|l| l.kind) {
                        Some(fnv_game::package::LocationKind::NearReference(r)) => r,
                        _ => None,
                    };
                    npc.follow_radius = follow_radius(def);
                    let (target, dest, _) = classify_package_refs(
                        def.ty,
                        follow_radius(def),
                        g.package_target(id, def),
                        loc,
                    );
                    let end = dest.and_then(|r| {
                        g.world
                            .peek(r)
                            .map(|v| v.pos)
                            .or_else(|| sim.refs.get(r).map(|v| v.pos))
                    });
                    apply_authoritative_game_sync(
                        npc,
                        pid,
                        map_package_type(def.ty),
                        target,
                        Some(cell),
                        end,
                        None,
                    );
                }
            }
            sync_reported_goal_met(npc, pid, g.extra[&id].package_goal_met);
        }
        sync_actor_packages(g, &mut state);

        step_scripted_ai_with_world_nav(
            &mut state,
            1. / 30.,
            |_| (false, false),
            crate::nav::OblivionNavMode::Hybrid,
            space,
            Some(&grid),
            Some(&mut phys),
            Some(&mut cache),
            |_| &[],
            |_| &[],
            |_| &[],
        );
        for (id, _) in actors {
            let npc = &state.npcs[&id];
            g.world.get(id).unwrap().pos = npc.pos;
        }
        let done = std::mem::take(&mut state.pending_completed_packages);
        fired += done
            .iter()
            .filter(|&&(id, p)| id == actors[0].0 && p == FormId(0xbf1c))
            .count();
        if done.contains(&(actors[0].0, FormId(0xbf1c))) {
            assert!(dist(state.npcs[&actors[0].0].pos, marker) <= 8.);
        }
        completions += done
            .iter()
            .filter(|&&(id, pkg)| id == actors[0].0 && pkg == FormId(0xbf24))
            .count();
        commit_tes4_package_activations_and_completions(g, &mut state, vec![], done);
        if extend && (tick == 300 || (fired == 1 && !after)) {
            let expected = if fired == 0 { 62 } else { 64 };
            assert_eq!(g.quest_state(q).stage(), expected);
            use fnv_game::snapshot_serde::{snapshot_from_slice, snapshot_to_vec};
            let snap = snapshot_from_slice(&snapshot_to_vec(&g.snapshot()).unwrap()).unwrap();
            let world = fnv_sim::World::restore(g.world.forms, g.world.placed, &snap.sim).unwrap();
            *g = fnv_game::Game::restore(g.data, world, g.cfg, &snap).unwrap();
            g.set_loaded([FormId(cell)].into_iter().collect());
            assert_eq!(g.quest_state(q).stage(), expected);
            after = fired == 1;
            state = OblivionAiSystemState {
                player_space: Some(space),
                player_cell_id: cell,
                player_pos: player,
                ..default()
            };
            state.pathgrids.insert(cell, raw[&cell].clone());
            for (id, _) in actors {
                let mut npc = OblivionNpcAiState {
                    form_id: id,
                    pos: g.world.peek(id).unwrap().pos,
                    cell_id: cell,
                    space: Some(space),
                    move_speed: 73.,
                    ..default()
                };
                sync_loaded_actor_profile(g, &mut npc, sim.refs.get(id).unwrap().base, false);
                state.npcs.insert(id, npc);
            }
            cache = default();
        }
    }
    assert_eq!(completions, 1);
    assert!(g.quest_state(q).stages_done.contains(&60));
    if extend {
        assert!(after);
        assert_eq!(fired, 1);
        assert!(g.quest_state(q).stages_done.contains(&64));
        assert!(g.world.lock_of(FormId(0x3f1b3)).unwrap().locked);
        return;
    }
    assert!(
        dist(
            state.npcs[&actors[0].0].pos,
            sim.refs.get(FormId(0xbf09)).unwrap().pos
        ) <= 8.
    );
}

#[test]
fn t141c_exterior_bank_and_depth_controls() {
    for (world, z) in [(731u32, 0.), (905, 240.)] {
        let mut phys = PhysState::default();
        phys.world =
            nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(default()));
        phys.worldspace = world;
        phys.cells.insert(PhysCell::Exterior(0, 0), default());
        let space = Space::World(world);
        let area = fnv_phys::WaterArea::Exterior(0, 0);
        let bank = Place {
            space,
            pos: [600., 640., z + 20.],
        };
        let deep = Place {
            space,
            pos: [600., 2200., z - 560.],
        };
        let mut c = phys.world.add_character(0, default(), bank.pos);
        c.grounded = true;
        phys.player = Some(c);
        phys.world
            .add_static_box(world + 1, [600., 440., z], [430., 300., 20.]);
        phys.world.update_queries();
        let grid = PathGrids::default();
        let nav = NavGraph::default();
        let params = PathParams::default();
        assert!(dive(&grid, &nav, bank, deep, &params, &mut phys).is_none());
        phys.world.set_water(area, Some(z));
        let dry = PathParams {
            water: false,
            ..default()
        };
        assert!(dive(&grid, &nav, bank, deep, &dry, &mut phys).is_none());
        let path_in = dive(&grid, &nav, bank, deep, &params, &mut phys).expect("low shore");
        assert_eq!(path_in.end(), Some(deep.pos));
        let at = swimmer_start(&mut phys, &grid, deep).unwrap();
        let mut f = fnv_nav::Follower::new(path(space, vec![deep.pos, at.pos, bank.pos], 0));
        f.next = 1;
        phys.player.as_mut().unwrap().swimming = true;
        assert!(
            swim_control(&phys, &mut f, deep.pos, 0., 0., 0.1)
                .unwrap()
                .1
                > 0.
        );
        phys.world
            .add_static_box(world + 2, [600., 2200., z - 350.], [80., 80., 20.]);
        phys.world
            .add_static_box(world + 3, [600., 1300., z - 250.], [1700., 20., 800.]);
        phys.world.update_queries();
        assert!(swimmer_start(&mut phys, &grid, deep).is_none());
        assert!(dive(&grid, &nav, bank, deep, &params, &mut phys).is_none());
        phys.world.set_water(area, Some(z - 400.));
        assert!(shore::water_entry(&mut phys, &[], bank.pos, deep.pos).is_none());
    }
}

#[test]
fn t143c_remote_water_uses_winning_height_and_directed_bank() {
    use fnv_world::pathgrid::{PathGrid, PathGridPoint};
    for world in [711, 913] {
        let mut index = fnv_world::WorldIndex::default();
        let mut ws = fnv_world::index::Worldspace::default();
        ws.grid.insert((6, 0), world + 1);
        ws.default_water_height = Some(300.);
        index.worldspaces.insert(world, ws);
        index.cells.insert(
            world + 1,
            fnv_world::index::Cell {
                data_flags: 2,
                name: Some("Bucht".into()),
                ..default()
            },
        );
        let space = Space::World(world);
        let road = |open: bool| {
            PathGrids::assemble(
                std::collections::BTreeMap::from([(
                    17,
                    PathGrid {
                        cell: 17,
                        form_id: world + 2,
                        points: (0..=32)
                            .map(|i| PathGridPoint {
                                pos: [256. + 768. * i as f32, 256., 320.],
                                connection_count: 1,
                                auto_generated: false,
                                enabled: true,
                            })
                            .collect(),
                        adjacency: (0..=32)
                            .map(|i| {
                                if i == 32 || (i == 15 && !open) {
                                    vec![]
                                } else {
                                    vec![i + 1]
                                }
                            })
                            .collect(),
                        inter_cell: vec![],
                        ref_links: vec![],
                    },
                )]),
                |_| Some(space),
            )
        };
        let start = Place {
            space,
            pos: [256., 256., 320.],
        };
        let goal = Place {
            space,
            pos: [26368., 256., -280.],
        };
        let mut phys = PhysState::default();
        phys.world =
            nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(default()));
        phys.worldspace = world;
        phys.cells.insert(PhysCell::Exterior(0, 0), default());
        phys.player = Some(phys.world.add_character(0, default(), start.pos));
        let mut attempt = |idx: &fnv_world::WorldIndex, open: bool, goal| {
            crate::pilot::bank_approach(
                idx,
                &road(open),
                start,
                goal,
                &PathParams::default(),
                &NavGraph::default(),
                &mut phys,
                &[],
            )
        };
        assert!(attempt(&index, true, goal).is_some());
        assert!(attempt(&index, false, goal).is_none());
        let moved = Place {
            pos: [26700., 256., -240.],
            ..goal
        };
        assert!(attempt(&index, true, moved).is_some());
        assert!(attempt(
            &index,
            true,
            Place {
                pos: [26368., 256., 530.],
                ..goal
            }
        )
        .is_none());
        index.cells.get_mut(&(world + 1)).unwrap().water_height = Some(-500.);
        assert!(attempt(&index, true, goal).is_none());
        index.cells.clear();
        assert!(attempt(&index, true, goal).is_none());
        index.cells.insert(
            world + 1,
            fnv_world::Cell {
                data_flags: 2,
                ..default()
            },
        );
        let barrier = world + 7;
        phys.world
            .add_static_box(barrier, [512., 256., 380.], [10., 250., 100.]);
        phys.world.update_queries();
        let locked = PathParams {
            refused_doors: vec![barrier],
            ..default()
        };
        assert!(crate::pilot::bank_approach(
            &index,
            &road(true),
            start,
            goal,
            &locked,
            &NavGraph::default(),
            &mut phys,
            &[]
        )
        .is_none());
    }
}

#[test]
fn t143c_submerged_stance_requires_the_target_surface() {
    let mut phys = PhysState::default();
    phys.world = nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(default()));
    phys.worldspace = 812;
    phys.cells.insert(PhysCell::Exterior(0, 0), default());
    let goal = Place {
        space: Space::World(812),
        pos: [640., 768., -350.],
    };
    let id = fnv_sim::FormId(9812);
    phys.player = Some(phys.world.add_character(0, default(), [412., 700., -230.]));
    let area = fnv_phys::WaterArea::Exterior(0, 0);
    phys.world.set_water(area, Some(50.));
    phys.world
        .add_static_box(id.0, [640., 768., -330.], [40., 40., 20.]);
    phys.world.update_queries();
    let grid = PathGrids::default();
    let stance = |scene: &mut PhysState, target| {
        crate::pilot::submerged_container_approach(scene, &grid, goal, target, 100.)
    };
    let resolved = stance(&mut phys, id).unwrap();
    assert!(resolved.pos[2] > -310. && dist(goal.pos, resolved.pos) <= 100.);
    assert!(stance(&mut phys, fnv_sim::FormId(id.0 + 1)).is_none());
    phys.world.set_water(area, Some(-400.));
    assert!(stance(&mut phys, id).is_none());
    phys.world.set_water(area, Some(50.));
    phys.world
        .add_static_box(id.0 + 2, [640., 768., -290.], [100., 100., 5.]);
    phys.world.update_queries();
    assert!(stance(&mut phys, id).is_none());
}
