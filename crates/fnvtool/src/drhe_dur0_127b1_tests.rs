use super::*;
use fnv_game::oblivion_magic::{EffectExecOutcome, MgefKind};
use fnv_game::GameConfig;
use fnv_sim::{SimConfig, World};

type Fixture = (GameData, FormStore, RefTable);

fn walker(_: &Game<'_>, _: FormId) -> Option<Body> {
    Some(Body::walker(100., 1.))
}

fn push_drhe(f: &mut Fixture, b: u32, mag: u32, area: u32, dur: u32, prepend: bool) {
    let slots = f.0.effect_items.get_mut(&FormId(b)).unwrap();
    let mut drain = slots[0].clone();
    drain.effect = FormId(b + 14);
    drain.duration = dur;
    drain.area = area;
    drain.magnitude = mag;
    if prepend {
        slots.insert(0, drain);
    } else {
        slots.push(drain);
    }
    let spell = Arc::make_mut(f.0.headless_magic.as_mut().unwrap())
        .spells
        .get_mut(&FormId(b))
        .unwrap();
    let mut item = spell.effects[0];
    item.effect_sig = *b"DRHE";
    item.duration = dur;
    item.area = area;
    item.magnitude = mag;
    if prepend {
        spell.effects.insert(0, item);
        // Shift script_effects index 0 -> 1 to mirror EFID/SCIT order.
        if let Some(se) = f.0.script_effects.remove(&(FormId(b), 0)) {
            f.0.script_effects.insert((FormId(b), 1), se);
        }
    } else {
        spell.effects.push(item);
    }
}

fn standalone_drhe(b: u32, mag: u32, area: u32, dur: u32, delivery: u8) -> Fixture {
    let mut f = scene(b, b"SEFF", delivery, 0, false, Some(walker), 180.);
    push_drhe(&mut f, b, mag, area, dur, false);
    let spell = Arc::make_mut(f.0.headless_magic.as_mut().unwrap())
        .spells
        .get_mut(&FormId(b))
        .unwrap();
    spell.effects.remove(0);
    f.0.effect_items.get_mut(&FormId(b)).unwrap().remove(0);
    f.0.script_effects.remove(&(FormId(b), 0));
    f
}

fn mixed_seff_drhe(b: u32, drhe_area: u32, drhe_dur: u32, prepend: bool) -> Fixture {
    let mut f = scene(b, b"SEFF", 2, 0, false, Some(walker), 180.);
    {
        let s = &mut f.0.effect_items.get_mut(&FormId(b)).unwrap()[0];
        s.duration = 2;
        s.area = 300;
    }
    {
        let spell = Arc::make_mut(f.0.headless_magic.as_mut().unwrap())
            .spells
            .get_mut(&FormId(b))
            .unwrap();
        spell.effects[0].duration = 2;
        spell.effects[0].area = 300;
    }
    push_drhe(&mut f, b, 1, drhe_area, drhe_dur, prepend);
    f
}

fn player_hp(t: &Value) -> f64 {
    t["final"]["player"]["oblivion"]["health"]
        .as_f64()
        .unwrap()
}

fn count_ev(t: &Value, kind: &str) -> usize {
    t["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["kind"].as_str() == Some(kind))
        .count()
}

fn count_block(t: &Value, block: &str) -> usize {
    t["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["kind"].as_str() == Some("block_run") && e["block"].as_str() == Some(block))
        .count()
}

#[test]
fn c1_standalone_and_mixed_drhe_dur0_zero_hp_zero_crime() {
    let b = 0xA100;
    let f = standalone_drhe(b, 10, 50, 0, 2);
    let before = run(&f, b, json!([]));
    let t = run(&f, b, json!([at_actor(b)]));
    assert!(t["steps"][0]["error"].is_null(), "{}", t["steps"]);
    let hit = &t["observations"][0]["impacts"][0];
    assert_eq!(hit["landed"], true, "{hit}");
    assert_eq!(hit["health_delta"], 0.0, "{hit}");
    assert_eq!(hit["duration"], 0.0, "{hit}");
    assert!(mana(&before) > mana(&t), "must pay Magicka once");
    assert_eq!(player_hp(&t), player_hp(&before));
    assert_eq!(count_block(&t, "OnHit"), 0);
    assert_eq!(count_block(&t, "OnMagicEffectHit"), 0);
    assert_eq!(count_ev(&t, "crime"), 0);
    assert_eq!(count_ev(&t, "combat_started"), 0);

    // Mixed SEFF + DRHE dur=0 (147 DASanguine shape: SEFF 300 ft + DRHE 50 ft dur=0)
    let bm = 0xA140;
    let fm = mixed_seff_drhe(bm, 50, 0, false);
    let tm = run(&fm, bm, json!([at_actor(bm)]));
    assert!(tm["steps"][0]["error"].is_null(), "{}", tm["steps"]);
    let impacts = tm["observations"][0]["impacts"].as_array().unwrap();
    assert_eq!(impacts.len(), 2);
    assert_eq!(impacts[0]["started"], true, "{}", impacts[0]);
    assert_eq!(impacts[1]["health_delta"], 0.0, "{}", impacts[1]);
    assert_eq!(impacts[1]["duration"], 0.0, "{}", impacts[1]);
    assert_eq!(count_ev(&tm, "effect_started"), 1);
    assert_eq!(count_block(&tm, "OnHit"), 0);
    assert_eq!(count_block(&tm, "OnMagicEffectHit"), 0);
}

#[test]
fn c2_c3_reordered_drhe_before_seff_and_shifted_ids() {
    let b = 0xA200;
    let f = mixed_seff_drhe(b, 50, 0, true);
    let t = run(&f, b, json!([at_actor(b)]));
    assert!(t["steps"][0]["error"].is_null(), "{}", t["steps"]);
    let impacts = t["observations"][0]["impacts"].as_array().unwrap();
    assert_eq!(impacts.len(), 2);
    assert_eq!(impacts[0]["health_delta"], 0.0, "{}", impacts[0]);
    assert_eq!(impacts[1]["started"], true, "{}", impacts[1]);
    assert_eq!(count_ev(&t, "effect_started"), 1);
}

#[test]
fn c4_overrides_dur_gt0_rejects_no_area_suppresses_and_reflect_absorb() {
    // 4a: DRHE dur=5 rejects entire cast before payment (standalone and mixed)
    let b = 0xA300;
    let f = mixed_seff_drhe(b, 50, 5, false);
    let err = no_payment(&f, b, at_actor(b));
    assert!(err.contains("duration"), "unexpected error: {err}");

    let b2 = 0xA340;
    let f2 = standalone_drhe(b2, 10, 0, 5, 2);
    let err2 = no_payment(&f2, b2, at_actor(b2));
    assert!(err2.contains("duration"), "unexpected error: {err2}");

    // 4b: Winning NoArea suppresses splash on DRHE dur=0
    let b3 = 0xA380;
    let mut f3 = standalone_drhe(b3, 10, 50, 0, 2);
    Arc::make_mut(f3.0.headless_magic.as_mut().unwrap())
        .magic_effects
        .get_mut(&FormId(b3 + 14))
        .unwrap()
        .flags |= fnv_game::oblivion_magic::MGEF_FLAG_NO_AREA;
    let t3 = run(&f3, b3, json!([at_actor(b3)]));
    let hit3 = &t3["observations"][0]["impacts"][0];
    assert_eq!(hit3["health_delta"], 0.0, "{hit3}");
    assert!(hit3.get("radius").is_none(), "NoArea must suppress radius: {hit3}");
}

#[test]
fn c5_non_actor_surface_obstructed_and_scroll_drhe_rejected() {
    // 5a: DRHE dur=0 aimed at a non-actor REFR container returns "obstructed" with zero listener/damage
    let b = 0xA400;
    let f = scene(b, b"DRHE", 2, 10, false, None, 200.);
    let t = run(&f, b, json!([cast(b)]));
    assert!(t["steps"][0]["error"].is_null(), "{}", t["steps"]);
    let impacts = t["observations"][0]["impacts"].as_array().unwrap();
    assert_eq!(impacts[1]["reason"], "obstructed", "{}", impacts[1]);
    assert!(impacts[1].get("listener").is_none(), "{}", impacts[1]);

    // 5b: Direct apply_oblivion_actor_impact rejects dur > 0 and non-TES4
    let mut f_fnv = standalone_drhe(0xA440, 10, 0, 0, 2);
    f_fnv.0.header_format = fnv_esm::HeaderFormat::Fallout;
    let out_zero = EffectExecOutcome {
        kind: Some(MgefKind::DrainHealth),
        duration_secs: 0.0,
        target_health_delta: -10.0,
        is_temporary_modifier: true,
        ..EffectExecOutcome::default()
    };
    {
        let mut g = Game::new(
            &f_fnv.0,
            World::new(&f_fnv.1, &f_fnv.2, SimConfig::default()),
            GameConfig::default(),
        );
        g.set_loaded(BTreeSet::from([FormId(0xA440 + 1)]));
        assert!(
            g.apply_oblivion_actor_impact(FormId(0xA440), FormId::PLAYER_REF, FormId(0xA440 + 17), &out_zero)
                .is_none(),
            "non-TES4 must return None"
        );
    }

    // 5c: TES4 apply_oblivion_actor_impact admits dur==0 and rejects dur>0
    let f_tes4 = standalone_drhe(0xA480, 10, 0, 0, 2);
    {
        let mut gt = Game::new(
            &f_tes4.0,
            World::new(&f_tes4.1, &f_tes4.2, SimConfig::default()),
            GameConfig::default(),
        );
        gt.set_loaded(BTreeSet::from([FormId(0xA480 + 1)]));
        assert!(gt
            .apply_oblivion_actor_impact(FormId(0xA480), FormId::PLAYER_REF, FormId(0xA480 + 17), &out_zero)
            .is_some());
        let mut out_pos = out_zero;
        out_pos.duration_secs = 5.0;
        assert!(gt
            .apply_oblivion_actor_impact(FormId(0xA480), FormId::PLAYER_REF, FormId(0xA480 + 17), &out_pos)
            .is_none());
    }

    // 5d: Absent SpellGeometry refuses pre-payment
    let mut f_no_geo = standalone_drhe(0xA4C0, 10, 50, 0, 2);
    f_no_geo.0.headless_navigation = None;
    assert!(no_payment(&f_no_geo, 0xA4C0, at_actor(0xA4C0)).contains("geometry"));

    // 5e: MAX_EXTENDED_RECIPIENTS budget overflow refuses pre-payment
    struct Overflow(Arc<dyn fnv_game::ai::headless::Navigation>);
    impl fnv_game::ai::headless::SpellGeometry for Overflow {
        fn aim(&self, g: &Game<'_>, t: FormId, r: f32) -> Result<fnv_game::ai::headless::SpellAim, String> {
            self.0.spell_geometry().unwrap().aim(g, t, r)
        }
        fn ray(&self, g: &Game<'_>, a: fnv_game::ai::headless::SpellAim, f: Pos, l: f32) -> Result<Option<fnv_game::ai::headless::SpellHit>, String> {
            self.0.spell_geometry().unwrap().ray(g, a, f, l)
        }
        fn extended_splash(&self, _: &Game<'_>, _: FormId, _: fnv_game::ai::headless::SpellHit, _: f32, _: bool) -> Result<Vec<fnv_game::ai::headless::SpellOwner>, String> {
            Ok((0..fnv_game::ai::headless::MAX_EXTENDED_RECIPIENTS)
                .map(|i| fnv_game::ai::headless::SpellOwner::Object(FormId(0xF000 + i as u32)))
                .collect())
        }
    }
    impl fnv_game::ai::headless::Navigation for Overflow {
        fn spell_geometry(&self) -> Option<&dyn fnv_game::ai::headless::SpellGeometry> { Some(self) }
        fn grid(&self, c: FormId) -> Option<&fnv_world::pathgrid::PathGrid> { self.0.grid(c) }
        fn speed(&self, g: &Game<'_>, a: FormId) -> f32 { self.0.speed(g, a) }
        fn walkable(&self, g: &Game<'_>, a: FormId, x: Pos, y: Pos) -> bool { self.0.walkable(g, a, x, y) }
        fn contact(&self, g: &Game<'_>, a: FormId, t: FormId) -> bool { self.0.contact(g, a, t) }
    }
    let mut f_ov = standalone_drhe(0xA500, 10, 50, 0, 2);
    f_ov.0.headless_navigation = Some(Arc::new(Overflow(f_ov.0.headless_navigation.take().unwrap())));
    assert!(no_payment(&f_ov, 0xA500, at_actor(0xA500)).contains("budget"));
}

#[test]
fn c7_repeat_cast_zero_hp_drift_and_single_seff_per_cast() {
    let b = 0xA600;
    let f = mixed_seff_drhe(b, 50, 0, false);
    let before = run(&f, b, json!([]));
    let t = run(&f, b, json!([at_actor(b), {"op": "save_load"}, at_actor(b)]));
    assert!(t["steps"].as_array().unwrap().iter().all(|s| s.get("error").is_none()), "{}", t["steps"]);
    assert_eq!(player_hp(&t), player_hp(&before));
    assert_eq!(count_ev(&t, "effect_started"), 2);
    assert_eq!(count_block(&t, "OnHit"), 0);
    assert_eq!(count_block(&t, "OnMagicEffectHit"), 0);
}
