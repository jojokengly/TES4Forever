use super::*;

fn disposition(actor: &str, label: &str) -> Value {
    json!({"op":"call","line":format!("{actor}.GetDisposition player"),"label":label})
}
fn value(t: &Value, label: &str) -> f64 {
    t["observations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["label"] == label)
        .unwrap()["value"]
        .as_f64()
        .unwrap()
}
fn clean(t: &Value) {
    assert!(
        t["steps"]
            .as_array()
            .unwrap()
            .iter()
            .all(|s| s.get("error").is_none()),
        "{}",
        t["steps"]
    );
    assert!(!t["events"].as_array().unwrap().iter().any(|e| matches!(
        e["kind"].as_str(),
        Some("call_failed" | "script_error" | "crime" | "combat_started")
    )));
}
fn walker(_: &Game<'_>, _: FormId) -> Option<Body> {
    Some(Body::walker(100., 1.))
}
#[test]
fn touch_projectile_override_and_cold() {
    for (b, range, patch, bonus) in [
        (0x7400, 1, false, 20.),
        (0x7801, 2, false, 20.),
        (0x8201, 1, true, 5.),
    ] {
        let f = scene(b, b"CHRM", range, 0, patch, Some(walker), 180.);
        let who = FormId(b + 10).to_string();
        let t = run(
            &f,
            b,
            json!([disposition(&who,"base"),at_actor(b),disposition(&who,"now"),
   {"op":"save_load"},disposition(&who,"cold"),{"op":"advance_seconds","seconds":4},disposition(&who,"expired")]),
        );
        clean(&t);
        let base = value(&t, "base");
        assert_eq!(value(&t, "now"), (base + bonus).min(100.));
        assert_eq!(value(&t, "cold"), value(&t, "now"));
        assert_eq!(value(&t, "expired"), base);
    }
}
#[test]
fn missing_geometry_surface_and_area_refuse_before_payment() {
    let b = 0x8700;
    let mut f = scene(b, b"CHRM", 1, 0, false, Some(walker), 180.);
    no_payment(&f, b, cast(b));
    let catalog = Arc::make_mut(f.0.headless_magic.as_mut().unwrap());
    catalog.spells.get_mut(&FormId(b)).unwrap().effects[0].area = 2;
    f.0.effect_items.get_mut(&FormId(b)).unwrap()[0].area = 2;
    no_payment(&f, b, at_actor(b));
    f.0.headless_navigation = None;
    no_payment(&f, b, at_actor(b));
}
#[test]
fn installed_purchased_charm_on_actor() {
    let Some(root) = std::env::var_os("NVF_OBLIVION_DATA") else {
        return;
    };
    let dir = Path::new(&root).join("Data");
    let schemas = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    let plugins = [Plugin::open(dir.join("Oblivion.esm")).unwrap()];
    let lo = LoadOrder::new(&plugins).unwrap();
    let schema = Schema::load_dir(schemas.join("oblivion")).unwrap();
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let mut data = GameData::build(
        &lo,
        &schema,
        fnv_script::FunctionTable::builtin().unwrap(),
        &serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).unwrap(),
        &refs,
    );
    data.headless_magic = Some(Arc::new(
        OblivionMagicData::load_from_load_order(&lo).unwrap(),
    ));
    let assets = Assets::open(&lo, &schema, &dir, &schemas.join("nif"), [FormId(0x302f4)]).unwrap();
    assert!(assets.unknown.is_empty());
    data.headless_navigation = Some(assets.new_spell_case(walker, |g| {
        let (_, mut p) = live(g, FormId::PLAYER_REF)?;
        p[2] += 60.;
        Some(p)
    }));
    let seller = "0x0002CB2E";
    let actor = "OlavRef";
    let spell = "0x000A97AF";
    let mut input=runner::parse_input_value(&json!({"format":runner::ACTIONS_FORMAT,
 "given":[{"kind":"global","name":"GameHour","value":12},{"kind":"item_count","of":"player","item":"0x0000000F","count":550},
 {"kind":"actor_value","of":"player","av":"Illusion","value":75}],
 "actions":[{"op":"move_player","to":seller},{"op":"talk","actor":seller,"topic":"0x000000C8"},{"op":"wait_talk","max_frames":6000},
 {"op":"buy_spell","spell":spell},{"op":"end_talk"},{"op":"move_player","to":actor},disposition(actor,"base"),
 {"op":"cast_spell","spell":spell,"target":actor},disposition(actor,"now"),{"op":"save_load"},disposition(actor,"cold"),
 {"op":"advance_seconds","seconds":29},disposition(actor,"active"),{"op":"advance_seconds","seconds":2},disposition(actor,"expired")]})).unwrap();
    let t = runner::run(&data, &forms, &refs, &input).unwrap();
    clean(&t);
    assert_eq!(value(&t, "now"), value(&t, "base") + 24.);
    assert_eq!(value(&t, "active"), value(&t, "now"));
    assert_eq!(value(&t, "cold"), value(&t, "now"));
    assert_eq!(value(&t, "expired"), value(&t, "base"));
    input.actions.truncate(11);
    input.actions.push(runner::Action::WaitHours { hours: 1 });
    input
        .actions
        .push(runner::parse_action_value(&disposition(actor, "waited")).unwrap());
    let waited = runner::run(&data, &forms, &refs, &input).unwrap();
    clean(&waited);
    assert_eq!(value(&waited, "waited"), value(&waited, "base"));
}

#[test]
fn nominal_charm_cannot_bypass_winning_hostility_or_missing_inputs() {
    let b = 0x8710;
    let mut f = scene(b, b"CHRM", 2, 0, false, Some(walker), 180.);
    let m = f.0.effect_items[&FormId(b)][0].effect;
    Arc::make_mut(f.0.headless_magic.as_mut().unwrap())
        .magic_effects
        .get_mut(&m)
        .unwrap()
        .flags |= fnv_game::oblivion_magic::MGEF_FLAG_HOSTILE;
    no_payment(&f, b, at_actor(b));
    let mut missing = scene(b, b"CHRM", 1, 0, false, Some(walker), 180.);
    missing
        .0
        .form_flags
        .insert(m, fnv_esm::raw::record_flags::DELETED);
    no_payment(&missing, b, at_actor(b));
    let far = scene(b, b"CHRM", 1, 0, false, Some(walker), 1200.);
    no_payment(&far, b, at_actor(b));
}

#[test]
fn condition_caster_pause_cleanup_and_restore_validation() {
    use fnv_game::{
        cond::{Cmp, Condition, Operand, RunOn},
        oblivion_magic::execute_effect,
        oblivion_scripts::{base_disposition, effective_disposition},
    };
    let b = 0x8840;
    let (d, f, r) = scene(b, b"CHRM", 1, 0, false, Some(walker), 180.);
    let mut g = Game::new(
        &d,
        fnv_sim::World::new(&f, &r, fnv_sim::SimConfig::default()),
        fnv_game::game::GameConfig::default(),
    );
    g.new_game();
    let actor = FormId(b + 10);
    let pc = FormId::PLAYER_REF;
    let source = FormId(b);
    let catalog = d.headless_magic.as_ref().unwrap();
    let spell = &catalog.spells[&source];
    g.set_loaded([FormId(b + 1)].into_iter().collect());
    let caster = g.spell_actor_snapshot(pc, catalog).unwrap();
    let target = g.spell_actor_snapshot(actor, catalog).unwrap();
    let outcome = execute_effect(&spell.effects[0], catalog, &caster, &target, 1.);
    let check = |g: &mut Game| {
        g.conditions_pass(
            &[Condition {
                cmp: Cmp::Ge,
                or: false,
                run_on: RunOn::Subject,
                function: 76,
                params: vec![],
                rhs: Operand::Value(95.),
            }],
            Some(actor),
            Some(pc),
            "condition",
        )
    };
    g.extra
        .entry(actor)
        .or_default()
        .dispositions
        .insert(pc, 85.);
    let other = effective_disposition(&g, actor, actor);
    assert!(!check(&mut g));
    let cast = |g: &mut Game| {
        assert!(g
            .apply_oblivion_actor_impact(source, pc, actor, &outcome)
            .is_some())
    };
    cast(&mut g);
    assert!(check(&mut g));
    assert_eq!(effective_disposition(&g, actor, actor), other);
    assert_eq!(effective_disposition(&g, actor, pc), 100.);
    assert_eq!(base_disposition(&g, actor, pc), 85.);
    assert!(g.fighting.is_empty() && g.crimes.notes.is_empty());
    runner::call_value(&mut g, &format!("{actor}.ModDisposition player -5")).unwrap();
    assert_eq!(base_disposition(&g, actor, pc), 80.);
    assert_eq!(effective_disposition(&g, actor, pc), 100.);
    let original = g.oblivion_scripts.headless_charms[&actor].remaining;
    g.open_menu(1001);
    g.tick();
    g.close_menu();
    assert_eq!(
        g.oblivion_scripts.headless_charms[&actor].remaining,
        original
    );
    g.tick();
    assert!(g.oblivion_scripts.headless_charms[&actor].remaining < original);
    cast(&mut g);
    assert_eq!(
        g.oblivion_scripts.headless_charms[&actor].remaining,
        original
    );
    assert_eq!(g.oblivion_scripts.headless_charms.len(), 1);
    let snap = g.checked_snapshot().unwrap();
    let restore = |s: &fnv_game::game::GameSnapshot| {
        Game::restore(
            &d,
            fnv_sim::World::restore(&f, &r, &s.sim).unwrap(),
            fnv_game::game::GameConfig::default(),
            s,
        )
        .unwrap()
    };
    // FormId map keys and every stored identity follow the save remapper.
    let mut shifted = serde_json::to_value(&snap.oblivion_scripts.headless_charms).unwrap();
    let names = ["First.esm", "Source.esp"];
    let entry = |name: &str| fnv_save::PluginEntry {
        name: name.into(),
        size: 0,
    };
    let map = fnv_save::PluginRemap::from_names(&[entry(names[1])], &names.map(String::from));
    fnv_save::remap_json(&mut shifted, &map);
    let row = &shifted[FormId(actor.0 + 0x0100_0000).to_string()];
    for (key, original) in [
        ("base", b + 9),
        ("source", b),
        ("caster", pc.0),
        ("effect", b + 16),
    ] {
        assert_eq!(
            row[key],
            FormId(original + 0x0100_0000).to_string(),
            "{shifted}"
        );
    }

    let mut back = restore(&snap);
    assert!(check(&mut back));
    let mut missing = g.checked_snapshot().unwrap();
    missing.drop_gone(|id| id == source);
    assert!(missing.oblivion_scripts.headless_charms.is_empty());
    let mut stale = snap;
    stale
        .oblivion_scripts
        .headless_charms
        .get_mut(&actor)
        .unwrap()
        .base = source;
    assert!(restore(&stale).oblivion_charms.is_empty());
    runner::call_value(&mut g, &format!("{actor}.Dispel {source}")).unwrap();
    assert!(!check(&mut g));
    assert_eq!(base_disposition(&g, actor, pc), 80.);
    cast(&mut g);
    assert!(g.kill(actor, Some(pc)));
    assert!(g.oblivion_charms.is_empty() && g.oblivion_scripts.headless_charms.is_empty());
    runner::call_value(&mut back, &format!("{actor}.MarkForDelete")).unwrap();
    assert!(back.oblivion_charms.is_empty());
}
