use super::*;
use crate::oblivion_magic::*;
use fnv_game::functions::Ctx;
use fnv_game::oblivion_magic::{ActiveEffectSourceKind, MagicSchool};
use fnv_script::vm::{ArgValue, Value};
const PLAYER: FormId = FormId::PLAYER_REF;

fn query(g: &mut Game<'_>, actor: FormId, m: FormId) -> bool {
    let ctx = Ctx {
        unit: "test".into(),
        opcode: 0x10d6,
        on: Some(actor),
        self_ref: None,
        action_ref: None,
        quest: None,
        inst: None,
        in_condition: false,
    };
    g.call_function(&ctx, &[ArgValue::Value(Value::Ref(m.0))])
        .num()
        == 1.
}
fn condition(g: &mut Game<'_>, actor: FormId, m: FormId) -> bool {
    let types = fnv_game::cond::ParamTypes::from_catalogue(
        &serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).unwrap(),
    );
    let c=fnv_game::cond::parse(&serde_json::json!({"type":0,"function":214,"comparison_value_raw":1f32.to_bits(),"parameter1_raw":m.0&0xffffff,"parameter2_raw":0}),&types,&|l|Some(l|(m.0&0xff000000))).unwrap();
    assert_eq!(c.opcode(), 0x10d6);
    g.conditions_pass(&[c], Some(actor), None, "predicate")
}
#[test]
fn t151f_installed_summon() {
    let Ok(root) = std::env::var("NVF_OBLIVION_DATA") else {
        return;
    };
    let plugins =
        [fnv_esm::Plugin::open(&std::path::Path::new(&root).join("Data/Oblivion.esm")).unwrap()];
    let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
    let mut sc = ScriptState::over_plugins(&plugins);
    let g = &mut sc.rt.as_mut().unwrap().game;
    g.new_game();
    let actor = FormId(0x5d52f);
    assert_eq!(g.ref_script(actor), Some(FormId(0x18d891)));
    let m = g.data.mgef_by_fourcc[b"ZWRA"];
    // Only the pre-existing training assignment and nearby pose are fixture inputs.
    // The installed reference block must decide the result of the cast itself.
    let assignment = FormId(0x18ba32);
    g.start_quest(assignment);
    assert!(g.set_stage(assignment, 10));
    let cell = g.cell_of(actor).unwrap();
    let pos = g.world.get(actor).unwrap().pos;
    let player = g.world.get(PLAYER).unwrap();
    player.cell = Some(cell);
    player.pos = pos;
    let key = fnv_game::InstKey::Ref { reference: actor };
    assert!(g.ref_event(actor, fnv_game::game::event::GAME_MODE, None, None));
    assert_eq!(g.var(key, 1).num(), 0.);
    assert!(!query(g, PLAYER, m));
    let mut rt = OblivionMagicRuntime::default();
    rt.ensure_loaded(&lo);
    let spell = rt.data.as_ref().unwrap().spells[&FormId(0xaa062)].clone();
    let ch = g.player.oblivion.as_mut().unwrap();
    ch.skills.fill(100);
    ch.magicka_bonus = 1000.;
    ch.magicka = 1000.;
    rt.actor.form_id = PLAYER;
    rt.sync_actor_from_character(ch);
    let (_, events) = cast_oblivion_spell(
        &mut rt,
        ch,
        &spell,
        fnv_combat::oblivion::AnimPerspective::FirstPerson,
        [0.; 3],
        [0., 1., 0.],
        1.,
        None,
        None,
        1.,
        1.,
    )
    .unwrap();
    assert_eq!(events.summon_spawns.len(), 1);
    assert!(rt
        .state
        .active_effects
        .iter()
        .any(|e| e.effect_sig == *b"ZWRA" && e.remaining_secs > 0.));
    publish_magic_state(&rt, g);
    assert!(query(g, PLAYER, m), "active installed summon missed");
    assert!(condition(g, PLAYER, m));
    assert!(!query(g, actor, m));
    assert!(g.ref_event(actor, fnv_game::game::event::GAME_MODE, None, None));
    assert_eq!(g.var(key, 1).num(), 1.);
    let mut replaced = reload(g);
    // Removing the occupied slot leaves an old generic timer behind.
    replaced
        .player
        .oblivion_magic
        .as_mut()
        .unwrap()
        .active_summon = None;
    assert!(!query(&mut replaced, PLAYER, m));
    let mut cold = reload(g);
    assert!(query(&mut cold, PLAYER, m));
    let mut recovered = OblivionMagicRuntime::default();
    hydrate_oblivion_magic_state(
        &mut recovered,
        &magic_snapshot_from_slice(
            &magic_snapshot_to_vec(&snapshot_oblivion_magic_state(&rt)).unwrap(),
        )
        .unwrap(),
    );
    advance_magic_timers_no_regen(&mut recovered, cold.player.oblivion.as_mut(), 45., 45.);
    publish_magic_state(&recovered, &mut cold);
    assert!(!query(&mut cold, PLAYER, m));
    assert!(!condition(&mut cold, PLAYER, m));
    assert!(!query(&mut reload(&cold), PLAYER, m));
    // Existing actor-local effects still belong to their actual target.
    cold.set_loaded([cell].into_iter().collect());
    let ids = cold.apply_magic_item(actor, spell.form_id, Some(PLAYER), false);
    assert!(!ids.is_empty());
    assert!(query(&mut cold, actor, m));
    assert!(condition(&mut cold, actor, m));
    assert!(!query(&mut cold, PLAYER, m));
    cold.advance_effects(45.);
    assert!(!query(&mut cold, actor, m));
    let data = rt.data.clone().unwrap();
    let potion = &data.potions[&FormId(0x37f7f)];
    let effect = potion.effects.iter().find(|e| e.duration > 1).unwrap();
    let record = cold.data.mgef_by_fourcc[&effect.effect_sig];
    recovered.data = Some(data.clone());
    assert!(!query(&mut cold, PLAYER, record));
    let (dose, _) = drink_oblivion_potion(&mut recovered, potion).unwrap();
    apply_potion_rows(&mut recovered, &mut cold, &data, potion, &dose.immediate_effect_ids);
    assert!(query(&mut cold, PLAYER, record));
    assert!(condition(&mut cold, PLAYER, record));
    advance_magic_timers_no_regen(&mut recovered, cold.player.oblivion.as_mut(), 3600., 3600.);
    publish_magic_state(&recovered, &mut cold);
    assert!(!query(&mut cold, PLAYER, record));
}
#[test]
fn t151f_live_generic_effect() {
    let id = FormId(0x0100_0900);
    let mut files = vec![prefix_master()];
    files.push(tes4_plugin_with_masters(
        "Spell.esm",
        &["Prefix.esm"],
        &[(
            b"MGEF",
            tes4_rec(
                b"MGEF",
                id.0,
                &[sub(b"EDID", b"ABCD\0"), sub(b"DATA", &[0; 64])].concat(),
            ),
        )],
    ));
    let mut sc = ScriptState::over_plugins(&files);
    let g = &mut sc.rt.as_mut().unwrap().game;
    g.new_game();
    assert_eq!(g.data.mgef_by_fourcc[b"ABCD"], id);
    g.player
        .oblivion_magic
        .as_mut()
        .unwrap()
        .add_or_refresh_effect_detailed(
            FormId(300),
            *b"ABCD",
            MagicSchool::Restoration,
            2.,
            5.,
            false,
            false,
            -1,
            0.,
            ActiveEffectSourceKind::Potion,
            Default::default(),
        );
    assert!(condition(g, PLAYER, id), "active potion missed by CTDA");
    assert!(query(g, PLAYER, id));
}
fn magic_plugin(
    id: FormId,
    code: &[u8; 4],
    name: &str,
    patch: bool,
    deleted: bool,
) -> fnv_esm::Plugin {
    let body = [
        sub(b"EDID", &cstr(std::str::from_utf8(code).unwrap())),
        sub(b"FULL", &cstr(name)),
        sub(b"DATA", &[0; 64]),
    ]
    .concat();
    tes4_plugin_with_masters(
        if patch { "Alter.esp" } else { "Base.esm" },
        if patch {
            &["Prefix.esm", "Base.esm"]
        } else {
            &["Prefix.esm"]
        },
        &[(
            b"MGEF",
            tes4_rec_flags(
                b"MGEF",
                if deleted {
                    fnv_esm::raw::record_flags::DELETED
                } else {
                    0
                },
                id.0,
                &body,
            ),
        )],
    )
}

#[test]
fn t151f_translation_override_absence_permanent_and_apparel() {
    for (i, (label, patch, deleted)) in [
        ("Alpha", false, false),
        ("Lumiere", false, false),
        ("Andere", true, false),
        ("Entfernt", true, true),
    ]
    .into_iter()
    .enumerate()
    {
        let id = FormId(0x0100_0410 + i as u32 * 70);
        let mut files = vec![
            prefix_master(),
            magic_plugin(id, b"ABCD", label, false, false),
        ];
        if patch {
            files.push(magic_plugin(id, b"EFGH", label, true, deleted));
        }
        let mut sc = ScriptState::over_plugins(&files);
        let g = &mut sc.rt.as_mut().unwrap().game;
        g.new_game();
        let mut rt = OblivionMagicRuntime::default();
        rt.state.add_or_refresh_effect_detailed(
            FormId(345),
            *b"abcd",
            MagicSchool::Restoration,
            0.,
            0.,
            true,
            false,
            -1,
            0.,
            ActiveEffectSourceKind::Ability,
            Default::default(),
        );
        publish_magic_state(&rt, g);
        assert_eq!(
            query(g, PLAYER, id),
            !patch,
            "winning={:?}, index={:?}, magic={:?}",
            g.data.edid_of.get(&id),
            g.data.mgef_by_fourcc,
            g.player
                .oblivion_magic
                .as_ref()
                .map(|s| s.active_effects.len())
        );
        assert_eq!(condition(g, PLAYER, id), !patch);
        assert_eq!(
            query(g, PLAYER, FormId(u32::from_le_bytes(*b"ABCD"))),
            !patch
        );
        assert!(!query(g, PLAYER, FormId(id.0 + 1)));
        assert!(!query(g, PLAYER, FormId::PLAYER_BASE));
        assert!(!query(g, PLAYER, FormId(u32::from_le_bytes(*b"FFFF"))));
        let mut worn = rt.state.active_effects.pop().unwrap();
        worn.source_kind = ActiveEffectSourceKind::Enchantment;
        if patch {
            worn.effect_sig = *b"EFGH";
        }
        rt.state.apparel_enchant_effects.push(worn);
        publish_magic_state(&rt, g);
        assert_eq!(query(g, PLAYER, id), !deleted);
        assert_eq!(query(&mut reload(g), PLAYER, id), !deleted);
        rt.state.apparel_enchant_effects.clear();
        publish_magic_state(&rt, g);
        assert!(!query(g, PLAYER, id));
    }
}

#[test]
fn t151f_equipment_absence_and_expired_timer() {
    let id = FormId(0x0100_0888);
    let mut sc = ScriptState::over_plugins(&[
        prefix_master(),
        magic_plugin(id, b"QWER", "Fixture", false, false),
    ]);
    let g = &mut sc.rt.as_mut().unwrap().game;
    g.new_game();
    let mut rt = OblivionMagicRuntime::default();
    rt.state.add_or_refresh_effect(
        FormId(710),
        *b"QWER",
        MagicSchool::Restoration,
        0.,
        0.,
        false,
        false,
        -1,
    );
    publish_magic_state(&rt, g);
    assert!(!query(g, PLAYER, id));
    rt.state.active_effects[0].remaining_secs = 2.;
    publish_magic_state(&rt, g);
    for _ in 0..3 {
        assert!(query(g, PLAYER, id));
    }
    assert_eq!(
        g.player
            .oblivion_magic
            .as_ref()
            .unwrap()
            .active_effects
            .len(),
        1
    );
    assert!(!query(g, FormId(735), id));
    advance_magic_timers_no_regen(&mut rt, g.player.oblivion.as_mut(), 3., 3.);
    publish_magic_state(&rt, g);
    assert!(!query(g, PLAYER, id));
    let mut other = ScriptState::over_plugins(&[prefix_master()]);
    let missing = &mut other.rt.as_mut().unwrap().game;
    missing.new_game();
    rt.state.add_or_refresh_effect(
        FormId(710),
        *b"QWER",
        MagicSchool::Restoration,
        1.,
        5.,
        true,
        false,
        -1,
    );
    publish_magic_state(&rt, missing);
    assert!(!query(missing, PLAYER, id));
    assert!(!query(
        missing,
        PLAYER,
        FormId(u32::from_le_bytes(*b"QWER"))
    ));
}
