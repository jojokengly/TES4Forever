//! Spatial queries in actual inventory script blocks, including bare and
//! qualified receivers. No UI or test-only VM hooks.
use super::*;
use fnv_game::game::{event, ActMode, InstKey, RunCtx};
use fnv_game::trace::EventKind;

const PC: FormId = FormId::PLAYER_REF;

fn command(op: u16, body: &[u8]) -> Vec<u8> {
    [op.to_le_bytes().as_slice(), &(body.len() as u16).to_le_bytes(), body].concat()
}

fn query(slot: u8, opcode: u16, arg: u8, explicit: bool) -> Vec<u8> {
    let mut expr = if explicit { b" r\x03\0X".to_vec() } else { b" X".to_vec() };
    expr.extend(command(opcode, &[1, 0, b'r', arg, 0]));
    command(21, &[&[b'f', slot, 0][..], &(expr.len() as u16).to_le_bytes(), &expr].concat())
}

fn fixture(tes4: bool, b: u32, patch: bool, absent: bool) -> (GameData, FormStore, RefTable) {
    build(tes4, b, patch, absent, false)
}

fn build(tes4: bool, b: u32, patch: bool, absent: bool, mutation: bool) -> (GameData, FormStore, RefTable) {
    let script = |cell: u32| {
        let mut code = command(29, &[]);
        for ev in [event::ON_ADD, event::GAME_MODE, event::ON_DROP, event::ON_UNEQUIP, event::SCRIPT_EFFECT_START] {
            let mut body = [query(1, 0x1043, 1, false), query(2, 0x1001, 2, false), query(3, 0x1001, 2, true)].concat();
            if ev == event::ON_ADD && mutation {
                body.extend(command(0x1022, &[])); // bare Disable must not bind to the carrier
            }
            body.extend(command(17, &[]));
            code.extend(command(16, &[&ev.to_le_bytes()[..], &(body.len() as u32).to_le_bytes()].concat()));
            code.extend(body);
        }
        let kind = if tes4 { 0 } else { 1 << 16 };
        let header: Vec<_> = [0, 3, code.len() as u32, 3, kind].into_iter().flat_map(u32::to_le_bytes).collect();
        let mut body = [sub(b"EDID", b"Projection\0"), sub(b"SCHR", &header), sub(b"SCDA", &code)].concat();
        for (i, name) in ["Inside", "Range", "Other"].iter().enumerate() {
            let mut local = [0; 24];
            local[0] = i as u8 + 1;
            body.extend(sub(b"SLSD", &local));
            body.extend(sub(b"SCVR", format!("{name}\0").as_bytes()));
        }
        for id in [cell, b + 3, PC.0] {
            body.extend(sub(b"SCRO", &id.to_le_bytes()));
        }
        grup_top(b"SCPT", &rec(b"SCPT", b + 1, 0, &body, tes4), tes4)
    };
    let mut raw = tes4_header_with_masters(tes4, 12, &[]);
    raw.extend(player_groups(tes4).concat());
    let mut item = sub(b"EDID", if b % 2 == 0 { b"Cadran\0" } else { b"Dial\0" });
    item.extend(sub(b"FULL", if b % 2 == 0 { b"Objet\0" } else { b"Object\0" }));
    item.extend(sub(b"DATA", &[0; 8]));
    if !absent {
        item.extend(sub(b"SCRI", &(b + 1).to_le_bytes()));
        raw.extend(script(b + 2));
    }
    raw.extend(grup_top(b"MISC", &rec(b"MISC", b, 0, &item, tes4), tes4));
    raw.extend(grup_top(b"NPC_", &rec(b"NPC_", b + 4, 0, &sub(b"EDID", b"Carrier\0"), tes4), tes4));
    let placed = |id| {
        let body = [sub(b"NAME", &(b + 4).to_le_bytes()), sub(b"DATA", &[0; 24])].concat();
        rec(b"ACHR", id, 0, &body, tes4)
    };
    let cell = b + 2;
    let children = [placed(b + 3), placed(b + 5)].concat();
    let cells = [
        rec(b"CELL", cell, 0, &sub(b"DATA", &[1]), tes4),
        grup_children(cell, 6, &grup_children(cell, 8, &children, tes4), tes4),
    ].concat();
    raw.extend(grup_top(b"CELL", &cells, tes4));
    let mut plugins = vec![Plugin::parse(&raw, "Source.esm".into()).unwrap()];
    if patch {
        let mut change = tes4_header_with_masters(tes4, 1, &["Source.esm"]);
        change.extend(script(0x900));
        plugins.push(Plugin::parse(&change, "Changed.esp".into()).unwrap());
    }
    build_from_plugins(tes4, plugins)
}

fn errors(g: &Game<'_>) -> usize {
    g.events.iter().filter(|e| matches!(e.kind, EventKind::CallFailed { .. })).count()
}

#[test]
fn on_add_holder_and_explicit_origin() {
    for (b, patch) in [(0x6100, false), (0x7321, false), (0x7321, true)] {
        let (data, forms, refs) = fixture(true, b, patch, false);
        let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
        let holder = FormId(b + 5);
        let item = FormId(b);
        let key = InstKey::Item { holder, item };
        g.set_actor_place(PC, Some(FormId(b + 2)), [12., 0., 0.], 0.).unwrap();
        g.world.get(holder).unwrap().pos = [3., 4., 0.];
        g.world.add_item(holder, item, 1).unwrap();
        g.added_item_events(holder, item, 1);
        assert_eq!(errors(&g), 0, "{:?}", g.events);
        assert_eq!(g.var(key, 1).num(), if patch { 0. } else { 1. });
        assert_eq!(g.var(key, 2).num(), 5.);
        assert_eq!(g.var(key, 3).num(), 12.);
    }
}

#[test]
fn carried_frame_tracks_motion_and_restore() {
    let b = 0x4211;
    let (data, forms, refs) = fixture(true, b, false, false);
    let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
    let item = FormId(b);
    let key = InstKey::Item { holder: PC, item };
    g.new_game();
    g.world.add_item(PC, item, 1).unwrap();
    g.set_actor_place(PC, Some(FormId(b + 2)), [0., 6., 8.], 0.).unwrap();
    g.tick();
    assert_eq!(g.var(key, 2).num(), 10.);
    let snap = g.checked_snapshot().unwrap();
    let mut g = Game::restore(&data, World::restore(&forms, &refs, &snap.sim).unwrap(), GameConfig::default(), &snap).unwrap();
    g.world.get(PC).unwrap().pos = [0., 0., 24.];
    g.tick();
    assert_eq!(g.var(key, 2).num(), 24.);
    g.set_actor_place(PC, Some(FormId(0x900)), [0.; 3], 0.).unwrap();
    g.tick();
    assert_eq!(g.var(key, 1).num(), 0.);
    assert_eq!(g.var(key, 2).num(), f64::from(f32::MAX));
    assert_eq!(errors(&g), 0);
}

#[test]
fn only_live_matching_inventory_events_can_project() {
    for tes4 in [false, true] {
        let b = 0x5600;
        let (data, forms, refs) = fixture(tes4, b, false, false);
        let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
        let holder = FormId(b + 5);
        let item = FormId(b);
        let key = InstKey::Item { holder, item };
        let script = FormId(b + 1);
        let ctx = RunCtx { action_ref: Some(holder), ..Default::default() };
        g.set_actor_place(PC, Some(FormId(b + 2)), [12., 0., 0.], 0.).unwrap();
        g.world.add_item(holder, item, 1).unwrap();
        g.world.get(holder).unwrap().pos = [3., 4., 0.];
        let denied = |g: &mut Game<'_>, ev, context| {
            let before = errors(g);
            assert!(g.run_event(key, script, ev, None, context));
            assert_eq!(errors(g) - before, 2, "event {ev} {:?}", g.events);
            assert_eq!(g.var(key, 3).num(), 12., "explicit player must still win");
        };
        if !tes4 {
            denied(&mut g, event::ON_ADD, ctx);
            denied(&mut g, event::GAME_MODE, ctx);
            continue;
        }
        for ev in [event::ON_DROP, event::ON_UNEQUIP, event::SCRIPT_EFFECT_START] {
            denied(&mut g, ev, ctx);
        }
        denied(&mut g, event::ON_ADD, RunCtx::default());
        denied(&mut g, event::GAME_MODE, RunCtx { action_ref: Some(PC), ..ctx });
        let before = errors(&g);
        assert!(g.run_event(key, script, event::ON_ADD, None, RunCtx { self_ref: Some(PC), ..ctx }));
        assert_eq!(errors(&g), before);
        assert_eq!(g.var(key, 2).num(), 12.);
        g.world.set_enabled(holder, false).unwrap();
        denied(&mut g, event::ON_ADD, ctx);
        g.world.set_enabled(holder, true).unwrap();
        assert_eq!(g.world.transfer(holder, PC, item, 1).unwrap(), 1);
        g.transferred_item_events(holder, PC, item, 1);
        assert_eq!(g.var(InstKey::Item { holder: PC, item }, 2).num(), 12.);
        denied(&mut g, event::GAME_MODE, ctx);
        assert_eq!(g.world.remove_item(PC, item, 1).unwrap(), 1);
        assert_eq!(g.world.item_count(holder, item).unwrap(), 0);
    }
}

#[test]
fn absent_script_and_unproven_context() {
    let b = 0x5100;
    let (data, forms, refs) = fixture(true, b, false, true);
    let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
    let item = FormId(b);
    g.world.add_item(PC, item, 1).unwrap();
    assert!(!g.item_event(PC, item, event::ON_ADD, None));
    let mut ctx = make_ctx(0x1043, None);
    ctx.inst = Some(InstKey::Item { holder: PC, item });
    ctx.action_ref = Some(PC);
    for condition in [false, true] {
        ctx.in_condition = condition;
        assert!(ctx.subject().is_err());
        g.call_function(&ctx, &[ArgValue::Value(Value::Ref(0x900))]);
    }
    assert_eq!(errors(&g), 2);
    ctx.in_condition = false;
    ctx.opcode = 0x10CE;
    assert_eq!(g.call_function(&ctx, &[]), Value::NONE);
    ctx.opcode = 0x10CF;
    assert_eq!(g.call_function(&ctx, &[]), Value::Ref(PC.0));
}

#[test]
fn installed_distinct_pickups_and_carried_armor() {
    let Some(root) = std::env::var_os("NVF_OBLIVION_DATA") else { return };
    let mut dir = Path::new(&root).to_path_buf();
    if dir.join("Data").is_dir() {
        dir.push("Data");
    }
    let plugins = ["Oblivion.esm", PLUGIN_MEHRUNES_RAZOR].into_iter()
        .map(|name| Plugin::open(dir.join(name)).unwrap()).collect();
    let (data, forms, refs) = build_from_plugins(true, plugins);
    let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
    g.new_game();
    let quest = FormId(0x01000ed9);
    let key = InstKey::Quest { quest };
    let script = data.script(data.script_of_base(quest).unwrap()).unwrap();
    let first = script.var_index("Bezoar01taken").unwrap();
    let second = script.var_index("Bezoar02taken").unwrap();
    let pickup = |g: &mut Game<'_>, id| {
        let target = FormId(id);
        let p = refs.get(target).unwrap();
        g.set_actor_place(PC, p.cell, p.pos, 0.).unwrap();
        let before = g.world.item_count(PC, p.base).unwrap();
        let result = g.activate(PC, target, ActMode::Hand).unwrap();
        assert_eq!(g.world.item_count(PC, p.base).unwrap(), before + 1, "{result}");
    };
    pickup(&mut g, 0x01001a15);
    assert_eq!((g.var(key, first).num(), g.var(key, second).num()), (1., 0.));
    pickup(&mut g, 0x01005674);
    assert_eq!((g.var(key, first).num(), g.var(key, second).num()), (1., 1.));
    assert_eq!(errors(&g), 0);

    let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
    g.new_game();
    let quest = FormId(0x1e72b);
    g.start_quest(quest);
    pickup(&mut g, 0x33c3e);
    let proximity = |g: &Game<'_>| g.events.iter().filter(|e| {
        matches!(e.kind, EventKind::StageSet { quest: q, stage: 40, .. } if q == quest)
    }).count();
    assert_eq!(proximity(&g), 0);
    g.frames(3);
    assert_eq!(proximity(&g), 1);
    assert_eq!(errors(&g), 0);
}

#[test]
fn query_origin_never_rebinds_a_following_mutation() {
    let b = 0x6300;
    let (data, forms, refs) = build(true, b, false, false, true);
    let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
    let holder = FormId(b + 5);
    let item = FormId(b);
    g.world.add_item(holder, item, 1).unwrap();
    g.added_item_events(holder, item, 1);
    assert_eq!(g.var(InstKey::Item { holder, item }, 1).num(), 1.);
    assert!(g.present(holder));
    assert_eq!(errors(&g), 1);
    assert!(g.events.iter().any(|e| matches!(&e.kind, EventKind::CallFailed { opcode, .. } if opcode == "0x1022")));
}
