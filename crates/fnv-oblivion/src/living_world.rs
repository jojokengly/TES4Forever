//! Oblivion (TES4) Wave 8 living-world systems.
//!
//! Covers:
//! - Verified W8.0 GMST constants, FormIDs, and official BSA VFS asset paths
//! - Leveled lists (`LVLC`, `LVLI`, `LVSP`) decoding, deterministic resolution, and 73-hour cell respawn
//! - Real `FACT` / `AIDT` hostility evaluation, essential knockout, door-crossing escort/follower AI,
//!   Radiant NPC chatter scheduling, and shop hours / trespassing checks
//! - All 21-skill use-based XP triggers, bed-to-sleep level-up session & lore quotes,
//!   all 84 skill mastery perks (`21 * 4`), and sneak-attack multipliers
//! - Stealth eye detection, pickpocketing, stolen inventory & Thieves Guild fence tiers,
//!   evidence chest preservation, and guard arrest/jail/yield flow
//! - Full horse riding & Horse Armor DLC metadata (`Bip02 Spine1` attachment — no `Rider` node exists)
//! - Interactive world: flora & Nirnroot hum tracking, Welkynd & Varla stones, Ayleid traps,
//!   moving platforms/elevators/secret doors, Acrobatics fall damage, 3D item drop descriptors,
//!   diseases, vampirism stages 1–4 & feeding, chapel altars (infamy-gated), and 9 Divines wayshrines
//!
//! Strictly gated on Oblivion (`Game::is_oblivion()` / `HeaderFormat::Tes4`) for all `&Game` /
//! `&mut Game` entry points so Fallout: New Vegas and TTW behavior is completely untouched.
//!
//! Epistemic provenance follows repository rules:
//! - `[observed: Oblivion.esm/BSA]` — read directly from official vanilla Oblivion BSAs/ESM
//! - `[documented: UESP / CS Wiki]` — cited public Elder Scrolls documentation
//! - `[design]` — NVForever engineering defaults and deterministic simulation choices

use crate::rpg::{
    MasteryTier, OblivionAttribute, OblivionCharacterState, OblivionSkill, BASE_SKILL_MAX,
    MAJOR_SKILL_UPS_PER_LEVEL,
};
pub use crate::rpg::{F_SKILL_USE_EXP, F_SKILL_USE_FACTOR};
use crate::systems::{
    can_fast_travel, mounted_speed_multiplier, CrimeKind, FastTravelBlockReason, FastTravelCheck,
    HorseDef,
};
use fnv_esm::raw::Record;
use fnv_esm::LoadOrder;
use fnv_sim::FormId;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

// ============================================================================
// 1. Verified Wave 8.0 Constants (GMSTs, FormIDs, VFS Paths)
// ============================================================================

/// Base sneak detection offset [observed: `Oblivion.esm` GMST `fSneakBaseValue = -25.0`].
pub const F_SNEAK_BASE_VALUE: f32 = -25.0;
/// Base boot weight penalty in sneak detection [observed: `Oblivion.esm` GMST `fSneakBootWeightBase = 14.0`].
pub const F_SNEAK_BOOT_WEIGHT_BASE: f32 = 14.0;
/// Multiplier applied to boot weight in sneak detection [observed: `Oblivion.esm` GMST `fSneakBootWeightMult = 1.0`].
pub const F_SNEAK_BOOT_WEIGHT_MULT: f32 = 1.0;
/// Light-level multiplier in sneak detection [observed: `Oblivion.esm` GMST `fSneakLightMult = 1.4`].
pub const F_SNEAK_LIGHT_MULT: f32 = 1.4;
/// Maximum sneak detection distance in game units [observed: `Oblivion.esm` GMST `fSneakMaxDistance = 1500.0`].
pub const F_SNEAK_MAX_DISTANCE: f32 = 1500.0;
/// Multiplier applied when moving quickly while sneaking [observed: `Oblivion.esm` GMST `fSneakRunningMult = 1.3`].
pub const F_SNEAK_RUNNING_MULT: f32 = 1.3;
/// Multiplier applied to Sneak skill in detection [observed: `Oblivion.esm` GMST `fSneakSkillMult = 0.5`].
pub const F_SNEAK_SKILL_MULT: f32 = 0.5;
/// Bonus lowering detection against sleeping targets [observed: `Oblivion.esm` GMST `fSneakSleepBonus = -10.0`].
pub const F_SNEAK_SLEEP_BONUS: f32 = -10.0;
/// Sound line-of-sight attenuation multiplier [observed: `Oblivion.esm` GMST `fSneakSoundLosMult = 1.0`].
pub const F_SNEAK_SOUND_LOS_MULT: f32 = 1.0;
/// Detection bonus when target is attacking [observed: `Oblivion.esm` GMST `fSneakTargetAttackBonus = 100.0`].
pub const F_SNEAK_TARGET_ATTACK_BONUS: f32 = 100.0;
/// Detection bonus when target is already in combat [observed: `Oblivion.esm` GMST `fSneakTargetInCombatBonus = 25.0`].
pub const F_SNEAK_TARGET_IN_COMBAT_BONUS: f32 = 25.0;

/// Exterior sneak detection distance multiplier (`3000.0` exterior vs `1500.0` interior)
/// [documented: UESP CS Category:Detection `fSneakExteriorDistanceMult = 2.0`].
pub const F_SNEAK_EXTERIOR_DISTANCE_MULT: f32 = 2.0;
/// Sound detection scalar [documented: UESP CS Category:Detection `fSneakSoundsMult = 1.6`].
pub const F_SNEAK_SOUNDS_MULT: f32 = 1.6;
/// Sneak light offset applied before scaling [documented: UESP CS `fDetectionSneakLightMod = -5.0`].
pub const F_DETECTION_SNEAK_LIGHT_MOD: f32 = -5.0;
/// Night-Eye detector light multiplier [documented: UESP CS `fDetectionNightEyeBonus = 3.0`].
pub const F_DETECTION_NIGHT_EYE_BONUS: f32 = 3.0;
/// Swimming visual detection light reduction [documented: UESP CS `fSneakSwimmingLightMult = 0.5`].
pub const F_SNEAK_SWIMMING_LIGHT_MULT: f32 = 0.5;
/// Threshold separating unseen vs detected for unaware actors [documented: UESP CS `fSneakUnseenMin = 0.0`].
pub const F_SNEAK_UNSEEN_MIN: f32 = 0.0;
/// Threshold where an actor notices/alerts [documented: UESP CS `fSneakNoticedMin = -20.0`].
pub const F_SNEAK_NOTICED_MIN: f32 = -20.0;
/// Threshold where a searching hostile actor loses awareness [documented: UESP CS `fSneakLostMin = -20.0`].
pub const F_SNEAK_LOST_MIN: f32 = -20.0;
/// Combat detection floor for already-engaged hostiles [documented: UESP CS `iAICombatMinDetection = -50`].
pub const I_AI_COMBAT_MIN_DETECTION: i32 = -50;
/// Minimum pickpocket success chance [documented: UESP CS `fPickPocketMinChance = 5.0`].
pub const F_PICKPOCKET_MIN_CHANCE: f32 = 5.0;

/// Base minor-skill XP scale multiplier (`1.25 * (0.35 * level)^1.5 = 0.25883 * level^1.5`)
/// [documented: UESP Oblivion:Increasing_Skills `fSkillUseMinor = 1.25`].
pub const F_SKILL_USE_MINOR: f32 = 1.25;
/// Luck skill-offset multiplier [documented: UESP Oblivion:Luck `fActorLuckSkillMult = 0.4`].
pub const F_ACTOR_LUCK_SKILL_MULT: f32 = 0.4;
/// Luck skill-offset baseline [documented: UESP Oblivion:Luck `iActorLuckSkillBase = -50`].
pub const I_ACTOR_LUCK_SKILL_BASE: i32 = -50;
/// Original 2006 Oblivion has ZERO passive player HP regeneration
/// [documented: UESP Oblivion:Health].
pub const NATURAL_PLAYER_HEALTH_REGEN_PER_SEC: f32 = 0.0;
/// Constant standing/walking Fatigue regen (`fFatigueReturnBase = 10.0`, `fFatigueReturnMult = 0.0`)
/// [documented: UESP Oblivion:Fatigue].
pub const CONSTANT_FATIGUE_REGEN_PER_SEC: f32 = 10.0;
/// Maximum Horse Armor DLC health cap (`min(base * 2, 750.0)`, `0` AR)
/// [documented: UESP Oblivion:Horse_Armor_Pack].
pub const HORSE_ARMOR_MAX_HEALTH_CAP: f32 = 750.0;
/// Shadowmere `CREA` FormID [observed: `Oblivion.esm` `0x00032BF4`].
pub const FORM_HORSE_SHADOWMERE: FormId = FormId(0x0003_2BF4);
/// Prior Maborel's Paint Horse `CREA` FormID [observed: `Oblivion.esm` `0x0005DCC9`].
pub const FORM_HORSE_PRIOR_MABOREL: FormId = FormId(0x0005_DCC9);
/// Unicorn `CREA` FormID [observed: `Oblivion.esm` `0x0001EC58`].
pub const FORM_HORSE_UNICORN: FormId = FormId(0x0001_EC58);

/// Pickpocket base chance offset [observed: `Oblivion.esm` GMST `fPickPocketActorSkillBase = 40.0`].
pub const F_PICKPOCKET_ACTOR_SKILL_BASE: f32 = 40.0;
/// Pickpocket actor Sneak multiplier [observed: `Oblivion.esm` GMST `fPickPocketActorSkillMult = 0.6`].
pub const F_PICKPOCKET_ACTOR_SKILL_MULT: f32 = 0.6;
/// Pickpocket item amount/weight penalty multiplier [observed: `Oblivion.esm` GMST `fPickPocketAmountMult = -0.1`].
pub const F_PICKPOCKET_AMOUNT_MULT: f32 = -0.1;
/// Maximum pickpocket success chance [observed: `Oblivion.esm` GMST `fPickPocketMaxChance = 85.0`].
pub const F_PICKPOCKET_MAX_CHANCE: f32 = 85.0;
/// Pickpocket target Sneak penalty multiplier [observed: `Oblivion.esm` GMST `fPickPocketTargetSkillMult = -0.6`].
pub const F_PICKPOCKET_TARGET_SKILL_MULT: f32 = -0.6;

/// Fall-damage time multiplier [observed: `Oblivion.esm` GMST `fJumpFallTimeMult = 80.0`].
pub const F_JUMP_FALL_TIME_MULT: f32 = 80.0;

/// Minimum bounty floor for violent assault crimes [observed: `Oblivion.esm` GMST `iCrimeGoldAttackMin = 500`].
pub const I_CRIME_GOLD_ATTACK_MIN: i32 = 500;
/// Bounty added for breaking out of jail [observed: `Oblivion.esm` GMST `iCrimeGoldJailBreak = 50`].
pub const I_CRIME_GOLD_JAIL_BREAK: i32 = 50;
/// Bounty added for stealing a horse [observed: `Oblivion.esm` GMST `iCrimeGoldStealHorse = 250`].
pub const I_CRIME_GOLD_STEAL_HORSE: i32 = 250;

/// Default hours before an unvisited cell respawns leveled actors and loot
/// [documented: UESP Oblivion:Respawning — `iHoursToRespawnCell` default is 73 hours].
pub const DEFAULT_HOURS_TO_RESPAWN_CELL: u32 = 73;

/// `NirnrootPlant` `FLOR` record [observed: `Oblivion.esm` `0x00066538`].
pub const FORM_NIRNROOT_PLANT: FormId = FormId(0x0006_6538);
/// `NirnrootPlantSmall` `FLOR` record [observed: `Oblivion.esm` `0x00066A26`].
pub const FORM_NIRNROOT_PLANT_SMALL: FormId = FormId(0x0006_6A26);
/// `MS39Nirnroot` ingredient `INGR` record [observed: `Oblivion.esm` `0x0004E940`].
pub const FORM_NIRNROOT_INGREDIENT: FormId = FormId(0x0004_E940);
/// `WelkyndStone` `MISC` record [observed: `Oblivion.esm` `0x00000191`].
pub const FORM_WELKYND_STONE: FormId = FormId(0x0000_0191);
/// `VarlaStone` `MISC` record [observed: `Oblivion.esm` `0x00000194`].
pub const FORM_VARLA_STONE: FormId = FormId(0x0000_0194);
/// `MQ12GreatWelkyndStone` `MISC` record [observed: `Oblivion.esm` `0x000345AF`].
pub const FORM_GREAT_WELKYND_STONE: FormId = FormId(0x0003_45AF);
/// `VampDisease` (Porphyric Hemophilia) `SPEL` [observed: `Oblivion.esm` `0x0003DB3D`].
pub const FORM_VAMP_DISEASE: FormId = FormId(0x0003_DB3D);
/// `Vampirism25` (Stage 1) `SPEL` [observed: `Oblivion.esm` `0x0003DB3A`].
pub const FORM_VAMPIRISM_25: FormId = FormId(0x0003_DB3A);
/// `Vampirism50` (Stage 2) `SPEL` [observed: `Oblivion.esm` `0x0002C2A2`].
pub const FORM_VAMPIRISM_50: FormId = FormId(0x0002_C2A2);
/// `Vampirism75` (Stage 3) `SPEL` [observed: `Oblivion.esm` `0x0002C2A4`].
pub const FORM_VAMPIRISM_75: FormId = FormId(0x0002_C2A4);
/// `Vampirism100` (Stage 4) `SPEL` [observed: `Oblivion.esm` `0x0002C2A5`].
pub const FORM_VAMPIRISM_100: FormId = FormId(0x0002_C2A5);
/// `Torch02` portable torch `LIGH` record [observed: `Oblivion.esm` `0x0002CF9F`].
pub const FORM_TORCH_02: FormId = FormId(0x0002_CF9F);
/// `AltarNine` (Blessings of the Nine) `SPEL` [observed: `Oblivion.esm` `0x00064C9D`].
pub const FORM_ALTAR_NINE_BLESSING: FormId = FormId(0x0006_4C9D);
/// `DisRockjoint` `SPEL` [observed: `Oblivion.esm` `0x00098412`].
pub const FORM_DISEASE_ROCKJOINT: FormId = FormId(0x0009_8412);
/// `DisAtaxia` `SPEL` [observed: `Oblivion.esm` `0x0009840B`].
pub const FORM_DISEASE_ATAXIA: FormId = FormId(0x0009_840B);
/// `DisBrownRot` `SPEL` [observed: `Oblivion.esm` `0x00098409`].
pub const FORM_DISEASE_BROWN_ROT: FormId = FormId(0x0009_8409);
/// `DisZombieDread` (Astral Vapors) `SPEL` [observed: `Oblivion.esm` `0x00098533`].
pub const FORM_DISEASE_ASTRAL_VAPORS: FormId = FormId(0x0009_8533);

/// Nirnroot looping hum SFX [observed: `Oblivion - Sounds.bsa`].
pub const SFX_NIRNROOT_HUM: &str = "sound\\fx\\ambient\\amb_nirnroot_lp.wav";
/// Held torch looping crackle SFX [observed: `Oblivion - Sounds.bsa`].
pub const SFX_TORCH_HELD: &str = "sound\\fx\\itm\\itm_torchheld_lp.wav";
/// Horse rider mount SFX [observed: `Oblivion - Sounds.bsa`].
pub const SFX_HORSE_MOUNT: &str = "sound\\fx\\npc\\human\\npc_human_horsemount.wav";
/// Horse rider dismount SFX [observed: `Oblivion - Sounds.bsa`].
pub const SFX_HORSE_DISMOUNT: &str = "sound\\fx\\npc\\human\\npc_human_horsedismount.wav";

/// Verified saddle attachment bone on `meshes\creatures\horse\skeleton.nif`.
/// `skeleton.nif` and all 41 other horse NIFs contain **no** `Rider` node
/// [observed: `Oblivion - Meshes.bsa` + `DLCHorseArmor.bsa` byte scan].
pub const HORSE_ATTACH_BONE: &str = "Bip02 Spine1";
/// Horse mount idle animation clip [observed: `Oblivion - Meshes.bsa`].
pub const HORSE_MOUNT_KF: &str = "meshes\\creatures\\horse\\idleanims\\horsemount.kf";
/// Horse dismount idle animation clip [observed: `Oblivion - Meshes.bsa`].
pub const HORSE_DISMOUNT_KF: &str = "meshes\\creatures\\horse\\idleanims\\horsedismount.kf";
/// Steel horse barding mesh [observed: `DLCHorseArmor.bsa`].
pub const HORSE_ARMOR_STEEL_NIF: &str = "meshes\\creatures\\horse\\armorsteel.nif";
/// Elven horse barding mesh [observed: `DLCHorseArmor.bsa`].
pub const HORSE_ARMOR_ELVEN_NIF: &str = "meshes\\creatures\\horse\\armorelven.nif";

// Deterministic PRNG helper (SplitMix64 — pure safe Rust, zero external RNG deps).
fn splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

fn find_plugin_index(rec: &Record, lo: Option<&LoadOrder>) -> Option<usize> {
    let load_order = lo?;
    for (pi, recs) in load_order.records.iter().enumerate() {
        if recs.iter().any(|&r| std::ptr::eq(r, rec)) {
            return Some(pi);
        }
    }
    None
}

fn remap_form_id(local: u32, pi: Option<usize>, lo: Option<&LoadOrder>) -> FormId {
    if let (Some(idx), Some(load_order)) = (pi, lo) {
        if let Some(global) = load_order.to_global(idx, local) {
            return FormId(global);
        }
    }
    FormId(local)
}

// ============================================================================
// 2. Leveled Lists (`LVLC`, `LVLI`, `LVSP`) & 73-Hour Respawn
// ============================================================================

/// Kind of TES4 leveled list record.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum LeveledListKind {
    Creature,
    Item,
    Spell,
}

impl LeveledListKind {
    pub const fn from_sig(sig: &[u8; 4]) -> Option<Self> {
        match sig {
            b"LVLC" => Some(Self::Creature),
            b"LVLI" => Some(Self::Item),
            b"LVSP" => Some(Self::Spell),
            _ => None,
        }
    }
}

/// Bitflag namespace for TES4 `LVLF` leveled list flags [observed: `schemas/oblivion/gameplay.json`].
pub struct LeveledListFlags;

impl LeveledListFlags {
    /// Calculate from all levels `<=` player's level (bit 0).
    pub const CALC_ALL_LEVELS: u8 = 0x01;
    /// Calculate separately for each item in count (bit 1).
    pub const CALC_EACH_ITEM: u8 = 0x02;
    /// Resolve all eligible entries (`LVSP` boss spell lists use `0x04` / `0x07`) (bit 2).
    pub const USE_ALL: u8 = 0x04;
}

/// Single `LVLO` entry inside a TES4 leveled list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeveledEntry {
    pub level: u16,
    pub form_id: FormId,
    pub count: u16,
}

/// Decoded TES4 `LVLC` / `LVLI` / `LVSP` definition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeveledListDef {
    pub form_id: FormId,
    pub kind: LeveledListKind,
    pub chance_none: u8,
    pub flags: u8,
    pub entries: Vec<LeveledEntry>,
}

/// Decodes a TES4 `LVLC`, `LVLI`, or `LVSP` record with an explicit plugin index (O(1)).
///
/// Supports both 8-byte (`u16 level, u16 unused, u32 form_id`) and 12-byte
/// (`u16 level, u16 unused, u32 form_id, u16 count, u16 unused2`) `LVLO` payloads
/// [observed: `schemas/oblivion/gameplay.json`].
/// Prefer this over [`decode_leveled_list`] when batch-decoding full load orders.
pub fn decode_leveled_list_with_plugin_index(
    rec: &Record,
    lo: Option<&LoadOrder>,
    pi: Option<usize>,
) -> Option<LeveledListDef> {
    let kind = LeveledListKind::from_sig(&rec.header.sig)?;
    let form_id = remap_form_id(rec.header.form_id, pi, lo);
    let mut chance_none = 0u8;
    let mut flags = 0u8;
    let mut entries = Vec::new();

    rec.visit_subrecords(|sig, data| match sig {
        b"LVLD" => {
            if let Some(&b) = data.first() {
                chance_none = b.min(100);
            }
        }
        b"LVLF" => {
            if let Some(&b) = data.first() {
                flags = b;
            }
        }
        b"LVLO" if data.len() >= 8 => {
            let level = if kind == LeveledListKind::Spell {
                // `LVSP.LVLO.level` is signed `i16` in Oblivion [observed: schemas/oblivion/gameplay.json].
                i16::from_le_bytes([data[0], data[1]]).max(0) as u16
            } else {
                u16::from_le_bytes([data[0], data[1]])
            };
            let raw_fid = u32::from_le_bytes([data[4], data[5], data[6], data[7]]);
            let count = if data.len() >= 10 {
                u16::from_le_bytes([data[8], data[9]]).max(1)
            } else {
                1
            };
            if raw_fid != 0 {
                entries.push(LeveledEntry {
                    level,
                    form_id: remap_form_id(raw_fid, pi, lo),
                    count,
                });
            }
        }
        _ => {}
    })
    .ok()?;

    Some(LeveledListDef {
        form_id,
        kind,
        chance_none,
        flags,
        entries,
    })
}

/// Decodes a TES4 `LVLC`, `LVLI`, or `LVSP` record.
///
/// Scans `lo.records` to locate the plugin index; for batch decoding prefer
/// [`decode_leveled_list_with_plugin_index`] to avoid O(N) scans.
pub fn decode_leveled_list(rec: &Record, lo: Option<&LoadOrder>) -> Option<LeveledListDef> {
    let pi = find_plugin_index(rec, lo);
    decode_leveled_list_with_plugin_index(rec, lo, pi)
}

/// Deterministically resolves a TES4 leveled list for `player_level` using SplitMix64.
///
/// Respects `chance_none`, `CALC_ALL_LEVELS` (pool all `<= player_level` instead of only the
/// highest matching level tier), `USE_ALL` (return every eligible entry), and `CALC_EACH_ITEM`.
pub fn resolve_leveled_list(def: &LeveledListDef, player_level: u16, seed: u64) -> Vec<(FormId, u16)> {
    if def.entries.is_empty() || def.chance_none >= 100 {
        return Vec::new();
    }

    let mut rng = seed ^ u64::from(def.form_id.0) ^ (u64::from(player_level) << 32);
    if def.chance_none > 0 {
        let roll = (splitmix64(&mut rng) % 100) as u8;
        if roll < def.chance_none {
            return Vec::new();
        }
    }

    let eligible: Vec<&LeveledEntry> = def
        .entries
        .iter()
        .filter(|e| e.level <= player_level)
        .collect();
    if eligible.is_empty() {
        return Vec::new();
    }

    let pool: Vec<&LeveledEntry> = if (def.flags & LeveledListFlags::CALC_ALL_LEVELS) != 0 {
        eligible
    } else {
        let max_level = eligible.iter().map(|e| e.level).max().unwrap_or(0);
        eligible.into_iter().filter(|e| e.level == max_level).collect()
    };

    if (def.flags & LeveledListFlags::USE_ALL) != 0 {
        return pool.into_iter().map(|e| (e.form_id, e.count.max(1))).collect();
    }

    if (def.flags & LeveledListFlags::CALC_EACH_ITEM) != 0 {
        let mut out = Vec::new();
        let draw_count = pool.len().min(u16::MAX as usize).max(1);
        for _ in 0..draw_count {
            let pick = pool[(splitmix64(&mut rng) as usize) % pool.len()];
            out.push((pick.form_id, pick.count.max(1)));
        }
        return out;
    }

    let pick = pool[(splitmix64(&mut rng) as usize) % pool.len()];
    vec![(pick.form_id, pick.count.max(1))]
}

/// Tracks per-cell last-visited / cleared game hours for Oblivion's 73-hour cell respawn rule
/// [documented: UESP Oblivion:Respawning].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CellRespawnTracker {
    last_visited_hour: BTreeMap<FormId, f64>,
    /// Tracks actual cell *departure* hour so staying inside a cell for days never
    /// triggers respawn from arrival timestamp (`P1-16`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    last_departed_hour: BTreeMap<FormId, f64>,
    cleared_cells: BTreeSet<FormId>,
}

impl CellRespawnTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Records that the player visited `cell_id` at `current_hour`.
    pub fn mark_visited(&mut self, cell_id: FormId, current_hour: f64) {
        if current_hour.is_finite() {
            self.last_visited_hour.insert(cell_id, current_hour);
        }
    }

    /// Records that the player actually **departed** `cell_id` at `current_hour`
    /// (used for the exact next-whole-hour absence clock).
    pub fn mark_departed(&mut self, cell_id: FormId, current_hour: f64) {
        if current_hour.is_finite() {
            self.last_departed_hour.insert(cell_id, current_hour);
        }
    }

    pub fn last_departed(&self, cell_id: FormId) -> Option<f64> {
        self.last_departed_hour.get(&cell_id).copied()
    }

    /// Marks `cell_id` as cleared at `current_hour`.
    pub fn mark_cleared(&mut self, cell_id: FormId, current_hour: f64) {
        self.cleared_cells.insert(cell_id);
        self.mark_visited(cell_id, current_hour);
    }

    pub fn last_visited(&self, cell_id: FormId) -> Option<f64> {
        self.last_visited_hour.get(&cell_id).copied()
    }

    pub fn is_cleared(&self, cell_id: FormId) -> bool {
        self.cleared_cells.contains(&cell_id)
    }

    /// Returns `true` when at least `respawn_hours` (default [`DEFAULT_HOURS_TO_RESPAWN_CELL`] = 73)
    /// have elapsed since `cell_id` was last visited.
    pub fn should_respawn(&self, cell_id: FormId, current_hour: f64, respawn_hours: f64) -> bool {
        let Some(&last) = self.last_visited_hour.get(&cell_id) else {
            return false;
        };
        if !current_hour.is_finite() || !respawn_hours.is_finite() {
            return false;
        }
        (current_hour - last) >= respawn_hours.max(0.0)
    }

    /// Oblivion's exact next-whole-hour 72h respawn rule (`floor(last_visit) + 1.0 + 72.0`):
    /// cells respawn 72 whole hours after the next whole hour of player absence
    /// [documented: UESP Oblivion:Respawning — `iHoursToRespawnCell = 72`].
    pub fn should_respawn_next_whole_hour(&self, cell_id: FormId, current_hour: f64) -> bool {
        self.should_respawn_after_departure(cell_id, current_hour, 72.0)
    }

    /// Exact next-whole-hour respawn check anchored on `last_departed_hour` (falling back
    /// to `last_visited_hour` for cells saved before departure tracking existed).
    pub fn should_respawn_after_departure(
        &self,
        cell_id: FormId,
        current_hour: f64,
        respawn_hours: f64,
    ) -> bool {
        let Some(&anchor) = self
            .last_departed_hour
            .get(&cell_id)
            .or_else(|| self.last_visited_hour.get(&cell_id))
        else {
            return false;
        };
        if !current_hour.is_finite() || !anchor.is_finite() || !respawn_hours.is_finite() {
            return false;
        }
        let next_whole_hour = anchor.floor() + 1.0;
        current_hour >= next_whole_hour + respawn_hours.max(0.0)
    }

    /// Clears the respawned flag for `cell_id` and resets its visit timestamp.
    pub fn mark_respawned(&mut self, cell_id: FormId, current_hour: f64) {
        self.cleared_cells.remove(&cell_id);
        self.last_departed_hour.remove(&cell_id);
        self.mark_visited(cell_id, current_hour);
    }
}

// ============================================================================
// 3. `FACT` / `AIDT` Hostility, Essential Knockout, Escort AI, Chatter & Shops
// ============================================================================

/// Inter-faction modifier from TES4 `FACT.XNAM` (8 bytes: `FormID, i32 modifier`)
/// [observed: `schemas/oblivion/gameplay.json`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FactionReaction {
    pub target_faction: FormId,
    pub modifier: i32,
}

/// Decoded TES4 `FACT` record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FactionDef {
    pub form_id: FormId,
    pub flags: u8,
    pub reactions: Vec<FactionReaction>,
}

/// Decoded TES4 `AIDT` (12 bytes) AI parameters [observed: `schemas/oblivion/gameplay.json`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiData {
    pub aggression: u8,
    pub confidence: u8,
    pub energy_level: u8,
    pub responsibility: u8,
    pub buys_flags: u32,
    pub teaches: Option<u8>,
    pub max_training: u8,
}

/// Decodes a TES4 `FACT` record (`DATA` flags byte and all `XNAM` relation entries) with an
/// explicit plugin index (O(1)). Prefer this over [`decode_faction`] for batch decoding.
pub fn decode_faction_with_plugin_index(
    rec: &Record,
    lo: Option<&LoadOrder>,
    pi: Option<usize>,
) -> Option<FactionDef> {
    if &rec.header.sig != b"FACT" {
        return None;
    }
    let form_id = remap_form_id(rec.header.form_id, pi, lo);
    let mut flags = 0u8;
    let mut reactions = Vec::new();

    rec.visit_subrecords(|sig, data| match sig {
        b"DATA" => {
            if let Some(&b) = data.first() {
                flags = b;
            }
        }
        b"XNAM" if data.len() >= 8 => {
            let raw_target = u32::from_le_bytes([data[0], data[1], data[2], data[3]]);
            let modifier = i32::from_le_bytes([data[4], data[5], data[6], data[7]]);
            if raw_target != 0 {
                reactions.push(FactionReaction {
                    target_faction: remap_form_id(raw_target, pi, lo),
                    modifier,
                });
            }
        }
        _ => {}
    })
    .ok()?;

    Some(FactionDef {
        form_id,
        flags,
        reactions,
    })
}

/// Decodes a TES4 `FACT` record (`DATA` flags byte and all `XNAM` relation entries).
///
/// Scans `lo.records` to locate the plugin index; for batch decoding prefer
/// [`decode_faction_with_plugin_index`] to avoid O(N) scans.
pub fn decode_faction(rec: &Record, lo: Option<&LoadOrder>) -> Option<FactionDef> {
    let pi = find_plugin_index(rec, lo);
    decode_faction_with_plugin_index(rec, lo, pi)
}

/// Decodes a 12-byte TES4 `AIDT` payload (`aggression, confidence, energy, responsibility,
/// buys_flags: u32, teaches: u8, max_training: u8, pad: u16`).
pub fn decode_aidt(payload: &[u8]) -> Option<AiData> {
    if payload.len() < 12 {
        return None;
    }
    let teaches_raw = payload[8];
    Some(AiData {
        aggression: payload[0],
        confidence: payload[1],
        energy_level: payload[2],
        responsibility: payload[3],
        buys_flags: u32::from_le_bytes([payload[4], payload[5], payload[6], payload[7]]),
        teaches: (teaches_raw != 0xFF).then_some(teaches_raw),
        max_training: payload[9],
    })
}

/// Resulting AI combat stance evaluated purely from `AIDT`, `FACT.XNAM`, disposition, and crime.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum HostilityVerdict {
    Friendly,
    Neutral,
    Hostile,
    Flee,
}

/// Evaluates Oblivion NPC/creature hostility from real `AIDT` stats and `FACT.XNAM` relations
/// — **zero** editor-ID or display-name keyword matching!
///
/// Rules follow the Construction Set Wiki aggression/disposition check:
/// - Effective aggression = `actor_ai.aggression + faction_hostility_pressure`
/// - Provoked actors or guards encountering a bountied criminal react immediately
/// - Low confidence combined with low HP ratio yields [`HostilityVerdict::Flee`]
///
/// [documented: CS Wiki Oblivion:Aggression; UESP Oblivion:Disposition].
#[allow(clippy::too_many_arguments)]
pub fn evaluate_hostility(
    actor_ai: &AiData,
    actor_factions: &[FactionDef],
    target_factions: &[FormId],
    disposition: i32,
    player_bounty: i32,
    is_guard: bool,
    provoked: bool,
    current_hp_ratio: f32,
) -> HostilityVerdict {
    let mut best_faction_mod: i32 = 0;
    let mut saw_relation = false;
    for fac in actor_factions {
        for rel in &fac.reactions {
            if target_factions.contains(&rel.target_faction)
                && (!saw_relation || rel.modifier < best_faction_mod)
            {
                best_faction_mod = rel.modifier;
                saw_relation = true;
            }
        }
    }

    let wants_fight = provoked
        || (is_guard && player_bounty >= I_CRIME_GOLD_ATTACK_MIN)
        || (saw_relation && best_faction_mod <= -25)
        || i32::from(actor_ai.aggression) > disposition.clamp(0, 100) + 5;

    if !wants_fight {
        // Guard against negative aggression thresholds: high disposition or allied faction -> Friendly.
        if (saw_relation && best_faction_mod >= 25) || disposition >= 65 {
            return HostilityVerdict::Friendly;
        }
        return HostilityVerdict::Neutral;
    }

    // Confidence check: cowardly actors flee when injured or at 0 confidence [documented: CS Wiki].
    let hp = if current_hp_ratio.is_finite() {
        current_hp_ratio.clamp(0.0, 1.0)
    } else {
        1.0
    };
    let flee_threshold = (1.0 - f32::from(actor_ai.confidence.min(100)) / 100.0).clamp(0.0, 1.0);
    if actor_ai.confidence == 0 || (actor_ai.confidence < 100 && hp < flee_threshold) {
        return HostilityVerdict::Flee;
    }

    HostilityVerdict::Hostile
}

/// Essential NPC knockout state (never dies; recovers after unconscious timer).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum EssentialNpcState {
    Conscious,
    Unconscious { remaining_secs: f32 },
}

/// Applies damage to an essential NPC. When `hp - damage <= 0.0`, clamps HP to `1.0` and
/// transitions to [`EssentialNpcState::Unconscious`] for `knockout_secs`
/// [documented: UESP Oblivion:Essential_NPCs].
pub fn damage_essential_npc(
    state: &mut EssentialNpcState,
    current_hp: f32,
    damage: f32,
    knockout_secs: f32,
) -> f32 {
    if damage <= 0.0 {
        return current_hp;
    }
    let next_hp = current_hp - damage;
    if next_hp <= 0.0 {
        *state = EssentialNpcState::Unconscious {
            remaining_secs: knockout_secs.max(1.0),
        };
        1.0
    } else {
        next_hp
    }
}

/// Advances an essential NPC's unconscious countdown; returns `true` on the tick they wake up.
pub fn tick_essential_knockout(state: &mut EssentialNpcState, dt_secs: f32) -> bool {
    if dt_secs <= 0.0 {
        return false;
    }
    match state {
        EssentialNpcState::Conscious => false,
        EssentialNpcState::Unconscious { remaining_secs } => {
            *remaining_secs -= dt_secs;
            if *remaining_secs <= 0.0 {
                *state = EssentialNpcState::Conscious;
                true
            } else {
                false
            }
        }
    }
}

/// Escort / follower AI transition state across load doors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum EscortFollowerState {
    Following,
    Waiting,
    FollowingThroughDoor { target_cell: u32 },
}

/// Updates an escort/follower when the player traverses a load door.
/// Waiting followers stay behind; following actors transition to
/// [`EscortFollowerState::FollowingThroughDoor`] and snap to `new_cell` once arrived [design].
pub fn update_escort_across_door(
    state: &mut EscortFollowerState,
    player_cell: u32,
    follower_cell: u32,
    arrived: bool,
) -> bool {
    match *state {
        EscortFollowerState::Waiting => false,
        EscortFollowerState::Following => {
            if player_cell != follower_cell {
                *state = EscortFollowerState::FollowingThroughDoor {
                    target_cell: player_cell,
                };
                true
            } else {
                false
            }
        }
        EscortFollowerState::FollowingThroughDoor { target_cell } => {
            if arrived || follower_cell == target_cell {
                *state = EscortFollowerState::Following;
                true
            } else if player_cell != target_cell {
                *state = EscortFollowerState::FollowingThroughDoor {
                    target_cell: player_cell,
                };
                true
            } else {
                false
            }
        }
    }
}

/// Cooldown-based Radiant NPC-to-NPC ambient chatter scheduler [design].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChatterScheduler {
    pub cooldown_secs: f32,
    elapsed_since_last: f32,
    last_topic_index: Option<usize>,
}

impl ChatterScheduler {
    pub fn new(cooldown_secs: f32) -> Self {
        Self {
            cooldown_secs: cooldown_secs.max(1.0),
            elapsed_since_last: cooldown_secs.max(1.0),
            last_topic_index: None,
        }
    }

    /// Ticks elapsed time and selects a deterministic non-repeating topic when off cooldown.
    pub fn tick<'a>(&mut self, dt_secs: f32, topics: &'a [&'a str], seed: u64) -> Option<&'a str> {
        if dt_secs > 0.0 {
            self.elapsed_since_last += dt_secs;
        }
        if topics.is_empty() || self.elapsed_since_last < self.cooldown_secs {
            return None;
        }
        self.elapsed_since_last = 0.0;
        let mut rng = seed ^ (self.last_topic_index.unwrap_or(0) as u64).wrapping_mul(31);
        let mut idx = (splitmix64(&mut rng) as usize) % topics.len();
        if topics.len() > 1 && self.last_topic_index == Some(idx) {
            idx = (idx + 1) % topics.len();
        }
        self.last_topic_index = Some(idx);
        topics.get(idx).copied()
    }
}

/// Oblivion shop opening hours and trespassing rule (default `8:00..=20:00`)
/// [documented: UESP Oblivion:Merchants].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ShopHours {
    pub open_hour: f32,
    pub close_hour: f32,
}

impl Default for ShopHours {
    fn default() -> Self {
        Self {
            open_hour: 8.0,
            close_hour: 20.0,
        }
    }
}

impl ShopHours {
    pub fn is_open(&self, hour: f32) -> bool {
        let h = hour.rem_euclid(24.0);
        if self.open_hour <= self.close_hour {
            h >= self.open_hour && h <= self.close_hour
        } else {
            // Overnight business (e.g., taverns open 18:00..=04:00).
            h >= self.open_hour || h <= self.close_hour
        }
    }

    pub fn is_trespassing(&self, hour: f32, inside_shop: bool, has_permission: bool) -> bool {
        inside_shop && !has_permission && !self.is_open(hour)
    }
}

// ============================================================================
// 4. 21-Skill Use-Based XP, Level-Up Lore Quotes & All 84 Mastery Perks
// ============================================================================

/// Use-based XP triggers covering all 21 Oblivion skills.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SkillUseEvent {
    BladeHit,
    BluntHit,
    HandToHandHit,
    BowHit,
    BlockSuccess,
    HeavyArmorHit,
    LightArmorHit,
    ArmorerRepair,
    AthleticsRunTick,
    AthleticsSwimTick,
    AcrobaticsJump,
    AcrobaticsFall,
    DestructionHit,
    RestorationCast,
    AlterationCast,
    ConjurationCast,
    IllusionCast,
    MysticismCast,
    AlchemyCraft,
    AlchemyEatIngredient,
    MercantileTrade,
    SecurityPickSuccess,
    SecurityAutoAttempt,
    SecurityBreak,
    SneakAvoidTick,
    SneakPickpocket,
    SpeechcraftPersuade,
}

/// Maps each [`SkillUseEvent`] to `(OblivionSkill, base_xp)`
/// [documented: UESP Oblivion:Increasing_Skills].
pub const fn skill_use_xp(event: SkillUseEvent) -> (OblivionSkill, f32) {
    match event {
        SkillUseEvent::BladeHit => (OblivionSkill::Blade, 0.5),
        SkillUseEvent::BluntHit => (OblivionSkill::Blunt, 0.5),
        SkillUseEvent::HandToHandHit => (OblivionSkill::HandToHand, 0.6),
        SkillUseEvent::BowHit => (OblivionSkill::Marksman, 0.8),
        SkillUseEvent::BlockSuccess => (OblivionSkill::Block, 1.25),
        SkillUseEvent::HeavyArmorHit => (OblivionSkill::HeavyArmor, 1.25),
        SkillUseEvent::LightArmorHit => (OblivionSkill::LightArmor, 1.5),
        SkillUseEvent::ArmorerRepair => (OblivionSkill::Armorer, 1.5),
        SkillUseEvent::AthleticsRunTick => (OblivionSkill::Athletics, 0.03),
        SkillUseEvent::AthleticsSwimTick => (OblivionSkill::Athletics, 0.04),
        SkillUseEvent::AcrobaticsJump => (OblivionSkill::Acrobatics, 0.3),
        SkillUseEvent::AcrobaticsFall => (OblivionSkill::Acrobatics, 3.0),
        SkillUseEvent::DestructionHit => (OblivionSkill::Destruction, 1.2),
        SkillUseEvent::RestorationCast => (OblivionSkill::Restoration, 0.6),
        SkillUseEvent::AlterationCast => (OblivionSkill::Alteration, 4.0),
        SkillUseEvent::ConjurationCast => (OblivionSkill::Conjuration, 6.0),
        SkillUseEvent::IllusionCast => (OblivionSkill::Illusion, 3.0),
        SkillUseEvent::MysticismCast => (OblivionSkill::Mysticism, 3.0),
        SkillUseEvent::AlchemyCraft => (OblivionSkill::Alchemy, 5.0),
        SkillUseEvent::AlchemyEatIngredient => (OblivionSkill::Alchemy, 0.5),
        SkillUseEvent::MercantileTrade => (OblivionSkill::Mercantile, 0.4),
        SkillUseEvent::SecurityPickSuccess => (OblivionSkill::Security, 1.5),
        SkillUseEvent::SecurityAutoAttempt => (OblivionSkill::Security, 1.5),
        SkillUseEvent::SecurityBreak => (OblivionSkill::Security, 0.0),
        SkillUseEvent::SneakAvoidTick => (OblivionSkill::Sneak, 0.75),
        SkillUseEvent::SneakPickpocket => (OblivionSkill::Sneak, 2.0),
        SkillUseEvent::SpeechcraftPersuade => (OblivionSkill::Speechcraft, 2.4),
    }
}

/// Exact UESP skill XP curve required to advance from `skill_level` to `skill_level + 1`:
/// `FSkillUseMinor * (FSkillUseFactor * level) ^ FSkillUseExp * class_mult`
/// `= 1.25 * (0.35 * level) ^ 1.5 * class_mult ≈ 0.25883 * level^1.5 * class_mult`
/// (`1.00` Minor/Non-Spec, `0.75` Minor/Spec, `0.60` Major/Non-Spec, `0.45` Major/Spec)
/// [documented: UESP Oblivion:Increasing_Skills].
pub fn uesp_required_skill_xp(skill_level: u8, is_major: bool, is_specialized: bool) -> f32 {
    let lvl = f32::from(skill_level.max(1));
    let base = F_SKILL_USE_MINOR * (F_SKILL_USE_FACTOR * lvl).powf(F_SKILL_USE_EXP);
    let major_mult = if is_major { 0.60 } else { 1.00 };
    let spec_mult = if is_specialized { 0.75 } else { 1.00 };
    base * major_mult * spec_mult
}

/// Adds `amount` XP to `skill` on `state` using the exact UESP `0.25883 * level^1.5` curve,
/// rolling surplus XP forward across levels. Returns skill levels gained.
pub fn add_skill_xp_uesp(state: &mut OblivionCharacterState, skill: OblivionSkill, amount: f32) -> u8 {
    if !amount.is_finite() || amount <= 0.0 {
        return 0;
    }
    let idx = skill.index();
    if state.skills[idx] >= BASE_SKILL_MAX {
        state.skill_xp[idx] = 0.0;
        return 0;
    }
    let is_major = state.is_major_skill(skill);
    let is_spec = state.is_specialized_skill(skill);
    let gov_idx = skill.governing_attribute().index();
    let mut gained = 0u8;

    state.skill_xp[idx] += amount;
    while state.skills[idx] < BASE_SKILL_MAX {
        let needed = uesp_required_skill_xp(state.skills[idx], is_major, is_spec);
        let eps = 1e-5 * needed.max(1.0);
        if state.skill_xp[idx] + eps < needed {
            break;
        }
        state.skill_xp[idx] = (state.skill_xp[idx] - needed).max(0.0);
        state.skills[idx] = state.skills[idx].saturating_add(1);
        gained = gained.saturating_add(1);
        state.level_attr_skill_ups[gov_idx] = state.level_attr_skill_ups[gov_idx].saturating_add(1);
        if is_major {
            state.major_skill_ups_since_level = state.major_skill_ups_since_level.saturating_add(1);
        }
    }
    if state.skills[idx] >= BASE_SKILL_MAX {
        state.skill_xp[idx] = 0.0;
    }
    gained
}

/// Applies one use-based skill XP event to `state` using the exact UESP curve,
/// returning `(skill, levels_gained)`.
pub fn apply_skill_use_event(
    state: &mut OblivionCharacterState,
    event: SkillUseEvent,
) -> (OblivionSkill, u8) {
    let (skill, xp) = skill_use_xp(event);
    let gained = add_skill_xp_uesp(state, skill, xp);
    (skill, gained)
}


/// Effective skill value accounting for Oblivion's Luck modifier (`0.4 * (Luck - 50)`)
/// and the 3 Luck-exempt, over-100-scaling skills (Acrobatics, Athletics, Speechcraft)
/// [documented: UESP Oblivion:Luck].
pub fn effective_skill_with_luck(
    skill: OblivionSkill,
    base_skill: u8,
    luck: u8,
    fortify_delta: i32,
) -> f32 {
    let raw = i32::from(base_skill) + fortify_delta;
    match skill {
        OblivionSkill::Acrobatics | OblivionSkill::Athletics | OblivionSkill::Speechcraft => {
            (raw as f32).clamp(0.0, 255.0)
        }
        _ => {
            let luck_bonus = F_ACTOR_LUCK_SKILL_MULT * (i32::from(luck) + I_ACTOR_LUCK_SKILL_BASE) as f32;
            (raw as f32 + luck_bonus).clamp(0.0, 100.0)
        }
    }
}

/// Returns `true` when Master Armorer (unbreakable hammers) is unlocked — the sole
/// mastery perk in Oblivion that unlocks via Fortify Armorer or Luck reaching 100
/// [documented: UESP Oblivion:Luck; Oblivion:Armorer].
pub fn armorer_master_unlocked(base_armorer: u8, luck: u8, fortify_delta: i32) -> bool {
    effective_skill_with_luck(OblivionSkill::Armorer, base_armorer, luck, fortify_delta) >= 100.0
}

/// Non-retroactive Health gained on level-up: `floor(Endurance_AfterLevelUp / 10)`
/// [documented: UESP Oblivion:Health; Oblivion:Endurance].
pub const fn non_retroactive_level_up_health_gain(endurance_after_level_up: u8) -> f32 {
    (endurance_after_level_up / 10) as f32
}

/// Computes Oblivion Max Health from live `BaseHealth = Endurance * 2` plus non-retroactive
/// accumulated `floor(Endurance / 10)` level-up gains [documented: UESP Oblivion:Health].
pub fn compute_oblivion_max_health(base_endurance_now: u8, cumulative_level_hp_gains: f32) -> f32 {
    let gains = if cumulative_level_hp_gains.is_finite() {
        cumulative_level_hp_gains.max(0.0)
    } else {
        0.0
    };
    f32::from(base_endurance_now) * 2.0 + gains
}

/// NPC `Drain Endurance` / `Damage Endurance` exemption: never reduces NPC health
/// [documented: UESP Oblivion:Endurance].
pub const fn npc_drain_endurance_health_delta(_endurance_delta: i32) -> f32 {
    0.0
}

/// Athletics Mastery running Fatigue regeneration per second:
/// Novice `2/s`, Apprentice `4/s` (`-25%` drain), Journeyman `6/s` (`-50%`),
/// Expert `8/s` (`-75%`), Master `10/s` (`0` drain)
/// [documented: UESP Oblivion:Athletics; Oblivion:Fatigue].
pub const fn athletics_running_fatigue_regen(athletics: u8) -> f32 {
    match MasteryTier::from_skill_level(athletics) {
        MasteryTier::Novice => 2.0,
        MasteryTier::Apprentice => 4.0,
        MasteryTier::Journeyman => 6.0,
        MasteryTier::Expert => 8.0,
        MasteryTier::Master => CONSTANT_FATIGUE_REGEN_PER_SEC,
    }
}

/// Advances Original 2006 Oblivion player vitals by `dt_secs`:
/// - **Health:** `0.0/s` passive player regen (`GAP-19` — never auto-heals!)
/// - **Magicka:** `0.0/s` when `stunted_magicka`, else `0.01 * (0.75 + 0.02 * Willpower) * MaxMagicka`
/// - **Fatigue:** constant `10.0/s` standing/walking; Athletics mastery `2/4/6/8/10/s` while running
///
/// [documented: UESP Oblivion:Health; Oblivion:Magicka; Oblivion:Fatigue; Oblivion:Athletics].
pub fn tick_oblivion_vitals(
    state: &mut OblivionCharacterState,
    dt_secs: f32,
    running: bool,
    stunted_magicka: bool,
) {
    if !dt_secs.is_finite() || dt_secs <= 0.0 {
        return;
    }
    // Zero passive HP regen (clamps to [0, max_health] only).
    state.health = (state.health + NATURAL_PLAYER_HEALTH_REGEN_PER_SEC * dt_secs)
        .clamp(0.0, state.max_health.max(0.0));

    let max_m = state.max_magicka();
    if !stunted_magicka && max_m > 0.0 {
        let willpower = f32::from(state.attribute(OblivionAttribute::Willpower));
        let m_rate = 0.01 * (0.75 + 0.02 * willpower) * max_m;
        state.magicka = (state.magicka + m_rate * dt_secs).clamp(0.0, max_m);
    } else {
        state.magicka = state.magicka.clamp(0.0, max_m);
    }

    let max_f = state.max_fatigue();
    let f_rate = if running {
        athletics_running_fatigue_regen(state.skill(OblivionSkill::Athletics))
    } else {
        CONSTANT_FATIGUE_REGEN_PER_SEC
    };
    state.fatigue = (state.fatigue + f_rate * dt_secs).clamp(0.0, max_f);
}

/// Single-owner monotonic-clock wrapper around [`tick_oblivion_vitals`] so overlapping
/// simulation systems cannot double-regenerate Magicka or Fatigue on the same timestamp (`P1-13`).
/// Returns the actual elapsed `dt_secs` applied (`0.0` when skipped).
pub fn tick_oblivion_vitals_guarded(
    state: &mut OblivionCharacterState,
    last_tick_secs: &mut Option<f64>,
    now_secs: f64,
    running: bool,
    stunted_magicka: bool,
) -> f32 {
    if !now_secs.is_finite() {
        return 0.0;
    }
    let Some(prev) = *last_tick_secs else {
        *last_tick_secs = Some(now_secs);
        return 0.0;
    };
    let dt = now_secs - prev;
    if !dt.is_finite() || dt <= 0.0 {
        return 0.0;
    }
    *last_tick_secs = Some(now_secs);
    let dt_f32 = dt as f32;
    tick_oblivion_vitals(state, dt_f32, running, stunted_magicka);
    dt_f32
}

/// Effective worn weight contributing to movement slowdown after Armor mastery perks:
/// - Light Armor Expert (`75+`): Light Armor contributes `0%` worn weight
/// - Heavy Armor Expert (`75..100`): Heavy Armor contributes `50%` worn weight
/// - Heavy Armor Master (`100`): Heavy Armor contributes `0%` worn weight
///
/// [documented: UESP Oblivion:Light_Armor; Oblivion:Heavy_Armor; Oblivion:Movement_Formulas].
pub fn effective_worn_weight(
    worn_light_weight: f32,
    worn_heavy_weight: f32,
    worn_other_weight: f32,
    light_armor_skill: u8,
    heavy_armor_skill: u8,
) -> f32 {
    let light = if worn_light_weight.is_finite() { worn_light_weight.max(0.0) } else { 0.0 };
    let heavy = if worn_heavy_weight.is_finite() { worn_heavy_weight.max(0.0) } else { 0.0 };
    let other = if worn_other_weight.is_finite() { worn_other_weight.max(0.0) } else { 0.0 };
    let light_mult = if light_armor_skill >= 75 { 0.0 } else { 1.0 };
    let heavy_mult = if heavy_armor_skill >= 100 {
        0.0
    } else if heavy_armor_skill >= 75 {
        0.5
    } else {
        1.0
    };
    light * light_mult + heavy * heavy_mult + other
}

/// Racial movement-speed height multiplier across all 10 playable Oblivion races
/// [documented: UESP Oblivion:Races].
pub fn race_height_multiplier(race_name: &str, female: bool) -> f32 {
    match race_name.to_ascii_lowercase().as_str() {
        "highelf" | "high elf" | "altmer" => 1.10,
        "nord" | "orc" | "orsimer" => 1.06,
        "argonian" | "redguard" => if female { 1.00 } else { 1.03 },
        "breton" | "khajiit" => if female { 0.95 } else { 1.00 },
        "woodelf" | "wood elf" | "bosmer" => if female { 1.00 } else { 0.90 },
        _ => 1.00, // Imperial, Dark Elf, fallback
    }
}

/// Inputs for Oblivion's exact `WornWeight` + `RaceHeight` movement speed formula (`GAP-09`)
/// [documented: UESP Oblivion:Movement_Formulas].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct OblivionMovementInputs {
    pub speed: f32,
    pub athletics: f32,
    pub strength: f32,
    pub carry_weight: f32,
    pub worn_light_weight: f32,
    pub worn_heavy_weight: f32,
    pub worn_other_weight: f32,
    pub light_armor_skill: u8,
    pub heavy_armor_skill: u8,
    pub weapon_drawn: bool,
    pub sneaking: bool,
    pub running: bool,
    pub swimming: bool,
    pub race_height: f32,
}

impl Default for OblivionMovementInputs {
    fn default() -> Self {
        Self {
            speed: 40.0,
            athletics: 25.0,
            strength: 40.0,
            carry_weight: 0.0,
            worn_light_weight: 0.0,
            worn_heavy_weight: 0.0,
            worn_other_weight: 0.0,
            light_armor_skill: 5,
            heavy_armor_skill: 5,
            weapon_drawn: false,
            sneaking: false,
            running: true,
            swimming: false,
            race_height: 1.0,
        }
    }
}

/// Computes exact Oblivion movement speed (`GAP-09`):
/// - Carry weight `<= Strength * 5` causes **0% slowdown**; `> Strength * 5` **instantly roots** (`0.0`).
/// - Only equipped `WornWeight` (capped at `150`, after Armor mastery perks) slows movement.
/// - Sheathing weapons grants `1.1×` speed; `RaceHeight` multiplies final speed directly.
///
/// [documented: UESP Oblivion:Movement_Formulas].
pub fn compute_oblivion_movement_speed(inputs: &OblivionMovementInputs) -> f32 {
    let strength = if inputs.strength.is_finite() { inputs.strength.max(0.0) } else { 40.0 };
    let carry = if inputs.carry_weight.is_finite() { inputs.carry_weight.max(0.0) } else { 0.0 };
    let max_encum = strength * 5.0;
    if carry > max_encum {
        return 0.0;
    }
    let speed = if inputs.speed.is_finite() { inputs.speed.max(0.0) } else { 40.0 };
    let athletics = if inputs.athletics.is_finite() { inputs.athletics.clamp(0.0, 255.0) } else { 0.0 };
    let worn = effective_worn_weight(
        inputs.worn_light_weight,
        inputs.worn_heavy_weight,
        inputs.worn_other_weight,
        inputs.light_armor_skill,
        inputs.heavy_armor_skill,
    )
    .min(150.0);

    let base_speed = 90.0 + 40.0 * (speed / 100.0);
    let worn_factor = if inputs.weapon_drawn { 0.4 } else { 0.3 };
    let encum_mult = (1.0 - worn_factor * (worn / 150.0)).max(0.1);
    let weapon_mult = if inputs.weapon_drawn { 1.0 } else { 1.1 };
    let sneak_mult = if inputs.sneaking { 0.6 } else { 1.0 };
    let move_type_mult = match (inputs.swimming, inputs.running) {
        (true, true) => 0.5 + 0.1 * (athletics / 100.0),
        (true, false) => 0.5 + 0.02 * (athletics / 100.0),
        (false, true) => 3.0 + (athletics / 100.0),
        (false, false) => 1.0,
    };
    let race_height = if inputs.race_height.is_finite() {
        inputs.race_height.clamp(0.5, 2.0)
    } else {
        1.0
    };
    (base_speed * encum_mult * weapon_mult * sneak_mult * move_type_mult * race_height).max(0.0)
}

/// Computes canonical Oblivion `(walk, run)` speeds in game units/second using live
/// `OblivionGmstTable` movement GMSTs (`fMoveCharWalkMin = 90`, `fMoveCharWalkMax = 130`,
/// `fMoveNoWeaponMult = 1.1`, `fMoveEncumEffect = 0.4`, `fMoveEncumEffectNoWea = 0.3`,
/// `fMoveWeightMax = 150`, `fMoveRunMult = 3.0`, `fMoveRunAthleticsMult = 1.0`)
/// [documented: UESP CS Movement Game Settings].
pub fn compute_oblivion_walk_run_speeds(
    inputs: &OblivionMovementInputs,
    gmst: &crate::gmst::OblivionGmstTable,
) -> (f32, f32) {
    let encum_mult_per_str = gmst.float_or("fActorStrengthEncumbranceMult", 5.0).max(0.0);
    let max_encum = (inputs.strength.max(0.0) * encum_mult_per_str).max(0.0);
    let carry = if inputs.carry_weight.is_finite() {
        inputs.carry_weight.max(0.0)
    } else {
        0.0
    };
    if carry > max_encum + 1e-4 {
        return (0.0, 0.0);
    }
    let speed = if inputs.speed.is_finite() { inputs.speed.max(0.0) } else { 40.0 };
    let athletics = if inputs.athletics.is_finite() {
        inputs.athletics.clamp(0.0, 255.0)
    } else {
        5.0
    };
    let walk_min = gmst.float_or("fMoveCharWalkMin", 90.0);
    let walk_max = gmst.float_or("fMoveCharWalkMax", 130.0);
    let weight_min = gmst.float_or("fMoveWeightMin", 0.0);
    let weight_max = gmst.float_or("fMoveWeightMax", 150.0).max(1.0);
    let encum_effect = if inputs.weapon_drawn {
        gmst.float_or("fMoveEncumEffect", 0.4)
    } else {
        gmst.float_or("fMoveEncumEffectNoWea", 0.3)
    };
    let weapon_mult = if inputs.weapon_drawn {
        1.0
    } else {
        gmst.float_or("fMoveNoWeaponMult", 1.1)
    };
    let run_mult = gmst.float_or("fMoveRunMult", 3.0);
    let run_ath_mult = gmst.float_or("fMoveRunAthleticsMult", 1.0);
    let worn = effective_worn_weight(
        inputs.worn_light_weight,
        inputs.worn_heavy_weight,
        inputs.worn_other_weight,
        inputs.light_armor_skill,
        inputs.heavy_armor_skill,
    )
    .clamp(0.0, weight_max);
    let base_walk = walk_min + (walk_max - walk_min) * (speed / 100.0);
    let encum_span = (weight_max - weight_min).max(1.0);
    let encum_mult = (1.0 - encum_effect * ((weight_min + worn) / encum_span)).max(0.1);
    let race_height = if inputs.race_height.is_finite() {
        inputs.race_height.clamp(0.5, 2.0)
    } else {
        1.0
    };
    let walk = (base_walk * encum_mult * weapon_mult * race_height).max(1.0);
    let run = (walk * (run_mult + run_ath_mult * (athletics / 100.0))).max(walk);
    (walk, run)
}

/// Authentic Oblivion level-up reflection quotes for levels `2..=20` and `21+`
/// [documented: UESP Oblivion:Leveling].
pub const fn level_up_lore_quote(new_level: u32) -> &'static str {
    match new_level {
        0 | 1 => "Your journey in Cyrodiil begins.",
        2 => "You realize that all your life you have been coasting along as if you were in a dream. Suddenly, facing the trials of the last few days, you have come alive.",
        3 => "You realize that you are catching on to the secret of success. It's just a matter of concentration.",
        4 => "It's all suddenly obvious to you. You just have to concentrate. All the energy and time you've wasted -- it's a sin. But without the experience you've gained, taking risks, taking responsibility for failure, how could you have understood?",
        5 => "Everything you do is just a bit easier, more instinctive, more satisfying. It is as though you had suddenly developed keen senses and instincts.",
        6 => "You sense yourself more aware, more open to new ideas. You've learned a lot about Cyrodiil. It's hard to believe how ignorant you were -- but now you have so much more to learn.",
        7 => "You resolve to continue pushing yourself. Perhaps there's more to you than you thought.",
        8 => "The secret does seem to be hard work, yes, but it's also a kind of blind passion, an inspiration.",
        9 => "So that's how it works. You plod along, putting one foot before the other, look up, and suddenly, there you are. Right where you wanted to be all along.",
        10 => "You woke today with a new sense of purpose. You're no longer afraid of failure. Failure is just an opportunity to learn something new.",
        11 => "Being smart doesn't hurt. And a little luck now and then is nice. But the key is patience and hard work. And when it pays off, it's SWEET!",
        12 => "You can't believe how easy it is. You just have to go -- a little crazy. And then, suddenly, it all makes sense, and everything you do turns to gold.",
        13 => "It's the most amazing thing. Yesterday it was hard, and today it is easy. Just a good night's sleep, and yesterday's mysteries are today's masteries.",
        14 => "Today you wake up, full of energy and ideas, and you know, somehow, that overnight everything has changed. What a difference a day makes.",
        15 => "Today you suddenly realized the life you've been living, the punishment your body has taken -- there are limits to what the body can do, and perhaps you have reached them. You've wondered if it's time to slow down, take it easy. But you're not ready to give up yet.",
        16 => "You've been trying too hard, thinking too much. Relax. Trust your instincts. Just be yourself. Do the little things, and the big things take care of themselves.",
        17 => "Life isn't over. You can still get smarter, or cleverer, or more experienced, or meaner -- but your body and soul just aren't going to get any younger.",
        18 => "The challenge now is to stay at the peak as long as you can. You may be as strong today as any mortal who has ever walked the earth, but there's always someone younger, a new challenger.",
        19 => "You're really good. Maybe the best. And that's why it's so hard to get better. But you just keep trying, because that's the way you are.",
        20 => "You'll never be better than you are today. If you are lucky, by superhuman effort, you can avoid slipping backwards for a while. But sooner or later, you're going to lose a step, or drop a beat, or miss a detail -- and you'll be gone forever.",
        _ => "The results of hard work and dedication always look like luck to saps. But you know you've earned every ounce of your success.",
    }
}

/// Errors produced by [`SleepLevelUpSession`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SleepLevelUpError {
    NotABed,
    EnemiesNearby,
    InvalidHours,
    NotReadyToLevelUp { current: u32, needed: u32 },
    DuplicateAttribute(OblivionAttribute),
}

/// Bed -> Sleep -> Level-Up flow tracking readiness, quote, and 3-attribute selection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SleepLevelUpSession {
    pub hours_slept: u32,
    pub ready_to_level_up: bool,
    pub pending_new_level: u32,
    #[serde(skip_deserializing, default)]
    pub quote: &'static str,
    pub attribute_multipliers: [u8; 8],
}

impl SleepLevelUpSession {
    /// Begins a sleep attempt at a bed and checks level-up eligibility.
    pub fn begin_sleep(
        state: &mut OblivionCharacterState,
        is_bed: bool,
        enemies_nearby: bool,
        hours: u32,
    ) -> Result<Self, SleepLevelUpError> {
        if !is_bed {
            return Err(SleepLevelUpError::NotABed);
        }
        if enemies_nearby {
            return Err(SleepLevelUpError::EnemiesNearby);
        }
        if hours == 0 {
            return Err(SleepLevelUpError::InvalidHours);
        }
        // Full pool recovery on bed sleep [documented: UESP Oblivion:Sleeping].
        state.health = state.max_health;
        state.magicka = state.max_magicka();
        state.fatigue = state.max_fatigue();

        let ready = state.can_level_up();
        let pending_new_level = if ready {
            state.level.saturating_add(1)
        } else {
            state.level
        };
        let quote = if ready {
            level_up_lore_quote(pending_new_level)
        } else {
            ""
        };
        Ok(Self {
            hours_slept: hours,
            ready_to_level_up: ready,
            pending_new_level,
            quote,
            attribute_multipliers: state.attribute_multipliers(),
        })
    }

    /// Commits the player's 3 distinct attribute selections using
    /// [`OblivionCharacterState::apply_level_up`], enforcing Oblivion's exact non-retroactive
    /// `floor(Endurance_AfterLevelUp / 10)` level-up HP gain plus `EnduranceIncrease * 2`
    /// BaseHealth recalc (`GAP-19`) [documented: UESP Oblivion:Health].
    pub fn commit(
        &self,
        state: &mut OblivionCharacterState,
        chosen: [OblivionAttribute; 3],
    ) -> Result<u32, SleepLevelUpError> {
        if !self.ready_to_level_up || !state.can_level_up() {
            return Err(SleepLevelUpError::NotReadyToLevelUp {
                current: state.major_skill_ups_since_level,
                needed: MAJOR_SKILL_UPS_PER_LEVEL,
            });
        }
        let end_before = state.attribute(OblivionAttribute::Endurance);
        let max_hp_before = state.max_health;
        let hp_before = state.health;
        match state.apply_level_up(chosen) {
            Ok(res) => {
                let end_after = state.attribute(OblivionAttribute::Endurance);
                let end_delta = end_after.saturating_sub(end_before);
                let exact_gain = non_retroactive_level_up_health_gain(end_after)
                    + f32::from(end_delta) * 2.0;
                state.max_health = max_hp_before + exact_gain;
                state.health = (hp_before + exact_gain).clamp(0.0, state.max_health);
                Ok(res.new_level)
            }
            Err(crate::rpg::LevelUpError::NotReady { major_skill_ups }) => {
                Err(SleepLevelUpError::NotReadyToLevelUp {
                    current: major_skill_ups,
                    needed: MAJOR_SKILL_UPS_PER_LEVEL,
                })
            }
            Err(crate::rpg::LevelUpError::DuplicateAttribute(attr)) => {
                Err(SleepLevelUpError::DuplicateAttribute(attr))
            }
        }
    }
}

/// One of Oblivion's 84 skill mastery perks (`21 skills * 4 tiers: Apprentice..=Master`)
/// [documented: UESP Oblivion:Skills].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct MasteryPerk {
    pub skill: OblivionSkill,
    pub tier: MasteryTier,
    #[serde(skip_deserializing, default)]
    pub title: &'static str,
    #[serde(skip_deserializing, default)]
    pub summary: &'static str,
    pub effect_mult: f32,
}

/// Complete table of all 84 Oblivion skill mastery perks (21 skills × 4 tiers).
pub const MASTERY_PERKS: [MasteryPerk; 84] = [
    // Armorer (12)
    MasteryPerk { skill: OblivionSkill::Armorer, tier: MasteryTier::Apprentice, title: "Apprentice Armorer", summary: "Repair hammers break half as often.", effect_mult: 0.5 },
    MasteryPerk { skill: OblivionSkill::Armorer, tier: MasteryTier::Journeyman, title: "Journeyman Armorer", summary: "Repair magical weapons and armor.", effect_mult: 1.0 },
    MasteryPerk { skill: OblivionSkill::Armorer, tier: MasteryTier::Expert, title: "Expert Armorer", summary: "Repair gear up to 125% durability.", effect_mult: 1.25 },
    MasteryPerk { skill: OblivionSkill::Armorer, tier: MasteryTier::Master, title: "Master Armorer", summary: "Repair hammers never break.", effect_mult: 0.0 },
    // Athletics (13)
    MasteryPerk { skill: OblivionSkill::Athletics, tier: MasteryTier::Apprentice, title: "Apprentice Athletics", summary: "Fatigue regenerates 25% faster while running.", effect_mult: 1.25 },
    MasteryPerk { skill: OblivionSkill::Athletics, tier: MasteryTier::Journeyman, title: "Journeyman Athletics", summary: "Fatigue regenerates 50% faster while running.", effect_mult: 1.5 },
    MasteryPerk { skill: OblivionSkill::Athletics, tier: MasteryTier::Expert, title: "Expert Athletics", summary: "Fatigue regenerates 75% faster while running.", effect_mult: 1.75 },
    MasteryPerk { skill: OblivionSkill::Athletics, tier: MasteryTier::Master, title: "Master Athletics", summary: "Running drains no Fatigue.", effect_mult: 0.0 },
    // Blade (14)
    MasteryPerk { skill: OblivionSkill::Blade, tier: MasteryTier::Apprentice, title: "Apprentice Blade", summary: "Standing power attack unlocked.", effect_mult: 2.5 },
    MasteryPerk { skill: OblivionSkill::Blade, tier: MasteryTier::Journeyman, title: "Journeyman Blade", summary: "Directional disarming power attacks unlocked.", effect_mult: 3.0 },
    MasteryPerk { skill: OblivionSkill::Blade, tier: MasteryTier::Expert, title: "Expert Blade", summary: "Knockdown backward power attack unlocked.", effect_mult: 3.0 },
    MasteryPerk { skill: OblivionSkill::Blade, tier: MasteryTier::Master, title: "Master Blade", summary: "Paralyzing power attack unlocked.", effect_mult: 3.5 },
    // Block (15)
    MasteryPerk { skill: OblivionSkill::Block, tier: MasteryTier::Apprentice, title: "Apprentice Block", summary: "Blocking drains no Fatigue.", effect_mult: 0.0 },
    MasteryPerk { skill: OblivionSkill::Block, tier: MasteryTier::Journeyman, title: "Journeyman Block", summary: "Shield/weapon suffers no damage while blocking.", effect_mult: 0.0 },
    MasteryPerk { skill: OblivionSkill::Block, tier: MasteryTier::Expert, title: "Expert Block", summary: "Shield bash counter-attack unlocked.", effect_mult: 1.5 },
    MasteryPerk { skill: OblivionSkill::Block, tier: MasteryTier::Master, title: "Master Block", summary: "Disarm chance when blocking attacks.", effect_mult: 0.25 },
    // Blunt (16)
    MasteryPerk { skill: OblivionSkill::Blunt, tier: MasteryTier::Apprentice, title: "Apprentice Blunt", summary: "Standing power attack unlocked.", effect_mult: 2.5 },
    MasteryPerk { skill: OblivionSkill::Blunt, tier: MasteryTier::Journeyman, title: "Journeyman Blunt", summary: "Directional disarming power attacks unlocked.", effect_mult: 3.0 },
    MasteryPerk { skill: OblivionSkill::Blunt, tier: MasteryTier::Expert, title: "Expert Blunt", summary: "Silence/knockdown power attack unlocked.", effect_mult: 3.0 },
    MasteryPerk { skill: OblivionSkill::Blunt, tier: MasteryTier::Master, title: "Master Blunt", summary: "Paralyzing power attack unlocked.", effect_mult: 3.5 },
    // Hand to Hand (17)
    MasteryPerk { skill: OblivionSkill::HandToHand, tier: MasteryTier::Apprentice, title: "Apprentice Hand to Hand", summary: "Standing power attack unlocked.", effect_mult: 2.5 },
    MasteryPerk { skill: OblivionSkill::HandToHand, tier: MasteryTier::Journeyman, title: "Journeyman Hand to Hand", summary: "Block disarms armed foes and hurts Fatigue.", effect_mult: 1.25 },
    MasteryPerk { skill: OblivionSkill::HandToHand, tier: MasteryTier::Expert, title: "Expert Hand to Hand", summary: "Power attack disarms and staggers.", effect_mult: 3.0 },
    MasteryPerk { skill: OblivionSkill::HandToHand, tier: MasteryTier::Master, title: "Master Hand to Hand", summary: "Paralyzing unarmed power attack unlocked.", effect_mult: 3.5 },
    // Heavy Armor (18)
    MasteryPerk { skill: OblivionSkill::HeavyArmor, tier: MasteryTier::Apprentice, title: "Apprentice Heavy Armor", summary: "Heavy armor degrades slower.", effect_mult: 0.75 },
    MasteryPerk { skill: OblivionSkill::HeavyArmor, tier: MasteryTier::Journeyman, title: "Journeyman Heavy Armor", summary: "Heavy armor degrades at half rate.", effect_mult: 0.5 },
    MasteryPerk { skill: OblivionSkill::HeavyArmor, tier: MasteryTier::Expert, title: "Expert Heavy Armor", summary: "Equipped heavy armor weighs half as much.", effect_mult: 0.5 },
    MasteryPerk { skill: OblivionSkill::HeavyArmor, tier: MasteryTier::Master, title: "Master Heavy Armor", summary: "Equipped heavy armor weighs nothing.", effect_mult: 0.0 },
    // Alchemy (19)
    MasteryPerk { skill: OblivionSkill::Alchemy, tier: MasteryTier::Apprentice, title: "Apprentice Alchemy", summary: "Reveals second ingredient effect.", effect_mult: 2.0 },
    MasteryPerk { skill: OblivionSkill::Alchemy, tier: MasteryTier::Journeyman, title: "Journeyman Alchemy", summary: "Reveals third ingredient effect.", effect_mult: 3.0 },
    MasteryPerk { skill: OblivionSkill::Alchemy, tier: MasteryTier::Expert, title: "Expert Alchemy", summary: "Reveals all four ingredient effects.", effect_mult: 4.0 },
    MasteryPerk { skill: OblivionSkill::Alchemy, tier: MasteryTier::Master, title: "Master Alchemy", summary: "Craft single-ingredient potions.", effect_mult: 1.0 },
    // Alteration (20)
    MasteryPerk { skill: OblivionSkill::Alteration, tier: MasteryTier::Apprentice, title: "Apprentice Alteration", summary: "Cast Apprentice Alteration spells.", effect_mult: 25.0 },
    MasteryPerk { skill: OblivionSkill::Alteration, tier: MasteryTier::Journeyman, title: "Journeyman Alteration", summary: "Cast Journeyman Alteration spells.", effect_mult: 50.0 },
    MasteryPerk { skill: OblivionSkill::Alteration, tier: MasteryTier::Expert, title: "Expert Alteration", summary: "Cast Expert Alteration spells.", effect_mult: 75.0 },
    MasteryPerk { skill: OblivionSkill::Alteration, tier: MasteryTier::Master, title: "Master Alteration", summary: "Cast Master Alteration spells.", effect_mult: 100.0 },
    // Conjuration (21)
    MasteryPerk { skill: OblivionSkill::Conjuration, tier: MasteryTier::Apprentice, title: "Apprentice Conjuration", summary: "Cast Apprentice Conjuration spells.", effect_mult: 25.0 },
    MasteryPerk { skill: OblivionSkill::Conjuration, tier: MasteryTier::Journeyman, title: "Journeyman Conjuration", summary: "Cast Journeyman Conjuration spells.", effect_mult: 50.0 },
    MasteryPerk { skill: OblivionSkill::Conjuration, tier: MasteryTier::Expert, title: "Expert Conjuration", summary: "Cast Expert Conjuration spells.", effect_mult: 75.0 },
    MasteryPerk { skill: OblivionSkill::Conjuration, tier: MasteryTier::Master, title: "Master Conjuration", summary: "Cast Master Conjuration spells.", effect_mult: 100.0 },
    // Destruction (22)
    MasteryPerk { skill: OblivionSkill::Destruction, tier: MasteryTier::Apprentice, title: "Apprentice Destruction", summary: "Cast Apprentice Destruction spells.", effect_mult: 25.0 },
    MasteryPerk { skill: OblivionSkill::Destruction, tier: MasteryTier::Journeyman, title: "Journeyman Destruction", summary: "Cast Journeyman Destruction spells.", effect_mult: 50.0 },
    MasteryPerk { skill: OblivionSkill::Destruction, tier: MasteryTier::Expert, title: "Expert Destruction", summary: "Cast Expert Destruction spells.", effect_mult: 75.0 },
    MasteryPerk { skill: OblivionSkill::Destruction, tier: MasteryTier::Master, title: "Master Destruction", summary: "Cast Master Destruction spells.", effect_mult: 100.0 },
    // Illusion (23)
    MasteryPerk { skill: OblivionSkill::Illusion, tier: MasteryTier::Apprentice, title: "Apprentice Illusion", summary: "Cast Apprentice Illusion spells.", effect_mult: 25.0 },
    MasteryPerk { skill: OblivionSkill::Illusion, tier: MasteryTier::Journeyman, title: "Journeyman Illusion", summary: "Cast Journeyman Illusion spells.", effect_mult: 50.0 },
    MasteryPerk { skill: OblivionSkill::Illusion, tier: MasteryTier::Expert, title: "Expert Illusion", summary: "Cast Expert Illusion spells.", effect_mult: 75.0 },
    MasteryPerk { skill: OblivionSkill::Illusion, tier: MasteryTier::Master, title: "Master Illusion", summary: "Cast Master Illusion spells.", effect_mult: 100.0 },
    // Mysticism (24)
    MasteryPerk { skill: OblivionSkill::Mysticism, tier: MasteryTier::Apprentice, title: "Apprentice Mysticism", summary: "Cast Apprentice Mysticism spells.", effect_mult: 25.0 },
    MasteryPerk { skill: OblivionSkill::Mysticism, tier: MasteryTier::Journeyman, title: "Journeyman Mysticism", summary: "Cast Journeyman Mysticism spells.", effect_mult: 50.0 },
    MasteryPerk { skill: OblivionSkill::Mysticism, tier: MasteryTier::Expert, title: "Expert Mysticism", summary: "Cast Expert Mysticism spells.", effect_mult: 75.0 },
    MasteryPerk { skill: OblivionSkill::Mysticism, tier: MasteryTier::Master, title: "Master Mysticism", summary: "Cast Master Mysticism spells.", effect_mult: 100.0 },
    // Restoration (25)
    MasteryPerk { skill: OblivionSkill::Restoration, tier: MasteryTier::Apprentice, title: "Apprentice Restoration", summary: "Cast Apprentice Restoration spells.", effect_mult: 25.0 },
    MasteryPerk { skill: OblivionSkill::Restoration, tier: MasteryTier::Journeyman, title: "Journeyman Restoration", summary: "Cast Journeyman Restoration spells.", effect_mult: 50.0 },
    MasteryPerk { skill: OblivionSkill::Restoration, tier: MasteryTier::Expert, title: "Expert Restoration", summary: "Cast Expert Restoration spells.", effect_mult: 75.0 },
    MasteryPerk { skill: OblivionSkill::Restoration, tier: MasteryTier::Master, title: "Master Restoration", summary: "Cast Master Restoration spells.", effect_mult: 100.0 },
    // Acrobatics (26) — exact UESP tiers (25 normal mid-air, 50 dodge+power, 75 50% jump fatigue, 100 water jump)
    MasteryPerk { skill: OblivionSkill::Acrobatics, tier: MasteryTier::Apprentice, title: "Apprentice Acrobatics", summary: "Perform normal attacks while jumping or falling.", effect_mult: 1.0 },
    MasteryPerk { skill: OblivionSkill::Acrobatics, tier: MasteryTier::Journeyman, title: "Journeyman Acrobatics", summary: "Dodge roll (Block+Dir+Jump) and mid-air power attacks.", effect_mult: 1.0 },
    MasteryPerk { skill: OblivionSkill::Acrobatics, tier: MasteryTier::Expert, title: "Expert Acrobatics", summary: "50% less Fatigue used when jumping (15 vs 30).", effect_mult: 0.5 },
    MasteryPerk { skill: OblivionSkill::Acrobatics, tier: MasteryTier::Master, title: "Master Acrobatics", summary: "Jump off the surface of water with timing.", effect_mult: 1.0 },
    // Light Armor (27) — exact UESP tiers (25 normal 100% wear, 50 half wear, 75 weightless, 100 +50% AR full set)
    MasteryPerk { skill: OblivionSkill::LightArmor, tier: MasteryTier::Apprentice, title: "Apprentice Light Armor", summary: "Light armor degrades at normal rate (100%).", effect_mult: 1.0 },
    MasteryPerk { skill: OblivionSkill::LightArmor, tier: MasteryTier::Journeyman, title: "Journeyman Light Armor", summary: "Light armor degrades at half rate (50%).", effect_mult: 0.5 },
    MasteryPerk { skill: OblivionSkill::LightArmor, tier: MasteryTier::Expert, title: "Expert Light Armor", summary: "Equipped light armor weighs nothing (0% WornWeight).", effect_mult: 0.0 },
    MasteryPerk { skill: OblivionSkill::LightArmor, tier: MasteryTier::Master, title: "Master Light Armor", summary: "+50% Armor Rating when wearing only Light Armor.", effect_mult: 1.5 },
    // Marksman (28)
    MasteryPerk { skill: OblivionSkill::Marksman, tier: MasteryTier::Apprentice, title: "Apprentice Marksman", summary: "Drawing a bow drains no Fatigue.", effect_mult: 0.0 },
    MasteryPerk { skill: OblivionSkill::Marksman, tier: MasteryTier::Journeyman, title: "Journeyman Marksman", summary: "Zoom view while drawing a bow.", effect_mult: 1.0 },
    MasteryPerk { skill: OblivionSkill::Marksman, tier: MasteryTier::Expert, title: "Expert Marksman", summary: "Chance to knock down targets.", effect_mult: 0.05 },
    MasteryPerk { skill: OblivionSkill::Marksman, tier: MasteryTier::Master, title: "Master Marksman", summary: "Chance to paralyze targets (ignores Resist Paralysis).", effect_mult: 0.05 },
    // Mercantile (29)
    MasteryPerk { skill: OblivionSkill::Mercantile, tier: MasteryTier::Apprentice, title: "Apprentice Mercantile", summary: "Item condition no longer lowers sale price.", effect_mult: 1.0 },
    MasteryPerk { skill: OblivionSkill::Mercantile, tier: MasteryTier::Journeyman, title: "Journeyman Mercantile", summary: "Buy and sell any item with any merchant.", effect_mult: 1.0 },
    MasteryPerk { skill: OblivionSkill::Mercantile, tier: MasteryTier::Expert, title: "Expert Mercantile", summary: "Invest 500 gold into a shop's base limit (+10 disp).", effect_mult: 500.0 },
    MasteryPerk { skill: OblivionSkill::Mercantile, tier: MasteryTier::Master, title: "Master Mercantile", summary: "All shops gain +500 gold and 100/100 buy/sell prices.", effect_mult: 500.0 },
    // Security (30)
    MasteryPerk { skill: OblivionSkill::Security, tier: MasteryTier::Apprentice, title: "Apprentice Security", summary: "1 tumbler stays set when a pick breaks.", effect_mult: 1.0 },
    MasteryPerk { skill: OblivionSkill::Security, tier: MasteryTier::Journeyman, title: "Journeyman Security", summary: "2 tumblers stay set when a pick breaks.", effect_mult: 2.0 },
    MasteryPerk { skill: OblivionSkill::Security, tier: MasteryTier::Expert, title: "Expert Security", summary: "3 tumblers stay set when a pick breaks.", effect_mult: 3.0 },
    MasteryPerk { skill: OblivionSkill::Security, tier: MasteryTier::Master, title: "Master Security", summary: "All set tumblers stay set when a pick breaks.", effect_mult: 5.0 },
    // Sneak (31)
    MasteryPerk { skill: OblivionSkill::Sneak, tier: MasteryTier::Apprentice, title: "Apprentice Sneak", summary: "Sneak attacks deal 6× (1H/H2H) or 3× (bow).", effect_mult: 6.0 },
    MasteryPerk { skill: OblivionSkill::Sneak, tier: MasteryTier::Journeyman, title: "Journeyman Sneak", summary: "Boot weight no longer penalizes stealth.", effect_mult: 0.0 },
    MasteryPerk { skill: OblivionSkill::Sneak, tier: MasteryTier::Expert, title: "Expert Sneak", summary: "Running while sneaking no longer penalizes stealth.", effect_mult: 1.0 },
    MasteryPerk { skill: OblivionSkill::Sneak, tier: MasteryTier::Master, title: "Master Sneak", summary: "Sneak attacks ignore target armor rating.", effect_mult: 1.0 },
    // Speechcraft (32) — exact UESP tiers (25 free rotate, 50 slower decay, 75 hate -100%, 100 half bribes)
    MasteryPerk { skill: OblivionSkill::Speechcraft, tier: MasteryTier::Apprentice, title: "Apprentice Speechcraft", summary: "Rotate persuasion wheel once for free.", effect_mult: 1.0 },
    MasteryPerk { skill: OblivionSkill::Speechcraft, tier: MasteryTier::Journeyman, title: "Journeyman Speechcraft", summary: "Persuasion disposition timer decays 50% slower.", effect_mult: 0.5 },
    MasteryPerk { skill: OblivionSkill::Speechcraft, tier: MasteryTier::Expert, title: "Expert Speechcraft", summary: "Hate-it penalty reduced from -150% to -100%.", effect_mult: 1.0 },
    MasteryPerk { skill: OblivionSkill::Speechcraft, tier: MasteryTier::Master, title: "Master Speechcraft", summary: "Bribes cost half as much gold.", effect_mult: 0.5 },
];

/// Returns the highest unlocked [`MasteryPerk`] for `(skill, level)`, or `None` for Novice (`< 25`).
pub fn mastery_perk(skill: OblivionSkill, level: u8) -> Option<&'static MasteryPerk> {
    let tier = MasteryTier::from_skill_level(level);
    if tier == MasteryTier::Novice {
        return None;
    }
    MASTERY_PERKS.iter().find(|p| p.skill == skill && p.tier == tier)
}

/// Returns all unlocked [`MasteryPerk`]s for `(skill, level)` in ascending tier order.
pub fn unlocked_mastery_perks(skill: OblivionSkill, level: u8) -> Vec<&'static MasteryPerk> {
    MASTERY_PERKS
        .iter()
        .filter(|p| p.skill == skill && level >= p.tier.min_level())
        .collect()
}

/// Runtime consumer snapshot of all active 84 Mastery Perk gameplay effects (`GAP-10`, `GAP-20`)
/// [documented: UESP Oblivion:Skills].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct MasteryPerkEffects {
    pub armorer_hammer_break_mult: f32,
    pub armorer_can_repair_magic: bool,
    pub armorer_max_condition_pct: f32,
    pub armorer_unbreakable_hammers: bool,
    pub athletics_run_fatigue_regen: f32,
    pub block_zero_fatigue_drain: bool,
    pub block_zero_gear_wear: bool,
    pub block_shield_bash_counter: bool,
    pub block_master_disarm: bool,
    pub heavy_armor_wear_mult: f32,
    pub heavy_armor_weight_mult: f32,
    pub light_armor_wear_mult: f32,
    pub light_armor_weight_mult: f32,
    pub light_armor_full_set_ar_mult: f32,
    pub alchemy_visible_effects: u8,
    pub alchemy_single_ingredient_potions: bool,
    pub acrobatics_midair_normal_attack: bool,
    pub acrobatics_dodge_roll_and_midair_power: bool,
    pub acrobatics_jump_fatigue_cost: f32,
    pub acrobatics_water_jump: bool,
    pub marksman_zero_draw_fatigue: bool,
    pub marksman_zoom: bool,
    pub marksman_knockdown_chance: f32,
    pub marksman_paralyze_chance: f32,
    pub mercantile_ignore_wear_penalty: bool,
    pub mercantile_sell_any_type: bool,
    pub mercantile_can_invest_500: bool,
    pub mercantile_global_shop_bonus: i32,
    pub mercantile_perfect_prices: bool,
    pub security_tumblers_kept_on_break: u8,
    pub sneak_ignore_boot_weight: bool,
    pub sneak_ignore_run_penalty: bool,
    pub sneak_ignore_target_armor: bool,
    pub speechcraft_free_rotation: bool,
    pub speechcraft_decay_mult: f32,
    pub speechcraft_hate_penalty_mult: f32,
    pub speechcraft_bribe_cost_mult: f32,
}

/// Evaluates all live gameplay modifiers unlocked by the player's 21 skill levels (`84` perks).
pub fn evaluate_mastery_perks(state: &OblivionCharacterState) -> MasteryPerkEffects {
    let armorer = state.skill(OblivionSkill::Armorer);
    let luck = state.attribute(OblivionAttribute::Luck);
    let athletics = state.skill(OblivionSkill::Athletics);
    let block = state.skill(OblivionSkill::Block);
    let heavy = state.skill(OblivionSkill::HeavyArmor);
    let light = state.skill(OblivionSkill::LightArmor);
    let alchemy = state.skill(OblivionSkill::Alchemy);
    let acro = state.skill(OblivionSkill::Acrobatics);
    let marksman = state.skill(OblivionSkill::Marksman);
    let merc = state.skill(OblivionSkill::Mercantile);
    let sec = state.skill(OblivionSkill::Security);
    let sneak = state.skill(OblivionSkill::Sneak);
    let speech = state.skill(OblivionSkill::Speechcraft);

    let armorer_unbreakable = armorer_master_unlocked(armorer, luck, 0);
    MasteryPerkEffects {
        armorer_hammer_break_mult: if armorer_unbreakable { 0.0 } else if armorer >= 25 { 0.5 } else { 1.0 },
        armorer_can_repair_magic: armorer >= 50,
        armorer_max_condition_pct: if armorer >= 75 { 1.25 } else { 1.0 },
        armorer_unbreakable_hammers: armorer_unbreakable,
        athletics_run_fatigue_regen: athletics_running_fatigue_regen(athletics),
        block_zero_fatigue_drain: block >= 25,
        block_zero_gear_wear: block >= 50,
        block_shield_bash_counter: block >= 75,
        block_master_disarm: block >= 100,
        heavy_armor_wear_mult: armor_degradation_mult(heavy),
        heavy_armor_weight_mult: if heavy >= 100 { 0.0 } else if heavy >= 75 { 0.5 } else { 1.0 },
        light_armor_wear_mult: armor_degradation_mult(light),
        light_armor_weight_mult: if light >= 75 { 0.0 } else { 1.0 },
        light_armor_full_set_ar_mult: if light >= 100 { 1.5 } else { 1.0 },
        alchemy_visible_effects: alchemy_visible_effects(alchemy),
        alchemy_single_ingredient_potions: alchemy >= 100,
        acrobatics_midair_normal_attack: acro >= 25,
        acrobatics_dodge_roll_and_midair_power: acro >= 50,
        acrobatics_jump_fatigue_cost: acrobatics_jump_fatigue_cost(acro),
        acrobatics_water_jump: acro >= 100,
        marksman_zero_draw_fatigue: marksman >= 25,
        marksman_zoom: marksman >= 50,
        marksman_knockdown_chance: if marksman >= 75 { 0.05 } else { 0.0 },
        marksman_paralyze_chance: if marksman >= 100 { 0.05 } else { 0.0 },
        mercantile_ignore_wear_penalty: merc >= 25,
        mercantile_sell_any_type: merc >= 50,
        mercantile_can_invest_500: merc >= 75,
        mercantile_global_shop_bonus: if merc >= 100 { 500 } else { 0 },
        mercantile_perfect_prices: merc >= 100,
        security_tumblers_kept_on_break: security_tumblers_kept_on_break(sec),
        sneak_ignore_boot_weight: sneak >= 50,
        sneak_ignore_run_penalty: sneak >= 75,
        sneak_ignore_target_armor: sneak >= 100,
        speechcraft_free_rotation: speech >= 25,
        speechcraft_decay_mult: if speech >= 50 { 0.5 } else { 1.0 },
        speechcraft_hate_penalty_mult: if speech >= 75 { 1.0 } else { 1.5 },
        speechcraft_bribe_cost_mult: if speech >= 100 { 0.5 } else { 1.0 },
    }
}

/// Armor degradation multiplier: Novice `1.5`, Apprentice `1.0`, Journeyman+ `0.5`
/// [documented: UESP Oblivion:Light_Armor; Oblivion:Heavy_Armor].
pub const fn armor_degradation_mult(armor_skill: u8) -> f32 {
    if armor_skill >= 50 {
        0.5
    } else if armor_skill >= 25 {
        1.0
    } else {
        1.5
    }
}

/// Light Armor Master (`100`) `+50%` AR bonus when wearing ONLY Light Armor
/// [documented: UESP Oblivion:Light_Armor].
pub const fn light_armor_set_bonus_mult(light_armor_skill: u8, wearing_only_light: bool) -> f32 {
    if light_armor_skill >= 100 && wearing_only_light {
        1.5
    } else {
        1.0
    }
}

/// Acrobatics mid-air attack gate (`<25` blocked, `25..50` normal only, `50+` normal & power)
/// [documented: UESP Oblivion:Acrobatics].
pub const fn acrobatics_can_attack_midair(acrobatics: u8, power_attack: bool) -> bool {
    if power_attack {
        acrobatics >= 50
    } else {
        acrobatics >= 25
    }
}

/// Acrobatics Expert (`75+`) halves jump Fatigue cost (`15.0` vs `30.0`).
pub const fn acrobatics_jump_fatigue_cost(acrobatics: u8) -> f32 {
    if acrobatics >= 75 { 15.0 } else { 30.0 }
}

/// Visible ingredient effect count by Alchemy mastery (`1/2/3/4`).
pub const fn alchemy_visible_effects(alchemy: u8) -> u8 {
    match MasteryTier::from_skill_level(alchemy) {
        MasteryTier::Novice => 1,
        MasteryTier::Apprentice => 2,
        MasteryTier::Journeyman => 3,
        MasteryTier::Expert | MasteryTier::Master => 4,
    }
}

/// Number of set tumblers kept when a lockpick breaks (`0/1/2/3/5`).
pub const fn security_tumblers_kept_on_break(security: u8) -> u8 {
    match MasteryTier::from_skill_level(security) {
        MasteryTier::Novice => 0,
        MasteryTier::Apprentice => 1,
        MasteryTier::Journeyman => 2,
        MasteryTier::Expert => 3,
        MasteryTier::Master => 5,
    }
}

/// Attack weapon class for Oblivion sneak-attack multiplier calculation (`GAP-02`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SneakAttackKind {
    OneHandedMelee,
    TwoHandedMelee,
    Bow,
    HandToHand,
    Spell,
}

/// Canonical Oblivion sneak-attack damage multiplier (`GAP-02`)
/// [documented: UESP Oblivion:Sneak — 1H/H2H `4× -> 6×`, Bow `2× -> 3×`, 2H/Spells ALWAYS `1×`].
pub const fn sneak_attack_multiplier(kind: SneakAttackKind, sneak_level: u8) -> f32 {
    let apprentice_or_better = sneak_level >= 25;
    match kind {
        SneakAttackKind::OneHandedMelee | SneakAttackKind::HandToHand => {
            if apprentice_or_better { 6.0 } else { 4.0 }
        }
        SneakAttackKind::Bow => if apprentice_or_better { 3.0 } else { 2.0 },
        SneakAttackKind::TwoHandedMelee | SneakAttackKind::Spell => 1.0,
    }
}

/// Sneak Attack and Power Attack multipliers NEVER stack in Oblivion: takes `max(sneak, power)`
/// (`GAP-02`) [documented: UESP Oblivion:The_Complete_Damage_Formula].
pub fn effective_sneak_or_power_attack_multiplier(sneak_mult: f32, power_attack_mult: f32) -> f32 {
    let s = if sneak_mult.is_finite() { sneak_mult.max(1.0) } else { 1.0 };
    let p = if power_attack_mult.is_finite() { power_attack_mult.max(1.0) } else { 1.0 };
    s.max(p)
}

// ============================================================================
// 5. Stealth Eye (17-GMST), Pickpocketing, Stolen Items, Fences, Evidence Chest & Arrest
// ============================================================================

/// Inputs to Oblivion's exact 17-GMST stealth detection calculation (`GAP-23`)
/// [documented: UESP CS Category:Detection; observed: W8.0 GMST constants].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct StealthEyeInputs {
    pub light_level: f32,
    pub boot_weight: f32,
    pub moving: bool,
    pub running: bool,
    pub sneaking: bool,
    pub target_sleeping: bool,
    pub target_in_combat: bool,
    pub distance: f32,
    pub has_los: bool,
    pub sneak_skill: u8,
    pub chameleon_pct: f32,
    #[serde(default)]
    pub exterior: bool,
    #[serde(default)]
    pub wearing_boots: bool,
    #[serde(default)]
    pub target_swimming: bool,
    #[serde(default)]
    pub target_invisible: bool,
    #[serde(default)]
    pub first_attack_frame: bool,
    #[serde(default)]
    pub has_attacked_detector: bool,
    #[serde(default)]
    pub detector_sneak: u8,
    #[serde(default)]
    pub detector_night_eye: bool,
    #[serde(default)]
    pub detector_blindness_pct: f32,
}

impl Default for StealthEyeInputs {
    fn default() -> Self {
        Self {
            light_level: 0.0,
            boot_weight: 0.0,
            moving: false,
            running: false,
            sneaking: true,
            target_sleeping: false,
            target_in_combat: false,
            distance: 500.0,
            has_los: false,
            sneak_skill: 25,
            chameleon_pct: 0.0,
            exterior: false,
            wearing_boots: false,
            target_swimming: false,
            target_invisible: false,
            first_attack_frame: false,
            has_attacked_detector: false,
            detector_sneak: 10,
            detector_night_eye: false,
            detector_blindness_pct: 0.0,
        }
    }
}

/// Binary Oblivion stealth eye status.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum StealthStatus {
    Hidden,
    Detected,
}

/// Finer-grained Oblivion AI stealth alert tier derived from detection thresholds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum StealthAlertTier {
    Unseen,
    Noticed,
    Detected,
}

/// Classifies a detection score against Oblivion's GMST thresholds (`0.0` / `-20.0`).
pub fn stealth_alert_tier(detection_level: f32) -> StealthAlertTier {
    if detection_level > F_SNEAK_UNSEEN_MIN {
        StealthAlertTier::Detected
    } else if detection_level > F_SNEAK_NOTICED_MIN {
        StealthAlertTier::Noticed
    } else {
        StealthAlertTier::Unseen
    }
}

/// Computes `(detection_level, StealthStatus)` using Oblivion's exact 17-GMST detection model:
/// - `MaxDetectionRange = 1500.0 * (2.0 if exterior else 1.0)` (`1500` interior, `3000` exterior)
/// - `fSneakSoundLosMult = 1.0` -> walls do **not** attenuate footstep noise!
/// - Wearing any boots adds `fSneakBootWeightBase = 14.0` until Expert Sneak (`75`);
///   Journeyman (`50+`) drops the `boot_weight * 1.0` term; Expert (`75+`) drops movement sound
///   and running penalty.
/// - Invisibility or Chameleon `>= 100%` yields `-100.0` (`Hidden`).
///
/// [documented: UESP CS Category:Detection; UESP Oblivion:Sneak; observed: W8.0 GMST constants].
pub fn compute_stealth_detection(inputs: &StealthEyeInputs) -> (f32, StealthStatus) {
    let max_range = F_SNEAK_MAX_DISTANCE
        * if inputs.exterior {
            F_SNEAK_EXTERIOR_DISTANCE_MULT
        } else {
            1.0
        };
    let distance = if inputs.distance.is_finite() {
        inputs.distance.max(0.0)
    } else {
        max_range + 1.0
    };
    if distance > max_range && !inputs.has_attacked_detector {
        return (0.0, StealthStatus::Hidden);
    }

    let cham_raw = if inputs.chameleon_pct.is_finite() {
        inputs.chameleon_pct
    } else {
        0.0
    };
    if inputs.target_invisible || cham_raw >= 100.0 {
        return (-100.0, StealthStatus::Hidden);
    }

    let distance_factor = (1.0 - (distance / max_range)).clamp(0.0, 1.0);
    let skill_level = inputs.sneak_skill.min(BASE_SKILL_MAX);
    let boot_weight = if inputs.boot_weight.is_finite() {
        inputs.boot_weight.max(0.0)
    } else {
        0.0
    };
    let has_boots = inputs.wearing_boots || boot_weight > 0.0;

    // 1. Movement & Sound Bonus (0 while swimming; fSneakSoundLosMult = 1.0 so walls don't block sound)
    let mut movement_factor = 0.0_f32;
    if inputs.moving && skill_level < 75 {
        let mut boot_term = if has_boots { F_SNEAK_BOOT_WEIGHT_BASE } else { 0.0 };
        if skill_level < 50 && has_boots {
            boot_term += F_SNEAK_BOOT_WEIGHT_MULT * boot_weight;
        }
        let run_mult = if inputs.running { F_SNEAK_RUNNING_MULT } else { 1.0 };
        movement_factor = boot_term * run_mult;
    }
    let combat_sound = if inputs.target_in_combat {
        F_SNEAK_TARGET_IN_COMBAT_BONUS
    } else {
        0.0
    };
    let sound_los = if !inputs.has_los {
        F_SNEAK_SOUND_LOS_MULT
    } else {
        1.0
    };
    let sound_bonus = if inputs.target_swimming {
        0.0
    } else {
        (F_SNEAK_SOUNDS_MULT * distance_factor * (movement_factor + combat_sound) * sound_los)
            .max(0.0)
    };

    // 2. Sight Bonus (only when detector is awake AND has direct LOS)
    let sight_bonus = if !inputs.target_sleeping && inputs.has_los {
        let light_raw = if inputs.light_level.is_finite() {
            inputs.light_level.clamp(0.0, 100.0)
        } else {
            0.0
        };
        let night_eye = if inputs.detector_night_eye {
            F_DETECTION_NIGHT_EYE_BONUS
        } else {
            1.0
        };
        let light_factor = F_DETECTION_SNEAK_LIGHT_MOD + light_raw * night_eye;
        let chameleon_fac = (1.0 - cham_raw.clamp(0.0, 100.0) / 100.0).clamp(0.0, 1.0);
        let blind_raw = if inputs.detector_blindness_pct.is_finite() {
            inputs.detector_blindness_pct
        } else {
            0.0
        };
        let blindness_fac = (1.0 - blind_raw.clamp(0.0, 100.0) / 100.0).clamp(0.0, 1.0);
        let swim_mult = if inputs.target_swimming {
            F_SNEAK_SWIMMING_LIGHT_MULT
        } else {
            1.0
        };
        (F_SNEAK_LIGHT_MULT
            * distance_factor
            * light_factor
            * chameleon_fac
            * blindness_fac
            * swim_mult)
            .max(0.0)
    } else {
        0.0
    };

    // 3. Skill Bonus
    let target_sneak_term = if inputs.sneaking && !inputs.target_in_combat {
        f32::from(skill_level)
    } else {
        0.0
    };
    let skill_bonus = F_SNEAK_SKILL_MULT
        * (f32::from(inputs.detector_sneak.min(BASE_SKILL_MAX)) * distance_factor
            - target_sneak_term);

    let detection_level = F_SNEAK_BASE_VALUE
        + if inputs.first_attack_frame {
            F_SNEAK_TARGET_ATTACK_BONUS
        } else {
            0.0
        }
        + sound_bonus
        + if inputs.target_sleeping {
            F_SNEAK_SLEEP_BONUS
        } else {
            0.0
        }
        + sight_bonus
        + skill_bonus;

    let status = if detection_level > F_SNEAK_UNSEEN_MIN {
        StealthStatus::Detected
    } else {
        StealthStatus::Hidden
    };
    (detection_level, status)
}

/// Computes pickpocket success probability strictly clamped to `[5.0%, 85.0%]` using
/// verified Oblivion GMSTs (`fPickPocketMinChance = 5.0`, `fPickPocketMaxChance = 85.0`)
/// [observed: `Oblivion.esm` GMSTs; documented: UESP Oblivion:Sneak].
pub fn pickpocket_success_chance(
    actor_sneak: u8,
    target_sneak: u8,
    item_value: i32,
    item_weight: f32,
    target_sleeping: bool,
) -> f32 {
    let actor_term = F_PICKPOCKET_ACTOR_SKILL_BASE
        + f32::from(actor_sneak.min(BASE_SKILL_MAX)) * F_PICKPOCKET_ACTOR_SKILL_MULT;
    let target_term = f32::from(target_sneak.min(BASE_SKILL_MAX)) * F_PICKPOCKET_TARGET_SKILL_MULT;
    let safe_weight = if item_weight.is_finite() { item_weight.max(0.0) } else { 0.0 };
    let amount_proxy = (item_value.max(0) as f32 * 0.05) + safe_weight;
    let amount_term = amount_proxy * F_PICKPOCKET_AMOUNT_MULT;
    let sleep_bonus = if target_sleeping { -F_SNEAK_SLEEP_BONUS } else { 0.0 };
    (actor_term + target_term + amount_term + sleep_bonus)
        .clamp(F_PICKPOCKET_MIN_CHANCE, F_PICKPOCKET_MAX_CHANCE)
}

/// Effective pickpocket chance honoring Oblivion's 100% guaranteed steal on paralyzed or
/// `Fatigue < 0` ragdolled non-Essential NPCs (`GAP-24`) [documented: UESP Oblivion:Sneak].
#[allow(clippy::too_many_arguments)]
pub fn pickpocket_effective_chance(
    actor_sneak: u8,
    target_sneak: u8,
    item_value: i32,
    item_weight: f32,
    target_sleeping: bool,
    target_paralyzed_or_ragdolled: bool,
    target_essential: bool,
) -> f32 {
    if target_paralyzed_or_ragdolled && !target_essential {
        return 100.0;
    }
    pickpocket_success_chance(
        actor_sneak,
        target_sneak,
        item_value,
        item_weight,
        target_sleeping,
    )
}

/// Reverse-pickpocketing rule (`GAP-24`): ONLY zero-weight items (`0.0` weight, such as
/// Poisoned Apples, cursed zero-weight hoods, or permanent Bound Armor) may be placed into
/// an NPC's inventory while pickpocketing [documented: UESP Oblivion:Sneak].
pub fn can_reverse_pickpocket_item(item_weight: f32) -> bool {
    item_weight.is_finite() && item_weight <= 0.0
}

/// Tracks NPCs who caught the player pickpocketing and refuse re-pickpocketing until midnight
/// (`day_index` advances) (`GAP-24`) [documented: UESP Oblivion:Sneak].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PickpocketCooldownTracker {
    caught_on_day: BTreeMap<FormId, u32>,
}

impl PickpocketCooldownTracker {
    pub fn record_caught(&mut self, victim: FormId, current_day: u32) {
        self.caught_on_day.insert(victim, current_day);
    }

    pub fn is_blocked_until_midnight(&self, victim: FormId, current_day: u32) -> bool {
        self.caught_on_day
            .get(&victim)
            .is_some_and(|&day| day == current_day)
    }

    pub fn clear_expired(&mut self, current_day: u32) {
        self.caught_on_day.retain(|_, &mut day| day == current_day);
    }
}

/// Tracks stolen `(FormId, count)` items carried by the player [design].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StolenInventory {
    items: BTreeMap<FormId, u32>,
}

impl StolenInventory {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add(&mut self, item: FormId, count: u32) {
        if count > 0 {
            let entry = self.items.entry(item).or_insert(0);
            *entry = entry.saturating_add(count);
        }
    }

    pub fn remove(&mut self, item: FormId, count: u32) -> u32 {
        let Some(entry) = self.items.get_mut(&item) else {
            return 0;
        };
        let taken = count.min(*entry);
        *entry -= taken;
        if *entry == 0 {
            self.items.remove(&item);
        }
        taken
    }

    pub fn count(&self, item: FormId) -> u32 {
        self.items.get(&item).copied().unwrap_or(0)
    }

    pub fn is_stolen(&self, item: FormId) -> bool {
        self.count(item) > 0
    }

    pub fn total_units(&self) -> u32 {
        self.items.values().copied().fold(0u32, u32::saturating_add)
    }

    pub fn take_all(&mut self) -> BTreeMap<FormId, u32> {
        std::mem::take(&mut self.items)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&FormId, &u32)> {
        self.items.iter()
    }
}

/// The 5 Thieves Guild fence tiers and their required stolen-gold fenced thresholds
/// [documented: UESP Oblivion:Fences].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum FenceTier {
    Ongar,
    DarJee,
    LucianaGalena,
    Orrin,
    FathisUles,
}

impl FenceTier {
    pub const ALL: [Self; 5] = [
        Self::Ongar,
        Self::DarJee,
        Self::LucianaGalena,
        Self::Orrin,
        Self::FathisUles,
    ];

    /// Total gold fenced required to unlock this Thieves Guild fence tier.
    pub const fn gold_fenced_required(self) -> i32 {
        match self {
            Self::Ongar => 0,
            Self::DarJee => 50,
            Self::LucianaGalena => 100,
            Self::Orrin => 300,
            Self::FathisUles => 700,
        }
    }

    /// Base merchant gold limit for this fence.
    pub const fn gold_limit(self) -> i32 {
        match self {
            Self::Ongar => 600,
            Self::DarJee => 800,
            Self::LucianaGalena => 1000,
            Self::Orrin => 1200,
            Self::FathisUles => 1500,
        }
    }

    pub fn unlocked_for_total(total_fenced: i32) -> Option<Self> {
        Self::ALL
            .into_iter()
            .rev()
            .find(|tier| total_fenced >= tier.gold_fenced_required())
    }
}

/// Returns whether a merchant/fence may buy an item of `item_value`.
/// Stolen items require `is_fence == true`, and value must fit within `fence_gold_limit`.
pub const fn fence_sell_allowed(
    item_is_stolen: bool,
    is_fence: bool,
    item_value: i32,
    fence_gold_limit: i32,
) -> bool {
    if item_is_stolen && !is_fence {
        return false;
    }
    item_value > 0 && item_value <= fence_gold_limit
}

/// Castle/prison evidence chest storing confiscated stolen goods until reclaimed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvidenceChest {
    items: BTreeMap<FormId, u32>,
}

impl EvidenceChest {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn store(&mut self, confiscated: BTreeMap<FormId, u32>) {
        for (item, count) in confiscated {
            if count > 0 {
                let entry = self.items.entry(item).or_insert(0);
                *entry = entry.saturating_add(count);
            }
        }
    }

    pub fn count(&self, item: FormId) -> u32 {
        self.items.get(&item).copied().unwrap_or(0)
    }

    pub fn total_units(&self) -> u32 {
        self.items.values().copied().fold(0u32, u32::saturating_add)
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Returns all stored evidence items to the caller, emptying the chest.
    pub fn reclaim_evidence(&mut self) -> BTreeMap<FormId, u32> {
        std::mem::take(&mut self.items)
    }
}


// ============================================================================
// 6. Full Horse Riding & Horse Armor DLC
// ============================================================================

/// Horse Armor DLC barding type [observed: `DLCHorseArmor.bsa`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum HorseArmorKind {
    None,
    Steel,
    Elven,
}

impl HorseArmorKind {
    pub const fn mesh_path(self) -> Option<&'static str> {
        match self {
            Self::None => None,
            Self::Steel => Some(HORSE_ARMOR_STEEL_NIF),
            Self::Elven => Some(HORSE_ARMOR_ELVEN_NIF),
        }
    }

    /// Health multiplier granted by barding [documented: UESP Oblivion:Horse_Armor_Pack].
    pub const fn health_multiplier(self) -> f32 {
        match self {
            Self::None => 1.0,
            Self::Steel | Self::Elven => 2.0,
        }
    }
}

/// Complete runtime horse state including ownership, mount status, and barding.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HorseState {
    pub form_id: FormId,
    pub name: String,
    pub owned: bool,
    pub mounted: bool,
    pub base_health: f32,
    pub health: f32,
    pub max_health: f32,
    pub speed_mult: f32,
    pub armor: HorseArmorKind,
    pub is_essential: bool,
}

impl HorseState {
    pub fn from_def(def: &HorseDef, base_health: f32, owned: bool, is_essential: bool) -> Self {
        let hp = base_health.max(1.0);
        Self {
            form_id: def.form_id,
            name: def.name.clone(),
            owned,
            mounted: false,
            base_health: hp,
            health: hp,
            max_health: hp,
            speed_mult: def.speed_mult,
            armor: HorseArmorKind::None,
            is_essential,
        }
    }
}

/// Equips Steel or Elven Horse Armor DLC barding, doubling `max_health` up to `750.0`
/// (`0` Armor Rating) and restoring HP (`GAP-33`)
/// [documented: UESP Oblivion:Horse_Armor_Pack].
pub fn equip_horse_armor(horse: &mut HorseState, armor: HorseArmorKind) {
    horse.armor = armor;
    let new_max = (horse.base_health * armor.health_multiplier())
        .clamp(1.0, HORSE_ARMOR_MAX_HEALTH_CAP);
    horse.max_health = new_max;
    horse.health = new_max;
}


/// Returns `false` when the player is over-encumbered (`carry_weight > strength * 5.0`),
/// preventing mounting a horse (`GAP-33`) [documented: UESP Oblivion:Horses].
pub fn can_mount_while_encumbered(carry_weight: f32, strength: f32) -> bool {
    let carry = if carry_weight.is_finite() { carry_weight.max(0.0) } else { 0.0 };
    let str_val = if strength.is_finite() { strength.max(0.0) } else { 40.0 };
    carry <= str_val * 5.0
}

/// Returns `true` when Shadowmere (essential mount) is knocked unconscious and can be
/// opened as a storage container (`GAP-33`) [documented: UESP Oblivion:Shadowmere].
pub const fn can_open_shadowmere_storage(horse: &HorseState, unconscious: bool) -> bool {
    horse.is_essential && unconscious
}



/// Returns the mounted movement speed multiplier reusing `oblivion_systems::mounted_speed_multiplier`.
pub fn horse_effective_speed(horse: &HorseState, player_speed: u8) -> f32 {
    mounted_speed_multiplier(horse.speed_mult, player_speed)
}

/// Delegates mounted fast-travel eligibility directly to `oblivion_systems::can_fast_travel`.
pub const fn mounted_fast_travel_check(check: &FastTravelCheck) -> Result<(), FastTravelBlockReason> {
    can_fast_travel(check)
}

/// Returns the bounty added for stealing a horse (`iCrimeGoldStealHorse = 250`)
/// [observed: `Oblivion.esm` GMST].
pub const fn steal_horse_bounty() -> i32 {
    let _ = CrimeKind::HorseTheft;
    I_CRIME_GOLD_STEAL_HORSE
}

// ============================================================================
// 7. Interactive World: Flora, Stones, Traps, Mechanisms, Fall Damage,
//    Drops, Diseases, Vampirism 1–4, Chapel Altars & Wayshrines
// ============================================================================

/// Harvestable flora node (including non-respawning Nirnroot plants).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FloraNode {
    pub form_id: FormId,
    pub ingredient: FormId,
    pub is_nirnroot: bool,
    pub harvested: bool,
    pub respawn_hour: Option<f64>,
    pub position: [f32; 3],
}

impl FloraNode {
    /// Attempts to harvest this plant at `current_hour`, returning its ingredient `FormId`.
    /// Regular flora respawns after `respawn_hours` (typically 73); Nirnroot never respawns
    /// [documented: UESP Oblivion:Nirnroot].
    pub fn harvest(&mut self, current_hour: f64, respawn_hours: f64) -> Option<FormId> {
        if !current_hour.is_finite() || !respawn_hours.is_finite() {
            return None;
        }
        if self.harvested && !self.is_nirnroot {
            if let Some(at) = self.respawn_hour {
                if current_hour >= at {
                    self.harvested = false;
                    self.respawn_hour = None;
                }
            }
        }
        if self.harvested {
            return None;
        }
        self.harvested = true;
        self.respawn_hour = if self.is_nirnroot {
            None
        } else {
            Some(current_hour + respawn_hours.max(0.0))
        };
        Some(self.ingredient)
    }
}

/// Tracks collected Nirnroot count and proximity hum playback (`SFX_NIRNROOT_HUM`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct NirnrootTracker {
    collected: BTreeSet<FormId>,
}

impl NirnrootTracker {
    pub const HUM_RADIUS_UNITS: f32 = 1024.0;

    pub fn new() -> Self {
        Self::default()
    }

    pub fn record_collected(&mut self, plant_ref: FormId) -> bool {
        self.collected.insert(plant_ref)
    }

    pub fn is_collected(&self, plant_ref: FormId) -> bool {
        self.collected.contains(&plant_ref)
    }

    pub fn collected_count(&self) -> usize {
        self.collected.len()
    }

    /// Returns [`SFX_NIRNROOT_HUM`] when an unharvested Nirnroot is within hum radius.
    pub fn hum_sfx_for_distance(node: &FloraNode, distance_units: f32) -> Option<&'static str> {
        if node.is_nirnroot && !node.harvested && distance_units <= Self::HUM_RADIUS_UNITS {
            Some(SFX_NIRNROOT_HUM)
        } else {
            None
        }
    }
}

/// Consumes a Welkynd Stone (`0x00000191`), fully restoring Magicka
/// [documented: UESP Oblivion:Welkynd_Stone].
pub fn use_welkynd_stone(state: &mut OblivionCharacterState) -> f32 {
    let max_m = state.max_magicka();
    let restored = (max_m - state.magicka).max(0.0);
    state.magicka = max_m;
    restored
}

/// Consumes a Varla Stone (`0x00000194`), fully recharging every carried enchanted item
/// `(current_charge, max_charge)` pair [documented: UESP Oblivion:Varla_Stone].
pub fn use_varla_stone(charges: &mut [(f32, f32)]) -> usize {
    let mut recharged = 0usize;
    for (current, max) in charges.iter_mut() {
        let cap = (*max).max(0.0);
        if *current < cap {
            *current = cap;
            recharged += 1;
        }
    }
    recharged
}

/// Ayleid ruin trap archetypes [observed: `Oblivion.esm` `ACTI` trap records].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AyleidTrapKind {
    Spike,
    Dart,
    Gas,
    SwingingBlade,
    CollapseFloor,
}

/// Stateful Ayleid trap supporting arm/trigger/damage and timed reset.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AyleidTrapState {
    pub kind: AyleidTrapKind,
    pub damage: f32,
    pub armed: bool,
    pub reset_secs: f32,
    cooldown: f32,
    pub trigger_count: u32,
}

impl AyleidTrapState {
    pub fn new(kind: AyleidTrapKind, damage: f32, reset_secs: f32) -> Self {
        Self {
            kind,
            damage: damage.max(0.0),
            armed: true,
            reset_secs: reset_secs.max(0.0),
            cooldown: 0.0,
            trigger_count: 0,
        }
    }

    /// Triggers the trap if armed, returning the damage dealt.
    pub fn trigger(&mut self) -> Option<f32> {
        if !self.armed {
            return None;
        }
        self.armed = false;
        self.cooldown = self.reset_secs;
        self.trigger_count = self.trigger_count.saturating_add(1);
        Some(self.damage)
    }

    /// Advances the reset timer; returns `true` when the trap re-arms.
    pub fn tick_reset(&mut self, dt_secs: f32) -> bool {
        if self.armed || self.reset_secs <= 0.0 || dt_secs <= 0.0 {
            return false;
        }
        self.cooldown -= dt_secs;
        if self.cooldown <= 0.0 {
            self.cooldown = 0.0;
            self.armed = true;
            true
        } else {
            false
        }
    }
}

/// Archetype of moving ruin/castle mechanism.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MovingMechanismKind {
    Elevator,
    Platform,
    SecretDoor,
}

/// Smooth normalized (`0.0..=1.0`) moving mechanism state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MovingMechanism {
    pub kind: MovingMechanismKind,
    /// Current normalized position (`0.0` = closed/bottom, `1.0` = open/top).
    pub position: f32,
    pub target: f32,
    /// Travel speed in normalized units per second.
    pub speed: f32,
}

impl MovingMechanism {
    pub fn new(kind: MovingMechanismKind, speed: f32) -> Self {
        Self {
            kind,
            position: 0.0,
            target: 0.0,
            speed: speed.max(0.01),
        }
    }

    /// Toggles target endpoint between `0.0` and `1.0`.
    pub fn activate(&mut self) {
        self.target = if self.target >= 0.5 { 0.0 } else { 1.0 };
    }

    /// Advances motion by `dt_secs`, clamping cleanly into `0.0..=1.0`.
    pub fn tick(&mut self, dt_secs: f32) -> f32 {
        if dt_secs > 0.0 {
            let delta = self.speed * dt_secs;
            if self.position < self.target {
                self.position = (self.position + delta).min(self.target);
            } else if self.position > self.target {
                self.position = (self.position - delta).max(self.target);
            }
            self.position = self.position.clamp(0.0, 1.0);
        }
        self.position
    }
}

/// Computes Acrobatics fall damage using verified `fJumpFallTimeMult = 80.0`
/// [observed: `Oblivion.esm` GMST; documented: UESP Oblivion:Acrobatics].
pub fn fall_damage(fall_time_secs: f32, acrobatics: u8, fatigue_ratio: f32) -> f32 {
    let safe_time = 0.75_f32;
    if !fall_time_secs.is_finite() || fall_time_secs <= safe_time {
        return 0.0;
    }
    let excess = fall_time_secs - safe_time;
    let acro = f32::from(acrobatics.min(BASE_SKILL_MAX));
    let skill_mitigation = (1.0 - acro * 0.0065).clamp(0.25, 1.0);
    let safe_fatigue = if fatigue_ratio.is_finite() {
        fatigue_ratio.clamp(0.0, 1.0)
    } else {
        1.0
    };
    let fatigue_mod = 1.15 - 0.15 * safe_fatigue;
    (excess * excess * F_JUMP_FALL_TIME_MULT * skill_mitigation * fatigue_mod).max(0.0)
}

/// Material categories for verified `sound\fx\phy\genericcollisions\...` drop SFX.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DropMaterial {
    Metal,
    Wood,
    Stone,
    Glass,
    Cloth,
    Organic,
    Earth,
    Grass,
    Water,
    Chain,
}

/// Weight tier for physics collision sounds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DropWeightClass {
    Light,
    Medium,
    Heavy,
}

/// Returns a verified official BSA physics drop SFX path
/// [observed: `Oblivion - Sounds.bsa` `sound\fx\phy\genericcollisions\...`].
pub const fn physics_drop_sfx(material: DropMaterial, weight: DropWeightClass) -> &'static str {
    match (material, weight) {
        (DropMaterial::Metal, DropWeightClass::Light) => "sound\\fx\\phy\\genericcollisions\\metal\\light\\phy_metal_l_01.wav",
        (DropMaterial::Metal, DropWeightClass::Medium) => "sound\\fx\\phy\\genericcollisions\\metal\\medium\\phy_metal_m_01.wav",
        (DropMaterial::Metal, DropWeightClass::Heavy) => "sound\\fx\\phy\\genericcollisions\\metal\\heavy\\phy_metal_h_01.wav",
        (DropMaterial::Wood, DropWeightClass::Light) => "sound\\fx\\phy\\genericcollisions\\wood\\light\\phy_wood_l_01.wav",
        (DropMaterial::Wood, DropWeightClass::Medium) => "sound\\fx\\phy\\genericcollisions\\wood\\medium\\phy_wood_m_01.wav",
        (DropMaterial::Wood, DropWeightClass::Heavy) => "sound\\fx\\phy\\genericcollisions\\wood\\heavy\\phy_wood_h_01.wav",
        (DropMaterial::Stone, DropWeightClass::Light) => "sound\\fx\\phy\\genericcollisions\\stone\\light\\phy_stone_l_01.wav",
        (DropMaterial::Stone, DropWeightClass::Medium) => "sound\\fx\\phy\\genericcollisions\\stone\\medium\\phy_stone_m_01.wav",
        (DropMaterial::Stone, DropWeightClass::Heavy) => "sound\\fx\\phy\\genericcollisions\\stone\\heavy\\phy_stone_h_01.wav",
        (DropMaterial::Glass, DropWeightClass::Light) => "sound\\fx\\phy\\genericcollisions\\glass\\light\\phy_glass_l_01.wav",
        (DropMaterial::Glass, DropWeightClass::Medium) => "sound\\fx\\phy\\genericcollisions\\glass\\medium\\phy_glass_m_01.wav",
        (DropMaterial::Glass, DropWeightClass::Heavy) => "sound\\fx\\phy\\genericcollisions\\glass\\heavy\\phy_glass_h_01.wav",
        (DropMaterial::Cloth, DropWeightClass::Light) => "sound\\fx\\phy\\genericcollisions\\cloth\\light\\phy_cloth_l_01.wav",
        (DropMaterial::Cloth, DropWeightClass::Medium) => "sound\\fx\\phy\\genericcollisions\\cloth\\medium\\phy_cloth_m_01.wav",
        (DropMaterial::Cloth, DropWeightClass::Heavy) => "sound\\fx\\phy\\genericcollisions\\cloth\\heavy\\phy_cloth_h_01.wav",
        (DropMaterial::Organic, _) => "sound\\fx\\phy\\genericcollisions\\organic\\phy_organic_m_01.wav",
        (DropMaterial::Earth, DropWeightClass::Light) => "sound\\fx\\phy\\genericcollisions\\earth\\light\\phy_earth_l_01.wav",
        (DropMaterial::Earth, DropWeightClass::Medium) => "sound\\fx\\phy\\genericcollisions\\earth\\medium\\phy_earth_m_01.wav",
        (DropMaterial::Earth, DropWeightClass::Heavy) => "sound\\fx\\phy\\genericcollisions\\earth\\heavy\\phy_earth_h_01.wav",
        (DropMaterial::Grass, DropWeightClass::Light) => "sound\\fx\\phy\\genericcollisions\\grass\\light\\phy_grass_l_01.wav",
        (DropMaterial::Grass, DropWeightClass::Medium) => "sound\\fx\\phy\\genericcollisions\\grass\\medium\\phy_grass_m_01.wav",
        (DropMaterial::Grass, DropWeightClass::Heavy) => "sound\\fx\\phy\\genericcollisions\\grass\\heavy\\phy_grass_h_01.wav",
        (DropMaterial::Water, DropWeightClass::Light) => "sound\\fx\\phy\\genericcollisions\\water\\light\\phy_water_l_01.wav",
        (DropMaterial::Water, DropWeightClass::Medium) => "sound\\fx\\phy\\genericcollisions\\water\\medium\\phy_water_m_01.wav",
        (DropMaterial::Water, DropWeightClass::Heavy) => "sound\\fx\\phy\\genericcollisions\\water\\heavy\\phy_water_h_01.wav",
        (DropMaterial::Chain, _) => "sound\\fx\\phy\\genericcollisions\\chain\\phy_chain_01.wav",
    }
}

/// Descriptor emitted when the player drops an item into the 3D world [design].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ItemDropDescriptor {
    pub form_id: FormId,
    pub count: u32,
    pub world_pos: [f32; 3],
    pub velocity: [f32; 3],
    #[serde(skip_deserializing, default)]
    pub physics_sfx: &'static str,
}

impl ItemDropDescriptor {
    pub fn new(
        form_id: FormId,
        count: u32,
        world_pos: [f32; 3],
        velocity: [f32; 3],
        material: DropMaterial,
        weight: DropWeightClass,
    ) -> Self {
        Self {
            form_id,
            count: count.max(1),
            world_pos,
            velocity,
            physics_sfx: physics_drop_sfx(material, weight),
        }
    }
}

/// Active disease entry carried by the player [observed: `Oblivion.esm` disease `SPEL` records].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActiveDisease {
    pub form_id: FormId,
    pub name: String,
    pub incubation_hours: f32,
    pub drained_attrs: Vec<(OblivionAttribute, u8)>,
}

/// Oblivion Vampirism stages 1–4 matching verified `Oblivion.esm` `SPEL` records.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum VampirismStage {
    #[default]
    None,
    Stage1_25,
    Stage2_50,
    Stage3_75,
    Stage4_100,
}

impl VampirismStage {
    /// Verified `Oblivion.esm` ability FormID (`Vampirism25..100`).
    pub const fn spell_form_id(self) -> Option<FormId> {
        match self {
            Self::None => None,
            Self::Stage1_25 => Some(FORM_VAMPIRISM_25),
            Self::Stage2_50 => Some(FORM_VAMPIRISM_50),
            Self::Stage3_75 => Some(FORM_VAMPIRISM_75),
            Self::Stage4_100 => Some(FORM_VAMPIRISM_100),
        }
    }

    /// Sun damage per second (`SUDG` magnitude) [observed: `Oblivion.esm` `Vampirism25..100`].
    pub const fn sun_damage_per_sec(self) -> f32 {
        match self {
            Self::None | Self::Stage1_25 => 0.0,
            Self::Stage2_50 => 1.0,
            Self::Stage3_75 => 4.0,
            Self::Stage4_100 => 8.0,
        }
    }

    /// Bonus applied to Strength, Willpower, and Speed (`FOAT` magnitude)
    /// [observed: `Oblivion.esm` `Vampirism25Att..Vampirism100Att`].
    pub const fn attribute_bonus(self) -> u8 {
        match self {
            Self::None => 0,
            Self::Stage1_25 => 5,
            Self::Stage2_50 => 10,
            Self::Stage3_75 => 15,
            Self::Stage4_100 => 20,
        }
    }

    /// Weakness to Fire percent (`WKFI` magnitude) [observed: `Oblivion.esm` `Vampirism25..100`].
    pub const fn fire_weakness_pct(self) -> u8 {
        match self {
            Self::None => 0,
            Self::Stage1_25 => 20,
            Self::Stage2_50 => 30,
            Self::Stage3_75 => 40,
            Self::Stage4_100 => 50,
        }
    }

    /// Advances one stage after 24 hours without feeding [documented: UESP Oblivion:Vampirism].
    pub const fn from_hours_since_feed(hours: f32) -> Self {
        if hours < 24.0 {
            Self::Stage1_25
        } else if hours < 48.0 {
            Self::Stage2_50
        } else if hours < 72.0 {
            Self::Stage3_75
        } else {
            Self::Stage4_100
        }
    }
}

/// Complete disease & vampirism runtime tracker.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct VampireDiseaseState {
    pub diseases: Vec<ActiveDisease>,
    pub stage: VampirismStage,
    pub hours_since_feed: f32,
    /// Permanent cure lock (`PCVampire = -1`) once cured via Vampire Cure quest or
    /// Vile Lair Font of Renewal `[documented: UESP Oblivion:Vampirism]`.
    #[serde(default)]
    pub permanently_cured: bool,
}

/// Advances disease incubation hours. When Porphyric Hemophilia (`0x0003DB3D`) reaches
/// `72.0` hours and `slept` is `true` (and not `permanently_cured`), transitions to
/// [`VampirismStage::Stage1_25`]. Active vampires advance through stages 1–4 every
/// 24 hours without feeding `[documented: UESP Oblivion:Vampirism]`.
pub fn advance_disease_hours(state: &mut VampireDiseaseState, hours: f32, slept: bool) {
    if hours <= 0.0 || !hours.is_finite() {
        return;
    }

    for disease in &mut state.diseases {
        disease.incubation_hours += hours;
    }

    if state.stage == VampirismStage::None {
        let turns_vampire = !state.permanently_cured
            && slept
            && state
                .diseases
                .iter()
                .any(|d| d.form_id == FORM_VAMP_DISEASE && d.incubation_hours >= 72.0);
        if turns_vampire {
            state.diseases.retain(|d| d.form_id != FORM_VAMP_DISEASE);
            state.stage = VampirismStage::Stage1_25;
            state.hours_since_feed = 0.0;
        }
    } else {
        state.hours_since_feed += hours;
        state.stage = VampirismStage::from_hours_since_feed(state.hours_since_feed);
    }
}

/// Feeds on a sleeping NPC, resetting an active vampire back to [`VampirismStage::Stage1_25`].
pub fn feed_on_sleeping_npc(state: &mut VampireDiseaseState) -> bool {
    if state.stage == VampirismStage::None {
        return false;
    }
    state.stage = VampirismStage::Stage1_25;
    state.hours_since_feed = 0.0;
    true
}




/// Cures all standard diseases (including unincubated Porphyric Hemophilia), leaving
/// established Vampirism intact [documented: UESP Oblivion:Disease].
pub fn cure_all_diseases(state: &mut VampireDiseaseState) -> usize {
    let removed = state.diseases.len();
    state.diseases.clear();
    removed
}

/// Outcome of praying at an Oblivion Chapel Altar of the Nine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChapelPrayerOutcome {
    Blessed {
        diseases_cured: usize,
        blessing_spell: FormId,
    },
    BlockedByInfamy {
        infamy: i32,
        fame: i32,
    },
}

/// Chapel Altar state tracking active blessing.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChapelAltarState {
    pub last_blessing: Option<FormId>,
}

/// Prays at a Chapel Altar: cures diseases, restores Health/Magicka/Fatigue, and grants
/// `AltarNine` (`0x00064C9D`). Blocked when `infamy > fame`
/// [documented: UESP Oblivion:Altars; observed: `Oblivion.esm` `0x00064C9D`].
pub fn pray_at_chapel_altar(
    altar: &mut ChapelAltarState,
    infamy: i32,
    fame: i32,
    char_state: &mut OblivionCharacterState,
    diseases: &mut VampireDiseaseState,
) -> ChapelPrayerOutcome {
    if infamy > fame {
        return ChapelPrayerOutcome::BlockedByInfamy { infamy, fame };
    }
    let cured = cure_all_diseases(diseases);
    char_state.health = char_state.max_health;
    char_state.magicka = char_state.max_magicka();
    char_state.fatigue = char_state.max_fatigue();
    altar.last_blessing = Some(FORM_ALTAR_NINE_BLESSING);
    ChapelPrayerOutcome::Blessed {
        diseases_cured: cured,
        blessing_spell: FORM_ALTAR_NINE_BLESSING,
    }
}

/// The Nine Divines for the Knights of the Nine Wayshrine Pilgrimage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum NineDivine {
    Akatosh,
    Arkay,
    Dibella,
    Julianos,
    Kynareth,
    Mara,
    Stendarr,
    Talos,
    Zenithar,
}

impl NineDivine {
    pub const ALL: [Self; 9] = [
        Self::Akatosh,
        Self::Arkay,
        Self::Dibella,
        Self::Julianos,
        Self::Kynareth,
        Self::Mara,
        Self::Stendarr,
        Self::Talos,
        Self::Zenithar,
    ];
}



/// Tracks which of the Nine Divines wayshrines the player has visited.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WayshrineTracker {
    visited: BTreeSet<NineDivine>,
}

impl WayshrineTracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn visit(&mut self, divine: NineDivine) -> bool {
        self.visited.insert(divine)
    }

    pub fn visited_count(&self) -> usize {
        self.visited.len()
    }

    pub fn has_visited(&self, divine: NineDivine) -> bool {
        self.visited.contains(&divine)
    }

    pub fn all_nine_visited(&self) -> bool {
        self.visited.len() == NineDivine::ALL.len()
    }
}

// ============================================================================
// 8. 35 Ayleid Wells, 20 Doomstones (Night-Only) & 3 Runestones (GAP-30)
// ============================================================================

/// Total wilderness Ayleid Wells across Cyrodiil [documented: UESP Oblivion:Ayleid_Wells].
pub const AYLEID_WELL_COUNT: usize = 35;
/// Magicka restored by activating an Ayleid Well [documented: UESP Oblivion:Ayleid_Wells].
pub const AYLEID_WELL_MAGICKA_RESTORE: f32 = 400.0;
/// Temporary Fortify Magicka bonus granted by an Ayleid Well for `300s`
/// [documented: UESP Oblivion:Ayleid_Wells].
pub const AYLEID_WELL_FORTIFY_MAGICKA: f32 = 50.0;
pub const AYLEID_WELL_FORTIFY_DURATION_SECS: f32 = 300.0;

/// Outcome of activating one of Cyrodiil's 35 Ayleid Wells.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum AyleidWellOutcome {
    Blessed {
        magicka_restored: f32,
        fortify_magicka: f32,
        duration_secs: f32,
        absorbed_by_spell_absorption: bool,
    },
    AlreadyUsedToday,
}

/// Tracks once-per-day (midnight reset) activation across Cyrodiil's 35 Ayleid Wells.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AyleidWellTracker {
    last_used_day: BTreeMap<FormId, u32>,
}

impl AyleidWellTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Activates an Ayleid Well on `current_day`. Resets at midnight (`day` increment).
    /// Counts as a Restoration spell cast, so Spell Absorption (`spell_absorption_pct`)
    /// can absorb the effect into Magicka [documented: UESP Oblivion:Ayleid_Wells].
    pub fn activate_well(
        &mut self,
        well_ref: FormId,
        current_day: u32,
        char_state: &mut OblivionCharacterState,
        spell_effectiveness: f32,
        spell_absorption_pct: f32,
        rng_roll_0_to_100: f32,
    ) -> AyleidWellOutcome {
        if self.last_used_day.get(&well_ref).copied() == Some(current_day) {
            return AyleidWellOutcome::AlreadyUsedToday;
        }
        self.last_used_day.insert(well_ref, current_day);

        let eff = if spell_effectiveness.is_finite() {
            spell_effectiveness.clamp(0.0, 1.0)
        } else {
            1.0
        };
        let absorb = if spell_absorption_pct.is_finite() {
            spell_absorption_pct.clamp(0.0, 100.0)
        } else {
            0.0
        };
        let absorbed = absorb > 0.0 && rng_roll_0_to_100 < absorb;

        let max_m = char_state.max_magicka();
        let before = char_state.magicka;
        let restore_amt = (AYLEID_WELL_MAGICKA_RESTORE * eff).max(0.0);
        char_state.magicka = (char_state.magicka + restore_amt).min(max_m);
        let magicka_restored = (char_state.magicka - before).max(0.0);

        let fortify_magicka = if absorbed {
            0.0
        } else {
            (AYLEID_WELL_FORTIFY_MAGICKA * eff).floor()
        };
        AyleidWellOutcome::Blessed {
            magicka_restored,
            fortify_magicka,
            duration_secs: AYLEID_WELL_FORTIFY_DURATION_SECS,
            absorbed_by_spell_absorption: absorbed,
        }
    }
}

/// All 20 Doomstones (13 Birthsign Stones + 7 Heaven Stones) [documented: UESP Oblivion:Magical_Stones].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum DoomstoneKind {
    // 13 Birthsign Stones (only 1 Birthsign Stone Greater Power active at a time)
    Apprentice,
    Atronach,
    Lady,
    Lord,
    Lover,
    Mage,
    Ritual,
    Serpent,
    Shadow,
    Steed,
    Thief,
    Tower,
    Warrior,
    // 7 Heaven Stones (all stack; gated by Renown = Fame + Infamy: 10..70)
    Aetherius,
    Dragon,
    Jode,
    Jone,
    Magnus,
    Shezarr,
    Sithian,
}

impl DoomstoneKind {
    pub const ALL_20: [Self; 20] = [
        Self::Apprentice,
        Self::Atronach,
        Self::Lady,
        Self::Lord,
        Self::Lover,
        Self::Mage,
        Self::Ritual,
        Self::Serpent,
        Self::Shadow,
        Self::Steed,
        Self::Thief,
        Self::Tower,
        Self::Warrior,
        Self::Aetherius,
        Self::Dragon,
        Self::Jode,
        Self::Jone,
        Self::Magnus,
        Self::Shezarr,
        Self::Sithian,
    ];

    pub const fn is_heaven_stone(self) -> bool {
        matches!(
            self,
            Self::Aetherius
                | Self::Dragon
                | Self::Jode
                | Self::Jone
                | Self::Magnus
                | Self::Shezarr
                | Self::Sithian
        )
    }

    /// Required Renown (`Fame + Infamy`) for Heaven Stones (`10..=70`); `0` for Birthsign Stones
    /// [documented: UESP Oblivion:Magical_Stones].
    pub const fn required_renown(self) -> i32 {
        match self {
            Self::Jone => 10,
            Self::Jode => 20,
            Self::Sithian => 30,
            Self::Shezarr => 40,
            Self::Aetherius => 50,
            Self::Magnus => 60,
            Self::Dragon => 70,
            _ => 0,
        }
    }

    /// Display power name granted by this Doomstone.
    pub const fn power_name(self) -> &'static str {
        match self {
            Self::Apprentice => "Void Seed",
            Self::Atronach => "Arcane Well",
            Self::Lady => "Lady's Warding",
            Self::Lord => "Ysmir's Scales",
            Self::Lover => "Lover's Kiss",
            Self::Mage => "Magicka Well",
            Self::Ritual => "Mara's Milk",
            Self::Serpent => "Cobra's Dance",
            Self::Shadow => "Shadow's Embrace",
            Self::Steed => "Stallion's Sprint",
            Self::Thief => "Thief's Blessing",
            Self::Tower => "Warden Key",
            Self::Warrior => "Warrior's Blessing",
            Self::Aetherius => "Aetherius's Magicka",
            Self::Dragon => "Dragon's Dream",
            Self::Jode => "Jode's Blood",
            Self::Jone => "Jone's Shadow",
            Self::Magnus => "Magnus's Gift",
            Self::Shezarr => "Shezarr's Song",
            Self::Sithian => "Sithian's Web",
        }
    }
}

/// Returns `true` during Oblivion Doomstone night hours (`18:00..=24.0` or `0.0..=6.0`)
/// [documented: UESP Oblivion:Magical_Stones].
pub fn is_doomstone_night(game_hour: f32) -> bool {
    if !game_hour.is_finite() {
        return false;
    }
    let h = game_hour.rem_euclid(24.0);
    !(6.0..18.0).contains(&h)
}

/// Outcome of activating a Doomstone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DoomstoneOutcome {
    GrantedPower {
        stone: DoomstoneKind,
        replaced_birthsign_stone: Option<DoomstoneKind>,
    },
    DaytimeRejected,
    InsufficientRenown {
        have: i32,
        required: i32,
    },
}

/// Tracks active Birthsign Doomstone (max 1) and stacking Heaven Doomstones (up to 7).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DoomstoneTracker {
    pub active_birthsign_stone: Option<DoomstoneKind>,
    pub unlocked_heaven_stones: BTreeSet<DoomstoneKind>,
}

impl DoomstoneTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Activates `stone` at `game_hour` with `renown = fame + infamy`.
    /// Night-only (`6:00 PM - 6:00 AM`); daytime returns [`DoomstoneOutcome::DaytimeRejected`]
    /// (`"No stars shine upon the doomstone."`).
    pub fn activate(
        &mut self,
        stone: DoomstoneKind,
        game_hour: f32,
        fame: i32,
        infamy: i32,
    ) -> DoomstoneOutcome {
        if !is_doomstone_night(game_hour) {
            return DoomstoneOutcome::DaytimeRejected;
        }
        let renown = fame.saturating_add(infamy);
        let req = stone.required_renown();
        if renown < req {
            return DoomstoneOutcome::InsufficientRenown {
                have: renown,
                required: req,
            };
        }
        if stone.is_heaven_stone() {
            self.unlocked_heaven_stones.insert(stone);
            DoomstoneOutcome::GrantedPower {
                stone,
                replaced_birthsign_stone: None,
            }
        } else {
            let replaced = self.active_birthsign_stone.replace(stone);
            DoomstoneOutcome::GrantedPower {
                stone,
                replaced_birthsign_stone: replaced,
            }
        }
    }
}

/// The 3 wilderness Runestones (green runes) that conjure 5-minute Bound Armor + Weapon
/// [documented: UESP Oblivion:Magical_Stones].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum RunestoneKind {
    Hestra,
    Reman,
    SidriAshak,
}

/// Weapon class chosen by a Runestone (`Blade` if `blade > blunt`, else `Blunt` on tie!)
/// [documented: UESP Oblivion:Magical_Stones].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum RunestoneWeaponChoice {
    Blade,
    Blunt,
}

/// Outcome of activating a wilderness Runestone.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum RunestoneOutcome {
    Conjured {
        stone: RunestoneKind,
        weapon: RunestoneWeaponChoice,
        duration_secs: f32,
        conjuration_levels_gained: u8,
    },
    AlreadyUsedToday,
}

/// Tracks once-per-day (midnight reset) activation of the 3 wilderness Runestones.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunestoneTracker {
    last_used_day: BTreeMap<RunestoneKind, u32>,
}

impl RunestoneTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Activates `stone` on `current_day`: binds 5-minute Bound Armor + Bound Weapon
    /// (picking Blade vs Blunt by higher skill, tie = Blunt) and grants Conjuration XP.
    pub fn activate(
        &mut self,
        stone: RunestoneKind,
        current_day: u32,
        char_state: &mut OblivionCharacterState,
    ) -> RunestoneOutcome {
        if self.last_used_day.get(&stone).copied() == Some(current_day) {
            return RunestoneOutcome::AlreadyUsedToday;
        }
        self.last_used_day.insert(stone, current_day);
        let blade = char_state.skill(OblivionSkill::Blade);
        let blunt = char_state.skill(OblivionSkill::Blunt);
        let weapon = if blade > blunt {
            RunestoneWeaponChoice::Blade
        } else {
            RunestoneWeaponChoice::Blunt
        };
        let (_, gained) = apply_skill_use_event(char_state, SkillUseEvent::ConjurationCast);
        RunestoneOutcome::Conjured {
            stone,
            weapon,
            duration_secs: 300.0,
            conjuration_levels_gained: gained,
        }
    }
}

// ============================================================================
// Unit Tests
// ============================================================================

