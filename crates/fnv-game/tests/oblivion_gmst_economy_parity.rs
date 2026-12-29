use fnv_esm::raw::Subrecord;
use fnv_esm::{LoadOrder, Plugin};
use fnv_game::actor_values as fnv_av;
use fnv_game::oblivion_economy_social::{
    auto_attempt_probability, barter_price_multipliers, brew_oblivion_mixture, calculate_bribe,
    compute_disposition, decode_disease_spell, decode_vampirism_spell, effective_alchemy_skill,
    effective_mercantile, enchant_apparel_constant_effect, enchant_weapon_on_strike,
    fatigue_factor, haggle_acceptance_value, haggle_is_accepted, is_hostile_by_disposition,
    load_disease_spells, max_accepted_haggle_slider, merchant_can_buy_item,
    race_disposition_modifier, resolve_lockpick_equipment_bonus, select_soul_gem_for_trap,
    training_gold_cost, tumblers_kept_on_break, vampirism_sun_damage_per_sec,
    visible_ingredient_effects, ActivePotionTracker, AlchemyApparatusKit, AlchemyEffectInput,
    AlchemyEffectKind, ApparatusTier, BrewKind, DispositionInputs, LockpickActionOutcome,
    LockpickEquipmentBonus, MerchantItemCategory, MerchantRefusalReason, OblivionLockTier,
    OblivionLockpickSim, OblivionMerchantSession, OblivionPersuasionWheel, OblivionRace,
    PersuasionQuadrant, PersuasionReaction, SigilStoneTier, SoulGemTier, TrainerTier,
    TrainingError, TrainingTracker, TumblerAudioCue, TumblerPhase, TumblerSpeed, VampirismStage,
    WeaponEnchantError,
};
use fnv_game::oblivion_gmst::{
    canonical_oblivion_default, GmstDefaultOrigin, GmstLookup, GmstValue, OblivionActorValue,
    OblivionAvCategory, OblivionGmstTable,
};
use fnv_game::oblivion_rpg::{OblivionAttribute, OblivionSkill};
use fnv_sim::FormId;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

fn approx(a: f32, b: f32, eps: f32) {
    assert!((a - b).abs() <= eps, "expected {b}, got {a} (diff {})", (a - b).abs());
}

fn find_data_dir(root: &Path) -> PathBuf {
    let sub = root.join("Data");
    if sub.is_dir() {
        sub
    } else {
        root.to_path_buf()
    }
}

fn rec20(sig: &[u8; 4], fid: u32, payload: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(20 + payload.len());
    v.extend_from_slice(sig);
    v.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    v.extend_from_slice(&0u32.to_le_bytes());
    v.extend_from_slice(&fid.to_le_bytes());
    v.extend_from_slice(&0u32.to_le_bytes());
    v.extend_from_slice(payload);
    v
}

fn rec24(sig: &[u8; 4], fid: u32, payload: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(24 + payload.len());
    v.extend_from_slice(sig);
    v.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    v.extend_from_slice(&0u32.to_le_bytes());
    v.extend_from_slice(&fid.to_le_bytes());
    v.extend_from_slice(&0u32.to_le_bytes());
    v.extend_from_slice(&0u32.to_le_bytes());
    v.extend_from_slice(payload);
    v
}

fn grp20(label: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(20 + body.len());
    v.extend_from_slice(b"GRUP");
    v.extend_from_slice(&((20 + body.len()) as u32).to_le_bytes());
    v.extend_from_slice(label);
    v.extend_from_slice(&0i32.to_le_bytes());
    v.extend_from_slice(&0u32.to_le_bytes());
    v.extend_from_slice(body);
    v
}

fn grp24(label: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(24 + body.len());
    v.extend_from_slice(b"GRUP");
    v.extend_from_slice(&((24 + body.len()) as u32).to_le_bytes());
    v.extend_from_slice(label);
    v.extend_from_slice(&0i32.to_le_bytes());
    v.extend_from_slice(&0u32.to_le_bytes());
    v.extend_from_slice(&0u32.to_le_bytes());
    v.extend_from_slice(body);
    v
}

fn sub(sig: &[u8; 4], data: &[u8]) -> Subrecord {
    Subrecord { sig: *sig, data: data.to_vec(), extended: false }
}

fn synthetic_tes4_plugin(gmst_records: &[(&str, &[u8])]) -> Plugin {
    let mut hedr = Vec::new();
    hedr.extend_from_slice(&1.0f32.to_le_bytes());
    hedr.extend_from_slice(&(gmst_records.len() as i32).to_le_bytes());
    hedr.extend_from_slice(&0x800u32.to_le_bytes());
    let tes4 = rec20(b"TES4", 0, &fnv_esm::raw::write_subrecords(&[sub(b"HEDR", &hedr)]));

    let mut body = Vec::new();
    for (i, (edid, val_bytes)) in gmst_records.iter().enumerate() {
        let mut edid_z = edid.as_bytes().to_vec();
        edid_z.push(0);
        let payload = fnv_esm::raw::write_subrecords(&[
            sub(b"EDID", &edid_z),
            sub(b"DATA", val_bytes),
        ]);
        body.extend_from_slice(&rec20(b"GMST", 0x100 + i as u32, &payload));
    }

    let mut file = tes4;
    if !body.is_empty() {
        file.extend_from_slice(&grp20(b"GMST", &body));
    }
    Plugin::parse(&file, "TestOblivion.esm".into()).expect("parse synthetic TES4 plugin")
}

fn synthetic_fnv_plugin(name: &str) -> Plugin {
    let mut hedr = Vec::new();
    hedr.extend_from_slice(&1.34f32.to_le_bytes());
    hedr.extend_from_slice(&1i32.to_le_bytes());
    hedr.extend_from_slice(&0x800u32.to_le_bytes());
    let tes4 = rec24(b"TES4", 0, &fnv_esm::raw::write_subrecords(&[sub(b"HEDR", &hedr)]));
    let payload = fnv_esm::raw::write_subrecords(&[
        sub(b"EDID", b"fDamageWeaponMult\0"),
        sub(b"DATA", &1.0f32.to_le_bytes()),
    ]);
    let gmst = rec24(b"GMST", 0x100, &payload);
    let mut file = tes4;
    file.extend_from_slice(&grp24(b"GMST", &gmst));
    Plugin::parse(&file, name.into()).expect("parse synthetic FNV plugin")
}

#[test]
fn gmst_registry_defaults_layering_and_tes4_gating() {
    assert!(OblivionGmstTable::default_count() > 0 && OblivionGmstTable::default_count() <= 32);

    let defaults = OblivionGmstTable::canonical_defaults();
    // Individually cited engine defaults report EngineDefault { Documented }.
    approx(defaults.get_float("fDamageWeaponMult").unwrap(), 0.5, 1e-6);
    approx(defaults.get_float("fMaxArmorRating").unwrap(), 85.0, 1e-6);
    approx(defaults.get_float("fPotionGoldValueMult").unwrap(), 0.45, 1e-6);
    assert_eq!(defaults.get_int("iTrainingSkills"), Some(5));
    assert_eq!(defaults.get_int("iActorLuckSkillBase"), Some(-20));
    assert!(matches!(
        defaults.lookup("fDamageWeaponMult"),
        GmstLookup::EngineDefault {
            origin: GmstDefaultOrigin::Documented,
            ..
        }
    ));
    // Non-default settings stay explicitly Missing when not loaded from plugins.
    assert_eq!(defaults.lookup("fSneakMaxDistance"), GmstLookup::Missing);

    // Domain views still return safe formula fallbacks when settings are unloaded.
    let s = defaults.stealth_gmsts();
    approx(s.max_distance, 1500.0, 1e-6);
    approx(s.exterior_distance_mult, 2.0, 1e-6);
    approx(s.base_value, -25.0, 1e-6);
    approx(s.boot_weight_base, 14.0, 1e-6);
    approx(s.boot_weight_mult, 1.0, 1e-6);
    approx(s.running_mult, 1.3, 1e-6);
    approx(s.sounds_mult, 1.6, 1e-6);
    approx(s.sound_los_mult, 1.0, 1e-6);
    approx(s.target_in_combat_bonus, 25.0, 1e-6);
    approx(s.target_attack_bonus, 100.0, 1e-6);
    approx(s.sleep_bonus, -10.0, 1e-6);
    approx(s.light_mult, 1.4, 1e-6);
    approx(s.swimming_light_mult, 0.5, 1e-6);
    approx(s.skill_mult, 0.5, 1e-6);
    approx(s.detection_sneak_light_mod, -5.0, 1e-6);
    approx(s.detection_night_eye_bonus, 3.0, 1e-6);
    approx(s.spell_casting_detection_mod, 20.0, 1e-6);

    // Case-insensitive lookup & ESM override layering.
    let mut layered = OblivionGmstTable::from_esm_overrides([
        ("fBarterHaggleBase".to_owned(), GmstValue::Float(0.40)),
        ("iTrainingSkills".to_owned(), GmstValue::Int(10)),
        ("sCustomNotice".to_owned(), GmstValue::Str("Cyrodiil".to_owned())),
    ]);
    assert!(layered.is_overridden("FBARTERHAGGLEBASE"));
    approx(layered.get_float("fbarterhagglebase").unwrap(), 0.40, 1e-6);
    assert_eq!(layered.get_int("ITRAININGSKILLS"), Some(10));
    assert_eq!(layered.get_str("scustomnotice").as_deref(), Some("Cyrodiil"));
    // Non-overridden documented engine default stays at Oblivion default (0.5), never FNV (1.0).
    approx(layered.get_float("fDamageWeaponMult").unwrap(), 0.5, 1e-6);
    assert_eq!(canonical_oblivion_default("fDamageWeaponMult"), Some(GmstValue::Float(0.5)));

    layered.clear_override("iTrainingSkills");
    assert_eq!(layered.get_int("iTrainingSkills"), Some(5));

    // Synthetic TES4 LoadOrder decodes GMST overrides; FNV LoadOrder returns None.
    let tes4 = synthetic_tes4_plugin(&[
        ("fTrainingCostMult", &15.0f32.to_le_bytes()),
        ("iCrimeGoldMurder", &1500i32.to_le_bytes()),
        ("sTestRegion", b"Imperial City\0"),
    ]);
    let lo_tes4 = LoadOrder::new(std::slice::from_ref(&tes4)).expect("TES4 LoadOrder");
    let loaded = OblivionGmstTable::load_from_load_order(&lo_tes4).expect("TES4 GMST table");
    approx(loaded.get_float("fTrainingCostMult").unwrap(), 15.0, 1e-6);
    assert_eq!(loaded.get_int("iCrimeGoldMurder"), Some(1500));
    assert_eq!(loaded.get_str("sTestRegion").as_deref(), Some("Imperial City"));
    assert_eq!(loaded.override_count(), 3);

    let fnv = synthetic_fnv_plugin("FalloutNV.esm");
    let lo_fnv = LoadOrder::new(std::slice::from_ref(&fnv)).expect("FNV LoadOrder");
    assert!(OblivionGmstTable::load_from_load_order(&lo_fnv).is_none());
}

#[test]
fn actor_value_table_72_codes_and_fnv_separation() {
    assert_eq!(OblivionActorValue::ALL.len(), 72);
    assert_eq!(OblivionActorValue::MAX_CODE, 71);

    for (idx, av) in OblivionActorValue::ALL.into_iter().enumerate() {
        assert_eq!(av.tes4_code() as usize, idx);
        assert_eq!(OblivionActorValue::from_tes4_code(idx as u16), Some(av));
        assert_eq!(OblivionActorValue::from_name(av.name()), Some(av));
    }
    assert_eq!(OblivionActorValue::from_tes4_code(72), None);
    assert_eq!(OblivionActorValue::from_name("Hand to Hand"), Some(OblivionActorValue::HandToHand));
    assert_eq!(OblivionActorValue::from_name("heavy armor"), Some(OblivionActorValue::HeavyArmor));
    assert_eq!(OblivionActorValue::from_name("ResistWaterDamage"), Some(OblivionActorValue::ResistWaterDamage));

    // Category counts: 8 attrs + 4 vitals + 21 skills + 7 AI/rep + 32 magic/resists = 72.
    let mut cats = [0usize; 5];
    for av in OblivionActorValue::ALL {
        match av.category() {
            OblivionAvCategory::Attribute => cats[0] += 1,
            OblivionAvCategory::Vital => cats[1] += 1,
            OblivionAvCategory::Skill => cats[2] += 1,
            OblivionAvCategory::AiAndReputation => cats[3] += 1,
            OblivionAvCategory::MagicAndResistance => cats[4] += 1,
        }
    }
    assert_eq!(cats, [8, 4, 21, 7, 32]);

    // Fame (38) and Infamy (39) are rejected by vanilla GetAV/SetAV.
    assert!(!OblivionActorValue::Fame.is_vanilla_script_av());
    assert!(!OblivionActorValue::Infamy.is_vanilla_script_av());
    assert!(OblivionActorValue::Bounty.is_vanilla_script_av());

    // Explicit separation vs FNV AV codes prevents mis-indexing!
    assert_eq!(OblivionActorValue::Health.tes4_code(), 8);
    assert_eq!(OblivionActorValue::Health.fnv_counterpart(), Some(fnv_av::HEALTH));
    assert_ne!(OblivionActorValue::Health.tes4_code(), fnv_av::HEALTH);
    assert_eq!(OblivionActorValue::Willpower.fnv_counterpart(), None);
    assert_eq!(OblivionActorValue::Magicka.fnv_counterpart(), None);
    assert_eq!(OblivionActorValue::Chameleon.fnv_counterpart(), None);
    assert_eq!(OblivionActorValue::Vampirism.fnv_counterpart(), None);

    // 18 Luck-affected skills vs 3 exempt skills (Acrobatics, Athletics, Speechcraft).
    let luck_affected = OblivionActorValue::ALL
        .into_iter()
        .filter(|av| av.is_luck_affected_skill())
        .count();
    assert_eq!(luck_affected, 18);
    assert!(!OblivionActorValue::Acrobatics.is_luck_affected_skill());
    assert!(!OblivionActorValue::Athletics.is_luck_affected_skill());
    assert!(!OblivionActorValue::Speechcraft.is_luck_affected_skill());

    let gmst = OblivionGmstTable::canonical_defaults();
    // Blade 50 + Luck 100 => 50 + 0.4*(100-50) = 70 (UESP Manual 06 GAP-21 worked example).
    approx(OblivionActorValue::Blade.effective_skill_with_luck(50.0, 100.0, &gmst), 70.0, 1e-5);
    // Clamped at 100 for Luck-affected skills.
    approx(OblivionActorValue::Blade.effective_skill_with_luck(90.0, 100.0, &gmst), 100.0, 1e-5);
    // Acrobatics ignores Luck and scales past 100.
    approx(OblivionActorValue::Acrobatics.effective_skill_with_luck(150.0, 100.0, &gmst), 150.0, 1e-5);
}

#[test]
fn mercantile_haggle_non_depleting_gold_invest_and_fence_gating() {
    let gmst = OblivionGmstTable::canonical_defaults();

    // UESP worked haggle math: Disp=50, PC Merc=50, Merchant Merc=50, Luck=50
    // disp_term = 0.5 * floor(0.4 * 40 / 4) = 0.5 * 4 = 2.0
    // skill_term = (100 + 50 - 50) / 10 = 10.0  => total 12.0
    // At slider 21: 12.0 - 21 * 0.55 = +0.45 (accept); at slider 22: 12.0 - 22 * 0.55 = -0.10 (reject).
    approx(haggle_acceptance_value(50.0, 50.0, 50.0, 50.0, 50.0, 21.0, &gmst), 0.45, 1e-4);
    approx(haggle_acceptance_value(50.0, 50.0, 50.0, 50.0, 50.0, 22.0, &gmst), -0.10, 1e-4);
    assert!(haggle_is_accepted(50.0, 50.0, 50.0, 50.0, 50.0, 21.0, &gmst));
    assert!(!haggle_is_accepted(50.0, 50.0, 50.0, 50.0, 50.0, 22.0, &gmst));
    assert_eq!(max_accepted_haggle_slider(50.0, 50.0, 50.0, 50.0, 50.0, &gmst), 21);

    // Maxed player vs novice merchant hits full 40 slider.
    assert_eq!(max_accepted_haggle_slider(100.0, 100.0, 50.0, 0.0, 50.0, &gmst), 40);

    // Luck boosts effective Mercantile by 0.4 * (Luck - 50).
    approx(effective_mercantile(40.0, 100.0, &gmst), 60.0, 1e-5);
    approx(fatigue_factor(0.0, 100.0, &gmst), 0.5, 1e-5);
    approx(fatigue_factor(100.0, 100.0, &gmst), 1.0, 1e-5);

    // Master Mercantile (100) yields exact 100%/100% buy/sell multipliers.
    assert_eq!(barter_price_multipliers(100, 50.0, 1.0, 0.0, 0.25, &gmst), (1.0, 1.0));
    // Novice (<25) damaged item loses payout; Apprentice (25+) ignores condition wear.
    let (_, nov_dmg) = barter_price_multipliers(10, 50.0, 1.0, 0.0, 0.5, &gmst);
    let (_, nov_full) = barter_price_multipliers(10, 50.0, 1.0, 0.0, 1.0, &gmst);
    assert!(nov_dmg < nov_full);
    let (_, app_dmg) = barter_price_multipliers(25, 50.0, 1.0, 0.0, 0.5, &gmst);
    let (_, app_full) = barter_price_multipliers(25, 50.0, 1.0, 0.0, 1.0, &gmst);
    approx(app_dmg, app_full, 1e-6);

    // Non-depleting per-transaction gold cap + Expert Invest (+500g, +10 disp) + Master (+500g global).
    let mut shop = OblivionMerchantSession::new(800, 50, 50, 50, 50);
    assert_eq!(shop.per_transaction_gold_cap(50, &gmst), 800);
    // Sell 600g worth twice: merchant STILL has 800g per-tx cap after every sale!
    let tx1 = shop.sell_items(600, 1.0, 100, 50.0, 1.0, 0, false, &gmst);
    assert!(tx1.accepted);
    assert_eq!(tx1.gold_exchanged, 600);
    assert_eq!(tx1.remaining_per_tx_cap, 1300); // 800 + Master 500
    assert_eq!(tx1.disposition_delta, 6); // +1 per 100g exchanged
    let tx2 = shop.sell_items(2000, 1.0, 50, 50.0, 1.0, 0, false, &gmst);
    assert!(tx2.accepted);
    assert!(tx2.capped_by_merchant_gold);
    assert_eq!(tx2.gold_exchanged, 800);
    assert_eq!(tx2.remaining_per_tx_cap, 800); // Still 800! Never depletes!

    // Rejected haggle lowers disposition by -1 on items, 0 on Spell Buy menu, and remembers slider.
    let disp_before = shop.disposition;
    let rej_item = shop.sell_items(100, 1.0, 50, 50.0, 1.0, 40, false, &gmst);
    assert!(!rej_item.accepted);
    assert_eq!(rej_item.disposition_delta, -1);
    assert_eq!(shop.remembered_slider, 40);
    assert_eq!(shop.disposition, disp_before - 1);

    let rej_spell = shop.sell_items(100, 1.0, 50, 50.0, 1.0, 40, true, &gmst);
    assert!(!rej_spell.accepted);
    assert_eq!(rej_spell.disposition_delta, 0);

    // Expert 75 shop investment adds +500g cap + +10 disposition, stacking with Master 100 (+1000g total!).
    assert!(shop.invest_500_gold(74, 1000).is_err());
    let disp_pre_inv = shop.disposition;
    assert_eq!(shop.invest_500_gold(75, 1000), Ok(500));
    assert_eq!(shop.disposition, (disp_pre_inv + 10).min(100));
    assert_eq!(shop.per_transaction_gold_cap(75, &gmst), 1300);
    assert_eq!(shop.per_transaction_gold_cap(100, &gmst), 1800); // 800 + 500 invest + 500 Master

    // Journeyman buy-any-item & stolen-fence gating (Responsibility < 30).
    let weapon_only = [MerchantItemCategory::Weapons];
    assert_eq!(
        merchant_can_buy_item(MerchantItemCategory::Potions, false, 50, &weapon_only, 49, &gmst),
        Err(MerchantRefusalReason::WrongCategoryBelowJourneyman)
    );
    assert_eq!(
        merchant_can_buy_item(MerchantItemCategory::Potions, false, 50, &weapon_only, 50, &gmst),
        Ok(())
    );
    // Stolen item refused by lawful merchant even at Master 100; accepted by Fence (Resp 20 < 30).
    assert_eq!(
        merchant_can_buy_item(MerchantItemCategory::Weapons, true, 30, &weapon_only, 100, &gmst),
        Err(MerchantRefusalReason::StolenItemLawfulMerchant)
    );
    assert_eq!(
        merchant_can_buy_item(MerchantItemCategory::Weapons, true, 29, &weapon_only, 10, &gmst),
        Ok(())
    );
}

#[test]
fn disposition_race_matrix_persuasion_wheel_and_bribe() {
    let gmst = OblivionGmstTable::canonical_defaults();

    // Canonical Oblivion.esm RACE.XNAM matrix checks.
    assert_eq!(race_disposition_modifier(OblivionRace::HighElf, OblivionRace::HighElf), 5);
    assert_eq!(race_disposition_modifier(OblivionRace::HighElf, OblivionRace::Argonian), -10);
    assert_eq!(race_disposition_modifier(OblivionRace::HighElf, OblivionRace::DarkElf), -10);
    assert_eq!(race_disposition_modifier(OblivionRace::HighElf, OblivionRace::Khajiit), -10);
    assert_eq!(race_disposition_modifier(OblivionRace::DarkElf, OblivionRace::HighElf), -10);
    assert_eq!(race_disposition_modifier(OblivionRace::DarkElf, OblivionRace::Argonian), -10);
    assert_eq!(race_disposition_modifier(OblivionRace::DarkElf, OblivionRace::DarkElf), 0);
    assert_eq!(race_disposition_modifier(OblivionRace::Orc, OblivionRace::Orc), 0);
    assert_eq!(race_disposition_modifier(OblivionRace::Orc, OblivionRace::Imperial), -5);
    assert_eq!(race_disposition_modifier(OblivionRace::Imperial, OblivionRace::Argonian), 0);
    assert_eq!(race_disposition_modifier(OblivionRace::Redguard, OblivionRace::Redguard), 5);
    assert_eq!(race_disposition_modifier(OblivionRace::Redguard, OblivionRace::Breton), -5);

    // Disposition modifiers: Personality floor((PC - NPC)/4), Weapon-Drawn -10, Fame +20 cap, Infamy by Resp.
    let base_in = DispositionInputs {
        npc_personality: 50,
        player_personality: 49, // 1 point below -> -1 immediately!
        npc_race: OblivionRace::Nord,
        player_race: OblivionRace::Nord, // +5
        npc_responsibility: 100,
        player_fame: 70, // +20 cap
        player_infamy: 20, // -10 at Resp 100
        guild_rank_bonus: 0,
        weapon_or_fists_drawn: false,
        charm_magnitude: 0,
        persuasion_and_crime_offset: 0,
    };
    let sheathed = compute_disposition(&base_in, &gmst);
    assert_eq!(sheathed, 50 - 1 + 5 + 20 - 10);

    let drawn = compute_disposition(&DispositionInputs { weapon_or_fists_drawn: true, ..base_in }, &gmst);
    assert_eq!(drawn, sheathed - 10);

    // Low-responsibility NPC (Resp <= 10) likes Infamy!
    let outlaw = compute_disposition(
        &DispositionInputs { npc_responsibility: 5, player_fame: 0, player_infamy: 40, ..base_in },
        &gmst,
    );
    assert_eq!(outlaw, 50 - 1 + 5 + 20);
    assert!(is_hostile_by_disposition(65, 64));
    assert!(!is_hostile_by_disposition(65, 65));

    // Persuasion Wheel: Apprentice free rotate, Journeyman 50% slower timer, Expert Hate -150 -> -100, 2.4 XP/round.
    let reactions = [
        PersuasionReaction::Love,
        PersuasionReaction::Like,
        PersuasionReaction::Dislike,
        PersuasionReaction::Hate,
    ];
    let mut wheel = OblivionPersuasionWheel::new(50, reactions, [4, 3, 2, 1], 40, 40, 50);
    assert!(!wheel.rotate_free(24)); // Novice cannot free rotate
    assert!(wheel.rotate_free(25)); // Apprentice gets 1 free rotate
    assert!(!wheel.rotate_free(25)); // Only 1 per round

    // Journeyman (50) timer decay is exactly half of Novice (<50).
    let mut w_nov = OblivionPersuasionWheel::new(50, reactions, [4, 3, 2, 1], 40, 40, 20);
    let mut w_jour = OblivionPersuasionWheel::new(50, reactions, [4, 3, 2, 1], 40, 40, 50);
    let d_nov = w_nov.tick_timer(4.0, 20);
    let d_jour = w_jour.tick_timer(4.0, 50);
    approx(d_jour, d_nov * 0.5, 1e-5);

    // Expert (75) reduces Hate weight from -150 to -100.
    approx(PersuasionReaction::Hate.reaction_weight(74, &gmst), -150.0, 1e-5);
    approx(PersuasionReaction::Hate.reaction_weight(75, &gmst), -100.0, 1e-5);

    // Complete all 4 quadrants -> round completes and awards 2.4 Speechcraft XP.
    let mut w = OblivionPersuasionWheel::new(50, reactions, [4, 3, 2, 1], 40, 40, 50);
    let mut total_xp = 0.0;
    for q in PersuasionQuadrant::ALL {
        let out = w.pick_quadrant(q, 50, 50, &gmst).expect("unlocked quadrant");
        total_xp += out.speechcraft_xp_awarded;
    }
    assert_eq!(w.rounds_completed, 1);
    approx(total_xp, 2.4, 1e-5);

    // Bribe: Master Speechcraft (100) cuts bribe gold cost in half; refused at disp 100.
    let b_nov = calculate_bribe(50, 10, 50, 25, &gmst);
    let b_exp = calculate_bribe(50, 10, 50, 99, &gmst);
    let b_mst = calculate_bribe(50, 10, 50, 100, &gmst);
    assert!(b_nov.allowed && b_exp.allowed && b_mst.allowed);
    assert!(b_exp.gold_cost < b_nov.gold_cost);
    assert!(b_mst.gold_cost <= (b_exp.gold_cost / 2) + 1);
    assert!(!calculate_bribe(100, 10, 50, 50, &gmst).allowed);
}

#[test]
fn skill_training_cost_tiers_5_per_level_and_perfection_rule() {
    let gmst = OblivionGmstTable::canonical_defaults();
    assert_eq!(training_gold_cost(35, &gmst), 350);
    assert_eq!(training_gold_cost(0, &gmst), 0); // Drain Skill 100 exploit -> 0g!

    let mut tracker = TrainingTracker::default();
    // Basic trainer caps at 40.
    assert_eq!(
        tracker.train_skill(OblivionSkill::Blade, 40, 40, TrainerTier::Basic, false, 1000, &gmst),
        Err(TrainingError::TrainerCapReached { current_skill: 40, trainer_max: 40 })
    );
    // Master trainer requires Master quest completed.
    assert_eq!(
        tracker.train_skill(OblivionSkill::Blade, 75, 75, TrainerTier::Master, false, 1000, &gmst),
        Err(TrainingError::MasterQuestNotCompleted)
    );

    // Train 5 sessions at Advanced trainer (skill 35..39), then 6th hits 5/level cap.
    let mut skill = 35u8;
    for i in 1..=5u32 {
        let res = tracker
            .train_skill(OblivionSkill::Blade, skill, i32::from(skill), TrainerTier::Advanced, false, 10_000, &gmst)
            .expect("training succeeds");
        assert_eq!(res.gold_paid, i32::from(skill) * 10);
        assert_eq!(res.sessions_used_this_level, i);
        skill = res.new_base_skill;
    }
    assert_eq!(skill, 40);
    assert_eq!(
        tracker.train_skill(OblivionSkill::Blade, skill, i32::from(skill), TrainerTier::Advanced, false, 10_000, &gmst),
        Err(TrainingError::PerLevelLimitReached { used: 5, max: 5 })
    );

    // Vanilla "Perfection" (all attributes 100) does NOT reset training counter; normal level-up DOES.
    tracker.reset_on_level_up(true);
    assert_eq!(tracker.sessions_this_level, 5);
    tracker.reset_on_level_up(false);
    assert_eq!(tracker.sessions_this_level, 0);
}

#[test]
fn tumbler_lockpicking_speed_persistence_mastery_retention_and_skeleton_key() {
    let gmst = OblivionGmstTable::canonical_defaults();

    assert_eq!(OblivionLockTier::from_lock_level(7, &gmst), OblivionLockTier::VeryEasy);
    assert_eq!(OblivionLockTier::from_lock_level(20, &gmst), OblivionLockTier::Easy);
    assert_eq!(OblivionLockTier::from_lock_level(40, &gmst), OblivionLockTier::Average);
    assert_eq!(OblivionLockTier::from_lock_level(80, &gmst), OblivionLockTier::Hard);
    assert_eq!(OblivionLockTier::from_lock_level(99, &gmst), OblivionLockTier::VeryHard);
    assert_eq!(OblivionLockTier::from_lock_level(100, &gmst), OblivionLockTier::NeedsKey);

    assert_eq!(tumblers_kept_on_break(10), 0);
    assert_eq!(tumblers_kept_on_break(25), 1);
    assert_eq!(tumblers_kept_on_break(50), 2);
    assert_eq!(tumblers_kept_on_break(75), 3);
    assert_eq!(tumblers_kept_on_break(100), 5);

    let plain_pick = LockpickEquipmentBonus::default();

    // Speed-persistence rule: pushing before hitting bottom retains exact speed!
    let mut sim = OblivionLockpickSim::new(OblivionLockTier::Hard, 30, 50, 10, plain_pick, 42);
    let first_speed = sim.push_tumbler(0, &gmst).expect("push 0");
    // Step until DwellingAtTop, verify audio cue emitted.
    let mut cues = Vec::new();
    for _ in 0..20 {
        cues.extend(sim.step_physics(0.1));
        if sim.tumblers[0].phase == TumblerPhase::DwellingAtTop {
            break;
        }
    }
    assert_eq!(sim.tumblers[0].phase, TumblerPhase::DwellingAtTop);
    assert!(!cues.is_empty());
    let expected_cue = match first_speed {
        TumblerSpeed::VerySlow | TumblerSpeed::Slow => TumblerAudioCue::LowSlowClick,
        TumblerSpeed::Medium | TumblerSpeed::Fast => TumblerAudioCue::HighFastClick,
    };
    assert_eq!(cues[0], (0, expected_cue));

    // Let dwell expire and fall halfway (height > 0.0), then push again -> MUST retain `first_speed`!
    for _ in 0..10 {
        sim.step_physics(0.08);
        if sim.tumblers[0].phase == TumblerPhase::Falling && sim.tumblers[0].height > 0.1 {
            break;
        }
    }
    assert_eq!(sim.tumblers[0].phase, TumblerPhase::Falling);
    assert!(sim.tumblers[0].height > 0.0);
    let retained = sim.push_tumbler(0, &gmst).expect("mid-air push");
    assert_eq!(retained, first_speed);

    // Force a completed Fast fall -> next bottom-up push is guaranteed NOT Fast!
    sim.tumblers[0].height = 0.0;
    sim.tumblers[0].phase = TumblerPhase::Resting;
    sim.tumblers[0].last_completed_was_fast = true;
    for _ in 0..25 {
        sim.tumblers[0].height = 0.0;
        sim.tumblers[0].phase = TumblerPhase::Resting;
        sim.tumblers[0].last_completed_was_fast = true;
        let rolled = sim.push_tumbler(0, &gmst).expect("post-fast push");
        assert_ne!(rolled, TumblerSpeed::Fast);
    }

    // Pin 3 tumblers, then break pick at Journeyman (50) -> keeps 2, drops 1!
    let mut sim_j = OblivionLockpickSim::new(OblivionLockTier::Hard, 50, 50, 5, plain_pick, 7);
    for i in 0..3 {
        sim_j.tumblers[i].phase = TumblerPhase::DwellingAtTop;
        let out = sim_j.attempt_set_tumbler(i);
        assert!(matches!(out, LockpickActionOutcome::TumblerPinned { unlocked: false, security_xp, .. } if (security_xp - 1.5).abs() < 1e-5));
    }
    sim_j.tumblers[3].phase = TumblerPhase::Rising;
    let brk = sim_j.attempt_set_tumbler(3);
    assert_eq!(
        brk,
        LockpickActionOutcome::PickBroken {
            pick_consumed: true,
            tumblers_dropped: 1,
            remaining_picks: 4,
        }
    );

    // Record-decoded Fortify Security bonus (+40) + unbreakable pick never breaks or consumes picks!
    let p_no_bonus = auto_attempt_probability(OblivionLockTier::Hard, 20, 0, 50.0, &gmst);
    let p_with_bonus = auto_attempt_probability(OblivionLockTier::Hard, 20, 40, 50.0, &gmst);
    assert!(p_with_bonus > p_no_bonus);

    let unbreakable_bonus = LockpickEquipmentBonus {
        security_bonus: 40,
        unbreakable_pick: true,
    };
    let mut sim_sk = OblivionLockpickSim::new(OblivionLockTier::VeryHard, 20, 50, 0, unbreakable_bonus, 99);
    sim_sk.tumblers[0].phase = TumblerPhase::Rising;
    assert_eq!(
        sim_sk.attempt_set_tumbler(0),
        LockpickActionOutcome::PickBroken {
            pick_consumed: false,
            tumblers_dropped: 0,
            remaining_picks: 0,
        }
    );
    // Auto-attempt works even with 0 regular lockpicks when an unbreakable pick is held, and gives 1.5 XP even on fail.
    let aa = sim_sk.auto_attempt(&gmst);
    match aa {
        LockpickActionOutcome::AutoAttemptSucceeded { security_xp }
        | LockpickActionOutcome::AutoAttemptFailed { pick_consumed: false, security_xp, .. } => {
            approx(security_xp, 1.5, 1e-5);
        }
        other => panic!("unexpected unbreakable pick auto-attempt outcome: {other:?}"),
    }
}

#[test]
fn alchemy_enchanting_sigil_stones_diseases_and_vampirism() {
    let gmst = OblivionGmstTable::canonical_defaults();

    // 1. 4-Apparatus Alchemy Master Equations
    assert_eq!(visible_ingredient_effects(10), 1);
    assert_eq!(visible_ingredient_effects(25), 2);
    assert_eq!(visible_ingredient_effects(50), 3);
    assert_eq!(visible_ingredient_effects(75), 4);
    approx(effective_alchemy_skill(50, 50, false, &gmst), 50.0, 1e-5);
    approx(effective_alchemy_skill(50, 75, false, &gmst), 60.0, 1e-5);
    approx(effective_alchemy_skill(50, 50, true, &gmst), 65.0, 1e-5); // Frostcrag +15

    // Restore Health (base_cost = 10.0) at Alc 50, Luck 50:
    // Novice Mortar (0.1): M_eff = 52.5, gold = floor(52.5 * 0.45) = 23.
    let kit_nov = AlchemyApparatusKit {
        mortar: ApparatusTier::Novice,
        retort: None,
        alembic: None,
        calcinator: None,
    };
    let kit_full = AlchemyApparatusKit {
        mortar: ApparatusTier::Master,
        retort: Some(ApparatusTier::Master),
        alembic: Some(ApparatusTier::Expert),
        calcinator: Some(ApparatusTier::Master),
    };
    let re_health = [AlchemyEffectInput {
        base_cost: 10.0,
        is_positive: true,
        kind: AlchemyEffectKind::Standard,
    }];
    let p_nov = brew_oblivion_mixture(50, 50, false, &kit_nov, &re_health, &[0.1, 0.3], &gmst).unwrap();
    let p_full = brew_oblivion_mixture(100, 50, false, &kit_full, &re_health, &[0.1, 0.3], &gmst).unwrap();
    assert_eq!(p_nov.kind, BrewKind::Potion);
    assert_eq!(p_nov.gold_value, 23);
    assert!(!p_nov.is_stolen);
    approx(p_nov.weight, 0.2, 1e-5);
    approx(p_nov.alchemy_xp, 5.0, 1e-5);
    // Maxed Master kit (M_eff = 125, gold = floor(125 * 0.45) = 56): Calc+Retort uses 1.40*Calc + 0.5*Ret!
    assert_eq!(p_full.gold_value, 56);
    assert!(p_full.effects[0].magnitude > p_nov.effects[0].magnitude * 3);

    // Master 1-ingredient potion allowed only at 100 and grants 0 XP.
    assert!(brew_oblivion_mixture(99, 50, false, &kit_nov, &re_health, &[0.1], &gmst).is_none());
    let single = brew_oblivion_mixture(100, 50, false, &kit_nov, &re_health, &[0.1], &gmst).unwrap();
    approx(single.alchemy_xp, 0.0, 1e-5);

    // Documented vanilla Alembic quirk: boosts Calcinator-brewed Poisons by (1 + 0.35*Calc)^2,
    // while clamping negative side-effects on Potions to 1 with Expert Alembic (0.75)!
    let poison_eff = [AlchemyEffectInput {
        base_cost: 12.0,
        is_positive: false,
        kind: AlchemyEffectKind::Standard,
    }];
    let kit_calc_only = AlchemyApparatusKit {
        mortar: ApparatusTier::Master,
        retort: None,
        alembic: None,
        calcinator: Some(ApparatusTier::Master),
    };
    let kit_calc_alem = AlchemyApparatusKit {
        alembic: Some(ApparatusTier::Expert),
        ..kit_calc_only
    };
    let poi_no_alem = brew_oblivion_mixture(100, 50, false, &kit_calc_only, &poison_eff, &[0.1, 0.1], &gmst).unwrap();
    let poi_with_alem = brew_oblivion_mixture(100, 50, false, &kit_calc_alem, &poison_eff, &[0.1, 0.1], &gmst).unwrap();
    assert_eq!(poi_with_alem.kind, BrewKind::Poison);
    assert!(poi_with_alem.effects[0].magnitude > poi_no_alem.effects[0].magnitude);

    // Mixed Potion with negative side effect: Expert Alembic clamps negative effect to 1/1.
    let mixed = [re_health[0], poison_eff[0]];
    let mix_brew = brew_oblivion_mixture(100, 50, false, &kit_calc_alem, &mixed, &[0.1, 0.1], &gmst).unwrap();
    assert_eq!(mix_brew.kind, BrewKind::Potion);
    assert_eq!(mix_brew.effects[1].magnitude, 1);
    assert_eq!(mix_brew.effects[1].duration_secs, 1);

    // 4-Potion active cap.
    let mut potions = ActivePotionTracker::default();
    for _ in 0..4 {
        assert!(potions.drink_potion(30.0, &gmst));
    }
    assert!(!potions.drink_potion(30.0, &gmst));
    potions.tick(31.0);
    assert_eq!(potions.active_count(), 0);
    assert!(potions.drink_potion(30.0, &gmst));

    // 2. Enchanting Altar & Soul Gem precedence
    assert_eq!(SoulGemTier::Petty.charge_capacity(&gmst), 150);
    assert_eq!(SoulGemTier::Lesser.charge_capacity(&gmst), 300);
    assert_eq!(SoulGemTier::Common.charge_capacity(&gmst), 800);
    assert_eq!(SoulGemTier::Greater.charge_capacity(&gmst), 1200);
    assert_eq!(SoulGemTier::Grand.charge_capacity(&gmst), 1600);

    // Black Soul Gem fills BEFORE Azura's Star for creature souls!
    assert_eq!(
        select_soul_gem_for_trap(&[SoulGemTier::AzurasStar, SoulGemTier::Black], 1600, false, &gmst),
        Some(SoulGemTier::Black)
    );
    // Humanoid (black) soul cannot fill Azura's Star or white Grand gem.
    assert_eq!(
        select_soul_gem_for_trap(&[SoulGemTier::Grand, SoulGemTier::AzurasStar], 1600, true, &gmst),
        None
    );

    // Grand Soul Apparel worked examples (UESP 02 §6.1):
    // Water Breathing (no mag -> offset 5 * barter 400 = 2000g) & Night-Eye (5 * 20 = 100g).
    let wb = enchant_apparel_constant_effect(0.6, 1.0, 400.0, false, SoulGemTier::Petty, &gmst);
    assert_eq!(wb.magnitude, 5);
    assert_eq!(wb.gold_cost, 2000);
    assert_eq!(wb.resulting_condition_pct, 100);
    assert!(!wb.is_stolen);
    let ne = enchant_apparel_constant_effect(22.0, 1.0, 20.0, false, SoulGemTier::Grand, &gmst);
    assert_eq!(ne.gold_cost, 100);
    // Chameleon Grand: 20% / 1300g (ce_factor = (20-5)/5/0.63 = 3/0.63, barter = 65).
    let cham = enchant_apparel_constant_effect(0.63, 3.0 / 0.63, 65.0, true, SoulGemTier::Grand, &gmst);
    assert_eq!(cham.magnitude, 20);
    assert_eq!(cham.gold_cost, 1300);

    // Weapon 85 strike cap -> 1600 / 85 = 18 uses; 86 rejected!
    let weap = enchant_weapon_on_strike(&[50.0, 35.0], SoulGemTier::Grand, &gmst).unwrap();
    assert_eq!(weap.uses, 18);
    assert_eq!(weap.resulting_condition_pct, 100);
    assert!(!weap.is_stolen);
    assert!(matches!(
        enchant_weapon_on_strike(&[50.0, 36.0], SoulGemTier::Grand, &gmst),
        Err(WeaponEnchantError::ExceedsMaxStrikeCost { .. })
    ));

    // 3. Sigil Stones 5-tier scaling (Lv 1/5/9/13/17+)
    assert_eq!(SigilStoneTier::for_player_level(1), SigilStoneTier::Descendent);
    assert_eq!(SigilStoneTier::for_player_level(4), SigilStoneTier::Descendent);
    assert_eq!(SigilStoneTier::for_player_level(5), SigilStoneTier::Subjacent);
    assert_eq!(SigilStoneTier::for_player_level(9), SigilStoneTier::Latent);
    assert_eq!(SigilStoneTier::for_player_level(13), SigilStoneTier::Ascendent);
    assert_eq!(SigilStoneTier::for_player_level(17), SigilStoneTier::Transcendent);
    assert_eq!(SigilStoneTier::Transcendent.fortify_magicka_apparel(), 50);
    assert_eq!(SigilStoneTier::Transcendent.elemental_shield_apparel(), 25);
    assert_eq!(SigilStoneTier::Transcendent.shield_apparel(), 20);
    assert_eq!(SigilStoneTier::Transcendent.chameleon_apparel(), 30);
    assert_eq!(SigilStoneTier::Transcendent.feather_apparel(), 125);
    assert_eq!(SigilStoneTier::Transcendent.resist_magic_apparel(), 20);
    assert_eq!(SigilStoneTier::Transcendent.spell_absorption_apparel(), 15);
    assert_eq!(SigilStoneTier::Transcendent.fortify_health_apparel(), 30);

    // 4. Record-driven Diseases, Vampirism & Security Equipment Bonus (synthetic TES4 plugin)
    let make_spit = |spell_type: u32, flags: u32| {
        let mut d = Vec::with_capacity(16);
        d.extend_from_slice(&spell_type.to_le_bytes());
        d.extend_from_slice(&0u32.to_le_bytes());
        d.extend_from_slice(&0u32.to_le_bytes());
        d.extend_from_slice(&flags.to_le_bytes());
        d
    };
    let make_efit = |sig: &[u8; 4], mag: u32, av: i32| {
        let mut d = Vec::with_capacity(24);
        d.extend_from_slice(sig);
        d.extend_from_slice(&mag.to_le_bytes());
        d.extend_from_slice(&0u32.to_le_bytes());
        d.extend_from_slice(&0u32.to_le_bytes());
        d.extend_from_slice(&0u32.to_le_bytes());
        d.extend_from_slice(&av.to_le_bytes());
        d
    };
    let mut spels = Vec::new();
    // Auto-calc disease (flags=0 -> bypasses 100% Resist Disease)
    spels.extend_from_slice(&rec20(
        b"SPEL",
        0x0000_7001,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"FULL", b"SynthAutoCalcDisease\0"),
            sub(b"SPIT", &make_spit(1, 0)),
            sub(b"EFIT", &make_efit(b"DRFA", 5, -1)),
        ]),
    ));
    // Non-auto-calc disease (flags=1 -> blocked by 100% Resist Disease)
    spels.extend_from_slice(&rec20(
        b"SPEL",
        0x0000_7002,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"FULL", b"SynthResistibleDisease\0"),
            sub(b"SPIT", &make_spit(1, 1)),
            sub(b"EFIT", &make_efit(b"DRAT", 5, OblivionAttribute::Agility.index() as i32)),
        ]),
    ));
    // Vampirism stage Ability with VAMP + SUDG=8 + FOAT Strength +20 + FOSK Sneak +20
    spels.extend_from_slice(&rec20(
        b"SPEL",
        0x0000_7003,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"FULL", b"SynthVampStage4\0"),
            sub(b"SPIT", &make_spit(4, 0)),
            sub(b"EFIT", &make_efit(b"VAMP", 100, -1)),
            sub(b"EFIT", &make_efit(b"FOAT", 20, OblivionAttribute::Strength.index() as i32)),
            sub(b"EFIT", &make_efit(b"FOSK", 20, i32::from(OblivionSkill::Sneak.as_av()))),
            sub(b"EFIT", &make_efit(b"SUDG", 8, -1)),
        ]),
    ));
    // Fortify Security +40 Ability (generic replacement for hardcoded Skeleton Key bonus)
    spels.extend_from_slice(&rec20(
        b"SPEL",
        0x0000_7004,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"SPIT", &make_spit(4, 0)),
            sub(b"EFIT", &make_efit(b"FOSK", 40, i32::from(OblivionSkill::Security.as_av()))),
        ]),
    ));
    let mut hedr = Vec::new();
    hedr.extend_from_slice(&1.0f32.to_le_bytes());
    hedr.extend_from_slice(&4i32.to_le_bytes());
    hedr.extend_from_slice(&0x800u32.to_le_bytes());
    let mut synth_bytes = rec20(b"TES4", 0, &fnv_esm::raw::write_subrecords(&[sub(b"HEDR", &hedr)]));
    synth_bytes.extend_from_slice(&grp20(b"SPEL", &spels));
    let synth_plugin = Plugin::parse(&synth_bytes, "SynthEconParity.esm".into()).expect("parse synth");
    let synth_lo = LoadOrder::new(std::slice::from_ref(&synth_plugin)).expect("synth lo");

    let all_diseases = load_disease_spells(&synth_lo);
    assert_eq!(all_diseases.len(), 2);
    let d_bypass = decode_disease_spell(&synth_lo, FormId(0x0000_7001)).expect("bypass disease");
    let d_normal = decode_disease_spell(&synth_lo, FormId(0x0000_7002)).expect("normal disease");
    assert!(d_bypass.bypasses_resist_disease);
    assert!(!d_normal.bypasses_resist_disease);
    approx(d_bypass.contraction_chance(0.15, 100.0, 0.0), 0.15, 1e-6);
    approx(d_normal.contraction_chance(0.15, 100.0, 0.0), 0.0, 1e-6);

    let eq = resolve_lockpick_equipment_bonus(&synth_lo, &[FormId(0x0000_7004)], &[], true);
    assert_eq!(eq.security_bonus, 40);
    assert!(eq.unbreakable_pick);

    // 5. Vampirism Stages 1-4 (25/50/75/100) + record-decoded SUDG diurnal sun damage
    assert_eq!(VampirismStage::from_hours_unfed(0), VampirismStage::Stage1);
    assert_eq!(VampirismStage::from_hours_unfed(24), VampirismStage::Stage2);
    assert_eq!(VampirismStage::from_hours_unfed(48), VampirismStage::Stage3);
    assert_eq!(VampirismStage::from_hours_unfed(72), VampirismStage::Stage4);

    let vamp = decode_vampirism_spell(&synth_lo, FormId(0x0000_7003)).expect("vamp spell");
    assert_eq!(vamp.attribute_bonuses, vec![(OblivionAttribute::Strength, 20)]);
    assert_eq!(vamp.skill_bonuses, vec![(OblivionSkill::Sneak, 20)]);
    approx(vamp.base_sun_damage_per_sec, 8.0, 1e-5);
    // Stage 4 midday sun damage = 8.0 * 2.0 = 16.0 HP/s; 0 indoors / night / Oblivion gate.
    approx(vampirism_sun_damage_per_sec(vamp.base_sun_damage_per_sec, 13.0, true, false, false, false, &gmst), 16.0, 1e-4);
    approx(vampirism_sun_damage_per_sec(vamp.base_sun_damage_per_sec, 13.0, false, false, false, false, &gmst), 0.0, 1e-4);
    approx(vampirism_sun_damage_per_sec(vamp.base_sun_damage_per_sec, 13.0, true, true, false, false, &gmst), 0.0, 1e-4);
    approx(vampirism_sun_damage_per_sec(vamp.base_sun_damage_per_sec, 22.0, true, false, false, false, &gmst), 0.0, 1e-4);
    approx(vampirism_sun_damage_per_sec(0.0, 13.0, true, false, false, false, &gmst), 0.0, 1e-4);
    assert!(VampirismStage::Stage4.refuses_dialogue(99));
    assert!(!VampirismStage::Stage4.refuses_dialogue(100));
    assert!(VampirismStage::Stage4.guards_refuse_yield());
    assert!(!VampirismStage::Stage3.guards_refuse_yield());
}

#[test]
fn oblivion_esm_live_gmst_and_crafting_disease_verification() {
    let Ok(env_root) = std::env::var("NVF_OBLIVION_DATA") else {
        eprintln!("skipping: NVF_OBLIVION_DATA not set");
        return;
    };
    let data_dir = find_data_dir(Path::new(&env_root));
    let esm_path = data_dir.join("Oblivion.esm");
    let base = Plugin::open(&esm_path).expect("open Oblivion.esm");
    let lo = LoadOrder::new(std::slice::from_ref(&base)).expect("Oblivion.esm LoadOrder");

    // 1. Load live GMST overrides with 0 panics and verify canonical Oblivion values.
    let gmsts = OblivionGmstTable::load_from_load_order(&lo).expect("TES4 GMST table");
    assert!(gmsts.override_count() >= 300, "expected >= 300 GMST overrides in Oblivion.esm, got {}", gmsts.override_count());
    approx(gmsts.get_float("fSneakBaseValue").unwrap(), -25.0, 1e-5);
    approx(gmsts.get_float("fTrainingCostMult").unwrap(), 10.0, 1e-5);
    approx(gmsts.get_float("fPotionGoldValueMult").unwrap(), 0.45, 1e-5);
    approx(gmsts.get_float("fMagicSpellLevelMasterMin").unwrap(), 399.5, 1e-5);
    assert_eq!(gmsts.get_int("iSoulLevelValueGrand"), Some(1600));
    assert_eq!(gmsts.get_int("iPerkExtraBarterGoldMaster"), Some(500));

    // 2. Empirical record census across INGR, SGST, APPA, ALCH, SPEL & Diseases.
    let mut ingr_count = 0usize;
    let mut sgst_count = 0usize;
    let mut appa_count = 0usize;
    let mut alch_count = 0usize;
    let mut spel_count = 0usize;
    let mut appa_types = [0usize; 4];
    let mut esm_diseases: BTreeMap<u32, (String, bool)> = BTreeMap::new();

    for (&gid, defs) in &lo.index {
        let Some(last) = defs.last() else { continue };
        let rec = lo.records[last.plugin as usize][last.ordinal as usize];
        match &rec.header.sig {
            b"INGR" => ingr_count += 1,
            b"SGST" => sgst_count += 1,
            b"APPA" => {
                appa_count += 1;
                let subs = rec.subrecords().expect("APPA subrecords");
                if let Some(data_sub) = subs.iter().find(|s| &s.sig == b"DATA" && s.data.len() >= 13) {
                    let atype = data_sub.data[0] as usize;
                    let qual = f32::from_le_bytes([
                        data_sub.data[9],
                        data_sub.data[10],
                        data_sub.data[11],
                        data_sub.data[12],
                    ]);
                    if atype < 4 {
                        appa_types[atype] += 1;
                    }
                    let tier = ApparatusTier::from_esm_quality(qual);
                    assert!(tier.strength() >= 0.10 && tier.strength() <= 1.00);
                }
            }
            b"ALCH" => alch_count += 1,
            b"SPEL" => {
                spel_count += 1;
                let subs = rec.subrecords().expect("SPEL subrecords");
                let mut edid = String::new();
                let mut is_disease = false;
                let mut bypasses_resist = false;
                for s in &subs {
                    if &s.sig == b"EDID" {
                        let raw = s.data.split(|&b| b == 0).next().unwrap_or(&[]);
                        edid = String::from_utf8_lossy(raw).into_owned();
                    } else if &s.sig == b"SPIT" && s.data.len() >= 16 {
                        let stype = u32::from_le_bytes([s.data[0], s.data[1], s.data[2], s.data[3]]);
                        let flags = u32::from_le_bytes([s.data[12], s.data[13], s.data[14], s.data[15]]);
                        if stype == 1 {
                            is_disease = true;
                            bypasses_resist = (flags & 1) == 0;
                        }
                    }
                }
                if is_disease {
                    esm_diseases.insert(gid, (edid, bypasses_resist));
                }
            }
            _ => {}
        }
    }

    assert!(ingr_count >= 173, "expected >= 173 INGR, got {ingr_count}");
    assert_eq!(sgst_count, 150, "expected 150 SGST (5 tiers x 30), got {sgst_count}");
    assert_eq!(appa_count, 23, "expected 23 APPA records, got {appa_count}");
    assert!(appa_types.iter().all(|&c| c >= 5), "expected >= 5 of each apparatus type, got {appa_types:?}");
    assert!(alch_count >= 250, "expected >= 250 ALCH, got {alch_count}");
    assert!(spel_count >= 1100, "expected >= 1100 SPEL, got {spel_count}");

    // Verify record-driven disease decoder decodes live Oblivion.esm Disease records cleanly!
    let loaded_diseases = load_disease_spells(&lo);
    assert!(
        loaded_diseases.len() >= 25,
        "expected >= 25 Disease SPEL records in Oblivion.esm, got {}",
        loaded_diseases.len()
    );
    for d in &loaded_diseases {
        let (_, bypasses) = esm_diseases
            .get(&d.form_id.0)
            .unwrap_or_else(|| panic!("decoded disease 0x{:08X} missing from census", d.form_id.0));
        assert_eq!(d.bypasses_resist_disease, *bypasses);
    }

    println!(
        "OBLIVION_GMST_ECONOMY_PARITY_OK gmst_overrides={} ingr={} sgst={} appa={} alch={} spel={} esm_diseases={}",
        gmsts.override_count(),
        ingr_count,
        sgst_count,
        appa_count,
        alch_count,
        spel_count,
        esm_diseases.len()
    );
}
