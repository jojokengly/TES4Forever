//! Authentic TES IV: Oblivion Pause / System Menu rendered with real BSA textures.
//!
//! Strictly gated on [`nvf_assets::data::oblivion_game`]. Fallout: New Vegas and TTW
//! use the shared pause menu and never spawn nodes from this module.
//!
//! Pages:
//! - **Main**: Return, Save, Load, Options, Difficulty & Layout, Quit (plus live status line from `PauseStatus`)
//! - **Load**: real saves from `fnv_save::list` forwarding into `nvf_play::save::LoadRequest`
//! - **Options** opens the shared settings page.
//! - **Difficulty & Layout**: live Difficulty slider (`0..=100`, real `HSCROLL_LINE`/`HSCROLL_MARKER`)
//!   and `Oblivion UI Layout: Classic (2006) / Remastered` toggle syncing `OblivionUiSettings`
//! - **Quit**: Main Menu (`MainMenuRequest`), Exit Game (`AppExit::Success`), Cancel

use nvf_play::pause::{
    new_save_name, queue_manual_save, request_resume, MainMenuRequest, PauseStatus, Paused,
    SaveMenu,
};
use crate::oblivion_menu::style::{body_text, SerifLabel};
use crate::oblivion_menu::assets::{
    current_difficulty, current_ui_layout, format_tamrielic_date, paths, set_difficulty,
    set_ui_layout, spawn_bsa_button_inner, spawn_bsa_nine_slice,
    OblivionBsaAssets, OblivionUiSettings,
};
use nvf_play::save::{LoadRequest, SaveConfig};
use nvf_play::ui_sounds::PlayOblivionUiSfx;
use nvf_play::{PlaySet, PlayState};
use fnv_voice::oblivion_sound_catalog::OblivionUiSfx;
use bevy::app::AppExit;
use bevy::diagnostic::FrameCount;
use bevy::image::CompressedImageFormatSupport;
use bevy::input::mouse::AccumulatedMouseScroll;
use bevy::prelude::*;
use bevy::render::render_resource::TextureFormat;
use bevy::ui::RelativeCursorPosition;
use fnv_save::SaveHeader;
use nvf_assets::GameData;
use std::collections::HashMap;
use std::path::PathBuf;

// ---- Verified Oblivion Pause/System BSA textures (Gate 2 & Gate 4) -------------------

const PAUSE_BSA_PATHS: &[&str] = &[
    paths::GEN_CENTER,
    paths::GEN_TL,
    paths::GEN_TR,
    paths::GEN_BL,
    paths::GEN_BR,
    paths::GEN_EDGE_TOP,
    paths::GEN_EDGE_BOTTOM,
    paths::GEN_EDGE_LEFT,
    paths::GEN_EDGE_RIGHT,
    paths::MSG_FRAME_TOP,
    paths::MSG_FRAME_BOTTOM,
    paths::BUTTON_LONG_OFF,
    paths::BUTTON_LONG_ON,
    paths::BUTTON_SHORT_OFF,
    paths::BUTTON_SHORT_ON,
    paths::HSCROLL_LEFT,
    paths::HSCROLL_RIGHT,
    paths::HSCROLL_LINE,
    paths::HSCROLL_MARKER,
];

const INK_DARK: Color = Color::srgba(0.16, 0.11, 0.06, 0.98);
const INK_MUTED: Color = Color::srgba(0.32, 0.24, 0.14, 0.92);
const BACKDROP_SCRIM: Color = Color::srgba(0.02, 0.015, 0.01, 0.56);
const HIGHLIGHT_ROW: Color = Color::srgba(0.42, 0.24, 0.10, 0.24);
const STATUS_INK: Color = Color::srgba(0.46, 0.18, 0.08, 0.96);

/// Authentic Oblivion Pause System items plus ported NVForever Photo Mode.
const MAIN_ITEMS: [MainAction; 6] = [
    MainAction::Return,
    MainAction::Save,
    MainAction::Load,
    MainAction::Options,
    MainAction::PhotoMode,
    MainAction::Quit,
];

const LOAD_VISIBLE_ROWS: usize = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MainAction {
    Return,
    Save,
    Load,
    Options,
    PhotoMode,
    Quit,
}

impl MainAction {
    const fn label(self) -> &'static str {
        match self {
            Self::Return => "Return",
            Self::Save => "Save",
            Self::Load => "Load",
            Self::Options => "Options",
            Self::PhotoMode => "Photo Mode",
            Self::Quit => "Quit",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OblivionPausePage {
    #[default]
    Main,
    Load,
    Options,
    Quit,
}

#[derive(Resource, Default)]
pub struct OblivionPauseState {
    pub page: OblivionPausePage,
    pub selected: usize,
    pub load_scroll: usize,
    pub saves: Vec<(PathBuf, SaveHeader)>,
    pub save_thumbs: HashMap<PathBuf, Option<Handle<Image>>>,
    pub revision: u64,
    pub drawn_revision: Option<u64>,
    pub bsa_logged: bool,
    /// `true` when the Oblivion Load Game parchment screen was opened from the Main Menu
    /// so Back / Esc returns cleanly to `Page::Main` on the Oblivion title screen.
    pub from_main_menu: bool,
    /// Optional save index awaiting delete confirmation (`"Delete (Del)"`).
    pub delete_confirm: Option<usize>,
    title: TitleReturn,
    title_input_frame: Option<u32>,
}

/// [design] Replace the Quit choices while pending. Latch the request until pause closes.
#[derive(Default, PartialEq, Eq, Clone, Copy)]
enum TitleReturn {
    #[default]
    Idle,
    Confirming,
    Sent,
}

impl OblivionPauseState {
    fn title_action(&mut self, action: PauseBtn, frame: u32) -> Option<MainMenuRequest> {
        if self.page != OblivionPausePage::Quit || self.title_input_frame == Some(frame) {
            return None;
        }
        let (next, selected) = match (self.title, action) {
            (TitleReturn::Idle, PauseBtn::QuitMainMenu) => (TitleReturn::Confirming, 1),
            (TitleReturn::Confirming, PauseBtn::ReturnChoice(true)) => (TitleReturn::Sent, 0),
            (TitleReturn::Confirming, PauseBtn::ReturnChoice(false)) => (TitleReturn::Idle, 0),
            _ => return None,
        };
        self.title_input_frame = Some(frame);
        self.title = next;
        self.selected = selected;
        self.bump();
        if next == TitleReturn::Sent {
            crate::oblivion_telemetry::emit_menu_action("pause_main_menu", true, "pause", "title_menu");
            Some(MainMenuRequest)
        } else {
            None
        }
    }

    fn accepts_click(&self, btn: PauseBtn, frame: u32) -> bool {
        self.title_input_frame != Some(frame) && match self.title {
            TitleReturn::Idle => !matches!(btn, PauseBtn::ReturnChoice(_)),
            TitleReturn::Confirming => matches!(btn, PauseBtn::ReturnChoice(_)),
            TitleReturn::Sent => false,
        }
    }

    fn bump(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }

    fn set_page(&mut self, page: OblivionPausePage) {
        self.page = page;
        self.selected = 0;
        self.load_scroll = 0;
        self.delete_confirm = None;
        self.title = TitleReturn::Idle;
        self.title_input_frame = None;
        self.bump();
    }

    fn reset(&mut self) {
        self.page = OblivionPausePage::Main;
        self.selected = 0;
        self.load_scroll = 0;
        self.saves.clear();
        self.save_thumbs.clear();
        self.drawn_revision = None;
        self.from_main_menu = false;
        self.delete_confirm = None;
        self.title = TitleReturn::Idle;
        self.title_input_frame = None;
        self.bump();
    }

    pub(crate) fn clamp_load_scroll(&mut self) {
        if self.page != OblivionPausePage::Load {
            return;
        }
        let len = self.saves.len();
        if len == 0 {
            self.selected = 0;
            self.load_scroll = 0;
            return;
        }
        self.selected = self.selected.min(len - 1);
        let max_scroll = len.saturating_sub(LOAD_VISIBLE_ROWS);
        if self.selected < self.load_scroll {
            self.load_scroll = self.selected;
        } else if self.selected >= self.load_scroll + LOAD_VISIBLE_ROWS {
            self.load_scroll = self.selected + 1 - LOAD_VISIBLE_ROWS;
        }
        self.load_scroll = self.load_scroll.min(max_scroll);
    }
}

#[derive(Component)]
pub struct OblivionPauseRoot;

#[derive(Component, Clone, Copy, Debug)]
enum PauseBtn {
    Main(MainAction),
    LoadRow(usize),
    LoadSelected,
    LoadScroll(i32),
    DeleteArm,
    DeleteConfirm,
    DeleteCancel,
    DiffStep(i8),
    DiffTrack,
    ToggleLayout,
    BackToMain,
    QuitMainMenu,
    ReturnChoice(bool),
    QuitExit,
}

#[derive(Component)]
struct PauseStatusText;

/// Run condition: true only when running TES IV: Oblivion.
#[inline]
pub fn is_oblivion() -> bool {
    nvf_assets::data::oblivion_game()
}

/// Main menu and pause menu share one settings implementation.
#[inline]
fn settings_page() -> nvf_play::pause::Page {
    nvf_play::pause::Page::Settings { selected: None }
}

pub use nvf_play::pause::{oblivion_owns_page as owns_page, oblivion_shared_page as shared_page};

/// [design] Returns `true` when Oblivion's carved-wood parchment UI owns the active menu screen:
/// either the in-game Pause System menu (`Page::Main` with `MainMenu` closed) or the
/// Oblivion Load Game screen (`Page::Load`, from BOTH Main Menu and Pause menu).
pub fn oblivion_parchment_active(
    page: nvf_play::pause::Page,
    main_open: bool,
    intro_holds: bool,
) -> bool {
    if intro_holds {
        return false;
    }
    matches!(page, nvf_play::pause::Page::Load { .. })
        || (page == nvf_play::pause::Page::Main && !main_open)
}

fn parchment(
    page: Res<nvf_play::pause::Page>,
    menu: Option<Res<nvf_play::main_menu::MainMenu>>,
    intro: Option<Res<nvf_play::intro::Intro>>,
) -> bool {
    oblivion_parchment_active(
        *page,
        menu.is_some_and(|m| m.open),
        intro.is_some_and(|i| i.holds_game()),
    )
}

/// Consumes `PageRequest(Some(Page::Load { .. }))` (e.g., clicking `Load` on the Oblivion
/// Main Menu) and opens Oblivion's carved-wood parchment Load Game screen directly,
/// never falling through to FNV's right-side sidebar or translucent FNV load list.
pub(crate) fn sync_title_load_page(
    mut state: ResMut<OblivionPauseState>,
    mut page: ResMut<nvf_play::pause::Page>,
    mut request: Option<ResMut<nvf_play::pause::PageRequest>>,
    main: Option<Res<nvf_play::main_menu::MainMenu>>,
    cfg: Res<SaveConfig>,
) {
    let main_open = main.as_deref().is_some_and(|m| m.open);
    if let Some(req) = request.as_deref_mut() {
        if matches!(req.0, Some(nvf_play::pause::Page::Load { .. })) {
            req.0 = None;
            *page = nvf_play::pause::Page::Load { selected: 0 };
            refresh_saves(&mut state, &cfg);
            state.from_main_menu = main_open;
            state.set_page(OblivionPausePage::Load);
            return;
        }
    }
    if matches!(*page, nvf_play::pause::Page::Load { .. }) && state.page != OblivionPausePage::Load {
        refresh_saves(&mut state, &cfg);
        state.from_main_menu = main_open;
        state.set_page(OblivionPausePage::Load);
    }
}

/// Label for the Load Game delete button (fixes `"Delete Del)"` -> `"Delete (Del)"`).
pub const LOAD_DELETE_BUTTON_LABEL: &str = "Delete (Del)";

/// Only explicit confirmation consumes an armed index for deletion.
#[derive(Clone, Copy)]
pub(crate) enum DeleteAction {
    Arm(usize),
    Cancel,
    Confirm,
}

pub(crate) fn delete_transition(pending: &mut Option<usize>, action: DeleteAction) -> Option<usize> {
    match action {
        DeleteAction::Arm(index) => *pending = Some(index),
        DeleteAction::Cancel => *pending = None,
        DeleteAction::Confirm => return pending.take(),
    }
    None
}

fn delete_selected_save(state: &mut OblivionPauseState, cfg: &SaveConfig) {
    let Some(idx) = delete_transition(&mut state.delete_confirm, DeleteAction::Confirm) else { return };
    if let Some((path, _)) = state.saves.get(idx).cloned() {
        let _ = std::fs::remove_file(&path);
        state.save_thumbs.remove(&path);
        refresh_saves(state, cfg);
        state.clamp_load_scroll();
        state.bump();
    }
}

/// Pure helper: clamp and step difficulty within `0..=100`.
pub(crate) fn step_difficulty(current: u8, delta: i8) -> u8 {
    let next = i16::from(current.min(100)) + i16::from(delta);
    next.clamp(0, 100) as u8
}

/// Pure helper: map a normalized horizontal track click `[0.0, 1.0]` to difficulty `0..=100`.
pub(crate) fn difficulty_from_fraction(frac: f32) -> u8 {
    if !frac.is_finite() {
        return 50;
    }
    (frac.clamp(0.0, 1.0) * 100.0).round() as u8
}

/// Pure helper: wrap menu row selection cleanly.
pub(crate) fn wrap_selection(current: usize, delta: i32, len: usize) -> usize {
    if len == 0 {
        return 0;
    }
    (current.min(len - 1) as i32 + delta).rem_euclid(len as i32) as usize
}

/// Install Oblivion pause/system menu resources and systems onto `PausePlugin`'s `App`.
pub(crate) fn install(app: &mut App) {
    app.init_resource::<OblivionPauseState>()
        .init_resource::<OblivionBsaAssets>()
        .init_resource::<OblivionUiSettings>()
        .add_systems(
            Update,
            (
                sync_title_load_page.before(nvf_play::pause::PauseChooseSet),
                handle_keys.run_if(parchment).before(nvf_play::pause::PauseChooseSet),
                draw_pause,
                sync_status_text,
            )
                .chain()
                .in_set(PlaySet::Ui)
                .run_if(in_state(PlayState::Menu))
                .run_if(is_oblivion),
        )
        .add_systems(OnExit(PlayState::Menu), close_pause);
    crate::oblivion_options::install(app);
}

fn preload_pause_bsa(
    bsa: &mut OblivionBsaAssets,
    state: &mut OblivionPauseState,
    data: Option<&GameData>,
    images: &mut Assets<Image>,
    formats: Option<&CompressedImageFormatSupport>,
) {
    if state.bsa_logged || data.is_none() {
        return;
    }
    let mut loaded = 0usize;
    let mut missing = 0usize;
    for p in PAUSE_BSA_PATHS {
        if bsa.get(p, data, images, formats).is_some() {
            loaded += 1;
        } else {
            missing += 1;
        }
    }
    state.bsa_logged = true;
    info!("oblivion pause: loaded {loaded} real BSA textures ({missing} missing)");
}

fn refresh_saves(state: &mut OblivionPauseState, cfg: &SaveConfig) {
    state.saves = cfg
        .dir
        .as_deref()
        .map(|d| fnv_save::list_for_game(d, fnv_save::SaveGameKind::Oblivion))
        .unwrap_or_default();
}

fn apply_difficulty(val: u8, ui_settings: Option<&mut OblivionUiSettings>) {
    let clamped = val.min(100);
    set_difficulty(clamped);
    if let Some(s) = ui_settings {
        s.set_difficulty(clamped);
    }
}

fn toggle_ui_layout(ui_settings: Option<&mut OblivionUiSettings>) {
    let next = current_ui_layout().toggle();
    set_ui_layout(next);
    if let Some(s) = ui_settings {
        s.set_layout(next);
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn handle_keys(
    keys: Res<ButtonInput<KeyCode>>,
    scroll: Res<AccumulatedMouseScroll>,
    paused: Res<Paused>,
    mut state: ResMut<OblivionPauseState>,
    mut shared_page: ResMut<nvf_play::pause::Page>,
    mut commands: Commands,
    mut menu: SaveMenu,
    mut photo_ask: Option<ResMut<nvf_play_photo::photo_mode::PhotoRequest>>,
    mut ui_settings: Option<ResMut<OblivionUiSettings>>,
    frame: Res<FrameCount>,
    mut to_main: MessageWriter<MainMenuRequest>,
    mut exit: MessageWriter<AppExit>,
    mut ui_sfx: MessageWriter<PlayOblivionUiSfx>,
) {
    if !paused.0 && !matches!(*shared_page, nvf_play::pause::Page::Load { .. }) {
        return;
    }

    if state.title == TitleReturn::Sent || state.title_input_frame == Some(frame.0) {
        return;
    }
    if keys.just_pressed(KeyCode::Escape) && state.title == TitleReturn::Confirming {
        state.title_action(PauseBtn::ReturnChoice(false), frame.0);
        ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuCancel));
        return;
    }
    if keys.just_pressed(KeyCode::Escape) {
        ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuCancel));
        match state.page {
            OblivionPausePage::Main => commands.queue(request_resume),
            OblivionPausePage::Load => {
                if state.delete_confirm.is_some() {
                    delete_transition(&mut state.delete_confirm, DeleteAction::Cancel);
                    state.bump();
                } else if state.from_main_menu
                    || matches!(*shared_page, nvf_play::pause::Page::Load { .. })
                {
                    *shared_page = nvf_play::pause::Page::Main;
                    state.reset();
                } else {
                    state.set_page(OblivionPausePage::Main);
                }
            }
            OblivionPausePage::Options | OblivionPausePage::Quit => {
                state.set_page(OblivionPausePage::Main);
            }
        }
        return;
    }

    let up = keys.just_pressed(KeyCode::ArrowUp) || keys.just_pressed(KeyCode::KeyW);
    let down = keys.just_pressed(KeyCode::ArrowDown) || keys.just_pressed(KeyCode::KeyS);
    let left = keys.just_pressed(KeyCode::ArrowLeft) || keys.just_pressed(KeyCode::KeyA);
    let right = keys.just_pressed(KeyCode::ArrowRight) || keys.just_pressed(KeyCode::KeyD);
    let pick = keys.just_pressed(KeyCode::Enter)
        || keys.just_pressed(KeyCode::NumpadEnter)
        || keys.just_pressed(KeyCode::Space);

    if state.title == TitleReturn::Confirming {
        if up || down || left || right {
            state.selected ^= 1;
            state.bump();
            ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuFocus));
        } else if pick {
            let yes = state.selected == 0;
            if let Some(request) = state.title_action(PauseBtn::ReturnChoice(yes), frame.0) {
                to_main.write(request);
            }
            ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuClick));
        }
        return;
    }

    match state.page {
        OblivionPausePage::Main => {
            if up {
                state.selected = wrap_selection(state.selected, -1, MAIN_ITEMS.len());
                state.bump();
                ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuFocus));
            } else if down {
                state.selected = wrap_selection(state.selected, 1, MAIN_ITEMS.len());
                state.bump();
                ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuFocus));
            } else if pick {
                if let Some(&action) = MAIN_ITEMS.get(state.selected) {
                    ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuClick));
                    run_main_action(action, &mut state, &mut commands, &mut menu, photo_ask.as_deref_mut());
                }
            }
        }
        OblivionPausePage::Load => {
            if state.delete_confirm.is_some() {
                if keys.just_pressed(KeyCode::KeyY) || pick {
                    ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuClick));
                    delete_selected_save(&mut state, &menu.cfg);
                } else if keys.just_pressed(KeyCode::KeyN) {
                    ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuCancel));
                    delete_transition(&mut state.delete_confirm, DeleteAction::Cancel);
                    state.bump();
                }
                return;
            }
            let len = state.saves.len();
            if len > 0 {
                if keys.just_pressed(KeyCode::Delete) {
                    ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuClick));
                    let idx = state.selected;
                    delete_transition(&mut state.delete_confirm, DeleteAction::Arm(idx));
                    state.bump();
                    return;
                }
                if scroll.delta.y.abs() > 0.01 {
                    let max_scroll = len.saturating_sub(LOAD_VISIBLE_ROWS) as i32;
                    let step = if scroll.delta.y > 0.0 { -1 } else { 1 };
                    let next = (state.load_scroll as i32 + step).clamp(0, max_scroll) as usize;
                    if next != state.load_scroll {
                        state.load_scroll = next;
                        state.selected = state
                            .selected
                            .clamp(state.load_scroll, (state.load_scroll + LOAD_VISIBLE_ROWS - 1).min(len - 1));
                        state.bump();
                    }
                }
                if up {
                    state.selected = wrap_selection(state.selected, -1, len);
                    state.clamp_load_scroll();
                    state.bump();
                    ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuFocus));
                } else if down {
                    state.selected = wrap_selection(state.selected, 1, len);
                    state.clamp_load_scroll();
                    state.bump();
                    ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuFocus));
                } else if pick {
                    if let Some((path, _)) = state.saves.get(state.selected) {
                        ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuClick));
                        menu.loads.write(LoadRequest { path: path.clone() });
                    }
                }
            }
        }
        OblivionPausePage::Options => {
            if up || down {
                let delta = if up { -1 } else { 1 };
                state.selected = wrap_selection(state.selected, delta, 3);
                state.bump();
                ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuFocus));
            } else if (left || right) && state.selected == 0 {
                let step = if left { -5 } else { 5 };
                let next = step_difficulty(current_difficulty(), step);
                apply_difficulty(next, ui_settings.as_deref_mut());
                state.bump();
                ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuPrevNext));
            } else if pick {
                match state.selected {
                    1 => {
                        toggle_ui_layout(ui_settings.as_deref_mut());
                        state.bump();
                        ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuClick));
                    }
                    2 => {
                        ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuCancel));
                        state.set_page(OblivionPausePage::Main);
                    }
                    _ => {}
                }
            }
        }
        OblivionPausePage::Quit => {
            if up || down {
                let delta = if up { -1 } else { 1 };
                state.selected = wrap_selection(state.selected, delta, 3);
                state.bump();
                ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuFocus));
            } else if pick {
                ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuClick));
                match state.selected {
                    0 => {
                        state.title_action(PauseBtn::QuitMainMenu, frame.0);
                    }
                    1 => {
                        exit.write(AppExit::Success);
                    }
                    _ => state.set_page(OblivionPausePage::Main),
                }
            }
        }
    }
}

fn run_main_action(
    action: MainAction,
    state: &mut OblivionPauseState,
    commands: &mut Commands,
    menu: &mut SaveMenu,
    photo_ask: Option<&mut nvf_play_photo::photo_mode::PhotoRequest>,
) {
    match action {
        MainAction::Return => commands.queue(request_resume),
        MainAction::Save => {
            let name = new_save_name(&menu.cfg);
            queue_manual_save(menu, name, false);
            state.bump();
        }
        MainAction::Load => {
            refresh_saves(state, &menu.cfg);
            state.set_page(OblivionPausePage::Load);
        }
        MainAction::Options => commands.insert_resource(nvf_play::pause::PageRequest(Some(settings_page()))),
        MainAction::PhotoMode => {
            if let Some(p) = photo_ask {
                info!("oblivion pause menu: photo mode");
                p.0 = true;
                commands.queue(request_resume);
            } else {
                warn!("oblivion pause menu: photo mode is not installed");
            }
        }
        MainAction::Quit => state.set_page(OblivionPausePage::Quit),
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_pause(
    mut commands: Commands,
    paused: Res<Paused>,
    mut state: ResMut<OblivionPauseState>,
    status: Res<PauseStatus>,
    data: Option<Res<GameData>>,
    mut images: ResMut<Assets<Image>>,
    formats: Option<Res<CompressedImageFormatSupport>>,
    mut bsa: ResMut<OblivionBsaAssets>,
    roots: Query<Entity, With<OblivionPauseRoot>>,
    page: Res<nvf_play::pause::Page>,
    main: Option<Res<nvf_play::main_menu::MainMenu>>,
    intro: Option<Res<nvf_play::intro::Intro>>,
) {
    if (!paused.0 && !matches!(*page, nvf_play::pause::Page::Load { .. }))
        || !parchment(page, main, intro)
    {
        if state.title != TitleReturn::Idle {
            state.reset();
        }
        for e in &roots { commands.entity(e).try_despawn(); }
        return;
    }
    preload_pause_bsa(
        &mut bsa,
        &mut state,
        data.as_deref(),
        &mut images,
        formats.as_deref(),
    );
    if !roots.is_empty() && state.drawn_revision == Some(state.revision) {
        return;
    }
    for e in &roots {
        commands.entity(e).try_despawn();
    }

    let page = state.page;
    state.clamp_load_scroll();
    let selected = state.selected;
    let load_scroll = state.load_scroll;
    // Lazily decode `.nvfsave` PNG thumbnails for visible rows on the Load page.
    if page == OblivionPausePage::Load {
        let visible_paths: Vec<PathBuf> = state
            .saves
            .iter()
            .skip(load_scroll)
            .take(LOAD_VISIBLE_ROWS)
            .map(|(p, _)| p.clone())
            .collect();
        for p in visible_paths {
            state.save_thumbs.entry(p.clone()).or_insert_with(|| {
                let hdr = fnv_save::read_header(&p).ok()?;
                let (w, h, rgba) = nvf_play::save::decode_thumbnail(&hdr.shot)?;
                let img = nvf_assets::texture::checked_image(
                    w,
                    h,
                    1,
                    TextureFormat::Rgba8UnormSrgb,
                    rgba,
                )
                .ok()?;
                Some(images.add(img))
            });
        }
    }
    let saves = state.saves.clone();
    let save_thumbs = state.save_thumbs.clone();
    let delete_confirm = state.delete_confirm;
    let confirming = state.title != TitleReturn::Idle;
    let status_line = status.line.clone();
    let difficulty = current_difficulty();
    let layout = current_ui_layout();
    state.drawn_revision = Some(state.revision);

    let (panel_w, panel_h) = match page {
        OblivionPausePage::Main => (420.0, 540.0),
        OblivionPausePage::Load => (700.0, 580.0),
        OblivionPausePage::Options => (560.0, 430.0),
        OblivionPausePage::Quit => (460.0, 368.0),
    };

    commands
        .spawn((
            OblivionPauseRoot,
            Node {
                position_type: PositionType::Absolute,
                width: Val::Percent(100.0),
                height: Val::Percent(100.0),
                align_items: AlignItems::Center,
                justify_content: JustifyContent::Center,
                ..default()
            },
            BackgroundColor(BACKDROP_SCRIM),
            GlobalZIndex(125),
        ))
        .with_children(|root| {
            spawn_bsa_nine_slice(
                root,
                &bsa,
                Val::Px(panel_w),
                Val::Px(panel_h),
                24.0,
                Color::WHITE,
                |panel| {
                    // Ornate header border strip (`MSG_FRAME_TOP`).
                    if let Some(top_f) = bsa.peek(paths::MSG_FRAME_TOP) {
                        panel.spawn((
                            Node {
                                position_type: PositionType::Absolute,
                                left: Val::Px(14.0),
                                right: Val::Px(14.0),
                                top: Val::Px(8.0),
                                height: Val::Px(18.0),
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
                    // Ornate footer border strip (`MSG_FRAME_BOTTOM`).
                    if let Some(bot_f) = bsa.peek(paths::MSG_FRAME_BOTTOM) {
                        panel.spawn((
                            Node {
                                position_type: PositionType::Absolute,
                                left: Val::Px(14.0),
                                right: Val::Px(14.0),
                                bottom: Val::Px(8.0),
                                height: Val::Px(18.0),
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

                    panel
                        .spawn(Node {
                            width: Val::Percent(100.0),
                            height: Val::Percent(100.0),
                            flex_direction: FlexDirection::Column,
                            align_items: AlignItems::Center,
                            padding: UiRect::axes(Val::Px(18.0), Val::Px(16.0)),
                            row_gap: Val::Px(12.0),
                            ..default()
                        })
                        .with_children(|body| {
                            let title = match page {
                                OblivionPausePage::Main => "System",
                                OblivionPausePage::Load => "Load Game",
                                OblivionPausePage::Options => "Difficulty & Layout",
                                OblivionPausePage::Quit => "Quit Game",
                            };
                            // Full-width centered title row so "Load Game" never wraps onto two lines.
                            body.spawn(Node {
                                width: Val::Percent(100.0),
                                justify_content: JustifyContent::Center,
                                align_items: AlignItems::Center,
                                flex_shrink: 0.0,
                                ..default()
                            })
                            .with_children(|hdr| {
                                hdr.spawn(body_text(title, 24.0, INK_DARK));
                            });

                            match page {
                                OblivionPausePage::Main => {
                                    for (idx, action) in MAIN_ITEMS.iter().copied().enumerate() {
                                        spawn_menu_button(
                                            body,
                                            &bsa,
                                            action.label(),
                                            idx == selected,
                                            true,
                                            310.0,
                                            46.0,
                                            PauseBtn::Main(action),
                                        );
                                    }
                                    body.spawn((
                                        PauseStatusText,
                                        Node {
                                            margin: UiRect::top(Val::Px(8.0)),
                                            ..default()
                                        },
                                        body_text(status_line, 13.0, STATUS_INK),
                                    ));
                                }
                                OblivionPausePage::Load => {
                                    draw_load_page(
                                        body,
                                        &bsa,
                                        &saves,
                                        &save_thumbs,
                                        selected,
                                        load_scroll,
                                        delete_confirm,
                                    );
                                }
                                OblivionPausePage::Options => {
                                    draw_options_page(body, &bsa, difficulty, layout, selected);
                                }
                                OblivionPausePage::Quit if confirming => {
                                    body.spawn(body_text("Return to the Main Menu?", 16.0, INK_DARK));
                                    for (index, (label, yes)) in [("Yes", true), ("No", false)].into_iter().enumerate() {
                                        spawn_menu_button(
                                            body, &bsa, label, selected == index, true, 240.0, 44.0,
                                            PauseBtn::ReturnChoice(yes),
                                        );
                                    }
                                }
                                OblivionPausePage::Quit => {
                                    body.spawn(Node {
                                        width: Val::Percent(100.0),
                                        max_width: Val::Percent(100.0),
                                        padding: UiRect::horizontal(Val::Px(14.0)),
                                        justify_content: JustifyContent::Center,
                                        align_items: AlignItems::Center,
                                        ..default()
                                    })
                                    .with_children(|prompt| {
                                        prompt.spawn((
                                            Node {
                                                max_width: Val::Percent(100.0),
                                                ..default()
                                            },
                                            body_text(
                                                "Return to the Main Menu\nor exit Oblivion?",
                                                14.0,
                                                INK_MUTED,
                                            ),
                                        ));
                                    });
                                    spawn_menu_button(
                                        body,
                                        &bsa,
                                        "Main Menu",
                                        selected == 0,
                                        true,
                                        240.0,
                                        44.0,
                                        PauseBtn::QuitMainMenu,
                                    );
                                    spawn_menu_button(
                                        body,
                                        &bsa,
                                        "Exit Game",
                                        selected == 1,
                                        true,
                                        240.0,
                                        44.0,
                                        PauseBtn::QuitExit,
                                    );
                                    spawn_menu_button(
                                        body,
                                        &bsa,
                                        "Cancel",
                                        selected == 2,
                                        true,
                                        240.0,
                                        44.0,
                                        PauseBtn::BackToMain,
                                    );
                                }
                            }
                        });
                },
            );
        });
}

#[allow(clippy::too_many_arguments)]
fn spawn_menu_button(
    parent: &mut ChildSpawnerCommands,
    bsa: &OblivionBsaAssets,
    label: &str,
    active: bool,
    long: bool,
    width_px: f32,
    height_px: f32,
    action: PauseBtn,
) {
    parent
        .spawn((
            Node {
                position_type: PositionType::Relative,
                width: Val::Px(width_px),
                height: Val::Px(height_px),
                align_items: AlignItems::Center,
                justify_content: JustifyContent::Center,
                flex_shrink: 0.0,
                ..default()
            },
            action,
            Pickable::default(),
        ))
        .with_children(|btn| {
            spawn_bsa_button_inner(
                btn,
                bsa,
                label,
                active,
                long,
                if active {
                    Color::srgb(0.42, 0.10, 0.06)
                } else {
                    INK_DARK
                },
            );
        })
        .observe(on_pause_btn_click);
}

fn draw_load_page(
    body: &mut ChildSpawnerCommands,
    bsa: &OblivionBsaAssets,
    saves: &[(PathBuf, SaveHeader)],
    save_thumbs: &HashMap<PathBuf, Option<Handle<Image>>>,
    selected: usize,
    scroll: usize,
    delete_confirm: Option<usize>,
) {
    let total = saves.len();
    let max_scroll = total.saturating_sub(LOAD_VISIBLE_ROWS);
    let clamped_scroll = scroll.min(max_scroll);

    body.spawn(Node {
        width: Val::Percent(100.0),
        flex_grow: 1.0,
        min_height: Val::Px(0.0),
        flex_direction: FlexDirection::Column,
        row_gap: Val::Px(6.0),
        overflow: Overflow::clip(),
        ..default()
    })
    .with_children(|list| {
        if saves.is_empty() {
            list.spawn(body_text("No saved games found.", 15.0, INK_MUTED));
        } else {
            for (idx, (path, hdr)) in saves
                .iter()
                .enumerate()
                .skip(clamped_scroll)
                .take(LOAD_VISIBLE_ROWS)
            {
                let is_sel = idx == selected;
                let file_name = path
                    .file_stem()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_else(|| "Save".into());
                let date_str = format_tamrielic_date(
                    hdr.game_year as i32,
                    hdr.game_month,
                    hdr.game_day,
                    hdr.game_hour,
                );
                let thumb = save_thumbs.get(path).and_then(|o| o.clone());
                list.spawn((
                    Node {
                        width: Val::Percent(100.0),
                        height: Val::Px(72.0),
                        flex_shrink: 0.0,
                        flex_direction: FlexDirection::Row,
                        align_items: AlignItems::Center,
                        column_gap: Val::Px(12.0),
                        padding: UiRect::axes(Val::Px(10.0), Val::Px(6.0)),
                        border: UiRect::all(Val::Px(if is_sel { 1.5 } else { 1.0 })),
                        ..default()
                    },
                    BorderColor::all(if is_sel {
                        Color::srgba(0.46, 0.22, 0.08, 0.72)
                    } else {
                        Color::srgba(0.42, 0.28, 0.14, 0.22)
                    }),
                    BackgroundColor(if is_sel { HIGHLIGHT_ROW } else { Color::NONE }),
                    PauseBtn::LoadRow(idx),
                    Pickable::default(),
                ))
                .with_children(|row| {
                    // 16:9 Save Screenshot Thumbnail framed cleanly beside each save row.
                    row.spawn((
                        Node {
                            width: Val::Px(104.0),
                            height: Val::Px(58.0),
                            flex_shrink: 0.0,
                            border: UiRect::all(Val::Px(1.5)),
                            align_items: AlignItems::Center,
                            justify_content: JustifyContent::Center,
                            overflow: Overflow::clip(),
                            ..default()
                        },
                        BorderColor::all(Color::srgba(0.36, 0.24, 0.11, 0.85)),
                        BackgroundColor(Color::srgba(0.20, 0.14, 0.08, 0.35)),
                        Pickable::IGNORE,
                    ))
                    .with_children(|shot| {
                        if let Some(handle) = thumb {
                            shot.spawn((
                                Node {
                                    width: Val::Percent(100.0),
                                    height: Val::Percent(100.0),
                                    ..default()
                                },
                                ImageNode {
                                    image_mode: NodeImageMode::Stretch,
                                    ..ImageNode::new(handle)
                                },
                                Pickable::IGNORE,
                            ));
                        } else {
                            shot.spawn(body_text("No Shot", 10.5, INK_MUTED));
                        }
                    });

                    // Save title, player level, location, and Tamrielic date.
                    row.spawn(Node {
                        flex_grow: 1.0,
                        min_width: Val::Px(0.0),
                        flex_direction: FlexDirection::Column,
                        row_gap: Val::Px(2.0),
                        overflow: Overflow::clip(),
                        ..default()
                    })
                    .with_children(|col| {
                        col.spawn(body_text(
                            format!("{file_name} — {} (Lv. {})", hdr.player_name, hdr.level),
                            14.0,
                            INK_DARK,
                        ));
                        col.spawn(body_text(
                            format!("{}  |  {date_str}", hdr.location),
                            11.5,
                            INK_MUTED,
                        ));
                    });
                })
                .observe(on_pause_btn_click);
            }
        }
    });

    // Scroll controls & footer bar when there are more saves than fit at once.
    body.spawn(Node {
        width: Val::Percent(100.0),
        flex_shrink: 0.0,
        flex_direction: FlexDirection::Row,
        align_items: AlignItems::Center,
        justify_content: JustifyContent::SpaceBetween,
        padding: UiRect::horizontal(Val::Px(6.0)),
        ..default()
    })
    .with_children(|foot| {
        if total > LOAD_VISIBLE_ROWS {
            let first_n = clamped_scroll + 1;
            let last_n = (clamped_scroll + LOAD_VISIBLE_ROWS).min(total);
            foot.spawn(Node {
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                column_gap: Val::Px(8.0),
                ..default()
            })
            .with_children(|sc| {
                spawn_menu_button(sc, bsa, "Up", clamped_scroll > 0, false, 72.0, 34.0, PauseBtn::LoadScroll(-1));
                sc.spawn(body_text(format!("{first_n}-{last_n} of {total}"), 12.0, INK_MUTED));
                spawn_menu_button(sc, bsa, "Down", clamped_scroll < max_scroll, false, 84.0, 34.0, PauseBtn::LoadScroll(1));
            });
        } else {
            foot.spawn(Node::default());
        }
        if let Some(_del_idx) = delete_confirm {
            foot.spawn(Node {
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                column_gap: Val::Px(8.0),
                ..default()
            })
            .with_children(|confirm| {
                confirm.spawn(body_text("Delete this save?", 13.0, STATUS_INK));
                spawn_menu_button(confirm, bsa, "Yes", true, false, 84.0, 36.0, PauseBtn::DeleteConfirm);
                spawn_menu_button(confirm, bsa, "Cancel", false, false, 100.0, 36.0, PauseBtn::DeleteCancel);
            });
        } else {
            foot.spawn(Node {
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                column_gap: Val::Px(10.0),
                ..default()
            })
            .with_children(|actions| {
                if !saves.is_empty() {
                    spawn_menu_button(
                        actions,
                        bsa,
                        "Load",
                        true,
                        false,
                        116.0,
                        40.0,
                        PauseBtn::LoadSelected,
                    );
                    spawn_menu_button(
                        actions,
                        bsa,
                        LOAD_DELETE_BUTTON_LABEL,
                        false,
                        false,
                        150.0,
                        40.0,
                        PauseBtn::DeleteArm,
                    );
                }
                spawn_menu_button(
                    actions,
                    bsa,
                    "Back",
                    false,
                    false,
                    120.0,
                    40.0,
                    PauseBtn::BackToMain,
                );
            });
        }
    });
}

fn draw_options_page(
    body: &mut ChildSpawnerCommands,
    bsa: &OblivionBsaAssets,
    difficulty: u8,
    layout: crate::oblivion_menu::assets::OblivionUiLayout,
    selected: usize,
) {
    // Difficulty Slider (0..=100) using real `HSCROLL_LEFT` / `HSCROLL_LINE` / `HSCROLL_MARKER` / `HSCROLL_RIGHT`.
    body.spawn(Node {
        width: Val::Percent(100.0),
        flex_direction: FlexDirection::Column,
        align_items: AlignItems::Center,
        row_gap: Val::Px(6.0),
        padding: UiRect::axes(Val::Px(8.0), Val::Px(6.0)),
        ..default()
    })
    .with_children(|sec| {
        sec.spawn(body_text(format!("Difficulty: {difficulty}"), 16.0, if selected == 0 { STATUS_INK } else { INK_DARK }));
        sec.spawn(Node {
            width: Val::Percent(100.0),
            height: Val::Px(32.0),
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::Center,
            justify_content: JustifyContent::Center,
            column_gap: Val::Px(6.0),
            ..default()
        })
        .with_children(|row| {
            // Left arrow (`HSCROLL_LEFT`).
            row.spawn((
                Node {
                    width: Val::Px(26.0),
                    height: Val::Px(26.0),
                    align_items: AlignItems::Center,
                    justify_content: JustifyContent::Center,
                    ..default()
                },
                PauseBtn::DiffStep(-5),
                Pickable::default(),
            ))
            .with_children(|arrow| {
                crate::oblivion_menu::submenus::spawn_scroll_part(arrow, Some(bsa), paths::HSCROLL_LEFT);
            })
            .observe(on_pause_btn_click);

            // Track (`HSCROLL_LINE`) + Marker (`HSCROLL_MARKER`).
            let frac = f32::from(difficulty) / 100.0;
            row.spawn((
                Node {
                    position_type: PositionType::Relative,
                    width: Val::Px(280.0),
                    height: Val::Px(26.0),
                    align_items: AlignItems::Center,
                    ..default()
                },
                RelativeCursorPosition::default(),
                PauseBtn::DiffTrack,
                Pickable::default(),
            ))
            .with_children(|track| {
                if let Some(line_tex) = bsa.peek(paths::HSCROLL_LINE) {
                    track.spawn((
                        Node {
                            position_type: PositionType::Absolute,
                            left: Val::Px(0.0),
                            right: Val::Px(0.0),
                            top: Val::Px(9.0),
                            height: Val::Px(8.0),
                            ..default()
                        },
                        ImageNode {
                            color: Color::WHITE,
                            image_mode: NodeImageMode::Stretch,
                            rect: Some(Rect::new(0.0, 0.0, 723.0, 16.0)),
                            ..ImageNode::new(line_tex)
                        },
                        Pickable::IGNORE,
                    ));
                }
                if let Some(marker_tex) = bsa.peek(paths::HSCROLL_MARKER) {
                    let marker_left = (frac * (280.0 - 22.0)).clamp(0.0, 258.0);
                    track.spawn((
                        Node {
                            position_type: PositionType::Absolute,
                            left: Val::Px(marker_left),
                            top: Val::Px(2.0),
                            width: Val::Px(22.0),
                            height: Val::Px(22.0),
                            ..default()
                        },
                        ImageNode {
                            color: Color::WHITE,
                            image_mode: NodeImageMode::Stretch,
                            rect: Some(Rect::new(0.0, 0.0, 40.0, 34.0)),
                            ..ImageNode::new(marker_tex)
                        },
                        Pickable::IGNORE,
                    ));
                }
            })
            .observe(on_pause_btn_click);

            // Right arrow (`HSCROLL_RIGHT`).
            row.spawn((
                Node {
                    width: Val::Px(26.0),
                    height: Val::Px(26.0),
                    align_items: AlignItems::Center,
                    justify_content: JustifyContent::Center,
                    ..default()
                },
                PauseBtn::DiffStep(5),
                Pickable::default(),
            ))
            .with_children(|arrow| {
                crate::oblivion_menu::submenus::spawn_scroll_part(arrow, Some(bsa), paths::HSCROLL_RIGHT);
            })
            .observe(on_pause_btn_click);
        });
    });

    // Oblivion UI Layout toggle (`Classic (2006)` / `Remastered`).
    let layout_label = format!("UI Layout: {}", layout.label());
    spawn_menu_button(
        body,
        bsa,
        &layout_label,
        selected == 1,
        true,
        420.0,
        46.0,
        PauseBtn::ToggleLayout,
    );

    // Back button.
    spawn_menu_button(
        body,
        bsa,
        "Back",
        selected == 2,
        false,
        160.0,
        40.0,
        PauseBtn::BackToMain,
    );
}

#[allow(clippy::too_many_arguments)]
fn on_pause_btn_click(
    click: On<PointerClick>,
    btns: Query<(&PauseBtn, Option<&RelativeCursorPosition>)>,
    mut state: ResMut<OblivionPauseState>,
    mut shared_page: ResMut<nvf_play::pause::Page>,
    mut commands: Commands,
    mut menu: SaveMenu,
    mut photo_ask: Option<ResMut<nvf_play_photo::photo_mode::PhotoRequest>>,
    mut ui_settings: Option<ResMut<OblivionUiSettings>>,
    frame: Res<FrameCount>,
    mut to_main: MessageWriter<MainMenuRequest>,
    mut exit: MessageWriter<AppExit>,
    mut ui_sfx: MessageWriter<PlayOblivionUiSfx>,
) {
    let Ok((btn, rel)) = btns.get(click.entity) else {
        return;
    };
    if !state.accepts_click(*btn, frame.0) {
        return;
    }
    if state.delete_confirm.is_some() && !matches!(*btn, PauseBtn::DeleteConfirm | PauseBtn::DeleteCancel) {
        return;
    }
    match *btn {
        PauseBtn::Main(action) => {
            ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuClick));
            run_main_action(action, &mut state, &mut commands, &mut menu, photo_ask.as_deref_mut());
        }
        PauseBtn::LoadRow(idx) => {
            if let Some((path, _)) = state.saves.get(idx) {
                ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuClick));
                if state.selected == idx {
                    menu.loads.write(LoadRequest { path: path.clone() });
                } else {
                    state.selected = idx;
                    state.delete_confirm = None;
                    state.bump();
                }
            }
        }
        PauseBtn::LoadSelected => {
            if let Some((path, _)) = state.saves.get(state.selected) {
                ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuClick));
                menu.loads.write(LoadRequest { path: path.clone() });
            }
        }
        PauseBtn::DeleteArm => {
            if !state.saves.is_empty() {
                ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuClick));
                let idx = state.selected;
                delete_transition(&mut state.delete_confirm, DeleteAction::Arm(idx));
                state.bump();
            }
        }
        PauseBtn::DeleteConfirm => {
            ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuClick));
            delete_selected_save(&mut state, &menu.cfg);
        }
        PauseBtn::DeleteCancel => {
            ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuCancel));
            delete_transition(&mut state.delete_confirm, DeleteAction::Cancel);
            state.bump();
        }
        PauseBtn::LoadScroll(delta) => {
            let max_scroll = state.saves.len().saturating_sub(LOAD_VISIBLE_ROWS) as i32;
            let next = (state.load_scroll as i32 + delta).clamp(0, max_scroll) as usize;
            if next != state.load_scroll {
                state.load_scroll = next;
                if !state.saves.is_empty() {
                    let max_sel = (state.load_scroll + LOAD_VISIBLE_ROWS - 1).min(state.saves.len() - 1);
                    state.selected = state.selected.clamp(state.load_scroll, max_sel);
                }
                state.bump();
                ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuFocus));
            }
        }
        PauseBtn::DiffStep(delta) => {
            ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuPrevNext));
            let next = step_difficulty(current_difficulty(), delta);
            apply_difficulty(next, ui_settings.as_deref_mut());
            state.selected = 0;
            state.bump();
        }
        PauseBtn::DiffTrack => {
            if let Some(norm) = rel.and_then(|r| r.normalized) {
                ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuPrevNext));
                let frac = norm.x + 0.5;
                let next = difficulty_from_fraction(frac);
                apply_difficulty(next, ui_settings.as_deref_mut());
                state.selected = 0;
                state.bump();
            }
        }
        PauseBtn::ToggleLayout => {
            ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuClick));
            toggle_ui_layout(ui_settings.as_deref_mut());
            state.selected = 1;
            state.bump();
        }
        PauseBtn::BackToMain => {
            ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuCancel));
            if state.page == OblivionPausePage::Load
                && (state.from_main_menu
                    || matches!(*shared_page, nvf_play::pause::Page::Load { .. }))
            {
                *shared_page = nvf_play::pause::Page::Main;
                state.reset();
            } else {
                state.set_page(OblivionPausePage::Main);
            }
        }
        PauseBtn::QuitMainMenu | PauseBtn::ReturnChoice(_) => {
            ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuClick));
            if let Some(request) = state.title_action(*btn, frame.0) {
                to_main.write(request);
            }
        }
        PauseBtn::QuitExit => {
            ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuClick));
            exit.write(AppExit::Success);
        }
    }
}

fn sync_status_text(
    status: Res<PauseStatus>,
    mut texts: Query<&mut SerifLabel, With<PauseStatusText>>,
) {
    if !status.is_changed() {
        return;
    }
    for mut t in &mut texts {
        if t.text != status.line {
            t.text = status.line.clone();
        }
    }
}

fn close_pause(
    mut commands: Commands,
    mut state: ResMut<OblivionPauseState>,
    roots: Query<Entity, With<OblivionPauseRoot>>,
) {
    state.reset();
    for e in &roots {
        commands.entity(e).try_despawn();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_uses_shared_settings() {
        assert!(matches!(settings_page(), nvf_play::pause::Page::Settings { .. }));
    }

    #[test]
    fn difficulty_steps_and_clamps_cleanly() {
        assert_eq!(step_difficulty(50, 5), 55);
        assert_eq!(step_difficulty(50, -5), 45);
        assert_eq!(step_difficulty(98, 5), 100);
        assert_eq!(step_difficulty(2, -5), 0);
        assert_eq!(step_difficulty(200, 0), 100);
        assert_eq!(difficulty_from_fraction(0.0), 0);
        assert_eq!(difficulty_from_fraction(0.5), 50);
        assert_eq!(difficulty_from_fraction(1.0), 100);
        assert_eq!(difficulty_from_fraction(f32::NAN), 50);
        assert_eq!(difficulty_from_fraction(1.4), 100);
    }

    #[test]
    fn selection_wraps_both_ways() {
        assert_eq!(wrap_selection(0, -1, 5), 4);
        assert_eq!(wrap_selection(4, 1, 5), 0);
        assert_eq!(wrap_selection(2, 1, 5), 3);
        assert_eq!(wrap_selection(0, 1, 0), 0);
    }
}

#[cfg(test)]
mod return_tests {
    use super::*;
    use bevy::ecs::system::RunSystemOnce;

    fn quit_menu() -> App {
        let mut app = App::new();
        app.add_plugins(nvf_play::pause::PausePlugin)
            .init_resource::<Assets<Image>>()
            .init_resource::<SaveConfig>()
            .init_resource::<FrameCount>()
            .init_resource::<AccumulatedMouseScroll>()
            .init_resource::<ButtonInput<KeyCode>>()
            .add_message::<nvf_play::save::SaveRequest>()
            .add_message::<LoadRequest>()
            .add_message::<PlayOblivionUiSfx>()
            .add_message::<MainMenuRequest>()
            .insert_resource(Paused(true))
            .init_resource::<OblivionPauseState>();
        app.world_mut().resource_mut::<OblivionPauseState>().set_page(OblivionPausePage::Quit);
        app
    }

    fn press(app: &mut App, key: KeyCode) {
        let world = app.world_mut();
        let mut keys = ButtonInput::default();
        keys.press(key);
        world.insert_resource(keys);
        world.resource_mut::<FrameCount>().0 += 1;
        world.run_system_once(handle_keys).unwrap();
    }

    fn requests(app: &App) -> usize {
        app.world().resource::<Messages<MainMenuRequest>>().len()
    }

    #[test]
    fn return_requires_a_separate_confirmation() {
        let mut app = quit_menu();
        app.world_mut().resource_mut::<OblivionPauseState>().reset();
        press(&mut app, KeyCode::ArrowUp);
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.world().resource::<OblivionPauseState>().page, OblivionPausePage::Quit);
        press(&mut app, KeyCode::Enter);
        assert_eq!(requests(&app), 0);
        assert_eq!(app.world().resource::<OblivionPauseState>().selected, 1);
    }

    #[test]
    fn empty_save_list_preserves_quit_focus() {
        let mut app = quit_menu();
        let mut state = app.world_mut().resource_mut::<OblivionPauseState>();
        state.selected = 1;
        state.clamp_load_scroll();
        assert_eq!(state.selected, 1);
    }

    #[test]
    fn no_and_escape_restore_quit_without_travel() {
        for key in [KeyCode::Enter, KeyCode::Escape] {
            let mut app = quit_menu();
            press(&mut app, KeyCode::Space);
            press(&mut app, key);
            let state = app.world().resource::<OblivionPauseState>();
            assert!(state.title == TitleReturn::Idle);
            assert_eq!((state.page, state.selected), (OblivionPausePage::Quit, 0));
            assert_eq!(requests(&app), 0);
        }
    }

    #[test]
    fn keyboard_yes_is_latched_until_close() {
        let mut app = quit_menu();
        for key in [KeyCode::Enter, KeyCode::ArrowUp, KeyCode::Enter, KeyCode::Enter] {
            press(&mut app, key);
        }
        assert_eq!(requests(&app), 1);
        assert!(app.world().resource::<Messages<AppExit>>().is_empty());
    }

    #[test]
    fn closing_pause_discards_pending_choice() {
        let mut app = quit_menu();
        press(&mut app, KeyCode::Enter);
        app.world_mut().run_system_once(close_pause).unwrap();
        let mut state = app.world_mut().resource_mut::<OblivionPauseState>();
        assert_eq!(state.page, OblivionPausePage::Main);
        assert!(state.title == TitleReturn::Idle);
        state.set_page(OblivionPausePage::Quit);
        press(&mut app, KeyCode::Enter);
        assert_eq!(requests(&app), 0);
    }

    fn click(world: &mut World, entity: Entity) {
        use bevy::camera::NormalizedRenderTarget;
        use bevy::picking::{backend::HitData, events::Pointer, pointer::{Location, PointerId}};
        world.trigger(PointerClick {
            entity,
            pointer: Pointer::new(PointerId::Mouse, Location {
                target: NormalizedRenderTarget::None { width: 800, height: 600 },
                position: Vec2::ZERO,
            }),
            button: PointerButton::Primary,
            hit: HitData::new(entity, 0.0, None, None),
            duration: std::time::Duration::ZERO,
            count: 1,
        });
    }

    #[test]
    fn translated_pointer_actions_ignore_stale_and_same_frame_clicks() {
        let mut app = quit_menu();
        let world = app.world_mut();
        let mut button = |label, action| world.spawn((body_text(label, 14.0, INK_DARK), action))
            .observe(on_pause_btn_click).id();
        let open = button("Menú principal", PauseBtn::QuitMainMenu);
        let exit = button("Quitter", PauseBtn::QuitExit);
        let yes = button("はい", PauseBtn::ReturnChoice(true));
        let no = button("いいえ", PauseBtn::ReturnChoice(false));
        world.flush();
        click(world, open);
        click(world, yes);
        world.resource_mut::<FrameCount>().0 += 1;
        click(world, exit);
        click(world, no);
        assert!(world.resource::<Messages<AppExit>>().is_empty());
        assert!(world.resource::<Messages<MainMenuRequest>>().is_empty());
        assert!(world.resource::<OblivionPauseState>().title == TitleReturn::Idle);
        world.resource_mut::<FrameCount>().0 += 1;
        click(world, open);
        world.resource_mut::<FrameCount>().0 += 1;
        click(world, yes);
        click(world, yes);
        assert_eq!(requests(&app), 1);
    }
}
