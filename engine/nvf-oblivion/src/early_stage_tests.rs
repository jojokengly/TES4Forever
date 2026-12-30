use fnv_sim::FormId;
#[test]
fn t28_installed_tutorial_observes_real_encumbrance_after_race_menu() {
    let Ok(root) = std::env::var("NVF_OBLIVION_DATA") else {
        return;
    };
    let plugins =
        [fnv_esm::Plugin::open(&std::path::Path::new(&root).join("Data/Oblivion.esm")).unwrap()];
    let mut script = nvf_play::script::ScriptState::over_plugins(&plugins);
    let g = &mut script.rt.as_mut().unwrap().game;
    g.new_game();
    let data = g.data;
    let q = data.edids["mq01"];

    let cell = FormId(129977);
    let player = FormId::PLAYER_REF;
    g.world.get(player).unwrap().cell = Some(cell);
    g.set_loaded([cell].into_iter().collect());
    g.player.oblivion.get_or_insert_default();
    g.start_chargen_quest(data.edids["charactergen"]);
    g.start_quest(q);
    fnv_game::oblivion_chargen::open_race_creator(g);
    let mut menu = nvf_play::chargen::OblivionChargenMenu::open(
        fnv_game::oblivion_chargen::OblivionMenuKind::RaceMenu,
        g,
    );
    assert!(menu.commit(g).unwrap());
    g.close_menu();
    let item = data.edids["weapironlongsword"];
    g.world.add_item(player, item, 1).unwrap();
    let weight = g.world.inspect_carried_weight(player).unwrap();
    let capacity = f64::from(g.player.oblivion.as_ref().unwrap().carry_capacity());
    assert!(weight > 0. && weight < capacity, "{weight}/{capacity}");
    g.cfg.frame_seconds = 0.1;
    for _ in 0..200 {
        if g.menu == Some(fnv_game::game::menus::MESSAGE) {
            g.press_button(0).unwrap();
        }
        g.tick();
    }
    assert!(g
        .quest_state(q)
        .stages_done
        .is_superset(&[5, 10].into_iter().collect()));
    assert!(
        !g.quest_state(q).stages_done.contains(&75),
        "premature {:?} {weight}/{capacity}",
        g.quest_state(q).stages_done
    );
    g.world.add_item(player, item, 200).unwrap();
    assert!(g.world.inspect_carried_weight(player).unwrap() > capacity);
    for _ in 0..200 {
        if g.menu == Some(fnv_game::game::menus::MESSAGE) {
            g.press_button(0).unwrap();
        }
        g.tick();
    }
    assert!(
        g.quest_state(q).stages_done.contains(&75),
        "missing {:?} menu {:?}",
        g.quest_state(q).stages_done,
        g.menu
    );
}
