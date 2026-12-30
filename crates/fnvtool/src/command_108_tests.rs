use super::*;

fn body(_: &Game<'_>, _: FormId) -> Option<Body> {
    Some(Body::walker(100., 1.))
}

fn attack(b: u32) -> Value {
    json!({"op":"call","line":format!("{}.GetShouldAttack player",FormId(b+10)),"label":"attack"})
}

#[test]
fn direct_command_changes_real_hostility() {
    let b = 0x9300;
    let f = scene(b, b"COHU", 1, 0, false, Some(body), 180.);
    let t = run(
        &f,
        b,
        json!([attack(b),at_actor(b),attack(b),{"op":"save_load"},attack(b),{"op":"advance_seconds","seconds":4},attack(b)]),
    );
    assert!(t["steps"]
        .as_array()
        .unwrap()
        .iter()
        .all(|s| s["error"].is_null()));
    assert_eq!(decisions(&t, "attack"), [1., 0., 0., 1.]);
}

fn query(id: FormId, name: &str, arg: FormId) -> Value {
    json!({"op":"call","line":format!("{id}.{name} {arg}"),"label":name})
}

fn impacts(trace: &Value) -> Vec<&Value> {
    trace["observations"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|r| r["impacts"].get(0))
        .collect()
}

fn decisions(t: &Value, label: &str) -> Vec<f64> {
    t["observations"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|o| o["label"] == label)
        .map(|o| o["value"].as_f64().unwrap())
        .collect()
}

#[test]
fn aimed_kinds_queries_and_callback() {
    for (i, sig) in [b"COHU", b"COCR"].into_iter().enumerate() {
        for range in [1, 2] {
            let b = 0x9600 + i as u32 * 100 + u32::from(range);
            let f = scene(b, sig, range, 5, false, Some(body), 180.);
            let who = FormId(b + 10);
            let effect = f.0.mgef_by_fourcc[sig];
            let has = query(who, "HasMagicEffect", effect);
            let source = query(who, "IsSpellTarget", FormId(b));
            let t = run(
                &f,
                b,
                json!([has,source,at_actor(b),has,source,{"op":"save_load"},has,source,query(who,"Dispel",FormId(b)),has,source]),
            );
            assert!(
                t["steps"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|r| r.get("error").is_none()),
                "{} {}",
                t["steps"],
                t["observations"]
            );
            let hit = impacts(&t)[0];
            assert_eq!(hit["controlled"], true, "{hit}");
            assert_eq!(hit["ceiling"], 5);
            assert_eq!(hit["recipient"], who.to_string());
            assert_eq!(decisions(&t, "HasMagicEffect"), [0., 1., 1., 0.]);
            assert_eq!(decisions(&t, "IsSpellTarget"), [0., 1., 1., 0.]);
            assert_eq!(
                t["events"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|e| e["kind"] == "stage_set")
                    .count(),
                1,
                "{}",
                t["events"]
            );
            let mut wrong = at_actor(b);
            wrong["target"] = json!(FormId(b + 19).to_string());
            let t = run(&f, b, json!([wrong]));
            assert!(!impacts(&t).is_empty(), "{}", t["steps"]);
            assert_eq!(impacts(&t)[0]["reason"], "wrong kind");
            assert!(!t["events"]
                .as_array()
                .unwrap()
                .iter()
                .any(|e| e["kind"] == "stage_set"));
        }
    }
}

#[test]
fn winning_level_and_refresh() {
    let b = 0x9b10;
    for (level, patch, expected) in [
        (5, false, true),
        (6, false, false),
        (5, true, false),
        (1, true, true),
    ] {
        let f = scene(b, b"COCR", 1, level, patch, Some(body), 180.);
        let t = run(&f, b, json!([at_actor(b), attack(b)]));
        assert!(!impacts(&t).is_empty(), "{}", t["steps"]);
        let hit = impacts(&t)[0];
        assert_eq!(hit["controlled"], expected, "{hit}");
        assert_eq!(hit["level"].as_f64(), Some(f64::from(level)));
        assert_eq!(hit["ceiling"], if patch { 1 } else { 5 });
        assert_eq!(decisions(&t, "attack"), [if expected { 0. } else { 1. }]);
    }
    let f = scene(b, b"COHU", 1, 0, false, Some(body), 180.);
    let t = run(
        &f,
        b,
        json!([at_actor(b),{"op":"advance_seconds","seconds":2},at_actor(b),
        {"op":"advance_seconds","seconds":2},attack(b),{"op":"advance_seconds","seconds":2},attack(b)]),
    );
    assert_eq!(impacts(&t).len(), 2, "{}", t["steps"]);
    assert_eq!(decisions(&t, "attack"), [0., 1.]);
}

#[test]
fn unavailable_or_hostile_never_pays() {
    let b = 0x9211;
    for mode in [
        "hostile",
        "missing",
        "deleted",
        "geometry",
        "area",
        "mixed",
        "instant",
        "unreachable",
        "catalog",
    ] {
        let mut f = scene(
            b,
            b"COHU",
            1,
            0,
            false,
            Some(body),
            if mode == "unreachable" { 1600. } else { 180. },
        );
        let effect = f.0.mgef_by_fourcc[b"COHU"];
        let data = &mut f.0;
        let spell = Arc::make_mut(data.headless_magic.as_mut().unwrap())
            .spells
            .get_mut(&FormId(b))
            .unwrap();
        let slots = data.effect_items.get_mut(&FormId(b)).unwrap();
        match mode {
            "hostile" => data.magic_effects.get_mut(&effect).unwrap().flags |= 1,
            "missing" => {
                data.magic_effects.remove(&effect);
            }
            "deleted" => {
                data.form_flags.insert(effect, 32);
            }
            "geometry" => data.headless_navigation = None,
            "area" => {
                spell.effects[0].area = 1;
                slots[0].area = 1;
            }
            "instant" => {
                spell.effects[0].duration = 0;
                slots[0].duration = 0;
            }
            "mixed" => {
                spell.effects.push(spell.effects[0]);
                slots.push(slots[0].clone());
            }
            "catalog" => data.headless_magic = None,
            _ => {}
        }
        no_payment(&f, b, at_actor(b));
    }
}

#[test]
fn decision_round_persistence_and_invalidation() {
    use fnv_game::{
        cond::{Cmp, Condition, Operand, RunOn},
        detection::{Band, Detection},
    };
    let b = 0x9851;
    let (d, f, r) = scene(b, b"COHU", 1, 0, false, Some(body), 180.);
    let mut g = Game::new(
        &d,
        fnv_sim::World::new(&f, &r, Default::default()),
        Default::default(),
    );
    g.new_game();
    let pc = FormId::PLAYER_REF;
    let actor = FormId(b + 10);
    let other = FormId(b + 19);
    let source = FormId(b);
    let effect = d.mgef_by_fourcc[b"COHU"];
    g.set_loaded([FormId(b + 1)].into_iter().collect());
    let sight = Detection {
        band: Band::Detected,
        value: 50.,
        clear: true,
        seen: true,
        ..Default::default()
    };
    let threat = |g: &mut Game<'_>| {
        g.observe_threat(actor, pc, &sight, [0.; 3]);
        g.awareness
            .get(actor)
            .is_some_and(|a| a.targets.contains_key(&pc))
    };
    let condition = |g: &mut Game<'_>, function, id: FormId| {
        g.conditions_pass(
            &[Condition {
                cmp: Cmp::Eq,
                or: false,
                run_on: RunOn::Subject,
                function,
                params: vec![fnv_script::vm::ArgValue::Value(fnv_script::vm::Value::Ref(
                    id.0,
                ))],
                rhs: Operand::Value(1.),
            }],
            Some(actor),
            Some(pc),
            "command",
        )
    };
    g.begin_detection_round();
    g.prepare_round_hostility(&[actor, pc, other]);
    assert!(g.would_attack(actor, pc) && g.would_attack(actor, other));
    assert!(threat(&mut g));
    // Load a serialized active row into an already warm hostility round.
    let saved = json!({"caster":pc,"base":FormId(b+9),"effect":effect,"source":source,"remaining":std::time::Duration::from_secs(2)});
    g.oblivion_scripts
        .headless_commands
        .insert(actor, serde_json::from_value(saved).unwrap());
    assert!(!threat(&mut g));
    assert!(g.would_attack(actor, other));
    assert_eq!(g.round_hostility(actor, pc), Some(false));
    assert!(g.hostility_reason(actor, pc).is_none());
    g.keep_round_hostility([((actor, pc), false)]);
    assert!(condition(&mut g, 214, effect));
    assert!(condition(&mut g, 223, source));
    g.end_detection_round();
    g.open_menu(1001);
    g.frames(8);
    g.close_menu();
    assert_eq!(
        g.oblivion_scripts.headless_commands[&actor]
            .remaining
            .as_secs_f32(),
        2.
    );
    let snap = g.checked_snapshot().unwrap();
    let restore = |s: &fnv_game::game::GameSnapshot| {
        Game::restore(
            &d,
            fnv_sim::World::restore(&f, &r, &s.sim).unwrap(),
            Default::default(),
            s,
        )
        .unwrap()
    };
    let mut cold = restore(&snap);
    assert!(!cold.would_attack(actor, pc));
    cold.frames(125);
    assert!(cold.would_attack(actor, pc));
    assert!(threat(&mut cold));
    assert!(!condition(&mut cold, 214, effect));
    assert!(!condition(&mut cold, 223, source));
    let mut shifted = serde_json::to_value(&snap.oblivion_scripts.headless_commands).unwrap();
    let map = fnv_save::PluginRemap::from_names(
        &[fnv_save::PluginEntry {
            name: "Source.esm".into(),
            size: 0,
        }],
        &["Other.esm".into(), "Source.esm".into()],
    );
    fnv_save::remap_json(&mut shifted, &map);
    let row = &shifted[FormId(actor.0 + 0x0100_0000).to_string()];
    for (key, id) in [("base", b + 9), ("source", b), ("effect", effect.0)] {
        assert_eq!(row[key], json!(FormId(id + 0x0100_0000)));
    }
    for mode in ["delete", "death", "dispel", "invalid"] {
        let mut copy = restore(&snap);
        match mode {
            "delete" => {
                runner::call_value(&mut copy, &format!("{actor}.MarkForDelete")).unwrap();
            }
            "death" => {
                assert!(copy.kill(actor, None));
            }
            "dispel" => {
                runner::call_value(&mut copy, &format!("{actor}.DispelAllSpells")).unwrap();
            }
            _ => {
                let mut stale = copy.checked_snapshot().unwrap();
                stale
                    .oblivion_scripts
                    .headless_commands
                    .get_mut(&actor)
                    .unwrap()
                    .base = other;
                copy = restore(&stale);
            }
        }
        assert!(copy.oblivion_scripts.headless_commands.is_empty(), "{mode}");
    }
}

#[test]
fn scripted_dispel_and_immunity_boundaries() {
    use fnv_game::oblivion_magic::{
        armor_spell_effectiveness, resolve_hostile_magic_hit, EffectActorSnapshot,
        HostileHitResolution, MagicAiEvent,
    };
    let b = 0x9410;
    let f = scene(b, b"COHU", 1, 1, true, Some(body), 180.);
    let t = run(&f, b, json!([at_actor(b), attack(b)]));
    let hit = impacts(&t)[0];
    assert_eq!(hit["listener"], true, "{hit}");
    assert_eq!(hit["remaining"], 0., "{hit}");
    assert_eq!(decisions(&t, "attack"), [1.]);
    assert_eq!(
        t["events"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["block"] == "onMagicEffectHit")
            .count(),
        1
    );
    let mut f = scene(b, b"COCR", 1, 99, false, Some(body), 180.);
    let d = &mut f.0;
    let catalog = Arc::make_mut(d.headless_magic.as_mut().unwrap());
    let mut item = catalog.spells[&FormId(b)].effects[0];
    let mut target = EffectActorSnapshot {
        is_creature: true,
        ..Default::default()
    };
    target.resists.spell_reflect = 100.;
    target.resists.spell_absorb = 100.;
    let armored = armor_spell_effectiveness(true, false, 0, 0);
    for (mag, eff) in [(20, armored), (100, armored), (100, 1.)] {
        item.magnitude = mag;
        let res = resolve_hostile_magic_hit(
            0,
            &item,
            catalog,
            &Default::default(),
            &target,
            eff,
            10.,
            false,
            0.,
            0.,
        );
        let HostileHitResolution::Applied { outcome } = res else {
            panic!("nonhostile command was reflected")
        };
        let Some(MagicAiEvent::CommandCreature { max_level, .. }) = outcome.ai_event else {
            panic!()
        };
        if eff == 1. {
            assert_eq!(max_level, u32::MAX)
        } else {
            assert!(max_level < mag / 4)
        }
    }
    catalog.spells.get_mut(&FormId(b)).unwrap().effects[0].magnitude = 100;
    d.effect_items.get_mut(&FormId(b)).unwrap()[0].magnitude = 100;
    let t = run(&f, b, json!([at_actor(b)]));
    assert_eq!(impacts(&t)[0]["controlled"], true, "{}", t["observations"]);
}

#[test]
fn projectile_uses_current_geometry_and_resolved_base() {
    let b = 0x9441;
    let mut f = scene(b, b"COCR", 2, 1, false, Some(body), 220.);
    let t = run(&f, b, json!([at_actor(b)]));
    assert_eq!(impacts(&t)[0]["base"], FormId(b + 22).to_string());
    f.0.leveled_actors
        .get_mut(&FormId(b + 16))
        .unwrap()
        .chance_none = 100;
    no_payment(&f, b, at_actor(b));

    // The creature between player and NPC enters the ray only after launch.
    let f = scene(
        b,
        b"COHU",
        2,
        1,
        false,
        Some(|g, id| {
            if id == FormId(0x9441 + 19) && g.frame == 0 {
                Some(Body {
                    radius: 8.,
                    height: 20.,
                    speed: 90.,
                })
            } else {
                body(g, id)
            }
        }),
        360.,
    );
    let input=runner::parse_input_value(&json!({"format":runner::ACTIONS_FORMAT,"given":[
        {"kind":"place","ref":"player","cell":FormId(b+1).to_string(),"pos":[0,0,0]},
        {"kind":"place","ref":FormId(b+19).to_string(),"cell":FormId(b+1).to_string(),"pos":[90,0,0]}],
        "actions":[at_actor(b),attack(b)]})).unwrap();
    let t = runner::run(&f.0, &f.1, &f.2, &input).unwrap();
    assert!(!impacts(&t).is_empty(), "{}", t["steps"]);
    let hit = impacts(&t)[0];
    assert_eq!(hit["actor"], FormId(b + 19).to_string());
    assert_eq!(hit["controlled"], false);
    assert_eq!(decisions(&t, "attack"), [1.]);
    assert_eq!(t["observations"][0]["committed"], true);
}

#[test]
fn wait_expiry_and_preflight_obstruction() {
    let b = 0x9380;
    let mut f = scene(b, b"COHU", 1, 1, false, Some(body), 180.);
    f.0.actors.get_mut(&FormId(b + 22)).unwrap().aggression = Some(0);
    let t = run(
        &f,
        b,
        json!([at_actor(b),attack(b),{"op":"wait_hours","hours":1},attack(b)]),
    );
    assert!(
        t["steps"]
            .as_array()
            .unwrap()
            .iter()
            .all(|s| s["error"].is_null()),
        "{}",
        t["steps"]
    );
    assert_eq!(decisions(&t, "attack"), [0., 1.]);
    for mode in ["blocked", "dead", "missing_spell", "unknown", "no_mana"] {
        let mut f = scene(b, b"COHU", 2, 1, false, Some(body), 180.);
        match mode {
            "blocked" => {
                let input=runner::parse_input_value(&json!({"format":runner::ACTIONS_FORMAT,"given":[
                    {"kind":"place","ref":"player","cell":FormId(b+1).to_string(),"pos":[0,0,0]},
                    {"kind":"place","ref":FormId(b+19).to_string(),"cell":FormId(b+1).to_string(),"pos":[45,0,0]}],
                    "actions":[at_actor(b)]})).unwrap();
                let t = runner::run(&f.0, &f.1, &f.2, &input).unwrap();
                assert!(t["steps"][0]["error"].is_string(), "{}", t["steps"]);
                assert_eq!(mana(&t), mana(&run(&f, b, json!([]))));
                continue;
            }
            "dead" => f.0.actors.get_mut(&FormId(b + 9)).unwrap().zero_health = true,
            "missing_spell" => {
                Arc::make_mut(f.0.headless_magic.as_mut().unwrap())
                    .spells
                    .remove(&FormId(b));
            }
            "unknown" => f.0.actors.get_mut(&FormId(7)).unwrap().spells.clear(),
            _ => {
                Arc::make_mut(f.0.headless_magic.as_mut().unwrap())
                    .spells
                    .get_mut(&FormId(b))
                    .unwrap()
                    .cost = 99999;
            }
        }
        no_payment(&f, b, at_actor(b));
    }
}
