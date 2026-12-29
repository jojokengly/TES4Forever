use super::*;
use nvf_play::dialogue::end_talk as explicit_exit;

#[test]
fn t151d2_installed_leave_and_explicit_progression() {
    let Ok(root) = std::env::var("NVF_OBLIVION_DATA") else {
        return;
    };
    let files =
        [fnv_esm::Plugin::open(&std::path::Path::new(&root).join("Data/Oblivion.esm")).unwrap()];
    let mut sc = ScriptState::over_plugins(&files);
    let g = &mut sc.rt.as_mut().unwrap().game;
    g.new_game();
    let actor = FormId(0x26b2a);
    let quest = FormId(0x146a4);
    let story = FormId(0x26b1f);
    let cell = g.cell_of(actor).unwrap();
    g.world.get(FormId::PLAYER_REF).unwrap().cell = Some(cell);
    g.set_loaded([cell].into_iter().collect());
    g.start_quest(quest);
    assert!(g.set_stage(quest, 20));
    for name in ["umbratopic", "pellsgatetopic"] {
        g.player.topics.insert(g.data.edids[name]);
    }
    finish(g);
    g.cfg.modal_message_boxes = true;
    g.cfg.answer_ok_boxes = false;
    g.start_dialogue(actor, None).unwrap();
    finish(g);
    select(g, "umbratopic");
    let (i, c) = g
        .visible_dialogue_choices()
        .find(|(_, c)| c.info == story)
        .expect("story offered");
    assert!(c.goodbye && !g.choice_only_leaves(c));
    assert!(g.dialogue.as_ref().unwrap().topic_list);
    let serial = g.dialogue_serial;

    eprintln!(
        "before serial={serial} story={:?} index={i} stage={} menu={:?}",
        story,
        g.quest_state(quest).stage(),
        g.menu
    );
    let result = explicit_exit(g);
    eprintln!(
        "after result={result:?} stage={} menu={:?} line={:?}",
        g.quest_state(quest).stage(),
        g.menu,
        g.dialogue
            .as_ref()
            .and_then(|d| d.line.as_ref())
            .map(|l| l.info)
    );
    assert_eq!(g.quest_state(quest).stage(), 20);
    assert!(g.menu.is_none() && g.dialogue.is_none());
    assert_eq!(result, Ok(true));
    assert_eq!(explicit_exit(g), Ok(true));
    g.start_dialogue(actor, None).unwrap();
    finish(g);
    let (source, _) = g
        .visible_dialogue_choices()
        .find(|(_, c)| c.info == story)
        .unwrap();
    g.choose(source).unwrap();
    assert_eq!(g.quest_state(quest).stage(), 45);
    assert_eq!(g.menu, Some(fnv_game::game::menus::MESSAGE));
    assert!(!g.skip_response());
    assert!(explicit_exit(g).is_err());
    assert_eq!(g.menu, Some(fnv_game::game::menus::MESSAGE));
    finish(g);
    assert!(g.dialogue.is_none());
    g.start_dialogue(actor, None).unwrap();
    finish(g);
    select(g, "daclavicuschoice9");
    assert_eq!(g.quest_state(quest).stage(), 47);
}
fn extra(base: u32, label: &str, patch: bool, goodbye: bool, at_end: bool) -> fnv_esm::Plugin {
    let table = fnv_script::FunctionTable::oblivion_builtin().unwrap();
    let env = super::super::super::SynthCompileEnv(vec![("Visit".into(), base + 2, *b"QUST")]);
    let result = |src: &str| {
        let bytes = super::super::super::scpt_rec(1, "ExitTest", src, &table, &env);
        bytes[20 + sub(b"EDID", &cstr("ExitTest")).len()..].to_vec()
    };
    let mut records = Vec::new();
    for (off, key, bits) in [(5, "Common", 1), (6, "Secret", 65), (7, "GOODBYE", 1)] {
        if off == 7 && !goodbye {
            continue;
        }
        let topic = base + off;
        let mut trdt = [0; 16];
        trdt[12] = 1;
        let mut info = [
            sub(b"DATA", &[0, 0, bits]),
            sub(b"QSTI", &(base + 2).to_le_bytes()),
            sub(b"TRDT", &trdt),
            sub(b"NAM1", &cstr(label)),
        ]
        .concat();
        if off == 5 && patch {
            if at_end {
                info.extend(sub(b"NEXT", &[]));
            }
            info.extend(result("SetStage Visit 10\n"));
        }
        if off == 7 {
            info.extend(result("SetStage Visit 20\n"));
        }
        records.extend(tes4_rec(
            b"DIAL",
            topic,
            &[
                sub(b"EDID", &cstr(key)),
                sub(b"FULL", &cstr(label)),
                sub(b"DATA", &[0]),
            ]
            .concat(),
        ));
        records.extend(tes4_grup(
            topic.to_le_bytes(),
            7,
            &tes4_rec(b"INFO", topic + 10, &info),
        ));
    }
    let mut q = [sub(b"EDID", b"Visit\0"), sub(b"DATA", &[0, 10])].concat();
    for stage in [10u16, 20] {
        q.extend(sub(b"INDX", &stage.to_le_bytes()));
        q.extend(sub(b"QSDT", &[0]));
        if stage == 10 {
            q.extend(sub(b"CNAM", &cstr(label)));
        }
    }
    let mut header = tes4_header()[20..].to_vec();
    header.extend(sub(b"MAST", b"Visit.esm\0"));
    header.extend(sub(b"DATA", &[0; 8]));
    fnv_esm::Plugin::parse(
        &[
            tes4_rec(b"TES4", 0, &header),
            tes4_grup(*b"QUST", 0, &tes4_rec(b"QUST", base + 2, &q)),
            tes4_grup(*b"DIAL", 0, &records),
        ]
        .concat(),
        "Change.esp".into(),
    )
    .unwrap()
}

#[test]
fn t151d2_translated_remapped_override_hidden_and_forced() {
    for (base, label, patch, goodbye) in [
        (5100u32, "Adieu", false, false),
        (5100, "Adieu", true, false),
        (8300, "Weiter", true, false),
        (9100, "Au revoir", true, true),
    ] {
        let mut files = visit_plugins(base, label, false, 0.);
        files.push(extra(base, label, patch, goodbye, false));
        let mut state = ScriptState::over_plugins(&files);
        let g = &mut state.rt.as_mut().unwrap().game;
        g.new_game();
        let actor = FormId(base);
        let q = FormId(base + 2);
        g.set_loaded([FormId(base + 1)].into_iter().collect());
        g.start_quest(q);
        g.player.topics.extend([FormId(base + 5), FormId(base + 6)]);
        if goodbye {
            g.player.topics.insert(FormId(base + 7));
        }
        g.start_dialogue(actor, None).unwrap();
        assert!(g.dialogue.as_ref().unwrap().line.is_some());
        assert_eq!(explicit_exit(g), Ok(false));
        finish(g);
        let flagged = g
            .dialogue_choices()
            .iter()
            .find(|x| x.topic == FormId(base + 5))
            .unwrap()
            .clone();
        assert!(flagged.goodbye);
        assert_eq!(g.choice_only_leaves(&flagged), !patch);
        let hidden = g
            .dialogue_choices()
            .iter()
            .find(|x| x.topic == FormId(base + 6))
            .unwrap()
            .clone();
        let mut choices = vec![hidden, flagged];
        if goodbye {
            let exit = g
                .dialogue_choices()
                .iter()
                .find(|x| x.topic == FormId(base + 7))
                .unwrap()
                .clone();
            assert!(g.choice_only_leaves(&exit));
            choices.push(exit);
        }
        g.dialogue.as_mut().unwrap().choices = choices;
        g.oblivion_scripts.no_rumors_actors.insert(actor);
        assert_eq!(g.visible_dialogue_choices().next().unwrap().0, 1);
        if patch && !goodbye {
            g.dialogue.as_mut().unwrap().topic_list = false;
            assert!(explicit_exit(g).is_err());
            assert!(g.dialogue.is_some());
            g.dialogue.as_mut().unwrap().topic_list = true;
            g.cfg.modal_message_boxes = true;
            g.cfg.answer_ok_boxes = false;
            g.show_box_buttons(FormId(base + 81), 2);
            assert!(explicit_exit(g).is_err());
            assert!(g.dialogue.is_some() && g.menu.is_some());
            g.press_button(0).unwrap();
        }
        let begin = g.events.len();
        explicit_exit(g).unwrap();
        let indices = g.events[begin..]
            .iter()
            .filter_map(|e| match e.kind {
                fnv_game::trace::EventKind::ChoiceMade { index, .. } => Some(index),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(
            indices,
            if goodbye {
                vec![2]
            } else if patch {
                vec![]
            } else {
                vec![1]
            }
        );
        finish(g);
        assert_eq!(explicit_exit(g), Ok(true));
        let expected = if goodbye { 20 } else { 0 };
        assert_eq!(g.quest_state(q).stage(), expected);
        let snap = cold_topics(
            g,
            &["Visit.esm", "Change.esp"],
            &["Visit.esm", "Change.esp"],
        );
        let w = fnv_sim::World::restore(g.world.forms, g.world.placed, &snap.sim).unwrap();
        let mut cold = Game::restore(g.data, w, g.cfg, &snap).unwrap();
        assert_eq!(explicit_exit(&mut cold), Ok(true));
        assert_eq!(cold.quest_state(q).stage(), expected);
    }
}

#[test]
fn t151d2_explicit_choice_retains_begin_and_end_notice_timing() {
    for at_end in [false, true] {
        let base = 6500;
        let actor = FormId(base);
        let topic = FormId(base + 5);
        let q = FormId(base + 2);
        let mut files = visit_plugins(base, "Traveller", false, 0.);
        files.push(extra(base, "Update", true, false, at_end));
        let mut state = ScriptState::over_plugins(&files);
        let g = &mut state.rt.as_mut().unwrap().game;
        g.new_game();
        g.cfg.modal_message_boxes = true;
        g.cfg.answer_ok_boxes = false;
        g.set_loaded([FormId(base + 1)].into_iter().collect());
        g.start_quest(q);
        g.player.topics.insert(topic);
        g.start_dialogue(actor, None).unwrap();
        finish(g);
        assert_eq!(explicit_exit(g), Ok(true));
        assert_eq!(g.quest_state(q).stage(), 0);
        assert!(g.menu.is_none());
        g.start_dialogue(actor, None).unwrap();
        finish(g);
        let index = g
            .visible_dialogue_choices()
            .find(|(_, c)| c.topic == topic)
            .unwrap()
            .0;
        g.choose(index).unwrap();
        if at_end {
            assert_eq!(g.quest_state(q).stage(), 0);
            assert!(g.menu.is_none());
            assert!(g.skip_response());
        }
        assert_eq!(g.quest_state(q).stage(), 10);
        assert_eq!(g.menu, Some(fnv_game::game::menus::MESSAGE));
        assert_eq!(g.events.iter().filter(|e| matches!(e.kind,fnv_game::trace::EventKind::ChoiceMade{topic:t,..} if t==topic)).count(),1);
        finish(g);
        assert!(g.dialogue.is_none());
        assert_eq!(explicit_exit(g), Ok(true));
    }
}
