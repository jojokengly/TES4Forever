use super::*;
use fnv_game::{game::event, runner};
use serde_json::{json, Value as Json};

type Fixture = (GameData, FormStore, RefTable);
fn play(f: &Fixture, given: Json, actions: Json, report: Json) -> Json {
    let input = runner::parse_input_value(
        &json!({"format":runner::ACTIONS_FORMAT,"given":given,"actions":actions,"report":report}),
    )
    .unwrap();
    let t = runner::run(&f.0, &f.1, &f.2, &input).unwrap();
    assert_eq!(t["given_errors"], json!([]));
    t
}
fn count(item: &str) -> Json {
    json!({"op":"get_item_count","of":"player","item":item,"label":"units"})
}
fn units(t: &Json) -> Vec<i64> {
    t["observations"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|o| o["label"] == "units")
        .map(|o| o["count"].as_i64().unwrap())
        .collect()
}
fn drop_action(item: &str, n: u16) -> Json {
    json!({"op":"drop_item","item":item,"count":n})
}
fn fixture(b: u32, name: &str, protected: bool) -> Fixture {
    let mut raw = tes4_header_with_masters(true, 12, &[]);
    raw.extend(player_groups(true).concat());
    let script = build_event_setstage_scda(event::ON_DROP, &[], 1, 23);
    raw.extend(grup_top(
        b"SCPT",
        &scpt_rec(b + 6, "Release", &script, &[b + 5], 0, true),
        true,
    ));
    raw.extend(grup_top(
        b"QUST",
        &rec(
            b"QUST",
            b + 5,
            0,
            &[
                sub(b"EDID", b"Signal\0"),
                sub(b"INDX", &23i16.to_le_bytes()),
                sub(b"QSDT", &[0]),
            ]
            .concat(),
            true,
        ),
        true,
    ));
    let token = |flags| {
        grup_top(
            b"MISC",
            &rec(
                b"MISC",
                b + 2,
                flags,
                &[
                    sub(b"EDID", b"Token\0"),
                    sub(b"FULL", name.as_bytes()),
                    sub(b"SCRI", &(b + 6).to_le_bytes()),
                    sub(b"DATA", &[0; 8]),
                ]
                .concat(),
                true,
            ),
            true,
        )
    };
    raw.extend(token(0));
    raw.extend(grup_top(
        b"STAT",
        &rec(b"STAT", b + 4, 0, &sub(b"EDID", b"Stand\0"), true),
        true,
    ));
    raw.extend(headless_ops::placed(b, b + 4, false));
    let mut plugins = vec![Plugin::parse(&raw, "First.esm".into()).unwrap()];
    if protected {
        let mut patch = tes4_header_with_masters(true, 1, &["First.esm"]);
        patch.extend(token(0x400));
        plugins.push(Plugin::parse(&patch, "Patch.esp".into()).unwrap());
    }
    build_from_plugins(true, plugins)
}
fn start(b: u32, yaw: f32) -> Json {
    json!([{"kind":"place","ref":"player","cell":FormId(b+1).to_string(),"pos":[50,30,20],"rot":[0,0,yaw]},
 {"kind":"item_count","of":"player","item":"Token","count":2}])
}
fn drops(t: &Json) -> usize {
    t["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["block"] == "OnDrop")
        .count()
}

#[test]
fn rotated_remapped_stack_persists_and_can_be_picked_up() {
    for (b, name, yaw) in [
        (0x6500u32, "Token\0", 0.),
        (0x8900, "Jeton\0", std::f32::consts::FRAC_PI_2),
    ] {
        let f = fixture(b, name, false);
        let t = play(
            &f,
            start(b, yaw),
            json!([{"op":"save_load"},drop_action("Token",2),count("Token"),{"op":"save_load"},drop_action("Token",1),
   {"op":"get_ref","of":"created:Token","label":"placed"},{"op":"player_activate","target":"created:Token"},count("Token")]),
            json!([]),
        );
        assert!(t["steps"][1]["error"].is_null(), "{}", t["steps"]);
        assert!(t["steps"][4]["error"].is_string());
        assert_eq!(units(&t), [0, 2]);
        assert_eq!(drops(&t), 2);
        let events = t["events"].as_array().unwrap();
        assert!(events
            .iter()
            .any(|e| e["kind"] == "stage_set" && e["stage"] == 23));
        assert!(!events
            .iter()
            .any(|e| matches!(e["kind"].as_str(), Some("call_failed" | "script_error"))));
        let placed = t["observations"]
            .as_array()
            .unwrap()
            .iter()
            .find(|o| o["label"] == "placed")
            .unwrap();
        let [x, y] = fnv_sim::world::player_drop_offset(yaw, 0);
        assert_eq!(placed["cell"], FormId(b + 1).to_string());
        assert_eq!(
            placed["pos"],
            json!([50. + x, 30. + y, 20. + fnv_sim::world::PLAYER_DROP_ABOVE])
        );
    }
}
#[test]
fn protected_absent_invalid_and_short_never_debit() {
    let b = 0x8200;
    for protected in [false, true] {
        let f = fixture(b, "Seal\0", protected);
        assert_eq!(f.1.is_quest_item(FormId(b + 2)), protected);
        let mut ops = vec![
            drop_action("Token", 0),
            drop_action("Token", 3),
            drop_action("Missing", 1),
        ];
        if protected {
            ops.push(drop_action("Token", 1));
        }
        let n = ops.len();
        ops.push(count("Token"));
        let t = play(&f, start(b, 0.), Json::Array(ops), json!([]));
        assert!(t["steps"].as_array().unwrap()[..n]
            .iter()
            .all(|s| s["error"].is_string()));
        assert_eq!(units(&t), [2]);
        assert_eq!(drops(&t), 0);
    }
}
#[test]
fn installed_earned_mace_drop() {
    let Some(root) = std::env::var_os("NVF_OBLIVION_DATA") else {
        return;
    };
    let mut dir = std::path::PathBuf::from(root);
    if dir.join("Data").is_dir() {
        dir.push("Data");
    }
    let f = build_from_plugins(true, vec![Plugin::open(dir.join("Oblivion.esm")).unwrap()]);
    let go = |id: &str| json!({"op":"move_player","to":id});
    let wait = |frames| json!({"op":"wait_frames","frames":frames});
    let talk = |actor: &str, topic: &str| json!({"op":"talk","actor":actor,"topic":topic});
    let dismiss = json!({"op":"dismiss_message_boxes","max":8,"wait_frames":4});
    let listen = json!({"op":"wait_talk","max_frames":6500});
    let end = json!({"op":"end_talk"});
    let item = "0x00026F98";
    let given = json!([{"kind":"menu","menu":1001,"open":false},{"kind":"global","name":"GameHour","value":12},
 {"kind":"item_count","of":"player","item":"0x000228E4","count":1},{"kind":"level","level":20},
 {"kind":"actor_value","of":"player","av":"Personality","value":100},{"kind":"fame_infamy","fame":100,"infamy":0}]);
    let start = json!([go("0x00026F93"),wait(60),dismiss,talk("0x00026F93","0x0002607D"),dismiss,listen,end,
 go("0x00026F92"),{"op":"player_activate","target":"0x00026F92"},{"op":"press_button","button":0},wait(1700),dismiss,count(item),
 go("0x00026F97"),talk("0x00026F97","0x00026092"),dismiss,listen,end,talk("0x00026F97","0x0002608C"),dismiss,listen,end,go("0x00026FBA"),dismiss]);
    for commit in [true, false] {
        let mut ops = start.as_array().unwrap().clone();
        ops.extend([
            if commit {
                drop_action(item, 1)
            } else {
                wait(1)
            },
            count(item),
        ]);
        let report = if commit {
            json!(["created:0x00026F98"])
        } else {
            json!([])
        };
        let t = play(&f, given.clone(), Json::Array(ops), report);
        let errors: Vec<_> = t["steps"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|s| s.get("error").is_some())
            .collect();
        assert!(errors.is_empty(), "{errors:?} {:?}", units(&t));
        assert_eq!(units(&t), [1, i64::from(!commit)]);
        let quest = f.0.by_edid("DAMolagBal").unwrap().to_string();
        let events = t["events"].as_array().unwrap();
        assert!(events
            .iter()
            .any(|e| e["kind"] == "stage_set" && e["quest"] == quest && e["stage"] == 40));
        assert!(!events
            .iter()
            .any(|e| matches!(e["kind"].as_str(), Some("call_failed" | "script_error"))));
        if commit {
            let refs = t["final"]["references"].as_object().unwrap();
            assert_eq!(refs.len(), 1);
            let body = refs.values().next().unwrap();
            let drop_event = t["observations"]
                .as_array()
                .unwrap()
                .iter()
                .find(|o| o["label"] == "drop_item")
                .unwrap();
            assert_eq!(drop_event["created"], json!([refs.keys().next().unwrap()]));
            assert_eq!(body["base"], item);
            assert!(body["cell"].is_string());
            assert_eq!(body["player_drop"], true);
            assert_eq!(body["count"], 1);
        }
    }
}

#[test]
fn no_debit_with_menu_or_runtime_protection() {
    let b = 0x8400;
    let f = fixture(b, "Coin\0", false);
    for condition in ["dead", "menu", "runtime"] {
        let runtime = condition == "runtime";
        let mut given = start(b, 0.);
        let mut ops = vec![];
        if runtime {
            ops.push(json!({"op":"call","line":"SetQuestObject Token 1","label":"protect"}));
        } else if condition == "dead" {
            given
                .as_array_mut()
                .unwrap()
                .push(json!({"kind":"ref","ref":"player","dead":true}));
        } else {
            given
                .as_array_mut()
                .unwrap()
                .push(json!({"kind":"menu","menu":1001,"open":true}));
        }
        let idx = ops.len();
        ops.extend([drop_action("Token", 1), count("Token")]);
        let t = play(&f, given, Json::Array(ops), json!([]));
        if runtime {
            assert!(t["steps"][0]["error"].is_null());
        }
        assert!(t["steps"][idx]["error"].is_string(), "{}", t["steps"]);
        assert_eq!(units(&t), [2]);
        assert_eq!(drops(&t), 0);
    }
}

#[test]
fn sibling_games_keep_live_drop_and_reject_injected_pose() {
    assert!(
        runner::parse_action_value(&json!({"op":"drop_item","item":"Token","pos":[0,0,0]}))
            .is_err()
    );
    assert!(
        runner::parse_action_value(&json!({"op":"drop_item","item":"Token","actor":"npc"}))
            .is_err()
    );
    for names in [
        &["FalloutNV.esm"][..],
        &["Fallout3.esm"][..],
        &["FalloutNV.esm", "Fallout3.esm", "TaleOfTwoWastelands.esm"][..],
    ] {
        let mut order = vec![];
        for (i, name) in names.iter().enumerate() {
            let mut raw = tes4_header_with_masters(false, 10, &names[..i]);
            if i == 0 {
                raw.extend(player_groups(false).concat());
            }
            order.push(Plugin::parse(&raw, (*name).into()).unwrap());
        }
        let f = build_from_plugins(false, order);
        let t = play(&f, json!([]), json!([drop_action("Token", 1)]), json!([]));
        assert_eq!(
            t["steps"][0]["error"],
            "drop_item requires live inventory input"
        );
    }
}

#[test]
fn one_copy_keeps_script_local_through_drop_load_pickup_and_redrop() {
    // Synthetic OnDrop increments a local without requiring a calling ref.
    let b = 0x8100u32;
    let cmd = |op: u16, data: &[u8]| {
        [
            op.to_le_bytes().as_slice(),
            &(data.len() as u16).to_le_bytes(),
            data,
        ]
        .concat()
    };
    let expr = b" f\x01\0 1 +";
    let set = cmd(
        21,
        &[&[b'f', 1, 0][..], &(expr.len() as u16).to_le_bytes(), expr].concat(),
    );
    let code = [
        cmd(29, &[]),
        cmd(
            16,
            &[
                event::ON_DROP.to_le_bytes().as_slice(),
                &(set.len() as u32).to_le_bytes(),
            ]
            .concat(),
        ),
        set,
        cmd(17, &[]),
    ]
    .concat();
    let header: Vec<_> = [0, 0, code.len() as u32, 1, 0]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
    let mut local = [0; 24];
    local[0] = 1;
    let script = [
        sub(b"EDID", b"Counter\0"),
        sub(b"SCHR", &header),
        sub(b"SCDA", &code),
        sub(b"SLSD", &local),
        sub(b"SCVR", b"Times\0"),
    ]
    .concat();
    let item = [
        sub(b"EDID", b"Token\0"),
        sub(b"FULL", b"Object\0"),
        sub(b"SCRI", &(b + 1).to_le_bytes()),
        sub(b"DATA", &[0; 8]),
    ]
    .concat();
    let f = build_single(
        true,
        &[
            grup_top(b"SCPT", &rec(b"SCPT", b + 1, 0, &script, true), true),
            grup_top(b"MISC", &rec(b"MISC", b, 0, &item, true), true),
        ],
    );
    let inspect = json!({"op":"get_var","of":"created:Token","var":"Times","label":"local"});
    let drop_one = json!({"op":"drop_item","item":"Token"});
    let t = play(
        &f,
        json!([{"kind":"place","ref":"player","cell":"0x00000900","pos":[0,0,0]},{"kind":"item_count","of":"player","item":"Token","count":1}]),
        json!([drop_one,{"op":"save_load"},inspect,{"op":"player_activate","target":"created:Token"},{"op":"save_load"},drop_one,inspect]),
        json!([]),
    );
    assert!(
        t["steps"]
            .as_array()
            .unwrap()
            .iter()
            .all(|s| s.get("error").is_none()),
        "{}",
        t["steps"]
    );
    let obs = t["observations"].as_array().unwrap();
    let locals: Vec<_> = obs
        .iter()
        .filter(|o| o["label"] == "local")
        .map(|o| o["value"].as_f64().unwrap())
        .collect();
    assert_eq!(locals, [1., 2.]);
    let ids: Vec<_> = obs.iter().filter_map(|o| o.get("created")).collect();
    assert_eq!(ids.len(), 2);
    assert_ne!(ids[0], ids[1]);
    assert_eq!(drops(&t), 2);
}

#[test]
fn standalone_drop_provider_revalidates_and_restores_without_replay() {
    use fnv_game::ai::headless::{DropGeometry, DropPose, DropRefusal, Navigation};
    use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};
    struct Sample {
        requests: AtomicUsize,
        resets: AtomicUsize,
        refuse: bool,
    }
    impl Navigation for Sample {
        fn grid(&self, _: FormId) -> Option<&fnv_world::pathgrid::PathGrid> { None }
        fn speed(&self, _: &Game<'_>, _: FormId) -> f32 { 0. }
        fn walkable(&self, _: &Game<'_>, _: FormId, _: [f32; 3], _: [f32; 3]) -> bool { false }
        fn contact(&self, _: &Game<'_>, _: FormId, _: FormId) -> bool { false }
        fn drop_geometry(&self) -> Option<&dyn DropGeometry> { Some(self) }
    }
    impl DropGeometry for Sample {
        fn invalidate(&self) { self.resets.fetch_add(1, Ordering::SeqCst); }
        fn settle(&self, g: &Game<'_>, id: FormId) -> Result<DropPose, DropRefusal> {
            self.requests.fetch_add(1, Ordering::SeqCst);
            let s = g.world.peek(id).unwrap();
            assert!(s.player_drop);
            assert_eq!(s.count, 2);
            assert_eq!(s.pos[2], 20. + fnv_sim::world::PLAYER_DROP_ABOVE);
            if self.refuse { return Err(DropRefusal::NoSupport); }
            Ok(DropPose { position: [60., 35., 12.], rotation: [0.25, -0.5, 1.] })
        }
    }
    for (b, name, refuse) in [(0x6500, "Token\0", false), (0x8900, "Jeton\0", true)] {
        let mut f = fixture(b, name, false);
        let provider = Arc::new(Sample { requests: 0.into(), resets: 0.into(), refuse });
        f.0.headless_navigation = Some(provider.clone());
        let mut previous = None;
        for cold in [false, true] {
            let mut ops = vec![drop_action("Token", 2)];
            if cold { ops.push(json!({"op":"save_load"})); }
            ops.push(count("Token"));
            let t = play(&f, start(b, 0.), Json::Array(ops), json!(["created:Token"]));
            assert_eq!(units(&t), [0]);
            assert_eq!(drops(&t), 2);
            let refs = &t["final"]["references"];
            let state = refs.as_object().unwrap().values().next().unwrap();
            assert_eq!(state["count"], 2);
            if refuse {
                assert_eq!(state["pos"][2], 20. + fnv_sim::world::PLAYER_DROP_ABOVE);
            } else {
                assert_eq!(state["pos"], json!([60., 35., 12.]));
                assert_eq!(state["rot"], json!([0.25, -0.5, 1.]));
            }
            if let Some(prev) = previous { assert_eq!(refs, &prev); }
            previous = Some(refs.clone());
        }
        assert_eq!(provider.requests.load(Ordering::SeqCst), 2);
        assert_eq!(provider.resets.load(Ordering::SeqCst), 1);
    }
}
