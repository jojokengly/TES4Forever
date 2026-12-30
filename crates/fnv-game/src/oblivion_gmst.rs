//! Canonical TES4 Oblivion GMST table and Actor Value registry (`Game` bridge).
//!
//! Pure-Rust implementation lives in `fnv_oblivion::gmst`.

use crate::game::Game;

pub use fnv_oblivion::gmst::*;

/// `Game`-session extension for [`OblivionGmstTable`].
pub trait OblivionGmstGameExt: Sized {
    /// Builds an [`OblivionGmstTable`] from a live [`Game`] session.
    ///
    /// Strictly gated on `game.is_oblivion()` — returns `None` for FNV/TTW games.
    fn from_game(game: &Game<'_>) -> Option<Self>;
}

impl OblivionGmstGameExt for OblivionGmstTable {
    fn from_game(game: &Game<'_>) -> Option<Self> {
        if !game.is_oblivion() {
            return None;
        }
        let mut table = Self::canonical_defaults();
        for (k, v) in &game.world.forms.settings {
            if let Some(gmst_val) = GmstValue::from_sim_setting(v) {
                table.set_override(k.clone(), gmst_val);
            }
        }
        // Apply any runtime SetGameSetting / SetNumericGameSetting mutations on top.
        for k in game.world.forms.settings.keys() {
            if let Some(live) = game.world.setting_value(k) {
                if let Some(gmst_val) = GmstValue::from_sim_setting(live) {
                    table.set_override(k.clone(), gmst_val);
                }
            }
        }
        for def in ENGINE_GMST_DEFAULTS {
            if let Some(live) = game.world.setting_value(def.name) {
                if let Some(gmst_val) = GmstValue::from_sim_setting(live) {
                    table.set_override(def.name.to_owned(), gmst_val);
                }
            }
        }
        Some(table)
    }
}
