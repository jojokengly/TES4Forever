use super::*;
use fnv_game::{Game, InstKey};
use fnv_nav::{pathgrid::PathGrids, NavGraph, Space};
use nvf_play::{
    phys::{cells::PhysCell, LoadCtx, PhysState},
    script::ScriptState,
};

#[test]
fn t143b_installed_transfer() {
    transfer(false);
}
#[test]
fn t145b_installed_moving_player() {
    transfer(true);
}
fn transfer(moving: bool) {
    let Some(root) = std::env::var_os("NVF_OBLIVION_DATA") else {
        return;
    };
    let dir = std::path::Path::new(&root);
    let dir = if dir.join("Oblivion.esm").exists() {
        dir.to_owned()
    } else {
        dir.join("Data")
    };
    let schemas = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    nvf_assets::data::set_oblivion_game(true);
    let names = ["Oblivion.esm"];
    let plugins = Box::leak(Box::new([
        fnv_esm::Plugin::open(&dir.join(names[0])).unwrap()
    ]));
    let lo = Box::leak(Box::new(fnv_esm::LoadOrder::new(plugins).unwrap()));
    let schema = Box::leak(Box::new(
        fnv_esm::Schema::load_dir(schemas.join("oblivion")).unwrap(),
    ));
    let index = Box::leak(Box::new(fnv_world::WorldIndex::build(lo, schema)));
    let assets =
        nvf_assets::GameData::open_for_plugins(&dir, &names, &schemas.join("nif")).unwrap();
    let grid = PathGrids::load(lo, schema, index, &mut NavGraph::default());
    let mut sc = ScriptState::over_plugins(plugins);
    let g = &mut sc.rt.as_mut().unwrap().game;
    g.cfg.package_interval = Some(1.);
    let actor = FormId(0x3a98);
    let quest = FormId(0x3636f);
    let door = FormId(0x1496f);
    let tp = g.world.placed.get(door).unwrap().teleport.unwrap();
    assert_eq!(tp.door, FormId(0x1d420));
    let cell = g.cell_of(tp.door).unwrap();
    let outside = FormId(0xac09);
    let from = [-185075., -30808., 297.3];
    let player = FormId::PLAYER_REF;
    g.start_quest(quest);
    let key = InstKey::Quest { quest };
    if moving {
        assert!(g.run_info(FormId(0x9279), Some(actor), false).unwrap());
        assert_eq!(g.var(key, 8).num(), 1.);
    } else {
        g.set_stage(quest, 85);

        g.instances.entry(key).or_default().script = g.data.quests[&quest].script;
        g.instances
            .get_mut(&key)
            .unwrap()
            .vars
            .insert(8, fnv_script::vm::Value::Num(1.));
    }
    if moving {
        *g = cold(g);
        assert_eq!(g.quest_state(quest).stage(), 85);
        assert_eq!(g.var(key, 8).num(), 1.);
    }
    g.set_actor_place(actor, Some(outside), [-185085., -30808., 303.3], 0.)
        .unwrap();
    g.set_actor_place(player, Some(outside), from, 0.).unwrap();
    g.set_loaded([outside].into_iter().collect());
    let _ = g.world.unlock(door);
    let _ = g.world.unlock(tp.door);
    let pkg = g.evaluate_package(actor);
    assert_eq!(pkg, Some(FormId(0x5693)));
    g.set_actor_place(player, Some(cell), tp.pos, 0.).unwrap();
    assert_eq!(
        g.complete_door_crossing(door, Some(cell), Some((Some(outside), from))),
        1
    );
    g.set_loaded([cell].into_iter().collect());
    let play = nvf_play::PlayData {
        lo,
        schema,
        index,
        world: 60,
        interior: Some(cell.0),
        eye: tp.pos,
        heading_deg: 0.,
        pitch_deg: 0.,
        auto_walk: 0.,
        start_at_cell_spot: false,
        packages: false,
    };
    let sim = nvf_play::sim::SimState::new_with_mod_roots(lo, schema, index, &[]);
    let ctx = LoadCtx {
        d: &play,
        sim: &sim,
        data: Some(&assets),
    };
    if moving {
        verify_shelf_corridor(&play, &sim, &assets, &grid);
    }
    let mut ph = PhysState::default();
    ph.world = nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(default()));
    ph.reset(nvf_play::phys::cells::Space::Interior(cell.0));
    ph.load(&ctx, PhysCell::Interior(cell.0));
    ph.world.update_queries();
    let goal = g.world.placed.get(FormId(0x1d416)).unwrap().pos;
    let old = [tp.pos[0] - 160., tp.pos[1], tp.pos[2]];
    let params = nvf_play::phys::npc_params(None);
    let dir = (Vec3::from(goal) - Vec3::from(old)).truncate().normalize();
    let hit = crate::locomotion::step_npc_swept(
        &mut ph,
        old,
        (Vec3::from(old) + (dir * 9.33).extend(0.)).to_array(),
        params.radius,
        params.height,
        &[],
        &[],
    );
    assert!(hit.blocked && hit.moved_dist == 0.);
    assert!(matches!(
        hit.hit_owner,
        Some(fnv_phys::Owner::Ref {
            form_id: 0x1d3a0,
            ..
        })
    ));
    assert_eq!(g.cell_of(actor), Some(outside));
    let result = companion_arrival::settle(g, &mut ph, &grid);
    assert_eq!(result.placed, 1, "{result:?}");
    let at = g.world.get(actor).unwrap().pos;
    assert_ne!(at, old, "unverified offset");
    let space = Space::Interior(cell.0);
    assert_eq!(g.cell_of(actor), Some(cell));
    let balcony = g
        .world
        .placed
        .get(FormId(0x14970))
        .unwrap()
        .teleport
        .unwrap();
    assert!((at[2] - tp.pos[2]).abs() <= params.stair_step_height.max(params.step_height));
    assert!((at[2] - balcony.pos[2]).abs() > params.height);
    assert_eq!(g.quest_state(quest).stage(), 85);
    let mut state = OblivionAiSystemState {
        player_cell_id: cell.0,
        player_space: Some(space),
        player_pos: tp.pos,
        ..default()
    };
    state
        .pathgrids
        .replace_all(fnv_world::pathgrid::PathGrid::from_load_order(lo));
    state.npcs.insert(
        actor,
        OblivionNpcAiState {
            form_id: actor,
            cell_id: cell.0,
            space: Some(space),
            pos: at,
            move_speed: 140.,
            ..default()
        },
    );
    let def = g.package_def(&pkg.unwrap()).unwrap();
    apply_authoritative_game_sync(
        state.npcs.get_mut(&actor).unwrap(),
        pkg,
        map_package_type(def.ty),
        g.package_target(actor, def),
        Some(cell.0),
        Some(goal),
        None,
    );
    let mut cache = crate::navmesh::OblivionRuntimeNavCache::default();
    if moving {
        ph.player = Some(ph.world.add_character(0, default(), tp.pos));
    }
    let mut moved = 0.;
    let mut completed_once = 0;
    for tick in 0..if moving { 650 } else { 240 } {
        if moving && tick >= 30 {
            state.player_pos = Vec3::from(tp.pos)
                .lerp(goal.into(), ((tick - 30) as f32 / 16.).min(1.))
                .to_array();
            g.set_actor_place(player, Some(cell), state.player_pos, 0.)
                .unwrap();
            ph.world
                .place_character(ph.player.as_mut().unwrap(), state.player_pos);
        }
        // Like the host, reconcile after a result script evaluates new
        // packages. A completed Escort can become Follow in the same tick.
        if moving {
            let npc = state.npcs.get_mut(&actor).unwrap();
            let extra = &g.extra[&actor];
            let pid = extra.current_package;
            if pid != npc.authoritative_package_id {
                if let Some(def) = pid.and_then(|id| g.package_def(&id)) {
                    let loc = match def.location.map(|l| l.kind) {
                        Some(fnv_game::package::LocationKind::NearReference(r)) => r,
                        _ => None,
                    };
                    npc.follow_radius = follow_radius(def);
                    let (target, dest, _) = classify_package_refs(
                        def.ty,
                        npc.follow_radius,
                        g.package_target(actor, def),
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
                        Some(cell.0),
                        end,
                        None,
                    );
                } else {
                    apply_authoritative_game_sync(npc, None, None, None, None, None, None);
                }
            }
            sync_reported_goal_met(npc, pid, extra.package_goal_met);
        }
        sync_actor_packages(g, &mut state);
        derive_npc_package_state(g, &mut state);
        let prev = state.npcs[&actor].pos;
        step_scripted_ai_with_world_nav(
            &mut state,
            0.05,
            |_| (false, false),
            crate::nav::OblivionNavMode::Hybrid,
            space,
            Some(&grid),
            Some(&mut ph),
            Some(&mut cache),
            |_| &[],
            |_| &[],
            |_| &[],
        );
        let pos = state.npcs[&actor].pos;
        let step = Vec3::from(pos).distance(prev.into());
        assert!(step <= 36., "jump {prev:?} -> {pos:?}");
        moved += step;
        g.set_actor_place(actor, Some(cell), pos, 0.).unwrap();
        let completed = std::mem::take(&mut state.pending_completed_packages);
        if moving
            && completed
                .iter()
                .any(|&(id, p)| id == actor && Some(p) == pkg)
        {
            assert!(escort_marker_reached(pos, goal, 8.));
        }
        completed_once += completed
            .iter()
            .filter(|&&(a, p)| a == actor && Some(p) == pkg)
            .count();
        commit_tes4_package_activations_and_completions(g, &mut state, vec![], completed);
        g.tick();
        if g.quest_state(quest).stage() == 87 && (!moving || tick >= 46) {
            if moving {
                assert!(Vec3::from(state.player_pos).distance(goal.into()) < 0.01);
            }
            assert!(moved > 16.);
            assert_eq!(completed_once, 1);
            assert_eq!(g.var(key, 14).num(), 1.);
            assert!((pos[0] - goal[0]).hypot(pos[1] - goal[1]) <= WAYPOINT_ARRIVAL_RADIUS);
            let restored = cold(g);
            assert_eq!(restored.quest_state(quest).stage(), 87);
            assert_eq!(restored.cell_of(actor), Some(cell));
            assert!(restored.oblivion_scripts.companion_arrivals.is_empty());
            return;
        }
    }
    let npc = &state.npcs[&actor];
    panic!(
        "start {at:?} end {:?} target {:?} pkg {:?} limits {:?} current {:?} stage {}",
        npc.pos,
        npc.package_target_pos,
        npc.authoritative_package_id,
        npc.escort_limits,
        g.extra[&actor].current_package,
        g.quest_state(quest).stage()
    );
}

fn cold<'a>(g: &Game<'a>) -> Game<'a> {
    use fnv_game::snapshot_serde::{snapshot_from_slice, snapshot_to_vec};
    let snap = snapshot_from_slice(&snapshot_to_vec(&g.snapshot()).unwrap()).unwrap();
    let world = fnv_sim::World::restore(g.world.forms, g.world.placed, &snap.sim).unwrap();
    Game::restore(g.data, world, g.cfg, &snap).unwrap()
}

fn party(
    base: u32,
    title: &str,
    yaw: f32,
    locked: bool,
    move_prop: bool,
) -> (ScriptState, PhysState, FormId, [FormId; 2]) {
    // Override the prop's placement, not the collision test's answer.
    let prop = |file: &str, masters: &[&str], at| {
        let cell = (base + 21).to_le_bytes();
        let body = [
            sub(b"NAME", &(base + 4).to_le_bytes()),
            sub(b"DATA", &pose_bytes(at)),
        ]
        .concat();
        let placed = tes4_rec(b"REFR", 0x01000000 | (base + 50), &body);
        let group = tes4_grup(cell, 6, &tes4_grup(cell, 9, &placed));
        tes4_plugin_with_masters(file, masters, &[(b"CELL", group)])
    };
    let mut plugins = vec![
        build_escort_plugin(base, title, false, 500),
        prop("Hall.esp", &["EscortTest.esm"], [310., 310., 60.]),
    ];
    if move_prop {
        plugins.push(prop(
            "Move.esp",
            &["EscortTest.esm", "Hall.esp"],
            [10. - 160. * yaw.cos(), 160. * yaw.sin(), 60.],
        ));
    }
    let mut sc = ScriptState::over_plugins(&plugins);
    let g = &mut sc.rt.as_mut().unwrap().game;
    let door = FormId(base + 14);
    let actors = [FormId(base + 10), FormId(base + 11)];
    let dest = FormId(base + 21);
    let src = FormId(base + 32);
    let tp = g.world.placed.get(door).unwrap().teleport.unwrap();
    for a in actors {
        g.extra.entry(a).or_default().teammate = true;
        g.set_actor_place(a, Some(src), [590., 0., 0.], 0.).unwrap();
    }
    g.set_actor_place(FormId::PLAYER_REF, Some(dest), tp.pos, yaw)
        .unwrap();
    g.set_loaded([dest].into_iter().collect());
    if locked {
        g.world.lock(door, Some(100)).unwrap();
    }
    g.complete_door_crossing(door, Some(dest), Some((Some(src), [600., 0., 0.])));
    let mut ph = PhysState::default();
    ph.world = nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(default()));
    ph.reset(nvf_play::phys::cells::Space::Interior(dest.0));
    (sc, ph, dest, actors)
}

#[test]
fn t143b_rotated_party_deferred_and_restored() {
    for (base, title, yaw) in [
        (61000, "Verde", 0.),
        (75000, "Lumiere", std::f32::consts::FRAC_PI_2),
    ] {
        for obstacle in [false, true] {
            let (mut sc, mut ph, cell, actors) = party(base, title, yaw, false, obstacle);
            let g = &mut sc.rt.as_mut().unwrap().game;
            let grid = PathGrids::default();
            assert_eq!(companion_arrival::settle(g, &mut ph, &grid).deferred, 2);
            assert_ne!(g.cell_of(actors[0]), Some(cell));
            *g = cold(g);
            ph.cells.insert(PhysCell::Interior(cell.0), default());
            ph.world
                .add_static_box(20, [0., 0., -10.], [400., 400., 10.]);
            let preferred = [10. - 160. * yaw.cos(), 160. * yaw.sin(), 0.];
            let prop = FormId(0x01000000 | (base + 50));
            let pos = g.world.placed.get(prop).unwrap().pos;
            assert_eq!(pos[0] < 300., obstacle);
            ph.world.add_static_box(prop.0, pos, [20., 20., 60.]);
            ph.world.update_queries();
            let report = companion_arrival::settle(g, &mut ph, &grid);
            assert_eq!(report.placed, 2, "{report:?}");
            let [a, b] = actors.map(|id| {
                assert_eq!(g.cell_of(id), Some(cell));
                Vec3::from(g.world.get(id).unwrap().pos)
            });
            assert!(a.distance(b) >= 44.);
            assert_eq!(a.distance(preferred.into()) < 1., !obstacle);
            let mut restored = cold(g);
            assert_eq!(
                companion_arrival::settle(&mut restored, &mut ph, &grid).placed,
                0
            );
            assert_eq!(restored.world.get(actors[0]).unwrap().pos, a.to_array());
        }
    }
}

#[test]
fn t143b_reject_sealed_void_low_ceiling_locks_and_superseded_moves() {
    for case in [
        "wall",
        "void",
        "low",
        "lock",
        "move",
        "disabled",
        "relock",
        "other_cell",
    ] {
        let (mut sc, mut ph, cell, actors) = party(91000, "Montagne", 0., case == "lock", false);
        let g = &mut sc.rt.as_mut().unwrap().game;
        let grid = PathGrids::default();
        ph.cells.insert(PhysCell::Interior(cell.0), default());
        if case != "void" {
            ph.world
                .add_static_box(20, [0., 0., -10.], [400., 400., 10.]);
        }
        match case {
            "wall" => {
                for (x, y) in [(1f32, 0f32), (-1., 0.), (0., 1.), (0., -1.)] {
                    ph.world.add_static_box(
                        30 + (x + 2. * y + 2.) as u32,
                        [10. + x * 34., y * 34., 90.],
                        [2. + y.abs() * 42., 2. + x.abs() * 42., 90.],
                    );
                }
            }
            "low" => {
                ph.world
                    .add_static_box(21, [0., 0., 90.], [400., 400., 10.]);
            }
            "move" => g
                .set_actor_place(actors[0], Some(FormId(91032)), [888., 0., 0.], 0.)
                .unwrap(),
            "disabled" => g.world.set_enabled(actors[0], false).unwrap(),
            "relock" => g.world.lock(FormId(91014), Some(100)).unwrap(),
            "other_cell" => ph.reset(nvf_play::phys::cells::Space::Interior(cell.0 + 1)),
            _ => {}
        }
        ph.world.update_queries();
        let report = companion_arrival::settle(g, &mut ph, &grid);
        assert_eq!(
            g.cell_of(actors[0]),
            Some(FormId(91032)),
            "{case} {report:?}"
        );
        if matches!(case, "low" | "void" | "wall") {
            assert_eq!(report.blocked, 2, "{case}")
        }
        if case == "move" {
            assert_eq!(g.world.get(actors[0]).unwrap().pos[0], 888.);
        }
    }
}

#[test]
fn t145b_escort_coasting() {
    let actor = FormId(7412);
    let cell = 921;
    let space = Some(Space::Interior(cell));
    let goal = [100., 0., 0.];
    let mut state = OblivionAiSystemState {
        player_cell_id: cell,
        player_space: space,
        player_pos: goal,
        ..default()
    };
    let mut npc = OblivionNpcAiState {
        form_id: actor,
        cell_id: cell,
        space,
        pos: [66., 0., 0.],
        move_speed: 100.,
        ..default()
    };
    apply_authoritative_game_sync(
        &mut npc,
        Some(FormId(7413)),
        Some(OblivionPackageType::Escort),
        Some(FormId::PLAYER_REF),
        Some(cell),
        Some(goal),
        None,
    );
    npc.escort_target = Some(FormId::PLAYER_REF);
    npc.escort_limits = Some((500., 8.));
    npc.path_waypoints = vec![[70., 0., 0.], [94., 0., 0.]];
    state.npcs.insert(actor, npc);
    step_oblivion_ai_state(&mut state, 0.05);
    let n = &state.npcs[&actor];
    assert!(
        n.pos[0] > 66. && n.pos[0] <= 71.1,
        "feet {:?} tail {:?}",
        n.pos,
        n.path_waypoints
    );
    let mut events = Vec::new();
    for _ in 0..10 {
        step_oblivion_ai_state(&mut state, 0.05);
        events.append(&mut state.pending_completed_packages);
    }
    assert_eq!(events, vec![(actor, FormId(7413))]);
    assert!(escort_marker_reached(state.npcs[&actor].pos, goal, 8.));
}

fn verify_shelf_corridor(
    play: &nvf_play::PlayData,
    sim: &nvf_play::sim::SimState,
    assets: &nvf_assets::GameData,
    grid: &PathGrids,
) {
    let mut play = *play;
    let cell = 0x30425;
    play.interior = Some(cell);
    let feet = [1570., 1791., 6870.];
    play.eye = feet;
    let mut ph = PhysState::default();
    ph.world = fnv_phys::PhysWorld::new(default()).into();
    ph.reset(nvf_play::phys::cells::Space::Interior(cell));
    ph.load(
        &LoadCtx {
            d: &play,
            sim,
            data: Some(assets),
        },
        PhysCell::Interior(cell),
    );
    let mut body = ph.world.add_character(0, default(), feet);
    body.grounded = true;
    ph.player = Some(body);
    ph.world.update_queries();
    let here = fnv_nav::Place {
        space: Space::Interior(cell),
        pos: feet,
    };
    let pivot = [feet[0], feet[1], feet[2] + 117.];
    let eye = [feet[0], feet[1], feet[2] + 112.];
    let view = nvf_play::control::Crosshair {
        camera: pivot,
        dir: [0., 1., 0.],
        pivot,
        shoulder: [40., -10.],
    };
    let at = crate::pilot::object_view_step(&mut ph, grid, here, FormId(0x60902), eye, Some(&view))
        .unwrap();
    assert!(crate::pilot::object_view_clear(&mut ph, grid, here, at));
    ph.world.add_static_box(
        8989,
        Vec3::from(feet).lerp(at.into(), 0.5).to_array(),
        [10., 100., 150.],
    );
    ph.world.update_queries();
    assert!(!crate::pilot::object_view_clear(&mut ph, grid, here, at));
}
