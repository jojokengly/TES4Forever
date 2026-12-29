use super::*;
use fnv_game::{game::event, runner};
use serde_json::{json, Value as Json};

fn play(f: &(GameData, FormStore, RefTable), given: Json, actions: Json) -> Json {
    let input = runner::parse_input_value(
        &json!({"format":runner::ACTIONS_FORMAT,"given":given,"actions":actions}),
    )
    .unwrap();
    let t = runner::run(&f.0, &f.1, &f.2, &input).unwrap();
    assert_eq!(t["given_errors"], json!([]));
    t
}
fn count(of: &str, item: &str) -> Json {
    json!({"op":"get_item_count","of":of,"item":item,"label":"units"})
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
fn open(id: &str) -> Json {
    json!({"op":"player_activate","target":id})
}
fn put(item: &str) -> Json {
    json!({"op":"put_item","item":item})
}
fn stages(t: &Json, id: &str) -> Vec<i64> {
    t["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["kind"] == "stage_set" && e["quest"] == id)
        .map(|e| e["stage"].as_i64().unwrap())
        .collect()
}

#[test]
fn installed_filtered_ring_and_dagger() {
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
    let hit = |id: &str| json!({"op":"hit","target":id,"damage":500,"attacker":"player"});
    let a = "0x0001ED0F";
    let b = "0x0001ECFC";
    let ring = "0x0001ECE4";
    let dagger = "0x0001ECE5";
    let quest = f.0.by_edid("DAMephala").unwrap().to_string();
    let given = json!([{"kind":"menu","menu":1001,"open":false},{"kind":"global","name":"GameHour","value":1},
 {"kind":"item_count","of":"player","item":"0x00033688","count":1},{"kind":"level","level":20},
 {"kind":"actor_value","of":"player","av":"Security","value":95},{"kind":"item_count","of":"player","item":"0x0000000A","count":60}]);
    let start = json!([go("0x00026B74"),wait(60),dismiss,talk("0x00026B74","0x00025E56"),dismiss,listen,end,
 go("0x00026B73"),open("0x00026B73"),{"op":"press_button","button":0},wait(1700),dismiss,
 go("0x0009191F"),open("0x0009191F"),wait(260),dismiss,{"op":"get_ref","ref":b},{"op":"get_ref","ref":a},
 talk(b,"0x0001EB95"),dismiss,listen,end,open("0x0009134F"),go("0x00091920"),open("0x00091920"),{"op":"pick_lock","max_attempts":20},open("0x00091920"),
 open("0x00091413"),count("player",dagger),go("0x0009140F"),open("0x0009140F"),wait(40),
 go("0x0009191F"),open("0x0009191F"),wait(40),go("0x0001ECFB"),open("0x0001ECFB"),wait(40),count("player",ring),
 go("0x0009134F"),open("0x0009134F"),wait(40),go("0x00091920"),open("0x00091920"),wait(40),go(a),dismiss,hit(a),wait(180),dismiss,open(a)]);
    // Deposit both items, omit the second, then omit the first.
    for n in [2, 1, 0] {
        let mut ops = start.as_array().unwrap().clone();
        ops.extend([
            if n > 0 { put(ring) } else { wait(1) },
            count("player", ring),
            count(a, ring),
        ]);
        if n > 0 {
            ops.extend([
                go("0x0009140F"),
                open("0x0009140F"),
                wait(40),
                go("0x0009191F"),
                open("0x0009191F"),
                wait(40),
                go(b),
                dismiss.clone(),
                hit(b),
                wait(180),
                dismiss.clone(),
                open(b),
                if n == 2 { put(dagger) } else { wait(1) },
                count("player", dagger),
                count(b, dagger),
            ]);
        }
        let t = play(&f, given.clone(), Json::Array(ops));
        let errors: Vec<_> = t["steps"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|s| s.get("error").is_some())
            .collect();
        assert!(
            errors.is_empty(),
            "{errors:?} {:?} {:?}",
            stages(&t, &quest),
            units(&t)
        );
        let faults: Vec<_> = t["events"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| matches!(e["kind"].as_str(), Some("call_failed" | "script_error")))
            .collect();
        assert!(faults.is_empty(), "{faults:?}");
        // Both receiver scripts consume the planted copy. The second
        // successful handoff also advances the quest to the next phase.
        let expected = &[10, 20, 30, 40, 50, 60, 65, 70, 75, 80][..6 + 2 * n];
        assert_eq!(stages(&t, &quest), expected, "{:?}", units(&t));
        assert_eq!(
            units(&t),
            [
                vec![1, 1, 1, 0],
                vec![1, 1, 0, 0, 1, 0],
                vec![1, 1, 0, 0, 0, 0]
            ][n]
        );
    }
}

#[test]
fn remapped_creature_recipient_and_reopen() {
    for (b, name) in [(0x6900u32, "Token\0"), (0x8100, "Jeton\0")] {
        let mut raw = tes4_header_with_masters(true, 10, &[]);
        raw.extend(player_groups(true).concat());
        let script = build_event_setstage_scda(event::ON_ADD, &[1, 0, b'r', 1, 0], 2, 23);
        raw.extend(grup_top(
            b"SCPT",
            &scpt_rec(b + 6, "Received", &script, &[b, b + 5], 0, true),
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
        raw.extend(grup_top(
            b"CREA",
            &rec(b"CREA", b + 4, 0, &sub(b"FULL", b"Pet\0"), true),
            true,
        ));
        raw.extend(grup_top(
            b"MISC",
            &rec(
                b"MISC",
                b + 2,
                0,
                &[
                    sub(b"FULL", name.as_bytes()),
                    sub(b"SCRI", &(b + 6).to_le_bytes()),
                    sub(b"DATA", &[0; 8]),
                ]
                .concat(),
                true,
            ),
            true,
        ));
        let child = |id| {
            rec(
                b"ACRE",
                id,
                0,
                &[sub(b"NAME", &(b + 4).to_le_bytes()), sub(b"DATA", &[0; 24])].concat(),
                true,
            )
        };
        let c = b + 1;
        raw.extend(grup_top(
            b"CELL",
            &[
                rec(b"CELL", c, 0, &sub(b"DATA", &[1]), true),
                grup_children(
                    c,
                    6,
                    &grup_children(c, 8, &[child(b), child(b + 3)].concat(), true),
                    true,
                ),
            ]
            .concat(),
            true,
        ));
        let f = build_from_plugins(
            true,
            vec![Plugin::parse(&raw, "Origin.esm".into()).unwrap()],
        );
        for (id, expected) in [(b, 1), (b + 3, 0)] {
            let target = FormId(id).to_string();
            let item = FormId(b + 2).to_string();
            let given = json!([{"kind":"place","ref":"player","cell":FormId(c).to_string(),"pos":[0,0,0]},
    {"kind":"item_count","of":"player","item":item,"count":2},{"kind":"ref","ref":target,"dead":true}]);
            let t = play(
                &f,
                given.clone(),
                json!([open(&target),put(&item),{"op":"save_load"},put(&item),count("player",&item),count(&target,&item)]),
            );
            assert_eq!(units(&t), [1, 1], "{}", t["steps"]);
            assert!(t["steps"][3]["error"].is_string());
            assert_eq!(stages(&t, &FormId(b + 5).to_string()).len(), expected);
            let stale = play(
                &f,
                given,
                json!([open(&target),{"op":"save_load"},put(&item),count("player",&item)]),
            );
            assert_eq!(units(&stale), [2]);
        }
    }
}

// A winning NPC override attaches an OnOpen block to the same placed body.
// ResurrectActor 1 runs between the hand input and the attempted deposit.
#[test]
fn winning_on_open_revives_before_transfer() {
    let b = 0x8300u32;
    let target = FormId(b).to_string();
    let mut raw = tes4_header_with_masters(true, 8, &[]);
    raw.extend(player_groups(true).concat());
    let npc = |script: bool| {
        let mut body = sub(b"FULL", b"Porter\0");
        if script {
            body.extend(sub(b"SCRI", &(b + 4).to_le_bytes()));
        }
        grup_top(b"NPC_", &rec(b"NPC_", b + 2, 0, &body, true), true)
    };
    raw.extend(npc(false));
    raw.extend(headless_ops::placed(b, b + 2, true));
    raw.extend(grup_top(
        b"MISC",
        &rec(b"MISC", b + 3, 0, &sub(b"FULL", b"Leaf\0"), true),
        true,
    ));
    let item = FormId(b + 3).to_string();
    let mut patch = tes4_header_with_masters(true, 2, &["Original.esm"]);
    patch.extend(npc(true));
    let body = [
        0x108cu16.to_le_bytes().as_slice(),
        &7u16.to_le_bytes(),
        &1u16.to_le_bytes(),
        b"n",
        &1i32.to_le_bytes(),
    ]
    .concat();
    let code = [
        &[0x1d, 0, 0, 0, 0x10, 0, 6, 0][..],
        &event::ON_OPEN.to_le_bytes(),
        &(body.len() as u32).to_le_bytes(),
        &body,
        &[0x11, 0, 0, 0],
    ]
    .concat();
    raw.extend(grup_top(
        b"SCPT",
        &scpt_rec(b + 4, "Wake", &code, &[], 0, true),
        true,
    ));
    for override_on in [false, true] {
        let mut plugins = vec![Plugin::parse(&raw, "Original.esm".into()).unwrap()];
        if override_on {
            plugins.push(Plugin::parse(&patch, "Wake.esp".into()).unwrap());
        }
        let f = build_from_plugins(true, plugins);
        let given = json!([{"kind":"place","ref":"player","cell":FormId(b+1).to_string(),"pos":[0,0,0]},
            {"kind":"item_count","of":"player","item":item,"count":1},{"kind":"ref","ref":target,"dead":true}]);
        let t = play(
            &f,
            given,
            json!([open(&target),put(&item),count("player",&item),count(&target,&item),
        {"op":"get_ref","of":target,"fields":["dead"],"label":"state"}]),
        );
        let events = t["events"].as_array().unwrap();
        assert!(events
            .iter()
            .any(|e| e["kind"] == "menu_opened" && e["menu"] == 1008));
        assert_eq!(
            events.iter().filter(|e| e["block"] == "OnOpen").count(),
            usize::from(override_on)
        );
        assert_eq!(
            t["observations"].as_array().unwrap().last().unwrap()["dead"],
            !override_on,
            "{}",
            t["steps"]
        );
        assert_eq!(units(&t), if override_on { [1, 0] } else { [0, 1] });
        assert_eq!(t["steps"][1]["error"].is_string(), override_on);
        assert_eq!(
            events
                .iter()
                .filter(|e| e["kind"] == "menu_closed" && e["menu"] == 1008)
                .count(),
            1
        );
    }
}

#[test]
fn living_redirect_and_nonplayer_inputs_do_not_authorize_storage() {
    let b = 0x9300u32;
    let target = FormId(b).to_string();
    let item = FormId(b + 3).to_string();
    let f = build_single(
        true,
        &[
            grup_top(
                b"NPC_",
                &rec(
                    b"NPC_",
                    b + 2,
                    0,
                    &[
                        sub(b"EDID", b"Guest\0"),
                        sub(b"FULL", b"Porter\0"),
                        sub(b"ACBS", &[0; 16]),
                        sub(b"DATA", &[0; 33]),
                    ]
                    .concat(),
                    true,
                ),
                true,
            ),
            grup_top(
                b"ACTI",
                &rec(b"ACTI", b + 4, 0, &sub(b"EDID", b"DefaultAshPile1\0"), true),
                true,
            ),
            grup_top(
                b"MISC",
                &rec(b"MISC", b + 3, 0, &sub(b"FULL", b"Leaf\0"), true),
                true,
            ),
            headless_ops::placed(b, b + 2, true),
        ],
    );
    for scenario in ["pile", "living", "disabled", "deleted", "player", "issuer"] {
        let given = json!([{"kind":"place","ref":"player","cell":FormId(b+1).to_string(),"pos":[0,0,0]},
   {"kind":"item_count","of":"player","item":item,"count":1},
   {"kind":"ref","ref":target,"dead":scenario!="living","disabled":scenario=="disabled","deleted":scenario=="deleted"}]);
        let mut ops = Vec::new();
        let mut hand = open(&target);
        match scenario {
            "pile" => {
                ops.push(
                    json!({"op":"call","line":format!("{target}.AttachAshPile 1"),"label":"pile"}),
                );
                hand = open("created:DefaultAshPile1");
            }
            "player" => hand = open("player"),
            "issuer" => hand["actor"] = json!(target),
            _ => {}
        }
        let i = ops.len() + 1;
        ops.extend([hand, put(&item), count("player", &item)]);
        let t = play(&f, given, Json::Array(ops));
        assert!(t["steps"][i]["error"].is_string(), "{scenario}");
        assert_eq!(units(&t), [1], "{scenario}");
        if scenario == "pile" {
            assert!(
                t["events"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|e| e["outcome"]["result"] == "opened_container"
                        && e["outcome"]["container"] == target),
                "{scenario} {} {} {}",
                t["steps"],
                t["events"],
                t["observations"]
            );
        }
    }
}
