use super::*;
use nvf_play::phys::PhysState;
#[test]
fn t115_installed() {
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

    use crate::ai::*;
    use crate::nav::OblivionNavMode::Hybrid;

    use fnv_sim::FormId;
    use nvf_play::phys::cells::PhysCell;

    let mut script = nvf_play::script::ScriptState::over_plugins(plugins);
    let g = &mut script.rt.as_mut().unwrap().game;
    g.cfg.package_interval = Some(1.);
    g.cfg.answer_ok_boxes = true;
    g.start_quest(FormId(0x1f426));
    for stage in [10, 20, 30, 40, 50] {
        g.set_stage(FormId(0x1f426), stage);
    }
    assert!(g.present(FormId(0xcd4af)));
    sim.world = fnv_sim::World::restore(sim.forms, sim.refs, &g.world.snapshot()).unwrap();

    let refs = sim.refs;
    let player = FormId::PLAYER_REF;
    for (world, pos, to, id) in [
        (
            60,
            [102284.27, -23088.473, -5.37796],
            [100844.19, -22918., 261.],
            0xcd4af,
        ),
        (
            60,
            [100882.65, -22946.72, 252.17],
            [101291., -21532., 511.],
            0x1feda,
        ),
        (
            60,
            [101291., -21532., 511.],
            [102108., -22490., 324.],
            0x1fedc,
        ),
        (
            60,
            [-2381.2163, 69267.16, -102.5],
            [-3422.2693, 72858.98, 51.535896],
            0xa0ca,
        ),
        (
            60,
            [-2381.2163, 69267.16, -102.5],
            [-5371.6206, 70762.59, 51.535896],
            0xa0c6,
        ),
        (
            115484,
            [122334.47, 86640.28, 7192.],
            [122937., 89532., 7195.],
            0x3c8b4,
        ),
    ] {
        let space = Space::World(world);
        let id = FormId(id);
        let mut phys = PhysState::default();
        phys.world =
            nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(default()));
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
        let sq = |v: f32| (v / 4096.).floor() as i32;
        for x in sq(pos[0].min(to[0]) - 700.)..=sq(pos[0].max(to[0]) + 700.) {
            for y in sq(pos[1].min(to[1]) - 700.)..=sq(pos[1].max(to[1]) + 700.) {
                phys.load(&ctx, PhysCell::Exterior(x, y));
            }
        }
        phys.world.update_queries();
        phys.player = Some(phys.world.add_character(0, default(), pos));
        let mut cache = OblivionRuntimeNavCache::default();
        phys.pose_scripted_groups(None, Some(g));
        phys.world.update_queries();
        let start = Place { space, pos };
        let goal = Place { space, pos: to };
        if id.0 != 0x3c8b4 {
            if id.0 == 0xa0ca {
                g.start_quest(FormId(0x185fee));
                g.set_stage(FormId(0x185fee), 10);
                g.set_stage(FormId(0x185fee), 15);
            }
            if id.0 == 0xa0c6 {
                g.set_stage(FormId(0x185fee), 20);
            }
            let _ = g.world.get(id);
            let aqua = g.aquatic_actor(id);
            let stand = if aqua {
                aquatic_goal(&mut phys, &grid, goal)
            } else {
                interaction_approach(&mut phys, &grid, start, goal, id, 100.)
            };
            let policy = PathParams {
                opens_doors: true,
                max_expanded: 5000,
                ..default()
            };
            let run = crate::pilot::route_for_mode(
                Hybrid,
                &grid,
                start,
                stand.unwrap_or(goal),
                &policy,
                &nav,
                &mut phys,
                Some(&mut cache),
                &[],
            );
            if matches!(id.0, 0xa0ca | 0xa0c6) {
                assert!(aqua && g.present(id));
                assert!(stand.is_some());
            }
            if id.0 == 0xcd4af {
                assert!(stand.is_some());
            }
            let (path, _) = run.unwrap();
            super::island_tests::follow_to(
                &mut phys,
                path,
                if id.0 == 0x1fedc { 48. } else { 30. },
            );
            if id.0 == 0xcd4af {
                g.world.get(player).unwrap().pos = phys.player.as_ref().unwrap().feet;
                g.world.get(player).unwrap().cell = g.cell_of(id);
                g.set_loaded(
                    [g.cell_of(id).unwrap(), g.cell_of(FormId(0xcd4b9)).unwrap()]
                        .into_iter()
                        .collect(),
                );
                for _ in 0..5 {
                    g.tick();
                }
                g.activate(player, id, fnv_game::game::ActMode::Hand)
                    .unwrap();
                for _ in 0..5 {
                    g.tick();
                }
                assert!(g.anims.asked(FormId(0xcd4b9)).is_some());
            }

            continue;
        }
        let actor = id;
        let q = g.data.edids["ms10"];
        let pkg = g.data.edids["ms10aldosescortplayer"];

        let at = refs.get(actor).unwrap();
        let cell = at.cell.unwrap();

        g.world.get(player).unwrap().cell = Some(cell);
        g.world.get(player).unwrap().pos = at.pos;
        g.set_loaded([cell].into_iter().collect());
        g.start_quest(q);
        g.cfg.answer_ok_boxes = true;
        g.set_stage(q, 30);
        assert!(!g.package_conditions_pass(actor, pkg));
        let topic = g.data.edids["ulrichlelandtopic"];
        g.player.topics.insert(topic);
        g.start_dialogue(actor, None).unwrap();
        while g.skip_response() {}
        let idx = g
            .dialogue_choices()
            .iter()
            .position(|c| c.topic == topic)
            .unwrap();
        g.choose(idx).unwrap();
        while g.skip_response() {}
        g.end_dialogue();
        assert_eq!(g.quest_state(q).stage(), 40);
        assert_eq!(g.extra[&actor].current_package, Some(pkg));
        let def = g.package_def(&pkg).unwrap();
        let fnv_game::package::LocationKind::NearReference(Some(marker)) =
            def.location.unwrap().kind
        else {
            panic!()
        };
        let dest = refs.get(marker).unwrap();
        let mut npc = OblivionNpcAiState {
            form_id: actor,
            cell_id: cell.0,
            space: Some(space),
            pos: at.pos,
            move_speed: 160.,
            ..Default::default()
        };
        let target = g.package_target(actor, def);
        assert_eq!(target, Some(player));
        let (chosen, goal, _) =
            classify_package_refs(def.ty, follow_radius(def), target, Some(marker));
        assert_eq!(goal, Some(marker));
        apply_authoritative_game_sync(
            &mut npc,
            Some(pkg),
            map_package_type(def.ty),
            chosen,
            dest.cell.map(|c| c.0),
            Some(dest.pos),
            None,
        );
        select_package_portal(g, &mut npc, &[]);
        let mut state = OblivionAiSystemState {
            player_cell_id: cell.0,
            player_space: Some(space),
            player_in_exterior: true,
            player_pos: at.pos,
            ..Default::default()
        };
        state.npcs.insert(actor, npc);
        let k = fnv_game::InstKey::Quest { quest: q };
        assert_eq!(g.var(k, 20), fnv_script::vm::Value::Num(1.));

        for tick in 0..1200 {
            state.player_pos = if tick < 5 { pos } else { to };
            g.world.get(player).unwrap().pos = state.player_pos;
            sync_actor_packages(g, &mut state);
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
                |_| &[],
            );
            let n = &state.npcs[&actor];
            g.world.get(actor).unwrap().pos = n.pos;
            let out = consume_pending_ai_outputs(&mut state);
            if !out.completed_packages.is_empty() {
                commit_tes4_package_activations_typed(
                    g,
                    &mut state,
                    out.package_activations,
                    out.completed_packages,
                );
                break;
            }
        }
        let idx = g
            .data
            .enabled_script(g.data.quests[&q].script.unwrap())
            .unwrap()
            .var_index("AldosTalks")
            .unwrap();
        g.cfg.frame_seconds = 1.;
        for _ in 0..12 {
            g.tick();
        }
        assert_eq!(g.var(k, 20), fnv_script::vm::Value::Num(2.));
        assert_eq!(g.var(k, idx), fnv_script::vm::Value::Num(1.));
    }
    let actor = FormId(0x294c8);
    let q = FormId(0x28d83);
    g.world.set_enabled(actor, true).unwrap();
    g.start_quest(q);
    g.set_stage(q, 5);
    g.world.advance_to_hour(23.49).unwrap();
    let marker = FormId(0xa25);
    let cell = g.cell_of(marker).unwrap();
    g.set_loaded([cell].into_iter().collect());
    g.world.get(player).unwrap().cell = Some(cell);
    let chosen = g.evaluate_package(actor);
    let exit = FormId(0x2fa64);
    assert_eq!(chosen, Some(FormId(0xa1c)));
    assert_eq!(g.world.item_count(actor, FormId(0x1dc48)).unwrap(), 1);
    assert_eq!(
        accessible_exit(g, actor, exit, Space::Interior(163144)),
        Some(42984)
    );
    let walked = crate::resident_schedule::pass_hour(
        g,
        Some(&grid),
        &nav,
        [(actor, 160., false, false)],
        60.,
    );
    assert_eq!(walked, 1);
    assert_eq!(g.cell_of(actor), Some(cell));
    assert_eq!(g.extra[&actor].current_package, chosen);
}
#[test]
fn t115_surface_requires_loaded_deep_clear_water() {
    let mut phys = PhysState::default();
    phys.world = nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(default()));
    phys.worldspace = 814;
    let goal = Place {
        space: Space::World(814),
        pos: [410., 530., 71.],
    };
    let grid = PathGrids::default();
    phys.player = Some(phys.world.add_character(0, default(), [100., 100., 0.]));
    phys.cells
        .insert(nvf_play::phys::cells::PhysCell::Exterior(0, 0), default());
    assert!(aquatic_goal(&mut phys, &grid, goal).is_none());
    phys.world
        .set_water(fnv_phys::WaterArea::Exterior(0, 0), Some(40.));
    phys.world.update_queries();
    let projected = aquatic_goal(&mut phys, &grid, goal).unwrap();
    assert!(bridge::submerged(&phys, goal, projected));
    assert!(aquatic_goal(
        &mut phys,
        &grid,
        Place {
            pos: [410., 530., 330.],
            ..goal
        }
    )
    .is_none());
    assert!(aquatic_goal(
        &mut phys,
        &grid,
        Place {
            space: Space::World(815),
            ..goal
        }
    )
    .is_none());
    phys.world
        .add_static_box(33, [410., 530., 46.], [88., 88., 5.]);
    phys.world.update_queries();
    assert!(aquatic_goal(&mut phys, &grid, goal).is_none());
}

#[test]
fn t115_climb_rejects_solid_wall_void_and_high_cliff() {
    let mut phys = PhysState::default();
    phys.world = nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(default()));
    let a = [210., 250., 0.];
    let b = [300., 250., 62.];
    phys.player = Some(phys.world.add_character(0, default(), a));
    phys.world.update_queries();
    assert!(!bridge::climb_clear(&mut phys, a, b, &[]));
    phys.world
        .add_static_box(81, [200., 250., -5.], [60., 110., 5.]);
    phys.world
        .add_static_box(82, [320., 250., 31.], [60., 110., 31.]);
    phys.world
        .add_static_box(83, [259., 250., 180.], [3., 120., 180.]);
    phys.world.update_queries();
    assert!(!bridge::climb_clear(&mut phys, a, b, &[]));
    phys.world.remove_ref(83);
    phys.world.update_queries();
    assert!(!bridge::climb_clear(&mut phys, a, [300., 250., 410.], &[]));
    assert_eq!(phys.player.as_ref().unwrap().feet, a);
}
