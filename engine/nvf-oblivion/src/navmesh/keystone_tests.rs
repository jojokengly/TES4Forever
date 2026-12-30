use super::*;
use nvf_play::phys::PhysState;
#[test]
fn t108_installed() {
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

    use crate::ai::*;
    use crate::nav::OblivionNavMode::Hybrid;
    use fnv_game::oblivion_systems::OblivionPackageType as Kind;
    use fnv_sim::FormId;
    use nvf_play::phys::cells::PhysCell;
    let mut script = nvf_play::script::ScriptState::over_plugins(plugins);
    let game = &mut script.rt.as_mut().unwrap().game;

    let raw = fnv_world::pathgrid::PathGrid::from_load_order(lo);
    for (cell, world, pos, to) in [
        (
            460008,
            459981,
            [871.15875, 223.73653, 2428.154],
            [869.55096, 1816.3951, 3313.9924],
        ),
        (459987, 0, [5897., 1693., 15089.], [3159., 1364., 15421.]),
        (180617, 0, [211.2, 716.3, -256.2], [197., 553., -256.]),
        (119647, 0, [211.3, 178.3, 218.5], [205., 269., 144.]),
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
            phys.load(&ctx, PhysCell::Exterior(0, 0));
        }
        phys.world.update_queries();
        let mut cache = OblivionRuntimeNavCache::default();
        let start = Place { space, pos };
        let goal = Place { space, pos: to };
        if cell == 460008 || cell == 459987 {
            phys.player = Some(phys.world.add_character(0, default(), pos));
            let params = PathParams {
                max_expanded: 5000,
                ..default()
            };
            let goal = if world > 0 {
                // The upper platform is gated by a scripted portcullis and
                // raised stairs. The collision-only fixture must not grant access.
                assert!(crate::pilot::route_for_mode(
                    Hybrid,
                    &grid,
                    start,
                    goal,
                    &params,
                    &nav,
                    &mut phys,
                    Some(&mut cache),
                    &[]
                )
                .is_err());
                Place {
                    space,
                    pos: [874., 1438., 2781.],
                }
            } else {
                goal
            };
            let path = crate::pilot::route_for_mode(
                Hybrid,
                &grid,
                start,
                goal,
                &params,
                &nav,
                &mut phys,
                Some(&mut cache),
                &[],
            );
            let (route, _) = path.unwrap();
            let first = &route.legs[0].points;
            assert!(first.len() > 1);
            let stops = if world == 0 {
                &first[1..2]
            } else {
                &first[1..]
            };
            // Walk the trapped first join, with real controller gravity and input
            // safety. A path returned by A* alone cannot demonstrate this.
            'legs: for &wp in stops {
                for _ in 0..480 {
                    let feet = phys.player.as_ref().unwrap().feet;
                    let (dx, dy) = (wp[0] - feet[0], wp[1] - feet[1]);
                    if dx.hypot(dy) < 14. && (wp[2] - feet[2]).abs() < 34. {
                        continue 'legs;
                    }
                    let mut mi = nvf_play::player::MoveIntent {
                        forward: 1.,
                        ..default()
                    };
                    crate::pilot::constrain_intent(&mut phys, feet, dx.atan2(dy), &mut mi);
                    let velocity = nvf_play::player::velocity(
                        &mi,
                        dx.atan2(dy),
                        nvf_play::player::MoveSpeeds {
                            run: 150.,
                            walk: 86.,
                        },
                    );
                    phys.world.move_character(
                        phys.player.as_mut().unwrap(),
                        fnv_phys::CharacterInput {
                            velocity,
                            jump: mi.jump,
                            ..default()
                        },
                    );
                }
                panic!(
                    "stopped {:?} toward {wp:?}",
                    phys.player.as_ref().unwrap().feet
                );
            }
            assert!(phys.player.as_ref().unwrap().feet[2] > pos[2] + 60.);
            continue;
        }
        let mut state = OblivionAiSystemState {
            player_cell_id: cell,
            player_space: Some(space),
            player_pos: to,
            ..default()
        };
        state.pathgrids.insert(cell, raw[&cell].clone());
        let id = FormId(if cell == 180617 { 0x1e078 } else { 0x1d41a });
        let mut npc = OblivionNpcAiState {
            form_id: id,
            pos,
            cell_id: cell,
            space: Some(space),
            move_speed: 130.,
            ..default()
        };
        let mut portals = vec![];
        if cell == 180617 {
            let marker = sim.refs.get(FormId(0x1df70)).unwrap();
            apply_authoritative_game_sync(
                &mut npc,
                Some(FormId(0x1e07f)),
                Some(Kind::Escort),
                Some(FormId::PLAYER_REF),
                marker.cell.map(|c| c.0),
                Some(marker.pos),
                None,
            );
            game.loaded_cells.insert(FormId(cell));
            let mut frame = ActorDoorFrame::new(game, &mut phys, space);
            portals = frame.load_doors(id, cell);
            frame.select_package_portal(&mut npc, &portals);
            assert_eq!(npc.cross_cell_door_ref, Some(FormId(0x1e076)));
            state.player_pos = [80., 738., -256.];
        } else {
            npc.aggression = 100;
            npc.confidence = 100;
            npc.is_creature = true;
            npc.provoked = true;
            overlapping_pair(
                &mut phys,
                id.0,
                0x1d41b,
                pos,
                [214.3, 173.5, 218.6],
                [to[0], to[1], to[2] + 110.],
            );
        }
        state.npcs.insert(id, npc);
        if cell == 180617 {
            sync_actor_packages(game, &mut state);
        }
        for tick in 0..120 {
            if cell == 180617 && tick == 30 {
                state.player_cell_id = 121618;
                state.player_space = Some(Space::Interior(121618));
                state.player_pos = portals
                    .iter()
                    .find(|p| p.door_ref == FormId(0x1e076))
                    .unwrap()
                    .to_pos;
            }
            step_scripted_ai_with_world_nav(
                &mut state,
                1. / 30.,
                |_| (false, false),
                Hybrid,
                space,
                Some(&grid),
                Some(&mut phys),
                Some(&mut cache),
                |_| &[],
                |_| &[],
                |_| &portals,
            );
            if !state.pending_door_transitions.is_empty() {
                break;
            }
        }
        if cell == 180617 {
            assert_eq!(state.pending_door_transitions[0].1, 121618);
        } else {
            assert!(state.npcs[&id].pos[2] < pos[2] - 10.);
        }
    }
    let id = FormId(0xbc69);
    let pkg = FormId(0x4ed9f);
    let marker = game.world.placed.get(FormId(0x36639)).unwrap();
    let cell = marker.cell.unwrap().0;
    let to = marker.pos;
    let mut npc = OblivionNpcAiState {
        form_id: id,
        pos: [to[0] + 39.4, to[1], to[2]],
        cell_id: cell,
        ..default()
    };
    apply_authoritative_game_sync(
        &mut npc,
        Some(pkg),
        Some(Kind::Escort),
        None,
        Some(cell),
        Some(to),
        None,
    );
    let mut state = OblivionAiSystemState {
        player_cell_id: cell,
        ..default()
    };
    state.npcs.insert(id, npc);
    sync_actor_packages(game, &mut state);
    step_oblivion_ai_state(&mut state, 0.006);
    assert!(state.pending_completed_packages.is_empty());
    game.set_actor_place(id, Some(FormId(cell)), to, 0.)
        .unwrap();
    game.loaded_cells.insert(FormId(cell));
    game.extra.entry(id).or_default().current_package = Some(pkg);
    let item = FormId(0x2229b);
    assert_eq!(game.world.item_count(id, item).unwrap(), 0);
    // Controlled stock to distinguish delivery from the unstocked
    // actor in the base plugin. The second copy guards against replay.
    game.world.add_item(id, item, 2).unwrap();
    for _ in 0..60 {
        step_oblivion_ai_state(&mut state, 0.016);
        if !state.pending_completed_packages.is_empty() {
            break;
        }
    }
    assert_eq!(state.pending_completed_packages, [(id, pkg)]);
    finish_tes4_package(game, id, pkg);
    finish_tes4_package(game, id, pkg);
    assert_eq!(game.world.item_count(id, item).unwrap(), 1);
    game.world.remove_item(id, item, 1).unwrap();
    let e = game.extra.entry(id).or_default();
    e.current_package = Some(pkg);
    e.package_goal_met = false;
    finish_tes4_package(game, id, pkg);
    assert_eq!(game.world.item_count(id, item).unwrap(), 0);
    assert!(game.extra[&id].package_invalidated);
}
fn overlapping_pair(
    phys: &mut PhysState,
    first: u32,
    second: u32,
    a: [f32; 3],
    b: [f32; 3],
    eye: [f32; 3],
) {
    let mut hv = nvf_play::hitvol::HitVolumes::default();
    phys.world.set_standalone_hit_volumes(true);
    for (id, feet) in [(first, a), (second, b)] {
        hv.living.push((id, feet));
        phys.world.set_actor_volume(
            id,
            fnv_phys::HitVolume {
                feet,
                radius: 30.,
                height: 128.,
                dead: false,
            },
        );
        phys.world
            .add_character(id, nvf_play::phys::npc_params(Some(128.)), feet);
    }
    phys.world.update_queries();
    let hit = crate::oblivion_combat::detect_melee_target(
        eye,
        [0., -1., 0.],
        110.,
        Some(phys),
        Some(&hv),
        None,
        None,
    );
    assert_eq!(hit.map(|(id, _)| id.0), Some(first));
}

#[test]
fn t108_crowded_stairs() {
    for id in [0x108, 0x2000a74] {
        let mut phys = PhysState::default();
        phys.world =
            nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(default()));
        overlapping_pair(
            &mut phys,
            id,
            id + 1,
            [0., 0., 74.],
            [3., -5., 74.],
            [0., 90., 110.],
        );
    }
}

#[test]
fn t108_rising_landing_requires_support() {
    for id in [0x1234, 0x04001379] {
        for (height, half_width, accepted) in
            [(62., 80., true), (136., 80., false), (62., 5., false)]
        {
            let mut phys = PhysState::default();
            phys.world =
                nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(default()));
            for i in 0..3 {
                let top = (i + 1) as f32 * 20.;
                assert!(phys.world.add_static_box(
                    id + i,
                    [26. + 12. * i as f32, 0., top - 8.],
                    [6., 80., 8.]
                ));
            }
            assert!(phys.world.add_static_box(
                id + 4,
                [56. + half_width, 0., height - 6.],
                [half_width, 80., 6.]
            ));
            phys.world.update_queries();
            assert_eq!(
                crate::steering::rising_landing(
                    &phys.world.queries_no_hitvol(),
                    &navmesh_bake_filter(&[]),
                    [0.; 3],
                    [1., 0.],
                    default()
                ),
                accepted
            );
        }
    }
}

#[test]
fn t108_profile_requires_continuous_support_and_clearance() {
    for base in [0x1800, 0x3001070] {
        for (gap, wall) in [(false, false), (true, false), (false, true)] {
            let mut phys = PhysState::default();
            phys.world =
                nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(default()));
            for j in 0..=6 {
                if gap && j == 3 {
                    continue;
                }
                assert!(phys.world.add_static_box(
                    base + j,
                    [40. * j as f32, 0., 8. * j as f32 - 8.],
                    [20., 100., 8.]
                ));
            }
            if wall {
                assert!(phys
                    .world
                    .add_static_box(base + 8, [122., 0., 100.], [3., 100., 100.]));
            }
            phys.world.update_queries();
            let result = ramp_profile(
                &mut phys,
                [0.; 3],
                [240., 0., 48.],
                (22., 128.),
                &[],
                &[],
                20,
            );
            assert_eq!(result.is_some(), !gap && !wall);
        }
    }
}
