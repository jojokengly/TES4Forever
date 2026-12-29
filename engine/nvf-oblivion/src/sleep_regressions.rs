use super::{cstr, glob_rec, scpt_rec, sub, tes4_grup, tes4_plugin, tes4_rec, SynthCompileEnv};
use fnv_sim::FormId;
#[test]
fn t25_installed_sleep() {
    let Ok(root) = std::env::var("NVF_OBLIVION_DATA") else {
        return;
    };
    let plugins =
        [fnv_esm::Plugin::open(&std::path::Path::new(&root).join("Data/Oblivion.esm")).unwrap()];
    let mut script = nvf_play::script::ScriptState::over_plugins(&plugins);
    let g = &mut script.rt.as_mut().unwrap().game;
    g.new_game();
    let data = g.data;
    let actor = g.world.placed.by_edid("LucienLachanceMurderRef").unwrap();
    let cell = FormId(609349);
    g.world.get(FormId::PLAYER_REF).unwrap().cell = Some(cell);
    g.set_loaded([cell].into_iter().collect());
    let q = data.edids["dark01knife"];
    // Reproduce the precondition through the running crime monitor.
    g.player.murderer = true;
    for _ in 0..600 {
        g.tick();
        if g.quest_state(q).running && g.world.is_enabled(actor).unwrap() {
            break;
        }
    }
    assert!(g.quest_state(q).running && g.world.is_enabled(actor).unwrap());
    let holding = g.cell_of(actor);
    assert_ne!(holding, Some(cell));
    for sleep in [false, true] {
        let g = &mut script.rt.as_mut().unwrap().game;
        g.open_menu(fnv_game::game::menus::SLEEP_WAIT);
        g.begin_rest(sleep, 1);
        g.world.advance_hours(1.).unwrap();
        nvf_play::aid::hour_passed(script.rt.as_mut().unwrap(), sleep, 1);
        let g = &mut script.rt.as_mut().unwrap().game;
        assert_eq!(g.cell_of(actor), if sleep { Some(cell) } else { holding });
        assert_eq!(
            g.rest
                .take_requests()
                .contains(&fnv_game::rest::RestRequest::Wake),
            sleep
        );
        g.rest.end();
        g.close_menu();
        assert!(!g.rest.sleeping());
    }
}

#[test]
fn t25_hour_observes_only_active_winning_sleep_scripts() {
    for (id, title, suppress) in [
        (710u32, "Nap", false),
        (2010, "Sieste", false),
        (3110, "Pause", true),
    ] {
        let count = FormId(id + 1);
        let table = fnv_script::FunctionTable::builtin().unwrap();
        let env = SynthCompileEnv(vec![("Visits".into(), count.0, *b"GLOB")]);
        let trigger=scpt_rec(id+2,"ClockWatch",
            "scn ClockWatch\nBegin MenuMode 1012\nif IsPCSleeping == 1\nset Visits to Visits + 1\nWakeUpPC\nendif\nEnd\n",
            &table,&env);
        let quest = |attach: bool| {
            let mut body = [
                sub(b"EDID", &cstr(title)),
                sub(b"FULL", &cstr(title)),
                sub(b"DATA", &[0, 10]),
            ]
            .concat();
            if attach {
                body.extend(sub(b"SCRI", &(id + 2).to_le_bytes()));
            }
            tes4_rec(b"QUST", id, &body)
        };
        let mut plugins = vec![tes4_plugin(
            "Time.esm",
            &[
                (b"GLOB", glob_rec(count.0, "Visits")),
                (b"SCPT", trigger),
                (b"QUST", quest(true)),
            ],
        )];
        if suppress {
            let mut bytes = tes4_rec(
                b"TES4",
                0,
                &[
                    sub(b"HEDR", &[0; 12]),
                    sub(b"MAST", b"Time.esm\0"),
                    sub(b"DATA", &[0; 8]),
                ]
                .concat(),
            );
            bytes.extend(tes4_grup(*b"QUST", 0, &quest(false)));
            plugins.push(fnv_esm::Plugin::parse(&bytes, "Changes.esp".into()).unwrap());
        }
        let mut state = nvf_play::script::ScriptState::over_plugins(&plugins);
        let g = &mut state.rt.as_mut().unwrap().game;
        assert!(g.start_quest(FormId(id)));
        assert_eq!(g.data.quests[&FormId(id)].script.is_none(), suppress);
        let mut visits = 0.;
        for sleep in [false, true, true] {
            g.open_menu(fnv_game::game::menus::SLEEP_WAIT);
            g.begin_rest(sleep, 1);
            g.run_quests_for_waited_hour(120.);
            if sleep && !suppress {
                visits += 1.;
            }
            assert_eq!(g.world.global(count).unwrap(), visits, "{title}");
            assert_eq!(
                g.rest.take_requests().len(),
                usize::from(sleep && !suppress)
            );
            g.rest.end();
            g.close_menu();
            g.run_quests_for_waited_hour(120.);
            assert_eq!(g.world.global(count).unwrap(), visits);
        }
    }
}
