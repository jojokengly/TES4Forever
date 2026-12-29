use super::*;
use fnv_game::oblivion_systems::OblivionPackageType as P;
use nvf_play::script::ScriptState;

#[test]
fn t138b_passive_passenger_override_release_and_reload() {
    let table = fnv_script::FunctionTable::load(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../schemas/script/functions.json"),
    )
    .unwrap();
    for (b, tag, patch) in [(0x7210u32, "Ronda", false), (0x8310, "Reise", true)] {
        let id = |i: u32| FormId(b + i);
        let pkg = id(5);
        let cell = id(3);
        let leader = id(1);
        let target = id(if patch { 9 } else { 2 });
        let other = id(if patch { 2 } else { 9 });
        let counter = id(8);
        let env = SynthCompileEnv(vec![
            ("Vueltas".into(), counter.0, *b"GLOB"),
            (tag.into(), pkg.0, *b"PACK"),
        ]);
        let sc = scpt_rec(
            b + 7,
            "Ruta",
            &format!("scn Ruta\nBegin OnPackageDone {tag}\nset Vueltas to Vueltas + 1\nEnd\n"),
            &table,
            &env,
        );
        let escort = |m: u32, t: u32| {
            tes4_rec(
                b"PACK",
                pkg.0,
                &[
                    sub(b"EDID", &cstr(tag)),
                    sub(b"PKDT", &[4, 0, 0, 0, 2, 0, 0, 0]),
                    sub(
                        b"PLDT",
                        &[
                            [0; 4],
                            (b + m).to_le_bytes(),
                            (if m == 11 { 20u32 } else { 0 }).to_le_bytes(),
                        ]
                        .concat(),
                    ),
                    sub(b"PTDT", &[[0; 4], (b + t).to_le_bytes(), [0; 4]].concat()),
                ]
                .concat(),
            )
        };
        let refs = [
            refr_rec(b"ACHR", leader.0, "Guia", b, [0.; 3]),
            refr_rec(b"ACHR", b + 2, "Pasajero", b + 10, [-270., 0., 0.]),
            refr_rec(b"ACHR", b + 9, "Gast", b + 10, [-270., 0., 0.]),
            refr_rec(b"REFR", b + 4, "Punto", b + 6, [540., 0., 0.]),
            refr_rec(b"REFR", b + 11, "Ziel", b + 6, [770., 0., 0.]),
        ]
        .concat();
        let mut plugins = vec![tes4_plugin(
            "Viaje.esm",
            &[
                (b"GLOB", glob_rec(counter.0, "Vueltas")),
                (b"SCPT", sc),
                (b"PACK", escort(4, 2)),
                (
                    b"STAT",
                    tes4_rec(b"STAT", b + 6, &sub(b"EDID", &cstr("Anker"))),
                ),
                (
                    b"NPC_",
                    [
                        tes4_rec(
                            b"NPC_",
                            b,
                            &[
                                sub(b"FULL", &cstr(tag)),
                                sub(b"SCRI", &(b + 7).to_le_bytes()),
                            ]
                            .concat(),
                        ),
                        tes4_rec(b"NPC_", b + 10, &sub(b"FULL", &cstr("Gast"))),
                    ]
                    .concat(),
                ),
                (
                    b"CELL",
                    [
                        tes4_rec(b"CELL", cell.0, &sub(b"DATA", &[1])),
                        tes4_grup(
                            cell.0.to_le_bytes(),
                            6,
                            &tes4_grup(cell.0.to_le_bytes(), 8, &refs),
                        ),
                    ]
                    .concat(),
                ),
            ],
        )];
        if patch {
            let mut h = tes4_header()[20..].to_vec();
            h.extend(sub(b"MAST", &cstr("Viaje.esm")));
            h.extend(sub(b"DATA", &[0; 8]));
            plugins.push(
                fnv_esm::Plugin::parse(
                    &[
                        tes4_rec(b"TES4", 0, &h),
                        tes4_grup(*b"PACK", 0, &escort(11, 9)),
                    ]
                    .concat(),
                    "Cambio.esp".into(),
                )
                .unwrap(),
            );
        }
        let mut script = ScriptState::over_plugins(&plugins);
        let game = &mut script.rt.as_mut().unwrap().game;
        game.cfg.package_interval = Some(1.);
        game.extra.entry(leader).or_default().script_package = Some(pkg);
        assert_eq!(game.evaluate_package(leader), Some(pkg));
        let def = game.package_def(&pkg).unwrap();
        let fnv_game::package::LocationKind::NearReference(Some(marker)) =
            def.location.unwrap().kind
        else {
            panic!()
        };
        let goal = game.world.placed.get(marker).unwrap().pos;
        assert_eq!(goal[0], if patch { 770. } else { 540. });
        assert_eq!(game.package_target(leader, def), Some(target));
        let mut state = OblivionAiSystemState::default();
        let space = fnv_nav::Space::Interior(cell.0);
        for actor in [leader, target, other] {
            state.npcs.insert(
                actor,
                OblivionNpcAiState {
                    form_id: actor,
                    cell_id: cell.0,
                    space: Some(space),
                    pos: game.world.placed.get(actor).unwrap().pos,
                    move_speed: 100.,
                    ..default()
                },
            );
        }
        state.npcs.get_mut(&other).unwrap().pos[1] = 360.;
        apply_authoritative_game_sync(
            state.npcs.get_mut(&leader).unwrap(),
            Some(pkg),
            Some(P::Escort),
            Some(target),
            Some(cell.0),
            Some(goal),
            None,
        );
        for reason in 0..4 {
            let t = state.npcs.get_mut(&target).unwrap();
            t.pos = [-80., 0., 0.];
            t.is_dead = reason == 0;
            if reason == 1 {
                state.combatants.insert(target);
            }
            game.world.set_enabled(target, reason != 2).unwrap();
            if reason == 3 {
                t.space = Some(fnv_nav::Space::Interior(b + 20));
                t.cell_id = b + 20;
            }
            derive_npc_package_state(game, &mut state);
            step_scripted_ai(&mut state, 0.05, |_| (false, false));
            assert!(state.pending_completed_packages.is_empty());
            assert_eq!(state.npcs[&leader].pos, [0.; 3], "reason {reason}");
            assert!(state.npcs[&target].guided_by.is_none());
            state.combatants.clear();
        }
        let t = state.npcs.get_mut(&target).unwrap();
        t.space = Some(space);
        t.cell_id = cell.0;
        t.pos = [-270., 0., 0.];
        for _ in 0..400 {
            derive_npc_package_state(game, &mut state);
            step_scripted_ai(&mut state, 0.05, |_| (false, false));
            let done = std::mem::take(&mut state.pending_completed_packages);
            if !done.is_empty() {
                assert_eq!(done, [(leader, pkg)]);
                let radius = if patch { 20. } else { 8. };
                assert_eq!(state.npcs[&leader].escort_limits.unwrap().1, radius);
                assert!((state.npcs[&leader].pos[0] - goal[0]).abs() <= radius);
                commit_tes4_package_activations_and_completions(game, &mut state, vec![], done);
                break;
            }
        }
        assert!(state.npcs[&target].pos[0] > goal[0] - 250.);
        assert_eq!(state.npcs[&other].pos[0], -270.);
        assert_eq!(game.world.global(counter).unwrap(), 1.);
        let snap = fnv_game::snapshot_serde::snapshot_from_slice(
            &fnv_game::snapshot_serde::snapshot_to_vec(&game.snapshot()).unwrap(),
        )
        .unwrap();
        let world =
            fnv_sim::World::restore(game.world.forms, game.world.placed, &snap.sim).unwrap();
        *game = fnv_game::Game::restore(game.data, world, game.cfg, &snap).unwrap();
        derive_npc_package_state(game, &mut state);
        assert!(state.npcs[&target].guided_by.is_none());
        commit_tes4_package_activations_and_completions(
            game,
            &mut state,
            vec![],
            vec![(leader, pkg)],
        );
        assert_eq!(game.world.global(counter).unwrap(), 1.);
        let empty = ScriptState::over_plugins(&[]);
        derive_npc_package_state(&empty.rt.as_ref().unwrap().game, &mut state);
        assert!(state.npcs[&target].guided_by.is_none());
    }
}

#[test]
fn t138b_each_escort_participant_must_reach_an_authorized_door() {
    let mut phys = make_phys();
    let mut ai = OblivionAiSystemState::default();
    let (a, b) = (FormId(4801), FormId(4802));
    let cell = 503;
    let space = fnv_nav::Space::Interior(cell);
    phys.reset(nvf_play::phys::cells::Space::Interior(cell));
    phys.world
        .add_static_box(4900, [0., 0., -10.], [500., 500., 10.]);
    phys.world.update_queries();
    let gate = AccessiblePortal {
        door_ref: FormId(4901),
        dest_cell: 504,
        from_pos: [0., 0., 1.],
        to_pos: [160., 100., 20.],
        pivot_approach: false,
        landing_loaded: false,
    };
    let approved = [gate];
    ai.npcs.insert(
        a,
        OblivionNpcAiState {
            form_id: a,
            cell_id: cell,
            space: Some(space),
            pos: [-30., 0., 1.],
            authoritative_package_id: Some(FormId(6400)),
            current_package: Some(P::Escort),
            escort_target: Some(b),
            escort_limits: Some((200., 48.)),
            package_target_cell: Some(gate.dest_cell),
            package_target_pos: Some(gate.to_pos),
            cross_cell_door_ref: Some(gate.door_ref),
            cross_cell_dest: Some((gate.dest_cell, gate.to_pos)),
            cross_cell_door_pos: Some(gate.from_pos),
            ..default()
        },
    );
    ai.npcs.insert(
        b,
        OblivionNpcAiState {
            form_id: b,
            cell_id: cell,
            space: Some(space),
            pos: [30., 0., 1.],
            current_package: Some(P::Wander),
            guided_by: Some((a, 200.)),
            ..default()
        },
    );
    for allowed in [false, true] {
        step_scripted_ai_with_world_nav(
            &mut ai,
            0.03,
            |_| (false, false),
            OblivionNavMode::Hybrid,
            space,
            None,
            Some(&mut phys),
            None,
            |_| &[],
            |_| &[],
            |id| if id == a || allowed { &approved } else { &[] },
        );
        assert_eq!(
            ai.pending_door_transitions.len(),
            if allowed { 2 } else { 0 }
        );
        assert_eq!(
            ai.pending_door_transition_refs.len(),
            if allowed { 2 } else { 0 }
        );
        assert!(ai.pending_completed_packages.is_empty());
        assert_eq!(ai.npcs[&b].cell_id, cell);
    }
}

#[test]
fn t138b_winning_water_and_door_authority() {
    use fnv_nav::{
        graph::{DoorEdge, DoorLock},
        pathgrid::PathGrids,
        NavGraph, PathParams, Place, Space,
    };
    let schema = fnv_esm::Schema::load_dir(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/oblivion"),
    )
    .unwrap();
    let cell = 0x4152;
    let room = |height: f32| {
        tes4_rec(
            b"CELL",
            cell,
            &[
                sub(b"EDID", b"Bahia\0"),
                sub(b"DATA", &[3]),
                sub(b"XCLW", &height.to_le_bytes()),
            ]
            .concat(),
        )
    };
    let space = Space::Interior(cell);
    let start = Place {
        space,
        pos: [0., 0., -150.],
    };
    let goal = Place {
        space,
        pos: [440., 0., -270.],
    };
    let mut grid = PathGrids::default();
    let door = cell + 1;
    grid.connect(
        goal,
        Place {
            space: Space::Interior(cell + 3),
            pos: [0.; 3],
        },
        DoorEdge {
            door,
            to_door: cell + 2,
            arrival: [0.; 3],
            arrival_heading: 0.,
            to: 0,
            door_at: Some(goal.pos),
        },
    );
    let mut nav = NavGraph::default();
    for patch in [false, true] {
        let mut plugins = vec![tes4_plugin("Mar.esm", &[(b"CELL", room(0.))])];
        if patch {
            let mut h = tes4_header()[20..].to_vec();
            h.extend(sub(b"MAST", b"Mar.esm\0"));
            h.extend(sub(b"DATA", &[0; 8]));
            plugins.push(
                fnv_esm::Plugin::parse(
                    &[
                        tes4_rec(b"TES4", 0, &h),
                        tes4_grup(*b"CELL", 0, &room(-510.)),
                    ]
                    .concat(),
                    "Marea.esp".into(),
                )
                .unwrap(),
            );
        }
        let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
        let index = fnv_world::WorldIndex::build(&lo, &schema);
        let surface = index.cells[&cell].water_surface(None);
        assert_eq!(surface, Some(if patch { -510. } else { 0. }));
        let mut phys = make_phys();
        phys.reset(nvf_play::phys::cells::Space::Interior(cell));
        phys.player = Some(phys.world.add_character(0, default(), start.pos));
        phys.world.set_water(fnv_phys::WaterArea::Interior, surface);
        phys.world.update_queries();
        let mut go = |nav: &NavGraph| {
            crate::pilot::route_for_mode(
                OblivionNavMode::Hybrid,
                &grid,
                start,
                goal,
                &PathParams::default(),
                nav,
                &mut phys,
                None,
                &[],
            )
        };
        if patch {
            // A registered XTEL creates a virtual anchor even without a
            // pathgrid. Check water admission separately from a truly
            // off-grid dry goal (no door, surface or graph anchor).
            assert!(!crate::navmesh::bridge::submerged(&phys, start, goal));
            let empty = PathGrids::default();
            assert!(matches!(
                crate::pilot::route_for_mode(
                    OblivionNavMode::Hybrid,
                    &empty,
                    start,
                    goal,
                    &PathParams::default(),
                    &nav,
                    &mut phys,
                    None,
                    &[]
                ),
                Err(crate::pilot::RouteFailure::Native(fnv_nav::PathError::NoTriangle { .. }))
            ));
        } else {
            assert!(go(&nav).is_ok());
            nav.disabled_doors.insert(door);
            assert!(go(&nav).is_err());
            nav.disabled_doors.clear();
            nav.door_locks.insert(
                door,
                DoorLock {
                    level: 50,
                    key: None,
                },
            );
            assert!(go(&nav).is_err());
            nav.door_locks.clear();
        }
    }
}

#[test]
fn t140_guided_passenger_stairway_meeting_door_arrival_and_unauthorized_control() {
    let make_stair_phys = |cell: u32| {
        let mut phys = make_phys();
        phys.reset(nvf_play::phys::cells::Space::Interior(cell));
        // Bottom landing at z=1, Step 1 at z=21 (x >= 14), Step 2 at z=41 (x >= 28).
        // Each riser is 20u (<= 34u default stair lift), while Step 2 at x=30 sits 30u
        // horizontally and 40u vertically (> 34u lift, < 128u ordinary arrival) from
        // the bottom-landing doorway at [0, 0, 1].
        phys.world
            .add_static_box(5900, [0., 0., -9.], [300., 200., 10.]);
        phys.world
            .add_static_box(5901, [114., 0., 11.], [100., 120., 10.]);
        phys.world
            .add_static_box(5902, [128., 0., 31.], [100., 120., 10.]);
        phys.world.update_queries();
        phys
    };

    let (leader, passenger) = (FormId(5801), FormId(5802));
    let cell = 580;
    let space = fnv_nav::Space::Interior(cell);
    let gate = AccessiblePortal {
        door_ref: FormId(5905),
        dest_cell: 581,
        from_pos: [0., 0., 1.],
        to_pos: [160., 100., 20.],
        pivot_approach: false,
        landing_loaded: false,
    };
    let approved = [gate];

    // 1. Direct stand_reached counterexample (x=30, z=41 -> horiz=30 <= 48, dz=40 > 34)
    //    AND 2. Multi-waypoint approach (x=80, z=41 passing through x=30, z=41)
    //    AND 3. Negative control (door unauthorized for passenger).
    for (start_x, preseed_route, allowed) in [
        (30., false, true),
        (80., true, true),
        (30., false, false),
    ] {
        let mut phys = make_stair_phys(cell);
        let mut ai = OblivionAiSystemState::default();
        ai.npcs.insert(
            leader,
            OblivionNpcAiState {
                form_id: leader,
                cell_id: cell,
                space: Some(space),
                pos: [-30., 0., 1.],
                move_speed: 100.,
                authoritative_package_id: Some(FormId(6500)),
                current_package: Some(P::Escort),
                escort_target: Some(passenger),
                escort_limits: Some((200., 48.)),
                package_target_cell: Some(gate.dest_cell),
                package_target_pos: Some(gate.to_pos),
                cross_cell_door_ref: Some(gate.door_ref),
                cross_cell_dest: Some((gate.dest_cell, gate.to_pos)),
                cross_cell_door_pos: Some(gate.from_pos),
                ..default()
            },
        );
        let mut pax = OblivionNpcAiState {
            form_id: passenger,
            cell_id: cell,
            space: Some(space),
            pos: [start_x, 0., 41.],
            move_speed: 100.,
            current_package: Some(P::Wander),
            guided_by: Some((leader, 200.)),
            ..default()
        };
        if preseed_route {
            pax.path_waypoints = vec![[30., 0., 41.], gate.from_pos];
            pax.waypoint_idx = 0;
        }
        ai.npcs.insert(passenger, pax);

        let mut crossed = false;
        for _ in 0..80 {
            step_scripted_ai_with_world_nav(
                &mut ai,
                0.05,
                |_| (false, false),
                OblivionNavMode::Hybrid,
                space,
                None,
                Some(&mut phys),
                None,
                |_| &[],
                |_| &[],
                |id| if id == leader || allowed { &approved } else { &[] },
            );
            if !ai.pending_door_transitions.is_empty() {
                crossed = true;
                break;
            }
        }

        if allowed {
            assert!(
                crossed,
                "guided passenger starting at x={start_x} (preseed={preseed_route}) stalled on stairway meeting door at {:?}",
                ai.npcs[&passenger].pos
            );
            assert_eq!(ai.pending_door_transitions.len(), 2);
            assert_eq!(ai.pending_door_transition_refs.len(), 2);
            assert!(
                (ai.npcs[&passenger].pos[2] - gate.from_pos[2]).abs() <= 34.0,
                "passenger crossed without converging inside stair-lift Z tolerance: {:?}",
                ai.npcs[&passenger].pos
            );
        } else {
            assert!(
                !crossed,
                "unauthorized meeting door must never admit crossing"
            );
            assert!(ai.pending_door_transitions.is_empty());
            assert!(ai.pending_door_transition_refs.is_empty());
            assert!(
                (ai.npcs[&passenger].pos[2] - gate.from_pos[2]).abs() <= 34.0,
                "passenger still converged to door before authorization refusal: {:?}",
                ai.npcs[&passenger].pos
            );
        }
        assert!(ai.pending_completed_packages.is_empty());
    }

    // 4. Ordinary non-meeting-door guide following keeps existing vertical arrival tolerance
    //    (leader has no cross_cell_door_pos -> passenger at horiz=50 <= 70 (leash/2), dz=40 > 34
    //    stays settled outside capsule separation without planning a stair-approach route).
    let mut phys = make_stair_phys(cell);
    let mut ai = OblivionAiSystemState::default();
    ai.npcs.insert(
        leader,
        OblivionNpcAiState {
            form_id: leader,
            cell_id: cell,
            space: Some(space),
            pos: [0., 0., 1.],
            move_speed: 100.,
            authoritative_package_id: Some(FormId(6501)),
            current_package: Some(P::Escort),
            escort_target: Some(passenger),
            escort_limits: Some((140., 48.)),
            ..default()
        },
    );
    let initial_pax = [50., 0., 41.];
    ai.npcs.insert(
        passenger,
        OblivionNpcAiState {
            form_id: passenger,
            cell_id: cell,
            space: Some(space),
            pos: initial_pax,
            move_speed: 100.,
            current_package: Some(P::Wander),
            guided_by: Some((leader, 140.)),
            ..default()
        },
    );
    step_scripted_ai_with_world_nav(
        &mut ai,
        0.05,
        |_| (false, false),
        OblivionNavMode::Hybrid,
        space,
        None,
        Some(&mut phys),
        None,
        |_| &[],
        |_| &[],
        |_| &[],
    );
    assert_eq!(ai.npcs[&passenger].pos, initial_pax);
    assert!(ai.npcs[&passenger].path_waypoints.is_empty());
}
