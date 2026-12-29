//! Complete Oblivion (TES4) magic, alchemy, enchanting, and soul-gem rules.
//!
//! Strictly scoped to Oblivion (`Game::is_oblivion()` / `HeaderFormat::Tes4`).
//! Fallout: New Vegas keeps its existing magic, chem, crafting, and weapon-poison
//! paths untouched (`PlayerState::oblivion_magic` remains `None` for FNV).
//!
//! Subsystems covered:
//! 1. All 6 magic schools, UESP skill-scaled Magicka cost multiplier
//!    `(1.4 - 0.012 * skill).max(0.2)`, mastery tier gating, armor
//!    spell-effectiveness (`85%..=95%` armored, `100%` unarmored), and skill XP.
//! 2. Delivery modes (`OnSelf`, `OnTouch`, `OnTarget`) returning projectile /
//!    reach / AoE specs for W2.5 VFX & combat hit hooks.
//! 3. Active magic effect tracker with duration timers, refresh/stacking,
//!    `Dispel`, `SpellReflect %`, `SpellAbsorb %` (restores Magicka), and
//!    `ResistMagic` / elemental resistances clamped to `0..=100%`.
//! 4. Conjuration active summon slot (replaces prior summon on re-cast) and
//!    bound weapon/armor equip slots (auto-expire, unbreakable while active).
//! 5. Alchemy potion & poison crafting with the 4-apparatus system
//!    (Mortar & Pestle required, Calcinator, Retort, Alembic), 2–4 ingredient
//!    effect matching (1 at Master 100), perk visibility (1/2/3/4), and
//!    Potion vs Poison classification feeding W2.1 `weapon_poison`.
//! 6. Soul Trap capture (Petty 150 .. Grand 1600, Black Soul Gems for NPCs,
//!    reusable Azura's Star), weapon recharging, Varla Stone, and Welkynd Stone.
//! 7. Spellmaking & Enchanting altars (Soul Gem or Sigil Stone), plus
//!    single-use Scrolls and charge-consuming Staves.
//!
//! TES4 record decoders (`MGEF`, `SPEL`, `ENCH`, `ALCH`, `INGR`, `APPA`,
//! `SLGM`, `SGST`, `EFIT`) match the byte layouts empirically verified against
//! `Oblivion.esm` (where `EFID`/`EFIT` reference 4-byte `MGEF` editor IDs,
//! `MGEF.DATA` is 36 or 64 bytes, `EFIT` is 24 bytes, `APPA.DATA` is 13 bytes
//! with quality `10..=100`, and `SGST.DATA` is 9 bytes).

use serde::{Deserialize, Serialize};

use crate::rpg::{OblivionAttribute, OblivionSkill};

// ---- Canonical Oblivion Magic Constants --------------------------------------

/// Minimum spell-cost multiplier at skill level 100 (`0.2×`).
pub const MIN_SPELL_COST_MULT: f32 = 0.2;
/// Spell-cost multiplier intercept at skill level 0 (`1.4×`).
pub const SPELL_COST_MULT_BASE: f32 = 1.4;
/// Spell-cost multiplier slope per skill level (`-0.012`).
pub const SPELL_COST_MULT_PER_SKILL: f32 = 0.012;

/// Minimum spell effectiveness while wearing armor (80% at low armor skill, `GAP-11`).
/// [documented: UESP Oblivion:Magic Overview]
pub const ARMOR_SPELL_EFFECTIVENESS_MIN: f32 = 0.80;
/// Maximum spell effectiveness while wearing armor (hard-capped at 95% at armor skill 50–100).
/// [documented: UESP Oblivion:Magic Overview]
pub const ARMOR_SPELL_EFFECTIVENESS_MAX: f32 = 0.95;

/// Maximum Magicka cost per strike for a custom enchanted weapon at an Altar of Enchanting (`GAP-17`).
/// [documented: UESP Oblivion:Enchanting]
pub const MAX_WEAPON_ENCHANT_STRIKE_COST: f32 = 85.0;

/// Flat Fatigue cost paid on every Oblivion spell cast (`fFatigueCastBase = 1.0`).
/// [documented: UESP Oblivion:Magic Overview]
pub const SPELL_CAST_FATIGUE_COST: f32 = 1.0;

/// Default OnTarget spell projectile speed (game units/sec) when `MGEF` speed is 0.
pub const DEFAULT_PROJECTILE_SPEED: f32 = 1000.0;
/// Default OnTouch reach (game units).
pub const DEFAULT_TOUCH_REACH: f32 = 128.0;
/// Approximate Oblivion game units per foot (for converting `EFIT.area`).
pub const UNITS_PER_FOOT: f32 = 21.333_334;

/// Default base skill-use XP awarded per successful spell cast.
pub const XP_SPELL_CAST_ALTERATION: f32 = 4.0;
pub const XP_SPELL_CAST_CONJURATION: f32 = 6.0;
pub const XP_SPELL_CAST_DESTRUCTION: f32 = 1.2;
pub const XP_SPELL_CAST_ILLUSION: f32 = 3.0;
pub const XP_SPELL_CAST_MYSTICISM: f32 = 4.0;
pub const XP_SPELL_CAST_RESTORATION: f32 = 0.6;
/// Default base skill-use XP awarded per brewed potion or poison.
pub const XP_ALCHEMY_BREW: f32 = 5.0;

/// Soul capacities for Oblivion soul levels (`0, 150, 300, 800, 1200, 1600`).
pub const SOUL_CAPACITY_PETTY: u32 = 150;
pub const SOUL_CAPACITY_LESSER: u32 = 300;
pub const SOUL_CAPACITY_COMMON: u32 = 800;
pub const SOUL_CAPACITY_GREATER: u32 = 1200;
pub const SOUL_CAPACITY_GRAND: u32 = 1600;

/// TES4 actor-value codes for Oblivion magic resistances (`MGEF.DATA.resist_value`).
pub const AV_RESIST_FIRE: i32 = 61;
pub const AV_RESIST_FROST: i32 = 62;
pub const AV_RESIST_DISEASE: i32 = 63;
pub const AV_RESIST_MAGIC: i32 = 64;
pub const AV_RESIST_PARALYSIS: i32 = 66;
pub const AV_RESIST_POISON: i32 = 67;
pub const AV_RESIST_SHOCK: i32 = 68;

/// TES4 `MGEF.DATA.flags` bit masks [observed: `Oblivion.esm`].
pub const MGEF_FLAG_HOSTILE: u32 = 1 << 0;
pub const MGEF_FLAG_RECOVER: u32 = 1 << 1;
pub const MGEF_FLAG_DETRIMENTAL: u32 = 1 << 2;
pub const MGEF_FLAG_MAGNITUDE_IS_PERCENT: u32 = 1 << 3;
pub const MGEF_FLAG_SELF: u32 = 1 << 4;
pub const MGEF_FLAG_TOUCH: u32 = 1 << 5;
pub const MGEF_FLAG_TARGET: u32 = 1 << 6;
pub const MGEF_FLAG_NO_DURATION: u32 = 1 << 7;
pub const MGEF_FLAG_NO_MAGNITUDE: u32 = 1 << 8;
pub const MGEF_FLAG_NO_AREA: u32 = 1 << 9;
pub const MGEF_FLAG_FX_PERSIST: u32 = 1 << 10;
pub const MGEF_FLAG_SPELLMAKING: u32 = 1 << 11;
pub const MGEF_FLAG_ENCHANTING: u32 = 1 << 12;
pub const MGEF_FLAG_NO_INGREDIENT: u32 = 1 << 13;

/// TES4 `SPEL.SPIT.flags` bit masks.
pub const SPEL_FLAG_NO_AUTO_CALC: u8 = 1 << 0;
pub const SPEL_FLAG_PC_START: u8 = 1 << 2;
pub const SPEL_FLAG_IGNORE_LOS: u8 = 1 << 4;
pub const SPEL_FLAG_DISABLE_ABSORB_REFLECT: u8 = 1 << 6;

/// Gold cost multiplier per base Magicka cost point at a Spellmaking Altar.
pub const SPELLMAKING_GOLD_MULT: f32 = 3.0;
/// Gold cost multiplier per base Magicka cost point at an Enchanting Altar.
pub const ENCHANTING_GOLD_MULT: f32 = 10.0;

/// Maximum simultaneously active potions in Oblivion (`[documented: UESP Oblivion Potions]`).
pub const MAX_ACTIVE_POTIONS: usize = 4;

/// Verified potion drinking SFX VFS path (`[observed: Oblivion - Sounds.bsa]`).
pub const POTION_DRINK_SOUND_VFS: &str = "sound\\fx\\itm\\itm_potion_down.wav";

/// Verified poison application/cast SFX VFS path (`[observed: Oblivion - Sounds.bsa]`).
pub const POISON_APPLY_SOUND_VFS: &str = "sound\\fx\\spl\\spl_poison_cast.wav";

// ---- Core Enums --------------------------------------------------------------

/// The 6 Oblivion schools of magic (`MGEF.DATA.school` codes `0..=5`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum MagicSchool {
    Alteration = 0,
    Conjuration = 1,
    Destruction = 2,
    Illusion = 3,
    Mysticism = 4,
    Restoration = 5,
}

impl MagicSchool {
    pub const ALL: [MagicSchool; 6] = [
        Self::Alteration,
        Self::Conjuration,
        Self::Destruction,
        Self::Illusion,
        Self::Mysticism,
        Self::Restoration,
    ];

    pub const fn from_i32(raw: i32) -> Option<Self> {
        match raw {
            0 => Some(Self::Alteration),
            1 => Some(Self::Conjuration),
            2 => Some(Self::Destruction),
            3 => Some(Self::Illusion),
            4 => Some(Self::Mysticism),
            5 => Some(Self::Restoration),
            _ => None,
        }
    }

    pub const fn as_skill(self) -> OblivionSkill {
        match self {
            Self::Alteration => OblivionSkill::Alteration,
            Self::Conjuration => OblivionSkill::Conjuration,
            Self::Destruction => OblivionSkill::Destruction,
            Self::Illusion => OblivionSkill::Illusion,
            Self::Mysticism => OblivionSkill::Mysticism,
            Self::Restoration => OblivionSkill::Restoration,
        }
    }

    pub const fn governing_attribute(self) -> OblivionAttribute {
        self.as_skill().governing_attribute()
    }

    pub const fn cast_xp(self) -> f32 {
        match self {
            Self::Alteration => XP_SPELL_CAST_ALTERATION,
            Self::Conjuration => XP_SPELL_CAST_CONJURATION,
            Self::Destruction => XP_SPELL_CAST_DESTRUCTION,
            Self::Illusion => XP_SPELL_CAST_ILLUSION,
            Self::Mysticism => XP_SPELL_CAST_MYSTICISM,
            Self::Restoration => XP_SPELL_CAST_RESTORATION,
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Alteration => "Alteration",
            Self::Conjuration => "Conjuration",
            Self::Destruction => "Destruction",
            Self::Illusion => "Illusion",
            Self::Mysticism => "Mysticism",
            Self::Restoration => "Restoration",
        }
    }
}

/// Spell effect delivery mode (`EFIT.type` codes `0..=2`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum CastDelivery {
    OnSelf = 0,
    OnTouch = 1,
    OnTarget = 2,
}

impl CastDelivery {
    pub const fn from_u32(raw: u32) -> Option<Self> {
        match raw {
            0 => Some(Self::OnSelf),
            1 => Some(Self::OnTouch),
            2 => Some(Self::OnTarget),
            _ => None,
        }
    }

    pub const fn range_cost_mult(self) -> f32 {
        match self {
            Self::OnSelf | Self::OnTouch => 1.0,
            Self::OnTarget => 1.5,
        }
    }
}

/// TES4 `SPEL.SPIT.type` codes (`0..=5`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum SpellType {
    Spell = 0,
    Disease = 1,
    Power = 2,
    LesserPower = 3,
    Ability = 4,
    Poison = 5,
}

impl SpellType {
    pub const fn from_u32(raw: u32) -> Self {
        match raw {
            0 => Self::Spell,
            1 => Self::Disease,
            2 => Self::Power,
            3 => Self::LesserPower,
            4 => Self::Ability,
            5 => Self::Poison,
            _ => Self::Spell,
        }
    }

    /// Returns whether this `SPIT.type` can be actively cast by the player (`Spell`,
    /// `Power`, or `LesserPower`). Passive/non-castable types (`Disease`, `Ability`,
    /// `Poison`) must never be selected or cast via the live cast hotkey (`B122`).
    pub const fn is_player_castable(self) -> bool {
        matches!(self, Self::Spell | Self::Power | Self::LesserPower)
    }
}

#[cfg(test)]
mod b122_spell_type_tests {
    use super::SpellType;

    #[test]
    fn only_active_spell_and_power_types_are_player_castable() {
        assert!(SpellType::Spell.is_player_castable());
        assert!(SpellType::Power.is_player_castable());
        assert!(SpellType::LesserPower.is_player_castable());
        assert!(!SpellType::Disease.is_player_castable());
        assert!(!SpellType::Ability.is_player_castable());
        assert!(!SpellType::Poison.is_player_castable());
    }
}

/// TES4 `ENCH.ENIT.type` codes (`0..=3`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum EnchantmentType {
    Scroll = 0,
    Staff = 1,
    Weapon = 2,
    Apparel = 3,
}

impl EnchantmentType {
    pub const fn from_u32(raw: u32) -> Self {
        match raw {
            0 => Self::Scroll,
            1 => Self::Staff,
            2 => Self::Weapon,
            3 => Self::Apparel,
            _ => Self::Weapon,
        }
    }
}

/// Oblivion alchemical apparatus type (`APPA.DATA.type` codes `0..=3`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum ApparatusType {
    MortarAndPestle = 0,
    Alembic = 1,
    Calcinator = 2,
    Retort = 3,
}

impl ApparatusType {
    pub const fn from_u8(raw: u8) -> Option<Self> {
        match raw {
            0 => Some(Self::MortarAndPestle),
            1 => Some(Self::Alembic),
            2 => Some(Self::Calcinator),
            3 => Some(Self::Retort),
            _ => None,
        }
    }
}

/// Oblivion soul tiers (`SLGM.SOUL` / `SLGM.SLCP` codes `0..=5`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum SoulLevel {
    None = 0,
    Petty = 1,
    Lesser = 2,
    Common = 3,
    Greater = 4,
    Grand = 5,
}

impl SoulLevel {
    pub const fn from_u8(raw: u8) -> Self {
        match raw {
            1 => Self::Petty,
            2 => Self::Lesser,
            3 => Self::Common,
            4 => Self::Greater,
            5 => Self::Grand,
            _ => Self::None,
        }
    }

    /// Canonical Oblivion enchantment charge capacity for this soul tier.
    pub const fn charge_value(self) -> u32 {
        match self {
            Self::None => 0,
            Self::Petty => SOUL_CAPACITY_PETTY,
            Self::Lesser => SOUL_CAPACITY_LESSER,
            Self::Common => SOUL_CAPACITY_COMMON,
            Self::Greater => SOUL_CAPACITY_GREATER,
            Self::Grand => SOUL_CAPACITY_GRAND,
        }
    }

    /// Canonical creature soul tier by level (NPCs always yield `Grand` and
    /// require a Black Soul Gem).
    pub const fn from_creature_level(level: u32) -> Self {
        match level {
            0..=3 => Self::Petty,
            4..=7 => Self::Lesser,
            8..=14 => Self::Common,
            15..=21 => Self::Greater,
            _ => Self::Grand,
        }
    }
}

/// Resistance categories checked when applying hostile magic effects.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ResistKind {
    Magic,
    Fire,
    Frost,
    Shock,
    Poison,
    Disease,
    Paralysis,
}

impl ResistKind {
    pub const fn from_tes4_av(av: i32) -> Option<Self> {
        match av {
            AV_RESIST_FIRE => Some(Self::Fire),
            AV_RESIST_FROST => Some(Self::Frost),
            AV_RESIST_DISEASE => Some(Self::Disease),
            AV_RESIST_MAGIC => Some(Self::Magic),
            AV_RESIST_PARALYSIS => Some(Self::Paralysis),
            AV_RESIST_POISON => Some(Self::Poison),
            AV_RESIST_SHOCK => Some(Self::Shock),
            _ => None,
        }
    }
}

/// Equipment slots that Conjuration Bound Gear spells can occupy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum BoundSlot {
    Weapon,
    Helmet,
    Cuirass,
    Gauntlets,
    Greaves,
    Boots,
    Shield,
}


mod alchemy;
mod casting;
mod timed_attributes;
pub use timed_attributes::{apply_attribute_delta, TimedAttribute};
mod defs;
mod effects;
mod enchant;
pub mod impact;
pub use impact::{resolve_hostile_magic_hit, HostileHitResolution};

pub use alchemy::*;
pub use casting::*;
pub use defs::*;
pub use effects::*;
pub use enchant::*;

#[cfg(test)]
mod tests;
