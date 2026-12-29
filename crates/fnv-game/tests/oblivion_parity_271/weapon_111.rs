use super::*;
use fnv_game::{oblivion_magic::OblivionMagicData, runner};
use serde_json::{json, Value};
use std::sync::Arc;

type Fixture = (GameData, FormStore, RefTable);

fn load(plugins: Vec<Plugin>) -> Fixture {
    let catalog = OblivionMagicData::load_from_load_order(&LoadOrder::new(&plugins).unwrap()).unwrap();
    let (mut data, forms, refs) = build_from_plugins(true, plugins);
    data.headless_magic = Some(Arc::new(catalog));
    (data, forms, refs)
}

fn play(f: &Fixture, given: Value, actions: Value) -> Value {
    let input = runner::parse_input_value(&json!({
        "format": runner::ACTIONS_FORMAT, "given": given, "actions": actions
    }))
    .unwrap();
    let trace = runner::run(&f.0, &f.1, &f.2, &input).unwrap();
    assert_eq!(trace["given_errors"], json!([]));
    trace
}

fn starts<'a>(trace: &'a Value, source: &str) -> Vec<&'a Value> {
    trace["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["kind"] == "effect_started" && e["source"] == source)
        .collect()
}

#[test]
fn installed_equipped_hit_requires_real_equipment() {
    let Some(root) = std::env::var_os("NVF_OBLIVION_DATA") else {
        return;
    };
    let mut dir = std::path::PathBuf::from(root);
    if dir.join("Data").is_dir() {
        dir.push("Data");
    }
    let f = load(vec![Plugin::open(dir.join("Oblivion.esm")).unwrap()]);
    let item = "0x0003FBCE";
    let target = "0x000359BF";
    let source = "0x0003FBCD";
    let go = json!({"op":"move_player","to":target});
    let hit = json!({"op":"hit","target":target,"weapon":item,"damage":1,"label":"strike"});
    let given = json!([{"kind":"item_count","of":"player","item":item,"count":1}]);
    for inventory in [json!([]), given.clone()] {
        let t = play(&f, inventory, json!([go, hit]));
        assert!(starts(&t, source).is_empty());
    }
    let t = play(&f, given, json!([go,{"op":"equip_item","item":item},hit]));
    assert!(
        t["steps"].as_array().unwrap().iter().all(|s| s.get("error").is_none()),
        "{}",
        t["steps"]
    );
    assert_eq!(
        t["observations"].as_array().unwrap().last().unwrap()["died"],
        false,
        "{}",
        t["observations"]
    );
    assert_eq!(t["observations"][0]["equipped"], true);
    let effects = starts(&t, source);
    assert_eq!(effects.len(), 1, "{}", t["observations"]);
    assert_eq!(effects[0]["target"], target);
}

fn synthetic(b: u32, kind: u32, patch: &str) -> Fixture {
    use fnv_game::game::event;
    let shifted = b == 0x01009200;
    let mut plugins = Vec::new();
    let mut raw = tes4_header_with_masters(true, 16, if shifted { &["Prefix.esm"] } else { &[] });
    if shifted {
        let mut prefix = tes4_header_with_masters(true, 3, &[]);
        prefix.extend(player_groups(true).concat());
        plugins.push(Plugin::parse(&prefix, "Prefix.esm".into()).unwrap());
    } else {
        raw.extend(player_groups(true).concat());
    }
    let label = if b == 0x8100 {
        b"Sample\0".as_slice()
    } else {
        b"Objet\0"
    };
    let record = |tag, id, body: &[u8]| grup_top(tag, &rec(tag, id, 0, body, true), true);
    let mut m = [0; 64];
    m[4..8].copy_from_slice(&1f32.to_le_bytes());
    raw.extend(record(
        b"MGEF",
        b,
        &[sub(b"EDID", b"SEFF\0"), sub(b"DATA", &m)].concat(),
    ));
    let script = |block, slot, stage| build_event_setstage_scda(block, &[], slot, stage);
    let mut listener = script(event::ON_HIT_WITH, 1, 11);
    if patch == "disarm" {
        // OnHitWith: Player.UnequipItem First, using slots 3 and 4.
        listener.truncate(14);
        listener.extend([28, 0, 3, 0, 0xEF, 0x10, 5, 0, 1, 0, b'r', 4, 0, 17, 0, 0, 0]);
        listener[10..14].copy_from_slice(&13u32.to_le_bytes());
    }
    listener.extend_from_slice(&script(event::ON_MAGIC_EFFECT_HIT, 2, 21)[4..]);
    raw.extend(grup_top(
        b"SCPT",
        &[
            scpt_rec(
                b + 1,
                "Pulse",
                &script(event::SCRIPT_EFFECT_START, 1, 17),
                &[b + 10],
                256,
                true,
            ),
            scpt_rec(b + 2, "Observe", &listener, &[b + 11, b + 12, 0x14, b + 6], 0, true),
        ]
        .concat(),
        true,
    ));
    for (id, stage) in [(b + 10, 17i16), (b + 11, 11), (b + 12, 21)] {
        raw.extend(record(
            b"QUST",
            id,
            &[
                sub(b"EDID", format!("Signal{id}\0").as_bytes()),
                sub(b"INDX", &stage.to_le_bytes()),
                sub(b"QSDT", &[0]),
            ]
            .concat(),
        ));
    }
    let mut stats = [0; 33];
    stats[21..25].copy_from_slice(&100u32.to_le_bytes());
    raw.extend(record(
        b"NPC_",
        b + 3,
        &[
            sub(b"EDID", b"Receiver\0"),
            sub(b"FULL", label),
            sub(b"ACBS", &[0; 16]),
            sub(b"DATA", &stats),
            sub(b"SCRI", &(b + 2).to_le_bytes()),
        ]
        .concat(),
    ));
    raw.extend(headless_ops::placed(b + 4, b + 3, true));
    for (id, name) in [(b + 6, b"First\0".as_slice()), (b + 7, b"Second\0")] {
        let mut body = make_tes4_weap(name, kind);
        body.extend(sub(b"FULL", label));
        if id == b + 6 {
            body.extend(sub(b"ENAM", &(b + 8).to_le_bytes()));
        }
        raw.extend(record(b"WEAP", id, &body));
    }
    let ench = |mode: &str| {
        let mut enit = [0; 16];
        enit[0] = if mode == "apparel" { 3 } else { 2 };
        enit[8] = u8::from(mode == "paid");
        let mut body = [sub(b"EDID", b"Contact\0"), sub(b"ENIT", &enit)].concat();
        for n in 0..if matches!(mode, "mixed" | "pair") { 2 } else { 1 } {
            let mut e = [0; 24];
            e[..4].copy_from_slice(b"SEFF");
            e[8] = u8::from(mode == "area");
            e[16] = if mode == "mixed" && n == 1 { 2 } else { 1 };
            let mut sc = [0; 16];
            sc[..4].copy_from_slice(&(b + 1).to_le_bytes());
            body.extend(sub(b"EFID", b"SEFF"));
            body.extend(sub(b"EFIT", &e));
            if mode != "absent" {
                body.extend(sub(b"SCIT", &sc));
            }
        }
        grup_top(
            b"ENCH",
            &rec(b"ENCH", b + 8, if mode == "deleted" { 0x20 } else { 0 }, &body, true),
            true,
        )
    };
    raw.extend(ench(""));
    plugins.push(Plugin::parse(&raw, "Origin.esm".into()).unwrap());
    if !patch.is_empty() {
        let mut bytes = tes4_header_with_masters(true, 1, &["Origin.esm"]);
        bytes.extend(ench(patch));
        plugins.push(Plugin::parse(&bytes, "Winner.esp".into()).unwrap());
    }
    load(plugins)
}

fn exercise(f: &Fixture, b: u32, damage: f64, wear: &str, repeat: bool) -> Value {
    let target = FormId(b + 4).to_string();
    let hit = json!({"op":"hit","target":target,"weapon":"First","damage":damage,"label":"strike"});
    let mut actions = vec![
        json!({"op":"move_player","to":target}),
        json!({"op":"equip_item","item":wear}),
        json!({"op":"save_load"}),
        hit.clone(),
        json!({"op":"save_load"}),
    ];
    if repeat {
        actions.push(hit);
    }
    let t = play(
        f,
        json!([{"kind":"item_count","of":"player","item":wear,"count":1}]),
        json!(actions),
    );
    assert!(
        t["steps"].as_array().unwrap().iter().all(|s| s.get("error").is_none()),
        "{}",
        t["steps"]
    );
    t
}

#[test]
fn remapped_translated_strikes_and_listeners_survive_cold_restore() {
    for (b, kind) in [(0x8100, 0), (0x01009200, 3)] {
        let f = synthetic(b, kind, "");
        let t = exercise(&f, b, 1., "First", true);
        let effects = starts(&t, &FormId(b + 8).to_string());
        assert!(t["final"]["player"]["oblivion"]["magicka"].is_number());
        let plain = exercise(&f, b, 1., "Second", true);
        assert_eq!(
            t["final"]["player"]["oblivion"]["magicka"],
            plain["final"]["player"]["oblivion"]["magicka"]
        );
        assert_eq!(effects.len(), 2, "{}", t["observations"]);
        let events = t["events"].as_array().unwrap();
        for e in effects {
            assert_eq!(e["target"], FormId(b + 4).to_string());
            assert_eq!(
                events
                    .iter()
                    .filter(|x| x["kind"] == "effect_finished" && x["id"] == e["id"])
                    .count(),
                1
            );
        }
        for stage in [11, 17, 21] {
            assert_eq!(
                events
                    .iter()
                    .filter(|e| e["kind"] == "stage_set" && e["stage"] == stage)
                    .count(),
                1,
                "{stage} {events:?}"
            );
        }
        for block in ["OnHitWith", "onMagicEffectHit"] {
            assert_eq!(
                events.iter().filter(|e| e["block"] == block).count(),
                2,
                "{block} {events:?}"
            );
        }
        assert!(!events.iter().any(|e| e["kind"] == "call_failed"));
    }
}

#[test]
fn winning_slots_are_preflighted_together_before_dispatch() {
    let b = 0x8100;
    for patch in [
        "disarm", "mixed", "area", "paid", "apparel", "absent", "deleted", "pair",
    ] {
        let t = exercise(&synthetic(b, 0, patch), b, 1., "First", false);
        if patch == "paid" || patch == "disarm" {
            assert!(
                t["observations"][1]["enchantment_refused"].is_string(),
                "{}",
                t["observations"]
            );
        }
        assert_eq!(
            starts(&t, &FormId(b + 8).to_string()).len(),
            if patch == "pair" { 2 } else { 0 },
            "{patch} {}",
            t["observations"]
        );
    }
}

#[test]
fn disallowed_equipment_and_ineligible_hits_keep_physical_path() {
    let b = 0x8100;
    for (kind, wear, damage, catalog) in [
        (4, "First", 1., true),
        (5, "First", 1., true),
        (0, "Second", 1., true),
        (0, "First", 0., true),
        (0, "First", 5000., true),
        (0, "First", 1., false),
    ] {
        let mut f = synthetic(b, kind, "");
        if !catalog {
            f.0.headless_magic = None;
        }
        let t = exercise(&f, b, damage, wear, false);
        assert!(starts(&t, &FormId(b + 8).to_string()).is_empty());
    }
}

#[test]
fn live_and_nonplayer_hits_do_not_own_standalone_strikes() {
    let b = 0x8100;
    let f = synthetic(b, 0, "");
    let target = FormId(b + 4);
    let weapon = FormId(b + 6);
    let mut g = Game::new(
        &f.0,
        World::new(&f.1, &f.2, SimConfig::default()),
        GameConfig::default(),
    );
    g.world.add_item(FormId::PLAYER_REF, weapon, 1).unwrap();
    g.world.equip(FormId::PLAYER_REF, weapon).unwrap();
    let mut state = runner::Applier::default();
    for a in [
        json!({"op":"move_player","to":target}),
        json!({"op":"hit","weapon":weapon,"target":target,"damage":1}),
    ] {
        runner::apply_now(&mut g, &mut state, &runner::parse_action_value(&a).unwrap()).unwrap();
    }
    assert!(g
        .events
        .iter()
        .any(|e| matches!(e.kind, fnv_game::trace::EventKind::BlockRun { .. })));
    assert!(!g
        .events
        .iter()
        .any(|e| matches!(e.kind, fnv_game::trace::EventKind::EffectStarted { .. })));
    let t = play(
        &f,
        json!([{"kind":"item_count","of":"player","item":"First","count":1}]),
        json!([{"op":"move_player","to":target},{"op":"equip_item","item":"First"},
            {"op":"hit","attacker":target,"target":target,"damage":1,"weapon":"First"}]),
    );
    assert!(starts(&t, &FormId(b + 8).to_string()).is_empty());
}

#[test]
fn broken_weapon_and_unavailable_or_immune_recipients_cannot_trigger_magic() {
    let b = 0x8100;
    let f = synthetic(b, 0, "");
    let target = FormId(b + 4);
    for gate in [
        json!({"op":"call","line":"player.SetWeaponHealthPerc 0"}),
        json!({"op":"disable","target":target}),
        json!({"op":"kill","target":target}),
        json!({"op":"call","line":"0x00008104.SetGhost 1"}),
    ] {
        let t = play(
            &f,
            json!([{"kind":"item_count","of":"player","item":"First","count":1}]),
            json!([{"op":"move_player","to":target},{"op":"equip_item","item":"First"},gate,
                {"op":"hit","target":target,"weapon":"First","damage":1,"label":"strike"}]),
        );
        assert!(
            t["steps"].as_array().unwrap().iter().all(|s| s.get("error").is_none()),
            "{}",
            t["steps"]
        );
        assert!(starts(&t, &FormId(b + 8).to_string()).is_empty(), "{gate}");
    }
}
