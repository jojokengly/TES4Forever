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
    format_tamrielic_date, map_marker_icon_path_for_tnam, normalize_quest_icon_path,
    normalize_world_map_icon_path, paths, OblivionBsaAssets,
};
use super::style::{
    body_text, spawn_badge, spawn_card, spawn_rule, spawn_title, OblivionUiKit, BADGE_TEXT,
    BORDER_BRONZE, BORDER_WOOD, CRIMSON, FATIGUE_GREEN, GOLD_ACCENT, INK_BODY, INK_DARK,
    INK_MUTED, MAGICKA_BLUE, MAP_GRID, PAGE_EDGE, PAGE_FILL_INNER, PAGE_FOLD, PAGE_HIGHLIGHT,
    ROW_ALT, ROW_SELECTED,
};
use super::submenus::{spawn_bsa_bg_or_load, spawn_bsa_bg_with_fallbacks, spawn_bsa_img_or_load};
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

// Bounds require visiting every fixed collider. Recompute only after
// travel or when the loaded reference set changes.
struct InteriorBounds {
    stamp: (u32, u64, u64),
    corners: Option<(Vec2, Vec2)>,
}

/// Cached raycasted cell floorplan / local terrain outline for Oblivion's Local Map.
#[derive(Resource, Default)]
pub struct OblivionLocalMapCache {
    outline: Option<nvf_play::pipboy::data::outline::Outline>,
    extent: Vec2,
    bounds: Option<InteriorBounds>,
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
        // A player-centred sample alone clips distant rooms. Include the
        // loaded interior collision bounds with a bounded ray budget.
        let mut window = Vec2::new(256.0, 176.0);
        let mut centre = Vec2::new(p.feet[0], p.feet[1]);
        if let (Some(cell), Some(scene)) = (loc.interior, phys.as_deref()) {
            let stamp = (cell, scene.travel_serial, scene.refs_built);
            if self.bounds.as_ref().is_none_or(|cached| cached.stamp != stamp) {
                self.bounds = Some(InteriorBounds {
                    stamp,
                    corners: scene.world.fixed_bounds().map(|(lo, hi)| {
                        (Vec2::new(lo[0], lo[1]), Vec2::new(hi[0], hi[1]))
                    }),
                });
            }
            if let Some((lo, hi)) = self.bounds.as_ref().and_then(|cached| cached.corners) {
                let lo = lo.min(centre);
                let hi = hi.max(centre);
                let area = (hi - lo) / INTERIOR_SCALE;
                if area.is_finite() && lo.midpoint(hi).is_finite() {
                    centre = lo.midpoint(hi);
                    window = window.max(area);
                }
            }
        }
        let scale = if loc.interior.is_some() {
            INTERIOR_SCALE
        } else {
            24.0
        };
        // Keep the ray count bounded on large interiors. Widen the
        // sample spacing rather than discarding rooms past the budget.
        let stride = (window.max_element() / 1536.).max(1.);
        let window = window / stride;
        let key = Outline::key_for(
            loc.interior,
            loc.world,
            centre.to_array(),
            p.feet[2],
            window,
            scale,
        );
        if self.extent != window * stride || self.outline.as_ref().is_none_or(|o| o.key != key) {
            self.extent = window * stride;
            self.lands.clear();
            let mut o = Outline::new_scaled(
                loc.interior,
                loc.world,
                centre.to_array(),
                p.feet[2],
                window,
                scale,
                if loc.interior.is_some() && window.max_element() <= 768. { 4 } else { 2 },
            );
            if loc.interior.is_some() {
                o.step *= stride;
                o.origin = [
                    centre.x - o.size[0] as f32 * o.step * 0.5,
                    centre.y + o.size[1] as f32 * o.step * 0.5,
                ];
            }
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
            if let Some(handle) = self.image.as_ref().filter(|h| images.contains(h.id())) {
                if let Some(mut image) = images.get_mut(handle) {
                    *image = o.picture();
                }
            } else {
                self.image = Some(images.add(o.picture()));
                self.revision = self.revision.wrapping_add(1);
            }
            self.origin = o.origin;
            self.span = [o.size[0] as f32 * o.step, o.size[1] as f32 * o.step];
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
    /// Normalized worldspace map texture path from winning `WRLD.ICON` (or `WNAM` parent).
    pub world_map_path: Option<String>,
    /// Winning `WRLD.FULL` display name for the active worldspace (used as realm label).
    pub world_map_name: Option<String>,
    /// Winning `WRLD.MNAM` usable image dimensions `[width, height]`.
    pub world_map_usable: Option<[f32; 2]>,
    /// Winning `WRLD.MNAM` cell bounds `(nw, se)`.
    pub world_map_bounds: Option<([i32; 2], [i32; 2])>,
    /// Vertical fraction of the world map texture containing drawn map content (`0.1..=1.0`),
    /// derived strictly from winning `WRLD.MNAM` usable dimensions.
    pub world_map_content_v: f32,
    /// Per-quest normalized icon texture paths from `QUST.ICON`, keyed by quest FormID.
    pub quest_icons: std::collections::BTreeMap<FormId, String>,
    /// Normalized player position `(u, v)` in `[0.0, 1.0]` on the active map texture.
    pub player_u: f32,
    pub player_v: f32,
    /// Parallel `REFR` FormIDs for [`Self::markers`] to enable live map-click fast travel.
    pub marker_forms: Vec<Option<u32>>,
    /// Evaluated active-quest target references from the unified active quest
    /// (never matched by display name or title text).
    pub quest_target_refs: std::collections::BTreeSet<u32>,
    /// Independent evaluated quest target pins (including moving actors and first
    /// connecting doors for interior/cross-space targets), decoupled from location markers.
    pub quest_target_pins: Vec<QuestTargetPin>,
    /// Per-marker fast-travel rights parallel to [`Self::markers`] (`ShowMap` / discovery).
    pub marker_can_travel: Vec<bool>,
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
            world_map_path: None,
            world_map_name: None,
            world_map_usable: None,
            world_map_bounds: None,
            world_map_content_v: 1.0,
            quest_icons: std::collections::BTreeMap::new(),
            player_u: 0.5,
            player_v: 0.5,
            marker_forms: Vec::new(),
            quest_target_refs: std::collections::BTreeSet::new(),
            quest_target_pins: Vec::new(),
            marker_can_travel: Vec::new(),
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

#[cfg(test)]
mod b136_tests {
    use super::*;

    #[test]
    fn b136_marker_priority_is_structural_and_ignores_english_names() {
        assert_eq!(marker_priority(true, false), 0);
        assert_eq!(marker_priority(true, true), 0);
        assert_eq!(marker_priority(false, true), 1);
        assert_eq!(marker_priority(false, false), 2);
    }

    #[test]
    fn b136_quest_target_pin_keeps_world_and_local_uvs_independent() {
        let pin = QuestTargetPin {
            quest: FormId(0x1001),
            target: FormId(0x2001),
            door: None,
            pos: [1000.0, 2000.0, 0.0],
            u: 0.42,
            v: 0.63,
            local_u: None,
            local_v: None,
        };
        assert_eq!((pin.u, pin.v), (0.42, 0.63));
        assert_eq!((pin.local_u, pin.local_v), (None, None));
    }
}

/// Winning `WRLD` map metadata decoded strictly from the load order (`ICON`, `FULL`, `MNAM`,
/// and `WNAM`/`PNAM` inheritance) with zero worldspace identity checks.
#[derive(Clone, Debug, PartialEq)]
pub struct ResolvedWorldMap {
    pub texture_path: String,
    pub display_name: Option<String>,
    pub usable: [f32; 2],
    pub nw: [i32; 2],
    pub se: [i32; 2],
    pub content_v: f32,
}

/// Computes the vertical drawn-content fraction of a world map texture from winning
/// `WRLD.MNAM` usable dimensions `[usable_w, usable_h]`.
///
/// Square textures with shorter usable height (e.g. `2048×1675`) report `usable_h / usable_w`
/// (`~0.818`); square full-height maps (e.g. `1024×1024`) report `1.0`.
pub fn world_map_content_v(usable: [f32; 2]) -> f32 {
    if usable[0].is_finite()
        && usable[1].is_finite()
        && usable[0] > 0.0
        && usable[1] > 0.0
        && usable[1] < usable[0]
    {
        (usable[1] / usable[0]).clamp(0.1, 1.0)
    } else {
        1.0
    }
}

/// Ordered world-map texture fallback chain [design: neutral blank parchment fallback
/// when `WRLD.ICON` or its DDS is absent]. Never falls back to a content-specific world map.
pub fn world_map_dds_candidates(world_map_path: Option<&str>) -> [&str; 3] {
    let primary = world_map_path
        .filter(|p| !p.trim().is_empty())
        .unwrap_or(paths::MAP_LOCAL_PAPER);
    [primary, paths::MAP_LOCAL_PAPER, paths::MAP_MAIN_PAGE]
}

/// Returns the first candidate path whose `load` returns `Some(T)` along with that path
/// [design: neutral blank parchment fallback when WRLD.ICON or its DDS is absent].
pub(crate) fn resolve_first_map_texture<'a, T>(
    candidates: impl IntoIterator<Item = &'a str>,
    mut load: impl FnMut(&str) -> Option<T>,
) -> Option<(&'a str, T)> {
    candidates.into_iter().find_map(|p| load(p).map(|v| (p, v)))
}

fn resolve_world_map_root_id(
    lo: &fnv_esm::LoadOrder,
    schema: &fnv_esm::Schema,
    world_id: u32,
) -> Option<u32> {
    let mut root = world_id;
    let mut visited = std::collections::HashSet::new();
    loop {
        if !visited.insert(root) {
            return None;
        }
        let (pi, rec) = fnv_world::fields::winner(lo, root)?;
        if &rec.header.sig != b"WRLD" {
            return None;
        }
        let fields = fnv_world::fields::Fields::new(rec, pi, schema).ok()?;
        let uses_parent_map = fields
            .raw(b"PNAM")
            .and_then(|s| s.data.get(..2))
            .is_some_and(|b| u16::from_le_bytes([b[0], b[1]]) & 0x04 != 0);
        if !uses_parent_map {
            return Some(root);
        }
        let Some(parent) = fields.formid(b"WNAM", lo) else {
            return Some(root);
        };
        root = parent;
    }
}

/// Decodes winning `WRLD` map texture path, display name, usable dimensions, bounds, and
/// content ratio strictly from `lo` and `schema` (honoring load-order overrides and `WNAM`
/// parent inheritance).
pub fn resolve_world_map_metadata(
    lo: &fnv_esm::LoadOrder,
    schema: &fnv_esm::Schema,
    world_id: u32,
) -> Option<ResolvedWorldMap> {
    let display_name = fnv_world::fields::winner(lo, world_id).and_then(|(pi, rec)| {
        let fields = fnv_world::fields::Fields::new(rec, pi, schema).ok()?;
        let sub = fields.raw(b"FULL")?;
        let name = fnv_util::text::decode_z(&sub.data);
        let trimmed = name.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_string())
    });
    if let Some(wm) = nvf_play::pipboy::data::read::world_map(lo, schema, world_id) {
        let texture_path = normalize_world_map_icon_path(Some(&wm.texture))?;
        let content_v = world_map_content_v(wm.usable);
        return Some(ResolvedWorldMap {
            texture_path,
            display_name,
            usable: wm.usable,
            nw: wm.nw,
            se: wm.se,
            content_v,
        });
    }
    // Fallback when the effective map root (following `WNAM` while `PNAM & 0x04` is set)
    // provides `ICON` without `MNAM`.
    let root_id = resolve_world_map_root_id(lo, schema, world_id)?;
    let (pi, rec) = fnv_world::fields::winner(lo, root_id)?;
    let fields = fnv_world::fields::Fields::new(rec, pi, schema).ok()?;
    let sub = fields.raw(b"ICON")?;
    let txt = fnv_util::text::decode_z(&sub.data);
    let texture_path = normalize_world_map_icon_path(Some(&txt))?;
    Some(ResolvedWorldMap {
        texture_path,
        display_name,
        usable: [0.0, 0.0],
        nw: [0, 0],
        se: [0, 0],
        content_v: 1.0,
    })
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
    pub fn for_map(player_u: f32, player_v: f32, regional_zoom: bool) -> Self {
        Self::with_view(player_u, player_v, regional_zoom, 1.0, [0.0, 0.0])
    }

    pub fn with_view(
        player_u: f32,
        player_v: f32,
        regional_zoom: bool,
        zoom: f32,
        pan: [f32; 2],
    ) -> Self {
        Self::with_content_v(
            player_u,
            player_v,
            if regional_zoom { 0.26 } else { 1.0 },
            if regional_zoom { CYRODIIL_CONTENT_V } else { 1.0 },
            zoom,
            pan,
        )
    }

    /// Record-driven world map crop parameterized strictly by winning `WRLD.MNAM`
    /// bounds and vertical content ratio (zero hardcoded worldspace switches).
    pub fn from_map_metadata(
        player_u: f32,
        player_v: f32,
        content_v: f32,
        bounds: Option<([i32; 2], [i32; 2])>,
        zoom: f32,
        pan: [f32; 2],
    ) -> Self {
        let large_world = bounds.is_some_and(|(nw, se)| {
            let across = (se[0] - nw[0] + 1).max(1);
            let down = (nw[1] - se[1] + 1).max(1);
            across >= 64 || down >= 64
        });
        let base_span = if large_world { 0.26 } else { 1.0 };
        Self::with_content_v(player_u, player_v, base_span, content_v, zoom, pan)
    }

    pub fn with_content_v(
        player_u: f32,
        player_v: f32,
        base_span: f32,
        content_v: f32,
        zoom: f32,
        pan: [f32; 2],
    ) -> Self {
        let base = if base_span.is_finite() && base_span > 0.0 {
            base_span.clamp(0.08, 1.0)
        } else {
            1.0
        };
        let cv = if content_v.is_finite() && content_v > 0.0 {
            content_v.clamp(0.1, 1.0)
        } else {
            1.0
        };
        let z = if zoom.is_finite() && zoom > 0.0 {
            zoom.clamp(0.26, 4.0)
        } else {
            1.0
        };
        let zoom_span = (base / z).clamp(0.08, 1.0);
        let max_off = (1.0 - zoom_span).max(0.0);
        let crop_u0 = if zoom_span < 0.999 {
            (player_u + pan[0] - zoom_span * 0.5).clamp(0.0, max_off)
        } else {
            0.0
        };
        let crop_v0 = if zoom_span < 0.999 {
            (player_v + pan[1] - zoom_span * 0.5).clamp(0.0, max_off)
        } else {
            0.0
        };
        Self {
            zoom_span,
            crop_u0,
            crop_v0,
            content_v: cv,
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

impl From<LocalMapCrop> for WorldMapCrop {
    fn from(c: LocalMapCrop) -> Self {
        Self { zoom_span:c.zoom_span, crop_u0:c.crop_u0, crop_v0:c.crop_v0, content_v:1. }
    }
}

impl LocalMapCrop {
    pub fn with_view(player_u: f32, player_v: f32, zoom: f32, pan: [f32; 2]) -> Self {
        let z = if zoom.is_finite() && zoom > 0.0 {
            zoom.clamp(0.35, 4.0)
        } else {
            1.0
        };
        let zoom_span = z.recip();
        // At fit the full image is visible. Below fit center the paper
        // rather than stretching a full crop back to the viewport.
        let origin = |player: f32, offset: f32| {
            if zoom_span >= 1. { (1. - zoom_span) * 0.5 }
            else {
                let base=(player - zoom_span * 0.5).clamp(0.,1.-zoom_span);
                (base+offset).clamp(0.,1.-zoom_span)
            }
        };
        let crop_u0 = origin(player_u,pan[0]);
        let crop_v0 = origin(player_v,pan[1]);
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

/// Apply a clamped zoom factor to either the Local Map (`0.35..=4.0`) or World Map (`0.26..=4.0`).
pub fn apply_map_zoom_step(state: &mut OblivionMenuState, is_local: bool, factor: f32) -> bool {
    if !factor.is_finite() || factor <= 0.0 {
        return false;
    }
    if is_local {
        let next = (state.local_map_zoom * factor).clamp(0.35, 4.0);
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
        let span = (1.0 / state.local_map_zoom.clamp(0.35, 4.0)).clamp(0.25, 1.0);
        let max_pan = 1.0 - span;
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

/// Independent map pin for an evaluated quest target (`QSTA`), placed either at the
/// target's live world position or at the first connecting door toward another space.
/// Keeps world-map `(u, v)` and in-bounds local-map `(local_u, local_v)` independent so
/// an active local map cache never hides a world-map pin (`B136`).
#[derive(Clone, Debug, PartialEq)]
pub struct QuestTargetPin {
    pub quest: FormId,
    pub target: FormId,
    pub door: Option<FormId>,
    pub pos: [f32; 3],
    pub u: f32,
    pub v: f32,
    pub local_u: Option<f32>,
    pub local_v: Option<f32>,
}

/// Pure structural priority bucket for map marker display (never English name substrings):
/// active quest target refs first, then discovered markers, then remaining undiscovered pins.
fn marker_priority(is_quest_target: bool, discovered: bool) -> u8 {
    if is_quest_target {
        0
    } else if discovered {
        1
    } else {
        2
    }
}

/// Resolve independent TES4 quest target pins for `active_id` using the same door-graph
/// and live-actor-position logic as the HUD compass (`nvf_play::compass::quest_mark_at`).
/// Uses evaluated `TargetCheck`s when available for `active_id`; falls back to the quest's
/// unconditional `QSTA` definitions during the initial frame before the next poll tick.
#[allow(clippy::too_many_arguments)]
pub fn resolve_tes4_quest_target_pins(
    game: &fnv_game::Game<'_>,
    sim: &nvf_play::sim::SimState,
    loc: &nvf_play::Location,
    active_id: FormId,
    data_state: Option<&nvf_play::pipboy::data::DataState>,
    world_map: Option<&nvf_play::pipboy::data::model::WorldMap>,
    local_cache: Option<&OblivionLocalMapCache>,
    px: f32,
    py: f32,
) -> (std::collections::BTreeSet<u32>, Vec<QuestTargetPin>) {
    let mut target_refs = std::collections::BTreeSet::new();
    let mut pins = Vec::new();
    let candidates: Vec<(FormId, bool)> = if let Some(ds) = data_state {
        let marked: Vec<_> = ds
            .marked_targets()
            .into_iter()
            .filter(|c| c.quest == active_id)
            .map(|c| (c.target, c.ignores_locks))
            .collect();
        if !marked.is_empty() || ds.active_quest(Some(game)) == Some(active_id.0) {
            marked
        } else {
            Vec::new()
        }
    } else {
        Vec::new()
    };
    let targets = if !candidates.is_empty() {
        candidates
    } else if game.is_oblivion() {
        game.data
            .quests
            .get(&active_id)
            .filter(|_| {
                game.quests
                    .get(&active_id)
                    .is_some_and(|s| s.running && !s.completed && !s.failed)
            })
            .map(|def| {
                def.targets
                    .iter()
                    .filter(|t| t.conditions.is_empty())
                    .filter_map(|t| t.target.map(|id| (id, t.ignores_locks)))
                    .collect()
            })
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    if targets.is_empty() {
        return (target_refs, pins);
    }
    let destroyed = game.destroyed_refs();
    let graph = fnv_game::quest_targets::DoorGraph::build(sim.refs);
    let mut routes = std::collections::HashMap::new();
    let span = 65_536.0f32;
    for (target, ignores_locks) in targets {
        target_refs.insert(target.0);
        let Some((pos, door)) = nvf_play::compass::quest_mark_at(
            sim,
            None,
            &destroyed,
            loc,
            &graph,
            &mut routes,
            target,
            None,
            ignores_locks,
        ) else {
            continue;
        };
        if let Some(d) = door {
            target_refs.insert(d.0);
        }
        let (u, v) = if let Some(wm) = world_map {
            let uv = oblivion_map_uv(wm, pos[0], pos[1]);
            if uv[0].is_finite() && uv[1].is_finite() {
                (uv[0].clamp(0.04, 0.96), uv[1].clamp(0.05, 0.95))
            } else {
                (
                    ((pos[0] - px) / span + 0.5).clamp(0.05, 0.95),
                    (0.5 - (pos[1] - py) / span).clamp(0.05, 0.95),
                )
            }
        } else {
            (
                ((pos[0] - px) / span + 0.5).clamp(0.05, 0.95),
                (0.5 - (pos[1] - py) / span).clamp(0.05, 0.95),
            )
        };
        let (local_u, local_v) = match local_cache.and_then(|lc| lc.project_uv(pos[0], pos[1])) {
            Some([cx, cy]) if (0.0..=1.0).contains(&cx) && (0.0..=1.0).contains(&cy) => {
                (Some(cx), Some(cy))
            }
            _ => (None, None),
        };
        pins.push(QuestTargetPin {
            quest: active_id,
            target,
            door,
            pos,
            u,
            v,
            local_u,
            local_v,
        });
    }
    (target_refs, pins)
}

/// Measured fraction of `cyrodiil_resized.dds` occupied by the drawn province map
/// (the bottom ~18.2% is solid-black unused padding). [observed: 05-classic-world-map.png]
pub const CYRODIIL_CONTENT_V: f32 = 0.818;

/// Project a TES4 worldspace coordinate onto the cropped Oblivion map canvas `[0..1, 0..1]`
/// strictly from the winning `WRLD.MNAM` cell bounds and usable dimensions (no hardcoded
/// worldspace switches).
pub(crate) fn oblivion_map_uv(
    wm: &nvf_play::pipboy::data::model::WorldMap,
    x: f32,
    y: f32,
) -> [f32; 2] {
    let [tx, ty] = wm.transform.apply(x, y);
    let across = (wm.se[0] - wm.nw[0] + 1).max(1) as f32;
    let down = (wm.nw[1] - wm.se[1] + 1).max(1) as f32;
    let raw_u = (tx / nvf_play::pipboy::data::model::CELL - wm.nw[0] as f32) / across;
    let raw_v = ((wm.nw[1] + 1) as f32 - ty / nvf_play::pipboy::data::model::CELL) / down;
    let v_scale = world_map_content_v(wm.usable);
    [raw_u, raw_v / v_scale]
}

/// Read live quests, current cell/region name, player position, Tamrielic date,
/// Shivering Isles worldspace detection, discovered + undiscovered map markers, and
/// real Local Map cell floorplan + doors.
#[allow(clippy::too_many_arguments)]
/// Reads non-empty **unconditional** stage log (`CNAM`) entries for `stage_ids` (in caller
/// order) from the winning non-deleted `QUST` record in `lo`. Stage items carrying any `CTDA`
/// condition are excluded so unverified conditional branches never leak into the journal.
/// Winning plugin overrides supersede base records cleanly.
pub(crate) fn read_qust_stage_cnam(
    lo: &fnv_esm::LoadOrder<'_>,
    quest_id: u32,
    stage_ids: &[i32],
) -> Vec<(i32, String)> {
    if stage_ids.is_empty() {
        return Vec::new();
    }
    let Some(def) = lo.index.get(&quest_id).and_then(|defs| defs.last()) else {
        return Vec::new();
    };
    let rec = lo.records[def.plugin as usize][def.ordinal as usize];
    if &rec.header.sig != b"QUST"
        || rec.header.flags & fnv_esm::raw::record_flags::DELETED != 0
    {
        return Vec::new();
    }
    let Ok(subs) = rec.subrecords() else {
        return Vec::new();
    };
    let mut by_stage: std::collections::HashMap<i32, String> = std::collections::HashMap::new();
    let mut cur_stage: Option<i32> = None;
    let mut item_cnam: Option<String> = None;
    let mut item_has_ctda = false;
    let flush = |by_stage: &mut std::collections::HashMap<i32, String>,
                 cur_stage: Option<i32>,
                 item_cnam: &mut Option<String>,
                 item_has_ctda: &mut bool| {
        if let (Some(st), Some(txt)) = (cur_stage, item_cnam.take()) {
            if !*item_has_ctda && !txt.is_empty() {
                by_stage.entry(st).or_insert(txt);
            }
        }
        *item_has_ctda = false;
    };
    for sub in &subs {
        if &sub.sig == b"INDX" && sub.data.len() >= 2 {
            flush(&mut by_stage, cur_stage, &mut item_cnam, &mut item_has_ctda);
            cur_stage = Some(i32::from(i16::from_le_bytes([sub.data[0], sub.data[1]])));
        } else if &sub.sig == b"QSDT" {
            flush(&mut by_stage, cur_stage, &mut item_cnam, &mut item_has_ctda);
        } else if &sub.sig == b"CTDA" || &sub.sig == b"CTDT" {
            item_has_ctda = true;
        } else if &sub.sig == b"CNAM" {
            if item_cnam.is_some() {
                flush(&mut by_stage, cur_stage, &mut item_cnam, &mut item_has_ctda);
            }
            let txt = fnv_util::text::decode_z(&sub.data);
            let trimmed = txt.trim();
            if !trimmed.is_empty() {
                item_cnam = Some(trimmed.to_string());
            }
        }
    }
    flush(&mut by_stage, cur_stage, &mut item_cnam, &mut item_has_ctda);

    let mut out = Vec::new();
    for &st in stage_ids {
        if let Some(txt) = by_stage.get(&st) {
            out.push((st, txt.clone()));
        }
    }
    out.dedup();
    out
}

/// Explicit read-only condition evaluation context so `RunOn::Target` is never
/// silently conflated with `PLAYER_REF` when no dialogue/script target exists.
#[derive(Debug, Clone, Copy)]
struct ReadOnlyCondCtx {
    subject: Option<FormId>,
    target: Option<FormId>,
}

impl ReadOnlyCondCtx {
    fn journal_player() -> Self {
        Self {
            subject: Some(FormId::PLAYER_REF),
            target: None,
        }
    }
}

/// Read-only evaluation of parsed `QUST` stage-item `CTDA`/`CTDT` conditions against
/// live `fnv_game::Game` state. Returns `true` for unconditional entries (`conds.is_empty()`),
/// evaluates standard read-only TES4 condition opcodes via `fnv_game::cond::combine`, and
/// fails closed (`false`) before comparison on any unsupported opcode, missing target/subject,
/// or absent reference/global so unverified conditional branches never leak into the journal.
fn eval_stage_conditions_readonly(
    g: &fnv_game::Game<'_>,
    conds: &[fnv_game::cond::Condition],
    ctx: ReadOnlyCondCtx,
) -> bool {
    if conds.is_empty() {
        return true;
    }
    use fnv_game::cond::{combine, Operand, RunOn};
    use fnv_script::vm::ArgValue;

    let form_arg = |params: &[ArgValue], idx: usize| -> Option<FormId> {
        match params.get(idx)? {
            ArgValue::Value(fnv_script::vm::Value::Ref(id)) => Some(FormId(*id)),
            ArgValue::Value(fnv_script::vm::Value::Num(n)) if *n >= 0.0 => Some(FormId(*n as u32)),
            ArgValue::Int32(n) if *n >= 0 => Some(FormId(*n as u32)),
            ArgValue::Enum(id) => Some(FormId(u32::from(*id))),
            _ => None,
        }
    };
    let int_arg = |params: &[ArgValue], idx: usize| -> Option<i32> {
        match params.get(idx)? {
            ArgValue::Value(fnv_script::vm::Value::Num(n)) => Some(*n as i32),
            ArgValue::Int32(n) => Some(*n),
            ArgValue::Enum(e) => Some(i32::from(*e)),
            _ => None,
        }
    };

    let mut pairs = Vec::with_capacity(conds.len());
    for c in conds {
        let rhs = match c.rhs {
            Operand::Value(v) => v,
            Operand::Global(Some(gid)) => match g.world.global(FormId(gid)) {
                Ok(v) => f64::from(v),
                Err(_) => return false,
            },
            Operand::Global(None) => return false,
        };
        let subject = match c.run_on {
            RunOn::Subject => ctx.subject,
            RunOn::Target => ctx.target,
            RunOn::Reference(Some(r)) => {
                let rid = FormId(r);
                g.world.peek(rid).map(|_| rid)
            }
            _ => None,
        };
        let Some(subject) = subject else {
            // Unverified target, missing subject, or absent reference: reject the
            // stage entry before comparison (never synthesize `0.0`).
            return false;
        };
        let lhs: Option<f64> = match c.opcode() {
            // GetDead (0x102E = 4142)
            4142 => g
                .world
                .peek(subject)
                .map(|_| if g.is_dead(subject) { 1.0 } else { 0.0 }),
            // GetItemCount (0x102F = 4143)
            4143 => form_arg(&c.params, 0).and_then(|item| {
                g.world
                    .peek(subject)
                    .and_then(|r| r.inventory.as_ref())
                    .map(|inv| f64::from(inv.count(item)))
            }),
            // GetQuestRunning (0x1038 = 4152)
            4152 => form_arg(&c.params, 0).and_then(|qid| {
                g.data.quests.contains_key(&qid).then(|| {
                    if g.quests.get(&qid).is_some_and(|q| q.running) {
                        1.0
                    } else {
                        0.0
                    }
                })
            }),
            // GetStage (0x103A = 4154)
            4154 => form_arg(&c.params, 0).and_then(|qid| {
                g.data
                    .quests
                    .contains_key(&qid)
                    .then(|| f64::from(g.quests.get(&qid).map_or(0, |q| q.stage())))
            }),
            // GetStageDone (0x103B = 4155)
            4155 => form_arg(&c.params, 0)
                .zip(int_arg(&c.params, 1))
                .and_then(|(qid, st)| {
                    g.data.quests.contains_key(&qid).then(|| {
                        if g.quests
                            .get(&qid)
                            .is_some_and(|q| q.stages_done.contains(&st))
                        {
                            1.0
                        } else {
                            0.0
                        }
                    })
                }),
            // GetInCell (0x1043 = 4163)
            4163 => form_arg(&c.params, 0).and_then(|cell| {
                g.world
                    .peek(subject)
                    .and_then(|r| r.cell)
                    .map(|cur| if cur == cell { 1.0 } else { 0.0 })
            }),
            // GetIsID (0x1048 = 4168)
            4168 => form_arg(&c.params, 0).and_then(|base| {
                g.world
                    .peek(subject)
                    .map(|r| if r.base == base { 1.0 } else { 0.0 })
            }),
            // GetGlobalValue (0x104A = 4170)
            4170 => form_arg(&c.params, 0)
                .and_then(|gid| g.world.global(gid).ok())
                .map(f64::from),
            // GetLevel (0x1050 = 4176)
            4176 if subject == FormId::PLAYER_REF => g
                .player
                .oblivion
                .as_ref()
                .map(|o| f64::from(o.level)),
            // GetDeadCount (0x1054 = 4180)
            4180 => form_arg(&c.params, 0).and_then(|base| {
                g.data
                    .actors
                    .contains_key(&base)
                    .then(|| f64::from(g.dead_count(base)))
            }),
            _ => None,
        };
        let Some(v) = lhs else {
            return false;
        };
        pairs.push((c.cmp.test(v, rhs), c.or));
    }
    combine(&pairs)
}

/// Evaluates whether a `StageEntry` is eligible for journal display in read-only mode:
/// rejects any entry with undecodable `CTDA`/`CTDT` conditions before evaluating parsed ones.
fn stage_entry_eligible_readonly(
    g: &fnv_game::Game<'_>,
    entry: &fnv_game::quest::StageEntry,
    ctx: ReadOnlyCondCtx,
) -> bool {
    !entry.has_unparsed_conditions && eval_stage_conditions_readonly(g, &entry.conditions, ctx)
}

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
    let mut world = location.map_or(0, |loc| loc.world);
    let mut exterior = snap.player_coords;
    if let Some(loc) = location {
        if let Some(sim) = sim {
            if let Some(cell) = loc.interior {
                let last = script
                    .and_then(|s| s.rt.as_ref())
                    .and_then(|rt| rt.game.gaps.jip3.last_exterior_door);
                if let Some((id, pos)) = super::map_context::exit(sim.refs, FormId(cell), last) {
                    world = id;
                    exterior = pos;
                } else {
                    exterior = [f32::NAN; 3];
                }
            }
            if let Some(pw) = play {
                world = super::map_context::parent(sim.refs, world, |id| {
                    nvf_play::pipboy::data::read::world_map(pw.0.lo, pw.0.schema, id).is_some()
                });
            }
        }
        snap.in_interior = loc.interior.is_some();
        if let Some(pw) = play {
            let name = nvf_play::pipboy::data::place_name(&pw.0, *loc, snap.player_coords);
            if !name.trim().is_empty() {
                snap.location_name = name;
            }
            // Read winning worldspace map metadata (`WRLD.ICON`, `FULL`, `MNAM`, `WNAM` parent).
            if let Some(meta) = resolve_world_map_metadata(pw.0.lo, pw.0.schema, world) {
                snap.world_map_path = Some(meta.texture_path);
                snap.world_map_name = meta.display_name;
                if meta.usable[0] > 0.0 && meta.usable[1] > 0.0 {
                    snap.world_map_usable = Some(meta.usable);
                    snap.world_map_bounds = Some((meta.nw, meta.se));
                }
                snap.world_map_content_v = meta.content_v;
            }
        }
    }

    // Share exact `ForceActiveQuest`-first precedence with `pipboy::data::active_quest`,
    // falling back to an explicit UI selection override when no script/data active quest is set.
    let active_quest_id = script
        .and_then(|s| s.rt.as_ref())
        .and_then(|rt| nvf_play::pipboy::data::active_quest(data_state, &rt.game))
        .or(active_quest_override);
    if let (Some(rt), Some(sim_state), Some(loc), Some(aq)) = (
        script.and_then(|s| s.rt.as_ref()),
        sim,
        location,
        active_quest_id,
    ) {
        let wm = play.and_then(|pw| nvf_play::pipboy::data::read::world_map(pw.0.lo, pw.0.schema, world));
        let (refs, pins) = resolve_tes4_quest_target_pins(
            &rt.game,
            sim_state,
            loc,
            aq,
            data_state,
            wm.as_ref(),
            local_cache,
            snap.player_coords[0],
            snap.player_coords[1],
        );
        snap.quest_target_refs = refs;
        snap.quest_target_pins = pins;
    } else if let Some(ds) = data_state {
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
        let active_id = active_quest_id;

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
                let cond_ctx = ReadOnlyCondCtx::journal_player();
                for st_id in &stage_ids {
                    if let Some(entries) = def.stages.get(st_id) {
                        if let Some(txt) = entries
                            .iter()
                            .filter(|e| stage_entry_eligible_readonly(g, e, cond_ctx))
                            .filter_map(|e| e.log.as_ref().map(|t| t.trim()))
                            .find(|t| !t.is_empty())
                        {
                            history.push((*st_id, txt.to_string()));
                        }
                    }
                }
                if history.is_empty() {
                    if let Some(pw) = play {
                        history = read_qust_stage_cnam(pw.0.lo, qid.0, &stage_ids);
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

            if let Some(pw) = play {
                if let Some((pi, rec)) = fnv_world::fields::winner(pw.0.lo, qid.0) {
                    if let Ok(fields) = fnv_world::fields::Fields::new(rec, pi, pw.0.schema) {
                        if let Some(sub) = fields.raw(b"ICON") {
                            let txt = fnv_util::text::decode_z(&sub.data);
                            if !txt.trim().is_empty() {
                                snap.quest_icons
                                    .insert(qid, normalize_quest_icon_path(Some(&txt)));
                            }
                        }
                    }
                }
            }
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
        let world_map = nvf_play::pipboy::data::read::world_map(pw.0.lo, pw.0.schema, world);
        let [px, py, _] = exterior;
        let span = 65_536.0f32;

        if let Some(ref wm) = world_map {
            let puv = oblivion_map_uv(wm, px, py);
            if puv[0].is_finite() && puv[1].is_finite() {
                snap.player_u = puv[0].clamp(0.05, 0.95);
                snap.player_v = puv[1].clamp(0.05, 0.95);
            }
        }

        let rt_ref = script.and_then(|s| s.rt.as_ref());
        let mut world_markers: Vec<_> =
            nvf_play::pipboy::data::read::markers(pw.0.lo, pw.0.schema, sim_state.refs)
                .into_iter()
                .filter(|m| m.world == world)
                .filter_map(|m| {
                    let is_disc = discovered.is_some_and(|set| set.contains(&m.form));
                    let present = sim_state.present(m.form);
                    let can_travel = nvf_play::pipboy::data::eval_marker_visibility(
                        rt_ref,
                        present,
                        is_disc,
                        &m,
                    )?;
                    let is_qt = snap.quest_target_refs.contains(&m.form);
                    let prio = marker_priority(is_qt, can_travel);
                    let dx = m.pos[0] - px;
                    let dy = m.pos[1] - py;
                    let dist_sq = dx * dx + dy * dy;
                    Some((m, can_travel, prio, dist_sq))
                })
                .collect();

        // Keep quest target pins first, then travelable/discovered markers, then nearest.
        world_markers.sort_by(|a, b| {
            a.2.cmp(&b.2)
                .then_with(|| a.3.partial_cmp(&b.3).unwrap_or(std::cmp::Ordering::Equal))
        });

        for (m, can_travel, _, _) in world_markers {
            let (u, v) = if let Some(ref wm) = world_map {
                let uv = oblivion_map_uv(wm, m.pos[0], m.pos[1]);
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
                discovered: can_travel,
            });
            snap.marker_forms.push(Some(m.form));
            snap.marker_can_travel.push(can_travel);
        }

        let [px, py, _] = snap.player_coords;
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
    match btn.delta.cmp(&0) {
        std::cmp::Ordering::Greater => apply_map_zoom_step(&mut state, btn.is_local, 1.25),
        std::cmp::Ordering::Less => apply_map_zoom_step(&mut state, btn.is_local, 0.80),
        std::cmp::Ordering::Equal => reset_map_view(&mut state, btn.is_local),
    };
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
    _kit: &OblivionUiKit,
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
                    max_width: Val::Percent(92.),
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
                super::submenus::spawn_bsa_bg_cropped(card, Some(bsa), paths::MSG_BG, 0.694, 0.759, Color::WHITE);
                card.spawn((
                    Node {
                        max_width: Val::Percent(100.),
                        ..default()
                    },
                    body_text(&popup.text, 20., INK_DARK).centered(),
                ));
                card.spawn(Node {
                    width: Val::Percent(100.0),
                    flex_direction: FlexDirection::Row,
                    align_items: AlignItems::Center,
                    justify_content: JustifyContent::Center,
                    column_gap: Val::Px(28.0),
                    flex_wrap: FlexWrap::Wrap,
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
        apply_map_zoom_step(&mut state, is_local, factor);
    }

    // Keyboard zoom (`+`/`-`/`0`) and pan (`Arrow` keys).
    if keys.just_pressed(KeyCode::Equal) || keys.just_pressed(KeyCode::NumpadAdd) {
        apply_map_zoom_step(&mut state, is_local, 1.25);
    }
    if keys.just_pressed(KeyCode::Minus) || keys.just_pressed(KeyCode::NumpadSubtract) {
        apply_map_zoom_step(&mut state, is_local, 0.80);
    }
    if keys.just_pressed(KeyCode::Digit0) || keys.just_pressed(KeyCode::Home) {
        reset_map_view(&mut state, is_local);
    }
    let kb_x = (if keys.pressed(KeyCode::ArrowLeft) { 28.0 } else { 0.0 })
        - (if keys.pressed(KeyCode::ArrowRight) { 28.0 } else { 0.0 });
    let kb_y = (if keys.pressed(KeyCode::ArrowUp) { 28.0 } else { 0.0 })
        - (if keys.pressed(KeyCode::ArrowDown) { 28.0 } else { 0.0 });
    if kb_x != 0.0 || kb_y != 0.0 {
        apply_map_pan_delta_in_viewport(&mut state, is_local, kb_x, kb_y, viewport_w, viewport_h);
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
                    apply_map_pan_delta_in_viewport(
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

    // Both maps retain their canvas. Selection state is independent of the crop.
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
        // Omit on World/Local Map views so the unfolded cartography canvas has no center divider.
        if !sub_tab.is_map() {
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
        }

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

/// Filters worldspace map markers by active space/view mode so Interior Local Maps
/// (`in_interior && is_local`) display zero exterior worldspace markers.
pub fn map_markers_for_view(
    in_interior: bool,
    is_local: bool,
    markers: &[MapMarkerPin],
) -> &[MapMarkerPin] {
    if in_interior && is_local {
        &[]
    } else {
        markers
    }
}

/// Whether a local-map teleport door pin should display a permanent inline text badge.
/// Interior exit doors leading outside (`in_interior && door_outside`) keep their clickable
/// door icon without stamping exterior world-region names over the interior floorplan.
pub fn show_local_door_label(in_interior: bool, door_outside: bool) -> bool {
    !(in_interior && door_outside)
}

/// Double-wide World / Local Map canvas framed by real `MAP_BORDER_*` bronze strips.
fn draw_bsa_map_viewport(
    p: &mut ChildSpawnerCommands,
    snap: &JournalMapSnapshot,
    state: &OblivionMenuState,
    bsa: &OblivionBsaAssets,
    is_local: bool,
) {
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
                let map_candidates = if is_local {
                    world_map_dds_candidates(Some(paths::MAP_LOCAL_PAPER))
                } else {
                    world_map_dds_candidates(snap.world_map_path.as_deref())
                };
                // Regional zoomed/panned crop for World Map (`ref_18.jpg` / `T156`):
                // single shared `WorldMapCrop` transform governs background, pins,
                // player arrow, and click hit-testing, driven strictly by winning `WRLD.MNAM`.
                let crop = if is_local {
                    LocalMapCrop::with_view(0.5, 0.5, state.local_map_zoom, state.local_map_pan).into()
                } else {
                    WorldMapCrop::from_map_metadata(
                        snap.player_u,
                        snap.player_v,
                        snap.world_map_content_v,
                        snap.world_map_bounds,
                        state.world_map_zoom,
                        state.world_map_pan,
                    )
                };
                let remap_u = |u: f32| crop.remap(u, 0.0).0;
                let remap_v = |v: f32| crop.remap(0.0, v).1;

                if !is_local {
                    let (bg_left, bg_top, full_w_pct, full_h_pct) = crop.bg_rect_pct();
                    canvas
                        .spawn((
                            super::map_context::Layer::new(snap),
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
                            spawn_bsa_bg_with_fallbacks(crop_node, bsa, &map_candidates, Color::WHITE);
                        });
                } else {
                    spawn_bsa_bg_with_fallbacks(canvas, bsa, &map_candidates, Color::WHITE);
                }

                // Real Local Map rendering: raycasted cell floorplan/terrain outline tinted in
                // warm sepia ink over `MAP_LOCAL_PAPER` + clickable teleport door markers + player arrow.
                if is_local {
                    let layer = super::map_context::Layer::local([0.5, 0.5]);
                    if let Some(ref outline_img) = snap.local_outline {
                        let (bg_left, bg_top, full_w_pct, full_h_pct) = crop.bg_rect_pct();
                        canvas.spawn((
                            layer,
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
                    } else {
                        canvas.spawn((layer, Node { position_type: PositionType::Absolute, ..default() }, Pickable::IGNORE));
                    }
                    for door in snap.local_doors.iter().take(24) {
                        let du = remap_u(door.u);
                        let dv = remap_v(door.v);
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
                                super::map_context::Anchor(door.u, door.v, false),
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
                                if show_local_door_label(snap.in_interior, door.outside) {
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
                                }
                            })
                            .observe(on_local_door_pin_click);
                    }
                } else {
                    // Plot real discovered & undiscovered map markers using TES4 `REFR.TNAM` types
                    // remapped into the regional crop viewport (`D125`).
                    for (idx, pin) in snap.markers.iter().enumerate() {
                        let ru = remap_u(pin.u);
                        let rv = remap_v(pin.v);

                        let icon_path =
                            map_marker_icon_path_for_tnam(pin.kind, &pin.name, pin.discovered);
                        let form = snap.marker_forms.get(idx).copied().flatten();
                        let is_quest_target = form.is_some_and(|f| snap.quest_target_refs.contains(&f));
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
                                    super::map_context::Anchor(pin.u, pin.v, false),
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
                                    super::map_context::Anchor(pin.u, pin.v, false),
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

                // Render independent evaluated quest target pins (`QSTA`) that were not already
                // attached to a location map marker (covers moving actors & door routes, B136).
                // World and local projections stay independent so a local cache never hides a world pin.
                for qpin in &snap.quest_target_pins {
                    let (raw_u, raw_v) = if is_local {
                        let (Some(lu), Some(lv)) = (qpin.local_u, qpin.local_v) else {
                            continue;
                        };
                        (lu, lv)
                    } else {
                        (qpin.u, qpin.v)
                    };
                    let already_on_marker = !is_local
                        && snap.marker_forms.iter().flatten().any(|&f| {
                            f == qpin.target.0 || qpin.door.is_some_and(|d| f == d.0)
                        });
                    if already_on_marker {
                        continue;
                    }
                    let ru = remap_u(raw_u);
                    let rv = remap_v(raw_v);
                    let left_pct = (ru * 100.0).clamp(2.0, 96.0);
                    let top_pct = (rv * 100.0).clamp(3.0, 94.0);
                    let flag_tex = if qpin.door.is_some() {
                        paths::MAP_FLAG_GREEN
                    } else {
                        paths::MAP_FLAG_RED
                    };
                    canvas
                        .spawn((
                            super::map_context::Anchor(raw_u, raw_v, false),
                            Node {
                                position_type: PositionType::Absolute,
                                left: Val::Percent(left_pct),
                                top: Val::Percent(top_pct),
                                width: Val::Px(16.0),
                                height: Val::Px(28.0),
                                margin: UiRect::new(
                                    Val::Px(-8.0),
                                    Val::Auto,
                                    Val::Px(-28.0),
                                    Val::Auto,
                                ),
                                ..default()
                            },
                            Pickable::IGNORE,
                        ))
                        .with_children(|flag| {
                            spawn_bsa_bg_or_load(flag, bsa, flag_tex, Color::WHITE);
                        });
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
                        if is_local {
                            super::map_context::Anchor(snap.local_player_u, snap.local_player_v, true)
                        } else {
                            super::map_context::Anchor(snap.player_u, snap.player_v, true)
                        },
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
                            bottom: Val::Px(16.0),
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
                        bar.spawn((
                            super::map_context::Zoom::new(&right_label, zoom_pct),
                            body_text(right_label, 11.0, INK_DARK),
                        ));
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
                    for (idx, q) in filtered.iter().enumerate() {
                        let is_sel = idx == clamped;
                        let icon_path = snap
                            .quest_icons
                            .get(&q.id)
                            .map(String::as_str)
                            .unwrap_or("textures\\menus\\icons\\quest\\icon_miscellaneous.dds");
                        left.spawn((
                            super::list_window::QuestIndex(idx),
                            Node {
                                display: if (start..start + VISIBLE).contains(&idx) { Display::Flex } else { Display::None },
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
                            row.spawn((super::list_window::Selector(idx), Node {
                                position_type: PositionType::Absolute,
                                width: percent(100), height: percent(100),
                                display: if is_sel { Display::Flex } else { Display::None },
                                ..default()
                            }, Pickable::IGNORE)).with_children(|p| {
                                spawn_bsa_bg_or_load(p, bsa, paths::SHARED_PAPER_SELECTOR, Color::WHITE.with_alpha(0.9));
                            });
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
                    super::list_window::chronicle(right, &filtered, false, &snap.date_time, bsa);
                }
            });
    });
}

/// Real quest icon from `QUST.ICON` (neutral fallback when absent) + title banner.
fn spawn_quest_title_banner(
    p: &mut ChildSpawnerCommands,
    kit: &OblivionUiKit,
    bsa: &OblivionBsaAssets,
    q: &QuestRow,
    date_time: &str,
) {
    let icon_path = "textures\\menus\\icons\\quest\\icon_miscellaneous.dds";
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

                    for pin in map_markers_for_view(snap.in_interior, map_mode == MapMode::Local, &snap.markers) {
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
                            } else {
                                snap.world_map_name
                                    .as_deref()
                                    .unwrap_or(snap.location_name.as_str())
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

    #[test]
    fn w5_read_qust_stage_cnam_resolves_winning_override_and_missing_stage() {
        use fnv_esm::raw::Subrecord;
        let make_qust = |name: &str, masters: &[&str], qid: u32, stages: &[(i16, &str)]| {
            let mut hdr_subs = vec![Subrecord {
                sig: *b"HEDR",
                data: {
                    let mut d = Vec::with_capacity(12);
                    d.extend_from_slice(&0.8f32.to_le_bytes());
                    d.extend_from_slice(&2u32.to_le_bytes());
                    d.extend_from_slice(&0x0000_2000u32.to_le_bytes());
                    d
                },
                extended: false,
            }];
            for m in masters {
                let mut nm = m.as_bytes().to_vec();
                nm.push(0);
                hdr_subs.push(Subrecord { sig: *b"MAST", data: nm, extended: false });
                hdr_subs.push(Subrecord { sig: *b"DATA", data: 0u64.to_le_bytes().to_vec(), extended: false });
            }
            let hdr_payload = fnv_esm::raw::write_subrecords(&hdr_subs);
            let mut bytes = Vec::new();
            bytes.extend_from_slice(b"TES4");
            bytes.extend_from_slice(&(hdr_payload.len() as u32).to_le_bytes());
            bytes.extend_from_slice(&0u32.to_le_bytes());
            bytes.extend_from_slice(&0u32.to_le_bytes());
            bytes.extend_from_slice(&0u32.to_le_bytes());
            bytes.extend_from_slice(&hdr_payload);

            let mut subs = Vec::new();
            subs.push(Subrecord { sig: *b"EDID", data: b"SynthQuest01\0".to_vec(), extended: false });
            for &(idx, text) in stages {
                subs.push(Subrecord { sig: *b"INDX", data: idx.to_le_bytes().to_vec(), extended: false });
                let mut c = text.as_bytes().to_vec();
                c.push(0);
                subs.push(Subrecord { sig: *b"CNAM", data: c, extended: false });
            }
            let payload = fnv_esm::raw::write_subrecords(&subs);
            let mut rec = Vec::new();
            rec.extend_from_slice(b"QUST");
            rec.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            rec.extend_from_slice(&0u32.to_le_bytes());
            rec.extend_from_slice(&qid.to_le_bytes());
            rec.extend_from_slice(&0u32.to_le_bytes());
            rec.extend_from_slice(&payload);

            let grup_size = (20 + rec.len()) as u32;
            bytes.extend_from_slice(b"GRUP");
            bytes.extend_from_slice(&grup_size.to_le_bytes());
            bytes.extend_from_slice(b"QUST");
            bytes.extend_from_slice(&0u32.to_le_bytes());
            bytes.extend_from_slice(&0u32.to_le_bytes());
            bytes.extend_from_slice(&rec);
            fnv_esm::Plugin::parse(&bytes, name.into()).expect("synthetic QUST plugin")
        };

        let base = make_qust("Base.esm", &[], 0x0000_7001, &[(10, "Investigate the ruined tower.")]);
        let ovr = make_qust("Trans.esp", &["Base.esm"], 0x0000_7001, &[(10, "Inspectez la tour en ruines.")]);
        let plugins = [base, ovr];
        let lo = fnv_esm::LoadOrder::new(&plugins).expect("load order");
        assert_eq!(
            read_qust_stage_cnam(&lo, 0x0000_7001, &[10]),
            vec![(10, "Inspectez la tour en ruines.".to_string())]
        );
        // Unreached/absent stage returns empty.
        assert!(read_qust_stage_cnam(&lo, 0x0000_7001, &[99]).is_empty());
    }

    #[test]
    fn w5_r2_read_qust_stage_cnam_excludes_ctda_branches_and_respects_suppression_override() {
        use fnv_esm::raw::Subrecord;
        let build_plugin = |name: &str, masters: &[&str], qid: u32, extra_subs: Vec<Subrecord>| {
            let mut hdr_subs = vec![Subrecord {
                sig: *b"HEDR",
                data: {
                    let mut d = Vec::with_capacity(12);
                    d.extend_from_slice(&0.8f32.to_le_bytes());
                    d.extend_from_slice(&2u32.to_le_bytes());
                    d.extend_from_slice(&0x0000_2000u32.to_le_bytes());
                    d
                },
                extended: false,
            }];
            for m in masters {
                let mut nm = m.as_bytes().to_vec();
                nm.push(0);
                hdr_subs.push(Subrecord { sig: *b"MAST", data: nm, extended: false });
                hdr_subs.push(Subrecord { sig: *b"DATA", data: 0u64.to_le_bytes().to_vec(), extended: false });
            }
            let hdr_payload = fnv_esm::raw::write_subrecords(&hdr_subs);
            let mut bytes = Vec::new();
            bytes.extend_from_slice(b"TES4");
            bytes.extend_from_slice(&(hdr_payload.len() as u32).to_le_bytes());
            bytes.extend_from_slice(&0u32.to_le_bytes());
            bytes.extend_from_slice(&0u32.to_le_bytes());
            bytes.extend_from_slice(&0u32.to_le_bytes());
            bytes.extend_from_slice(&hdr_payload);

            let mut subs = vec![Subrecord { sig: *b"EDID", data: b"SynthCondQuest\0".to_vec(), extended: false }];
            subs.extend(extra_subs);
            let payload = fnv_esm::raw::write_subrecords(&subs);
            let mut rec = Vec::new();
            rec.extend_from_slice(b"QUST");
            rec.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            rec.extend_from_slice(&0u32.to_le_bytes());
            rec.extend_from_slice(&qid.to_le_bytes());
            rec.extend_from_slice(&0u32.to_le_bytes());
            rec.extend_from_slice(&payload);

            let grup_size = (20 + rec.len()) as u32;
            bytes.extend_from_slice(b"GRUP");
            bytes.extend_from_slice(&grup_size.to_le_bytes());
            bytes.extend_from_slice(b"QUST");
            bytes.extend_from_slice(&0u32.to_le_bytes());
            bytes.extend_from_slice(&0u32.to_le_bytes());
            bytes.extend_from_slice(&rec);
            fnv_esm::Plugin::parse(&bytes, name.into()).expect("synthetic QUST plugin")
        };

        // (a) Stage 20 has two mutually exclusive CTDA-gated branches; stage 25 is CTDT-only;
        // stage 26 has mixed CTDA + CTDT branches; stage 30 is unconditional.
        let base_subs = vec![
            Subrecord { sig: *b"INDX", data: 20i16.to_le_bytes().to_vec(), extended: false },
            Subrecord { sig: *b"QSDT", data: vec![0], extended: false },
            Subrecord { sig: *b"CTDA", data: vec![0; 24], extended: false },
            Subrecord { sig: *b"CNAM", data: b"Branch A text.\0".to_vec(), extended: false },
            Subrecord { sig: *b"QSDT", data: vec![0], extended: false },
            Subrecord { sig: *b"CNAM", data: b"Branch B text.\0".to_vec(), extended: false },
            Subrecord { sig: *b"CTDA", data: vec![0; 24], extended: false },
            Subrecord { sig: *b"INDX", data: 25i16.to_le_bytes().to_vec(), extended: false },
            Subrecord { sig: *b"QSDT", data: vec![0], extended: false },
            Subrecord { sig: *b"CTDT", data: vec![0; 20], extended: false },
            Subrecord { sig: *b"CNAM", data: b"CTDT-only branch.\0".to_vec(), extended: false },
            Subrecord { sig: *b"INDX", data: 26i16.to_le_bytes().to_vec(), extended: false },
            Subrecord { sig: *b"QSDT", data: vec![0], extended: false },
            Subrecord { sig: *b"CTDA", data: vec![0; 24], extended: false },
            Subrecord { sig: *b"CNAM", data: b"Mixed CTDA branch.\0".to_vec(), extended: false },
            Subrecord { sig: *b"QSDT", data: vec![0], extended: false },
            Subrecord { sig: *b"CNAM", data: b"Mixed CTDT branch.\0".to_vec(), extended: false },
            Subrecord { sig: *b"CTDT", data: vec![0; 20], extended: false },
            Subrecord { sig: *b"INDX", data: 30i16.to_le_bytes().to_vec(), extended: false },
            Subrecord { sig: *b"QSDT", data: vec![0], extended: false },
            Subrecord { sig: *b"CNAM", data: b"Unconditional stage 30.\0".to_vec(), extended: false },
        ];
        let base_only = [build_plugin("Base.esm", &[], 0x0000_7010, base_subs.clone())];
        let lo_base = fnv_esm::LoadOrder::new(&base_only).expect("base lo");
        // Conditional-only stages (CTDA, CTDT-only, mixed CTDA+CTDT) must NEVER leak.
        assert!(read_qust_stage_cnam(&lo_base, 0x0000_7010, &[20]).is_empty());
        assert!(read_qust_stage_cnam(&lo_base, 0x0000_7010, &[25]).is_empty());
        assert!(read_qust_stage_cnam(&lo_base, 0x0000_7010, &[26]).is_empty());
        // Unconditional stage 30 resolves cleanly.
        assert_eq!(
            read_qust_stage_cnam(&lo_base, 0x0000_7010, &[30]),
            vec![(30, "Unconditional stage 30.".to_string())]
        );

        // (b) Winning override suppresses stage 30's unconditional log cleanly.
        let suppress_subs = vec![
            Subrecord { sig: *b"INDX", data: 30i16.to_le_bytes().to_vec(), extended: false },
            Subrecord { sig: *b"QSDT", data: vec![0], extended: false },
            Subrecord { sig: *b"CNAM", data: b"\0".to_vec(), extended: false },
        ];
        let stacked = [
            build_plugin("Base.esm", &[], 0x0000_7010, base_subs.clone()),
            build_plugin("Suppress.esp", &["Base.esm"], 0x0000_7010, suppress_subs),
        ];
        let lo_stacked = fnv_esm::LoadOrder::new(&stacked).expect("stacked lo");
        assert!(read_qust_stage_cnam(&lo_stacked, 0x0000_7010, &[30]).is_empty());

        // (c) Winning override replacing unconditional stage 30 with a conditional CTDT entry
        // must leave the unconditional fallback empty.
        let ctdt_override_subs = vec![
            Subrecord { sig: *b"INDX", data: 30i16.to_le_bytes().to_vec(), extended: false },
            Subrecord { sig: *b"QSDT", data: vec![0], extended: false },
            Subrecord { sig: *b"CNAM", data: b"Conditionally gated override.\0".to_vec(), extended: false },
            Subrecord { sig: *b"CTDT", data: vec![0; 20], extended: false },
        ];
        let stacked_ctdt = [
            build_plugin("Base.esm", &[], 0x0000_7010, base_subs),
            build_plugin("CondOverride.esp", &["Base.esm"], 0x0000_7010, ctdt_override_subs),
        ];
        let lo_ctdt = fnv_esm::LoadOrder::new(&stacked_ctdt).expect("stacked ctdt lo");
        assert!(read_qust_stage_cnam(&lo_ctdt, 0x0000_7010, &[30]).is_empty());
    }

    #[test]
    fn w6_stage_condition_evaluator_resolves_eligible_ctda_and_rejects_ineligible() {
        use fnv_esm::raw::Subrecord;
        use fnv_game::cond::{Cmp, Condition, Operand, RunOn};
        use fnv_script::vm::{ArgValue, Value};

        // Ensure fnv_extender hooks are installed before constructing fnv_game::Game.
        let _ = nvf_play::script::ScriptState::over_no_plugins();

        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap();
        let schema = fnv_esm::Schema::load_dir(root.join("schemas/oblivion")).unwrap();
        let hdr_payload = fnv_esm::raw::write_subrecords(&[Subrecord {
            sig: *b"HEDR",
            data: {
                let mut d = Vec::with_capacity(12);
                d.extend_from_slice(&0.8f32.to_le_bytes());
                d.extend_from_slice(&1u32.to_le_bytes());
                d.extend_from_slice(&0x0000_2000u32.to_le_bytes());
                d
            },
            extended: false,
        }]);
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"TES4");
        bytes.extend_from_slice(&(hdr_payload.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&hdr_payload);
        let glob_id = FormId(0x0099_8001);
        let qid = FormId(0x0099_8010);
        let glob_subs = fnv_esm::raw::write_subrecords(&[
            Subrecord {
                sig: *b"EDID",
                data: b"SynthCondGlob\0".to_vec(),
                extended: false,
            },
            Subrecord {
                sig: *b"FNAM",
                data: vec![b'f'],
                extended: false,
            },
            Subrecord {
                sig: *b"FLTV",
                data: 2.0f32.to_le_bytes().to_vec(),
                extended: false,
            },
        ]);
        let mut glob_rec = Vec::new();
        glob_rec.extend_from_slice(b"GLOB");
        glob_rec.extend_from_slice(&(glob_subs.len() as u32).to_le_bytes());
        glob_rec.extend_from_slice(&0u32.to_le_bytes());
        glob_rec.extend_from_slice(&glob_id.0.to_le_bytes());
        glob_rec.extend_from_slice(&0u32.to_le_bytes());
        glob_rec.extend_from_slice(&glob_subs);
        bytes.extend_from_slice(b"GRUP");
        bytes.extend_from_slice(&((20 + glob_rec.len()) as u32).to_le_bytes());
        bytes.extend_from_slice(b"GLOB");
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&glob_rec);

        let qust_subs = fnv_esm::raw::write_subrecords(&[
            Subrecord {
                sig: *b"EDID",
                data: b"SynthCondQuestRef\0".to_vec(),
                extended: false,
            },
            Subrecord {
                sig: *b"INDX",
                data: 10i16.to_le_bytes().to_vec(),
                extended: false,
            },
            Subrecord {
                sig: *b"QSDT",
                data: vec![0],
                extended: false,
            },
            Subrecord {
                sig: *b"CNAM",
                data: b"Stage 10 entry.\0".to_vec(),
                extended: false,
            },
        ]);
        let mut qust_rec = Vec::new();
        qust_rec.extend_from_slice(b"QUST");
        qust_rec.extend_from_slice(&(qust_subs.len() as u32).to_le_bytes());
        qust_rec.extend_from_slice(&0u32.to_le_bytes());
        qust_rec.extend_from_slice(&qid.0.to_le_bytes());
        qust_rec.extend_from_slice(&0u32.to_le_bytes());
        qust_rec.extend_from_slice(&qust_subs);
        bytes.extend_from_slice(b"GRUP");
        bytes.extend_from_slice(&((20 + qust_rec.len()) as u32).to_le_bytes());
        bytes.extend_from_slice(b"QUST");
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&qust_rec);

        let plugins = [fnv_esm::Plugin::parse(&bytes, "SynthCond.esm".into()).unwrap()];
        let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
        let forms = fnv_sim::forms::FormStore::build(&lo, &schema);
        let refs = fnv_sim::RefTable::build(&lo, &schema);
        let table_data = fnv_script::FunctionTable::builtin().unwrap();
        let functions: serde_json::Value =
            serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).unwrap();
        let data = fnv_game::GameData::build(&lo, &schema, table_data, &functions, &refs);
        let mut sim_world = fnv_sim::World::new(&forms, &refs, fnv_sim::SimConfig::default());
        sim_world.set_global(glob_id, 2.0).unwrap();
        let mut game = fnv_game::Game::new(&data, sim_world, fnv_game::GameConfig::default());
        let qst = game.quest(qid);
        qst.running = true;
        qst.stages_done.insert(10);
        let ctx = ReadOnlyCondCtx::journal_player();

        // Eligible CTDA: GetQuestRunning(qid) == 1 AND GetStageDone(qid, 10) == 1 AND GetGlobalValue(glob_id) >= 2.
        let eligible = vec![
            Condition {
                cmp: Cmp::Eq,
                or: false,
                run_on: RunOn::Subject,
                function: 4152 - 0x1000, // GetQuestRunning
                params: vec![ArgValue::Value(Value::Ref(qid.0))],
                rhs: Operand::Value(1.0),
            },
            Condition {
                cmp: Cmp::Eq,
                or: false,
                run_on: RunOn::Subject,
                function: 4155 - 0x1000, // GetStageDone
                params: vec![
                    ArgValue::Value(Value::Ref(qid.0)),
                    ArgValue::Int32(10),
                ],
                rhs: Operand::Value(1.0),
            },
            Condition {
                cmp: Cmp::Ge,
                or: false,
                run_on: RunOn::Subject,
                function: 4170 - 0x1000, // GetGlobalValue
                params: vec![ArgValue::Value(Value::Ref(glob_id.0))],
                rhs: Operand::Value(2.0),
            },
        ];
        assert!(eval_stage_conditions_readonly(&game, &eligible, ctx));

        // Ineligible CTDA: GetStageDone(qid, 20) == 1 (stage 20 not reached).
        let ineligible = vec![Condition {
            cmp: Cmp::Eq,
            or: false,
            run_on: RunOn::Subject,
            function: 4155 - 0x1000,
            params: vec![
                ArgValue::Value(Value::Ref(qid.0)),
                ArgValue::Int32(20),
            ],
            rhs: Operand::Value(1.0),
        }];
        assert!(!eval_stage_conditions_readonly(&game, &ineligible, ctx));

        // Unsupported opcode fails closed (never leaks unverified conditional text).
        let unsupported = vec![Condition {
            cmp: Cmp::Eq,
            or: false,
            run_on: RunOn::Subject,
            function: 9999,
            params: Vec::new(),
            rhs: Operand::Value(1.0),
        }];
        assert!(!eval_stage_conditions_readonly(&game, &unsupported, ctx));

        // Negative control (a): RunOn::Target with NO target in journal context must be
        // rejected BEFORE comparison for BOTH `== 0.0` AND `!= 1.0`.
        for (cmp, rhs) in [(Cmp::Eq, 0.0), (Cmp::Ne, 1.0)] {
            let cond = vec![Condition {
                cmp,
                or: false,
                run_on: RunOn::Target,
                function: 4142 - 0x1000, // GetDead
                params: Vec::new(),
                rhs: Operand::Value(rhs),
            }];
            assert!(
                !eval_stage_conditions_readonly(&game, &cond, ctx),
                "RunOn::Target must be rejected before comparison ({cmp:?} {rhs})"
            );
        }

        // Negative control (b): RunOn::Reference(absent_ref) must be rejected BEFORE
        // comparison for BOTH `== 0.0` AND `!= 1.0` (never synthesizing 0.0).
        let absent_ref = 0x0099_DEADu32;
        for (cmp, rhs) in [(Cmp::Eq, 0.0), (Cmp::Ne, 1.0)] {
            let cond = vec![Condition {
                cmp,
                or: false,
                run_on: RunOn::Reference(Some(absent_ref)),
                function: 4142 - 0x1000, // GetDead
                params: Vec::new(),
                rhs: Operand::Value(rhs),
            }];
            assert!(
                !eval_stage_conditions_readonly(&game, &cond, ctx),
                "RunOn::Reference(absent) must be rejected before comparison ({cmp:?} {rhs})"
            );
        }
    }

    #[test]
    fn w6_r2_unparsed_ctda_and_ctdt_in_winning_override_are_rejected_through_gamedata_build() {
        use fnv_esm::raw::Subrecord;
        let _ = nvf_play::script::ScriptState::over_no_plugins();

        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap();
        let schema = fnv_esm::Schema::load_dir(root.join("schemas/oblivion")).unwrap();

        let build_plugin = |name: &str, masters: &[&str], qid: u32, extra_subs: Vec<Subrecord>| {
            let mut hdr_subs = vec![Subrecord {
                sig: *b"HEDR",
                data: {
                    let mut d = Vec::with_capacity(12);
                    d.extend_from_slice(&0.8f32.to_le_bytes());
                    d.extend_from_slice(&2u32.to_le_bytes());
                    d.extend_from_slice(&0x0000_2000u32.to_le_bytes());
                    d
                },
                extended: false,
            }];
            for m in masters {
                let mut nm = m.as_bytes().to_vec();
                nm.push(0);
                hdr_subs.push(Subrecord { sig: *b"MAST", data: nm, extended: false });
                hdr_subs.push(Subrecord { sig: *b"DATA", data: 0u64.to_le_bytes().to_vec(), extended: false });
            }
            let hdr_payload = fnv_esm::raw::write_subrecords(&hdr_subs);
            let mut bytes = Vec::new();
            bytes.extend_from_slice(b"TES4");
            bytes.extend_from_slice(&(hdr_payload.len() as u32).to_le_bytes());
            bytes.extend_from_slice(&0u32.to_le_bytes());
            bytes.extend_from_slice(&0u32.to_le_bytes());
            bytes.extend_from_slice(&0u32.to_le_bytes());
            bytes.extend_from_slice(&hdr_payload);

            let mut subs = vec![Subrecord {
                sig: *b"EDID",
                data: b"SynthMalformedCondQuest\0".to_vec(),
                extended: false,
            }];
            subs.extend(extra_subs);
            let payload = fnv_esm::raw::write_subrecords(&subs);
            let mut rec = Vec::new();
            rec.extend_from_slice(b"QUST");
            rec.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            rec.extend_from_slice(&0u32.to_le_bytes());
            rec.extend_from_slice(&qid.to_le_bytes());
            rec.extend_from_slice(&0u32.to_le_bytes());
            rec.extend_from_slice(&payload);

            let grup_size = (20 + rec.len()) as u32;
            bytes.extend_from_slice(b"GRUP");
            bytes.extend_from_slice(&grup_size.to_le_bytes());
            bytes.extend_from_slice(b"QUST");
            bytes.extend_from_slice(&0u32.to_le_bytes());
            bytes.extend_from_slice(&0u32.to_le_bytes());
            bytes.extend_from_slice(&rec);
            fnv_esm::Plugin::parse(&bytes, name.into()).expect("synthetic QUST plugin")
        };

        let qid = FormId(0x0000_7720);
        let base_subs = vec![
            Subrecord { sig: *b"INDX", data: 10i16.to_le_bytes().to_vec(), extended: false },
            Subrecord { sig: *b"QSDT", data: vec![0], extended: false },
            Subrecord { sig: *b"CNAM", data: b"Base unconditional text.\0".to_vec(), extended: false },
        ];

        for bad_sig in [*b"CTDA", *b"CTDT"] {
            // Winning override attaches a malformed (truncated 4-byte) CTDA/CTDT subrecord.
            let bad_override_subs = vec![
                Subrecord { sig: *b"INDX", data: 10i16.to_le_bytes().to_vec(), extended: false },
                Subrecord { sig: *b"QSDT", data: vec![0], extended: false },
                Subrecord { sig: *b"CNAM", data: b"Must not leak on malformed cond.\0".to_vec(), extended: false },
                Subrecord { sig: bad_sig, data: vec![0xFF; 4], extended: false },
            ];
            let plugins = [
                build_plugin("Base.esm", &[], qid.0, base_subs.clone()),
                build_plugin("BadCondOverride.esp", &["Base.esm"], qid.0, bad_override_subs),
            ];
            let lo = fnv_esm::LoadOrder::new(&plugins).expect("lo");
            let forms = fnv_sim::forms::FormStore::build(&lo, &schema);
            let refs = fnv_sim::RefTable::build(&lo, &schema);
            let table_data = fnv_script::FunctionTable::builtin().unwrap();
            let functions: serde_json::Value =
                serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).unwrap();
            let data = fnv_game::GameData::build(&lo, &schema, table_data, &functions, &refs);
            let sim_world = fnv_sim::World::new(&forms, &refs, fnv_sim::SimConfig::default());
            let mut game = fnv_game::Game::new(&data, sim_world, fnv_game::GameConfig::default());

            let def = data.quests.get(&qid).expect("decoded QUST");
            let entries = def.stages.get(&10).expect("stage 10 entries");
            assert_eq!(entries.len(), 1);
            assert!(
                entries[0].has_unparsed_conditions,
                "{:?} decode failure must mark has_unparsed_conditions=true",
                std::str::from_utf8(&bad_sig)
            );
            assert!(
                !stage_entry_eligible_readonly(&game, &entries[0], ReadOnlyCondCtx::journal_player()),
                "{:?} unparsed condition entry must be rejected by journal consumer",
                std::str::from_utf8(&bad_sig)
            );
            assert!(
                read_qust_stage_cnam(&lo, qid.0, &[10]).is_empty(),
                "{:?} raw fallback must also stay empty",
                std::str::from_utf8(&bad_sig)
            );
            // Authoritative Game::set_stage must ALSO reject unparsed TES4 stage entries so
            // no rejected log, notification, or result script reaches recorded history.
            game.set_stage(qid, 10);
            assert!(
                game.oblivion_scripts.quest_updates.is_empty(),
                "{:?} malformed stage entry must not record quest_updates via set_stage",
                std::str::from_utf8(&bad_sig)
            );
            assert!(
                game.oblivion_scripts.messages.is_empty(),
                "{:?} malformed stage entry must not push notifications via set_stage",
                std::str::from_utf8(&bad_sig)
            );
        }
    }
}

#[test]
fn t130_local_fit_and_pan_reach_both_edges() {
    let mut state = OblivionMenuState::default();
    apply_map_zoom_step(&mut state, true, 0.1);
    assert!(state.local_map_zoom < 0.6);
    state.local_map_zoom = 4.;
    for (start, delta, expected) in [(0., -10000., 0.75), (1., 10000., 0.)] {
        apply_map_pan_delta_in_viewport(&mut state, true, delta, delta, 800., 600.);
        let crop = LocalMapCrop::with_view(start, start, 4., state.local_map_pan);
        assert_eq!([crop.crop_u0, crop.crop_v0], [expected; 2]);
    }
}
