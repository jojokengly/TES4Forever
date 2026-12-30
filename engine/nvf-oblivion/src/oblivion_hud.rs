//! Authentic TES IV: Oblivion gameplay HUD rendered in Bevy UI using real BSA DDS textures.
//!
//! Activated strictly when [`nvf_assets::data::oblivion_game`] is true; Fallout:
//! New Vegas and TTW leave every system in this module idle and spawn zero nodes.
//!
//! Elements (100% runtime VFS textures from `crate::oblivion_menu::assets::paths`):
//! 1. Bottom-left ornate dock (`HUD_BACK`, `HUD_FRAME`):
//!    - Health / Magicka / Fatigue ribbons (`HUD_RIBBON_{HP,MP,FP}_EMPTY` + clipped `_FULL`)
//!    - Equipped Weapon card (`HUD_DEFAULT_WEAPON` or live `sim.forms.item(id).icon` DDS)
//!      with condition % bar and enchanted weapon charge bar
//!    - Active Spell card (`HUD_DEFAULT_MAGIC` or live `magic_effect_icon_path` DDS)
//!      with active-effect count badge
//!    - Scrolling Compass (`HUD_COMPASS_FRAME` + tiled `HUD_COMPASS_FACE` 2048x64 +
//!      `HUD_COMPASS_GOAL` quest marker + live markers from [`nvf_play::compass::CompassView`])
//!      — sits inside the dock in `Classic (2006)` layout and moves cleanly to top-center
//!      in `Remastered` layout.
//! 2. Center crosshair (`HUD_RETICLE`) + Stealth Eye (`STEALTH_EYE` with state tint/alpha)
//! 3. Breath Meter underwater (`BREATH_EMPTY` + clipped `BREATH_FILL`)
//! 4. Enemy Health Bar when targeting an actor (`HUD_ENEMY_HEALTH`)
//! 5. Top-left notification banner (`MSG_BG` + `MSG_FRAME_TOP` + `MSG_FRAME_BOTTOM`)
//!    using Oblivion's bitmap font (`fonts\kingthings_regular.fnt`) with graceful fallback.

use nvf_play::hud::{HudSet, HudView, Sneak, STRIP};
use nvf_play::combat::Combat;
use nvf_play::compass::{CompassView, Mark};
use nvf_play::corner_messages::CornerMessages;
use nvf_play::drowning::PlayerBreath;
use nvf_play::hud_target::HudTarget;
use nvf_play::interface::{
    bc_supported, face, font_units, plain_font, set_scaled_bitmap_line, u, Face, Kept,
};
use crate::oblivion_menu::assets::{
    current_ui_layout, hud_ribbon_crop_uv, magic_effect_icon_path, normalize_icon_path, paths,
    OblivionBsaAssets, OblivionUiLayout, OblivionUiSettings,
};
use crate::oblivion_menu::{OblivionMenuCache, OblivionMenuState};
use nvf_play::quest_messages::{self, QuestMessages};
use nvf_play::script::ScriptState;
use nvf_play::script_events::QuestNotice;
use nvf_play::sim::SimState;
use nvf_play::PlaySet;
use bevy::ecs::system::SystemParam;
use bevy::image::CompressedImageFormatSupport;
use bevy::prelude::*;
use fnv_game::oblivion_magic::MagicSchool;
use nvf_assets::GameData;

// ---- Verified Oblivion HUD BSA texture list (Gate 2 & Gate 4) ------------------------

/// Oblivion 1024×64 crosshair activation icon strip (12 × 64×64 tiles):
/// 0=Hand, 1=Container, 2=Sit, 3=Activate, 4=Bed, 5=Book, 6=Talk, 7=Door,
/// 8=Horse, 9=Crown, 10=Creature, 11=Blocked (`Oblivion - Textures - Compressed.bsa`).
const HUD_ACTIVATE_ICONS_SHEET: &str = "textures\\menus\\shared\\all_activate_icons.dds";

const HUD_BSA_PATHS: &[&str] = &[
    paths::HUD_BACK,
    paths::HUD_FRAME,
    paths::HUD_RIBBON_HP_EMPTY,
    paths::HUD_RIBBON_HP_FULL,
    paths::HUD_RIBBON_MP_EMPTY,
    paths::HUD_RIBBON_MP_FULL,
    paths::HUD_RIBBON_FP_EMPTY,
    paths::HUD_RIBBON_FP_FULL,
    paths::HUD_DEFAULT_WEAPON,
    paths::HUD_DEFAULT_MAGIC,
    paths::HUD_COMPASS_FRAME,
    paths::HUD_COMPASS_FACE,
    paths::HUD_COMPASS_GOAL,
    paths::STEALTH_EYE,
    paths::BREATH_EMPTY,
    paths::BREATH_FILL,
    paths::HUD_ENEMY_HEALTH,
    paths::HUD_ACTIVATE_HAND,
    HUD_ACTIVATE_ICONS_SHEET,
    paths::HUD_RETICLE,
    paths::MSG_BG,
    paths::MSG_FRAME_TOP,
    paths::MSG_FRAME_BOTTOM,
];

// ---- Color palette (tints & text only; no fake structural boxes) ---------------------

const GOLD_BRIGHT: Color = Color::srgba(0.95, 0.84, 0.52, 0.98);
/// Crime / steal prompt tint from Oblivion `hud_reticle.xml` (`red=208, green=0, blue=0`).
const CRIME_RED: Color = Color::srgba(208.0 / 255.0, 0.0, 0.0, 0.98);
/// Warm dark parchment ink matching original 2006 Oblivion scroll popups (`B37`).
pub(crate) const PARCHMENT_INK_HEADING: Color = Color::srgba(0.36, 0.14, 0.06, 0.98);
pub(crate) const PARCHMENT_INK_BODY: Color = Color::srgba(0.24, 0.14, 0.06, 0.96);
const COMPASS_INK_DARK: Color = Color::srgba(0.14, 0.09, 0.04, 0.96);
const COMPASS_GLOW_WARM: Color = Color::srgba(0.96, 0.92, 0.76, 0.72);
const PARCHMENT_TEXT: Color = Color::srgba(0.96, 0.91, 0.78, 0.98);
const CHARGE_BLUE: Color = Color::srgba(0.32, 0.68, 0.98, 0.98);
const ENEMY_HOSTILE: Color = Color::srgba(0.86, 0.18, 0.16, 0.95);
const ENEMY_NEUTRAL: Color = Color::srgba(0.88, 0.72, 0.34, 0.92);
const CND_GOOD: Color = Color::srgba(0.34, 0.80, 0.40, 0.98);
const CND_WARN: Color = Color::srgba(0.90, 0.70, 0.24, 0.98);
const CND_LOW: Color = Color::srgba(0.86, 0.22, 0.18, 0.98);

const COMPASS_MARKER_QUEST: Color = Color::srgba(0.96, 0.80, 0.24, 0.98);
const COMPASS_MARKER_PLAYER: Color = Color::srgba(0.96, 0.94, 0.86, 0.98);
const COMPASS_MARKER_FOUND: Color = Color::srgba(0.24, 0.64, 0.30, 0.96);
const COMPASS_MARKER_PLACE: Color = Color::srgba(0.88, 0.78, 0.54, 0.92);
const COMPASS_MARKER_HOSTILE: Color = Color::srgba(0.88, 0.18, 0.16, 0.98);
const COMPASS_MARKER_COMPANION: Color = Color::srgba(0.20, 0.76, 0.62, 0.96);
const COMPASS_MARKER_ACTOR: Color = Color::srgba(0.62, 0.42, 0.20, 0.92);
const COMPASS_MARKER_DOOR: Color = Color::srgba(0.46, 0.32, 0.18, 0.92);

const OBLIVION_FONT_TITLE: &str = "fonts\\kingthings_regular.fnt";
const OBLIVION_FONT_SMALL: &str = OBLIVION_FONT_TITLE;

// ---- Layout constants (960-unit virtual screen height) -------------------------------

const CLUSTER_LEFT: f32 = 40.0;
const CLUSTER_BOTTOM: f32 = 26.0;
const DOCK_HEIGHT: f32 = 102.0;

const BAR_WIDTH: f32 = 135.0;
const BAR_HEIGHT: f32 = 13.5;
const BAR_GAP: f32 = 4.0;
const CARD_SIZE: f32 = 48.0;
const CARD_ICON_SIZE: f32 = 40.0;
const CARD_GAP: f32 = 6.0;

/// Authentic Oblivion HUD compass dimensions matching `hud_compass_frame.dds` (`220×84` visible
/// bezel, aspect `2.619:1`) and `hud_compass_face.dds` (`2048×64`, 360° = `768px`, ticks `y=50..64`)
/// with zero vertical gaps inside the brass frame aperture (`B38`).
pub(crate) const COMPASS_WIDTH: f32 = 216.0;
pub(crate) const COMPASS_HEIGHT: f32 = 82.0;
pub(crate) const COMPASS_VIEW_WIDTH: f32 = 192.0;
pub(crate) const COMPASS_VIEW_HEIGHT: f32 = 58.0;
/// Exact 1:1 native pixel aspect ratio for `hud_compass_face.dds` (`768px` per 360°).
pub(crate) const COMPASS_STRIP_360: f32 = 768.0;
pub(crate) const COMPASS_TICK_HEIGHT: f32 = 14.0;
pub(crate) const COMPASS_HALF_FOV_DEG: f32 = 45.0;
const MAX_COMPASS_MARKERS: usize = 24;

/// Canonical 8-point Oblivion compass cardinal & intercardinal labels with exact degrees (`B38`).
pub(crate) const COMPASS_CARDINALS: [(&str, f32); 8] = [
    ("N", 0.0),
    ("NE", 45.0),
    ("E", 90.0),
    ("SE", 135.0),
    ("S", 180.0),
    ("SW", 225.0),
    ("W", 270.0),
    ("NW", 315.0),
];

const RETICLE_SIZE: f32 = 30.0;
const EYE_SIZE: f32 = 34.0;
const ACTIVATE_ICON_SIZE: f32 = 32.0;
const ACTIVATE_PROMPT_WIDTH: f32 = 420.0;
const ACTIVATE_PROMPT_TOP_OFFSET: f32 = 18.0;

// Breath meter frame & fill pixel geometry from `breath_meter_menu.xml` and decoded BSA DDS:
// `breath_meter_empty.dds` (512×64) has visible art in `0..304 × 0..64` (trough y=19..35);
// `breath_meter_fill.dds` (512×64) has visible art in `0..279 × 0..36` (bar y=12..24)
// inset at (11, 10) inside the gold frame so the bar sits centered in y=22..34.
const BREATH_TOP: f32 = 72.0;
const BREATH_SRC_W: f32 = 304.0;
const BREATH_SRC_H: f32 = 64.0;
const BREATH_FILL_SRC_W: f32 = 279.0;
const BREATH_FILL_SRC_H: f32 = 36.0;
const BREATH_INSET_X: f32 = 11.0;
const BREATH_INSET_Y: f32 = 10.0;
const BREATH_WIDTH: f32 = 228.0;
const BREATH_HEIGHT: f32 = 48.0;

const ENEMY_TOP_CLASSIC: f32 = 28.0;
const ENEMY_TOP_REMASTERED: f32 = 78.0;
const ENEMY_BAR_WIDTH: f32 = 188.0;
const ENEMY_BAR_HEIGHT: f32 = 12.0;

const NOTIFY_LEFT: f32 = 28.0;
const NOTIFY_TOP: f32 = 30.0;
const NOTIFY_MAX_WIDTH: f32 = 460.0;
const NOTIFY_FRAME_H: f32 = 16.0;

// ---- State & pure helpers ------------------------------------------------------------

/// Snapshot of the active Oblivion notification message.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct NoticeSnapshot {
    pub heading: Option<String>,
    pub body: String,
    pub alpha: f32,
}

/// Snapshot of an active targeted actor's health bar.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct EnemySnapshot {
    pub name: String,
    pub health: f32,
    pub hostile: bool,
}

/// Snapshot of the active crosshair activation prompt (authentic centered Oblivion HUD).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ActivatorSnapshot {
    pub action: String,
    pub name: String,
    pub icon_index: usize,
    pub crime: bool,
}

/// Snapshot of everything the authentic Oblivion HUD renders each frame.
#[derive(Resource, Clone, Debug, PartialEq)]
pub(crate) struct OblivionHudState {
    pub shown: bool,
    pub layout: OblivionUiLayout,
    pub health: f32,
    pub magicka: f32,
    pub fatigue: f32,
    pub breath: Option<f32>,
    pub heading_deg: f32,
    pub weapon_icon_path: Option<String>,
    pub weapon_label: String,
    pub weapon_condition: Option<f32>,
    pub weapon_charge: Option<f32>,
    pub spell_icon_path: Option<String>,
    pub spell_school: Option<MagicSchool>,
    pub spell_label: String,
    pub active_effects: usize,
    pub sneak: Option<Sneak>,
    pub location_name: String,
    pub enemy: Option<EnemySnapshot>,
    pub activator: Option<ActivatorSnapshot>,
    pub notice: Option<NoticeSnapshot>,
}

impl Default for OblivionHudState {
    fn default() -> Self {
        Self {
            shown: false,
            layout: OblivionUiLayout::Classic,
            health: 1.0,
            magicka: 1.0,
            fatigue: 1.0,
            breath: None,
            heading_deg: 0.0,
            weapon_icon_path: None,
            weapon_label: "Fists".into(),
            weapon_condition: None,
            weapon_charge: None,
            spell_icon_path: None,
            spell_school: None,
            spell_label: "Magic".into(),
            active_effects: 0,
            sneak: None,
            location_name: String::new(),
            enemy: None,
            activator: None,
            notice: None,
        }
    }
}

/// Clamps any pool ratio into `[0.0, 1.0]`; non-finite values return `0.0`.
pub(crate) fn clamp_ratio(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// Computes a safe `[0.0, 1.0]` bar fill ratio from `current / max`, using `fallback`
/// when `max <= 0.0` or inputs are non-finite.
pub(crate) fn pool_ratio(current: f32, max: f32, fallback: f32) -> f32 {
    if current.is_finite() && max.is_finite() && max > 0.0 {
        (current / max).clamp(0.0, 1.0)
    } else {
        clamp_ratio(fallback)
    }
}

/// Returns the visible breath fill ratio when underwater or regenerating breath.
pub(crate) fn breath_ratio(under: bool, share: f32) -> Option<f32> {
    let clamped = clamp_ratio(share);
    if under || clamped < 0.999 {
        Some(clamped)
    } else {
        None
    }
}

/// Computes `(left, top, clip_width, full_width, height)` in virtual HUD units for the
/// underwater breath fill bar inside [`BREATH_WIDTH`] × [`BREATH_HEIGHT`].
pub(crate) fn breath_fill_layout(ratio: f32) -> (f32, f32, f32, f32, f32) {
    let sx = BREATH_WIDTH / BREATH_SRC_W;
    let sy = BREATH_HEIGHT / BREATH_SRC_H;
    let left = BREATH_INSET_X * sx;
    let top = BREATH_INSET_Y * sy;
    let full_w = BREATH_FILL_SRC_W * sx;
    let clip_w = full_w * clamp_ratio(ratio);
    let height = BREATH_FILL_SRC_H * sy;
    (left, top, clip_w, full_w, height)
}

/// Source pixel rect of icon `index` (0..=11) in `all_activate_icons.dds` (1024×64).
pub(crate) fn activate_icon_rect(index: usize) -> Rect {
    let idx = index.min(11) as f32;
    Rect::new(idx * 64.0, 0.0, (idx + 1.0) * 64.0, 64.0)
}

/// Maps a live activation target to its 0..=11 tile index in `all_activate_icons.dds`:
/// `0=Hand, 1=Container, 2=Sit, 3=Activate, 4=Bed, 5=Book, 6=Talk, 7=Door, 8=Horse, 10=Creature, 11=Blocked`.
pub(crate) fn activator_icon_index(
    action: &nvf_play::activate::Action,
    sig: Option<[u8; 4]>,
    kind: Option<nvf_play::activate::OblivionActivateKind>,
) -> usize {
    use nvf_play::activate::{Action, OblivionActivateKind};
    if matches!(action, Action::Inaccessible) {
        return 11;
    }
    if matches!(action, Action::Steal) {
        return 0;
    }
    if matches!(kind, Some(OblivionActivateKind::Horse)) {
        return 8;
    }
    if matches!(kind, Some(OblivionActivateKind::Bed)) {
        return 4;
    }
    if matches!(action, Action::Travel { .. }) || sig == Some(*b"DOOR") {
        return 7;
    }
    if matches!(action, Action::Talk) {
        return 6;
    }
    if matches!(action, Action::Search) || sig == Some(*b"CONT") {
        return 1;
    }
    if sig == Some(*b"BOOK") {
        return 5;
    }
    if sig == Some(*b"FURN") {
        return 2;
    }
    if matches!(kind, Some(OblivionActivateKind::Flora)) || sig == Some(*b"ACTI") {
        return 3;
    }
    if sig == Some(*b"CREA") {
        return 10;
    }
    if sig == Some(*b"NPC_") {
        return 6;
    }
    0
}

/// Picks the Oblivion condition bar color for a weapon condition in `[0.0, 1.0]`.
pub(crate) fn condition_color(condition: f32) -> Color {
    let c = clamp_ratio(condition);
    if c >= 0.75 {
        CND_GOOD
    } else if c >= 0.40 {
        CND_WARN
    } else {
        CND_LOW
    }
}

/// Picks the tint color for the enemy health bar (`healthbar3dbw.dds`).
pub(crate) fn enemy_bar_color(hostile: bool) -> Color {
    if hostile {
        ENEMY_HOSTILE
    } else {
        ENEMY_NEUTRAL
    }
}

/// Computes the horizontal offset `left` for the first of two tiled `HUD_COMPASS_FACE`
/// strips (`width = strip_360` each) so `heading_deg` sits dead-center in `view_width`
/// and wraps seamlessly across 0/360 degrees.
pub(crate) fn compass_face_offset(heading_deg: f32, strip_360: f32, view_width: f32) -> f32 {
    if !heading_deg.is_finite() || !strip_360.is_finite() || strip_360 <= 0.0 {
        return 0.0;
    }
    let norm = heading_deg.rem_euclid(360.0) / 360.0;
    let center_x = norm * strip_360;
    let mut left = view_width * 0.5 - center_x;
    while left > 0.0 {
        left -= strip_360;
    }
    while left <= -strip_360 {
        left += strip_360;
    }
    left
}

/// Shortest signed angular delta `(bearing - heading)` wrapped to `[-180.0, 180.0)`.
#[cfg(test)]
pub(crate) fn signed_angle_delta(heading_deg: f32, bearing_deg: f32) -> f32 {
    if !heading_deg.is_finite() || !bearing_deg.is_finite() {
        return 0.0;
    }
    (bearing_deg - heading_deg + 540.0).rem_euclid(360.0) - 180.0
}

/// Safe inner margin (in interface units) kept clear of the left/right brass bezel of
/// `hud_compass_frame.dds` so cardinal/intercardinal letters never clip mid-glyph (`B38`).
pub(crate) const COMPASS_LABEL_EDGE_MARGIN: f32 = 16.0;
/// Soft fade distance (in interface units) just inside [`COMPASS_LABEL_EDGE_MARGIN`].
pub(crate) const COMPASS_LABEL_FADE_BAND: f32 = 10.0;

/// Computes the opacity (`0.0..=1.0`) for a compass cardinal/intercardinal label centered
/// at `x_in_view` with half-width `half_w` inside a `view_width` aperture (`B38`).
/// Returns `0.0` whenever any part of the label would touch or clip against the brass bezel.
pub(crate) fn compass_cardinal_edge_alpha(x_in_view: f32, half_w: f32, view_width: f32) -> f32 {
    if !x_in_view.is_finite() || !half_w.is_finite() || !view_width.is_finite() || view_width <= 0.0 {
        return 0.0;
    }
    let hw = half_w.max(0.0);
    let left_clear = (x_in_view - hw) - COMPASS_LABEL_EDGE_MARGIN;
    let right_clear = (view_width - COMPASS_LABEL_EDGE_MARGIN) - (x_in_view + hw);
    let edge_clear = left_clear.min(right_clear);
    if edge_clear <= 0.0 {
        0.0
    } else {
        (edge_clear / COMPASS_LABEL_FADE_BAND).clamp(0.0, 1.0)
    }
}

/// Projects a world bearing onto the compass ribbon as a normalized fraction `[0.0, 1.0]`.
#[cfg(test)]
pub(crate) fn compass_fraction(heading_deg: f32, bearing_deg: f32, half_fov_deg: f32) -> Option<f32> {
    if !half_fov_deg.is_finite() || half_fov_deg <= 0.0 {
        return None;
    }
    let delta = signed_angle_delta(heading_deg, bearing_deg);
    if delta.abs() > half_fov_deg {
        return None;
    }
    Some(0.5 + delta / (2.0 * half_fov_deg))
}

/// Projects a `CompassView` offset (`compass.rs`, scaled to `STRIP.x = 1024` per 360°)
/// onto the Oblivion compass ribbon `[0.0, 1.0]`. Quest and Player markers clamp cleanly
/// to the ribbon edges `[0.04, 0.96]`.
pub(crate) fn compass_marker_fraction(mark: Mark, strip_offset: f32, half_fov_deg: f32) -> Option<f32> {
    if !strip_offset.is_finite() || !half_fov_deg.is_finite() || half_fov_deg <= 0.0 {
        return None;
    }
    let deg = strip_offset * 360.0 / STRIP.x;
    let raw = 0.5 + deg / (2.0 * half_fov_deg);
    match mark {
        Mark::Quest | Mark::Player => Some(raw.clamp(0.04, 0.96)),
        _ if deg.abs() <= half_fov_deg => Some(raw.clamp(0.03, 0.97)),
        _ => None,
    }
}

/// Color & size (in interface units) for a compass marker kind.
fn compass_marker_style(mark: Mark) -> (Color, f32, bool) {
    match mark {
        Mark::Quest => (COMPASS_MARKER_QUEST, 14.0, false),
        Mark::Player => (COMPASS_MARKER_PLAYER, 8.5, true),
        Mark::Found => (COMPASS_MARKER_FOUND, 7.0, true),
        Mark::Place => (COMPASS_MARKER_PLACE, 7.0, true),
        Mark::Hostile => (COMPASS_MARKER_HOSTILE, 6.5, true),
        Mark::Companion => (COMPASS_MARKER_COMPANION, 6.0, false),
        Mark::Actor => (COMPASS_MARKER_ACTOR, 5.5, false),
        Mark::Door => (COMPASS_MARKER_DOOR, 5.5, false),
    }
}

/// Truncates a label to fit cleanly under a compact HUD card.
pub(crate) fn compact_label(raw: &str, max_chars: usize) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() || max_chars == 0 {
        return String::new();
    }
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_string();
    }
    if max_chars == 1 {
        return ".".into();
    }
    let mut out: String = trimmed.chars().take(max_chars - 1).collect();
    out.push('.');
    out
}

/// Computes the stealth eye tint.
pub(crate) fn stealth_eye_look(sneak: Sneak) -> Color {
    match sneak {
        Sneak::Hidden => Color::srgba(0.76, 0.62, 0.34, 0.32),
        Sneak::Detected => Color::srgba(0.96, 0.82, 0.36, 0.90),
        Sneak::Caution => Color::srgba(0.98, 0.56, 0.16, 0.95),
        Sneak::Danger => Color::srgba(0.94, 0.22, 0.18, 1.00),
    }
}

/// Splits a raw notification string (such as `"Quest Updated: Tutorial\nYour Fatigue is low..."`)
/// into an optional heading line and clean body text without collapsing newlines (`B37`).
pub(crate) fn split_oblivion_notice(raw: &str) -> (Option<String>, String) {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return (None, String::new());
    }
    if let Some((first, rest)) = trimmed.split_once('\n') {
        let head = first.trim();
        let body = rest.trim_start_matches('\n').trim();
        if !head.is_empty() && !body.is_empty() {
            return (Some(head.to_string()), body.to_string());
        }
        if !body.is_empty() {
            return (None, body.to_string());
        }
        return (None, head.to_string());
    }
    (None, trimmed.to_string())
}

/// Formats an active `QuestNotice` into a heading + body line for the top-left Oblivion banner.
fn format_quest_notice(n: &QuestNotice) -> Option<(Option<String>, String)> {
    match n {
        QuestNotice::Added(name)
        | QuestNotice::Completed(name)
        | QuestNotice::Failed(name)
        | QuestNotice::Discovered(name) => {
            let trimmed = name.trim();
            if trimmed.is_empty() {
                return None;
            }
            let head = quest_messages::label(n).map(str::to_string);
            Some((head, trimmed.to_string()))
        }
        QuestNotice::Objectives(list) => {
            let lines: Vec<String> = list
                .iter()
                .map(quest_messages::objective_text)
                .filter(|s| !s.is_empty())
                .collect();
            if lines.is_empty() {
                None
            } else {
                Some((None, lines.join("  |  ")))
            }
        }
    }
}

// ---- ECS markers & plugin registration -----------------------------------------------

#[derive(Component)]
pub(crate) struct OblivionHudRoot;

#[derive(Component, Clone, Copy, PartialEq, Eq)]
enum PoolBar {
    Health,
    Magicka,
    Fatigue,
}

#[derive(Component)]
struct PoolFill(PoolBar);

#[derive(Component)]
struct WeaponCardImage;

#[derive(Component)]
struct WeaponCardCndTrough;

#[derive(Component)]
struct WeaponCardCndFill;

#[derive(Component)]
struct WeaponCardChargeTrough;

#[derive(Component)]
struct WeaponCardChargeFill;

#[derive(Component)]
struct WeaponCardLabel;

#[derive(Component)]
struct SpellCardImage;

#[derive(Component)]
struct SpellCardBadge;

#[derive(Component)]
struct SpellCardLabel;

#[derive(Component)]
struct CompassFaceStrip;

#[derive(Component, Clone, Copy)]
struct CompassCardinalLabel {
    center_x: f32,
    half_w: f32,
}

#[derive(Component)]
struct CompassMarkerSlot(usize);

#[derive(Component)]
struct CompassGoalSlot(usize);

#[derive(Component)]
struct StealthEyeRoot;

#[derive(Component)]
struct StealthEyeImage;

#[derive(Component)]
pub(crate) struct BreathMeterRoot;

#[derive(Component)]
pub(crate) struct BreathMeterFill;

#[derive(Component)]
struct EnemyBarRoot;

#[derive(Component)]
struct EnemyBarFill;

#[derive(Component)]
struct EnemyBarLabel;

#[derive(Component)]
struct ActivatorPromptRoot;

#[derive(Component)]
pub(crate) struct ActivatorPromptIcon {
    is_sheet: bool,
}

#[derive(Component)]
struct ActivatorPromptLabel;

#[derive(Component)]
struct ActivatorPromptAction;

#[derive(Component)]
struct LocationTitleLabel;

#[derive(Component)]
struct NotifyBanner;

#[derive(Component)]
struct NotifyTextHolder;

/// Tracks one-time Gate 4 HUD BSA texture load confirmation.
#[derive(Resource, Default)]
struct HudBsaLogged {
    done: bool,
    loaded: usize,
    missing: usize,
}

/// Registers the authentic Oblivion HUD systems. Safe to call unconditionally: every
/// system checks [`nvf_assets::data::oblivion_game`] and is a zero-allocation no-op on FNV/TTW.
pub(crate) fn add_systems(app: &mut App) {
    app.init_resource::<OblivionHudState>()
        .init_resource::<OblivionBsaAssets>()
        .init_resource::<OblivionUiSettings>()
        .init_resource::<HudBsaLogged>()
        .add_systems(
            Update,
            (
                gather,
                sync_root,
                draw_bars_and_cards,
                draw_compass,
                draw_crosshair_and_eye,
                draw_breath_meter,
                draw_enemy_health,
                draw_activator_prompt,
                draw_notifications,
            )
                .chain()
                .run_if(first_render_substep)
                .in_set(PlaySet::Ui)
                .after(HudSet),
        )
        .add_systems(
            PostUpdate,
            hide_fnv_hud
                .run_if(first_render_substep)
                .after(nvf_play::hud::HudHidePartsSet)
                .before(nvf_play::tiles::vanilla::HideHandBuiltSet)
                .before(bevy::camera::visibility::VisibilitySystems::VisibilityPropagate),
        );
}

// ---- Gathering live session state ----------------------------------------------------

#[derive(SystemParam)]
struct GatherExtra<'w> {
    menu_state: Option<Res<'w, OblivionMenuState>>,
    menu_cache: Option<Res<'w, OblivionMenuCache>>,
    breath: Option<Res<'w, PlayerBreath>>,
    target: Option<Res<'w, HudTarget>>,
    ui_settings: Option<Res<'w, OblivionUiSettings>>,
    obl_combat: Option<Res<'w, crate::oblivion_combat::OblivionCombatState>>,
    obl_magic_rt: Option<Res<'w, crate::oblivion_magic::OblivionMagicRuntime>>,
    location: Option<Res<'w, nvf_play::Location>>,
    play: Option<Res<'w, nvf_play::PlayWorld>>,
    player: Option<Res<'w, nvf_play::player::Player>>,
    activate: Option<Res<'w, nvf_play::activate::Target>>,
    mount_look: Option<Res<'w, nvf_play::activate::MountUnderReticle>>,
    photo_mode: Option<Res<'w, nvf_play_photo::photo_mode::PhotoMode>>,
    menus_hidden: Option<Res<'w, nvf_play::free_cam::MenusHidden>>,
    hud_hidden: Option<Res<'w, nvf_play::hud::HudHidden>>,
}

/// Pure HUD visibility gate honoring `HudView::shown`, Photo Mode, `tm` (`MenusHidden`),
/// and `HudHidden` (`B26` / `tm` HUD hide).
pub const fn oblivion_hud_visible(
    view_shown: bool,
    photo_mode: bool,
    menus_hidden: bool,
    hud_hidden: bool,
) -> bool {
    view_shown && !photo_mode && !menus_hidden && !hud_hidden
}

/// Rate-limited state for the Oblivion over-encumbered HUD notice (`B124`).
#[derive(Default, Clone, Debug)]
pub(crate) struct OverencumberedNotice {
    was_over: bool,
    display_secs: f32,
    cooldown_secs: f32,
    last_feet: Option<[f32; 3]>,
    text: String,
}

pub(crate) const OVERENCUMBERED_DISPLAY_SECS: f32 = 3.0;
pub(crate) const OVERENCUMBERED_COOLDOWN_SECS: f32 = 6.0;
const OVERENCUMBERED_FADE_SECS: f32 = 0.6;

/// Reads the winning `sOverEncumbered` GMST from the live simulation world first
/// (honoring both loaded plugin overrides and runtime session `setting_changes`, `B124`),
/// falling back to the script stand-in world and then a neutral generic message only when
/// absent or empty.
pub(crate) fn overencumbered_notice_text(
    sim: Option<&SimState>,
    script: Option<&ScriptState>,
) -> String {
    let from_sim = sim.and_then(|s| match s.world.setting_value("sOverEncumbered") {
        Some(fnv_sim::settings::Setting::Str(st)) => {
            let trimmed = st.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        }
        _ => None,
    });
    if let Some(msg) = from_sim {
        return msg;
    }
    if let Some(fnv_sim::settings::Setting::Str(s)) = script
        .and_then(|s| s.rt.as_ref())
        .and_then(|rt| rt.game.world.setting_value("sOverEncumbered"))
    {
        let trimmed = s.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    "You are over-encumbered.".to_string()
}

/// Pure step helper for the over-encumbered HUD banner: triggers immediately on the
/// `false -> true` transition, re-triggers when walking while over-encumbered after
/// [`OVERENCUMBERED_COOLDOWN_SECS`], and clears cleanly once below carry capacity.
pub(crate) fn step_overencumbered_notice(
    st: &mut OverencumberedNotice,
    over: bool,
    moving: bool,
    dt: f32,
    gmst_text: &str,
) -> Option<NoticeSnapshot> {
    let dt = if dt.is_finite() && dt > 0.0 { dt } else { 0.0 };
    if !over {
        st.was_over = false;
        st.display_secs = 0.0;
        st.cooldown_secs = 0.0;
        return None;
    }
    st.cooldown_secs = (st.cooldown_secs - dt).max(0.0);
    st.display_secs = (st.display_secs - dt).max(0.0);
    if !st.was_over || (moving && st.cooldown_secs <= 0.0) {
        st.was_over = true;
        st.text = gmst_text.to_string();
        st.display_secs = OVERENCUMBERED_DISPLAY_SECS;
        st.cooldown_secs = OVERENCUMBERED_COOLDOWN_SECS;
    }
    if st.display_secs > 0.0 {
        let alpha = (st.display_secs / OVERENCUMBERED_FADE_SECS).clamp(0.0, 1.0);
        Some(NoticeSnapshot {
            heading: None,
            body: st.text.clone(),
            alpha,
        })
    } else {
        None
    }
}

#[allow(clippy::too_many_arguments)]
fn gather(
    view: Res<HudView>,
    combat: Option<Res<Combat>>,
    sim: Option<Res<SimState>>,
    script: Option<Res<ScriptState>>,
    quest: Option<Res<QuestMessages>>,
    corner: Option<Res<CornerMessages>>,
    time: Option<Res<Time>>,
    extra: GatherExtra,
    bindings: Option<Res<nvf_play::bindings::Bindings>>,
    mut overenc: Local<OverencumberedNotice>,
    mut cached_place: Local<Option<(nvf_play::Location, [i32; 2], String)>>,
    mut state: ResMut<OblivionHudState>,
) {
    if !nvf_assets::data::oblivion_game() {
        return;
    }

    let shown = oblivion_hud_visible(
        view.shown,
        extra.photo_mode.as_deref().is_some_and(|p| p.on),
        extra.menus_hidden.as_deref().is_some_and(|m| m.0),
        extra.hud_hidden.as_deref().is_some_and(|h| h.on),
    );
    if !shown {
        if state.shown {
            state.shown = false;
        }
        return;
    }

    let layout = extra
        .ui_settings
        .as_deref()
        .map_or_else(current_ui_layout, |s| s.layout);

    let game = script.as_deref().and_then(|s| s.rt.as_ref()).map(|rt| &rt.game);
    let obl = game.and_then(|g| g.player.oblivion.as_ref());
    let obl_magic = game.and_then(|g| g.player.oblivion_magic.as_ref());

    // Authoritative player health comes 1:1 from `HudView::health` (`actor_health / max_health`),
    // which uses Oblivion's `obl.max_health` so HUD health never desyncs from lethal HP.
    let health = if view.health.is_finite() {
        clamp_ratio(view.health)
    } else {
        obl.map(|o| pool_ratio(o.health, o.max_health, 1.0)).unwrap_or(1.0)
    };
    let magicka = obl
        .map(|o| pool_ratio(o.magicka, o.max_magicka(), 1.0))
        .unwrap_or(1.0);
    let fatigue = obl
        .map(|o| pool_ratio(o.fatigue, o.max_fatigue(), view.action_points))
        .unwrap_or_else(|| clamp_ratio(view.action_points));

    // Breath meter (only while submerged or refilling).
    let breath = extra
        .breath
        .as_deref()
        .and_then(|b| breath_ratio(b.under(), b.share()));

    // Active weapon name, dynamic record ICON DDS path, condition, and enchantment charge.
    let weapon_id = combat
        .as_deref()
        .and_then(Combat::player_weapon)
        .or_else(|| {
            extra
                .obl_combat
                .as_deref()
                .and_then(|c| c.weapon.as_ref().map(|w| w.form_id))
        });
    let raw_weapon_name = weapon_id
        .and_then(|id| sim.as_deref()?.forms.get(id))
        .and_then(|b| b.name.clone());
    let weapon_icon_path = weapon_id
        .and_then(|id| sim.as_deref()?.forms.item(id))
        .and_then(|it| it.icon.clone())
        .filter(|s| !s.trim().is_empty())
        .map(|s| normalize_icon_path(&s));
    let weapon_condition = extra
        .obl_combat
        .as_deref()
        .and_then(|c| c.weapon.as_ref())
        .filter(|w| Some(w.form_id) == weapon_id)
        .map(|w| clamp_ratio(w.condition))
        .or_else(|| view.weapon.condition.map(clamp_ratio));
    let weapon_charge = extra
        .obl_magic_rt
        .as_deref()
        .and_then(|rt| rt.equipped_weapon_enchant.as_ref())
        .filter(|e| Some(e.form_id) == weapon_id && e.max_charge.is_finite() && e.max_charge > 0.0)
        .map(|e| clamp_ratio(e.current_charge / e.max_charge))
        .or_else(|| {
            weapon_id.and_then(|id| {
                let ench = extra.menu_cache.as_deref()?.magic.enchantments.get(&id)?;
                (ench.charge_amount > 0).then_some(1.0)
            })
        });
    let weapon_label = match raw_weapon_name.as_deref() {
        Some(n) if !n.trim().is_empty() => compact_label(n, 9),
        _ => "Fists".to_string(),
    };

    // Active spell: prefer player's explicitly selected spell in OblivionMenuState,
    // falling back to first known spell; resolve real effect DDS via magic_effect_icon_path.
    let active_effects = obl_magic
        .map_or(0, |m| m.active_effects.len())
        .max(
            extra
                .obl_magic_rt
                .as_deref()
                .map_or(0, |rt| rt.state.active_effects.len()),
        );
    let selected_spell_id = extra
        .menu_state
        .as_deref()
        .and_then(|m| m.active_spell)
        .or_else(|| obl.and_then(|o| o.known_spells.first().copied()));

    let (spell_icon_path, spell_school, spell_name) = match selected_spell_id {
        Some(id) => {
            let name = sim
                .as_deref()
                .and_then(|s| s.forms.get(id))
                .and_then(|b| b.name.clone())
                .or_else(|| {
                    extra
                        .menu_cache
                        .as_deref()
                        .and_then(|c| c.magic.spells.get(&id))
                        .map(|sp| sp.name.clone())
                });
            let first_effect = extra.menu_cache.as_deref().and_then(|cache| {
                let sp = cache.magic.spells.get(&id)?;
                let eff_item = sp.effects.first()?;
                cache.magic.effect_by_sig(eff_item.effect_sig)
            });
            let school = first_effect
                .map(|e| e.school)
                .or_else(|| obl_magic.and_then(|m| m.active_effects.last().map(|e| e.school)))
                .or_else(|| {
                    extra
                        .obl_magic_rt
                        .as_deref()
                        .and_then(|rt| rt.state.active_effects.last().map(|e| e.school))
                });
            let icon = first_effect.map(|e| magic_effect_icon_path(&e.name, e.school).to_string());
            (icon, school, name)
        }
        None => {
            let last_eff = obl_magic
                .and_then(|m| m.active_effects.last())
                .or_else(|| {
                    extra
                        .obl_magic_rt
                        .as_deref()
                        .and_then(|rt| rt.state.active_effects.last())
                });
            let school = last_eff.map(|e| e.school);
            (None, school, None)
        }
    };
    let spell_label = match spell_name.as_deref().filter(|n| !n.trim().is_empty()) {
        Some(n) => compact_label(n, 9),
        None => spell_school
            .map_or("Magic", MagicSchool::name)
            .chars()
            .take(9)
            .collect(),
    };

    // Targeted actor health bar.
    let enemy = extra
        .target
        .as_deref()
        .and_then(|t| t.0.as_ref())
        .filter(|th| !th.name.trim().is_empty() && th.health.is_finite())
        .map(|th| EnemySnapshot {
            name: compact_label(&th.name, 28),
            health: clamp_ratio(th.health),
            hostile: th.hostile,
        });

    // Live world activator prompt centered under crosshair (`hud_reticle.xml`).
    // Activate prioritizes dismount even when looking at a different
    // object. Mirror that decision instead of exposing the target below.
    let riding = game.and_then(nvf_play::activate::mounted_oblivion_horse_id);
    let activator = if riding.is_some() {
        mounted_prompt(game, sim.as_deref(), extra.mount_look.as_deref().and_then(|m| m.0))
    } else { extra
        .activate
        .as_deref()
        .and_then(|t| t.0.as_ref())
        .filter(|a| a.prompted() && !a.name.trim().is_empty())
        .map(|a| {
            let sig = sim
                .as_deref()
                .and_then(|s| s.base_of(a.form_id).and_then(|b| s.forms.sig(b)));
            let kind = sim
                .as_deref()
                .and_then(|s| nvf_play::activate::classify_oblivion_target(s, game, a.form_id, &a.action));
            let crime = a.crime || a.action == nvf_play::activate::Action::Steal;
            let raw_verb = activator_verb(&a.action);
            let verb = if crime && raw_verb == "Take" {
                "Steal"
            } else if sig == Some(*b"BOOK") && raw_verb == "Take" {
                "Read"
            } else {
                raw_verb
            };
            ActivatorSnapshot {
                action: verb.to_string(),
                name: compact_label(&a.name, 38),
                icon_index: activator_icon_index(&a.action, sig, kind),
                crime,
            }
        }) };

    let over_now = nvf_play::player::OVERENCUMBERED.load(std::sync::atomic::Ordering::Relaxed);
    let moving_now = match (extra.player.as_deref(), overenc.last_feet) {
        (Some(p), Some(prev)) => (p.feet[0] - prev[0]).hypot(p.feet[1] - prev[1]) > 0.25,
        _ => false,
    };
    overenc.last_feet = extra.player.as_deref().map(|p| p.feet);
    let dt = time.as_deref().map_or(0.0, Time::delta_secs);
    let overenc_notice = if view.shown
        && (over_now || overenc.was_over || overenc.display_secs > 0.0 || overenc.cooldown_secs > 0.0)
    {
        let msg = if over_now {
            overencumbered_notice_text(sim.as_deref(), script.as_deref())
        } else {
            String::new()
        };
        step_overencumbered_notice(&mut overenc, over_now, moving_now, dt, &msg)
    } else {
        None
    };

    // Active notification banner (quest notices take priority over corner notices and
    // over-encumbered warnings).
    let notice = if !view.shown {
        None
    } else if let Some((q, Some(n))) = quest.as_deref().map(|q| (q, q.showing())) {
        let alpha = q.strength(0.0).clamp(0.0, 1.0);
        format_quest_notice(n)
            .filter(|_| alpha > 0.01)
            .map(|(heading, body)| NoticeSnapshot {
                heading,
                body,
                alpha,
            })
    } else if let Some((c, Some(n))) = corner.as_deref().map(|c| (c, c.showing())) {
        let alpha = c.strength().clamp(0.0, 1.0);
        let raw = n.text.trim();
        if !raw.is_empty() && alpha > 0.01 {
            let (heading, body) = split_oblivion_notice(raw);
            Some(NoticeSnapshot {
                heading,
                body,
                alpha,
            })
        } else {
            overenc_notice
        }
    } else {
        overenc_notice
    };

    let notice = notice.map(|mut notice| {
        let world = sim.as_deref().map(|s| &s.world).or_else(|| game.map(|g| &g.world));
        if notice.body.contains('&') {
            notice.body = nvf_play::lockpick::help::expand_oblivion_text(&notice.body, bindings.as_deref(), world);
        }
        if let Some(title) = notice.heading.as_mut().filter(|s| s.contains('&')) {
            *title = nvf_play::lockpick::help::expand_oblivion_text(title, bindings.as_deref(), world);
        }
        notice
    });

    let location_name = match (
        extra.play.as_deref(),
        extra.location.as_deref(),
        extra.player.as_deref(),
    ) {
        (Some(pw), Some(loc), Some(p)) => {
            let cell_xy = if loc.interior.is_some() {
                [0, 0]
            } else {
                [(p.feet[0] / 64.0).floor() as i32, (p.feet[1] / 64.0).floor() as i32]
            };
            if let Some((prev_loc, prev_xy, prev_name)) = cached_place.as_ref() {
                if *prev_loc == *loc && *prev_xy == cell_xy {
                    prev_name.clone()
                } else {
                    let name = nvf_play::pipboy::data::place_name(&pw.0, *loc, p.feet)
                        .trim()
                        .to_string();
                    *cached_place = Some((*loc, cell_xy, name.clone()));
                    name
                }
            } else {
                let name = nvf_play::pipboy::data::place_name(&pw.0, *loc, p.feet)
                    .trim()
                    .to_string();
                *cached_place = Some((*loc, cell_xy, name.clone()));
                name
            }
        }
        _ => String::new(),
    };

    let next = OblivionHudState {
        shown,
        layout,
        health,
        magicka,
        fatigue,
        breath,
        heading_deg: view.heading,
        weapon_icon_path,
        weapon_label,
        weapon_condition,
        weapon_charge,
        spell_icon_path,
        spell_school,
        spell_label,
        active_effects,
        sneak: match view.sneak.filter(|_| riding.is_none()) {
            Some(Sneak::Hidden)
                if game.is_some_and(|g| !g.player_detectors_for_sneak().is_empty()) =>
            {
                Some(Sneak::Detected)
            }
            other => other,
        },
        location_name,
        enemy,
        activator,
        notice,
    };
    state.set_if_neq(next);
}

// ---- Hiding FNV HUD nodes in Oblivion mode -------------------------------------------

#[allow(clippy::type_complexity)]
fn hide_fnv_hud(
    mut nodes: Query<
        &mut Visibility,
        Or<(
            With<nvf_play::hud::HpPiece>,
            With<nvf_play::hud::ApPiece>,
            With<nvf_play::hud::SneakText>,
            With<nvf_play::reticle::Root>,
            With<nvf_play::tiles::vanilla::EnemyPiece>,
            With<nvf_play::tiles::vanilla::WordsRoot>,
            With<nvf_play::tiles::vanilla::LimbRoot>,
            With<nvf_play::tiles::vanilla::MeterRoot>,
            With<nvf_play::tiles::vanilla::BreathRoot>,
            With<nvf_play::tiles::vanilla::MessagesArea>,
            With<nvf_play::tiles::vanilla::QuestArea>,
        )>,
    >,
) {
    if !nvf_assets::data::oblivion_game() {
        return;
    }
    for mut v in &mut nodes {
        v.set_if_neq(Visibility::Hidden);
    }
}

// ---- Spawning & font helpers ---------------------------------------------------------

struct OblFonts {
    title: Face,
    small: Face,
}

impl OblFonts {
    fn load(data: Option<&GameData>, images: &mut Assets<Image>, bc: bool) -> Self {
        Self {
            title: face(OBLIVION_FONT_TITLE, plain_font(28.0, 13.0), data, images, bc),
            small: face(OBLIVION_FONT_SMALL, plain_font(18.0, 9.0), data, images, bc),
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn spawn_obl_text(
    p: &mut ChildSpawnerCommands,
    face: &Face,
    text: &str,
    x: f32,
    base: f32,
    target_height: f32,
    color: Color,
    center_in: Option<f32>,
) {
    spawn_obl_text_styled(p, face, text, x, base, target_height, color, center_in, Some(Color::srgba(0.0, 0.0, 0.0, (color.alpha() * 0.92).clamp(0.0, 0.96))));
}

/// Renders Oblivion bitmap text with optional subtle halo/outline color (`None` for crisp
/// un-outlined parchment ink matching original 2006 scroll notifications, `B37`).
#[allow(clippy::too_many_arguments)]
fn spawn_obl_text_styled(
    p: &mut ChildSpawnerCommands,
    face: &Face,
    text: &str,
    x: f32,
    base: f32,
    target_height: f32,
    color: Color,
    center_in: Option<f32>,
    outline: Option<Color>,
) {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return;
    }
    let Some(line) = face.font.lines(trimmed, None).into_iter().next() else {
        return;
    };
    let scale = (target_height / face.font.size.max(1.0)).clamp(0.35, 2.0);
    let left = match center_in {
        Some(width) => x + (width - line.width * scale) * 0.5,
        None => x,
    };
    if face.image.is_some() {
        if let Some(outline_col) = outline {
            for (ox, oy) in [(-1.2, 0.0), (1.2, 0.0), (0.0, -1.2), (0.0, 1.2)] {
                set_scaled_bitmap_line(p, face, &line, left + ox, base + oy, scale, outline_col, ());
            }
        }
        set_scaled_bitmap_line(p, face, &line, left, base, scale, color, ());
    } else {
        let mut e = p.spawn((
            Node {
                position_type: PositionType::Absolute,
                left: u(left),
                top: u(base - target_height * 0.85),
                ..default()
            },
            Text::new(trimmed.to_string()),
            TextFont {
                font_size: font_units(target_height * 0.95),
                ..default()
            },
            TextColor(color),
            Pickable::IGNORE,
        ));
        if let Some(outline_col) = outline {
            e.insert(TextShadow {
                offset: Vec2::splat(1.5),
                color: outline_col,
            });
        }
    }
}

fn spawn_ribbon_bar(
    p: &mut ChildSpawnerCommands,
    bsa: &OblivionBsaAssets,
    bar: PoolBar,
    empty_path: &str,
    full_path: &str,
) {
    // Classic L-02: Oblivion's `hud_ribbon_*_full.dds` (256x16) carries transparent
    // power-of-2 padding outside `[0..163, 0..11]` (63.7% x 68.8%), and `_empty.dds`
    // carries padding outside `[0..189, 0..16]` (73.8% x 100%). Oversizing inside
    // `Overflow::clip()` makes 100% fill span the entire bar trough cleanly.
    let (eu, ev) = hud_ribbon_crop_uv(empty_path);
    let (fu, fv) = hud_ribbon_crop_uv(full_path);
    p.spawn((
        Node {
            position_type: PositionType::Relative,
            width: u(BAR_WIDTH),
            height: u(BAR_HEIGHT),
            overflow: Overflow::clip(),
            ..default()
        },
        Pickable::IGNORE,
    ))
    .with_children(|track| {
        if let Some(empty) = bsa.peek(empty_path) {
            track.spawn((
                Node {
                    position_type: PositionType::Absolute,
                    left: u(0.0),
                    top: u(0.0),
                    width: Val::Percent(100.0 / eu),
                    height: Val::Percent(100.0 / ev),
                    ..default()
                },
                ImageNode {
                    color: Color::WHITE,
                    image_mode: NodeImageMode::Stretch,
                    ..ImageNode::new(empty)
                },
                Pickable::IGNORE,
            ));
        }
        // [documented: menus/main/hud_main_menu.xml] the 163x11 fill
        // starts at (11, 2) inside the 189x16 capped trough.
        track
            .spawn((
                PoolFill(bar),
                Node {
                    position_type: PositionType::Absolute,
                    left: u(BAR_WIDTH * 11.0 / 189.0),
                    top: u(BAR_HEIGHT * 2.0 / 16.0),
                    height: u(BAR_HEIGHT * 11.0 / 16.0),
                    width: Val::Percent(100.0 * 163.0 / 189.0),
                    overflow: Overflow::clip(),
                    ..default()
                },
                Pickable::IGNORE,
            ))
            .with_children(|clip| {
                if let Some(full) = bsa.peek(full_path) {
                    clip.spawn((
                        Node {
                            position_type: PositionType::Absolute,
                            left: u(0.0),
                            top: u(0.0),
                            width: u(BAR_WIDTH * 163.0 / 189.0 / fu),
                            height: u(BAR_HEIGHT * 11.0 / 16.0 / fv),
                            ..default()
                        },
                        ImageNode {
                            color: Color::WHITE,
                            image_mode: NodeImageMode::Stretch,
                            ..ImageNode::new(full)
                        },
                        Pickable::IGNORE,
                    ));
                }
            });
    });
}

fn spawn_compass_widget(p: &mut ChildSpawnerCommands, bsa: &OblivionBsaAssets, layout: OblivionUiLayout) {
    let container_node = match layout {
        // Standalone taller compass positioned cleanly to the right of the free weapon/spell icons
        // so gameplay uses 3 independent ribbons + free icons + separate compass (no continuous menu dock).
        OblivionUiLayout::Classic => Node {
            position_type: PositionType::Relative,
            margin: UiRect::left(u(10.0)),
            width: u(COMPASS_WIDTH),
            height: u(COMPASS_HEIGHT),
            align_items: AlignItems::Center,
            justify_content: JustifyContent::Center,
            ..default()
        },
        OblivionUiLayout::Remastered => Node {
            position_type: PositionType::Absolute,
            left: Val::Percent(50.0),
            margin: UiRect::left(u(-COMPASS_WIDTH * 0.5)),
            top: u(18.0),
            width: u(COMPASS_WIDTH),
            height: u(COMPASS_HEIGHT),
            align_items: AlignItems::Center,
            justify_content: JustifyContent::Center,
            ..default()
        },
    };

    p.spawn((container_node, Pickable::IGNORE)).with_children(|box_node| {
        // Translucent parchment glass backing filling 100% of the inner brass aperture
        // (zero top/bottom gap inside `HUD_COMPASS_FRAME`, matching 2006 `B38_compass.png`).
        box_node
            .spawn((
                Node {
                    position_type: PositionType::Relative,
                    width: u(COMPASS_VIEW_WIDTH),
                    height: u(COMPASS_VIEW_HEIGHT),
                    overflow: Overflow::clip(),
                    ..default()
                },
                BackgroundColor(Color::srgba(0.76, 0.73, 0.64, 0.42)),
                Pickable::IGNORE,
            ))
            .with_children(|viewport| {
                if let Some(back) = bsa.peek(paths::HUD_BACK) {
                    viewport.spawn((
                        Node {
                            position_type: PositionType::Absolute,
                            left: Val::Px(0.0),
                            top: Val::Px(0.0),
                            width: Val::Percent(100.0),
                            height: Val::Percent(100.0),
                            ..default()
                        },
                        ImageNode {
                            color: Color::srgba(0.92, 0.88, 0.78, 0.48),
                            image_mode: NodeImageMode::Stretch,
                            rect: Some(Rect::new(0.0, 0.0, 620.0, 71.0)),
                            ..ImageNode::new(back)
                        },
                        Pickable::IGNORE,
                    ));
                }

                // Scrolling compass strip anchored flush to the bottom brass bezel (`bottom: 0`)
                // with exact 1:1 tick UV aspect (`768px` per 360°, ticks `y=50..64`) + crisp
                // Oblivion serif cardinal letters (`N / NE / E / SE / S / SW / W / NW`) populated
                // via `OblFonts` in `draw_compass` (`B38`).
                viewport
                    .spawn((
                        CompassFaceStrip,
                        Node {
                            position_type: PositionType::Absolute,
                            left: u(0.0),
                            bottom: u(0.0),
                            width: u(COMPASS_STRIP_360 * 2.0),
                            height: u(COMPASS_VIEW_HEIGHT),
                            ..default()
                        },
                        Pickable::IGNORE,
                    ))
                    .with_children(|strip| {
                        if let Some(face_tex) = bsa.peek(paths::HUD_COMPASS_FACE) {
                            for cycle in 0..2 {
                                strip.spawn((
                                    Node {
                                        position_type: PositionType::Absolute,
                                        left: u(cycle as f32 * COMPASS_STRIP_360),
                                        bottom: u(0.0),
                                        width: u(COMPASS_STRIP_360),
                                        height: u(COMPASS_TICK_HEIGHT),
                                        ..default()
                                    },
                                    ImageNode {
                                        // Lower tick rail of `hud_compass_face.dds` (768px = 360°).
                                        color: Color::srgba(0.96, 0.93, 0.84, 0.92),
                                        rect: Some(Rect::new(768.0, 50.0, 1536.0, 64.0)),
                                        image_mode: NodeImageMode::Stretch,
                                        ..ImageNode::new(face_tex.clone())
                                    },
                                    Pickable::IGNORE,
                                ));
                            }
                        }
                    });

                // Dynamic non-quest marker pips sitting cleanly inside the aperture along the tick rail.
                for slot in 0..MAX_COMPASS_MARKERS {
                    viewport.spawn((
                        CompassMarkerSlot(slot),
                        Node {
                            position_type: PositionType::Absolute,
                            bottom: u(4.0),
                            width: u(6.5),
                            height: u(6.5),
                            ..default()
                        },
                        UiTransform {
                            rotation: Rot2::radians(std::f32::consts::FRAC_PI_4),
                            ..UiTransform::IDENTITY
                        },
                        BackgroundColor(COMPASS_MARKER_FOUND),
                        Visibility::Hidden,
                        Pickable::IGNORE,
                    ));
                }

                // Dynamic quest marker slots using real `HUD_COMPASS_GOAL` (32x64) inside the aperture.
                if let Some(goal_tex) = bsa.peek(paths::HUD_COMPASS_GOAL) {
                    for slot in 0..4 {
                        viewport.spawn((
                            CompassGoalSlot(slot),
                            Node {
                                position_type: PositionType::Absolute,
                                bottom: u(3.0),
                                width: u(12.0),
                                height: u(24.0),
                                ..default()
                            },
                            ImageNode {
                                color: Color::WHITE,
                                image_mode: NodeImageMode::Stretch,
                                rect: Some(Rect::new(0.0, 0.0, 28.0, 42.0)),
                                ..ImageNode::new(goal_tex.clone())
                            },
                            Visibility::Hidden,
                            Pickable::IGNORE,
                        ));
                    }
                }
            });

        // Standalone bronze frame for the separate taller gameplay compass in both layouts.
        if let Some(frame_tex) = bsa.peek(paths::HUD_COMPASS_FRAME) {
            box_node.spawn((
                Node {
                    position_type: PositionType::Absolute,
                    left: Val::Px(0.0),
                    top: Val::Px(0.0),
                    width: Val::Percent(100.0),
                    height: Val::Percent(100.0),
                    ..default()
                },
                ImageNode {
                    color: Color::WHITE,
                    image_mode: NodeImageMode::Stretch,
                    rect: Some(Rect::new(0.0, 0.0, 220.0, 84.0)),
                    ..ImageNode::new(frame_tex)
                },
                ZIndex(4),
                Pickable::IGNORE,
            ));
        }
    });
}

fn spawn_oblivion_hud(commands: &mut Commands, bsa: &OblivionBsaAssets, layout: OblivionUiLayout) {
    commands
        .spawn((
            OblivionHudRoot,
            Node {
                position_type: PositionType::Absolute,
                width: Val::Percent(100.0),
                height: Val::Percent(100.0),
                ..default()
            },
            Visibility::Hidden,
            GlobalZIndex(25),
            Pickable::IGNORE,
        ))
        .with_children(|root| {
            // ---- 1. Bottom-Left Gameplay Cluster (3 capped ribbons + free icons + compass) ---
            // Continuous `HUD_FRAME`/`HUD_BACK` dock is reserved for menu overlays only.
            root.spawn((
                Node {
                    position_type: PositionType::Absolute,
                    left: u(CLUSTER_LEFT),
                    bottom: u(CLUSTER_BOTTOM),
                    height: u(DOCK_HEIGHT),
                    flex_direction: FlexDirection::Row,
                    align_items: AlignItems::FlexEnd,
                    ..default()
                },
                Pickable::IGNORE,
            ))
            .with_children(|dock| {
                // Floating location title above the bottom-left ribbons (`ref_21.jpg`).
                if layout == OblivionUiLayout::Classic {
                    dock.spawn((
                        LocationTitleLabel,
                        Node {
                            position_type: PositionType::Absolute,
                            left: u(0.0),
                            bottom: u(COMPASS_HEIGHT + 12.0),
                            height: u(20.0),
                            ..default()
                        },
                        Pickable::IGNORE,
                    ));
                }

                // 3 independently capped Health / Magicka / Fatigue real BSA ribbons.
                let bars_node = Node {
                    position_type: PositionType::Relative,
                    width: u(BAR_WIDTH),
                    margin: UiRect::bottom(u(4.0)),
                    flex_direction: FlexDirection::Column,
                    row_gap: u(BAR_GAP),
                    ..default()
                };
                dock.spawn((bars_node, ZIndex(1), Pickable::IGNORE))
                    .with_children(|bars| {
                        spawn_ribbon_bar(bars, bsa, PoolBar::Health, paths::HUD_RIBBON_HP_EMPTY, paths::HUD_RIBBON_HP_FULL);
                        spawn_ribbon_bar(bars, bsa, PoolBar::Magicka, paths::HUD_RIBBON_MP_EMPTY, paths::HUD_RIBBON_MP_FULL);
                        spawn_ribbon_bar(bars, bsa, PoolBar::Fatigue, paths::HUD_RIBBON_FP_EMPTY, paths::HUD_RIBBON_FP_FULL);
                    });

                // Free Weapon + Spell icons framed with their own real BSA brackets.
                let weapon_node = Node {
                    position_type: PositionType::Relative,
                    margin: UiRect::new(u(10.0), Val::Px(0.0), Val::Px(0.0), u(6.0)),
                    width: u(CARD_SIZE),
                    height: u(CARD_SIZE),
                    align_items: AlignItems::Center,
                    justify_content: JustifyContent::Center,
                    ..default()
                };
                let spell_node = Node {
                    position_type: PositionType::Relative,
                    margin: UiRect::new(u(CARD_GAP), Val::Px(0.0), Val::Px(0.0), u(6.0)),
                    width: u(CARD_SIZE),
                    height: u(CARD_SIZE),
                    align_items: AlignItems::Center,
                    justify_content: JustifyContent::Center,
                    ..default()
                };

                // Equipped Weapon Card.
                dock.spawn((weapon_node, ZIndex(2), Pickable::IGNORE))
                    .with_children(|sq| {
                            if let Some(def_w) = bsa.peek(paths::HUD_DEFAULT_WEAPON) {
                                sq.spawn((
                                    WeaponCardImage,
                                    Node {
                                        width: u(CARD_ICON_SIZE),
                                        height: u(CARD_ICON_SIZE),
                                        ..default()
                                    },
                                    ImageNode {
                                        color: Color::WHITE,
                                        image_mode: NodeImageMode::Stretch,
                                        ..ImageNode::new(def_w)
                                    },
                                    Pickable::IGNORE,
                                ));
                            } else {
                                sq.spawn((
                                    WeaponCardImage,
                                    Node {
                                        width: u(CARD_ICON_SIZE),
                                        height: u(CARD_ICON_SIZE),
                                        ..default()
                                    },
                                    ImageNode::default(),
                                    Pickable::IGNORE,
                                ));
                            }
                            // Enchanted weapon charge bar.
                            sq.spawn((
                                WeaponCardChargeTrough,
                                Node {
                                    position_type: PositionType::Absolute,
                                    left: u(4.0),
                                    right: u(4.0),
                                    bottom: u(6.0),
                                    height: u(2.5),
                                    overflow: Overflow::clip(),
                                    ..default()
                                },
                                BackgroundColor(Color::srgba(0.05, 0.05, 0.08, 0.80)),
                                Visibility::Hidden,
                                Pickable::IGNORE,
                            ))
                            .with_children(|ch| {
                                ch.spawn((
                                    WeaponCardChargeFill,
                                    Node {
                                        position_type: PositionType::Absolute,
                                        left: u(0.0),
                                        top: u(0.0),
                                        bottom: u(0.0),
                                        width: Val::Percent(100.0),
                                        ..default()
                                    },
                                    BackgroundColor(CHARGE_BLUE),
                                    Pickable::IGNORE,
                                ));
                            });
                            // Condition bar along bottom edge.
                            sq.spawn((
                                WeaponCardCndTrough,
                                Node {
                                    position_type: PositionType::Absolute,
                                    left: u(4.0),
                                    right: u(4.0),
                                    bottom: u(2.5),
                                    height: u(3.0),
                                    overflow: Overflow::clip(),
                                    ..default()
                                },
                                BackgroundColor(Color::srgba(0.05, 0.04, 0.02, 0.84)),
                                Visibility::Hidden,
                                Pickable::IGNORE,
                            ))
                            .with_children(|cnd| {
                                cnd.spawn((
                                    WeaponCardCndFill,
                                    Node {
                                        position_type: PositionType::Absolute,
                                        left: u(0.0),
                                        top: u(0.0),
                                        bottom: u(0.0),
                                        width: Val::Percent(100.0),
                                        ..default()
                                    },
                                    BackgroundColor(CND_GOOD),
                                    Pickable::IGNORE,
                                ));
                            });
                            sq.spawn((
                                WeaponCardLabel,
                                Node {
                                    position_type: PositionType::Absolute,
                                    left: u(-6.0),
                                    top: u(CARD_SIZE + 12.0),
                                    width: u(CARD_SIZE + 12.0),
                                    height: u(10.0),
                                    ..default()
                                },
                                Pickable::IGNORE,
                            ));
                        });

                // Active Spell Card.
                dock.spawn((spell_node, ZIndex(2), Pickable::IGNORE))
                    .with_children(|sq| {
                            if let Some(def_m) = bsa.peek(paths::HUD_DEFAULT_MAGIC) {
                                sq.spawn((
                                    SpellCardImage,
                                    Node {
                                        width: u(CARD_ICON_SIZE),
                                        height: u(CARD_ICON_SIZE),
                                        ..default()
                                    },
                                    ImageNode {
                                        color: Color::WHITE,
                                        image_mode: NodeImageMode::Stretch,
                                        ..ImageNode::new(def_m)
                                    },
                                    Pickable::IGNORE,
                                ));
                            } else {
                                sq.spawn((
                                    SpellCardImage,
                                    Node {
                                        width: u(CARD_ICON_SIZE),
                                        height: u(CARD_ICON_SIZE),
                                        ..default()
                                    },
                                    ImageNode::default(),
                                    Pickable::IGNORE,
                                ));
                            }
                            // Use just the circular spell socket from the shared brass dock.
                            if let Some(frame) = bsa.peek(paths::HUD_FRAME) {
                                sq.spawn((
                                    Node {
                                        position_type: PositionType::Absolute,
                                        width: u(CARD_SIZE),
                                        height: u(CARD_SIZE),
                                        ..default()
                                    },
                                    ImageNode {
                                        rect: Some(Rect::new(381.0, 2.0, 466.0, 82.0)),
                                        ..ImageNode::new(frame)
                                    },
                                    Pickable::IGNORE,
                                ));
                            }
                            sq.spawn((
                                SpellCardBadge,
                                Node {
                                    position_type: PositionType::Absolute,
                                    right: u(2.0),
                                    top: u(2.0),
                                    padding: UiRect::axes(u(3.0), u(0.5)),
                                    border_radius: BorderRadius::all(u(2.0)),
                                    ..default()
                                },
                                BackgroundColor(GOLD_BRIGHT.with_alpha(0.92)),
                                Visibility::Hidden,
                                Pickable::IGNORE,
                            ));
                            sq.spawn((
                                SpellCardLabel,
                                Node {
                                    position_type: PositionType::Absolute,
                                    left: u(-6.0),
                                    top: u(CARD_SIZE + 12.0),
                                    width: u(CARD_SIZE + 12.0),
                                    height: u(10.0),
                                    ..default()
                                },
                                Pickable::IGNORE,
                            ));
                        });

                // Classic compass inside bottom-left dock's built-in right bay.
                if layout == OblivionUiLayout::Classic {
                    spawn_compass_widget(dock, bsa, layout);
                }
            });

            // Remastered compass positioned cleanly at top-center.
            if layout == OblivionUiLayout::Remastered {
                spawn_compass_widget(root, bsa, layout);
            }

            // ---- 2. Center Reticle (`HUD_RETICLE`) & Stealth Eye (`STEALTH_EYE`) -----
            root.spawn((
                Node {
                    position_type: PositionType::Absolute,
                    left: Val::Percent(50.0),
                    top: Val::Percent(50.0),
                    width: Val::Px(0.0),
                    height: Val::Px(0.0),
                    ..default()
                },
                Pickable::IGNORE,
            ))
            .with_children(|mid| {
                if let Some(reticle_tex) = bsa.peek(paths::HUD_RETICLE) {
                    // Soft dark drop silhouette keeps the aim mark legible over bright sky/water (`D125`).
                    mid.spawn((
                        Node {
                            position_type: PositionType::Absolute,
                            left: u(-RETICLE_SIZE * 0.5 + 1.5),
                            top: u(-RETICLE_SIZE * 0.5 + 1.5),
                            width: u(RETICLE_SIZE),
                            height: u(RETICLE_SIZE),
                            ..default()
                        },
                        ImageNode {
                            color: Color::srgba(0.0, 0.0, 0.0, 0.72),
                            image_mode: NodeImageMode::Stretch,
                            ..ImageNode::new(reticle_tex.clone())
                        },
                        Pickable::IGNORE,
                    ));
                    mid.spawn((
                        Node {
                            position_type: PositionType::Absolute,
                            left: u(-RETICLE_SIZE * 0.5),
                            top: u(-RETICLE_SIZE * 0.5),
                            width: u(RETICLE_SIZE),
                            height: u(RETICLE_SIZE),
                            ..default()
                        },
                        ImageNode {
                            color: Color::srgba(1.0, 0.97, 0.88, 0.96),
                            image_mode: NodeImageMode::Stretch,
                            ..ImageNode::new(reticle_tex)
                        },
                        ZIndex(1),
                        Pickable::IGNORE,
                    ));
                }

                mid.spawn((
                    StealthEyeRoot,
                    Node {
                        position_type: PositionType::Absolute,
                        left: u(-36.0),
                        top: u(-52.0),
                        width: u(72.0),
                        height: u(46.0),
                        flex_direction: FlexDirection::Column,
                        align_items: AlignItems::Center,
                        row_gap: u(1.0),
                        ..default()
                    },
                    Visibility::Hidden,
                    Pickable::IGNORE,
                ))
                .with_children(|eye_col| {
                    if let Some(eye_tex) = bsa.peek(paths::STEALTH_EYE) {
                        eye_col.spawn((
                            StealthEyeImage,
                            Node {
                                width: u(EYE_SIZE),
                                height: u(EYE_SIZE),
                                ..default()
                            },
                            ImageNode {
                                color: Color::srgba(0.76, 0.62, 0.34, 0.32),
                                image_mode: NodeImageMode::Stretch,
                                ..ImageNode::new(eye_tex)
                            },
                            Pickable::IGNORE,
                        ));
                    }
                });
            });

            // ---- 3. Breath Meter (underwater only, `breath_meter_menu.xml` inset) ----
            let (bf_left, bf_top, _, bf_full_w, bf_h) = breath_fill_layout(1.0);
            root.spawn((
                BreathMeterRoot,
                Node {
                    position_type: PositionType::Absolute,
                    left: Val::Percent(50.0),
                    margin: UiRect::left(u(-BREATH_WIDTH * 0.5)),
                    top: u(BREATH_TOP),
                    width: u(BREATH_WIDTH),
                    height: u(BREATH_HEIGHT),
                    overflow: Overflow::clip(),
                    ..default()
                },
                Visibility::Hidden,
                Pickable::IGNORE,
            ))
            .with_children(|bm| {
                if let Some(empty) = bsa.peek(paths::BREATH_EMPTY) {
                    bm.spawn((
                        Node {
                            position_type: PositionType::Absolute,
                            left: u(0.0),
                            top: u(0.0),
                            width: u(BREATH_WIDTH),
                            height: u(BREATH_HEIGHT),
                            ..default()
                        },
                        ImageNode {
                            color: Color::WHITE,
                            image_mode: NodeImageMode::Stretch,
                            rect: Some(Rect::new(0.0, 0.0, BREATH_SRC_W, BREATH_SRC_H)),
                            ..ImageNode::new(empty)
                        },
                        Pickable::IGNORE,
                    ));
                }
                bm.spawn((
                    BreathMeterFill,
                    Node {
                        position_type: PositionType::Absolute,
                        left: u(bf_left),
                        top: u(bf_top),
                        width: u(bf_full_w),
                        height: u(bf_h),
                        overflow: Overflow::clip(),
                        ..default()
                    },
                    Pickable::IGNORE,
                ))
                .with_children(|clip| {
                    if let Some(fill) = bsa.peek(paths::BREATH_FILL) {
                        clip.spawn((
                            Node {
                                position_type: PositionType::Absolute,
                                left: u(0.0),
                                top: u(0.0),
                                width: u(bf_full_w),
                                height: u(bf_h),
                                ..default()
                            },
                            ImageNode {
                                color: Color::WHITE,
                                image_mode: NodeImageMode::Stretch,
                                rect: Some(Rect::new(0.0, 0.0, BREATH_FILL_SRC_W, BREATH_FILL_SRC_H)),
                                ..ImageNode::new(fill)
                            },
                            Pickable::IGNORE,
                        ));
                    }
                });
            });

            // ---- 4. Targeted Enemy Health Bar (`HUD_ENEMY_HEALTH`) -------------------
            let enemy_top = match layout {
                OblivionUiLayout::Classic => ENEMY_TOP_CLASSIC,
                OblivionUiLayout::Remastered => ENEMY_TOP_REMASTERED,
            };
            root.spawn((
                EnemyBarRoot,
                Node {
                    position_type: PositionType::Absolute,
                    left: Val::Percent(50.0),
                    margin: UiRect::left(u(-ENEMY_BAR_WIDTH * 0.5)),
                    top: u(enemy_top),
                    width: u(ENEMY_BAR_WIDTH),
                    flex_direction: FlexDirection::Column,
                    align_items: AlignItems::Center,
                    row_gap: u(3.0),
                    ..default()
                },
                Visibility::Hidden,
                Pickable::IGNORE,
            ))
            .with_children(|eb| {
                eb.spawn((
                    Node {
                        position_type: PositionType::Relative,
                        width: u(ENEMY_BAR_WIDTH),
                        height: u(ENEMY_BAR_HEIGHT),
                        overflow: Overflow::clip(),
                        ..default()
                    },
                    BackgroundColor(Color::srgba(0.08, 0.06, 0.04, 0.65)),
                    Pickable::IGNORE,
                ))
                .with_children(|track| {
                    if let Some(hp_tex) = bsa.peek(paths::HUD_ENEMY_HEALTH) {
                        track.spawn((
                            EnemyBarFill,
                            Node {
                                position_type: PositionType::Absolute,
                                left: u(0.0),
                                top: u(0.0),
                                bottom: u(0.0),
                                width: Val::Percent(100.0),
                                ..default()
                            },
                            ImageNode {
                                color: ENEMY_HOSTILE,
                                image_mode: NodeImageMode::Stretch,
                                ..ImageNode::new(hp_tex)
                            },
                            Pickable::IGNORE,
                        ));
                    } else {
                        track.spawn((
                            EnemyBarFill,
                            Node {
                                position_type: PositionType::Absolute,
                                left: u(0.0),
                                top: u(0.0),
                                bottom: u(0.0),
                                width: Val::Percent(100.0),
                                ..default()
                            },
                            ImageNode::default(),
                            Pickable::IGNORE,
                        ));
                    }
                });
                eb.spawn((
                    EnemyBarLabel,
                    Node {
                        width: u(ENEMY_BAR_WIDTH + 60.0),
                        height: u(14.0),
                        ..default()
                    },
                    Pickable::IGNORE,
                ));
            });

            // ---- 5. Centered Crosshair Activator Icon & Prompt (`hud_reticle.xml`) ---
            root.spawn((
                ActivatorPromptRoot,
                Node {
                    position_type: PositionType::Absolute,
                    left: Val::Percent(50.0),
                    top: Val::Percent(50.0),
                    margin: UiRect {
                        left: u(-ACTIVATE_PROMPT_WIDTH * 0.5),
                        top: u(ACTIVATE_PROMPT_TOP_OFFSET),
                        ..default()
                    },
                    width: u(ACTIVATE_PROMPT_WIDTH),
                    flex_direction: FlexDirection::Column,
                    align_items: AlignItems::Center,
                    row_gap: u(3.0),
                    ..default()
                },
                Visibility::Hidden,
                Pickable::IGNORE,
            ))
            .with_children(|ap| {
                let is_sheet = bsa.peek(HUD_ACTIVATE_ICONS_SHEET).is_some();
                let icon_tex = bsa
                    .peek(HUD_ACTIVATE_ICONS_SHEET)
                    .or_else(|| bsa.peek(paths::HUD_ACTIVATE_HAND));
                if let Some(tex) = icon_tex {
                    ap.spawn((
                        ActivatorPromptIcon { is_sheet },
                        Node {
                            width: u(ACTIVATE_ICON_SIZE),
                            height: u(ACTIVATE_ICON_SIZE),
                            flex_shrink: 0.0,
                            ..default()
                        },
                        ImageNode {
                            color: GOLD_BRIGHT,
                            image_mode: NodeImageMode::Stretch,
                            rect: is_sheet.then(|| activate_icon_rect(0)),
                            ..ImageNode::new(tex)
                        },
                        Pickable::IGNORE,
                    ));
                }
                ap.spawn((
                    ActivatorPromptLabel,
                    Node {
                        width: u(ACTIVATE_PROMPT_WIDTH),
                        height: u(22.0),
                        ..default()
                    },
                    Pickable::IGNORE,
                ));
                ap.spawn((
                    ActivatorPromptAction,
                    Node {
                        width: u(ACTIVATE_PROMPT_WIDTH),
                        height: u(16.0),
                        ..default()
                    },
                    Pickable::IGNORE,
                ));
            });

            // ---- 6. Top-Left BSA Notification Banner (`MSG_BG` + `MSG_FRAME_*`) ------
            root.spawn((
                NotifyBanner,
                Node {
                    position_type: PositionType::Absolute,
                    left: u(NOTIFY_LEFT),
                    top: u(NOTIFY_TOP),
                    max_width: u(NOTIFY_MAX_WIDTH),
                    padding: UiRect {
                        left: u(22.0),
                        right: u(22.0),
                        top: u(NOTIFY_FRAME_H + 4.0),
                        bottom: u(NOTIFY_FRAME_H + 4.0),
                    },
                    overflow: Overflow::clip(),
                    ..default()
                },
                Visibility::Hidden,
                Pickable::IGNORE,
            ))
            .with_children(|banner| {
                // [observed: Oblivion - Textures - Compressed.bsa, menus/message]
                // The background and frame DDS files have transparent right and
                // bottom padding. Stretch only their occupied texels to the text box.
                if let Some(bg) = bsa.peek(paths::MSG_BG) {
                    banner.spawn((
                        NotifyTintLayer,
                        Node {
                            position_type: PositionType::Absolute,
                            left: Val::Px(0.0),
                            top: Val::Px(0.0),
                            width: Val::Percent(100.0),
                            height: Val::Percent(100.0),
                            ..default()
                        },
                        ImageNode {
                            color: Color::WHITE,
                            image_mode: NodeImageMode::Stretch,
                            rect: Some(Rect::new(0.0, 0.0, 716.0, 778.0)),
                            ..ImageNode::new(bg)
                        },
                        Pickable::IGNORE,
                    ));
                }
                if let Some(top_f) = bsa.peek(paths::MSG_FRAME_TOP) {
                    banner.spawn((
                        NotifyTintLayer,
                        Node {
                            position_type: PositionType::Absolute,
                            left: Val::Px(0.0),
                            right: Val::Px(0.0),
                            top: Val::Px(0.0),
                            height: u(NOTIFY_FRAME_H),
                            ..default()
                        },
                        ImageNode {
                            color: Color::WHITE,
                            image_mode: NodeImageMode::Stretch,
                            rect: Some(Rect::new(0.0, 0.0, 675.0, 114.0)),
                            ..ImageNode::new(top_f)
                        },
                        Pickable::IGNORE,
                    ));
                }
                if let Some(bot_f) = bsa.peek(paths::MSG_FRAME_BOTTOM) {
                    banner.spawn((
                        NotifyTintLayer,
                        Node {
                            position_type: PositionType::Absolute,
                            left: Val::Px(0.0),
                            right: Val::Px(0.0),
                            bottom: Val::Px(0.0),
                            height: u(NOTIFY_FRAME_H),
                            ..default()
                        },
                        ImageNode {
                            color: Color::WHITE,
                            image_mode: NodeImageMode::Stretch,
                            rect: Some(Rect::new(0.0, 0.0, 673.0, 109.0)),
                            ..ImageNode::new(bot_f)
                        },
                        Pickable::IGNORE,
                    ));
                }
                banner.spawn((
                    NotifyTextHolder,
                    Node {
                        min_width: u(160.0),
                        min_height: u(18.0),
                        ..default()
                    },
                    ZIndex(1),
                    Pickable::IGNORE,
                ));
            });
        });
}

#[derive(Component)]
struct NotifyTintLayer;

// ---- Per-frame update systems --------------------------------------------------------

fn preload_hud_bsa(
    bsa: &mut OblivionBsaAssets,
    logged: &mut HudBsaLogged,
    data: Option<&GameData>,
    images: &mut Assets<Image>,
    formats: Option<&CompressedImageFormatSupport>,
) {
    if logged.done || data.is_none() {
        return;
    }
    let mut loaded = 0usize;
    let mut missing = 0usize;
    for p in HUD_BSA_PATHS {
        if bsa.get(p, data, images, formats).is_some() {
            loaded += 1;
        } else {
            missing += 1;
        }
    }
    logged.done = true;
    logged.loaded = loaded;
    logged.missing = missing;
    info!("oblivion hud: loaded {loaded} real BSA textures ({missing} missing)");
}

#[allow(clippy::too_many_arguments)]
fn sync_root(
    mut commands: Commands,
    state: Res<OblivionHudState>,
    submenu: Option<Res<crate::oblivion_menu::live_submenus::OblivionSubmenuOverlay>>,
    dialogue: Option<Res<nvf_play::dialogue_menu::DialogueMenu>>,
    chargen: Option<Res<nvf_play::chargen::ChargenMenus>>,
    data: Option<Res<GameData>>,
    mut images: ResMut<Assets<Image>>,
    formats: Option<Res<CompressedImageFormatSupport>>,
    mut bsa: ResMut<OblivionBsaAssets>,
    mut logged: ResMut<HudBsaLogged>,
    mut last_layout: Local<Option<OblivionUiLayout>>,
    mut roots: Query<(Entity, &mut Visibility), With<OblivionHudRoot>>,
    mut rebuild: nvf_play::interface::HudRebuild,
) {
    if !nvf_assets::data::oblivion_game() {
        return;
    }
    let _hud = nvf_play::interface::hud_units();
    if rebuild.stale() || (*last_layout != Some(state.layout) && !roots.is_empty()) {
        for (e, _) in &roots {
            commands.entity(e).try_despawn();
        }
        *last_layout = None;
        return;
    }
    if roots.is_empty() {
        if state.shown {
            preload_hud_bsa(
                &mut bsa,
                &mut logged,
                data.as_deref(),
                &mut images,
                formats.as_deref(),
            );
            spawn_oblivion_hud(&mut commands, &bsa, state.layout);
            *last_layout = Some(state.layout);
        }
        return;
    }
    let hide_for_submenu = submenu.as_deref().is_some_and(|ov| ov.active.is_some());
    let hide_for_dialogue = dialogue.as_deref().is_some_and(|d| d.view.is_some());
    let hide_for_chargen = chargen.as_deref().is_some_and(|c| c.progress().is_some());
    let want = if state.shown && !hide_for_submenu && !hide_for_dialogue && !hide_for_chargen {
        Visibility::Inherited
    } else {
        Visibility::Hidden
    };
    for (_, mut v) in &mut roots {
        v.set_if_neq(want);
    }
}

#[derive(Default)]
struct LastCards {
    weapon_icon: Option<Option<String>>,
    weapon_label: Option<String>,
    spell_icon: Option<Option<String>>,
    spell_label: Option<String>,
    effect_count: Option<usize>,
    location_name: Option<String>,
}

#[derive(SystemParam)]
#[allow(clippy::type_complexity)]
struct CardQueries<'w, 's> {
    fills: Query<'w, 's, (&'static PoolFill, &'static mut Node), (Without<WeaponCardCndFill>, Without<WeaponCardChargeFill>)>,
    cnd_trough: Query<'w, 's, &'static mut Visibility, (With<WeaponCardCndTrough>, Without<WeaponCardChargeTrough>, Without<SpellCardBadge>)>,
    cnd_fill: Query<'w, 's, (&'static mut Node, &'static mut BackgroundColor), (With<WeaponCardCndFill>, Without<PoolFill>, Without<WeaponCardChargeFill>)>,
    charge_trough: Query<'w, 's, &'static mut Visibility, (With<WeaponCardChargeTrough>, Without<WeaponCardCndTrough>, Without<SpellCardBadge>)>,
    charge_fill: Query<'w, 's, &'static mut Node, (With<WeaponCardChargeFill>, Without<PoolFill>, Without<WeaponCardCndFill>)>,
    weapon_img: Query<'w, 's, &'static mut ImageNode, (With<WeaponCardImage>, Without<SpellCardImage>)>,
    spell_img: Query<'w, 's, &'static mut ImageNode, (With<SpellCardImage>, Without<WeaponCardImage>)>,
    weapon_label: Query<'w, 's, Entity, (With<WeaponCardLabel>, Without<SpellCardLabel>, Without<LocationTitleLabel>)>,
    spell_label: Query<'w, 's, Entity, (With<SpellCardLabel>, Without<WeaponCardLabel>, Without<LocationTitleLabel>)>,
    location_label: Query<'w, 's, Entity, (With<LocationTitleLabel>, Without<WeaponCardLabel>, Without<SpellCardLabel>)>,
    spell_badge: Query<'w, 's, (Entity, &'static mut Visibility), (With<SpellCardBadge>, Without<WeaponCardCndTrough>, Without<WeaponCardChargeTrough>)>,
}

#[allow(clippy::too_many_arguments)]
fn draw_bars_and_cards(
    mut commands: Commands,
    state: Res<OblivionHudState>,
    data: Option<Res<GameData>>,
    mut images: ResMut<Assets<Image>>,
    formats: Option<Res<CompressedImageFormatSupport>>,
    mut bsa: ResMut<OblivionBsaAssets>,
    mut fonts: Local<Kept<OblFonts>>,
    mut last: Local<LastCards>,
    respawned: Query<(), Added<OblivionHudRoot>>,
    mut q: CardQueries,
) {
    if !nvf_assets::data::oblivion_game() || !state.shown || q.fills.is_empty() {
        return;
    }
    if !respawned.is_empty() {
        *last = LastCards::default();
    }
    let _hud = nvf_play::interface::hud_units();

    for (fill, mut node) in &mut q.fills {
        let ratio = match fill.0 {
            PoolBar::Health => state.health,
            PoolBar::Magicka => state.magicka,
            PoolBar::Fatigue => state.fatigue,
        };
        let want = Val::Percent(clamp_ratio(ratio) * 100.0 * 163.0 / 189.0);
        if node.width != want {
            node.width = want;
        }
    }

    // Dynamic weapon icon DDS (fallback: `HUD_DEFAULT_WEAPON`).
    if last.weapon_icon.as_ref() != Some(&state.weapon_icon_path) {
        let handle = state
            .weapon_icon_path
            .as_deref()
            .and_then(|p| bsa.get(p, data.as_deref(), &mut images, formats.as_deref()))
            .or_else(|| bsa.get(paths::HUD_DEFAULT_WEAPON, data.as_deref(), &mut images, formats.as_deref()));
        if let Some(h) = handle {
            for mut img in &mut q.weapon_img {
                img.image = h.clone();
            }
        }
        last.weapon_icon = Some(state.weapon_icon_path.clone());
    }

    // Dynamic spell icon DDS (fallback: `HUD_DEFAULT_MAGIC`).
    if last.spell_icon.as_ref() != Some(&state.spell_icon_path) {
        let handle = state
            .spell_icon_path
            .as_deref()
            .and_then(|p| bsa.get(p, data.as_deref(), &mut images, formats.as_deref()))
            .or_else(|| bsa.get(paths::HUD_DEFAULT_MAGIC, data.as_deref(), &mut images, formats.as_deref()));
        if let Some(h) = handle {
            for mut img in &mut q.spell_img {
                img.image = h.clone();
            }
        }
        last.spell_icon = Some(state.spell_icon_path.clone());
    }

    // Weapon condition bar.
    let show_cnd = state.weapon_condition.is_some();
    for mut v in &mut q.cnd_trough {
        v.set_if_neq(if show_cnd { Visibility::Inherited } else { Visibility::Hidden });
    }
    if let Some(cnd) = state.weapon_condition {
        let want_w = Val::Percent(clamp_ratio(cnd) * 100.0);
        let want_col = condition_color(cnd);
        for (mut node, mut bg) in &mut q.cnd_fill {
            if node.width != want_w {
                node.width = want_w;
            }
            if bg.0 != want_col {
                bg.0 = want_col;
            }
        }
    }

    // Enchanted weapon charge bar.
    let show_charge = state.weapon_charge.is_some();
    for mut v in &mut q.charge_trough {
        v.set_if_neq(if show_charge { Visibility::Inherited } else { Visibility::Hidden });
    }
    if let Some(ch) = state.weapon_charge {
        let want_w = Val::Percent(clamp_ratio(ch) * 100.0);
        for mut node in &mut q.charge_fill {
            if node.width != want_w {
                node.width = want_w;
            }
        }
    }

    let bc = bc_supported(formats.as_deref());
    let loaded = fonts.get_or_make(|| OblFonts::load(data.as_deref(), &mut images, bc));

    // Classic Oblivion omits tiny under-icon captions (`ref_03.jpg` / `D125`).
    if last.weapon_label.as_deref() != Some(state.weapon_label.as_str()) {
        if let Ok(e) = q.weapon_label.single() {
            commands.entity(e).despawn_related::<Children>();
            last.weapon_label = Some(state.weapon_label.clone());
        }
    }

    if last.spell_label.as_deref() != Some(state.spell_label.as_str()) {
        if let Ok(e) = q.spell_label.single() {
            commands.entity(e).despawn_related::<Children>();
            last.spell_label = Some(state.spell_label.clone());
        }
    }

    if last.location_name.as_deref() != Some(state.location_name.as_str()) {
        if let Ok(e) = q.location_label.single() {
            commands.entity(e).despawn_related::<Children>().with_children(|p| {
                if !state.location_name.is_empty() {
                    spawn_obl_text(p, &loaded.title, &state.location_name, 0.0, 20.0, 25.0,
                        Color::srgba(0.99, 0.97, 0.90, 0.99), None);
                }
            });
            last.location_name = Some(state.location_name.clone());
        }
    }

    if last.effect_count != Some(state.active_effects) {
        for (e, mut v) in &mut q.spell_badge {
            if state.active_effects > 0 {
                v.set_if_neq(Visibility::Inherited);
                let text = state.active_effects.to_string();
                commands.entity(e).despawn_related::<Children>().with_children(|p| {
                    spawn_obl_text(p, &loaded.small, &text, 0.0, 8.0, 8.5, COMPASS_INK_DARK, None);
                });
            } else {
                v.set_if_neq(Visibility::Hidden);
                commands.entity(e).despawn_related::<Children>();
            }
        }
        last.effect_count = Some(state.active_effects);
    }
}

#[allow(clippy::type_complexity, clippy::too_many_arguments)]
fn draw_compass(
    mut commands: Commands,
    state: Res<OblivionHudState>,
    compass: Option<Res<CompassView>>,
    data: Option<Res<GameData>>,
    mut images: ResMut<Assets<Image>>,
    formats: Option<Res<CompressedImageFormatSupport>>,
    mut fonts: Local<Kept<OblFonts>>,
    mut cardinals_spawned: Local<bool>,
    mut last_cardinal_offset: Local<Option<f32>>,
    respawned: Query<(), Added<OblivionHudRoot>>,
    mut strip: Query<(Entity, &mut Node), (With<CompassFaceStrip>, Without<CompassMarkerSlot>, Without<CompassGoalSlot>)>,
    mut cardinal_labels: Query<(Entity, &CompassCardinalLabel, &mut Visibility)>,
    children_q: Query<&Children>,
    mut glyph_tint: Query<(Option<&mut ImageNode>, Option<&mut TextColor>)>,
    mut markers: Query<(&CompassMarkerSlot, &mut Node, &mut Visibility, &mut BackgroundColor, &mut UiTransform), (Without<CompassFaceStrip>, Without<CompassGoalSlot>, Without<CompassCardinalLabel>)>,
    mut goals: Query<(&CompassGoalSlot, &mut Node, &mut Visibility), (Without<CompassFaceStrip>, Without<CompassMarkerSlot>, Without<CompassCardinalLabel>)>,
) {
    if !nvf_assets::data::oblivion_game() || !state.shown {
        return;
    }
    if !respawned.is_empty() {
        *cardinals_spawned = false;
        *last_cardinal_offset = None;
    }
    let _hud = nvf_play::interface::hud_units();

    let offset = compass_face_offset(state.heading_deg, COMPASS_STRIP_360, COMPASS_VIEW_WIDTH);
    let left_u = u(offset);
    for (strip_entity, mut node) in &mut strip {
        if node.left != left_u {
            node.left = left_u;
        }
        // Populate crisp Oblivion serif cardinal letters (`N / NE / E / SE / S / SW / W / NW`)
        // aligned directly over each 45-degree major tick across both 360° cycles (`B38`).
        if !*cardinals_spawned {
            let bc = bc_supported(formats.as_deref());
            let loaded = fonts.get_or_make(|| OblFonts::load(data.as_deref(), &mut images, bc));
            commands.entity(strip_entity).with_children(|p| {
                const LETTER_H: f32 = 17.5;
                // Baseline sits cleanly just above the 14u tick rail inside the 58u aperture.
                const LETTER_BASE_Y: f32 = COMPASS_VIEW_HEIGHT - COMPASS_TICK_HEIGHT - 3.0;
                let scale = (LETTER_H / loaded.title.font.size.max(1.0)).clamp(0.35, 2.0);
                for cycle in 0..2 {
                    for &(label, deg) in &COMPASS_CARDINALS {
                        let center_x = cycle as f32 * COMPASS_STRIP_360
                            + (deg / 360.0) * COMPASS_STRIP_360;
                        let measured_w = (loaded.title.font.width(label) * scale).max(if label.len() > 1 { 18.0 } else { 11.0 });
                        let half_w = measured_w * 0.5 + 1.5;
                        let initial_alpha = compass_cardinal_edge_alpha(center_x + offset, half_w, COMPASS_VIEW_WIDTH);
                        p.spawn((
                            CompassCardinalLabel { center_x, half_w },
                            Node {
                                position_type: PositionType::Absolute,
                                left: u(center_x - 20.0),
                                top: Val::Px(0.0),
                                width: u(40.0),
                                height: u(COMPASS_VIEW_HEIGHT),
                                ..default()
                            },
                            if initial_alpha > 0.01 { Visibility::Inherited } else { Visibility::Hidden },
                            Pickable::IGNORE,
                        ))
                        .with_children(|lbl| {
                            spawn_obl_text_styled(
                                lbl,
                                &loaded.title,
                                label,
                                0.0,
                                LETTER_BASE_Y,
                                LETTER_H,
                                COMPASS_INK_DARK.with_alpha(initial_alpha.max(0.01)),
                                Some(40.0),
                                Some(COMPASS_GLOW_WARM.with_alpha(initial_alpha.max(0.01))),
                            );
                        });
                    }
                }
            });
            *cardinals_spawned = true;
            *last_cardinal_offset = None;
        }
    }

    // Cull/fade cardinal & intercardinal labels cleanly before they touch the brass frame edges (`B38`),
    // skipping descendant traversal when the compass strip offset has not moved.
    if last_cardinal_offset.is_none_or(|prev| (prev - offset).abs() >= 0.01) {
        *last_cardinal_offset = Some(offset);
        for (lbl_entity, lbl, mut vis) in &mut cardinal_labels {
            let alpha = compass_cardinal_edge_alpha(lbl.center_x + offset, lbl.half_w, COMPASS_VIEW_WIDTH);
            if alpha <= 0.01 {
                vis.set_if_neq(Visibility::Hidden);
            } else {
                vis.set_if_neq(Visibility::Inherited);
                for desc in children_q.iter_descendants(lbl_entity) {
                    if let Ok((image, text)) = glyph_tint.get_mut(desc) {
                        if let Some(mut img) = image {
                            if (img.color.alpha() - alpha).abs() > 0.02 {
                                img.color = img.color.with_alpha(alpha);
                            }
                        }
                        if let Some(mut tc) = text {
                            if (tc.0.alpha() - alpha).abs() > 0.02 {
                                tc.0 = tc.0.with_alpha(alpha);
                            }
                        }
                    }
                }
            }
        }
    }

    let mut quest_fracs: Vec<f32> = Vec::new();
    let mut other_marks: Vec<(Mark, f32)> = Vec::new();
    if let Some(view) = compass.as_deref() {
        for &(mark, strip_off) in view.0.iter().rev() {
            // Authentic Oblivion compass displays Quest, Player, Map Locations, and Hostiles
            // (never stray neutral Door/Actor vertical ticks protruding under the strip, `B38`).
            if matches!(mark, Mark::Door | Mark::Actor | Mark::Companion) {
                continue;
            }
            if let Some(frac) = compass_marker_fraction(mark, strip_off, COMPASS_HALF_FOV_DEG) {
                if mark == Mark::Quest && quest_fracs.len() < 4 {
                    quest_fracs.push(frac);
                } else if other_marks.len() < MAX_COMPASS_MARKERS {
                    other_marks.push((mark, frac));
                }
            }
        }
    }

    for (slot, mut node, mut vis) in &mut goals {
        if let Some(&frac) = quest_fracs.get(slot.0) {
            let left = u(frac * COMPASS_VIEW_WIDTH - 6.0);
            if node.left != left {
                node.left = left;
            }
            vis.set_if_neq(Visibility::Inherited);
        } else {
            vis.set_if_neq(Visibility::Hidden);
        }
    }

    for (slot, mut node, mut vis, mut bg, mut tf) in &mut markers {
        if let Some(&(mark, frac)) = other_marks.get(slot.0) {
            let (color, size, diamond) = compass_marker_style(mark);
            let w = if diamond { size } else { (size * 0.55).max(3.0) };
            let h = if diamond { size } else { size + 2.0 };
            let left = u(frac * COMPASS_VIEW_WIDTH - w * 0.5);
            let (wu, hu) = (u(w), u(h));
            if node.left != left {
                node.left = left;
            }
            if node.width != wu || node.height != hu {
                node.width = wu;
                node.height = hu;
            }
            if bg.0 != color {
                bg.0 = color;
            }
            tf.rotation = if diamond {
                Rot2::radians(std::f32::consts::FRAC_PI_4)
            } else {
                Rot2::IDENTITY
            };
            vis.set_if_neq(Visibility::Inherited);
        } else {
            vis.set_if_neq(Visibility::Hidden);
        }
    }
}

fn draw_crosshair_and_eye(
    state: Res<OblivionHudState>,
    mut eye_root: Query<&mut Visibility, With<StealthEyeRoot>>,
    mut eye_img: Query<&mut ImageNode, With<StealthEyeImage>>,
) {
    if !nvf_assets::data::oblivion_game() || !state.shown {
        return;
    }
    for mut v in &mut eye_root {
        v.set_if_neq(if state.sneak.is_some() { Visibility::Inherited } else { Visibility::Hidden });
    }
    if let Some(sneak) = state.sneak {
        let tint = stealth_eye_look(sneak);
        for mut img in &mut eye_img {
            if img.color != tint {
                img.color = tint;
            }
        }
    }
}

fn draw_breath_meter(
    state: Res<OblivionHudState>,
    mut root: Query<&mut Visibility, With<BreathMeterRoot>>,
    mut fill: Query<&mut Node, With<BreathMeterFill>>,
) {
    if !nvf_assets::data::oblivion_game() || !state.shown {
        for mut v in &mut root {
            v.set_if_neq(Visibility::Hidden);
        }
        return;
    }
    let _hud = nvf_play::interface::hud_units();
    let Some(ratio) = state.breath else {
        for mut v in &mut root {
            v.set_if_neq(Visibility::Hidden);
        }
        return;
    };
    for mut v in &mut root {
        v.set_if_neq(Visibility::Inherited);
    }
    let (_, _, clip_w, _, _) = breath_fill_layout(ratio);
    let want_w = u(clip_w);
    for mut node in &mut fill {
        if node.width != want_w {
            node.width = want_w;
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_enemy_health(
    mut commands: Commands,
    state: Res<OblivionHudState>,
    data: Option<Res<GameData>>,
    mut images: ResMut<Assets<Image>>,
    formats: Option<Res<CompressedImageFormatSupport>>,
    mut fonts: Local<Kept<OblFonts>>,
    mut last_name: Local<Option<(String, bool)>>,
    respawned: Query<(), Added<OblivionHudRoot>>,
    mut root: Query<&mut Visibility, With<EnemyBarRoot>>,
    mut fill: Query<(&mut Node, &mut ImageNode), With<EnemyBarFill>>,
    label: Query<Entity, With<EnemyBarLabel>>,
) {
    if !nvf_assets::data::oblivion_game() || !state.shown {
        for mut v in &mut root {
            v.set_if_neq(Visibility::Hidden);
        }
        return;
    }
    if !respawned.is_empty() {
        *last_name = None;
    }
    let _hud = nvf_play::interface::hud_units();
    let Some(enemy) = state.enemy.as_ref() else {
        for mut v in &mut root {
            v.set_if_neq(Visibility::Hidden);
        }
        *last_name = None;
        return;
    };

    for mut v in &mut root {
        v.set_if_neq(Visibility::Inherited);
    }
    let want_w = Val::Percent(clamp_ratio(enemy.health) * 100.0);
    let col = enemy_bar_color(enemy.hostile);
    for (mut node, mut img) in &mut fill {
        if node.width != want_w {
            node.width = want_w;
        }
        if img.color != col {
            img.color = col;
        }
    }
    let key = (enemy.name.clone(), enemy.hostile);
    if *last_name != Some(key.clone()) {
        if let Ok(e) = label.single() {
            let bc = bc_supported(formats.as_deref());
            let loaded = fonts.get_or_make(|| OblFonts::load(data.as_deref(), &mut images, bc));
            commands.entity(e).despawn_related::<Children>().with_children(|p| {
                spawn_obl_text(
                    p,
                    &loaded.small,
                    &enemy.name,
                    0.0,
                    11.0,
                    11.5,
                    if enemy.hostile { GOLD_BRIGHT } else { PARCHMENT_TEXT },
                    Some(ENEMY_BAR_WIDTH + 60.0),
                );
            });
            *last_name = Some(key);
        }
    }
}

/// Picks a concise Oblivion-style verb for a live world activator target.
fn activator_verb(action: &nvf_play::activate::Action) -> &str {
    use nvf_play::activate::Action;
    match action {
        Action::Take { .. } => "Take",
        Action::Open | Action::Unlock => "Open",
        Action::Close => "Close",
        Action::Travel { .. } => "Enter",
        Action::Locked { .. } | Action::UsePassword => "Locked",
        Action::Talk => "Talk",
        Action::Steal => "Pickpocket",
        Action::Search => "Search",
        Action::Activate => "Activate",
        Action::Drink => "Drink",
        Action::Disarm => "Disarm",
        Action::Custom(s) => s.as_str(),
        Action::Inaccessible => "Inaccessible",
        _ => "",
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_activator_prompt(
    mut commands: Commands,
    state: Res<OblivionHudState>,
    data: Option<Res<GameData>>,
    mut images: ResMut<Assets<Image>>,
    formats: Option<Res<CompressedImageFormatSupport>>,
    mut fonts: Local<Kept<OblFonts>>,
    bindings: Option<Res<nvf_play::bindings::Bindings>>,
    mut last_prompt: Local<Option<(ActivatorSnapshot, String)>>,
    respawned: Query<(), Added<OblivionHudRoot>>,
    mut root: Query<&mut Visibility, With<ActivatorPromptRoot>>,
    mut icon: Query<(&ActivatorPromptIcon, &mut ImageNode)>,
    label: Query<Entity, (With<ActivatorPromptLabel>, Without<ActivatorPromptAction>)>,
    action_label: Query<Entity, (With<ActivatorPromptAction>, Without<ActivatorPromptLabel>)>,
) {
    if !nvf_assets::data::oblivion_game() || !state.shown {
        for mut v in &mut root {
            v.set_if_neq(Visibility::Hidden);
        }
        return;
    }
    if !respawned.is_empty() {
        *last_prompt = None;
    }
    let Some(snap) = state.activator.as_ref() else {
        for mut v in &mut root {
            v.set_if_neq(Visibility::Hidden);
        }
        *last_prompt = None;
        return;
    };
    let _hud = nvf_play::interface::hud_units();
    for mut v in &mut root {
        v.set_if_neq(Visibility::Inherited);
    }
    let tint = if snap.crime { CRIME_RED } else { GOLD_BRIGHT };
    let name_col = if snap.crime { CRIME_RED } else { PARCHMENT_TEXT };
    for (meta, mut img) in &mut icon {
        if img.color != tint {
            img.color = tint;
        }
        if meta.is_sheet {
            let want_rect = Some(activate_icon_rect(snap.icon_index));
            if img.rect != want_rect {
                img.rect = want_rect;
            }
        }
    }
    let key = activate_key(bindings.as_deref());
    if last_prompt.as_ref().is_none_or(|(last, old_key)| last != snap || old_key != &key) {
        let bc = bc_supported(formats.as_deref());
        let loaded = fonts.get_or_make(|| OblFonts::load(data.as_deref(), &mut images, bc));
        if let Ok(e) = label.single() {
            commands.entity(e).despawn_related::<Children>().with_children(|p| {
                spawn_obl_text(
                    p,
                    &loaded.title,
                    &snap.name,
                    0.0,
                    17.0,
                    17.0,
                    name_col,
                    Some(ACTIVATE_PROMPT_WIDTH),
                );
            });
        }
        if let Ok(e) = action_label.single() {
            let verb_text = if snap.action.trim().is_empty() {
                format!("[{key}]")
            } else {
                format!("[{key}] {}", snap.action)
            };
            commands.entity(e).despawn_related::<Children>().with_children(|p| {
                spawn_obl_text(
                    p,
                    &loaded.small,
                    &verb_text,
                    0.0,
                    12.5,
                    12.5,
                    tint,
                    Some(ACTIVATE_PROMPT_WIDTH),
                );
            });
        }
        *last_prompt = Some((snap.clone(), key));
    }
}

// [design] Hard-wrap names wider than the banner at character boundaries.
fn notice_lines(text: &str, width: impl Fn(&str) -> f32, limit: f32) -> Vec<String> {
    let mut rows = Vec::new();
    for paragraph in text.split('\n') {
        let mut line = String::new();
        for word in paragraph.split_whitespace() {
            if !line.is_empty() {
                if width(&format!("{line} {word}")) > limit {
                    rows.push(std::mem::take(&mut line));
                } else {
                    line.push(' ');
                }
            }
            if width(word) <= limit {
                line.push_str(word);
                continue;
            }
            for ch in word.chars() {
                if !line.is_empty() && width(&format!("{line}{ch}")) > limit {
                    rows.push(std::mem::take(&mut line));
                }
                line.push(ch);
            }
        }
        rows.push(line);
    }
    rows
}

#[test]
fn notice_wraps_words_newlines_and_long_names() {
    assert_eq!(notice_lines("Quest updated\néééééé", |s| s.chars().count() as f32, 5.0),
        ["Quest", "updat", "ed", "ééééé", "é"]);
}


#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn draw_notifications(
    mut commands: Commands,
    state: Res<OblivionHudState>,
    data: Option<Res<GameData>>,
    mut images: ResMut<Assets<Image>>,
    formats: Option<Res<CompressedImageFormatSupport>>,
    mut fonts: Local<Kept<OblFonts>>,
    mut last_notice: Local<Option<(Option<String>, String)>>,
    respawned: Query<(), Added<OblivionHudRoot>>,
    mut banner: Query<&mut Visibility, With<NotifyBanner>>,
    mut tint_layers: Query<&mut ImageNode, With<NotifyTintLayer>>,
    mut holder: Query<(Entity, &mut Node), With<NotifyTextHolder>>,
    children: Query<&Children>,
    mut glyph_tint: Query<(Option<&mut ImageNode>, Option<&mut TextColor>), Without<NotifyTintLayer>>,
) {
    if !nvf_assets::data::oblivion_game() || !state.shown {
        for mut v in &mut banner {
            v.set_if_neq(Visibility::Hidden);
        }
        return;
    }
    if !respawned.is_empty() {
        *last_notice = None;
    }
    let _hud = nvf_play::interface::hud_units();

    let Some(notice) = state.notice.as_ref() else {
        for mut v in &mut banner {
            v.set_if_neq(Visibility::Hidden);
        }
        *last_notice = None;
        return;
    };

    let alpha = notice.alpha.clamp(0.0, 1.0);
    for mut v in &mut banner {
        v.set_if_neq(Visibility::Inherited);
    }
    let bg_tint = Color::WHITE.with_alpha(alpha * 0.94);
    for mut img in &mut tint_layers {
        if (img.color.alpha() - bg_tint.alpha()).abs() > 0.01 {
            img.color = bg_tint;
        }
    }

    let key = (notice.heading.clone(), notice.body.clone());
    let Ok((e, mut n)) = holder.single_mut() else {
        return;
    };
    if *last_notice != Some(key.clone()) {
        let bc = bc_supported(formats.as_deref());
        let loaded = fonts.get_or_make(|| OblFonts::load(data.as_deref(), &mut images, bc));
        let head_size = 13.5f32;
        let body_size = 15.5f32;
        let head_scale = (head_size / loaded.small.font.size.max(1.0)).clamp(0.35, 2.0);
        let body_scale = (body_size / loaded.title.font.size.max(1.0)).clamp(0.35, 2.0);
        let head_w = notice
            .heading
            .as_deref()
            .map_or(0.0, |h| loaded.small.font.width(h) * head_scale);
        let body_w = notice
            .body
            .lines()
            .map(|l| loaded.title.font.width(l) * body_scale)
            .fold(0.0f32, f32::max);
        let box_w = (head_w.max(body_w) + 12.0).clamp(180.0, NOTIFY_MAX_WIDTH - 44.0);
        let limit = box_w - 8.0;
        let headings = notice
            .heading
            .as_deref()
            .map(|h| notice_lines(h, |s| loaded.small.font.width(s) * head_scale, limit))
            .unwrap_or_default();
        let lines = notice_lines(&notice.body, |s| loaded.title.font.width(s) * body_scale, limit);
        // Clean blank-line separation between `"Quest Updated: <Title>"` heading and body (`B37`).
        let heading_gap = if !headings.is_empty() && !lines.is_empty() { 8.0 } else { 0.0 };
        n.width = u(box_w);
        n.height = u(8.0 + 17.0 * headings.len() as f32 + heading_gap + 19.5 * lines.len() as f32);
        n.overflow = Overflow::clip();
        commands.entity(e).despawn_related::<Children>().with_children(|p| {
            let mut y = 4.0;
            for head in headings {
                spawn_obl_text_styled(
                    p,
                    &loaded.small,
                    &head,
                    4.0,
                    y + 13.0,
                    head_size,
                    PARCHMENT_INK_HEADING.with_alpha(alpha),
                    None,
                    None,
                );
                y += 17.0;
            }
            y += heading_gap;
            for line in lines {
                spawn_obl_text_styled(
                    p,
                    &loaded.title,
                    &line,
                    4.0,
                    y + 14.5,
                    body_size,
                    PARCHMENT_INK_BODY.with_alpha(alpha),
                    None,
                    None,
                );
                y += 19.5;
            }
        });
        *last_notice = Some(key);
        return;
    }

    for desc in children.iter_descendants(e) {
        if let Ok((image, text)) = glyph_tint.get_mut(desc) {
            if let Some(mut img) = image {
                if (img.color.alpha() - alpha).abs() > 0.01 {
                    img.color = img.color.with_alpha(alpha);
                }
            }
            if let Some(mut tc) = text {
                if (tc.0.alpha() - alpha).abs() > 0.01 {
                    tc.0 = tc.0.with_alpha(alpha);
                }
            }
        }
    }
}

// ---- Focused unit tests --------------------------------------------------------------

fn first_render_substep(step: Option<Res<bevy::pbr::FirstRenderSubstep>>) -> bool {
    step.is_none_or(|s| s.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bar_ratios_clamp_safely() {
        assert_eq!(clamp_ratio(0.65), 0.65);
        assert_eq!(clamp_ratio(-0.4), 0.0);
        assert_eq!(clamp_ratio(1.8), 1.0);
        assert_eq!(clamp_ratio(f32::NAN), 0.0);
        assert_eq!(clamp_ratio(f32::INFINITY), 0.0);
        assert_eq!(pool_ratio(45.0, 90.0, 0.1), 0.5);
        assert_eq!(pool_ratio(120.0, 80.0, 0.1), 1.0);
        assert_eq!(pool_ratio(10.0, 0.0, 0.75), 0.75);
        assert_eq!(pool_ratio(f32::NAN, 100.0, 0.4), 0.4);
    }

    #[test]
    fn breath_ratio_hides_when_full_above_water() {
        assert_eq!(breath_ratio(false, 1.0), None);
        assert_eq!(breath_ratio(true, 1.0), Some(1.0));
        assert_eq!(breath_ratio(true, 0.42), Some(0.42));
        assert_eq!(breath_ratio(false, 0.65), Some(0.65));
        assert_eq!(breath_ratio(true, f32::NAN), Some(0.0));
    }

    #[test]
    fn condition_and_enemy_colors_track_state() {
        assert_eq!(condition_color(1.0), CND_GOOD);
        assert_eq!(condition_color(0.75), CND_GOOD);
        assert_eq!(condition_color(0.74), CND_WARN);
        assert_eq!(condition_color(0.40), CND_WARN);
        assert_eq!(condition_color(0.39), CND_LOW);
        assert_eq!(condition_color(0.0), CND_LOW);
        assert_eq!(enemy_bar_color(true), ENEMY_HOSTILE);
        assert_eq!(enemy_bar_color(false), ENEMY_NEUTRAL);
    }

    #[test]
    fn compass_face_offset_wraps_cleanly_in_strip_range() {
        for deg in [-45.0, 0.0, 90.0, 180.0, 270.0, 359.5, 450.0] {
            let off = compass_face_offset(deg, COMPASS_STRIP_360, COMPASS_VIEW_WIDTH);
            assert!(off <= 0.0 && off > -COMPASS_STRIP_360, "deg={deg} off={off}");
        }
        assert_eq!(compass_face_offset(f32::NAN, COMPASS_STRIP_360, COMPASS_VIEW_WIDTH), 0.0);
    }

    #[test]
    fn compass_projection_wraps_and_clips() {
        assert_eq!(compass_fraction(0.0, 0.0, 90.0), Some(0.5));
        assert_eq!(compass_fraction(0.0, 45.0, 90.0), Some(0.75));
        assert_eq!(compass_fraction(0.0, 90.0, 90.0), Some(1.0));
        assert_eq!(compass_fraction(0.0, 270.0, 90.0), Some(0.0));
        assert_eq!(compass_fraction(0.0, 180.0, 90.0), None);
        assert!((compass_fraction(350.0, 10.0, 90.0).unwrap_or(0.0) - (0.5 + 20.0 / 180.0)).abs() < 1e-5);
        assert!((compass_fraction(10.0, 350.0, 90.0).unwrap_or(0.0) - (0.5 - 20.0 / 180.0)).abs() < 1e-5);
        assert_eq!(compass_fraction(0.0, 0.0, 0.0), None);
    }

    #[test]
    fn compass_markers_pin_quest_and_player_only() {
        assert!((compass_marker_fraction(Mark::Found, 0.0, 90.0).unwrap_or(0.0) - 0.5).abs() < 1e-5);
        assert_eq!(compass_marker_fraction(Mark::Found, 400.0, 90.0), None);
        assert_eq!(compass_marker_fraction(Mark::Actor, -400.0, 90.0), None);
        assert_eq!(compass_marker_fraction(Mark::Quest, 400.0, 90.0), Some(0.96));
        assert_eq!(compass_marker_fraction(Mark::Quest, -400.0, 90.0), Some(0.04));
        assert_eq!(compass_marker_fraction(Mark::Player, 500.0, 90.0), Some(0.96));
    }

    #[test]
    fn stealth_eye_distinguishes_hidden_and_detected_states() {
        let h_tint = stealth_eye_look(Sneak::Hidden);
        let d_tint = stealth_eye_look(Sneak::Detected);
        let c_tint = stealth_eye_look(Sneak::Caution);
        let x_tint = stealth_eye_look(Sneak::Danger);
        assert!(h_tint.alpha() < d_tint.alpha());
        assert!(x_tint.alpha() >= c_tint.alpha());
    }

    #[test]
    fn compact_label_truncates_cleanly() {
        assert_eq!(compact_label("Iron Sword", 10), "Iron Sword");
        assert_eq!(compact_label("Daedric Longsword", 9), "Daedric .");
        assert_eq!(compact_label("   ", 9), "");
        assert_eq!(compact_label("Sword", 0), "");
    }

    #[test]
    fn breath_fill_layout_insets_inside_gold_frame_trough() {
        let (left, top, clip_full, full_w, h) = breath_fill_layout(1.0);
        let (_, _, clip_half, _, _) = breath_fill_layout(0.5);
        let (_, _, clip_zero, _, _) = breath_fill_layout(0.0);
        assert!(left > 0.0 && left + full_w < BREATH_WIDTH);
        assert!(top > 0.0 && top + h < BREATH_HEIGHT);
        assert!((clip_full - full_w).abs() < 1e-4);
        assert!((clip_half - full_w * 0.5).abs() < 1e-4);
        assert_eq!(clip_zero, 0.0);
    }

    #[test]
    fn activator_icons_match_oblivion_sprite_sheet() {
        use nvf_play::activate::{Action, OblivionActivateKind};
        assert_eq!(activator_icon_index(&Action::Take { count: 1 }, Some(*b"BOOK"), None), 5);
        assert_eq!(activator_icon_index(&Action::Take { count: 1 }, Some(*b"WEAP"), None), 0);
        assert_eq!(activator_icon_index(&Action::Travel { to: Some("Market".into()) }, Some(*b"DOOR"), None), 7);
        assert_eq!(activator_icon_index(&Action::Talk, Some(*b"NPC_"), None), 6);
        assert_eq!(activator_icon_index(&Action::Steal, Some(*b"NPC_"), None), 0);
        assert_eq!(activator_icon_index(&Action::Search, Some(*b"CONT"), None), 1);
        assert_eq!(activator_icon_index(&Action::Activate, Some(*b"FURN"), Some(OblivionActivateKind::Bed)), 4);
        assert_eq!(activator_icon_index(&Action::Activate, Some(*b"CREA"), Some(OblivionActivateKind::Horse)), 8);
        assert_eq!(activator_icon_index(&Action::Inaccessible, Some(*b"DOOR"), None), 11);
        assert_eq!(activate_icon_rect(5), Rect::new(320.0, 0.0, 384.0, 64.0));
        assert_eq!(activate_icon_rect(99), Rect::new(704.0, 0.0, 768.0, 64.0));
    }

    #[test]
    fn overencumbered_notice_triggers_rate_limits_and_clears() {
        let mut st = OverencumberedNotice::default();
        assert!(step_overencumbered_notice(&mut st, false, false, 0.1, "Over!").is_none());

        // Transition false -> true emits immediately with winning GMST text.
        let first = step_overencumbered_notice(&mut st, true, false, 0.1, "Too heavy to run!").unwrap();
        assert_eq!(first.body, "Too heavy to run!");
        assert!(first.alpha > 0.9);

        // Moving inside cooldown window does not reset display timer.
        let _ = step_overencumbered_notice(&mut st, true, true, 3.1, "Too heavy to run!");
        assert!(step_overencumbered_notice(&mut st, true, true, 0.5, "Too heavy to run!").is_none());

        // Moving after cooldown elapses re-triggers with updated GMST text.
        let again = step_overencumbered_notice(&mut st, true, true, 3.0, "Custom override text").unwrap();
        assert_eq!(again.body, "Custom override text");

        // Clearing below limit hides immediately and resets transition tracking.
        assert!(step_overencumbered_notice(&mut st, false, true, 0.1, "Custom override text").is_none());
        let reenter = step_overencumbered_notice(&mut st, true, false, 0.1, "Back over!").unwrap();
        assert_eq!(reenter.body, "Back over!");
    }

    #[test]
    fn overencumbered_notice_text_prefers_live_sim_world_and_session_override() {
        fn cstr(s: &str) -> Vec<u8> {
            let mut b = s.as_bytes().to_vec();
            b.push(0);
            b
        }
        fn sub(sig: &[u8; 4], data: &[u8]) -> Vec<u8> {
            let mut out = Vec::with_capacity(6 + data.len());
            out.extend_from_slice(sig);
            out.extend_from_slice(&(data.len() as u16).to_le_bytes());
            out.extend_from_slice(data);
            out
        }
        fn rec20(sig: &[u8; 4], id: u32, body: &[u8]) -> Vec<u8> {
            let mut out = Vec::with_capacity(20 + body.len());
            out.extend_from_slice(sig);
            out.extend_from_slice(&(body.len() as u32).to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(&id.to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(body);
            out
        }
        fn grup(label: &[u8; 4], body: &[u8]) -> Vec<u8> {
            let mut out = Vec::with_capacity(20 + body.len());
            out.extend_from_slice(b"GRUP");
            out.extend_from_slice(&((20 + body.len()) as u32).to_le_bytes());
            out.extend_from_slice(label);
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(body);
            out
        }
        fn tes4_gmst_plugin(name: &str, masters: &[&str], value: &str) -> fnv_esm::Plugin {
            let mut hedr = Vec::new();
            hedr.extend_from_slice(&0.8f32.to_le_bytes());
            hedr.extend_from_slice(&1u32.to_le_bytes());
            hedr.extend_from_slice(&0x1000u32.to_le_bytes());
            let mut hdr = sub(b"HEDR", &hedr);
            for m in masters {
                hdr.extend_from_slice(&sub(b"MAST", &cstr(m)));
                hdr.extend_from_slice(&sub(b"DATA", &0u64.to_le_bytes()));
            }
            let mut gmst_body = sub(b"EDID", &cstr("sOverEncumbered"));
            gmst_body.extend_from_slice(&sub(b"DATA", &cstr(value)));
            let mut bytes = rec20(b"TES4", 0, &hdr);
            bytes.extend_from_slice(&grup(b"GMST", &rec20(b"GMST", 0x0000_0810, &gmst_body)));
            fnv_esm::Plugin::parse(&bytes, name.into()).unwrap()
        }

        let stale_plugins = Box::leak(
            vec![tes4_gmst_plugin("Stale.esm", &[], "Stale script world")].into_boxed_slice(),
        );
        let script = ScriptState::over_plugins(stale_plugins);

        // Absent from live sim -> falls back to script world, and when both absent -> neutral.
        assert_eq!(overencumbered_notice_text(None, None), "You are over-encumbered.");
        assert_eq!(overencumbered_notice_text(None, Some(&script)), "Stale script world");

        // Winning plugin GMST in live sim.world takes precedence over base plugin and script stand-in.
        let plugins = Box::leak(
            vec![
                tes4_gmst_plugin("Base.esm", &[], "Base master text"),
                tes4_gmst_plugin("Override.esp", &["Base.esm"], "Loaded plugin override"),
            ]
            .into_boxed_slice(),
        );
        let lo = Box::leak(Box::new(fnv_esm::LoadOrder::new(plugins).unwrap()));
        let schema = Box::leak(Box::new(
            fnv_esm::Schema::load_dir(
                std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/oblivion"),
            )
            .unwrap(),
        ));
        let index = Box::leak(Box::new(fnv_world::WorldIndex::build(lo, schema)));
        let mut sim = SimState::new_with_mod_roots(lo, schema, index, &[]);
        assert_eq!(
            overencumbered_notice_text(Some(&sim), Some(&script)),
            "Loaded plugin override"
        );

        // Runtime session setting_changes override on sim.world wins over loaded GMST.
        sim.world
            .change_setting(
                "sOverEncumbered",
                fnv_sim::settings::Setting::Str("Session runtime override".into()),
            )
            .unwrap();
        assert_eq!(
            overencumbered_notice_text(Some(&sim), Some(&script)),
            "Session runtime override"
        );
    }
}

pub(crate) fn activate_key(bindings: Option<&nvf_play::bindings::Bindings>) -> String {
    use nvf_play::bindings::{mode_key, shown_name, Control};
    bindings.map_or_else(|| mode_key(Control::Activate), |b| shown_name(b, Control::Activate))
}

pub(crate) fn mounted_prompt(
    game: Option<&fnv_game::Game<'_>>, sim: Option<&SimState>, seen: Option<u32>,
) -> Option<ActivatorSnapshot> {
    let g = game?;
    let mount = nvf_play::activate::mounted_oblivion_horse_id(g)?;
    let sim = sim?;
    if seen != Some(mount) || !sim.present(mount) || g.is_dead(fnv_sim::FormId(mount)) {
        return None;
    }
    let name = sim.ref_shown_name(Some(g), mount).unwrap_or_default();
    Some(ActivatorSnapshot {
        action: "Dismount".into(),
        name: compact_label(&name, 38),
        icon_index: 8,
        crime: false,
    })
}
