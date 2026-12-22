//! Oblivion (TES4) OBScript command and CTDA condition runtime handlers.
//!
//! Strictly gated on `Game::is_oblivion()` (`HeaderFormat::Tes4`) so Fallout: New Vegas
//! and TTW opcodes (`0x1059` `ShowMessage`, `0x10DB` `GetAnimAction`, `0x1075`
//! `GetMajorCrimeCount`, `0x10C0` `GetIgnoreCrime`, CTDA `224` `GetVATSMode`, etc.)
//! are completely unaffected.

use crate::cond::Condition;
use crate::functions::{Args, Ctx};
use crate::game::{FormlessBox, Game, MessageBox};
use crate::oblivion_rpg::{OblivionSkill, BASE_SKILL_MAX, CLASS_FLAG_GUARD};
use crate::trace::EventKind;
use fnv_script::oblivion as op;
use fnv_script::vm::{ArgValue, Value};
use fnv_sim::FormId;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Oblivion `Gold001` base item FormID (shared with FNV `Caps001`).
pub const GOLD_001: FormId = FormId(0x0000_000F);

/// Default radius (game units) within which the player counts as "near" for
/// `IsContinuingPackagePCNear` when `fAIPackageContinueIfPCNearRadius` is absent.
const DEFAULT_CONTINUE_PC_NEAR_RADIUS: f32 = 512.0;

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

/// Runtime state for Oblivion-only OBScript commands.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OblivionScriptState {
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
    #[serde(default, skip_serializing_if = "is_false")]
    pub show_dialog_subtitles: bool,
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
    /// Whether the `CGSewerExitGate01` final review prompt is currently active.
    #[serde(default, skip_serializing_if = "is_false")]
    pub sewer_exit_review_open: bool,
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
        self.messages.is_empty()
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
            && self.door_default_open.is_empty()
            && self.active_magic_shaders.is_empty()
            && !self.is_vampire
            && !self.vampire_has_fed
            && self.vampire_feed_count == 0
            && self.vampire_actors.is_empty()
            && !self.show_quest_items
            && !self.show_dialog_subtitles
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
            && !self.sewer_exit_review_open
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

fn arg_form(args: &[ArgValue], index: usize) -> Option<FormId> {
    match args.get(index) {
        Some(ArgValue::Value(Value::Ref(id))) if *id != 0 => Some(FormId(*id)),
        _ => None,
    }
}

fn arg_i32(args: &[ArgValue], index: usize) -> i32 {
    match args.get(index) {
        Some(ArgValue::Value(v)) => v.num().round() as i32,
        Some(ArgValue::Int32(n)) => *n,
        Some(ArgValue::Enum(c)) => i32::from(*c),
        _ => 0,
    }
}

fn arg_f64(args: &[ArgValue], index: usize) -> f64 {
    match args.get(index) {
        Some(ArgValue::Value(v)) => v.num(),
        Some(ArgValue::Int32(n)) => f64::from(*n),
        Some(ArgValue::Enum(c)) => f64::from(*c),
        _ => 0.0,
    }
}

fn arg_code(args: &[ArgValue], index: usize) -> Option<i32> {
    match args.get(index) {
        Some(ArgValue::Enum(c)) => Some(i32::from(*c)),
        Some(ArgValue::Value(v)) => Some(v.num().round() as i32),
        Some(ArgValue::Int32(n)) => Some(*n),
        _ => None,
    }
}

fn arg_str(args: &[ArgValue], index: usize) -> String {
    match args.get(index) {
        Some(ArgValue::Str(s)) => s.clone(),
        _ => String::new(),
    }
}

fn is_birthsign(g: &Game, form: Option<FormId>) -> f64 {
    let Some(want) = form else { return 0.0 };
    if g.player.oblivion.as_ref().and_then(|o| o.birthsign) == Some(want) {
        1.0
    } else {
        0.0
    }
}

fn is_class(g: &Game, on: Option<FormId>, form: Option<FormId>) -> f64 {
    let Some(want) = form else { return 0.0 };
    let who = on.unwrap_or(FormId::PLAYER_REF);
    if let Some(&override_class) = g.oblivion_scripts.actor_class_overrides.get(&who) {
        return if override_class == want { 1.0 } else { 0.0 };
    }
    if who == FormId::PLAYER_REF && g.player.oblivion.as_ref().and_then(|o| o.class) == Some(want) {
        return 1.0;
    }
    if g.traits_class(who) == Some(want) {
        1.0
    } else {
        0.0
    }
}

fn is_shield_out(g: &Game, on: Option<FormId>) -> f64 {
    const TES4_SHIELD_BIPED_BIT: u32 = 1 << 13;
    let who = on.unwrap_or(FormId::PLAYER_REF);
    let Ok(inv) = g.world.inspect_inventory(who) else {
        return 0.0;
    };
    let equipped = inv.equipped_iter().any(|item| {
        g.world.forms.sig(item).as_ref() == Some(b"ARMO")
            && g.world.forms.item(item).and_then(|d| d.slots).is_some_and(|s| s & TES4_SHIELD_BIPED_BIT != 0)
    });
    if equipped {
        1.0
    } else {
        0.0
    }
}

fn is_diseased(g: &Game, on: Option<FormId>) -> f64 {
    let who = on.unwrap_or(FormId::PLAYER_REF);
    if g.oblivion_scripts.diseased_actors.contains(&who) {
        1.0
    } else {
        0.0
    }
}

fn get_crime_known(g: &Game, crime_type: i32, criminal: Option<FormId>, victim: Option<FormId>) -> f64 {
    let who = criminal.unwrap_or(FormId::PLAYER_REF);
    let found = match victim {
        Some(v) => g.oblivion_scripts.known_crimes.contains(&(crime_type, who, v)),
        None => g.oblivion_scripts.known_crimes.iter().any(|&(t, c, _)| t == crime_type && c == who),
    };
    if found {
        1.0
    } else {
        0.0
    }
}

fn get_crime(g: &Game, criminal: Option<FormId>, crime_type: i32) -> f64 {
    let who = criminal.unwrap_or(FormId::PLAYER_REF);
    if g.oblivion_scripts.known_crimes.iter().any(|&(t, c, _)| c == who && t == crime_type) {
        1.0
    } else {
        0.0
    }
}

fn class_specialization(g: &Game) -> f64 {
    g.player.oblivion.as_ref().map(|o| o.specialization.as_u32() as f64).unwrap_or(0.0)
}

fn is_guard(g: &Game, on: Option<FormId>) -> f64 {
    let Some(actor) = on else { return 0.0 };
    let base = g.world.placed.get(actor).map(|p| p.base).unwrap_or(actor);
    let Some(class_id) = g.data.actors.get(&base).and_then(|d| d.class) else {
        return 0.0;
    };
    let flags = g.data.class_flags.get(&class_id).copied().unwrap_or(0);
    if flags & CLASS_FLAG_GUARD != 0 {
        1.0
    } else {
        0.0
    }
}

fn gold_count(g: &mut Game, on: Option<FormId>) -> i32 {
    let who = on.unwrap_or(FormId::PLAYER_REF);
    g.world.item_count(who, GOLD_001).unwrap_or(0).max(0)
}

fn clothing_value(g: &Game, on: Option<FormId>) -> f64 {
    let who = on.unwrap_or(FormId::PLAYER_REF);
    let Ok(inv) = g.world.inspect_inventory(who) else {
        return 0.0;
    };
    let mut total = 0i64;
    for item in inv.equipped_iter() {
        if matches!(g.world.forms.sig(item).as_ref(), Some(b"CLOT") | Some(b"ARMO")) {
            if let Some(val) = g.world.forms.item(item).and_then(|d| d.value) {
                total = total.saturating_add(i64::from(val));
            }
        }
    }
    total as f64
}

fn is_torch_out(g: &Game, on: Option<FormId>) -> f64 {
    let who = on.unwrap_or(FormId::PLAYER_REF);
    let Ok(inv) = g.world.inspect_inventory(who) else {
        return 0.0;
    };
    let lit = inv.equipped_iter().any(|item| g.world.forms.sig(item).as_ref() == Some(b"LIGH"));
    if lit {
        1.0
    } else {
        0.0
    }
}

fn same_race(g: &Game, on: Option<FormId>, other: Option<FormId>) -> f64 {
    let Some(me) = on else { return 0.0 };
    let target = other.unwrap_or(FormId::PLAYER_REF);
    let (Some(a), Some(b)) = (g.actor_race(me), g.actor_race(target)) else {
        return 0.0;
    };
    if a == b {
        1.0
    } else {
        0.0
    }
}

fn is_riding_horse(g: &Game, on: Option<FormId>) -> f64 {
    if on.is_none() || on == Some(FormId::PLAYER_REF) {
        if g.oblivion_scripts.riding_horse {
            1.0
        } else {
            0.0
        }
    } else {
        0.0
    }
}

fn is_players_last_ridden_horse(g: &Game, on: Option<FormId>) -> f64 {
    match (on, g.oblivion_scripts.last_ridden_horse) {
        (Some(r), Some(last)) if r == last => 1.0,
        _ => 0.0,
    }
}

/// Bounty ceiling above which Oblivion guards refuse "Pay Gold" (`>= 5000g`)
/// [documented: UESP Oblivion:Crime].
pub const MAX_PAYABLE_CRIME_GOLD: i32 = 5000;

fn can_pay_crime_gold(g: &mut Game) -> f64 {
    let bounty = g.oblivion_scripts.crime_gold;
    if bounty >= MAX_PAYABLE_CRIME_GOLD {
        return 0.0;
    }
    let gold = gold_count(g, Some(FormId::PLAYER_REF));
    if gold >= bounty {
        1.0
    } else {
        0.0
    }
}

fn is_turn_arrest(g: &Game) -> f64 {
    if g.oblivion_scripts.turn_arrest || g.is_actor_yielding(FormId::PLAYER_REF) {
        1.0
    } else {
        0.0
    }
}

fn pc_vampire_global(g: &Game) -> Option<f32> {
    let (id, _) = g.world.forms.global_by_edid("PCVampire")?;
    g.world.global(id).ok()
}

fn is_vampire_actor(g: &Game, on: Option<FormId>) -> f64 {
    let who = on.unwrap_or(FormId::PLAYER_REF);
    if who == FormId::PLAYER_REF {
        // [documented: UESP CS GetVampire / PCVampire]
        // PCVampire: 0 = no vampire, 1..=4 = vampirism stage, -1 = permanently cured.
        // GetVampire returns 1.0 when vampirism is active, 0.0 otherwise.
        if let Some(pcv) = pc_vampire_global(g) {
            return if pcv > 0.0 { 1.0 } else { 0.0 };
        }
        let active = g.oblivion_scripts.is_vampire
            || g.oblivion_world.vampirism.stage != crate::oblivion_living_world::VampirismStage::None;
        if active { 1.0 } else { 0.0 }
    } else if g.oblivion_scripts.vampire_actors.contains(&who) {
        1.0
    } else {
        0.0
    }
}

/// TES4 `HasVampireFed` (`0x10E3`): returns 1 if the player's vampire-fed flag is set
/// and clears it atomically; returns 0 for non-player actors
/// [documented: UESP CS HasVampireFed].
fn take_has_vampire_fed(g: &mut Game, on: Option<FormId>) -> f64 {
    if on.is_some_and(|r| r != FormId::PLAYER_REF) {
        return 0.0;
    }
    if pc_vampire_global(g).is_some_and(|pcv| pcv < 0.0) {
        g.oblivion_scripts.vampire_has_fed = false;
        return 0.0;
    }
    if std::mem::take(&mut g.oblivion_scripts.vampire_has_fed) {
        1.0
    } else {
        0.0
    }
}

/// TES4 `GetWeaponAnimType` (`0x106D` / `CI 109`): 0=H2H/Staff, 1=1H, 2=2H, 3=Bow
/// [documented: UESP CS GetWeaponAnimType].
fn get_weapon_anim_type(g: &mut Game, on: Option<FormId>) -> f64 {
    let who = on.unwrap_or(FormId::PLAYER_REF);
    let Some(weapon) = crate::functions::items::equipped_weapon(g, who) else {
        return 0.0;
    };
    g.data.weapon_anim_types.get(&weapon).copied().unwrap_or(0) as f64
}

fn faction_murder_of(g: &Game, faction: Option<FormId>) -> f64 {
    let Some(f) = faction else { return 0.0 };
    f64::from(g.oblivion_scripts.faction_murder.get(&f).copied().unwrap_or(0))
}

fn faction_steal_of(g: &Game, faction: Option<FormId>) -> f64 {
    let Some(f) = faction else { return 0.0 };
    f64::from(g.oblivion_scripts.faction_steal.get(&f).copied().unwrap_or(0))
}

fn faction_attack_of(g: &Game, faction: Option<FormId>) -> f64 {
    let Some(f) = faction else { return 0.0 };
    f64::from(g.oblivion_scripts.faction_attack.get(&f).copied().unwrap_or(0))
}

fn is_yielding(g: &Game, on: Option<FormId>) -> f64 {
    let who = on.unwrap_or(FormId::PLAYER_REF);
    if g.is_actor_yielding(who) {
        1.0
    } else {
        0.0
    }
}

fn is_continuing_package_pc_near(g: &Game, on: Option<FormId>) -> f64 {
    let Some(who) = on else { return 0.0 };
    let Some(pkg_id) = g.extra.get(&who).and_then(|e| e.current_package) else {
        return 0.0;
    };
    let Some(def) = g.package_def(&pkg_id) else {
        return 0.0;
    };
    if def.flags & crate::package::flags::CONTINUE_IF_PC_NEAR == 0 {
        return 0.0;
    }
    let (Some(actor_state), Some(pc_state)) = (g.world.peek(who), g.world.peek(FormId::PLAYER_REF)) else {
        return 0.0;
    };
    let same_place = match (actor_state.cell, pc_state.cell) {
        (Some(a), Some(b)) if a == b => true,
        (Some(_), Some(_)) => {
            let aw = g.world.worldspace_of(who);
            aw.is_some() && aw == g.world.worldspace_of(FormId::PLAYER_REF)
        }
        _ => false,
    };
    if !same_place {
        return 0.0;
    }
    let radius = g
        .world
        .setting_f32("fAIPackageContinueIfPCNearRadius")
        .filter(|r| r.is_finite() && *r > 0.0)
        .unwrap_or(DEFAULT_CONTINUE_PC_NEAR_RADIUS);
    let dx = actor_state.pos[0] - pc_state.pos[0];
    let dy = actor_state.pos[1] - pc_state.pos[1];
    let dz = actor_state.pos[2] - pc_state.pos[2];
    if (dx * dx + dy * dy + dz * dz).sqrt() <= radius {
        1.0
    } else {
        0.0
    }
}

fn is_se_worldspace(world: FormId) -> bool {
    matches!(
        world,
        crate::oblivion_dlc::WRLD_SE_WORLD
            | crate::oblivion_dlc::WRLD_SE_THE_FRINGE
            | crate::oblivion_dlc::WRLD_SE_THE_FRINGE_ORDERED
            | crate::oblivion_dlc::WRLD_SE_BLISS
            | crate::oblivion_dlc::WRLD_SE_CRUCIBLE
            | crate::oblivion_dlc::WRLD_SE_PALACE
    )
}

fn resolve_world_cell(g: &Game, world: FormId, pos: [f32; 3]) -> Option<FormId> {
    g.world.placed.world_cell_at(world, pos).or_else(|| {
        g.world
            .placed
            .cell_world
            .iter()
            .find_map(|(&cell, &w)| (w == world).then_some(cell))
    })
}

fn pay_fine(g: &mut Game, thief: bool) {
    let owed = g.oblivion_scripts.crime_gold.max(0);
    if owed > 0 {
        let have = gold_count(g, Some(FormId::PLAYER_REF));
        let take = owed.min(have);
        if take > 0 {
            let _ = g.world.remove_item(FormId::PLAYER_REF, GOLD_001, take);
        }
    }
    if !thief {
        let _ = crate::oblivion_systems::confiscate_stolen_to_evidence(g);
    }
    g.oblivion_scripts.crime_gold = 0;
    if thief {
        g.oblivion_scripts.stolen_fines_paid = g.oblivion_scripts.stolen_fines_paid.saturating_add(1);
    } else {
        g.oblivion_scripts.fines_paid = g.oblivion_scripts.fines_paid.saturating_add(1);
        // Canonical Oblivion `Pay Gold`: teleport player outside the hold's prison/castle
        // (e.g., Imperial Prison District `(37098.34, 78022.72, 3181.46)`, `B44`).
        let _ = crate::oblivion_systems::teleport_player_to_prison_exterior(g);
    }
}

/// Formats an Oblivion `Message` / `MessageBox` string by substituting `ArgValue::Vars`
/// into printf-style specifiers (`%.0f`, `%.2f`, etc.) so notices never render raw `%.0f` (`B44`).
pub fn format_oblivion_script_text(args: &[ArgValue]) -> String {
    let raw = arg_str(args, 0);
    let Some(ArgValue::Vars(vars)) = args.get(1) else {
        return raw;
    };
    if vars.is_empty() || !raw.contains('%') {
        return raw;
    }
    let nums: Vec<f64> = vars.iter().map(|v| v.num()).collect();
    crate::functions::misc::format_message(&raw, &nums).unwrap_or(raw)
}

/// Evaluates Oblivion-specific `CTDA` / `CTDT` condition indices.
/// Returns `Some(value)` when handled by the Oblivion overlay, `None` to fall through
/// to shared FNV/TES4 condition evaluation.
pub(crate) fn condition_value(g: &mut Game, c: &Condition, on: Option<FormId>, _label: &str) -> Option<f64> {
    if !g.is_oblivion() {
        return None;
    }
    match c.function {
        op::CTDA_GET_DISEASE => Some(is_diseased(g, on)),
        op::CTDA_GET_VAMPIRE => Some(is_vampire_actor(g, on)),
        op::CTDA_GET_CLOTHING_VALUE => Some(clothing_value(g, on)),
        op::CTDA_SAME_RACE => Some(same_race(g, on, arg_form(&c.params, 0))),
        op::CTDA_GET_GOLD => Some(f64::from(gold_count(g, on))),
        op::CTDA_IS_TORCH_OUT => Some(is_torch_out(g, on)),
        op::CTDA_IS_SHIELD_OUT => Some(is_shield_out(g, on)),
        op::CTDA_IS_YIELDING => Some(is_yielding(g, on)),
        op::CTDA_GET_WEAPON_ANIM_TYPE => Some(get_weapon_anim_type(g, on)),
        op::CTDA_GET_CRIME_GOLD => Some(f64::from(g.oblivion_scripts.crime_gold)),
        op::CTDA_GET_CRIME => Some(get_crime(g, arg_form(&c.params, 0), arg_i32(&c.params, 1))),
        op::CTDA_IS_GUARD => Some(is_guard(g, on)),
        op::CTDA_CAN_PAY_CRIME_GOLD => Some(can_pay_crime_gold(g)),
        op::CTDA_GET_PC_IS_CLASS => Some(is_class(g, Some(FormId::PLAYER_REF), arg_form(&c.params, 0))),
        op::CTDA_SAME_RACE_AS_PC => Some(same_race(g, on, Some(FormId::PLAYER_REF))),
        op::CTDA_IS_PLAYER_IN_JAIL => Some(if g.oblivion_scripts.player_in_jail { 1.0 } else { 0.0 }),
        op::CTDA_GET_AMOUNT_SOLD_STOLEN => Some(f64::from(g.oblivion_scripts.amount_sold_stolen)),
        op::CTDA_GET_PC_FACTION_MURDER => Some(faction_murder_of(g, arg_form(&c.params, 0))),
        op::CTDA_GET_PC_FACTION_STEAL => Some(faction_steal_of(g, arg_form(&c.params, 0))),
        op::CTDA_GET_IS_BIRTHSIGN => Some(is_birthsign(g, arg_form(&c.params, 0))),
        op::CTDA_GET_BRIBE_AMOUNT => Some(f64::from(g.oblivion_scripts.last_bribe_amount)),
        op::CTDA_GET_IS_CLASS => Some(is_class(g, on, arg_form(&c.params, 0))),
        op::CTDA_GET_PC_IS_CLASS_SPEC => Some(class_specialization(g)),
        op::CTDA_GET_PC_FAME => Some(f64::from(g.oblivion_scripts.fame)),
        op::CTDA_GET_PC_INFAMY => Some(f64::from(g.oblivion_scripts.infamy)),
        op::CTDA_GET_INVESTMENT_GOLD => Some(f64::from(g.oblivion_scripts.investment_gold)),
        op::CTDA_GET_LAST_PERSUASION => Some(f64::from(g.oblivion_scripts.last_persuasion_delta)),
        op::CTDA_IS_CONTINUING_PACKAGE_PC_NEAR => Some(is_continuing_package_pc_near(g, on)),
        op::CTDA_GET_SERVICE_REFUSAL => Some(f64::from(g.oblivion_scripts.service_refusal_reason)),
        op::CTDA_IS_RIDING_HORSE => Some(is_riding_horse(g, on)),
        op::CTDA_IS_TURN_ARREST => Some(is_turn_arrest(g)),
        op::CTDA_IS_PLAYERS_LAST_RIDDEN_HORSE => Some(is_players_last_ridden_horse(g, on)),
        op::CTDA_GET_PLAYER_IN_SE_WORLD => Some(if g.oblivion_scripts.in_se_world { 1.0 } else { 0.0 }),
        _ => None,
    }
}

/// Dispatches Oblivion-specific OBScript opcodes.
/// Returns `Some(result)` when handled by the Oblivion overlay, `None` to fall through
/// to shared FNV/TES4 function dispatch.
pub(crate) fn dispatch_function(g: &mut Game, ctx: &Ctx, args: &[ArgValue]) -> Option<Result<Value, String>> {
    if !g.is_oblivion() {
        return None;
    }
    let subject = ctx.on.or(ctx.self_ref);
    match ctx.opcode {
        op::OP_MESSAGE_BOX => {
            let text = format_oblivion_script_text(args);
            // args[1] is ArgValue::Vars(format_vars); args[2..] are literal button strings.
            let buttons: Vec<String> = args
                .iter()
                .skip(2)
                .filter_map(|a| match a {
                    ArgValue::Str(s) => Some(s.clone()),
                    _ => None,
                })
                .collect();
            let owner = MessageBox::owner_of(ctx.inst, &ctx.unit);
            g.oblivion_scripts.messages.push(OblivionMessage {
                text: text.clone(),
                buttons: buttons.clone(),
                is_box: true,
                owner: owner.clone(),
            });
            // Oblivion `MessageBox "text"` with no explicit buttons still shows a single
            // "OK" popup; multi-button boxes MUST wait for player choice (`pressed: None`).
            let labels = if buttons.is_empty() {
                vec!["OK".to_string()]
            } else {
                buttons
            };
            let button_count = labels.len();
            g.emit(EventKind::MessageShown {
                message: FormId(0),
                text: Some(text),
                buttons: labels.clone(),
                hidden: Vec::new(),
            });
            let mut state = MessageBox {
                message: FormId(0),
                buttons: button_count,
                pressed: None,
                owner: Some(owner),
                hidden: Vec::new(),
            };
            if !g.cfg.modal_message_boxes {
                // Explicit non-modal headless runner mode: pre-select button 0 so
                // headless scripts that cannot drive UI do not hang forever.
                state.pressed = Some(0);
                g.message_box = Some(state);
            } else if g.cfg.answer_ok_boxes && button_count <= 1 {
                g.message_box = Some(state);
                g.answer_ok_box(FormId(0), button_count);
            } else {
                // Live interactive mode: open a real modal choice prompt (`pressed: None`).
                g.enqueue_box(
                    FormId(0),
                    button_count,
                    Some(FormlessBox { state, labels }),
                    None,
                );
            }
            Some(Ok(Value::ZERO))
        }
        op::OP_MESSAGE | op::OP_ESSENTIAL_DEATH_RELOAD => {
            let text = format_oblivion_script_text(args);
            let owner = MessageBox::owner_of(ctx.inst, &ctx.unit);
            g.oblivion_scripts.messages.push(OblivionMessage {
                text: text.clone(),
                buttons: Vec::new(),
                is_box: false,
                owner,
            });
            if !text.trim().is_empty() {
                g.queue_corner_message(&text, "", crate::nvse_hud::CORNER_SECONDS);
                g.emit(EventKind::NoteShown {
                    text,
                    icon: None,
                    seconds: crate::nvse_hud::CORNER_SECONDS as f32,
                });
            }
            Some(Ok(Value::ZERO))
        }
        op::OP_SHOW_CLASS_MENU => {
            g.oblivion_scripts.menu_requests.push("ClassMenu".into());
            Some(Ok(Value::ZERO))
        }
        op::OP_SHOW_BIRTHSIGN_MENU => {
            g.oblivion_scripts.menu_requests.push("BirthsignMenu".into());
            Some(Ok(Value::ZERO))
        }
        op::OP_SHOW_SPELLMAKING => {
            g.oblivion_scripts.menu_requests.push("SpellmakingMenu".into());
            Some(Ok(Value::ZERO))
        }
        op::OP_SHOW_ENCHANTMENT => {
            g.oblivion_scripts.menu_requests.push("EnchantmentMenu".into());
            Some(Ok(Value::ZERO))
        }
        op::OP_GET_IS_BIRTHSIGN => Some(Ok(Value::Num(is_birthsign(g, arg_form(args, 0))))),
        op::OP_GET_BRIBE_AMOUNT => Some(Ok(Value::Num(f64::from(g.oblivion_scripts.last_bribe_amount)))),
        op::OP_GET_IS_CLASS => Some(Ok(Value::Num(is_class(g, subject, arg_form(args, 0))))),
        op::OP_GET_PC_IS_CLASS => Some(Ok(Value::Num(is_class(g, Some(FormId::PLAYER_REF), arg_form(args, 0))))),
        op::OP_SET_CLASS => {
            if let Some(class) = arg_form(args, 0) {
                let who = subject.unwrap_or(FormId::PLAYER_REF);
                g.oblivion_scripts.actor_class_overrides.insert(who, class);
                if who == FormId::PLAYER_REF {
                    if let Some(obl) = g.player.oblivion.as_mut() {
                        obl.class = Some(class);
                    }
                }
            }
            Some(Ok(Value::ZERO))
        }
        op::OP_GET_PC_IS_CLASS_SPEC => Some(Ok(Value::Num(class_specialization(g)))),
        op::OP_GET_DISEASE => Some(Ok(Value::Num(is_diseased(g, subject)))),
        op::OP_GET_VAMPIRE => Some(Ok(Value::Num(is_vampire_actor(g, subject)))),
        op::OP_VAMPIRE_FEED => {
            let _ = crate::oblivion_living_world::feed_vampire_on_game(g);
            Some(Ok(Value::ZERO))
        }
        op::OP_HAS_VAMPIRE_FED => Some(Ok(Value::Num(take_has_vampire_fed(g, subject)))),
        op::OP_GET_CLOTHING_VALUE => Some(Ok(Value::Num(clothing_value(g, subject)))),
        op::OP_SAME_RACE => Some(Ok(Value::Num(same_race(g, subject, arg_form(args, 0))))),
        op::OP_SAME_RACE_AS_PC => Some(Ok(Value::Num(same_race(g, subject, Some(FormId::PLAYER_REF))))),
        op::OP_GET_GOLD => Some(Ok(Value::Num(f64::from(gold_count(g, subject))))),
        op::OP_IS_TORCH_OUT | op::OP_IS_ACTOR_USING_A_TORCH => Some(Ok(Value::Num(is_torch_out(g, subject)))),
        op::OP_IS_SHIELD_OUT => Some(Ok(Value::Num(is_shield_out(g, subject)))),
        op::OP_IS_YIELDING => Some(Ok(Value::Num(is_yielding(g, subject)))),
        op::OP_GET_WEAPON_ANIM_TYPE => Some(Ok(Value::Num(get_weapon_anim_type(g, subject)))),
        op::OP_IS_CONTINUING_PACKAGE_PC_NEAR => Some(Ok(Value::Num(is_continuing_package_pc_near(g, subject)))),
        op::OP_GET_CRIME_GOLD => Some(Ok(Value::Num(f64::from(g.oblivion_scripts.crime_gold)))),
        op::OP_SET_CRIME_GOLD => {
            g.oblivion_scripts.crime_gold = arg_i32(args, 0).max(0);
            Some(Ok(Value::ZERO))
        }
        op::OP_MOD_CRIME_GOLD => {
            g.oblivion_scripts.crime_gold = g.oblivion_scripts.crime_gold.saturating_add(arg_i32(args, 0)).max(0);
            Some(Ok(Value::ZERO))
        }
        op::OP_GET_CRIME_KNOWN => Some(Ok(Value::Num(get_crime_known(g, arg_i32(args, 0), arg_form(args, 1), arg_form(args, 2))))),
        op::OP_GET_CRIME => Some(Ok(Value::Num(get_crime(g, arg_form(args, 0), arg_i32(args, 1))))),
        op::OP_IS_PLAYER_IN_JAIL => Some(Ok(Value::Num(if g.oblivion_scripts.player_in_jail { 1.0 } else { 0.0 }))),
        op::OP_PAY_FINE => {
            pay_fine(g, false);
            Some(Ok(Value::ZERO))
        }
        op::OP_PAY_FINE_THIEF => {
            pay_fine(g, true);
            Some(Ok(Value::ZERO))
        }
        op::OP_CAN_PAY_CRIME_GOLD => Some(Ok(Value::Num(can_pay_crime_gold(g)))),
        op::OP_IS_TURN_ARREST => Some(Ok(Value::Num(is_turn_arrest(g)))),
        op::OP_GOTO_JAIL => {
            let _ = crate::oblivion_systems::send_player_to_jail(g, 0);
            Some(Ok(Value::ZERO))
        }
        op::OP_POS_WORLD => {
            let who = subject.unwrap_or(FormId::PLAYER_REF);
            let pos = [arg_f64(args, 0) as f32, arg_f64(args, 1) as f32, arg_f64(args, 2) as f32];
            let angle_rad = (arg_f64(args, 3) as f32).to_radians();
            let world = arg_form(args, 4);
            let prev_anchor = if who == FormId::PLAYER_REF {
                let prev_world = g.world.worldspace_of(FormId::PLAYER_REF);
                g.world.peek(FormId::PLAYER_REF).map(|pc| crate::oblivion_gates::GateReturnAnchor {
                    world: prev_world,
                    cell: pc.cell,
                    pos: pc.pos,
                    rot_z: pc.rot[2],
                })
            } else {
                None
            };
            let dest_cell = world
                .and_then(|w| resolve_world_cell(g, w, pos))
                .or_else(|| {
                    if world.is_some() {
                        None
                    } else {
                        g.world.peek(who).and_then(|s| s.cell)
                    }
                });
            crate::functions::refs::put_ref(g, who, dest_cell, pos, Some([0.0, 0.0, angle_rad]));
            let moved = g.world.peek(who).is_some_and(|s| {
                s.pos
                    .iter()
                    .zip(pos)
                    .all(|(a, b)| (a - b).abs() < 1e-3)
            });
            if let Some(w) = world {
                g.oblivion_scripts.pos_world_targets.insert(who, w);
                if who == FormId::PLAYER_REF {
                    g.oblivion_scripts.in_se_world = is_se_worldspace(w);
                    if moved
                        && crate::oblivion_gates::is_oblivion_plane_world(w)
                        && g.oblivion_world.gates.return_anchor.is_none()
                    {
                        if let Some(anchor) = prev_anchor {
                            g.oblivion_world.gates.active_world = Some(w);
                            g.oblivion_world.gates.return_anchor = Some(anchor);
                            if g.oblivion_world.gates.active_gate_ref.is_none() {
                                // Previously checked `subject.filter(|s| s != PLAYER_REF)` inside
                                // `who == PLAYER_REF`, which was unreachable. Resolve the nearest
                                // unclosed Oblivion Gate portal door in the departure cell instead.
                                let nearest_gate = g
                                    .world
                                    .placed
                                    .iter()
                                    .filter(|(rid, placed)| {
                                        anchor.cell.is_some_and(|c| placed.cell == Some(c))
                                            && crate::oblivion_gates::is_oblivion_gate_door(placed.base)
                                            && !g.oblivion_world.gates.closed_gates.contains(rid)
                                            && !g.oblivion_scripts.closed_gates.contains(rid)
                                    })
                                    .min_by(|(_, a), (_, b)| {
                                        let dist_sq = |p: [f32; 3]| {
                                            let dx = p[0] - anchor.pos[0];
                                            let dy = p[1] - anchor.pos[1];
                                            let dz = p[2] - anchor.pos[2];
                                            dx * dx + dy * dy + dz * dz
                                        };
                                        dist_sq(a.pos).total_cmp(&dist_sq(b.pos))
                                    })
                                    .map(|(&rid, _)| rid);
                                if let Some(gate_ref) = nearest_gate {
                                    g.oblivion_world.gates.active_gate_ref = Some(gate_ref);
                                }
                            }
                        }
                    }
                }
            }
            Some(Ok(Value::ZERO))
        }
        op::OP_CLOSE_CURRENT_OBLIVION_GATE => {
            // Route scripted closure through the single idempotent gate-collapse
            // transaction: prefer the stored active gate over the script subject,
            // carry optional iNoResetFlag [documented: CS CloseCurrentOblivionGate syntax],
            // do not double-award scripted rewards, and increment once.
            let no_reset = !args.is_empty() && arg_i32(args, 0) != 0;
            let _ = crate::oblivion_gates::close_current_gate_scripted_with_flags_on_game(
                g, subject, no_reset,
            );
            Some(Ok(Value::ZERO))
        }
        op::OP_CLOSE_OBLIVION_GATE | op::OP_FORCE_CLOSE_OBLIVION_GATE => {
            if let Some(r) = subject {
                let _ = crate::oblivion_gates::close_specific_gate_idempotent_on_game(g, r);
            }
            Some(Ok(Value::ZERO))
        }
        op::OP_GET_PC_FAME => Some(Ok(Value::Num(f64::from(g.oblivion_scripts.fame)))),
        op::OP_MOD_PC_FAME => {
            g.oblivion_scripts.fame = g.oblivion_scripts.fame.saturating_add(arg_i32(args, 0)).max(0);
            Some(Ok(Value::ZERO))
        }
        op::OP_SET_PC_FAME => {
            g.oblivion_scripts.fame = arg_i32(args, 0).max(0);
            Some(Ok(Value::ZERO))
        }
        op::OP_GET_PC_INFAMY => Some(Ok(Value::Num(f64::from(g.oblivion_scripts.infamy)))),
        op::OP_MOD_PC_INFAMY => {
            g.oblivion_scripts.infamy = g.oblivion_scripts.infamy.saturating_add(arg_i32(args, 0)).max(0);
            Some(Ok(Value::ZERO))
        }
        op::OP_SET_PC_INFAMY => {
            g.oblivion_scripts.infamy = arg_i32(args, 0).max(0);
            Some(Ok(Value::ZERO))
        }
        op::OP_MOD_PC_SKILL => {
            if let (Some(code), Some(obl)) = (arg_code(args, 0), g.player.oblivion.as_mut()) {
                if let Some(skill) = OblivionSkill::from_av(code) {
                    let delta = arg_i32(args, 1);
                    let idx = skill.index();
                    let next = i32::from(obl.skills[idx]).saturating_add(delta).clamp(0, i32::from(BASE_SKILL_MAX));
                    obl.skills[idx] = next as u8;
                }
            }
            Some(Ok(Value::ZERO))
        }
        op::OP_MOD_FACTION_REACTION => {
            if let (Some(f1), Some(f2)) = (arg_form(args, 0), arg_form(args, 1)) {
                let delta = i64::from(arg_i32(args, 2));
                let entry = g.forms.faction_modifiers.entry(f1).or_default().entry(f2).or_insert(0);
                *entry = entry.saturating_add(delta);
            }
            Some(Ok(Value::ZERO))
        }
        op::OP_IS_ACTOR_DETECTED => {
            let Some(who) = subject else {
                return Some(Ok(Value::ZERO));
            };
            let detected = !g.detecting_actors(who).is_empty();
            Some(Ok(Value::Num(if detected { 1.0 } else { 0.0 })))
        }
        op::OP_GET_AMOUNT_SOLD_STOLEN => Some(Ok(Value::Num(f64::from(g.oblivion_scripts.amount_sold_stolen)))),
        op::OP_MOD_AMOUNT_SOLD_STOLEN => {
            g.oblivion_scripts.amount_sold_stolen = g.oblivion_scripts.amount_sold_stolen.saturating_add(arg_i32(args, 0)).max(0);
            Some(Ok(Value::ZERO))
        }
        op::OP_SET_INVESTMENT_GOLD => {
            g.oblivion_scripts.investment_gold = arg_i32(args, 0).max(0);
            Some(Ok(Value::ZERO))
        }
        op::OP_GET_INVESTMENT_GOLD => Some(Ok(Value::Num(f64::from(g.oblivion_scripts.investment_gold)))),
        op::OP_GET_LAST_PERSUASION => Some(Ok(Value::Num(f64::from(g.oblivion_scripts.last_persuasion_delta)))),
        op::OP_GET_SERVICE_REFUSAL => Some(Ok(Value::Num(f64::from(g.oblivion_scripts.service_refusal_reason)))),
        op::OP_SET_PLAYER_IN_SE_WORLD => {
            g.oblivion_scripts.in_se_world = arg_i32(args, 0) != 0;
            Some(Ok(Value::ZERO))
        }
        op::OP_GET_PLAYER_IN_SE_WORLD => Some(Ok(Value::Num(if g.oblivion_scripts.in_se_world { 1.0 } else { 0.0 }))),
        op::OP_SET_PC_EXPELLED => {
            if let Some(f) = arg_form(args, 0) {
                if arg_i32(args, 1) != 0 {
                    g.oblivion_scripts.expelled_factions.insert(f);
                } else {
                    g.oblivion_scripts.expelled_factions.remove(&f);
                }
            }
            Some(Ok(Value::ZERO))
        }
        op::OP_GET_PC_FACTION_MURDER => Some(Ok(Value::Num(faction_murder_of(g, arg_form(args, 0))))),
        op::OP_SET_PC_FACTION_MURDER => {
            if let Some(f) = arg_form(args, 0) {
                g.oblivion_scripts.faction_murder.insert(f, arg_i32(args, 1));
            }
            Some(Ok(Value::ZERO))
        }
        op::OP_GET_PC_FACTION_STEAL => Some(Ok(Value::Num(faction_steal_of(g, arg_form(args, 0))))),
        op::OP_SET_PC_FACTION_STEAL => {
            if let Some(f) = arg_form(args, 0) {
                g.oblivion_scripts.faction_steal.insert(f, arg_i32(args, 1));
            }
            Some(Ok(Value::ZERO))
        }
        op::OP_GET_PC_FACTION_ATTACK => Some(Ok(Value::Num(faction_attack_of(g, arg_form(args, 0))))),
        op::OP_SET_PC_FACTION_ATTACK => {
            if let Some(f) = arg_form(args, 0) {
                g.oblivion_scripts.faction_attack.insert(f, arg_i32(args, 1));
            }
            Some(Ok(Value::ZERO))
        }
        op::OP_SET_FORCE_RUN => {
            if let Some(r) = subject {
                if arg_i32(args, 0) != 0 {
                    g.oblivion_scripts.force_run_actors.insert(r);
                } else {
                    g.oblivion_scripts.force_run_actors.remove(&r);
                }
            }
            Some(Ok(Value::ZERO))
        }
        op::OP_SET_DOOR_DEFAULT_OPEN => {
            if let Some(r) = subject {
                g.oblivion_scripts.door_default_open.insert(r, arg_i32(args, 0) != 0);
            }
            Some(Ok(Value::ZERO))
        }
        op::OP_PLAY_MAGIC_SHADER_VISUALS => {
            if let (Some(r), Some(shader)) = (subject, arg_form(args, 0)) {
                g.oblivion_scripts.active_magic_shaders.insert(r, shader);
            }
            Some(Ok(Value::ZERO))
        }
        op::OP_STOP_MAGIC_SHADER_VISUALS => {
            if let Some(r) = subject {
                let want = arg_form(args, 0);
                let matches = want.is_none() || g.oblivion_scripts.active_magic_shaders.get(&r).copied() == want;
                if matches {
                    g.oblivion_scripts.active_magic_shaders.remove(&r);
                }
            }
            Some(Ok(Value::ZERO))
        }
        op::OP_IS_RIDING_HORSE => Some(Ok(Value::Num(is_riding_horse(g, subject)))),
        op::OP_IS_PLAYERS_LAST_RIDDEN_HORSE => Some(Ok(Value::Num(is_players_last_ridden_horse(g, subject)))),
        op::OP_CREATE_FULL_ACTOR_COPY => {
            let Some(who) = subject else {
                return Some(Ok(Value::NONE));
            };
            let snapshot = g.world.peek(who).map(|s| (s.base, s.cell, s.pos, s.rot));
            if let Some((base, cell, pos, rot)) = snapshot {
                if let Ok(copy) = g.world.place(base, cell, pos, rot, 1) {
                    g.oblivion_scripts.actor_copies.insert(copy);
                    return Some(Ok(Value::Ref(copy.0)));
                }
            }
            Some(Ok(Value::NONE))
        }
        op::OP_DELETE_FULL_ACTOR_COPY => {
            if let Some(who) = subject {
                if g.oblivion_scripts.actor_copies.remove(&who) {
                    let _ = g.world.set_enabled(who, false);
                    let _ = g.world.set_deleted(who, true);
                }
            }
            Some(Ok(Value::ZERO))
        }
        op::OP_SET_NO_RUMORS => {
            if let Some(r) = subject {
                if arg_i32(args, 0) != 0 {
                    g.oblivion_scripts.no_rumors_actors.insert(r);
                } else {
                    g.oblivion_scripts.no_rumors_actors.remove(&r);
                }
            }
            Some(Ok(Value::ZERO))
        }
        op::OP_REFRESH_TOPIC_LIST => {
            g.oblivion_scripts.refresh_topic_list_count = g.oblivion_scripts.refresh_topic_list_count.saturating_add(1);
            Some(Ok(Value::ZERO))
        }
        op::OP_SET_SHOW_QUEST_ITEMS => {
            g.oblivion_scripts.show_quest_items = arg_i32(args, 0) != 0;
            Some(Ok(Value::ZERO))
        }
        op::OP_SET_ACTOR_REFRACTION => {
            if let Some(r) = subject {
                let val = (arg_f64(args, 0) as f32).clamp(0.0, 1.0);
                g.oblivion_scripts.actor_refraction_bits.insert(r, val.to_bits());
            }
            Some(Ok(Value::ZERO))
        }
        op::OP_SET_RIGID_BODY_MASS => {
            if let Some(r) = subject {
                let val = (arg_f64(args, 0) as f32).max(0.0);
                g.oblivion_scripts.rigid_body_mass_bits.insert(r, val.to_bits());
            }
            Some(Ok(Value::ZERO))
        }
        op::OP_SHOW_DIALOG_SUBTITLES => {
            g.oblivion_scripts.show_dialog_subtitles = arg_i32(args, 0) != 0;
            Some(Ok(Value::ZERO))
        }
        op::OP_IS_GUARD => Some(Ok(Value::Num(is_guard(g, subject)))),
        op::OP_SET_ACTORS_AI => Some(crate::functions::ai_state::set_actors_ai(g, ctx, &Args(args))),
        op::OP_CLEAR_OWNERSHIP => Some(crate::functions::objects::clear_ownership(g, ctx, &Args(args))),
        op::OP_ENABLE_LINKED_PATH_POINTS => {
            if let Some(r) = subject {
                g.oblivion_scripts.linked_pathpoints_enabled.insert(r, true);
            }
            Some(Ok(Value::ZERO))
        }
        op::OP_DISABLE_LINKED_PATH_POINTS => {
            if let Some(r) = subject {
                g.oblivion_scripts.linked_pathpoints_enabled.insert(r, false);
            }
            Some(Ok(Value::ZERO))
        }
        op::OP_CAST => {
            let Some(spell) = arg_form(args, 0) else {
                return Some(Ok(Value::ZERO));
            };
            let Some(target) = arg_form(args, 1) else {
                return Some(Ok(Value::ZERO));
            };
            if g.data.effect_items.contains_key(&spell) {
                // Executes both TES4 `SCIT` (`SEFF` `Begin ScriptEffectStart`/`Finish`),
                // `Begin OnMagicEffectHit`, and standard non-SEFF `SPEL` MGEF actor-value
                // effects (`DGHE`/`FIDG`/`FRDG`/`SHDG`/`REHE`/`PARA`) on `target`.
                let _ = g.apply_magic_item(target, spell, subject, false);
            } else {
                let _ran = g.on_magic_effect_hit_code(target, spell, subject);
            }
            // B59: Scripted Oblivion `Cast` spells containing Cure Disease (`CUDI`, e.g.
            // Chapel `AltarNine` `0x00064C9D` / Wayshrines) must cure active Oblivion diseases
            // and restore player vitals via `sync_player_passive_diseases`.
            if target == FormId::PLAYER_REF {
                let is_altar_nine = spell == crate::oblivion_living_world::FORM_ALTAR_NINE_BLESSING;
                let has_cudi = is_altar_nine
                    || g.data
                        .edid_of
                        .get(&spell)
                        .is_some_and(|e| {
                            e.eq_ignore_ascii_case("AltarNine")
                                || e.to_ascii_lowercase().contains("curedisease")
                        })
                    || g.data.effect_items.get(&spell).is_some_and(|items| {
                        items.iter().any(|it| {
                            g.data
                                .edid_of
                                .get(&it.effect)
                                .is_some_and(|e| e.eq_ignore_ascii_case("CUDI"))
                        })
                    });
                if has_cudi {
                    g.oblivion_scripts.pending_disease_cure = true;
                    let _ = crate::oblivion_living_world::cure_all_diseases(
                        &mut g.oblivion_world.vampirism,
                    );
                    if let Some(obl) = g.player.oblivion.as_mut() {
                        obl.health = obl.max_health;
                        obl.magicka = obl.max_magicka();
                        obl.fatigue = obl.max_fatigue();
                    }
                }
            }
            Some(Ok(Value::Num(1.0)))
        }
        op::OP_PUSH_ACTOR_AWAY => {
            if let Some(target) = arg_form(args, 0) {
                let force = (arg_f64(args, 1) as f32).clamp(-32.0, 32.0);
                let caster_pos = subject.and_then(|c| g.world.peek(c)).map(|s| s.pos);
                if let Ok(state) = g.world.get(target) {
                    let (dx, dy) = match caster_pos {
                        Some(cp) => {
                            let vx = state.pos[0] - cp[0];
                            let vy = state.pos[1] - cp[1];
                            let len = (vx * vx + vy * vy).sqrt();
                            if len > 1e-3 {
                                (vx / len, vy / len)
                            } else {
                                (1.0, 0.0)
                            }
                        }
                        None => (1.0, 0.0),
                    };
                    let dist = (force * 16.0).clamp(-512.0, 512.0);
                    state.pos[0] += dx * dist;
                    state.pos[1] += dy * dist;
                    g.moved.insert(target);
                }
            }
            Some(Ok(Value::ZERO))
        }
        // Safe engine-buffer / fall-timer resets in headless runtime.
        op::OP_PURGE_CELL_BUFFERS | op::OP_RESET_FALL_DAMAGE_TIMER => Some(Ok(Value::ZERO)),
        op::OP_SET_CELL_FULL_NAME => {
            if let Some(cell) = arg_form(args, 0) {
                if crate::functions::fo3::exterior(g, cell) {
                    return Some(Err(format!(
                        "{} is an exterior cell: SetCellFullName refused",
                        g.data.name(cell)
                    )));
                }
                let name = arg_str(args, 1);
                g.forms.names.remove(&cell);
                g.forms.saved_names.insert(cell, name);
                g.names_changed();
            }
            Some(Ok(Value::ZERO))
        }
        op::OP_SET_ACTOR_FULL_NAME => {
            if let Some(r) = subject {
                let b = crate::functions::base_of(g, r).unwrap_or(r);
                let name = arg_str(args, 0);
                g.forms.names.remove(&b);
                g.forms.saved_names.insert(b, name);
                g.names_changed();
            }
            Some(Ok(Value::ZERO))
        }
        op::OP_MOD_PC_MISC_STAT => {
            if let Ok(code) = u16::try_from(arg_i32(args, 0)) {
                *g.player.misc_stats.entry(code).or_default() += arg_f64(args, 1);
            }
            Some(Ok(Value::ZERO))
        }
        op::OP_GET_PC_MISC_STAT => {
            let val = u16::try_from(arg_i32(args, 0))
                .map(|code| g.misc_stat(code))
                .unwrap_or(0.0);
            Some(Ok(Value::Num(val)))
        }
        _ => None,
    }
}

/// Canonical TES IV: Oblivion effective disposition of `actor` towards `target`
/// (`NPC_Base_Personality + floor((PlayerPers - NPCPers)/4) + Fame - Infamy - Bounty`)
/// [documented: UESP Oblivion:Disposition].
///
/// Used by both `GetDisposition` (`functions::actor::disposition`) and live Oblivion
/// Dialogue / Persuasion / Barter UI so greeting mood (`< 35` curt vs `>= 35` neutral)
/// and UI disposition stay 1:1 aligned.
pub fn effective_disposition(g: &Game<'_>, actor: FormId, target: FormId) -> f64 {
    if let Some(&saved) = g.extra.get(&actor).and_then(|x| x.dispositions.get(&target)) {
        return saved.clamp(0.0, 100.0).round();
    }
    let def = g.traits_def(actor);
    let raw_base = def.map_or(50, |d| d.disposition_base);
    let base = if raw_base <= 0 || (def.is_some_and(|d| d.autocalc) && raw_base < 35) {
        50.0
    } else {
        raw_base as f64
    };
    let npc_pers = if base > 0.0 { base } else { 40.0 };
    let target_pers = if target == FormId::PLAYER_REF {
        g.player
            .oblivion
            .as_ref()
            .map_or(40.0, |o| f64::from(o.attribute(crate::oblivion_rpg::OblivionAttribute::Personality)))
    } else {
        g.traits_def(target)
            .map_or(40.0, |d| if d.disposition_base > 0 { d.disposition_base as f64 } else { 40.0 })
    };
    let pers_offset = ((target_pers - npc_pers) / 4.0).floor();
    let resp = def.and_then(|d| d.responsibility).unwrap_or(50);
    let (fame_bonus, infamy_mod, bounty_pen) = if target == FormId::PLAYER_REF {
        let fame = (((g.oblivion_scripts.fame.max(0) / 10) * 3).min(20)) as f64;
        let inf = g.oblivion_scripts.infamy.max(0);
        let inf_delta = if resp >= 30 {
            -((inf / 2).min(20)) as f64
        } else if resp <= 10 {
            ((inf / 2).min(20)) as f64
        } else {
            0.0
        };
        let bounty = if resp >= 30 && g.oblivion_scripts.crime_gold > 0 {
            -((g.oblivion_scripts.crime_gold / 25).min(30)) as f64
        } else {
            0.0
        };
        (fame, inf_delta, bounty)
    } else {
        (0.0, 0.0, 0.0)
    };
    (base + pers_offset + fame_bonus + infamy_mod + bounty_pen)
        .clamp(0.0, 100.0)
        .round()
}
