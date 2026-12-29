use super::*;
use fnv_game::runner;
use serde_json::{json, Value};

fn simulate(data: &GameData, forms: &FormStore, refs: &RefTable, actions: Value) -> Value {
    let input = runner::parse_input_value(&json!({
        "format": "fnv.script.actions/1",
        "actions": actions,
    }))
    .unwrap();
    let trace = runner::run(data, forms, refs, &input).unwrap();
    for step in trace["steps"].as_array().unwrap() {
        assert!(step.get("error").is_none(), "{step}");
    }
    trace
}

#[test]
fn placed_hit_runs_template_death_and_opens_corpse() {
    let names = TrialNames {
        quest: "HarborWatch",
        tmpl_crea: "GuardPattern",
        picked_crea: "DockHound",
        lvlc_both: "WharfList",
        lvlc_tname_only: "PierList",
        faction: "Patrol",
        package: "Watch",
        cell: "Harbor",
    };
    let bytes = build_trial_plugin_bytes(true, &names, 1, 0);
    let plugin = Plugin::parse(&bytes, "Harbor.esm".into()).unwrap();
    let (data, forms, refs) = build_world(&[plugin], true);
    let target = "0x00002051";
    let trace = simulate(
        &data,
        &forms,
        &refs,
        json!([
            {"op":"move_player","to":target},
            {"op":"hit","target":target,"damage":500.0,"label":"impact"},
            {"op":"wait_frames","frames":120},
            {"op":"get_quest","quest":"HarborWatch","fields":["stage"],"label":"quest"},
            {"op":"player_activate","target":target}
        ]),
    );
    let obs = &trace["observations"];
    assert_eq!(obs[0]["died"], true, "{obs}");
    assert_eq!(obs[1]["stage"], 80);
    assert!(trace["events"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e["outcome"]["result"] == "opened_container" && e["reference"] == target));
}

fn sample(tes4: bool) -> Vec<u8> {
    build_trial_plugin_bytes(
        tes4,
        &TrialNames {
            quest: "Rivage",
            tmpl_crea: "ModeleDuPort",
            picked_crea: "Chien",
            lvlc_both: "ListeEst",
            lvlc_tname_only: "ListeOuest",
            faction: "Garde",
            package: "Ronde",
            cell: "Quai",
        },
        1,
        0,
    )
}

fn attack(target: &str) -> Value {
    json!({"op":"hit","target":target,"damage":500.0,"label":"strike"})
}

#[test]
fn translated_shifted_reference_survives_roundtrip_without_replaying_death() {
    let first = plugin_header(true, &[]);
    let bytes = sample(true);
    let (data, forms, refs) = build_world(
        &[
            Plugin::parse(&first, "First.esm".into()).unwrap(),
            Plugin::parse(&bytes, "Rivage.esp".into()).unwrap(),
        ],
        true,
    );
    let t = "0x01002051";
    let trace = simulate(
        &data,
        &forms,
        &refs,
        json!([
            {"op":"move_player","to":t},
            {"op":"save_load","label":"before"},
            attack(t),{"op":"wait_frames","frames":120},
            {"op":"save_load","label":"after"},
            {"op":"get_ref","of":t,"label":"corpse"},
            {"op":"get_ref","of":"0x01002050","label":"other"},
            {"op":"player_activate","target":t},
            {"op":"take_all"},
            {"op":"wait_frames","frames":60}
        ]),
    );
    let obs = &trace["observations"];
    assert_eq!(obs[1]["died"], true, "{obs}");
    assert_eq!(obs[3]["dead"], true);
    assert_eq!(obs[4]["dead"], false);
    assert_eq!(
        trace["events"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["kind"] == "stage_set" && e["stage"] == 80)
            .count(),
        1
    );
}

#[test]
fn winning_list_must_produce_a_real_spawn_even_with_valid_tnam() {
    let base = sample(true);
    for (chance, entries) in [
        (100, vec![(1, 0x2021, 1)]),
        (0, vec![]),
        (0, vec![(50, 0x2021, 1)]),
        (0, vec![(1, 0x2031, 1)]),
        (0, vec![(1, 0x7aaa, 1)]),
        (0, vec![(1, 0x2030, 1)]),
    ] {
        let mut patch = plugin_header(true, &["Rivage.esm"]);
        patch.extend(grup_top(
            b"LVLC",
            &lvlc_rec_with_chance(
                0x2031,
                "Revised",
                chance,
                None,
                Some(0x2020),
                &entries,
                true,
            ),
            true,
        ));
        let (data, forms, refs) = build_world(
            &[
                Plugin::parse(&base, "Rivage.esm".into()).unwrap(),
                Plugin::parse(&patch, "Revised.esp".into()).unwrap(),
            ],
            true,
        );
        let t = "0x00002051";
        let trace = simulate(
            &data,
            &forms,
            &refs,
            json!([attack(t),{"op":"get_ref","of":t,"label":"state"}]),
        );
        let obs = &trace["observations"];
        let nested = entries.first().is_some_and(|e| e.1 == 0x2030);
        assert_eq!(obs[0].get("health").is_some(), nested, "{entries:?} {obs}");
        assert_eq!(obs[1]["dead"], nested, "{entries:?} {obs}");
        if !nested {
            assert_eq!(obs[0]["ran"], false);
        }
    }
}

#[test]
fn fallout_list_keeps_object_dispatch() {
    let bytes = sample(false);
    let (data, forms, refs) = build_world(
        &[Plugin::parse(&bytes, "FalloutNV.esm".into()).unwrap()],
        false,
    );
    let trace = simulate(&data, &forms, &refs, json!([attack("0x00002051")]));
    assert_eq!(trace["observations"][0]["ran"], false);
}

#[test]
fn disabled_and_deleted_spawns_are_not_hit() {
    let bytes = sample(true);
    let (data, forms, refs) =
        build_world(&[Plugin::parse(&bytes, "Rivage.esm".into()).unwrap()], true);
    let t = "0x00002051";
    let input = runner::parse_input_value(&json!({"format":"fnv.script.actions/1",
        "given":[{"kind":"disabled","of":t,"disabled":true},{"kind":"ref","ref":"0x00002050","deleted":true}],
        "actions":[attack(t),{"op":"get_ref","of":t,"label":"state"},attack("0x00002050")]}))
    .unwrap();
    let trace = runner::run(&data, &forms, &refs, &input).unwrap();
    let obs = &trace["observations"];
    assert_eq!(obs[0]["ran"], false);
    assert!(trace["given_errors"].as_array().unwrap().is_empty());
    assert_eq!(obs[2]["ran"], false);
    assert_eq!(obs[1]["disabled"], true);
    assert_eq!(obs[1]["dead"], false);
}

#[test]
fn installed_leveled_creature_hit_loot_and_reload() {
    let Some(root) = std::env::var_os("NVF_OBLIVION_DATA") else {
        return;
    };
    let dir = Path::new(&root);
    let esm = if dir.join("Data").is_dir() {
        dir.join("Data")
    } else {
        dir.to_path_buf()
    }
    .join("Oblivion.esm");
    let plugin = Plugin::open(esm).unwrap();
    let (data, forms, refs) = build_world(&[plugin], true);
    let t = "SQ09SlaughterfishTarget01";
    let trace = simulate(
        &data,
        &forms,
        &refs,
        json!([
            {"op":"move_player","to":"AelwinMerowaldRef"},
            {"op":"talk","actor":"AelwinMerowaldRef","topic":"SQ09Scales"},
            {"op":"wait_talk","max_frames":5000},{"op":"end_talk"},
            {"op":"move_player","to":t},{"op":"hit","target":t,"damage":1.0,"label":"first"},
            {"op":"save_load","label":"wounded"},attack(t),
            {"op":"wait_frames","frames":150},{"op":"player_activate","target":t},{"op":"take_all"},
            {"op":"save_load","label":"looted"},{"op":"wait_frames","frames":400},
            {"op":"player_activate","target":t},{"op":"take_all"},
            {"op":"get_item_count","of":"player","item":"SQ09SlaughterfishScales","label":"scales"},
            {"op":"get_quest","quest":"SQ09","fields":["stage"],"label":"progress"}
        ]),
    );
    let obs = &trace["observations"];
    assert_eq!(obs[0]["died"], false, "{obs}");
    assert_eq!(obs[2]["died"], true, "{obs}");
    assert_eq!(obs[4]["count"], 1, "{obs}");
    assert_eq!(obs[5]["stage"], 15, "{obs}");

    // The installed prerequisite starts the job. Its offer enables all three
    // placements. Only the plugin's death scripts may advance the counter.
    let mut input = runner::parse_input_value(&json!({
        "format":"fnv.script.actions/1",
        "given":[{"kind":"quest","quest":"MS16","stage":100,"completed":true,"done":[100]},
                 {"kind":"quest","quest":"MS16A","running":true,"stage":0}],
        "actions":[
          {"op":"move_player","to":"GuilbertJemaneRef"},
          {"op":"talk","actor":"GuilbertJemaneRef","topic":"WeatherleahTopic"},
          {"op":"choose","topic":"MS16Choice1A","max_frames":5000},
          {"op":"wait_talk","max_frames":5000},{"op":"end_talk"},
          {"op":"move_player","to":"WeatherleahExteriorMarker"},{"op":"wait_frames","frames":400}
        ]
    }))
    .unwrap();
    for target in ["MS16Ogre01Ref", "MS16Ogre02Ref", "MS16Ogre03Ref"] {
        for action in [
            json!({"op":"move_player","to":target}),
            attack(target),
            json!({"op":"wait_frames","frames":150}),
        ] {
            input
                .actions
                .push(runner::parse_action_value(&action).unwrap());
        }
    }
    for action in [
        json!({"op":"wait_frames","frames":400}),
        json!({"op":"get_quest","quest":"MS16A","fields":["stage"],"label":"progress"}),
        json!({"op":"move_player","to":"MS48DremoraSigilKeeperRef"}),
        attack("MS48DremoraSigilKeeperRef"),
        json!({"op":"get_var","of":"MS16A","var":"OgresDead","label":"deaths"}),
    ] {
        input
            .actions
            .push(runner::parse_action_value(&action).unwrap());
    }
    let trace = runner::run(&data, &forms, &refs, &input).unwrap();
    assert!(trace["given_errors"].as_array().unwrap().is_empty());
    for step in trace["steps"].as_array().unwrap() {
        assert!(step.get("error").is_none(), "{step}");
    }
    let obs = &trace["observations"];
    for i in [0, 1, 2, 4] {
        assert_eq!(obs[i]["died"], true, "{obs}");
    }
    assert_eq!(obs[3]["stage"], 40, "{obs}");
    // The installed template counts each death once in GameMode.
    assert_eq!(obs[5]["value"], 3.0, "{obs}");
}

#[test]
fn independent_npc_list_and_static_object_route_separately() {
    let mut bytes = plugin_header(true, &[]);
    let script = compile_scpt(
        0x7715,
        "PorterDeath",
        "scn PorterDeath\nshort deaths\nBegin OnDeath\n set deaths to deaths + 1\nEnd\n",
        &FunctionTable::builtin().unwrap(),
        &MiniEnv {
            forms: HashMap::new(),
            vars: HashMap::new(),
        },
        true,
    );
    bytes.extend(grup_top(b"SCPT", &script, true));
    let actor = actor_rec(
        b"NPC_",
        0x7711,
        "Porter",
        Some(0x7715),
        None,
        (5, 10, 10, 0),
        None,
        "porter.nif",
        2,
        true,
    );
    bytes.extend(grup_top(b"NPC_", &actor, true));
    let list = rec(
        b"LVLN",
        0x7712,
        0,
        &sub(b"LVLO", &lvlo_entry(1, 0x7711, 1)),
        true,
    );
    bytes.extend(grup_top(b"LVLN", &list, true));
    bytes.extend(grup_top(
        b"STAT",
        &rec(b"STAT", 0x7713, 0, &sub(b"EDID", &cstr("Post")), true),
        true,
    ));
    bytes.extend(cell_group(
        0x7714,
        "Depot",
        &[
            placed_actor(b"ACHR", 0x7721, 0x7712, [0.; 3], true),
            placed_actor(b"REFR", 0x7722, 0x7713, [90., 0., 0.], true),
        ],
        true,
    ));
    let plugin = Plugin::parse(&bytes, "Depot.esm".into()).unwrap();
    let (data, forms, refs) = build_world(&[plugin], true);
    let trace = simulate(
        &data,
        &forms,
        &refs,
        json!([attack("0x00007721"), attack("0x00007722"),
          {"op":"wait_frames","frames":120},attack("0x00007721"),
          {"op":"wait_frames","frames":120},
          {"op":"get_var","of":"0x00007721","var":"deaths","label":"deaths"}]),
    );
    let obs = &trace["observations"];
    assert_eq!(obs[0]["died"], true, "{obs}");
    assert_eq!(obs[3]["value"], 1.0, "{obs}");
    assert_eq!(obs[1]["ran"], false);
}

#[test]
fn corpse_101a_shifted_leveled_body_owns_the_deposit() {
    // The second plugin's player records are shifted too. The first
    // master supplies the real player and its starting inventory.
    let mut first = plugin_header(true, &[]);
    first.extend(grup_top(b"NPC_", &rec(b"NPC_", FormId::PLAYER_BASE.0, 0, &sub(b"EDID", &cstr("Player")), true), true));
    let player = placed_actor(b"ACHR", FormId::PLAYER_REF.0, FormId::PLAYER_BASE.0, [0.; 3], true);
    first.extend(cell_group(0x970, "Start", &[player], true));
    let mut bytes = sample(true);
    bytes.extend(grup_top(b"MISC", &rec(b"MISC", 0x7733, 0, &sub(b"FULL", &cstr("Badge")), true), true));
    let (data, forms, refs) = build_world(
        &[
            Plugin::parse(&first, "First.esm".into()).unwrap(),
            Plugin::parse(&bytes, "Rivage.esp".into()).unwrap(),
        ],
        true,
    );
    let target = "0x01002051";
    let item = "0x01007733";
    let input = runner::parse_input_value(&json!({
        "format":runner::ACTIONS_FORMAT, "given":[{"kind":"item_count","of":"player","item":item,"count":1}],
        "actions":[{"op":"move_player","to":target},attack(target),{"op":"wait_frames","frames":120},
            {"op":"player_activate","target":target},{"op":"put_item","item":item},{"op":"save_load"},
            {"op":"get_item_count","of":target,"item":item,"label":"held"}]
    })).unwrap();
    let trace = runner::run(&data,&forms,&refs,&input).unwrap();
    assert_eq!(trace["given_errors"],json!([]));
    assert!(trace["steps"].as_array().unwrap().iter().all(|s|s.get("error").is_none()),"{}",trace["steps"]);
    assert_eq!(trace["observations"].as_array().unwrap().last().unwrap()["count"],1);
}
