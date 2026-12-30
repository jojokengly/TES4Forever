//! Thin-hook pure predicates hiding FNV-only tabs, settings, and controls from the
//! shared `settings_view` when running Native Oblivion (`oblivion_game()`).
//!
//! All Oblivion Options UI, state, and tests live in `engine/nvf-oblivion/src/oblivion_options.rs`,
//! which re-exports these predicates directly.

use crate::bindings::{Bindings, Control};
use crate::settings_layout::{NVF_FEATURES_KEYS, NVF_FEATURES_TAB, TWEAKS_TAB};
use crate::settings_view::ControlRow;

/// Pure predicate: returns `true` for shared settings tabs that belong exclusively to
/// Fallout: New Vegas and must never appear in Oblivion.
pub fn is_fnv_only_tab(tab: &str) -> bool {
    tab == NVF_FEATURES_TAB || tab == TWEAKS_TAB
}

/// Pure predicate: returns `true` for shared settings rows that belong exclusively to
/// Fallout: New Vegas (Stewie's Tweaks, NVF Features, Pip-Boy, VATS, Hardcore, Radio,
/// Guns/Iron Sights/Ammo/DT/DR/Weapon Mods, Caravan/Poker, Flashlight, FNV HUD colours).
pub fn is_fnv_only_setting(key: &str) -> bool {
    if key.starts_with("tweak-")
        || key.starts_with("flashlight-")
        || key.starts_with("pipboy-")
        || key.starts_with("touch-pipboy-")
        || key.starts_with("touch-vats-")
        || key.starts_with("vats-")
        || key.starts_with("aim-shoulder-camera")
        || key.starts_with("workbench-")
        || key.starts_with("touch-workbench-")
        || key.starts_with("hud-red")
        || key.starts_with("hud-green")
        || key.starts_with("hud-blue")
    {
        return true;
    }
    if NVF_FEATURES_KEYS.contains(&key) {
        return true;
    }
    matches!(
        key,
        "UsePipBoy"
            | "PipBoyGlance"
            | "hardcore"
            | "volume-radio"
            | "kill-camera"
            | "reload-slows"
            | "npc-weapon-mods"
            | "localized-dt-dr"
            | "true-iron-sights"
            | "aim-down-sights"
            | "caravan-tips"
            | "poker-tables"
            | "advanced-recoil"
            | "desert-haze"
            | "heat-haze"
            | "neon-glow"
            | "hud-colour"
            | "touch-direct-pipboy-v1"
            | "touch-terminal-v1"
            | "crosshair-shotguns"
            | "crosshair-shotgun-style"
            | "crosshair-scoped"
            | "crosshair-aim-first-person"
            | "crosshair-aim-third-person"
            | "crosshair-aim-no-sights"
            | "crosshair-no-gun"
    )
}

/// Pure predicate: returns `true` for `Control` entries that are strictly FNV-only
/// (VATS, Ammo Swap, Pip-Boy shortcuts, Radio, Flashlight, Iron Sights).
pub fn is_fnv_only_control_enum(c: Control) -> bool {
    matches!(
        c,
        Control::Vats
            | Control::AmmoSwap
            | Control::PipBoyGlance
            | Control::GlancePagePrev
            | Control::GlancePageNext
            | Control::PipBoyStats
            | Control::PipBoyItems
            | Control::PipBoyData
            | Control::OpenRadio
            | Control::ToggleLight
            | Control::ToggleIronSights
            | Control::ToggleSightingNode
            | Control::RadioVolumeUp
            | Control::RadioVolumeDown
            | Control::SkipRadioSong
    )
}

/// Pure predicate for `settings_layout` `controls:<name>` entries.
pub fn is_fnv_only_control_table_name(table_name: &str) -> bool {
    let raw = table_name
        .strip_prefix("bind:")
        .or_else(|| table_name.strip_prefix("padbind:"))
        .unwrap_or(table_name);
    Bindings::by_name(raw).is_some_and(is_fnv_only_control_enum)
}

/// Pure predicate for `settings_view::ControlRow`.
pub fn is_fnv_only_control_row(row: ControlRow) -> bool {
    match row {
        ControlRow::Binding(c, _) => is_fnv_only_control_enum(c),
        _ => false,
    }
}

/// Thin hook for `settings_view::rail` / `project`: hides FNV-only tabs in Oblivion only.
#[inline]
pub fn hide_shared_tab(tab: &str) -> bool {
    nvf_assets::data::oblivion_game() && is_fnv_only_tab(tab)
}

/// Thin hook for `settings_view::Visibility::shows` / `parent_of` / `search`.
#[inline]
pub fn hide_shared_setting(key: &str) -> bool {
    nvf_assets::data::oblivion_game() && is_fnv_only_setting(key)
}

/// Thin hook for `settings_view::Visibility::shows_item`.
#[inline]
pub fn hide_shared_control(table_name: &str) -> bool {
    nvf_assets::data::oblivion_game() && is_fnv_only_control_table_name(table_name)
}

/// Thin hook for `settings_view::shown_as` / `search`.
#[inline]
pub fn hide_shared_control_row(row: ControlRow) -> bool {
    nvf_assets::data::oblivion_game() && is_fnv_only_control_row(row)
}
