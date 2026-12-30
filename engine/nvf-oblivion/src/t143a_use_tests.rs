use super::*;
#[test]
fn t143a_installed_use_at() {
    let Ok(root) = std::env::var("NVF_OBLIVION_DATA") else {
        return;
    };
    let plugins = [Plugin::open(&crate::test_fixtures::data_dir(&root).join("Oblivion.esm")).unwrap()];
    let mut script = ScriptState::over_plugins(&plugins);
    let g = &mut script.rt.as_mut().unwrap().game;
    g.cfg.package_interval = Some(1.0);
    g.cfg.answer_ok_boxes = true;

    let tg04 = FormId(0x0003_5DE0); // TG04Mistake
    let alessia = FormId(0x0003_5334); // AlessiaCaroRef
    let pkg_deposit = FormId(0x0000_A0F0); // TG04AlessiaFindJewelryBox (hour=23, dur=0)

    let ring = g.data.edids["tg04ahdarjisring"];
    let jewelry_box = g.data.edids["tgalessiacarojewelrybox"];

    // Activate TG04Mistake at stage 50 (< 60) with ring held by AlessiaCaroRef.
    g.start_quest(tg04);
    assert!(g.set_stage(tg04, 50));
    let box_cnt = g.world.item_count(jewelry_box, ring).unwrap_or(0);
    if box_cnt > 0 {
        g.world.remove_item(jewelry_box, ring, box_cnt).unwrap();
    }
    if g.world.item_count(alessia, ring).unwrap_or(0) == 0 {
        g.world.add_item(alessia, ring, 1).unwrap();
    }
    assert_eq!(g.world.item_count(alessia, ring).unwrap(), 1);
    assert_eq!(g.world.item_count(jewelry_box, ring).unwrap(), 0);

    let set_hour = |g: &mut Game<'static>, hour: f32, days: f32| {
        let h = g.world.forms.by_edid("gamehour").unwrap();
        let d = g.world.forms.by_edid("gamedayspassed").unwrap();
        g.world.set_global(h, hour).unwrap();
        g.world.set_global(d, days).unwrap();
    };

    // Negative control 1: before 23:00 (22:50), duration==0 package must NOT select.
    set_hour(g, 22.83, 1.0);
    assert_eq!(
        g.check_package(alessia, pkg_deposit),
        PackageCheck::OutOfSchedule
    );
    assert_ne!(g.evaluate_package(alessia), Some(pkg_deposit));

    // Positive control: during 23:00..23:59 (23:12), TG04AlessiaFindJewelryBox selects
    // through Game::check_package, Game::evaluate_package, select_actor_oblivion_package,
    // AND RadiantPackageEntry::is_eligible!
    set_hour(g, 23.2, 1.0);
    assert_eq!(g.check_package(alessia, pkg_deposit), PackageCheck::Valid);
    assert_eq!(
        select_actor_oblivion_package(g, alessia).map(|(p, _)| p),
        Some(pkg_deposit)
    );

    assert_eq!(g.evaluate_package(alessia), Some(pkg_deposit));
    let def = g.package_def(&pkg_deposit).unwrap();
    let target = g.package_interaction_target_in(&g.world, alessia, def);
    assert_eq!(target, Some(jewelry_box));
    use crate::ai::*;
    let marker = match def.location.unwrap().kind {
        fnv_game::package::LocationKind::NearReference(Some(r)) => r,
        _ => panic!(),
    };
    let at = g.world.placed.get(marker).unwrap().pos;
    let dest = g.world.placed.get(jewelry_box).unwrap();
    let cell = dest.cell.unwrap();
    let end = dest.pos;
    let mut state = OblivionAiSystemState::default();
    let mut npc = OblivionNpcAiState {
        form_id: alessia,
        cell_id: cell.0,
        pos: at,
        move_speed: 140.,
        ..Default::default()
    };
    apply_authoritative_game_sync(
        &mut npc,
        Some(pkg_deposit),
        map_package_type(def.ty),
        target,
        Some(cell.0),
        Some(end),
        None,
    );
    npc.package_approach_pos = Some(at);
    state.npcs.insert(alessia, npc);
    let mut phys = nvf_play::phys::PhysState::default();
    phys.world =
        nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(Default::default()));
    phys.reset(nvf_play::phys::cells::Space::Interior(cell.0));
    assert!(phys
        .world
        .add_static_box(1, [at[0], at[1], at[2] - 10.], [300., 300., 10.]));
    phys.world.update_queries();
    g.set_loaded([cell].into_iter().collect());
    g.set_actor_place(alessia, Some(cell), at, 0.).unwrap();
    set_hour(g, 0.08, 2.);
    assert_eq!(g.update_package(alessia), Some(pkg_deposit));
    for _ in 0..30 {
        step_scripted_ai_with_nav(
            &mut state,
            0.1,
            |_| (false, false),
            crate::nav::OblivionNavMode::Hybrid,
            fnv_nav::Space::Interior(cell.0),
            Some(&mut phys),
            None,
            &[],
        );
        let out = consume_pending_ai_outputs(&mut state);
        g.set_actor_place(alessia, Some(cell), state.npcs[&alessia].pos, 0.)
            .unwrap();
        let results = commit_tes4_package_activations_typed(
            g,
            &mut state,
            out.package_activations,
            out.completed_packages,
        );
        if !results.is_empty() {
            assert!(results[0].3.is_ok(), "{results:?}");
            break;
        }
    }
    assert!(
        g.extra[&alessia].package_goal_met,
        "pos={:?}",
        state.npcs[&alessia].pos
    );
    assert_ne!(g.update_package(alessia), Some(pkg_deposit));
    assert_eq!(g.world.item_count(alessia, ring).unwrap(), 0);
    assert_eq!(g.world.item_count(jewelry_box, ring).unwrap(), 1);
    reload(g);
    g.cfg.package_interval = Some(1.);
    let pkg_retrieve = FormId(0xa0f1);
    set_hour(g, 6.25, 2.);
    assert_eq!(g.evaluate_package(alessia), Some(pkg_retrieve));
    let def = g.package_def(&pkg_retrieve).unwrap();
    let target = g.package_interaction_target_in(&g.world, alessia, def);
    assert_eq!(target, Some(jewelry_box));
    let npc = state.npcs.get_mut(&alessia).unwrap();
    apply_authoritative_game_sync(
        npc,
        Some(pkg_retrieve),
        map_package_type(def.ty),
        target,
        Some(cell.0),
        Some(end),
        None,
    );
    npc.package_approach_pos = Some(at);
    set_hour(g, 7.1, 2.);
    for _ in 0..30 {
        step_scripted_ai_with_nav(
            &mut state,
            0.1,
            |_| (false, false),
            crate::nav::OblivionNavMode::Hybrid,
            fnv_nav::Space::Interior(cell.0),
            Some(&mut phys),
            None,
            &[],
        );
        let out = consume_pending_ai_outputs(&mut state);
        g.set_actor_place(alessia, Some(cell), state.npcs[&alessia].pos, 0.)
            .unwrap();
        let results = commit_tes4_package_activations_typed(
            g,
            &mut state,
            out.package_activations,
            out.completed_packages,
        );
        if !results.is_empty() {
            assert!(results[0].3.is_ok());
            break;
        }
    }
    assert!(g.extra[&alessia].package_goal_met);
    assert_ne!(g.update_package(alessia), Some(pkg_retrieve));
    assert_eq!(g.world.item_count(jewelry_box, ring).unwrap(), 0);
    assert_eq!(g.world.item_count(alessia, ring).unwrap(), 1);
}

#[test]
fn t143a_container_area_override_and_authority() {
    use crate::ai::*;
    for (tes4, b, title) in [
        (true, 0x7100u32, "Werkzeug"),
        (true, 0x8200, "Coffre"),
        (false, 0x9300, "Locker"),
    ] {
        let actor = FormId(b + 2);
        let pkg = FormId(b + 3);
        let near = FormId(b + 5);
        let alt = FormId(b + 6);
        let parent = FormId(b + 8);
        let build = |patch: bool| {
            let mut bytes = header(tes4, if patch { &["House.esm"] } else { &[] });
            let entry = |sig: &[u8; 4], id: u32, body: Vec<u8>| rec(sig, id, &body, tes4);
            if !patch {
                let mut env = MapEnv::new();
                env.add_form("Station", pkg.0, *b"PACK");
                env.add_ref(pkg.0);
                let code = "scn WatchWorker\nshort begins\nshort finishes\nshort changes\nbegin OnPackageStart Station\nset begins to begins + 1\nend\nbegin OnPackageDone Station\nset finishes to finishes + 1\nend\nbegin OnPackageChange Station\nset changes to changes + 1\nend\n";
                bytes.extend(time_globals(b + 100, 12.25, tes4));
                bytes.extend(grup_top(
                    b"SCPT",
                    &compile_scpt(
                        b + 12,
                        "WatchWorker",
                        code,
                        &[("begins", 1), ("finishes", 1), ("changes", 1)],
                        &env,
                        tes4,
                    ),
                    tes4,
                ));
                let mut pk = [0u8; 8];
                pk[0] = 4;
                pk[4] = 8;
                let mut loc = [0u8; 12];
                loc[4..8].copy_from_slice(&(b + 4).to_le_bytes());
                let mut t = [0u8; 12];
                t[0] = 1;
                t[4..8].copy_from_slice(&(b + 1).to_le_bytes());
                t[8] = 1;
                for (sig, id, body) in [
                    (
                        b"CONT",
                        b + 1,
                        [
                            sub(b"FULL", format!("{title}\0").as_bytes()),
                            sub(b"DATA", &[0; 5]),
                        ]
                        .concat(),
                    ),
                    (
                        b"NPC_",
                        b,
                        [
                            sub(b"PKID", &pkg.0.to_le_bytes()),
                            sub(b"PKID", &(b + 13).to_le_bytes()),
                            sub(b"SCRI", &(b + 12).to_le_bytes()),
                            sub(b"EDID", b"Worker\0"),
                        ]
                        .concat(),
                    ),
                    (b"STAT", b + 9, sub(b"EDID", b"Point\0")),
                    (
                        b"PACK",
                        pkg.0,
                        [
                            sub(b"EDID", b"Station\0"),
                            sub(b"PKDT", &pk),
                            sub(b"PSDT", &[255, 255, 0, 12, 1, 0, 0, 0]),
                            sub(b"PLDT", &loc),
                            sub(b"PTDT", &t),
                        ]
                        .concat(),
                    ),
                ] {
                    let mut records = entry(sig, id, body);
                    if sig == b"PACK" {
                        records.extend(pack_rec(b + 13, "PatrolFallback", 0, 5, -1, 0, tes4));
                    }
                    bytes.extend(grup_top(sig, &records, tes4));
                }
            }
            let mut cells = vec![];
            for cell in [b + 10, b + 11] {
                let mut kids = vec![];
                for (id, base, x) in [
                    (b + 2, b, 0f32),
                    (b + 4, b + 9, 0.),
                    (b + 5, b + 1, if patch { 280. } else { 24. }),
                    (b + 6, b + 1, 62.),
                    (b + 7, b + 1, 1.),
                    (b + 8, b + 9, 120.),
                ] {
                    if (id == b + 7) != (cell == b + 11) || (patch && id != near.0) {
                        continue;
                    }
                    let mut data = [0u8; 24];
                    data[..4].copy_from_slice(&x.to_le_bytes());
                    let mut body =
                        [sub(b"NAME", &base.to_le_bytes()), sub(b"DATA", &data)].concat();
                    if id == near.0 {
                        body.extend(sub(
                            b"XESP",
                            &[parent.0.to_le_bytes(), 0u32.to_le_bytes()].concat(),
                        ));
                    }
                    kids.extend(entry(
                        if id == actor.0 { b"ACHR" } else { b"REFR" },
                        id,
                        body,
                    ));
                }
                if !kids.is_empty() {
                    cells.extend(entry(b"CELL", cell, sub(b"DATA", &[1])));
                    cells.extend(grup_cell(cell, 6, &grup_cell(cell, 8, &kids, tes4), tes4));
                }
            }
            bytes.extend(grup_top(b"CELL", &cells, tes4));
            Plugin::parse(&bytes, if patch { "Move.esp" } else { "House.esm" }.into()).unwrap()
        };
        let mut sc = ScriptState::over_plugins(&[build(false)]);
        let g = &mut sc.rt.as_mut().unwrap().game;
        let def = g.package_def(&pkg).unwrap().clone();
        let resolve = |g: &Game<'_>| g.package_interaction_target_in(&g.world, actor, &def);
        assert_eq!(g.package_target(actor, &def), None);
        if !tes4 {
            assert_eq!(resolve(g), None);
            continue;
        }
        g.cfg.package_interval = Some(1.);
        assert_eq!(resolve(g), Some(near));
        g.world.set_enabled(parent, false).unwrap();
        assert_eq!(resolve(g), Some(alt));
        g.world.set_enabled(alt, false).unwrap();
        assert_eq!(resolve(g), None);
        g.world.set_enabled(parent, true).unwrap();
        g.world.lock(near, Some(100)).unwrap();
        g.world.get(near).unwrap().lock.as_mut().unwrap().key = Some(FormId(b + 50));
        assert_eq!(g.evaluate_package(actor), Some(pkg));
        let mut state = OblivionAiSystemState::default();
        state.npcs.insert(
            actor,
            OblivionNpcAiState {
                form_id: actor,
                package_target_ref: Some(near),
                package_target_pos: Some([24., 0., 0.]),
                pos: [0.; 3],
                ..Default::default()
            },
        );
        let apply = |g: &mut Game<'_>, state: &mut OblivionAiSystemState| {
            commit_tes4_package_activations_typed(
                g,
                state,
                vec![(actor, near, pkg)],
                vec![(actor, pkg)],
            )
        };
        let events =
            |g: &Game| [1, 2, 3].map(|i| g.var(InstKey::Ref { reference: actor }, i).num());
        assert_eq!(events(g), [1., 0., 0.]);
        assert!(!apply(g, &mut state)[0].3.is_ok());
        assert!(!g.extra[&actor].package_goal_met);
        g.world.unlock(near).unwrap();
        g.world.get(near).unwrap().pos[0] = 120.;
        assert!(!apply(g, &mut state)[0].3.is_ok());
        assert!(!g.extra[&actor].package_goal_met);
        g.world.get(near).unwrap().pos[0] = 24.;
        g.world.set_enabled(parent, false).unwrap();
        assert!(!apply(g, &mut state)[0].3.is_ok());
        assert!(!g.extra[&actor].package_goal_met);
        g.world.set_enabled(parent, true).unwrap();
        assert!(apply(g, &mut state)[0].3.is_ok());
        assert!(g.extra[&actor].package_goal_met);
        reload(g);
        g.cfg.package_interval = Some(1.);
        assert!(apply(g, &mut state).is_empty());
        assert_eq!(events(g), [1., 1., 0.]);
        g.world.set_global(FormId(b + 100), 14.).unwrap();
        assert_ne!(g.update_package(actor), Some(pkg));
        assert_eq!(events(g), [1., 1., 1.]);
        let mut patched = ScriptState::over_plugins(&[build(false), build(true)]);
        let g = &mut patched.rt.as_mut().unwrap().game;
        assert_eq!(resolve(g), Some(alt));
        g.world.get(near).unwrap().pos[0] = 5.;
        assert_eq!(resolve(g), Some(near));
        g.world.get(near).unwrap().pos[0] = 62.;
        assert_eq!(resolve(g), Some(near), "stable tie by reference");
        g.world.get(near).unwrap().pos[2] = 80.;
        assert_eq!(resolve(g), Some(alt), "vertical distance matters");
        g.world.get(near).unwrap().pos = [5., 0., 0.];
        g.world.get(near).unwrap().cell = Some(FormId(b + 11));
        assert_eq!(resolve(g), Some(alt));
        g.world.set_deleted(alt, true).unwrap();
        assert_eq!(resolve(g), None);
        let made = g
            .world
            .place(
                FormId(b + 1),
                Some(FormId(b + 10)),
                [15., 0., 0.],
                [0.; 3],
                1,
            )
            .unwrap();
        assert_eq!(resolve(g), Some(made));
        reload(g);
        assert_eq!(resolve(g), Some(made));
        let mut missing = def.clone();
        missing.location = None;
        assert_eq!(
            g.package_interaction_target_in(&g.world, actor, &missing),
            None
        );
    }
}

/// Build a winning exterior cell from the same TES4 fixtures as the package tests.
pub(crate) fn channel_water(patch: bool) -> Option<f32> {
    let make = |dry: bool| {
        let mut data = header(true, if dry { &["Channel.esm"] } else { &[] });
        let cell = rec(
            b"CELL",
            0xb301,
            &[
                sub(b"DATA", &[if dry { 0 } else { 2 }]),
                sub(b"XCLC", &[0; 8]),
                sub(b"XCLW", &0f32.to_le_bytes()),
            ]
            .concat(),
            true,
        );
        let wrld = rec(b"WRLD", 0xb300, &sub(b"EDID", b"ChannelWorld\0"), true);
        data.extend(grup_top(
            b"WRLD",
            &[wrld, grup_cell(0xb300, 1, &cell, true)].concat(),
            true,
        ));
        Plugin::parse(&data, if dry { "Drain.esp" } else { "Channel.esm" }.into()).unwrap()
    };
    let mut plugins = vec![make(false)];
    if patch {
        plugins.push(make(true));
    }
    let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
    let schema = fnv_esm::Schema::load_dir(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/oblivion"),
    )
    .unwrap();
    let index = fnv_world::WorldIndex::build(&lo, &schema);
    let cell = &index.cells[&0xb301];
    assert_eq!(cell.plugin, usize::from(patch));
    cell.water_surface(Some(0.))
}
