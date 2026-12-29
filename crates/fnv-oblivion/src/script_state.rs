//! Pure-Rust Native Oblivion (TES4) script state & service outcome data types
//! decoupled from `fnv-game` so `fnv-game` edits do not re-expand these 9 serde derives
//! (including 55-field [`OblivionScriptState`]) on every rebuild.

use crate::systems::BarterQuote;
use fnv_sim::FormId;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Oblivion `Gold001` base item FormID (shared with FNV `Caps001`).
pub const GOLD_001: FormId = FormId(0x0000_000F);

/// A structured Oblivion `"Quest Updated"` banner emitted when `SetStage` executes a
/// stage entry with non-empty `CNAM` log text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OblivionQuestUpdate {
    pub quest: FormId,
    pub stage: i32,
    pub title: String,
    pub log: String,
}

/// A single persisted effect entry for a player-created Oblivion custom spell or enchantment.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct PersistedCustomEffect {
    pub sig: [u8; 4],
    pub magnitude_bits: u32,
    pub area: u32,
    pub duration: u32,
    pub range: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor_value: Option<u32>,
}

impl Eq for PersistedCustomEffect {}

/// Persistent definition of a player-created Oblivion custom spell stored on
/// [`OblivionScriptState`] so it survives save/reload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersistedCustomSpell {
    pub form_id: FormId,
    pub name: String,
    pub magicka_cost: u32,
    pub gold_cost: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub effects: Vec<PersistedCustomEffect>,
}

/// Persistent definition of a player-created Oblivion custom enchantment stored on
/// [`OblivionScriptState`] so it survives save/reload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersistedCustomEnchant {
    pub form_id: FormId,
    pub item_form_id: FormId,
    pub name: String,
    pub max_charge_bits: u32,
    pub charge_bits: u32,
    pub gold_cost: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub effects: Vec<PersistedCustomEffect>,
}

/// A message emitted by Oblivion `MessageBox` (`0x1000`), `Message` (`0x1059`),
/// or `EssentialDeathReload` (`0x114D`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OblivionMessage {
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub buttons: Vec<String>,
    pub is_box: bool,
    pub owner: String,
}

/// A player-door transfer authorized before the destination collision was loaded.
/// Keep the actor in its source space until a safe landing can be committed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompanionArrival {
    pub door: FormId,
    pub destination: FormId,
    pub origin: Option<FormId>,
    pub source_bits: [u32; 3],
    pub anchor_bits: [u32; 3],
    pub yaw_bits: u32,
    pub package: Option<FormId>,
    pub slot: usize,
    pub retry_ticks: u8,
}

/// A headless aimed Charm. FormId keys and fields use normal save remapping.
/// The live host owns its own actor timers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeadlessCharm {
    pub base: FormId,
    pub caster: FormId,
    pub source: FormId,
    pub effect: FormId,
    pub bonus: u8,
    pub remaining: std::time::Duration,
}

/// A direct Command spell delivered by the headless host. The recipient
/// is the map key. No authored AI fields are changed or saved as baselines.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeadlessCommand {
    pub base: FormId,
    pub caster: FormId,
    pub source: FormId,
    pub effect: FormId,
    pub remaining: std::time::Duration,
}

/// One committed ordinary random teleport pair. No cached landing or visit state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RandomDoorPair {
    pub exterior: FormId,
    pub interior: FormId,
}

/// Runtime state for Oblivion-only OBScript commands.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OblivionScriptState {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub random_doors: Vec<RandomDoorPair>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub headless_charms: BTreeMap<FormId, HeadlessCharm>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub headless_commands: BTreeMap<FormId, HeadlessCommand>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub companion_arrivals: BTreeMap<FormId, CompanionArrival>,
    pub messages: Vec<OblivionMessage>,
    pub menu_requests: Vec<String>,
    pub fame: i32,
    pub infamy: i32,
    #[serde(default, skip_serializing_if = "is_zero_i32")]
    pub crime_gold: i32,
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub jailed_count: u32,
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub fines_paid: u32,
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub stolen_fines_paid: u32,
    #[serde(default, skip_serializing_if = "is_zero_i32")]
    pub amount_sold_stolen: i32,
    #[serde(default, skip_serializing_if = "is_zero_i32")]
    pub investment_gold: i32,
    #[serde(default, skip_serializing_if = "is_false")]
    pub in_se_world: bool,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub closed_gates: BTreeSet<FormId>,
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub current_gate_closed_count: u32,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub expelled_factions: BTreeSet<FormId>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub faction_murder: BTreeMap<FormId, i32>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub faction_attack: BTreeMap<FormId, i32>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub faction_steal: BTreeMap<FormId, i32>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub riding_horse: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_ridden_horse: Option<FormId>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub actor_copies: BTreeSet<FormId>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub force_run_actors: BTreeSet<FormId>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub door_default_open: BTreeMap<FormId, bool>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub active_magic_shaders: BTreeMap<FormId, FormId>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub is_vampire: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub vampire_has_fed: bool,
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub vampire_feed_count: u32,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub vampire_actors: BTreeSet<FormId>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub show_quest_items: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub show_quest_items_override: Option<bool>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub show_dialog_subtitles: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub show_dialog_subtitles_override: Option<bool>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub no_rumors_actors: BTreeSet<FormId>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub rigid_body_mass_bits: BTreeMap<FormId, u32>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub actor_refraction_bits: BTreeMap<FormId, u32>,
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub refresh_topic_list_count: u32,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub pos_world_targets: BTreeMap<FormId, FormId>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub linked_pathpoints_enabled: BTreeMap<FormId, bool>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub stolen_items: BTreeMap<FormId, i32>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub hostile_guards: BTreeSet<FormId>,
    #[serde(default, skip_serializing_if = "is_zero_u8")]
    pub training_sessions_this_level: u8,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub owned_horses: BTreeSet<FormId>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub completed_daily_packages: BTreeSet<FormId>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub actor_class_overrides: BTreeMap<FormId, FormId>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub known_crimes: BTreeSet<(i32, FormId, FormId)>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub diseased_actors: BTreeSet<FormId>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub player_in_jail: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub turn_arrest: bool,
    #[serde(default, skip_serializing_if = "is_zero_i32")]
    pub last_bribe_amount: i32,
    #[serde(default, skip_serializing_if = "is_zero_i32")]
    pub last_persuasion_delta: i32,
    #[serde(default, skip_serializing_if = "is_zero_i32")]
    pub service_refusal_reason: i32,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub yielding_actors: BTreeSet<FormId>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub quest_updates: Vec<OblivionQuestUpdate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jail_cell_override: Option<FormId>,
    /// Independent chargen/runtime Magicka bonus sources (stored as `f32::to_bits`
    /// to preserve `Eq` on `OblivionScriptState`) so Race, Birthsign, and active
    /// effects never clobber one another [documented: UESP Oblivion:Magicka].
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub race_magicka_bonus_bits: u32,
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub birthsign_magicka_bonus_bits: u32,
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub effect_magicka_bonus_bits: u32,
    /// Independent racial base attributes (before class `+5` favored bonuses) so
    /// re-picking Race or Class at the sewer exit recomputes cleanly without
    /// stacking or clobbering.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub race_base_attributes: Option<[u8; 8]>,
    /// Whether class favored-attribute bonuses have already been applied (covers
    /// both named standard classes and custom classes where `state.class` is `None`).
    #[serde(default, skip_serializing_if = "is_false")]
    pub class_bonuses_applied: bool,
    /// Persistent player-created custom spells (Spellmaking Altar).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub custom_spells: Vec<PersistedCustomSpell>,
    /// Persistent player-created custom enchantments (Enchanting Altar).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub custom_enchants: Vec<PersistedCustomEnchant>,
    /// Set when a scripted `Cast` (`AltarNine` / `CUDI`) or Chapel Altar activation cures
    /// active Oblivion diseases on the player; consumed by `sync_player_passive_diseases` (`B59`).
    #[serde(default, skip_serializing_if = "is_false")]
    pub pending_disease_cure: bool,
    /// Pending prison sentence length (in game days, `>= 1`) recorded when sent to jail
    /// and advanced on `GameDaysPassed` when serving the sentence on the jail bedroll (`B44`).
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub pending_jail_days: u32,
    /// References explicitly locked at runtime by OBScript `Lock` (cleared on `Unlock`,
    /// key unlock, or lockpicking) so scripted `Lock 100` doors remain locked even when
    /// carrying faction ownership (`B291`).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub script_locked_refs: BTreeSet<FormId>,
    /// Canonical `BOOK` base FormIDs whose TES4 `+1` skill-book bonus has already been
    /// granted to the player so re-reading (including across save/load) is idempotent (`B292`).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub read_skill_books: BTreeSet<FormId>,
}

fn is_zero_u8(v: &u8) -> bool {
    *v == 0
}

fn is_zero_i32(v: &i32) -> bool {
    *v == 0
}

fn is_zero_u32(v: &u32) -> bool {
    *v == 0
}

fn is_false(v: &bool) -> bool {
    !*v
}

impl OblivionScriptState {
    pub fn is_empty(&self) -> bool {
        self.headless_charms.is_empty()
            && self.headless_commands.is_empty()
            && self.random_doors.is_empty()
            && self.companion_arrivals.is_empty()
            && self.messages.is_empty()
            && self.menu_requests.is_empty()
            && self.fame == 0
            && self.infamy == 0
            && self.crime_gold == 0
            && self.jailed_count == 0
            && self.fines_paid == 0
            && self.stolen_fines_paid == 0
            && self.amount_sold_stolen == 0
            && self.investment_gold == 0
            && !self.in_se_world
            && self.closed_gates.is_empty()
            && self.current_gate_closed_count == 0
            && self.expelled_factions.is_empty()
            && self.faction_murder.is_empty()
            && self.faction_attack.is_empty()
            && self.faction_steal.is_empty()
            && !self.riding_horse
            && self.last_ridden_horse.is_none()
            && self.actor_copies.is_empty()
            && self.force_run_actors.is_empty()
            && !self.pending_disease_cure
            && self.pending_jail_days == 0
            && self.script_locked_refs.is_empty()
            && self.read_skill_books.is_empty()
            && self.door_default_open.is_empty()
            && self.active_magic_shaders.is_empty()
            && !self.is_vampire
            && !self.vampire_has_fed
            && self.vampire_feed_count == 0
            && self.vampire_actors.is_empty()
            && !self.show_quest_items
            && self.show_quest_items_override.is_none()
            && !self.show_dialog_subtitles
            && self.show_dialog_subtitles_override.is_none()
            && self.no_rumors_actors.is_empty()
            && self.rigid_body_mass_bits.is_empty()
            && self.actor_refraction_bits.is_empty()
            && self.refresh_topic_list_count == 0
            && self.pos_world_targets.is_empty()
            && self.linked_pathpoints_enabled.is_empty()
            && self.stolen_items.is_empty()
            && self.hostile_guards.is_empty()
            && self.training_sessions_this_level == 0
            && self.owned_horses.is_empty()
            && self.completed_daily_packages.is_empty()
            && self.actor_class_overrides.is_empty()
            && self.known_crimes.is_empty()
            && self.diseased_actors.is_empty()
            && !self.player_in_jail
            && !self.turn_arrest
            && self.last_bribe_amount == 0
            && self.last_persuasion_delta == 0
            && self.service_refusal_reason == 0
            && self.yielding_actors.is_empty()
            && self.quest_updates.is_empty()
            && self.jail_cell_override.is_none()
            && self.race_magicka_bonus_bits == 0
            && self.birthsign_magicka_bonus_bits == 0
            && self.effect_magicka_bonus_bits == 0
            && self.race_base_attributes.is_none()
            && !self.class_bonuses_applied
            && self.custom_spells.is_empty()
            && self.custom_enchants.is_empty()
    }

    /// Inserts or replaces a persisted custom spell definition keyed by `form_id`.
    pub fn record_custom_spell(&mut self, def: PersistedCustomSpell) {
        if let Some(existing) = self.custom_spells.iter_mut().find(|s| s.form_id == def.form_id) {
            *existing = def;
        } else {
            self.custom_spells.push(def);
        }
    }

    /// Inserts or replaces a persisted custom enchantment definition keyed by `form_id`.
    pub fn record_custom_enchant(&mut self, def: PersistedCustomEnchant) {
        if let Some(existing) = self.custom_enchants.iter_mut().find(|e| e.form_id == def.form_id) {
            *existing = def;
        } else {
            self.custom_enchants.push(def);
        }
    }

    pub fn race_magicka_bonus(&self) -> f32 {
        f32::from_bits(self.race_magicka_bonus_bits)
    }

    pub fn set_race_magicka_bonus(&mut self, value: f32) {
        self.race_magicka_bonus_bits = if value.is_finite() { value.max(0.0) } else { 0.0 }.to_bits();
    }

    pub fn birthsign_magicka_bonus(&self) -> f32 {
        f32::from_bits(self.birthsign_magicka_bonus_bits)
    }

    pub fn set_birthsign_magicka_bonus(&mut self, value: f32) {
        self.birthsign_magicka_bonus_bits = if value.is_finite() { value.max(0.0) } else { 0.0 }.to_bits();
    }

    pub fn effect_magicka_bonus(&self) -> f32 {
        f32::from_bits(self.effect_magicka_bonus_bits)
    }

    pub fn set_effect_magicka_bonus(&mut self, value: f32) {
        self.effect_magicka_bonus_bits = if value.is_finite() { value.max(0.0) } else { 0.0 }.to_bits();
    }

    pub fn total_magicka_bonus(&self) -> f32 {
        self.race_magicka_bonus() + self.birthsign_magicka_bonus() + self.effect_magicka_bonus()
    }

    pub fn rigid_body_mass(&self, reference: FormId) -> Option<f32> {
        self.rigid_body_mass_bits.get(&reference).copied().map(f32::from_bits)
    }

    pub fn actor_refraction(&self, reference: FormId) -> Option<f32> {
        self.actor_refraction_bits.get(&reference).copied().map(f32::from_bits)
    }
}

/// Interactive Oblivion menu/service windows queued via `menu_requests`
/// (`oblivion_scripts.rs`) or console commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum OblivionMenuKind {
    RaceMenu,
    ClassMenu,
    BirthsignMenu,
    SpellMaking,
    Enchantment,
    Alchemy,
    Barter,
    Training,
    Repair,
    Recharge,
}

impl OblivionMenuKind {
    /// Canonical request string pushed to `OblivionScriptState::menu_requests`.
    pub const fn request_name(self) -> &'static str {
        match self {
            Self::RaceMenu => "RaceMenu",
            Self::ClassMenu => "ClassMenu",
            Self::BirthsignMenu => "BirthsignMenu",
            Self::SpellMaking => "SpellmakingMenu",
            Self::Enchantment => "EnchantmentMenu",
            Self::Alchemy => "AlchemyMenu",
            Self::Barter => "BarterMenu",
            Self::Training => "TrainingMenu",
            Self::Repair => "RepairMenu",
            Self::Recharge => "RechargeMenu",
        }
    }

    /// Parses a menu request name (case-insensitive) emitted by Oblivion scripts
    /// or console commands.
    pub fn from_request_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "racemenu" => Some(Self::RaceMenu),
            "classmenu" => Some(Self::ClassMenu),
            "birthsignmenu" => Some(Self::BirthsignMenu),
            "spellmakingmenu" | "spellmaking" => Some(Self::SpellMaking),
            "enchantmentmenu" | "enchantment" | "enchantingmenu" => Some(Self::Enchantment),
            "alchemymenu" | "alchemy" => Some(Self::Alchemy),
            "bartermenu" | "barter" => Some(Self::Barter),
            "trainingmenu" | "training" => Some(Self::Training),
            "repairmenu" | "repair" => Some(Self::Repair),
            "rechargemenu" | "recharge" => Some(Self::Recharge),
            _ => None,
        }
    }
}

/// Outcome of an inventory-backed barter transaction.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum BarterServiceOutcome {
    NotOblivion,
    InvalidQuantity,
    HaggleRejected {
        quote: BarterQuote,
    },
    InsufficientPlayerGold {
        owed: i32,
        available: i32,
    },
    InsufficientMerchantGold {
        owed: i32,
        available: i32,
    },
    InsufficientStock {
        requested: i32,
        available: i32,
    },
    Completed {
        quote: BarterQuote,
        item: FormId,
        quantity: i32,
        gold_transferred: i32,
        mercantile_levels_gained: u8,
    },
}

/// Outcome of a repair-hammer or blacksmith service repair.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum RepairOutcome {
    NotOblivion,
    NoHammer,
    RequiresJourneymanArmorer,
    AlreadyRepaired {
        condition: f32,
        max_condition: f32,
    },
    InsufficientGold {
        cost: i32,
        available: i32,
    },
    Repaired {
        new_condition: f32,
        restored: f32,
        hammer_broke: bool,
        gold_paid: i32,
        armorer_levels_gained: u8,
    },
}

#[test]
fn ordinary_tnam_legacy_and_minimal_save() {
    let legacy = serde_json::to_value(OblivionScriptState::default()).unwrap();
    assert!(legacy.get("random_doors").is_none());
    let mut state: OblivionScriptState = serde_json::from_value(legacy).unwrap();
    assert!(state.is_empty());
    let pair = RandomDoorPair { exterior: FormId(20_101), interior: FormId(20_102) };
    state.random_doors.push(pair);
    assert!(!state.is_empty());
    let row = serde_json::to_value(&state).unwrap();
    assert_eq!(row["random_doors"][0].as_object().unwrap().len(), 2);
    assert_eq!(serde_json::from_value::<OblivionScriptState>(row).unwrap().random_doors, [pair]);
}
