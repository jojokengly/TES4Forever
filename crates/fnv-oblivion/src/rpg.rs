//! Core Oblivion (TES4) RPG rules, record decoders, and character progression.
//!
//! Everything here is strictly scoped to Oblivion (`HeaderFormat::Tes4` /
//! `GameKind::Oblivion`). Fallout: New Vegas keeps its existing S.P.E.C.I.A.L.,
//! 14-skill, and XP/point-buy level-up modules untouched (`PlayerState::oblivion`
//! stays `None` for FNV).
//!
//! Record layouts follow `schemas/oblivion/gameplay.json` (`BSGN`, `CLAS`, `SKIL`)
//! and match the empirical `Oblivion.esm` sweep from W1.2 (20-byte TES4 headers,
//! 13 `BSGN`, 111 `CLAS` in `Oblivion.esm` + 1 in `DLCMehrunesRazor.esp`, 21 `SKIL`).

use fnv_esm::decode::{decode_sub, DecodeCtx, SubStatus};
use fnv_esm::raw::Record;
use fnv_esm::{LoadOrder, Schema};
use fnv_sim::FormId;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

// ---- Canonical Oblivion GMST defaults ----------------------------------------

/// Health gained per level as a fraction of current base Endurance
/// [documented: Oblivion `fStatsHealthLevelMult` default].
pub const F_STATS_HEALTH_LEVEL_MULT: f32 = 0.1;

/// Starting Health multiplier on base Endurance
/// [documented: Oblivion starting Health = `Endurance * 2`].
pub const STARTING_HEALTH_ENDURANCE_MULT: f32 = 2.0;

/// Base Magicka multiplier on Intelligence
/// [documented: Oblivion max Magicka = `Intelligence * 2 + bonus`].
pub const BASE_MAGICKA_INT_MULT: f32 = 2.0;

/// Base percent of Max Magicka regenerated per second
/// [observed: `Oblivion.esm` GMST `fMagickaReturnBase = 0.75`].
pub const F_MAGICKA_RETURN_BASE: f32 = 0.75;

/// Additional percent of Max Magicka regenerated per second per Willpower point
/// [observed: `Oblivion.esm` GMST `fMagickaReturnMult = 0.02`].
pub const F_MAGICKA_RETURN_MULT: f32 = 0.02;

/// Base Fatigue regenerated per second while standing or walking
/// [observed: `Oblivion.esm` GMST `fFatigueReturnBase = 10.0`].
pub const F_FATIGUE_RETURN_BASE: f32 = 10.0;

/// Additional Fatigue regenerated per second per Endurance point
/// [observed: `Oblivion.esm` GMST `fFatigueReturnMult = 0.0`].
pub const F_FATIGUE_RETURN_MULT: f32 = 0.0;

/// Base Fatigue drained per second while running
/// [observed: `Oblivion.esm` GMST `fFatigueRunBase = 8.0`].
pub const F_FATIGUE_RUN_BASE: f32 = 8.0;

/// Additional Fatigue drained per second while running per Endurance point
/// [observed: `Oblivion.esm` GMST `fFatigueRunMult = 0.0`].
pub const F_FATIGUE_RUN_MULT: f32 = 0.0;

/// Skill-use XP curve exponent
/// [observed: `Oblivion.esm` GMST `fSkillUseExp = 1.5`].
pub const F_SKILL_USE_EXP: f32 = 1.5;

/// Skill-use XP curve scale factor
/// [observed: `Oblivion.esm` GMST `fSkillUseFactor = 0.35`].
pub const F_SKILL_USE_FACTOR: f32 = 0.35;

/// XP requirement multiplier for a Major skill (faster than Minor skills)
/// [documented: Oblivion `fSkillUseMajorMult` default].
pub const MAJOR_SKILL_XP_MULT: f32 = 0.6;

/// XP requirement multiplier for a Minor skill
/// [documented: Oblivion `fSkillUseMinorMult` default].
pub const MINOR_SKILL_XP_MULT: f32 = 1.0;

/// XP requirement multiplier for a skill matching the character's specialization
/// [documented: Oblivion `fSkillUseSpecMult` default].
pub const SPEC_SKILL_XP_MULT: f32 = 0.75;

/// Major skill increases required before the player can sleep to level up.
pub const MAJOR_SKILL_UPS_PER_LEVEL: u32 = 10;

/// Maximum base (unfortified) attribute value in Oblivion.
pub const BASE_ATTRIBUTE_MAX: u8 = 100;

/// Maximum base (unfortified) skill value in Oblivion.
pub const BASE_SKILL_MAX: u8 = 100;

/// Base starting value for all 21 skills before Major and Specialization bonuses.
pub const BASE_SKILL_START: u8 = 5;

/// Starting bonus added to each of the 7 Major skills (`5 + 20 = 25`, Apprentice).
pub const MAJOR_SKILL_START_BONUS: u8 = 20;

/// Starting bonus added to each of the 7 skills matching the class specialization.
pub const SPEC_SKILL_START_BONUS: u8 = 5;

/// Starting bonus added to each of the 2 favored class attributes.
pub const FAVORED_ATTRIBUTE_START_BONUS: u8 = 5;

/// `CLAS.DATA` Playable flag bit (bit 0).
pub const CLASS_FLAG_PLAYABLE: u32 = 1 << 0;

/// `CLAS.DATA` Guard flag bit (bit 1).
pub const CLASS_FLAG_GUARD: u32 = 1 << 1;

// ---- Core Enums --------------------------------------------------------------

/// The 8 Oblivion primary attributes, with TES4 actor-value indices (`0..=7`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum OblivionAttribute {
    Strength = 0,
    Intelligence = 1,
    Willpower = 2,
    Agility = 3,
    Speed = 4,
    Endurance = 5,
    Personality = 6,
    Luck = 7,
}

impl OblivionAttribute {
    pub const ALL: [OblivionAttribute; 8] = [
        Self::Strength,
        Self::Intelligence,
        Self::Willpower,
        Self::Agility,
        Self::Speed,
        Self::Endurance,
        Self::Personality,
        Self::Luck,
    ];

    /// TES4 actor-value code (`0..=7`).
    pub const fn as_av(self) -> u16 {
        self as u16
    }

    /// Dense array index (`0..8`).
    pub const fn index(self) -> usize {
        self as usize
    }

    pub const fn from_av(av: i32) -> Option<Self> {
        match av {
            0 => Some(Self::Strength),
            1 => Some(Self::Intelligence),
            2 => Some(Self::Willpower),
            3 => Some(Self::Agility),
            4 => Some(Self::Speed),
            5 => Some(Self::Endurance),
            6 => Some(Self::Personality),
            7 => Some(Self::Luck),
            _ => None,
        }
    }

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
        }
    }
}

/// The 3 Oblivion class/skill specializations (`0..=2`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum OblivionSpecialization {
    Combat = 0,
    Magic = 1,
    Stealth = 2,
}

impl OblivionSpecialization {
    pub const ALL: [OblivionSpecialization; 3] = [Self::Combat, Self::Magic, Self::Stealth];

    pub const fn as_u32(self) -> u32 {
        self as u32
    }

    pub const fn from_u32(v: u32) -> Option<Self> {
        match v {
            0 => Some(Self::Combat),
            1 => Some(Self::Magic),
            2 => Some(Self::Stealth),
            _ => None,
        }
    }

    fn from_schema_value(v: &Value) -> Option<Self> {
        if let Some(n) = v.as_u64() {
            return Self::from_u32(n as u32);
        }
        match v.as_str()? {
            "Combat" => Some(Self::Combat),
            "Magic" => Some(Self::Magic),
            "Stealth" => Some(Self::Stealth),
            _ => None,
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Combat => "Combat",
            Self::Magic => "Magic",
            Self::Stealth => "Stealth",
        }
    }
}

/// The 21 Oblivion skills, with TES4 actor-value / `SKIL.INDX` codes (`12..=32`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum OblivionSkill {
    // Combat (12..=18)
    Armorer = 12,
    Athletics = 13,
    Blade = 14,
    Block = 15,
    Blunt = 16,
    HandToHand = 17,
    HeavyArmor = 18,
    // Magic (19..=25)
    Alchemy = 19,
    Alteration = 20,
    Conjuration = 21,
    Destruction = 22,
    Illusion = 23,
    Mysticism = 24,
    Restoration = 25,
    // Stealth (26..=32)
    Acrobatics = 26,
    LightArmor = 27,
    Marksman = 28,
    Mercantile = 29,
    Security = 30,
    Sneak = 31,
    Speechcraft = 32,
}

impl OblivionSkill {
    pub const FIRST_AV: u16 = 12;

    pub const ALL: [OblivionSkill; 21] = [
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
    ];

    /// TES4 actor-value / `SKIL.INDX` code (`12..=32`).
    pub const fn as_av(self) -> u16 {
        self as u16
    }

    /// Dense array index (`0..21`).
    pub const fn index(self) -> usize {
        (self as usize) - (Self::FIRST_AV as usize)
    }

    pub const fn from_av(av: i32) -> Option<Self> {
        match av {
            12 => Some(Self::Armorer),
            13 => Some(Self::Athletics),
            14 => Some(Self::Blade),
            15 => Some(Self::Block),
            16 => Some(Self::Blunt),
            17 => Some(Self::HandToHand),
            18 => Some(Self::HeavyArmor),
            19 => Some(Self::Alchemy),
            20 => Some(Self::Alteration),
            21 => Some(Self::Conjuration),
            22 => Some(Self::Destruction),
            23 => Some(Self::Illusion),
            24 => Some(Self::Mysticism),
            25 => Some(Self::Restoration),
            26 => Some(Self::Acrobatics),
            27 => Some(Self::LightArmor),
            28 => Some(Self::Marksman),
            29 => Some(Self::Mercantile),
            30 => Some(Self::Security),
            31 => Some(Self::Sneak),
            32 => Some(Self::Speechcraft),
            _ => None,
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Armorer => "Armorer",
            Self::Athletics => "Athletics",
            Self::Blade => "Blade",
            Self::Block => "Block",
            Self::Blunt => "Blunt",
            Self::HandToHand => "Hand to Hand",
            Self::HeavyArmor => "Heavy Armor",
            Self::Alchemy => "Alchemy",
            Self::Alteration => "Alteration",
            Self::Conjuration => "Conjuration",
            Self::Destruction => "Destruction",
            Self::Illusion => "Illusion",
            Self::Mysticism => "Mysticism",
            Self::Restoration => "Restoration",
            Self::Acrobatics => "Acrobatics",
            Self::LightArmor => "Light Armor",
            Self::Marksman => "Marksman",
            Self::Mercantile => "Mercantile",
            Self::Security => "Security",
            Self::Sneak => "Sneak",
            Self::Speechcraft => "Speechcraft",
        }
    }

    /// Canonical specialization for this skill [observed: `Oblivion.esm` `SKIL.DATA`].
    pub const fn specialization(self) -> OblivionSpecialization {
        match self {
            Self::Armorer
            | Self::Athletics
            | Self::Blade
            | Self::Block
            | Self::Blunt
            | Self::HandToHand
            | Self::HeavyArmor => OblivionSpecialization::Combat,
            Self::Alchemy
            | Self::Alteration
            | Self::Conjuration
            | Self::Destruction
            | Self::Illusion
            | Self::Mysticism
            | Self::Restoration => OblivionSpecialization::Magic,
            Self::Acrobatics
            | Self::LightArmor
            | Self::Marksman
            | Self::Mercantile
            | Self::Security
            | Self::Sneak
            | Self::Speechcraft => OblivionSpecialization::Stealth,
        }
    }

    /// Canonical governing attribute for this skill [observed: `Oblivion.esm` `SKIL.DATA`].
    pub const fn governing_attribute(self) -> OblivionAttribute {
        match self {
            Self::Blade | Self::Blunt | Self::HandToHand => OblivionAttribute::Strength,
            Self::Alchemy | Self::Conjuration | Self::Mysticism => OblivionAttribute::Intelligence,
            Self::Alteration | Self::Destruction | Self::Restoration => OblivionAttribute::Willpower,
            Self::Marksman | Self::Security | Self::Sneak => OblivionAttribute::Agility,
            Self::Acrobatics | Self::Athletics | Self::LightArmor => OblivionAttribute::Speed,
            Self::Armorer | Self::Block | Self::HeavyArmor => OblivionAttribute::Endurance,
            Self::Illusion | Self::Mercantile | Self::Speechcraft => OblivionAttribute::Personality,
        }
    }
}

/// The 5 Oblivion skill mastery tiers (perk thresholds).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum MasteryTier {
    Novice,
    Apprentice,
    Journeyman,
    Expert,
    Master,
}

impl MasteryTier {
    pub const fn from_skill_level(level: u8) -> Self {
        match level {
            0..=24 => Self::Novice,
            25..=49 => Self::Apprentice,
            50..=74 => Self::Journeyman,
            75..=99 => Self::Expert,
            100.. => Self::Master,
        }
    }

    pub const fn min_level(self) -> u8 {
        match self {
            Self::Novice => 0,
            Self::Apprentice => 25,
            Self::Journeyman => 50,
            Self::Expert => 75,
            Self::Master => 100,
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Novice => "Novice",
            Self::Apprentice => "Apprentice",
            Self::Journeyman => "Journeyman",
            Self::Expert => "Expert",
            Self::Master => "Master",
        }
    }
}

// ---- Record Decoders (`BSGN`, `CLAS`, `SKIL`) --------------------------------

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DecodeError {
    #[error("wrong record signature: expected {expected}, got {got}")]
    WrongSignature { expected: &'static str, got: String },
    #[error("failed to read subrecords: {0}")]
    Subrecords(String),
    #[error("missing required subrecord {0}")]
    MissingSubrecord(&'static str),
    #[error("schema decode failed for {subrecord}: {message}")]
    Schema { subrecord: &'static str, message: String },
    #[error("invalid field `{field}` in {record}")]
    InvalidField { record: &'static str, field: &'static str },
}

fn parse_formid_value(v: &Value) -> Option<u32> {
    let s = v.as_str()?;
    let hex = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")).unwrap_or(s);
    u32::from_str_radix(hex, 16).ok()
}

fn flag_value(v: &Value) -> Option<u32> {
    v.get("value").and_then(Value::as_u64).map(|x| x as u32).or_else(|| v.as_u64().map(|x| x as u32))
}

fn decode_ok(rec_sig: &[u8; 4], sub: &fnv_esm::raw::Subrecord, schema: &Schema, label: &'static str) -> Result<Value, DecodeError> {
    let mut ctx = DecodeCtx { schema, on_formid: None };
    let d = decode_sub(rec_sig, sub, &mut ctx);
    if d.status != SubStatus::Ok {
        return Err(DecodeError::Schema {
            subrecord: label,
            message: d.error.unwrap_or_else(|| format!("status {}", d.status.as_str())),
        });
    }
    d.value.ok_or_else(|| DecodeError::Schema { subrecord: label, message: "empty decoded value".into() })
}

/// Decoded Oblivion Birthsign (`BSGN`) record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BirthsignDef {
    pub form_id: FormId,
    pub edid: String,
    pub name: String,
    pub description: String,
    pub icon: Option<String>,
    /// Globalized FormIDs of spells/abilities/powers granted by `SPLO`.
    pub spells: Vec<FormId>,
}

impl BirthsignDef {
    pub fn from_record(
        form_id: FormId,
        r: &Record,
        schema: &Schema,
        to_global: impl Fn(u32) -> Option<u32>,
    ) -> Result<Self, DecodeError> {
        if &r.header.sig != b"BSGN" {
            return Err(DecodeError::WrongSignature { expected: "BSGN", got: r.sig_str() });
        }
        let subs = r.subrecords().map_err(|e| DecodeError::Subrecords(e.to_string()))?;
        let mut edid = String::new();
        let mut name = String::new();
        let mut description = String::new();
        let mut icon = None;
        let mut spells = Vec::new();

        for s in &subs {
            match &s.sig {
                b"EDID" => {
                    if let Some(v) = decode_ok(b"BSGN", s, schema, "EDID")?.as_str() {
                        edid = v.to_string();
                    }
                }
                b"FULL" => {
                    if let Some(v) = decode_ok(b"BSGN", s, schema, "FULL")?.as_str() {
                        name = v.to_string();
                    }
                }
                b"DESC" => {
                    if let Some(v) = decode_ok(b"BSGN", s, schema, "DESC")?.as_str() {
                        description = v.to_string();
                    }
                }
                b"ICON" => {
                    if let Some(v) = decode_ok(b"BSGN", s, schema, "ICON")?.as_str() {
                        if !v.is_empty() {
                            icon = Some(v.to_string());
                        }
                    }
                }
                b"SPLO" => {
                    let v = decode_ok(b"BSGN", s, schema, "SPLO")?;
                    if let Some(local) = parse_formid_value(&v).filter(|&id| id != 0) {
                        if let Some(global) = to_global(local) {
                            spells.push(FormId(global));
                        }
                    }
                }
                _ => {}
            }
        }

        Ok(Self { form_id, edid, name, description, icon, spells })
    }
}

/// Decoded Oblivion Class (`CLAS`) record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClassDef {
    pub form_id: FormId,
    pub edid: String,
    pub name: String,
    pub description: String,
    pub icon: Option<String>,
    pub primary_attributes: [OblivionAttribute; 2],
    pub specialization: OblivionSpecialization,
    pub major_skills: [OblivionSkill; 7],
    pub flags: u32,
    pub services: u32,
    pub teaches: Option<u8>,
    pub maximum_training_level: u8,
}

impl ClassDef {
    pub fn is_playable(&self) -> bool {
        self.flags & CLASS_FLAG_PLAYABLE != 0
    }

    pub fn is_guard(&self) -> bool {
        self.flags & CLASS_FLAG_GUARD != 0
    }

    pub fn from_record(form_id: FormId, r: &Record, schema: &Schema) -> Result<Self, DecodeError> {
        if &r.header.sig != b"CLAS" {
            return Err(DecodeError::WrongSignature { expected: "CLAS", got: r.sig_str() });
        }
        let subs = r.subrecords().map_err(|e| DecodeError::Subrecords(e.to_string()))?;
        let mut edid = String::new();
        let mut name = String::new();
        let mut description = String::new();
        let mut icon = None;
        let mut data_val = None;

        for s in &subs {
            match &s.sig {
                b"EDID" => {
                    if let Some(v) = decode_ok(b"CLAS", s, schema, "EDID")?.as_str() {
                        edid = v.to_string();
                    }
                }
                b"FULL" => {
                    if let Some(v) = decode_ok(b"CLAS", s, schema, "FULL")?.as_str() {
                        name = v.to_string();
                    }
                }
                b"DESC" => {
                    if let Some(v) = decode_ok(b"CLAS", s, schema, "DESC")?.as_str() {
                        description = v.to_string();
                    }
                }
                b"ICON" => {
                    if let Some(v) = decode_ok(b"CLAS", s, schema, "ICON")?.as_str() {
                        if !v.is_empty() {
                            icon = Some(v.to_string());
                        }
                    }
                }
                b"DATA" => {
                    data_val = Some(decode_ok(b"CLAS", s, schema, "DATA")?);
                }
                _ => {}
            }
        }

        let data = data_val.ok_or(DecodeError::MissingSubrecord("DATA"))?;
        let attrs_arr = data
            .get("primary_attributes")
            .and_then(Value::as_array)
            .filter(|a| a.len() == 2)
            .ok_or(DecodeError::InvalidField { record: "CLAS", field: "primary_attributes" })?;
        let primary_attributes = [
            attrs_arr[0]
                .as_i64()
                .and_then(|v| OblivionAttribute::from_av(v as i32))
                .ok_or(DecodeError::InvalidField { record: "CLAS", field: "primary_attributes[0]" })?,
            attrs_arr[1]
                .as_i64()
                .and_then(|v| OblivionAttribute::from_av(v as i32))
                .ok_or(DecodeError::InvalidField { record: "CLAS", field: "primary_attributes[1]" })?,
        ];

        let specialization = data
            .get("specialization")
            .and_then(OblivionSpecialization::from_schema_value)
            .ok_or(DecodeError::InvalidField { record: "CLAS", field: "specialization" })?;

        let skills_arr = data
            .get("major_skills")
            .and_then(Value::as_array)
            .filter(|a| a.len() == 7)
            .ok_or(DecodeError::InvalidField { record: "CLAS", field: "major_skills" })?;
        let mut major_skills = [OblivionSkill::Blade; 7];
        for (i, slot) in major_skills.iter_mut().enumerate() {
            *slot = skills_arr[i]
                .as_i64()
                .and_then(|v| OblivionSkill::from_av(v as i32))
                .ok_or(DecodeError::InvalidField { record: "CLAS", field: "major_skills" })?;
        }

        let flags = data.get("flags").and_then(flag_value).unwrap_or(0);
        let services = data.get("services").and_then(flag_value).unwrap_or(0);
        let teaches = data.get("teaches").and_then(Value::as_u64).map(|v| v as u8);
        let maximum_training_level = data.get("maximum_training_level").and_then(Value::as_u64).unwrap_or(0) as u8;

        Ok(Self {
            form_id,
            edid,
            name,
            description,
            icon,
            primary_attributes,
            specialization,
            major_skills,
            flags,
            services,
            teaches,
            maximum_training_level,
        })
    }
}

/// Decoded Oblivion Skill (`SKIL`) record.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SkillDef {
    pub form_id: FormId,
    pub edid: String,
    pub skill: OblivionSkill,
    pub description: String,
    pub icon: Option<String>,
    pub action: i32,
    pub attribute: OblivionAttribute,
    pub specialization: OblivionSpecialization,
    pub use_values: [f32; 2],
    pub apprentice_text: String,
    pub journeyman_text: String,
    pub expert_text: String,
    pub master_text: String,
}

impl SkillDef {
    /// Returns the mastery-perk description text for `tier` (`Novice` returns the base skill description).
    pub fn perk_text(&self, tier: MasteryTier) -> &str {
        match tier {
            MasteryTier::Novice => &self.description,
            MasteryTier::Apprentice => &self.apprentice_text,
            MasteryTier::Journeyman => &self.journeyman_text,
            MasteryTier::Expert => &self.expert_text,
            MasteryTier::Master => &self.master_text,
        }
    }

    pub fn from_record(form_id: FormId, r: &Record, schema: &Schema) -> Result<Self, DecodeError> {
        if &r.header.sig != b"SKIL" {
            return Err(DecodeError::WrongSignature { expected: "SKIL", got: r.sig_str() });
        }
        let subs = r.subrecords().map_err(|e| DecodeError::Subrecords(e.to_string()))?;
        let mut edid = String::new();
        let mut indx = None;
        let mut description = String::new();
        let mut icon = None;
        let mut data_val = None;
        let mut apprentice_text = String::new();
        let mut journeyman_text = String::new();
        let mut expert_text = String::new();
        let mut master_text = String::new();

        for s in &subs {
            match &s.sig {
                b"EDID" => {
                    if let Some(v) = decode_ok(b"SKIL", s, schema, "EDID")?.as_str() {
                        edid = v.to_string();
                    }
                }
                b"INDX" => {
                    indx = decode_ok(b"SKIL", s, schema, "INDX")?.as_i64().map(|v| v as i32);
                }
                b"DESC" => {
                    if let Some(v) = decode_ok(b"SKIL", s, schema, "DESC")?.as_str() {
                        description = v.to_string();
                    }
                }
                b"ICON" => {
                    if let Some(v) = decode_ok(b"SKIL", s, schema, "ICON")?.as_str() {
                        if !v.is_empty() {
                            icon = Some(v.to_string());
                        }
                    }
                }
                b"DATA" => {
                    data_val = Some(decode_ok(b"SKIL", s, schema, "DATA")?);
                }
                b"ANAM" => {
                    if let Some(v) = decode_ok(b"SKIL", s, schema, "ANAM")?.as_str() {
                        apprentice_text = v.to_string();
                    }
                }
                b"JNAM" => {
                    if let Some(v) = decode_ok(b"SKIL", s, schema, "JNAM")?.as_str() {
                        journeyman_text = v.to_string();
                    }
                }
                b"ENAM" => {
                    if let Some(v) = decode_ok(b"SKIL", s, schema, "ENAM")?.as_str() {
                        expert_text = v.to_string();
                    }
                }
                b"MNAM" => {
                    if let Some(v) = decode_ok(b"SKIL", s, schema, "MNAM")?.as_str() {
                        master_text = v.to_string();
                    }
                }
                _ => {}
            }
        }

        let skill = indx
            .and_then(OblivionSkill::from_av)
            .ok_or(DecodeError::InvalidField { record: "SKIL", field: "INDX" })?;
        let data = data_val.ok_or(DecodeError::MissingSubrecord("DATA"))?;

        let action = data
            .get("action")
            .and_then(Value::as_i64)
            .map(|v| v as i32)
            .ok_or(DecodeError::InvalidField { record: "SKIL", field: "action" })?;
        let attribute = data
            .get("attribute")
            .and_then(Value::as_i64)
            .and_then(|v| OblivionAttribute::from_av(v as i32))
            .ok_or(DecodeError::InvalidField { record: "SKIL", field: "attribute" })?;
        let specialization = data
            .get("specialization")
            .and_then(OblivionSpecialization::from_schema_value)
            .ok_or(DecodeError::InvalidField { record: "SKIL", field: "specialization" })?;
        let use_value_0 = data
            .get("use_value_0")
            .and_then(Value::as_f64)
            .ok_or(DecodeError::InvalidField { record: "SKIL", field: "use_value_0" })? as f32;
        let use_value_1 = data
            .get("use_value_1")
            .and_then(Value::as_f64)
            .ok_or(DecodeError::InvalidField { record: "SKIL", field: "use_value_1" })? as f32;

        Ok(Self {
            form_id,
            edid,
            skill,
            description,
            icon,
            action,
            attribute,
            specialization,
            use_values: [use_value_0, use_value_1],
            apprentice_text,
            journeyman_text,
            expert_text,
            master_text,
        })
    }
}

/// Decoded Oblivion RPG record definitions loaded from a `LoadOrder`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct OblivionRpgData {
    pub birthsigns: BTreeMap<FormId, BirthsignDef>,
    pub classes: BTreeMap<FormId, ClassDef>,
    pub skills: BTreeMap<OblivionSkill, SkillDef>,
}

impl OblivionRpgData {
    /// Decodes winning `BSGN`, `CLAS`, and `SKIL` records from `lo` using `schemas/oblivion`.
    pub fn load_from_load_order(lo: &LoadOrder, schema: &Schema) -> Result<Self, DecodeError> {
        let mut out = Self::default();
        for (&gid, defs) in &lo.index {
            let Some(last) = defs.last() else { continue };
            let pi = last.plugin as usize;
            let rec = lo.records[pi][last.ordinal as usize];
            match &rec.header.sig {
                b"BSGN" => {
                    let def = BirthsignDef::from_record(FormId(gid), rec, schema, |local| lo.to_global(pi, local))?;
                    out.birthsigns.insert(FormId(gid), def);
                }
                b"CLAS" => {
                    let def = ClassDef::from_record(FormId(gid), rec, schema)?;
                    out.classes.insert(FormId(gid), def);
                }
                b"SKIL" => {
                    let def = SkillDef::from_record(FormId(gid), rec, schema)?;
                    out.skills.insert(def.skill, def);
                }
                _ => {}
            }
        }
        Ok(out)
    }
}

// ---- Canonical Oblivion Formulas ---------------------------------------------

/// Starting Health = `Endurance * 2`.
pub fn starting_health(endurance: u8) -> f32 {
    f32::from(endurance) * STARTING_HEALTH_ENDURANCE_MULT
}

/// Per-level Health gain = `Endurance * fStatsHealthLevelMult` (`0.1`).
pub fn health_gain_per_level(endurance: u8) -> f32 {
    f32::from(endurance) * F_STATS_HEALTH_LEVEL_MULT
}

/// Maximum Magicka = `Intelligence * 2 + bonus`.
pub fn max_magicka(intelligence: u8, bonus: f32) -> f32 {
    (f32::from(intelligence) * BASE_MAGICKA_INT_MULT + bonus).max(0.0)
}

/// Maximum Fatigue = `Strength + Endurance + Agility + Willpower`.
pub fn max_fatigue(strength: u8, endurance: u8, agility: u8, willpower: u8) -> f32 {
    f32::from(strength) + f32::from(endurance) + f32::from(agility) + f32::from(willpower)
}

/// Magicka regeneration per second:
/// `max_magicka * (0.01 * (fMagickaReturnBase + fMagickaReturnMult * Willpower))`.
pub fn magicka_regen_per_sec(max_magicka: f32, willpower: u8) -> f32 {
    if max_magicka <= 0.0 {
        return 0.0;
    }
    let pct = 0.01 * (F_MAGICKA_RETURN_BASE + F_MAGICKA_RETURN_MULT * f32::from(willpower));
    (max_magicka * pct).max(0.0)
}

/// Fatigue regeneration per second while standing/walking (`running = false`) or
/// running (`running = true`).
pub fn fatigue_regen_per_sec(endurance: u8, running: bool) -> f32 {
    let regen = F_FATIGUE_RETURN_BASE + F_FATIGUE_RETURN_MULT * f32::from(endurance);
    if running {
        regen - (F_FATIGUE_RUN_BASE + F_FATIGUE_RUN_MULT * f32::from(endurance))
    } else {
        regen
    }
}

/// Canonical Oblivion attribute level-up multiplier for the number of governing
/// skill increases accumulated during the current level.
pub const fn attribute_multiplier(skill_ups: u8) -> u8 {
    match skill_ups {
        0 => 1,
        1..=4 => 2,
        5..=7 => 3,
        8..=9 => 4,
        10.. => 5,
    }
}

/// Experience required to advance a skill from `current_level` to `current_level + 1`.
/// Follows `(level + 1)^fSkillUseExp * fSkillUseFactor * major_mult * spec_mult`.
pub fn required_skill_xp(current_level: u8, is_major: bool, is_specialized: bool) -> f32 {
    let major_mult = if is_major { MAJOR_SKILL_XP_MULT } else { MINOR_SKILL_XP_MULT };
    let spec_mult = if is_specialized { SPEC_SKILL_XP_MULT } else { 1.0 };
    (f32::from(current_level) + 1.0).powf(F_SKILL_USE_EXP) * F_SKILL_USE_FACTOR * major_mult * spec_mult
}

// ---- Player Character State & Sleep-to-Level-Up ------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum LevelUpError {
    #[error("cannot level up yet: only {major_skill_ups}/{MAJOR_SKILL_UPS_PER_LEVEL} major skill-ups")]
    NotReady { major_skill_ups: u32 },
    #[error("attribute {0:?} was chosen more than once")]
    DuplicateAttribute(OblivionAttribute),
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct LevelUpResult {
    pub new_level: u32,
    pub health_gain: f32,
    pub applied_bonuses: [(OblivionAttribute, u8); 3],
    pub remaining_major_skill_ups: u32,
}

/// Collision-free `u16` actor-value code base for Oblivion-only attributes/skills/vitals
/// (well above FNV's `0..=76` actor-value table so FNV/TTW codes never collide, `B48`).
pub const OBL_AV_OFFSET: u16 = 1000;

/// Unified Oblivion actor-value identifier used to bridge console/OBScript
/// `GetAV`/`SetAV`/`ModAV`/`ForceAV`/`DamageAV`/`RestoreAV` with `OblivionCharacterState` (`B48`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OblivionAv {
    Attribute(OblivionAttribute),
    Skill(OblivionSkill),
    Health,
    Magicka,
    Fatigue,
    CarryWeight,
}

impl OblivionAv {
    /// Parses a case/whitespace/underscore-insensitive Oblivion actor value name.
    pub fn from_name(name: &str) -> Option<Self> {
        let squashed: String = name
            .chars()
            .filter(|c| !c.is_whitespace() && *c != '_')
            .flat_map(char::to_lowercase)
            .collect();
        match squashed.as_str() {
            "strength" => Some(Self::Attribute(OblivionAttribute::Strength)),
            "intelligence" => Some(Self::Attribute(OblivionAttribute::Intelligence)),
            "willpower" => Some(Self::Attribute(OblivionAttribute::Willpower)),
            "agility" => Some(Self::Attribute(OblivionAttribute::Agility)),
            "speed" => Some(Self::Attribute(OblivionAttribute::Speed)),
            "endurance" => Some(Self::Attribute(OblivionAttribute::Endurance)),
            "personality" => Some(Self::Attribute(OblivionAttribute::Personality)),
            "luck" => Some(Self::Attribute(OblivionAttribute::Luck)),
            "health" => Some(Self::Health),
            "magicka" => Some(Self::Magicka),
            "fatigue" => Some(Self::Fatigue),
            "encumbrance" | "carryweight" => Some(Self::CarryWeight),
            "armorer" => Some(Self::Skill(OblivionSkill::Armorer)),
            "athletics" => Some(Self::Skill(OblivionSkill::Athletics)),
            "blade" => Some(Self::Skill(OblivionSkill::Blade)),
            "block" => Some(Self::Skill(OblivionSkill::Block)),
            "blunt" => Some(Self::Skill(OblivionSkill::Blunt)),
            "handtohand" => Some(Self::Skill(OblivionSkill::HandToHand)),
            "heavyarmor" => Some(Self::Skill(OblivionSkill::HeavyArmor)),
            "alchemy" => Some(Self::Skill(OblivionSkill::Alchemy)),
            "alteration" => Some(Self::Skill(OblivionSkill::Alteration)),
            "conjuration" => Some(Self::Skill(OblivionSkill::Conjuration)),
            "destruction" => Some(Self::Skill(OblivionSkill::Destruction)),
            "illusion" => Some(Self::Skill(OblivionSkill::Illusion)),
            "mysticism" => Some(Self::Skill(OblivionSkill::Mysticism)),
            "restoration" => Some(Self::Skill(OblivionSkill::Restoration)),
            "acrobatics" => Some(Self::Skill(OblivionSkill::Acrobatics)),
            "lightarmor" => Some(Self::Skill(OblivionSkill::LightArmor)),
            "marksman" => Some(Self::Skill(OblivionSkill::Marksman)),
            "mercantile" => Some(Self::Skill(OblivionSkill::Mercantile)),
            "security" => Some(Self::Skill(OblivionSkill::Security)),
            "sneak" => Some(Self::Skill(OblivionSkill::Sneak)),
            "speechcraft" => Some(Self::Skill(OblivionSkill::Speechcraft)),
            _ => None,
        }
    }

    /// Maps an `OblivionAv` to its unified `fnv-game` `u16` actor-value code:
    /// shared names reuse their existing FNV `actor_values` codes (`Strength = 5`,
    /// `Endurance = 7`, `Intelligence = 8`, `Agility = 10`, `Luck = 11`,
    /// `CarryWeight = 13`, `Health = 16`, `Fatigue = 17`, `Sneak = 45`) while
    /// TES4-only values map cleanly into `OBL_AV_OFFSET..`.
    pub const fn to_game_av_code(self) -> u16 {
        match self {
            Self::Attribute(OblivionAttribute::Strength) => 5,
            Self::Attribute(OblivionAttribute::Endurance) => 7,
            Self::Attribute(OblivionAttribute::Intelligence) => 8,
            Self::Attribute(OblivionAttribute::Agility) => 10,
            Self::Attribute(OblivionAttribute::Luck) => 11,
            Self::CarryWeight => 13,
            Self::Health => 16,
            Self::Fatigue => 17,
            Self::Skill(OblivionSkill::Sneak) => 45,
            Self::Attribute(OblivionAttribute::Willpower) => OBL_AV_OFFSET + 2,
            Self::Attribute(OblivionAttribute::Speed) => OBL_AV_OFFSET + 4,
            Self::Attribute(OblivionAttribute::Personality) => OBL_AV_OFFSET + 6,
            Self::Magicka => OBL_AV_OFFSET + 9,
            Self::Skill(s) => OBL_AV_OFFSET + 12 + (s.index() as u16),
        }
    }

    /// Inverse of [`Self::to_game_av_code`].
    pub const fn from_game_av_code(code: u16) -> Option<Self> {
        match code {
            5 => Some(Self::Attribute(OblivionAttribute::Strength)),
            7 => Some(Self::Attribute(OblivionAttribute::Endurance)),
            8 => Some(Self::Attribute(OblivionAttribute::Intelligence)),
            10 => Some(Self::Attribute(OblivionAttribute::Agility)),
            11 => Some(Self::Attribute(OblivionAttribute::Luck)),
            13 => Some(Self::CarryWeight),
            16 => Some(Self::Health),
            17 => Some(Self::Fatigue),
            45 => Some(Self::Skill(OblivionSkill::Sneak)),
            c if c == OBL_AV_OFFSET + 2 => Some(Self::Attribute(OblivionAttribute::Willpower)),
            c if c == OBL_AV_OFFSET + 4 => Some(Self::Attribute(OblivionAttribute::Speed)),
            c if c == OBL_AV_OFFSET + 6 => Some(Self::Attribute(OblivionAttribute::Personality)),
            c if c == OBL_AV_OFFSET + 9 => Some(Self::Magicka),
            c if c >= OBL_AV_OFFSET + 12 && c < OBL_AV_OFFSET + 12 + 21 => {
                let idx = (c - (OBL_AV_OFFSET + 12)) as usize;
                Some(Self::Skill(OblivionSkill::ALL[idx]))
            }
            _ => None,
        }
    }
}

/// Complete serializable Oblivion character RPG state (designed for W1.6 save persistence).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OblivionCharacterState {
    pub level: u32,
    pub attributes: [u8; 8],
    pub skills: [u8; 21],
    pub skill_xp: [f32; 21],
    pub specialization: OblivionSpecialization,
    pub major_skills: [OblivionSkill; 7],
    pub favored_attributes: [OblivionAttribute; 2],
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub birthsign: Option<FormId>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub class: Option<FormId>,
    pub health: f32,
    pub max_health: f32,
    pub magicka: f32,
    pub magicka_bonus: f32,
    pub fatigue: f32,
    pub major_skill_ups_since_level: u32,
    pub level_attr_skill_ups: [u8; 8],
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub known_spells: Vec<FormId>,
}

impl Default for OblivionCharacterState {
    fn default() -> Self {
        // Canonical Oblivion baseline: every playable race starts at 50 Luck (`B55`)
        // [documented: UESP Oblivion:Races].
        let attributes = [40, 40, 40, 40, 40, 40, 40, 50];
        let major_skills = [
            OblivionSkill::Blade,
            OblivionSkill::Block,
            OblivionSkill::Armorer,
            OblivionSkill::HeavyArmor,
            OblivionSkill::Conjuration,
            OblivionSkill::Destruction,
            OblivionSkill::Restoration,
        ];
        let specialization = OblivionSpecialization::Combat;
        let favored_attributes = [OblivionAttribute::Strength, OblivionAttribute::Endurance];
        let skills = Self::initial_skills(specialization, major_skills);
        let max_health = starting_health(attributes[OblivionAttribute::Endurance.index()]);
        let magicka = max_magicka(attributes[OblivionAttribute::Intelligence.index()], 0.0);
        let fatigue = max_fatigue(
            attributes[OblivionAttribute::Strength.index()],
            attributes[OblivionAttribute::Endurance.index()],
            attributes[OblivionAttribute::Agility.index()],
            attributes[OblivionAttribute::Willpower.index()],
        );
        Self {
            level: 1,
            attributes,
            skills,
            skill_xp: [0.0; 21],
            specialization,
            major_skills,
            favored_attributes,
            birthsign: None,
            class: None,
            health: max_health,
            max_health,
            magicka,
            magicka_bonus: 0.0,
            fatigue,
            major_skill_ups_since_level: 0,
            level_attr_skill_ups: [0; 8],
            known_spells: Vec::new(),
        }
    }
}

impl OblivionCharacterState {
    fn initial_skills(specialization: OblivionSpecialization, major_skills: [OblivionSkill; 7]) -> [u8; 21] {
        let mut skills = [BASE_SKILL_START; 21];
        for skill in OblivionSkill::ALL {
            let mut v = BASE_SKILL_START;
            if skill.specialization() == specialization {
                v = v.saturating_add(SPEC_SKILL_START_BONUS);
            }
            if major_skills.contains(&skill) {
                v = v.saturating_add(MAJOR_SKILL_START_BONUS);
            }
            skills[skill.index()] = v.min(BASE_SKILL_MAX);
        }
        skills
    }

    /// Before class selection the player's base class supplies the skill profile.
    /// Favored attribute bonuses still belong to the class menu.
    pub fn starting_class(class: &ClassDef) -> Self {
        Self {
            specialization: class.specialization,
            major_skills: class.major_skills,
            skills: Self::initial_skills(class.specialization, class.major_skills),
            ..Self::default()
        }
    }

    /// Creates a new level-1 character from race base attributes, chosen class, and optional birthsign.
    pub fn from_character_creation(
        mut attributes: [u8; 8],
        class: &ClassDef,
        birthsign: Option<&BirthsignDef>,
        magicka_bonus: f32,
    ) -> Self {
        for &attr in &class.primary_attributes {
            let i = attr.index();
            attributes[i] = attributes[i].saturating_add(FAVORED_ATTRIBUTE_START_BONUS).min(BASE_ATTRIBUTE_MAX);
        }
        let skills = Self::initial_skills(class.specialization, class.major_skills);
        let max_health = starting_health(attributes[OblivionAttribute::Endurance.index()]);
        let magicka = max_magicka(attributes[OblivionAttribute::Intelligence.index()], magicka_bonus);
        let fatigue = max_fatigue(
            attributes[OblivionAttribute::Strength.index()],
            attributes[OblivionAttribute::Endurance.index()],
            attributes[OblivionAttribute::Agility.index()],
            attributes[OblivionAttribute::Willpower.index()],
        );
        Self {
            level: 1,
            attributes,
            skills,
            skill_xp: [0.0; 21],
            specialization: class.specialization,
            major_skills: class.major_skills,
            favored_attributes: class.primary_attributes,
            birthsign: birthsign.map(|b| b.form_id),
            class: Some(class.form_id),
            health: max_health,
            max_health,
            magicka,
            magicka_bonus,
            fatigue,
            major_skill_ups_since_level: 0,
            level_attr_skill_ups: [0; 8],
            known_spells: birthsign.map(|b| b.spells.clone()).unwrap_or_default(),
        }
    }

    pub fn attribute(&self, attr: OblivionAttribute) -> u8 {
        self.attributes[attr.index()]
    }

    pub fn set_attribute(&mut self, attr: OblivionAttribute, value: u8) {
        self.attributes[attr.index()] = value.min(BASE_ATTRIBUTE_MAX);
        self.clamp_pools();
    }

    pub fn skill(&self, skill: OblivionSkill) -> u8 {
        self.skills[skill.index()]
    }

    pub fn mastery(&self, skill: OblivionSkill) -> MasteryTier {
        MasteryTier::from_skill_level(self.skill(skill))
    }

    pub fn is_major_skill(&self, skill: OblivionSkill) -> bool {
        self.major_skills.contains(&skill)
    }

    pub fn is_specialized_skill(&self, skill: OblivionSkill) -> bool {
        skill.specialization() == self.specialization
    }

    pub fn max_magicka(&self) -> f32 {
        max_magicka(self.attribute(OblivionAttribute::Intelligence), self.magicka_bonus)
    }

    pub fn max_fatigue(&self) -> f32 {
        max_fatigue(
            self.attribute(OblivionAttribute::Strength),
            self.attribute(OblivionAttribute::Endurance),
            self.attribute(OblivionAttribute::Agility),
            self.attribute(OblivionAttribute::Willpower),
        )
    }

    /// Canonical Oblivion carry-weight capacity (`Strength * fActorStrengthEncumbranceMult`, default `5.0`)
    /// `[documented: UESP CS FActorStrengthEncumbranceMult]`.
    pub fn carry_capacity(&self) -> f32 {
        f32::from(self.attribute(OblivionAttribute::Strength)) * 5.0
    }

    /// Canonical Oblivion Wait/Sleep full vital recovery (`T246` Wave 10: 1h Wait or Sleep restores
    /// Health, Magicka, and Fatigue to their full maxima).
    pub fn full_rest_recovery(&mut self) {
        self.health = self.max_health.max(1.0);
        self.magicka = self.max_magicka();
        self.fatigue = self.max_fatigue();
    }

    /// Reads an Oblivion actor value from this character state (`B48`).
    pub fn read_av(&self, av: OblivionAv) -> f32 {
        match av {
            OblivionAv::Attribute(a) => f32::from(self.attribute(a)),
            OblivionAv::Skill(s) => f32::from(self.skill(s)),
            OblivionAv::Health => self.health,
            OblivionAv::Magicka => self.magicka,
            OblivionAv::Fatigue => self.fatigue,
            OblivionAv::CarryWeight => self.carry_capacity(),
        }
    }

    /// Sets the base value of an Oblivion actor value on this character state (`B48`),
    /// updating derived maxima when governing attributes change.
    pub fn set_av_base(&mut self, av: OblivionAv, val: f32) {
        if !val.is_finite() {
            return;
        }
        match av {
            OblivionAv::Attribute(a) => {
                let prev_end = self.attribute(OblivionAttribute::Endurance);
                let next = val.round().clamp(0.0, 255.0) as u8;
                self.attributes[a.index()] = next;
                if a == OblivionAttribute::Endurance && self.level <= 1 && next != prev_end {
                    let next_max = starting_health(next);
                    let missing = (self.max_health - self.health).max(0.0);
                    self.max_health = next_max;
                    self.health = (next_max - missing).clamp(0.0, next_max);
                }
                self.clamp_pools();
            }
            OblivionAv::Skill(s) => {
                self.skills[s.index()] = val.round().clamp(0.0, 255.0) as u8;
            }
            OblivionAv::Health => {
                let next = val.max(1.0);
                self.max_health = next;
                self.health = next;
            }
            OblivionAv::Magicka => {
                self.magicka = val.clamp(0.0, self.max_magicka().max(val));
            }
            OblivionAv::Fatigue => {
                self.fatigue = val.clamp(0.0, self.max_fatigue().max(val));
            }
            OblivionAv::CarryWeight => {}
        }
    }

    /// Modifies an Oblivion actor value by `delta` (`ModAV`, `B48`).
    pub fn mod_av(&mut self, av: OblivionAv, delta: f32) {
        if !delta.is_finite() {
            return;
        }
        match av {
            OblivionAv::Attribute(a) => {
                let cur = f32::from(self.attribute(a));
                self.set_av_base(OblivionAv::Attribute(a), cur + delta);
            }
            OblivionAv::Skill(s) => {
                let cur = f32::from(self.skill(s));
                self.skills[s.index()] = (cur + delta).round().clamp(0.0, 255.0) as u8;
            }
            OblivionAv::Health => {
                self.health = (self.health + delta).clamp(0.0, self.max_health.max(self.health + delta).max(1.0));
            }
            OblivionAv::Magicka => {
                let cap = self.max_magicka().max(self.magicka + delta);
                self.magicka = (self.magicka + delta).clamp(0.0, cap.max(0.0));
            }
            OblivionAv::Fatigue => {
                let cap = self.max_fatigue().max(self.fatigue + delta);
                self.fatigue = (self.fatigue + delta).clamp(0.0, cap.max(0.0));
            }
            OblivionAv::CarryWeight => {}
        }
    }

    /// Applies positive damage to an Oblivion vital or attribute (`DamageAV`, `B48`).
    pub fn damage_av(&mut self, av: OblivionAv, amount: f32) {
        if !amount.is_finite() {
            return;
        }
        let amt = amount.abs();
        match av {
            OblivionAv::Health => self.health = (self.health - amt).max(0.0),
            OblivionAv::Magicka => self.magicka = (self.magicka - amt).max(0.0),
            OblivionAv::Fatigue => self.fatigue = (self.fatigue - amt).max(0.0),
            OblivionAv::Attribute(a) => {
                let cur = f32::from(self.attribute(a));
                self.set_av_base(OblivionAv::Attribute(a), (cur - amt).max(0.0));
            }
            OblivionAv::Skill(s) => {
                let cur = f32::from(self.skill(s));
                self.skills[s.index()] = (cur - amt).round().clamp(0.0, 255.0) as u8;
            }
            OblivionAv::CarryWeight => {}
        }
    }

    /// Restores an Oblivion vital up to its maximum (`RestoreAV`, `B48`).
    pub fn restore_av(&mut self, av: OblivionAv, amount: f32) {
        if !amount.is_finite() {
            return;
        }
        let amt = amount.abs();
        match av {
            OblivionAv::Health => self.health = (self.health + amt).min(self.max_health),
            OblivionAv::Magicka => self.magicka = (self.magicka + amt).min(self.max_magicka()),
            OblivionAv::Fatigue => self.fatigue = (self.fatigue + amt).min(self.max_fatigue()),
            OblivionAv::Attribute(_) | OblivionAv::Skill(_) | OblivionAv::CarryWeight => {}
        }
    }

    /// Clamps current Health, Magicka, and Fatigue into `[0.0, max]`.
    pub fn clamp_pools(&mut self) {
        let max_m = self.max_magicka();
        let max_f = self.max_fatigue();
        self.health = self.health.clamp(0.0, self.max_health.max(0.0));
        self.magicka = self.magicka.clamp(0.0, max_m);
        self.fatigue = self.fatigue.clamp(0.0, max_f);
    }

    /// Advances Magicka and Fatigue regeneration by `dt_secs` seconds.
    pub fn tick_regen(&mut self, dt_secs: f32, running: bool) {
        if dt_secs <= 0.0 {
            return;
        }
        let max_m = self.max_magicka();
        let max_f = self.max_fatigue();
        let m_rate = magicka_regen_per_sec(max_m, self.attribute(OblivionAttribute::Willpower));
        let f_rate = fatigue_regen_per_sec(self.attribute(OblivionAttribute::Endurance), running);
        self.magicka = (self.magicka + m_rate * dt_secs).clamp(0.0, max_m);
        self.fatigue = (self.fatigue + f_rate * dt_secs).clamp(0.0, max_f);
    }

    /// XP required for `skill` to advance to its next level.
    pub fn xp_for_next_skill_level(&self, skill: OblivionSkill) -> f32 {
        required_skill_xp(self.skill(skill), self.is_major_skill(skill), self.is_specialized_skill(skill))
    }

    /// Adds use-based XP to `skill`, advancing it whenever accumulated XP reaches
    /// [`Self::xp_for_next_skill_level`]. Returns how many skill levels were gained.
    ///
    /// Does **not** auto-level the character; major skill-ups accumulate in
    /// [`Self::major_skill_ups_since_level`] until [`Self::apply_level_up`] is called on sleep.
    pub fn add_skill_xp(&mut self, skill: OblivionSkill, amount: f32) -> u8 {
        if amount <= 0.0 {
            return 0;
        }
        let idx = skill.index();
        if self.skills[idx] >= BASE_SKILL_MAX {
            self.skill_xp[idx] = 0.0;
            return 0;
        }
        let is_major = self.is_major_skill(skill);
        let is_spec = self.is_specialized_skill(skill);
        let gov_idx = skill.governing_attribute().index();
        let mut gained = 0u8;

        self.skill_xp[idx] += amount;
        while self.skills[idx] < BASE_SKILL_MAX {
            let needed = required_skill_xp(self.skills[idx], is_major, is_spec);
            let eps = 1e-5 * needed.max(1.0);
            if self.skill_xp[idx] + eps < needed {
                break;
            }
            self.skill_xp[idx] = (self.skill_xp[idx] - needed).max(0.0);
            self.skills[idx] += 1;
            gained = gained.saturating_add(1);
            self.level_attr_skill_ups[gov_idx] = self.level_attr_skill_ups[gov_idx].saturating_add(1);
            if is_major {
                self.major_skill_ups_since_level = self.major_skill_ups_since_level.saturating_add(1);
            }
        }
        if self.skills[idx] >= BASE_SKILL_MAX {
            self.skill_xp[idx] = 0.0;
        }
        gained
    }

    /// Whether the character has accumulated enough major skill-ups to level up on sleep.
    pub fn can_level_up(&self) -> bool {
        self.major_skill_ups_since_level >= MAJOR_SKILL_UPS_PER_LEVEL
    }

    /// Current level-up bonus multiplier (`+1..=+5`) for every attribute.
    /// Luck always yields `+1` because no skill governs it.
    pub fn attribute_multipliers(&self) -> [u8; 8] {
        let mut out = [1u8; 8];
        for attr in OblivionAttribute::ALL {
            if attr == OblivionAttribute::Luck {
                out[attr.index()] = 1;
            } else {
                out[attr.index()] = attribute_multiplier(self.level_attr_skill_ups[attr.index()]);
            }
        }
        out
    }

    /// Applies a Sleep-to-Level-Up choice of 3 distinct attributes.
    ///
    /// Deducts 10 major skill-ups (carrying any excess forward), applies each chosen
    /// attribute's `+1..=+5` multiplier (clamped to `100`), adds `NewEndurance * 0.1`
    /// to both `max_health` and `health`, resets `level_attr_skill_ups`, and increments
    /// `level`.
    pub fn apply_level_up(&mut self, chosen: [OblivionAttribute; 3]) -> Result<LevelUpResult, LevelUpError> {
        self.apply_level_up_at(chosen, MAJOR_SKILL_UPS_PER_LEVEL)
    }

    /// Consume exactly one level at the positive threshold resolved by the game.
    pub fn apply_level_up_at(&mut self, chosen: [OblivionAttribute; 3], threshold: u32) -> Result<LevelUpResult, LevelUpError> {
        if threshold == 0 || self.major_skill_ups_since_level < threshold {
            return Err(LevelUpError::NotReady { major_skill_ups: self.major_skill_ups_since_level });
        }
        for i in 0..3 {
            for j in (i + 1)..3 {
                if chosen[i] == chosen[j] {
                    return Err(LevelUpError::DuplicateAttribute(chosen[i]));
                }
            }
        }

        let mults = self.attribute_multipliers();
        let mut applied_bonuses = [(OblivionAttribute::Strength, 0u8); 3];
        for (slot, &attr) in applied_bonuses.iter_mut().zip(chosen.iter()) {
            let idx = attr.index();
            let before = self.attributes[idx];
            let after = before.saturating_add(mults[idx]).min(BASE_ATTRIBUTE_MAX);
            self.attributes[idx] = after;
            *slot = (attr, after - before);
        }

        let health_gain = health_gain_per_level(self.attribute(OblivionAttribute::Endurance));
        self.max_health += health_gain;
        self.health += health_gain;
        self.clamp_pools();

        self.major_skill_ups_since_level -= threshold;
        self.level_attr_skill_ups = [0; 8];
        self.level = self.level.saturating_add(1);

        Ok(LevelUpResult {
            new_level: self.level,
            health_gain,
            applied_bonuses,
            remaining_major_skill_ups: self.major_skill_ups_since_level,
        })
    }
}
