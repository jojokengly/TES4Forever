use super::headless_ops_2::{effect, placed, room};
use super::*;
use fnv_game::{game::event, runner};
use serde_json::{json, Value as Json};

fn shop(b: u32, patch: Option<&str>) -> (GameData, FormStore, RefTable) {
    let mut bytes = tes4_header_with_masters(true, 24, &[]);
    bytes.extend(player_groups(true).concat());
    let vendor = market(&mut bytes, b, 25);
    let mut plugins = vec![Plugin::parse(&bytes, "Shop.esm".into()).unwrap()];
    if let Some(kind) = patch {
        let mut extra = tes4_header_with_masters(true, 1, &["Shop.esm"]);
        extra.extend(vendor(kind));
        if kind == "threshold" {
            let setting = [
                sub(b"EDID", b"iLowResponsiblityLevel\0"),
                sub(b"DATA", &10i32.to_le_bytes()),
            ]
            .concat();
            extra.extend(grup_top(
                b"GMST",
                &rec(b"GMST", 0x01000912, 0, &setting, true),
                true,
            ));
        }
        plugins.push(Plugin::parse(&extra, "Override.esp".into()).unwrap());
    }
    build_from_plugins(true, plugins)
}

fn clean_vm(t: &Json) {
    assert_eq!(t["given_errors"], json!([]));
    let faults: Vec<_> = t["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| matches!(e["kind"].as_str(), Some("call_failed" | "script_error")))
        .collect();
    assert!(faults.is_empty(), "{faults:?}");
}

fn simulate(f: &(GameData, FormStore, RefTable), actions: Vec<Json>) -> Json {
    let input =
        runner::parse_input_value(&json!({"format":runner::ACTIONS_FORMAT,"actions":actions}))
            .unwrap();
    let t = runner::run(&f.0, &f.1, &f.2, &input).unwrap();
    clean_vm(&t);
    t
}

#[test]
fn owned_hand_and_chest_propagate_to_real_barter() {
    for (b, chest) in [(0x6510, false), (0x7900, true)] {
        let f = shop(b, None);
        let id = |i: u32| FormId(b + i).to_string();
        let mut actions = vec![
            json!({"op":"move_player","to":id(6)}),
            json!({"op":"player_activate","target":id(if chest{7}else{10})}),
        ];
        if chest {
            actions.push(json!({"op":"take_all"}));
        }
        let count = if chest { 2 } else { 1 };
        actions.extend([
            json!({"op":"save_load"}),
            json!({"op":"talk","actor":id(6),"topic":id(8)}),
            json!({"op":"sell_item","item":id(3),"count":count}),
            json!({"op":"save_load"}),
            json!({"op":"get_item_count","of":"player","item":"Coin","label":"gold"}),
            json!({"op":"get_item_count","of":id(6),"item":id(3),"label":"stock"}),
            json!({"op":"get_item_count","of":"player","item":id(3),"label":"left"}),
        ]);
        let t = simulate(&f, actions);
        assert!(
            t["steps"]
                .as_array()
                .unwrap()
                .iter()
                .all(|s| s["error"].is_null()),
            "{}",
            t["steps"]
        );
        let obs = |label: &str| {
            t["observations"]
                .as_array()
                .unwrap()
                .iter()
                .find(|o| o["label"] == label)
                .unwrap()
        };
        assert_eq!(obs("gold")["count"], 25 * count);
        assert_eq!(obs("stock")["count"], count);
        assert_eq!(obs("left")["count"], 0);
        assert_eq!(obs("sell_item")["stolen_gold"], 25 * count);
        assert_eq!(
            t["events"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|e| e["kind"] == "block_run" && e["block"] == "OnSell")
                .count(),
            1
        );
    }
}

#[test]
fn installed_stolen_goods_hand_to_fence() {
    let Some(path) = std::env::var_os("NVF_OBLIVION_DATA") else {
        return;
    };
    let mut bytes = tes4_header_with_masters(true, 40, &["Oblivion.esm"]);
    let _ = market(&mut bytes, 0x01006510, 49);
    let _ = market(&mut bytes, 0x01007900, 50);
    let f = build_from_plugins(
        true,
        vec![
            Plugin::open(std::path::PathBuf::from(path).join("Data/Oblivion.esm")).unwrap(),
            Plugin::parse(&bytes, "Workshop.esp".into()).unwrap(),
        ],
    );
    for (b, running, expected) in [
        (0x01006510u32, true, 49),
        (0x01007900, false, 50),
        (0x01007900, true, 50),
    ] {
        let id = |i: u32| FormId(b + i).to_string();
        let input = runner::parse_input_value(&json!({
            "format":runner::ACTIONS_FORMAT,"given":[
                {"kind":"quest","quest":"TGStolenGoods","running":true,"stage":0},
                {"kind":"quest","quest":"TG02Taxes","running":running,"stage":0}
            ],"actions":[
                {"op":"move_player","to":id(6)},{"op":"player_activate","target":id(10)},
                {"op":"talk","actor":id(6),"topic":id(8)},{"op":"sell_item","index":0},
                {"op":"end_talk"},{"op":"save_load"},{"op":"wait_frames","frames":660},
                {"op":"get_quest","quest":"TGStolenGoods","fields":["stage"],"label":"gate"}
            ]
        }))
        .unwrap();
        let t = runner::run(&f.0, &f.1, &f.2, &input).unwrap();
        clean_vm(&t);
        assert!(
            t["steps"]
                .as_array()
                .unwrap()
                .iter()
                .all(|s| s["error"].is_null()),
            "{}",
            t["steps"]
        );
        let obs = t["observations"].as_array().unwrap();
        assert_eq!(
            obs.iter().find(|x| x["label"] == "sell_item").unwrap()["stolen_gold"],
            expected
        );
        assert_eq!(
            obs.last().unwrap()["stage"],
            if running && expected == 50 { 25 } else { 0 },
            "{obs:?}"
        );
    }
    let actions = vec![
        json!({"op":"dismiss_message_boxes","max":16,"wait_frames":2}),
        json!({"op":"move_player","to":"0x0001F035"}),
        json!({"op":"player_activate","target":"0x0001F035"}),
        json!({"op":"move_player","to":"0x00036285"}),
        json!({"op":"talk","actor":"0x00036285"}),
        json!({"op":"sell_item","item":"0x00025226"}),
        json!({"op":"save_load"}),
        json!({"op":"call","line":"GetAmountSoldStolen","label":"total"}),
    ];
    let input = runner::parse_input_value(&json!({
        "format":runner::ACTIONS_FORMAT, "new_game":true,
        "given":[{"kind":"global","name":"GameHour","value":12},
                 {"kind":"faction","faction":"ThievesGuild","rank":1}],
        "actions":actions
    }))
    .unwrap();
    let t = runner::run(&f.0, &f.1, &f.2, &input).unwrap();
    clean_vm(&t);
    assert!(
        t["steps"]
            .as_array()
            .unwrap()
            .iter()
            .all(|s| s["error"].is_null()),
        "{} {}",
        t["steps"],
        t["observations"]
    );
    let obs = t["observations"].as_array().unwrap();
    let sale = obs.iter().find(|x| x["label"] == "sell_item").unwrap();
    assert!(sale["stolen_gold"].as_i64().unwrap() > 0);
    assert_eq!(
        obs.last().unwrap()["value"].as_f64(),
        sale["stolen_gold"].as_f64()
    );
}

#[test]
fn live_host_owns_pickup_reporting_and_container_owner_is_not_item_metadata() {
    let b = 0x6510;
    let (data, forms, refs) = shop(b, None);
    let mut g = Game::new(
        &data,
        World::new(&forms, &refs, SimConfig::default()),
        GameConfig::default(),
    );
    let pc = FormId::PLAYER_REF;
    let item = FormId(b + 3);
    let hand = FormId(b + 10);
    let chest = FormId(b + 7);
    assert_eq!(g.owned_by_other(chest).unwrap().owner, FormId(b + 2));
    let action =
        runner::parse_action_value(&json!({"op":"player_activate","target":hand.to_string()}))
            .unwrap();
    runner::apply_now(&mut g, &mut runner::Applier::default(), &action).unwrap();
    assert_eq!(g.world.transfer(chest, pc, item, 2).unwrap(), 2);
    let mut rows: Vec<_> = g
        .world
        .inspect_inventory(pc)
        .unwrap()
        .groups()
        .filter(|r| r.0 == item)
        .map(|(_, e, n)| (e.owner, n))
        .collect();
    rows.sort();
    assert_eq!(rows, [(None, 2), (Some(FormId(b + 2)), 1)]);
    assert!(g.oblivion_scripts.stolen_items.is_empty());
    assert_eq!(g.oblivion_world.stolen_inventory.count(item), 0);
}

fn market(bytes: &mut Vec<u8>, b: u32, cap: u8) -> impl Fn(&str) -> Vec<u8> {
    bytes.extend(effect(b, event::ON_SELL));
    let vendor = move |kind: &str| {
        let mut ai = [0u8; 12];
        ai[3] = if kind == "honest" { 50 } else { 10 };
        if kind != "no_service" {
            ai[4..8].copy_from_slice(&(1u32 << 10).to_le_bytes());
        }
        let mut stats = [0; 33];
        stats[17] = 25;
        stats[21] = 99;
        stats[32] = 50;
        let mut acbs = [0; 16];
        acbs[8] = if kind == "empty" { 0 } else { cap };
        acbs[10] = 1;
        let mut body = [
            sub(b"FULL", b"Trader\0"),
            sub(b"AIDT", &ai),
            sub(b"DATA", &stats),
            sub(b"SCRI", &(b + 1).to_le_bytes()),
        ]
        .concat();
        if kind != "missing" {
            body.extend(sub(b"ACBS", &acbs));
        }
        grup_top(b"NPC_", &rec(b"NPC_", b + 2, 0, &body, true), true)
    };
    bytes.extend(vendor("base"));
    let coin = |id, value: i32, label: &[u8]| {
        rec(
            b"MISC",
            id,
            0,
            &[
                sub(b"EDID", label),
                sub(b"FULL", label),
                sub(b"DATA", &[value.to_le_bytes(), [0; 4]].concat()),
            ]
            .concat(),
            true,
        )
    };
    bytes.extend(grup_top(
        b"MISC",
        &[
            if b >> 24 == 0 {
                coin(GOLD_001.0, 1, b"Coin\0")
            } else {
                vec![]
            },
            coin(
                b + 3,
                500,
                if b == 0x6510 { b"Token\0" } else { b"Jeton\0" },
            ),
        ]
        .concat(),
        true,
    ));
    let chest = [
        sub(b"DATA", &[0; 5]),
        sub(
            b"CNTO",
            &[(b + 3).to_le_bytes(), 2i32.to_le_bytes()].concat(),
        ),
    ]
    .concat();
    bytes.extend(grup_top(
        b"CONT",
        &rec(b"CONT", b + 4, 0, &chest, true),
        true,
    ));
    let owner = sub(b"XOWN", &(b + 2).to_le_bytes());
    bytes.extend(room(
        b + 5,
        &[
            placed(true, b + 6, b + 2, &[]),
            placed(false, b + 7, b + 4, &owner),
            placed(false, b + 10, b + 3, &owner),
            placed(false, b + 11, b + 3, &[]),
        ]
        .concat(),
    ));
    let info = [
        sub(b"DATA", &[0; 3]),
        sub(b"TRDT", &[0; 16]),
        sub(b"NAM1", b"Trade\0"),
    ]
    .concat();
    bytes.extend(grup_top(
        b"DIAL",
        &[
            rec(b"DIAL", b + 8, 0, &sub(b"DATA", &[0]), true),
            grup_children(b + 8, 7, &rec(b"INFO", b + 9, 0, &info, true), true),
        ]
        .concat(),
        true,
    ));
    vendor
}

#[test]
fn ordinary_sales_and_rejections_are_exact() {
    let b = 0x6510;
    let id = |i: u32| FormId(b + i).to_string();
    for (patch, mode) in [
        (Some("honest"), "clean"),
        (Some("honest"), "stolen"),
        (Some("empty"), "empty"),
        (Some("missing"), "missing"),
        (Some("no_service"), "service"),
        (None, "short"),
        (None, "zero"),
        (None, "mixed"),
        (None, "cancel"),
        (None, "absent"),
        (None, "grant"),
        (None, "overflow"),
        (None, "stale"),
        (None, "disabled"),
        (None, "stock_full"),
        (Some("threshold"), "fence_limit"),
    ] {
        let f = shop(b, patch);
        let mut a = vec![json!({"op":"move_player","to":id(6)})];
        let clean = matches!(mode, "clean" | "grant");
        if mode == "grant" {
            a.push(json!({"op":"add_item","item":id(3),"count":1,"to":"player"}));
        } else if mode != "absent" {
            a.push(json!({"op":"player_activate","target":id(if clean{11}else{10})}));
        }
        if mode == "mixed" {
            a.push(json!({"op":"player_activate","target":id(11)}));
        }
        if mode == "stale" {
            a.push(json!({"op":"remove_item","from":"player","item":id(3),"count":1}));
            a.push(json!({"op":"player_activate","target":id(11)}));
        }
        if mode == "stock_full" {
            a.push(json!({"op":"add_item","to":id(6),"item":id(3),"count":i32::MAX}));
        }
        if mode == "overflow" {
            a.push(json!({"op":"add_item","item":"Coin","count":i32::MAX,"to":"player"}));
        }
        a.push(json!({"op":"talk","actor":id(6),"topic":id(8)}));
        if mode == "cancel" {
            a.push(json!({"op":"end_talk"}));
        }
        if mode == "disabled" {
            a.push(json!({"op":"disable","target":id(6)}));
        }
        let slot = a.len();
        let count = match mode {
            "short" => 2,
            "zero" => 0,
            _ => 1,
        };
        a.extend([
            json!({"op":"sell_item","name":"Token","count":count}),
            json!({"op":"get_item_count","of":"player","item":"Coin","label":"cash"}),
            json!({"op":"get_item_count","of":"player","item":id(3),"label":"held"}),
            json!({"op":"get_item_count","of":id(6),"item":id(3),"label":"stock"}),
            json!({"op":"call","line":"GetAmountSoldStolen","label":"credit"}),
        ]);
        let t = simulate(&f, a);
        let at = |key: &str| {
            t["observations"]
                .as_array()
                .unwrap()
                .iter()
                .find(|o| o["label"] == key)
                .unwrap()
        };
        for (i, s) in t["steps"].as_array().unwrap().iter().enumerate() {
            assert_eq!(s["error"].is_string(), i == slot && !clean, "{mode}: {s}");
        }
        assert_eq!(
            at("cash")["count"],
            if clean {
                25
            } else if mode == "overflow" {
                i32::MAX
            } else {
                0
            }
        );
        assert_eq!(
            at("stock")["count"],
            if mode == "stock_full" {
                i32::MAX
            } else {
                i32::from(clean)
            }
        );
        assert_eq!(
            at("held")["count"],
            if clean || mode == "absent" {
                0
            } else if mode == "mixed" {
                2
            } else {
                1
            }
        );
        assert_eq!(at("credit")["value"].as_f64(), Some(0.0));
        assert_eq!(
            t["events"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|e| e["kind"] == "block_run" && e["block"] == "OnSell")
                .count(),
            usize::from(clean)
        );
    }
}

#[test]
fn repeated_units_keep_the_ceiling_and_cannot_resell_a_missing_copy() {
    let b = 0x7810;
    let f = shop(b, None);
    let id = |i: u32| FormId(b + i).to_string();
    let sale = json!({"op":"sell_item","item":"Jeton"});
    let t = simulate(
        &f,
        vec![
            json!({"op":"move_player","to":id(6)}),
            json!({"op":"player_activate","target":id(7)}),
            json!({"op":"take_all"}),
            json!({"op":"talk","actor":id(6),"topic":id(8)}),
            sale.clone(),
            json!({"op":"end_talk"}),
            json!({"op":"save_load"}),
            json!({"op":"talk","actor":id(6),"topic":id(8)}),
            sale.clone(),
            sale,
            json!({"op":"get_item_count","of":"player","item":"Coin","label":"cash"}),
            json!({"op":"call","line":"GetAmountSoldStolen","label":"credit"}),
        ],
    );
    let errors: Vec<_> = t["steps"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|s| s["error"].is_string())
        .map(|s| s["step"].as_u64().unwrap())
        .collect();
    assert_eq!(errors, [9], "{}", t["steps"]);
    let obs = t["observations"].as_array().unwrap();
    assert_eq!(
        obs.iter().find(|x| x["label"] == "cash").unwrap()["count"],
        50
    );
    assert_eq!(obs.last().unwrap()["value"].as_f64(), Some(50.));
    assert_eq!(
        t["events"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["kind"] == "block_run" && e["block"] == "OnSell")
            .count(),
        2
    );
}

#[test]
fn action_stays_standalone_tes4_only() {
    let raw = json!({"op":"sell_item","index":0});
    assert!(!runner::applies_now(
        &runner::parse_action_value(&raw).unwrap()
    ));
    for name in ["Fallout3.esm", "FalloutNV.esm", "TaleOfTwoWastelands.esm"] {
        let mut bytes = tes4_header_with_masters(false, 8, &[]);
        bytes.extend(player_groups(false).concat());
        let f = build_from_plugins(false, vec![Plugin::parse(&bytes, name.into()).unwrap()]);
        let t = simulate(&f, vec![raw.clone()]);
        assert_eq!(
            t["steps"][0]["error"],
            "this action requires live pilot input"
        );
        assert!(t["observations"].as_array().unwrap().is_empty());
    }
}
