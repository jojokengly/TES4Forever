//! Oblivion (TES4) combat parity formulas (headless, Layer 6).
//!
//! Covers Oblivion-specific mechanics without modifying any Fallout: New Vegas
//! damage, DT/DR, V.A.T.S., or AI formulas:
//! - Blade / Blunt / Hand-to-Hand melee with directional power attacks (`PowerDir`)
//!   and mastery-tier perks (`Novice` through `Master`).
//! - Fatigue-scaled melee damage: `0.5 + 0.5 * (fatigue / max_fatigue).clamp(0, 1)`.
//! - Active shield / weapon / hand-to-hand block, fatigue cost, recoil/stagger,
//!   and Block mastery perks.
//! - Marksman bow draw tension, arrow ballistics, zoom/knockdown/paralyze perks,
//!   and arrow recovery chance.
//! - Armor Rating (0..=85% cap) scaled by Heavy/Light Armor skill and condition.
//! - Hit-driven weapon/armor durability degradation and `repair_item_with_hammer`
//!   (Armorer mastery perks: Journeyman enchanted, Expert 125%, Master unbreakable hammer).
//! - Single-charge weapon-coated poisons (`WeaponPoisonCharge`).
//! - Melee / Archer / Mage combat AI decision helper (`decide_oblivion_combat_ai`).
//!
//! Callers in `fnv-game` / `engine` MUST gate calls on `Game::is_oblivion()` /
//! `GameKind::Oblivion`.

use fnv_sim::FormId;
use serde::{Deserialize, Serialize};

use crate::melee::PowerDir;

// ---- Canonical Oblivion combat constants -------------------------------------

/// Hard cap on physical damage reduction from Oblivion Armor Rating (percent).
pub const MAX_ARMOR_RATING: f32 = 85.0;

/// Minimum fatigue damage multiplier at 0% Fatigue.
pub const FATIGUE_DAMAGE_MIN: f32 = 0.5;

/// Default full bow draw duration (seconds) matching 2006 Oblivion draw pacing (`B18`).
pub const BOW_FULL_DRAW_SECS: f32 = 1.5;

/// Minimum tension multiplier for an instant/tapped arrow release.
pub const BOW_MIN_TENSION: f32 = 0.15;

/// Default gravity acceleration in game units/sec² (matches 9.81 m/s² at 70 units/m).
pub const ARROW_GRAVITY: f32 = 686.7;

/// Base probability that a struck arrow can be recovered from the target/surface.
pub const ARROW_RECOVERY_CHANCE: f32 = 0.5;

/// Oblivion `fDamageToWeaponPercentage` (0.06 × BaseWeaponDamage health loss per strike/shot).
/// [documented: UESP Oblivion:Weapons]
pub const F_DAMAGE_TO_WEAPON_PERCENTAGE: f32 = 0.06;

/// Oblivion armor degradation multiplier on absorbed physical damage (`4.5 × AbsorbedDamage`).
/// [documented: UESP Oblivion:Armor]
pub const ARMOR_ABSORBED_WEAR_MULT: f32 = 4.5;

/// Oblivion `fDifficultyDamageMultiplier` default (`5.0`, yielding `1/6× .. 6×` across `[-1, +1]`).
/// [documented: UESP CS FDifficultyDamageMultiplier]
pub const F_DIFFICULTY_DAMAGE_MULT: f32 = 5.0;

/// Oblivion `fActorLuckSkillMult` default (`0.4 * (Luck - 50)` skill offset).
/// [documented: UESP Oblivion:The Complete Damage Formula]
pub const F_ACTOR_LUCK_SKILL_MULT: f32 = 0.4;

/// Maximum worn weight counted in Oblivion's movement-speed penalty formula (`150.0`).
/// [documented: UESP Oblivion:Movement Formulas]
pub const MAX_WORN_WEIGHT_SPEED_CAP: f32 = 150.0;

/// Standard maximum condition fraction below Expert Armorer (75).
pub const NORMAL_MAX_CONDITION: f32 = 1.0;

/// Over-repaired maximum condition fraction unlocked at Expert Armorer (75+).
pub const EXPERT_MAX_CONDITION: f32 = 1.25;

/// Single charge per poison application in Oblivion.
pub const OBLIVION_POISON_CHARGES: u8 = 1;

/// TES4 actor-value codes for combat skills (matches `fnv_game::oblivion_rpg::OblivionSkill`).
pub mod skill_av {
    pub const ARMORER: u16 = 12;
    pub const BLADE: u16 = 14;
    pub const BLOCK: u16 = 15;
    pub const BLUNT: u16 = 16;
    pub const HAND_TO_HAND: u16 = 17;
    pub const HEAVY_ARMOR: u16 = 18;
    pub const ACROBATICS: u16 = 26;
    pub const LIGHT_ARMOR: u16 = 27;
    pub const MARKSMAN: u16 = 28;
    pub const SNEAK: u16 = 31;
}

/// Applies Oblivion's Luck offset to a combat skill: `clamp(skill + 0.4 * (luck - 50), 0, 100)`.
/// [documented: UESP Oblivion:The Complete Damage Formula]
pub fn luck_modified_skill(skill: u8, luck: u8) -> f32 {
    let raw = f32::from(skill) + F_ACTOR_LUCK_SKILL_MULT * (f32::from(luck) - 50.0);
    raw.clamp(0.0, 100.0)
}

/// Returns `true` if a worn shield actively contributes Armor Rating, active blocking,
/// and Armor Spell Effectiveness penalty for `kind`.
///
/// Per Original 2006 Oblivion (`GAP-01`): equipping a 2H weapon, Bow, Staff, or going
/// Unarmed hides the shield visually and disables its AR, blocking, and Spell Effectiveness
/// penalty, while keeping its constant-effect enchantment active in the shield slot.
/// [documented: UESP Oblivion:Armor, Oblivion:Magic Overview]
pub const fn shield_contributes_ar_and_block(kind: OblivionWeaponKind) -> bool {
    matches!(kind, OblivionWeaponKind::Blade1H | OblivionWeaponKind::Blunt1H)
}

// ---- Mastery tiers & weapon kinds --------------------------------------------

/// Oblivion skill mastery tier (mirrors `fnv_game::oblivion_rpg::MasteryTier`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum SkillTier {
    Novice,
    Apprentice,
    Journeyman,
    Expert,
    Master,
}

impl SkillTier {
    pub const fn from_skill(level: u8) -> Self {
        match level {
            0..=24 => Self::Novice,
            25..=49 => Self::Apprentice,
            50..=74 => Self::Journeyman,
            75..=99 => Self::Expert,
            100.. => Self::Master,
        }
    }
}

/// Oblivion weapon classifications matching TES4 `WEAP.DATA.type` plus Hand-to-Hand.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum OblivionWeaponKind {
    Blade1H,
    Blade2H,
    Blunt1H,
    Blunt2H,
    Staff,
    Bow,
    HandToHand,
}

impl OblivionWeaponKind {
    /// Maps TES4 `WEAP.DATA.type` (`0..=5`).
    pub const fn from_tes4_type(raw: u32) -> Option<Self> {
        match raw {
            0 => Some(Self::Blade1H),
            1 => Some(Self::Blade2H),
            2 => Some(Self::Blunt1H),
            3 => Some(Self::Blunt2H),
            4 => Some(Self::Staff),
            5 => Some(Self::Bow),
            _ => None,
        }
    }

    /// Maps an optional TES4 `WEAP.DATA.type` to its weapon kind, defaulting unarmed /
    /// missing weapon types to [`Self::HandToHand`] instead of misclassifying as `Blade1H`.
    pub const fn from_tes4_type_or_unarmed(raw: Option<u32>) -> Self {
        match raw {
            Some(code) => match Self::from_tes4_type(code) {
                Some(kind) => kind,
                None => Self::HandToHand,
            },
            None => Self::HandToHand,
        }
    }

    /// Governing TES4 skill actor-value code (`None` for staves).
    pub const fn governing_skill_av(self) -> Option<u16> {
        match self {
            Self::Blade1H | Self::Blade2H => Some(skill_av::BLADE),
            Self::Blunt1H | Self::Blunt2H => Some(skill_av::BLUNT),
            Self::HandToHand => Some(skill_av::HAND_TO_HAND),
            Self::Bow => Some(skill_av::MARKSMAN),
            Self::Staff => None,
        }
    }

    /// Whether alchemy poisons can be coated onto this weapon in Oblivion.
    /// Blade, Blunt, and Bows are poisonable; Staves and bare fists are not.
    pub const fn is_poisonable(self) -> bool {
        matches!(self, Self::Blade1H | Self::Blade2H | Self::Blunt1H | Self::Blunt2H | Self::Bow)
    }

    pub const fn is_melee(self) -> bool {
        matches!(self, Self::Blade1H | Self::Blade2H | Self::Blunt1H | Self::Blunt2H | Self::HandToHand)
    }

    pub const fn is_two_handed(self) -> bool {
        matches!(self, Self::Blade2H | Self::Blunt2H | Self::Staff | Self::Bow)
    }
}

// ---- Fatigue & Melee / Power Attacks -----------------------------------------

/// Oblivion fatigue-scaled melee damage multiplier:
/// `(current_fatigue / max_fatigue + 1.0) / 2.0`.
///
/// Clamped at `>= 0.5` when fatigue is `<= 0.0`. Over-cap `Fortify Fatigue`
/// (`current_fatigue > max_fatigue`, e.g. `200% -> 1.5×`) scales damage above
/// `1.0×` per vanilla Oblivion (`GAP-08`), capped at `4.0×` for finite safety.
/// [documented: UESP Oblivion:Fatigue]
pub fn fatigue_damage_mult(current_fatigue: f32, max_fatigue: f32) -> f32 {
    if !current_fatigue.is_finite() || !max_fatigue.is_finite() || max_fatigue <= 0.0 {
        return FATIGUE_DAMAGE_MIN;
    }
    let ratio = (current_fatigue / max_fatigue).max(0.0);
    (FATIGUE_DAMAGE_MIN + 0.5 * ratio).min(4.0)
}

/// Canonical Oblivion Hand-to-Hand base health & fatigue damage (`GAP-08`).
///
/// `Health = (1 + 10.5 * (Strength/100) * (ModifiedH2H/100)) * fatigue_mult`, capped at `15.0`
/// when fortified above max fatigue; `Fatigue = 1 + 0.5 * Health`.
/// [documented: UESP Oblivion:Hand to Hand, Oblivion:The Complete Damage Formula]
pub fn hand_to_hand_damage(strength: u8, h2h_skill: u8, luck: u8, fatigue_mult: f32) -> (f32, f32) {
    let str_frac = f32::from(strength.min(100)) / 100.0;
    let skill_frac = luck_modified_skill(h2h_skill, luck) / 100.0;
    let base_hp = 1.0 + 10.5 * str_frac * skill_frac;
    let fm = if fatigue_mult.is_finite() { fatigue_mult.max(FATIGUE_DAMAGE_MIN) } else { FATIGUE_DAMAGE_MIN };
    let hp = if fm > 1.0 {
        (base_hp * fm).min(15.0)
    } else {
        base_hp * fm
    };
    let fat = 1.0 + 0.5 * hp;
    (hp.max(0.0), fat.max(0.0))
}

/// Damage attribution category for Oblivion's Difficulty Slider exemptions (`GAP-03`).
/// [documented: UESP Oblivion:Poison, CS FDifficultyDamageMultiplier]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DamageSourceKind {
    /// Direct physical or spell damage dealt by or to the player.
    PlayerDirect,
    /// Damage reflected via `Reflect Damage` or `Reflect Spell` (scaled by slider).
    PlayerReflected,
    /// Weapon or food poison damage (exempt: always `1.0×`).
    Poison,
    /// Conjured creature/NPC summon attacks (exempt: always `1.0×`).
    ConjuredSummon,
    /// NPC-vs-NPC combat (exempt: always `1.0×`).
    NpcVsNpc,
    /// Traps and fall damage (exempt: always `1.0×`).
    TrapOrFall,
}

/// Computes Oblivion's Difficulty Slider multiplier using a live GMST
/// `fDifficultyDamageMultiplier` value (default `5.0`, yielding `1/6× .. 6×`
/// across `slider` in `[-1.0, 1.0]`).
///
/// Exempt sources (`Poison`, `ConjuredSummon`, `NpcVsNpc`, `TrapOrFall`) always return `1.0`
/// (`GAP-03`).
/// [documented: UESP CS FDifficultyDamageMultiplier, UESP Oblivion:The Complete Damage Formula]
pub fn difficulty_damage_mult_with_gmst(
    slider: f32,
    source: DamageSourceKind,
    player_is_target: bool,
    gmst_mult: f32,
) -> f32 {
    if !matches!(source, DamageSourceKind::PlayerDirect | DamageSourceKind::PlayerReflected) {
        return 1.0;
    }
    if !slider.is_finite() || slider.abs() <= 1e-6 {
        return 1.0;
    }
    let s = slider.clamp(-1.0, 1.0);
    let m = if gmst_mult.is_finite() && gmst_mult > 0.0 {
        gmst_mult
    } else {
        F_DIFFICULTY_DAMAGE_MULT
    };
    let scale = 1.0 + s.abs() * m;
    if s < 0.0 {
        // Easier: player deals up to (1+m)x, takes down to 1/(1+m)x.
        if player_is_target { 1.0 / scale } else { scale }
    } else {
        // Harder: player deals down to 1/(1+m)x, takes up to (1+m)x.
        if player_is_target { scale } else { 1.0 / scale }
    }
}

/// Computes Oblivion's Difficulty Slider multiplier (`1/6× .. 6×`) for `slider` in `[-1.0, 1.0]`
/// (`-1.0` = easiest / UI `0`, `0.0` = default / UI `50`, `+1.0` = hardest / UI `100`).
///
/// Exempt sources (`Poison`, `ConjuredSummon`, `NpcVsNpc`, `TrapOrFall`) always return `1.0`
/// (`GAP-03`).
/// [documented: UESP CS FDifficultyDamageMultiplier, UESP Oblivion:The Complete Damage Formula]
pub fn difficulty_damage_mult(slider: f32, source: DamageSourceKind, player_is_target: bool) -> f32 {
    difficulty_damage_mult_with_gmst(slider, source, player_is_target, F_DIFFICULTY_DAMAGE_MULT)
}

/// Outcome of applying Oblivion `Reflect Damage` (`REDG`) BEFORE Armor Rating (`GAP-05`).
/// [documented: UESP Oblivion:Reflect Damage]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ReflectDamageResult {
    /// Remaining incoming melee damage passed into Armor Rating (`0.0` when `reflect_pct >= 100`).
    pub remaining_damage: f32,
    /// Damage reflected back to the melee attacker (supports `> 100%`, e.g. `300%` -> `3×`).
    pub reflected_damage: f32,
    /// True when `reflect_pct >= 100%` on a melee blow (grants `0` armor wear and `0` armor XP).
    pub negates_armor_wear_and_xp: bool,
}

/// Applies Oblivion `Reflect Damage` (`REDG`) BEFORE Armor Rating (`GAP-05`).
///
/// Arrows, weapon enchantments, traps, and fall damage are NEVER reflected (`is_melee == false`).
/// [documented: UESP Oblivion:Reflect Damage]
pub fn apply_reflect_damage(raw_damage: f32, reflect_pct: f32, is_melee: bool) -> ReflectDamageResult {
    if !raw_damage.is_finite() || raw_damage <= 0.0 {
        return ReflectDamageResult {
            remaining_damage: 0.0,
            reflected_damage: 0.0,
            negates_armor_wear_and_xp: false,
        };
    }
    if !is_melee || !reflect_pct.is_finite() || reflect_pct <= 0.0 {
        return ReflectDamageResult {
            remaining_damage: raw_damage,
            reflected_damage: 0.0,
            negates_armor_wear_and_xp: false,
        };
    }
    let frac = reflect_pct / 100.0;
    let reflected_damage = (raw_damage * frac).max(0.0);
    let remaining_damage = (raw_damage * (1.0 - frac).max(0.0)).max(0.0);
    ReflectDamageResult {
        remaining_damage,
        reflected_damage,
        negates_armor_wear_and_xp: reflect_pct >= 100.0,
    }
}

/// Oblivion `WornWeight` & Racial Height movement-speed multiplier (`GAP-09`).
///
/// Backpack clutter below `STR × 5` causes `0%` slowdown; only equipped `worn_weight`
/// (capped at `150.0`, excluding arrows) reduces speed:
/// - weapon out: `1.0 - 0.4 * (min(worn_weight, 150) / 150)`
/// - unarmed: `1.0 - 0.3 * (min(worn_weight, 150) / 150)`
///
/// Sheathing multiplies by `1.1×`, and `race_height` (`Altmer 1.1`, `Nord/Orc 1.06`,
/// `Male Bosmer 0.9`) directly multiplies movement speed.
/// [documented: UESP Oblivion:Movement Formulas, Oblivion:Races]
pub fn worn_weight_speed_mult(
    worn_weight: f32,
    weapon_equipped: bool,
    sheathed: bool,
    race_height: f32,
) -> f32 {
    let w = if worn_weight.is_finite() { worn_weight.clamp(0.0, MAX_WORN_WEIGHT_SPEED_CAP) } else { 0.0 };
    let penalty_scale = if weapon_equipped { 0.4 } else { 0.3 };
    let encumbrance_factor = (1.0 - penalty_scale * (w / MAX_WORN_WEIGHT_SPEED_CAP)).max(0.1);
    let sheathe_factor = if sheathed { 1.1 } else { 1.0 };
    let height_factor = if race_height.is_finite() && race_height > 0.0 { race_height } else { 1.0 };
    encumbrance_factor * sheathe_factor * height_factor
}

/// Returns `true` if an actor with `acrobatics_skill` can attack while airborne (`GAP-10`).
/// - Novice (`< 25`): blocked (`false`).
/// - Apprentice (`25..=49`): normal attacks only (`!power`).
/// - Journeyman (`50+`): normal and power attacks (`true`).
///
/// [documented: UESP Oblivion:Acrobatics]
pub const fn can_midair_attack(acrobatics_skill: u8, power: bool) -> bool {
    if acrobatics_skill < 25 {
        false
    } else if acrobatics_skill < 50 {
        !power
    } else {
        true
    }
}

/// Canonical Oblivion fall gravity constant calibrated against `fJumpFallVelocityMin` (600),
/// `fJumpFallTimeMin` (0.20), `fJumpFallTimeMult` (80.0), and `fJumpFallSkillBase` (1.25)
/// matching live 2006 Wave 10 drops (`295u -> 0`, `494.94u -> 21.29`, `800.09u -> 58.88`).
pub const OBLIVION_FALL_GRAVITY: f32 = 515.77;
/// Threshold fall duration (seconds) before Oblivion fall damage begins (`v_min / g` ≈ `1.1723s`,
/// corresponding to ~`354u` safe drop height).
pub const OBLIVION_FALL_SAFE_TIME_SECS: f32 = 1.1723;

/// Load-order GMST parameters driving Oblivion fall-impact damage.
/// Defaults match vanilla 2006 engine constants (only used when absent from plugins):
/// - `fJumpFallTimeMin = 0.20`
/// - `fJumpFallTimeMult = 80.0` (present in `Oblivion.esm`)
/// - `fJumpFallVelocityMin = 600.0`
/// - `fJumpFallSkillBase = 1.25`
/// - `fJumpFallSkillMult = -0.01` (divided by `100.0` in the skill factor; UOP uses `-0.4902`)
///
/// [documented: UESP Oblivion:Acrobatics, CS FJumpFallTimeMult, FJumpFallSkillBase, FJumpFallSkillMult].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FallDamageGmst {
    pub time_min: f32,
    pub time_mult: f32,
    pub velocity_min: f32,
    pub skill_base: f32,
    pub skill_mult: f32,
}

impl Default for FallDamageGmst {
    fn default() -> Self {
        Self {
            time_min: 0.20,
            time_mult: 80.0,
            velocity_min: 600.0,
            skill_base: 1.25,
            skill_mult: -0.01,
        }
    }
}

/// Computes Oblivion fall damage from vertical drop distance `height` (in game units),
/// `acrobatics_skill` (`0..=100`), and resolved [`FallDamageGmst`] parameters.
pub fn fall_damage_oblivion_height_with_gmst(
    height: f32,
    acrobatics_skill: u8,
    gmst: &FallDamageGmst,
) -> f32 {
    if !height.is_finite()
        || height <= 0.0
        || !gmst.time_min.is_finite()
        || !gmst.time_mult.is_finite()
        || !gmst.velocity_min.is_finite()
        || !gmst.skill_base.is_finite()
        || !gmst.skill_mult.is_finite()
        || gmst.velocity_min < 0.0
        || gmst.time_mult <= 0.0
    {
        return 0.0;
    }
    let t_total = (2.0 * height / OBLIVION_FALL_GRAVITY).sqrt();
    let safe_time = if (gmst.velocity_min - 600.0).abs() <= f32::EPSILON {
        OBLIVION_FALL_SAFE_TIME_SECS
    } else {
        gmst.velocity_min / OBLIVION_FALL_GRAVITY
    };
    fall_damage_oblivion_with_gmst(t_total - safe_time, acrobatics_skill, gmst)
}

/// Computes Oblivion fall damage from excess fall time `fall_time_secs`,
/// `acrobatics_skill` (`0..=100`), and resolved [`FallDamageGmst`] parameters.
pub fn fall_damage_oblivion_with_gmst(
    fall_time_secs: f32,
    acrobatics_skill: u8,
    gmst: &FallDamageGmst,
) -> f32 {
    if !fall_time_secs.is_finite()
        || !gmst.time_min.is_finite()
        || !gmst.time_mult.is_finite()
        || !gmst.skill_base.is_finite()
        || !gmst.skill_mult.is_finite()
        || gmst.time_mult <= 0.0
        || fall_time_secs <= gmst.time_min
    {
        return 0.0;
    }
    let base = fall_time_secs * gmst.time_mult;
    let factor = (gmst.skill_base + f32::from(acrobatics_skill) * (gmst.skill_mult / 100.0)).max(0.0);
    (base * factor).max(0.0)
}

/// Computes Oblivion fall damage from vertical drop distance `height` (in game units)
/// and `acrobatics_skill` (`0..=100`), matching original 2006 (`B50`):
/// - `height <= ~354u` (`300u` drop): `0.0` HP
/// - `494.94u` drop at Acrobatics 5: `~21.3` HP
/// - `800.09u` drop at Acrobatics 5: `~58.9` HP
///
/// [documented: UESP CS FJumpFallTimeMult, FJumpFallSkillBase, FJumpFallSkillMult].
pub fn fall_damage_oblivion_height(height: f32, acrobatics_skill: u8, uop_patch: bool) -> f32 {
    let gmst = FallDamageGmst {
        skill_mult: if uop_patch { -0.4902 } else { -0.01 },
        ..FallDamageGmst::default()
    };
    fall_damage_oblivion_height_with_gmst(height, acrobatics_skill, &gmst)
}

/// Oblivion fall damage formula (`GAP-10`).
///
/// Triggers when `fall_time_secs > 0.20s` (`fJumpFallTimeMin`):
/// `Base = fall_time * 80.0`; vanilla multiplies by `(1.25 - acrobatics / 10000.0)`
/// (famous vanilla `fJumpFallSkillMult = -0.01 / 100` quirk); `uop_patch = true` uses
/// `-0.4902 / 100.0` so high Acrobatics meaningfully reduces fall damage.
/// [documented: UESP Oblivion:Acrobatics, CS FJumpFallTimeMult]
pub fn fall_damage_oblivion(fall_time_secs: f32, acrobatics_skill: u8, uop_patch: bool) -> f32 {
    let gmst = FallDamageGmst {
        skill_mult: if uop_patch { -0.4902 } else { -0.01 },
        ..FallDamageGmst::default()
    };
    fall_damage_oblivion_with_gmst(fall_time_secs, acrobatics_skill, &gmst)
}

/// Secondary effect triggered by an Oblivion mastery-tier power attack perk.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MeleePerkEffect {
    Disarm,
    Knockdown,
    Paralyze,
}

/// Input parameters for a single Oblivion melee/unarmed attack.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MeleeAttackInput {
    pub weapon_kind: OblivionWeaponKind,
    /// Base weapon damage (or base fist damage for `HandToHand`).
    pub base_damage: f32,
    /// Weapon weight in pounds (used for canonical Oblivion swing fatigue drain:
    /// `fFatigueAttackWeaponBase (7.0) + fFatigueAttackWeaponMult (0.1) * weapon_weight`, `B42`).
    pub weapon_weight: f32,
    /// Weapon skill (`Blade`, `Blunt`, or `HandToHand`), `0..=100`.
    pub skill: u8,
    /// Attacker's `Sneak` skill (`0..=100`), used for sneak multiplier & Master AR bypass (`C6`).
    pub sneak_skill: u8,
    /// Attacker's `Luck` attribute (`0..=100`) for `0.4 * (Luck - 50)` skill offset.
    pub luck: u8,
    /// Attacker Strength attribute (`0..=100`).
    pub strength: u8,
    /// Current item condition (`0.0..=1.25`; ignored for `HandToHand`).
    pub condition: f32,
    pub current_fatigue: f32,
    pub max_fatigue: f32,
    /// `Some(dir)` for directional power attacks, `None` for light swings.
    pub power: Option<PowerDir>,
    /// True if sneaking undetected against the target.
    pub sneak: bool,
    /// True if target is an ethereal/ghost actor immune to normal weapons.
    pub target_ethereal: bool,
    /// True if the weapon is silver/daedric/bound/enchanted (bypasses ethereal immunity).
    pub weapon_bypasses_ethereal: bool,
    /// True if the weapon currently has a coated poison (`GAP-04`: bypasses Resist Normal Weapons!).
    pub poisoned: bool,
    /// True if target is currently staggered/recoiling (Master H2H bonus).
    pub target_recoiling: bool,
    /// Uniform random roll in `[0.0, 1.0)` for mastery perk triggers.
    pub perk_roll: f32,
}

impl Default for MeleeAttackInput {
    fn default() -> Self {
        Self {
            weapon_kind: OblivionWeaponKind::Blade1H,
            base_damage: 10.0,
            weapon_weight: 10.0,
            skill: 25,
            sneak_skill: 25,
            luck: 50,
            strength: 50,
            condition: 1.0,
            current_fatigue: 100.0,
            max_fatigue: 100.0,
            power: None,
            sneak: false,
            target_ethereal: false,
            weapon_bypasses_ethereal: false,
            poisoned: false,
            target_recoiling: false,
            perk_roll: 1.0,
        }
    }
}

/// Output of resolving one Oblivion melee/unarmed attack.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MeleeAttackOutcome {
    /// Physical health damage before defender block and Armor Rating.
    pub health_damage: f32,
    /// Bonus fatigue damage dealt (always non-zero for `HandToHand`).
    pub fatigue_damage: f32,
    /// Fatigue consumed by the attacker for swinging.
    pub attacker_fatigue_cost: f32,
    /// Fatigue multiplier actually applied (`0.5..`, may exceed `1.0` when Fortified).
    pub fatigue_mult: f32,
    /// Power-attack multiplier actually applied (`1.0` for light attacks).
    pub power_mult: f32,
    /// Sneak-attack multiplier actually applied (`1.0` if not sneaking or 2H weapon).
    pub sneak_mult: f32,
    /// True when Master Sneak (`100`) sneak-attack bypasses target Armor Rating.
    pub ignores_armor: bool,
    /// Mastery tier of the attacker's weapon skill.
    pub tier: SkillTier,
    /// Optional perk proc (disarm/knockdown/paralyze).
    pub perk_effect: Option<MeleePerkEffect>,
    /// True if the strike was negated by ethereal/ghost immunity.
    pub resisted_ethereal: bool,
    /// True if the weapon was broken (`condition <= 0.0`).
    pub weapon_broken: bool,
}

/// Power attack damage multiplier by direction and mastery tier.
pub fn power_attack_mult(power: Option<PowerDir>, tier: SkillTier) -> f32 {
    match power {
        None => 1.0,
        Some(PowerDir::Stand) => {
            if tier >= SkillTier::Apprentice {
                3.0
            } else {
                2.5
            }
        }
        Some(PowerDir::Forward | PowerDir::Back | PowerDir::Left | PowerDir::Right) => 2.5,
    }
}

/// Sneak-attack damage multiplier for melee strikes based on weapon kind and `sneak_skill` (`C6` + `GAP-02`).
///
/// - Two-handed weapons (`Blade2H`, `Blunt2H`, `Staff`): ALWAYS `1.0` (never receive sneak bonus).
/// - 1H Blade/Blunt & Hand-to-Hand: `6.0×` at Apprentice Sneak (`25+`), `4.0×` at Novice (`< 25`).
///
/// [documented: UESP Oblivion:The Complete Damage Formula, Oblivion:Combat, Oblivion:Sneak]
pub fn melee_sneak_mult(weapon_kind: OblivionWeaponKind, sneak_skill: u8) -> f32 {
    if weapon_kind.is_two_handed() {
        return 1.0;
    }
    let tier = SkillTier::from_skill(sneak_skill);
    if tier >= SkillTier::Apprentice {
        6.0
    } else {
        4.0
    }
}

/// Canonical Oblivion melee swing fatigue cost `[documented: UESP Oblivion:Fatigue, CS Fatigue Game Settings]` (`B42`):
/// - Normal swing: `fFatigueAttackWeaponBase (7.0) + fFatigueAttackWeaponMult (0.1) * weapon_weight`
///   (e.g., Iron Longsword wt 32 -> `10.2`; Hand-to-Hand wt 0 -> `7.0`).
/// - Power attack: normal cost × `fPowerAttackFatiguePenalty (5.0)` (Iron Longsword -> `51.0`).
pub fn melee_fatigue_cost_weighted(
    weapon_kind: OblivionWeaponKind,
    weapon_weight: f32,
    power: Option<PowerDir>,
    _tier: SkillTier,
) -> f32 {
    let wt = if weapon_kind == OblivionWeaponKind::HandToHand {
        0.0
    } else if weapon_weight.is_finite() {
        weapon_weight.max(0.0)
    } else {
        10.0
    };
    let normal = 7.0 + 0.1 * wt;
    if power.is_some() {
        normal * 5.0
    } else {
        normal
    }
}

/// Fatigue cost paid by the attacker on a melee swing (using representative default weight).
pub fn melee_fatigue_cost(weapon_kind: OblivionWeaponKind, power: Option<PowerDir>, tier: SkillTier) -> f32 {
    let default_wt = match weapon_kind {
        OblivionWeaponKind::HandToHand => 0.0,
        k if k.is_two_handed() => 45.0,
        _ => 24.0,
    };
    melee_fatigue_cost_weighted(weapon_kind, default_wt, power, tier)
}

/// Resolves an Oblivion Blade, Blunt, or Hand-to-Hand melee attack.
pub fn resolve_melee_attack(input: &MeleeAttackInput) -> MeleeAttackOutcome {
    let tier = SkillTier::from_skill(input.skill);
    let attacker_fatigue_cost =
        melee_fatigue_cost_weighted(input.weapon_kind, input.weapon_weight, input.power, tier);
    let fatigue_mult = fatigue_damage_mult(input.current_fatigue, input.max_fatigue);
    let power_mult = power_attack_mult(input.power, tier);

    // Ethereal/ghost check: Silver/Daedric/Bound/Enchanted/Poisoned (`GAP-04`) or
    // Hand-to-Hand Journeyman+ (`50+`) bypass `Resist Normal Weapons`.
    let can_hit_ethereal = !input.target_ethereal
        || input.weapon_bypasses_ethereal
        || input.poisoned
        || (input.weapon_kind == OblivionWeaponKind::HandToHand && tier >= SkillTier::Journeyman);
    if !can_hit_ethereal {
        return MeleeAttackOutcome {
            health_damage: 0.0,
            fatigue_damage: 0.0,
            attacker_fatigue_cost,
            fatigue_mult,
            power_mult,
            sneak_mult: 1.0,
            ignores_armor: false,
            tier,
            perk_effect: None,
            resisted_ethereal: true,
            weapon_broken: false,
        };
    }

    let weapon_broken = input.weapon_kind != OblivionWeaponKind::HandToHand && input.condition <= 0.0;
    if weapon_broken {
        return MeleeAttackOutcome {
            health_damage: 0.0,
            fatigue_damage: 0.0,
            attacker_fatigue_cost,
            fatigue_mult,
            power_mult,
            sneak_mult: 1.0,
            ignores_armor: false,
            tier,
            perk_effect: None,
            resisted_ethereal: false,
            weapon_broken: true,
        };
    }

    let sneak_mult = if input.sneak { melee_sneak_mult(input.weapon_kind, input.sneak_skill) } else { 1.0 };
    // Non-stacking rule (`GAP-02`): Sneak and Power Attack never multiply together.
    let combined_mult = power_mult.max(sneak_mult);
    let ignores_armor = input.sneak && sneak_mult > 1.0 && input.sneak_skill >= 100;

    let (health_damage, fatigue_damage) = if input.weapon_kind == OblivionWeaponKind::HandToHand {
        let (mut h2h_hp, _) = hand_to_hand_damage(input.strength, input.skill, input.luck, fatigue_mult);
        if input.target_recoiling && tier >= SkillTier::Master {
            h2h_hp *= 1.5;
        }
        let hp = (h2h_hp * combined_mult).max(0.0);
        let h2h_fat = (1.0 + 0.5 * hp) * if tier >= SkillTier::Apprentice { 1.5 } else { 1.0 };
        (hp, h2h_fat)
    } else {
        let strength = f32::from(input.strength.min(100));
        let mod_skill = luck_modified_skill(input.skill, input.luck);
        let strength_mult = 0.75 + 0.005 * strength; // 0.75 at STR 0 .. 1.25 at STR 100
        let skill_mult = 0.2 + 0.015 * mod_skill; // 0.20 at skill 0 .. 1.70 at skill 100
        let c = input.condition.clamp(0.0, EXPERT_MAX_CONDITION);
        let cond_mult = (0.5 + 0.5 * c).max(0.5);
        // Vanilla WeaponRating = 0.5 * BaseDamage * StrengthMult * SkillMult * CondMult.
        let weapon_rating = 0.5 * input.base_damage.max(0.0) * strength_mult * skill_mult * cond_mult;
        let hp = (weapon_rating * fatigue_mult * combined_mult).max(0.0);
        (hp, 0.0)
    };

    // Directional power-attack mastery perk procs (5% UESP base; Master Paralyze ignores Resist Paralysis).
    let perk_effect = match (input.power, tier) {
        (Some(PowerDir::Left | PowerDir::Right), t) if t >= SkillTier::Journeyman && input.perk_roll < 0.05 => {
            Some(MeleePerkEffect::Disarm)
        }
        (Some(PowerDir::Back), t) if t >= SkillTier::Expert && input.perk_roll < 0.05 => {
            Some(MeleePerkEffect::Knockdown)
        }
        (Some(PowerDir::Forward), t) if t >= SkillTier::Master && input.perk_roll < 0.05 => {
            Some(MeleePerkEffect::Paralyze)
        }
        _ => None,
    };

    MeleeAttackOutcome {
        health_damage,
        fatigue_damage,
        attacker_fatigue_cost,
        fatigue_mult,
        power_mult,
        sneak_mult,
        ignores_armor,
        tier,
        perk_effect,
        resisted_ethereal: false,
        weapon_broken: false,
    }
}

// ---- Active Block, Recoil & Stagger ------------------------------------------

/// What the defender is blocking with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum BlockKind {
    Shield,
    Weapon,
    HandToHand,
}

/// Input parameters for blocking an incoming melee hit in Oblivion.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BlockInput {
    pub incoming_damage: f32,
    pub block_kind: BlockKind,
    /// Defender's `Block` skill (`0..=100`).
    pub block_skill: u8,
    /// Attacker's weapon skill (`0..=100`).
    pub attacker_skill: u8,
    /// True if blocking a power attack.
    pub incoming_power: bool,
    /// Uniform roll in `[0.0, 1.0)` for attacker disarm/knockdown perks.
    pub perk_roll: f32,
    /// Uniform roll in `[0.0, 1.0)` for recoil/stagger triggers.
    pub recoil_roll: f32,
}

/// Outcome of an active Oblivion block.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BlockOutcome {
    /// Damage remaining after block mitigation (before Armor Rating).
    pub remaining_damage: f32,
    /// Fraction of incoming damage mitigated (`0.0..=0.75`).
    pub mitigation_frac: f32,
    /// Fatigue drained from the blocker (`0.0` at Apprentice+ Block).
    pub defender_fatigue_cost: f32,
    /// Whether the blocking shield/weapon loses condition (`false` at Journeyman+ Block).
    pub degrades_equipment: bool,
    /// True if the attacker recoils/staggers off the block.
    pub attacker_recoils: bool,
    /// True if the defender staggers (e.g., low Block skill against power attack).
    pub defender_staggers: bool,
    /// True if Expert/Master Block perk disarms the recoiling attacker.
    pub attacker_disarmed: bool,
    /// True if Master Block perk knocks down the recoiling attacker.
    pub attacker_knocked_down: bool,
}

/// Block damage reduction fraction (`0.0..=0.75`, UESP / 2006 Oblivion canonical curve).
///
/// - Shield: `min(BlockSkill, 75)%` (e.g. Block 5 -> 5%, matching 2006 golden `1.92 -> 1.82 HP`;
///   Block 75..=100 -> 75% cap).
/// - Weapon: `min(BlockSkill * 0.5, 50)%`.
/// - Hand-to-Hand: `min(BlockSkill * 0.25, 25)%`.
pub fn block_mitigation_frac(block_skill: u8, block_kind: BlockKind) -> f32 {
    let s = f32::from(block_skill.min(100)) / 100.0;
    let frac = match block_kind {
        BlockKind::Shield => s.min(0.75),
        BlockKind::Weapon => (0.50 * s).min(0.50),
        BlockKind::HandToHand => (0.25 * s).min(0.25),
    };
    frac.clamp(0.0, 0.75)
}

/// Resolves an active Oblivion block against an incoming melee blow.
pub fn resolve_block(input: &BlockInput) -> BlockOutcome {
    let tier = SkillTier::from_skill(input.block_skill);
    let mitigation_frac = block_mitigation_frac(input.block_skill, input.block_kind);
    let remaining_damage = (input.incoming_damage.max(0.0) * (1.0 - mitigation_frac)).max(0.0);

    // Apprentice (25+): blocking drains no fatigue.
    let defender_fatigue_cost = if tier >= SkillTier::Apprentice {
        0.0
    } else {
        let base = if input.incoming_power { 15.0 } else { 8.0 };
        base * (1.0 - f32::from(input.block_skill) / 50.0).max(0.25)
    };

    // Journeyman (50+): blocking causes no shield/weapon durability loss.
    let degrades_equipment = input.block_kind != BlockKind::HandToHand && tier < SkillTier::Journeyman;

    // Attacker recoil: in 2006 Oblivion, blocking a normal melee blow with a shield
    // reliably recoils the attacker (`4/4` in golden_2006 WPNBlockShieldHeavy); power
    // attacks and weapon/H2H blocks scale with Block vs attacker skill.
    let attacker_recoils = if !input.incoming_power && input.block_kind == BlockKind::Shield {
        true
    } else {
        let skill_delta = (f32::from(input.block_skill) - f32::from(input.attacker_skill)) / 100.0;
        let base_recoil = match input.block_kind {
            BlockKind::Shield => 0.75,
            BlockKind::Weapon => 0.55,
            BlockKind::HandToHand => 0.35,
        };
        let recoil_chance = (base_recoil + 0.25 * skill_delta - if input.incoming_power { 0.25 } else { 0.0 }).clamp(0.05, 0.95);
        input.recoil_roll < recoil_chance
    };

    // Defender staggers only when a Novice takes a power attack without a shield.
    let defender_staggers = input.incoming_power && tier == SkillTier::Novice && input.block_kind != BlockKind::Shield;

    // Expert (75+): disarm chance against recoiling melee attacker.
    let attacker_disarmed = attacker_recoils && tier >= SkillTier::Expert && input.perk_roll < 0.20;
    // Master (100): knockdown chance on recoil.
    let attacker_knocked_down = attacker_recoils && tier >= SkillTier::Master && input.perk_roll < 0.10;

    BlockOutcome {
        remaining_damage,
        mitigation_frac,
        defender_fatigue_cost,
        degrades_equipment,
        attacker_recoils,
        defender_staggers,
        attacker_disarmed,
        attacker_knocked_down,
    }
}

/// Armed attacker recoil duration [observed: 2006 GOG GOTY v1.2.0416 combat/block oracle T270].
pub const OBLIVION_RECOIL_ARMED_SECS: f32 = 1.53;
/// Unarmed attacker recoil duration [observed: 2006 GOG GOTY v1.2.0416 combat/block oracle T270].
pub const OBLIVION_RECOIL_UNARMED_SECS: f32 = 0.85;

/// Resolve a melee block when the caller knows whether the blow came from a weapon.
/// Callers without that information should keep using [`resolve_block`].
pub fn resolve_block_against(input: &BlockInput, attacker_armed: bool) -> BlockOutcome {
    let mut outcome = resolve_block(input);
    let tier = SkillTier::from_skill(input.block_skill);
    // [observed: 2006 GOG GOTY v1.2.0416 combat/block oracle T270] All 75 eligible
    // blocks caused recoil. Bare hands against weapons produced none in eight
    // trials at Block 25 and 50. [design] Apply that exclusion at every tier.
    let eligible = input.block_kind != BlockKind::HandToHand || !attacker_armed;
    outcome.attacker_recoils = eligible;
    if !eligible {
        outcome.mitigation_frac = 0.0;
        outcome.remaining_damage = input.incoming_damage.max(0.0);
    }

    // [observed: 2006 GOG Oblivion.esm GMST fFatigueBlockSkillBase=20.0,
    // fFatigueBlockSkillMult=0.0; T270] Block 5 cost about 19.8, Block 25 cost zero.
    outcome.defender_fatigue_cost = if eligible && tier == SkillTier::Novice {
        // [hypothesis] Linear slope of -0.04 per skill point. [design] Floor at 12.
        (20.0 - 0.04 * f32::from(input.block_skill)).max(12.0)
    } else {
        0.0
    };

    // [documented: CS iPerkBlockDisarmChance] Master shield disarm requires a weapon.
    outcome.attacker_disarmed = input.block_kind == BlockKind::Shield
        && attacker_armed
        && tier == SkillTier::Master
        && input.perk_roll < 0.05;
    outcome.attacker_knocked_down = false;
    outcome
}

// ---- Marksman: Bow Draw Tension & Arrow Ballistics ---------------------------

/// Bow draw tension multiplier in `[BOW_MIN_TENSION, 1.0]`.
pub fn bow_draw_tension(draw_time_secs: f32, full_draw_secs: f32) -> f32 {
    if !draw_time_secs.is_finite() || !full_draw_secs.is_finite() || full_draw_secs <= 0.0 {
        return BOW_MIN_TENSION;
    }
    let t = (draw_time_secs / full_draw_secs).clamp(0.0, 1.0);
    BOW_MIN_TENSION + (1.0 - BOW_MIN_TENSION) * t
}

/// Launch speed scaled by bow draw tension.
pub fn arrow_launch_speed(base_speed: f32, tension: f32) -> f32 {
    (base_speed.max(0.0) * tension.clamp(BOW_MIN_TENSION, 1.0)).max(0.0)
}

/// Steps an arrow projectile by `dt` seconds under gravity (game units, `+Z` up).
pub fn step_arrow_ballistics(pos: [f32; 3], vel: [f32; 3], gravity: f32, dt: f32) -> ([f32; 3], [f32; 3]) {
    if dt <= 0.0 || !dt.is_finite() {
        return (pos, vel);
    }
    let g = gravity.max(0.0);
    let next_vel = [vel[0], vel[1], vel[2] - g * dt];
    let next_pos = [
        pos[0] + vel[0] * dt,
        pos[1] + vel[1] * dt,
        pos[2] + vel[2] * dt - 0.5 * g * dt * dt,
    ];
    (next_pos, next_vel)
}

/// Whether Marksman zoom is unlocked (Journeyman 50+).
pub const fn marksman_can_zoom(marksman_skill: u8) -> bool {
    marksman_skill >= 50
}

/// Whether holding a drawn bow drains fatigue (Novice only; free at Apprentice 25+).
pub const fn marksman_drains_fatigue_on_draw(marksman_skill: u8) -> bool {
    marksman_skill < 25
}

/// Input parameters for resolving an Oblivion arrow impact.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ArrowHitInput {
    pub bow_base_damage: f32,
    pub arrow_base_damage: f32,
    pub marksman_skill: u8,
    /// Attacker's `Sneak` skill (`0..=100`), evaluated at arrow impact time (`C6` + `GAP-02`).
    pub sneak_skill: u8,
    /// Attacker's `Luck` attribute (`0..=100`) for `0.4 * (Luck - 50)` skill offset.
    pub luck: u8,
    pub agility: u8,
    pub bow_condition: f32,
    /// Draw tension (`BOW_MIN_TENSION..=1.0`).
    pub tension: f32,
    /// Sneak state evaluated at the moment of impact (`GAP-02`).
    pub sneak: bool,
    /// True if the arrow itself is enchanted (`GAP-06`: enchanted arrows cannot be recovered).
    pub is_enchanted: bool,
    /// Uniform roll in `[0.0, 1.0)` for Expert knockdown / Master paralyze perks.
    pub perk_roll: f32,
    /// Uniform roll in `[0.0, 1.0)` for arrow recovery.
    pub recovery_roll: f32,
}

impl Default for ArrowHitInput {
    fn default() -> Self {
        Self {
            bow_base_damage: 10.0,
            arrow_base_damage: 6.0,
            marksman_skill: 25,
            sneak_skill: 25,
            luck: 50,
            agility: 50,
            bow_condition: 1.0,
            tension: 1.0,
            sneak: false,
            is_enchanted: false,
            perk_roll: 1.0,
            recovery_roll: 0.5,
        }
    }
}

/// Output of resolving an Oblivion arrow hit.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ArrowHitOutcome {
    pub damage: f32,
    pub sneak_mult: f32,
    /// True when Master Sneak (`100`) sneak-attack bypasses target Armor Rating.
    pub ignores_armor: bool,
    pub tier: SkillTier,
    pub knocked_down: bool,
    pub paralyzed: bool,
    pub recoverable: bool,
}

/// Resolves an Oblivion Marksman arrow hit with draw tension, Luck offset, impact-time
/// Sneak multiplier (`3×` at Apprentice Sneak `25+`, `2×` at Novice, no headshot multiplier
/// per `GAP-06`), and mastery perks (`C6` + `GAP-02` + `GAP-06`).
pub fn resolve_arrow_hit(input: &ArrowHitInput) -> ArrowHitOutcome {
    let tier = SkillTier::from_skill(input.marksman_skill);
    let sneak_tier = SkillTier::from_skill(input.sneak_skill);
    let tension = input.tension.clamp(BOW_MIN_TENSION, 1.0);
    let agility_mult = 0.75 + 0.005 * f32::from(input.agility.min(100));
    let mod_skill = luck_modified_skill(input.marksman_skill, input.luck);
    let skill_mult = 0.2 + 0.015 * mod_skill;
    let bow_cond_mult = (0.5 + 0.5 * input.bow_condition.clamp(0.0, EXPERT_MAX_CONDITION)).max(0.5);
    // Arrows have no condition degradation (1.0 condition factor), while bows use bow_condition.
    let bow_rating = 0.5 * input.bow_base_damage.max(0.0) * agility_mult * skill_mult * bow_cond_mult;
    let arrow_rating = 0.5 * input.arrow_base_damage.max(0.0) * agility_mult * skill_mult;
    let sneak_mult = if input.sneak {
        if sneak_tier >= SkillTier::Apprentice { 3.0 } else { 2.0 }
    } else {
        1.0
    };
    let ignores_armor = input.sneak && input.sneak_skill >= 100;

    let raw = (bow_rating + arrow_rating) * tension * sneak_mult;

    // Master (100): 5% paralyze chance (ignores Resist Paralysis); Expert (75+): 5% knockdown.
    let paralyzed = tier >= SkillTier::Master && input.perk_roll < 0.05;
    let knocked_down = !paralyzed && tier >= SkillTier::Expert && input.perk_roll < 0.05;
    // Enchanted arrows are never recoverable (`GAP-06`).
    let recoverable = !input.is_enchanted && input.recovery_roll < ARROW_RECOVERY_CHANCE;

    ArrowHitOutcome {
        damage: raw.max(0.0),
        sneak_mult,
        ignores_armor,
        tier,
        knocked_down,
        paralyzed,
        recoverable,
    }
}

// ---- Armor Rating (0..=85% cap) ----------------------------------------------

/// A single equipped armor piece contributing to Oblivion Armor Rating.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ArmorPiece {
    /// Base armor rating in display points (TES4 `ARMO.DATA.armor_rating / 100.0`).
    pub base_ar: f32,
    /// `true` for Heavy Armor (uses Heavy Armor skill), `false` for Light Armor.
    pub heavy: bool,
    /// Condition fraction (`0.0..=1.25`; `0.0` is broken and gives 0 AR).
    pub condition: f32,
    /// Base health points from `ARMO.DATA.health`.
    pub max_health: i32,
    /// True for bound/unbreakable armor pieces.
    pub unbreakable: bool,
}

/// Armor Rating contribution of a single piece (`GAP-07`).
///
/// Follows Oblivion's exact `floor`/`ceil` rounding rule:
/// `ceil(floor(base_ar) * (0.35 + 0.0065 * skill) * condition)`
/// (with `1.5×` Light Armor Master perk when `light_master_bonus` is true).
/// Returns `0.0` if broken (`condition <= 0.0`).
/// [documented: UESP Oblivion:Armor]
pub fn piece_armor_rating_exact(
    base_ar: f32,
    armor_skill: u8,
    condition: f32,
    light_master_bonus: bool,
) -> f32 {
    if !base_ar.is_finite() || !condition.is_finite() || base_ar <= 0.0 || condition <= 0.0 {
        return 0.0;
    }
    let base_int = base_ar.floor();
    if base_int <= 0.0 {
        return 0.0;
    }
    let skill = f32::from(armor_skill.min(100));
    let skill_mult = 0.35 + 0.0065 * skill;
    // Original 2006 Oblivion floors per-piece AR (`IronCuirass 10 * 0.3825 = 3.825 -> AR 3`
    // at Heavy Armor 5, matching live Wave 12 `gear_wear.json`: 1.94 HP taken from 2.0 Rat).
    let mut piece = (base_int * skill_mult * condition.clamp(0.0, EXPERT_MAX_CONDITION)).floor();
    if light_master_bonus {
        piece *= 1.5;
    }
    piece
}

/// Armor Rating contribution of a single piece.
///
/// Follows Oblivion's formula: `ceil(floor(base_ar) * (0.35 + 0.0065 * skill) * condition)`.
/// Returns `0.0` if broken (`condition <= 0.0`).
pub fn piece_armor_rating(base_ar: f32, armor_skill: u8, condition: f32) -> f32 {
    piece_armor_rating_exact(base_ar, armor_skill, condition, false)
}

/// Total equipped Oblivion Armor Rating (plus optional Shield magic effect),
/// clamped strictly to `0.0..=85.0`. Applies Light Armor Master (`100`) `+50%` AR
/// when `light_skill >= 100` and the piece is Light Armor (`GAP-07`).
pub fn total_armor_rating(pieces: &[ArmorPiece], heavy_skill: u8, light_skill: u8) -> f32 {
    let any_heavy_worn = pieces.iter().any(|p| p.heavy && p.condition > 0.0);
    let light_master = light_skill >= 100 && !any_heavy_worn;
    let sum: f32 = pieces
        .iter()
        .map(|p| {
            let skill = if p.heavy { heavy_skill } else { light_skill };
            piece_armor_rating_exact(p.base_ar, skill, p.condition, !p.heavy && light_master)
        })
        .sum();
    if !sum.is_finite() {
        return 0.0;
    }
    sum.clamp(0.0, MAX_ARMOR_RATING)
}

/// Applies Oblivion Armor Rating (`0..=85%`) to incoming physical damage.
pub fn apply_armor_rating(raw_damage: f32, armor_rating: f32) -> f32 {
    if !raw_damage.is_finite() || raw_damage <= 0.0 {
        return 0.0;
    }
    let ar = if armor_rating.is_finite() { armor_rating.clamp(0.0, MAX_ARMOR_RATING) } else { 0.0 };
    raw_damage * (1.0 - ar / 100.0)
}

// ---- Durability & Armorer Repair Hammers -------------------------------------

/// Degrades a weapon's condition on a strike or bow shot using Oblivion's exact
/// `fDamageToWeaponPercentage = 0.06 × BaseWeaponDamage` (`GAP-07`).
/// Returns `(new_condition, broke)`.
/// [documented: UESP Oblivion:Weapons]
pub fn degrade_weapon_on_hit(condition: f32, max_health: i32, base_damage: f32, unbreakable: bool) -> (f32, bool) {
    if unbreakable || max_health <= 0 || !condition.is_finite() || !base_damage.is_finite() {
        return (condition.clamp(0.0, EXPERT_MAX_CONDITION), false);
    }
    let before = condition.clamp(0.0, EXPERT_MAX_CONDITION);
    let health_loss = base_damage.max(0.0) * F_DAMAGE_TO_WEAPON_PERCENTAGE;
    let loss = health_loss / max_health as f32;
    let after = (before - loss).max(0.0);
    (after, before > 0.0 && after <= 0.0)
}

/// Oblivion `fDamageToArmorPercentage` GMST default (`9.0` at Apprentice `1.0x`,
/// scaled `1.5x` Novice `<25` -> `13.5x`, `0.5x` Journeyman+ `>=50` -> `4.5x`)
/// [documented: `Oblivion.esm` GMST `fDamageToArmorPercentage = 9.0`; UESP Oblivion:Heavy Armor/Light Armor].
pub const F_DAMAGE_TO_ARMOR_PERCENTAGE: f32 = 9.0;

/// Oblivion armor degradation mastery multiplier by Heavy/Light Armor skill:
/// Novice (`<25`): `1.5x`, Apprentice (`25..50`): `1.0x`, Journeyman+ (`>=50`): `0.5x`
/// [documented: UESP Oblivion:Heavy Armor / Oblivion:Light Armor].
#[inline]
pub const fn armor_wear_skill_mult(armor_skill: u8) -> f32 {
    if armor_skill < 25 {
        1.5
    } else if armor_skill < 50 {
        1.0
    } else {
        0.5
    }
}

/// Degrades an armor piece's condition using Oblivion's skill-scaled
/// `fDamageToArmorPercentage (9.0) * armor_wear_skill_mult(skill) * absorbed_damage`.
/// Example (Wave 12 `gear_wear.json`): Iron Cuirass (`max_health=300`, Heavy Armor 5 = `1.5x`),
/// `2.0` Rat vs `AR 3` (`absorbed=0.06`) -> `0.06 * 9.0 * 1.5 = 0.81` durability loss per hit!
pub fn degrade_armor_on_hit_for_skill(
    condition: f32,
    max_health: i32,
    absorbed_damage: f32,
    armor_skill: u8,
    unbreakable: bool,
    blocked_no_degrade: bool,
) -> (f32, bool) {
    if unbreakable || blocked_no_degrade || max_health <= 0 || !condition.is_finite() || !absorbed_damage.is_finite() {
        return (condition.clamp(0.0, EXPERT_MAX_CONDITION), false);
    }
    let before = condition.clamp(0.0, EXPERT_MAX_CONDITION);
    let mult = F_DAMAGE_TO_ARMOR_PERCENTAGE * armor_wear_skill_mult(armor_skill);
    let loss = (absorbed_damage.max(0.0) * mult) / max_health as f32;
    let after = (before - loss).max(0.0);
    (after, before > 0.0 && after <= 0.0)
}

/// Skill-aware armor degradation roll across equipped `pieces`, using `heavy_skill`/`light_skill`
/// for each piece's mastery multiplier and realistic upper-body hit weighting when partially
/// armored (matches Wave 12 2006 `gear_wear.json`: 4 of 5 rat hits degrade a worn cuirass by
/// `0.81` each).
pub fn degrade_armor_slot_roll_for_skill(
    pieces: &mut [ArmorPiece],
    slot_roll: usize,
    absorbed_damage: f32,
    heavy_skill: u8,
    light_skill: u8,
    blocked_no_degrade: bool,
    reflect_negated: bool,
) -> Option<(usize, bool)> {
    if reflect_negated
        || blocked_no_degrade
        || absorbed_damage <= 0.0
        || !absorbed_damage.is_finite()
        || pieces.is_empty()
    {
        return None;
    }
    // Partial armor sets still allow occasional unarmored grazes (1 in 5 when < 5 slots),
    // while avoiding the flat 1/6 miss bias that left a single cuirass untouched on 4 of 5 hits.
    if pieces.len() < 5 && slot_roll.is_multiple_of(5) {
        return None;
    }
    let idx = slot_roll % pieces.len();
    let piece = &mut pieces[idx];
    let skill = if piece.heavy { heavy_skill } else { light_skill };
    let (next, broke) = degrade_armor_on_hit_for_skill(
        piece.condition,
        piece.max_health,
        absorbed_damage,
        skill,
        piece.unbreakable,
        false,
    );
    piece.condition = next;
    Some((idx, broke))
}

/// Degrades an armor piece's condition by Oblivion's exact `4.5 × AbsorbedDamage` (`GAP-07`).
/// Returns `(new_condition, broke)`.
/// [documented: UESP Oblivion:Armor]
pub fn degrade_armor_on_hit(
    condition: f32,
    max_health: i32,
    absorbed_damage: f32,
    unbreakable: bool,
    blocked_no_degrade: bool,
) -> (f32, bool) {
    if unbreakable || blocked_no_degrade || max_health <= 0 || !condition.is_finite() || !absorbed_damage.is_finite() {
        return (condition.clamp(0.0, EXPERT_MAX_CONDITION), false);
    }
    let before = condition.clamp(0.0, EXPERT_MAX_CONDITION);
    let loss = (absorbed_damage.max(0.0) * ARMOR_ABSORBED_WEAR_MULT) / max_health as f32;
    let after = (before - loss).max(0.0);
    (after, before > 0.0 && after <= 0.0)
}

/// Performs Oblivion's 6-slot hit lottery (`head`, `cuirass`, `hands`, `legs`, `feet`, `shield`):
/// degrades ONLY the rolled slot if occupied, by `4.5 × absorbed_damage` (`GAP-07`).
/// Returns `Some((index, broke))` when an armored slot took wear, or `None` when the rolled
/// slot was unarmored or wear was negated (`reflect >= 100%` or `Block >= 50` block).
pub fn degrade_armor_slot_roll(
    pieces: &mut [ArmorPiece],
    slot_roll: usize,
    absorbed_damage: f32,
    blocked_no_degrade: bool,
    reflect_negated: bool,
) -> Option<(usize, bool)> {
    if reflect_negated || blocked_no_degrade || absorbed_damage <= 0.0 || !absorbed_damage.is_finite() {
        return None;
    }
    let slot = slot_roll % 6;
    let piece = pieces.get_mut(slot)?;
    let (next, broke) = degrade_armor_on_hit(
        piece.condition,
        piece.max_health,
        absorbed_damage,
        piece.unbreakable,
        false,
    );
    piece.condition = next;
    Some((slot, broke))
}

/// Errors returned by [`repair_item_with_hammer`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepairError {
    RequiresJourneymanForEnchanted,
    Unbreakable,
    AlreadyMaxed,
}

impl std::fmt::Display for RepairError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::RequiresJourneymanForEnchanted => {
                f.write_str("Armorer 50 (Journeyman) is required to repair enchanted items")
            }
            Self::Unbreakable => f.write_str("item is unbreakable and cannot be repaired"),
            Self::AlreadyMaxed => {
                f.write_str("item is already at maximum repairable condition for this Armorer skill")
            }
        }
    }
}

impl std::error::Error for RepairError {}

/// Result of a single repair hammer attempt.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RepairResult {
    pub condition_before: f32,
    pub condition_after: f32,
    pub hammer_broke: bool,
    pub hammer_break_chance: f32,
    pub armorer_xp: f32,
}

/// Maximum condition fraction reachable at `armorer_skill`:
/// `1.0` below Expert (75), `1.25` at Expert (75+).
pub const fn max_repair_condition(armorer_skill: u8) -> f32 {
    if armorer_skill >= 75 { EXPERT_MAX_CONDITION } else { NORMAL_MAX_CONDITION }
}

/// Probability that a repair hammer breaks on a single use (`0.0` at Master 100).
pub fn repair_hammer_break_chance(armorer_skill: u8) -> f32 {
    if armorer_skill >= 100 {
        return 0.0;
    }
    (1.0 - f32::from(armorer_skill) / 100.0).clamp(0.0, 1.0)
}

/// Repairs a weapon or armor piece using a Repair Hammer and the player's `Armorer` skill.
///
/// - Journeyman (50+): allows repairing enchanted/magical items.
/// - Expert (75+): allows repairing up to `125%` (`1.25`) condition.
/// - Master (100): repair hammer never breaks (`hammer_break_chance == 0.0`).
pub fn repair_item_with_hammer(
    armorer_skill: u8,
    condition: f32,
    enchanted: bool,
    unbreakable: bool,
    break_roll: f32,
) -> Result<RepairResult, RepairError> {
    if unbreakable {
        return Err(RepairError::Unbreakable);
    }
    if enchanted && armorer_skill < 50 {
        return Err(RepairError::RequiresJourneymanForEnchanted);
    }
    let cap = max_repair_condition(armorer_skill);
    let before = if condition.is_finite() { condition.clamp(0.0, cap) } else { 0.0 };
    if before >= cap - 1e-5 {
        return Err(RepairError::AlreadyMaxed);
    }

    // Condition restored per hammer strike scales smoothly with Armorer skill.
    let gain = 0.05 + 0.002 * f32::from(armorer_skill.min(100)); // +5% .. +25%
    let after = (before + gain).min(cap);
    let hammer_break_chance = repair_hammer_break_chance(armorer_skill);
    let hammer_broke = break_roll < hammer_break_chance;

    Ok(RepairResult {
        condition_before: before,
        condition_after: after,
        hammer_broke,
        hammer_break_chance,
        armorer_xp: 1.5,
    })
}

// ---- Weapon-Coated Poison Charge ---------------------------------------------

/// Single-charge Oblivion poison coating attached to a weapon.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct WeaponPoisonCharge {
    pub poison_id: FormId,
    pub charges: u8,
}

impl WeaponPoisonCharge {
    /// Coats a weapon with `poison_id` (`1` charge in Oblivion).
    pub const fn coat(poison_id: FormId) -> Self {
        Self { poison_id, charges: OBLIVION_POISON_CHARGES }
    }

    /// Consumes the poison on a successful strike, returning the poison FormID.
    pub fn consume_on_hit(&mut self) -> Option<FormId> {
        if self.charges == 0 {
            return None;
        }
        self.charges -= 1;
        Some(self.poison_id)
    }

    /// Clears poison state when the weapon is unequipped.
    pub fn clear_on_unequip(&mut self) {
        self.charges = 0;
    }

    pub const fn is_active(&self) -> bool {
        self.charges > 0
    }
}

// ---- Melee / Archer / Mage Combat AI Decisions -------------------------------

/// Oblivion combat AI archetype.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CombatRole {
    Melee,
    Archer,
    Mage,
}

/// Snapshot of tactical inputs for one Oblivion combat AI tick.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AiCombatContext {
    pub role: CombatRole,
    pub distance: f32,
    pub melee_reach: f32,
    pub preferred_ranged_distance: f32,
    pub fatigue_ratio: f32,
    pub magicka: f32,
    pub cheapest_spell_cost: f32,
    pub enemy_attacking: bool,
    pub enemy_recoiling: bool,
    pub bow_drawn_secs: f32,
    /// Uniform roll in `[0.0, 1.0)`.
    pub roll: f32,
}

/// Tactical decision returned by [`decide_oblivion_combat_ai`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum AiCombatDecision {
    Advance,
    LightAttack,
    PowerAttack(PowerDir),
    Block,
    Recover,
    DrawBow,
    ReleaseArrow { tension: f32 },
    KiteBack,
    Strafe,
    CastSpell,
    BackstepToCastRange,
    FallbackMelee,
}

/// Computes the next tactical combat action for an Oblivion NPC.
pub fn decide_oblivion_combat_ai(ctx: &AiCombatContext) -> AiCombatDecision {
    let reach = ctx.melee_reach.max(64.0);
    let preferred = ctx.preferred_ranged_distance.max(reach * 2.5);
    match ctx.role {
        CombatRole::Melee => {
            if ctx.fatigue_ratio < 0.15 {
                return AiCombatDecision::Recover;
            }
            if ctx.distance > reach {
                return AiCombatDecision::Advance;
            }
            if ctx.enemy_attacking && !ctx.enemy_recoiling && ctx.roll < 0.45 {
                return AiCombatDecision::Block;
            }
            if ctx.enemy_recoiling || (ctx.fatigue_ratio > 0.55 && ctx.roll < 0.30) {
                let dir = if ctx.roll < 0.10 {
                    PowerDir::Forward
                } else if ctx.roll < 0.18 {
                    PowerDir::Back
                } else if ctx.roll < 0.24 {
                    PowerDir::Left
                } else {
                    PowerDir::Stand
                };
                AiCombatDecision::PowerAttack(dir)
            } else {
                AiCombatDecision::LightAttack
            }
        }
        CombatRole::Archer => {
            if ctx.distance < reach * 1.35 {
                return AiCombatDecision::KiteBack;
            }
            if ctx.bow_drawn_secs >= BOW_FULL_DRAW_SECS * 0.85 {
                let tension = bow_draw_tension(ctx.bow_drawn_secs, BOW_FULL_DRAW_SECS);
                AiCombatDecision::ReleaseArrow { tension }
            } else if ctx.bow_drawn_secs <= 0.0 && ctx.roll > 0.85 {
                AiCombatDecision::Strafe
            } else {
                AiCombatDecision::DrawBow
            }
        }
        CombatRole::Mage => {
            if ctx.magicka < ctx.cheapest_spell_cost.max(0.0) {
                return AiCombatDecision::FallbackMelee;
            }
            if ctx.distance < preferred * 0.45 {
                return AiCombatDecision::BackstepToCastRange;
            }
            AiCombatDecision::CastSpell
        }
    }
}

// ---- Oblivion Manifest-Verified Animation, Sheathing & Asset Helpers ---------

/// Character skeleton perspective for Oblivion combat animation clips.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AnimPerspective {
    FirstPerson,
    ThirdPerson,
}

impl AnimPerspective {
    /// Archive folder prefix (`meshes\characters\_1stperson` or `_male`).
    /// [observed: `Oblivion - Meshes.bsa` / `obl-w7-asset-manifest.md`]
    pub const fn folder(self) -> &'static str {
        match self {
            Self::FirstPerson => r"meshes\characters\_1stperson",
            Self::ThirdPerson => r"meshes\characters\_male",
        }
    }

    /// Skeleton NIF path verbatim from `obl-w7-asset-manifest.md`.
    pub const fn skeleton_nif(self) -> &'static str {
        match self {
            Self::FirstPerson => r"meshes\characters\_1stperson\skeleton.nif",
            Self::ThirdPerson => r"meshes\characters\_male\skeleton.nif",
        }
    }
}

/// Spellcasting delivery range matching Oblivion cast `.kf` clips.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SpellCastRange {
    SelfCast,
    Touch,
    Target,
}

/// Logical combat animation slot resolved to a manifest-verified `.kf` path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CombatAnimSlot {
    Idle,
    Equip,
    Unequip,
    AttackLeft,
    AttackRight,
    AttackPower(PowerDir),
    BlockIdle,
    BlockHit,
    BlockAttack,
    Recoil,
    Stagger,
}

/// Minimum Block skill required to unlock Shield Bash (`blockattack.kf`).
/// [documented: UESP Oblivion Block skill perks]
pub const SHIELD_BASH_MIN_BLOCK: u8 = 75;

/// Minimum Hand-to-Hand skill required to strike ghosts / Resist Normal Weapons.
/// [documented: UESP Oblivion Hand to Hand Journeyman perk]
pub const H2H_ETHEREAL_MIN_SKILL: u8 = 50;

/// Carry weight capacity per point of Strength (`Strength * 5.0`).
/// [documented: UESP Oblivion Encumbrance]
pub const CARRY_WEIGHT_PER_STRENGTH: f32 = 5.0;

/// Minimum fatigue level required to recover from a fatigue-collapse knockdown.
/// [design: prevents instant re-collapse oscillation at 0.01 fatigue]
pub const FATIGUE_COLLAPSE_RECOVER_THRESHOLD: f32 = 5.0;

/// Default knockdown duration (seconds) when fatigue hits `<= 0.0`.
/// [design]
pub const FATIGUE_COLLAPSE_MIN_SECS: f32 = 2.0;

/// Whether Shield Bash is unlocked at `block_skill` (`Block >= 75`).
pub const fn can_shield_bash(block_skill: u8) -> bool {
    block_skill >= SHIELD_BASH_MIN_BLOCK
}

/// Skeleton bone/node used for sheathing weapons, quivers, or equipping shields
/// in Oblivion.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SheatheNode {
    /// 1H Blade/Blunt hip mount (falls back to `Weapon` bone if skeleton omits it).
    WeaponHip,
    /// 2H Blade/Blunt, Staff, and Bow back mount.
    WeaponBack,
    /// Arrow quiver back mount used alongside a Bow.
    Quiver,
    /// Left-hand shield attachment bone (`Bip01 L Forearm`).
    LeftForearmShield,
    /// Drawn right-hand weapon node (`Weapon` under `Bip01 R Hand`).
    WeaponHand,
    /// Drawn left-hand bow grip node (`Bip01 L Hand`, consistent across 1P and 3P).
    LeftHand,
}

impl SheatheNode {
    /// Canonical Oblivion NIF skeleton node name.
    pub const fn bone_name(self) -> &'static str {
        match self {
            Self::WeaponHip => "WeaponHip",
            Self::WeaponBack => "WeaponBack",
            Self::Quiver => "Quiver",
            Self::LeftForearmShield => "Bip01 L Forearm",
            Self::WeaponHand => "Weapon",
            Self::LeftHand => "Bip01 L Hand",
        }
    }

    /// Fallback bone name when a rig lacks an optional Oblivion helper node
    /// (for example, FNV-shaped skeletons without `WeaponHip` or `WeaponBack`).
    pub const fn fallback_bone_name(self) -> &'static str {
        match self {
            Self::WeaponHip => "Weapon",
            Self::WeaponBack => "Bip01 Spine2",
            Self::Quiver => "Bip01 Spine2",
            Self::LeftForearmShield => "Bip01 L Forearm",
            Self::WeaponHand => "Bip01 R Hand",
            Self::LeftHand => "Bip01 L Hand",
        }
    }
}

/// Complete mount & shield plan for equipping an [`OblivionWeaponKind`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct WeaponMountPlan {
    pub primary_holster: SheatheNode,
    pub secondary_holster: Option<SheatheNode>,
    pub drawn_bone: SheatheNode,
    pub shield_bone: SheatheNode,
    /// True for 2H Blade/Blunt, Bow, and Staff — equipping these auto-unequips a shield.
    pub auto_unequip_shield: bool,
}

/// Returns the Oblivion sheathing / mounting plan for `kind`.
///
/// - 1H Blade / Blunt -> `WeaponHip` (shields stay on `Bip01 L Forearm`)
/// - 2H Blade / Blunt / Staff -> `WeaponBack` (auto-unequips shield)
/// - Bow -> `WeaponBack` + `Quiver` (auto-unequips shield)
/// - HandToHand -> `WeaponHand` (no holster mesh; shields may remain equipped)
pub const fn sheathe_plan(kind: OblivionWeaponKind) -> WeaponMountPlan {
    match kind {
        OblivionWeaponKind::Blade1H | OblivionWeaponKind::Blunt1H => WeaponMountPlan {
            primary_holster: SheatheNode::WeaponHip,
            secondary_holster: None,
            drawn_bone: SheatheNode::WeaponHand,
            shield_bone: SheatheNode::LeftForearmShield,
            auto_unequip_shield: false,
        },
        OblivionWeaponKind::Blade2H | OblivionWeaponKind::Blunt2H | OblivionWeaponKind::Staff => WeaponMountPlan {
            primary_holster: SheatheNode::WeaponBack,
            secondary_holster: None,
            drawn_bone: SheatheNode::WeaponHand,
            shield_bone: SheatheNode::LeftForearmShield,
            auto_unequip_shield: true,
        },
        OblivionWeaponKind::Bow => WeaponMountPlan {
            primary_holster: SheatheNode::WeaponBack,
            secondary_holster: Some(SheatheNode::Quiver),
            drawn_bone: SheatheNode::LeftHand,
            shield_bone: SheatheNode::LeftForearmShield,
            auto_unequip_shield: true,
        },
        OblivionWeaponKind::HandToHand => WeaponMountPlan {
            primary_holster: SheatheNode::WeaponHand,
            secondary_holster: None,
            drawn_bone: SheatheNode::WeaponHand,
            shield_bone: SheatheNode::LeftForearmShield,
            auto_unequip_shield: false,
        },
    }
}

/// Returns the Oblivion `.kf` animation prefix for a weapon kind.
pub const fn oblivion_anim_prefix(kind: OblivionWeaponKind) -> &'static str {
    match kind {
        OblivionWeaponKind::Blade1H | OblivionWeaponKind::Blunt1H => "onehand",
        OblivionWeaponKind::Blade2H | OblivionWeaponKind::Blunt2H => "twohand",
        OblivionWeaponKind::HandToHand => "handtohand",
        OblivionWeaponKind::Staff => "staff",
        OblivionWeaponKind::Bow => "bow",
    }
}

/// Resolves an exact, manifest-verified Oblivion combat `.kf` path for the given
/// weapon kind, slot, perspective (`_1stperson` or `_male`), and sneaking state.
///
/// Every returned path exists verbatim in `obl-w7-asset-manifest.md`.
/// [observed: `Oblivion - Meshes.bsa` / `obl-w7-asset-manifest.md`]
pub const fn combat_anim_path(
    perspective: AnimPerspective,
    kind: OblivionWeaponKind,
    slot: CombatAnimSlot,
    sneaking: bool,
) -> &'static str {
    match perspective {
        AnimPerspective::FirstPerson => combat_anim_path_1p(kind, slot, sneaking),
        AnimPerspective::ThirdPerson => combat_anim_path_3p(kind, slot, sneaking),
    }
}

const fn combat_anim_path_1p(kind: OblivionWeaponKind, slot: CombatAnimSlot, sneaking: bool) -> &'static str {
    use CombatAnimSlot as S;
    use OblivionWeaponKind as K;
    use PowerDir as P;
    match (kind, slot, sneaking) {
        // ---- 1H Blade/Blunt ----
        (K::Blade1H | K::Blunt1H, S::Idle, false) => r"meshes\characters\_1stperson\onehandidle.kf",
        (K::Blade1H | K::Blunt1H, S::Idle, true) => r"meshes\characters\_1stperson\sneakonehandidle.kf",
        (K::Blade1H | K::Blunt1H, S::Equip, false) => r"meshes\characters\_1stperson\onehandequip.kf",
        (K::Blade1H | K::Blunt1H, S::Equip, true) => r"meshes\characters\_1stperson\sneakonehandequip.kf",
        (K::Blade1H | K::Blunt1H, S::Unequip, false) => r"meshes\characters\_1stperson\onehandunequip.kf",
        (K::Blade1H | K::Blunt1H, S::Unequip, true) => r"meshes\characters\_1stperson\sneakonehandunequip.kf",
        (K::Blade1H | K::Blunt1H, S::AttackLeft, _) => r"meshes\characters\_1stperson\onehandattackleft.kf",
        (K::Blade1H | K::Blunt1H, S::AttackRight, _) => r"meshes\characters\_1stperson\onehandattackright.kf",
        (K::Blade1H | K::Blunt1H, S::AttackPower(_), true) => r"meshes\characters\_1stperson\sneakonehandattackpower.kf",
        (K::Blade1H | K::Blunt1H, S::AttackPower(P::Stand), false) => r"meshes\characters\_1stperson\onehandattackpower.kf",
        (K::Blade1H | K::Blunt1H, S::AttackPower(P::Forward), false) => r"meshes\characters\_1stperson\onehandattackforwardpower.kf",
        (K::Blade1H | K::Blunt1H, S::AttackPower(P::Back), false) => r"meshes\characters\_1stperson\onehandattackbackpower.kf",
        (K::Blade1H | K::Blunt1H, S::AttackPower(P::Left), false) => r"meshes\characters\_1stperson\onehandattackleftpower.kf",
        (K::Blade1H | K::Blunt1H, S::AttackPower(P::Right), false) => r"meshes\characters\_1stperson\onehandattackrightpower.kf",
        (K::Blade1H | K::Blunt1H, S::BlockIdle, _) => r"meshes\characters\_1stperson\onehandblockidle.kf",
        (K::Blade1H | K::Blunt1H, S::BlockHit, _) => r"meshes\characters\_1stperson\onehandblockhit.kf",
        (K::Blade1H | K::Blunt1H, S::BlockAttack, _) => r"meshes\characters\_1stperson\blockattack.kf",
        (K::Blade1H | K::Blunt1H, S::Recoil, _) => r"meshes\characters\_1stperson\onehandrecoil_01.kf",
        (K::Blade1H | K::Blunt1H, S::Stagger, _) => r"meshes\characters\_1stperson\onehandstagger.kf",

        // ---- 2H Blade/Blunt ----
        (K::Blade2H | K::Blunt2H, S::Idle, false) => r"meshes\characters\_1stperson\twohandidle.kf",
        (K::Blade2H | K::Blunt2H, S::Idle, true) => r"meshes\characters\_1stperson\sneaktwohandidle.kf",
        (K::Blade2H | K::Blunt2H, S::Equip, false) => r"meshes\characters\_1stperson\twohandequip.kf",
        (K::Blade2H | K::Blunt2H, S::Equip, true) => r"meshes\characters\_1stperson\sneaktwohandequip.kf",
        (K::Blade2H | K::Blunt2H, S::Unequip, false) => r"meshes\characters\_1stperson\twohandunequip.kf",
        (K::Blade2H | K::Blunt2H, S::Unequip, true) => r"meshes\characters\_1stperson\sneaktwohandunequip.kf",
        (K::Blade2H | K::Blunt2H, S::AttackLeft, _) => r"meshes\characters\_1stperson\twohandattackleft.kf",
        (K::Blade2H | K::Blunt2H, S::AttackRight, _) => r"meshes\characters\_1stperson\twohandattackright.kf",
        (K::Blade2H | K::Blunt2H, S::AttackPower(_), true) => r"meshes\characters\_1stperson\sneaktwohandattackpower.kf",
        (K::Blade2H | K::Blunt2H, S::AttackPower(P::Stand), false) => r"meshes\characters\_1stperson\twohandattackpower.kf",
        (K::Blade2H | K::Blunt2H, S::AttackPower(P::Forward), false) => r"meshes\characters\_1stperson\twohandattackforwardpower.kf",
        (K::Blade2H | K::Blunt2H, S::AttackPower(P::Back), false) => r"meshes\characters\_1stperson\twohandattackbackpower.kf",
        (K::Blade2H | K::Blunt2H, S::AttackPower(P::Left), false) => r"meshes\characters\_1stperson\twohandattackleftpower.kf",
        (K::Blade2H | K::Blunt2H, S::AttackPower(P::Right), false) => r"meshes\characters\_1stperson\twohandattackrightpower.kf",
        (K::Blade2H | K::Blunt2H, S::BlockIdle, _) => r"meshes\characters\_1stperson\twohandblockidle.kf",
        (K::Blade2H | K::Blunt2H, S::BlockHit, _) => r"meshes\characters\_1stperson\twohandblockhit.kf",
        (K::Blade2H | K::Blunt2H, S::BlockAttack, _) => r"meshes\characters\_1stperson\blockattack.kf",
        (K::Blade2H | K::Blunt2H, S::Recoil, _) => r"meshes\characters\_1stperson\twohandrecoil_01.kf",
        (K::Blade2H | K::Blunt2H, S::Stagger, _) => r"meshes\characters\_1stperson\twohandstagger.kf",

        // ---- Hand-to-Hand ----
        (K::HandToHand, S::Idle, false) => r"meshes\characters\_1stperson\handtohandidle.kf",
        (K::HandToHand, S::Idle, true) => r"meshes\characters\_1stperson\sneakhandtohandidle.kf",
        (K::HandToHand, S::Equip, false) => r"meshes\characters\_1stperson\handtohandequip.kf",
        (K::HandToHand, S::Equip, true) => r"meshes\characters\_1stperson\sneakhandtohandequip.kf",
        (K::HandToHand, S::Unequip, false) => r"meshes\characters\_1stperson\handtohandunequip.kf",
        (K::HandToHand, S::Unequip, true) => r"meshes\characters\_1stperson\sneakhandtohandunequip.kf",
        (K::HandToHand, S::AttackLeft, _) => r"meshes\characters\_1stperson\handtohandattackleft.kf",
        (K::HandToHand, S::AttackRight, _) => r"meshes\characters\_1stperson\handtohandattackright.kf",
        (K::HandToHand, S::AttackPower(_), true) => r"meshes\characters\_1stperson\sneakhandtohandattackpower.kf",
        (K::HandToHand, S::AttackPower(P::Stand), false) => r"meshes\characters\_1stperson\handtohandattackpower.kf",
        (K::HandToHand, S::AttackPower(P::Forward), false) => r"meshes\characters\_1stperson\handtohandattackforwardpower.kf",
        (K::HandToHand, S::AttackPower(P::Back), false) => r"meshes\characters\_1stperson\handtohandattackbackpower.kf",
        (K::HandToHand, S::AttackPower(P::Left), false) => r"meshes\characters\_1stperson\handtohandattackleftpower.kf",
        (K::HandToHand, S::AttackPower(P::Right), false) => r"meshes\characters\_1stperson\handtohandattackrightpower.kf",
        (K::HandToHand, S::BlockIdle, _) => r"meshes\characters\_1stperson\handtohandblockidle.kf",
        (K::HandToHand, S::BlockHit, _) => r"meshes\characters\_1stperson\handtohandblockhit.kf",
        (K::HandToHand, S::BlockAttack, _) => r"meshes\characters\_1stperson\handtohandblockattack.kf",
        (K::HandToHand, S::Recoil, _) => r"meshes\characters\_1stperson\handtohandrecoil.kf",
        (K::HandToHand, S::Stagger, _) => r"meshes\characters\_1stperson\handtohandstagger.kf",

        // ---- Staff ----
        (K::Staff, S::Idle, false) => r"meshes\characters\_1stperson\staffidle.kf",
        (K::Staff, S::Idle, true) => r"meshes\characters\_1stperson\sneakstaffidle.kf",
        (K::Staff, S::Equip, false) => r"meshes\characters\_1stperson\staffequip.kf",
        (K::Staff, S::Equip, true) => r"meshes\characters\_1stperson\sneakstaffequip.kf",
        (K::Staff, S::Unequip, false) => r"meshes\characters\_1stperson\staffunequip.kf",
        (K::Staff, S::Unequip, true) => r"meshes\characters\_1stperson\sneakstaffunequip.kf",
        (K::Staff, S::AttackLeft | S::AttackRight | S::AttackPower(_), false) => r"meshes\characters\_1stperson\staffattackright.kf",
        (K::Staff, S::AttackLeft | S::AttackRight | S::AttackPower(_), true) => r"meshes\characters\_1stperson\sneakstaffattackright.kf",
        (K::Staff, S::BlockIdle, false) => r"meshes\characters\_1stperson\staffblockidle.kf",
        (K::Staff, S::BlockIdle, true) => r"meshes\characters\_1stperson\sneakstaffblockidle.kf",
        (K::Staff, S::BlockHit, false) => r"meshes\characters\_1stperson\staffblockhit.kf",
        (K::Staff, S::BlockHit, true) => r"meshes\characters\_1stperson\sneakstaffblockhit.kf",
        (K::Staff, S::BlockAttack, _) => r"meshes\characters\_1stperson\blockattack.kf",
        (K::Staff, S::Recoil | S::Stagger, _) => r"meshes\characters\_1stperson\staffstagger.kf",

        // ---- Bow ----
        (K::Bow, S::Idle, false) => r"meshes\characters\_1stperson\bowidle.kf",
        (K::Bow, S::Idle, true) => r"meshes\characters\_1stperson\sneakbowidle.kf",
        (K::Bow, S::Equip, false) => r"meshes\characters\_1stperson\bowequip.kf",
        (K::Bow, S::Equip, true) => r"meshes\characters\_1stperson\sneakbowequip.kf",
        (K::Bow, S::Unequip, false) => r"meshes\characters\_1stperson\bowunequip.kf",
        (K::Bow, S::Unequip, true) => r"meshes\characters\_1stperson\sneakbowunequip.kf",
        (K::Bow, S::AttackLeft | S::AttackRight | S::AttackPower(_), false) => r"meshes\characters\_1stperson\bowattack.kf",
        (K::Bow, S::AttackLeft | S::AttackRight | S::AttackPower(_), true) => r"meshes\characters\_1stperson\sneakbowattack.kf",
        (K::Bow, S::BlockIdle, _) => r"meshes\characters\_1stperson\bowblockidle.kf",
        (K::Bow, S::BlockHit, _) => r"meshes\characters\_1stperson\bowblockhit.kf",
        (K::Bow, S::BlockAttack, _) => r"meshes\characters\_1stperson\blockattack.kf",
        (K::Bow, S::Recoil | S::Stagger, _) => r"meshes\characters\_1stperson\onehandstagger.kf",
    }
}

const fn combat_anim_path_3p(kind: OblivionWeaponKind, slot: CombatAnimSlot, sneaking: bool) -> &'static str {
    use CombatAnimSlot as S;
    use OblivionWeaponKind as K;
    use PowerDir as P;
    match (kind, slot, sneaking) {
        // ---- 1H Blade/Blunt ----
        (K::Blade1H | K::Blunt1H, S::Idle, false) => r"meshes\characters\_male\onehandidle.kf",
        (K::Blade1H | K::Blunt1H, S::Idle, true) => r"meshes\characters\_male\sneakonehandidle.kf",
        (K::Blade1H | K::Blunt1H, S::Equip, false) => r"meshes\characters\_male\onehandequip.kf",
        (K::Blade1H | K::Blunt1H, S::Equip, true) => r"meshes\characters\_male\sneakonehandequip.kf",
        (K::Blade1H | K::Blunt1H, S::Unequip, false) => r"meshes\characters\_male\onehandunequip.kf",
        (K::Blade1H | K::Blunt1H, S::Unequip, true) => r"meshes\characters\_male\sneakonehandunequip.kf",
        (K::Blade1H | K::Blunt1H, S::AttackLeft, _) => r"meshes\characters\_male\onehandattackleft.kf",
        (K::Blade1H | K::Blunt1H, S::AttackRight, _) => r"meshes\characters\_male\onehandattackright.kf",
        (K::Blade1H | K::Blunt1H, S::AttackPower(_), true) => r"meshes\characters\_male\sneakonehandattackpower.kf",
        (K::Blade1H | K::Blunt1H, S::AttackPower(P::Stand), false) => r"meshes\characters\_male\onehandattackpower.kf",
        (K::Blade1H | K::Blunt1H, S::AttackPower(P::Forward), false) => r"meshes\characters\_male\onehandattackforwardpower.kf",
        (K::Blade1H | K::Blunt1H, S::AttackPower(P::Back), false) => r"meshes\characters\_male\onehandattackbackpower.kf",
        (K::Blade1H | K::Blunt1H, S::AttackPower(P::Left), false) => r"meshes\characters\_male\onehandattackleftpower.kf",
        (K::Blade1H | K::Blunt1H, S::AttackPower(P::Right), false) => r"meshes\characters\_male\onehandattackrightpower.kf",
        (K::Blade1H | K::Blunt1H, S::BlockIdle, _) => r"meshes\characters\_male\onehandblockidle.kf",
        (K::Blade1H | K::Blunt1H, S::BlockHit, _) => r"meshes\characters\_male\onehandblockhit.kf",
        (K::Blade1H | K::Blunt1H, S::BlockAttack, _) => r"meshes\characters\_male\blockattack.kf",
        (K::Blade1H | K::Blunt1H, S::Recoil, _) => r"meshes\characters\_male\onehandrecoil_01.kf",
        (K::Blade1H | K::Blunt1H, S::Stagger, _) => r"meshes\characters\_male\onehandstagger.kf",

        // ---- 2H Blade/Blunt ----
        (K::Blade2H | K::Blunt2H, S::Idle, false) => r"meshes\characters\_male\twohandidle.kf",
        (K::Blade2H | K::Blunt2H, S::Idle, true) => r"meshes\characters\_male\sneaktwohandidle.kf",
        (K::Blade2H | K::Blunt2H, S::Equip, false) => r"meshes\characters\_male\twohandequip.kf",
        (K::Blade2H | K::Blunt2H, S::Equip, true) => r"meshes\characters\_male\sneaktwohandequip.kf",
        (K::Blade2H | K::Blunt2H, S::Unequip, false) => r"meshes\characters\_male\twohandunequip.kf",
        (K::Blade2H | K::Blunt2H, S::Unequip, true) => r"meshes\characters\_male\sneaktwohandunequip.kf",
        (K::Blade2H | K::Blunt2H, S::AttackLeft, _) => r"meshes\characters\_male\twohandattackleft.kf",
        (K::Blade2H | K::Blunt2H, S::AttackRight, _) => r"meshes\characters\_male\twohandattackright.kf",
        (K::Blade2H | K::Blunt2H, S::AttackPower(_), true) => r"meshes\characters\_male\sneaktwohandattackpower.kf",
        (K::Blade2H | K::Blunt2H, S::AttackPower(P::Stand), false) => r"meshes\characters\_male\twohandattackpower.kf",
        (K::Blade2H | K::Blunt2H, S::AttackPower(P::Forward), false) => r"meshes\characters\_male\twohandattackforwardpower.kf",
        (K::Blade2H | K::Blunt2H, S::AttackPower(P::Back), false) => r"meshes\characters\_male\twohandattackbackpower.kf",
        (K::Blade2H | K::Blunt2H, S::AttackPower(P::Left), false) => r"meshes\characters\_male\twohandattackleftpower.kf",
        (K::Blade2H | K::Blunt2H, S::AttackPower(P::Right), false) => r"meshes\characters\_male\twohandattackrightpower.kf",
        (K::Blade2H | K::Blunt2H, S::BlockIdle, _) => r"meshes\characters\_male\twohandblockidle.kf",
        (K::Blade2H | K::Blunt2H, S::BlockHit, _) => r"meshes\characters\_male\twohandblockhit.kf",
        (K::Blade2H | K::Blunt2H, S::BlockAttack, _) => r"meshes\characters\_male\blockattack.kf",
        (K::Blade2H | K::Blunt2H, S::Recoil, _) => r"meshes\characters\_male\twohandrecoil_01.kf",
        (K::Blade2H | K::Blunt2H, S::Stagger, _) => r"meshes\characters\_male\twohandstagger.kf",

        // ---- Hand-to-Hand ----
        (K::HandToHand, S::Idle, false) => r"meshes\characters\_male\handtohandidle.kf",
        (K::HandToHand, S::Idle, true) => r"meshes\characters\_male\sneakhandtohandidle.kf",
        (K::HandToHand, S::Equip, false) => r"meshes\characters\_male\handtohandequip.kf",
        (K::HandToHand, S::Equip, true) => r"meshes\characters\_male\sneakhandtohandequip.kf",
        (K::HandToHand, S::Unequip, false) => r"meshes\characters\_male\handtohandunequip.kf",
        (K::HandToHand, S::Unequip, true) => r"meshes\characters\_male\sneakhandtohandunequip.kf",
        (K::HandToHand, S::AttackLeft, _) => r"meshes\characters\_male\handtohandattackleft.kf",
        (K::HandToHand, S::AttackRight, _) => r"meshes\characters\_male\handtohandattackright.kf",
        (K::HandToHand, S::AttackPower(_), true) => r"meshes\characters\_male\sneakhandtohandattackpower.kf",
        (K::HandToHand, S::AttackPower(P::Stand), false) => r"meshes\characters\_male\handtohandattackpower.kf",
        (K::HandToHand, S::AttackPower(P::Forward), false) => r"meshes\characters\_male\handtohandattackforwardpower.kf",
        (K::HandToHand, S::AttackPower(P::Back), false) => r"meshes\characters\_male\handtohandattackbackpower.kf",
        (K::HandToHand, S::AttackPower(P::Left), false) => r"meshes\characters\_male\handtohandattackleftpower.kf",
        (K::HandToHand, S::AttackPower(P::Right), false) => r"meshes\characters\_male\handtohandattackrightpower.kf",
        (K::HandToHand, S::BlockIdle, _) => r"meshes\characters\_male\handtohandblockidle.kf",
        (K::HandToHand, S::BlockHit, _) => r"meshes\characters\_male\handtohandblockhit.kf",
        (K::HandToHand, S::BlockAttack, _) => r"meshes\characters\_male\handtohandblockattack.kf",
        (K::HandToHand, S::Recoil, _) => r"meshes\characters\_male\handtohandrecoil.kf",
        (K::HandToHand, S::Stagger, _) => r"meshes\characters\_male\handtohandstagger.kf",

        // ---- Staff ----
        (K::Staff, S::Idle, false) => r"meshes\characters\_male\staffidle.kf",
        (K::Staff, S::Idle, true) => r"meshes\characters\_male\sneakstaffidle.kf",
        (K::Staff, S::Equip, false) => r"meshes\characters\_male\staffequip.kf",
        (K::Staff, S::Equip, true) => r"meshes\characters\_male\sneakstaffequip.kf",
        (K::Staff, S::Unequip, false) => r"meshes\characters\_male\staffunequip.kf",
        (K::Staff, S::Unequip, true) => r"meshes\characters\_male\sneakstaffunequip.kf",
        (K::Staff, S::AttackLeft | S::AttackRight | S::AttackPower(_), false) => r"meshes\characters\_male\staffattackright.kf",
        (K::Staff, S::AttackLeft | S::AttackRight | S::AttackPower(_), true) => r"meshes\characters\_male\sneakstaffattackright.kf",
        (K::Staff, S::BlockIdle, false) => r"meshes\characters\_male\staffblockidle.kf",
        (K::Staff, S::BlockIdle, true) => r"meshes\characters\_male\sneakstaffblockidle.kf",
        (K::Staff, S::BlockHit, false) => r"meshes\characters\_male\staffblockhit.kf",
        (K::Staff, S::BlockHit, true) => r"meshes\characters\_male\sneakstaffblockhit.kf",
        (K::Staff, S::BlockAttack, _) => r"meshes\characters\_male\blockattack.kf",
        (K::Staff, S::Recoil | S::Stagger, _) => r"meshes\characters\_male\staffstagger.kf",

        // ---- Bow ----
        (K::Bow, S::Idle, false) => r"meshes\characters\_male\bowidle.kf",
        (K::Bow, S::Idle, true) => r"meshes\characters\_male\sneakbowidle.kf",
        (K::Bow, S::Equip, false) => r"meshes\characters\_male\bowequip.kf",
        (K::Bow, S::Equip, true) => r"meshes\characters\_male\sneakbowequip.kf",
        (K::Bow, S::Unequip, false) => r"meshes\characters\_male\bowunequip.kf",
        (K::Bow, S::Unequip, true) => r"meshes\characters\_male\sneakbowunequip.kf",
        (K::Bow, S::AttackLeft | S::AttackRight | S::AttackPower(_), false) => r"meshes\characters\_male\bowattack.kf",
        (K::Bow, S::AttackLeft | S::AttackRight | S::AttackPower(_), true) => r"meshes\characters\_male\sneakbowattack.kf",
        (K::Bow, S::BlockIdle, _) => r"meshes\characters\_male\bowblockidle.kf",
        (K::Bow, S::BlockHit, _) => r"meshes\characters\_male\bowblockhit.kf",
        (K::Bow, S::BlockAttack, _) => r"meshes\characters\_male\blockattack.kf",
        (K::Bow, S::Recoil | S::Stagger, _) => r"meshes\characters\_male\onehandstagger.kf",
    }
}

/// Resolves an exact, manifest-verified Oblivion spellcasting `.kf` path.
pub const fn spell_cast_anim_path(
    perspective: AnimPerspective,
    range: SpellCastRange,
    one_hand_weapon: bool,
) -> &'static str {
    use AnimPerspective as A;
    use SpellCastRange as R;
    match (perspective, range, one_hand_weapon) {
        (A::FirstPerson, R::SelfCast, false) => r"meshes\characters\_1stperson\castself.kf",
        (A::FirstPerson, R::Touch, false) => r"meshes\characters\_1stperson\casttouch.kf",
        (A::FirstPerson, R::Target, false) => r"meshes\characters\_1stperson\casttarget.kf",
        (A::FirstPerson, R::SelfCast, true) => r"meshes\characters\_1stperson\onehandcastself.kf",
        (A::FirstPerson, R::Touch, true) => r"meshes\characters\_1stperson\onehandcasttouch.kf",
        (A::FirstPerson, R::Target, true) => r"meshes\characters\_1stperson\onehandcasttarget.kf",
        (A::ThirdPerson, R::SelfCast, false) => r"meshes\characters\_male\castself.kf",
        (A::ThirdPerson, R::Touch, false) => r"meshes\characters\_male\casttouch.kf",
        (A::ThirdPerson, R::Target, false) => r"meshes\characters\_male\casttarget.kf",
        (A::ThirdPerson, R::SelfCast, true) => r"meshes\characters\_male\onehandcastself.kf",
        (A::ThirdPerson, R::Touch, true) => r"meshes\characters\_male\onehandcasttouch.kf",
        (A::ThirdPerson, R::Target, true) => r"meshes\characters\_male\onehandcasttarget.kf",
    }
}

/// Resolves generic shield block `.kf` clip (`blockidle.kf` / `blockhit.kf` / `blockattack.kf`).
pub const fn shield_block_anim_path(perspective: AnimPerspective, slot: CombatAnimSlot) -> Option<&'static str> {
    use AnimPerspective as A;
    use CombatAnimSlot as S;
    match (perspective, slot) {
        (A::FirstPerson, S::BlockIdle) => Some(r"meshes\characters\_1stperson\blockidle.kf"),
        (A::FirstPerson, S::BlockHit) => Some(r"meshes\characters\_1stperson\blockhit.kf"),
        (A::FirstPerson, S::BlockAttack) => Some(r"meshes\characters\_1stperson\blockattack.kf"),
        (A::ThirdPerson, S::BlockIdle) => Some(r"meshes\characters\_male\blockidle.kf"),
        (A::ThirdPerson, S::BlockHit) => Some(r"meshes\characters\_male\blockhit.kf"),
        (A::ThirdPerson, S::BlockAttack) => Some(r"meshes\characters\_male\blockattack.kf"),
        _ => None,
    }
}

// ---- Manifest-Verified `AMMO.MODL` Arrow NIFs --------------------------------

/// All 17 distinct vanilla Oblivion `AMMO.MODL` NIF paths verified verbatim in
/// `obl-w7-asset-manifest.md`. ZERO synthetic mesh primitives are ever allowed.
pub const AMMO_ARROW_NIFS: &[&str] = &[
    r"meshes\weapons\amber\arrow.nif",
    r"meshes\weapons\bone\arrow.nif",
    r"meshes\weapons\daedric\arrow.nif",
    r"meshes\weapons\darkseducer\arrow.nif",
    r"meshes\weapons\dwarven\arrow.nif",
    r"meshes\weapons\ebony\arrow.nif",
    r"meshes\weapons\ebony\arrowroseofsithis.nif",
    r"meshes\weapons\elven\arrow.nif",
    r"meshes\weapons\glass\arrow.nif",
    r"meshes\weapons\goldensaint\arrow.nif",
    r"meshes\weapons\gromite\gromitequiver.nif",
    r"meshes\weapons\iron\arrow.nif",
    r"meshes\weapons\madness\arrow.nif",
    r"meshes\weapons\se32ghostlydagger\se32ghostlyarrow.nif",
    r"meshes\weapons\silver\arrow.nif",
    r"meshes\weapons\steel\arrow.nif",
    r"meshes\weapons\steel\keyshapedarrow.nif",
];

/// Default iron arrow NIF path (verified verbatim in `obl-w7-asset-manifest.md`).
pub const DEFAULT_ARROW_NIF: &str = r"meshes\weapons\iron\arrow.nif";

/// Returns `true` if `path` (case-insensitive, `/` normalized to `\`) matches one
/// of the 17 manifest-verified Oblivion `AMMO.MODL` NIF paths.
pub fn is_verified_arrow_nif(path: &str) -> bool {
    let normalized = path.replace('/', "\\").to_ascii_lowercase();
    AMMO_ARROW_NIFS.iter().any(|p| *p == normalized)
}

// ---- Manifest-Verified Combat SFX Helpers ------------------------------------

/// Weapon swing `swish` SFX verbatim from `obl-w7-asset-manifest.md`
/// (`sound\fx\wpn\swish\{hand,small,medium,large}\...` — NOT `swing`!).
pub const fn weapon_swish_sfx(kind: OblivionWeaponKind, variant: u8) -> &'static str {
    match kind {
        OblivionWeaponKind::HandToHand => match variant % 3 {
            0 => r"sound\fx\wpn\swish\hand\wpn_swishhand_01.wav",
            1 => r"sound\fx\wpn\swish\hand\wpn_swishhand_02.wav",
            _ => r"sound\fx\wpn\swish\hand\wpn_swishhand_03.wav",
        },
        OblivionWeaponKind::Blade1H | OblivionWeaponKind::Blunt1H | OblivionWeaponKind::Staff => match variant % 3 {
            0 => r"sound\fx\wpn\swish\medium\wpn_swish_medium_01.wav",
            1 => r"sound\fx\wpn\swish\medium\wpn_swish_medium_02.wav",
            _ => r"sound\fx\wpn\swish\medium\wpn_swish_medium_03.wav",
        },
        OblivionWeaponKind::Blade2H | OblivionWeaponKind::Blunt2H => r"sound\fx\wpn\swish\large\wpn_swish_large_01.wav",
        OblivionWeaponKind::Bow => match variant % 3 {
            0 => r"sound\fx\wpn\swish\small\wpn_swish_small_01.wav",
            1 => r"sound\fx\wpn\swish\small\wpn_swish_small_02.wav",
            _ => r"sound\fx\wpn\swish\small\wpn_swish_small_03.wav",
        },
    }
}

/// Weapon impact SFX verbatim from `obl-w7-asset-manifest.md`.
pub const fn weapon_hit_sfx(kind: OblivionWeaponKind, flesh: bool, enchanted: bool, variant: u8) -> &'static str {
    match (kind, flesh, enchanted) {
        (OblivionWeaponKind::Blade1H | OblivionWeaponKind::Blade2H, true, true) => match variant % 3 {
            0 => r"sound\fx\wpn\weaponhit\bladefleshenchanted\wpn_hit_bladeflesh_enchanted_01.wav",
            1 => r"sound\fx\wpn\weaponhit\bladefleshenchanted\wpn_hit_bladeflesh_enchanted_02.wav",
            _ => r"sound\fx\wpn\weaponhit\bladefleshenchanted\wpn_hit_bladeflesh_enchanted_03.wav",
        },
        (OblivionWeaponKind::Blade1H | OblivionWeaponKind::Blade2H, true, false) => match variant % 3 {
            0 => r"sound\fx\wpn\weaponhit\bladeflesh\wpn_hit_bladeflesh_01.wav",
            1 => r"sound\fx\wpn\weaponhit\bladeflesh\wpn_hit_bladeflesh_02.wav",
            _ => r"sound\fx\wpn\weaponhit\bladeflesh\wpn_hit_bladeflesh_03.wav",
        },
        (OblivionWeaponKind::Blade1H | OblivionWeaponKind::Blade2H, false, _) => match variant % 4 {
            0 => r"sound\fx\wpn\weaponhit\blade\wpn_hit_blade_01.wav",
            1 => r"sound\fx\wpn\weaponhit\blade\wpn_hit_blade_02.wav",
            2 => r"sound\fx\wpn\weaponhit\blade\wpn_hit_blade_03.wav",
            _ => r"sound\fx\wpn\weaponhit\blade\wpn_hit_blade_04.wav",
        },
        (OblivionWeaponKind::Blunt1H | OblivionWeaponKind::Blunt2H | OblivionWeaponKind::Staff, true, true) => {
            match variant % 4 {
                0 => r"sound\fx\wpn\weaponhit\bluntfleshenchanted\wpn_hit_bluntflesh_enchanted_01.wav",
                1 => r"sound\fx\wpn\weaponhit\bluntfleshenchanted\wpn_hit_bluntflesh_enchanted_02.wav",
                2 => r"sound\fx\wpn\weaponhit\bluntfleshenchanted\wpn_hit_bluntflesh_enchanted_03.wav",
                _ => r"sound\fx\wpn\weaponhit\bluntfleshenchanted\wpn_hit_bluntflesh_enchanted_04.wav",
            }
        }
        (OblivionWeaponKind::Blunt1H | OblivionWeaponKind::Blunt2H | OblivionWeaponKind::Staff, true, false) => {
            match variant % 4 {
                0 => r"sound\fx\wpn\weaponhit\bluntflesh\wpn_hit_bluntflesh_01.wav",
                1 => r"sound\fx\wpn\weaponhit\bluntflesh\wpn_hit_bluntflesh_02.wav",
                2 => r"sound\fx\wpn\weaponhit\bluntflesh\wpn_hit_bluntflesh_03.wav",
                _ => r"sound\fx\wpn\weaponhit\bluntflesh\wpn_hit_bluntflesh_04.wav",
            }
        }
        (OblivionWeaponKind::Blunt1H | OblivionWeaponKind::Blunt2H | OblivionWeaponKind::Staff, false, _) => {
            match variant % 4 {
                0 => r"sound\fx\wpn\weaponhit\blunt\wpn_hit_blunt_01.wav",
                1 => r"sound\fx\wpn\weaponhit\blunt\wpn_hit_blunt_02.wav",
                2 => r"sound\fx\wpn\weaponhit\blunt\wpn_hit_blunt_03.wav",
                _ => r"sound\fx\wpn\weaponhit\blunt\wpn_hit_blunt_04.wav",
            }
        }
        (OblivionWeaponKind::HandToHand, _, _) => match variant % 4 {
            0 => r"sound\fx\wpn\weaponhit\hand\wpn_hit_hand_01.wav",
            1 => r"sound\fx\wpn\weaponhit\hand\wpn_hit_hand_02.wav",
            2 => r"sound\fx\wpn\weaponhit\hand\wpn_hit_hand_03.wav",
            _ => r"sound\fx\wpn\weaponhit\hand\wpn_hit_hand_04.wav",
        },
        (OblivionWeaponKind::Bow, _, _) => bow_impact_sfx(variant),
    }
}

/// Weapon draw / unsheathe SFX verbatim from `obl-w7-asset-manifest.md`.
pub const fn weapon_draw_sfx(kind: OblivionWeaponKind, enchanted: bool) -> &'static str {
    match (kind, enchanted) {
        (OblivionWeaponKind::Blade1H, true) => r"sound\fx\wpn\wpn_blade1hand_equip_enchanted.wav",
        (OblivionWeaponKind::Blade1H, false) => r"sound\fx\wpn\longbladout.wav",
        (OblivionWeaponKind::Blade2H, true) => r"sound\fx\wpn\wpn_blade2hand_equip_enchanted.wav",
        (OblivionWeaponKind::Blade2H, false) => r"sound\fx\wpn\wpn_blade2hand_equip.wav",
        (OblivionWeaponKind::Blunt1H, true) => r"sound\fx\wpn\wpn_blunt1hand_equip_enchanted.wav",
        (OblivionWeaponKind::Blunt1H, false) => r"sound\fx\wpn\tes4-combat-blunt1handready.wav",
        (OblivionWeaponKind::Blunt2H, true) => r"sound\fx\wpn\wpn_blunt2hand_equip_enchanted.wav",
        (OblivionWeaponKind::Blunt2H, false) => r"sound\fx\wpn\wpn_blunt2hand_equip.wav",
        (OblivionWeaponKind::Staff, _) => r"sound\fx\wpn\tes4-combat-staff_ready.wav",
        (OblivionWeaponKind::Bow, _) => r"sound\fx\wpn\wpn_bow_equip.wav",
        (OblivionWeaponKind::HandToHand, _) => r"sound\fx\wpn\swish\hand\wpn_swishhand_01.wav",
    }
}

/// Weapon sheathe / unequip SFX verbatim from `obl-w7-asset-manifest.md`.
pub const fn weapon_sheathe_sfx(kind: OblivionWeaponKind) -> &'static str {
    match kind {
        OblivionWeaponKind::Blade1H => r"sound\fx\wpn\longbladaway.wav",
        OblivionWeaponKind::Blade2H => r"sound\fx\wpn\wpn_blade2hand_unequip.wav",
        OblivionWeaponKind::Blunt1H => r"sound\fx\wpn\tes4-combat-blunt1handsheath.wav",
        OblivionWeaponKind::Blunt2H => r"sound\fx\wpn\wpn_blunt2hand_unequip.wav",
        OblivionWeaponKind::Staff => r"sound\fx\wpn\tes4-combat-staff_sheath.wav",
        OblivionWeaponKind::Bow => r"sound\fx\wpn\wpn_bow_unequip.wav",
        OblivionWeaponKind::HandToHand => r"sound\fx\wpn\swish\hand\wpn_swishhand_02.wav",
    }
}

/// Block clang SFX verbatim from `obl-w7-asset-manifest.md`.
pub const fn block_clang_sfx(block_kind: BlockKind, heavy_shield: bool, variant: u8) -> &'static str {
    match (block_kind, heavy_shield) {
        (BlockKind::Shield, true) => match variant % 3 {
            0 => r"sound\fx\wpn\weaponblock\shieldheavy\wpn_block_shield_h_01.wav",
            1 => r"sound\fx\wpn\weaponblock\shieldheavy\wpn_block_shield_h_02.wav",
            _ => r"sound\fx\wpn\weaponblock\shieldheavy\wpn_block_shield_h_03.wav",
        },
        (BlockKind::Shield, false) => match variant % 3 {
            0 => r"sound\fx\wpn\weaponblock\shieldlight\wpn_block_shield_l_01.wav",
            1 => r"sound\fx\wpn\weaponblock\shieldlight\wpn_block_shield_l_02.wav",
            _ => r"sound\fx\wpn\weaponblock\shieldlight\wpn_block_shield_l_03.wav",
        },
        (BlockKind::Weapon, _) => match variant % 3 {
            0 => r"sound\fx\wpn\weaponblock\blade\wpn_block_blade_01.wav",
            1 => r"sound\fx\wpn\weaponblock\blade\wpn_block_blade_02.wav",
            _ => r"sound\fx\wpn\weaponblock\blade\wpn_block_blade_03.wav",
        },
        (BlockKind::HandToHand, _) => match variant % 3 {
            0 => r"sound\fx\wpn\weaponblock\hand\wpn_block_hand_01.wav",
            1 => r"sound\fx\wpn\weaponblock\hand\wpn_block_hand_02.wav",
            _ => r"sound\fx\wpn\weaponblock\hand\wpn_block_hand_03.wav",
        },
    }
}

/// Armor hit SFX verbatim from `obl-w7-asset-manifest.md`.
pub const fn armor_hit_sfx(heavy: bool, variant: u8) -> &'static str {
    if heavy {
        match variant % 6 {
            0 => r"sound\fx\phy\combat\armorhit\heavy\phy_armorhit_h_01.wav",
            1 => r"sound\fx\phy\combat\armorhit\heavy\phy_armorhit_h_02.wav",
            2 => r"sound\fx\phy\combat\armorhit\heavy\phy_armorhit_h_03.wav",
            3 => r"sound\fx\phy\combat\armorhit\heavy\phy_armorhit_h_04.wav",
            4 => r"sound\fx\phy\combat\armorhit\heavy\phy_armorhit_h_05.wav",
            _ => r"sound\fx\phy\combat\armorhit\heavy\phy_armorhit_h_06.wav",
        }
    } else {
        match variant % 6 {
            0 => r"sound\fx\phy\combat\armorhit\light\phy_armorhit_l_01.wav",
            1 => r"sound\fx\phy\combat\armorhit\light\phy_armorhit_l_02.wav",
            2 => r"sound\fx\phy\combat\armorhit\light\phy_armorhit_l_03.wav",
            3 => r"sound\fx\phy\combat\armorhit\light\phy_armorhit_l_04.wav",
            4 => r"sound\fx\phy\combat\armorhit\light\phy_armorhit_l_05.wav",
            _ => r"sound\fx\phy\combat\armorhit\light\phy_armorhit_l_06.wav",
        }
    }
}

/// Bow draw SFX verbatim from `obl-w7-asset-manifest.md`.
pub const fn bow_draw_sfx() -> &'static str {
    r"sound\fx\wpn\wpn_bowdraw.wav"
}

/// Bow release SFX verbatim from `obl-w7-asset-manifest.md`.
pub const fn bow_release_sfx() -> &'static str {
    r"sound\fx\wpn\wpn_bowshoot.wav"
}

/// Arrow impact SFX verbatim from `obl-w7-asset-manifest.md`.
pub const fn bow_impact_sfx(variant: u8) -> &'static str {
    match variant % 3 {
        0 => r"sound\fx\wpn\weaponhit\arrow\wpn_hit_arrow_01.wav",
        1 => r"sound\fx\wpn\weaponhit\arrow\wpn_hit_arrow_02.wav",
        _ => r"sound\fx\wpn\weaponhit\arrow\wpn_hit_arrow_03.wav",
    }
}

/// Bodyfall / knockdown SFX verbatim from `obl-w7-asset-manifest.md`.
pub const fn bodyfall_sfx(heavy: bool, variant: u8) -> &'static str {
    if heavy {
        match variant % 3 {
            0 => r"sound\fx\phy\bodyfall\heavy\phy_bodyfall_h_01.wav",
            1 => r"sound\fx\phy\bodyfall\heavy\phy_bodyfall_h_02.wav",
            _ => r"sound\fx\phy\bodyfall\heavy\phy_bodyfall_h_03.wav",
        }
    } else {
        match variant % 3 {
            0 => r"sound\fx\phy\bodyfall\medium\phy_bodyfall_m_01.wav",
            1 => r"sound\fx\phy\bodyfall\medium\phy_bodyfall_m_02.wav",
            _ => r"sound\fx\phy\bodyfall\medium\phy_bodyfall_m_03.wav",
        }
    }
}

/// Repair hammer SFX verbatim from `obl-w7-asset-manifest.md`.
pub const fn repair_hammer_sfx(hammer_broke: bool) -> &'static str {
    if hammer_broke {
        r"sound\fx\ui\ui_armorweapon_repairbreak.wav"
    } else {
        r"sound\fx\ui\ui_armorweapon_repair.wav"
    }
}

/// Poison application / impact SFX verbatim from `obl-w7-asset-manifest.md`.
pub const fn poison_apply_sfx() -> &'static str {
    r"sound\fx\spl\spl_poison_cast.wav"
}

pub const fn poison_hit_sfx() -> &'static str {
    r"sound\fx\spl\spl_poison_hit.wav"
}

// ---- Ghost / Resist Normal Weapons, Fatigue Collapse & Encumbrance -----------

/// Weapon material tier for Oblivion's `Resist Normal Weapons` (Ghost) immunity rule.
/// [documented: UESP Oblivion Resist Normal Weapons]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum OblivionWeaponMaterial {
    Normal,
    Silver,
    Daedric,
    Bound,
    Enchanted,
    Magic,
}

/// Returns `true` if an attack bypasses `Resist Normal Weapons` (Ghost immunity):
/// Silver, Daedric, Bound, Enchanted, Magic, or Hand-to-Hand >= 50 (Journeyman).
pub const fn bypasses_resist_normal_weapons(
    material: OblivionWeaponMaterial,
    weapon_kind: OblivionWeaponKind,
    hand_to_hand_skill: u8,
) -> bool {
    match material {
        OblivionWeaponMaterial::Silver
        | OblivionWeaponMaterial::Daedric
        | OblivionWeaponMaterial::Bound
        | OblivionWeaponMaterial::Enchanted
        | OblivionWeaponMaterial::Magic => true,
        OblivionWeaponMaterial::Normal => {
            matches!(weapon_kind, OblivionWeaponKind::HandToHand)
                && hand_to_hand_skill >= H2H_ETHEREAL_MIN_SKILL
        }
    }
}

/// Applies `Resist Normal Weapons` to physical damage. Returns `(damage, resisted)`.
pub fn apply_resist_normal_weapons(
    damage: f32,
    target_resist_normal: bool,
    material: OblivionWeaponMaterial,
    weapon_kind: OblivionWeaponKind,
    hand_to_hand_skill: u8,
) -> (f32, bool) {
    if !damage.is_finite() || damage <= 0.0 {
        return (0.0, false);
    }
    if target_resist_normal && !bypasses_resist_normal_weapons(material, weapon_kind, hand_to_hand_skill) {
        (0.0, true)
    } else {
        (damage, false)
    }
}

/// Tracks Oblivion fatigue collapse / knockdown (`fatigue <= 0.0`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct FatigueCollapseState {
    pub collapsed: bool,
    pub timer: f32,
}

impl FatigueCollapseState {
    /// Steps collapse state by `dt` seconds. Returns `true` on the frame collapse begins.
    pub fn step(&mut self, fatigue: f32, dt: f32) -> bool {
        self.step_for_actor(fatigue, dt, false)
    }

    /// Steps collapse state respecting ethereal creature knockdown immunity (`GAP-08`:
    /// Ghosts, Wraiths, and Will-o-the-Wisps cannot collapse at `fatigue <= 0.0`).
    /// [documented: UESP Oblivion:Fatigue]
    pub fn step_for_actor(&mut self, fatigue: f32, dt: f32, immune_to_collapse: bool) -> bool {
        if immune_to_collapse {
            self.collapsed = false;
            self.timer = 0.0;
            return false;
        }
        let dt = if dt.is_finite() && dt > 0.0 { dt } else { 0.0 };
        if !fatigue.is_finite() {
            return false;
        }
        if !self.collapsed {
            if fatigue <= 0.0 {
                self.collapsed = true;
                self.timer = FATIGUE_COLLAPSE_MIN_SECS;
                return true;
            }
            return false;
        }
        self.timer = (self.timer - dt).max(0.0);
        if self.timer <= 0.0 && fatigue >= FATIGUE_COLLAPSE_RECOVER_THRESHOLD {
            self.collapsed = false;
        }
        false
    }

    pub const fn blocks_actions(&self) -> bool {
        self.collapsed
    }
}

/// Maximum carry weight in Oblivion (`Strength * 5.0`).
pub fn max_carry_weight(strength: f32) -> f32 {
    if !strength.is_finite() || strength <= 0.0 {
        return 0.0;
    }
    strength * CARRY_WEIGHT_PER_STRENGTH
}

/// Returns `true` when `carry_weight > strength * 5.0` (roots movement & jumping).
/// [documented: UESP Oblivion Encumbrance]
pub fn is_over_encumbered(carry_weight: f32, strength: f32) -> bool {
    if !carry_weight.is_finite() {
        return false;
    }
    carry_weight > max_carry_weight(strength)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fatigue_scaling_matches_oblivion_formula_and_handles_zero_max() {
        assert!((fatigue_damage_mult(100.0, 100.0) - 1.0).abs() < 1e-6);
        assert!((fatigue_damage_mult(50.0, 100.0) - 0.75).abs() < 1e-6);
        assert!((fatigue_damage_mult(0.0, 100.0) - 0.5).abs() < 1e-6);
        assert!((fatigue_damage_mult(-10.0, 100.0) - 0.5).abs() < 1e-6);
        // GAP-08: Over-cap Fortify Fatigue scales damage above 1.0x (200% -> 1.5x).
        assert!((fatigue_damage_mult(200.0, 100.0) - 1.5).abs() < 1e-6);
        assert!((fatigue_damage_mult(10.0, 0.0) - 0.5).abs() < 1e-6);
        assert!((fatigue_damage_mult(f32::NAN, 100.0) - 0.5).abs() < 1e-6);
    }

    #[test]
    fn melee_power_attacks_perks_and_ethereal_rules() {
        let mut inp = MeleeAttackInput {
            weapon_kind: OblivionWeaponKind::Blade1H,
            base_damage: 10.0,
            skill: 100,
            strength: 100,
            condition: 1.0,
            current_fatigue: 100.0,
            max_fatigue: 100.0,
            power: Some(PowerDir::Forward),
            perk_roll: 0.02,
            ..Default::default()
        };
        let out = resolve_melee_attack(&inp);
        assert_eq!(out.tier, SkillTier::Master);
        assert_eq!(out.perk_effect, Some(MeleePerkEffect::Paralyze));
        assert!(out.health_damage > 20.0);

        inp.skill = 80;
        inp.power = Some(PowerDir::Back);
        assert_eq!(resolve_melee_attack(&inp).perk_effect, Some(MeleePerkEffect::Knockdown));

        inp.skill = 55;
        inp.power = Some(PowerDir::Left);
        assert_eq!(resolve_melee_attack(&inp).perk_effect, Some(MeleePerkEffect::Disarm));

        inp.skill = 20;
        inp.target_ethereal = true;
        inp.weapon_bypasses_ethereal = false;
        assert!(resolve_melee_attack(&inp).resisted_ethereal);

        // GAP-04: Poisoned normal weapon bypasses Resist Normal Weapons!
        inp.poisoned = true;
        assert!(!resolve_melee_attack(&inp).resisted_ethereal);
        inp.poisoned = false;

        // Journeyman Hand-to-Hand bypasses ethereal immunity and drains fatigue.
        inp.weapon_kind = OblivionWeaponKind::HandToHand;
        inp.skill = 50;
        inp.power = None;
        let h2h = resolve_melee_attack(&inp);
        assert!(!h2h.resisted_ethereal);
        assert!(h2h.health_damage > 0.0);
        assert!(h2h.fatigue_damage > 0.0);

        // Broken blade deals 0 damage.
        inp.weapon_kind = OblivionWeaponKind::Blade1H;
        inp.condition = 0.0;
        inp.target_ethereal = false;
        assert!(resolve_melee_attack(&inp).weapon_broken);
        assert_eq!(resolve_melee_attack(&inp).health_damage, 0.0);
    }

    #[test]
    fn c6_and_gap01_to_gap10_uesp_combat_parity() {
        // C6 & GAP-02: Sneak uses sneak_skill (NOT weapon skill), Apprentice 25+ = 6x/3x,
        // 2H weapons ALWAYS get 1x sneak, and max(Sneak, PowerAttack) never stacks!
        let blade10_sneak30 = resolve_melee_attack(&MeleeAttackInput {
            weapon_kind: OblivionWeaponKind::Blade1H,
            base_damage: 10.0,
            skill: 10,
            sneak_skill: 30,
            sneak: true,
            ..Default::default()
        });
        assert!((blade10_sneak30.sneak_mult - 6.0).abs() < 1e-6);

        let blade60_sneak10 = resolve_melee_attack(&MeleeAttackInput {
            weapon_kind: OblivionWeaponKind::Blade1H,
            base_damage: 10.0,
            skill: 60,
            sneak_skill: 10,
            sneak: true,
            ..Default::default()
        });
        assert!((blade60_sneak10.sneak_mult - 4.0).abs() < 1e-6);

        let claymore_sneak = resolve_melee_attack(&MeleeAttackInput {
            weapon_kind: OblivionWeaponKind::Blade2H,
            base_damage: 20.0,
            skill: 100,
            sneak_skill: 100,
            sneak: true,
            ..Default::default()
        });
        assert!((claymore_sneak.sneak_mult - 1.0).abs() < 1e-6);
        assert!(!claymore_sneak.ignores_armor);

        // Non-stacking: Sneak (6x) + Power Attack (3x) -> uses max = 6x, NOT 18x.
        let sneak_only = resolve_melee_attack(&MeleeAttackInput {
            weapon_kind: OblivionWeaponKind::Blade1H,
            base_damage: 10.0,
            skill: 50,
            sneak_skill: 100,
            sneak: true,
            power: None,
            ..Default::default()
        });
        let sneak_power = resolve_melee_attack(&MeleeAttackInput {
            weapon_kind: OblivionWeaponKind::Blade1H,
            base_damage: 10.0,
            skill: 50,
            sneak_skill: 100,
            sneak: true,
            power: Some(PowerDir::Stand),
            ..Default::default()
        });
        assert!((sneak_only.health_damage - sneak_power.health_damage).abs() < 1e-5);
        assert!(sneak_only.ignores_armor);

        // GAP-01: Shield contributes AR/block ONLY with 1H Blade/Blunt.
        assert!(shield_contributes_ar_and_block(OblivionWeaponKind::Blade1H));
        assert!(shield_contributes_ar_and_block(OblivionWeaponKind::Blunt1H));
        assert!(!shield_contributes_ar_and_block(OblivionWeaponKind::Blade2H));
        assert!(!shield_contributes_ar_and_block(OblivionWeaponKind::Bow));
        assert!(!shield_contributes_ar_and_block(OblivionWeaponKind::HandToHand));

        // GAP-03: Difficulty Slider exemptions.
        assert!((difficulty_damage_mult(1.0, DamageSourceKind::PlayerDirect, false) - (1.0 / 6.0)).abs() < 1e-5);
        assert!((difficulty_damage_mult(1.0, DamageSourceKind::PlayerDirect, true) - 6.0).abs() < 1e-5);
        assert!((difficulty_damage_mult(1.0, DamageSourceKind::Poison, false) - 1.0).abs() < 1e-6);
        assert!((difficulty_damage_mult(1.0, DamageSourceKind::ConjuredSummon, false) - 1.0).abs() < 1e-6);
        assert!((difficulty_damage_mult(1.0, DamageSourceKind::NpcVsNpc, false) - 1.0).abs() < 1e-6);

        // GAP-05: Reflect Damage BEFORE Armor, >100% reflection, arrows exempt.
        let r10 = apply_reflect_damage(100.0, 10.0, true);
        assert!((apply_armor_rating(r10.remaining_damage, 10.0) - 81.0).abs() < 1e-4);
        let r300 = apply_reflect_damage(50.0, 300.0, true);
        assert_eq!(r300.remaining_damage, 0.0);
        assert!((r300.reflected_damage - 150.0).abs() < 1e-4);
        assert!(r300.negates_armor_wear_and_xp);
        let arrow_r = apply_reflect_damage(50.0, 100.0, false);
        assert_eq!(arrow_r.reflected_damage, 0.0);
        assert_eq!(arrow_r.remaining_damage, 50.0);

        // GAP-08: Ghost knockdown immunity & H2H 15 cap.
        let mut fc = FatigueCollapseState::default();
        assert!(!fc.step_for_actor(-20.0, 0.1, true));
        assert!(!fc.blocks_actions());
        let (h2h_cap, _) = hand_to_hand_damage(100, 100, 50, 3.0);
        assert!((h2h_cap - 15.0).abs() < 1e-5);

        // GAP-09 & GAP-10: WornWeight speed, Race height, Mid-air attack gate, Fall damage.
        let naked_altmer = worn_weight_speed_mult(0.0, false, true, 1.1);
        let armored_bosmer = worn_weight_speed_mult(150.0, true, false, 0.9);
        assert!(naked_altmer > armored_bosmer * 1.8);
        assert!(!can_midair_attack(24, false));
        assert!(can_midair_attack(25, false));
        assert!(!can_midair_attack(25, true));
        assert!(can_midair_attack(50, true));
        assert_eq!(fall_damage_oblivion(0.15, 0, false), 0.0);
        assert!(fall_damage_oblivion(1.0, 100, false) > 95.0);
        assert!(fall_damage_oblivion(1.0, 100, true) < fall_damage_oblivion(1.0, 100, false));
    }

    #[test]
    fn legacy_block_outputs_are_bit_exact() {
        use BlockKind::{HandToHand, Shield, Weapon};
        // Fixed baseline vectors. Flags are wear, recoil, stagger, disarm, knockdown.
        let cases: [(_, _, _, _, _, _, [f32; 3], _); 8] = [
            (Weapon, 0, 50, false, 0.42, 0.0, [32., 0., 8.], [true, true, false, false, false]),
            (Weapon, 15, 50, true, 0.99, 0.01, [29.6, 0.075, 10.5], [true, false, true, false, false]),
            (Shield, 25, 100, false, 0.99, 0.0, [24., 0.25, 0.], [true, true, false, false, false]),
            (Weapon, 50, 50, false, 0.55, 0.0, [24., 0.25, 0.], [false; 5]),
            (HandToHand, 50, 50, true, 0.09, 0.0, [28., 0.125, 0.], [false, true, false, false, false]),
            (Shield, 75, 75, true, 0.50, 0.0, [8., 0.75, 0.], [false; 5]),
            (Weapon, 75, 50, false, 0.6, 0.19, [20., 0.375, 0.], [false, true, false, true, false]),
            (Shield, 100, 40, false, 0.1, 0.05, [8., 0.75, 0.], [false, true, false, true, true]),
        ];
        for (block_kind, block_skill, attacker_skill, incoming_power, recoil_roll, perk_roll, values, flags) in cases {
            let input = BlockInput {
                incoming_damage: 32.0, block_kind, block_skill, attacker_skill, incoming_power, perk_roll, recoil_roll,
            };
            let out = resolve_block(&input);
            assert_eq!(
                [out.remaining_damage, out.mitigation_frac, out.defender_fatigue_cost].map(f32::to_bits),
                values.map(f32::to_bits), "{input:?}"
            );
            assert_eq!(
                [out.degrades_equipment, out.attacker_recoils, out.defender_staggers,
                 out.attacker_disarmed, out.attacker_knocked_down],
                flags, "{input:?}"
            );
        }
    }

    #[test]
    fn bare_hand_block_distinguishes_weapon_damage_from_punches() {
        for skill in [0, 5, 24, 25, 49, 50, 75, 100] {
            for power in [false, true] {
                let input = BlockInput {
                    incoming_damage: 40.0,
                    block_kind: BlockKind::HandToHand,
                    block_skill: skill,
                    attacker_skill: 50,
                    incoming_power: power,
                    perk_roll: 0.0,
                    recoil_roll: 0.0,
                };
                let weapon = resolve_block_against(&input, true);
                let punch = resolve_block_against(&input, false);
                assert_eq!(weapon.remaining_damage, 40.0);
                assert_eq!(weapon.mitigation_frac, 0.0);
                assert!(!weapon.attacker_recoils);
                assert_eq!(weapon.defender_fatigue_cost, 0.0);
                assert_eq!(punch.defender_fatigue_cost > 0.0, skill < 25);
                assert_eq!(punch.remaining_damage, 40.0 * (1.0 - block_mitigation_frac(skill, BlockKind::HandToHand)));
                assert!(punch.attacker_recoils);
                for result in [weapon, punch] {
                    assert_eq!(result.defender_staggers, power && skill < 25);
                    assert!(!result.degrades_equipment);
                    assert!(!result.attacker_disarmed && !result.attacker_knocked_down);
                }
                let high_roll = BlockInput { recoil_roll: 0.99, ..input };
                assert_eq!(resolve_block_against(&high_roll, true), weapon);
                assert_eq!(resolve_block_against(&high_roll, false), punch);
            }
        }
    }

    #[test]
    fn equipment_blocks_always_recoil_but_only_master_shields_disarm() {
        for skill in [5, 24, 25, 49, 50, 74, 75, 99, 100] {
            for kind in [BlockKind::Shield, BlockKind::Weapon] {
                for roll in [0.049, 0.05, 0.249, 0.25] {
                    let input = BlockInput {
                        incoming_damage: 40.0,
                        block_kind: kind,
                        block_skill: skill,
                        attacker_skill: 50,
                        incoming_power: true,
                        perk_roll: roll,
                        recoil_roll: 0.99,
                    };
                    for armed in [false, true] {
                        let result = resolve_block_against(&input, armed);
                        let shield = kind == BlockKind::Shield;
                        assert!(result.attacker_recoils);
                        let low_roll = BlockInput { recoil_roll: 0.0, ..input };
                        assert_eq!(resolve_block_against(&low_roll, armed), result);
                        assert_eq!(result.attacker_disarmed, armed && shield && skill == 100 && roll < 0.05);
                        assert!(!result.attacker_knocked_down);
                        assert_eq!(result.degrades_equipment, skill < 50);
                        assert_eq!(result.defender_fatigue_cost > 0.0, skill < 25);
                        assert_eq!(result.mitigation_frac, block_mitigation_frac(skill, kind));
                    }
                }
            }
        }
    }

    #[test]
    fn recoil_durations_by_attacker_equipment() {
        assert_eq!(OBLIVION_RECOIL_ARMED_SECS, 1.53);
        assert_eq!(OBLIVION_RECOIL_UNARMED_SECS, 0.85);
    }

    #[test]
    fn novice_block_cost_ends_at_apprentice() {
        for block_kind in [BlockKind::Shield, BlockKind::Weapon, BlockKind::HandToHand] {
            for incoming_power in [false, true] {
                let mut input = BlockInput {
                    incoming_damage: 32.0,
                    block_kind,
                    block_skill: 5,
                    attacker_skill: 100,
                    incoming_power,
                    perk_roll: 0.99,
                    recoil_roll: 0.99,
                };
                for (skill, cost) in [(5, 19.8), (24, 19.04), (25, 0.0)] {
                    input.block_skill = skill;
                    let result = resolve_block_against(&input, block_kind != BlockKind::HandToHand);
                    assert!((result.defender_fatigue_cost - cost).abs() < 0.00001, "{input:?}");
                    assert!(result.attacker_recoils);
                }
            }
        }
    }

    #[test]
    fn block_mitigation_fatigue_degradation_and_recoil_perks() {
        let novice_block = resolve_block(&BlockInput {
            incoming_damage: 40.0,
            block_kind: BlockKind::Weapon,
            block_skill: 15,
            attacker_skill: 50,
            incoming_power: true,
            perk_roll: 0.01,
            recoil_roll: 0.99,
        });
        assert!(novice_block.defender_fatigue_cost > 0.0);
        assert!(novice_block.degrades_equipment);
        assert!(novice_block.defender_staggers);
        assert!(!novice_block.attacker_disarmed);

        let master_shield = resolve_block(&BlockInput {
            incoming_damage: 100.0,
            block_kind: BlockKind::Shield,
            block_skill: 100,
            attacker_skill: 40,
            incoming_power: false,
            perk_roll: 0.05,
            recoil_roll: 0.1,
        });
        assert!((master_shield.mitigation_frac - 0.75).abs() < 1e-6);
        assert!((master_shield.remaining_damage - 25.0).abs() < 1e-5);
        assert_eq!(master_shield.defender_fatigue_cost, 0.0);
        assert!(!master_shield.degrades_equipment);
        assert!(master_shield.attacker_recoils);
        assert!(master_shield.attacker_disarmed);
        assert!(master_shield.attacker_knocked_down);
    }

    #[test]
    fn bow_tension_ballistics_and_marksman_perks() {
        assert!((bow_draw_tension(0.0, 1.0) - BOW_MIN_TENSION).abs() < 1e-6);
        assert!((bow_draw_tension(1.0, 1.0) - 1.0).abs() < 1e-6);
        assert!((bow_draw_tension(3.0, 1.0) - 1.0).abs() < 1e-6);
        assert!(arrow_launch_speed(1000.0, 1.0) > arrow_launch_speed(1000.0, 0.3));
        assert!(marksman_drains_fatigue_on_draw(24));
        assert!(!marksman_drains_fatigue_on_draw(25));
        assert!(!marksman_can_zoom(49));
        assert!(marksman_can_zoom(50));

        let (p1, v1) = step_arrow_ballistics([0.0, 0.0, 100.0], [500.0, 0.0, 0.0], ARROW_GRAVITY, 0.5);
        assert!(p1[0] > 200.0);
        assert!(p1[2] < 100.0);
        assert!(v1[2] < 0.0);

        let master = resolve_arrow_hit(&ArrowHitInput {
            bow_base_damage: 18.0,
            arrow_base_damage: 8.0,
            marksman_skill: 100,
            sneak_skill: 25,
            luck: 50,
            agility: 100,
            bow_condition: 1.0,
            tension: 1.0,
            sneak: true,
            is_enchanted: false,
            perk_roll: 0.02,
            recovery_roll: 0.2,
        });
        assert!(master.paralyzed);
        assert!(!master.knocked_down);
        assert!(master.recoverable);
        assert!((master.sneak_mult - 3.0).abs() < 1e-6);

        // Enchanted arrows are never recoverable (GAP-06) and Novice Sneak = 2x.
        let enchanted_novice = resolve_arrow_hit(&ArrowHitInput {
            marksman_skill: 100,
            sneak_skill: 10,
            sneak: true,
            is_enchanted: true,
            recovery_roll: 0.01,
            ..Default::default()
        });
        assert!(!enchanted_novice.recoverable);
        assert!((enchanted_novice.sneak_mult - 2.0).abs() < 1e-6);

        let expert = resolve_arrow_hit(&ArrowHitInput {
            marksman_skill: 80,
            perk_roll: 0.02,
            recovery_roll: 0.9,
            bow_base_damage: 12.0,
            arrow_base_damage: 4.0,
            agility: 60,
            bow_condition: 1.0,
            tension: 1.0,
            sneak: false,
            ..Default::default()
        });
        assert!(expert.knocked_down);
        assert!(!expert.paralyzed);
        assert!(!expert.recoverable);
    }

    #[test]
    fn armor_rating_caps_at_85_and_respects_condition_and_skill() {
        let low = piece_armor_rating(20.0, 0, 1.0);
        let high = piece_armor_rating(20.0, 100, 1.0);
        assert!((low - 7.0).abs() < 1e-4);
        assert!((high - 20.0).abs() < 1e-4);
        // GAP-07 floor/ceil quirk: 6.75 -> floor 6 * 1.0 -> ceil 6.
        assert!((piece_armor_rating(6.75, 100, 1.0) - 6.0).abs() < 1e-4);
        assert_eq!(piece_armor_rating(20.0, 100, 0.0), 0.0);

        // GAP-07 Master Light Armor (100) full light set = 1.5x AR.
        let light_only = [ArmorPiece { base_ar: 10.0, heavy: false, condition: 1.0, max_health: 200, unbreakable: false }];
        assert!((total_armor_rating(&light_only, 0, 100) - 15.0).abs() < 1e-4);

        let god_set = [
            ArmorPiece { base_ar: 50.0, heavy: true, condition: 1.25, max_health: 500, unbreakable: false },
            ArmorPiece { base_ar: 50.0, heavy: false, condition: 1.25, max_health: 500, unbreakable: false },
        ];
        let ar = total_armor_rating(&god_set, 100, 100);
        assert_eq!(ar, 85.0);
        assert!((apply_armor_rating(100.0, ar) - 15.0).abs() < 1e-4);
        assert!((apply_armor_rating(100.0, 200.0) - 15.0).abs() < 1e-4);
    }

    #[test]
    fn durability_and_armorer_repair_hammers_follow_mastery_tiers() {
        // GAP-07: 0.06 * base_damage wear; 200 base dmg -> 12 health loss out of 100 -> breaks 0.1 condition.
        let (c1, broke1) = degrade_weapon_on_hit(0.1, 100, 200.0, false);
        assert_eq!(c1, 0.0);
        assert!(broke1);
        let (c_ub, broke_ub) = degrade_weapon_on_hit(1.0, 100, 200.0, true);
        assert_eq!(c_ub, 1.0);
        assert!(!broke_ub);

        let (ac_blk, ab_blk) = degrade_armor_on_hit(0.8, 100, 50.0, false, true);
        assert_eq!(ac_blk, 0.8);
        assert!(!ab_blk);

        // GAP-07: 6-slot lottery only degrades rolled slot if occupied.
        let mut slots = [ArmorPiece { base_ar: 10.0, heavy: true, condition: 1.0, max_health: 100, unbreakable: false }];
        assert!(degrade_armor_slot_roll(&mut slots, 3, 10.0, false, false).is_none());
        assert_eq!(slots[0].condition, 1.0);
        assert_eq!(degrade_armor_slot_roll(&mut slots, 0, 10.0, false, false), Some((0, false)));
        assert!((slots[0].condition - 0.55).abs() < 1e-4);

        // Novice cannot repair enchanted item.
        assert_eq!(
            repair_item_with_hammer(49, 0.5, true, false, 0.9),
            Err(RepairError::RequiresJourneymanForEnchanted)
        );
        // Journeyman can repair enchanted item up to 1.0.
        let j = repair_item_with_hammer(50, 0.95, true, false, 0.9).expect("journeyman repairs enchanted");
        assert!((j.condition_after - 1.0).abs() < 1e-5);
        assert_eq!(
            repair_item_with_hammer(50, 1.0, false, false, 0.9),
            Err(RepairError::AlreadyMaxed)
        );
        // Expert can over-repair up to 1.25.
        let ex = repair_item_with_hammer(75, 1.0, true, false, 0.9).expect("expert over-repairs");
        assert!(ex.condition_after > 1.0 && ex.condition_after <= 1.25);
        // Master hammer never breaks even on roll 0.0.
        let ms = repair_item_with_hammer(100, 0.5, true, false, 0.0).expect("master unbreakable hammer");
        assert!(!ms.hammer_broke);
        assert_eq!(ms.hammer_break_chance, 0.0);
    }

    #[test]
    fn poison_charge_lasts_one_hit_and_clears_on_unequip() {
        let mut p = WeaponPoisonCharge::coat(FormId(0x0001_2345));
        assert!(p.is_active());
        assert_eq!(p.consume_on_hit(), Some(FormId(0x0001_2345)));
        assert!(!p.is_active());
        assert_eq!(p.consume_on_hit(), None);

        let mut p2 = WeaponPoisonCharge::coat(FormId(0x0001_2346));
        p2.clear_on_unequip();
        assert!(!p2.is_active());
        assert_eq!(p2.consume_on_hit(), None);
    }

    #[test]
    fn combat_ai_decisions_cover_melee_archer_and_mage_roles() {
        let melee_block = decide_oblivion_combat_ai(&AiCombatContext {
            role: CombatRole::Melee,
            distance: 90.0,
            melee_reach: 120.0,
            preferred_ranged_distance: 400.0,
            fatigue_ratio: 0.8,
            magicka: 0.0,
            cheapest_spell_cost: 0.0,
            enemy_attacking: true,
            enemy_recoiling: false,
            bow_drawn_secs: 0.0,
            roll: 0.2,
        });
        assert_eq!(melee_block, AiCombatDecision::Block);

        let archer_kite = decide_oblivion_combat_ai(&AiCombatContext {
            role: CombatRole::Archer,
            distance: 100.0,
            melee_reach: 120.0,
            preferred_ranged_distance: 500.0,
            fatigue_ratio: 1.0,
            magicka: 0.0,
            cheapest_spell_cost: 0.0,
            enemy_attacking: false,
            enemy_recoiling: false,
            bow_drawn_secs: 0.0,
            roll: 0.5,
        });
        assert_eq!(archer_kite, AiCombatDecision::KiteBack);

        let archer_release = decide_oblivion_combat_ai(&AiCombatContext {
            role: CombatRole::Archer,
            distance: 450.0,
            melee_reach: 120.0,
            preferred_ranged_distance: 500.0,
            fatigue_ratio: 1.0,
            magicka: 0.0,
            cheapest_spell_cost: 0.0,
            enemy_attacking: false,
            enemy_recoiling: false,
            bow_drawn_secs: BOW_FULL_DRAW_SECS,
            roll: 0.5,
        });
        assert!(matches!(archer_release, AiCombatDecision::ReleaseArrow { tension } if (tension - 1.0).abs() < 1e-5));

        let mage_fallback = decide_oblivion_combat_ai(&AiCombatContext {
            role: CombatRole::Mage,
            distance: 300.0,
            melee_reach: 120.0,
            preferred_ranged_distance: 500.0,
            fatigue_ratio: 1.0,
            magicka: 5.0,
            cheapest_spell_cost: 20.0,
            enemy_attacking: false,
            enemy_recoiling: false,
            bow_drawn_secs: 0.0,
            roll: 0.5,
        });
        assert_eq!(mage_fallback, AiCombatDecision::FallbackMelee);
    }

    #[test]
    fn combat_and_spell_anim_paths_match_manifest_entries() {
        let all_kinds = [
            OblivionWeaponKind::Blade1H,
            OblivionWeaponKind::Blunt1H,
            OblivionWeaponKind::Blade2H,
            OblivionWeaponKind::Blunt2H,
            OblivionWeaponKind::HandToHand,
            OblivionWeaponKind::Staff,
            OblivionWeaponKind::Bow,
        ];
        let all_slots = [
            CombatAnimSlot::Idle,
            CombatAnimSlot::Equip,
            CombatAnimSlot::Unequip,
            CombatAnimSlot::AttackLeft,
            CombatAnimSlot::AttackRight,
            CombatAnimSlot::AttackPower(PowerDir::Stand),
            CombatAnimSlot::AttackPower(PowerDir::Forward),
            CombatAnimSlot::AttackPower(PowerDir::Back),
            CombatAnimSlot::AttackPower(PowerDir::Left),
            CombatAnimSlot::AttackPower(PowerDir::Right),
            CombatAnimSlot::BlockIdle,
            CombatAnimSlot::BlockHit,
            CombatAnimSlot::BlockAttack,
            CombatAnimSlot::Recoil,
            CombatAnimSlot::Stagger,
        ];
        for p in [AnimPerspective::FirstPerson, AnimPerspective::ThirdPerson] {
            let prefix = p.folder();
            assert!(p.skeleton_nif().starts_with(prefix) && p.skeleton_nif().ends_with("skeleton.nif"));
            for k in all_kinds {
                for s in all_slots {
                    for sneak in [false, true] {
                        let path = combat_anim_path(p, k, s, sneak);
                        assert!(path.starts_with(prefix), "{path} must start with {prefix}");
                        assert!(path.ends_with(".kf"), "{path} must be a .kf");
                    }
                }
            }
            for r in [SpellCastRange::SelfCast, SpellCastRange::Touch, SpellCastRange::Target] {
                for one_hand in [false, true] {
                    let path = spell_cast_anim_path(p, r, one_hand);
                    assert!(path.starts_with(prefix) && path.ends_with(".kf"));
                }
            }
            assert!(shield_block_anim_path(p, CombatAnimSlot::BlockIdle).is_some());
            assert!(shield_block_anim_path(p, CombatAnimSlot::BlockHit).is_some());
            assert!(shield_block_anim_path(p, CombatAnimSlot::BlockAttack).is_some());
            assert_eq!(shield_block_anim_path(p, CombatAnimSlot::Idle), None);
        }
        assert_eq!(
            combat_anim_path(AnimPerspective::FirstPerson, OblivionWeaponKind::Blade1H, CombatAnimSlot::AttackPower(PowerDir::Forward), false),
            r"meshes\characters\_1stperson\onehandattackforwardpower.kf"
        );
        assert_eq!(
            combat_anim_path(AnimPerspective::ThirdPerson, OblivionWeaponKind::Bow, CombatAnimSlot::Idle, true),
            r"meshes\characters\_male\sneakbowidle.kf"
        );
        assert_eq!(
            spell_cast_anim_path(AnimPerspective::FirstPerson, SpellCastRange::Target, true),
            r"meshes\characters\_1stperson\onehandcasttarget.kf"
        );
        assert!(!can_shield_bash(74));
        assert!(can_shield_bash(75));
    }

    #[test]
    fn sheathe_plans_and_shield_auto_unequip() {
        let p1 = sheathe_plan(OblivionWeaponKind::Blade1H);
        assert_eq!(p1.primary_holster, SheatheNode::WeaponHip);
        assert_eq!(p1.secondary_holster, None);
        assert_eq!(p1.shield_bone.bone_name(), "Bip01 L Forearm");
        assert!(!p1.auto_unequip_shield);

        let p2 = sheathe_plan(OblivionWeaponKind::Blade2H);
        assert_eq!(p2.primary_holster, SheatheNode::WeaponBack);
        assert!(p2.auto_unequip_shield);

        let pstaff = sheathe_plan(OblivionWeaponKind::Staff);
        assert_eq!(pstaff.primary_holster, SheatheNode::WeaponBack);
        assert!(pstaff.auto_unequip_shield);

        let pbow = sheathe_plan(OblivionWeaponKind::Bow);
        assert_eq!(pbow.primary_holster, SheatheNode::WeaponBack);
        assert_eq!(pbow.secondary_holster, Some(SheatheNode::Quiver));
        assert!(pbow.auto_unequip_shield);

        assert!(!sheathe_plan(OblivionWeaponKind::HandToHand).auto_unequip_shield);
    }

    #[test]
    fn arrow_nifs_and_sfx_helpers_use_manifest_paths() {
        assert_eq!(AMMO_ARROW_NIFS.len(), 17);
        assert!(is_verified_arrow_nif(DEFAULT_ARROW_NIF));
        assert!(is_verified_arrow_nif("Meshes/Weapons/Daedric/Arrow.NIF"));
        assert!(!is_verified_arrow_nif("meshes/weapons/fake/cylinder_arrow.nif"));

        for k in [
            OblivionWeaponKind::HandToHand,
            OblivionWeaponKind::Blade1H,
            OblivionWeaponKind::Blade2H,
            OblivionWeaponKind::Blunt1H,
            OblivionWeaponKind::Blunt2H,
            OblivionWeaponKind::Staff,
            OblivionWeaponKind::Bow,
        ] {
            for v in 0..4u8 {
                let swish = weapon_swish_sfx(k, v);
                assert!(swish.contains(r"\swish\"), "must use swish folder: {swish}");
                assert!(!swish.contains(r"\swing\"));
                assert!(weapon_hit_sfx(k, true, false, v).ends_with(".wav"));
                assert!(weapon_hit_sfx(k, true, true, v).ends_with(".wav"));
                assert!(weapon_hit_sfx(k, false, false, v).ends_with(".wav"));
            }
            assert!(weapon_draw_sfx(k, false).ends_with(".wav"));
            assert!(weapon_draw_sfx(k, true).ends_with(".wav"));
            assert!(weapon_sheathe_sfx(k).ends_with(".wav"));
        }
        assert!(block_clang_sfx(BlockKind::Shield, true, 0).contains("shieldheavy"));
        assert!(block_clang_sfx(BlockKind::Shield, false, 1).contains("shieldlight"));
        assert!(armor_hit_sfx(true, 5).ends_with(".wav"));
        assert!(armor_hit_sfx(false, 2).ends_with(".wav"));
        assert_eq!(bow_draw_sfx(), r"sound\fx\wpn\wpn_bowdraw.wav");
        assert_eq!(bow_release_sfx(), r"sound\fx\wpn\wpn_bowshoot.wav");
        assert!(bow_impact_sfx(2).ends_with(".wav"));
        assert!(bodyfall_sfx(true, 0).ends_with(".wav"));
        assert!(bodyfall_sfx(false, 1).ends_with(".wav"));
        assert_eq!(repair_hammer_sfx(false), r"sound\fx\ui\ui_armorweapon_repair.wav");
        assert_eq!(repair_hammer_sfx(true), r"sound\fx\ui\ui_armorweapon_repairbreak.wav");
        assert!(poison_apply_sfx().ends_with(".wav"));
        assert!(poison_hit_sfx().ends_with(".wav"));
    }

    #[test]
    fn ghost_resist_fatigue_collapse_and_over_encumbrance() {
        // Resist Normal Weapons
        assert_eq!(apply_resist_normal_weapons(25.0, true, OblivionWeaponMaterial::Normal, OblivionWeaponKind::Blade1H, 100), (0.0, true));
        assert_eq!(apply_resist_normal_weapons(25.0, true, OblivionWeaponMaterial::Normal, OblivionWeaponKind::HandToHand, 49), (0.0, true));
        assert_eq!(apply_resist_normal_weapons(25.0, true, OblivionWeaponMaterial::Normal, OblivionWeaponKind::HandToHand, 50), (25.0, false));
        for mat in [
            OblivionWeaponMaterial::Silver,
            OblivionWeaponMaterial::Daedric,
            OblivionWeaponMaterial::Bound,
            OblivionWeaponMaterial::Enchanted,
            OblivionWeaponMaterial::Magic,
        ] {
            assert_eq!(apply_resist_normal_weapons(25.0, true, mat, OblivionWeaponKind::Blade1H, 10), (25.0, false));
        }

        // Fatigue collapse / knockdown
        let mut fc = FatigueCollapseState::default();
        assert!(!fc.step(10.0, 0.5));
        assert!(!fc.blocks_actions());
        assert!(fc.step(0.0, 0.1));
        assert!(fc.blocks_actions());
        assert!(!fc.step(10.0, 1.0)); // timer not elapsed yet
        assert!(fc.blocks_actions());
        assert!(!fc.step(2.0, 1.5)); // timer elapsed, fatigue still below threshold
        assert!(fc.blocks_actions());
        assert!(!fc.step(FATIGUE_COLLAPSE_RECOVER_THRESHOLD, 0.1));
        assert!(!fc.blocks_actions());

        // Over-encumbrance root: carry_weight > strength * 5.0
        assert!((max_carry_weight(40.0) - 200.0).abs() < 1e-5);
        assert!(!is_over_encumbered(200.0, 40.0));
        assert!(is_over_encumbered(200.1, 40.0));
        assert!(!is_over_encumbered(f32::NAN, 40.0));
    }

    #[test]
    fn weapon_type_classification_maps_all_tes4_kinds_and_unarmed() {
        assert_eq!(OblivionWeaponKind::from_tes4_type_or_unarmed(Some(0)).governing_skill_av(), Some(skill_av::BLADE));
        assert_eq!(OblivionWeaponKind::from_tes4_type_or_unarmed(Some(1)), OblivionWeaponKind::Blade2H);
        assert_eq!(OblivionWeaponKind::from_tes4_type_or_unarmed(Some(2)).governing_skill_av(), Some(skill_av::BLUNT));
        assert_eq!(OblivionWeaponKind::from_tes4_type_or_unarmed(Some(3)), OblivionWeaponKind::Blunt2H);
        assert_eq!(OblivionWeaponKind::from_tes4_type_or_unarmed(Some(4)).governing_skill_av(), None);
        assert_eq!(OblivionWeaponKind::from_tes4_type_or_unarmed(Some(5)).governing_skill_av(), Some(skill_av::MARKSMAN));
        assert_eq!(OblivionWeaponKind::from_tes4_type_or_unarmed(None), OblivionWeaponKind::HandToHand);
        assert_eq!(OblivionWeaponKind::from_tes4_type_or_unarmed(None).governing_skill_av(), Some(skill_av::HAND_TO_HAND));
    }

    #[test]
    fn difficulty_damage_mult_with_gmst_honors_custom_multiplier_and_poison_exemption() {
        let easiest_deal = difficulty_damage_mult_with_gmst(-1.0, DamageSourceKind::PlayerDirect, false, 7.0);
        let easiest_take = difficulty_damage_mult_with_gmst(-1.0, DamageSourceKind::PlayerDirect, true, 7.0);
        let hardest_deal = difficulty_damage_mult_with_gmst(1.0, DamageSourceKind::PlayerDirect, false, 7.0);
        let hardest_take = difficulty_damage_mult_with_gmst(1.0, DamageSourceKind::PlayerDirect, true, 7.0);
        assert!((easiest_deal - 8.0).abs() < 1e-5);
        assert!((easiest_take - 0.125).abs() < 1e-5);
        assert!((hardest_deal - 0.125).abs() < 1e-5);
        assert!((hardest_take - 8.0).abs() < 1e-5);
        assert_eq!(difficulty_damage_mult_with_gmst(1.0, DamageSourceKind::Poison, false, 7.0), 1.0);
        assert_eq!(difficulty_damage_mult_with_gmst(-1.0, DamageSourceKind::Poison, true, 7.0), 1.0);
    }
}
