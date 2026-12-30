use super::*;
#[test]
fn t63_installed_topics() {
    let Ok(root) = std::env::var("NVF_OBLIVION_DATA") else {
        return;
    };
    let plugins =
        [fnv_esm::Plugin::open(&std::path::Path::new(&root).join("Data/Oblivion.esm")).unwrap()];
    let mut state = nvf_play::script::ScriptState::over_plugins(&plugins);
    let g = &mut state.rt.as_mut().unwrap().game;
    g.new_game();
    let data = g.data;
    let actor = g.world.placed.by_edid("VolanaroRef").unwrap();
    let giver = g.world.placed.by_edid("JeanneFrasoricRef").unwrap();
    let q = data.edids["mg06bruma"];
    let player = FormId::PLAYER_REF;
    let topic = data.edids["jskartopic"];
    g.extra
        .entry(player)
        .or_default()
        .factions
        .insert(data.edids["magesguild"], 0);
    let cell = g.cell_of(giver).unwrap();
    g.world.get(player).unwrap().cell = Some(cell);
    g.set_loaded([cell].into_iter().collect());
    g.start_quest(q);

    g.player.topics.insert(data.edids["recommendation"]);
    g.player.oblivion.as_mut().unwrap().skills[OblivionSkill::Speechcraft.index()] = 5;
    g.start_dialogue(giver, None).unwrap();
    finish(g);
    select(g, "recommendation");
    assert!(g.player.topics.contains(&topic));
    assert_eq!(g.quest_state(q).stage(), 0);
    select(g, "jskartopic");
    g.end_dialogue();
    assert_eq!(g.quest_state(q).stage(), 10);
    let snapshot = cold_topics(g, &["Oblivion.esm"], &["Oblivion.esm"]);
    let world = fnv_sim::World::restore(g.world.forms, g.world.placed, &snapshot.sim).unwrap();
    let mut cold = Game::restore(g.data, world, g.cfg, &snapshot).unwrap();
    cold.set_loaded([cell].into_iter().collect());
    assert!(cold.player.topics.contains(&topic));
    let _ = cold.world.advance_to_hour(22.47);
    cold.cfg.frame_seconds = 0.1;
    cold.cfg.answer_ok_boxes = true;
    for _ in 0..120 {
        cold.tick();
    }
    cold.start_dialogue(giver, None).unwrap();
    finish(&mut cold);
    select(&mut cold, "recommendation");
    assert!(!cold
        .visible_dialogue_choices()
        .any(|(_, c)| c.topic == topic));
    cold.end_dialogue();
    cold.start_dialogue(actor, None).unwrap();
    finish(&mut cold);
    assert!(cold
        .visible_dialogue_choices()
        .any(|(_, c)| c.topic == topic));
}

fn cold_topics(
    g: &Game<'static>,
    saved: &[&str],
    current: &[&str],
) -> fnv_game::game::GameSnapshot {
    use fnv_save::{EngineSnapshot, PluginEntry, SaveBody, SaveGameKind, SaveHeader, SaveKind};
    let entries = |names: &[&str]| {
        names
            .iter()
            .map(|n| PluginEntry {
                name: n.to_string(),
                size: 0,
            })
            .collect::<Vec<_>>()
    };
    let mut header = SaveHeader::new(SaveKind::Manual).with_game_kind(SaveGameKind::Oblivion);
    header.plugins = entries(saved);
    let body = SaveBody::new(g.checked_snapshot().unwrap(), EngineSnapshot::new())
        .with_game_kind(SaveGameKind::Oblivion);
    let bytes = fnv_game::snapshot_serde::save_body_to_vec(&body).unwrap();
    let path = std::env::temp_dir().join(format!(
        "topic-{}-{}.nvfsave",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fnv_save::write(&path, &header, &[], &bytes, false).unwrap();
    let loaded = nvf_play::save::read_for_load(&path, &entries(current));
    std::fs::remove_file(path).unwrap();
    loaded.unwrap().1.game
}

#[test]
fn t63_result_scripts_and_topic_links_across_cold_saves() {
    let table = fnv_script::FunctionTable::load(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../schemas/script/functions.json"),
    )
    .unwrap();
    for (id, label, patch) in [
        (5000u32, "Letter", false),
        (9000, "Lettre", false),
        (9000, "Lettre", true),
    ] {
        let q = id + 2;
        let env = super::super::SynthCompileEnv(vec![
            ("Visit".into(), q, *b"QUST"),
            ("Secret".into(), id + 6, *b"DIAL"),
            ("Notice".into(), id + 7, *b"DIAL"),
        ]);
        let result = |src: &str| {
            let scpt = super::super::scpt_rec(1, "Embedded", src, &table, &env);
            scpt[20 + sub(b"EDID", &cstr("Embedded")).len()..].to_vec()
        };
        let mut plugins = visit_plugins(id, label, patch, 0.);
        let mut records = vec![];
        for (n, key) in [(5, "Common"), (7, "Notice"), (8, "Link"), (9, "Reply")] {
            let topic = id + n;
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
            let mut trdt = [0; 16];
            trdt[12] = 1;
            let mut info = [
                sub(b"DATA", &[0; 3]),
                sub(b"QSTI", &q.to_le_bytes()),
                sub(b"TRDT", &trdt),
                sub(b"NAM1", b"Hi.\0"),
            ]
            .concat();
            if n == 5 {
                info.extend(sub(b"NAME", &(id + 8).to_le_bytes()));
                info.extend(sub(b"TCLT", &(id + 9).to_le_bytes()));
                info.extend(result(
                    "AddTopic Secret\nAddTopic Secret\nSetStage Visit 10\n",
                ));
            }
            records.extend(tes4_grup(
                topic.to_le_bytes(),
                7,
                &tes4_rec(b"INFO", topic + 10, &info),
            ));
        }
        let quest = tes4_rec(
            b"QUST",
            q,
            &[
                sub(b"EDID", b"Visit\0"),
                sub(b"DATA", &[0, 10]),
                sub(b"INDX", &10u16.to_le_bytes()),
                sub(b"QSDT", &[0]),
                result("AddTopic Notice\n"),
            ]
            .concat(),
        );
        let mut header = tes4_header()[20..].to_vec();
        header.extend(sub(b"MAST", b"Visit.esm\0"));
        header.extend(sub(b"DATA", &[0; 8]));
        plugins.insert(
            1,
            fnv_esm::Plugin::parse(
                &[
                    tes4_rec(b"TES4", 0, &header),
                    tes4_grup(*b"QUST", 0, &quest),
                    tes4_grup(*b"DIAL", 0, &records),
                ]
                .concat(),
                "Lesson.esp".into(),
            )
            .unwrap(),
        );
        let mut state = ScriptState::over_plugins(&plugins);
        let g = &mut state.rt.as_mut().unwrap().game;
        g.new_game();
        let loaded = [FormId(id + 1)].into_iter().collect();
        g.set_loaded(loaded);
        g.start_quest(FormId(q));
        g.player.topics.insert(FormId(id + 5));
        g.start_dialogue(FormId(id), None).unwrap();
        finish(g);
        select(g, "common");
        g.end_dialogue();
        assert_eq!(g.quest_state(FormId(q)).stage(), if patch { 0 } else { 10 });
        let check = |g: &mut Game<'static>| {
            g.start_dialogue(FormId(id), None).unwrap();
            finish(g);
            for n in 6..=9 {
                let topic = FormId(id + n);
                let learned = !patch && n != 9;
                assert_eq!(
                    g.player.topics.iter().filter(|&&t| t == topic).count(),
                    usize::from(learned),
                    "topic {n}"
                );
                assert_eq!(
                    g.visible_dialogue_choices().any(|(_, c)| c.topic == topic),
                    learned,
                    "visible {n}"
                );
            }
            g.end_dialogue();
        };
        check(g);
        let names = if patch {
            vec!["Visit.esm", "Lesson.esp", "Change.esp"]
        } else {
            vec!["Visit.esm", "Lesson.esp"]
        };
        let snap = cold_topics(g, &names, &names);
        let world = fnv_sim::World::restore(g.world.forms, g.world.placed, &snap.sim).unwrap();
        let mut cold = Game::restore(g.data, world, g.cfg, &snap).unwrap();
        cold.set_loaded([FormId(id + 1)].into_iter().collect());
        check(&mut cold);
        let mut old = fnv_game::snapshot_serde::snapshot_to_value(&snap).unwrap();
        old["player"]
            .as_object_mut()
            .unwrap()
            .remove("topics")
            .unwrap();
        assert!(fnv_game::snapshot_serde::snapshot_from_value(&old)
            .unwrap()
            .player
            .topics
            .is_empty());
        if !patch {
            let shifted = cold_topics(g, &names, &["Earlier.esm", "Visit.esm", "Lesson.esp"]);
            assert!(shifted
                .player
                .topics
                .contains(&FormId((1 << 24) | (id + 6))));
        }
    }
}

#[path = "../dialogue_admission_tests.rs"]
mod admission;

#[path = "t151d2_tests.rs"]
mod t151d2_tests;
