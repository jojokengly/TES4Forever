use super::*;
use fnv_game::{game::event, oblivion_magic::OblivionMagicData, runner};
use serde_json::{json, Value};
use std::sync::Arc;

type Fixture = (GameData, FormStore, RefTable);
fn load(plugins: Vec<Plugin>) -> Fixture {
    let catalog =
        OblivionMagicData::load_from_load_order(&LoadOrder::new(&plugins).unwrap()).unwrap();
    let (mut data, forms, refs) = build_from_plugins(true, plugins);
    data.headless_magic = Some(Arc::new(catalog));
    (data, forms, refs)
}

fn fixture(b: u32, title: &str, extra: Option<u8>, missing: bool) -> Fixture {
    let mut raw = tes4_header_with_masters(true, 12, &[]);
    raw.extend(player_groups(true).concat());
    let mut flags = [0; 64];
    flags[4..8].copy_from_slice(&1f32.to_le_bytes());
    raw.extend(grup_top(
        b"MGEF",
        &rec(
            b"MGEF",
            b,
            0,
            &[sub(b"EDID", b"SEFF\0"), sub(b"DATA", &flags)].concat(),
            true,
        ),
        true,
    ));
    let code = build_event_setstage_scda(event::SCRIPT_EFFECT_START, &[], 1, 17);
    if !missing {
        raw.extend(grup_top(
            b"SCPT",
            &scpt_rec(b + 1, "Pulse", &code, &[b + 2], 256, true),
            true,
        ));
    }
    raw.extend(grup_top(
        b"QUST",
        &rec(
            b"QUST",
            b + 2,
            0,
            &[
                sub(b"EDID", b"Signal\0"),
                sub(b"INDX", &17i16.to_le_bytes()),
                sub(b"QSDT", &[0]),
            ]
            .concat(),
            true,
        ),
        true,
    ));
    let ench = |second: Option<u8>| {
        let mut body = [sub(b"EDID", b"Written\0"), sub(b"ENIT", &[0; 16])].concat();
        for range in std::iter::once(0).chain(second) {
            let mut slot = [0u8; 24];
            slot[..4].copy_from_slice(b"SEFF");
            slot[16] = range;
            let mut scit = [0; 16];
            scit[..4].copy_from_slice(&(b + 1).to_le_bytes());
            body.extend(
                [
                    sub(b"EFID", b"SEFF"),
                    sub(b"EFIT", &slot),
                    sub(b"SCIT", &scit),
                ]
                .concat(),
            );
        }
        grup_top(b"ENCH", &rec(b"ENCH", b + 3, 0, &body, true), true)
    };
    raw.extend(ench(None));
    let mut data = [0; 10];
    data[0] = 1;
    data[1] = 255;
    raw.extend(grup_top(
        b"BOOK",
        &rec(
            b"BOOK",
            b + 4,
            0,
            &[
                sub(b"EDID", b"Leaf\0"),
                sub(b"FULL", title.as_bytes()),
                sub(b"ENAM", &(b + 3).to_le_bytes()),
                sub(b"DATA", &data),
            ]
            .concat(),
            true,
        ),
        true,
    ));
    let mut plugins = vec![Plugin::parse(&raw, "Source.esm".into()).unwrap()];
    if extra.is_some() {
        let mut patch = tes4_header_with_masters(true, 1, &["Source.esm"]);
        patch.extend(ench(extra));
        plugins.push(Plugin::parse(&patch, "Patch.esp".into()).unwrap());
    }
    load(plugins)
}
fn play(f: &Fixture, item: &str, n: i32, actions: Value, report: Value) -> Value {
    let input=runner::parse_input_value(&json!({"format":runner::ACTIONS_FORMAT,"given":[{"kind":"item_count","of":"player","item":item,"count":n}],"actions":actions,"report":report})).unwrap();
    let t = runner::run(&f.0, &f.1, &f.2, &input).unwrap();
    assert_eq!(t["given_errors"], json!([]));
    t
}
fn count(item: &str) -> Value {
    json!({"op":"get_item_count","item":item,"of":"player","label":"remaining"})
}
fn events(t: &Value) -> &[Value] {
    t["events"].as_array().unwrap()
}
#[test]
fn translated_remapped_repeat_cold_and_exhaustion() {
    for (b, title) in [(0x9120, "Ink\0"), (0x72a0, "Encre\0")] {
        let f = fixture(b, title, None, false);
        let cast = json!({"op":"cast_scroll","item":"Leaf"});
        let t = play(
            &f,
            "Leaf",
            2,
            json!([cast,{"op":"save_load"},cast,cast,count("Leaf")]),
            json!([]),
        );
        assert!(t["steps"][0]["error"].is_null(), "{}", t["steps"]);
        let idle = play(
            &f,
            "Leaf",
            2,
            json!([{"op":"wait_frames","frames":3},{"op":"save_load"},count("Leaf")]),
            json!([]),
        );
        assert_eq!(
            t["final"]["player"]["oblivion"],
            idle["final"]["player"]["oblivion"]
        );
        assert_eq!(
            t["final"]["player"]["oblivion_magic"]["power_cooldowns"],
            idle["final"]["player"]["oblivion_magic"]["power_cooldowns"]
        );
        assert!(t["steps"][2]["error"].is_null() && t["steps"][3]["error"].is_string());
        assert_eq!(
            t["observations"].as_array().unwrap().last().unwrap()["count"],
            0
        );
        for kind in ["effect_started", "effect_finished", "item_removed"] {
            assert_eq!(
                events(&t).iter().filter(|e| e["kind"] == kind).count(),
                2,
                "{kind}"
            );
        }
        assert!(events(&t)
            .iter()
            .any(|e| e["kind"] == "stage_set" && e["stage"] == 17));
    }
}
#[test]
fn missing_script_aimed_and_overridden_last_slot_never_debit() {
    for (patch, missing) in [(Some(1), false), (Some(2), false), (None, true)] {
        let f = fixture(0x8320, "Page\0", patch, missing);
        let t = play(
            &f,
            "Leaf",
            1,
            json!([{"op":"cast_scroll","item":"Leaf"},{"op":"cast_scroll","item":"Leaf","target":"player"},count("Leaf")]),
            json!([]),
        );
        assert!(t["steps"][0]["error"].is_string() && t["steps"][1]["error"].is_string());
        assert_eq!(
            t["observations"].as_array().unwrap().last().unwrap()["count"],
            1
        );
        assert!(!events(&t)
            .iter()
            .any(|e| e["kind"] == "effect_started" || e["kind"] == "item_removed"));
    }
}
#[test]
fn installed_nested_marker_cast_reaches_non_player_once() {
    let Some(root) = std::env::var_os("NVF_OBLIVION_DATA") else {
        return;
    };
    let mut dir = std::path::PathBuf::from(root);
    if dir.join("Data").is_dir() {
        dir.push("Data");
    }
    let f = load(vec![Plugin::open(dir.join("Oblivion.esm")).unwrap()]);
    let leaf = "0x0003001B";
    let actor = "0x00030026";
    let go = json!({"op":"move_player","to":actor});
    let t = play(
        &f,
        leaf,
        1,
        json!([go,{"op":"cast_scroll","item":leaf},count(leaf)]),
        json!([actor]),
    );
    assert!(t["steps"][1]["error"].is_null(), "{}", t["steps"]);
    assert_eq!(
        t["observations"].as_array().unwrap().last().unwrap()["count"],
        0
    );
    let targets: Vec<_> = events(&t)
        .iter()
        .filter(|e| e["kind"] == "effect_started" && e["source"] == "0x0018540C")
        .map(|e| e["target"].as_str().unwrap())
        .collect();
    for who in ["0x00000014", actor] {
        assert_eq!(
            targets.iter().filter(|&&r| r == who).count(),
            1,
            "{targets:?}"
        );
    }
    let before = play(
        &f,
        leaf,
        1,
        json!([go,{"op":"wait_frames","frames":2}]),
        json!([actor]),
    );
    let invisible = |t: &Value| {
        t["final"]["references"][actor]["layer5"]["spells"]
            .as_array()
            .is_some_and(|v| v.iter().any(|x| x == "0x0002F863"))
    };
    assert!(
        invisible(&before) && !invisible(&t),
        "{}",
        t["final"]["references"][actor]["layer5"]
    );
    assert!(!events(&t)
        .iter()
        .any(|e| matches!(e["kind"].as_str(), Some("call_failed" | "script_error"))));
}

#[test]
fn scripted_cast_uses_impact_per_slot_and_fails_closed_on_unknown_sight() {
    let b = 0x9500u32;
    let mut m = [0; 64];
    m[4..8].copy_from_slice(&1f32.to_le_bytes());
    let base = rec(
        b"MGEF",
        b,
        0,
        &[sub(b"EDID", b"SEFF\0"), sub(b"DATA", &m)].concat(),
        true,
    );
    let spell = |flags: u8| {
        let mut info = [0; 16];
        info[12] = flags;
        let mut body = sub(b"SPIT", &info);
        for feet in [0, 2, 10] {
            let mut slot = [0u8; 24];
            slot[..4].copy_from_slice(b"SEFF");
            slot[8] = feet;
            slot[12] = 3;
            slot[16] = 2;
            body.extend([sub(b"EFID", b"SEFF"), sub(b"EFIT", &slot)].concat());
        }
        rec(b"SPEL", b + 1 + u32::from(flags), 0, &body, true)
    };
    let actor = b + 3;
    let cell = b + 4;
    let placed = |id, x: f32| {
        let mut pos = [0; 24];
        pos[..4].copy_from_slice(&x.to_le_bytes());
        rec(
            b"ACHR",
            id,
            0,
            &[sub(b"NAME", &actor.to_le_bytes()), sub(b"DATA", &pos)].concat(),
            true,
        )
    };
    let children = [
        placed(b + 5, 0.),
        placed(b + 6, 30.),
        placed(b + 7, 150.),
        placed(b + 8, 500.),
    ]
    .concat();
    let room = [
        rec(b"CELL", cell, 0, &sub(b"DATA", &[1]), true),
        grup_children(cell, 6, &grup_children(cell, 8, &children, true), true),
    ]
    .concat();
    let (mut d, f, r) = build_single(
        true,
        &[
            grup_top(b"MGEF", &base, true),
            grup_top(b"SPEL", &[spell(0), spell(16)].concat(), true),
            grup_top(
                b"NPC_",
                &rec(b"NPC_", actor, 0, &sub(b"EDID", b"Subject\0"), true),
                true,
            ),
            grup_top(b"CELL", &room, true),
        ],
    );
    for (flags, no_area, sight, want) in [
        (0, false, None, 0),
        (0, false, Some(false), 0),
        (0, false, Some(true), 2),
        (16, true, None, 0),
        (16, false, Some(false), 3),
    ] {
        d.magic_effects.get_mut(&FormId(b)).unwrap().flags = if no_area {
            fnv_game::oblivion_magic::MGEF_FLAG_NO_AREA
        } else {
            0
        };
        let mut g = Game::new(
            &d,
            World::new(&f, &r, SimConfig::default()),
            GameConfig::default(),
        );
        g.set_loaded([FormId(cell)].into_iter().collect());
        let caster = FormId(b + 8);
        let center = FormId(b + 5);
        if let Some(line_of_sight) = sight {
            let measured = fnv_game::detection::Settings::default().evaluate(
                &Default::default(),
                &fnv_game::detection::Situation {
                    line_of_sight,
                    ..Default::default()
                },
            );
            g.detection.record(center, FormId(b + 6), measured, 0.);
        }
        g.call_function(
            &make_ctx(obl::OP_CAST, Some(caster)),
            &[
                ArgValue::Value(fnv_script::vm::Value::Ref(b + 1 + flags)),
                ArgValue::Value(fnv_script::vm::Value::Ref(center.0)),
            ],
        );
        let mut reached = vec![];
        for e in &g.effects {
            assert_eq!(e.caster, Some(caster));
            if e.target != center {
                reached.push((e.target.0, e.index));
            }
        }
        assert_eq!(g.effects.iter().filter(|e| e.target == center).count(), 3);
        assert_eq!(reached.len(), want, "{reached:?}");
        if want == 2 {
            assert_eq!(reached, [(b + 6, 1), (b + 6, 2)]);
        } else if want == 3 {
            assert_eq!(reached, [(b + 6, 1), (b + 6, 2), (b + 7, 2)]);
        }
    }
}

#[test]
fn sibling_orders_still_require_live_input() {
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
        let mut f = build_from_plugins(false, order);
        f.0.headless_magic = Some(Arc::new(OblivionMagicData::default()));
        let input=runner::parse_input_value(&json!({"format":runner::ACTIONS_FORMAT,"actions":[{"op":"cast_scroll","item":"Leaf"}]})).unwrap();
        assert!(!runner::applies_now(&input.actions[0]));
        let t = runner::run(&f.0, &f.1, &f.2, &input).unwrap();
        assert_eq!(
            t["steps"][0]["error"],
            "enchanted scrolls require live cast_scroll input"
        );
    }
}

#[test]
fn two_script_slots_cost_one_copy() {
    let f = fixture(0x8710, "Paper\0", Some(0), false);
    let t = play(
        &f,
        "Leaf",
        2,
        json!([{"op":"cast_scroll","item":"Leaf"},count("Leaf")]),
        json!([]),
    );
    assert!(t["steps"][0]["error"].is_null(), "{}", t["steps"]);
    assert_eq!(
        t["observations"].as_array().unwrap().last().unwrap()["count"],
        1
    );
    assert_eq!(
        events(&t)
            .iter()
            .filter(|e| e["kind"] == "item_removed")
            .count(),
        1
    );
    assert_eq!(
        events(&t)
            .iter()
            .filter(|e| e["kind"] == "effect_started")
            .count(),
        2
    );
}
