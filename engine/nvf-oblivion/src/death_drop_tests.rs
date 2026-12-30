use super::*;
fn installed87() -> Option<ScriptState> {
    let root = std::env::var("NVF_OBLIVION_DATA").ok()?;
    let plugins =
        [fnv_esm::Plugin::open(&std::path::Path::new(&root).join("Data/Oblivion.esm")).unwrap()];
    let mut sc = ScriptState::over_plugins(&plugins);
    let g = &mut sc.rt.as_mut().unwrap().game;
    g.new_game();
    g.cfg.answer_ok_boxes = true;
    Some(sc)
}
#[test]
fn t87_installed_deaths() {
    let Some(mut state) = installed87() else {
        return;
    };
    let g = &mut state.rt.as_mut().unwrap().game;
    let q = FormId(0x35713);
    let base = FormId(0x3662d);
    let actor = FormId(0xbc72);
    let info = FormId(0x3661a);
    let cell = g.cell_of(actor).unwrap();
    let pos = g.world.get(actor).unwrap().pos;
    g.set_actor_place(PLAYER, Some(cell), pos, 0.).unwrap();
    g.set_loaded([cell].into_iter().collect());
    g.start_quest(q);
    g.set_stage(q, 50);
    // The other three placements inherit this enable parent.
    g.world.set_enabled(FormId(0x36631), true).unwrap();
    for (i, id) in (0x3662e..=0x36631).enumerate() {
        let r = FormId(id);
        assert!(g.present(r));
        assert_eq!(g.world.placed.get(r).unwrap().base, base);
        assert!(!g.can_say(actor, Some(PLAYER), info));
        let attacker = if i == 1 { actor } else { PLAYER };
        assert!(
            g.hit(
                r,
                10000.,
                fnv_game::combat::HitInfo {
                    attacker: Some(attacker),
                    ..Default::default()
                }
            )
            .died
        );
        assert!(!g.kill(r, Some(PLAYER)));
        assert_eq!(g.dead_count(base), i as u32 + 1);
        assert_eq!(
            fnv_game::runner::call_value(g, "GetDeadCount FGC01MountainLion2").unwrap(),
            (i + 1) as f64
        );
    }
    assert!(g.can_say(actor, Some(PLAYER), info));
    crate::ai::portal_pose_tests::cold(
        g,
        &["Oblivion.esm"],
        crate::ai::OblivionNpcAiState {
            form_id: actor,
            ..Default::default()
        },
    );
    assert_eq!(g.dead_count(base), 4);
    assert_eq!(
        fnv_game::runner::call_value(g, "GetDeadCount FGC01MountainLion2").unwrap(),
        4.
    );
    assert!(g.can_say(actor, Some(PLAYER), info));
    for _ in 0..450 {
        g.frames(1);
        if fnv_game::runner::quest_field(g, "FGC01Rats", "var.doOnce")
            .unwrap()
            .as_f64()
            == Some(1.)
        {
            break;
        }
    }
    assert_eq!(
        fnv_game::runner::quest_field(g, "FGC01Rats", "var.doOnce")
            .unwrap()
            .as_f64(),
        Some(1.)
    );
    if g.dialogue_actor().is_none() {
        assert_eq!(g.start_dialogue(actor, None).unwrap(), info);
    }
    assert_eq!(
        g.dialogue.as_ref().unwrap().line.as_ref().unwrap().info,
        info
    );
    while g.skip_response() {}
    assert_eq!(g.quest_state(q).stage(), 55);
}

fn drop_op(w: &mut World, key: &str) -> Result<(), String> {
    let op: Action = serde_json::from_value(serde_json::json!({"op":"drop_item","item":key}))
        .map_err(|e| e.to_string())?;
    assert!(menu_input(&op));
    drive_menu(w, &op, &mut MenuProgress::default()).unwrap()
}
#[test]
fn t87_installed_drop() {
    let Some(mut state) = installed87() else {
        return;
    };
    let g = &mut state.rt.as_mut().unwrap().game;
    let q = FormId(0x35a95);
    let staff = FormId(0x4f790);
    let marker = FormId(0x4f9d7);
    let cell = g.cell_of(marker).unwrap();
    let pos = g.world.get(marker).unwrap().pos;
    g.set_actor_place(PLAYER, Some(cell), pos, 0.).unwrap();
    g.set_loaded([cell].into_iter().collect());
    g.start_quest(q);
    g.set_stage(q, 60);
    g.world.add_item(PLAYER, staff, 1).unwrap();
    assert!(g.world.is_quest_item(staff));
    let mut w = scene(state, Default::default());
    w.init_resource::<Messages<nvf_play::RefChanged>>();
    assert!(drop_op(&mut w, "MS43EverscampStaff").is_err());
    game(&mut w, |g| {
        assert_eq!(g.world.item_count(PLAYER, staff).unwrap(), 1);
        g.frames(450);
        assert!(!g.world.is_quest_item(staff));
    });
    drop_op(&mut w, "MS43EverscampStaff").unwrap();
    game(&mut w, |g| {
        assert_eq!(g.world.item_count(PLAYER, staff).unwrap(), 0);
        assert!(g
            .world
            .created()
            .any(|(_, r)| r.base == staff && r.cell == Some(cell)));
        g.frames(450);
        assert_eq!(g.quest_state(q).stage(), 70);
    });
}

#[test]
fn t87_drop_respects_current_flags_and_dispatches_once() {
    for (base, translated, patch) in [
        (4800u32, false, false),
        (6300, true, false),
        (7400, true, true),
    ] {
        let (mut w, item, counter) = fixture(base, translated, patch);
        w.init_resource::<Messages<nvf_play::RefChanged>>();
        let key = format!("0x{:08X}", item.0);
        let parse = |n| {
            fnv_game::runner::parse_action_value(
                &serde_json::json!({"op":"drop_item","item":key,"count":n}),
            )
            .unwrap()
        };
        let drive =
            |w: &mut World, n| drive_menu(w, &parse(n), &mut MenuProgress::default()).unwrap();
        assert!(!fnv_game::runner::applies_now(&parse(1)));
        assert!(fnv_game::runner::parse_action_value(
            &serde_json::json!({"op":"drop_item","item":key,"fake":true})
        )
        .is_err());
        game(&mut w, |g| {
            assert!(fnv_game::runner::apply_now(g, &mut Default::default(), &parse(1)).is_err());
            g.world.add_item(PLAYER, item, 7).unwrap();
            g.world.set_quest_object(item, true);
        });
        assert!(drive(&mut w, 2).is_err());
        game(&mut w, |g| {
            assert_eq!(g.world.item_count(PLAYER, item).unwrap(), 8);
            assert!(!g.world.created().any(|(_, r)| r.base == item));
            g.world.set_quest_object(item, false);
        });
        assert!(drive(&mut w, 0).is_err());
        assert!(drive(&mut w, 9).is_err());
        drive(&mut w, 2).unwrap();
        assert!(!w.resource::<Messages<nvf_play::RefChanged>>().is_empty());
        game(&mut w, |g| {
            let expected = if patch { 0. } else { 1. };
            assert_eq!(g.world.global(counter).unwrap(), expected);
            assert_eq!(g.world.item_count(PLAYER, item).unwrap(), 6);
            let player = g.world.get(PLAYER).unwrap().pos;
            let drops: Vec<_> = g
                .world
                .created()
                .filter(|(_, r)| r.base == item)
                .map(|(id, r)| (id, r.pos))
                .collect();
            assert!(!drops.is_empty());
            for (id, pos) in drops {
                assert!(Vec3::from(pos).distance(player.into()) < 200.);
                g.activate(PLAYER, id, fnv_game::game::ActMode::Hand)
                    .unwrap();
            }
            assert_eq!(g.world.item_count(PLAYER, item).unwrap(), 8);
            assert_eq!(g.world.global(counter).unwrap(), expected);
        });
    }
}
#[test]
fn t87_winning_actor_base_controls_count() {
    use super::super::refr_rec;
    for (b, shift, patch) in [
        (4000u32, false, false),
        (8000, true, false),
        (9800, true, true),
    ] {
        let cell = b + 5;
        let actor = |base| {
            tes4_grup(
                cell.to_le_bytes(),
                6,
                &tes4_grup(
                    cell.to_le_bytes(),
                    8,
                    &refr_rec(b"ACRE", b + 4, "Guest", base, [1., 2., 3.]),
                ),
            )
        };
        let mut plugins = vec![];
        if shift {
            plugins.push(tes4_plugin("Other.esm", &[]));
        }
        let title = if shift { "Voyageur" } else { "Traveller" };
        let creature = |id, edid: &str| {
            tes4_rec(
                b"CREA",
                id,
                &[sub(b"EDID", &cstr(edid)), sub(b"FULL", &cstr(title))].concat(),
            )
        };
        plugins.push(tes4_plugin(
            "Range.esm",
            &[
                (
                    b"CREA",
                    [creature(b, "First"), creature(b + 1, "Second")].concat(),
                ),
                (
                    b"CELL",
                    [tes4_rec(b"CELL", cell, &sub(b"DATA", &[1])), actor(b)].concat(),
                ),
            ],
        ));
        if patch {
            let header = [
                sub(b"HEDR", &[0; 12]),
                sub(b"MAST", b"Range.esm\0"),
                sub(b"DATA", &[0; 8]),
            ]
            .concat();
            let bytes = [
                tes4_rec(b"TES4", 0, &header),
                tes4_grup(*b"CELL", 0, &actor(b + 1)),
            ]
            .concat();
            plugins.push(fnv_esm::Plugin::parse(&bytes, "Replace.esp".into()).unwrap());
        }
        let id = |n: u32| FormId((u32::from(shift) << 24) | (b + n));
        let mut sc = ScriptState::over_plugins(&plugins);
        let g = &mut sc.rt.as_mut().unwrap().game;
        let r = id(4);
        let base = id(patch as u32);
        assert_eq!(g.world.placed.get(r).unwrap().base, base);
        assert!(g.kill(r, None));
        assert!(!g.kill(r, Some(PLAYER)));
        g.world.set_enabled(r, false).unwrap();
        assert_eq!(g.dead_count(base), 1);
        assert_eq!(g.dead_count(id((!patch) as u32)), 0);
        assert_eq!(g.dead_count(id(35)), 0);
    }
}
