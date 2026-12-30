//! Authentic TES IV: Oblivion Death Menu (never silently auto-loads a save).
//!
//! Strictly gated on [`nvf_assets::data::oblivion_game`]. When the player dies, waits a
//! brief death-camera beat (`OBLIVION_DEATH_DELAY_SECS`), pauses the world, and presents a
//! clean Oblivion parchment prompt offering:
//! - **Load Latest Save** (loads the most recent living Oblivion save via `LoadRequest`)
//! - **Load Save** (opens the Oblivion Pause Load page)
//! - **Main Menu** (`MainMenuRequest`)

use crate::oblivion_menu::assets::{paths, spawn_bsa_button_inner, spawn_bsa_nine_slice, OblivionBsaAssets};
use crate::oblivion_menu::style::body_text;
use crate::oblivion_pause::{OblivionPausePage, OblivionPauseState};
use bevy::image::CompressedImageFormatSupport;
use bevy::prelude::*;
use fnv_sim::FormId;
use nvf_assets::GameData;
use nvf_play::pause::{MainMenuRequest, Page, PageRequest, Paused};
use nvf_play::save::{LoadRequest, SaveConfig};
use nvf_play::script::ScriptState;
use nvf_play::ui_sounds::PlayOblivionUiSfx;
use nvf_play::{PlaySet, PlayState};
use fnv_voice::oblivion_sound_catalog::OblivionUiSfx;
use std::path::PathBuf;

/// Brief unpaused real-time beat before showing the death choice menu so the
/// player sees the death ragdoll/fade before the prompt appears.
pub const OBLIVION_DEATH_DELAY_SECS: f64 = 2.5;

const INK_DARK: Color = Color::srgba(0.16, 0.11, 0.06, 0.98);
const INK_MUTED: Color = Color::srgba(0.32, 0.24, 0.14, 0.92);
const INK_ACTIVE: Color = Color::srgb(0.42, 0.10, 0.06);
const BACKDROP_SCRIM: Color = Color::srgba(0.02, 0.01, 0.01, 0.68);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeathChoice {
    LoadLatest,
    LoadSave,
    MainMenu,
}

impl DeathChoice {
    pub const ALL: [Self; 3] = [Self::LoadLatest, Self::LoadSave, Self::MainMenu];

    pub const fn label(self) -> &'static str {
        match self {
            Self::LoadLatest => "Load Latest Save",
            Self::LoadSave => "Load Save",
            Self::MainMenu => "Main Menu",
        }
    }
}

#[derive(Resource, Default, Debug)]
pub struct OblivionDeathMenuState {
    pub dead: bool,
    pub elapsed: f64,
    pub open: bool,
    pub selected: usize,
    pub latest_save: Option<PathBuf>,
    pub status: Option<String>,
    pub revision: u64,
    pub drawn_revision: Option<u64>,
}

impl OblivionDeathMenuState {
    fn bump(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }

    pub fn reset(&mut self) {
        self.dead = false;
        self.elapsed = 0.0;
        self.open = false;
        self.selected = 0;
        self.latest_save = None;
        self.status = None;
        self.drawn_revision = None;
        self.bump();
    }

    /// Pure timer step: advances elapsed seconds while playing and opens once delay elapses.
    pub fn step_timer(&mut self, is_dead: bool, running: bool, dt: f64, delay: f64) -> bool {
        if !is_dead {
            if self.dead || self.open {
                self.reset();
            }
            return false;
        }
        if !self.dead {
            self.dead = true;
            self.elapsed = 0.0;
            return false;
        }
        if self.open {
            return false;
        }
        if running && dt.is_finite() && dt > 0.0 {
            self.elapsed += dt;
        }
        if running && self.elapsed >= delay {
            self.open = true;
            self.selected = 0;
            self.status = None;
            self.bump();
            return true;
        }
        false
    }
}

#[derive(Component)]
pub struct OblivionDeathRoot;

#[derive(Component, Clone, Copy, Debug)]
struct DeathBtn(DeathChoice);

pub(crate) fn install(app: &mut App) {
    app.init_resource::<OblivionDeathMenuState>()
        .add_systems(
            Update,
            (tick_death_trigger, handle_death_keys, draw_death_menu)
                .chain()
                .in_set(PlaySet::Ui)
                .run_if(nvf_assets::data::oblivion_game),
        );
}

#[allow(clippy::too_many_arguments)]
fn tick_death_trigger(
    real: Res<Time<Real>>,
    virt: Res<Time<Virtual>>,
    play_state: Res<State<PlayState>>,
    mut paused: ResMut<Paused>,
    mut next_state: ResMut<NextState<PlayState>>,
    script: Option<Res<ScriptState>>,
    save_cfg: Option<Res<SaveConfig>>,
    play: Option<Res<nvf_play::PlayWorld>>,
    mut death: ResMut<OblivionDeathMenuState>,
    mut ui_sfx: MessageWriter<PlayOblivionUiSfx>,
    mut cursors: Query<&mut bevy::window::CursorOptions, With<bevy::window::PrimaryWindow>>,
) {
    if death.open {
        if let Ok(mut cursor) = cursors.single_mut() {
            if !cursor.visible || cursor.grab_mode != bevy::window::CursorGrabMode::None {
                cursor.visible = true;
                cursor.grab_mode = bevy::window::CursorGrabMode::None;
            }
        }
    }
    let Some(rt) = script.as_deref().and_then(|s| s.rt.as_ref()) else {
        return;
    };
    let is_dead = rt.game.is_dead(FormId::PLAYER_REF);
    let running = *play_state.get() == PlayState::Playing && !paused.0 && !virt.is_paused();
    let delay = rt
        .game
        .world
        .setting_f32("fPlayerDeathReloadTime")
        .filter(|v| v.is_finite() && *v > 0.0)
        .map(|v| f64::from(v.min(3.0)))
        .unwrap_or(OBLIVION_DEATH_DELAY_SECS);
    if death.step_timer(is_dead, running, real.delta_secs_f64(), delay) {
        let dir = save_cfg.as_deref().and_then(|c| c.dir.as_deref());
        death.latest_save = play.as_deref().and_then(|pw| {
            nvf_play::save::death_recovery::latest_living_for_play(
                dir,
                pw,
                fnv_save::SaveGameKind::Oblivion,
            )
        });
        paused.0 = true;
        next_state.set(PlayState::Menu);
        if let Ok(mut cursor) = cursors.single_mut() {
            cursor.visible = true;
            cursor.grab_mode = bevy::window::CursorGrabMode::None;
        }
        ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuClick));
        info!(
            "oblivion death menu: opened after {:.1}s (latest_save={})",
            death.elapsed,
            death.latest_save.is_some()
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn execute_death_choice(
    choice: DeathChoice,
    death: &mut OblivionDeathMenuState,
    pause_state: &mut OblivionPauseState,
    save_cfg: Option<&SaveConfig>,
    commands: &mut Commands,
    loads: &mut MessageWriter<LoadRequest>,
    to_main: &mut MessageWriter<MainMenuRequest>,
    ui_sfx: &mut MessageWriter<PlayOblivionUiSfx>,
) {
    match choice {
        DeathChoice::LoadLatest => {
            if let Some(path) = death.latest_save.clone() {
                ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuClick));
                loads.write(LoadRequest { path });
                death.reset();
            } else {
                ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuCancel));
                death.status = Some("No living Oblivion save file found.".to_string());
                death.bump();
            }
        }
        DeathChoice::LoadSave => {
            ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuClick));
            if let Some(cfg) = save_cfg {
                pause_state.saves = cfg
                    .dir
                    .as_deref()
                    .map(|d| fnv_save::list_for_game(d, fnv_save::SaveGameKind::Oblivion))
                    .unwrap_or_default();
            }
            pause_state.page = OblivionPausePage::Load;
            pause_state.selected = 0;
            pause_state.load_scroll = 0;
            pause_state.revision = pause_state.revision.wrapping_add(1);
            commands.insert_resource(PageRequest(Some(Page::Main)));
            death.open = false;
            death.bump();
        }
        DeathChoice::MainMenu => {
            ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuClick));
            to_main.write(MainMenuRequest);
            death.reset();
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn handle_death_keys(
    keys: Res<ButtonInput<KeyCode>>,
    mut death: ResMut<OblivionDeathMenuState>,
    mut pause_state: ResMut<OblivionPauseState>,
    save_cfg: Option<Res<SaveConfig>>,
    mut commands: Commands,
    mut loads: MessageWriter<LoadRequest>,
    mut to_main: MessageWriter<MainMenuRequest>,
    mut ui_sfx: MessageWriter<PlayOblivionUiSfx>,
) {
    if !death.open {
        return;
    }
    let up = keys.just_pressed(KeyCode::ArrowUp) || keys.just_pressed(KeyCode::KeyW);
    let down = keys.just_pressed(KeyCode::ArrowDown) || keys.just_pressed(KeyCode::KeyS);
    let pick = keys.just_pressed(KeyCode::Enter)
        || keys.just_pressed(KeyCode::NumpadEnter)
        || keys.just_pressed(KeyCode::Space);
    if up {
        death.selected = (death.selected + DeathChoice::ALL.len() - 1) % DeathChoice::ALL.len();
        death.bump();
        ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuFocus));
    } else if down {
        death.selected = (death.selected + 1) % DeathChoice::ALL.len();
        death.bump();
        ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuFocus));
    } else if pick {
        if let Some(&choice) = DeathChoice::ALL.get(death.selected) {
            execute_death_choice(
                choice,
                &mut death,
                &mut pause_state,
                save_cfg.as_deref(),
                &mut commands,
                &mut loads,
                &mut to_main,
                &mut ui_sfx,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn on_death_btn_click(
    click: On<PointerClick>,
    btns: Query<&DeathBtn>,
    mut death: ResMut<OblivionDeathMenuState>,
    mut pause_state: ResMut<OblivionPauseState>,
    save_cfg: Option<Res<SaveConfig>>,
    mut commands: Commands,
    mut loads: MessageWriter<LoadRequest>,
    mut to_main: MessageWriter<MainMenuRequest>,
    mut ui_sfx: MessageWriter<PlayOblivionUiSfx>,
) {
    if let Ok(btn) = btns.get(click.entity) {
        execute_death_choice(
            btn.0,
            &mut death,
            &mut pause_state,
            save_cfg.as_deref(),
            &mut commands,
            &mut loads,
            &mut to_main,
            &mut ui_sfx,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_death_menu(
    mut commands: Commands,
    mut death: ResMut<OblivionDeathMenuState>,
    data: Option<Res<GameData>>,
    mut images: ResMut<Assets<Image>>,
    formats: Option<Res<CompressedImageFormatSupport>>,
    mut bsa: ResMut<OblivionBsaAssets>,
    roots: Query<Entity, With<OblivionDeathRoot>>,
) {
    if !death.open {
        for e in &roots {
            commands.entity(e).try_despawn();
        }
        death.drawn_revision = None;
        return;
    }
    if !roots.is_empty() && death.drawn_revision == Some(death.revision) {
        return;
    }
    for e in &roots {
        commands.entity(e).try_despawn();
    }
    bsa.preload_core(data.as_deref(), &mut images, formats.as_deref());
    for p in [
        paths::MSG_FRAME_TOP,
        paths::MSG_FRAME_BOTTOM,
        paths::BUTTON_LONG_OFF,
        paths::BUTTON_LONG_ON,
    ] {
        let _ = bsa.get(p, data.as_deref(), &mut images, formats.as_deref());
    }
    let selected = death.selected;
    let status = death.status.clone();
    let has_save = death.latest_save.is_some();
    death.drawn_revision = Some(death.revision);

    commands
        .spawn((
            OblivionDeathRoot,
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
            Name::new("Oblivion Death Menu"),
        ))
        .with_children(|root| {
            spawn_bsa_nine_slice(
                root,
                &bsa,
                Val::Px(460.0),
                Val::Px(370.0),
                24.0,
                Color::WHITE,
                |panel| {
                    panel
                        .spawn(Node {
                            width: Val::Percent(100.0),
                            height: Val::Percent(100.0),
                            flex_direction: FlexDirection::Column,
                            align_items: AlignItems::Center,
                            justify_content: JustifyContent::SpaceBetween,
                            padding: UiRect::axes(Val::Px(26.0), Val::Px(24.0)),
                            row_gap: Val::Px(12.0),
                            ..default()
                        })
                        .with_children(|body| {
                            body.spawn(body_text("You Have Died", 25.0, INK_DARK));
                            body.spawn(body_text(
                                if has_save {
                                    "Your journey has come to an end. Choose how to continue:"
                                } else {
                                    "Your journey has come to an end."
                                },
                                14.0,
                                INK_MUTED,
                            ));
                            body.spawn(Node {
                                width: Val::Percent(100.0),
                                flex_direction: FlexDirection::Column,
                                align_items: AlignItems::Center,
                                row_gap: Val::Px(10.0),
                                ..default()
                            })
                            .with_children(|btns| {
                                for (idx, choice) in DeathChoice::ALL.iter().copied().enumerate() {
                                    let active = idx == selected;
                                    btns.spawn((
                                        Node {
                                            position_type: PositionType::Relative,
                                            width: Val::Px(310.0),
                                            height: Val::Px(44.0),
                                            align_items: AlignItems::Center,
                                            justify_content: JustifyContent::Center,
                                            ..default()
                                        },
                                        DeathBtn(choice),
                                        Pickable::default(),
                                    ))
                                    .with_children(|btn| {
                                        spawn_bsa_button_inner(
                                            btn,
                                            &bsa,
                                            choice.label(),
                                            active,
                                            true,
                                            if active { INK_ACTIVE } else { INK_DARK },
                                        );
                                    })
                                    .observe(on_death_btn_click);
                                }
                            });
                            if let Some(msg) = status {
                                body.spawn(body_text(msg, 13.0, INK_ACTIVE));
                            }
                        });
                },
            );
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn death_menu_waits_delay_and_cancels_on_resurrection() {
        let mut st = OblivionDeathMenuState::default();
        assert!(!st.step_timer(false, true, 1.0, 2.5));
        assert!(!st.step_timer(true, true, 0.5, 2.5)); // latches dead
        assert!(!st.step_timer(true, false, 5.0, 2.5)); // paused does not advance
        assert!(!st.step_timer(true, true, 1.5, 2.5));
        assert!(!st.open);
        assert!(st.step_timer(true, true, 1.1, 2.5)); // crosses 2.5s
        assert!(st.open);
        assert!(!st.step_timer(true, true, 1.0, 2.5)); // fires once
        // Resurrection resets cleanly
        assert!(!st.step_timer(false, true, 0.1, 2.5));
        assert!(!st.open);
        assert!(!st.dead);
    }
}
