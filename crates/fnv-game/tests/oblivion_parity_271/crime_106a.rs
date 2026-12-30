use super::*;
use fnv_game::runner;
use serde_json::json;

#[test]
fn installed_surviving_victim_reports_assault_before_reload() {
    let Some(root) = std::env::var_os("NVF_OBLIVION_DATA") else {
        return;
    };
    let mut dir = std::path::PathBuf::from(root);
    if dir.join("Data").is_dir() {
        dir.push("Data");
    }
    let (data, forms, refs) =
        build_from_plugins(true, vec![Plugin::open(dir.join("Oblivion.esm")).unwrap()]);
    for attack in [false, true] {
        let mut actions = vec![json!({"op":"move_player","to":"HillodTheOutlawRef"})];
        if attack {
            for _ in 0..6 {
                actions.push(json!({"op":"hit","target":"HillodTheOutlawRef","damage":1.}));
            }
        }
        actions.extend([
            json!({"op":"save_load"}),
            json!({"op":"wait_frames","frames":800}),
            json!({"op":"get_quest","quest":"TGExpelled","fields":["stage"],"label":"readback"}),
            json!({"op":"get_ref","of":"HillodTheOutlawRef","label":"alive"}),
        ]);
        let input = runner::parse_input_value(&json!({
            "format":runner::ACTIONS_FORMAT,
            "given":[{"kind":"clear_bounty"},{"kind":"faction","faction":"ThievesGuild","rank":1},
                {"kind":"quest","quest":"TGExpelled","running":true,"stage":0}],
            "actions":actions
        }))
        .unwrap();
        let t = runner::run(&data, &forms, &refs, &input).unwrap();
        assert_eq!(t["given_errors"], json!([]));
        assert!(
            t["steps"]
                .as_array()
                .unwrap()
                .iter()
                .all(|s| s["error"].is_null()),
            "{}",
            t["steps"]
        );
        let events = t["events"].as_array().unwrap();
        assert!(!events
            .iter()
            .any(|e| matches!(e["kind"].as_str(), Some("call_failed" | "script_error"))));
        let obs = t["observations"].as_array().unwrap();
        assert_eq!(obs.last().unwrap()["dead"], false);
        assert_eq!(
            obs.iter().find(|o| o["label"] == "readback").unwrap()["stage"],
            if attack { 20 } else { 0 },
            "crime counts {}",
            t["final"]["player"]["crime_counts"]
        );
        // The periodic controller may issue SetStage again while the assault
        // flag is still raised. Count the underlying crime and expulsion state.
        let player = &t["final"]["player"];
        assert_eq!(
            player["expelled_from"]
                .as_array()
                .is_some_and(|ids| ids.iter().any(|id| id == "0x00024164")),
            attack,
            "{}",
            player["expelled_from"]
        );
        assert_eq!(
            player["crime_counts"]["0x000477EF"][1]
                .as_u64()
                .unwrap_or(0),
            u64::from(attack)
        );
    }
}

#[test]
fn zero_frame_alarm_reentry_is_deferred_and_survives_save() {
    for (b, translated, remove) in [
        (0x5300u32, false, false),
        (0x8500, true, false),
        (0x8500, true, true),
    ] {
        let script = b + 2;
        let mut src = tes4_header_with_masters(true, 10, &[]);
        src.extend(player_groups(true).concat());
        let actor = |with_script: bool| {
            let mut payload = sub(
                b"FULL",
                if translated {
                    b"Temoin\0"
                } else {
                    b"Witness\0"
                },
            );
            if with_script {
                payload.extend(sub(b"SCRI", &script.to_le_bytes()));
            }
            grup_top(b"NPC_", &rec(b"NPC_", b + 1, 0, &payload, true), true)
        };
        src.extend(actor(true));
        src.extend(headless_ops::placed(b, b + 1, true));
        // Each alarm reports a fresh trespass. A recursive drain would never return.
        let mut sc = vec![29, 0, 0, 0, 16, 0, 6, 0];
        sc.extend(fnv_game::game::event::ON_ALARM.to_le_bytes());
        sc.extend(4u32.to_le_bytes());
        sc.extend(0x115cu16.to_le_bytes());
        sc.extend([0, 0, 17, 0, 0, 0]);
        src.extend(grup_top(
            b"SCPT",
            &scpt_rec(script, "RepeatAlarm", &sc, &[], 0, true),
            true,
        ));
        let mut plugins = vec![Plugin::parse(&src, "Watch.esm".into()).unwrap()];
        if remove {
            let mut patch = tes4_header_with_masters(true, 1, &["Watch.esm"]);
            patch.extend(actor(false));
            plugins.push(Plugin::parse(&patch, "Quiet.esp".into()).unwrap());
        }
        let (data, forms, refs) = build_from_plugins(true, plugins);
        let id = FormId(b).to_string();
        let input = runner::parse_input_value(&json!({"format":runner::ACTIONS_FORMAT,"actions":[
          {"op":"call","line":format!("{id}.SendTrespassAlarm"),"label":"report"},
          {"op":"save_load"},{"op":"wait_frames","frames":3}
        ]}))
        .unwrap();
        let t = runner::run(&data, &forms, &refs, &input).unwrap();
        let events = t["events"].as_array().unwrap();
        assert!(
            t["steps"]
                .as_array()
                .unwrap()
                .iter()
                .all(|s| s["error"].is_null()),
            "{}",
            t["steps"]
        );
        assert!(
            !events
                .iter()
                .any(|e| matches!(e["kind"].as_str(), Some("call_failed" | "script_error"))),
            "{events:?}"
        );
        let at: Vec<_> = events
            .iter()
            .filter(|e| e["kind"] == "block_run" && e["on"] == id)
            .map(|e| e["frame"].as_u64().unwrap())
            .collect();
        assert_eq!(
            at,
            if remove {
                vec![]
            } else {
                vec![0, 0, 1, 2, 3]
            },
            "{events:?}"
        );
    }
}
