//! Authentic TES IV: Oblivion 8-slot brass Hotkey Wheel matching `ref_13.jpg`.
//!
//! Uses verified Gate-2 BSA textures:
//! - `textures\menus\quick-keys\background_paper.dds` (`WHEEL_PAPER`)
//! - `textures\menus\quick-keys\metal_wheel.dds` (`WHEEL_METAL`)
//! - `textures\menus\quick-keys\pc_background_paper_numbers.dds` (`WHEEL_NUMBERS`)
//! - `textures\menus\quick-keys\selector.dds` (`WHEEL_SELECTOR`)
//!
//! Toggle with **`H`** while Inventory or Magic is open. Assign the currently
//! selected item or spell with **`1`–`8`** or by clicking any of the 8 wheel slots.

use super::assets::{paths, spawn_bsa_bg_layer, spawn_bsa_image, OblivionBsaAssets};
use super::style::{body_text, INK_ROYAL_BLUE, PAGE_HIGHLIGHT};
use bevy::prelude::*;
use fnv_sim::FormId;
use std::f32::consts::{FRAC_PI_2, FRAC_PI_4, TAU};

/// Total quick-key slots on the Oblivion brass wheel (keys `1`–`8`).
pub const WHEEL_SLOTS: usize = 8;

/// One item or spell assigned to a brass Hotkey Wheel slot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HotkeyEntry {
    Item {
        id: FormId,
        name: String,
        icon_path: Option<String>,
    },
    Spell {
        id: FormId,
        name: String,
        icon_path: String,
    },
}

impl HotkeyEntry {
    pub fn id(&self) -> FormId {
        match self {
            Self::Item { id, .. } | Self::Spell { id, .. } => *id,
        }
    }

    pub fn name(&self) -> &str {
        match self {
            Self::Item { name, .. } | Self::Spell { name, .. } => name.as_str(),
        }
    }

    pub fn icon_path(&self) -> &str {
        match self {
            Self::Item {
                icon_path: Some(p), ..
            } => p.as_str(),
            Self::Item {
                icon_path: None, ..
            } => paths::DEFAULT_WEAPON_ICON,
            Self::Spell { icon_path, .. } => icon_path.as_str(),
        }
    }
}

/// Resource storing the open/closed state, active wedge highlight, and 8 assigned slots.
#[derive(Resource, Clone, Debug)]
pub struct HotkeyWheelState {
    pub open: bool,
    pub selected_slot: usize,
    pub slots: [Option<HotkeyEntry>; WHEEL_SLOTS],
}

impl Default for HotkeyWheelState {
    fn default() -> Self {
        Self {
            open: false,
            selected_slot: 0,
            slots: std::array::from_fn(|_| None),
        }
    }
}

impl HotkeyWheelState {
    pub fn toggle(&mut self) {
        self.open = !self.open;
    }

    pub fn assign(&mut self, slot: usize, entry: HotkeyEntry) {
        let idx = slot % WHEEL_SLOTS;
        self.slots[idx] = Some(entry);
        self.selected_slot = idx;
    }

    pub fn clear(&mut self, slot: usize) {
        let idx = slot % WHEEL_SLOTS;
        self.slots[idx] = None;
    }

    pub fn selected_entry(&self) -> Option<&HotkeyEntry> {
        self.slots.get(self.selected_slot % WHEEL_SLOTS)?.as_ref()
    }
}

/// Clock angle in radians (screen Y-down coordinates) for slot `0..8`.
/// Slot `0` (key `1`) sits straight up at 12 o'clock (`-PI/2`), advancing clockwise
/// in 45° (`PI/4`) increments to match `ref_13.jpg`.
pub fn slot_angle_rad(slot: usize) -> f32 {
    let idx = (slot % WHEEL_SLOTS) as f32;
    (idx * FRAC_PI_4 - FRAC_PI_2).rem_euclid(TAU)
}

/// Center `(dx, dy)` offset in pixels relative to the wheel center for slot `0..8`.
pub fn slot_center_offset(slot: usize, radius_px: f32) -> (f32, f32) {
    let angle = slot_angle_rad(slot);
    (angle.cos() * radius_px, angle.sin() * radius_px)
}

/// Clickable marker for each of the 8 brass Hotkey Wheel slots.
#[derive(Component, Clone, Copy, Debug)]
pub struct HotkeySlotButton(pub usize);

/// Render the authentic 8-slot brass Hotkey Wheel beside the left parchment book
/// (matching `ref_13.jpg`).
pub fn draw_hotkey_wheel(
    p: &mut ChildSpawnerCommands,
    bsa: &OblivionBsaAssets,
    wheel: &HotkeyWheelState,
    slot_icons: &[Option<Handle<Image>>; WHEEL_SLOTS],
    left: Val,
    top: Val,
) {
    const WHEEL_SIZE: f32 = 316.0;
    const HALF: f32 = WHEEL_SIZE * 0.5;
    // Matched to the inner glowing circle center of `quick-keys\selector.dds` (~66.4px on 316px wheel).
    const RING_RADIUS: f32 = 66.4;
    const SLOT_SIZE: f32 = 56.0;
    const SLOT_HALF: f32 = SLOT_SIZE * 0.5;

    let active_idx = wheel.selected_slot % WHEEL_SLOTS;
    let active_num = active_idx + 1;
    let assigned_label = wheel
        .slots
        .get(active_idx)
        .and_then(|s| s.as_ref())
        .map(|e| e.name())
        .unwrap_or("Empty Slot");

    // Floating anchor positioned next to the left parchment book, clear of character face.
    p.spawn((
        Node {
            position_type: PositionType::Absolute,
            left,
            top,
            width: Val::Px(WHEEL_SIZE + 56.0),
            flex_direction: FlexDirection::Column,
            align_items: AlignItems::Center,
            row_gap: Val::Px(8.0),
            ..default()
        },
        GlobalZIndex(105),
        Name::new("Oblivion brass hotkey wheel"),
    ))
    .with_children(|root| {
        // Header badge (`Hotkey 2` like `ref_13.jpg`).
        root.spawn(Node {
            width: Val::Px(WHEEL_SIZE),
            justify_content: JustifyContent::Center,
            align_items: AlignItems::Center,
            ..default()
        })
        .with_children(|hdr| {
            hdr.spawn(body_text(format!("Hotkey {active_num}"), 20.0, Color::srgb(0.97, 0.92, 0.78)));
        });

        // Brass wheel assembly container.
        root.spawn(Node {
            width: Val::Px(WHEEL_SIZE),
            height: Val::Px(WHEEL_SIZE),
            position_type: PositionType::Relative,
            ..default()
        })
        .with_children(|disc| {
            // 1. Aged paper backing disc.
            if let Some(paper) = bsa.peek(paths::WHEEL_PAPER) {
                spawn_bsa_bg_layer(disc, paper, Color::WHITE);
            }
            // 2. Numbered 1–8 bezel placed underneath the brass wheel so `WHEEL_METAL`'s
            //    inner spokes and circular slot rings are never occluded by opaque cream.
            if let Some(nums) = bsa.peek(paths::WHEEL_NUMBERS) {
                spawn_bsa_bg_layer(disc, nums, Color::WHITE);
            }
            // 3. Ornate brass spoked metal wheel with 8 slot pockets.
            if let Some(metal) = bsa.peek(paths::WHEEL_METAL) {
                spawn_bsa_bg_layer(disc, metal, Color::WHITE);
            }
            // 4. Rotatable brass/crimson selector ring rotated to selected slot.
            // `quick-keys\selector.dds` bakes its ring at Slot 2 (1:30 / +45° from 12 o'clock),
            // so subtracting one 45° step snaps `active_idx = 0` cleanly onto Slot 1 (12 o'clock).
            let has_selector_tex = bsa.peek(paths::WHEEL_SELECTOR).is_some();
            if let Some(sel) = bsa.peek(paths::WHEEL_SELECTOR) {
                let rot_rad = ((active_idx as f32) - 1.0) * FRAC_PI_4;
                disc.spawn((
                    Node {
                        position_type: PositionType::Absolute,
                        left: Val::Px(0.0),
                        top: Val::Px(0.0),
                        width: Val::Percent(100.0),
                        height: Val::Percent(100.0),
                        ..default()
                    },
                    ImageNode {
                        image_mode: NodeImageMode::Stretch,
                        ..ImageNode::new(sel)
                    },
                    UiTransform::from_rotation(Rot2::radians(rot_rad)),
                    Pickable::IGNORE,
                ));
            }

            // 5. Eight interactive icon pockets aligned to the selector ring radius.
            for slot in 0..WHEEL_SLOTS {
                let (dx, dy) = slot_center_offset(slot, RING_RADIUS);
                let left = HALF + dx - SLOT_HALF;
                let top = HALF + dy - SLOT_HALF;
                let is_sel = slot == active_idx;
                let show_fallback_ring = is_sel && !has_selector_tex;

                disc.spawn((
                    Node {
                        position_type: PositionType::Absolute,
                        left: Val::Px(left),
                        top: Val::Px(top),
                        width: Val::Px(SLOT_SIZE),
                        height: Val::Px(SLOT_SIZE),
                        align_items: AlignItems::Center,
                        justify_content: JustifyContent::Center,
                        border: UiRect::all(Val::Px(if show_fallback_ring { 2.0 } else { 0.0 })),
                        border_radius: BorderRadius::all(Val::Px(SLOT_HALF)),
                        overflow: Overflow::clip(),
                        ..default()
                    },
                    BorderColor::all(if show_fallback_ring {
                        Color::srgba(0.92, 0.42, 0.16, 0.90)
                    } else {
                        Color::NONE
                    }),
                    HotkeySlotButton(slot),
                    Pickable::default(),
                ))
                .with_children(|pocket| {
                    if let Some(Some(icon_h)) = slot_icons.get(slot) {
                        spawn_bsa_image(
                            pocket,
                            icon_h.clone(),
                            Val::Px(40.0),
                            Val::Px(40.0),
                            Color::WHITE,
                        );
                    }
                })
                .observe(super::on_hotkey_slot_click);
            }
        });

        // Subtle parchment readout plate directly below the wheel in normal flex flow.
        let pop_bg = bsa.peek(paths::MAGIC_POPUP_BG);
        let has_pop_bg = pop_bg.is_some();
        root.spawn((
            Node {
                width: Val::Px(WHEEL_SIZE + 44.0),
                position_type: PositionType::Relative,
                flex_direction: FlexDirection::Column,
                align_items: AlignItems::Center,
                padding: UiRect::axes(Val::Px(12.0), Val::Px(8.0)),
                row_gap: Val::Px(3.0),
                overflow: Overflow::clip(),
                ..default()
            },
            BackgroundColor(if has_pop_bg { Color::NONE } else { PAGE_HIGHLIGHT }),
        ))
        .with_children(|info| {
            if let Some(bg) = pop_bg {
                spawn_bsa_bg_layer(info, bg, Color::WHITE);
            }
            if let Some(h) = bsa.peek(paths::MAGIC_POPUP_EDGE_H) {
                for (t, b) in [(Val::Px(0.0), Val::Auto), (Val::Auto, Val::Px(0.0))] {
                    info.spawn((
                        Node {
                            position_type: PositionType::Absolute,
                            left: Val::Px(0.0),
                            right: Val::Px(0.0),
                            top: t,
                            bottom: b,
                            height: Val::Px(6.0),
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
            info.spawn(body_text(
                format!("Slot {active_num}: {assigned_label}"),
                14.5,
                INK_ROYAL_BLUE,
            ));
        });
    });
}
