//! Oblivion Inventory left-book journal tab (`ref_01`, `ref_12`, `ref_13`):
//! - 5 real bottom icon tabs (`INV_TAB_ALL`, `INV_TAB_WEAPONS`, `INV_TAB_APPAREL`,
//!   `INV_TAB_ALCHEMY`, `INV_TAB_MISC`).
//! - Real section headers (`INV_HEADER_WEAPON`, `INV_HEADER_ARMOR`, `INV_HEADER_ALCHEMY`,
//!   `INV_HEADER_MISC`) with small column icons (`INV_SMALL_VALUE`, `INV_SMALL_WEIGHT`,
//!   `INV_SMALL_DAMAGE`, `INV_SMALL_ARMOR`, `INV_SMALL_HEALTH`).
//! - Real per-item `item.icon` DDS texture via `bsa.get(&normalize_icon_path(raw), ...)`
//!   with guaranteed fallback icons (ZERO blank squares!).
//! - Real equipped highlight (`INV_HILITE_EQUIPPED`).
//! - Right-side floating hover tooltip card (`MAGIC_POPUP_BG`).
//! - Fixes Wave 4 `M1` (unified `80/80` default HP fallback matching `stats.rs`) and
//!   Wave 4 `L1` (`"1 septim"` vs `"{v} septims"` singular/plural).

use super::assets::{
    normalize_icon_path, paths, spawn_bsa_image, OblivionBsaAssets,
};
use super::style::{
    body_text, septims_label, spawn_bsa_inv_header, spawn_bsa_popup_card,
    spawn_bsa_popup_divider, spawn_bsa_scrollbar, spawn_bsa_tab_icon_tile, OblivionUiKit,
    CRIMSON, INK_BODY, INK_DARK, INK_MUTED, INK_ROYAL_BLUE, MAGICKA_BLUE, ROW_ALT, ROW_SELECTED,
};
use super::OblivionMenuCache;
use bevy::image::CompressedImageFormatSupport;
use bevy::prelude::*;
use fnv_game::oblivion_rpg::OblivionCharacterState;
use fnv_game::oblivion_scripts::GOLD_001;
use fnv_sim::forms::ItemKind;
use fnv_sim::FormId;
use nvf_assets::GameData;

/// Oblivion inventory sub-tab categories (`ref_01`, `ref_12`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum InvCategory {
    #[default]
    All,
    Weapons,
    ArmorClothing,
    AlchemyPotions,
    MiscKeys,
}

impl InvCategory {
    pub const ALL: [InvCategory; 5] = [
        Self::All,
        Self::Weapons,
        Self::ArmorClothing,
        Self::AlchemyPotions,
        Self::MiscKeys,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Weapons => "Weapons",
            Self::ArmorClothing => "Apparel",
            Self::AlchemyPotions => "Alchemy",
            Self::MiscKeys => "Misc",
        }
    }

    pub const fn icon_path(self) -> &'static str {
        match self {
            Self::All => paths::INV_TAB_ALL,
            Self::Weapons => paths::INV_TAB_WEAPONS,
            Self::ArmorClothing => paths::INV_TAB_APPAREL,
            Self::AlchemyPotions => paths::INV_TAB_ALCHEMY,
            Self::MiscKeys => paths::INV_TAB_MISC,
        }
    }

    pub const fn index(self) -> usize {
        self as usize
    }

    pub fn matches(self, kind: Option<ItemKind>) -> bool {
        match self {
            Self::All => true,
            Self::Weapons => matches!(kind, Some(ItemKind::Weapon | ItemKind::Ammo)),
            Self::ArmorClothing => matches!(kind, Some(ItemKind::Armor)),
            Self::AlchemyPotions => matches!(kind, Some(ItemKind::Aid)),
            Self::MiscKeys => matches!(
                kind,
                Some(
                    ItemKind::Misc
                        | ItemKind::Key
                        | ItemKind::Book
                        | ItemKind::Note
                        | ItemKind::Light
                        | ItemKind::ItemMod
                        | ItemKind::CasinoChip
                        | ItemKind::CaravanCard
                        | ItemKind::CaravanMoney
                ) | None
            ),
        }
    }

    pub fn step(self, delta: i32) -> Self {
        let idx = (self.index() as i32 + delta).rem_euclid(Self::ALL.len() as i32) as usize;
        Self::ALL[idx]
    }
}

/// One live inventory row rendered in the Oblivion parchment book.
#[derive(Clone, Debug, PartialEq)]
pub struct InvItemRow {
    pub id: FormId,
    pub name: String,
    pub count: i32,
    pub kind: Option<ItemKind>,
    pub equipped: bool,
    pub weight: f32,
    pub value: i32,
    pub damage: Option<i32>,
    pub armor_rating: Option<f32>,
    pub condition: Option<f32>,
    pub charges: Option<String>,
    pub effects: Option<String>,
    pub icon_path: Option<String>,
    pub icon_handle: Option<Handle<Image>>,
}

impl InvItemRow {
    pub fn kind_label(&self) -> &'static str {
        match self.kind {
            Some(ItemKind::Weapon) => "Weapon",
            Some(ItemKind::Armor) => "Apparel",
            Some(ItemKind::Ammo) => "Arrows",
            Some(ItemKind::Aid) => "Alchemy",
            Some(ItemKind::Book) => "Book / Scroll",
            Some(ItemKind::Key) => "Key",
            Some(ItemKind::Light) => "Torch / Light",
            Some(ItemKind::Note) => "Note",
            _ => "Miscellaneous",
        }
    }

    pub fn section_bucket(&self) -> InvCategory {
        match self.kind {
            Some(ItemKind::Weapon | ItemKind::Ammo) => InvCategory::Weapons,
            Some(ItemKind::Armor) => InvCategory::ArmorClothing,
            Some(ItemKind::Aid) => InvCategory::AlchemyPotions,
            _ => InvCategory::MiscKeys,
        }
    }

    pub fn fallback_icon_path(&self) -> &'static str {
        match self.kind {
            Some(ItemKind::Weapon | ItemKind::Ammo) => paths::DEFAULT_WEAPON_ICON,
            Some(ItemKind::Armor) => paths::DEFAULT_ARMOR_ICON,
            Some(ItemKind::Aid) => paths::DEFAULT_POTION_ICON,
            Some(ItemKind::Light) => paths::DEFAULT_TORCH_ICON,
            _ => paths::DEFAULT_CLUTTER_ICON,
        }
    }

    pub fn resolved_icon_path(&self) -> String {
        if let Some(raw) = self.icon_path.as_deref() {
            let trimmed = raw.trim();
            if !trimmed.is_empty() {
                return normalize_icon_path(trimmed);
            }
        }
        self.fallback_icon_path().to_string()
    }

    pub fn display_name(&self) -> String {
        if self.count > 1 {
            format!("{} ({})", self.name, self.count)
        } else {
            self.name.clone()
        }
    }
}

/// Complete snapshot of the player's Oblivion inventory tab.
#[derive(Clone, Debug)]
pub struct InventorySnapshot {
    pub rows: Vec<InvItemRow>,
    pub total_weight: f64,
    pub max_weight: f64,
    pub gold: i32,
    pub armor_rating: f32,
    pub hp: f32,
    pub max_hp: f32,
    pub equipped_weapon_icon: Option<Handle<Image>>,
}

impl Default for InventorySnapshot {
    fn default() -> Self {
        // Wave 4 M1: unified fallback matching `OblivionCharacterState::default()` (80/80).
        let def = OblivionCharacterState::default();
        Self {
            rows: Vec::new(),
            total_weight: 0.0,
            max_weight: 200.0,
            gold: 0,
            armor_rating: 0.0,
            hp: def.health,
            max_hp: def.max_health.max(1.0),
            equipped_weapon_icon: None,
        }
    }
}

impl InventorySnapshot {
    pub fn filtered(&self, category: InvCategory) -> Vec<&InvItemRow> {
        self.rows
            .iter()
            .filter(|r| category.matches(r.kind))
            .collect()
    }

    pub fn encumbrance_text(&self) -> String {
        format!("{:.0}/{:.0}", self.total_weight, self.max_weight)
    }
}

/// Read live inventory rows AND resolve every item's real BSA DDS icon handle.
#[allow(clippy::too_many_arguments)]
pub fn read_snapshot_bsa(
    sim: Option<&mut nvf_play::sim::SimState>,
    script: Option<&mut nvf_play::script::ScriptState>,
    combat: Option<&nvf_play::combat::Combat>,
    cache: &OblivionMenuCache,
    category: InvCategory,
    bsa: &mut OblivionBsaAssets,
    data: Option<&GameData>,
    images: &mut Assets<Image>,
    formats: Option<&CompressedImageFormatSupport>,
) -> (InventorySnapshot, Vec<InvItemRow>) {
    let (mut snap, mut filtered) = read_snapshot(sim, script, combat, cache, category);

    for row in &mut snap.rows {
        let primary = row.resolved_icon_path();
        row.icon_handle = bsa
            .get(&primary, data, images, formats)
            .or_else(|| bsa.get(row.fallback_icon_path(), data, images, formats));
        if row.equipped && row.kind == Some(ItemKind::Weapon) {
            snap.equipped_weapon_icon = row.icon_handle.clone();
        }
    }
    for row in &mut filtered {
        if let Some(src) = snap.rows.iter().find(|r| r.id == row.id) {
            row.icon_handle = src.icon_handle.clone();
        }
    }
    (snap, filtered)
}

/// Read live inventory rows directly from `SimState::world` so every carried `TES4`
/// weapon, armor, clothing (`CLOT`), potion (`ALCH`), book, key, and misc item appears
/// regardless of FNV's active Pip-Boy category filter.
pub fn read_snapshot(
    sim: Option<&mut nvf_play::sim::SimState>,
    script: Option<&mut nvf_play::script::ScriptState>,
    combat: Option<&nvf_play::combat::Combat>,
    cache: &OblivionMenuCache,
    category: InvCategory,
) -> (InventorySnapshot, Vec<InvItemRow>) {
    let mut snap = InventorySnapshot::default();

    // Wave 4 M1: Always source HP from `OblivionCharacterState` (default 80/80 when `None`),
    // never falling back to FNV's 45/45 `player_hp`.
    let mut obl_max_weight: Option<f64> = None;
    if let Some(ch) = script
        .as_deref()
        .and_then(|s| s.rt.as_ref())
        .and_then(|rt| rt.game.player.oblivion.as_ref())
    {
        snap.hp = ch.health;
        snap.max_hp = ch.max_health.max(1.0);
        obl_max_weight = Some(f64::from(ch.carry_capacity()));
    }

    if let Some(sim_state) = sim {
        let player = FormId::PLAYER_REF;
        if let Ok(enc) = sim_state.world.encumbrance(player) {
            snap.total_weight = enc.weight;
            snap.max_weight = obl_max_weight.unwrap_or(enc.capacity);
        } else if let Some(cap) = obl_max_weight {
            snap.max_weight = cap;
        }
        snap.gold = sim_state.world.item_count(player, GOLD_001).unwrap_or(0);

        let mut total_ar = 0.0f32;
        if let Some(inv) = sim_state
            .world
            .peek(player)
            .and_then(|r| r.inventory.as_ref())
        {
            let equipped = inv.equipped();
            for (id, count) in inv.iter() {
                if count <= 0 || id == GOLD_001 {
                    continue;
                }
                let custom_pot = if sim_state.forms.item(id).is_none() {
                    cache.magic.potions.get(&id)
                } else {
                    None
                };
                let item = sim_state.forms.item(id);
                if item.is_none() && custom_pot.is_none() {
                    continue;
                }
                if item.as_ref().is_some_and(|it| it.non_playable && it.kind == ItemKind::Armor) {
                    continue;
                }
                let name = if let Some(pot) = custom_pot {
                    pot.name.clone()
                } else {
                    sim_state
                        .name(id)
                        .map(std::borrow::Cow::into_owned)
                        .filter(|n| !n.trim().is_empty())
                        .unwrap_or_else(|| format!("Item {:08X}", id.0))
                };
                let is_eq = equipped.contains(&id);
                let condition = inv.condition_in_use(id);

                let damage = combat
                    .and_then(|c| c.forms.weapons.get(&id))
                    .map(|w| w.base_damage);
                let armor_rating = combat
                    .and_then(|c| c.forms.armor.get(&id))
                    .map(|a| a.dt);
                if is_eq {
                    if let Some(ar) = armor_rating {
                        total_ar += ar;
                    }
                }

                let effects = cache.magic.potions.get(&id).and_then(|pot| {
                    if pot.effects.is_empty() {
                        return None;
                    }
                    let summary: Vec<String> = pot
                        .effects
                        .iter()
                        .take(3)
                        .map(|e| {
                            let name = cache
                                .magic
                                .effect_by_sig(e.effect_sig)
                                .map(|m| m.name.clone())
                                .unwrap_or_else(|| e.sig_str());
                            if e.magnitude > 0 && e.duration > 0 {
                                format!("{name} {} pt for {}s", e.magnitude, e.duration)
                            } else if e.magnitude > 0 {
                                format!("{name} {} pt", e.magnitude)
                            } else {
                                name
                            }
                        })
                        .collect();
                    Some(summary.join(", "))
                });

                let charges = cache
                    .magic
                    .enchantments
                    .get(&id)
                    .map(|e| format!("{} charge", e.charge_amount));

                let (kind, weight, value, icon_path) = if let Some(it) = item {
                    (Some(it.kind), it.weight.unwrap_or(0.0), it.value.unwrap_or(0), it.icon.clone())
                } else if let Some(pot) = custom_pot {
                    (
                        Some(ItemKind::Aid),
                        pot.weight,
                        pot.value,
                        (!pot.icon_path.is_empty()).then(|| pot.icon_path.clone()),
                    )
                } else {
                    continue;
                };

                snap.rows.push(InvItemRow {
                    id,
                    name,
                    count,
                    kind,
                    equipped: is_eq,
                    weight,
                    value,
                    damage,
                    armor_rating,
                    condition,
                    charges,
                    effects,
                    icon_path,
                    icon_handle: None,
                });
            }
        }
        snap.armor_rating = total_ar;
    }

    if snap.total_weight <= 0.0 && !snap.rows.is_empty() {
        snap.total_weight = snap
            .rows
            .iter()
            .map(|r| f64::from(r.weight) * f64::from(r.count.max(0)))
            .sum();
    }
    // Sort by category bucket first (matching `ref_12`: Weapons -> Apparel -> Alchemy -> Misc), then name.
    snap.rows.sort_by(|a, b| {
        a.section_bucket()
            .index()
            .cmp(&b.section_bucket().index())
            .then_with(|| a.name.cmp(&b.name))
            .then_with(|| a.id.0.cmp(&b.id.0))
    });
    let filtered = snap.filtered(category).into_iter().cloned().collect();
    (snap, filtered)
}

/// Clickable marker for inventory category sub-tabs.
#[derive(Component, Clone, Copy, Debug)]
pub struct InvCategoryButton(pub InvCategory);

/// Clickable marker for inventory item list rows.
#[derive(Component, Clone, Copy, Debug)]
pub struct InvRowButton(pub usize, pub FormId);

/// Clickable marker for inventory action buttons.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub enum InvActionButton {
    EquipUse,
    Drop,
    Repair,
}

fn section_meta(cat: InvCategory) -> (&'static str, &'static str, &'static [&'static str]) {
    match cat {
        InvCategory::Weapons => (
            paths::INV_HEADER_WEAPON,
            "Weapons",
            &[
                paths::INV_SMALL_VALUE,
                paths::INV_SMALL_WEIGHT,
                paths::INV_SMALL_DAMAGE,
                paths::INV_SMALL_HEALTH,
            ],
        ),
        InvCategory::ArmorClothing => (
            paths::INV_HEADER_ARMOR,
            "Apparel",
            &[
                paths::INV_SMALL_VALUE,
                paths::INV_SMALL_WEIGHT,
                paths::INV_SMALL_ARMOR,
                paths::INV_SMALL_HEALTH,
            ],
        ),
        InvCategory::AlchemyPotions => (
            paths::INV_HEADER_ALCHEMY,
            "Alchemy",
            &[paths::INV_SMALL_VALUE, paths::INV_SMALL_WEIGHT],
        ),
        _ => (
            paths::INV_HEADER_MISC,
            "Miscellaneous",
            &[paths::INV_SMALL_VALUE, paths::INV_SMALL_WEIGHT],
        ),
    }
}

/// Draw the Classic 2006 Oblivion left-book Inventory page (`ref_01`, `ref_12`, `ref_13`).
#[allow(clippy::too_many_arguments)]
pub fn draw_bsa(
    p: &mut ChildSpawnerCommands,
    _kit: &OblivionUiKit,
    bsa: &OblivionBsaAssets,
    snap: &InventorySnapshot,
    filtered: &[InvItemRow],
    category: InvCategory,
    selected: usize,
) {
    // 1. Scrollable categorized list with real section headers + real scrollbar.
    let total = filtered.len();
    const VISIBLE: usize = 8;
    let clamped_sel = selected.min(total.saturating_sub(1));
    let max_start = total.saturating_sub(VISIBLE);
    let start = if clamped_sel >= VISIBLE {
        (clamped_sel + 1 - VISIBLE).min(max_start)
    } else {
        0
    };
    let scroll_frac = if max_start == 0 {
        0.0
    } else {
        start as f32 / max_start as f32
    };
    let vis_frac = if total == 0 {
        1.0
    } else {
        (VISIBLE as f32 / total as f32).min(1.0)
    };

    p.spawn(Node {
        width: Val::Percent(100.0),
        flex_grow: 1.0,
        min_height: Val::Px(0.0),
        flex_direction: FlexDirection::Row,
        column_gap: Val::Px(4.0),
        overflow: Overflow::clip(),
        ..default()
    })
    .with_children(|area| {
        area.spawn(Node {
            flex_grow: 1.0,
            height: Val::Percent(100.0),
            flex_direction: FlexDirection::Column,
            row_gap: Val::Px(2.0),
            overflow: Overflow::clip(),
            ..default()
        })
        .with_children(|list| {
            if category != InvCategory::All {
                let (hdr_tex, hdr_label, cols) = section_meta(category);
                spawn_bsa_inv_header(list, bsa, hdr_tex, hdr_label, cols);
            }

            if filtered.is_empty() {
                list.spawn(Node {
                    width: Val::Percent(100.0),
                    flex_grow: 1.0,
                    align_items: AlignItems::Center,
                    justify_content: JustifyContent::Center,
                    padding: UiRect::all(Val::Px(16.0)),
                    ..default()
                })
                .with_children(|empty| {
                    let msg = if snap.rows.is_empty() {
                        "Your satchel is empty."
                    } else {
                        "No items in this category."
                    };
                    empty.spawn(body_text(msg, 15.5, INK_MUTED));
                });
            } else {
                let mut last_bucket: Option<InvCategory> = None;
                for (offset, row) in filtered.iter().enumerate().skip(start).take(VISIBLE) {
                    if category == InvCategory::All {
                        let bucket = row.section_bucket();
                        if last_bucket != Some(bucket) {
                            let (hdr_tex, hdr_label, cols) = section_meta(bucket);
                            spawn_bsa_inv_header(list, bsa, hdr_tex, hdr_label, cols);
                            last_bucket = Some(bucket);
                        }
                    }

                    let is_sel = offset == clamped_sel;
                    // Classic L-06: highlight ONLY the active selected row with the silver
                    // selection bar (unselected equipped items show a subtle crimson accent
                    // edge + red text instead of identical bright silver shading on all rows).
                    let sel_bg = if is_sel {
                        bsa.peek(paths::INV_HILITE_EQUIPPED)
                    } else {
                        None
                    };
                    let has_sel_tex = sel_bg.is_some();

                    list.spawn((
                        Node {
                            width: Val::Percent(100.0),
                            min_height: Val::Px(50.0),
                            position_type: PositionType::Relative,
                            flex_direction: FlexDirection::Row,
                            align_items: AlignItems::Center,
                            justify_content: JustifyContent::SpaceBetween,
                            padding: UiRect::axes(Val::Px(8.0), Val::Px(4.0)),
                            border: if is_sel {
                                UiRect::all(Val::Px(1.5))
                            } else if row.equipped {
                                UiRect::left(Val::Px(3.5))
                            } else {
                                UiRect::all(Val::Px(0.0))
                            },
                            overflow: Overflow::clip(),
                            ..default()
                        },
                        BorderColor::all(if is_sel {
                            Color::srgb(0.42, 0.29, 0.14)
                        } else if row.equipped {
                            CRIMSON
                        } else {
                            Color::NONE
                        }),
                        BackgroundColor(if is_sel && !has_sel_tex {
                            ROW_SELECTED
                        } else if is_sel {
                            Color::NONE
                        } else if row.equipped {
                            Color::srgba(0.48, 0.12, 0.09, 0.16)
                        } else if offset % 2 == 1 {
                            ROW_ALT
                        } else {
                            Color::NONE
                        }),
                        InvRowButton(offset, row.id),
                        Pickable::default(),
                    ))
                    .with_children(|r| {
                        if let Some(bg) = sel_bg {
                            // `inv_hilite_equipped.dds` (1024×128) has painted pixels only inside
                            // `[0..652, 1..63]`; crop so the metallic silver bar spans the full row.
                            super::style::spawn_bsa_cropped_layer(
                                r,
                                bg,
                                Node {
                                    position_type: PositionType::Absolute,
                                    left: Val::Px(0.0),
                                    right: Val::Px(0.0),
                                    top: Val::Px(0.0),
                                    bottom: Val::Px(0.0),
                                    ..default()
                                },
                                super::style::INV_HILITE_EQUIPPED_UV.0,
                                super::style::INV_HILITE_EQUIPPED_UV.1,
                                Color::WHITE,
                            );
                        }

                        // Real per-item DDS icon + item name.
                        r.spawn(Node {
                            flex_grow: 1.0,
                            min_width: Val::Px(0.0),
                            align_items: AlignItems::Center,
                            column_gap: Val::Px(8.0),
                            overflow: Overflow::clip(),
                            ..default()
                        })
                        .with_children(|left| {
                            let icon_h = row
                                .icon_handle
                                .clone()
                                .or_else(|| bsa.peek(row.fallback_icon_path()));
                            if let Some(h) = icon_h {
                                spawn_bsa_image(left, h, Val::Px(32.0), Val::Px(32.0), Color::WHITE);
                            }
                            left.spawn(body_text(
                                row.display_name(),
                                14.5,
                                if row.equipped { CRIMSON } else { INK_DARK },
                            ));
                        });

                        // Right-aligned stat columns (`value`, `weight`, `dmg/ar`, `cond%`).
                        r.spawn(Node {
                            flex_direction: FlexDirection::Row,
                            align_items: AlignItems::Center,
                            column_gap: Val::Px(10.0),
                            padding: UiRect::right(Val::Px(2.0)),
                            flex_shrink: 0.0,
                            ..default()
                        })
                        .with_children(|cols| {
                            col_cell(cols, &row.value.to_string(), 32.0, INK_BODY);
                            col_cell(cols, &format!("{:.0}", row.weight), 28.0, INK_BODY);
                            if matches!(
                                row.section_bucket(),
                                InvCategory::Weapons | InvCategory::ArmorClothing
                            ) {
                                let stat = match row.section_bucket() {
                                    InvCategory::Weapons => {
                                        row.damage.map(|d| d.to_string()).unwrap_or_default()
                                    }
                                    _ => row
                                        .armor_rating
                                        .map(|a| format!("{a:.0}"))
                                        .unwrap_or_default(),
                                };
                                col_cell(cols, &stat, 24.0, INK_DARK);
                                let cond = row
                                    .condition
                                    .map(|c| format!("{:.0}", (c * 100.0).clamp(0.0, 100.0)))
                                    .unwrap_or_default();
                                col_cell(cols, &cond, 28.0, INK_DARK);
                            }
                        });
                    })
                    .observe(super::on_inv_row_click);
                }
            }
        });

        spawn_bsa_scrollbar(area, bsa, scroll_frac, vis_frac);
    });

    // 2. Classic footer summary strip above the 5 icon tabs (`ref_12`: weight | AR | gold).
    p.spawn(Node {
        width: Val::Percent(100.0),
        height: Val::Px(26.0),
        flex_direction: FlexDirection::Row,
        align_items: AlignItems::Center,
        justify_content: JustifyContent::SpaceBetween,
        padding: UiRect::horizontal(Val::Px(12.0)),
        flex_shrink: 0.0,
        ..default()
    })
    .with_children(|foot| {
        for (icon_path, text, color) in [
            (
                paths::INV_SMALL_WEIGHT,
                snap.encumbrance_text(),
                if snap.total_weight > snap.max_weight {
                    CRIMSON
                } else {
                    INK_DARK
                },
            ),
            (
                paths::INV_SMALL_ARMOR,
                format!("{:.0}", snap.armor_rating),
                INK_DARK,
            ),
            (
                paths::INV_SMALL_VALUE,
                snap.gold.to_string(),
                INK_DARK,
            ),
        ] {
            foot.spawn(Node {
                align_items: AlignItems::Center,
                column_gap: Val::Px(5.0),
                ..default()
            })
            .with_children(|cell| {
                if let Some(icon) = bsa.peek(icon_path) {
                    spawn_bsa_image(cell, icon, Val::Px(18.0), Val::Px(18.0), Color::WHITE);
                }
                cell.spawn(body_text(text, 14.5, color));
            });
        }
    });

    // 3. Bottom 5-icon tab bar (`INV_TAB_ALL` .. `INV_TAB_MISC`).
    p.spawn(Node {
        width: Val::Percent(100.0),
        height: Val::Px(46.0),
        flex_direction: FlexDirection::Row,
        align_items: AlignItems::Center,
        column_gap: Val::Px(2.0),
        flex_shrink: 0.0,
        ..default()
    })
    .with_children(|bar| {
        for cat in InvCategory::ALL {
            spawn_bsa_tab_icon_tile(
                bar,
                bsa,
                cat.icon_path(),
                cat == category,
                cat.label(),
                InvCategoryButton(cat),
                |ec| {
                    ec.observe(super::on_inv_category_click);
                },
            );
        }
    });
}

/// Floating right-side item tooltip card (`MAGIC_POPUP_BG`) anchored close to the
/// active row and kept compact (`ref_13.jpg` / `D125`).
pub fn draw_item_popup(
    root: &mut ChildSpawnerCommands,
    bsa: &OblivionBsaAssets,
    item: &InvItemRow,
) {
    spawn_bsa_popup_card(root, bsa, 268.0, Val::Percent(46.0), Val::Percent(18.0), |pop| {
        pop.spawn(Node {
            align_items: AlignItems::Center,
            column_gap: Val::Px(8.0),
            ..default()
        })
        .with_children(|hdr| {
            if let Some(h) = item
                .icon_handle
                .clone()
                .or_else(|| bsa.peek(item.fallback_icon_path()))
            {
                spawn_bsa_image(hdr, h, Val::Px(40.0), Val::Px(40.0), Color::WHITE);
            }
            hdr.spawn(Node {
                flex_direction: FlexDirection::Column,
                row_gap: Val::Px(1.0),
                ..default()
            })
            .with_children(|t| {
                t.spawn(body_text(&item.name, 16.0, INK_ROYAL_BLUE));
                let tag = if item.equipped {
                    format!("{} | Equipped", item.kind_label())
                } else {
                    item.kind_label().to_string()
                };
                t.spawn(body_text(
                    tag,
                    12.5,
                    if item.equipped { CRIMSON } else { INK_MUTED },
                ));
            });
        });

        spawn_bsa_popup_divider(pop, bsa);

        // Wave 4 L1: singular/plural septim formatting (`"1 septim"` vs `"{v} septims"`).
        popup_stat_row(pop, bsa, paths::INV_SMALL_VALUE, &septims_label(item.value), INK_DARK);
        popup_stat_row(pop, bsa, paths::INV_SMALL_WEIGHT, &format!("{:.1} lb", item.weight), INK_BODY);
        if let Some(dmg) = item.damage {
            popup_stat_row(pop, bsa, paths::INV_SMALL_DAMAGE, &format!("Damage: {dmg}"), CRIMSON);
        }
        if let Some(ar) = item.armor_rating {
            popup_stat_row(pop, bsa, paths::INV_SMALL_ARMOR, &format!("Armor: {ar:.1}"), INK_DARK);
        }
        if let Some(cond) = item.condition {
            popup_stat_row(
                pop,
                bsa,
                paths::INV_SMALL_HEALTH,
                &format!("Condition: {:.0}%", (cond * 100.0).clamp(0.0, 100.0)),
                if cond < 0.35 { CRIMSON } else { INK_DARK },
            );
        }
        if let Some(ch) = &item.charges {
            popup_stat_row(pop, bsa, paths::SMALL_CHARGE, ch, MAGICKA_BLUE);
        }
        if let Some(eff) = &item.effects {
            spawn_bsa_popup_divider(pop, bsa);
            pop.spawn(body_text(eff, 13.0, INK_BODY));
        }
    });
}

fn col_cell(p: &mut ChildSpawnerCommands, text: &str, width_px: f32, color: Color) {
    p.spawn((
        Node {
            width: Val::Px(width_px),
            height: Val::Percent(100.0),
            align_items: AlignItems::Center,
            justify_content: JustifyContent::FlexEnd,
            padding: UiRect::right(Val::Px(4.0)),
            border: UiRect::left(Val::Px(1.0)),
            flex_shrink: 0.0,
            ..default()
        },
        BorderColor::all(Color::srgba(0.36, 0.25, 0.14, 0.28)),
    ))
    .with_children(|c| {
        c.spawn(body_text(text, 15.0, color));
    });
}

fn popup_stat_row(
    p: &mut ChildSpawnerCommands,
    bsa: &OblivionBsaAssets,
    icon_path: &str,
    label: &str,
    color: Color,
) {
    p.spawn(Node {
        flex_direction: FlexDirection::Row,
        align_items: AlignItems::Center,
        column_gap: Val::Px(7.0),
        ..default()
    })
    .with_children(|r| {
        if let Some(h) = bsa.peek(icon_path) {
            spawn_bsa_image(r, h, Val::Px(18.0), Val::Px(18.0), Color::WHITE);
        }
        r.spawn(body_text(label, 13.0, color));
    });
}
