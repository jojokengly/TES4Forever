//! Oblivion Map & Quest Journal tab:
//! - Legacy [`draw`] / [`draw_journal_map`] preserved for backwards compatibility.
//! - Real-BSA [`draw_journal_map_bsa`] matching authentic TES IV: Oblivion double-wide
//!   unfolded parchment book (`ref_18.jpg` World Map, `ref_19.jpg` Active Quest):
//!   - `MAP_MAIN_PAGE` + `MAP_LOCAL_PAGE` + `MAIN_TOP_CLIP` + `MAP_BORDER_*`
//!   - 5 real bottom icon tabs (`Local Map`, `World Map`, `Active Quest`, `Current Quests`,
//!     `Completed Quests`) with crimson arrow markers on the active tab
//!   - Real World Map DDS (`MAP_CYRODIIL` 2048×2048 or `MAP_SHIVERING_ISLES` 1024×1024)
//!     and Local Map paper (`MAP_LOCAL_PAPER`)
//!   - Real discovered & undiscovered map marker DDS icons (`map_marker_icon_path`),
//!     player arrow (`MAP_PLAYER_ARROW`), and quest target flags (`MAP_FLAG_RED` /
//!     `MAP_FLAG_GREEN`)
//!   - Map-click Fast Travel via [`FastTravelPinButton`] + [`on_fast_travel_pin_click`]
//!   - Real quest icon DDS (`quest_fallback_icon_path`) beside the Active Quest banner
//!   - Tamrielic Calendar formatting (`format_tamrielic_date`)
//!   - Wave 4 `L2` fix filtering out silent background/dialogue quests from `Current`

use super::assets::{
    format_tamrielic_date, map_marker_icon_path_for_tnam, paths, quest_fallback_icon_path,
    OblivionBsaAssets,
};
use super::style::{
    body_text, spawn_badge, spawn_card, spawn_rule, spawn_title, OblivionUiKit, BADGE_TEXT,
    BORDER_BRONZE, BORDER_WOOD, CRIMSON, FATIGUE_GREEN, GOLD_ACCENT, INK_BODY, INK_DARK,
    INK_MUTED, MAGICKA_BLUE, MAP_GRID, PAGE_EDGE, PAGE_FILL_INNER, PAGE_FOLD, PAGE_HIGHLIGHT,
    ROW_ALT, ROW_SELECTED,
};
use super::submenus::{spawn_bsa_bg_or_load, spawn_bsa_img_or_load};
use super::OblivionMenuState;
use bevy::prelude::*;
use fnv_sim::FormId;
use std::sync::atomic::{AtomicU8, Ordering};

/// Quest ledger filter sub-tabs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum QuestFilter {
    #[default]
    Active,
    Current,
    Completed,
}

impl QuestFilter {
    pub const ALL: [QuestFilter; 3] = [Self::Active, Self::Current, Self::Completed];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Active => "Active",
            Self::Current => "Current",
            Self::Completed => "Completed",
        }
    }

    pub const fn index(self) -> usize {
        self as usize
    }

    pub fn step(self, delta: i32) -> Self {
        let idx = (self.index() as i32 + delta).rem_euclid(Self::ALL.len() as i32) as usize;
        Self::ALL[idx]
    }
}

/// Toggle between Cyrodiil World Map and local interior/exterior parchment map.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum MapMode {
    #[default]
    World,
    Local,
}

impl MapMode {
    pub const fn label(self) -> &'static str {
        match self {
            Self::World => "World Map",
            Self::Local => "Local Map",
        }
    }

    pub fn toggle(self) -> Self {
        match self {
            Self::World => Self::Local,
            Self::Local => Self::World,
        }
    }
}

/// The 5 authentic Oblivion bottom icon tabs in the Map & Quest Journal (`ref_18`, `ref_19`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum JournalSubTab {
    LocalMap,
    #[default]
    WorldMap,
    ActiveQuest,
    CurrentQuests,
    CompletedQuests,
}

impl JournalSubTab {
    pub const ALL: [JournalSubTab; 5] = [
        Self::LocalMap,
        Self::WorldMap,
        Self::ActiveQuest,
        Self::CurrentQuests,
        Self::CompletedQuests,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::LocalMap => "Local Map",
            Self::WorldMap => "World Map",
            Self::ActiveQuest => "Active Quest",
            Self::CurrentQuests => "Current Quests",
            Self::CompletedQuests => "Completed Quests",
        }
    }

    pub const fn icon_path(self) -> &'static str {
        match self {
            Self::LocalMap => paths::MAP_TAB_LOCAL,
            Self::WorldMap => paths::MAP_TAB_WORLD,
            Self::ActiveQuest => paths::MAP_TAB_ACTIVE_Q,
            Self::CurrentQuests => paths::MAP_TAB_CURRENT_Q,
            Self::CompletedQuests => paths::MAP_TAB_ALL_Q,
        }
    }

    pub const fn is_map(self) -> bool {
        matches!(self, Self::LocalMap | Self::WorldMap)
    }

    pub const fn to_u8(self) -> u8 {
        match self {
            Self::LocalMap => 0,
            Self::WorldMap => 1,
            Self::ActiveQuest => 2,
            Self::CurrentQuests => 3,
            Self::CompletedQuests => 4,
        }
    }

    pub const fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::LocalMap,
            1 => Self::WorldMap,
            2 => Self::ActiveQuest,
            3 => Self::CurrentQuests,
            4 => Self::CompletedQuests,
            _ => Self::WorldMap,
        }
    }
}

static JOURNAL_SUB_TAB_ATOMIC: AtomicU8 = AtomicU8::new(1); // default WorldMap

/// Read the active 5-tab Journal/Map view.
pub fn current_journal_sub_tab() -> JournalSubTab {
    JournalSubTab::from_u8(JOURNAL_SUB_TAB_ATOMIC.load(Ordering::Relaxed))
}

/// Set the active 5-tab Journal/Map view.
pub fn set_journal_sub_tab(tab: JournalSubTab) {
    JOURNAL_SUB_TAB_ATOMIC.store(tab.to_u8(), Ordering::Relaxed);
}

/// One quest row in the Oblivion journal ledger.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuestRow {
    pub id: FormId,
    pub title: String,
    pub stage: i32,
    pub log_text: String,
    /// Full chronological stage log history (`(stage, text)`), newest-first.
    pub history: Vec<(i32, String)>,
    pub is_active: bool,
    pub completed: bool,
    pub failed: bool,
}

/// One map marker plotted inside the cartography frame.
#[derive(Clone, Debug, PartialEq)]
pub struct MapMarkerPin {
    pub name: String,
    /// TES4 `REFR.TNAM` marker type byte (`1=Camp..11=Oblivion Gate`).
    pub kind: u8,
    /// Normalized `(x, y)` coordinates in `[0.0, 1.0]` inside the parchment map canvas.
    pub u: f32,
    pub v: f32,
    pub discovered: bool,
}

/// One real cell teleport door plotted on the Local Map parchment.
#[derive(Clone, Debug, PartialEq)]
pub struct LocalDoorPin {
    pub name: String,
    pub u: f32,
    pub v: f32,
    pub outside: bool,
}

/// Cached raycasted cell floorplan / local terrain outline for Oblivion's Local Map.
#[derive(Resource, Default)]
pub struct OblivionLocalMapCache {
    outline: Option<nvf_play::pipboy::data::outline::Outline>,
    lands: std::collections::HashMap<(i32, i32), Option<fnv_world::land_surface::Surface>>,
    pub image: Option<Handle<Image>>,
    pub origin: [f32; 2],
    pub span: [f32; 2],
    pub revision: u64,
}

impl OblivionLocalMapCache {
    /// Advance raycasting for the player's current cell/exterior local map outline and
    /// return `true` when a newly finished floorplan texture is ready.
    pub fn advance(
        &mut self,
        location: Option<&nvf_play::Location>,
        player: Option<&nvf_play::player::Player>,
        phys: Option<&mut nvf_play::phys::PhysState>,
        play: Option<&nvf_play::PlayWorld>,
        images: &mut Assets<Image>,
    ) -> bool {
        use nvf_play::pipboy::data::outline::{Outline, INTERIOR_SCALE};
        let (Some(loc), Some(p)) = (location, player) else {
            return false;
        };
        let window = Vec2::new(256.0, 176.0);
        let scale = if loc.interior.is_some() {
            INTERIOR_SCALE
        } else {
            24.0
        };
        let key = Outline::key_for(
            loc.interior,
            loc.world,
            [p.feet[0], p.feet[1]],
            p.feet[2],
            window,
            scale,
        );
        if self.outline.as_ref().is_none_or(|o| o.key != key) {
            self.lands.clear();
            let o = Outline::new(
                loc.interior,
                loc.world,
                [p.feet[0], p.feet[1]],
                p.feet[2],
                window,
                scale,
            );
            self.origin = o.origin;
            self.span = [o.size[0] as f32 * o.step, o.size[1] as f32 * o.step];
            self.outline = Some(o);
            self.image = None;
        }
        let Some(o) = self.outline.as_mut() else {
            return false;
        };
        if o.done() {
            if self.image.is_none() {
                self.image = Some(images.add(o.picture()));
                self.revision = self.revision.wrapping_add(1);
                return true;
            }
            return false;
        }
        let Some(phys) = phys else {
            return false;
        };
        let world_id = loc.world;
        let interior = loc.interior.is_some();
        let grid = play
            .filter(|_| !interior)
            .and_then(|pw| pw.0.index.worldspaces.get(&world_id))
            .map(|ws| &ws.grid);
        let lands = &mut self.lands;
        let mut ground = |x: f32, y: f32| -> Option<f32> {
            let (pw, grid) = (play?, grid?);
            let cell_sz = nvf_play::pipboy::data::model::CELL;
            let g = ((x / cell_sz).floor() as i32, (y / cell_sz).floor() as i32);
            let surface = lands.entry(g).or_insert_with(|| {
                let ids = fnv_world::land_surface::land_ids(g, |n| {
                    grid.get(&n)
                        .and_then(|c| pw.0.index.cells.get(c))
                        .and_then(|c| c.land)
                });
                fnv_world::land_surface::load_surface(
                    pw.0.lo,
                    pw.0.schema,
                    &ids,
                    nvf_play::smooth_terrain::spec(),
                )
            });
            surface
                .as_ref()?
                .height_at(x - g.0 as f32 * cell_sz, y - g.1 as f32 * cell_sz)
        };
        let player_key = phys.player.as_ref().map(|c| c.key());
        let q = phys.world.queries_no_hitvol();
        let filter = nvf_play::pipboy::data::outline_filter(player_key);
        let started = std::time::Instant::now();
        let budget = std::time::Duration::from_millis(12);
        let mut stepped = false;
        while !o.done() && started.elapsed() < budget {
            nvf_play::pipboy::data::advance_outline_batch(o, 512, &q, &filter, &mut ground);
            stepped = true;
        }
        // D09: Publish the progressive floorplan texture immediately once rays have been
        // cast (and update on completion) so interior Local Maps render real non-empty
        // tiles (`tiles > 0`) on the very first open frame instead of staying blank.
        if o.done() || (stepped && self.image.is_none()) {
            self.image = Some(images.add(o.picture()));
            self.origin = o.origin;
            self.span = [o.size[0] as f32 * o.step, o.size[1] as f32 * o.step];
            self.revision = self.revision.wrapping_add(1);
            return true;
        }
        false
    }

    /// Number of rasterized local-map floorplan tiles ready for display (`D09`).
    pub fn tile_count(&self) -> usize {
        if self.image.is_none() {
            return 0;
        }
        self.outline
            .as_ref()
            .map_or(1, |o| ((o.size[0] / 64).max(1) * (o.size[1] / 64).max(1)).max(1))
    }

    /// Project a world `(x, y)` coordinate into `[0..1, 0..1]` over the current local outline.
    pub fn project_uv(&self, x: f32, y: f32) -> Option<[f32; 2]> {
        if self.span[0] <= 1.0 || self.span[1] <= 1.0 {
            return None;
        }
        let u = (x - self.origin[0]) / self.span[0];
        let v = (self.origin[1] - y) / self.span[1];
        (u.is_finite() && v.is_finite()).then_some([u, v])
    }
}

/// Snapshot of quests, location, and map markers.
#[derive(Clone, Debug)]
pub struct JournalMapSnapshot {
    pub quests: Vec<QuestRow>,
    pub location_name: String,
    pub player_coords: [f32; 3],
    pub in_interior: bool,
    pub date_time: String,
    pub markers: Vec<MapMarkerPin>,
    /// True when the player is currently inside the Shivering Isles worldspace.
    pub is_shivering_isles: bool,
    /// Normalized player position `(u, v)` in `[0.0, 1.0]` on the active map texture.
    pub player_u: f32,
    pub player_v: f32,
    /// Parallel `REFR` FormIDs for [`Self::markers`] to enable live map-click fast travel.
    pub marker_forms: Vec<Option<u32>>,
    /// Evaluated active-quest target references from `DataState::marked_targets()`
    /// (avoids matching map pins by display name).
    pub quest_target_refs: std::collections::BTreeSet<u32>,
    /// Real teleport doors in the current cell / local area for the Local Map.
    pub local_doors: Vec<LocalDoorPin>,
    /// Real raycasted cell floorplan / terrain outline image for the Local Map.
    pub local_outline: Option<Handle<Image>>,
    /// Normalized player position `(u, v)` inside the Local Map outline canvas.
    pub local_player_u: f32,
    pub local_player_v: f32,
}

impl Default for JournalMapSnapshot {
    fn default() -> Self {
        Self {
            quests: Vec::new(),
            location_name: "Cyrodiil".to_string(),
            player_coords: [0.0; 3],
            in_interior: false,
            date_time: "Last Seed 27, 3E433 12:00 pm".to_string(),
            markers: Vec::new(),
            is_shivering_isles: false,
            player_u: 0.5,
            player_v: 0.5,
            marker_forms: Vec::new(),
            quest_target_refs: std::collections::BTreeSet::new(),
            local_doors: Vec::new(),
            local_outline: None,
            local_player_u: 0.5,
            local_player_v: 0.5,
        }
    }
}

impl JournalMapSnapshot {
    /// Filter quests by journal ledger category.
    ///
    /// Wave 4 `L2` fix: `Current` keeps only player-facing quests with real journal text
    /// or a positive stage, eliminating silent background/dialogue quests.
    pub fn filtered_quests(&self, filter: QuestFilter) -> Vec<&QuestRow> {
        self.quests
            .iter()
            .filter(|q| match filter {
                QuestFilter::Active => q.is_active && !q.completed && !q.failed,
                QuestFilter::Current => {
                    !q.completed
                        && !q.failed
                        && (!q.log_text.trim().is_empty() || q.stage > 0)
                }
                QuestFilter::Completed => q.completed || q.failed,
            })
            .collect()
    }
}

fn is_shivering_isles_name(s: &str) -> bool {
    let low = s.to_ascii_lowercase();
    low.contains("shivering")
        || low.contains("seworld")
        || low.contains("dementia")
        || low.contains("mania")
        || low.contains("new sheoth")
        || low.contains("crucible")
        || low.contains("bliss")
        || low.contains("passwall")
}

/// Shared aspect-preserving crop transform for the World Map canvas, player arrow,
/// marker pins, and click hit-testing (`T113 P1 R18/R28`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WorldMapCrop {
    pub zoom_span: f32,
    pub crop_u0: f32,
    pub crop_v0: f32,
    pub content_v: f32,
}

impl WorldMapCrop {
    pub fn for_map(player_u: f32, player_v: f32, is_cyrodiil: bool) -> Self {
        Self::with_view(player_u, player_v, is_cyrodiil, 1.0, [0.0, 0.0])
    }

    pub fn with_view(
        player_u: f32,
        player_v: f32,
        is_cyrodiil: bool,
        zoom: f32,
        pan: [f32; 2],
    ) -> Self {
        let base_span: f32 = if is_cyrodiil { 0.26 } else { 1.0 };
        let z = if zoom.is_finite() && zoom > 0.0 {
            zoom.clamp(0.26, 4.0)
        } else {
            1.0
        };
        let zoom_span = (base_span / z).clamp(0.08, 1.0);
        let max_off = (1.0 - zoom_span).max(0.0);
        let crop_u0 = if is_cyrodiil || zoom_span < 0.999 {
            (player_u + pan[0] - zoom_span * 0.5).clamp(0.0, max_off)
        } else {
            0.0
        };
        let crop_v0 = if is_cyrodiil || zoom_span < 0.999 {
            (player_v + pan[1] - zoom_span * 0.5).clamp(0.0, max_off)
        } else {
            0.0
        };
        Self {
            zoom_span,
            crop_u0,
            crop_v0,
            content_v: if is_cyrodiil { CYRODIIL_CONTENT_V } else { 1.0 },
        }
    }

    pub fn remap(&self, u: f32, v: f32) -> (f32, f32) {
        (
            (u - self.crop_u0) / self.zoom_span,
            (v - self.crop_v0) / self.zoom_span,
        )
    }

    pub fn bg_rect_pct(&self) -> (f32, f32, f32, f32) {
        let w = 100.0 / self.zoom_span;
        let h = (100.0 / self.content_v) / self.zoom_span;
        let left = -self.crop_u0 * w;
        let top = -self.crop_v0 * (100.0 / self.zoom_span);
        (left, top, w, h)
    }
}

/// Shared pan/zoom viewport transform for the Oblivion Local Map (Classic & Remastered, `B35`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LocalMapCrop {
    pub zoom_span: f32,
    pub crop_u0: f32,
    pub crop_v0: f32,
}

impl LocalMapCrop {
    pub fn with_view(player_u: f32, player_v: f32, zoom: f32, pan: [f32; 2]) -> Self {
        let z = if zoom.is_finite() && zoom > 0.0 {
            zoom.clamp(0.6, 4.0)
        } else {
            1.0
        };
        let zoom_span = (1.0 / z).clamp(0.25, 1.0);
        let max_off = (1.0 - zoom_span).max(0.0);
        let crop_u0 = (player_u + pan[0] - zoom_span * 0.5).clamp(0.0, max_off);
        let crop_v0 = (player_v + pan[1] - zoom_span * 0.5).clamp(0.0, max_off);
        Self {
            zoom_span,
            crop_u0,
            crop_v0,
        }
    }

    pub fn remap(&self, u: f32, v: f32) -> (f32, f32) {
        (
            (u - self.crop_u0) / self.zoom_span,
            (v - self.crop_v0) / self.zoom_span,
        )
    }

    pub fn bg_rect_pct(&self) -> (f32, f32, f32, f32) {
        let w = 100.0 / self.zoom_span;
        let left = -self.crop_u0 * w;
        let top = -self.crop_v0 * w;
        (left, top, w, w)
    }
}

/// Calibrated Oblivion fast-travel speed (`units/sec` in real-time equivalent at `TimeScale 30`)
/// matching live 2006 `T241` capture (`17,640u -> +1.00h` at `TimeScale 30`).
pub const OBLIVION_FAST_TRAVEL_UNITS_PER_HOUR_AT_TS30: f64 = 17_640.0;

/// Observed 2006 Oblivion long-distance fast-travel clock cap at `TimeScale 30`
/// (`T261` Wave 12: both `83,664u` and `175,444u` routes elapsed `5.00h` while
/// `17,640u` elapsed `1.00h`). Scales proportionally with `time_scale / 30.0`.
pub const MAX_OBLIVION_FAST_TRAVEL_HOURS_AT_TS30: f64 = 5.0;

/// Computes canonical Oblivion `GameHour` advancement for fast travel over 3D Euclidean
/// distance `distance_3d` at `time_scale` (`B36`, calibrated to `T241`/`T261`:
/// `17,640u -> +1.00h` exact at `TimeScale 30`, capped at `5.00h` on long routes).
pub fn oblivion_fast_travel_hours(distance_3d: f32, time_scale: f64) -> f64 {
    if !distance_3d.is_finite()
        || distance_3d <= 0.0
        || !time_scale.is_finite()
        || time_scale <= 0.0
    {
        return 0.0;
    }
    let scale = time_scale / 30.0;
    let raw_hours = (f64::from(distance_3d) / OBLIVION_FAST_TRAVEL_UNITS_PER_HOUR_AT_TS30) * scale;
    raw_hours.min(MAX_OBLIVION_FAST_TRAVEL_HOURS_AT_TS30 * scale)
}

/// Apply a clamped zoom factor to either the Local Map (`0.6..=4.0`) or World Map (`0.26..=4.0`).
pub fn apply_map_zoom_step(state: &mut OblivionMenuState, is_local: bool, factor: f32) -> bool {
    if !factor.is_finite() || factor <= 0.0 {
        return false;
    }
    if is_local {
        let next = (state.local_map_zoom * factor).clamp(0.6, 4.0);
        if (next - state.local_map_zoom).abs() > 1e-4 {
            state.local_map_zoom = next;
            return true;
        }
    } else {
        let next = (state.world_map_zoom * factor).clamp(0.26, 4.0);
        if (next - state.world_map_zoom).abs() > 1e-4 {
            state.world_map_zoom = next;
            return true;
        }
    }
    false
}

/// Apply a pixel drag delta to the Local Map or World Map pan offsets using exact
/// viewport dimensions for `1:1` cursor tracking, clamped cleanly to valid map bounds (`B35`).
pub fn apply_map_pan_delta_in_viewport(
    state: &mut OblivionMenuState,
    is_local: bool,
    delta_x: f32,
    delta_y: f32,
    viewport_w: f32,
    viewport_h: f32,
) -> bool {
    if !delta_x.is_finite() || !delta_y.is_finite() {
        return false;
    }
    let vw = if viewport_w.is_finite() && viewport_w >= 120.0 {
        viewport_w
    } else if is_local {
        640.0
    } else {
        960.0
    };
    let vh = if viewport_h.is_finite() && viewport_h >= 120.0 {
        viewport_h
    } else {
        480.0
    };
    let (prev, next) = if is_local {
        let span = (1.0 / state.local_map_zoom.clamp(0.6, 4.0)).clamp(0.25, 1.0);
        let max_pan = ((1.0 - span) * 0.5 + 0.25).clamp(0.15, 0.5);
        let prev = state.local_map_pan;
        let nx = (prev[0] - delta_x * (span / vw)).clamp(-max_pan, max_pan);
        let ny = (prev[1] - delta_y * (span / vh)).clamp(-max_pan, max_pan);
        state.local_map_pan = [nx, ny];
        (prev, [nx, ny])
    } else {
        let span = (0.26 / state.world_map_zoom.clamp(0.26, 4.0)).clamp(0.08, 1.0);
        let max_pan = ((1.0 - span) * 0.5 + 0.35).clamp(0.2, 0.6);
        let prev = state.world_map_pan;
        let nx = (prev[0] - delta_x * (span / vw)).clamp(-max_pan, max_pan);
        let ny = (prev[1] - delta_y * (span / vh)).clamp(-max_pan, max_pan);
        state.world_map_pan = [nx, ny];
        (prev, [nx, ny])
    };
    (next[0] - prev[0]).abs() > 1e-5 || (next[1] - prev[1]).abs() > 1e-5
}

/// Apply a pixel drag delta to the Local Map or World Map pan offsets, clamped cleanly to
/// valid viewport bounds (`B35`).
pub fn apply_map_pan_delta(
    state: &mut OblivionMenuState,
    is_local: bool,
    delta_x: f32,
    delta_y: f32,
) -> bool {
    let (vw, vh) = if is_local { (640.0, 480.0) } else { (960.0, 480.0) };
    apply_map_pan_delta_in_viewport(state, is_local, delta_x, delta_y, vw, vh)
}

/// Reset zoom and pan for the active map view.
pub fn reset_map_view(state: &mut OblivionMenuState, is_local: bool) -> bool {
    if is_local {
        let changed = (state.local_map_zoom - 1.0).abs() > 1e-4
            || state.local_map_pan[0].abs() > 1e-4
            || state.local_map_pan[1].abs() > 1e-4;
        state.local_map_zoom = 1.0;
        state.local_map_pan = [0.0, 0.0];
        changed
    } else {
        let changed = (state.world_map_zoom - 1.0).abs() > 1e-4
            || state.world_map_pan[0].abs() > 1e-4
            || state.world_map_pan[1].abs() > 1e-4;
        state.world_map_zoom = 1.0;
        state.world_map_pan = [0.0, 0.0];
        changed
    }
}

/// Check whether a marker name matches the active quest title/log for a quest target flag.
fn marker_matches_quest(marker_name: &str, active_quest: Option<&QuestRow>) -> bool {
    let Some(q) = active_quest else { return false };
    let m = marker_name.trim().to_ascii_lowercase();
    if m.len() < 4 {
        return false;
    }
    let title = q.title.to_ascii_lowercase();
    let log = q.log_text.to_ascii_lowercase();
    title.contains(&m) || log.contains(&m)
}

/// Measured fraction of `cyrodiil_resized.dds` occupied by the drawn province map
/// (the bottom ~18.2% is solid-black unused padding). [observed: 05-classic-world-map.png]
pub const CYRODIIL_CONTENT_V: f32 = 0.818;

/// Project a TES4 worldspace coordinate onto the cropped Oblivion map canvas `[0..1, 0..1]`
/// without FNV's `51/64` `MAP_SPAN` shrink. For Cyrodiil (`cyrodiil_resized.dds`), rescales
/// `v` by [`CYRODIIL_CONTENT_V`] so markers align with the cropped province artwork.
pub(crate) fn oblivion_map_uv(
    wm: &nvf_play::pipboy::data::model::WorldMap,
    x: f32,
    y: f32,
    is_shivering_isles: bool,
) -> [f32; 2] {
    let [tx, ty] = wm.transform.apply(x, y);
    let across = (wm.se[0] - wm.nw[0] + 1).max(1) as f32;
    let down = (wm.nw[1] - wm.se[1] + 1).max(1) as f32;
    let raw_u = (tx / nvf_play::pipboy::data::model::CELL - wm.nw[0] as f32) / across;
    let raw_v = ((wm.nw[1] + 1) as f32 - ty / nvf_play::pipboy::data::model::CELL) / down;
    let v_scale = if is_shivering_isles {
        1.0
    } else {
        CYRODIIL_CONTENT_V
    };
    [raw_u, raw_v / v_scale]
}

/// Priority bucket for map marker display so major cities & settlements are never
/// crowded out by nearby caves when capping the overlay to 64 pins.
fn marker_priority(name: &str, discovered: bool) -> u8 {
    let low = name.to_ascii_lowercase();
    let is_city = [
        "imperial city",
        "anvil",
        "bravil",
        "bruma",
        "cheydinhal",
        "chorrol",
        "kvatch",
        "leyawiin",
        "skingrad",
        "new sheoth",
        "crucible",
        "bliss",
    ]
    .iter()
    .any(|c| low.contains(c));
    if is_city {
        0
    } else if discovered {
        1
    } else if low.contains("priory")
        || low.contains("chapel")
        || low.contains("shrine")
        || low.contains("inn")
        || low.contains("abbey")
    {
        2
    } else {
        3
    }
}

/// Read live quests, current cell/region name, player position, Tamrielic date,
/// Shivering Isles worldspace detection, discovered + undiscovered map markers, and
/// real Local Map cell floorplan + doors.
#[allow(clippy::too_many_arguments)]
pub fn read_snapshot(
    script: Option<&nvf_play::script::ScriptState>,
    sim: Option<&nvf_play::sim::SimState>,
    play: Option<&nvf_play::PlayWorld>,
    location: Option<&nvf_play::Location>,
    player: Option<&nvf_play::player::Player>,
    data_state: Option<&nvf_play::pipboy::data::DataState>,
    active_quest_override: Option<FormId>,
) -> JournalMapSnapshot {
    read_snapshot_with_local(
        script,
        sim,
        play,
        location,
        player,
        data_state,
        active_quest_override,
        None,
    )
}

/// Same as [`read_snapshot`], additionally embedding the cached raycasted Local Map outline.
#[allow(clippy::too_many_arguments)]
pub fn read_snapshot_with_local(
    script: Option<&nvf_play::script::ScriptState>,
    sim: Option<&nvf_play::sim::SimState>,
    play: Option<&nvf_play::PlayWorld>,
    location: Option<&nvf_play::Location>,
    player: Option<&nvf_play::player::Player>,
    data_state: Option<&nvf_play::pipboy::data::DataState>,
    active_quest_override: Option<FormId>,
    local_cache: Option<&OblivionLocalMapCache>,
) -> JournalMapSnapshot {
    let mut snap = JournalMapSnapshot::default();

    if let Some(p) = player {
        snap.player_coords = p.feet;
    }
    if let Some(loc) = location {
        snap.in_interior = loc.interior.is_some();
        if let Some(pw) = play {
            let name = nvf_play::pipboy::data::place_name(&pw.0, *loc, snap.player_coords);
            if !name.trim().is_empty() {
                snap.location_name = name;
            }
            // Check worldspace EDID / FULL for Shivering Isles.
            if let Some((pi, rec)) = fnv_world::fields::winner(pw.0.lo, loc.world) {
                if let Ok(fields) = fnv_world::fields::Fields::new(rec, pi, pw.0.schema) {
                    for sig in [b"EDID", b"FULL"] {
                        if let Some(sub) = fields.raw(sig) {
                            let txt = fnv_util::text::decode_z(&sub.data);
                            if is_shivering_isles_name(&txt) {
                                snap.is_shivering_isles = true;
                                break;
                            }
                        }
                    }
                }
            }
        }
        if is_shivering_isles_name(&snap.location_name) {
            snap.is_shivering_isles = true;
        }
    }

    if let Some(ds) = data_state {
        for chk in ds.marked_targets() {
            snap.quest_target_refs.insert(chk.target.0);
        }
    }

    if let Some(sim_state) = sim {
        if let Ok(cal) = sim_state.world.calendar() {
            // `fnv_sim::clock::Calendar::month` is 0-based; `format_tamrielic_date` is 1-based.
            let year = cal.year as i32;
            let month1 = (cal.month as i32).max(0) as u32 + 1;
            let day1 = (cal.day as i32).max(1) as u32;
            snap.date_time = format_tamrielic_date(year, month1, day1, cal.hour);
        }
    }

    if let Some(rt) = script.and_then(|s| s.rt.as_ref()) {
        let g = &rt.game;
        let active_id = active_quest_override
            .or(g.ui.active_quest)
            .or_else(|| {
                data_state
                    .and_then(|ds| ds.active_quest(Some(g)))
                    .map(FormId)
            });

        for (&qid, qstate) in &g.quests {
            if !qstate.running
                && !qstate.completed
                && !qstate.failed
                && qstate.stages_done.is_empty()
            {
                continue;
            }
            let Some(def) = g.data.quests.get(&qid) else {
                continue;
            };
            let title = def
                .name
                .clone()
                .filter(|n| !n.trim().is_empty())
                .or_else(|| def.edid.clone())
                .unwrap_or_else(|| format!("Quest {:08X}", qid.0));
            let stage = qstate.stage();
            // Prefer authoritative ordered journal history recorded by `set_stage`
            // (which already filtered stage conditions, avoiding mutually exclusive
            // duplicate entries like MS48 stage 20). Do NOT deduplicate identical
            // text across distinct stages; only drop consecutive duplicate `(stage, text)`.
            // When no recorded history exists, fall back strictly to unconditional
            // stage entries so CTDA-gated alternatives are never mixed together.
            let mut history: Vec<(i32, String)> = g
                .oblivion_scripts
                .quest_updates
                .iter()
                .rev()
                .filter(|u| u.quest == qid && !u.log.trim().is_empty())
                .map(|u| (u.stage, u.log.trim().to_string()))
                .collect();
            if history.is_empty() {
                let mut stage_ids: Vec<i32> = qstate.stages_done.iter().copied().collect();
                if stage > 0 && !stage_ids.contains(&stage) {
                    stage_ids.push(stage);
                }
                stage_ids.sort_unstable();
                stage_ids.reverse();
                for st_id in stage_ids {
                    if let Some(entries) = def.stages.get(&st_id) {
                        if let Some(txt) = entries
                            .iter()
                            .filter(|e| e.conditions.is_empty())
                            .filter_map(|e| e.log.as_ref().map(|t| t.trim()))
                            .find(|t| !t.is_empty())
                        {
                            history.push((st_id, txt.to_string()));
                        }
                    }
                }
            } else {
                history.dedup();
            }
            // Wave 4 L2: leave log_text empty when no real stage log or objective text exists
            // so silent background/dialogue quests are excluded from `Current`.
            let log_text = history
                .first()
                .map(|(_, t)| t.clone())
                .or_else(|| {
                    def.objectives
                        .values()
                        .find_map(|o| o.text.clone())
                        .filter(|t| !t.trim().is_empty())
                })
                .unwrap_or_default();

            snap.quests.push(QuestRow {
                id: qid,
                title,
                stage,
                log_text,
                history,
                is_active: active_id == Some(qid),
                completed: qstate.completed,
                failed: qstate.failed,
            });
        }
        snap.quests.sort_by(|a, b| {
            b.is_active
                .cmp(&a.is_active)
                .then_with(|| a.completed.cmp(&b.completed))
                .then_with(|| a.title.cmp(&b.title))
        });
    }

    // Populate real discovered & undiscovered map markers around the player's worldspace.
    if let (Some(pw), Some(sim_state), Some(loc)) = (play, sim, location) {
        let discovered = data_state.map(|d| d.discovered());
        let world_map = nvf_play::pipboy::data::read::world_map(pw.0.lo, pw.0.schema, loc.world);
        let px = snap.player_coords[0];
        let py = snap.player_coords[1];
        let span = 65_536.0f32;

        if let Some(ref wm) = world_map {
            let puv = oblivion_map_uv(wm, px, py, snap.is_shivering_isles);
            if puv[0].is_finite() && puv[1].is_finite() {
                snap.player_u = puv[0].clamp(0.05, 0.95);
                snap.player_v = puv[1].clamp(0.05, 0.95);
            }
        }

        let mut world_markers: Vec<_> =
            nvf_play::pipboy::data::read::markers(pw.0.lo, pw.0.schema, sim_state.refs)
                .into_iter()
                .filter(|m| m.world == loc.world)
                .map(|m| {
                    let is_disc = discovered.is_some_and(|set| set.contains(&m.form))
                        || (m.flags & 3 == 3);
                    let prio = marker_priority(&m.name, is_disc);
                    let dx = m.pos[0] - px;
                    let dy = m.pos[1] - py;
                    let dist_sq = dx * dx + dy * dy;
                    (m, is_disc, prio, dist_sq)
                })
                .collect();

        // Keep major cities first, then discovered landmarks, then settlements/shrines, then nearest.
        world_markers.sort_by(|a, b| {
            a.2.cmp(&b.2)
                .then_with(|| a.3.partial_cmp(&b.3).unwrap_or(std::cmp::Ordering::Equal))
        });

        for (m, is_disc, _, _) in world_markers.into_iter().take(64) {
            let (u, v) = if let Some(ref wm) = world_map {
                let uv = oblivion_map_uv(wm, m.pos[0], m.pos[1], snap.is_shivering_isles);
                if uv[0].is_finite() && uv[1].is_finite() {
                    (uv[0].clamp(0.04, 0.96), uv[1].clamp(0.05, 0.95))
                } else {
                    (
                        ((m.pos[0] - px) / span + 0.5).clamp(0.05, 0.95),
                        (0.5 - (m.pos[1] - py) / span).clamp(0.05, 0.95),
                    )
                }
            } else {
                (
                    ((m.pos[0] - px) / span + 0.5).clamp(0.05, 0.95),
                    (0.5 - (m.pos[1] - py) / span).clamp(0.05, 0.95),
                )
            };
            snap.markers.push(MapMarkerPin {
                name: m.name,
                kind: m.kind,
                u,
                v,
                discovered: is_disc,
            });
            snap.marker_forms.push(Some(m.form));
        }

        // Populate real Local Map floorplan outline + cell teleport doors.
        if let Some(cache) = local_cache {
            snap.local_outline = cache.image.clone();
            if let Some([lu, lv]) = cache.project_uv(px, py) {
                snap.local_player_u = lu.clamp(0.05, 0.95);
                snap.local_player_v = lv.clamp(0.05, 0.95);
            }
        }
        let local_cells: Vec<u32> = if let Some(int_id) = loc.interior {
            vec![int_id]
        } else if let Some(ws) = pw.0.index.worldspaces.get(&loc.world) {
            let cell_sz = nvf_play::pipboy::data::model::CELL;
            let gx = (px / cell_sz).floor() as i32;
            let gy = (py / cell_sz).floor() as i32;
            let mut list = Vec::new();
            for dx in -2..=2 {
                for dy in -2..=2 {
                    if let Some(&cid) = ws.grid.get(&(gx + dx, gy + dy)) {
                        list.push(cid);
                    }
                }
            }
            list
        } else {
            Vec::new()
        };
        let fallback_span = if loc.interior.is_some() { 5120.0 } else { 15360.0 };
        for door in nvf_play::pipboy::data::read::doors(
            pw.0.lo,
            pw.0.schema,
            pw.0.index,
            sim_state.refs,
            &local_cells,
        ) {
            let [du, dv] = local_cache
                .and_then(|c| c.project_uv(door.pos[0], door.pos[1]))
                .unwrap_or_else(|| {
                    [
                        ((door.pos[0] - px) / fallback_span + 0.5),
                        (0.5 - (door.pos[1] - py) / fallback_span),
                    ]
                });
            if (0.02..=0.98).contains(&du) && (0.02..=0.98).contains(&dv) {
                snap.local_doors.push(LocalDoorPin {
                    name: door.name,
                    u: du,
                    v: dv,
                    outside: door.outside,
                });
            }
        }
    }

    if snap.local_outline.is_none() {
        if let Some(cache) = local_cache {
            snap.local_outline = cache.image.clone();
            if let Some([lu, lv]) = cache.project_uv(snap.player_coords[0], snap.player_coords[1]) {
                snap.local_player_u = lu.clamp(0.05, 0.95);
                snap.local_player_v = lv.clamp(0.05, 0.95);
            }
        }
    }

    snap
}

/// Clickable marker for quest filter sub-tabs.
#[derive(Component, Clone, Copy, Debug)]
pub struct QuestFilterButton(pub QuestFilter);

/// Clickable marker for quest list rows.
#[derive(Component, Clone, Copy, Debug)]
pub struct QuestRowButton(pub FormId, pub usize);

/// Clickable marker for World / Local map toggle.
#[derive(Component, Clone, Copy, Debug)]
pub struct MapModeButton(pub MapMode);

/// Clickable marker for the 5 authentic bottom icon tabs in `draw_journal_map_bsa`.
#[derive(Component, Clone, Copy, Debug)]
pub struct JournalSubTabButton(pub JournalSubTab);

/// Clickable discovered map marker pin enabling fast travel (`ref_18.jpg`).
#[derive(Component, Clone, Debug)]
pub struct FastTravelPinButton {
    pub name: String,
    pub u: f32,
    pub v: f32,
    pub form: Option<u32>,
}

/// Observer handler for the 5 authentic bottom journal/map icon tabs.
pub fn on_journal_sub_tab_click(
    click: On<PointerClick>,
    btns: Query<&JournalSubTabButton>,
    mut state: ResMut<OblivionMenuState>,
) {
    let Ok(btn) = btns.get(click.entity) else {
        return;
    };
    set_journal_sub_tab(btn.0);
    state.inspected_pin = None;
    match btn.0 {
        JournalSubTab::LocalMap => state.map_mode = MapMode::Local,
        JournalSubTab::WorldMap => state.map_mode = MapMode::World,
        JournalSubTab::ActiveQuest => {
            state.quest_filter = QuestFilter::Active;
            state.quest_selected = 0;
        }
        JournalSubTab::CurrentQuests => {
            state.quest_filter = QuestFilter::Current;
            state.quest_selected = 0;
        }
        JournalSubTab::CompletedQuests => {
            state.quest_filter = QuestFilter::Completed;
            state.quest_selected = 0;
        }
    }
    state.bump();
}

/// Clickable local map door pin for inspecting destination doors.
#[derive(Component, Clone, Debug)]
pub struct LocalDoorPinButton {
    pub name: String,
    pub outside: bool,
}

/// Clickable undiscovered world map marker pin (shows name & undiscovered status).
#[derive(Component, Clone, Debug)]
pub struct UndiscoveredPinButton {
    pub name: String,
}

/// Interactive map canvas marker.
#[derive(Component)]
pub struct MapInteractiveCanvas;

/// Clickable `+` / `-` / `Reset` zoom control button on both Classic & Remastered maps (`B35`).
#[derive(Component, Clone, Copy, Debug)]
pub struct MapZoomButton {
    /// `+1` zoom in, `-1` zoom out, `0` reset view.
    pub delta: i8,
    pub is_local: bool,
}

/// Clickable `Yes` / `No` / `OK` button on the Oblivion Fast Travel confirmation popup (`B36`).
#[derive(Component, Clone, Copy, Debug)]
pub struct FastTravelPopupButton(pub usize);

/// Observer handler for map `+` / `-` / `Reset` zoom buttons (`B35`).
pub fn on_map_zoom_click(
    click: On<PointerClick>,
    btns: Query<&MapZoomButton>,
    mut state: ResMut<OblivionMenuState>,
) {
    let Ok(btn) = btns.get(click.entity) else {
        return;
    };
    let changed = match btn.delta.cmp(&0) {
        std::cmp::Ordering::Greater => apply_map_zoom_step(&mut state, btn.is_local, 1.25),
        std::cmp::Ordering::Less => apply_map_zoom_step(&mut state, btn.is_local, 0.80),
        std::cmp::Ordering::Equal => reset_map_view(&mut state, btn.is_local),
    };
    if changed {
        state.bump();
    }
}

/// Applies the player's choice on an active Fast Travel popup (`Yes` / `No` / `OK`).
/// Returns `Some(marker_form_id)` when `Yes` confirmed fast travel.
pub fn resolve_fast_travel_popup_choice(
    popup: &nvf_play::pipboy::data::travel::Popup,
    choice_idx: usize,
) -> Option<u32> {
    popup.take(choice_idx)
}

/// Observer handler for clicking `Yes` / `No` / `OK` on the Oblivion Fast Travel popup (`B36`).
pub fn on_fast_travel_popup_click(
    click: On<PointerClick>,
    btns: Query<&FastTravelPopupButton>,
    mut state: ResMut<OblivionMenuState>,
    data_state: Option<ResMut<nvf_play::pipboy::data::DataState>>,
    mut ft_confirm: MessageWriter<nvf_play::pipboy::data::travel::FastTravelConfirmed>,
    mut menu_out: MessageWriter<nvf_play::menu::MenuInput>,
) {
    let Ok(btn) = btns.get(click.entity) else {
        return;
    };
    let Some(mut ds) = data_state else {
        return;
    };
    let Some(popup) = ds.popup.take() else {
        return;
    };
    if let Some(marker) = resolve_fast_travel_popup_choice(&popup, btn.0) {
        info!("oblivion map: fast travel confirmed for marker {:08X}", marker);
        ft_confirm.write(nvf_play::pipboy::data::travel::FastTravelConfirmed(marker));
        state.inspected_pin = None;
        menu_out.write(nvf_play::menu::MenuInput(
            nvf_play::menu::model::Command::Close,
        ));
    }
    state.bump();
}

/// Keyboard confirmation (`Enter`/`Y` -> Yes/OK, `Escape`/`N` -> Cancel) for the Fast Travel
/// confirmation popup over both Classic & Remastered World Maps (`B36`).
pub fn handle_fast_travel_popup_keys(
    mut keys: ResMut<ButtonInput<KeyCode>>,
    mut state: ResMut<OblivionMenuState>,
    mut data_state: Option<ResMut<nvf_play::pipboy::data::DataState>>,
    mut ft_confirm: MessageWriter<nvf_play::pipboy::data::travel::FastTravelConfirmed>,
    mut menu_out: MessageWriter<nvf_play::menu::MenuInput>,
) {
    let Some(ref mut ds) = data_state else {
        return;
    };
    let Some(popup) = ds.popup.as_ref() else {
        return;
    };
    let confirm = keys.just_pressed(KeyCode::Enter)
        || keys.just_pressed(KeyCode::NumpadEnter)
        || keys.just_pressed(KeyCode::KeyY);
    let cancel = keys.just_pressed(KeyCode::Escape) || keys.just_pressed(KeyCode::KeyN);
    if !confirm && !cancel {
        return;
    }
    for k in [
        KeyCode::Enter,
        KeyCode::NumpadEnter,
        KeyCode::KeyY,
        KeyCode::Escape,
        KeyCode::KeyN,
    ] {
        keys.clear_just_pressed(k);
    }
    let choice = if confirm { 0 } else { popup.buttons.len().saturating_sub(1) };
    let taken = ds.popup.take();
    if let Some(p) = taken {
        if let Some(marker) = resolve_fast_travel_popup_choice(&p, choice) {
            info!("oblivion map: fast travel confirmed via keyboard for {:08X}", marker);
            ft_confirm.write(nvf_play::pipboy::data::travel::FastTravelConfirmed(marker));
            state.inspected_pin = None;
            menu_out.write(nvf_play::menu::MenuInput(
                nvf_play::menu::model::Command::Close,
            ));
        }
    }
    state.bump();
}

/// Renders the authentic Oblivion parchment confirmation dialog (`"Travel to <MarkerName>?"`
/// with `Yes` / `No`, or refusal text with `OK`) over Classic & Remastered World Maps (`B36`).
pub fn spawn_fast_travel_popup_bsa(
    root: &mut ChildSpawnerCommands,
    popup: &nvf_play::pipboy::data::travel::Popup,
    kit: &OblivionUiKit,
    bsa: &OblivionBsaAssets,
) {
    root.spawn((
        Node {
            position_type: PositionType::Absolute,
            left: Val::Px(0.0),
            top: Val::Px(0.0),
            width: Val::Percent(100.0),
            height: Val::Percent(100.0),
            align_items: AlignItems::Center,
            justify_content: JustifyContent::Center,
            ..default()
        },
        BackgroundColor(Color::srgba(0.04, 0.03, 0.02, 0.45)),
        ZIndex(40),
        Pickable::default(),
    ))
    .with_children(|backdrop| {
        backdrop
            .spawn((
                Node {
                    width: Val::Px(460.0),
                    min_height: Val::Px(152.0),
                    position_type: PositionType::Relative,
                    flex_direction: FlexDirection::Column,
                    align_items: AlignItems::Center,
                    justify_content: JustifyContent::SpaceBetween,
                    padding: UiRect::axes(Val::Px(26.0), Val::Px(20.0)),
                    row_gap: Val::Px(16.0),
                    border: UiRect::all(Val::Px(2.0)),
                    ..default()
                },
                BorderColor::all(BORDER_WOOD),
                BackgroundColor(PAGE_FILL_INNER),
                Pickable::default(),
            ))
            .with_children(|card| {
                spawn_bsa_bg_or_load(card, bsa, paths::MSG_BG, Color::WHITE);
                spawn_title(card, kit, &popup.text, 20.0, INK_DARK);
                card.spawn(Node {
                    width: Val::Percent(100.0),
                    flex_direction: FlexDirection::Row,
                    align_items: AlignItems::Center,
                    justify_content: JustifyContent::Center,
                    column_gap: Val::Px(28.0),
                    ..default()
                })
                .with_children(|row| {
                    for (idx, label) in popup.buttons.iter().enumerate() {
                        row.spawn((
                            Node {
                                width: Val::Px(104.0),
                                height: Val::Px(34.0),
                                position_type: PositionType::Relative,
                                align_items: AlignItems::Center,
                                justify_content: JustifyContent::Center,
                                ..default()
                            },
                            FastTravelPopupButton(idx),
                            Pickable::default(),
                        ))
                        .with_children(|btn| {
                            super::assets::spawn_bsa_button_inner(
                                btn,
                                bsa,
                                label,
                                idx == popup.selected,
                                false,
                                INK_DARK,
                            );
                        })
                        .observe(on_fast_travel_popup_click);
                    }
                });
            });
    });
}

/// Observer handler for clicking a discovered map marker pin to initiate fast travel.
pub fn on_fast_travel_pin_click(
    click: On<PointerClick>,
    pins: Query<&FastTravelPinButton>,
    mut state: ResMut<OblivionMenuState>,
    mut ft_ask: MessageWriter<nvf_play::pipboy::data::travel::FastTravelAsk>,
) {
    let Ok(pin) = pins.get(click.entity) else {
        return;
    };
    if state.map_dragging {
        return;
    }
    info!(
        "oblivion map: fast travel pin clicked: '{}' ({:.3}, {:.3})",
        pin.name, pin.u, pin.v
    );
    state.inspected_pin = Some(format!("Fast Travel: {}", pin.name));
    state.bump();
    if let Some(form_id) = pin.form {
        ft_ask.write(nvf_play::pipboy::data::travel::FastTravelAsk(form_id));
    }
}

/// Observer handler for clicking a local map door pin to inspect its destination.
pub fn on_local_door_pin_click(
    click: On<PointerClick>,
    pins: Query<&LocalDoorPinButton>,
    mut state: ResMut<OblivionMenuState>,
) {
    let Ok(pin) = pins.get(click.entity) else {
        return;
    };
    let kind = if pin.outside { "Exit to Exterior" } else { "Interior Door" };
    state.inspected_pin = Some(format!("{} ({kind})", pin.name));
    state.bump();
}

/// Observer handler for clicking an undiscovered world map marker pin.
pub fn on_undiscovered_pin_click(
    click: On<PointerClick>,
    pins: Query<&UndiscoveredPinButton>,
    mut state: ResMut<OblivionMenuState>,
) {
    let Ok(pin) = pins.get(click.entity) else {
        return;
    };
    state.inspected_pin = Some(format!("{} (Undiscovered)", pin.name));
    state.bump();
}

/// Handle mouse drag-to-pan, scroll-wheel zoom, and keyboard pan/zoom on Oblivion's World
/// and Local Maps in BOTH Classic and Remastered UI (`B35`).
#[allow(clippy::too_many_arguments)]
pub fn handle_map_pan_zoom(
    mut state: ResMut<OblivionMenuState>,
    canvases: Query<&ComputedNode, With<MapInteractiveCanvas>>,
    windows: Query<&Window, With<bevy::window::PrimaryWindow>>,
    data_state: Option<Res<nvf_play::pipboy::data::DataState>>,
    keys: Res<ButtonInput<KeyCode>>,
    mouse_buttons: Res<ButtonInput<MouseButton>>,
    mut motion: MessageReader<bevy::input::mouse::MouseMotion>,
    mut wheel: MessageReader<bevy::input::mouse::MouseWheel>,
    mut drag_origin: Local<Option<Vec2>>,
    mut last_cursor: Local<Option<Vec2>>,
) {
    let popup_open = data_state.as_deref().is_some_and(|d| d.popup.is_some());
    if canvases.is_empty() || state.tab != super::OblivionTab::JournalMap || popup_open {
        state.map_dragging = false;
        *drag_origin = None;
        *last_cursor = None;
        motion.clear();
        wheel.clear();
        return;
    }
    let is_local = state.map_mode == MapMode::Local;
    let mut changed = false;
    let (viewport_w, viewport_h) = canvases
        .iter()
        .next()
        .map(|cn| {
            let sz = cn.size() * cn.inverse_scale_factor();
            (sz.x, sz.y)
        })
        .unwrap_or(if is_local { (640.0, 480.0) } else { (960.0, 480.0) });

    // Scroll wheel zoom.
    let mut wheel_y = 0.0f32;
    for ev in wheel.read() {
        wheel_y += match ev.unit {
            bevy::input::mouse::MouseScrollUnit::Line => ev.y,
            bevy::input::mouse::MouseScrollUnit::Pixel => ev.y / 60.0,
        };
    }
    if wheel_y.abs() > 0.01 {
        let factor = 1.15f32.powf(wheel_y.clamp(-5.0, 5.0));
        changed |= apply_map_zoom_step(&mut state, is_local, factor);
    }

    // Keyboard zoom (`+`/`-`/`0`) and pan (`Arrow` keys).
    if keys.just_pressed(KeyCode::Equal) || keys.just_pressed(KeyCode::NumpadAdd) {
        changed |= apply_map_zoom_step(&mut state, is_local, 1.25);
    }
    if keys.just_pressed(KeyCode::Minus) || keys.just_pressed(KeyCode::NumpadSubtract) {
        changed |= apply_map_zoom_step(&mut state, is_local, 0.80);
    }
    if keys.just_pressed(KeyCode::Digit0) || keys.just_pressed(KeyCode::Home) {
        changed |= reset_map_view(&mut state, is_local);
    }
    let kb_x = (if keys.pressed(KeyCode::ArrowLeft) { 28.0 } else { 0.0 })
        - (if keys.pressed(KeyCode::ArrowRight) { 28.0 } else { 0.0 });
    let kb_y = (if keys.pressed(KeyCode::ArrowUp) { 28.0 } else { 0.0 })
        - (if keys.pressed(KeyCode::ArrowDown) { 28.0 } else { 0.0 });
    if kb_x != 0.0 || kb_y != 0.0 {
        changed |= apply_map_pan_delta_in_viewport(&mut state, is_local, kb_x, kb_y, viewport_w, viewport_h);
    }

    // Left-button drag to pan: track logical UI cursor deltas (`1:1` cursor-locked
    // displacement against the live canvas dimensions) with a 3 px click deadzone so
    // clicks on map markers never misfire as drags and raw Win32 deltas never overshoot (`B35`).
    if mouse_buttons.just_pressed(MouseButton::Left) {
        let pos = windows.iter().next().and_then(Window::cursor_position);
        *drag_origin = pos;
        *last_cursor = pos;
        state.map_dragging = false;
        motion.clear();
    } else if mouse_buttons.pressed(MouseButton::Left) {
        motion.clear();
        if let Some(cur) = windows.iter().next().and_then(Window::cursor_position) {
            if let Some(prev) = *last_cursor {
                let delta = cur - prev;
                let total = drag_origin.map_or(delta.length(), |o| (cur - o).length());
                if (state.map_dragging || total >= 3.0) && delta.length_squared() > 0.01 {
                    state.map_dragging = true;
                    changed |= apply_map_pan_delta_in_viewport(
                        &mut state,
                        is_local,
                        delta.x,
                        delta.y,
                        viewport_w,
                        viewport_h,
                    );
                }
            }
            *last_cursor = Some(cur);
        }
    } else {
        state.map_dragging = false;
        *drag_origin = None;
        *last_cursor = None;
        motion.clear();
    }

    if changed {
        state.bump();
    }
}

// =============================================================================
// Wave 6.3 Real-BSA Double-Wide Unfolded Parchment Map & Quests (`ref_18`, `ref_19`)
// =============================================================================

/// Draw the authentic double-wide unfolded Oblivion Map & Quest Journal book backed by
/// 100% real vanilla BSA DDS textures (`MAP_MAIN_PAGE`, `MAP_LOCAL_PAGE`, `MAIN_TOP_CLIP`,
/// `MAP_CYRODIIL` / `MAP_SHIVERING_ISLES`, `MAP_LOCAL_PAPER`, `MAP_BORDER_*`,
/// `MAP_PLAYER_ARROW`, `MAP_FLAG_RED` / `MAP_FLAG_GREEN`, `MAP_TAB_*`, real marker & quest
/// icons, and Tamrielic calendar header).
pub fn draw_journal_map_bsa(
    p: &mut ChildSpawnerCommands,
    snap: &JournalMapSnapshot,
    state: &OblivionMenuState,
    kit: &OblivionUiKit,
    bsa: &OblivionBsaAssets,
) {
    let sub_tab = current_journal_sub_tab();
    let header_title = match sub_tab {
        JournalSubTab::LocalMap => snap.location_name.as_str(),
        JournalSubTab::WorldMap => snap.location_name.as_str(),
        JournalSubTab::ActiveQuest => "Active Quest",
        JournalSubTab::CurrentQuests => "Current Quests",
        JournalSubTab::CompletedQuests => "Completed Quests",
    };

    // Unfolded double-wide book spread backed by full-bleed opaque parchment
    // (`SHARED_PAPER_NO_TABS`) so transparent cutouts never leak 3D walls or limbs.
    p.spawn(Node {
        width: Val::Percent(100.0),
        flex_grow: 1.0,
        min_height: Val::Px(0.0),
        margin: UiRect::bottom(Val::Px(4.0)),
        position_type: PositionType::Relative,
        flex_direction: FlexDirection::Row,
        align_items: AlignItems::Stretch,
        overflow: Overflow::clip(),
        ..default()
    })
    .with_children(|book| {
        spawn_bsa_bg_or_load(book, bsa, paths::SHARED_PAPER_NO_TABS, Color::WHITE);

        // Subtle center spine fold shadow joining left book & right unfolded flap (`ref_27`, `ref_28`).
        book.spawn((
            Node {
                position_type: PositionType::Absolute,
                left: Val::Percent(53.2),
                top: Val::Px(0.0),
                bottom: Val::Px(0.0),
                width: Val::Px(6.0),
                ..default()
            },
            BackgroundColor(Color::srgba(0.24, 0.15, 0.07, 0.22)),
            ZIndex(1),
            Pickable::IGNORE,
        ));

        // Foreground layout layer overlaid seamlessly across both unfolded pages.
        book.spawn(Node {
            position_type: PositionType::Absolute,
            left: Val::Px(0.0),
            right: Val::Px(0.0),
            top: Val::Px(0.0),
            bottom: Val::Px(0.0),
            flex_direction: FlexDirection::Column,
            padding: UiRect::new(Val::Px(14.0), Val::Px(14.0), Val::Px(16.0), Val::Px(6.0)),
            row_gap: Val::Px(4.0),
            ..default()
        })
        .with_children(|fg| {
            // Top heading row: blue ornamental title + Tamrielic calendar date on the left page,
            // and for Active Quest the `Map` button aligned on the exact same heading row
            // (`T115 P1 R19/R27`).
            fg.spawn(Node {
                width: Val::Percent(100.0),
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                justify_content: JustifyContent::SpaceBetween,
                flex_shrink: 0.0,
                ..default()
            })
            .with_children(|top_row| {
                top_row
                    .spawn(Node {
                        width: Val::Percent(54.0),
                        flex_direction: FlexDirection::Column,
                        align_items: AlignItems::Center,
                        row_gap: Val::Px(1.0),
                        flex_shrink: 0.0,
                        ..default()
                    })
                    .with_children(|hdr| {
                        hdr.spawn(Node {
                            align_items: AlignItems::Center,
                            justify_content: JustifyContent::Center,
                            column_gap: Val::Px(8.0),
                            ..default()
                        })
                        .with_children(|row| {
                            spawn_bsa_img_or_load(
                                row,
                                bsa,
                                paths::DECOR_BLUE_LEFT,
                                Val::Px(28.0),
                                Val::Px(14.0),
                                Color::WHITE,
                            );
                            spawn_title(row, kit, header_title, 26.0, MAGICKA_BLUE);
                            spawn_bsa_img_or_load(
                                row,
                                bsa,
                                paths::DECOR_BLUE_RIGHT,
                                Val::Px(28.0),
                                Val::Px(14.0),
                                Color::WHITE,
                            );
                        });
                        hdr.spawn(body_text(
                            &snap.date_time,
                            19.0,
                            if sub_tab == JournalSubTab::ActiveQuest {
                                Color::srgb(0.68, 0.08, 0.06)
                            } else {
                                INK_DARK
                            },
                        ));
                    });

                if sub_tab == JournalSubTab::ActiveQuest {
                    top_row
                        .spawn(Node {
                            width: Val::Percent(44.0),
                            align_items: AlignItems::Center,
                            justify_content: JustifyContent::Center,
                            ..default()
                        })
                        .with_children(|right_hdr| {
                            right_hdr
                                .spawn((
                                    Node {
                                        width: Val::Px(108.0),
                                        height: Val::Px(38.0),
                                        position_type: PositionType::Relative,
                                        align_items: AlignItems::Center,
                                        justify_content: JustifyContent::Center,
                                        ..default()
                                    },
                                    JournalSubTabButton(JournalSubTab::WorldMap),
                                    Pickable::default(),
                                ))
                                .with_children(|btn| {
                                    super::assets::spawn_bsa_button_inner(
                                        btn,
                                        bsa,
                                        "Map",
                                        false,
                                        false,
                                        INK_DARK,
                                    );
                                })
                                .observe(on_journal_sub_tab_click);
                        });
                }
            });

            // Middle content: either full double-wide Map (`ref_18`) or Quest spread (`ref_19`).
            if sub_tab.is_map() {
                draw_bsa_map_viewport(fg, snap, state, bsa, sub_tab == JournalSubTab::LocalMap);
            } else {
                draw_bsa_quest_spread(fg, snap, state, kit, bsa, sub_tab);
            }

            // Bottom row: 5 real Oblivion icon tabs on the left page (`ref_18`, `ref_19`).
            fg.spawn(Node {
                width: Val::Percent(55.0),
                height: Val::Px(52.0),
                justify_content: JustifyContent::SpaceAround,
                align_items: AlignItems::Center,
                flex_shrink: 0.0,
                padding: UiRect::top(Val::Px(2.0)),
                ..default()
            })
            .with_children(|bar| {
                for tab in JournalSubTab::ALL {
                    let active = tab == sub_tab;
                    bar.spawn((
                        Node {
                            width: Val::Px(if active { 84.0 } else { 64.0 }),
                            height: Val::Px(50.0),
                            position_type: PositionType::Relative,
                            align_items: AlignItems::Center,
                            justify_content: JustifyContent::Center,
                            column_gap: Val::Px(2.0),
                            border: UiRect::new(
                                Val::Px(1.2),
                                Val::Px(1.2),
                                Val::Px(if active { 0.0 } else { 1.2 }),
                                Val::Px(1.2),
                            ),
                            ..default()
                        },
                        BorderColor::all(if active {
                            GOLD_ACCENT.with_alpha(0.92)
                        } else {
                            BORDER_BRONZE.with_alpha(0.55)
                        }),
                        JournalSubTabButton(tab),
                        Pickable::default(),
                    ))
                    .with_children(|btn| {
                        if active {
                            // Subtle cream tab highlight under active icon + crimson side triangles.
                            spawn_bsa_bg_or_load(
                                btn,
                                bsa,
                                paths::TAB_SEL_ON,
                                Color::WHITE.with_alpha(0.92),
                            );
                            spawn_bsa_img_or_load(
                                btn,
                                bsa,
                                paths::ARROW_LEFT,
                                Val::Px(12.0),
                                Val::Px(12.0),
                                CRIMSON,
                            );
                        }
                        spawn_bsa_img_or_load(
                            btn,
                            bsa,
                            tab.icon_path(),
                            Val::Px(if active { 42.0 } else { 38.0 }),
                            Val::Px(if active { 42.0 } else { 38.0 }),
                            if active {
                                Color::WHITE
                            } else {
                                Color::srgba(0.92, 0.87, 0.78, 0.85)
                            },
                        );
                        if active {
                            spawn_bsa_img_or_load(
                                btn,
                                bsa,
                                paths::ARROW_RIGHT,
                                Val::Px(12.0),
                                Val::Px(12.0),
                                CRIMSON,
                            );
                        }
                    })
                    .observe(on_journal_sub_tab_click);
                }
            });
        });
    });
}

/// Double-wide World / Local Map canvas framed by real `MAP_BORDER_*` bronze strips.
fn draw_bsa_map_viewport(
    p: &mut ChildSpawnerCommands,
    snap: &JournalMapSnapshot,
    state: &OblivionMenuState,
    bsa: &OblivionBsaAssets,
    is_local: bool,
) {
    let active_quest = snap
        .quests
        .iter()
        .find(|q| q.is_active || state.active_quest == Some(q.id));

    p.spawn(Node {
        width: Val::Percent(100.0),
        flex_grow: 1.0,
        min_height: Val::Px(0.0),
        position_type: PositionType::Relative,
        padding: UiRect::all(Val::Px(6.0)),
        overflow: Overflow::clip(),
        ..default()
    })
    .with_children(|frame| {
        // Real World / Local map DDS layer.
        frame
            .spawn((
                Node {
                    width: Val::Percent(100.0),
                    height: Val::Percent(100.0),
                    position_type: PositionType::Relative,
                    overflow: Overflow::clip(),
                    ..default()
                },
                MapInteractiveCanvas,
            ))
            .with_children(|canvas| {
                let is_cyrodiil = !is_local && !snap.is_shivering_isles;
                let map_path = if is_local {
                    paths::MAP_LOCAL_PAPER
                } else if snap.is_shivering_isles {
                    paths::MAP_SHIVERING_ISLES
                } else {
                    paths::MAP_CYRODIIL
                };
                // Regional zoomed/panned crop for World Map (`ref_18.jpg` / `T156`):
                // single shared `WorldMapCrop` transform governs background, pins,
                // player arrow, and click hit-testing.
                let crop = if is_local {
                    WorldMapCrop::with_view(
                        0.5,
                        0.5,
                        false,
                        state.local_map_zoom,
                        state.local_map_pan,
                    )
                } else {
                    WorldMapCrop::with_view(
                        snap.player_u,
                        snap.player_v,
                        is_cyrodiil,
                        state.world_map_zoom,
                        state.world_map_pan,
                    )
                };
                let remap_u = |u: f32| crop.remap(u, 0.0).0;
                let remap_v = |v: f32| crop.remap(0.0, v).1;

                if !is_local && (is_cyrodiil || crop.zoom_span < 0.999) {
                    let (bg_left, bg_top, full_w_pct, full_h_pct) = crop.bg_rect_pct();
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
                        .with_children(|crop_node| {
                            spawn_bsa_bg_or_load(crop_node, bsa, map_path, Color::WHITE);
                        });
                } else {
                    spawn_bsa_bg_or_load(canvas, bsa, map_path, Color::WHITE);
                }

                // Real Local Map rendering: raycasted cell floorplan/terrain outline tinted in
                // warm sepia ink over `MAP_LOCAL_PAPER` + clickable teleport door markers + player arrow.
                if is_local {
                    if let Some(ref outline_img) = snap.local_outline {
                        let (bg_left, bg_top, full_w_pct, full_h_pct) = crop.bg_rect_pct();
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
                        let du = remap_u(door.u);
                        let dv = remap_v(door.v);
                        if !(-0.02..=1.02).contains(&du) || !(-0.02..=1.02).contains(&dv) {
                            continue;
                        }
                        let left_pct = (du * 100.0).clamp(3.0, 95.0);
                        let top_pct = (dv * 100.0).clamp(4.0, 93.0);
                        let door_icon = if door.outside {
                            paths::MAP_WORLD_DOOR
                        } else {
                            paths::MAP_LOCAL_DOOR
                        };
                        canvas
                            .spawn((
                                Node {
                                    position_type: PositionType::Absolute,
                                    left: Val::Percent(left_pct),
                                    top: Val::Percent(top_pct),
                                    margin: UiRect::new(
                                        Val::Px(-10.0),
                                        Val::Auto,
                                        Val::Px(-10.0),
                                        Val::Auto,
                                    ),
                                    flex_direction: FlexDirection::Row,
                                    align_items: AlignItems::Center,
                                    column_gap: Val::Px(3.0),
                                    ..default()
                                },
                                LocalDoorPinButton {
                                    name: door.name.clone(),
                                    outside: door.outside,
                                },
                                Pickable::default(),
                            ))
                            .with_children(|m| {
                                spawn_bsa_img_or_load(
                                    m,
                                    bsa,
                                    door_icon,
                                    Val::Px(18.0),
                                    Val::Px(18.0),
                                    Color::WHITE,
                                );
                                m.spawn((
                                    Node {
                                        padding: UiRect::axes(Val::Px(4.0), Val::Px(1.0)),
                                        ..default()
                                    },
                                    BackgroundColor(PAGE_HIGHLIGHT.with_alpha(0.76)),
                                    Pickable::IGNORE,
                                ))
                                .with_children(|lbl| {
                                    lbl.spawn(body_text(&door.name, 10.5, INK_DARK));
                                });
                            })
                            .observe(on_local_door_pin_click);
                    }
                } else {
                    // Plot real discovered & undiscovered map markers using TES4 `REFR.TNAM` types
                    // remapped into the regional crop viewport (`D125`).
                    for (idx, pin) in snap.markers.iter().enumerate() {
                        let ru = remap_u(pin.u);
                        let rv = remap_v(pin.v);
                        if !(0.0..=1.0).contains(&ru) || !(0.0..=1.0).contains(&rv) {
                            continue;
                        }
                        let icon_path =
                            map_marker_icon_path_for_tnam(pin.kind, &pin.name, pin.discovered);
                        let form = snap.marker_forms.get(idx).copied().flatten();
                        let is_quest_target = if !snap.quest_target_refs.is_empty() {
                            form.is_some_and(|f| snap.quest_target_refs.contains(&f))
                        } else {
                            marker_matches_quest(&pin.name, active_quest)
                        };
                        let left_pct = (ru * 100.0).clamp(2.0, 96.0);
                        let top_pct = (rv * 100.0).clamp(3.0, 94.0);

                        if pin.discovered {
                            canvas
                                .spawn((
                                    Node {
                                        position_type: PositionType::Absolute,
                                        left: Val::Percent(left_pct),
                                        top: Val::Percent(top_pct),
                                        width: Val::Px(24.0),
                                        height: Val::Px(24.0),
                                        margin: UiRect::new(
                                            Val::Px(-12.0),
                                            Val::Auto,
                                            Val::Px(-12.0),
                                            Val::Auto,
                                        ),
                                        align_items: AlignItems::Center,
                                        justify_content: JustifyContent::Center,
                                        ..default()
                                    },
                                    FastTravelPinButton {
                                        name: pin.name.clone(),
                                        u: pin.u,
                                        v: pin.v,
                                        form,
                                    },
                                    Pickable::default(),
                                ))
                                .with_children(|m| {
                                    spawn_bsa_img_or_load(
                                        m,
                                        bsa,
                                        icon_path,
                                        Val::Px(22.0),
                                        Val::Px(22.0),
                                        Color::WHITE,
                                    );
                                    if is_quest_target {
                                        m.spawn((
                                            Node {
                                                position_type: PositionType::Absolute,
                                                left: Val::Px(6.0),
                                                top: Val::Px(-20.0),
                                                width: Val::Px(16.0),
                                                height: Val::Px(28.0),
                                                ..default()
                                            },
                                            Pickable::IGNORE,
                                        ))
                                        .with_children(|flag| {
                                            spawn_bsa_bg_or_load(
                                                flag,
                                                bsa,
                                                paths::MAP_FLAG_RED,
                                                Color::WHITE,
                                            );
                                        });
                                    }
                                })
                                .observe(on_fast_travel_pin_click);
                        } else {
                            canvas
                                .spawn((
                                    Node {
                                        position_type: PositionType::Absolute,
                                        left: Val::Percent(left_pct),
                                        top: Val::Percent(top_pct),
                                        width: Val::Px(20.0),
                                        height: Val::Px(20.0),
                                        margin: UiRect::new(
                                            Val::Px(-10.0),
                                            Val::Auto,
                                            Val::Px(-10.0),
                                            Val::Auto,
                                        ),
                                        ..default()
                                    },
                                    UndiscoveredPinButton {
                                        name: pin.name.clone(),
                                    },
                                    Pickable::default(),
                                ))
                                .with_children(|m| {
                                    spawn_bsa_img_or_load(
                                        m,
                                        bsa,
                                        icon_path,
                                        Val::Px(18.0),
                                        Val::Px(18.0),
                                        Color::srgba(1.0, 1.0, 1.0, 0.85),
                                    );
                                    if is_quest_target {
                                        m.spawn((
                                            Node {
                                                position_type: PositionType::Absolute,
                                                left: Val::Px(4.0),
                                                top: Val::Px(-18.0),
                                                width: Val::Px(14.0),
                                                height: Val::Px(24.0),
                                                ..default()
                                            },
                                            Pickable::IGNORE,
                                        ))
                                        .with_children(|flag| {
                                            spawn_bsa_bg_or_load(
                                                flag,
                                                bsa,
                                                paths::MAP_FLAG_GREEN,
                                                Color::WHITE,
                                            );
                                        });
                                    }
                                })
                                .observe(on_undiscovered_pin_click);
                        }
                    }
                }

                // Player arrow icon (`world_map_arrow_icon.dds`), enlarged and remapped into crop.
                let pu = if is_local {
                    (remap_u(snap.local_player_u) * 100.0).clamp(2.0, 98.0)
                } else {
                    (remap_u(snap.player_u) * 100.0).clamp(2.0, 98.0)
                };
                let pv = if is_local {
                    (remap_v(snap.local_player_v) * 100.0).clamp(2.0, 98.0)
                } else {
                    (remap_v(snap.player_v) * 100.0).clamp(2.0, 98.0)
                };
                canvas
                    .spawn((
                        Node {
                            position_type: PositionType::Absolute,
                            left: Val::Percent(pu),
                            top: Val::Percent(pv),
                            width: Val::Px(34.0),
                            height: Val::Px(34.0),
                            margin: UiRect::new(
                                Val::Px(-17.0),
                                Val::Auto,
                                Val::Px(-17.0),
                                Val::Auto,
                            ),
                            ..default()
                        },
                        Pickable::IGNORE,
                    ))
                    .with_children(|arrow| {
                        spawn_bsa_bg_or_load(arrow, bsa, paths::MAP_PLAYER_ARROW, Color::WHITE);
                    });

                // Inspected pin banner (clicked local door or undiscovered marker).
                if let Some(ref inspected) = state.inspected_pin {
                    canvas
                        .spawn((
                            Node {
                                position_type: PositionType::Absolute,
                                left: Val::Px(12.0),
                                bottom: Val::Px(10.0),
                                padding: UiRect::axes(Val::Px(10.0), Val::Px(4.0)),
                                border: UiRect::all(Val::Px(1.0)),
                                ..default()
                            },
                            BackgroundColor(PAGE_HIGHLIGHT.with_alpha(0.92)),
                            BorderColor::all(BORDER_BRONZE),
                            Pickable::IGNORE,
                        ))
                        .with_children(|tag| {
                            tag.spawn(body_text(inspected, 12.0, INK_DARK));
                        });
                }

                // Unobtrusive bottom-right map hint + interactive +/-/Reset zoom controls (`B35`).
                let zoom_pct = if is_local {
                    (state.local_map_zoom * 100.0).round() as i32
                } else {
                    (state.world_map_zoom * 100.0).round() as i32
                };
                let right_label = if is_local {
                    let realm = if snap.in_interior {
                        "Local Interior"
                    } else {
                        "Local Area"
                    };
                    format!("{realm}  |  {zoom_pct}%")
                } else {
                    format!("{zoom_pct}%  |  Click Marker: Travel")
                };
                canvas
                    .spawn((
                        Node {
                            position_type: PositionType::Absolute,
                            right: Val::Px(14.0),
                            bottom: Val::Px(12.0),
                            flex_direction: FlexDirection::Row,
                            align_items: AlignItems::Center,
                            column_gap: Val::Px(4.0),
                            padding: UiRect::axes(Val::Px(6.0), Val::Px(3.0)),
                            border: UiRect::all(Val::Px(1.0)),
                            ..default()
                        },
                        BorderColor::all(BORDER_BRONZE),
                        BackgroundColor(PAGE_HIGHLIGHT.with_alpha(0.86)),
                    ))
                    .with_children(|bar| {
                        for (lbl, delta) in [("-", -1i8), ("1:1", 0i8), ("+", 1i8)] {
                            bar.spawn((
                                Node {
                                    padding: UiRect::axes(Val::Px(6.0), Val::Px(1.0)),
                                    border: UiRect::all(Val::Px(1.0)),
                                    ..default()
                                },
                                BorderColor::all(BORDER_WOOD),
                                BackgroundColor(PAGE_FILL_INNER),
                                MapZoomButton { delta, is_local },
                                Pickable::default(),
                            ))
                            .with_children(|b| {
                                b.spawn(body_text(lbl, 11.0, INK_DARK));
                            })
                            .observe(on_map_zoom_click);
                        }
                        bar.spawn(body_text(right_label, 11.0, INK_DARK));
                    });
            });

        // Real bronze map border overlays (`MAP_BORDER_TOP/BOTTOM/LEFT/RIGHT`).
        frame
            .spawn((
                Node {
                    position_type: PositionType::Absolute,
                    left: Val::Px(0.0),
                    right: Val::Px(0.0),
                    top: Val::Px(0.0),
                    height: Val::Px(16.0),
                    ..default()
                },
                Pickable::IGNORE,
            ))
            .with_children(|b| spawn_bsa_bg_or_load(b, bsa, paths::MAP_BORDER_TOP, Color::WHITE));
        frame
            .spawn((
                Node {
                    position_type: PositionType::Absolute,
                    left: Val::Px(0.0),
                    right: Val::Px(0.0),
                    bottom: Val::Px(0.0),
                    height: Val::Px(14.0),
                    ..default()
                },
                Pickable::IGNORE,
            ))
            .with_children(|b| spawn_bsa_bg_or_load(b, bsa, paths::MAP_BORDER_BOTTOM, Color::WHITE));
        frame
            .spawn((
                Node {
                    position_type: PositionType::Absolute,
                    left: Val::Px(0.0),
                    top: Val::Px(0.0),
                    bottom: Val::Px(0.0),
                    width: Val::Px(14.0),
                    ..default()
                },
                Pickable::IGNORE,
            ))
            .with_children(|b| spawn_bsa_bg_or_load(b, bsa, paths::MAP_BORDER_LEFT, Color::WHITE));
        frame
            .spawn((
                Node {
                    position_type: PositionType::Absolute,
                    right: Val::Px(0.0),
                    top: Val::Px(0.0),
                    bottom: Val::Px(0.0),
                    width: Val::Px(14.0),
                    ..default()
                },
                Pickable::IGNORE,
            ))
            .with_children(|b| spawn_bsa_bg_or_load(b, bsa, paths::MAP_BORDER_RIGHT, Color::WHITE));
    });
}

/// Active Quest (`ref_19.jpg`), Current Quests, and Completed Quests spread across both pages.
fn draw_bsa_quest_spread(
    p: &mut ChildSpawnerCommands,
    snap: &JournalMapSnapshot,
    state: &OblivionMenuState,
    kit: &OblivionUiKit,
    bsa: &OblivionBsaAssets,
    sub_tab: JournalSubTab,
) {
    let filter = match sub_tab {
        JournalSubTab::ActiveQuest => QuestFilter::Active,
        JournalSubTab::CurrentQuests => QuestFilter::Current,
        JournalSubTab::CompletedQuests => QuestFilter::Completed,
        _ => state.quest_filter,
    };
    let filtered = snap.filtered_quests(filter);

    // Active Quest (`ref_19.jpg` / `D125`): header banner left + `Map` button right,
    // followed by full-width narrative that flows naturally across the book fold with
    // zero raw `Stage N` metadata clutter.
    if sub_tab == JournalSubTab::ActiveQuest {
        p.spawn(Node {
            width: Val::Percent(100.0),
            flex_grow: 1.0,
            min_height: Val::Px(0.0),
            flex_direction: FlexDirection::Column,
            row_gap: Val::Px(12.0),
            padding: UiRect::axes(Val::Px(10.0), Val::Px(6.0)),
            overflow: Overflow::clip(),
            ..default()
        })
        .with_children(|col| {
            // Active quest title banner (`Map` button now sits directly on the top heading row).
            if let Some(q) = filtered.first() {
                col.spawn(Node {
                    width: Val::Percent(56.0),
                    flex_direction: FlexDirection::Column,
                    align_items: AlignItems::FlexStart,
                    ..default()
                })
                .with_children(|left_hdr| {
                    spawn_quest_title_banner(left_hdr, kit, bsa, q, &snap.date_time);
                });
            }

            // Cross-fold narrative body spanning both pages (`ref_19.jpg`, `T107`).
            if let Some(q) = filtered.first() {
                if q.history.is_empty() {
                    let body = if q.log_text.trim().is_empty() {
                        "Check the map marker for your next objective."
                    } else {
                        q.log_text.as_str()
                    };
                    col.spawn(body_text(body, 18.0, INK_DARK));
                } else {
                    for (i, (_st_num, text)) in q.history.iter().enumerate() {
                        if i > 0 {
                            spawn_rule(col);
                        }
                        col.spawn(body_text(
                            text,
                            if i == 0 { 18.0 } else { 16.0 },
                            if i == 0 { INK_DARK } else { INK_BODY },
                        ));
                    }
                }
            } else {
                col.spawn(Node {
                    width: Val::Percent(55.0),
                    flex_grow: 1.0,
                    flex_direction: FlexDirection::Column,
                    align_items: AlignItems::Center,
                    justify_content: JustifyContent::Center,
                    row_gap: Val::Px(6.0),
                    ..default()
                })
                .with_children(|empty| {
                    spawn_title(empty, kit, "No Journal Entries", 20.0, INK_MUTED);
                    empty.spawn(body_text(
                        "Select a quest under Current Quests to track it.",
                        15.0,
                        INK_MUTED,
                    ));
                });
            }
        });
        return;
    }

    p.spawn(Node {
        width: Val::Percent(100.0),
        flex_grow: 1.0,
        min_height: Val::Px(0.0),
        flex_direction: FlexDirection::Row,
        column_gap: Val::Px(28.0),
        overflow: Overflow::clip(),
        ..default()
    })
    .with_children(|spread| {
        // Left page: Active Quest banner + log (`ref_19.jpg`) OR scrollable quest list.
        spread
            .spawn(Node {
                width: Val::Percent(53.0),
                height: Val::Percent(100.0),
                flex_direction: FlexDirection::Column,
                row_gap: Val::Px(10.0),
                padding: UiRect::axes(Val::Px(8.0), Val::Px(6.0)),
                overflow: Overflow::clip(),
                ..default()
            })
            .with_children(|left| {
                if filtered.is_empty() {
                    left.spawn(Node {
                        width: Val::Percent(100.0),
                        flex_grow: 1.0,
                        flex_direction: FlexDirection::Column,
                        align_items: AlignItems::Center,
                        justify_content: JustifyContent::Center,
                        row_gap: Val::Px(6.0),
                        ..default()
                    })
                    .with_children(|empty| {
                        spawn_title(empty, kit, "No Journal Entries", 19.0, INK_MUTED);
                        empty.spawn(body_text(
                            match filter {
                                QuestFilter::Active => "Select a quest under Current Quests to track it.",
                                QuestFilter::Current => "No active player-facing quests recorded yet.",
                                QuestFilter::Completed => "No completed or failed quests yet.",
                            },
                            13.5,
                            INK_MUTED,
                        ));
                    });
                } else if sub_tab == JournalSubTab::ActiveQuest {
                    // Authentic `ref_19.jpg`: single Active Quest banner with real DDS icon + full stage history.
                    let q = filtered[0];
                    spawn_quest_title_banner(left, kit, bsa, q, &snap.date_time);
                    if q.history.is_empty() {
                        let body = if q.log_text.trim().is_empty() {
                            "Check the map marker for your next objective."
                        } else {
                            q.log_text.as_str()
                        };
                        left.spawn(body_text(body, 15.5, INK_BODY));
                    } else {
                        for (i, (st_num, text)) in q.history.iter().take(6).enumerate() {
                            if i > 0 {
                                spawn_rule(left);
                            }
                            left.spawn(body_text(
                                format!("Stage {st_num}"),
                                11.5,
                                INK_MUTED,
                            ));
                            left.spawn(body_text(
                                text,
                                if i == 0 { 15.0 } else { 13.5 },
                                if i == 0 { INK_DARK } else { INK_BODY },
                            ));
                        }
                    }
                } else {
                    const VISIBLE: usize = 7;
                    let clamped = state.quest_selected.min(filtered.len() - 1);
                    let start = clamped.saturating_sub(VISIBLE - 1);
                    for (idx, q) in filtered.iter().enumerate().skip(start).take(VISIBLE) {
                        let is_sel = idx == clamped;
                        let icon_path = quest_fallback_icon_path(&q.title);
                        left.spawn((
                            Node {
                                width: Val::Percent(100.0),
                                min_height: Val::Px(46.0),
                                position_type: PositionType::Relative,
                                flex_direction: FlexDirection::Row,
                                align_items: AlignItems::Center,
                                column_gap: Val::Px(10.0),
                                padding: UiRect::axes(Val::Px(10.0), Val::Px(5.0)),
                                ..default()
                            },
                            QuestRowButton(q.id, idx),
                            Pickable::default(),
                        ))
                        .with_children(|row| {
                            if is_sel {
                                spawn_bsa_bg_or_load(
                                    row,
                                    bsa,
                                    paths::SHARED_PAPER_SELECTOR,
                                    Color::WHITE.with_alpha(0.9),
                                );
                            }
                            spawn_bsa_img_or_load(
                                row,
                                bsa,
                                icon_path,
                                Val::Px(34.0),
                                Val::Px(34.0),
                                Color::WHITE,
                            );
                            row.spawn(Node {
                                flex_direction: FlexDirection::Column,
                                flex_grow: 1.0,
                                ..default()
                            })
                            .with_children(|txt| {
                                txt.spawn(body_text(
                                    &q.title,
                                    14.5,
                                    if q.is_active { MAGICKA_BLUE } else { INK_DARK },
                                ));
                                let status = if q.failed {
                                    "Failed"
                                } else if q.completed {
                                    "Completed"
                                } else if q.is_active {
                                    "Active Quest"
                                } else {
                                    "Current"
                                };
                                txt.spawn(body_text(
                                    format!("{status}  |  Stage {}", q.stage),
                                    11.5,
                                    INK_MUTED,
                                ));
                            });
                        })
                        .observe(super::on_quest_row_click);
                    }
                }
            });

        // Right unfolded page: `Map` button (`ref_19.jpg`) + selected quest detail entry.
        spread
            .spawn(Node {
                width: Val::Percent(44.0),
                height: Val::Percent(100.0),
                flex_direction: FlexDirection::Column,
                row_gap: Val::Px(12.0),
                padding: UiRect::new(Val::Px(10.0), Val::Px(12.0), Val::Px(2.0), Val::Px(10.0)),
                overflow: Overflow::clip(),
                ..default()
            })
            .with_children(|right| {
                // Top-centered real BSA `Map` button matching `ref_19.jpg`.
                right
                    .spawn(Node {
                        width: Val::Percent(100.0),
                        justify_content: JustifyContent::Center,
                        ..default()
                    })
                    .with_children(|row| {
                        row.spawn((
                            Node {
                                width: Val::Px(96.0),
                                height: Val::Px(34.0),
                                position_type: PositionType::Relative,
                                align_items: AlignItems::Center,
                                justify_content: JustifyContent::Center,
                                ..default()
                            },
                            JournalSubTabButton(JournalSubTab::WorldMap),
                            Pickable::default(),
                        ))
                        .with_children(|btn| {
                            super::assets::spawn_bsa_button_inner(
                                btn,
                                bsa,
                                "Map",
                                false,
                                false,
                                INK_DARK,
                            );
                        })
                        .observe(on_journal_sub_tab_click);
                    });

                // Show full quest chronicle (all completed stages) on the right page.
                if sub_tab != JournalSubTab::ActiveQuest {
                    if let Some(q) = filtered
                        .get(state.quest_selected.min(filtered.len().saturating_sub(1)))
                    {
                        spawn_quest_title_banner(right, kit, bsa, q, &snap.date_time);
                        if q.history.is_empty() {
                            let body = if q.log_text.trim().is_empty() {
                                "No additional journal notes recorded for this stage."
                            } else {
                                q.log_text.as_str()
                            };
                            right.spawn(body_text(body, 14.5, INK_BODY));
                        } else {
                            for (i, (st_num, text)) in q.history.iter().take(6).enumerate() {
                                if i > 0 {
                                    spawn_rule(right);
                                }
                                right.spawn(body_text(
                                    format!("Stage {st_num}"),
                                    11.0,
                                    INK_MUTED,
                                ));
                                right.spawn(body_text(
                                    text,
                                    if i == 0 { 14.0 } else { 12.5 },
                                    if i == 0 { INK_DARK } else { INK_BODY },
                                ));
                            }
                        }
                    }
                }
            });
    });
}

/// Real quest icon + title banner (`ref_19.jpg`: `"Two Sides of the Coin"` + date).
fn spawn_quest_title_banner(
    p: &mut ChildSpawnerCommands,
    kit: &OblivionUiKit,
    bsa: &OblivionBsaAssets,
    q: &QuestRow,
    date_time: &str,
) {
    let icon_path = quest_fallback_icon_path(&q.title);
    p.spawn((
        Node {
            min_height: Val::Px(56.0),
            max_width: Val::Percent(100.0),
            align_self: AlignSelf::FlexStart,
            position_type: PositionType::Relative,
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::Center,
            column_gap: Val::Px(10.0),
            padding: UiRect::axes(Val::Px(10.0), Val::Px(6.0)),
            ..default()
        },
        BackgroundColor(Color::srgba(0.62, 0.62, 0.72, 0.30)),
    ))
    .with_children(|banner| {
        spawn_bsa_img_or_load(banner, bsa, icon_path, Val::Px(44.0), Val::Px(44.0), Color::WHITE);
        banner
            .spawn(Node {
                flex_direction: FlexDirection::Column,
                row_gap: Val::Px(2.0),
                ..default()
            })
            .with_children(|txt| {
                spawn_title(txt, kit, &q.title, 24.0, MAGICKA_BLUE);
                txt.spawn(body_text(date_time, 19.5, Color::srgb(0.68, 0.08, 0.06)));
            });
    });
}

// =============================================================================
// Legacy Fallback Entrypoints (preserved for compatibility)
// =============================================================================

/// Backwards-compatible alias for [`draw`].
pub fn draw_journal_map(
    p: &mut ChildSpawnerCommands,
    kit: &OblivionUiKit,
    snap: &JournalMapSnapshot,
    quest_filter: QuestFilter,
    selected: usize,
    map_mode: MapMode,
) {
    draw(p, kit, snap, quest_filter, selected, map_mode);
}

/// Draw the legacy split parchment Map & Quest Journal page.
pub fn draw(
    p: &mut ChildSpawnerCommands,
    kit: &OblivionUiKit,
    snap: &JournalMapSnapshot,
    quest_filter: QuestFilter,
    selected: usize,
    map_mode: MapMode,
) {
    // Main two-pane journal spread.
    p.spawn(Node {
        width: Val::Percent(100.0),
        flex_grow: 1.0,
        min_height: Val::Px(0.0),
        column_gap: Val::Px(12.0),
        overflow: Overflow::clip(),
        ..default()
    })
    .with_children(|spread| {
        // Left page: Quest Ledger.
        spawn_card(spread, Val::Percent(48.0), PAGE_FILL_INNER, |left| {
            left.spawn(Node {
                width: Val::Percent(100.0),
                justify_content: JustifyContent::SpaceBetween,
                align_items: AlignItems::Center,
                ..default()
            })
            .with_children(|hdr| {
                spawn_title(hdr, kit, "Quest Journal", 21.0, INK_DARK);
                hdr.spawn(Node {
                    column_gap: Val::Px(4.0),
                    ..default()
                })
                .with_children(|tabs| {
                    for f in QuestFilter::ALL {
                        let active = f == quest_filter;
                        let count = snap.filtered_quests(f).len();
                        tabs.spawn((
                            Node {
                                padding: UiRect::axes(Val::Px(8.0), Val::Px(3.0)),
                                border: UiRect::all(Val::Px(1.2)),
                                border_radius: BorderRadius::all(Val::Px(2.0)),
                                ..default()
                            },
                            BorderColor::all(if active { BORDER_WOOD } else { BORDER_BRONZE }),
                            BackgroundColor(if active { CRIMSON } else { PAGE_HIGHLIGHT }),
                            QuestFilterButton(f),
                            Pickable::default(),
                        ))
                        .with_children(|b| {
                            b.spawn(body_text(
                                format!("{} ({count})", f.label()),
                                12.5,
                                if active { BADGE_TEXT } else { INK_DARK },
                            ));
                        })
                        .observe(super::on_quest_filter_click);
                    }
                });
            });
            spawn_rule(left);

            let filtered = snap.filtered_quests(quest_filter);
            if filtered.is_empty() {
                left.spawn(Node {
                    width: Val::Percent(100.0),
                    flex_grow: 1.0,
                    flex_direction: FlexDirection::Column,
                    align_items: AlignItems::Center,
                    justify_content: JustifyContent::Center,
                    row_gap: Val::Px(6.0),
                    padding: UiRect::all(Val::Px(16.0)),
                    ..default()
                })
                .with_children(|empty| {
                    spawn_title(empty, kit, "Journal Page Blank", 19.0, INK_MUTED);
                    let msg = if snap.quests.is_empty() {
                        "No quests recorded yet. Speak with citizens or explore Cyrodiil to begin your chronicle."
                    } else {
                        "No quests in this category. Switch between Active, Current, and Completed above."
                    };
                    empty.spawn(body_text(msg, 13.5, INK_MUTED));
                });
            } else {
                const VISIBLE: usize = 6;
                let clamped = selected.min(filtered.len() - 1);
                let start = if clamped >= VISIBLE {
                    clamped + 1 - VISIBLE
                } else {
                    0
                };
                left.spawn(Node {
                    width: Val::Percent(100.0),
                    flex_direction: FlexDirection::Column,
                    row_gap: Val::Px(3.0),
                    ..default()
                })
                .with_children(|list| {
                    for (idx, q) in filtered.iter().enumerate().skip(start).take(VISIBLE) {
                        let is_sel = idx == clamped;
                        list.spawn((
                            Node {
                                width: Val::Percent(100.0),
                                justify_content: JustifyContent::SpaceBetween,
                                align_items: AlignItems::Center,
                                padding: UiRect::axes(Val::Px(8.0), Val::Px(5.0)),
                                border: UiRect::all(Val::Px(if is_sel { 1.2 } else { 0.0 })),
                                border_radius: BorderRadius::all(Val::Px(2.0)),
                                ..default()
                            },
                            BorderColor::all(if is_sel { BORDER_WOOD } else { Color::NONE }),
                            BackgroundColor(if is_sel {
                                ROW_SELECTED
                            } else if idx % 2 == 1 {
                                ROW_ALT
                            } else {
                                Color::NONE
                            }),
                            QuestRowButton(q.id, idx),
                            Pickable::default(),
                        ))
                        .with_children(|r| {
                            let prefix = if q.is_active { "◆ " } else { "" };
                            r.spawn(body_text(
                                format!("{prefix}{}", q.title),
                                14.0,
                                if q.is_active { CRIMSON } else { INK_DARK },
                            ));
                            let status = if q.failed {
                                "Failed"
                            } else if q.completed {
                                "Done"
                            } else {
                                "Active"
                            };
                            r.spawn(body_text(
                                format!("{status} (St. {})", q.stage),
                                12.0,
                                INK_MUTED,
                            ));
                        })
                        .observe(super::on_quest_row_click);
                    }
                });

                spawn_rule(left);
                if let Some(q) = filtered.get(clamped) {
                    left.spawn(Node {
                        width: Val::Percent(100.0),
                        flex_grow: 1.0,
                        flex_direction: FlexDirection::Column,
                        row_gap: Val::Px(4.0),
                        padding: UiRect::all(Val::Px(8.0)),
                        border: UiRect::all(Val::Px(1.0)),
                        border_radius: BorderRadius::all(Val::Px(2.0)),
                        ..default()
                    })
                    .insert(BorderColor::all(BORDER_BRONZE))
                    .insert(BackgroundColor(PAGE_HIGHLIGHT))
                    .with_children(|detail| {
                        detail
                            .spawn(Node {
                                width: Val::Percent(100.0),
                                justify_content: JustifyContent::SpaceBetween,
                                align_items: AlignItems::Center,
                                ..default()
                            })
                            .with_children(|hdr| {
                                detail_title(hdr, &q.title);
                                if q.is_active {
                                    spawn_badge(hdr, "ACTIVE QUEST", CRIMSON, BADGE_TEXT);
                                }
                            });
                        detail.spawn(body_text(&q.log_text, 13.5, INK_BODY));
                    });
                }
            }
        });

        // Right page: Parchment Cartography Frame (World / Local toggle).
        spawn_card(spread, Val::Percent(52.0), PAGE_FILL_INNER, |right| {
            right
                .spawn(Node {
                    width: Val::Percent(100.0),
                    justify_content: JustifyContent::SpaceBetween,
                    align_items: AlignItems::Center,
                    ..default()
                })
                .with_children(|hdr| {
                    spawn_title(hdr, kit, map_mode.label(), 21.0, INK_DARK);
                    hdr.spawn(Node {
                        column_gap: Val::Px(4.0),
                        ..default()
                    })
                    .with_children(|modes| {
                        for m in [MapMode::World, MapMode::Local] {
                            let active = m == map_mode;
                            modes
                                .spawn((
                                    Node {
                                        padding: UiRect::axes(Val::Px(10.0), Val::Px(3.0)),
                                        border: UiRect::all(Val::Px(1.2)),
                                        border_radius: BorderRadius::all(Val::Px(2.0)),
                                        ..default()
                                    },
                                    BorderColor::all(if active { BORDER_WOOD } else { BORDER_BRONZE }),
                                    BackgroundColor(if active { MAGICKA_BLUE } else { PAGE_HIGHLIGHT }),
                                    MapModeButton(m),
                                    Pickable::default(),
                                ))
                                .with_children(|b| {
                                    b.spawn(body_text(
                                        m.label(),
                                        12.5,
                                        if active { BADGE_TEXT } else { INK_DARK },
                                    ));
                                })
                                .observe(super::on_map_mode_click);
                        }
                    });
                });
            spawn_rule(right);

            right
                .spawn((
                    Node {
                        width: Val::Percent(100.0),
                        flex_grow: 1.0,
                        position_type: PositionType::Relative,
                        border: UiRect::all(Val::Px(2.0)),
                        border_radius: BorderRadius::all(Val::Px(3.0)),
                        overflow: Overflow::clip(),
                        ..default()
                    },
                    BorderColor::all(BORDER_WOOD),
                    BackgroundColor(if map_mode == MapMode::World {
                        PAGE_EDGE
                    } else {
                        PAGE_HIGHLIGHT
                    }),
                ))
                .with_children(|canvas| {
                    for frac in [20.0, 40.0, 60.0, 80.0] {
                        canvas.spawn((
                            Node {
                                position_type: PositionType::Absolute,
                                left: Val::Percent(frac),
                                top: Val::Px(0.0),
                                width: Val::Px(1.0),
                                height: Val::Percent(100.0),
                                ..default()
                            },
                            BackgroundColor(MAP_GRID),
                        ));
                        canvas.spawn((
                            Node {
                                position_type: PositionType::Absolute,
                                left: Val::Px(0.0),
                                top: Val::Percent(frac),
                                width: Val::Percent(100.0),
                                height: Val::Px(1.0),
                                ..default()
                            },
                            BackgroundColor(MAP_GRID),
                        ));
                    }

                    canvas.spawn((
                        Node {
                            position_type: PositionType::Absolute,
                            left: Val::Px(0.0),
                            top: Val::Px(0.0),
                            width: Val::Percent(100.0),
                            height: Val::Px(10.0),
                            ..default()
                        },
                        BackgroundColor(PAGE_FOLD.with_alpha(0.35)),
                    ));
                    canvas.spawn((
                        Node {
                            position_type: PositionType::Absolute,
                            left: Val::Px(0.0),
                            bottom: Val::Px(0.0),
                            width: Val::Percent(100.0),
                            height: Val::Px(10.0),
                            ..default()
                        },
                        BackgroundColor(PAGE_FOLD.with_alpha(0.35)),
                    ));

                    for (txt, left, right_v, top, bottom) in [
                        ("N", Val::Percent(49.0), Val::Auto, Val::Px(6.0), Val::Auto),
                        ("S", Val::Percent(49.0), Val::Auto, Val::Auto, Val::Px(6.0)),
                        ("W", Val::Px(8.0), Val::Auto, Val::Percent(47.0), Val::Auto),
                        ("E", Val::Auto, Val::Px(8.0), Val::Percent(47.0), Val::Auto),
                    ] {
                        canvas
                            .spawn(Node {
                                position_type: PositionType::Absolute,
                                left,
                                right: right_v,
                                top,
                                bottom,
                                ..default()
                            })
                            .with_children(|n| {
                                n.spawn(body_text(txt, 14.0, CRIMSON));
                            });
                    }

                    for pin in &snap.markers {
                        canvas.spawn((
                            Node {
                                position_type: PositionType::Absolute,
                                left: Val::Percent(pin.u * 100.0 - 1.5),
                                top: Val::Percent(pin.v * 100.0 - 1.5),
                                width: Val::Px(9.0),
                                height: Val::Px(9.0),
                                border: UiRect::all(Val::Px(1.0)),
                                border_radius: BorderRadius::MAX,
                                ..default()
                            },
                            BorderColor::all(BORDER_WOOD),
                            BackgroundColor(if pin.discovered { GOLD_ACCENT } else { INK_MUTED }),
                        ));
                    }

                    canvas.spawn((
                        Node {
                            position_type: PositionType::Absolute,
                            left: Val::Percent(48.5),
                            top: Val::Percent(48.0),
                            width: Val::Px(14.0),
                            height: Val::Px(14.0),
                            border: UiRect::all(Val::Px(1.5)),
                            border_radius: BorderRadius::MAX,
                            align_items: AlignItems::Center,
                            justify_content: JustifyContent::Center,
                            ..default()
                        },
                        BorderColor::all(BADGE_TEXT),
                        BackgroundColor(CRIMSON),
                    ));

                    canvas
                        .spawn((
                            Node {
                                position_type: PositionType::Absolute,
                                left: Val::Percent(18.0),
                                width: Val::Percent(64.0),
                                bottom: Val::Px(26.0),
                                padding: UiRect::axes(Val::Px(10.0), Val::Px(4.0)),
                                border: UiRect::all(Val::Px(1.2)),
                                border_radius: BorderRadius::all(Val::Px(3.0)),
                                justify_content: JustifyContent::Center,
                                ..default()
                            },
                            BorderColor::all(BORDER_BRONZE),
                            BackgroundColor(PAGE_HIGHLIGHT.with_alpha(0.92)),
                        ))
                        .with_children(|b| {
                            let scope = if snap.in_interior && map_mode == MapMode::Local {
                                "Interior"
                            } else if snap.is_shivering_isles {
                                "Shivering Isles"
                            } else {
                                "Cyrodiil"
                            };
                            b.spawn(body_text(
                                format!(
                                    "{} - {} ({} markers)",
                                    snap.location_name,
                                    scope,
                                    snap.markers.len()
                                ),
                                13.0,
                                INK_DARK,
                            ));
                        });
                });

            right
                .spawn(Node {
                    width: Val::Percent(100.0),
                    justify_content: JustifyContent::SpaceBetween,
                    align_items: AlignItems::Center,
                    ..default()
                })
                .with_children(|foot| {
                    foot.spawn(body_text(
                        format!(
                            "Pos: ({:.0}, {:.0}, {:.0})",
                            snap.player_coords[0], snap.player_coords[1], snap.player_coords[2]
                        ),
                        12.5,
                        INK_MUTED,
                    ));
                    foot.spawn(body_text(&snap.date_time, 12.5, FATIGUE_GREEN));
                });
        });
    });
}

fn detail_title(p: &mut ChildSpawnerCommands, title: &str) {
    p.spawn(body_text(title, 15.0, INK_DARK));
}

#[cfg(test)]
mod w16_desktop_tests {
    use super::*;

    #[test]
    fn world_map_crop_shares_single_transform_between_bg_and_pins() {
        let crop = WorldMapCrop::for_map(0.5, 0.5, true);
        assert!((crop.zoom_span - 0.26).abs() < 1e-6);
        let (u, v) = crop.remap(0.5, 0.5);
        assert!((u - 0.5).abs() < 1e-4);
        assert!((v - 0.5).abs() < 1e-4);
        let (left, top, w, h) = crop.bg_rect_pct();
        assert!(left < 0.0 && top < 0.0 && w > 100.0 && h > w);
    }
}
