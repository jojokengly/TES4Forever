//! Authentic TES IV: Oblivion aged-parchment journal UI (Classic 2006 left-book + optional Remastered).
//!
//! Strictly gated on `nvf_assets::data::oblivion_game()` from `pipboy.rs`,
//! `dialogue_menu.rs`, and `lockpick.rs` so Fallout: New Vegas and TTW's amber
//! Pip-Boy, Dialogue, and Lockpick menus are 100% untouched.
//!
//! ### Hotkeys
//! - While **playing**: `Tab` opens last tab; `F1` = Stats, `F2` / `I` = Inventory,
//!   `F3` / `M` = Magic, `F4` / `J` = Map & Quests.
//! - While **open**: `F1`–`F4` or `I`/`M`/`J` switch tabs; `Left`/`Right`
//!   or `A`/`D` cycle tabs; `Up`/`Down` or `W`/`S` move selection / scroll skills;
//!   `Q`/`E` cycle category sub-tabs (or toggle World/Local map); `Enter`/`Space`
//!   equips item / sets active spell; `X` drops selected item; `H` toggles the 8-slot
//!   brass Hotkey Wheel (assign selected item/spell with `1`–`8` or click); `F9`
//!   toggles Classic ↔ Remastered layout; `Tab`/`Esc` closes.

pub mod assets;
pub mod barter_model;
pub mod hotkey_wheel;
pub mod inventory;
pub mod journal_map;
pub mod live_submenus;
mod list_scroll;
mod list_window;
mod exchange;
mod map_context;
pub mod record_text;
mod retained;
pub mod magic;
pub mod remastered;
pub mod repair_recharge;
pub mod stats;
pub mod style;
pub mod submenus;

#[cfg(test)]
mod t142_audit_tests;
#[cfg(test)]
mod tests;

use self::assets::{paths, OblivionBsaAssets, OblivionUiLayout, OblivionUiSettings};
use self::hotkey_wheel::{HotkeyEntry, HotkeySlotButton, HotkeyWheelState, WHEEL_SLOTS};
use self::inventory::{InvActionButton, InvCategory, InvCategoryButton, InvRowButton};
use self::journal_map::{MapMode, MapModeButton, QuestFilter, QuestFilterButton, QuestRowButton};
use self::magic::{MagicFilter, MagicFilterButton, SpellRowButton};
use self::stats::{StatsSubTab, StatsSubTabButton};
use self::style::{
    body_text, spawn_bsa_book_shell, spawn_bsa_hud_dock, OblivionUiKit, INK_MUTED,
};
use nvf_play::control::PlayerControl;
use nvf_play::menu::model::{Command, Mode, Side};
use nvf_play::menu::{ActiveMenu, MenuInput, OpenInventory};
use nvf_play::ui_sounds::PlayOblivionUiSfx;
use nvf_play::PlayState;
use fnv_voice::oblivion_sound_catalog::OblivionUiSfx;
use bevy::image::CompressedImageFormatSupport;
use bevy::prelude::*;
use fnv_game::oblivion_magic::OblivionMagicData;
use fnv_game::oblivion_rpg::{OblivionCharacterState, OblivionRpgData};
use fnv_sim::FormId;
use nvf_assets::GameData;

/// The 4 primary Oblivion parchment journal tabs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum OblivionTab {
    Stats,
    #[default]
    Inventory,
    Magic,
    JournalMap,
}

impl OblivionTab {
    pub const ALL: [OblivionTab; 4] = [
        Self::Stats,
        Self::Inventory,
        Self::Magic,
        Self::JournalMap,
    ];

    pub const fn title(self) -> &'static str {
        match self {
            Self::Stats => "STATS",
            Self::Inventory => "INVENTORY",
            Self::Magic => "MAGIC",
            Self::JournalMap => "MAP & QUESTS",
        }
    }

    pub const fn short_title(self) -> &'static str {
        match self {
            Self::Stats => "Stats",
            Self::Inventory => "Inv",
            Self::Magic => "Magic",
            Self::JournalMap => "Map",
        }
    }

    pub const fn hotkey_hint(self) -> &'static str {
        match self {
            Self::Stats => "1",
            Self::Inventory => "2",
            Self::Magic => "3",
            Self::JournalMap => "4",
        }
    }

    pub const fn page_bg_path(self) -> &'static str {
        match self {
            Self::Stats => paths::MAIN_PAGE_1,
            Self::Inventory => paths::MAIN_PAGE_2,
            Self::Magic => paths::MAIN_PAGE_3,
            Self::JournalMap => paths::MAIN_PAGE_4,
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

/// Interactive state for the Oblivion parchment journal.
#[derive(Resource, Debug)]
pub struct OblivionMenuState {
    pub tab: OblivionTab,
    pub pending_tab: Option<OblivionTab>,
    pub stats_subtab: StatsSubTab,
    pub stats_skill_scroll: usize,
    pub inv_category: InvCategory,
    pub inv_selected: usize,
    pub magic_filter: MagicFilter,
    pub magic_selected: usize,
    pub active_spell: Option<FormId>,
    pub quest_filter: QuestFilter,
    pub quest_selected: usize,
    pub active_quest: Option<FormId>,
    pub map_mode: MapMode,
    /// World Map viewport zoom span (`0.14..=1.0`, default `0.26`) and normalized center pan offset.
    pub world_map_zoom: f32,
    pub world_map_pan: [f32; 2],
    /// Local Map viewport zoom span (`0.35..=1.0`, default `1.0`) and normalized center pan offset.
    pub local_map_zoom: f32,
    pub local_map_pan: [f32; 2],
    /// True while left-mouse dragging the active map canvas.
    pub map_dragging: bool,
    /// Last inspected Local Map door or World Map marker label shown in the parchment banner.
    pub inspected_pin: Option<String>,
    /// Monotonic counter bumped on click/key actions to force an immediate UI redraw.
    pub revision: u64,
    /// Cached item FormID of the currently displayed inventory selection.
    pub selected_item_id: Option<FormId>,
    /// Cached Hotkey Wheel entry for the currently selected item (when on Inventory).
    pub selected_item_entry: Option<HotkeyEntry>,
    /// Cached Hotkey Wheel entry for the currently selected spell (when on Magic).
    pub selected_spell_entry: Option<HotkeyEntry>,
}

impl Default for OblivionMenuState {
    fn default() -> Self {
        Self {
            tab: OblivionTab::default(),
            pending_tab: None,
            stats_subtab: StatsSubTab::default(),
            stats_skill_scroll: 0,
            inv_category: InvCategory::default(),
            inv_selected: 0,
            magic_filter: MagicFilter::default(),
            magic_selected: 0,
            active_spell: None,
            quest_filter: QuestFilter::default(),
            quest_selected: 0,
            active_quest: None,
            map_mode: MapMode::default(),
            world_map_zoom: 0.26,
            world_map_pan: [0.0, 0.0],
            local_map_zoom: 1.0,
            local_map_pan: [0.0, 0.0],
            map_dragging: false,
            inspected_pin: None,
            revision: 0,
            selected_item_id: None,
            selected_item_entry: None,
            selected_spell_entry: None,
        }
    }
}

impl OblivionMenuState {
    pub fn set_tab(&mut self, tab: OblivionTab) {
        if self.tab != tab {
            self.tab = tab;
            self.revision = self.revision.wrapping_add(1);
        }
    }

    pub fn bump(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }

    /// Return the active item or spell eligible for Hotkey Wheel assignment.
    pub fn active_hotkey_candidate(&self) -> Option<HotkeyEntry> {
        match self.tab {
            OblivionTab::Inventory => self.selected_item_entry.clone(),
            OblivionTab::Magic => self.selected_spell_entry.clone(),
            _ => None,
        }
    }
}

/// Tracks whether the Oblivion journal currently owns `PlayerControl::portrait`.
#[derive(Resource, Default)]
struct PortraitOwner(bool);

/// Lazy-loaded TES4 `BSGN` / `CLAS` / `SKIL` / `SPEL` / `MGEF` definitions cached once
/// per run on the first Oblivion journal open (zero cost for FNV/TTW).
#[derive(Resource, Default)]
pub struct OblivionMenuCache {
    pub loaded: bool,
    catalog: Option<&'static fnv_esm::LoadOrder<'static>>,
    pub rpg: OblivionRpgData,
    pub magic: OblivionMagicData,
    /// Winning `LSCR` tips (`DESC`) and art (`ICON`) from the loaded plugins.
    pub loading_tips: Vec<record_text::LoadingTip>,
}

impl OblivionMenuCache {
    /// Tip text for a loading illustration from the loaded `LSCR` records (empty when none).
    pub fn loading_tip_for(&self, art_path: Option<&str>, seed: u32) -> String {
        record_text::loading_tip_text(&self.loading_tips, art_path, seed)
    }

    pub fn ensure_loaded(&mut self, play: Option<&nvf_play::PlayWorld>) {
        if self.loaded {
            return;
        }
        let Some(pw) = play else { return };
        self.loaded = true;
        self.catalog = Some(pw.0.lo);
        if let Ok(rpg) = OblivionRpgData::load_from_load_order(pw.0.lo, pw.0.schema) {
            self.rpg = rpg;
        }
        record_text::publish_skill_text(&self.rpg);
        record_text::publish_attribute_text(fnv_oblivion::gmst::OblivionGmstTable::load_from_load_order(pw.0.lo).as_ref());
        self.loading_tips = record_text::read_loading_tips(pw.0.lo, pw.0.schema);
        if let Ok(magic) = OblivionMagicData::load_from_load_order(pw.0.lo) {
            self.magic = magic;
        }
    }
}

/// Root marker component for the Oblivion parchment journal overlay.
#[derive(Component)]
pub struct OblivionJournalRoot;

/// Top tab bar clickable marker.
#[derive(Component, Clone, Copy, Debug)]
pub struct JournalTabButton(pub OblivionTab);

/// Check whether Oblivion journal mode is active for this run.
#[inline]
pub fn is_oblivion() -> bool {
    nvf_assets::data::oblivion_game()
}

/// Register Oblivion journal resources and systems onto `PipBoyPlugin`'s `App`.
pub fn install(app: &mut App) {
    live_submenus::install(app);
    list_window::install(app);
    app.add_systems(PostUpdate, exchange::refresh.before(style::draw_serif_labels).run_if(is_oblivion));
    // Chargen pages (custom class) read loaded SKIL text before any journal open.
    app.add_systems(
        Update,
        (|mut cache: ResMut<OblivionMenuCache>, play: Option<Res<nvf_play::PlayWorld>>| {
            cache.ensure_loaded(play.as_deref());
        })
        .run_if(is_oblivion)
        .run_if(|c: Res<OblivionMenuCache>| !c.loaded)
        .in_set(nvf_play::PlaySet::Ui),
    );
    app.init_resource::<OblivionMenuState>()
        .init_resource::<OblivionMenuCache>()
        .init_resource::<OblivionUiKit>()
        .add_systems(PostUpdate, style::draw_serif_labels
            .run_if(nvf_assets::data::oblivion_game)
            .before(bevy::ui::UiSystems::Layout))
        .init_resource::<OblivionBsaAssets>()
        .init_resource::<OblivionUiSettings>()
        .init_resource::<HotkeyWheelState>()
        .init_resource::<PortraitOwner>()
        .init_resource::<journal_map::OblivionLocalMapCache>()
        // Ensure `DataState` always exists in live Oblivion `--play` runs so
        // `pipboy::data::travel::answer` can pop up fast-travel confirmations and
        // interior refusals (without duplicate global observers firing twice per pin click, `B36`).
        .init_resource::<nvf_play::pipboy::data::DataState>()
        .add_systems(
            Update,
            (
                open_hotkeys
                    .run_if(is_oblivion)
                    .run_if(in_state(PlayState::Playing)),
                (
                    submenus::handle_chargen_card_pointer_press,
                    journal_map::handle_fast_travel_popup_keys,
                    list_scroll::input,
                    journal_keys,
                    journal_map::handle_map_pan_zoom,
                    field_wheel,
                    draw_journal,
                    list_scroll::preview,
                    map_context::refresh,
                    retained::measure,
                    retained::refresh,
                )
                    .chain()
                    .run_if(is_oblivion),
            )
                .in_set(nvf_play::PlaySet::Ui),
        );
}

/// Direct journal tab hotkeys while playing (`F1` Stats, `F2`/`I` Inventory, `F3`/`M` Magic,
/// `F4`/`J` Map & Quests). Ignores keys when console is open.
fn open_hotkeys(
    keys: Res<ButtonInput<KeyCode>>,
    console: Option<Res<nvf_play::console::Console>>,
    mut state: ResMut<OblivionMenuState>,
    mut open_inv: MessageWriter<OpenInventory>,
) {
    if console.is_some_and(|c| c.open) {
        return;
    }
    let target = if keys.just_pressed(KeyCode::F1) {
        Some(OblivionTab::Stats)
    } else if keys.any_just_pressed([KeyCode::F2, KeyCode::KeyI]) {
        Some(OblivionTab::Inventory)
    } else if keys.any_just_pressed([KeyCode::F3, KeyCode::KeyM]) {
        Some(OblivionTab::Magic)
    } else if keys.any_just_pressed([KeyCode::F4, KeyCode::KeyJ]) {
        Some(OblivionTab::JournalMap)
    } else {
        None
    };
    if let Some(tab) = target {
        state.pending_tab = Some(tab);
        state.set_tab(tab);
        open_inv.write(OpenInventory);
    }
}

/// Resolve tab navigation keys (`1`-`4`, `F1`-`F4`, `I`/`M`/`J`, `Left`/`Right`, `A`/`D`)
/// as a pure helper so it is directly unit-testable.
pub fn tab_key_action(current: OblivionTab, key: KeyCode) -> Option<OblivionTab> {
    match key {
        KeyCode::Digit1 | KeyCode::F1 => Some(OblivionTab::Stats),
        KeyCode::Digit2 | KeyCode::F2 | KeyCode::KeyI => Some(OblivionTab::Inventory),
        KeyCode::Digit3 | KeyCode::F3 | KeyCode::KeyM => Some(OblivionTab::Magic),
        KeyCode::Digit4 | KeyCode::F4 | KeyCode::KeyJ => Some(OblivionTab::JournalMap),
        KeyCode::ArrowLeft | KeyCode::KeyA => Some(current.step(-1)),
        KeyCode::ArrowRight | KeyCode::KeyD => Some(current.step(1)),
        _ => None,
    }
}

/// Record-typed inventory action router shared by keyboard (`Enter`/`Space`) and mouse
/// (`InvActionButton::EquipUse`) so utility items route by ESM record signature (`APPA`,
/// `ALCH`, `SGST`, `SLGM`, `MISC_REPAIR_HAMMER`) rather than English display-name substrings.
fn dispatch_inventory_item_action(
    item_id: FormId,
    sim_state: &mut nvf_play::sim::SimState,
    cache: &OblivionMenuCache,
    (magic_rt, script, aim): (
        Option<&mut crate::oblivion_magic::OblivionMagicRuntime>,
        Option<&mut nvf_play::script::ScriptState>,
        &mut crate::scroll::InventoryAim,
    ),
    open_sub: &mut MessageWriter<live_submenus::OpenOblivionSubmenu>,
    potion_drinks: &mut MessageWriter<crate::oblivion_magic::OblivionPotionDrinkRequest>,
    poison_applies: &mut MessageWriter<crate::oblivion_magic::OblivionPoisonApplyRequest>,
) -> bool {
    let item_kind = sim_state.forms.get(item_id).and_then(|b| match &b.data {
        fnv_sim::forms::BaseData::Item(it) => Some(it.kind),
        _ => None,
    });
    if item_kind == Some(fnv_sim::forms::ItemKind::Book) {
        let Some(rt) = script.and_then(|s| s.rt.as_mut()) else { return false };
        if !rt.game.data.book_enchantments.contains_key(&item_id) {
            return nvf_play::script::with_world(rt, sim_state, |rt| {
                rt.player_action(|g| g.read_inventory_book(item_id))
            }).is_ok();
        }
        let Some(magic) = magic_rt else { return false };
        if aim.queue_aimed(&rt.game, magic, item_id) {
            return true;
        }
        return nvf_play::script::with_world(rt, sim_state, |rt| {
            rt.player_action(|g| crate::scroll::cast_inventory_scroll(g, magic, item_id))
        }).is_ok();
    }
    let display_name = || {
        sim_state
            .name(item_id)
            .map(|n| n.into_owned())
            .unwrap_or_else(|| format!("{:08X}", item_id.0))
    };
    // Wire potions and poisons through the checked magic item request handlers so
    // inventory removal only happens after potion-cap / weapon-poison validation succeeds.
    let resolved_potion = magic_rt
        .and_then(|m| m.data.as_deref())
        .and_then(|d| d.potions.get(&item_id).map(|p| (p, d)))
        .or_else(|| cache.magic.potions.get(&item_id).map(|p| (p, &cache.magic)));
    if let Some((pot, magic_data)) = resolved_potion {
        if sim_state
            .world
            .item_count(FormId::PLAYER_REF, item_id)
            .unwrap_or(0)
            < 1
        {
            return false;
        }
        if crate::oblivion_magic::drink::poison(pot,magic_data) {
            poison_applies.write(crate::oblivion_magic::OblivionPoisonApplyRequest {
                poison_id: item_id,
            });
        } else {
            let Ok(request) = crate::oblivion_magic::drink::request(sim_state,magic_data,item_id) else {return false};
            potion_drinks.write(request);
        }
        return true;
    }
    if item_kind == Some(fnv_sim::forms::ItemKind::Apparatus)
        || cache.magic.apparatus.contains_key(&item_id)
    {
        let tier = cache
            .magic
            .apparatus
            .get(&item_id)
            .map(|a| a.name.clone())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(display_name);
        open_sub.write(live_submenus::OpenOblivionSubmenu::Alchemy { mortar_tier: tier });
        return true;
    }
    if item_id == fnv_game::oblivion_chargen::MISC_REPAIR_HAMMER {
        open_sub.write(live_submenus::OpenOblivionSubmenu::Repair {
            actor: None,
            name: display_name(),
        });
        return true;
    }
    if item_kind == Some(fnv_sim::forms::ItemKind::SigilStone)
        || cache.magic.sigil_stones.contains_key(&item_id)
    {
        open_sub.write(live_submenus::OpenOblivionSubmenu::Enchanting {
            sigil_stone: Some(item_id),
        });
        return true;
    }
    if item_kind == Some(fnv_sim::forms::ItemKind::SoulGem)
        || cache.magic.soul_gems.contains_key(&item_id)
    {
        open_sub.write(live_submenus::OpenOblivionSubmenu::Recharge {
            actor: None,
            soul_gem: Some(item_id),
            name: display_name(),
        });
        return true;
    }
    equip_inventory_item(sim_state, item_id, true).unwrap_or(false)
}

/// Shared by the Inventory row and the live pilot. A click toggles worn
/// equipment, while an explicit request to wear it is idempotent.
/// Return whether the inventory changed. Never consume a usable item here.
pub(crate) fn equip_inventory_item(
    sim: &mut nvf_play::sim::SimState,
    id: FormId,
    toggle: bool,
) -> Result<bool, String> {
    use fnv_sim::forms::ItemKind;
    let player = FormId::PLAYER_REF;
    let item = sim.forms.item(id).ok_or("not an inventory item")?;
    if !matches!(
        item.kind,
        ItemKind::Weapon | ItemKind::Armor | ItemKind::Light | ItemKind::Ammo
    ) || (item.kind == ItemKind::Armor && item.non_playable)
    {
        return Err(format!("{id} is not equippable"));
    }
    let inv = sim
        .world
        .inspect_inventory(player)
        .map_err(|e| e.to_string())?;
    if inv.count(id) < 1 {
        return Err(format!("{id} is not carried"));
    }
    if inv.is_equipped(id) {
        return if toggle {
            sim.world.unequip(player, id).map_err(|e| e.to_string())
        } else {
            Ok(false)
        };
    }
    sim.world
        .equip_check(player, id, fnv_sim::Pick::ANY)
        .map_err(|e| e.to_string())?;
    sim.world
        .equip(player, id)
        .map(|_| true)
        .map_err(|e| e.to_string())
}

type JournalInput<'w, 's> = (
    Res<'w, ButtonInput<KeyCode>>,
    Res<'w, ActiveMenu>,
    Option<Res<'w, nvf_play::pipboy::data::DataState>>,
    Query<'w, 's, &'static Gamepad>,
    Option<Res<'w, live_submenus::OblivionSubmenuOverlay>>,
);

/// Keyboard input handler while the Oblivion parchment journal is open.
#[allow(clippy::too_many_arguments)]
fn journal_keys(
    (keys, active, data_state, pads, overlay): JournalInput,
    mut state: ResMut<OblivionMenuState>,
    mut cache: ResMut<OblivionMenuCache>,
    mut ui_settings: ResMut<OblivionUiSettings>,
    mut wheel: ResMut<HotkeyWheelState>,
    play: Res<State<PlayState>>,
    play_world: Option<Res<nvf_play::PlayWorld>>,
    (mut magic_rt, mut script, mut aim): (
        Option<ResMut<crate::oblivion_magic::OblivionMagicRuntime>>,
        Option<ResMut<nvf_play::script::ScriptState>>,
        crate::scroll::InventoryAim,
    ),
    console: Option<Res<nvf_play::console::Console>>,
    mut sim: Option<ResMut<nvf_play::sim::SimState>>,
    mut menu_out: MessageWriter<MenuInput>,
    mut open_sub: MessageWriter<live_submenus::OpenOblivionSubmenu>,
    mut potion_drinks: MessageWriter<crate::oblivion_magic::OblivionPotionDrinkRequest>,
    mut poison_applies: MessageWriter<crate::oblivion_magic::OblivionPoisonApplyRequest>,
    mut ui_sfx: MessageWriter<PlayOblivionUiSfx>,
) {
    let is_open = active.0.as_ref().is_some_and(|m| m.mode == Mode::Inventory);
    if !is_open {
        if *play.get() == PlayState::Playing && active.0.is_none() && !console.is_some_and(|c| c.open) {
            if let Some(slot) = DIGITS.iter().position(|&key| keys.just_pressed(key)) {
                wheel.selected_slot = slot;
                match wheel.selected_entry() {
                    Some(HotkeyEntry::Spell {id,..}) => state.active_spell = Some(*id),
                    Some(HotkeyEntry::Item {id,..}) => {
                        let id = *id;
                        cache.ensure_loaded(play_world.as_deref());
                        if let Some(sim) = sim.as_deref_mut() {
                            crate::oblivion_telemetry::record_potion_drink_source(id, true);
                            dispatch_inventory_item_action(
                                id,
                                sim,
                                &cache,
                                (magic_rt.as_deref_mut(), script.as_deref_mut(), &mut aim),
                                &mut open_sub,
                                &mut potion_drinks,
                                &mut poison_applies,
                            );
                        }
                    }
                    None => {}
                }
            }
            wheel.open = keys.any_pressed(DIGITS);
        } else {
            wheel.open = false;
        }
        return;
    }
    // A modal owns confirmation until dismissed.
    if data_state.as_deref().is_some_and(|d| d.popup.is_some())
        || overlay.is_some_and(|o| o.active.is_some())
        || active.0.as_ref().is_some_and(|menu| menu.quantity.is_some())
    {
        return;
    }
    if let Some(pending) = state.pending_tab.take() {
        state.set_tab(pending);
    }

    if keys.any_just_pressed([KeyCode::Tab, KeyCode::Escape]) {
        wheel.open = false;
        menu_out.write(MenuInput(Command::Close));
        return;
    }

    // Quick layout toggle: F9 flips Classic (2006) ↔ Remastered while open.
    if keys.just_pressed(KeyCode::F9) {
        let next = ui_settings.layout.toggle();
        ui_settings.set_layout(next);
        state.bump();
        return;
    }

    // Brass Hotkey Wheel toggle (`H`) while on Inventory or Magic.
    if keys.just_pressed(KeyCode::KeyH)
        && matches!(state.tab, OblivionTab::Inventory | OblivionTab::Magic)
    {
        wheel.toggle();
        ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuBracket));
        state.bump();
        return;
    }

    // Bind all eight slots when an item or spell is selected.
    for (slot_idx, key) in DIGITS.into_iter().enumerate() {
        if keys.just_pressed(key) {
            if let Some(entry) = state.active_hotkey_candidate() {
                wheel.assign(slot_idx, entry);
                wheel.selected_slot = slot_idx;
                wheel.open = true;
                ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuClick));
                state.bump();
                return;
            }
        }
    }

    for key in [
        KeyCode::Digit1,
        KeyCode::Digit2,
        KeyCode::Digit3,
        KeyCode::Digit4,
        KeyCode::F1,
        KeyCode::F2,
        KeyCode::F3,
        KeyCode::F4,
        KeyCode::KeyI,
        KeyCode::KeyM,
        KeyCode::KeyJ,
        KeyCode::ArrowLeft,
        KeyCode::ArrowRight,
        KeyCode::KeyA,
        KeyCode::KeyD,
    ] {
        if keys.just_pressed(key) {
            if let Some(next) = tab_key_action(state.tab, key) {
                state.set_tab(next);
                return;
            }
        }
    }

    // List movement / skills scroll.
    let step_y = list_scroll::key_delta(&keys);
    if step_y != 0 {
        ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuFocus));
        match state.tab {
            OblivionTab::Stats if state.stats_subtab == StatsSubTab::Skills => {
                let max_scroll = fnv_game::oblivion_rpg::OblivionSkill::ALL
                    .len()
                    .saturating_sub(8);
                state.stats_skill_scroll =
                    (state.stats_skill_scroll as i32 + step_y).clamp(0, max_scroll as i32) as usize;
            }
            OblivionTab::Inventory => {
                state.inv_selected = (state.inv_selected as i32 + step_y).max(0) as usize;
            }
            OblivionTab::Magic => {
                state.magic_selected = (state.magic_selected as i32 + step_y).max(0) as usize;
            }
            OblivionTab::JournalMap => {
                if journal_map::current_journal_sub_tab().is_map() {
                    return;
                }
                state.quest_selected = (state.quest_selected as i32 + step_y).max(0) as usize;
            }
            OblivionTab::Stats => {}
        }
    }

    // Inventory reserves E for the selected item. Q still cycles categories.
    let step_sub = if keys.just_pressed(KeyCode::KeyQ) {
        -1i32
    } else if keys.just_pressed(KeyCode::KeyE) && state.tab != OblivionTab::Inventory {
        1i32
    } else {
        0
    };
    if step_sub != 0 {
        ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuTab));
        match state.tab {
            OblivionTab::Stats => {
                state.stats_subtab = state.stats_subtab.step(step_sub);
                state.stats_skill_scroll = 0;
                state.bump();
            }
            OblivionTab::Inventory => {
                state.inv_category = state.inv_category.step(step_sub);
                state.inv_selected = 0;
                state.bump();
            }
            OblivionTab::Magic => {
                state.magic_filter = state.magic_filter.step(step_sub);
                state.magic_selected = 0;
                state.bump();
            }
            OblivionTab::JournalMap => {
                let all = journal_map::JournalSubTab::ALL;
                let cur = journal_map::current_journal_sub_tab().to_u8() as i32;
                let next = all[(cur + step_sub).rem_euclid(all.len() as i32) as usize];
                journal_map::set_journal_sub_tab(next);
                match next {
                    journal_map::JournalSubTab::LocalMap => state.map_mode = MapMode::Local,
                    journal_map::JournalSubTab::WorldMap => state.map_mode = MapMode::World,
                    journal_map::JournalSubTab::ActiveQuest => {
                        state.quest_filter = QuestFilter::Active;
                        state.quest_selected = 0;
                    }
                    journal_map::JournalSubTab::CurrentQuests => {
                        state.quest_filter = QuestFilter::Current;
                        state.quest_selected = 0;
                    }
                    journal_map::JournalSubTab::CompletedQuests => {
                        state.quest_filter = QuestFilter::Completed;
                        state.quest_selected = 0;
                    }
                }
                state.bump();
            }
        }
    }

    // Equip / Use item or set Active Spell.
    let confirm_inventory = state.tab == OblivionTab::Inventory
        && (keys.just_pressed(KeyCode::KeyE)
            || pads.iter().any(|pad| pad.just_pressed(GamepadButton::South)));
    if confirm_inventory || keys.any_just_pressed([KeyCode::Enter, KeyCode::Space]) {
        match state.tab {
            OblivionTab::Inventory => {
                if let (Some(item_id), Some(sim_state)) =
                    (state.selected_item_id, sim.as_deref_mut())
                {
                    if dispatch_inventory_item_action(
                        item_id,
                        sim_state,
                        &cache,
                        (magic_rt.as_deref_mut(), script.as_deref_mut(), &mut aim),
                        &mut open_sub,
                        &mut potion_drinks,
                        &mut poison_applies,
                    ) {
                        state.bump();
                    }
                }
            }
            OblivionTab::Magic => {
                if let Some(HotkeyEntry::Spell { id, .. }) = state.selected_spell_entry.as_ref() {
                    state.active_spell = Some(*id);
                    state.bump();
                }
            }
            _ => {}
        }
    }

    if keys.just_pressed(KeyCode::KeyX) && state.tab == OblivionTab::Inventory {
        drop_selected(&active,state.selected_item_id,&mut menu_out);
        state.bump();
    }
}

/// Non-overlapping header utility hint bar inside the Classic parchment book shell.
/// Sits strictly below the top bronze clasp (`MAIN_TOP_CLIP`, `y <= 18px`) with reserved
/// vertical height and bottom separation so it never collides with the clasp or the
/// top-right Inventory column sort icons at any aspect ratio (including 21:9 ultrawide).
pub(crate) fn classic_header_hint_node() -> Node {
    Node {
        width: Val::Percent(100.0),
        min_height: Val::Px(22.0),
        flex_direction: FlexDirection::Row,
        align_items: AlignItems::Center,
        justify_content: JustifyContent::FlexEnd,
        padding: UiRect::new(Val::Px(10.0), Val::Px(14.0), Val::Px(2.0), Val::Px(8.0)),
        margin: UiRect::bottom(Val::Px(4.0)),
        flex_shrink: 0.0,
        ..default()
    }
}

#[derive(Component)]
pub(crate) struct ClassicHeaderHintBar;

/// Resolved pixel geometry for the Classic 2006 left-hand parchment book and its
/// adjacent floating popup/wheel on any aspect ratio (including 21:9 ultrawide).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ClassicBookLayout {
    pub book_width_px: f32,
    pub book_height_px: f32,
    pub margin_left_px: f32,
}

impl ClassicBookLayout {
    /// Anchor a floating right-side card of `popup_width_px` snugly beside the book's
    /// right edge while clamping cleanly inside safe viewport bounds.
    pub fn popup_left_px(self, viewport_w: f32, popup_width_px: f32) -> f32 {
        let min_left = (self.margin_left_px + 16.0).max(8.0);
        let max_left = (viewport_w - popup_width_px - 16.0).max(min_left);
        (self.margin_left_px + self.book_width_px + 12.0).clamp(min_left, max_left)
    }
}

/// Compute aspect-capped pixel bounds for the Classic 2006 parchment book from viewport
/// dimensions so ultrawide monitors keep authentic book proportions rather than stretching
/// horizontally across half the display.
pub fn classic_book_layout(tab: OblivionTab, viewport_w: f32, viewport_h: f32) -> ClassicBookLayout {
    let vw = if viewport_w.is_finite() && viewport_w > 64.0 { viewport_w } else { 1280.0 };
    let vh = if viewport_h.is_finite() && viewport_h > 64.0 { viewport_h } else { 720.0 };
    let book_h = (vh * 0.92).max(200.0);
    let (margin_left, max_frac, page_aspect) = match tab {
        OblivionTab::JournalMap => (28.0_f32, 0.72_f32, 1.40_f32),
        // [design] Single parchment page aspect (~4:5 width:height) keeps the book
        // legible on 16:9 and prevents ultrawide (21:9) horizontal stretch.
        _ => (32.0_f32, 0.455_f32, 0.80_f32),
    };
    let margin_left = margin_left.min((vw * 0.04).max(8.0));
    let available = (vw - margin_left - 16.0).max(200.0);
    let pct_cap = vw * max_frac;
    let aspect_cap = book_h * page_aspect;
    let book_w = pct_cap.min(aspect_cap).min(available).max(200.0_f32.min(available));
    ClassicBookLayout {
        book_width_px: book_w,
        book_height_px: book_h,
        margin_left_px: margin_left,
    }
}

/// Draw cache key (all `Copy + PartialEq + Eq`).
type DrawKey = (
    OblivionTab,
    u64,
    u64,
    OblivionUiLayout,
    bool,
    usize,
    StatsSubTab,
    u64,
    u64,
    u64,
    u64,
);

/// Primary draw system for the Oblivion journal overlay (Classic left-book + optional Remastered).
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn draw_journal(
    mut commands: Commands,
    active: Res<ActiveMenu>,
    mut state: ResMut<OblivionMenuState>,
    (mut cache, mut kit, mut bsa): (
        ResMut<OblivionMenuCache>,
        ResMut<OblivionUiKit>,
        ResMut<OblivionBsaAssets>,
    ),
    (mut ui_settings, wheel, mut portrait_owner, mut local_map): (
        ResMut<OblivionUiSettings>,
        ResMut<HotkeyWheelState>,
        ResMut<PortraitOwner>,
        ResMut<journal_map::OblivionLocalMapCache>,
    ),
    mut control: Option<ResMut<PlayerControl>>,
    roots: Query<Entity, With<OblivionJournalRoot>>,
    primary_window: Query<&Window, With<bevy::window::PrimaryWindow>>,
    (data, mut images, formats): (
        Option<Res<GameData>>,
        ResMut<Assets<Image>>,
        Option<Res<CompressedImageFormatSupport>>,
    ),
    play: Option<Res<nvf_play::PlayWorld>>,
    mut sim: Option<ResMut<nvf_play::sim::SimState>>,
    mut script: Option<ResMut<nvf_play::script::ScriptState>>,
    combat: Option<Res<nvf_play::combat::Combat>>,
    (location, player, mut data_state, mut phys): (
        Option<Res<nvf_play::Location>>,
        Option<Res<nvf_play::player::Player>>,
        Option<ResMut<nvf_play::pipboy::data::DataState>>,
        Option<ResMut<nvf_play::phys::PhysState>>,
    ),
    (mut last_key, mut book_preloaded, mut shell): (Local<Option<DrawKey>>, Local<bool>, Local<Option<remastered::Shell>>),
) {
    let is_open = active.0.as_ref().is_some_and(|m| m.mode == Mode::Inventory);
    ui_settings.sync_from_global();
    // Hide the right-side 3D portrait while the double-wide Map & Quests spread is open
    // so the player's arm never pokes out behind the parchment sheet.
    assets::sync_oblivion_portrait(
        control.as_deref_mut(),
        is_open && state.tab != OblivionTab::JournalMap,
        ui_settings.layout,
        &mut portrait_owner.0,
    );

    if !is_open {
        *shell = None;
        if !roots.is_empty() {
            for e in &roots {
                commands.entity(e).despawn();
            }
            *last_key = None;
        }
        state.inspected_pin = None;
        if let Some(ds) = data_state.as_deref_mut() {
            ds.popup = None;
        }
        return;
    }

    // Advance raycasted Local Map outline when viewing the Map & Quests tab.
    if state.tab == OblivionTab::JournalMap
        && (state.map_mode == MapMode::Local
            || journal_map::current_journal_sub_tab() == journal_map::JournalSubTab::LocalMap)
    {
        local_map.advance(
            location.as_deref(),
            player.as_deref(),
            phys.as_deref_mut(),
            play.as_deref(),
            &mut images,
        );
    }

    cache.ensure_loaded(play.as_deref());
    kit.ensure_loaded(data.as_deref(), &mut images, formats.as_deref());
    bsa.preload_core(data.as_deref(), &mut images, formats.as_deref());
    if !*book_preloaded && data.is_some() {
        *book_preloaded = true;
        preload_book_assets(&mut bsa, data.as_deref(), &mut images, formats.as_deref());
    }

    let inventory_key = sim
        .as_deref()
        .and_then(|s| s.world.peek(FormId::PLAYER_REF).and_then(|r| r.inventory.as_ref()))
        .map_or(0, |inv| {
            // A replacement can leave the total number of copies unchanged.
            use std::hash::{Hash, Hasher};
            let mut hash = std::collections::hash_map::DefaultHasher::new();
            for stack in inv.iter() {
                stack.hash(&mut hash);
            }
            for equipped in inv.equipped_iter() {
                equipped.hash(&mut hash);
            }
            hash.finish()
        });
    let popup_sig = data_state
        .as_deref()
        .and_then(|d| d.popup.as_ref())
        .map_or(0u64, |p| {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            p.text.hash(&mut h);
            p.selected.hash(&mut h);
            p.buttons.len().hash(&mut h);
            h.finish().max(1)
        });
    let (vp_w, vp_h) = primary_window
        .single()
        .ok()
        .map(|w| (w.width(), w.height()))
        .unwrap_or((1280.0, 720.0));
    if !viewport_is_valid(vp_w, vp_h) {
        *shell = None;
        if !roots.is_empty() {
            for e in &roots {
                commands.entity(e).despawn();
            }
            *last_key = None;
        }
        return;
    }
    let vp_key = ((vp_w.round().max(0.0) as u64) << 32) | (vp_h.round().max(0.0) as u64);
    // Hash active quest target IDs + live quantized world positions so moving targets
    // redraw immediately on the Journal/Map canvas (`B136`).
    let target_sig: u64 = if state.tab == OblivionTab::JournalMap {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        let mix = |h: &mut u64, v: u64| {
            *h ^= v;
            *h = h.wrapping_mul(0x0100_0000_01b3);
        };
        if let Some(ds) = data_state.as_deref() {
            if let Some(g) = script.as_deref().and_then(|s| s.rt.as_ref()).map(|rt| &rt.game) {
                if let Some(aq) = ds.active_quest(Some(g)) {
                    mix(&mut h, u64::from(aq));
                }
                mix(&mut h, g.ui.active_quest_count);
            }
            for chk in ds.marked_targets() {
                mix(&mut h, u64::from(chk.quest.0));
                mix(&mut h, u64::from(chk.target.0));
                if let Some(pos) = sim.as_deref().and_then(|s| s.world.peek(chk.target).map(|r| r.pos)) {
                    mix(&mut h, (pos[0].round() as i32) as u64);
                    mix(&mut h, (pos[1].round() as i32) as u64);
                    mix(&mut h, (pos[2].round() as i32) as u64);
                }
            }
        }
        h
    } else {
        0
    };
    let draw_key: DrawKey = (
        state.tab,
        state.revision,
        inventory_key,
        ui_settings.layout,
        wheel.open,
        wheel.selected_slot,
        state.stats_subtab,
        local_map.revision,
        popup_sig,
        vp_key,
        target_sig,
    );
    if *last_key == Some(draw_key) && !roots.is_empty() {
        return;
    }
    *last_key = Some(draw_key);

    if ui_settings.layout != OblivionUiLayout::Remastered
        || shell.as_ref().is_none_or(|s| roots.get(s.root).is_err())
    {
        *shell = None;
        for e in &roots {
            commands.entity(e).despawn();
        }
    }

    // Optional Remastered full-screen overlay layout (keeps live 3D character right!).
    if ui_settings.layout == OblivionUiLayout::Remastered {
        let state_ref = &mut *state;
        let cache_ref = &*cache;
        let kit_ref = &*kit;
        let local_ref = &*local_map;
        let retained = shell.get_or_insert_with(|| remastered::Shell::new(&mut commands));
        remastered::draw_remastered_journal(
            &mut commands,
            retained,
            state_ref,
            cache_ref,
            kit_ref,
            &mut bsa,
            data.as_deref(),
            &mut images,
            formats.as_deref(),
            sim.as_deref(),
            combat.as_deref(),
            script.as_deref(),
            play.as_deref(),
            location.as_deref(),
            player.as_deref(),
            data_state.as_deref(),
            Some(local_ref),
        );
        commands.entity(retained.overlays)
            .despawn_related::<Children>()
            .with_children(|root_cmds| {
                if wheel.open && matches!(state_ref.tab, OblivionTab::Inventory | OblivionTab::Magic) {
                    let icons = std::array::from_fn(|i| bsa.get(wheel.slots[i].as_ref()?.icon_path(), data.as_deref(), &mut images, formats.as_deref()));
                    hotkey_wheel::draw_hotkey_wheel(root_cmds, &bsa, &wheel, &icons, percent(45), percent(25));
                }
                if let Some(popup) = data_state.as_deref().and_then(|d| d.popup.as_ref()) {
                    journal_map::spawn_fast_travel_popup_bsa(root_cmds, popup, kit_ref, &bsa);
                }
            });
        return;
    }

    // Prepare Classic 2006 left-book tab data + live HUD dock metrics.
    let stats_snap = (state.tab == OblivionTab::Stats).then(|| {
        stats::read_snapshot_bsa(
            sim.as_deref(),
            script.as_deref(),
            &cache,
            &mut bsa,
            data.as_deref(),
            &mut images,
            formats.as_deref(),
        )
    });
    let inv_data = (state.tab == OblivionTab::Inventory).then(|| {
        inventory::read_snapshot_bsa(
            sim.as_deref_mut(),
            script.as_deref_mut(),
            combat.as_deref(),
            &cache,
            state.inv_category,
            &mut bsa,
            data.as_deref(),
            &mut images,
            formats.as_deref(),
        )
    });
    if let Some((_, ref filtered)) = inv_data {
        let sel = state.inv_selected.min(filtered.len().saturating_sub(1));
        state.inv_selected = sel;
        if let Some(row) = filtered.get(sel) {
            state.selected_item_id = Some(row.id);
            state.selected_item_entry = Some(HotkeyEntry::Item {
                id: row.id,
                name: row.name.clone(),
                icon_path: Some(row.resolved_icon_path()),
            });
        } else {
            state.selected_item_id = None;
            state.selected_item_entry = None;
        }
    } else {
        state.selected_item_id = None;
        state.selected_item_entry = None;
    }

    let magic_snap = (state.tab == OblivionTab::Magic).then(|| {
        magic::read_snapshot_bsa(
            script.as_deref(),
            &cache,
            &mut bsa,
            data.as_deref(),
            &mut images,
            formats.as_deref(),
        )
    });
    if let Some(ref snap) = magic_snap {
        let filtered = snap.filtered_spells(state.magic_filter);
        let sel = state.magic_selected.min(filtered.len().saturating_sub(1));
        state.magic_selected = if state.magic_filter == MagicFilter::ActiveEffects {
            state.magic_selected.min(snap.active_effects.len().saturating_sub(1))
        } else { sel };
        if state.magic_filter != MagicFilter::ActiveEffects {
            state.selected_spell_entry = filtered.get(sel).map(|sp| HotkeyEntry::Spell {
                id: sp.id,
                name: sp.name.clone(),
                icon_path: sp.icon_path.to_string(),
            });
        } else {
            state.selected_spell_entry = None;
        }
    } else {
        state.selected_spell_entry = None;
    }

    let journal_snap = (state.tab == OblivionTab::JournalMap).then(|| {
        journal_map::read_snapshot_with_local(
            script.as_deref(),
            sim.as_deref(),
            play.as_deref(),
            location.as_deref(),
            player.as_deref(),
            data_state.as_deref(),
            state.active_quest,
            Some(&*local_map),
        )
    });

    // Live vitals for the integrated bottom HUD dock inside the left book.
    let default_ch = OblivionCharacterState::default();
    let ch = script
        .as_deref()
        .and_then(|s| s.rt.as_ref())
        .and_then(|rt| rt.game.player.oblivion.as_ref())
        .unwrap_or(&default_ch);
    let hp_frac = (ch.health / ch.max_health.max(1.0)).clamp(0.0, 1.0);
    let mp_frac = (ch.magicka / ch.max_magicka().max(1.0)).clamp(0.0, 1.0);
    let fp_frac = (ch.fatigue / ch.max_fatigue().max(1.0)).clamp(0.0, 1.0);
    let heading_rad = player.as_deref().map_or(0.0, |p| p.heading);
    let dock_weapon_icon = inv_data
        .as_ref()
        .and_then(|(snap, _)| snap.equipped_weapon_icon.clone());
    let dock_spell_icon = state.active_spell.and_then(|aid| {
        magic_snap
            .as_ref()
            .and_then(|s| s.spells.iter().find(|sp| sp.id == aid))
            .and_then(|sp| sp.icon_handle.clone())
    });

    // Pre-resolve icon handles for the 8-slot brass Hotkey Wheel when visible.
    let show_wheel =
        wheel.open && matches!(state.tab, OblivionTab::Inventory | OblivionTab::Magic);
    let wheel_icons: [Option<Handle<Image>>; WHEEL_SLOTS] = std::array::from_fn(|i| {
        if !show_wheel {
            return None;
        }
        let entry = wheel.slots.get(i)?.as_ref()?;
        bsa.get(entry.icon_path(), data.as_deref(), &mut images, formats.as_deref())
    });

    let tab = state.tab;
    let stats_subtab = state.stats_subtab;
    let stats_skill_scroll = state.stats_skill_scroll;
    let inv_cat = state.inv_category;
    let inv_sel = state.inv_selected;
    let magic_filter = state.magic_filter;
    let magic_sel = state.magic_selected;
    let active_spell = state.active_spell;
    // Track journal sub-tab in draw key so Q/E cycling redraws immediately.
    let _sub_tab_u8 = journal_map::current_journal_sub_tab().to_u8();
    let _quest_sel = state.quest_selected;
    let _map_mode = state.map_mode;

    // Classic 2006 geometry: NO opaque backdrop over the right half — live 3D character shines!
    // Derive pixel width from viewport height and parchment aspect ratio so ultrawide displays
    // keep crisp book proportions and anchor floating popups directly to the book's right edge.
    let layout = classic_book_layout(tab, vp_w, vp_h);
    let book_width = Val::Px(layout.book_width_px);
    let book_margin = UiRect::left(Val::Px(layout.margin_left_px));

    commands
        .spawn((
            OblivionJournalRoot,
            Node {
                position_type: PositionType::Absolute,
                width: Val::Percent(100.0),
                height: Val::Percent(100.0),
                align_items: AlignItems::Center,
                justify_content: JustifyContent::FlexStart,
                ..default()
            },
            GlobalZIndex(95),
            Name::new("Oblivion classic left-book journal"),
        ))
        .with_children(|root| {
            spawn_bsa_book_shell(
                root,
                &bsa,
                book_width,
                Val::Percent(92.0),
                book_margin,
                tab.page_bg_path(),
                |book| {
                    // Subtle right-aligned utility hint in its own reserved row below the top
                    // bronze clasp and above the active tab title bar (zero overlap across tabs).
                    book.spawn((classic_header_hint_node(), ClassicHeaderHintBar))
                    .with_children(|top| {
                        top.spawn(body_text("F9:\u{00A0}Layout  |  Tab:\u{00A0}Close", 10.5, INK_MUTED));
                    });

                    // Active book content area.
                    book.spawn(Node {
                        width: Val::Percent(100.0),
                        flex_grow: 1.0,
                        min_height: Val::Px(0.0),
                        flex_direction: FlexDirection::Column,
                        row_gap: Val::Px(4.0),
                        overflow: Overflow::clip(),
                        ..default()
                    })
                    .with_children(|body| match tab {
                        OblivionTab::Stats => {
                            if let Some(ref snap) = stats_snap {
                                stats::draw_bsa(
                                    body,
                                    &kit,
                                    &bsa,
                                    snap,
                                    stats_subtab,
                                    stats_skill_scroll,
                                );
                            }
                        }
                        OblivionTab::Inventory => {
                            if let Some((ref snap, ref filtered)) = inv_data {
                                inventory::draw_bsa(
                                    body, &kit, &bsa, snap, filtered, inv_cat, inv_sel,
                                );
                            }
                        }
                        OblivionTab::Magic => {
                            if let Some(ref snap) = magic_snap {
                                magic::draw_bsa(
                                    body,
                                    &kit,
                                    &bsa,
                                    snap,
                                    magic_filter,
                                    magic_sel,
                                    active_spell,
                                );
                            }
                        }
                        OblivionTab::JournalMap => {
                            if let Some(ref snap) = journal_snap {
                                journal_map::draw_journal_map_bsa(
                                    body,
                                    snap,
                                    &state,
                                    &kit,
                                    &bsa,
                                );
                            }
                        }
                    });

                    // Integrated Oblivion bottom HUD dock (`ref_01`, `ref_07`–`ref_12`, `ref_16`–`ref_17`).
                    // On the double-wide Journal & Map spread (`ref_27`, `ref_28`), constrain the dock
                    // to the left book page (`54.5%`) rather than stretching across the unfolded flap.
                    book.spawn(Node {
                        width: if tab == OblivionTab::JournalMap {
                            Val::Percent(54.5)
                        } else {
                            Val::Percent(100.0)
                        },
                        flex_shrink: 0.0,
                        ..default()
                    })
                    .with_children(|dock_slot| {
                        spawn_bsa_hud_dock(
                            dock_slot,
                            &bsa,
                            hp_frac,
                            mp_frac,
                            fp_frac,
                            dock_weapon_icon,
                            dock_spell_icon,
                            heading_rad,
                        );
                    });
                },
            );

            // Floating right-side tooltip popup OR 8-slot brass Hotkey Wheel (`ref_13`, `ref_17`),
            // anchored directly to the measured book right edge and clamped to viewport bounds.
            if show_wheel {
                hotkey_wheel::draw_hotkey_wheel(
                    root,
                    &bsa,
                    &wheel,
                    &wheel_icons,
                    Val::Px(layout.popup_left_px(vp_w, 260.0)),
                    Val::Percent(25.0),
                );
            } else if tab == OblivionTab::Inventory {
                if let Some((_, ref filtered)) = inv_data {
                    if let Some(item) = filtered.get(inv_sel.min(filtered.len().saturating_sub(1)))
                    {
                        inventory::draw_item_popup(
                            root,
                            &bsa,
                            item,
                            Val::Px(layout.popup_left_px(vp_w, inventory::ITEM_POPUP_WIDTH_PX)),
                        );
                    }
                }
            } else if tab == OblivionTab::Magic && magic_filter != MagicFilter::ActiveEffects {
                if let Some(ref snap) = magic_snap {
                    let filtered = snap.filtered_spells(magic_filter);
                    if let Some(sp) = filtered.get(magic_sel.min(filtered.len().saturating_sub(1)))
                    {
                        magic::draw_spell_popup(
                            root,
                            &bsa,
                            snap,
                            sp,
                            active_spell == Some(sp.id),
                            Val::Px(layout.popup_left_px(vp_w, magic::SPELL_POPUP_WIDTH_PX)),
                        );
                    }
                }
            }
            if let Some(popup) = data_state.as_deref().and_then(|d| d.popup.as_ref()) {
                journal_map::spawn_fast_travel_popup_bsa(root, popup, &kit, &bsa);
            }
        });
}

// ---- Pointer observers for sub-tabs, rows, actions & hotkey wheel ----------

pub(crate) fn on_stats_subtab_click(
    click: On<PointerClick>,
    btns: Query<&StatsSubTabButton>,
    mut state: ResMut<OblivionMenuState>,
) {
    if let Ok(b) = btns.get(click.entity) {
        state.stats_subtab = b.0;
        state.stats_skill_scroll = 0;
        state.bump();
    }
}

pub(crate) fn on_hotkey_slot_click(
    click: On<PointerClick>,
    btns: Query<&HotkeySlotButton>,
    mut state: ResMut<OblivionMenuState>,
    mut wheel: ResMut<HotkeyWheelState>,
) {
    if let Ok(b) = btns.get(click.entity) {
        if let Some(entry) = state.active_hotkey_candidate() {
            wheel.assign(b.0, entry);
        } else {
            wheel.selected_slot = b.0 % WHEEL_SLOTS;
        }
        state.bump();
    }
}

pub(crate) fn on_inv_category_click(
    click: On<PointerClick>,
    btns: Query<&InvCategoryButton>,
    mut state: ResMut<OblivionMenuState>,
) {
    if let Ok(b) = btns.get(click.entity) {
        state.inv_category = b.0;
        state.inv_selected = 0;
        state.bump();
    }
}

#[test]
fn inventory_click_actions() {
    assert_eq!(row_action(PointerButton::Primary,false),Some(InvActionButton::EquipUse));
    assert_eq!(row_action(PointerButton::Primary,true),Some(InvActionButton::Drop));
    assert_eq!(row_action(PointerButton::Secondary,false),Some(InvActionButton::Drop));
}

fn commit_click(action: InvActionButton, selected: bool, count: u8) -> bool {
    !matches!(action, InvActionButton::EquipUse) || selected || count >= 2
}

#[test]
fn t130_inventory_activation_requires_selection_or_double_click() {
    use InvActionButton::*;
    assert!(!commit_click(EquipUse, false, 1));
    assert!(commit_click(EquipUse, true, 1));
    assert!(commit_click(EquipUse, false, 2));
    assert!(commit_click(Drop, false, 1));
}

fn row_action(button: PointerButton, shift: bool) -> Option<InvActionButton> {
    match (button,shift) {
        (PointerButton::Primary,false) => Some(InvActionButton::EquipUse),
        (PointerButton::Secondary,_) | (PointerButton::Primary,true) => Some(InvActionButton::Drop),
        _ => None,
    }
}

fn drop_selected(active: &ActiveMenu, id: Option<FormId>, out: &mut MessageWriter<MenuInput>) {
    let Some(m) = active.0.as_ref().filter(|m| m.mode == Mode::Inventory) else { return };
    if let Some(i) = m.list(Side::Player).rows.iter().position(|r| Some(r.item)==id) {
        out.write(MenuInput(Command::Hover(Side::Player,i)));
        out.write(MenuInput(Command::DropSingle));
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn on_inv_row_click(
    click: On<PointerClick>,
    rows: Query<&InvRowButton>,
    keys: Res<ButtonInput<KeyCode>>,
    active: Res<ActiveMenu>,
    mut sfx: MessageWriter<PlayOblivionUiSfx>,
    btns: Query<&InvActionButton>,
    mut state: ResMut<OblivionMenuState>,
    mut cache: ResMut<OblivionMenuCache>,
    play_world: Option<Res<nvf_play::PlayWorld>>,
    (mut magic_rt, mut script, mut aim): (
        Option<ResMut<crate::oblivion_magic::OblivionMagicRuntime>>,
        Option<ResMut<nvf_play::script::ScriptState>>,
        crate::scroll::InventoryAim,
    ),
    mut sim: Option<ResMut<nvf_play::sim::SimState>>,
    mut menu_out: MessageWriter<MenuInput>,
    mut open_sub: MessageWriter<live_submenus::OpenOblivionSubmenu>,
    mut potion_drinks: MessageWriter<crate::oblivion_magic::OblivionPotionDrinkRequest>,
    mut poison_applies: MessageWriter<crate::oblivion_magic::OblivionPoisonApplyRequest>,
) {
    let action = if let Ok(row) = rows.get(click.entity) {
        let Some(action) = row_action(click.button, keys.any_pressed([KeyCode::ShiftLeft,KeyCode::ShiftRight])) else { return };
        let selected = state.inv_selected == row.0 && state.selected_item_id == Some(row.1);
        state.inv_selected = row.0;
        state.selected_item_id = Some(row.1);
        // Retained rows refresh selection, hotkeys and details this frame.
        // Only a committed inventory action can invalidate the journal.
        if !commit_click(action,selected,click.count) { return; }
        action
    } else if let Ok(btn) = btns.get(click.entity) { *btn } else { return };
    sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuClick));
    match action {
        InvActionButton::EquipUse => {
            if let (Some(item_id), Some(sim_state)) = (state.selected_item_id, sim.as_deref_mut()) {
                cache.ensure_loaded(play_world.as_deref());
                if dispatch_inventory_item_action(
                    item_id,
                    sim_state,
                    &cache,
                    (magic_rt.as_deref_mut(), script.as_deref_mut(), &mut aim),
                    &mut open_sub,
                    &mut potion_drinks,
                    &mut poison_applies,
                ) {
                    state.bump();
                }
            }
        }
        InvActionButton::Drop => {
            drop_selected(&active,state.selected_item_id,&mut menu_out);
            state.bump();
        }
        InvActionButton::Repair => {
            open_sub.write(live_submenus::OpenOblivionSubmenu::Repair {
                actor: None,
                name: "Repair Hammer".to_string(),
            });
            state.bump();
        }
    }
}

pub(crate) fn on_magic_filter_click(
    click: On<PointerClick>,
    btns: Query<&MagicFilterButton>,
    mut state: ResMut<OblivionMenuState>,
) {
    if let Ok(b) = btns.get(click.entity) {
        state.magic_filter = b.0;
        state.magic_selected = 0;
        state.bump();
    }
}

pub(crate) fn on_spell_row_click(
    click: On<PointerClick>,
    btns: Query<&SpellRowButton>,
    mut state: ResMut<OblivionMenuState>,
) {
    if let Ok(b) = btns.get(click.entity) {
        state.magic_selected = b.1;
        state.active_spell = Some(b.0);
        state.bump();
    }
}

pub(crate) fn on_quest_filter_click(
    click: On<PointerClick>,
    btns: Query<&QuestFilterButton>,
    mut state: ResMut<OblivionMenuState>,
) {
    if let Ok(b) = btns.get(click.entity) {
        state.quest_filter = b.0;
        state.quest_selected = 0;
        state.bump();
    }
}

pub(crate) fn on_quest_row_click(
    click: On<PointerClick>,
    btns: Query<&QuestRowButton>,
    mut state: ResMut<OblivionMenuState>,
    mut data_state: Option<ResMut<nvf_play::pipboy::data::DataState>>,
    mut script: Option<ResMut<nvf_play::script::ScriptState>>,
) {
    if let Ok(b) = btns.get(click.entity) {
        state.quest_selected = b.1;
        state.active_quest = Some(b.0);
        if let Some(ds) = data_state.as_deref_mut() {
            ds.set_active_quest(Some(b.0.0));
        }
        if let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) {
            rt.game.ui.active_quest = Some(b.0);
            rt.game.refresh_current_objective();
        }
        state.bump();
    }
}

/// Preload the extra Gate-2 verified BSA textures used by the Classic left-book
/// HUD dock, tab frames, tooltip borders, equipped highlight, section flourishes,
/// and fallback item icons (all beyond `assets::OblivionBsaAssets::preload_core`).
fn preload_book_assets(
    bsa: &mut OblivionBsaAssets,
    data: Option<&GameData>,
    images: &mut Assets<Image>,
    formats: Option<&CompressedImageFormatSupport>,
) {
    const BOOK_EXTRA: &[&str] = &[
        paths::DECOR_BLUE_LEFT,
        paths::DECOR_BLUE_RIGHT,
        paths::DEFAULT_ARMOR_ICON,
        paths::DEFAULT_CLUTTER_ICON,
        paths::DEFAULT_POTION_ICON,
        paths::DEFAULT_TORCH_ICON,
        paths::DEFAULT_WEAPON_ICON,
        paths::HUD_BACK,
        paths::HUD_BRACKET_1,
        paths::HUD_COMPASS_FACE,
        paths::HUD_COMPASS_FRAME,
        paths::HUD_DEFAULT_MAGIC,
        paths::HUD_DEFAULT_WEAPON,
        paths::HUD_FRAME,
        paths::HUD_RIBBON_FP_EMPTY,
        paths::HUD_RIBBON_FP_FULL,
        paths::HUD_RIBBON_HP_EMPTY,
        paths::HUD_RIBBON_HP_FULL,
        paths::HUD_RIBBON_MP_EMPTY,
        paths::HUD_RIBBON_MP_FULL,
        paths::INV_HILITE_EQUIPPED,
        paths::LEVEL_UP_ICON,
        paths::MAGIC_POPUP_CORNER,
        paths::MAGIC_POPUP_DIVIDER,
        paths::MAGIC_POPUP_EDGE_H,
        paths::MAGIC_POPUP_EDGE_V,
        paths::SMALL_CHARGE,
        paths::SMALL_SPELL_COST,
        paths::STAT_TITLE_LEFT,
        paths::STAT_TITLE_RIGHT,
        paths::TAB_SEL_OFF,
        paths::TAB_SEL_ON,
    ];
    for p in BOOK_EXTRA {
        let _ = bsa.get(p, data, images, formats);
    }
}

pub(crate) fn on_dock_tab_click(
    click: On<PointerClick>,
    btns: Query<&style::HudDockTabButton>,
    mut state: ResMut<OblivionMenuState>,
    mut ui_sfx: MessageWriter<PlayOblivionUiSfx>,
) {
    if let Ok(btn) = btns.get(click.entity) {
        if state.tab != btn.0 {
            state.set_tab(btn.0);
            ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuClick));
        }
    }
}

pub(crate) fn on_map_mode_click(
    click: On<PointerClick>,
    btns: Query<&MapModeButton>,
    mut state: ResMut<OblivionMenuState>,
) {
    if let Ok(b) = btns.get(click.entity) {
        state.map_mode = b.0;
        state.inspected_pin = None;
        journal_map::set_journal_sub_tab(match b.0 {
            MapMode::Local => journal_map::JournalSubTab::LocalMap,
            MapMode::World => journal_map::JournalSubTab::WorldMap,
        });
        state.bump();
    }
}

const DIGITS: [KeyCode;8] = [
    KeyCode::Digit1,KeyCode::Digit2,KeyCode::Digit3,KeyCode::Digit4,
    KeyCode::Digit5,KeyCode::Digit6,KeyCode::Digit7,KeyCode::Digit8,
];

#[derive(Component)]
struct FieldWheel;

#[allow(clippy::too_many_arguments)]
fn field_wheel(
    mut commands: Commands, active: Res<ActiveMenu>, wheel: Res<HotkeyWheelState>,
    roots: Query<Entity,With<FieldWheel>>, mut bsa: ResMut<OblivionBsaAssets>,
    data: Option<Res<GameData>>, mut images: ResMut<Assets<Image>>,
    formats: Option<Res<CompressedImageFormatSupport>>, mut last: Local<Option<usize>>,
) {
    let slot = (active.0.is_none() && wheel.open).then_some(wheel.selected_slot);
    if slot == *last { return; }
    *last = slot;
    for entity in &roots { commands.entity(entity).try_despawn(); }
    if slot.is_none() { return; }
    bsa.preload_core(data.as_deref(),&mut images,formats.as_deref());
    let icons = std::array::from_fn(|i| bsa.get(wheel.slots[i].as_ref()?.icon_path(),data.as_deref(),&mut images,formats.as_deref()));
    commands.spawn((FieldWheel,GlobalZIndex(98),Node {position_type:PositionType::Absolute,left:percent(50),top:percent(50),..default()}))
        .with_children(|p| hotkey_wheel::draw_hotkey_wheel(p,&bsa,&wheel,&icons,px(-158),px(-158)));
}

fn viewport_is_valid(w: f32, h: f32) -> bool {
    w.is_finite() && h.is_finite() && w >= 1.0 && h >= 1.0
}

#[cfg(test)]
mod zero_viewport_guard_tests {
    use super::*;
    use bevy::window::{PrimaryWindow, Window, WindowResolution};

    fn test_app_with_window(width: u32, height: u32, tab: OblivionTab) -> (App, Entity) {
        use crate::test_fixtures::base;
        use fnv_sim::forms::{ActorBase, BaseData};
        let mut forms = fnv_sim::FormStore::default();
        forms.bases.insert(
            FormId::PLAYER_BASE,
            base(
                FormId::PLAYER_BASE.0,
                Some("Hero"),
                BaseData::Actor(ActorBase {
                    entries: vec![],
                    attributes: None,
                }),
            ),
        );
        forms.sigs.insert(FormId::PLAYER_BASE, *b"NPC_");
        let forms = Box::leak(Box::new(forms));
        let refs = Box::leak(Box::new(fnv_sim::RefTable::default()));
        let mut world = fnv_sim::World::new(forms, refs, default());
        let menu = nvf_play::menu::model::MenuModel::open_inventory(&mut world).unwrap();
        let mut app = App::new();
        app.insert_resource(nvf_play::sim::SimState { forms, refs, world })
            .insert_resource(ActiveMenu(Some(menu)))
            .insert_resource(OblivionMenuState { tab, ..default() })
            .init_resource::<OblivionMenuCache>()
            .init_resource::<OblivionUiKit>()
            .init_resource::<OblivionBsaAssets>()
            .init_resource::<OblivionUiSettings>()
            .init_resource::<HotkeyWheelState>()
            .init_resource::<PortraitOwner>()
            .init_resource::<journal_map::OblivionLocalMapCache>()
            .init_resource::<Assets<Image>>()
            .add_systems(Update, draw_journal);
        let win = app
            .world_mut()
            .spawn((
                Window {
                    resolution: WindowResolution::new(width, height),
                    ..default()
                },
                PrimaryWindow,
            ))
            .id();
        (app, win)
    }

    #[test]
    fn zero_viewport_guard_prevents_panic_and_recovers_on_resize() {
        assert!(!viewport_is_valid(0.0, 0.0));
        assert!(!viewport_is_valid(0.5, 720.0));
        assert!(!viewport_is_valid(f32::NAN, 720.0));
        assert!(viewport_is_valid(1280.0, 720.0));

        for tab in [OblivionTab::JournalMap, OblivionTab::Inventory] {
            let (mut app, win) = test_app_with_window(0, 0, tab);
            // Minimized 0x0 window must not panic and must not spawn menu roots.
            app.update();
            let root_count = app
                .world_mut()
                .query_filtered::<Entity, With<OblivionJournalRoot>>()
                .iter(app.world())
                .count();
            assert_eq!(root_count, 0, "0x0 window must not spawn OblivionJournalRoot for {tab:?}");

            // Restoring window to 1280x720 must recover and spawn the menu cleanly.
            app.world_mut()
                .get_mut::<Window>(win)
                .expect("primary window")
                .resolution
                .set(1280.0, 720.0);
            app.update();
            let root_count_after = app
                .world_mut()
                .query_filtered::<Entity, With<OblivionJournalRoot>>()
                .iter(app.world())
                .count();
            assert!(
                root_count_after >= 1,
                "restored 1280x720 window must spawn OblivionJournalRoot for {tab:?}"
            );

            // Re-minimizing back to 0x0 must despawn existing roots cleanly without panic.
            app.world_mut()
                .get_mut::<Window>(win)
                .expect("primary window")
                .resolution
                .set(0.0, 0.0);
            app.update();
            let root_count_reminimized = app
                .world_mut()
                .query_filtered::<Entity, With<OblivionJournalRoot>>()
                .iter(app.world())
                .count();
            assert_eq!(
                root_count_reminimized, 0,
                "re-minimized 0x0 window must despawn OblivionJournalRoot for {tab:?}"
            );
        }
    }
}

#[cfg(test)]
mod overhaul_tests;
