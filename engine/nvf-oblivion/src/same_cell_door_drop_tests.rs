//! Seven-control synthetic regressions for generic TES4 same-cell/cross-cell `XTEL`
//! load-door traversal, physics-verified one-way `ALLOW_FALLS` ledge drops, and live
//! `PGRL` linked-pathpoint synchronization.

use fnv_esm::{LoadOrder, Plugin};
use fnv_game::data::GameData;
use fnv_game::game::{Game, GameConfig};
use fnv_game::oblivion_systems::OblivionPackageType;
use fnv_phys::{PhysParams, PhysWorld};
use fnv_sim::{FormId, FormStore, RefTable, SimConfig};
use fnv_world::pathgrid::{PathGrid, PathGridPoint, PathGridRefLink};
use nvf_play::phys::PhysState;

use crate::ai::{
    apply_npc_live_steering, collect_accessible_load_doors, consume_pending_ai_outputs,
    interior_route_with_portals, portal_locked, step_scripted_ai_with_nav_doors_and_portals,
    sync_external_pose, sync_linked_pathpoints, AccessiblePortal, OblivionAiSystemState,
    OblivionNpcAiState,
};
use crate::nav::OblivionNavMode;
use crate::steering::{is_safe_ledge_drop, los_walkable_clear};

fn make_phys() -> PhysState {
    let mut phys = PhysState::default();
    phys.world = nvf_play::phys::deferred::DeferredWorld::new(PhysWorld::new(PhysParams::default()));
    phys
}

fn cstr(s: &str) -> Vec<u8> {
    let mut v = s.as_bytes().to_vec();
    v.push(0);
    v
}

pub(crate) fn sub(sig: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(6 + data.len());
    out.extend_from_slice(sig);
    out.extend_from_slice(&(data.len() as u16).to_le_bytes());
    out.extend_from_slice(data);
    out
}

pub(crate) fn tes4_rec(sig: &[u8; 4], flags: u32, id: u32, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(20 + body.len());
    out.extend_from_slice(sig);
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&id.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out
        .extend_from_slice(body);
    out
}

pub(crate) fn tes4_grup(label: [u8; 4], gtype: u32, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(20 + body.len());
    out.extend_from_slice(b"GRUP");
    out.extend_from_slice(&((20 + body.len()) as u32).to_le_bytes());
    out.extend_from_slice(&label);
    out.extend_from_slice(&gtype.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(body);
    out
}

pub(crate) fn tes4_plugin(name: &str, masters: &[&str], groups: &[(&[u8; 4], Vec<u8>)]) -> Plugin {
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

fn refr_teleport_door(
    id: u32,
    base: u32,
    pos: [f32; 3],
    lock: Option<(u8, u32)>,
    teleport: Option<(u32, [f32; 3])>,
    flags: u32,
) -> Vec<u8> {
    let mut body = sub(b"NAME", &base.to_le_bytes());
    let mut data = [0u8; 24];
    data[0..4].copy_from_slice(&pos[0].to_le_bytes());
    data[4..8].copy_from_slice(&pos[1].to_le_bytes());
    data[8..12].copy_from_slice(&pos[2].to_le_bytes());
    body.extend_from_slice(&sub(b"DATA", &data));
    if let Some((lvl, key)) = lock {
        let mut xloc = [0u8; 20];
        xloc[0] = lvl;
        xloc[4..8].copy_from_slice(&key.to_le_bytes());
        body.extend_from_slice(&sub(b"XLOC", &xloc));
    }
    if let Some((dest, tp_pos)) = teleport {
        let mut xtel = [0u8; 32];
        xtel[0..4].copy_from_slice(&dest.to_le_bytes());
        xtel[4..8].copy_from_slice(&tp_pos[0].to_le_bytes());
        xtel[8..12].copy_from_slice(&tp_pos[1].to_le_bytes());
        xtel[12..16].copy_from_slice(&tp_pos[2].to_le_bytes());
        body.extend_from_slice(&sub(b"XTEL", &xtel));
    }
    tes4_rec(b"REFR", flags, id, &body)
}

fn build_synthetic_tes4_game<'a>(
    plugins: &'a [Plugin],
    schema: &fnv_esm::Schema,
    fn_table: &fnv_script::FunctionTable,
    fn_json: &serde_json::Value,
    cell_id: u32,
) -> (LoadOrder<'a>, FormStore, RefTable, GameData) {
    let lo = LoadOrder::new(plugins).expect("lo");
    let forms = FormStore::build(&lo, schema);
    let refs = RefTable::build(&lo, schema);
    let data = GameData::build(&lo, schema, fn_table.clone(), fn_json, &refs);
    let _ = cell_id;
    (lo, forms, refs, data)
}

fn load_tes4_schemas() -> (fnv_esm::Schema, fnv_script::FunctionTable, serde_json::Value) {
    let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let schema = fnv_esm::Schema::load_dir(manifest.join("../../schemas/oblivion")).expect("schema");
    let fn_path = manifest.join("../../schemas/script/functions.json");
    let fn_json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&fn_path).expect("fn_json")).expect("parse fn_json");
    let fn_table = fnv_script::FunctionTable::load(&fn_path).expect("fn_table");
    (schema, fn_table, fn_json)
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
        form_id: 0x00BB_0001,
        cell,
        points,
        adjacency,
        inter_cell: Vec::new(),
        ref_links: Vec::new(),
    }
}

/// Builds a synthetic 3-zone interior mirroring the structural topology of a holding room,
/// an elevated balcony, and a lower ambush floor (completely generic coordinates & IDs):
/// - Holding room: x in [-2600, -2300], y in [3100, 3400], top floor at z = -594.
/// - Balcony:      x in [-700, -450],   y in [2950, 3300], top floor at z = -640.
/// - Lower floor:  x in [-450, 100],    y in [2950, 3300], top floor at z = -832.
fn make_holding_balcony_floor_phys(with_railing: bool, with_overhang: bool) -> PhysState {
    let mut phys = make_phys();
    assert!(phys.world.add_static_box(1, [-2450.0, 3250.0, -602.0], [160.0, 160.0, 8.0]));
    assert!(phys.world.add_static_box(2, [-575.0, 3125.0, -648.0], [125.0, 175.0, 8.0]));
    assert!(phys.world.add_static_box(3, [-175.0, 3125.0, -840.0], [275.0, 175.0, 8.0]));
    if with_railing {
        // Solid railing along the balcony edge x = -454 blocking horizontal takeoff.
        assert!(phys.world.add_static_box(4, [-454.0, 3125.0, -590.0], [6.0, 175.0, 50.0]));
    }
    if with_overhang {
        // Horizontal overhang blocking the vertical fall shaft above landing (-350, 3100, -832).
        assert!(phys.world.add_static_box(5, [-350.0, 3100.0, -720.0], [60.0, 60.0, 12.0]));
    }
    phys.world.update_queries();
    phys
}

#[test]
fn controls_1_2_3_asymmetric_same_cell_xtel_and_allow_falls_end_to_end() {
    let (schema, fn_table, fn_json) = load_tes4_schemas();

    // Run original IDs/names (Control 1), renamed/translated names (Control 2),
    // and remapped FormIDs (Control 3).
    let cases = [
        (0x0000_0500u32, 0x0000_0600u32, 0x0000_0620u32, 0x0000_0701u32, 0x0000_0702u32, 0x0000_0801u32, "HoldingDoor", "BalconyDoor"),
        (0x0000_0500u32, 0x0000_0600u32, 0x0000_0620u32, 0x0000_0701u32, 0x0000_0702u32, 0x0000_0801u32, "PorteSecrete_FR", "Balcon_JP"),
        (0x0000_0A10u32, 0x0000_0B20u32, 0x0000_0C30u32, 0x0000_0D41u32, 0x0000_0D42u32, 0x0000_0E51u32, "SynthDoorA", "SynthDoorB"),
    ];

    for (cell_id, door_base, npc_base, door_a, door_b, actor_ref, name_a, name_b) in cases {
        let door_group = tes4_rec(b"DOOR", 0, door_base, &sub(b"EDID", &cstr(name_a)));
        let npc_group = tes4_rec(b"NPC_", 0, npc_base, &sub(b"EDID", &cstr(name_b)));

        let holding_floor = [-2472.0f32, 3245.0, -594.0];
        let holding_door_pivot = [-2472.0f32, 3245.0, -453.0]; // +141u above holding floor!
        let balcony_landing = [-507.0f32, 3093.0, -640.0];
        let balcony_edge = [-465.0f32, 3100.0, -640.0];
        let ambush_landing = [-350.0f32, 3100.0, -832.0]; // hd = 115u, dz = -192u
        let goal_pos = [-200.0f32, 3100.0, -832.0];

        // Outgoing Door A: NO own lock (`XLOC = None`), elevated pivot (+141u), teleports to balcony.
        let mut cell_children = refr_teleport_door(
            door_a,
            door_base,
            holding_door_pivot,
            None,
            Some((door_b, balcony_landing)),
            0,
        );
        // Reverse Door B: HARD locked (`XLOC = 100, key = 0`), teleports back to holding room floor!
        cell_children.extend_from_slice(&refr_teleport_door(
            door_b,
            door_base,
            balcony_landing,
            Some((100, 0)),
            Some((door_a, holding_floor)),
            0,
        ));
        let mut abody = sub(b"NAME", &npc_base.to_le_bytes());
        abody.extend_from_slice(&sub(b"DATA", &[0u8; 24]));
        cell_children.extend_from_slice(&tes4_rec(b"ACHR", 0, actor_ref, &abody));

        let mut cell_block = tes4_rec(b"CELL", 0, cell_id, &sub(b"EDID", &cstr("SynthHoldingCell")));
        cell_block.extend_from_slice(&tes4_grup(
            cell_id.to_le_bytes(),
            6,
            &tes4_grup(cell_id.to_le_bytes(), 9, &cell_children),
        ));
        let cell_group = tes4_grup(0i32.to_le_bytes(), 2, &tes4_grup(0i32.to_le_bytes(), 3, &cell_block));
        let p0 = tes4_plugin(
            "SynthBase.esm",
            &[],
            &[(b"DOOR", door_group), (b"NPC_", npc_group), (b"CELL", cell_group)],
        );
        let plugins = [p0];
        let (_lo, forms, refs, data) =
            build_synthetic_tes4_game(&plugins, &schema, &fn_table, &fn_json, cell_id);
        let world = fnv_sim::World::new(&forms, &refs, SimConfig::default());
        let mut game = Game::new(&data, world, GameConfig::default());
        game.new_game();
        game.player_entered(Some(FormId(cell_id)));

        // An absent source lock defers to the partner. Explicit unlocked state is distinct.
        assert!(portal_locked(&game, FormId(actor_ref), FormId(door_a)));
        game.world.lock(FormId(door_a), Some(25)).unwrap();
        game.world.unlock(FormId(door_a)).unwrap();
        assert!(!portal_locked(&game, FormId(actor_ref), FormId(door_a)));
        assert!(portal_locked(&game, FormId(actor_ref), FormId(door_b)));

        let portals = collect_accessible_load_doors(&game, FormId(actor_ref), cell_id, &mut make_holding_balcony_floor_phys(false, false), fnv_nav::Space::Interior(cell_id));
        assert_eq!(portals.len(), 1, "only unlocked outgoing door should be collected");
        assert_eq!(portals[0].door_ref, FormId(door_a));
        assert_eq!(portals[0].dest_cell, cell_id);
        assert!(
            (portals[0].from_pos[2] - holding_floor[2]).abs() < 1.0,
            "from_pos must use reverse XTEL floor landing, not +141u pivot: {:?}",
            portals[0].from_pos
        );

        let mut phys = make_holding_balcony_floor_phys(false, false);
        assert!(
            !los_walkable_clear(&mut phys, balcony_edge, ambush_landing, &[]),
            "ordinary walking LOS must still reject a -192u drop"
        );
        assert!(
            is_safe_ledge_drop(&mut phys, balcony_edge, ambush_landing, 22.0, 128.0, &[]),
            "unobstructed -192u drop with solid landing must pass is_safe_ledge_drop"
        );

        let grid = make_grid(
            cell_id,
            &[
                [-2550.0, 3245.0, -594.0], // 0: holding start
                holding_floor,             // 1: holding door floor
                balcony_landing,           // 2: balcony door landing
                balcony_edge,              // 3: balcony takeoff
                ambush_landing,            // 4: ambush floor landing
                goal_pos,                  // 5: goal marker
            ],
            &[(0, 1), (2, 3), (4, 5)],
        );
        let mut state = OblivionAiSystemState::default();
        state.pathgrids.insert(cell_id, grid);
        let pkg_id = FormId(0x0099_0001);
        state.npcs.insert(
            FormId(actor_ref),
            OblivionNpcAiState {
                form_id: FormId(actor_ref),
                cell_id,
                pos: [-2550.0, 3245.0, -594.0],
                move_speed: 200.0,
                allow_falls: true,
                has_authored_packages: true,
                authoritative_package_id: Some(pkg_id),
                current_package: Some(OblivionPackageType::Travel),
                package_target_cell: Some(cell_id),
                package_target_pos: Some(goal_pos),
                ..Default::default()
            },
        );

        let mut door_transitions = 0usize;
        let mut completions = 0usize;
        for _ in 0..80 {
            step_scripted_ai_with_nav_doors_and_portals(
                &mut state,
                0.1,
                |_| (false, false),
                OblivionNavMode::ClassicPgrd,
                fnv_nav::Space::Interior(cell_id),
                Some(&mut phys),
                None,
                |_| &[],
                |_| &portals,
            );
            let out = consume_pending_ai_outputs(&mut state);
            for (aid, dcell, _dpos) in &out.door_transitions {
                assert_eq!(*aid, FormId(actor_ref));
                assert_eq!(*dcell, cell_id);
                assert_eq!(out.door_transition_refs.get(aid).copied(), Some(FormId(door_a)));
                assert!(crate::ai::confirm_portal_transition(
                    Some(&mut game), Some(&mut phys), Some(fnv_nav::Space::Interior(cell_id)),
                    state.npcs.get_mut(aid).unwrap(), FormId(door_a), *dcell, *_dpos,
                ));
                door_transitions += 1;
            }
            for (aid, pid) in &out.completed_packages {
                assert_eq!(*aid, FormId(actor_ref));
                assert_eq!(*pid, pkg_id);
                completions += 1;
            }
        }
        let final_pos = state.npcs[&FormId(actor_ref)].pos;
        assert_eq!(door_transitions, 1, "must transition through outgoing door exactly once");
        assert_eq!(
            completions, 1,
            "OnPackageDone must fire strictly once (pos={final_pos:?}, wp={:?}, drops={:?}, active_drop={:?}, rejected={})",
            state.npcs[&FormId(actor_ref)].path_waypoints,
            state.npcs[&FormId(actor_ref)].planned_drops,
            state.npcs[&FormId(actor_ref)].active_drop,
            state.npcs[&FormId(actor_ref)].last_step_rejected,
        );
        assert!(
            (final_pos[0] - goal_pos[0]).hypot(final_pos[1] - goal_pos[1]) <= crate::ai::WAYPOINT_ARRIVAL_RADIUS
                && (final_pos[2] - goal_pos[2]).abs() <= 24.0,
            "actor must arrive at lower ambush marker, got {final_pos:?}"
        );
    }
}

#[test]
fn control_4_winning_overrides_lock_clear_allow_falls_railing_and_pgrl() {
    let (schema, fn_table, fn_json) = load_tes4_schemas();
    let cell_id = 0x0000_0500u32;
    let key_base = 0x0000_0605u32;
    let door_base = 0x0000_0610u32;
    let npc_base = 0x0000_0620u32;
    let door_a = 0x0000_0701u32;
    let door_b = 0x0000_0702u32;
    let actor_ref = 0x0000_0801u32;

    let mut cell_children = refr_teleport_door(
        door_a,
        door_base,
        [-2472.0, 3245.0, -453.0],
        Some((75, key_base)),
        Some((door_b, [-507.0, 3093.0, -640.0])),
        0,
    );
    cell_children.extend_from_slice(&refr_teleport_door(
        door_b,
        door_base,
        [-507.0, 3093.0, -640.0],
        None,
        Some((door_a, [-2472.0, 3245.0, -594.0])),
        0,
    ));
    let mut abody = sub(b"NAME", &npc_base.to_le_bytes());
    abody.extend_from_slice(&sub(b"DATA", &[0u8; 24]));
    cell_children.extend_from_slice(&tes4_rec(b"ACHR", 0, actor_ref, &abody));
    let mut cell_block = tes4_rec(b"CELL", 0, cell_id, &sub(b"EDID", &cstr("OverrideCell")));
    cell_block.extend_from_slice(&tes4_grup(
        cell_id.to_le_bytes(),
        6,
        &tes4_grup(cell_id.to_le_bytes(), 9, &cell_children),
    ));
    let cell_group = tes4_grup(0i32.to_le_bytes(), 2, &tes4_grup(0i32.to_le_bytes(), 3, &cell_block));
    let p0 = tes4_plugin(
        "OverrideBase.esm",
        &[],
        &[
            (b"KEYM", tes4_rec(b"KEYM", 0, key_base, &sub(b"EDID", &cstr("DoorKey")))),
            (b"DOOR", tes4_rec(b"DOOR", 0, door_base, &sub(b"EDID", &cstr("DoorBase")))),
            (b"NPC_", tes4_rec(b"NPC_", 0, npc_base, &sub(b"EDID", &cstr("NpcBase")))),
            (b"CELL", cell_group),
        ],
    );
    let plugins = [p0];
    let (_lo, forms, refs, data) =
        build_synthetic_tes4_game(&plugins, &schema, &fn_table, &fn_json, cell_id);
    let world = fnv_sim::World::new(&forms, &refs, SimConfig::default());
    let mut game = Game::new(&data, world, GameConfig::default());
    game.new_game();
    game.player_entered(Some(FormId(cell_id)));

    // 4a: Outgoing door locked -> denied until actor itself carries the matching key.
    assert!(portal_locked(&game, FormId(actor_ref), FormId(door_a)));
    assert!(
        collect_accessible_load_doors(&game, FormId(actor_ref), cell_id, &mut make_holding_balcony_floor_phys(false, false), fnv_nav::Space::Interior(cell_id))
            .iter()
            .all(|p| p.door_ref != FormId(door_a))
    );
    game.world.add_item(FormId(actor_ref), FormId(key_base), 1).expect("add key to actor");
    assert!(!portal_locked(&game, FormId(actor_ref), FormId(door_a)));
    assert!(
        collect_accessible_load_doors(&game, FormId(actor_ref), cell_id, &mut make_holding_balcony_floor_phys(false, false), fnv_nav::Space::Interior(cell_id))
            .iter()
            .any(|p| p.door_ref == FormId(door_a))
    );

    // 4b: Without ALLOW_FALLS, actor crosses onto balcony and STOPS at the ledge (no drop, no completion).
    let balcony_landing = [-507.0f32, 3093.0, -640.0];
    let balcony_edge = [-465.0f32, 3100.0, -640.0];
    let ambush_landing = [-350.0f32, 3100.0, -832.0];
    let grid = make_grid(
        cell_id,
        &[balcony_landing, balcony_edge, ambush_landing],
        &[(0, 1)],
    );
    let mut phys_clear = make_holding_balcony_floor_phys(false, false);
    assert!(
        interior_route_with_portals(
            &grid,
            balcony_landing,
            ambush_landing,
            &mut phys_clear,
            &[],
            &[],
            &[],
            false,
            22.0,
            128.0,
        )
        .is_none(),
        "actor without ALLOW_FALLS must not drop off a ledge"
    );

    // 4c: Solid railing across ledge edge AND overhang in fall shaft MUST reject even WITH ALLOW_FALLS.
    let mut phys_railing = make_holding_balcony_floor_phys(true, false);
    assert!(!is_safe_ledge_drop(&mut phys_railing, balcony_edge, ambush_landing, 22.0, 128.0, &[]));
    assert!(
        interior_route_with_portals(
            &grid,
            balcony_landing,
            ambush_landing,
            &mut phys_railing,
            &[],
            &[],
            &[],
            true,
            22.0,
            128.0,
        )
        .is_none(),
        "railing across ledge must block drop even with ALLOW_FALLS"
    );
    let mut phys_overhang = make_holding_balcony_floor_phys(false, true);
    assert!(!is_safe_ledge_drop(&mut phys_overhang, balcony_edge, ambush_landing, 22.0, 128.0, &[]));

    // 4d: Live PGRL toggling via sync_linked_pathpoints blocks & restores path and invalidates cached routes.
    let wall_ref = FormId(0x0000_0F99);
    let mut flat_phys = make_phys();
    assert!(flat_phys.world.add_static_box(99, [0.0, 0.0, -8.0], [400.0, 400.0, 8.0]));
    flat_phys.world.update_queries();
    let mut pgrl_grid = make_grid(
        cell_id,
        &[[-100.0, 0.0, 0.0], [0.0, 0.0, 0.0], [100.0, 0.0, 0.0]],
        &[(0, 1), (1, 2)],
    );
    pgrl_grid.ref_links.push(PathGridRefLink {
        reference: wall_ref.0,
        points: vec![1],
    });
    let mut state = OblivionAiSystemState::default();
    state.pathgrids.insert(cell_id, pgrl_grid);
    state.npcs.insert(
        FormId(actor_ref),
        OblivionNpcAiState {
            form_id: FormId(actor_ref),
            cell_id,
            pos: [-100.0, 0.0, 0.0],
            path_waypoints: vec![[0.0, 0.0, 0.0], [100.0, 0.0, 0.0]],
            ..Default::default()
        },
    );
    game.oblivion_scripts.linked_pathpoints_enabled.insert(wall_ref, false);
    assert_eq!(sync_linked_pathpoints(&game, &mut state).len(), 1);
    assert!(state.npcs[&FormId(actor_ref)].path_waypoints.is_empty(), "cached route must invalidate");
    assert!(
        interior_route_with_portals(
            &state.pathgrids[&cell_id],
            [-100.0, 0.0, 0.0],
            [100.0, 0.0, 0.0],
            &mut flat_phys,
            &[],
            &[],
            &[],
            false,
            22.0,
            128.0,
        )
        .is_none(),
        "disabled PGRL node must block the route"
    );
    game.oblivion_scripts.linked_pathpoints_enabled.insert(wall_ref, true);
    assert_eq!(sync_linked_pathpoints(&game, &mut state).len(), 1);
    assert!(
        interior_route_with_portals(
            &state.pathgrids[&cell_id],
            [-100.0, 0.0, 0.0],
            [100.0, 0.0, 0.0],
            &mut flat_phys,
            &[],
            &[],
            &[],
            false,
            22.0,
            128.0,
        )
        .is_some(),
        "re-enabled PGRL node must restore the route"
    );
}

#[test]
fn control_5_absent_disabled_or_missing_xtel_produces_no_path() {
    let (schema, fn_table, fn_json) = load_tes4_schemas();
    let cell_id = 0x0000_0500u32;
    let door_base = 0x0000_0610u32;
    let npc_base = 0x0000_0620u32;
    let door_disabled = 0x0000_0701u32;
    let door_no_xtel = 0x0000_0702u32;
    let actor_ref = 0x0000_0801u32;

    let mut cell_children = refr_teleport_door(
        door_disabled,
        door_base,
        [-2472.0, 3245.0, -594.0],
        None,
        Some((door_no_xtel, [-507.0, 3093.0, -640.0])),
        0x0000_0800, // Initially Disabled
    );
    cell_children.extend_from_slice(&refr_teleport_door(
        door_no_xtel,
        door_base,
        [-507.0, 3093.0, -640.0],
        None,
        None,
        0,
    ));
    let mut cell_block = tes4_rec(b"CELL", 0, cell_id, &sub(b"EDID", &cstr("AbsentDoorCell")));
    cell_block.extend_from_slice(&tes4_grup(
        cell_id.to_le_bytes(),
        6,
        &tes4_grup(cell_id.to_le_bytes(), 9, &cell_children),
    ));
    let cell_group = tes4_grup(0i32.to_le_bytes(), 2, &tes4_grup(0i32.to_le_bytes(), 3, &cell_block));
    let p0 = tes4_plugin(
        "AbsentBase.esm",
        &[],
        &[
            (b"DOOR", tes4_rec(b"DOOR", 0, door_base, &sub(b"EDID", &cstr("DoorBase")))),
            (b"NPC_", tes4_rec(b"NPC_", 0, npc_base, &sub(b"EDID", &cstr("NpcBase")))),
            (b"CELL", cell_group),
        ],
    );
    let plugins = [p0];
    let (_lo, forms, refs, data) =
        build_synthetic_tes4_game(&plugins, &schema, &fn_table, &fn_json, cell_id);
    let world = fnv_sim::World::new(&forms, &refs, SimConfig::default());
    let mut game = Game::new(&data, world, GameConfig::default());
    game.new_game();
    game.player_entered(Some(FormId(cell_id)));

    assert!(collect_accessible_load_doors(&game, FormId(actor_ref), cell_id, &mut make_holding_balcony_floor_phys(false, false), fnv_nav::Space::Interior(cell_id)).is_empty());

    let mut phys = make_holding_balcony_floor_phys(false, false);
    let grid = make_grid(
        cell_id,
        &[[-2472.0, 3245.0, -594.0], [-507.0, 3093.0, -640.0]],
        &[],
    );
    let mut state = OblivionAiSystemState::default();
    state.pathgrids.insert(cell_id, grid);
    state.npcs.insert(
        FormId(actor_ref),
        OblivionNpcAiState {
            form_id: FormId(actor_ref),
            cell_id,
            pos: [-2472.0, 3245.0, -594.0],
            has_authored_packages: true,
            authoritative_package_id: Some(FormId(0x0099_0002)),
            current_package: Some(OblivionPackageType::Travel),
            package_target_cell: Some(cell_id),
            package_target_pos: Some([-507.0, 3093.0, -640.0]),
            ..Default::default()
        },
    );
    for _ in 0..10 {
        step_scripted_ai_with_nav_doors_and_portals(
            &mut state,
            0.1,
            |_| (false, false),
            OblivionNavMode::ClassicPgrd,
            fnv_nav::Space::Interior(cell_id),
            Some(&mut phys),
            None,
            |_| &[],
            |_| &[],
        );
        let out = consume_pending_ai_outputs(&mut state);
        assert!(out.door_transitions.is_empty());
        assert!(out.completed_packages.is_empty());
    }
    assert_eq!(state.npcs[&FormId(actor_ref)].pos, [-2472.0, 3245.0, -594.0]);
}

#[test]
fn control_6_unrelated_keep_and_non_allow_falls_isolation() {
    // Generic multi-tier keep: tower room -> hatch door -> parapet -> drop to courtyard.
    let mut phys = make_phys();
    assert!(phys.world.add_static_box(1, [0.0, 0.0, -8.0], [100.0, 100.0, 8.0]));        // room z=0
    assert!(phys.world.add_static_box(2, [1000.0, 0.0, 192.0], [100.0, 100.0, 8.0]));   // parapet z=200
    assert!(phys.world.add_static_box(3, [1200.0, 0.0, 52.0], [120.0, 120.0, 8.0]));    // courtyard z=60
    phys.world.update_queries();

    let grid = make_grid(
        0x7777,
        &[[0.0, 0.0, 0.0], [1000.0, 0.0, 200.0], [1140.0, 0.0, 60.0]],
        &[],
    );
    let hatch = AccessiblePortal {
        pivot_approach: false,
        landing_loaded: true,
        door_ref: FormId(0x00AA_1001),
        from_pos: [0.0, 0.0, 0.0],
        dest_cell: 0x7777,
        to_pos: [1000.0, 0.0, 200.0],
    };
    let route = interior_route_with_portals(
        &grid,
        [0.0, 0.0, 0.0],
        [1140.0, 0.0, 60.0],
        &mut phys,
        &[],
        &[],
        &[hatch],
        true,
        22.0,
        128.0,
    )
    .expect("unrelated keep must route via hatch + drop");
    assert_eq!(route.exit_door, Some(hatch));

    // Ordinary steering for a non-ALLOW_FALLS actor MUST still reject stepping off the parapet.
    let mut grounded = OblivionNpcAiState {
        form_id: FormId(0x00AA_2002),
        cell_id: 0x7777,
        pos: [1120.0, 0.0, 60.0],
        allow_falls: false,
        ..Default::default()
    };
    assert!(
        apply_npc_live_steering(
            OblivionNavMode::ClassicPgrd,
            &mut grounded,
            [1000.0, 0.0, 200.0],
            &mut phys,
            &[],
        ),
        "non-ALLOW_FALLS actor must be rejected from dropping off a parapet"
    );
}

#[test]
fn control_7_cooldown_no_ping_pong_and_external_pose_reset() {
    let mut phys = make_holding_balcony_floor_phys(false, false);
    let cell_id = 0x0000_0500u32;
    let holding = [-2472.0f32, 3245.0, -594.0];
    let balcony = [-507.0f32, 3093.0, -640.0];
    let portal_ab = AccessiblePortal {
        pivot_approach: false,
        landing_loaded: true,
        door_ref: FormId(0x0000_0701),
        from_pos: holding,
        dest_cell: cell_id,
        to_pos: balcony,
    };
    let portal_ba = AccessiblePortal {
        pivot_approach: false,
        landing_loaded: true,
        door_ref: FormId(0x0000_0702),
        from_pos: balcony,
        dest_cell: cell_id,
        to_pos: holding,
    };
    let grid = make_grid(cell_id, &[holding, balcony], &[]);
    let mut state = OblivionAiSystemState::default();
    state.pathgrids.insert(cell_id, grid);
    let actor = FormId(0x0000_0801);
    state.npcs.insert(
        actor,
        OblivionNpcAiState {
            form_id: actor,
            cell_id,
            pos: holding,
            same_cell_door: Some(portal_ab),
            planned_drops: vec![(holding, balcony)],
            active_drop: Some((holding, balcony)),
            has_authored_packages: true,
            authoritative_package_id: Some(FormId(0x0099_0003)),
            current_package: Some(OblivionPackageType::Travel),
            package_target_cell: Some(cell_id),
            package_target_pos: Some(holding),
            ..Default::default()
        },
    );

    // Tick 1 requests traversal without changing either pose.
    step_scripted_ai_with_nav_doors_and_portals(
        &mut state,
        0.1,
        |_| (false, false),
        OblivionNavMode::ClassicPgrd,
        fnv_nav::Space::Interior(cell_id),
        Some(&mut phys),
        None,
        |_| &[],
        |_| std::slice::from_ref(&portal_ab),
    );
    let out1 = consume_pending_ai_outputs(&mut state);
    assert_eq!(out1.door_transitions.len(), 1);
    assert_eq!(state.npcs[&actor].pos, holding, "a queued transition is not a host commit");
    assert!(!crate::ai::confirm_portal_transition(
        None, Some(&mut phys), Some(fnv_nav::Space::Interior(cell_id)), state.npcs.get_mut(&actor).unwrap(),
        portal_ab.door_ref, cell_id, balcony,
    ));
    assert_eq!(state.npcs[&actor].pos, holding);
    crate::ai::reset_portal_route(state.npcs.get_mut(&actor).unwrap());
    assert!(state.npcs[&actor].planned_drops.is_empty());
    assert!(state.npcs[&actor].active_drop.is_none());

    // Immediate next tick right on top of B MUST NOT ping-pong back to A while on cooldown!
    step_scripted_ai_with_nav_doors_and_portals(
        &mut state,
        0.1,
        |_| (false, false),
        OblivionNavMode::ClassicPgrd,
        fnv_nav::Space::Interior(cell_id),
        Some(&mut phys),
        None,
        |_| &[],
        |_| std::slice::from_ref(&portal_ba),
    );
    let out2 = consume_pending_ai_outputs(&mut state);
    assert!(out2.door_transitions.is_empty(), "cooldown must prevent immediate door ping-pong");

    // Cold restore / external pose jump clears transient portal & drop fields cleanly.
    let npc = state.npcs.get_mut(&actor).unwrap();
    npc.same_cell_door = Some(portal_ba);
    npc.planned_drops.push((balcony, holding));
    npc.active_drop = Some((balcony, holding));
    assert!(sync_external_pose(npc, cell_id, [0.0, 0.0, 0.0]));
    assert!(npc.same_cell_door.is_none());
    assert!(npc.planned_drops.is_empty());
    assert!(npc.active_drop.is_none());
}

#[test]
fn linked_nodes_reconcile_once_and_restore_baseline() {
    let mut runtime = nvf_play::script::ScriptState::over_plugins(&[tes4_plugin("Signals.esm", &[], &[])]);
    let g = &mut runtime.rt.as_mut().unwrap().game;
    let mut state = OblivionAiSystemState::default();
    let mut grid = make_grid(22, &[[0.; 3], [10., 0., 0.]], &[(0, 1)]);
    grid.ref_links = vec![
        PathGridRefLink {
            reference: 81,
            points: vec![0],
        },
        PathGridRefLink {
            reference: 82,
            points: vec![0],
        },
    ];
    state.pathgrids.insert(22, grid);
    g.oblivion_scripts.linked_pathpoints_enabled.insert(FormId(81), false);
    assert_eq!(sync_linked_pathpoints(g, &mut state).len(), 1);
    g.oblivion_scripts.linked_pathpoints_enabled.insert(FormId(82), true);
    sync_linked_pathpoints(g, &mut state);
    assert_eq!(sync_linked_pathpoints(g, &mut state).len(), 0);
    g.oblivion_scripts.linked_pathpoints_enabled.remove(&FormId(82));
    sync_linked_pathpoints(g, &mut state);
    g.oblivion_scripts.linked_pathpoints_enabled.clear();
    assert_eq!(sync_linked_pathpoints(g, &mut state).len(), 1);
    assert!(state.pathgrids[&22].points[0].enabled);
}
fn drop_actor(at: [f32; 3]) -> OblivionNpcAiState {
    let edge = ([0., 0., 180.], [140., 0., 0.]);
    OblivionNpcAiState {
        form_id: FormId(191),
        pos: at,
        cell_id: 22,
        allow_falls: true,
        active_drop: Some(edge),
        planned_drops: vec![edge],
        path_waypoints: vec![edge.0, edge.1],
        waypoint_idx: 1,
        ..Default::default()
    }
}
fn drop_scene() -> PhysState {
    let mut p = make_phys();
    assert!(p.world.add_static_box(1, [-50., 0., 172.], [60., 90., 8.]));
    assert!(p.world.add_static_box(2, [140., 0., -8.], [80., 90., 8.]));
    p.world.update_queries();
    p
}
#[test]
fn vanished_landing_cancels_live_drop() {
    for mode in [
        OblivionNavMode::ClassicPgrd,
        OblivionNavMode::Hybrid,
        OblivionNavMode::RuntimeNavMesh,
    ] {
        let mut p = drop_scene();
        p.world.remove_ref(2);
        p.world.update_queries();
        let prev = [140., 0., 126.];
        let mut npc = drop_actor([140., 0., 38.]);
        apply_npc_live_steering(mode, &mut npc, prev, &mut p, &[]);
        assert!(npc.last_step_rejected, "{mode:?}");
        assert_eq!(npc.pos, prev);
    }
}
#[test]
fn descent_cannot_deflect_or_cross_a_new_wall() {
    for mode in [
        OblivionNavMode::ClassicPgrd,
        OblivionNavMode::Hybrid,
        OblivionNavMode::RuntimeNavMesh,
    ] {
        for wall in [false, true] {
            let mut p = drop_scene();
            if wall {
                assert!(p.world.add_static_box(3, [90., 0., 82.], [3., 70., 55.]));
                p.world.update_queries();
            }
            let prev = [50., 0., 150.];
            let mut npc = drop_actor([110., if wall { 0. } else { 30. }, 48.]);
            apply_npc_live_steering(mode, &mut npc, prev, &mut p, &[]);
            assert!(npc.last_step_rejected, "{mode:?} {wall}");
            assert_eq!(npc.pos, prev);
        }
    }
}

const ROOM: u32 = 3100;
const SOURCE: u32 = 3101;
const PARTNER: u32 = 3102;
const MEMBER: u32 = 3103;
const VISITOR: u32 = 3104;
const GUILD: u32 = 3105;
const NPC: u32 = 3106;
const KEY: u32 = 3107;
const PACK: u32 = 3108;
const STAND: [f32; 3] = [40., 0., 0.];
const LAND: [f32; 3] = [340., 0., 0.];

/// Exercise the same remapped Travel package and its winning no-falls
/// override through the tiled fallback as through point-graph navigation.
pub(crate) fn island_travel_policy(patch: bool) -> (FormId, FormId, bool) {
    let script = portal_fixture(None, false, patch);
    let game = &script.rt.as_ref().unwrap().game;
    let travel = game.package_def(&remap(PACK)).unwrap();
    assert_eq!(travel.ty, fnv_game::package::PackageType::Travel);
    (remap(MEMBER), remap(PACK), travel.has(fnv_game::package::flags::ALLOW_FALLS))
}

fn portal_fixture(owner: Option<(u32, u32)>, parent_only: bool, patch: bool) -> nvf_play::script::ScriptState {
    build_portal_fixture(owner,parent_only,patch,false)
}
const OTHER_ROOM:u32=3120;
fn build_portal_fixture(owner:Option<(u32,u32)>,parent_only:bool,patch:bool,cross:bool)->nvf_play::script::ScriptState {
    let pack = |flags: u32| {
        let mut raw = [0u8; 8];
        raw[..4].copy_from_slice(&flags.to_le_bytes());
        raw[4] = fnv_game::package::PackageType::Travel.code();
        tes4_rec(b"PACK", 0, PACK, &sub(b"PKDT", &raw))
    };
    let build = |override_only: bool| {
        let mut refs = vec![];
        let mut outside = vec![];
        for (id, other, pos, exit) in [(SOURCE, PARTNER, STAND, LAND), (PARTNER, SOURCE, LAND, STAND)] {
            if override_only && id == SOURCE {
                continue;
            }
            let door = refr_teleport_door(
                id,
                3110,
                pos,
                (id == if cross { SOURCE } else { PARTNER } && !override_only)
                    .then_some((100, if owner.is_some() { 0 } else { KEY })),
                (!cross || id == SOURCE).then_some((other, exit)),
                0,
            );
            let mut body = door[20..].to_vec();
            if let Some((_, holder)) = owner.filter(|(door, _)| *door == id) {
                body.extend(sub(b"XOWN", &holder.to_le_bytes()));
            }
            if parent_only && id == SOURCE {
                body.extend(sub(b"XAPD", &[1]));
            }
            let target = if cross && id == PARTNER { &mut outside } else { &mut refs };
            target.extend(tes4_rec(b"REFR", 0, id, &body));
        }
        if !override_only {
            for (id, base) in [(MEMBER, NPC), (VISITOR, 3111)] {
                let mut body = sub(b"NAME", &base.to_le_bytes());
                body.extend(sub(b"DATA", &[0; 24]));
                refs.extend(tes4_rec(b"ACHR", 0, id, &body));
            }
        }
        let mut cell = tes4_rec(b"CELL", 0, ROOM, &sub(b"EDID", &cstr("Salle")));
        cell.extend(tes4_grup(
            ROOM.to_le_bytes(),
            6,
            &tes4_grup(ROOM.to_le_bytes(), 9, &refs),
        ));
        if cross {
            cell.extend(tes4_rec(b"CELL",0,OTHER_ROOM,&sub(b"EDID",&cstr("Annexe"))));
            let label=OTHER_ROOM.to_le_bytes();
            cell.extend(tes4_grup(label,6,&tes4_grup(label,9,&outside)));
        }
        let group = tes4_grup([0; 4], 2, &tes4_grup([0; 4], 3, &cell));
        if override_only {
            return tes4_plugin("Replace.esp", &["Arc.esm"], &[(b"CELL", group), (b"PACK", pack(0))]);
        }
        let mut snam = GUILD.to_le_bytes().to_vec();
        snam.extend([1, 0, 0, 0]);
        let mut actors = tes4_rec(
            b"NPC_",
            0,
            NPC,
            &[sub(b"EDID", &cstr("Viator")), sub(b"SNAM", &snam)].concat(),
        );
        actors.extend(tes4_rec(b"NPC_", 0, 3111, &sub(b"EDID", &cstr("Guest"))));
        tes4_plugin(
            "Arc.esm",
            &[],
            &[
                (b"DOOR", tes4_rec(b"DOOR", 0, 3110, &sub(b"EDID", &cstr("Gate")))),
                (b"FACT", tes4_rec(b"FACT", 0, GUILD, &sub(b"EDID", &cstr("Cercle")))),
                (b"KEYM", tes4_rec(b"KEYM", 0, KEY, &sub(b"EDID", &cstr("Token")))),
                (b"NPC_", actors),
                (b"CELL", group),
                (b"PACK", pack(fnv_game::package::flags::ALLOW_FALLS)),
            ],
        )
    };
    let mut plugins = vec![tes4_plugin("Prefix.esm", &[], &[]), build(false)];
    if patch {
        plugins.push(build(true));
    }
    let mut state = nvf_play::script::ScriptState::over_plugins(&plugins);
    let game = &mut state.rt.as_mut().unwrap().game;
    game.new_game();
    game.player_entered(Some(remap(ROOM)));
    state
}
fn remap(id: u32) -> FormId {
    FormId((1 << 24) | id)
}
#[test]
fn effective_lock_uses_ownership_on_either_end_and_live_keys() {
    for place in [SOURCE, PARTNER] {
        for owner in [GUILD, NPC] {
            let mut state = portal_fixture(Some((place, owner)), false, false);
            let g = &mut state.rt.as_mut().unwrap().game;
            let (a, b) = (remap(SOURCE), remap(PARTNER));
            let (member, visitor) = (remap(MEMBER), remap(VISITOR));
            assert_eq!(g.world.lock_source(a), b);
            // Direct owner on either reciprocal end passes unkeyed (100, 0) from both sides.
            assert!(!portal_locked(g, member, a));
            assert!(!portal_locked(g, member, b));
            assert!(portal_locked(g, visitor, a) && portal_locked(g, visitor, b));
            // Runtime OBScript Lock 100 blocks even the owning member from both sides.
            g.oblivion_scripts.script_locked_refs.insert(b);
            assert!(portal_locked(g, member, a) && portal_locked(g, member, b));
            g.oblivion_scripts.script_locked_refs.remove(&b);
            assert!(!portal_locked(g, member, a));
            // A keyed RequiresKey (100, KEY) lock blocks even the owner until they carry KEY.
            g.world.get(b).unwrap().lock.as_mut().unwrap().key = Some(remap(KEY));
            assert!(portal_locked(g, member, a) && portal_locked(g, member, b));
            g.world.add_item(visitor, remap(KEY), 1).unwrap();
            assert!(!portal_locked(g, visitor, a) && !portal_locked(g, visitor, b));
        }
    }
    let mut state = portal_fixture(None, false, false);
    let g = &mut state.rt.as_mut().unwrap().game;
    let (a, b, actor) = (remap(SOURCE), remap(PARTNER), remap(MEMBER));
    // Inherited CELL ownership alone must NEVER bypass a locked door.
    g.forms.cell_owners.insert(remap(ROOM), remap(GUILD));
    assert!(portal_locked(g, actor, a) && portal_locked(g, actor, b));
    g.world.unlock(b).unwrap();
    assert!(!portal_locked(g, actor, a));
    g.world.lock(b, Some(100)).unwrap();
    assert!(portal_locked(g, actor, a));
    g.world.lock(a, Some(20)).unwrap();
    g.world.unlock(a).unwrap();
    assert_eq!(g.world.lock_source(a), a);
    assert!(!portal_locked(g, actor, a) && portal_locked(g, actor, b));
}
#[test]
fn host_requires_live_approach_landing_and_a_changed_return_goal() {
    let mut state = portal_fixture(Some((PARTNER, GUILD)), false, false);
    let rt = state.rt.as_mut().unwrap();
    let mut sim = nvf_play::sim::SimState {
        forms: rt.game.world.forms,
        refs: rt.game.world.placed,
        world: fnv_sim::World::new(rt.game.world.forms, rt.game.world.placed, Default::default()),
    };
    let mut phys = make_phys();
    let cell = remap(ROOM).0;
    let actor = remap(MEMBER);
    let mut npc = OblivionNpcAiState {
        form_id: actor,
        cell_id: cell,
        package_target_pos: Some(LAND),
        ..Default::default()
    };
    let space = fnv_nav::Space::Interior(cell);
    let cross =
        |game: &mut Game<'_>, phys: &mut PhysState, npc: &mut OblivionNpcAiState, id: u32, at: [f32; 3]| {
            crate::ai::confirm_portal_transition(Some(game), Some(phys), Some(space), npc, remap(id), cell, at)
        };
    nvf_play::script::with_world(rt, &mut sim, |rt| {
        let g = &mut rt.game;
        assert!(!cross(g, &mut phys, &mut npc, SOURCE, LAND));
        assert!(phys.world.add_static_box(1, [20., 0., -8.], [120., 100., 8.]));
        phys.world.update_queries();
        assert!(!cross(g, &mut phys, &mut npc, SOURCE, LAND));
        assert!(phys.world.add_static_box(2, [340., 0., -8.], [90., 90., 8.]));
        assert!(phys.world.add_static_box(3, [31., 0., 64.], [1., 100., 64.]));
        phys.world.update_queries();
        assert!(!cross(g, &mut phys, &mut npc, SOURCE, LAND));
        let portals = collect_accessible_load_doors(g, actor, cell, &mut phys, space);
        let mut ai = OblivionAiSystemState::default();
        let mut approaching = npc.clone();
        approaching.same_cell_door = Some(portals[0]);
        approaching.has_authored_packages = true;
        approaching.authoritative_package_id = Some(remap(PACK));
        approaching.current_package = Some(OblivionPackageType::Travel);
        ai.npcs.insert(actor, approaching);
        step_scripted_ai_with_nav_doors_and_portals(
            &mut ai, 0.1, |_| (false, false), OblivionNavMode::ClassicPgrd, space,
            Some(&mut phys), None, |_| &[], |_| &portals,
        );
        assert!(consume_pending_ai_outputs(&mut ai).door_transitions.is_empty());
        assert_eq!(ai.npcs[&actor].pos, [0.; 3]);
        phys.world.remove_ref(3);
        phys.world.update_queries();
        g.world.set_enabled(remap(PARTNER), false).unwrap();
        assert!(!cross(g, &mut phys, &mut npc, SOURCE, LAND));
        assert_eq!(npc.pos, [0.; 3]);
        g.world.set_enabled(remap(PARTNER), true).unwrap();
        g.world.set_deleted(remap(PARTNER), true).unwrap();
        assert!(!cross(g, &mut phys, &mut npc, SOURCE, LAND));
        g.world.set_deleted(remap(PARTNER), false).unwrap();
        g.extra.entry(remap(SOURCE)).or_default().destroyed = true;
        assert!(!cross(g, &mut phys, &mut npc, SOURCE, LAND));
        g.extra.entry(remap(SOURCE)).or_default().destroyed = false;
        assert!(!crate::ai::confirm_portal_transition(Some(g), Some(&mut phys), None, &mut npc, remap(SOURCE), cell, LAND));
        assert_eq!(npc.pos, [0.; 3]);
        assert_eq!(g.cell_of(actor),Some(FormId(cell)));
        assert!(g.present(actor) && !g.is_dead(actor));
        assert!(!portal_locked(g,actor,remap(SOURCE)));
        let portals=collect_accessible_load_doors(g,actor,cell,&mut phys,space);
        assert_eq!(portals.len(),2,"{portals:?}, loaded={:?}",g.loaded_cells);
        assert!((portals[0].to_pos[2]-LAND[2]).abs()<0.01);
        assert!(cross(g, &mut phys, &mut npc, SOURCE, LAND));
        assert_eq!(g.world.peek(actor).unwrap().pos, portals[0].to_pos);
        npc.same_cell_door_cooldown = 0.;
        for _ in 0..4 {
            assert!(!cross(g, &mut phys, &mut npc, PARTNER, STAND));
        }
        npc.package_target_pos = Some(STAND);
        assert!(cross(g, &mut phys, &mut npc, PARTNER, STAND));
    });
    assert_eq!(sim.world.peek(actor).unwrap().pos, npc.pos);
    assert!((npc.pos[2]-STAND[2]).abs()<0.01);
    let mut parent = portal_fixture(Some((PARTNER, GUILD)), true, false);
    let g = &mut parent.rt.as_mut().unwrap().game;
    assert!(g.parent_activate_only(remap(SOURCE)));
    assert!(!cross(g, &mut phys, &mut npc, SOURCE, LAND));
}
#[test]
fn decoded_package_and_linked_nodes_survive_vm_and_cold_restore() {
    let mut original = portal_fixture(None, false, false);
    let g = &mut original.rt.as_mut().unwrap().game;
    let flag = fnv_game::package::flags::ALLOW_FALLS;
    assert!(g.package_def(&remap(PACK)).unwrap().has(flag));
    let patched = portal_fixture(None, false, true);
    let winner = &patched.rt.as_ref().unwrap().game;
    assert!(!winner.package_def(&remap(PACK)).unwrap().has(flag));
    assert!(!portal_locked(winner, remap(VISITOR), remap(SOURCE)));
    assert!(portal_locked(g, remap(VISITOR), remap(SOURCE)));
    let save = fnv_game::snapshot_serde::snapshot_to_vec(&g.snapshot()).unwrap();
    let mut state = OblivionAiSystemState::default();
    let mut grid = make_grid(44, &[[0.; 3], [20., 0., 0.]], &[(0, 1)]);
    grid.ref_links.push(PathGridRefLink {
        reference: remap(SOURCE).0,
        points: vec![0],
    });
    state.pathgrids.insert(44, grid);
    state.pathgrids.insert(45, make_grid(45, &[[0.; 3]], &[]));
    let ctx = fnv_game::game::RunCtx {
        self_ref: Some(remap(SOURCE)),
        ..Default::default()
    };
    g.run_source("DisableLinkedPathPoints", ctx).unwrap();
    let expected = std::collections::BTreeSet::from([fnv_nav::Space::Interior(44)]);
    assert_eq!(sync_linked_pathpoints(g, &mut state), expected);
    assert!(sync_linked_pathpoints(g, &mut state).is_empty());
    assert!(!state.pathgrids[&44].points[0].enabled);
    let snap = fnv_game::snapshot_serde::snapshot_from_slice(&save).unwrap();
    let restored = Game::restore(
        g.data,
        fnv_sim::World::restore(g.world.forms, g.world.placed, &snap.sim).unwrap(),
        Default::default(),
        &snap,
    )
    .unwrap();
    assert_eq!(sync_linked_pathpoints(&restored, &mut state), expected);
    assert!(state.pathgrids[&44].points[0].enabled);
    assert!(sync_linked_pathpoints(&restored, &mut state).is_empty());
}

#[test]
fn decoded_falls_permission_bounds_large_ticks_to_successive_route_legs() {
    for patch in [false, true] {
        let state = portal_fixture(None, false, patch);
        let game = &state.rt.as_ref().unwrap().game;
        let enabled = game
            .package_def(&remap(PACK))
            .unwrap()
            .has(fnv_game::package::flags::ALLOW_FALLS);
        for mode in [
            OblivionNavMode::ClassicPgrd,
            OblivionNavMode::Hybrid,
            OblivionNavMode::RuntimeNavMesh,
        ] {
            let mut phys = drop_scene();
            let mut ai = OblivionAiSystemState::default();
            let start = [-40., 0., 180.];
            let edge = [0., 0., 180.];
            let land = [140., 0., 0.];
            let goal = [200., 0., 0.];
            let mut npc = drop_actor(start);
            let id = npc.form_id;
            npc.active_drop = None;
            npc.allow_falls = enabled;
            npc.current_package = Some(OblivionPackageType::Travel);
            npc.authoritative_package_id = Some(remap(PACK));
            npc.has_authored_packages = true;
            npc.package_target_pos = Some(goal);
            npc.package_target_cell = Some(22);
            npc.move_speed = 300.;
            npc.path_waypoints = vec![start, edge, land, goal];
            npc.waypoint_idx = 1;
            ai.npcs.insert(id, npc);
            let mut tick = |state: &mut OblivionAiSystemState| {
                step_scripted_ai_with_nav_doors_and_portals(
                    state,
                    2.,
                    |_| (false, false),
                    mode,
                    fnv_nav::Space::Interior(22),
                    Some(&mut phys),
                    None,
                    |_| &[],
                    |_| &[],
                );
                state.npcs[&id].pos
            };
            if enabled {
                assert_eq!(tick(&mut ai), edge, "{mode:?}");
                assert_eq!(tick(&mut ai), [140., 0., 180.], "{mode:?}");
                assert_eq!(tick(&mut ai), land, "{mode:?}");
                assert!(ai.npcs[&id].verified_vertical_pose);
                assert_eq!(tick(&mut ai), goal, "{mode:?}");
            } else {
                assert_eq!(tick(&mut ai), start);
                assert!(ai.npcs[&id].path_waypoints.is_empty());
            }
        }
    }
}
#[test]
fn new_obstacle_in_actual_shaft_blocks_descent_every_mode() {
    for mode in [
        OblivionNavMode::ClassicPgrd,
        OblivionNavMode::Hybrid,
        OblivionNavMode::RuntimeNavMesh,
    ] {
        let mut p = drop_scene();
        let mut actor = drop_actor([140., 0., 135.]);
        apply_npc_live_steering(mode, &mut actor, [140., 0., 180.], &mut p, &[]);
        assert!(!actor.last_step_rejected);
        assert!(p.world.add_static_box(7, [140., 0., 76.], [30., 40., 4.]));
        p.world.update_queries();
        actor.pos = [140., 0., 34.];
        apply_npc_live_steering(mode, &mut actor, [140., 0., 135.], &mut p, &[]);
        assert!(actor.last_step_rejected && actor.path_waypoints.is_empty());
        assert_eq!(actor.pos, [140., 0., 135.]);
    }
}

#[test]
fn one_way_unloaded_interior_rechecks_live_eligibility() {
    for parent in [true, false] {
        let mut state = build_portal_fixture(Some((SOURCE, GUILD)), parent, false, true);
        let rt = state.rt.as_mut().unwrap();
        let mut sim = nvf_play::sim::SimState {
            forms: rt.game.world.forms,
            refs: rt.game.world.placed,
            world: fnv_sim::World::new(rt.game.world.forms, rt.game.world.placed, Default::default()),
        };
        nvf_play::script::with_world(rt, &mut sim, |rt| {
            let g = &mut rt.game;
            let cell = remap(ROOM).0;
            let dest = remap(OTHER_ROOM).0;
            let actor = remap(MEMBER);
            let space = fnv_nav::Space::Interior(cell);
            let mut p = make_phys();
            assert!(p.world.add_static_box(1, [20., 0., -8.], [120., 100., 8.]));
            assert!(p.world.add_static_box(remap(SOURCE).0, [40., 0., 64.], [2., 60., 64.]));
            p.world.update_queries();
            let mut npc = OblivionNpcAiState {
                form_id: actor,
                cell_id: cell,
                ..Default::default()
            };
            let cross = |g: &mut Game<'_>, p: &mut PhysState, n: &mut OblivionNpcAiState| {
                crate::ai::confirm_portal_transition(Some(g), Some(p), Some(space), n, remap(SOURCE), dest, LAND)
            };
            assert!(collect_accessible_load_doors(g, remap(VISITOR), cell, &mut p, space).is_empty());
            let edges = collect_accessible_load_doors(g, actor, cell, &mut p, space);
            if parent {
                assert!(edges.is_empty());
                assert!(!cross(g, &mut p, &mut npc));
                return;
            }
            assert_eq!(edges.len(), 1);
            assert_eq!(edges[0].to_pos, LAND);
            g.world.set_enabled(remap(PARTNER), false).unwrap();
            assert!(!cross(g, &mut p, &mut npc));
            g.world.set_enabled(remap(PARTNER), true).unwrap();
            for id in [SOURCE, PARTNER] {
                g.oblivion_world.gates.closed_gates.insert(remap(id));
                assert!(collect_accessible_load_doors(g, actor, cell, &mut p, space).is_empty());
                assert!(!cross(g, &mut p, &mut npc));
                g.oblivion_world.gates.closed_gates.remove(&remap(id));
            }
            assert_eq!(npc.cell_id, cell);
            assert!(cross(g, &mut p, &mut npc));
            assert_eq!((npc.cell_id, npc.pos), (dest, LAND));
        });
    }
}

#[test]
fn offset_pathpoints_survive_grounding_and_takeoff_lip() {
    let mut p = drop_scene();
    assert!(p.world.add_static_box(7, [32., 0., 183.], [3., 50., 3.]));
    p.world.update_queries();
    let pts = [[0., 0., 183.4], [140., 0., 8.]];
    let route = interior_route_with_portals(
        &make_grid(22, &pts, &[]),
        pts[0],
        pts[1],
        &mut p,
        &[],
        &[],
        &[],
        true,
        22.,
        128.,
    )
    .unwrap();
    let (a, b) = route.drops[0];
    assert!((a[2] - 180.).abs() < 0.01 && b[2].abs() < 0.01);
    assert_eq!(route.waypoints, [a, b]);
    let mut n = drop_actor([-12., 0., 180.]);
    n.active_drop = None;
    n.planned_drops = route.drops;
    n.path_waypoints = route.waypoints;
    n.waypoint_idx = 0;
    let mut state = OblivionAiSystemState::default();
    let id = n.form_id;
    state.npcs.insert(id, n);
    step_balcony(&mut state, &mut p, 1.);
    assert!(state.npcs[&id].verified_vertical_pose);
    state.npcs.get_mut(&id).unwrap().pos[2] += 0.2;
    step_balcony(&mut state, &mut p, 1.);
    assert_eq!(state.npcs[&id].pos, a);
    for _ in 0..2 {
        step_balcony(&mut state, &mut p, 1.);
    }
    assert_eq!(state.npcs[&id].pos, b);
}
fn step_balcony(state: &mut OblivionAiSystemState, p: &mut PhysState, dt: f32) {
    for n in state.npcs.values_mut() {
        n.current_package = Some(OblivionPackageType::Travel);
        n.authoritative_package_id = Some(remap(PACK));
        n.has_authored_packages = true;
        n.package_target_pos = Some([200., 0., 0.]);
        n.package_target_cell = Some(22);
        n.move_speed = 300.;
    }
    step_scripted_ai_with_nav_doors_and_portals(
        state,
        dt,
        |_| (false, false),
        OblivionNavMode::Hybrid,
        fnv_nav::Space::Interior(22),
        Some(p),
        None,
        |_| &[],
        |_| &[],
    );
}
#[test]
fn trailing_drop_does_not_displace_leader() {
    let mut p = drop_scene();
    let mut state = OblivionAiSystemState::default();
    for (id, x) in [(191, 12.), (192, 0.)] {
        let mut n = drop_actor([x, 0., 180.]);
        n.form_id = FormId(id);
        state.npcs.insert(n.form_id, n);
    }
    for dt in [0.02,1.,1.] {
        step_balcony(&mut state, &mut p, dt);
        if dt < 1. {
            assert_eq!(state.npcs[&FormId(192)].pos,[6.,0.,180.]);
        }
        for n in state.npcs.values() {
            assert!(!n.last_step_rejected);
            assert_eq!(n.pos[1], 0.);
        }
    }
    for n in state.npcs.values() {
        assert_eq!(n.pos, [140., 0., 0.]);
    }
}
#[test]
fn linked_changes_invalidate_only_the_affected_space_once() {
    use fnv_nav::Space;
    let mut runtime = portal_fixture(None, false, false);
    let game = &mut runtime.rt.as_mut().unwrap().game;
    let mut state = OblivionAiSystemState::default();
    let mut cache = crate::navmesh::OblivionRuntimeNavCache::default();
    let mut phys = make_phys();
    assert!(phys.world.add_static_box(1, [0., 0., -8.], [300., 300., 8.]));
    phys.world.update_queries();
    let affected = remap(ROOM).0;
    let untouched = affected + 100;
    let waypoints = vec![[0.; 3], [90., 0., 0.]];
    for cell in [affected, untouched] {
        let mut grid = make_grid(cell, &waypoints, &[(0, 1)]);
        if cell == affected {
            for reference in [SOURCE, PARTNER] {
                grid.ref_links.push(PathGridRefLink {
                    reference: remap(reference).0,
                    points: vec![0, 1],
                });
            }
            grid.points[1].enabled = false;
        }
        state.pathgrids.insert(cell, grid);
        state.npcs.insert(
            FormId(cell + 20),
            OblivionNpcAiState {
                cell_id: cell,
                form_id: FormId(cell + 20),
                path_waypoints: waypoints.clone(),
                ..Default::default()
            },
        );
        assert!(cache
            .ensure_baked(Space::Interior(cell), waypoints[0], waypoints[1], &mut phys, &[])
            .is_some());
    }
    game.oblivion_scripts
        .linked_pathpoints_enabled
        .insert(remap(SOURCE), false);
    game.oblivion_scripts
        .linked_pathpoints_enabled
        .insert(remap(PARTNER), true);
    let changes = sync_linked_pathpoints(game, &mut state);
    assert_eq!(changes, std::collections::BTreeSet::from([Space::Interior(affected)]));
    for space in changes {
        assert!(cache.invalidate_space(space));
    }
    assert!(cache.get(Space::Interior(untouched)).is_some());
    assert!(cache.get(Space::Interior(affected)).is_none());
    assert!(state.npcs[&FormId(affected + 20)].path_waypoints.is_empty());
    assert_eq!(state.npcs[&FormId(untouched + 20)].path_waypoints, waypoints);
    state.pathgrids.get_mut(&affected).unwrap().ref_links.reverse();
    assert!(sync_linked_pathpoints(game, &mut state).is_empty());
    game.oblivion_scripts.linked_pathpoints_enabled.clear();
    assert_eq!(sync_linked_pathpoints(game, &mut state).len(), 1);
    let grid = &state.pathgrids[&affected];
    assert!(grid.points[0].enabled && !grid.points[1].enabled);
    assert!(sync_linked_pathpoints(game, &mut state).is_empty());
}

#[test]
fn closed_gate_blocks_planning_and_live_cross_cell_commit() {
    use fnv_game::oblivion_gates::{is_oblivion_gate_door_in, DOOR_FNAM_OBLIVION_GATE};
    let other = ROOM + 16;
    let world_id = ROOM + 17;
    let base = ROOM + 18;
    let mut world = tes4_rec(b"WRLD", 0, world_id, &sub(b"EDID", &cstr("Delta")));
    let mut cells = Vec::new();
    let end = [4140., 0., 0.];
    for (id, cell, peer, at, to, x) in [
        (SOURCE, ROOM, PARTNER, STAND, end, 0i32),
        (PARTNER, other, SOURCE, end, STAND, 1),
    ] {
        let mut grid = [0; 8];
        grid[..4].copy_from_slice(&x.to_le_bytes());
        let body = [sub(b"DATA", &[0]), sub(b"XCLC", &grid)].concat();
        cells.extend(tes4_rec(b"CELL", 0, cell, &body));
        let mut children = refr_teleport_door(id, base, at, None, Some((peer, to)), 0);
        if cell == ROOM {
            children.extend(tes4_rec(
                b"ACHR",
                0,
                MEMBER,
                &[sub(b"NAME", &NPC.to_le_bytes()), sub(b"DATA", &[0; 24])].concat(),
            ));
        }
        cells.extend(tes4_grup(
            cell.to_le_bytes(),
            6,
            &tes4_grup(cell.to_le_bytes(), 9, &children),
        ));
    }
    world.extend(tes4_grup(world_id.to_le_bytes(), 1, &cells));
    let plugin = tes4_plugin(
        "Delta.esm",
        &[],
        &[
            (b"NPC_", tes4_rec(b"NPC_", 0, NPC, &sub(b"EDID", &cstr("Walker")))),
            (
                b"DOOR",
                tes4_rec(b"DOOR", 0, base, &sub(b"FNAM", &[DOOR_FNAM_OBLIVION_GATE])),
            ),
            (b"WRLD", world),
        ],
    );

    let mut phys = make_phys();
    for (id, x) in [(1, 20.), (2, end[0])] {
        assert!(phys.world.add_static_box(id, [x, 0., -8.], [100., 100., 8.]));
    }
    phys.world.update_queries();
    let actor = FormId(MEMBER);
    let space = fnv_nav::Space::World(world_id);
    for close in [None, Some(SOURCE), Some(PARTNER)] {
        let mut script = nvf_play::script::ScriptState::over_plugins(std::slice::from_ref(&plugin));
        let rt = script.rt.as_mut().unwrap();
        let mut sim = nvf_play::sim::SimState {
            forms: rt.game.world.forms,
            refs: rt.game.world.placed,
            world: fnv_sim::World::new(rt.game.world.forms, rt.game.world.placed, Default::default()),
        };
        let mut npc = OblivionNpcAiState {
            form_id: actor,
            cell_id: ROOM,
            ..Default::default()
        };
        nvf_play::script::with_world(rt, &mut sim, |rt| {
            let game = &mut rt.game;
            game.new_game();
            game.set_loaded([FormId(ROOM), FormId(other)].into());
            assert!(is_oblivion_gate_door_in(game.data, FormId(base)));
            let before = game.world.get(actor).unwrap().pos;
            let plan = collect_accessible_load_doors(game, actor, ROOM, &mut phys, space);
            assert_eq!(plan.len(), 1);
            let edge = plan[0];
            assert_eq!(edge.dest_cell, other);
            if let Some(id) = close {
                let gate = FormId(id);
                let ctx = fnv_game::functions::Ctx {
                    unit: "Close".into(),
                    opcode: fnv_script::oblivion::OP_CLOSE_OBLIVION_GATE,
                    on: Some(gate),
                    self_ref: Some(gate),
                    action_ref: None,
                    quest: None,
                    inst: None,
                    in_condition: false,
                };
                game.call_function(&ctx, &[]);
                assert!(game.activation_refused(gate));
                assert_eq!(game.world.is_enabled(gate), Ok(true));
                assert!(
                    collect_accessible_load_doors(game, actor, ROOM, &mut phys, space).is_empty(),
                    "closed endpoint {gate}"
                );
            }
            let crossed = crate::ai::confirm_portal_transition(
                Some(game),
                Some(&mut phys),
                Some(space),
                &mut npc,
                edge.door_ref,
                edge.dest_cell,
                edge.to_pos,
            );
            assert_eq!(crossed, close.is_none());
            let expected = if crossed { (other, edge.to_pos) } else { (ROOM, before) };
            assert_eq!((npc.cell_id, npc.pos), expected);
            assert_eq!(
                (game.cell_of(actor), game.world.peek(actor).unwrap().pos),
                (Some(FormId(expected.0)), expected.1)
            );
        });
    }
}

mod exterior {
    use super::*;
    use crate::ai::{confirm_portal_transition, select_package_portal, sync_loaded_actor_profile};
    use fnv_nav::Space;
    const W: u32 = 5000;
    const V: u32 = 5001;
    const GRID: u32 = 5002;
    const GRID2: u32 = 5003;
    const A: u32 = 5004;
    const B: u32 = 5005;
    const C: u32 = 5006;
    const LIST: u32 = 5007;
    const BASE: u32 = 5008;
    const FAR: u32 = 5010;
    const NEAR: u32 = 5020;
    const EXIT: u32 = 5030;

    fn fixture(shift: bool, locked: bool, alternate: bool) -> nvf_play::script::ScriptState {
        fixture_with_return(shift, locked, alternate, 40.)
    }

    fn fixture_with_return(shift: bool, locked: bool, alternate: bool, return_x: f32) -> nvf_play::script::ScriptState {
        let name = if shift { "Passage" } else { "Gateway" };
        let cell = |id: u32, grid: bool, children: Vec<u8>| {
            let mut body = sub(b"EDID", &cstr(&format!("{name}{id}")));
            if grid {
                body.extend(sub(b"XCLC", &[1, 0, 0, 0, 0, 0, 0, 0]));
            }
            let mut data = tes4_rec(b"CELL", if id == A || id == B { 0x400 } else { 0 }, id, &body);
            data.extend(tes4_grup(
                id.to_le_bytes(),
                6,
                &tes4_grup(id.to_le_bytes(), 9, &children),
            ));
            data
        };
        let world = |w: u32, persist: u32, grid: u32, doors: Vec<u8>, actor: Vec<u8>| {
            let mut data = tes4_rec(b"WRLD", 0, w, &sub(b"EDID", &cstr(&format!("{name}{w}"))));
            let mut group = cell(persist, false, doors);
            group.extend(tes4_grup([0; 4], 4, &tes4_grup([0; 4], 5, &cell(grid, true, actor))));
            data.extend(tes4_grup(w.to_le_bytes(), 1, &group));
            data
        };
        let door = |id: u32, peer: u32, x: f32, y: f32, lock: bool| {
            refr_teleport_door(
                id,
                BASE,
                [x, 0., 312.],
                lock.then_some((100, KEY)),
                Some((peer, [y, 0., 0.])),
                0x400,
            )
        };
        let mut left = door(NEAR, NEAR + 1, 40., 0., false);
        let mut right = door(NEAR + 1, NEAR, 0., 40., false);
        if alternate {
            left.extend(door(FAR, FAR + 1, 150., 0., false));
            right.extend(door(FAR + 1, FAR, 0., 150., false));
        }
        right.extend(door(EXIT, EXIT + 1, 40., 0., false));
        let actor = tes4_rec(
            b"ACRE",
            0,
            MEMBER,
            &[sub(b"NAME", &LIST.to_le_bytes()), sub(b"DATA", &[0; 24])].concat(),
        );
        let mut worlds = world(W, A, GRID, left, actor);
        worlds.extend(world(V, B, GRID2, right, vec![]));
        let mut aidt = [0; 12];
        aidt[..4].copy_from_slice(&[43, 51, 62, 73]);
        let mut snam = GUILD.to_le_bytes().to_vec();
        snam.extend([2, 0, 0, 0]);
        let mut lvlo = vec![1, 0, 0, 0];
        lvlo.extend(NPC.to_le_bytes());
        lvlo.extend([1, 0, 0, 0]);
        let mut interior = cell(
            C,
            false,
            [
                door(EXIT + 1, EXIT, 0., return_x, false),
                door(5100, 5101, 40., 0., false),
                door(5110, 5999, 50., 0., false),
            ]
            .concat(),
        );
        for i in 1..=3 {
            let prev = 5100 + 2 * (i - 1);
            let mut children = door(prev + 1, prev, 0., 40., false);
            if i < 3 {
                children.extend(door(prev + 2, prev + 3, 40., 0., false));
            }
            interior.extend(cell(5200 + i, false, children));
        }
        let mut pkdt = [0; 8];
        pkdt[4] = fnv_game::package::PackageType::Travel.code();
        // Minimal ScriptName / Begin OnPackageDone / End block.
        let mut code = vec![0x1d, 0, 0, 0, 0x10, 0, 6, 0];
        code.extend(fnv_game::game::event::ON_PACKAGE_DONE.to_le_bytes());
        code.extend([0, 0, 0, 0, 0x11, 0, 0, 0]);
        let mut header = [0; 20];
        header[8..12].copy_from_slice(&(code.len() as u32).to_le_bytes());
        let mut plugins = vec![];
        if shift {
            plugins.push(tes4_plugin("First.esm", &[], &[]));
        }
        plugins.push(tes4_plugin(
            "Span.esm",
            &[],
            &[
                (b"PACK", tes4_rec(b"PACK", 0, PACK, &sub(b"PKDT", &pkdt))),
                (
                    b"SCPT",
                    tes4_rec(b"SCPT", 0, 5300, &[sub(b"SCHR", &header), sub(b"SCDA", &code)].concat()),
                ),
                (
                    b"CREA",
                    tes4_rec(
                        b"CREA",
                        0,
                        NPC,
                        &[
                            sub(b"EDID", &cstr(name)),
                            sub(b"SCRI", &5300u32.to_le_bytes()),
                            sub(b"AIDT", &aidt),
                            sub(b"SNAM", &snam),
                        ]
                        .concat(),
                    ),
                ),
                (
                    b"LVLC",
                    tes4_rec(
                        b"LVLC",
                        0,
                        LIST,
                        &[sub(b"LVLD", &[0]), sub(b"LVLF", &[0]), sub(b"LVLO", &lvlo)].concat(),
                    ),
                ),
                (b"DOOR", tes4_rec(b"DOOR", 0, BASE, &sub(b"EDID", &cstr(name)))),
                (b"WRLD", worlds),
                (b"CELL", tes4_grup([0; 4], 2, &tes4_grup([0; 4], 3, &interior))),
            ],
        ));
        if locked {
            plugins.push(tes4_plugin(
                "Barrier.esp",
                &["Span.esm"],
                &[(b"WRLD", world(W, A, GRID, door(NEAR, NEAR + 1, 40., 0., true), vec![]))],
            ));
        }
        let mut state = nvf_play::script::ScriptState::over_plugins(&plugins);
        let g = &mut state.rt.as_mut().unwrap().game;
        g.new_game();
        g.player_entered(Some(if shift { remap(GRID) } else { FormId(GRID) }));
        state
    }
    fn floor() -> PhysState {
        let mut p = make_phys();
        assert!(p.world.add_static_box(1, [60., 0., -8.], [200., 100., 8.]));
        p.world.update_queries();
        p
    }
    #[test]
    fn leveled_profile() {
        for shift in [false, true] {
            let mut state = fixture(shift, false, false);
            let g = &state.rt.as_mut().unwrap().game;
            let id = |x| if shift { remap(x) } else { FormId(x) };
            let mut n = OblivionNpcAiState {
                form_id: id(MEMBER),
                ..Default::default()
            };
            sync_loaded_actor_profile(g, &mut n, id(LIST), false);
            assert!(n.is_creature);
            assert_eq!(n.factions, vec![(id(GUILD), 2)]);
            assert_eq!((n.aggression, n.confidence), (43, 51));
        }
    }
    #[test]
    fn persistent_endpoints_and_winning_lock() {
        for shift in [false, true] {
            for locked in [false, true] {
                for alt in [true, false] {
                    let mut state = fixture(shift, locked, alt);
                    let g = &mut state.rt.as_mut().unwrap().game;
                    let id = |x| if shift { remap(x) } else { FormId(x) };
                    let actor = id(MEMBER);
                    let cell = id(GRID).0;
                    let space = Space::World(id(W).0);
                    assert_eq!(g.world.placed.world_persistent.get(&id(W)), Some(&id(A)));
                    let mut p = floor();
                    let edges = collect_accessible_load_doors(g, actor, cell, &mut p, space);
                    let mut n = OblivionNpcAiState {
                        form_id: actor,
                        cell_id: cell,
                        package_target_pos: Some([0.; 3]),
                        ..Default::default()
                    };
                    for target in [B, GRID2, C, 5202, 5203, 9999] {
                        n.package_target_cell = Some(id(target).0);
                        select_package_portal(g, &mut n, &edges);
                        let expected = if matches!(target, 5203 | 9999) || locked && !alt {
                            None
                        } else if locked {
                            Some(id(FAR))
                        } else {
                            Some(id(NEAR))
                        };
                        assert_eq!(n.cross_cell_door_ref, expected, "{target} {locked} {alt}");
                        if let Some(pos) = n.cross_cell_door_pos {
                            assert!(pos[2].abs() < 0.01);
                        }
                    }
                    g.world.set_enabled(id(EXIT), false).unwrap();
                    n.package_target_cell = Some(id(C).0);
                    select_package_portal(g, &mut n, &edges);
                    assert!(n.cross_cell_dest.is_none());
                }
            }
        }
    }
    #[test]
    fn t78_script_move_then_portal_round_trip() {
        use crate::ai::{cell_space, portal_pose_tests::cold, sync_external_pose_in_space};
        for shift in [false, true] {
            let mut script = fixture_with_return(shift, false, false, 4140.);
            let g = &mut script.rt.as_mut().unwrap().game;
            let id = |x| if shift { remap(x) } else { FormId(x) };
            let actor = id(MEMBER);
            let outside = id(GRID2);
            let room = id(C);
            let world = Space::World(id(V).0);
            let inside = Space::Interior(room.0);
            let mut n = OblivionNpcAiState {
                form_id: actor,
                cell_id: id(GRID).0,
                space: Some(Space::World(id(W).0)),
                ..Default::default()
            };
            let mut phys = floor();
            let entry = [4140., 0., 0.];
            assert!(phys
                .world
                .add_static_box(2, [4140., 0., -8.], [140., 120., 8.]));
            phys.world.update_queries();
            g.set_loaded([outside].into());
            g.set_actor_place(FormId::PLAYER_REF, Some(outside), entry, 0.)
                .unwrap();
            fnv_game::runner::call_value(g, &format!("0x{:08X}.MoveTo player", actor.0)).unwrap();
            let r = g.world.peek(actor).unwrap();
            assert_eq!((r.cell, r.pos), (Some(outside), entry));
            assert!(sync_external_pose_in_space(
                &mut n,
                Some(cell_space(g, outside.0)),
                outside.0,
                r.pos
            ));
            assert_eq!(n.space, Some(world));
            let names: &[&str] = if shift {
                &["First.esm", "Span.esm"]
            } else {
                &["Span.esm"]
            };
            for (from, door, to, space, landing) in [
                (world, EXIT, room, inside, [0.; 3]),
                (inside, EXIT + 1, outside, world, entry),
            ] {
                g.set_loaded([FormId(n.cell_id)].into());
                let portal = collect_accessible_load_doors(g, actor, n.cell_id, &mut phys, from)
                    .into_iter()
                    .find(|d| d.door_ref == id(door))
                    .unwrap();
                assert_eq!(portal.dest_cell, to.0);
                assert!(confirm_portal_transition(
                    Some(g),
                    Some(&mut phys),
                    Some(from),
                    &mut n,
                    id(door),
                    to.0,
                    portal.to_pos
                ));
                assert_eq!((n.cell_id, n.space, n.pos), (to.0, Some(space), landing));
                n = cold(g, names, n);
                assert_eq!((n.cell_id, n.space, n.pos), (to.0, Some(space), landing));
                assert_eq!(
                    crate::pilot::route_pose(g, actor),
                    Some((Some(to), landing))
                );
            }
        }
    }

    #[test]
    fn two_crossings_with_cold_reload_complete_once() {
        let mut state = fixture(false, false, true);
        let g = &mut state.rt.as_mut().unwrap().game;
        let mut p = floor();
        let actor = FormId(MEMBER);
        let mut n = OblivionNpcAiState {
            form_id: actor,
            cell_id: GRID,
            package_target_cell: Some(C),
            package_target_pos: Some([0.; 3]),
            has_authored_packages: true,
            authoritative_package_id: Some(FormId(PACK)),
            current_package: Some(OblivionPackageType::Travel),
            ..Default::default()
        };
        let cross = |g: &mut Game<'_>, p: &mut PhysState, n: &mut OblivionNpcAiState, space, door| {
            let edges = collect_accessible_load_doors(g, actor, n.cell_id, p, space);
            select_package_portal(g, n, &edges);
            assert_eq!(n.cross_cell_door_ref, Some(FormId(door)));
            let mut ai = OblivionAiSystemState::default();
            ai.npcs.insert(actor, n.clone());
            step_scripted_ai_with_nav_doors_and_portals(
                &mut ai,
                0.1,
                |_| (false, false),
                OblivionNavMode::Hybrid,
                space,
                Some(p),
                None,
                |_| &[],
                |_| &edges,
            );
            let out = consume_pending_ai_outputs(&mut ai);
            assert!(out.completed_packages.is_empty());
            assert_eq!(out.door_transitions.len(), 1);
            let (_, cell, pos) = out.door_transitions[0];
            *n = ai.npcs.remove(&actor).unwrap();
            assert!(confirm_portal_transition(
                Some(g),
                Some(p),
                Some(space),
                n,
                FormId(door),
                cell,
                pos
            ));
            assert!(n.path_waypoints.is_empty());
        };
        g.extra.entry(actor).or_default().current_package = Some(FormId(PACK));
        cross(g, &mut p, &mut n, Space::World(W), NEAR);
        let snap = fnv_game::snapshot_serde::snapshot_from_slice(
            &fnv_game::snapshot_serde::snapshot_to_vec(&g.snapshot()).unwrap(),
        )
        .unwrap();
        let mut restored = Game::restore(
            g.data,
            fnv_sim::World::restore(g.world.forms, g.world.placed, &snap.sim).unwrap(),
            GameConfig {
                package_interval: Some(1.),
                ..Default::default()
            },
            &snap,
        )
        .unwrap();
        assert_eq!(restored.cell_of(actor), Some(FormId(B)));
        n.portal_history = None;
        restored.set_loaded([FormId(GRID2)].into());
        cross(&mut restored, &mut p, &mut n, Space::World(V), EXIT);
        assert_eq!(n.cell_id, C);
        let mut ai = OblivionAiSystemState::default();
        ai.npcs.insert(actor, n);
        let mut done = 0;
        for _ in 0..3 {
            step_scripted_ai_with_nav_doors_and_portals(
                &mut ai,
                0.1,
                |_| (false, false),
                OblivionNavMode::Hybrid,
                Space::Interior(C),
                Some(&mut p),
                None,
                |_| &[],
                |_| &[],
            );
            for (id, pkg) in consume_pending_ai_outputs(&mut ai).completed_packages {
                crate::ai::finish_tes4_package(&mut restored, id, pkg);
                done += 1;
            }
        }
        assert_eq!(done, 1);
        assert!(restored.extra[&actor].package_goal_met);
        assert_eq!(
            restored
                .events
                .iter()
                .filter(|e| matches!(e.kind,fnv_game::trace::EventKind::BlockRun{on:Some(id),..} if id==actor))
                .count(),
            1
        );
    }
    #[test]
    fn broken_destination_and_fallout_profile_isolation() {
        let mut state = fixture(false, false, false);
        let g = &mut state.rt.as_mut().unwrap().game;
        g.set_loaded([FormId(C)].into());
        let edges = collect_accessible_load_doors(g, FormId(MEMBER), C, &mut floor(), Space::Interior(C));
        assert!(edges.iter().any(|p| p.door_ref == FormId(EXIT + 1)));
        assert!(!edges.iter().any(|p| p.door_ref == FormId(5110)));
        let mut state = nvf_play::script::ScriptState::over_plugins(&[]);
        let game = &mut state.rt.as_mut().unwrap().game;
        assert!(!game.is_oblivion());
        let mut n = OblivionNpcAiState {
            is_creature: true,
            form_id: FormId(MEMBER),
            cell_id: C,
            package_target_cell: Some(B),
            ..Default::default()
        };
        sync_loaded_actor_profile(game, &mut n, FormId(LIST), true);
        select_package_portal(game, &mut n, &edges);
        assert!(n.is_creature && !n.authored_defaults_loaded && n.cross_cell_dest.is_none());
    }
}

#[test]
fn t73_combat_drop_respects_winning_permission_and_solids() {
    for (patch, wall) in [(false, false), (true, false), (false, true)] {
        let state = portal_fixture(None, false, patch);
        let game = &state.rt.as_ref().unwrap().game;
        let allow = game
            .package_def(&remap(PACK))
            .unwrap()
            .has(fnv_game::package::flags::ALLOW_FALLS);
        let mut p = drop_scene();
        if wall {
            assert!(p.world.add_static_box(3, [44., 0., 160.], [5., 100., 160.]));
            p.world.update_queries();
        }
        let actor = remap(MEMBER);
        let target = remap(VISITOR);
        let cell = remap(ROOM).0;
        let start = [0., 0., 180.];
        let goal = [200., 0., 0.];
        let gr = make_grid(cell, &[start, [140., 0., 0.], goal], &[(1, 2)]);
        let pos = crate::ai::b192_tests::pursue(
            &mut p,
            &Default::default(),
            &gr,
            actor,
            target,
            start,
            goal,
            allow,
            None,
        );
        if patch || wall {
            assert_eq!(pos, start);
        } else {
            assert!(pos[2].abs() < 1., "{pos:?}");
        }
    }
}

#[test]
fn t79_hybrid_exterior_support_and_barriers() {
    use crate::ai::{
        apply_authoritative_game_sync, apply_npc_live_steering_with_doors, map_package_type,
        step_along_waypoints,
    };
    use fnv_game::package::PackageType;
    #[derive(Clone, Copy, PartialEq)]
    enum Scene {
        Slope,
        Wall,
        Door,
        Cliff,
        Void,
        Rock,
        Shaft,
    }
    use Scene::*;
    for (prefix, name, kind) in [
        (false, "Courier", PackageType::Travel),
        (true, "Voyageur", PackageType::Wander),
    ] {
        let package = |ty: PackageType| {
            let mut raw = [0; 8];
            raw[4] = ty.code();
            tes4_rec(b"PACK", 0, PACK, &sub(b"PKDT", &raw))
        };
        let mut plugins = vec![];
        if prefix {
            plugins.push(tes4_plugin("Prefix.esm", &[], &[]));
        }
        let id = |local| if prefix { remap(local) } else { FormId(local) };
        plugins.push(tes4_plugin(
            "Walk.esm",
            &[],
            &[
                (
                    b"NPC_",
                    tes4_rec(b"NPC_", 0, NPC, &sub(b"FULL", &cstr(name))),
                ),
                (b"PACK", package(PackageType::Eat)),
            ],
        ));
        plugins.push(tes4_plugin(
            "Change.esp",
            &["Walk.esm"],
            &[(b"PACK", package(kind))],
        ));
        let sc = nvf_play::script::ScriptState::over_plugins(&plugins);
        let g = &sc.rt.as_ref().unwrap().game;
        let ty = g.package_def(&id(PACK)).unwrap().ty;
        assert_eq!(ty, kind);
        for scene in [Slope, Wall, Door, Cliff, Void, Rock, Shaft] {
            let mut phys = make_phys();
            let door = id(SOURCE).0;
            if scene == Slope {
                let ramp = [
                    [-200., -300., -40.],
                    [400., -300., 80.],
                    [400., 300., 80.],
                    [-200., 300., -40.],
                ];
                assert!(phys
                    .world
                    .add_static_trimesh(id(551).0, &ramp, &[[0, 1, 2], [0, 2, 3]]));
            } else {
                let half = if scene == Cliff { 130. } else { 500. };
                assert!(phys
                    .world
                    .add_static_box(id(552).0, [-100., 0., -8.], [half, 400., 8.]));
            }
            if matches!(scene, Wall | Door) {
                assert!(phys
                    .world
                    .add_static_box(door, [85., 0., 100.], [8., 500., 100.]));
            }
            if scene == Rock {
                assert!(phys
                    .world
                    .add_static_box(id(553).0, [88., 0., 90.], [12., 28., 90.]));
            }
            if scene == Shaft {
                // Off-axis lip leaves the center ray clear but catches the body.
                assert!(phys
                    .world
                    .add_static_box(id(554).0, [20., 0., 74.], [6., 60., 8.]));
            }
            phys.world.update_queries();
            let mut npc = OblivionNpcAiState {
                form_id: id(NPC),
                pos: [
                    0.,
                    0.,
                    match scene {
                        Slope | Shaft => 120.,
                        Void => 500.,
                        _ => 0.,
                    },
                ],
                ..Default::default()
            };
            let goal = [250., 0., if scene == Slope { 50. } else { 0. }];
            apply_authoritative_game_sync(
                &mut npc,
                Some(id(PACK)),
                map_package_type(ty),
                None,
                None,
                Some(goal),
                None,
            );
            npc.path_waypoints = vec![goal];
            let doors = [door];
            for _ in 0..100 {
                let prev = npc.pos;
                if npc.path_waypoints.is_empty() || npc.waypoint_idx >= npc.path_waypoints.len() {
                    break;
                }
                step_along_waypoints(
                    &mut npc.pos,
                    &npc.path_waypoints,
                    &mut npc.waypoint_idx,
                    120.,
                    0.05,
                    48.,
                );
                apply_npc_live_steering_with_doors(
                    OblivionNavMode::Hybrid,
                    &mut npc,
                    prev,
                    0.05,
                    &mut phys,
                    &[],
                    if scene == Door { &doors } else { &[] },
                    &[],
                    0.,
                    None,
                    fnv_nav::Space::World(id(550).0),
                    &[],
                );
                assert!((npc.pos[0] - prev[0]).hypot(npc.pos[1] - prev[1]) <= 6.01);
            }
            let pos = npc.pos;
            match scene {
                Slope => assert!(
                    pos[0] > 200. && (pos[2] - 0.2 * pos[0]).abs() < 1.,
                    "{pos:?}"
                ),
                Rock => assert!(pos[0] > 200., "{pos:?}"),
                Shaft => assert_eq!(pos, [0., 0., 120.]),
                Void => assert_eq!(pos, [0., 0., 500.]),
                Cliff => assert!(pos[0] <= 31. && pos[2].abs() < 1., "{pos:?}"),
                _ => assert!(pos[0] < 70., "{pos:?}"),
            }
        }
    }
}

#[test]
fn t83_carryable_light_follows_winning_model() {
    let light = |model: &str, flags: u32| {
        let mut data = vec![0; 32];
        data[4..8].copy_from_slice(&400_u32.to_le_bytes());
        data[8..11].copy_from_slice(&[99, 80, 61]);
        data[12..16].copy_from_slice(&flags.to_le_bytes());
        tes4_rec(
            b"LIGH",
            0,
            551,
            &[
                sub(b"FULL", &cstr("Lumiere")),
                sub(b"MODL", &cstr(model)),
                sub(b"DATA", &data),
            ]
            .concat(),
        )
    };
    let (schema, _, _) = load_tes4_schemas();
    for carry in [true, false] {
        let plugins = [
            tes4_plugin("Prefix.esm", &[], &[]),
            tes4_plugin("Lantern.esm", &[], &[(b"LIGH", light("old.nif", 2))]),
            tes4_plugin(
                "Override.esp",
                &["Lantern.esm"],
                &[(b"LIGH", light("new.nif", if carry { 2 } else { 0 }))],
            ),
        ];
        let lo = LoadOrder::new(&plugins).unwrap();
        let held = crate::torch::resolve(&lo, &schema, remap(551));
        assert_eq!(held.is_some(), carry);
        if let Some(l) = held {
            assert_eq!(l.path, "new.nif");
            assert_eq!(l.rgb, [99, 80, 61]);
            assert_eq!(l.radius, 400.);
        }
        assert!(crate::torch::resolve(&lo, &schema, remap(552)).is_none());
    }
}
