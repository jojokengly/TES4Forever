use super::*;
use crate::navmesh::OblivionRuntimeNavCache;
use fnv_nav::{pathgrid::PathGrids, NavGraph, PathParams, Place, Space};
use nvf_play::phys::PhysState;
#[test]
fn t125_installed() {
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

    use fnv_sim::FormId;
    use nvf_play::phys::cells::PhysCell;

    let mut sc = nvf_play::script::ScriptState::over_plugins(plugins);
    let g = &mut sc.rt.as_mut().unwrap().game;
    let player = FormId::PLAYER_REF;

    for (cell, world, pos, refid) in [
        (0x5f4c, 60, [15019.8, 45457., 298.8], 0x34a9),
        (161802, 0, [-435.3, -259.7, -110.3], 0x278af),
        (37296, 0, [735.9709, -443.18958, 436.37177], 0x16e46),
    ] {
        let id = FormId(refid);
        let to = sim.refs.get(id).unwrap().pos;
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
            let (x, y) = fnv_world::cell_of(pos[0], pos[1]);
            for (x, y) in nvf_play::phys::cells::wanted((x, y)) {
                phys.load(&ctx, PhysCell::Exterior(x, y));
            }
        }
        phys.world.update_queries();
        let mut cache = OblivionRuntimeNavCache::default();
        let start = Place { space, pos };

        let params = PathParams {
            max_expanded: 5000,
            ..default()
        };

        phys.player = Some(phys.world.add_character(0, default(), pos));

        if cell == 37296 {
            let dest = Place {
                space: Space::Interior(93241),
                pos: [87.10154, 2292.5986, 775.1009],
            };
            let mut sc = nvf_play::script::ScriptState::over_plugins(plugins);
            let g = &mut sc.rt.as_mut().unwrap().game;
            g.world.get(player).unwrap().cell = Some(FormId(cell));
            g.world.get(player).unwrap().pos = pos;
            g.set_loaded([FormId(cell)].into_iter().collect());
            g.cfg.answer_ok_boxes = true;
            g.frames(5);
            let rope = FormId(0x16e48);
            let p = sim.refs.get(rope).unwrap().pos;
            assert_eq!(crate::pilot::verified_barrier_switches(g, id.0), [rope]);
            let reach = |phys: &mut PhysState, at: [f32; 3]| {
                let eye = [at[0], at[1], at[2] + nvf_play::player::EYE_HEIGHT];
                crate::pilot::switch_in_reach_from(phys, eye, rope, p)
            };
            assert!((p[2] - pos[2]) > nvf_play::activate::pick::REACH);
            let at = crate::pilot::switch_pose_for_mode(Hybrid, &mut phys, space, pos, p, reach)
                .expect("supported pose in reach of hanging switch");
            assert!(reach(&mut phys, at));
            for r in [None, Some(id), Some(rope)] {
                if let Some(control) = r {
                    if control == rope {
                        g.world.get(player).unwrap().pos = at;
                    }
                    g.activate(player, control, fnv_game::game::ActMode::Hand)
                        .unwrap();
                    g.frames(6);
                }
                phys.pose_scripted_groups(None, Some(g));
                phys.world.update_queries();
                let mut policy = params.clone();
                if r != Some(rope) {
                    policy.refused_doors.push(id.0);
                }
                let run = crate::pilot::route_for_mode(
                    Hybrid,
                    &grid,
                    start,
                    dest,
                    &policy,
                    &nav,
                    &mut phys,
                    Some(&mut cache),
                    &[],
                );
                if r == Some(rope) {
                    assert!(g.anims.asked(id).is_some());
                    assert_eq!(run.unwrap().0.legs[0].door.map(|d| d.door), Some(0x16e41));
                } else {
                    assert!(g.anims.asked(id).is_none());
                    assert!(run.is_err());
                }
            }
            continue;
        }
        let travel = world != 0;
        let actor = FormId(if travel { 0x352a0 } else { 0x2c0c7 });
        let pkg = FormId(if travel { 0x3962 } else { 0x2ee1e });
        g.world.set_enabled(actor, true).unwrap();
        let actorcell = FormId(cell);
        g.world.get(actor).unwrap().pos = pos;
        g.world.get(actor).unwrap().cell = Some(actorcell);
        let leader = if travel {
            [15150., 45510., 302.]
        } else {
            [-538., -260., -71.]
        };
        g.world.get(player).unwrap().pos = leader;
        g.world.get(player).unwrap().cell = Some(actorcell);
        g.set_loaded([actorcell].into_iter().collect());
        g.extra.entry(actor).or_default().current_package = Some(pkg);
        let def = g.package_def(&pkg).unwrap();
        let subject = g.package_target(actor, def);
        if !travel {
            assert_eq!(subject, Some(player));
        }
        let mut npc = OblivionNpcAiState {
            form_id: actor,
            cell_id: cell,
            space: Some(space),
            pos,
            move_speed: 150.,
            ..default()
        };
        let (chosen, _, _) =
            classify_package_refs(def.ty, follow_radius(def), subject, travel.then_some(id));
        apply_authoritative_game_sync(
            &mut npc,
            Some(pkg),
            map_package_type(def.ty),
            chosen,
            Some(cell),
            Some(if travel { to } else { leader }),
            None,
        );
        select_package_portal(g, &mut npc, &[]);
        if !travel {
            assert_eq!(npc.escort_target, Some(player));
        }
        let mut state = OblivionAiSystemState {
            player_cell_id: cell,
            player_space: Some(space),
            player_in_exterior: travel,
            player_pos: leader,
            ..default()
        };
        state.npcs.insert(actor, npc);
        for i in 0..100 {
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
            if i == 0 {
                assert!(state.pending_completed_packages.is_empty());
            }
            if !state.pending_completed_packages.is_empty() {
                break;
            }
        }
        if travel {
            assert!(g.conditions_pass(
                &g.data.infos[&FormId(0x3fd44)].conditions[..1],
                Some(actor),
                Some(player),
                "distance"
            ));
            assert!(Vec3::from(state.npcs[&actor].pos).distance(to.into()) < 20.);
            assert_eq!(state.pending_completed_packages, [(actor, pkg)]);
        } else {
            assert!(state.npcs[&actor].pos[0] < pos[0]);
            // A locked exit still refuses passage. Exercise the open state separately.
            assert!(g.world.locked_against(actor, id));
            let _ = g.activate(player, id, fnv_game::game::ActMode::Hand);
            assert_eq!(g.cell_of(player), Some(actorcell));
            assert_eq!(g.cell_of(actor), Some(actorcell));
            g.world.unlock(FormId(0x1de2d)).unwrap();
            g.world.unlock(id).unwrap();
            g.activate(player, id, fnv_game::game::ActMode::Hand)
                .unwrap();
            assert_eq!(g.cell_of(player), Some(FormId(0x80a)));
            assert_eq!(g.cell_of(actor), g.cell_of(player));
        }
    }
}

#[test]
fn t125_hanging_control_requires_a_first_hit_within_reach() {
    nvf_assets::data::set_oblivion_game(true);
    for id in [0x1350, 0x07002500] {
        let mut phys = PhysState::default();
        phys.world =
            nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(default()));
        phys.reset(nvf_play::phys::cells::Space::Interior(id + 9));
        let check = |phys: &mut PhysState, x| {
            crate::pilot::switch_in_reach_from(phys, [x, 0., 80.], FormId(id), [100., 0., 320.])
        };
        assert!(!check(&mut phys, 0.));
        assert!(phys
            .world
            .add_static_box(id, [100., 0., 180.], [4., 4., 140.]));
        phys.world.update_queries();
        assert!(check(&mut phys, 0.));
        assert!(!check(&mut phys, -100.));
        assert!(phys
            .world
            .add_static_box(id + 1, [50., 0., 100.], [4., 40., 100.]));
        phys.world.update_queries();
        assert!(!check(&mut phys, 0.));
    }
}

#[test]
fn t125_crossing_waits_for_conscious_follower() {
    let actor = FormId(0x03001010);
    let mut state = OblivionAiSystemState {
        player_cell_id: 200,
        player_space: Some(Space::Interior(200)),
        ..default()
    };
    state.npcs.insert(
        actor,
        OblivionNpcAiState {
            form_id: actor,
            cell_id: 100,
            space: Some(Space::Interior(100)),
            essential: true,
            unconscious_timer: 1.,
            escort_target: Some(FormId::PLAYER_REF),
            current_package: Some(OblivionPackageType::Follow),
            ..default()
        },
    );
    step_oblivion_ai_state(&mut state, 0.1);
    assert!(state.pending_escort_transitions.is_empty());
    step_oblivion_ai_state(&mut state, 1.);
    assert_eq!(state.pending_escort_transitions, [(actor, 100, 200)]);
}

#[test]
fn t125_blocked_travel_rechecks_the_swept_endpoint() {
    let actor = FormId(0x02001010);
    let space = Space::Interior(200);
    let mut phys = PhysState::default();
    phys.world = nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(default()));
    phys.reset(nvf_play::phys::cells::Space::Interior(200));
    assert!(phys
        .world
        .add_static_box(201, [0., 0., -4.], [160., 160., 4.]));
    assert!(phys
        .world
        .add_static_box(202, [26., 0., 80.], [2., 140., 80.]));
    phys.world.update_queries();
    let goal = [44., 0., 0.];
    let step = crate::locomotion::step_npc_swept(&mut phys, [0.; 3], goal, 22., 128., &[], &[]);
    assert!(step.blocked);
    let mut state = OblivionAiSystemState::default();
    state.npcs.insert(
        actor,
        OblivionNpcAiState {
            form_id: actor,
            cell_id: 200,
            space: Some(space),
            pos: step.pos,
            travel_radius: Some(8.),
            authoritative_package_id: Some(FormId(203)),
            current_package: Some(OblivionPackageType::Travel),
            package_target_cell: Some(200),
            package_target_pos: Some(goal),
            tentative_arrival: Some((Some(OblivionPackageType::Travel), false)),
            ..default()
        },
    );
    finalize_package_completions(&mut state, Some(&mut phys), space);
    assert!(state.pending_completed_packages.is_empty());
}
