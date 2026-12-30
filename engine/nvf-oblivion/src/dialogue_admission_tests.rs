use super::*;

fn reload(g: &Game<'static>, names: &[&str]) -> Game<'static> {
    let s = cold_topics(g, names, names);
    let w = fnv_sim::World::restore(g.world.forms, g.world.placed, &s.sim).unwrap();
    let mut restored = Game::restore(g.data, w, g.cfg, &s).unwrap();
    restored.set_loaded(g.loaded_cells.clone());
    restored
}

#[test]
fn t75_installed() {
    let Ok(root) = std::env::var("NVF_OBLIVION_DATA") else {
        return;
    };
    let dir = std::path::Path::new(&root).join("Data");
    let names = [
        "Oblivion.esm",
        "DLCBattlehornCastle.esp",
        "DLCFrostcrag.esp",
        "DLCHorseArmor.esp",
        "DLCMehrunesRazor.esp",
        "DLCOrrery.esp",
        "DLCShiveringIsles.esp",
        "DLCSpellTomes.esp",
        "DLCThievesDen.esp",
        "DLCVileLair.esp",
        "Knights.esp",
    ];
    let plugins = names.map(|n| fnv_esm::Plugin::open(&dir.join(n)).unwrap());
    let mut sc = ScriptState::over_plugins(&plugins);
    let g = &mut sc.rt.as_mut().unwrap().game;
    let data = g.data;
    let actor = g.world.placed.by_edid("NDProphetREF").unwrap();
    let q = data.edids["ndpilgrim"];
    g.new_game();
    let cell = g.cell_of(actor).unwrap();
    g.world.get(FormId::PLAYER_REF).unwrap().cell = Some(cell);
    g.set_loaded([cell].into_iter().collect());
    g.cfg.answer_ok_boxes = true;
    assert!(g.set_stage(q, 5));
    g.start_dialogue(actor, None).unwrap();
    finish(g);
    select(g, "ndchapelattacktopic");
    assert_eq!(g.quest_state(q).stage(), 9);
    let chapel = data.edids["ndchapelattacktopic"];
    let replies =
        ["ndprophetstarta1", "ndprophetstarta2", "ndprophetstarta3"].map(|k| data.edids[k]);
    let offered = |g: &Game<'_>| {
        g.visible_dialogue_choices()
            .map(|(_, c)| c.topic)
            .collect::<Vec<_>>()
    };
    assert_eq!(offered(g), replies);
    let mut cold = reload(g, &names);
    assert_eq!(offered(&cold), replies);
    let mut interrupted = reload(g, &names);
    g.end_dialogue();
    let mut left = reload(g, &names);
    for r in [g, &mut left] {
        assert!(r.player.topics.contains(&chapel));
        assert_eq!(r.start_dialogue(actor, None).unwrap(), FormId(0x0a00295d));
        finish(r);
        assert_eq!(
            offered(r),
            [data.edids["infogeneral"], data.edids["goodbye"]]
        );
    }
    // Both optional questions return to this branch. The third advances it.
    for key in ["ndprophetstarta1", "ndprophetstarta2"] {
        select(&mut cold, key);
        assert_eq!(offered(&cold), replies);
    }
    for key in [
        "ndprophetstarta3",
        "ndprophetstartb1",
        "ndprophetstartc1",
        "ndprophetgreeta8",
        "ndprophetgreetb1",
    ] {
        select(&mut cold, key);
    }
    assert_eq!(cold.quest_state(q).stage(), 10);
    assert!(cold
        .player
        .topics
        .contains(&data.edids["ndpilgrimagetopic"]));
    // A world interruption, unlike leaving voluntarily, preserves an unanswered Say Once line.
    assert!(interrupted.break_off_dialogue());
    interrupted.start_dialogue(actor, None).unwrap();
    finish(&mut interrupted);
    assert!(
        offered(&interrupted).contains(&chapel),
        "lost unanswered branch after load"
    );
}

// A second plugin adds a single-use question with a transient reply.
// A later winner can remove the link without changing the topic's name.
#[test]
fn t75_unanswered_choices_follow_winning_links_after_load() {
    for (id, label, patch) in [
        (6200u32, "Open", false),
        (7800, "Ouvrir", false),
        (7800, "Ouvrir", true),
    ] {
        let actor = FormId(id);
        let quest = FormId(id + 2);
        let topic = (1 << 24) + id + 60;
        let reply = topic + 1;
        let question = topic + 2;
        let branch = |override_only: bool| {
            let mut header = tes4_header()[20..].to_vec();
            for master in ["Visit.esm", "Branch.esp"]
                .into_iter()
                .take(if override_only { 2 } else { 1 })
            {
                header.extend(sub(b"MAST", &cstr(master)));
                header.extend(sub(b"DATA", &[0; 8]));
            }
            let mut rows = vec![];
            for (dial, key, info) in [
                (id + 4, "GREETING", id + 14),
                (topic, "Question", question),
                (reply, "Reply", topic + 3),
            ] {
                if override_only && dial != topic {
                    continue;
                }
                rows.extend(tes4_rec(
                    b"DIAL",
                    dial,
                    &[
                        sub(b"EDID", &cstr(key)),
                        sub(b"FULL", &cstr(label)),
                        sub(b"DATA", &[0]),
                    ]
                    .concat(),
                ));
                let mut trdt = [0u8; 16];
                trdt[12] = 1;
                let mut body = [
                    sub(b"DATA", &[0, 0, if dial == topic { 4 } else { 0 }]),
                    sub(b"QSTI", &quest.0.to_le_bytes()),
                    sub(b"TRDT", &trdt),
                    sub(b"NAM1", &cstr(label)),
                ]
                .concat();
                if dial == id + 4 {
                    body.extend(sub(b"NAME", &topic.to_le_bytes()));
                }
                if dial == topic && !override_only {
                    body.extend(sub(b"TCLT", &reply.to_le_bytes()));
                }
                if dial == reply {
                    body.extend(sub(b"RNAM", &cstr(label)));
                }
                rows.extend(tes4_grup(
                    dial.to_le_bytes(),
                    7,
                    &tes4_rec(b"INFO", info, &body),
                ));
            }
            fnv_esm::Plugin::parse(
                &[tes4_rec(b"TES4", 0, &header), tes4_grup(*b"DIAL", 0, &rows)].concat(),
                if override_only {
                    "Change.esp"
                } else {
                    "Branch.esp"
                }
                .into(),
            )
            .unwrap()
        };
        let mut plugins = visit_plugins(id, label, false, 0.);
        let mut absent = ScriptState::over_plugins(&plugins);
        let plain = &mut absent.rt.as_mut().unwrap().game;
        plain.new_game();
        plain.set_loaded([FormId(id + 1)].into_iter().collect());
        plain.start_quest(quest);
        plain.start_dialogue(actor, None).unwrap();
        finish(plain);
        assert!(!plain.player.topics.contains(&FormId(topic)));
        assert!(!plain
            .dialogue_choices()
            .iter()
            .any(|c| c.topic == FormId(reply)));
        plugins.push(branch(false));
        let mut names = vec!["Visit.esm", "Branch.esp"];
        if patch {
            plugins.push(branch(true));
            names.push("Change.esp");
        }
        let mut sc = ScriptState::over_plugins(&plugins);
        let g = &mut sc.rt.as_mut().unwrap().game;
        g.new_game();
        g.set_loaded([FormId(id + 1)].into_iter().collect());
        g.start_quest(quest);
        g.start_dialogue(actor, None).unwrap();
        finish(g);
        assert!(g.player.topics.contains(&FormId(topic)));
        select(g, "question");
        assert!(!g.player.topics.contains(&FormId(reply)));
        let mut cold = reload(g, &names);
        let has_reply = |game: &Game<'_>| {
            game.visible_dialogue_choices()
                .any(|(_, c)| c.topic == FormId(reply) && game.choice_text(c) == label)
        };
        assert_eq!(has_reply(&cold), !patch);
        if patch {
            continue;
        }
        let shifted = cold_topics(g, &names, &["Earlier.esm", "Visit.esm", "Branch.esp"]);
        assert_eq!(shifted.dialogue_info, Some(FormId(question + (1 << 24))));
        let mut legacy = fnv_game::snapshot_serde::snapshot_to_value(&g.snapshot()).unwrap();
        legacy
            .as_object_mut()
            .unwrap()
            .remove("dialogue_info")
            .unwrap();
        let old = fnv_game::snapshot_serde::snapshot_from_value(&legacy).unwrap();
        assert!(old.dialogue_info.is_none());
        assert!(old.dialogue.is_some());
        cold.refresh_oblivion_choices(actor);
        assert!(has_reply(&cold));
        for r in [g, &mut cold] {
            assert!(r.break_off_dialogue());
            r.start_dialogue(actor, None).unwrap();
            finish(r);
            select(r, "question");
            assert!(has_reply(r));
        }
    }
}
