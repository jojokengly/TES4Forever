//! Translate pointer input using the actual rendered viewport, including UI scaling.
use super::*;
use bevy::input::mouse::{MouseScrollUnit, MouseWheel};
use bevy::ui::RelativeCursorPosition;

#[derive(Component, Clone, Copy)]
pub(super) struct Rail {
    pub total: usize,
    pub visible: usize,
    pub start: usize,
    pub thumb: f32,
}

/// Keys from the very same filtered rows rendered by the merchant overlay.
#[derive(Component)]
pub(super) struct MerchantRows(pub Vec<barter_model::BarterRowKey>);

#[derive(Default)]
pub(super) struct Pointer {
    fraction: f32,
    grab: Option<f32>,
}

impl Rail {
    fn position(
        self,
        input: &mut Pointer,
        delta: f32,
        press: bool,
        held: bool,
        y: Option<f32>,
    ) -> Option<usize> {
        let max = self.total.saturating_sub(self.visible);
        if max == 0 {
            *input = Pointer::default();
            return None;
        }
        let mut start = self.start.min(max);
        if !held {
            input.grab = None;
        }
        input.fraction += delta;
        let lines = input.fraction.trunc();
        input.fraction -= lines;
        start = start.saturating_add_signed(lines as isize).min(max);
        if let Some(y) = y {
            if press {
                input.grab = None;
                if y < 0. {
                    start = start.saturating_sub(1);
                } else if y > 1. {
                    start = (start + 1).min(max);
                } else {
                    let top = start as f32 / max as f32 * (1. - self.thumb);
                    input.grab = Some(if (top..=top + self.thumb).contains(&y) {
                        y - top
                    } else {
                        self.thumb * 0.5
                    });
                }
            }
            if let Some(grab) = input.grab {
                let t = ((y - grab) / (1. - self.thumb)).clamp(0., 1.);
                start = (t * max as f32).round() as usize;
            }
        }
        (start != self.start).then_some(start)
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn input(
    windows: Query<&Window, With<bevy::window::PrimaryWindow>>,
    mut wheel: MessageReader<MouseWheel>,
    buttons: Res<ButtonInput<MouseButton>>,
    active: Res<ActiveMenu>,
    mut state: ResMut<OblivionMenuState>,
    mut overlay: Option<ResMut<live_submenus::OblivionSubmenuOverlay>>,
    merchant: Query<&MerchantRows>,
    mut views: Query<&mut super::retained::View>,
    mut drawers: Query<(&ComputedNode, &RelativeCursorPosition, &mut ScrollPosition), With<super::retained::Drawer>>,
    popup: Option<Res<nvf_play::pipboy::data::DataState>>,
    hotkeys: Option<Res<HotkeyWheelState>>,
    rails: Query<(&Rail, &RelativeCursorPosition, &ChildOf)>,
    bounds: Query<&RelativeCursorPosition>,
    mut pending: Local<Pointer>,
    mut commands: MessageWriter<MenuInput>,
) {
    let delta: f32 = wheel
        .read()
        .map(|w| match w.unit {
            MouseScrollUnit::Line => -w.y,
            MouseScrollUnit::Pixel => -w.y / 24.,
        })
        .sum();
    let menu = active.0.as_ref().filter(|m| m.quantity.is_none());
    let barter = overlay
        .as_deref()
        .and_then(|o| o.active.as_ref())
        .is_some_and(|a| matches!(a, live_submenus::ActiveOblivionSubmenu::Barter(_)));
    let Ok((rail, track, parent)) = rails.single() else {
        *pending = default();
        return;
    };
    if (!barter && (menu.is_none() || overlay.as_deref().is_some_and(|o| o.active.is_some())))
        || hotkeys.is_some_and(|h| h.open)
        || popup.is_some_and(|p| p.popup.is_some())
    {
        *pending = default();
        return;
    }
    let press = buttons.just_pressed(MouseButton::Left)
        && bounds.get(parent.parent()).is_ok_and(|b| b.cursor_over);
    let y = track.normalized.map(|p| p.y + 0.5);
    // Container and barter already consume wheel events through nvf-play.
    let journal = menu.is_some_and(|m| m.mode == Mode::Inventory);
    if journal && !barter && delta != 0. {
        for (node, cursor, mut scroll) in &mut drawers {
            let limit = (node.content_size().y - node.size().y) * node.inverse_scale_factor();
            if cursor.cursor_over && limit > 0. {
                scroll.y = (scroll.y + delta * 24.).clamp(0., limit);
                *pending = default();
                return;
            }
        }
    }
    if journal && !barter && preview_cursor(&windows, &state).is_some() {
        *pending = default();
        return;
    }
    let Some(start) = rail.position(
        &mut pending,
        if journal || barter { delta } else { 0. },
        press,
        buttons.pressed(MouseButton::Left),
        y,
    ) else {
        return;
    };
    let selected = start + rail.visible - 1;
    if barter {
        let Some(overlay) = overlay.as_deref_mut() else {
            return;
        };
        let Some(live_submenus::ActiveOblivionSubmenu::Barter(b)) = overlay.active.as_mut() else {
            return;
        };
        let Some(key) = merchant.single().ok().and_then(|rows| rows.0.get(selected)) else {
            return;
        };
        b.selected = selected;
        b.selected_key = Some(key.clone());
        return;
    }
    let Some(menu) = menu else { return };
    if !journal {
        if matches!(menu.mode, Mode::Container(_) | Mode::Barter(_)) {
            commands.write(MenuInput(Command::Hover(menu.focus, selected)));
        }
        return;
    }
    match state.tab {
        OblivionTab::Inventory => {
            state.inv_selected = views
                .single_mut()
                .map_or(selected, |mut view| view.scroll(start, rail.visible));
        }
        OblivionTab::Magic => state.magic_selected = selected,
        OblivionTab::Stats => state.stats_skill_scroll = start,
        OblivionTab::JournalMap => state.quest_selected = selected,
    }
}

pub(super) fn key_delta(keys: &ButtonInput<KeyCode>) -> i32 {
    if keys.any_just_pressed([KeyCode::ArrowUp, KeyCode::KeyW]) {
        -1i32
    } else if keys.any_just_pressed([KeyCode::ArrowDown, KeyCode::KeyS]) {
        1i32
    } else {
        0
    }
}

fn preview_region(layout: OblivionUiLayout, size: Vec2, cursor: Vec2) -> bool {
    let edge = match layout {
        OblivionUiLayout::Classic => {
            let book = classic_book_layout(OblivionTab::Inventory, size.x, size.y);
            book.margin_left_px + book.book_width_px
        }
        OblivionUiLayout::Remastered => size.x * 0.52,
    };
    cursor.x > edge && cursor.y > size.y * 0.1 && cursor.y < size.y * 0.9
}

fn preview_cursor(
    windows: &Query<&Window, With<bevy::window::PrimaryWindow>>,
    state: &OblivionMenuState,
) -> Option<Vec2> {
    let window = windows.single().ok()?;
    let pos = window.cursor_position()?;
    (state.tab == OblivionTab::Inventory && preview_region(assets::current_ui_layout(), window.size(), pos))
        .then_some(pos)
}

#[derive(Default)]
pub(super) struct Orbit {
    last: Option<Vec2>,
    yaw: f32,
    drop: f32,
    zoom: f32,
}

impl Orbit {
    fn apply(
        &mut self,
        portrait: &mut nvf_play::control::Portrait,
        cursor: Option<Vec2>,
        pressed: bool,
        held: bool,
        wheel: f32,
    ) {
        if pressed || !held {
            self.last = cursor.filter(|_| pressed);
        }
        if let (Some(old), Some(now)) = (self.last, cursor) {
            let delta = now - old;
            self.yaw = (self.yaw + delta.x * 0.012).rem_euclid(std::f32::consts::TAU);
            self.drop = (self.drop - delta.y * 0.14).clamp(-40., 55.);
            self.last = Some(now);
        }
        if cursor.is_none() {
            self.last = None;
        } else {
            self.zoom = (self.zoom - wheel * 0.12).clamp(-0.85, 0.65);
        }
        portrait.yaw += self.yaw;
        portrait.drop += self.drop;
        portrait.distance *= self.zoom.exp();
        portrait.shift *= self.zoom.exp();
    }
}

/// draw_journal supplies the current layout's base camera every frame.
#[allow(clippy::too_many_arguments)]
pub(super) fn preview(
    windows: Query<&Window, With<bevy::window::PrimaryWindow>>,
    buttons: Res<ButtonInput<MouseButton>>,
    state: Res<OblivionMenuState>,
    mut wheel: MessageReader<MouseWheel>,
    mut control: Option<ResMut<nvf_play::control::PlayerControl>>,
    owner: Res<PortraitOwner>,
    overlay: Option<Res<live_submenus::OblivionSubmenuOverlay>>,
    mut orbit: Local<Orbit>,
) {
    let delta = wheel
        .read()
        .map(|w| match w.unit {
            MouseScrollUnit::Line => w.y,
            MouseScrollUnit::Pixel => w.y / 60.,
        })
        .sum();
    if !owner.0 || state.tab != OblivionTab::Inventory {
        *orbit = default();
        return;
    }
    let cursor = preview_cursor(&windows, &state).filter(|_| overlay.is_none_or(|o| o.active.is_none()));
    if let Some(p) = control.as_deref_mut().and_then(|c| c.portrait.as_mut()) {
        orbit.apply(
            p,
            cursor,
            buttons.just_pressed(MouseButton::Left),
            buttons.pressed(MouseButton::Left),
            delta,
        );
    }
}

#[test]
fn t130_portrait_drag_zoom_and_list_ownership() {
    for layout in [OblivionUiLayout::Classic, OblivionUiLayout::Remastered] {
        let size = Vec2::new(1600., 900.);
        assert!(preview_region(layout, size, Vec2::new(1300., 450.)));
        assert!(!preview_region(layout, size, Vec2::new(200., 450.)));
    }
    let mut orbit = Orbit::default();
    let mut p = assets::PORTRAIT_CLASSIC;
    orbit.apply(&mut p, None, false, false, 1.);
    assert_eq!(p, assets::PORTRAIT_CLASSIC);
    orbit.apply(&mut p, Some(Vec2::ZERO), true, true, 0.);
    orbit.apply(&mut p, Some(Vec2::new(100., 20.)), false, true, 1.);
    assert_ne!(p.yaw, assets::PORTRAIT_CLASSIC.yaw);
    assert!(p.distance < assets::PORTRAIT_CLASSIC.distance);
    assert!(p.drop < assets::PORTRAIT_CLASSIC.drop);
}
