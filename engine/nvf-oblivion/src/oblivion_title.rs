use crate::oblivion_menu::{assets::paths, style::{body_text, SerifLabel}};
use bevy::image::CompressedImageFormatSupport;
use bevy::prelude::*;
use bevy::ui::FocusPolicy;
#[inline]
fn percent(v: f32) -> Val {
    Val::Percent(v)
}
use bevy::window::{CursorGrabMode, CursorOptions, PrimaryWindow};
use nvf_assets::GameData;
use nvf_play::loading::OblivionLoadingHint;
use nvf_play::main_menu::{Entry, EntryNode, Logo, MainMenu, MenuRoot, OBLIVION_LOGO, OBLIVION_LOGO_SE};
use nvf_play::pause::Page;
use nvf_play::ui_pointer::{Button, PointerState};

const INK: Color = Color::srgb(0.24, 0.12, 0.05);
const INK_SELECTED: Color = Color::srgb(0.56, 0.12, 0.04);
const INK_DISABLED: Color = Color::srgb(0.48, 0.39, 0.28);
const LEATHER_TINT: Color = Color::srgb(0.68, 0.56, 0.44);

/// Cyrodiil world map crop centered on Imperial City & Lake Rumare (`2048x2048` DDS).
const MAP_CROP_RECT: Rect = Rect {
    min: Vec2::new(560.0, 680.0),
    max: Vec2::new(1480.0, 1180.0),
};

/// Usable parchment bounds of `menus/map/world/cyrodiil_full.dds` (`2048x1675`,
/// excluding the bottom dark padding strip).
const MAP_VALID_WIDTH: f32 = 2048.0;
const MAP_VALID_HEIGHT: f32 = 1675.0;

/// Authentic 2006 Oblivion looping parchment-map video path (present in original 2006 Data,
/// absent in Remastered `ObvData`, in which case [`animate_title_backdrop`] smoothly pans
/// and zooms across [`paths::MAP_CYRODIIL`]).
const MAP_LOOP_BIK: &str = "video\\map loop.bik";

/// Computes a smoothly drifting, gently breathing parchment-map crop rectangle for the
/// animated Oblivion Main Menu background at `elapsed` seconds.
pub(crate) fn title_map_drift_rect(elapsed: f32) -> Rect {
    let t = if elapsed.is_finite() { elapsed.max(0.0) } else { 0.0 };
    // Smooth Ken Burns Lissajous tour across Cyrodiil (~28s horizontal, ~39s vertical)
    // with a gentle ~7% breathing zoom, always staying strictly inside valid parchment bounds.
    let zoom = 1.0 + 0.07 * (t * 0.18).sin();
    let base_w = MAP_CROP_RECT.width();
    let base_h = MAP_CROP_RECT.height();
    let half_w = (base_w * 0.5 / zoom).clamp(320.0, MAP_VALID_WIDTH * 0.45);
    let half_h = (base_h * 0.5 / zoom).clamp(180.0, MAP_VALID_HEIGHT * 0.45);

    let cx = 1020.0 + 280.0 * (t * 0.22).sin();
    let cy = 885.0 + 185.0 * (t * 0.16 + 0.45).cos();

    let cx = cx.clamp(half_w + 16.0, MAP_VALID_WIDTH - half_w - 16.0);
    let cy = cy.clamp(half_h + 16.0, MAP_VALID_HEIGHT - half_h - 16.0);
    Rect {
        min: Vec2::new(cx - half_w, cy - half_h),
        max: Vec2::new(cx + half_w, cy + half_h),
    }
}

/// Marker on the full-bleed Cyrodiil parchment map backdrop behind the Oblivion Main Menu.
#[derive(Component)]
struct TitleMapBackdrop;

/// Animation clock for the gently panning Oblivion Main Menu parchment backdrop.
#[derive(Resource, Default)]
struct TitleMapDrift {
    elapsed: f32,
}

/// Tracks keyboard/pointer focus on the Oblivion-only `Credits` title button (positioned
/// between `Options` and `Exit` on the authentic 2006 horizontal bottom bar).
#[derive(Resource, Default)]
pub(crate) struct CreditsFocus(bool);

/// Interior leather slice of `main_background.dds` (`1024x1024`), excluding corner stamps.
const LEATHER_STRIP_RECT: Rect = Rect {
    min: Vec2::new(140.0, 140.0),
    // Stops short of the texture's own darker right-hand panel edge (column ~728 of 1024, seen as
    // a vertical seam at ~79 % of a 16:9 band once stretched across the window).
    max: Vec2::new(720.0, 320.0),
};

#[derive(Component)]
pub(crate) struct Label(usize);

#[derive(Component)]
pub(crate) struct EntryLabelText(usize);

#[derive(Component)]
pub(crate) struct CreditsBtn;

#[derive(Component)]
pub(crate) struct CreditsLabelText;

#[derive(Component)]
struct CreditsModal;

/// Authentic 2006 Oblivion title label for each `MainMenu` entry.
pub(crate) fn title_entry_label(e: Entry) -> &'static str {
    match e {
        Entry::Continue => "Continue",
        Entry::New => "New",
        Entry::Load => "Load",
        Entry::Settings => "Options",
        Entry::Quit => "Exit",
        _ => e.label(),
    }
}

pub(crate) fn install(app: &mut App) {
    app.init_resource::<TitleMapDrift>()
        .init_resource::<CreditsFocus>()
        .add_observer(on_credits_click)
        .add_observer(on_credits_close_click)
        .add_systems(
            Update,
            (
                sync_title,
                animate_title_backdrop,
                credits_and_nav.before(nvf_play::PlaySet::Ui),
                (spawn_loading_hints, update_loading_bar).chain(),
            )
                .run_if(nvf_assets::data::oblivion_game),
        )
        .add_systems(Last, cursor.run_if(nvf_assets::data::oblivion_game));
}

/// Smoothly drifts and subtly zooms the Cyrodiil parchment map behind the Main Menu logo
/// and horizontal bar, matching the gentle motion of Oblivion's `Map loop.bik`.
/// Uses `Time<Real>` because `Time<Virtual>` is paused while `MainMenu` is open.
fn animate_title_backdrop(
    time: Res<Time<Real>>,
    menu: Option<Res<MainMenu>>,
    mut drift: ResMut<TitleMapDrift>,
    mut backdrops: Query<&mut ImageNode, With<TitleMapBackdrop>>,
) {
    if !menu.as_deref().is_some_and(|m| m.open) {
        return;
    }
    let dt = time.delta_secs();
    if dt.is_finite() && dt > 0.0 {
        drift.elapsed += dt.min(0.1);
    }
    let rect = title_map_drift_rect(drift.elapsed);
    for mut img in &mut backdrops {
        img.rect = Some(rect);
    }
}

#[allow(clippy::too_many_arguments)]
fn sync_title(
    mut commands: Commands,
    menu: Option<Res<MainMenu>>,
    roots: Query<Entity, With<MenuRoot>>,
    credits: Query<Entity, With<CreditsModal>>,
    mut credits_focus: ResMut<CreditsFocus>,
    data: Option<Res<GameData>>,
    mut images: ResMut<Assets<Image>>,
    formats: Option<Res<CompressedImageFormatSupport>>,
) {
    let Some(menu) = menu.as_deref() else { return };
    if !menu.open {
        credits_focus.0 = false;
        for e in &credits {
            commands.entity(e).try_despawn();
        }
        return;
    }
    if !roots.is_empty() {
        return;
    }
    let bc = nvf_play::interface::bc_supported(formats.as_deref());
    let logo = data.as_deref().and_then(|d| {
        nvf_play::interface::texture(OBLIVION_LOGO, d, &mut images, bc)
            .or_else(|| nvf_play::interface::texture(OBLIVION_LOGO_SE, d, &mut images, bc))
    });
    spawn(&mut commands, logo, menu, data.as_deref(), &mut images, bc);
}

fn spawn_credits_modal(commands: &mut Commands) {
    commands
        .spawn((
            CreditsModal,
            GlobalZIndex(125),
            Button,
            Pickable::default(),
            FocusPolicy::Block,
            BackgroundColor(Color::srgba(0.06, 0.04, 0.02, 0.72)),
            Node {
                position_type: PositionType::Absolute,
                width: percent(100.0),
                height: percent(100.0),
                align_items: AlignItems::Center,
                justify_content: JustifyContent::Center,
                ..default()
            },
        ))
        .with_children(|root| {
            root.spawn((
                BackgroundColor(Color::srgb(0.91, 0.84, 0.70)),
                BorderColor::all(Color::srgb(0.36, 0.24, 0.11)),
                FocusPolicy::Pass,
                Pickable::IGNORE,
                Node {
                    width: Val::Px(520.0),
                    padding: UiRect::axes(Val::Px(30.0), Val::Px(24.0)),
                    border: UiRect::all(Val::Px(3.0)),
                    flex_direction: FlexDirection::Column,
                    align_items: AlignItems::Center,
                    row_gap: Val::Px(12.0),
                    ..default()
                },
            ))
            .with_children(|card| {
                card.spawn((body_text("The Elder Scrolls IV: Oblivion", 24.0, INK), FocusPolicy::Pass, Pickable::IGNORE));
                card.spawn((
                    body_text(
                        "Original Game by Bethesda Game Studios (2006)\nRunning natively on the NVForever Engine",
                        15.5,
                        INK,
                    ),
                    FocusPolicy::Pass,
                    Pickable::IGNORE,
                ));
                card.spawn((
                    body_text("Click anywhere or press Esc to return", 13.5, INK_DISABLED),
                    FocusPolicy::Pass,
                    Pickable::IGNORE,
                ));
            });
        });
}

fn toggle_credits_modal(commands: &mut Commands, existing: &Query<Entity, With<CreditsModal>>) {
    if !existing.is_empty() {
        for e in existing {
            commands.entity(e).try_despawn();
        }
        return;
    }
    spawn_credits_modal(commands);
}

/// Handles `Credits` button pointer clicks (`PointerState`), `CreditsModal` close clicks,
/// and authentic 6-button horizontal/vertical keyboard navigation across
/// `Continue | New | Load | Options | Credits | Exit` before `nvf_play::main_menu` runs.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn credits_and_nav(
    mut commands: Commands,
    mut keys: ResMut<ButtonInput<KeyCode>>,
    mut menu: Option<ResMut<MainMenu>>,
    page: Option<Res<Page>>,
    mut credits_focus: ResMut<CreditsFocus>,
    credits: Query<Entity, With<CreditsModal>>,
    modal_ptr: Query<&PointerState, With<CreditsModal>>,
    credits_btn_ptr: Query<&PointerState, With<CreditsBtn>>,
    entry_ptr: Query<(&PointerState, &EntryNode), Without<CreditsBtn>>,
) {
    let Some(menu) = menu.as_deref_mut() else { return };
    if !menu.open || page.as_deref().is_some_and(|p| *p != Page::Main) {
        return;
    }

    // 1. If the Credits overlay is open, dismiss it on pointer click or Esc/Enter/Space
    //    and clear confirm keys so `main_menu` does not trigger an underlying entry.
    if !credits.is_empty() {
        let clicked = modal_ptr.iter().any(|s| *s == PointerState::Pressed);
        let key_close = keys.any_just_pressed([KeyCode::Escape, KeyCode::Enter, KeyCode::NumpadEnter, KeyCode::Space]);
        if clicked || key_close {
            for e in &credits {
                commands.entity(e).try_despawn();
            }
            keys.clear_just_pressed(KeyCode::Enter);
            keys.clear_just_pressed(KeyCode::NumpadEnter);
            keys.clear_just_pressed(KeyCode::Space);
            keys.clear_just_pressed(KeyCode::Escape);
        }
        return;
    }

    // 2. Pointer hover/click on the Credits button (`UiPointerPlugin` path).
    for state in &credits_btn_ptr {
        match state {
            PointerState::Hovered => credits_focus.0 = true,
            PointerState::Pressed => {
                credits_focus.0 = true;
                spawn_credits_modal(&mut commands);
                crate::oblivion_telemetry::emit_menu_action("credits", true, "title_menu", "credits");
                return;
            }
            PointerState::None => {}
        }
    }
    // Hovering any standard entry transfers highlight back from Credits.
    for (state, e) in &entry_ptr {
        if matches!(state, PointerState::Hovered | PointerState::Pressed)
            && Entry::ALL[e.0].enabled(menu.saves, menu.coop)
        {
            credits_focus.0 = false;
        }
    }

    // 3. Keyboard navigation: Left/Right/Up/Down traverse Continue..Options -> Credits -> Exit.
    let settings_idx = Entry::ALL.iter().position(|e| *e == Entry::Settings).unwrap_or(0);
    let quit_idx = Entry::ALL.iter().position(|e| *e == Entry::Quit).unwrap_or(0);

    let prev = keys.any_just_pressed([KeyCode::ArrowLeft, KeyCode::KeyA, KeyCode::ArrowUp, KeyCode::KeyW]);
    let next = keys.any_just_pressed([KeyCode::ArrowRight, KeyCode::KeyD, KeyCode::ArrowDown, KeyCode::KeyS]);
    let confirm = keys.any_just_pressed([KeyCode::Enter, KeyCode::NumpadEnter, KeyCode::Space]);

    if credits_focus.0 {
        if confirm {
            spawn_credits_modal(&mut commands);
            keys.clear_just_pressed(KeyCode::Enter);
            keys.clear_just_pressed(KeyCode::NumpadEnter);
            keys.clear_just_pressed(KeyCode::Space);
            return;
        }
        if prev {
            credits_focus.0 = false;
            menu.selected = settings_idx;
            keys.clear_just_pressed(KeyCode::ArrowUp);
            keys.clear_just_pressed(KeyCode::KeyW);
            return;
        }
        if next {
            credits_focus.0 = false;
            menu.selected = quit_idx;
            keys.clear_just_pressed(KeyCode::ArrowDown);
            keys.clear_just_pressed(KeyCode::KeyS);
            return;
        }
        return;
    }

    // Transition into Credits when stepping right/down from Options or left/up from Exit.
    if next && menu.selected == settings_idx {
        credits_focus.0 = true;
        keys.clear_just_pressed(KeyCode::ArrowDown);
        keys.clear_just_pressed(KeyCode::KeyS);
        return;
    }
    if prev && menu.selected == quit_idx {
        credits_focus.0 = true;
        keys.clear_just_pressed(KeyCode::ArrowUp);
        keys.clear_just_pressed(KeyCode::KeyW);
        return;
    }

    // Horizontal Left/Right steps between standard entries (Up/Down handled by `main_menu`).
    let horiz = if keys.any_just_pressed([KeyCode::ArrowLeft, KeyCode::KeyA]) {
        -1
    } else if keys.any_just_pressed([KeyCode::ArrowRight, KeyCode::KeyD]) {
        1
    } else {
        0
    };
    if horiz != 0 {
        menu.selected = nvf_play::main_menu::step(menu.selected, horiz, menu.saves, menu.coop);
    }
}

fn on_credits_click(
    click: On<PointerClick>,
    btns: Query<&CreditsBtn>,
    existing: Query<Entity, With<CreditsModal>>,
    mut commands: Commands,
) {
    if btns.get(click.entity).is_err() {
        return;
    }
    toggle_credits_modal(&mut commands, &existing);
}

fn on_credits_close_click(
    click: On<PointerClick>,
    modals: Query<Entity, With<CreditsModal>>,
    mut commands: Commands,
) {
    if modals.get(click.entity).is_ok() {
        for e in &modals {
            commands.entity(e).try_despawn();
        }
    }
}

fn spawn_loading_hints(
    mut commands: Commands,
    added: Query<(Entity, &OblivionLoadingHint), Added<OblivionLoadingHint>>,
    data: Option<Res<GameData>>,
    mut images: Option<ResMut<Assets<Image>>>,
    formats: Option<Res<CompressedImageFormatSupport>>,
) {
    for (root, h) in &added {
        let art = data
            .as_deref()
            .zip(images.as_deref_mut())
            .and_then(|(data, images)| {
                loading_art(
                    data,
                    images,
                    nvf_play::interface::bc_supported(formats.as_deref()),
                )
            });
        hint(&mut commands, root, &h.0, art);
    }
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub(crate) fn cursor(
    menu: Res<MainMenu>,
    credits_focus: Res<CreditsFocus>,
    mut windows: Query<&mut CursorOptions, With<PrimaryWindow>>,
    page: Res<Page>,
    mut labels: Query<(&Label, &mut Visibility, &mut Node)>,
    mut rows: Query<(&EntryNode, &mut BackgroundColor), Without<CreditsBtn>>,
    mut texts: Query<(&EntryLabelText, &mut SerifLabel), Without<CreditsLabelText>>,
    mut credits_btn: Query<(&mut BackgroundColor, &mut Visibility), (With<CreditsBtn>, Without<Label>, Without<EntryNode>)>,
    mut credits_text: Query<&mut SerifLabel, (With<CreditsLabelText>, Without<EntryLabelText>)>,
) {
    if !menu.open {
        return;
    }
    for mut cursor in &mut windows {
        if !cursor.visible || cursor.grab_mode != CursorGrabMode::None {
            cursor.visible = true;
            cursor.grab_mode = CursorGrabMode::None;
        }
    }
    let show_bar = *page == Page::Main;
    for (id, mut vis, mut node) in &mut labels {
        let shown = Entry::ALL[id.0].shown(menu.coop);
        let display = if shown { Display::Flex } else { Display::None };
        if node.display != display {
            node.display = display;
        }
        vis.set_if_neq(if show_bar && shown {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        });
    }
    for (entry, mut bg) in &mut rows {
        let selected = !credits_focus.0
            && entry.0 == menu.selected
            && Entry::ALL[entry.0].enabled(menu.saves, menu.coop);
        bg.set_if_neq(BackgroundColor(if selected {
            Color::srgba(0.66, 0.36, 0.10, 0.24)
        } else {
            Color::NONE
        }));
    }
    for (label_id, mut serif) in &mut texts {
        let e = Entry::ALL[label_id.0];
        let want = if !e.enabled(menu.saves, menu.coop) {
            INK_DISABLED
        } else if !credits_focus.0 && label_id.0 == menu.selected {
            INK_SELECTED
        } else {
            INK
        };
        if serif.color != want {
            serif.color = want;
        }
    }
    for (mut bg, mut vis) in &mut credits_btn {
        vis.set_if_neq(if show_bar {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        });
        bg.set_if_neq(BackgroundColor(if credits_focus.0 {
            Color::srgba(0.66, 0.36, 0.10, 0.24)
        } else {
            Color::NONE
        }));
    }
    for mut serif in &mut credits_text {
        let want = if credits_focus.0 { INK_SELECTED } else { INK };
        if serif.color != want {
            serif.color = want;
        }
    }
}

pub(crate) fn spawn(
    commands: &mut Commands,
    logo: Option<(Handle<Image>, Vec2)>,
    menu: &MainMenu,
    data: Option<&GameData>,
    images: &mut Assets<Image>,
    bc: bool,
) {
    let map_tex = data.and_then(|d| nvf_play::interface::texture(paths::MAP_CYRODIIL, d, images, bc));
    let leather_tex =
        data.and_then(|d| nvf_play::interface::texture(paths::MAIN_BACKGROUND, d, images, bc));
    let edge_top =
        data.and_then(|d| nvf_play::interface::texture(paths::GEN_EDGE_TOP, d, images, bc));
    let edge_bot =
        data.and_then(|d| nvf_play::interface::texture(paths::GEN_EDGE_BOTTOM, d, images, bc));

    commands
        .spawn((
            MenuRoot,
            GlobalZIndex(100),
            FocusPolicy::Pass,
            BackgroundColor(Color::srgb(0.86, 0.77, 0.60)),
            Node {
                position_type: PositionType::Absolute,
                width: percent(100.0),
                height: percent(100.0),
                flex_direction: FlexDirection::Column,
                justify_content: JustifyContent::SpaceBetween,
                overflow: Overflow::clip(),
                ..default()
            },
        ))
        .with_children(|root| {
            // Full-bleed animated Cyrodiil parchment map drifting smoothly over Imperial City & Lake Rumare.
            let _has_map_loop_bik = data.is_some_and(|d| d.vfs.exists(MAP_LOOP_BIK));
            if let Some((map_img, _)) = map_tex {
                root.spawn((
                    TitleMapBackdrop,
                    FocusPolicy::Pass,
                    Node {
                        position_type: PositionType::Absolute,
                        left: Val::Px(0.0),
                        top: percent(10.0),
                        width: percent(100.0),
                        height: percent(78.0),
                        ..default()
                    },
                    ImageNode {
                        rect: Some(title_map_drift_rect(0.0)),
                        image_mode: NodeImageMode::Stretch,
                        ..ImageNode::new(map_img)
                    },
                    Pickable::IGNORE,
                ));
            }

            // ---- Top Dark-Brown Leather Band + Gold Laurel Trim ----
            root.spawn((
                Node {
                    width: percent(100.0),
                    height: percent(11.0),
                    position_type: PositionType::Relative,
                    flex_shrink: 0.0,
                    overflow: Overflow::clip(),
                    ..default()
                },
                BackgroundColor(Color::srgb(0.24, 0.14, 0.07)),
                ZIndex(2),
                FocusPolicy::Pass,
                Pickable::IGNORE,
            ))
            .with_children(|top_bar| {
                if let Some((tex, _)) = &leather_tex {
                    top_bar.spawn((
                        Node {
                            position_type: PositionType::Absolute,
                            width: percent(100.0),
                            height: percent(100.0),
                            ..default()
                        },
                        ImageNode {
                            rect: Some(LEATHER_STRIP_RECT),
                            color: LEATHER_TINT,
                            image_mode: NodeImageMode::Stretch,
                            ..ImageNode::new(tex.clone())
                        },
                        FocusPolicy::Pass,
                        Pickable::IGNORE,
                    ));
                }
                if let Some((tex, _)) = &edge_top {
                    top_bar.spawn((
                        Node {
                            position_type: PositionType::Absolute,
                            left: Val::Px(0.0),
                            right: Val::Px(0.0),
                            bottom: Val::Px(0.0),
                            height: Val::Px(26.0),
                            ..default()
                        },
                        ImageNode {
                            image_mode: NodeImageMode::Stretch,
                            ..ImageNode::new(tex.clone())
                        },
                        FocusPolicy::Pass,
                        Pickable::IGNORE,
                    ));
                }
            });

            // ---- Center Cyrodiil Canvas: Centered Oblivion Logo + Bottom Horizontal Menu Row ----
            root.spawn((
                Node {
                    width: percent(100.0),
                    flex_grow: 1.0,
                    flex_direction: FlexDirection::Column,
                    align_items: AlignItems::Center,
                    justify_content: JustifyContent::SpaceBetween,
                    padding: UiRect {
                        top: percent(8.0),
                        bottom: Val::Px(14.0),
                        left: percent(6.0),
                        right: percent(6.0),
                    },
                    ..default()
                },
                ZIndex(3),
                FocusPolicy::Pass,
            ))
            .with_children(|center| {
                if let Some((image, size)) = logo {
                    center.spawn((
                        Logo,
                        ImageNode::new(image),
                        Node {
                            width: percent(46.0),
                            max_height: percent(34.0),
                            aspect_ratio: Some(size.x / size.y.max(1.0)),
                            ..default()
                        },
                        FocusPolicy::Pass,
                        Pickable::IGNORE,
                    ));
                } else {
                    center.spawn((
                        Logo,
                        body_text("The Elder Scrolls IV: OBLIVION", 34.0, INK),
                        FocusPolicy::Pass,
                        Pickable::IGNORE,
                    ));
                }

                // Authentic 2006 horizontal bottom row: Continue  New  Load  Options  Credits  Exit
                center
                    .spawn((
                        Node {
                            width: percent(86.0),
                            min_height: Val::Px(46.0),
                            flex_direction: FlexDirection::Row,
                            align_items: AlignItems::Center,
                            justify_content: JustifyContent::SpaceEvenly,
                            column_gap: Val::Px(18.0),
                            ..default()
                        },
                        FocusPolicy::Pass,
                    ))
                    .with_children(|bar| {
                        for (i, e) in Entry::ALL.iter().enumerate() {
                            if *e == Entry::Quit {
                                // Insert authentic 2006 "Credits" right before "Exit".
                                bar.spawn((
                                    CreditsBtn,
                                    Button,
                                    Pickable::default(),
                                    FocusPolicy::Block,
                                    BackgroundColor(Color::NONE),
                                    Node {
                                        padding: UiRect::axes(Val::Px(14.0), Val::Px(6.0)),
                                        align_items: AlignItems::Center,
                                        justify_content: JustifyContent::Center,
                                        border_radius: BorderRadius::all(Val::Px(3.0)),
                                        ..default()
                                    },
                                ))
                                .with_children(|c| {
                                    c.spawn((
                                        CreditsLabelText,
                                        body_text("Credits", 22.0, INK),
                                        FocusPolicy::Pass,
                                        Pickable::IGNORE,
                                    ));
                                });
                            }
                            let enabled = e.enabled(menu.saves, menu.coop);
                            let selected = i == menu.selected && enabled;
                            bar.spawn((
                                Label(i),
                                FocusPolicy::Pass,
                                Node {
                                    position_type: PositionType::Relative,
                                    padding: UiRect::axes(Val::Px(14.0), Val::Px(6.0)),
                                    align_items: AlignItems::Center,
                                    justify_content: JustifyContent::Center,
                                    display: if e.shown(menu.coop) {
                                        Display::Flex
                                    } else {
                                        Display::None
                                    },
                                    ..default()
                                },
                                Visibility::Inherited,
                            ))
                            .with_children(|item| {
                                item.spawn((
                                    EntryLabelText(i),
                                    body_text(
                                        title_entry_label(*e),
                                        22.0,
                                        if !enabled {
                                            INK_DISABLED
                                        } else if selected {
                                            INK_SELECTED
                                        } else {
                                            INK
                                        },
                                    ),
                                    FocusPolicy::Pass,
                                    Pickable::IGNORE,
                                ));
                                // Full hit-area overlay captures pointer hover & clicks over bitmap glyphs.
                                item.spawn((
                                    EntryNode(i),
                                    Button,
                                    Pickable::default(),
                                    FocusPolicy::Block,
                                    ZIndex(1),
                                    BackgroundColor(if selected {
                                        Color::srgba(0.66, 0.36, 0.10, 0.24)
                                    } else {
                                        Color::NONE
                                    }),
                                    Node {
                                        position_type: PositionType::Absolute,
                                        left: Val::Px(0.0),
                                        top: Val::Px(0.0),
                                        width: percent(100.0),
                                        height: percent(100.0),
                                        border_radius: BorderRadius::all(Val::Px(3.0)),
                                        ..default()
                                    },
                                ));
                            });
                        }
                    });
            });

            // ---- Bottom Dark-Brown Leather Band + Gold Laurel Trim ----
            root.spawn((
                Node {
                    width: percent(100.0),
                    height: percent(12.0),
                    position_type: PositionType::Relative,
                    flex_shrink: 0.0,
                    overflow: Overflow::clip(),
                    ..default()
                },
                BackgroundColor(Color::srgb(0.24, 0.14, 0.07)),
                ZIndex(2),
                FocusPolicy::Pass,
                Pickable::IGNORE,
            ))
            .with_children(|bot_bar| {
                if let Some((tex, _)) = &leather_tex {
                    bot_bar.spawn((
                        Node {
                            position_type: PositionType::Absolute,
                            width: percent(100.0),
                            height: percent(100.0),
                            ..default()
                        },
                        ImageNode {
                            rect: Some(LEATHER_STRIP_RECT),
                            color: LEATHER_TINT,
                            image_mode: NodeImageMode::Stretch,
                            ..ImageNode::new(tex.clone())
                        },
                        FocusPolicy::Pass,
                        Pickable::IGNORE,
                    ));
                }
                if let Some((tex, _)) = &edge_bot {
                    bot_bar.spawn((
                        Node {
                            position_type: PositionType::Absolute,
                            left: Val::Px(0.0),
                            right: Val::Px(0.0),
                            top: Val::Px(0.0),
                            height: Val::Px(26.0),
                            ..default()
                        },
                        ImageNode {
                            image_mode: NodeImageMode::Stretch,
                            ..ImageNode::new(tex.clone())
                        },
                        FocusPolicy::Pass,
                        Pickable::IGNORE,
                    ));
                }
            });
        });
}

fn band() -> Node {
    Node {
        position_type: PositionType::Absolute,
        left: percent(23.0),
        width: percent(54.0),
        top: percent(60.0),
        height: percent(10.0),
        align_items: AlignItems::Center,
        justify_content: JustifyContent::Center,
        overflow: Overflow::clip(),
        ..default()
    }
}

// [observed] Original 1.2.0416 loading_menu.xml uses a centred ribbon
// on a 960-unit canvas. The DDS files include transparent power-of-two
// padding. Use the authored rectangles and clip the fill, never scale it.
struct Ribbon {
    track: Handle<Image>,
    fill: Handle<Image>,
    slider: Handle<Image>,
    span: f32,
}

fn loading_art(data: &GameData, images: &mut Assets<Image>, bc: bool) -> Option<Ribbon> {
    let xml = data.read(r"menus\loading_menu.xml");
    let xml = String::from_utf8_lossy(xml.as_deref().unwrap_or_default());
    let pieces: Vec<_> = xml
        .split("<filename>")
        .skip(1)
        .filter_map(|field| field.split_once("</filename>"))
        .collect();
    // The fill is the image whose width is driven by a progress multiplier.
    let ribbon = pieces.windows(3).rev().find(|group| {
        group[1]
            .1
            .split("</width>")
            .next()
            .is_some_and(|width| width.contains("<mul>"))
    });
    let span = ribbon
        .and_then(|group| group[1].1.split_once("<mul>"))
        .and_then(|(_, tail)| tail.split_once("</mul>"))
        .and_then(|(v, _)| v.trim().parse::<f32>().ok())
        .filter(|v| (1.0..=218.0).contains(v))
        .unwrap_or(180.);
    let mut load = |i: usize, fallback: &str| {
        let path = ribbon.map(|group| format!(r"textures\{}", group[i].0.trim()));
        let path = path
            .unwrap_or_else(|| fallback.to_owned())
            .to_ascii_lowercase();
        nvf_play::interface::texture(&path, data, images, bc).map(|v| v.0)
    };
    Some(Ribbon {
        track: load(0, paths::STAT_SKILL_RIBBON_EMPTY)?,
        fill: load(1, paths::STAT_SKILL_RIBBON_FULL)?,
        slider: load(2, paths::STAT_SKILL_RIBBON_SLIDER)?,
        span,
    })
}

fn ribbon(commands: &mut Commands, root: Entity, art: Ribbon) {
    let vh = |v: f32| Val::Vh(v * 100. / 960.);
    let sprite = |h, w, height| ImageNode {
        rect: Some(Rect::new(0., 0., w, height)),
        image_mode: NodeImageMode::Stretch,
        ..ImageNode::new(h)
    };
    commands
        .spawn((
            ChildOf(root),
            LoadingTrack,
            Pickable::IGNORE,
            Node {
                position_type: PositionType::Absolute,
                left: percent(50.),
                margin: UiRect::left(vh(-109.)),
                top: vh(772.),
                width: vh(218.),
                height: vh(43.),
                ..default()
            },
            sprite(art.track, 218., 43.),
        ))
        .with_children(|track| {
            track
                .spawn((
                    Node {
                        position_type: PositionType::Absolute,
                        left: vh(26.),
                        top: vh(7.),
                        width: vh(art.span),
                        height: vh(20.),
                        ..default()
                    },
                    Pickable::IGNORE,
                ))
                .with_children(|lane| {
                    lane.spawn((
                        LoadingFill,
                        Node {
                            width: percent(5.),
                            height: percent(100.),
                            ..default()
                        },
                        Pickable::IGNORE,
                    ))
                    .with_children(|value| {
                        value
                            .spawn((
                                Node {
                                    position_type: PositionType::Absolute,
                                    width: percent(100.),
                                    height: percent(100.),
                                    overflow: Overflow::clip(),
                                    ..default()
                                },
                                Pickable::IGNORE,
                            ))
                            .with_children(|clip| {
                                clip.spawn((
                                    Node {
                                        width: vh(art.span),
                                        height: vh(20.),
                                        flex_shrink: 0.,
                                        ..default()
                                    },
                                    sprite(art.fill, art.span, 20.),
                                    Pickable::IGNORE,
                                ));
                            });
                        value.spawn((
                            Node {
                                position_type: PositionType::Absolute,
                                right: vh(-6.),
                                top: vh(-1.),
                                width: vh(12.),
                                height: vh(23.),
                                ..default()
                            },
                            sprite(art.slider, 12., 23.),
                            Pickable::IGNORE,
                        ));
                    });
                });
        });
}

fn hint(commands: &mut Commands, root: Entity, text: &str, art: Option<Ribbon>) {
    if !text.is_empty() {
        commands.spawn((band(), ChildOf(root))).with_children(|p| {
            p.spawn((body_text(text, 16.0, INK).centered(), Node { width: percent(100.), min_width: px(0), justify_content: JustifyContent::Center, ..default() }));
        });
    }
    if let Some(art) = art {
        return ribbon(commands, root, art);
    }
    commands
        .spawn((
            ChildOf(root),
            LoadingTrack,
            Node {
                position_type: PositionType::Absolute,
                left: percent(25.),
                width: percent(50.),
                top: percent(84.),
                height: Val::Px(14.),
                border: UiRect::all(Val::Px(2.)),
                padding: UiRect::all(Val::Px(1.)),
                ..default()
            },
            BorderColor::all(Color::srgb(0.86, 0.67, 0.33)),
            BackgroundColor(Color::srgb(0.17, 0.09, 0.04)),
            Pickable::IGNORE,
        ))
        .with_children(|p| {
            p.spawn((
                LoadingFill,
                Node {
                    width: percent(5.),
                    height: percent(100.),
                    ..default()
                },
                BackgroundColor(Color::srgb(0.93, 0.69, 0.25)),
                Pickable::IGNORE,
            ));
        });
}

#[derive(Component)]
struct LoadingTrack;

#[derive(Component)]
struct LoadingFill;

// Phase progress, not a timer. A new batch of pipelines must not move
// the meter backwards. Only actual settling may fill it completely.
fn update_loading_bar(loading: Option<Res<nvf_play::loading::Loading>>, mut fills: Query<&mut Node, With<LoadingFill>>) {
    let Some(load) = loading else { return };
    for mut node in &mut fills {
        let progress = if load.settling() {
            100.
        } else if load.world_held() {
            5.
        } else if load.render_busy {
            25.
        } else if let Some(a) = load.start_actors.filter(|a| a.under_screen && a.left > 0) {
            45. + 30. * a.placed as f32 / (a.placed + a.left) as f32
        } else if load.actors_busy {
            55.
        } else if load.pipelines_busy || load.lamp_shadows_busy || load.rtgi_busy {
            80.
        } else {
            90.
        };
        if matches!(node.width, Val::Percent(old) if old < progress) {
            node.width = percent(progress);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn leather_strip_stays_left_of_the_texture_seam() {
        assert!(LEATHER_STRIP_RECT.min.x < LEATHER_STRIP_RECT.max.x);
        assert!(LEATHER_STRIP_RECT.max.x < 728.0, "the strip must not include the darker panel edge that shows as a 16:9 seam");
    }

    #[test]
    fn parchment_hint_inside_lower_frame() {
        assert_eq!(band().top, percent(60.0));
        assert_eq!(band().height, percent(10.0));
        assert_eq!(INK, Color::srgb(0.24, 0.12, 0.05));
    }

    #[test]
    fn t100_loading_track_survives_hidden_tips_and_fills_at_settle() {
        for text in ["Indice", ""] {
            let mut app = App::new();
            app.insert_resource(nvf_play::loading::Loading::starting_for_test(true))
                .add_systems(Update, (spawn_loading_hints, update_loading_bar).chain());
            app.world_mut().spawn(OblivionLoadingHint(text.into()));
            app.update();
            let w = app.world_mut();
            let track = w.query_filtered::<&Node, With<LoadingTrack>>().single(w).unwrap();
            assert_eq!(track.top, percent(84.));
            assert_eq!((track.left, track.width), (percent(25.),percent(50.)));
            let fill = w.query_filtered::<&Node, With<LoadingFill>>().single(w).unwrap();
            assert_eq!(fill.width, percent(100.));
            assert_eq!(w.query::<&SerifLabel>().iter(w).count(), usize::from(!text.is_empty()));
        }
    }

    #[test]
    fn oblivion_title_uses_authentic_2006_button_labels() {
        assert_eq!(title_entry_label(Entry::Continue), "Continue");
        assert_eq!(title_entry_label(Entry::New), "New");
        assert_eq!(title_entry_label(Entry::Load), "Load");
        assert_eq!(title_entry_label(Entry::Settings), "Options");
        assert_eq!(title_entry_label(Entry::Quit), "Exit");
    }

    #[test]
    fn title_map_drift_animates_smoothly_within_valid_parchment_bounds() {
        let r0 = title_map_drift_rect(0.0);
        let r1 = title_map_drift_rect(4.0);
        let r2 = title_map_drift_rect(12.0);
        assert_ne!(r0.min, r1.min, "title backdrop should visibly pan quickly");
        assert_ne!(r1.max, r2.max, "title backdrop should continue drifting");
        for r in [r0, r1, r2, title_map_drift_rect(123.4), title_map_drift_rect(f32::NAN)] {
            assert!(r.min.x >= 0.0 && r.max.x <= MAP_VALID_WIDTH);
            assert!(r.min.y >= 0.0 && r.max.y <= MAP_VALID_HEIGHT);
            assert!(r.width() > 600.0 && r.height() > 350.0);
        }
    }

    #[test]
    fn title_map_backdrop_animates_while_virtual_clock_is_paused() {
        let mut app = App::new();
        app.insert_resource(Time::<Virtual>::default());
        app.insert_resource(Time::<Real>::default());
        app.init_resource::<TitleMapDrift>();
        let mut open_menu = MainMenu::default();
        open_menu.open = true;
        app.insert_resource(open_menu);
        app.add_systems(Update, animate_title_backdrop);

        // Pause Time<Virtual> exactly as MainMenu does in live gameplay!
        app.world_mut().resource_mut::<Time<Virtual>>().pause();

        let backdrop = app
            .world_mut()
            .spawn((
                TitleMapBackdrop,
                ImageNode {
                    rect: Some(title_map_drift_rect(0.0)),
                    ..Default::default()
                },
            ))
            .id();

        let before = app.world().get::<ImageNode>(backdrop).unwrap().rect.unwrap();
        for _ in 0..30 {
            app.world_mut()
                .resource_mut::<Time<Real>>()
                .advance_by(Duration::from_secs_f32(1.0 / 30.0));
            app.update();
        }
        let after = app.world().get::<ImageNode>(backdrop).unwrap().rect.unwrap();
        assert!(
            (after.min - before.min).length() > 10.0,
            "map backdrop must pan using Time<Real> even when Time<Virtual> is paused: before={before:?} after={after:?}"
        );
    }

    #[test]
    fn all_six_oblivion_title_buttons_respond_to_pointer_and_keyboard() {
        let mut app = App::new();
        app.init_resource::<Assets<Image>>();
        app.init_resource::<ButtonInput<KeyCode>>();
        app.init_resource::<TitleMapDrift>();
        app.init_resource::<CreditsFocus>();
        app.insert_resource(Page::Main);
        let mut open_menu = MainMenu::default();
        open_menu.open = true;
        open_menu.saves = 2;
        open_menu.selected = 0;
        app.insert_resource(open_menu);
        app.add_systems(Update, credits_and_nav);
        app.add_systems(Last, cursor);
        crate::oblivion_menu::style::identity_tests::bitmap(&mut app);

        // Spawn full Oblivion title tree.
        {
            let world = app.world_mut();
            let mut images = world.remove_resource::<Assets<Image>>().unwrap();
            let mut spawn_menu = MainMenu::default();
            spawn_menu.open = true;
            spawn_menu.saves = 2;
            spawn_menu.selected = 0;
            let mut cmds = world.commands();
            spawn(&mut cmds, None, &spawn_menu, None, &mut images, false);
            world.flush();
            world.insert_resource(images);
        }

        app.update();
        app.update();
        let before = crate::oblivion_menu::style::identity_tests::glyphs(app.world_mut());
        app.world_mut().resource_mut::<MainMenu>().selected = 1;
        app.update();
        app.update();
        assert_eq!(before, crate::oblivion_menu::style::identity_tests::glyphs(app.world_mut()));

        // Verify all 5 standard EntryNodes (Continue, New, Load, Options, Exit) + CreditsBtn exist
        // with FocusPolicy::Block and every label child has FocusPolicy::Pass so clicks never drop!
        let mut entry_entities = Vec::new();
        {
            let world = app.world_mut();
            let mut q = world.query::<(Entity, &EntryNode, &FocusPolicy)>();
            for (e, en, fp) in q.iter(world) {
                assert_eq!(*fp, FocusPolicy::Block, "EntryNode {} must block pointer", en.0);
                entry_entities.push((en.0, e));
            }
        }
        for want in [Entry::Continue, Entry::New, Entry::Load, Entry::Settings, Entry::Quit] {
            let idx = Entry::ALL.iter().position(|e| *e == want).unwrap();
            assert!(
                entry_entities.iter().any(|(i, _)| *i == idx),
                "missing EntryNode for {want:?}"
            );
        }
        {
            let world = app.world_mut();
            let mut q = world.query::<(&EntryLabelText, &FocusPolicy)>();
            for (_, fp) in q.iter(world) {
                assert_eq!(*fp, FocusPolicy::Pass, "EntryLabelText must pass pointer to EntryNode");
            }
        }

        // Click Credits button via UiPointerPlugin's PointerState::Pressed -> opens CreditsModal!
        let credits_btn = {
            let world = app.world_mut();
            let mut q = world.query_filtered::<Entity, With<CreditsBtn>>();
            q.single(world).expect("CreditsBtn spawned")
        };
        app.world_mut()
            .entity_mut(credits_btn)
            .insert(PointerState::Pressed);
        app.update();
        let modal = {
            let world = app.world_mut();
            let mut q = world.query_filtered::<Entity, With<CreditsModal>>();
            q.single(world).expect("CreditsModal opened on Credits click")
        };
        app.world_mut()
            .entity_mut(credits_btn)
            .insert(PointerState::None);

        // Click CreditsModal via PointerState::Pressed -> closes CreditsModal!
        app.world_mut()
            .entity_mut(modal)
            .insert(PointerState::Pressed);
        app.update();
        {
            let world = app.world_mut();
            let mut q = world.query_filtered::<Entity, With<CreditsModal>>();
            assert!(q.iter(world).next().is_none(), "CreditsModal should close on click");
        }

        // Keyboard navigation across all 6 buttons: Options -> Right -> Credits -> Enter -> Esc -> Right -> Exit!
        let settings_idx = Entry::ALL.iter().position(|e| *e == Entry::Settings).unwrap();
        let quit_idx = Entry::ALL.iter().position(|e| *e == Entry::Quit).unwrap();
        app.world_mut().resource_mut::<MainMenu>().selected = settings_idx;
        app.world_mut().resource_mut::<CreditsFocus>().0 = false;

        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::ArrowRight);
        app.update();
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().reset_all();
        assert!(app.world().resource::<CreditsFocus>().0, "Right from Options should focus Credits");

        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::Enter);
        app.update();
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().reset_all();
        {
            let world = app.world_mut();
            let mut q = world.query_filtered::<Entity, With<CreditsModal>>();
            assert!(q.iter(world).next().is_some(), "Enter on Credits should open CreditsModal");
        }

        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::Escape);
        app.update();
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().reset_all();
        {
            let world = app.world_mut();
            let mut q = world.query_filtered::<Entity, With<CreditsModal>>();
            assert!(q.iter(world).next().is_none(), "Esc should close CreditsModal");
        }

        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::ArrowRight);
        app.update();
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().reset_all();
        assert!(!app.world().resource::<CreditsFocus>().0);
        assert_eq!(app.world().resource::<MainMenu>().selected, quit_idx, "Right from Credits should focus Exit");
    }
}

#[test]
fn t106_installed_loading_art_and_progress() {
    let Some(root) = std::env::var_os("NVF_OBLIVION_DATA") else {
        return;
    };
    nvf_assets::data::set_oblivion_game(true);
    let game = GameData::open_for_plugins(
        &std::path::Path::new(&root).join("Data"),
        &["Oblivion.esm"],
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/nif"),
    )
    .unwrap();
    let mut images = Assets::<Image>::default();
    for path in [
        paths::STAT_SKILL_RIBBON_EMPTY,
        paths::STAT_SKILL_RIBBON_FULL,
        paths::STAT_SKILL_RIBBON_SLIDER,
        paths::SCROLL_UP,
        paths::SCROLL_DOWN,
        paths::SCROLL_VERT,
        paths::SCROLL_MARKER,
    ] {
        assert!(game.read(path).is_some(), "VFS {path}");
        assert!(
            nvf_play::interface::texture(path, &game, &mut images, false).is_some(),
            "decode {path}"
        );
    }
    let art = loading_art(&game, &mut images, false).unwrap();
    assert_eq!(art.span, 180.);
    assert_eq!(images.get(&art.track).unwrap().size(), UVec2::new(256, 64));
    assert_eq!(images.get(&art.fill).unwrap().size(), UVec2::new(256, 32));
    assert_eq!(images.get(&art.slider).unwrap().size(), UVec2::new(16, 32));
    let mut app = App::new();
    app.insert_resource(game)
        .insert_resource(images)
        .insert_resource(nvf_play::loading::Loading::starting_for_test(true))
        .add_systems(Update, (spawn_loading_hints, update_loading_bar).chain());
    app.world_mut().spawn(OblivionLoadingHint(String::new()));
    app.update();
    let w = app.world_mut();
    assert_eq!(w.query::<&ImageNode>().iter(w).count(), 3);
    assert_eq!(
        w.query_filtered::<&Node, With<LoadingFill>>()
            .single(w)
            .unwrap()
            .width,
        percent(100.)
    );
}

#[test]
fn t130_loading_band_reserves_parchment_margins() {
    let node = band();
    let (Val::Percent(left), Val::Percent(width)) = (node.left, node.width) else {
        panic!()
    };
    for w in [800., 1024., 1920.] {
        assert!(left * w / 100. >= 0.22 * w);
        assert!((left + width) * w / 100. <= 0.78 * w);
    }
    assert_eq!(node.overflow, Overflow::clip());
}
