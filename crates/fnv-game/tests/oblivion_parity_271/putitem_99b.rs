use super::*;
use fnv_game::{game::event, runner};
use serde_json::{json, Value};

type Fixture = (GameData, FormStore, RefTable);

fn fixture(b: u32, name: &str, patch: Option<i32>) -> Fixture {
    let mut bytes = tes4_header_with_masters(true, 12, &[]);
    bytes.extend(player_groups(true).concat());
    let script = build_event_setstage_scda(event::ON_ADD, &[1, 0, b'r', 1, 0], 2, 20);
    bytes.extend(grup_top(
        b"SCPT",
        &scpt_rec(b + 6, "Received", &script, &[b, b + 5], 0, true),
        true,
    ));
    let q = [
        sub(b"EDID", b"Signal\0"),
        sub(b"INDX", &20i16.to_le_bytes()),
        sub(b"QSDT", &[0]),
    ]
    .concat();
    bytes.extend(grup_top(b"QUST", &rec(b"QUST", b + 5, 0, &q, true), true));
    let body = [
        sub(b"FULL", name.as_bytes()),
        sub(b"SCRI", &(b + 6).to_le_bytes()),
        sub(b"DATA", &[0; 8]),
    ]
    .concat();
    bytes.extend(grup_top(
        b"MISC",
        &rec(b"MISC", b + 2, 0x400, &body, true),
        true,
    ));
    let chest = |n: i32| {
        let mut body = sub(b"DATA", &[0; 5]);
        if n > 0 {
            body.extend(sub(
                b"CNTO",
                &[(b + 2).to_le_bytes(), n.to_le_bytes()].concat(),
            ));
        }
        grup_top(b"CONT", &rec(b"CONT", b + 4, 0, &body, true), true)
    };
    bytes.extend(chest(0));
    bytes.extend(headless_ops::placed(b, b + 4, false));
    let mut plugins = vec![Plugin::parse(&bytes, "Box.esm".into()).unwrap()];
    if let Some(n) = patch {
        let mut p = tes4_header_with_masters(true, 1, &["Box.esm"]);
        p.extend(chest(n));
        plugins.push(Plugin::parse(&p, "Other.esp".into()).unwrap());
    }
    build_from_plugins(true, plugins)
}
fn play(f: &Fixture, b: u32, mut ops: Vec<Value>) -> Value {
    let target = FormId(b).to_string();
    let item = FormId(b + 2).to_string();
    for who in ["player", &target] {
        ops.push(json!({"op":"get_item_count","of":who,"item":item,"label":who}));
    }
    let input = runner::parse_input_value(&json!({"format":runner::ACTIONS_FORMAT,"given":[
        {"kind":"place","ref":"player","cell":FormId(b+1).to_string(),"pos":[0,0,0]},
        {"kind":"item_count","of":"player","item":item,"count":3}
    ],"actions":ops}))
    .unwrap();
    let t = runner::run(&f.0, &f.1, &f.2, &input).unwrap();
    assert_eq!(t["given_errors"], json!([]));
    t
}
fn counts(t: &Value) -> (i64, i64) {
    let o = t["observations"].as_array().unwrap();
    (
        o[o.len() - 2]["count"].as_i64().unwrap(),
        o[o.len() - 1]["count"].as_i64().unwrap(),
    )
}
fn open(b: u32) -> Value {
    json!({"op":"player_activate","target":FormId(b).to_string()})
}
fn put(b: u32, n: i32) -> Value {
    json!({"op":"put_item","item":FormId(b+2).to_string(),"count":n})
}

#[test]
fn translated_remapped_quest_row_and_winning_inventory_cold() {
    for (b, name, patch) in [(0x7520, "Seal\0", None), (0x8400, "Sceau\0", Some(4))] {
        let f = fixture(b, name, patch);
        assert!(f.1.is_quest_item(FormId(b + 2)));
        let repeated = play(
            &f,
            b,
            vec![
                open(b),
                put(b, 1),
                json!({"op":"save_load"}),
                open(b),
                put(b, 1),
            ],
        );
        assert_eq!(counts(&repeated), (1, 2 + i64::from(patch.unwrap_or(0))));
        assert_eq!(
            repeated["events"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|e| e["block"] == "OnAdd")
                .count(),
            2
        );
        let t = play(
            &f,
            b,
            vec![open(b), put(b, 2), json!({"op":"save_load"}), put(b, 1)],
        );
        assert_eq!(
            counts(&t),
            (1, 2 + patch.unwrap_or(0) as i64),
            "{}",
            t["steps"]
        );
        assert!(t["steps"][3]["error"].is_string());
        let events = t["events"].as_array().unwrap();
        let menu = |kind: &str| {
            events
                .iter()
                .position(|e| e["kind"] == kind && e["menu"] == 1008)
                .unwrap()
        };
        let during = &events[menu("menu_opened") + 1..menu("menu_closed")];
        assert_eq!(during.iter().filter(|e| e["block"] == "OnAdd").count(), 2);
        assert!(!events.iter().any(|e| e["block"] == "OnEquip"
            || e["kind"] == "script_error"
            || e["kind"] == "call_failed"));
    }
}

#[test]
fn absent_short_stale_hidden_and_overflow_reject_without_debit() {
    let b = 0x7900;
    let f = fixture(b, "Stone\0", None);
    for ops in [
        vec![put(b, 1)],
        vec![open(b), json!({"op":"save_load"}), put(b, 1)],
        vec![open(b), put(b, 4), put(b, 1)],
        vec![open(b), put(b, 4)],
        vec![open(b), put(b, 0)],
        vec![open(b), put(b + 10, 1)],
        vec![open(b), json!({"op":"wait_frames","frames":1}), put(b, 1)],
    ] {
        let i = ops.len() - 1;
        let t = play(&f, b, ops);
        assert!(t["steps"][i]["error"].is_string());
        assert_eq!(counts(&t), (3, 0));
    }
    for (name, n) in [("\0", 0), ("Stone\0", i32::MAX - 1)] {
        let t = play(&fixture(b, name, Some(n)), b, vec![open(b), put(b, 2)]);
        assert!(t["steps"][1]["error"].is_string());
        assert_eq!(counts(&t), (3, i64::from(n)));
    }
}

#[test]
fn installed_puzzle_consumer() {
    let Some(root) = std::env::var_os("NVF_OBLIVION_DATA") else {
        return;
    };
    let mut dir = std::path::PathBuf::from(root);
    if dir.join("Data").is_dir() {
        dir.push("Data");
    }
    let f = build_from_plugins(
        true,
        vec![
            Plugin::open(dir.join("Oblivion.esm")).unwrap(),
            Plugin::open(dir.join("Knights.esp")).unwrap(),
        ],
    );
    let chest = "ND05StoneChestRef";
    let item = "ND05MiscStone";
    let done = json!({"op":"get_var","of":"ND05MainTestChestRef","var":"StoneDone","label":"done"});
    let input=runner::parse_input_value(&json!({"format":runner::ACTIONS_FORMAT,"given":[{"kind":"item_count","of":"player","item":item,"count":1}],"actions":[
 {"op":"move_player","to":chest},done,{"op":"player_activate","target":chest},{"op":"put_item","item":item},{"op":"wait_frames","frames":8},done,
 {"op":"get_item_count","of":"player","item":item,"label":"player"},{"op":"get_item_count","of":chest,"item":item,"label":"box"}]})).unwrap();
    let t = runner::run(&f.0, &f.1, &f.2, &input).unwrap();
    assert_eq!(t["given_errors"], json!([]));
    assert!(
        t["steps"]
            .as_array()
            .unwrap()
            .iter()
            .all(|a| a.get("error").is_none()),
        "{}",
        t["steps"]
    );
    assert_eq!(counts(&t), (0, 0));
    assert!(!t["events"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| matches!(e["kind"].as_str(), Some("call_failed" | "script_error"))));
    let done: Vec<_> = t["observations"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|o| o["label"] == "done")
        .map(|o| o["value"].as_f64().unwrap())
        .collect();
    assert_eq!(done, [0., 1.]);
}

#[test]
fn sibling_games_and_arbitrary_destinations_fail_closed() {
    assert!(
        runner::parse_action_value(&json!({"op":"put_item","item":"Leaf","target":"Chest"}))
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
        let input = runner::parse_input_value(
            &json!({"format":runner::ACTIONS_FORMAT,"actions":[put(0x5000,1)]}),
        )
        .unwrap();
        assert!(!runner::applies_now(&input.actions[0]));
        let t = runner::run(&f.0, &f.1, &f.2, &input).unwrap();
        assert!(t["steps"][0]["error"].is_string());
    }
}

#[test]
fn locked_container_and_out_of_scene_corpse_never_receive_storage() {
    let b = 0x7400u32;
    let target = FormId(b).to_string();
    let item = FormId(b + 2).to_string();
    for corpse in [false, true] {
        let f = if corpse {
            build_single(
                true,
                &[
                    grup_top(
                        b"NPC_",
                        &rec(b"NPC_", b + 4, 0, &sub(b"FULL", b"Courier\0"), true),
                        true,
                    ),
                    grup_top(
                        b"MISC",
                        &rec(b"MISC", b + 2, 0, &sub(b"FULL", b"Token\0"), true),
                        true,
                    ),
                    headless_ops::placed(b, b + 4, true),
                ],
            )
        } else {
            fixture(b, "Stone\0", None)
        };
        let state = if corpse {
            json!({"kind":"ref","ref":target,"dead":true})
        } else {
            json!({"kind":"ref","ref":target,"locked":true})
        };
        let input=runner::parse_input_value(&json!({"format":runner::ACTIONS_FORMAT,"given":[
            {"kind":"place","ref":"player","cell":FormId(b+1).to_string(),"pos":[500,0,0]},
            {"kind":"item_count","of":"player","item":item,"count":1},state],
            "actions":[open(b),put(b,1),{"op":"get_item_count","of":"player","item":item,"label":"remaining"}]})).unwrap();
        let t = runner::run(&f.0, &f.1, &f.2, &input).unwrap();
        assert_eq!(t["given_errors"], json!([]));
        let expected = if corpse { "opened_container" } else { "locked" };
        assert!(
            t["events"]
                .as_array()
                .unwrap()
                .iter()
                .any(|e| e["outcome"]["result"] == expected),
            "{}",
            t["steps"]
        );
        assert!(t["steps"][1]["error"].is_string());
        assert_eq!(
            t["observations"].as_array().unwrap().last().unwrap()["count"],
            1
        );
    }
}
