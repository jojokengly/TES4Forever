use std::collections::BTreeSet;

use fnv_esm::LoadOrder;

use super::*;
use fnv_sim::FormId;
use crate::rpg::{MasteryTier, OblivionAttribute, OblivionCharacterState};

fn mk_mgef(sig: [u8; 4], school: MagicSchool, base_cost: f32, flags: u32, resist_value: i32) -> OblivionMagicEffectDef {
    OblivionMagicEffectDef {
        form_id: FormId(0x0001_0000 + u32::from(sig[0])),
        edid: String::from_utf8_lossy(&sig).into_owned(),
        sig,
        name: String::from_utf8_lossy(&sig).into_owned(),
        description: String::new(),
        model_path: String::new(),
        icon_path: String::new(),
        flags,
        base_cost,
        associated_item: FormId(0),
        school,
        resist_value,
        counter_effect_count: 0,
        counter_effects: Vec::new(),
        light_id: FormId(0),
        projectile_speed: 0.0,
        enchant_effect_id: FormId(0),
        enchant_shader_id: FormId(0),
        casting_sound_id: FormId(0),
        bolt_sound_id: FormId(0),
        hit_sound_id: FormId(0),
        area_sound_id: FormId(0),
        ce_enchant_factor: 1.0,
        ce_barter_factor: 1.0,
    }
}

fn mk_data() -> OblivionMagicData {
    let mut data = OblivionMagicData::default();
    let defs = [
        mk_mgef(*b"FIDG", MagicSchool::Destruction, 7.5, MGEF_FLAG_HOSTILE | MGEF_FLAG_DETRIMENTAL | MGEF_FLAG_SELF | MGEF_FLAG_TOUCH | MGEF_FLAG_TARGET | MGEF_FLAG_SPELLMAKING | MGEF_FLAG_ENCHANTING, AV_RESIST_FIRE),
        mk_mgef(*b"FRDG", MagicSchool::Destruction, 7.4, MGEF_FLAG_HOSTILE | MGEF_FLAG_DETRIMENTAL | MGEF_FLAG_SELF | MGEF_FLAG_TOUCH | MGEF_FLAG_TARGET | MGEF_FLAG_SPELLMAKING | MGEF_FLAG_ENCHANTING, AV_RESIST_FROST),
        mk_mgef(*b"SHDG", MagicSchool::Destruction, 7.8, MGEF_FLAG_HOSTILE | MGEF_FLAG_DETRIMENTAL | MGEF_FLAG_SELF | MGEF_FLAG_TOUCH | MGEF_FLAG_TARGET | MGEF_FLAG_SPELLMAKING | MGEF_FLAG_ENCHANTING, AV_RESIST_SHOCK),
        mk_mgef(*b"REHE", MagicSchool::Restoration, 10.0, MGEF_FLAG_SELF | MGEF_FLAG_TOUCH | MGEF_FLAG_TARGET | MGEF_FLAG_SPELLMAKING, -1),
        mk_mgef(*b"SHLD", MagicSchool::Alteration, 0.45, MGEF_FLAG_SELF | MGEF_FLAG_TOUCH | MGEF_FLAG_TARGET | MGEF_FLAG_SPELLMAKING | MGEF_FLAG_ENCHANTING, -1),
        mk_mgef(*b"DSPL", MagicSchool::Mysticism, 3.6, MGEF_FLAG_SELF | MGEF_FLAG_TOUCH | MGEF_FLAG_TARGET | MGEF_FLAG_NO_DURATION | MGEF_FLAG_SPELLMAKING | MGEF_FLAG_ENCHANTING, AV_RESIST_MAGIC),
        mk_mgef(*b"INVI", MagicSchool::Illusion, 40.0, MGEF_FLAG_SELF | MGEF_FLAG_TOUCH | MGEF_FLAG_TARGET | MGEF_FLAG_NO_MAGNITUDE | MGEF_FLAG_SPELLMAKING, -1),
        mk_mgef(*b"Z001", MagicSchool::Conjuration, 13.0, MGEF_FLAG_SELF | MGEF_FLAG_NO_MAGNITUDE, -1),
        mk_mgef(*b"DGHE", MagicSchool::Destruction, 12.0, MGEF_FLAG_HOSTILE | MGEF_FLAG_DETRIMENTAL | MGEF_FLAG_SELF, AV_RESIST_POISON),
        mk_mgef(*b"FOHE", MagicSchool::Restoration, 0.6, MGEF_FLAG_SELF | MGEF_FLAG_SPELLMAKING | MGEF_FLAG_ENCHANTING, -1),
        mk_mgef(*b"BRDN", MagicSchool::Alteration, 0.2, MGEF_FLAG_HOSTILE | MGEF_FLAG_DETRIMENTAL | MGEF_FLAG_SELF | MGEF_FLAG_SPELLMAKING, -1),
    ];
    for (i, mut d) in defs.into_iter().enumerate() {
        d.form_id = FormId(0x0002_0000 + i as u32);
        data.magic_effects_by_sig.insert(d.sig, d.form_id);
        data.magic_effects.insert(d.form_id, d);
    }
    data
}

#[test]
fn school_cost_curve_mastery_and_armor_effectiveness() {
    for school in MagicSchool::ALL {
        assert_eq!(MagicSchool::from_i32(school as i32), Some(school));
        assert!(school.cast_xp() > 0.0);
    }
    assert!((spell_cost_multiplier(0) - 1.4).abs() < 1e-5);
    assert!((spell_cost_multiplier(25) - 1.1).abs() < 1e-5);
    assert!((spell_cost_multiplier(50) - 0.8).abs() < 1e-5);
    assert!((spell_cost_multiplier(75) - 0.5).abs() < 1e-5);
    assert!((spell_cost_multiplier(100) - 0.2).abs() < 1e-5);

    assert!(can_cast_mastery(MasteryTier::Novice, 5));
    assert!(!can_cast_mastery(MasteryTier::Apprentice, 24));
    assert!(can_cast_mastery(MasteryTier::Apprentice, 25));
    assert!(!can_cast_mastery(MasteryTier::Master, 99));
    assert!(can_cast_mastery(MasteryTier::Master, 100));

    // GAP-11: Unarmored = 100%, armored = 80% at skill 0 up to 95% hard cap at skill 50..=100.
    assert!((armor_spell_effectiveness(false, false, 0, 0) - 1.0).abs() < 1e-5);
    assert!((armor_spell_effectiveness(true, false, 0, 0) - 0.80).abs() < 1e-5);
    assert!((armor_spell_effectiveness(false, true, 0, 100) - 0.95).abs() < 1e-5);
    assert!((armor_spell_effectiveness(true, true, 50, 50) - 0.95).abs() < 1e-5);
    assert!((armor_spell_effectiveness(true, false, 25, 0) - 0.875).abs() < 1e-5);

    let data = mk_data();
    let spell = SpellDef {
        form_id: FormId(1),
        edid: "TestFireball".into(),
        name: "Fireball".into(),
        spell_type: SpellType::Spell,
        cost: 20,
        mastery: MasteryTier::Apprentice,
        flags: SPEL_FLAG_NO_AUTO_CALC | SPEL_FLAG_IGNORE_LOS,
        effects: vec![EffectItemDef {
            effect_sig: *b"FIDG",
            magnitude: 15,
            area: 10,
            duration: 1,
            delivery: CastDelivery::OnTarget,
            actor_value: -1,
        }],
    };

    let mut ch = OblivionCharacterState::default();
    ch.set_attribute(OblivionAttribute::Luck, 50);
    ch.skills[OblivionSkill::Destruction.index()] = 20;
    assert!(matches!(
        cast_spell(&mut ch, &spell, &data, 0.9, true),
        Err(CastError::MasteryTooLow { required: MasteryTier::Apprentice, .. })
    ));

    ch.skills[OblivionSkill::Destruction.index()] = 50;
    ch.magicka = 50.0;
    let out = cast_spell(&mut ch, &spell, &data, 0.9, true).expect("cast should succeed");
    assert_eq!(out.school, MagicSchool::Destruction);
    assert!((out.magicka_cost - 16.0).abs() < 1e-4);
    assert!((ch.magicka - 34.0).abs() < 1e-4);
    assert!((out.xp_awarded - XP_SPELL_CAST_DESTRUCTION).abs() < 1e-5);
    assert_eq!(out.delivery_specs.len(), 1);
    assert_eq!(out.delivery_specs[0].delivery, CastDelivery::OnTarget);
    assert!((out.delivery_specs[0].projectile_speed - DEFAULT_PROJECTILE_SPEED).abs() < 1e-4);
    assert!(out.delivery_specs[0].area_radius > 200.0);
    assert!(out.delivery_specs[0].ignores_los);
}

#[test]
fn active_effects_dispel_reflect_absorb_and_resist() {
    let data = mk_data();
    let fidg = data.effect_by_sig(*b"FIDG");
    let eff = EffectItemDef {
        effect_sig: *b"FIDG",
        magnitude: 100,
        area: 0,
        duration: 5,
        delivery: CastDelivery::OnTarget,
        actor_value: -1,
    };

    let mut ms = OblivionMagicState::default();
    let mut ch = OblivionCharacterState { magicka: 10.0, ..Default::default() };

    // Reflect takes priority.
    ms.resists.spell_reflect = 50.0;
    let r1 = ms.apply_incoming_effect(Some(&mut ch), FormId(10), &eff, fidg, 25.0, false, 0.25, 0.9);
    assert!(matches!(r1, IncomingEffectOutcome::Reflected { reflected_magnitude } if (reflected_magnitude - 100.0).abs() < 1e-4));

    // Absorb restores Magicka.
    ms.resists.spell_absorb = 60.0;
    let r2 = ms.apply_incoming_effect(Some(&mut ch), FormId(10), &eff, fidg, 25.0, false, 0.9, 0.1);
    assert!(matches!(r2, IncomingEffectOutcome::Absorbed { magicka_restored } if (magicka_restored - 25.0).abs() < 1e-4));
    assert!((ch.magicka - 35.0).abs() < 1e-4);

    // Magic + Fire resist clamp multiplicatively: (1 - 0.5) * (1 - 0.6) = 0.2.
    ms.resists.magic = 50.0;
    ms.resists.fire = 60.0;
    let r3 = ms.apply_incoming_effect(Some(&mut ch), FormId(10), &eff, fidg, 25.0, true, 0.0, 0.0);
    assert!(matches!(r3, IncomingEffectOutcome::Applied { effective_magnitude, .. } if (effective_magnitude - 20.0).abs() < 1e-3));

    // 100% resist blocks hostile effect.
    ms.resists.fire = 150.0; // clamped to 100%
    let r4 = ms.apply_incoming_effect(Some(&mut ch), FormId(11), &eff, fidg, 25.0, true, 0.0, 0.0);
    assert_eq!(r4, IncomingEffectOutcome::Resisted);

    // Permanent effect survives Dispel; low-magnitude timed effect is removed.
    ms.add_or_refresh_effect(FormId(20), *b"SHLD", MagicSchool::Alteration, 10.0, 0.0, true, false, -1);
    ms.add_or_refresh_effect(FormId(21), *b"SHLD", MagicSchool::Alteration, 15.0, 10.0, false, false, -1);
    assert_eq!(ms.dispel(25.0, None), 2);
    assert_eq!(ms.active_effects.len(), 1);
    assert!(ms.active_effects[0].permanent);
}

#[test]
fn summons_replace_and_bound_gear_expires() {
    let mut ms = OblivionMagicState::default();
    assert!(ms.summon_creature(FormId(0x100), FormId(1), 30.0).is_none());
    let replaced = ms.summon_creature(FormId(0x200), FormId(2), 10.0);
    assert_eq!(replaced.map(|s| s.creature_id), Some(FormId(0x100)));

    ms.conjure_bound_item(BoundSlot::Weapon, FormId(0x300), FormId(3), 5.0);
    assert!(ms.is_bound_item_unbreakable(FormId(0x300)));

    let r1 = ms.tick_timers(6.0);
    assert!(r1.expired_summon.is_none());
    assert_eq!(r1.expired_bound_items.len(), 1);
    assert!(!ms.is_bound_item_unbreakable(FormId(0x300)));

    let r2 = ms.tick_timers(5.0);
    assert_eq!(r2.expired_summon.map(|s| s.creature_id), Some(FormId(0x200)));
}

#[test]
fn four_apparatus_alchemy_potion_vs_poison() {
    let data = mk_data();
    let mk_ingr = |id: u32, sigs: &[[u8; 4]]| IngredientDef {
        form_id: FormId(id),
        edid: format!("Ingr{id}"),
        name: format!("Ingr {id}"),
        weight: 0.1,
        value: 5,
        flags: 0,
        effects: sigs
            .iter()
            .map(|&effect_sig| EffectItemDef {
                effect_sig,
                magnitude: 1,
                area: 0,
                duration: 1,
                delivery: CastDelivery::OnSelf,
                actor_value: -1,
            })
            .collect(),
    };

    let i1 = mk_ingr(1, &[*b"REHE", *b"BRDN"]);
    let i2 = mk_ingr(2, &[*b"REHE", *b"BRDN"]);
    let p1 = mk_ingr(3, &[*b"DGHE"]);
    let p2 = mk_ingr(4, &[*b"DGHE"]);

    let mut ch = OblivionCharacterState::default();
    ch.skills[OblivionSkill::Alchemy.index()] = 50; // Journeyman -> 3 visible effects

    assert!(matches!(
        craft_alchemy(&mut ch, &[&i1, &i2], &ApparatusLoadout::default(), &data),
        Err(AlchemyError::MissingMortarAndPestle)
    ));

    let basic = ApparatusLoadout {
        mortar_and_pestle: Some(50.0),
        calcinator: None,
        retort: None,
        alembic: None,
    };
    let full = ApparatusLoadout {
        mortar_and_pestle: Some(50.0),
        calcinator: Some(100.0),
        retort: Some(100.0),
        alembic: Some(100.0),
    };
    let pot_basic = craft_alchemy(&mut ch, &[&i1, &i2], &basic, &data).expect("potion");
    let pot_full = craft_alchemy(&mut ch, &[&i1, &i2], &full, &data).expect("potion full");
    assert_eq!(pot_basic.kind, CraftedKind::Potion);
    assert_eq!(pot_full.kind, CraftedKind::Potion);
    let rehe_b = pot_basic.effects.iter().find(|e| e.effect_sig == *b"REHE").expect("REHE");
    let rehe_f = pot_full.effects.iter().find(|e| e.effect_sig == *b"REHE").expect("REHE");
    let brdn_b = pot_basic.effects.iter().find(|e| e.effect_sig == *b"BRDN").expect("BRDN");
    let brdn_f = pot_full.effects.iter().find(|e| e.effect_sig == *b"BRDN").expect("BRDN");
    assert!(rehe_f.magnitude > rehe_b.magnitude, "Calcinator + Retort boost REHE");
    assert!(brdn_f.magnitude < brdn_b.magnitude, "Alembic reduces negative BRDN in potion");

    let pois_basic = craft_alchemy(&mut ch, &[&p1, &p2], &basic, &data).expect("poison");
    let pois_alembic = craft_alchemy(
        &mut ch,
        &[&p1, &p2],
        &ApparatusLoadout { mortar_and_pestle: Some(50.0), alembic: Some(100.0), ..Default::default() },
        &data,
    )
    .expect("poison with alembic");
    assert_eq!(pois_basic.kind, CraftedKind::Poison);
    assert!((pois_basic.effects[0].magnitude - pois_alembic.effects[0].magnitude).abs() < 1e-4, "Alembic keeps poisons clean");
}

#[test]
fn soul_trap_azuras_star_varla_and_welkynd_stones() {
    let mut gems = [
        InventorySoulGem { form_id: FormId(1), capacity: SoulLevel::Grand, soul: SoulLevel::None, is_black: false, is_reusable: false },
        InventorySoulGem { form_id: FormId(2), capacity: SoulLevel::Common, soul: SoulLevel::None, is_black: false, is_reusable: false },
        InventorySoulGem { form_id: FormId(3), capacity: SoulLevel::Grand, soul: SoulLevel::None, is_black: false, is_reusable: true },
        InventorySoulGem { form_id: FormId(4), capacity: SoulLevel::Grand, soul: SoulLevel::None, is_black: true, is_reusable: false },
    ];

    assert_eq!(capture_soul(&mut gems, SoulLevel::Common, false, false), SoulTrapResult::TargetNotSoulTrapped);
    // Picks smallest fitting gem (Common index 1).
    assert_eq!(
        capture_soul(&mut gems, SoulLevel::Common, false, true),
        SoulTrapResult::Captured { gem_index: 1, soul: SoulLevel::Common, gem_form_id: FormId(2) }
    );
    // NPC requires Black Soul Gem (index 3).
    assert_eq!(
        capture_soul(&mut gems, SoulLevel::Petty, true, true),
        SoulTrapResult::Captured { gem_index: 3, soul: SoulLevel::Grand, gem_form_id: FormId(4) }
    );
    // Recharge with Azura's Star (index 2) keeps gem reusable!
    gems[2].soul = SoulLevel::Grand;
    let out = recharge_weapon_with_gem(100.0, 2000.0, &mut gems[2]).expect("recharge");
    assert!((out.new_charge - 1700.0).abs() < 1e-3);
    assert!(!out.gem_consumed);
    assert!(gems[2].is_empty());

    // Varla Stone recharges all enchanted items.
    let mut items = [(0.0, 1000.0), (500.0, 500.0), (10.0, 200.0)];
    assert_eq!(use_varla_stone(&mut items), 2);
    assert_eq!(items[0].0, 1000.0);
    assert_eq!(items[2].0, 200.0);

    // Welkynd Stone restores full Magicka.
    let mut ch = OblivionCharacterState { magicka: 5.0, ..Default::default() };
    let restored = use_welkynd_stone(&mut ch);
    assert!((ch.magicka - ch.max_magicka()).abs() < 1e-4);
    assert!(restored > 0.0);
}

#[test]
fn spellmaking_enchanting_sigil_stone_scroll_and_staff() {
    let data = mk_data();
    let mut known = BTreeSet::new();
    known.insert(*b"FIDG");
    known.insert(*b"SHLD");

    let eff = EffectItemDef {
        effect_sig: *b"FIDG",
        magnitude: 10,
        area: 0,
        duration: 1,
        delivery: CastDelivery::OnTouch,
        actor_value: -1,
    };
    assert_eq!(
        create_custom_spell(false, &known, "Spark".into(), vec![eff], &data),
        Err(SpellmakingError::AltarRequired)
    );
    let custom = create_custom_spell(true, &known, "Scorch".into(), vec![eff], &data).expect("custom spell");
    assert_eq!(custom.dominant_school, MagicSchool::Destruction);
    assert!(custom.gold_cost > 0);

    // Soul Gem enchanting requires altar.
    assert_eq!(
        enchant_item(false, EnchantTarget::Weapon, &EnchantSource::SoulGem(SoulLevel::Greater), "Blade".into(), vec![eff], &data),
        Err(EnchantingError::AltarRequired)
    );
    let ench_wep = enchant_item(true, EnchantTarget::Weapon, &EnchantSource::SoulGem(SoulLevel::Grand), "Flame Blade".into(), vec![eff], &data).expect("weapon enchant");
    assert_eq!(ench_wep.enchantment_type, EnchantmentType::Weapon);
    assert!(!ench_wep.constant_effect);
    assert!(ench_wep.uses >= 1);

    // Sigil Stone works anywhere and creates constant-effect apparel.
    let ench_sigil = enchant_item(false, EnchantTarget::Apparel, &EnchantSource::SigilStone { uses: 1, effect: eff }, "Sigil Ring".into(), vec![], &data).expect("sigil enchant");
    assert!(ench_sigil.constant_effect);
    assert_eq!(ench_sigil.enchantment_type, EnchantmentType::Apparel);

    // Scroll is zero-cost and Staff consumes charge.
    let scroll = EnchantmentDef {
        form_id: FormId(50),
        edid: "ScrollFire".into(),
        enchantment_type: EnchantmentType::Scroll,
        charge_amount: 0,
        enchant_cost: 0,
        flags: 0,
        effects: vec![eff],
    };
    assert_eq!(cast_scroll(&scroll, &data, false).expect("scroll").len(), 1);

    let staff = EnchantmentDef {
        form_id: FormId(51),
        edid: "StaffFire".into(),
        enchantment_type: EnchantmentType::Staff,
        charge_amount: 1000,
        enchant_cost: 40,
        flags: 0,
        effects: vec![eff],
    };
    let mut charge = 60.0;
    assert!(cast_staff(&staff, &mut charge, &data, false).is_ok());
    assert!((charge - 20.0).abs() < 1e-4);
    assert!(matches!(
        cast_staff(&staff, &mut charge, &data, false),
        Err(CastError::InsufficientCharge { needed: 40, have: 20 })
    ));
}

#[test]
fn all_145_mgef_sigs_dispatch_cleanly() {
    let data = mk_data();
    let mut seen = BTreeSet::new();
    let caster = EffectActorSnapshot { level: 10, health: 100.0, max_health: 100.0, ..Default::default() };
    let target = EffectActorSnapshot {
        level: 8,
        health: 100.0,
        max_health: 100.0,
        is_undead: true,
        is_creature: true,
        is_in_sunlight: true,
        ..Default::default()
    };

    for &sig in &ALL_OBLIVION_MGEF_SIGS {
        assert!(seen.insert(sig), "duplicate sig {:?}", String::from_utf8_lossy(&sig));
        let kind = MgefKind::from_sig(sig)
            .unwrap_or_else(|| panic!("unhandled MGEF sig {:?}", String::from_utf8_lossy(&sig)));
        assert_eq!(kind.sig(), sig);
        let eff = EffectItemDef {
            effect_sig: sig,
            magnitude: 20,
            area: 0,
            duration: 15,
            delivery: CastDelivery::OnTouch,
            actor_value: 0,
        };
        let out = execute_effect(&eff, &data, &caster, &target, 1.0);
        assert_eq!(out.kind, Some(kind));
        assert_eq!(out.sig, sig);
        if kind.is_summon() {
            assert!(out.summon_request.is_some(), "{sig:?} must emit summon_request");
        }
        if kind.bound_slot().is_some() {
            assert!(out.bound_request.is_some(), "{sig:?} must emit bound_request");
        }
        if kind.is_deprecated() {
            assert!(out.deprecated_noop, "{sig:?} should flag deprecated_noop");
        }
    }
    assert_eq!(seen.len(), 145);
    assert!(MgefKind::from_sig(*b"XXXX").is_none());
}

#[test]
fn max_four_active_potions_cap_and_expiry() {
    let data = mk_data();
    let mk_pot = |id: u32, dur: u32| PotionDef {
        form_id: FormId(id),
        edid: format!("Pot{id}"),
        name: format!("Potion {id}"),
        model_path: String::new(),
        icon_path: String::new(),
        weight: 0.5,
        value: 20,
        flags: 0,
        effects: vec![EffectItemDef {
            effect_sig: *b"REHE",
            magnitude: 10,
            area: 0,
            duration: dur,
            delivery: CastDelivery::OnSelf,
            actor_value: -1,
        }],
    };

    let mut ms = OblivionMagicState::default();
    let p1 = mk_pot(1, 5);
    let p2 = mk_pot(2, 15);
    let p3 = mk_pot(3, 15);
    let p4 = mk_pot(4, 15);
    let p5 = mk_pot(5, 15);

    for (i, p) in [&p1, &p2, &p3, &p4].iter().enumerate() {
        let out = ms.drink_potion(p, &data).expect("potion under cap");
        assert_eq!(out.active_potion_count, i + 1);
        assert_eq!(out.sound_path, POTION_DRINK_SOUND_VFS);
    }
    assert_eq!(
        ms.drink_potion(&p5, &data),
        Err(PotionError::PotionCapReached { active: 4, max: 4 })
    );
    assert_eq!(ms.active_potions.len(), 4);

    let tick = ms.tick_timers(6.0);
    assert_eq!(tick.expired_potions.len(), 1);
    assert_eq!(ms.active_potions.len(), 3);

    let out5 = ms.drink_potion(&p5, &data).expect("5th succeeds after expiry");
    assert_eq!(out5.active_potion_count, 4);
}

#[test]
fn poison_single_charge_and_resist_poison() {
    let data = mk_data();
    let heal = PotionDef {
        form_id: FormId(10),
        edid: "RestoreHealth".into(),
        name: "Restore Health".into(),
        model_path: String::new(),
        icon_path: String::new(),
        weight: 0.5,
        value: 20,
        flags: 0,
        effects: vec![EffectItemDef {
            effect_sig: *b"REHE",
            magnitude: 20,
            area: 0,
            duration: 5,
            delivery: CastDelivery::OnSelf,
            actor_value: -1,
        }],
    };
    let poison = PotionDef {
        form_id: FormId(11),
        edid: "PoisonDamageHealth".into(),
        name: "Weak Poison of Health Damage".into(),
        model_path: String::new(),
        icon_path: String::new(),
        weight: 0.5,
        value: 30,
        flags: 0,
        effects: vec![EffectItemDef {
            effect_sig: *b"DGHE",
            magnitude: 40,
            area: 0,
            duration: 10,
            delivery: CastDelivery::OnTouch,
            actor_value: -1,
        }],
    };

    let mut ms = OblivionMagicState::default();
    assert!(!ms.apply_weapon_poison(&heal, &data));
    assert!(ms.apply_weapon_poison(&poison, &data));

    let caster = EffectActorSnapshot::default();
    let mut target = EffectActorSnapshot::default();
    target.resists.poison = 50.0;

    let hit = ms.consume_poison_hit(&data, &caster, &target).expect("poison hit");
    assert!(!hit.resisted_all);
    assert_eq!(hit.outcomes.len(), 1);
    assert!((hit.outcomes[0].target_health_delta - -20.0).abs() < 1e-3);
    assert!(ms.consume_poison_hit(&data, &caster, &target).is_none(), "single charge consumed");
}

#[test]
fn poison_does_not_double_apply_resist_or_weakness_magic() {
    // Use real Oblivion.esm semantics: DGHE has resist_value = AV_RESIST_MAGIC (64), NOT AV_RESIST_POISON (67).
    let mut data = mk_data();
    if let Some(dghe) = data.magic_effects_by_sig.get(b"DGHE").copied().and_then(|id| data.magic_effects.get_mut(&id)) {
        dghe.resist_value = AV_RESIST_MAGIC;
    }
    let poison = PotionDef {
        form_id: FormId(12),
        edid: "PoisonMagicResist".into(),
        name: "Poison of Damage Health".into(),
        model_path: String::new(),
        icon_path: String::new(),
        weight: 0.5,
        value: 30,
        flags: 0,
        effects: vec![EffectItemDef {
            effect_sig: *b"DGHE",
            magnitude: 40,
            area: 0,
            duration: 10,
            delivery: CastDelivery::OnTouch,
            actor_value: -1,
        }],
    };
    let caster = EffectActorSnapshot::default();

    // Breton: ResistMagic = 50%, ResistPoison = 0% -> 0.5x (-20.0), NOT 0.25x (-10.0).
    let mut ms = OblivionMagicState::default();
    let mut breton = EffectActorSnapshot::default();
    breton.resists.magic = 50.0;
    assert!(ms.apply_weapon_poison(&poison, &data));
    let hit_breton = ms.consume_poison_hit(&data, &caster, &breton).expect("breton poison hit");
    assert!(!hit_breton.resisted_all);
    assert!((hit_breton.outcomes[0].target_health_delta - -20.0).abs() < 1e-3);

    // Apprentice: WeaknessMagic = 100%, ResistPoison = 0% -> 2.0x (-80.0), NOT 4.0x (-160.0).
    let mut apprentice = EffectActorSnapshot::default();
    apprentice.weaknesses.magic = 100.0;
    assert!(ms.apply_weapon_poison(&poison, &data));
    let hit_apprentice = ms.consume_poison_hit(&data, &caster, &apprentice).expect("apprentice poison hit");
    assert!(!hit_apprentice.resisted_all);
    assert!((hit_apprentice.outcomes[0].target_health_delta - -80.0).abs() < 1e-3);
}

#[test]
fn apparel_recompute_preserves_innate_water_breathing_and_night_eye() {
    let mut data = mk_data();
    data.magic_effects.insert(
        FormId(0x0002_0100),
        mk_mgef(*b"WABR", MagicSchool::Alteration, 3.0, MGEF_FLAG_SELF | MGEF_FLAG_ENCHANTING, -1),
    );
    data.magic_effects_by_sig.insert(*b"WABR", FormId(0x0002_0100));

    let ring_fire = EnchantmentDef {
        form_id: FormId(110),
        edid: "RingFireOnly".into(),
        enchantment_type: EnchantmentType::Apparel,
        charge_amount: 0,
        enchant_cost: 0,
        flags: 0,
        effects: vec![EffectItemDef {
            effect_sig: *b"RSFI",
            magnitude: 20,
            area: 0,
            duration: 0,
            delivery: CastDelivery::OnSelf,
            actor_value: -1,
        }],
    };
    let ring_wb = EnchantmentDef {
        form_id: FormId(111),
        edid: "RingWaterBreathing".into(),
        enchantment_type: EnchantmentType::Apparel,
        charge_amount: 0,
        enchant_cost: 0,
        flags: 0,
        effects: vec![EffectItemDef {
            effect_sig: *b"WABR",
            magnitude: 0,
            area: 0,
            duration: 0,
            delivery: CastDelivery::OnSelf,
            actor_value: -1,
        }],
    };

    // Innate water_breathing from loaded race Ability profile survives ring equip/unequip.
    let mut ch = OblivionCharacterState::default();
    let mut arg = OblivionMagicState::default();
    let wb_race = LoadedOriginProfile {
        water_breathing: true,
        ..Default::default()
    };
    arg.apply_origin_profiles(&mut ch, Some(FormId(0x9001)), Some(&wb_race), None, None);
    assert!(arg.water_breathing);
    arg.recompute_apparel_enchantments(&[(FormId(300), &ring_fire)], &data);
    assert!(arg.water_breathing);
    arg.recompute_apparel_enchantments(&[], &data);
    assert!(arg.water_breathing);
    // Even equipping & removing a WB ring leaves innate water_breathing intact.
    arg.recompute_apparel_enchantments(&[(FormId(301), &ring_wb)], &data);
    assert!(arg.water_breathing);
    arg.recompute_apparel_enchantments(&[], &data);
    assert!(arg.water_breathing);

    // Non-amphibious character equips WB ring (true), then unequips (false).
    let mut imperial = OblivionMagicState::default();
    assert!(!imperial.water_breathing);
    imperial.recompute_apparel_enchantments(&[(FormId(301), &ring_wb)], &data);
    assert!(imperial.water_breathing);
    imperial.recompute_apparel_enchantments(&[], &data);
    assert!(!imperial.water_breathing);

    // Active NightEye flag not owned by apparel survives apparel recompute.
    imperial.night_eye = true;
    imperial.recompute_apparel_enchantments(&[(FormId(300), &ring_fire)], &data);
    assert!(imperial.night_eye);
}

#[test]
fn apply_race_and_birthsign_is_idempotent() {
    let race_a = LoadedOriginProfile {
        magicka_bonus: 100.0,
        weakness_fire: 25.0,
        ..Default::default()
    };
    let sign_a = LoadedOriginProfile {
        magicka_bonus: 150.0,
        spell_absorb: 50.0,
        stunted_magicka: true,
        ..Default::default()
    };
    let mut ch1 = OblivionCharacterState::default();
    let mut ms1 = OblivionMagicState::default();
    ms1.apply_origin_profiles(&mut ch1, Some(FormId(0x9001)), Some(&race_a), Some(FormId(0x9002)), Some(&sign_a));
    let ch_once = ch1.clone();
    let ms_once = ms1.clone();

    ms1.apply_origin_profiles(&mut ch1, Some(FormId(0x9001)), Some(&race_a), Some(FormId(0x9002)), Some(&sign_a));
    assert_eq!(ch1, ch_once);
    assert_eq!(ms1, ms_once);

    // Also verify attribute-granting birthsign (+10 Agi/Spd/Lck) does not double-stack.
    let sign_b = LoadedOriginProfile {
        attribute_bonuses: vec![
            (OblivionAttribute::Agility, 10),
            (OblivionAttribute::Speed, 10),
            (OblivionAttribute::Luck, 10),
        ],
        ..Default::default()
    };
    let mut ch2 = OblivionCharacterState::default();
    let mut ms2 = OblivionMagicState::default();
    ms2.apply_origin_profiles(&mut ch2, Some(FormId(0x9003)), None, Some(FormId(0x9004)), Some(&sign_b));
    let ch2_once = ch2.clone();
    let ms2_once = ms2.clone();
    ms2.apply_origin_profiles(&mut ch2, Some(FormId(0x9003)), None, Some(FormId(0x9004)), Some(&sign_b));
    assert_eq!(ch2, ch2_once);
    assert_eq!(ms2, ms2_once);
}

#[test]
fn apparel_enchant_stacking_and_weapon_on_strike_charge_drain() {
    let data = mk_data();
    let ring_fire = EnchantmentDef {
        form_id: FormId(100),
        edid: "RingFire".into(),
        enchantment_type: EnchantmentType::Apparel,
        charge_amount: 0,
        enchant_cost: 0,
        flags: 0,
        effects: vec![EffectItemDef {
            effect_sig: *b"RSFI",
            magnitude: 25,
            area: 0,
            duration: 0,
            delivery: CastDelivery::OnSelf,
            actor_value: -1,
        }],
    };
    let amulet_shield = EnchantmentDef {
        form_id: FormId(101),
        edid: "AmuletShield".into(),
        enchantment_type: EnchantmentType::Apparel,
        charge_amount: 0,
        enchant_cost: 0,
        flags: 0,
        effects: vec![
            EffectItemDef {
                effect_sig: *b"RSFI",
                magnitude: 15,
                area: 0,
                duration: 0,
                delivery: CastDelivery::OnSelf,
                actor_value: -1,
            },
            EffectItemDef {
                effect_sig: *b"SHLD",
                magnitude: 10,
                area: 0,
                duration: 0,
                delivery: CastDelivery::OnSelf,
                actor_value: -1,
            },
        ],
    };

    let mut ms = OblivionMagicState::default();
    ms.recompute_apparel_enchantments(
        &[(FormId(200), &ring_fire), (FormId(201), &amulet_shield)],
        &data,
    );
    assert!((ms.resists.fire - 40.0).abs() < 1e-4);
    assert!((ms.armor_rating_bonus - 10.0).abs() < 1e-4);

    // Recompute with only the ring: must NOT double-stack!
    ms.recompute_apparel_enchantments(&[(FormId(200), &ring_fire)], &data);
    assert!((ms.resists.fire - 25.0).abs() < 1e-4);
    assert!(ms.armor_rating_bonus.abs() < 1e-4);

    let sword = EnchantmentDef {
        form_id: FormId(102),
        edid: "SwordFlame".into(),
        enchantment_type: EnchantmentType::Weapon,
        charge_amount: 100,
        enchant_cost: 60,
        flags: 0,
        effects: vec![EffectItemDef {
            effect_sig: *b"FIDG",
            magnitude: 20,
            area: 0,
            duration: 1,
            delivery: CastDelivery::OnTouch,
            actor_value: -1,
        }],
    };
    let mut charge = 100.0;
    let caster = EffectActorSnapshot::default();
    let target = EffectActorSnapshot::default();
    let s1 = ms
        .strike_with_enchanted_weapon(&sword, &mut charge, &data, &caster, &target)
        .expect("first strike");
    assert!((s1.remaining_charge - 40.0).abs() < 1e-4);
    assert!(matches!(
        ms.strike_with_enchanted_weapon(&sword, &mut charge, &data, &caster, &target),
        Err(CastError::InsufficientCharge { needed: 60, have: 40 })
    ));

    // Recharge via Varla Stone and Azura's Star.
    let mut items = [(charge, 100.0)];
    assert_eq!(use_varla_stone(&mut items), 1);
    assert!((items[0].0 - 100.0).abs() < 1e-4);
}

#[test]
fn atronach_stunted_magicka_racials_birthsigns_and_ghost_rules() {
    // Hardcoded enum profiles are retired and neutral; bonuses come from loaded records.
    assert_eq!(PlayableRace::ALL.len(), 10);
    assert_eq!(BirthsignKind::ALL.len(), 13);
    assert_eq!(PlayableRace::HighElf.profile(), RacialProfile::EMPTY);
    assert_eq!(BirthsignKind::Atronach.profile(), BirthsignProfile::EMPTY);

    // Record-decoded origin profiles: +100 race Magicka + +150 sign Magicka + 50% absorb + stunted.
    let race_prof = LoadedOriginProfile {
        magicka_bonus: 100.0,
        ..Default::default()
    };
    let sign_prof = LoadedOriginProfile {
        magicka_bonus: 150.0,
        spell_absorb: 50.0,
        stunted_magicka: true,
        ..Default::default()
    };
    let mut ch = OblivionCharacterState::default();
    let base_max = ch.max_magicka();
    let mut ms = OblivionMagicState::default();
    ms.apply_origin_profiles(&mut ch, Some(FormId(0x9001)), Some(&race_prof), Some(FormId(0x9002)), Some(&sign_prof));
    assert!(ms.stunted_magicka);
    assert!((ms.resists.spell_absorb - 50.0).abs() < 1e-4);
    assert!((ch.max_magicka() - (base_max + 250.0)).abs() < 1e-4);

    ch.magicka = 10.0;
    ch.fatigue = 10.0;
    ms.tick_regen_respecting_stunted(&mut ch, 5.0, false);
    assert!((ch.magicka - 10.0).abs() < 1e-4, "Stunted Magicka blocks passive Magicka regen");
    assert!(ch.fatigue > 10.0, "Fatigue still regenerates normally");

    // 24h Greater Power cooldown.
    let pwr = FormId(0x0003_0001);
    assert!(ms.trigger_greater_power(pwr));
    assert!(!ms.trigger_greater_power(pwr));
    ms.tick_power_cooldowns(GREATER_POWER_COOLDOWN_SECS);
    assert!(ms.can_use_greater_power(pwr));

    // Summon replacement across Creature -> NPC_ -> LeveledCreature.
    assert!(ms.summon_target(SummonTargetKind::Creature, FormId(1), FormId(10), 30.0).is_none());
    let r1 = ms.summon_target(SummonTargetKind::Npc, FormId(2), FormId(11), 30.0);
    assert_eq!(r1.map(|s| s.target_kind), Some(SummonTargetKind::Creature));
    let r2 = ms.summon_target(SummonTargetKind::LeveledCreature, FormId(3), FormId(12), 30.0);
    assert_eq!(r2.map(|s| s.target_kind), Some(SummonTargetKind::Npc));
    assert_eq!(ms.active_summon.map(|s| s.target_kind), Some(SummonTargetKind::LeveledCreature));

    // Ghost Resist Normal Weapons, over-encumbrance root, fatigue collapse.
    let mut ghost = EffectActorSnapshot { is_ghost: true, fatigue: 0.0, ..Default::default() };
    ghost.attributes[OblivionAttribute::Strength.index()] = 40.0;
    assert!(ghost.normal_weapon_damage_mult().abs() < 1e-4);
    ghost.weakness_normal_weapons = 50.0;
    assert!((ghost.normal_weapon_damage_mult() - 0.5).abs() < 1e-4);
    assert!(ghost.is_fatigue_collapsed());
    assert!(!ghost.is_over_encumbered(200.0));
    assert!(ghost.is_over_encumbered(201.0));
}

#[test]
fn decodes_real_oblivion_esm_magic_records() {
    let Ok(dir) = std::env::var("NVF_OBLIVION_DATA") else {
        eprintln!("Skipping live Oblivion.esm test (NVF_OBLIVION_DATA not set)");
        return;
    };
    let esm_path = std::path::PathBuf::from(dir).join("Oblivion.esm");
    if !esm_path.exists() {
        eprintln!("Skipping live Oblivion.esm test (not present at {})", esm_path.display());
        return;
    }

    let plugins = vec![fnv_esm::Plugin::open(esm_path).expect("open Oblivion.esm")];
    let lo = LoadOrder::new(&plugins).expect("load Oblivion.esm");
    let magic = OblivionMagicData::load_from_load_order(&lo).expect("decode magic records");

    assert_eq!(magic.magic_effects.len(), 145, "expected 145 MGEF");
    assert_eq!(magic.effect_shaders.len(), 102, "expected 102 EFSH");
    assert!(magic.sounds.len() >= 1100, "got {} SOUN", magic.sounds.len());
    assert!(magic.spells.len() >= 1000, "got {} SPEL", magic.spells.len());
    assert!(magic.enchantments.len() >= 1000, "got {} ENCH", magic.enchantments.len());
    assert!(magic.potions.len() >= 200, "got {} ALCH", magic.potions.len());
    assert!(magic.ingredients.len() >= 150, "got {} INGR", magic.ingredients.len());
    assert!(magic.apparatus.len() >= 20, "got {} APPA", magic.apparatus.len());
    assert!(magic.soul_gems.len() >= 20, "got {} SLGM", magic.soul_gems.len());
    assert!(magic.sigil_stones.len() >= 100, "got {} SGST", magic.sigil_stones.len());

    // Every single MGEF in Oblivion.esm must be handled by MgefKind!
    let mut unhandled = Vec::new();
    let mut summon_count = 0usize;
    let mut crea_count = 0usize;
    let mut npc_count = 0usize;
    let mut lvlc_count = 0usize;
    let mut bound_count = 0usize;
    let mut bound_weap = 0usize;
    let mut bound_armo = 0usize;
    for m in magic.magic_effects.values() {
        match MgefKind::from_sig(m.sig) {
            None => unhandled.push(m.edid.clone()),
            Some(k) => {
                if k.is_summon() {
                    summon_count += 1;
                    if let Some(t) = magic.summon_target(m) {
                        match t.kind {
                            SummonTargetKind::Creature => crea_count += 1,
                            SummonTargetKind::Npc => npc_count += 1,
                            SummonTargetKind::LeveledCreature => lvlc_count += 1,
                        }
                    }
                }
                if k.bound_slot().is_some() {
                    bound_count += 1;
                    if let Some(b) = magic.bound_items.get(&m.associated_item) {
                        if b.is_weapon {
                            bound_weap += 1;
                        } else {
                            bound_armo += 1;
                        }
                    }
                }
            }
        }
    }
    assert!(unhandled.is_empty(), "unhandled MGEFs: {unhandled:?}");
    assert_eq!(summon_count, 39, "expected 39 summon MGEFs");
    assert_eq!((crea_count, npc_count, lvlc_count), (33, 4, 2));
    assert_eq!(bound_count, 21, "expected 21 bound MGEFs");
    assert_eq!((bound_weap, bound_armo), (13, 8));

    // Verify Fire Damage (FIDG) decoded full 64B fields cleanly.
    let fidg = magic.effect_by_sig(*b"FIDG").expect("FIDG");
    assert!(fidg.model_path.starts_with("meshes\\"));
    assert!(fidg.icon_path.starts_with("textures\\menus\\icons\\"));
    assert!(magic.effect_shader(fidg.enchant_effect_id).is_some());
    assert!(magic.sound_path(fidg.casting_sound_id).is_some_and(|p| p.starts_with("sound\\")));

    // Verify legacy 36B DARK decoded cleanly without panicking or failing.
    let dark = magic.effect_by_sig(*b"DARK").expect("DARK");
    assert_eq!(MgefKind::from_sig(dark.sig), Some(MgefKind::DarknessDeprecated));

    // Verify leveled summon (Z004 Flesh Atronach) resolves by caster level.
    let z004 = magic.effect_by_sig(*b"Z004").expect("Z004");
    assert!(magic.resolve_summon_form_id(z004, 1).is_some());
    assert!(magic.resolve_summon_form_id(z004, 25).is_some());

    // Verify signature index resolves real spell EFIT entries.
    let resolved_effects = magic
        .spells
        .values()
        .flat_map(|s| s.effects.iter())
        .filter(|e| magic.effect_by_sig(e.effect_sig).is_some())
        .count();
    assert!(resolved_effects > 1000, "resolved only {resolved_effects} spell effects");

    // Verify at least one real Apparatus of every type decoded cleanly.
    for ty in [
        ApparatusType::MortarAndPestle,
        ApparatusType::Alembic,
        ApparatusType::Calcinator,
        ApparatusType::Retort,
    ] {
        assert!(
            magic.apparatus.values().any(|a| a.apparatus_type == ty),
            "missing apparatus type {ty:?}"
        );
    }

    // Verify real soul gems cover Petty through Grand plus Black Soul Gem.
    assert!(magic.soul_gems.values().any(|g| g.is_black));
    for lvl in [
        SoulLevel::Petty,
        SoulLevel::Lesser,
        SoulLevel::Common,
        SoulLevel::Greater,
        SoulLevel::Grand,
    ] {
        assert!(magic.soul_gems.values().any(|g| g.capacity == lvl), "missing soul cap {lvl:?}");
    }

    // Verify all 10 Playable Races & 13 Birthsigns exist in Oblivion.esm.
    for race in PlayableRace::ALL {
        assert!(lo.index.contains_key(&race.form_id().0), "missing RACE {:?}", race);
    }
    for bsgn in BirthsignKind::ALL {
        assert!(lo.index.contains_key(&bsgn.form_id().0), "missing BSGN {:?}", bsgn);
    }

    eprintln!(
        "Oblivion.esm magic verified: MGEF={} (0 unhandled), EFSH={}, SOUN={}, Summons={} (CREA={} NPC_={} LVLC={}), Bound={} (WEAP={} ARMO={}), SPEL={}, ENCH={}, ALCH={}, INGR={}, APPA={}, SLGM={}, SGST={}, resolved_spel_efit={}",
        magic.magic_effects.len(),
        magic.effect_shaders.len(),
        magic.sounds.len(),
        summon_count,
        crea_count,
        npc_count,
        lvlc_count,
        bound_count,
        bound_weap,
        bound_armo,
        magic.spells.len(),
        magic.enchantments.len(),
        magic.potions.len(),
        magic.ingredients.len(),
        magic.apparatus.len(),
        magic.soul_gems.len(),
        magic.sigil_stones.len(),
        resolved_effects,
    );
}

#[test]
fn m6_and_gap11_to_gap18_uesp_magic_parity() {
    let data = mk_data();

    // GAP-11: Mag 100 Level-25 Illusion / Turn Undead infinite-level exception breaks in armor!
    assert_eq!(mind_control_max_level(100, 1.0), u32::MAX);
    assert_eq!(mind_control_max_level(100, 0.95), 23);
    assert_eq!(mind_control_max_level(100, 0.80), 20);

    // GAP-12: Single-reflect cap & 50% Spell Absorption penalty on reflected spells.
    let mut ms = OblivionMagicState::default();
    let mut ch = OblivionCharacterState { magicka: 0.0, ..Default::default() };
    ms.resists.spell_reflect = 100.0;
    ms.resists.spell_absorb = 100.0;
    let fire = EffectItemDef {
        effect_sig: *b"FIDG",
        magnitude: 40,
        area: 0,
        duration: 1,
        delivery: CastDelivery::OnTarget,
        actor_value: -1,
    };
    let fidg = data.effect_by_sig(*b"FIDG");
    // Already reflected -> cannot reflect again; 100% absorb becomes 50% (roll 0.6 misses absorb!).
    let res_miss = ms.apply_incoming_effect_with_reflection(
        Some(&mut ch),
        FormId(99),
        &fire,
        fidg,
        30.0,
        false,
        true,
        0.01,
        0.60,
    );
    assert!(matches!(res_miss, IncomingEffectOutcome::Applied { .. }));
    // Roll 0.40 hits the 50% reflected absorb chance and restores Base Magicka Cost (30).
    let res_hit = ms.apply_incoming_effect_with_reflection(
        Some(&mut ch),
        FormId(99),
        &fire,
        fidg,
        30.0,
        false,
        true,
        0.01,
        0.40,
    );
    assert!(matches!(res_hit, IncomingEffectOutcome::Absorbed { magicka_restored } if (magicka_restored - 30.0).abs() < 1e-4));

    // GAP-12 & GAP-04: Resist Magic exempts Elemental & Paralyze poisons + no_murder_bounty == true.
    let mut p_ms = OblivionMagicState::default();
    let fire_poison = PotionDef {
        form_id: FormId(701),
        edid: "FirePoison".into(),
        name: "Fire Poison".into(),
        weight: 0.1,
        value: 20,
        flags: 0,
        model_path: String::new(),
        icon_path: String::new(),
        effects: vec![fire],
    };
    assert!(p_ms.apply_weapon_poison(&fire_poison, &data));
    let mut target = EffectActorSnapshot::default();
    target.resists.magic = 100.0; // 100% Resist Magic must NOT block Fire poison!
    let p_hit = p_ms
        .consume_poison_hit(&data, &EffectActorSnapshot::default(), &target)
        .expect("poison hit");
    assert!(p_hit.no_murder_bounty);
    assert!(!p_hit.resisted_all);
    assert!(p_hit.outcomes[0].target_health_delta < -39.0);

    // M6: Temporary FortifyHealth raises max_health_delta, DrainHealth is temporary,
    // AbsorbAttribute & AbsorbSkill grant positive caster deltas.
    let fohe = execute_effect(
        &EffectItemDef { effect_sig: *b"FOHE", magnitude: 50, area: 0, duration: 10, delivery: CastDelivery::OnSelf, actor_value: -1 },
        &data,
        &EffectActorSnapshot::default(),
        &EffectActorSnapshot::default(),
        1.0,
    );
    assert!(fohe.is_temporary_modifier);
    assert!((fohe.max_health_delta - 50.0).abs() < 1e-5);
    assert!((fohe.target_health_delta - 50.0).abs() < 1e-5);

    let abat = execute_effect(
        &EffectItemDef { effect_sig: *b"ABAT", magnitude: 15, area: 0, duration: 10, delivery: CastDelivery::OnTouch, actor_value: 0 },
        &data,
        &EffectActorSnapshot::default(),
        &EffectActorSnapshot::default(),
        1.0,
    );
    assert!(abat.is_temporary_modifier);
    assert_eq!(abat.attribute_deltas, vec![(OblivionAttribute::Strength, -15.0)]);
    assert_eq!(abat.caster_attribute_deltas, vec![(OblivionAttribute::Strength, 15.0)]);

    // GAP-15: Bound weapon vanishes on sheathe, and Dispel uses 5*mag cost cap & excludes Potions/Diseases.
    let mut d_ms = OblivionMagicState::default();
    d_ms.conjure_bound_item(BoundSlot::Weapon, FormId(0xB1), FormId(0xB0), 30.0);
    assert!(d_ms.vanish_bound_weapon_on_sheathe().is_some());
    assert!(d_ms.bound_items.is_empty());

    d_ms.add_or_refresh_effect_detailed(
        FormId(1), *b"SHLD", MagicSchool::Alteration, 20.0, 30.0, false, false, -1,
        40.0, ActiveEffectSourceKind::Spell, ActiveEffectRevert::default(),
    );
    d_ms.add_or_refresh_effect_detailed(
        FormId(2), *b"SHLD", MagicSchool::Alteration, 20.0, 30.0, false, false, -1,
        100.0, ActiveEffectSourceKind::Spell, ActiveEffectRevert::default(),
    );
    d_ms.add_or_refresh_effect_detailed(
        FormId(3), *b"DGHE", MagicSchool::Destruction, 5.0, 30.0, false, true, -1,
        10.0, ActiveEffectSourceKind::Disease, ActiveEffectRevert::default(),
    );
    // Dispel 10 -> cost cap 50 -> removes 40-cost Spell only; leaves 100-cost Spell and Disease!
    assert_eq!(d_ms.dispel(10.0, None), 1);
    assert_eq!(d_ms.active_effects.len(), 2);

    // GAP-17: Black Soul Gem fills before Azura's Star; Shade of the Revenant every 8 days; 85 strike cap.
    let mut gems = vec![
        InventorySoulGem { form_id: FormId(1), capacity: SoulLevel::Grand, soul: SoulLevel::None, is_black: false, is_reusable: true },
        InventorySoulGem { form_id: FormId(2), capacity: SoulLevel::Grand, soul: SoulLevel::None, is_black: true, is_reusable: false },
    ];
    let cap = capture_soul(&mut gems, SoulLevel::Grand, false, true);
    assert_eq!(cap, SoulTrapResult::Captured { gem_index: 1, soul: SoulLevel::Grand, gem_form_id: FormId(2) });
    assert!(is_shade_of_the_revenant_day(1));
    assert!(!is_shade_of_the_revenant_day(2));
    assert!(is_shade_of_the_revenant_day(9));
    assert!(is_shade_of_the_revenant_day(17));

    // GAP-18: Invisibility breaks on actions except Z-grab, Feather caps at carried weight.
    let mut i_ms = OblivionMagicState { invisible: true, ..Default::default() };
    assert!(!i_ms.break_invisibility_on_action(true));
    assert!(i_ms.invisible);
    assert!(i_ms.break_invisibility_on_action(false));
    assert!(!i_ms.invisible);
    assert!((apply_feather_capped(30.0, 100.0) - 30.0).abs() < 1e-5);
}

#[test]
fn w15_b17_1_gmst_potion_cap_above_four_and_preview_alchemy_zero_xp() {
    let data = mk_data();
    let mut ms = OblivionMagicState::default();
    let make_pot = |id| PotionDef {
        form_id: FormId(id),
        edid: format!("TestPot{id}"),
        name: "Test Potion".to_owned(),
        model_path: String::new(),
        icon_path: String::new(),
        weight: 0.5,
        value: 10,
        flags: 0,
        effects: vec![EffectItemDef {
            effect_sig: *b"REHE",
            magnitude: 5,
            area: 0,
            duration: 30,
            delivery: CastDelivery::OnSelf,
            actor_value: 0,
        }],
    };
    // T103 M1: cap above 4 (e.g. GMST override = 6) must allow 6 active potions and reject the 7th.
    for i in 1..=6 {
        assert!(ms.drink_potion_with_cap(&make_pot(0x900 + i), &data, 6).is_ok());
    }
    assert_eq!(ms.active_potions.len(), 6);
    assert!(matches!(
        ms.drink_potion_with_cap(&make_pot(0x907), &data, 6),
        Err(PotionError::PotionCapReached { active: 6, max: 6 })
    ));

    // Zero Alchemy XP on preview / rejected brew.
    let ch = OblivionCharacterState::default();
    let before_xp = ch.skill_xp[OblivionSkill::Alchemy.index()];
    let ing_a = IngredientDef {
        form_id: FormId(1),
        edid: "IngA".to_owned(),
        name: "IngA".to_owned(),
        weight: 0.1,
        value: 1,
        flags: 0,
        effects: vec![EffectItemDef {
            effect_sig: *b"REHE",
            magnitude: 1,
            area: 0,
            duration: 1,
            delivery: CastDelivery::OnSelf,
            actor_value: 0,
        }],
    };
    let ing_b = ing_a.clone();
    let loadout = ApparatusLoadout {
        mortar_and_pestle: Some(0.5),
        ..Default::default()
    };
    let preview = preview_craft_alchemy(&ch, &[&ing_a, &ing_b], &loadout, &data);
    assert!(preview.is_ok());
    assert_eq!(ch.skill_xp[OblivionSkill::Alchemy.index()], before_xp);
}

#[test]
fn t159a_ordered_dose_receipts() {
    let data = mk_data();
    let mk_pot = |id: u32, dur: u32| PotionDef {
        form_id: FormId(id),
        edid: format!("Pot{id}"),
        name: format!("Potion {id}"),
        model_path: String::new(),
        icon_path: String::new(),
        weight: 0.5,
        value: 20,
        flags: 0,
        effects: vec![EffectItemDef {
            effect_sig: *b"REHE",
            magnitude: 10,
            area: 0,
            duration: dur,
            delivery: CastDelivery::OnSelf,
            actor_value: -1,
        }],
    };

    let mut ms = OblivionMagicState::default();

    let mut pot = mk_pot(710, 0);
    for (av, duration) in [(3, 5), (1, 15), (1, 20)] {
        pot.effects.push(EffectItemDef {
            effect_sig: *b"DRAT",
            actor_value: av,
            duration,
            ..pot.effects[0].clone()
        });
    }
    // A restored permanent row can have the same source/signature and
    // an ID ahead of the saved counter. No dose may take its identity.
    ms.add_or_refresh_effect_detailed(
        pot.form_id,
        *b"DRAT",
        MagicSchool::Restoration,
        1.,
        0.,
        true,
        true,
        -1,
        0.,
        ActiveEffectSourceKind::Disease,
        ActiveEffectRevert::default(),
    );
    ms.next_effect_id = 0;
    let mut ids = BTreeSet::from([ms.active_effects[0].id]);
    for _ in 0..2 {
        let out = ms.drink_potion_with_cap(&pot, &data, 2).unwrap();
        assert!(ids.insert(out.active_potion_id));
        assert_eq!(out.immediate_effect_ids.len(), 4);
        for (&id, item) in out.immediate_effect_ids.iter().zip(&pot.effects) {
            assert!(ids.insert(id), "shared EFIT id {id}");
            let row = ms.active_effects.iter().find(|e| e.id == id).unwrap();
            assert_eq!(
                (row.source, row.effect_sig, row.remaining_secs),
                (pot.form_id, item.effect_sig, item.duration as f32)
            );
        }
        assert_eq!(ms.active_potions.last().unwrap().remaining_secs, 20.);
    }
    assert!(ms.drink_potion_with_cap(&pot, &data, 2).is_err());
    assert_eq!(ms.tick_timers(6.).expired_effects.len(), 4);
    assert_eq!(ms.active_potions.len(), 2);
    assert_eq!(ms.tick_timers(14.).expired_potions.len(), 2);
    assert_eq!(ms.active_effects.len(), 1);
    assert_eq!(ms.active_effects[0].source_kind, ActiveEffectSourceKind::Disease);
}

#[test]
fn actor_impact_defenses_are_ordered_capped_and_slot_specific() {
    let mut data = mk_data();
    let m = mk_mgef(*b"SEFF", MagicSchool::Illusion, 1., MGEF_FLAG_HOSTILE, -1);
    data.magic_effects_by_sig.insert(m.sig, m.form_id);
    data.magic_effects.insert(m.form_id, m);
    let spell = EffectItemDef {
        effect_sig: *b"SEFF", magnitude: 20, area: 0, duration: 1,
        delivery: CastDelivery::OnTarget, actor_value: -1,
    };
    let mut target = EffectActorSnapshot { magicka: 15., max_magicka: 18., ..Default::default() };
    let mut caster = EffectActorSnapshot { magicka: 10., max_magicka: 15., ..Default::default() };
    target.resists.spell_reflect = 50.;
    target.resists.spell_absorb = 100.;
    caster.resists.spell_absorb = 100.;
    let hit = |reflect, absorb, disabled| resolve_hostile_magic_hit(2, &spell, &data, &caster, &target, 1., 12., disabled, reflect, absorb);
    assert!(matches!(hit(0.2,0.1,false), HostileHitResolution::Reflected {caster_absorbed:true, caster_magicka_restored:5., ..}));
    assert!(matches!(hit(0.2,0.8,false), HostileHitResolution::Reflected {caster_absorbed:false, outcome, ..} if outcome.script_effect_index==Some(2)));
    assert!(matches!(hit(0.5,0.8,false), HostileHitResolution::Absorbed {magicka_restored:3., outcome} if !outcome.script_effect_pending));
    assert!(matches!(hit(0.,0.,true), HostileHitResolution::Applied {outcome} if outcome.script_effect_index==Some(2)));
    target.resists.magic=50.;
    target.resists.fire=50.;
    let fire=EffectItemDef {effect_sig:*b"FIDG", ..spell};
    let r=resolve_hostile_magic_hit(0,&fire,&data,&caster,&target,1.,12.,true,0.,0.);
    assert!(matches!(r,HostileHitResolution::Applied {outcome} if outcome.effective_magnitude==5.));
}

#[test]
fn self_attr_manual_lesser_power_price() {
    let data = mk_data();
    let ch = OblivionCharacterState::default();
    let price = |spell_type, flags, cost| {
        let spell = SpellDef {
            form_id: FormId(21),
            edid: "Arc".into(),
            name: "Arc".into(),
            spell_type,
            cost,
            mastery: MasteryTier::Novice,
            flags,
            effects: vec![EffectItemDef {
                effect_sig: *b"REHE",
                magnitude: 10,
                area: 0,
                duration: 5,
                delivery: CastDelivery::OnSelf,
                actor_value: 0,
            }],
        };
        actual_spell_casting_cost(&spell, &data, &ch)
    };
    let manual = SPEL_FLAG_NO_AUTO_CALC;
    assert!(price(SpellType::Spell, manual, 0) > 0.);
    assert!(price(SpellType::LesserPower, 0, 0) > 0.);
    assert_eq!(price(SpellType::LesserPower, manual, 35), 35.);
    assert_eq!(price(SpellType::LesserPower, manual, 0), 0.);
}

#[test]
fn self_attr_resisted_armored_drain_uses_resolved_magnitude() {
    let mut actor = EffectActorSnapshot::default();
    actor.resists.magic = 50.;
    let item = EffectItemDef {
        effect_sig: *b"DRAT", magnitude: 20, area: 0, duration: 4,
        delivery: CastDelivery::OnSelf, actor_value: 0,
    };
    let attr = OblivionAttribute::Strength;
    let effect = execute_effect(&item, &mk_data(), &actor, &actor, armor_spell_effectiveness(true, false, 0, 0));
    assert_eq!(effect.attribute_deltas, [(attr, -8.)]);
    let mut state = OblivionMagicState::default();
    let mut ch = OblivionCharacterState::default();
    ch.set_attribute(attr, 3);
    state.start_timed_attribute(
        &mut ch, FormId(17), 0, ActiveEffectSourceKind::Spell, MagicSchool::Destruction,
        2., TimedAttribute::resolve(attr, &effect).unwrap(),
    );
    assert_eq!(ch.attribute(attr), 0);
    assert_eq!(state.active_effects[0].revert.attribute_deltas, [(attr, -3.)]);
    let expired = state.tick_timers(4.);
    state.revert_batch(&expired.expired_effects, Some(&mut ch));
    assert_eq!(ch.attribute(attr), 3);
}
