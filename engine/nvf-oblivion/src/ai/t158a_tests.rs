use super::*;
use fnv_game::{trace::EventKind, Game};
use fnv_nav::{NavGraph, PathGrids, Space};
use nvf_play::phys::{cells::PhysCell, PhysState};
use nvf_play::script::ScriptState;
use std::path::Path;

fn scene(cell: u32) -> PhysState {
    let mut phys = PhysState::default();
    phys.world = nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(default()));
    phys.reset(nvf_play::phys::cells::Space::Interior(cell));
    phys
}

#[test]
fn t158a_installed() {
    let Some(root) = std::env::var_os("NVF_OBLIVION_DATA") else {
        return;
    };
    let dir = crate::test_fixtures::data_dir(&root);
    let evidence = std::env::var_os("T158A_EVIDENCE").map(std::path::PathBuf::from);
    let load = |tag: &str| {
        fnv_game::snapshot_serde::read_save_body(
            &evidence
                .as_ref()
                .unwrap()
                .join(tag)
                .join("checkpoint.nvfsave"),
        )
        .unwrap()
    };
    let names = if evidence.is_some() {
        load("d066")
            .0
            .plugins
            .into_iter()
            .map(|p| p.name)
            .collect::<Vec<_>>()
    } else {
        vec!["Oblivion.esm".to_string()]
    };
    let names = names.iter().map(String::as_str).collect::<Vec<_>>();
    nvf_assets::data::set_oblivion_game(true);
    let plugins = Box::leak(
        names
            .iter()
            .map(|n| fnv_esm::Plugin::open(&dir.join(n)).unwrap())
            .collect::<Vec<_>>()
            .into_boxed_slice(),
    );
    let schemas = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    let lo = Box::leak(Box::new(fnv_esm::LoadOrder::new(plugins).unwrap()));
    let schema = Box::leak(Box::new(
        fnv_esm::Schema::load_dir(schemas.join("oblivion")).unwrap(),
    ));
    let index = Box::leak(Box::new(fnv_world::WorldIndex::build(lo, schema)));
    let data = nvf_assets::GameData::open_for_plugins(&dir, &names, &schemas.join("nif")).unwrap();
    let grid = PathGrids::load(lo, schema, index, &mut NavGraph::default());
    let mut sim = nvf_play::sim::SimState::new_with_mod_roots(lo, schema, index, &[]);
    let (actor, cell, pkg, marker, quest) = (
        FormId(0x32a16),
        FormId(0x22288),
        FormId(0x17d7e),
        FormId(0x1770b),
        FormId(0x2466e),
    );
    assert_eq!(sim.refs.get(marker).unwrap().cell, Some(cell));
    let goal = sim.refs.get(marker).unwrap().pos;
    let play = nvf_play::PlayData {
        lo,
        schema,
        index,
        world: 60,
        interior: Some(cell.0),
        eye: goal,
        heading_deg: 0.,
        pitch_deg: 0.,
        auto_walk: 0.,
        start_at_cell_spot: false,
        packages: false,
    };
    if evidence.is_some() {
        sim.world = fnv_sim::World::restore(sim.forms, sim.refs, &load("d066").2.game.sim).unwrap();
    }
    let mut phys = scene(cell.0);
    phys.load(
        &nvf_play::phys::LoadCtx {
            d: &play,
            sim: &sim,
            data: Some(&data),
        },
        PhysCell::Interior(cell.0),
    );
    phys.world.update_queries();
    let script = ScriptState::over_plugins(plugins);
    let base = &script.rt.as_ref().unwrap().game;
    for (warm, dt) in [(false, 0.06), (true, 0.06), (false, 1. / 60.)] {
        let snap = if evidence.is_some() {
            load("d066").2.game
        } else {
            base.snapshot()
        };
        let world =
            fnv_sim::World::restore(base.world.forms, base.world.placed, &snap.sim).unwrap();
        let mut g = Game::restore(base.data, world, base.cfg, &snap).unwrap();
        g.cfg.package_interval = Some(1.);
        g.set_loaded([cell].into_iter().collect());

        let passenger = FormId(0x32a18);
        let space = Space::Interior(cell.0);
        let pos = if warm {
            [1193.1, 7052.4, -1230.4]
        } else {
            [1193.3308, 7053.432, -1230.3999]
        };
        let other = [1228.4801, 7082.084, -1195.1534];
        if evidence.is_none() {
            g.new_game();
            g.cfg.answer_ok_boxes = true;
            g.start_chargen_quest(quest);
            g.set_stage(quest, 50);
            g.set_actor_place(
                FormId::PLAYER_REF,
                Some(cell),
                [1278.8118, 7084.773, -1194.4531],
                0.,
            )
            .unwrap();
            g.evaluate_package(actor);
        }
        assert_eq!(g.extra[&actor].current_package, Some(pkg));
        assert_eq!(g.quest_state(quest).stage(), 50);
        let mut state = OblivionAiSystemState {
            player_space: Some(space),
            player_cell_id: cell.0,
            player_pos: [1278.8118, 7084.773, -1194.4531],
            ..default()
        };
        state
            .pathgrids
            .replace_all(fnv_world::pathgrid::PathGrid::from_load_order(lo));
        state.subspaces = PathGrids::load_subspaces(lo, schema, index)
            .into_iter()
            .collect();
        for (id, at) in [(actor, pos), (passenger, other)] {
            g.set_actor_place(id, Some(cell), at, 0.).unwrap();
            let mut npc = OblivionNpcAiState {
                form_id: id,
                cell_id: cell.0,
                space: Some(space),
                pos: at,
                move_speed: 152.,
                ..default()
            };
            if id == actor {
                apply_authoritative_game_sync(
                    &mut npc,
                    Some(pkg),
                    Some(OblivionPackageType::Escort),
                    Some(passenger),
                    Some(cell.0),
                    Some(goal),
                    None,
                );
            } else {
                apply_authoritative_game_sync(
                    &mut npc,
                    Some(FormId(0x17d7c)),
                    Some(OblivionPackageType::Travel),
                    None,
                    Some(cell.0),
                    Some(at),
                    None,
                );
                sync_reported_goal_met(&mut npc, Some(FormId(0x17d7c)), true);
            }
            state.npcs.insert(id, npc);
        }
        assert_eq!(
            g.package_target(actor, g.package_def(&pkg).unwrap()),
            Some(passenger)
        );
        let graph = state.pathgrids.get(&cell.0).unwrap();
        let cp = nvf_play::phys::npc_params(None);
        for idx in [250, 201, 249, 257] {
            let at = graph.points[idx].pos;
            let want = Vec3::from(pos) + (Vec3::from(at) - Vec3::from(pos)).normalize() * 9.33;
            let outcome = crate::locomotion::step_npc_swept(
                &mut phys,
                pos,
                want.into(),
                cp.radius,
                cp.height,
                &[],
                &[],
            );
            let los = crate::steering::los_walkable_clear(&mut phys, pos, at, &[]);
            let cap = crate::steering::capsule_corridor_clear(
                &mut phys,
                pos,
                at,
                cp.radius,
                cp.height,
                &[],
            );
            let center = crate::steering::center_wall_blocked(&mut phys, pos, at, &[]);
            if idx == 250 || idx == 201 {
                assert!(outcome.blocked && outcome.moved_dist == 0. && !los && !cap && !center);
                assert!(matches!(
                    outcome.hit_owner,
                    Some(fnv_phys::Owner::Ref {
                        form_id: 0x26c9f,
                        ..
                    })
                ));
            }
            eprintln!("idx={idx} at={at:?} body={:?} los={los} cap={cap} center_blocked={center} step={outcome:?}",(cp.radius,cp.height));
        }
        let first = graph.points[250].pos;
        let mut cache = crate::navmesh::OblivionRuntimeNavCache::default();
        let mut escaped = false;
        g.events.clear();
        for frame in 0..700 {
            derive_npc_package_state(&g, &mut state);
            step_scripted_ai_with_world_nav(
                &mut state,
                dt,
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
            let n = &state.npcs[&actor];
            if n.last_route_source == "hybrid_escape" && !escaped {
                assert_eq!(n.waypoint_idx, 0);
                assert_eq!(
                    n.path_waypoints[1],
                    state.pathgrids[&cell.0].points[201].pos
                );
                escaped = true;
            }
            if frame < 3 || frame % 30 == 0 {
                eprintln!("frame={frame} feet={:?} wp={:?} idx={} source={} blocked={:?} rejected={} escort={:?} other={:?}",n.pos,n.path_waypoints,n.waypoint_idx,n.last_route_source,n.blocked_edges,n.last_step_rejected,n.escort_limits,state.npcs[&passenger].pos);
            }
            if frame == 0 {
                assert_eq!(n.path_waypoints.first(), Some(&first));
                assert_eq!(n.pos, pos);
            }
            for id in [actor, passenger] {
                g.set_actor_place(id, Some(cell), state.npcs[&id].pos, 0.)
                    .unwrap();
            }
            let out = consume_pending_ai_outputs(&mut state);
            if !out.completed_packages.is_empty() {
                assert_eq!(out.completed_packages, [(actor, pkg)]);
                commit_tes4_package_activations_typed(
                    &mut g,
                    &mut state,
                    out.package_activations,
                    out.completed_packages,
                );
                break;
            }
        }
        assert!(escaped);
        assert_eq!(g.quest_state(quest).stage(), 52);
        let n = &state.npcs[&actor];
        assert!(escort_marker_reached(n.pos, goal, 8.));
        assert!(Vec3::from(n.pos).distance(state.npcs[&passenger].pos.into()) <= 150.);
        let snap = fnv_game::snapshot_serde::snapshot_from_slice(
            &fnv_game::snapshot_serde::snapshot_to_vec(&g.snapshot()).unwrap(),
        )
        .unwrap();
        let world = fnv_sim::World::restore(g.world.forms, g.world.placed, &snap.sim).unwrap();
        let mut cold = Game::restore(g.data, world, g.cfg, &snap).unwrap();
        assert_eq!(cold.quest_state(quest).stage(), 52);
        cold.cfg.answer_ok_boxes = true;
        cold.set_loaded([cell].into());
        if warm {
            cold.set_actor_place(FormId::PLAYER_REF, Some(cell), [1549., 6079., -984.], 0.)
                .unwrap();
            cold.frames(600);
            assert_eq!(cold.quest_state(quest).stage(), 52);
            cold.set_actor_place(FormId::PLAYER_REF, Some(cell), state.player_pos, 0.)
                .unwrap();
        }
        for _ in 0..600 {
            cold.tick();
            if cold.quest_state(quest).stage() >= 54 {
                break;
            }
        }
        eprintln!(
            "after 52: {} menu={:?} pc={:?} passenger={:?}",
            cold.quest_state(quest).stage(),
            cold.menu,
            cold.world.peek(FormId::PLAYER_REF).map(|s| s.pos),
            cold.world.peek(passenger).map(|s| s.pos)
        );
        assert!(cold.quest_state(quest).stage() >= 54);
        assert_eq!(g.events.iter().filter(|e|matches!(&e.kind,EventKind::BlockRun{block,on:Some(a),..} if *a==actor && block.eq_ignore_ascii_case("OnPackageDone"))).count(),1);
    }
}

#[test]
fn t158a_rotated_corner_and_sealed_retry() {
    use crate::nav::OblivionNavMode::Hybrid;
    use fnv_world::pathgrid::PathGridPoint;
    for (base, rot) in [(7800u32, false), (9300, true)] {
        let cell = base + 1;
        let mut phys = scene(cell);
        phys.cells.insert(PhysCell::Interior(cell), default());
        let space = Space::Interior(cell);
        let at = |x: f32, y: f32, z: f32| {
            if rot {
                [600. - y, 500. + x, 124. + z]
            } else {
                [100. + x, 200. + y, z]
            }
        };
        let size = |x, y, z| if rot { [y, x, z] } else { [x, y, z] };
        let from = at(0., 0., 0.);
        let bad = at(-80., 0., 0.);
        let dead_end = at(90., 0., 18.);
        let anchor = at(146., 0., 18.);
        let goal = at(590., 0., 18.);
        let grid = PathGrid {
            form_id: base,
            cell,
            points: [bad, dead_end, anchor, goal, at(55., 0., 350.)]
                .map(|pos| PathGridPoint {
                    pos,
                    enabled: true,
                    auto_generated: false,
                    connection_count: 1,
                })
                .to_vec(),
            adjacency: vec![vec![3], vec![4], vec![3], vec![], vec![1]],
            inter_cell: vec![],
            ref_links: vec![],
        };
        phys.world
            .add_static_box(base + 2, at(0., 0., -10.), [900., 900., 10.]);
        phys.world
            .add_static_box(base + 3, at(-55., 56., 23.), size(50., 50., 23.));
        phys.world
            .add_static_box(base + 4, at(405., 0., 9.), size(400., 260., 9.));
        phys.world.update_queries();
        let edges = [(from, bad, 3.)];
        let mut removed = grid.clone();
        removed.points[2].enabled = false;
        assert!(escape_connector(
            &removed,
            from,
            goal,
            &mut phys,
            &[],
            &edges,
            &[],
            (22., 128.9)
        )
        .is_none());
        let partition = fnv_nav::pathgrid::SubSpaceVolume::axis_aligned(
            base + 16,
            space,
            at(310., 0., 42.),
            size(8., 700., 300.),
        );
        assert!(escape_connector(
            &grid,
            from,
            goal,
            &mut phys,
            &[],
            &edges,
            &[partition],
            (22., 128.9)
        )
        .is_none());
        let plan = |p: &mut PhysState| {
            escape_connector(&grid, from, goal, p, &[], &edges, &[], (22., 128.9))
        };
        let way = plan(&mut phys).expect("stair exit");
        eprintln!("escape={way:?}");
        assert!(way.ends_with(&[anchor, goal]));
        assert!(!way.contains(&dead_end));
        assert_ne!(way[0], anchor);
        let id = FormId(base + 10);
        let pkg = FormId(base + 11);
        let mut state = OblivionAiSystemState {
            player_space: Some(space),
            player_cell_id: cell,
            ..default()
        };
        state.pathgrids.insert(cell, grid.clone());
        let mut npc = OblivionNpcAiState {
            form_id: id,
            cell_id: cell,
            space: Some(space),
            pos: from,
            move_speed: 152.,
            ..default()
        };
        apply_authoritative_game_sync(
            &mut npc,
            Some(pkg),
            Some(OblivionPackageType::Travel),
            Some(FormId(base + 12)),
            Some(cell),
            Some(goal),
            None,
        );
        record_blocked_edge(&mut npc, from, bad);
        state.npcs.insert(id, npc);
        phys.world
            .add_static_box(base + 5, at(310., 0., 99.), size(10., 850., 125.));
        phys.world.update_queries();
        assert!(plan(&mut phys).is_none());
        let tick = |s: &mut OblivionAiSystemState, p: &mut PhysState| {
            step_scripted_ai_with_world_nav(
                s,
                0.1,
                |_| (false, false),
                Hybrid,
                space,
                None,
                Some(p),
                None,
                |_| &[],
                |_| &[],
                |_| &[],
            )
        };
        for _ in 0..60 {
            tick(&mut state, &mut phys);
            assert_eq!(state.npcs[&id].pos, from);
            assert!(state.npcs[&id].path_waypoints.is_empty());
            assert!(state.pending_completed_packages.is_empty());
        }
        let refusal = &state.refused_starts[&id];
        assert!(!refusal.current(from, anchor, refusal.stamp));
        assert!(!refusal.current(anchor, goal, refusal.stamp));
        assert!(!refusal.current(from, goal, (refusal.stamp.0, refusal.stamp.1 + 1)));
        assert!(state.npcs[&id].blocked_edges.is_empty());
        phys.world.remove_ref(base + 5);
        phys.world.update_queries();
        tick(&mut state, &mut phys);
        assert!(!state.refused_starts.contains_key(&id));
        assert!(plan(&mut phys).is_some());
    }
    assert!(escort_marker_reached([7.99, 0., 0.], [0.; 3], 8.));
    assert!(!escort_marker_reached([8.01, 0., 0.], [0.; 3], 8.));
}
