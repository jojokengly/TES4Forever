//! T264 — Quest Pilot Blockers (Dark08 Walk-Up Softlock, Dark04/05 Multi-Level Interior PGRD,
//! TG11 `NoTriangle` & Unlocked Portal Preference, 3-Replan Detour & Waypoint Stall) +
//! Wave 11/12 Parity Polish (`B58` Horse Saddle Height, `B59` Chapel Altar Disease Cure,
//! `B55` Brewed Poison `5s`, Cuirass Wear, Altar Initial Effects, Long Fast-Travel Clock).

use bevy::math::Affine3A;
use bevy::prelude::*;
use fnv_combat::oblivion::{
    degrade_armor_on_hit_for_skill, degrade_armor_slot_roll_for_skill, piece_armor_rating_exact,
    ArmorPiece, OblivionWeaponKind, OblivionWeaponMaterial,
};
use fnv_game::oblivion_living_world::{pray_at_chapel_altar_on_game, ChapelPrayerOutcome};
use fnv_game::oblivion_magic::{
    preview_craft_alchemy, ApparatusLoadout, CastDelivery, CraftedKind, EffectItemDef,
    IngredientDef, MagicSchool, OblivionMagicData, OblivionMagicEffectDef, SpellDef, SpellType,
};
use fnv_game::oblivion_rpg::{MasteryTier, OblivionAttribute, OblivionCharacterState, OblivionSkill};
use fnv_game::oblivion_systems::OblivionPackageType;
use fnv_nav::graph::DoorEdge;
use fnv_nav::pathgrid::PathGrids;
use fnv_nav::{Follower, Leg, NavGraph, Path, PathError, PathParams, Place, Space};
use fnv_nif::anim::{Channel, TransformTrack};
use fnv_phys::{PhysParams, PhysWorld};
use fnv_sim::forms::FormStore;
use fnv_sim::{FormId, RefTable, World as SimWorld};
use fnv_world::pathgrid::{PathGrid, PathGridPoint};
use nvf_assets::actor::PreparedSkeleton;
use nvf_assets::anim_blend::{Animator, Mode};
use nvf_assets::anim_play::Clip;
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::Arc;

use crate::ai::{
    consume_pending_ai_outputs, package_wants_movement, step_scripted_ai, OblivionAiSystemState,
    OblivionNpcAiState,
};
use crate::navmesh::find_portal_chain;
use crate::oblivion_combat::OblivionCombatState;
use crate::oblivion_magic::{sync_player_passive_diseases, OblivionMagicRuntime};
use crate::oblivion_menu::journal_map::oblivion_fast_travel_hours;
use crate::oblivion_menu::live_submenus::known_effect_sigs_for_player;
use crate::pilot::{approach, splice_stuck_detour, ExteriorProgress};

fn empty_oblivion_game_data() -> fnv_game::data::GameData {
    let lo = fnv_esm::LoadOrder::new(&[]).unwrap();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    let schema = fnv_esm::schema::Schema::load_dir(root.join("oblivion")).unwrap();
    let table = fnv_script::FunctionTable::builtin().expect("builtin table");
    let json: serde_json::Value =
        serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).unwrap();
    let refs = RefTable::default();
    let mut data = fnv_game::data::GameData::build(&lo, &schema, table, &json, &refs);
    data.header_format = fnv_esm::raw::HeaderFormat::Tes4;
    data
}

fn find_installed_oblivion_data() -> Option<PathBuf> {
    let root = std::env::var("NVF_OBLIVION_DATA").ok()?;
    let dir = PathBuf::from(root).join("Data");
    dir.join("Oblivion.esm").is_file().then_some(dir)
}

fn sample_effect_def(id: u32, sig: [u8; 4], name: &str, base_cost: f32) -> OblivionMagicEffectDef {
    OblivionMagicEffectDef {
        form_id: FormId(id),
        edid: std::str::from_utf8(&sig).unwrap_or("EFF").into(),
        sig,
        name: name.into(),
        description: String::new(),
        model_path: String::new(),
        icon_path: String::new(),
        flags: 0x0001 | 0x0004,
        base_cost,
        associated_item: FormId(0),
        school: MagicSchool::Destruction,
        resist_value: -1,
        counter_effect_count: 0,
        counter_effects: Vec::new(),
        light_id: FormId(0),
        projectile_speed: 0.0,
        enchant_effect_id: FormId(0),
        enchant_shader_id: FormId(0),
        casting_sound_id: FormId(0),
        bolt_sound_id: FormId(0),
        hit_sound_id: FormId(0),
        area_sound_id: FormId(0),
        ce_enchant_factor: 1.0,
        ce_barter_factor: 1.0,
    }
}

pub(super) fn make_test_clip(tracks: &[(&str, [f32; 3], i32)], len: f32) -> Arc<Clip> {
    Arc::new(Clip {
        name: "test".into(),
        start: 0.0,
        stop: len,
        frequency: 1.0,
        cycle_type: 0,
        tracks: tracks
            .iter()
            .map(|(n, t, _)| {
                let tt = TransformTrack {
                    translation: Channel::Static(Some(*t)),
                    rotation: Channel::Static(None),
                    euler: None,
                    scale: Channel::Static(None),
                    per_cycle: None,
                };
                (n.to_string(), Arc::new(tt))
            })
            .collect(),
        priorities: tracks.iter().map(|t| t.2).collect(),
        skipped: 0,
        accum_root: Some("Bip01".into()),
        text_keys: Vec::new(),
        visibility: Vec::new(),
        emitters: Vec::new(),
        materials: Vec::new(),
        free: Vec::new(),
        free_visibility: Vec::new(),
        lights: Vec::new(),
        head_track: None,
    })
}

fn pgrd_pt(pos: [f32; 3], connection_count: u8) -> PathGridPoint {
    PathGridPoint {
        pos,
        connection_count,
        auto_generated: false,
        enabled: true,
    }
}

// ---------------------------------------------------------------------------
// A1. Dark08 Stage 15 Softlock — `StartConversation` Walk-Up Arrival
// ---------------------------------------------------------------------------

#[test]
fn t264_a1_dialogue_package_and_walk_up_greet_arrives_without_softlock() {
    assert!(
        package_wants_movement(OblivionPackageType::Dialogue),
        "Dialogue packages must allow speaker movement so StartConversation greetings complete"
    );

    let cell = 0x0003_64A8u32;
    let speaker = FormId(0x0002_6F1C);
    let mut state = OblivionAiSystemState::default();
    state.player_pos = [100.0, 0.0, 0.0];
    state.player_cell_id = cell;

    // Even while assigned a passive Sleep package, an active `StartConversation` walk-up
    // speaker must walk straight to the player and emit `walk_up_arrivals`.
    let mut npc = OblivionNpcAiState {
        form_id: speaker,
        cell_id: cell,
        pos: [620.0, 0.0, 0.0],
        current_package: Some(OblivionPackageType::Sleep),
        walk_up_greet_active: true,
        ..Default::default()
    };
    state.npcs.insert(speaker, npc.clone());

    let mut arrived = false;
    for _ in 0..80 {
        step_scripted_ai(&mut state, 0.05, |_| (false, false));
        let out = consume_pending_ai_outputs(&mut state);
        if out.walk_up_arrivals.contains(&speaker) {
            arrived = true;
            break;
        }
    }
    assert!(
        arrived,
        "walk_up_greet speaker must walk within reach and emit walk_up_arrivals"
    );
    let final_pos = state.npcs[&speaker].pos;
    let dist = (final_pos[0] - state.player_pos[0]).hypot(final_pos[1] - state.player_pos[1]);
    assert!(
        dist <= 305.0,
        "speaker should have walked within greeting reach, got dist={dist:.1}"
    );

    // Fallback: if the speaker cannot physically close the gap in the same cell while
    // `DisablePlayerControls` holds input, the 6s timeout still delivers `walk_up_arrivals`
    // so scripted cutscenes never deadlock.
    let mut stuck_state = OblivionAiSystemState::default();
    stuck_state.player_pos = [0.0, 0.0, 0.0];
    stuck_state.player_cell_id = cell;
    stuck_state.player_controls_disabled = true;
    npc.pos = [5000.0, 0.0, 0.0];
    npc.walk_up_greet_elapsed = 0.0;
    stuck_state.npcs.insert(speaker, npc.clone());

    let mut timed_out_arrival = false;
    for _ in 0..130 {
        step_scripted_ai(&mut stuck_state, 0.05, |_| (false, false));
        let out = consume_pending_ai_outputs(&mut stuck_state);
        if out.walk_up_arrivals.contains(&speaker) {
            timed_out_arrival = true;
            break;
        }
    }
    assert!(
        timed_out_arrival,
        "same-cell walk-up greet must fail-safe arrive after 6s when player controls are disabled"
    );

    // Negative control: when player controls are NOT disabled, a distant same-cell speaker
    // must walk into reach rather than firing conversation remotely from across a dungeon.
    let mut free_state = OblivionAiSystemState::default();
    free_state.player_pos = [0.0, 0.0, 0.0];
    free_state.player_cell_id = cell;
    free_state.player_controls_disabled = false;
    npc.pos = [2200.0, 0.0, 0.0];
    npc.walk_up_greet_elapsed = 0.0;
    free_state.npcs.insert(speaker, npc);

    for _ in 0..140 {
        // 7.0s > 6.0s fallback timeout; speaker covers ~1120u so still > 1000u away.
        step_scripted_ai(&mut free_state, 0.05, |_| (false, false));
        let out = consume_pending_ai_outputs(&mut free_state);
        assert!(
            out.walk_up_arrivals.is_empty(),
            "free-roam StartConversation speaker must not fire remotely before entering 300u reach"
        );
    }
    let mut walked_arrival = false;
    for _ in 0..200 {
        step_scripted_ai(&mut free_state, 0.05, |_| (false, false));
        let out = consume_pending_ai_outputs(&mut free_state);
        if out.walk_up_arrivals.contains(&speaker) {
            walked_arrival = true;
            break;
        }
    }
    assert!(walked_arrival, "free-roam speaker must still arrive once within 300u reach");
    let final_dist = free_state.npcs[&speaker].pos[0].hypot(free_state.npcs[&speaker].pos[1]);
    assert!(
        final_dist <= 305.0,
        "free-roam speaker must fire within 300u reach, got dist={final_dist:.1}"
    );
}

// ---------------------------------------------------------------------------
// A2. Dark04 / Dark05 — Multi-Level Interior PGRD Same-Floor Snapping
// ---------------------------------------------------------------------------

#[test]
fn t264_a2_multilevel_interior_pgrd_routes_up_stairs_instead_of_ceiling_snap() {
    // Reproduces CheydinhalSanctuary vertical geometry:
    // - Lower floor at z = 6128: node 0 at (4425, 94, 6128), directly 216u beneath the target!
    // - Stairway climbing via nodes 1..=2 to upper floor z = 6384: node 3 at (4173, 414, 6384)
    //   which is 408u away horizontally but on the SAME floor (|dz| = 40u).
    let cell = 151_601u32;
    let space = Space::Interior(cell);
    let pg = PathGrid {
        cell,
        form_id: cell + 1,
        points: vec![
            pgrd_pt([4425.0, 94.0, 6128.0], 1),
            pgrd_pt([4300.0, 220.0, 6220.0], 2),
            pgrd_pt([4220.0, 320.0, 6310.0], 2),
            pgrd_pt([4173.0, 414.0, 6384.0], 1),
        ],
        adjacency: vec![vec![1], vec![0, 2], vec![1, 3], vec![2]],
        inter_cell: Vec::new(),
        ref_links: Vec::new(),
    };
    let grids = PathGrids::assemble(BTreeMap::from([(cell, pg)]), |c| Some(Space::Interior(c)));
    let nav = NavGraph::default();
    let params = PathParams::default();

    let from = Place { space, pos: [4439.0, 104.0, 6129.0] };
    let goal = Place { space, pos: [4424.0, 95.0, 6344.0] };
    let path = grids.route(from, goal, &params, &nav).expect("multi-level path");
    assert_eq!(path.legs.len(), 1);
    assert!(
        path.legs[0].points.iter().any(|p| p[2] >= 6300.0 && p[2] != 6344.0),
        "goal snap must climb up the stairs to an upper-floor node (z>=6300) instead of lower-floor z=6128 (got {:?})",
        path.legs[0].points
    );
    assert!(
        path.legs[0].points.len() >= 4,
        "path must traverse stair nodes to upper floor, got {:?}",
        path.legs[0].points
    );
}

#[test]
fn t264_a2_installed_cheydinhal_sanctuary_routes_to_upper_floor() {
    let Some(data_dir) = find_installed_oblivion_data() else {
        return;
    };
    let esm = data_dir.join("Oblivion.esm");
    let plugins = [fnv_esm::Plugin::open(&esm).expect("open Oblivion.esm")];
    let lo = fnv_esm::LoadOrder::new(&plugins).expect("load order");
    let schema_dir = fnv_esm::schema::schema_dir_for(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas"),
        fnv_esm::HeaderFormat::Tes4,
    );
    let schema = fnv_esm::Schema::load_dir(&schema_dir).expect("TES4 schema");
    let index = fnv_world::WorldIndex::build(&lo, &schema);
    let mut nav = NavGraph::default();
    let grids = PathGrids::load(&lo, &schema, &index, &mut nav);

    let space = Space::Interior(151_601);
    let from = Place { space, pos: [4439.0, 104.0, 6129.0] };
    let goal = Place { space, pos: [4424.0, 95.0, 6344.0] };
    let path = grids
        .route(from, goal, &PathParams::default(), &nav)
        .expect("CheydinhalSanctuary upper-floor route");
    let end = *path.legs.last().unwrap().points.last().unwrap();
    assert!(
        end[2] >= 6300.0,
        "CheydinhalSanctuary route must climb to upper sanctuary floor (z>=6300), got {end:?}"
    );
}

// ---------------------------------------------------------------------------
// A3. TG11 `NoTriangle` Alcove Start Recovery + Unlocked Portal Preference
// ---------------------------------------------------------------------------

#[test]
fn t264_a3_interior_alcove_start_recovers_and_far_goal_preserves_notriangle() {
    let cell = 614_954u32;
    let space = Space::Interior(cell);
    let pg = PathGrid {
        cell,
        form_id: cell + 1,
        points: vec![
            pgrd_pt([-158.0, -4076.0, 46.5], 1),
            pgrd_pt([100.0, -4076.0, 46.5], 1),
        ],
        adjacency: vec![vec![1], vec![0]],
        inter_cell: Vec::new(),
        ref_links: Vec::new(),
    };
    let grids = PathGrids::assemble(BTreeMap::from([(cell, pg)]), |c| Some(Space::Interior(c)));
    let nav = NavGraph::default();
    let params = PathParams::default();

    let alcove_start = Place { space, pos: [-1346.9, -4076.7, 46.5] };
    let exit_door = Place { space, pos: [-1335.0, -3952.0, 46.5] }; // 125u away in same space
    let short_path = approach(&grids, alcove_start, exit_door, &params, &nav)
        .expect("short-range direct leg to alcove exit door must recover from NoTriangle");
    assert_eq!(short_path.legs.len(), 1);
    assert_eq!(short_path.legs[0].points.len(), 2);

    let on_grid_goal = Place { space, pos: [100.0, -4076.0, 46.5] };
    let bridge_path = approach(&grids, alcove_start, on_grid_goal, &params, &nav)
        .expect("alcove start within 2048u of connected interior PGRD must bridge cleanly");
    assert!(!bridge_path.legs.is_empty());

    // Conversely, a far off-grid interior GOAL (no nearby PGRD) must keep ClassicPgrd's
    // faithful `NoTriangle { which: "goal" }` contract.
    let far_off_grid_goal = Place { space, pos: [4500.0, 3780.0, -711.0] };
    let on_grid_start = Place { space, pos: [-158.0, -4076.0, 46.5] };
    let err = approach(&grids, on_grid_start, far_off_grid_goal, &params, &nav)
        .expect_err("far off-grid interior goal must remain NoTriangle");
    assert!(matches!(err, PathError::NoTriangle { which: "goal", .. }));
}

#[test]
fn t264_a3_find_portal_chain_prefers_unlocked_door_over_closer_locked_door() {
    let c1 = 0x0001_0001u32;
    let c2 = 0x0001_0002u32;
    let from_space = Space::Interior(c1);
    let to_space = Space::Interior(c2);
    let mut grids = PathGrids::assemble(
        BTreeMap::from([
            (
                c1,
                PathGrid {
                    cell: c1,
                    form_id: c1 + 10,
                    points: vec![pgrd_pt([0.0, 0.0, 0.0], 0)],
                    adjacency: vec![vec![]],
                    inter_cell: Vec::new(),
                    ref_links: Vec::new(),
                },
            ),
            (
                c2,
                PathGrid {
                    cell: c2,
                    form_id: c2 + 10,
                    points: vec![pgrd_pt([0.0, 0.0, 0.0], 0)],
                    adjacency: vec![vec![]],
                    inter_cell: Vec::new(),
                    ref_links: Vec::new(),
                },
            ),
        ]),
        |c| Some(Space::Interior(c)),
    );
    let mut nav = NavGraph::default();
    let locked_door = 0xAA00_0001u32;
    let unlocked_door = 0xAA00_0002u32;
    grids.connect(
        Place { space: from_space, pos: [50.0, 0.0, 0.0] },
        Place { space: to_space, pos: [0.0, 0.0, 0.0] },
        DoorEdge {
            door: locked_door,
            to_door: 0,
            arrival: [0.0, 0.0, 0.0],
            arrival_heading: 0.0,
            to: 0,
            door_at: Some([50.0, 0.0, 0.0]),
        },
    );
    grids.connect(
        Place { space: from_space, pos: [220.0, 0.0, 0.0] },
        Place { space: to_space, pos: [0.0, 0.0, 0.0] },
        DoorEdge {
            door: unlocked_door,
            to_door: 0,
            arrival: [0.0, 0.0, 0.0],
            arrival_heading: 0.0,
            to: 0,
            door_at: Some([220.0, 0.0, 0.0]),
        },
    );
    nav.door_locks.insert(
        locked_door,
        fnv_nav::graph::DoorLock {
            level: 50,
            key: None,
        },
    );
    let params = PathParams {
        doors: true,
        opens_doors: true,
        open_locked: true,
        ..Default::default()
    };
    let chain = find_portal_chain(
        &grids,
        &nav,
        Place { space: from_space, pos: [0.0, 0.0, 0.0] },
        Place { space: to_space, pos: [0.0, 0.0, 0.0] },
        &params,
    )
    .expect("portal chain");
    assert_eq!(chain.len(), 1);
    assert_eq!(
        chain[0].1.door, unlocked_door,
        "equal-hop portal chain must prefer unlocked door over closer locked door"
    );
}

// ---------------------------------------------------------------------------
// A4. 3-Replan Local Detour & Waypoint Stall Detection
// ---------------------------------------------------------------------------

#[test]
fn t264_a4_waypoint_stall_and_local_obstacle_detour_recovery() {
    // 1. Waypoint stall detects slow sideways cliff-sliding that never closes >=24u in 6s.
    let mut prog = ExteriorProgress::default();
    assert!(!prog.waypoint_stalled(0.0, 0, 1, 200.0));
    assert!(!prog.waypoint_stalled(3.0, 0, 1, 190.0));
    assert!(!prog.waypoint_stalled(5.9, 0, 1, 182.0));
    assert!(
        prog.waypoint_stalled(6.1, 0, 1, 182.0),
        "6s without closing 24u on active waypoint must trigger stall recovery"
    );
    // Genuine forward progress resets the stall timer.
    assert!(!prog.waypoint_stalled(6.2, 0, 1, 140.0));
    assert!(!prog.waypoint_stalled(11.0, 0, 1, 130.0));

    // 2. Local RuntimeNavMesh detour splices around a static wall blocking a straight PGRD leg.
    let mut phys = nvf_play::phys::PhysState::default();
    phys.world = nvf_play::phys::deferred::DeferredWorld::new(PhysWorld::new(PhysParams::default()));
    assert!(phys.world.add_static_box(1, [320.0, 240.0, -8.0], [320.0, 240.0, 8.0]));
    // Static pillar blocking direct straight line from (80, 240, 0) to (460, 240, 0)
    assert!(phys.world.add_static_box(2, [270.0, 240.0, 64.0], [36.0, 64.0, 64.0]));
    phys.world.update_queries();

    let space = Space::Interior(0x5555_1301);
    let mut follower = Follower::new(Path {
        legs: vec![Leg {
            space,
            points: vec![[80.0, 240.0, 0.0], [460.0, 240.0, 0.0]],
            door: None,
            corridor: Vec::new(),
            door_stops: Vec::new(),
            hops: Vec::new(),
        }],
        length: 380.0,
        expanded: 0,
        start_snap: 0.0,
        goal_snap: 0.0,
    });
    let spliced = splice_stuck_detour(&mut follower, [180.0, 240.0, 0.0], &mut phys, &[]);
    assert!(
        spliced,
        "splice_stuck_detour must splice a collision-aware detour around a blocking pillar"
    );
    assert!(
        follower.path.legs[0].points.len() >= 3,
        "detour must add intermediate waypoints around obstacle, got {:?}",
        follower.path.legs[0].points
    );
}

// ---------------------------------------------------------------------------
// B58. Horse Rider Saddle Height (`Animator::set_accum_root_held` + Real BSA Check)
// ---------------------------------------------------------------------------

#[test]
fn t264_b58_animator_releases_bip01_accum_root_and_horse_layer_overrides_idle() {
    let names = ["Scene Root", "Bip01", "Bip01 Pelvis"];
    let skel = Arc::new(PreparedSkeleton {
        parents: vec![None, Some(0), Some(1)],
        locals: vec![
            Transform::IDENTITY,
            Transform::IDENTITY,
            Transform::from_xyz(0.0, 0.0, 65.0),
        ],
        bind_world: vec![Affine3A::IDENTITY; 3],
        by_name: names
            .iter()
            .enumerate()
            .map(|(i, n)| (n.to_string(), i))
            .collect::<HashMap<_, _>>(),
        ..Default::default()
    });
    let nodes = (1..=3).map(|i| Entity::from_raw_u32(i).unwrap()).collect();
    let mut anim = Animator::new(skel, nodes, Some("Bip01"));

    let idle_clip = make_test_clip(&[("Bip01 Pelvis", [0.0, 0.0, 65.0], 20)], 1.0);
    let horse_clip = make_test_clip(
        &[("Bip01", [0.0, 0.0, 32.0], 0), ("Bip01 Pelvis", [0.0, 0.0, 96.0], 0)],
        1.0,
    );

    // While Bip01 is held at identity, `Bip01` stays pinned at z = 0 even with horse_clip playing.
    anim.want(&idle_clip, 0, 1.0, Mode::Loop, 0.0);
    let hi = anim.want(&horse_clip, 85, 1.0, Mode::Loop, 0.0);
    anim.layers[hi].sequence_priority = 1;
    anim.pose();
    assert!(
        anim.locals[1].translation.z.abs() < 1e-4,
        "held Bip01 must stay at z=0 before release"
    );

    // Releasing Bip01 when mounted lifts Bip01 to the clip's saddle offset, and `sequence_priority = 1`
    // ensures `Bip01 Pelvis` takes horse_clip (96.0) over idle_clip (65.0) even with lower bone priority!
    anim.set_accum_root_held(None);
    anim.pose();
    assert!(
        (anim.locals[1].translation.z - 32.0).abs() < 1e-3,
        "unheld Bip01 must follow horse clip translation (got {})",
        anim.locals[1].translation.z
    );
    assert!(
        (anim.locals[2].translation.z - 96.0).abs() < 1e-3,
        "sequence_priority=1 horse layer must override standing idle pelvis (got {})",
        anim.locals[2].translation.z
    );

    // Re-holding Bip01 on dismount pins it back to identity.
    anim.cut(85);
    anim.set_accum_root_held(Some("Bip01"));
    anim.pose();
    assert!(anim.locals[1].translation.z.abs() < 1e-4);
    assert!((anim.locals[2].translation.z - 65.0).abs() < 1e-3);
}

#[test]
fn t264_b58_installed_bsa_horse_idle_kf_saddle_alignment_check() {
    let Some(data_dir) = find_installed_oblivion_data() else {
        return;
    };
    nvf_assets::data::set_oblivion_game(true);
    let nif_schema_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/nif");
    let assets = nvf_assets::data::GameData::open_for_plugins(
        &data_dir,
        &["Oblivion.esm"],
        &nif_schema_dir,
    )
    .expect("open Oblivion BSAs");

    let clip = nvf_assets::actor::read_game_clip(&assets, r"meshes\creatures\horse\idle.kf")
        .expect("read horse/idle.kf");
    let non_accum_z = clip
        .tracks
        .iter()
        .find(|(n, _)| n == "Bip01 NonAccum")
        .and_then(|(_, tr)| tr.translation.sample(clip.start))
        .expect("horse/idle.kf must key Bip01 NonAccum translation")[2];

    let bytes = assets
        .read(r"meshes\creatures\horse\skeleton.nif")
        .expect("read horse/skeleton.nif");
    let file = fnv_nif::NifFile::parse(&bytes, Some(&assets.schema)).expect("parse skeleton nif");
    let dec = fnv_nif::scene::Decoded::new(&file, &bytes, &assets.schema);
    let objs = fnv_nif::scene::scene_objects(&file, &dec);
    let by_block: HashMap<usize, &fnv_nif::scene::SceneObject> =
        objs.iter().map(|o| (o.block, o)).collect();
    let world_pos_of = |target_name: &str| -> Vec3 {
        let obj = objs
            .iter()
            .find(|o| o.name.as_deref() == Some(target_name))
            .expect(target_name);
        let mut chain = Vec::new();
        let mut cur = Some(obj.block);
        while let Some(b) = cur {
            if let Some(&node) = by_block.get(&b) {
                chain.push(node);
                cur = node.parent;
            } else {
                break;
            }
        }
        chain.reverse();
        let mut world = Mat4::IDENTITY;
        for node in &chain {
            let t = Vec3::from(node.transform.translation);
            let rm = node.transform.rotation;
            let r = Mat3::from_cols_array_2d(&[
                [rm[0], rm[3], rm[6]],
                [rm[1], rm[4], rm[7]],
                [rm[2], rm[5], rm[8]],
            ]);
            world *= Mat4::from_translation(t)
                * Mat4::from_mat3(r)
                * Mat4::from_scale(Vec3::splat(node.transform.scale));
        }
        world.w_axis.truncate()
    };

    let actor_parent = world_pos_of("ActorParent");
    let spine1 = world_pos_of("Bip02 Spine1");
    assert!(
        (actor_parent.z - crate::world::HORSE_ACTOR_PARENT_OFFSET[2]).abs() < 0.25,
        "HORSE_ACTOR_PARENT_OFFSET Z must match authored horse/skeleton.nif ActorParent ({:.2} vs {:.2})",
        crate::world::HORSE_ACTOR_PARENT_OFFSET[2],
        actor_parent.z
    );
    let seated_pelvis_z = crate::world::HORSE_ACTOR_PARENT_OFFSET[2] + non_accum_z;
    assert!(
        seated_pelvis_z > spine1.z + 15.0 && seated_pelvis_z < spine1.z + 35.0,
        "mounted rider pelvis ({seated_pelvis_z:.2}u) must sit squarely on top of saddle above Bip02 Spine1 ({:.2}u)",
        spine1.z
    );
}

// ---------------------------------------------------------------------------
// B59. Chapel Altar of the Nine Cures Active Disease (`Ataxia`) & Restores Attributes
// ---------------------------------------------------------------------------

#[test]
fn t264_b59_chapel_altar_cures_ataxia_and_restores_drained_attributes() {
    let data = empty_oblivion_game_data();
    let forms = FormStore::default();
    let refs = RefTable::default();
    let world = SimWorld::new(&forms, &refs, Default::default());
    let mut game = fnv_game::Game::new(&data, world, Default::default());
    let mut ch = OblivionCharacterState::default();
    ch.set_attribute(OblivionAttribute::Strength, 40);
    ch.set_attribute(OblivionAttribute::Agility, 40);
    game.player.oblivion = Some(ch);

    let ataxia_id = FormId(0x0002_621A);
    let mut magic_data = OblivionMagicData::default();
    let drat_id = FormId(0x0002_0002);
    magic_data.magic_effects_by_sig.insert(*b"DRAT", drat_id);
    magic_data
        .magic_effects
        .insert(drat_id, sample_effect_def(0x0002_0002, *b"DRAT", "Drain Attribute", 1.0));
    magic_data.spells.insert(
        ataxia_id,
        SpellDef {
            form_id: ataxia_id,
            edid: "DisAtaxia".into(),
            name: "Ataxia".into(),
            spell_type: SpellType::Disease,
            cost: 0,
            mastery: MasteryTier::Novice,
            flags: 0,
            effects: vec![
                EffectItemDef {
                    effect_sig: *b"DRAT",
                    magnitude: 5,
                    area: 0,
                    duration: 0,
                    delivery: CastDelivery::OnSelf,
                    actor_value: 0, // Strength
                },
                EffectItemDef {
                    effect_sig: *b"DRAT",
                    magnitude: 5,
                    area: 0,
                    duration: 0,
                    delivery: CastDelivery::OnSelf,
                    actor_value: 3, // Agility
                },
            ],
        },
    );

    let mut runtime = OblivionMagicRuntime {
        data: Some(std::sync::Arc::new(magic_data)),
        ..Default::default()
    };
    game.extra.entry(FormId::PLAYER_REF).or_default().spells.push(ataxia_id);

    sync_player_passive_diseases(&mut runtime, &mut game);
    let obl = game.player.oblivion.as_ref().unwrap();
    assert_eq!(obl.attribute(OblivionAttribute::Strength), 35, "Ataxia must drain Str by 5");
    assert_eq!(obl.attribute(OblivionAttribute::Agility), 35, "Ataxia must drain Agi by 5");

    // Praying at a Chapel Altar of the Nine queues `pending_disease_cure` on the Game state;
    // the next disease-sync tick clears `Ataxia` and restores Strength & Agility to 40!
    let outcome = pray_at_chapel_altar_on_game(&mut game);
    assert!(
        matches!(outcome, Some(ChapelPrayerOutcome::Blessed { .. })),
        "praying with zero infamy/bounty must bless player, got {outcome:?}"
    );
    assert!(game.oblivion_scripts.pending_disease_cure);

    sync_player_passive_diseases(&mut runtime, &mut game);
    assert!(!game.oblivion_scripts.pending_disease_cure);
    assert!(
        !game.extra.entry(FormId::PLAYER_REF).or_default().spells.contains(&ataxia_id),
        "Ataxia must be removed from player extra.spells after Chapel Altar blessing"
    );
    let obl = game.player.oblivion.as_ref().unwrap();
    assert!(
        !obl.known_spells.contains(&ataxia_id),
        "Ataxia must be removed from player known_spells after Chapel Altar blessing"
    );
    assert_eq!(obl.attribute(OblivionAttribute::Strength), 40, "Strength must restore to 40");
    assert_eq!(obl.attribute(OblivionAttribute::Agility), 40, "Agility must restore to 40");
}

// ---------------------------------------------------------------------------
// B55 + Wave 12 Polish: Poison 5s, Cuirass Wear, Altar Initial Effects, Fast Travel Cap
// ---------------------------------------------------------------------------

#[test]
fn t264_b55_nightshade_wisp_stalk_poison_brews_1_for_5s() {
    let mut magic = OblivionMagicData::default();
    let dghe_id = FormId(0x0002_0001);
    magic.magic_effects_by_sig.insert(*b"DGHE", dghe_id);
    magic
        .magic_effects
        .insert(dghe_id, sample_effect_def(0x0002_0001, *b"DGHE", "Damage Health", 12.0));

    let eff = EffectItemDef {
        effect_sig: *b"DGHE",
        magnitude: 0,
        area: 0,
        duration: 0,
        delivery: CastDelivery::OnSelf,
        actor_value: -1,
    };
    let ing_a = IngredientDef {
        form_id: FormId(0x0003_3688),
        edid: "Nightshade".into(),
        name: "Nightshade".into(),
        value: 2,
        weight: 0.1,
        flags: 0,
        effects: vec![eff],
    };
    let ing_b = IngredientDef {
        form_id: FormId(0x0006_251F),
        edid: "WispStalkCaps".into(),
        name: "Wisp Stalk Caps".into(),
        value: 3,
        weight: 0.1,
        flags: 0,
        effects: vec![eff],
    };
    let mut ch = OblivionCharacterState::default();
    assert_eq!(ch.attribute(OblivionAttribute::Luck), 50);
    ch.skills[OblivionSkill::Alchemy.index()] = 5;
    let loadout = ApparatusLoadout {
        mortar_and_pestle: Some(10.0),
        calcinator: None,
        retort: None,
        alembic: None,
    };
    let preview = preview_craft_alchemy(&ch, &[&ing_a, &ing_b], &loadout, &magic)
        .expect("Nightshade + Wisp Stalk Caps poison");
    assert_eq!(preview.kind, CraftedKind::Poison);
    assert_eq!(preview.effects.len(), 1);
    assert_eq!(preview.effects[0].magnitude, 1.0);
    assert_eq!(
        preview.effects[0].duration, 5.0,
        "Oblivion Novice Alchemy 5 + Luck 50 poison is 1/s x 5s"
    );
}

#[test]
fn t264_wave12_cuirass_wear_matches_2006_exact_formula() {
    // Iron Cuirass (base_ar=10, max_health=300) at Heavy Armor 5 (Novice = 1.5x wear mult):
    // AR = floor(10 * (0.35 + 0.0065 * 5)) = floor(3.825) = 3.
    let piece = ArmorPiece {
        base_ar: 10.0,
        heavy: true,
        condition: 1.0,
        max_health: 300,
        unbreakable: false,
    };
    assert_eq!(piece_armor_rating_exact(piece.base_ar, 5, 1.0, false), 3.0);

    // Rat hit of 2.0 damage: 3% absorbed = 0.06, wear = 0.06 * 9.0 * 1.5 = 0.81 HP/hit.
    let (next_cond, broke) = degrade_armor_on_hit_for_skill(1.0, 300, 0.06, 5, false, false);
    assert!(!broke);
    let wear = (1.0 - next_cond) * 300.0;
    assert!((wear - 0.81).abs() < 1e-4, "expected 0.81 wear/hit, got {wear}");

    // 5 hits on a single worn Cuirass via OblivionCombatState::resolve_incoming_hit:
    // Hit 1 (slot_roll=0) skips, hits 2..=5 degrade 0.81 each -> 296.76 / 300!
    let mut combat = OblivionCombatState::default();
    combat.skills.heavy_armor = 5;
    combat.skills.light_armor = 5;
    combat.armor = vec![piece];
    combat.armor_form_ids = vec![FormId(0x0001_C6D1)];
    for hit in 1..=5u32 {
        let res = combat.resolve_incoming_hit(
            2.0,
            5,
            false,
            OblivionWeaponMaterial::Normal,
            OblivionWeaponKind::HandToHand,
            0.99,
            0.99,
        );
        assert!(
            (res.final_damage - 1.94).abs() < 1e-4,
            "hit {hit} final_damage={}",
            res.final_damage
        );
    }
    let remaining_hp = combat.armor[0].condition * combat.armor[0].max_health as f32;
    assert!(
        (remaining_hp - 296.76).abs() < 0.02,
        "IronCuirass after 5 Rat hits must be ~296.76/300 (got {remaining_hp:.2})"
    );
    let mut pieces = vec![piece];
    let degraded = degrade_armor_slot_roll_for_skill(&mut pieces, 1, 0.06, 5, 5, false, false);
    assert_eq!(degraded, Some((0, false)));
    assert!(((1.0 - pieces[0].condition) * 300.0 - 0.81).abs() < 1e-4);
}

#[test]
fn t264_wave12_altar_known_effects_populated_without_opening_spellbook_first() {
    let data = empty_oblivion_game_data();
    let forms = FormStore::default();
    let refs = RefTable::default();
    let world = SimWorld::new(&forms, &refs, Default::default());
    let mut game = fnv_game::Game::new(&data, world, Default::default());

    let flare_id = FormId(0x0000_0136);
    let disease_id = FormId(0x0002_621A);
    let mut magic = OblivionMagicData::default();
    magic.spells.insert(
        flare_id,
        SpellDef {
            form_id: flare_id,
            edid: "StandardFireDamageTarget1Novice".into(),
            name: "Flare".into(),
            spell_type: SpellType::Spell,
            cost: 10,
            mastery: MasteryTier::Novice,
            flags: 0,
            effects: vec![EffectItemDef {
                effect_sig: *b"FIDG",
                magnitude: 6,
                area: 0,
                duration: 0,
                delivery: CastDelivery::OnTarget,
                actor_value: -1,
            }],
        },
    );
    magic.spells.insert(
        disease_id,
        SpellDef {
            form_id: disease_id,
            edid: "DisAtaxia".into(),
            name: "Ataxia".into(),
            spell_type: SpellType::Disease,
            cost: 0,
            mastery: MasteryTier::Novice,
            flags: 0,
            effects: vec![EffectItemDef {
                effect_sig: *b"DRAT",
                magnitude: 5,
                area: 0,
                duration: 0,
                delivery: CastDelivery::OnSelf,
                actor_value: 0,
            }],
        },
    );

    // Script `AddSpell` writes to `game.extra[PLAYER_REF].spells` without populating
    // `obl.known_spells` until F3 is opened — altar menus must immediately see `FIDG`
    // and must NOT leak `DRAT` from active diseases.
    game.extra.entry(FormId::PLAYER_REF).or_default().spells.push(flare_id);
    game.extra.entry(FormId::PLAYER_REF).or_default().spells.push(disease_id);

    let sigs = known_effect_sigs_for_player(Some(&game), &magic);
    assert!(sigs.contains(b"FIDG"), "AddSpell Fire Damage must be immediately known at altars");
    assert!(!sigs.contains(b"DRAT"), "Disease effects must not leak into altar known effects");
}

#[test]
fn t264_wave12_fast_travel_hours_preserves_short_hop_and_caps_long_routes_at_5h() {
    assert!((oblivion_fast_travel_hours(17_640.0, 30.0) - 1.0).abs() < 1e-6);
    assert!((oblivion_fast_travel_hours(35_280.0, 30.0) - 2.0).abs() < 1e-6);
    let med = oblivion_fast_travel_hours(83_664.0, 30.0);
    assert!(med > 4.5 && med <= 5.0, "83.6k route should be ~4.74h, got {med:.3}");
    assert!((oblivion_fast_travel_hours(175_444.0, 30.0) - 5.0).abs() < 1e-6);
    assert!((oblivion_fast_travel_hours(175_444.0, 1.0) - (5.0 / 30.0)).abs() < 1e-6);
}

// ---------------------------------------------------------------------------
// B60 [P0]. Cold-Reload `Magic` State Digest Round-Trip With Active Disease
// ---------------------------------------------------------------------------

#[test]
fn t266_b60_cold_reload_magic_digest_round_trips_identically_with_disease_and_actors() {
    nvf_assets::data::set_oblivion_game(true);
    let data = empty_oblivion_game_data();
    let forms = FormStore::default();
    let refs = RefTable::default();
    let sim_world = SimWorld::new(&forms, &refs, Default::default());
    let mut game = fnv_game::Game::new(&data, sim_world, Default::default());
    let mut ch = OblivionCharacterState::default();
    ch.set_attribute(OblivionAttribute::Strength, 40);
    ch.set_attribute(OblivionAttribute::Agility, 40);
    game.player.oblivion = Some(ch);

    let ataxia_id = FormId(0x0009_840B);
    let mut magic_data = OblivionMagicData::default();
    let drat_id = FormId(0x0002_0002);
    magic_data.magic_effects_by_sig.insert(*b"DRAT", drat_id);
    magic_data
        .magic_effects
        .insert(drat_id, sample_effect_def(0x0002_0002, *b"DRAT", "Drain Attribute", 1.0));
    magic_data.spells.insert(
        ataxia_id,
        SpellDef {
            form_id: ataxia_id,
            edid: "DisAtaxia".into(),
            name: "Ataxia".into(),
            spell_type: SpellType::Disease,
            cost: 0,
            mastery: MasteryTier::Novice,
            flags: 0,
            effects: vec![EffectItemDef {
                effect_sig: *b"DRAT",
                magnitude: 5,
                area: 0,
                duration: 0,
                delivery: CastDelivery::OnSelf,
                actor_value: 0,
            }],
        },
    );

    let mut rt = OblivionMagicRuntime {
        data: Some(std::sync::Arc::new(magic_data)),
        ..Default::default()
    };
    rt.item_charges.insert(FormId(0x0001_0002), 350.0);
    rt.item_charges.insert(FormId(0x0001_0001), 120.0);
    rt.state.add_or_refresh_effect_detailed(
        FormId(0x000A_97A7),
        *b"SHLD",
        MagicSchool::Alteration,
        4.45,
        2.925,
        false,
        false,
        -1,
        14.0,
        fnv_game::oblivion_magic::ActiveEffectSourceKind::Spell,
        fnv_game::oblivion_magic::ActiveEffectRevert::default(),
    );
    game.extra.entry(FormId::PLAYER_REF).or_default().spells.push(ataxia_id);
    sync_player_passive_diseases(&mut rt, &mut game);

    let disease_eff = rt
        .state
        .active_effects
        .iter()
        .find(|e| e.source == ataxia_id)
        .expect("Ataxia active effect must be recorded");
    assert!(disease_eff.permanent, "Disease active effect must be permanent");
    assert!(
        disease_eff.remaining_secs.is_finite(),
        "Disease active effect remaining_secs must be finite for lossless JSON persistence (got {})",
        disease_eff.remaining_secs
    );

    let mut ae = crate::oblivion_magic::OblivionMagicActorEffects::default();
    ae.soul_trapped.insert(FormId(0x0003_0002), 18.0);
    ae.soul_trapped.insert(FormId(0x0003_0001), 9.5);
    ae.paralyzed.insert(FormId(0x0004_0005), 4.0);

    let mut save_world = World::new();
    save_world.insert_resource(rt);
    save_world.insert_resource(ae);
    save_world.insert_resource(crate::oblivion_menu::OblivionMenuState::default());

    let saved_digest = crate::oblivion_functional_probe::compute_six_state_digests(&save_world)
        .remove("magic")
        .expect("saved magic digest");
    let saved_json = (crate::oblivion_magic::SAVE_HOOK.save)(&save_world)
        .expect("oblivion_magic_v1 save hook must emit JSON");
    let roundtrip_text = serde_json::to_string(&saved_json).expect("serialize JSON text");
    let reloaded_json: serde_json::Value =
        serde_json::from_str(&roundtrip_text).expect("parse JSON text");

    // Cold reload into a brand-new World must reproduce the EXACT same magic SHA-256 digest!
    let mut cold_world = World::new();
    cold_world.insert_resource(OblivionMagicRuntime::default());
    cold_world.insert_resource(crate::oblivion_magic::OblivionMagicActorEffects::default());
    cold_world.insert_resource(crate::oblivion_menu::OblivionMenuState::default());
    (crate::oblivion_magic::SAVE_HOOK.load)(&mut cold_world, &reloaded_json);

    let reloaded_digest = crate::oblivion_functional_probe::compute_six_state_digests(&cold_world)
        .remove("magic")
        .expect("reloaded magic digest");
    assert_eq!(
        saved_digest, reloaded_digest,
        "cold-reloaded magic digest must match saved magic digest bit-for-bit"
    );

    // Backward-compat: a legacy save containing `remaining_secs: null` (from prior `f32::INFINITY`)
    // must still hydrate all magic state cleanly instead of silently dropping the hook!
    let mut legacy_json = reloaded_json.clone();
    if let Some(arr) = legacy_json
        .get_mut("state")
        .and_then(|s| s.get_mut("active_effects"))
        .and_then(|e| e.as_array_mut())
    {
        for eff in arr {
            if eff.get("permanent").and_then(|v| v.as_bool()) == Some(true) {
                eff["remaining_secs"] = serde_json::Value::Null;
            }
        }
    }
    let mut legacy_world = World::new();
    legacy_world.insert_resource(OblivionMagicRuntime::default());
    legacy_world.insert_resource(crate::oblivion_magic::OblivionMagicActorEffects::default());
    legacy_world.insert_resource(crate::oblivion_menu::OblivionMenuState::default());
    (crate::oblivion_magic::SAVE_HOOK.load)(&mut legacy_world, &legacy_json);
    let legacy_digest = crate::oblivion_functional_probe::compute_six_state_digests(&legacy_world)
        .remove("magic")
        .expect("legacy reloaded magic digest");
    assert_eq!(
        saved_digest, legacy_digest,
        "legacy null remaining_secs save must hydrate cleanly to the identical canonical magic digest"
    );
}

// ---------------------------------------------------------------------------
// B44 Polish: Guard Arrest Modal Pauses Combat & Jail Bedroll Advances GameDaysPassed
// ---------------------------------------------------------------------------

#[test]
fn t266_b44_guard_arrest_modal_holds_world_unheld_and_pauses_combat() {
    use crate::oblivion_menu::live_submenus::{
        sync_submenu_play_state, ActiveOblivionSubmenu, GuardArrestLive, OblivionSubmenuOverlay,
    };

    #[derive(Resource, Default)]
    struct CombatRan(u32);
    fn dummy_combat_step(mut c: ResMut<CombatRan>) {
        c.0 += 1;
    }

    let mut app = App::new();
    app.init_resource::<OblivionSubmenuOverlay>()
        .init_resource::<nvf_play::ExternalModalOverlay>()
        .init_resource::<CombatRan>()
        .add_systems(
            Update,
            (
                sync_submenu_play_state,
                dummy_combat_step.run_if(crate::world_unheld),
            )
                .chain(),
        );

    // Normal gameplay: world is unheld, combat ticks.
    app.update();
    assert_eq!(app.world().resource::<CombatRan>().0, 1);

    // Open Guard Arrest modal: ExternalModalOverlay becomes true on the SAME frame and
    // `world_unheld` immediately pauses combat/guard swings!
    app.world_mut().resource_mut::<OblivionSubmenuOverlay>().active =
        Some(ActiveOblivionSubmenu::GuardArrest(GuardArrestLive {
            guard: FormId(0x0001_C352),
            guard_name: "Imperial Watch".into(),
            bounty: 50,
            resolved: false,
            status: None,
        }));
    app.update();
    assert!(app.world().resource::<nvf_play::ExternalModalOverlay>().0);
    assert_eq!(
        app.world().resource::<CombatRan>().0,
        1,
        "guard arrest modal must pause combat on the exact frame it opens"
    );

    // Closing the modal resumes combat.
    app.world_mut().resource_mut::<OblivionSubmenuOverlay>().close();
    app.update();
    assert!(!app.world().resource::<nvf_play::ExternalModalOverlay>().0);
    assert_eq!(app.world().resource::<CombatRan>().0, 2);
}

#[test]
fn t266_b44_jail_bedroll_release_advances_game_days_passed_by_served_sentence() {
    use fnv_game::oblivion_systems::{
        release_player_from_jail, send_player_to_jail, ArrestOutcome,
    };

    let data = empty_oblivion_game_data();
    let mut forms = FormStore::default();
    let days_id = FormId(0x0000_0039);
    forms.edids.insert("gamedayspassed".into(), days_id);
    forms.globals.insert(days_id, 2.06);
    let mut refs = RefTable::default();
    let player = crate::test_fixtures::placed(FormId::PLAYER_REF.0, 7, 90);
    refs.refs.insert(player.id, player);
    for (id, cell) in [(201, 91), (202, 92)] {
        let mut marker = crate::test_fixtures::placed(id, 4, cell);
        marker.pos = [id as f32, 1., 2.];
        refs.refs.insert(marker.id, marker);
    }
    refs.cell_world.insert(FormId(92), FormId(93));
    let world = SimWorld::new(&forms, &refs, Default::default());
    let mut game = fnv_game::Game::new(&data, world, Default::default());
    game.player.oblivion = Some(OblivionCharacterState::default());

    // 150g bounty at default iCrimeDaysInPrisonMod (100g/day) = 2 days sentence.
    game.oblivion_scripts.crime_gold = 150;
    game.oblivion_scripts.jail_cell_override = Some(FormId(91));
    let outcome = send_player_to_jail(&mut game, 7);
    assert!(matches!(outcome, ArrestOutcome::WentToJail { days_served: 2, .. }));
    assert_eq!(game.oblivion_scripts.pending_jail_days, 2);
    assert!(
        (game.world.global(days_id).unwrap() - 2.06).abs() < 1e-4,
        "GameDaysPassed must wait until sentence is served on the jail bedroll"
    );

    assert!(release_player_from_jail(&mut game));
    assert_eq!(game.oblivion_scripts.pending_jail_days, 0);
    assert!(!game.oblivion_scripts.player_in_jail);
    let after_days = game.world.global(days_id).unwrap();
    assert!(
        (after_days - 4.06).abs() < 1e-3,
        "releasing from jail bedroll must advance GameDaysPassed by served sentence (+2.0 days -> 4.06, got {after_days:.3})"
    );
}
