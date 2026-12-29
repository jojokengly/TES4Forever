//! Native Oblivion magic system (`Game`-gated wrappers).
//!
//! Pure-Rust spell/effect/casting/alchemy/enchanting implementation lives in `fnv_oblivion::magic`.

use crate::game::Game;
use fnv_sim::FormId;

pub mod purchase;
pub use fnv_oblivion::magic::*;

mod actor_impact;
mod charm;
mod command;

/// A contact consumed by the authoritative simulation.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ActorImpact {
    Script { started: bool, listener: bool },
    Fatigue(f32),
    Charm(u8),
    /// Zero-duration TES4 `DRHE` impact: no permanent HP edit or synthetic hit/crime (#127B1).
    DrainHealthZero,
}

// ---- `Game::is_oblivion()`-Gated Integration Hooks ---------------------------

/// Casts a spell on `game`. Strictly a no-op returning `Err(CastError::EmptySpell)`
/// when `!game.is_oblivion()` or character state is missing.
pub fn oblivion_cast_spell(
    game: &mut Game<'_>,
    spell: &SpellDef,
    magic_data: &OblivionMagicData,
    effectiveness: f32,
    hit_valid_target: bool,
) -> Result<CastOutcome, CastError> {
    if !game.is_oblivion() {
        return Err(CastError::EmptySpell);
    }
    let Some(state) = game.player.oblivion.as_mut() else {
        return Err(CastError::EmptySpell);
    };
    cast_spell(state, spell, magic_data, effectiveness, hit_valid_target)
}

/// Advances Oblivion active effects, summon, and bound gear timers.
/// Returns `None` for non-Oblivion games.
pub fn oblivion_tick_magic(game: &mut Game<'_>, dt_secs: f32) -> Option<MagicTickReport> {
    if !game.is_oblivion() {
        return None;
    }
    game.player.oblivion_magic.as_mut().map(|m| m.tick_timers(dt_secs))
}

/// Returns `true` if `item_id` is currently an active conjured bound item
/// (unbreakable for W2.1 durability checks). Always `false` for FNV.
pub fn oblivion_is_bound_unbreakable(game: &Game<'_>, item_id: FormId) -> bool {
    if !game.is_oblivion() {
        return false;
    }
    game.player
        .oblivion_magic
        .as_ref()
        .is_some_and(|m| m.is_bound_item_unbreakable(item_id))
}

/// Uses a Welkynd Stone on `game`, restoring full Magicka. Returns `0.0` for FNV.
pub fn oblivion_use_welkynd_stone(game: &mut Game<'_>) -> f32 {
    if !game.is_oblivion() {
        return 0.0;
    }
    game.player.oblivion.as_mut().map_or(0.0, use_welkynd_stone)
}

/// Drinks a potion on `game`, enforcing the 4 active potion cap.
/// Returns `Err(PotionError::EmptyPotion)` for non-Oblivion games.
pub fn oblivion_drink_potion(
    game: &mut Game<'_>,
    potion: &PotionDef,
    magic_data: &OblivionMagicData,
) -> Result<DrinkPotionOutcome, PotionError> {
    if !game.is_oblivion() {
        return Err(PotionError::EmptyPotion);
    }
    let Some(magic_state) = game.player.oblivion_magic.as_mut() else {
        return Err(PotionError::EmptyPotion);
    };
    magic_state.drink_potion(potion, magic_data)
}

/// Advances Oblivion Magicka/Fatigue regeneration, respecting Atronach
/// `stunted_magicka`. Always a no-op for FNV.
pub fn oblivion_tick_regen(game: &mut Game<'_>, dt_secs: f32, running: bool) {
    if !game.is_oblivion() {
        return;
    }
    let Some(ch) = game.player.oblivion.as_mut() else {
        return;
    };
    if let Some(magic_state) = game.player.oblivion_magic.as_ref() {
        magic_state.tick_regen_respecting_stunted(ch, dt_secs, running);
    } else {
        ch.tick_regen(dt_secs, running);
    }
}


