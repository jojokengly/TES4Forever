//! Comprehensive parametric 3-mode pathfinding regression suite (`B86` / `T317`).
//!
//! Verifies all three Oblivion navigation modes (`ClassicPgrd`, `Hybrid`, `RuntimeNavMesh`)
//! plus Pilot terrain/stair safety and shared multi-cell `Space::World` semantics using
//! purely synthetic, generic data-driven fixtures (zero game-content identities).

use crate::ai::{
    apply_accepted_push, apply_authoritative_game_sync, actor_can_attempt_closed_local_door,
    collect_actor_closed_accessible_local_doors, collect_actor_nav_local_doors_with_refusals,
    consume_pending_ai_outputs, dispatch_local_doors, dispatch_local_doors_with_state,
    notify_door_state_changed, plan_npc_route_with_mode, step_oblivion_ai_state,
    step_scripted_ai_with_nav_and_doors, step_scripted_ai_with_world_nav,
    sync_external_pose_in_space, sync_linked_pathpoints_with_world_grids,
    update_escort_cross_door_in_space, OblivionAiSystemState, OblivionNpcAiState,
    LOCAL_DOOR_WAIT_TIMEOUT_SECS,
};
use crate::locomotion::{ground_feet, nudge_pushed_oblivion_npc, step_npc_swept};
use crate::nav::OblivionNavMode;
use crate::navmesh::OblivionRuntimeNavCache;
use crate::pilot::{constrain_intent, route_for_mode, safe_walk, steer_pilot_walk_with_context};
use crate::steering::AvoidState;
use fnv_game::oblivion_systems::OblivionPackageType;
use fnv_nav::pathgrid::PathGrids;
use fnv_nav::{DoorPortalVolume, NavGraph, PathParams, Place, Space};
use fnv_phys::{PhysParams, PhysWorld};
use fnv_sim::FormId;
use fnv_world::pathgrid::{InterCellConnection, PathGrid, PathGridPoint};
use nvf_play::phys::PhysState;
use nvf_play::player::MoveIntent;
use std::collections::BTreeMap;

const ALL_MODES: [OblivionNavMode; 3] = [
    OblivionNavMode::ClassicPgrd,
    OblivionNavMode::Hybrid,
    OblivionNavMode::RuntimeNavMesh,
];

fn fresh_phys() -> PhysState {
    let mut phys = PhysState::default();
    phys.world = nvf_play::phys::deferred::DeferredWorld::new(PhysWorld::new(PhysParams::default()));
    phys
}

fn fresh_pilot_phys() -> PhysState {
    let mut phys = fresh_phys();
    phys.player = Some(phys.world.add_character(0, Default::default(), [0.0, 0.0, 3.0]));
    phys
}

fn make_grid(cell: u32, pts: &[[f32; 3]], edges: &[(u16, u16)]) -> PathGrid {
    let mut adj = vec![Vec::new(); pts.len()];
    for &(a, b) in edges {
        adj[usize::from(a)].push(b);
        adj[usize::from(b)].push(a);
    }
    PathGrid {
        form_id: cell.wrapping_add(1),
        cell,
        points: pts
            .iter()
            .enumerate()
            .map(|(i, &pos)| PathGridPoint {
                pos,
                connection_count: adj[i].len() as u8,
                auto_generated: false,
                enabled: true,
            })
            .collect(),
        adjacency: adj,
        inter_cell: Vec::new(),
        ref_links: Vec::new(),
    }
}

fn sub(sig: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(6 + data.len());
    out.extend_from_slice(sig);
    out.extend_from_slice(&(data.len() as u16).to_le_bytes());
    out.extend_from_slice(data);
    out
}

fn rec(sig: &[u8; 4], id: u32, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(sig);
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&id.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(body);
    out
}

fn grup_top(label: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"GRUP");
    out.extend_from_slice(&((20 + body.len()) as u32).to_le_bytes());
    out.extend_from_slice(label);
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(body);
    out
}

fn grup_child(parent: u32, kind: u32, body: &[u8]) -> Vec<u8> {
    let mut out = grup_top(&parent.to_le_bytes(), body);
    out[12..16].copy_from_slice(&kind.to_le_bytes());
    out
}

fn tes4_header() -> Vec<u8> {
    let mut hedr = Vec::new();
    hedr.extend_from_slice(&1.0f32.to_le_bytes());
    hedr.extend_from_slice(&1u32.to_le_bytes());
    hedr.extend_from_slice(&0x0000_0800u32.to_le_bytes());
    let body = sub(b"HEDR", &hedr);
    let mut out = Vec::new();
    out.extend_from_slice(b"TES4");
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&1u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&body);
    out
}

/// 1. Multi-storey ~42 deg stairs across ALL THREE modes.
#[test]
fn all_three_modes_climb_42_deg_stairs_and_reach_balcony() {
    let cell = 0x7001_0001;
    let space = Space::Interior(cell);

    for mode in ALL_MODES {
        let mut phys = fresh_phys();
        // Ground floor x in [-40, 220], y in [-120, 120], z = 0
        assert!(phys.world.add_static_box(1, [90.0, 0.0, -8.0], [130.0, 120.0, 8.0]));
        // Six 41.6 deg stair steps: 24u rise, 27u run -> total +144u rise across x=120..282
        for step in 0..6 {
            let top_z = (step + 1) as f32 * 24.0;
            let cx = 120.0 + step as f32 * 27.0 + 13.5;
            assert!(phys.world.add_static_box(
                10 + step as u32,
                [cx, 0.0, top_z * 0.5],
                [14.5, 90.0, top_z * 0.5],
            ));
        }
        // Upper balcony x in [282, 460], z = 144
        assert!(phys.world.add_static_box(2, [371.0, 0.0, 136.0], [90.0, 120.0, 8.0]));
        phys.world.update_queries();

        let grid = make_grid(
            cell,
            &[
                [40.0, 0.0, 0.0],
                [115.0, 0.0, 0.0],
                [174.0, 0.0, 48.0],
                [228.0, 0.0, 96.0],
                [282.0, 0.0, 144.0],
                [380.0, 0.0, 144.0],
            ],
            &[(0, 1), (1, 2), (2, 3), (3, 4), (4, 5)],
        );

        let mut state = OblivionAiSystemState::default();
        state.pathgrids.insert(cell, grid);
        let actor = FormId(0x7001_0010);
        let mut npc = OblivionNpcAiState {
            form_id: actor,
            cell_id: cell,
            space: Some(space),
            pos: [40.0, 0.0, 0.0],
            move_speed: 150.0,
            ..Default::default()
        };
        apply_authoritative_game_sync(
            &mut npc,
            Some(FormId(0x7001_0020)),
            Some(OblivionPackageType::Travel),
            None,
            Some(cell),
            Some([380.0, 0.0, 144.0]),
            None,
        );
        state.npcs.insert(actor, npc);

        let mut cache = OblivionRuntimeNavCache::default();
        for _ in 0..80 {
            step_scripted_ai_with_nav_and_doors(
                &mut state,
                0.08,
                |_| (false, false),
                mode,
                space,
                Some(&mut phys),
                Some(&mut cache),
                |_| &[],
            );
            let p = state.npcs[&actor].pos;
            if (p[0] - 380.0).hypot(p[1]) <= 56.0 && p[2] >= 120.0 {
                break;
            }
        }
        let end = state.npcs[&actor].pos;
        assert!(
            end[0] >= 320.0 && end[2] >= 120.0,
            "{mode:?}: NPC failed to climb 42-deg stairs to balcony, ended at {end:?}"
        );
    }
}

/// 2. Cluttered shop counter bypass without oscillation across ALL THREE modes.
#[test]
fn all_three_modes_bypass_shop_counter_without_oscillation() {
    let cell = 0x7002_0001;
    let space = Space::Interior(cell);

    for mode in ALL_MODES {
        let mut phys = fresh_phys();
        assert!(phys.world.add_static_box(1, [240.0, 80.0, -8.0], [320.0, 260.0, 8.0]));
        // Wide 180u shop counter sitting directly across y in [-90, +90] at x = 220
        assert!(phys.world.add_static_box(2, [220.0, 0.0, 24.0], [20.0, 90.0, 24.0]));
        phys.world.update_queries();

        // PGRD has a blocked direct edge across the counter PLUS a clean aisle around y = +160.
        let grid = make_grid(
            cell,
            &[
                [60.0, 0.0, 0.0],
                [380.0, 0.0, 0.0],
                [60.0, 160.0, 0.0],
                [380.0, 160.0, 0.0],
            ],
            &[(0, 1), (0, 2), (2, 3), (3, 1)],
        );

        let mut state = OblivionAiSystemState::default();
        state.pathgrids.insert(cell, grid);
        let actor = FormId(0x7002_0010);
        let mut npc = OblivionNpcAiState {
            form_id: actor,
            cell_id: cell,
            space: Some(space),
            pos: [60.0, 0.0, 0.0],
            move_speed: 150.0,
            ..Default::default()
        };
        apply_authoritative_game_sync(
            &mut npc,
            Some(FormId(0x7002_0020)),
            Some(OblivionPackageType::Travel),
            None,
            Some(cell),
            Some([380.0, 0.0, 0.0]),
            None,
        );
        state.npcs.insert(actor, npc);

        let mut cache = OblivionRuntimeNavCache::default();
        let mut side_flips = 0usize;
        let mut last_side = 1.0_f32;
        for _ in 0..90 {
            step_scripted_ai_with_nav_and_doors(
                &mut state,
                0.08,
                |_| (false, false),
                mode,
                space,
                Some(&mut phys),
                Some(&mut cache),
                |_| &[],
            );
            let n = &state.npcs[&actor];
            if (n.nav_steer_side - last_side).abs() > 1.0 {
                side_flips += 1;
                last_side = n.nav_steer_side;
            }
            if (n.pos[0] - 380.0).hypot(n.pos[1]) <= 56.0 {
                break;
            }
        }
        let end = state.npcs[&actor].pos;
        assert!(
            (end[0] - 380.0).hypot(end[1]) <= 64.0,
            "{mode:?}: NPC failed to bypass shop counter, ended at {end:?}"
        );
        assert!(
            side_flips <= 2,
            "{mode:?}: oscillating steering side flips ({side_flips})"
        );
    }
}

/// 3. RuntimeNavMesh erosion: 72u doorway passable, 32u table gap eroded shut, 42u table NOT climbed.
#[test]
fn navmesh_72u_doorway_passable_32u_gap_eroded_42u_table_not_climbed() {
    let space = Space::Interior(0x7003_0001);
    let mut phys = fresh_phys();
    assert!(phys.world.add_static_box(1, [240.0, 160.0, -8.0], [320.0, 240.0, 8.0]));
    // Partition wall at x = 240 with TWO openings:
    // - Tight 32u gap at y in [64, 96] (MUST be eroded shut by 19u boundary capsule!)
    // - Wide 72u doorway at y in [224, 296] (MUST remain cleanly passable!)
    assert!(phys.world.add_static_box(2, [240.0, -18.0, 64.0], [10.0, 82.0, 64.0]));
    assert!(phys.world.add_static_box(3, [240.0, 160.0, 64.0], [10.0, 64.0, 64.0]));
    assert!(phys.world.add_static_box(4, [240.0, 348.0, 64.0], [10.0, 52.0, 64.0]));
    // 42u-tall solid table blocking the direct approach at (130, 80): MUST NOT be climbed!
    assert!(phys.world.add_static_box(5, [130.0, 80.0, 21.0], [28.0, 28.0, 21.0]));
    phys.world.update_queries();

    let mut cache = OblivionRuntimeNavCache::default();
    let path = cache
        .route_in_space_with_policy(
            space,
            [60.0, 80.0, 0.0],
            [360.0, 80.0, 0.0],
            &mut phys,
            &[],
            &[],
            24_000,
        )
        .expect("RuntimeNavMesh must route through 72u doorway while avoiding 32u gap & 42u table");

    let mut crossed_x240 = false;
    for seg in path.points.windows(2) {
        let (a, b) = (seg[0], seg[1]);
        assert!(
            a[2] < 32.0 && b[2] < 32.0,
            "path climbed 42u table! seg={a:?}->{b:?}"
        );
        if (a[0] <= 240.0 && b[0] >= 240.0) || (b[0] <= 240.0 && a[0] >= 240.0) {
            let t = ((240.0 - a[0]) / (b[0] - a[0]).max(1e-4)).clamp(0.0, 1.0);
            let y_at_240 = a[1] + (b[1] - a[1]) * t;
            assert!(
                (210.0..=310.0).contains(&y_at_240),
                "path squeezed through 32u gap instead of 72u doorway! y@240={y_at_240:.1}, pts={:?}",
                path.points
            );
            crossed_x240 = true;
        }
    }
    assert!(crossed_x240, "path must cross partition x=240 via 72u doorway");
}

/// 4. Local doors across ALL THREE modes: Actor-A (keyed) vs Actor-B (unkeyed) isolation on
///    shared door-neutral NavMesh cache, DoorWait preserves waypoints, persistent lock kept,
///    and script-refusing door respects OnActivate without bypassing.
#[test]
fn all_three_modes_door_wait_key_isolation_and_script_respect() {
    let cell = 0x0074_0007u32;
    let space = Space::Interior(cell);
    let door_base = 0x0074_0001u32;
    let key_base = 0x0074_0002u32;
    let npc_base = 0x0074_0003u32;
    let door_ref = 0x0074_0004u32;
    let actor_a = 0x0074_0005u32;
    let actor_b = 0x0074_0006u32;

    let mut bytes = tes4_header();
    bytes.extend(grup_top(b"DOOR", &rec(b"DOOR", door_base, &sub(b"EDID", b"GateBase\0"))));
    bytes.extend(grup_top(b"KEYM", &rec(b"KEYM", key_base, &sub(b"EDID", b"GateKey\0"))));
    bytes.extend(grup_top(b"NPC_", &rec(b"NPC_", npc_base, &sub(b"EDID", b"TestNpc\0"))));
    bytes.extend(grup_top(
        b"NPC_",
        &rec(b"NPC_", FormId::PLAYER_BASE.0, &sub(b"EDID", b"TestPlayer\0")),
    ));

    let mut placed = Vec::new();
    let mut door_body = sub(b"NAME", &door_base.to_le_bytes());
    let mut xloc = [0u8; 12];
    xloc[0] = 50;
    xloc[4..8].copy_from_slice(&key_base.to_le_bytes());
    door_body.extend(sub(b"XLOC", &xloc));
    let mut dpos = [0u8; 24];
    dpos[0..4].copy_from_slice(&160.0f32.to_le_bytes());
    door_body.extend(sub(b"DATA", &dpos));
    placed.extend(rec(b"REFR", door_ref, &door_body));
    for id in [actor_a, actor_b] {
        let mut abody = sub(b"NAME", &npc_base.to_le_bytes());
        abody.extend(sub(b"DATA", &[0u8; 24]));
        placed.extend(rec(b"ACHR", id, &abody));
    }
    let mut cell_rec = rec(b"CELL", cell, &sub(b"EDID", b"DoorTestCell\0"));
    cell_rec.extend(grup_child(cell, 6, &grup_child(cell, 8, &placed)));
    bytes.extend(grup_top(b"CELL", &cell_rec));

    let plugin = fnv_esm::Plugin::parse(&bytes, "DoorTest.esm".into()).unwrap();
    let mut script_state = nvf_play::script::ScriptState::over_plugins(&[plugin]);
    let game = &mut script_state.rt.as_mut().unwrap().game;
    game.world.add_item(FormId(actor_a), FormId(key_base), 1).unwrap();

    let doors_a = collect_actor_closed_accessible_local_doors(game, FormId(actor_a), [door_ref]);
    let doors_b = collect_actor_closed_accessible_local_doors(game, FormId(actor_b), [door_ref]);
    assert_eq!(doors_a, vec![door_ref]);
    assert!(doors_b.is_empty());

    // The same frame must never transfer a key or a script refusal between actors.
    let mut scene = fresh_phys();
    scene.ref_cell.insert(door_ref, nvf_play::phys::cells::PhysCell::Interior(cell));
    let frame = crate::ai::ActorDoorFrame::new(game, &mut scene, space);
    let empty = Default::default();
    assert_eq!(frame.local_doors(FormId(actor_a), &empty).0, doors_a);
    assert_eq!(frame.local_doors(FormId(actor_b), &empty).0, doors_b);
    let refused = std::collections::BTreeSet::from([FormId(door_ref)]);
    assert!(frame.local_doors(FormId(actor_a), &refused).0.is_empty());
    assert_eq!(frame.local_doors(FormId(actor_a), &empty).0, doors_a);

    // Shared door-neutral NavMesh cache isolates Actor A (keyed) vs Actor B (unkeyed)!
    let mut shared_cache = OblivionRuntimeNavCache::default();
    shared_cache.set_space_door_volumes(
        space,
        vec![DoorPortalVolume {
            door_ref,
            pos: [160.0, 0.0, 64.0],
            radius: 48.0,
            half_height: 72.0,
        }],
    );

    for mode in ALL_MODES {
        let mut phys = fresh_phys();
        assert!(phys.world.add_static_box(1, [160.0, 0.0, -8.0], [260.0, 160.0, 8.0]));
        // Solid walls framing the 80u doorway at x = 160, sealed by closed door_ref!
        assert!(phys.world.add_static_box(2, [160.0, -100.0, 64.0], [8.0, 60.0, 64.0]));
        assert!(phys.world.add_static_box(3, [160.0, 100.0, 64.0], [8.0, 60.0, 64.0]));
        assert!(phys.world.add_static_box(door_ref, [160.0, 0.0, 64.0], [8.0, 42.0, 64.0]));
        phys.world.update_queries();

        let grid = make_grid(cell, &[[60.0, 0.0, 0.0], [260.0, 0.0, 0.0]], &[(0, 1)]);

        // Actor B (unkeyed) cannot route through the sealed door on the shared cache!
        let (route_b, _) = plan_npc_route_with_mode(
            mode,
            Some(&grid),
            space,
            [60.0, 0.0, 0.0],
            [260.0, 0.0, 0.0],
            Some(&mut phys),
            Some(&mut shared_cache),
            &doors_b,
        );
        assert!(
            route_b.is_none(),
            "{mode:?}: unkeyed Actor B must not route through locked door (cache poisoning check)"
        );

        // Actor A (keyed) routes cleanly, enters DoorWait WITHOUT wiping waypoints, activates ONCE,
        // and walks cleanly through once the door collision turns non-solid!
        let mut state = OblivionAiSystemState::default();
        state.pathgrids.insert(cell, grid);
        let mut npc = OblivionNpcAiState {
            form_id: FormId(actor_a),
            cell_id: cell,
            space: Some(space),
            pos: [125.0, 0.0, 0.0],
            move_speed: 140.0,
            ..Default::default()
        };
        apply_authoritative_game_sync(
            &mut npc,
            Some(FormId(0x7004_0099)),
            Some(OblivionPackageType::Travel),
            None,
            Some(cell),
            Some([260.0, 0.0, 0.0]),
            None,
        );
        state.npcs.insert(FormId(actor_a), npc);

        step_scripted_ai_with_nav_and_doors(
            &mut state,
            0.15,
            |_| (false, false),
            mode,
            space,
            Some(&mut phys),
            Some(&mut shared_cache),
            |_| &doors_a,
        );
        let out1 = consume_pending_ai_outputs(&mut state);
        assert_eq!(
            out1.door_activations,
            vec![(FormId(actor_a), FormId(door_ref))],
            "{mode:?}: keyed Actor A must request door activation once"
        );
        assert!(
            !state.npcs[&FormId(actor_a)].path_waypoints.is_empty(),
            "{mode:?}: DoorWait must preserve path_waypoints while waiting for door swing"
        );
        assert!(
            state.npcs[&FormId(actor_a)].blocked_edges.is_empty(),
            "{mode:?}: DoorWait must not pollute blocked_edges while waiting"
        );

        // Hold one more tick while door is still solid: must NOT spam activation.
        step_scripted_ai_with_nav_and_doors(
            &mut state,
            0.2,
            |_| (false, false),
            mode,
            space,
            Some(&mut phys),
            Some(&mut shared_cache),
            |_| &doors_a,
        );
        let out2 = consume_pending_ai_outputs(&mut state);
        assert!(out2.door_activations.is_empty(), "{mode:?}: must not spam activation during DoorWait");

        // Door swings open (non-solid): Actor A immediately walks through!
        phys.world.set_ref_solid(door_ref, false, false);
        phys.world.update_queries();
        for _ in 0..20 {
            step_scripted_ai_with_nav_and_doors(
                &mut state,
                0.1,
                |_| (false, false),
                mode,
                space,
                Some(&mut phys),
                Some(&mut shared_cache),
                |_| &doors_a,
            );
        }
        assert!(
            state.npcs[&FormId(actor_a)].pos[0] >= 220.0,
            "{mode:?}: Actor A must walk cleanly through opened door, ended at {:?}",
            state.npcs[&FormId(actor_a)].pos
        );
    }

    // Dispatching keyed activation via `dispatch_local_doors` opens door while keeping lock intact!
    assert_eq!(
        dispatch_local_doors(game, [(FormId(actor_a), FormId(door_ref))]),
        1
    );
    assert!(game.world.peek(FormId(door_ref)).is_some_and(|s| s.open));
    assert!(
        game.world.lock_of(FormId(door_ref)).is_some_and(|l| l.locked),
        "NPC key passage must keep persistent lock locked for the player"
    );

    // Timeout test: if a door remains solid past `LOCAL_DOOR_WAIT_TIMEOUT_SECS`, DoorWait cleanly
    // expires and records blocked_edges rather than softlocking forever!
    let mut phys = fresh_phys();
    assert!(phys.world.add_static_box(1, [160.0, 0.0, -8.0], [260.0, 160.0, 8.0]));
    assert!(phys.world.add_static_box(door_ref, [160.0, 0.0, 64.0], [8.0, 80.0, 64.0]));
    phys.world.update_queries();
    let mut stuck_state = OblivionAiSystemState::default();
    stuck_state.npcs.insert(
        FormId(actor_a),
        OblivionNpcAiState {
            form_id: FormId(actor_a),
            cell_id: cell,
            space: Some(space),
            pos: [125.0, 0.0, 0.0],
            path_waypoints: vec![[260.0, 0.0, 0.0]],
            waiting_door: Some((FormId(door_ref), LOCAL_DOOR_WAIT_TIMEOUT_SECS - 0.05)),
            ..Default::default()
        },
    );
    step_scripted_ai_with_nav_and_doors(
        &mut stuck_state,
        0.1,
        |_| (false, false),
        OblivionNavMode::ClassicPgrd,
        space,
        Some(&mut phys),
        None,
        |_| &doors_a,
    );
    let n = &stuck_state.npcs[&FormId(actor_a)];
    assert!(n.waiting_door.is_none(), "DoorWait must expire cleanly on timeout");
    assert!(!n.blocked_edges.is_empty(), "timed-out door must record blocked_edges to replan");
}

/// 5. Dynamic clutter (apples/bowls) & TRIGGER volumes never trap or vertically snap NPCs.
#[test]
fn dynamic_clutter_and_trigger_volumes_never_trap_or_snap_npcs() {
    let mut phys = fresh_phys();
    assert!(phys.world.add_static_box(1, [150.0, 0.0, -8.0], [250.0, 120.0, 8.0]));
    // Dynamic clutter debris box right in the NPC's path at x = 100
    assert!(phys.world.spawn_debris_box([100.0, 0.0, 12.0], [16.0, 16.0, 12.0], [0.0; 3]).is_some());
    // Elevated TRIGGER box at z = 40 above the floor (must NEVER snap NPC feet up!)
    let trigger_pose = fnv_phys::RefPose {
        form_id: 901,
        position: [140.0, 0.0, 40.0],
        rotation: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
        scale: 1.0,
    };
    let trigger_obj = fnv_collide::CollisionObject {
        node: None,
        node_block: 0,
        node_transform: fnv_collide::Iso::IDENTITY,
        body_transform: fnv_collide::Iso::IDENTITY,
        motion: fnv_collide::Motion::Static,
        layer: fnv_phys::layers::TRIGGER,
        mass: 0.0,
        friction: 0.5,
        restitution: 0.0,
        shape: std::sync::Arc::new(fnv_collide::Shape::Box {
            half_extents: [30.0, 40.0, 8.0],
        }),
        shell: 0.0,
        material: None,
        wind: false,
    };
    phys.world.add_ref(&trigger_pose, &[trigger_obj]);
    phys.world.update_queries();

    let res = step_npc_swept(&mut phys, [40.0, 0.0, 0.0], [200.0, 0.0, 0.0], 22.0, 128.0, &[], &[]);
    assert!(!res.blocked, "dynamic clutter & TRIGGER must never block NPC: {res:?}");
    assert!(res.pos[0] >= 198.0, "NPC must walk straight past clutter & trigger: {res:?}");
    assert!(res.pos[2].abs() < 2.0, "NPC feet must stay at z=0, never snap onto TRIGGER: {res:?}");

    let g = ground_feet(&mut phys, [140.0, 0.0, 0.0], 48.0, 64.0, [1.0, 0.0], &[])
        .expect("floor beneath TRIGGER must still ground cleanly");
    assert!(g.point[2].abs() < 1.0, "ground_feet must ignore TRIGGER volume: {g:?}");
}

/// 6. Narrow-corridor follower yields to moving leader + standing NPC yields when player pushes.
#[test]
fn narrow_corridor_follower_yields_to_leader_and_standing_npc_pushes_aside() {
    let cell = 0x7006_0001;
    let space = Space::Interior(cell);
    let mut phys = fresh_phys();
    assert!(phys.world.add_static_box(1, [160.0, 0.0, -8.0], [260.0, 140.0, 8.0]));
    // Corridor walls at y = -90 and y = +90 (180u wide corridor)
    assert!(phys.world.add_static_box(2, [160.0, -100.0, 64.0], [260.0, 10.0, 64.0]));
    assert!(phys.world.add_static_box(3, [160.0, 100.0, 64.0], [260.0, 10.0, 64.0]));
    phys.world.update_queries();

    let leader = FormId(0x7006_0010);
    let follower = FormId(0x7006_0011);
    let mut state = OblivionAiSystemState::default();
    state.npcs.insert(
        leader,
        OblivionNpcAiState {
            form_id: leader,
            cell_id: cell,
            space: Some(space),
            pos: [100.0, 0.0, 0.0],
            move_speed: 140.0,
            has_authored_packages: true,
            authoritative_package_id: Some(FormId(0x0076_0020)),
            current_package: Some(OblivionPackageType::Travel),
            package_target_cell: Some(cell),
            package_target_pos: Some([280.0, 0.0, 0.0]),
            path_waypoints: vec![[280.0, 0.0, 0.0]],
            ..Default::default()
        },
    );
    state.npcs.insert(
        follower,
        OblivionNpcAiState {
            form_id: follower,
            cell_id: cell,
            space: Some(space),
            pos: [120.0, 0.0, 0.0],
            move_speed: 140.0,
            has_authored_packages: true,
            authoritative_package_id: Some(FormId(0x0076_0021)),
            current_package: Some(OblivionPackageType::Follow),
            escort_target: Some(leader),
            ..Default::default()
        },
    );

    for _ in 0..8 {
        step_scripted_ai_with_nav_and_doors(
            &mut state,
            0.1,
            |_| (false, false),
            OblivionNavMode::Hybrid,
            space,
            Some(&mut phys),
            None,
            |_| &[],
        );
    }
    assert!(
        state.npcs[&leader].pos[0] > 165.0,
        "leader must advance cleanly past yielding follower: {:?}",
        state.npcs[&leader].pos
    );
    assert!(
        state.npcs[&follower].pos[1].abs() > 8.0,
        "follower standing ahead of moving leader must yield laterally: {:?}",
        state.npcs[&follower].pos
    );

    // Standing NPC push-aside: moves cleanly inside corridor and never clips into wall at y = +90.
    let (pushed, moved) = nudge_pushed_oblivion_npc(Some(&mut phys), [100.0, 0.0, 0.0], [0.0, 32.0], 22.0, 128.0);
    assert!(moved >= 28.0 && pushed[1] >= 28.0, "standing NPC must yield smoothly: {pushed:?} moved={moved}");
    let (clamped, _) = nudge_pushed_oblivion_npc(Some(&mut phys), [100.0, 62.0, 0.0], [0.0, 40.0], 22.0, 128.0);
    assert!(clamped[1] < 72.0, "pushed standing NPC must never clip into solid wall: {clamped:?}");
}

/// 7. Multi-cell exterior seam crossing (`Space::World`): PGRI NPC routing, cross-seam hostility
///    (`B91`), NO route wipe on seam update, and NO false escort teleport on 4096u seam crossing!
#[test]
fn exterior_world_seam_crossing_pgri_routing_hostility_and_no_false_escort_teleport() {
    let world_space = Space::World(0x3C);
    let cell_a = 0x7007_0001u32;
    let cell_b = 0x7007_0002u32;

    let mut grid_a = make_grid(cell_a, &[[3900.0, 200.0, 0.0], [4090.0, 200.0, 0.0]], &[(0, 1)]);
    grid_a.inter_cell.push(InterCellConnection {
        point_index: 1,
        target_pos: [4102.0, 200.0, 0.0],
    });
    let mut grid_b = make_grid(cell_b, &[[4102.0, 200.0, 0.0], [4300.0, 200.0, 0.0]], &[(0, 1)]);
    grid_b.inter_cell.push(InterCellConnection {
        point_index: 0,
        target_pos: [4090.0, 200.0, 0.0],
    });
    let mut grid_map = BTreeMap::new();
    grid_map.insert(cell_a, grid_a.clone());
    grid_map.insert(cell_b, grid_b.clone());
    let world_grids = PathGrids::assemble(grid_map, |_| Some(world_space));

    // 7a. `sync_external_pose_in_space` preserves waypoints across a seamless exterior cell crossing.
    let mut seam_npc = OblivionNpcAiState {
        form_id: FormId(0x7007_0010),
        cell_id: cell_a,
        space: Some(world_space),
        pos: [4090.0, 200.0, 0.0],
        path_waypoints: vec![[4300.0, 200.0, 0.0]],
        ..Default::default()
    };
    assert!(
        !sync_external_pose_in_space(&mut seam_npc, Some(world_space), cell_b, [4102.0, 200.0, 0.0]),
        "seamless exterior cell crossing within same Space::World must not reset route"
    );
    assert_eq!(seam_npc.cell_id, cell_b);
    assert_eq!(seam_npc.path_waypoints, vec![[4300.0, 200.0, 0.0]]);

    // 7b. Escort cross-door emits ZERO teleports across exterior cell seams, and DOES emit on Interior!
    let mut escort = OblivionNpcAiState {
        form_id: FormId(0x7007_0011),
        cell_id: cell_a,
        space: Some(world_space),
        escort_target: Some(FormId::PLAYER_REF),
        last_escort_cell: Some(cell_a),
        last_escort_space: Some(world_space),
        ..Default::default()
    };
    assert_eq!(
        update_escort_cross_door_in_space(&mut escort, Some(world_space), cell_b),
        None,
        "exterior cell seam crossing must NOT fire false escort teleport"
    );
    assert_eq!(
        update_escort_cross_door_in_space(&mut escort, Some(Space::Interior(0x9999)), 0x9999),
        Some((cell_b, 0x9999)),
        "true space transition into interior MUST fire escort cross-door transition"
    );

    // 7c. Cross-seam exterior hostility + PGRI multi-cell NPC routing across x = 4096!
    let mut state = OblivionAiSystemState {
        player_cell_id: cell_a,
        player_space: Some(world_space),
        player_pos: [3960.0, 200.0, 0.0],
        ..Default::default()
    };
    state.pathgrids.insert(cell_a, grid_a);
    state.pathgrids.insert(cell_b, grid_b);

    let raider = FormId(0x7007_0020);
    state.npcs.insert(
        raider,
        OblivionNpcAiState {
            form_id: raider,
            cell_id: cell_b,
            space: Some(world_space),
            pos: [4260.0, 200.0, 0.0],
            aggression: 95,
            confidence: 100,
            move_speed: 150.0,
            ..Default::default()
        },
    );

    for _ in 0..16 {
        step_scripted_ai_with_world_nav(
            &mut state,
            0.1,
            |_| (false, false),
            OblivionNavMode::ClassicPgrd,
            world_space,
            Some(&world_grids),
            None,
            None,
            |_| &[],
            |_| &[],
            |_| &[],
        );
    }
    let r = &state.npcs[&raider];
    assert!(
        r.combat_target_player,
        "hostile exterior actor in adjacent cell B must acquire player in cell A across seam"
    );
    assert!(
        r.pos[0] < 4096.0,
        "hostile exterior actor must cross x=4096 seam via PGRI PathGrids into cell A, pos={:?}",
        r.pos
    );
}

/// 8. PGRD-less interior fallback across ALL THREE modes (plus solid-wall negative control).
#[test]
fn pgrd_less_interior_routes_cleanly_across_all_three_modes() {
    let cell = 0x7008_0001;
    let space = Space::Interior(cell);

    for mode in ALL_MODES {
        let mut phys = fresh_phys();
        assert!(phys.world.add_static_box(1, [160.0, 0.0, -8.0], [260.0, 160.0, 8.0]));
        phys.world.update_queries();

        let mut cache = OblivionRuntimeNavCache::default();
        let (open_route, _) = plan_npc_route_with_mode(
            mode,
            None,
            space,
            [40.0, 0.0, 0.0],
            [240.0, 0.0, 0.0],
            Some(&mut phys),
            Some(&mut cache),
            &[],
        );
        assert!(
            open_route.is_some(),
            "{mode:?}: PGRD-less open interior must still produce a valid route"
        );

        // Negative control: solid wall sealing the entire room width blocks all 3 modes!
        assert!(phys.world.add_static_box(2, [140.0, 0.0, 64.0], [8.0, 200.0, 64.0]));
        phys.world.update_queries();
        cache.invalidate_space(space);
        let (sealed_route, _) = plan_npc_route_with_mode(
            mode,
            None,
            space,
            [40.0, 0.0, 0.0],
            [240.0, 0.0, 0.0],
            Some(&mut phys),
            Some(&mut cache),
            &[],
        );
        assert!(
            sealed_route.is_none(),
            "{mode:?}: sealed wall in PGRD-less interior must block route"
        );
    }
}

/// 9. Pilot -22 deg hillside & vertical/beveled stairs (`P0-A`/`P0-C`), strict negative controls
///    (cliff / sheer drop / sealed wall), proactive Hybrid leg0 counter splice, and openable-door
///    exclusion in `steer_pilot_walk_with_context`.
#[test]
fn pilot_downhill_hillside_vertical_stairs_negative_controls_and_hybrid_splice() {
    // 9a. Continuous -22 deg downhill hillside (`P0-A`): must NOT freeze!
    let mut hill = fresh_pilot_phys();
    let slope_dz = -22.0_f32.to_radians().tan();
    let h_verts = [
        [-40.0, -100.0, 0.0],
        [240.0, -100.0, 280.0 * slope_dz],
        [240.0, 100.0, 280.0 * slope_dz],
        [-40.0, 100.0, 0.0],
    ];
    let h_tris = [[0, 1, 2], [0, 2, 3]];
    assert!(hill.world.add_static_trimesh(1, &h_verts, &h_tris));
    hill.world.update_queries();
    let start_z = 40.0 * slope_dz + 0.5;
    let end_z = 200.0 * slope_dz + 0.5;
    let mut hill_intent = MoveIntent { forward: 1.0, ..Default::default() };
    constrain_intent(&mut hill, [0.0, 0.0, start_z], std::f32::consts::FRAC_PI_2, &mut hill_intent);
    assert_eq!(hill_intent.forward, 1.0, "P0-A: -22 deg downhill hillside must preserve forward intent");
    assert!(
        safe_walk(&mut hill, [0.0, 0.0, start_z], [160.0, 0.0, end_z]),
        "P0-A: safe_walk down -22 deg hillside must pass"
    );

    // 9b. Vertical 90-deg stair risers (`P0-C`) + starting on a 68-deg bevel lip: must pass!
    let mut stairs = fresh_pilot_phys();
    let mut s_verts: Vec<[f32; 3]> = Vec::new();
    let mut s_tris: Vec<[u32; 3]> = Vec::new();
    let mut quad = |x0: f32, z0: f32, x1: f32, z1: f32| {
        let b = s_verts.len() as u32;
        s_verts.push([x0, -80.0, z0]);
        s_verts.push([x1, -80.0, z1]);
        s_verts.push([x1, 80.0, z1]);
        s_verts.push([x0, 80.0, z0]);
        s_tris.push([b, b + 1, b + 2]);
        s_tris.push([b, b + 2, b + 3]);
    };
    quad(-40.0, 0.0, 20.0, 0.0);
    quad(20.0, 0.0, 20.5, 14.0); // near-vertical 88-deg riser
    quad(20.5, 14.0, 56.0, 14.0);
    quad(56.0, 14.0, 56.5, 28.0);
    quad(56.5, 28.0, 120.0, 28.0);
    assert!(stairs.world.add_static_trimesh(2, &s_verts, &s_tris));
    stairs.world.update_queries();
    let mut stair_intent = MoveIntent { forward: 1.0, ..Default::default() };
    constrain_intent(&mut stairs, [12.0, 0.0, 0.5], std::f32::consts::FRAC_PI_2, &mut stair_intent);
    assert_eq!(stair_intent.forward, 1.0, "P0-C: near-vertical stair riser must not freeze pilot");
    assert!(safe_walk(&mut stairs, [10.0, 0.0, 0.5], [90.0, 0.0, 28.5]));

    // 9c. Proactive Pilot `Hybrid` leg0 counter splice + openable-door exclusion in `steer_pilot_walk_with_context`.
    let cell = 0x7009_0001u32;
    let space = Space::Interior(cell);
    let mut shop = fresh_pilot_phys();
    assert!(shop.world.add_static_box(1, [220.0, 80.0, -8.0], [320.0, 260.0, 8.0]));
    // Shop counter blocking the straight PGRD leg from [60, 0] to [360, 0], clear around y = +140
    assert!(shop.world.add_static_box(2, [200.0, 0.0, 24.0], [20.0, 80.0, 24.0]));
    shop.world.update_queries();

    let mut shop_grids = BTreeMap::new();
    shop_grids.insert(
        cell,
        make_grid(cell, &[[60.0, 0.0, 0.0], [360.0, 0.0, 0.0]], &[(0, 1)]),
    );
    let grid = PathGrids::assemble(shop_grids, |_| Some(space));
    let mut cache = OblivionRuntimeNavCache::default();
    let (path, src) = route_for_mode(
        OblivionNavMode::Hybrid,
        &grid,
        Place { space, pos: [60.0, 0.0, 0.0] },
        Place { space, pos: [360.0, 0.0, 0.0] },
        &PathParams::default(),
        &NavGraph::default(),
        &mut shop,
        Some(&mut cache),
        &[],
    )
    .expect("Hybrid Pilot must proactively splice detour around blocked PGRD counter leg");
    assert_eq!(src, "hybrid");
    assert!(
        path.legs[0].points.iter().any(|p| p[1].abs() > 75.0),
        "Hybrid leg0 must splice around counter instead of cutting through it: {:?}",
        path.legs[0].points
    );

    // Openable door directly ahead must NOT trigger whisker deflection when passed in `openable_doors`!
    let mut door_phys = fresh_pilot_phys();
    assert!(door_phys.world.add_static_box(1, [120.0, 0.0, -8.0], [220.0, 160.0, 8.0]));
    assert!(door_phys.world.add_static_box(888, [100.0, 0.0, 64.0], [6.0, 40.0, 64.0]));
    door_phys.world.update_queries();
    let mut avoid = AvoidState::default();
    let mut intent = MoveIntent::default();
    let mut heading = std::f32::consts::FRAC_PI_2;
    let deflected = steer_pilot_walk_with_context(
        OblivionNavMode::Hybrid,
        [50.0, 0.0, 0.0],
        [1.0, 0.0],
        [200.0, 0.0, 0.0],
        &mut door_phys,
        &[],
        &[888],
        &mut avoid,
        0.05,
        &None,
        1.0,
        &mut intent,
        &mut heading,
    );
    assert!(!deflected, "Pilot whiskers must never deflect away from an authorized openable door");
}

struct SynthDoorScriptEnv(Vec<(String, u32, [u8; 4])>);

impl fnv_script::compile::Env for SynthDoorScriptEnv {
    fn form(&self, name: &str) -> Option<fnv_script::compile::FormInfo> {
        self.0.iter().find_map(|(edid, fid, sig)| {
            edid.eq_ignore_ascii_case(name).then_some(fnv_script::compile::FormInfo {
                form: *fid,
                sig: *sig,
            })
        })
    }
    fn info(&self, _: u32) -> Option<fnv_script::compile::FormInfo> {
        None
    }
    fn editor_id(&self, _: u32) -> Option<String> {
        None
    }
    fn local_form(&self, _: u32) -> Option<u32> {
        None
    }
    fn script_vars(&self, _: u32) -> Option<Vec<fnv_script::VarDecl>> {
        None
    }
}

fn cstr(s: &str) -> Vec<u8> {
    let mut b = s.as_bytes().to_vec();
    b.push(0);
    b
}

fn synth_glob_rec(id: u32, edid: &str) -> Vec<u8> {
    let mut body = sub(b"EDID", &cstr(edid));
    body.extend(sub(b"FNAM", b"s"));
    body.extend(sub(b"FLTV", &0.0f32.to_le_bytes()));
    rec(b"GLOB", id, &body)
}

fn synth_scpt_rec(
    id: u32,
    edid: &str,
    source: &str,
    table: &fnv_script::FunctionTable,
    env: &SynthDoorScriptEnv,
) -> Vec<u8> {
    let compiled = fnv_script::compile::compile(source, table, env, None);
    assert!(
        compiled.errors().next().is_none(),
        "script {edid} compile errors: {:?}",
        compiled.diags
    );
    let mut schr = [0u8; 20];
    schr[4..8].copy_from_slice(&(compiled.refs.len() as u32).to_le_bytes());
    schr[8..12].copy_from_slice(&(compiled.bytes.len() as u32).to_le_bytes());
    schr[12..16].copy_from_slice(&(compiled.variables.len() as u32).to_le_bytes());
    let mut body = sub(b"EDID", &cstr(edid));
    body.extend(sub(b"SCHR", &schr));
    body.extend(sub(b"SCDA", &compiled.bytes));
    body.extend(sub(b"SCTX", source.as_bytes()));
    for r in &compiled.refs {
        match r {
            fnv_script::unit::RefSlot::Form(f) | fnv_script::unit::RefSlot::Unmapped(f) => {
                body.extend(sub(b"SCRO", &f.to_le_bytes()));
            }
            fnv_script::unit::RefSlot::Local(v) => {
                body.extend(sub(b"SCRV", &v.to_le_bytes()));
            }
        }
    }
    rec(b"SCPT", id, &body)
}

/// Cycle 2 F3: Real VM execution for first-contact scripted `OnActivate` doors (empty `door_gates`),
/// physical clearance enforcement while mid-swing, per-`(actor, door)` refusal isolation,
/// scripted-lock preservation, keyed passage, and verbatim winning `fAutoDoorActivateDistance` GMST.
#[test]
fn cycle2_f3_scripted_doors_run_vm_once_enforce_swing_clearance_per_actor_refusal_and_gmst_distance()
{
    let cell_id = 0x0012_0001u32;
    let glob_allow = 0x0012_0002u32;
    let glob_refuse = 0x0012_0003u32;
    let scpt_allow = 0x0012_0004u32;
    let scpt_refuse = 0x0012_0005u32;
    let door_allow_base = 0x0012_0010u32;
    let door_refuse_base = 0x0012_0011u32;
    let door_plain_base = 0x0012_0012u32;
    let key_base = 0x0012_0013u32;
    let npc_base = 0x0012_0014u32;

    let ref_allow_door = 0x0012_0100u32;
    let ref_refuse_door = 0x0012_0101u32;
    let ref_locked_scripted = 0x0012_0102u32;
    let ref_locked_plain = 0x0012_0103u32;
    let ref_other_door = 0x0012_0104u32;
    let actor_a = 0x0012_0200u32;
    let actor_b = 0x0012_0201u32;
    let filtered = 0x0012_0300;
    let unlocking = 0x0012_0301;


    let table = fnv_script::FunctionTable::oblivion_builtin().expect("oblivion builtin table");
    let env = SynthDoorScriptEnv(vec![
        ("TestAllowRuns".into(), glob_allow, *b"GLOB"),
        ("TestRefuseRuns".into(), glob_refuse, *b"GLOB"),
        ("Player".into(), FormId::PLAYER_REF.0, *b"ACHR"),
    ]);

    let scpt_a_bytes = synth_scpt_rec(
        scpt_allow,
        "SynthAllowDoorScript",
        "scn SynthAllowDoorScript\nBegin OnActivate\n  set TestAllowRuns to TestAllowRuns + 1\n  Activate\nEnd\n",
        &table,
        &env,
    );
    let scpt_r_bytes = synth_scpt_rec(
        scpt_refuse,
        "SynthRefuseDoorScript",
        "scn SynthRefuseDoorScript\nBegin OnActivate\n  set TestRefuseRuns to TestRefuseRuns + 1\nEnd\n",
        &table,
        &env,
    );

    let mut glob_body = synth_glob_rec(glob_allow, "TestAllowRuns");
    glob_body.extend(synth_glob_rec(glob_refuse, "TestRefuseRuns"));
    let mut scpt_body = scpt_a_bytes;
    scpt_body.extend(scpt_r_bytes);
    scpt_body.extend(synth_scpt_rec(filtered, "FilterGate",
        "scn FilterGate\nBegin OnActivate Player\n set TestRefuseRuns to TestRefuseRuns + 1\nEnd\n",
        &table, &env));
    scpt_body.extend(synth_scpt_rec(unlocking, "ReleaseGate",
        "scn ReleaseGate\nBegin OnActivate\n Unlock\n Activate\nEnd\n",
        &table, &env));

    let make_door_base = |id: u32, edid: &str, script: Option<u32>| {
        let mut b = sub(b"EDID", &cstr(edid));
        if let Some(s) = script {
            b.extend(sub(b"SCRI", &s.to_le_bytes()));
        }
        rec(b"DOOR", id, &b)
    };
    let mut door_body = make_door_base(door_allow_base, "SynthAllowDoor", Some(scpt_allow));
    door_body.extend(make_door_base(door_refuse_base, "SynthRefuseDoor", Some(scpt_refuse)));
    door_body.extend(make_door_base(door_plain_base, "SynthPlainDoor", None));
    door_body.extend(make_door_base(filtered + 10, "GateOne", Some(filtered)));
    door_body.extend(make_door_base(unlocking + 10, "GateTwo", Some(unlocking)));
    let key_body = rec(b"KEYM", key_base, &sub(b"EDID", &cstr("SynthTestKey")));
    let npc_body = rec(b"NPC_", npc_base, &sub(b"EDID", &cstr("SynthTestNpc")));

    let make_ref = |sig: &[u8; 4], id: u32, base: u32, pos: [f32; 3], lock_key: Option<u32>| {
        let mut b = sub(b"NAME", &base.to_le_bytes());
        let mut data = [0u8; 24];
        for (i, v) in pos.iter().enumerate() {
            data[i * 4..(i + 1) * 4].copy_from_slice(&v.to_le_bytes());
        }
        b.extend(sub(b"DATA", &data));
        if let Some(k) = lock_key {
            let mut xloc = [0u8; 20];
            xloc[0] = 50;
            xloc[4..8].copy_from_slice(&k.to_le_bytes());
            b.extend(sub(b"XLOC", &xloc));
        }
        rec(sig, id, &b)
    };

    let mut refs = Vec::new();
    refs.extend(make_ref(b"REFR", ref_allow_door, door_allow_base, [150.0, 0.0, 0.0], None));
    refs.extend(make_ref(b"REFR", ref_refuse_door, door_refuse_base, [150.0, 300.0, 0.0], None));
    refs.extend(make_ref(b"REFR", ref_locked_scripted, door_refuse_base, [150.0, 600.0, 0.0], Some(key_base)));
    refs.extend(make_ref(b"REFR", ref_locked_plain, door_plain_base, [150.0, 900.0, 0.0], Some(key_base)));
    refs.extend(make_ref(b"REFR", ref_other_door, door_plain_base, [500.0, 0.0, 0.0], None));
    for script in [filtered, unlocking] {
        refs.extend(make_ref(b"REFR", script + 20, script + 10, [740., 310., 0.], Some(key_base)));
    }
    refs.extend(make_ref(b"ACHR", actor_a, npc_base, [80.0, 0.0, 0.0], None));
    refs.extend(make_ref(b"ACHR", actor_b, npc_base, [80.0, 300.0, 0.0], None));

    let mut cell_block = rec(b"CELL", cell_id, &sub(b"DATA", &[1u8]));
    cell_block.extend(grup_child(cell_id, 6, &grup_child(cell_id, 9, &refs)));
    let mut plugin = tes4_header();
    plugin.extend(grup_top(b"GLOB", &glob_body));
    plugin.extend(grup_top(b"SCPT", &scpt_body));
    plugin.extend(grup_top(b"DOOR", &door_body));
    plugin.extend(grup_top(b"KEYM", &key_body));
    plugin.extend(grup_top(b"NPC_", &npc_body));
    plugin.extend(grup_top(b"CELL", &cell_block));

    let parsed = fnv_esm::Plugin::parse(&plugin, "DoorVmTest.esm".into()).expect("parse plugin");
    let mut script_state = nvf_play::script::ScriptState::over_plugins(&[parsed]);
    let rt = script_state.rt.as_mut().expect("TES4 runtime");
    let mut sim = nvf_play::sim::SimState {
        forms: rt.game.world.forms,
        refs: rt.game.world.placed,
        world: fnv_sim::World::new(rt.game.world.forms, rt.game.world.placed, Default::default()),
    };

    let space = Space::Interior(cell_id);
    let mut phys = fresh_phys();
    assert!(phys.world.add_static_box(1, [240.0, 450.0, -8.0], [500.0, 700.0, 8.0]));
    assert!(phys.world.add_static_box(ref_allow_door, [150.0, 0.0, 64.0], [8.0, 60.0, 64.0]));
    assert!(phys.world.add_static_box(ref_refuse_door, [150.0, 300.0, 64.0], [8.0, 60.0, 64.0]));
    phys.world.update_queries();
    let empty_anim = std::sync::Arc::new(fnv_collide::anim::ModelAnim::from_nodes(
        std::iter::empty(),
    ));
    for (r, pos) in [
        (ref_allow_door, [150.0, 0.0, 0.0]),
        (ref_refuse_door, [150.0, 300.0, 0.0]),
        (ref_locked_scripted, [150.0, 600.0, 0.0]),
        (ref_locked_plain, [150.0, 900.0, 0.0]),
        (ref_other_door, [500.0, 0.0, 0.0]),
    ] {
        phys.ref_cell
            .insert(r, nvf_play::phys::cells::PhysCell::Interior(cell_id));
        phys.doors.insert(
            r,
            nvf_play::phys::PosedDoor {
                pose: fnv_phys::RefPose {
                    form_id: r,
                    position: pos,
                    rotation: fnv_world::transform::IDENTITY,
                    scale: 1.0,
                },
                bodies: nvf_play::phys::prepare::DoorBodies {
                    anim: empty_anim.clone(),
                    objects: Vec::new(),
                },
                open_by_default: false,
                shown: Some((false, 0.0)),
                solid: Some(true),
            },
        );
    }

    nvf_play::script::with_world(rt, &mut sim, |rt| {
        let g = &mut rt.game;
        g.new_game();
        g.player_entered(Some(FormId(cell_id)));
        assert!(g.door_gates.is_empty(), "precondition: empty door_gates");

        // (a) Allowing scripted door with empty door_gates: eligible to attempt FIRST Hand activation!
        assert!(actor_can_attempt_closed_local_door(g, FormId(actor_a), FormId(ref_allow_door)));
        let mut state = OblivionAiSystemState {
            player_cell_id: cell_id,
            player_space: Some(space),
            ..Default::default()
        };
        let mut npc_a = OblivionNpcAiState {
            form_id: FormId(actor_a),
            cell_id,
            space: Some(space),
            pos: [100.0, 0.0, 0.0],
            move_speed: 140.0,
            ..Default::default()
        };
        apply_authoritative_game_sync(
            &mut npc_a,
            Some(FormId(0x9001)),
            Some(OblivionPackageType::Travel),
            None,
            Some(cell_id),
            Some([260.0, 0.0, 0.0]),
            None,
        );
        state.npcs.insert(FormId(actor_a), npc_a);

        // Step 1: Actor A approaches closed scripted allowing door -> requests Hand activation once!
        let (closed_a, clear_a) = collect_actor_nav_local_doors_with_refusals(
            g,
            FormId(actor_a),
            &phys,
            &state.npcs[&FormId(actor_a)].refused_doors,
        );
        assert!(closed_a.contains(&ref_allow_door));
        assert!(!clear_a.contains(&ref_allow_door));
        step_scripted_ai_with_world_nav(
            &mut state,
            0.2,
            |_| (false, false),
            OblivionNavMode::ClassicPgrd,
            space,
            None,
            Some(&mut phys),
            None,
            |_| &closed_a,
            |_| &clear_a,
            |_| &[],
        );
        let out = consume_pending_ai_outputs(&mut state);
        assert!(out.door_activations.contains(&(FormId(actor_a), FormId(ref_allow_door))));
        assert_eq!(dispatch_local_doors_with_state(g, &mut state, out.door_activations), 1);
        assert_eq!(g.world.global(FormId(glob_allow)).unwrap(), 1.0, "allowing OnActivate VM must run once");
        assert!(g.world.peek(FormId(ref_allow_door)).unwrap().open, "allowing script must open door in sim");

        // Mid-swing physical clearance check: door is visually opening (`shown = Some((true, 0.2))`),
        // sim `open == true`, BUT collider is STILL physically solid (`solid = Some(true)`):
        // actor MUST remain held in `DoorWait` and MUST NOT penetrate the solid swinging panel!
        phys.doors.get_mut(&ref_allow_door).unwrap().shown = Some((true, 0.2));
        phys.doors.get_mut(&ref_allow_door).unwrap().solid = Some(true);
        let (closed_mid, clear_mid) = collect_actor_nav_local_doors_with_refusals(
            g,
            FormId(actor_a),
            &phys,
            &state.npcs[&FormId(actor_a)].refused_doors,
        );
        assert!(
            !clear_mid.contains(&ref_allow_door),
            "shown-open door with solid=Some(true) MUST NOT be treated as physically clear!"
        );
        for _ in 0..3 {
            step_scripted_ai_with_world_nav(
                &mut state,
                0.1,
                |_| (false, false),
                OblivionNavMode::ClassicPgrd,
                space,
                None,
                Some(&mut phys),
                None,
                |_| &closed_mid,
                |_| &clear_mid,
                |_| &[],
            );
            assert!(
                state.npcs[&FormId(actor_a)].pos[0] < 140.0,
                "actor must stay blocked while door collider is still solid mid-swing: {:?}",
                state.npcs[&FormId(actor_a)].pos
            );
        }
        // Now physical clearance arrives (`solid = Some(false)` + collider disabled) -> actor crosses!
        phys.doors.get_mut(&ref_allow_door).unwrap().solid = Some(false);
        assert!(phys.world.set_ref_solid(ref_allow_door, false, false) > 0);
        phys.world.update_queries();
        let (closed_open, clear_open) = collect_actor_nav_local_doors_with_refusals(
            g,
            FormId(actor_a),
            &phys,
            &state.npcs[&FormId(actor_a)].refused_doors,
        );
        assert!(clear_open.contains(&ref_allow_door));
        for _ in 0..14 {
            step_scripted_ai_with_world_nav(
                &mut state,
                0.1,
                |_| (false, false),
                OblivionNavMode::ClassicPgrd,
                space,
                None,
                Some(&mut phys),
                None,
                |_| &closed_open,
                |_| &clear_open,
                |_| &[],
            );
        }
        assert!(
            state.npcs[&FormId(actor_a)].pos[0] > 180.0,
            "actor must cross once physical door clearance arrives, ended at {:?}",
            state.npcs[&FormId(actor_a)].pos
        );

        // (b) Refusing scripted door with empty door_gates: runs VM ONCE, records per-(actor, door)
        //     refusal without re-running on retries, and unrelated door change does NOT clear refusal!
        let mut npc_b = OblivionNpcAiState {
            form_id: FormId(actor_b),
            cell_id,
            space: Some(space),
            pos: [100.0, 300.0, 0.0],
            move_speed: 140.0,
            ..Default::default()
        };
        apply_authoritative_game_sync(
            &mut npc_b,
            Some(FormId(0x9002)),
            Some(OblivionPackageType::Travel),
            None,
            Some(cell_id),
            Some([260.0, 300.0, 0.0]),
            None,
        );
        state.npcs.insert(FormId(actor_b), npc_b);

        let (closed_b0, clear_b0) = collect_actor_nav_local_doors_with_refusals(
            g,
            FormId(actor_b),
            &phys,
            &state.npcs[&FormId(actor_b)].refused_doors,
        );
        assert!(closed_b0.contains(&ref_refuse_door));
        step_scripted_ai_with_world_nav(
            &mut state,
            0.2,
            |_| (false, false),
            OblivionNavMode::ClassicPgrd,
            space,
            None,
            Some(&mut phys),
            None,
            |_| &closed_b0,
            |_| &clear_b0,
            |_| &[],
        );
        let out_b = consume_pending_ai_outputs(&mut state);
        assert_eq!(dispatch_local_doors_with_state(g, &mut state, out_b.door_activations), 1);
        assert_eq!(g.world.global(FormId(glob_refuse)).unwrap(), 1.0, "refusing OnActivate VM must run once");
        assert!(
            !g.world.peek(FormId(ref_refuse_door)).is_some_and(|s| s.open),
            "refusing script must leave door closed"
        );
        assert!(state.npcs[&FormId(actor_b)].refused_doors.contains(&FormId(ref_refuse_door)));
        // Repeat attempt MUST NOT re-run the refusing script!
        assert_eq!(
            dispatch_local_doors_with_state(g, &mut state, [(FormId(actor_b), FormId(ref_refuse_door))]),
            0
        );
        assert_eq!(g.world.global(FormId(glob_refuse)).unwrap(), 1.0);
        // Unrelated door change (`ref_other_door` at x=500) must NOT clear Actor B's refusal!
        notify_door_state_changed(
            Some(g),
            &mut state,
            Some(space),
            FormId(ref_other_door),
            Some([500.0, 0.0, 0.0]),
        );
        assert!(state.npcs[&FormId(actor_b)].refused_doors.contains(&FormId(ref_refuse_door)));
        // Changing `ref_refuse_door` itself DOES clear the refusal cleanly!
        notify_door_state_changed(
            Some(g),
            &mut state,
            Some(space),
            FormId(ref_refuse_door),
            Some([150.0, 300.0, 0.0]),
        );
        assert!(!state.npcs[&FormId(actor_b)].refused_doors.contains(&FormId(ref_refuse_door)));

        // (c) Locked scripted door with NO key: zero VM runs, lock untouched!
        assert_eq!(
            dispatch_local_doors_with_state(g, &mut state, [(FormId(actor_b), FormId(ref_locked_scripted))]),
            0
        );
        assert_eq!(g.world.global(FormId(glob_refuse)).unwrap(), 1.0);
        assert!(g.world.lock_of(FormId(ref_locked_scripted)).unwrap().locked);

        // (d) Keyed actor on locked plain door opens cleanly while preserving persistent lock!
        g.world.add_item(FormId(actor_a), FormId(key_base), 1).unwrap();
        assert_eq!(
            dispatch_local_doors_with_state(g, &mut state, [(FormId(actor_a), FormId(ref_locked_plain))]),
            1
        );
        assert!(g.world.peek(FormId(ref_locked_plain)).unwrap().open);
        assert!(g.world.lock_of(FormId(ref_locked_plain)).unwrap().locked);

        // One keyed request per door. A mismatched block delegates, a refusal
        // suppresses the default, and an explicit script unlock must survive.
        let actor = FormId(actor_a);
        let no_block = FormId(filtered + 20);
        let unlock = FormId(unlocking + 20);
        let refused = FormId(ref_locked_scripted);
        let requests = [(actor, no_block), (actor, no_block), (actor, unlock), (actor, refused)];
        assert_eq!(dispatch_local_doors_with_state(g, &mut state, requests), 3);
        assert_eq!(g.door_gates[&(actor, no_block)].answer, fnv_game::npc_doors::DoorAnswer::NoBlock);
        assert!(g.world.peek(no_block).unwrap().open);
        assert!(g.world.lock_of(no_block).unwrap().locked);
        assert!(g.world.peek(unlock).unwrap().open);
        assert!(!g.world.lock_of(unlock).unwrap().locked);
        assert!(!g.world.get(refused).unwrap().open);
        assert!(g.world.lock_of(refused).unwrap().locked);

        // (e) Winning `fAutoDoorActivateDistance` GMST overrides honored verbatim (short 32u,
        //     long 400u, and explicit 0.0 — never clamped to 64..220!).
        state.auto_door_activate_distance = Some(0.0);
        assert_eq!(state.auto_door_activate_distance(), 0.0);
        state.auto_door_activate_distance = Some(32.0);
        assert_eq!(state.auto_door_activate_distance(), 32.0);
        state.auto_door_activate_distance = Some(400.0);
        assert_eq!(state.auto_door_activate_distance(), 400.0);

        // Functional reach check: closed door at x=450, actor at x=150 (300u away):
        // - With short override `32u`: does NOT activate proactively at 300u!
        // - With long override `400u`: DOES activate proactively at 300u (> old 220u clamp)!
        let mut gmst_phys = fresh_phys();
        assert!(gmst_phys.world.add_static_box(1, [250.0, 0.0, -8.0], [400.0, 120.0, 8.0]));
        assert!(gmst_phys.world.add_static_box(ref_other_door, [450.0, 0.0, 64.0], [8.0, 60.0, 64.0]));
        gmst_phys.world.update_queries();
        for (gmst_val, expect_fire) in [(32.0_f32, false), (400.0_f32, true)] {
            let mut gmst_state = OblivionAiSystemState {
                player_cell_id: cell_id,
                player_space: Some(space),
                auto_door_activate_distance: Some(gmst_val),
                ..Default::default()
            };
            let mut walker = OblivionNpcAiState {
                form_id: FormId(actor_a),
                cell_id,
                space: Some(space),
                pos: [150.0, 0.0, 0.0],
                move_speed: 140.0,
                path_waypoints: vec![[500.0, 0.0, 0.0]],
                ..Default::default()
            };
            apply_authoritative_game_sync(
                &mut walker,
                Some(FormId(0x9003)),
                Some(OblivionPackageType::Travel),
                None,
                Some(cell_id),
                Some([500.0, 0.0, 0.0]),
                None,
            );
            gmst_state.npcs.insert(FormId(actor_a), walker);
            let gmst_doors = [ref_other_door];
            step_scripted_ai_with_world_nav(
                &mut gmst_state,
                0.05,
                |_| (false, false),
                OblivionNavMode::ClassicPgrd,
                space,
                None,
                Some(&mut gmst_phys),
                None,
                |_| &gmst_doors,
                |_| &[],
                |_| &[],
            );
            let out_gmst = consume_pending_ai_outputs(&mut gmst_state);
            assert_eq!(
                out_gmst.door_activations.contains(&(FormId(actor_a), FormId(ref_other_door))),
                expect_fire,
                "fAutoDoorActivateDistance={gmst_val} proactive activation at 300u mismatch"
            );
        }
    });
}

/// Cycle 2 F4: Single-frame head-on obstruction safely holds position while preserving
/// `path_waypoints` and empty `blocked_edges` (resuming smoothly when cleared next frame),
/// whereas a sustained obstruction triggers `StallTracker`, blocked-edge memory, and replan!
#[test]
fn cycle2_f4_one_frame_obstruction_preserves_route_while_sustained_obstruction_triggers_replan() {
    let cell = 0x7010_0001u32;
    let space = Space::Interior(cell);

    for mode in ALL_MODES {
        let mut phys = fresh_phys();
        assert!(phys.world.add_static_box(1, [200.0, 0.0, -8.0], [320.0, 200.0, 8.0]));
        // Narrow hallway walls at y = ±44 (interior corridor width 56u > 44u capsule) so a
        // transient head-on gate at x = 90 blocks forward motion head-on across all 3 modes!
        assert!(phys.world.add_static_box(2, [200.0, 44.0, 64.0], [300.0, 16.0, 64.0]));
        assert!(phys.world.add_static_box(3, [200.0, -44.0, 64.0], [300.0, 16.0, 64.0]));
        assert!(phys.world.add_static_box(99, [90.0, 0.0, 64.0], [8.0, 32.0, 64.0]));
        phys.world.update_queries();

        let planned_route = vec![[200.0, 0.0, 0.0], [320.0, 0.0, 0.0]];
        let mut state = OblivionAiSystemState {
            player_cell_id: cell,
            player_space: Some(space),
            ..Default::default()
        };
        let mut npc = OblivionNpcAiState {
            form_id: FormId(0x9401),
            cell_id: cell,
            space: Some(space),
            pos: [60.0, 0.0, 0.0],
            move_speed: 140.0,
            path_waypoints: planned_route.clone(),
            ..Default::default()
        };
        apply_authoritative_game_sync(
            &mut npc,
            Some(FormId(0x9402)),
            Some(OblivionPackageType::Travel),
            None,
            Some(cell),
            Some([320.0, 0.0, 0.0]),
            None,
        );
        // Restore waypoints after sync so we test active-route preservation.
        npc.path_waypoints = planned_route.clone();
        state.npcs.insert(FormId(0x9401), npc);

        // Frame 1 (0.05s): head-on transient obstruction -> MUST hold safe pos, reject motion,
        // PRESERVE `path_waypoints`, and leave `blocked_edges` EMPTY!
        step_scripted_ai_with_world_nav(
            &mut state,
            0.05,
            |_| (false, false),
            mode,
            space,
            None,
            Some(&mut phys),
            None,
            |_| &[],
            |_| &[],
            |_| &[],
        );
        {
            let n = &state.npcs[&FormId(0x9401)];
            assert_eq!(n.pos[0], 60.0, "{mode:?}: unsafe forward penetration must be rejected");
            assert!(n.last_step_rejected, "{mode:?}: step must be marked rejected");
            assert_eq!(
                n.path_waypoints, planned_route,
                "{mode:?}: 1-frame head-on contact must PRESERVE path_waypoints!"
            );
            assert!(
                n.blocked_edges.is_empty(),
                "{mode:?}: 1-frame head-on contact must NOT pollute blocked_edges!"
            );
        }

        // Frame 2 (0.05s): obstruction clears -> actor seamlessly resumes along preserved route!
        assert!(phys.world.set_ref_solid(99, false, false) > 0);
        phys.world.update_queries();
        step_scripted_ai_with_world_nav(
            &mut state,
            0.05,
            |_| (false, false),
            mode,
            space,
            None,
            Some(&mut phys),
            None,
            |_| &[],
            |_| &[],
            |_| &[],
        );
        assert!(
            state.npcs[&FormId(0x9401)].pos[0] > 65.0,
            "{mode:?}: clearing transient blocker next frame must immediately resume route"
        );

        // Sustained obstruction: re-enable blocker directly ahead and step across > 0.55s window!
        let mut phys_sustained = fresh_phys();
        assert!(phys_sustained.world.add_static_box(1, [200.0, 0.0, -8.0], [320.0, 200.0, 8.0]));
        assert!(phys_sustained.world.add_static_box(2, [200.0, 44.0, 64.0], [300.0, 16.0, 64.0]));
        assert!(phys_sustained.world.add_static_box(3, [200.0, -44.0, 64.0], [300.0, 16.0, 64.0]));
        assert!(phys_sustained.world.add_static_box(99, [90.0, 0.0, 64.0], [8.0, 32.0, 64.0]));
        phys_sustained.world.update_queries();
        let n_mut = state.npcs.get_mut(&FormId(0x9401)).unwrap();
        n_mut.pos = [60.0, 0.0, 0.0];
        n_mut.path_waypoints = planned_route.clone();
        n_mut.waypoint_idx = 0;
        n_mut.blocked_edges.clear();
        n_mut.stall_tracker.reset();
        let mut triggered_replan = false;
        for _ in 0..14 {
            step_scripted_ai_with_world_nav(
                &mut state,
                0.06,
                |_| (false, false),
                mode,
                space,
                None,
                Some(&mut phys_sustained),
                None,
                |_| &[],
                |_| &[],
                |_| &[],
            );
            let n = &state.npcs[&FormId(0x9401)];
            if !n.blocked_edges.is_empty() {
                triggered_replan = true;
                break;
            }
        }
        assert!(
            triggered_replan,
            "{mode:?}: sustained head-on obstruction across StallTracker window must record blocked_edges and trigger replan"
        );
    }
}

/// Cycle 2 F4: Small standing-NPC push delta (`<= 128u`) propagates once into authoritative AI pose
/// so `sim.world`, `walker.feet`, `OblivionNpcAiState.pos`, and rendered `Transform` feet stay
/// synchronized across the push tick AND the next two ticks without snapping back!
#[test]
fn cycle2_f4_small_actor_push_handoff_persists_across_next_two_ticks() {
    let cell = 0x7011_0001u32;
    let space = Space::Interior(cell);
    let actor = FormId(0x9501);
    let mut phys = fresh_phys();
    assert!(phys.world.add_static_box(1, [200.0, 0.0, -8.0], [400.0, 400.0, 8.0]));
    phys.world.update_queries();

    let origin = [100.0_f32, 0.0, 0.0];
    let mut rendered_tf = bevy::prelude::Transform::default();
    let cell_global = bevy::prelude::GlobalTransform::IDENTITY;
    crate::world::set_cell_actor_pose(&mut rendered_tf, &cell_global, origin, 0.0);

    let mut state = OblivionAiSystemState {
        player_cell_id: cell,
        player_space: Some(space),
        ..Default::default()
    };
    state.npcs.insert(
        actor,
        OblivionNpcAiState {
            form_id: actor,
            cell_id: cell,
            space: Some(space),
            pos: origin,
            move_speed: 140.0,
            ..Default::default()
        },
    );

    // Push standing NPC by a typical small delta (28u <= 128u) along +Y!
    let (pushed_pos, moved) =
        nudge_pushed_oblivion_npc(Some(&mut phys), origin, [0.0, 28.0], 22.0, 128.0);
    assert!(moved > 20.0 && moved < 128.0, "expected small push <= 128u, moved={moved}");
    let mut sim_pos = pushed_pos;
    let mut walker_feet = pushed_pos;
    assert_eq!(walker_feet, pushed_pos);

    // Tick 0 (push handoff): `apply_accepted_push` propagates the small push before external sync,
    // and rendered Transform updates to the pushed feet.
    assert!(apply_accepted_push(&mut state, actor, pushed_pos));
    assert!(!sync_external_pose_in_space(
        state.npcs.get_mut(&actor).unwrap(),
        Some(space),
        cell,
        sim_pos,
    ));
    crate::world::set_cell_actor_pose(&mut rendered_tf, &cell_global, state.npcs[&actor].pos, 0.0);
    let rendered_feet_0 = [
        rendered_tf.translation.x,
        rendered_tf.translation.y,
        rendered_tf.translation.z,
    ];
    assert!((rendered_feet_0[1] - pushed_pos[1]).abs() < 0.5);

    // Now assign a walk package along +X from the pushed lane and step 2 consecutive ticks!
    // Without `apply_accepted_push`, AI would still sit at y=0 and snap sim/walker/rendered back!
    apply_authoritative_game_sync(
        state.npcs.get_mut(&actor).unwrap(),
        Some(FormId(0x9502)),
        Some(OblivionPackageType::Travel),
        None,
        Some(cell),
        Some([300.0, pushed_pos[1], 0.0]),
        None,
    );

    for tick in 1..=2 {
        // Mirror `tick_oblivion_ai` step 3 -> step 4 -> step 5 -> `residents::sync_oblivion_world`:
        sync_external_pose_in_space(state.npcs.get_mut(&actor).unwrap(), Some(space), cell, sim_pos);
        step_scripted_ai_with_world_nav(
            &mut state,
            0.1,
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
        let ai_pos = state.npcs[&actor].pos;
        sim_pos = ai_pos;
        walker_feet = sim_pos;
        crate::world::set_cell_actor_pose(&mut rendered_tf, &cell_global, ai_pos, 0.0);
        let rendered_feet = [
            rendered_tf.translation.x,
            rendered_tf.translation.y,
            rendered_tf.translation.z,
        ];
        assert!(
            ai_pos[1] >= pushed_pos[1] - 1.0 && ai_pos[0] > origin[0] + 5.0 * tick as f32,
            "tick {tick}: AI must advance smoothly from pushed Y={:.1} without snapping back to 0: {ai_pos:?}",
            pushed_pos[1]
        );
        assert_eq!(sim_pos, ai_pos, "tick {tick}: sim must match AI");
        assert_eq!(walker_feet, ai_pos, "tick {tick}: walker must match AI");
        assert!(
            (rendered_feet[0] - ai_pos[0]).abs() < 0.5
                && (rendered_feet[1] - ai_pos[1]).abs() < 0.5,
            "tick {tick}: rendered feet {rendered_feet:?} must match AI {ai_pos:?}"
        );
    }
}

/// Cycle 2 F2: Complete `PGRL` lifecycle across `state.pathgrids` AND shared `PathGrids`
/// (disable with dual conflicting refs -> restore earlier snapshot without toggle -> enable,
/// invalidating an actor's route in a NEIGHBORING exterior cell of the same `Space::World`),
/// plus strict rotated/scaled `SBSP` isolation in interior `OblivionAiSystemState` routing!
#[test]
fn cycle2_f2_pgrl_complete_lifecycle_world_invalidation_and_sbsp_interior_isolation() {
    let world_id = 0x0013_0001u32;
    let cell_a = 0x0013_0010u32;
    let cell_b = 0x0013_0011u32;
    let ref_1 = 0x0013_0100u32;
    let ref_2 = 0x0013_0101u32;
    let world_space = Space::World(world_id);

    // Minimal TES4 plugin with WRLD + exterior cells (cell_a at (0,0), cell_b at (1,0)) so
    // `cell_space(game, cell_b)` resolves to `Space::World(world_id)`!
    let mut cell_a_rec = rec(b"CELL", cell_a, &{
        let mut b = sub(b"DATA", &[0u8]);
        let mut xclc = [0u8; 8];
        xclc[0..4].copy_from_slice(&0i32.to_le_bytes());
        xclc[4..8].copy_from_slice(&0i32.to_le_bytes());
        b.extend(sub(b"XCLC", &xclc));
        b
    });
    let cell_b_rec = rec(b"CELL", cell_b, &{
        let mut b = sub(b"DATA", &[0u8]);
        let mut xclc = [0u8; 8];
        xclc[0..4].copy_from_slice(&1i32.to_le_bytes());
        xclc[4..8].copy_from_slice(&0i32.to_le_bytes());
        b.extend(sub(b"XCLC", &xclc));
        b
    });
    cell_a_rec.extend(cell_b_rec);
    let mut wrld_block = rec(b"WRLD", world_id, &sub(b"EDID", &cstr("SynthWorldPgrl")));
    wrld_block.extend(grup_child(world_id, 1, &cell_a_rec));
    let mut plugin = tes4_header();
    plugin.extend(grup_top(b"WRLD", &wrld_block));

    let parsed = fnv_esm::Plugin::parse(&plugin, "PgrlWorld.esm".into()).expect("parse plugin");
    let mut script_state = nvf_play::script::ScriptState::over_plugins(&[parsed]);
    let g = &mut script_state.rt.as_mut().unwrap().game;
    let snap_before_toggle = fnv_game::snapshot_serde::snapshot_to_vec(&g.snapshot()).unwrap();

    // Cell A in [0..4096] links via PGRI to Cell B's bridge diamond (node 1 linked to BOTH ref_1 and ref_2!).
    let mut pg_a = make_grid(cell_a, &[[3800.0, 0.0, 0.0], [4090.0, 0.0, 0.0]], &[(0, 1)]);
    pg_a.inter_cell.push(InterCellConnection {
        point_index: 1,
        target_pos: [4100.0, 0.0, 0.0],
    });
    let mut pg_b = make_grid(
        cell_b,
        &[
            [4100.0, 0.0, 0.0],
            [4250.0, 0.0, 0.0],
            [4250.0, 220.0, 0.0],
            [4400.0, 0.0, 0.0],
        ],
        &[(0, 1), (1, 3), (0, 2), (2, 3)],
    );
    pg_b.ref_links = vec![
        fnv_world::pathgrid::PathGridRefLink {
            reference: ref_1,
            points: vec![1],
        },
        fnv_world::pathgrid::PathGridRefLink {
            reference: ref_2,
            points: vec![1],
        },
    ];

    let mut world_grids = PathGrids::assemble(
        BTreeMap::from([(cell_a, pg_a.clone()), (cell_b, pg_b.clone())]),
        |_| Some(world_space),
    );
    let mut state = OblivionAiSystemState::default();
    state.pathgrids.insert(cell_a, pg_a);
    state.pathgrids.insert(cell_b, pg_b);
    // Actor currently stands in NEIGHBORING exterior `cell_a`, with a cached route crossing `cell_b`!
    let actor = FormId(0x9601);
    state.npcs.insert(
        actor,
        OblivionNpcAiState {
            form_id: actor,
            cell_id: cell_a,
            space: Some(world_space),
            pos: [3800.0, 0.0, 0.0],
            path_waypoints: vec![[4090.0, 0.0, 0.0], [4250.0, 0.0, 0.0], [4400.0, 0.0, 0.0]],
            ..Default::default()
        },
    );

    let nav = NavGraph::default();
    let params = PathParams::default();
    let from_a = Place { space: world_space, pos: [3800.0, 0.0, 0.0] };
    let to_b = Place { space: world_space, pos: [4400.0, 0.0, 0.0] };

    // Step 1: Conflicting toggles (ref_1=false, ref_2=true) -> disable wins, returns Space::World,
    // invalidates actor in neighboring `cell_a`, and Pilot + NPC graphs agree!
    g.oblivion_scripts.linked_pathpoints_enabled.insert(FormId(ref_1), false);
    g.oblivion_scripts.linked_pathpoints_enabled.insert(FormId(ref_2), true);
    let changed_1 = sync_linked_pathpoints_with_world_grids(g, &mut state, Some(&mut world_grids));
    assert_eq!(changed_1, std::collections::BTreeSet::from([world_space]));
    assert!(
        state.npcs[&actor].path_waypoints.is_empty(),
        "actor standing in neighboring cell_a must have its world route invalidated"
    );
    assert!(!state.pathgrids[&cell_b].points[1].enabled);
    let pilot_route_dis = world_grids.route(from_a, to_b, &params, &nav).unwrap();
    assert!(pilot_route_dis.legs[0].points.contains(&[4250.0, 220.0, 0.0]));
    assert!(!pilot_route_dis.legs[0].points.contains(&[4250.0, 0.0, 0.0]));

    // Step 2: Restore earlier snapshot WITHOUT the toggle -> BOTH Pilot and NPC remove stale
    // toggle and restore baseline enabled bridge!
    let snap = fnv_game::snapshot_serde::snapshot_from_slice(&snap_before_toggle).unwrap();
    let restored = fnv_game::Game::restore(
        g.data,
        fnv_sim::World::restore(g.world.forms, g.world.placed, &snap.sim).unwrap(),
        Default::default(),
        &snap,
    )
    .unwrap();
    let changed_2 =
        sync_linked_pathpoints_with_world_grids(&restored, &mut state, Some(&mut world_grids));
    assert_eq!(changed_2, std::collections::BTreeSet::from([world_space]));
    assert!(state.pathgrids[&cell_b].points[1].enabled);
    let pilot_route_restored = world_grids.route(from_a, to_b, &params, &nav).unwrap();
    assert!(pilot_route_restored.legs[0].points.contains(&[4250.0, 0.0, 0.0]));

    // Step 3: Explicit disable -> explicit enable -> both agree!
    g.oblivion_scripts.linked_pathpoints_enabled.clear();
    g.oblivion_scripts.linked_pathpoints_enabled.insert(FormId(ref_1), false);
    assert_eq!(
        sync_linked_pathpoints_with_world_grids(g, &mut state, Some(&mut world_grids)),
        std::collections::BTreeSet::from([world_space])
    );
    assert!(!state.pathgrids[&cell_b].points[1].enabled);
    g.oblivion_scripts.linked_pathpoints_enabled.insert(FormId(ref_1), true);
    assert_eq!(
        sync_linked_pathpoints_with_world_grids(g, &mut state, Some(&mut world_grids)),
        std::collections::BTreeSet::from([world_space])
    );
    assert!(state.pathgrids[&cell_b].points[1].enabled);

    // Part B: Strict rotated/scaled `SBSP` isolation in interior `OblivionAiSystemState` routing!
    let int_cell = 0x7012_0001u32;
    let int_space = Space::Interior(int_cell);
    let mut phys = fresh_phys();
    assert!(phys.world.add_static_box(1, [150.0, 0.0, -8.0], [320.0, 220.0, 8.0]));
    phys.world.update_queries();
    let vol = fnv_nav::pathgrid::SubSpaceVolume::from_placement(
        0x9701,
        int_space,
        [220.0, 0.0, 40.0],
        [100.0, 100.0, 100.0],
        [0.0, 0.0, std::f32::consts::FRAC_PI_4],
        1.5,
    );
    let mut int_state = OblivionAiSystemState {
        player_cell_id: int_cell,
        player_space: Some(int_space),
        ..Default::default()
    };
    int_state.subspaces.insert(int_space, vec![vol]);
    // Only outside PGRD nodes exist — NO anchor inside the rotated/scaled SBSP!
    int_state
        .pathgrids
        .insert(int_cell, make_grid(int_cell, &[[40.0, 0.0, 0.0], [90.0, 0.0, 0.0]], &[(0, 1)]));
    let mut boxed_npc = OblivionNpcAiState {
        form_id: FormId(0x9702),
        cell_id: int_cell,
        space: Some(int_space),
        pos: [220.0, 0.0, 0.0],
        move_speed: 140.0,
        ..Default::default()
    };
    apply_authoritative_game_sync(
        &mut boxed_npc,
        Some(FormId(0x9703)),
        Some(OblivionPackageType::Travel),
        None,
        Some(int_cell),
        Some([40.0, 0.0, 0.0]),
        None,
    );
    int_state.npcs.insert(FormId(0x9702), boxed_npc);
    for mode in ALL_MODES {
        int_state.npcs.get_mut(&FormId(0x9702)).unwrap().path_waypoints.clear();
        step_scripted_ai_with_world_nav(
            &mut int_state,
            0.05,
            |_| (false, false),
            mode,
            int_space,
            None,
            Some(&mut phys),
            None,
            |_| &[],
            |_| &[],
            |_| &[],
        );
        assert!(
            int_state.npcs[&FormId(0x9702)].path_waypoints.is_empty(),
            "{mode:?}: endpoint inside rotated/scaled SBSP with only outside nodes must NOT snap or shortcut outside"
        );
    }
    // Add an inside anchor WITH an explicit authored PGRR link -> routes cleanly!
    int_state.pathgrids.insert(
        int_cell,
        make_grid(
            int_cell,
            &[[40.0, 0.0, 0.0], [90.0, 0.0, 0.0], [220.0, 0.0, 0.0]],
            &[(0, 1), (1, 2)],
        ),
    );
    step_scripted_ai_with_world_nav(
        &mut int_state,
        0.05,
        |_| (false, false),
        OblivionNavMode::ClassicPgrd,
        int_space,
        None,
        Some(&mut phys),
        None,
        |_| &[],
        |_| &[],
        |_| &[],
    );
    assert!(
        !int_state.npcs[&FormId(0x9702)].path_waypoints.is_empty(),
        "inside SBSP anchor with explicit authored PGRR link must route across boundary"
    );
}

/// Cycle 2 Polish: Unresolved target space metadata defers escort cross-door transitions
/// cleanly without mutating cell/space tracking, then fires once space transition confirms.
#[test]
fn cycle2_polish_unresolved_space_escort_defers_until_confirmed() {
    let world_space = Space::World(60);
    let mut escort = OblivionNpcAiState {
        form_id: FormId(0x9801),
        cell_id: 0x3001,
        space: Some(world_space),
        escort_target: Some(FormId::PLAYER_REF),
        last_escort_cell: Some(0x3001),
        last_escort_space: Some(world_space),
        ..Default::default()
    };
    // Target reports a different cell while its space metadata is unresolved (`None`): MUST defer!
    assert_eq!(update_escort_cross_door_in_space(&mut escort, None, 0x3002), None);
    assert_eq!(escort.last_escort_cell, Some(0x3001));
    assert_eq!(escort.last_escort_space, Some(world_space));
    assert!(!escort.needs_door_follow);

    // Same exterior space resolved (`World(60)`): updates cell quietly with ZERO cross-door transition!
    assert_eq!(
        update_escort_cross_door_in_space(&mut escort, Some(world_space), 0x3002),
        None
    );
    assert_eq!(escort.last_escort_cell, Some(0x3002));
    assert!(!escort.needs_door_follow);

    // True interior transition resolved (`Interior(0x4004)`): stages proposal WITHOUT
    // prematurely mutating `last_escort_space` before host confirmation!
    assert_eq!(
        update_escort_cross_door_in_space(&mut escort, Some(Space::Interior(0x4004)), 0x4004),
        Some((0x3002, 0x4004))
    );
    assert!(escort.needs_door_follow);
    assert_eq!(escort.last_escort_space, Some(world_space));
}

// ===========================================================================
// Cycle 3 Regression Tests (`R1`–`R4`)
// ===========================================================================

/// Cycle 3 `R1`: Reuses the rotated/scaled `SBSP` box on an open continuous physics floor
/// with real `pilot::route_for_mode` in BOTH `Hybrid` AND `RuntimeNavMesh` (plus `ClassicPgrd`).
///
/// Proves:
/// 1. With only outside `PGRD` nodes and no authorized crossing, `Hybrid` direct-walk/mesh
///    fallbacks and `RuntimeNavMesh` open-floor baking MUST FAIL (`is_err()`).
/// 2. Outside-to-outside across the rotated `SBSP` box never cuts through the box in
///    `RuntimeNavMesh`, and `Hybrid` smoothing preserves detour points around the box.
/// 3. Adding an inside anchor + explicit authored crossing link allows BOTH `Hybrid` and
///    `RuntimeNavMesh` to route across the boundary AND preserves the crossing node through
///    `Hybrid` smoothing!
#[test]
fn c3_r1_pilot_route_for_mode_and_navmesh_enforce_sbsp_in_hybrid_and_runtime_navmesh() {
    use fnv_nav::pathgrid::{PathGrids, SubSpaceVolume};
    use fnv_nav::{NavGraph, PathParams, Place};

    let int_cell = 0x0015_1001u32;
    let int_space = Space::Interior(int_cell);
    // Open continuous flat physics floor spanning both outside and inside the SBSP box!
    let mut phys = fresh_phys();
    assert!(phys.world.add_static_box(1, [200.0, 0.0, -8.0], [500.0, 400.0, 8.0]));
    phys.world.update_queries();

    let vol = SubSpaceVolume::from_placement(
        0x7701,
        int_space,
        [200.0, 0.0, 0.0],
        [100.0, 100.0, 200.0],
        [0.0, 0.0, std::f32::consts::FRAC_PI_4],
        1.5,
    );
    let outside_start = Place { space: int_space, pos: [20.0, 0.0, 0.0] };
    let inside_goal = Place { space: int_space, pos: [220.0, 0.0, 0.0] };
    let outside_far = Place { space: int_space, pos: [380.0, 0.0, 0.0] };
    assert!(!vol.contains(outside_start.pos));
    assert!(vol.contains(inside_goal.pos));
    assert!(!vol.contains(outside_far.pos));

    let nav = NavGraph::default();
    let params = PathParams::default();

    // 1. Only outside PGRD nodes, NO authorized crossing into the rotated SBSP box:
    let outside_only_pg = make_grid(
        int_cell,
        &[[20.0, 0.0, 0.0], [70.0, 0.0, 0.0]],
        &[(0, 1)],
    );
    let mut grid_no_cross = PathGrids::assemble(
        BTreeMap::from([(int_cell, outside_only_pg)]),
        |_| Some(int_space),
    );
    grid_no_cross.add_subspace(vol);

    let mut cache = OblivionRuntimeNavCache::default();
    for mode in [
        OblivionNavMode::ClassicPgrd,
        OblivionNavMode::Hybrid,
        OblivionNavMode::RuntimeNavMesh,
    ] {
        let res = crate::pilot::route_for_mode(
            mode,
            &grid_no_cross,
            outside_start,
            inside_goal,
            &params,
            &nav,
            &mut phys,
            Some(&mut cache),
            &[],
        );
        assert!(
            res.is_err(),
            "mode {mode:?} must reject unauthorized SBSP entry even over an open physics floor, got {res:?}"
        );
    }

    // 1b. Even when BOTH outside and inside PGRD islands exist (with NO authored crossing edge
    //     between them), ALL THREE modes must reject crossing across the SBSP boundary!
    let disconn_pg = make_grid(
        int_cell,
        &[[20.0, 0.0, 0.0], [70.0, 0.0, 0.0], [210.0, 0.0, 0.0], [225.0, 0.0, 0.0]],
        &[(0, 1), (2, 3)],
    );
    let mut grid_disconn = PathGrids::assemble(
        BTreeMap::from([(int_cell, disconn_pg)]),
        |_| Some(int_space),
    );
    grid_disconn.add_subspace(vol);
    for mode in [
        OblivionNavMode::ClassicPgrd,
        OblivionNavMode::Hybrid,
        OblivionNavMode::RuntimeNavMesh,
    ] {
        let res = crate::pilot::route_for_mode(
            mode,
            &grid_disconn,
            outside_start,
            inside_goal,
            &params,
            &nav,
            &mut phys,
            Some(&mut cache),
            &[],
        );
        assert!(
            res.is_err(),
            "mode {mode:?} must reject disconnected inside-SBSP island without authored crossing, got {res:?}"
        );
    }

    // 2. Outside-to-outside across the rotated SBSP box: RuntimeNavMesh must detour AROUND
    //    the box (never placing any point or chord inside `vol`)!
    let (around_path, src_around) = crate::pilot::route_for_mode(
        OblivionNavMode::RuntimeNavMesh,
        &grid_no_cross,
        outside_start,
        outside_far,
        &params,
        &nav,
        &mut phys,
        Some(&mut cache),
        &[],
    )
    .expect("RuntimeNavMesh should detour around the rotated SBSP box on open floor");
    assert_eq!(src_around, "runtime_navmesh");
    let around_pts = &around_path.legs[0].points;
    assert!(
        around_pts.len() >= 3,
        "detour around rotated SBSP box must not collapse into straight cross-box chord: {around_pts:?}"
    );
    for seg in around_pts.windows(2) {
        assert!(
            PathGrids::segment_respects_subspaces(&[vol], seg[0], seg[1]),
            "RuntimeNavMesh segment {:?} -> {:?} illegally cut through rotated SBSP box!",
            seg[0],
            seg[1]
        );
    }

    // 3. Add an explicit inside anchor + authored crossing link (outside -> gate -> inside):
    //    BOTH Hybrid and RuntimeNavMesh must now SUCCEED, and the authored crossing node MUST
    //    survive Hybrid smoothing (never collapsing into a direct outside -> inside chord)!
    let gate_node = [80.0, 0.0, 0.0];
    let inside_anchor = [210.0, 0.0, 0.0];
    let linked_pg = make_grid(
        int_cell,
        &[[20.0, 0.0, 0.0], gate_node, inside_anchor, [225.0, 0.0, 0.0]],
        &[(0, 1), (1, 2), (2, 3)],
    );
    let mut grid_linked = PathGrids::assemble(
        BTreeMap::from([(int_cell, linked_pg)]),
        |_| Some(int_space),
    );
    grid_linked.add_subspace(vol);

    for mode in [OblivionNavMode::Hybrid, OblivionNavMode::RuntimeNavMesh] {
        let (path, _src) = crate::pilot::route_for_mode(
            mode,
            &grid_linked,
            outside_start,
            inside_goal,
            &params,
            &nav,
            &mut phys,
            Some(&mut cache),
            &[],
        )
        .unwrap_or_else(|e| panic!("mode {mode:?} must route via explicit authored SBSP crossing: {e:?}"));
        let pts = &path.legs[0].points;
        assert!(
            pts.iter().any(|&p| (p[0] - gate_node[0]).hypot(p[1] - gate_node[1]) <= 12.0),
            "mode {mode:?} must preserve authored outside crossing anchor {gate_node:?}, got {pts:?}"
        );
        assert!(
            pts.iter().any(|&p| (p[0] - inside_anchor[0]).hypot(p[1] - inside_anchor[1]) <= 12.0),
            "mode {mode:?} must preserve authored inside crossing anchor {inside_anchor:?}, got {pts:?}"
        );
    }
}

/// Cycle 3 `R2`: Simultaneous unrelated animated collision change AND door state transition
/// in ONE tick via the shared live observer (`sync_dynamic_nav_obstacles_step`) MUST run BOTH
/// invalidations independently AND clear both `npc.refused_doors` AND `game.door_gates` for
/// the changed door while preserving unrelated door refusals!
#[test]
fn c3_r2_simultaneous_animated_collision_and_door_transition_clears_refusal_and_gate_independently()
{
    use crate::ai::{sync_dynamic_nav_obstacles_step, DoorNavPose, NavigationPose};

    let cell_id = 0x0015_2001u32;
    let glob_runs_a = 0x0015_2002u32;
    let glob_allow_a = 0x0015_2003u32;
    let glob_runs_b = 0x0015_2004u32;
    let scpt_a = 0x0015_2005u32;
    let scpt_b = 0x0015_2006u32;
    let door_a_base = 0x0015_2010u32;
    let door_b_base = 0x0015_2011u32;
    let npc_base = 0x0015_2012u32;

    let ref_door_a = 0x0015_2100u32;
    let ref_door_b = 0x0015_2101u32;
    let ref_anim_wall = 0x0015_2102u32;
    let actor = 0x0015_2200u32;

    let table = fnv_script::FunctionTable::oblivion_builtin().expect("oblivion builtin table");
    let env = SynthDoorScriptEnv(vec![
        ("R2RunsA".into(), glob_runs_a, *b"GLOB"),
        ("R2AllowA".into(), glob_allow_a, *b"GLOB"),
        ("R2RunsB".into(), glob_runs_b, *b"GLOB"),
    ]);

    let scpt_a_bytes = synth_scpt_rec(
        scpt_a,
        "R2ConditionalDoorScript",
        "scn R2ConditionalDoorScript\nBegin OnActivate\n  set R2RunsA to R2RunsA + 1\n  if R2AllowA > 0\n    Activate\n  endif\nEnd\n",
        &table,
        &env,
    );
    let scpt_b_bytes = synth_scpt_rec(
        scpt_b,
        "R2AlwaysRefuseDoorScript",
        "scn R2AlwaysRefuseDoorScript\nBegin OnActivate\n  set R2RunsB to R2RunsB + 1\nEnd\n",
        &table,
        &env,
    );

    let mut glob_body = synth_glob_rec(glob_runs_a, "R2RunsA");
    glob_body.extend(synth_glob_rec(glob_allow_a, "R2AllowA"));
    glob_body.extend(synth_glob_rec(glob_runs_b, "R2RunsB"));
    let mut scpt_body = scpt_a_bytes;
    scpt_body.extend(scpt_b_bytes);

    let make_door = |id: u32, edid: &str, scpt: u32| {
        let mut b = sub(b"EDID", &cstr(edid));
        b.extend(sub(b"SCRI", &scpt.to_le_bytes()));
        rec(b"DOOR", id, &b)
    };
    let mut door_body = make_door(door_a_base, "R2DoorA", scpt_a);
    door_body.extend(make_door(door_b_base, "R2DoorB", scpt_b));
    let npc_body = rec(b"NPC_", npc_base, &sub(b"EDID", &cstr("R2Npc")));

    let make_ref = |sig: &[u8; 4], id: u32, base: u32, pos: [f32; 3]| {
        let mut b = sub(b"NAME", &base.to_le_bytes());
        let mut data = [0u8; 24];
        for (i, v) in pos.iter().enumerate() {
            data[i * 4..(i + 1) * 4].copy_from_slice(&v.to_le_bytes());
        }
        b.extend(sub(b"DATA", &data));
        rec(sig, id, &b)
    };
    let mut refs = Vec::new();
    refs.extend(make_ref(b"REFR", ref_door_a, door_a_base, [150.0, 0.0, 0.0]));
    refs.extend(make_ref(b"REFR", ref_door_b, door_b_base, [150.0, 400.0, 0.0]));
    refs.extend(make_ref(b"ACHR", actor, npc_base, [80.0, 0.0, 0.0]));

    let mut cell_block = rec(b"CELL", cell_id, &sub(b"DATA", &[1u8]));
    cell_block.extend(grup_child(cell_id, 6, &grup_child(cell_id, 9, &refs)));
    let mut plugin = tes4_header();
    plugin.extend(grup_top(b"GLOB", &glob_body));
    plugin.extend(grup_top(b"SCPT", &scpt_body));
    plugin.extend(grup_top(b"DOOR", &door_body));
    plugin.extend(grup_top(b"NPC_", &npc_body));
    plugin.extend(grup_top(b"CELL", &cell_block));

    let parsed = fnv_esm::Plugin::parse(&plugin, "R2DoorAnimTest.esm".into()).expect("parse plugin");
    let mut script_state = nvf_play::script::ScriptState::over_plugins(&[parsed]);
    let rt = script_state.rt.as_mut().expect("TES4 runtime");
    let mut sim = nvf_play::sim::SimState {
        forms: rt.game.world.forms,
        refs: rt.game.world.placed,
        world: fnv_sim::World::new(rt.game.world.forms, rt.game.world.placed, Default::default()),
    };

    let space = Space::Interior(cell_id);
    let mut phys = fresh_phys();
    assert!(phys.world.add_static_box(1, [200.0, 200.0, -8.0], [500.0, 500.0, 8.0]));
    phys.world.update_queries();
    let empty_anim = std::sync::Arc::new(fnv_collide::anim::ModelAnim::from_nodes(
        std::iter::empty(),
    ));
    for (r, pos) in [(ref_door_a, [150.0, 0.0, 0.0]), (ref_door_b, [150.0, 400.0, 0.0])] {
        phys.ref_cell
            .insert(r, nvf_play::phys::cells::PhysCell::Interior(cell_id));
        phys.doors.insert(
            r,
            nvf_play::phys::PosedDoor {
                pose: fnv_phys::RefPose {
                    form_id: r,
                    position: pos,
                    rotation: fnv_world::transform::IDENTITY,
                    scale: 1.0,
                },
                bodies: nvf_play::phys::prepare::DoorBodies {
                    anim: empty_anim.clone(),
                    objects: Vec::new(),
                },
                open_by_default: false,
                shown: Some((false, 0.0)),
                solid: Some(true),
            },
        );
    }
    phys.animated.insert(
        ref_anim_wall,
        nvf_play::phys::PosedGroup {
            pose: fnv_phys::RefPose {
                form_id: ref_anim_wall,
                position: [400.0, 200.0, 0.0],
                rotation: fnv_world::transform::IDENTITY,
                scale: 1.0,
            },
            bodies: nvf_play::phys::prepare::AnimatedBodies {
                anim: empty_anim,
                objects: Vec::new(),
            },
            shown: Some((Some(0), 0.0)),
        },
    );

    let mut last_pose: BTreeMap<u32, NavigationPose> = BTreeMap::new();
    let mut last_doors: BTreeMap<u32, DoorNavPose> = BTreeMap::new();
    let mut cache = OblivionRuntimeNavCache::default();

    nvf_play::script::with_world(rt, &mut sim, |rt| {
        let g = &mut rt.game;
        g.new_game();
        g.player_entered(Some(FormId(cell_id)));

        let mut state = OblivionAiSystemState {
            player_cell_id: cell_id,
            player_space: Some(space),
            ..Default::default()
        };
        state.npcs.insert(
            FormId(actor),
            OblivionNpcAiState {
                form_id: FormId(actor),
                cell_id,
                space: Some(space),
                pos: [80.0, 0.0, 0.0],
                path_waypoints: vec![[220.0, 0.0, 0.0]],
                ..Default::default()
            },
        );

        // Seed initial observer baselines (`last_pose`, `last_doors`).
        sync_dynamic_nav_obstacles_step(
            g,
            &mut phys,
            Some(space),
            Some(&mut cache),
            Some(&mut state),
            &mut last_pose,
            &mut last_doors,
        );

        // 1. Refuse BOTH door A (R2AllowA == 0) and unrelated door B via real OBScript VM.
        assert_eq!(
            dispatch_local_doors_with_state(
                g,
                &mut state,
                [(FormId(actor), FormId(ref_door_a)), (FormId(actor), FormId(ref_door_b))],
            ),
            2
        );
        assert_eq!(g.world.global(FormId(glob_runs_a)).unwrap(), 1.0);
        assert_eq!(g.world.global(FormId(glob_runs_b)).unwrap(), 1.0);
        assert!(state.npcs[&FormId(actor)].refused_doors.contains(&FormId(ref_door_a)));
        assert!(state.npcs[&FormId(actor)].refused_doors.contains(&FormId(ref_door_b)));
        assert!(g.door_gates.contains_key(&(FormId(actor), FormId(ref_door_a))));
        assert!(g.door_gates.contains_key(&(FormId(actor), FormId(ref_door_b))));

        // 2. In ONE SINGLE TICK: change BOTH the unrelated animated wall AND door A's state!
        phys.animated.get_mut(&ref_anim_wall).unwrap().shown = Some((Some(1), 0.25));
        let da = phys.doors.get_mut(&ref_door_a).unwrap();
        da.shown = Some((true, 0.5));
        da.solid = Some(false);

        sync_dynamic_nav_obstacles_step(
            g,
            &mut phys,
            Some(space),
            Some(&mut cache),
            Some(&mut state),
            &mut last_pose,
            &mut last_doors,
        );

        // Door A's refusal AND game.door_gates entry MUST both be cleared (NOT swallowed by
        // `collision_changed`, and NOT skipped by live `None`), while unrelated door B stays refused!
        assert!(
            !state.npcs[&FormId(actor)].refused_doors.contains(&FormId(ref_door_a)),
            "simultaneous animation change must NOT swallow door A's refusal clearing"
        );
        assert!(
            !g.door_gates.contains_key(&(FormId(actor), FormId(ref_door_a))),
            "live observer must also clear door A's per-door gate entry in game.door_gates"
        );
        assert!(
            state.npcs[&FormId(actor)].refused_doors.contains(&FormId(ref_door_b)),
            "unrelated door B's refusal MUST remain preserved"
        );
        assert!(
            g.door_gates.contains_key(&(FormId(actor), FormId(ref_door_b))),
            "unrelated door B's gate MUST remain preserved"
        );

        // 3. Close door A again and grant permission (`R2AllowA = 1`): retry MUST dispatch
        //    EXACTLY ONE VM run and open door A with no permanent exclusion!
        let da = phys.doors.get_mut(&ref_door_a).unwrap();
        da.shown = Some((false, 0.0));
        da.solid = Some(true);
        sync_dynamic_nav_obstacles_step(
            g,
            &mut phys,
            Some(space),
            Some(&mut cache),
            Some(&mut state),
            &mut last_pose,
            &mut last_doors,
        );
        g.world.set_global(FormId(glob_allow_a), 1.0).unwrap();

        let (closed_after, _) = collect_actor_nav_local_doors_with_refusals(
            g,
            FormId(actor),
            &phys,
            &state.npcs[&FormId(actor)].refused_doors,
        );
        assert!(
            closed_after.contains(&ref_door_a),
            "door A must be re-eligible after state transition (no permanent exclusion)"
        );
        assert!(
            !closed_after.contains(&ref_door_b),
            "unrelated door B must stay excluded"
        );
        assert_eq!(
            dispatch_local_doors_with_state(g, &mut state, [(FormId(actor), FormId(ref_door_a))]),
            1
        );
        assert_eq!(
            g.world.global(FormId(glob_runs_a)).unwrap(),
            2.0,
            "retry after state transition + permission must execute exactly 1 new VM dispatch"
        );
        assert!(
            g.world.peek(FormId(ref_door_a)).is_some_and(|s| s.open),
            "door A must now open cleanly"
        );
        assert!(state.npcs[&FormId(actor)].refused_doors.contains(&FormId(ref_door_b)));
    });
}

/// Cycle 3 `R3`: Atomic escort space transition staging & commit:
/// 1. When BOTH source and target spaces are unknown across an exterior cell seam, NEVER infer
///    a cross-door transition from cell ID alone.
/// 2. When distinct spaces ARE confirmed, staging emits `pending_escort_transitions` WITHOUT
///    mutating `cell_id`, `space`, `last_escort_*`, or existing `path_waypoints`.
/// 3. Unavailable destination (`None`) and failed simulation write (`write_sim -> false`) both
///    refuse commit with ZERO AI mutations, and a subsequent retry commits atomically!
#[test]
fn c3_r3_atomic_escort_staging_defers_unknown_spaces_unloaded_dest_and_failed_sim_write() {
    use crate::ai::commit_escort_space_transition;

    // 1. Both source and target spaces unknown across an exterior seam (0x5001 -> 0x5002):
    let mut seam_sys = OblivionAiSystemState {
        player_cell_id: 0x5002,
        player_space: None,
        player_pos: [4120.0, 200.0, 0.0],
        ..Default::default()
    };
    let seam_escort = FormId(0x9901);
    seam_sys.npcs.insert(
        seam_escort,
        OblivionNpcAiState {
            form_id: seam_escort,
            cell_id: 0x5001,
            space: None,
            pos: [4060.0, 200.0, 0.0],
            escort_target: Some(FormId::PLAYER_REF),
            last_escort_cell: Some(0x5001),
            last_escort_space: None,
            path_waypoints: vec![[4090.0, 200.0, 0.0]],
            ..Default::default()
        },
    );
    step_oblivion_ai_state(&mut seam_sys, 0.05);
    assert!(
        seam_sys.pending_escort_transitions.is_empty(),
        "unknown source & target spaces across a cell seam must NEVER infer a cross-door teleport"
    );
    assert_eq!(seam_sys.npcs[&seam_escort].cell_id, 0x5001);
    assert!(!seam_sys.npcs[&seam_escort].needs_door_follow);

    // 2. Confirmed distinct interior spaces (`0x5010 -> 0x5020`): staging MUST NOT mutate
    //    `cell_id`, `space`, `last_escort_*`, or active local route before host commit!
    let src_space = Space::Interior(0x5010);
    let dst_space = Space::Interior(0x5020);
    let mut sys = OblivionAiSystemState {
        player_cell_id: 0x5020,
        player_space: Some(dst_space),
        player_pos: [320.0, 40.0, 0.0],
        ..Default::default()
    };
    let escort_id = FormId(0x9902);
    let orig_route = vec![[100.0, 0.0, 0.0], [180.0, 0.0, 0.0]];
    sys.npcs.insert(
        escort_id,
        OblivionNpcAiState {
            form_id: escort_id,
            cell_id: 0x5010,
            space: Some(src_space),
            pos: [20.0, 0.0, 0.0],
            escort_target: Some(FormId::PLAYER_REF),
            last_escort_cell: Some(0x5010),
            last_escort_space: Some(src_space),
            path_waypoints: orig_route.clone(),
            ..Default::default()
        },
    );

    step_oblivion_ai_state(&mut sys, 0.05);
    let staged = consume_pending_ai_outputs(&mut sys).escort_transitions;
    assert_eq!(staged, vec![(escort_id, 0x5010, 0x5020)]);
    {
        let n = &sys.npcs[&escort_id];
        assert_eq!(n.cell_id, 0x5010, "staging must preserve source cell_id");
        assert_eq!(n.space, Some(src_space), "staging must preserve source space");
        assert_eq!(n.last_escort_space, Some(src_space), "staging must preserve last_escort_space");
        assert_eq!(n.path_waypoints, orig_route, "staging must NOT overwrite local route");
        assert!(n.needs_door_follow);
    }

    // 3. Unavailable destination pose (`None`) refuses commit without calling sim write or mutating AI!
    let mut sim_called = false;
    assert!(!commit_escort_space_transition(
        &mut sys,
        escort_id,
        0x5010,
        0x5020,
        Some(src_space),
        Some(dst_space),
        None,
        |_, _, _| {
            sim_called = true;
            true
        },
    ));
    assert!(!sim_called, "unavailable destination must not invoke sim write");
    assert_eq!(sys.npcs[&escort_id].cell_id, 0x5010);
    assert_eq!(sys.npcs[&escort_id].path_waypoints, orig_route);

    // 4. Failed simulation write (`false`) leaves AI ownership, pose, and route untouched!
    let mut attempts = 0usize;
    assert!(!commit_escort_space_transition(
        &mut sys,
        escort_id,
        0x5010,
        0x5020,
        Some(src_space),
        Some(dst_space),
        Some([320.0, 40.0, 0.0]),
        |_, _, _| {
            attempts += 1;
            false
        },
    ));
    assert_eq!(attempts, 1);
    {
        let n = &sys.npcs[&escort_id];
        assert_eq!(n.cell_id, 0x5010, "failed sim write must keep source cell_id");
        assert_eq!(n.space, Some(src_space), "failed sim write must keep source space");
        assert_eq!(n.pos[0], 20.0 + n.move_speed * 0.05, "failed sim write must keep pre-commit pose");
        assert_eq!(n.path_waypoints, orig_route, "failed sim write must preserve route");
        assert!(n.needs_door_follow, "failed sim write must remain staged for retry");
    }

    // 5. Next tick re-stages cleanly and retry with succeeding sim write commits atomically!
    step_oblivion_ai_state(&mut sys, 0.05);
    let retried = consume_pending_ai_outputs(&mut sys).escort_transitions;
    assert_eq!(retried, vec![(escort_id, 0x5010, 0x5020)]);
    let mut written: Option<(FormId, u32, [f32; 3])> = None;
    assert!(commit_escort_space_transition(
        &mut sys,
        escort_id,
        0x5010,
        0x5020,
        Some(src_space),
        Some(dst_space),
        Some([320.0, 40.0, 0.0]),
        |id, cell, pos| {
            written = Some((id, cell, pos));
            true
        },
    ));
    assert_eq!(written, Some((escort_id, 0x5020, [320.0, 40.0, 0.0])));
    {
        let n = &sys.npcs[&escort_id];
        assert_eq!(n.cell_id, 0x5020);
        assert_eq!(n.space, Some(dst_space));
        assert_eq!(n.last_escort_cell, Some(0x5020));
        assert_eq!(n.last_escort_space, Some(dst_space));
        assert_eq!(n.pos, [320.0, 40.0, 0.0]);
        assert!(!n.needs_door_follow);
        assert!(n.path_waypoints.is_empty());
    }

    // 6. Following tick in the committed destination space emits ZERO duplicate transitions!
    step_oblivion_ai_state(&mut sys, 0.05);
    assert!(consume_pending_ai_outputs(&mut sys).escort_transitions.is_empty());
}

/// Cycle 3 `R4`: A thin `6u` post shifted to lateral offset `+5u` (`y in [2, 8]`, between the
/// old `0` and `+10` rays) or `+10u` MUST prevent `ClassicPgrd` direct-route shortcutting
/// (`ai.rs` <= 220u branch) and force the actor onto the unobstructed detour PGRD path!
#[test]
fn c3_r4_classic_direct_route_rejects_thin_6u_post_at_shifted_offsets_and_detours() {
    let cell = 0x0015_4001u32;
    let space = Space::Interior(cell);
    // Distance from [20, 0, 0] to [140, 0, 0] is 120u (well inside the 220u Classic direct check!).
    // PGRD offers a clear detour via y = -90u around the post at x = 80.
    let grid = make_grid(
        cell,
        &[
            [20.0, 0.0, 0.0],
            [80.0, -90.0, 0.0],
            [140.0, 0.0, 0.0],
        ],
        &[(0, 1), (1, 2)],
    );

    for offset_y in [5.0_f32, -5.0, 10.0, 15.0] {
        let mut phys = fresh_phys();
        assert!(phys.world.add_static_box(1, [80.0, -40.0, -8.0], [260.0, 200.0, 8.0]));
        assert!(phys.world.add_static_box(
            2,
            [80.0, offset_y, 64.0],
            [3.0, 3.0, 64.0],
        ));
        phys.world.update_queries();

        let (route, src) = plan_npc_route_with_mode(
            OblivionNavMode::ClassicPgrd,
            Some(&grid),
            space,
            [20.0, 0.0, 0.0],
            [140.0, 0.0, 0.0],
            Some(&mut phys),
            None,
            &[],
        );
        assert_eq!(src, "classic_pgrd");
        let pts = route.expect("ClassicPgrd must find detour around thin shifted post");
        assert!(
            pts.iter().any(|p| p[1] < -40.0),
            "ClassicPgrd must NOT emit a false-positive direct route through 6u post at y={offset_y}, got {pts:?}"
        );
    }
}

// ===========================================================================
// Cycle 4 Executable Counterexample Regressions (`R1`, `R3`, `R4`)
// ===========================================================================

/// Cycle 4 `R1`: Exact executable counterexample from C3 audit:
/// Synthetic empty interior (NO PGRD!) with virtual exit at `(20, 0, 0)`, rotated `SBSP` box
/// centered at `(200, 0, 0)` with full dims `(100, 100, 200)`, yaw `π/4`, scale `1.5`, and no
/// authored crossing:
/// 1. `PathGrids::route`: `x=40` accepted, inside `x=220` rejected, far outside `x=380` rejected!
/// 2. On a flat physics floor, `pilot::route_for_mode` from `x=380` to `x=20`:
///    - `ClassicPgrd` MUST reject (never straight-lining `[380, 20]` across `y=0`),
///    - `Hybrid` MUST NOT straight-line across `y=0` (every segment must respect `SBSP`),
///    - `RuntimeNavMesh` detours cleanly around the rotated volume!
/// 3. A pair of outside virtual peers `(20, 0, 0)` and `(380, 0, 0)` separated by the rotated
///    volume must NOT auto-interconnect across it!
#[test]
fn c4_r1_empty_interior_virtual_exit_and_outside_peers_reject_cross_box_snaps() {
    use fnv_nav::graph::DoorEdge;
    use fnv_nav::pathgrid::{PathGrids, SubSpaceVolume};
    use fnv_nav::{NavGraph, PathParams, Place};

    let int_space = Space::Interior(0x0016_1001);
    let ext_space = Space::Interior(0x0016_1002);
    let ext_space_b = Space::Interior(0x0016_1003);

    let mut grid = PathGrids::assemble(
        BTreeMap::from([
            (0x0016_1002, make_grid(0x0016_1002, &[[0.0, 0.0, 0.0], [100.0, 0.0, 0.0]], &[(0, 1)])),
            (0x0016_1003, make_grid(0x0016_1003, &[[0.0, 0.0, 0.0], [100.0, 0.0, 0.0]], &[(0, 1)])),
        ]),
        |cell| Some(Space::Interior(cell)),
    );
    let vol = SubSpaceVolume::from_placement(
        0x7710,
        int_space,
        [200.0, 0.0, 0.0],
        [100.0, 100.0, 200.0],
        [0.0, 0.0, std::f32::consts::FRAC_PI_4],
        1.5,
    );
    grid.add_subspace(vol);

    let exit_pos = Place { space: int_space, pos: [20.0, 0.0, 0.0] };
    let ext_goal = Place { space: ext_space, pos: [0.0, 0.0, 0.0] };
    grid.connect(
        exit_pos,
        ext_goal,
        DoorEdge {
            door: 0x9101,
            to_door: 0x9102,
            arrival: ext_goal.pos,
            arrival_heading: 0.0,
            door_at: Some(exit_pos.pos),
            to: 0,
        },
    );

    let nav = NavGraph::default();
    let params = PathParams { opens_doors: true, ..Default::default() };

    // 1. Direct PathGrids::route controls: x=40 accepted, x=220 (inside) rejected, x=380 (far outside) rejected!
    assert!(
        grid.route(Place { space: int_space, pos: [40.0, 0.0, 0.0] }, ext_goal, &params, &nav).is_ok(),
        "x=40 on same unobstructed side of rotated SBSP must reach virtual exit at x=20"
    );
    assert!(
        grid.route(Place { space: int_space, pos: [220.0, 0.0, 0.0] }, ext_goal, &params, &nav).is_err(),
        "x=220 inside rotated SBSP must be rejected"
    );
    assert!(
        grid.route(Place { space: int_space, pos: [380.0, 0.0, 0.0] }, ext_goal, &params, &nav).is_err(),
        "x=380 on opposite side of rotated SBSP must NOT snap straight across box to x=20"
    );

    // 2. Flat physics floor: pilot::route_for_mode from x=380 to x=20 across ALL THREE modes!
    let mut phys = fresh_phys();
    assert!(phys.world.add_static_box(1, [200.0, 0.0, -8.0], [500.0, 400.0, 8.0]));
    phys.world.update_queries();
    let mut cache = OblivionRuntimeNavCache::default();
    let from_380 = Place { space: int_space, pos: [380.0, 0.0, 0.0] };

    assert!(
        route_for_mode(
            OblivionNavMode::ClassicPgrd,
            &grid,
            from_380,
            exit_pos,
            &params,
            &nav,
            &mut phys,
            Some(&mut cache),
            &[],
        )
        .is_err(),
        "ClassicPgrd must NOT straight-line x=380 -> x=20 across the rotated SBSP box"
    );

    for mode in [OblivionNavMode::Hybrid, OblivionNavMode::RuntimeNavMesh] {
        let (path, _src) = route_for_mode(
            mode,
            &grid,
            from_380,
            exit_pos,
            &params,
            &nav,
            &mut phys,
            Some(&mut cache),
            &[],
        )
        .unwrap_or_else(|e| panic!("mode {mode:?} should detour around rotated SBSP on open floor: {e:?}"));
        let pts = &path.legs[0].points;
        assert!(
            pts.len() >= 3 && pts.iter().any(|p| p[1].abs() > 60.0),
            "mode {mode:?} must detour around rotated SBSP (never straight-lining y=0), got {pts:?}"
        );
        for seg in pts.windows(2) {
            assert!(
                PathGrids::segment_respects_subspaces(&[vol], seg[0], seg[1]),
                "mode {mode:?} segment {:?} -> {:?} illegally cut through rotated SBSP box!",
                seg[0],
                seg[1]
            );
        }
    }

    // 3. Pair of outside virtual peers separated by the rotated volume (`(20, 0, 0)` and `(380, 0, 0)`):
    //    MUST NOT auto-interconnect across the box!
    let ext_goal_b = Place { space: ext_space_b, pos: [0.0, 0.0, 0.0] };
    grid.connect(
        from_380,
        ext_goal_b,
        DoorEdge {
            door: 0x9103,
            to_door: 0x9104,
            arrival: ext_goal_b.pos,
            arrival_heading: 0.0,
            door_at: Some(from_380.pos),
            to: 0,
        },
    );
    assert!(
        grid.route(from_380, ext_goal, &params, &nav).is_err(),
        "outside virtual peers at x=380 and x=20 separated by rotated SBSP must NOT auto-link"
    );
    assert!(
        route_for_mode(
            OblivionNavMode::ClassicPgrd,
            &grid,
            from_380,
            exit_pos,
            &params,
            &nav,
            &mut phys,
            Some(&mut cache),
            &[],
        )
        .is_err(),
        "ClassicPgrd must STILL reject direct peer traversal across rotated SBSP"
    );
}

/// Cycle 4 `R3`: Asymmetric two-tick unknown-source sequence from C3 audit:
/// Tick 1: escort in cell `100` with `space = None` observes target in `Interior(200)` ->
/// returns `None` WITHOUT polluting `last_escort_space` with `Interior(200)`!
/// Tick 2: actual source `Interior(100)` arrives -> distinct-space transition `(100, 200)`
/// fires cleanly and reaches `commit_escort_space_transition` (even if stale `last_escort_space`
/// disagreed with confirmed `npc.space`)!
#[test]
fn c4_r3_asymmetric_unknown_source_preserves_history_and_fires_when_source_arrives() {
    use crate::ai::commit_escort_space_transition;

    let src_space = Space::Interior(100);
    let dst_space = Space::Interior(200);
    let escort_id = FormId(0x9910);

    // Direct two-tick helper check matching C3 audit reproduction:
    let mut npc = OblivionNpcAiState {
        form_id: escort_id,
        cell_id: 100,
        space: None,
        escort_target: Some(FormId::PLAYER_REF),
        last_escort_cell: None,
        last_escort_space: None,
        ..Default::default()
    };
    // Tick 1: source unknown, target = Interior(200) -> MUST defer without polluting history!
    assert_eq!(
        update_escort_cross_door_in_space(&mut npc, Some(dst_space), 200),
        None
    );
    assert_eq!(
        npc.last_escort_space, None,
        "unknown source must NOT pollute last_escort_space with target's space"
    );
    assert!(!npc.needs_door_follow);

    // Tick 2: actual source Interior(100) arrives -> distinct-space transition MUST fire!
    npc.space = Some(src_space);
    assert_eq!(
        update_escort_cross_door_in_space(&mut npc, Some(dst_space), 200),
        Some((100, 200)),
        "once actual source Interior(100) arrives, transition to Interior(200) must fire"
    );
    assert!(npc.needs_door_follow);

    // Even if stale history already held Interior(200) while confirmed npc.space is Interior(100),
    // confirmed actor metadata MUST take precedence over stale history!
    npc.last_escort_space = Some(dst_space);
    npc.needs_door_follow = false;
    assert_eq!(
        update_escort_cross_door_in_space(&mut npc, Some(dst_space), 200),
        Some((100, 200)),
        "confirmed npc.space must always take priority over stale last_escort_space"
    );

    // End-to-end two-tick simulation + atomic commit:
    let mut sys = OblivionAiSystemState {
        player_cell_id: 200,
        player_space: Some(dst_space),
        player_pos: [300.0, 50.0, 0.0],
        ..Default::default()
    };
    sys.npcs.insert(
        escort_id,
        OblivionNpcAiState {
            form_id: escort_id,
            cell_id: 100,
            space: None,
            pos: [10.0, 0.0, 0.0],
            escort_target: Some(FormId::PLAYER_REF),
            ..Default::default()
        },
    );
    step_oblivion_ai_state(&mut sys, 0.05);
    assert!(consume_pending_ai_outputs(&mut sys).escort_transitions.is_empty());
    assert_eq!(sys.npcs[&escort_id].last_escort_space, None);

    // Now confirmed source metadata arrives on Tick 2 -> stages & commits atomically!
    sys.npcs.get_mut(&escort_id).unwrap().space = Some(src_space);
    step_oblivion_ai_state(&mut sys, 0.05);
    let staged = consume_pending_ai_outputs(&mut sys).escort_transitions;
    assert_eq!(staged, vec![(escort_id, 100, 200)]);
    assert!(commit_escort_space_transition(
        &mut sys,
        escort_id,
        100,
        200,
        Some(src_space),
        Some(dst_space),
        Some([300.0, 50.0, 0.0]),
        |_, _, _| true,
    ));
    assert_eq!(sys.npcs[&escort_id].cell_id, 200);
    assert_eq!(sys.npcs[&escort_id].space, Some(dst_space));
}

/// Cycle 4 `R4`: Exact ungridded (`grid = None`) Classic direct fallback counterexample:
/// Floor + `(20, 0, 0) -> (140, 0, 0)` + thin `6u` post `(3, 3, 64)` at `(80, y, 64)`:
/// `plan_npc_route_with_mode(ClassicPgrd, None, ...)` MUST reject at `y = +5, -5, +15`
/// and accept the direct 1-point goal when clear at `y = +50`!
#[test]
fn c4_r4_ungridded_classic_direct_fallback_uses_swept_capsule_los() {
    let cell = 0x0016_4001u32;
    let space = Space::Interior(cell);

    for blocked_y in [5.0_f32, -5.0, 15.0] {
        let mut phys = fresh_phys();
        assert!(phys.world.add_static_box(1, [80.0, 0.0, -8.0], [260.0, 200.0, 8.0]));
        assert!(phys.world.add_static_box(2, [80.0, blocked_y, 64.0], [3.0, 3.0, 64.0]));
        phys.world.update_queries();

        let (route, src) = plan_npc_route_with_mode(
            OblivionNavMode::ClassicPgrd,
            None,
            space,
            [20.0, 0.0, 0.0],
            [140.0, 0.0, 0.0],
            Some(&mut phys),
            None,
            &[],
        );
        assert_eq!(src, "classic_pgrd");
        assert!(
            route.is_none(),
            "ungridded ClassicPgrd direct fallback must reject 6u post at y={blocked_y}, got {route:?}"
        );
    }

    // Clear control with post moved to y = 50 (well outside the 22u capsule + 3u half-width):
    let mut phys_clear = fresh_phys();
    assert!(phys_clear.world.add_static_box(1, [80.0, 0.0, -8.0], [260.0, 200.0, 8.0]));
    assert!(phys_clear.world.add_static_box(2, [80.0, 50.0, 64.0], [3.0, 3.0, 64.0]));
    phys_clear.world.update_queries();

    let (clear_route, clear_src) = plan_npc_route_with_mode(
        OblivionNavMode::ClassicPgrd,
        None,
        space,
        [20.0, 0.0, 0.0],
        [140.0, 0.0, 0.0],
        Some(&mut phys_clear),
        None,
        &[],
    );
    assert_eq!(clear_src, "classic_pgrd");
    assert_eq!(
        clear_route,
        Some(vec![[140.0, 0.0, 0.0]]),
        "ungridded ClassicPgrd direct fallback must accept unobstructed corridor at y=50"
    );
}

/// Cycle 5 `R4` live shared-graph regression (`B86-PATHING-3MODES-C4-AUDIT.md`):
/// Exercises the exact live `step_scripted_ai_with_world_nav` consumer in an ungridded
/// loaded interior (`grid == None`) both WITHOUT (`None`) and WITH (`Some(&world_grids)`)
/// a shared `PathGrids` containing a synthetic `XTEL` virtual exit at `x=20` and `x=10`:
/// 1. At `y = +5, -5, +15`, a thin `6u` post blocks `(20, 0, 0) -> (140, 0, 0)`: BOTH
///    `None` and `Some(&world_grids)` (exit at `x=20` AND exit at `x=10` over 20 ticks)
///    MUST reject the blocked virtual-anchor shortcut without stalling at `x=55`!
/// 2. At `y = +50`, BOTH `None` and `Some(&world_grids)` complete the unobstructed approach!
/// 3. When a genuinely clear virtual-anchor detour exists around the post (`(20,0,0) ->
///    (80,-90,0) -> (140,0,0)`), `Some(&world_grids)` preserves the clear detour and
///    navigates around the post cleanly!
#[test]
fn c5_r4_ungridded_classic_shared_world_graph_validates_virtual_fallback_segments() {
    use fnv_nav::graph::DoorEdge;

    let int_cell = 99u32;
    let ext_cell = 101u32;
    let int_space = Space::Interior(int_cell);
    let ext_space = Space::Interior(ext_cell);
    let actor = FormId(0x0017_0001);

    let build_world_grid = |exits: &[[f32; 3]]| -> PathGrids {
        let mut wg = PathGrids::assemble(
            BTreeMap::from([(
                ext_cell,
                make_grid(ext_cell, &[[0.0, 0.0, 0.0], [100.0, 0.0, 0.0]], &[(0, 1)]),
            )]),
            |cell| Some(Space::Interior(cell)),
        );
        for (idx, &pos) in exits.iter().enumerate() {
            let door_id = 0x9500 + (idx as u32) * 2;
            wg.connect(
                Place { space: int_space, pos },
                Place { space: ext_space, pos: [0.0, 0.0, 0.0] },
                DoorEdge {
                    door: door_id,
                    to_door: door_id + 1,
                    arrival: [0.0, 0.0, 0.0],
                    arrival_heading: 0.0,
                    door_at: Some(pos),
                    to: 0,
                },
            );
        }
        wg
    };

    let make_state = || -> OblivionAiSystemState {
        let mut state = OblivionAiSystemState {
            player_cell_id: int_cell,
            player_space: Some(int_space),
            player_pos: [-200.0, 0.0, 0.0],
            ..Default::default()
        };
        let mut npc = OblivionNpcAiState {
            form_id: actor,
            cell_id: int_cell,
            space: Some(int_space),
            pos: [20.0, 0.0, 0.0],
            move_speed: 140.0,
            ..Default::default()
        };
        apply_authoritative_game_sync(
            &mut npc,
            Some(FormId(0x0017_0100)),
            Some(OblivionPackageType::Travel),
            None,
            Some(int_cell),
            Some([140.0, 0.0, 0.0]),
            None,
        );
        state.npcs.insert(actor, npc);
        state
    };

    let wg_x20 = build_world_grid(&[[20.0, 0.0, 0.0]]);
    let wg_x10 = build_world_grid(&[[10.0, 0.0, 0.0]]);

    // 1. Blocked post at y = +5, -5, +15: NONE, exit@x=20, and exit@x=10 must all reject
    //    the blocked virtual-anchor shortcut and stay cleanly at x=20 without stalling at x=55!
    for blocked_y in [5.0_f32, -5.0, 15.0] {
        for (label, wg) in [
            ("none", None),
            ("world_grid_exit_x20", Some(&wg_x20)),
            ("world_grid_exit_x10", Some(&wg_x10)),
        ] {
            let mut phys = fresh_phys();
            assert!(phys.world.add_static_box(1, [80.0, 0.0, -8.0], [260.0, 200.0, 8.0]));
            assert!(phys.world.add_static_box(2, [80.0, blocked_y, 64.0], [3.0, 3.0, 64.0]));
            phys.world.update_queries();

            let mut state = make_state();
            for _ in 0..20 {
                step_scripted_ai_with_world_nav(
                    &mut state,
                    0.05,
                    |_| (false, false),
                    OblivionNavMode::ClassicPgrd,
                    int_space,
                    wg,
                    Some(&mut phys),
                    None,
                    |_| &[],
                    |_| &[],
                    |_| &[],
                );
            }
            let npc = &state.npcs[&actor];
            assert!(
                npc.path_waypoints.is_empty(),
                "{label} (y={blocked_y}) must reject blocked virtual-anchor fallback, got waypoints {:?}",
                npc.path_waypoints
            );
            assert!(
                (npc.pos[0] - 20.0).abs() < 1e-3,
                "{label} (y={blocked_y}) must NOT advance/stall into post at x=55, got pos {:?}",
                npc.pos
            );
        }
    }

    // 2. Unobstructed post at y = +50: BOTH None and Some(&world_grids) complete the approach!
    for (label, wg) in [("none", None), ("world_grid_exit_x10", Some(&wg_x10))] {
        let mut phys = fresh_phys();
        assert!(phys.world.add_static_box(1, [80.0, 0.0, -8.0], [260.0, 200.0, 8.0]));
        assert!(phys.world.add_static_box(2, [80.0, 50.0, 64.0], [3.0, 3.0, 64.0]));
        phys.world.update_queries();

        let mut state = make_state();
        for _ in 0..30 {
            step_scripted_ai_with_world_nav(
                &mut state,
                0.05,
                |_| (false, false),
                OblivionNavMode::ClassicPgrd,
                int_space,
                wg,
                Some(&mut phys),
                None,
                |_| &[],
                |_| &[],
                |_| &[],
            );
        }
        let npc = &state.npcs[&actor];
        assert!(
            npc.path_waypoints.is_empty(),
            "{label} (y=50) should complete approach with no remaining waypoints, got {:?}",
            npc.path_waypoints
        );
        assert!(
            (npc.pos[0] - 140.0).hypot(npc.pos[1]) <= 48.0,
            "{label} (y=50) should reach goal [140, 0, 0], got {:?}",
            npc.pos
        );
    }

    // 3. Genuinely clear multi-anchor detour around the blocked post (`y = +5`):
    //    virtual anchors at (20, 0, 0), (80, -90, 0), and (140, 0, 0) interconnect cleanly;
    //    the blocked direct chord (20,0,0)->(140,0,0) is rejected while the clear detour via
    //    (80, -90, 0) is accepted and completes cleanly!
    let wg_detour = build_world_grid(&[[20.0, 0.0, 0.0], [80.0, -90.0, 0.0], [140.0, 0.0, 0.0]]);
    let mut phys_detour = fresh_phys();
    assert!(phys_detour.world.add_static_box(1, [80.0, -40.0, -8.0], [260.0, 200.0, 8.0]));
    assert!(phys_detour.world.add_static_box(2, [80.0, 5.0, 64.0], [3.0, 3.0, 64.0]));
    phys_detour.world.update_queries();

    let mut state_detour = make_state();
    let mut min_y = 0.0_f32;
    for _ in 0..60 {
        step_scripted_ai_with_world_nav(
            &mut state_detour,
            0.05,
            |_| (false, false),
            OblivionNavMode::ClassicPgrd,
            int_space,
            Some(&wg_detour),
            Some(&mut phys_detour),
            None,
            |_| &[],
            |_| &[],
            |_| &[],
        );
        min_y = min_y.min(state_detour.npcs[&actor].pos[1]);
    }
    let npc_detour = &state_detour.npcs[&actor];
    assert!(
        min_y < -40.0,
        "genuinely clear virtual-anchor detour must route around the post via y=-90, min_y={min_y}"
    );
    assert!(
        (npc_detour.pos[0] - 140.0).hypot(npc_detour.pos[1]) <= 48.0,
        "clear virtual-anchor detour must reach goal [140, 0, 0], got {:?}",
        npc_detour.pos
    );
}

// ===========================================================================
// B86 Live GPU Pathfinding Blocker Regressions (`P0-1`, `P0-2`, `P0-3`, `P1-4`)
// ===========================================================================

/// `P0-1` regression:
/// 1. An interior sealed by a refused locked door whose exterior exit leads into a large
///    worldspace with 120 scattered exterior load doors MUST terminate cleanly in bounded
///    time across ALL 3 modes, with `total_bakes == 0` in `ClassicPgrd` (never baking a
///    RuntimeNavMesh in Classic mode) and `total_bakes <= 1` in `Hybrid`/`RuntimeNavMesh`
///    (reusing caller `nav_cache` with zero throwaway double-bakes!).
/// 2. `splice_stuck_detour_for_mode(ClassicPgrd, ...)` is strictly a no-op with zero bakes.
/// 3. A valid 2-hop Guardhouse-style portal bypass around a refused exterior courtyard
///    barrier STILL succeeds across all 3 modes, AND `Hybrid` splices a rubble-free leg 0
///    around courtyard rubble without double-baking!
#[test]
fn p0_1_refused_door_bounds_large_exterior_bypass_zero_classic_bakes_and_preserves_valid_detour() {
    use fnv_nav::graph::DoorEdge;

    // Part A: Sealed interior + 120-door exterior worldspace fanout (Lake Arrius class)
    let int_cell = 0x0020_0001u32;
    let world_id = 0x0020_0060u32;
    let int_space = Space::Interior(int_cell);
    let ext_space = Space::World(world_id);
    let refused_door = 0x0020_9001u32;

    let mut phys = fresh_phys();
    assert!(phys.world.add_static_box(1, [200.0, 0.0, -8.0], [320.0, 180.0, 8.0]));
    // Full dividing wall at x=160 with locked door `refused_door` sealing the corridor
    assert!(phys.world.add_static_box(2, [160.0, -110.0, 80.0], [10.0, 70.0, 80.0]));
    assert!(phys.world.add_static_box(3, [160.0, 110.0, 80.0], [10.0, 70.0, 80.0]));
    assert!(phys.world.add_static_box(refused_door, [160.0, 0.0, 64.0], [8.0, 44.0, 64.0]));
    phys.world.update_queries();

    // Build exterior PGRD grid with 120 nodes across Tamriel-like distances
    let mut ext_pts = Vec::with_capacity(121);
    let mut ext_edges: Vec<(u16, u16)> = Vec::with_capacity(120);
    ext_pts.push([0.0, 0.0, 0.0]);
    for i in 1..=120usize {
        let angle = (i as f32) * 0.41;
        let radius = 800.0 + (i as f32) * 450.0;
        ext_pts.push([angle.cos() * radius, angle.sin() * radius, 0.0]);
        ext_edges.push((0u16, i as u16));
    }
    let ext_cell = 0x0020_0100u32;
    let int_pg = make_grid(
        int_cell,
        &[[20.0, 0.0, 0.0], [80.0, 0.0, 0.0], [260.0, 0.0, 0.0]],
        &[(0, 1), (1, 2)],
    );
    let ext_pg = make_grid(ext_cell, &ext_pts, &ext_edges);
    let mut grids = PathGrids::assemble(
        BTreeMap::from([(int_cell, int_pg), (ext_cell, ext_pg)]),
        |c| {
            if c == int_cell {
                Some(int_space)
            } else {
                Some(ext_space)
            }
        },
    );
    // Connect interior entrance (20, 0, 0) <-> exterior (0, 0, 0)
    grids.connect(
        Place { space: int_space, pos: [20.0, 0.0, 0.0] },
        Place { space: ext_space, pos: [0.0, 0.0, 0.0] },
        DoorEdge {
            door: 0x0020_8001,
            to_door: 0x0020_8002,
            arrival: [0.0, 0.0, 0.0],
            arrival_heading: 0.0,
            door_at: Some([20.0, 0.0, 0.0]),
            to: 0,
        },
    );
    // Connect 120 unrelated exterior doors to 120 dead-end shacks (simulating Cyrodiil fanout)
    for i in 1..=120u32 {
        let shack_space = Space::Interior(0x0021_0000 + i);
        let p = ext_pts[i as usize];
        grids.connect(
            Place { space: ext_space, pos: p },
            Place { space: shack_space, pos: [0.0, 0.0, 0.0] },
            DoorEdge {
                door: 0x0022_0000 + i * 2,
                to_door: 0x0022_0000 + i * 2 + 1,
                arrival: [0.0, 0.0, 0.0],
                arrival_heading: 0.0,
                door_at: Some(p),
                to: 0,
            },
        );
    }

    let nav = NavGraph::default();
    let mut params = PathParams { opens_doors: true, ..Default::default() };
    params.refused_doors.push(refused_door);
    let from = Place { space: int_space, pos: [80.0, 0.0, 0.0] };
    let goal = Place { space: int_space, pos: [260.0, 0.0, 0.0] };

    // ClassicPgrd: ZERO navmesh bakes and fast bounded failure!
    let mut classic_cache = OblivionRuntimeNavCache::default();
    let t_classic = std::time::Instant::now();
    let classic_res = route_for_mode(
        OblivionNavMode::ClassicPgrd,
        &grids,
        from,
        goal,
        &params,
        &nav,
        &mut phys,
        Some(&mut classic_cache),
        &[],
    );
    assert!(classic_res.is_err(), "sealed refused door with no bypass must fail cleanly");
    assert_eq!(
        classic_cache.total_bakes, 0,
        "ClassicPgrd must NEVER bake a RuntimeNavMesh on refused-door replanning"
    );
    assert!(
        t_classic.elapsed().as_millis() < 1_000,
        "ClassicPgrd bypass search over 120 exterior doors must terminate fast"
    );

    // Stuck-detour helper in ClassicPgrd is strictly a no-op with zero bakes:
    let mut follower = fnv_nav::Follower::new(fnv_nav::Path {
        legs: vec![fnv_nav::Leg {
            space: int_space,
            points: vec![[80.0, 0.0, 0.0], [260.0, 0.0, 0.0]],
            corridor: Vec::new(),
            door: None,
            door_stops: Vec::new(),
            hops: Vec::new(),
        }],
        length: 180.0,
        expanded: 1,
        start_snap: 0.0,
        goal_snap: 0.0,
    });
    assert!(
        !crate::pilot::splice_stuck_detour_for_mode(
            OblivionNavMode::ClassicPgrd,
            &mut follower,
            [80.0, 0.0, 0.0],
            &mut phys,
            &[],
        ),
        "splice_stuck_detour_for_mode must be a no-op in ClassicPgrd"
    );

    // Hybrid & RuntimeNavMesh: reuse single caller bake (`total_bakes <= 1`) and finish fast!
    let mut shared_cache = OblivionRuntimeNavCache::default();
    for mode in [OblivionNavMode::Hybrid, OblivionNavMode::RuntimeNavMesh] {
        let t = std::time::Instant::now();
        let res = route_for_mode(
            mode,
            &grids,
            from,
            goal,
            &params,
            &nav,
            &mut phys,
            Some(&mut shared_cache),
            &[],
        );
        assert!(res.is_err(), "{mode:?}: sealed door with no bypass must fail cleanly");
        assert!(
            shared_cache.total_bakes <= 1,
            "{mode:?} must reuse caller nav_cache without throwaway double-bakes (got {})",
            shared_cache.total_bakes
        );
        assert!(
            t.elapsed().as_millis() < 2_500,
            "{mode:?} bypass search must finish in bounded time"
        );
    }

    // Part B: Valid 2-hop Guardhouse bypass around a refused exterior gate WITH courtyard rubble
    // blocking the straight line to the Guardhouse door (`MS49` class)!
    let court_cell = 0x0020_0200u32;
    let guard_cell = 0x0020_0201u32;
    let court_space = Space::World(0x0020_0260);
    let guard_space = Space::Interior(guard_cell);
    let gate_barrier = 0x0020_9010u32;

    let mut court_phys = fresh_phys();
    // Courtyard slab covering x in [-100, 620], y in [-260, 260]
    assert!(court_phys.world.add_static_box(1, [260.0, 0.0, -8.0], [380.0, 280.0, 8.0]));
    // Sealed portcullis wall at x=300 spanning full Y (gate_barrier at y=0)
    assert!(court_phys.world.add_static_box(2, [300.0, -160.0, 80.0], [10.0, 120.0, 80.0]));
    assert!(court_phys.world.add_static_box(3, [300.0, 160.0, 80.0], [10.0, 120.0, 80.0]));
    assert!(court_phys.world.add_static_box(gate_barrier, [300.0, 0.0, 64.0], [8.0, 44.0, 64.0]));
    // Courtyard rubble mound sitting directly between start (80, 0) and Guardhouse door (220, 180)
    assert!(court_phys.world.add_static_box(4, [150.0, 90.0, 40.0], [36.0, 36.0, 40.0]));
    court_phys.world.update_queries();

    let court_pg = make_grid(
        court_cell,
        &[
            [80.0, 0.0, 0.0],
            [220.0, 180.0, 0.0], // Guardhouse entry door
            [420.0, 180.0, 0.0], // Guardhouse exit door behind portcullis
            [480.0, 0.0, 0.0],   // Courtyard goal behind portcullis
        ],
        &[(0, 3), (0, 1), (2, 3)],
    );
    let guard_pg = make_grid(
        guard_cell,
        &[[0.0, 0.0, 0.0], [200.0, 0.0, 0.0]],
        &[(0, 1)],
    );
    let mut court_grids = PathGrids::assemble(
        BTreeMap::from([(court_cell, court_pg), (guard_cell, guard_pg)]),
        |c| {
            if c == court_cell {
                Some(court_space)
            } else {
                Some(guard_space)
            }
        },
    );
    court_grids.connect(
        Place { space: court_space, pos: [220.0, 180.0, 0.0] },
        Place { space: guard_space, pos: [0.0, 0.0, 0.0] },
        DoorEdge {
            door: 0x0020_9101,
            to_door: 0x0020_9102,
            arrival: [0.0, 0.0, 0.0],
            arrival_heading: 0.0,
            door_at: Some([220.0, 180.0, 0.0]),
            to: 0,
        },
    );
    court_grids.connect(
        Place { space: guard_space, pos: [200.0, 0.0, 0.0] },
        Place { space: court_space, pos: [420.0, 180.0, 0.0] },
        DoorEdge {
            door: 0x0020_9103,
            to_door: 0x0020_9104,
            arrival: [420.0, 180.0, 0.0],
            arrival_heading: 0.0,
            door_at: Some([200.0, 0.0, 0.0]),
            to: 0,
        },
    );

    let mut court_params = PathParams { opens_doors: true, ..Default::default() };
    court_params.refused_doors.push(gate_barrier);
    let court_from = Place { space: court_space, pos: [80.0, 0.0, 0.0] };
    let court_goal = Place { space: court_space, pos: [480.0, 0.0, 0.0] };

    // ClassicPgrd finds the 3-leg Guardhouse bypass with ZERO navmesh bakes:
    let mut c_cache = OblivionRuntimeNavCache::default();
    let (c_path, _) = route_for_mode(
        OblivionNavMode::ClassicPgrd,
        &court_grids,
        court_from,
        court_goal,
        &court_params,
        &nav,
        &mut court_phys,
        Some(&mut c_cache),
        &[],
    )
    .expect("ClassicPgrd must still find valid 2-hop Guardhouse bypass");
    assert_eq!(c_path.legs.len(), 3);
    assert_eq!(c_cache.total_bakes, 0);

    // Hybrid finds the 3-leg Guardhouse bypass AND splices a rubble-free leg 0 around mound #4!
    let mut h_cache = OblivionRuntimeNavCache::default();
    let (h_path, _) = route_for_mode(
        OblivionNavMode::Hybrid,
        &court_grids,
        court_from,
        court_goal,
        &court_params,
        &nav,
        &mut court_phys,
        Some(&mut h_cache),
        &[],
    )
    .expect("Hybrid must find 2-hop Guardhouse bypass with rubble-free leg 0");
    assert_eq!(h_path.legs.len(), 3);
    assert_eq!(h_cache.total_bakes, 1, "Hybrid bypass must reuse a single bake (0 double-bakes)");
    assert!(
        h_path.legs[0].points.len() >= 3,
        "Hybrid bypass leg 0 must splice a rubble detour instead of a 2-pt wall-cutting chord: {:?}",
        h_path.legs[0].points
    );
    for seg in h_path.legs[0].points.windows(2) {
        assert!(
            crate::steering::capsule_corridor_clear(&mut court_phys, seg[0], seg[1], 21.0, 128.0, &[]),
            "Hybrid spliced bypass leg 0 segment {:?} -> {:?} must clear courtyard rubble",
            seg[0],
            seg[1]
        );
    }
}

/// `P0-2` regression (`MQ01` `0x000178C4` mid-air combat/package interruption + elevated
/// landing recovery + strict `SBSP` negative control):
/// 1. An actor descending a vertical drop shaft (`z = 120 -> 0`) interrupted halfway down
///    (`z = 60`) by BOTH hostile player detection AND a package switch (including dropping
///    `ALLOW_FALLS`) MUST finish landing on solid ground (`z ~ 0`) in BOTH `ClassicPgrd`
///    and `Hybrid` rather than freezing mid-air forever!
/// 2. An actor suspended in mid-air (`z = 95`, `active_drop = None`) recovers smoothly down
///    to solid floor `z = 0`, EXCEPT when an isolated `SBSP` volume separates it from the
///    lower floor (negative control).
/// 3. An actor standing on an ungridded elevated balcony (`z = 100`) above floor PGRD nodes
///    (`z = 0`) with `allow_falls = true` routes down via verified ledge drop to its target,
///    while `allow_falls = false` OR an `SBSP` boundary strictly blocks the drop!
#[test]
fn p0_2_midair_drop_survives_combat_and_package_switch_and_elevated_ledge_recovers_respecting_sbsp() {
    let cell = 0x0020_0301u32;
    let space = Space::Interior(cell);
    let actor = FormId(0x0020_3001);

    // 1. Mid-air active_drop interrupted by hostile player detection + package switch!
    for mode in [OblivionNavMode::ClassicPgrd, OblivionNavMode::Hybrid] {
        let mut phys = fresh_phys();
        // Lower solid floor at z=0, plus elevated landing lip offset to x in [-160..-60] at z=120
        assert!(phys.world.add_static_box(1, [0.0, 0.0, -8.0], [360.0, 360.0, 8.0]));
        assert!(phys.world.add_static_box(2, [-120.0, 0.0, 114.0], [60.0, 80.0, 6.0]));
        phys.world.update_queries();

        let grid = make_grid(
            cell,
            &[[0.0, 0.0, 0.0], [180.0, 0.0, 0.0]],
            &[(0, 1)],
        );
        let mut state = OblivionAiSystemState {
            player_cell_id: cell,
            player_space: Some(space),
            // Player stands inside HOSTILE_DETECT_RANGE (`220u < 768u`) on the lower floor!
            player_pos: [220.0, 0.0, 0.0],
            ..Default::default()
        };
        state.pathgrids.insert(cell, grid);
        let drop_edge = ([-65.0, 0.0, 120.0], [0.0, 0.0, 0.0]);
        let mut npc = OblivionNpcAiState {
            form_id: actor,
            cell_id: cell,
            space: Some(space),
            // Already mid-air halfway down the vertical drop shaft (`z = 60`!)
            pos: [0.0, 0.0, 60.0],
            move_speed: 140.0,
            aggression: 100,
            confidence: 100,
            allow_falls: true,
            active_drop: Some(drop_edge),
            planned_drops: vec![drop_edge],
            path_waypoints: vec![drop_edge.0, drop_edge.1],
            waypoint_idx: 1,
            ..Default::default()
        };
        // Simulate mid-descent authoritative package switch that clears `allow_falls`!
        apply_authoritative_game_sync(
            &mut npc,
            Some(FormId(0x0020_3100)),
            Some(OblivionPackageType::Travel),
            None,
            Some(cell),
            Some([180.0, 0.0, 0.0]),
            None,
        );
        npc.allow_falls = false;
        assert_eq!(
            npc.active_drop,
            Some(drop_edge),
            "{mode:?}: mid-air package change must NOT orphan active_drop"
        );
        state.npcs.insert(actor, npc);

        for _ in 0..40 {
            step_scripted_ai_with_world_nav(
                &mut state,
                0.05,
                |_| (false, true),
                mode,
                space,
                None,
                Some(&mut phys),
                None,
                |_| &[],
                |_| &[],
                |_| &[],
            );
        }
        let n = &state.npcs[&actor];
        assert!(
            n.pos[2].abs() <= 4.0,
            "{mode:?}: mid-air actor interrupted by combat + package switch must land on lower floor z=0, got {:?}",
            n.pos
        );
        assert!(
            n.active_drop.is_none(),
            "{mode:?}: active_drop must clear cleanly after landing"
        );
        assert!(
            n.pos[0] > 40.0,
            "{mode:?}: after landing, hostile actor must resume pursuing player on solid ground, got {:?}",
            n.pos
        );
    }

    // 2. Airborne suspension (`active_drop = None`, `z = 95`) + isolated `SBSP` negative control!
    {
        let mut phys = fresh_phys();
        assert!(phys.world.add_static_box(1, [0.0, 0.0, -8.0], [300.0, 300.0, 8.0]));
        phys.world.update_queries();

        let landing = crate::locomotion::find_airborne_landing_z(
            &mut phys,
            [0.0, 0.0, 95.0],
            22.0,
            128.0,
            320.0,
            &[],
            &[],
        );
        assert!(
            landing.is_some_and(|z| z.abs() <= 2.0),
            "suspended airborne actor 95u above clear floor must find z=0 landing, got {landing:?}"
        );

        // SBSP negative control: an isolated SBSP volume enclosing the elevated actor blocks
        // crossing down to the floor outside the SBSP!
        let upper_sbsp = fnv_nav::pathgrid::SubSpaceVolume::from_placement(
            0x0020_3200,
            space,
            [0.0, 0.0, 100.0],
            [120.0, 120.0, 80.0],
            [0.0, 0.0, 0.0],
            1.0,
        );
        assert!(upper_sbsp.contains([0.0, 0.0, 95.0]));
        assert!(!upper_sbsp.contains([0.0, 0.0, 0.0]));
        let blocked_sbsp = crate::locomotion::find_airborne_landing_z(
            &mut phys,
            [0.0, 0.0, 95.0],
            22.0,
            128.0,
            320.0,
            &[],
            &[upper_sbsp],
        );
        assert_eq!(
            blocked_sbsp, None,
            "SBSP negative control: airborne recovery must NEVER cross an isolated SBSP boundary"
        );
    }

    // 3. Ungridded elevated ledge (`z = 100`) above floor PGRD (`z = 0`) with `allow_falls = true`
    //    routes down cleanly to target, while `allow_falls = false` AND isolated `SBSP` reject!
    {
        let mut phys = fresh_phys();
        assert!(phys.world.add_static_box(1, [120.0, 0.0, -8.0], [360.0, 300.0, 8.0]));
        // Small ungridded balcony ledge at x in [-100, -10], top z=100
        assert!(phys.world.add_static_box(2, [-55.0, 0.0, 96.0], [45.0, 80.0, 4.0]));
        phys.world.update_queries();

        let grid = make_grid(
            cell,
            &[[40.0, 0.0, 0.0], [220.0, 0.0, 0.0]],
            &[(0, 1)],
        );

        // With `allow_falls = true`, same SBSP -> lands on floor and reaches goal!
        let mut state = OblivionAiSystemState {
            player_cell_id: cell,
            player_space: Some(space),
            player_pos: [-400.0, 0.0, 0.0],
            ..Default::default()
        };
        state.pathgrids.insert(cell, grid.clone());
        let mut npc = OblivionNpcAiState {
            form_id: actor,
            cell_id: cell,
            space: Some(space),
            pos: [-25.0, 0.0, 100.0],
            move_speed: 140.0,
            allow_falls: true,
            ..Default::default()
        };
        apply_authoritative_game_sync(
            &mut npc,
            Some(FormId(0x0020_3300)),
            Some(OblivionPackageType::Travel),
            None,
            Some(cell),
            Some([220.0, 0.0, 0.0]),
            None,
        );
        state.npcs.insert(actor, npc);
        for _ in 0..80 {
            step_scripted_ai_with_world_nav(
                &mut state,
                0.05,
                |_| (false, false),
                OblivionNavMode::ClassicPgrd,
                space,
                None,
                Some(&mut phys),
                None,
                |_| &[],
                |_| &[],
                |_| &[],
            );
        }
        let landed = &state.npcs[&actor];
        assert!(
            landed.pos[2].abs() <= 4.0 && (landed.pos[0] - 220.0).abs() <= 48.0,
            "ungridded elevated ledge with allow_falls=true must drop to floor PGRD and reach goal, got {:?}",
            landed.pos
        );

        // Negative control: isolated `SBSP` around balcony rejects ledge drop even with `allow_falls = true`!
        let balcony_sbsp = fnv_nav::pathgrid::SubSpaceVolume::from_placement(
            0x0020_3301,
            space,
            [-55.0, 0.0, 120.0],
            [120.0, 180.0, 80.0],
            [0.0, 0.0, 0.0],
            1.0,
        );
        let mut sbsp_state = OblivionAiSystemState {
            player_cell_id: cell,
            player_space: Some(space),
            player_pos: [-400.0, 0.0, 0.0],
            ..Default::default()
        };
        sbsp_state.pathgrids.insert(cell, grid);
        sbsp_state.subspaces.insert(space, vec![balcony_sbsp]);
        let mut sbsp_npc = OblivionNpcAiState {
            form_id: actor,
            cell_id: cell,
            space: Some(space),
            pos: [-25.0, 0.0, 100.0],
            move_speed: 140.0,
            allow_falls: true,
            ..Default::default()
        };
        apply_authoritative_game_sync(
            &mut sbsp_npc,
            Some(FormId(0x0020_3300)),
            Some(OblivionPackageType::Travel),
            None,
            Some(cell),
            Some([220.0, 0.0, 0.0]),
            None,
        );
        sbsp_state.npcs.insert(actor, sbsp_npc);
        for _ in 0..10 {
            step_scripted_ai_with_world_nav(
                &mut sbsp_state,
                0.05,
                |_| (false, false),
                OblivionNavMode::ClassicPgrd,
                space,
                None,
                Some(&mut phys),
                None,
                |_| &[],
                |_| &[],
                |_| &[],
            );
        }
        assert!(
            sbsp_state.npcs[&actor].pos[2] >= 96.0,
            "SBSP negative control: ungridded balcony inside isolated SBSP must NOT drop across SBSP boundary, got {:?}",
            sbsp_state.npcs[&actor].pos
        );
    }
}

/// `P0-3` regression (`ImperialDungeon01` `0x0001FC44` / `AnvilCastle` `0x0003CC52` resting-open
/// `RuntimeNavMesh` door passability across ALL `pose_doors` lifecycle states on ONE cached bake):
/// 1. Closed (`shown=(false, 1.5), solid=Some(true)`) -> BLOCKS unauthorized `RuntimeNavMesh`.
/// 2. Swinging open (`shown=(true, 0.4), solid=Some(false)`) -> ALLOWS `RuntimeNavMesh`.
/// 3. **Resting fully open (`shown=(true, 1.5), solid=Some(true)`)** (exact live `pose_doors`
///    state after `DoorMotion::swinging()` finishes!) -> STILL ALLOWS `RuntimeNavMesh` with
///    ZERO rebakes (`total_bakes == 1`)!
/// 4. Mid-swing STILL-SOLID negative control (`shown=(true, 0.4), solid=Some(true)`) -> BLOCKS!
/// 5. Closed again (`shown=(false, 1.5), solid=Some(true)`) -> BLOCKS again!
#[test]
fn p0_3_runtime_navmesh_and_ai_door_passability_across_closed_swinging_resting_open_and_midswing_solid() {
    use fnv_collide::anim::ModelAnim;
    use fnv_collide::nif::Similarity;
    use fnv_collide::shape::Iso;
    use fnv_nif::anim::{Channel, Key, KeyKind, Keys, TransformTrack};

    let cell_id = 0x0020_0401u32;
    let space = Space::Interior(cell_id);
    let door_ref = 0x0020_4500u32;

    // Build a real door ModelAnim with "Open" (0..1.5s) and "Close" (0..1.5s) sequences!
    let sim = |t: [f32; 3]| Similarity {
        iso: Iso { translation: t, rotation: Iso::IDENTITY.rotation },
        scale: 1.0,
    };
    let key = |time: f32, value: [f32; 3]| Key {
        time,
        value,
        forward: [0.0; 3],
        backward: [0.0; 3],
        tbc: [0.0; 3],
    };
    let track = |a: [f32; 3], b: [f32; 3]| TransformTrack {
        translation: Channel::Keys(Keys {
            kind: KeyKind::Linear,
            keys: vec![key(0.0, a), key(1.5, b)],
        }),
        rotation: Channel::Static(Some([1.0, 0.0, 0.0, 0.0])),
        euler: None,
        scale: Channel::Static(Some([1.0])),
        per_cycle: None,
    };
    let mut anim = ModelAnim::from_nodes([
        (0, Some("Root".into()), None, sim([0.0; 3])),
        (1, Some("GateLeaf".into()), Some(0), sim([0.0; 3])),
    ]);
    anim.add_sequence("Open", 1.5, 0, vec![(1, track([0.0, 0.0, 0.0], [0.0, 72.0, 0.0]))]);
    anim.add_sequence("Close", 1.5, 0, vec![(1, track([0.0, 72.0, 0.0], [0.0, 0.0, 0.0]))]);
    let anim = std::sync::Arc::new(anim);

    let mut phys = fresh_phys();
    assert!(phys.world.add_static_box(1, [200.0, 0.0, -8.0], [320.0, 200.0, 8.0]));
    // Full-width wall at x=200 with a single 72u doorway y in [-36, +36]
    assert!(phys.world.add_static_box(2, [200.0, -118.0, 80.0], [10.0, 82.0, 80.0]));
    assert!(phys.world.add_static_box(3, [200.0, 118.0, 80.0], [10.0, 82.0, 80.0]));
    assert!(phys.world.add_static_box(door_ref, [200.0, 0.0, 64.0], [6.0, 36.0, 64.0]));
    phys.world.update_queries();

    phys.doors.insert(
        door_ref,
        nvf_play::phys::PosedDoor {
            pose: fnv_phys::RefPose {
                form_id: door_ref,
                position: [200.0, 0.0, 0.0],
                rotation: fnv_world::transform::IDENTITY,
                scale: 1.0,
            },
            bodies: nvf_play::phys::prepare::DoorBodies {
                anim,
                objects: Vec::new(),
            },
            open_by_default: false,
            shown: Some((false, 1.5)),
            solid: Some(true),
        },
    );
    assert_eq!(phys.doors[&door_ref].timing().map(|t| t.open_end), Some(1.5));

    let mut cache = OblivionRuntimeNavCache::default();
    let start = [80.0, 0.0, 0.0];
    let goal = [320.0, 0.0, 0.0];

    // 1. Closed (`shown=(false, 1.5), solid=Some(true)`): BLOCKED!
    assert!(!crate::navmesh::posed_door_is_passable(&phys.doors[&door_ref]));
    assert!(
        cache.route_in_space(space, start, goal, &mut phys, &[], 30_000).is_err(),
        "closed solid door must block unauthorized RuntimeNavMesh route"
    );
    assert_eq!(cache.total_bakes, 1);

    // 2. Swinging open (`shown=(true, 0.4), solid=Some(false)`): PASSABLE!
    {
        let d = phys.doors.get_mut(&door_ref).unwrap();
        d.shown = Some((true, 0.4));
        d.solid = Some(false);
    }
    assert!(crate::navmesh::posed_door_is_passable(&phys.doors[&door_ref]));
    assert!(
        cache.route_in_space(space, start, goal, &mut phys, &[], 30_000).is_ok(),
        "swinging non-solid door must allow RuntimeNavMesh route"
    );
    assert_eq!(cache.total_bakes, 1);

    // 3. Resting fully open (`shown=(true, 1.5), solid=Some(true)` — exact `pose_doors` state!):
    //    MUST STILL BE PASSABLE WITH ZERO REBAKES!
    {
        let d = phys.doors.get_mut(&door_ref).unwrap();
        d.shown = Some((true, 1.5));
        d.solid = Some(true);
    }
    assert!(
        crate::navmesh::posed_door_is_passable(&phys.doors[&door_ref]),
        "resting fully-open door at open_end with solid=Some(true) MUST be passable"
    );
    assert!(
        cache.route_in_space(space, start, goal, &mut phys, &[], 30_000).is_ok(),
        "resting fully-open door must remain traversable in RuntimeNavMesh without rebaking"
    );
    assert_eq!(cache.total_bakes, 1);

    // 4. Mid-swing STILL-SOLID negative control (`shown=(true, 0.4), solid=Some(true)`): BLOCKED!
    {
        let d = phys.doors.get_mut(&door_ref).unwrap();
        d.shown = Some((true, 0.4));
        d.solid = Some(true);
    }
    assert!(
        !crate::navmesh::posed_door_is_passable(&phys.doors[&door_ref]),
        "mid-swing door still physically solid (t < open_end, solid=true) must NOT be passable"
    );
    assert!(
        cache.route_in_space(space, start, goal, &mut phys, &[], 30_000).is_err(),
        "mid-swing still-solid door must block unauthorized RuntimeNavMesh route"
    );

    // 5. Closed again (`shown=(false, 1.5), solid=Some(true)`): BLOCKED!
    {
        let d = phys.doors.get_mut(&door_ref).unwrap();
        d.shown = Some((false, 1.5));
        d.solid = Some(true);
    }
    assert!(!crate::navmesh::posed_door_is_passable(&phys.doors[&door_ref]));
    assert!(
        cache.route_in_space(space, start, goal, &mut phys, &[], 30_000).is_err(),
        "re-closed door must block RuntimeNavMesh route again"
    );
    assert_eq!(cache.total_bakes, 1, "all door state transitions reuse ONE door-neutral bake");
}

/// `P1-4` regression:
/// 1. A raised `55u` dais WITH adjacent `18.3u`-riser stairs: BOTH `Hybrid` (`shortcut_waypoints` /
///    `route_for_mode`) AND `RuntimeNavMesh` walk down the stairs instead of shortcutting straight
///    off the `55u` sheer edge!
/// 2. An isolated `54u` table / `77u` chair back with NO stairs (`CheydinhalCastleGreatHall` class):
///    `constrain_intent` rejects normal walking (`jump=false`), permits intentional jump-off
///    (`jump=true`) onto the flat walkable floor below, and STILL strictly rejects `jump=true`
///    over a `110u` chasm, a `60°` steep cliff, or an open void!
/// 3. Persistent local steering (`steer_around_obstacles_persistent`) flanks a notched rubble
///    pocket (`MS49` class) without alternating `-90° / 0°` heading oscillation!
#[test]
fn p1_4_dais_stairs_avoid_sheer_shortcut_table_jump_off_and_rubble_flank_without_oscillation() {
    // Part A: 55u raised dais at x in [0, 180], y in [-120, 120] with 3 stair treads (18.33u each)
    // along the north side y in [120, 220] descending from x=120 (z=55) to x=240 (z=0),
    // and main lower hall floor at z=0 across x in [0, 440], y in [-120, 220].
    let cell_id = 0x0020_0501u32;
    let space = Space::Interior(cell_id);
    let mut phys = fresh_phys();
    assert!(phys.world.add_static_box(1, [220.0, 50.0, -8.0], [260.0, 210.0, 8.0]));
    // Raised 55u dais slab (top z = 55)
    assert!(phys.world.add_static_box(2, [80.0, 0.0, 27.5], [100.0, 120.0, 27.5]));
    // North stair landing + 3 climbable treads dropping 18.33u each (y in [120, 220])
    assert!(phys.world.add_static_box(3, [80.0, 170.0, 27.5], [40.0, 50.0, 27.5]));
    assert!(phys.world.add_static_box(4, [140.0, 170.0, 18.35], [20.0, 50.0, 18.35]));
    assert!(phys.world.add_static_box(5, [180.0, 170.0, 9.2], [20.0, 50.0, 9.2]));
    phys.world.update_queries();

    // PGRD path climbs down the north stairs; straight chord (80, 0, 55) -> (320, 0, 0) drops 55u!
    let dais_pg = make_grid(
        cell_id,
        &[
            [80.0, 0.0, 55.0],
            [80.0, 170.0, 55.0],
            [140.0, 170.0, 36.7],
            [180.0, 170.0, 18.4],
            [240.0, 170.0, 0.0],
            [320.0, 0.0, 0.0],
        ],
        &[(0, 1), (1, 2), (2, 3), (3, 4), (4, 5)],
    );
    let grids = PathGrids::assemble(BTreeMap::from([(cell_id, dais_pg)]), |_| Some(space));
    let nav = NavGraph::default();
    let params = PathParams::default();
    let mut cache = OblivionRuntimeNavCache::default();
    let from = Place { space, pos: [80.0, 0.0, 55.0] };
    let goal = Place { space, pos: [320.0, 0.0, 0.0] };

    for mode in [OblivionNavMode::Hybrid, OblivionNavMode::RuntimeNavMesh] {
        let (path, _src) = route_for_mode(
            mode,
            &grids,
            from,
            goal,
            &params,
            &nav,
            &mut phys,
            Some(&mut cache),
            &[],
        )
        .unwrap_or_else(|e| panic!("{mode:?} must route off 55u dais via north stairs: {e:?}"));
        let pts = &path.legs[0].points;
        assert!(
            pts.iter().any(|p| p[1] >= 120.0),
            "{mode:?} MUST take the north stairs (y >= 120) instead of shortcutting off the 55u sheer edge: {pts:?}"
        );
        for seg in pts.windows(2) {
            assert!(
                crate::steering::capsule_corridor_clear(&mut phys, seg[0], seg[1], 21.0, 128.0, &[]),
                "{mode:?} stair route segment {:?} -> {:?} must pass capsule/floor continuity with zero sheer drops",
                seg[0],
                seg[1]
            );
        }
    }

    // Part B: Isolated 54u table & 77u chair back jump-off + cliff/chasm/void negative controls!
    let mut table_phys = fresh_phys();
    assert!(table_phys.world.add_static_box(1, [0.0, 0.0, -8.0], [260.0, 260.0, 8.0]));
    // 54u isolated table (x in [-80, 10], top z=54)
    assert!(table_phys.world.add_static_box(2, [-35.0, 0.0, 27.0], [45.0, 60.0, 27.0]));
    // 77u chair back (x in [-160, -110], top z=77)
    assert!(table_phys.world.add_static_box(3, [-135.0, 0.0, 38.5], [25.0, 40.0, 38.5]));
    table_phys.player = Some(table_phys.world.add_character(0, Default::default(), [0.0, 0.0, 54.0]));
    table_phys.world.update_queries();

    let mut walk_table = nvf_play::player::MoveIntent { forward: 1.0, jump: false, ..Default::default() };
    crate::pilot::constrain_intent(&mut table_phys, [0.0, 0.0, 54.0], std::f32::consts::FRAC_PI_2, &mut walk_table);
    assert_eq!(walk_table.forward, 0.0, "normal walking must still stop at 54u sheer table edge");

    let mut jump_table = nvf_play::player::MoveIntent { forward: 1.0, jump: true, ..Default::default() };
    crate::pilot::constrain_intent(&mut table_phys, [0.0, 0.0, 54.0], std::f32::consts::FRAC_PI_2, &mut jump_table);
    assert_eq!(jump_table.forward, 1.0, "intentional jump-off from 54u table onto flat floor must pass");

    let mut jump_chair = nvf_play::player::MoveIntent { forward: 1.0, jump: true, ..Default::default() };
    crate::pilot::constrain_intent(&mut table_phys, [-115.0, 0.0, 77.0], std::f32::consts::FRAC_PI_2, &mut jump_chair);
    assert_eq!(jump_chair.forward, 1.0, "intentional jump-off from 77u chair back onto flat floor must pass");

    // Negative control 1: 110u chasm MUST reject even with jump=true!
    let mut chasm_phys = fresh_phys();
    assert!(chasm_phys.world.add_static_box(1, [-40.0, 0.0, -8.0], [50.0, 120.0, 8.0]));
    assert!(chasm_phys.world.add_static_box(2, [60.0, 0.0, -118.0], [80.0, 120.0, 8.0]));
    chasm_phys.player = Some(chasm_phys.world.add_character(0, Default::default(), [0.0, 0.0, 0.5]));
    chasm_phys.world.update_queries();
    let mut jump_chasm = nvf_play::player::MoveIntent { forward: 1.0, jump: true, ..Default::default() };
    crate::pilot::constrain_intent(&mut chasm_phys, [0.0, 0.0, 0.5], std::f32::consts::FRAC_PI_2, &mut jump_chasm);
    assert_eq!(jump_chasm.forward, 0.0, "110u chasm must STILL reject even with jump=true");

    // Negative control 2: Open void MUST reject even with jump=true!
    let mut void_phys = fresh_phys();
    assert!(void_phys.world.add_static_box(1, [-40.0, 0.0, -8.0], [50.0, 120.0, 8.0]));
    void_phys.player = Some(void_phys.world.add_character(0, Default::default(), [0.0, 0.0, 0.5]));
    void_phys.world.update_queries();
    let mut jump_void = nvf_play::player::MoveIntent { forward: 1.0, jump: true, ..Default::default() };
    crate::pilot::constrain_intent(&mut void_phys, [0.0, 0.0, 0.5], std::f32::consts::FRAC_PI_2, &mut jump_void);
    assert_eq!(jump_void.forward, 0.0, "open void must STILL reject even with jump=true");

    // Part C: Persistent local steering around a notched rubble corner without -90/+0 oscillation!
    let mut rubble_phys = fresh_phys();
    assert!(rubble_phys.world.add_static_box(1, [200.0, 0.0, -8.0], [360.0, 320.0, 8.0]));
    // Notched rubble barrier at x=120 blocking straight path (0, 0) -> (320, 0)
    assert!(rubble_phys.world.add_static_box(2, [120.0, 0.0, 48.0], [18.0, 90.0, 48.0]));
    assert!(rubble_phys.world.add_static_box(3, [96.0, 72.0, 48.0], [18.0, 22.0, 48.0]));
    rubble_phys.world.update_queries();

    let mut pos = [40.0_f32, 0.0, 0.0];
    let target = [320.0_f32, 0.0, 0.0];
    let mut avoid = crate::steering::AvoidState::default();
    let mut sign_flips = 0usize;
    let mut prev_lateral: f32 = 0.0;
    let wp = crate::steering::WhiskerParams::default();
    for _ in 0..80 {
        let decision = crate::steering::steer_around_obstacles_persistent(
            &mut rubble_phys,
            pos,
            [target[0] - pos[0], target[1] - pos[1]],
            &mut avoid,
            0.05,
            &[],
            &wp,
        );
        let dir = decision.dir;
        if dir[1].abs() > 0.2 {
            if prev_lateral != 0.0 && prev_lateral.signum() != dir[1].signum() {
                sign_flips += 1;
            }
            prev_lateral = dir[1];
        }
        let step = 12.0;
        let out = crate::locomotion::step_npc_swept(
            &mut rubble_phys,
            pos,
            [pos[0] + dir[0] * step, pos[1] + dir[1] * step, 0.0],
            22.0,
            128.0,
            &[],
            &[],
        );
        pos = out.pos;
        if (target[0] - pos[0]).hypot(target[1] - pos[1]) < 32.0 {
            break;
        }
    }
    assert!(
        sign_flips <= 2,
        "persistent wall-follow must not oscillate left/right on notched rubble (flips={sign_flips})"
    );
    assert!(
        pos[0] > 160.0,
        "persistent steering must flank cleanly past notched rubble barrier at x=120, ended at {pos:?}"
    );
}

#[test]
fn b101_generated_drop_loop_respects_sbsp_all_modes_and_trajectories() {
    use fnv_nav::pathgrid::SubSpaceVolume;

    let cell = 0x0021_1001;
    let space = fnv_nav::Space::Interior(cell);
    let actor = FormId(0x0021_1002);
    let pkg = FormId(0x0021_1003);

    // Linked upper balcony nodes and linked lower floor nodes with NO authored crossing edge.
    let grid = make_grid(
        cell,
        &[
            [-25.0, 0.0, 100.0],
            [-60.0, 0.0, 100.0],
            [40.0, 0.0, 0.0],
            [220.0, 0.0, 0.0],
        ],
        &[(0, 1), (2, 3)],
    );

    let run_case = |mode: OblivionNavMode,
                    allow_falls: bool,
                    subspaces: Vec<SubSpaceVolume>,
                    extra_slab: bool|
     -> [f32; 3] {
        let mut phys = fresh_phys();
        assert!(phys.world.add_static_box(1, [120.0, 0.0, -8.0], [360.0, 300.0, 8.0]));
        assert!(phys.world.add_static_box(2, [-55.0, 0.0, 96.0], [45.0, 80.0, 4.0]));
        if extra_slab {
            // Solid horizontal slab blocking the vertical drop shaft above x=40.
            assert!(phys.world.add_static_box(3, [40.0, 0.0, 52.0], [40.0, 80.0, 4.0]));
        }
        phys.world.update_queries();

        let mut state = OblivionAiSystemState {
            player_cell_id: cell,
            player_space: Some(space),
            player_pos: [-400.0, 0.0, 0.0],
            ..Default::default()
        };
        state.pathgrids.insert(cell, grid.clone());
        if !subspaces.is_empty() {
            state.subspaces.insert(space, subspaces);
        }
        let mut npc = OblivionNpcAiState {
            form_id: actor,
            cell_id: cell,
            space: Some(space),
            pos: [-25.0, 0.0, 100.0],
            move_speed: 140.0,
            allow_falls,
            ..Default::default()
        };
        apply_authoritative_game_sync(
            &mut npc,
            Some(pkg),
            Some(OblivionPackageType::Travel),
            None,
            Some(cell),
            Some([220.0, 0.0, 0.0]),
            None,
        );
        state.npcs.insert(actor, npc);
        for _ in 0..80 {
            step_scripted_ai_with_world_nav(
                &mut state,
                0.05,
                |_| (false, false),
                mode,
                space,
                None,
                Some(&mut phys),
                None,
                |_| &[],
                |_| &[],
                |_| &[],
            );
        }
        state.npcs[&actor].pos
    };

    let balcony_sbsp = SubSpaceVolume::from_placement(
        0x0021_1100,
        space,
        [-55.0, 0.0, 120.0],
        [120.0, 180.0, 80.0],
        [0.0, 0.0, 0.0],
        1.0,
    );
    // Intervening isolated shaft bisecting the horizontal leg between x=-25 and x=40 at z=100.
    let shaft_sbsp = SubSpaceVolume::from_placement(
        0x0021_1101,
        space,
        [10.0, 0.0, 60.0],
        [8.0, 80.0, 160.0],
        [0.0, 0.0, 0.0],
        1.0,
    );
    assert!(!shaft_sbsp.contains([-25.0, 0.0, 100.0]));
    assert!(!shaft_sbsp.contains([40.0, 0.0, 0.0]));
    assert!(shaft_sbsp.intersects_segment([-25.0, 0.0, 100.0], [40.0, 0.0, 100.0]));
    // Valid same-volume SBSP enclosing BOTH balcony and lower floor.
    let shared_sbsp = SubSpaceVolume::from_placement(
        0x0021_1102,
        space,
        [80.0, 0.0, 60.0],
        [520.0, 400.0, 280.0],
        [0.0, 0.0, 0.0],
        1.0,
    );
    assert!(shared_sbsp.contains([-25.0, 0.0, 100.0]));
    assert!(shared_sbsp.contains([40.0, 0.0, 0.0]));
    assert!(shared_sbsp.contains([220.0, 0.0, 0.0]));

    for mode in [
        OblivionNavMode::ClassicPgrd,
        OblivionNavMode::Hybrid,
        OblivionNavMode::RuntimeNavMesh,
    ] {
        // 6 permutations: isolated balcony blocks drop across all 3 modes with allow_falls on/off.
        for allow_falls in [false, true] {
            let pos = run_case(mode, allow_falls, vec![balcony_sbsp.clone()], false);
            assert!(
                pos[2] >= 96.0,
                "{mode:?} allow_falls={allow_falls}: isolated balcony SBSP must block generated drop, got {pos:?}"
            );
        }
        // Intervening isolated shaft bisecting trajectory leg rejects drop.
        let shaft_pos = run_case(mode, true, vec![shaft_sbsp.clone()], false);
        assert!(
            shaft_pos[2] >= 96.0,
            "{mode:?}: intervening isolated SBSP shaft must block generated drop, got {shaft_pos:?}"
        );
        // Solid slab blocking vertical drop shaft rejects drop.
        let slab_pos = run_case(mode, true, vec![shared_sbsp.clone()], true);
        assert!(
            slab_pos[2] >= 96.0,
            "{mode:?}: solid slab in vertical shaft must block generated drop, got {slab_pos:?}"
        );
        // Positive control: valid same-volume SBSP with allow_falls=true lands on lower floor.
        let ok_pos = run_case(mode, true, vec![shared_sbsp.clone()], false);
        assert!(
            ok_pos[2].abs() <= 4.0 && ok_pos[0] > 100.0,
            "{mode:?}: valid same-volume SBSP with allow_falls=true must descend and travel, got {ok_pos:?}"
        );
    }
}

#[test]
fn b101_unplanned_airborne_recovery_lands_across_dts_and_respects_blockers() {
    let cell = 0x0021_2001;
    let space = fnv_nav::Space::Interior(cell);
    let actor = FormId(0x0021_2002);

    // 1. Live AI step across all 3 modes and multiple frame rates lands cleanly at z=0.
    for mode in [
        OblivionNavMode::ClassicPgrd,
        OblivionNavMode::Hybrid,
        OblivionNavMode::RuntimeNavMesh,
    ] {
        for dt in [0.01_f32, 0.05, 0.25] {
            let mut phys = fresh_phys();
            assert!(phys.world.add_static_box(1, [0.0, 0.0, -8.0], [400.0, 400.0, 8.0]));
            phys.world.update_queries();
            let mut state = OblivionAiSystemState {
                player_cell_id: cell,
                player_space: Some(space),
                player_pos: [250.0, 0.0, 0.0],
                ..Default::default()
            };
            state.npcs.insert(
                actor,
                OblivionNpcAiState {
                    form_id: actor,
                    cell_id: cell,
                    space: Some(space),
                    pos: [0.0, 0.0, 95.0],
                    move_speed: 140.0,
                    ..Default::default()
                },
            );
            let ticks = ((1.2 / dt).ceil() as usize).max(10);
            let mut saw_verified = false;
            for _ in 0..ticks {
                step_scripted_ai_with_world_nav(
                    &mut state,
                    dt,
                    |_| (false, false),
                    mode,
                    space,
                    None,
                    Some(&mut phys),
                    None,
                    |_| &[],
                    |_| &[],
                    |_| &[],
                );
                if state.npcs[&actor].verified_vertical_pose {
                    saw_verified = true;
                }
            }
            let npc = &state.npcs[&actor];
            assert!(
                npc.pos[2].abs() <= 0.5,
                "{mode:?} dt={dt}: airborne actor from z=95 must land cleanly at z=0, got {:?}",
                npc.pos
            );
            assert!(!npc.airborne_recovery_active);
            assert!(saw_verified, "{mode:?} dt={dt}: recovery descent must mark verified_vertical_pose");
        }
    }

    // 2. Entry threshold control: idle actor starting at z=41 (<= 48u) stays put.
    {
        let mut phys = fresh_phys();
        assert!(phys.world.add_static_box(1, [0.0, 0.0, -8.0], [400.0, 400.0, 8.0]));
        phys.world.update_queries();
        let mut state = OblivionAiSystemState {
            player_cell_id: cell,
            player_space: Some(space),
            player_pos: [250.0, 0.0, 0.0],
            ..Default::default()
        };
        state.npcs.insert(
            actor,
            OblivionNpcAiState {
                form_id: actor,
                cell_id: cell,
                space: Some(space),
                pos: [0.0, 0.0, 41.0],
                move_speed: 140.0,
                ..Default::default()
            },
        );
        for _ in 0..10 {
            step_scripted_ai_with_world_nav(
                &mut state,
                0.05,
                |_| (false, false),
                OblivionNavMode::ClassicPgrd,
                space,
                None,
                Some(&mut phys),
                None,
                |_| &[],
                |_| &[],
                |_| &[],
            );
        }
        assert!(
            (state.npcs[&actor].pos[2] - 41.0).abs() < 0.01,
            "entry threshold (> 48u) must remain intact for inactive actor at z=41"
        );
        assert!(!state.npcs[&actor].airborne_recovery_active);
    }

    // 3. Moving obstruction (flat slab at z=20 inserted mid-descent): lands ON top at z=20.
    {
        let mut phys = fresh_phys();
        assert!(phys.world.add_static_box(1, [0.0, 0.0, -8.0], [400.0, 400.0, 8.0]));
        phys.world.update_queries();
        let mut state = OblivionAiSystemState {
            player_cell_id: cell,
            player_space: Some(space),
            player_pos: [250.0, 0.0, 0.0],
            ..Default::default()
        };
        state.npcs.insert(
            actor,
            OblivionNpcAiState {
                form_id: actor,
                cell_id: cell,
                space: Some(space),
                pos: [0.0, 0.0, 95.0],
                move_speed: 140.0,
                ..Default::default()
            },
        );
        for _ in 0..4 {
            step_scripted_ai_with_world_nav(
                &mut state,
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
        }
        assert!(state.npcs[&actor].airborne_recovery_active);
        assert!(state.npcs[&actor].pos[2] > 30.0);
        // Slide solid platform underneath at top z=20.
        assert!(phys.world.add_static_box(2, [0.0, 0.0, 16.0], [60.0, 60.0, 4.0]));
        phys.world.update_queries();
        for _ in 0..20 {
            step_scripted_ai_with_world_nav(
                &mut state,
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
        }
        assert!(
            (state.npcs[&actor].pos[2] - 20.0).abs() <= 0.5,
            "actor must land on top of moving slab at z=20 without snapping through, got {:?}",
            state.npcs[&actor].pos
        );
        assert!(!state.npcs[&actor].airborne_recovery_active);
    }

    // 4. Transient lateral capsule blocker (misses centerline ray, hits 22u capsule shaft)
    //    across all 3 modes: holds safely at z=41 while blocked, stays eligible for recovery,
    //    then resumes and lands cleanly at z=0 once the blocker is removed.
    for mode in [
        OblivionNavMode::ClassicPgrd,
        OblivionNavMode::Hybrid,
        OblivionNavMode::RuntimeNavMesh,
    ] {
        let mut phys = fresh_phys();
        assert!(phys.world.add_static_box(1, [0.0, 0.0, -8.0], [400.0, 400.0, 8.0]));
        phys.world.update_queries();
        let mut state = OblivionAiSystemState {
            player_cell_id: cell,
            player_space: Some(space),
            player_pos: [250.0, 0.0, 0.0],
            ..Default::default()
        };
        state.npcs.insert(
            actor,
            OblivionNpcAiState {
                form_id: actor,
                cell_id: cell,
                space: Some(space),
                pos: [0.0, 0.0, 95.0],
                move_speed: 140.0,
                ..Default::default()
            },
        );
        for _ in 0..4 {
            step_scripted_ai_with_world_nav(
                &mut state,
                0.05,
                |_| (false, false),
                mode,
                space,
                None,
                Some(&mut phys),
                None,
                |_| &[],
                |_| &[],
                |_| &[],
            );
        }
        let z_before = state.npcs[&actor].pos[2];
        assert!(state.npcs[&actor].airborne_recovery_active && (z_before - 41.0).abs() < 0.01);
        // Offset beam at x=17 (outside x=0 ray, inside r=22 capsule), z=[10..26].
        assert!(phys.world.add_static_box(2, [17.0, 0.0, 18.0], [5.0, 20.0, 8.0]));
        phys.world.update_queries();
        for _ in 0..5 {
            step_scripted_ai_with_world_nav(
                &mut state,
                0.05,
                |_| (false, false),
                mode,
                space,
                None,
                Some(&mut phys),
                None,
                |_| &[],
                |_| &[],
                |_| &[],
            );
        }
        assert!(
            (state.npcs[&actor].pos[2] - z_before).abs() < 0.01,
            "{mode:?}: shaft blocker must hold airborne recovery without snapping through, got {:?} vs {z_before}",
            state.npcs[&actor].pos
        );
        assert!(
            state.npcs[&actor].airborne_recovery_active,
            "{mode:?}: transient shaft blocker must keep recovery eligible for revalidation"
        );
        // Remove beam -> actor resumes descent and lands cleanly at z=0.
        phys.world.remove_ref(2);
        phys.world.update_queries();
        for _ in 0..20 {
            step_scripted_ai_with_world_nav(
                &mut state,
                0.05,
                |_| (false, false),
                mode,
                space,
                None,
                Some(&mut phys),
                None,
                |_| &[],
                |_| &[],
                |_| &[],
            );
        }
        assert!(
            state.npcs[&actor].pos[2].abs() <= 0.5,
            "{mode:?}: removing transient shaft blocker must resume landing to z=0, got {:?}",
            state.npcs[&actor].pos
        );
        assert!(!state.npcs[&actor].airborne_recovery_active);
    }

    // 5. Transient unloaded/removed floor mid-descent across all 3 modes: holds safely at
    //    z=41 while support is absent, stays eligible for recovery, then resumes and lands
    //    cleanly at z=0 once support returns.
    for mode in [
        OblivionNavMode::ClassicPgrd,
        OblivionNavMode::Hybrid,
        OblivionNavMode::RuntimeNavMesh,
    ] {
        let mut phys = fresh_phys();
        assert!(phys.world.add_static_box(1, [0.0, 0.0, -8.0], [400.0, 400.0, 8.0]));
        phys.world.update_queries();
        let mut state = OblivionAiSystemState {
            player_cell_id: cell,
            player_space: Some(space),
            player_pos: [250.0, 0.0, 0.0],
            ..Default::default()
        };
        state.npcs.insert(
            actor,
            OblivionNpcAiState {
                form_id: actor,
                cell_id: cell,
                space: Some(space),
                pos: [0.0, 0.0, 95.0],
                move_speed: 140.0,
                ..Default::default()
            },
        );
        for _ in 0..4 {
            step_scripted_ai_with_world_nav(
                &mut state,
                0.05,
                |_| (false, false),
                mode,
                space,
                None,
                Some(&mut phys),
                None,
                |_| &[],
                |_| &[],
                |_| &[],
            );
        }
        let z_before = state.npcs[&actor].pos[2];
        assert!(state.npcs[&actor].airborne_recovery_active && (z_before - 41.0).abs() < 0.01);
        let mut empty_phys = fresh_phys();
        for _ in 0..5 {
            step_scripted_ai_with_world_nav(
                &mut state,
                0.05,
                |_| (false, false),
                mode,
                space,
                None,
                Some(&mut empty_phys),
                None,
                |_| &[],
                |_| &[],
                |_| &[],
            );
        }
        assert!(
            (state.npcs[&actor].pos[2] - z_before).abs() < 0.01,
            "{mode:?}: unloaded floor must hold airborne recovery without falling into void"
        );
        assert!(
            state.npcs[&actor].airborne_recovery_active,
            "{mode:?}: transient unloaded floor must keep recovery eligible for revalidation"
        );
        // Restore floor -> actor resumes descent and lands cleanly at z=0.
        for _ in 0..20 {
            step_scripted_ai_with_world_nav(
                &mut state,
                0.05,
                |_| (false, false),
                mode,
                space,
                None,
                Some(&mut phys),
                None,
                |_| &[],
                |_| &[],
                |_| &[],
            );
        }
        assert!(
            state.npcs[&actor].pos[2].abs() <= 0.5,
            "{mode:?}: restoring floor must resume landing to z=0, got {:?}",
            state.npcs[&actor].pos
        );
        assert!(!state.npcs[&actor].airborne_recovery_active);
    }
}

#[test]
fn b103_long_chord_corridor_detects_50u_gaps_and_over_budget_rejects() {
    let make_gapped_phys = |len: f32, gap_center: f32, gap_width: f32| -> PhysState {
        let mut phys = fresh_phys();
        let half_gap = gap_width * 0.5;
        let left_end = gap_center - half_gap;
        let right_start = gap_center + half_gap;
        let left_min = -100.0;
        let right_max = len + 100.0;
        assert!(phys.world.add_static_box(
            1,
            [(left_min + left_end) * 0.5, 0.0, -8.0],
            [(left_end - left_min) * 0.5, 200.0, 8.0],
        ));
        assert!(phys.world.add_static_box(
            2,
            [(right_start + right_max) * 0.5, 0.0, -8.0],
            [(right_max - right_start) * 0.5, 200.0, 8.0],
        ));
        phys.world.update_queries();
        phys
    };

    for (len, shifts) in [
        (1300.0_f32, [650.0, 220.0, 1080.0]),
        (3900.0_f32, [1950.0, 1536.0, 3400.0]),
    ] {
        // Positive solid-floor control.
        let mut solid = fresh_phys();
        assert!(solid.world.add_static_box(
            1,
            [len * 0.5, 0.0, -8.0],
            [len * 0.5 + 100.0, 200.0, 8.0],
        ));
        solid.world.update_queries();
        assert!(
            crate::steering::capsule_corridor_clear(
                &mut solid,
                [0.0, 0.0, 0.0],
                [len, 0.0, 0.0],
                22.0,
                128.0,
                &[],
            ),
            "solid floor len={len} must pass corridor check"
        );
        assert_eq!(
            crate::steering::diagnose_los_walkable_failure(
                &mut solid,
                [0.0, 0.0, 0.0],
                [len, 0.0, 0.0],
                &[],
            ),
            "clear"
        );

        // Centered and shifted 50u unsupported gaps MUST fail across every length.
        for gap_center in shifts {
            let mut gapped = make_gapped_phys(len, gap_center, 50.0);
            assert!(
                !crate::steering::capsule_corridor_clear(
                    &mut gapped,
                    [0.0, 0.0, 0.0],
                    [len, 0.0, 0.0],
                    22.0,
                    128.0,
                    &[],
                ),
                "50u gap at x={gap_center} on {len}u chord must be rejected"
            );
            let diag = crate::steering::diagnose_los_walkable_failure(
                &mut gapped,
                [0.0, 0.0, 0.0],
                [len, 0.0, 0.0],
                &[],
            );
            assert!(
                diag.starts_with("floor_miss"),
                "expected floor_miss diag for len={len} gap={gap_center}, got {diag}"
            );
        }
    }

    // Over-budget chord (> 512 * 24u = 12,288u) rejects cleanly rather than widening step spacing.
    let mut long_solid = fresh_phys();
    assert!(long_solid.world.add_static_box(1, [6500.0, 0.0, -8.0], [7000.0, 200.0, 8.0]));
    long_solid.world.update_queries();
    assert!(!crate::steering::capsule_corridor_clear(
        &mut long_solid,
        [0.0, 0.0, 0.0],
        [13000.0, 0.0, 0.0],
        22.0,
        128.0,
        &[],
    ));
    assert!(crate::steering::diagnose_los_walkable_failure(
        &mut long_solid,
        [0.0, 0.0, 0.0],
        [13000.0, 0.0, 0.0],
        &[],
    )
    .starts_with("chord_over_budget"));
}
