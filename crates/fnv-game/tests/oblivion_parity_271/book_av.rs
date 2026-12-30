use super::*;
use fnv_game::game::{event, InstKey, RunCtx};
use fnv_game::trace::EventKind;
const PC: FormId = FormId::PLAYER_REF;
fn cmd(op: u16, a: &[u8]) -> Vec<u8> {
    [op.to_le_bytes().as_slice(), &(a.len() as u16).to_le_bytes(), a].concat()
}
fn block(ev: u16, body: &[u8]) -> Vec<u8> {
    [
        cmd(
            16,
            &[ev.to_le_bytes().as_slice(), &(body.len() as u32).to_le_bytes()].concat(),
        ),
        body.to_vec(),
        cmd(17, &[]),
    ]
    .concat()
}
fn fixture(b: u32, tes4: bool, args: &[u8], raw: u16, value: i32) -> (GameData, FormStore, RefTable) {
    let mut code = cmd(29, &[]);
    code.extend(block(event::ON_ADD, &cmd(0x100d, args)));
    code.extend(block(event::ON_EQUIP, &cmd(0x100d, &[])));
    let set = cmd(
        0x100f,
        &[&[2, 0][..], &raw.to_le_bytes(), b"n", &value.to_le_bytes()].concat(),
    );
    let av = [cmd(29, &[]), block(event::GAME_MODE, &set)].concat();
    let scripts = [
        scpt_rec(b + 1, "ReadBack", &code, &[], 0, tes4),
        scpt_rec(b + 2, "Measure", &av, &[], 0, tes4),
    ]
    .concat();
    let book = [
        sub(b"EDID", b"Study\\0"),
        sub(b"FULL", b"Primer\\0"),
        sub(b"DESC", b"A small page.\\0"),
        sub(b"SCRI", &(b + 1).to_le_bytes()),
    ]
    .concat();
    build_single(
        tes4,
        &[
            grup_top(b"SCPT", &scripts, tes4),
            grup_top(b"BOOK", &rec(b"BOOK", b, 0, &book, tes4), tes4),
        ],
    )
}
fn fresh(f: &(GameData, FormStore, RefTable)) -> Game<'_> {
    Game::new(&f.0, World::new(&f.1, &f.2, SimConfig::default()), GameConfig::default())
}
fn failures(g: &Game<'_>) -> usize {
    g.events
        .iter()
        .filter(|e| matches!(e.kind, EventKind::CallFailed { .. }))
        .count()
}
#[test]
fn receipt_opens_inventory_reader_once() {
    let b = 0x6700;
    let f = fixture(b, true, &[], 45, 37);
    let mut g = fresh(&f);
    g.open_menu(1008);
    let book = FormId(b);
    g.world.add_item(PC, book, 1).unwrap();
    g.added_item_events(PC, book, 1);
    g.engine_menu_closed(1008);
    assert_eq!(failures(&g), 0, "{:?}", g.events);
    let reader = g.open_book.as_ref().unwrap();
    assert_eq!(reader.book, book);
    assert!(!reader.can_take && reader.reference.is_none());
    assert_eq!(g.world.item_count(PC, book).unwrap(), 1);
    assert_eq!(g.menu, Some(1026));
}
#[test]
fn raw_blindness_writes_only_the_resolved_actor() {
    let b = 0x6800;
    let f = fixture(b, true, &[], 45, 37);
    let mut g = fresh(&f);
    g.run_event(
        InstKey::Ref { reference: PC },
        FormId(b + 2),
        event::GAME_MODE,
        None,
        RunCtx {
            self_ref: Some(PC),
            ..Default::default()
        },
    );
    assert_eq!(failures(&g), 0, "{:?}", g.events);
    let code = fnv_game::functions::av_code(&g, "Blindness").unwrap();
    assert_eq!(code, 0x402d);
    assert_eq!(fnv_game::functions::actor_value(&mut g, PC, code).unwrap(), 37.);
}
fn scene(b: u32, variant: Option<i32>, remove: bool) -> (GameData, FormStore, RefTable) {
    let mut raw = tes4_header_with_masters(true, 18, &[]);
    raw.extend(player_groups(true).concat());
    let mut plugin = tes4_header_with_masters(true, 18, &["Base.esm"]);
    let body = [sub(b"EDID", b"Observer\0"), sub(b"SCRI", &(b + 2).to_le_bytes())].concat();
    plugin.extend(grup_top(b"NPC_", &rec(b"NPC_", b + 3, 0, &body, true), true));
    let pos = |base: u32| [sub(b"NAME", &base.to_le_bytes()), sub(b"DATA", &[0; 24])].concat();
    let children = [
        rec(b"ACHR", b + 4, 0, &pos(b + 3), true),
        rec(b"ACHR", b + 5, 0, &pos(b + 3), true),
        rec(b"REFR", b + 6, 0, &pos(b), true),
        rec(b"REFR", b + 9, 0, &pos(b + 8), true),
    ]
    .concat();
    let cell = b + 7;
    let room = [
        rec(b"CELL", cell, 0, &sub(b"DATA", &[1]), true),
        grup_children(cell, 6, &grup_children(cell, 8, &children, true), true),
    ]
    .concat();
    plugin.extend(grup_top(b"CELL", &room, true));
    let mut cnt = Vec::new();
    cnt.extend(sub(b"CNTO", &[b.to_le_bytes(), 1u32.to_le_bytes()].concat()));
    plugin.extend(grup_top(b"CONT", &rec(b"CONT", b + 8, 0, &cnt, true), true));
    let book = |id: u32, title: &[u8]| {
        let data = [0u8; 10];
        let body = [
            sub(b"EDID", format!("Leaf{id}\0").as_bytes()),
            sub(b"FULL", title),
            sub(b"DESC", format!("Page{id}\0").as_bytes()),
            sub(b"DATA", &data),
            sub(b"SCRI", &(b + 1).to_le_bytes()),
        ]
        .concat();
        rec(b"BOOK", id, 0, &body, true)
    };
    let title = if b % 2 == 0 { b"Leaf\0".as_slice() } else { b"Feuille\0" };
    plugin.extend(grup_top(b"BOOK", &[book(b, title), book(b + 10, title)].concat(), true));
    let scripts = |value: i32, activate: bool| {
        let mut body = vec![];
        if activate {
            body.extend(cmd(0x100d, &[]));
            body.extend(cmd(0x100d, &[]));
        }
        if remove {
            body.extend(cmd(0x10a5, &[]));
        }
        let code = [
            cmd(29, &[]),
            block(event::ON_ADD, &body),
            block(event::ON_EQUIP, &cmd(0x100d, &[])),
        ]
        .concat();
        let set = cmd(0x100f, &[&[2, 0, 45, 0, b'n'][..], &value.to_le_bytes()].concat());
        let av = [cmd(29, &[]), block(event::GAME_MODE, &set)].concat();
        grup_top(
            b"SCPT",
            &[
                scpt_rec(b + 1, "Acquired", &code, &[], 0, true),
                scpt_rec(b + 2, "SetSense", &av, &[], 0, true),
            ]
            .concat(),
            true,
        )
    };
    plugin.extend(scripts(37, true));
    let topic = b + 11;
    let mut lines = vec![];
    for (i, (op, raw)) in [(14u32, 45u32), (277, 45), (14, 65534)].into_iter().enumerate() {
        let mut c = [0; 24];
        c[4..8].copy_from_slice(&(variant.unwrap_or(37) as f32).to_le_bytes());
        c[8..12].copy_from_slice(&op.to_le_bytes());
        c[12..16].copy_from_slice(&raw.to_le_bytes());
        let body = [
            sub(b"DATA", &[0; 3]),
            sub(b"TRDT", &[0; 16]),
            sub(b"NAM1", b"Check\0"),
            sub(b"CTDA", &c),
        ]
        .concat();
        lines.extend(rec(b"INFO", b + 12 + i as u32, 0, &body, true));
    }
    let dialogue = [
        rec(b"DIAL", topic, 0, &sub(b"DATA", &[0]), true),
        grup_children(topic, 7, &lines, true),
    ]
    .concat();
    plugin.extend(grup_top(b"DIAL", &dialogue, true));
    let mut plugins = vec![Plugin::parse(&raw, "Base.esm".into()).unwrap()];
    if b % 2 != 0 {
        plugins.push(Plugin::parse(&tes4_header_with_masters(true, 0, &[]), "Spacer.esp".into()).unwrap());
    }
    plugins.push(Plugin::parse(&plugin, "Lesson.esp".into()).unwrap());
    if let Some(v) = variant {
        let mut patch = tes4_header_with_masters(true, 2, &["Base.esm", "Lesson.esp"]);
        patch.extend(scripts(v, false));
        plugins.push(Plugin::parse(&patch, "Alternative.esp".into()).unwrap());
    }
    build_from_plugins(true, plugins)
}
#[test]
fn blindness_winner_actor_isolation_ctda_and_cold_restore() {
    for (b, variant) in [(0x01005500, None), (0x01006001, Some(81))] {
        let f = scene(b, variant, false);
        let b = if b % 2 == 0 { b } else { b + 0x01000000 };
        let mut g = fresh(&f);
        let who = FormId(b + 4);
        let code = fnv_game::functions::av_code(&g, "blindness").unwrap();
        let expected = variant.unwrap_or(37) as f64;
        assert_eq!(fnv_game::functions::actor_value(&mut g, who, code).unwrap(), 0.);
        for _ in 0..2 {
            g.run_event(
                InstKey::Ref { reference: who },
                FormId(b + 2),
                event::GAME_MODE,
                None,
                RunCtx {
                    self_ref: Some(who),
                    ..Default::default()
                },
            );
        }
        assert_eq!(g.extra[&who].actor_values[&code], expected);
        g.extra.entry(who).or_default().av_temporary.insert(code, 3.);
        let snap = g.checked_snapshot().unwrap();
        let mut g = Game::restore(
            &f.0,
            World::restore(&f.1, &f.2, &snap.sim).unwrap(),
            GameConfig::default(),
            &snap,
        )
        .unwrap();
        assert_eq!(fnv_game::functions::actor_value(&mut g, who, code).unwrap(), expected + 3.);
        assert_eq!(
            g.call_function(&make_ctx(0x1115, Some(who)), &[ArgValue::Enum(code)]),
            Value::Num(expected)
        );
        for other in [PC, FormId(b + 5)] {
            assert_eq!(fnv_game::functions::actor_value(&mut g, other, code).unwrap(), 0.);
        }
        assert!(!g.can_say(who, Some(PC), FormId(b + 12)));
        assert!(g.can_say(who, Some(PC), FormId(b + 13)));
        g.extra.entry(who).or_default().av_temporary.remove(&code);
        assert!(g.can_say(who, Some(PC), FormId(b + 12)));
        assert!(!g.can_say(who, Some(PC), FormId(b + 14)));
        assert_eq!(failures(&g), 0, "{:?}", g.events);
    }
}
#[test]
fn book_identity_winner_reentry_and_queued_prompt() {
    for (b, variant) in [(0x01006500, None), (0x01006101, None), (0x01006500, Some(53))] {
        let f = scene(b, variant, false);
        let b = if b % 2 == 0 { b } else { b + 0x01000000 };
        let mut g = fresh(&f);
        let book = FormId(b);
        g.world.add_item(PC, FormId(b + 10), 1).unwrap();
        g.world.add_item(PC, book, 2).unwrap();
        g.open_menu(1008);
        g.added_item_events(PC, book, 2);
        g.engine_menu_closed(1008);
        if variant.is_some() {
            assert!(g.open_book.is_none());
            continue;
        }
        let r = g.open_book.as_ref().unwrap();
        assert_eq!(r.book, book);
        assert_eq!(r.text, format!("Page{}", b & 0x01ff_ffff | 0x01000000));
        assert_eq!(r.title, if b % 2 == 0 { "Leaf" } else { "Feuille" });
        assert_eq!(
            g.events
                .iter()
                .filter(|e| matches!(e.kind, EventKind::MenuOpened { menu: 1026 }))
                .count(),
            1
        );
        g.show_box_buttons(FormId(0), 1);
        g.close_menu();
        assert_eq!(g.menu, Some(1001));
        g.close_menu();
        assert_eq!(failures(&g), 0);
        g.read_inventory_book(book).unwrap();
        assert_eq!(failures(&g), 0);
        assert_eq!(g.world.item_count(PC, book).unwrap(), 2);
        assert_eq!(
            g.events
                .iter()
                .filter(|e| matches!(e.kind, EventKind::BookRead { .. }))
                .count(),
            1
        );
        let snap = g.checked_snapshot().unwrap();
        let mut g = Game::restore(
            &f.0,
            World::restore(&f.1, &f.2, &snap.sim).unwrap(),
            GameConfig::default(),
            &snap,
        )
        .unwrap();
        assert!(g.open_book.is_none());
        g.added_item_events(PC, book, 1);
        assert!(g.open_book.is_some());
        assert!(!g.events.iter().any(|e| matches!(e.kind, EventKind::BookRead { .. })));
    }
}
#[test]
fn invalid_receipts_never_use_the_holder_or_stale_inventory() {
    let b = 0x01006400;
    let book = FormId(b);
    let f = scene(b, None, true);
    let mut g = fresh(&f);
    g.world.add_item(PC, book, 1).unwrap();
    g.added_item_events(PC, book, 1);
    assert!(g.open_book.is_none());
    assert_eq!(g.world.item_count(PC, book).unwrap(), 0);
    let mut f = scene(b, None, false);
    let mut g = fresh(&f);
    let other = FormId(b + 4);
    g.world.add_item(other, book, 1).unwrap();
    g.added_item_events(other, book, 1);
    assert!(g.open_book.is_none());
    assert!(failures(&g) > 0);
    g.world.add_item(PC, book, 1).unwrap();
    g.run_event(
        InstKey::Item { holder: PC, item: book },
        FormId(b + 1),
        event::ON_ADD,
        None,
        RunCtx {
            action_ref: Some(other),
            ..Default::default()
        },
    );
    assert!(g.open_book.is_none());
    f.0.book_enchantments.insert(book, FormId(b + 15));
    let mut g = fresh(&f);
    g.world.add_item(PC, book, 1).unwrap();
    g.added_item_events(PC, book, 1);
    assert!(g.open_book.is_none());
    assert!(failures(&g) > 0);
    f.0.book_enchantments.clear();
    f.0.form_flags.insert(book, fnv_esm::raw::record_flags::DELETED);
    let mut g = fresh(&f);
    g.world.add_item(PC, book, 1).unwrap();
    g.added_item_events(PC, book, 1);
    assert!(g.open_book.is_none());
    assert!(failures(&g) > 0);
    assert!(g.read_inventory_book(FormId(b + 99)).is_err());
}
#[test]
fn explicit_operand_and_unknown_wire_value_stay_unsupported() {
    let b = 0x6900;
    let f = fixture(b, true, &[1, 0, b'n', 0, 0, 0, 0], 65534, 37);
    let mut g = fresh(&f);
    let book = FormId(b);
    g.world.add_item(PC, book, 1).unwrap();
    g.added_item_events(PC, book, 1);
    assert!(g.open_book.is_none());
    assert!(failures(&g) > 0);
    let before = failures(&g);
    g.run_event(
        InstKey::Ref { reference: PC },
        FormId(b + 2),
        event::GAME_MODE,
        None,
        RunCtx {
            self_ref: Some(PC),
            ..Default::default()
        },
    );
    assert_eq!(failures(&g), before + 1);
    let code = fnv_game::functions::av_code(&g, "Blindness").unwrap();
    assert!(fnv_game::functions::actor_value(&mut g, FormId(0x7abc), code).is_err());
}
#[test]
fn sibling_activations_and_unarmed_namespace_are_unchanged() {
    for names in [
        &["FalloutNV.esm"][..],
        &["Fallout3.esm"][..],
        &["FalloutNV.esm", "Fallout3.esm", "TaleOfTwoWastelands.esm"][..],
    ] {
        let mut plugins = vec![];
        for (i, name) in names.iter().enumerate() {
            let mut bytes = tes4_header_with_masters(false, 9, &names[..i]);
            if i == 0 {
                bytes.extend(player_groups(false).concat());
                let code = [cmd(29, &[]), block(event::ON_ADD, &cmd(0x100d, &[]))].concat();
                bytes.extend(grup_top(b"SCPT", &scpt_rec(0x4201, "Foreign", &code, &[], 0, false), false));
                bytes.extend(grup_top(
                    b"BOOK",
                    &rec(b"BOOK", 0x4200, 0, &sub(b"SCRI", &0x4201u32.to_le_bytes()), false),
                    false,
                ));
            }
            plugins.push(Plugin::parse(&bytes, (*name).into()).unwrap());
        }
        let f = build_from_plugins(false, plugins);
        let mut g = fresh(&f);
        assert_eq!(fnv_game::functions::av_code(&g, "Unarmed").unwrap(), 45);
        assert_ne!(fnv_game::functions::av_code(&g, "Blindness").ok(), Some(0x402d));
        g.world.add_item(PC, FormId(0x4200), 1).unwrap();
        g.added_item_events(PC, FormId(0x4200), 1);
        assert!(g.open_book.is_none());
        assert!(failures(&g) > 0);
    }
}
#[test]
fn actual_container_transfer_replaces_only_its_own_menu() {
    use fnv_game::runner;
    use serde_json::json;
    let b = 0x01007500;
    let f = scene(b, None, false);
    let input = runner::parse_input_value(&json!({"format":runner::ACTIONS_FORMAT,
 "given":[{"kind":"place","ref":"player","cell":FormId(b+7).to_string(),"pos":[0,0,0]}],
 "actions":[{"op":"player_activate","target":FormId(b+9).to_string()},{"op":"take_all"},{"op":"close_menus"},
 {"op":"get_item_count","of":"player","item":FormId(b).to_string(),"label":"kept"}]}))
    .unwrap();
    let t = runner::run(&f.0, &f.1, &f.2, &input).unwrap();
    assert!(
        t["steps"].as_array().unwrap().iter().all(|s| s["error"].is_null()),
        "{:?}",
        t["steps"]
    );
    let events = t["events"].as_array().unwrap();
    assert_eq!(
        events
            .iter()
            .filter(|e| e["kind"] == "menu_opened" && e["menu"] == 1026)
            .count(),
        1
    );
    assert_eq!(
        events
            .iter()
            .filter(|e| e["kind"] == "menu_closed" && e["menu"] == 1026)
            .count(),
        1
    );
    assert_eq!(t["observations"][0]["count"], 1);
    let mut g = fresh(&f);
    assert!(g.show_book_menu(FormId(b), Some(FormId(b + 6)), true));
    assert!(g.open_book.as_ref().unwrap().can_take);
    g.world.add_item(PC, FormId(b + 10), 1).unwrap();
    g.added_item_events(PC, FormId(b + 10), 1);
    assert_eq!(g.open_book.as_ref().unwrap().reference, Some(FormId(b + 6)));
    g.close_menu();
    assert!(g.open_book.is_none());
}
#[test]
fn unsupported_blindness_modification_retains_vm_diagnostic() {
    let b = 0x6900;
    let code = [
        cmd(29, &[]),
        block(event::GAME_MODE, &cmd(0x1010, &[2, 0, 45, 0, b'n', 1, 0, 0, 0])),
    ]
    .concat();
    let f = build_single(true, &[grup_top(b"SCPT", &scpt_rec(b, "Modify", &code, &[], 0, true), true)]);
    let mut g = fresh(&f);
    g.run_event(
        InstKey::Ref { reference: PC },
        FormId(b),
        event::GAME_MODE,
        None,
        RunCtx {
            self_ref: Some(PC),
            ..Default::default()
        },
    );
    assert_eq!(failures(&g), 1, "{:?}", g.events);
    let av = fnv_game::functions::av_code(&g, "Blindness").unwrap();
    assert_eq!(fnv_game::functions::actor_value(&mut g, PC, av).unwrap(), 0.);
}

#[test]
fn nested_receipt_opens_only_after_outer_on_add_returns() {
    let b = 0x7230u32;
    // The outer receipt hands the player a second, scripted book.
    let add = [vec![28, 0, 1, 0], cmd(0x1002, &[2, 0, b'r', 2, 0, b'n', 1, 0, 0, 0])].concat();
    let outer = [cmd(29, &[]), block(event::ON_ADD, &add)].concat();
    let inner = [cmd(29, &[]), block(event::ON_ADD, &cmd(0x100d, &[]))].concat();
    let scripts = [
        scpt_rec(b + 2, "Forward", &outer, &[PC.0, b + 1], 0, true),
        scpt_rec(b + 3, "Receive", &inner, &[], 0, true),
    ]
    .concat();
    let books = [b, b + 1]
        .map(|id| {
            rec(
                b"BOOK",
                id,
                0,
                &[
                    sub(b"EDID", format!("Cover{id}\0").as_bytes()),
                    sub(b"FULL", b"Cover\0"),
                    sub(b"SCRI", &(id + 2).to_le_bytes()),
                ]
                .concat(),
                true,
            )
        })
        .concat();
    let f = build_single(true, &[grup_top(b"SCPT", &scripts, true), grup_top(b"BOOK", &books, true)]);
    let mut g = fresh(&f);
    g.world.add_item(PC, FormId(b), 1).unwrap();
    g.added_item_events(PC, FormId(b), 1);
    assert_eq!(g.open_book.as_ref().map(|r| r.book), Some(FormId(b + 1)), "{:?}", g.events);
    let sequence: Vec<_> = g
        .events
        .iter()
        .filter_map(|e| match &e.kind {
            EventKind::BlockRun { block, .. } if block == "OnAdd" => Some("add"),
            EventKind::MenuOpened { menu: 1026 } => Some("read"),
            _ => None,
        })
        .collect();
    assert_eq!(sequence, ["add", "add", "read"]);
    assert_eq!(failures(&g), 0);
}
