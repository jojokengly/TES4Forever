use super::*;
use fnv_game::{lockpick, runner};
use serde_json::{json, Value};

fn room(b: u32, level: u8, name: &str) -> Vec<u8> {
    room_with_base(b, level, &sub(b"FULL", name.as_bytes()))
}

fn room_with_base(b: u32, level: u8, body: &[u8]) -> Vec<u8> {
    let mut lock = [0; 12];
    lock[0] = level;
    let pos = [
        sub(b"NAME", &b.to_le_bytes()),
        sub(b"XLOC", &lock),
        sub(b"DATA", &[0; 24]),
    ]
    .concat();
    let c = b + 2;
    let child = grup_children(c, 8, &rec(b"REFR", b + 1, 0, &pos, true), true);
    let cell = [
        rec(b"CELL", c, 0, &sub(b"DATA", &[1]), true),
        grup_children(c, 6, &child, true),
    ]
    .concat();
    [
        grup_top(b"CONT", &rec(b"CONT", b, 0, body, true), true),
        grup_top(b"CELL", &cell, true),
    ]
    .concat()
}

fn fixture(b: u32, level: u8, name: &str) -> (GameData, FormStore, RefTable) {
    fixture_chance(b, level, name, 100.)
}

fn fixture_chance(b: u32, level: u8, name: &str, chance: f32) -> (GameData, FormStore, RefTable) {
    let tools = [
        rec(b"MISC", 10, 0, &sub(b"EDID", b"Wire\0"), true),
        rec(b"MISC", 11, 0, &sub(b"EDID", b"Token\0"), true),
    ]
    .concat();
    let gmst = [
        sub(b"EDID", b"fLockPickAutoBase\0"),
        sub(b"DATA", &chance.to_le_bytes()),
    ]
    .concat();
    build_single(
        true,
        &[
            grup_top(b"MISC", &tools, true),
            grup_top(b"GMST", &rec(b"GMST", b + 5, 0, &gmst, true), true),
            room(b, level, name),
        ],
    )
}

fn play(
    f: &(GameData, FormStore, RefTable),
    b: u32,
    tool: &str,
    count: i32,
    actions: Value,
) -> Value {
    let input = runner::parse_input_value(&json!({"format":runner::ACTIONS_FORMAT,"given":[
        {"kind":"place","ref":"player","cell":FormId(b+2).to_string(),"pos":[0,0,0]},
        {"kind":"item_count","of":"player","item":tool,"count":count}
    ],"actions":actions}))
    .unwrap();
    let t = runner::run(&f.0, &f.1, &f.2, &input).unwrap();
    assert_eq!(t["given_errors"], json!([]));
    t
}
fn hand(b: u32) -> Value {
    json!({"op":"player_activate","target":FormId(b+1).to_string()})
}
fn probe(b: u32) -> Value {
    json!({"op":"get_ref","of":FormId(b+1).to_string(),"fields":["locked"],"label":"gate"})
}
fn gate(t: &Value) -> &Value {
    &t["observations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["label"] == "gate")
        .unwrap()["locked"]
}

#[test]
fn translated_remapped_container_cold_and_single_use() {
    for (b, name) in [(0x7280, "Box\0"), (0x9210, "Coffre\0")] {
        let f = fixture(b, 99, name);
        let t = play(
            &f,
            b,
            "Wire",
            1,
            json!([hand(b),{"op":"pick_lock"},{"op":"save_load"},probe(b),hand(b)]),
        );
        assert!(t["steps"][1]["error"].is_null(), "{}", t["steps"]);
        assert_eq!(gate(&t), false);
        assert_eq!(
            t["events"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|e| e["outcome"]["result"] == "opened_container")
                .count(),
            1
        );
    }
}

#[test]
fn skeleton_only_live_gate_and_runner() {
    let b = 0x8200;
    let f = fixture(b, 70, "Vault\0");
    let mut g = Game::new(
        &f.0,
        World::new(&f.1, &f.2, SimConfig::default()),
        GameConfig::default(),
    );
    g.world.add_item(FormId::PLAYER_REF, FormId(11), 1).unwrap();
    assert!(matches!(
        lockpick::opening(&mut g, FormId(b + 1), 5.),
        lockpick::Opening::Pick { pins: 0, .. }
    ));
    let t = play(
        &f,
        b,
        "Token",
        1,
        json!([hand(b),{"op":"pick_lock"},probe(b),{"op":"get_item_count","of":"player","item":"Token","label":"left"}]),
    );
    assert_eq!(gate(&t), false);
    assert_eq!(
        t["observations"].as_array().unwrap().last().unwrap()["count"],
        1
    );
}

#[test]
fn level_cap_no_tools_absent_stale_and_invalid_attempts() {
    let b = 0x8800;
    let pick = json!({"op":"pick_lock"});
    for level in [100, 255, 40] {
        let f = fixture(b, level, "Chest\0");
        for prefix in [
            json!([hand(b), pick]),
            json!([hand(b),{"op":"save_load"},pick]),
            json!([hand(b),{"op":"wait_frames","frames":1},pick]),
            json!([hand(b),{"op":"pick_lock","max_attempts":0}]),
            json!([hand(b + 7), pick]),
        ] {
            let mut a = prefix;
            let i = a.as_array().unwrap().len() - 1;
            a.as_array_mut().unwrap().push(probe(b));
            let t = play(&f, b, "Token", i32::from(level >= 100 || i > 1), a);
            assert!(t["steps"][i]["error"].is_string());
            assert_eq!(gate(&t), true);
        }
    }
}

#[test]
fn installed_reciprocal_door_requires_new_activation() {
    let Some(root) = std::env::var_os("NVF_OBLIVION_DATA") else {
        return;
    };
    let mut dir = std::path::PathBuf::from(root);
    if dir.join("Data").is_dir() {
        dir.push("Data");
    }
    let (d, f, r) = build_from_plugins(true, vec![Plugin::open(dir.join("Oblivion.esm")).unwrap()]);
    let b = 0x2c39a;
    let input=runner::parse_input_value(&json!({"format":runner::ACTIONS_FORMAT,
       "given":[{"kind":"item_count","of":"player","item":"0x0000000A","count":128}],
       "actions":[{"op":"move_player","to":FormId(b+1).to_string()},hand(b),{"op":"pick_lock","max_attempts":128},probe(b),probe(0x2b1a4),hand(b)]})).unwrap();
    let t = runner::run(&d, &f, &r, &input).unwrap();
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
    let acts: Vec<_> = t["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["kind"] == "activated" && e["reference"] == "0x0002C39B")
        .map(|e| &e["outcome"]["result"])
        .collect();
    assert_eq!(acts, vec!["locked", "teleported"]);
    assert_eq!(
        t["observations"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|v| v["locked"] == false)
            .count(),
        2
    );
}

#[test]
fn winning_lock_and_gmst_override() {
    let b = 0x8550;
    let mut raw = tes4_header_with_masters(true, 10, &[]);
    for g in player_groups(true) {
        raw.extend(g);
    }
    raw.extend(grup_top(
        b"MISC",
        &rec(b"MISC", 10, 0, &sub(b"EDID", b"Wire\0"), true),
        true,
    ));
    raw.extend(room(b, 100, "Storage\0"));
    let base = |n: f32| {
        grup_top(
            b"GMST",
            &rec(
                b"GMST",
                b + 5,
                0,
                &[
                    sub(b"EDID", b"fLockPickAutoBase\0"),
                    sub(b"DATA", &n.to_le_bytes()),
                ]
                .concat(),
                true,
            ),
            true,
        )
    };
    raw.extend(base(-100.));
    let mut patch = tes4_header_with_masters(true, 4, &["Oblivion.esm"]);
    patch.extend(room(b, 20, "Depot\0"));
    patch.extend(base(100.));
    let f = build_from_plugins(
        true,
        vec![
            Plugin::parse(&raw, "Oblivion.esm".into()).unwrap(),
            Plugin::parse(&patch, "Update.esp".into()).unwrap(),
        ],
    );
    let t = play(
        &f,
        b,
        "Wire",
        1,
        json!([hand(b),{"op":"pick_lock"},probe(b),{"op":"pick_lock"}]),
    );
    assert_eq!(gate(&t), false, "{}", t["steps"]);
    assert!(t["steps"][3]["error"].is_string());
}

#[test]
fn failed_auto_attempt_debits_only_real_breaks() {
    let b = 0x9300;
    let f = fixture_chance(b, 90, "Chest\0", -100.);
    for tool in ["Wire", "Token"] {
        let actions = json!([hand(b),{"op":"pick_lock"},probe(b),{"op":"get_item_count","of":"player","item":tool,"label":"left"}]);
        let mut failed = false;
        for seed in 0..8 {
            let input = runner::parse_input_value(
                &json!({"format":runner::ACTIONS_FORMAT,"seed":seed,"given":[
                {"kind":"place","ref":"player","cell":FormId(b+2).to_string(),"pos":[0,0,0]},
                {"kind":"item_count","of":"player","item":tool,"count":1}
            ],"actions":actions}),
            )
            .unwrap();
            let t = runner::run(&f.0, &f.1, &f.2, &input).unwrap();
            assert_eq!(t["given_errors"], json!([]));
            if gate(&t) == true {
                assert!(t["steps"][1]["error"]
                    .as_str()
                    .unwrap()
                    .contains("remains locked"));
                assert_eq!(
                    t["observations"].as_array().unwrap().last().unwrap()["count"],
                    i32::from(tool == "Token")
                );
                failed = true;
                break;
            }
        }
        assert!(failed);
    }
}

#[test]
fn scripted_hand_veto_keeps_lock() {
    let b = 0x8200u32;
    let script = b + 3;
    let scda = build_event_setstage_scda(fnv_game::game::event::ON_ACTIVATE, &[], 1, 23);
    let quest = [
        sub(b"EDID", b"Signal\0"),
        sub(b"INDX", &23i16.to_le_bytes()),
        sub(b"QSDT", &[0]),
    ]
    .concat();
    let f = build_single(
        true,
        &[
            grup_top(
                b"MISC",
                &rec(b"MISC", 11, 0, &sub(b"EDID", b"Token\0"), true),
                true,
            ),
            grup_top(b"QUST", &rec(b"QUST", b + 4, 0, &quest, true), true),
            grup_top(
                b"SCPT",
                &scpt_rec(script, "Guard", &scda, &[b + 4], 0, true),
                true,
            ),
            room_with_base(b, 30, &sub(b"SCRI", &script.to_le_bytes())),
        ],
    );
    let t = play(
        &f,
        b,
        "Token",
        1,
        json!([hand(b),{"op":"pick_lock"},probe(b)]),
    );
    assert!(t["steps"][1]["error"].is_string());
    assert_eq!(gate(&t), true);
    assert!(t["events"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e["kind"] == "stage_set" && e["stage"] == 23));
}
