//! `T137B` regression tests (`B297` Escort load-door traversal & off-screen relocation,
//! `B298` vertically stacked exterior load-door portal selection, `B299` saved interior
//! resident cross-worldspace migration).
use super::*;
use crate::nav::OblivionNavMode;
use fnv_nav::{pathgrid::PathGrids, NavGraph, Space};
use nvf_play::phys::PhysState;
use nvf_play::script::ScriptState;

fn make_phys() -> PhysState {
    let mut phys = PhysState::default();
    phys.world =
        nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(Default::default()));
    phys.player = Some(
        phys.world
            .add_character(0, Default::default(), [0.0, 0.0, 0.0]),
    );
    phys
}

fn sub(tag: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(6 + data.len());
    out.extend_from_slice(tag);
    out.extend_from_slice(&(data.len() as u16).to_le_bytes());
    out.extend_from_slice(data);
    out
}

fn cstr(s: &str) -> Vec<u8> {
    let mut b = s.as_bytes().to_vec();
    b.push(0);
    b
}

fn tes4_rec_flags(sig: &[u8; 4], id: u32, flags: u32, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(20 + body.len());
    out.extend_from_slice(sig);
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&id.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(body);
    out
}

fn tes4_rec(sig: &[u8; 4], id: u32, body: &[u8]) -> Vec<u8> {
    tes4_rec_flags(sig, id, 0, body)
}

fn tes4_grup(label: [u8; 4], group_type: u32, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(20 + body.len());
    out.extend_from_slice(b"GRUP");
    out.extend_from_slice(&((20 + body.len()) as u32).to_le_bytes());
    out.extend_from_slice(&label);
    out.extend_from_slice(&group_type.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(body);
    out
}

fn tes4_plugin_with_masters(
    name: &str,
    masters: &[&str],
    groups: &[(&[u8; 4], Vec<u8>)],
) -> fnv_esm::Plugin {
    let mut hedr = Vec::new();
    hedr.extend_from_slice(&0.8f32.to_le_bytes());
    hedr.extend_from_slice(&1u32.to_le_bytes());
    hedr.extend_from_slice(&0x800u32.to_le_bytes());
    let mut header_body = sub(b"HEDR", &hedr);
    for m in masters {
        header_body.extend(sub(b"MAST", &cstr(m)));
        header_body.extend(sub(b"DATA", &[0u8; 8]));
    }
    let flags = if masters.is_empty() { 1 } else { 0 };
    let mut raw = tes4_rec_flags(b"TES4", 0, flags, &header_body);
    for (sig, body) in groups {
        raw.extend_from_slice(&tes4_grup(**sig, 0, body));
    }
    fnv_esm::Plugin::parse(&raw, name.into()).unwrap()
}

fn tes4_plugin(name: &str, groups: &[(&[u8; 4], Vec<u8>)]) -> fnv_esm::Plugin {
    tes4_plugin_with_masters(name, &[], groups)
}

fn pose_bytes(pos: [f32; 3]) -> [u8; 24] {
    let mut data = [0u8; 24];
    data[0..4].copy_from_slice(&pos[0].to_le_bytes());
    data[4..8].copy_from_slice(&pos[1].to_le_bytes());
    data[8..12].copy_from_slice(&pos[2].to_le_bytes());
    data
}

fn xtel_bytes(partner: u32, pos: [f32; 3]) -> [u8; 28] {
    let mut out = [0u8; 28];
    out[0..4].copy_from_slice(&partner.to_le_bytes());
    out[4..8].copy_from_slice(&pos[0].to_le_bytes());
    out[8..12].copy_from_slice(&pos[1].to_le_bytes());
    out[12..16].copy_from_slice(&pos[2].to_le_bytes());
    out
}

fn xloc_bytes(level: u8, key: u32) -> [u8; 12] {
    let mut out = [0u8; 12];
    out[0] = level;
    out[4..8].copy_from_slice(&key.to_le_bytes());
    out
}

fn sub_large(tag: &[u8; 4], data: &[u8]) -> Vec<u8> {
    if data.len() <= u16::MAX as usize {
        return sub(tag, data);
    }
    let mut out = sub(b"XXXX", &(data.len() as u32).to_le_bytes());
    out.extend_from_slice(tag);
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(data);
    out
}

fn pgrd_record(id: u32, pts: &[[f32; 3]], edges: &[(usize, usize)]) -> Vec<u8> {
    let mut adj = vec![Vec::<u16>::new(); pts.len()];
    for &(a, b) in edges {
        adj[a].push(b as u16);
        adj[b].push(a as u16);
    }
    let mut pgrp = Vec::with_capacity(pts.len() * 16);
    let mut pgrr = Vec::new();
    for (i, p) in pts.iter().enumerate() {
        pgrp.extend_from_slice(&p[0].to_le_bytes());
        pgrp.extend_from_slice(&p[1].to_le_bytes());
        pgrp.extend_from_slice(&p[2].to_le_bytes());
        pgrp.push(adj[i].len() as u8);
        pgrp.extend_from_slice(&[0u8; 3]);
        for &j in &adj[i] {
            pgrr.extend_from_slice(&j.to_le_bytes());
        }
    }
    let count = (pts.len() as u16).to_le_bytes();
    let mut body = sub(b"DATA", &count);
    body.extend(sub_large(b"PGRP", &pgrp));
    if !pgrr.is_empty() {
        body.extend(sub_large(b"PGRR", &pgrr));
    }
    tes4_rec(b"PGRD", id, &body)
}

fn scpt_on_activate(id: u32, call_activate: bool) -> Vec<u8> {
    let ev = fnv_game::game::event::ON_ACTIVATE;
    let code: Vec<u8> = if call_activate {
        // ScriptName; Begin OnActivate; Activate; End
        [
            0x001du16, 0, 0x0010, 6, ev, 10, 0, 0x100d, 2, 0, 0x0011, 0,
        ]
        .into_iter()
        .flat_map(u16::to_le_bytes)
        .collect()
    } else {
        // ScriptName; Begin OnActivate; End (does NOT call Activate -> refused)
        [0x001du16, 0, 0x0010, 6, ev, 4, 0, 0x0011, 0]
            .into_iter()
            .flat_map(u16::to_le_bytes)
            .collect()
    };
    let mut head = [0u8; 20];
    head[8..12].copy_from_slice(&(code.len() as u32).to_le_bytes());
    tes4_rec(b"SCPT", id, &[sub(b"SCHR", &head), sub(b"SCDA", &code)].concat())
}

fn add_sloped_ramp(phys: &mut PhysState, id: u32, x0: f32, z0: f32, x1: f32, z1: f32, half_y: f32) {
    let verts = [
        [x0, -half_y, z0],
        [x1, -half_y, z1],
        [x1, half_y, z1],
        [x0, half_y, z0],
    ];
    let tris = [[0, 1, 2], [0, 2, 3]];
    assert!(phys.world.add_static_trimesh(id, &verts, &tris));
}

fn load_oblivion_schema() -> fnv_esm::Schema {
    fnv_esm::Schema::load_dir(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/oblivion"),
    )
    .unwrap()
}

fn with_installed_oblivion(
    check: impl FnOnce(fnv_game::Game<'_>, PathGrids, NavGraph),
) {
    let Ok(root) = std::env::var("NVF_OBLIVION_DATA") else {
        return;
    };
    let path = crate::test_fixtures::data_dir(&root).join("Oblivion.esm");
    if !path.is_file() {
        return;
    }
    let plugins = [fnv_esm::Plugin::open(&path).unwrap()];
    let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
    let schema = load_oblivion_schema();
    let index = fnv_world::WorldIndex::build(&lo, &schema);
    let mut nav = NavGraph::default();
    let grid = PathGrids::load(&lo, &schema, &index, &mut nav);
    let refs = fnv_sim::RefTable::from_index(&lo, &schema, &index);
    let forms = fnv_sim::FormStore::build(&lo, &schema);
    let data = fnv_game::data::GameData::build(
        &lo,
        &schema,
        fnv_script::FunctionTable::oblivion_builtin().unwrap(),
        &serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).unwrap(),
        &refs,
    );
    let game = fnv_game::Game::new(
        &data,
        fnv_sim::World::new(&forms, &refs, fnv_sim::SimConfig::default()),
        fnv_game::game::GameConfig {
            package_interval: Some(1.0),
            ..Default::default()
        },
    );
    check(game, grid, nav);
}

fn build_escort_plugin(base: u32, title: &str, locked: bool, leash: i32) -> fnv_esm::Plugin {
    let npc_base = base + 1;
    let bystander_base = base + 2;
    let door_base = base + 3;
    let stat_base = base + 4;
    let pkg_escort = base + 5;
    let pkg_idle = base + 6;
    let actor_escort = base + 10;
    let actor_bystander = base + 11;
    let door_int_out = base + 12;
    let door_ext_in = base + 13;
    let door_ext_dest = base + 14;
    let door_dest_ext = base + 15;
    let dest_marker = base + 16;
    let cell_int = base + 20;
    let cell_dest = base + 21;
    let world_ext = base + 30;
    let cell_ext_pers = base + 31;
    let cell_ext_00 = base + 32;

    // PACK: Escort (type=2), PLDT = dest_marker (rad=100), PTDT = PLAYER_REF (leash)
    let mut pkdt_escort = [0u8; 8];
    pkdt_escort[0..4].copy_from_slice(&0x0000_1006u32.to_le_bytes());
    pkdt_escort[4] = 2; // Escort
    let mut pldt = [0u8; 12];
    pldt[4..8].copy_from_slice(&dest_marker.to_le_bytes());
    pldt[8..12].copy_from_slice(&100i32.to_le_bytes());
    let mut ptdt = [0u8; 12];
    ptdt[4..8].copy_from_slice(&FormId::PLAYER_REF.0.to_le_bytes());
    ptdt[8..12].copy_from_slice(&leash.to_le_bytes());
    let psdt = [255u8, 255, 0, 255, 0, 0, 0, 0];
    let escort_pack = tes4_rec(
        b"PACK",
        pkg_escort,
        &[
            sub(b"EDID", &cstr(&format!("{title}EscortPack"))),
            sub(b"PKDT", &pkdt_escort),
            sub(b"PLDT", &pldt),
            sub(b"PTDT", &ptdt),
            sub(b"PSDT", &psdt),
        ]
        .concat(),
    );

    let mut pkdt_idle = [0u8; 8];
    pkdt_idle[4] = 5; // Wander NearCurrent
    let mut pldt_cur = [0u8; 12];
    pldt_cur[0..4].copy_from_slice(&3u32.to_le_bytes()); // NearCurrent
    let idle_pack = tes4_rec(
        b"PACK",
        pkg_idle,
        &[
            sub(b"EDID", &cstr(&format!("{title}IdlePack"))),
            sub(b"PKDT", &pkdt_idle),
            sub(b"PLDT", &pldt_cur),
            sub(b"PSDT", &psdt),
        ]
        .concat(),
    );

    let npc_rec = tes4_rec(
        b"NPC_",
        npc_base,
        &[
            sub(b"EDID", &cstr(&format!("{title}Guide"))),
            sub(b"FULL", &cstr(title)),
            sub(b"PKID", &pkg_escort.to_le_bytes()),
        ]
        .concat(),
    );
    let bystander_rec = tes4_rec(
        b"NPC_",
        bystander_base,
        &[
            sub(b"EDID", &cstr(&format!("{title}Bystander"))),
            sub(b"FULL", &cstr("Bystander")),
            sub(b"PKID", &pkg_idle.to_le_bytes()),
        ]
        .concat(),
    );
    let door_rec = tes4_rec(b"DOOR", door_base, &sub(b"FULL", &cstr("Ruins Door")));
    let stat_rec = tes4_rec(b"STAT", stat_base, &sub(b"FULL", &cstr("Goal Marker")));

    // Interior origin cell with sloped staircase from (-100, 0, 70) down to (0, 0, 0)
    let mut int_children = Vec::new();
    int_children.extend(tes4_rec_flags(
        b"ACHR",
        actor_escort,
        0x0400,
        &[
            sub(b"NAME", &npc_base.to_le_bytes()),
            sub(b"DATA", &pose_bytes([-68.0, 0.0, 38.4])),
        ]
        .concat(),
    ));
    int_children.extend(tes4_rec_flags(
        b"ACHR",
        actor_bystander,
        0x0400,
        &[
            sub(b"NAME", &bystander_base.to_le_bytes()),
            sub(b"DATA", &pose_bytes([-40.0, 30.0, 22.0])),
        ]
        .concat(),
    ));
    let mut d_int_body = [
        sub(b"NAME", &door_base.to_le_bytes()),
        sub(b"XTEL", &xtel_bytes(door_ext_in, [100.0, 0.0, 0.0])),
        sub(b"DATA", &pose_bytes([24.0, 0.0, 0.0])),
    ]
    .concat();
    if locked {
        d_int_body.extend(sub(b"XLOC", &xloc_bytes(50, 0)));
    }
    int_children.extend(tes4_rec_flags(b"REFR", door_int_out, 0x0400, &d_int_body));
    int_children.extend(pgrd_record(
        base + 40,
        &[[-100.0, 0.0, 70.0], [-48.0, 0.0, 33.6], [0.0, 0.0, 0.0]],
        &[(0, 1), (1, 2)],
    ));

    let mut cell_block = Vec::new();
    cell_block.extend(tes4_rec(
        b"CELL",
        cell_int,
        &[sub(b"EDID", &cstr("OriginRuin")), sub(b"DATA", &[1])].concat(),
    ));
    cell_block.extend(tes4_grup(
        cell_int.to_le_bytes(),
        6,
        &tes4_grup(cell_int.to_le_bytes(), 8, &int_children),
    ));

    // Destination interior cell
    let mut dest_children = Vec::new();
    dest_children.extend(tes4_rec_flags(
        b"REFR",
        door_dest_ext,
        0x0400,
        &[
            sub(b"NAME", &door_base.to_le_bytes()),
            sub(b"XTEL", &xtel_bytes(door_ext_dest, [600.0, 0.0, 0.0])),
            sub(b"DATA", &pose_bytes([0.0, 0.0, 0.0])),
        ]
        .concat(),
    ));
    dest_children.extend(tes4_rec_flags(
        b"REFR",
        dest_marker,
        0x0400,
        &[
            sub(b"NAME", &stat_base.to_le_bytes()),
            sub(b"DATA", &pose_bytes([200.0, 0.0, 0.0])),
        ]
        .concat(),
    ));
    dest_children.extend(pgrd_record(
        base + 41,
        &[[0.0, 0.0, 0.0], [200.0, 0.0, 0.0]],
        &[(0, 1)],
    ));
    cell_block.extend(tes4_rec(
        b"CELL",
        cell_dest,
        &[sub(b"EDID", &cstr("DestRuin")), sub(b"DATA", &[1])].concat(),
    ));
    cell_block.extend(tes4_grup(
        cell_dest.to_le_bytes(),
        6,
        &tes4_grup(cell_dest.to_le_bytes(), 8, &dest_children),
    ));

    // Exterior worldspace connecting OriginRuin <-> DestRuin
    let mut ext_pers_children = Vec::new();
    ext_pers_children.extend(tes4_rec_flags(
        b"REFR",
        door_ext_in,
        0x0400,
        &[
            sub(b"NAME", &door_base.to_le_bytes()),
            sub(b"XTEL", &xtel_bytes(door_int_out, [0.0, 0.0, 0.0])),
            sub(b"DATA", &pose_bytes([100.0, 0.0, 0.0])),
        ]
        .concat(),
    ));
    ext_pers_children.extend(tes4_rec_flags(
        b"REFR",
        door_ext_dest,
        0x0400,
        &[
            sub(b"NAME", &door_base.to_le_bytes()),
            sub(b"XTEL", &xtel_bytes(door_dest_ext, [10.0, 0.0, 0.0])),
            sub(b"DATA", &pose_bytes([600.0, 0.0, 0.0])),
        ]
        .concat(),
    ));
    let mut ext_00_children = Vec::new();
    ext_00_children.extend(pgrd_record(
        base + 42,
        &[[100.0, 0.0, 0.0], [350.0, 0.0, 0.0], [600.0, 0.0, 0.0]],
        &[(0, 1), (1, 2)],
    ));
    let mut wrld_children = Vec::new();
    wrld_children.extend(tes4_rec(b"CELL", cell_ext_pers, &sub(b"DATA", &[0])));
    wrld_children.extend(tes4_grup(
        cell_ext_pers.to_le_bytes(),
        6,
        &tes4_grup(cell_ext_pers.to_le_bytes(), 8, &ext_pers_children),
    ));
    let ext_cell_rec = tes4_rec(
        b"CELL",
        cell_ext_00,
        &[sub(b"DATA", &[0]), sub(b"XCLC", &[0u8; 8])].concat(),
    );
    let ext_cell_block = [
        ext_cell_rec,
        tes4_grup(
            cell_ext_00.to_le_bytes(),
            6,
            &tes4_grup(cell_ext_00.to_le_bytes(), 9, &ext_00_children),
        ),
    ]
    .concat();
    let sub_block = tes4_grup([0, 0, 0, 0], 5, &ext_cell_block);
    let block = tes4_grup([0, 0, 0, 0], 4, &sub_block);
    wrld_children.extend(block);

    let mut wrld_group = Vec::new();
    wrld_group.extend(tes4_rec(
        b"WRLD",
        world_ext,
        &sub(b"EDID", &cstr("TestWilderness")),
    ));
    wrld_group.extend(tes4_grup(world_ext.to_le_bytes(), 1, &wrld_children));

    tes4_plugin(
        "EscortTest.esm",
        &[
            (b"PACK", [escort_pack, idle_pack].concat()),
            (b"NPC_", [npc_rec, bystander_rec].concat()),
            (b"DOOR", door_rec),
            (b"STAT", stat_rec),
            (b"CELL", cell_block),
            (b"WRLD", wrld_group),
        ],
    )
}

#[test]
fn t137b_b297_synthetic_escort_sloped_stair_door_cross_and_negative_controls() {
    use fnv_game::snapshot_serde::{snapshot_from_slice, snapshot_to_vec};
    let schema = load_oblivion_schema();
    for (base, title) in [(0x0011_0000u32, "EscortA"), (0x0022_0000u32, "GuiaB")] {
        let plugin = build_escort_plugin(base, title, false, 500);
        let plugins = [plugin];
        let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
        let index = fnv_world::WorldIndex::build(&lo, &schema);
        let mut nav = NavGraph::default();
        let grid = PathGrids::load(&lo, &schema, &index, &mut nav);

        let mut sc = ScriptState::over_plugins(&plugins);
        let g = &mut sc.rt.as_mut().unwrap().game;
        g.cfg.package_interval = Some(1.0);

        let escort = FormId(base + 10);
        let bystander = FormId(base + 11);
        let door_int_out = FormId(base + 12);
        let cell_int = FormId(base + 20);
        let cell_dest = FormId(base + 21);
        let cell_ext_00 = FormId(base + 32);
        let pkg_escort = FormId(base + 5);

        g.set_loaded([cell_int].into_iter().collect());
        g.world.get(FormId::PLAYER_REF).unwrap().cell = Some(cell_int);
        g.world.get(FormId::PLAYER_REF).unwrap().pos = [-30.0, 0.0, 18.0];
        assert_eq!(g.evaluate_package(escort), Some(pkg_escort));
        assert!(g.evaluate_package(bystander).is_some());

        // 1. Sloped 35-degree staircase physics: actor starts uphill at (-68, 0, 38.4),
        //    which is 68u horizontally (<= 72u) and 38.4u vertically (> 34u lift) from
        //    the door landing (0, 0, 0). Previously looped forever in reset_portal_route
        //    and failed landing_clear on the 35° ramp!
        let mut phys = make_phys();
        add_sloped_ramp(&mut phys, 1, -120.0, 84.0, 40.0, -28.0, 120.0);
        phys.world.update_queries();

        let portals = collect_accessible_load_doors(g, escort, cell_int.0, &mut phys, Space::Interior(cell_int.0));
        assert_eq!(portals.len(), 1);
        assert_eq!(portals[0].door_ref, door_int_out);

        let mut state = OblivionAiSystemState {
            player_cell_id: cell_int.0,
            player_space: Some(Space::Interior(cell_int.0)),
            player_pos: [-30.0, 0.0, 18.0],
            ..Default::default()
        };
        let mut npc = OblivionNpcAiState {
            form_id: escort,
            cell_id: cell_int.0,
            space: Some(Space::Interior(cell_int.0)),
            pos: [-68.0, 0.0, 47.6], // on ramp at x=-68: z = -0.7*(-68) = 47.6
            move_speed: 110.0,
            ..Default::default()
        };
        apply_authoritative_game_sync(
            &mut npc,
            Some(pkg_escort),
            Some(OblivionPackageType::Escort),
            Some(FormId::PLAYER_REF),
            Some(cell_dest.0),
            Some([200.0, 0.0, 0.0]),
            None,
        );
        state.npcs.insert(escort, npc);
        derive_npc_package_state(g, &mut state);
        select_package_portal(g, state.npcs.get_mut(&escort).unwrap(), &portals);
        assert_eq!(state.npcs[&escort].cross_cell_door_ref, Some(door_int_out));

        let mut crossed = false;
        for _ in 0..80 {
            step_scripted_ai_with_world_nav(
                &mut state,
                0.05,
                |_| (false, false),
                OblivionNavMode::Hybrid,
                Space::Interior(cell_int.0),
                Some(&grid),
                Some(&mut phys),
                None,
                |_| &[],
                |_| &[],
                |_| &portals,
            );
            let pending = std::mem::take(&mut state.pending_door_transitions);
            let refs = std::mem::take(&mut state.pending_door_transition_refs);
            for (id, dest_c, dest_p) in pending {
                if let Some(&dref) = refs.get(&id) {
                    if confirm_portal_transition(
                        Some(g),
                        Some(&mut phys),
                        Some(Space::Interior(cell_int.0)),
                        state.npcs.get_mut(&id).unwrap(),
                        dref,
                        dest_c,
                        dest_p,
                    ) {
                        crossed = true;
                        break;
                    }
                    reset_portal_route(state.npcs.get_mut(&id).unwrap());
                }
            }
            if crossed {
                break;
            }
        }
        assert!(
            crossed,
            "{title}: active Escort must walk down 35° staircase and cross interior->exterior door (pos={:?})",
            state.npcs[&escort].pos
        );
        assert_eq!(g.cell_of(escort), Some(cell_ext_00));

        // Cold save/reload persistence after crossing: stays in exterior cleanly.
        let snap = snapshot_from_slice(&snapshot_to_vec(&g.snapshot()).unwrap()).unwrap();
        let world_r = fnv_sim::World::restore(g.world.forms, g.world.placed, &snap.sim).unwrap();
        let mut restored = fnv_game::Game::restore(g.data, world_r, g.cfg, &snap).unwrap();
        assert_eq!(restored.cell_of(escort), Some(cell_ext_00));
        assert_eq!(restored.asked_package(escort), Some(pkg_escort));

        // 2. Player far away (> leash 500) vs nearby (<= leash 500) in bring_teammates,
        //    plus non-escort bystander untouched!
        g.set_actor_place(escort, Some(cell_int), [-60.0, 0.0, 42.0], 0.0).unwrap();
        g.world.get(FormId::PLAYER_REF).unwrap().cell = Some(cell_ext_00);
        g.world.get(FormId::PLAYER_REF).unwrap().pos = [100.0, 0.0, 0.0];
        let brought_far = g.bring_teammates(Some((Some(cell_int), [-800.0, 0.0, 42.0])));
        assert!(
            !brought_far.contains(&escort),
            "far-away player (> leash 500) must NOT pull Escort across door"
        );
        assert_eq!(g.cell_of(escort), Some(cell_int));

        let brought_near = g.bring_teammates(Some((Some(cell_int), [-10.0, 0.0, 0.0])));
        assert!(
            brought_near.contains(&escort),
            "nearby player (<= leash 500) crossing unlocked door must bring active Escort"
        );
        assert!(
            !brought_near.contains(&bystander),
            "non-escort resident must remain untouched by bring_teammates"
        );
        assert_eq!(g.cell_of(escort), Some(cell_ext_00));
        assert_eq!(g.cell_of(bystander), Some(cell_int));

        // 3. Unspawned Escort waiting at unlocked exit door crosses when player stands at landing,
        //    but stays put if ditched beyond leash!
        g.set_actor_place(escort, Some(cell_int), [-900.0, 0.0, 35.0], 0.0).unwrap();
        let mut unspawned = OblivionNpcAiState {
            form_id: escort,
            cell_id: cell_int.0,
            space: Some(Space::Interior(cell_int.0)),
            pos: [-900.0, 0.0, 35.0], // far back in dungeon (> leash 500)
            current_package: Some(OblivionPackageType::Escort),
            authoritative_package_id: Some(pkg_escort),
            escort_target: Some(FormId::PLAYER_REF),
            escort_limits: Some((500.0, 100.0)),
            ..Default::default()
        };
        assert!(
            advance_unspawned_escort_through_exit(
                g,
                &mut unspawned,
                Space::World(base + 30),
                [110.0, 0.0, 0.0],
                500.0,
            )
            .is_none(),
            "unspawned escort ditched > leash from door must NOT teleport through exit"
        );
        g.set_actor_place(escort, Some(cell_int), [-50.0, 0.0, 35.0], 0.0).unwrap();
        unspawned.pos = [-50.0, 0.0, 35.0]; // right by exit door (<= leash 500)
        assert!(
            advance_unspawned_escort_through_exit(
                g,
                &mut unspawned,
                Space::World(base + 30),
                [110.0, 0.0, 0.0],
                500.0,
            )
            .is_some(),
            "unspawned escort at unlocked exit must cross when player waits at landing"
        );
        assert_eq!(g.cell_of(escort), Some(cell_ext_00));

        // 4. Fast travel to destination cell relocates off-screen Escort via place_bound_resident
        //    ONLY when player is at destination!
        g.set_actor_place(escort, Some(cell_int), [-50.0, 0.0, 35.0], 0.0).unwrap();
        g.set_loaded([cell_dest].into_iter().collect());
        g.world.get(FormId::PLAYER_REF).unwrap().cell = Some(cell_ext_00);
        g.world.get(FormId::PLAYER_REF).unwrap().pos = [100.0, 0.0, 0.0];
        assert!(
            crate::resident_schedule::place_bound_resident(g, &grid, &nav, escort).is_none(),
            "off-screen Escort must NOT abandon player who is not at destination"
        );
        g.world.get(FormId::PLAYER_REF).unwrap().cell = Some(cell_dest);
        g.world.get(FormId::PLAYER_REF).unwrap().pos = [180.0, 0.0, 0.0];
        let placed = crate::resident_schedule::place_bound_resident(g, &grid, &nav, escort);
        assert!(
            placed.is_some(),
            "off-screen Escort must relocate to loaded destination cell when player fast-traveled there"
        );
        assert_eq!(g.cell_of(escort), Some(cell_dest));
    }

    // 5. Locked-door negative control: locked exit without key/owner blocks EVERY path!
    let lb = 0x0033_0000u32;
    let locked_plugin = build_escort_plugin(lb, "LockedEscort", true, 500);
    let plugins = [locked_plugin];
    let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
    let index = fnv_world::WorldIndex::build(&lo, &schema);
    let mut nav = NavGraph::default();
    let grid = PathGrids::load(&lo, &schema, &index, &mut nav);
    let mut sc = ScriptState::over_plugins(&plugins);
    let g = &mut sc.rt.as_mut().unwrap().game;
    g.cfg.package_interval = Some(1.0);
    let escort = FormId(lb + 10);
    let cell_int = FormId(lb + 20);
    let cell_dest = FormId(lb + 21);
    let cell_ext_00 = FormId(lb + 32);
    g.set_loaded([cell_int].into_iter().collect());
    g.evaluate_package(escort);

    let mut phys = make_phys();
    add_sloped_ramp(&mut phys, 1, -120.0, 84.0, 40.0, -28.0, 120.0);
    phys.world.update_queries();
    assert!(
        collect_accessible_load_doors(g, escort, cell_int.0, &mut phys, Space::Interior(cell_int.0)).is_empty(),
        "locked door without key/owner must not appear in accessible load doors"
    );
    g.world.get(FormId::PLAYER_REF).unwrap().cell = Some(cell_ext_00);
    g.world.get(FormId::PLAYER_REF).unwrap().pos = [100.0, 0.0, 0.0];
    assert!(
        !g.bring_teammates(Some((Some(cell_int), [-10.0, 0.0, 0.0]))).contains(&escort),
        "bring_teammates must NEVER pull an Escort through a locked door"
    );
    let mut locked_npc = OblivionNpcAiState {
        form_id: escort,
        cell_id: cell_int.0,
        space: Some(Space::Interior(cell_int.0)),
        pos: [-20.0, 0.0, 14.0],
        current_package: Some(OblivionPackageType::Escort),
        authoritative_package_id: Some(FormId(lb + 5)),
        escort_target: Some(FormId::PLAYER_REF),
        escort_limits: Some((500.0, 100.0)),
        ..Default::default()
    };
    assert!(
        advance_unspawned_escort_through_exit(g, &mut locked_npc, Space::World(lb + 30), [100.0, 0.0, 0.0], 500.0).is_none(),
        "unspawned escort must NEVER cross a locked door"
    );
    g.set_loaded([cell_dest].into_iter().collect());
    g.world.get(FormId::PLAYER_REF).unwrap().cell = Some(cell_dest);
    g.world.get(FormId::PLAYER_REF).unwrap().pos = [180.0, 0.0, 0.0];
    assert!(
        crate::resident_schedule::place_bound_resident(g, &grid, &nav, escort).is_none(),
        "place_bound_resident must NEVER bypass a locked door"
    );
    assert_eq!(g.cell_of(escort), Some(cell_int));
}

#[test]
fn t137b_b297_installed_arpenia_modryn_escort_door_and_atatar_relocation() {
    with_installed_oblivion(|mut g, grid, nav| {
        let modryn = FormId(0x0002_3510); // ModrynOreynRef
        let pkg = FormId(0x0002_C60C); // FGD05ModrynEscort
        let arpenia = FormId(0x0002_C56F);
        let atatar = FormId(0x0002_C5C2);
        let arpenia_exit = FormId(0x0001_70F8);
        let arpenia_ex_ref = FormId(0x0001_75AB);

        g.set_loaded([arpenia].into_iter().collect());
        g.set_actor_place(modryn, Some(arpenia), [-2443.5, 17.4, 433.4], 0.0).unwrap();
        g.extra.entry(modryn).or_default().script_package = Some(pkg);
        assert_eq!(g.evaluate_package(modryn), Some(pkg));
        g.world.get(FormId::PLAYER_REF).unwrap().cell = Some(arpenia);
        g.world.get(FormId::PLAYER_REF).unwrap().pos = [-2400.0, 10.0, 410.0];

        // Build a 35-degree staircase matching Arpenia's exit ramp from (-2443.5, 17.4, 433.4)
        // down to reverse XTEL approach (-2376.0, 8.0, 395.0).
        let mut phys = make_phys();
        let verts = [
            [-2520.0, -120.0, 476.0],
            [-2300.0, -120.0, 351.8],
            [-2300.0, 120.0, 351.8],
            [-2520.0, 120.0, 476.0],
        ];
        assert!(phys.world.add_static_trimesh(1, &verts, &[[0, 1, 2], [0, 2, 3]]));
        phys.world.update_queries();

        let portals = collect_accessible_load_doors(&g, modryn, arpenia.0, &mut phys, Space::Interior(arpenia.0));
        let exit_portal = portals
            .iter()
            .copied()
            .find(|p| p.door_ref == arpenia_exit)
            .expect("Arpenia exit door 0x000170F8 must be accessible");

        let mut state = OblivionAiSystemState {
            player_cell_id: arpenia.0,
            player_space: Some(Space::Interior(arpenia.0)),
            player_pos: [-2400.0, 10.0, 410.0],
            ..Default::default()
        };
        let mut npc = OblivionNpcAiState {
            form_id: modryn,
            cell_id: arpenia.0,
            space: Some(Space::Interior(arpenia.0)),
            pos: [-2443.5, 17.4, 432.8],
            move_speed: 110.0,
            ..Default::default()
        };
        apply_authoritative_game_sync(
            &mut npc,
            Some(pkg),
            Some(OblivionPackageType::Escort),
            Some(FormId::PLAYER_REF),
            Some(atatar.0),
            Some([0.0, 0.0, 0.0]),
            None,
        );
        state.npcs.insert(modryn, npc);
        derive_npc_package_state(&g, &mut state);
        select_package_portal(&g, state.npcs.get_mut(&modryn).unwrap(), &portals);
        assert_eq!(state.npcs[&modryn].cross_cell_door_ref, Some(arpenia_exit));

        let mut crossed = false;
        for _ in 0..80 {
            step_scripted_ai_with_world_nav(
                &mut state,
                0.05,
                |_| (false, false),
                OblivionNavMode::Hybrid,
                Space::Interior(arpenia.0),
                Some(&grid),
                Some(&mut phys),
                None,
                |_| &[],
                |_| &[],
                |_| &portals,
            );
            let pending = std::mem::take(&mut state.pending_door_transitions);
            let refs = std::mem::take(&mut state.pending_door_transition_refs);
            for (id, dc, dp) in pending {
                if let Some(&dref) = refs.get(&id) {
                    if confirm_portal_transition(
                        Some(&mut g),
                        Some(&mut phys),
                        Some(Space::Interior(arpenia.0)),
                        state.npcs.get_mut(&id).unwrap(),
                        dref,
                        dc,
                        dp,
                    ) {
                        crossed = true;
                        break;
                    }
                    reset_portal_route(state.npcs.get_mut(&id).unwrap());
                }
            }
            if crossed {
                break;
            }
        }
        assert!(
            crossed,
            "ModrynOreynRef must cross Arpenia exit 0x000170F8 on 35° ramp (pos={:?}, door={:?})",
            state.npcs[&modryn].pos,
            exit_portal.from_pos
        );
        assert_eq!(
            cell_space(&g, g.cell_of(modryn).unwrap().0),
            Space::World(0x3C),
            "crossing 0x000170F8 must land Modryn in Tamriel"
        );

        // Also test fast-travel relocation into Atatar when Modryn is still in Arpenia.
        let atatar_marker = FormId(0x0002_C60A); // AtatarMarkerREF
        let atatar_marker_pos = g.world.placed.get(atatar_marker).unwrap().pos;
        g.set_actor_place(modryn, Some(arpenia), [-2443.5, 17.4, 433.4], 0.0).unwrap();
        let ex_cell = g.cell_of(arpenia_ex_ref).unwrap();
        g.set_loaded([atatar].into_iter().collect());
        // H2 control: player in same cell Atatar but far outside authored radius/leash (500u) -> stays put!
        g.world.get(FormId::PLAYER_REF).unwrap().cell = Some(atatar);
        g.world.get(FormId::PLAYER_REF).unwrap().pos = [
            atatar_marker_pos[0] + 2000.0,
            atatar_marker_pos[1],
            atatar_marker_pos[2],
        ];
        assert!(
            crate::resident_schedule::place_bound_resident(&mut g, &grid, &nav, modryn).is_none(),
            "same-cell player far outside authored radius/leash must NOT relocate Modryn"
        );
        // Player within AtatarMarkerREF radius/leash -> relocates cleanly!
        g.world.get(FormId::PLAYER_REF).unwrap().pos = atatar_marker_pos;
        let placed = crate::resident_schedule::place_bound_resident(&mut g, &grid, &nav, modryn);
        assert!(
            placed.is_some(),
            "ModrynOreynRef must relocate from Arpenia to loaded Atatar when player is at AtatarMarkerREF"
        );
        assert_eq!(g.cell_of(modryn), Some(atatar));

        // Negative control: locking Arpenia exit blocks relocation.
        g.set_actor_place(modryn, Some(arpenia), [-2443.5, 17.4, 433.4], 0.0).unwrap();
        g.world.lock(arpenia_exit, Some(80)).unwrap();
        assert!(
            crate::resident_schedule::place_bound_resident(&mut g, &grid, &nav, modryn).is_none(),
            "locking Arpenia exit must block relocation (ex_cell={ex_cell:?})"
        );
        assert_eq!(g.cell_of(modryn), Some(arpenia));
    });
}

fn build_stacked_portal_plugin(
    base: u32,
    reversed_ids: bool,
    lock_lower: bool,
    upper_has_pgrd_stairs: bool,
) -> (fnv_esm::Plugin, FormId, FormId, FormId, FormId, FormId, FormId) {
    let npc_base = base + 1;
    let door_base = base + 2;
    let stat_base = base + 3;
    let pkg_id = base + 4;
    let actor_id = base + 10;
    // When `reversed_ids == true`, the unreachable upper balcony gets the LOWER FormID!
    let (door_lower, door_upper) = if reversed_ids {
        (base + 12, base + 11)
    } else {
        (base + 11, base + 12)
    };
    let door_int_lower = base + 13;
    let door_int_upper = base + 14;
    let marker_id = base + 15;
    let cell_int = base + 20;
    let world_ext = base + 30;
    let cell_ext_pers = base + 31;
    let cell_ext_00 = base + 32;

    let mut pkdt = [0u8; 8];
    pkdt[4] = 6; // Travel
    let mut pldt = [0u8; 12];
    pldt[4..8].copy_from_slice(&marker_id.to_le_bytes());
    let psdt = [255u8, 255, 0, 255, 0, 0, 0, 0];
    let pack = tes4_rec(
        b"PACK",
        pkg_id,
        &[sub(b"PKDT", &pkdt), sub(b"PLDT", &pldt), sub(b"PSDT", &psdt)].concat(),
    );
    let npc = tes4_rec(
        b"NPC_",
        npc_base,
        &[sub(b"FULL", &cstr("ManorGuide")), sub(b"PKID", &pkg_id.to_le_bytes())].concat(),
    );
    let door = tes4_rec(b"DOOR", door_base, &sub(b"FULL", &cstr("Manor Door")));
    let stat = tes4_rec(b"STAT", stat_base, &sub(b"FULL", &cstr("Hall Marker")));

    let mut int_children = Vec::new();
    int_children.extend(tes4_rec_flags(
        b"REFR",
        door_int_lower,
        0x0400,
        &[
            sub(b"NAME", &door_base.to_le_bytes()),
            sub(b"XTEL", &xtel_bytes(door_lower, [500.0, 0.0, 0.0])),
            sub(b"DATA", &pose_bytes([0.0, 0.0, 0.0])),
        ]
        .concat(),
    ));
    int_children.extend(tes4_rec_flags(
        b"REFR",
        door_int_upper,
        0x0400,
        &[
            sub(b"NAME", &door_base.to_le_bytes()),
            // Balcony sits slightly closer in XY (490 vs 500) AND +290u vertically overhead!
            sub(b"XTEL", &xtel_bytes(door_upper, [490.0, 0.0, 290.0])),
            sub(b"DATA", &pose_bytes([0.0, 0.0, 260.0])),
        ]
        .concat(),
    ));
    int_children.extend(tes4_rec_flags(
        b"REFR",
        marker_id,
        0x0400,
        &[
            sub(b"NAME", &stat_base.to_le_bytes()),
            sub(b"DATA", &pose_bytes([120.0, 0.0, 0.0])),
        ]
        .concat(),
    ));
    let mut cell_block = Vec::new();
    cell_block.extend(tes4_rec(b"CELL", cell_int, &sub(b"DATA", &[1])));
    cell_block.extend(tes4_grup(
        cell_int.to_le_bytes(),
        6,
        &tes4_grup(cell_int.to_le_bytes(), 8, &int_children),
    ));

    let mut ext_pers_children = Vec::new();
    ext_pers_children.extend(tes4_rec_flags(
        b"ACHR",
        actor_id,
        0x0400,
        &[
            sub(b"NAME", &npc_base.to_le_bytes()),
            sub(b"DATA", &pose_bytes([100.0, 0.0, 0.0])),
        ]
        .concat(),
    ));
    let mut lower_body = [
        sub(b"NAME", &door_base.to_le_bytes()),
        sub(b"XTEL", &xtel_bytes(door_int_lower, [10.0, 0.0, 0.0])),
        sub(b"DATA", &pose_bytes([500.0, 0.0, 0.0])),
    ]
    .concat();
    if lock_lower {
        lower_body.extend(sub(b"XLOC", &xloc_bytes(60, 0)));
    }
    ext_pers_children.extend(tes4_rec_flags(b"REFR", door_lower, 0x0400, &lower_body));
    ext_pers_children.extend(tes4_rec_flags(
        b"REFR",
        door_upper,
        0x0400,
        &[
            sub(b"NAME", &door_base.to_le_bytes()),
            sub(b"XTEL", &xtel_bytes(door_int_upper, [10.0, 0.0, 260.0])),
            sub(b"DATA", &pose_bytes([490.0, 0.0, 290.0])),
        ]
        .concat(),
    ));

    let (pts, edges): (Vec<[f32; 3]>, Vec<(usize, usize)>) = if upper_has_pgrd_stairs {
        (
            vec![
                [100.0, 0.0, 0.0],
                [300.0, 0.0, 0.0],
                [440.0, 0.0, 0.0],
                [440.0, 120.0, 60.0],
                [440.0, 240.0, 120.0],
                [490.0, 240.0, 180.0],
                [490.0, 120.0, 240.0],
                [490.0, 0.0, 290.0],
            ],
            vec![(0, 1), (1, 2), (2, 3), (3, 4), (4, 5), (5, 6), (6, 7)],
        )
    } else {
        (
            vec![[100.0, 0.0, 0.0], [300.0, 0.0, 0.0], [440.0, 0.0, 0.0]],
            vec![(0, 1), (1, 2)],
        )
    };
    let ext_00_children = pgrd_record(base + 40, &pts, &edges);
    let mut wrld_children = Vec::new();
    wrld_children.extend(tes4_rec(b"CELL", cell_ext_pers, &sub(b"DATA", &[0])));
    wrld_children.extend(tes4_grup(
        cell_ext_pers.to_le_bytes(),
        6,
        &tes4_grup(cell_ext_pers.to_le_bytes(), 8, &ext_pers_children),
    ));
    let ext_cell_block = [
        tes4_rec(b"CELL", cell_ext_00, &[sub(b"DATA", &[0]), sub(b"XCLC", &[0u8; 8])].concat()),
        tes4_grup(
            cell_ext_00.to_le_bytes(),
            6,
            &tes4_grup(cell_ext_00.to_le_bytes(), 9, &ext_00_children),
        ),
    ]
    .concat();
    wrld_children.extend(tes4_grup(
        [0, 0, 0, 0],
        4,
        &tes4_grup([0, 0, 0, 0], 5, &ext_cell_block),
    ));
    let mut wrld_group = Vec::new();
    wrld_group.extend(tes4_rec(b"WRLD", world_ext, &sub(b"EDID", &cstr("StackedWorld"))));
    wrld_group.extend(tes4_grup(world_ext.to_le_bytes(), 1, &wrld_children));

    let plugin = tes4_plugin(
        "StackedDoors.esm",
        &[
            (b"PACK", pack),
            (b"NPC_", npc),
            (b"DOOR", door),
            (b"STAT", stat),
            (b"CELL", cell_block),
            (b"WRLD", wrld_group),
        ],
    );
    (
        plugin,
        FormId(actor_id),
        FormId(door_lower),
        FormId(door_upper),
        FormId(world_ext),
        FormId(cell_ext_00),
        FormId(cell_int),
    )
}

#[test]
fn t137b_b298_synthetic_stacked_exterior_portals_reversed_ids_stairs_and_all_unreachable() {
    let schema = load_oblivion_schema();
    // Cases 1 & 2: normal IDs AND reversed FormIDs (unreachable upper has LOWER FormID!)
    for reversed_ids in [false, true] {
        let (plugin, actor, door_lower, door_upper, world_ext, cell_ext_00, cell_int) =
            build_stacked_portal_plugin(if reversed_ids { 0x0042_0000 } else { 0x0041_0000 }, reversed_ids, false, false);
        let plugins = [plugin];
        let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
        let index = fnv_world::WorldIndex::build(&lo, &schema);
        let mut nav = NavGraph::default();
        let grid = PathGrids::load(&lo, &schema, &index, &mut nav);

        let mut sc = ScriptState::over_plugins(&plugins);
        let g = &mut sc.rt.as_mut().unwrap().game;
        g.set_loaded([cell_ext_00].into_iter().collect());

        let mut phys = make_phys();
        // Ground floor + isolated balcony slab at Z=290 (no stairs!)
        assert!(phys.world.add_static_box(1, [300.0, 0.0, -8.0], [320.0, 120.0, 8.0]));
        assert!(phys.world.add_static_box(2, [490.0, 0.0, 282.0], [40.0, 40.0, 8.0]));
        phys.world.update_queries();

        let mut npc = OblivionNpcAiState {
            form_id: actor,
            cell_id: cell_ext_00.0,
            space: Some(Space::World(world_ext.0)),
            pos: [450.0, 0.0, 0.0],
            package_target_cell: Some(cell_int.0),
            package_target_pos: Some([120.0, 0.0, 0.0]),
            ..Default::default()
        };
        let mut frame = ActorDoorFrame::new(g, &mut phys, Space::World(world_ext.0));
        let portals = frame.load_doors(actor, cell_ext_00.0);
        assert_eq!(portals.len(), 2, "both lower and upper doors must be visible before reachability filtering");
        frame.select_package_portal_with_grids(&mut npc, &portals, Some(&grid), &[], None);
        assert_eq!(
            npc.cross_cell_door_ref,
            Some(door_lower),
            "reversed_ids={reversed_ids}: must pick reachable ground door {door_lower:?}, NOT isolated balcony {door_upper:?}"
        );
        // Also verify `verified_exterior_links` rejects the 290u vertical balcony snap!
        assert!(
            !crate::steering::verified_exterior_links(
                Some(&mut phys),
                [450.0, 0.0, 0.0],
                &[[440.0, 0.0, 0.0]],
                [490.0, 0.0, 290.0],
                &[],
                &[],
                None,
            ),
            "verified_exterior_links must reject 290u vertical jump onto isolated balcony"
        );
    }

    // Case 3: Negative control — lower door is locked AND upper door IS stair-connected -> picks upper!
    {
        let (plugin, actor, _door_lower, door_upper, world_ext, cell_ext_00, cell_int) =
            build_stacked_portal_plugin(0x0043_0000, false, true, true);
        let plugins = [plugin];
        let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
        let index = fnv_world::WorldIndex::build(&lo, &schema);
        let mut nav = NavGraph::default();
        let grid = PathGrids::load(&lo, &schema, &index, &mut nav);

        let mut sc = ScriptState::over_plugins(&plugins);
        let g = &mut sc.rt.as_mut().unwrap().game;
        g.set_loaded([cell_ext_00].into_iter().collect());

        let mut phys = make_phys();
        assert!(phys.world.add_static_box(1, [300.0, 0.0, -8.0], [320.0, 120.0, 8.0]));
        assert!(phys.world.add_static_box(2, [490.0, 0.0, 282.0], [40.0, 40.0, 8.0]));
        phys.world.update_queries();

        let mut npc = OblivionNpcAiState {
            form_id: actor,
            cell_id: cell_ext_00.0,
            space: Some(Space::World(world_ext.0)),
            pos: [450.0, 0.0, 0.0],
            package_target_cell: Some(cell_int.0),
            package_target_pos: Some([120.0, 0.0, 0.0]),
            ..Default::default()
        };
        let mut frame = ActorDoorFrame::new(g, &mut phys, Space::World(world_ext.0));
        let portals = frame.load_doors(actor, cell_ext_00.0);
        assert_eq!(portals.len(), 1);
        frame.select_package_portal_with_grids(&mut npc, &portals, Some(&grid), &[], None);
        assert_eq!(
            npc.cross_cell_door_ref,
            Some(door_upper),
            "when lower door is locked and upper door is stair-connected, must select upper door"
        );
    }

    // Case 3b: Physics-only ramp to upper door (NO PGRD stairs, lower door locked) -> picks upper!
    {
        let (plugin, actor, _door_lower, door_upper, world_ext, cell_ext_00, cell_int) =
            build_stacked_portal_plugin(0x0045_0000, false, true, false);
        let plugins = [plugin];
        let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
        let index = fnv_world::WorldIndex::build(&lo, &schema);
        let mut nav = NavGraph::default();
        let grid = PathGrids::load(&lo, &schema, &index, &mut nav);

        let mut sc = ScriptState::over_plugins(&plugins);
        let g = &mut sc.rt.as_mut().unwrap().game;
        g.set_loaded([cell_ext_00].into_iter().collect());

        let mut phys = make_phys();
        // Ground floor + continuous walkable ramp (~29 degrees) from x=-10 (z=0) up to balcony x=490 (z=290)!
        assert!(phys.world.add_static_box(1, [-150.0, 0.0, -8.0], [160.0, 120.0, 8.0]));
        add_sloped_ramp(&mut phys, 2, -10.0, 0.0, 490.0, 290.0, 90.0);
        assert!(phys.world.add_static_box(3, [510.0, 0.0, 282.0], [40.0, 90.0, 8.0]));
        phys.world.update_queries();

        let mut npc = OblivionNpcAiState {
            form_id: actor,
            cell_id: cell_ext_00.0,
            space: Some(Space::World(world_ext.0)),
            pos: [-10.0, 0.0, 0.0],
            package_target_cell: Some(cell_int.0),
            package_target_pos: Some([120.0, 0.0, 0.0]),
            ..Default::default()
        };
        let mut frame = ActorDoorFrame::new(g, &mut phys, Space::World(world_ext.0));
        let portals = frame.load_doors(actor, cell_ext_00.0);
        assert_eq!(portals.len(), 1);
        frame.select_package_portal_with_grids(&mut npc, &portals, Some(&grid), &[], None);
        assert_eq!(
            npc.cross_cell_door_ref,
            Some(door_upper),
            "physics-only walkable ramp to upper door must select upper door when lower is locked"
        );
    }

    // Case 4: Negative control — ALL portals locked or unreachable -> honest None, zero teleport bypass!
    {
        let (plugin, actor, _door_lower, _door_upper, world_ext, cell_ext_00, cell_int) =
            build_stacked_portal_plugin(0x0044_0000, false, true, false);
        let plugins = [plugin];
        let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
        let index = fnv_world::WorldIndex::build(&lo, &schema);
        let mut nav = NavGraph::default();
        let grid = PathGrids::load(&lo, &schema, &index, &mut nav);

        let mut sc = ScriptState::over_plugins(&plugins);
        let g = &mut sc.rt.as_mut().unwrap().game;
        g.set_loaded([cell_ext_00].into_iter().collect());

        let mut phys = make_phys();
        assert!(phys.world.add_static_box(1, [300.0, 0.0, -8.0], [320.0, 120.0, 8.0]));
        assert!(phys.world.add_static_box(2, [490.0, 0.0, 282.0], [40.0, 40.0, 8.0]));
        phys.world.update_queries();

        let mut npc = OblivionNpcAiState {
            form_id: actor,
            cell_id: cell_ext_00.0,
            space: Some(Space::World(world_ext.0)),
            pos: [450.0, 0.0, 0.0],
            package_target_cell: Some(cell_int.0),
            package_target_pos: Some([120.0, 0.0, 0.0]),
            ..Default::default()
        };
        let mut frame = ActorDoorFrame::new(g, &mut phys, Space::World(world_ext.0));
        let portals = frame.load_doors(actor, cell_ext_00.0);
        assert_eq!(portals.len(), 1);
        frame.select_package_portal_with_grids(&mut npc, &portals, Some(&grid), &[], None);
        assert_eq!(
            npc.cross_cell_door_ref,
            None,
            "when all portals are locked or isolated/unreachable, selection must fail honestly with None"
        );
    }
}

#[test]
fn t137b_b298_installed_anvil_benirus_manor_selects_front_door_over_balcony() {
    with_installed_oblivion(|mut g, grid, _nav| {
        let velwyn = FormId(0x0000_3A98); // VelwynBenirusRef
        let anvil_world = Space::World(0x0001_C31A);
        let anvil_ext04 = FormId(0x0000_AC09);
        let manor_haunted = FormId(0x0001_D35F);
        let front_door = FormId(0x0001_496F);
        let balcony_door = FormId(0x0001_4970);
        let manor_goal = [-51.6, -413.3, 17.9]; // MS02BenirusManorWaitFollow

        g.set_loaded([anvil_ext04].into_iter().collect());
        // Unlock front door for the escort approach check (MS02 unlocks manor via Velwyn/player)
        let _ = g.world.unlock(front_door);
        let _ = g.world.unlock(balcony_door);

        let mut phys = make_phys();
        // Ground street pad beneath front door (-185075, -30808, 297.3) and Velwyn (-185085, -30808, 303.3)
        assert!(phys.world.add_static_box(1, [-185100.0, -30810.0, 289.0], [160.0, 120.0, 8.0]));
        // Isolated 2nd-floor balcony slab directly overhead at Z=594.1 (no stairs!)
        assert!(phys.world.add_static_box(2, [-185058.5, -30803.5, 586.0], [45.0, 45.0, 8.0]));
        phys.world.update_queries();

        let mut npc = OblivionNpcAiState {
            form_id: velwyn,
            cell_id: anvil_ext04.0,
            space: Some(anvil_world),
            pos: [-185085.0, -30808.0, 303.3],
            package_target_cell: Some(manor_haunted.0),
            package_target_pos: Some(manor_goal),
            ..Default::default()
        };
        let mut frame = ActorDoorFrame::new(&g, &mut phys, anvil_world);
        let portals = frame.load_doors(velwyn, anvil_ext04.0);
        assert!(
            portals.iter().any(|p| p.door_ref == front_door)
                && portals.iter().any(|p| p.door_ref == balcony_door),
            "both Benirus Manor front (0x1496F) and balcony (0x14970) doors must be loaded"
        );
        frame.select_package_portal_with_grids(&mut npc, &portals, Some(&grid), &[], None);
        assert_eq!(
            npc.cross_cell_door_ref,
            Some(front_door),
            "VelwynBenirusRef must select ground front door 0x0001496F, NOT unreachable balcony 0x00014970"
        );
        drop(frame);

        // Negative control: lock front door -> only unreachable balcony remains -> honest None!
        g.world.lock(front_door, Some(80)).unwrap();
        let mut frame2 = ActorDoorFrame::new(&g, &mut phys, anvil_world);
        let portals2 = frame2.load_doors(velwyn, anvil_ext04.0);
        npc.cross_cell_door_ref = None;
        frame2.select_package_portal_with_grids(&mut npc, &portals2, Some(&grid), &[], None);
        assert_eq!(
            npc.cross_cell_door_ref,
            None,
            "with front door locked and balcony isolated overhead, portal selection must return None"
        );
    });
}

#[allow(clippy::too_many_arguments)]
fn build_migration_plugin(
    base: u32,
    title: &str,
    give_key: bool,
    door_calls_activate: bool,
    enable_parent_disabled: bool,
    reverse_direction: bool,
) -> fnv_esm::Plugin {
    let npc_base = base + 1;
    let key_base = base + 2;
    let door_plain = base + 3;
    let door_scripted = base + 4;
    let scpt_door = base + 5;
    let stat_base = base + 6;
    let pkg_migrate = base + 7;
    let actor_id = base + 10;
    let parent_ref = base + 11;
    let door_a_to_b = base + 12;
    let door_b_to_a = base + 13;
    let door_b_to_w = base + 14;
    let door_w_to_b = base + 15;
    let dest_marker = base + 16;
    let cell_a = base + 20;
    let cell_b = base + 21;
    let world_w = base + 30;
    let cell_w_pers = base + 31;
    let cell_w_00 = base + 32;

    let mut pkdt = [0u8; 8];
    pkdt[4] = 5; // Wander
    let mut pldt = [0u8; 12];
    pldt[4..8].copy_from_slice(&dest_marker.to_le_bytes());
    pldt[8..12].copy_from_slice(&400i32.to_le_bytes());
    let psdt = [255u8, 255, 0, 255, 0, 0, 0, 0];
    let pack = tes4_rec(
        b"PACK",
        pkg_migrate,
        &[sub(b"PKDT", &pkdt), sub(b"PLDT", &pldt), sub(b"PSDT", &psdt)].concat(),
    );

    let key = tes4_rec(b"KEYM", key_base, &sub(b"FULL", &cstr("Manor Key")));
    let mut npc_body = [
        sub(b"EDID", &cstr(&format!("{title}Resident"))),
        sub(b"FULL", &cstr(title)),
        sub(b"PKID", &pkg_migrate.to_le_bytes()),
    ]
    .concat();
    if give_key {
        let mut cnto = [0u8; 8];
        cnto[0..4].copy_from_slice(&key_base.to_le_bytes());
        cnto[4..8].copy_from_slice(&1i32.to_le_bytes());
        npc_body.extend(sub(b"CNTO", &cnto));
    }
    let npc = tes4_rec(b"NPC_", npc_base, &npc_body);
    let door_p = tes4_rec(b"DOOR", door_plain, &sub(b"FULL", &cstr("Upper Door")));
    let door_s = tes4_rec(
        b"DOOR",
        door_scripted,
        &[
            sub(b"FULL", &cstr("Front Door")),
            sub(b"SCRI", &scpt_door.to_le_bytes()),
        ]
        .concat(),
    );
    let scpt = scpt_on_activate(scpt_door, door_calls_activate);
    let stat = tes4_rec(b"STAT", stat_base, &sub(b"FULL", &cstr("Meeting Marker")));

    let mut actor_body = [
        sub(b"NAME", &npc_base.to_le_bytes()),
        sub(b"DATA", &pose_bytes([0.0, 0.0, 0.0])),
    ]
    .concat();
    if enable_parent_disabled {
        let mut xesp = [0u8; 8];
        xesp[0..4].copy_from_slice(&parent_ref.to_le_bytes());
        actor_body.extend(sub(b"XESP", &xesp));
    }
    let actor_rec = tes4_rec_flags(b"ACHR", actor_id, 0x0400, &actor_body);
    let marker_rec = tes4_rec_flags(
        b"REFR",
        dest_marker,
        0x0400,
        &[
            sub(b"NAME", &stat_base.to_le_bytes()),
            sub(b"DATA", &pose_bytes([400.0, 0.0, 0.0])),
        ]
        .concat(),
    );

    // Interior A: locked door with `key_base` into Interior B
    let mut a_children = Vec::new();
    if enable_parent_disabled {
        a_children.extend(tes4_rec_flags(
            b"REFR",
            parent_ref,
            0x0C00, // Persistent + INITIALLY_DISABLED
            &[
                sub(b"NAME", &stat_base.to_le_bytes()),
                sub(b"DATA", &pose_bytes([50.0, 0.0, 0.0])),
            ]
            .concat(),
        ));
    }
    if !reverse_direction {
        a_children.extend(actor_rec.clone());
    } else {
        a_children.extend(marker_rec.clone());
    }
    a_children.extend(tes4_rec_flags(
        b"REFR",
        door_a_to_b,
        0x0400,
        &[
            sub(b"NAME", &door_plain.to_le_bytes()),
            sub(b"XTEL", &xtel_bytes(door_b_to_a, [0.0, 0.0, 0.0])),
            sub(b"XLOC", &xloc_bytes(80, key_base)),
            sub(b"DATA", &pose_bytes([200.0, 0.0, 0.0])),
        ]
        .concat(),
    ));
    a_children.extend(pgrd_record(
        base + 40,
        &[[0.0, 0.0, 0.0], [200.0, 0.0, 0.0], [400.0, 0.0, 0.0]],
        &[(0, 1), (1, 2)],
    ));

    // Interior B: scripted OnActivate door into World W
    let mut b_children = Vec::new();
    b_children.extend(tes4_rec_flags(
        b"REFR",
        door_b_to_a,
        0x0400,
        &[
            sub(b"NAME", &door_plain.to_le_bytes()),
            sub(b"XTEL", &xtel_bytes(door_a_to_b, [200.0, 0.0, 0.0])),
            sub(b"DATA", &pose_bytes([0.0, 0.0, 0.0])),
        ]
        .concat(),
    ));
    b_children.extend(tes4_rec_flags(
        b"REFR",
        door_b_to_w,
        0x0400,
        &[
            sub(b"NAME", &door_scripted.to_le_bytes()),
            sub(b"XTEL", &xtel_bytes(door_w_to_b, [100.0, 0.0, 0.0])),
            sub(b"XLOC", &xloc_bytes(60, key_base)),
            sub(b"DATA", &pose_bytes([200.0, 0.0, 0.0])),
        ]
        .concat(),
    ));
    b_children.extend(pgrd_record(
        base + 41,
        &[[0.0, 0.0, 0.0], [200.0, 0.0, 0.0]],
        &[(0, 1)],
    ));

    let mut cell_block = Vec::new();
    for (cid, edid, kids) in [
        (cell_a, "ManorUpper", a_children),
        (cell_b, "ManorFoyer", b_children),
    ] {
        cell_block.extend(tes4_rec(
            b"CELL",
            cid,
            &[sub(b"EDID", &cstr(edid)), sub(b"DATA", &[1])].concat(),
        ));
        cell_block.extend(tes4_grup(
            cid.to_le_bytes(),
            6,
            &tes4_grup(cid.to_le_bytes(), 8, &kids),
        ));
    }

    // Exterior World W
    let mut w_pers_children = Vec::new();
    w_pers_children.extend(tes4_rec_flags(
        b"REFR",
        door_w_to_b,
        0x0400,
        &[
            sub(b"NAME", &door_plain.to_le_bytes()),
            sub(b"XTEL", &xtel_bytes(door_b_to_w, [200.0, 0.0, 0.0])),
            sub(b"DATA", &pose_bytes([100.0, 0.0, 0.0])),
        ]
        .concat(),
    ));
    if !reverse_direction {
        w_pers_children.extend(marker_rec);
    } else {
        w_pers_children.extend(actor_rec);
    }
    let w_00_children = pgrd_record(
        base + 42,
        &[[0.0, 0.0, 0.0], [100.0, 0.0, 0.0], [400.0, 0.0, 0.0]],
        &[(0, 1), (1, 2)],
    );
    let mut wrld_children = Vec::new();
    wrld_children.extend(tes4_rec(b"CELL", cell_w_pers, &sub(b"DATA", &[0])));
    wrld_children.extend(tes4_grup(
        cell_w_pers.to_le_bytes(),
        6,
        &tes4_grup(cell_w_pers.to_le_bytes(), 8, &w_pers_children),
    ));
    let ext_cell_block = [
        tes4_rec(b"CELL", cell_w_00, &[sub(b"DATA", &[0]), sub(b"XCLC", &[0u8; 8])].concat()),
        tes4_grup(
            cell_w_00.to_le_bytes(),
            6,
            &tes4_grup(cell_w_00.to_le_bytes(), 9, &w_00_children),
        ),
    ]
    .concat();
    wrld_children.extend(tes4_grup(
        [0, 0, 0, 0],
        4,
        &tes4_grup([0, 0, 0, 0], 5, &ext_cell_block),
    ));
    let mut wrld_group = Vec::new();
    wrld_group.extend(tes4_rec(b"WRLD", world_w, &sub(b"EDID", &cstr("MigrateWorld"))));
    wrld_group.extend(tes4_grup(world_w.to_le_bytes(), 1, &wrld_children));

    tes4_plugin(
        "MigrationTest.esm",
        &[
            (b"SCPT", scpt),
            (b"KEYM", key),
            (b"PACK", pack),
            (b"NPC_", npc),
            (b"DOOR", [door_p, door_s].concat()),
            (b"STAT", stat),
            (b"CELL", cell_block),
            (b"WRLD", wrld_group),
        ],
    )
}

#[test]
fn t137b_b299_synthetic_interior_resident_migration_controls_and_cold_reload() {
    use fnv_game::snapshot_serde::{snapshot_from_slice, snapshot_to_vec};
    let schema = load_oblivion_schema();

    // 1. Positive (Interior -> Exterior) + Cold Save/Reload (no duplicate/teleport loop)
    //    AND Reverse (Exterior -> Interior), with remapped IDs & translated titles!
    for (base, title, reverse) in [
        (0x0051_0000u32, "Scholar", false),
        (0x0052_0000u32, "Erudito", true),
    ] {
        let plugin = build_migration_plugin(base, title, true, true, false, reverse);
        let plugins = [plugin];
        let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
        let index = fnv_world::WorldIndex::build(&lo, &schema);
        let mut nav = NavGraph::default();
        let grid = PathGrids::load(&lo, &schema, &index, &mut nav);

        let mut sc = ScriptState::over_plugins(&plugins);
        let g = &mut sc.rt.as_mut().unwrap().game;
        g.cfg.package_interval = Some(1.0);

        let actor = FormId(base + 10);
        let pkg = FormId(base + 7);
        let cell_a = FormId(base + 20);
        let cell_w_00 = FormId(base + 32);
        let (origin_cell, dest_cell) = if reverse {
            (cell_w_00, cell_a)
        } else {
            (cell_a, cell_w_00)
        };

        // Negative control: destination NOT loaded -> stays put!
        g.set_loaded([FormId(base + 21)].into_iter().collect());
        assert!(
            crate::resident_schedule::place_bound_resident(g, &grid, &nav, actor).is_none(),
            "{title}: unloaded destination must NOT relocate resident"
        );
        assert_eq!(g.cell_of(actor), Some(origin_cell));

        // Load destination cell -> migrates across keyed door + OnActivate(Activate) door!
        g.set_loaded([dest_cell].into_iter().collect());
        let placed = crate::resident_schedule::place_bound_resident(g, &grid, &nav, actor)
            .expect("authorized resident must migrate into loaded destination cell");
        assert_eq!(placed.package, pkg);
        assert_eq!(placed.to_cell, dest_cell);
        assert_eq!(placed.hops, 2);
        assert_eq!(g.cell_of(actor), Some(dest_cell));
        assert_eq!(g.asked_package(actor), Some(pkg));

        // Cold save/reload persistence: stays at migrated position, second call is a no-op!
        let snap = snapshot_from_slice(&snapshot_to_vec(&g.snapshot()).unwrap()).unwrap();
        let world_r = fnv_sim::World::restore(g.world.forms, g.world.placed, &snap.sim).unwrap();
        let mut restored = fnv_game::Game::restore(g.data, world_r, g.cfg, &snap).unwrap();
        restored.set_loaded([dest_cell].into_iter().collect());
        assert_eq!(restored.cell_of(actor), Some(dest_cell));
        assert_eq!(restored.asked_package(actor), Some(pkg));
        assert!(
            crate::resident_schedule::place_bound_resident(&mut restored, &grid, &nav, actor).is_none(),
            "already-loaded migrated resident must NOT re-teleport on cold reload"
        );
    }

    // 2. Negative controls: locked exit (no key), script-refused door (no Activate),
    //    XESP enable-parent disabled, direct disabled, dead!
    for (label, give_key, calls_act, xesp_dis, direct_dis, kill) in [
        ("locked_no_key", false, true, false, false, false),
        ("script_refused_door", true, false, false, false, false),
        ("xesp_parent_disabled", true, true, true, false, false),
        ("direct_disabled", true, true, false, true, false),
        ("dead_actor", true, true, false, false, true),
    ] {
        let base = 0x0055_0000;
        let plugin = build_migration_plugin(base, label, give_key, calls_act, xesp_dis, false);
        let plugins = [plugin];
        let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
        let index = fnv_world::WorldIndex::build(&lo, &schema);
        let mut nav = NavGraph::default();
        let grid = PathGrids::load(&lo, &schema, &index, &mut nav);

        let mut sc = ScriptState::over_plugins(&plugins);
        let g = &mut sc.rt.as_mut().unwrap().game;
        g.cfg.package_interval = Some(1.0);
        let actor = FormId(base + 10);
        let cell_a = FormId(base + 20);
        let cell_w_00 = FormId(base + 32);
        if direct_dis {
            g.world.set_enabled(actor, false).unwrap();
        }
        if kill {
            g.extra.entry(actor).or_default().dead = true;
        }
        g.set_loaded([cell_w_00].into_iter().collect());
        assert!(
            crate::resident_schedule::place_bound_resident(g, &grid, &nav, actor).is_none(),
            "negative control '{label}' must keep resident in origin interior"
        );
        assert_eq!(g.cell_of(actor), Some(cell_a));
    }
}

#[test]
fn t137b_b299_installed_umbacano_interior_migration_to_nenalata() {
    use fnv_game::snapshot_serde::{snapshot_from_slice, snapshot_to_vec};
    with_installed_oblivion(|mut g, grid, nav| {
        let umbacano = FormId(0x0002_B445); // UmbacanoRef
        let ms27 = FormId(0x0002_E5BE);
        let ms27_wait = FormId(0x000A_6586); // MS27WaitAtNenalata
        let ms21_place = FormId(0x000C_5070); // MS21UmbacanoPlaceStatues (MUST_COMPLETE, disabled PLDT)
        let manor_upstairs = FormId(0x0002_B438);
        let nenalata_ext = FormId(0x0000_65CB);

        // Set MS27 stage 60 & MS27.meetNenalata = 19.0 while GameDaysPassed = 20.76
        g.start_quest(ms27);
        g.set_stage(ms27, 60);
        let q_script = g.data.quests[&ms27].script.unwrap();
        let u = g.data.script(q_script).unwrap();
        let meet_idx = u
            .unit
            .variables
            .iter()
            .find(|v| v.name.eq_ignore_ascii_case("meetNenalata"))
            .expect("MS27.meetNenalata")
            .index as u16;
        g.store(
            fnv_game::InstKey::Quest { quest: ms27 },
            Some(q_script),
            meet_idx,
            fnv_script::vm::Value::Num(19.0),
            "MS27",
            false,
        );
        let days_id = g.world.forms.global_by_edid("GameDaysPassed").unwrap().0;
        g.world.set_global(days_id, 20.76).unwrap();

        // Negative control 1: destination NenalataExterior NOT loaded -> Umbacano stays upstairs.
        g.set_loaded([FormId(0x0002_B19D)].into_iter().collect());
        assert!(
            crate::resident_schedule::place_bound_resident(&mut g, &grid, &nav, umbacano).is_none(),
            "UmbacanoRef must stay put while NenalataExterior is not loaded"
        );
        assert_eq!(g.cell_of(umbacano), Some(manor_upstairs));

        // Positive 1: Saved in ICTalosPlazaUmbacanoManorUpstairs with MS27WaitAtNenalata ready
        //             (traverses keyed 0x2B444 + scripted OnActivate/Activate 0x2B1A5 -> Talos -> Tamriel!).
        g.set_loaded([nenalata_ext].into_iter().collect());
        let placed = crate::resident_schedule::place_bound_resident(&mut g, &grid, &nav, umbacano)
            .expect("UmbacanoRef must migrate from Interior(0x2B438) to loaded NenalataExterior");
        assert_eq!(placed.package, ms27_wait);
        assert_eq!(placed.to_cell, nenalata_ext);
        assert!(placed.hops >= 3, "must traverse interior->manor->district->Tamriel portals");
        assert_eq!(g.cell_of(umbacano), Some(nenalata_ext));
        assert_eq!(g.asked_package(umbacano), Some(ms27_wait));

        // Cold save/reload persistence: stays at NenalataExterior, second call returns None!
        let snap = snapshot_from_slice(&snapshot_to_vec(&g.snapshot()).unwrap()).unwrap();
        let world_r = fnv_sim::World::restore(g.world.forms, g.world.placed, &snap.sim).unwrap();
        let mut restored = fnv_game::Game::restore(g.data, world_r, g.cfg, &snap).unwrap();
        restored.set_loaded([nenalata_ext].into_iter().collect());
        assert_eq!(restored.cell_of(umbacano), Some(nenalata_ext));
        assert_eq!(restored.asked_package(umbacano), Some(ms27_wait));
        assert!(
            crate::resident_schedule::place_bound_resident(&mut restored, &grid, &nav, umbacano).is_none(),
            "cold-reloaded UmbacanoRef at NenalataExterior must not duplicate or re-teleport"
        );

        // Positive 2: Pre-fix save condition where UmbacanoRef was holding unfinished
        //             MS21UmbacanoPlaceStatues (MUST_COMPLETE, PLDT = initially-disabled MS21Statue8):
        //             completes in-room statue placement legitimately and migrates to NenalataExterior!
        g.set_actor_place(umbacano, Some(manor_upstairs), [-24.0, -335.0, 44.0], 0.0).unwrap();
        {
            let e = g.extra.entry(umbacano).or_default();
            e.current_package = Some(ms21_place);
            e.package_goal_met = false;
            e.package_reached = false;
            e.package_relocated = false;
        }
        let placed_from_hold =
            crate::resident_schedule::place_bound_resident(&mut g, &grid, &nav, umbacano)
                .expect("UmbacanoRef holding in-room MS21UmbacanoPlaceStatues must finish it and migrate");
        assert_eq!(placed_from_hold.package, ms27_wait);
        assert_eq!(g.cell_of(umbacano), Some(nenalata_ext));
        assert_eq!(g.asked_package(umbacano), Some(ms27_wait));

        // Negative control 2: MS27.meetNenalata >= GameDaysPassed (conditions false) -> stays put!
        g.set_actor_place(umbacano, Some(manor_upstairs), [-24.0, -335.0, 44.0], 0.0).unwrap();
        g.store(
            fnv_game::InstKey::Quest { quest: ms27 },
            Some(q_script),
            meet_idx,
            fnv_script::vm::Value::Num(25.0),
            "MS27",
            false,
        );
        g.extra.entry(umbacano).or_default().current_package = None;
        assert!(
            crate::resident_schedule::place_bound_resident(&mut g, &grid, &nav, umbacano).is_none(),
            "UmbacanoRef must stay upstairs when MS27WaitAtNenalata condition is false"
        );
        assert_eq!(g.cell_of(umbacano), Some(manor_upstairs));
    });
}

// ---------------------------------------------------------------------------
// T137B Cycle-2 Audit Counterexample Regressions (H1..H6 + M1)
// ---------------------------------------------------------------------------

struct TestScriptEnv(Vec<(&'static str, u32, [u8; 4])>);
impl fnv_script::compile::Env for TestScriptEnv {
    fn form(&self, name: &str) -> Option<fnv_script::compile::FormInfo> {
        self.0
            .iter()
            .find(|(k, _, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, id, sig)| fnv_script::compile::FormInfo {
                form: *id,
                sig: *sig,
            })
    }
    fn info(&self, id: u32) -> Option<fnv_script::compile::FormInfo> {
        self.0
            .iter()
            .find(|(_, fid, _)| *fid == id)
            .map(|(_, fid, sig)| fnv_script::compile::FormInfo {
                form: *fid,
                sig: *sig,
            })
    }
    fn editor_id(&self, id: u32) -> Option<String> {
        self.0
            .iter()
            .find(|(_, fid, _)| *fid == id)
            .map(|(k, _, _)| (*k).to_string())
    }
    fn local_form(&self, _: u32) -> Option<u32> {
        None
    }
    fn script_vars(&self, _: u32) -> Option<Vec<fnv_script::VarDecl>> {
        None
    }
}

fn make_glob(id: u32, edid: &str, val: f32) -> Vec<u8> {
    tes4_rec(
        b"GLOB",
        id,
        &[
            sub(b"EDID", &cstr(edid)),
            sub(b"FNAM", b"f"),
            sub(b"FLTV", &val.to_le_bytes()),
        ]
        .concat(),
    )
}

fn compile_scpt(
    id: u32,
    edid: &str,
    src: &str,
    forms: &[(&'static str, u32, [u8; 4])],
) -> Vec<u8> {
    let fn_table = fnv_script::FunctionTable::oblivion_builtin().unwrap();
    let env = TestScriptEnv(forms.to_vec());
    let compiled = fnv_script::compile::compile(src, &fn_table, &env, None);
    assert!(
        compiled.errors().next().is_none(),
        "script {edid} compile errors: {:?}",
        compiled.diags
    );
    let mut schr = [0u8; 20];
    schr[4..8].copy_from_slice(&(compiled.refs.len() as u32).to_le_bytes());
    schr[8..12].copy_from_slice(&(compiled.bytes.len() as u32).to_le_bytes());
    schr[12..16].copy_from_slice(&(compiled.variables.len() as u32).to_le_bytes());
    let mut body = Vec::new();
    body.extend(sub(b"EDID", &cstr(edid)));
    body.extend(sub(b"SCHR", &schr));
    body.extend(sub(b"SCDA", &compiled.bytes));
    body.extend(sub(b"SCTX", src.as_bytes()));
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
    tes4_rec(b"SCPT", id, &body)
}

#[test]
fn t137b_c2_h1_zero_speculative_onactivate_scripts_across_followers_unspawned_walk_and_bound() {
    let schema = load_oblivion_schema();
    let b = 0x0061_0000u32;
    let glob_unused = b + 1;
    let glob_used = b + 2;
    let scpt_unused = b + 3;
    let scpt_used = b + 4;
    let door_base_unused = b + 5;
    let door_base_used = b + 6;
    let door_base_plain = b + 7;
    let stat_base = b + 8;
    let npc_base = b + 9;
    let pkg_escort = b + 10;
    let pkg_travel = b + 11;
    let actor = b + 12;

    // Cells: A (origin) -> DeadEnd (via scripted door_unused, LOWER FormID!)
    //                  -> B (via scripted door_used, HIGHER FormID!)
    //                  -> C (unreachable room, no doors into C)
    let cell_a = b + 20;
    let cell_dead = b + 21;
    let cell_b = b + 22;
    let cell_c = b + 23;
    let door_a_dead = b + 30; // LOWER ID -> visited first if BFS isn't pure!
    let door_dead_a = b + 31;
    let door_a_b = b + 32;
    let door_b_a = b + 33;
    let marker_b = b + 34;

    let globs = [
        make_glob(glob_unused, "UnusedDoorHits", 0.0),
        make_glob(glob_used, "UsedDoorHits", 0.0),
    ]
    .concat();
    let scpts = [
        compile_scpt(
            scpt_unused,
            "UnusedDoorScpt",
            "scn UnusedDoorScpt\nbegin onActivate\nset UnusedDoorHits to UnusedDoorHits + 1\nactivate\nend\n",
            &[("UnusedDoorHits", glob_unused, *b"GLOB")],
        ),
        compile_scpt(
            scpt_used,
            "UsedDoorScpt",
            "scn UsedDoorScpt\nbegin onActivate\nset UsedDoorHits to UsedDoorHits + 1\nactivate\nend\n",
            &[("UsedDoorHits", glob_used, *b"GLOB")],
        ),
    ]
    .concat();
    let doors_rec = [
        tes4_rec(
            b"DOOR",
            door_base_unused,
            &[
                sub(b"EDID", &cstr("UnusedScriptDoor")),
                sub(b"SCRI", &scpt_unused.to_le_bytes()),
            ]
            .concat(),
        ),
        tes4_rec(
            b"DOOR",
            door_base_used,
            &[
                sub(b"EDID", &cstr("UsedScriptDoor")),
                sub(b"SCRI", &scpt_used.to_le_bytes()),
            ]
            .concat(),
        ),
        tes4_rec(b"DOOR", door_base_plain, &sub(b"EDID", &cstr("PlainDoor"))),
    ]
    .concat();
    let stat = tes4_rec(b"STAT", stat_base, &sub(b"EDID", &cstr("H1Marker")));

    let mut pkdt_escort = [0u8; 8];
    pkdt_escort[4] = 2; // Escort
    let mut pldt_b = [0u8; 12];
    pldt_b[4..8].copy_from_slice(&marker_b.to_le_bytes());
    pldt_b[8..12].copy_from_slice(&64i32.to_le_bytes());
    let mut ptdt_player = [0u8; 12];
    ptdt_player[4..8].copy_from_slice(&FormId::PLAYER_REF.0.to_le_bytes());
    ptdt_player[8..12].copy_from_slice(&200i32.to_le_bytes());
    let mut pkdt_travel = [0u8; 8];
    pkdt_travel[4] = 6; // Travel
    let packs = [
        tes4_rec(
            b"PACK",
            pkg_escort,
            &[
                sub(b"EDID", &cstr("H1Escort")),
                sub(b"PKDT", &pkdt_escort),
                sub(b"PLDT", &pldt_b),
                sub(b"PTDT", &ptdt_player),
            ]
            .concat(),
        ),
        tes4_rec(
            b"PACK",
            pkg_travel,
            &[
                sub(b"EDID", &cstr("H1Travel")),
                sub(b"PKDT", &pkdt_travel),
                sub(b"PLDT", &pldt_b),
            ]
            .concat(),
        ),
    ]
    .concat();
    let npc = tes4_rec(
        b"NPC_",
        npc_base,
        &[
            sub(b"EDID", &cstr("H1Npc")),
            sub(b"PKID", &pkg_escort.to_le_bytes()),
        ]
        .concat(),
    );

    let mut a_kids = Vec::new();
    a_kids.extend(tes4_rec_flags(
        b"ACHR",
        actor,
        0x0400,
        &[
            sub(b"NAME", &npc_base.to_le_bytes()),
            sub(b"DATA", &pose_bytes([0.0, 0.0, 0.0])),
        ]
        .concat(),
    ));
    a_kids.extend(tes4_rec_flags(
        b"REFR",
        door_a_dead,
        0x0400,
        &[
            sub(b"NAME", &door_base_unused.to_le_bytes()),
            sub(b"XTEL", &xtel_bytes(door_dead_a, [0.0, 0.0, 0.0])),
            sub(b"DATA", &pose_bytes([50.0, 100.0, 0.0])),
        ]
        .concat(),
    ));
    a_kids.extend(tes4_rec_flags(
        b"REFR",
        door_a_b,
        0x0400,
        &[
            sub(b"NAME", &door_base_used.to_le_bytes()),
            sub(b"XTEL", &xtel_bytes(door_b_a, [0.0, 0.0, 0.0])),
            sub(b"DATA", &pose_bytes([400.0, 0.0, 0.0])),
        ]
        .concat(),
    ));
    a_kids.extend(pgrd_record(
        b + 40,
        &[[0.0, 0.0, 0.0], [200.0, 0.0, 0.0], [400.0, 0.0, 0.0]],
        &[(0, 1), (1, 2)],
    ));

    let dead_kids = [
        tes4_rec_flags(
            b"REFR",
            door_dead_a,
            0x0400,
            &[
                sub(b"NAME", &door_base_plain.to_le_bytes()),
                sub(b"XTEL", &xtel_bytes(door_a_dead, [50.0, 100.0, 0.0])),
                sub(b"DATA", &pose_bytes([0.0, 0.0, 0.0])),
            ]
            .concat(),
        ),
        pgrd_record(b + 41, &[[0.0, 0.0, 0.0], [50.0, 0.0, 0.0]], &[(0, 1)]),
    ]
    .concat();

    let b_kids = [
        tes4_rec_flags(
            b"REFR",
            door_b_a,
            0x0400,
            &[
                sub(b"NAME", &door_base_plain.to_le_bytes()),
                sub(b"XTEL", &xtel_bytes(door_a_b, [400.0, 0.0, 0.0])),
                sub(b"DATA", &pose_bytes([0.0, 0.0, 0.0])),
            ]
            .concat(),
        ),
        tes4_rec_flags(
            b"REFR",
            marker_b,
            0x0400,
            &[
                sub(b"NAME", &stat_base.to_le_bytes()),
                sub(b"DATA", &pose_bytes([120.0, 0.0, 0.0])),
            ]
            .concat(),
        ),
        pgrd_record(b + 42, &[[0.0, 0.0, 0.0], [120.0, 0.0, 0.0]], &[(0, 1)]),
    ]
    .concat();

    let c_kids = pgrd_record(b + 43, &[[0.0, 0.0, 0.0], [100.0, 0.0, 0.0]], &[(0, 1)]);

    let mut cells = Vec::new();
    for (cid, edid, kids) in [
        (cell_a, "H1CellA", a_kids),
        (cell_dead, "H1DeadEnd", dead_kids),
        (cell_b, "H1CellB", b_kids),
        (cell_c, "H1CellC", c_kids),
    ] {
        cells.extend(tes4_rec(
            b"CELL",
            cid,
            &[sub(b"EDID", &cstr(edid)), sub(b"DATA", &[1])].concat(),
        ));
        cells.extend(tes4_grup(
            cid.to_le_bytes(),
            6,
            &tes4_grup(cid.to_le_bytes(), 8, &kids),
        ));
    }

    let plugin = tes4_plugin(
        "H1SpeculativeTest.esm",
        &[
            (b"GLOB", globs),
            (b"SCPT", scpts),
            (b"PACK", packs),
            (b"NPC_", npc),
            (b"DOOR", doors_rec),
            (b"STAT", stat),
            (b"CELL", cells),
        ],
    );
    let plugins = [plugin];
    let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
    let index = fnv_world::WorldIndex::build(&lo, &schema);
    let mut nav = NavGraph::default();
    let grid = PathGrids::load(&lo, &schema, &index, &mut nav);

    let mut sc = ScriptState::over_plugins(&plugins);
    let g = &mut sc.rt.as_mut().unwrap().game;
    g.cfg.package_interval = Some(1.0);
    g.evaluate_package(FormId(actor));

    let hits = |g: &fnv_game::Game<'_>, id: u32| -> f32 {
        g.world.global(FormId(id)).unwrap_or(0.0)
    };

    // 1. bring_teammates: unreachable cell C -> 0 scripts run on BOTH door_a_dead and door_a_b!
    g.set_actor_place(FormId(actor), Some(FormId(cell_a)), [0.0, 0.0, 0.0], 0.0)
        .unwrap();
    g.world.get(FormId::PLAYER_REF).unwrap().cell = Some(FormId(cell_c));
    g.world.get(FormId::PLAYER_REF).unwrap().pos = [0.0, 0.0, 0.0];
    assert!(g
        .bring_teammates(Some((Some(FormId(cell_a)), [10.0, 0.0, 0.0])))
        .is_empty());
    assert_eq!(hits(g, glob_unused), 0.0, "unused dead-end door must never run OnActivate");
    assert_eq!(hits(g, glob_used), 0.0, "unreachable destination must never run OnActivate");

    // 2. bring_teammates: player moves to B, actor OUT OF LEASH -> 0 scripts run!
    g.world.get(FormId::PLAYER_REF).unwrap().cell = Some(FormId(cell_b));
    g.world.get(FormId::PLAYER_REF).unwrap().pos = [0.0, 0.0, 0.0];
    assert!(g
        .bring_teammates(Some((Some(FormId(cell_a)), [500.0, 0.0, 0.0])))
        .is_empty());
    assert_eq!(hits(g, glob_unused), 0.0);
    assert_eq!(hits(g, glob_used), 0.0, "out-of-leash actor must not fire door scripts");

    // 3. bring_teammates: player moves to B within leash -> unused branch stays 0, used runs ONCE!
    let brought = g.bring_teammates(Some((Some(FormId(cell_a)), [20.0, 0.0, 0.0])));
    assert_eq!(brought, vec![FormId(actor)]);
    assert_eq!(hits(g, glob_unused), 0.0, "unused alternate branch must remain 0");
    assert_eq!(hits(g, glob_used), 1.0, "selected crossing must run OnActivate exactly once");

    // 4. advance_unspawned_escort_through_exit: out-of-leash -> 0 additional hits; in-leash -> +1!
    g.time += 30.0; // expire door_gates cache
    g.set_actor_place(FormId(actor), Some(FormId(cell_a)), [0.0, 0.0, 0.0], 0.0)
        .unwrap();
    let mut unspawned = OblivionNpcAiState {
        form_id: FormId(actor),
        cell_id: cell_a,
        space: Some(Space::Interior(cell_a)),
        pos: [0.0, 0.0, 0.0], // 400u from door_a_b (> leash 200)
        current_package: Some(OblivionPackageType::Escort),
        authoritative_package_id: Some(FormId(pkg_escort)),
        escort_target: Some(FormId::PLAYER_REF),
        escort_limits: Some((200.0, 64.0)),
        ..Default::default()
    };
    assert!(advance_unspawned_escort_through_exit(
        g,
        &mut unspawned,
        Space::Interior(cell_b),
        [0.0, 0.0, 0.0],
        200.0,
    )
    .is_none());
    assert_eq!(hits(g, glob_used), 1.0, "out-of-leash unspawned escort must NOT run OnActivate");
    g.set_actor_place(FormId(actor), Some(FormId(cell_a)), [350.0, 0.0, 0.0], 0.0)
        .unwrap();
    unspawned.pos = [350.0, 0.0, 0.0];
    assert!(advance_unspawned_escort_through_exit(
        g,
        &mut unspawned,
        Space::Interior(cell_b),
        [0.0, 0.0, 0.0],
        200.0,
    )
    .is_some());
    assert_eq!(hits(g, glob_unused), 0.0);
    assert_eq!(hits(g, glob_used), 2.0, "selected unspawned crossing must increment exactly once");

    // 5. resident_schedule::Schedule::tick (walk): insufficient walk budget stops BEFORE door_a_b
    //    with 0 OnActivate fires even across multiple expired-cache ticks, then crosses ONCE!
    g.time += 30.0;
    g.set_actor_place(FormId(actor), Some(FormId(cell_a)), [0.0, 0.0, 0.0], 0.0)
        .unwrap();
    g.extra.entry(FormId(actor)).or_default().script_package = Some(FormId(pkg_travel));
    g.extra.entry(FormId(actor)).or_default().current_package = None;
    g.evaluate_package(FormId(actor));
    g.set_loaded(std::collections::BTreeSet::new());

    let mut sched = crate::resident_schedule::Schedule::default();
    let res = || [crate::resident_schedule::Resident {
        actor: FormId(actor),
        speed: 100.0,
        drawn: false,
        held: false,
    }];
    // Tick 1 (1s = 100u of 400u to door_a_b) + expire gate cache + Tick 2 (100u = 200u) -> still short!
    sched.tick(g, Some(&grid), &nav, res(), 1.0, None);
    g.time += 30.0;
    sched.tick(g, Some(&grid), &nav, res(), 1.0, None);
    assert_eq!(g.cell_of(FormId(actor)), Some(FormId(cell_a)));
    assert_eq!(
        hits(g, glob_used),
        2.0,
        "insufficient walk budget must NOT speculatively fire door OnActivate before reaching door"
    );
    // Tick 3 (300u budget reaches door_a_b at x=400 and crosses into cell_b) -> +1!
    g.time += 30.0;
    sched.tick(g, Some(&grid), &nav, res(), 3.0, None);
    assert_eq!(g.cell_of(FormId(actor)), Some(FormId(cell_b)));
    assert_eq!(hits(g, glob_unused), 0.0);
    assert_eq!(hits(g, glob_used), 3.0, "actual walk crossing must fire OnActivate exactly once");
}

#[test]
fn t137b_c2_h2_unified_live_escort_constraints_unspawned_and_bound() {
    let schema = load_oblivion_schema();
    let b = 0x0062_0000u32;
    let npc_base = b + 1;
    let other_base = b + 2;
    let door_base = b + 3;
    let stat_base = b + 4;
    let pkg_player_escort = b + 5;
    let pkg_npc_escort = b + 6;
    let escort = b + 10;
    let other_npc = b + 11;
    let cell_a = b + 20;
    let cell_b = b + 21;
    let door_a_b = b + 30;
    let door_b_a = b + 31;
    let marker_b = b + 32;

    let mut pkdt_escort = [0u8; 8];
    pkdt_escort[4] = 2; // Escort
    let mut pldt_b = [0u8; 12];
    pldt_b[4..8].copy_from_slice(&marker_b.to_le_bytes());
    pldt_b[8..12].copy_from_slice(&48i32.to_le_bytes()); // tight radius 48
    let mut ptdt_player = [0u8; 12];
    ptdt_player[4..8].copy_from_slice(&FormId::PLAYER_REF.0.to_le_bytes());
    ptdt_player[8..12].copy_from_slice(&150i32.to_le_bytes()); // tight leash 150
    let mut ptdt_other = [0u8; 12];
    ptdt_other[4..8].copy_from_slice(&other_npc.to_le_bytes());
    ptdt_other[8..12].copy_from_slice(&150i32.to_le_bytes());

    let packs = [
        tes4_rec(
            b"PACK",
            pkg_player_escort,
            &[
                sub(b"EDID", &cstr("H2PlayerEscort")),
                sub(b"PKDT", &pkdt_escort),
                sub(b"PLDT", &pldt_b),
                sub(b"PTDT", &ptdt_player),
            ]
            .concat(),
        ),
        tes4_rec(
            b"PACK",
            pkg_npc_escort,
            &[
                sub(b"EDID", &cstr("H2NpcEscort")),
                sub(b"PKDT", &pkdt_escort),
                sub(b"PLDT", &pldt_b),
                sub(b"PTDT", &ptdt_other),
            ]
            .concat(),
        ),
    ]
    .concat();
    let npcs = [
        tes4_rec(
            b"NPC_",
            npc_base,
            &[
                sub(b"EDID", &cstr("H2EscortNpc")),
                sub(b"PKID", &pkg_player_escort.to_le_bytes()),
            ]
            .concat(),
        ),
        tes4_rec(b"NPC_", other_base, &sub(b"EDID", &cstr("H2OtherNpc"))),
    ]
    .concat();
    let door = tes4_rec(b"DOOR", door_base, &sub(b"EDID", &cstr("H2Door")));
    let stat = tes4_rec(b"STAT", stat_base, &sub(b"EDID", &cstr("H2Marker")));

    let a_kids = [
        tes4_rec_flags(
            b"ACHR",
            escort,
            0x0400,
            &[
                sub(b"NAME", &npc_base.to_le_bytes()),
                sub(b"DATA", &pose_bytes([20.0, 0.0, 0.0])),
            ]
            .concat(),
        ),
        tes4_rec_flags(
            b"REFR",
            door_a_b,
            0x0400,
            &[
                sub(b"NAME", &door_base.to_le_bytes()),
                sub(b"XTEL", &xtel_bytes(door_b_a, [0.0, 0.0, 0.0])),
                sub(b"DATA", &pose_bytes([50.0, 0.0, 0.0])),
            ]
            .concat(),
        ),
        pgrd_record(b + 40, &[[0.0, 0.0, 0.0], [50.0, 0.0, 0.0]], &[(0, 1)]),
    ]
    .concat();
    let b_kids = [
        tes4_rec_flags(
            b"ACHR",
            other_npc,
            0x0400,
            &[
                sub(b"NAME", &other_base.to_le_bytes()),
                sub(b"DATA", &pose_bytes([10.0, 0.0, 0.0])),
            ]
            .concat(),
        ),
        tes4_rec_flags(
            b"REFR",
            door_b_a,
            0x0400,
            &[
                sub(b"NAME", &door_base.to_le_bytes()),
                sub(b"XTEL", &xtel_bytes(door_a_b, [50.0, 0.0, 0.0])),
                sub(b"DATA", &pose_bytes([0.0, 0.0, 0.0])),
            ]
            .concat(),
        ),
        tes4_rec_flags(
            b"REFR",
            marker_b,
            0x0400,
            &[
                sub(b"NAME", &stat_base.to_le_bytes()),
                sub(b"DATA", &pose_bytes([100.0, 0.0, 0.0])),
            ]
            .concat(),
        ),
        pgrd_record(b + 41, &[[0.0, 0.0, 0.0], [100.0, 0.0, 0.0]], &[(0, 1)]),
    ]
    .concat();
    let mut cells = Vec::new();
    for (cid, edid, kids) in [(cell_a, "H2CellA", a_kids), (cell_b, "H2CellB", b_kids)] {
        cells.extend(tes4_rec(
            b"CELL",
            cid,
            &[sub(b"EDID", &cstr(edid)), sub(b"DATA", &[1])].concat(),
        ));
        cells.extend(tes4_grup(
            cid.to_le_bytes(),
            6,
            &tes4_grup(cid.to_le_bytes(), 8, &kids),
        ));
    }

    let plugin = tes4_plugin(
        "H2LiveEscortTest.esm",
        &[
            (b"PACK", packs),
            (b"NPC_", npcs),
            (b"DOOR", door),
            (b"STAT", stat),
            (b"CELL", cells),
        ],
    );
    let plugins = [plugin];
    let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
    let index = fnv_world::WorldIndex::build(&lo, &schema);
    let mut nav = NavGraph::default();
    let grid = PathGrids::load(&lo, &schema, &index, &mut nav);

    let mut sc = ScriptState::over_plugins(&plugins);
    let g = &mut sc.rt.as_mut().unwrap().game;
    g.cfg.package_interval = Some(1.0);
    g.evaluate_package(FormId(escort));
    g.set_loaded([FormId(cell_b)].into_iter().collect());
    g.world.get(FormId::PLAYER_REF).unwrap().cell = Some(FormId(cell_b));
    g.world.get(FormId::PLAYER_REF).unwrap().pos = [100.0, 0.0, 0.0];

    let make_npc_state = || OblivionNpcAiState {
        form_id: FormId(escort),
        cell_id: cell_a,
        space: Some(Space::Interior(cell_a)),
        pos: [20.0, 0.0, 0.0],
        current_package: Some(OblivionPackageType::Escort),
        authoritative_package_id: Some(FormId(pkg_player_escort)),
        escort_target: Some(FormId::PLAYER_REF),
        escort_limits: Some((150.0, 48.0)),
        ..Default::default()
    };

    // 1. Waiting actor -> blocked on BOTH unspawned AND bound paths!
    g.extra.entry(FormId(escort)).or_default().waiting = Some(FormId(pkg_player_escort));
    assert!(advance_unspawned_escort_through_exit(
        g,
        &mut make_npc_state(),
        Space::Interior(cell_b),
        [0.0, 0.0, 0.0],
        150.0,
    )
    .is_none());
    assert!(
        crate::resident_schedule::place_bound_resident(g, &grid, &nav, FormId(escort)).is_none(),
        "waiting actor must NOT relocate on bound path"
    );
    g.extra.entry(FormId(escort)).or_default().waiting = None;

    // 2. Combat actor -> blocked on BOTH paths!
    g.set_actor_place(FormId(other_npc), Some(FormId(cell_a)), [30.0, 0.0, 0.0], 0.0)
        .unwrap();
    assert!(g.start_combat(FormId(escort), FormId(other_npc)));
    assert!(advance_unspawned_escort_through_exit(
        g,
        &mut make_npc_state(),
        Space::Interior(cell_b),
        [0.0, 0.0, 0.0],
        150.0,
    )
    .is_none());
    assert!(
        crate::resident_schedule::place_bound_resident(g, &grid, &nav, FormId(escort)).is_none(),
        "in-combat actor must NOT relocate on bound path"
    );
    g.stop_combat(FormId(escort));
    g.set_actor_place(FormId(other_npc), Some(FormId(cell_b)), [10.0, 0.0, 0.0], 0.0)
        .unwrap();

    // 3. AI-off -> blocked on BOTH paths!
    g.extra.entry(FormId(escort)).or_default().ai_off = true;
    assert!(advance_unspawned_escort_through_exit(
        g,
        &mut make_npc_state(),
        Space::Interior(cell_b),
        [0.0, 0.0, 0.0],
        150.0,
    )
    .is_none());
    assert!(
        crate::resident_schedule::place_bound_resident(g, &grid, &nav, FormId(escort)).is_none(),
        "AI-off actor must NOT relocate on bound path"
    );
    g.extra.entry(FormId(escort)).or_default().ai_off = false;

    // 4. Non-player escort target -> blocked on BOTH paths!
    g.extra.entry(FormId(escort)).or_default().script_package = Some(FormId(pkg_npc_escort));
    g.evaluate_package(FormId(escort));
    assert!(advance_unspawned_escort_through_exit(
        g,
        &mut make_npc_state(),
        Space::Interior(cell_b),
        [0.0, 0.0, 0.0],
        150.0,
    )
    .is_none());
    assert!(
        crate::resident_schedule::place_bound_resident(g, &grid, &nav, FormId(escort)).is_none(),
        "non-player-targeted Escort must NOT relocate via player-escort paths"
    );
    g.extra.entry(FormId(escort)).or_default().script_package = None;
    g.evaluate_package(FormId(escort));

    // 5. Same-cell player OUTSIDE authored radius (48) & leash (150) -> blocked!
    g.world.get(FormId::PLAYER_REF).unwrap().pos = [700.0, 0.0, 0.0]; // 600u from marker_b (100,0,0)
    assert!(
        crate::resident_schedule::place_bound_resident(g, &grid, &nav, FormId(escort)).is_none(),
        "same-cell player 600u from marker (> leash 150) must NOT pull Escort"
    );

    // 6. Player within authored leash (150u of marker_b) -> succeeds cleanly!
    g.world.get(FormId::PLAYER_REF).unwrap().pos = [180.0, 0.0, 0.0]; // 80u <= 150
    let placed = crate::resident_schedule::place_bound_resident(g, &grid, &nav, FormId(escort));
    assert!(placed.is_some(), "eligible live player-targeted Escort within leash must relocate");
    assert_eq!(g.cell_of(FormId(escort)), Some(FormId(cell_b)));
}

#[test]
fn t137b_c2_h3_effective_lock_policy_and_post_script_two_door_reverification() {
    let schema = load_oblivion_schema();
    let b = 0x0063_0000u32;
    let key_base = b + 1;
    let npc_base = b + 2;
    let door_plain = b + 3;
    let door_mutator = b + 4;
    let scpt_mutator = b + 5;
    let stat_base = b + 6;
    let pkg_escort = b + 7;
    let pkg_travel = b + 8;
    let actor = b + 10;
    let cell_a = b + 20;
    let cell_b = b + 21;
    let cell_c = b + 22;
    let door_a_b = b + 30;
    let door_b_a = b + 31;
    let door_b_c = b + 32;
    let door_c_b = b + 33;
    let marker_c = b + 34;

    // Door 1 script activates itself AND locks Door 2 (`Door2Ref.Lock 100`)!
    let scpt = compile_scpt(
        scpt_mutator,
        "H3LockDoor2Scpt",
        "scn H3LockDoor2Scpt\nbegin onActivate\nDoor2Ref.Lock 100\nactivate\nend\n",
        &[("Door2Ref", door_b_c, *b"REFR")],
    );
    let key = tes4_rec(b"KEYM", key_base, &sub(b"EDID", &cstr("H3Key")));
    let doors_rec = [
        tes4_rec(b"DOOR", door_plain, &sub(b"EDID", &cstr("H3PlainDoor"))),
        tes4_rec(
            b"DOOR",
            door_mutator,
            &[
                sub(b"EDID", &cstr("H3MutatorDoor")),
                sub(b"SCRI", &scpt_mutator.to_le_bytes()),
            ]
            .concat(),
        ),
    ]
    .concat();
    let stat = tes4_rec(b"STAT", stat_base, &sub(b"EDID", &cstr("H3Marker")));

    let mut pkdt_escort = [0u8; 8];
    pkdt_escort[4] = 2;
    let mut pldt_c = [0u8; 12];
    pldt_c[4..8].copy_from_slice(&marker_c.to_le_bytes());
    pldt_c[8..12].copy_from_slice(&64i32.to_le_bytes());
    let mut ptdt_player = [0u8; 12];
    ptdt_player[4..8].copy_from_slice(&FormId::PLAYER_REF.0.to_le_bytes());
    ptdt_player[8..12].copy_from_slice(&500i32.to_le_bytes());
    let mut pkdt_travel = [0u8; 8];
    pkdt_travel[4] = 6;
    let packs = [
        tes4_rec(
            b"PACK",
            pkg_escort,
            &[
                sub(b"EDID", &cstr("H3Escort")),
                sub(b"PKDT", &pkdt_escort),
                sub(b"PLDT", &pldt_c),
                sub(b"PTDT", &ptdt_player),
            ]
            .concat(),
        ),
        tes4_rec(
            b"PACK",
            pkg_travel,
            &[
                sub(b"EDID", &cstr("H3Travel")),
                sub(b"PKDT", &pkdt_travel),
                sub(b"PLDT", &pldt_c),
            ]
            .concat(),
        ),
    ]
    .concat();
    let npc = tes4_rec(
        b"NPC_",
        npc_base,
        &[
            sub(b"EDID", &cstr("H3Npc")),
            sub(b"PKID", &pkg_escort.to_le_bytes()),
        ]
        .concat(),
    );

    // Cell A is OWNED by `npc_base` (`CELL XOWN`) to test inherited CELL ownership!
    // Door A->B carries a keyed `RequiresKey` lock (`level=100, key=key_base`) AND direct XOWN!
    let a_kids = [
        tes4_rec_flags(
            b"ACHR",
            actor,
            0x0400,
            &[
                sub(b"NAME", &npc_base.to_le_bytes()),
                sub(b"DATA", &pose_bytes([0.0, 0.0, 0.0])),
            ]
            .concat(),
        ),
        tes4_rec_flags(
            b"REFR",
            door_a_b,
            0x0400,
            &[
                sub(b"NAME", &door_mutator.to_le_bytes()),
                sub(b"XTEL", &xtel_bytes(door_b_a, [0.0, 0.0, 0.0])),
                sub(b"XLOC", &xloc_bytes(100, key_base)),
                sub(b"XOWN", &npc_base.to_le_bytes()),
                sub(b"DATA", &pose_bytes([40.0, 0.0, 0.0])),
            ]
            .concat(),
        ),
        pgrd_record(b + 40, &[[0.0, 0.0, 0.0], [40.0, 0.0, 0.0]], &[(0, 1)]),
    ]
    .concat();
    let b_kids = [
        tes4_rec_flags(
            b"REFR",
            door_b_a,
            0x0400,
            &[
                sub(b"NAME", &door_plain.to_le_bytes()),
                sub(b"XTEL", &xtel_bytes(door_a_b, [40.0, 0.0, 0.0])),
                sub(b"DATA", &pose_bytes([0.0, 0.0, 0.0])),
            ]
            .concat(),
        ),
        tes4_rec_flags(
            b"REFR",
            door_b_c,
            0x0400,
            &[
                sub(b"EDID", &cstr("Door2Ref")),
                sub(b"NAME", &door_plain.to_le_bytes()),
                sub(b"XTEL", &xtel_bytes(door_c_b, [0.0, 0.0, 0.0])),
                sub(b"DATA", &pose_bytes([80.0, 0.0, 0.0])),
            ]
            .concat(),
        ),
        pgrd_record(b + 41, &[[0.0, 0.0, 0.0], [80.0, 0.0, 0.0]], &[(0, 1)]),
    ]
    .concat();
    let c_kids = [
        tes4_rec_flags(
            b"REFR",
            door_c_b,
            0x0400,
            &[
                sub(b"NAME", &door_plain.to_le_bytes()),
                sub(b"XTEL", &xtel_bytes(door_b_c, [80.0, 0.0, 0.0])),
                sub(b"DATA", &pose_bytes([0.0, 0.0, 0.0])),
            ]
            .concat(),
        ),
        tes4_rec_flags(
            b"REFR",
            marker_c,
            0x0400,
            &[
                sub(b"NAME", &stat_base.to_le_bytes()),
                sub(b"DATA", &pose_bytes([60.0, 0.0, 0.0])),
            ]
            .concat(),
        ),
        pgrd_record(b + 42, &[[0.0, 0.0, 0.0], [60.0, 0.0, 0.0]], &[(0, 1)]),
    ]
    .concat();

    let mut cells = Vec::new();
    for (cid, edid, owned_cell, kids) in [
        (cell_a, "H3CellA", true, a_kids),
        (cell_b, "H3CellB", true, b_kids),
        (cell_c, "H3CellC", false, c_kids),
    ] {
        let mut cbody = [sub(b"EDID", &cstr(edid)), sub(b"DATA", &[1])].concat();
        if owned_cell {
            cbody.extend(sub(b"XOWN", &npc_base.to_le_bytes()));
        }
        cells.extend(tes4_rec(b"CELL", cid, &cbody));
        cells.extend(tes4_grup(
            cid.to_le_bytes(),
            6,
            &tes4_grup(cid.to_le_bytes(), 8, &kids),
        ));
    }

    let plugin = tes4_plugin(
        "H3LocksAndTwoDoorTest.esm",
        &[
            (b"SCPT", scpt),
            (b"KEYM", key),
            (b"PACK", packs),
            (b"NPC_", npc),
            (b"DOOR", doors_rec),
            (b"STAT", stat),
            (b"CELL", cells),
        ],
    );
    let plugins = [plugin];
    let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
    let index = fnv_world::WorldIndex::build(&lo, &schema);
    let mut nav = NavGraph::default();
    let grid = PathGrids::load(&lo, &schema, &index, &mut nav);

    let mut sc = ScriptState::over_plugins(&plugins);
    let g = &mut sc.rt.as_mut().unwrap().game;
    g.cfg.package_interval = Some(1.0);
    g.evaluate_package(FormId(actor));

    // 1. Direct owner + inherited CELL owner WITHOUT physical key on keyed RequiresKey door -> BLOCKED!
    g.world.get(FormId::PLAYER_REF).unwrap().cell = Some(FormId(cell_b));
    g.world.get(FormId::PLAYER_REF).unwrap().pos = [0.0, 0.0, 0.0];
    assert!(
        g.bring_teammates(Some((Some(FormId(cell_a)), [10.0, 0.0, 0.0])))
            .is_empty(),
        "direct/CELL ownership MUST NOT bypass keyed RequiresKey door without key"
    );

    // 2. Inherited CELL owner on a runtime script-locked door (door_b_c) -> BLOCKED!
    g.set_actor_place(FormId(actor), Some(FormId(cell_b)), [60.0, 0.0, 0.0], 0.0)
        .unwrap();
    g.world.lock(FormId(door_b_c), Some(100)).unwrap();
    g.oblivion_scripts
        .script_locked_refs
        .insert(FormId(door_b_c));
    g.world.get(FormId::PLAYER_REF).unwrap().cell = Some(FormId(cell_c));
    g.world.get(FormId::PLAYER_REF).unwrap().pos = [0.0, 0.0, 0.0];
    assert!(
        g.bring_teammates(Some((Some(FormId(cell_b)), [60.0, 0.0, 0.0])))
            .is_empty(),
        "inherited CELL ownership MUST NOT bypass runtime script Lock 100"
    );
    g.world.unlock(FormId(door_b_c)).unwrap();
    g.oblivion_scripts
        .script_locked_refs
        .remove(&FormId(door_b_c));

    // 3. Give physical key -> 2-door chain A -> B -> C where Door 1's OnActivate script
    //    calls `Door2Ref.Lock 100` AND `Activate` -> MUST stop cleanly in Cell A on BOTH
    //    `bring_teammates` AND `place_bound_resident`!
    g.world
        .inventory_mut(FormId(actor))
        .unwrap()
        .add(FormId(key_base), 1);
    g.set_actor_place(FormId(actor), Some(FormId(cell_a)), [0.0, 0.0, 0.0], 0.0)
        .unwrap();
    g.world.get(FormId::PLAYER_REF).unwrap().cell = Some(FormId(cell_c));
    g.world.get(FormId::PLAYER_REF).unwrap().pos = [60.0, 0.0, 0.0];
    assert!(
        g.bring_teammates(Some((Some(FormId(cell_a)), [10.0, 0.0, 0.0])))
            .is_empty(),
        "bring_teammates must abort when hop 1's OnActivate locks hop 2"
    );
    assert_eq!(g.cell_of(FormId(actor)), Some(FormId(cell_a)));

    // Reset door_b_c unlocked, expire gate cache, and test place_bound_resident on 2-door mutation!
    g.world.unlock(FormId(door_b_c)).unwrap();
    g.oblivion_scripts
        .script_locked_refs
        .remove(&FormId(door_b_c));
    g.time += 30.0;
    g.extra.entry(FormId(actor)).or_default().script_package = Some(FormId(pkg_travel));
    g.evaluate_package(FormId(actor));
    g.set_loaded([FormId(cell_c)].into_iter().collect());
    assert!(
        crate::resident_schedule::place_bound_resident(g, &grid, &nav, FormId(actor)).is_none(),
        "place_bound_resident must re-verify hop 2 post-script and abort when hop 1 locks hop 2"
    );
    assert_eq!(g.cell_of(FormId(actor)), Some(FormId(cell_a)));

    // 4. With physical key into Cell B (1 hop, unaffected by Door 2 lock) -> PASSES!
    g.world.unlock(FormId(door_b_c)).unwrap();
    g.oblivion_scripts
        .script_locked_refs
        .remove(&FormId(door_b_c));
    g.extra.entry(FormId(actor)).or_default().script_package = None;
    g.evaluate_package(FormId(actor));
    g.time += 30.0;
    g.world.get(FormId::PLAYER_REF).unwrap().cell = Some(FormId(cell_b));
    g.world.get(FormId::PLAYER_REF).unwrap().pos = [0.0, 0.0, 0.0];
    let brought = g.bring_teammates(Some((Some(FormId(cell_a)), [10.0, 0.0, 0.0])));
    assert_eq!(brought, vec![FormId(actor)], "physical key must allow authorized 1-hop crossing");
    assert_eq!(g.cell_of(FormId(actor)), Some(FormId(cell_b)));
}

#[test]
fn t137b_c2_h4_disconnected_balcony_island_blocked_initial_bridge_and_winning_override() {
    let schema = load_oblivion_schema();
    let b = 0x0064_0000u32;
    let npc_base = b + 1;
    let door_base = b + 2;
    let stat_base = b + 3;
    let pkg_id = b + 4;
    let actor_id = b + 10;
    let cell_int = b + 20;
    let world_ext = b + 30;
    let cell_ext_pers = b + 31;
    let cell_ext_00 = b + 32;
    // Deliberately give unreachable upper balcony door LOWER FormID than ground door!
    let door_upper = b + 33;
    let door_lower = b + 34;
    let door_int_upper = b + 35;
    let door_int_lower = b + 36;
    let marker_int = b + 37;
    let pgrd_ext_id = b + 40;

    let build_base_or_override = |is_override: bool| {
        let mut pkdt = [0u8; 8];
        pkdt[4] = 6; // Travel
        let mut pldt = [0u8; 12];
        pldt[4..8].copy_from_slice(&marker_int.to_le_bytes());
        pldt[8..12].copy_from_slice(&64i32.to_le_bytes());
        let pack = tes4_rec(
            b"PACK",
            pkg_id,
            &[
                sub(b"EDID", &cstr("H4Travel")),
                sub(b"PKDT", &pkdt),
                sub(b"PLDT", &pldt),
            ]
            .concat(),
        );
        let npc = tes4_rec(
            b"NPC_",
            npc_base,
            &[
                sub(b"EDID", &cstr("H4Npc")),
                sub(b"PKID", &pkg_id.to_le_bytes()),
            ]
            .concat(),
        );
        let door = tes4_rec(b"DOOR", door_base, &sub(b"EDID", &cstr("H4Door")));
        let stat = tes4_rec(b"STAT", stat_base, &sub(b"EDID", &cstr("H4Marker")));

        let int_kids = [
            tes4_rec_flags(
                b"REFR",
                door_int_lower,
                0x0400,
                &[
                    sub(b"NAME", &door_base.to_le_bytes()),
                    sub(b"XTEL", &xtel_bytes(door_lower, [500.0, 0.0, 0.0])),
                    sub(b"DATA", &pose_bytes([0.0, 0.0, 0.0])),
                ]
                .concat(),
            ),
            tes4_rec_flags(
                b"REFR",
                door_int_upper,
                0x0400,
                &[
                    sub(b"NAME", &door_base.to_le_bytes()),
                    sub(b"XTEL", &xtel_bytes(door_upper, [490.0, 0.0, 290.0])),
                    sub(b"DATA", &pose_bytes([0.0, 0.0, 260.0])),
                ]
                .concat(),
            ),
            tes4_rec_flags(
                b"REFR",
                marker_int,
                0x0400,
                &[
                    sub(b"NAME", &stat_base.to_le_bytes()),
                    sub(b"DATA", &pose_bytes([80.0, 0.0, 0.0])),
                ]
                .concat(),
            ),
            pgrd_record(b + 41, &[[0.0, 0.0, 0.0], [80.0, 0.0, 0.0]], &[(0, 1)]),
        ]
        .concat();
        let cell_block = [
            tes4_rec(
                b"CELL",
                cell_int,
                &[sub(b"EDID", &cstr("H4Interior")), sub(b"DATA", &[1])].concat(),
            ),
            tes4_grup(
                cell_int.to_le_bytes(),
                6,
                &tes4_grup(cell_int.to_le_bytes(), 8, &int_kids),
            ),
        ]
        .concat();

        let mut lower_body = [
            sub(b"NAME", &door_base.to_le_bytes()),
            sub(b"XTEL", &xtel_bytes(door_int_lower, [10.0, 0.0, 0.0])),
            sub(b"DATA", &pose_bytes([500.0, 0.0, 0.0])),
        ]
        .concat();
        if is_override {
            // Winning override locks the ground door AND adds a connected stair PGRD to upper!
            lower_body.extend(sub(b"XLOC", &xloc_bytes(100, 0)));
        }
        let ext_pers_kids = [
            tes4_rec_flags(
                b"ACHR",
                actor_id,
                0x0400,
                &[
                    sub(b"NAME", &npc_base.to_le_bytes()),
                    sub(b"DATA", &pose_bytes([100.0, 0.0, 0.0])),
                ]
                .concat(),
            ),
            tes4_rec_flags(b"REFR", door_lower, 0x0400, &lower_body),
            tes4_rec_flags(
                b"REFR",
                door_upper,
                0x0400,
                &[
                    sub(b"NAME", &door_base.to_le_bytes()),
                    sub(b"XTEL", &xtel_bytes(door_int_upper, [10.0, 0.0, 260.0])),
                    sub(b"DATA", &pose_bytes([490.0, 0.0, 290.0])),
                ]
                .concat(),
            ),
        ]
        .concat();

        // Base: ground nodes (0..2) PLUS a DISCONNECTED 2-node island at EXACT balcony height (3, 4)!
        // Override (same PGRD FormID): connects ground to upper balcony via walkable stairs!
        let (pts, edges): (Vec<[f32; 3]>, Vec<(usize, usize)>) = if is_override {
            (
                vec![
                    [100.0, 0.0, 0.0],
                    [300.0, 0.0, 0.0],
                    [440.0, 0.0, 0.0],
                    [440.0, 120.0, 60.0],
                    [440.0, 240.0, 120.0],
                    [490.0, 240.0, 180.0],
                    [490.0, 120.0, 240.0],
                    [490.0, 0.0, 290.0],
                ],
                vec![(0, 1), (1, 2), (2, 3), (3, 4), (4, 5), (5, 6), (6, 7)],
            )
        } else {
            (
                vec![
                    [100.0, 0.0, 0.0],
                    [300.0, 0.0, 0.0],
                    [440.0, 0.0, 0.0],
                    // Disconnected 2-node balcony island at exact balcony door coordinates!
                    [490.0, 0.0, 290.0],
                    [490.0, 40.0, 290.0],
                ],
                vec![(0, 1), (1, 2), (3, 4)],
            )
        };
        let ext_00_kids = pgrd_record(pgrd_ext_id, &pts, &edges);
        let mut wrld_kids = Vec::new();
        wrld_kids.extend(tes4_rec(b"CELL", cell_ext_pers, &sub(b"DATA", &[0])));
        wrld_kids.extend(tes4_grup(
            cell_ext_pers.to_le_bytes(),
            6,
            &tes4_grup(cell_ext_pers.to_le_bytes(), 8, &ext_pers_kids),
        ));
        let ext_cell_block = [
            tes4_rec(
                b"CELL",
                cell_ext_00,
                &[sub(b"DATA", &[0]), sub(b"XCLC", &[0u8; 8])].concat(),
            ),
            tes4_grup(
                cell_ext_00.to_le_bytes(),
                6,
                &tes4_grup(cell_ext_00.to_le_bytes(), 9, &ext_00_kids),
            ),
        ]
        .concat();
        wrld_kids.extend(tes4_grup(
            [0, 0, 0, 0],
            4,
            &tes4_grup([0, 0, 0, 0], 5, &ext_cell_block),
        ));
        let wrld_group = [
            tes4_rec(b"WRLD", world_ext, &sub(b"EDID", &cstr("H4World"))),
            tes4_grup(world_ext.to_le_bytes(), 1, &wrld_kids),
        ]
        .concat();

        let masters: &[&str] = if is_override { &["H4Base.esm"] } else { &[] };
        tes4_plugin_with_masters(
            if is_override {
                "H4Override.esp"
            } else {
                "H4Base.esm"
            },
            masters,
            &[
                (b"PACK", pack),
                (b"NPC_", npc),
                (b"DOOR", door),
                (b"STAT", stat),
                (b"CELL", cell_block),
                (b"WRLD", wrld_group),
            ],
        )
    };

    // 1. Disconnected 2-node balcony island at exact balcony height Z=290 MUST NOT qualify!
    let base_plugin = build_base_or_override(false);
    {
        let plugins = [base_plugin];
        let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
        let index = fnv_world::WorldIndex::build(&lo, &schema);
        let mut nav = NavGraph::default();
        let grid = PathGrids::load(&lo, &schema, &index, &mut nav);

        let mut sc = ScriptState::over_plugins(&plugins);
        let g = &mut sc.rt.as_mut().unwrap().game;
        g.set_loaded([FormId(cell_ext_00)].into_iter().collect());

        let mut phys = make_phys();
        assert!(phys.world.add_static_box(1, [300.0, 0.0, -8.0], [320.0, 120.0, 8.0]));
        assert!(phys.world.add_static_box(2, [490.0, 0.0, 282.0], [40.0, 60.0, 8.0]));
        phys.world.update_queries();

        let mut npc = OblivionNpcAiState {
            form_id: FormId(actor_id),
            cell_id: cell_ext_00,
            space: Some(Space::World(world_ext)),
            pos: [100.0, 0.0, 0.0],
            package_target_cell: Some(cell_int),
            package_target_pos: Some([80.0, 0.0, 0.0]),
            ..Default::default()
        };
        let mut nav_cache = crate::navmesh::OblivionRuntimeNavCache::default();
        let mut frame = ActorDoorFrame::new(g, &mut phys, Space::World(world_ext));
        let portals = frame.load_doors(FormId(actor_id), cell_ext_00);
        frame.select_package_portal_with_grids(
            &mut npc,
            &portals,
            Some(&grid),
            &[],
            Some(&mut nav_cache),
        );
        assert_eq!(
            npc.cross_cell_door_ref,
            Some(FormId(door_lower)),
            "disconnected 2-node balcony island at exact Z=290 must be rejected in favor of ground door"
        );

        // 2. Blocked initial bridge: place solid wall between npc_pos (0,0,0) and first_node (100,0,0),
        //    blocking ALL paths around it! Must NOT accept door_lower via last_node alone!
        let mut blocked_phys = make_phys();
        assert!(blocked_phys.world.add_static_box(1, [260.0, 0.0, -8.0], [340.0, 120.0, 8.0]));
        // Solid wall across full corridor at x = 50 between npc (0,0,0) and first PGRD node (100,0,0)
        assert!(blocked_phys.world.add_static_box(2, [50.0, 0.0, 80.0], [10.0, 200.0, 100.0]));
        blocked_phys.world.update_queries();
        let mut blocked_npc = OblivionNpcAiState {
            form_id: FormId(actor_id),
            cell_id: cell_ext_00,
            space: Some(Space::World(world_ext)),
            pos: [0.0, 0.0, 0.0],
            package_target_cell: Some(cell_int),
            package_target_pos: Some([80.0, 0.0, 0.0]),
            ..Default::default()
        };
        let mut blocked_cache = crate::navmesh::OblivionRuntimeNavCache::default();
        let mut blocked_frame = ActorDoorFrame::new(g, &mut blocked_phys, Space::World(world_ext));
        let blocked_portals = blocked_frame.load_doors(FormId(actor_id), cell_ext_00);
        blocked_frame.select_package_portal_with_grids(
            &mut blocked_npc,
            &blocked_portals,
            Some(&grid),
            &[],
            Some(&mut blocked_cache),
        );
        assert_eq!(
            blocked_npc.cross_cell_door_ref, None,
            "wall blocking initial bridge (npc -> first_node) must reject portal even with nav_cache"
        );
    }

    // 3. Same-ID winning plugin override locks ground door and connects PGRD stairs to upper door!
    let base_for_ov = build_base_or_override(false);
    let override_plugin = build_base_or_override(true);
    let plugins = [base_for_ov, override_plugin];
    let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
    let index = fnv_world::WorldIndex::build(&lo, &schema);
    let mut nav = NavGraph::default();
    let grid = PathGrids::load(&lo, &schema, &index, &mut nav);

    let mut sc = ScriptState::over_plugins(&plugins);
    let g = &mut sc.rt.as_mut().unwrap().game;
    g.set_loaded([FormId(cell_ext_00)].into_iter().collect());

    let mut phys = make_phys();
    assert!(phys.world.add_static_box(1, [300.0, 0.0, -8.0], [320.0, 320.0, 8.0]));
    assert!(phys.world.add_static_box(2, [490.0, 0.0, 282.0], [40.0, 60.0, 8.0]));
    phys.world.update_queries();

    let mut npc = OblivionNpcAiState {
        form_id: FormId(actor_id),
        cell_id: cell_ext_00,
        space: Some(Space::World(world_ext)),
        pos: [100.0, 0.0, 0.0],
        package_target_cell: Some(cell_int),
        package_target_pos: Some([80.0, 0.0, 0.0]),
        ..Default::default()
    };
    let mut frame = ActorDoorFrame::new(g, &mut phys, Space::World(world_ext));
    let portals = frame.load_doors(FormId(actor_id), cell_ext_00);
    frame.select_package_portal_with_grids(&mut npc, &portals, Some(&grid), &[], None);
    assert_eq!(
        npc.cross_cell_door_ref,
        Some(FormId(door_upper)),
        "same-ID winning override must take effect and route to stair-connected upper door"
    );
}

#[test]
fn t137b_c2_h5_rejects_capped_toofar_missing_graph_and_unsupported_destination() {
    let schema = load_oblivion_schema();

    // Case A: Missing interior PGRD -> rejected with ZERO door scripts run!
    // Case B: Unsupported destination marker (far from any PGRD node) -> rejected with ZERO door scripts run!
    for (case_label, omit_origin_pgrd, marker_x) in [
        ("missing_origin_pgrd", true, 100.0f32),
        ("unsupported_raw_marker", false, 900.0f32),
    ] {
        let b = 0x0065_0000u32;
        let glob_hits = b + 1;
        let scpt_door = b + 2;
        let door_s = b + 3;
        let door_p = b + 4;
        let stat_base = b + 5;
        let npc_base = b + 6;
        let pkg = b + 7;
        let actor = b + 10;
        let cell_a = b + 20;
        let cell_b = b + 21;
        let door_a_b = b + 30;
        let door_b_a = b + 31;
        let marker_b = b + 32;

        let globs = make_glob(glob_hits, "H5DoorHits", 0.0);
        let scpt = compile_scpt(
            scpt_door,
            "H5DoorScpt",
            "scn H5DoorScpt\nbegin onActivate\nset H5DoorHits to H5DoorHits + 1\nactivate\nend\n",
            &[("H5DoorHits", glob_hits, *b"GLOB")],
        );
        let doors_rec = [
            tes4_rec(
                b"DOOR",
                door_s,
                &[
                    sub(b"EDID", &cstr("H5ScriptDoor")),
                    sub(b"SCRI", &scpt_door.to_le_bytes()),
                ]
                .concat(),
            ),
            tes4_rec(b"DOOR", door_p, &sub(b"EDID", &cstr("H5PlainDoor"))),
        ]
        .concat();
        let stat = tes4_rec(b"STAT", stat_base, &sub(b"EDID", &cstr("H5Stat")));
        let mut pkdt = [0u8; 8];
        pkdt[4] = 6; // Travel
        let mut pldt = [0u8; 12];
        pldt[4..8].copy_from_slice(&marker_b.to_le_bytes());
        pldt[8..12].copy_from_slice(&48i32.to_le_bytes());
        let pack = tes4_rec(
            b"PACK",
            pkg,
            &[
                sub(b"EDID", &cstr("H5Travel")),
                sub(b"PKDT", &pkdt),
                sub(b"PLDT", &pldt),
            ]
            .concat(),
        );
        let npc = tes4_rec(
            b"NPC_",
            npc_base,
            &[
                sub(b"EDID", &cstr("H5Npc")),
                sub(b"PKID", &pkg.to_le_bytes()),
            ]
            .concat(),
        );
        let mut a_kids = [
            tes4_rec_flags(
                b"ACHR",
                actor,
                0x0400,
                &[
                    sub(b"NAME", &npc_base.to_le_bytes()),
                    sub(b"DATA", &pose_bytes([0.0, 0.0, 0.0])),
                ]
                .concat(),
            ),
            tes4_rec_flags(
                b"REFR",
                door_a_b,
                0x0400,
                &[
                    sub(b"NAME", &door_s.to_le_bytes()),
                    sub(b"XTEL", &xtel_bytes(door_b_a, [0.0, 0.0, 0.0])),
                    sub(b"DATA", &pose_bytes([40.0, 0.0, 0.0])),
                ]
                .concat(),
            ),
        ]
        .concat();
        if !omit_origin_pgrd {
            a_kids.extend(pgrd_record(
                b + 40,
                &[[0.0, 0.0, 0.0], [40.0, 0.0, 0.0]],
                &[(0, 1)],
            ));
        }
        let b_kids = [
            tes4_rec_flags(
                b"REFR",
                door_b_a,
                0x0400,
                &[
                    sub(b"NAME", &door_p.to_le_bytes()),
                    sub(b"XTEL", &xtel_bytes(door_a_b, [40.0, 0.0, 0.0])),
                    sub(b"DATA", &pose_bytes([0.0, 0.0, 0.0])),
                ]
                .concat(),
            ),
            tes4_rec_flags(
                b"REFR",
                marker_b,
                0x0400,
                &[
                    sub(b"NAME", &stat_base.to_le_bytes()),
                    sub(b"DATA", &pose_bytes([marker_x, 0.0, 0.0])),
                ]
                .concat(),
            ),
            pgrd_record(b + 41, &[[0.0, 0.0, 0.0], [100.0, 0.0, 0.0]], &[(0, 1)]),
        ]
        .concat();
        let mut cells = Vec::new();
        for (cid, edid, kids) in [(cell_a, "H5CellA", a_kids), (cell_b, "H5CellB", b_kids)] {
            cells.extend(tes4_rec(
                b"CELL",
                cid,
                &[sub(b"EDID", &cstr(edid)), sub(b"DATA", &[1])].concat(),
            ));
            cells.extend(tes4_grup(
                cid.to_le_bytes(),
                6,
                &tes4_grup(cid.to_le_bytes(), 8, &kids),
            ));
        }
        let plugin = tes4_plugin(
            "H5UncertainTest.esm",
            &[
                (b"GLOB", globs),
                (b"SCPT", scpt),
                (b"PACK", pack),
                (b"NPC_", npc),
                (b"DOOR", doors_rec),
                (b"STAT", stat),
                (b"CELL", cells),
            ],
        );
        let plugins = [plugin];
        let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
        let index = fnv_world::WorldIndex::build(&lo, &schema);
        let mut nav = NavGraph::default();
        let grid = PathGrids::load(&lo, &schema, &index, &mut nav);

        let mut sc = ScriptState::over_plugins(&plugins);
        let g = &mut sc.rt.as_mut().unwrap().game;
        g.cfg.package_interval = Some(1.0);
        g.set_loaded([FormId(cell_b)].into_iter().collect());
        assert!(
            crate::resident_schedule::place_bound_resident(g, &grid, &nav, FormId(actor))
                .is_none(),
            "{case_label}: must decline placement instead of treating uncertainty as connectivity"
        );
        assert_eq!(g.cell_of(FormId(actor)), Some(FormId(cell_a)));
        assert_eq!(
            g.world.global(FormId(glob_hits)).unwrap_or(0.0),
            0.0,
            "{case_label}: must run ZERO door scripts when graph or destination is unsupported"
        );
    }

    // Case C: Capped directed dead end (`TooFar`) in an exterior worldspace (> 25,000 nodes)
    //         where start & goal are in the same WCC but no directed route finishes within budget!
    {
        let b = 0x0066_0000u32;
        let stat_base = b + 1;
        let npc_base = b + 2;
        let pkg = b + 3;
        let actor = b + 10;
        let marker = b + 11;
        let world_w = b + 20;
        let cell_pers = b + 21;
        let cell_00 = b + 22;
        let cell_10 = b + 23;

        let stat = tes4_rec(b"STAT", stat_base, &sub(b"EDID", &cstr("H5CTarget")));
        let mut pkdt = [0u8; 8];
        pkdt[4] = 6; // Travel
        let mut pldt = [0u8; 12];
        pldt[4..8].copy_from_slice(&marker.to_le_bytes());
        pldt[8..12].copy_from_slice(&64i32.to_le_bytes());
        let pack = tes4_rec(
            b"PACK",
            pkg,
            &[
                sub(b"EDID", &cstr("H5CTravel")),
                sub(b"PKDT", &pkdt),
                sub(b"PLDT", &pldt),
            ]
            .concat(),
        );
        let npc = tes4_rec(
            b"NPC_",
            npc_base,
            &[
                sub(b"EDID", &cstr("H5CNpc")),
                sub(b"PKID", &pkg.to_le_bytes()),
            ]
            .concat(),
        );
        let pers_kids = [
            tes4_rec_flags(
                b"ACHR",
                actor,
                0x0400,
                &[
                    sub(b"NAME", &npc_base.to_le_bytes()),
                    sub(b"DATA", &pose_bytes([0.0, 0.0, 0.0])),
                ]
                .concat(),
            ),
            tes4_rec_flags(
                b"REFR",
                marker,
                0x0400,
                &[
                    sub(b"NAME", &stat_base.to_le_bytes()),
                    sub(b"DATA", &pose_bytes([4200.0, 0.0, 0.0])),
                ]
                .concat(),
            ),
        ]
        .concat();

        // Build a 25,200-node chain from x=0 to x=4200 (exceeds 25,000 exterior expansion cap -> TooFar!)
        let n = 25_200usize;
        let mut pts = Vec::with_capacity(n);
        let mut edges = Vec::with_capacity(n - 1);
        for i in 0..n {
            // Zigzag slightly so x goes 0 -> 4200 across 25,200 nodes in cell (0,0) & (1,0)
            let t = i as f32 / (n - 1) as f32;
            pts.push([t * 4200.0, (i % 2) as f32 * 2.0, 0.0]);
            if i + 1 < n {
                edges.push((i, i + 1));
            }
        }
        let cell00_pgrd = pgrd_record(b + 40, &pts, &edges);

        let mut wrld_kids = Vec::new();
        wrld_kids.extend(tes4_rec(b"CELL", cell_pers, &sub(b"DATA", &[0])));
        wrld_kids.extend(tes4_grup(
            cell_pers.to_le_bytes(),
            6,
            &tes4_grup(cell_pers.to_le_bytes(), 8, &pers_kids),
        ));
        let mut xclc_10 = [0u8; 8];
        xclc_10[0..4].copy_from_slice(&1i32.to_le_bytes());
        let ext_cells = [
            tes4_rec(
                b"CELL",
                cell_00,
                &[sub(b"DATA", &[0]), sub(b"XCLC", &[0u8; 8])].concat(),
            ),
            tes4_grup(
                cell_00.to_le_bytes(),
                6,
                &tes4_grup(cell_00.to_le_bytes(), 9, &cell00_pgrd),
            ),
            tes4_rec(
                b"CELL",
                cell_10,
                &[sub(b"DATA", &[0]), sub(b"XCLC", &xclc_10)].concat(),
            ),
            tes4_grup(cell_10.to_le_bytes(), 6, &[]),
        ]
        .concat();
        wrld_kids.extend(tes4_grup(
            [0, 0, 0, 0],
            4,
            &tes4_grup([0, 0, 0, 0], 5, &ext_cells),
        ));
        let wrld_group = [
            tes4_rec(b"WRLD", world_w, &sub(b"EDID", &cstr("H5CWorld"))),
            tes4_grup(world_w.to_le_bytes(), 1, &wrld_kids),
        ]
        .concat();

        let plugin = tes4_plugin(
            "H5TooFarTest.esm",
            &[
                (b"PACK", pack),
                (b"NPC_", npc),
                (b"STAT", stat),
                (b"WRLD", wrld_group),
            ],
        );
        let plugins = [plugin];
        let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
        let index = fnv_world::WorldIndex::build(&lo, &schema);
        let mut nav = NavGraph::default();
        let grid = PathGrids::load(&lo, &schema, &index, &mut nav);

        let mut sc = ScriptState::over_plugins(&plugins);
        let g = &mut sc.rt.as_mut().unwrap().game;
        g.cfg.package_interval = Some(1.0);
        g.set_actor_place(FormId(actor), Some(FormId(cell_00)), [0.0, 0.0, 0.0], 0.0)
            .unwrap();
        // Load destination cell_10 while origin cell_00 is unloaded.
        g.set_loaded([FormId(cell_10)].into_iter().collect());
        assert!(
            crate::resident_schedule::place_bound_resident(g, &grid, &nav, FormId(actor))
                .is_none(),
            "capped TooFar search must NOT be treated as proved connectivity"
        );
        assert_eq!(g.cell_of(FormId(actor)), Some(FormId(cell_00)));
    }
}

#[test]
fn t137b_c2_h6_bound_handoff_settles_deferred_fifo_matching_unbounded() {
    let schema = load_oblivion_schema();
    let b = 0x0067_0000u32;
    let glob_done = b + 1;
    let scpt_done = b + 2;
    let door_base = b + 3;
    let stat_base = b + 4;
    let pkg_h8 = b + 5;
    let pkg_h9 = b + 6;
    let cell_a = b + 20;
    let cell_b = b + 21;
    let door_a_b = b + 30;
    let door_b_a = b + 31;
    let marker_a = b + 32; // (25, 0, 0) in cell_a
    let marker_b = b + 33; // (80, 0, 0) in cell_b

    let run_mode = |budget: Option<std::time::Duration>| -> (f32, Option<FormId>, [f32; 3], Option<FormId>) {
        let globs = [
            make_glob(b + 80, "GameYear", 433.0),
            make_glob(b + 81, "GameMonth", 7.0),
            make_glob(b + 82, "GameDay", 27.0),
            make_glob(b + 83, "GameDaysPassed", 1.0),
            make_glob(b + 84, "GameHour", 8.2),
            make_glob(glob_done, "H6DoneCount", 0.0),
        ]
        .concat();
        let scpt = compile_scpt(
            scpt_done,
            "H6DoneScpt",
            "scn H6DoneScpt\nbegin onPackageDone\nset H6DoneCount to H6DoneCount + 1\nend\n",
            &[("H6DoneCount", glob_done, *b"GLOB")],
        );
        let door = tes4_rec(b"DOOR", door_base, &sub(b"EDID", &cstr("H6Door")));
        let stat = tes4_rec(b"STAT", stat_base, &sub(b"EDID", &cstr("H6Marker")));
        let make_pkg = |id: u32, edid: &str, marker: u32, start_hour: u8, dur: u8| {
            let mut pkdt = [0u8; 8];
            pkdt[4] = 6; // Travel
            let mut pldt = [0u8; 12];
            pldt[4..8].copy_from_slice(&marker.to_le_bytes());
            pldt[8..12].copy_from_slice(&16i32.to_le_bytes());
            tes4_rec(
                b"PACK",
                id,
                &[
                    sub(b"EDID", &cstr(edid)),
                    sub(b"PKDT", &pkdt),
                    sub(b"PLDT", &pldt),
                    sub(b"PSDT", &[255, 255, 0, start_hour, dur, 0, 0, 0]),
                ]
                .concat(),
            )
        };
        let packs = [
            make_pkg(pkg_h8, "H6PkgH8", marker_a, 8, 1),
            make_pkg(pkg_h9, "H6PkgH9", marker_b, 9, 2),
        ]
        .concat();

        let mut npcs = Vec::new();
        let mut a_kids = Vec::new();
        for i in 0..3u32 {
            let npc_base = b + 100 + i;
            let achr = b + 110 + i;
            let mut nb = [
                sub(b"EDID", &cstr(&format!("H6Npc{i}"))),
                sub(b"PKID", &pkg_h8.to_le_bytes()),
                sub(b"PKID", &pkg_h9.to_le_bytes()),
            ]
            .concat();
            if i == 2 {
                nb.extend(sub(b"SCRI", &scpt_done.to_le_bytes()));
            }
            npcs.extend(tes4_rec(b"NPC_", npc_base, &nb));
            a_kids.extend(tes4_rec_flags(
                b"ACHR",
                achr,
                0x0400,
                &[
                    sub(b"NAME", &npc_base.to_le_bytes()),
                    sub(b"DATA", &pose_bytes([0.0, 0.0, 0.0])),
                ]
                .concat(),
            ));
        }
        a_kids.extend(tes4_rec_flags(
            b"REFR",
            marker_a,
            0x0400,
            &[
                sub(b"NAME", &stat_base.to_le_bytes()),
                sub(b"DATA", &pose_bytes([25.0, 0.0, 0.0])),
            ]
            .concat(),
        ));
        a_kids.extend(tes4_rec_flags(
            b"REFR",
            door_a_b,
            0x0400,
            &[
                sub(b"NAME", &door_base.to_le_bytes()),
                sub(b"XTEL", &xtel_bytes(door_b_a, [0.0, 0.0, 0.0])),
                sub(b"DATA", &pose_bytes([50.0, 0.0, 0.0])),
            ]
            .concat(),
        ));
        a_kids.extend(pgrd_record(
            b + 40,
            &[[0.0, 0.0, 0.0], [25.0, 0.0, 0.0], [50.0, 0.0, 0.0]],
            &[(0, 1), (1, 2)],
        ));
        let b_kids = [
            tes4_rec_flags(
                b"REFR",
                door_b_a,
                0x0400,
                &[
                    sub(b"NAME", &door_base.to_le_bytes()),
                    sub(b"XTEL", &xtel_bytes(door_a_b, [50.0, 0.0, 0.0])),
                    sub(b"DATA", &pose_bytes([0.0, 0.0, 0.0])),
                ]
                .concat(),
            ),
            tes4_rec_flags(
                b"REFR",
                marker_b,
                0x0400,
                &[
                    sub(b"NAME", &stat_base.to_le_bytes()),
                    sub(b"DATA", &pose_bytes([80.0, 0.0, 0.0])),
                ]
                .concat(),
            ),
            pgrd_record(b + 41, &[[0.0, 0.0, 0.0], [80.0, 0.0, 0.0]], &[(0, 1)]),
        ]
        .concat();
        let mut cells = Vec::new();
        for (cid, edid, kids) in [(cell_a, "H6CellA", a_kids), (cell_b, "H6CellB", b_kids)] {
            cells.extend(tes4_rec(
                b"CELL",
                cid,
                &[sub(b"EDID", &cstr(edid)), sub(b"DATA", &[1])].concat(),
            ));
            cells.extend(tes4_grup(
                cid.to_le_bytes(),
                6,
                &tes4_grup(cid.to_le_bytes(), 8, &kids),
            ));
        }

        let plugin = tes4_plugin(
            "H6BoundFifoTest.esm",
            &[
                (b"GLOB", globs),
                (b"SCPT", scpt),
                (b"PACK", packs),
                (b"NPC_", npcs),
                (b"DOOR", door),
                (b"STAT", stat),
                (b"CELL", cells),
            ],
        );
        let plugins = [plugin];
        let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
        let index = fnv_world::WorldIndex::build(&lo, &schema);
        let mut nav = NavGraph::default();
        let grid = PathGrids::load(&lo, &schema, &index, &mut nav);

        let mut sc = ScriptState::over_plugins(&plugins);
        let g = &mut sc.rt.as_mut().unwrap().game;
        g.cfg.package_interval = Some(1.0);
        g.set_loaded(std::collections::BTreeSet::new());

        let mut sched = crate::resident_schedule::Schedule::default();
        let residents = || {
            (0..3u32).map(|i| crate::resident_schedule::Resident {
                actor: FormId(b + 110 + i),
                speed: 100.0,
                drawn: false,
                held: false,
            })
        };

        // Frame 1 (hour 8.2, dt = 0.25 -> 25u completes pkg_h8 and fires H6DoneCount += 1!):
        // Under Duration::ZERO, actor 2 (index 2) is deferred into clock.deferred!
        g.time = 1.0;
        sched.tick_with_budget(g, Some(&grid), &nav, residents(), 0.25, None, budget);

        // Frame 2: hour advances to 9.2 -> destination cell_b streams in and bound arrival runs
        // BEFORE `think` (`process_arrivals` order)!
        let mut cal = g.world.calendar().unwrap();
        cal.hour = 9.2;
        g.world.set_calendar(cal).unwrap();
        g.time = 2.0;
        g.set_loaded([FormId(cell_b)].into_iter().collect());

        let actor2 = FormId(b + 112);
        let (_settled_moved, placed) =
            sched.place_bound_resident_after_settling(g, &grid, &nav, actor2);
        assert!(placed.is_some(), "actor2 must migrate into newly loaded cell_b");

        let done_count = g.world.global(FormId(glob_done)).unwrap_or(0.0);
        let final_cell = g.cell_of(actor2);
        let final_pos = g.world.peek(actor2).unwrap().pos;
        let final_pkg = g.extra.get(&actor2).and_then(|e| e.current_package);
        (done_count, final_cell, final_pos, final_pkg)
    };

    let unbounded = run_mode(None);
    let bounded = run_mode(Some(std::time::Duration::ZERO));
    assert_eq!(
        unbounded.0, 2.0,
        "unbounded must fire OnPackageDone for BOTH pkg_h8 (hour 8.2) and pkg_h9 (arrival)"
    );
    assert_eq!(
        bounded, unbounded,
        "zero-budget deferred FIFO must settle in exact chronological order before bound placement (matching unbounded)"
    );
}

#[test]
fn t137b_c2_m1_package_location_cells_isolates_fallout_vs_oblivion() {
    let schema = load_oblivion_schema();
    let b = 0x0068_0000u32;
    let stat_base = b + 1;
    let marker = b + 10;
    let world_w = b + 20;
    let cell_pers = b + 21;
    let cell_00 = b + 22;
    let cell_10 = b + 23;

    // Place marker inside exterior cell (0, 0) (`cell_00`, stored p.cell = cell_00) with
    // coordinates `(4500.0, 500.0, 0.0)` that actually lie in exterior cell (1, 0) (`cell_10`)!
    let stat = tes4_rec(b"STAT", stat_base, &sub(b"EDID", &cstr("M1Stat")));
    let cell00_kids = tes4_rec_flags(
        b"REFR",
        marker,
        0x0400,
        &[
            sub(b"NAME", &stat_base.to_le_bytes()),
            sub(b"DATA", &pose_bytes([4500.0, 500.0, 0.0])),
        ]
        .concat(),
    );
    let mut xclc_10 = [0u8; 8];
    xclc_10[0..4].copy_from_slice(&1i32.to_le_bytes());
    let ext_cells = [
        tes4_rec(
            b"CELL",
            cell_00,
            &[sub(b"DATA", &[0]), sub(b"XCLC", &[0u8; 8])].concat(),
        ),
        tes4_grup(
            cell_00.to_le_bytes(),
            6,
            &tes4_grup(cell_00.to_le_bytes(), 9, &cell00_kids),
        ),
        tes4_rec(
            b"CELL",
            cell_10,
            &[sub(b"DATA", &[0]), sub(b"XCLC", &xclc_10)].concat(),
        ),
        tes4_grup(cell_10.to_le_bytes(), 6, &[]),
    ]
    .concat();
    let wrld_kids = [
        tes4_rec(b"CELL", cell_pers, &sub(b"DATA", &[0])),
        tes4_grup(cell_pers.to_le_bytes(), 6, &[]),
        tes4_grup([0, 0, 0, 0], 4, &tes4_grup([0, 0, 0, 0], 5, &ext_cells)),
    ]
    .concat();
    let wrld_group = [
        tes4_rec(b"WRLD", world_w, &sub(b"EDID", &cstr("M1World"))),
        tes4_grup(world_w.to_le_bytes(), 1, &wrld_kids),
    ]
    .concat();
    let plugin = tes4_plugin(
        "M1CellIsolationTest.esm",
        &[(b"STAT", stat), (b"WRLD", wrld_group)],
    );
    let plugins = [plugin];
    let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
    let index = fnv_world::WorldIndex::build(&lo, &schema);
    let refs = fnv_sim::RefTable::from_index(&lo, &schema, &index);
    assert_eq!(refs.get(FormId(marker)).and_then(|r| r.cell), Some(FormId(cell_00)));

    let def = fnv_game::package::PackageDef {
        ty: fnv_game::package::PackageType::Travel,
        location: Some(fnv_game::package::Location {
            kind: fnv_game::package::LocationKind::NearReference(Some(FormId(marker))),
            radius: 64,
        }),
        ..Default::default()
    };

    assert_eq!(
        crate::resident_schedule::package_location_cells(&def, &refs, false),
        vec![FormId(cell_00)],
        "Fallout/TTW mode must preserve original stored p.cell for mismatched persistent references"
    );
    assert_eq!(
        crate::resident_schedule::package_location_cells(&def, &refs, true),
        vec![FormId(cell_10)],
        "TES4 Oblivion mode must resolve exterior grid cell via exterior_cell_at"
    );
}

// ---------------------------------------------------------------------------
// T137B Cycle-3 Audit Counterexample Regressions (H1, H2, H3)
// ---------------------------------------------------------------------------

#[test]
fn t137b_c3_h1_multi_hop_walk_persists_hop1_before_scripted_hop2() {
    let schema = load_oblivion_schema();
    // Test both permitted 2-hop crossing (A -> B -> C) AND hop-2 refusal (preserving A -> B).
    for (case_idx, permit_hop2) in [true, false].into_iter().enumerate() {
        let b = 0x0071_0000u32 + (case_idx as u32) * 0x1000;
        let glob_hits = b + 1;
        let glob_seen_b = b + 2;
        let scpt_hop2 = b + 3;
        let door_plain = b + 4;
        let door_scripted = b + 5;
        let stat_base = b + 6;
        let npc_base = b + 7;
        let pkg_travel = b + 8;
        let actor = b + 10;
        let cell_a = b + 20;
        let cell_b = b + 21;
        let cell_c = b + 22;
        let door_a_b = b + 30;
        let door_b_a = b + 31;
        let door_b_c = b + 32;
        let door_c_b = b + 33;
        let marker_c = b + 34;

        let globs = [
            make_glob(glob_hits, "C3Hop2Hits", 0.0),
            make_glob(glob_seen_b, "C3SeenInB", 0.0),
        ]
        .concat();
        let src = if permit_hop2 {
            "scn C3Hop2Scpt\nbegin onActivate\nset C3Hop2Hits to C3Hop2Hits + 1\nif C3ActorRef.GetInCell C3CellB == 1\nset C3SeenInB to 1\nendif\nactivate\nend\n"
        } else {
            "scn C3Hop2Scpt\nbegin onActivate\nset C3Hop2Hits to C3Hop2Hits + 1\nif C3ActorRef.GetInCell C3CellB == 1\nset C3SeenInB to 1\nendif\nend\n"
        };
        let scpt = compile_scpt(
            scpt_hop2,
            "C3Hop2Scpt",
            src,
            &[
                ("C3Hop2Hits", glob_hits, *b"GLOB"),
                ("C3SeenInB", glob_seen_b, *b"GLOB"),
                ("C3ActorRef", actor, *b"ACHR"),
                ("C3CellB", cell_b, *b"CELL"),
            ],
        );
        let doors_rec = [
            tes4_rec(b"DOOR", door_plain, &sub(b"EDID", &cstr("C3PlainDoor"))),
            tes4_rec(
                b"DOOR",
                door_scripted,
                &[
                    sub(b"EDID", &cstr("C3ScriptedDoor")),
                    sub(b"SCRI", &scpt_hop2.to_le_bytes()),
                ]
                .concat(),
            ),
        ]
        .concat();
        let stat = tes4_rec(b"STAT", stat_base, &sub(b"EDID", &cstr("C3Stat")));
        let mut pkdt = [0u8; 8];
        pkdt[4] = 6; // Travel
        let mut pldt = [0u8; 12];
        pldt[4..8].copy_from_slice(&marker_c.to_le_bytes());
        pldt[8..12].copy_from_slice(&32i32.to_le_bytes());
        let pack = tes4_rec(
            b"PACK",
            pkg_travel,
            &[
                sub(b"EDID", &cstr("C3Travel")),
                sub(b"PKDT", &pkdt),
                sub(b"PLDT", &pldt),
            ]
            .concat(),
        );
        let npc = tes4_rec(
            b"NPC_",
            npc_base,
            &[
                sub(b"EDID", &cstr("C3Npc")),
                sub(b"PKID", &pkg_travel.to_le_bytes()),
            ]
            .concat(),
        );

        let a_kids = [
            tes4_rec_flags(
                b"ACHR",
                actor,
                0x0400,
                &[
                    sub(b"EDID", &cstr("C3ActorRef")),
                    sub(b"NAME", &npc_base.to_le_bytes()),
                    sub(b"DATA", &pose_bytes([0.0, 0.0, 0.0])),
                ]
                .concat(),
            ),
            tes4_rec_flags(
                b"REFR",
                door_a_b,
                0x0400,
                &[
                    sub(b"NAME", &door_plain.to_le_bytes()),
                    sub(b"XTEL", &xtel_bytes(door_b_a, [0.0, 0.0, 0.0])),
                    sub(b"DATA", &pose_bytes([40.0, 0.0, 0.0])),
                ]
                .concat(),
            ),
            pgrd_record(b + 40, &[[0.0, 0.0, 0.0], [40.0, 0.0, 0.0]], &[(0, 1)]),
        ]
        .concat();
        let b_kids = [
            tes4_rec_flags(
                b"REFR",
                door_b_a,
                0x0400,
                &[
                    sub(b"NAME", &door_plain.to_le_bytes()),
                    sub(b"XTEL", &xtel_bytes(door_a_b, [40.0, 0.0, 0.0])),
                    sub(b"DATA", &pose_bytes([0.0, 0.0, 0.0])),
                ]
                .concat(),
            ),
            tes4_rec_flags(
                b"REFR",
                door_b_c,
                0x0400,
                &[
                    sub(b"NAME", &door_scripted.to_le_bytes()),
                    sub(b"XTEL", &xtel_bytes(door_c_b, [0.0, 0.0, 0.0])),
                    sub(b"DATA", &pose_bytes([50.0, 0.0, 0.0])),
                ]
                .concat(),
            ),
            pgrd_record(b + 41, &[[0.0, 0.0, 0.0], [50.0, 0.0, 0.0]], &[(0, 1)]),
        ]
        .concat();
        let c_kids = [
            tes4_rec_flags(
                b"REFR",
                door_c_b,
                0x0400,
                &[
                    sub(b"NAME", &door_plain.to_le_bytes()),
                    sub(b"XTEL", &xtel_bytes(door_b_c, [50.0, 0.0, 0.0])),
                    sub(b"DATA", &pose_bytes([0.0, 0.0, 0.0])),
                ]
                .concat(),
            ),
            tes4_rec_flags(
                b"REFR",
                marker_c,
                0x0400,
                &[
                    sub(b"NAME", &stat_base.to_le_bytes()),
                    sub(b"DATA", &pose_bytes([40.0, 0.0, 0.0])),
                ]
                .concat(),
            ),
            pgrd_record(b + 42, &[[0.0, 0.0, 0.0], [40.0, 0.0, 0.0]], &[(0, 1)]),
        ]
        .concat();

        let mut cells = Vec::new();
        for (cid, edid, kids) in [
            (cell_a, "C3CellA", a_kids),
            (cell_b, "C3CellB", b_kids),
            (cell_c, "C3CellC", c_kids),
        ] {
            cells.extend(tes4_rec(
                b"CELL",
                cid,
                &[sub(b"EDID", &cstr(edid)), sub(b"DATA", &[1])].concat(),
            ));
            cells.extend(tes4_grup(
                cid.to_le_bytes(),
                6,
                &tes4_grup(cid.to_le_bytes(), 8, &kids),
            ));
        }

        let plugin = tes4_plugin(
            "C3H1MultiHopTest.esm",
            &[
                (b"GLOB", globs),
                (b"SCPT", scpt),
                (b"PACK", pack),
                (b"NPC_", npc),
                (b"DOOR", doors_rec),
                (b"STAT", stat),
                (b"CELL", cells),
            ],
        );
        let plugins = [plugin];
        let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
        let index = fnv_world::WorldIndex::build(&lo, &schema);
        let mut nav = NavGraph::default();
        let grid = PathGrids::load(&lo, &schema, &index, &mut nav);

        let mut sc = ScriptState::over_plugins(&plugins);
        let g = &mut sc.rt.as_mut().unwrap().game;
        g.cfg.package_interval = Some(1.0);
        g.set_loaded(std::collections::BTreeSet::new());

        let mut sched = crate::resident_schedule::Schedule::default();
        let res = || [crate::resident_schedule::Resident {
            actor: FormId(actor),
            speed: 300.0, // enough for A->B (40u) + B->C (50u) + C->marker (40u) in one 1s tick
            drawn: false,
            held: false,
        }];
        sched.tick(g, Some(&grid), &nav, res(), 1.0, None);

        assert_eq!(
            g.world.global(FormId(glob_seen_b)).unwrap_or(0.0),
            1.0,
            "hop-2 script must observe authoritative actor cell B (permit={permit_hop2})"
        );
        assert_eq!(
            g.world.global(FormId(glob_hits)).unwrap_or(0.0),
            1.0,
            "hop-2 script must run exactly once (permit={permit_hop2})"
        );
        if permit_hop2 {
            assert_eq!(
                g.cell_of(FormId(actor)),
                Some(FormId(cell_c)),
                "2-hop A->B->C with permitted scripted hop 2 must commit into cell C"
            );
            // Expire gate cache and tick again -> already arrived, counter stays 1!
            g.time += 30.0;
            sched.tick(g, Some(&grid), &nav, res(), 1.0, None);
            assert_eq!(
                g.world.global(FormId(glob_hits)).unwrap_or(0.0),
                1.0,
                "counter must stay stable at 1 after gate expiry once arrived"
            );
        } else {
            assert_eq!(
                g.cell_of(FormId(actor)),
                Some(FormId(cell_b)),
                "hop-2 refusal must preserve committed hop-1 progress at cell B"
            );
        }
    }
}

#[test]
fn t137b_c3_h2_post_script_actor_and_marker_setpos_prevent_stale_commit() {
    let schema = load_oblivion_schema();
    let b = 0x0073_0000u32;
    let scpt_move_actor = b + 1;
    let scpt_move_marker = b + 2;
    let door_move_actor = b + 3;
    let door_move_marker = b + 4;
    let door_plain = b + 5;
    let stat_base = b + 6;
    let npc_base = b + 7;
    let pkg_escort = b + 8;
    let pkg_travel = b + 9;
    let actor = b + 10;
    let cell_a = b + 20;
    let cell_b = b + 21;
    let cell_c = b + 22;
    let door_a_b = b + 30;
    let door_b_a = b + 31;
    let door_c_b = b + 32;
    let door_b_c = b + 33;
    let marker_b = b + 34;

    // Script 1: permitted door calls SetPos X -900 on actor (beyond leash 200) with unchanged Escort pkg!
    let scpt1 = compile_scpt(
        scpt_move_actor,
        "C3MoveActorScpt",
        "scn C3MoveActorScpt\nbegin onActivate\nC3H2ActorRef.SetPos X -900\nactivate\nend\n",
        &[("C3H2ActorRef", actor, *b"ACHR")],
    );
    // Script 2: permitted door calls SetPos X 350 on Travel target marker inside loaded Cell B!
    let scpt2 = compile_scpt(
        scpt_move_marker,
        "C3MoveMarkerScpt",
        "scn C3MoveMarkerScpt\nbegin onActivate\nC3H2MarkerRef.SetPos X 350\nactivate\nend\n",
        &[("C3H2MarkerRef", marker_b, *b"REFR")],
    );
    let doors_rec = [
        tes4_rec(
            b"DOOR",
            door_move_actor,
            &[
                sub(b"EDID", &cstr("C3MoveActorDoor")),
                sub(b"SCRI", &scpt_move_actor.to_le_bytes()),
            ]
            .concat(),
        ),
        tes4_rec(
            b"DOOR",
            door_move_marker,
            &[
                sub(b"EDID", &cstr("C3MoveMarkerDoor")),
                sub(b"SCRI", &scpt_move_marker.to_le_bytes()),
            ]
            .concat(),
        ),
        tes4_rec(b"DOOR", door_plain, &sub(b"EDID", &cstr("C3H2PlainDoor"))),
    ]
    .concat();
    let stat = tes4_rec(b"STAT", stat_base, &sub(b"EDID", &cstr("C3H2Stat")));
    let mut pkdt_escort = [0u8; 8];
    pkdt_escort[4] = 2; // Escort
    let mut pldt_b = [0u8; 12];
    pldt_b[4..8].copy_from_slice(&marker_b.to_le_bytes());
    pldt_b[8..12].copy_from_slice(&32i32.to_le_bytes());
    let mut ptdt_player = [0u8; 12];
    ptdt_player[4..8].copy_from_slice(&FormId::PLAYER_REF.0.to_le_bytes());
    ptdt_player[8..12].copy_from_slice(&200i32.to_le_bytes());
    let mut pkdt_travel = [0u8; 8];
    pkdt_travel[4] = 6; // Travel
    let packs = [
        tes4_rec(
            b"PACK",
            pkg_escort,
            &[
                sub(b"EDID", &cstr("C3H2Escort")),
                sub(b"PKDT", &pkdt_escort),
                sub(b"PLDT", &pldt_b),
                sub(b"PTDT", &ptdt_player),
            ]
            .concat(),
        ),
        tes4_rec(
            b"PACK",
            pkg_travel,
            &[
                sub(b"EDID", &cstr("C3H2Travel")),
                sub(b"PKDT", &pkdt_travel),
                sub(b"PLDT", &pldt_b),
            ]
            .concat(),
        ),
    ]
    .concat();
    let npc = tes4_rec(
        b"NPC_",
        npc_base,
        &[
            sub(b"EDID", &cstr("C3H2Npc")),
            sub(b"PKID", &pkg_escort.to_le_bytes()),
        ]
        .concat(),
    );

    let a_kids = [
        tes4_rec_flags(
            b"ACHR",
            actor,
            0x0400,
            &[
                sub(b"EDID", &cstr("C3H2ActorRef")),
                sub(b"NAME", &npc_base.to_le_bytes()),
                sub(b"DATA", &pose_bytes([20.0, 0.0, 0.0])),
            ]
            .concat(),
        ),
        tes4_rec_flags(
            b"REFR",
            door_a_b,
            0x0400,
            &[
                sub(b"NAME", &door_move_actor.to_le_bytes()),
                sub(b"XTEL", &xtel_bytes(door_b_a, [0.0, 0.0, 0.0])),
                sub(b"DATA", &pose_bytes([50.0, 0.0, 0.0])),
            ]
            .concat(),
        ),
        pgrd_record(b + 40, &[[0.0, 0.0, 0.0], [50.0, 0.0, 0.0]], &[(0, 1)]),
    ]
    .concat();
    let c_kids = [
        tes4_rec_flags(
            b"REFR",
            door_c_b,
            0x0400,
            &[
                sub(b"NAME", &door_move_marker.to_le_bytes()),
                sub(b"XTEL", &xtel_bytes(door_b_c, [0.0, 0.0, 0.0])),
                sub(b"DATA", &pose_bytes([50.0, 0.0, 0.0])),
            ]
            .concat(),
        ),
        pgrd_record(b + 42, &[[0.0, 0.0, 0.0], [50.0, 0.0, 0.0]], &[(0, 1)]),
    ]
    .concat();
    let b_kids = [
        tes4_rec_flags(
            b"REFR",
            door_b_a,
            0x0400,
            &[
                sub(b"NAME", &door_plain.to_le_bytes()),
                sub(b"XTEL", &xtel_bytes(door_a_b, [50.0, 0.0, 0.0])),
                sub(b"DATA", &pose_bytes([0.0, 0.0, 0.0])),
            ]
            .concat(),
        ),
        tes4_rec_flags(
            b"REFR",
            door_b_c,
            0x0400,
            &[
                sub(b"NAME", &door_plain.to_le_bytes()),
                sub(b"XTEL", &xtel_bytes(door_c_b, [50.0, 0.0, 0.0])),
                sub(b"DATA", &pose_bytes([0.0, 0.0, 0.0])),
            ]
            .concat(),
        ),
        tes4_rec_flags(
            b"REFR",
            marker_b,
            0x0400,
            &[
                sub(b"EDID", &cstr("C3H2MarkerRef")),
                sub(b"NAME", &stat_base.to_le_bytes()),
                sub(b"DATA", &pose_bytes([100.0, 0.0, 0.0])),
            ]
            .concat(),
        ),
        pgrd_record(
            b + 41,
            &[[0.0, 0.0, 0.0], [100.0, 0.0, 0.0], [350.0, 0.0, 0.0]],
            &[(0, 1), (1, 2)],
        ),
    ]
    .concat();

    let mut cells = Vec::new();
    for (cid, edid, kids) in [
        (cell_a, "C3H2CellA", a_kids),
        (cell_b, "C3H2CellB", b_kids),
        (cell_c, "C3H2CellC", c_kids),
    ] {
        cells.extend(tes4_rec(
            b"CELL",
            cid,
            &[sub(b"EDID", &cstr(edid)), sub(b"DATA", &[1])].concat(),
        ));
        cells.extend(tes4_grup(
            cid.to_le_bytes(),
            6,
            &tes4_grup(cid.to_le_bytes(), 8, &kids),
        ));
    }

    let plugin = tes4_plugin(
        "C3H2PostScriptPoseTest.esm",
        &[
            (b"SCPT", [scpt1, scpt2].concat()),
            (b"PACK", packs),
            (b"NPC_", npc),
            (b"DOOR", doors_rec),
            (b"STAT", stat),
            (b"CELL", cells),
        ],
    );
    let plugins = [plugin];
    let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
    let index = fnv_world::WorldIndex::build(&lo, &schema);
    let mut nav = NavGraph::default();
    let grid = PathGrids::load(&lo, &schema, &index, &mut nav);

    let mut sc = ScriptState::over_plugins(&plugins);
    let g = &mut sc.rt.as_mut().unwrap().game;
    g.cfg.package_interval = Some(1.0);
    g.evaluate_package(FormId(actor));
    g.world.get(FormId::PLAYER_REF).unwrap().cell = Some(FormId(cell_b));
    g.world.get(FormId::PLAYER_REF).unwrap().pos = [0.0, 0.0, 0.0];

    // 1. Unspawned Escort: permitted script moves actor via SetPos X -900 (> leash 200)
    //    while keeping Escort pkg active -> abort crossing AND preserve script's -900 pose!
    let mut unspawned = OblivionNpcAiState {
        form_id: FormId(actor),
        cell_id: cell_a,
        space: Some(Space::Interior(cell_a)),
        pos: [20.0, 0.0, 0.0],
        current_package: Some(OblivionPackageType::Escort),
        authoritative_package_id: Some(FormId(pkg_escort)),
        escort_target: Some(FormId::PLAYER_REF),
        escort_limits: Some((200.0, 32.0)),
        ..Default::default()
    };
    assert!(
        advance_unspawned_escort_through_exit(
            g,
            &mut unspawned,
            Space::Interior(cell_b),
            [0.0, 0.0, 0.0],
            200.0,
        )
        .is_none(),
        "permitted script calling SetPos beyond leash must abort unspawned escort crossing"
    );
    assert_eq!(g.cell_of(FormId(actor)), Some(FormId(cell_a)));
    assert!(
        (g.world.peek(FormId(actor)).unwrap().pos[0] - (-900.0)).abs() < 1e-3,
        "script's SetPos X -900 must be preserved, not overwritten"
    );

    // 2. Bound migration: permitted script moves Travel target marker inside loaded Cell B
    //    from x=100 to x=350 (unchanged pkg_travel!) -> must NOT commit stale x=100 or call arrive!
    g.set_actor_place(FormId(actor), Some(FormId(cell_c)), [20.0, 0.0, 0.0], 0.0)
        .unwrap();
    g.extra.entry(FormId(actor)).or_default().script_package = Some(FormId(pkg_travel));
    g.evaluate_package(FormId(actor));
    g.set_loaded([FormId(cell_b)].into_iter().collect());
    assert!(
        crate::resident_schedule::place_bound_resident(g, &grid, &nav, FormId(actor)).is_none(),
        "bound migration must abort instead of committing stale candidate_pose when marker moved during activation"
    );
    assert_eq!(g.cell_of(FormId(actor)), Some(FormId(cell_c)));
    assert!(
        !g.extra[&FormId(actor)].package_goal_met,
        "stale arrive/package_goal_met must NOT fire when marker moved during activation"
    );
    assert!(
        (g.world.peek(FormId(marker_b)).unwrap().pos[0] - 350.0).abs() < 1e-3,
        "marker must now be at its script-updated x=350"
    );

    // Next attempt (marker is now stable at x=350): commits cleanly at NEW marker pose x=350!
    let placed = crate::resident_schedule::place_bound_resident(g, &grid, &nav, FormId(actor))
        .expect("subsequent bound migration with stable moved marker must place at new x=350");
    assert_eq!(placed.to_cell, FormId(cell_b));
    assert!(
        (placed.to_pos[0] - 350.0).abs() < 1e-3,
        "placed position must match new marker x=350, got {:?}",
        placed.to_pos
    );
}

#[test]
fn t137b_c3_h3_refusing_first_exit_script_revalidates_parallel_unscripted_exit() {
    // Variant 0: refusing first door runs `AltDoorRef.Lock 100` -> actor stays put!
    // Variant 1: refusing first door runs `AltDoorRef.Disable` -> actor stays put!
    // Variant 2: refusing first door leaves `AltDoorRef` intact -> actor crosses AltDoorRef!
    for (idx, action) in ["lock", "disable", "unaffected"].into_iter().enumerate() {
        let b = 0x0075_0000u32 + (idx as u32) * 0x1000;
        let scpt_refuse = b + 1;
        let door_refuse_base = b + 2;
        let door_plain_base = b + 3;
        let stat_base = b + 4;
        let npc_base = b + 5;
        let pkg_escort = b + 6;
        let actor = b + 10;
        let cell_a = b + 20;
        let cell_b = b + 21;
        let door_near = b + 30; // closer (x=30), scripted refusing
        let door_near_back = b + 31;
        let door_alt = b + 32; // slightly farther (x=45), UNSCRIPTED parallel exit!
        let door_alt_back = b + 33;
        let marker_b = b + 34;

        let src = match action {
            "lock" => "scn C3H3RefuseScpt\nbegin onActivate\nC3AltDoorRef.Lock 100\nend\n",
            "disable" => "scn C3H3RefuseScpt\nbegin onActivate\nC3AltDoorRef.Disable\nend\n",
            _ => "scn C3H3RefuseScpt\nbegin onActivate\nend\n",
        };
        let scpt = compile_scpt(
            scpt_refuse,
            "C3H3RefuseScpt",
            src,
            &[("C3AltDoorRef", door_alt, *b"REFR")],
        );
        let doors_rec = [
            tes4_rec(
                b"DOOR",
                door_refuse_base,
                &[
                    sub(b"EDID", &cstr("C3H3RefuseDoor")),
                    sub(b"SCRI", &scpt_refuse.to_le_bytes()),
                ]
                .concat(),
            ),
            tes4_rec(b"DOOR", door_plain_base, &sub(b"EDID", &cstr("C3H3PlainDoor"))),
        ]
        .concat();
        let stat = tes4_rec(b"STAT", stat_base, &sub(b"EDID", &cstr("C3H3Stat")));
        let mut pkdt_escort = [0u8; 8];
        pkdt_escort[4] = 2;
        let mut pldt_b = [0u8; 12];
        pldt_b[4..8].copy_from_slice(&marker_b.to_le_bytes());
        pldt_b[8..12].copy_from_slice(&32i32.to_le_bytes());
        let mut ptdt_player = [0u8; 12];
        ptdt_player[4..8].copy_from_slice(&FormId::PLAYER_REF.0.to_le_bytes());
        ptdt_player[8..12].copy_from_slice(&200i32.to_le_bytes());
        let pack = tes4_rec(
            b"PACK",
            pkg_escort,
            &[
                sub(b"EDID", &cstr("C3H3Escort")),
                sub(b"PKDT", &pkdt_escort),
                sub(b"PLDT", &pldt_b),
                sub(b"PTDT", &ptdt_player),
            ]
            .concat(),
        );
        let npc = tes4_rec(
            b"NPC_",
            npc_base,
            &[
                sub(b"EDID", &cstr("C3H3Npc")),
                sub(b"PKID", &pkg_escort.to_le_bytes()),
            ]
            .concat(),
        );

        let a_kids = [
            tes4_rec_flags(
                b"ACHR",
                actor,
                0x0400,
                &[
                    sub(b"NAME", &npc_base.to_le_bytes()),
                    sub(b"DATA", &pose_bytes([20.0, 0.0, 0.0])),
                ]
                .concat(),
            ),
            tes4_rec_flags(
                b"REFR",
                door_near,
                0x0400,
                &[
                    sub(b"NAME", &door_refuse_base.to_le_bytes()),
                    sub(b"XTEL", &xtel_bytes(door_near_back, [0.0, 0.0, 0.0])),
                    sub(b"DATA", &pose_bytes([30.0, 0.0, 0.0])),
                ]
                .concat(),
            ),
            tes4_rec_flags(
                b"REFR",
                door_alt,
                0x0400,
                &[
                    sub(b"EDID", &cstr("C3AltDoorRef")),
                    sub(b"NAME", &door_plain_base.to_le_bytes()),
                    sub(b"XTEL", &xtel_bytes(door_alt_back, [10.0, 0.0, 0.0])),
                    sub(b"DATA", &pose_bytes([45.0, 0.0, 0.0])),
                ]
                .concat(),
            ),
            pgrd_record(
                b + 40,
                &[[20.0, 0.0, 0.0], [30.0, 0.0, 0.0], [45.0, 0.0, 0.0]],
                &[(0, 1), (0, 2)],
            ),
        ]
        .concat();
        let b_kids = [
            tes4_rec_flags(
                b"REFR",
                door_near_back,
                0x0400,
                &[
                    sub(b"NAME", &door_plain_base.to_le_bytes()),
                    sub(b"XTEL", &xtel_bytes(door_near, [30.0, 0.0, 0.0])),
                    sub(b"DATA", &pose_bytes([0.0, 0.0, 0.0])),
                ]
                .concat(),
            ),
            tes4_rec_flags(
                b"REFR",
                door_alt_back,
                0x0400,
                &[
                    sub(b"NAME", &door_plain_base.to_le_bytes()),
                    sub(b"XTEL", &xtel_bytes(door_alt, [45.0, 0.0, 0.0])),
                    sub(b"DATA", &pose_bytes([10.0, 0.0, 0.0])),
                ]
                .concat(),
            ),
            tes4_rec_flags(
                b"REFR",
                marker_b,
                0x0400,
                &[
                    sub(b"NAME", &stat_base.to_le_bytes()),
                    sub(b"DATA", &pose_bytes([60.0, 0.0, 0.0])),
                ]
                .concat(),
            ),
            pgrd_record(
                b + 41,
                &[[0.0, 0.0, 0.0], [10.0, 0.0, 0.0], [60.0, 0.0, 0.0]],
                &[(0, 1), (1, 2)],
            ),
        ]
        .concat();

        let mut cells = Vec::new();
        for (cid, edid, kids) in [(cell_a, "C3H3CellA", a_kids), (cell_b, "C3H3CellB", b_kids)] {
            cells.extend(tes4_rec(
                b"CELL",
                cid,
                &[sub(b"EDID", &cstr(edid)), sub(b"DATA", &[1])].concat(),
            ));
            cells.extend(tes4_grup(
                cid.to_le_bytes(),
                6,
                &tes4_grup(cid.to_le_bytes(), 8, &kids),
            ));
        }

        let plugin = tes4_plugin(
            "C3H3ParallelExitTest.esm",
            &[
                (b"SCPT", scpt),
                (b"PACK", pack),
                (b"NPC_", npc),
                (b"DOOR", doors_rec),
                (b"STAT", stat),
                (b"CELL", cells),
            ],
        );
        let plugins = [plugin];
        let mut sc = ScriptState::over_plugins(&plugins);
        let g = &mut sc.rt.as_mut().unwrap().game;
        g.cfg.package_interval = Some(1.0);
        g.evaluate_package(FormId(actor));
        g.world.get(FormId::PLAYER_REF).unwrap().cell = Some(FormId(cell_b));
        g.world.get(FormId::PLAYER_REF).unwrap().pos = [5.0, 0.0, 0.0];

        let mut unspawned = OblivionNpcAiState {
            form_id: FormId(actor),
            cell_id: cell_a,
            space: Some(Space::Interior(cell_a)),
            pos: [20.0, 0.0, 0.0],
            current_package: Some(OblivionPackageType::Escort),
            authoritative_package_id: Some(FormId(pkg_escort)),
            escort_target: Some(FormId::PLAYER_REF),
            escort_limits: Some((200.0, 32.0)),
            ..Default::default()
        };
        let res = advance_unspawned_escort_through_exit(
            g,
            &mut unspawned,
            Space::Interior(cell_b),
            [5.0, 0.0, 0.0],
            200.0,
        );
        if action == "unaffected" {
            assert_eq!(
                res.map(|(d, c, _)| (d, c)),
                Some((FormId(door_alt), cell_b)),
                "unaffected parallel unscripted exit must still succeed when first exit refuses"
            );
            assert_eq!(g.cell_of(FormId(actor)), Some(FormId(cell_b)));
        } else {
            assert!(
                res.is_none(),
                "parallel unscripted exit mutated via `{action}` by refusing first door must be rejected"
            );
            assert_eq!(g.cell_of(FormId(actor)), Some(FormId(cell_a)));
        }
    }
}

// ---------------------------------------------------------------------------
// T137B Cycle-4 Audit Counterexample Regressions (H2a, H2b)
// ---------------------------------------------------------------------------

#[test]
fn t137b_c4_h2a_one_way_door_uses_live_pivot_on_discovery_and_revalidation() {
    // Parallel-door fixture where `door_alt` is NONRECIPROCAL (partner `door_alt_back` omits
    // return XTEL). Exercises:
    //  1) script-moved one-way alternate (`SetPos X 900` by refusing door 1) -> rejected!
    //  2) pre-moved one-way alternate (`world.get(door_alt).pos[0] = 900.0` before discovery) -> rejected!
    //  3) unchanged one-way alternate (stays at `X=45`, within leash `200`) -> crosses cleanly!
    for (idx, mode) in ["script_moved", "pre_moved", "unchanged"].into_iter().enumerate() {
        let b = 0x0078_0000u32 + (idx as u32) * 0x1000;
        let scpt_refuse = b + 1;
        let door_refuse_base = b + 2;
        let door_plain_base = b + 3;
        let stat_base = b + 4;
        let npc_base = b + 5;
        let pkg_escort = b + 6;
        let actor = b + 10;
        let cell_a = b + 20;
        let cell_b = b + 21;
        let door_near = b + 30;
        let door_near_back = b + 31;
        let door_alt = b + 32; // authored X=45, nonreciprocal (door_alt_back has NO XTEL!)
        let door_alt_back = b + 33;
        let marker_b = b + 34;

        let src = if mode == "script_moved" {
            "scn C4H2aRefuseScpt\nbegin onActivate\nC4AltDoorRef.SetPos X 900\nend\n"
        } else {
            "scn C4H2aRefuseScpt\nbegin onActivate\nend\n"
        };
        let scpt = compile_scpt(
            scpt_refuse,
            "C4H2aRefuseScpt",
            src,
            &[("C4AltDoorRef", door_alt, *b"REFR")],
        );
        let doors_rec = [
            tes4_rec(
                b"DOOR",
                door_refuse_base,
                &[
                    sub(b"EDID", &cstr("C4H2aRefuseDoor")),
                    sub(b"SCRI", &scpt_refuse.to_le_bytes()),
                ]
                .concat(),
            ),
            tes4_rec(b"DOOR", door_plain_base, &sub(b"EDID", &cstr("C4H2aPlainDoor"))),
        ]
        .concat();
        let stat = tes4_rec(b"STAT", stat_base, &sub(b"EDID", &cstr("C4H2aStat")));
        let mut pkdt_escort = [0u8; 8];
        pkdt_escort[4] = 2;
        let mut pldt_b = [0u8; 12];
        pldt_b[4..8].copy_from_slice(&marker_b.to_le_bytes());
        pldt_b[8..12].copy_from_slice(&32i32.to_le_bytes());
        let mut ptdt_player = [0u8; 12];
        ptdt_player[4..8].copy_from_slice(&FormId::PLAYER_REF.0.to_le_bytes());
        ptdt_player[8..12].copy_from_slice(&200i32.to_le_bytes());
        let pack = tes4_rec(
            b"PACK",
            pkg_escort,
            &[
                sub(b"EDID", &cstr("C4H2aEscort")),
                sub(b"PKDT", &pkdt_escort),
                sub(b"PLDT", &pldt_b),
                sub(b"PTDT", &ptdt_player),
            ]
            .concat(),
        );
        let npc = tes4_rec(
            b"NPC_",
            npc_base,
            &[
                sub(b"EDID", &cstr("C4H2aNpc")),
                sub(b"PKID", &pkg_escort.to_le_bytes()),
            ]
            .concat(),
        );

        let a_kids = [
            tes4_rec_flags(
                b"ACHR",
                actor,
                0x0400,
                &[
                    sub(b"NAME", &npc_base.to_le_bytes()),
                    sub(b"DATA", &pose_bytes([20.0, 0.0, 0.0])),
                ]
                .concat(),
            ),
            tes4_rec_flags(
                b"REFR",
                door_near,
                0x0400,
                &[
                    sub(b"NAME", &door_refuse_base.to_le_bytes()),
                    sub(b"XTEL", &xtel_bytes(door_near_back, [0.0, 0.0, 0.0])),
                    sub(b"DATA", &pose_bytes([30.0, 0.0, 0.0])),
                ]
                .concat(),
            ),
            tes4_rec_flags(
                b"REFR",
                door_alt,
                0x0400,
                &[
                    sub(b"EDID", &cstr("C4AltDoorRef")),
                    sub(b"NAME", &door_plain_base.to_le_bytes()),
                    sub(b"XTEL", &xtel_bytes(door_alt_back, [10.0, 0.0, 0.0])),
                    sub(b"DATA", &pose_bytes([45.0, 0.0, 0.0])),
                ]
                .concat(),
            ),
            pgrd_record(
                b + 40,
                &[[20.0, 0.0, 0.0], [30.0, 0.0, 0.0], [45.0, 0.0, 0.0]],
                &[(0, 1), (0, 2)],
            ),
        ]
        .concat();
        // Partner `door_alt_back` deliberately OMITS return XTEL (one-way nonreciprocal door!).
        let b_kids = [
            tes4_rec_flags(
                b"REFR",
                door_near_back,
                0x0400,
                &[
                    sub(b"NAME", &door_plain_base.to_le_bytes()),
                    sub(b"XTEL", &xtel_bytes(door_near, [30.0, 0.0, 0.0])),
                    sub(b"DATA", &pose_bytes([0.0, 0.0, 0.0])),
                ]
                .concat(),
            ),
            tes4_rec_flags(
                b"REFR",
                door_alt_back,
                0x0400,
                &[
                    sub(b"NAME", &door_plain_base.to_le_bytes()),
                    sub(b"DATA", &pose_bytes([10.0, 0.0, 0.0])),
                ]
                .concat(),
            ),
            tes4_rec_flags(
                b"REFR",
                marker_b,
                0x0400,
                &[
                    sub(b"NAME", &stat_base.to_le_bytes()),
                    sub(b"DATA", &pose_bytes([60.0, 0.0, 0.0])),
                ]
                .concat(),
            ),
            pgrd_record(
                b + 41,
                &[[0.0, 0.0, 0.0], [10.0, 0.0, 0.0], [60.0, 0.0, 0.0]],
                &[(0, 1), (1, 2)],
            ),
        ]
        .concat();

        let mut cells = Vec::new();
        for (cid, edid, kids) in [(cell_a, "C4H2aCellA", a_kids), (cell_b, "C4H2aCellB", b_kids)] {
            cells.extend(tes4_rec(
                b"CELL",
                cid,
                &[sub(b"EDID", &cstr(edid)), sub(b"DATA", &[1])].concat(),
            ));
            cells.extend(tes4_grup(
                cid.to_le_bytes(),
                6,
                &tes4_grup(cid.to_le_bytes(), 8, &kids),
            ));
        }

        let plugin = tes4_plugin(
            "C4H2aOneWayPivotTest.esm",
            &[
                (b"SCPT", scpt),
                (b"PACK", pack),
                (b"NPC_", npc),
                (b"DOOR", doors_rec),
                (b"STAT", stat),
                (b"CELL", cells),
            ],
        );
        let plugins = [plugin];
        let mut sc = ScriptState::over_plugins(&plugins);
        let g = &mut sc.rt.as_mut().unwrap().game;
        g.cfg.package_interval = Some(1.0);
        g.evaluate_package(FormId(actor));
        g.world.get(FormId::PLAYER_REF).unwrap().cell = Some(FormId(cell_b));
        g.world.get(FormId::PLAYER_REF).unwrap().pos = [5.0, 0.0, 0.0];

        if mode == "pre_moved" {
            // Move the nonreciprocal one-way door to X=900 BEFORE discovery!
            g.world.get(FormId(door_alt)).unwrap().pos = [900.0, 0.0, 0.0];
        }

        let mut unspawned = OblivionNpcAiState {
            form_id: FormId(actor),
            cell_id: cell_a,
            space: Some(Space::Interior(cell_a)),
            pos: [20.0, 0.0, 0.0],
            current_package: Some(OblivionPackageType::Escort),
            authoritative_package_id: Some(FormId(pkg_escort)),
            escort_target: Some(FormId::PLAYER_REF),
            escort_limits: Some((200.0, 32.0)),
            ..Default::default()
        };
        let res = advance_unspawned_escort_through_exit(
            g,
            &mut unspawned,
            Space::Interior(cell_b),
            [5.0, 0.0, 0.0],
            200.0,
        );
        if mode == "unchanged" {
            assert_eq!(
                res.map(|(d, c, _)| (d, c)),
                Some((FormId(door_alt), cell_b)),
                "unchanged nonreciprocal one-way alternate exit within leash must cross cleanly"
            );
            assert_eq!(g.cell_of(FormId(actor)), Some(FormId(cell_b)));
        } else {
            assert!(
                res.is_none(),
                "one-way door moved to X=900 ({mode}) must use live materialized pivot and reject crossing"
            );
            assert_eq!(g.cell_of(FormId(actor)), Some(FormId(cell_a)));
            assert!(
                (g.world.peek(FormId(door_alt)).unwrap().pos[0] - 900.0).abs() < 1e-3,
                "moved one-way door must be at X=900 ({mode})"
            );
        }
    }
}

#[test]
fn t137b_c4_h2b_preserves_near_and_far_actor_script_relocations() {
    // Exercises ALL 5 cases on a two-exit room (near scripted door + parallel unscripted alt):
    //  1) permitted + near SetPos X=-90 (STILL inside 200u leash!) -> abort & preserve X=-90!
    //  2) permitted + far  SetPos X=-900 (beyond 200u leash)        -> abort & preserve X=-900!
    //  3) refused   + near SetPos X=-90 (parallel alt exists!)      -> abort & preserve X=-90 (do NOT cross alt)!
    //  4) refused   + far  SetPos X=-900 (parallel alt exists!)     -> abort & preserve X=-900!
    //  5) permitted + unchanged actor                               -> crosses cleanly into cell B!
    let cases = [
        ("permitted_near", true, Some(-90.0f32)),
        ("permitted_far", true, Some(-900.0f32)),
        ("refused_near", false, Some(-90.0f32)),
        ("refused_far", false, Some(-900.0f32)),
        ("permitted_unchanged", true, None),
    ];
    for (idx, (label, permit, move_x)) in cases.into_iter().enumerate() {
        let b = 0x007B_0000u32 + (idx as u32) * 0x1000;
        let scpt_door = b + 1;
        let door_script_base = b + 2;
        let door_plain_base = b + 3;
        let stat_base = b + 4;
        let npc_base = b + 5;
        let pkg_escort = b + 6;
        let actor = b + 10;
        let cell_a = b + 20;
        let cell_b = b + 21;
        let door_near = b + 30;
        let door_near_back = b + 31;
        let door_alt = b + 32;
        let door_alt_back = b + 33;
        let marker_b = b + 34;

        let mut src = String::from("scn C4H2bScpt\nbegin onActivate\n");
        if let Some(x) = move_x {
            src.push_str(&format!("C4H2bActorRef.SetPos X {x}\n"));
        }
        if permit {
            src.push_str("activate\n");
        }
        src.push_str("end\n");
        let scpt = compile_scpt(
            scpt_door,
            "C4H2bScpt",
            &src,
            &[("C4H2bActorRef", actor, *b"ACHR")],
        );
        let doors_rec = [
            tes4_rec(
                b"DOOR",
                door_script_base,
                &[
                    sub(b"EDID", &cstr("C4H2bScriptDoor")),
                    sub(b"SCRI", &scpt_door.to_le_bytes()),
                ]
                .concat(),
            ),
            tes4_rec(b"DOOR", door_plain_base, &sub(b"EDID", &cstr("C4H2bPlainDoor"))),
        ]
        .concat();
        let stat = tes4_rec(b"STAT", stat_base, &sub(b"EDID", &cstr("C4H2bStat")));
        let mut pkdt_escort = [0u8; 8];
        pkdt_escort[4] = 2;
        let mut pldt_b = [0u8; 12];
        pldt_b[4..8].copy_from_slice(&marker_b.to_le_bytes());
        pldt_b[8..12].copy_from_slice(&32i32.to_le_bytes());
        let mut ptdt_player = [0u8; 12];
        ptdt_player[4..8].copy_from_slice(&FormId::PLAYER_REF.0.to_le_bytes());
        ptdt_player[8..12].copy_from_slice(&200i32.to_le_bytes());
        let pack = tes4_rec(
            b"PACK",
            pkg_escort,
            &[
                sub(b"EDID", &cstr("C4H2bEscort")),
                sub(b"PKDT", &pkdt_escort),
                sub(b"PLDT", &pldt_b),
                sub(b"PTDT", &ptdt_player),
            ]
            .concat(),
        );
        let npc = tes4_rec(
            b"NPC_",
            npc_base,
            &[
                sub(b"EDID", &cstr("C4H2bNpc")),
                sub(b"PKID", &pkg_escort.to_le_bytes()),
            ]
            .concat(),
        );

        let a_kids = [
            tes4_rec_flags(
                b"ACHR",
                actor,
                0x0400,
                &[
                    sub(b"EDID", &cstr("C4H2bActorRef")),
                    sub(b"NAME", &npc_base.to_le_bytes()),
                    sub(b"DATA", &pose_bytes([20.0, 0.0, 0.0])),
                ]
                .concat(),
            ),
            tes4_rec_flags(
                b"REFR",
                door_near,
                0x0400,
                &[
                    sub(b"NAME", &door_script_base.to_le_bytes()),
                    sub(b"XTEL", &xtel_bytes(door_near_back, [0.0, 0.0, 0.0])),
                    sub(b"DATA", &pose_bytes([50.0, 0.0, 0.0])),
                ]
                .concat(),
            ),
            tes4_rec_flags(
                b"REFR",
                door_alt,
                0x0400,
                &[
                    sub(b"NAME", &door_plain_base.to_le_bytes()),
                    sub(b"XTEL", &xtel_bytes(door_alt_back, [10.0, 0.0, 0.0])),
                    sub(b"DATA", &pose_bytes([60.0, 0.0, 0.0])),
                ]
                .concat(),
            ),
            pgrd_record(
                b + 40,
                &[[20.0, 0.0, 0.0], [50.0, 0.0, 0.0], [60.0, 0.0, 0.0]],
                &[(0, 1), (0, 2)],
            ),
        ]
        .concat();
        let b_kids = [
            tes4_rec_flags(
                b"REFR",
                door_near_back,
                0x0400,
                &[
                    sub(b"NAME", &door_plain_base.to_le_bytes()),
                    sub(b"XTEL", &xtel_bytes(door_near, [50.0, 0.0, 0.0])),
                    sub(b"DATA", &pose_bytes([0.0, 0.0, 0.0])),
                ]
                .concat(),
            ),
            tes4_rec_flags(
                b"REFR",
                door_alt_back,
                0x0400,
                &[
                    sub(b"NAME", &door_plain_base.to_le_bytes()),
                    sub(b"XTEL", &xtel_bytes(door_alt, [60.0, 0.0, 0.0])),
                    sub(b"DATA", &pose_bytes([10.0, 0.0, 0.0])),
                ]
                .concat(),
            ),
            tes4_rec_flags(
                b"REFR",
                marker_b,
                0x0400,
                &[
                    sub(b"NAME", &stat_base.to_le_bytes()),
                    sub(b"DATA", &pose_bytes([80.0, 0.0, 0.0])),
                ]
                .concat(),
            ),
            pgrd_record(
                b + 41,
                &[[0.0, 0.0, 0.0], [10.0, 0.0, 0.0], [80.0, 0.0, 0.0]],
                &[(0, 1), (1, 2)],
            ),
        ]
        .concat();

        let mut cells = Vec::new();
        for (cid, edid, kids) in [(cell_a, "C4H2bCellA", a_kids), (cell_b, "C4H2bCellB", b_kids)] {
            cells.extend(tes4_rec(
                b"CELL",
                cid,
                &[sub(b"EDID", &cstr(edid)), sub(b"DATA", &[1])].concat(),
            ));
            cells.extend(tes4_grup(
                cid.to_le_bytes(),
                6,
                &tes4_grup(cid.to_le_bytes(), 8, &kids),
            ));
        }

        let plugin = tes4_plugin(
            "C4H2bShortMoveTest.esm",
            &[
                (b"SCPT", scpt),
                (b"PACK", pack),
                (b"NPC_", npc),
                (b"DOOR", doors_rec),
                (b"STAT", stat),
                (b"CELL", cells),
            ],
        );
        let plugins = [plugin];
        let mut sc = ScriptState::over_plugins(&plugins);
        let g = &mut sc.rt.as_mut().unwrap().game;
        g.cfg.package_interval = Some(1.0);
        g.evaluate_package(FormId(actor));
        g.world.get(FormId::PLAYER_REF).unwrap().cell = Some(FormId(cell_b));
        g.world.get(FormId::PLAYER_REF).unwrap().pos = [5.0, 0.0, 0.0];

        let mut unspawned = OblivionNpcAiState {
            form_id: FormId(actor),
            cell_id: cell_a,
            space: Some(Space::Interior(cell_a)),
            pos: [20.0, 0.0, 0.0],
            current_package: Some(OblivionPackageType::Escort),
            authoritative_package_id: Some(FormId(pkg_escort)),
            escort_target: Some(FormId::PLAYER_REF),
            escort_limits: Some((200.0, 32.0)),
            ..Default::default()
        };
        let res = advance_unspawned_escort_through_exit(
            g,
            &mut unspawned,
            Space::Interior(cell_b),
            [5.0, 0.0, 0.0],
            200.0,
        );
        if let Some(expected_x) = move_x {
            assert!(
                res.is_none(),
                "{label}: any script relocation (near or far, permitted or refused) must abort escort transfer"
            );
            assert_eq!(g.cell_of(FormId(actor)), Some(FormId(cell_a)));
            assert!(
                (g.world.peek(FormId(actor)).unwrap().pos[0] - expected_x).abs() < 1e-3,
                "{label}: script's SetPos X {expected_x} must be preserved untouched"
            );
        } else {
            assert_eq!(
                res.map(|(d, c, _)| (d, c)),
                Some((FormId(door_near), cell_b)),
                "{label}: unchanged actor on permitted door must cross cleanly"
            );
            assert_eq!(g.cell_of(FormId(actor)), Some(FormId(cell_b)));
        }
    }
}

#[path = "t143b_tests.rs"]
mod t143b_tests;

#[test]
fn nav6_deferred_portal_and_crowd() {
    let schema = load_oblivion_schema();
    let (plugin, actor, _door_lower, door_upper, world_ext, cell_ext_00, cell_int) =
        build_stacked_portal_plugin(0x0045_0000, false, true, false);
    let plugins = [plugin];
    let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
    let index = fnv_world::WorldIndex::build(&lo, &schema);
    let mut nav = NavGraph::default();
    let _grid = PathGrids::load(&lo, &schema, &index, &mut nav);

    let mut sc = ScriptState::over_plugins(&plugins);
    let g = &mut sc.rt.as_mut().unwrap().game;
    g.set_loaded([cell_ext_00].into_iter().collect());

    let mut phys = make_phys();
    // Ground floor + continuous walkable ramp (~29 degrees) from x=-10 (z=0) up to balcony x=490 (z=290)!
    assert!(phys
        .world
        .add_static_box(1, [-150.0, 0.0, -8.0], [160.0, 120.0, 8.0]));
    assert!(phys
        .world
        .add_static_box(2, [210., 0., -8.], [215., 120., 8.]));
    assert!(phys
        .world
        .add_static_box(3, [510.0, 0.0, 282.0], [40.0, 90.0, 8.0]));
    phys.world.update_queries();

    let mut npc = OblivionNpcAiState {
        form_id: actor,
        cell_id: cell_ext_00.0,
        space: Some(Space::World(world_ext.0)),
        pos: [-10.0, 0.0, 0.0],
        package_target_cell: Some(cell_int.0),
        package_target_pos: Some([120.0, 0.0, 0.0]),
        ..Default::default()
    };
    let mut frame = ActorDoorFrame::new(g, &mut phys, Space::World(world_ext.0));
    let portals = frame.load_doors(actor, cell_ext_00.0);
    assert_eq!(portals.len(), 1);

    let mut cache = crate::navmesh::OblivionRuntimeNavCache::default();
    cache.begin_frame_bake_budget(0.);
    let mut lost = 0;
    for _ in 0..50 {
        npc.cross_cell_door_ref = Some(door_upper);
        frame.select_package_portal_with_grids(&mut npc, &portals, None, &[], Some(&mut cache));
        lost += usize::from(npc.cross_cell_door_ref.is_none());
    }
    assert!(cache.total_budget_deferrals > 0);
    assert_eq!(
        lost, 0,
        "pending is not refusal, deferrals={}",
        cache.total_budget_deferrals
    );
}

#[test]
fn nav6_exterior_gridless_travel_prefix() {
    let mut phys = make_phys();
    phys.reset(nvf_play::phys::cells::Space::Exterior);
    phys.worldspace = 72;
    for x in -1..=0 {
        for y in -1..=0 {
            phys.cells.insert(
                nvf_play::phys::cells::PhysCell::Exterior(x, y),
                Default::default(),
            );
        }
    }
    assert!(phys
        .world
        .add_static_box(1, [1000., 0., -8.], [1300., 300., 8.]));
    phys.world.update_queries();
    let mut cache = crate::navmesh::OblivionRuntimeNavCache::default();
    let (route, src, _) = plan_npc_route_with_memory(
        OblivionNavMode::Hybrid,
        None,
        None,
        Space::World(72),
        [0.; 3],
        [6000., 0., 0.],
        Some(&mut phys),
        Some(&mut cache),
        &[],
        &[],
        &[],
        false,
        22.,
        128.,
        &[],
    );
    assert!(route.is_some(), "{src}");
}

#[test]
fn nav6_installed_escort_portal_actor_policy() {
    with_installed_oblivion(|mut g, grid, _nav| {
        let velwyn = FormId(0x0000_3A98); // VelwynBenirusRef
        let anvil_world = Space::World(0x0001_C31A);
        let anvil_ext04 = FormId(0x0000_AC09);
        let manor_haunted = FormId(0x0001_D35F);
        let front_door = FormId(0x0001_496F);
        let balcony_door = FormId(0x0001_4970);
        let manor_goal = [-51.6, -413.3, 17.9]; // MS02BenirusManorWaitFollow

        g.set_loaded([anvil_ext04].into_iter().collect());
        // Unlock front door for the escort approach check (MS02 unlocks manor via Velwyn/player)
        let _ = g.world.unlock(front_door);
        let _ = g.world.unlock(balcony_door);

        let mut phys = make_phys();
        // Ground street pad beneath front door (-185075, -30808, 297.3) and Velwyn (-185085, -30808, 303.3)
        assert!(phys
            .world
            .add_static_box(1, [-185100.0, -30810.0, 289.0], [160.0, 120.0, 8.0]));
        // Isolated 2nd-floor balcony slab directly overhead at Z=594.1 (no stairs!)
        assert!(phys
            .world
            .add_static_box(2, [-185058.5, -30803.5, 586.0], [45.0, 45.0, 8.0]));
        phys.world.update_queries();

        let mut npc = OblivionNpcAiState {
            form_id: velwyn,
            cell_id: anvil_ext04.0,
            space: Some(anvil_world),
            pos: [-185085.0, -30808.0, 303.3],
            package_target_cell: Some(manor_haunted.0),
            package_target_pos: Some(manor_goal),
            ..Default::default()
        };
        npc.current_package = Some(OblivionPackageType::Escort);
        let mut frame = ActorDoorFrame::new(&g, &mut phys, anvil_world);
        let portals = frame.load_doors(velwyn, anvil_ext04.0);
        assert!(
            portals.iter().any(|p| p.door_ref == front_door)
                && portals.iter().any(|p| p.door_ref == balcony_door),
            "both Benirus Manor front (0x1496F) and balcony (0x14970) doors must be loaded"
        );

        let mut fleet = exterior::Fleet::default();
        for tick in 0..2100 {
            fleet.rotate(tick);
            fleet.portal(&mut frame, &mut npc, &portals, &grid, &[]);
            if npc.cross_cell_door_ref.is_some() {
                break;
            }
        }
        assert_eq!(npc.cross_cell_door_ref, Some(front_door));
        npc.refused_doors.insert(front_door);
        fleet.rotate(550);
        fleet.portal(&mut frame, &mut npc, &portals, &grid, &[]);
        assert!(npc.cross_cell_door_ref.is_none());
    });
}

#[test]
fn nav6_actor_bound_script_override_remap_absence_and_cold_crossing() {
    use fnv_game::snapshot_serde::{snapshot_from_slice, snapshot_to_vec};
    let schema = load_oblivion_schema();
    for (base, title, accept, moved) in [
        (0x0046_0000u32, "Tuer", true, false),
        (0x0047_0000, "Porte", false, false),
        (0x0048_0000, "Porta", true, false),
        (0x0049_0000, "Portal", true, true),
    ] {
        let (master, id, lower, upper, world, cell, inside) =
            build_stacked_portal_plugin(base, !accept, false, false);
        let script = 0x0100_0800u32;
        let patch = tes4_plugin_with_masters(
            "Changed.esp",
            &["StackedDoors.esm"],
            &[
                (
                    b"SCPT",
                    if moved {
                        compile_scpt(script,"RouteTest","scn RouteTest\nbegin onActivate\nTraveller.SetPos X 475\nactivate\nend\n",&[("Traveller",id.0,*b"ACHR")])
                    } else {
                        scpt_on_activate(script, accept)
                    },
                ),
                (
                    b"DOOR",
                    tes4_rec(
                        b"DOOR",
                        base + 2,
                        &[
                            sub(b"FULL", &cstr(title)),
                            sub(b"SCRI", &script.to_le_bytes()),
                        ]
                        .concat(),
                    ),
                ),
            ],
        );
        let files = [master, patch];
        let lo = fnv_esm::LoadOrder::new(&files).unwrap();
        let index = fnv_world::WorldIndex::build(&lo, &schema);
        let grid = PathGrids::load(&lo, &schema, &index, &mut NavGraph::default());
        let mut sc = ScriptState::over_plugins(&files);
        let game = &mut sc.rt.as_mut().unwrap().game;
        let space = Space::World(world.0);
        let sim = game.world.get(id).unwrap();
        sim.cell = Some(cell);
        sim.pos = [482., 0., 0.];
        game.set_loaded([cell].into_iter().collect());
        assert!(game.door_has_activate_block(lower));
        let mut phys = make_phys();
        assert!(phys
            .world
            .add_static_box(1, [300., 0., -8.], [320., 120., 8.]));
        phys.world.update_queries();
        let mut npc = OblivionNpcAiState {
            form_id: id,
            cell_id: cell.0,
            space: Some(space),
            pos: [482., 0., 0.],
            package_target_cell: Some(inside.0),
            package_target_pos: Some([120., 0., 0.]),
            current_package: Some(OblivionPackageType::Travel),
            ..Default::default()
        };
        let mut fleet = exterior::Fleet::default();
        let mut frame = ActorDoorFrame::new(game, &mut phys, space);
        let portals = frame.load_doors(id, cell.0);
        for tick in 0..32 {
            fleet.rotate(tick);
            fleet.portal(&mut frame, &mut npc, &portals, &grid, &[]);
            if npc.cross_cell_door_ref.is_some() {
                break;
            }
        }
        assert_eq!(npc.cross_cell_door_ref, Some(lower));
        drop(frame);
        let (destination, landing) = npc.cross_cell_dest.unwrap();
        assert_eq!(destination, inside.0);
        assert!(game.door_gates.is_empty());
        assert!(!commit_crossing(
            Some(game),
            Some(&mut phys),
            Some(space),
            &mut npc,
            upper,
            destination,
            landing,
            OblivionNavMode::Hybrid
        ));
        assert_eq!(
            commit_crossing(
                Some(game),
                Some(&mut phys),
                Some(space),
                &mut npc,
                lower,
                destination,
                landing,
                OblivionNavMode::Hybrid
            ),
            accept && !moved
        );
        if moved {
            assert_eq!(npc.pos[0], 475.);
            assert_eq!(game.world.peek(id).unwrap().pos, npc.pos);
        }
        assert!(game.door_gates.contains_key(&(id, lower)));
        assert_eq!(
            game.cell_of(id),
            Some(if accept && !moved { inside } else { cell })
        );
        let snap = snapshot_from_slice(&snapshot_to_vec(&game.snapshot()).unwrap()).unwrap();
        let restored =
            fnv_sim::World::restore(game.world.forms, game.world.placed, &snap.sim).unwrap();
        let mut cold = fnv_game::Game::restore(game.data, restored, game.cfg, &snap).unwrap();
        assert_eq!(cold.cell_of(id), game.cell_of(id));
        assert!(!fleet.clone().enabled());
        cold.world.set_enabled(lower, false).unwrap();
        assert!(accessible_exit(&cold, id, lower, space).is_none());
        assert!(accessible_exit(&cold, id, FormId(base + 999), space).is_none());
    }
}
