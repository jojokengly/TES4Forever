//! T247 — 2006 Behavioral & Visual Parity R2 permanent regression suite
//! (`B48`, `B49`, `B50`, `B51`, `B42`, `B43`, `B44`, `B45`, `B46`/`B34`, `B47`, `B26`, `B27`).

use bevy::prelude::*;
use fnv_combat::melee::PowerDir;
use fnv_combat::oblivion::{
    fall_damage_oblivion_height, is_over_encumbered, melee_fatigue_cost_weighted, AnimPerspective,
    OblivionWeaponKind, OblivionWeaponMaterial, SkillTier,
};
use fnv_game::oblivion_gmst::OblivionGmstTable;
use fnv_game::oblivion_living_world::{
    acrobatics_jump_fatigue_cost, compute_oblivion_walk_run_speeds, OblivionMovementInputs,
};
use fnv_game::oblivion_magic::{
    actual_spell_casting_cost, create_custom_spell_for_caster, enchant_item, CastDelivery,
    EffectItemDef, EnchantSource, EnchantTarget, MagicSchool, OblivionMagicData,
    OblivionMagicEffectDef, SoulLevel, SpellDef, SpellType, MGEF_FLAG_ENCHANTING,
    MGEF_FLAG_SPELLMAKING, SPEL_FLAG_NO_AUTO_CALC,
};
use fnv_game::oblivion_rpg::{
    OblivionAttribute, OblivionAv, OblivionCharacterState, OblivionSkill, OBL_AV_OFFSET,
};
use fnv_oblivion::economy_social::calculate_bribe_for_ceiling;
use fnv_script::vm::{ArgValue, Value};
use fnv_sim::FormId;
use std::collections::BTreeSet;

use crate::combat_render::{oblivion_1p_shield_rest_transform, oblivion_1p_shield_transform};
use crate::oblivion_combat::{EquippedOblivionWeapon, OblivionCombatState};
use crate::oblivion_gmsts::OblivionGmsts;
use crate::oblivion_menu::live_submenus::{
    preview_enchanting_costs, preview_spellmaking_costs, sync_submenu_play_state,
    uesp_bribe_cost_with_gmst, ActiveOblivionSubmenu, EnchantingLive, GuardArrestLive,
    OblivionSubmenuOverlay, SpellmakingLive,
};
use crate::oblivion_menu::submenus::{LoadingScreenView, QuestUpdatedPopupView};

fn sample_magic_data() -> OblivionMagicData {
    let mut d = OblivionMagicData::default();
    let specs = [
        (*b"FIDG", "Fire Damage", MagicSchool::Destruction, 7.5, MGEF_FLAG_SPELLMAKING | MGEF_FLAG_ENCHANTING | 0x0001),
        (*b"SHDG", "Shock Damage", MagicSchool::Destruction, 7.8, MGEF_FLAG_SPELLMAKING | MGEF_FLAG_ENCHANTING | 0x0001),
        (*b"REHE", "Restore Health", MagicSchool::Restoration, 10.0, MGEF_FLAG_SPELLMAKING | MGEF_FLAG_ENCHANTING),
        (*b"SHLD", "Shield", MagicSchool::Alteration, 0.45, MGEF_FLAG_SPELLMAKING | MGEF_FLAG_ENCHANTING),
        (*b"LGHT", "Light", MagicSchool::Illusion, 0.051, MGEF_FLAG_SPELLMAKING | MGEF_FLAG_ENCHANTING),
    ];
    for (i, (sig, name, school, base_cost, flags)) in specs.into_iter().enumerate() {
        let form_id = FormId(0x0002_0000 + i as u32);
        d.magic_effects_by_sig.insert(sig, form_id);
        d.magic_effects.insert(
            form_id,
            OblivionMagicEffectDef {
                form_id,
                edid: String::from_utf8_lossy(&sig).into_owned(),
                sig,
                name: name.to_string(),
                description: String::new(),
                model_path: String::new(),
                icon_path: String::new(),
                flags,
                base_cost,
                associated_item: FormId(0),
                school,
                resist_value: -1,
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
            },
        );
    }
    d
}

// ---------------------------------------------------------------------------
// 1. B48 — Unified Split Actor State (`OblivionCharacterState` AVs + Rest)
// ---------------------------------------------------------------------------

#[test]
fn t247_b48_unified_actor_state_avs_carry_and_rest_recovery() {
    for name in [
        "Health",
        "Magicka",
        "Fatigue",
        "Strength",
        "Intelligence",
        "Willpower",
        "Agility",
        "Speed",
        "Endurance",
        "Personality",
        "Luck",
        "CarryWeight",
        "Blade",
        "Acrobatics",
        "Destruction",
        "Sneak",
    ] {
        let av = OblivionAv::from_name(name).unwrap_or_else(|| panic!("missing OblivionAv for {name}"));
        let code = av.to_game_av_code();
        assert_eq!(OblivionAv::from_game_av_code(code), Some(av));
    }
    // TES4-only actor values use the dedicated `>= OBL_AV_OFFSET` namespace so FNV codes never collide.
    for tes4_only in ["Magicka", "Willpower", "Speed", "Personality", "Blade", "Acrobatics", "Destruction"] {
        let av = OblivionAv::from_name(tes4_only).unwrap();
        assert!(av.to_game_av_code() >= OBL_AV_OFFSET, "{tes4_only} should map >= OBL_AV_OFFSET");
    }

    let mut ch = OblivionCharacterState::default();
    ch.attributes[OblivionAttribute::Strength.index()] = 40;
    ch.attributes[OblivionAttribute::Endurance.index()] = 40;
    ch.attributes[OblivionAttribute::Intelligence.index()] = 50;
    ch.attributes[OblivionAttribute::Willpower.index()] = 40;
    ch.attributes[OblivionAttribute::Agility.index()] = 30;
    ch.max_health = 80.0;
    assert_eq!(ch.carry_capacity(), 200.0);

    // SetAV Strength 50 immediately updates CarryWeight to 250!
    ch.set_av_base(OblivionAv::Attribute(OblivionAttribute::Strength), 50.0);
    assert_eq!(ch.read_av(OblivionAv::Attribute(OblivionAttribute::Strength)), 50.0);
    assert_eq!(ch.carry_capacity(), 250.0);
    assert_eq!(ch.read_av(OblivionAv::CarryWeight), 250.0);

    // ModAV / SetAV on TES4-only skills and attributes.
    ch.set_av_base(OblivionAv::Skill(OblivionSkill::Acrobatics), 50.0);
    assert_eq!(ch.read_av(OblivionAv::Skill(OblivionSkill::Acrobatics)), 50.0);
    let sneak_before = ch.read_av(OblivionAv::Skill(OblivionSkill::Sneak));
    ch.mod_av(OblivionAv::Skill(OblivionSkill::Sneak), 25.0);
    assert_eq!(ch.read_av(OblivionAv::Skill(OblivionSkill::Sneak)), sneak_before + 25.0);

    // DamageAV + Wait/Sleep full rest recovery restores Health, Magicka, and Fatigue to max.
    ch.health = 80.0;
    ch.magicka = 100.0;
    ch.fatigue = 150.0;
    ch.damage_av(OblivionAv::Health, 75.97);
    assert!((ch.health - 4.03).abs() < 1e-3);
    ch.damage_av(OblivionAv::Magicka, 60.0);
    ch.damage_av(OblivionAv::Fatigue, 90.0);

    ch.full_rest_recovery();
    assert_eq!(ch.health, ch.max_health);
    assert_eq!(ch.magicka, ch.max_magicka());
    assert_eq!(ch.fatigue, ch.max_fatigue());
}

// ---------------------------------------------------------------------------
// 2. B49 — Over-Encumbrance Movement Lock & Weight-Ratio Speed Scaling
// ---------------------------------------------------------------------------

#[test]
fn t247_b49_over_encumbrance_locks_movement_and_scales_loaded_speed() {
    let g = OblivionGmstTable::canonical_defaults();
    // At Strength 50, max carry = 250.0.
    assert!(!is_over_encumbered(244.0, 50.0));
    assert!(!is_over_encumbered(250.0, 50.0));
    assert!(is_over_encumbered(251.0, 50.0));

    // Below max carry (244/250): player can still walk/run with scaled speed.
    let ok_in = OblivionMovementInputs {
        speed: 30.0,
        athletics: 5.0,
        worn_heavy_weight: 20.0,
        carry_weight: 244.0,
        strength: 50.0,
        weapon_drawn: false,
        sneaking: false,
        swimming: false,
        running: true,
        race_height: 1.0,
        ..Default::default()
    };
    let (walk_ok, run_ok) = compute_oblivion_walk_run_speeds(&ok_in, &g);
    assert!(
        walk_ok > 50.0 && run_ok > walk_ok,
        "expected playable speeds at 244/250: {walk_ok}/{run_ok}"
    );

    // Over-encumbered (251/250): movement locks to 0.0 / 0.0!
    let over_in = OblivionMovementInputs {
        carry_weight: 251.0,
        ..ok_in
    };
    let (walk_over, run_over) = compute_oblivion_walk_run_speeds(&over_in, &g);
    assert_eq!((walk_over, run_over), (0.0, 0.0), "over-encumbered speeds must lock to 0/0");

    let mut combat = OblivionCombatState {
        strength: 50,
        carry_weight: 251.0,
        ..Default::default()
    };
    combat.over_encumbered = is_over_encumbered(combat.carry_weight, f32::from(combat.strength));
    assert!(combat.movement_blocked());
}

// ---------------------------------------------------------------------------
// 3. B50 — Oblivion Fall Damage Curve (2006 Parity)
// ---------------------------------------------------------------------------

#[test]
fn t247_b50_oblivion_fall_damage_matches_2006_curve() {
    // 2006 Wave 10 goldens:
    //   295u (Acro 5) -> 0 HP
    //   494.94u (Acro 5) -> ~21.29 HP
    //   800.09u (Acro 5) -> ~58.88 HP (NOT lethal 157 HP!)
    //   508.51u (Acro 50) -> ~23.1 HP
    //   807.05u (Acro 50) -> ~59.4 HP
    assert_eq!(fall_damage_oblivion_height(295.0, 5, false), 0.0);
    let d500 = fall_damage_oblivion_height(494.94, 5, false);
    assert!(
        (d500 - 21.29).abs() < 2.0,
        "495u fall damage expected ~21.3 HP, got {d500:.2}"
    );
    let d800 = fall_damage_oblivion_height(800.09, 5, false);
    assert!(
        (d800 - 58.88).abs() < 3.0,
        "800u fall damage expected ~58.9 HP, got {d800:.2}"
    );
    let d508_a50 = fall_damage_oblivion_height(508.51, 50, false);
    assert!(
        (d508_a50 - 23.1).abs() < 2.5,
        "508u Acro-50 fall damage expected ~23.1 HP, got {d508_a50:.2}"
    );
    let d807_a50 = fall_damage_oblivion_height(807.05, 50, false);
    assert!(
        (d807_a50 - 59.4).abs() < 3.5,
        "807u Acro-50 fall damage expected ~59.4 HP, got {d807_a50:.2}"
    );
    assert!(d800 < 80.0, "800u fall must not kill an 80 HP player");
}

// ---------------------------------------------------------------------------
// 4. B51 — Bribe Parity (12g / +9 -> 12g / +7) & Underwater Breath (~16s)
// ---------------------------------------------------------------------------

#[test]
fn t247_b51_jensine_bribe_and_underwater_breath_parity() {
    let gmsts = OblivionGmsts::default().persuasion_bribe();
    // Jensine (L1, Disp 35, max 70), player Speechcraft 5: 12g for +9 -> 44, then 12g for +7 -> 51.
    let first = calculate_bribe_for_ceiling(35, 70, 1, 5, gmsts);
    assert!(first.allowed);
    assert_eq!(first.gold_cost, 12);
    assert_eq!(first.disposition_gain, 9);
    assert_eq!(35 + first.disposition_gain, 44);
    assert_eq!(uesp_bribe_cost_with_gmst(1, 5, gmsts), 12);

    let second = calculate_bribe_for_ceiling(44, 70, 1, 5, gmsts);
    assert!(second.allowed);
    assert_eq!(second.gold_cost, 12);
    assert_eq!(second.disposition_gain, 7);
    assert_eq!(44 + second.disposition_gain, 51);

    // Underwater breath at Endurance 40: 4.0 + 40 * 0.30 = 16.0s; drowning = 0.20 * 80 = 16.0 HP/s.
    let g_tbl = OblivionGmstTable::canonical_defaults();
    let base = g_tbl.float_or("fActorSwimBreathBase", 4.0);
    let mult = g_tbl.float_or("fActorSwimBreathMult", 0.30);
    let dmg = g_tbl.float_or("fActorSwimBreathDamage", 0.20);
    assert!(((base + 40.0 * mult) - 16.0).abs() < 1e-4);
    assert!((dmg * 80.0 - 16.0).abs() < 1e-4);
}

// ---------------------------------------------------------------------------
// 5. B42 — Jump, Normal Swing & Power-Attack Fatigue Drain
// ---------------------------------------------------------------------------

#[test]
fn t247_b42_jump_normal_and_power_attack_fatigue_drain() {
    // Jump fatigue: 30.0 base, halved to 15.0 at Acrobatics Expert (75+).
    assert_eq!(acrobatics_jump_fatigue_cost(5), 30.0);
    assert_eq!(acrobatics_jump_fatigue_cost(74), 30.0);
    assert_eq!(acrobatics_jump_fatigue_cost(75), 15.0);

    // Iron Longsword (weight 32): normal = 7.0 + 0.1 * 32 = 10.2, power = 51.0.
    assert!(
        (melee_fatigue_cost_weighted(OblivionWeaponKind::Blade1H, 32.0, None, SkillTier::Novice) - 10.2).abs()
            < 1e-4
    );
    assert!(
        (melee_fatigue_cost_weighted(
            OblivionWeaponKind::Blade1H,
            32.0,
            Some(PowerDir::Forward),
            SkillTier::Novice,
        ) - 51.0)
            .abs()
            < 1e-4
    );

    let mut combat = OblivionCombatState {
        fatigue: 150.0,
        max_fatigue: 150.0,
        ..Default::default()
    };
    combat.skills.blade = 5;
    combat.equip_weapon(EquippedOblivionWeapon {
        form_id: FormId(0x0001_2EB7),
        kind: OblivionWeaponKind::Blade1H,
        material: OblivionWeaponMaterial::Normal,
        base_damage: 9.0,
        weapon_weight: 32.0,
        condition: 1.0,
        max_health: 120,
        enchanted: false,
        unbreakable: false,
        poison: None,
    });
    let normal = combat.start_player_melee(AnimPerspective::FirstPerson, false, None);
    assert!((normal.fatigue_cost - 10.2).abs() < 1e-3);
    assert!((combat.fatigue - 139.8).abs() < 1e-3);

    let power = combat.start_player_melee(
        AnimPerspective::FirstPerson,
        false,
        Some(PowerDir::Forward),
    );
    assert!((power.fatigue_cost - 51.0).abs() < 1e-3);
    assert!((combat.fatigue - 88.8).abs() < 1e-3);
}

// ---------------------------------------------------------------------------
// 6. B43 — Altar Cursor Capture (`PlayState::Menu`) & Exact 2006 Pricing
// ---------------------------------------------------------------------------

#[test]
fn t247_b43_altar_cursor_capture_and_preview_matches_paid() {
    let magic = sample_magic_data();

    // Cursor capture: modal submenus transition Playing -> Menu and restore Playing on close.
    assert!(ActiveOblivionSubmenu::Spellmaking(SpellmakingLive {
        spell_name: "Custom".into(),
        added: Vec::new(),
        added_sigs: Vec::new(),
        added_meta: Vec::new(),
        selected_known: 0,
        known_scroll: 0,
        added_scroll: 0,
        editing: None,
        status: None,
    })
    .wants_menu_cursor());
    assert!(!ActiveOblivionSubmenu::QuestUpdated(QuestUpdatedPopupView::default()).wants_menu_cursor());
    assert!(!ActiveOblivionSubmenu::Loading(LoadingScreenView::default()).wants_menu_cursor());

    let mut app = App::new();
    app.add_plugins(bevy::state::app::StatesPlugin);
    app.insert_state(nvf_play::PlayState::Playing);
    app.init_resource::<OblivionSubmenuOverlay>();
    app.add_systems(Update, sync_submenu_play_state);
    app.update();
    assert_eq!(*app.world().resource::<State<nvf_play::PlayState>>().get(), nvf_play::PlayState::Playing);

    // Open Spellmaking Altar -> PlayState transitions to Menu (releasing mouse cursor!).
    app.world_mut().resource_mut::<OblivionSubmenuOverlay>().active =
        Some(ActiveOblivionSubmenu::Spellmaking(SpellmakingLive {
            spell_name: "Bolt".into(),
            added: Vec::new(),
            added_sigs: Vec::new(),
            added_meta: Vec::new(),
            selected_known: 0,
            known_scroll: 0,
            added_scroll: 0,
            editing: None,
            status: None,
        }));
    app.update();
    app.update();
    assert_eq!(*app.world().resource::<State<nvf_play::PlayState>>().get(), nvf_play::PlayState::Menu);
    assert!(app.world().resource::<OblivionSubmenuOverlay>().took_menu_state);

    // Close Spellmaking Altar -> PlayState returns to Playing cleanly.
    app.world_mut().resource_mut::<OblivionSubmenuOverlay>().close();
    app.update();
    app.update();
    assert_eq!(*app.world().resource::<State<nvf_play::PlayState>>().get(), nvf_play::PlayState::Playing);
    assert!(!app.world().resource::<OblivionSubmenuOverlay>().took_menu_state);

    // Spellmaking pricing parity (Destruction 5, Luck 50, Fire Damage 10 pts / 1s On Target -> 28 MP, 84g).
    let mut obl = OblivionCharacterState::default();
    obl.attributes[OblivionAttribute::Luck.index()] = 50;
    obl.skills[OblivionSkill::Destruction.index()] = 5;
    let sm = SpellmakingLive {
        spell_name: "Fire Spark".into(),
        added: vec![("Fire Damage".into(), MagicSchool::Destruction, 10, 0, 1)],
        added_sigs: vec![*b"FIDG"],
        added_meta: vec![(CastDelivery::OnTarget, 0)],
        selected_known: 0,
        known_scroll: 0,
        added_scroll: 0,
        editing: None,
        status: None,
    };
    let (prev_mp, prev_gold) = preview_spellmaking_costs(&sm, Some(&obl), &magic);
    let known = BTreeSet::from([*b"FIDG"]);
    let crafted_spell = create_custom_spell_for_caster(
        true,
        &known,
        "Fire Spark".into(),
        vec![EffectItemDef {
            effect_sig: *b"FIDG",
            magnitude: 10,
            area: 0,
            duration: 1,
            delivery: CastDelivery::OnTarget,
            actor_value: 0,
        }],
        &magic,
        Some(&obl),
    )
    .expect("custom spell creation");
    assert_eq!(prev_mp, 28, "expected 28 MP for Fire 10/1s Target at Destruction 5");
    assert_eq!(prev_gold, 84, "expected 84g for Fire 10/1s Target at Destruction 5");
    assert_eq!(prev_gold, crafted_spell.gold_cost, "quoted gold must match paid gold");

    // Enchanting pricing parity (Iron Longsword + Fire 10/1s On Strike + Grand Soul 1600 -> 14/use, 140g, 114 uses).
    let en = EnchantingLive {
        item_name: "Flame Iron".into(),
        item_id: Some(FormId(0x12EB7)),
        soul_gem_name: "Grand Soul Gem".into(),
        soul_gem_id: Some(FormId(0x382E0)),
        added: vec![("Fire Damage".into(), MagicSchool::Destruction, 10, 0, 1)],
        added_sigs: vec![*b"FIDG"],
        added_meta: vec![(CastDelivery::OnTouch, 0)],
        selected_known: 0,
        known_scroll: 0,
        added_scroll: 0,
        editing: None,
        status: None,
    };
    let src = EnchantSource::SoulGem(SoulLevel::Grand);
    let (prev_cost_use, prev_ench_gold, prev_uses) =
        preview_enchanting_costs(&en, EnchantTarget::Weapon, Some(&src), &magic);
    let crafted_ench = enchant_item(
        true,
        EnchantTarget::Weapon,
        &src,
        "Flame Iron".into(),
        vec![EffectItemDef {
            effect_sig: *b"FIDG",
            magnitude: 10,
            area: 0,
            duration: 1,
            delivery: CastDelivery::OnTarget, // normalized to OnTouch for weapons!
            actor_value: 0,
        }],
        &magic,
    )
    .expect("weapon enchantment");
    assert_eq!(prev_cost_use, 14);
    assert_eq!(prev_ench_gold, 140);
    assert_eq!(prev_uses, Some(114));
    assert!((crafted_ench.max_charge - 1600.0).abs() < 1e-4);
    assert_eq!(crafted_ench.uses, 114);
    assert_eq!(prev_ench_gold, crafted_ench.gold_cost, "quoted enchanting gold must match paid gold");
}

// ---------------------------------------------------------------------------
// 7. B44 — Arrest `%.0f` Formatting, No-Overlap Guard, Prison Teleport & Jail
// ---------------------------------------------------------------------------

#[test]
fn t247_b44_arrest_printf_no_overlap_prison_teleport_and_jail_days() {
    // Printf substitution: `%.0f` never renders literally.
    let args = [
        ArgValue::Str("Current Bounty: %.0f gold".into()),
        ArgValue::Vars(vec![Value::Num(100.0)]),
    ];
    let formatted = fnv_game::oblivion_scripts::format_oblivion_script_text(&args);
    assert_eq!(formatted, "Current Bounty: 100 gold");
    assert!(!formatted.contains("%.0f"));

    // GuardArrest overlay closes automatically if native ESM PlayState::Dialogue is active.
    let mut app = App::new();
    app.add_plugins(bevy::state::app::StatesPlugin);
    app.insert_state(nvf_play::PlayState::Dialogue);
    app.insert_resource(OblivionSubmenuOverlay {
        active: Some(ActiveOblivionSubmenu::GuardArrest(GuardArrestLive {
            guard: FormId(0x1234),
            guard_name: "Imperial Guard".into(),
            bounty: 100,
            resolved: false,
            status: None,
        })),
        ..Default::default()
    });
    app.add_systems(Update, sync_submenu_play_state);
    app.update();
    assert!(
        app.world().resource::<OblivionSubmenuOverlay>().active.is_none(),
        "duplicate GuardArrest overlay must close during native ESM Dialogue"
    );

    // Pay Gold prison exterior destination matches Imperial Prison District (2006 T243).
    assert_eq!(
        fnv_game::oblivion_systems::IC_PRISON_EXTERIOR_POS,
        [37098.34, 78022.72, 3181.46]
    );
    assert_eq!(
        fnv_game::oblivion_systems::WORLD_IC_PRISON_DISTRICT,
        FormId(0x0002_C10E)
    );

    // Go to Jail: iCrimeDaysInPrisonMod = 100 => 100g bounty = 1 day!
    let days_mod = OblivionGmstTable::canonical_defaults()
        .int_or("iCrimeDaysInPrisonMod", 100)
        .max(1) as u32;
    assert_eq!(days_mod, 100);
    let days = (100u32.saturating_add(days_mod - 1) / days_mod).max(1);
    assert_eq!(days, 1);
}

// ---------------------------------------------------------------------------
// 8. B45 — First-Person Shield Non-Clipping Rest & Block Transforms
// ---------------------------------------------------------------------------

#[test]
fn t247_b45_first_person_shield_rest_and_block_transforms() {
    let base = Transform::IDENTITY;
    let rest = oblivion_1p_shield_rest_transform(base);
    // Shifted away from near camera (-Y), distally over wrist/forearm (+X), lower (-Z),
    // and compactly scaled so the shield stays visible on the left without exposing a bare fist.
    assert!(rest.translation.y < -1.5, "1P shield must sit away from near plane: {:?}", rest.translation);
    assert!(rest.translation.x > 0.0, "1P shield must cover left wrist/forearm (+X): {:?}", rest.translation);
    assert!(rest.translation.z < 0.0, "1P shield must sit lower at rest: {:?}", rest.translation);
    assert!(rest.scale.x < 0.95 && rest.scale.x > 0.7, "1P shield must scale compactly: {:?}", rest.scale);

    // Blocking raises visibly from rest over the left hand, and unblocking returns identically to rest.
    let unblocked = oblivion_1p_shield_transform(rest, false);
    assert_eq!(unblocked, rest);
    let raised = oblivion_1p_shield_transform(rest, true);
    assert!(raised.translation.x > rest.translation.x);
    assert!(raised.translation.z > rest.translation.z);
    assert!(raised.rotation.angle_between(rest.rotation) > 0.05);
}

// ---------------------------------------------------------------------------
// 9. B46 / B34 — Face Diffuse Preserves Warm Base Skin & Selects Age Normal
// ---------------------------------------------------------------------------

#[test]
fn t247_b46_b34_face_diffuse_never_swaps_to_gray_age_wrinkle_map() {
    use fnv_actor::oblivion_facegen::resolve_oblivion_face_texture;

    let vfs_has = |p: &str| {
        let low = p.to_ascii_lowercase();
        low.ends_with("headhumanf30.dds")
            || low.ends_with("headhumanf30_n.dds")
            || low.ends_with("headhuman_n.dds")
            || low.ends_with("headdarkelfm40.dds")
            || low.ends_with("headdarkelfm40_n.dds")
    };

    // Ariela Doran (Imperial Female, ~30y): diffuse MUST stay warm peach `headhuman.dds`,
    // while age normal selects `headhumanf30_n.dds`!
    let (diff, norm) = resolve_oblivion_face_texture(
        r"textures\characters\imperial\headhuman.dds",
        true,
        30.0,
        vfs_has,
    );
    assert_eq!(diff.to_ascii_lowercase(), r"textures\characters\imperial\headhuman.dds");
    assert_eq!(
        norm.as_deref().map(str::to_ascii_lowercase).as_deref(),
        Some(r"textures\characters\imperial\headhumanf30_n.dds")
    );

    // Idempotence: even if passed an already-suffixed age path, diffuse recovers clean base skin!
    let (diff2, _) = resolve_oblivion_face_texture(
        r"textures\characters\imperial\headhumanf30.dds",
        true,
        30.0,
        vfs_has,
    );
    assert_eq!(diff2.to_ascii_lowercase(), r"textures\characters\imperial\headhuman.dds");
}

// ---------------------------------------------------------------------------
// 10. B47 Spell Costs + B26 `coc` Ground-Snap + B27 Terrain Anti-Tiling
// ---------------------------------------------------------------------------

#[test]
fn t247_b47_b26_b27_spell_costs_coc_snap_and_terrain_steep_slope() {
    let magic = sample_magic_data();
    let mut novice = OblivionCharacterState::default();
    novice.attributes[OblivionAttribute::Luck.index()] = 50;
    for s in [
        OblivionSkill::Restoration,
        OblivionSkill::Destruction,
        OblivionSkill::Alteration,
        OblivionSkill::Illusion,
    ] {
        novice.skills[s.index()] = 5;
    }

    let mk_spell = |sig: [u8; 4], mag: u32, dur: u32, del: CastDelivery, stale_cost: u32, flags: u8| SpellDef {
        form_id: FormId(0x1000),
        edid: "Test".into(),
        name: "Test".into(),
        spell_type: SpellType::Spell,
        cost: stale_cost,
        mastery: fnv_game::oblivion_rpg::MasteryTier::Novice,
        flags,
        effects: vec![EffectItemDef {
            effect_sig: sig,
            magnitude: mag,
            area: 0,
            duration: dur,
            delivery: del,
            actor_value: 0,
        }],
    };

    // All 5 stock 2006 Oblivion.esm spells (flags=0 Auto-Calc ON, stale SPIT.cost ignored):
    let heal = mk_spell(*b"REHE", 10, 0, CastDelivery::OnSelf, 11, 0);
    let flare = mk_spell(*b"FIDG", 6, 0, CastDelivery::OnTarget, 9, 0);
    let flash_bolt = mk_spell(*b"FIDG", 20, 0, CastDelivery::OnTarget, 43, 0);
    let protect = mk_spell(*b"SHLD", 5, 30, CastDelivery::OnSelf, 10, 0);
    let starlight = mk_spell(*b"LGHT", 20, 60, CastDelivery::OnSelf, 14, 0);

    assert_eq!(actual_spell_casting_cost(&heal, &magic, &novice), 25.0);
    assert_eq!(actual_spell_casting_cost(&flare, &magic, &novice), 14.0);
    let mut apprentice = novice.clone();
    apprentice.skills[OblivionSkill::Destruction.index()] = 25;
    assert_eq!(actual_spell_casting_cost(&flash_bolt, &magic, &apprentice), 57.0);
    assert_eq!(actual_spell_casting_cost(&protect, &magic, &novice), 14.0);
    assert_eq!(actual_spell_casting_cost(&starlight, &magic, &novice), 18.0);

    // When `SPEL_FLAG_NO_AUTO_CALC` (0x01) is set, explicit `SPIT.cost` is respected.
    let manual = mk_spell(*b"FIDG", 6, 1, CastDelivery::OnTarget, 20, SPEL_FLAG_NO_AUTO_CALC);
    assert_eq!(actual_spell_casting_cost(&manual, &magic, &novice), 26.0);

    // B26: `coc` exterior ground-snap catches Anvil 1120u drop & underground void, keeps valid plaza Z.
    assert_eq!(nvf_play::console::snap_exterior_z(1500.0, 380.0), 412.0);
    assert_eq!(nvf_play::console::snap_exterior_z(100.0, 380.0), 412.0);
    assert_eq!(nvf_play::console::snap_exterior_z(440.0, 380.0), 440.0);

    // B27: `terrain_sampling.wesl` exposes steep-slope UV breakup used by both paths in `terrain.wesl`.
    assert!(nvf_assets::terrain_sampling::SAMPLING_SOURCE.contains("fn terrain_steep_uv_offset("));
    assert!(nvf_assets::terrain_sampling::SAMPLING_SOURCE.contains("fn terrain_slope_uv("));
}
