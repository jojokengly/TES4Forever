use super::*;
use fnv_nav::{pathgrid::PathGrids, NavGraph, Space};
use nvf_play::phys::{cells::PhysCell, LoadCtx, PhysState};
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
        header_body.extend_from_slice(&sub(b"MAST", &cstr(m)));
        header_body.extend_from_slice(&sub(b"DATA", &[0u8; 8]));
    }
    let mut raw = tes4_rec(b"TES4", 0, &header_body);
    for (sig, body) in groups {
        raw.extend_from_slice(&tes4_grup(**sig, 0, body));
    }
    fnv_esm::Plugin::parse(&raw, name.into()).unwrap()
}

fn refr_achr(id: u32, edid: &str, base: u32, pos: [f32; 3]) -> Vec<u8> {
    let mut data = [0u8; 24];
    data[0..4].copy_from_slice(&pos[0].to_le_bytes());
    data[4..8].copy_from_slice(&pos[1].to_le_bytes());
    data[8..12].copy_from_slice(&pos[2].to_le_bytes());
    let body = [
        sub(b"EDID", &cstr(edid)),
        sub(b"NAME", &base.to_le_bytes()),
        sub(b"DATA", &data),
    ]
    .concat();
    tes4_rec(b"ACHR", id, &body)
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
        .map(|(i, &pos)| fnv_world::pathgrid::PathGridPoint {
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

fn reload_game(g: &mut fnv_game::Game<'static>) {
    use fnv_game::snapshot_serde::{snapshot_from_slice, snapshot_to_vec};
    let snap = snapshot_from_slice(&snapshot_to_vec(&g.snapshot()).unwrap()).unwrap();
    let world = fnv_sim::World::restore(g.world.forms, g.world.placed, &snap.sim).unwrap();
    *g = fnv_game::Game::restore(g.data, world, g.cfg, &snap).unwrap();
}

fn detect_pair(g: &mut fnv_game::Game<'_>, observer: FormId, target: FormId, target_pos: [f32; 3]) {
    let settings = fnv_game::detection::Settings::read(g);
    let obs_pos = g.world.get(observer).unwrap().pos;
    g.begin_detection_round();
    g.prepare_round_hostility(&[observer, target, FormId::PLAYER_REF]);
    let det = g
        .detect(
            &settings,
            observer,
            target,
            &fnv_game::detection::Situation {
                distance: Vec3::from(obs_pos).distance(target_pos.into()) as f64,
                line_of_sight: true,
                in_view: true,
                light: 70.0,
                moving: true,
                ..Default::default()
            },
        )
        .0;
    g.observe_threat(observer, target, &det, target_pos);
    g.settle_awareness();
    g.end_detection_round();
}

fn attach_package_flags(g: &fnv_game::Game<'_>, npc: &mut OblivionNpcAiState) {
    if let Some(pid) = g.extra.get(&npc.form_id).and_then(|e| e.current_package) {
        if let Some(def) = g.package_def(&pid) {
            npc.allow_falls = def.has(fnv_game::package::flags::ALLOW_FALLS);
            npc.authoritative_package_id = Some(pid);
            npc.current_package = map_package_type(def.ty);
            npc.has_authored_packages = true;
        }
    }
}

/// Control 1 (Installed 2006 GOG `Oblivion.esm` + real `ImperialDungeon02` NIF collision):
/// Reproduces the exact Wave A-CL24 `MQ01` balcony-stranding boundary (`0x00017734` on `comp=5`)
/// across all three navigation modes, transient-LOS preservation, cold save/reload persistence
/// of Stage 34 `SetFactionReaction`, overhanging player lure at `0x0003FB37`, and `0x0001774A`
/// (`comp=4`) regression safety.
#[test]
fn t135_installed_imperial_dungeon02_balcony_descent() {
    let Ok(root) = std::env::var("NVF_OBLIVION_DATA") else {
        return;
    };
    let data = std::path::Path::new(&root).join("Data");
    let schemas = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    nvf_assets::data::set_oblivion_game(true);
    let plugins = Box::leak(Box::new([
        fnv_esm::Plugin::open(data.join("Oblivion.esm")).unwrap()
    ]));
    let lo = Box::leak(Box::new(fnv_esm::LoadOrder::new(plugins).unwrap()));
    let schema = Box::leak(Box::new(
        fnv_esm::Schema::load_dir(schemas.join("oblivion")).unwrap(),
    ));
    let index = Box::leak(Box::new(fnv_world::WorldIndex::build(lo, schema)));
    let assets = nvf_assets::data::GameData::open_for_plugins(
        &data,
        &["Oblivion.esm"],
        &schemas.join("nif"),
    )
    .unwrap();
    let mut nav = NavGraph::default();
    let grid = PathGrids::load(lo, schema, index, &mut nav);
    let sim = nvf_play::sim::SimState::new_with_mod_roots(lo, schema, index, &[]);
    let raw_all = PathGrid::from_load_order(lo);

    let cell: u32 = 139912; // ImperialDungeon02 (0x00022288)
    let space = Space::Interior(cell);
    let gr = &raw_all[&cell];
    let subs = grid.subspaces_in(space);

    let mut phys = make_phys();
    let lure = sim.refs.get(FormId(0x3fb37)).unwrap().pos;
    let play = nvf_play::PlayData {
        lo,
        schema,
        index,
        world: 0,
        interior: Some(cell),
        eye: lure,
        heading_deg: 0.0,
        pitch_deg: 0.0,
        auto_walk: 0.0,
        start_at_cell_spot: false,
        packages: false,
    };
    let ctx = LoadCtx {
        d: &play,
        sim: &sim,
        data: Some(&assets),
    };
    phys.reset(nvf_play::phys::cells::Space::Interior(cell));
    phys.load(&ctx, PhysCell::Interior(cell));
    phys.player = Some(phys.world.add_character(0, default(), lure));
    phys.world.update_queries();

    let a34 = FormId(0x17734);
    let a4a = FormId(0x1774a);
    let glenroy = FormId(0x32a16);
    let uriel = FormId(0x32a18);
    let a34_live = [3073.2722f32, 6979.6245, -992.0];
    let a4a_live = [3361.5938f32, 6728.276, -992.0];
    let glenroy_pos = [2891.0f32, 6573.0, -1184.0];
    let uriel_pos = [2895.0f32, 6490.0, -1184.0];

    // Real ImperialDungeon02 drop verification: n296 -> n171 has a clear shaft and clear
    // landing surface, and snapping preserves landing_clear parity with checked_drop_step.
    let n296 = gr.points[296].pos;
    let n171 = gr.points[171].pos;
    let (_, land_171) = verified_ledge_drop_in_subspaces(&mut phys, n296, n171, 22.0, 128.0, &[], subs)
        .expect("clear lower floor node n171 must be admitted by verified_ledge_drop");
    assert!(
        crate::steering::landing_clear(&mut phys, land_171, 22.0, 128.0, &[]),
        "verified_ledge_drop landing must satisfy landing_clear parity"
    );

    // 1A. Real Stage 34 SetFactionReaction + Stage 50, non-forced detection of GlenroyRef across
    //     all 3 navigation modes (ClassicPgrd, Hybrid, RuntimeNavMesh with 4ms bake budget).
    for mode in [
        crate::nav::OblivionNavMode::ClassicPgrd,
        crate::nav::OblivionNavMode::Hybrid,
        crate::nav::OblivionNavMode::RuntimeNavMesh,
    ] {
        let mut sc = ScriptState::over_plugins(plugins);
        let g = &mut sc.rt.as_mut().unwrap().game;
        g.new_game();
        g.cfg.answer_ok_boxes = true;
        let quest = FormId(0x2466e);
        g.start_quest(quest);
        g.set_stage(quest, 34);
        g.set_stage(quest, 50);
        g.set_loaded([FormId(cell)].into_iter().collect());
        for (id, p) in [
            (a34, a34_live),
            (a4a, a4a_live),
            (glenroy, glenroy_pos),
            (uriel, uriel_pos),
            (FormId::PLAYER_REF, lure),
        ] {
            let live = g.world.get(id).unwrap();
            live.cell = Some(FormId(cell));
            live.pos = p;
        }
        g.evaluate_package(a34);
        g.evaluate_package(a4a);

        let mut ai = OblivionAiSystemState {
            player_cell_id: cell,
            player_space: Some(space),
            player_pos: lure,
            faction_reactions: winning_faction_reactions(lo),
            ..Default::default()
        };
        ai.pathgrids.insert(cell, gr.clone());
        for (id, p) in [
            (a34, a34_live),
            (a4a, a4a_live),
            (glenroy, glenroy_pos),
            (uriel, uriel_pos),
        ] {
            let base = sim.refs.get(id).unwrap().base;
            let mut npc = OblivionNpcAiState {
                form_id: id,
                cell_id: cell,
                space: Some(space),
                pos: p,
                move_speed: 73.0,
                ..Default::default()
            };
            sync_loaded_actor_profile(g, &mut npc, base, false);
            attach_package_flags(g, &mut npc);
            ai.npcs.insert(id, npc);
        }
        assert!(ai.npcs[&a34].allow_falls && ai.npcs[&a4a].allow_falls);

        // Non-forced combat acquisition against GlenroyRef (exact live Wave A-CL24 state).
        detect_pair(g, a34, glenroy, glenroy_pos);
        detect_pair(g, a4a, glenroy, glenroy_pos);
        assert!(!g.awareness.forced.contains(&(a34, glenroy)));
        g.awareness.engage.insert(a34, (80.0, 100.0));
        g.awareness.engage.insert(a4a, (80.0, 100.0));

        sync_actor_packages(g, &mut ai);
        assert_eq!(
            ai.faction_reactions.get(&(FormId(0x14a20), FormId(0x1ee1e))),
            Some(&-100),
            "Stage 34 SetFactionReaction MythicDawnCG->BladesCG must sync into AI state"
        );
        assert_eq!(
            ai.faction_reactions.get(&(FormId(0x14a20), FormId(0x1dbcd))),
            Some(&-80),
            "Stage 34 SetFactionReaction MythicDawnCG->PlayerFaction must sync into AI state"
        );
        assert_eq!(
            ai.melee_pursuit.get(&a34),
            Some(&(glenroy, 80.0)),
            "{mode:?}: non-forced humanoid melee combatant 0x17734 must be admitted to melee_pursuit"
        );
        assert_eq!(ai.melee_pursuit.get(&a4a), Some(&(glenroy, 80.0)));

        // Transient visual occlusion while still in State::Combat (`band = Noticed`, `detected.is_some()`):
        // `combat_target()` becomes `None`, yet `sync_actor_packages` must retain `melee_pursuit`.
        if let Some(t) = g
            .awareness
            .actors
            .get_mut(&a34)
            .and_then(|aw| aw.targets.get_mut(&glenroy))
        {
            t.band = fnv_game::detection::Band::Noticed;
        }
        assert!(g.awareness.get(a34).unwrap().combat_target().is_none());
        sync_actor_packages(g, &mut ai);
        assert_eq!(
            ai.melee_pursuit.get(&a34),
            Some(&(glenroy, 80.0)),
            "transient LOS dip during State::Combat must retain melee_pursuit"
        );

        let mut cache = crate::navmesh::OblivionRuntimeNavCache::default();
        let mut a34_dropped = false;
        let mut a4a_dropped = false;
        let mut a34_rejected = 0u32;
        for _ in 0..300 {
            let mut budgeted = cache.scoped_frame_bake_budget(4.0);
            step_scripted_ai_with_world_nav(
                &mut ai,
                1.0 / 30.0,
                |id| (id == glenroy || id == uriel, false),
                mode,
                space,
                Some(&grid),
                Some(&mut phys),
                Some(&mut *budgeted),
                |_| &[],
                |_| &[],
                |_| &[],
            );
            a34_dropped |= ai.npcs[&a34].active_drop.is_some();
            a4a_dropped |= ai.npcs[&a4a].active_drop.is_some();
            if ai.npcs[&a34].last_step_rejected {
                a34_rejected += 1;
            }
            let d34 = Vec3::from(ai.npcs[&a34].pos).distance(glenroy_pos.into());
            let d4a = Vec3::from(ai.npcs[&a4a].pos).distance(glenroy_pos.into());
            if ai.npcs[&a34].active_drop.is_none()
                && ai.npcs[&a4a].active_drop.is_none()
                && d34 <= 85.0
                && d4a <= 85.0
            {
                break;
            }
        }
        let p34 = ai.npcs[&a34].pos;
        let p4a = ai.npcs[&a4a].pos;
        assert!(a34_dropped, "{mode:?}: 0x17734 must descend via active_drop");
        assert!(a4a_dropped, "{mode:?}: 0x1774A must descend via active_drop");
        assert_eq!(a34_rejected, 0, "{mode:?}: 0x17734 had rejected descent steps");
        assert!(
            Vec3::from(p34).distance(glenroy_pos.into()) <= 85.0
                && (p34[2] - glenroy_pos[2]).abs() < 4.0,
            "{mode:?}: 0x17734 failed to descend and reach GlenroyRef: {p34:?}"
        );
        assert!(
            Vec3::from(p4a).distance(glenroy_pos.into()) <= 85.0
                && (p4a[2] - glenroy_pos[2]).abs() < 4.0,
            "{mode:?}: 0x1774A failed to descend and reach GlenroyRef: {p4a:?}"
        );
    }

    // 1B. Cold save/reload of Stage 34 faction_modifiers + player lure tucked directly under the
    //     balcony overhang at `0x0003FB37`: 0x17734 descends onto clear `n171` and attacks player.
    let mut sc = ScriptState::over_plugins(plugins);
    let g = &mut sc.rt.as_mut().unwrap().game;
    g.new_game();
    g.cfg.answer_ok_boxes = true;
    let quest = FormId(0x2466e);
    g.start_quest(quest);
    g.set_stage(quest, 34);
    g.set_stage(quest, 50);
    g.set_loaded([FormId(cell)].into_iter().collect());
    for (id, p) in [(a34, a34_live), (FormId::PLAYER_REF, lure)] {
        let live = g.world.get(id).unwrap();
        live.cell = Some(FormId(cell));
        live.pos = p;
    }
    g.evaluate_package(a34);
    reload_game(g);
    g.set_loaded([FormId(cell)].into_iter().collect());
    g.world.get(a34).unwrap().pos = a34_live;
    g.world.get(FormId::PLAYER_REF).unwrap().pos = lure;

    let mut ai = OblivionAiSystemState {
        player_cell_id: cell,
        player_space: Some(space),
        player_pos: lure,
        faction_reactions: winning_faction_reactions(lo),
        ..Default::default()
    };
    ai.pathgrids.insert(cell, gr.clone());
    let base = sim.refs.get(a34).unwrap().base;
    let mut npc = OblivionNpcAiState {
        form_id: a34,
        cell_id: cell,
        space: Some(space),
        pos: a34_live,
        move_speed: 73.0,
        ..Default::default()
    };
    sync_loaded_actor_profile(g, &mut npc, base, false);
    attach_package_flags(g, &mut npc);
    ai.npcs.insert(a34, npc);

    // Awareness detects player (e.g. sound/combat alert under overhang).
    detect_pair(g, a34, FormId::PLAYER_REF, lure);
    sync_actor_packages(g, &mut ai);
    assert!(
        ai.awareness_player_combat.contains(&a34),
        "cold-reloaded Stage 34 awareness combat against PLAYER_REF must bridge into AI state"
    );
    assert_eq!(
        evaluate_npc_combat_disposition(
            &ai.npcs[&a34],
            &ai.player_factions,
            &ai.faction_reactions,
            ai.player_bounty,
        ),
        OblivionCombatDisposition::Hostile
    );

    let mut cache = crate::navmesh::OblivionRuntimeNavCache::default();
    let mut dropped = false;
    let mut swung = false;
    for _ in 0..240 {
        g.world.get(a34).unwrap().pos = ai.npcs[&a34].pos;
        sync_actor_packages(g, &mut ai);
        let mut budgeted = cache.scoped_frame_bake_budget(4.0);
        step_scripted_ai_with_world_nav(
            &mut ai,
            1.0 / 30.0,
            |_| (false, false),
            crate::nav::OblivionNavMode::Hybrid,
            space,
            Some(&grid),
            Some(&mut phys),
            Some(&mut *budgeted),
            |_| &[],
            |_| &[],
            |_| &[],
        );
        dropped |= ai.npcs[&a34].active_drop.is_some();
        swung |= !ai.pending_melee_windups.is_empty() || !ai.pending_melee_attacks.is_empty();
        if swung {
            break;
        }
    }
    let final_p = ai.npcs[&a34].pos;
    assert!(dropped, "0x17734 must descend onto lower floor when pursuing player at lure");
    assert!(
        swung && (final_p[2] - lure[2]).abs() < 12.0,
        "0x17734 must reach and swing at player below overhang, pos={final_p:?} swung={swung}"
    );
}

/// Controls 2, 3, 4, 6 & 7 (Synthetic unrelated elevated balcony + lower arena):
/// - Arbitrary remapped FormIDs & load-order prefix shift (`0x01` vs `0x02`)
/// - Translated / non-English display names
/// - Dynamic `SetFactionReaction` runtime flip (`+80 -> -90 -> +90 -> cleared`) + cold save/reload
/// - Both `dz = -180u` and lower-ledge `dz = -96u` (`< 128u` right over target) descent
/// - Winning ESP override clearing `PKDT ALLOW_FALLS` strictly blocks combat drop!
#[test]
fn t135_synthetic_remapped_translated_overridden_and_save_reload() {
    nvf_assets::data::set_oblivion_game(true);
    for (prefix, base_off, label, ledge_z) in [
        (false, 0x4200u32, "Balcony Warden", 180.0f32),
        (true, 0x7900u32, "Sentinelle du Balcon", 96.0f32),
    ] {
        let f_guard = base_off + 1;
        let f_raider = base_off + 2;
        let pkg_id = base_off + 3;
        let npc_raider = base_off + 4;
        let npc_guard = base_off + 5;
        let cell_local = base_off + 6;
        let ref_raider = base_off + 7;
        let ref_guard = base_off + 8;

        let make_pack = |allow_falls: bool| {
            let mut pkdt = [0u8; 8];
            let flags: u32 = if allow_falls {
                fnv_game::package::flags::ALLOW_FALLS
            } else {
                0
            };
            pkdt[0..4].copy_from_slice(&flags.to_le_bytes());
            pkdt[4] = fnv_game::package::PackageType::Travel.code();
            tes4_rec(b"PACK", pkg_id, &sub(b"PKDT", &pkdt))
        };

        let make_npc = |id: u32, name: &str, fac: u32, aggr: u8, with_pkg: bool| {
            let mut body = sub(b"FULL", &cstr(name));
            body.extend_from_slice(&sub(b"SNAM", &[fac.to_le_bytes(), [0; 4]].concat()));
            let mut aidt = [0u8; 12];
            aidt[0] = aggr;
            aidt[1] = 100;
            aidt[2] = 50;
            body.extend_from_slice(&sub(b"AIDT", &aidt));
            if with_pkg {
                body.extend_from_slice(&sub(b"PKID", &pkg_id.to_le_bytes()));
            }
            tes4_rec(b"NPC_", id, &body)
        };

        let raider_start = [0.0f32, 0.0, ledge_z];
        let guard_pos = if ledge_z < 120.0 {
            // Directly below takeoff (`horiz = 60 <= 80`, clear of `x <= 20` overhang slab, `dz = -96`)
            // to verify the vertical melee-stop guard (`|dz| < MIN_DROP_HEIGHT`) triggers descent.
            [60.0f32, 0.0, 0.0]
        } else {
            [240.0f32, 0.0, 0.0]
        };

        // Static FACT.XNAM starts friendly (+80) between Raider and Guard.
        let facts = [
            tes4_rec(b"FACT", f_guard, &sub(b"DATA", &[0])),
            tes4_rec(
                b"FACT",
                f_raider,
                &[
                    sub(b"FULL", &cstr(label)),
                    sub(b"XNAM", &[f_guard.to_le_bytes(), 80i32.to_le_bytes()].concat()),
                ]
                .concat(),
            ),
        ]
        .concat();
        let npcs = [
            make_npc(npc_raider, label, f_raider, 85, true),
            make_npc(npc_guard, "Target", f_guard, 5, false),
        ]
        .concat();
        let placed = [
            refr_achr(ref_raider, "SynthRaiderRef", npc_raider, raider_start),
            refr_achr(ref_guard, "SynthGuardRef", npc_guard, guard_pos),
        ]
        .concat();
        let cell_blob = [
            tes4_rec(b"CELL", cell_local, &sub(b"DATA", &[1])),
            tes4_grup(
                cell_local.to_le_bytes(),
                6,
                &tes4_grup(cell_local.to_le_bytes(), 8, &placed),
            ),
        ]
        .concat();

        let mod_idx = u32::from(prefix);
        let gid = |local: u32| FormId((mod_idx << 24) | local);

        for override_clear_falls in [false, true] {
            let mut plugins = Vec::new();
            if prefix {
                plugins.push(tes4_plugin_with_masters("Prefix.esm", &[], &[]));
            }
            plugins.push(tes4_plugin_with_masters(
                "Arena.esm",
                &[],
                &[
                    (b"FACT", facts.clone()),
                    (b"PACK", make_pack(true)),
                    (b"NPC_", npcs.clone()),
                    (b"CELL", cell_blob.clone()),
                ],
            ));
            if override_clear_falls {
                // Winning ESP override clears PKDT ALLOW_FALLS on the exact package.
                plugins.push(tes4_plugin_with_masters(
                    "NoDrops.esp",
                    &["Arena.esm"],
                    &[(b"PACK", make_pack(false))],
                ));
            }
            let plugins: &'static [fnv_esm::Plugin] = Box::leak(plugins.into_boxed_slice());
            let lo = fnv_esm::LoadOrder::new(plugins).unwrap();
            let mut sc = ScriptState::over_plugins(plugins);
            let g = &mut sc.rt.as_mut().unwrap().game;
            let cell = gid(cell_local);
            let raider = gid(ref_raider);
            let guard = gid(ref_guard);
            let fac_r = gid(f_raider);
            let fac_g = gid(f_guard);

            g.set_loaded([cell].into_iter().collect());
            for (id, p) in [(raider, raider_start), (guard, guard_pos), (FormId::PLAYER_REF, [500.0, 500.0, 0.0])] {
                let live = g.world.get(id).unwrap();
                live.cell = Some(cell);
                live.pos = p;
            }
            g.evaluate_package(raider);

            // Build synthetic 2-level arena collision: upper balcony [-80..=20, -100..=100, ledge_z],
            // lower floor [-100..=400, -160..=160, 0].
            let mut phys = make_phys();
            assert!(phys
                .world
                .add_static_box(1, [-30.0, 0.0, ledge_z - 8.0], [50.0, 100.0, 8.0]));
            assert!(phys
                .world
                .add_static_box(2, [150.0, 0.0, -8.0], [250.0, 160.0, 8.0]));
            phys.world.update_queries();

            let space = Space::Interior(cell.0);
            let gr = make_grid(
                cell.0,
                &[
                    [-40.0, 0.0, ledge_z],
                    [0.0, 0.0, ledge_z],
                    [130.0, 0.0, 0.0],
                    guard_pos,
                ],
                &[(0, 1), (2, 3)],
            );

            let mut ai = OblivionAiSystemState {
                player_cell_id: cell.0,
                player_space: Some(space),
                player_pos: [500.0, 500.0, 0.0],
                faction_reactions: winning_faction_reactions(&lo),
                ..Default::default()
            };
            ai.pathgrids.insert(cell.0, gr.clone());
            for (id, base_local, p) in [
                (raider, npc_raider, raider_start),
                (guard, npc_guard, guard_pos),
            ] {
                let mut npc = OblivionNpcAiState {
                    form_id: id,
                    cell_id: cell.0,
                    space: Some(space),
                    pos: p,
                    move_speed: 100.0,
                    ..Default::default()
                };
                sync_loaded_actor_profile(g, &mut npc, gid(base_local), false);
                attach_package_flags(g, &mut npc);
                ai.npcs.insert(id, npc);
            }
            assert_eq!(ai.npcs[&raider].allow_falls, !override_clear_falls);

            // Step 1: With static friendly +80 reaction, raider does NOT attack or descend.
            sync_actor_packages(g, &mut ai);
            assert_eq!(ai.faction_reactions.get(&(fac_r, fac_g)), Some(&80));
            assert!(ai.melee_pursuit.is_empty());

            // Step 2: Runtime SetFactionReaction flips Raider -> Guard to -90 + cold save/reload.
            g.forms.faction_modifiers.entry(fac_r).or_default().insert(fac_g, -90);
            reload_game(g);
            g.set_loaded([cell].into_iter().collect());
            g.world.get(raider).unwrap().pos = raider_start;
            g.world.get(guard).unwrap().pos = guard_pos;
            detect_pair(g, raider, guard, guard_pos);
            assert!(!g.awareness.forced.contains(&(raider, guard)));
            g.awareness.engage.insert(raider, (80.0, 100.0));

            sync_actor_packages(g, &mut ai);
            assert_eq!(ai.faction_reactions.get(&(fac_r, fac_g)), Some(&-90));
            assert_eq!(ai.melee_pursuit.get(&raider), Some(&(guard, 80.0)));

            let mut cache = crate::navmesh::OblivionRuntimeNavCache::default();
            let mut dropped = false;
            for _ in 0..240 {
                step_scripted_ai_with_world_nav(
                    &mut ai,
                    1.0 / 30.0,
                    |id| (id == guard, false),
                    crate::nav::OblivionNavMode::Hybrid,
                    space,
                    None,
                    Some(&mut phys),
                    Some(&mut cache),
                    |_| &[],
                    |_| &[],
                    |_| &[],
                );
                dropped |= ai.npcs[&raider].active_drop.is_some();
                if ai.npcs[&raider].active_drop.is_none()
                    && Vec3::from(ai.npcs[&raider].pos).distance(guard_pos.into()) <= 85.0
                    && ai.npcs[&raider].pos[2].abs() < 4.0
                {
                    break;
                }
            }
            let end_pos = ai.npcs[&raider].pos;
            if override_clear_falls {
                assert!(
                    !dropped && (end_pos[2] - ledge_z).abs() < 2.0,
                    "winning override clearing ALLOW_FALLS must forbid drop, got {end_pos:?}"
                );
            } else {
                assert!(
                    dropped
                        && end_pos[2].abs() < 4.0
                        && Vec3::from(end_pos).distance(guard_pos.into()) <= 85.0,
                    "remapped/translated hostile melee NPC ({label}, dz=-{ledge_z}) must descend and engage, got {end_pos:?}"
                );
            }

            // Step 3: Dynamic reaction flip back to +90 and clear restores static baseline (+80).
            g.forms.faction_modifiers.entry(fac_r).or_default().insert(fac_g, 90);
            sync_actor_packages(g, &mut ai);
            assert_eq!(ai.faction_reactions.get(&(fac_r, fac_g)), Some(&90));
            g.forms.faction_modifiers.clear();
            sync_actor_packages(g, &mut ai);
            assert_eq!(
                ai.faction_reactions.get(&(fac_r, fac_g)),
                Some(&80),
                "clearing runtime faction override must cleanly restore static winning ESM baseline"
            );
        }
    }
}

/// Negative controls & Control 5 (absent records / Fallout isolation):
/// 1. Lethal drop (> MAX_SAFE_DROP_HEIGHT = 320u) & void (no floor) -> MUST refuse jump.
/// 2. Solid wall / tall barrier & closed unauthorized door at lip -> MUST NOT phase through.
/// 3. Ranged bowman (high stop distance OR `loaded_bows`) -> MUST NOT melee-chase or drop.
/// 4. Non-hostile / passive (`aggression <= 5`) -> MUST NOT trigger combat or drop.
/// 5. Target ABOVE (uphill on disconnected upper balcony) -> MUST NOT teleport or drop.
/// 6. Steep unwalkable landing (`normal.z < 0.62`) & prop-obstructed landing -> MUST reject.
/// 7. Solid-wall `B127` isolation for undetected enemy behind full wall -> MUST stay occluded.
/// 8. Fallout/TTW isolation (`!game.is_oblivion()`) -> `sync_actor_packages` is a strict no-op.
#[test]
fn t135_negative_controls_lethal_barriers_ranged_uphill_steep_and_isolation() {
    nvf_assets::data::set_oblivion_game(true);
    let cell: u32 = 0x9100;
    let space = Space::Interior(cell);
    let actor = FormId(0x9101);
    let target = FormId(0x9102);

    let run_pursuit = |phys: &mut PhysState,
                       gr: &PathGrid,
                       start: [f32; 3],
                       goal: [f32; 3],
                       loaded_bow: bool,
                       closed_door_refs: &[u32]|
     -> ([f32; 3], bool) {
        let mut ai = OblivionAiSystemState {
            player_cell_id: cell,
            player_space: Some(space),
            player_pos: [900.0, 900.0, 0.0],
            ..Default::default()
        };
        ai.pathgrids.insert(cell, gr.clone());
        for (id, p) in [(actor, start), (target, goal)] {
            ai.npcs.insert(
                id,
                OblivionNpcAiState {
                    form_id: id,
                    cell_id: cell,
                    space: Some(space),
                    pos: p,
                    move_speed: 100.0,
                    confidence: 100,
                    aggression: 90,
                    allow_falls: true,
                    ..Default::default()
                },
            );
        }
        ai.melee_pursuit.insert(actor, (target, 80.0));
        if loaded_bow {
            ai.loaded_bows.insert(actor, false);
        }
        let mut cache = crate::navmesh::OblivionRuntimeNavCache::default();
        let mut dropped = false;
        for _ in 0..120 {
            step_scripted_ai_with_world_nav(
                &mut ai,
                1.0 / 30.0,
                |id| (id == target, false),
                crate::nav::OblivionNavMode::Hybrid,
                space,
                None,
                Some(phys),
                Some(&mut cache),
                |_| closed_door_refs,
                |_| &[],
                |_| &[],
            );
            dropped |= ai.npcs[&actor].active_drop.is_some();
        }
        (ai.npcs[&actor].pos, dropped)
    };

    // 1a. Lethal drop (420u > MAX_SAFE_DROP_HEIGHT = 320u).
    {
        let mut phys = make_phys();
        assert!(phys.world.add_static_box(1, [-30.0, 0.0, 412.0], [50.0, 100.0, 8.0]));
        assert!(phys.world.add_static_box(2, [150.0, 0.0, -8.0], [250.0, 160.0, 8.0]));
        phys.world.update_queries();
        let gr = make_grid(cell, &[[0.0, 0.0, 420.0], [130.0, 0.0, 0.0], [220.0, 0.0, 0.0]], &[(1, 2)]);
        let (pos, dropped) = run_pursuit(&mut phys, &gr, [0.0, 0.0, 420.0], [220.0, 0.0, 0.0], false, &[]);
        assert!(!dropped && (pos[2] - 420.0).abs() < 2.0, "lethal 420u drop must be refused: {pos:?}");
    }

    // 1b. Void / abyss (no lower floor collision).
    {
        let mut phys = make_phys();
        assert!(phys.world.add_static_box(1, [-30.0, 0.0, 172.0], [50.0, 100.0, 8.0]));
        phys.world.update_queries();
        let gr = make_grid(cell, &[[0.0, 0.0, 180.0], [130.0, 0.0, 0.0], [220.0, 0.0, 0.0]], &[(1, 2)]);
        let (pos, dropped) = run_pursuit(&mut phys, &gr, [0.0, 0.0, 180.0], [220.0, 0.0, 0.0], false, &[]);
        assert!(!dropped && (pos[2] - 180.0).abs() < 2.0, "void with no floor must be refused: {pos:?}");
    }

    // 2a. Solid wall / tall barrier blocking the balcony lip.
    {
        let mut phys = make_phys();
        assert!(phys.world.add_static_box(1, [-30.0, 0.0, 172.0], [50.0, 100.0, 8.0]));
        assert!(phys.world.add_static_box(2, [150.0, 0.0, -8.0], [250.0, 160.0, 8.0]));
        assert!(phys.world.add_static_box(3, [40.0, 0.0, 220.0], [6.0, 100.0, 120.0]));
        phys.world.update_queries();
        let gr = make_grid(cell, &[[0.0, 0.0, 180.0], [130.0, 0.0, 0.0], [220.0, 0.0, 0.0]], &[(1, 2)]);
        let (pos, dropped) = run_pursuit(&mut phys, &gr, [0.0, 0.0, 180.0], [220.0, 0.0, 0.0], false, &[]);
        assert!(!dropped && (pos[2] - 180.0).abs() < 2.0 && pos[0] < 35.0, "solid barrier must block drop: {pos:?}");
    }

    // 2b. Closed unauthorized/locked door blocking the lip (not excluded in actor_doors).
    {
        let mut phys = make_phys();
        assert!(phys.world.add_static_box(1, [-30.0, 0.0, 172.0], [50.0, 100.0, 8.0]));
        assert!(phys.world.add_static_box(2, [150.0, 0.0, -8.0], [250.0, 160.0, 8.0]));
        // Closed locked door ref 0x9990 sealing the balcony exit.
        assert!(phys.world.add_static_box(0x9990, [40.0, 0.0, 240.0], [6.0, 100.0, 90.0]));
        phys.world.update_queries();
        let gr = make_grid(cell, &[[0.0, 0.0, 180.0], [130.0, 0.0, 0.0], [220.0, 0.0, 0.0]], &[(1, 2)]);
        let (pos, dropped) = run_pursuit(&mut phys, &gr, [0.0, 0.0, 180.0], [220.0, 0.0, 0.0], false, &[]);
        assert!(!dropped && (pos[2] - 180.0).abs() < 2.0, "closed locked door must block drop: {pos:?}");
    }

    // 3a. Ranged bowman with `loaded_bows` present NEVER enters melee pursuit or drops.
    {
        let mut phys = make_phys();
        assert!(phys.world.add_static_box(1, [-30.0, 0.0, 172.0], [50.0, 100.0, 8.0]));
        assert!(phys.world.add_static_box(2, [150.0, 0.0, -8.0], [250.0, 160.0, 8.0]));
        phys.world.update_queries();
        let gr = make_grid(cell, &[[0.0, 0.0, 180.0], [130.0, 0.0, 0.0], [220.0, 0.0, 0.0]], &[(1, 2)]);
        let (pos, dropped) = run_pursuit(&mut phys, &gr, [0.0, 0.0, 180.0], [220.0, 0.0, 0.0], true, &[]);
        assert!(!dropped && (pos[2] - 180.0).abs() < 2.0, "armed archer must NOT jump off balcony for melee: {pos:?}");

        // Also verify player-combat archer with blocked shot (`loaded_bows = false`) does NOT drop.
        let mut ai_p = OblivionAiSystemState {
            player_cell_id: cell,
            player_space: Some(space),
            player_pos: [220.0, 0.0, 0.0],
            ..Default::default()
        };
        ai_p.pathgrids.insert(cell, gr.clone());
        ai_p.npcs.insert(
            actor,
            OblivionNpcAiState {
                form_id: actor,
                cell_id: cell,
                space: Some(space),
                pos: [0.0, 0.0, 180.0],
                move_speed: 100.0,
                confidence: 100,
                aggression: 90,
                provoked: true,
                allow_falls: true,
                ..Default::default()
            },
        );
        ai_p.loaded_bows.insert(actor, false);
        let mut cache = crate::navmesh::OblivionRuntimeNavCache::default();
        for _ in 0..90 {
            step_scripted_ai_with_world_nav(
                &mut ai_p,
                1.0 / 30.0,
                |_| (false, false),
                crate::nav::OblivionNavMode::Hybrid,
                space,
                None,
                Some(&mut phys),
                Some(&mut cache),
                |_| &[],
                |_| &[],
                |_| &[],
            );
            assert!(ai_p.npcs[&actor].active_drop.is_none());
        }
        assert!(
            (ai_p.npcs[&actor].pos[2] - 180.0).abs() < 2.0,
            "ranged archer chasing player must stay on balcony, got {:?}",
            ai_p.npcs[&actor].pos
        );
    }

    // 3b & 4. Ranged engage stop distance (`1560.0 >= MELEE_PURSUIT_STOP_MAX`) AND passive actor
    //         (`aggression <= 5`) inside `sync_actor_packages`.
    {
        let f_a = 0x5101u32;
        let f_b = 0x5102u32;
        let n_arch = 0x5110u32;
        let n_pass = 0x5111u32;
        let n_tgt = 0x5112u32;
        let c_loc = 0x5120u32;
        let r_arch = 0x5130u32;
        let r_pass = 0x5131u32;
        let r_tgt = 0x5132u32;
        let mk_npc = |id: u32, fac: u32, aggr: u8| {
            let mut body = sub(b"SNAM", &[fac.to_le_bytes(), [0; 4]].concat());
            let mut aidt = [0u8; 12];
            aidt[0] = aggr;
            aidt[1] = 100;
            body.extend_from_slice(&sub(b"AIDT", &aidt));
            tes4_rec(b"NPC_", id, &body)
        };
        let plugin = tes4_plugin_with_masters(
            "NegControls.esm",
            &[],
            &[
                (
                    b"FACT",
                    [
                        tes4_rec(b"FACT", f_b, &sub(b"DATA", &[0])),
                        tes4_rec(
                            b"FACT",
                            f_a,
                            &sub(b"XNAM", &[f_b.to_le_bytes(), (-90i32).to_le_bytes()].concat()),
                        ),
                    ]
                    .concat(),
                ),
                (
                    b"NPC_",
                    [mk_npc(n_arch, f_a, 90), mk_npc(n_pass, f_a, 5), mk_npc(n_tgt, f_b, 5)]
                        .concat(),
                ),
                (
                    b"CELL",
                    [
                        tes4_rec(b"CELL", c_loc, &sub(b"DATA", &[1])),
                        tes4_grup(
                            c_loc.to_le_bytes(),
                            6,
                            &tes4_grup(
                                c_loc.to_le_bytes(),
                                8,
                                &[
                                    refr_achr(r_arch, "Arch", n_arch, [0.0, 0.0, 180.0]),
                                    refr_achr(r_pass, "Pass", n_pass, [-20.0, 0.0, 180.0]),
                                    refr_achr(r_tgt, "Tgt", n_tgt, [220.0, 0.0, 0.0]),
                                ]
                                .concat(),
                            ),
                        ),
                    ]
                    .concat(),
                ),
            ],
        );
        let plugins: &'static [fnv_esm::Plugin] = Box::leak(Box::new([plugin]));
        let lo = fnv_esm::LoadOrder::new(plugins).unwrap();
        let mut sc = ScriptState::over_plugins(plugins);
        let g = &mut sc.rt.as_mut().unwrap().game;
        let cid = FormId(c_loc);
        g.set_loaded([cid].into_iter().collect());
        let mut ai = OblivionAiSystemState {
            player_cell_id: c_loc,
            player_space: Some(Space::Interior(c_loc)),
            faction_reactions: winning_faction_reactions(&lo),
            ..Default::default()
        };
        for (r, b, p) in [
            (r_arch, n_arch, [0.0, 0.0, 180.0]),
            (r_pass, n_pass, [-20.0, 0.0, 180.0]),
            (r_tgt, n_tgt, [220.0, 0.0, 0.0]),
        ] {
            let live = g.world.get(FormId(r)).unwrap();
            live.cell = Some(cid);
            live.pos = p;
            let mut npc = OblivionNpcAiState {
                form_id: FormId(r),
                cell_id: c_loc,
                space: Some(Space::Interior(c_loc)),
                pos: p,
                allow_falls: true,
                ..Default::default()
            };
            sync_loaded_actor_profile(g, &mut npc, FormId(b), false);
            ai.npcs.insert(FormId(r), npc);
        }
        detect_pair(g, FormId(r_arch), FormId(r_tgt), [220.0, 0.0, 0.0]);
        g.awareness.engage.insert(FormId(r_arch), (1560.0, 2000.0));
        sync_actor_packages(g, &mut ai);
        assert!(
            !ai.melee_pursuit.contains_key(&FormId(r_arch)),
            "ranged engage stop (1560u >= 300u) must NOT be admitted to melee_pursuit"
        );
        assert_eq!(
            g.combat_target_of(FormId(r_pass)),
            None,
            "passive actor (aggression <= 5) must NOT start combat despite negative faction reaction"
        );
    }

    // 5. Target ABOVE (uphill on disconnected balcony, dz = +180u) -> must NOT teleport or drop.
    {
        let mut phys = make_phys();
        assert!(phys.world.add_static_box(1, [-30.0, 0.0, 172.0], [50.0, 100.0, 8.0]));
        assert!(phys.world.add_static_box(2, [150.0, 0.0, -8.0], [250.0, 160.0, 8.0]));
        phys.world.update_queries();
        let gr = make_grid(cell, &[[0.0, 0.0, 180.0], [130.0, 0.0, 0.0], [220.0, 0.0, 0.0]], &[(1, 2)]);
        let (pos, dropped) = run_pursuit(&mut phys, &gr, [220.0, 0.0, 0.0], [0.0, 0.0, 180.0], false, &[]);
        assert!(!dropped && pos[2].abs() < 4.0, "uphill disconnected target must not trigger drop/teleport: {pos:?}");
    }

    // 6a. Unwalkable steep landing (`normal.z < 0.62`, ~63° incline).
    {
        let mut phys = make_phys();
        assert!(phys.world.add_static_box(1, [-30.0, 0.0, 172.0], [50.0, 100.0, 8.0]));
        // Steep ramp under x in [80..180]: rises 200u over 100u -> normal.z = 1/sqrt(5) = 0.447 < 0.62.
        let verts = [
            [80.0, -100.0, -100.0],
            [180.0, -100.0, 100.0],
            [180.0, 100.0, 100.0],
            [80.0, 100.0, -100.0],
        ];
        let tris = [[0, 1, 2], [0, 2, 3], [0, 2, 1], [0, 3, 2]];
        assert!(phys.world.add_static_trimesh(2, &verts, &tris));
        phys.world.update_queries();
        assert!(
            crate::steering::verified_ledge_drop(
                &mut phys,
                [0.0, 0.0, 180.0],
                [130.0, 0.0, 0.0],
                22.0,
                128.0,
                &[],
            )
            .is_none(),
            "steep landing (normal.z=0.45 < 0.62) must be rejected"
        );
    }

    // 6b. Dynamic prop obstructing the landing point (planning vs execution parity).
    {
        let mut phys = make_phys();
        assert!(phys.world.add_static_box(1, [-30.0, 0.0, 172.0], [50.0, 100.0, 8.0]));
        assert!(phys.world.add_static_box(2, [150.0, 0.0, -8.0], [250.0, 160.0, 8.0]));
        // Add a dynamic crate right on the landing spot [130, 0, 20].
        let pose = fnv_phys::RefPose {
            form_id: 99,
            position: [130.0, 0.0, 24.0],
            rotation: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
            scale: 1.0,
        };
        let prop = fnv_collide::CollisionObject {
            node: None,
            node_block: 0,
            node_transform: fnv_collide::Iso::IDENTITY,
            body_transform: fnv_collide::Iso::IDENTITY,
            motion: fnv_collide::Motion::Dynamic,
            layer: fnv_phys::layers::CLUTTER,
            mass: 10.0,
            friction: 0.5,
            restitution: 0.0,
            shape: std::sync::Arc::new(fnv_collide::Shape::Box {
                half_extents: [24.0, 24.0, 24.0],
            }),
            shell: 0.0,
            material: None,
            wind: false,
        };
        phys.world.add_ref(&pose, &[prop]);
        phys.world.update_queries();
        assert!(
            crate::steering::verified_ledge_drop(
                &mut phys,
                [0.0, 0.0, 180.0],
                [130.0, 0.0, 0.0],
                22.0,
                128.0,
                &[],
            )
            .is_none(),
            "dynamic prop obstructing landing must be rejected by verified_ledge_drop"
        );
    }

    // 7. Solid-wall B127 isolation: undetected hostile behind a solid dungeon wall stays occluded.
    {
        let mut phys = make_phys();
        assert!(phys.world.add_static_box(1, [0.0, 0.0, -8.0], [300.0, 200.0, 8.0]));
        assert!(phys.world.add_static_box(2, [100.0, 0.0, 100.0], [8.0, 200.0, 120.0]));
        phys.world.update_queries();
        let mut ai = OblivionAiSystemState {
            player_cell_id: cell,
            player_space: Some(space),
            player_pos: [0.0, 0.0, 0.0],
            ..Default::default()
        };
        ai.npcs.insert(
            actor,
            OblivionNpcAiState {
                form_id: actor,
                cell_id: cell,
                space: Some(space),
                pos: [200.0, 0.0, 0.0],
                aggression: 95,
                confidence: 100,
                allow_falls: true,
                ..Default::default()
            },
        );
        step_scripted_ai_with_world_nav(
            &mut ai,
            0.1,
            |_| (false, false),
            crate::nav::OblivionNavMode::Hybrid,
            space,
            None,
            Some(&mut phys),
            None,
            |_| &[],
            |_| &[],
            |_| &[],
        );
        assert!(
            !ai.npcs[&actor].combat_target_player && ai.npcs[&actor].pos == [200.0, 0.0, 0.0],
            "undetected hostile behind solid wall must stay occluded (B127)"
        );
    }

    // 8. Fallout / TTW isolation (`!game.is_oblivion()`): `sync_actor_packages` is a strict no-op.
    {
        let mut sc = ScriptState::over_plugins(&[]);
        let g = &mut sc.rt.as_mut().unwrap().game;
        assert!(!g.is_oblivion());
        g.forms
            .faction_modifiers
            .entry(FormId(0x10))
            .or_default()
            .insert(FormId(0x20), -100);
        let mut ai = OblivionAiSystemState::default();
        ai.npcs.insert(
            actor,
            OblivionNpcAiState {
                form_id: actor,
                cell_id: cell,
                aggression: 90,
                confidence: 100,
                ..Default::default()
            },
        );
        sync_actor_packages(g, &mut ai);
        assert!(ai.faction_reactions.is_empty());
        assert!(ai.faction_reaction_baselines.is_empty());
        assert!(ai.melee_pursuit.is_empty());
        assert!(ai.awareness_player_combat.is_empty());
    }
}

fn make_balcony_scene(ledge_z: f32) -> PhysState {
    let mut phys = make_phys();
    assert!(phys
        .world
        .add_static_box(1, [-30.0, 0.0, ledge_z - 8.0], [50.0, 100.0, 8.0]));
    assert!(phys
        .world
        .add_static_box(2, [150.0, 0.0, -8.0], [250.0, 160.0, 8.0]));
    phys.world.update_queries();
    phys
}

fn make_c2_plugin(
    name: &str,
    base_off: u32,
    attacker_aggr: u8,
    attacker_is_creature: bool,
    static_reaction: i32,
) -> (
    &'static [fnv_esm::Plugin],
    fnv_esm::LoadOrder<'static>,
    FormId,
    FormId,
    FormId,
    FormId,
    FormId,
    FormId,
    FormId,
) {
    let f_a = base_off + 1;
    let f_b = base_off + 2;
    let pkg_id = base_off + 3;
    let base_atk = base_off + 4;
    let base_tgt = base_off + 5;
    let cell_id = base_off + 6;
    let ref_atk = base_off + 7;
    let ref_tgt = base_off + 8;

    let mut pkdt = [0u8; 8];
    pkdt[0..4].copy_from_slice(&fnv_game::package::flags::ALLOW_FALLS.to_le_bytes());
    pkdt[4] = fnv_game::package::PackageType::Travel.code();
    let pack = tes4_rec(b"PACK", pkg_id, &sub(b"PKDT", &pkdt));

    let mk_actor = |sig: &[u8; 4], id: u32, fac: u32, aggr: u8, with_pkg: bool| {
        let mut body = sub(b"SNAM", &[fac.to_le_bytes(), [0; 4]].concat());
        let mut aidt = [0u8; 12];
        aidt[0] = aggr;
        aidt[1] = 100;
        aidt[2] = 50;
        body.extend_from_slice(&sub(b"AIDT", &aidt));
        if with_pkg {
            body.extend_from_slice(&sub(b"PKID", &pkg_id.to_le_bytes()));
        }
        tes4_rec(sig, id, &body)
    };

    let facts = [
        tes4_rec(b"FACT", f_b, &sub(b"DATA", &[0])),
        tes4_rec(
            b"FACT",
            f_a,
            &sub(
                b"XNAM",
                &[f_b.to_le_bytes(), static_reaction.to_le_bytes()].concat(),
            ),
        ),
    ]
    .concat();

    let mut groups: Vec<(&[u8; 4], Vec<u8>)> = vec![(b"FACT", facts), (b"PACK", pack)];
    let placed;
    if attacker_is_creature {
        groups.push((
            b"CREA",
            mk_actor(b"CREA", base_atk, f_a, attacker_aggr, true),
        ));
        groups.push((b"NPC_", mk_actor(b"NPC_", base_tgt, f_b, 5, false)));
        let mut data = [0u8; 24];
        data[8..12].copy_from_slice(&180.0f32.to_le_bytes());
        let acre = tes4_rec(
            b"ACRE",
            ref_atk,
            &[
                sub(b"EDID", &cstr("C2CreaAtk")),
                sub(b"NAME", &base_atk.to_le_bytes()),
                sub(b"DATA", &data),
            ]
            .concat(),
        );
        placed = [acre, refr_achr(ref_tgt, "C2Tgt", base_tgt, [220.0, 0.0, 0.0])].concat();
    } else {
        groups.push((
            b"NPC_",
            [
                mk_actor(b"NPC_", base_atk, f_a, attacker_aggr, true),
                mk_actor(b"NPC_", base_tgt, f_b, 5, false),
            ]
            .concat(),
        ));
        placed = [
            refr_achr(ref_atk, "C2NpcAtk", base_atk, [0.0, 0.0, 180.0]),
            refr_achr(ref_tgt, "C2Tgt", base_tgt, [220.0, 0.0, 0.0]),
        ]
        .concat();
    }
    let cell_blob = [
        tes4_rec(b"CELL", cell_id, &sub(b"DATA", &[1])),
        tes4_grup(
            cell_id.to_le_bytes(),
            6,
            &tes4_grup(cell_id.to_le_bytes(), 8, &placed),
        ),
    ]
    .concat();
    groups.push((b"CELL", cell_blob));

    let plugin = tes4_plugin_with_masters(name, &[], &groups);
    let plugins: &'static [fnv_esm::Plugin] = Box::leak(Box::new([plugin]));
    let lo = fnv_esm::LoadOrder::new(plugins).unwrap();
    (
        plugins,
        lo,
        FormId(cell_id),
        FormId(ref_atk),
        FormId(ref_tgt),
        FormId(base_atk),
        FormId(base_tgt),
        FormId(f_a),
        FormId(f_b),
    )
}

/// Cycle-2 H1: Uniform ranged exclusion across BOTH creatures and humanoids AND across BOTH
/// NPC and player targets (`299` admitted vs `300` / `1560` excluded), plus pre-takeoff bow
/// recheck revoking grounded planned drops while allowing already-airborne drops to finish.
#[test]
fn t135_c2_h1_uniform_ranged_exclusion_and_pre_takeoff_recheck() {
    nvf_assets::data::set_oblivion_game(true);
    let start = [-40.0f32, 0.0, 180.0];
    let lower_goal = [220.0f32, 0.0, 0.0];

    // 1. Exhaustive 299 / 300 / 1560 matrix across {humanoid, creature} x {NPC, player}.
    for is_creature in [false, true] {
        for vs_player in [false, true] {
            for (idx, stop) in [299.0f32, 300.0, 1560.0].into_iter().enumerate() {
                let off = 0x6100 + (u32::from(is_creature) * 0x400)
                    + (u32::from(vs_player) * 0x200)
                    + (idx as u32 * 0x40);
                let (plugins, lo, cell, atk, tgt, base_atk, base_tgt, _, _) =
                    make_c2_plugin("H1Matrix.esm", off, 90, is_creature, -90);
                let mut sc = ScriptState::over_plugins(plugins);
                let g = &mut sc.rt.as_mut().unwrap().game;
                g.set_loaded([cell].into_iter().collect());
                let player_pos = if vs_player {
                    lower_goal
                } else {
                    [800.0, 800.0, 0.0]
                };
                for (id, p) in [(atk, start), (tgt, lower_goal), (FormId::PLAYER_REF, player_pos)] {
                    let live = g.world.get(id).unwrap();
                    live.cell = Some(cell);
                    live.pos = p;
                }
                g.evaluate_package(atk);

                let mut phys = make_balcony_scene(180.0);
                let space = Space::Interior(cell.0);
                let gr = make_grid(
                    cell.0,
                    &[start, [0.0, 0.0, 180.0], [130.0, 0.0, 0.0], lower_goal],
                    &[(0, 1), (2, 3)],
                );
                let mut ai = OblivionAiSystemState {
                    player_cell_id: cell.0,
                    player_space: Some(space),
                    player_pos,
                    faction_reactions: winning_faction_reactions(&lo),
                    ..Default::default()
                };
                ai.pathgrids.insert(cell.0, gr);
                for (id, base, p) in [(atk, base_atk, start), (tgt, base_tgt, lower_goal)] {
                    let mut npc = OblivionNpcAiState {
                        form_id: id,
                        cell_id: cell.0,
                        space: Some(space),
                        pos: p,
                        move_speed: 110.0,
                        ..Default::default()
                    };
                    sync_loaded_actor_profile(g, &mut npc, base, false);
                    attach_package_flags(g, &mut npc);
                    if id == atk {
                        npc.is_creature = is_creature;
                        if vs_player {
                            // Even if independently provoked with no loaded_bows entry,
                            // ranged engage >= 300u MUST still prevent melee pursuit/drop/swing.
                            npc.provoked = true;
                        }
                    }
                    ai.npcs.insert(id, npc);
                }

                let opponent = if vs_player { FormId::PLAYER_REF } else { tgt };
                assert!(g.start_combat(atk, opponent));
                g.awareness.engage.insert(atk, (stop, stop + 50.0));
                sync_actor_packages(g, &mut ai);

                let expect_melee = stop < 300.0;
                if vs_player {
                    assert_eq!(
                        ai.awareness_player_combat.contains(&atk),
                        expect_melee,
                        "creature={is_creature} vs_player={vs_player} stop={stop}"
                    );
                } else {
                    assert_eq!(
                        ai.melee_pursuit.contains_key(&atk),
                        expect_melee,
                        "creature={is_creature} vs_player={vs_player} stop={stop}"
                    );
                }
                assert_eq!(ai.ranged_combatants.contains(&atk), !expect_melee);

                let mut cache = crate::navmesh::OblivionRuntimeNavCache::default();
                let mut dropped = false;
                let mut swung = false;
                for _ in 0..180 {
                    g.world.get(atk).unwrap().pos = ai.npcs[&atk].pos;
                    sync_actor_packages(g, &mut ai);
                    step_scripted_ai_with_world_nav(
                        &mut ai,
                        1.0 / 30.0,
                        |id| (id == tgt, false),
                        crate::nav::OblivionNavMode::Hybrid,
                        space,
                        None,
                        Some(&mut phys),
                        Some(&mut cache),
                        |_| &[],
                        |_| &[],
                        |_| &[],
                    );
                    dropped |= ai.npcs[&atk].active_drop.is_some();
                    swung |= !ai.pending_melee_windups.is_empty()
                        || !ai.pending_melee_attacks.is_empty();
                    if expect_melee
                        && ai.npcs[&atk].active_drop.is_none()
                        && ai.npcs[&atk].pos[2].abs() < 4.0
                    {
                        break;
                    }
                }
                let final_pos = ai.npcs[&atk].pos;
                if expect_melee {
                    assert!(
                        dropped && final_pos[2].abs() < 4.0,
                        "creature={is_creature} vs_player={vs_player} stop={stop} must descend: {final_pos:?}"
                    );
                } else {
                    assert!(
                        !dropped && !swung && (final_pos[2] - 180.0).abs() < 2.0,
                        "creature={is_creature} vs_player={vs_player} stop={stop} must NOT drop or swing: {final_pos:?}"
                    );
                }
            }
        }
    }

    // 2. Equipping a blocked bow immediately BEFORE takeoff (grounded planned drop already
    //    exists from prior tick, sync_archers updates loaded_bows AFTER sync_actor_packages)
    //    must revoke the grounded drop; equipping a bow AFTER takeoff (already airborne) must
    //    still finish the airborne drop cleanly onto the lower floor.
    for equip_while_airborne in [false, true] {
        let cell: u32 = 0x6F00 + u32::from(equip_while_airborne);
        let space = Space::Interior(cell);
        let actor = FormId(0x6F10);
        let mut phys = make_balcony_scene(180.0);
        let gr = make_grid(
            cell,
            &[start, [0.0, 0.0, 180.0], [130.0, 0.0, 0.0], lower_goal],
            &[(0, 1), (2, 3)],
        );
        let mut ai = OblivionAiSystemState {
            player_cell_id: cell,
            player_space: Some(space),
            player_pos: lower_goal,
            ..Default::default()
        };
        ai.pathgrids.insert(cell, gr);
        ai.npcs.insert(
            actor,
            OblivionNpcAiState {
                form_id: actor,
                cell_id: cell,
                space: Some(space),
                pos: start,
                move_speed: 110.0,
                aggression: 90,
                confidence: 100,
                provoked: true,
                allow_falls: true,
                ..Default::default()
            },
        );
        let mut cache = crate::navmesh::OblivionRuntimeNavCache::default();
        let mut bow_equipped = false;
        for _ in 0..180 {
            if !bow_equipped {
                let n = &ai.npcs[&actor];
                if equip_while_airborne {
                    if is_airborne_drop(n) {
                        // Simulate sync_archers inserting a blocked bow mid-air.
                        ai.loaded_bows.insert(actor, false);
                        bow_equipped = true;
                    }
                } else if !n.planned_drops.is_empty() && !is_airborne_drop(n) {
                    // Simulate actor reaching the exact takeoff lip, then sync_archers
                    // inserting a blocked bow right before takeoff!
                    let takeoff = n.planned_drops[0].0;
                    ai.npcs.get_mut(&actor).unwrap().pos = takeoff;
                    ai.loaded_bows.insert(actor, false);
                    bow_equipped = true;
                }
            }
            step_scripted_ai_with_world_nav(
                &mut ai,
                1.0 / 30.0,
                |_| (false, false),
                crate::nav::OblivionNavMode::Hybrid,
                space,
                None,
                Some(&mut phys),
                Some(&mut cache),
                |_| &[],
                |_| &[],
                |_| &[],
            );
            if bow_equipped && !equip_while_airborne {
                assert!(
                    ai.npcs[&actor].active_drop.is_none()
                        && ai.npcs[&actor].planned_drops.is_empty(),
                    "grounded planned drop must be revoked immediately on bow equip before takeoff"
                );
            }
            if equip_while_airborne
                && bow_equipped
                && ai.npcs[&actor].active_drop.is_none()
                && ai.npcs[&actor].pos[2].abs() < 4.0
            {
                break;
            }
        }
        assert!(bow_equipped, "test must trigger bow equip condition");
        let end_pos = ai.npcs[&actor].pos;
        if equip_while_airborne {
            assert!(
                end_pos[2].abs() < 4.0 && ai.npcs[&actor].active_drop.is_none(),
                "already-airborne drop must finish cleanly after bow equip: {end_pos:?}"
            );
        } else {
            assert!(
                (end_pos[2] - 180.0).abs() < 2.0,
                "blocked bow equipped immediately before takeoff must keep actor on balcony: {end_pos:?}"
            );
        }
    }
}

/// Cycle-2 H2: Awareness player combat authorizes pursuit, NOT melee damage through solid
/// partitions. Verifies (a) intervening full-height static wall before windup -> 0 strikes,
/// (b) wall introduced during windup -> 0 strikes at release, (c) intervening closed door
/// -> 0 strikes, and (d) clear same-floor positive control -> strike lands normally.
#[test]
fn t135_c2_h2_strike_requires_unobstructed_physical_los() {
    nvf_assets::data::set_oblivion_game(true);

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum PartitionCase {
        ClearPositive,
        StaticWallBefore,
        StaticWallDuringWindup,
        ClosedDoorBefore,
        ClosedDoorDuringWindup,
    }

    for (idx, case) in [
        PartitionCase::ClearPositive,
        PartitionCase::StaticWallBefore,
        PartitionCase::StaticWallDuringWindup,
        PartitionCase::ClosedDoorBefore,
        PartitionCase::ClosedDoorDuringWindup,
    ]
    .into_iter()
    .enumerate()
    {
        let off = 0x7100 + (idx as u32 * 0x40);
        // Neutral actor (aggression = 5, static reaction = 0) forced into State::Combat against PLAYER_REF.
        let (plugins, lo, cell, atk, _, base_atk, _, _, _) =
            make_c2_plugin("H2StrikeLos.esm", off, 5, false, 0);
        let mut sc = ScriptState::over_plugins(plugins);
        let g = &mut sc.rt.as_mut().unwrap().game;
        let npc_pos = [96.0f32, 0.0, 0.0];
        let player_pos = [0.0f32, 0.0, 0.0];
        g.set_loaded([cell].into_iter().collect());
        for (id, p) in [(atk, npc_pos), (FormId::PLAYER_REF, player_pos)] {
            let live = g.world.get(id).unwrap();
            live.cell = Some(cell);
            live.pos = p;
        }
        assert!(g.start_combat(atk, FormId::PLAYER_REF));

        let mut phys = make_phys();
        assert!(phys
            .world
            .add_static_box(1, [48.0, 0.0, -8.0], [200.0, 200.0, 8.0]));
        let add_partition = |phys: &mut PhysState, closed_door: bool| {
            if closed_door {
                let pose = fnv_phys::RefPose {
                    form_id: 0x7777,
                    position: [48.0, 0.0, 80.0],
                    rotation: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
                    scale: 1.0,
                };
                let door = fnv_collide::CollisionObject {
                    node: None,
                    node_block: 0,
                    node_transform: fnv_collide::Iso::IDENTITY,
                    body_transform: fnv_collide::Iso::IDENTITY,
                    motion: fnv_collide::Motion::Keyframed,
                    layer: fnv_phys::layers::STATIC,
                    mass: 0.0,
                    friction: 0.5,
                    restitution: 0.0,
                    shape: std::sync::Arc::new(fnv_collide::Shape::Box {
                        half_extents: [4.0, 120.0, 90.0],
                    }),
                    shell: 0.0,
                    material: None,
                    wind: false,
                };
                phys.world.add_ref(&pose, &[door]);
            } else {
                assert!(phys
                    .world
                    .add_static_box(2, [48.0, 0.0, 80.0], [4.0, 200.0, 120.0]));
            }
            phys.world.update_queries();
        };
        if matches!(
            case,
            PartitionCase::StaticWallBefore | PartitionCase::ClosedDoorBefore
        ) {
            add_partition(&mut phys, case == PartitionCase::ClosedDoorBefore);
        } else {
            phys.world.update_queries();
        }

        let space = Space::Interior(cell.0);
        let mut ai = OblivionAiSystemState {
            player_cell_id: cell.0,
            player_space: Some(space),
            player_pos,
            faction_reactions: winning_faction_reactions(&lo),
            ..Default::default()
        };
        let mut npc = OblivionNpcAiState {
            form_id: atk,
            cell_id: cell.0,
            space: Some(space),
            pos: npc_pos,
            move_speed: 100.0,
            ..Default::default()
        };
        sync_loaded_actor_profile(g, &mut npc, base_atk, false);
        ai.npcs.insert(atk, npc);

        let mut windups = 0usize;
        let mut strikes = 0usize;
        let mut partition_inserted = false;
        for _ in 0..45 {
            g.world.get(atk).unwrap().pos = ai.npcs[&atk].pos;
            sync_actor_packages(g, &mut ai);
            assert!(
                ai.awareness_player_combat.contains(&atk),
                "awareness must stay in State::Combat throughout windup"
            );
            step_scripted_ai_with_world_nav(
                &mut ai,
                1.0 / 30.0,
                |_| (false, false),
                crate::nav::OblivionNavMode::Hybrid,
                space,
                None,
                Some(&mut phys),
                None,
                |_| &[],
                |_| &[],
                |_| &[],
            );
            windups += ai.pending_melee_windups.len();
            strikes += ai.pending_melee_attacks.len();
            if !partition_inserted
                && ai.npcs[&atk].attack_windup_active
                && matches!(
                    case,
                    PartitionCase::StaticWallDuringWindup | PartitionCase::ClosedDoorDuringWindup
                )
            {
                add_partition(&mut phys, case == PartitionCase::ClosedDoorDuringWindup);
                partition_inserted = true;
            }
        }

        match case {
            PartitionCase::ClearPositive => {
                assert!(
                    windups > 0 && strikes > 0,
                    "clear same-floor positive control must emit melee strike (windups={windups}, strikes={strikes})"
                );
            }
            PartitionCase::StaticWallBefore | PartitionCase::ClosedDoorBefore => {
                assert_eq!(
                    strikes, 0,
                    "intervening solid wall/closed door before windup must emit 0 strikes"
                );
                assert_eq!(
                    windups, 0,
                    "intervening solid wall/closed door before windup must not start windup"
                );
            }
            PartitionCase::StaticWallDuringWindup | PartitionCase::ClosedDoorDuringWindup => {
                assert!(partition_inserted, "windup must have started before barrier insertion");
                assert_eq!(
                    strikes, 0,
                    "wall/closed door introduced during windup must emit 0 strikes at release"
                );
            }
        }
    }
}

/// Cycle-2 H3 + Audit controls:
/// (a) StopCombat before takeoff retires grounded player-chase route & planned drop on a
///     neutral actor with an unchanged ALLOW_FALLS package;
/// (b) Player yield / calm_to_player before takeoff retires grounded combat route & clears provoked;
/// (c) Tactical flight on a high-aggression actor with prior combat_target_player prevents
///     immediate reacquisition and retires grounded chase drop;
/// (d) Legitimate independent ALLOW_FALLS package Travel is preserved untouched;
/// (e) Already-airborne drop still finishes cleanly when StopCombat fires mid-air;
/// (f) Mixed SetEnemy/SetAlly + numeric faction_modifiers precedence & formerly-absent round-trip;
/// (g) Both sides of the 56u (MIN_DROP_HEIGHT) vertical melee arrival threshold.
#[test]
fn t135_c2_h3_player_route_provenance_flight_yield_calm_precedence_and_threshold() {
    nvf_assets::data::set_oblivion_game(true);
    let start = [-40.0f32, 0.0, 180.0];
    let lower_goal = [220.0f32, 0.0, 0.0];

    // (a), (b), (c), (e): Multi-tick sync-and-step combat termination & flight transitions.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum EndCase {
        StopCombatBeforeTakeoff,
        YieldBeforeTakeoff,
        CalmBeforeTakeoff,
        TacticalFlightHighAggr,
        StopCombatWhileAirborne,
    }

    for (idx, case) in [
        EndCase::StopCombatBeforeTakeoff,
        EndCase::YieldBeforeTakeoff,
        EndCase::CalmBeforeTakeoff,
        EndCase::TacticalFlightHighAggr,
        EndCase::StopCombatWhileAirborne,
    ]
    .into_iter()
    .enumerate()
    {
        let off = 0x7600 + (idx as u32 * 0x40);
        let aggr = if case == EndCase::TacticalFlightHighAggr { 95 } else { 5 };
        let (plugins, lo, cell, atk, _, base_atk, _, _, _) =
            make_c2_plugin("H3RouteEnd.esm", off, aggr, false, 0);
        let mut sc = ScriptState::over_plugins(plugins);
        let g = &mut sc.rt.as_mut().unwrap().game;
        g.set_loaded([cell].into_iter().collect());
        for (id, p) in [(atk, start), (FormId::PLAYER_REF, lower_goal)] {
            let live = g.world.get(id).unwrap();
            live.cell = Some(cell);
            live.pos = p;
        }
        g.evaluate_package(atk);
        if case == EndCase::YieldBeforeTakeoff {
            assert!(g.attacked_by(atk, FormId::PLAYER_REF));
            detect_pair(g, atk, FormId::PLAYER_REF, lower_goal);
        } else {
            assert!(g.start_combat(atk, FormId::PLAYER_REF));
        }

        let mut phys = make_balcony_scene(180.0);
        let space = Space::Interior(cell.0);
        let gr = make_grid(
            cell.0,
            &[start, [0.0, 0.0, 180.0], [130.0, 0.0, 0.0], lower_goal],
            &[(0, 1), (2, 3)],
        );
        let mut ai = OblivionAiSystemState {
            player_cell_id: cell.0,
            player_space: Some(space),
            player_pos: lower_goal,
            faction_reactions: winning_faction_reactions(&lo),
            ..Default::default()
        };
        ai.pathgrids.insert(cell.0, gr);
        let mut npc = OblivionNpcAiState {
            form_id: atk,
            cell_id: cell.0,
            space: Some(space),
            pos: start,
            move_speed: 110.0,
            ..Default::default()
        };
        sync_loaded_actor_profile(g, &mut npc, base_atk, false);
        attach_package_flags(g, &mut npc);
        if case == EndCase::YieldBeforeTakeoff || case == EndCase::CalmBeforeTakeoff {
            npc.provoked = true;
        }
        assert!(npc.allow_falls);
        ai.npcs.insert(atk, npc);

        let mut cache = crate::navmesh::OblivionRuntimeNavCache::default();
        let mut triggered = false;
        let mut dropped_after_trigger = false;
        for _ in 0..180 {
            g.world.get(atk).unwrap().pos = ai.npcs[&atk].pos;
            sync_actor_packages(g, &mut ai);
            if !triggered {
                let n = &ai.npcs[&atk];
                let ready = if case == EndCase::StopCombatWhileAirborne {
                    is_airborne_drop(n)
                } else {
                    n.combat_route_active && !n.planned_drops.is_empty() && !is_airborne_drop(n)
                };
                if ready {
                    match case {
                        EndCase::StopCombatBeforeTakeoff | EndCase::StopCombatWhileAirborne => {
                            g.stop_combat(atk);
                        }
                        EndCase::YieldBeforeTakeoff => {
                            assert!(g.player_yields() >= 1, "player_yields must accept assault yield");
                        }
                        EndCase::CalmBeforeTakeoff => {
                            g.stop_combat(atk);
                            g.awareness.calm_to_player.insert(atk);
                        }
                        EndCase::TacticalFlightHighAggr => {
                            g.awareness.tactics.flights.insert(
                                atk,
                                fnv_game::combat_group::Flight {
                                    from: FormId::PLAYER_REF,
                                    from_at: lower_goal,
                                    since: g.time,
                                    spot: None,
                                    arrived: None,
                                    cornered: None,
                                    forced: false,
                                },
                            );
                        }
                    }
                    triggered = true;
                    sync_actor_packages(g, &mut ai);
                    if case != EndCase::StopCombatWhileAirborne {
                        let n_after = &ai.npcs[&atk];
                        assert!(
                            !n_after.combat_target_player
                                && !n_after.combat_route_active
                                && n_after.planned_drops.is_empty()
                                && n_after.path_waypoints.is_empty(),
                            "case={case:?}: grounded combat chase route & planned drop must be retired immediately"
                        );
                    }
                }
            }
            step_scripted_ai_with_world_nav(
                &mut ai,
                1.0 / 30.0,
                |_| (false, false),
                crate::nav::OblivionNavMode::Hybrid,
                space,
                None,
                Some(&mut phys),
                Some(&mut cache),
                |_| &[],
                |_| &[],
                |_| &[],
            );
            if triggered && case != EndCase::StopCombatWhileAirborne {
                dropped_after_trigger |= ai.npcs[&atk].active_drop.is_some();
                if case == EndCase::TacticalFlightHighAggr {
                    assert_eq!(
                        ai.npcs[&atk].current_disposition,
                        OblivionCombatDisposition::Flee
                    );
                    assert!(!ai.npcs[&atk].combat_target_player);
                }
            }
            if triggered
                && case == EndCase::StopCombatWhileAirborne
                && ai.npcs[&atk].active_drop.is_none()
                && ai.npcs[&atk].pos[2].abs() < 4.0
                && !ai.npcs[&atk].combat_route_active
            {
                break;
            }
        }
        assert!(triggered, "case={case:?}: transition condition must trigger");
        let end_pos = ai.npcs[&atk].pos;
        if case == EndCase::StopCombatWhileAirborne {
            assert!(
                end_pos[2].abs() < 4.0
                    && ai.npcs[&atk].active_drop.is_none()
                    && !ai.npcs[&atk].combat_route_active,
                "airborne drop must still land cleanly on StopCombat: {end_pos:?}"
            );
        } else {
            assert!(
                !dropped_after_trigger && (end_pos[2] - 180.0).abs() < 2.0,
                "case={case:?}: actor must NOT jump off balcony after combat ends/fleeing: {end_pos:?}"
            );
        }
    }

    // (d) Legitimate independent ALLOW_FALLS Travel package is NEVER cancelled by sync_actor_packages.
    {
        let (plugins, lo, cell, atk, _, base_atk, _, _, _) =
            make_c2_plugin("H3IndepPkg.esm", 0x7A00, 5, false, 0);
        let mut sc = ScriptState::over_plugins(plugins);
        let g = &mut sc.rt.as_mut().unwrap().game;
        g.set_loaded([cell].into_iter().collect());
        g.world.get(atk).unwrap().cell = Some(cell);
        g.world.get(atk).unwrap().pos = start;
        g.world.get(FormId::PLAYER_REF).unwrap().cell = Some(cell);
        g.world.get(FormId::PLAYER_REF).unwrap().pos = [900.0, 900.0, 0.0];
        g.evaluate_package(atk);

        let mut phys = make_balcony_scene(180.0);
        let space = Space::Interior(cell.0);
        let gr = make_grid(
            cell.0,
            &[start, [0.0, 0.0, 180.0], [130.0, 0.0, 0.0], lower_goal],
            &[(0, 1), (2, 3)],
        );
        let mut ai = OblivionAiSystemState {
            player_cell_id: cell.0,
            player_space: Some(space),
            player_pos: [900.0, 900.0, 0.0],
            faction_reactions: winning_faction_reactions(&lo),
            ..Default::default()
        };
        ai.pathgrids.insert(cell.0, gr);
        let mut npc = OblivionNpcAiState {
            form_id: atk,
            cell_id: cell.0,
            space: Some(space),
            pos: start,
            move_speed: 110.0,
            package_target_cell: Some(cell.0),
            target_in_current_world: true,
            package_target_pos: Some(lower_goal),
            ..Default::default()
        };
        sync_loaded_actor_profile(g, &mut npc, base_atk, false);
        attach_package_flags(g, &mut npc);
        ai.npcs.insert(atk, npc);

        let mut cache = crate::navmesh::OblivionRuntimeNavCache::default();
        let mut dropped = false;
        for _ in 0..180 {
            g.world.get(atk).unwrap().pos = ai.npcs[&atk].pos;
            sync_actor_packages(g, &mut ai);
            step_scripted_ai_with_world_nav(
                &mut ai,
                1.0 / 30.0,
                |_| (false, false),
                crate::nav::OblivionNavMode::Hybrid,
                space,
                None,
                Some(&mut phys),
                Some(&mut cache),
                |_| &[],
                |_| &[],
                |_| &[],
            );
            assert!(!ai.npcs[&atk].combat_route_active);
            dropped |= ai.npcs[&atk].active_drop.is_some();
            if ai.npcs[&atk].active_drop.is_none()
                && Vec3::from(ai.npcs[&atk].pos).distance(lower_goal.into()) <= 48.0
            {
                break;
            }
        }
        let end_pos = ai.npcs[&atk].pos;
        assert!(
            dropped && end_pos[2].abs() < 4.0 && Vec3::from(end_pos).distance(lower_goal.into()) <= 48.0,
            "independent ALLOW_FALLS Travel package must complete cleanly across multi-tick sync+step: {end_pos:?}"
        );
    }

    // (f) Mixed SetEnemy/SetAlly + numeric faction_modifiers precedence + formerly-absent round-trip.
    {
        let (plugins, lo, cell, _, _, _, _, fac_a, fac_b) =
            make_c2_plugin("H3FactionMix.esm", 0x7B00, 5, false, 0);
        let mut sc = ScriptState::over_plugins(plugins);
        let g = &mut sc.rt.as_mut().unwrap().game;
        g.set_loaded([cell].into_iter().collect());
        let mut ai = OblivionAiSystemState {
            player_cell_id: cell.0,
            faction_reactions: winning_faction_reactions(&lo),
            ..Default::default()
        };
        // Pair (fac_b, fac_a) is ABSENT in static ESM (only fac_a -> fac_b was authored).
        assert_eq!(ai.faction_reactions.get(&(fac_b, fac_a)), None);

        // SetEnemy (1 => -100) on formerly-absent pair.
        g.forms.faction_reactions.entry(fac_b).or_default().insert(fac_a, 1);
        sync_actor_packages(g, &mut ai);
        assert_eq!(ai.faction_reactions.get(&(fac_b, fac_a)), Some(&-100));

        // Explicit numeric modifier (+25) takes precedence over SetEnemy (-100).
        g.forms.faction_modifiers.entry(fac_b).or_default().insert(fac_a, 25);
        sync_actor_packages(g, &mut ai);
        assert_eq!(ai.faction_reactions.get(&(fac_b, fac_a)), Some(&25));

        // Clearing numeric modifier falls back to SetEnemy (-100).
        g.forms.faction_modifiers.clear();
        sync_actor_packages(g, &mut ai);
        assert_eq!(ai.faction_reactions.get(&(fac_b, fac_a)), Some(&-100));

        // Switching to SetAlly (2 => +100).
        g.forms.faction_reactions.entry(fac_b).or_default().insert(fac_a, 2);
        sync_actor_packages(g, &mut ai);
        assert_eq!(ai.faction_reactions.get(&(fac_b, fac_a)), Some(&100));

        // Clearing all runtime overrides removes the formerly-absent pair & baseline completely.
        g.forms.faction_reactions.clear();
        sync_actor_packages(g, &mut ai);
        assert_eq!(ai.faction_reactions.get(&(fac_b, fac_a)), None);
        assert!(ai.faction_reaction_baselines.is_empty());
    }

    // (g) Both sides of the 56u (MIN_DROP_HEIGHT) vertical melee arrival threshold.
    {
        let cell: u32 = 0x7C00;
        let space = Space::Interior(cell);
        let atk = FormId(0x7C01);
        let tgt = FormId(0x7C02);

        // Side 1: dz = 55.0 < 56.0 within horizontal stop = 80.0 -> arrives without dropping or moving.
        let mut ai_under = OblivionAiSystemState {
            player_cell_id: cell,
            player_space: Some(space),
            player_pos: [900.0, 900.0, 0.0],
            ..Default::default()
        };
        ai_under.npcs.insert(
            atk,
            OblivionNpcAiState {
                form_id: atk,
                cell_id: cell,
                space: Some(space),
                pos: [0.0, 0.0, 55.0],
                move_speed: 100.0,
                allow_falls: true,
                ..Default::default()
            },
        );
        ai_under.npcs.insert(
            tgt,
            OblivionNpcAiState {
                form_id: tgt,
                cell_id: cell,
                space: Some(space),
                pos: [50.0, 0.0, 0.0],
                ..Default::default()
            },
        );
        ai_under.melee_pursuit.insert(atk, (tgt, 80.0));
        step_oblivion_ai_state(&mut ai_under, 0.1);
        assert_eq!(
            ai_under.npcs[&atk].pos,
            [0.0, 0.0, 55.0],
            "dz = 55u < 56u within horizontal stop must arrive cleanly"
        );
        assert!(ai_under.npcs[&atk].path_waypoints.is_empty());

        // Side 2: dz = 56.0 == MIN_DROP_HEIGHT on a traversable ramp -> continues closing down ramp!
        let mut ai_at = OblivionAiSystemState {
            player_cell_id: cell,
            player_space: Some(space),
            player_pos: [900.0, 900.0, 0.0],
            ..Default::default()
        };
        let ramp_grid = make_grid(
            cell,
            &[[0.0, 0.0, 56.0], [30.0, 0.0, 28.0], [60.0, 0.0, 0.0]],
            &[(0, 1), (1, 2)],
        );
        ai_at.pathgrids.insert(cell, ramp_grid);
        ai_at.npcs.insert(
            atk,
            OblivionNpcAiState {
                form_id: atk,
                cell_id: cell,
                space: Some(space),
                pos: [0.0, 0.0, 56.0],
                move_speed: 100.0,
                allow_falls: true,
                ..Default::default()
            },
        );
        ai_at.npcs.insert(
            tgt,
            OblivionNpcAiState {
                form_id: tgt,
                cell_id: cell,
                space: Some(space),
                pos: [60.0, 0.0, 0.0],
                ..Default::default()
            },
        );
        ai_at.melee_pursuit.insert(atk, (tgt, 80.0));
        for _ in 0..30 {
            step_oblivion_ai_state(&mut ai_at, 1.0 / 30.0);
        }
        assert!(
            ai_at.npcs[&atk].pos[0] > 0.0 && ai_at.npcs[&atk].pos[2] < 56.0,
            "dz = 56u == MIN_DROP_HEIGHT on a walkable stair/ramp must step down below 56u instead of parking at 56u: {:?}",
            ai_at.npcs[&atk].pos
        );

        // Side 3: dz = 64.0 > 56.0 on a balcony -> descends via verified drop to target's floor!
        let mut phys64 = make_balcony_scene(64.0);
        let gr64 = make_grid(
            cell,
            &[[0.0, 0.0, 64.0], [110.0, 0.0, 0.0], [60.0, 0.0, 0.0]],
            &[(1, 2)],
        );
        let mut ai64 = OblivionAiSystemState {
            player_cell_id: cell,
            player_space: Some(space),
            player_pos: [900.0, 900.0, 0.0],
            ..Default::default()
        };
        ai64.pathgrids.insert(cell, gr64);
        ai64.npcs.insert(
            atk,
            OblivionNpcAiState {
                form_id: atk,
                cell_id: cell,
                space: Some(space),
                pos: [0.0, 0.0, 64.0],
                move_speed: 100.0,
                allow_falls: true,
                ..Default::default()
            },
        );
        ai64.npcs.insert(
            tgt,
            OblivionNpcAiState {
                form_id: tgt,
                cell_id: cell,
                space: Some(space),
                pos: [60.0, 0.0, 0.0],
                ..Default::default()
            },
        );
        ai64.melee_pursuit.insert(atk, (tgt, 80.0));
        let mut cache64 = crate::navmesh::OblivionRuntimeNavCache::default();
        let mut dropped64 = false;
        for _ in 0..150 {
            step_scripted_ai_with_world_nav(
                &mut ai64,
                1.0 / 30.0,
                |id| (id == tgt, false),
                crate::nav::OblivionNavMode::Hybrid,
                space,
                None,
                Some(&mut phys64),
                Some(&mut cache64),
                |_| &[],
                |_| &[],
                |_| &[],
            );
            dropped64 |= ai64.npcs[&atk].active_drop.is_some();
            if ai64.npcs[&atk].active_drop.is_none() && ai64.npcs[&atk].pos[2].abs() < 4.0 {
                break;
            }
        }
        assert!(
            dropped64 && ai64.npcs[&atk].pos[2].abs() < 4.0,
            "dz = 64u > 56u balcony within horizontal stop must drop onto target floor: {:?}",
            ai64.npcs[&atk].pos
        );
    }
}

/// Cycle-3 High 1: A peaceful bow-carrying traveler (`loaded_bows` present on every
/// sync/step tick for BOTH clear and blocked LOS) with an independent `Travel` (`ALLOW_FALLS`)
/// package must complete its scheduled balcony descent cleanly without repeated route resets.
#[test]
fn t135_c3_peaceful_bow_carrier_preserves_independent_travel_drop() {
    nvf_assets::data::set_oblivion_game(true);
    let start = [-40.0f32, 0.0, 180.0];
    let lower_goal = [220.0f32, 0.0, 0.0];

    for (idx, bow_los_clear) in [false, true].into_iter().enumerate() {
        let off = 0x7D00 + (idx as u32 * 0x40);
        let (plugins, lo, cell, atk, _, base_atk, _, _, _) =
            make_c2_plugin("C3PeacefulArcher.esm", off, 5, false, 0);
        let mut sc = ScriptState::over_plugins(plugins);
        let g = &mut sc.rt.as_mut().unwrap().game;
        g.set_loaded([cell].into_iter().collect());
        // Player in same space well within 2400u (matching sync_archers population condition).
        let player_pos = [600.0f32, 0.0, 0.0];
        for (id, p) in [(atk, start), (FormId::PLAYER_REF, player_pos)] {
            let live = g.world.get(id).unwrap();
            live.cell = Some(cell);
            live.pos = p;
        }
        g.evaluate_package(atk);

        let mut phys = make_balcony_scene(180.0);
        let space = Space::Interior(cell.0);
        let gr = make_grid(
            cell.0,
            &[start, [0.0, 0.0, 180.0], [130.0, 0.0, 0.0], lower_goal],
            &[(0, 1), (2, 3)],
        );
        let mut ai = OblivionAiSystemState {
            player_cell_id: cell.0,
            player_space: Some(space),
            player_pos,
            faction_reactions: winning_faction_reactions(&lo),
            ..Default::default()
        };
        ai.pathgrids.insert(cell.0, gr);
        let mut npc = OblivionNpcAiState {
            form_id: atk,
            cell_id: cell.0,
            space: Some(space),
            pos: start,
            move_speed: 110.0,
            package_target_cell: Some(cell.0),
            target_in_current_world: true,
            package_target_pos: Some(lower_goal),
            ..Default::default()
        };
        sync_loaded_actor_profile(g, &mut npc, base_atk, false);
        attach_package_flags(g, &mut npc);
        assert!(npc.allow_falls);
        ai.npcs.insert(atk, npc);

        let mut cache = crate::navmesh::OblivionRuntimeNavCache::default();
        let mut dropped = false;
        for _ in 0..180 {
            g.world.get(atk).unwrap().pos = ai.npcs[&atk].pos;
            sync_actor_packages(g, &mut ai);
            // Simulate host sync_archers populating loaded_bows after sync_actor_packages
            // for every bow+ammo carrier within 2400u regardless of combat state.
            ai.loaded_bows.insert(atk, bow_los_clear);
            step_scripted_ai_with_world_nav(
                &mut ai,
                1.0 / 30.0,
                |_| (false, false),
                crate::nav::OblivionNavMode::Hybrid,
                space,
                None,
                Some(&mut phys),
                Some(&mut cache),
                |_| &[],
                |_| &[],
                |_| &[],
            );
            assert!(!ai.npcs[&atk].combat_route_active);
            dropped |= ai.npcs[&atk].active_drop.is_some();
            if ai.npcs[&atk].active_drop.is_none()
                && Vec3::from(ai.npcs[&atk].pos).distance(lower_goal.into()) <= 48.0
            {
                break;
            }
        }
        let end_pos = ai.npcs[&atk].pos;
        assert!(
            dropped
                && end_pos[2].abs() < 4.0
                && Vec3::from(end_pos).distance(lower_goal.into()) <= 48.0,
            "peaceful bow carrier (bow_los_clear={bow_los_clear}) must complete independent Travel drop: {end_pos:?}"
        );
    }
}

/// Cycle-3 High 2: An `aggression = 95, confidence = 100` actor under active per-tick
/// `calm_to_player` must NOT reacquire, chase, wind up, or strike the player (at both `96u`
/// strike range and pursuit range) while keeping non-player combat and independent package
/// movement intact — and MUST lawfully reacquire the player once `calm_to_player` ends.
#[test]
fn t135_c3_high_aggression_active_calm_suppression_and_reacquisition() {
    nvf_assets::data::set_oblivion_game(true);

    // 1. Strike range (96u): aggression = 95, confidence = 100, clear LOS.
    //    Active calm_to_player suppresses windup/strike/chase across repeated sync+step ticks;
    //    removing calm_to_player immediately restores lawful reacquisition and melee strike!
    {
        let (plugins, lo, cell, atk, _, base_atk, _, _, _) =
            make_c2_plugin("C3CalmStrike.esm", 0x7E00, 95, false, 0);
        let mut sc = ScriptState::over_plugins(plugins);
        let g = &mut sc.rt.as_mut().unwrap().game;
        let npc_pos = [96.0f32, 0.0, 0.0];
        let player_pos = [0.0f32, 0.0, 0.0];
        g.set_loaded([cell].into_iter().collect());
        for (id, p) in [(atk, npc_pos), (FormId::PLAYER_REF, player_pos)] {
            let live = g.world.get(id).unwrap();
            live.cell = Some(cell);
            live.pos = p;
        }
        g.awareness.calm_to_player.insert(atk);

        let mut phys = make_phys();
        assert!(phys
            .world
            .add_static_box(1, [48.0, 0.0, -8.0], [200.0, 200.0, 8.0]));
        phys.world.update_queries();

        let space = Space::Interior(cell.0);
        let mut ai = OblivionAiSystemState {
            player_cell_id: cell.0,
            player_space: Some(space),
            player_pos,
            faction_reactions: winning_faction_reactions(&lo),
            ..Default::default()
        };
        let mut npc = OblivionNpcAiState {
            form_id: atk,
            cell_id: cell.0,
            space: Some(space),
            pos: npc_pos,
            move_speed: 100.0,
            ..Default::default()
        };
        sync_loaded_actor_profile(g, &mut npc, base_atk, false);
        assert_eq!(npc.aggression, 95);
        assert_eq!(npc.confidence, 100);
        ai.npcs.insert(atk, npc);

        for _ in 0..45 {
            g.world.get(atk).unwrap().pos = ai.npcs[&atk].pos;
            sync_actor_packages(g, &mut ai);
            assert!(ai.calm_to_player_active.contains(&atk));
            step_scripted_ai_with_world_nav(
                &mut ai,
                1.0 / 30.0,
                |_| (false, false),
                crate::nav::OblivionNavMode::Hybrid,
                space,
                None,
                Some(&mut phys),
                None,
                |_| &[],
                |_| &[],
                |_| &[],
            );
            assert_eq!(
                ai.npcs[&atk].current_disposition,
                OblivionCombatDisposition::Neutral
            );
            assert!(!ai.npcs[&atk].combat_target_player);
            assert!(!ai.npcs[&atk].attack_windup_active);
            assert!(ai.pending_melee_windups.is_empty());
            assert!(ai.pending_melee_attacks.is_empty());
        }

        // End active calm_to_player -> aggression 95 actor lawfully reacquires and strikes!
        g.awareness.calm_to_player.remove(&atk);
        let mut strikes = 0usize;
        for _ in 0..45 {
            g.world.get(atk).unwrap().pos = ai.npcs[&atk].pos;
            sync_actor_packages(g, &mut ai);
            assert!(!ai.calm_to_player_active.contains(&atk));
            step_scripted_ai_with_world_nav(
                &mut ai,
                1.0 / 30.0,
                |_| (false, false),
                crate::nav::OblivionNavMode::Hybrid,
                space,
                None,
                Some(&mut phys),
                None,
                |_| &[],
                |_| &[],
                |_| &[],
            );
            strikes += ai.pending_melee_attacks.len();
        }
        assert!(
            ai.npcs[&atk].combat_target_player && strikes > 0,
            "high-aggression actor must lawfully reacquire and strike once calm_to_player ends (strikes={strikes})"
        );
    }

    // 2. Pursuit range on elevated balcony: active calm_to_player suppresses player chase/drop
    //    AND preserves independent package travel; removing calm_to_player lets actor chase/drop.
    {
        let start = [-40.0f32, -40.0, 180.0];
        let player_pos = [220.0f32, 0.0, 0.0];
        let pkg_goal = [-40.0f32, 60.0, 180.0];
        let (plugins, lo, cell, atk, _, base_atk, _, _, _) =
            make_c2_plugin("C3CalmPursuit.esm", 0x7E80, 95, false, 0);
        let mut sc = ScriptState::over_plugins(plugins);
        let g = &mut sc.rt.as_mut().unwrap().game;
        g.set_loaded([cell].into_iter().collect());
        for (id, p) in [(atk, start), (FormId::PLAYER_REF, player_pos)] {
            let live = g.world.get(id).unwrap();
            live.cell = Some(cell);
            live.pos = p;
        }
        g.evaluate_package(atk);
        g.awareness.calm_to_player.insert(atk);

        let mut phys = make_balcony_scene(180.0);
        let space = Space::Interior(cell.0);
        let gr = make_grid(
            cell.0,
            &[pkg_goal, start, [0.0, 0.0, 180.0], [130.0, 0.0, 0.0], player_pos],
            &[(0, 1), (1, 2), (3, 4)],
        );
        let mut ai = OblivionAiSystemState {
            player_cell_id: cell.0,
            player_space: Some(space),
            player_pos,
            faction_reactions: winning_faction_reactions(&lo),
            ..Default::default()
        };
        ai.pathgrids.insert(cell.0, gr);
        let mut npc = OblivionNpcAiState {
            form_id: atk,
            cell_id: cell.0,
            space: Some(space),
            pos: start,
            move_speed: 100.0,
            package_target_cell: Some(cell.0),
            target_in_current_world: true,
            package_target_pos: Some(pkg_goal),
            ..Default::default()
        };
        sync_loaded_actor_profile(g, &mut npc, base_atk, false);
        attach_package_flags(g, &mut npc);
        ai.npcs.insert(atk, npc);

        let mut cache = crate::navmesh::OblivionRuntimeNavCache::default();
        for _ in 0..45 {
            g.world.get(atk).unwrap().pos = ai.npcs[&atk].pos;
            sync_actor_packages(g, &mut ai);
            step_scripted_ai_with_world_nav(
                &mut ai,
                1.0 / 30.0,
                |_| (false, false),
                crate::nav::OblivionNavMode::Hybrid,
                space,
                None,
                Some(&mut phys),
                Some(&mut cache),
                |_| &[],
                |_| &[],
                |_| &[],
            );
            assert!(!ai.npcs[&atk].combat_target_player);
            assert!(ai.npcs[&atk].active_drop.is_none());
        }
        // Independent package moved actor north along balcony (+y from -40 toward +60) without chasing player.
        let calm_pos = ai.npcs[&atk].pos;
        assert!(
            calm_pos[1] > start[1] + 20.0 && (calm_pos[2] - 180.0).abs() < 2.0,
            "active calm_to_player must keep independent package travel moving while suppressing player chase: {calm_pos:?}"
        );

        // End calm_to_player -> actor lawfully reacquires player and descends off balcony!
        g.awareness.calm_to_player.remove(&atk);
        let mut dropped = false;
        for _ in 0..180 {
            g.world.get(atk).unwrap().pos = ai.npcs[&atk].pos;
            sync_actor_packages(g, &mut ai);
            step_scripted_ai_with_world_nav(
                &mut ai,
                1.0 / 30.0,
                |_| (false, false),
                crate::nav::OblivionNavMode::Hybrid,
                space,
                None,
                Some(&mut phys),
                Some(&mut cache),
                |_| &[],
                |_| &[],
                |_| &[],
            );
            dropped |= ai.npcs[&atk].active_drop.is_some();
            if ai.npcs[&atk].active_drop.is_none() && ai.npcs[&atk].pos[2].abs() < 4.0 {
                break;
            }
        }
        assert!(
            dropped && ai.npcs[&atk].pos[2].abs() < 4.0,
            "once calm_to_player ends, high-aggression actor must lawfully reacquire and descend: {:?}",
            ai.npcs[&atk].pos
        );
    }

    // 3. Active calm_to_player does NOT suppress non-player NPC-vs-NPC combat pursuit/descent!
    {
        let start = [-40.0f32, 0.0, 180.0];
        let npc_tgt_pos = [220.0f32, 0.0, 0.0];
        let (plugins, lo, cell, atk, tgt, base_atk, base_tgt, _, _) =
            make_c2_plugin("C3CalmNpcFight.esm", 0x7F00, 95, false, -90);
        let mut sc = ScriptState::over_plugins(plugins);
        let g = &mut sc.rt.as_mut().unwrap().game;
        g.set_loaded([cell].into_iter().collect());
        for (id, p) in [
            (atk, start),
            (tgt, npc_tgt_pos),
            (FormId::PLAYER_REF, [100.0, 0.0, 0.0]),
        ] {
            let live = g.world.get(id).unwrap();
            live.cell = Some(cell);
            live.pos = p;
        }
        g.evaluate_package(atk);
        assert!(g.start_combat(atk, tgt));
        g.awareness.engage.insert(atk, (80.0, 100.0));
        g.awareness.calm_to_player.insert(atk);

        let mut phys = make_balcony_scene(180.0);
        let space = Space::Interior(cell.0);
        let gr = make_grid(
            cell.0,
            &[start, [0.0, 0.0, 180.0], [130.0, 0.0, 0.0], npc_tgt_pos],
            &[(0, 1), (2, 3)],
        );
        let mut ai = OblivionAiSystemState {
            player_cell_id: cell.0,
            player_space: Some(space),
            player_pos: [100.0, 0.0, 0.0],
            faction_reactions: winning_faction_reactions(&lo),
            ..Default::default()
        };
        ai.pathgrids.insert(cell.0, gr);
        for (id, base, p) in [(atk, base_atk, start), (tgt, base_tgt, npc_tgt_pos)] {
            let mut npc = OblivionNpcAiState {
                form_id: id,
                cell_id: cell.0,
                space: Some(space),
                pos: p,
                move_speed: 110.0,
                ..Default::default()
            };
            sync_loaded_actor_profile(g, &mut npc, base, false);
            attach_package_flags(g, &mut npc);
            ai.npcs.insert(id, npc);
        }

        let mut cache = crate::navmesh::OblivionRuntimeNavCache::default();
        let mut dropped = false;
        for _ in 0..180 {
            g.world.get(atk).unwrap().pos = ai.npcs[&atk].pos;
            sync_actor_packages(g, &mut ai);
            assert!(ai.calm_to_player_active.contains(&atk));
            assert_eq!(ai.melee_pursuit.get(&atk), Some(&(tgt, 80.0)));
            step_scripted_ai_with_world_nav(
                &mut ai,
                1.0 / 30.0,
                |id| (id == tgt, false),
                crate::nav::OblivionNavMode::Hybrid,
                space,
                None,
                Some(&mut phys),
                Some(&mut cache),
                |_| &[],
                |_| &[],
                |_| &[],
            );
            assert!(!ai.npcs[&atk].combat_target_player);
            dropped |= ai.npcs[&atk].active_drop.is_some();
            if ai.npcs[&atk].active_drop.is_none()
                && ai.npcs[&atk].pos[2].abs() < 4.0
                && Vec3::from(ai.npcs[&atk].pos).distance(npc_tgt_pos.into()) <= 85.0
            {
                break;
            }
        }
        assert!(
            dropped
                && ai.npcs[&atk].pos[2].abs() < 4.0
                && Vec3::from(ai.npcs[&atk].pos).distance(npc_tgt_pos.into()) <= 85.0,
            "active calm_to_player must leave non-player NPC-vs-NPC combat descent intact: {:?}",
            ai.npcs[&atk].pos
        );
    }

    // 4. Historical forgiveness timestamp in `provocations.forgiven` must NOT act as permanent
    //    immunity once combat/calm is over!
    {
        let (plugins, lo, cell, atk, _, base_atk, _, _, _) =
            make_c2_plugin("C3ForgivenNotSticky.esm", 0x7F80, 95, false, 0);
        let mut sc = ScriptState::over_plugins(plugins);
        let g = &mut sc.rt.as_mut().unwrap().game;
        let npc_pos = [96.0f32, 0.0, 0.0];
        let player_pos = [0.0f32, 0.0, 0.0];
        g.set_loaded([cell].into_iter().collect());
        for (id, p) in [(atk, npc_pos), (FormId::PLAYER_REF, player_pos)] {
            let live = g.world.get(id).unwrap();
            live.cell = Some(cell);
            live.pos = p;
        }
        // Historical forgiveness timestamp from an earlier yield; calm_to_player is NOT active.
        g.provocations.forgiven.insert(atk, 1.0);

        let mut phys = make_phys();
        assert!(phys
            .world
            .add_static_box(1, [48.0, 0.0, -8.0], [200.0, 200.0, 8.0]));
        phys.world.update_queries();

        let space = Space::Interior(cell.0);
        let mut ai = OblivionAiSystemState {
            player_cell_id: cell.0,
            player_space: Some(space),
            player_pos,
            faction_reactions: winning_faction_reactions(&lo),
            ..Default::default()
        };
        let mut npc = OblivionNpcAiState {
            form_id: atk,
            cell_id: cell.0,
            space: Some(space),
            pos: npc_pos,
            move_speed: 100.0,
            ..Default::default()
        };
        sync_loaded_actor_profile(g, &mut npc, base_atk, false);
        ai.npcs.insert(atk, npc);

        let mut strikes = 0usize;
        for _ in 0..45 {
            g.world.get(atk).unwrap().pos = ai.npcs[&atk].pos;
            sync_actor_packages(g, &mut ai);
            assert!(!ai.calm_to_player_active.contains(&atk));
            step_scripted_ai_with_world_nav(
                &mut ai,
                1.0 / 30.0,
                |_| (false, false),
                crate::nav::OblivionNavMode::Hybrid,
                space,
                None,
                Some(&mut phys),
                None,
                |_| &[],
                |_| &[],
                |_| &[],
            );
            strikes += ai.pending_melee_attacks.len();
        }
        assert!(
            ai.npcs[&atk].combat_target_player && strikes > 0,
            "historical provocations.forgiven timestamp must NOT permanently suppress lawful hostility (strikes={strikes})"
        );
    }
}
