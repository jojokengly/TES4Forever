//! Canonical Oblivion (TES4) GMST registry and 72-entry (`0..=71`) Actor Value table.
//!
//! Strictly clean-room and TES4-scoped (`Game::is_oblivion()` / `HeaderFormat::Tes4`):
//! - Never falls back to Fallout: New Vegas (`FalloutNV.esm`) GMST defaults.
//! - Layers live ESM/ESP `GMST` overrides on top of canonical 2006 Oblivion defaults
//!   so formulas stay exact whether an override is present in `Oblivion.esm` or left
//!   at its built-in engine default.
//! - Maps all TES4 Actor Value codes (`0..=71`) cleanly against FNV actor values so
//!   scripts, `MGEF`s, and skills never mis-index across games (e.g., TES4 `Health = 8`
//!   vs. FNV `Charisma = 8` / `Health = 16`).
//!
//! Provenance:
//! - `[documented: UESP CS Comprehensive Settings List / Category:Settings]`
//! - `[documented: UESP CS Category:Actor Values]`
//! - `[observed: Oblivion.esm GMST records]`

use crate::rpg::{OblivionAttribute, OblivionSkill};
use fnv_esm::raw::HeaderFormat;
use fnv_esm::LoadOrder;
use fnv_sim::settings::Setting;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

// ============================================================================
// 1. Typed Oblivion GMST Value & Canonical Default Table
// ============================================================================

/// A typed Oblivion game setting (`GMST`) value decided by the Editor ID prefix:
/// `f` → `Float(f32)`, `i` → `Int(i32)`, `s` → `Str(String)`
/// [documented: UESP CS Category:Settings].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum GmstValue {
    Float(f32),
    Int(i32),
    Str(String),
}

impl GmstValue {
    pub fn as_f32(&self) -> Option<f32> {
        match *self {
            Self::Float(v) => Some(v),
            Self::Int(v) => Some(v as f32),
            Self::Str(_) => None,
        }
    }

    pub fn as_i32(&self) -> Option<i32> {
        match *self {
            Self::Int(v) => Some(v),
            Self::Float(v) => Some(v.round() as i32),
            Self::Str(_) => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Str(s) => Some(s.as_str()),
            _ => None,
        }
    }

    /// Converts a `fnv_sim::settings::Setting` into an Oblivion [`GmstValue`].
    pub fn from_sim_setting(s: &Setting) -> Option<Self> {
        match s {
            Setting::Float(v) => Some(Self::Float(*v)),
            Setting::Int(v) => Some(Self::Int(*v)),
            Setting::Str(v) => Some(Self::Str(v.clone())),
            Setting::Raw(_) => None,
        }
    }
}

/// Static representation used in [`CANONICAL_OBLIVION_GMSTS`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum StaticGmstValue {
    Float(f32),
    Int(i32),
    Str(&'static str),
}

impl StaticGmstValue {
    pub fn to_owned_value(self) -> GmstValue {
        match self {
            Self::Float(v) => GmstValue::Float(v),
            Self::Int(v) => GmstValue::Int(v),
            Self::Str(s) => GmstValue::Str(s.to_owned()),
        }
    }
}

/// Canonical 2006 *The Elder Scrolls IV: Oblivion* gameplay-critical GMST defaults.
///
/// Covers Combat, Fatigue, Movement/Jumping/Falling, Armor & Wear/Repair, Magic,
/// Spellmaking, Enchanting, Alchemy, Stealth (all 17 detection GMSTs + sneak attack
/// & pickpocket), Barter/Haggle, Persuasion/Disposition/Bribe, Crime/Bounty/Jail,
/// Lockpicking, Training, and Leveling/Skills/Derived Stats.
///
/// Sources: `[documented: UESP CS Category:Settings]` and `[observed: Oblivion.esm GMST]`.
pub const CANONICAL_OBLIVION_GMSTS: &[(&str, StaticGmstValue)] = &[
    // ---- Combat & Weapon Damage ----
    ("fDamageWeaponMult", StaticGmstValue::Float(0.5)),
    ("fDamageStrengthBase", StaticGmstValue::Float(0.75)),
    ("fDamageStrengthMult", StaticGmstValue::Float(0.5)),
    ("fDamageSkillBase", StaticGmstValue::Float(0.2)),
    ("fDamageSkillMult", StaticGmstValue::Float(1.5)),
    ("fDamageWeaponConditionBase", StaticGmstValue::Float(0.5)),
    ("fDamageWeaponConditionMult", StaticGmstValue::Float(0.5)),
    ("fDamagePowerAttackBonus", StaticGmstValue::Float(2.5)),
    ("fDamagePowerAttackStandBonus", StaticGmstValue::Float(3.0)),
    ("fDamagePowerAttackSideBonus", StaticGmstValue::Float(2.5)),
    ("fDamagePowerAttackBackBonus", StaticGmstValue::Float(2.5)),
    ("fDamagePowerAttackForwardBonus", StaticGmstValue::Float(2.5)),
    ("fHandHealthMin", StaticGmstValue::Float(1.0)),
    ("fHandHealthMax", StaticGmstValue::Float(15.0)),
    ("fHandDamageStrengthBase", StaticGmstValue::Float(0.0)),
    ("fHandDamageStrengthMult", StaticGmstValue::Float(0.75)),
    ("fHandDamageSkillBase", StaticGmstValue::Float(0.0)),
    ("fHandDamageSkillMult", StaticGmstValue::Float(1.0)),
    ("fHandFatigueDamageBase", StaticGmstValue::Float(1.0)),
    ("fHandFatigueDamageMult", StaticGmstValue::Float(0.5)),
    ("fHandReachMult", StaticGmstValue::Float(0.6)),
    ("fBlockMax", StaticGmstValue::Float(0.75)),
    ("fBlockAmountWeaponMult", StaticGmstValue::Float(0.5)),
    ("fBlockAmountHandToHandMult", StaticGmstValue::Float(0.25)),
    ("fBlockScoreNoShieldMult", StaticGmstValue::Float(0.5)),
    ("fBlockSkillBase", StaticGmstValue::Float(0.0)),
    ("fBlockSkillMult", StaticGmstValue::Float(1.0)),
    ("iPerkBlockStaggerChance", StaticGmstValue::Int(25)),
    ("iPerkBlockDisarmChance", StaticGmstValue::Int(5)),
    ("iPerkHandToHandBlockRecoilChance", StaticGmstValue::Int(25)),
    ("iPerkMarksmanKnockdownChance", StaticGmstValue::Int(5)),
    ("fKnockdownChance", StaticGmstValue::Float(0.30)),
    ("fKnockbackAgilBase", StaticGmstValue::Float(1.0)),
    ("fKnockbackAgilMult", StaticGmstValue::Float(-0.008)),
    ("fKnockbackDamageBase", StaticGmstValue::Float(50.0)),
    ("fKnockbackDamageMult", StaticGmstValue::Float(10.0)),
    ("fKnockbackForceMax", StaticGmstValue::Float(512.0)),
    ("fKnockbackTime", StaticGmstValue::Float(1.0)),
    ("fDifficultyDamageMultiplier", StaticGmstValue::Float(5.0)),
    ("fDifficultyDefaultValue", StaticGmstValue::Float(0.0)),
    ("fDifficultyMinValue", StaticGmstValue::Float(-1.0)),
    ("fDifficultyMaxValue", StaticGmstValue::Float(1.0)),
    ("fCombatHitConeAngle", StaticGmstValue::Float(35.0)),
    ("fCreatureCalcDamage", StaticGmstValue::Float(1.0)),
    // ---- Fatigue ----
    ("fFatigueBase", StaticGmstValue::Float(1.0)),
    ("fFatigueMult", StaticGmstValue::Float(0.5)),
    ("fFatigueReturnBase", StaticGmstValue::Float(10.0)),
    ("fFatigueReturnMult", StaticGmstValue::Float(0.0)),
    ("fFatigueRunBase", StaticGmstValue::Float(8.0)),
    ("fFatigueRunMult", StaticGmstValue::Float(0.0)),
    ("fFatigueJumpBase", StaticGmstValue::Float(30.0)),
    ("fFatigueJumpMult", StaticGmstValue::Float(0.0)),
    ("fPerkJumpFatigueExpertMult", StaticGmstValue::Float(0.5)),
    ("fFatigueCastBase", StaticGmstValue::Float(1.0)),
    ("fFatigueCastMult", StaticGmstValue::Float(0.0)),
    ("fFatigueAttackWeaponBase", StaticGmstValue::Float(7.0)),
    ("fFatigueAttackWeaponMult", StaticGmstValue::Float(0.1)),
    ("fPowerAttackFatiguePenalty", StaticGmstValue::Float(5.0)),
    ("fFatigueBlockBase", StaticGmstValue::Float(0.0)),
    ("fFatigueBlockMult", StaticGmstValue::Float(1.0)),
    ("fFatigueBlockSkillBase", StaticGmstValue::Float(20.0)),
    ("fFatigueBlockSkillMult", StaticGmstValue::Float(0.0)),
    ("fMarksmanFatigueBurnPerSecond", StaticGmstValue::Float(15.0)),
    ("fMarksmanFatigueBurnPerShot", StaticGmstValue::Float(5.0)),
    ("iMarksmanFatigueBurnPerSecondSkill", StaticGmstValue::Int(20)),
    ("fPerkAthleticsNoviceFatigueMult", StaticGmstValue::Float(1.0)),
    ("fPerkAthleticsApprenticeFatigueMult", StaticGmstValue::Float(0.75)),
    // Vanilla TES4 CS spelling omits the 'r' in Journeyman.
    ("fPerkAthleticsJouneymanFatigueMult", StaticGmstValue::Float(0.50)),
    ("fPerkAthleticsExpertFatigueMult", StaticGmstValue::Float(0.25)),
    ("fPerkAthleticsMasterFatigueMult", StaticGmstValue::Float(0.0)),
    // ---- Movement, Encumbrance, Jumping & Falling ----
    ("fMoveCharWalkMin", StaticGmstValue::Float(90.0)),
    ("fMoveCharWalkMax", StaticGmstValue::Float(130.0)),
    ("fMoveCreatureWalkMin", StaticGmstValue::Float(5.0)),
    ("fMoveCreatureWalkMax", StaticGmstValue::Float(300.0)),
    ("fMoveEncumEffect", StaticGmstValue::Float(0.4)),
    ("fMoveEncumEffectNoWea", StaticGmstValue::Float(0.3)),
    ("fMoveWeightMin", StaticGmstValue::Float(0.0)),
    ("fMoveWeightMax", StaticGmstValue::Float(150.0)),
    ("fMoveNoWeaponMult", StaticGmstValue::Float(1.1)),
    ("fMoveRunMult", StaticGmstValue::Float(3.0)),
    ("fMoveRunAthleticsMult", StaticGmstValue::Float(1.0)),
    ("fMoveSneakMult", StaticGmstValue::Float(0.6)),
    ("fMoveSwimWalkBase", StaticGmstValue::Float(0.5)),
    ("fMoveSwimWalkAthleticsMult", StaticGmstValue::Float(0.02)),
    ("fMoveSwimRunBase", StaticGmstValue::Float(0.5)),
    ("fMoveSwimRunAthleticsMult", StaticGmstValue::Float(0.1)),
    ("fMoveMinFlySpeed", StaticGmstValue::Float(5.0)),
    ("fMoveMaxFlySpeed", StaticGmstValue::Float(300.0)),
    ("fPerkHeavyArmorExpertSpeedMult", StaticGmstValue::Float(0.5)),
    ("fPerkHeavyArmorMasterSpeedMult", StaticGmstValue::Float(0.0)),
    ("fPerkHeavyArmorSinkGravityMult", StaticGmstValue::Float(15.0)),
    ("fPerkLightArmorExpertSpeedMult", StaticGmstValue::Float(0.0)),
    ("fArmorWeightLightMaxMod", StaticGmstValue::Float(0.6)),
    ("fActorStrengthEncumbranceMult", StaticGmstValue::Float(5.0)),
    ("fJumpHeightMin", StaticGmstValue::Float(64.0)),
    ("fJumpHeightMax", StaticGmstValue::Float(164.0)),
    ("fJumpMoveBase", StaticGmstValue::Float(0.0)),
    ("fJumpMoveMult", StaticGmstValue::Float(0.3)),
    ("fJumpFallTimeMin", StaticGmstValue::Float(0.2)),
    ("fJumpFallTimeBase", StaticGmstValue::Float(0.0)),
    ("fJumpFallTimeMult", StaticGmstValue::Float(80.0)),
    ("fJumpFallVelocityMin", StaticGmstValue::Float(600.0)),
    ("fJumpFallSkillBase", StaticGmstValue::Float(1.25)),
    ("fJumpFallSkillMult", StaticGmstValue::Float(-0.01)),
    // ---- Armor Rating, Wear & Repair ----
    ("fMaxArmorRating", StaticGmstValue::Float(85.0)),
    ("fArmorRatingMax", StaticGmstValue::Float(1.0)),
    ("fArmorRatingBase", StaticGmstValue::Float(0.35)),
    ("fArmorRatingConditionBase", StaticGmstValue::Float(0.0)),
    ("fArmorRatingConditionMult", StaticGmstValue::Float(1.0)),
    ("fDamageToWeaponPercentage", StaticGmstValue::Float(0.06)),
    ("fDamageToArmorPercentage", StaticGmstValue::Float(9.0)),
    ("fRepairArmorerBase", StaticGmstValue::Float(1.0)),
    ("fRepairArmorerMult", StaticGmstValue::Float(1.0)),
    ("fRepairStrengthMult", StaticGmstValue::Float(0.1)),
    ("fRepairSkillBreakBase", StaticGmstValue::Float(30.0)),
    ("fRepairSkillBreakMult", StaticGmstValue::Float(-0.2)),
    ("fPerkLightArmorMasterRatingMult", StaticGmstValue::Float(1.5)),
    ("fPerkLightArmorNoviceDamageMult", StaticGmstValue::Float(1.5)),
    ("fPerkLightArmorJourneymanDamageMult", StaticGmstValue::Float(0.5)),
    ("fPerkHeavyArmorNoviceDamageMult", StaticGmstValue::Float(1.5)),
    ("fPerkHeavyArmorJourneymanDamageMult", StaticGmstValue::Float(0.5)),
    // ---- Magic, Spellmaking, Enchanting & Vampirism Sun Damage ----
    ("fMagicCostScale", StaticGmstValue::Float(1.28)),
    ("fMagicDurMagBaseCostMult", StaticGmstValue::Float(0.1)),
    ("fMagicAreaBaseCostMult", StaticGmstValue::Float(0.15)),
    ("fMagicRangeTargetCostMult", StaticGmstValue::Float(1.5)),
    ("fMagicUnitsPerFoot", StaticGmstValue::Float(22.0)),
    ("fMagicCasterSkillCostBase", StaticGmstValue::Float(0.2)),
    ("fMagicCasterSkillCostMult", StaticGmstValue::Float(1.2)),
    ("fMagicSpellLevelApprenticeMin", StaticGmstValue::Float(25.5)),
    ("fMagicSpellLevelJourneymanMin", StaticGmstValue::Float(62.5)),
    ("fMagicSpellLevelExpertMin", StaticGmstValue::Float(149.5)),
    ("fMagicSpellLevelMasterMin", StaticGmstValue::Float(399.5)),
    ("fMagicArmorPenaltyMin", StaticGmstValue::Float(0.05)),
    ("fMagicArmorPenaltyMax", StaticGmstValue::Float(0.30)),
    ("fMagicLevelMagnitudeMult", StaticGmstValue::Float(0.25)),
    ("iMagnitudeLevelAffectsAll", StaticGmstValue::Int(25)),
    ("fMagicDispelMagnitudeMult", StaticGmstValue::Float(5.0)),
    ("fSpellmakingGoldMult", StaticGmstValue::Float(3.0)),
    ("fRechargeGoldMult", StaticGmstValue::Float(1.0)),
    ("fMagicCEEnchantMagOffset", StaticGmstValue::Float(5.0)),
    ("fMagicDefaultCEEnchantFactor", StaticGmstValue::Float(1.0)),
    ("fMagicDefaultCEBarterFactor", StaticGmstValue::Float(1.0)),
    ("fEnchantmentPointsMult", StaticGmstValue::Float(0.4)),
    ("fEnchantmentGoldMult", StaticGmstValue::Float(10.0)),
    ("fEnchantPettyLimit", StaticGmstValue::Float(15.0)),
    ("fEnchantLesserLimit", StaticGmstValue::Float(25.0)),
    ("fEnchantCommonLimit", StaticGmstValue::Float(40.0)),
    ("fEnchantGreaterLimit", StaticGmstValue::Float(60.0)),
    ("fEnchantGrandLimit", StaticGmstValue::Float(85.0)),
    ("iSoulLevelValuePetty", StaticGmstValue::Int(150)),
    ("iSoulLevelValueLesser", StaticGmstValue::Int(300)),
    ("iSoulLevelValueCommon", StaticGmstValue::Int(800)),
    ("iSoulLevelValueGreater", StaticGmstValue::Int(1200)),
    ("iSoulLevelValueGrand", StaticGmstValue::Int(1600)),
    ("fMagickaReturnBase", StaticGmstValue::Float(0.75)),
    ("fMagickaReturnMult", StaticGmstValue::Float(0.02)),
    ("fPCBaseMagickaMult", StaticGmstValue::Float(1.0)),
    ("fNPCBaseMagickaMult", StaticGmstValue::Float(1.5)),
    ("fMagicSunDamageBaseDamage", StaticGmstValue::Float(1.0)),
    ("fMagicSunDamageSunHiddenScale", StaticGmstValue::Float(0.2)),
    ("fMagicSunDamageWaterScale", StaticGmstValue::Float(0.2)),
    ("fMagicDiseaseTransferBase", StaticGmstValue::Float(0.0)),
    ("fMagicDiseaseTransferMult", StaticGmstValue::Float(0.15)),
    ("fMagicFatigueDrainBase", StaticGmstValue::Float(1.0)),
    ("fMagicFatigueDrainMult", StaticGmstValue::Float(0.0)),
    // ---- Alchemy ----
    ("fPotionGoldValueMult", StaticGmstValue::Float(0.45)),
    ("fPotionMortPestleMult", StaticGmstValue::Float(0.25)),
    ("fPotionT1AleDurMult", StaticGmstValue::Float(-0.02)),
    ("fPotionT1AleMagMult", StaticGmstValue::Float(-0.02)),
    ("fPotionT1CalDurMult", StaticGmstValue::Float(0.01)),
    ("fPotionT1RetDurMult", StaticGmstValue::Float(0.01)),
    ("fPotionT2AleDurMult", StaticGmstValue::Float(-0.02)),
    ("fPotionT3AleMagMult", StaticGmstValue::Float(-0.02)),
    ("iMagicMaxPotionsNovice", StaticGmstValue::Int(4)),
    ("iMagicMaxPotionsApprentice", StaticGmstValue::Int(4)),
    ("iMagicMaxPotionsJourneyman", StaticGmstValue::Int(4)),
    ("iMagicMaxPotionsExpert", StaticGmstValue::Int(4)),
    ("iMagicMaxPotionsMaster", StaticGmstValue::Int(4)),
    ("iAllowAlchemyDuringCombat", StaticGmstValue::Int(0)),
    ("fWortcraftFatigueMag", StaticGmstValue::Float(5.0)),
    ("fWortcraftChanceIntDenom", StaticGmstValue::Float(0.0)),
    ("fWortcraftChanceLuckDenom", StaticGmstValue::Float(0.0)),
    // ---- Stealth (All 17 Detection GMSTs + Thresholds + Sneak Attacks + Pickpocket) ----
    ("fSneakMaxDistance", StaticGmstValue::Float(1500.0)),
    ("fSneakExteriorDistanceMult", StaticGmstValue::Float(2.0)),
    ("fSneakBaseValue", StaticGmstValue::Float(-25.0)),
    ("fSneakBootWeightBase", StaticGmstValue::Float(14.0)),
    ("fSneakBootWeightMult", StaticGmstValue::Float(1.0)),
    ("fSneakRunningMult", StaticGmstValue::Float(1.3)),
    ("fSneakSoundsMult", StaticGmstValue::Float(1.6)),
    ("fSneakSoundLosMult", StaticGmstValue::Float(1.0)),
    ("fSneakTargetInCombatBonus", StaticGmstValue::Float(25.0)),
    ("fSneakTargetAttackBonus", StaticGmstValue::Float(100.0)),
    ("fSneakSleepBonus", StaticGmstValue::Float(-10.0)),
    ("fSneakLightMult", StaticGmstValue::Float(1.4)),
    ("fSneakSwimmingLightMult", StaticGmstValue::Float(0.5)),
    ("fSneakSkillMult", StaticGmstValue::Float(0.5)),
    ("fDetectionSneakLightMod", StaticGmstValue::Float(-5.0)),
    ("fDetectionNightEyeBonus", StaticGmstValue::Float(3.0)),
    ("fSpellCastingDetectionMod", StaticGmstValue::Float(20.0)),
    ("fSneakUnseenMin", StaticGmstValue::Float(0.0)),
    ("fSneakSeenMin", StaticGmstValue::Float(0.0)),
    ("fSneakNoticedMin", StaticGmstValue::Float(-20.0)),
    ("fSneakLostMin", StaticGmstValue::Float(-20.0)),
    ("iAICombatMinDetection", StaticGmstValue::Int(-50)),
    ("iSneakSkillUseDistance", StaticGmstValue::Int(1000)),
    ("fPerkSneakAttackMeleeNoviceMult", StaticGmstValue::Float(4.0)),
    ("fPerkSneakAttackMeleeApprenticeMult", StaticGmstValue::Float(6.0)),
    ("fPerkSneakAttackMeleeJourneymanMult", StaticGmstValue::Float(6.0)),
    ("fPerkSneakAttackMeleeExpertMult", StaticGmstValue::Float(6.0)),
    ("fPerkSneakAttackMeleeMasterMult", StaticGmstValue::Float(6.0)),
    ("fPerkSneakAttackMarksmanNoviceMult", StaticGmstValue::Float(2.0)),
    ("fPerkSneakAttackMarksmanApprenticeMult", StaticGmstValue::Float(3.0)),
    ("fPerkSneakAttackMarksmanJourneymanMult", StaticGmstValue::Float(3.0)),
    ("fPerkSneakAttackMarksmanExpertMult", StaticGmstValue::Float(3.0)),
    ("fPerkSneakAttackMarksmanMasterMult", StaticGmstValue::Float(3.0)),
    ("fPickPocketMinChance", StaticGmstValue::Float(5.0)),
    ("fPickPocketMaxChance", StaticGmstValue::Float(85.0)),
    ("fPickPocketActorSkillBase", StaticGmstValue::Float(40.0)),
    ("fPickPocketActorSkillMult", StaticGmstValue::Float(0.6)),
    ("fPickPocketTargetSkillMult", StaticGmstValue::Float(-0.6)),
    ("fPickPocketAmountMult", StaticGmstValue::Float(-0.1)),
    // ---- Barter, Mercantile & Haggle ----
    ("fBarterBuyBase", StaticGmstValue::Float(300.0)),
    ("fBarterBuyMult", StaticGmstValue::Float(9.9)),
    ("fBarterSellBase", StaticGmstValue::Float(-20.0)),
    ("fBarterSellMult", StaticGmstValue::Float(5.0)),
    ("fBarterDispBase", StaticGmstValue::Float(1.5)),
    ("fBarterHaggleBase", StaticGmstValue::Float(0.55)),
    ("fBarterHaggleCurve", StaticGmstValue::Float(1.0)),
    ("fBarterHaggleDispMult", StaticGmstValue::Float(0.5)),
    ("fBarterHaggleMax", StaticGmstValue::Float(40.0)),
    ("iPerkExtraBarterGoldMaster", StaticGmstValue::Int(500)),
    // Vanilla TES4 CS spelling omits the second 'i' in Responsibility.
    ("iLowResponsiblityLevel", StaticGmstValue::Int(30)),
    ("iMerchantRespawnDay1", StaticGmstValue::Int(0)),
    ("iMerchantRespawnDay2", StaticGmstValue::Int(3)),
    // ---- Persuasion, Disposition & Bribe ----
    ("fBribeBase", StaticGmstValue::Float(2.0)),
    ("fBribeMult", StaticGmstValue::Float(0.3)),
    ("fBribeCostCurve", StaticGmstValue::Float(1.5)),
    ("fBribeCurve", StaticGmstValue::Float(0.75)),
    ("fBribeNPCLevelMult", StaticGmstValue::Float(0.1)),
    ("fBribeScale", StaticGmstValue::Float(1.0)),
    ("fBribeSpeechcraftMult", StaticGmstValue::Float(0.03)),
    ("fPersuasionCurve", StaticGmstValue::Float(1.3)),
    ("fPersuasionMod", StaticGmstValue::Float(0.3)),
    ("fPersuasionReactionLove", StaticGmstValue::Float(100.0)),
    ("fPersuasionReactionLike", StaticGmstValue::Float(50.0)),
    ("fPersuasionReactionDislike", StaticGmstValue::Float(-50.0)),
    ("fPersuasionReactionHate", StaticGmstValue::Float(-150.0)),
    ("fPersuasionMaxDisposition", StaticGmstValue::Float(100.0)),
    ("fPersuasionMinDisposition", StaticGmstValue::Float(0.0)),
    ("fDispActorPerMult", StaticGmstValue::Float(1.5)),
    ("fDispTargetPerMult", StaticGmstValue::Float(0.5)),
    ("fDispTargetWeaponBase", StaticGmstValue::Float(-10.0)),
    ("fDispTargetFameMult", StaticGmstValue::Float(0.3)),
    ("fDispTargetInfamyMult", StaticGmstValue::Float(-0.5)),
    ("fDispInfamyMax", StaticGmstValue::Float(20.0)),
    ("fDispTargetFactionRankBase", StaticGmstValue::Float(1.0)),
    // ---- Crime, Bounty & Jail ----
    ("iCrimeGoldAttack", StaticGmstValue::Int(40)),
    ("iCrimeGoldAttackMin", StaticGmstValue::Int(500)),
    ("iCrimeGoldMurder", StaticGmstValue::Int(1000)),
    ("iCrimeGoldPickpocket", StaticGmstValue::Int(25)),
    ("iCrimeGoldStealHorse", StaticGmstValue::Int(250)),
    // Vanilla TES4 CS spelling uses double 's'.
    ("iCrimeGoldTresspass", StaticGmstValue::Int(5)),
    ("iCrimeGoldJailBreak", StaticGmstValue::Int(50)),
    ("fCrimeGoldSteal", StaticGmstValue::Float(0.5)),
    ("fCrimeDispAttack", StaticGmstValue::Float(-10.0)),
    ("fCrimeDispMurder", StaticGmstValue::Float(-50.0)),
    ("fCrimeDispPersonal", StaticGmstValue::Float(2.0)),
    ("fCrimeDispPickpocket", StaticGmstValue::Float(-25.0)),
    ("fCrimeDispSteal", StaticGmstValue::Float(-0.5)),
    ("fCrimeDispTresspass", StaticGmstValue::Float(-20.0)),
    ("iCrimeDaysInPrisonMod", StaticGmstValue::Int(100)),
    ("iCrimeAlarmRecDistance", StaticGmstValue::Int(4000)),
    ("iNumberGuardsCrimeResponse", StaticGmstValue::Int(4)),
    ("fCrimeAlarmRespMult", StaticGmstValue::Float(2.0)),
    ("fAITrespassWarningTimer", StaticGmstValue::Float(30.0)),
    ("fAIYieldBase", StaticGmstValue::Float(-20.0)),
    // ---- Lockpicking ----
    ("fLockPickAutoBase", StaticGmstValue::Float(45.0)),
    ("fLockPickAutoDifficulty", StaticGmstValue::Float(-0.5)),
    ("fLockPickAutoOffset", StaticGmstValue::Float(0.0)),
    ("fLockPickQualityBase", StaticGmstValue::Float(1.0)),
    ("fLockPickQualityMult", StaticGmstValue::Float(1.0)),
    ("fLockPickBreakBase", StaticGmstValue::Float(0.0)),
    ("fLockPickBreakMult", StaticGmstValue::Float(1.0)),
    ("iLockLevelMaxVeryEasy", StaticGmstValue::Int(7)),
    ("iLockLevelMaxEasy", StaticGmstValue::Int(20)),
    ("iLockLevelMaxAverage", StaticGmstValue::Int(40)),
    ("iLockLevelMaxHard", StaticGmstValue::Int(80)),
    ("iLockLevelMaxVeryHard", StaticGmstValue::Int(99)),
    // ---- Training, Leveling, Skills & World Respawn ----
    ("iTrainingSkills", StaticGmstValue::Int(5)),
    ("fTrainingCostMult", StaticGmstValue::Float(10.0)),
    ("fSkillUseExp", StaticGmstValue::Float(1.5)),
    ("fSkillUseFactor", StaticGmstValue::Float(0.35)),
    ("fSkillUseMajorMult", StaticGmstValue::Float(0.75)),
    ("fSkillUseMinorMult", StaticGmstValue::Float(1.25)),
    ("fSkillUseSpecMult", StaticGmstValue::Float(0.75)),
    ("fActorLuckSkillMult", StaticGmstValue::Float(0.4)),
    // LuckModifier = iActorLuckSkillBase + fActorLuckSkillMult * Luck = -20 + 0.4 * Luck = 0.4 * (Luck - 50)
    ("iActorLuckSkillBase", StaticGmstValue::Int(-20)),
    ("iLevelUpSkillCount", StaticGmstValue::Int(10)),
    ("iLevelUp01Mult", StaticGmstValue::Int(2)),
    ("iLevelUp02Mult", StaticGmstValue::Int(2)),
    ("iLevelUp03Mult", StaticGmstValue::Int(2)),
    ("iLevelUp04Mult", StaticGmstValue::Int(2)),
    ("iLevelUp05Mult", StaticGmstValue::Int(3)),
    ("iLevelUp06Mult", StaticGmstValue::Int(3)),
    ("iLevelUp07Mult", StaticGmstValue::Int(3)),
    ("iLevelUp08Mult", StaticGmstValue::Int(4)),
    ("iLevelUp09Mult", StaticGmstValue::Int(4)),
    ("iLevelUp10Mult", StaticGmstValue::Int(5)),
    ("iSkillApprenticeMin", StaticGmstValue::Int(25)),
    ("iSkillJourneymanMin", StaticGmstValue::Int(50)),
    ("iSkillExpertMin", StaticGmstValue::Int(75)),
    ("iSkillMasterMin", StaticGmstValue::Int(100)),
    ("fStatsHealthLevelMult", StaticGmstValue::Float(0.1)),
    ("fStatsHealthStartMult", StaticGmstValue::Float(1.0)),
    ("fPCBaseHealthMult", StaticGmstValue::Float(2.0)),
    ("fNPCAttributeHealthMult", StaticGmstValue::Float(0.5)),
    ("iNPCBasePerLevelHealthMult", StaticGmstValue::Int(4)),
    ("fLowLevelNPCBaseHealthMult", StaticGmstValue::Float(0.4)),
    ("iLowLevelNPCMaxLevel", StaticGmstValue::Int(4)),
    ("iHoursToRespawnCell", StaticGmstValue::Int(72)),
    ("iLevCreaLevelDifferenceMax", StaticGmstValue::Int(8)),
    ("iLevItemLevelDifferenceMax", StaticGmstValue::Int(8)),
];

/// Case-insensitive lookup in [`CANONICAL_OBLIVION_GMSTS`].
pub fn canonical_oblivion_default(name: &str) -> Option<GmstValue> {
    CANONICAL_OBLIVION_GMSTS
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.to_owned_value())
}

/// Layered Oblivion GMST table: explicit ESM/ESP/runtime overrides sit strictly on top
/// of [`CANONICAL_OBLIVION_GMSTS`], guaranteeing Oblivion never falls back to FNV defaults.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct OblivionGmstTable {
    /// Overrides keyed by ASCII-lowercased GMST Editor ID.
    overrides: BTreeMap<String, GmstValue>,
}

impl OblivionGmstTable {
    /// Returns a table backed purely by canonical 2006 Oblivion GMST defaults.
    pub fn canonical_defaults() -> Self {
        Self { overrides: BTreeMap::new() }
    }

    /// Layers explicit ESM/ESP/runtime overrides on top of canonical Oblivion defaults.
    pub fn from_esm_overrides<I>(overrides: I) -> Self
    where
        I: IntoIterator<Item = (String, GmstValue)>,
    {
        let mut table = Self::canonical_defaults();
        for (name, value) in overrides {
            table.set_override(name, value);
        }
        table
    }

    /// Loads winning `GMST` overrides directly from a TES4 [`LoadOrder`].
    ///
    /// Returns `None` if `lo` is not an Oblivion load order (no `HeaderFormat::Tes4`
    /// plugin, or `FalloutNV.esm` is present so TTW/FNV always wins).
    pub fn load_from_load_order(lo: &LoadOrder<'_>) -> Option<Self> {
        let has_tes4 = lo.plugins.iter().any(|p| p.format == HeaderFormat::Tes4);
        let has_fnv = lo
            .plugins
            .iter()
            .any(|p| p.name.eq_ignore_ascii_case("FalloutNV.esm"));
        if !has_tes4 || has_fnv {
            return None;
        }

        let mut table = Self::canonical_defaults();
        for defs in lo.index.values() {
            let Some(last) = defs.last() else { continue };
            let pi = last.plugin as usize;
            let Some(recs) = lo.records.get(pi) else { continue };
            let Some(&rec) = recs.get(last.ordinal as usize) else { continue };
            if &rec.header.sig != b"GMST" {
                continue;
            }
            if let Some((edid, val)) = decode_tes4_gmst_record(rec) {
                table.set_override(edid, val);
            }
        }
        Some(table)
    }

    /// Sets or replaces an override (case-insensitive key).
    pub fn set_override(&mut self, name: impl Into<String>, value: GmstValue) {
        let key = name.into().to_ascii_lowercase();
        self.overrides.insert(key, value);
    }

    /// Removes an override so lookups fall back to canonical Oblivion defaults.
    pub fn clear_override(&mut self, name: &str) -> Option<GmstValue> {
        self.overrides.remove(&name.to_ascii_lowercase())
    }

    /// Returns `true` if `name` has an explicit ESM or runtime override.
    pub fn is_overridden(&self, name: &str) -> bool {
        self.overrides.contains_key(&name.to_ascii_lowercase())
    }

    /// Number of active ESM/runtime overrides layered over canonical defaults.
    pub fn override_count(&self) -> usize {
        self.overrides.len()
    }

    /// Number of canonical built-in Oblivion GMST defaults in this registry.
    pub const fn default_count() -> usize {
        CANONICAL_OBLIVION_GMSTS.len()
    }

    /// Resolves `name`: override first, then [`CANONICAL_OBLIVION_GMSTS`].
    pub fn get(&self, name: &str) -> Option<GmstValue> {
        let key = name.to_ascii_lowercase();
        if let Some(v) = self.overrides.get(&key) {
            return Some(v.clone());
        }
        canonical_oblivion_default(&key)
    }

    pub fn get_float(&self, name: &str) -> Option<f32> {
        self.get(name)?.as_f32()
    }

    pub fn get_int(&self, name: &str) -> Option<i32> {
        self.get(name)?.as_i32()
    }

    pub fn get_str(&self, name: &str) -> Option<String> {
        match self.get(name)? {
            GmstValue::Str(s) => Some(s),
            _ => None,
        }
    }

    pub fn float_or(&self, name: &str, fallback: f32) -> f32 {
        self.get_float(name).unwrap_or(fallback)
    }

    pub fn int_or(&self, name: &str, fallback: i32) -> i32 {
        self.get_int(name).unwrap_or(fallback)
    }

    /// Returns all active override keys and values (useful for diagnostics/tests).
    pub fn overrides(&self) -> &BTreeMap<String, GmstValue> {
        &self.overrides
    }

    // ---- Domain-Grouped Typed Views ------------------------------------------

    /// Extracts all 17 Oblivion stealth detection GMSTs + thresholds.
    pub fn stealth_gmsts(&self) -> StealthGmsts {
        StealthGmsts {
            max_distance: self.float_or("fSneakMaxDistance", 1500.0),
            exterior_distance_mult: self.float_or("fSneakExteriorDistanceMult", 2.0),
            base_value: self.float_or("fSneakBaseValue", -25.0),
            boot_weight_base: self.float_or("fSneakBootWeightBase", 14.0),
            boot_weight_mult: self.float_or("fSneakBootWeightMult", 1.0),
            running_mult: self.float_or("fSneakRunningMult", 1.3),
            sounds_mult: self.float_or("fSneakSoundsMult", 1.6),
            sound_los_mult: self.float_or("fSneakSoundLosMult", 1.0),
            target_in_combat_bonus: self.float_or("fSneakTargetInCombatBonus", 25.0),
            target_attack_bonus: self.float_or("fSneakTargetAttackBonus", 100.0),
            sleep_bonus: self.float_or("fSneakSleepBonus", -10.0),
            light_mult: self.float_or("fSneakLightMult", 1.4),
            swimming_light_mult: self.float_or("fSneakSwimmingLightMult", 0.5),
            skill_mult: self.float_or("fSneakSkillMult", 0.5),
            detection_sneak_light_mod: self.float_or("fDetectionSneakLightMod", -5.0),
            detection_night_eye_bonus: self.float_or("fDetectionNightEyeBonus", 3.0),
            spell_casting_detection_mod: self.float_or("fSpellCastingDetectionMod", 20.0),
            unseen_min: self.float_or("fSneakUnseenMin", 0.0),
            seen_min: self.float_or("fSneakSeenMin", 0.0),
            noticed_min: self.float_or("fSneakNoticedMin", -20.0),
            lost_min: self.float_or("fSneakLostMin", -20.0),
            combat_min_detection: self.int_or("iAICombatMinDetection", -50),
        }
    }

    /// Extracts Mercantile barter & haggle GMSTs.
    pub fn barter_gmsts(&self) -> BarterGmsts {
        BarterGmsts {
            buy_base: self.float_or("fBarterBuyBase", 300.0),
            buy_mult: self.float_or("fBarterBuyMult", 9.9),
            sell_base: self.float_or("fBarterSellBase", -20.0),
            sell_mult: self.float_or("fBarterSellMult", 5.0),
            disp_base: self.float_or("fBarterDispBase", 1.5),
            haggle_base: self.float_or("fBarterHaggleBase", 0.55),
            haggle_curve: self.float_or("fBarterHaggleCurve", 1.0),
            haggle_disp_mult: self.float_or("fBarterHaggleDispMult", 0.5),
            haggle_max: self.float_or("fBarterHaggleMax", 40.0),
            extra_barter_gold_master: self.int_or("iPerkExtraBarterGoldMaster", 500),
            low_responsibility_level: self.int_or("iLowResponsiblityLevel", 30),
        }
    }

    /// Extracts Bribe & Persuasion Wheel GMSTs.
    pub fn persuasion_bribe_gmsts(&self) -> PersuasionBribeGmsts {
        PersuasionBribeGmsts {
            bribe_cost_curve: self.float_or("fBribeCostCurve", 1.5),
            bribe_curve: self.float_or("fBribeCurve", 0.75),
            bribe_npc_level_mult: self.float_or("fBribeNPCLevelMult", 0.1),
            bribe_scale: self.float_or("fBribeScale", 1.0),
            bribe_speechcraft_mult: self.float_or("fBribeSpeechcraftMult", 0.03),
            persuasion_curve: self.float_or("fPersuasionCurve", 1.3),
            persuasion_mod: self.float_or("fPersuasionMod", 0.3),
            reaction_love: self.float_or("fPersuasionReactionLove", 100.0),
            reaction_like: self.float_or("fPersuasionReactionLike", 50.0),
            reaction_dislike: self.float_or("fPersuasionReactionDislike", -50.0),
            reaction_hate: self.float_or("fPersuasionReactionHate", -150.0),
            disp_target_weapon_base: self.float_or("fDispTargetWeaponBase", -10.0),
        }
    }

    /// Extracts Lockpicking & Security GMSTs.
    pub fn lockpick_gmsts(&self) -> LockpickGmsts {
        LockpickGmsts {
            auto_base: self.float_or("fLockPickAutoBase", 45.0),
            auto_difficulty: self.float_or("fLockPickAutoDifficulty", -0.5),
            auto_offset: self.float_or("fLockPickAutoOffset", 0.0),
            quality_base: self.float_or("fLockPickQualityBase", 1.0),
            quality_mult: self.float_or("fLockPickQualityMult", 1.0),
            level_max_very_easy: self.int_or("iLockLevelMaxVeryEasy", 7),
            level_max_easy: self.int_or("iLockLevelMaxEasy", 20),
            level_max_average: self.int_or("iLockLevelMaxAverage", 40),
            level_max_hard: self.int_or("iLockLevelMaxHard", 80),
            level_max_very_hard: self.int_or("iLockLevelMaxVeryHard", 99),
        }
    }

    /// Extracts Enchanting Altar & Soul Gem GMSTs.
    pub fn enchanting_gmsts(&self) -> EnchantingGmsts {
        EnchantingGmsts {
            ce_mag_offset: self.float_or("fMagicCEEnchantMagOffset", 5.0),
            ce_enchant_factor: self.float_or("fMagicDefaultCEEnchantFactor", 1.0),
            ce_barter_factor: self.float_or("fMagicDefaultCEBarterFactor", 1.0),
            weapon_points_mult: self.float_or("fEnchantmentPointsMult", 0.4),
            petty_limit: self.float_or("fEnchantPettyLimit", 15.0),
            lesser_limit: self.float_or("fEnchantLesserLimit", 25.0),
            common_limit: self.float_or("fEnchantCommonLimit", 40.0),
            greater_limit: self.float_or("fEnchantGreaterLimit", 60.0),
            grand_limit: self.float_or("fEnchantGrandLimit", 85.0),
            soul_petty: self.int_or("iSoulLevelValuePetty", 150),
            soul_lesser: self.int_or("iSoulLevelValueLesser", 300),
            soul_common: self.int_or("iSoulLevelValueCommon", 800),
            soul_greater: self.int_or("iSoulLevelValueGreater", 1200),
            soul_grand: self.int_or("iSoulLevelValueGrand", 1600),
            recharge_gold_mult: self.float_or("fRechargeGoldMult", 1.0),
        }
    }

    /// Extracts Training & Luck-Skill GMSTs.
    pub fn training_and_luck_gmsts(&self) -> TrainingAndLuckGmsts {
        TrainingAndLuckGmsts {
            trainings_per_level: self.int_or("iTrainingSkills", 5).max(0) as u32,
            training_cost_mult: self.float_or("fTrainingCostMult", 10.0),
            luck_skill_base: self.int_or("iActorLuckSkillBase", -20),
            luck_skill_mult: self.float_or("fActorLuckSkillMult", 0.4),
        }
    }
}

/// Decodes a raw TES4 `GMST` record (`EDID` + `DATA`) into `(edid, GmstValue)`.
pub fn decode_tes4_gmst_record(rec: &fnv_esm::raw::Record) -> Option<(String, GmstValue)> {
    let subs = rec.subrecords().ok()?;
    let mut edid: Option<String> = None;
    let mut data: Option<Vec<u8>> = None;

    for sub in &subs {
        match &sub.sig {
            b"EDID" => {
                let raw = sub.data.split(|&b| b == 0).next().unwrap_or(&[]);
                let s = String::from_utf8_lossy(raw).into_owned();
                if !s.is_empty() {
                    edid = Some(s);
                }
            }
            b"DATA" => {
                data = Some(sub.data.clone());
            }
            _ => {}
        }
    }

    let edid = edid?;
    let data = data?;
    let first = edid.as_bytes().first().copied()?.to_ascii_lowercase();
    let val = match first {
        b'f' if data.len() == 4 => {
            let arr: [u8; 4] = [data[0], data[1], data[2], data[3]];
            GmstValue::Float(f32::from_le_bytes(arr))
        }
        b'i' if data.len() == 4 => {
            let arr: [u8; 4] = [data[0], data[1], data[2], data[3]];
            GmstValue::Int(i32::from_le_bytes(arr))
        }
        b's' => {
            let raw = data.split(|&b| b == 0).next().unwrap_or(&[]);
            GmstValue::Str(String::from_utf8_lossy(raw).into_owned())
        }
        _ => return None,
    };
    Some((edid, val))
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct StealthGmsts {
    pub max_distance: f32,
    pub exterior_distance_mult: f32,
    pub base_value: f32,
    pub boot_weight_base: f32,
    pub boot_weight_mult: f32,
    pub running_mult: f32,
    pub sounds_mult: f32,
    pub sound_los_mult: f32,
    pub target_in_combat_bonus: f32,
    pub target_attack_bonus: f32,
    pub sleep_bonus: f32,
    pub light_mult: f32,
    pub swimming_light_mult: f32,
    pub skill_mult: f32,
    pub detection_sneak_light_mod: f32,
    pub detection_night_eye_bonus: f32,
    pub spell_casting_detection_mod: f32,
    pub unseen_min: f32,
    pub seen_min: f32,
    pub noticed_min: f32,
    pub lost_min: f32,
    pub combat_min_detection: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct BarterGmsts {
    pub buy_base: f32,
    pub buy_mult: f32,
    pub sell_base: f32,
    pub sell_mult: f32,
    pub disp_base: f32,
    pub haggle_base: f32,
    pub haggle_curve: f32,
    pub haggle_disp_mult: f32,
    pub haggle_max: f32,
    pub extra_barter_gold_master: i32,
    pub low_responsibility_level: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PersuasionBribeGmsts {
    pub bribe_cost_curve: f32,
    pub bribe_curve: f32,
    pub bribe_npc_level_mult: f32,
    pub bribe_scale: f32,
    pub bribe_speechcraft_mult: f32,
    pub persuasion_curve: f32,
    pub persuasion_mod: f32,
    pub reaction_love: f32,
    pub reaction_like: f32,
    pub reaction_dislike: f32,
    pub reaction_hate: f32,
    pub disp_target_weapon_base: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct LockpickGmsts {
    pub auto_base: f32,
    pub auto_difficulty: f32,
    pub auto_offset: f32,
    pub quality_base: f32,
    pub quality_mult: f32,
    pub level_max_very_easy: i32,
    pub level_max_easy: i32,
    pub level_max_average: i32,
    pub level_max_hard: i32,
    pub level_max_very_hard: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct EnchantingGmsts {
    pub ce_mag_offset: f32,
    pub ce_enchant_factor: f32,
    pub ce_barter_factor: f32,
    pub weapon_points_mult: f32,
    pub petty_limit: f32,
    pub lesser_limit: f32,
    pub common_limit: f32,
    pub greater_limit: f32,
    pub grand_limit: f32,
    pub soul_petty: i32,
    pub soul_lesser: i32,
    pub soul_common: i32,
    pub soul_greater: i32,
    pub soul_grand: i32,
    pub recharge_gold_mult: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TrainingAndLuckGmsts {
    pub trainings_per_level: u32,
    pub training_cost_mult: f32,
    pub luck_skill_base: i32,
    pub luck_skill_mult: f32,
}

// ============================================================================
// 2. Complete Oblivion TES4 Actor Value Table (Codes 0..=71)
// ============================================================================

/// High-level category of a TES4 Actor Value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum OblivionAvCategory {
    Attribute,
    Vital,
    Skill,
    AiAndReputation,
    MagicAndResistance,
}

/// Complete canonical TES4 Oblivion Actor Value index table (`0..=71`, 72 entries)
/// [documented: UESP CS Category:Actor Values].
///
/// Kept strictly distinct from FNV's `0..=76` actor-value table (`crate::actor_values`)
/// so Oblivion scripts, `MGEF`s, and skills never mis-index FNV stats.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum OblivionActorValue {
    // Attributes (0..=7)
    Strength = 0,
    Intelligence = 1,
    Willpower = 2,
    Agility = 3,
    Speed = 4,
    Endurance = 5,
    Personality = 6,
    Luck = 7,
    // Vitals & Encumbrance (8..=11)
    Health = 8,
    Magicka = 9,
    Fatigue = 10,
    Encumbrance = 11,
    // Combat Skills (12..=18)
    Armorer = 12,
    Athletics = 13,
    Blade = 14,
    Block = 15,
    Blunt = 16,
    HandToHand = 17,
    HeavyArmor = 18,
    // Magic Skills (19..=25)
    Alchemy = 19,
    Alteration = 20,
    Conjuration = 21,
    Destruction = 22,
    Illusion = 23,
    Mysticism = 24,
    Restoration = 25,
    // Stealth Skills (26..=32)
    Acrobatics = 26,
    LightArmor = 27,
    Marksman = 28,
    Mercantile = 29,
    Security = 30,
    Sneak = 31,
    Speechcraft = 32,
    // AI & Reputation (33..=39)
    Aggression = 33,
    Confidence = 34,
    Energy = 35,
    Responsibility = 36,
    Bounty = 37,
    Fame = 38,
    Infamy = 39,
    // Magic, Combat Bonuses & Resistances (40..=71)
    MagickaMultiplier = 40,
    NightEyeBonus = 41,
    AttackBonus = 42,
    DefendBonus = 43,
    CastingPenalty = 44,
    Blindness = 45,
    Chameleon = 46,
    Invisibility = 47,
    Paralysis = 48,
    Silence = 49,
    Confusion = 50,
    DetectItemRange = 51,
    SpellAbsorbChance = 52,
    SpellReflectChance = 53,
    SwimSpeedMultiplier = 54,
    WaterBreathing = 55,
    WaterWalking = 56,
    StuntedMagicka = 57,
    DetectLifeRange = 58,
    ReflectDamage = 59,
    Telekinesis = 60,
    ResistFire = 61,
    ResistFrost = 62,
    ResistDisease = 63,
    ResistMagic = 64,
    ResistNormalWeapons = 65,
    ResistParalysis = 66,
    ResistPoison = 67,
    ResistShock = 68,
    Vampirism = 69,
    Darkness = 70,
    ResistWaterDamage = 71,
}

impl OblivionActorValue {
    /// Highest valid TES4 Actor Value code (`71`).
    pub const MAX_CODE: u16 = 71;

    /// All 72 canonical TES4 Actor Values in exact index order `0..=71`.
    pub const ALL: [Self; 72] = [
        Self::Strength,
        Self::Intelligence,
        Self::Willpower,
        Self::Agility,
        Self::Speed,
        Self::Endurance,
        Self::Personality,
        Self::Luck,
        Self::Health,
        Self::Magicka,
        Self::Fatigue,
        Self::Encumbrance,
        Self::Armorer,
        Self::Athletics,
        Self::Blade,
        Self::Block,
        Self::Blunt,
        Self::HandToHand,
        Self::HeavyArmor,
        Self::Alchemy,
        Self::Alteration,
        Self::Conjuration,
        Self::Destruction,
        Self::Illusion,
        Self::Mysticism,
        Self::Restoration,
        Self::Acrobatics,
        Self::LightArmor,
        Self::Marksman,
        Self::Mercantile,
        Self::Security,
        Self::Sneak,
        Self::Speechcraft,
        Self::Aggression,
        Self::Confidence,
        Self::Energy,
        Self::Responsibility,
        Self::Bounty,
        Self::Fame,
        Self::Infamy,
        Self::MagickaMultiplier,
        Self::NightEyeBonus,
        Self::AttackBonus,
        Self::DefendBonus,
        Self::CastingPenalty,
        Self::Blindness,
        Self::Chameleon,
        Self::Invisibility,
        Self::Paralysis,
        Self::Silence,
        Self::Confusion,
        Self::DetectItemRange,
        Self::SpellAbsorbChance,
        Self::SpellReflectChance,
        Self::SwimSpeedMultiplier,
        Self::WaterBreathing,
        Self::WaterWalking,
        Self::StuntedMagicka,
        Self::DetectLifeRange,
        Self::ReflectDamage,
        Self::Telekinesis,
        Self::ResistFire,
        Self::ResistFrost,
        Self::ResistDisease,
        Self::ResistMagic,
        Self::ResistNormalWeapons,
        Self::ResistParalysis,
        Self::ResistPoison,
        Self::ResistShock,
        Self::Vampirism,
        Self::Darkness,
        Self::ResistWaterDamage,
    ];

    /// Canonical TES4 Actor Value code (`0..=71`).
    pub const fn tes4_code(self) -> u16 {
        self as u16
    }

    /// Converts a TES4 Actor Value code (`0..=71`) into an [`OblivionActorValue`].
    pub const fn from_tes4_code(code: u16) -> Option<Self> {
        if (code as usize) < Self::ALL.len() {
            Some(Self::ALL[code as usize])
        } else {
            None
        }
    }

    /// Canonical CS/OBScript identifier name for this Actor Value.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Strength => "Strength",
            Self::Intelligence => "Intelligence",
            Self::Willpower => "Willpower",
            Self::Agility => "Agility",
            Self::Speed => "Speed",
            Self::Endurance => "Endurance",
            Self::Personality => "Personality",
            Self::Luck => "Luck",
            Self::Health => "Health",
            Self::Magicka => "Magicka",
            Self::Fatigue => "Fatigue",
            Self::Encumbrance => "Encumbrance",
            Self::Armorer => "Armorer",
            Self::Athletics => "Athletics",
            Self::Blade => "Blade",
            Self::Block => "Block",
            Self::Blunt => "Blunt",
            Self::HandToHand => "HandToHand",
            Self::HeavyArmor => "HeavyArmor",
            Self::Alchemy => "Alchemy",
            Self::Alteration => "Alteration",
            Self::Conjuration => "Conjuration",
            Self::Destruction => "Destruction",
            Self::Illusion => "Illusion",
            Self::Mysticism => "Mysticism",
            Self::Restoration => "Restoration",
            Self::Acrobatics => "Acrobatics",
            Self::LightArmor => "LightArmor",
            Self::Marksman => "Marksman",
            Self::Mercantile => "Mercantile",
            Self::Security => "Security",
            Self::Sneak => "Sneak",
            Self::Speechcraft => "Speechcraft",
            Self::Aggression => "Aggression",
            Self::Confidence => "Confidence",
            Self::Energy => "Energy",
            Self::Responsibility => "Responsibility",
            Self::Bounty => "Bounty",
            Self::Fame => "Fame",
            Self::Infamy => "Infamy",
            Self::MagickaMultiplier => "MagickaMultiplier",
            Self::NightEyeBonus => "NightEyeBonus",
            Self::AttackBonus => "AttackBonus",
            Self::DefendBonus => "DefendBonus",
            Self::CastingPenalty => "CastingPenalty",
            Self::Blindness => "Blindness",
            Self::Chameleon => "Chameleon",
            Self::Invisibility => "Invisibility",
            Self::Paralysis => "Paralysis",
            Self::Silence => "Silence",
            Self::Confusion => "Confusion",
            Self::DetectItemRange => "DetectItemRange",
            Self::SpellAbsorbChance => "SpellAbsorbChance",
            Self::SpellReflectChance => "SpellReflectChance",
            Self::SwimSpeedMultiplier => "SwimSpeedMultiplier",
            Self::WaterBreathing => "WaterBreathing",
            Self::WaterWalking => "WaterWalking",
            Self::StuntedMagicka => "StuntedMagicka",
            Self::DetectLifeRange => "DetectLifeRange",
            Self::ReflectDamage => "ReflectDamage",
            Self::Telekinesis => "Telekinesis",
            Self::ResistFire => "ResistFire",
            Self::ResistFrost => "ResistFrost",
            Self::ResistDisease => "ResistDisease",
            Self::ResistMagic => "ResistMagic",
            Self::ResistNormalWeapons => "ResistNormalWeapons",
            Self::ResistParalysis => "ResistParalysis",
            Self::ResistPoison => "ResistPoison",
            Self::ResistShock => "ResistShock",
            Self::Vampirism => "Vampirism",
            Self::Darkness => "Darkness",
            Self::ResistWaterDamage => "ResistWaterDamage",
        }
    }

    /// Case-insensitive lookup by CS/OBScript name (also accepts space-separated names
    /// such as `"Hand to Hand"`, `"Heavy Armor"`, `"Light Armor"`).
    pub fn from_name(name: &str) -> Option<Self> {
        let compact: String = name
            .chars()
            .filter(|c| !c.is_ascii_whitespace() && *c != '_' && *c != '-')
            .map(|c| c.to_ascii_lowercase())
            .collect();
        Self::ALL
            .into_iter()
            .find(|av| av.name().to_ascii_lowercase() == compact)
    }

    /// High-level category for this TES4 Actor Value.
    pub const fn category(self) -> OblivionAvCategory {
        match self.tes4_code() {
            0..=7 => OblivionAvCategory::Attribute,
            8..=11 => OblivionAvCategory::Vital,
            12..=32 => OblivionAvCategory::Skill,
            33..=39 => OblivionAvCategory::AiAndReputation,
            _ => OblivionAvCategory::MagicAndResistance,
        }
    }

    /// Converts attribute AVs (`0..=7`) to [`OblivionAttribute`].
    pub const fn as_attribute(self) -> Option<OblivionAttribute> {
        OblivionAttribute::from_av(self.tes4_code() as i32)
    }

    /// Converts skill AVs (`12..=32`) to [`OblivionSkill`].
    pub const fn as_skill(self) -> Option<OblivionSkill> {
        OblivionSkill::from_av(self.tes4_code() as i32)
    }

    /// Returns `true` if vanilla OBScript `GetActorValue`/`SetActorValue`/`ModActorValue`
    /// accepts this AV directly.
    ///
    /// `Fame` (`38`) and `Infamy` (`39`) require `GetPCFame`/`GetPCInfamy` in vanilla
    /// OBScript (OBSE `*C` commands accept them) [documented: UESP CS Category:Actor Values].
    pub const fn is_vanilla_script_av(self) -> bool {
        !matches!(self, Self::Fame | Self::Infamy)
    }

    /// Returns `true` if this AV is one of the 18 Oblivion skills modified by Luck
    /// (`clamp(Skill + 0.4 * (Luck - 50), 0, 100)`).
    ///
    /// **3 documented exceptions** (ignore Luck and continue scaling past 100):
    /// `Acrobatics`, `Athletics`, and `Speechcraft` [documented: UESP Oblivion:Luck].
    pub const fn is_luck_affected_skill(self) -> bool {
        matches!(self.category(), OblivionAvCategory::Skill)
            && !matches!(self, Self::Acrobatics | Self::Athletics | Self::Speechcraft)
    }

    /// Computes effective skill value incorporating Oblivion's Luck offset
    /// (`iActorLuckSkillBase + fActorLuckSkillMult * Luck`, default `0.4 * (Luck - 50)`).
    ///
    /// - For the 18 Luck-affected skills: clamped to `[0.0, 100.0]`.
    /// - For `Acrobatics`, `Athletics`, and `Speechcraft`: ignores Luck and scales past `100`
    ///   (base cap `255.0`) [documented: UESP Oblivion:Luck].
    pub fn effective_skill_with_luck(
        self,
        skill_value: f32,
        luck: f32,
        gmst: &OblivionGmstTable,
    ) -> f32 {
        if self.is_luck_affected_skill() {
            let luck_base = gmst.int_or("iActorLuckSkillBase", -20) as f32;
            let luck_mult = gmst.float_or("fActorLuckSkillMult", 0.4);
            (skill_value + luck_base + luck_mult * luck).clamp(0.0, 100.0)
        } else {
            skill_value.max(0.0)
        }
    }

    /// Explicit cross-game mapping to FNV's `crate::actor_values` index when a direct
    /// conceptual counterpart exists, or `None` for Oblivion-only actor values.
    ///
    /// Prevents accidental index aliasing between TES4 and FNV (for example, TES4
    /// `Health = 8` maps to FNV `HEALTH = 16`, NOT FNV `CHARISMA = 8`).
    pub const fn fnv_counterpart(self) -> Option<u16> {
        match self {
            Self::Strength => Some(5),
            Self::Intelligence => Some(9),
            Self::Agility => Some(10),
            Self::Endurance => Some(7),
            Self::Personality => Some(8),
            Self::Luck => Some(11),
            Self::Health => Some(16),
            Self::Fatigue => Some(22),
            Self::Encumbrance => Some(46),
            Self::Armorer => Some(39),
            Self::Mercantile => Some(32),
            Self::Security => Some(36),
            Self::Sneak => Some(42),
            Self::Speechcraft => Some(43),
            Self::Aggression => Some(0),
            Self::Confidence => Some(1),
            Self::Energy => Some(2),
            Self::Responsibility => Some(3),
            Self::ResistPoison => Some(19),
            _ => None,
        }
    }
}
