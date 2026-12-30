//! Clean-room regression and parity tests for the TES4 Oblivion performance sweep:
//! 1. `SpacePortalIndex` + `ActorDoorFrame::select_package_portal` exact parity with
//!    unindexed `select_package_portal` across multi-hop, locked, disabled, remapped,
//!    and absent-record controls (plus opt-in installed `Oblivion.esm` Talos Plaza parity
//!    and before-vs-after microbenchmark).
//! 2. `navmesh::portal_chain_avoiding` Euclidean dominance pruning exactness across
//!    multi-entrance hubs and blocked-door overrides.
//! 3. `sync_linked_pathpoints` cache invalidation across insert, flip, save-removal,
//!    and `pathgrids` growth.
//! 4. `failed_replan_cooldown` suppression and immediate clearing on `notify_door_state_changed`.

use std::collections::BTreeSet;

use fnv_esm::{LoadOrder, Plugin};
use fnv_game::data::GameData;
use fnv_game::game::{Game, GameConfig};
use fnv_game::oblivion_systems::OblivionPackageType;
use fnv_nav::pathgrid::PathGrids;
use fnv_nav::graph::DoorEdge;
use fnv_nav::{NavGraph, PathParams, Place, Space};
use fnv_phys::{PhysParams, PhysWorld};
use fnv_sim::{FormId, FormStore, RefTable, SimConfig, World as SimWorld};
use fnv_world::pathgrid::{PathGrid, PathGridPoint, PathGridRefLink};
use nvf_play::phys::PhysState;

use crate::ai::{
    notify_door_state_changed, select_package_portal, step_scripted_ai_with_nav_doors_and_portals,
    sync_linked_pathpoints, AccessiblePortal, ActorDoorFrame, OblivionAiSystemState,
    OblivionNpcAiState,
};
use crate::nav::OblivionNavMode;

fn make_phys() -> PhysState {
    let mut phys = PhysState::default();
    phys.world = nvf_play::phys::deferred::DeferredWorld::new(PhysWorld::new(PhysParams::default()));
    phys
}

fn load_tes4_schemas() -> (fnv_esm::Schema, fnv_script::FunctionTable, serde_json::Value) {
    let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let schema = fnv_esm::Schema::load_dir(manifest.join("../../schemas/oblivion")).expect("schema");
    let fn_path = manifest.join("../../schemas/script/functions.json");
    let fn_json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&fn_path).expect("fn_json"))
            .expect("parse fn_json");
    let fn_table = fnv_script::FunctionTable::load(&fn_path).expect("fn_table");
    (schema, fn_table, fn_json)
}

fn cstr(s: &str) -> Vec<u8> {
    let mut v = s.as_bytes().to_vec();
    v.push(0);
    v
}

fn sub(sig: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(6 + data.len());
    out.extend_from_slice(sig);
    out.extend_from_slice(&(data.len() as u16).to_le_bytes());
    out.extend_from_slice(data);
    out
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

fn tes4_plugin(groups: &[Vec<u8>]) -> Vec<u8> {
    let mut hdr_body = Vec::new();
    let mut hedr = Vec::new();
    hedr.extend_from_slice(&1.0f32.to_le_bytes());
    hedr.extend_from_slice(&0u32.to_le_bytes());
    hedr.extend_from_slice(&0x800u32.to_le_bytes());
    hdr_body.extend_from_slice(&sub(b"HEDR", &hedr));
    let mut out = tes4_rec(b"TES4", 0, 0, &hdr_body);
    for g in groups {
        out.extend_from_slice(g);
    }
    out
}

fn xtel_sub(dest_door: u32, pos: [f32; 3]) -> Vec<u8> {
    let mut d = Vec::with_capacity(32);
    d.extend_from_slice(&dest_door.to_le_bytes());
    for v in pos {
        d.extend_from_slice(&v.to_le_bytes());
    }
    for _ in 0..3 {
        d.extend_from_slice(&0.0f32.to_le_bytes());
    }
    d.extend_from_slice(&0u32.to_le_bytes());
    sub(b"XTEL", &d)
}

fn data_pos_sub(pos: [f32; 3]) -> Vec<u8> {
    let mut d = Vec::with_capacity(24);
    for v in pos {
        d.extend_from_slice(&v.to_le_bytes());
    }
    for _ in 0..3 {
        d.extend_from_slice(&0.0f32.to_le_bytes());
    }
    sub(b"DATA", &d)
}

fn door_refr(
    ref_id: u32,
    base_door: u32,
    pos: [f32; 3],
    dest_door: u32,
    dest_pos: [f32; 3],
    locked: Option<u8>,
) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(&sub(b"NAME", &base_door.to_le_bytes()));
    body.extend_from_slice(&xtel_sub(dest_door, dest_pos));
    if let Some(level) = locked {
        let mut xloc = [0u8; 20];
        xloc[0] = level;
        body.extend_from_slice(&sub(b"XLOC", &xloc));
    }
    body.extend_from_slice(&data_pos_sub(pos));
    tes4_rec(b"REFR", 0x0000_0400, ref_id, &body)
}

fn interior_cell_block(cell_id: u32, edid: &str, refrs: &[Vec<u8>]) -> Vec<u8> {
    let mut cbody = Vec::new();
    cbody.extend_from_slice(&sub(b"EDID", &cstr(edid)));
    cbody.extend_from_slice(&sub(b"DATA", &[1u8]));
    let cell_rec = tes4_rec(b"CELL", 0, cell_id, &cbody);
    let mut temp = Vec::new();
    for r in refrs {
        temp.extend_from_slice(r);
    }
    let pers = tes4_grup(cell_id.to_le_bytes(), 8, &temp);
    let children = tes4_grup(cell_id.to_le_bytes(), 6, &pers);
    let mut block = Vec::new();
    block.extend_from_slice(&cell_rec);
    block.extend_from_slice(&children);
    block
}

fn build_multi_hop_portal_plugin(base_id: u32) -> Vec<u8> {
    let door_base = base_id + 10;
    let door_rec = tes4_rec(b"DOOR", 0, door_base, &sub(b"EDID", &cstr("SynthPortalDoor")));

    let cell_a = base_id + 1;
    let cell_b = base_id + 2;
    let cell_c = base_id + 3;
    let cell_d = base_id + 4;
    let cell_e = base_id + 5;

    let d_ab = base_id + 100;
    let d_ba = base_id + 101;
    let d_ad = base_id + 102;
    let d_da = base_id + 103;
    let d_bc_locked = base_id + 200;
    let d_cb_locked = base_id + 201;
    let d_bc_open = base_id + 202;
    let d_cb_open = base_id + 203;

    let blk_a = interior_cell_block(
        cell_a,
        "SynthHallA",
        &[
            door_refr(d_ab, door_base, [200.0, 0.0, 0.0], d_ba, [10.0, 0.0, 0.0], None),
            door_refr(d_ad, door_base, [100.0, 0.0, 0.0], d_da, [10.0, 0.0, 0.0], None),
        ],
    );
    let blk_b = interior_cell_block(
        cell_b,
        "SynthHallB",
        &[
            door_refr(d_ba, door_base, [0.0, 0.0, 0.0], d_ab, [190.0, 0.0, 0.0], None),
            door_refr(d_bc_locked, door_base, [120.0, 0.0, 0.0], d_cb_locked, [10.0, 0.0, 0.0], Some(50)),
            door_refr(d_bc_open, door_base, [240.0, 0.0, 0.0], d_cb_open, [20.0, 0.0, 0.0], None),
        ],
    );
    let blk_c = interior_cell_block(
        cell_c,
        "SynthHallC",
        &[
            door_refr(d_cb_locked, door_base, [0.0, 0.0, 0.0], d_bc_locked, [110.0, 0.0, 0.0], None),
            door_refr(d_cb_open, door_base, [30.0, 0.0, 0.0], d_bc_open, [230.0, 0.0, 0.0], None),
        ],
    );
    let blk_d = interior_cell_block(
        cell_d,
        "SynthDeadEndD",
        &[door_refr(d_da, door_base, [0.0, 0.0, 0.0], d_ad, [90.0, 0.0, 0.0], None)],
    );
    let blk_e = interior_cell_block(cell_e, "SynthIsolatedE", &[]);

    let mut all_cells = Vec::new();
    for b in [&blk_a, &blk_b, &blk_c, &blk_d, &blk_e] {
        all_cells.extend_from_slice(b);
    }
    let cell_sub = tes4_grup(0u32.to_le_bytes(), 2, &all_cells);
    let cell_top = tes4_grup(*b"CELL", 0, &cell_sub);
    let door_top = tes4_grup(*b"DOOR", 0, &door_rec);
    tes4_plugin(&[door_top, cell_top])
}

#[test]
fn space_portal_index_matches_unindexed_across_locked_disabled_remapped_and_absent() {
    let (schema, fn_table, fn_json) = load_tes4_schemas();
    for base_id in [0x0001_0000u32, 0x0055_0000u32] {
        let bytes = build_multi_hop_portal_plugin(base_id);
        let plugin = Plugin::parse(&bytes, "synth_portals.esp".to_string()).expect("parse plugin");
        let plugins = [plugin];
        let lo = LoadOrder::new(&plugins).expect("load order");
        let forms = FormStore::build(&lo, &schema);
        let placed = RefTable::build(&lo, &schema);
        let data = GameData::build(&lo, &schema, fn_table.clone(), &fn_json, &placed);
        let world = SimWorld::new(&forms, &placed, SimConfig::default());
        let mut game = Game::new(&data, world, GameConfig::default());
        game.set_loaded(BTreeSet::from([FormId(base_id + 1)]));

        let actor = FormId(base_id + 900);
        let local_portals = vec![
            AccessiblePortal {
                pivot_approach: false,
                landing_loaded: false,
                door_ref: FormId(base_id + 100),
                from_pos: [200.0, 0.0, 0.0],
                dest_cell: base_id + 2,
                to_pos: [10.0, 0.0, 0.0],
            },
            AccessiblePortal {
                pivot_approach: false,
                landing_loaded: false,
                door_ref: FormId(base_id + 102),
                from_pos: [100.0, 0.0, 0.0],
                dest_cell: base_id + 4,
                to_pos: [10.0, 0.0, 0.0],
            },
        ];

        let mut ai_state = OblivionAiSystemState::default();
        let index = ai_state.ensure_portal_index(&game, 1);
        let mut phys = make_phys();

        for target_cell in [base_id + 3, base_id + 4, base_id + 5, 0x00FF_FFFF] {
            let mut npc_ref = OblivionNpcAiState {
                form_id: actor,
                cell_id: base_id + 1,
                pos: [0.0, 0.0, 0.0],
                package_target_cell: Some(target_cell),
                ..Default::default()
            };
            let mut npc_idx = npc_ref.clone();

            select_package_portal(&game, &mut npc_ref, &local_portals);
            let mut frame = ActorDoorFrame::new_with_index(
                &game,
                &mut phys,
                Space::Interior(base_id + 1),
                index.clone(),
            );
            frame.select_package_portal(&mut npc_idx, &local_portals);

            assert_eq!(npc_idx.cross_cell_door_ref, npc_ref.cross_cell_door_ref);
            assert_eq!(npc_idx.cross_cell_door_pos, npc_ref.cross_cell_door_pos);
            assert_eq!(npc_idx.cross_cell_dest, npc_ref.cross_cell_dest);
            assert_eq!(npc_idx.target_in_current_world, npc_ref.target_in_current_world);
        }

        // Disable the only unlocked 2nd-hop door live: Cell C must become unreachable.
        let _ = game.world.set_enabled(FormId(base_id + 202), false);
        let mut npc_ref = OblivionNpcAiState {
            form_id: actor,
            cell_id: base_id + 1,
            pos: [0.0, 0.0, 0.0],
            package_target_cell: Some(base_id + 3),
            ..Default::default()
        };
        let mut npc_idx = npc_ref.clone();
        select_package_portal(&game, &mut npc_ref, &local_portals);
        let mut frame = ActorDoorFrame::new_with_index(
            &game,
            &mut phys,
            Space::Interior(base_id + 1),
            index.clone(),
        );
        frame.select_package_portal(&mut npc_idx, &local_portals);
        assert_eq!(npc_ref.cross_cell_door_ref, None);
        assert_eq!(npc_idx.cross_cell_door_ref, None);
    }
}

#[test]
fn portal_chain_avoiding_triangle_pruning_preserves_multi_entrance_exactness() {
    let w = Space::World(1);
    let a = Space::Interior(10);
    let b = Space::Interior(20);
    let mut grid = PathGrids::default();
    let e1 = DoorEdge {
        door: 1001,
        to_door: 1011,
        arrival: [0.0, 0.0, 0.0],
        arrival_heading: 0.0,
        to: 0,
        door_at: Some([10.0, 0.0, 0.0]),
    };
    let e2 = DoorEdge {
        door: 1002,
        to_door: 1012,
        arrival: [5000.0, 0.0, 0.0],
        arrival_heading: 0.0,
        to: 0,
        door_at: Some([300.0, 0.0, 0.0]),
    };
    let x1 = DoorEdge {
        door: 2001,
        to_door: 2011,
        arrival: [0.0, 0.0, 0.0],
        arrival_heading: 0.0,
        to: 0,
        door_at: Some([50.0, 0.0, 0.0]),
    };
    let x2 = DoorEdge {
        door: 2002,
        to_door: 2012,
        arrival: [100.0, 0.0, 0.0],
        arrival_heading: 0.0,
        to: 0,
        door_at: Some([5010.0, 0.0, 0.0]),
    };
    grid.connect(Place { space: a, pos: [10.0, 0.0, 0.0] }, Place { space: w, pos: [0.0, 0.0, 0.0] }, e1);
    grid.connect(Place { space: a, pos: [300.0, 0.0, 0.0] }, Place { space: w, pos: [5000.0, 0.0, 0.0] }, e2);
    grid.connect(Place { space: w, pos: [50.0, 0.0, 0.0] }, Place { space: b, pos: [0.0, 0.0, 0.0] }, x1);
    grid.connect(Place { space: w, pos: [5010.0, 0.0, 0.0] }, Place { space: b, pos: [100.0, 0.0, 0.0] }, x2);

    let nav = NavGraph::default();
    let params = PathParams::default();
    let (chain_open, _) = crate::navmesh::portal_chain_avoiding(
        &grid,
        &nav,
        Place { space: a, pos: [0.0, 0.0, 0.0] },
        Place { space: b, pos: [0.0, 0.0, 0.0] },
        &params,
        &[],
    );
    assert_eq!(
        chain_open.expect("open chain").iter().map(|(_, e)| e.door).collect::<Vec<_>>(),
        vec![1001, 2001]
    );

    // Block (via 1001 -> exit 2001): optimal route switches to (1002 -> 2002).
    let (chain_blocked, _) = crate::navmesh::portal_chain_avoiding(
        &grid,
        &nav,
        Place { space: a, pos: [0.0, 0.0, 0.0] },
        Place { space: b, pos: [0.0, 0.0, 0.0] },
        &params,
        &[(1001, 2001)],
    );
    assert_eq!(
        chain_blocked.expect("blocked alternative").iter().map(|(_, e)| e.door).collect::<Vec<_>>(),
        vec![1002, 2002]
    );
}

#[test]
fn sync_linked_pathpoints_cache_invalidates_on_insert_flip_remove_and_growth() {
    let (schema, fn_table, fn_json) = load_tes4_schemas();
    let bytes = build_multi_hop_portal_plugin(0x0002_0000);
    let plugin = Plugin::parse(&bytes, "synth_pgrl.esp".to_string()).expect("parse plugin");
    let plugins = [plugin];
    let lo = LoadOrder::new(&plugins).expect("load order");
    let forms = FormStore::build(&lo, &schema);
    let placed = RefTable::build(&lo, &schema);
    let data = GameData::build(&lo, &schema, fn_table, &fn_json, &placed);
    let world = SimWorld::new(&forms, &placed, SimConfig::default());
    let mut game = Game::new(&data, world, GameConfig::default());

    let cell = 0x0002_0001u32;
    let ref_id = 0x0002_0500u32;
    let mut state = OblivionAiSystemState::default();
    state.pathgrids.insert(
        cell,
        PathGrid {
            form_id: 0x0002_0900,
            cell,
            points: vec![PathGridPoint {
                pos: [0.0, 0.0, 0.0],
                connection_count: 0,
                auto_generated: false,
                enabled: true,
            }],
            adjacency: vec![vec![]],
            inter_cell: vec![],
            ref_links: vec![PathGridRefLink {
                reference: ref_id,
                points: vec![0],
            }],
        },
    );

    assert!(sync_linked_pathpoints(&game, &mut state).is_empty());
    assert!(state.pathgrids[&cell].points[0].enabled);

    game.oblivion_scripts
        .linked_pathpoints_enabled
        .insert(FormId(ref_id), false);
    assert_eq!(sync_linked_pathpoints(&game, &mut state).len(), 1);
    assert!(!state.pathgrids[&cell].points[0].enabled);
    assert!(sync_linked_pathpoints(&game, &mut state).is_empty());

    game.oblivion_scripts
        .linked_pathpoints_enabled
        .remove(&FormId(ref_id));
    assert_eq!(sync_linked_pathpoints(&game, &mut state).len(), 1);
    assert!(state.pathgrids[&cell].points[0].enabled);

    let cell2 = 0x0002_0002u32;
    game.oblivion_scripts
        .linked_pathpoints_enabled
        .insert(FormId(ref_id), false);
    assert_eq!(sync_linked_pathpoints(&game, &mut state).len(), 1);
    state.pathgrids.insert(
        cell2,
        PathGrid {
            form_id: 0x0002_0901,
            cell: cell2,
            points: vec![PathGridPoint {
                pos: [10.0, 0.0, 0.0],
                connection_count: 0,
                auto_generated: false,
                enabled: true,
            }],
            adjacency: vec![vec![]],
            inter_cell: vec![],
            ref_links: vec![PathGridRefLink {
                reference: ref_id,
                points: vec![0],
            }],
        },
    );
    assert_eq!(sync_linked_pathpoints(&game, &mut state).len(), 1);
    assert!(!state.pathgrids[&cell2].points[0].enabled);
}

#[test]
fn failed_replan_cooldown_suppresses_busy_retries_and_clears_on_door_change() {
    let mut state = OblivionAiSystemState::default();
    let npc_id = FormId(0x0003_0010);
    let cell = 0x0003_0001;
    let door_id = FormId(0x0003_0055);
    let mut npc = OblivionNpcAiState {
        form_id: npc_id,
        cell_id: cell,
        space: Some(Space::Interior(cell)),
        pos: [0.0, 0.0, 0.0],
        current_package: Some(OblivionPackageType::Travel),
        authoritative_package_id: Some(FormId(0x0003_0020)),
        package_target_cell: Some(cell),
        package_target_pos: Some([500.0, 0.0, 0.0]),
        ..Default::default()
    };
    npc.refused_doors.insert(door_id);
    state.npcs.insert(npc_id, npc);

    let mut phys = make_phys();
    // Add static floor + solid separating wall so `has_loaded_interior_phys` is true and
    // route planning returns `None` cleanly instead of headless straight-line fallback.
    assert!(phys.world.add_static_box(1, [0.0, 0.0, -8.0], [100.0, 100.0, 8.0]));
    assert!(phys.world.add_static_box(2, [250.0, 0.0, 100.0], [16.0, 400.0, 200.0]));
    phys.world.update_queries();
    step_scripted_ai_with_nav_doors_and_portals(
        &mut state,
        1.0 / 60.0,
        |_| (false, false),
        OblivionNavMode::Hybrid,
        Space::Interior(cell),
        Some(&mut phys),
        None,
        |_| &[],
        |_| &[],
    );
    let cd_after_fail = state.npcs[&npc_id].failed_replan_cooldown;
    assert!(cd_after_fail > 0.4, "expected 0.5s cooldown, got {cd_after_fail}");
    assert!(state.npcs[&npc_id].failed_replan_key.is_some());

    // Even WITHOUT any refused_doors/waiting_door/blocked_edges marker on the NPC,
    // a door state change in the same space must clear failed_replan_cooldown immediately.
    state.npcs.get_mut(&npc_id).unwrap().refused_doors.clear();
    notify_door_state_changed(None, &mut state, Some(Space::Interior(cell)), door_id, None);
    assert_eq!(state.npcs[&npc_id].failed_replan_cooldown, 0.0);
    assert_eq!(state.npcs[&npc_id].failed_replan_key, None);
}

#[test]
fn installed_oblivion_talos_plaza_portal_index_parity_and_speed() {
    let Ok(root) = std::env::var("NVF_OBLIVION_DATA") else {
        return;
    };
    nvf_assets::data::set_oblivion_game(true);
    let dir = std::path::Path::new(&root).join("Data");
    let (schema, fn_table, fn_json) = load_tes4_schemas();
    let plugins = [fnv_esm::Plugin::open(&dir.join("Oblivion.esm")).expect("Oblivion.esm")];
    let lo = fnv_esm::LoadOrder::new(&plugins).expect("lo");
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let data = GameData::build(&lo, &schema, fn_table, &fn_json, &refs);
    let world = SimWorld::new(&forms, &refs, SimConfig::default());
    let mut game = Game::new(&data, world, GameConfig::default());

    let district = refs.cell_by_edid("ICTalosPlazaDistrict01").expect("Talos Plaza");
    let world_id = refs.world_of(district).expect("world").0;
    let space = Space::World(world_id);
    let mut loaded: BTreeSet<FormId> = refs
        .world_grid
        .get(&FormId(world_id))
        .into_iter()
        .flat_map(|g| g.values().copied())
        .collect();
    if let Some(&p) = refs.world_persistent.get(&FormId(world_id)) {
        loaded.insert(p);
    }
    game.set_loaded(loaded.clone());

    let mut ai_state = OblivionAiSystemState::default();
    let t_build = std::time::Instant::now();
    let portal_index = ai_state.ensure_portal_index(&game, 1);
    let build_us = t_build.elapsed().as_micros();

    let local_portals: Vec<AccessiblePortal> = loaded
        .iter()
        .flat_map(|c| refs.by_cell.get(c).into_iter().flatten())
        .copied()
        .filter_map(|door_ref| {
            let p = refs.get(door_ref)?;
            let tp = p.teleport?;
            let dest_r = refs.get(tp.door)?;
            let dest_cell = dest_r.cell?.0;
            Some(AccessiblePortal {
                pivot_approach: false,
                landing_loaded: false,
                door_ref,
                from_pos: p.pos,
                dest_cell,
                to_pos: tp.pos,
            })
        })
        .collect();
    assert!(!local_portals.is_empty());

    // Resolve actual interior barracks/district cells in Oblivion.esm by EDID (no hardcoded FormIDs).
    let target_cells: Vec<u32> = [
        "ICImperialWatchBarracks",
        "ICElvenGardensDistrict01",
        "ICMarketDistrict01",
        "ICTempleDistrict01",
    ]
    .iter()
    .filter_map(|edid| refs.cell_by_edid(edid).map(|c| c.0))
    .collect();
    assert!(!target_cells.is_empty());

    // Pick 6 real Talos Plaza NPCs from the loaded cells (no hardcoded FormIDs).
    let actors: Vec<FormId> = loaded
        .iter()
        .flat_map(|c| refs.by_cell.get(c).into_iter().flatten())
        .copied()
        .filter(|&id| refs.get(id).is_some_and(|p| p.sig == *b"ACHR"))
        .take(6)
        .collect();
    assert!(!actors.is_empty());

    let mut npcs_ref: Vec<OblivionNpcAiState> = actors
        .iter()
        .enumerate()
        .map(|(i, &fid)| OblivionNpcAiState {
            form_id: fid,
            cell_id: district.0,
            space: Some(space),
            pos: [0.0, 0.0, 0.0],
            package_target_cell: Some(target_cells[i % target_cells.len()]),
            ..Default::default()
        })
        .collect();
    let mut npcs_idx = npcs_ref.clone();

    let t_unindexed = std::time::Instant::now();
    for npc in &mut npcs_ref {
        select_package_portal(&game, npc, &local_portals);
    }
    let unindexed_us = t_unindexed.elapsed().as_micros();

    let mut phys = make_phys();
    let t_indexed = std::time::Instant::now();
    let mut frame = ActorDoorFrame::new_with_index(&game, &mut phys, space, portal_index);
    for npc in &mut npcs_idx {
        frame.select_package_portal(npc, &local_portals);
    }
    let indexed_us = t_indexed.elapsed().as_micros();

    for (r, x) in npcs_ref.iter().zip(npcs_idx.iter()) {
        assert_eq!(x.cross_cell_door_ref, r.cross_cell_door_ref);
        assert_eq!(x.cross_cell_dest, r.cross_cell_dest);
        assert_eq!(x.target_in_current_world, r.target_in_current_world);
    }
    eprintln!(
        "TALOS_PORTAL_BENCH index_build_us={build_us} unindexed_6npcs_us={unindexed_us} indexed_6npcs_us={indexed_us} speedup={:.1}x",
        (unindexed_us.max(1) as f64) / (indexed_us.max(1) as f64)
    );
}

#[test]
fn magic_runtime_arc_shares_reads_and_copy_on_writes_custom_mutations() {
    let mut base = fnv_game::oblivion_magic::OblivionMagicData::default();
    base.spells.insert(
        FormId(0x0010_0001),
        fnv_game::oblivion_magic::SpellDef {
            form_id: FormId(0x0010_0001),
            edid: "SynthBolt".into(),
            name: "Synth Bolt".into(),
            spell_type: fnv_game::oblivion_magic::SpellType::Spell,
            cost: 10,
            mastery: fnv_game::oblivion_rpg::MasteryTier::Novice,
            flags: 0,
            effects: Vec::new(),
        },
    );
    let mut rt = crate::oblivion_magic::OblivionMagicRuntime {
        data: Some(std::sync::Arc::new(base)),
        ..Default::default()
    };
    // Read-path clone must share the exact same Arc allocation (O(1) refcount bump).
    let snap = rt.data.clone().expect("loaded");
    assert!(std::sync::Arc::ptr_eq(&snap, rt.data.as_ref().unwrap()));

    // Copy-on-write mutation via `data_mut()` must isolate cleanly without mutating `snap`.
    let custom_id = FormId(0xFD00_0001);
    rt.data_mut().unwrap().spells.insert(
        custom_id,
        fnv_game::oblivion_magic::SpellDef {
            form_id: custom_id,
            edid: "SynthCustom".into(),
            name: "Synth Custom".into(),
            spell_type: fnv_game::oblivion_magic::SpellType::Spell,
            cost: 15,
            mastery: fnv_game::oblivion_rpg::MasteryTier::Novice,
            flags: 0,
            effects: Vec::new(),
        },
    );
    assert!(!snap.spells.contains_key(&custom_id));
    assert!(rt.data.as_ref().unwrap().spells.contains_key(&custom_id));
}

#[test]
fn gmst_canonical_default_table_is_cached_singleton() {
    let a = crate::oblivion_gmsts::canonical_default_table();
    let b = crate::oblivion_gmsts::canonical_default_table();
    assert!(std::ptr::eq(a, b));
}

#[test]
fn flip_anim_discovery_handles_late_assets_edits_isolation_and_rebind_retirement() {
    use bevy::asset::AssetEvent;
    use bevy::prelude::*;
    use fnv_nif::flip::FlipController;
    use fnv_nif::scene::Decoded;
    use fnv_nif::{Struct, Value as V};
    use nvf_assets::nif_material::NifMaterial;
    use nvf_assets::nif_spawn::oblivion_nif::OblivionFlipAnim;
    use std::sync::Arc;
    use std::time::Duration;

    nvf_assets::data::set_oblivion_game(true);

    let key = |t: f32, v: f32| {
        V::Struct(Struct {
            fields: vec![("time".into(), V::Float(t)), ("value".into(), V::Float(v))],
        })
    };
    let tex = |file: &str| Struct {
        fields: vec![(
            "file_name".into(),
            V::Str {
                index: None,
                text: Some(file.into()),
            },
        )],
    };
    // Direct non-sequenced flipbook: f0 at t=0, f1 at t=1, f2 at t=2 (CYCLE_CLAMP).
    let decoded = Decoded {
        lineage: vec![
            vec!["NiFlipController".into()],    // 0
            vec!["NiFloatInterpolator".into()], // 1
            vec!["NiFloatData".into()],         // 2
            vec!["NiSourceTexture".into()],     // 3
            vec!["NiSourceTexture".into()],     // 4
            vec!["NiSourceTexture".into()],     // 5
        ],
        blocks: vec![
            Ok(Struct {
                fields: vec![
                    ("flags".into(), V::Int(0x0C)), // active + clamp
                    ("sources".into(), V::RefList(vec![3, 4, 5])),
                    ("texture_slot".into(), V::Int(0)),
                    ("interpolator".into(), V::Ref(1)),
                    ("start_time".into(), V::Float(0.)),
                    ("stop_time".into(), V::Float(2.)),
                ],
            }),
            Ok(Struct {
                fields: vec![("data".into(), V::Ref(2))],
            }),
            Ok(Struct {
                fields: vec![(
                    "data".into(),
                    V::Struct(Struct {
                        fields: vec![
                            ("interpolation".into(), V::Int(1)),
                            (
                                "keys".into(),
                                V::List(vec![key(0.0, 0.0), key(1.0, 1.0), key(2.0, 2.0)]),
                            ),
                        ],
                    }),
                )],
            }),
            Ok(tex("f0.dds")),
            Ok(tex("f1.dds")),
            Ok(tex("f2.dds")),
        ],
    };
    let ctrl = FlipController::read(&decoded, 0).expect("direct flip controller");

    let mut app = App::new();
    app.add_plugins(TaskPoolPlugin::default());
    app.init_resource::<Time>();
    app.init_resource::<Assets<NifMaterial>>();
    app.init_resource::<Assets<Image>>();
    app.add_message::<AssetEvent<NifMaterial>>();
    app.add_plugins(crate::oblivion_flip_anim::OblivionFlipAnimPlugin);

    let (f0, f1, f2) = {
        let mut imgs = app.world_mut().resource_mut::<Assets<Image>>();
        (
            imgs.add(Image::default()),
            imgs.add(Image::default()),
            imgs.add(Image::default()),
        )
    };
    let make_anim = || {
        Arc::new(OblivionFlipAnim::from_tracks(vec![(
            ctrl.clone(),
            vec![Some(f0.clone()), Some(f1.clone()), Some(f2.clone())],
        )]))
    };
    let step = |app: &mut App, dt: f32| {
        app.world_mut()
            .resource_mut::<Time>()
            .advance_by(Duration::from_secs_f32(dt));
        app.update();
    };
    let tex_of = |app: &App, e: Entity| -> Option<Handle<Image>> {
        let h = &app.world().get::<MeshMaterial3d<NifMaterial>>(e).unwrap().0;
        app.world()
            .resource::<Assets<NifMaterial>>()
            .get(h)
            .and_then(|m| m.base.base_color_texture.clone())
    };

    // 1. 500 static meshes + 2 shared flip entities.
    let static_mat = app
        .world_mut()
        .resource_mut::<Assets<NifMaterial>>()
        .add(NifMaterial::default());
    for _ in 0..500 {
        app.world_mut().spawn(MeshMaterial3d(static_mat.clone()));
    }
    let mut flip_mat = NifMaterial::default();
    flip_mat.extension.oblivion_flip = Some(make_anim());
    let shared_flip = app
        .world_mut()
        .resource_mut::<Assets<NifMaterial>>()
        .add(flip_mat);
    let e1 = app.world_mut().spawn(MeshMaterial3d(shared_flip.clone())).id();
    let e2 = app.world_mut().spawn(MeshMaterial3d(shared_flip)).id();

    // 2. Late-loaded material handle attached BEFORE asset exists in `Assets<NifMaterial>`.
    let late_handle: Handle<NifMaterial> =
        Handle::Uuid(bevy::asset::uuid::Uuid::from_u128(0xDEAD_BEEF_0001), std::marker::PhantomData);
    let e_late = app
        .world_mut()
        .spawn(MeshMaterial3d(late_handle.clone()))
        .id();

    // 3. Initially static material that will be edited in-place later to carry a flip track.
    let editable_mat = app
        .world_mut()
        .resource_mut::<Assets<NifMaterial>>()
        .add(NifMaterial::default());
    let e_edit = app
        .world_mut()
        .spawn(MeshMaterial3d(editable_mat.clone()))
        .id();

    step(&mut app, 0.0);
    // Shared handles must isolate cleanly and pick frame 0.
    assert_eq!(tex_of(&app, e1), Some(f0.clone()));
    assert_eq!(tex_of(&app, e2), Some(f0.clone()));
    assert_ne!(
        app.world().get::<MeshMaterial3d<NifMaterial>>(e1).unwrap().0.id(),
        app.world().get::<MeshMaterial3d<NifMaterial>>(e2).unwrap().0.id(),
        "shared flip handle must isolate per entity"
    );
    assert!(!app.world().entity(e_late).contains::<crate::oblivion_flip_anim::OblivionFlipInstance>());
    assert!(!app.world().entity(e_edit).contains::<crate::oblivion_flip_anim::OblivionFlipInstance>());

    // Now insert the late-loaded material WITHOUT touching `e_late`'s MeshMaterial3d component!
    {
        let mut late_m = NifMaterial::default();
        late_m.extension.oblivion_flip = Some(make_anim());
        let _ = app
            .world_mut()
            .resource_mut::<Assets<NifMaterial>>()
            .insert(late_handle.id(), late_m);
    }
    // Also edit `editable_mat` in-place to add a flip track and emit `AssetEvent::Modified`.
    {
        let mut mats = app.world_mut().resource_mut::<Assets<NifMaterial>>();
        mats.get_mut(&editable_mat).unwrap().extension.oblivion_flip = Some(make_anim());
    }
    app.world_mut()
        .resource_mut::<Messages<AssetEvent<NifMaterial>>>()
        .write(AssetEvent::Modified {
            id: editable_mat.id(),
        });

    step(&mut app, 1.0);
    // e1 & e2 advance to f1; e_late and e_edit are both discovered at f0!
    assert_eq!(tex_of(&app, e1), Some(f1.clone()));
    assert_eq!(tex_of(&app, e2), Some(f1.clone()));
    assert!(app.world().entity(e_late).contains::<crate::oblivion_flip_anim::OblivionFlipInstance>());
    assert!(app.world().entity(e_edit).contains::<crate::oblivion_flip_anim::OblivionFlipInstance>());
    assert_eq!(tex_of(&app, e_late), Some(f0.clone()));
    assert_eq!(tex_of(&app, e_edit), Some(f0.clone()));

    // 4. Rebind `e2` to a non-flip static material: must retire OblivionFlipInstance without advancing clocks.
    app.world_mut()
        .entity_mut(e2)
        .insert(MeshMaterial3d(static_mat.clone()));
    step(&mut app, 1.0);
    assert!(
        !app.world().entity(e2).contains::<crate::oblivion_flip_anim::OblivionFlipInstance>(),
        "rebinding to a non-flip material must retire OblivionFlipInstance"
    );
    assert_eq!(tex_of(&app, e1), Some(f2.clone()));
    assert_eq!(tex_of(&app, e_late), Some(f1.clone()));
    assert_eq!(tex_of(&app, e_edit), Some(f1.clone()));
}

#[test]
fn t94_space_portal_index_discovers_runtime_moved_receiving_partner_with_reused_index() {
    let (schema, fn_table, fn_json) = load_tes4_schemas();
    let base_id = 0x0002_0000u32;
    let bytes = build_multi_hop_portal_plugin(base_id);
    let plugin = Plugin::parse(&bytes, "synth_moved_partner.esp".to_string()).expect("parse");
    let plugins = [plugin];
    let lo = LoadOrder::new(&plugins).expect("lo");
    let forms = FormStore::build(&lo, &schema);
    let placed = RefTable::build(&lo, &schema);
    let data = GameData::build(&lo, &schema, fn_table, &fn_json, &placed);
    let world = SimWorld::new(&forms, &placed, SimConfig::default());
    let mut game = Game::new(&data, world, GameConfig::default());
    let cell_a = base_id + 1;
    let cell_b = base_id + 2;
    let cell_e = base_id + 5; // Originally isolated cell (no authored doors into E)
    let d_cb_open = FormId(base_id + 203); // Receiving partner of B's unlocked exit d_bc_open
    game.set_loaded(BTreeSet::from([FormId(cell_a)]));

    let local_portals = vec![AccessiblePortal {
        pivot_approach: false,
        landing_loaded: false,
        door_ref: FormId(base_id + 100),
        from_pos: [200.0, 0.0, 0.0],
        dest_cell: cell_b,
        to_pos: [10.0, 0.0, 0.0],
    }];

    // Build ONE SpacePortalIndex BEFORE moving the partner door.
    let mut ai_state = OblivionAiSystemState::default();
    let index = ai_state.ensure_portal_index(&game, 1);

    // Move B's receiving partner `d_cb_open` at runtime from Cell C to isolated Cell E!
    game.world.get(d_cb_open).unwrap().cell = Some(FormId(cell_e));

    // Reuse the SAME SpacePortalIndex: both unindexed and indexed must discover A -> B -> E!
    let mut npc_ref = OblivionNpcAiState {
        form_id: FormId(base_id + 901),
        cell_id: cell_a,
        pos: [0.0, 0.0, 0.0],
        package_target_cell: Some(cell_e),
        ..Default::default()
    };
    let mut npc_idx = npc_ref.clone();
    select_package_portal(&game, &mut npc_ref, &local_portals);
    let mut phys = make_phys();
    let mut frame = ActorDoorFrame::new_with_index(
        &game,
        &mut phys,
        Space::Interior(cell_a),
        index,
    );
    frame.select_package_portal(&mut npc_idx, &local_portals);

    assert_eq!(npc_ref.cross_cell_door_ref, Some(FormId(base_id + 100)));
    assert_eq!(
        npc_idx.cross_cell_door_ref, npc_ref.cross_cell_door_ref,
        "reused SpacePortalIndex must match unindexed first_portal after partner moves to Cell E"
    );
    assert_eq!(npc_idx.cross_cell_dest, npc_ref.cross_cell_dest);
}

#[test]
fn t94_portal_chain_avoiding_preserves_f32_margin_witness() {
    // Exact T94 binary32 counterexample:
    // Start (Space 1) at (0,0) -> two entrances into intermediate Space 2:
    //   Door 1: departs at (1,0) [cost = 1.0], arrives at (0,0) in Space 2
    //   Door 2: departs at (100.99995, 0) [cost = 100.99995_f32], arrives at (100,0) in Space 2
    // Outgoing Door 3 from Space 2 to Goal (Space 3): departs at (100,0), arrives at (0,0) in Space 3 (goal at (0,0)).
    // Optimal path is Door 2 -> Door 3 with cost 100.99995 < 101.0 (Door 1 -> Door 3).
    // Conservative f64 dominance pruning must NOT prune arrival 2!
    let s1 = Space::Interior(0x101);
    let s2 = Space::Interior(0x102);
    let s3 = Space::Interior(0x103);

    let mut grids = PathGrids::default();
    let nav = NavGraph::default();
    grids.connect(
        Place { space: s1, pos: [1.0, 0.0, 0.0] },
        Place { space: s2, pos: [0.0, 0.0, 0.0] },
        DoorEdge {
            door: 1,
            to_door: 11,
            arrival: [0.0, 0.0, 0.0],
            arrival_heading: 0.0,
            to: 0,
            door_at: Some([1.0, 0.0, 0.0]),
        },
    );
    grids.connect(
        Place { space: s1, pos: [100.99995f32, 0.0, 0.0] },
        Place { space: s2, pos: [100.0, 0.0, 0.0] },
        DoorEdge {
            door: 2,
            to_door: 12,
            arrival: [100.0, 0.0, 0.0],
            arrival_heading: 0.0,
            to: 0,
            door_at: Some([100.99995f32, 0.0, 0.0]),
        },
    );
    grids.connect(
        Place { space: s2, pos: [100.0, 0.0, 0.0] },
        Place { space: s3, pos: [0.0, 0.0, 0.0] },
        DoorEdge {
            door: 3,
            to_door: 13,
            arrival: [0.0, 0.0, 0.0],
            arrival_heading: 0.0,
            to: 0,
            door_at: Some([100.0, 0.0, 0.0]),
        },
    );

    let from = Place { space: s1, pos: [0.0, 0.0, 0.0] };
    let goal = Place { space: s3, pos: [0.0, 0.0, 0.0] };
    let params = PathParams::default();
    let (chain, _exp) = crate::navmesh::portal_chain_avoiding(&grids, &nav, from, goal, &params, &[]);
    let chain = chain.expect("path must exist");
    assert_eq!(chain.len(), 2);
    assert_eq!(
        chain[0].1.door, 2,
        "f32-margin arrival (cost 100.99995 < 101.0) must not be pruned by dominance check"
    );
    assert_eq!(chain[1].1.door, 3);
}

#[test]
fn t94_c2_portal_chain_avoiding_long_segment_300000_exact_witness() {
    // Exact T94 Cycle-2 binary32 witness:
    // Start (s1) at (0,0) -> two entrances into intermediate s2:
    //   Door 1: departs (50.016f32, 0), arrives (0.0, 0) in s2
    //   Door 2: departs (150.0361f32, 0), arrives (100.016f32, 0) in s2
    // Single exit from s2 to Goal (s3):
    //   Door 3: departs (300000.0f32, 0), arrives (0.0, 0) in s3 (goal at (0,0)).
    // In binary32:
    //   Route 1: 50.016f32 + (300000.0f32 - 0.0f32) = 300050.03125f32
    //   Route 2: 150.0361f32 + (300000.0f32 - 100.016f32) = 300050.0f32
    // Route 2 (Door 2 -> Door 3) is strictly cheaper in f32 and must win!
    let s1 = Space::Interior(0x201);
    let s2 = Space::Interior(0x202);
    let s3 = Space::Interior(0x203);

    let mut grids = PathGrids::default();
    let nav = NavGraph::default();
    grids.connect(
        Place { space: s1, pos: [50.016f32, 0.0, 0.0] },
        Place { space: s2, pos: [0.0, 0.0, 0.0] },
        DoorEdge {
            door: 1,
            to_door: 11,
            arrival: [0.0, 0.0, 0.0],
            arrival_heading: 0.0,
            to: 0,
            door_at: Some([50.016f32, 0.0, 0.0]),
        },
    );
    grids.connect(
        Place { space: s1, pos: [150.0361f32, 0.0, 0.0] },
        Place { space: s2, pos: [100.016f32, 0.0, 0.0] },
        DoorEdge {
            door: 2,
            to_door: 12,
            arrival: [100.016f32, 0.0, 0.0],
            arrival_heading: 0.0,
            to: 0,
            door_at: Some([150.0361f32, 0.0, 0.0]),
        },
    );
    grids.connect(
        Place { space: s2, pos: [300000.0f32, 0.0, 0.0] },
        Place { space: s3, pos: [0.0, 0.0, 0.0] },
        DoorEdge {
            door: 3,
            to_door: 13,
            arrival: [0.0, 0.0, 0.0],
            arrival_heading: 0.0,
            to: 0,
            door_at: Some([300000.0f32, 0.0, 0.0]),
        },
    );

    let (chain, _) = crate::navmesh::portal_chain_avoiding(
        &grids,
        &nav,
        Place { space: s1, pos: [0.0, 0.0, 0.0] },
        Place { space: s3, pos: [0.0, 0.0, 0.0] },
        &PathParams::default(),
        &[],
    );
    let chain = chain.expect("path must exist");
    assert_eq!(chain.len(), 2);
    assert_eq!(
        chain[0].1.door, 2,
        "long-segment f32 witness (300050.0 < 300050.03125) must pick Door 2"
    );
    assert_eq!(chain[1].1.door, 3);
}

#[test]
fn t94_passive_ally_joins_first_combat_started_earlier_in_same_tick_both_orders() {
    let (schema, fn_table, fn_json) = load_tes4_schemas();
    // Build a minimal TES4 plugin with 3 actors in one interior cell and 2 hostile factions.
    let cell = 0x0003_0001u32;
    let fact_agg = 0x0003_0010u32;
    let fact_ally = 0x0003_0011u32;
    let npc_base = 0x0003_0020u32;

    let make_actor_ref = |id: u32, x: f32| {
        let mut data = [0u8; 24];
        data[..4].copy_from_slice(&x.to_le_bytes());
        let body = [sub(b"NAME", &npc_base.to_le_bytes()), sub(b"DATA", &data)].concat();
        tes4_rec(b"ACHR", 0, id, &body)
    };

    for (agg_id, passive_id, victim_id) in [
        // Order A: aggressive actor's FormID sorts BEFORE passive ally's FormID (BTreeMap order).
        (FormId(0x0003_1001), FormId(0x0003_1002), FormId(0x0003_1003)),
        // Order B: passive ally's FormID sorts BEFORE aggressive actor (sanity control).
        (FormId(0x0003_1002), FormId(0x0003_1001), FormId(0x0003_1003)),
    ] {
        let npc_rec = tes4_rec(b"NPC_", 0, npc_base, &sub(b"EDID", &cstr("CombatNpc")));
        let blk = interior_cell_block(
            cell,
            "ArenaCell",
            &[
                make_actor_ref(agg_id.0, 0.0),
                make_actor_ref(passive_id.0, 100.0),
                make_actor_ref(victim_id.0, 50.0),
            ],
        );
        let cell_sub = tes4_grup(0u32.to_le_bytes(), 2, &blk);
        let bytes = tes4_plugin(&[
            tes4_grup(*b"NPC_", 0, &npc_rec),
            tes4_grup(*b"CELL", 0, &cell_sub),
        ]);
        let plugin = Plugin::parse(&bytes, "combat_order.esp".into()).unwrap();
        let plugins = [plugin];
        let lo = LoadOrder::new(&plugins).unwrap();
        let forms = FormStore::build(&lo, &schema);
        let placed = RefTable::build(&lo, &schema);
        let data = GameData::build(&lo, &schema, fn_table.clone(), &fn_json, &placed);
        let world = SimWorld::new(&forms, &placed, SimConfig::default());
        let mut game = Game::new(&data, world, GameConfig::default());
        game.set_loaded(BTreeSet::from([FormId(cell)]));

        let mut ai_state = OblivionAiSystemState::default();
        ai_state
            .faction_reactions
            .insert((FormId(fact_agg), FormId(fact_ally)), -100);
        ai_state
            .faction_reactions
            .insert((FormId(fact_ally), FormId(fact_agg)), -100);
        ai_state.npcs.insert(
            agg_id,
            OblivionNpcAiState {
                form_id: agg_id,
                cell_id: cell,
                space: Some(Space::Interior(cell)),
                pos: [0.0, 0.0, 0.0],
                aggression: 100, // Aggressive!
                factions: vec![(FormId(fact_agg), 0)],
                hp_ratio: 1.0,
                ..Default::default()
            },
        );
        ai_state.npcs.insert(
            passive_id,
            OblivionNpcAiState {
                form_id: passive_id,
                cell_id: cell,
                space: Some(Space::Interior(cell)),
                pos: [100.0, 0.0, 0.0],
                aggression: 5, // Passive (<= PASSIVE_AGGRESSION_MAX), defends allies!
                factions: vec![(FormId(fact_ally), 0)],
                hp_ratio: 1.0,
                ..Default::default()
            },
        );
        ai_state.npcs.insert(
            victim_id,
            OblivionNpcAiState {
                form_id: victim_id,
                cell_id: cell,
                space: Some(Space::Interior(cell)),
                pos: [50.0, 0.0, 0.0],
                aggression: 5,
                factions: vec![(FormId(fact_ally), 0)],
                hp_ratio: 1.0,
                ..Default::default()
            },
        );

        crate::ai::sync_actor_packages(&mut game, &mut ai_state);
        assert!(
            game.combat_target_of(agg_id).is_some(),
            "aggressive actor must initiate combat"
        );
        if agg_id < passive_id {
            assert_eq!(
                game.combat_target_of(passive_id),
                Some(agg_id),
                "later passive ally must immediately see combat started earlier in the same tick"
            );
        } else {
            // When passive runs before aggressive in tick 1, tick 2 sees the active combat.
            crate::ai::sync_actor_packages(&mut game, &mut ai_state);
            assert_eq!(game.combat_target_of(passive_id), Some(agg_id));
        }
    }
}

#[test]
fn t94_origin_sync_reconciles_warm_hydrate_changed_ability_and_attribute_saturation() {
    use crate::oblivion_magic::{
        hydrate_oblivion_magic_state, snapshot_oblivion_magic_state, OblivionMagicRuntime,
    };
    use fnv_game::oblivion_rpg::OblivionCharacterState;

    let build_plugin = |magicka_bonus: u32, intel_bonus: u32| -> Plugin {
        let mut spit = [0u8; 16];
        spit[0..4].copy_from_slice(&4u32.to_le_bytes()); // Ability
        let mut efit_mp = [0u8; 24];
        efit_mp[0..4].copy_from_slice(b"FOMM");
        efit_mp[4..8].copy_from_slice(&magicka_bonus.to_le_bytes());
        let mut efit_int = [0u8; 24];
        efit_int[0..4].copy_from_slice(b"FOAT");
        efit_int[4..8].copy_from_slice(&intel_bonus.to_le_bytes());
        efit_int[20..24].copy_from_slice(&1i32.to_le_bytes()); // Intelligence

        let spel_body = [
            sub(b"EDID", &cstr("SynthAbility")),
            sub(b"SPIT", &spit),
            sub(b"EFIT", &efit_mp),
            sub(b"EFIT", &efit_int),
        ]
        .concat();
        let race_body = [
            sub(b"EDID", &cstr("SynthRace")),
            sub(b"SPLO", &0x0000_0901u32.to_le_bytes()),
        ]
        .concat();
        let bsgn_body = sub(b"EDID", &cstr("SynthSign"));
        let bytes = tes4_plugin(&[
            tes4_grup(*b"SPEL", 0, &tes4_rec(b"SPEL", 0, 0x0000_0901, &spel_body)),
            tes4_grup(*b"RACE", 0, &tes4_rec(b"RACE", 0, 0x0000_0902, &race_body)),
            tes4_grup(*b"BSGN", 0, &tes4_rec(b"BSGN", 0, 0x0000_0903, &bsgn_body)),
        ]);
        Plugin::parse(&bytes, "OriginTest.esm".into()).expect("parse plugin")
    };

    let race_id = Some(FormId(0x0000_0902));
    let sign_id = Some(FormId(0x0000_0903));

    // 1. Save written under older override (+20 magicka, +10 INT).
    let old_plugins = [build_plugin(20, 10)];
    let old_lo = LoadOrder::new(&old_plugins).unwrap();
    let mut old_rt = OblivionMagicRuntime::default();
    let mut old_ch = OblivionCharacterState::default();
    old_ch.birthsign = sign_id;
    assert!(old_rt.sync_player_origin_from_load_order(&mut old_ch, race_id, &old_lo));
    assert_eq!(old_rt.state.applied_origin_bonus.magicka_bonus, 20.0);
    let old_snap = snapshot_oblivion_magic_state(&old_rt);

    // 2. Warm runtime synced to current override (+50 magicka, +10 INT; same IDs).
    let cur_plugins = [build_plugin(50, 10)];
    let cur_lo = LoadOrder::new(&cur_plugins).unwrap();
    let mut warm_rt = OblivionMagicRuntime::default();
    let mut warm_ch = OblivionCharacterState::default();
    warm_ch.birthsign = sign_id;
    assert!(warm_rt.sync_player_origin_from_load_order(&mut warm_ch, race_id, &cur_lo));
    assert!(!warm_rt.sync_player_origin_from_load_order(&mut warm_ch, race_id, &cur_lo));
    assert_eq!(warm_rt.state.applied_origin_bonus.magicka_bonus, 50.0);

    // 3. Hydrate older-override save over the warm runtime, then sync against `cur_lo`.
    hydrate_oblivion_magic_state(&mut warm_rt, &old_snap);
    let mut loaded_ch = old_ch.clone();
    assert!(
        warm_rt.sync_player_origin_from_load_order(&mut loaded_ch, race_id, &cur_lo),
        "hydrating an older override save over a warm runtime must reconcile origin bonus"
    );
    assert_eq!(warm_rt.state.applied_origin_bonus.magicka_bonus, 50.0);

    // 4. Changed referenced SPEL ability (+85 magicka, +20 INT) with completely identical RACE/BSGN records & IDs.
    let mod_plugins = [build_plugin(85, 20)];
    let mod_lo = LoadOrder::new(&mod_plugins).unwrap();
    // Place attribute near BASE_ATTRIBUTE_MAX (100) so +20 INT saturates to +15 applied delta.
    loaded_ch.set_attribute(fnv_game::oblivion_rpg::OblivionAttribute::Intelligence, 95);
    assert!(
        warm_rt.sync_player_origin_from_load_order(&mut loaded_ch, race_id, &mod_lo),
        "changing only the referenced SPEL ability must invalidate content digest"
    );
    assert_eq!(warm_rt.state.applied_origin_bonus.magicka_bonus, 85.0);
    assert_eq!(warm_rt.state.applied_origin_bonus.attribute_deltas[1], 15);
    assert_eq!(loaded_ch.attributes[1], 100);
    // Steady frame while saturated must remain idempotent (no oscillation).
    assert!(!warm_rt.sync_player_origin_from_load_order(&mut loaded_ch, race_id, &mod_lo));

    // 5. Character attribute changes out of saturation on the EXACT same LoadOrder & origin IDs:
    // cache must observe `character.attributes` and reconcile the full +20 INT delta!
    loaded_ch.set_attribute(fnv_game::oblivion_rpg::OblivionAttribute::Intelligence, 70);
    assert!(
        warm_rt.sync_player_origin_from_load_order(&mut loaded_ch, race_id, &mod_lo),
        "changing character attributes across saturation boundary must invalidate origin cache"
    );
    assert_eq!(warm_rt.state.applied_origin_bonus.attribute_deltas[1], 20);
    assert_eq!(loaded_ch.attributes[1], 75);
}

#[test]
fn t94_sync_linked_pathpoints_detects_equal_count_same_cell_replacement() {
    let (schema, fn_table, fn_json) = load_tes4_schemas();
    let bytes = build_multi_hop_portal_plugin(0x0004_0000);
    let plugin = Plugin::parse(&bytes, "linked_replace.esp".into()).unwrap();
    let plugins = [plugin];
    let lo = LoadOrder::new(&plugins).unwrap();
    let forms = FormStore::build(&lo, &schema);
    let placed = RefTable::build(&lo, &schema);
    let data = GameData::build(&lo, &schema, fn_table, &fn_json, &placed);
    let world = SimWorld::new(&forms, &placed, SimConfig::default());
    let mut game = Game::new(&data, world, GameConfig::default());

    let cell = 0x0004_0001u32;
    let link_ref = FormId(0x0004_0999);
    game.oblivion_scripts
        .linked_pathpoints_enabled
        .insert(link_ref, false);

    let mut state = OblivionAiSystemState::default();
    state.pathgrids.insert(
        cell,
        PathGrid {
            form_id: 0xAA01,
            cell,
            points: vec![PathGridPoint {
                pos: [0.0, 0.0, 0.0],
                connection_count: 0,
                auto_generated: false,
                enabled: true,
            }],
            adjacency: vec![vec![]],
            inter_cell: vec![],
            ref_links: vec![PathGridRefLink {
                reference: link_ref.0,
                points: vec![0],
            }],
        },
    );
    assert!(!sync_linked_pathpoints(&game, &mut state).is_empty());
    assert!(!state.pathgrids[&cell].points[0].enabled);

    // Replace the cell's PathGrid with an equal-count replacement (different form_id, enabled=true)
    // while `linked_pathpoints_enabled` is unchanged: cache must detect grid identity change!
    state.pathgrids.insert(
        cell,
        PathGrid {
            form_id: 0xAA02,
            cell,
            points: vec![PathGridPoint {
                pos: [10.0, 0.0, 0.0],
                connection_count: 0,
                auto_generated: false,
                enabled: true,
            }],
            adjacency: vec![vec![]],
            inter_cell: vec![],
            ref_links: vec![PathGridRefLink {
                reference: link_ref.0,
                points: vec![0],
            }],
        },
    );
    assert!(
        !sync_linked_pathpoints(&game, &mut state).is_empty(),
        "equal-count same-cell pathgrid replacement must re-apply active linked toggles"
    );
    assert!(!state.pathgrids[&cell].points[0].enabled);

    // T94-C2 N2: Replace the SAME cell with IDENTICAL form_id (0xAA02), point count (1),
    // and link count (1) starting enabled=true while toggles are unchanged.
    state.pathgrids.insert(
        cell,
        PathGrid {
            form_id: 0xAA02,
            cell,
            points: vec![PathGridPoint {
                pos: [20.0, 0.0, 0.0],
                connection_count: 0,
                auto_generated: false,
                enabled: true,
            }],
            adjacency: vec![vec![]],
            inter_cell: vec![],
            ref_links: vec![PathGridRefLink {
                reference: link_ref.0,
                points: vec![0],
            }],
        },
    );
    assert!(
        !sync_linked_pathpoints(&game, &mut state).is_empty(),
        "identical form_id & shape in-place pathgrid replacement must invalidate generation and re-apply toggles"
    );
    assert!(!state.pathgrids[&cell].points[0].enabled);

    // T94-C2 N2: A formerly unlinked cell gains a link at unchanged total grid count.
    let unlinked_cell = 0x0004_0002u32;
    state.pathgrids.insert(
        unlinked_cell,
        PathGrid {
            form_id: 0xBB01,
            cell: unlinked_cell,
            points: vec![PathGridPoint {
                pos: [0.0, 0.0, 0.0],
                connection_count: 0,
                auto_generated: false,
                enabled: true,
            }],
            adjacency: vec![vec![]],
            inter_cell: vec![],
            ref_links: Vec::new(),
        },
    );
    assert!(sync_linked_pathpoints(&game, &mut state).is_empty());
    assert!(state.pathgrids[&unlinked_cell].points[0].enabled);

    // Replace unlinked_cell in-place (grid count stays 2) with a grid that now carries `link_ref`.
    state.pathgrids.insert(
        unlinked_cell,
        PathGrid {
            form_id: 0xBB01,
            cell: unlinked_cell,
            points: vec![PathGridPoint {
                pos: [0.0, 0.0, 0.0],
                connection_count: 0,
                auto_generated: false,
                enabled: true,
            }],
            adjacency: vec![vec![]],
            inter_cell: vec![],
            ref_links: vec![PathGridRefLink {
                reference: link_ref.0,
                points: vec![0],
            }],
        },
    );
    assert!(
        !sync_linked_pathpoints(&game, &mut state).is_empty(),
        "formerly unlinked cell gaining a ref_link at unchanged grid count must be detected and toggled"
    );
    assert!(!state.pathgrids[&unlinked_cell].points[0].enabled);
}

#[test]
#[ignore = "opt-in installed 2006 Oblivion.esm T131 cyclic stutter profiler"]
fn t131_profile_exterior_cyrodiil_cell_6_19_installed() {
    use std::collections::{HashMap, HashSet};
    use std::path::Path;
    use std::time::Instant;

    let Some(root) = std::env::var_os("NVF_OBLIVION_DATA") else {
        eprintln!("T131_PROF: set NVF_OBLIVION_DATA to run installed profiler");
        return;
    };
    let data_dir = Path::new(&root).join("Data");
    let master = data_dir.join("Oblivion.esm");
    if !master.exists() {
        eprintln!("T131_PROF: Oblivion.esm not found at {}", master.display());
        return;
    }

    let t_load = Instant::now();
    let (schema, fn_table, fn_json) = load_tes4_schemas();
    let raw = std::fs::read(&master).expect("read Oblivion.esm");
    let plugin = Plugin::parse(&raw, "Oblivion.esm".into()).expect("parse Oblivion.esm");
    let plugins = [plugin];
    let lo = LoadOrder::new(&plugins).expect("load order");
    let forms = FormStore::build(&lo, &schema);
    let placed = RefTable::build(&lo, &schema);
    let data = GameData::build(&lo, &schema, fn_table, &fn_json, &placed);
    let world_idx = fnv_world::WorldIndex::build(&lo, &schema);
    let vfs = fnv_vfs::Vfs::open(&data_dir, &[]).expect("open Oblivion VFS");
    eprintln!(
        "T131_PROF: loaded Oblivion.esm in {:.1} ms (quests={}, scripts={}, placed={})",
        t_load.elapsed().as_secs_f64() * 1e3,
        data.quests.len(),
        data.scripts.len(),
        placed.iter().count()
    );

    let mut world = SimWorld::new(&forms, &placed, SimConfig::default());
    // Tamriel worldspace (0x3C), cell (6, 19), pos [26796, 80343, 1454], 10:30 AM.
    let tamriel = 0x0000_003Cu32;
    let ws = &world_idx.worldspaces[&tamriel];
    let centre = (6i32, 19i32);
    let centre_cell = *ws.grid.get(&centre).expect("Tamriel (6,19)");
    if let Ok(pc) = world.get(FormId::PLAYER_REF) {
        pc.cell = Some(FormId(centre_cell));
        pc.pos = [26796.0, 80343.0, 1454.0];
    }
    let _ = world.advance_hours(1.5); // ~10:30

    let cfg = GameConfig {
        frame_seconds: 1.0 / 60.0,
        package_interval: Some(10.0),
        ..GameConfig::default()
    };
    let mut game = Game::new(&data, world, cfg);
    // Load 6x6 = 36 exterior cells centered around (6,19) matching HUD `cells 36`.
    let mut loaded_cells = BTreeSet::new();
    if let Some(pc_cell) = ws.persistent_cell {
        loaded_cells.insert(FormId(pc_cell));
    }
    for dx in -3..=2 {
        for dy in -3..=2 {
            if let Some(&cid) = ws.grid.get(&(centre.0 + dx, centre.1 + dy)) {
                loaded_cells.insert(FormId(cid));
            }
        }
    }
    game.set_loaded(loaded_cells.clone());

    let stats_line = |label: &str, samples: &[f64]| {
        let mut s = samples.to_vec();
        s.sort_by(|a, b| a.total_cmp(b));
        let n = s.len().max(1);
        let avg = s.iter().sum::<f64>() / n as f64;
        let p50 = s[n / 2];
        let p95 = s[(n * 95 / 100).min(n - 1)];
        let p99 = s[(n * 99 / 100).min(n - 1)];
        let top1_count = (n / 100).max(1);
        let one_pct_low = s[n - top1_count..].iter().sum::<f64>() / top1_count as f64;
        let max = s[n - 1];
        eprintln!(
            "T131_PROF {label}: n={n} avg={avg:.3}ms p50={p50:.3}ms p95={p95:.3}ms p99={p99:.3}ms 1%low={one_pct_low:.3}ms max={max:.3}ms"
        );
    };

    // 1. Profile `Game::tick()` across 720 frames (12.0s @ 60 Hz) covering 5s & 10s quest/package cycles!
    let mut tick_ms = Vec::with_capacity(720);
    let mut spikes: Vec<(usize, f64)> = Vec::new();
    for frame in 0..720usize {
        let t0 = Instant::now();
        game.tick();
        let ms = t0.elapsed().as_secs_f64() * 1e3;
        tick_ms.push(ms);
        if ms >= 5.0 {
            spikes.push((frame, ms));
        }
    }
    stats_line("Game::tick(720f, 36 cells)", &tick_ms);
    eprintln!(
        "T131_PROF Game::tick spikes >= 5ms (count={}): {:?}",
        spikes.len(),
        &spikes[..spikes.len().min(20)]
    );

    // 2. Profile `resident_schedule::Schedule::tick` across ALL placed actors in Tamriel + interiors!
    let mut nav = NavGraph::default();
    let pathgrids = PathGrids::load(&lo, &schema, &world_idx, &mut nav);
    eprintln!(
        "T131_PROF pathgrids tamriel_subspaces={} tamriel_heuristic_scale={:.4}",
        pathgrids.subspaces_in(Space::World(tamriel)).len(),
        pathgrids.heuristic_scale(Space::World(tamriel)),
    );
    let raw_grids = PathGrid::from_load_order(&lo);
    let mut sched = crate::resident_schedule::Schedule::default();
    let all_actors: Vec<crate::resident_schedule::Resident> = placed
        .iter()
        .filter(|(&id, p)| id != FormId::PLAYER_REF && matches!(&p.sig, b"ACHR" | b"ACRE"))
        .map(|(&id, _)| {
            let drawn = game.cell_of(id).is_some_and(|c| loaded_cells.contains(&c));
            crate::resident_schedule::Resident {
                actor: id,
                speed: 140.0,
                drawn,
                held: false,
            }
        })
        .collect();
    eprintln!("T131_PROF residents count={}", all_actors.len());
    let mut sched_ms = Vec::with_capacity(180);
    let mut sched_spikes: Vec<(usize, f64)> = Vec::new();
    for frame in 0..180usize {
        // Trigger an hour rollover at frame 120 to measure hour-boundary spike!
        if frame == 120 {
            let _ = game.world.advance_hours(1.0);
        }
        let t0 = Instant::now();
        let _ = sched.tick(&mut game, Some(&pathgrids), &nav, all_actors.iter().copied(), 1.0 / 60.0, None);
        let ms = t0.elapsed().as_secs_f64() * 1e3;
        sched_ms.push(ms);
        if ms >= 5.0 {
            sched_spikes.push((frame, ms));
        }
    }
    stats_line("resident_schedule::tick(180f + hr rollover)", &sched_ms);
    eprintln!(
        "T131_PROF resident_schedule spikes >= 5ms (count={}): {:?}",
        sched_spikes.len(),
        &sched_spikes[..sched_spikes.len().min(20)]
    );

    // 3. Profile `oblivion_lod::Distant::update` cell-crossing decode cost (12 cells/frame, synchronous VFS + NIF parse)!
    let persistent_by_grid: HashMap<(i32, i32), Vec<u32>> = ws
        .persistent_cell
        .and_then(|cid| world_idx.cells.get(&cid))
        .map(|cell| {
            let mut m: HashMap<(i32, i32), Vec<u32>> = HashMap::new();
            for &id in &cell.refs {
                if let Some(p) = world_idx.placement(&lo, &schema, id) {
                    let g = fnv_world::cell_of(p.position[0], p.position[1]);
                    m.entry(g).or_default().push(id);
                }
            }
            m
        })
        .unwrap_or_default();

    let mut full_9x9: HashSet<(i32, i32)> = HashSet::new();
    for dx in -4..=4 {
        for dy in -4..=4 {
            full_9x9.insert((centre.0 + dx, centre.1 + dy));
        }
    }
    let far_cells: Vec<(i32, i32)> = (-31..=31)
        .flat_map(|dx| (-31..=31).map(move |dy| (centre.0 + dx, centre.1 + dy)))
        .filter(|&(x, y)| {
            let dist = ((x - centre.0).abs().max((y - centre.1).abs())) as f32 * 4096.0;
            dist < 125_000.0 && !full_9x9.contains(&(x, y))
        })
        .collect();
    // Simulate crossing from (5,19) -> (6,19): cells whose `distant_band` changed!
    let prev_c = (5i32, 19i32);
    let mut band_changed: Vec<(i32, i32)> = far_cells
        .iter()
        .copied()
        .filter(|&g| {
            let d0 = (g.0 - prev_c.0).abs().max((g.1 - prev_c.1).abs());
            let d1 = (g.0 - centre.0).abs().max((g.1 - centre.1).abs());
            crate::landscape::distant_band(d0) != crate::landscape::distant_band(d1)
        })
        .collect();
    band_changed.sort_by_key(|&g| {
        let dx = g.0 - centre.0;
        let dy = g.1 - centre.1;
        dx * dx + dy * dy
    });
    eprintln!(
        "T131_PROF oblivion_lod far_cells={} band_changed_on_1_cell_cross={}",
        far_cells.len(),
        band_changed.len()
    );
    let t_vwd = Instant::now();
    let mut vwd_refs_scanned = 0usize;
    let mut vwd_models_matched = 0usize;
    let mut vwd_unique_paths = HashSet::new();
    let mut vwd_nif_bytes = 0usize;
    for &g in band_changed.iter().take(12) {
        let cell_dist = (g.0 - centre.0).abs().max((g.1 - centre.1).abs());
        let active = ws.grid.get(&g).and_then(|cid| world_idx.cells.get(cid));
        let refs = active
            .into_iter()
            .flat_map(|cell| cell.refs.iter())
            .chain(persistent_by_grid.get(&g).into_iter().flatten());
        for &id in refs {
            vwd_refs_scanned += 1;
            let Some((_, rec)) = fnv_world::fields::winner(&lo, id) else { continue };
            if rec.header.sig != *b"REFR" { continue; }
            let is_vwd = rec.header.flags & fnv_world::placed::ref_flags::VISIBLE_WHEN_DISTANT != 0;
            if !is_vwd && cell_dist > crate::landscape::DISTANT_STATIC_RADIUS { continue; }
            let Some(p) = world_idx.placement(&lo, &schema, id) else { continue };
            if p.imposter || !p.draws_base_model() { continue; }
            let Some(base) = p.base.and_then(|bid| fnv_world::placed::base_object(&lo, &schema, bid)) else { continue };
            let Some(raw_model) = base.model_path() else { continue };
            let Some(path) = crate::landscape::distant_model(
                raw_model,
                is_vwd,
                &base.sig == b"STAT" && !base.is_speedtree(),
                cell_dist,
                base.bound_radius().unwrap_or(0.0),
                p.scale,
                |p| vfs.exists(p),
            ) else { continue };
            vwd_models_matched += 1;
            if vwd_unique_paths.insert(path.clone()) {
                if let Some(Ok(bytes)) = vfs.read(&path) {
                    vwd_nif_bytes += bytes.len();
                }
            }
        }
    }
    eprintln!(
        "T131_PROF oblivion_lod 12-cell uncached decode+vfs_read: {:.2} ms (refs_scanned={}, models_matched={}, unique_nifs={}, nif_bytes={})",
        t_vwd.elapsed().as_secs_f64() * 1e3,
        vwd_refs_scanned,
        vwd_models_matched,
        vwd_unique_paths.len(),
        vwd_nif_bytes
    );
    // Measure budgeted + base/vfs-cached planning (1.5 ms budget matching oblivion_lod::VWD_BUDGET_MS).
    let t_vwd_b = Instant::now();
    let mut b_cache: HashMap<u32, Option<fnv_world::placed::BaseObject>> = HashMap::new();
    let mut v_cache: HashMap<String, bool> = HashMap::new();
    let mut b_cells = 0usize;
    let mut b_refs = 0usize;
    for &g in band_changed.iter().take(12) {
        if b_cells > 0 && t_vwd_b.elapsed().as_secs_f64() * 1e3 >= 1.5 {
            break;
        }
        let cell_dist = (g.0 - centre.0).abs().max((g.1 - centre.1).abs());
        let active = ws.grid.get(&g).and_then(|cid| world_idx.cells.get(cid));
        let refs = active
            .into_iter()
            .flat_map(|cell| cell.refs.iter())
            .chain(persistent_by_grid.get(&g).into_iter().flatten());
        for &id in refs {
            b_refs += 1;
            let Some((_, rec)) = fnv_world::fields::winner(&lo, id) else { continue };
            if rec.header.sig != *b"REFR" { continue; }
            let is_vwd = rec.header.flags & fnv_world::placed::ref_flags::VISIBLE_WHEN_DISTANT != 0;
            if !is_vwd && cell_dist > crate::landscape::DISTANT_STATIC_RADIUS { continue; }
            let Some(p) = world_idx.placement(&lo, &schema, id) else { continue };
            if p.imposter || !p.draws_base_model() { continue; }
            let Some(bid) = p.base else { continue };
            let base_opt = b_cache.entry(bid).or_insert_with(|| fnv_world::placed::base_object(&lo, &schema, bid));
            let Some(base) = base_opt.as_ref() else { continue };
            let Some(raw_model) = base.model_path() else { continue };
            let _ = crate::landscape::distant_model(
                raw_model,
                is_vwd,
                &base.sig == b"STAT" && !base.is_speedtree(),
                cell_dist,
                base.bound_radius().unwrap_or(0.0),
                p.scale,
                |path| *v_cache.entry(path.to_string()).or_insert_with(|| vfs.exists(path)),
            );
        }
        b_cells += 1;
    }
    eprintln!(
        "T131_PROF oblivion_lod budgeted+cached frame: {:.2} ms (cells_planned={}/{}, refs_scanned={})",
        t_vwd_b.elapsed().as_secs_f64() * 1e3,
        b_cells,
        band_changed.len().min(12),
        b_refs
    );

    // 4. Profile `oblivion_ai` `ActorDoorFrame` + `step_scripted_ai` on loaded actors in 36 cells around (6,19)!
    let mut ai_state = OblivionAiSystemState::default();
    ai_state.pathgrids.replace_all(raw_grids);
    ai_state.player_cell_id = centre_cell;
    ai_state.player_space = Some(Space::World(tamriel));
    ai_state.player_pos = [26796.0, 80343.0, 1454.0];
    ai_state.player_in_exterior = true;
    ai_state.loaded_exterior_cells.insert(tamriel);
    for &c in &loaded_cells {
        ai_state.loaded_exterior_cells.insert(c.0);
    }
    let mut phys = make_phys();
    phys.space = nvf_play::phys::cells::Space::Exterior;
    phys.worldspace = tamriel;
    let loaded_actors: Vec<FormId> = placed
        .iter()
        .filter(|(&id, p)| {
            id != FormId::PLAYER_REF
                && matches!(&p.sig, b"ACHR" | b"ACRE")
                && game.cell_of(id).is_some_and(|c| loaded_cells.contains(&c))
        })
        .map(|(&id, _)| id)
        .collect();
    for &id in &loaded_actors {
        let p = placed.get(id).unwrap();
        ai_state.npcs.insert(
            id,
            OblivionNpcAiState {
                form_id: id,
                cell_id: p.cell.map_or(centre_cell, |c| c.0),
                space: Some(Space::World(tamriel)),
                pos: p.pos,
                ..Default::default()
            },
        );
    }
    eprintln!("T131_PROF oblivion_ai loaded actors in 36 cells around (6,19): {}", loaded_actors.len());
    let mut ai_ms = Vec::with_capacity(120);
    for _ in 0..120 {
        let t0 = Instant::now();
        let portal_index = ai_state.ensure_portal_index(&game, 1);
        let cached_doors = ai_state.ensure_local_door_candidates(&game, &phys, 1).to_vec();
        let floor_cache = ai_state.take_portal_floor_cache(Space::World(tamriel), &phys);
        let mut doors = ActorDoorFrame::new_with_caches(
            &game,
            &mut phys,
            Space::World(tamriel),
            portal_index,
            &cached_doors,
            floor_cache,
        );
        let swinging = doors.swinging_doors().to_vec();
        let mut doors_map = std::collections::BTreeMap::new();
        let mut portals_map = std::collections::BTreeMap::new();
        for npc in ai_state.npcs.values_mut() {
            if npc.is_dead || npc.unconscious_timer > 0.0 { continue; }
            let closed = doors.closed_local_doors(npc.form_id, &npc.refused_doors);
            if !closed.is_empty() {
                doors_map.insert(npc.form_id, closed);
            }
            if npc.package_target_cell.is_some_and(|t| t != npc.cell_id) {
                let portals = doors.load_doors(npc.form_id, npc.cell_id);
                doors.select_package_portal(npc, &portals);
                if !portals.is_empty() {
                    portals_map.insert(npc.form_id, portals);
                }
            }
        }
        ai_state.restore_portal_floor_cache(doors.into_portal_floor_cache());
        crate::ai::step_scripted_ai_with_world_nav(
            &mut ai_state,
            1.0 / 60.0,
            |_| (false, false),
            OblivionNavMode::Hybrid,
            Space::World(tamriel),
            Some(&pathgrids),
            Some(&mut phys),
            None,
            |id| doors_map.get(&id).map_or(&[][..], Vec::as_slice),
            |_| swinging.as_slice(),
            |id| portals_map.get(&id).map_or(&[][..], Vec::as_slice),
        );
        ai_ms.push(t0.elapsed().as_secs_f64() * 1e3);
    }
    stats_line("oblivion_ai(120f, 36 cells)", &ai_ms);
}

#[test]
fn t131_portal_chain_prunes_dead_end_houses_and_locked_goal_thrash() {
    use fnv_nav::{graph::{DoorEdge, DoorLock}, NavGraph, PathParams, Place, Space};
    let tamriel = Space::World(0x3C);
    let mid_locked = Space::Interior(0x5000);
    let goal_room = Space::Interior(0x5001);
    let mut grid = PathGrids::default();
    let mut nav = NavGraph::default();
    let edge = |door: u32, to_door: u32, at: [f32; 3], arr: [f32; 3]| DoorEdge {
        door,
        to_door,
        arrival: arr,
        arrival_heading: 0.0,
        to: 0,
        door_at: Some(at),
    };
    // 200 unlocked 1-door dead-end houses attached to Tamriel between origin (0,0) and
    // the 2-hop locked goal (Tamriel --[locked]--> mid_locked --[unlocked]--> goal_room).
    // Each house requires a 40u interior walk to return to the same doorway, so every
    // continuation is strictly dominated by staying in Tamriel.
    for i in 0..200u32 {
        let house = Space::Interior(0x6000 + i);
        let x = 200.0 + (i as f32) * 20.0;
        let d_in = 0x7000 + i * 2;
        let d_out = d_in + 1;
        grid.connect(
            Place { space: tamriel, pos: [x, 0.0, 0.0] },
            Place { space: house, pos: [10.0, 0.0, 0.0] },
            edge(d_in, d_out, [x, 0.0, 0.0], [10.0, 0.0, 0.0]),
        );
        grid.connect(
            Place { space: house, pos: [50.0, 0.0, 0.0] },
            Place { space: tamriel, pos: [x, 0.0, 0.0] },
            edge(d_out, d_in, [50.0, 0.0, 0.0], [x, 0.0, 0.0]),
        );
    }
    // Locked entry into `mid_locked` at x=8000, then unlocked entry into `goal_room`.
    let lock_door = 0x8001;
    nav.door_locks.insert(lock_door, DoorLock { level: 1, key: None });
    grid.connect(
        Place { space: tamriel, pos: [8000.0, 0.0, 0.0] },
        Place { space: mid_locked, pos: [0.0, 0.0, 0.0] },
        edge(lock_door, 0x8002, [8000.0, 0.0, 0.0], [0.0, 0.0, 0.0]),
    );
    grid.connect(
        Place { space: mid_locked, pos: [50.0, 0.0, 0.0] },
        Place { space: goal_room, pos: [0.0, 0.0, 0.0] },
        edge(0x8003, 0x8004, [50.0, 0.0, 0.0], [0.0, 0.0, 0.0]),
    );
    let params = PathParams { open_locked: true, opens_doors: true, ..Default::default() };
    let (chain, expanded) = crate::navmesh::find_portal_chain_with_stats(
        &grid,
        &nav,
        Place { space: tamriel, pos: [0.0, 0.0, 0.0] },
        Place { space: goal_room, pos: [100.0, 0.0, 0.0] },
        &params,
    );
    let chain = chain.expect("2-hop locked-then-unlocked portal chain must be found");
    assert_eq!(chain.len(), 2);
    assert_eq!(chain[0].1.door, lock_door);
    assert_eq!(chain[1].1.door, 0x8003);
    assert!(
        expanded < 25,
        "reverse min_locks + reciprocal pruning must avoid expanding all 200 dead-end houses (expanded={expanded})"
    );

    // Cycle-2 H1 differential controls: cheaper legal reciprocal routes MUST ALWAYS be
    // selected regardless of XY distance (<=256u or >256u), vertical Z offset, or whether
    // the intermediate room is a 1-door leaf or has non-leaf continuations!
    for (return_x, return_z, label) in [
        (200.0f32, 0.0f32, "(200, 0) short XY reciprocal shortcut"),
        (200.0f32, 400.0f32, "(200, 400) short XY + Z reciprocal shortcut"),
        (257.0f32, 0.0f32, "(257, 0) >256u reciprocal shortcut"),
    ] {
        let mut g_diff = PathGrids::default();
        let space_a = Space::Interior(0x9100);
        let space_b = Space::Interior(0x9101);
        let space_goal = Space::Interior(0x9102);
        // Door 1: A(0,0,0) -> B(10,0,0)
        g_diff.connect(
            Place { space: space_a, pos: [0.0, 0.0, 0.0] },
            Place { space: space_b, pos: [10.0, 0.0, 0.0] },
            edge(1, 2, [0.0, 0.0, 0.0], [10.0, 0.0, 0.0]),
        );
        // Door 2: B(0,0,0) -> A(return_x, 0, return_z) (total interior walk = 10u << return_x!)
        g_diff.connect(
            Place { space: space_b, pos: [0.0, 0.0, 0.0] },
            Place { space: space_a, pos: [return_x, 0.0, return_z] },
            edge(2, 1, [0.0, 0.0, 0.0], [return_x, 0.0, return_z]),
        );
        // Door 3: A(return_x, 0, return_z) -> Goal(0,0,0)
        g_diff.connect(
            Place { space: space_a, pos: [return_x, 0.0, return_z] },
            Place { space: space_goal, pos: [0.0, 0.0, 0.0] },
            edge(3, 4, [return_x, 0.0, return_z], [0.0, 0.0, 0.0]),
        );
        let (diff_chain, _) = crate::navmesh::find_portal_chain_with_stats(
            &g_diff,
            &NavGraph::default(),
            Place { space: space_a, pos: [0.0, 0.0, 0.0] },
            Place { space: space_goal, pos: [0.0, 0.0, 0.0] },
            &params,
        );
        let doors: Vec<u32> = diff_chain
            .expect(label)
            .into_iter()
            .map(|(_, d)| d.door)
            .collect();
        assert_eq!(doors, vec![1, 2, 3], "{label}: must take cheaper [1, 2, 3] route (cost 10 vs {return_x})");
    }

    // Non-leaf return control: room B has a second exit to side room C (more expensive path
    // to goal, cost 500) AND the cheap reciprocal return to A beside Door 3 (cost 10).
    let mut g_nonleaf = PathGrids::default();
    let nl_a = Space::Interior(0x9300);
    let nl_b = Space::Interior(0x9301);
    let nl_c = Space::Interior(0x9302);
    let nl_goal = Space::Interior(0x9303);
    g_nonleaf.connect(
        Place { space: nl_a, pos: [0.0, 0.0, 0.0] },
        Place { space: nl_b, pos: [10.0, 0.0, 0.0] },
        edge(1, 2, [0.0, 0.0, 0.0], [10.0, 0.0, 0.0]),
    );
    g_nonleaf.connect(
        Place { space: nl_b, pos: [0.0, 0.0, 0.0] },
        Place { space: nl_a, pos: [200.0, 0.0, 0.0] },
        edge(2, 1, [0.0, 0.0, 0.0], [200.0, 0.0, 0.0]),
    );
    g_nonleaf.connect(
        Place { space: nl_b, pos: [500.0, 0.0, 0.0] },
        Place { space: nl_c, pos: [0.0, 0.0, 0.0] },
        edge(5, 6, [500.0, 0.0, 0.0], [0.0, 0.0, 0.0]),
    );
    g_nonleaf.connect(
        Place { space: nl_c, pos: [0.0, 0.0, 0.0] },
        Place { space: nl_goal, pos: [0.0, 0.0, 0.0] },
        edge(7, 8, [0.0, 0.0, 0.0], [0.0, 0.0, 0.0]),
    );
    g_nonleaf.connect(
        Place { space: nl_a, pos: [200.0, 0.0, 0.0] },
        Place { space: nl_goal, pos: [0.0, 0.0, 0.0] },
        edge(3, 4, [200.0, 0.0, 0.0], [0.0, 0.0, 0.0]),
    );
    let (nl_chain, _) = crate::navmesh::find_portal_chain_with_stats(
        &g_nonleaf,
        &NavGraph::default(),
        Place { space: nl_a, pos: [0.0, 0.0, 0.0] },
        Place { space: nl_goal, pos: [0.0, 0.0, 0.0] },
        &params,
    );
    let nl_doors: Vec<u32> = nl_chain
        .expect("non-leaf return route must be found")
        .into_iter()
        .map(|(_, d)| d.door)
        .collect();
    assert_eq!(
        nl_doors,
        vec![1, 2, 3],
        "non-leaf return room B must still take cheaper [1, 2, 3] route over [3] (200) and [1, 5, 7] (490)"
    );

    // Control: multi-door interior detours re-entering a large world hub must be dominated
    // by the exact diameter-bounded witness without re-expanding the hub!
    let mut g_hub = PathGrids::default();
    let hub_goal = Space::Interior(0x9500);
    for i in 0..40u32 {
        let inn = Space::Interior(0x9600 + i);
        let x = 200.0 + i as f32 * 50.0;
        let d1_in = 0x9700 + i * 4;
        let d1_out = d1_in + 1;
        let d2_in = d1_in + 2;
        let d2_out = d1_in + 3;
        g_hub.connect(
            Place { space: tamriel, pos: [x, 0.0, 0.0] },
            Place { space: inn, pos: [10.0, 0.0, 0.0] },
            edge(d1_in, d1_out, [x, 0.0, 0.0], [10.0, 0.0, 0.0]),
        );
        g_hub.connect(
            Place { space: inn, pos: [0.0, 0.0, 0.0] },
            Place { space: tamriel, pos: [x, 0.0, 0.0] },
            edge(d1_out, d1_in, [0.0, 0.0, 0.0], [x, 0.0, 0.0]),
        );
        // Back door 200u walk inside the inn, returning only 20u further east in Tamriel (180u detour!).
        g_hub.connect(
            Place { space: tamriel, pos: [x + 20.0, 0.0, 0.0] },
            Place { space: inn, pos: [190.0, 0.0, 0.0] },
            edge(d2_in, d2_out, [x + 20.0, 0.0, 0.0], [190.0, 0.0, 0.0]),
        );
        g_hub.connect(
            Place { space: inn, pos: [200.0, 0.0, 0.0] },
            Place { space: tamriel, pos: [x + 20.0, 0.0, 0.0] },
            edge(d2_out, d2_in, [200.0, 0.0, 0.0], [x + 20.0, 0.0, 0.0]),
        );
    }
    let mut nav_hub = NavGraph::default();
    nav_hub.door_locks.insert(0x9991, DoorLock { level: 1, key: None });
    g_hub.connect(
        Place { space: tamriel, pos: [10_000.0, 0.0, 0.0] },
        Place { space: hub_goal, pos: [0.0, 0.0, 0.0] },
        edge(0x9991, 0x9992, [10_000.0, 0.0, 0.0], [0.0, 0.0, 0.0]),
    );
    let (hub_chain, hub_expanded) = crate::navmesh::find_portal_chain_with_stats(
        &g_hub,
        &nav_hub,
        Place { space: tamriel, pos: [0.0, 0.0, 0.0] },
        Place { space: hub_goal, pos: [0.0, 0.0, 0.0] },
        &params,
    );
    let hub_chain = hub_chain.expect("hub locked goal must be found");
    assert_eq!(hub_chain.len(), 1);
    assert_eq!(hub_chain[0].1.door, 0x9991);
    assert!(
        hub_expanded <= 83,
        "dominated 2-door inn detours must NOT re-expand Tamriel (1 origin + 80 inn doors + 1 goal = 82 vs 162 unpruned; expanded={hub_expanded})"
    );
}
