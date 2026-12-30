use super::*;
use fnv_game::{ai::headless::Navigation, runner};
use serde_json::{json, Value};

struct Floor(bool);
impl Navigation for Floor {
    fn grid(&self, _: FormId) -> Option<&fnv_world::pathgrid::PathGrid> {
        None
    }
    fn speed(&self, _: &Game<'_>, _: FormId) -> f32 {
        0.
    }
    fn walkable(&self, _: &Game<'_>, _: FormId, _: [f32; 3], _: [f32; 3]) -> bool {
        false
    }
    fn contact(&self, _: &Game<'_>, p: FormId, t: FormId) -> bool {
        self.0 && p == FormId::PLAYER_REF && t != p
    }
}

fn run_case(b: u32, mode: &str, gap: Value) -> Value {
    let shifted = b >> 24 == 1;
    let mut plugins = Vec::new();
    let mut raw = tes4_header_with_masters(true, 12, if shifted { &["Origin.esm"] } else { &[] });
    if shifted {
        let mut first = tes4_header_with_masters(true, 3, &[]);
        first.extend(player_groups(true).concat());
        plugins.push(Plugin::parse(&first, "Origin.esm".into()).unwrap());
    } else {
        raw.extend(player_groups(true).concat());
    }
    let group = |tag, id, body: &[u8]| grup_top(tag, &rec(tag, id, 0, body, true), true);
    let label = if b == 0x4800 {
        b"Clip\0".as_slice()
    } else {
        b"Fermoir\0"
    };
    let item = b + 4;
    let mut stats = [0u8; 33];
    stats[21..25].copy_from_slice(&100u32.to_le_bytes());
    let block = mode == "veto";
    let script = b + 5;
    let quest = b + 6;
    let code = build_event_setstage_scda(
        if block {
            fnv_game::game::event::ON_ACTIVATE
        } else {
            fnv_game::game::event::ON_ADD
        },
        &[],
        1,
        11,
    );
    raw.extend(grup_top(
        b"SCPT",
        &scpt_rec(script, "Notice", &code, &[quest], 0, true),
        true,
    ));
    raw.extend(group(
        b"QUST",
        quest,
        &[
            sub(b"EDID", b"Receipt\0"),
            sub(b"INDX", &11i16.to_le_bytes()),
            sub(b"QSDT", &[0]),
        ]
        .concat(),
    ));
    let actor = |n: i32| {
        group(
            b"NPC_",
            b + 2,
            &[
                sub(b"FULL", label),
                sub(b"ACBS", &[0; 16]),
                if block {
                    sub(b"SCRI", &script.to_le_bytes())
                } else {
                    Vec::new()
                },
                sub(b"DATA", &stats),
                sub(b"CNTO", &[item.to_le_bytes(), n.to_le_bytes()].concat()),
            ]
            .concat(),
        )
    };
    raw.extend(actor(1));
    raw.extend(headless_ops::placed(b, b + 2, true));
    if mode != "absent" {
        let mut body = sub(b"DATA", &[0; 8]);
        if !block {
            body.extend(sub(b"SCRI", &script.to_le_bytes()));
        }
        if mode != "hidden" {
            body.extend(sub(b"FULL", label));
        }
        raw.extend(group(b"MISC", item, &body));
    }
    plugins.push(Plugin::parse(&raw, "Workshop.esm".into()).unwrap());
    let mut patch = tes4_header_with_masters(
        true,
        3,
        if shifted {
            &["Origin.esm", "Workshop.esm"]
        } else {
            &["Workshop.esm"]
        },
    );
    if mode == "removed" {
        patch.extend(actor(0));
    }
    let chance = if mode == "caught" { 0f32 } else { 100f32 };
    for (idx, name) in ["fPickPocketMinChance", "fPickPocketMaxChance"]
        .iter()
        .enumerate()
    {
        patch.extend(group(
            b"GMST",
            (if shifted { 0x02000800 } else { 0x01000800 }) + idx as u32,
            &[
                sub(b"EDID", format!("{name}\0").as_bytes()),
                sub(b"DATA", &chance.to_le_bytes()),
            ]
            .concat(),
        ));
    }
    plugins.push(Plugin::parse(&patch, "Revision.esp".into()).unwrap());
    let (mut data, forms, refs) = build_from_plugins(true, plugins);
    if mode != "unsupported" {
        data.headless_navigation = Some(std::sync::Arc::new(Floor(mode != "wall")));
    }
    let target = FormId(b).to_string();
    let item = FormId(item).to_string();
    let mut ops = vec![
        json!({"op":"move_player","to":target}),
        json!({"op":"sneak_activate","target":target}),
    ];
    if mode == "cold" {
        ops.insert(1, json!({"op":"save_load"}));
    }
    if mode == "dead" {
        ops.insert(1, json!({"op":"kill","target":target}));
    }
    if mode == "disabled" {
        ops.insert(1, json!({"op":"disable","target":target}));
    }
    if !gap.is_null() {
        ops.push(gap);
    }
    let take = json!({"op":"pickpocket_item","item":item,"count":if mode=="bulk"{2}else{1}});
    ops.extend([
        take.clone(),
        take,
        json!({"op":"call","line":"player.IsSneaking","label":"stance"}),
        json!({"op":"save_load"}),
        json!({"op":"call","line":"player.GetCrimeGold","label":"crime"}),
        json!({"op":"get_item_count","of":"player","item":item,"label":"p"}),
        json!({"op":"get_item_count","of":target,"item":item,"label":"v"}),
    ]);
    let input =
        runner::parse_input_value(&json!({"format":runner::ACTIONS_FORMAT,"actions":ops})).unwrap();
    runner::run(&data, &forms, &refs, &input).unwrap()
}
#[test]
fn pocket_selected_row() {
    for b in [0x4800, 0x6900, 0x01006900] {
        let t = run_case(b, "success", Value::Null);
        assert!(t["steps"][2].get("error").is_none(), "{:?}", t["steps"]);
        assert!(t["steps"][3].get("error").is_some());
        let obs = t["observations"].as_array().unwrap();
        assert_eq!(obs.iter().find(|e| e["label"] == "p").unwrap()["count"], 1);
        assert_eq!(obs.iter().find(|e| e["label"] == "v").unwrap()["count"], 0);
    }
}
#[test]
fn pocket_refusals() {
    for mode in [
        "dead",
        "disabled",
        "wall",
        "unsupported",
        "absent",
        "hidden",
        "removed",
        "bulk",
        "caught",
        "save",
        "wait",
    ] {
        let gap = match mode {
            "save" => json!({"op":"save_load"}),
            "wait" => json!({"op":"wait_frames","frames":1}),
            _ => Value::Null,
        };
        let t = run_case(0x4800, mode, gap);
        let obs = t["observations"].as_array().unwrap();
        assert_eq!(
            obs.iter().any(|e| e["outcome"] == "caught"),
            mode == "caught",
            "{mode} {:?}",
            t["steps"]
        );
        assert_eq!(
            obs.iter().find(|e| e["label"] == "p").unwrap()["count"],
            0,
            "{mode}"
        );
    }
}

fn observation<'a>(t: &'a Value, key: &str) -> &'a Value {
    t["observations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["label"] == key)
        .unwrap()
}
#[test]
fn pocket_hook_crime_and_saved_draw() {
    let warm = run_case(0x4800, "success", Value::Null);
    let cold = run_case(0x4800, "cold", Value::Null);
    let caught = run_case(0x4800, "caught", Value::Null);
    let veto = run_case(0x4800, "veto", Value::Null);
    assert_eq!(
        observation(&warm, "pickpocket_item")["roll"],
        observation(&cold, "pickpocket_item")["roll"]
    );
    for (t, denied) in [
        (&warm, false),
        (&cold, false),
        (&caught, true),
        (&veto, false),
    ] {
        assert_eq!(observation(t, "stance")["value"], json!(0.0));
        let bounty = observation(t, "crime")["value"]
            .as_f64()
            .unwrap_or_else(|| panic!("{:?}", observation(t, "crime")));

        assert_eq!(
            bounty,
            if denied {
                f64::from(fnv_game::oblivion_systems::BOUNTY_PICKPOCKET)
            } else {
                0.
            }
        );
        assert_eq!(
            t["events"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|e| e["kind"] == "stage_set" && e["stage"] == 11)
                .count(),
            usize::from(!denied)
        );
    }
    assert_eq!(observation(&veto, "v")["count"], 1);
    assert_eq!(veto["steps"][1]["error"], "script owns activation");
}
