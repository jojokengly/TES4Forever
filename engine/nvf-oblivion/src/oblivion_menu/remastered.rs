//! Optional Oblivion Remastered UI layout (`OblivionUiLayout::Remastered`).
//!
//! Styled directly after the sleek modern-classic Oblivion Remastered presentation:
//! - Full-width dark translucent top navigation bar (`[LB] Character | Inventory | Magic | Map | Quests | Help | System [RB]`)
//!   with bright ivory active highlight and warm gold underline rule.
//! - Left dark-framed parchment panel (~46% width, ~74% height; expanded to ~62% width on Map)
//!   topped with the real BSA ornamental bronze clasp (`MAIN_TOP_CLIP`) so the live 3D player
//!   character stands brightly and completely unobstructed on the right half of the screen.
//! - Category icon sub-tab strip with real BSA DDS tab icons and `[LT]` / `[RT]` prompts.
//! - Clean scrollable item/attribute/skill/spell/quest rows with real BSA DDS icons, aligned
//!   numeric columns, luminous warm selection bar, and slim real BSA scrollbar.
//! - Footer with 3 horizontal real BSA vitality ribbons (**Magicka blue · Health red · Fatigue green**)
//!   and Armor Rating / Carry Weight / Gold metrics.
//! - Full-width dark translucent bottom action prompt bar with real BSA gamepad prompt icons.
//! - Expanded World / Local Map using real `MAP_CYRODIIL` / `MAP_SHIVERING_ISLES` / `MAP_LOCAL_PAGE`
//!   DDS cartography, real map marker DDS icons, and authentic Tamrielic date.
//!
//! Every DDS texture path comes strictly from `super::assets` (Gate-2 verified manifest paths).
//! Zero `unsafe`, zero `.unwrap()`/`.expect()` in production code, zero embedded/copied binary assets.

use super::assets::{
    self, attribute_icon_path, birthsign_small_icon_path, class_small_icon_path,
    format_tamrielic_date, magic_effect_icon_path, map_marker_icon_path_for_tnam,
    normalize_icon_path, paths, quest_fallback_icon_path, skill_icon_path, spawn_bsa_bg_layer,
    spawn_bsa_image, spawn_bsa_ribbon_meter, OblivionBsaAssets, OblivionUiLayout,
};
use super::inventory::{InvActionButton, InvCategory, InvCategoryButton, InvRowButton};
use super::journal_map::{
    self, JournalMapSnapshot, MapMode, MapModeButton, QuestFilter, QuestFilterButton,
    QuestRowButton,
};
use super::magic::{self, MagicFilter, MagicFilterButton, MagicSnapshot, SpellRowButton};
use super::stats::{self, StatsSnapshot};
use super::style::{
    body_text, spawn_bsa_carved_frame_edges, spawn_bsa_cropped_layer, spawn_title, OblivionUiKit,
    CRIMSON, FATIGUE_GREEN, MAGICKA_BLUE, MAIN_TOP_CLIP_UV,
};
use super::{JournalTabButton, OblivionMenuCache, OblivionMenuState, OblivionTab};
use nvf_play::menu::model::Command;
use nvf_play::menu::MenuInput;
use bevy::image::CompressedImageFormatSupport;
use bevy::prelude::*;
use fnv_game::oblivion_rpg::{
    OblivionAttribute, OblivionCharacterState, OblivionSkill, MAJOR_SKILL_UPS_PER_LEVEL,
};
use fnv_game::oblivion_scripts::GOLD_001;
use fnv_sim::forms::ItemKind;
use fnv_sim::FormId;
use nvf_assets::GameData;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

// =============================================================================
// Remastered Palette (matches sleek dark-bar + warm parchment aesthetic)
// =============================================================================

/// Translucent obsidian top/bottom bar backdrop.
const REM_BAR_BG: Color = Color::srgba(0.035, 0.028, 0.024, 0.88);
/// Delicate tarnished-gold hairline separating nav/action bars from the live 3D view.
const REM_BAR_GOLD_LINE: Color = Color::srgba(0.64, 0.50, 0.27, 0.44);
/// Bright ivory text for the active top navigation tab.
const REM_NAV_ACTIVE: Color = Color::srgb(0.965, 0.935, 0.875);
/// Muted warm parchment-silver text for inactive navigation tabs.
const REM_NAV_INACTIVE: Color = Color::srgb(0.690, 0.645, 0.575);
/// Warm gold underline under active top navigation tab.
const REM_GOLD_RULE: Color = Color::srgb(0.815, 0.655, 0.345);
/// Dark bronze-iron outer panel frame.
const REM_FRAME_DARK: Color = Color::srgb(0.088, 0.072, 0.058);
/// Fine inner brass hairline lining the parchment sheet.
const REM_FRAME_BRASS: Color = Color::srgb(0.380, 0.295, 0.180);
/// Warm cream-stone parchment fallback beneath the real BSA parchment DDS.
const REM_PARCHMENT_BASE: Color = Color::srgb(0.895, 0.855, 0.785);
/// Subtle tint applied to the real BSA parchment DDS so dark ink remains crisp.
const REM_PARCHMENT_TINT: Color = Color::srgb(0.96, 0.93, 0.88);
/// Recessed warm parchment backing behind inactive category sub-tabs.
const REM_SUBTAB_BG: Color = Color::srgba(0.76, 0.70, 0.60, 0.42);
/// Bright open sheet backing for the active category sub-tab.
const REM_SUBTAB_ACTIVE_BG: Color = Color::srgba(0.965, 0.935, 0.88, 0.55);
/// Subtle sepia separator rule inside the parchment sheet.
const REM_RULE_LIGHT: Color = Color::srgba(0.28, 0.21, 0.14, 0.32);
/// Stronger warm bronze rule for active sub-tabs and sort pills.
const REM_RULE_STRONG: Color = Color::srgba(0.24, 0.17, 0.10, 0.65);
/// Luminous warm highlight band across the selected row.
const REM_ROW_SELECTED_BG: Color = Color::srgba(0.985, 0.965, 0.920, 0.78);
/// Faint alternating tint on even/odd list rows.
const REM_ROW_ALT_BG: Color = Color::srgba(0.36, 0.28, 0.18, 0.055);
/// Deep charcoal-sepia primary ink.
const REM_INK_DARK: Color = Color::srgb(0.135, 0.100, 0.068);
/// Secondary dark-brown body ink.
const REM_INK_BODY: Color = Color::srgb(0.220, 0.165, 0.115);
/// Muted warm-brown ink for metadata, subtitles, and empty states.
const REM_INK_MUTED: Color = Color::srgb(0.410, 0.335, 0.245);
/// Subtle tinted wax-crimson accent for active/equipped items.
const REM_EQUIPPED_BAR: Color = Color::srgb(0.56, 0.16, 0.12);
/// Faint parchment card surface for compact detail callouts.
const REM_CARD_SOFT: Color = Color::srgba(0.96, 0.93, 0.87, 0.52);

/// Default fallback HP matching `stats.rs` and `inventory.rs` (`80/80`).
const DEFAULT_FALLBACK_HP: f32 = 80.0;

// =============================================================================
// Lightweight Remastered-only UI State (avoids touching `mod.rs` structs)
// =============================================================================

/// Inventory sort columns aligned directly above numeric columns.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum InvSortCol {
    #[default]
    Name = 0,
    Condition = 1,
    Power = 2,
    Weight = 3,
    Value = 4,
}

impl InvSortCol {
    fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Condition,
            2 => Self::Power,
            3 => Self::Weight,
            4 => Self::Value,
            _ => Self::Name,
        }
    }
}

/// Character/Stats category sub-tabs (`Char | Attr | Skills | Factions | Misc`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum CharSubTab {
    #[default]
    Character = 0,
    Attributes = 1,
    Skills = 2,
    Factions = 3,
    Misc = 4,
}

impl CharSubTab {
    const ALL: [Self; 5] = [
        Self::Character,
        Self::Attributes,
        Self::Skills,
        Self::Factions,
        Self::Misc,
    ];

    fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Attributes,
            2 => Self::Skills,
            3 => Self::Factions,
            4 => Self::Misc,
            _ => Self::Character,
        }
    }

    const fn title(self) -> &'static str {
        match self {
            Self::Character => "Character",
            Self::Attributes => "Attributes",
            Self::Skills => "Skills",
            Self::Factions => "Factions",
            Self::Misc => "Misc Stats",
        }
    }

    const fn icon_path(self) -> &'static str {
        match self {
            Self::Character => paths::STAT_TAB_CHAR,
            Self::Attributes => paths::STAT_TAB_ATTR,
            Self::Skills => paths::STAT_TAB_SKILL,
            Self::Factions => paths::STAT_TAB_FACT,
            Self::Misc => paths::STAT_TAB_MISC,
        }
    }
}

/// Whether `OblivionTab::JournalMap` focuses on Map or Quests inside Remastered mode.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum JournalFocus {
    #[default]
    Map = 0,
    Quests = 1,
}

/// Optional top-bar overlay (`Help` or `System`), automatically cleared on tab switches.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum TopOverlay {
    #[default]
    None = 0,
    Help = 1,
    System = 2,
}

static INV_SORT_COL: AtomicU8 = AtomicU8::new(0);
static INV_SORT_ASC: AtomicBool = AtomicBool::new(true);
static CHAR_SUBTAB: AtomicU8 = AtomicU8::new(0);
static JOURNAL_FOCUS: AtomicU8 = AtomicU8::new(0);
static TOP_OVERLAY: AtomicU8 = AtomicU8::new(0);
static OVERLAY_TAB_STAMP: AtomicU8 = AtomicU8::new(u8::MAX);
static DETAILS_EXPANDED: AtomicBool = AtomicBool::new(false);

fn current_char_subtab() -> CharSubTab {
    let raw = CHAR_SUBTAB.load(Ordering::Relaxed);
    CharSubTab::from_u8(raw)
}

fn current_journal_focus() -> JournalFocus {
    if JOURNAL_FOCUS.load(Ordering::Relaxed) == 1 {
        JournalFocus::Quests
    } else {
        JournalFocus::Map
    }
}

fn current_overlay(tab: OblivionTab) -> TopOverlay {
    let ov = TOP_OVERLAY.load(Ordering::Relaxed);
    if ov == 0 {
        return TopOverlay::None;
    }
    if OVERLAY_TAB_STAMP.load(Ordering::Relaxed) != tab.index() as u8 {
        TOP_OVERLAY.store(0, Ordering::Relaxed);
        return TopOverlay::None;
    }
    match ov {
        1 => TopOverlay::Help,
        2 => TopOverlay::System,
        _ => TopOverlay::None,
    }
}

// =============================================================================
// Formatting & Classification Helpers (unit-testable pure functions)
// =============================================================================

/// Format an integer with thousands commas (e.g. `5456` -> `"5,456"`).
pub(crate) fn format_commas(value: i32) -> String {
    let neg = value < 0;
    let digits = value.unsigned_abs().to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3 + usize::from(neg));
    if neg {
        out.push('-');
    }
    let len = digits.len();
    for (idx, ch) in digits.chars().enumerate() {
        if idx > 0 && (len - idx).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// Format gold count with exact singular/plural septims grammar.
pub(crate) fn format_septims(amount: i32) -> String {
    if amount == 1 {
        "1 septim".to_string()
    } else {
        format!("{} septims", format_commas(amount))
    }
}

/// Choose verified world map DDS path (`MAP_SHIVERING_ISLES` vs `MAP_CYRODIIL`).
pub(crate) fn world_map_dds_path(location_name: &str) -> &'static str {
    let lower = location_name.to_ascii_lowercase();
    if lower.contains("shivering")
        || lower.contains("mania")
        || lower.contains("dementia")
        || lower.contains("new sheoth")
        || lower.contains("bliss")
        || lower.contains("crucible")
        || lower.contains("the fringe")
    {
        paths::MAP_SHIVERING_ISLES
    } else {
        paths::MAP_CYRODIIL
    }
}

/// Verified fallback icon DDS for an inventory item when `ICON` subrecord is absent.
pub(crate) fn fallback_item_icon_path(kind: Option<ItemKind>) -> &'static str {
    match kind {
        Some(ItemKind::Weapon | ItemKind::Ammo) => paths::DEFAULT_WEAPON_ICON,
        Some(ItemKind::Armor) => paths::DEFAULT_ARMOR_ICON,
        Some(ItemKind::Aid) => paths::DEFAULT_POTION_ICON,
        Some(ItemKind::Light) => paths::DEFAULT_TORCH_ICON,
        _ => paths::DEFAULT_CLUTTER_ICON,
    }
}

fn inv_category_title(cat: InvCategory) -> &'static str {
    match cat {
        InvCategory::All => "Gear",
        InvCategory::Weapons => "Weapons",
        InvCategory::ArmorClothing => "Apparel",
        InvCategory::AlchemyPotions => "Alchemy",
        InvCategory::MiscKeys => "Misc",
    }
}

fn inv_category_icon(cat: InvCategory) -> &'static str {
    match cat {
        InvCategory::All => paths::INV_TAB_ALL,
        InvCategory::Weapons => paths::INV_TAB_WEAPONS,
        InvCategory::ArmorClothing => paths::INV_TAB_APPAREL,
        InvCategory::AlchemyPotions => paths::INV_TAB_ALCHEMY,
        InvCategory::MiscKeys => paths::INV_TAB_MISC,
    }
}

fn magic_filter_icon(filter: MagicFilter) -> &'static str {
    match filter {
        MagicFilter::All => paths::MAGIC_TAB_ALL,
        MagicFilter::Target => paths::MAGIC_TAB_TARGET,
        MagicFilter::Touch => paths::MAGIC_TAB_TOUCH,
        MagicFilter::SelfOnly => paths::MAGIC_TAB_SELF,
        MagicFilter::ActiveEffects => paths::MAGIC_TAB_AFFECT,
    }
}

fn quest_filter_icon(filter: QuestFilter) -> &'static str {
    match filter {
        QuestFilter::Active => paths::MAP_TAB_ACTIVE_Q,
        QuestFilter::Current => paths::MAP_TAB_CURRENT_Q,
        QuestFilter::Completed => paths::MAP_TAB_ALL_Q,
    }
}

// =============================================================================
// Immutable Snapshot Readers (matches `draw_remastered_journal` borrow contract)
// =============================================================================

#[derive(Clone, Debug)]
struct RemInvRow {
    id: FormId,
    name: String,
    count: i32,
    kind: Option<ItemKind>,
    equipped: bool,
    weight: f32,
    value: i32,
    damage: Option<i32>,
    armor_rating: Option<f32>,
    condition: Option<f32>,
    icon_raw: Option<String>,
    charges: Option<String>,
    effects: Option<String>,
}

impl RemInvRow {
    fn power_num(&self) -> f32 {
        if let Some(d) = self.damage {
            d as f32
        } else {
            self.armor_rating.unwrap_or(0.0)
        }
    }

    fn condition_pct(&self) -> Option<i32> {
        self.condition.map(|c| (c.clamp(0.0, 1.0) * 100.0).round() as i32)
    }

    fn icon_vfs_path(&self) -> String {
        if let Some(ref raw) = self.icon_raw {
            normalize_icon_path(raw)
        } else {
            fallback_item_icon_path(self.kind).to_string()
        }
    }
}

#[derive(Clone, Debug)]
struct RemFooterMetrics {
    armor_rating: f32,
    total_weight: f64,
    max_weight: f64,
    gold: i32,
    health: f32,
    max_health: f32,
    magicka: f32,
    max_magicka: f32,
    fatigue: f32,
    max_fatigue: f32,
    date_label: Option<String>,
}

impl Default for RemFooterMetrics {
    fn default() -> Self {
        let ch = OblivionCharacterState::default();
        Self {
            armor_rating: 0.0,
            total_weight: 0.0,
            max_weight: f64::from(ch.attribute(OblivionAttribute::Strength)) * 5.0,
            gold: 0,
            health: DEFAULT_FALLBACK_HP,
            max_health: DEFAULT_FALLBACK_HP,
            magicka: ch.magicka,
            max_magicka: ch.max_magicka().max(1.0),
            fatigue: ch.fatigue,
            max_fatigue: ch.max_fatigue().max(1.0),
            date_label: None,
        }
    }
}

struct RemInvSnapshot {
    rows: Vec<RemInvRow>,
    #[allow(dead_code)]
    footer: RemFooterMetrics,
}

fn read_footer_metrics(
    sim: Option<&nvf_play::sim::SimState>,
    combat: Option<&nvf_play::combat::Combat>,
    script: Option<&nvf_play::script::ScriptState>,
) -> RemFooterMetrics {
    let mut m = RemFooterMetrics::default();

    if let Some(ch) = script
        .and_then(|s| s.rt.as_ref())
        .and_then(|rt| rt.game.player.oblivion.as_ref())
    {
        m.health = ch.health;
        m.max_health = ch.max_health.max(1.0);
        m.magicka = ch.magicka;
        m.max_magicka = ch.max_magicka().max(1.0);
        m.fatigue = ch.fatigue;
        m.max_fatigue = ch.max_fatigue().max(1.0);
        m.max_weight = (f64::from(ch.attribute(OblivionAttribute::Strength)) * 5.0).max(50.0);
    }

    if let Some(sim_state) = sim {
        if let Ok(cal) = sim_state.world.calendar() {
            m.date_label = Some(format_tamrielic_date(
                cal.year as i32,
                cal.month.max(0.0) as u32 + 1,
                cal.day.max(1.0) as u32,
                cal.hour,
            ));
        }

        let player = FormId::PLAYER_REF;
        if let Some(inv) = sim_state.world.peek(player).and_then(|r| r.inventory.as_ref()) {
            m.gold = inv.count(GOLD_001).max(0);
            let equipped = inv.equipped();
            let mut weight_sum = 0.0f64;
            let mut ar_sum = 0.0f32;
            for (id, count) in inv.iter() {
                if count <= 0 || id == GOLD_001 {
                    continue;
                }
                if let Some(item) = sim_state.forms.item(id) {
                    if item.non_playable && item.kind == ItemKind::Armor {
                        continue;
                    }
                    weight_sum += f64::from(item.weight.unwrap_or(0.0)) * f64::from(count);
                }
                if equipped.contains(&id) {
                    if let Some(ar) = combat.and_then(|c| c.forms.armor.get(&id)).map(|a| a.dt) {
                        ar_sum += ar;
                    }
                }
            }
            m.total_weight = weight_sum;
            m.armor_rating = ar_sum;
        }
    }

    m
}

fn read_inv_immutable(
    sim: Option<&nvf_play::sim::SimState>,
    combat: Option<&nvf_play::combat::Combat>,
    script: Option<&nvf_play::script::ScriptState>,
    cache: &OblivionMenuCache,
) -> RemInvSnapshot {
    let footer = read_footer_metrics(sim, combat, script);
    let mut rows = Vec::new();

    if let Some(sim_state) = sim {
        let player = FormId::PLAYER_REF;
        if let Some(inv) = sim_state.world.peek(player).and_then(|r| r.inventory.as_ref()) {
            let equipped = inv.equipped();
            for (id, count) in inv.iter() {
                if count <= 0 || id == GOLD_001 {
                    continue;
                }
                let item = sim_state.forms.item(id);
                let custom_pot = if item.is_none() {
                    cache.magic.potions.get(&id)
                } else {
                    None
                };
                if item.is_none() && custom_pot.is_none() {
                    continue;
                }
                if item.as_ref().is_some_and(|it| it.non_playable && it.kind == ItemKind::Armor) {
                    continue;
                }
                let name = if let Some(pot) = custom_pot {
                    pot.name.clone()
                } else {
                    sim_state
                        .name(id)
                        .map(std::borrow::Cow::into_owned)
                        .filter(|n| !n.trim().is_empty())
                        .unwrap_or_else(|| format!("Item {:08X}", id.0))
                };
                let damage = combat
                    .and_then(|c| c.forms.weapons.get(&id))
                    .map(|w| w.base_damage);
                let armor_rating = combat
                    .and_then(|c| c.forms.armor.get(&id))
                    .map(|a| a.dt);
                let effects = cache.magic.potions.get(&id).and_then(|pot| {
                    if pot.effects.is_empty() {
                        return None;
                    }
                    let summary: Vec<String> = pot
                        .effects
                        .iter()
                        .take(2)
                        .map(|e| {
                            let eff_name = cache
                                .magic
                                .effect_by_sig(e.effect_sig)
                                .map(|m| m.name.clone())
                                .unwrap_or_else(|| e.sig_str());
                            if e.magnitude > 0 && e.duration > 0 {
                                format!("{eff_name} {} pt for {}s", e.magnitude, e.duration)
                            } else if e.magnitude > 0 {
                                format!("{eff_name} {} pt", e.magnitude)
                            } else {
                                eff_name
                            }
                        })
                        .collect();
                    Some(summary.join(", "))
                });
                let charges = cache
                    .magic
                    .enchantments
                    .get(&id)
                    .map(|e| format!("{} charge", e.charge_amount));
                let (kind, weight, value, icon_raw) = if let Some(it) = item {
                    (Some(it.kind), it.weight.unwrap_or(0.0), it.value.unwrap_or(0), it.icon.clone())
                } else if let Some(pot) = custom_pot {
                    (
                        Some(ItemKind::Aid),
                        pot.weight,
                        pot.value,
                        (!pot.icon_path.is_empty()).then(|| pot.icon_path.clone()),
                    )
                } else {
                    continue;
                };

                rows.push(RemInvRow {
                    id,
                    name,
                    count,
                    kind,
                    equipped: equipped.contains(&id),
                    weight,
                    value,
                    damage,
                    armor_rating,
                    condition: inv.condition_in_use(id),
                    icon_raw,
                    charges,
                    effects,
                });
            }
        }
    }

    RemInvSnapshot { rows, footer }
}

fn sort_inv_rows(rows: &mut [RemInvRow], col: InvSortCol, asc: bool) {
    rows.sort_by(|a, b| {
        let ord = match col {
            InvSortCol::Name => a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()),
            InvSortCol::Condition => a
                .condition_pct()
                .unwrap_or(-1)
                .cmp(&b.condition_pct().unwrap_or(-1)),
            InvSortCol::Power => a.power_num().total_cmp(&b.power_num()),
            InvSortCol::Weight => a.weight.total_cmp(&b.weight),
            InvSortCol::Value => a.value.cmp(&b.value),
        };
        let ordered = if asc { ord } else { ord.reverse() };
        ordered
            .then_with(|| a.name.cmp(&b.name))
            .then_with(|| a.id.0.cmp(&b.id.0))
    });
}

// =============================================================================
// Public Entry Point (exact required signature called by `mod.rs`)
// =============================================================================

#[allow(clippy::too_many_arguments)]
pub fn draw_remastered_journal(
    root: &mut ChildSpawnerCommands,
    state: &mut OblivionMenuState,
    cache: &OblivionMenuCache,
    kit: &OblivionUiKit,
    bsa: &mut OblivionBsaAssets,
    data: Option<&GameData>,
    images: &mut Assets<Image>,
    formats: Option<&CompressedImageFormatSupport>,
    sim: Option<&nvf_play::sim::SimState>,
    combat: Option<&nvf_play::combat::Combat>,
    script: Option<&nvf_play::script::ScriptState>,
    play: Option<&nvf_play::PlayWorld>,
    location: Option<&nvf_play::Location>,
    player: Option<&nvf_play::player::Player>,
    data_state: Option<&nvf_play::pipboy::data::DataState>,
    local_cache: Option<&journal_map::OblivionLocalMapCache>,
) {
    let tab = state.tab;
    let overlay = current_overlay(tab);
    let journal_focus = current_journal_focus();
    let is_map_expanded = overlay == TopOverlay::None
        && tab == OblivionTab::JournalMap
        && journal_focus == JournalFocus::Map;
    let details_open = DETAILS_EXPANDED.load(Ordering::Relaxed);

    let footer = read_footer_metrics(sim, combat, script);

    // Gather tab snapshots only for the active view.
    let stats_snap = (overlay == TopOverlay::None && tab == OblivionTab::Stats)
        .then(|| stats::read_snapshot(sim, script, cache));
    let inv_snap = (overlay == TopOverlay::None && tab == OblivionTab::Inventory)
        .then(|| read_inv_immutable(sim, combat, script, cache));
    let magic_snap = (overlay == TopOverlay::None && tab == OblivionTab::Magic)
        .then(|| magic::read_snapshot(script, cache));
    let journal_snap = (overlay == TopOverlay::None && tab == OblivionTab::JournalMap).then(|| {
        journal_map::read_snapshot_with_local(
            script,
            sim,
            play,
            location,
            player,
            data_state,
            state.active_quest,
            local_cache,
        )
    });

    // The Remastered list sorts independently from the classic journal.
    state.selected_item_entry = inv_snap.as_ref().and_then(|snap| {
        let mut rows: Vec<_> = snap.rows.iter().filter(|r| state.inv_category.matches(r.kind)).cloned().collect();
        sort_inv_rows(&mut rows, InvSortCol::from_u8(INV_SORT_COL.load(Ordering::Relaxed)), INV_SORT_ASC.load(Ordering::Relaxed));
        rows.get(state.inv_selected.min(rows.len().saturating_sub(1))).map(|row| super::HotkeyEntry::Item {
            id: row.id, name: row.name.clone(), icon_path: Some(row.icon_vfs_path()),
        })
    });
    state.selected_item_id = state.selected_item_entry.as_ref().map(super::HotkeyEntry::id);
    state.selected_spell_entry = magic_snap.as_ref().and_then(|snap| {
        if state.magic_filter == MagicFilter::ActiveEffects { return None; }
        let rows = snap.filtered_spells(state.magic_filter);
        rows.get(state.magic_selected.min(rows.len().saturating_sub(1))).map(|sp| super::HotkeyEntry::Spell {
            id: sp.id, name: sp.name.clone(), icon_path: sp.icon_path.to_string(),
        })
    });

    // Full-screen transparent container leaving the right ~54% bright & unobstructed
    // for the live 3D player character.
    root.spawn(Node {
        position_type: PositionType::Absolute,
        left: Val::Px(0.0),
        top: Val::Px(0.0),
        width: Val::Percent(100.0),
        height: Val::Percent(100.0),
        flex_direction: FlexDirection::Column,
        justify_content: JustifyContent::SpaceBetween,
        ..default()
    })
    .with_children(|shell| {
        // Subtle dark translucent character vignette framing the right-side 3D hero
        // (matching `ref_02.jpg`: transparent behind the left parchment, softly
        // darkening the far-right, top, and bottom dungeon edges).
        spawn_character_vignette(shell);

        // 1. Sleek full-width dark top navigation bar.
        draw_top_nav_bar(shell, tab, journal_focus, overlay, bsa, data, images, formats);

        // 2. Middle row anchored left with generous margins (live 3D hero stands on right).
        shell
            .spawn(Node {
                width: Val::Percent(100.0),
                flex_grow: 1.0,
                min_height: Val::Px(0.0),
                align_items: AlignItems::Center,
                justify_content: JustifyContent::FlexStart,
                padding: UiRect {
                    left: Val::Percent(4.2),
                    right: Val::Percent(4.2),
                    top: Val::Px(22.0),
                    bottom: Val::Px(14.0),
                },
                ..default()
            })
            .with_children(|mid| {
                let panel_w = if is_map_expanded { 62.0 } else { 46.5 };
                let paper_tex = bsa
                    .get(paths::SHARED_PAPER_NO_TABS, data, images, formats)
                    .or_else(|| bsa.get(paths::MAIN_PAGE_1, data, images, formats));
                let clip_tex = bsa.get(paths::MAIN_TOP_CLIP, data, images, formats);
                spawn_remastered_panel(mid, bsa, paper_tex, clip_tex, panel_w, 92.0, |page, bsa| {
                    match overlay {
                        TopOverlay::Help => {
                            draw_help_overlay(page, kit, bsa, data, images, formats);
                        }
                        TopOverlay::System => {
                            draw_system_overlay(page, kit, bsa, data, images, formats);
                        }
                        TopOverlay::None => match tab {
                            OblivionTab::Stats => {
                                if let Some(ref snap) = stats_snap {
                                    draw_stats_panel(page, kit, snap, bsa, data, images, formats);
                                }
                            }
                            OblivionTab::Inventory => {
                                if let Some(ref snap) = inv_snap {
                                    draw_inventory_panel(
                                        page,
                                        kit,
                                        snap,
                                        state.inv_category,
                                        state.inv_selected,
                                        details_open,
                                        bsa,
                                        data,
                                        images,
                                        formats,
                                    );
                                }
                            }
                            OblivionTab::Magic => {
                                if let Some(ref snap) = magic_snap {
                                    draw_magic_panel(
                                        page,
                                        kit,
                                        snap,
                                        state.magic_filter,
                                        state.magic_selected,
                                        state.active_spell,
                                        details_open,
                                        bsa,
                                        data,
                                        images,
                                        formats,
                                    );
                                }
                            }
                            OblivionTab::JournalMap => {
                                if let Some(ref snap) = journal_snap {
                                    if journal_focus == JournalFocus::Map {
                                        draw_map_panel(
                                            page,
                                            kit,
                                            snap,
                                            state,
                                            footer.date_label.as_deref(),
                                            bsa,
                                            data,
                                            images,
                                            formats,
                                        );
                                    } else {
                                        draw_quests_panel(
                                            page,
                                            kit,
                                            snap,
                                            state.quest_filter,
                                            state.quest_selected,
                                            details_open,
                                            bsa,
                                            data,
                                            images,
                                            formats,
                                        );
                                    }
                                }
                            }
                        },
                    }

                    // Bottom vitality ribbons + metrics footer inside the parchment panel.
                    draw_panel_footer(page, &footer, bsa, data, images, formats);
                });
            });

        // 3. Sleek full-width dark bottom action prompt bar.
        draw_bottom_prompt_bar(
            shell,
            tab,
            journal_focus,
            overlay,
            details_open,
            bsa,
            data,
            images,
            formats,
        );
    });
}

// =============================================================================
// Top Navigation Bar & Bottom Prompt Bar
// =============================================================================

#[allow(clippy::too_many_arguments)]
fn draw_top_nav_bar(
    p: &mut ChildSpawnerCommands,
    tab: OblivionTab,
    journal_focus: JournalFocus,
    overlay: TopOverlay,
    bsa: &mut OblivionBsaAssets,
    data: Option<&GameData>,
    images: &mut Assets<Image>,
    formats: Option<&CompressedImageFormatSupport>,
) {
    let lb_tex = bsa.get(paths::PROMPT_LB, data, images, formats);
    let rb_tex = bsa.get(paths::PROMPT_RB, data, images, formats);

    p.spawn((
        Node {
            width: Val::Percent(100.0),
            height: Val::Px(50.0),
            flex_shrink: 0.0,
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::Center,
            justify_content: JustifyContent::Center,
            column_gap: Val::Px(42.0),
            padding: UiRect::axes(Val::Px(32.0), Val::Px(0.0)),
            border: UiRect::bottom(Val::Px(1.0)),
            ..default()
        },
        BorderColor::all(REM_BAR_GOLD_LINE),
        BackgroundColor(REM_BAR_BG),
    ))
    .with_children(|bar| {
        if let Some(h) = lb_tex {
            spawn_bsa_image(bar, h, Val::Px(24.0), Val::Px(24.0), Color::WHITE);
        }

        // Character | Inventory | Magic | Map | Quests | Help | System
        let items: [(&str, bool, RemNavTarget); 7] = [
            (
                "Character",
                overlay == TopOverlay::None && tab == OblivionTab::Stats,
                RemNavTarget::Stats,
            ),
            (
                "Inventory",
                overlay == TopOverlay::None && tab == OblivionTab::Inventory,
                RemNavTarget::Inventory,
            ),
            (
                "Magic",
                overlay == TopOverlay::None && tab == OblivionTab::Magic,
                RemNavTarget::Magic,
            ),
            (
                "Map",
                overlay == TopOverlay::None
                    && tab == OblivionTab::JournalMap
                    && journal_focus == JournalFocus::Map,
                RemNavTarget::Map,
            ),
            (
                "Quests",
                overlay == TopOverlay::None
                    && tab == OblivionTab::JournalMap
                    && journal_focus == JournalFocus::Quests,
                RemNavTarget::Quests,
            ),
            ("Help", overlay == TopOverlay::Help, RemNavTarget::Help),
            ("System", overlay == TopOverlay::System, RemNavTarget::System),
        ];

        for (label, is_active, target) in items {
            let mut btn = bar.spawn((
                Node {
                    height: Val::Percent(100.0),
                    padding: UiRect::axes(Val::Px(8.0), Val::Px(0.0)),
                    flex_direction: FlexDirection::Column,
                    align_items: AlignItems::Center,
                    justify_content: JustifyContent::Center,
                    border: UiRect::bottom(Val::Px(if is_active { 2.0 } else { 0.0 })),
                    ..default()
                },
                BorderColor::all(if is_active { REM_GOLD_RULE } else { Color::NONE }),
                RemNavButton(target),
                Pickable::default(),
            ));
            if let Some(jtab) = target.journal_tab() {
                btn.insert(JournalTabButton(jtab));
            }
            btn.with_children(|n| {
                n.spawn(body_text(
                    label,
                    16.5,
                    if is_active {
                        REM_NAV_ACTIVE
                    } else {
                        REM_NAV_INACTIVE
                    },
                ));
            })
            .observe(on_rem_nav_click);
        }

        if let Some(h) = rb_tex {
            spawn_bsa_image(bar, h, Val::Px(24.0), Val::Px(24.0), Color::WHITE);
        }
    });
}

#[allow(clippy::too_many_arguments)]
fn draw_bottom_prompt_bar(
    p: &mut ChildSpawnerCommands,
    tab: OblivionTab,
    journal_focus: JournalFocus,
    overlay: TopOverlay,
    details_open: bool,
    bsa: &mut OblivionBsaAssets,
    data: Option<&GameData>,
    images: &mut Assets<Image>,
    formats: Option<&CompressedImageFormatSupport>,
) {
    let ls_tex = bsa.get(paths::PROMPT_LS, data, images, formats);
    let rs_tex = bsa.get(paths::PROMPT_RS, data, images, formats);
    let x_tex = bsa.get(paths::PROMPT_X, data, images, formats);
    let y_tex = bsa.get(paths::PROMPT_Y, data, images, formats);
    let a_tex = bsa.get(paths::PROMPT_A, data, images, formats);
    let b_tex = bsa.get(paths::PROMPT_B, data, images, formats);

    p.spawn((
        Node {
            width: Val::Percent(100.0),
            height: Val::Px(46.0),
            flex_shrink: 0.0,
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::Center,
            justify_content: JustifyContent::Center,
            column_gap: Val::Px(28.0),
            padding: UiRect::axes(Val::Px(28.0), Val::Px(0.0)),
            border: UiRect::top(Val::Px(1.0)),
            ..default()
        },
        BorderColor::all(REM_BAR_GOLD_LINE),
        BackgroundColor(REM_BAR_BG),
    ))
    .with_children(|bar| {
        // Shortcuts / navigation hint.
        spawn_prompt_chip(bar, ls_tex, "Shortcuts");

        // Details toggle (clickable!).
        let det_label = if details_open {
            "Hide Details"
        } else {
            "Show Details"
        };
        bar.spawn((
            Node {
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                column_gap: Val::Px(7.0),
                padding: UiRect::axes(Val::Px(6.0), Val::Px(4.0)),
                ..default()
            },
            RemDetailsToggleButton,
            Pickable::default(),
        ))
        .with_children(|c| {
            if let Some(h) = rs_tex {
                spawn_bsa_image(c, h, Val::Px(20.0), Val::Px(20.0), Color::WHITE);
            }
            c.spawn(body_text(det_label, 14.0, REM_NAV_ACTIVE));
        })
        .observe(on_details_toggle_click);

        // Context actions.
        if overlay == TopOverlay::None {
            match tab {
                OblivionTab::Inventory => {
                    bar.spawn((
                        Node {
                            flex_direction: FlexDirection::Row,
                            align_items: AlignItems::Center,
                            column_gap: Val::Px(7.0),
                            padding: UiRect::axes(Val::Px(6.0), Val::Px(4.0)),
                            ..default()
                        },
                        InvActionButton::EquipUse,
                        Pickable::default(),
                    ))
                    .with_children(|c| {
                        if let Some(h) = a_tex {
                            spawn_bsa_image(c, h, Val::Px(20.0), Val::Px(20.0), Color::WHITE);
                        }
                        c.spawn(body_text("Equip / Use", 14.0, REM_NAV_ACTIVE));
                    })
                    .observe(super::on_inv_row_click);

                    bar.spawn((
                        Node {
                            flex_direction: FlexDirection::Row,
                            align_items: AlignItems::Center,
                            column_gap: Val::Px(7.0),
                            padding: UiRect::axes(Val::Px(6.0), Val::Px(4.0)),
                            ..default()
                        },
                        InvActionButton::Drop,
                        Pickable::default(),
                    ))
                    .with_children(|c| {
                        if let Some(h) = x_tex {
                            spawn_bsa_image(c, h, Val::Px(20.0), Val::Px(20.0), Color::WHITE);
                        }
                        c.spawn(body_text("Drop", 14.0, REM_NAV_ACTIVE));
                    })
                    .observe(super::on_inv_row_click);
                }
                OblivionTab::JournalMap if journal_focus == JournalFocus::Map => {
                    spawn_prompt_chip(bar, y_tex, "Local / World [Q/E]");
                }
                OblivionTab::Magic => {
                    spawn_prompt_chip(bar, a_tex, "Set Active Spell");
                }
                OblivionTab::JournalMap => {
                    spawn_prompt_chip(bar, a_tex, "Track Quest");
                }
                OblivionTab::Stats => {}
            }
        }

        // Back / Close button.
        bar.spawn((
            Node {
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                column_gap: Val::Px(7.0),
                padding: UiRect::axes(Val::Px(6.0), Val::Px(4.0)),
                ..default()
            },
            RemBackButton,
            Pickable::default(),
        ))
        .with_children(|c| {
            if let Some(h) = b_tex {
                spawn_bsa_image(c, h, Val::Px(20.0), Val::Px(20.0), Color::WHITE);
            }
            c.spawn(body_text("Back", 14.0, REM_NAV_ACTIVE));
        })
        .observe(on_back_click);
    });
}

fn spawn_prompt_chip(p: &mut ChildSpawnerCommands, icon: Option<Handle<Image>>, label: &str) {
    p.spawn(Node {
        flex_direction: FlexDirection::Row,
        align_items: AlignItems::Center,
        column_gap: Val::Px(7.0),
        padding: UiRect::axes(Val::Px(4.0), Val::Px(4.0)),
        ..default()
    })
    .with_children(|c| {
        if let Some(h) = icon {
            spawn_bsa_image(c, h, Val::Px(20.0), Val::Px(20.0), Color::WHITE);
        }
        c.spawn(body_text(label, 14.0, REM_NAV_INACTIVE));
    });
}

// =============================================================================
// Outer Dark-Framed Parchment Panel + Top Ornamental Bronze Crest
// =============================================================================

/// Non-blocking subtle translucent vignette behind the right-side 3D character
/// preview so the player pops cleanly against dungeon backgrounds (`ref_02.jpg`).
fn spawn_character_vignette(p: &mut ChildSpawnerCommands) {
    // Layered soft right-edge fade (leaves left ~55% clear, softens prison backdrop per `D125`).
    for (left_pct, width_pct, alpha) in [
        (52.0, 14.0, 0.14),
        (66.0, 12.0, 0.24),
        (78.0, 11.0, 0.36),
        (89.0, 11.0, 0.54),
    ] {
        p.spawn((
            Node {
                position_type: PositionType::Absolute,
                left: Val::Percent(left_pct),
                width: Val::Percent(width_pct),
                top: Val::Px(0.0),
                bottom: Val::Px(0.0),
                ..default()
            },
            BackgroundColor(Color::srgba(0.02, 0.015, 0.012, alpha)),
            Pickable::IGNORE,
        ));
    }
    // Soft top & bottom fade behind the right side.
    for (top, bottom, alpha) in [
        (Val::Px(0.0), Val::Auto, 0.24),
        (Val::Auto, Val::Px(0.0), 0.28),
    ] {
        p.spawn((
            Node {
                position_type: PositionType::Absolute,
                left: Val::Percent(50.0),
                right: Val::Px(0.0),
                top,
                bottom,
                height: Val::Percent(18.0),
                ..default()
            },
            BackgroundColor(Color::srgba(0.02, 0.015, 0.012, alpha)),
            Pickable::IGNORE,
        ));
    }
}

#[allow(clippy::too_many_arguments)]
fn spawn_remastered_panel<F>(
    p: &mut ChildSpawnerCommands,
    bsa: &mut OblivionBsaAssets,
    paper_tex: Option<Handle<Image>>,
    clip_tex: Option<Handle<Image>>,
    width_pct: f32,
    height_pct: f32,
    content: F,
) where
    F: FnOnce(&mut ChildSpawnerCommands, &mut OblivionBsaAssets),
{
    const OUTER_FRAME: f32 = 10.0;

    // Non-clipping wrapper so the antique bronze crest slightly overlaps the top frame rim.
    p.spawn(Node {
        width: Val::Percent(width_pct),
        height: Val::Percent(height_pct),
        max_width: Val::Px(1100.0),
        max_height: Val::Px(820.0),
        position_type: PositionType::Relative,
        ..default()
    })
    .with_children(|outer| {
        // Beveled dark antique bronze/wood outer frame using real BSA 9-slice edges
        // (replaces the harsh flat pure-black rectangle seen in `08`).
        outer
            .spawn((
                Node {
                    width: Val::Percent(100.0),
                    height: Val::Percent(100.0),
                    position_type: PositionType::Relative,
                    padding: UiRect::all(Val::Px(OUTER_FRAME)),
                    overflow: Overflow::clip(),
                    ..default()
                },
                BackgroundColor(REM_FRAME_DARK),
            ))
            .with_children(|frame| {
                spawn_bsa_carved_frame_edges(
                    frame,
                    bsa,
                    OUTER_FRAME,
                    Color::srgb(0.56, 0.48, 0.39),
                );

                // Fine inner brass rim + bright warm parchment sheet.
                frame
                    .spawn((
                        Node {
                            width: Val::Percent(100.0),
                            height: Val::Percent(100.0),
                            position_type: PositionType::Relative,
                            flex_direction: FlexDirection::Column,
                            justify_content: JustifyContent::SpaceBetween,
                            border: UiRect::all(Val::Px(1.5)),
                            overflow: Overflow::clip(),
                            ..default()
                        },
                        BorderColor::all(REM_FRAME_BRASS),
                        BackgroundColor(REM_PARCHMENT_BASE),
                    ))
                    .with_children(|page| {
                        if let Some(bg) = paper_tex {
                            spawn_bsa_bg_layer(page, bg, REM_PARCHMENT_TINT);
                        }
                        content(page, bsa);
                    });
            });

        // Antique bronze clasp bar mounted strictly centered across the top rim (`ref_02.jpg`).
        // Cropped to painted bbox `(0..588, 0..49)` inside `1024x64` so it is 100% symmetric.
        if let Some(clip) = clip_tex {
            spawn_bsa_cropped_layer(
                outer,
                clip,
                Node {
                    position_type: PositionType::Absolute,
                    left: Val::Percent(20.0),
                    width: Val::Percent(60.0),
                    top: Val::Px(-12.0),
                    height: Val::Px(24.0),
                    ..default()
                },
                MAIN_TOP_CLIP_UV.0,
                MAIN_TOP_CLIP_UV.1,
                Color::srgb(0.96, 0.90, 0.78),
            );
        }
    });
}

// =============================================================================
// Sub-tab Icon Strip & Footer (Magicka / Health / Fatigue + Metrics)
// =============================================================================

#[allow(clippy::too_many_arguments)]
fn spawn_subtab_strip<F>(
    p: &mut ChildSpawnerCommands,
    bsa: &mut OblivionBsaAssets,
    data: Option<&GameData>,
    images: &mut Assets<Image>,
    formats: Option<&CompressedImageFormatSupport>,
    inner: F,
) where
    F: FnOnce(&mut ChildSpawnerCommands),
{
    let lt = bsa.get(paths::PROMPT_LT, data, images, formats);
    let rt = bsa.get(paths::PROMPT_RT, data, images, formats);

    p.spawn((
        Node {
            width: Val::Percent(100.0),
            height: Val::Px(56.0),
            flex_shrink: 0.0,
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::Stretch,
            justify_content: JustifyContent::SpaceBetween,
            padding: UiRect {
                left: Val::Px(12.0),
                right: Val::Px(12.0),
                top: Val::Px(12.0),
                bottom: Val::Px(0.0),
            },
            ..default()
        },
        BackgroundColor(REM_SUBTAB_BG),
    ))
    .with_children(|strip| {
        strip
            .spawn(Node {
                align_items: AlignItems::Center,
                padding: UiRect::bottom(Val::Px(6.0)),
                flex_shrink: 0.0,
                ..default()
            })
            .with_children(|n| {
                if let Some(h) = lt {
                    spawn_bsa_image(n, h, Val::Px(22.0), Val::Px(22.0), Color::srgb(0.95, 0.92, 0.88));
                }
            });

        strip
            .spawn(Node {
                flex_grow: 1.0,
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Stretch,
                justify_content: JustifyContent::SpaceEvenly,
                column_gap: Val::Px(4.0),
                padding: UiRect::axes(Val::Px(8.0), Val::Px(0.0)),
                ..default()
            })
            .with_children(inner);

        strip
            .spawn(Node {
                align_items: AlignItems::Center,
                padding: UiRect::bottom(Val::Px(6.0)),
                flex_shrink: 0.0,
                ..default()
            })
            .with_children(|n| {
                if let Some(h) = rt {
                    spawn_bsa_image(n, h, Val::Px(22.0), Val::Px(22.0), Color::srgb(0.95, 0.92, 0.88));
                }
            });
    });
}

fn spawn_subtab_icon_body(p: &mut ChildSpawnerCommands, icon: Option<Handle<Image>>, active: bool) {
    let tint = if active {
        Color::srgb(0.16, 0.10, 0.05)
    } else {
        Color::srgba(0.32, 0.24, 0.16, 0.58)
    };
    if let Some(h) = icon {
        spawn_bsa_image(p, h, Val::Px(if active { 36.0 } else { 32.0 }), Val::Px(if active { 36.0 } else { 32.0 }), tint);
    }
}

fn spawn_rem_rule(p: &mut ChildSpawnerCommands) {
    p.spawn((
        Node {
            width: Val::Percent(100.0),
            height: Val::Px(1.0),
            flex_shrink: 0.0,
            ..default()
        },
        BackgroundColor(REM_RULE_LIGHT.with_alpha(0.55)),
    ));
}

#[allow(clippy::too_many_arguments)]
fn spawn_slim_scrollbar(
    p: &mut ChildSpawnerCommands,
    bsa: &mut OblivionBsaAssets,
    data: Option<&GameData>,
    images: &mut Assets<Image>,
    formats: Option<&CompressedImageFormatSupport>,
    total: usize,
    visible: usize,
    offset: usize,
) {
    let up = bsa.get(paths::SCROLL_UP, data, images, formats);
    let down = bsa.get(paths::SCROLL_DOWN, data, images, formats);
    let vert = bsa.get(paths::SCROLL_VERT, data, images, formats);
    let marker = bsa.get(paths::SCROLL_MARKER, data, images, formats);
    let ls = bsa.get(paths::PROMPT_LS, data, images, formats);

    let frac = if total > visible {
        (offset as f32 / (total - visible) as f32).clamp(0.0, 1.0)
    } else {
        0.0
    };

    p.spawn(Node {
        width: Val::Px(22.0),
        height: Val::Percent(100.0),
        flex_shrink: 0.0,
        flex_direction: FlexDirection::Column,
        align_items: AlignItems::Center,
        justify_content: JustifyContent::SpaceBetween,
        padding: UiRect::axes(Val::Px(2.0), Val::Px(4.0)),
        ..default()
    })
    .with_children(|sb| {
        if let Some(h) = ls {
            spawn_bsa_image(sb, h, Val::Px(16.0), Val::Px(16.0), Color::srgba(1.0, 1.0, 1.0, 0.85));
        } else if let Some(h) = up {
            spawn_bsa_image(sb, h, Val::Px(12.0), Val::Px(12.0), Color::srgba(0.32, 0.24, 0.16, 0.72));
        }

        sb.spawn(Node {
            width: Val::Px(10.0),
            flex_grow: 1.0,
            min_height: Val::Px(24.0),
            position_type: PositionType::Relative,
            margin: UiRect::axes(Val::Px(0.0), Val::Px(4.0)),
            align_items: AlignItems::Center,
            justify_content: JustifyContent::Center,
            ..default()
        })
        .with_children(|track| {
            if let Some(h) = vert {
                track.spawn((
                    Node {
                        position_type: PositionType::Absolute,
                        top: Val::Px(0.0),
                        bottom: Val::Px(0.0),
                        left: Val::Px(3.0),
                        width: Val::Px(4.0),
                        ..default()
                    },
                    ImageNode::new(h),
                    Pickable::IGNORE,
                ));
            } else {
                track.spawn((
                    Node {
                        position_type: PositionType::Absolute,
                        top: Val::Px(0.0),
                        bottom: Val::Px(0.0),
                        left: Val::Px(4.0),
                        width: Val::Px(2.0),
                        ..default()
                    },
                    BackgroundColor(REM_RULE_LIGHT),
                ));
            }
            let thumb_top = frac * 80.0;
            if let Some(h) = marker {
                track.spawn((
                    Node {
                        position_type: PositionType::Absolute,
                        left: Val::Px(0.0),
                        top: Val::Percent(thumb_top),
                        width: Val::Px(10.0),
                        height: Val::Px(22.0),
                        ..default()
                    },
                    ImageNode::new(h),
                    Pickable::IGNORE,
                ));
            }
        });

        if let Some(h) = down {
            spawn_bsa_image(sb, h, Val::Px(12.0), Val::Px(12.0), Color::srgba(0.32, 0.24, 0.16, 0.72));
        }
    });
}

fn draw_panel_footer(
    p: &mut ChildSpawnerCommands,
    footer: &RemFooterMetrics,
    bsa: &mut OblivionBsaAssets,
    data: Option<&GameData>,
    images: &mut Assets<Image>,
    formats: Option<&CompressedImageFormatSupport>,
) {
    // Ensure required footer ribbon & metric DDS icons are cached in `bsa`.
    let _ = bsa.get(paths::RIBBON_EMPTY_1, data, images, formats);
    let _ = bsa.get(paths::RIBBON_FULL_BLUE, data, images, formats);
    let _ = bsa.get(paths::RIBBON_FULL_RED, data, images, formats);
    let _ = bsa.get(paths::RIBBON_FULL_GREEN, data, images, formats);
    let armor_icon = bsa.get(paths::INV_SMALL_ARMOR, data, images, formats);
    let weight_icon = bsa.get(paths::INV_SMALL_WEIGHT, data, images, formats);
    let value_icon = bsa.get(paths::INV_SMALL_VALUE, data, images, formats);

    p.spawn(Node {
        width: Val::Percent(100.0),
        flex_shrink: 0.0,
        flex_direction: FlexDirection::Column,
        row_gap: Val::Px(10.0),
        padding: UiRect {
            left: Val::Px(20.0),
            right: Val::Px(20.0),
            top: Val::Px(8.0),
            bottom: Val::Px(12.0),
        },
        ..default()
    })
    .with_children(|foot| {
        spawn_rem_rule(foot);

        // Exact reference order: Magicka (blue) · Health (red) · Fatigue (green)
        // Separated rounded shaded bars with clean breathing room above larger totals (`D125`).
        foot.spawn(Node {
            width: Val::Percent(100.0),
            flex_direction: FlexDirection::Row,
            column_gap: Val::Px(22.0),
            padding: UiRect::bottom(Val::Px(4.0)),
            ..default()
        })
        .with_children(|bars| {
            for (full_path, cur, max) in [
                (paths::RIBBON_FULL_BLUE, footer.magicka, footer.max_magicka),
                (paths::RIBBON_FULL_RED, footer.health, footer.max_health),
                (paths::RIBBON_FULL_GREEN, footer.fatigue, footer.max_fatigue),
            ] {
                let frac = cur / max.max(1.0);
                bars.spawn(Node {
                    width: Val::Percent(33.33),
                    flex_direction: FlexDirection::Column,
                    align_items: AlignItems::Center,
                    border_radius: BorderRadius::all(Val::Px(6.0)),
                    overflow: Overflow::clip(),
                    ..default()
                })
                .with_children(|slot| {
                    spawn_bsa_ribbon_meter(slot, bsa, paths::RIBBON_EMPTY_1, full_path, frac, 15.0);
                });
            }
        });

        // Footer metrics row: Shield/AR · Weight/Max · Gold
        foot.spawn(Node {
            width: Val::Percent(100.0),
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::Center,
            justify_content: JustifyContent::Center,
            column_gap: Val::Px(34.0),
            ..default()
        })
        .with_children(|metrics| {
            spawn_metric_chip(
                metrics,
                armor_icon,
                &format!("{:.0}", footer.armor_rating),
                REM_INK_DARK,
            );
            spawn_metric_chip(
                metrics,
                weight_icon,
                &format!("{:.0}/{:.0}", footer.total_weight, footer.max_weight),
                if footer.total_weight > footer.max_weight {
                    CRIMSON
                } else {
                    REM_INK_DARK
                },
            );
            spawn_metric_chip(
                metrics,
                value_icon,
                &format_commas(footer.gold),
                REM_INK_DARK,
            );
        });
    });
}

fn spawn_metric_chip(
    p: &mut ChildSpawnerCommands,
    icon: Option<Handle<Image>>,
    text: &str,
    color: Color,
) {
    p.spawn(Node {
        flex_direction: FlexDirection::Row,
        align_items: AlignItems::Center,
        column_gap: Val::Px(6.0),
        ..default()
    })
    .with_children(|chip| {
        if let Some(h) = icon {
            spawn_bsa_image(chip, h, Val::Px(22.0), Val::Px(22.0), Color::srgb(0.24, 0.18, 0.12));
        }
        chip.spawn(body_text(text, 17.5, color));
    });
}

// =============================================================================
// Inventory Panel (Matches reference layout closely)
// =============================================================================

#[allow(clippy::too_many_arguments)]
fn draw_inventory_panel(
    page: &mut ChildSpawnerCommands,
    kit: &OblivionUiKit,
    snap: &RemInvSnapshot,
    category: InvCategory,
    selected: usize,
    details_open: bool,
    bsa: &mut OblivionBsaAssets,
    data: Option<&GameData>,
    images: &mut Assets<Image>,
    formats: Option<&CompressedImageFormatSupport>,
) {
    // 1. Category icon sub-tabs.
    let tab_icons: Vec<(InvCategory, Option<Handle<Image>>)> = InvCategory::ALL
        .into_iter()
        .map(|cat| (cat, bsa.get(inv_category_icon(cat), data, images, formats)))
        .collect();

    spawn_subtab_strip(page, bsa, data, images, formats, |row| {
        for (cat, icon) in tab_icons {
            let active = cat == category;
            row.spawn((
                Node {
                    flex_grow: 1.0,
                    align_items: AlignItems::Center,
                    justify_content: JustifyContent::Center,
                    border: UiRect {
                        left: Val::Px(if active { 1.0 } else { 0.0 }),
                        right: Val::Px(if active { 1.0 } else { 0.0 }),
                        top: Val::Px(if active { 1.0 } else { 0.0 }),
                        bottom: Val::Px(if active { 0.0 } else { 1.0 }),
                    },
                    ..default()
                },
                BorderColor::all(if active { REM_RULE_STRONG } else { REM_RULE_LIGHT }),
                BackgroundColor(if active { REM_SUBTAB_ACTIVE_BG } else { Color::NONE }),
                InvCategoryButton(cat),
                Pickable::default(),
            ))
            .with_children(|b| spawn_subtab_icon_body(b, icon, active))
            .observe(super::on_inv_category_click);
        }
    });

    // 2. Section heading + Sort pill bar aligned over numeric columns.
    let sort_col = InvSortCol::from_u8(INV_SORT_COL.load(Ordering::Relaxed));
    let sort_asc = INV_SORT_ASC.load(Ordering::Relaxed);
    let y_tex = bsa.get(paths::PROMPT_Y, data, images, formats);
    let cond_tex = bsa.get(paths::INV_SMALL_HEALTH, data, images, formats);
    let pow_tex = bsa.get(
        if category == InvCategory::Weapons {
            paths::INV_SMALL_DAMAGE
        } else {
            paths::INV_SMALL_ARMOR
        },
        data,
        images,
        formats,
    );
    let wt_tex = bsa.get(paths::INV_SMALL_WEIGHT, data, images, formats);
    let val_tex = bsa.get(paths::INV_SMALL_VALUE, data, images, formats);

    page.spawn(Node {
        width: Val::Percent(100.0),
        flex_shrink: 0.0,
        flex_direction: FlexDirection::Row,
        align_items: AlignItems::Center,
        justify_content: JustifyContent::SpaceBetween,
        padding: UiRect {
            left: Val::Px(20.0),
            right: Val::Px(36.0),
            top: Val::Px(10.0),
            bottom: Val::Px(6.0),
        },
        ..default()
    })
    .with_children(|hdr| {
        spawn_title(hdr, kit, inv_category_title(category), 24.0, REM_INK_DARK);

        hdr.spawn(Node {
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::Center,
            column_gap: Val::Px(4.0),
            ..default()
        })
        .with_children(|sort_bar| {
            if let Some(h) = y_tex {
                spawn_bsa_image(sort_bar, h, Val::Px(18.0), Val::Px(18.0), Color::WHITE);
            }
            let pills: [(InvSortCol, Option<Handle<Image>>, &str, f32); 5] = [
                (InvSortCol::Name, None, if sort_asc { "A-Z" } else { "Z-A" }, 34.0),
                (InvSortCol::Condition, cond_tex, "", 38.0),
                (InvSortCol::Power, pow_tex, "", 34.0),
                (InvSortCol::Weight, wt_tex, "", 38.0),
                (InvSortCol::Value, val_tex, "", 48.0),
            ];
            for (col, icon, txt, w) in pills {
                let active = col == sort_col;
                sort_bar
                    .spawn((
                        Node {
                            width: Val::Px(w),
                            height: Val::Px(26.0),
                            align_items: AlignItems::Center,
                            justify_content: JustifyContent::Center,
                            border: UiRect::all(Val::Px(if active { 1.4 } else { 0.0 })),
                            border_radius: BorderRadius::all(Val::Px(2.0)),
                            ..default()
                        },
                        BorderColor::all(if active { REM_RULE_STRONG } else { Color::NONE }),
                        BackgroundColor(if active {
                            Color::srgba(0.99, 0.97, 0.93, 0.80)
                        } else {
                            Color::NONE
                        }),
                        RemSortButton(col),
                        Pickable::default(),
                    ))
                    .with_children(|p| {
                        if let Some(h) = icon {
                            spawn_bsa_image(
                                p,
                                h,
                                Val::Px(18.0),
                                Val::Px(18.0),
                                if active {
                                    Color::srgb(0.18, 0.12, 0.08)
                                } else {
                                    Color::srgba(0.32, 0.24, 0.16, 0.65)
                                },
                            );
                        } else {
                            p.spawn(body_text(txt, 11.5, REM_INK_DARK));
                        }
                    })
                    .observe(on_sort_click);
            }
        });
    });

    // 3. Filter and sort rows immutably.
    let mut filtered: Vec<RemInvRow> = snap
        .rows
        .iter()
        .filter(|r| category.matches(r.kind))
        .cloned()
        .collect();
    sort_inv_rows(&mut filtered, sort_col, sort_asc);

    // 4. Scrollable item list + slim real BSA scrollbar.
    let visible = if details_open { 7 } else { 9 };
    let clamped_sel = selected.min(filtered.len().saturating_sub(1));
    let start = if clamped_sel >= visible {
        clamped_sel + 1 - visible
    } else {
        0
    };

    page.spawn(Node {
        width: Val::Percent(100.0),
        flex_grow: 1.0,
        min_height: Val::Px(0.0),
        flex_direction: FlexDirection::Row,
        padding: UiRect {
            left: Val::Px(16.0),
            right: Val::Px(8.0),
            top: Val::Px(0.0),
            bottom: Val::Px(4.0),
        },
        overflow: Overflow::clip(),
        ..default()
    })
    .with_children(|body| {
        body.spawn(Node {
            flex_grow: 1.0,
            min_width: Val::Px(0.0),
            height: Val::Percent(100.0),
            flex_direction: FlexDirection::Column,
            row_gap: Val::Px(2.0),
            overflow: Overflow::clip(),
            ..default()
        })
        .with_children(|list| {
            if filtered.is_empty() {
                list.spawn(Node {
                    width: Val::Percent(100.0),
                    flex_grow: 1.0,
                    flex_direction: FlexDirection::Column,
                    align_items: AlignItems::Center,
                    justify_content: JustifyContent::Center,
                    row_gap: Val::Px(6.0),
                    padding: UiRect::all(Val::Px(24.0)),
                    ..default()
                })
                .with_children(|empty| {
                    spawn_title(empty, kit, "Empty Satchel", 20.0, REM_INK_MUTED);
                    empty.spawn(body_text(
                        if snap.rows.is_empty() {
                            "Loot containers or fallen foes to fill your pack."
                        } else {
                            "No items match this category."
                        },
                        13.0,
                        REM_INK_MUTED,
                    ));
                });
            } else {
                for (offset, row) in filtered.iter().enumerate().skip(start).take(visible) {
                    let is_sel = offset == clamped_sel;
                    let icon_path = row.icon_vfs_path();
                    let item_icon = bsa
                        .get(&icon_path, data, images, formats)
                        .or_else(|| bsa.get(fallback_item_icon_path(row.kind), data, images, formats));
                    let ench_badge = row
                        .charges
                        .is_some()
                        .then(|| bsa.get(paths::ENCHANTED_BADGE, data, images, formats))
                        .flatten();
                    let broken_badge = row
                        .condition
                        .is_some_and(|c| c <= 0.01)
                        .then(|| bsa.get(paths::BROKEN_BADGE, data, images, formats))
                        .flatten();

                    let bg = if is_sel {
                        REM_ROW_SELECTED_BG
                    } else if offset % 2 == 1 {
                        REM_ROW_ALT_BG
                    } else {
                        Color::NONE
                    };
                    let display_name = if row.count > 1 {
                        format!("{} ({})", row.name, row.count)
                    } else {
                        row.name.clone()
                    };

                    list.spawn((
                        Node {
                            width: Val::Percent(100.0),
                            height: Val::Px(38.0),
                            flex_shrink: 0.0,
                            flex_direction: FlexDirection::Row,
                            align_items: AlignItems::Center,
                            justify_content: JustifyContent::SpaceBetween,
                            padding: UiRect::axes(Val::Px(8.0), Val::Px(2.0)),
                            border: UiRect {
                                left: Val::Px(if row.equipped { 3.0 } else { 0.0 }),
                                top: Val::Px(if is_sel { 1.0 } else { 0.0 }),
                                bottom: Val::Px(if is_sel { 1.0 } else { 0.5 }),
                                right: Val::Px(0.0),
                            },
                            ..default()
                        },
                        BorderColor::all(if row.equipped {
                            REM_EQUIPPED_BAR
                        } else if is_sel {
                            REM_RULE_STRONG
                        } else {
                            Color::srgba(0.32, 0.25, 0.18, 0.12)
                        }),
                        BackgroundColor(bg),
                        InvRowButton(offset, row.id),
                        Pickable::default(),
                    ))
                    .with_children(|r| {
                        // Left: real BSA DDS icon + name + optional enchanted/broken badge.
                        r.spawn(Node {
                            flex_grow: 1.0,
                            min_width: Val::Px(0.0),
                            flex_direction: FlexDirection::Row,
                            align_items: AlignItems::Center,
                            column_gap: Val::Px(9.0),
                            overflow: Overflow::clip(),
                            ..default()
                        })
                        .with_children(|left| {
                            if let Some(h) = item_icon {
                                spawn_bsa_image(left, h, Val::Px(28.0), Val::Px(28.0), Color::WHITE);
                            }
                            left.spawn(body_text(
                                display_name,
                                14.5,
                                if row.equipped { REM_EQUIPPED_BAR } else { REM_INK_DARK },
                            ));
                            if let Some(h) = ench_badge {
                                spawn_bsa_image(left, h, Val::Px(14.0), Val::Px(14.0), Color::WHITE);
                            }
                            if let Some(h) = broken_badge {
                                spawn_bsa_image(left, h, Val::Px(14.0), Val::Px(14.0), Color::WHITE);
                            }
                        });

                        // Right: crisp aligned numeric columns (`Cond | AR/Dmg | Wt | Val`).
                        r.spawn(Node {
                            flex_shrink: 0.0,
                            flex_direction: FlexDirection::Row,
                            align_items: AlignItems::Center,
                            column_gap: Val::Px(4.0),
                            ..default()
                        })
                        .with_children(|cols| {
                            let cond_txt = row
                                .condition_pct()
                                .map(|c| c.to_string())
                                .unwrap_or_else(|| "-".to_string());
                            let pow_txt = if let Some(d) = row.damage {
                                d.to_string()
                            } else if let Some(ar) = row.armor_rating {
                                format!("{ar:.0}")
                            } else {
                                "-".to_string()
                            };
                            let wt_txt = if (row.weight - row.weight.round()).abs() < 0.05 {
                                format!("{:.0}", row.weight)
                            } else {
                                format!("{:.1}", row.weight)
                            };
                            spawn_col_num(cols, &cond_txt, 38.0, REM_INK_BODY);
                            spawn_col_num(cols, &pow_txt, 34.0, REM_INK_BODY);
                            spawn_col_num(cols, &wt_txt, 38.0, REM_INK_BODY);
                            spawn_col_num(cols, &format_commas(row.value), 48.0, REM_INK_DARK);
                        });
                    })
                    .observe(super::on_inv_row_click);
                }
            }
        });

        spawn_slim_scrollbar(body, bsa, data, images, formats, filtered.len(), visible, start);
    });

    // 5. Optional compact details drawer when toggled via `Show Details` / `RS`.
    if details_open {
        if let Some(item) = filtered.get(clamped_sel) {
            page.spawn((
                Node {
                    width: Val::Auto,
                    flex_shrink: 0.0,
                    margin: UiRect::axes(Val::Px(20.0), Val::Px(2.0)),
                    padding: UiRect::axes(Val::Px(10.0), Val::Px(6.0)),
                    border: UiRect::all(Val::Px(1.0)),
                    border_radius: BorderRadius::all(Val::Px(2.0)),
                    flex_direction: FlexDirection::Column,
                    row_gap: Val::Px(2.0),
                    ..default()
                },
                BorderColor::all(REM_RULE_LIGHT),
                BackgroundColor(REM_CARD_SOFT),
            ))
            .with_children(|det| {
                let mut meta = format!("Value: {}  |  Weight: {:.1}", format_septims(item.value), item.weight);
                if let Some(ref ch) = item.charges {
                    meta.push_str(&format!("  |  {ch}"));
                }
                det.spawn(body_text(meta, 12.0, REM_INK_DARK));
                if let Some(ref fx) = item.effects {
                    det.spawn(body_text(fx, 11.5, MAGICKA_BLUE));
                }
            });
        }
    }
}

fn spawn_col_num(p: &mut ChildSpawnerCommands, text: &str, width_px: f32, color: Color) {
    p.spawn(Node {
        width: Val::Px(width_px),
        justify_content: JustifyContent::FlexEnd,
        align_items: AlignItems::Center,
        ..default()
    })
    .with_children(|n| {
        n.spawn(body_text(text, 13.5, color));
    });
}

// =============================================================================
// Character / Stats Panel (`Char | Attr | Skills | Factions | Misc`)
// =============================================================================

#[allow(clippy::too_many_arguments)]
fn draw_stats_panel(
    page: &mut ChildSpawnerCommands,
    kit: &OblivionUiKit,
    snap: &StatsSnapshot,
    bsa: &mut OblivionBsaAssets,
    data: Option<&GameData>,
    images: &mut Assets<Image>,
    formats: Option<&CompressedImageFormatSupport>,
) {
    let sub = current_char_subtab();
    let icons: Vec<(CharSubTab, Option<Handle<Image>>)> = CharSubTab::ALL
        .into_iter()
        .map(|s| (s, bsa.get(s.icon_path(), data, images, formats)))
        .collect();

    spawn_subtab_strip(page, bsa, data, images, formats, |row| {
        for (st, icon) in icons {
            let active = st == sub;
            row.spawn((
                Node {
                    flex_grow: 1.0,
                    align_items: AlignItems::Center,
                    justify_content: JustifyContent::Center,
                    border: UiRect {
                        left: Val::Px(if active { 1.0 } else { 0.0 }),
                        right: Val::Px(if active { 1.0 } else { 0.0 }),
                        top: Val::Px(if active { 1.0 } else { 0.0 }),
                        bottom: Val::Px(if active { 0.0 } else { 1.0 }),
                    },
                    ..default()
                },
                BorderColor::all(if active { REM_RULE_STRONG } else { REM_RULE_LIGHT }),
                BackgroundColor(if active { REM_SUBTAB_ACTIVE_BG } else { Color::NONE }),
                RemCharSubTabButton(st),
                Pickable::default(),
            ))
            .with_children(|b| spawn_subtab_icon_body(b, icon, active))
            .observe(on_char_subtab_click);
        }
    });

    page.spawn(Node {
        width: Val::Percent(100.0),
        flex_shrink: 0.0,
        flex_direction: FlexDirection::Row,
        align_items: AlignItems::Center,
        justify_content: JustifyContent::SpaceBetween,
        padding: UiRect {
            left: Val::Px(20.0),
            right: Val::Px(24.0),
            top: Val::Px(10.0),
            bottom: Val::Px(6.0),
        },
        ..default()
    })
    .with_children(|hdr| {
        spawn_title(hdr, kit, sub.title(), 24.0, REM_INK_DARK);
        hdr.spawn(body_text(format!("Level {}", snap.level), 14.5, CRIMSON));
    });

    // Pre-cache skill ribbon textures when needed.
    let _ = bsa.get(paths::STAT_SKILL_RIBBON_EMPTY, data, images, formats);
    let _ = bsa.get(paths::STAT_SKILL_RIBBON_FULL, data, images, formats);

    page.spawn(Node {
        width: Val::Percent(100.0),
        flex_grow: 1.0,
        min_height: Val::Px(0.0),
        flex_direction: FlexDirection::Column,
        row_gap: Val::Px(4.0),
        padding: UiRect::axes(Val::Px(20.0), Val::Px(4.0)),
        overflow: Overflow::clip(),
        ..default()
    })
    .with_children(|body| match sub {
        CharSubTab::Character => {
            let class_icon = class_small_icon_path(&snap.class_name)
                .and_then(|p| bsa.get(p, data, images, formats));
            let sign_icon = birthsign_small_icon_path(&snap.birthsign)
                .and_then(|p| bsa.get(p, data, images, formats));
            let lvl_frac = snap.major_skill_ups as f32 / MAJOR_SKILL_UPS_PER_LEVEL as f32;

            body.spawn((
                Node {
                    width: Val::Percent(100.0),
                    flex_direction: FlexDirection::Column,
                    row_gap: Val::Px(8.0),
                    padding: UiRect::all(Val::Px(12.0)),
                    border: UiRect::all(Val::Px(1.0)),
                    ..default()
                },
                BorderColor::all(REM_RULE_LIGHT),
                BackgroundColor(REM_CARD_SOFT),
            ))
            .with_children(|card| {
                spawn_title(card, kit, &snap.name, 22.0, REM_INK_DARK);
                card.spawn(body_text(
                    format!("{}  |  {}", snap.race, snap.specialization.name()),
                    13.5,
                    REM_INK_MUTED,
                ));
                spawn_rem_rule(card);
                spawn_icon_kv_row(card, class_icon, "Class", &snap.class_name);
                spawn_icon_kv_row(card, sign_icon, "Birthsign", &snap.birthsign);
                spawn_rem_rule(card);
                card.spawn(body_text(
                    format!("Level Progress ({} / {})", snap.major_skill_ups, MAJOR_SKILL_UPS_PER_LEVEL),
                    12.5,
                    REM_INK_BODY,
                ));
                spawn_bsa_ribbon_meter(
                    card,
                    bsa,
                    paths::STAT_SKILL_RIBBON_EMPTY,
                    paths::STAT_SKILL_RIBBON_FULL,
                    lvl_frac,
                    12.0,
                );
            });

            if !snap.active_effects.is_empty() {
                body.spawn(Node {
                    flex_direction: FlexDirection::Column,
                    row_gap: Val::Px(3.0),
                    padding: UiRect::top(Val::Px(6.0)),
                    ..default()
                })
                .with_children(|fx| {
                    fx.spawn(body_text("Active Effects", 13.5, REM_INK_DARK));
                    for line in snap.active_effects.iter().take(4) {
                        fx.spawn(body_text(line, 12.0, REM_INK_BODY));
                    }
                });
            }
        }
        CharSubTab::Attributes => {
            for (i, attr) in OblivionAttribute::ALL.into_iter().enumerate() {
                let favored = snap.favored_attributes.contains(&attr);
                let icon = bsa.get(attribute_icon_path(attr.name()), data, images, formats);
                let val = snap.attributes[attr.index()];
                body.spawn((
                    Node {
                        width: Val::Percent(100.0),
                        height: Val::Px(38.0),
                        flex_direction: FlexDirection::Row,
                        align_items: AlignItems::Center,
                        justify_content: JustifyContent::SpaceBetween,
                        padding: UiRect::axes(Val::Px(8.0), Val::Px(2.0)),
                        ..default()
                    },
                    BackgroundColor(if i % 2 == 1 { REM_ROW_ALT_BG } else { Color::NONE }),
                ))
                .with_children(|r| {
                    r.spawn(Node {
                        flex_direction: FlexDirection::Row,
                        align_items: AlignItems::Center,
                        column_gap: Val::Px(10.0),
                        ..default()
                    })
                    .with_children(|l| {
                        if let Some(h) = icon {
                            spawn_bsa_image(l, h, Val::Px(28.0), Val::Px(28.0), Color::WHITE);
                        }
                        let name = if favored {
                            format!("* {}", attr.name())
                        } else {
                            attr.name().to_string()
                        };
                        l.spawn(body_text(name, 14.5, REM_INK_DARK));
                    });
                    r.spawn(body_text(
                        val.to_string(),
                        16.0,
                        if favored { CRIMSON } else { REM_INK_DARK },
                    ));
                });
            }
        }
        CharSubTab::Skills => {
            // Show all 21 Oblivion skills cleanly in a 2-column grid with real BSA icons & ribbons.
            let mut skills_sorted: Vec<OblivionSkill> = OblivionSkill::ALL.into_iter().collect();
            skills_sorted.sort_by_key(|s| (!snap.major_skills.contains(s), s.index()));
            // Pre-fetch all 21 skill icons before spawning the 2-column grid.
            let skill_icons: Vec<Option<Handle<Image>>> = skills_sorted
                .iter()
                .map(|s| bsa.get(skill_icon_path(s.name()), data, images, formats))
                .collect();

            body.spawn(Node {
                width: Val::Percent(100.0),
                flex_grow: 1.0,
                flex_direction: FlexDirection::Row,
                column_gap: Val::Px(12.0),
                overflow: Overflow::clip(),
                ..default()
            })
            .with_children(|grid| {
                for chunk in [0..11usize, 11..skills_sorted.len()] {
                    grid.spawn(Node {
                        width: Val::Percent(50.0),
                        flex_direction: FlexDirection::Column,
                        row_gap: Val::Px(3.0),
                        ..default()
                    })
                    .with_children(|col| {
                        for idx in chunk {
                            let Some(&skill) = skills_sorted.get(idx) else {
                                continue;
                            };
                            let icon = skill_icons.get(idx).and_then(|o| o.clone());
                            let val = snap.skills[skill.index()];
                            let is_major = snap.major_skills.contains(&skill);
                            col.spawn((
                                Node {
                                    width: Val::Percent(100.0),
                                    height: Val::Px(28.0),
                                    flex_direction: FlexDirection::Row,
                                    align_items: AlignItems::Center,
                                    justify_content: JustifyContent::SpaceBetween,
                                    padding: UiRect::axes(Val::Px(4.0), Val::Px(1.0)),
                                    ..default()
                                },
                                BackgroundColor(if idx % 2 == 1 {
                                    REM_ROW_ALT_BG
                                } else {
                                    Color::NONE
                                }),
                            ))
                            .with_children(|r| {
                                r.spawn(Node {
                                    flex_grow: 1.0,
                                    min_width: Val::Px(0.0),
                                    flex_direction: FlexDirection::Row,
                                    align_items: AlignItems::Center,
                                    column_gap: Val::Px(6.0),
                                    overflow: Overflow::clip(),
                                    ..default()
                                })
                                .with_children(|l| {
                                    if let Some(h) = icon {
                                        spawn_bsa_image(l, h, Val::Px(18.0), Val::Px(18.0), Color::WHITE);
                                    }
                                    let txt = if is_major {
                                        format!("* {}", skill.name())
                                    } else {
                                        skill.name().to_string()
                                    };
                                    l.spawn(body_text(
                                        txt,
                                        12.0,
                                        if is_major { CRIMSON } else { REM_INK_DARK },
                                    ));
                                });
                                r.spawn(Node {
                                    flex_shrink: 0.0,
                                    flex_direction: FlexDirection::Row,
                                    align_items: AlignItems::Center,
                                    column_gap: Val::Px(5.0),
                                    ..default()
                                })
                                .with_children(|rr| {
                                    rr.spawn(Node {
                                        width: Val::Px(34.0),
                                        ..default()
                                    })
                                    .with_children(|bar| {
                                        spawn_bsa_ribbon_meter(
                                            bar,
                                            bsa,
                                            paths::STAT_SKILL_RIBBON_EMPTY,
                                            paths::STAT_SKILL_RIBBON_FULL,
                                            val as f32 / 100.0,
                                            6.0,
                                        );
                                    });
                                    spawn_col_num(rr, &val.to_string(), 24.0, REM_INK_DARK);
                                });
                            });
                        }
                    });
                }
            });
            body.spawn(body_text(
                "* Major Skill (counts toward level-up progress)",
                11.0,
                REM_INK_MUTED,
            ));
        }
        CharSubTab::Factions => {
            spawn_simple_kv_row(body, "Fame", &snap.fame.to_string(), FATIGUE_GREEN);
            spawn_simple_kv_row(body, "Infamy", &snap.infamy.to_string(), REM_INK_MUTED);
            spawn_simple_kv_row(
                body,
                "Bounty",
                &format_septims(snap.bounty),
                if snap.bounty > 0 { CRIMSON } else { REM_INK_DARK },
            );
            spawn_rem_rule(body);
            body.spawn(body_text(
                "Guild memberships and ranks update automatically as you advance faction questlines.",
                12.5,
                REM_INK_MUTED,
            ));
        }
        CharSubTab::Misc => {
            spawn_simple_kv_row(body, "Character Level", &snap.level.to_string(), REM_INK_DARK);
            spawn_simple_kv_row(body, "Specialization", snap.specialization.name(), REM_INK_DARK);
            spawn_simple_kv_row(body, "Fame", &snap.fame.to_string(), FATIGUE_GREEN);
            spawn_simple_kv_row(body, "Infamy", &snap.infamy.to_string(), REM_INK_MUTED);
            spawn_simple_kv_row(body, "Bounty", &format_septims(snap.bounty), REM_INK_DARK);
            spawn_simple_kv_row(
                body,
                "Active Effects",
                &snap.active_effects.len().to_string(),
                MAGICKA_BLUE,
            );
        }
    });
}

fn spawn_icon_kv_row(p: &mut ChildSpawnerCommands, icon: Option<Handle<Image>>, k: &str, v: &str) {
    p.spawn(Node {
        width: Val::Percent(100.0),
        flex_direction: FlexDirection::Row,
        align_items: AlignItems::Center,
        justify_content: JustifyContent::SpaceBetween,
        ..default()
    })
    .with_children(|r| {
        r.spawn(Node {
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::Center,
            column_gap: Val::Px(8.0),
            ..default()
        })
        .with_children(|l| {
            if let Some(h) = icon {
                spawn_bsa_image(l, h, Val::Px(22.0), Val::Px(22.0), Color::WHITE);
            }
            l.spawn(body_text(k, 13.5, REM_INK_MUTED));
        });
        r.spawn(body_text(v, 14.0, REM_INK_DARK));
    });
}

fn spawn_simple_kv_row(p: &mut ChildSpawnerCommands, k: &str, v: &str, color: Color) {
    p.spawn((
        Node {
            width: Val::Percent(100.0),
            height: Val::Px(32.0),
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::Center,
            justify_content: JustifyContent::SpaceBetween,
            padding: UiRect::axes(Val::Px(8.0), Val::Px(2.0)),
            border: UiRect::bottom(Val::Px(0.5)),
            ..default()
        },
        BorderColor::all(REM_RULE_LIGHT),
    ))
    .with_children(|r| {
        r.spawn(body_text(k, 13.5, REM_INK_MUTED));
        r.spawn(body_text(v, 14.0, color));
    });
}

// =============================================================================
// Magic Panel (`All | Target | Touch | Self | Active Effects`)
// =============================================================================

#[allow(clippy::too_many_arguments)]
fn draw_magic_panel(
    page: &mut ChildSpawnerCommands,
    kit: &OblivionUiKit,
    snap: &MagicSnapshot,
    filter: MagicFilter,
    selected: usize,
    active_spell: Option<FormId>,
    details_open: bool,
    bsa: &mut OblivionBsaAssets,
    data: Option<&GameData>,
    images: &mut Assets<Image>,
    formats: Option<&CompressedImageFormatSupport>,
) {
    let tab_icons: Vec<(MagicFilter, Option<Handle<Image>>)> = MagicFilter::ALL
        .into_iter()
        .map(|f| (f, bsa.get(magic_filter_icon(f), data, images, formats)))
        .collect();

    spawn_subtab_strip(page, bsa, data, images, formats, |row| {
        for (f, icon) in tab_icons {
            let active = f == filter;
            row.spawn((
                Node {
                    flex_grow: 1.0,
                    align_items: AlignItems::Center,
                    justify_content: JustifyContent::Center,
                    border: UiRect {
                        left: Val::Px(if active { 1.0 } else { 0.0 }),
                        right: Val::Px(if active { 1.0 } else { 0.0 }),
                        top: Val::Px(if active { 1.0 } else { 0.0 }),
                        bottom: Val::Px(if active { 0.0 } else { 1.0 }),
                    },
                    ..default()
                },
                BorderColor::all(if active { REM_RULE_STRONG } else { REM_RULE_LIGHT }),
                BackgroundColor(if active { REM_SUBTAB_ACTIVE_BG } else { Color::NONE }),
                MagicFilterButton(f),
                Pickable::default(),
            ))
            .with_children(|b| spawn_subtab_icon_body(b, icon, active))
            .observe(super::on_magic_filter_click);
        }
    });

    page.spawn(Node {
        width: Val::Percent(100.0),
        flex_shrink: 0.0,
        flex_direction: FlexDirection::Row,
        align_items: AlignItems::Center,
        justify_content: JustifyContent::SpaceBetween,
        padding: UiRect {
            left: Val::Px(20.0),
            right: Val::Px(36.0),
            top: Val::Px(10.0),
            bottom: Val::Px(6.0),
        },
        ..default()
    })
    .with_children(|hdr| {
        let heading = if filter == MagicFilter::ActiveEffects {
            "Active Effects"
        } else {
            "Spells"
        };
        spawn_title(hdr, kit, heading, 24.0, REM_INK_DARK);
        hdr.spawn(body_text(
            format!("Effectiveness {:.0}%", snap.spell_effectiveness * 100.0),
            12.0,
            REM_INK_MUTED,
        ));
    });

    let filtered = snap.filtered_spells(filter);
    let visible = if details_open { 7 } else { 9 };
    let clamped_sel = selected.min(filtered.len().saturating_sub(1));
    let start = if clamped_sel >= visible {
        clamped_sel + 1 - visible
    } else {
        0
    };

    page.spawn(Node {
        width: Val::Percent(100.0),
        flex_grow: 1.0,
        min_height: Val::Px(0.0),
        flex_direction: FlexDirection::Row,
        padding: UiRect {
            left: Val::Px(16.0),
            right: Val::Px(8.0),
            top: Val::Px(0.0),
            bottom: Val::Px(4.0),
        },
        overflow: Overflow::clip(),
        ..default()
    })
    .with_children(|body| {
        body.spawn(Node {
            flex_grow: 1.0,
            min_width: Val::Px(0.0),
            height: Val::Percent(100.0),
            flex_direction: FlexDirection::Column,
            row_gap: Val::Px(2.0),
            overflow: Overflow::clip(),
            ..default()
        })
        .with_children(|list| {
            if filter == MagicFilter::ActiveEffects {
                if snap.active_effects.is_empty() {
                    list.spawn(body_text("No active magical effects.", 13.5, REM_INK_MUTED));
                } else {
                    for (i, eff) in snap.active_effects.iter().take(visible).enumerate() {
                        let icon = bsa.get(
                            magic_effect_icon_path(&eff.name, eff.school),
                            data,
                            images,
                            formats,
                        );
                        list.spawn((
                            Node {
                                width: Val::Percent(100.0),
                                height: Val::Px(36.0),
                                flex_direction: FlexDirection::Row,
                                align_items: AlignItems::Center,
                                justify_content: JustifyContent::SpaceBetween,
                                padding: UiRect::axes(Val::Px(8.0), Val::Px(2.0)),
                                ..default()
                            },
                            BackgroundColor(if i % 2 == 1 { REM_ROW_ALT_BG } else { Color::NONE }),
                        ))
                        .with_children(|r| {
                            r.spawn(Node {
                                flex_direction: FlexDirection::Row,
                                align_items: AlignItems::Center,
                                column_gap: Val::Px(9.0),
                                ..default()
                            })
                            .with_children(|l| {
                                if let Some(h) = icon {
                                    spawn_bsa_image(l, h, Val::Px(26.0), Val::Px(26.0), Color::WHITE);
                                }
                                l.spawn(body_text(
                                    &eff.name,
                                    14.0,
                                    if eff.hostile { CRIMSON } else { REM_INK_DARK },
                                ));
                            });
                            r.spawn(body_text(
                                format!("{:.0} pt  |  {}", eff.magnitude, eff.remaining),
                                12.5,
                                REM_INK_MUTED,
                            ));
                        });
                    }
                }
            } else if filtered.is_empty() {
                list.spawn(body_text("No spells match this filter.", 13.5, REM_INK_MUTED));
            } else {
                for (idx, sp) in filtered.iter().enumerate().skip(start).take(visible) {
                    let is_sel = idx == clamped_sel;
                    let is_active = active_spell == Some(sp.id);
                    let icon = bsa.get(
                        magic_effect_icon_path(&sp.summary, sp.school),
                        data,
                        images,
                        formats,
                    );
                    list.spawn((
                        Node {
                            width: Val::Percent(100.0),
                            height: Val::Px(38.0),
                            flex_shrink: 0.0,
                            flex_direction: FlexDirection::Row,
                            align_items: AlignItems::Center,
                            justify_content: JustifyContent::SpaceBetween,
                            padding: UiRect::axes(Val::Px(8.0), Val::Px(2.0)),
                            border: UiRect {
                                left: Val::Px(if is_active { 3.0 } else { 0.0 }),
                                top: Val::Px(if is_sel { 1.0 } else { 0.0 }),
                                bottom: Val::Px(if is_sel { 1.0 } else { 0.5 }),
                                right: Val::Px(0.0),
                            },
                            ..default()
                        },
                        BorderColor::all(if is_active {
                            MAGICKA_BLUE
                        } else if is_sel {
                            REM_RULE_STRONG
                        } else {
                            Color::srgba(0.32, 0.25, 0.18, 0.12)
                        }),
                        BackgroundColor(if is_sel {
                            REM_ROW_SELECTED_BG
                        } else if idx % 2 == 1 {
                            REM_ROW_ALT_BG
                        } else {
                            Color::NONE
                        }),
                        SpellRowButton(sp.id, idx),
                        Pickable::default(),
                    ))
                    .with_children(|r| {
                        r.spawn(Node {
                            flex_grow: 1.0,
                            min_width: Val::Px(0.0),
                            flex_direction: FlexDirection::Row,
                            align_items: AlignItems::Center,
                            column_gap: Val::Px(9.0),
                            overflow: Overflow::clip(),
                            ..default()
                        })
                        .with_children(|l| {
                            if let Some(h) = icon {
                                spawn_bsa_image(l, h, Val::Px(28.0), Val::Px(28.0), Color::WHITE);
                            }
                            l.spawn(body_text(
                                &sp.name,
                                14.5,
                                if is_active { MAGICKA_BLUE } else { REM_INK_DARK },
                            ));
                        });
                        r.spawn(Node {
                            flex_shrink: 0.0,
                            flex_direction: FlexDirection::Row,
                            align_items: AlignItems::Center,
                            column_gap: Val::Px(8.0),
                            ..default()
                        })
                        .with_children(|rr| {
                            rr.spawn(body_text(sp.school.name(), 12.0, REM_INK_MUTED));
                            spawn_col_num(rr, &sp.cost.to_string(), 34.0, MAGICKA_BLUE);
                        });
                    })
                    .observe(super::on_spell_row_click);
                }
            }
        });

        let total = if filter == MagicFilter::ActiveEffects {
            snap.active_effects.len()
        } else {
            filtered.len()
        };
        spawn_slim_scrollbar(body, bsa, data, images, formats, total, visible, start);
    });

    if details_open && filter != MagicFilter::ActiveEffects {
        if let Some(sp) = filtered.get(clamped_sel) {
            page.spawn((
                Node {
                    width: Val::Auto,
                    flex_shrink: 0.0,
                    margin: UiRect::axes(Val::Px(20.0), Val::Px(2.0)),
                    padding: UiRect::axes(Val::Px(10.0), Val::Px(6.0)),
                    border: UiRect::all(Val::Px(1.0)),
                    flex_direction: FlexDirection::Column,
                    row_gap: Val::Px(2.0),
                    ..default()
                },
                BorderColor::all(REM_RULE_LIGHT),
                BackgroundColor(REM_CARD_SOFT),
            ))
            .with_children(|det| {
                det.spawn(body_text(
                    format!("{}  |  {}  |  {} MP", sp.mastery.name(), sp.range_label(), sp.cost),
                    12.0,
                    REM_INK_DARK,
                ));
                det.spawn(body_text(&sp.summary, 11.5, REM_INK_BODY));
            });
        }
    }
}

// =============================================================================
// Map Panel (Real BSA `cyrodiil_resized.dds` / `tes4semap.dds` + Markers)
// =============================================================================

#[allow(clippy::too_many_arguments)]
fn draw_map_panel(
    page: &mut ChildSpawnerCommands,
    kit: &OblivionUiKit,
    snap: &JournalMapSnapshot,
    state: &OblivionMenuState,
    date_override: Option<&str>,
    bsa: &mut OblivionBsaAssets,
    data: Option<&GameData>,
    images: &mut Assets<Image>,
    formats: Option<&CompressedImageFormatSupport>,
) {
    let map_mode = state.map_mode;
    let local_icon = bsa.get(paths::MAP_TAB_LOCAL, data, images, formats);
    let world_icon = bsa.get(paths::MAP_TAB_WORLD, data, images, formats);

    spawn_subtab_strip(page, bsa, data, images, formats, |row| {
        for (mode, icon) in [(MapMode::Local, local_icon), (MapMode::World, world_icon)] {
            let active = mode == map_mode;
            row.spawn((
                Node {
                    flex_grow: 1.0,
                    align_items: AlignItems::Center,
                    justify_content: JustifyContent::Center,
                    border: UiRect {
                        left: Val::Px(if active { 1.0 } else { 0.0 }),
                        right: Val::Px(if active { 1.0 } else { 0.0 }),
                        top: Val::Px(if active { 1.0 } else { 0.0 }),
                        bottom: Val::Px(if active { 0.0 } else { 1.0 }),
                    },
                    ..default()
                },
                BorderColor::all(if active { REM_RULE_STRONG } else { REM_RULE_LIGHT }),
                BackgroundColor(if active { REM_SUBTAB_ACTIVE_BG } else { Color::NONE }),
                MapModeButton(mode),
                Pickable::default(),
            ))
            .with_children(|b| spawn_subtab_icon_body(b, icon, active))
            .observe(super::on_map_mode_click);
        }
    });

    let date_text = date_override.unwrap_or(&snap.date_time);
    page.spawn(Node {
        width: Val::Percent(100.0),
        flex_shrink: 0.0,
        flex_direction: FlexDirection::Row,
        align_items: AlignItems::Center,
        justify_content: JustifyContent::SpaceBetween,
        padding: UiRect {
            left: Val::Px(20.0),
            right: Val::Px(20.0),
            top: Val::Px(8.0),
            bottom: Val::Px(4.0),
        },
        ..default()
    })
    .with_children(|hdr| {
        spawn_title(hdr, kit, &snap.location_name, 22.0, REM_INK_DARK);
        hdr.spawn(body_text(date_text, 12.5, REM_INK_MUTED));
    });

    let is_local = map_mode == MapMode::Local;
    let is_cyrodiil = !is_local && !snap.is_shivering_isles;
    let map_path = match map_mode {
        MapMode::World => {
            if snap.is_shivering_isles {
                paths::MAP_SHIVERING_ISLES
            } else {
                world_map_dds_path(&snap.location_name)
            }
        }
        MapMode::Local => paths::MAP_LOCAL_PAPER,
    };
    let map_tex = bsa
        .get(map_path, data, images, formats)
        .or_else(|| bsa.get(paths::MAP_CYRODIIL, data, images, formats))
        .or_else(|| bsa.get(paths::MAP_MAIN_PAGE, data, images, formats));
    let player_arrow = bsa.get(paths::MAP_PLAYER_ARROW, data, images, formats);
    let b_top = bsa.get(paths::MAP_BORDER_TOP, data, images, formats);
    let b_bot = bsa.get(paths::MAP_BORDER_BOTTOM, data, images, formats);
    let b_left = bsa.get(paths::MAP_BORDER_LEFT, data, images, formats);
    let b_right = bsa.get(paths::MAP_BORDER_RIGHT, data, images, formats);

    let world_crop = journal_map::WorldMapCrop::with_view(
        snap.player_u,
        snap.player_v,
        is_cyrodiil,
        state.world_map_zoom,
        state.world_map_pan,
    );
    let local_crop = journal_map::LocalMapCrop::with_view(
        snap.local_player_u,
        snap.local_player_v,
        state.local_map_zoom,
        state.local_map_pan,
    );

    page.spawn((
        Node {
            flex_grow: 1.0,
            min_height: Val::Px(0.0),
            margin: UiRect::axes(Val::Px(18.0), Val::Px(2.0)),
            position_type: PositionType::Relative,
            border: UiRect::all(Val::Px(1.5)),
            overflow: Overflow::clip(),
            ..default()
        },
        BorderColor::all(REM_FRAME_BRASS),
        BackgroundColor(REM_PARCHMENT_BASE),
        journal_map::MapInteractiveCanvas,
        Pickable::default(),
    ))
    .with_children(|canvas| {
        if let Some(bg) = map_tex {
            if !is_local {
                let (bg_left, bg_top, full_w_pct, full_h_pct) = world_crop.bg_rect_pct();
                canvas
                    .spawn((
                        Node {
                            position_type: PositionType::Absolute,
                            left: Val::Percent(bg_left),
                            top: Val::Percent(bg_top),
                            width: Val::Percent(full_w_pct),
                            height: Val::Percent(full_h_pct),
                            ..default()
                        },
                        Pickable::IGNORE,
                    ))
                    .with_children(|crop| {
                        spawn_bsa_bg_layer(crop, bg, Color::WHITE);
                    });
            } else {
                spawn_bsa_bg_layer(canvas, bg, Color::WHITE);
            }
        }

        // Real BSA map borders framing the parchment map canvas.
        if let Some(h) = b_top {
            canvas.spawn((
                Node {
                    position_type: PositionType::Absolute,
                    left: Val::Px(0.0),
                    right: Val::Px(0.0),
                    top: Val::Px(0.0),
                    height: Val::Px(14.0),
                    ..default()
                },
                ImageNode::new(h),
                Pickable::IGNORE,
            ));
        }
        if let Some(h) = b_bot {
            canvas.spawn((
                Node {
                    position_type: PositionType::Absolute,
                    left: Val::Px(0.0),
                    right: Val::Px(0.0),
                    bottom: Val::Px(0.0),
                    height: Val::Px(12.0),
                    ..default()
                },
                ImageNode::new(h),
                Pickable::IGNORE,
            ));
        }
        if let Some(h) = b_left {
            canvas.spawn((
                Node {
                    position_type: PositionType::Absolute,
                    top: Val::Px(0.0),
                    bottom: Val::Px(0.0),
                    left: Val::Px(0.0),
                    width: Val::Px(12.0),
                    ..default()
                },
                ImageNode::new(h),
                Pickable::IGNORE,
            ));
        }
        if let Some(h) = b_right {
            canvas.spawn((
                Node {
                    position_type: PositionType::Absolute,
                    top: Val::Px(0.0),
                    bottom: Val::Px(0.0),
                    right: Val::Px(0.0),
                    width: Val::Px(12.0),
                    ..default()
                },
                ImageNode::new(h),
                Pickable::IGNORE,
            ));
        }

        if is_local {
            if let Some(ref outline_img) = snap.local_outline {
                let (bg_left, bg_top, full_w_pct, full_h_pct) = local_crop.bg_rect_pct();
                canvas.spawn((
                    Node {
                        position_type: PositionType::Absolute,
                        left: Val::Percent(bg_left),
                        top: Val::Percent(bg_top),
                        width: Val::Percent(full_w_pct),
                        height: Val::Percent(full_h_pct),
                        ..default()
                    },
                    ImageNode {
                        color: Color::srgba(0.28, 0.18, 0.09, 0.90),
                        image_mode: NodeImageMode::Stretch,
                        ..ImageNode::new(outline_img.clone())
                    },
                    Pickable::IGNORE,
                ));
            }
            for door in snap.local_doors.iter().take(24) {
                let (du, dv) = local_crop.remap(door.u, door.v);
                if !(-0.02..=1.02).contains(&du) || !(-0.02..=1.02).contains(&dv) {
                    continue;
                }
                let door_path = if door.outside {
                    paths::MAP_WORLD_DOOR
                } else {
                    paths::MAP_LOCAL_DOOR
                };
                if let Some(h) = bsa.get(door_path, data, images, formats) {
                    canvas
                        .spawn((
                            Node {
                                position_type: PositionType::Absolute,
                                left: Val::Percent((du * 100.0).clamp(3.0, 94.0)),
                                top: Val::Percent((dv * 100.0).clamp(4.0, 92.0)),
                                margin: UiRect::new(
                                    Val::Px(-9.0),
                                    Val::Auto,
                                    Val::Px(-9.0),
                                    Val::Auto,
                                ),
                                flex_direction: FlexDirection::Row,
                                align_items: AlignItems::Center,
                                column_gap: Val::Px(3.0),
                                ..default()
                            },
                            journal_map::LocalDoorPinButton {
                                name: door.name.clone(),
                                outside: door.outside,
                            },
                            Pickable::default(),
                        ))
                        .with_children(|m| {
                            spawn_bsa_image(m, h, Val::Px(18.0), Val::Px(18.0), Color::WHITE);
                            m.spawn((
                                Node {
                                    padding: UiRect::axes(Val::Px(4.0), Val::Px(1.0)),
                                    ..default()
                                },
                                BackgroundColor(Color::srgba(0.95, 0.91, 0.83, 0.84)),
                                Pickable::IGNORE,
                            ))
                            .with_children(|lbl| {
                                lbl.spawn(body_text(&door.name, 10.5, REM_INK_DARK));
                            });
                        })
                        .observe(journal_map::on_local_door_pin_click);
                }
            }
        } else {
            // Real discovered & undiscovered map marker icons from TES4 `REFR.TNAM` + clickable Fast Travel.
            for (idx, pin) in snap.markers.iter().enumerate() {
                let (ru, rv) = world_crop.remap(pin.u, pin.v);
                if !(0.0..=1.0).contains(&ru) || !(0.0..=1.0).contains(&rv) {
                    continue;
                }
                let icon_path =
                    map_marker_icon_path_for_tnam(pin.kind, &pin.name, pin.discovered);
                let form = snap.marker_forms.get(idx).copied().flatten();
                if let Some(h) = bsa.get(icon_path, data, images, formats) {
                    let left_pct = (ru * 100.0).clamp(2.0, 96.0);
                    let top_pct = (rv * 100.0).clamp(3.0, 94.0);
                    if pin.discovered {
                        canvas
                            .spawn((
                                Node {
                                    position_type: PositionType::Absolute,
                                    left: Val::Percent(left_pct),
                                    top: Val::Percent(top_pct),
                                    width: Val::Px(22.0),
                                    height: Val::Px(22.0),
                                    margin: UiRect::new(
                                        Val::Px(-11.0),
                                        Val::Auto,
                                        Val::Px(-11.0),
                                        Val::Auto,
                                    ),
                                    ..default()
                                },
                                ImageNode::new(h),
                                journal_map::FastTravelPinButton {
                                    name: pin.name.clone(),
                                    u: pin.u,
                                    v: pin.v,
                                    form,
                                },
                                Pickable::default(),
                            ))
                            .observe(journal_map::on_fast_travel_pin_click);
                    } else {
                        canvas
                            .spawn((
                                Node {
                                    position_type: PositionType::Absolute,
                                    left: Val::Percent(left_pct),
                                    top: Val::Percent(top_pct),
                                    width: Val::Px(18.0),
                                    height: Val::Px(18.0),
                                    margin: UiRect::new(
                                        Val::Px(-9.0),
                                        Val::Auto,
                                        Val::Px(-9.0),
                                        Val::Auto,
                                    ),
                                    ..default()
                                },
                                ImageNode {
                                    color: Color::srgba(1.0, 1.0, 1.0, 0.85),
                                    ..ImageNode::new(h)
                                },
                                journal_map::UndiscoveredPinButton {
                                    name: pin.name.clone(),
                                },
                                Pickable::default(),
                            ))
                            .observe(journal_map::on_undiscovered_pin_click);
                    }
                }
            }
        }

        // Player arrow at real projected player coordinates (remapped through pan/zoom crop).
        if let Some(h) = player_arrow {
            let (pu_raw, pv_raw) = if is_local {
                local_crop.remap(snap.local_player_u, snap.local_player_v)
            } else {
                world_crop.remap(snap.player_u, snap.player_v)
            };
            let pu = (pu_raw * 100.0).clamp(2.0, 98.0);
            let pv = (pv_raw * 100.0).clamp(2.0, 98.0);
            canvas.spawn((
                Node {
                    position_type: PositionType::Absolute,
                    left: Val::Percent(pu),
                    top: Val::Percent(pv),
                    width: Val::Px(24.0),
                    height: Val::Px(24.0),
                    margin: UiRect::new(Val::Px(-12.0), Val::Auto, Val::Px(-12.0), Val::Auto),
                    ..default()
                },
                ImageNode::new(h),
                Pickable::IGNORE,
            ));
        }

        // Compact bottom banner + interactive +/-/Reset zoom controls (`B35`).
        let zoom_pct = if is_local {
            (state.local_map_zoom * 100.0).round() as i32
        } else {
            (state.world_map_zoom * 100.0).round() as i32
        };
        canvas
            .spawn((
                Node {
                    position_type: PositionType::Absolute,
                    left: Val::Percent(10.0),
                    width: Val::Percent(80.0),
                    bottom: Val::Px(14.0),
                    padding: UiRect::axes(Val::Px(10.0), Val::Px(4.0)),
                    border: UiRect::all(Val::Px(1.0)),
                    flex_direction: FlexDirection::Row,
                    align_items: AlignItems::Center,
                    justify_content: JustifyContent::SpaceBetween,
                    column_gap: Val::Px(8.0),
                    ..default()
                },
                BorderColor::all(REM_RULE_STRONG),
                BackgroundColor(Color::srgba(0.95, 0.91, 0.83, 0.92)),
            ))
            .with_children(|b| {
                let summary = if let Some(ref inspected) = state.inspected_pin {
                    inspected.clone()
                } else if is_local {
                    format!("{}  |  {} doors  |  {zoom_pct}%", map_mode.label(), snap.local_doors.len())
                } else {
                    let realm = if snap.is_shivering_isles {
                        "Shivering Isles"
                    } else {
                        "Cyrodiil"
                    };
                    format!("{realm}  |  {} markers  |  {zoom_pct}%", snap.markers.len())
                };
                b.spawn(body_text(summary, 11.5, REM_INK_DARK));
                b.spawn(Node {
                    flex_direction: FlexDirection::Row,
                    align_items: AlignItems::Center,
                    column_gap: Val::Px(4.0),
                    ..default()
                })
                .with_children(|zrow| {
                    for (lbl, delta) in [("-", -1i8), ("1:1", 0i8), ("+", 1i8)] {
                        zrow.spawn((
                            Node {
                                padding: UiRect::axes(Val::Px(6.0), Val::Px(1.0)),
                                border: UiRect::all(Val::Px(1.0)),
                                ..default()
                            },
                            BorderColor::all(REM_RULE_STRONG),
                            BackgroundColor(REM_PARCHMENT_BASE),
                            journal_map::MapZoomButton { delta, is_local },
                            Pickable::default(),
                        ))
                        .with_children(|btn| {
                            btn.spawn(body_text(lbl, 11.0, REM_INK_DARK));
                        })
                        .observe(journal_map::on_map_zoom_click);
                    }
                });
            });
    });
}

// =============================================================================
// Quests Panel (`Active | Current | Completed`)
// =============================================================================

#[allow(clippy::too_many_arguments)]
fn draw_quests_panel(
    page: &mut ChildSpawnerCommands,
    kit: &OblivionUiKit,
    snap: &JournalMapSnapshot,
    filter: QuestFilter,
    selected: usize,
    _details_open: bool,
    bsa: &mut OblivionBsaAssets,
    data: Option<&GameData>,
    images: &mut Assets<Image>,
    formats: Option<&CompressedImageFormatSupport>,
) {
    let tab_icons: Vec<(QuestFilter, Option<Handle<Image>>)> = QuestFilter::ALL
        .into_iter()
        .map(|f| (f, bsa.get(quest_filter_icon(f), data, images, formats)))
        .collect();

    spawn_subtab_strip(page, bsa, data, images, formats, |row| {
        for (f, icon) in tab_icons {
            let active = f == filter;
            row.spawn((
                Node {
                    flex_grow: 1.0,
                    align_items: AlignItems::Center,
                    justify_content: JustifyContent::Center,
                    border: UiRect {
                        left: Val::Px(if active { 1.0 } else { 0.0 }),
                        right: Val::Px(if active { 1.0 } else { 0.0 }),
                        top: Val::Px(if active { 1.0 } else { 0.0 }),
                        bottom: Val::Px(if active { 0.0 } else { 1.0 }),
                    },
                    ..default()
                },
                BorderColor::all(if active { REM_RULE_STRONG } else { REM_RULE_LIGHT }),
                BackgroundColor(if active { REM_SUBTAB_ACTIVE_BG } else { Color::NONE }),
                QuestFilterButton(f),
                Pickable::default(),
            ))
            .with_children(|b| spawn_subtab_icon_body(b, icon, active))
            .observe(super::on_quest_filter_click);
        }
    });

    page.spawn(Node {
        width: Val::Percent(100.0),
        flex_shrink: 0.0,
        padding: UiRect {
            left: Val::Px(20.0),
            right: Val::Px(20.0),
            top: Val::Px(10.0),
            bottom: Val::Px(6.0),
        },
        ..default()
    })
    .with_children(|hdr| {
        spawn_title(hdr, kit, "Quests", 24.0, REM_INK_DARK);
    });

    let filtered = snap.filtered_quests(filter);
    let visible = 5;
    let clamped_sel = selected.min(filtered.len().saturating_sub(1));
    let start = if clamped_sel >= visible {
        clamped_sel + 1 - visible
    } else {
        0
    };

    page.spawn(Node {
        width: Val::Percent(100.0),
        flex_grow: 1.0,
        min_height: Val::Px(0.0),
        flex_direction: FlexDirection::Row,
        padding: UiRect {
            left: Val::Px(16.0),
            right: Val::Px(8.0),
            top: Val::Px(0.0),
            bottom: Val::Px(4.0),
        },
        overflow: Overflow::clip(),
        ..default()
    })
    .with_children(|body| {
        body.spawn(Node {
            flex_grow: 1.0,
            min_width: Val::Px(0.0),
            height: Val::Percent(100.0),
            flex_direction: FlexDirection::Column,
            row_gap: Val::Px(3.0),
            overflow: Overflow::clip(),
            ..default()
        })
        .with_children(|list| {
            if filtered.is_empty() {
                list.spawn(body_text(
                    "No quests recorded in this category.",
                    13.5,
                    REM_INK_MUTED,
                ));
            } else {
                for (idx, q) in filtered.iter().enumerate().skip(start).take(visible) {
                    let is_sel = idx == clamped_sel;
                    let icon = bsa.get(quest_fallback_icon_path(&q.title), data, images, formats);
                    list.spawn((
                        Node {
                            width: Val::Percent(100.0),
                            height: Val::Px(38.0),
                            flex_shrink: 0.0,
                            flex_direction: FlexDirection::Row,
                            align_items: AlignItems::Center,
                            justify_content: JustifyContent::SpaceBetween,
                            padding: UiRect::axes(Val::Px(8.0), Val::Px(2.0)),
                            border: UiRect {
                                left: Val::Px(if q.is_active { 3.0 } else { 0.0 }),
                                top: Val::Px(if is_sel { 1.0 } else { 0.0 }),
                                bottom: Val::Px(if is_sel { 1.0 } else { 0.5 }),
                                right: Val::Px(0.0),
                            },
                            ..default()
                        },
                        BorderColor::all(if q.is_active {
                            REM_EQUIPPED_BAR
                        } else if is_sel {
                            REM_RULE_STRONG
                        } else {
                            Color::srgba(0.32, 0.25, 0.18, 0.12)
                        }),
                        BackgroundColor(if is_sel {
                            REM_ROW_SELECTED_BG
                        } else if idx % 2 == 1 {
                            REM_ROW_ALT_BG
                        } else {
                            Color::NONE
                        }),
                        QuestRowButton(q.id, idx),
                        Pickable::default(),
                    ))
                    .with_children(|r| {
                        r.spawn(Node {
                            flex_grow: 1.0,
                            min_width: Val::Px(0.0),
                            flex_direction: FlexDirection::Row,
                            align_items: AlignItems::Center,
                            column_gap: Val::Px(9.0),
                            overflow: Overflow::clip(),
                            ..default()
                        })
                        .with_children(|l| {
                            if let Some(h) = icon {
                                spawn_bsa_image(l, h, Val::Px(26.0), Val::Px(26.0), Color::WHITE);
                            }
                            l.spawn(body_text(
                                &q.title,
                                14.0,
                                if q.is_active { REM_EQUIPPED_BAR } else { REM_INK_DARK },
                            ));
                        });
                        let status = if q.failed {
                            "Failed"
                        } else if q.completed {
                            "Done"
                        } else {
                            "Active"
                        };
                        r.spawn(body_text(status, 12.0, REM_INK_MUTED));
                    })
                    .observe(super::on_quest_row_click);
                }

                if let Some(q) = filtered.get(clamped_sel) {
                    list.spawn((
                        Node {
                            width: Val::Percent(100.0),
                            flex_grow: 1.0,
                            min_height: Val::Px(0.0),
                            margin: UiRect::top(Val::Px(6.0)),
                            padding: UiRect::all(Val::Px(10.0)),
                            border: UiRect::all(Val::Px(1.0)),
                            flex_direction: FlexDirection::Column,
                            row_gap: Val::Px(4.0),
                            overflow: Overflow::clip(),
                            ..default()
                        },
                        BorderColor::all(REM_RULE_LIGHT),
                        BackgroundColor(REM_CARD_SOFT),
                    ))
                    .with_children(|det| {
                        det.spawn(body_text(&q.title, 13.5, REM_INK_DARK));
                        if q.history.is_empty() {
                            det.spawn(body_text(&q.log_text, 12.0, REM_INK_BODY));
                        } else {
                            for (i, (st_num, text)) in q.history.iter().take(5).enumerate() {
                                if i > 0 {
                                    spawn_rem_rule(det);
                                }
                                det.spawn(body_text(
                                    format!("Stage {st_num}: {text}"),
                                    if i == 0 { 12.0 } else { 11.2 },
                                    if i == 0 { REM_INK_DARK } else { REM_INK_BODY },
                                ));
                            }
                        }
                    });
                }
            }
        });

        spawn_slim_scrollbar(body, bsa, data, images, formats, filtered.len(), visible, start);
    });
}

// =============================================================================
// Help & System Overlays (Top Nav Bar)
// =============================================================================

fn draw_help_overlay(
    page: &mut ChildSpawnerCommands,
    kit: &OblivionUiKit,
    _bsa: &mut OblivionBsaAssets,
    _data: Option<&GameData>,
    _images: &mut Assets<Image>,
    _formats: Option<&CompressedImageFormatSupport>,
) {
    page.spawn(Node {
        width: Val::Percent(100.0),
        flex_grow: 1.0,
        flex_direction: FlexDirection::Column,
        row_gap: Val::Px(8.0),
        padding: UiRect::all(Val::Px(22.0)),
        ..default()
    })
    .with_children(|col| {
        spawn_title(col, kit, "Controls & Shortcuts", 24.0, REM_INK_DARK);
        spawn_rem_rule(col);
        for (k, v) in [
            ("F1 / 1", "Character Stats"),
            ("F2 / I / 2", "Inventory"),
            ("F3 / M / 3", "Magic & Active Effects"),
            ("F4 / J / 4", "Map & Quests"),
            ("Q / E", "Cycle Category / Toggle Map"),
            ("W / S / Arrows", "Move Selection"),
            ("Enter / Space", "Equip / Use Selected Item"),
            ("X", "Drop Selected Item"),
            ("Tab / Esc", "Close Journal"),
        ] {
            spawn_simple_kv_row(col, k, v, REM_INK_DARK);
        }
    });
}

fn draw_system_overlay(
    page: &mut ChildSpawnerCommands,
    kit: &OblivionUiKit,
    _bsa: &mut OblivionBsaAssets,
    _data: Option<&GameData>,
    _images: &mut Assets<Image>,
    _formats: Option<&CompressedImageFormatSupport>,
) {
    let layout = assets::current_ui_layout();
    page.spawn(Node {
        width: Val::Percent(100.0),
        flex_grow: 1.0,
        flex_direction: FlexDirection::Column,
        row_gap: Val::Px(12.0),
        padding: UiRect::all(Val::Px(22.0)),
        ..default()
    })
    .with_children(|col| {
        spawn_title(col, kit, "Journal System", 24.0, REM_INK_DARK);
        spawn_rem_rule(col);
        spawn_simple_kv_row(col, "Active UI Layout", layout.label(), REM_INK_DARK);

        col.spawn((
            Node {
                padding: UiRect::axes(Val::Px(14.0), Val::Px(8.0)),
                border: UiRect::all(Val::Px(1.2)),
                border_radius: BorderRadius::all(Val::Px(2.0)),
                align_items: AlignItems::Center,
                justify_content: JustifyContent::Center,
                ..default()
            },
            BorderColor::all(REM_RULE_STRONG),
            BackgroundColor(REM_ROW_SELECTED_BG),
            RemToggleLayoutButton,
            Pickable::default(),
        ))
        .with_children(|b| {
            b.spawn(body_text(
                format!("Switch to {}", layout.toggle().label()),
                14.0,
                REM_INK_DARK,
            ));
        })
        .observe(on_toggle_layout_click);

        col.spawn((
            Node {
                padding: UiRect::axes(Val::Px(14.0), Val::Px(8.0)),
                border: UiRect::all(Val::Px(1.2)),
                border_radius: BorderRadius::all(Val::Px(2.0)),
                align_items: AlignItems::Center,
                justify_content: JustifyContent::Center,
                ..default()
            },
            BorderColor::all(REM_RULE_LIGHT),
            BackgroundColor(REM_CARD_SOFT),
            RemBackButton,
            Pickable::default(),
        ))
        .with_children(|b| {
            b.spawn(body_text("Return to Game [Tab / Esc]", 13.5, REM_INK_BODY));
        })
        .observe(on_back_click);
    });
}

// =============================================================================
// Marker Components & Local Pointer Observers
// =============================================================================

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RemNavTarget {
    Stats,
    Inventory,
    Magic,
    Map,
    Quests,
    Help,
    System,
}

impl RemNavTarget {
    const fn journal_tab(self) -> Option<OblivionTab> {
        match self {
            Self::Stats => Some(OblivionTab::Stats),
            Self::Inventory => Some(OblivionTab::Inventory),
            Self::Magic => Some(OblivionTab::Magic),
            Self::Map | Self::Quests => Some(OblivionTab::JournalMap),
            Self::Help | Self::System => None,
        }
    }
}

#[derive(Component, Clone, Copy, Debug)]
struct RemNavButton(RemNavTarget);

#[derive(Component, Clone, Copy, Debug)]
struct RemCharSubTabButton(CharSubTab);

#[derive(Component, Clone, Copy, Debug)]
struct RemSortButton(InvSortCol);

#[derive(Component, Clone, Copy, Debug)]
struct RemDetailsToggleButton;

#[derive(Component, Clone, Copy, Debug)]
struct RemToggleLayoutButton;

#[derive(Component, Clone, Copy, Debug)]
struct RemBackButton;

fn on_rem_nav_click(
    click: On<PointerClick>,
    btns: Query<&RemNavButton>,
    mut state: ResMut<OblivionMenuState>,
) {
    let Ok(btn) = btns.get(click.entity) else {
        return;
    };
    match btn.0 {
        RemNavTarget::Stats => {
            TOP_OVERLAY.store(TopOverlay::None as u8, Ordering::Relaxed);
            state.set_tab(OblivionTab::Stats);
            state.bump();
        }
        RemNavTarget::Inventory => {
            TOP_OVERLAY.store(TopOverlay::None as u8, Ordering::Relaxed);
            state.set_tab(OblivionTab::Inventory);
            state.bump();
        }
        RemNavTarget::Magic => {
            TOP_OVERLAY.store(TopOverlay::None as u8, Ordering::Relaxed);
            state.set_tab(OblivionTab::Magic);
            state.bump();
        }
        RemNavTarget::Map => {
            TOP_OVERLAY.store(TopOverlay::None as u8, Ordering::Relaxed);
            JOURNAL_FOCUS.store(JournalFocus::Map as u8, Ordering::Relaxed);
            state.set_tab(OblivionTab::JournalMap);
            state.bump();
        }
        RemNavTarget::Quests => {
            TOP_OVERLAY.store(TopOverlay::None as u8, Ordering::Relaxed);
            JOURNAL_FOCUS.store(JournalFocus::Quests as u8, Ordering::Relaxed);
            state.set_tab(OblivionTab::JournalMap);
            state.bump();
        }
        RemNavTarget::Help => {
            let next = if current_overlay(state.tab) == TopOverlay::Help {
                TopOverlay::None
            } else {
                TopOverlay::Help
            };
            TOP_OVERLAY.store(next as u8, Ordering::Relaxed);
            OVERLAY_TAB_STAMP.store(state.tab.index() as u8, Ordering::Relaxed);
            state.bump();
        }
        RemNavTarget::System => {
            let next = if current_overlay(state.tab) == TopOverlay::System {
                TopOverlay::None
            } else {
                TopOverlay::System
            };
            TOP_OVERLAY.store(next as u8, Ordering::Relaxed);
            OVERLAY_TAB_STAMP.store(state.tab.index() as u8, Ordering::Relaxed);
            state.bump();
        }
    }
}

fn on_char_subtab_click(
    click: On<PointerClick>,
    btns: Query<&RemCharSubTabButton>,
    mut state: ResMut<OblivionMenuState>,
) {
    if let Ok(b) = btns.get(click.entity) {
        CHAR_SUBTAB.store(b.0 as u8, Ordering::Relaxed);
        state.bump();
    }
}

fn on_sort_click(
    click: On<PointerClick>,
    btns: Query<&RemSortButton>,
    mut state: ResMut<OblivionMenuState>,
) {
    let Ok(b) = btns.get(click.entity) else {
        return;
    };
    let cur = InvSortCol::from_u8(INV_SORT_COL.load(Ordering::Relaxed));
    if cur == b.0 {
        let asc = INV_SORT_ASC.load(Ordering::Relaxed);
        INV_SORT_ASC.store(!asc, Ordering::Relaxed);
    } else {
        INV_SORT_COL.store(b.0 as u8, Ordering::Relaxed);
        INV_SORT_ASC.store(b.0 == InvSortCol::Name, Ordering::Relaxed);
    }
    state.inv_selected = 0;
    state.bump();
}

fn on_details_toggle_click(
    _click: On<PointerClick>,
    mut state: ResMut<OblivionMenuState>,
) {
    let cur = DETAILS_EXPANDED.load(Ordering::Relaxed);
    DETAILS_EXPANDED.store(!cur, Ordering::Relaxed);
    state.bump();
}

fn on_toggle_layout_click(
    _click: On<PointerClick>,
    mut state: ResMut<OblivionMenuState>,
) {
    let next = assets::current_ui_layout().toggle();
    assets::set_ui_layout(next);
    if next == OblivionUiLayout::Classic {
        TOP_OVERLAY.store(TopOverlay::None as u8, Ordering::Relaxed);
    }
    state.bump();
}

fn on_back_click(_click: On<PointerClick>, mut menu_out: MessageWriter<MenuInput>) {
    TOP_OVERLAY.store(TopOverlay::None as u8, Ordering::Relaxed);
    menu_out.write(MenuInput(Command::Close));
}

// =============================================================================
// Unit Tests
// =============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commas_and_septims_format_correctly() {
        assert_eq!(format_commas(0), "0");
        assert_eq!(format_commas(42), "42");
        assert_eq!(format_commas(5456), "5,456");
        assert_eq!(format_commas(1_234_567), "1,234,567");
        assert_eq!(format_septims(0), "0 septims");
        assert_eq!(format_septims(1), "1 septim");
        assert_eq!(format_septims(5456), "5,456 septims");
    }

    #[test]
    fn default_footer_hp_matches_stats_fallback() {
        let f = RemFooterMetrics::default();
        assert_eq!(f.health, 80.0);
        assert_eq!(f.max_health, 80.0);
    }

    #[test]
    fn world_map_selects_shivering_isles_when_in_realm() {
        assert_eq!(world_map_dds_path("Imperial City"), paths::MAP_CYRODIIL);
        assert_eq!(world_map_dds_path("New Sheoth"), paths::MAP_SHIVERING_ISLES);
        assert_eq!(world_map_dds_path("Bliss"), paths::MAP_SHIVERING_ISLES);
    }

    #[test]
    fn inventory_sort_orders_by_value_and_name() {
        let mut rows = vec![
            RemInvRow {
                id: FormId(1),
                name: "Rusty Iron Cuirass".to_string(),
                count: 1,
                kind: Some(ItemKind::Armor),
                equipped: false,
                weight: 30.0,
                value: 40,
                damage: None,
                armor_rating: Some(5.0),
                condition: Some(0.76),
                icon_raw: None,
                charges: None,
                effects: None,
            },
            RemInvRow {
                id: FormId(2),
                name: "Amber Cuirass".to_string(),
                count: 1,
                kind: Some(ItemKind::Armor),
                equipped: true,
                weight: 45.0,
                value: 940,
                damage: None,
                armor_rating: Some(12.0),
                condition: Some(0.95),
                icon_raw: None,
                charges: None,
                effects: None,
            },
        ];
        sort_inv_rows(&mut rows, InvSortCol::Name, true);
        assert_eq!(rows[0].name, "Amber Cuirass");
        sort_inv_rows(&mut rows, InvSortCol::Value, true);
        assert_eq!(rows[0].name, "Rusty Iron Cuirass");
        sort_inv_rows(&mut rows, InvSortCol::Value, false);
        assert_eq!(rows[0].name, "Amber Cuirass");
    }
}
