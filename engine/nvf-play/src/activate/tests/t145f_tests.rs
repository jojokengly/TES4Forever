use super::*;

#[test]
fn t145f_installed_first_hit_and_hinge_request() {
    let Some(root) = std::env::var_os("NVF_OBLIVION_DATA") else { return };
    let mut dir = std::path::PathBuf::from(root);
    if !dir.join("Oblivion.esm").exists() {
        dir.push("Data");
    }
    let schemas = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    nvf_assets::data::set_oblivion_game(true);
    let plugins = Box::leak(Box::new([fnv_esm::Plugin::open(&dir.join("Oblivion.esm")).unwrap()]));
    let lo = Box::leak(Box::new(fnv_esm::LoadOrder::new(plugins).unwrap()));
    let schema = Box::leak(Box::new(fnv_esm::Schema::load_dir(schemas.join("oblivion")).unwrap()));
    let index = Box::leak(Box::new(WorldIndex::build(lo, schema)));
    let data = nvf_assets::GameData::open_for_plugins(&dir, &["Oblivion.esm"], &schemas.join("nif")).unwrap();

    let mut sim = SimState::new_with_mod_roots(lo, schema, index, &[]);
    let mut sc = crate::script::ScriptState::over_plugins(plugins);
    sc.rt.as_mut().unwrap().game.new_game();

    for (cell, id, feet) in [
        (0x517ae, 0x517d2, [-1524., 668., -1081.]),
        (0x2ad5a, 0xb6c0b, [379., -12., -7.]),
        (0x29075, 0xb6c09, [-119., 7., -400.]),
    ] {
        let mut app = scene(&[]);
        let d = PlayData { lo, schema, index, interior: Some(cell), ..play_data(index) };
        let player = sim.world.get(FormId::PLAYER_REF).unwrap();
        player.cell = Some(FormId(cell));
        player.pos = feet;
        let mut ph = PhysState::default();
        ph.reset(crate::phys::cells::Space::Interior(cell));
        ph.load(
            &crate::phys::LoadCtx { d: &d, sim: &sim, data: Some(&data) },
            crate::phys::cells::PhysCell::Interior(cell),
        );
        ph.world.update_queries();
        ph.place_player(feet, 25., 48.).unwrap();
        // These are independent supported interaction fixtures, not a
        // claimed path from the lower floor through the solid beam.
        if id == 0xb6c09 {
            assert!(sim.present(id));
        }
        let feet = ph.player.as_ref().unwrap().feet;
        sim.world.get(FormId::PLAYER_REF).unwrap().pos = feet;
        assert!(ph.player.as_ref().unwrap().grounded);
        let eye = [feet[0], feet[1], feet[2] + 112.];
        let points = aim::samples(&mut ph, None, id, eye, None);
        eprintln!("target={id:x} samples={points:?}");
        app.insert_resource(sc).insert_resource(PlayWorld(d)).insert_resource(sim).insert_resource(ph);
        for point in points {
            let mut player = app.world_mut().resource_mut::<Player>();
            player.feet = feet;
            player.eye_height = 112.;
            (player.heading, player.pitch) = crate::control::Crosshair::aim_at(None, eye, point);
            app.update();
            if target(&app).is_some_and(|hit| hit.0 == id) {
                break;
            }
        }
        assert_eq!(target(&app), Some((id, Source::Collision)));
        let picked = app.world().resource::<Target>().0.as_ref().unwrap();
        assert!(picked.distance <= REACH);
        eprintln!("first pick={id:x} feet={feet:?} distance={}", picked.distance);
        press_e(&mut app);
        if id == 0xb6c09 {
            // Pressing again cannot award a second copy.
            press_e(&mut app);
        }
        if id == 0x517d2 {
            assert_eq!(
                drain::<crate::lockpick::OpenLockpick>(&mut app).iter().map(|o| o.reference).collect::<Vec<_>>(),
                [id]
            );
        } else {
            let g = &app.world().resource::<crate::script::ScriptState>().rt.as_ref().unwrap().game;
            assert_eq!(g.quest_state(FormId(0xb6c0c)).stage(), if id == 0xb6c0b { 10 } else { 100 });
        }
        sc = app.world_mut().remove_resource::<crate::script::ScriptState>().unwrap();
        sim = app.world_mut().remove_resource::<SimState>().unwrap();
        let rt = sc.rt.as_mut().unwrap();
        rt.game.close_menu();
        if id != 0x517d2 {
            use fnv_game::snapshot_serde::{save_body_from_slice, save_body_to_vec};
            let mut save = fnv_save::SaveBody::new(
                crate::script::with_world(rt, &mut sim, |rt| rt.game.snapshot()),
                Default::default(),
            );
            save.game_kind = fnv_save::SaveGameKind::Oblivion;
            let snap = save_body_from_slice(&save_body_to_vec(&save).unwrap()).unwrap().game;
            sim.world = World::restore(sim.forms, sim.refs, &snap.sim).unwrap();
            let game = &mut rt.game;
            *game = fnv_game::Game::restore(
                game.data,
                World::restore(game.world.forms, game.world.placed, &snap.sim).unwrap(),
                game.cfg.clone(),
                &snap,
            )
            .unwrap();
            assert_eq!(sim.present(0xb6c09), id == 0xb6c0b);
            if id == 0xb6c09 {
                assert_eq!(sim.world.item_count(FormId::PLAYER_REF, FormId(0xccc8)).unwrap(), 1);
            }
        }
    }
}
