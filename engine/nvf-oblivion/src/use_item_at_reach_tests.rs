use super::*;

#[path = "ai/combat_admission_tests.rs"]
mod combat_admission_tests;

#[path = "pilot/persuasion_tests.rs"]
mod persuasion_tests;

#[path = "tutorial_tests.rs"]
mod tutorial_tests;

#[path = "interaction_regressions.rs"]
mod interaction_regressions;
#[path = "wander_tests.rs"]
mod wander_tests;

#[path = "city_frame_tests.rs"]
mod city_frame_tests;

#[path = "exterior_step_tests.rs"]
mod exterior_step_tests;
#[path = "sleep_regressions.rs"]
mod sleep_regressions;
#[path = "equip_tests.rs"]
mod equip_tests;
#[path = "touch_tests.rs"]
mod touch_tests;
#[path = "melee_contact_tests.rs"]
mod melee_contact_tests;
use crate::nav::OblivionNavMode;
use crate::oblivion_ai_save::AiPersistence;
use fnv_world::pathgrid::{PathGrid, PathGridPoint};
use nvf_play::phys::PhysState;

fn make_phys() -> PhysState {
    let mut phys = PhysState::default();
    phys.world = nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(
        Default::default(),
    ));
    phys
}

fn make_grid(cell: u32, pts: &[[f32; 3]], edges: &[(usize, usize)]) -> PathGrid {
    let mut adj = vec![Vec::new(); pts.len()];
    for &(a, b) in edges {
        adj[a].push(b as u16);
        adj[b].push(a as u16);
    }
    PathGrid {
        cell,
        form_id: cell + 1,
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

/// Builds a single-sided vertical `TriMesh` wall plane at `y = wall_y` facing `-Y`
/// (toward smaller `y`), with hollow space behind `y > wall_y`.
fn add_single_sided_wall_y(phys: &mut PhysState, id: u32, x_min: f32, x_max: f32, wall_y: f32, z_min: f32, z_max: f32) {
    // Winding gives outward normal (0, -1, 0) facing the room (`y < wall_y`).
    let verts = [
        [x_min, wall_y, z_min],
        [x_max, wall_y, z_min],
        [x_max, wall_y, z_max],
        [x_min, wall_y, z_max],
    ];
    let tris = [[0, 2, 1], [0, 3, 2]];
    assert!(phys.world.add_static_trimesh(id, &verts, &tris));
}

#[test]
fn wall_mounted_single_sided_trimesh_switch_with_plinth_passes_and_barriers_reject() {
    // 1. Positive control: single-sided trimesh wall at y = 128 facing -Y, switch pivot
    // recessed 1.5u behind wall face at (800, 129.5, -32), floor at z = -111, plus an
    // 18u-tall stone curb/plinth along the base of the wall (z = -111..-93, y = 104..128)
    // that blocks ankle-level (z=+1) rays while chest/hand height (z=+48) is clear.
    let mut phys = make_phys();
    assert!(phys.world.add_static_box(1, [800.0, 40.0, -119.0], [200.0, 160.0, 8.0]));
    add_single_sided_wall_y(&mut phys, 2, 600.0, 1000.0, 128.0, -111.0, 80.0);
    // Low base plinth/molding (18u tall, 24u deep) right in front of the wall.
    assert!(phys.world.add_static_box(3, [800.0, 116.0, -102.0], [200.0, 12.0, 9.0]));
    phys.world.update_queries();

    let stand = [801.4, 62.9, -110.9];
    let switch_pos = [800.0, 129.5, -32.0];
    let switch_ref = FormId(0x0071_0002);
    assert!(
        crate::steering::interaction_clear(&mut phys, stand, switch_pos, Some(switch_ref)),
        "wall-mounted switch on single-sided trimesh wall above low plinth must be reachable"
    );

    // 2b. Negative control A2 (L2): separate zero-thickness single-sided partition 3u and 5u
    // in front of the switch pivot must NOT be treated as a mounting wall face.
    for gap in [3.0_f32, 5.0_f32] {
        let mut part_wall = make_phys();
        assert!(part_wall.world.add_static_box(1, [800.0, 40.0, -119.0], [200.0, 160.0, 8.0]));
        add_single_sided_wall_y(&mut part_wall, 2, 600.0, 1000.0, switch_pos[1] - gap, -111.0, 80.0);
        part_wall.world.update_queries();
        assert!(
            !crate::steering::interaction_clear(&mut part_wall, stand, switch_pos, Some(switch_ref)),
            "separate zero-thickness partition {gap}u in front of switch must be rejected"
        );
    }
    // (wall at y = 118, target at y = 129.5 -> 11.5u behind wall, > flush depth).
    let mut sep_wall = make_phys();
    assert!(sep_wall.world.add_static_box(1, [800.0, 40.0, -119.0], [200.0, 160.0, 8.0]));
    add_single_sided_wall_y(&mut sep_wall, 2, 600.0, 1000.0, 118.0, -111.0, 80.0);
    sep_wall.world.update_queries();
    assert!(
        !crate::steering::interaction_clear(&mut sep_wall, stand, switch_pos, Some(switch_ref)),
        "target behind a separate intervening single-sided wall must be rejected"
    );

    // 3. Negative control B: solid closed door (thin box y = [98, 104]) between stand and switch.
    let mut door_phys = make_phys();
    assert!(door_phys.world.add_static_box(1, [800.0, 40.0, -119.0], [200.0, 160.0, 8.0]));
    assert!(door_phys.world.add_static_box(4, [800.0, 101.0, -30.0], [120.0, 3.0, 80.0]));
    door_phys.world.update_queries();
    assert!(
        !crate::steering::interaction_clear(&mut door_phys, stand, switch_pos, Some(switch_ref)),
        "target behind a closed solid door must be rejected"
    );

    // 4. Negative control C: horizontal floor/ceiling slabs (above torso, mid-body, and below feet).
    for (slab_z, tgt_z, label) in [
        (-50.0, -32.0, "ceiling slab above torso"),
        (-86.0, -32.0, "slab cutting actor body"),
        (-115.0, -150.0, "floor slab beneath feet"),
    ] {
        let mut slab_phys = make_phys();
        assert!(slab_phys.world.add_static_box(1, [800.0, 40.0, -119.0], [200.0, 160.0, 8.0]));
        assert!(slab_phys.world.add_static_box(5, [800.0, 90.0, slab_z], [200.0, 120.0, 2.0]));
        slab_phys.world.update_queries();
        assert!(
            !crate::steering::interaction_clear(
                &mut slab_phys,
                stand,
                [800.0, 129.5, tgt_z],
                Some(switch_ref),
            ),
            "{label} must be rejected"
        );
    }

    // 5. Negative control D: thin solid barrier box 3u short of target (two distinct faces).
    let mut thin_box = make_phys();
    assert!(thin_box.world.add_static_box(1, [800.0, 40.0, -119.0], [200.0, 160.0, 8.0]));
    assert!(thin_box.world.add_static_box(6, [800.0, 124.5, -30.0], [120.0, 2.0, 80.0]));
    thin_box.world.update_queries();
    assert!(
        !crate::steering::interaction_clear(&mut thin_box, stand, switch_pos, Some(switch_ref)),
        "thin two-faced barrier box strictly between actor and target must be rejected"
    );

    // 6. End-to-end single-sided wall switch UseItemAt walk + single activation/completion.
    let cell = 0x7100u32;
    let actor = FormId(0x0071_0001);
    let pkg = FormId(0x0071_0003);
    let mut state = OblivionAiSystemState::default();
    state.pathgrids.insert(
        cell,
        make_grid(cell, &[[755.0, 80.0, -110.9], [801.4, 62.9, -110.9]], &[(0, 1)]),
    );
    state.npcs.insert(
        actor,
        OblivionNpcAiState {
            form_id: actor,
            cell_id: cell,
            pos: [755.0, 80.0, -110.9],
            move_speed: 160.0,
            has_authored_packages: true,
            authoritative_package_id: Some(pkg),
            current_package: Some(OblivionPackageType::UseItemAt),
            package_target_ref: Some(switch_ref),
            package_target_cell: Some(cell),
            package_target_pos: Some(switch_pos),
            ..Default::default()
        },
    );
    let mut acts = 0usize;
    let mut dones = 0usize;
    for _ in 0..25 {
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
        let out = consume_pending_ai_outputs(&mut state);
        acts += out.package_activations.len();
        dones += out.completed_packages.len();
    }
    assert_eq!((acts, dones), (1, 1), "single-sided wall switch UseItemAt must activate & complete once");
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

fn tes4_rec(sig: &[u8; 4], id: u32, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(20 + body.len());
    out.extend_from_slice(sig);
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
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

fn tes4_header() -> Vec<u8> {
    let mut hedr = Vec::new();
    hedr.extend_from_slice(&1.0f32.to_le_bytes());
    hedr.extend_from_slice(&1u32.to_le_bytes());
    hedr.extend_from_slice(&0x0000_0800u32.to_le_bytes());
    let body = sub(b"HEDR", &hedr);
    let mut out = Vec::with_capacity(20 + body.len());
    out.extend_from_slice(b"TES4");
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&1u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&body);
    out
}

fn tes4_plugin(name: &str, groups: &[(&[u8; 4], Vec<u8>)]) -> fnv_esm::Plugin {
    let mut bytes = tes4_header();
    for (sig, body) in groups {
        bytes.extend_from_slice(&tes4_grup(**sig, 0, body));
    }
    fnv_esm::Plugin::parse(&bytes, name.into()).unwrap()
}

fn glob_rec(id: u32, edid: &str) -> Vec<u8> {
    let mut body = sub(b"EDID", &cstr(edid));
    body.extend(sub(b"FNAM", b"s"));
    body.extend(sub(b"FLTV", &0.0f32.to_le_bytes()));
    tes4_rec(b"GLOB", id, &body)
}

struct SynthCompileEnv(Vec<(String, u32, [u8; 4])>);

impl fnv_script::compile::Env for SynthCompileEnv {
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

fn scpt_rec(
    id: u32,
    edid: &str,
    source: &str,
    table: &fnv_script::FunctionTable,
    env: &SynthCompileEnv,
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
    tes4_rec(b"SCPT", id, &body)
}

fn refr_rec(sig: &[u8; 4], id: u32, edid: &str, base: u32, pos: [f32; 3]) -> Vec<u8> {
    let mut data = [0u8; 24];
    for (i, v) in pos.iter().enumerate() {
        data[i * 4..(i + 1) * 4].copy_from_slice(&v.to_le_bytes());
    }
    let mut body = sub(b"EDID", &cstr(edid));
    body.extend(sub(b"NAME", &base.to_le_bytes()));
    body.extend(sub(b"DATA", &data));
    tes4_rec(sig, id, &body)
}

#[test]
fn dual_ref_use_item_at_runs_on_activate_then_done_across_renames_and_remaps() {
    use fnv_game::package::{LocationKind, TargetKind};
    use nvf_play::script::ScriptState;

    for (prefix, tag) in [(false, "Neutral"), (true, "Interruptor")] {
        let base = 0x0000_2000u32;
        let g_seq = base + 1;
        let g_act_ord = base + 2;
        let g_done_ord = base + 3;
        let g_act_cnt = base + 4;
        let g_done_cnt = base + 5;
        let scpt_switch = base + 10;
        let scpt_actor = base + 11;
        let stat_base = base + 20;
        let acti_base = base + 21;
        let npc_base = base + 22;
        let cell_id = base + 30;
        let marker_ref = base + 31;
        let switch_ref = base + 32;
        let actor_ref = base + 33;
        let pkg_id = base + 40;

        let seq_n = format!("{tag}Seq");
        let ao_n = format!("{tag}ActOrd");
        let do_n = format!("{tag}DoneOrd");
        let ac_n = format!("{tag}ActCnt");
        let dc_n = format!("{tag}DoneCnt");
        let pkg_n = format!("{tag}Pkg");

        let switch_src = format!(
            "scn {tag}SwScr\nBegin OnActivate\nset {seq_n} to {seq_n} + 1\nset {ao_n} to {seq_n}\nset {ac_n} to {ac_n} + 1\nEnd\n"
        );
        let actor_src = format!(
            "scn {tag}ActScr\nBegin OnPackageDone {pkg_n}\nset {seq_n} to {seq_n} + 1\nset {do_n} to {seq_n}\nset {dc_n} to {dc_n} + 1\nEnd\n"
        );

        let mut globs = Vec::new();
        for (id, name) in [
            (g_seq, seq_n.as_str()),
            (g_act_ord, ao_n.as_str()),
            (g_done_ord, do_n.as_str()),
            (g_act_cnt, ac_n.as_str()),
            (g_done_cnt, dc_n.as_str()),
        ] {
            globs.extend(glob_rec(id, name));
        }

        let repo_root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap();
        let fn_table = fnv_script::FunctionTable::load(&repo_root.join("schemas/script/functions.json"))
            .expect("script functions.json");
        let env = SynthCompileEnv(vec![
            (seq_n.clone(), g_seq, *b"GLOB"),
            (ao_n.clone(), g_act_ord, *b"GLOB"),
            (do_n.clone(), g_done_ord, *b"GLOB"),
            (ac_n.clone(), g_act_cnt, *b"GLOB"),
            (dc_n.clone(), g_done_cnt, *b"GLOB"),
            (pkg_n.clone(), pkg_id, *b"PACK"),
        ]);
        let mut scpts = Vec::new();
        scpts.extend(scpt_rec(scpt_switch, &format!("{tag}SwScr"), &switch_src, &fn_table, &env));
        scpts.extend(scpt_rec(scpt_actor, &format!("{tag}ActScr"), &actor_src, &fn_table, &env));

        let stat_rec = tes4_rec(b"STAT", stat_base, &sub(b"EDID", &cstr(&format!("{tag}MarkBase"))));
        let mut acti_body = sub(b"EDID", &cstr(&format!("{tag}SwBase")));
        acti_body.extend(sub(b"SCRI", &scpt_switch.to_le_bytes()));
        let acti_rec = tes4_rec(b"ACTI", acti_base, &acti_body);

        // PACK: UseItemAt (kind=8) with MUST_COMPLETE (0x04), PLDT=NearReference(marker_ref),
        // PTDT=Reference(switch_ref).
        let mut pkdt = [0u8; 8];
        pkdt[0..4].copy_from_slice(&0x0000_0004u32.to_le_bytes());
        pkdt[4] = 8; // UseItemAt
        let mut pldt = [0u8; 12];
        pldt[0..4].copy_from_slice(&0i32.to_le_bytes()); // NearReference
        pldt[4..8].copy_from_slice(&marker_ref.to_le_bytes());
        let mut ptdt = [0u8; 12];
        ptdt[0..4].copy_from_slice(&0i32.to_le_bytes()); // Specific reference
        ptdt[4..8].copy_from_slice(&switch_ref.to_le_bytes());
        ptdt[8..12].copy_from_slice(&1i32.to_le_bytes());
        let mut pkg_body = sub(b"EDID", &cstr(&pkg_n));
        pkg_body.extend(sub(b"PKDT", &pkdt));
        // PSDT: any month (-1), any day (-1), any date (0), any time (-1), duration 24h.
        let mut psdt = [0u8; 8];
        psdt[0] = 0xFF;
        psdt[1] = 0xFF;
        psdt[2] = 0;
        psdt[3] = 0xFF;
        psdt[4..8].copy_from_slice(&24i32.to_le_bytes());
        pkg_body.extend(sub(b"PSDT", &psdt));
        pkg_body.extend(sub(b"PLDT", &pldt));
        pkg_body.extend(sub(b"PTDT", &ptdt));
        let pkg_rec = tes4_rec(b"PACK", pkg_id, &pkg_body);

        let mut npc_body = sub(b"EDID", &cstr(&format!("{tag}NpcBase")));
        npc_body.extend(sub(b"SCRI", &scpt_actor.to_le_bytes()));
        npc_body.extend(sub(b"PKID", &pkg_id.to_le_bytes()));
        let mut npcs = tes4_rec(b"NPC_", npc_base, &npc_body);
        npcs.extend(tes4_rec(
            b"NPC_",
            FormId::PLAYER_BASE.0,
            &sub(b"EDID", b"Walker\0"),
        ));

        let marker_pos = [801.4, 62.9, -110.9];
        let switch_pos = [800.0, 129.5, -32.0];
        let actor_start = [720.0, 40.0, -110.9];
        let mut placed = Vec::new();
        placed.extend(refr_rec(b"REFR", marker_ref, &format!("{tag}MarkRef"), stat_base, marker_pos));
        placed.extend(refr_rec(b"REFR", switch_ref, &format!("{tag}SwRef"), acti_base, switch_pos));
        placed.extend(refr_rec(b"ACHR", actor_ref, &format!("{tag}ActorRef"), npc_base, actor_start));
        let mut cell = tes4_rec(b"CELL", cell_id, &sub(b"EDID", &cstr(&format!("{tag}Cell"))));
        cell.extend(tes4_grup(cell_id.to_le_bytes(), 6, &tes4_grup(cell_id.to_le_bytes(), 8, &placed)));

        let mut plugins = Vec::new();
        if prefix {
            plugins.push(tes4_plugin("Earlier.esm", &[]));
        }
        plugins.push(tes4_plugin(
            "Studio.esm",
            &[
                (b"GLOB", globs),
                (b"SCPT", scpts),
                (b"STAT", stat_rec),
                (b"ACTI", acti_rec),
                (b"PACK", pkg_rec),
                (b"NPC_", npcs),
                (b"CELL", cell),
            ],
        ));
        let mut script_state = ScriptState::over_plugins(&plugins);
        let rt = script_state.rt.as_mut().unwrap();
        let shift = if prefix { 1u32 << 24 } else { 0 };
        let r_cell = cell_id + shift;
        let r_marker = FormId(marker_ref + shift);
        let r_switch = FormId(switch_ref + shift);
        let r_actor = FormId(actor_ref + shift);
        let r_pkg = FormId(pkg_id + shift);

        rt.game.cfg.package_interval = Some(1.0);
        rt.game.player_entered(Some(FormId(r_cell)));
        rt.game.evaluate_package(r_actor);
        assert_eq!(
            rt.game.extra.get(&r_actor).and_then(|e| e.current_package),
            Some(r_pkg),
            "evaluate_package must activate UseItemAt package ({tag})"
        );
        let def = rt.game.package_def(&r_pkg).expect("UseItemAt package must load").clone();
        let target_ref = def.target.as_ref().and_then(|t| match t.kind {
            TargetKind::Reference(Some(r)) => Some(r),
            _ => None,
        });
        let loc_ref = match def.location.as_ref().map(|l| l.kind) {
            Some(LocationKind::NearReference(Some(r))) => Some(r),
            _ => None,
        };
        let (chosen_ref, dest_ref, approach_ref) = classify_package_refs(def.ty, None, target_ref, loc_ref);
        assert_eq!(chosen_ref, Some(r_switch), "PTDT must be the activation target");
        assert_eq!(dest_ref, Some(r_switch));
        assert_eq!(approach_ref, Some(r_marker), "PLDT must be preserved as approach stand");

        let mut phys = make_phys();
        assert!(phys.world.add_static_box(1, [800.0, 40.0, -119.0], [200.0, 160.0, 8.0]));
        add_single_sided_wall_y(&mut phys, 2, 600.0, 1000.0, 128.0, -111.0, 80.0);
        assert!(phys.world.add_static_box(3, [800.0, 116.0, -102.0], [200.0, 12.0, 9.0]));
        phys.world.update_queries();

        let mut ai = OblivionAiSystemState::default();
        ai.pathgrids.insert(
            r_cell,
            make_grid(r_cell, &[actor_start, marker_pos], &[(0, 1)]),
        );
        let mut npc = OblivionNpcAiState {
            form_id: r_actor,
            cell_id: r_cell,
            pos: actor_start,
            move_speed: 180.0,
            ..Default::default()
        };
        apply_authoritative_game_sync(
            &mut npc,
            Some(r_pkg),
            map_package_type(def.ty),
            chosen_ref,
            Some(r_cell),
            Some(switch_pos),
            None,
        );
        npc.package_approach_pos = Some(marker_pos);
        ai.npcs.insert(r_actor, npc);

        let mut total_acts = Vec::new();
        let mut total_dones = Vec::new();
        for _ in 0..35 {
            step_scripted_ai_with_nav(
                &mut ai,
                0.1,
                |_| (false, false),
                OblivionNavMode::Hybrid,
                fnv_nav::Space::Interior(r_cell),
                Some(&mut phys),
                None,
                &[],
            );
            let out = consume_pending_ai_outputs(&mut ai);
            for (a, t, _pkg) in out.package_activations {
                total_acts.push((a, t));
                activate_package(&mut rt.game, a, t).expect("OnActivate must succeed");
            }
            for (a, p) in out.completed_packages {
                total_dones.push((a, p));
                finish_tes4_package(&mut rt.game, a, p);
            }
        }

        assert_eq!(total_acts, vec![(r_actor, r_switch)], "must activate strictly PTDT once ({tag})");
        assert_eq!(total_dones, vec![(r_actor, r_pkg)], "must complete package once ({tag})");
        assert_eq!(rt.game.world.global(FormId(g_act_cnt + shift)).ok(), Some(1.0), "OnActivate count ({tag})");
        assert_eq!(rt.game.world.global(FormId(g_done_cnt + shift)).ok(), Some(1.0), "OnPackageDone count ({tag})");
        assert_eq!(rt.game.world.global(FormId(g_act_ord + shift)).ok(), Some(1.0), "OnActivate must run first ({tag})");
        assert_eq!(rt.game.world.global(FormId(g_done_ord + shift)).ok(), Some(2.0), "OnPackageDone must run second ({tag})");
    }
}

#[test]
fn zero_waypoint_non_progress_recovers_to_clear_stand_and_sealed_target_stays_blocked() {
    // 1. Positive control: actor starts inside raw pivot radius (44u) of switch, outside
    // the pillar's capsule, while a narrow stone pillar blocks line-of-reach from the start
    // pose and an open stand exists to the side.
    let mut phys = make_phys();
    assert!(phys.world.add_static_box(1, [0.0, 0.0, -8.0], [200.0, 200.0, 8.0]));
    // Narrow pillar between start (-16, 0) and switch (28, 0, 52): x in [9, 15], y in [-6, 6].
    assert!(phys.world.add_static_box(2, [12.0, 0.0, 64.0], [3.0, 6.0, 64.0]));
    phys.world.update_queries();

    let cell = 0x7200u32;
    let actor = FormId(0x0072_0001);
    let switch_ref = FormId(0x0072_0002);
    let pkg = FormId(0x0072_0003);
    assert!(!crate::steering::interaction_clear(&mut phys, [-16.0, 0.0, 0.0], [28.0, 0.0, 52.0], Some(switch_ref)));

    let mut state = OblivionAiSystemState::default();
    state.npcs.insert(
        actor,
        OblivionNpcAiState {
            form_id: actor,
            cell_id: cell,
            pos: [-16.0, 0.0, 0.0],
            move_speed: 160.0,
            has_authored_packages: true,
            authoritative_package_id: Some(pkg),
            current_package: Some(OblivionPackageType::UseItemAt),
            package_target_ref: Some(switch_ref),
            package_target_cell: Some(cell),
            package_target_pos: Some([28.0, 0.0, 52.0]),
            ..Default::default()
        },
    );
    let mut acts = 0usize;
    let mut dones = 0usize;
    for _ in 0..20 {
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
        let out = consume_pending_ai_outputs(&mut state);
        acts += out.package_activations.len();
        dones += out.completed_packages.len();
    }
    assert_eq!(
        (acts, dones),
        (1, 1),
        "obstructed stand must step to clear side pose and activate once; pos={:?} wps={:?} rej={:?}",
        state.npcs[&actor].pos,
        state.npcs[&actor].path_waypoints,
        state.npcs[&actor].rejected_interaction_stands,
    );

    // 2. Negative control: switch sealed behind full-width wall must stay blocked with 0 activations.
    let mut sealed = make_phys();
    assert!(sealed.world.add_static_box(1, [0.0, 0.0, -8.0], [200.0, 200.0, 8.0]));
    assert!(sealed.world.add_static_box(2, [18.0, 0.0, 64.0], [4.0, 180.0, 64.0]));
    sealed.world.update_queries();
    let mut sealed_state = OblivionAiSystemState::default();
    sealed_state.npcs.insert(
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
            package_target_pos: Some([36.0, 0.0, 52.0]),
            ..Default::default()
        },
    );
    for _ in 0..10 {
        step_scripted_ai_with_nav(
            &mut sealed_state,
            0.1,
            |_| (false, false),
            OblivionNavMode::Hybrid,
            fnv_nav::Space::Interior(cell),
            Some(&mut sealed),
            None,
            &[],
        );
        let out = consume_pending_ai_outputs(&mut sealed_state);
        assert!(out.package_activations.is_empty());
        assert!(out.completed_packages.is_empty());
    }
    assert!(
        !sealed_state.npcs[&actor].rejected_interaction_stands.is_empty()
            && sealed_state.npcs[&actor].rejected_interaction_stands.len() <= MAX_REJECTED_INTERACTION_STANDS
    );
    assert!(!sealed_state.npcs[&actor].interaction_recovery_active);
    assert!(!state.npcs[&actor].interaction_recovery_active);
    assert!(state.npcs[&actor].rejected_interaction_stands.is_empty());
}

#[test]
fn absent_ptdt_never_activates_pldt_marker() {
    let marker = FormId(0x0073_0002);
    let (chosen, dest, approach) = classify_package_refs(
        fnv_game::package::PackageType::UseItemAt,
        None,
        None,
        Some(marker),
    );
    assert_eq!(chosen, None, "absent PTDT must never promote PLDT marker to activation target");
    assert_eq!(dest, Some(marker));
    assert_eq!(approach, None);

    let mut phys = make_phys();
    assert!(phys.world.add_static_box(1, [0.0, 0.0, -8.0], [200.0, 200.0, 8.0]));
    phys.world.update_queries();
    let cell = 0x7300u32;
    let actor = FormId(0x0073_0001);
    let pkg = FormId(0x0073_0003);
    let mut state = OblivionAiSystemState::default();
    state.pathgrids.insert(cell, make_grid(cell, &[[0.0, 0.0, 0.0], [80.0, 0.0, 0.0]], &[(0, 1)]));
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
            package_target_ref: chosen,
            package_target_cell: Some(cell),
            package_target_pos: Some([80.0, 0.0, 0.0]),
            ..Default::default()
        },
    );
    let mut acts = 0usize;
    let mut dones = 0usize;
    for _ in 0..20 {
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
        let out = consume_pending_ai_outputs(&mut state);
        acts += out.package_activations.len();
        dones += out.completed_packages.len();
    }
    assert_eq!(acts, 0, "UseItemAt with absent PTDT must emit zero activations");
    assert_eq!(dones, 0, "UseItemAt with absent PTDT must not fabricate OnPackageDone");
}

#[test]
fn pldt_across_open_atrium_beyond_hand_reach_never_activates() {
    // M1 negative control: PLDT stand marker is within 112h of the switch across an open
    // atrium/chasm (clear line of sight, but 90u horizontally beyond real 48u hand reach).
    // PLDT must NEVER grant automatic activation permission!
    let mut phys = make_phys();
    // Balcony A (actor + PLDT at x = 0..40, y = 0, z = 0)
    assert!(phys.world.add_static_box(1, [0.0, 0.0, -8.0], [40.0, 80.0, 8.0]));
    // Open atrium drop across x = 40..85, then Balcony B with switch at x = 100, z = 64.
    assert!(phys.world.add_static_box(2, [120.0, 0.0, -8.0], [35.0, 80.0, 8.0]));
    phys.world.update_queries();

    let cell = 0x7400u32;
    let actor = FormId(0x0074_0001);
    let switch_ref = FormId(0x0074_0002);
    let pkg = FormId(0x0074_0003);
    let pldt_pos = [10.0, 0.0, 0.0];
    let ptdt_pos = [100.0, 0.0, 64.0]; // 90u horiz (< 112u), 64u vert (< 128u), clear LOS across void!

    let mut state = OblivionAiSystemState::default();
    state.pathgrids.insert(
        cell,
        make_grid(cell, &[[-20.0, 0.0, 0.0], pldt_pos], &[(0, 1)]),
    );
    state.npcs.insert(
        actor,
        OblivionNpcAiState {
            form_id: actor,
            cell_id: cell,
            pos: [-20.0, 0.0, 0.0],
            move_speed: 160.0,
            has_authored_packages: true,
            authoritative_package_id: Some(pkg),
            current_package: Some(OblivionPackageType::UseItemAt),
            package_target_ref: Some(switch_ref),
            package_target_cell: Some(cell),
            package_target_pos: Some(ptdt_pos),
            package_approach_pos: Some(pldt_pos),
            ..Default::default()
        },
    );

    let mut acts = 0usize;
    let mut dones = 0usize;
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
        let out = consume_pending_ai_outputs(&mut state);
        acts += out.package_activations.len();
        dones += out.completed_packages.len();
    }
    assert_eq!((acts, dones), (0, 0), "PLDT across open atrium beyond hand reach must never activate or complete");
}

#[test]
fn winning_plugin_override_retargets_use_item_at_and_cold_reload_is_idempotent() {
    use fnv_game::package::{LocationKind, TargetKind};
    use nvf_play::script::ScriptState;

    let base = 0x0000_3000u32;
    let g_seq = base + 1;
    let g_a_cnt = base + 2;
    let g_b_cnt = base + 3;
    let g_done_cnt = base + 4;
    let scpt_a = base + 10;
    let scpt_b = base + 11;
    let scpt_actor = base + 12;
    let stat_base = base + 20;
    let acti_a_base = base + 21;
    let acti_b_base = base + 22;
    let npc_base = base + 23;
    let cell_id = base + 30;
    let stand_a_ref = base + 31;
    let switch_a_ref = base + 32;
    let stand_b_ref = base + 33;
    let switch_b_ref = base + 34;
    let actor_ref = base + 35;
    let pkg_id = base + 40;

    let repo_root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap();
    let fn_table = fnv_script::FunctionTable::load(&repo_root.join("schemas/script/functions.json"))
        .expect("script functions.json");
    let env = SynthCompileEnv(vec![
        ("OvrSeq".into(), g_seq, *b"GLOB"),
        ("OvrACnt".into(), g_a_cnt, *b"GLOB"),
        ("OvrBCnt".into(), g_b_cnt, *b"GLOB"),
        ("OvrDoneCnt".into(), g_done_cnt, *b"GLOB"),
        ("OvrPkg".into(), pkg_id, *b"PACK"),
    ]);

    let mut globs = Vec::new();
    for (id, name) in [
        (g_seq, "OvrSeq"),
        (g_a_cnt, "OvrACnt"),
        (g_b_cnt, "OvrBCnt"),
        (g_done_cnt, "OvrDoneCnt"),
    ] {
        globs.extend(glob_rec(id, name));
    }
    let mut scpts = Vec::new();
    scpts.extend(scpt_rec(
        scpt_a,
        "OvrSwAScr",
        "scn OvrSwAScr\nBegin OnActivate\nset OvrACnt to OvrACnt + 1\nEnd\n",
        &fn_table,
        &env,
    ));
    scpts.extend(scpt_rec(
        scpt_b,
        "OvrSwBScr",
        "scn OvrSwBScr\nBegin OnActivate\nset OvrSeq to OvrSeq + 1\nset OvrBCnt to OvrBCnt + 1\nEnd\n",
        &fn_table,
        &env,
    ));
    scpts.extend(scpt_rec(
        scpt_actor,
        "OvrActScr",
        "scn OvrActScr\nBegin OnPackageDone OvrPkg\nset OvrSeq to OvrSeq + 1\nset OvrDoneCnt to OvrDoneCnt + 1\nEnd\n",
        &fn_table,
        &env,
    ));

    let stat_rec = tes4_rec(b"STAT", stat_base, &sub(b"EDID", b"OvrMarkBase\0"));
    let mut acti_a = sub(b"EDID", b"OvrSwABase\0");
    acti_a.extend(sub(b"SCRI", &scpt_a.to_le_bytes()));
    let mut acti_b = sub(b"EDID", b"OvrSwBBase\0");
    acti_b.extend(sub(b"SCRI", &scpt_b.to_le_bytes()));
    let mut actis = tes4_rec(b"ACTI", acti_a_base, &acti_a);
    actis.extend(tes4_rec(b"ACTI", acti_b_base, &acti_b));

    let build_pkg = |pldt_ref: u32, ptdt_ref: u32| {
        let mut pkdt = [0u8; 8];
        pkdt[0..4].copy_from_slice(&0x0000_0004u32.to_le_bytes());
        pkdt[4] = 8; // UseItemAt
        let mut psdt = [0u8; 8];
        psdt[0] = 0xFF;
        psdt[1] = 0xFF;
        psdt[3] = 0xFF;
        psdt[4..8].copy_from_slice(&24i32.to_le_bytes());
        let mut pldt = [0u8; 12];
        pldt[4..8].copy_from_slice(&pldt_ref.to_le_bytes());
        let mut ptdt = [0u8; 12];
        ptdt[4..8].copy_from_slice(&ptdt_ref.to_le_bytes());
        ptdt[8..12].copy_from_slice(&1i32.to_le_bytes());
        let mut body = sub(b"EDID", b"OvrPkg\0");
        body.extend(sub(b"PKDT", &pkdt));
        body.extend(sub(b"PSDT", &psdt));
        body.extend(sub(b"PLDT", &pldt));
        body.extend(sub(b"PTDT", &ptdt));
        tes4_rec(b"PACK", pkg_id, &body)
    };

    let mut npc_body = sub(b"EDID", b"OvrNpcBase\0");
    npc_body.extend(sub(b"SCRI", &scpt_actor.to_le_bytes()));
    npc_body.extend(sub(b"PKID", &pkg_id.to_le_bytes()));
    let mut npcs = tes4_rec(b"NPC_", npc_base, &npc_body);
    npcs.extend(tes4_rec(b"NPC_", FormId::PLAYER_BASE.0, &sub(b"EDID", b"Walker\0")));

    let stand_a_pos = [680.0, 62.9, -110.9];
    let switch_a_pos = [680.0, 129.5, -32.0];
    let stand_b_pos = [840.0, 62.9, -110.9];
    let switch_b_pos = [840.0, 129.5, -32.0];
    let actor_start = [760.0, 40.0, -110.9];

    let mut placed = Vec::new();
    placed.extend(refr_rec(b"REFR", stand_a_ref, "OvrStandA", stat_base, stand_a_pos));
    placed.extend(refr_rec(b"REFR", switch_a_ref, "OvrSwA", acti_a_base, switch_a_pos));
    placed.extend(refr_rec(b"REFR", stand_b_ref, "OvrStandB", stat_base, stand_b_pos));
    placed.extend(refr_rec(b"REFR", switch_b_ref, "OvrSwB", acti_b_base, switch_b_pos));
    placed.extend(refr_rec(b"ACHR", actor_ref, "OvrActor", npc_base, actor_start));
    let mut cell = tes4_rec(b"CELL", cell_id, &sub(b"EDID", b"OvrCell\0"));
    cell.extend(tes4_grup(cell_id.to_le_bytes(), 6, &tes4_grup(cell_id.to_le_bytes(), 8, &placed)));

    let base_plugin = tes4_plugin(
        "Studio.esm",
        &[
            (b"GLOB", globs),
            (b"SCPT", scpts),
            (b"STAT", stat_rec),
            (b"ACTI", actis),
            (b"PACK", build_pkg(stand_a_ref, switch_a_ref)),
            (b"NPC_", npcs),
            (b"CELL", cell),
        ],
    );

    // Winning plugin override: retargets the SAME PACK FormID from (StandA, SwitchA) to (StandB, SwitchB).
    let mut hedr = Vec::new();
    hedr.extend_from_slice(&1.0f32.to_le_bytes());
    hedr.extend_from_slice(&1u32.to_le_bytes());
    hedr.extend_from_slice(&0x0000_0800u32.to_le_bytes());
    let mut hdr_body = sub(b"HEDR", &hedr);
    hdr_body.extend(sub(b"MAST", b"Studio.esm\0"));
    hdr_body.extend(sub(b"DATA", &0u64.to_le_bytes()));
    let mut patch_bytes = Vec::new();
    patch_bytes.extend_from_slice(b"TES4");
    patch_bytes.extend_from_slice(&(hdr_body.len() as u32).to_le_bytes());
    patch_bytes.extend_from_slice(&0u32.to_le_bytes());
    patch_bytes.extend_from_slice(&0u32.to_le_bytes());
    patch_bytes.extend_from_slice(&0u32.to_le_bytes());
    patch_bytes.extend_from_slice(&hdr_body);
    patch_bytes.extend_from_slice(&tes4_grup(*b"PACK", 0, &build_pkg(stand_b_ref, switch_b_ref)));
    let patch_plugin = fnv_esm::Plugin::parse(&patch_bytes, "Patch.esp".into()).unwrap();

    let mut script_state = ScriptState::over_plugins(&[base_plugin, patch_plugin]);
    let rt = script_state.rt.as_mut().unwrap();
    rt.game.cfg.package_interval = Some(1.0);
    rt.game.player_entered(Some(FormId(cell_id)));
    rt.game.evaluate_package(FormId(actor_ref));
    let def = rt.game.package_def(&FormId(pkg_id)).expect("overridden pack").clone();
    let target_ref = def.target.as_ref().and_then(|t| match t.kind {
        TargetKind::Reference(Some(r)) => Some(r),
        _ => None,
    });
    let loc_ref = match def.location.as_ref().map(|l| l.kind) {
        Some(LocationKind::NearReference(Some(r))) => Some(r),
        _ => None,
    };
    let (chosen_ref, _, approach_ref) = classify_package_refs(def.ty, None, target_ref, loc_ref);
    assert_eq!(chosen_ref, Some(FormId(switch_b_ref)), "winning override must retarget PTDT to SwitchB");
    assert_eq!(approach_ref, Some(FormId(stand_b_ref)), "winning override must retarget PLDT to StandB");

    let mut phys = make_phys();
    assert!(phys.world.add_static_box(1, [760.0, 40.0, -119.0], [240.0, 160.0, 8.0]));
    add_single_sided_wall_y(&mut phys, 2, 560.0, 1000.0, 128.0, -111.0, 80.0);
    phys.world.update_queries();

    let mut ai = OblivionAiSystemState::default();
    ai.pathgrids.insert(
        cell_id,
        make_grid(cell_id, &[actor_start, stand_a_pos, stand_b_pos], &[(0, 1), (0, 2)]),
    );
    let mut npc = OblivionNpcAiState {
        form_id: FormId(actor_ref),
        cell_id,
        pos: actor_start,
        move_speed: 180.0,
        ..Default::default()
    };
    apply_authoritative_game_sync(
        &mut npc,
        Some(FormId(pkg_id)),
        map_package_type(def.ty),
        chosen_ref,
        Some(cell_id),
        Some(switch_b_pos),
        None,
    );
    npc.package_approach_pos = Some(stand_b_pos);
    ai.npcs.insert(FormId(actor_ref), npc);

    let mut acts = Vec::new();
    let mut dones = Vec::new();
    for _ in 0..40 {
        step_scripted_ai_with_nav(
            &mut ai,
            0.1,
            |_| (false, false),
            OblivionNavMode::Hybrid,
            fnv_nav::Space::Interior(cell_id),
            Some(&mut phys),
            None,
            &[],
        );
        let out = consume_pending_ai_outputs(&mut ai);
        for (a, t, _pkg) in out.package_activations {
            acts.push((a, t));
            activate_package(&mut rt.game, a, t).expect("override OnActivate");
        }
        for (a, p) in out.completed_packages {
            dones.push((a, p));
            finish_tes4_package(&mut rt.game, a, p);
        }
    }
    assert_eq!(acts, vec![(FormId(actor_ref), FormId(switch_b_ref))]);
    assert_eq!(dones, vec![(FormId(actor_ref), FormId(pkg_id))]);
    assert_eq!(rt.game.world.global(FormId(g_a_cnt)).ok(), Some(0.0), "overridden SwitchA must not fire");
    assert_eq!(rt.game.world.global(FormId(g_b_cnt)).ok(), Some(1.0), "winning SwitchB must fire once");
    assert_eq!(rt.game.world.global(FormId(g_done_cnt)).ok(), Some(1.0), "OnPackageDone must fire once");

    // Cold save/restore + follow-up ticks must remain idempotent with clean transient recovery state.
    let payload = ai.save_payload();
    let mut restored = OblivionAiSystemState::default();
    restored.restore_payload(payload);
    let r_npc = &restored.npcs[&FormId(actor_ref)];
    assert_eq!(r_npc.packages_completed, 1);
    assert!(!r_npc.interaction_recovery_active);
    assert!(r_npc.rejected_interaction_stands.is_empty());
    for _ in 0..10 {
        step_scripted_ai_with_nav(
            &mut restored,
            0.1,
            |_| (false, false),
            OblivionNavMode::Hybrid,
            fnv_nav::Space::Interior(cell_id),
            Some(&mut phys),
            None,
            &[],
        );
        let out = consume_pending_ai_outputs(&mut restored);
        assert!(out.package_activations.is_empty(), "cold reload must not duplicate activation");
        assert!(out.completed_packages.is_empty(), "cold reload must not duplicate completion");
    }
}

/// A single-sided face through `through` with outward `normal` (facing -Y), spanning the
/// given x and z ranges. Winding matches `add_single_sided_wall_y`.
fn add_single_sided_plane(
    phys: &mut PhysState,
    id: u32,
    through: [f32; 3],
    normal: [f32; 3],
    x_range: (f32, f32),
    z_range: (f32, f32),
) {
    let y_at = |x: f32, z: f32| {
        through[1] - (normal[0] * (x - through[0]) + normal[2] * (z - through[2])) / normal[1]
    };
    let (x0, x1) = x_range;
    let (z0, z1) = z_range;
    let verts = [
        [x0, y_at(x0, z0), z0],
        [x1, y_at(x1, z0), z0],
        [x1, y_at(x1, z1), z1],
        [x0, y_at(x0, z1), z1],
    ];
    let tris = [[0, 2, 1], [0, 3, 2]];
    assert!(phys.world.add_static_trimesh(id, &verts, &tris));
}

/// A switch pivot a little behind a slightly tilted single-sided face, reached from a stand
/// well below it along a steep oblique line. The face and pivot numbers are measured from a
/// lawful installed data set: face point (798.52, 125.86, -33.22), outward normal
/// (-0.0191, -0.9998, -0.0048), pivot (800, 128, -32), stand (782, 102, -106).
#[test]
fn measured_tilted_face_with_small_perpendicular_recess_is_reachable() {
    let stand = [782.0, 102.0, -106.0];
    let pivot = [800.0, 128.0, -32.0];
    let switch_ref = FormId(0x0071_0002);
    let normal = [-0.019_132_5, -0.999_805_3, -0.004_834_9];
    let face = |gap: f32| {
        let mut phys = make_phys();
        assert!(phys.world.add_static_box(1, [800.0, 40.0, -119.0], [200.0, 160.0, 8.0]));
        // `gap` units in front of the pivot along the face normal.
        let through = [
            pivot[0] + normal[0] * gap,
            pivot[1] + normal[1] * gap,
            pivot[2] + normal[2] * gap,
        ];
        add_single_sided_plane(&mut phys, 2, through, normal, (600.0, 1000.0), (-111.0, 80.0));
        phys.world.update_queries();
        phys
    };
    // About 2.2 units behind the face: a flush mount.
    let mut flush = face(2.2);
    assert!(
        crate::steering::interaction_clear(&mut flush, stand, pivot, Some(switch_ref)),
        "a pivot 2.2u behind a single-sided face must be reachable"
    );
    // Beyond the flush bound the face is a separate partition.
    for gap in [2.7_f32, 3.0, 5.0] {
        let mut part = face(gap);
        assert!(
            !crate::steering::interaction_clear(&mut part, stand, pivot, Some(switch_ref)),
            "a face {gap}u in front of the pivot must be rejected"
        );
    }
}

#[test]
fn t116_guidance_respects_winning_travel_location() {
    use nvf_play::script::ScriptState;
    use fnv_game::oblivion_systems::OblivionPackageType as P;
    for (base, title, radius) in [
        (7100u32, "Guide", 0i32),
        (17000, "Guia", 0),
        (23000, "Gardien", 200),
    ] {
        let id = |n: u32| (base + n).to_le_bytes();
        let travel = |r: i32| {
            tes4_rec(
                b"PACK",
                base + 5,
                &[
                    sub(b"PKDT", &[0, 0, 0, 0, 6, 0, 0, 0]),
                    sub(
                        b"PLDT",
                        &[2u32.to_le_bytes(), [0; 4], r.to_le_bytes()].concat(),
                    ),
                ]
                .concat(),
            )
        };
        let escort = tes4_rec(
            b"PACK",
            base + 4,
            &[
                sub(b"PKDT", &[4, 0, 0, 0, 2, 0, 0, 0]),
                sub(b"PLDT", &[[0; 4], id(3), [0; 4]].concat()),
                sub(b"PTDT", &[[0; 4], id(2), 150u32.to_le_bytes()].concat()),
            ]
            .concat(),
        );
        let refs = [1, 2]
            .map(|n| {
                tes4_rec(
                    b"ACHR",
                    base + n,
                    &[sub(b"NAME", &id(0)), sub(b"DATA", &[0; 24])].concat(),
                )
            })
            .concat();
        let cells = [
            tes4_rec(b"CELL", base + 3, &sub(b"DATA", &[1])),
            tes4_grup(id(3), 6, &tes4_grup(id(3), 8, &refs)),
        ]
        .concat();
        let mut header = tes4_header()[20..].to_vec();
        header.extend(sub(b"MAST", b"Walk.esm\0"));
        header.extend(sub(b"DATA", &[0; 8]));
        let plugins = [
            tes4_plugin(
                "Walk.esm",
                &[
                    (
                        b"NPC_",
                        tes4_rec(b"NPC_", base, &sub(b"FULL", &cstr(title))),
                    ),
                    (b"PACK", [escort, travel(0)].concat()),
                    (b"CELL", cells),
                ],
            ),
            fnv_esm::Plugin::parse(
                &[
                    tes4_rec(b"TES4", 0, &header),
                    tes4_grup(*b"PACK", 0, &travel(radius)),
                ]
                .concat(),
                "Change.esp".into(),
            )
            .unwrap(),
        ];
        let mut script = ScriptState::over_plugins(&plugins);
        let game = &mut script.rt.as_mut().unwrap().game;
        let mut state = OblivionAiSystemState::default();
        let guide = FormId(base + 1);
        let other = FormId(base + 2);
        for (actor, kind, pkg) in [(guide, P::Escort, base + 4), (other, P::Travel, base + 5)] {
            state.npcs.insert(
                actor,
                OblivionNpcAiState {
                    form_id: actor,
                    cell_id: base + 3,
                    space: Some(fnv_nav::Space::Interior(base + 3)),
                    current_package: Some(kind),
                    authoritative_package_id: Some(FormId(pkg)),
                    ..default()
                },
            );
        }
        derive_npc_package_state(game, &mut state);
        assert_eq!(state.npcs[&other].guided_by.is_some(), radius == 0);
        state.npcs.get_mut(&other).unwrap().space = Some(fnv_nav::Space::Interior(base + 9));
        derive_npc_package_state(game, &mut state);
        assert!(state.npcs[&other].guided_by.is_none());
    }
}

#[path = "ai/t138b_escort.rs"]
mod t138b_escort;
