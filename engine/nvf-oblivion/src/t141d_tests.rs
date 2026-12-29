use super::*;
use fnv_game::trace::EventKind;

#[test]
fn t141d_installed_repeat_stage() {
    let Some(root) = std::env::var_os("NVF_OBLIVION_DATA") else {
        return;
    };
    let plugins = [Plugin::open(&crate::test_fixtures::data_dir(&root).join("Oblivion.esm")).unwrap()];
    let mut state = ScriptState::over_plugins(&plugins);
    let rt = state.rt.as_mut().unwrap();
    let q = FormId(0x1e868);
    assert!(rt.game.data.quests[&q].repeated_stages());
    let script = rt.game.data.quests[&q].script.unwrap();
    let guild = rt.game.data.by_edid("ThievesGuild").unwrap();
    rt.game
        .extra
        .entry(FormId::PLAYER_REF)
        .or_default()
        .factions
        .insert(guild, 1);
    rt.game.start_quest(q);
    rt.game.oblivion_scripts.faction_attack.insert(guild, 1);
    for tick in 0..6 {
        assert!(rt.game.run_event(
            InstKey::Quest { quest: q },
            script,
            fnv_game::game::event::GAME_MODE,
            None,
            fnv_game::game::RunCtx {
                quest: Some(q),
                ..Default::default()
            },
        ));
        if tick == 0 {
            let entry = rt.game.front_box().unwrap().quest_update.as_ref().unwrap();
            assert_eq!((entry.quest, entry.stage), (q, 20));
            assert!(rt.answer(Some(0)));
            rt.finish_answer();
        }
    }
    let g = &mut rt.game;
    let sets = g.events.iter().filter(|e| {
        matches!(&e.kind, EventKind::StageSet { quest, stage: 20, entries }
            if *quest == q && entries == &[0])
    });
    assert_eq!(sets.count(), 6);
    assert_eq!(g.oblivion_scripts.quest_updates.len(), 1);
    assert!(
        g.front_box().is_none(),
        "duplicate stage reopened the modal ({} queued)",
        g.queued.len()
    );
    reload(g);
    assert!(g.set_stage(q, 20));
    assert!(g.front_box().is_none());
}

fn quest_plugin(tes4: bool, id: u32, repeat: bool, patch: bool) -> Plugin {
    let mut bytes = header(tes4, if patch { &["First.esm"] } else { &[] });
    let counter = id + 1;
    if !patch {
        bytes.extend(grup_top(
            b"GLOB",
            &glob_rec(counter, "Tally", 0., tes4),
            tes4,
        ));
    }
    let mut env = MapEnv::new();
    env.add_form("Tally", counter, *b"GLOB");
    let code = compile(
        "set Tally to Tally + 1\n",
        &FunctionTable::builtin().unwrap(),
        &env,
        None,
    );
    assert!(code.errors().next().is_none());
    let mut data = vec![if repeat { 8 } else { 0 }, 30];
    if !tes4 {
        data.resize(8, 0);
    }
    let mut body = sub(b"EDID", b"TestLedger\0");
    body.extend(sub(b"DATA", &data));
    for stage in [12u16, 33] {
        body.extend(sub(b"INDX", &stage.to_le_bytes()));
        body.extend(sub(b"QSDT", &[0]));
        body.extend(sub(b"CNAM", b"Premiere piste\0"));
        let mut h = [0u8; 20];
        h[4..8].copy_from_slice(&(code.refs.len() as u32).to_le_bytes());
        h[8..12].copy_from_slice(&(code.bytes.len() as u32).to_le_bytes());
        h[18] = u8::from(!tes4);
        body.extend(sub(b"SCHR", &h));
        body.extend(sub(b"SCDA", &code.bytes));
        body.extend(sub(b"SCRO", &counter.to_le_bytes()));
        if patch {
            body.extend(sub(b"QSDT", &[0]));
            body.extend(sub(b"CNAM", b"Autre piste\0"));
        }
    }
    bytes.extend(grup_top(b"QUST", &rec(b"QUST", id, &body, tes4), tes4));
    Plugin::parse(
        &bytes,
        if patch { "Second.esp" } else { "First.esm" }.into(),
    )
    .unwrap()
}

#[test]
fn t141d_stage_result_and_notification_are_independent() {
    for (tes4, id, repeat) in [
        (true, 0x2345, false),
        (false, 0x3456, true),
        (true, 0x4567, true),
    ] {
        let mut state = ScriptState::over_plugins(&[quest_plugin(tes4, id, repeat, false)]);
        let g = &mut state.rt.as_mut().unwrap().game;
        assert_eq!(g.is_oblivion(), tes4);
        let q = FormId(id);
        assert!(!g.set_stage(q, 99));
        assert!(g.set_stage(q, 12));
        assert_eq!(g.set_stage(q, 12), repeat);
        assert_eq!(
            g.world.global(FormId(id + 1)).unwrap(),
            if repeat { 2. } else { 1. }
        );
        assert_eq!(g.queued.len(), usize::from(tes4));
        assert!(g.set_stage(q, 33));
        assert_eq!(g.queued.len(), if tes4 { 2 } else { 0 });
    }
}

#[test]
fn t141d_new_winning_entry_not_suppressed() {
    let id = 0x5321;
    let q = FormId(id);
    let mut state = ScriptState::over_plugins(&[quest_plugin(true, id, true, false)]);
    let g = &mut state.rt.as_mut().unwrap().game;
    g.ui.quest_messages_off = true;
    assert!(g.set_stage(q, 12));
    assert!(g.queued.is_empty());
    let snap = g.snapshot();
    let mut state = ScriptState::over_plugins(&[
        quest_plugin(true, id, true, false),
        quest_plugin(true, id, true, true),
    ]);
    let g = &mut state.rt.as_mut().unwrap().game;
    let world = World::restore(g.world.forms, g.world.placed, &snap.sim).unwrap();
    *g = Game::restore(g.data, world, Default::default(), &snap).unwrap();
    g.ui.quest_messages_off = false;
    assert!(g.set_stage(q, 12));
    assert_eq!(g.oblivion_scripts.quest_updates.len(), 2);
    assert_eq!(g.queued.len(), 1);
    assert_eq!(
        g.front_box().unwrap().quest_update.as_ref().unwrap().log,
        "Autre piste"
    );
    g.close_menu();
    g.cfg.modal_message_boxes = false;
    let before = g.oblivion_scripts.messages.len();
    assert!(g.set_stage(q, 12));
    assert_eq!(g.oblivion_scripts.messages.len(), before);
    assert!(g.set_stage(q, 33));
    assert_eq!(g.oblivion_scripts.messages.len(), before + 2);
}

#[test]
fn t141d_reset_rearms_one_notification() {
    let q = FormId(0x7123);
    let mut state = ScriptState::over_plugins(&[quest_plugin(true, q.0, true, false)]);
    let g = &mut state.rt.as_mut().unwrap().game;
    assert!(g.set_stage(q, 12));
    g.close_menu();
    g.run_query(
        "Begin Function { }\nResetQuest TestLedger\nEnd\n",
        Default::default(),
    )
    .unwrap();
    assert!(!g.quest_state(q).stages_done.contains(&12));
    assert!(g.set_stage(q, 12));
    assert!(g.set_stage(q, 12));
    assert_eq!(g.queued.len(), 1);
    assert_eq!(g.oblivion_scripts.quest_updates.len(), 1);
}
