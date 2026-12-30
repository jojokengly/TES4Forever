use super::*;
use fnv_game::runner;
use serde_json::{json, Value};

fn replay(g: &Game<'_>, checkpoints: bool) -> Value {
    let mut actions = vec![];
    for n in [1, 8, 1, 1, 9, 30, 60] {
        actions.push(json!({"op":"wait_frames","frames":n}));
        if checkpoints {
            for slot in 0..2 {
                actions.push(json!({"op":"save_load","label":format!("cut-{}-{slot}", actions.len())}));
            }
        }
    }
    actions.push(json!({"op":"wait_frames","frames":30}));
    let input = runner::parse_input_value(&json!({
    "format":runner::ACTIONS_FORMAT,"new_game":false,"frame_seconds":1.0,
    "given":[{"kind":"global","name":"GameHour","value":23.5}],
    "actions":actions
    }))
    .unwrap();
    let t = runner::run(g.data, g.world.forms, g.world.placed, &input).unwrap();
    assert_eq!(t["given_errors"], json!([]));
    assert!(t["steps"].as_array().unwrap().iter().all(|s| s.get("error").is_none()));
    t
}

#[test]
fn repeated_loads_preserve_resident_rotation_and_in_flight_work() {
    for case in [
        Case::default(),
        Case { rename: true, ..Default::default() },
        Case { prefix: true, shift: 203, ..Default::default() },
        Case { patch: Some("hours"), ..Default::default() },
        Case { patch: Some("package"), ..Default::default() },
        Case { fallout: true, ..Default::default() },
        Case { patch: Some("provider_off"), ..Default::default() },
    ] {
        let navigation = case.patch != Some("provider_off");
        fixture(Case { navigation, filler: 400, travelling_filler: true, ..case }, |g, _| {
            let baseline = replay(g, false);
            let loaded = replay(g, true);
            let events = baseline["events"].as_array().unwrap();
            let chosen = events.iter().filter(|e| e["kind"] == "package_chosen").count();
            if case.patch.is_none() && !case.fallout {
                assert!(chosen > 128, "only {chosen} choices");
            } else {
                assert_eq!(chosen, 0);
            }
            assert!(
                baseline["events"] == loaded["events"],
                "first event mismatch {:?}",
                events.iter().zip(loaded["events"].as_array().unwrap()).position(|(a, b)| a != b)
            );
            assert_eq!(baseline["final"], loaded["final"]);
            assert_eq!(
                loaded["observations"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|o| o["bytes"].as_u64().is_some_and(|n| n > 0))
                    .count(),
                14
            );
        });
    }
}
