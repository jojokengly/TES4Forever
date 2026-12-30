//! Opt-in 2006 master regression. Real collision and player trigger contact,
//! headless TES4 package locomotion and ordinary dialogue choices.
use crate::ai::*;
use fnv_sim::FormId;
use nvf_play::{phys::PhysState, script_events::Capsule};
#[test]
fn t50_installed_opening() {
    let Ok(root) = std::env::var("NVF_OBLIVION_DATA") else {
        return;
    };
    let dir = std::path::Path::new(&root).join("Data");
    let schemas = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/oblivion");
    let data = nvf_assets::data::GameData::open_for_plugins(
        &dir,
        &["Oblivion.esm"],
        &schemas.with_file_name("nif"),
    )
    .unwrap();
    let plugins = Box::leak(Box::new([
        fnv_esm::Plugin::open(&dir.join("Oblivion.esm")).unwrap()
    ]));
    let lo = Box::leak(Box::new(fnv_esm::LoadOrder::new(plugins).unwrap()));
    let schema = Box::leak(Box::new(fnv_esm::Schema::load_dir(&schemas).unwrap()));
    let index = Box::leak(Box::new(fnv_world::WorldIndex::build(lo, schema)));
    let sim = nvf_play::sim::SimState::new_with_mod_roots(lo, schema, index, &[]);

    let mut script = nvf_play::script::ScriptState::over_plugins(plugins);
    let start = script.default_tes4_start(lo, schema, index).unwrap();
    let cell = FormId(start.interior);
    let play = nvf_play::PlayWorld(nvf_play::PlayData {
        lo,
        schema,
        index,
        world: 0,
        interior: Some(cell.0),
        eye: start.feet,
        heading_deg: start.heading_deg,
        pitch_deg: 0.,
        auto_walk: 0.,
        start_at_cell_spot: false,
        packages: true,
    });
    let mut phys = PhysState::default();
    phys.world =
        nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(Default::default()));
    phys.load(
        &nvf_play::phys::LoadCtx {
            d: &play.0,
            sim: &sim,
            data: Some(&data),
        },
        nvf_play::phys::cells::PhysCell::Interior(cell.0),
    );
    phys.player = Some(phys.world.add_character(0, Default::default(), start.feet));
    phys.world.update_queries();
    let player = FormId::PLAYER_REF;
    let g = &mut script.rt.as_mut().unwrap().game;
    g.cfg.frame_seconds = 0.1;
    g.cfg.package_interval = Some(1.);
    g.cfg.answer_ok_boxes = true;
    g.new_game();
    let pc = g.world.get(player).unwrap();
    pc.cell = Some(cell);
    pc.pos = start.feet;
    g.set_loaded([cell].into_iter().collect());
    let rt = script.rt.as_mut().unwrap();
    rt.start_opening();
    let g = &mut rt.game;
    let q = g.data.edids["charactergen"];
    let main = g.data.edids["mq01"];
    let action: fnv_game::runner::Action =
        serde_json::from_str(r#"{"op":"trigger_enter","trigger":"0x00097A3B"}"#).unwrap();
    let fnv_game::runner::Action::TriggerEnter { trigger, .. } = &action else {
        unreachable!()
    };
    let zone = fnv_game::runner::resolve(g, trigger).unwrap();
    assert!(
        g.oblivion_scripts
            .menu_requests
            .iter()
            .any(|request| request == "RaceMenu")
    );
    let mut menu = nvf_play::chargen::OblivionChargenMenu::open(
        fnv_game::oblivion_chargen::OblivionMenuKind::RaceMenu,
        g,
    );
    assert!(menu.commit(g).unwrap());
    g.close_menu();
    let refs = g.world.placed;
    // Drive the real package selectors and consume only emitted arrivals.
    let mut state = OblivionAiSystemState {
        player_cell_id: cell.0,
        player_pos: start.feet,
        pathgrids: fnv_world::pathgrid::PathGrid::from_load_order(lo).into(),
        ..Default::default()
    };
    let actors = [0x32a15, 0x32a16, 0x32a17, 0x32a18].map(FormId);
    let mut last = -1;
    let mut arrived = None;
    let mut approach = None;
    let mut nav = fnv_nav::NavGraph::default();
    let grids = fnv_nav::pathgrid::PathGrids::load(lo, schema, index, &mut nav);
    let mut contact = crate::pilot::TriggerContact::default();
    let mut spoke = false;
    let mut opened = false;
    let mut switched = false;
    let mut seen = Vec::new();
    const WAIT: usize = 900;
    for frame in 0..3000 {
        let stage = rt.game.quest_state(q).stage();
        let feet = phys.player.as_ref().unwrap().feet;
        if stage != last {
            last = stage;
            seen.push(stage);
            if stage == 13 {
                arrived = Some(frame);
            }
            if stage == 14 {
                assert!(contact.entered, "advanced before player contact");
            }
            if stage >= 20 {
                break;
            }
        }
        if stage == 13 && frame - arrived.unwrap() == WAIT {
            // A full 90 seconds near the door must not satisfy the volume.
            assert_eq!(rt.game.quest_state(main).stage(), 10);
            assert!((feet[0] - 360.).hypot(feet[1] + 78.) < 16.);
            contact = crate::pilot::TriggerContact::for_action(&action, rt, zone);
            assert!(!contact.entered);
            let shapes = rt.triggers.shapes_of(contact.target.unwrap()).unwrap();
            let space = fnv_nav::Space::Interior(cell.0);
            let goal = crate::pilot::trigger_goal(&mut phys, space, feet, shapes)
                .expect("supported trigger approach");
            let path = crate::pilot::route(
                &grids,
                fnv_nav::Place { space, pos: feet },
                fnv_nav::Place { space, pos: goal },
                &Default::default(),
                &nav,
            )
            .unwrap();
            let mut follower = fnv_nav::Follower::new(path);
            follower.arrive_radius = 28.;
            follower.goal_radius = contact.goal_radius(2., false);
            approach = Some(follower);
        }
        // Supply horizontal input only. The controller owns position and grounding.
        let mut velocity = [0.; 2];
        let goal = match stage {
            6 => Some(refs.get(FormId(0x4f702)).unwrap().pos),
            13 if frame - arrived.unwrap() < WAIT => Some([360., -78., -43.]),
            13 => match approach.as_mut().unwrap().steer(feet) {
                fnv_nav::Steer::Walk { target, .. } => Some(target),
                other => panic!("no contact at {feet:?} {other:?}"),
            },
            _ => None,
        };
        if let Some(dest) = goal {
            let dx = dest[0] - feet[0];
            let dy = dest[1] - feet[1];
            let d = dx.hypot(dy);
            if d > 2. {
                let mut intent = nvf_play::player::MoveIntent {
                    forward: 1.,
                    ..Default::default()
                };
                crate::pilot::constrain_intent(&mut phys, feet, dx.atan2(dy), &mut intent);
                velocity = [
                    dx / d * 120. * intent.forward,
                    dy / d * 120. * intent.forward,
                ];
            }
        }
        for _ in 0..6 {
            phys.world.move_character(
                phys.player.as_mut().unwrap(),
                fnv_phys::CharacterInput {
                    velocity,
                    ..Default::default()
                },
            );
        }
        let pc = phys.player.as_ref().unwrap();
        let feet = pc.feet;
        rt.game.world.get(player).unwrap().pos = feet;
        state.player_pos = feet;
        nvf_play::script_trigger::update(
            rt,
            &play,
            &phys,
            Some(&data),
            Some(Capsule {
                feet,
                radius: pc.params.radius,
                height: pc.params.height,
            }),
            false,
            &[],
        );
        contact.observe(&rt.triggers.inside);
        let g = &mut rt.game;
        if g.menu == Some(fnv_game::game::menus::MESSAGE) {
            g.press_button(0).unwrap();
        }
        g.tick();
        opened |= g.world.peek(FormId(0x1fc44)).is_some_and(|s| s.open);
        if let Some(speaker) = g.dialogue_actor() {
            spoke |= speaker == FormId(0x32a18);
            if !g.skip_response() {
                let choice = g.visible_dialogue_choices().next().map(|(i, _)| i);
                if let Some(index) = choice {
                    g.choose(index).unwrap();
                }
            }
            continue;
        }
        sync_actor_packages(g, &mut state);
        for actor in actors {
            if !g.present(actor) {
                continue;
            }
            let pos = g.world.get(actor).unwrap().pos;
            let npc = state
                .npcs
                .entry(actor)
                .or_insert_with(|| OblivionNpcAiState {
                    form_id: actor,
                    cell_id: cell.0,
                    pos,
                    ..Default::default()
                });
            let Some(pkg) = g.extra.get(&actor).and_then(|e| e.current_package) else {
                continue;
            };
            let def = g.package_def(&pkg).unwrap();
            let target = g.package_target(actor, def);
            let loc = match def.location.map(|l| l.kind) {
                Some(fnv_game::package::LocationKind::NearReference(r)) => r,
                _ => None,
            };
            let (tr, dest, approach) =
                classify_package_refs(def.ty, follow_radius(def), target, loc);
            let pos = |id| {
                g.world
                    .peek(id)
                    .map(|s| s.pos)
                    .or_else(|| refs.get(id).map(|p| p.pos))
            };
            npc.follow_radius = follow_radius(def);
            apply_authoritative_game_sync(
                npc,
                Some(pkg),
                map_package_type(def.ty),
                tr,
                Some(cell.0),
                dest.and_then(pos),
                None,
            );
            npc.package_approach_pos = approach.and_then(pos);
        }
        step_oblivion_ai_state(&mut state, 0.1);
        let req = collect_headless_route_door_requests(g, &state);
        dispatch_local_doors_with_state(g, &mut state, req);
        for (id, npc) in &state.npcs {
            g.world.get(*id).unwrap().pos = npc.pos;
        }
        let out = consume_pending_ai_outputs(&mut state);
        switched |= out
            .package_activations
            .iter()
            .any(|(_, id, _)| *id == FormId(0x4e90d));
        let _ = commit_tes4_package_activations_and_completions(
            g,
            &mut state,
            out.package_activations,
            out.completed_packages,
        );
    }
    assert!(
        contact.entered && opened && spoke && switched,
        "{contact:?} {opened} {spoke} {switched}"
    );
    assert!((13..=20).all(|stage| seen.contains(&stage)), "{seen:?}");
    assert!(rt.game.anims.asked(FormId(0x1fc41)).is_some());
}
