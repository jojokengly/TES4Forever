//! Shared TES IV: Oblivion aged-parchment visual palette, typography, and real-BSA Bevy UI builders.
//!
//! Zero binary assets are embedded or copied into git: every visual shell, border, ribbon meter,
//! scrollbar, tooltip popup, tab button, and HUD dock piece is loaded at runtime from the official
//! vanilla Oblivion BSAs via [`OblivionBsaAssets`] and [`OblivionUiKit`].

use super::assets::{paths, spawn_bsa_bg_layer, spawn_bsa_image, spawn_bsa_ribbon_meter, OblivionBsaAssets};
use nvf_play::interface::{bc_supported, face, font_units, plain_font, set_line, texture, Face};
use bevy::image::CompressedImageFormatSupport;
use bevy::prelude::*;
use nvf_assets::GameData;

// ---- Aged parchment palette (TES IV: Oblivion journal aesthetic) ------------

/// Subtle scrim used only by legacy full-screen overlays (Classic left-book keeps right clear).
pub const BACKDROP_SCRIM: Color = Color::srgba(0.055, 0.035, 0.018, 0.78);
/// Outer dark-wood / leather book cover border (`#5C3E1D`).
pub const BORDER_WOOD: Color = Color::srgb(0.361, 0.243, 0.114);
/// Inner tarnished bronze rule border (`#8A6533`).
pub const BORDER_BRONZE: Color = Color::srgb(0.541, 0.396, 0.200);
/// Warm gold highlight rule / active tab trim (`#B88B3B`).
pub const GOLD_ACCENT: Color = Color::srgb(0.722, 0.545, 0.231);
/// Aged parchment outer margin / deckled edge (`#CBB183`).
pub const PAGE_EDGE: Color = Color::srgb(0.796, 0.694, 0.514);
/// Slightly deeper crease / spine fold shadow (`#B69868`).
pub const PAGE_FOLD: Color = Color::srgb(0.714, 0.596, 0.408);
/// Primary warm parchment fill fallback when BSAs are unavailable (headless tests).
pub const PAGE_FILL: Color = Color::srgb(0.910, 0.843, 0.706);
/// Subtle recessed parchment panel fill (`#DFC99E`).
pub const PAGE_FILL_INNER: Color = Color::srgb(0.875, 0.788, 0.620);
/// Lighter cream highlight for active cards (`#F2E5CA`).
pub const PAGE_HIGHLIGHT: Color = Color::srgb(0.949, 0.898, 0.792);
/// Subtle translucent warm gold fill for selected list rows.
pub const ROW_SELECTED: Color = Color::srgba(0.686, 0.494, 0.184, 0.28);
/// Subtle warm row stripe tint on parchment (like `ref_01` / `ref_12`).
pub const ROW_ALT: Color = Color::srgba(0.420, 0.314, 0.188, 0.10);
/// Deep sepia ink for headers and strong values (dense dark serif curves).
pub const INK_DARK: Color = Color::srgb(0.110, 0.067, 0.027);
/// Standard sepia ink for body text.
pub const INK_BODY: Color = Color::srgb(0.165, 0.102, 0.047);
/// Muted brown ink for secondary labels and empty states.
pub const INK_MUTED: Color = Color::srgb(0.365, 0.267, 0.157);
/// Oblivion classic dark-blue header/value ink seen in `ref_07`–`ref_12`.
pub const INK_ROYAL_BLUE: Color = Color::srgb(0.082, 0.165, 0.445);
/// Crimson wax-seal / Health bar / active bookmark accent (`#7A1F18`).
pub const CRIMSON: Color = Color::srgb(0.478, 0.122, 0.094);
/// Bright crimson fill for Health meter.
pub const HEALTH_RED: Color = Color::srgb(0.612, 0.145, 0.110);
/// Magicka bar / spell accent (`#1E4D8C`).
pub const MAGICKA_BLUE: Color = Color::srgb(0.118, 0.302, 0.549);
/// Fatigue bar / completion accent (`#2E6E36`).
pub const FATIGUE_GREEN: Color = Color::srgb(0.180, 0.431, 0.212);
/// Dark trough behind HP/Magicka/Fatigue/Skill bars.
pub const BAR_TRACK: Color = Color::srgb(0.286, 0.204, 0.114);
/// Parchment text used on dark crimson/wood badges.
pub const BADGE_TEXT: Color = Color::srgb(0.957, 0.902, 0.784);
/// Warm brass color for lockpick tumblers.
pub const BRASS: Color = Color::srgb(0.761, 0.588, 0.243);
/// Darker brass trim for lockpick chamber.
pub const BRASS_DARK: Color = Color::srgb(0.467, 0.341, 0.125);
/// Cartography ink for map grid lines.
pub const MAP_GRID: Color = Color::srgba(0.420, 0.314, 0.188, 0.26);

/// Gate-2 verified Oblivion parchment menu background textures inside the runtime VFS.
pub const PARCHMENT_CANDIDATES: &[&str] = &[
    paths::SHARED_MAIN_BG_1,
    paths::MAIN_PAGE_1,
    paths::BOOK_BG,
];

/// Oblivion bitmap header font paths inside `Oblivion - Misc.bsa`.
pub const KINGTHINGS_SHADOWED: &str = "fonts\\kingthings_shadowed.fnt";
pub const KINGTHINGS_REGULAR: &str = "fonts\\kingthings_regular.fnt";
pub const HANDWRITTEN_SCRIPT: &str = "fonts\\handwritten.fnt";
pub const TAHOMA_BODY: &str = "fonts\\tahoma_bold_small.fnt";

/// Cached runtime parchment texture and Oblivion fonts (lazy-loaded once).
#[derive(Resource, Default)]
pub struct OblivionUiKit {
    pub loaded: bool,
    pub parchment: Option<Handle<Image>>,
    pub header_face: Option<Face>,
    pub subhead_face: Option<Face>,
    pub body_face: Option<Face>,
    pub script_face: Option<Face>,
    pub shadowed_face: Option<Face>,
}

impl OblivionUiKit {
    /// Load runtime textures and fonts once from `GameData` if available.
    pub fn ensure_loaded(
        &mut self,
        data: Option<&GameData>,
        images: &mut Assets<Image>,
        formats: Option<&CompressedImageFormatSupport>,
    ) {
        if self.loaded {
            return;
        }
        self.loaded = true;
        let bc = bc_supported(formats);
        if let Some(d) = data {
            self.parchment = PARCHMENT_CANDIDATES
                .iter()
                .find_map(|path| texture(path, d, images, bc).map(|(h, _)| h));
            let hdr = face(KINGTHINGS_REGULAR, plain_font(30.0, 14.0), Some(d), images, bc);
            if hdr.image.is_some() {
                self.header_face = Some(hdr);
            }
            let sub = face(KINGTHINGS_REGULAR, plain_font(24.0, 11.0), Some(d), images, bc);
            if sub.image.is_some() {
                self.subhead_face = Some(sub);
            }
            let body = face(TAHOMA_BODY, plain_font(18.0, 8.5), Some(d), images, bc);
            if body.image.is_some() {
                self.body_face = Some(body);
            }
            let script = face(HANDWRITTEN_SCRIPT, plain_font(26.0, 12.0), Some(d), images, bc);
            if script.image.is_some() {
                self.script_face = Some(script);
            }
            let sh = face(KINGTHINGS_SHADOWED, plain_font(26.0, 12.0), Some(d), images, bc);
            if sh.image.is_some() {
                self.shadowed_face = Some(sh);
            }
        }
    }
}

/// Wave 4 `L1`: singular/plural septim formatting (`"1 septim"` vs `"{v} septims"`).
pub fn septims_label(amount: i32) -> String {
    if amount == 1 || amount == -1 {
        format!("{amount} septim")
    } else {
        format!("{amount} septims")
    }
}

/// Convert compass heading radians (`0` = north, `PI/2` = east) to cardinal abbreviation.
pub fn cardinal_label(heading_rad: f32) -> &'static str {
    let deg = heading_rad.to_degrees().rem_euclid(360.0);
    match ((deg + 22.5) / 45.0) as u32 % 8 {
        0 => "N",
        1 => "NE",
        2 => "E",
        3 => "SE",
        4 => "S",
        5 => "SW",
        6 => "W",
        _ => "NW",
    }
}

/// A menu label backed by the installed Kingthings atlas. Keeping the text
/// on the parent lets changing labels rebuild only their own glyphs.
#[derive(Component)]
#[require(Node)]
pub struct SerifLabel {
    pub(crate) text: String,
    size: f32,
    pub(crate) color: Color,
    pub(crate) outlined: bool,
    centered: bool,
    single_line: bool,
}

pub fn body_text(text: impl Into<String>, size: f32, color: Color) -> SerifLabel {
    SerifLabel { text: text.into(), size: size * 1.18, color, outlined: false, centered: false, single_line: false }
}

impl SerifLabel {
    pub(crate) fn single_line(mut self) -> Self {
        self.single_line = true;
        self
    }

    pub(crate) fn centered(mut self) -> Self {
        self.centered = true;
        self
    }
}

// The bitmap is a shared alpha atlas. Keep the foreground runs distinct
// from the outline so selection changes never change glyph geometry.
#[derive(Component, Clone, Copy)]
pub(super) struct SerifInk(bool);

#[derive(Component)]
pub(super) struct SerifLayout {
    viewport: (f32, f32),
    text: String,
    size: f32,
    outlined: bool,
    centered: bool,
    single_line: bool,
}

#[allow(clippy::type_complexity, clippy::too_many_arguments)]
pub(super) fn draw_serif_labels(
    mut commands: Commands,
    labels: Query<(Entity, Ref<SerifLabel>, Option<&SerifLayout>)>,
    mut last_view: Local<Option<(f32, f32)>>,
    children: Query<&Children>,
    mut inks: Query<(&SerifInk, Option<&mut ImageNode>, Option<&mut TextColor>)>,
    mut kit: ResMut<OblivionUiKit>,
    data: Option<Res<GameData>>,
    mut images: ResMut<Assets<Image>>,
    formats: Option<Res<CompressedImageFormatSupport>>,
) {
    if labels.is_empty() {
        return;
    }
    kit.ensure_loaded(data.as_deref(), &mut images, formats.as_deref());
    let viewport = nvf_play::interface::view_px();
    let resized = last_view.replace(viewport) != Some(viewport);
    for (entity, label, layout) in &labels {
        if !resized && !label.is_changed() { continue; }
        if layout.is_some_and(|old| old.viewport == viewport && old.text == label.text && old.size == label.size
            && old.single_line == label.single_line && old.centered == label.centered && old.outlined == label.outlined)
        {
            for child in children.iter_descendants(entity) {
                if let Ok((SerifInk(true), image, text)) = inks.get_mut(child) {
                    if let Some(mut image) = image {
                        if image.color != label.color {
                            image.color = label.color;
                        }
                    }
                    if let Some(mut text) = text {
                        text.set_if_neq(TextColor(label.color));
                    }
                }
            }
            continue;
        }
        commands.entity(entity).insert(SerifLayout {
            viewport,
            text: label.text.clone(),
            size: label.size,
            outlined: label.outlined,
            centered: label.centered,
            single_line: label.single_line,
        });
        commands.entity(entity).despawn_related::<Children>().with_children(|parent| {
            let Some(face) = kit.header_face.as_ref() else {
                parent.spawn((
                    fallback_text(&label.text, label.size / 1.18, label.color),
                    Node { max_width: percent(100), ..default() },
                    TextLayout::new(if label.centered { Justify::Center } else { Justify::Left }, if label.single_line { bevy::text::LineBreak::NoWrap } else { bevy::text::LineBreak::WordOrCharacter }),
                    SerifInk(true),
                    Pickable::IGNORE,
                ));
                return;
            };
            // These parchment controls use logical pixels. Bound the glyph
            // scale on tall windows so fixed-height buttons retain their margins.
            let (height, dpi) = nvf_play::interface::view_px();
            let size = label.size * if height > 0. && dpi > 0. {
                (960.0 * dpi / height).min(1.0)
            } else {
                1.0
            };
            let scale = size / face.font.size.max(1.0);
            let u = nvf_play::interface::u;
            parent.spawn((
                Node {
                    flex_direction: FlexDirection::Column,
                    min_width: px(0),
                    max_width: Val::Percent(100.0),
                    ..default()
                },
                Pickable::IGNORE,
            )).with_children(|column| {
                for paragraph in label.text.lines() {
                    column.spawn((
                        Node {
                            flex_wrap: if label.single_line { FlexWrap::NoWrap } else { FlexWrap::Wrap },
                            max_width: percent(100),
                            min_width: px(0),
                            justify_content: if label.centered { JustifyContent::Center } else { JustifyContent::FlexStart },
                            min_height: u(size * 1.15),
                            column_gap: u(face.font.glyph_of(' ').advance() * scale),
                            ..default()
                        },
                        Pickable::IGNORE,
                    )).with_children(|row| {
                        for word in paragraph.split_ascii_whitespace() {
                            let Some(line) = face.font.lines(word, None).into_iter().next() else { continue };
                            row.spawn((
                                Node {
                                    width: u(line.width * scale),
                                    height: u(size * 1.15),
                                    flex_shrink: 0.0,
                                    ..default()
                                },
                                Pickable::IGNORE,
                            )).with_children(|glyphs| {
                                let base = size * 0.86;
                                let mut paint = |x, y, color, foreground| nvf_play::interface::set_scaled_bitmap_line(
                                    glyphs, face, &line, x, base + y, scale, color, (Pickable::IGNORE, SerifInk(foreground)),
                                );
                                if label.outlined {
                                    for (x, y) in [(-1.2, 0.0), (1.2, 0.0), (0.0, -1.2), (0.0, 1.2)] {
                                        paint(x, y, Color::BLACK, false);
                                    }
                                } else {
                                    paint(0.7, 0.9, Color::srgba(0.0, 0.0, 0.0, 0.28), false);
                                }
                                paint(0.0, 0.0, label.color, true);
                            });
                        }
                    });
                }
            });
        });
    }
}

/// Crisp flex-safe body text (`TextFont` scaled to 960 virtual height units).
/// Slightly bumped vs. raw 2006 XML point size so period parchment labels, blue numerals,
/// and dark ink stay legible across modern widescreen aspect ratios (`D125`).
fn fallback_text(text: impl Into<String>, size_u: f32, color: Color) -> (Text, TextFont, TextColor) {
    (
        Text::new(text.into()),
        TextFont {
            font_size: font_units(size_u * 1.18),
            ..default()
        },
        TextColor(color),
    )
}

/// Spawn a period Oblivion bitmap body/numeral run using the supplied face (supports
/// multiline `\n` text and optional wrapping width, falling back cleanly to [`body_text`]
/// in headless tests or when bitmap fonts are unavailable).
pub fn spawn_bitmap_text(
    p: &mut ChildSpawnerCommands,
    face_opt: Option<&Face>,
    text: &str,
    size_u: f32,
    color: Color,
) {
    spawn_bitmap_multiline(p, face_opt, text, size_u, None, color);
}

/// Spawn a wrapped multiline Oblivion bitmap text block using `face_opt`.
pub fn spawn_bitmap_multiline(
    p: &mut ChildSpawnerCommands,
    face_opt: Option<&Face>,
    text: &str,
    size_u: f32,
    max_width_u: Option<f32>,
    color: Color,
) {
    if let Some(face) = face_opt {
        let scale = (size_u / face.font.size.max(1.0)).clamp(0.45, 1.85);
        let mut scaled = face.clone();
        if (scale - 1.0).abs() >= 0.04 {
            scaled.font.size *= scale;
            for g in &mut scaled.font.glyphs {
                g.width *= scale;
                g.height *= scale;
                g.before *= scale;
                g.after *= scale;
                g.ascent *= scale;
            }
        }
        let line_h = (scaled.font.size * 1.15).max(12.0);
        let mut any_line = false;
        for para in text.split('\n') {
            if para.trim().is_empty() {
                p.spawn(Node {
                    height: nvf_play::interface::u(line_h * 0.45),
                    flex_shrink: 0.0,
                    ..default()
                });
                continue;
            }
            for line in scaled.font.lines(para, max_width_u) {
                any_line = true;
                p.spawn(Node {
                    width: nvf_play::interface::u(line.width.max(10.0)),
                    max_width: Val::Percent(100.0),
                    height: nvf_play::interface::u(line_h),
                    flex_shrink: 0.0,
                    ..default()
                })
                .with_children(|n| {
                    set_line(n, &scaled, &line, 0.0, line_h * 0.74, color);
                });
            }
        }
        if any_line {
            return;
        }
    }
    p.spawn(body_text(text, size_u, color));
}

/// Spawn sloped Handwritten script lines (for Scrolls, `ref_26.jpg` / `B04`), wrapping cleanly
/// inside `max_width_u` with fallback to crisp dark serif body text.
pub fn spawn_script_block(
    p: &mut ChildSpawnerCommands,
    kit: &OblivionUiKit,
    text: &str,
    size_u: f32,
    max_width_u: f32,
    color: Color,
) {
    if let Some(face) = kit.script_face.as_ref().or(kit.subhead_face.as_ref()) {
        let scale = (size_u / face.font.size.max(1.0)).clamp(0.55, 1.65);
        let mut scaled = face.clone();
        scaled.font.size *= scale;
        for g in &mut scaled.font.glyphs {
            g.width *= scale;
            g.height *= scale;
            g.before *= scale;
            g.after *= scale;
            g.ascent *= scale;
        }
        let line_h = (scaled.font.size * 1.24).max(16.0);
        for para in text.split('\n') {
            let trimmed = para.trim();
            if trimmed.is_empty() {
                p.spawn(Node { height: Val::Px(line_h * 0.5), ..default() });
                continue;
            }
            for line in scaled.font.lines(trimmed, Some(max_width_u.max(80.0))) {
                p.spawn(Node {
                    width: nvf_play::interface::u(line.width.max(16.0)),
                    max_width: Val::Percent(100.0),
                    height: nvf_play::interface::u(line_h),
                    flex_shrink: 0.0,
                    overflow: Overflow::clip(),
                    ..default()
                })
                .with_children(|n| {
                    set_line(n, &scaled, &line, 0.0, line_h * 0.72, color);
                });
            }
        }
        return;
    }
    p.spawn(body_text(text, size_u, color));
}

/// Spawn a Kingthings bitmap title when the Oblivion font atlas loaded, falling back to
/// clean crisp sepia `Text` so headless tests and fallback installs always read clearly.
pub fn spawn_title(
    p: &mut ChildSpawnerCommands,
    kit: &OblivionUiKit,
    text: &str,
    size_u: f32,
    color: Color,
) {
    if let Some(face) = kit.header_face.as_ref().or(kit.subhead_face.as_ref()) {
        if let Some(line) = face.font.lines(text, None).into_iter().next() {
            let scale = (size_u / face.font.size.max(1.0)).clamp(0.55, 1.35);
            let h = face.font.size * scale;
            let w = line.width * scale;
            p.spawn(Node {
                width: nvf_play::interface::u(w.max(24.0)),
                height: nvf_play::interface::u(h.max(18.0)),
                flex_shrink: 0.0,
                ..default()
            })
            .with_children(|n| {
                if (scale - 1.0).abs() < 0.05 {
                    set_line(n, face, &line, 0.0, h * 0.72, color);
                } else {
                    let mut scaled = face.clone();
                    scaled.font.size *= scale;
                    for g in &mut scaled.font.glyphs {
                        g.width *= scale;
                        g.height *= scale;
                        g.before *= scale;
                        g.after *= scale;
                        g.ascent *= scale;
                    }
                    if let Some(sline) = scaled.font.lines(text, None).into_iter().next() {
                        set_line(n, &scaled, &sline, 0.0, h * 0.72, color);
                    }
                }
            });
            return;
        }
    }
    p.spawn(body_text(text, size_u, color));
}

/// Spawn a bordered warm-parchment journal card container (kept for sibling modules).
pub fn spawn_card<F>(p: &mut ChildSpawnerCommands, width: Val, fill: Color, f: F)
where
    F: FnOnce(&mut ChildSpawnerCommands),
{
    p.spawn((
        Node {
            width,
            flex_direction: FlexDirection::Column,
            padding: UiRect::all(Val::Px(10.0)),
            row_gap: Val::Px(6.0),
            border: UiRect::all(Val::Px(1.5)),
            border_radius: BorderRadius::all(Val::Px(3.0)),
            overflow: Overflow::clip(),
            ..default()
        },
        BorderColor::all(BORDER_BRONZE),
        BackgroundColor(fill),
    ))
    .with_children(f);
}

/// Spawn a small labeled horizontal progress bar (kept for sibling modules).
pub fn spawn_meter(
    p: &mut ChildSpawnerCommands,
    label: &str,
    value_text: &str,
    frac: f32,
    fill_color: Color,
    height_px: f32,
) {
    let clamped = if frac.is_finite() { frac.clamp(0.0, 1.0) } else { 0.0 };
    p.spawn(Node {
        width: Val::Percent(100.0),
        flex_direction: FlexDirection::Column,
        row_gap: Val::Px(2.0),
        ..default()
    })
    .with_children(|col| {
        col.spawn(Node {
            width: Val::Percent(100.0),
            justify_content: JustifyContent::SpaceBetween,
            align_items: AlignItems::Center,
            ..default()
        })
        .with_children(|row| {
            row.spawn(body_text(label, 14.5, INK_DARK));
            row.spawn(body_text(value_text, 14.0, INK_BODY));
        });
        col.spawn((
            Node {
                width: Val::Percent(100.0),
                height: Val::Px(height_px),
                border: UiRect::all(Val::Px(1.0)),
                border_radius: BorderRadius::all(Val::Px(2.0)),
                overflow: Overflow::clip(),
                ..default()
            },
            BorderColor::all(BORDER_WOOD),
            BackgroundColor(BAR_TRACK),
        ))
        .with_children(|track| {
            track.spawn((
                Node {
                    width: Val::Percent(clamped * 100.0),
                    height: Val::Percent(100.0),
                    ..default()
                },
                BackgroundColor(fill_color),
            ));
        });
    });
}

/// Spawn a thin decorative bronze horizontal divider rule.
pub fn spawn_rule(p: &mut ChildSpawnerCommands) {
    p.spawn((
        Node {
            width: Val::Percent(100.0),
            height: Val::Px(1.5),
            flex_shrink: 0.0,
            ..default()
        },
        BackgroundColor(BORDER_BRONZE),
    ));
}

/// Spawn a real BSA horizontal border rule (`shared_border_horizontal_1.dds`) when cached.
pub fn spawn_bsa_rule(p: &mut ChildSpawnerCommands, bsa: &OblivionBsaAssets) {
    if let Some(h) = bsa.peek(paths::BORDER_H_1) {
        p.spawn((
            Node {
                width: Val::Percent(100.0),
                height: Val::Px(4.0),
                flex_shrink: 0.0,
                ..default()
            },
            ImageNode {
                image_mode: NodeImageMode::Stretch,
                ..ImageNode::new(h)
            },
            Pickable::IGNORE,
        ));
    } else {
        spawn_rule(p);
    }
}

/// Spawn a compact parchment pill badge (e.g. mastery tier, active spell, disposition).
pub fn spawn_badge(p: &mut ChildSpawnerCommands, text: &str, bg: Color, fg: Color) {
    p.spawn((
        Node {
            padding: UiRect::axes(Val::Px(7.0), Val::Px(2.0)),
            border: UiRect::all(Val::Px(1.0)),
            border_radius: BorderRadius::all(Val::Px(3.0)),
            align_items: AlignItems::Center,
            justify_content: JustifyContent::Center,
            flex_shrink: 0.0,
            ..default()
        },
        BorderColor::all(BORDER_WOOD),
        BackgroundColor(bg),
    ))
    .with_children(|b| {
        b.spawn(body_text(text, 13.0, fg));
    });
}

/// Spawn the outer aged-parchment journal shell (signature kept compatible with
/// `journal_map.rs` and `submenus.rs`). Now layers the real loaded `kit.parchment`
/// BSA texture directly behind the page content instead of ignoring it.
pub fn spawn_parchment_shell<F>(
    p: &mut ChildSpawnerCommands,
    kit: &OblivionUiKit,
    width_pct: f32,
    height_pct: f32,
    content: F,
) where
    F: FnOnce(&mut ChildSpawnerCommands),
{
    p.spawn((
        Node {
            width: Val::Percent(width_pct),
            height: Val::Percent(height_pct),
            max_width: Val::Px(1320.0),
            max_height: Val::Px(840.0),
            padding: UiRect::all(Val::Px(6.0)),
            border: UiRect::all(Val::Px(3.0)),
            border_radius: BorderRadius::all(Val::Px(5.0)),
            flex_direction: FlexDirection::Column,
            overflow: Overflow::clip(),
            ..default()
        },
        BorderColor::all(BORDER_WOOD),
        BackgroundColor(BORDER_BRONZE),
    ))
    .with_children(|frame| {
        frame
            .spawn((
                Node {
                    width: Val::Percent(100.0),
                    height: Val::Percent(100.0),
                    position_type: PositionType::Relative,
                    flex_direction: FlexDirection::Column,
                    justify_content: JustifyContent::SpaceBetween,
                    padding: UiRect::axes(Val::Px(18.0), Val::Px(12.0)),
                    row_gap: Val::Px(8.0),
                    border: UiRect::all(Val::Px(1.5)),
                    overflow: Overflow::clip(),
                    ..default()
                },
                BorderColor::all(BORDER_BRONZE),
                BackgroundColor(if kit.parchment.is_some() {
                    Color::NONE
                } else {
                    PAGE_FILL
                }),
            ))
            .with_children(|page| {
                if let Some(tex) = kit.parchment.clone() {
                    spawn_bsa_bg_layer(page, tex, Color::WHITE);
                }
                content(page);
            });
    });
}

/// Spawn a real BSA texture cropped to its painted top-left UV sub-rect
/// `(0..u_frac, 0..v_frac)` so textures with power-of-2 transparent padding
/// (e.g. `main_top_clip.dds`, `hud_frame.dds`, `edge_*.dds`, `*_corner.dds`)
/// align and center with pixel precision inside `node`.
pub fn spawn_bsa_cropped_layer(
    p: &mut ChildSpawnerCommands,
    handle: Handle<Image>,
    node: Node,
    u_frac: f32,
    v_frac: f32,
    tint: Color,
) {
    let u_pct = 100.0 / u_frac.max(0.05);
    let v_pct = 100.0 / v_frac.max(0.05);
    let mut wrapper = node;
    wrapper.overflow = Overflow::clip();
    p.spawn((wrapper, Pickable::IGNORE)).with_children(|clip| {
        clip.spawn((
            Node {
                position_type: PositionType::Absolute,
                left: Val::Px(0.0),
                top: Val::Px(0.0),
                width: Val::Percent(u_pct),
                height: Val::Percent(v_pct),
                ..default()
            },
            ImageNode {
                color: tint,
                image_mode: NodeImageMode::Stretch,
                ..ImageNode::new(handle)
            },
            Pickable::IGNORE,
        ));
    });
}

/// Exact painted alpha-bounds crop fractions verified from vanilla Oblivion BSAs.
pub(crate) const MAIN_TOP_CLIP_UV: (f32, f32) = (588.0 / 1024.0, 49.0 / 64.0);
pub(crate) const HUD_FRAME_UV: (f32, f32) = (761.0 / 1024.0, 90.0 / 128.0);
pub(crate) const HUD_BACK_UV: (f32, f32) = (620.0 / 1024.0, 71.0 / 128.0);
pub(crate) const INV_HILITE_EQUIPPED_UV: (f32, f32) = (652.0 / 1024.0, 64.0 / 128.0);
pub(crate) const DECOR_FLOURISH_UV: (f32, f32) = (35.0 / 64.0, 17.0 / 32.0);
pub(crate) const GEN_EDGE_TOP_V: f32 = 45.0 / 64.0;
pub(crate) const GEN_EDGE_BOTTOM_V: f32 = 52.0 / 64.0;
pub(crate) const GEN_EDGE_LEFT_U: f32 = 45.0 / 64.0;
pub(crate) const GEN_EDGE_RIGHT_U: f32 = 51.0 / 64.0;

/// Compute the horizontal percentage offset for `hud_compass_face.dds` (2048x64).
///
/// Vanilla `hud_main_menu.xml` proves `768 px = 360°` (so the 2048 px texture repeats
/// `2.667` full cycles, with `N` at `x = 768`). Showing `~90°` (`192 px`) across the
/// compass bay yields `STRIP_PCT = 2048 / 192 * 100 = 1066.67%`, spacing cardinal
/// letters cleanly like `ref_01.jpg` instead of crowding `SE S SW W NE E`.
pub fn compass_face_strip_left_pct(heading_rad: f32) -> (f32, f32) {
    const TEX_W: f32 = 2048.0;
    const CYCLE_PX: f32 = 768.0;
    const VISIBLE_PX: f32 = 192.0; // 90 deg arc
    const STRIP_PCT: f32 = (TEX_W / VISIBLE_PX) * 100.0;
    let norm = if heading_rad.is_finite() {
        heading_rad.rem_euclid(std::f32::consts::TAU) / std::f32::consts::TAU
    } else {
        0.0
    };
    let tex_x = CYCLE_PX + norm * CYCLE_PX;
    let left_pct = 50.0 - (tex_x / TEX_W) * STRIP_PCT;
    (left_pct, STRIP_PCT)
}

/// Overlay a real BSA carved wood/bronze 9-slice outer frame (`GEN_EDGE_*` + `GEN_TL/TR/BL/BR`)
/// cropped to each texture's exact painted alpha bounds around the parent container.
pub(crate) fn spawn_bsa_carved_frame_edges(
    p: &mut ChildSpawnerCommands,
    bsa: &OblivionBsaAssets,
    border_px: f32,
    tint: Color,
) {
    if let Some(h) = bsa.peek(paths::GEN_EDGE_TOP) {
        spawn_bsa_cropped_layer(
            p,
            h,
            Node {
                position_type: PositionType::Absolute,
                left: Val::Px(border_px),
                right: Val::Px(border_px),
                top: Val::Px(0.0),
                height: Val::Px(border_px),
                ..default()
            },
            1.0,
            GEN_EDGE_TOP_V,
            tint,
        );
    }
    if let Some(h) = bsa.peek(paths::GEN_EDGE_BOTTOM) {
        spawn_bsa_cropped_layer(
            p,
            h,
            Node {
                position_type: PositionType::Absolute,
                left: Val::Px(border_px),
                right: Val::Px(border_px),
                bottom: Val::Px(0.0),
                height: Val::Px(border_px),
                ..default()
            },
            1.0,
            GEN_EDGE_BOTTOM_V,
            tint,
        );
    }
    if let Some(v) = bsa.peek(paths::GEN_EDGE_LEFT) {
        spawn_bsa_cropped_layer(
            p,
            v,
            Node {
                position_type: PositionType::Absolute,
                top: Val::Px(border_px),
                bottom: Val::Px(border_px),
                left: Val::Px(0.0),
                width: Val::Px(border_px),
                ..default()
            },
            GEN_EDGE_LEFT_U,
            1.0,
            tint,
        );
    }
    if let Some(v) = bsa.peek(paths::GEN_EDGE_RIGHT) {
        spawn_bsa_cropped_layer(
            p,
            v,
            Node {
                position_type: PositionType::Absolute,
                top: Val::Px(border_px),
                bottom: Val::Px(border_px),
                right: Val::Px(0.0),
                width: Val::Px(border_px),
                ..default()
            },
            GEN_EDGE_RIGHT_U,
            1.0,
            tint,
        );
    }
    for (path, u_frac, v_frac, l, r, t, b) in [
        (paths::GEN_TL, GEN_EDGE_LEFT_U, GEN_EDGE_TOP_V, Val::Px(0.0), Val::Auto, Val::Px(0.0), Val::Auto),
        (paths::GEN_TR, 52.0 / 64.0, GEN_EDGE_TOP_V, Val::Auto, Val::Px(0.0), Val::Px(0.0), Val::Auto),
        (paths::GEN_BL, GEN_EDGE_LEFT_U, GEN_EDGE_BOTTOM_V, Val::Px(0.0), Val::Auto, Val::Auto, Val::Px(0.0)),
        (paths::GEN_BR, GEN_EDGE_RIGHT_U, GEN_EDGE_BOTTOM_V, Val::Auto, Val::Px(0.0), Val::Auto, Val::Px(0.0)),
    ] {
        if let Some(c) = bsa.peek(path) {
            spawn_bsa_cropped_layer(
                p,
                c,
                Node {
                    position_type: PositionType::Absolute,
                    left: l,
                    right: r,
                    top: t,
                    bottom: b,
                    width: Val::Px(border_px),
                    height: Val::Px(border_px),
                    ..default()
                },
                u_frac,
                v_frac,
                tint,
            );
        }
    }
}

/// Spawn an authentic **Classic 2006 Oblivion BSA left-book shell** matching
/// `ref_01`, `ref_07`–`ref_12`, and `ref_16`–`ref_17`:
/// - Outer dark carved wood/bronze 9-slice frame (`GEN_EDGE_*` + `GEN_TL/TR/BL/BR`, ~12px visible)
/// - Real Oblivion BSA parchment sheet (`SHARED_PAPER_NO_TABS` / `GEN_CENTER`)
/// - Real centered ornamental top brass clasp (`MAIN_TOP_CLIP.dds`, cropped to painted bbox)
/// - Real horizontal & vertical bronze ink rules (`BORDER_H_1.dds`, `BORDER_V_1.dds`)
#[allow(clippy::too_many_arguments)]
pub fn spawn_bsa_book_shell<F>(
    p: &mut ChildSpawnerCommands,
    bsa: &OblivionBsaAssets,
    width: Val,
    height: Val,
    margin: UiRect,
    page_bg_path: &str,
    content: F,
) where
    F: FnOnce(&mut ChildSpawnerCommands),
{
    // Always lay down a full-bleed opaque parchment sheet (`SHARED_PAPER_NO_TABS` /
    // `GEN_CENTER`) instead of alpha-masked `MAIN_PAGE_*` tab cutouts so item columns,
    // scrollbars, and bottom bars never bleed through onto the 3D scene behind the book.
    let _ = page_bg_path;
    let bg_handle = bsa
        .peek(paths::SHARED_PAPER_NO_TABS)
        .or_else(|| bsa.peek(paths::GEN_CENTER))
        .or_else(|| bsa.peek(paths::SHARED_MAIN_BG_1));
    let has_bsa_bg = bg_handle.is_some();
    const OUTER_FRAME: f32 = 6.0;

    // Non-clipping outer wrapper so the top bronze clasp overlaps the slim worn leather rim.
    p.spawn(Node {
        width,
        height,
        max_height: Val::Px(820.0),
        margin,
        position_type: PositionType::Relative,
        flex_shrink: 0.0,
        ..default()
    })
    .with_children(|outer| {
        // Slimmer worn wood/bronze outer book frame matching `ref_01` / `ref_12` (`D125`).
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
                BackgroundColor(Color::srgb(0.22, 0.15, 0.08)),
            ))
            .with_children(|frame| {
                spawn_bsa_carved_frame_edges(
                    frame,
                    bsa,
                    OUTER_FRAME,
                    Color::srgb(0.88, 0.78, 0.64),
                );

                // Inner aged parchment sheet with crisp ink borders.
                frame
                    .spawn((
                        Node {
                            width: Val::Percent(100.0),
                            height: Val::Percent(100.0),
                            position_type: PositionType::Relative,
                            flex_direction: FlexDirection::Column,
                            justify_content: JustifyContent::SpaceBetween,
                            padding: UiRect::new(
                                Val::Px(10.0),
                                Val::Px(10.0),
                                Val::Px(22.0),
                                Val::Px(4.0),
                            ),
                            border: UiRect::all(Val::Px(1.0)),
                            overflow: Overflow::clip(),
                            ..default()
                        },
                        BorderColor::all(BORDER_WOOD),
                        BackgroundColor(if has_bsa_bg { Color::NONE } else { PAGE_FILL }),
                    ))
                    .with_children(|book| {
                        // Real aged parchment page sheet.
                        if let Some(bg) = bg_handle {
                            spawn_bsa_bg_layer(book, bg, Color::WHITE);
                        }

                        // Fine inner bronze horizontal & vertical ink borders.
                        if let Some(h) = bsa.peek(paths::BORDER_H_1) {
                            spawn_bsa_cropped_layer(
                                book,
                                h.clone(),
                                Node {
                                    position_type: PositionType::Absolute,
                                    left: Val::Px(0.0),
                                    right: Val::Px(0.0),
                                    top: Val::Px(0.0),
                                    height: Val::Px(4.0),
                                    ..default()
                                },
                                0.635,
                                0.5,
                                Color::WHITE,
                            );
                            spawn_bsa_cropped_layer(
                                book,
                                h,
                                Node {
                                    position_type: PositionType::Absolute,
                                    left: Val::Px(0.0),
                                    right: Val::Px(0.0),
                                    bottom: Val::Px(0.0),
                                    height: Val::Px(4.0),
                                    ..default()
                                },
                                0.635,
                                0.5,
                                Color::WHITE,
                            );
                        }

                        if let Some(v) = bsa.peek(paths::BORDER_V_1) {
                            book.spawn((
                                Node {
                                    position_type: PositionType::Absolute,
                                    left: Val::Px(0.0),
                                    top: Val::Px(0.0),
                                    bottom: Val::Px(0.0),
                                    width: Val::Px(6.0),
                                    ..default()
                                },
                                ImageNode {
                                    image_mode: NodeImageMode::Stretch,
                                    ..ImageNode::new(v.clone())
                                },
                                Pickable::IGNORE,
                            ));
                            book.spawn((
                                Node {
                                    position_type: PositionType::Absolute,
                                    right: Val::Px(0.0),
                                    top: Val::Px(0.0),
                                    bottom: Val::Px(0.0),
                                    width: Val::Px(6.0),
                                    ..default()
                                },
                                ImageNode {
                                    image_mode: NodeImageMode::Stretch,
                                    ..ImageNode::new(v)
                                },
                                Pickable::IGNORE,
                            ));
                        }

                        content(book);
                    });
            });

        // Authentic centered brass ornamental top clasp bar (`ref_01`, `ref_07`–`ref_12`, `ref_16`).
        // Cropped strictly to painted bbox `(0..588, 0..49)` so its central boss sits dead-center.
        if let Some(clip) = bsa.peek(paths::MAIN_TOP_CLIP) {
            spawn_bsa_cropped_layer(
                outer,
                clip,
                Node {
                    position_type: PositionType::Absolute,
                    left: Val::Percent(14.0),
                    width: Val::Percent(72.0),
                    top: Val::Px(-8.0),
                    height: Val::Px(26.0),
                    ..default()
                },
                MAIN_TOP_CLIP_UV.0,
                MAIN_TOP_CLIP_UV.1,
                Color::WHITE,
            );
        }
    });
}

/// Spawn an authentic vertical Oblivion parchment scrollbar (`SCROLL_UP`, `SCROLL_VERT`,
/// `SCROLL_MARKER`, `SCROLL_DOWN`) along the right edge of a scrollable list.
pub fn spawn_bsa_scrollbar(
    p: &mut ChildSpawnerCommands,
    bsa: &OblivionBsaAssets,
    total: usize,
    visible: usize,
    start: usize,
) {
    let thumb_pct = (visible as f32 / total.max(1) as f32).clamp(0.18, 1.0)*100.;
    let top_pct = start as f32 / total.saturating_sub(visible).max(1) as f32 * (100.-thumb_pct);

    p.spawn(Node {
        width: Val::Px(18.0),
        height: Val::Percent(100.0),
        flex_direction: FlexDirection::Column,
        align_items: AlignItems::Center,
        justify_content: JustifyContent::SpaceBetween,
        flex_shrink: 0.0,
        padding: UiRect::vertical(Val::Px(2.0)),
        ..default()
    })
    .insert(bevy::ui::RelativeCursorPosition::default())
    .with_children(|sb| {
        if let Some(up) = bsa.peek(paths::SCROLL_UP) {
            spawn_bsa_image(sb, up, Val::Px(16.0), Val::Px(16.0), Color::WHITE);
        }
        sb.spawn(Node {
            width: Val::Px(16.0),
            flex_grow: 1.0,
            min_height: Val::Px(24.0),
            position_type: PositionType::Relative,
            align_items: AlignItems::Center,
            justify_content: JustifyContent::Center,
            ..default()
        })
        .insert((bevy::ui::RelativeCursorPosition::default(),
            super::list_scroll::Rail {total,visible,start, thumb: thumb_pct/100. }))
        .with_children(|track| {
            if let Some(line) = bsa.peek(paths::SCROLL_VERT) {
                track.spawn((
                    Node {
                        position_type: PositionType::Absolute,
                        left: Val::Px(0.0),
                        width: Val::Px(16.0),
                        top: Val::Px(0.0),
                        bottom: Val::Px(0.0),
                        ..default()
                    },
                    ImageNode {
                        image_mode: NodeImageMode::Stretch,
                        ..ImageNode::new(line)
                    },
                    Pickable::IGNORE,
                ));
            }
            if let Some(marker) = bsa.peek(paths::SCROLL_MARKER) {
                track.spawn((
                    super::retained::Thumb,
                    Node {
                        position_type: PositionType::Absolute,
                        left: Val::Px(0.0),
                        width: Val::Px(16.0),
                        top: Val::Percent(top_pct),
                        height: Val::Percent(thumb_pct.max(18.0)),
                        ..default()
                    },
                    ImageNode {
                        image_mode: NodeImageMode::Stretch,
                        ..ImageNode::new(marker)
                    },
                    Pickable::IGNORE,
                ));
            }
        });
        if let Some(down) = bsa.peek(paths::SCROLL_DOWN) {
            spawn_bsa_image(sb, down, Val::Px(16.0), Val::Px(16.0), Color::WHITE);
        }
    });
}

/// Spawn an authentic floating Oblivion parchment hover tooltip card matching `ref_17.jpg`:
/// `MAGIC_POPUP_BG` + `MAGIC_POPUP_EDGE_H` (top/bottom) + `MAGIC_POPUP_EDGE_V` (left/right)
/// + `MAGIC_POPUP_CORNER` (all 4 corners).
pub fn spawn_bsa_popup_card<F>(
    p: &mut ChildSpawnerCommands,
    bsa: &OblivionBsaAssets,
    width_px: f32,
    left: Val,
    top: Val,
    content: F,
) where
    F: FnOnce(&mut ChildSpawnerCommands),
{
    spawn_bsa_popup_card_node(
        p,
        bsa,
        Node {
            position_type: PositionType::Absolute,
            left,
            top,
            width: Val::Px(width_px),
            flex_direction: FlexDirection::Column,
            padding: UiRect::all(Val::Px(14.0)),
            row_gap: Val::Px(5.0),
            overflow: Overflow::clip(),
            ..default()
        },
        content,
    );
}

/// Right/bottom-anchored variant of [`spawn_bsa_popup_card`] used by Remastered Inventory
/// so the item info popout sits cleanly in the bottom-right corner without covering the
/// centered right-side 3D character preview (`111-ref_02`).
pub fn spawn_bsa_popup_card_right<F>(
    p: &mut ChildSpawnerCommands,
    bsa: &OblivionBsaAssets,
    width_px: f32,
    right: Val,
    bottom: Val,
    content: F,
) where
    F: FnOnce(&mut ChildSpawnerCommands),
{
    spawn_bsa_popup_card_node(
        p,
        bsa,
        Node {
            position_type: PositionType::Absolute,
            right,
            bottom,
            width: Val::Px(width_px),
            flex_direction: FlexDirection::Column,
            padding: UiRect::all(Val::Px(14.0)),
            row_gap: Val::Px(5.0),
            overflow: Overflow::clip(),
            ..default()
        },
        content,
    );
}

fn spawn_bsa_popup_card_node<F>(
    p: &mut ChildSpawnerCommands,
    bsa: &OblivionBsaAssets,
    node: Node,
    content: F,
) where
    F: FnOnce(&mut ChildSpawnerCommands),
{
    let bg = bsa.peek(paths::MAGIC_POPUP_BG);
    let has_bg = bg.is_some();
    const EDGE: f32 = 8.0;

    p.spawn((
        node,
        BackgroundColor(if has_bg { Color::NONE } else { PAGE_HIGHLIGHT }),
        ZIndex(20),
        Pickable::IGNORE,
    ))
    .with_children(|pop| {
        if let Some(tex) = bg {
            spawn_bsa_bg_layer(pop, tex, Color::WHITE);
        }
        if let Some(h) = bsa.peek(paths::MAGIC_POPUP_EDGE_H) {
            for (t, b) in [(Val::Px(0.0), Val::Auto), (Val::Auto, Val::Px(0.0))] {
                pop.spawn((
                    Node {
                        position_type: PositionType::Absolute,
                        left: Val::Px(EDGE),
                        right: Val::Px(EDGE),
                        top: t,
                        bottom: b,
                        height: Val::Px(EDGE),
                        ..default()
                    },
                    ImageNode {
                        image_mode: NodeImageMode::Stretch,
                        ..ImageNode::new(h.clone())
                    },
                    Pickable::IGNORE,
                ));
            }
        }
        if let Some(v) = bsa.peek(paths::MAGIC_POPUP_EDGE_V) {
            for (l, r) in [(Val::Px(0.0), Val::Auto), (Val::Auto, Val::Px(0.0))] {
                pop.spawn((
                    Node {
                        position_type: PositionType::Absolute,
                        top: Val::Px(EDGE),
                        bottom: Val::Px(EDGE),
                        left: l,
                        right: r,
                        width: Val::Px(EDGE),
                        ..default()
                    },
                    ImageNode {
                        image_mode: NodeImageMode::Stretch,
                        ..ImageNode::new(v.clone())
                    },
                    Pickable::IGNORE,
                ));
            }
        }
        if let Some(corner) = bsa.peek(paths::MAGIC_POPUP_CORNER) {
            for (l, r, t, b) in [
                (Val::Px(0.0), Val::Auto, Val::Px(0.0), Val::Auto),
                (Val::Auto, Val::Px(0.0), Val::Px(0.0), Val::Auto),
                (Val::Px(0.0), Val::Auto, Val::Auto, Val::Px(0.0)),
                (Val::Auto, Val::Px(0.0), Val::Auto, Val::Px(0.0)),
            ] {
                pop.spawn((
                    Node {
                        position_type: PositionType::Absolute,
                        left: l,
                        right: r,
                        top: t,
                        bottom: b,
                        width: Val::Px(EDGE),
                        height: Val::Px(EDGE),
                        ..default()
                    },
                    ImageNode {
                        image_mode: NodeImageMode::Stretch,
                        ..ImageNode::new(corner.clone())
                    },
                    Pickable::IGNORE,
                ));
            }
        }
        content(pop);
    });
}

/// Spawn a subtle decorative popup horizontal divider (`MAGIC_POPUP_DIVIDER`).
pub fn spawn_bsa_popup_divider(p: &mut ChildSpawnerCommands, bsa: &OblivionBsaAssets) {
    if let Some(div) = bsa.peek(paths::MAGIC_POPUP_DIVIDER) {
        p.spawn((
            Node {
                width: Val::Percent(100.0),
                height: Val::Px(5.0),
                flex_shrink: 0.0,
                ..default()
            },
            ImageNode {
                image_mode: NodeImageMode::Stretch,
                ..ImageNode::new(div)
            },
            Pickable::IGNORE,
        ));
    } else {
        spawn_rule(p);
    }
}

/// Spawn a small cropped blue/gold ornamental flourish (`DECOR_BLUE_*` or `STAT_TITLE_*`).
fn spawn_cropped_flourish(
    p: &mut ChildSpawnerCommands,
    bsa: &OblivionBsaAssets,
    primary_path: &str,
    fallback_path: &str,
    w_px: f32,
    h_px: f32,
) {
    if let Some(tex) = bsa.peek(primary_path).or_else(|| bsa.peek(fallback_path)) {
        spawn_bsa_cropped_layer(
            p,
            tex,
            Node {
                width: Val::Px(w_px),
                height: Val::Px(h_px),
                flex_shrink: 0.0,
                ..default()
            },
            DECOR_FLOURISH_UV.0,
            DECOR_FLOURISH_UV.1,
            Color::WHITE,
        );
    }
}

/// Spawn an authentic section title strip flanked by thin divider rules and cropped
/// Oblivion blue/gold flourishes (`STAT_TITLE_LEFT` / `STAT_TITLE_RIGHT`).
pub fn spawn_bsa_title_banner(
    p: &mut ChildSpawnerCommands,
    bsa: &OblivionBsaAssets,
    kit: &OblivionUiKit,
    title: &str,
    size_u: f32,
) {
    p.spawn(Node {
        width: Val::Percent(100.0),
        justify_content: JustifyContent::Center,
        align_items: AlignItems::Center,
        column_gap: Val::Px(6.0),
        flex_shrink: 0.0,
        ..default()
    })
    .with_children(|row| {
        row.spawn((
            Node {
                flex_grow: 1.0,
                height: Val::Px(1.0),
                min_width: Val::Px(12.0),
                ..default()
            },
            BackgroundColor(INK_ROYAL_BLUE.with_alpha(0.35)),
        ));
        spawn_cropped_flourish(
            row,
            bsa,
            paths::DECOR_BLUE_LEFT,
            paths::STAT_TITLE_LEFT,
            18.0,
            10.0,
        );
        spawn_title(row, kit, title, size_u, INK_ROYAL_BLUE);
        spawn_cropped_flourish(
            row,
            bsa,
            paths::DECOR_BLUE_RIGHT,
            paths::STAT_TITLE_RIGHT,
            18.0,
            10.0,
        );
        row.spawn((
            Node {
                flex_grow: 1.0,
                height: Val::Px(1.0),
                min_width: Val::Px(12.0),
                ..default()
            },
            BackgroundColor(INK_ROYAL_BLUE.with_alpha(0.35)),
        ));
    });
}

/// Spawn an authentic classic inventory section header strip matching `ref_01.jpg`:
/// centered royal-blue ink title (`Apparel`, `Weapons`, `Alchemy`, `Misc`, `All`)
/// flanked by thin horizontal rules and cropped blue flourishes (`DECOR_BLUE_LEFT` /
/// `DECOR_BLUE_RIGHT`), with right-aligned small column sort icons.
pub fn spawn_bsa_inv_header(
    p: &mut ChildSpawnerCommands,
    bsa: &OblivionBsaAssets,
    _header_tex_path: &str,
    label: &str,
    column_icons: &[&str],
) -> Entity {
    let mut title = None;
    p.spawn(Node {
        width: Val::Percent(100.0),
        height: Val::Px(32.0),
        justify_content: JustifyContent::SpaceBetween,
        align_items: AlignItems::Center,
        padding: UiRect::horizontal(Val::Px(6.0)),
        column_gap: Val::Px(8.0),
        flex_shrink: 0.0,
        ..default()
    })
    .with_children(|hdr| {
        hdr.spawn(Node {
            flex_grow: 1.0,
            align_items: AlignItems::Center,
            justify_content: JustifyContent::Center,
            column_gap: Val::Px(6.0),
            ..default()
        })
        .with_children(|center| {
            center.spawn((
                Node {
                    flex_grow: 1.0,
                    height: Val::Px(1.5),
                    min_width: Val::Px(10.0),
                    ..default()
                },
                BackgroundColor(INK_ROYAL_BLUE.with_alpha(0.45)),
            ));
            spawn_cropped_flourish(
                center,
                bsa,
                paths::DECOR_BLUE_LEFT,
                paths::STAT_TITLE_LEFT,
                20.0,
                11.0,
            );
            title = Some(center.spawn((body_text(label, 16., INK_ROYAL_BLUE), Pickable::IGNORE)).id());
            spawn_cropped_flourish(
                center,
                bsa,
                paths::DECOR_BLUE_RIGHT,
                paths::STAT_TITLE_RIGHT,
                20.0,
                11.0,
            );
            center.spawn((
                Node {
                    flex_grow: 1.0,
                    height: Val::Px(1.5),
                    min_width: Val::Px(10.0),
                    ..default()
                },
                BackgroundColor(INK_ROYAL_BLUE.with_alpha(0.45)),
            ));
        });

        hdr.spawn(Node {
            align_items: AlignItems::Center,
            column_gap: Val::Px(14.0),
            padding: UiRect::right(Val::Px(4.0)),
            flex_shrink: 0.0,
            ..default()
        })
        .with_children(|cols| {
            for icon_path in column_icons {
                if let Some(icon) = bsa.peek(icon_path) {
                    spawn_bsa_image(cols, icon, Val::Px(22.0), Val::Px(22.0), Color::WHITE);
                }
            }
        });
    });
    title.expect("inventory header title")
}

/// Spawn one authentic bottom icon tab tile (`TAB_SEL_ON` / `TAB_SEL_OFF` + 64×64 icon DDS)
/// with individual worn parchment edges and the active leaf visually joined to the page.
pub fn spawn_bsa_tab_icon_tile(
    p: &mut ChildSpawnerCommands,
    bsa: &OblivionBsaAssets,
    icon_path: &str,
    active: bool,
    fallback_label: &str,
    marker: impl Component,
    on_click: impl FnOnce(&mut EntityCommands),
) {
    let bg_tex = bsa.peek(if active { paths::TAB_SEL_ON } else { paths::TAB_SEL_OFF });
    let mut ec = p.spawn((
        Node {
            flex_grow: 1.0,
            height: Val::Px(48.0),
            position_type: PositionType::Relative,
            align_items: AlignItems::Center,
            justify_content: JustifyContent::Center,
            overflow: Overflow::clip(),
            margin: UiRect::horizontal(Val::Px(1.5)),
            border: UiRect::new(
                Val::Px(1.2),
                Val::Px(1.2),
                Val::Px(if active { 0.0 } else { 1.5 }),
                Val::Px(1.5),
            ),
            border_radius: BorderRadius::new(
                Val::Px(0.0),
                Val::Px(0.0),
                Val::Px(4.0),
                Val::Px(4.0),
            ),
            ..default()
        },
        BorderColor::all(if active {
            GOLD_ACCENT.with_alpha(0.92)
        } else {
            BORDER_BRONZE.with_alpha(0.68)
        }),
        BackgroundColor(if bg_tex.is_some() {
            Color::NONE
        } else if active {
            PAGE_HIGHLIGHT
        } else {
            PAGE_EDGE
        }),
        marker,
        Pickable::default(),
    ));
    ec.with_children(|tile| {
        if let Some(bg) = bg_tex {
            spawn_bsa_bg_layer(tile, bg, Color::WHITE);
        }
        if let Some(icon) = bsa.peek(icon_path) {
            spawn_bsa_image(
                tile,
                icon,
                Val::Px(38.0),
                Val::Px(38.0),
                if active {
                    Color::WHITE
                } else {
                    Color::srgba(0.84, 0.78, 0.68, 0.88)
                },
            );
        } else {
            tile.spawn(body_text(
                fallback_label,
                12.5,
                if active { CRIMSON } else { INK_DARK },
            ));
        }
    });
    on_click(&mut ec);
}

/// Clickable hit target on the integrated bottom HUD dock inside the Oblivion journal
/// (Health/Magicka/Fatigue bars = Stats, Weapon = Inventory, Spell = Magic, Compass = Map/Quests).
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub struct HudDockTabButton(pub super::OblivionTab);

/// Integrated **Oblivion bottom HUD dock** framed inside the real carved bronze
/// `HUD_FRAME` bezel (matching `ref_01`, `ref_07`–`ref_12`, `ref_16`–`ref_17`):
/// - Real cropped `HUD_FRAME` (`761x90` inside `1024x128`) with riveted brass end-caps
/// - Cropped `HUD_BACK` backing behind the transparent bars, weapon, spell, and compass bays
/// - Real `HUD_RIBBON_HP_{EMPTY,FULL}`, `HUD_RIBBON_MP_{EMPTY,FULL}`, `HUD_RIBBON_FP_{EMPTY,FULL}`
/// - Equipped Weapon & Active Spell medallions centered in the sculpted circular sockets
/// - Widened `768 px = 360°` scrolling Compass strip inside the right bay
#[allow(clippy::too_many_arguments)]
pub fn spawn_bsa_hud_dock(
    p: &mut ChildSpawnerCommands,
    bsa: &OblivionBsaAssets,
    hp_frac: f32,
    mp_frac: f32,
    fp_frac: f32,
    weapon_icon: Option<Handle<Image>>,
    spell_icon: Option<Handle<Image>>,
    heading_rad: f32,
) {
    let has_frame = bsa.peek(paths::HUD_FRAME).is_some();
    let frame_bg = bsa.peek(paths::HUD_BACK);

    // Painted `hud_frame.dds` aspect is 760:86 (~8.84:1); 60px fills the ~530px book bottom crisply.
    p.spawn((
        Node {
            width: Val::Percent(100.0),
            height: Val::Px(60.0),
            position_type: PositionType::Relative,
            flex_shrink: 0.0,
            overflow: Overflow::clip(),
            ..default()
        },
        BackgroundColor(if has_frame || frame_bg.is_some() {
            Color::NONE
        } else {
            PAGE_EDGE
        }),
    ))
    .with_children(|dock| {
        // Cropped dark backing strictly behind the transparent bay openings.
        if let Some(bg) = frame_bg {
            spawn_bsa_cropped_layer(
                dock,
                bg,
                Node {
                    position_type: PositionType::Absolute,
                    left: Val::Percent(8.5),
                    right: Val::Percent(8.5),
                    top: Val::Percent(13.0),
                    bottom: Val::Percent(13.0),
                    ..default()
                },
                HUD_BACK_UV.0,
                HUD_BACK_UV.1,
                Color::srgba(1.0, 1.0, 1.0, 0.94),
            );
        }

        // Left bay (`11.3%..32.9%`, `y=15.1%..84.9%`): 3 stacked classic HP / MP / FP ribbons.
        dock.spawn((
            Node {
                position_type: PositionType::Absolute,
                left: Val::Percent(11.4),
                width: Val::Percent(21.4),
                top: Val::Percent(17.0),
                height: Val::Percent(66.0),
                flex_direction: FlexDirection::Column,
                justify_content: JustifyContent::SpaceBetween,
                ..default()
            },
            ZIndex(1),
            Pickable::IGNORE,
        ))
        .with_children(|bars| {
            spawn_bsa_ribbon_meter(
                bars,
                bsa,
                paths::HUD_RIBBON_HP_EMPTY,
                paths::HUD_RIBBON_HP_FULL,
                hp_frac,
                11.0,
            );
            spawn_bsa_ribbon_meter(
                bars,
                bsa,
                paths::HUD_RIBBON_MP_EMPTY,
                paths::HUD_RIBBON_MP_FULL,
                mp_frac,
                11.0,
            );
            spawn_bsa_ribbon_meter(
                bars,
                bsa,
                paths::HUD_RIBBON_FP_EMPTY,
                paths::HUD_RIBBON_FP_FULL,
                fp_frac,
                11.0,
            );
        });

        // Center circular sockets (`x=44.35%` Weapon, `x=55.95%` Active Spell).
        for (center_x_pct, center_y_pct, icon_opt, fallback) in [
            (44.35, 50.6, weapon_icon, paths::HUD_DEFAULT_WEAPON),
            (55.95, 50.0, spell_icon, paths::HUD_DEFAULT_MAGIC),
        ] {
            const SOCKET_SZ: f32 = 34.0;
            dock.spawn((
                Node {
                    position_type: PositionType::Absolute,
                    left: Val::Percent(center_x_pct),
                    top: Val::Percent(center_y_pct),
                    margin: UiRect::new(
                        Val::Px(-SOCKET_SZ * 0.5),
                        Val::Auto,
                        Val::Px(-SOCKET_SZ * 0.5),
                        Val::Auto,
                    ),
                    width: Val::Px(SOCKET_SZ),
                    height: Val::Px(SOCKET_SZ),
                    align_items: AlignItems::Center,
                    justify_content: JustifyContent::Center,
                    overflow: Overflow::clip(),
                    ..default()
                },
                ZIndex(1),
                Pickable::IGNORE,
            ))
            .with_children(|slot| {
                if let Some(h) = icon_opt.or_else(|| bsa.peek(fallback)) {
                    spawn_bsa_image(slot, h, Val::Px(28.0), Val::Px(28.0), Color::WHITE);
                }
            });
        }

        // Right bay (`67.5%..89.3%`, `y=15.1%..84.9%`): Calibrated Oblivion compass strip.
        // Uses the exact `768 px = 360°` periodicity of `hud_compass_face.dds` so cardinal
        // letters sit cleanly spaced (~90° arc) with zero crowding or overlapping ticks.
        dock.spawn((
            Node {
                position_type: PositionType::Absolute,
                left: Val::Percent(67.6),
                width: Val::Percent(21.6),
                top: Val::Percent(15.5),
                height: Val::Percent(69.0),
                align_items: AlignItems::Center,
                justify_content: JustifyContent::Center,
                overflow: Overflow::clip(),
                ..default()
            },
            ZIndex(1),
            Pickable::IGNORE,
        ))
        .with_children(|compass| {
            if let Some(face) = bsa.peek(paths::HUD_COMPASS_FACE) {
                // Exact pixel sub-rect on `hud_compass_face.dds` (2048×64, `768 px = 360°`,
                // `N` centered at `x = 768`). Using `ImageNode::rect` avoids extreme `%`
                // overflow clipping quirks and renders `NW  N  NE` cleanly spaced.
                const TEX_W: f32 = 2048.0;
                const TEX_H: f32 = 64.0;
                const CYCLE_PX: f32 = 768.0;
                const VISIBLE_PX: f32 = 220.0; // ~103° arc
                let norm = if heading_rad.is_finite() {
                    heading_rad.rem_euclid(std::f32::consts::TAU) / std::f32::consts::TAU
                } else {
                    0.0
                };
                let center_x = CYCLE_PX + norm * CYCLE_PX;
                let x_min = (center_x - VISIBLE_PX * 0.5).clamp(0.0, TEX_W - VISIBLE_PX);
                let x_max = (x_min + VISIBLE_PX).min(TEX_W);
                compass.spawn((
                    Node {
                        width: Val::Percent(100.0),
                        height: Val::Px(34.0),
                        align_self: AlignSelf::FlexEnd,
                        ..default()
                    },
                    ImageNode {
                        rect: Some(Rect::new(x_min, 0.0, x_max, TEX_H)),
                        image_mode: NodeImageMode::Stretch,
                        ..ImageNode::new(face)
                    },
                    Pickable::IGNORE,
                ));
            } else {
                compass.spawn((
                    body_text(cardinal_label(heading_rad), 12.5, INK_DARK),
                    Pickable::IGNORE,
                ));
            }
        });

        // Carved bronze bezel overlaid on top (`ZIndex(3)`) so riveted end-caps and
        // circular socket rims frame every bay cleanly without clipping or peeking.
        if let Some(frame) = bsa.peek(paths::HUD_FRAME) {
            dock.spawn((
                Node {
                    position_type: PositionType::Absolute,
                    left: Val::Px(0.0),
                    top: Val::Px(0.0),
                    width: Val::Percent(100.0),
                    height: Val::Percent(100.0),
                    overflow: Overflow::clip(),
                    ..default()
                },
                ZIndex(3),
                Pickable::IGNORE,
            ))
            .with_children(|clip| {
                clip.spawn((
                    Node {
                        position_type: PositionType::Absolute,
                        left: Val::Px(0.0),
                        top: Val::Px(0.0),
                        width: Val::Percent(100.0 / HUD_FRAME_UV.0),
                        height: Val::Percent(100.0 / HUD_FRAME_UV.1),
                        ..default()
                    },
                    ImageNode {
                        color: Color::WHITE,
                        image_mode: NodeImageMode::Stretch,
                        ..ImageNode::new(frame)
                    },
                    Pickable::IGNORE,
                ));
            });
        }

        // Clickable transparent hit regions above the bezel (`ZIndex(4)`) so clicking the
        // 4 dock bays switches between Stats (vitals), Inventory (weapon), Magic (spell),
        // and Map/Quests (compass).
        for (left_pct, width_pct, tab) in [
            (10.5_f32, 23.0_f32, super::OblivionTab::Stats),
            (39.0_f32, 10.5_f32, super::OblivionTab::Inventory),
            (50.5_f32, 10.5_f32, super::OblivionTab::Magic),
            (66.5_f32, 23.5_f32, super::OblivionTab::JournalMap),
        ] {
            dock.spawn((
                Node {
                    position_type: PositionType::Absolute,
                    left: Val::Percent(left_pct),
                    width: Val::Percent(width_pct),
                    top: Val::Percent(8.0),
                    height: Val::Percent(84.0),
                    ..default()
                },
                ZIndex(4),
                nvf_play::ui_pointer::Button,
                HudDockTabButton(tab),
                Pickable::default(),
            ))
            .observe(super::on_dock_tab_click);
        }
    });
}

#[cfg(test)]
pub(crate) mod identity_tests {
    use super::*;

    pub(crate) fn bitmap(app: &mut App) {
        app.init_resource::<Assets<Image>>();
        let image = app.world_mut().resource_mut::<Assets<Image>>().add(Image::default());
        let mut font = plain_font(20., 0.);
        for glyph in &mut font.glyphs {
            glyph.width = 9.;
            glyph.height = 17.;
            glyph.uv = [0., 0., 1., 1.];
        }
        app.insert_resource(OblivionUiKit {
            loaded: true,
            header_face: Some(Face { font, image: Some((image, Vec2::splat(128.))), vector: None }),
            ..default()
        }).add_systems(PostUpdate, draw_serif_labels);
    }

    pub(crate) fn ids(w: &mut World) -> Vec<Entity> {
        let mut ids: Vec<_> = w.query_filtered::<Entity, With<SerifLabel>>().iter(w).collect();
        ids.sort();
        assert!(!ids.is_empty());
        ids
    }

    pub(crate) fn glyphs(w: &mut World) -> Vec<(Entity, AssetId<Image>)> {
        let mut images: Vec<_> = w.query::<(Entity, &ImageNode)>().iter(w)
            .map(|(e, n)| (e, n.image.id())).collect();
        images.sort_by_key(|p| p.0);
        assert!(!images.is_empty());
        images
    }

    type Runs = std::collections::BTreeMap<Entity, (String, Vec<(Entity, AssetId<Image>)>)>;

    pub(crate) fn unchanged(w: &mut World) -> Runs {
        w.query::<(Entity, &SerifLabel)>().iter(w).map(|(id, l)| {
            let mut stack = vec![id];
            let mut glyphs = vec![];
            while let Some(e) = stack.pop() {
                if let Some(n) = w.get::<ImageNode>(e) { glyphs.push((e, n.image.id())); }
                if let Some(children) = w.get::<Children>(e) { stack.extend(children.iter()); }
            }
            (id, (l.text.clone(), glyphs))
        }).collect()
    }

    pub(crate) fn check(w: &mut World, before: Runs) {
        let now = unchanged(w);
        assert!(!before.is_empty());
        assert!(before.keys().eq(now.keys()));
        let mut compared = 0;
        for (e, (text, glyphs)) in before {
            if text == now[&e].0 {
                compared += glyphs.len();
                assert_eq!(glyphs, now[&e].1);
            }
        }
        assert!(compared > 0);
    }

    #[test]
    fn t100_tint_preserves_glyphs_and_shadows() {
        let mut app = App::new();
        bitmap(&mut app);
        let id = app.world_mut().spawn(body_text("Été", 16., Color::WHITE)).id();
        app.update();
        let before = glyphs(app.world_mut());
        app.world_mut().get_mut::<SerifLabel>(id).unwrap().color = BRASS;
        app.update();
        assert_eq!(before, glyphs(app.world_mut()));
        let w = app.world_mut();
        assert!(w.query::<&ImageNode>().iter(w).any(|n| n.color == BRASS));
        assert!(w.query::<&ImageNode>().iter(w).any(|n| n.color == Color::srgba(0.,0.,0.,0.28)));
    }
}

#[cfg(test)]
#[test]
fn t100_long_message_has_inner_margins() {
        use bevy::app::{HierarchyPropagatePlugin, PropagateSet, TaskPoolPlugin};
        use bevy::camera::{ComputedCameraValues, RenderTargetInfo};
        use bevy::text::{FontCx, RemSize, ScaleCx, TextPipeline};
        use bevy::ui::{ComputedUiRenderTargetInfo, UiScale, ui_layout_system,
            ui_surface::UiSurface, update::propagate_ui_target_cameras};

        for (width, height) in [(1280, 720), (800, 600), (640, 360)] {
            let mut app = App::new();
            app.add_plugins(TaskPoolPlugin::default())
                .add_plugins(HierarchyPropagatePlugin::<ComputedUiTargetCamera>::new(PostUpdate))
                .add_plugins(HierarchyPropagatePlugin::<ComputedUiRenderTargetInfo>::new(PostUpdate))
                .init_resource::<UiScale>().init_resource::<UiSurface>()
                .init_resource::<TextPipeline>().init_resource::<FontCx>()
                .init_resource::<RemSize>().init_resource::<ScaleCx>()
                .init_resource::<Assets<Image>>()
                .add_systems(PostUpdate, (propagate_ui_target_cameras, ui_layout_system).chain())
                .configure_sets(PostUpdate, PropagateSet::<ComputedUiTargetCamera>::default()
                    .after(propagate_ui_target_cameras).before(ui_layout_system))
                .configure_sets(PostUpdate, PropagateSet::<ComputedUiRenderTargetInfo>::default()
                    .after(propagate_ui_target_cameras).before(ui_layout_system));
            identity_tests::bitmap(&mut app);

            let world = app.world_mut();
            // PointerTraversal queries optional Window components even on a headless target.
            world.register_component::<Window>();
            let camera = world.spawn((Camera2d, Camera {
                computed: ComputedCameraValues {
                    target_info: Some(RenderTargetInfo {
                        physical_size: UVec2::new(width, height), scale_factor: 1.0,
                    }),
                    ..default()
                },
                ..default()
            })).id();

            let text = "Un message beaucoup plus long que la ligne de ce parchemin. ".repeat(3);
            let view = super::submenus::MessageBoxView { body: text.clone(), ..default() };
            world.commands().spawn((Node {
                width: percent(100), height: percent(100), justify_content: JustifyContent::Center,
                align_items: AlignItems::Center, ..default()
            }, UiTargetCamera(camera))).with_children(|root| {
                super::submenus::spawn_message_box_bsa_with_buttons(root, &default(), &default(), &view, |_| {});
            });
            world.flush();
            app.update();
            app.update();
            let world = app.world_mut();
            let mut rows = std::collections::BTreeSet::new();
            let mut count = 0;
            let half = (width as f32 * 0.94).min(540.) * 0.5 - 40.;
            for (ink, node, transform) in world.query::<(&SerifInk, &ComputedNode, &UiGlobalTransform)>().iter(world) {
                if !ink.0 { continue; }
                let p = transform.to_scale_angle_translation().2;
                assert!(node.size().x > 0.);
                assert!((p.x - width as f32 / 2.).abs() + node.size().x * 0.5 <= half, "{width}: {p:?}");
                rows.insert(p.y.round() as i32);
                count += 1;
            }
            assert_eq!(count, text.split_whitespace().map(str::len).sum::<usize>());
            assert!(rows.len() >= 2);
        }
}

#[test]
fn t130_resize_refreshes_bitmap_metrics_without_replacing_the_button() {
    use bevy::window::PrimaryWindow;
    let mut app = App::new();
    identity_tests::bitmap(&mut app);
    app.add_systems(PreUpdate, nvf_play::interface::follow_view);
    let window = app.world_mut().spawn((Window::default(), PrimaryWindow)).id();
    let label = app
        .world_mut()
        .spawn(body_text("Photo Mode", 16., INK_DARK).single_line())
        .id();
    let mut previous = None;
    for (w, h) in [(800, 600), (1920, 1080), (1024, 768)] {
        app.world_mut()
            .get_mut::<Window>(window)
            .unwrap()
            .resolution
            .set_physical_resolution(w, h);
        app.update();
        let world = app.world_mut();
        let layout = world.get::<SerifLayout>(label).unwrap();
        assert_eq!(layout.viewport.0, h as f32);
        let ids = identity_tests::glyphs(world);
        assert_ne!(previous.as_ref(), Some(&ids));
        previous = Some(ids.clone());
        app.update();
        assert_eq!(identity_tests::glyphs(app.world_mut()), ids);
    }
}
