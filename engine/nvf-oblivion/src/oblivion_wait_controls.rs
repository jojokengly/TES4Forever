//! Oblivion (TES4) Sleep / Wait interactive pointer controls (`T141` / `P1-B3`).
//!
//! Included as a private submodule of `nvf_play::wait` so it can attach the existing
//! `SliderTrack`, `WaitButton(Command::Accept / Cancel)`, `ui_pointer::Button`, and
//! `RelativeCursorPosition` components onto the BSA parchment Wait/Sleep panel
//! without duplicating input logic or risking double hour advances.

use nvf_play::wait::model::{Command, MAX_HOURS};
use nvf_play::wait::{SliderTrack, WaitButton, WaitMenu, WaitRoot};
use crate::oblivion_menu::assets::OblivionBsaAssets;
use crate::oblivion_menu::style::{OblivionUiKit, SerifLabel, BACKDROP_SCRIM};
use crate::oblivion_menu::submenus::{
    spawn_sleep_wait_panel_with_hooks_bsa, SleepWaitControlHooks, SleepWaitView,
};
use nvf_play::sim::SimState;
use nvf_play::ui_pointer;
use bevy::prelude::*;
use bevy::ui::RelativeCursorPosition;

/// Marker for the live Oblivion hours readout label so slider drags update in-place
/// without despawning `SliderTrack` mid-drag.
#[derive(Component)]
pub(crate) struct OblivionWaitHoursLabel;

/// Marker for the live Oblivion date readout label.
#[derive(Component)]
pub(crate) struct OblivionWaitDateLabel;

/// Marker for the left flex spacer of the Oblivion Wait/Sleep slider marker.
#[derive(Component)]
pub(crate) struct OblivionWaitSliderLeft;

/// Marker for the right flex spacer of the Oblivion Wait/Sleep slider marker.
#[derive(Component)]
pub(crate) struct OblivionWaitSliderRight;

/// Computes clamped Oblivion hours (`1..=24`) from a normalized horizontal position
/// along the rendered slider track (`0.0` = 1h, `1.0` = 24h).
#[cfg(test)]
pub(crate) fn hours_from_normalized_track(norm_x: f32) -> u32 {
    nvf_play::wait::model::hours_at(norm_x + 0.5).clamp(1, MAX_HOURS)
}

/// Converts clamped hours (`1..=24`) into the slider marker fraction (`0.0..=1.0`).
pub(crate) fn slider_fraction(hours: u32) -> f32 {
    let clamped = hours.clamp(1, MAX_HOURS);
    ((clamped.saturating_sub(1)) as f32 / (MAX_HOURS.saturating_sub(1)) as f32).clamp(0.0, 1.0)
}

/// Oblivion-mode BSA Sleep / Wait parchment drawer with live mouse slider & button controls.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub(crate) fn draw_oblivion(
    mut commands: Commands,
    menu: Res<WaitMenu>,
    sim: Res<SimState>,
    roots: Query<Entity, With<WaitRoot>>,
    mut labels: ParamSet<(
        Query<&mut SerifLabel, With<OblivionWaitHoursLabel>>,
        Query<&mut SerifLabel, With<OblivionWaitDateLabel>>,
    )>,
    mut spacers: ParamSet<(
        Query<&mut Node, With<OblivionWaitSliderLeft>>,
        Query<&mut Node, With<OblivionWaitSliderRight>>,
    )>,
    data: Option<Res<nvf_assets::GameData>>,
    mut images: ResMut<Assets<Image>>,
    formats: Option<Res<bevy::image::CompressedImageFormatSupport>>,
    mut kit: Local<OblivionUiKit>,
    mut bsa: Local<OblivionBsaAssets>,
    mut last_mode: Local<Option<(bool, bool)>>,
    mut last_display: Local<Option<(u32, String)>>,
) {
    // [documented: UESP CS GetDayOfWeek] names in script order.
    const DAYS: [&str; 7] = [
        "Sundas", "Morndas", "Tirdas", "Middas", "Turdas", "Fredas", "Loredas",
    ];
    let Some(m) = menu.0.as_ref() else {
        if last_mode.is_some() || !roots.is_empty() {
            *last_mode = None;
            *last_display = None;
            for e in &roots {
                commands.entity(e).despawn();
            }
        }
        return;
    };

    let date = sim
        .world
        .calendar()
        .ok()
        .map(|c| {
            let weekday = DAYS[c.days_passed.floor().rem_euclid(7.0) as usize];
            let formatted = crate::oblivion_menu::assets::format_tamrielic_date(
                c.year as i32,
                (c.month as u32).min(11) + 1,
                c.day as u32,
                c.hour,
            );
            format!("{weekday}, {formatted}")
        })
        .unwrap_or_default();

    let mode_key = Some((m.sleep, m.passing.is_some()));
    let hrs = m.hours.clamp(1, MAX_HOURS);
    let display_key = Some((hrs, date.clone()));

    // Fast path: if the panel shell is already spawned in the same mode (sleep/wait & passing),
    // update the slider marker spacers and labels IN PLACE so dragging `SliderTrack` never
    // gets interrupted by a despawn/respawn!
    if mode_key == *last_mode && !roots.is_empty() {
        if display_key != *last_display {
            *last_display = display_key;
            let frac = slider_fraction(hrs);
            for mut node in &mut spacers.p0() {
                node.flex_grow = frac.max(0.001);
            }
            for mut node in &mut spacers.p1() {
                node.flex_grow = (1.0 - frac).max(0.001);
            }
            for mut lbl in &mut labels.p0() {
                lbl.text = format!("{hrs} hour{}", if hrs == 1 { "" } else { "s" });
            }
            for mut lbl in &mut labels.p1() {
                lbl.text = date.clone();
            }
        }
        return;
    }

    *last_mode = mode_key;
    *last_display = display_key;
    for e in &roots {
        commands.entity(e).despawn();
    }

    kit.ensure_loaded(data.as_deref(), &mut images, formats.as_deref());
    bsa.preload_core(data.as_deref(), &mut images, formats.as_deref());
    let view = SleepWaitView {
        is_sleep: m.sleep,
        hours: hrs as u8,
    };
    let kit_ref = &*kit;
    let bsa_ref = &*bsa;

    commands
        .spawn((
            WaitRoot,
            Node {
                position_type: PositionType::Absolute,
                width: Val::Percent(100.0),
                height: Val::Percent(100.0),
                align_items: AlignItems::Center,
                justify_content: JustifyContent::Center,
                flex_direction: FlexDirection::Column,
                row_gap: Val::Px(8.0),
                ..default()
            },
            BackgroundColor(BACKDROP_SCRIM),
            GlobalZIndex(102),
            Name::new("Oblivion real-BSA sleep/wait"),
        ))
        .with_children(|root| {
            let mut on_track = |ec: &mut EntityCommands| {
                ec.insert((
                    SliderTrack,
                    ui_pointer::Button,
                    RelativeCursorPosition::default(),
                    Pickable::default(),
                ));
            };
            let mut on_left_spacer = |ec: &mut EntityCommands| {
                ec.insert(OblivionWaitSliderLeft);
            };
            let mut on_right_spacer = |ec: &mut EntityCommands| {
                ec.insert(OblivionWaitSliderRight);
            };
            let mut on_hours_label = |ec: &mut EntityCommands| {
                ec.insert(OblivionWaitHoursLabel);
            };
            let mut on_date_label = |ec: &mut EntityCommands| {
                ec.insert(OblivionWaitDateLabel);
            };
            let mut on_accept = |ec: &mut EntityCommands| {
                ec.insert((
                    ui_pointer::Button,
                    WaitButton(Command::Accept),
                    Pickable::default(),
                ));
            };
            let mut on_cancel = |ec: &mut EntityCommands| {
                ec.insert((
                    ui_pointer::Button,
                    WaitButton(Command::Cancel),
                    Pickable::default(),
                ));
            };
            let mut hooks = SleepWaitControlHooks {
                on_track: Some(&mut on_track),
                on_left_spacer: Some(&mut on_left_spacer),
                on_right_spacer: Some(&mut on_right_spacer),
                on_hours_label: Some(&mut on_hours_label),
                on_date_label: Some(&mut on_date_label),
                on_accept: Some(&mut on_accept),
                on_cancel: Some(&mut on_cancel),
            };
            spawn_sleep_wait_panel_with_hooks_bsa(
                root,
                kit_ref,
                bsa_ref,
                &view,
                Some(date.as_str()),
                &mut hooks,
            );
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvf_play::ui_pointer::PointerState;
    use nvf_play::wait::{apply, mouse, RestEnded, WaitInput};
    use nvf_play::PlayState;

    #[test]
    fn slider_endpoints_clamp_between_1_and_24() {
        assert_eq!(hours_from_normalized_track(-0.5), 1);
        assert_eq!(hours_from_normalized_track(-2.0), 1);
        assert_eq!(hours_from_normalized_track(0.5), 24);
        assert_eq!(hours_from_normalized_track(2.0), 24);
        let mid = hours_from_normalized_track(0.0);
        assert!((12..=13).contains(&mid), "midpoint should be ~12-13h, got {mid}");
        assert!((slider_fraction(1) - 0.0).abs() < 1e-6);
        assert!((slider_fraction(24) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn pointer_drag_accept_and_cancel_drive_wait_input_once() {
        let mut app = App::new();
        app.add_plugins(bevy::state::app::StatesPlugin);
        app.insert_state(PlayState::Menu);
        app.insert_resource(WaitMenu(Some(nvf_play::wait::model::Model::open(false))));
        app.add_message::<WaitInput>();
        app.add_message::<RestEnded>();
        app.add_message::<bevy::input::mouse::MouseWheel>();
        app.add_systems(Update, (mouse, apply).chain());

        // Spawn SliderTrack + Accept + Cancel with the exact hooks attached by draw_oblivion.
        let track = app
            .world_mut()
            .spawn((
                SliderTrack,
                ui_pointer::Button,
                PointerState::Pressed,
                RelativeCursorPosition {
                    cursor_over: true,
                    normalized: Some(Vec2::new(0.5, 0.0)),
                },
            ))
            .id();
        let accept = app
            .world_mut()
            .spawn((ui_pointer::Button, WaitButton(Command::Accept), PointerState::None))
            .id();
        let cancel = app
            .world_mut()
            .spawn((ui_pointer::Button, WaitButton(Command::Cancel), PointerState::None))
            .id();

        // 1. Drag to right endpoint -> sets hours to 24 without starting pass yet.
        app.update();
        let m = app.world().resource::<WaitMenu>().0.as_ref().unwrap();
        assert_eq!(m.hours, 24);
        assert!(m.passing.is_none());

        // 2. Release track and click Cancel -> closes menu without advancing hours.
        *app.world_mut().get_mut::<PointerState>(track).unwrap() = PointerState::None;
        *app.world_mut().get_mut::<PointerState>(cancel).unwrap() = PointerState::Pressed;
        app.update();
        app.update();
        assert_eq!(*app.world().resource::<State<PlayState>>().get(), PlayState::Playing);
        assert!(app.world().resource::<WaitMenu>().0.as_ref().unwrap().passing.is_none());

        // 3. Reopen as bed sleep, click Accept once -> starts passing without double-advance.
        app.world_mut()
            .resource_mut::<NextState<PlayState>>()
            .set(PlayState::Menu);
        app.update();
        let mut sleep_model = nvf_play::wait::model::Model::open(true);
        sleep_model.hours = 4;
        app.world_mut().resource_mut::<WaitMenu>().0 = Some(sleep_model);
        *app.world_mut().get_mut::<PointerState>(cancel).unwrap() = PointerState::None;
        *app.world_mut().get_mut::<PointerState>(accept).unwrap() = PointerState::Pressed;
        app.update();
        let m = app.world().resource::<WaitMenu>().0.as_ref().unwrap();
        assert!(m.sleep);
        assert_eq!(m.hours, 4);
        assert!(m.passing.is_some(), "Accept must start passing once");
    }
}
