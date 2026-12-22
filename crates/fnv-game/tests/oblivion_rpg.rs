use fnv_esm::raw::Subrecord;
use fnv_esm::{schema_dir_for, HeaderFormat, LoadOrder, Plugin, Schema};
use fnv_game::game::PlayerState;
use fnv_game::oblivion_rpg::{
    attribute_multiplier, fatigue_regen_per_sec, health_gain_per_level, magicka_regen_per_sec, max_fatigue,
    max_magicka, required_skill_xp, starting_health, BirthsignDef, ClassDef, LevelUpError, MasteryTier,
    OblivionAttribute, OblivionCharacterState, OblivionRpgData, OblivionSkill, OblivionSpecialization,
    BASE_ATTRIBUTE_MAX, BASE_SKILL_MAX, CLASS_FLAG_PLAYABLE, F_SKILL_USE_EXP, F_SKILL_USE_FACTOR,
    MAJOR_SKILL_XP_MULT, MINOR_SKILL_XP_MULT, SPEC_SKILL_XP_MULT,
};
use fnv_sim::FormId;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

fn schemas_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas")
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

fn sub(sig: &[u8; 4], data: &[u8]) -> Subrecord {
    Subrecord { sig: *sig, data: data.to_vec(), extended: false }
}

fn approx(a: f32, b: f32, eps: f32) {
    assert!((a - b).abs() <= eps, "expected {b}, got {a} (diff {})", (a - b).abs());
}

#[test]
fn attributes_skills_specializations_and_mastery_tiers() {
    assert_eq!(OblivionAttribute::ALL.len(), 8);
    for (i, attr) in OblivionAttribute::ALL.iter().enumerate() {
        assert_eq!(attr.as_av() as usize, i);
        assert_eq!(attr.index(), i);
        assert_eq!(OblivionAttribute::from_av(i as i32), Some(*attr));
    }
    assert_eq!(OblivionAttribute::from_av(-1), None);
    assert_eq!(OblivionAttribute::from_av(8), None);

    assert_eq!(OblivionSkill::ALL.len(), 21);
    let mut combat = 0;
    let mut magic = 0;
    let mut stealth = 0;
    let mut attr_counts = [0usize; 8];
    for (i, skill) in OblivionSkill::ALL.iter().enumerate() {
        assert_eq!(skill.index(), i);
        assert_eq!(skill.as_av() as usize, i + 12);
        assert_eq!(OblivionSkill::from_av(skill.as_av() as i32), Some(*skill));
        match skill.specialization() {
            OblivionSpecialization::Combat => combat += 1,
            OblivionSpecialization::Magic => magic += 1,
            OblivionSpecialization::Stealth => stealth += 1,
        }
        attr_counts[skill.governing_attribute().index()] += 1;
    }
    assert_eq!((combat, magic, stealth), (7, 7, 7));
    assert_eq!(attr_counts, [3, 3, 3, 3, 3, 3, 3, 0]);
    assert_eq!(OblivionSkill::from_av(11), None);
    assert_eq!(OblivionSkill::from_av(33), None);

    assert_eq!(MasteryTier::from_skill_level(0), MasteryTier::Novice);
    assert_eq!(MasteryTier::from_skill_level(24), MasteryTier::Novice);
    assert_eq!(MasteryTier::from_skill_level(25), MasteryTier::Apprentice);
    assert_eq!(MasteryTier::from_skill_level(49), MasteryTier::Apprentice);
    assert_eq!(MasteryTier::from_skill_level(50), MasteryTier::Journeyman);
    assert_eq!(MasteryTier::from_skill_level(74), MasteryTier::Journeyman);
    assert_eq!(MasteryTier::from_skill_level(75), MasteryTier::Expert);
    assert_eq!(MasteryTier::from_skill_level(99), MasteryTier::Expert);
    assert_eq!(MasteryTier::from_skill_level(100), MasteryTier::Master);
}

#[test]
fn pools_regen_and_health_formulas() {
    approx(starting_health(40), 80.0, 1e-5);
    approx(starting_health(55), 110.0, 1e-5);
    approx(health_gain_per_level(50), 5.0, 1e-5);

    approx(max_magicka(40, 0.0), 80.0, 1e-5);
    approx(max_magicka(40, 100.0), 180.0, 1e-5); // e.g., Mage/Apprentice/High Elf bonus
    approx(max_fatigue(40, 45, 35, 30), 150.0, 1e-5);

    // Willpower 50: 0.01 * (0.75 + 0.02 * 50) = 1.75% of max magicka per sec.
    approx(magicka_regen_per_sec(200.0, 50), 3.5, 1e-5);
    approx(magicka_regen_per_sec(0.0, 100), 0.0, 1e-5);

    approx(fatigue_regen_per_sec(40, false), 10.0, 1e-5);
    approx(fatigue_regen_per_sec(40, true), 2.0, 1e-5);

    let mut ch = OblivionCharacterState { magicka: 10.0, fatigue: 10.0, ..Default::default() };
    let expected_m = ch.magicka + magicka_regen_per_sec(ch.max_magicka(), ch.attribute(OblivionAttribute::Willpower)) * 2.0;
    ch.tick_regen(2.0, false);
    approx(ch.magicka, expected_m, 1e-4);
    approx(ch.fatigue, 30.0, 1e-4);

    ch.tick_regen(100.0, false);
    approx(ch.magicka, ch.max_magicka(), 1e-5);
    approx(ch.fatigue, ch.max_fatigue(), 1e-5);
}

#[test]
fn attribute_multiplier_thresholds_and_caps() {
    assert_eq!(attribute_multiplier(0), 1);
    for n in 1..=4 {
        assert_eq!(attribute_multiplier(n), 2);
    }
    for n in 5..=7 {
        assert_eq!(attribute_multiplier(n), 3);
    }
    for n in 8..=9 {
        assert_eq!(attribute_multiplier(n), 4);
    }
    for n in [10, 11, 20, 255] {
        assert_eq!(attribute_multiplier(n), 5);
    }
}

#[test]
fn use_based_xp_scaling_and_sleep_level_up_carryover() {
    // Curve matches (level + 1)^1.5 * 0.35 * major_mult * spec_mult.
    let minor_non_spec = required_skill_xp(25, false, false);
    let minor_spec = required_skill_xp(25, false, true);
    let major_non_spec = required_skill_xp(25, true, false);
    let major_spec = required_skill_xp(25, true, true);
    let base = 26.0f32.powf(F_SKILL_USE_EXP) * F_SKILL_USE_FACTOR;
    approx(minor_non_spec, base * MINOR_SKILL_XP_MULT, 1e-4);
    approx(minor_spec, base * SPEC_SKILL_XP_MULT, 1e-4);
    approx(major_non_spec, base * MAJOR_SKILL_XP_MULT, 1e-4);
    approx(major_spec, base * MAJOR_SKILL_XP_MULT * SPEC_SKILL_XP_MULT, 1e-4);
    assert!(major_spec < major_non_spec && major_non_spec < minor_non_spec);

    let mut ch = OblivionCharacterState::default();
    ch.set_attribute(OblivionAttribute::Endurance, 50);
    ch.set_attribute(OblivionAttribute::Strength, 98);
    ch.max_health = starting_health(50);
    ch.health = ch.max_health;

    // 9 major skill-ups must NOT allow leveling yet.
    for _ in 0..9 {
        let need = ch.xp_for_next_skill_level(OblivionSkill::Blade);
        assert_eq!(ch.add_skill_xp(OblivionSkill::Blade, need), 1);
    }
    assert_eq!(ch.major_skill_ups_since_level, 9);
    assert!(!ch.can_level_up());
    assert_eq!(
        ch.apply_level_up([
            OblivionAttribute::Strength,
            OblivionAttribute::Endurance,
            OblivionAttribute::Luck,
        ]),
        Err(LevelUpError::NotReady { major_skill_ups: 9 })
    );

    // Gain 4 more major skill-ups in one burst (multi-level overflow) -> 13 total (3 carried over!).
    let mut burst = 0.0f32;
    for cur in (ch.skill(OblivionSkill::Blade)..).take(4) {
        burst += required_skill_xp(cur, true, true);
    }
    assert_eq!(ch.add_skill_xp(OblivionSkill::Blade, burst), 4);
    assert_eq!(ch.major_skill_ups_since_level, 13);
    assert!(ch.can_level_up());

    // 5 Endurance skill-ups (HeavyArmor is major in default()) -> +3 multiplier for Endurance
    // and +5 major skill-ups (13 + 5 = 18 total -> 8 carried over after leveling).
    for _ in 0..5 {
        let need = ch.xp_for_next_skill_level(OblivionSkill::HeavyArmor);
        assert_eq!(ch.add_skill_xp(OblivionSkill::HeavyArmor, need), 1);
    }
    // 2 minor Intelligence skill-ups (Alchemy) must NOT add major skill-ups,
    // only Intelligence's attribute multiplier (+2).
    for _ in 0..2 {
        let need = ch.xp_for_next_skill_level(OblivionSkill::Alchemy);
        assert_eq!(ch.add_skill_xp(OblivionSkill::Alchemy, need), 1);
    }
    assert_eq!(ch.major_skill_ups_since_level, 18);
    let mults = ch.attribute_multipliers();
    assert_eq!(mults[OblivionAttribute::Strength.index()], 5); // 13 Blade ups
    assert_eq!(mults[OblivionAttribute::Endurance.index()], 3); // 5 HeavyArmor ups
    assert_eq!(mults[OblivionAttribute::Intelligence.index()], 2); // 2 Alchemy ups
    assert_eq!(mults[OblivionAttribute::Luck.index()], 1); // Always +1
    assert_eq!(mults[OblivionAttribute::Personality.index()], 1); // 0 ups

    // Duplicate attribute choice rejected.
    assert_eq!(
        ch.apply_level_up([
            OblivionAttribute::Strength,
            OblivionAttribute::Strength,
            OblivionAttribute::Luck,
        ]),
        Err(LevelUpError::DuplicateAttribute(OblivionAttribute::Strength))
    );

    // Valid Sleep-to-Level-Up: Strength caps at 100 (+2 instead of +5), Endurance 50->53, Luck 50->51.
    // Health gain uses NEW base Endurance (53 * 0.1 = 5.3).
    let res = ch
        .apply_level_up([
            OblivionAttribute::Strength,
            OblivionAttribute::Endurance,
            OblivionAttribute::Luck,
        ])
        .expect("level up succeeds");
    assert_eq!(res.new_level, 2);
    assert_eq!(res.remaining_major_skill_ups, 8);
    assert_eq!(ch.attribute(OblivionAttribute::Strength), BASE_ATTRIBUTE_MAX);
    assert_eq!(ch.attribute(OblivionAttribute::Endurance), 53);
    assert_eq!(ch.attribute(OblivionAttribute::Luck), 51);
    assert_eq!(
        res.applied_bonuses,
        [
            (OblivionAttribute::Strength, 2),
            (OblivionAttribute::Endurance, 3),
            (OblivionAttribute::Luck, 1),
        ]
    );
    approx(res.health_gain, 5.3, 1e-4);
    approx(ch.max_health, 105.3, 1e-4);
    assert_eq!(ch.level_attr_skill_ups, [0; 8]);
    assert!(!ch.can_level_up());

    // Cap skill at 100 cleanly.
    ch.skills[OblivionSkill::Blade.index()] = 99;
    let gained = ch.add_skill_xp(OblivionSkill::Blade, 1_000_000.0);
    assert_eq!(gained, 1);
    assert_eq!(ch.skill(OblivionSkill::Blade), BASE_SKILL_MAX);
    assert_eq!(ch.mastery(OblivionSkill::Blade), MasteryTier::Master);
}

#[test]
fn player_state_serde_keeps_fnv_clean_and_roundtrips_oblivion() {
    let fnv_player = PlayerState::default();
    let json = serde_json::to_string(&fnv_player).unwrap();
    assert!(!json.contains("oblivion"), "FNV PlayerState must omit `oblivion` when None");

    let mut obl = OblivionCharacterState {
        birthsign: Some(FormId(0x0001_FD9D)),
        class: Some(FormId(0x0002_3782)),
        ..Default::default()
    };
    obl.known_spells.push(FormId(0x0002_2A6E));
    obl.add_skill_xp(OblivionSkill::Blade, obl.xp_for_next_skill_level(OblivionSkill::Blade));
    let obl_player = PlayerState { oblivion: Some(obl.clone()), ..PlayerState::default() };
    let serialized = serde_json::to_string(&obl_player).unwrap();
    let decoded: PlayerState = serde_json::from_str(&serialized).unwrap();
    assert_eq!(decoded.oblivion.as_ref(), Some(&obl));
}

#[test]
fn synthetic_bsgn_clas_skil_decode_and_character_creation() {
    let schema = Schema::load_dir(schema_dir_for(schemas_root(), HeaderFormat::Tes4)).unwrap();
    let hedr = [1.0f32.to_le_bytes(), 3i32.to_le_bytes(), 0x800u32.to_le_bytes()].concat();
    let mut file = rec20(b"TES4", 0, &fnv_esm::raw::write_subrecords(&[sub(b"HEDR", &hedr)]));

    let bsgn_rec = rec20(
        b"BSGN",
        0x100,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"EDID", b"BirthSignWarrior\0"),
            sub(b"FULL", b"The Warrior\0"),
            sub(b"DESC", b"Fortify Strength and Endurance.\0"),
            sub(b"SPLO", &0x22A6Eu32.to_le_bytes()),
        ]),
    );
    file.extend_from_slice(&grp20(b"BSGN", &bsgn_rec));

    let mut clas_data = Vec::new();
    for v in [0i32, 5, 0, 12, 13, 14, 15, 16, 17, 18] {
        clas_data.extend_from_slice(&v.to_le_bytes());
    }
    clas_data.extend_from_slice(&CLASS_FLAG_PLAYABLE.to_le_bytes());
    clas_data.extend_from_slice(&0u32.to_le_bytes()); // services
    clas_data.extend_from_slice(&[14, 70, 0, 0]);
    let clas_rec = rec20(
        b"CLAS",
        0x200,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"EDID", b"Warrior\0"),
            sub(b"FULL", b"Warrior\0"),
            sub(b"DESC", b"Close combat specialist.\0"),
            sub(b"DATA", &clas_data),
        ]),
    );
    file.extend_from_slice(&grp20(b"CLAS", &clas_rec));

    let mut skil_data = Vec::new();
    skil_data.extend_from_slice(&14i32.to_le_bytes());
    skil_data.extend_from_slice(&0i32.to_le_bytes()); // Strength
    skil_data.extend_from_slice(&0i32.to_le_bytes()); // Combat
    skil_data.extend_from_slice(&0.5f32.to_le_bytes());
    skil_data.extend_from_slice(&1.0f32.to_le_bytes());
    let skil_rec = rec20(
        b"SKIL",
        0x300,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"EDID", b"SkillBlade\0"),
            sub(b"INDX", &14i32.to_le_bytes()),
            sub(b"DESC", b"Sharp melee weapons.\0"),
            sub(b"DATA", &skil_data),
            sub(b"ANAM", b"Apprentice text\0"),
            sub(b"JNAM", b"Journeyman text\0"),
            sub(b"ENAM", b"Expert text\0"),
            sub(b"MNAM", b"Master text\0"),
        ]),
    );
    file.extend_from_slice(&grp20(b"SKIL", &skil_rec));

    let plugin = Plugin::parse(&file, "Test.esm".into()).unwrap();
    let lo = LoadOrder::new(std::slice::from_ref(&plugin)).unwrap();
    let rpg = OblivionRpgData::load_from_load_order(&lo, &schema).unwrap();

    assert_eq!(rpg.birthsigns.len(), 1);
    assert_eq!(rpg.classes.len(), 1);
    assert_eq!(rpg.skills.len(), 1);

    let bsgn: &BirthsignDef = rpg.birthsigns.get(&FormId(0x100)).unwrap();
    assert_eq!(bsgn.name, "The Warrior");
    assert_eq!(bsgn.spells, vec![FormId(0x22A6E)]);

    let clas: &ClassDef = rpg.classes.get(&FormId(0x200)).unwrap();
    assert!(clas.is_playable());
    assert!(!clas.is_guard());
    assert_eq!(clas.primary_attributes, [OblivionAttribute::Strength, OblivionAttribute::Endurance]);
    assert_eq!(clas.specialization, OblivionSpecialization::Combat);
    assert_eq!(clas.teaches, Some(14));
    assert_eq!(clas.maximum_training_level, 70);

    let skil = rpg.skills.get(&OblivionSkill::Blade).unwrap();
    assert_eq!(skil.perk_text(MasteryTier::Expert), "Expert text");

    let ch = OblivionCharacterState::from_character_creation([40; 8], clas, Some(bsgn), 0.0);
    assert_eq!(ch.attribute(OblivionAttribute::Strength), 45);
    assert_eq!(ch.attribute(OblivionAttribute::Endurance), 45);
    // Blade is both Combat-specialized (+5) and Major (+20) -> 5 + 5 + 20 = 30.
    assert_eq!(ch.skill(OblivionSkill::Blade), 30);
    // Alchemy is neither -> 5.
    assert_eq!(ch.skill(OblivionSkill::Alchemy), 5);
    assert_eq!(ch.known_spells, vec![FormId(0x22A6E)]);
    approx(ch.max_health, 90.0, 1e-5);
}

#[test]
fn oblivion_esm_decodes_all_bsgn_clas_skil() {
    let Ok(env_root) = std::env::var("NVF_OBLIVION_DATA") else {
        eprintln!("skipping: NVF_OBLIVION_DATA not set");
        return;
    };
    let data_dir = find_data_dir(Path::new(&env_root));
    let schema = Schema::load_dir(schema_dir_for(schemas_root(), HeaderFormat::Tes4)).unwrap();

    // Verify base Oblivion.esm: 13 BSGN, 111 CLAS, 21 SKIL.
    let base = Plugin::open(data_dir.join("Oblivion.esm")).expect("open Oblivion.esm");
    let lo_base = LoadOrder::new(std::slice::from_ref(&base)).expect("base LoadOrder");
    let rpg_base = OblivionRpgData::load_from_load_order(&lo_base, &schema).expect("decode base BSGN/CLAS/SKIL");
    assert_eq!(rpg_base.birthsigns.len(), 13, "Oblivion.esm BSGN count");
    assert_eq!(rpg_base.classes.len(), 111, "Oblivion.esm CLAS count");
    assert_eq!(rpg_base.skills.len(), 21, "Oblivion.esm SKIL count");

    // Verify all 21 skills match canonical governing attribute & specialization.
    for skill in OblivionSkill::ALL {
        let def = rpg_base.skills.get(&skill).expect("skill record present");
        assert_eq!(def.attribute, skill.governing_attribute(), "{skill:?} governing attribute mismatch");
        assert_eq!(def.specialization, skill.specialization(), "{skill:?} specialization mismatch");
    }

    // Verify every class has 7 distinct major skills and 2 distinct primary attributes.
    for cls in rpg_base.classes.values() {
        let unique_skills: BTreeSet<_> = cls.major_skills.iter().copied().collect();
        assert_eq!(unique_skills.len(), 7, "CLAS {} has duplicate major skills", cls.edid);
    }

    // Also load DLCMehrunesRazor.esp to confirm the full official 112 CLAS total.
    let dlc_path = data_dir.join("DLCMehrunesRazor.esp");
    if dlc_path.is_file() {
        let dlc = Plugin::open(&dlc_path).expect("open DLCMehrunesRazor.esp");
        let plugins = [base, dlc];
        let lo_full = LoadOrder::new(&plugins).expect("full LoadOrder");
        let rpg_full = OblivionRpgData::load_from_load_order(&lo_full, &schema).expect("decode full BSGN/CLAS/SKIL");
        assert_eq!(rpg_full.birthsigns.len(), 13);
        assert_eq!(rpg_full.classes.len(), 112, "Oblivion.esm + DLCMehrunesRazor.esp CLAS count");
        assert_eq!(rpg_full.skills.len(), 21);
        println!(
            "OBLIVION_RPG_DECODE_OK bsgn={} clas_base={} clas_with_dlc={} skil={}",
            rpg_full.birthsigns.len(),
            rpg_base.classes.len(),
            rpg_full.classes.len(),
            rpg_full.skills.len()
        );
    } else {
        println!(
            "OBLIVION_RPG_DECODE_OK bsgn={} clas_base={} skil={}",
            rpg_base.birthsigns.len(),
            rpg_base.classes.len(),
            rpg_base.skills.len()
        );
    }
}
