use super::*;
use fnv_game::{
    game::{event, InstKey, RunCtx},
    runner,
    trace::EventKind,
};
use serde_json::json;

#[test]
fn installed_early_and_after_acceptance() {
    let Some(root) = std::env::var_os("NVF_OBLIVION_DATA") else {
        return;
    };
    let mut dir = std::path::PathBuf::from(root);
    if dir.join("Data").is_dir() {
        dir.push("Data");
    }
    let (data, forms, refs) =
        build_from_plugins(true, vec![Plugin::open(dir.join("Oblivion.esm")).unwrap()]);
    let go = |id: &str| json!({"op":"move_player","to":id});
    let hand = |id: &str| json!({"op":"player_activate","target":id});
    let dismiss = json!({"op":"dismiss_message_boxes","max":20,"wait_frames":4});
    for (accepted, pickup) in [(false, true), (true, false), (true, true)] {
        let mut ops = vec![hand("0x000133BD"), dismiss.clone()];
        if accepted {
            ops.extend([
                go("0x00079F4D"),
                hand("0x00079F4D"),
                dismiss.clone(),
                go("0x0001586E"),
                json!({"op":"talk","actor":"0x0001586E","topic":"0x0004340A"}),
                dismiss.clone(),
                json!({"op":"wait_talk","max_frames":3000}),
                json!({"op":"end_talk"}),
                dismiss.clone(),
            ]);
        }
        ops.push(go("0x0006D0F2"));
        if pickup {
            ops.push(hand("0x0006D0F2"));
        }
        ops.extend([
            dismiss.clone(),
            json!({"op":"get_item_count","of":"player","item":"0x0006D0F3","label":"held"}),
            json!({"op":"save_load"}),
        ]);
        let input = runner::parse_input_value(&json!({
            "format": runner::ACTIONS_FORMAT,
            "given": [
                {"kind":"quest","quest":"SE01Door","stage":201,"completed":true,"vars":{"GatespeechVAR":4}},
                {"kind":"quest","quest":"SE02","stage":5,"running":true},
                {"kind":"global","name":"GameHour","value":12},
                {"kind":"place","ref":"player","cell":"0x00023777","pos":[89285,-34215,736]}
            ],
            "actions": ops
        })).unwrap();
        let t = runner::run(&data, &forms, &refs, &input).unwrap();
        assert_eq!(t["given_errors"], json!([]));
        let events = t["events"].as_array().unwrap();
        let errors: Vec<_> = events
            .iter()
            .filter(|e| matches!(e["kind"].as_str(), Some("call_failed" | "script_error")))
            .collect();
        let stages: Vec<_> = events
            .iter()
            .filter(|e| e["kind"] == "stage_set" && e["quest"] == "0x0004340C")
            .map(|e| e["stage"].as_i64().unwrap())
            .collect();
        assert!(
            t["steps"]
                .as_array()
                .unwrap()
                .iter()
                .all(|s| s["error"].is_null()),
            "{} {stages:?}",
            t["steps"]
        );
        assert!(
            errors.is_empty(),
            "{} faults {:?} {stages:?}",
            errors.len(),
            errors.first()
        );
        assert_eq!(
            stages,
            match (accepted, pickup) {
                (true, true) => vec![20, 53],
                (true, false) => vec![20],
                _ => vec![],
            }
        );
        assert_eq!(
            t["observations"]
                .as_array()
                .unwrap()
                .iter()
                .find(|o| o["label"] == "held")
                .unwrap()["count"],
            i32::from(pickup)
        );
    }
}

fn command(op: u16, data: &[u8]) -> Vec<u8> {
    [
        op.to_le_bytes().as_slice(),
        &(data.len() as u16).to_le_bytes(),
        data,
    ]
    .concat()
}
fn fixture(b: u32, tes4: bool, patch: bool) -> (GameData, FormStore, RefTable) {
    scripted(b, tes4, patch, &[])
}

fn scripted(b: u32, tes4: bool, patch: bool, tail: &[u8]) -> (GameData, FormStore, RefTable) {
    let mut raw = tes4_header_with_masters(tes4, 10, &[]);
    raw.extend(player_groups(tes4).concat());
    let script = |first: u32| {
        let mut code = command(29, &[]);
        for ev in [event::ON_ADD, event::ON_DROP] {
            let mut body = vec![];
            for (slot, operand, explicit) in
                [(1, 1, false), (2, 2, false), (3, 3, false), (4, 3, true)]
            {
                let mut expr = if explicit {
                    b" r\x03\0X".to_vec()
                } else {
                    b" X".to_vec()
                };
                expr.extend(command(0x1048, &[1, 0, b'r', operand, 0]));
                body.extend(command(
                    21,
                    &[
                        &[b'f', slot, 0][..],
                        &(expr.len() as u16).to_le_bytes(),
                        &expr,
                    ]
                    .concat(),
                ));
            }
            body.extend_from_slice(tail);
            body.extend(command(17, &[]));
            code.extend(command(
                16,
                &[
                    ev.to_le_bytes().as_slice(),
                    &(body.len() as u32).to_le_bytes(),
                ]
                .concat(),
            ));
            code.extend(body);
        }
        let header: Vec<_> = [0, 3, code.len() as u32, 4, if tes4 { 0 } else { 1 << 16 }]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect();
        let mut sc = [
            sub(b"EDID", b"Identify\0"),
            sub(b"SCHR", &header),
            sub(b"SCDA", &code),
        ]
        .concat();
        for i in 1..=4 {
            let mut local = [0; 24];
            local[0] = i;
            sc.extend(sub(b"SLSD", &local));
            sc.extend(sub(b"SCVR", format!("Read{i}\0").as_bytes()));
        }
        for id in [first, b + 1, FormId::PLAYER_REF.0] {
            sc.extend(sub(b"SCRO", &id.to_le_bytes()));
        }
        grup_top(b"SCPT", &rec(b"SCPT", b + 2, 0, &sc, tes4), tes4)
    };
    raw.extend(script(b));
    let name = if b & 1 == 0 {
        b"Token\0".as_slice()
    } else {
        b"Jeton\0"
    };
    let item = |id| {
        rec(
            b"MISC",
            id,
            0,
            &[
                sub(b"FULL", name),
                sub(b"SCRI", &(b + 2).to_le_bytes()),
                sub(b"DATA", &[0; 8]),
            ]
            .concat(),
            tes4,
        )
    };
    raw.extend(grup_top(b"MISC", &[item(b), item(b + 1)].concat(), tes4));
    if tes4 {
        raw.extend(grup_top(
            b"NPC_",
            &rec(b"NPC_", b + 4, 0, &sub(b"EDID", b"Carrier\0"), true),
            true,
        ));
        raw.extend(headless_ops::placed(b + 3, b + 4, true));
    }
    let mut plugins = vec![Plugin::parse(&raw, "Source.esm".into()).unwrap()];
    if patch {
        // The override loads after an unrelated master, not next to its source.
        plugins.push(
            Plugin::parse(&tes4_header_with_masters(tes4, 0, &[]), "Other.esm".into()).unwrap(),
        );
        let mut p = tes4_header_with_masters(tes4, 1, &["Source.esm"]);
        p.extend(script(b + 1));
        plugins.push(Plugin::parse(&p, "Later.esp".into()).unwrap());
    }
    build_from_plugins(tes4, plugins)
}
fn failures(g: &Game) -> usize {
    g.events
        .iter()
        .filter(|e| matches!(e.kind, EventKind::CallFailed { .. }))
        .count()
}
#[test]
fn identical_labels_distinct_bases_and_explicit_caller() {
    for (b, patch) in [(0x6700, false), (0x8101, false), (0x8101, true)] {
        let (d, f, r) = fixture(b, true, patch);
        let mut g = Game::new(
            &d,
            World::new(&f, &r, SimConfig::default()),
            GameConfig::default(),
        );
        for holder in [FormId::PLAYER_REF, FormId(b + 3)] {
            for item in [FormId(b), FormId(b + 1)] {
                let key = InstKey::Item { holder, item };
                g.world.add_item(holder, item, 1).unwrap();
                g.added_item_events(holder, item, 1);
                assert_eq!(failures(&g), 0, "{:?}", g.events);
                let expected = if item.0 == b {
                    [!patch, false, false, true]
                } else {
                    [patch, true, false, true]
                };
                for (i, x) in expected.into_iter().enumerate() {
                    assert_eq!(g.var(key, i as u16 + 1).num(), if x { 1. } else { 0. });
                }
            }
        }
    }
}
#[test]
fn stale_mismatch_other_events_and_fallout_preserve_failure() {
    for tes4 in [false, true] {
        let b = 0x7900;
        let (d, f, r) = fixture(b, tes4, false);
        let mut g = Game::new(
            &d,
            World::new(&f, &r, SimConfig::default()),
            GameConfig::default(),
        );
        let holder = FormId::PLAYER_REF;
        let item = FormId(b);
        let key = InstKey::Item { holder, item };
        for (ev, action_ref) in [
            (event::ON_ADD, Some(holder)),
            (event::ON_ADD, None),
            (event::ON_ADD, Some(FormId(b + 3))),
            (event::ON_DROP, Some(holder)),
        ] {
            let n = failures(&g);
            assert!(g.run_event(
                key,
                FormId(b + 2),
                ev,
                None,
                RunCtx {
                    action_ref,
                    ..Default::default()
                }
            ));
            assert_eq!(failures(&g) - n, 3);
            if g.world.item_count(holder, item).unwrap() == 0 {
                g.world.add_item(holder, item, 1).unwrap();
            }
        }
        if !tes4 {
            let n = failures(&g);
            g.added_item_events(holder, item, 1);
            assert_eq!(failures(&g) - n, 3);
        }
    }
}

#[test]
fn transferred_copy_cold_restore_and_reacquisition() {
    use fnv_game::snapshot_serde::{snapshot_from_slice, snapshot_to_vec};
    let b = 0x7004;
    let (d, f, r) = fixture(b, true, false);
    let mut g = Game::new(
        &d,
        World::new(&f, &r, SimConfig::default()),
        GameConfig::default(),
    );
    let npc = FormId(b + 3);
    let item = FormId(b);
    let pc = FormId::PLAYER_REF;
    let key = InstKey::Item { holder: pc, item };
    g.world.add_item(npc, item, 1).unwrap();
    g.added_item_events(npc, item, 1);
    g.world.set_enabled(npc, false).unwrap();
    assert!(g.run_event(
        InstKey::Item { holder: npc, item },
        FormId(b + 2),
        event::ON_ADD,
        None,
        RunCtx {
            action_ref: Some(npc),
            ..Default::default()
        }
    ));
    assert_eq!(failures(&g), 3);
    g.world.set_enabled(npc, true).unwrap();
    assert_eq!(g.world.transfer(npc, pc, item, 1).unwrap(), 1);
    g.transferred_item_events(npc, pc, item, 1);
    assert_eq!(failures(&g), 3);
    assert_eq!(g.var(key, 1).num(), 1.);
    let snap =
        snapshot_from_slice(&snapshot_to_vec(&g.checked_snapshot().unwrap()).unwrap()).unwrap();
    let mut g = Game::restore(
        &d,
        World::restore(&f, &r, &snap.sim).unwrap(),
        GameConfig::default(),
        &snap,
    )
    .unwrap();
    assert_eq!(g.var(key, 1).num(), 1.);
    let receipts = |game: &Game| {
        game.events
            .iter()
            .filter(|e| matches!(&e.kind, EventKind::BlockRun{on:Some(who),..} if *who==pc))
            .count()
    };
    assert_eq!(receipts(&g), 0);
    g.world.add_item(pc, item, 1).unwrap();
    g.added_item_events(pc, item, 1);
    assert_eq!(receipts(&g), 1);
    assert_eq!(failures(&g), 0);
    assert_eq!(g.world.item_count(pc, item).unwrap(), 2);
    assert_eq!(g.var(key, 1).num(), 1.);
}

#[test]
fn identity_does_not_leak_into_other_calls() {
    let b = 0x8801;
    let tail = [
        command(0x1088, &[1, 0, b'r', 3, 0]),
        command(0x1022, &[]),
        command(0x1048, &[]),
    ]
    .concat();
    let (d, f, r) = scripted(b, true, false, &tail);
    let mut g = Game::new(
        &d,
        World::new(&f, &r, SimConfig::default()),
        GameConfig::default(),
    );
    let holder = FormId(b + 3);
    let item = FormId(b);
    g.world.add_item(holder, item, 1).unwrap();
    g.added_item_events(holder, item, 1);
    assert_eq!(g.var(InstKey::Item { holder, item }, 1).num(), 1.);
    assert!(g.present(holder));
    let rejected: Vec<_> = g
        .events
        .iter()
        .filter_map(|e| match &e.kind {
            EventKind::CallFailed { opcode, .. } => Some(opcode.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(rejected, ["0x1088", "0x1022", "0x1048"]);
}

#[test]
fn unbound_query_and_condition_do_not_infer_a_receipt() {
    let b = 0x6500;
    let (d, f, r) = fixture(b, true, false);
    let mut g = Game::new(
        &d,
        World::new(&f, &r, SimConfig::default()),
        GameConfig::default(),
    );
    let holder = FormId::PLAYER_REF;
    let item = FormId(b);
    g.world.add_item(holder, item, 1).unwrap();
    let mut ctx = make_ctx(0x1048, None);
    ctx.inst = Some(InstKey::Item { holder, item });
    ctx.action_ref = Some(holder);
    for condition in [false, true] {
        ctx.in_condition = condition;
        g.call_function(&ctx, &[ArgValue::Value(Value::Ref(b))]);
    }
    assert_eq!(failures(&g), 2);
    assert!(!g.item_event(holder, FormId(b + 99), event::ON_ADD, None));
}
