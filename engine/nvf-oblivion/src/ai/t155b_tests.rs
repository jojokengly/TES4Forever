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

fn tick(state: &mut OblivionAiSystemState, phys: &mut PhysState, grid: Option<&PathGrids>) {
    let space = state.player_space.unwrap();
    step_scripted_ai_with_world_nav(
        state,
        1. / 60.,
        |_| (false, false),
        crate::nav::OblivionNavMode::Hybrid,
        space,
        grid,
        Some(phys),
        None,
        |_| &[],
        |_| &[],
        |_| &[],
    );
}
fn walking(
    actor: FormId,
    cell: FormId,
    pos: [f32; 3],
    pkg: FormId,
    marker: FormId,
    goal: [f32; 3],
) -> OblivionAiSystemState {
    let space = Some(Space::Interior(cell.0));
    let mut npc = OblivionNpcAiState {
        form_id: actor,
        cell_id: cell.0,
        space,
        pos,
        move_speed: 100.,
        ..default()
    };
    apply_authoritative_game_sync(
        &mut npc,
        Some(pkg),
        Some(OblivionPackageType::Travel),
        Some(marker),
        Some(cell.0),
        Some(goal),
        None,
    );
    let mut state = OblivionAiSystemState {
        player_space: space,
        player_cell_id: cell.0,
        player_pos: [500., 500., 0.],
        ..default()
    };
    state.npcs.insert(actor, npc);
    state
}

#[test]
fn t155b_installed() {
    let Some(root) = std::env::var_os("NVF_OBLIVION_DATA") else {
        return;
    };
    let dir = crate::test_fixtures::data_dir(&root);
    let evidence = std::env::var_os("T155B_EVIDENCE").map(std::path::PathBuf::from);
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
        load("d056")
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
        FormId(0x16555),
        FormId(0x1651a),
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
        sim.world = fnv_sim::World::restore(sim.forms, sim.refs, &load("d056").2.game.sim).unwrap();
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
    for tag in ["d056", "d057", "d058"] {
        let snap = if evidence.is_some() {
            load(tag).2.game
        } else {
            base.snapshot()
        };
        let world =
            fnv_sim::World::restore(base.world.forms, base.world.placed, &snap.sim).unwrap();
        let mut g = Game::restore(base.data, world, base.cfg, &snap).unwrap();
        g.cfg.package_interval = Some(1.);
        g.set_loaded([cell].into_iter().collect());
        let pos = if evidence.is_some() {
            assert_eq!(g.extra[&actor].current_package, Some(pkg));
            assert_eq!(g.quest_state(quest).stage(), 32);
            g.world.peek(actor).unwrap().pos
        } else {
            [1527.9939, 5441.8896, -992.0447]
        };
        let def = g.package_def(&pkg).unwrap();
        let loc = def.location.unwrap();
        assert!(
            matches!(loc.kind,fnv_game::package::LocationKind::NearReference(Some(r)) if r==marker)
        );
        assert_eq!(loc.radius, 0);
        let mut state = walking(actor, cell, pos, pkg, marker, goal);
        state
            .pathgrids
            .replace_all(fnv_world::pathgrid::PathGrid::from_load_order(lo));
        derive_npc_package_state(&g, &mut state);
        let radius = state.npcs[&actor].travel_radius.unwrap();
        assert_eq!(radius, 8.);
        let support = crate::locomotion::ground_feet(&mut phys, goal, 0., 64., [0.; 2], &[]);
        let plan = crate::steering::resolve_walkable_target_pos(&mut phys, pos, goal, &[]);
        eprintln!("{tag} pkg={pkg:?} marker={goal:?} plan={plan:?} feet={pos:?} r={radius} support={support:?} raw={} body={:?}",travel_at_goal(&state.npcs[&actor],radius),phys.actor_heights.get(&actor.0));
        assert!(!travel_at_goal(&state.npcs[&actor], radius));
        tick(&mut state, &mut phys, Some(&grid));
        let n = &state.npcs[&actor];
        eprintln!(
            "post={:?} rejected={} tail={:?} idx={} source={} done={:?}",
            n.pos,
            n.last_step_rejected,
            n.path_waypoints.last(),
            n.waypoint_idx,
            n.last_route_source,
            state.pending_completed_packages
        );
        assert_eq!(n.package_target_pos, Some(goal));
        let out = consume_pending_ai_outputs(&mut state);
        assert_eq!(out.completed_packages, [(actor, pkg)]);
        if evidence.is_none() {
            break;
        }
        g.events.clear();
        commit_tes4_package_activations_typed(
            &mut g,
            &mut state,
            out.package_activations,
            out.completed_packages,
        );
        assert_eq!(g.quest_state(quest).stage(), 34);
        let done=g.events.iter().filter(|e|matches!(&e.kind,EventKind::BlockRun{block,on:Some(a),..} if *a==actor && block.eq_ignore_ascii_case("OnPackageDone"))).count();
        eprintln!("done events={done}");
        assert_eq!(done, 1);
        let before = g.events.len();
        tick(&mut state, &mut phys, Some(&grid));
        assert!(state.pending_completed_packages.is_empty());
        assert_eq!(g.events.len(), before);
        let after = cold(&g);
        assert_eq!(after.quest_state(quest).stage(), 34);
        assert!(
            after.extra[&actor].current_package != Some(pkg)
                || after.extra[&actor].package_goal_met
        );
    }
    if evidence.is_none() {
        return;
    }
    for branch in ["d056", "d058"] {
        let snap = load("d055").2.game;
        let world =
            fnv_sim::World::restore(base.world.forms, base.world.placed, &snap.sim).unwrap();
        let mut g = Game::restore(base.data, world, base.cfg, &snap).unwrap();
        g.cfg.package_interval = Some(1.);
        g.cfg.frame_seconds = 1. / 30.;
        g.set_loaded([cell].into_iter().collect());
        let player = FormId::PLAYER_REF;
        let destination = load(branch).0.place.feet;
        let mut host = ScriptState::over_plugins(plugins);
        let rt = host.rt.as_mut().unwrap();
        rt.game = g;
        let start = load("d055").0.place.feet;
        let trace =
            std::fs::read_to_string(evidence.as_ref().unwrap().join(branch).join("raw.log"))
                .unwrap();
        let mut poses = vec![start];
        poses.extend(trace.lines().filter_map(|line| {
            let coords = line.split_once("walking: at (")?.1.split_once(')')?.0;
            let mut n = coords.split(',').map(|v| v.trim().parse::<f32>().ok());
            Some([n.next()??, n.next()??, n.next()??])
        }));
        assert!(poses.len() > 2);
        poses.push(destination);
        assert_eq!(rt.game.quest_state(quest).stage(), 30);
        let body = fnv_phys::CharacterParams::default();
        'walk: for edge in poses.windows(2) {
            let a = Vec3::from(edge[0]);
            let b = Vec3::from(edge[1]);
            let steps = (a.distance(b) / body.radius).ceil().max(1.) as usize;
            for i in 0..=steps {
                let feet = a.lerp(b, i as f32 / steps as f32).to_array();
                rt.game
                    .set_actor_place(player, Some(cell), feet, 0.)
                    .unwrap();
                nvf_play::script_trigger::update(
                    rt,
                    &nvf_play::PlayWorld(play),
                    &phys,
                    Some(&data),
                    Some(nvf_play::script_events::Capsule {
                        feet,
                        radius: body.radius,
                        height: body.height,
                    }),
                    false,
                    &[],
                );
                if rt.game.extra[&actor].current_package == Some(pkg) {
                    break 'walk;
                }
            }
        }
        let mut g = host.rt.take().unwrap().game;
        eprintln!(
            "from d055 {branch} stage={} pkg={:?}",
            g.quest_state(quest).stage(),
            g.extra[&actor].current_package
        );
        assert_eq!(g.extra[&actor].current_package, Some(pkg));
        let at = g.world.peek(actor).unwrap().pos;
        let mut state = walking(actor, cell, at, pkg, marker, goal);
        state
            .pathgrids
            .replace_all(fnv_world::pathgrid::PathGrid::from_load_order(lo));
        state.player_pos = destination;
        g.events.clear();
        for frame in 0..1200 {
            derive_npc_package_state(&g, &mut state);
            tick(&mut state, &mut phys, Some(&grid));
            let pos = state.npcs[&actor].pos;
            g.set_actor_place(actor, Some(cell), pos, 0.).unwrap();
            let out = consume_pending_ai_outputs(&mut state);
            if !out.completed_packages.is_empty() {
                assert_eq!(out.completed_packages, [(actor, pkg)]);
                eprintln!("physical d055 {branch} frame={frame} start={at:?} feet={pos:?}");
                commit_tes4_package_activations_typed(
                    &mut g,
                    &mut state,
                    out.package_activations,
                    out.completed_packages,
                );
                break;
            }
        }
        let n = &state.npcs[&actor];
        assert_eq!(
            g.quest_state(quest).stage(),
            34,
            "{branch} {:?} {:?}",
            n.pos,
            n.path_waypoints
        );
        assert_eq!(g.events.iter().filter(|e|matches!(&e.kind,EventKind::BlockRun{block,on:Some(a),..} if *a==actor && block.eq_ignore_ascii_case("OnPackageDone"))).count(),1);
    }
}

fn cold<'a>(g: &Game<'a>) -> Game<'a> {
    let bytes = fnv_game::snapshot_serde::snapshot_to_vec(&g.snapshot()).unwrap();
    let snap = fnv_game::snapshot_serde::snapshot_from_slice(&bytes).unwrap();
    let world = fnv_sim::World::restore(g.world.forms, g.world.placed, &snap.sim).unwrap();
    Game::restore(g.data, world, g.cfg, &snap).unwrap()
}

// Original records encoded through the shared test-only TES4 fixture writer.
fn fixture(
    seed: u32,
    label: &str,
    goal: [f32; 3],
    radius: i32,
    omit: bool,
    flight: bool,
) -> (ScriptState, OblivionAiSystemState, PhysState, FormId) {
    use crate::same_cell_door_drop_tests::{sub, tes4_grup, tes4_plugin, tes4_rec};
    let actor = FormId(seed + 1);
    let cell = FormId(seed + 2);
    let marker = FormId(seed + 3);
    let pkg = FormId(seed + 4);
    let stat = seed + 5;
    let actor_base = seed + 6;
    let name = sub(b"FULL", format!("{label}\0").as_bytes());
    let at = |sig, id, base: u32, p: [f32; 3]| {
        let mut pose = [0; 24];
        for (dst, x) in pose.chunks_exact_mut(4).zip(p) {
            dst.copy_from_slice(&x.to_le_bytes());
        }
        tes4_rec(
            sig,
            0x400,
            id,
            &[sub(b"NAME", &base.to_le_bytes()), sub(b"DATA", &pose)].concat(),
        )
    };
    let loc = |r: i32| {
        tes4_rec(
            b"PACK",
            0,
            pkg.0,
            &[
                sub(b"PKDT", &[0, 0, 0, 0, 6, 0, 0, 0]),
                sub(
                    b"PLDT",
                    &[0u32.to_le_bytes(), marker.0.to_le_bytes(), r.to_le_bytes()].concat(),
                ),
                sub(b"PSDT", &[255, 255, 0, 255, 0, 0, 0, 0]),
            ]
            .concat(),
        )
    };
    let pos = [goal[0], goal[1], goal[2] - 11.12];
    let refs = |p| {
        let mut children = at(
            if flight { b"ACRE" } else { b"ACHR" },
            actor.0,
            actor_base,
            pos,
        );
        children.extend(at(
            b"REFR",
            seed + 8,
            seed + 9,
            [pos[0] + 3., pos[1], pos[2]],
        ));
        if !omit {
            children.extend(at(b"REFR", marker.0, stat, p));
        }
        [
            tes4_rec(
                b"CELL",
                0,
                cell.0,
                &[sub(b"DATA", &[1]), name.clone()].concat(),
            ),
            tes4_grup(
                cell.0.to_le_bytes(),
                6,
                &tes4_grup(cell.0.to_le_bytes(), 8, &children),
            ),
        ]
        .concat()
    };
    let mut body = [name.clone(), sub(b"PKID", &pkg.0.to_le_bytes())].concat();
    if flight {
        let mut acbs = [0; 16];
        acbs[0] = 32;
        body.extend(sub(b"ACBS", &acbs));
    }
    let sig = if flight { b"CREA" } else { b"NPC_" };
    let plugins = [
        tes4_plugin(
            "Route.esm",
            &[],
            &[
                (b"PACK", loc(55)),
                (b"DOOR", tes4_rec(b"DOOR", 0, seed + 9, &name)),
                (sig, tes4_rec(sig, 0, actor_base, &body)),
                (b"STAT", tes4_rec(b"STAT", 0, stat, &name)),
                (b"CELL", refs([goal[0], goal[1], goal[2] + 200.])),
            ],
        ),
        tes4_plugin(
            "Revision.esp",
            &["Route.esm"],
            &[(b"PACK", loc(radius)), (b"CELL", refs(goal))],
        ),
    ];
    let mut sc = ScriptState::over_plugins(&plugins);
    let g = &mut sc.rt.as_mut().unwrap().game;
    g.cfg.package_interval = Some(1.);
    g.set_loaded([cell].into_iter().collect());
    assert_eq!(g.evaluate_package(actor), Some(pkg));
    assert_eq!(
        g.package_def(&pkg).unwrap().location.unwrap().radius,
        radius
    );
    if !omit {
        assert_eq!(g.world.placed.get(marker).unwrap().pos, goal);
    }
    let state = walking(actor, cell, pos, pkg, marker, goal);
    let mut phys = scene(cell.0);
    phys.cells.insert(PhysCell::Interior(cell.0), default());
    assert!(phys
        .world
        .add_static_box(seed + 7, [pos[0], pos[1], pos[2] - 5.], [160., 160., 5.]));
    phys.world.update_queries();
    (sc, state, phys, actor)
}

#[test]
fn t155b_rotated_winning_point_and_boundaries() {
    for (seed, name, goal, axis) in [
        (4000, "West", [0., 0., 11.12], 0),
        (8000, "Porte", [90., -40., 61.12], 1),
    ] {
        let (sc, base, mut phys, actor) = fixture(seed, name, goal, 0, false, false);
        for (offset, expect) in [(8.01, false), (7.99, true), (0., true)] {
            let mut state = base.clone();
            let npc = state.npcs.get_mut(&actor).unwrap();
            npc.pos[axis] += offset;
            npc.move_speed = if expect { 100. } else { 0. };
            let raw = npc.pos;
            npc.path_waypoints = vec![[goal[0], goal[1], raw[2]]];
            derive_npc_package_state(&sc.rt.as_ref().unwrap().game, &mut state);
            assert_eq!(state.npcs[&actor].travel_radius, Some(8.));
            tick(&mut state, &mut phys, None);
            let n = &state.npcs[&actor];
            eprintln!(
                "offset={offset} feet={:?} tail={:?} idx={} done={:?}",
                n.pos,
                n.path_waypoints.last(),
                n.waypoint_idx,
                state.pending_completed_packages
            );
            assert_eq!(n.package_target_pos, Some(goal));
            if expect {
                assert_eq!(n.pos, raw);
                assert!(n.path_waypoints.is_empty());
            }
            assert_eq!(!state.pending_completed_packages.is_empty(), expect);
        }
    }
}

#[test]
fn t155b_separation_and_motion_controls() {
    let (mut sc, base, mut phys, actor) =
        fixture(5300, "Neutral", [0., 0., 11.12], 0, false, false);
    let game = &mut sc.rt.as_mut().unwrap().game;
    let cell = base.npcs[&actor].cell_id;
    let marker = base.npcs[&actor].package_target_ref.unwrap();
    let gate = FormId(actor.0 + 7);
    game.world.lock(gate, Some(100)).unwrap();
    assert!(game.npc_door_locked_against(actor, gate));
    for (tag, centre, half) in [
        ("thin", [0., 0., 6.], [80., 80., 0.05]),
        ("deck", [0., 0., 9.], [80., 80., 1.]),
        ("divider", [3., 0., 60.], [0.1, 40., 60.]),
        ("ceiling", [0., 0., 87.], [80., 80., 1.]),
    ] {
        let mut state = base.clone();
        if tag == "divider" {
            state.npcs.get_mut(&actor).unwrap().pos[0] = 7.;
        }
        assert!(phys.world.add_static_box(gate.0, centre, half));
        phys.world.update_queries();
        derive_npc_package_state(game, &mut state);
        tick(&mut state, &mut phys, None);
        assert!(state.pending_completed_packages.is_empty(), "{tag}");
    }
    phys.world.remove_ref(gate.0);
    phys.world.update_queries();
    for tag in [
        "air",
        "live_swim",
        "live_air",
        "guided",
        "waiting",
        "planned_drop",
        "swim",
        "drop",
        "portal",
        "below",
        "unknown",
        "rejected",
        "disabled",
        "wet",
        "gap",
        "unconscious",
        "dead",
    ] {
        let mut state = base.clone();
        let npc = state.npcs.get_mut(&actor).unwrap();
        match tag {
            "live_air" | "live_swim" => {
                let mut motion = game.motion(actor);
                motion.swimming = tag == "live_swim";
                motion.in_air = tag == "live_air";
                game.set_motion(actor, motion);
            }
            "waiting" => npc.waiting_door = Some((FormId(999), 0.)),
            "planned_drop" => npc.planned_drops.push((npc.pos, [0., 0., -150.])),
            "air" | "swim" => {
                assert!(phys.add_npc_in_air(actor.0, npc.pos));
                let ch = &mut phys.npcs.get_mut(&actor.0).unwrap().ch;
                ch.swimming = tag == "swim";
                ch.grounded = tag == "swim";
                ch.vertical_speed = -60.;
            }
            "drop" => npc.airborne_recovery_active = true,
            "portal" => npc.cross_cell_door_ref = Some(FormId(900)),
            "below" => npc.pos[2] = 28.,
            "unknown" => {
                phys.cells.clear();
            }
            "disabled" => game.world.set_enabled(marker, false).unwrap(),
            "wet" => phys
                .world
                .set_water(fnv_phys::WaterArea::Interior, Some(180.)),
            "gap" => {
                phys.world.remove_ref(5307);
                phys.world.update_queries();
            }
            "unconscious" => npc.unconscious_timer = 3.,
            "dead" => npc.is_dead = true,
            _ => {}
        }
        derive_npc_package_state(game, &mut state);
        let npc = state.npcs.get_mut(&actor).unwrap();
        // derive_npc_package_state rebuilds passenger assignments from leaders.
        // Simulate the active guide at the point where the commit reads it.
        if tag == "guided" {
            npc.guided_by = Some((FormId::PLAYER_REF, 150.));
        }
        npc.tentative_arrival = Some((Some(OblivionPackageType::Travel), false));
        npc.last_step_rejected = tag == "rejected";
        finalize_package_completions(&mut state, Some(&mut phys), Space::Interior(cell));
        assert!(state.pending_completed_packages.is_empty(), "{tag}");
        game.forget_motion(actor);
        phys.remove_npc(actor.0);
        phys.cells.insert(PhysCell::Interior(cell), default());
        game.world.set_enabled(marker, true).unwrap();
        phys.world.set_water(fnv_phys::WaterArea::Interior, None);
    }
}

#[test]
fn t155b_record_authority_and_siblings() {
    for (omit, fly, radius) in [(true, false, 0), (false, true, 0), (false, false, 48)] {
        let (sc, mut state, mut phys, actor) =
            fixture(9400, "North", [4., -92., 11.12], radius, omit, fly);
        let g = &sc.rt.as_ref().unwrap().game;
        if fly {
            assert!(g.flies(actor));
        }
        derive_npc_package_state(g, &mut state);
        if omit || radius == 48 {
            assert!(state.npcs[&actor].travel_radius.is_none());
        }
        tick(&mut state, &mut phys, None);
        assert_eq!(!state.pending_completed_packages.is_empty(), radius == 48);
        for ty in [
            OblivionPackageType::Escort,
            OblivionPackageType::Follow,
            OblivionPackageType::Wander,
            OblivionPackageType::UseItemAt,
            OblivionPackageType::Sleep,
            OblivionPackageType::Eat,
        ] {
            state.npcs.get_mut(&actor).unwrap().current_package = Some(ty);
            derive_npc_package_state(g, &mut state);
            assert_eq!(state.npcs[&actor].travel_radius, None);
        }
    }
}

#[test]
fn t155b_live_recheck_clearance_and_single_commit() {
    let goal = [500., 100., 11.12];
    let (mut sc, mut state, mut phys, actor) = fixture(7100, "Court", goal, 0, false, false);
    let g = &mut sc.rt.as_mut().unwrap().game;
    let cell = state.npcs[&actor].cell_id;
    let space = Space::Interior(cell);
    let pkg = state.npcs[&actor].authoritative_package_id.unwrap();
    let marker = state.npcs[&actor].package_target_ref.unwrap();
    derive_npc_package_state(g, &mut state);
    let point =
        |n: &OblivionNpcAiState, p: &mut PhysState| supported_travel_point(n, p, space, &[]);
    assert!(point(&state.npcs[&actor], &mut phys).is_some());
    let mut n = state.npcs[&actor].clone();
    n.pos[0] += 7.;
    let boundary = fnv_nav::SubSpaceVolume::from_placement(
        911,
        space,
        [503., 100., 1.],
        [1., 100., 100.],
        [0.; 3],
        1.,
    );
    assert!(supported_travel_point(&n, &mut phys, space, &[boundary]).is_none());
    n.pos[2] = -3.;
    assert!(point(&n, &mut phys).is_none());
    n.pos[2] = 60.;
    assert!(point(&n, &mut phys).is_none());
    let active = Some(OblivionPackageType::Travel);
    state.npcs.get_mut(&actor).unwrap().tentative_arrival = Some((active, false));
    assert!(phys
        .world
        .add_static_box(999, [500., 100., 5.], [60., 60., 0.05]));
    phys.world.update_queries();
    finalize_package_completions(&mut state, Some(&mut phys), space);
    assert!(state.pending_completed_packages.is_empty());
    phys.world.remove_ref(999);
    phys.world.update_queries();
    g.world.get(marker).unwrap().pos[0] += 128.;
    derive_npc_package_state(g, &mut state);
    assert!(point(&state.npcs[&actor], &mut phys).is_none());
    g.world.get(marker).unwrap().pos = goal;
    g.set_actor_place(actor, Some(FormId(cell)), [508.01, 100., 0.], 0.)
        .unwrap();
    let short = cold(g);
    let mut not_yet = state.clone();
    not_yet.npcs.get_mut(&actor).unwrap().pos = short.world.peek(actor).unwrap().pos;
    derive_npc_package_state(&short, &mut not_yet);
    assert!(point(&not_yet.npcs[&actor], &mut phys).is_none());
    assert!(!short.extra[&actor].package_goal_met);
    g.set_actor_place(actor, Some(FormId(cell)), state.npcs[&actor].pos, 0.)
        .unwrap();
    let mut restored = cold(g);
    derive_npc_package_state(&restored, &mut state);
    tick(&mut state, &mut phys, None);
    let out = consume_pending_ai_outputs(&mut state);
    assert_eq!(out.completed_packages, [(actor, pkg)]);
    commit_tes4_package_activations_typed(
        &mut restored,
        &mut state,
        out.package_activations,
        out.completed_packages,
    );
    let after = cold(&restored);
    let e = &after.extra[&actor];
    assert!(e.package_goal_met);
    let mut fresh = walking(actor, FormId(cell), [500., 100., 0.], pkg, marker, goal);
    sync_reported_goal_met(
        fresh.npcs.get_mut(&actor).unwrap(),
        e.current_package,
        e.package_goal_met,
    );
    derive_npc_package_state(&after, &mut fresh);
    tick(&mut fresh, &mut phys, None);
    assert!(fresh.pending_completed_packages.is_empty());
}
