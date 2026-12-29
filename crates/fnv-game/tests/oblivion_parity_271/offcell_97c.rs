//! Persistent actor GameMode eligibility, evaluated by the real script VM.
use super::*;
use fnv_game::{game::InstKey, runner};
use serde_json::{json, Value as Json};

fn command(op: u16, body: &[u8]) -> Vec<u8> {
    [op.to_le_bytes().as_slice(), &(body.len() as u16).to_le_bytes(), body].concat()
}

#[derive(Clone, Copy)]
enum Guard { Away, NotOne, Positive, Bare, Other, Dynamic, WrongCell, Missing }

fn fixture(base: u32, count: u32, guard: Guard, patch: bool, tes4: bool) -> (GameData, FormStore, RefTable) {
    let program = |guard: Guard| {
        let mut expr = if matches!(guard, Guard::Bare) { b" X".to_vec() } else { b" r\x01\0X".to_vec() };
        expr.extend(command(0x1043, b"\x01\0r\x02\0"));
        expr.extend_from_slice(match guard {
            Guard::NotOne => b" 1 !=",
            Guard::Positive => b" 1 ==",
            _ => b" 0 ==",
        });
        let inc = b" f\x01\0 1 +";
        let body = [
            command(22, &[&[1, 0][..], &(expr.len() as u16).to_le_bytes(), &expr].concat()),
            command(21, &[&[b'f', 1, 0][..], &(inc.len() as u16).to_le_bytes(), inc].concat()),
            command(25, &[]),
            command(17, &[]),
        ].concat();
        let code = [
            command(29, &[]),
            command(16, &[&[0, 0][..], &(body.len() as u32).to_le_bytes()].concat()),
            body,
        ].concat();
        let kind = if tes4 { 0 } else { 1 << 16 };
        let header: Vec<_> = [0, 2, code.len() as u32, 1, kind].into_iter().flat_map(u32::to_le_bytes).collect();
        let mut local = [0; 24];
        local[0] = 1;
        let origin = match guard { Guard::WrongCell => base + 3, Guard::Missing => base + 900, _ => base };
        let owner = match guard {
            Guard::Other => sub(b"SCRO", &(base + 4).to_le_bytes()),
            Guard::Dynamic => sub(b"SCRV", &1u32.to_le_bytes()),
            _ => sub(b"SCRO", &FormId::PLAYER_REF.0.to_le_bytes()),
        };
        let script = [
            sub(b"EDID", b"TravelWatch\0"), sub(b"SCHR", &header), sub(b"SCDA", &code),
            sub(b"SLSD", &local), sub(b"SCVR", b"visits\0"), owner, sub(b"SCRO", &origin.to_le_bytes()),
        ].concat();
        grup_top(b"SCPT", &rec(b"SCPT", base + 1, 0, &script, tes4), tes4)
    };
    let mut raw = tes4_header_with_masters(tes4, count + 12, &[]);
    raw.extend(player_groups(tes4).concat());
    let actor = [sub(b"EDID", b"Observer\0"), sub(b"SCRI", &(base + 1).to_le_bytes())].concat();
    raw.extend(grup_top(b"NPC_", &rec(b"NPC_", base + 2, 0, &actor, tes4), tes4));
    let room = |cell: u32, label: &[u8], first: u32, n: u32| {
        let mut children = Vec::new();
        for i in first..first+n {
            let data = [sub(b"NAME", &(base + 2).to_le_bytes()), sub(b"DATA", &[0; 24])].concat();
            children.extend(rec(b"ACHR", i, 0x400, &data, tes4));
        }
        let info = [sub(b"EDID", label), sub(b"DATA", &[1])].concat();
        [rec(b"CELL", cell, 0, &info, tes4), grup_children(cell, 6, &grup_children(cell, 8, &children, tes4), tes4)].concat()
    };
    raw.extend(grup_top(b"CELL", &[
        room(base, if base == 0x6400 { b"OldRoom\0" } else { b"Chambre\0" }, base + 10, count),
        room(base + 3, b"Elsewhere\0", base + 4, 1),
    ].concat(), tes4));
    raw.extend(program(guard));
    let mut plugins = vec![Plugin::parse(&raw, "Source.esm".into()).unwrap()];
    if patch {
        let mut change = tes4_header_with_masters(tes4, 1, &["Source.esm"]);
        change.extend(program(Guard::Positive));
        plugins.push(Plugin::parse(&change, "Override.esp".into()).unwrap());
    }
    build_from_plugins(tes4, plugins)
}

fn play(base: u32, guard: Guard, patch: bool, tes4: bool, restore: bool) -> Json {
    let (data, forms, refs) = fixture(base, 1, guard, patch, tes4);
    let who = FormId(base + 10).to_string();
    let mut actions = vec![
        json!({"op":"move_player","to":who}),
        json!({"op":"wait_frames","frames":3}),
        json!({"op":"get_var","of":who,"var":"visits","label":"inside"}),
        json!({"op":"move_player","to":FormId(base + 4).to_string()}),
    ];
    if restore {
        actions.push(json!({"op":"save_load"}));
    }
    actions.extend([
        json!({"op":"wait_frames","frames":5}),
        json!({"op":"get_var","of":who,"var":"visits","label":"away"}),
    ]);
    let input = runner::parse_input_value(&json!({"format":runner::ACTIONS_FORMAT,"new_game":true,"actions":actions})).unwrap();
    let t = runner::run(&data, &forms, &refs, &input).unwrap();
    for step in t["steps"].as_array().unwrap() {
        assert!(step["error"].is_null(), "{step}");
    }
    t
}

fn value(t: &Json, label: &str) -> f64 {
    t["observations"].as_array().unwrap().iter().find(|o| o["label"] == label).unwrap()["value"].as_f64().unwrap()
}

#[test]
fn departure_runs_real_guard_and_survives_restore() {
    for (b, guard, restore) in [(0x6400, Guard::Away, false), (0x9317, Guard::NotOne, true)] {
        let t = play(b, guard, false, true, restore);
        assert_eq!(value(&t, "inside"), 0.);
        assert!(value(&t, "away") >= 5., "{}", t["observations"]);
    }
}

#[test]
fn installed_departure_uses_real_script() {
    let Some(root) = std::env::var_os("NVF_OBLIVION_DATA") else { return };
    let mut dir = Path::new(&root).to_path_buf();
    if dir.join("Data").is_dir() {
        dir.push("Data");
    }
    let (mut data, forms, refs) = build_from_plugins(true, vec![Plugin::open(dir.join("Oblivion.esm")).unwrap()]);
    let actor = "VelwynBenirusRef";
    let goto = |id: &str| json!({"op":"move_player","to":id});
    let activate = |id: &str| json!({"op":"player_activate","target":id});
    let wait = |frames| json!({"op":"wait_frames","frames":frames});
    let door = |id: &str| [goto(id), activate(id), wait(6)];
    let talk = |who: &str, topic: &str| [goto(who), json!({"op":"talk","actor":who,"topic":topic})];
    let end = || [json!({"op":"wait_talk","max_frames":5000}), json!({"op":"end_talk"})];
    let mut actions = Vec::from(door("0x00086620"));
    actions.extend(talk(actor, "0x000000C8"));
    actions.extend(end());
    actions.extend(talk(actor, "Manor"));
    actions.push(json!({"op":"choose","topic":"MS02ManorBuyChoice1","max_frames":5000}));
    actions.extend(end());
    actions.extend(door("0x000560AB"));
    actions.extend(door("0x0001496F"));
    actions.extend([wait(900), goto("0x0001D39E"), activate("0x0001D39E"),
        json!({"op":"confirm_sleep","hours":2}), wait(6), wait(500)]);
    for i in 1..=3 {
        let target = format!("MS02GhostTest{i}Ref");
        actions.extend([goto(&target), json!({"op":"hit","target":target,"weapon":"0x0002521F","damage":500}), wait(150)]);
    }
    actions.push(wait(400));
    for id in ["0x0001D418", "0x0001D417", "0x0001D420", "0x00086620"] {
        actions.extend(door(id));
    }
    actions.extend(talk("WilburRef", "VelwynBenirusTopic"));
    actions.extend(end());
    actions.extend(door("0x000560AB"));
    actions.extend(door("0x0002C3C7"));
    for topic in ["0x000000C8", "LorgrenBenirus", "LifttheCurse"] {
        actions.extend(talk(actor, topic));
        actions.extend(end());
    }
    actions.push(wait(400));
    actions.push(json!({"op":"get_quest","quest":"MS02","fields":["stage"],"label":"ready"}));
    let inspect = |label: &str| json!({"op":"get_var","of":actor,"var":"Doonce","label":label});
    actions.push(inspect("inside"));
    // A provider denying every sweep isolates the package-processing switch.
    // It cannot transport this actor. Only the authored MoveTo may do so.
    struct NoCoverage;
    impl fnv_game::ai::headless::Navigation for NoCoverage {
        fn grid(&self, _: FormId) -> Option<&fnv_world::pathgrid::PathGrid> { None }
        fn speed(&self, _: &Game<'_>, _: FormId) -> f32 { 0. }
        fn walkable(&self, _: &Game<'_>, _: FormId, _: [f32; 3], _: [f32; 3]) -> bool { false }
        fn contact(&self, _: &Game<'_>, _: FormId, _: FormId) -> bool { false }
    }
    for (leave, nav) in [(false, false), (true, false), (true, true)] {
        if nav {
            data.headless_navigation = Some(Arc::new(NoCoverage));
        }
        let mut route = actions.clone();
        if leave {
            route.extend(door("0x0002C222"));
        }
        route.extend([wait(650), json!({"op":"save_load"}), wait(60), inspect("after"), json!({"op":"get_ref","of":actor,"label":"location"})]);
        let input = runner::parse_input_value(&json!({
            "format":runner::ACTIONS_FORMAT, "new_game":true,
            "given":[{"kind":"global","name":"GameHour","value":12},
                     {"kind":"item_count","of":"player","item":"0x0002521F","count":1},
                     {"kind":"equip","of":"player","item":"0x0002521F"},
                     {"kind":"item_count","of":"player","item":"Gold001","count":6000}],
            "actions":route
        })).unwrap();
        let t = runner::run(&data, &forms, &refs, &input).unwrap();
        for step in t["steps"].as_array().unwrap() {
            assert!(step["error"].is_null(), "{step}");
        }
        let obs = |l| t["observations"].as_array().unwrap().iter().find(|o| o["label"] == l).unwrap();
        assert_eq!(obs("ready")["stage"], 80);
        assert_eq!(value(&t, "inside"), 0.);
        assert_eq!(value(&t, "after"), if leave { 1. } else { 0. });
        assert_eq!(obs("location")["cell"], if leave { "0x000308D1" } else { "0x0002C1C5" });
        let moves = t["events"].as_array().unwrap().iter().filter(|e| {
            e["kind"] == "moved" && e["reference"] == "0x00003A98" && e["cell"] == "0x000308D1"
        }).count();
        assert_eq!(moves, usize::from(leave));
    }
}

fn actor(i: u32) -> InstKey {
    InstKey::Ref { reference: FormId(i) }
}

fn enter(g: &mut Game<'_>, cell: u32) {
    g.set_actor_place(FormId::PLAYER_REF, Some(FormId(cell)), [0.; 3], 0.).unwrap();
    g.set_loaded([FormId(cell)].into());
}

fn opted() -> GameConfig {
    GameConfig { headless_departures: true, ..Default::default() }
}

fn cold<'a>(g: &Game<'a>, data: &'a GameData, forms: &'a FormStore, refs: &'a RefTable) -> Game<'a> {
    use fnv_game::snapshot_serde::{snapshot_from_slice, snapshot_to_vec};
    let bytes = snapshot_to_vec(&g.checked_snapshot().unwrap()).unwrap();
    let snap = snapshot_from_slice(&bytes).unwrap();
    let world = World::restore(forms, refs, &snap.sim).unwrap();
    Game::restore(data, world, opted(), &snap).unwrap()
}

#[test]
fn qualifiers_override_and_default_isolation() {
    let b = 0x7600;
    for (tes4, guard, patch, enabled) in [
        (true, Guard::Positive, false, true),
        (true, Guard::Bare, false, true),
        (true, Guard::Other, false, true),
        (true, Guard::Dynamic, false, true),
        (true, Guard::Missing, false, true),
        (true, Guard::WrongCell, false, true),
        (true, Guard::Away, true, true),
        (true, Guard::Away, false, false),
        (false, Guard::Away, false, true),
    ] {
        let (data, forms, refs) = fixture(b, 1, guard, patch, tes4);
        let cfg = GameConfig { headless_departures: enabled, ..Default::default() };
        let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), cfg);
        let key = actor(b + 10);
        enter(&mut g, b);
        g.frames(2);
        let stamp = g.instances[&key].run_last.unwrap();
        if patch {
            assert_eq!(g.var(key, 1).num(), 2., "winning positive comparison");
        }
        enter(&mut g, b + 3);
        g.frames(5);
        assert_eq!(g.instances[&key].run_last, Some(stamp));
    }
}

#[test]
fn aggregate_limit_fairness_and_reentry() {
    let b = 0x5900;
    let (data, forms, refs) = fixture(b, 60, Guard::Away, false, true);
    let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), opted());
    enter(&mut g, b);
    g.tick();
    let mut g = cold(&g, &data, &forms, &refs);
    enter(&mut g, b + 3);
    let read = |g: &Game<'_>| (10..70).map(|i| g.var(actor(b + i), 1).num()).collect::<Vec<_>>();
    for tick in 0..30 {
        let before = read(&g);
        g.tick();
        let after = read(&g);
        let changed: Vec<_> = (0..60).filter(|&i| before[i] != after[i]).collect();
        assert_eq!(changed, (tick % 15 * 4..tick % 15 * 4 + 4).collect::<Vec<_>>());
        assert!(changed.iter().all(|&i| after[i] - before[i] == 1.));
    }
    assert_eq!(read(&g), vec![2.; 60]);
    enter(&mut g, b);
    g.frames(3);
    assert_eq!(read(&g), vec![2.; 60]);
    enter(&mut g, b + 3);
    g.frames(15);
    assert_eq!(read(&g), vec![3.; 60]);
}

#[test]
fn holds_and_unvisited_references_do_not_run() {
    let b = 0x6800;
    let (data, forms, refs) = fixture(b, 2, Guard::Away, false, true);
    let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), opted());
    let key = actor(b + 10);
    g.instances.insert(key, fnv_game::game::Instance { script: Some(FormId(b + 1)), ..Default::default() });
    enter(&mut g, b + 3);
    let mut g = cold(&g, &data, &forms, &refs);
    g.tick();
    assert_eq!(g.instances[&key].run_last, None);
    enter(&mut g, b);
    g.tick();
    enter(&mut g, b + 3);
    g.world.set_enabled(FormId(b + 11), false).unwrap();
    g.scripts_held.insert(FormId(b + 10));
    g.tick();
    g.scripts_held.clear();
    g.toggles.scripts_off = true;
    g.tick();
    g.toggles.scripts_off = false;
    g.menu = Some(1001);
    g.tick();
    g.menu = None;
    g.gaps.jip3.time_frozen = true;
    g.tick();
    g.gaps.jip3.time_frozen = false;
    g.loading = true;
    g.tick();
    g.loading = false;
    g.world_logic_off = true;
    g.tick();
    g.world_logic_off = false;
    g.coop_guest = true;
    g.tick();
    g.coop_guest = false;
    assert_eq!(g.var(key, 1).num(), 0.);
    g.tick();
    assert_eq!(g.var(key, 1).num(), 1.);
    assert_eq!(g.var(actor(b + 11), 1).num(), 0.);
}

#[test]
fn inspection_budget_and_stale_actor() {
    let b = 0x5700;
    let (data, forms, refs) = fixture(b, 22, Guard::Away, false, true);
    let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), opted());
    enter(&mut g, b);
    g.tick();
    enter(&mut g, b + 3);
    g.scripts_held.extend((10..26).map(|i| FormId(b + i)));
    g.world.set_deleted(FormId(b + 26), true).unwrap();
    g.set_actor_place(FormId(b + 27), Some(FormId(0x900)), [0.; 3], 0.).unwrap();
    g.tick();
    assert!((10..32).all(|i| g.var(actor(b + i), 1).num() == 0.));
    g.tick();
    assert!((10..28).all(|i| g.var(actor(b + i), 1).num() == 0.));
    assert!((28..32).all(|i| g.var(actor(b + i), 1).num() == 1.));
    g.scripts_held.clear();
    g.frames(4);
    assert!((10..26).all(|i| g.var(actor(b + i), 1).num() == 1.));
}

#[test]
fn nonpersistent_and_never_loaded_are_not_far_actors() {
    let b = 0x7500;
    let (data, forms, mut refs) = fixture(b, 2, Guard::Away, false, true);
    let first = FormId(b + 10);
    let second = FormId(b + 11);
    let placed = refs.refs.get_mut(&first).unwrap();
    placed.flags &= !fnv_sim::refs::FLAG_PERSISTENT;
    placed.in_persistent_group = false;
    let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), opted());
    g.scripts_held.insert(second);
    enter(&mut g, b);
    g.frames(2);
    let last = g.instances[&actor(first.0)].run_last.unwrap();
    enter(&mut g, b + 3);
    g.scripts_held.clear();
    g.frames(3);
    let mut g = cold(&g, &data, &forms, &refs);
    g.frames(3);
    assert_eq!(g.instances[&actor(first.0)].run_last, Some(last));
    assert!(g.instances.get(&actor(second.0)).is_none_or(|i| i.run_last.is_none()));
}
