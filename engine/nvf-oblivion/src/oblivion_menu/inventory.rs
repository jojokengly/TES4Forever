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
    body_text, spawn_bsa_popup_card,
    spawn_bsa_popup_divider, spawn_bsa_scrollbar, spawn_bsa_tab_icon_tile, OblivionUiKit,
    CRIMSON, INK_BODY, INK_DARK, INK_MUTED, INK_ROYAL_BLUE, MAGICKA_BLUE,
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
            Self::AlchemyPotions => {
                matches!(kind, Some(ItemKind::Aid | ItemKind::Ingredient | ItemKind::Apparatus))
            }
            Self::MiscKeys => matches!(
                kind,
                Some(
                    ItemKind::Misc
                        | ItemKind::SoulGem
                        | ItemKind::SigilStone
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
    pub(super) section: super::retained::Group,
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
            Some(ItemKind::Aid | ItemKind::Ingredient | ItemKind::Apparatus) => InvCategory::AlchemyPotions,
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

/// Whether the TES4 inventory display shows an item row given `SetShowQuestItems`
/// (`B142`). Keeps UI visibility strictly separate from `SetQuestObject` sell/drop protection.
pub fn show_quest_items_allows_row(
    show_override: Option<bool>,
    player_flag: Option<bool>,
    is_quest_item: bool,
) -> bool {
    if !is_quest_item {
        return true;
    }
    show_override.or(player_flag).unwrap_or(true)
}

#[cfg(test)]
mod b142_visibility_tests {
    use super::*;

    #[test]
    fn b142_show_quest_items_toggles_ui_visibility_separately_from_protection() {
        assert!(show_quest_items_allows_row(None, None, false));
        assert!(show_quest_items_allows_row(None, None, true));
        assert!(!show_quest_items_allows_row(Some(false), None, true));
        assert!(show_quest_items_allows_row(Some(false), None, false));
        assert!(show_quest_items_allows_row(Some(true), Some(false), true));
        assert!(!show_quest_items_allows_row(None, Some(false), true));
    }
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
    let show_quest_override = script
        .as_deref()
        .and_then(|s| s.rt.as_ref())
        .map(|rt| (rt.game.oblivion_scripts.show_quest_items_override, rt.game.player.show_quest_items))
        .unwrap_or((None, None));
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
                if !show_quest_items_allows_row(
                    show_quest_override.0,
                    show_quest_override.1,
                    sim_state.world.is_quest_item(id),
                ) {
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

                let (effects, charges) =
                    resolve_item_effects_and_charges(id, cache, script.as_deref());

                let (kind, weight, value, icon_path) = if let Some(ref it) = item {
                    (
                        Some(it.kind),
                        it.weight.unwrap_or(0.0),
                        it.value.unwrap_or(0),
                        it.icon.clone(),
                    )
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
                    section: super::retained::group(
                        cache,
                        sim_state,
                        id,
                        kind,
                        item.and_then(|it| it.slots).unwrap_or_default(),
                    ),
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
    let mut filtered: Vec<_> = snap.filtered(category).into_iter().cloned().collect();
    filtered.sort_by_key(|row| row.section.order(category));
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
        area.spawn((
            super::retained::View::new(filtered.to_vec(), category, false, bsa),
            Node {
                flex_grow: 1.0,
                height: Val::Percent(100.0),
                flex_direction: FlexDirection::Column,
                row_gap: Val::Px(2.0),
                overflow: Overflow::clip(),
                ..default()
            },
        ))
        .with_children(|list| {
            if let Some(bg) = bsa.peek(paths::INV_HILITE_EQUIPPED).filter(|_| !filtered.is_empty()) {
                list.spawn((
                    super::retained::Highlight,
                    Node {
                        position_type: PositionType::Absolute,
                        width: Val::Percent(100.),
                        height: Val::Px(36.),
                        ..default()
                    },
                    Pickable::IGNORE,
                ))
                .with_children(|p| {
                    let (u, v) = super::style::INV_HILITE_EQUIPPED_UV;
                    super::style::spawn_bsa_cropped_layer(
                        p,
                        bg,
                        Node {
                            width: Val::Percent(100.),
                            height: Val::Percent(100.),
                            ..default()
                        },
                        u,
                        v,
                        Color::WHITE,
                    );
                });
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
            }
        });
        spawn_bsa_scrollbar(area, bsa, total, 1, selected);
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

/// Format a single decoded TES4 `EFIT` effect line using winning `MGEF` display names.
pub(crate) fn format_effect_item(
    e: &fnv_game::oblivion_magic::EffectItemDef,
    magic: &fnv_game::oblivion_magic::OblivionMagicData,
    include_range: bool,
) -> String {
    use fnv_game::oblivion_magic::CastDelivery;
    let name = magic
        .effect_by_sig(e.effect_sig)
        .map(|m| m.name.trim())
        .filter(|n| !n.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| e.sig_str());
    let mut out = name;
    if e.magnitude > 0 {
        out.push_str(&format!(" {} pt", e.magnitude));
    }
    if e.area > 0 {
        out.push_str(&format!(" in {} ft", e.area));
    }
    if e.duration > 0 {
        out.push_str(&format!(" for {}s", e.duration));
    }
    if include_range {
        let range = match e.delivery {
            CastDelivery::OnTarget => "on Target",
            CastDelivery::OnTouch => "on Touch",
            CastDelivery::OnSelf => "on Self",
        };
        out.push(' ');
        out.push_str(range);
    }
    out
}

/// Resolve the winning `ENAM` enchantment `FormId` for a `BOOK` (scroll), `WEAP`, `ARMO`,
/// or `CLOT` record from loaded game data or the winning `LoadOrder` record.
pub(crate) fn resolve_item_enchantment_id(
    id: FormId,
    lo: Option<&fnv_esm::LoadOrder>,
    book_enchantments: Option<&std::collections::HashMap<FormId, FormId>>,
) -> Option<FormId> {
    if let Some(eid) = book_enchantments.and_then(|m| m.get(&id).copied()) {
        if eid.0 != 0 {
            return Some(eid);
        }
    }
    let lo = lo?;
    let last = lo.index.get(&id.0)?.last()?;
    let pi = last.plugin as usize;
    let rec = lo.records[pi][last.ordinal as usize];
    if !matches!(&rec.header.sig, b"BOOK" | b"WEAP" | b"ARMO" | b"CLOT") {
        return None;
    }
    let subs = rec.subrecords().ok()?;
    let raw = subs
        .iter()
        .find(|s| &s.sig == b"ENAM" && s.data.len() >= 4)
        .map(|s| u32::from_le_bytes([s.data[0], s.data[1], s.data[2], s.data[3]]))?;
    if raw == 0 {
        return None;
    }
    lo.to_global(pi, raw).map(FormId)
}

/// Format effects and charge metadata for an inventory item (`ALCH` potion, `BOOK` scroll
/// with `ENAM`, or enchanted `WEAP`/`ARMO`/`CLOT`), shared by Classic and Remastered cards.
pub(crate) fn resolve_item_effects_and_charges(
    id: FormId,
    cache: &OblivionMenuCache,
    script: Option<&nvf_play::script::ScriptState>,
) -> (Option<String>, Option<String>) {
    if let Some(pot) = cache.magic.potions.get(&id) {
        if !pot.effects.is_empty() {
            let lines: Vec<String> = pot
                .effects
                .iter()
                .take(4)
                .map(|e| format_effect_item(e, &cache.magic, false))
                .collect();
            return (Some(lines.join("\n")), None);
        }
    }
    let book_enchs = script
        .and_then(|s| s.rt.as_ref())
        .map(|rt| &rt.game.data.book_enchantments);
    let Some(ench_id) = resolve_item_enchantment_id(id, cache.catalog, book_enchs) else {
        return (None, None);
    };
    let Some(ench) = cache.magic.enchantments.get(&ench_id) else {
        return (None, None);
    };
    let effects = (!ench.effects.is_empty()).then(|| {
        ench.effects
            .iter()
            .take(4)
            .map(|e| format_effect_item(e, &cache.magic, true))
            .collect::<Vec<_>>()
            .join("\n")
    });
    let charges = (ench.charge_amount > 0
        && matches!(
            ench.enchantment_type,
            fnv_game::oblivion_magic::EnchantmentType::Weapon
                | fnv_game::oblivion_magic::EnchantmentType::Staff
        ))
    .then(|| format!("{} charge", ench.charge_amount));
    (effects, charges)
}

/// Width in logical pixels of the Classic floating item tooltip card.
pub const ITEM_POPUP_WIDTH_PX: f32 = 268.0;

/// Remastered Inventory item info popout right/bottom margins keeping the 3D hero clear.
pub const REMASTERED_ITEM_POPUP_RIGHT_PX: f32 = 18.0;
pub const REMASTERED_ITEM_POPUP_BOTTOM_PX: f32 = 56.0;

/// Floating right-side item tooltip card (`MAGIC_POPUP_BG`) anchored close to the
/// measured right edge of the parchment book and kept compact (`ref_13.jpg` / `D125`).
pub fn draw_item_popup(
    root: &mut ChildSpawnerCommands,
    bsa: &OblivionBsaAssets,
    item: &InvItemRow,
    left: Val,
) {
    spawn_bsa_popup_card(root, bsa, ITEM_POPUP_WIDTH_PX, left, Val::Percent(18.0), |pop| {
        populate_item_popup_body(pop, bsa, item);
    });
}

/// Remastered Inventory item tooltip card anchored in the bottom-right corner above the
/// prompt bar so it never overlaps the right-side 3D character preview (`111-ref_02`).
pub fn draw_item_popup_remastered(
    root: &mut ChildSpawnerCommands,
    bsa: &OblivionBsaAssets,
    item: &InvItemRow,
) {
    super::style::spawn_bsa_popup_card_right(
        root,
        bsa,
        ITEM_POPUP_WIDTH_PX,
        Val::Px(REMASTERED_ITEM_POPUP_RIGHT_PX),
        Val::Px(REMASTERED_ITEM_POPUP_BOTTOM_PX),
        |pop| {
            populate_item_popup_body(pop, bsa, item);
        },
    );
}

fn populate_item_popup_body(
    pop: &mut ChildSpawnerCommands,
    bsa: &OblivionBsaAssets,
    item: &InvItemRow,
) {
    use super::retained::{Detail, Portrait};
    pop.spawn(Node {
        align_items: AlignItems::Center,
        column_gap: Val::Px(8.),
        ..default()
    })
    .with_children(|hdr| {
        hdr.spawn((
            Portrait,
            ImageNode::default(),
            Node {
                width: Val::Px(40.),
                height: Val::Px(40.),
                ..default()
            },
            Pickable::IGNORE,
        ));
        hdr.spawn(Node {
            flex_direction: FlexDirection::Column,
            ..default()
        })
        .with_children(|t| {
            t.spawn((Detail(0), body_text(&item.name, 16., INK_ROYAL_BLUE)));
            t.spawn((Detail(1), body_text(item.kind_label(), 12.5, INK_MUTED)));
        });
    });
    spawn_bsa_popup_divider(pop, bsa);
    for (k, color) in [INK_DARK, INK_BODY, CRIMSON, INK_DARK, INK_DARK, MAGICKA_BLUE, INK_BODY]
        .into_iter()
        .enumerate()
    {
        pop.spawn((Detail(k + 2), body_text("", 13., color)));
    }
}

#[cfg(test)]
mod effect_tests {
    use super::*;
    use fnv_game::oblivion_magic::{
        CastDelivery, EffectItemDef, EnchantmentDef, EnchantmentType, MagicSchool,
        OblivionMagicData, OblivionMagicEffectDef,
    };

    #[test]
    fn scroll_book_enam_resolves_and_formats_enchantment_effects() {
        let mut magic = OblivionMagicData::default();
        magic.magic_effects.insert(
            FormId(0x10),
            OblivionMagicEffectDef {
                form_id: FormId(0x10),
                edid: "CHML".into(),
                sig: *b"CHML",
                name: "Chameleon".into(),
                description: String::new(),
                model_path: String::new(),
                icon_path: String::new(),
                flags: 0,
                base_cost: 0.63,
                associated_item: FormId(0),
                school: MagicSchool::Illusion,
                resist_value: -1,
                counter_effect_count: 0,
                counter_effects: Vec::new(),
                light_id: FormId(0),
                projectile_speed: 0.0,
                enchant_effect_id: FormId(0),
                enchant_shader_id: FormId(0),
                casting_sound_id: FormId(0),
                bolt_sound_id: FormId(0),
                hit_sound_id: FormId(0),
                area_sound_id: FormId(0),
                ce_enchant_factor: 1.0,
                ce_barter_factor: 1.0,
            },
        );
        magic.magic_effects_by_sig.insert(*b"CHML", FormId(0x10));
        let ench_id = FormId(0x0005_0001);
        let scroll_id = FormId(0x0005_0002);
        magic.enchantments.insert(
            ench_id,
            EnchantmentDef {
                form_id: ench_id,
                edid: "SynthScrollEnch".into(),
                enchantment_type: EnchantmentType::Scroll,
                charge_amount: 0,
                enchant_cost: 25,
                flags: 0,
                effects: vec![EffectItemDef {
                    effect_sig: *b"CHML",
                    magnitude: 35,
                    area: 0,
                    duration: 30,
                    delivery: CastDelivery::OnSelf,
                    actor_value: -1,
                }],
            },
        );

        let mut book_map = std::collections::HashMap::new();
        book_map.insert(scroll_id, ench_id);
        assert_eq!(resolve_item_enchantment_id(scroll_id, None, Some(&book_map)), Some(ench_id));
        assert_eq!(resolve_item_enchantment_id(FormId(0x9999), None, Some(&book_map)), None);

        let line = format_effect_item(&magic.enchantments[&ench_id].effects[0], &magic, true);
        assert_eq!(line, "Chameleon 35 pt for 30s on Self");

        // Area + Target delivery also formats cleanly.
        let area_eff = EffectItemDef {
            effect_sig: *b"CHML",
            magnitude: 20,
            area: 10,
            duration: 15,
            delivery: CastDelivery::OnTarget,
            actor_value: -1,
        };
        assert_eq!(format_effect_item(&area_eff, &magic, true), "Chameleon 20 pt in 10 ft for 15s on Target");
    }
}
