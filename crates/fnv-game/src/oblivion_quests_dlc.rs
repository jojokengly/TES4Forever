//! Compatibility surface for retired hardcoded DLC and shrine wrappers.
//!
//! Loaded plugin records and scripts own all quest stages, shrine checks, relic
//! upgrades, guild expulsions, Arena rules, and DLC mechanics. Every wrapper
//! below has an unowned `engine/` caller and is retained solely as a safe no-op
//! shim until those callers migrate to generic record- and script-driven dispatch.

use crate::game::Game;
use fnv_sim::FormId;
use std::collections::BTreeSet;

pub use fnv_oblivion::quests_dlc::*;

/// Retired hardcoded staff cast wrapper.
pub fn cast_staff_of_sheogorath_on_game(
    _game: &Game<'_>,
    _state: &mut StaffOfSheogorathState,
    _candidates: &[StaffTargetCandidate],
) -> Option<StaffCastResult> {
    None
}

/// Retired hardcoded consumable effect wrapper.
pub fn consume_beating_heart_on_game(_game: &mut Game<'_>) -> Option<BeatingHeartEffect> {
    None
}

/// Returns the caller's base Alchemy skill unchanged on Oblivion (retired
/// hardcoded DLC bonus).
pub fn brewing_alchemy_skill_on_game(
    game: &Game<'_>,
    base_alchemy: u8,
    _fortify_alchemy_ignored: i32,
    _alchemical_brilliance_active: bool,
) -> Option<u8> {
    game.is_oblivion().then_some(base_alchemy)
}

/// Retired hardcoded spell tome dispatch shim.
pub fn dispatch_spell_tome_read(
    _game: &mut Game<'_>,
    _tome_form_id: FormId,
    _mapped_spell_id: FormId,
) -> Option<bool> {
    None
}

/// Retired hardcoded skeleton-kill dispatch shim.
pub fn dispatch_thieves_den_skeleton_kill(_game: &mut Game<'_>) -> bool {
    false
}

/// Retired hardcoded plunder dispatch shim.
pub fn dispatch_thieves_den_plunder_collect(_game: &mut Game<'_>, _current_day: f32) -> i32 {
    0
}

/// Retired hardcoded console activation dispatch shim.
pub fn dispatch_orrery_console_activate(
    _game: &mut Game<'_>,
    _game_days_passed: f32,
) -> Option<(FormId, &'static str)> {
    None
}

/// Retired hardcoded weapon banish dispatch shim.
pub fn dispatch_mehrunes_razor_strike(
    _game: &mut Game<'_>,
    _is_essential: bool,
    _is_oblivion_creature: bool,
    _luck: u8,
    _roll_0_to_99: f32,
) -> bool {
    false
}

/// Retired hardcoded horse-armor dispatch shim.
pub fn dispatch_horse_armor_apply(
    _game: &mut Game<'_>,
    _slot: crate::oblivion_dlc::ArmoredHorseSlot,
    _kind: crate::oblivion_dlc::HorseArmorKind,
    _fallback_mod_index: u8,
) -> Option<(FormId, f32)> {
    None
}

/// Retired hardcoded shrine activation dispatch shim.
pub fn dispatch_shrine_activation(
    _game: &mut Game<'_>,
    _prince: DaedricPrince,
    _player_level: u16,
    _player_personality: i32,
    _game_hour: f32,
    _mq08_started: bool,
    _completed_shrines: &BTreeSet<DaedricPrince>,
) -> Option<DaedricShrineCheck> {
    None
}

/// Retired hardcoded EDID-keyed DLC fixture dispatcher.
pub fn dispatch_dlc_fixture(
    _game: &mut Game<'_>,
    _base: FormId,
    _edid: &str,
    _day: f32,
) -> Option<String> {
    None
}
