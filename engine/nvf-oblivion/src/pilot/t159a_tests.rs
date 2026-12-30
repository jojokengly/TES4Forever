use super::*;
use crate::oblivion_magic::{
    advance_magic_timers_no_regen, publish_magic_state, MagicSfxKind, OblivionMagicSfxRequest,
};
use fnv_game::oblivion_rpg::OblivionAttribute as Attr;
use std::collections::BTreeSet;
const PC: FormId = FormId::PLAYER_REF;

fn advance(w: &mut World, dt: f32) {
    w.resource_scope(|w, mut rt: Mut<OblivionMagicRuntime>| {
        game(w, |g| {
            advance_magic_timers_no_regen(&mut rt, g.player.oblivion.as_mut(), dt, dt);
            publish_magic_state(&rt, g);
        })
    });
}
fn verify_conditions(w: &mut World, eligible: bool) {
    game(w, |live| {
        // Run the original conditions and activation on an independent
        // cold copy so a modal refusal cannot consume the next input.
        let mut g = reload(live);
        let shrine = FormId(0x1e70b);
        assert_eq!(g.ref_script(shrine), Some(FormId(0x1c10b)));
        for (info, expected) in [(0x1ce95, eligible), (0x1ce9a, !eligible)] {
            let condition = g.data.infos[&FormId(info)]
                .conditions
                .iter()
                .find(|c| c.function == 14)
                .unwrap()
                .clone();
            assert_eq!(
                g.conditions_pass(&[condition], Some(PC), Some(PC), "threshold"),
                expected
            );
        }
        assert!(g.quest_state(FormId(0x146a9)).stage() < 30);
        g.activate(PC, shrine, fnv_game::game::ActMode::Hand)
            .unwrap();
        let seen = runner::reference_field(&mut g, "DANamiraShrineREF", "var.messageOn").unwrap();
        assert_eq!(seen.as_f64(), Some(if eligible { 1. } else { 0. }));
    })
}
fn quiet_clock(a: &mut App, files: &[fnv_esm::Plugin]) {
    a.insert_resource(bevy::time::TimeUpdateStrategy::ManualDuration(
        std::time::Duration::ZERO,
    ));
    let mut gmsts = crate::oblivion_gmsts::OblivionGmsts::default();
    assert!(gmsts.ensure_loaded_from_load_order(&fnv_esm::LoadOrder::new(files).unwrap()));
    a.insert_resource(gmsts);
}
#[test]
fn t159a_installed_doses() {
    let Ok(root) = std::env::var("NVF_OBLIVION_DATA") else {
        return;
    };
    let files =
        [fnv_esm::Plugin::open(&std::path::Path::new(&root).join("Data/Oblivion.esm")).unwrap()];
    let id = FormId(0x37f7f);
    let mut app = app_with(&files, id);
    quiet_clock(&mut app, &files);
    game(app.world_mut(), |g| {
        g.world.add_item(PC, id, 3).unwrap();
        g.player.level = Some(5);
        let ch = g.player.oblivion.as_mut().unwrap();
        ch.level = 5;
        ch.fatigue = 20.;
        for attr in [Attr::Personality, Attr::Intelligence, Attr::Agility] {
            ch.set_attribute(attr, 40);
        }
    });
    assert_eq!(personality(app.world_mut()), 40.);
    for i in 1..=4 {
        if i % 2 == 1 {
            assert_eq!(submit(&mut app, &drink(id, None, "dose")).unwrap(), 4);
        } else {
            human(app.world_mut(), id);
            app.update();
        }
        let now = personality(app.world_mut());
        eprintln!("dose={i} personality={now}");
        assert_eq!(now, 40. - 10. * i as f64);
        assert_eq!(removals(app.world_mut(), id), i);
        game(app.world_mut(), |g| {
            let ch = g.player.oblivion.as_ref().unwrap();
            for attr in [Attr::Intelligence, Attr::Agility] {
                assert_eq!(ch.attribute(attr), 40 - 5 * i as u8);
            }
            assert_eq!(ch.fatigue, 20. + 10. * i as f32);
        });
        if i <= 2 {
            verify_conditions(app.world_mut(), i == 2);
        }
        advance(app.world_mut(), 10.);
    }
    let before = app.world().resource::<OblivionMagicRuntime>().state.clone();
    let rows: Vec<_> = before
        .active_effects
        .iter()
        .filter(|e| e.source == id)
        .collect();
    assert_eq!(rows.len(), 12);
    assert_eq!(rows.iter().map(|e| e.id).collect::<BTreeSet<_>>().len(), 12);
    assert!(rows
        .iter()
        .all(|e| e.effect_sig == *b"DRAT" && e.revert.attribute_deltas.len() == 1));
    assert_eq!(before.active_potions.len(), 4);
    app.world_mut()
        .resource_mut::<Messages<OblivionMagicSfxRequest>>()
        .clear();
    assert!(submit(&mut app, &drink(id, None, "excess")).is_err());
    assert!(!app
        .world_mut()
        .resource_mut::<Messages<OblivionMagicSfxRequest>>()
        .drain()
        .any(|e| matches!(e.kind, MagicSfxKind::PotionDrink)));
    assert_eq!(stock(app.world_mut(), id), 1);
    assert_eq!(removals(app.world_mut(), id), 4);
    assert_eq!(
        app.world()
            .resource::<OblivionMagicRuntime>()
            .state
            .active_effects,
        before.active_effects
    );
    assert_eq!(
        app.world()
            .resource::<OblivionMagicRuntime>()
            .state
            .active_potions,
        before.active_potions
    );
    cold(app.world_mut());
    for i in 1..=4 {
        advance(app.world_mut(), if i == 1 { 80. } else { 10. });
        assert_eq!(personality(app.world_mut()), i as f64 * 10.);
        assert_eq!(
            app.world()
                .resource::<OblivionMagicRuntime>()
                .active_potion_count(),
            4 - i
        );
    }
    cold(app.world_mut());
    expire(app.world_mut());
    assert_eq!(personality(app.world_mut()), 40.);
    assert_eq!(stock(app.world_mut(), id), 1);
    assert_eq!(submit(&mut app, &drink(id, None, "again")).unwrap(), 4);
    assert!(app
        .world()
        .resource::<OblivionMagicRuntime>()
        .state
        .active_effects
        .iter()
        .filter(|e| e.source == id)
        .all(|e| e.id > before.next_effect_id));
}

fn formula(id: u32, label: &str, reverse: bool, cap: i32) -> Vec<fnv_esm::Plugin> {
    // Keep a food flag so these synthetic attribute-only records can be drunk.
    let mut effects = vec![(6u32, 7u32, 5u32), (6, 8, 12), (3, 2, 20)];
    if reverse {
        effects.reverse();
    }
    let mut enit = [0; 8];
    enit[4] = 2;
    let mut body = [
        sub(b"EDID", &cstr(label)),
        sub(b"FULL", &cstr(label)),
        sub(b"DATA", &1f32.to_le_bytes()),
        sub(b"ENIT", &enit),
    ]
    .concat();
    for (attr, mag, seconds) in effects {
        body.extend(sub(b"EFID", b"DRAT"));
        body.extend(sub(
            b"EFIT",
            &[
                b"DRAT".to_vec(),
                mag.to_le_bytes().to_vec(),
                vec![0; 4],
                seconds.to_le_bytes().to_vec(),
                vec![0; 4],
                attr.to_le_bytes().to_vec(),
            ]
            .concat(),
        ));
    }
    let setting = |n: i32| {
        tes4_rec_flags(
            b"GMST",
            0,
            id + 1,
            &[
                sub(b"EDID", &cstr("iMagicMaxPotionsNovice")),
                sub(b"DATA", &n.to_le_bytes()),
            ]
            .concat(),
        )
    };
    vec![
        prefix_master(),
        tes4_plugin_with_masters(
            "Mix.esm",
            &["Prefix.esm"],
            &[
                (b"ALCH", bottle(id, "Before", Some(b"REHE"), 2, false)),
                (b"GMST", setting(1)),
            ],
        ),
        tes4_plugin_with_masters(
            "Change.esp",
            &["Prefix.esm", "Mix.esm"],
            &[
                (b"ALCH", tes4_rec_flags(b"ALCH", 0, id, &body)),
                (b"GMST", setting(cap)),
            ],
        ),
    ]
}
#[test]
fn t159a_translated_winner_clamp_and_cap() {
    for (raw, label, rev, cap) in [
        (0x01005500, "Boisson", false, 2),
        (0x01009800, "Trank", true, 6),
    ] {
        let files = formula(raw, label, rev, cap);
        let id = FormId(raw);
        let mut a = app_with(&files, id);
        quiet_clock(&mut a, &files);
        game(a.world_mut(), |g| {
            g.world.add_item(PC, id, cap).unwrap();
            let c = g.player.oblivion.as_mut().unwrap();
            c.set_attribute(Attr::Personality, 10);
            c.set_attribute(Attr::Agility, 40);
            c.skills[fnv_game::oblivion_rpg::OblivionSkill::Alchemy.index()] = 10;
        });
        a.update();
        assert_eq!(
            a.world()
                .resource::<OblivionMagicRuntime>()
                .max_active_potions,
            cap as usize
        );
        let request = drink(id, None, label);
        assert_eq!(submit(&mut a, &request).unwrap(), 3);
        assert_eq!(personality(a.world_mut()), 0.);
        let state = &a.world().resource::<OblivionMagicRuntime>().state;
        let mut rows: Vec<_> = state
            .active_effects
            .iter()
            .filter(|e| e.source == id)
            .collect();
        assert_eq!(rows.len(), 3);
        if rev {
            rows.reverse();
        }
        assert_eq!(
            rows[0].revert.attribute_deltas,
            [(Attr::Personality, if rev { -2. } else { -7. })]
        );
        assert_eq!(
            rows[1].revert.attribute_deltas,
            [(Attr::Personality, if rev { -8. } else { -3. })]
        );
        assert_eq!(rows[2].revert.attribute_deltas, [(Attr::Agility, -2.)]);
        assert_eq!(state.active_potions[0].remaining_secs, 20.);
        advance(a.world_mut(), 5.);
        assert_eq!(personality(a.world_mut()), if rev { 2. } else { 7. });
        advance(a.world_mut(), 7.);
        assert_eq!(personality(a.world_mut()), 10.);
        assert_eq!(
            a.world()
                .resource::<OblivionMagicRuntime>()
                .active_potion_count(),
            1
        );
        advance(a.world_mut(), 8.);
        for _ in 0..cap {
            assert_eq!(submit(&mut a, &request).unwrap(), 3);
        }
        assert!(submit(&mut a, &request).is_err());
        assert_eq!(stock(a.world_mut(), id), 1);
        expire(a.world_mut());
        assert_eq!(personality(a.world_mut()), 10.);
        assert_eq!(
            game(a.world_mut(), |g| g
                .player
                .oblivion
                .as_ref()
                .unwrap()
                .attribute(Attr::Agility)),
            40
        );
    }
}

#[test]
fn t159a_spell_refresh_and_crafted_duplicate() {
    use crate::oblivion_magic::{apply_potion_rows, cast_oblivion_spell, drink_oblivion_potion};
    use fnv_game::oblivion_magic::{
        CastDelivery, CraftedAlchemyEffect, CraftedAlchemyItem, CraftedKind, EffectItemDef,
        SpellDef, SpellType,
    };
    let id = FormId(0x01008200);
    let mut a = app_with(&formula(id.0, "Tonic", false, 6), id);
    let w = a.world_mut();
    let mut rt = w.remove_resource::<OblivionMagicRuntime>().unwrap();
    let potion = rt
        .register_custom_potion(
            &mut w.resource_mut::<SimState>(),
            &CraftedAlchemyItem {
                kind: CraftedKind::Potion,
                weight: 1.,
                value: 7,
                stolen: false,
                xp_awarded: 0.,
                skill_levels_gained: 0,
                effects: vec![CraftedAlchemyEffect {
                    effect_sig: *b"FOAT",
                    magnitude: 3.,
                    duration: 16.,
                    is_harmful: false,
                }],
            },
        )
        .unwrap();
    let data = rt.data.clone().unwrap();
    game(w, |g| {
        let strength = g
            .player
            .oblivion
            .as_ref()
            .unwrap()
            .attribute(Attr::Strength);
        for _ in 0..2 {
            let (out, _) = drink_oblivion_potion(&mut rt, &potion).unwrap();
            apply_potion_rows(&mut rt, g, &data, &potion, &out.immediate_effect_ids);
        }
        let ch = g.player.oblivion.as_mut().unwrap();
        assert_eq!(ch.attribute(Attr::Strength), strength + 6);
        ch.magicka = 200.;
        for source in [381, 381, 382] {
            let spell = SpellDef {
                form_id: FormId(source),
                edid: String::new(),
                name: String::new(),
                spell_type: SpellType::Spell,
                flags: 0,
                cost: 5,
                mastery: fnv_game::oblivion_rpg::MasteryTier::Novice,
                effects: vec![EffectItemDef {
                    effect_sig: *b"FOAT",
                    actor_value: 0,
                    magnitude: 4,
                    area: 0,
                    duration: 18,
                    delivery: CastDelivery::OnSelf,
                }],
            };
            cast_oblivion_spell(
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
        }
        assert_eq!(ch.attribute(Attr::Strength), strength + 14);
        let removed = rt.state.dispel_returning(100., None);
        assert_eq!(removed.len(), 2);
        for row in removed {
            rt.state.revert_expired_effect(&row, Some(ch));
        }
        assert_eq!(ch.attribute(Attr::Strength), strength + 6);
        advance_magic_timers_no_regen(&mut rt, Some(ch), 20., 20.);
        assert_eq!(ch.attribute(Attr::Strength), strength);
    });
}

#[test]
fn t159a_actual_pool_delta_and_overlapping_flags() {
    use crate::oblivion_magic::{apply_potion_rows, drink_oblivion_potion};
    use fnv_game::oblivion_magic::{CastDelivery, EffectItemDef};
    let id = FormId(0x01002100);
    let mut a = app_with(&formula(id.0, "Cordiale", false, 6), id);
    let w = a.world_mut();
    let mut rt = w.remove_resource::<OblivionMagicRuntime>().unwrap();
    let data = rt.data.clone().unwrap();
    let mut pot = data.potions[&id].clone();
    pot.effects = [(*b"DRFA", 3), (*b"DRFA", 6), (*b"WABR", 3), (*b"WABR", 6)]
        .into_iter()
        .map(|(effect_sig, duration)| EffectItemDef {
            effect_sig,
            duration,
            delivery: CastDelivery::OnSelf,
            actor_value: -1,
            area: 0,
            magnitude: 8,
        })
        .collect();
    game(w, |g| {
        g.player.oblivion.as_mut().unwrap().fatigue = 10.;
        let (out, _) = drink_oblivion_potion(&mut rt, &pot).unwrap();
        let mut invalid = out.immediate_effect_ids.clone();
        invalid.swap(0, 1);
        apply_potion_rows(&mut rt, g, &data, &pot, &invalid);
        assert_eq!(g.player.oblivion.as_ref().unwrap().fatigue, 10.);
        apply_potion_rows(&mut rt, g, &data, &pot, &out.immediate_effect_ids);
        let ch = g.player.oblivion.as_mut().unwrap();
        assert_eq!(ch.fatigue, 0.);
        assert!(rt.state.water_breathing);
        advance_magic_timers_no_regen(&mut rt, Some(ch), 3., 3.);
        assert_eq!(ch.fatigue, 8.);
        assert!(rt.state.water_breathing);
        advance_magic_timers_no_regen(&mut rt, Some(ch), 3., 3.);
        assert_eq!(ch.fatigue, 10.);
        assert!(!rt.state.water_breathing);
    });
}

#[test]
fn t159a_fallout_rejects_tes4_dose() {
    let mut sc = ScriptState::over_plugins(&[]);
    let g = &mut sc.rt.as_mut().unwrap().game;
    assert!(!g.is_oblivion());
    let id = FormId(0x01005500);
    let files = formula(id.0, "Potion", false, 2);
    let lo = fnv_esm::LoadOrder::new(&files).unwrap();
    let mut rt = OblivionMagicRuntime::default();
    rt.ensure_loaded(&lo);
    let data = rt.data.as_ref().unwrap();
    let pot = &data.potions[&id];
    let prior = g.player.oblivion_magic.clone();
    assert!(fnv_game::oblivion_magic::oblivion_drink_potion(g, pot, data).is_err());
    assert_eq!(g.player.oblivion_magic, prior);
}
