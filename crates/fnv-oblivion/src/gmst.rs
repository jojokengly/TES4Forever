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

/// Static representation used in [`ENGINE_GMST_DEFAULTS`].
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

/// Provenance classification for an engine-level GMST default when no loaded plugin
/// supplies an explicit `GMST` record override.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GmstDefaultOrigin {
    /// `[documented]` Published TES4 Construction Set / UESP engine-builtin default.
    Documented,
    /// `[design]` Engine-side neutral fallback contract when omitted by loaded plugins.
    Design,
}

/// Individually tagged engine-level GMST default entry.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EngineGmstDefault {
    pub name: &'static str,
    pub value: StaticGmstValue,
    pub origin: GmstDefaultOrigin,
    pub rationale: &'static str,
}

/// Small, individually justified set of TES4 engine-builtin GMST defaults used ONLY
/// when a loaded plugin omits the corresponding `GMST` record. Every other absent GMST
/// resolves explicitly to [`GmstLookup::Missing`].
pub const ENGINE_GMST_DEFAULTS: &[EngineGmstDefault] = &[
    EngineGmstDefault {
        name: "fDamageWeaponMult",
        value: StaticGmstValue::Float(0.5),
        origin: GmstDefaultOrigin::Documented,
        rationale: "[documented: UESP CS fDamageWeaponMult engine default = 0.5]",
    },
    EngineGmstDefault {
        name: "fDifficultyDamageMultiplier",
        value: StaticGmstValue::Float(5.0),
        origin: GmstDefaultOrigin::Documented,
        rationale: "[documented: UESP CS fDifficultyDamageMultiplier engine default = 5.0]",
    },
    EngineGmstDefault {
        name: "fMaxArmorRating",
        value: StaticGmstValue::Float(85.0),
        origin: GmstDefaultOrigin::Documented,
        rationale: "[documented: UESP CS fMaxArmorRating engine default = 85.0]",
    },
    EngineGmstDefault {
        name: "fMagicCostScale",
        value: StaticGmstValue::Float(1.28),
        origin: GmstDefaultOrigin::Documented,
        rationale: "[documented: UESP CS fMagicCostScale engine default = 1.28]",
    },
    EngineGmstDefault {
        name: "fMagicArmorPenaltyMin",
        value: StaticGmstValue::Float(0.05),
        origin: GmstDefaultOrigin::Documented,
        rationale: "[documented: UESP CS fMagicArmorPenaltyMin engine default = 0.05]",
    },
    EngineGmstDefault {
        name: "fMagicArmorPenaltyMax",
        value: StaticGmstValue::Float(0.30),
        origin: GmstDefaultOrigin::Documented,
        rationale: "[documented: UESP CS fMagicArmorPenaltyMax engine default = 0.30]",
    },
    EngineGmstDefault {
        name: "fMagicSunDamageBaseDamage",
        value: StaticGmstValue::Float(1.0),
        origin: GmstDefaultOrigin::Documented,
        rationale: "[documented: UESP CS fMagicSunDamageBaseDamage engine default = 1.0]",
    },
    EngineGmstDefault {
        name: "fMagicSunDamageSunHiddenScale",
        value: StaticGmstValue::Float(0.2),
        origin: GmstDefaultOrigin::Documented,
        rationale: "[documented: UESP CS fMagicSunDamageSunHiddenScale engine default = 0.2]",
    },
    EngineGmstDefault {
        name: "fMagicSunDamageWaterScale",
        value: StaticGmstValue::Float(0.2),
        origin: GmstDefaultOrigin::Documented,
        rationale: "[documented: UESP CS fMagicSunDamageWaterScale engine default = 0.2]",
    },
    EngineGmstDefault {
        name: "fActorLuckSkillMult",
        value: StaticGmstValue::Float(0.4),
        origin: GmstDefaultOrigin::Documented,
        rationale: "[documented: UESP CS fActorLuckSkillMult engine default = 0.4]",
    },
    EngineGmstDefault {
        name: "iActorLuckSkillBase",
        value: StaticGmstValue::Int(-20),
        origin: GmstDefaultOrigin::Documented,
        rationale: "[documented: UESP CS iActorLuckSkillBase engine default = -20]",
    },
    EngineGmstDefault {
        name: "iTrainingSkills",
        value: StaticGmstValue::Int(5),
        origin: GmstDefaultOrigin::Documented,
        rationale: "[documented: UESP CS iTrainingSkills engine default = 5]",
    },
    EngineGmstDefault {
        name: "fTrainingCostMult",
        value: StaticGmstValue::Float(10.0),
        origin: GmstDefaultOrigin::Documented,
        rationale: "[documented: UESP CS fTrainingCostMult engine default = 10.0]",
    },
    EngineGmstDefault {
        name: "iCrimeDaysInPrisonMod",
        value: StaticGmstValue::Int(100),
        origin: GmstDefaultOrigin::Documented,
        rationale: "[documented: UESP CS iCrimeDaysInPrisonMod engine default = 100]",
    },
    EngineGmstDefault {
        name: "iHoursToRespawnCell",
        value: StaticGmstValue::Int(72),
        origin: GmstDefaultOrigin::Documented,
        rationale: "[documented: UESP CS iHoursToRespawnCell engine default = 72]",
    },
    EngineGmstDefault {
        name: "fPotionGoldValueMult",
        value: StaticGmstValue::Float(0.45),
        origin: GmstDefaultOrigin::Documented,
        rationale: "[documented: UESP CS fPotionGoldValueMult engine default = 0.45]",
    },
    EngineGmstDefault {
        name: "iMagicMaxPotionsNovice",
        value: StaticGmstValue::Int(4),
        origin: GmstDefaultOrigin::Documented,
        rationale: "[documented: UESP CS iMagicMaxPotionsNovice engine default = 4]",
    },
    EngineGmstDefault {
        name: "fRechargeGoldMult",
        value: StaticGmstValue::Float(1.0),
        origin: GmstDefaultOrigin::Documented,
        rationale: "[documented: UESP CS fRechargeGoldMult engine default = 1.0]",
    },
    EngineGmstDefault {
        name: "fSpellmakingGoldMult",
        value: StaticGmstValue::Float(3.0),
        origin: GmstDefaultOrigin::Documented,
        rationale: "[documented: UESP CS fSpellmakingGoldMult engine default = 3.0]",
    },
];

/// Explicit resolution outcome distinguishing loaded ESM/ESP winning overrides,
/// tagged engine defaults, and genuinely missing GMSTs.
#[derive(Debug, Clone, PartialEq)]
pub enum GmstLookup {
    /// Resolved from a loaded plugin `GMST` record or runtime `SetGameSetting` override.
    Loaded(GmstValue),
    /// Resolved from a tagged engine-builtin default (not overridden by any loaded plugin).
    EngineDefault {
        value: GmstValue,
        origin: GmstDefaultOrigin,
        rationale: &'static str,
    },
    /// Neither present in loaded plugins nor defined as a tagged engine default.
    Missing,
}

impl GmstLookup {
    pub fn into_value(self) -> Option<GmstValue> {
        match self {
            Self::Loaded(v) | Self::EngineDefault { value: v, .. } => Some(v),
            Self::Missing => None,
        }
    }

    pub fn is_loaded(&self) -> bool {
        matches!(self, Self::Loaded(_))
    }

    pub fn is_missing(&self) -> bool {
        matches!(self, Self::Missing)
    }
}

/// Case-insensitive lookup returning an individually justified [`EngineGmstDefault`]
/// entry from [`ENGINE_GMST_DEFAULTS`], or `None` for any GMST not in that set.
pub fn engine_gmst_default(name: &str) -> Option<EngineGmstDefault> {
    ENGINE_GMST_DEFAULTS
        .iter()
        .copied()
        .find(|e| e.name.eq_ignore_ascii_case(name))
}

/// Case-insensitive lookup in [`ENGINE_GMST_DEFAULTS`].
pub fn canonical_oblivion_default(name: &str) -> Option<GmstValue> {
    engine_gmst_default(name).map(|e| e.value.to_owned_value())
}

const fn default_use_engine_defaults() -> bool {
    true
}

/// Layered Oblivion GMST table separating loaded winning ESM/ESP overrides from
/// individually tagged engine defaults and missing GMSTs, guaranteeing Oblivion
/// never falls back to FNV defaults.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OblivionGmstTable {
    /// Overrides keyed by ASCII-lowercased GMST Editor ID (loaded from plugins/runtime).
    overrides: BTreeMap<String, GmstValue>,
    /// When `false` (`OblivionGmstTable::empty` / `load_loaded_only_from_load_order`),
    /// [`Self::get`] resolves strictly loaded overrides and returns `None` for missing GMSTs.
    #[serde(default = "default_use_engine_defaults")]
    use_engine_defaults: bool,
}

impl Default for OblivionGmstTable {
    fn default() -> Self {
        Self::canonical_defaults()
    }
}

impl OblivionGmstTable {
    /// Returns an empty table with NO loaded overrides and engine-default fallback disabled,
    /// so every absent GMST reports `Missing` / `None` unless explicitly loaded.
    pub fn empty() -> Self {
        Self {
            overrides: BTreeMap::new(),
            use_engine_defaults: false,
        }
    }

    /// Returns a table backed by tagged `[documented]` TES4 engine defaults for any GMST
    /// not explicitly overridden by loaded plugins.
    pub fn canonical_defaults() -> Self {
        Self {
            overrides: BTreeMap::new(),
            use_engine_defaults: true,
        }
    }

    /// Layers explicit ESM/ESP/runtime overrides on top of tagged engine defaults.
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

    /// Loads strictly the winning `GMST` records present in a TES4 [`LoadOrder`]
    /// with engine-default fallback disabled so missing GMSTs remain `None`.
    pub fn load_loaded_only_from_load_order(lo: &LoadOrder<'_>) -> Option<Self> {
        let mut table = Self::load_from_load_order(lo)?;
        table.use_engine_defaults = false;
        Some(table)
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

        // Collect winning GMST definitions ordered strictly by ascending (plugin, ordinal)
        // so a later plugin's GMST override always wins even when FormIDs differ.
        const RECORD_DELETED_FLAG: u32 = 0x20;
        let mut winners: Vec<(usize, usize, String, GmstValue)> = Vec::new();
        for defs in lo.index.values() {
            let Some(last) = defs.last() else { continue };
            let pi = last.plugin as usize;
            let ord = last.ordinal as usize;
            let Some(recs) = lo.records.get(pi) else { continue };
            let Some(&rec) = recs.get(ord) else { continue };
            if &rec.header.sig != b"GMST" || (rec.header.flags & RECORD_DELETED_FLAG) != 0 {
                continue;
            }
            if let Some((edid, val)) = decode_tes4_gmst_record(rec) {
                winners.push((pi, ord, edid, val));
            }
        }
        winners.sort_by_key(|(pi, ord, _, _)| (*pi, *ord));
        let mut table = Self::canonical_defaults();
        for (_, _, edid, val) in winners {
            table.set_override(edid, val);
        }
        Some(table)
    }

    /// Sets or replaces an override (case-insensitive key).
    pub fn set_override(&mut self, name: impl Into<String>, value: GmstValue) {
        let key = name.into().to_ascii_lowercase();
        self.overrides.insert(key, value);
    }

    /// Removes an override so lookups fall back to tagged engine defaults (if enabled) or `Missing`.
    pub fn clear_override(&mut self, name: &str) -> Option<GmstValue> {
        self.overrides.remove(&name.to_ascii_lowercase())
    }

    /// Returns `true` if `name` has an explicit ESM or runtime override.
    pub fn is_overridden(&self, name: &str) -> bool {
        self.overrides.contains_key(&name.to_ascii_lowercase())
    }

    /// Returns strictly the loaded plugin/runtime winning value (`None` if missing from plugins).
    pub fn get_loaded(&self, name: &str) -> Option<&GmstValue> {
        self.overrides.get(&name.to_ascii_lowercase())
    }

    /// Returns strictly a loaded float/numeric override (`None` if missing from plugins).
    pub fn get_loaded_float(&self, name: &str) -> Option<f32> {
        self.get_loaded(name)?.as_f32()
    }

    /// Returns strictly a loaded integer override (`None` if missing from plugins).
    pub fn get_loaded_int(&self, name: &str) -> Option<i32> {
        self.get_loaded(name)?.as_i32()
    }

    /// Returns strictly a loaded string override (`None` if missing from plugins).
    pub fn get_loaded_str(&self, name: &str) -> Option<&str> {
        self.get_loaded(name)?.as_str()
    }

    /// Explicit provenance-preserving lookup distinguishing loaded winning overrides,
    /// tagged engine defaults (`[documented]`/`[design]`), and missing GMSTs.
    pub fn lookup(&self, name: &str) -> GmstLookup {
        let key = name.to_ascii_lowercase();
        if let Some(v) = self.overrides.get(&key) {
            return GmstLookup::Loaded(v.clone());
        }
        if self.use_engine_defaults {
            if let Some(def) = engine_gmst_default(&key) {
                return GmstLookup::EngineDefault {
                    value: def.value.to_owned_value(),
                    origin: def.origin,
                    rationale: def.rationale,
                };
            }
        }
        GmstLookup::Missing
    }

    /// Number of active ESM/runtime overrides layered over tagged engine defaults.
    pub fn override_count(&self) -> usize {
        self.overrides.len()
    }

    /// Number of individually justified built-in TES4 engine defaults in this registry.
    pub const fn default_count() -> usize {
        ENGINE_GMST_DEFAULTS.len()
    }

    /// Resolves `name`: loaded override first, then tagged engine default (when enabled),
    /// else `None` for missing GMSTs.
    pub fn get(&self, name: &str) -> Option<GmstValue> {
        self.lookup(name).into_value()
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
