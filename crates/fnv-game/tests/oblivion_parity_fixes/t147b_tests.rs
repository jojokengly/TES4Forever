use super::*;
use fnv_game::game::{GameEnv, RunCtx};
use fnv_script::vm::XVal;

fn fixture(b: u32, patch: bool) -> (GameData, FormStore, RefTable) {
    let item = rec(b"MISC", b + 2, 0, &[sub(b"EDID", b"Pebble\0"), sub(b"DATA", &[0; 8])].concat(), true);
    let actor = |n: i32| {
        grup_top(
            b"NPC_",
            &rec(
                b"NPC_",
                b + 1,
                0,
                &[sub(b"FULL", b"Voyageur\0"), sub(b"CNTO", &[(b + 2).to_le_bytes(), n.to_le_bytes()].concat())]
                    .concat(),
                true,
            ),
            true,
        )
    };
    let mut refs = Vec::new();
    for (sig, id, base, label) in [(b"ACHR", b + 3, b + 1, "Walker"), (b"REFR", b + 4, b + 2, "Stone")] {
        let data = [45f32, 61., 8., 0., 0., 1.4].into_iter().flat_map(f32::to_le_bytes).collect::<Vec<_>>();
        refs.extend(rec(
            sig,
            id,
            0,
            &[
                sub(b"EDID", format!("{label}\0").as_bytes()),
                sub(b"NAME", &base.to_le_bytes()),
                sub(b"DATA", &data),
            ]
            .concat(),
            true,
        ));
    }
    let mut cell = rec(b"CELL", b, 0, &sub(b"DATA", &[1]), true);
    cell.extend(grup_children(b, 6, &grup_children(b, 8, &refs, true), true));
    let patches = if patch { vec![actor(4)] } else { vec![] };
    build_layers(true, &[actor(2), grup_top(b"MISC", &item, true), grup_top(b"CELL", &cell, true)], &patches)
}
fn create(g: &mut Game, source: &str) -> FormId {
    let result = g
        .run_query(
            &format!("Begin Function {{}}\nSetFunctionValue ({source}.CreateFullActorCopy)\nEnd"),
            Default::default(),
        )
        .unwrap();
    let XVal::Ref(id) = result else {
        panic!("no ref {result:?}");
    };
    assert!(FormId(id).is_dynamic(), "result {id:x}");
    FormId(id)
}
fn delete(g: &mut Game, id: FormId) {
    g.run_query(
        "Begin Function {}\nDeleteFullActorCopy\nEnd",
        RunCtx { self_ref: Some(id), ..Default::default() },
    )
    .unwrap();
}
fn cold<'a>(g: &Game<'a>) -> Game<'a> {
    let bytes = fnv_game::snapshot_serde::snapshot_to_vec(&g.snapshot()).unwrap();
    let snap = fnv_game::snapshot_serde::snapshot_from_slice(&bytes).unwrap();
    Game::restore(g.data, World::restore(g.world.forms, g.world.placed, &snap.sim).unwrap(), g.cfg.clone(), &snap)
        .unwrap()
}
#[test]
fn t147b_unmaterialized() {
    for (b, patch, count) in [(4100, false, 2), (8600, true, 4)] {
        let (data, forms, refs) = fixture(b, patch);
        let mut g = Game::new(&data, World::new(&forms, &refs, Default::default()), Default::default());
        let source = FormId(b + 3);
        assert!(g.world.peek(source).is_none());
        let copy = create(&mut g, "Walker");
        assert_eq!(g.world.item_count(copy, FormId(b + 2)).unwrap(), count);
        assert_eq!(g.world.peek(copy).unwrap().pos, [45., 61., 8.]);
        assert!(g.oblivion_scripts.actor_copies.contains(&copy));
    }
}
#[test]
fn t147b_live_copy() {
    let b = 6200;
    let (data, forms, refs) = fixture(b, false);
    let mut g = Game::new(&data, World::new(&forms, &refs, Default::default()), Default::default());
    let source = FormId(b + 3);
    let item = FormId(b + 2);
    g.world.add_item(source, item, 3).unwrap();
    let s = g.world.get(source).unwrap();
    s.scale = Some(1.25);
    s.inventory.as_mut().unwrap().set_equipped(item);
    let e = g.extra.entry(source).or_default();
    e.factions.insert(FormId(801), 2);
    e.spells.push(FormId(812));
    e.actor_values.insert(5, 73.);
    e.teammate = true;
    let copy = create(&mut g, "Walker");
    assert_eq!(g.world.item_count(copy, item).unwrap(), 5);
    assert_eq!(g.world.peek(copy).unwrap().inventory, g.world.peek(source).unwrap().inventory);
    assert_eq!(g.world.peek(copy).unwrap().scale, Some(1.25));
    assert_eq!(g.extra[&copy].actor_values.get(&5), Some(&73.));
    assert_eq!(g.extra[&copy].spells, g.extra[&source].spells);
    assert_eq!(g.extra[&copy].factions, g.extra[&source].factions);
    assert!(!g.extra[&copy].teammate);
    g.world.remove_item(copy, item, 1).unwrap();
    assert_eq!(g.world.item_count(source, item).unwrap(), 5);
    assert_eq!(
        g.events.iter().filter(|e| matches!(e.kind,EventKind::Placed{reference,..} if reference==copy)).count(),
        1
    );
    let mut g = cold(&g);
    assert_eq!(g.world.item_count(copy, item).unwrap(), 4);
    delete(&mut g, source);
    assert!(g.present(source));
    delete(&mut g, copy);
    delete(&mut g, copy);
    assert!(g.marked_for_delete_refs().contains(&copy));
    let mut g = cold(&g);
    assert_eq!(g.world.deleted_base(copy), Some(FormId(b + 1)));
    assert!(!g.present(copy));
    assert!(g.world.get(copy).is_err());
    assert!(!g.oblivion_scripts.actor_copies.contains(&copy));
    assert_ne!(create(&mut g, "Walker"), copy);
}
#[test]
fn t147b_bad_receiver() {
    let (data, forms, refs) = fixture(6100, false);
    let mut g = Game::new(&data, World::new(&forms, &refs, Default::default()), Default::default());
    g.world.get(FormId(6104)).unwrap();
    g.run_query("Begin Function {}\nStone.CreateFullActorCopy\nEnd", Default::default()).unwrap();
    assert!(g.oblivion_scripts.actor_copies.is_empty());
}
#[test]
fn t147b_compiler() {
    let (data, forms, refs) = fixture(5200, false);
    let g = Game::new(&data, World::new(&forms, &refs, Default::default()), Default::default());
    let source = "scn Monitor\nBegin OnTriggerActor Walker\nEnd\nBegin OnTriggerMob\nEnd\n";
    let c = fnv_script::compile::compile(source, &data.table, &GameEnv { g: &g }, None);
    assert!(c.errors().next().is_none(), "{:?}", c.errors().collect::<Vec<_>>());
    assert_eq!(data.table.blocks[&26], "OnTriggerActor");
    assert_eq!(data.table.blocks[&27], "OnTriggerMob");
    let other = FunctionTable::builtin().unwrap();
    assert_eq!(other.blocks[&26], "OnTriggerEnter");
    assert_eq!(other.blocks[&27], "OnTriggerLeave");
}

#[test]
fn t147b_filtered_trigger_identity() {
    use fnv_game::game::{event, InstKey};
    use fnv_script::vm::Value;
    for (b, patch, filter) in [(5200, false, "Walker"), (9200, true, "Player")] {
        let (mut data, forms, refs) = fixture(b, patch);
        let src=format!("scn Sensor\nref visitor\nshort count\nBegin OnTriggerActor {filter}\nif IsActionRef {filter}\nset visitor to GetActionRef\nendif\nEnd\nBegin OnTriggerMob\nset count to count + 1\nEnd");
        let c = {
            let g = Game::new(&data, World::new(&forms, &refs, Default::default()), Default::default());
            fnv_script::compile::compile(&src, &data.table, &GameEnv { g: &g }, None)
        };
        assert!(c.errors().next().is_none(), "{:?}", c.diags);
        let d = c.decode(&data.table);
        let id = FormId(b + 8);
        let unit = fnv_script::ScriptUnit {
            plugin: "Probe.esp".into(),
            owner: fnv_script::UnitOwner::Other { sig: "SCPT".into(), form: id.0, ordinal: 0 },
            kind: fnv_script::ScriptKind::Object,
            header: Default::default(),
            variables: c.variables,
            refs: c.refs,
            has_scda: true,
            bytes: c.bytes,
            source: Some(src),
        };
        data.scripts.insert(id, data.units.len());
        data.units.push(fnv_game::data::Compiled::new(unit, d.program, d.report.raw_total()));
        let mut g = Game::new(&data, World::new(&forms, &refs, Default::default()), Default::default());
        let r = FormId(b + 4);
        let k = InstKey::Ref { reference: r };
        let player = FormId::PLAYER_REF;
        let npc = FormId(b + 3);
        let wanted = if patch { player } else { npc };
        for a in [player, npc] {
            let ctx = RunCtx { self_ref: Some(r), action_ref: Some(a), ..Default::default() };
            assert_eq!(
                g.run_event(k, id, event::ON_TRIGGER_ENTER, Some(Value::Ref(a.0)), ctx.clone()),
                a == wanted
            );
            assert!(g.run_event(k, id, event::ON_TRIGGER_LEAVE, Some(Value::Ref(a.0)), ctx));
        }
        let script = data.script(id).unwrap();
        assert_eq!(g.var(k, script.var_index("visitor").unwrap()).as_form(), Some(wanted.0));
        assert_eq!(g.var(k, script.var_index("count").unwrap()).num(), 2.);
    }
}
#[test]
fn t147b_player_local_receiver_and_rejection() {
    let (data, forms, refs) = fixture(6100, false);
    let mut g = Game::new(&data, World::new(&forms, &refs, Default::default()), Default::default());
    let p = FormId::PLAYER_REF;
    g.world.add_item(p, FormId(6102), 4).unwrap();
    let copy = create(&mut g, "Player");
    assert_eq!(g.world.item_count(copy, FormId(6102)).unwrap(), 4);
    g.extra.entry(copy).or_default().dead = true;
    delete(&mut g, copy);
    assert!(!g.present(copy));
    let actor = FormId(6103);
    g.world.set_enabled(actor, false).unwrap();
    g.run_query("Begin Function {}\nWalker.CreateFullActorCopy\nEnd", Default::default()).unwrap();
    assert!(g.oblivion_scripts.actor_copies.is_empty());
}

#[test]
fn t147b_installed_actor_copy_scripts() {
    use fnv_game::game::{event, InstKey};
    use fnv_script::vm::Value;
    use std::path::Path;
    let Some(dir) = std::env::var_os("NVF_OBLIVION_DATA") else { return };
    let mut dir = std::path::PathBuf::from(dir);
    if !dir.join("Oblivion.esm").exists() {
        dir.push("Data");
    }
    let plugins = ["Oblivion.esm", "DLCShiveringIsles.esp"].map(|n| Plugin::open(&dir.join(n)).unwrap());
    let lo = LoadOrder::new(&plugins).expect("load order");
    let schema_dir = fnv_esm::schema::schema_dir_for(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas"),
        HeaderFormat::Tes4,
    );
    let schema = Schema::load_dir(&schema_dir).expect("oblivion schema");
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let table = FunctionTable::builtin().expect("builtin table");
    let functions: serde_json::Value = serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).unwrap();
    let data = GameData::build(&lo, &schema, table, &functions, &refs);

    let mut g = Game::new(&data, World::new(&forms, &refs, Default::default()), Default::default());
    let player = FormId::PLAYER_REF;
    g.world.get(player).unwrap();
    let stone = FormId(0x16b88);
    let stone_script = FormId(0xaee99);
    assert_eq!(g.ref_script(stone), Some(stone_script));
    let before = g.world.peek(player).unwrap().inventory.clone();
    assert!(g.ref_event(stone, event::GAME_MODE, None, None));
    let key = InstKey::Ref { reference: stone };
    let index = data.script(stone_script).unwrap().var_index("SE11DopplegangerRef").unwrap();
    let copy = FormId(g.var(key, index).as_form().unwrap());
    assert!(g.oblivion_scripts.actor_copies.contains(&copy));
    assert!(g.extra[&copy].spells.contains(&data.by_edid("SE11DopplegangerSpell").unwrap()));
    assert_eq!(g.world.peek(player).unwrap().inventory, before);
    assert_ne!(g.world.peek(copy).unwrap().pos, g.world.peek(player).unwrap().pos);
    let mut g = cold(&g);
    assert_eq!(g.var(key, index).as_form(), Some(copy.0));
    let quest = data.by_edid("MQ14").unwrap();
    g.quest(quest).stages_done.insert(50);
    let martin = data.by_edid("MartinRef").unwrap();
    assert!(g.ref_event(martin, event::ON_LOAD, None, None));
    let statue = *g.oblivion_scripts.actor_copies.iter().find(|&&id| id != copy).unwrap();
    assert_eq!(g.world.peek(statue).unwrap().scale, Some(1.8));
    let q = data.by_edid("DASkullofCorruption").unwrap();
    let (qk, qs) = g.instance_of(q).unwrap();
    let set = |g: &mut Game, name: &str, value| {
        g.store(qk, Some(qs), data.script(qs).unwrap().var_index(name).unwrap(), value, "fixture", false)
    };
    let target = data.by_edid("BaurusRef").unwrap();
    g.world.set_enabled(target, true).unwrap();
    set(&mut g, "target", Value::Ref(target.0));
    set(&mut g, "spellworking", Value::Num(1.));
    let staff = FormId(0x73a58);
    let item = data.by_edid("DASkullCorruption").unwrap();
    let k = InstKey::Item { holder: player, item };
    let run = |g: &mut Game| {
        g.run_event(k, staff, event::GAME_MODE, None, RunCtx { self_ref: Some(player), ..Default::default() })
    };
    assert!(run(&mut g));
    let summoned = FormId(g.var(k, data.script(staff).unwrap().var_index("summon").unwrap()).as_form().unwrap());
    assert!(g.oblivion_scripts.actor_copies.contains(&summoned));
    assert_eq!(g.world.peek(summoned).unwrap().base, refs.get(target).unwrap().base);
    set(&mut g, "goAway", Value::Num(1.));
    g.store(
        k,
        Some(staff),
        data.script(staff).unwrap().var_index("timer").unwrap(),
        Value::Num(2.),
        "fixture",
        false,
    );
    assert!(run(&mut g));
    assert!(!g.present(summoned));
    assert!(g.present(target));
    assert!(g.marked_for_delete_refs().contains(&summoned));
}

#[test]
fn t147b_leveled_creature_preserves_pick() {
    let mut groups = vec![];
    for id in [8801u32, 8802] {
        groups.push(grup_top(b"CREA", &rec(b"CREA", id, 0, &sub(b"FULL", b"Bestiole\0"), true), true));
    }
    let list = |id: u32| {
        grup_top(
            b"LVLC",
            &rec(
                b"LVLC",
                8803,
                0,
                &[
                    sub(b"LVLD", &[0]),
                    sub(b"LVLF", &[0]),
                    sub(b"LVLO", &[1u32.to_le_bytes(), id.to_le_bytes(), 1u32.to_le_bytes()].concat()),
                ]
                .concat(),
                true,
            ),
            true,
        )
    };
    groups.push(list(8801));
    let r = rec(
        b"ACRE",
        8804,
        0,
        &[sub(b"EDID", b"Watcher\0"), sub(b"NAME", &8803u32.to_le_bytes()), sub(b"DATA", &[0; 24])].concat(),
        true,
    );
    let cell = [
        rec(b"CELL", 8805, 0, &sub(b"DATA", &[1]), true),
        grup_children(8805, 6, &grup_children(8805, 8, &r, true), true),
    ]
    .concat();
    groups.push(grup_top(b"CELL", &cell, true));
    for (patch, expected) in [(vec![], 8801), (vec![list(8802)], 8802)] {
        let (data, forms, refs) = build_layers(true, &groups, &patch);
        let mut g = Game::new(&data, World::new(&forms, &refs, Default::default()), Default::default());
        let copy = create(&mut g, "Watcher");
        assert_eq!(g.world.peek(copy).unwrap().base, FormId(expected));
        assert_eq!(g.world.peek(FormId(8804)).unwrap().base, FormId(8803));
    }
}
