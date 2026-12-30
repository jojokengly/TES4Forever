//! Generic record-driven controls for GMST defaults, level-up messages,
//! economy/social decoders, and origin profiles:
//! - Separated missing GMSTs vs tagged engine defaults vs winning load-order overrides
//!   exercised through downstream economy/lockpicking/stealth/vampirism consumers
//! - Record-driven disease, vampirism, lockpick security bonus, and RACE/BSGN origin profiles
//! - Single parameterized level-up notification preferring winning loaded GMST text

use fnv_esm::raw::Subrecord;
use fnv_esm::{LoadOrder, Plugin};
use fnv_oblivion::economy_social::{
    auto_attempt_probability, decode_disease_spell, decode_vampirism_spell, load_disease_spells,
    merchant_can_buy_item, resolve_lockpick_equipment_bonus, vampirism_sun_damage_per_sec,
    DiseaseEffect, MerchantItemCategory, MerchantRefusalReason, OblivionLockTier,
    OblivionLockpickSim,
};
use fnv_oblivion::gmst::{GmstDefaultOrigin, GmstLookup, GmstValue, OblivionGmstTable};
use fnv_oblivion::living_world::{
    level_up_lore_quote, resolve_level_up_message, SleepLevelUpSession,
};
use fnv_oblivion::magic::{
    resolve_origin_profile_from_load_order, BirthsignKind, BirthsignProfile, OblivionMagicState,
    PlayableRace, RacialProfile,
};
use fnv_oblivion::rpg::{OblivionAttribute, OblivionCharacterState, OblivionSkill};
use fnv_sim::FormId;

fn sub(sig: &[u8; 4], data: &[u8]) -> Subrecord {
    Subrecord {
        sig: *sig,
        data: data.to_vec(),
        extended: false,
    }
}

fn rec20(sig: &[u8; 4], form_id: u32, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(20 + payload.len());
    out.extend_from_slice(sig);
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&form_id.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(payload);
    out
}

fn grp20(label: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(20 + body.len());
    out.extend_from_slice(b"GRUP");
    out.extend_from_slice(&((20 + body.len()) as u32).to_le_bytes());
    out.extend_from_slice(label);
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(body);
    out
}

fn spit(spell_type: u32, flags: u32) -> Vec<u8> {
    let mut d = Vec::with_capacity(16);
    d.extend_from_slice(&spell_type.to_le_bytes());
    d.extend_from_slice(&0u32.to_le_bytes());
    d.extend_from_slice(&0u32.to_le_bytes());
    d.extend_from_slice(&flags.to_le_bytes());
    d
}

fn enit(ench_type: u32) -> Vec<u8> {
    let mut d = Vec::with_capacity(16);
    d.extend_from_slice(&ench_type.to_le_bytes());
    d.extend_from_slice(&100u32.to_le_bytes());
    d.extend_from_slice(&10u32.to_le_bytes());
    d.extend_from_slice(&0u32.to_le_bytes());
    d
}

fn efit(sig: &[u8; 4], magnitude: u32, duration: u32, av: i32) -> Vec<u8> {
    let mut d = Vec::with_capacity(24);
    d.extend_from_slice(sig);
    d.extend_from_slice(&magnitude.to_le_bytes());
    d.extend_from_slice(&0u32.to_le_bytes());
    d.extend_from_slice(&duration.to_le_bytes());
    d.extend_from_slice(&0u32.to_le_bytes());
    d.extend_from_slice(&av.to_le_bytes());
    d
}

fn synthetic_tes4_plugin(
    name: &str,
    masters: &[&str],
    groups: &[(&[u8; 4], Vec<u8>)],
) -> Plugin {
    let mut hedr = Vec::new();
    hedr.extend_from_slice(&1.0f32.to_le_bytes());
    hedr.extend_from_slice(&(groups.len() as i32).to_le_bytes());
    hedr.extend_from_slice(&0x800u32.to_le_bytes());
    let mut hdr_subs = vec![sub(b"HEDR", &hedr)];
    for m in masters {
        let mut z = m.as_bytes().to_vec();
        z.push(0);
        hdr_subs.push(sub(b"MAST", &z));
        hdr_subs.push(sub(b"DATA", &0u64.to_le_bytes()));
    }
    let mut file = rec20(b"TES4", 0, &fnv_esm::raw::write_subrecords(&hdr_subs));
    for (label, body) in groups {
        file.extend_from_slice(&grp20(label, body));
    }
    Plugin::parse(&file, name.into()).expect("parse synthetic TES4 plugin")
}

fn gmst_float_rec(fid: u32, edid: &str, val: f32) -> Vec<u8> {
    let mut ez = edid.as_bytes().to_vec();
    ez.push(0);
    rec20(
        b"GMST",
        fid,
        &fnv_esm::raw::write_subrecords(&[sub(b"EDID", &ez), sub(b"DATA", &val.to_le_bytes())]),
    )
}

fn gmst_int_rec(fid: u32, edid: &str, val: i32) -> Vec<u8> {
    let mut ez = edid.as_bytes().to_vec();
    ez.push(0);
    rec20(
        b"GMST",
        fid,
        &fnv_esm::raw::write_subrecords(&[sub(b"EDID", &ez), sub(b"DATA", &val.to_le_bytes())]),
    )
}

fn gmst_str_rec(fid: u32, edid: &str, val: &str) -> Vec<u8> {
    let mut ez = edid.as_bytes().to_vec();
    ez.push(0);
    let mut vz = val.as_bytes().to_vec();
    vz.push(0);
    rec20(
        b"GMST",
        fid,
        &fnv_esm::raw::write_subrecords(&[sub(b"EDID", &ez), sub(b"DATA", &vz)]),
    )
}

#[test]
fn level_up_notification_is_parameterized_and_prefers_loaded_gmst_text() {
    // Single parameterized fallback notification for any level (Finding 15).
    let mut seen = std::collections::BTreeSet::new();
    for lvl in 1..=25 {
        let text = level_up_lore_quote(lvl);
        assert_eq!(text, format!("Level {lvl} reached."));
        assert!(seen.insert(text));
    }

    // Winning loaded GMST text overrides the parameterized fallback.
    let mut gmsts = Vec::new();
    gmsts.extend_from_slice(&gmst_str_rec(0x0000_1001, "sLevelUp4", "Custom level 4 record text."));
    gmsts.extend_from_slice(&gmst_str_rec(0x0000_1002, "sLevelDefault", "Custom default level text."));
    let plugin = synthetic_tes4_plugin("LvlMsg.esm", &[], &[(b"GMST", gmsts)]);
    let lo = LoadOrder::new(std::slice::from_ref(&plugin)).expect("lo");
    let table = OblivionGmstTable::load_from_load_order(&lo).expect("gmst");

    assert_eq!(
        resolve_level_up_message(4, Some(&table)),
        "Custom level 4 record text."
    );
    assert_eq!(
        resolve_level_up_message(9, Some(&table)),
        "Custom default level text."
    );
    assert_eq!(resolve_level_up_message(9, None), "Level 9 reached.");

    let mut st = OblivionCharacterState {
        major_skill_ups_since_level: 10,
        ..Default::default()
    };
    let session = SleepLevelUpSession::begin_sleep_with_gmst(&mut st, true, false, 1, Some(&table))
        .expect("sleep session");
    assert_eq!(session.quote, "Custom default level text.");
}

#[test]
fn gmst_table_separates_loaded_defaults_and_missing_and_drives_downstream_consumers() {
    // 1. Deterministic load-order override regardless of FormID sort order.
    for (base_fid, patch_fid) in [
        (0x0000_9999u32, 0x0000_0100u32),
        (0x0000_0100u32, 0x0000_9999u32),
    ] {
        let p0 = synthetic_tes4_plugin(
            "Base.esm",
            &[],
            &[(b"GMST", gmst_float_rec(base_fid, "fDamageWeaponMult", 0.5))],
        );
        let p1 = synthetic_tes4_plugin(
            "Patch.esp",
            &["Base.esm"],
            &[(b"GMST", gmst_float_rec(patch_fid, "fDamageWeaponMult", 3.25))],
        );
        let plugins = [p0, p1];
        let lo = LoadOrder::new(&plugins).expect("lo");
        let table = OblivionGmstTable::load_from_load_order(&lo).expect("gmst");
        assert_eq!(table.lookup("fDamageWeaponMult"), GmstLookup::Loaded(GmstValue::Float(3.25)));
        assert_eq!(table.get_loaded_float("fDamageWeaponMult"), Some(3.25));

        // Individually justified documented engine default reports EngineDefault { Documented },
        // while get_loaded is None.
        assert_eq!(table.get_loaded("fMaxArmorRating"), None);
        assert!(matches!(
            table.lookup("fMaxArmorRating"),
            GmstLookup::EngineDefault {
                origin: GmstDefaultOrigin::Documented,
                ..
            }
        ));

        // Unloaded settings outside ENGINE_GMST_DEFAULTS report Missing (no bulk wiki dump).
        assert_eq!(table.get_loaded("fSneakMaxDistance"), None);
        assert_eq!(table.lookup("fSneakMaxDistance"), GmstLookup::Missing);

        // Unknown GMST is explicitly Missing.
        assert_eq!(table.lookup("fNonExistentCustomSetting"), GmstLookup::Missing);

        // Loaded-only table keeps even documented defaults strictly Missing when unloaded.
        let strict = OblivionGmstTable::load_loaded_only_from_load_order(&lo).expect("strict");
        assert_eq!(strict.get_float("fDamageWeaponMult"), Some(3.25));
        assert_eq!(strict.lookup("fMaxArmorRating"), GmstLookup::Missing);
        assert_eq!(strict.get("fMaxArmorRating"), None);
    }

    // 2. Downstream consumers obey live loaded GMST overrides.
    let mut gmsts = Vec::new();
    gmsts.extend_from_slice(&gmst_int_rec(0x0000_2001, "iLowResponsiblityLevel", 60));
    gmsts.extend_from_slice(&gmst_float_rec(0x0000_2002, "fLockPickAutoBase", 100.0));
    gmsts.extend_from_slice(&gmst_float_rec(0x0000_2003, "fMagicSunDamageBaseDamage", 2.5));
    gmsts.extend_from_slice(&gmst_float_rec(0x0000_2004, "fSneakMaxDistance", 2222.0));
    let plugin = synthetic_tes4_plugin("Consumers.esm", &[], &[(b"GMST", gmsts)]);
    let lo = LoadOrder::new(std::slice::from_ref(&plugin)).expect("lo");
    let table = OblivionGmstTable::load_from_load_order(&lo).expect("gmst");

    // Merchant fence threshold obeys overridden iLowResponsiblityLevel = 60.
    assert!(merchant_can_buy_item(
        MerchantItemCategory::Weapons,
        true,
        55,
        &[MerchantItemCategory::Weapons],
        25,
        &table
    )
    .is_ok());
    assert_eq!(
        merchant_can_buy_item(
            MerchantItemCategory::Weapons,
            true,
            60,
            &[MerchantItemCategory::Weapons],
            25,
            &table
        ),
        Err(MerchantRefusalReason::StolenItemLawfulMerchant)
    );

    // Lockpick auto-attempt obeys overridden fLockPickAutoBase = 100.0.
    assert_eq!(
        auto_attempt_probability(OblivionLockTier::VeryHard, 10, 0, 50.0, &table),
        1.0
    );

    // Sun damage obeys overridden fMagicSunDamageBaseDamage = 2.5 (base 4 * midday 2.0 * 2.5 = 20).
    let sun = vampirism_sun_damage_per_sec(4.0, 13.0, true, false, false, false, &table);
    assert!((sun - 20.0).abs() < 1e-4);

    // Stealth view obeys overridden fSneakMaxDistance = 2222.0.
    assert!((table.stealth_gmsts().max_distance - 2222.0).abs() < 1e-4);
}

#[test]
fn economy_social_decodes_diseases_vampirism_and_lockpick_bonus_from_records() {
    // Disease 1: Auto-Calc enabled (flags=0 -> bypasses Resist Disease).
    // Disease 2: No Auto-Calc (flags=1 -> respects Resist Disease).
    // Vampirism stage SPEL: FOAT Strength +15, FOSK Sneak +15, WKFI 40, RSNW 15, RSDI 100, RSPA 100, SUDG 4.
    // Security Ability SPEL: FOSK Security (av=28) +25.
    // Security Ring ARMO -> Apparel ENCH: FOSK Security (av=28) +15.
    let mut spels = Vec::new();
    spels.extend_from_slice(&rec20(
        b"SPEL",
        0x0000_3101,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"FULL", b"SynthBypassFever\0"),
            sub(b"SPIT", &spit(1, 0)), // Disease, Auto-Calc -> bypasses 100% resist
            sub(b"EFIT", &efit(b"DRFA", 5, 0, -1)),
        ]),
    ));
    spels.extend_from_slice(&rec20(
        b"SPEL",
        0x0000_3102,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"FULL", b"SynthNormalAilment\0"),
            sub(b"SPIT", &spit(1, 1)), // Disease, No Auto-Calc -> resistible
            sub(b"EFIT", &efit(b"DRAT", 10, 0, OblivionAttribute::Strength.index() as i32)),
        ]),
    ));
    spels.extend_from_slice(&rec20(
        b"SPEL",
        0x0000_3103,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"FULL", b"SynthVampStage\0"),
            sub(b"SPIT", &spit(4, 0)),
            sub(b"EFIT", &efit(b"VAMP", 50, 0, -1)),
            sub(b"EFIT", &efit(b"FOAT", 15, 0, OblivionAttribute::Strength.index() as i32)),
            sub(b"EFIT", &efit(b"FOSK", 15, 0, i32::from(OblivionSkill::Sneak.as_av()))),
            sub(b"EFIT", &efit(b"WKFI", 40, 0, -1)),
            sub(b"EFIT", &efit(b"RSNW", 15, 0, -1)),
            sub(b"EFIT", &efit(b"RSDI", 100, 0, -1)),
            sub(b"EFIT", &efit(b"RSPA", 100, 0, -1)),
            sub(b"EFIT", &efit(b"SUDG", 4, 0, -1)),
        ]),
    ));
    // Negative control: ordinary Ability SPEL carrying FOAT/WKFI/RSNW but NO `VAMP` EFIT.
    spels.extend_from_slice(&rec20(
        b"SPEL",
        0x0000_3105,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"FULL", b"SynthOrdinaryBlessing\0"),
            sub(b"SPIT", &spit(4, 0)),
            sub(b"EFIT", &efit(b"FOAT", 15, 0, OblivionAttribute::Strength.index() as i32)),
            sub(b"EFIT", &efit(b"WKFI", 40, 0, -1)),
            sub(b"EFIT", &efit(b"RSNW", 15, 0, -1)),
        ]),
    ));
    spels.extend_from_slice(&rec20(
        b"SPEL",
        0x0000_3104,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"SPIT", &spit(4, 0)), // Ability
            sub(b"EFIT", &efit(b"FOSK", 25, 0, i32::from(OblivionSkill::Security.as_av()))),
        ]),
    ));
    let ench = rec20(
        b"ENCH",
        0x0000_3201,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"ENIT", &enit(3)), // Apparel
            sub(b"EFIT", &efit(b"FOSK", 15, 0, i32::from(OblivionSkill::Security.as_av()))),
        ]),
    );
    let armo = rec20(
        b"ARMO",
        0x0000_3301,
        &fnv_esm::raw::write_subrecords(&[sub(b"ENAM", &0x0000_3201u32.to_le_bytes())]),
    );
    let plugin = synthetic_tes4_plugin(
        "SynthEcon.esm",
        &[],
        &[(b"SPEL", spels), (b"ENCH", ench), (b"ARMO", armo)],
    );
    let lo = LoadOrder::new(std::slice::from_ref(&plugin)).expect("lo");

    // 1. Disease decoding & Auto-Calc bypass vs normal resist.
    let all_diseases = load_disease_spells(&lo);
    assert_eq!(all_diseases.len(), 2);
    let d1 = decode_disease_spell(&lo, FormId(0x0000_3101)).expect("d1");
    assert_eq!(d1.name, "SynthBypassFever");
    assert!(d1.bypasses_resist_disease);
    assert_eq!(d1.effects, vec![DiseaseEffect::DrainFatigue { magnitude: 5 }]);
    assert!((d1.contraction_chance(0.2, 100.0, 0.0) - 0.2).abs() < 1e-4);

    let d2 = decode_disease_spell(&lo, FormId(0x0000_3102)).expect("d2");
    assert!(!d2.bypasses_resist_disease);
    assert!((d2.contraction_chance(0.2, 100.0, 0.0) - 0.0).abs() < 1e-4);

    // 2. Vampirism decoding & sun damage + negative control for unrelated ordinary SPEL.
    assert!(
        decode_vampirism_spell(&lo, FormId(0x0000_3105)).is_none(),
        "ordinary Ability SPEL without VAMP EFIT must not decode as vampirism"
    );
    assert!(
        decode_vampirism_spell(&lo, FormId(0x0000_3101)).is_none(),
        "disease SPEL without VAMP EFIT must not decode as vampirism"
    );
    let vamp = decode_vampirism_spell(&lo, FormId(0x0000_3103)).expect("vamp");
    assert_eq!(vamp.attribute_bonuses, vec![(OblivionAttribute::Strength, 15)]);
    assert_eq!(vamp.skill_bonuses, vec![(OblivionSkill::Sneak, 15)]);
    assert_eq!(vamp.weakness_to_fire, 40);
    assert_eq!(vamp.resist_normal_weapons, 15);
    assert_eq!(vamp.base_sun_damage_per_sec, 4.0);
    let gmst = OblivionGmstTable::canonical_defaults();
    assert!(
        (vampirism_sun_damage_per_sec(vamp.base_sun_damage_per_sec, 13.0, true, false, false, false, &gmst)
            - 8.0)
            .abs()
            < 1e-4
    );
    assert_eq!(
        vampirism_sun_damage_per_sec(vamp.base_sun_damage_per_sec, 23.0, true, false, false, false, &gmst),
        0.0
    );

    // 3. Record-driven Fortify Security bonus (+25 ability + +15 ring = +40) into lockpick sim.
    let eq = resolve_lockpick_equipment_bonus(
        &lo,
        &[FormId(0x0000_3104)],
        &[FormId(0x0000_3301)],
        true,
    );
    assert_eq!(eq.security_bonus, 40);
    assert!(eq.unbreakable_pick);
    let sim = OblivionLockpickSim::new(OblivionLockTier::Average, 30, 50, 0, eq, 42);
    assert!((sim.effective_security(&gmst) - 70.0).abs() < 1e-4);
}

#[test]
fn origin_profiles_resolve_from_loaded_race_and_bsgn_records_with_overrides() {
    // Retired hardcoded profiles return neutral empty defaults (Finding 14).
    assert_eq!(PlayableRace::Breton.profile(), RacialProfile::EMPTY);
    assert_eq!(BirthsignKind::Atronach.profile(), BirthsignProfile::EMPTY);

    let mut spels = Vec::new();
    spels.extend_from_slice(&rec20(
        b"SPEL",
        0x0000_4101,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"SPIT", &spit(4, 0)),
            sub(b"EFIT", &efit(b"FOMM", 75, 0, -1)),
            sub(b"EFIT", &efit(b"RSFI", 60, 0, -1)),
            sub(b"EFIT", &efit(b"WABR", 0, 0, -1)),
        ]),
    ));
    spels.extend_from_slice(&rec20(
        b"SPEL",
        0x0000_4102,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"SPIT", &spit(4, 0)),
            sub(b"EFIT", &efit(b"ABSP", 40, 0, -1)),
            sub(b"EFIT", &efit(b"STMA", 0, 0, -1)),
            sub(b"EFIT", &efit(b"FOAT", 12, 0, OblivionAttribute::Speed.index() as i32)),
        ]),
    ));
    let race = rec20(
        b"RACE",
        0x0000_4201,
        &fnv_esm::raw::write_subrecords(&[sub(b"SPLO", &0x0000_4101u32.to_le_bytes())]),
    );
    let bsgn = rec20(
        b"BSGN",
        0x0000_4301,
        &fnv_esm::raw::write_subrecords(&[sub(b"SPLO", &0x0000_4102u32.to_le_bytes())]),
    );
    let p0 = synthetic_tes4_plugin(
        "OriginBase.esm",
        &[],
        &[(b"SPEL", spels), (b"RACE", race), (b"BSGN", bsgn)],
    );
    // Override spell 0x4101 in a later plugin to verify load-order override propagation.
    let p1 = synthetic_tes4_plugin(
        "OriginPatch.esp",
        &["OriginBase.esm"],
        &[(
            b"SPEL",
            rec20(
                b"SPEL",
                0x0000_4101,
                &fnv_esm::raw::write_subrecords(&[
                    sub(b"SPIT", &spit(4, 0)),
                    sub(b"EFIT", &efit(b"FOMM", 125, 0, -1)),
                    sub(b"EFIT", &efit(b"RSFI", 80, 0, -1)),
                    sub(b"EFIT", &efit(b"WABR", 0, 0, -1)),
                ]),
            ),
        )],
    );
    let plugins = [p0, p1];
    let lo = LoadOrder::new(&plugins).expect("lo");

    let race_prof = resolve_origin_profile_from_load_order(&lo, FormId(0x0000_4201)).expect("race");
    assert_eq!(race_prof.magicka_bonus, 125.0);
    assert_eq!(race_prof.resist_fire, 80.0);
    assert!(race_prof.water_breathing);

    let mut ch = OblivionCharacterState::default();
    let spd_before = ch.attribute(OblivionAttribute::Speed);
    let mut ms = OblivionMagicState::default();
    ms.apply_origin_from_load_order(
        &mut ch,
        &lo,
        Some(FormId(0x0000_4201)),
        Some(FormId(0x0000_4301)),
    );
    assert_eq!(ch.magicka_bonus, 125.0);
    assert_eq!(ms.resists.fire, 80.0);
    assert_eq!(ms.resists.spell_absorb, 40.0);
    assert!(ms.water_breathing);
    assert!(ms.stunted_magicka);
    assert_eq!(ch.attribute(OblivionAttribute::Speed), spd_before + 12);
}
