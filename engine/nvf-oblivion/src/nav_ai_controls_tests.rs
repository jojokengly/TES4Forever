//! Seven-control synthetic regressions for generic TES4 interior navigation,
//! stair traversal, passage topology updates, leader/follower priority, per-actor
//! door access, and post-motion package completion validation.

use fnv_game::oblivion_systems::OblivionPackageType;
use fnv_phys::{PhysParams, PhysWorld};
use fnv_sim::FormId;
use fnv_world::pathgrid::{PathGrid, PathGridPoint};
use nvf_play::phys::PhysState;

use crate::ai::{
    actor_can_open_closed_local_door, actor_can_open_local_door, apply_npc_live_steering,
    collect_actor_accessible_local_doors, collect_actor_closed_accessible_local_doors,
    consume_pending_ai_outputs, invalidate_cell_actor_routes, plan_npc_route_with_mode,
    step_scripted_ai_with_nav, step_scripted_ai_with_nav_and_doors, OblivionAiSystemState,
    OblivionNpcAiState,
};
use crate::nav::OblivionNavMode;
use crate::oblivion_ai_save::AiPersistence;
use crate::steering::los_walkable_clear;

fn make_phys() -> PhysState {
    let mut phys = PhysState::default();
    phys.world = nvf_play::phys::deferred::DeferredWorld::new(PhysWorld::new(PhysParams::default()));
    phys
}

fn make_grid(cell: u32, pts: &[[f32; 3]], edges: &[(usize, usize)]) -> PathGrid {
    let mut adjacency = vec![Vec::<u16>::new(); pts.len()];
    for &(a, b) in edges {
        adjacency[a].push(b as u16);
        adjacency[b].push(a as u16);
    }
    let points = pts
        .iter()
        .enumerate()
        .map(|(i, &pos)| PathGridPoint {
            pos,
            connection_count: adjacency[i].len() as u8,
            auto_generated: false,
            enabled: true,
        })
        .collect();
    PathGrid {
        form_id: 0x00AA_0001,
        cell,
        points,
        adjacency,
        inter_cell: Vec::new(),
        ref_links: Vec::new(),
    }
}

/// Builds a stepped staircase descending along +Y from `(x=0, y=0, z=96)` to
/// `(x=0, y=192, z=0)` using discrete horizontal treads + vertical riser boxes
/// (6 steps, each 32u deep x 16u high), flanked by flat landings at both ends.
fn make_staircase_phys() -> PhysState {
    let mut phys = make_phys();
    // Upper landing: y in [-120, 0], top at z = 96
    assert!(phys.world.add_static_box(10, [0.0, -60.0, 88.0], [100.0, 60.0, 8.0]));
    // 6 discrete stair steps: step k occupies y in [k*32, (k+1)*32], top at z = 96 - (k+1)*16
    // Each step is a solid block from z = -16 up to its tread so risers are real vertical faces!
    for k in 0..6usize {
        let top_z = 96.0 - ((k + 1) as f32) * 16.0;
        let half_h = (top_z + 16.0) * 0.5;
        let center_z = -16.0 + half_h;
        let center_y = (k as f32) * 32.0 + 16.0;
        assert!(phys.world.add_static_box(
            11 + k as u32,
            [0.0, center_y, center_z],
            [100.0, 16.0, half_h],
        ));
    }
    // Lower landing: y in [192, 420], top at z = 0
    assert!(phys.world.add_static_box(20, [0.0, 306.0, -8.0], [100.0, 114.0, 8.0]));
    phys.world.update_queries();
    phys
}

#[test]
fn control_1a_classic_staircase_riser_and_capsule_step_clearance() {
    let mut phys = make_staircase_phys();
    // Place PGRD edge straight across the staircase so an intermediate sample lands on a riser
    // (between y=0 and y=192: samples at y=64 and y=128 fall directly on the vertical riser seams!).
    let a = [0.0, 0.0, 96.0];
    let b = [0.0, 192.0, 0.0];
    assert!(
        los_walkable_clear(&mut phys, a, b, &[]),
        "walkable staircase with vertical risers must not be rejected as a steep wall"
    );

    let grid = make_grid(0x5001, &[a, b, [0.0, 320.0, 0.0]], &[(0, 1), (1, 2)]);
    let (route, src) = plan_npc_route_with_mode(
        OblivionNavMode::ClassicPgrd,
        Some(&grid),
        fnv_nav::Space::Interior(0x5001),
        [0.0, -20.0, 96.0],
        [0.0, 300.0, 0.0],
        Some(&mut phys),
        None,
        &[],
    );
    assert_eq!(src, "classic_pgrd");
    assert!(
        route.is_some(),
        "ClassicPgrd must route down a walkable stepped staircase"
    );

    // Standing on step 1 (y=48, z=64) with step 0's vertical riser 16u higher at y=32 (only 16u behind
    // center, well inside the 22u capsule radius): stepping down to y=56 must NOT fail with frac=0!
    let mut npc = OblivionNpcAiState {
        form_id: FormId(0x0010_0001),
        cell_id: 0x5001,
        pos: [0.0, 56.0, 60.0],
        path_waypoints: vec![[0.0, 192.0, 0.0]],
        ..Default::default()
    };
    let rejected = apply_npc_live_steering(
        OblivionNavMode::ClassicPgrd,
        &mut npc,
        [0.0, 48.0, 64.0],
        &mut phys,
        &[],
    );
    assert!(
        !rejected,
        "ClassicPgrd capsule check must allow normal stair traversal without embedding in adjacent stair treads"
    );

    // Negative control 1: full-height solid wall MUST still reject!
    assert!(phys.world.add_static_box(99, [0.0, 260.0, 64.0], [100.0, 8.0, 64.0]));
    phys.world.update_queries();
    let mut wall_npc = OblivionNpcAiState {
        form_id: FormId(0x0010_0002),
        cell_id: 0x5001,
        pos: [0.0, 280.0, 0.0],
        path_waypoints: vec![[0.0, 320.0, 0.0]],
        ..Default::default()
    };
    assert!(
        apply_npc_live_steering(
            OblivionNavMode::ClassicPgrd,
            &mut wall_npc,
            [0.0, 230.0, 0.0],
            &mut phys,
            &[],
        ),
        "solid wall must still block ClassicPgrd capsule sweep"
    );

    // Negative control 2: cliff / void drop beyond landing (y > 420) MUST still reject!
    assert!(
        !los_walkable_clear(&mut phys, [0.0, 380.0, 0.0], [0.0, 560.0, 0.0], &[]),
        "void / cliff beyond floor must remain unwalkable"
    );
}

#[test]
fn control_1a_behind_start_drop_and_no_blind_direct_fallback() {
    let mut phys = make_phys();
    // Wide flat floor x in [-200, 600], y in [-200, 200]
    assert!(phys.world.add_static_box(1, [200.0, 0.0, -8.0], [400.0, 200.0, 8.0]));
    phys.world.update_queries();

    // Actor at x=80 is already ahead of w0 (x=0) along the clear corridor toward w1 (x=200) -> w2 (x=400).
    let grid = make_grid(
        0x5002,
        &[[0.0, 0.0, 0.0], [200.0, 0.0, 0.0], [400.0, 0.0, 0.0]],
        &[(0, 1), (1, 2)],
    );
    let (route, _) = plan_npc_route_with_mode(
        OblivionNavMode::ClassicPgrd,
        Some(&grid),
        fnv_nav::Space::Interior(0x5002),
        [80.0, 0.0, 0.0],
        [400.0, 0.0, 0.0],
        Some(&mut phys),
        None,
        &[],
    );
    let pts = route.expect("clear corridor must produce route");
    assert!(
        pts[0][0] >= 190.0,
        "behind-start w0=[0,0,0] must be dropped when w1=[200,0,0] is forward & clear; got {pts:?}"
    );

    // Negative control: solid pillar directly between actor [80, 30, 0] and w1 [200, 0, 0]
    // while w0 [0, 0, 0] -> w1 [200, 0, 0] is bypassed via w0 -> w3 [0, -100] -> w1:
    // w0 must NOT be dropped if direct segment from -> w1 is blocked!
    let mut phys_pillar = make_phys();
    assert!(phys_pillar.world.add_static_box(1, [200.0, 0.0, -8.0], [400.0, 250.0, 8.0]));
    assert!(phys_pillar.world.add_static_box(2, [140.0, 15.0, 64.0], [18.0, 45.0, 64.0]));
    phys_pillar.world.update_queries();
    let grid_detour = make_grid(
        0x5003,
        &[
            [60.0, 80.0, 0.0],
            [60.0, -90.0, 0.0],
            [240.0, -90.0, 0.0],
            [240.0, 20.0, 0.0],
        ],
        &[(0, 1), (1, 2), (2, 3)],
    );
    let (detour, _) = plan_npc_route_with_mode(
        OblivionNavMode::ClassicPgrd,
        Some(&grid_detour),
        fnv_nav::Space::Interior(0x5003),
        [95.0, 50.0, 0.0],
        [240.0, 20.0, 0.0],
        Some(&mut phys_pillar),
        None,
        &[],
    );
    let detour = detour.expect("detour route around pillar must succeed");
    assert!(
        detour.iter().any(|p| p[1] < -50.0),
        "pillar-blocked direct leg must not skip detour; got {detour:?}"
    );

    // Control 5 (no blind direct fallback when interior physics search fails):
    let mut phys_walled = make_phys();
    assert!(phys_walled.world.add_static_box(1, [160.0, 0.0, -8.0], [320.0, 200.0, 8.0]));
    // Full-width wall at x = 160 sealing the room completely
    assert!(phys_walled.world.add_static_box(2, [160.0, 0.0, 64.0], [10.0, 200.0, 64.0]));
    phys_walled.world.update_queries();
    let walled_grid = make_grid(0x5004, &[[0.0, 0.0, 0.0], [320.0, 0.0, 0.0]], &[(0, 1)]);
    let mut state = OblivionAiSystemState::default();
    state.pathgrids.insert(0x5004, walled_grid);
    state.npcs.insert(
        FormId(0x0020_0001),
        OblivionNpcAiState {
            form_id: FormId(0x0020_0001),
            cell_id: 0x5004,
            pos: [0.0, 0.0, 0.0],
            has_authored_packages: true,
            authoritative_package_id: Some(FormId(0x0090_0001)),
            current_package: Some(OblivionPackageType::Travel),
            package_target_cell: Some(0x5004),
            package_target_pos: Some([320.0, 0.0, 0.0]),
            ..Default::default()
        },
    );
    step_scripted_ai_with_nav(
        &mut state,
        0.1,
        |_| (false, false),
        OblivionNavMode::ClassicPgrd,
        fnv_nav::Space::Interior(0x5004),
        Some(&mut phys_walled),
        None,
        &[],
    );
    let npc = &state.npcs[&FormId(0x0020_0001)];
    assert!(
        npc.path_waypoints.is_empty() && npc.pos[0] < 10.0,
        "failed physical interior search must NOT blindly fall back to direct vec![dest] across a wall; pos={:?} wps={:?}",
        npc.pos,
        npc.path_waypoints
    );
}

#[test]
fn control_1b_hybrid_validates_closed_passage_and_updates_on_open_reclose() {
    let mut phys = make_phys();
    assert!(phys.world.add_static_box(1, [160.0, 0.0, -8.0], [360.0, 200.0, 8.0]));
    // Solid moveable barrier across the entire corridor at x=160
    assert!(phys.world.add_static_box(55, [160.0, 0.0, 64.0], [12.0, 200.0, 64.0]));
    phys.world.update_queries();

    let grid = make_grid(0x5010, &[[0.0, 0.0, 0.0], [320.0, 0.0, 0.0]], &[(0, 1)]);
    let (closed_route, _) = plan_npc_route_with_mode(
        OblivionNavMode::Hybrid,
        Some(&grid),
        fnv_nav::Space::Interior(0x5010),
        [0.0, 0.0, 0.0],
        [320.0, 0.0, 0.0],
        Some(&mut phys),
        None,
        &[],
    );
    assert!(
        closed_route.is_none(),
        "Hybrid must NOT return a PGRD path straight through a closed solid passage; got {closed_route:?}"
    );

    // Open the passage (release collider solidity) -> Hybrid AND ClassicPgrd must now succeed,
    // including when an authored PGRD node sits 35u below a raised open-passage floor slab!
    phys.world.set_ref_solid(55, false, false);
    assert!(phys.world.add_static_box(56, [160.0, 0.0, 17.5], [40.0, 200.0, 17.5]));
    phys.world.update_queries();
    let buried_grid = make_grid(
        0x5010,
        &[[0.0, 0.0, 0.0], [160.0, 0.0, 0.0], [320.0, 0.0, 0.0]],
        &[(0, 1), (1, 2)],
    );
    let (open_route, _) = plan_npc_route_with_mode(
        OblivionNavMode::Hybrid,
        Some(&buried_grid),
        fnv_nav::Space::Interior(0x5010),
        [0.0, 0.0, 0.0],
        [320.0, 0.0, 0.0],
        Some(&mut phys),
        None,
        &[],
    );
    assert!(
        open_route.is_some(),
        "Hybrid must traverse the passage once its collider opens"
    );
    let (classic_open_route, _) = plan_npc_route_with_mode(
        OblivionNavMode::ClassicPgrd,
        Some(&buried_grid),
        fnv_nav::Space::Interior(0x5010),
        [0.0, 0.0, 0.0],
        [320.0, 0.0, 0.0],
        Some(&mut phys),
        None,
        &[],
    );
    assert!(
        classic_open_route.is_some(),
        "ClassicPgrd must traverse an open passage even when a PGRD vertex lies 35u below the walkable floor slab"
    );

    // Re-close the passage -> Hybrid must block again!
    phys.world.set_ref_solid(55, true, false);
    phys.world.update_queries();
    let (reclosed_route, _) = plan_npc_route_with_mode(
        OblivionNavMode::Hybrid,
        Some(&grid),
        fnv_nav::Space::Interior(0x5010),
        [0.0, 0.0, 0.0],
        [320.0, 0.0, 0.0],
        Some(&mut phys),
        None,
        &[],
    );
    assert!(
        reclosed_route.is_none(),
        "Hybrid must reject the passage again after reclosing; got {reclosed_route:?}"
    );
}

#[test]
fn control_1b_leader_priority_over_followers_in_narrow_corridor_both_modes() {
    for mode in [OblivionNavMode::ClassicPgrd, OblivionNavMode::Hybrid] {
        // Test BOTH normal and reversed FormID order to prove zero ID-ordering bias!
        for reverse_ids in [false, true] {
            let (leader_id, f1_id, f2_id, f3_id) = if reverse_ids {
                (FormId(0x0040_0004), FormId(0x0040_0003), FormId(0x0040_0002), FormId(0x0040_0001))
            } else {
                (FormId(0x0040_0001), FormId(0x0040_0002), FormId(0x0040_0003), FormId(0x0040_0004))
            };

            let mut phys = make_phys();
            // Narrow 120u-wide corridor along +Y (x in [-60, 60], y in [-100, 700])
            assert!(phys.world.add_static_box(1, [0.0, 300.0, -8.0], [200.0, 450.0, 8.0]));
            assert!(phys.world.add_static_box(2, [-80.0, 300.0, 64.0], [20.0, 450.0, 64.0]));
            assert!(phys.world.add_static_box(3, [80.0, 300.0, 64.0], [20.0, 450.0, 64.0]));
            phys.world.update_queries();

            let grid = make_grid(
                0x5020,
                &[
                    [0.0, 0.0, 0.0],
                    [0.0, 120.0, 0.0],
                    [0.0, 300.0, 0.0],
                    [0.0, 560.0, 0.0],
                ],
                &[(0, 1), (1, 2), (2, 3)],
            );

            let mut state = OblivionAiSystemState::default();
            state.pathgrids.insert(0x5020, grid);
            // Leader starts at y=60 (ahead of w0=0, traveling to y=560); followers crowd right around y=20..70!
            state.npcs.insert(
                leader_id,
                OblivionNpcAiState {
                    form_id: leader_id,
                    cell_id: 0x5020,
                    pos: [0.0, 60.0, 0.0],
                    move_speed: 140.0,
                    has_authored_packages: true,
                    authoritative_package_id: Some(FormId(0x0091_0001)),
                    current_package: Some(OblivionPackageType::Travel),
                    package_target_cell: Some(0x5020),
                    package_target_pos: Some([0.0, 560.0, 0.0]),
                    ..Default::default()
                },
            );
            // Follower 1 follows Leader and starts slightly AHEAD of Leader in the narrow bottleneck!
            state.npcs.insert(
                f1_id,
                OblivionNpcAiState {
                    form_id: f1_id,
                    cell_id: 0x5020,
                    pos: [4.0, 100.0, 0.0],
                    move_speed: 140.0,
                    has_authored_packages: true,
                    authoritative_package_id: Some(FormId(0x0091_0002)),
                    current_package: Some(OblivionPackageType::Follow),
                    escort_target: Some(leader_id),
                    package_target_ref: Some(leader_id),
                    package_target_cell: Some(0x5020),
                    package_target_pos: Some([0.0, 60.0, 0.0]),
                    ..Default::default()
                },
            );
            for (fid, pos) in [(f2_id, [-20.0, 30.0, 0.0]), (f3_id, [22.0, 28.0, 0.0])] {
                state.npcs.insert(
                    fid,
                    OblivionNpcAiState {
                        form_id: fid,
                        cell_id: 0x5020,
                        pos,
                        move_speed: 140.0,
                        has_authored_packages: true,
                        authoritative_package_id: Some(FormId(0x0091_0003)),
                        current_package: Some(OblivionPackageType::Follow),
                        escort_target: Some(f1_id),
                        package_target_ref: Some(f1_id),
                        package_target_cell: Some(0x5020),
                        package_target_pos: Some([4.0, 100.0, 0.0]),
                        ..Default::default()
                    },
                );
            }

            for _ in 0..80 {
                // Keep follower target coordinates synced like the live host does each frame.
                let leader_pos = state.npcs[&leader_id].pos;
                let f1_pos = state.npcs[&f1_id].pos;
                state.npcs.get_mut(&f1_id).unwrap().package_target_pos = Some(leader_pos);
                state.npcs.get_mut(&f2_id).unwrap().package_target_pos = Some(f1_pos);
                state.npcs.get_mut(&f3_id).unwrap().package_target_pos = Some(f1_pos);

                step_scripted_ai_with_nav(
                    &mut state,
                    0.05,
                    |_| (false, false),
                    mode,
                    fnv_nav::Space::Interior(0x5020),
                    Some(&mut phys),
                    None,
                    &[],
                );
            }

            let leader_y = state.npcs[&leader_id].pos[1];
            assert!(
                leader_y >= 480.0,
                "mode={mode:?} reverse_ids={reverse_ids}: moving leader must not be pinned by her own followers in a narrow corridor; final leader_y={leader_y:.1}"
            );
        }
    }
}

#[test]
fn control_1b_rejected_motion_never_fires_package_completion() {
    let mut phys = make_phys();
    assert!(phys.world.add_static_box(1, [80.0, 0.0, -8.0], [300.0, 200.0, 8.0]));
    // Solid wall right between actor at x=0 and target at x=60
    assert!(phys.world.add_static_box(2, [30.0, 0.0, 64.0], [6.0, 200.0, 64.0]));
    phys.world.update_queries();

    let mut state = OblivionAiSystemState::default();
    let actor = FormId(0x0050_0001);
    let pkg = FormId(0x0092_0001);
    let target = FormId(0x0092_0002);
    state.npcs.insert(
        actor,
        OblivionNpcAiState {
            form_id: actor,
            cell_id: 0x5030,
            pos: [0.0, 0.0, 0.0],
            move_speed: 200.0,
            has_authored_packages: true,
            authoritative_package_id: Some(pkg),
            current_package: Some(OblivionPackageType::UseItemAt),
            package_target_ref: Some(target),
            package_target_cell: Some(0x5030),
            package_target_pos: Some([60.0, 0.0, 0.0]),
            // Pre-populate a stale waypoint across the wall to simulate a blocked step
            path_waypoints: vec![[60.0, 0.0, 0.0]],
            waypoint_idx: 0,
            ..Default::default()
        },
    );

    step_scripted_ai_with_nav(
        &mut state,
        0.5,
        |_| (false, false),
        OblivionNavMode::ClassicPgrd,
        fnv_nav::Space::Interior(0x5030),
        Some(&mut phys),
        None,
        &[],
    );
    assert!(
        state.npcs[&actor].last_step_rejected,
        "step across wall must be rejected"
    );
    let out = consume_pending_ai_outputs(&mut state);
    assert!(
        out.completed_packages.is_empty() && out.package_activations.is_empty(),
        "rejected motion across wall must NOT emit package completion or activation; out={out:?}"
    );
}


#[test]
fn control_1a_per_actor_door_authorization_override_and_oneshot_activation() {
    use fnv_esm::{LoadOrder, Plugin};
    use fnv_game::{Game, GameConfig, GameData};
    use fnv_sim::{FormStore, RefTable, SimConfig};

    fn sub(tag: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(6 + data.len());
        out.extend_from_slice(tag);
        out.extend_from_slice(&(data.len() as u16).to_le_bytes());
        out.extend_from_slice(data);
        out
    }
    fn cstr(s: &str) -> Vec<u8> {
        let mut v = s.as_bytes().to_vec();
        v.push(0);
        v
    }
    fn tes4_rec(sig: &[u8; 4], flags: u32, id: u32, body: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(20 + body.len());
        out.extend_from_slice(sig);
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend_from_slice(&flags.to_le_bytes());
        out.extend_from_slice(&id.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(body);
        out
    }
    fn tes4_grup(label: [u8; 4], gtype: u32, body: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(20 + body.len());
        out.extend_from_slice(b"GRUP");
        out.extend_from_slice(&((20 + body.len()) as u32).to_le_bytes());
        out.extend_from_slice(&label);
        out.extend_from_slice(&gtype.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(body);
        out
    }
    fn tes4_plugin(name: &str, masters: &[&str], groups: &[(&[u8; 4], Vec<u8>)]) -> Plugin {
        let mut hedr = Vec::new();
        hedr.extend_from_slice(&0.8f32.to_le_bytes());
        hedr.extend_from_slice(&0u32.to_le_bytes());
        hedr.extend_from_slice(&0x1000u32.to_le_bytes());
        let mut tes4_body = sub(b"HEDR", &hedr);
        for m in masters {
            tes4_body.extend_from_slice(&sub(b"MAST", &cstr(m)));
            tes4_body.extend_from_slice(&sub(b"DATA", &0u64.to_le_bytes()));
        }
        let mut bytes = tes4_rec(b"TES4", if masters.is_empty() { 1 } else { 0 }, 0, &tes4_body);
        for (sig, body) in groups {
            bytes.extend_from_slice(&tes4_grup(**sig, 0, body));
        }
        Plugin::parse(&bytes, name.to_string()).expect("synthetic TES4 plugin")
    }
    fn refr_door(id: u32, base: u32, lock: Option<(u8, u32)>, teleport: Option<u32>) -> Vec<u8> {
        let mut body = sub(b"NAME", &base.to_le_bytes());
        let mut data = [0u8; 24];
        data[0..4].copy_from_slice(&120.0f32.to_le_bytes());
        body.extend_from_slice(&sub(b"DATA", &data));
        if let Some((lvl, key)) = lock {
            let mut xloc = [0u8; 20];
            xloc[0] = lvl;
            xloc[4..8].copy_from_slice(&key.to_le_bytes());
            body.extend_from_slice(&sub(b"XLOC", &xloc));
        }
        if let Some(dest) = teleport {
            let mut xtel = [0u8; 32];
            xtel[0..4].copy_from_slice(&dest.to_le_bytes());
            body.extend_from_slice(&sub(b"XTEL", &xtel));
        }
        tes4_rec(b"REFR", 0, id, &body)
    }

    let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let schema = fnv_esm::Schema::load_dir(manifest.join("../../schemas/oblivion")).expect("schema");
    let fn_path = manifest.join("../../schemas/script/functions.json");
    let fn_json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&fn_path).expect("fn_json")).expect("parse fn_json");
    let fn_table = fnv_script::FunctionTable::load(&fn_path).expect("fn_table");

    // Controls 2, 3, 4, 5: misleadingly named unlocked door ("SecretWallPortcullis"), locked door
    // requiring key, load door (XTEL), and winning override plugin flipping lock state.
    let cell_id = 0x0000_0500u32;
    let key_base = 0x0000_0600u32;
    let door_unlocked_base = 0x0000_0610u32;
    let door_locked_base = 0x0000_0611u32;
    let npc_base = 0x0000_0620u32;
    let ref_unlocked = 0x0000_0701u32;
    let ref_locked = 0x0000_0702u32;
    let ref_load_door = 0x0000_0703u32;
    let actor_with_key = 0x0000_0801u32;
    let actor_no_key = 0x0000_0802u32;

    let mut door_group = tes4_rec(b"DOOR", 0, door_unlocked_base, &sub(b"EDID", &cstr("SecretWallPortcullis")));
    door_group.extend_from_slice(&tes4_rec(b"DOOR", 0, door_locked_base, &sub(b"EDID", &cstr("PlainWoodenDoor"))));
    let key_group = tes4_rec(b"KEYM", 0, key_base, &sub(b"EDID", &cstr("SynthRoomKey")));
    let npc_group = tes4_rec(b"NPC_", 0, npc_base, &sub(b"EDID", &cstr("SynthWalker")));

    let mut cell_children = refr_door(ref_unlocked, door_unlocked_base, None, None);
    cell_children.extend_from_slice(&refr_door(ref_locked, door_locked_base, Some((50, key_base)), None));
    cell_children.extend_from_slice(&refr_door(ref_load_door, door_unlocked_base, None, Some(ref_unlocked)));
    for a_ref in [actor_with_key, actor_no_key] {
        let mut abody = sub(b"NAME", &npc_base.to_le_bytes());
        abody.extend_from_slice(&sub(b"DATA", &[0u8; 24]));
        cell_children.extend_from_slice(&tes4_rec(b"ACHR", 0, a_ref, &abody));
    }
    let mut cell_block = tes4_rec(b"CELL", 0, cell_id, &sub(b"EDID", &cstr("SynthDoorRoom")));
    cell_block.extend_from_slice(&tes4_grup(cell_id.to_le_bytes(), 6, &tes4_grup(cell_id.to_le_bytes(), 9, &cell_children)));
    let cell_group = tes4_grup(0i32.to_le_bytes(), 2, &tes4_grup(0i32.to_le_bytes(), 3, &cell_block));

    let p0 = tes4_plugin(
        "DoorBase.esm",
        &[],
        &[
            (b"KEYM", key_group),
            (b"DOOR", door_group),
            (b"NPC_", npc_group),
            (b"CELL", cell_group),
        ],
    );

    let mut live = nvf_play::script::ScriptState::over_plugins(std::slice::from_ref(&p0));
    let plugins = [p0];
    let lo = LoadOrder::new(&plugins).expect("lo");
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let data = GameData::build(&lo, &schema, fn_table, &fn_json, &refs);
    let world = fnv_sim::World::new(&forms, &refs, SimConfig::default());
    let mut game = Game::new(&data, world, GameConfig::default());
    game.new_game();
    game.player_entered(Some(FormId(cell_id)));

    // Give the key ONLY to `actor_with_key` AND to `PLAYER_REF` — `actor_no_key` must NEVER borrow player's key!
    let _ = game.world.add_item(FormId(actor_with_key), FormId(key_base), 1);
    let _ = game.world.add_item(FormId::PLAYER_REF, FormId(key_base), 1);

    // Misleadingly named unlocked ordinary local door IS authorized (zero name heuristics!).
    assert!(actor_can_open_local_door(&game, FormId(actor_no_key), FormId(ref_unlocked)));
    // Locked door authorized ONLY for actor carrying the key (not actor_no_key even though player carries key!).
    assert!(actor_can_open_local_door(&game, FormId(actor_with_key), FormId(ref_locked)));
    assert!(!actor_can_open_local_door(&game, FormId(actor_no_key), FormId(ref_locked)));
    // Load door (XTEL) is never treated as a local swinging door exclusion.
    assert!(!actor_can_open_local_door(&game, FormId(actor_with_key), FormId(ref_load_door)));

    let doors_a = collect_actor_accessible_local_doors(
        &game,
        FormId(actor_with_key),
        [ref_unlocked, ref_locked, ref_load_door],
    );
    let doors_b = collect_actor_accessible_local_doors(
        &game,
        FormId(actor_no_key),
        [ref_unlocked, ref_locked, ref_load_door],
    );
    assert_eq!(doors_a, vec![ref_unlocked, ref_locked]);
    assert_eq!(doors_b, vec![ref_unlocked]);

    // Winning runtime lock change flips authorization immediately.
    let _ = game.world.unlock(FormId(ref_locked));
    assert!(actor_can_open_local_door(&game, FormId(actor_no_key), FormId(ref_locked)));
    assert!(actor_can_open_closed_local_door(&game, FormId(actor_no_key), FormId(ref_locked)));
    // Already-open doors MUST NOT be returned as closed activatable doors (never toggle an open door shut!).
    let _ = game.set_ref_open(FormId(ref_locked), true);
    assert!(!actor_can_open_closed_local_door(&game, FormId(actor_no_key), FormId(ref_locked)));
    let closed_only = collect_actor_closed_accessible_local_doors(
        &game,
        FormId(actor_no_key),
        [ref_unlocked, ref_locked, ref_load_door],
    );
    assert_eq!(closed_only, vec![ref_unlocked]);

    // Physical movement stops at closed authorized door, requests activation ONCE, then passes after open!
    let mut phys = make_phys();
    assert!(phys.world.add_static_box(1, [160.0, 0.0, -8.0], [320.0, 200.0, 8.0]));
    // Closed door collider at x=120 using ref_unlocked
    assert!(phys.world.add_static_box(ref_unlocked, [120.0, 0.0, 64.0], [8.0, 80.0, 64.0]));
    phys.world.update_queries();

    let grid = make_grid(cell_id, &[[0.0, 0.0, 0.0], [260.0, 0.0, 0.0]], &[(0, 1)]);
    let mut state = OblivionAiSystemState::default();
    state.pathgrids.insert(cell_id, grid);
    state.npcs.insert(
        FormId(actor_no_key),
        OblivionNpcAiState {
            form_id: FormId(actor_no_key),
            cell_id,
            pos: [90.0, 0.0, 0.0],
            move_speed: 140.0,
            has_authored_packages: true,
            authoritative_package_id: Some(FormId(0x0093_0001)),
            current_package: Some(OblivionPackageType::Travel),
            package_target_cell: Some(cell_id),
            package_target_pos: Some([260.0, 0.0, 0.0]),
            ..Default::default()
        },
    );

    let auth = [ref_unlocked];
    // Two independent actors reach the same closed collider in a single tick.
    let mut second = state.npcs[&FormId(actor_no_key)].clone();
    second.form_id = FormId(actor_with_key);
    second.pos[1] = 52.0;
    second.path_waypoints = vec![[260.0, 52.0, 0.0]];
    state.npcs.insert(second.form_id, second);
    step_scripted_ai_with_nav_and_doors(
        &mut state,
        0.2,
        |_| (false, false),
        OblivionNavMode::ClassicPgrd,
        fnv_nav::Space::Interior(cell_id),
        Some(&mut phys),
        None,
        |_| &auth,
    );
    let out1 = consume_pending_ai_outputs(&mut state);
    assert_eq!(out1.door_activations.len(), 2);
    for id in [actor_with_key, actor_no_key] {
        assert!(out1.door_activations.contains(&(FormId(id), FormId(ref_unlocked))));
    }
    assert!(state.npcs[&FormId(actor_no_key)].pos[0] < 100.0, "actor must stop before closed door");

    let rt = live.rt.as_mut().unwrap();
    let mut sim = nvf_play::sim::SimState {
        forms: rt.game.world.forms,
        refs: rt.game.world.placed,
        world: fnv_sim::World::new(rt.game.world.forms, rt.game.world.placed, Default::default()),
    };
    let door = FormId(ref_unlocked);
    let requests = out1.door_activations;
    nvf_play::script::with_world(rt, &mut sim, |rt| {
        rt.game.new_game();
        rt.game.player_entered(Some(FormId(cell_id)));
        use crate::ai::dispatch_local_doors;
        assert_eq!(dispatch_local_doors(&mut rt.game, requests.clone()), 1);
        assert_eq!(dispatch_local_doors(&mut rt.game, requests), 0);
        let locked = FormId(ref_locked);
        let actor = FormId(actor_no_key);
        rt.game.world.unlock(locked).unwrap();
        assert!(actor_can_open_closed_local_door(&rt.game, actor, locked));
        rt.game.world.lock(locked, Some(100)).unwrap();
        assert_eq!(dispatch_local_doors(&mut rt.game, [(actor, locked)]), 0);
        assert!(!rt.game.world.peek(locked).unwrap().open);
    });
    assert!(sim.world.peek(door).is_some_and(|s| s.open), "two requests closed the door");

    // Tick 2 (door still animating closed): MUST NOT spam activation again while on cooldown!
    step_scripted_ai_with_nav_and_doors(
        &mut state,
        0.2,
        |_| (false, false),
        OblivionNavMode::ClassicPgrd,
        fnv_nav::Space::Interior(cell_id),
        Some(&mut phys),
        None,
        |_| &auth,
    );
    let out2 = consume_pending_ai_outputs(&mut state);
    assert!(state.npcs[&FormId(actor_no_key)].pos[0] < 100.0);
    assert!(out2.door_activations.is_empty(), "door activation must fire once per cooldown");

    // Collision clearance follows animation separately from the logical open flag.
    state.npcs.remove(&FormId(actor_with_key));
    phys.world.set_ref_solid(ref_unlocked, false, false);
    phys.world.update_queries();
    for _ in 0..20 {
        step_scripted_ai_with_nav_and_doors(
            &mut state,
            0.1,
            |_| (false, false),
            OblivionNavMode::ClassicPgrd,
            fnv_nav::Space::Interior(cell_id),
            Some(&mut phys),
            None,
            |_| &auth,
        );
    }
    assert!(
        state.npcs[&FormId(actor_no_key)].pos[0] >= 210.0,
        "actor must walk through authorized door once physically open; pos={:?}",
        state.npcs[&FormId(actor_no_key)].pos
    );
}

#[test]
fn control_1b_elevated_wall_switch_topology_invalidation_and_cold_reload() {
    let mut phys = make_phys();
    assert!(phys.world.add_static_box(1, [120.0, 0.0, -8.0], [300.0, 200.0, 8.0]));
    phys.world.update_queries();

    let cell = 0x5040u32;
    let other_cell = 0x5041u32;
    let grid = make_grid(cell, &[[0.0, 0.0, 0.0], [160.0, 0.0, 0.0]], &[(0, 1)]);
    let mut state = OblivionAiSystemState::default();
    state.pathgrids.insert(cell, grid);
    let actor = FormId(0x0060_0001);
    let bystander = FormId(0x0060_0002);
    let pkg = FormId(0x0094_0001);
    let switch_ref = FormId(0x0094_0002);

    // Wall-mounted switch at z = +76u above the z = 0 floor: actor must walk on the floor,
    // never levitate upward, and complete UseItemAt cleanly from floor level!
    state.npcs.insert(
        actor,
        OblivionNpcAiState {
            form_id: actor,
            cell_id: cell,
            pos: [0.0, 0.0, 0.0],
            move_speed: 160.0,
            has_authored_packages: true,
            authoritative_package_id: Some(pkg),
            current_package: Some(OblivionPackageType::UseItemAt),
            package_target_ref: Some(switch_ref),
            package_target_cell: Some(cell),
            package_target_pos: Some([200.0, 0.0, 76.0]),
            ..Default::default()
        },
    );
    state.npcs.insert(
        bystander,
        OblivionNpcAiState {
            form_id: bystander,
            cell_id: other_cell,
            pos: [10.0, 10.0, 0.0],
            path_waypoints: vec![[90.0, 10.0, 0.0]],
            ..Default::default()
        },
    );

    // Step partway, then test active route invalidation scoped to `cell` only.
    step_scripted_ai_with_nav(
        &mut state,
        0.2,
        |_| (false, false),
        OblivionNavMode::Hybrid,
        fnv_nav::Space::Interior(cell),
        Some(&mut phys),
        None,
        &[],
    );
    assert!(!state.npcs[&actor].path_waypoints.is_empty());
    invalidate_cell_actor_routes(&mut state, Some(fnv_nav::Space::Interior(cell)));
    assert!(state.npcs[&actor].path_waypoints.is_empty(), "affected cell actor routes must invalidate");
    assert!(
        !state.npcs[&bystander].path_waypoints.is_empty(),
        "unrelated cell actor routes must remain untouched"
    );

    // Walk to completion: verify actor never levitates above z=10 and emits exactly one activation + Done!
    let mut activations = 0usize;
    let mut completions = 0usize;
    for _ in 0..30 {
        step_scripted_ai_with_nav(
            &mut state,
            0.1,
            |_| (false, false),
            OblivionNavMode::Hybrid,
            fnv_nav::Space::Interior(cell),
            Some(&mut phys),
            None,
            &[],
        );
        assert!(
            state.npcs[&actor].pos[2] <= 10.0,
            "actor must stay grounded on floor when approaching wall switch; z={}",
            state.npcs[&actor].pos[2]
        );
        let out = consume_pending_ai_outputs(&mut state);
        activations += out.package_activations.len();
        completions += out.completed_packages.len();
    }
    assert_eq!(activations, 1, "wall switch UseItemAt must emit exactly one activation");
    assert_eq!(completions, 1, "wall switch UseItemAt must complete exactly once");

    // Control 7: cold save/restore preserves completed state without keeping stale transient routes.
    let payload = state.save_payload();
    let mut restored = OblivionAiSystemState::default();
    restored.restore_payload(payload);
    assert_eq!(restored.npcs[&actor].packages_completed, 1);
    assert!(restored.npcs[&actor].path_waypoints.is_empty());
    assert!(restored.npcs[&actor].blocked_edges.is_empty());

    // Wall-embedded switch (pivot 3u inside wall face at x=200, z=+76) in ClassicPgrd:
    // resolves a walkable stand point in front of the wall and activates cleanly without
    // allowing access to targets behind a separate distant wall!
    let mut phys_wall = make_phys();
    assert!(phys_wall.world.add_static_box(1, [100.0, 0.0, -8.0], [200.0, 200.0, 8.0]));
    // Wall spanning x in [198, 222], z in [0, 160]; switch pivot sits 3u inside at x=201, z=76!
    assert!(phys_wall.world.add_static_box(2, [210.0, 0.0, 80.0], [12.0, 200.0, 80.0]));
    phys_wall.world.update_queries();
    let grid_wall = make_grid(cell, &[[0.0, 0.0, 0.0], [140.0, 0.0, 0.0]], &[(0, 1)]);
    let mut st_wall = OblivionAiSystemState::default();
    st_wall.pathgrids.insert(cell, grid_wall);
    st_wall.npcs.insert(
        actor,
        OblivionNpcAiState {
            form_id: actor,
            cell_id: cell,
            pos: [0.0, 0.0, 0.0],
            move_speed: 160.0,
            has_authored_packages: true,
            authoritative_package_id: Some(pkg),
            current_package: Some(OblivionPackageType::UseItemAt),
            package_target_ref: Some(switch_ref),
            package_target_cell: Some(cell),
            package_target_pos: Some([201.0, 0.0, 76.0]),
            ..Default::default()
        },
    );
    let mut wall_acts = 0usize;
    for _ in 0..30 {
        step_scripted_ai_with_nav(
            &mut st_wall,
            0.1,
            |_| (false, false),
            OblivionNavMode::ClassicPgrd,
            fnv_nav::Space::Interior(cell),
            Some(&mut phys_wall),
            None,
            &[],
        );
        wall_acts += consume_pending_ai_outputs(&mut st_wall).package_activations.len();
    }
    assert_eq!(wall_acts, 1, "wall-flush switch (3u inside wall face) must activate cleanly in ClassicPgrd");
}

fn package_probe(
    mode: OblivionNavMode,
    kind: OblivionPackageType,
    goal: [f32; 3],
    stale: bool,
    barrier: u32,
    center: [f32; 3],
    half: [f32; 3],
) -> (bool, usize, usize, [f32; 3]) {
    let mut phys = make_phys();
    assert!(phys.world.add_static_box(1, [0., 0., -8.], [300., 200., 8.]));
    assert!(phys.world.add_static_box(barrier, center, half));
    if stale {
        for (id, y) in [(4, 26.), (5, -26.)] {
            assert!(phys.world.add_static_box(id, [0., y, 64.], [200., 2., 64.]));
        }
    }
    phys.world.update_queries();
    let mut state = OblivionAiSystemState::default();
    let actor = FormId(302);
    state.npcs.insert(
        actor,
        OblivionNpcAiState {
            form_id: actor,
            cell_id: 300,
            pos: [0.; 3],
            move_speed: 200.,
            has_authored_packages: true,
            authoritative_package_id: Some(FormId(303)),
            current_package: Some(kind),
            package_target_ref: Some(FormId(304)),
            package_target_cell: Some(300),
            package_target_pos: Some(goal),
            path_waypoints: if stale { vec![goal] } else { vec![] },
            ..Default::default()
        },
    );
    step_scripted_ai_with_nav(
        &mut state,
        0.5,
        |_| (false, false),
        mode,
        fnv_nav::Space::Interior(300),
        Some(&mut phys),
        None,
        &[],
    );
    let out = consume_pending_ai_outputs(&mut state);
    let npc = &state.npcs[&actor];
    (
        npc.last_step_rejected,
        out.completed_packages.len(),
        out.package_activations.len(),
        npc.pos,
    )
}
#[test]
fn boxed_stale_step_cannot_bypass_a_closed_door() {
    for mode in [
        OblivionNavMode::Hybrid,
        OblivionNavMode::RuntimeNavMesh,
        OblivionNavMode::ClassicPgrd,
    ] {
        let result = package_probe(
            mode,
            OblivionPackageType::UseItemAt,
            [60., 0., 0.],
            true,
            401,
            [30., 0., 64.],
            [6., 150., 64.],
        );
        assert_eq!(result, (true, 0, 0, [0.; 3]), "{mode:?}");
    }
}
#[test]
fn stationary_packages_require_reachable_interactions() {
    for mode in [
        OblivionNavMode::ClassicPgrd,
        OblivionNavMode::Hybrid,
        OblivionNavMode::RuntimeNavMesh,
    ] {
        for kind in [OblivionPackageType::UseItemAt, OblivionPackageType::Find] {
            for (id, center, half) in [
                (401, [32., 0., 64.], [1., 90., 64.]),
                (402, [39., 0., 64.], [2., 80., 64.]),
                (403, [0., 0., 60.], [100., 100., 2.]),
            ] {
                let result = package_probe(mode, kind, [44., 0., 76.], false, id, center, half);
                assert_eq!((result.1, result.2), (0, 0), "{mode:?} {kind:?} {id}");
            }
            let flush = package_probe(mode, kind, [44., 0., 76.], false, 405, [49., 0., 64.], [6., 80., 64.]);
            assert_eq!((flush.1, flush.2), (1, 1), "{mode:?} {kind:?}");
        }
    }
}

#[test]
fn all_modes_reject_a_gap_even_when_the_endpoint_has_a_floor() {
    let mut phys = make_phys();
    for (id, x) in [(1, 0.), (2, 100.)] {
        assert!(phys.world.add_static_box(id, [x, 0., -8.], [24., 100., 8.]));
    }
    phys.world.update_queries();
    for mode in [
        OblivionNavMode::ClassicPgrd,
        OblivionNavMode::Hybrid,
        OblivionNavMode::RuntimeNavMesh,
    ] {
        let mut npc = OblivionNpcAiState {
            pos: [100., 0., 0.],
            tentative_arrival: Some((Some(OblivionPackageType::Travel), false)),
            ..Default::default()
        };
        assert!(apply_npc_live_steering(mode, &mut npc, [0.; 3], &mut phys, &[]));
        assert!(npc.last_step_rejected);
        assert_eq!(npc.pos, [0.; 3]);
        assert!(npc.tentative_arrival.is_none());
    }
}
