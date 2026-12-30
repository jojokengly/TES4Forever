//! Stable Oblivion (TES4) Barter row identity model & pricing (`T141` / `P1-B2`).
//!
//! Ensures the drawn barter list and the committed trade action use the exact same
//! stable row identity (`BarterRowKey`), sorting order, and unit gold quote, and
//! never substitutes player inventory when a merchant's stock is empty.

use super::submenus::{ContainerItemRow, ContainerSection};
use nvf_play::sim::SimState;
use fnv_game::oblivion_scripts::GOLD_001;
use fnv_sim::forms::BaseData;
use fnv_sim::inventory::Extra;
use fnv_sim::FormId;

/// Stable identity of one barterable inventory stack/instance.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct BarterRowKey {
    pub buy_tab: bool,
    pub owner: FormId,
    pub base_id: FormId,
    /// Quantized condition bits (or `u32::MAX` when pristine/unset) so distinct-condition
    /// instances of the same base item never collide.
    pub condition_bits: u32,
    pub mods: u8,
    /// Stack ownership reference/faction (`Extra::owner`) so identical-condition stacks
    /// with distinct owners never collide (`B138`).
    pub item_owner: Option<FormId>,
    pub equipped: bool,
}

impl BarterRowKey {
    pub fn from_extra(buy_tab: bool, owner: FormId, base_id: FormId, extra: Extra) -> Self {
        Self {
            buy_tab,
            owner,
            base_id,
            condition_bits: extra.condition.map_or(u32::MAX, f32::to_bits),
            mods: extra.mods,
            item_owner: extra.owner,
            equipped: extra.equipped,
        }
    }
}

/// Complete barter row shared between drawer and commit validation.
#[derive(Clone, Debug, PartialEq)]
pub struct BarterRow {
    pub key: BarterRowKey,
    pub extra: Extra,
    pub item: ContainerItemRow,
    /// Exact displayed and committed gold price for 1 unit of this item.
    pub quote: i32,
    pub count: i32,
    pub available: bool,
}

/// Complete Oblivion barter pricing inputs for a merchant session (`B39`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BarterPricingContext {
    pub player_mercantile: u8,
    pub merchant_mercantile: u8,
    pub merchant_luck: u8,
    pub disposition: u8,
    pub haggle_slider: u8,
    pub merchant_gold_cap: u32,
}

impl Default for BarterPricingContext {
    fn default() -> Self {
        Self {
            player_mercantile: 25,
            merchant_mercantile: 50,
            merchant_luck: 50,
            disposition: 50,
            haggle_slider: 0,
            merchant_gold_cap: 800,
        }
    }
}

/// Canonical Oblivion unit gold quote driven by Merchant Mercantile, Disposition
/// (`fBarterDispBase`), Player Mercantile (`100` Master = `100/100`), Haggle Slider,
/// Novice wear penalty (`< 25`), and GMST barter anchors (`B39`).
pub fn barter_unit_quote_with_context(
    base_val: i32,
    buy_tab: bool,
    item_condition_ratio: f32,
    ctx: BarterPricingContext,
    gmst: &fnv_game::oblivion_gmst::OblivionGmstTable,
) -> i32 {
    let base = base_val.max(1);
    if ctx.player_mercantile >= 100 {
        return if !buy_tab && ctx.merchant_gold_cap > 0 {
            base.min(ctx.merchant_gold_cap as i32)
        } else {
            base
        };
    }
    let (buy_mult, sell_mult) = fnv_game::oblivion_economy_social::oblivion_barter_price_multipliers(
        ctx.player_mercantile,
        ctx.merchant_mercantile,
        f32::from(ctx.merchant_luck),
        ctx.disposition,
        f32::from(ctx.haggle_slider),
        item_condition_ratio,
        gmst,
    );
    if buy_tab {
        (base as f32 * buy_mult).ceil().max(1.0) as i32
    } else {
        let raw = (base as f32 * sell_mult).round().max(1.0) as i32;
        if ctx.merchant_gold_cap > 0 {
            raw.min(ctx.merchant_gold_cap as i32)
        } else {
            raw
        }
    }
}

/// Canonical unit gold quote used identically in both Barter draw and Barter commit.
pub fn barter_unit_quote(
    base_val: i32,
    buy_tab: bool,
    player_mercantile: u8,
    haggle_slider: u8,
    merchant_gold_cap: u32,
) -> i32 {
    let gmst = fnv_game::oblivion_gmst::OblivionGmstTable::canonical_defaults();
    barter_unit_quote_with_context(
        base_val,
        buy_tab,
        1.0,
        BarterPricingContext {
            player_mercantile,
            merchant_mercantile: 50,
            merchant_luck: 50,
            disposition: 50,
            haggle_slider,
            merchant_gold_cap,
        },
        &gmst,
    )
}

fn section_sort_rank(sec: ContainerSection) -> u8 {
    match sec {
        ContainerSection::Weapons => 0,
        ContainerSection::Armor => 1,
        ContainerSection::Alchemy => 2,
        ContainerSection::Misc => 3,
    }
}

/// Builds the authoritative, deterministically sorted barter row list using full Oblivion
/// pricing context (`disposition`, `merchant_mercantile`, `merchant_luck`, `player_mercantile`,
/// `haggle_slider`, `merchant_gold_cap`, live GMST table).
///
/// Crucially: NEVER substitutes player inventory when the merchant's stock is empty!
pub fn build_barter_rows_with_context(
    sim: &SimState,
    buy_tab: bool,
    merchant: FormId,
    ctx: BarterPricingContext,
    gmst: &fnv_game::oblivion_gmst::OblivionGmstTable,
) -> Vec<BarterRow> {
    live_rows(sim, buy_tab, merchant, ctx, gmst, None)
}

/// [documented: UESP TES4 Mod File Format ACHR/XMRC; CS Wiki SetMerchantContainer, RemoveMerchantContainer]
/// [design] Collect a merchant's eligible vendor containers without letting cell ownership
/// scans resurrect cleared, replaced, or personal/bedroom chests:
/// 1. If `RemoveMerchantContainer` cleared the link (`merchant_container_cleared`), return empty.
/// 2. If a runtime `SetMerchantContainer` override is active, return only that link iff it
///    resolves to a present `CONT` (never resurrects the replaced chest or scans remote cells
///    from a disabled/non-container link).
/// 3. If an authored `ACHR.XMRC` link is present, verify it resolves to a live `CONT` BEFORE
///    scanning only its verified shop cell (`cell_of(placed_mc)`) for explicitly-owned
///    (`!from_cell`) `CONT`s, preserving legitimately shared explicit `XMRC` links and never
///    scanning the merchant's current bedroom/personal cell when away from the shop.
/// 4. Only when no `XMRC` link exists at all (and none was cleared), NEVER scan an arbitrary
///    visited cell (e.g., a bedroom/private room) solely on ownership + item category: require
///    BOTH that the merchant is currently in their authored home/shop cell (`home_cell`) AND
///    affirmative shop-container evidence (`Container::respawns` `CONT.DATA & 0x02` or an
///    authored unkeyed `RequiresKey` vendor lock on the winning placed `REFR`: `XLOC level >= 100,
///    key == None`, completely independent of runtime `Lock`/`Unlock` mutations [observed: 4/4
///    unlinked vendor chests in 2006 GOG Oblivion.esm v1.2.0416: EtiraMoslinRef 0x93692 and
///    CandiceCorgine 0x52ca..cc, vs 0 personal/bedroom/treasury chests]).
pub(crate) fn stock_sources(
    sim: &SimState,
    merchant: FormId,
    game: &fnv_game::Game<'_>,
) -> Vec<FormId> {
    let world = &sim.world;
    let cell_of = |id| match world.peek(id) {
        Some(r) => r.cell,
        None => sim.refs.get(id)?.cell,
    };
    let is_present_cont = |id| {
        let base = world
            .peek(id)
            .map(|r| r.base)
            .or_else(|| sim.refs.get(id).map(|r| r.base));
        base.and_then(|b| sim.forms.sig(b)) == Some(*b"CONT") && world.present(id)
    };
    let scan_owned_in_cell = |cell: FormId, out: &mut Vec<FormId>| {
        let mut cell_ids = sim.refs.by_cell.get(&cell).cloned().unwrap_or_default();
        world.changed_in_cell(cell, &mut cell_ids);
        cell_ids.retain(|&id| {
            is_present_cont(id)
                && cell_of(id) == Some(cell)
                && game
                    .ownership_in(world, id)
                    .is_some_and(|o| !o.from_cell && game.counts_as_owner(merchant, &o))
        });
        out.extend(cell_ids);
    };
    if game
        .extra
        .get(&merchant)
        .is_some_and(|e| e.merchant_container_cleared)
    {
        return Vec::new();
    }
    if let Some(override_mc) = game
        .extra
        .get(&merchant)
        .and_then(|e| e.merchant_container)
    {
        return is_present_cont(override_mc)
            .then_some(override_mc)
            .into_iter()
            .collect();
    }
    if let Some(placed_mc) = sim.refs.get(merchant).and_then(|r| r.merchant_container) {
        if !is_present_cont(placed_mc) {
            return Vec::new();
        }
        let mut ids = vec![placed_mc];
        if let Some(shop_cell) = cell_of(placed_mc) {
            scan_owned_in_cell(shop_cell, &mut ids);
        }
        ids.sort_unstable();
        ids.dedup();
        return ids;
    }
    let Some(home_cell) = sim.refs.get(merchant).and_then(|r| r.cell) else {
        return Vec::new();
    };
    if cell_of(merchant) != Some(home_cell) {
        return Vec::new();
    }
    let is_unlinked_shop_cont = |id| {
        let base = world
            .peek(id)
            .map(|r| r.base)
            .or_else(|| sim.refs.get(id).map(|r| r.base));
        let respawns = base
            .and_then(|b| sim.forms.get(b))
            .is_some_and(|b| matches!(&b.data, BaseData::Container(c) if c.respawns));
        let vendor_lock = sim
            .refs
            .get(id)
            .and_then(|r| r.lock)
            .is_some_and(|l| l.key.is_none() && l.level >= 100);
        respawns || vendor_lock
    };
    let mut ids = Vec::new();
    scan_owned_in_cell(home_cell, &mut ids);
    ids.retain(|&id| is_unlinked_shop_cont(id));
    ids.sort_unstable();
    ids.dedup();
    ids
}

pub(crate) fn live_rows(
    sim: &SimState,
    buy_tab: bool,
    merchant: FormId,
    ctx: BarterPricingContext,
    gmst: &fnv_game::oblivion_gmst::OblivionGmstTable,
    game: Option<&fnv_game::Game<'_>>,
) -> Vec<BarterRow> {
    let mut rows = Vec::new();
    let mut append = |owner| {
        let Some(inv) = sim.world.peek(owner).and_then(|r| r.inventory.as_ref()) else {
            return;
        };
        for (id, extra, count) in inv.groups() {
            if count <= 0 || id == GOLD_001 {
                continue;
            }
            let Some(base) = sim.forms.get(id) else {
                continue;
            };
            let BaseData::Item(it) = &base.data else {
                continue;
            };
            let name = base
                .name
                .clone()
                .or_else(|| base.edid.clone())
                .unwrap_or_else(|| format!("{id}"));
            let base_val = it.value.unwrap_or(1).max(1);
            let cond_ratio = extra.condition.unwrap_or(1.0).clamp(0.0, 1.0);
            let quote = barter_unit_quote_with_context(base_val, buy_tab, cond_ratio, ctx, gmst);
            let section = ContainerSection::of(Some(it.kind));
            let cond_pct = extra.condition.map(|c| (c * 100.0).round().max(0.0) as u32);
            let key = BarterRowKey::from_extra(buy_tab, owner, id, extra);
            let blocked_quest_item = !buy_tab && sim.world.is_quest_item(id);
            // Selection, display and commit share this projection, including the first row.
            if blocked_quest_item {
                continue;
            }
            rows.push(BarterRow {
                key,
                extra,
                item: ContainerItemRow {
                    name,
                    count: count as u32,
                    value: quote,
                    weight: it.weight.unwrap_or(0.0),
                    power: None,
                    condition: cond_pct,
                    section,
                    icon_raw: it.icon.clone(),
                },
                quote,
                count,
                available: count > 0 && (!buy_tab || ctx.merchant_gold_cap > 0 || quote > 0),
            });
        }
    };
    append(if buy_tab {
        merchant
    } else {
        FormId::PLAYER_REF
    });
    if let Some(g) = game.filter(|g| g.is_oblivion()) {
        if buy_tab {
            for owner in stock_sources(sim, merchant, g) {
                append(owner);
            }
        }
        let services = g.services(merchant);
        let fence = fnv_game::functions::base_of(g, merchant)
            .and_then(|id| g.data.actors.get(&id))
            .and_then(|a| a.responsibility)
            .is_some_and(|r| r < i64::from(gmst.barter_gmsts().low_responsibility_level));
        rows.retain(|row| {
            let id = row.key.base_id;
            // TES4 AIDT service classes differ from Fallout for clothing,
            // ingredients, apparatus, soul gems and potions.
            let category = match sim.forms.sig(id).as_ref() {
                Some(b"WEAP" | b"AMMO") => 1,
                Some(b"ARMO") => 1 << 1,
                Some(b"CLOT") => 1 << 2,
                Some(b"BOOK") => 1 << 3,
                Some(b"INGR") => 1 << 4,
                Some(b"LIGH") => 1 << 7,
                Some(b"APPA") => 1 << 8,
                Some(b"MISC") => 1 << 10,
                Some(b"SLGM") => 1 << 12,
                Some(b"ALCH") => 1 << 13,
                _ => return false,
            };
            if buy_tab {
                return services & category != 0 && !row.extra.equipped;
            }
            ctx.merchant_gold_cap > 0
                && (ctx.player_mercantile >= 50 || services & category != 0)
                && (!stolen(g, row) || fence)
        });
    }
    rows.sort_by(|a, b| {
        section_sort_rank(a.item.section)
            .cmp(&section_sort_rank(b.item.section))
            .then_with(|| a.item.name.cmp(&b.item.name))
            .then_with(|| a.key.base_id.0.cmp(&b.key.base_id.0))
            .then_with(|| a.key.condition_bits.cmp(&b.key.condition_bits))
            .then_with(|| a.key.equipped.cmp(&b.key.equipped))
            .then_with(|| a.key.owner.0.cmp(&b.key.owner.0))
    });
    rows
}

/// Builds the authoritative, deterministically sorted barter row list for either the
/// merchant's stock (`buy_tab == true`) or the player's stock (`buy_tab == false`).
///
/// Crucially: NEVER substitutes player inventory when the merchant's stock is empty!
pub fn build_barter_rows(
    sim: &SimState,
    buy_tab: bool,
    merchant: FormId,
    player_mercantile: u8,
    haggle_slider: u8,
    merchant_gold_cap: u32,
) -> Vec<BarterRow> {
    let gmst = fnv_game::oblivion_gmst::OblivionGmstTable::canonical_defaults();
    build_barter_rows_with_context(
        sim,
        buy_tab,
        merchant,
        BarterPricingContext {
            player_mercantile,
            merchant_mercantile: 50,
            merchant_luck: 50,
            disposition: 50,
            haggle_slider,
            merchant_gold_cap,
        },
        &gmst,
    )
}

/// A successful trade conveys ownership. Do this after payment so rollback
/// still addresses the exact original stack on a rejected transfer.
pub(super) fn clear_sale_owner(sim: &mut SimState, dest: FormId, row: &BarterRow) {
    if row.extra.owner.is_none() {
        return;
    }
    let item = row.key.base_id;
    let transferred = Extra {
        equipped: false,
        ..row.extra
    };
    if let Ok(inv) = sim.world.inventory_mut(dest) {
        for (extra, n) in inv.take_exact(item, 1, transferred) {
            inv.add_extra(
                item,
                n,
                Extra {
                    owner: None,
                    ..extra
                },
            );
        }
    }
}

pub(super) fn stolen(g: &fnv_game::Game<'_>, row: &BarterRow) -> bool {
    if let Some(owner) = row.extra.owner {
        return !g.counts_as_owner(
            FormId::PLAYER_REF,
            &fnv_game::crime::Ownership {
                owner,
                rank: None,
                from_cell: false,
            },
        );
    }
    g.oblivion_scripts
        .stolen_items
        .get(&row.key.base_id)
        .is_some_and(|n| *n > 0)
}

/// Resolves the active selection against freshly rebuilt rows.
///
/// - If `selected_key` is `Some(k)`, returns the matching row ONLY if it still exists and is
///   available (rejecting stale/removed items instead of silently buying the wrong neighbor!).
/// - If `selected_key` is `None`, falls back to `rows.get(fallback_index)` if available.
pub fn resolve_selected_barter_row<'a>(
    rows: &'a [BarterRow],
    selected_key: Option<&BarterRowKey>,
    fallback_index: usize,
) -> Option<(usize, &'a BarterRow)> {
    if let Some(key) = selected_key {
        let pos = rows.iter().position(|r| &r.key == key && r.available)?;
        return Some((pos, &rows[pos]));
    }
    rows.get(fallback_index)
        .filter(|r| r.available)
        .map(|r| (fallback_index, r))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_fixtures::{base, item, placed};
    use fnv_sim::forms::{ActorBase, BaseData, BaseForm, FormStore, ItemKind};
    use fnv_sim::refs::{PlacedRef, RefTable};
    use fnv_sim::SimConfig;

    fn actor_base(id: FormId, name: &str) -> BaseForm {
        BaseForm {
            sig: *b"NPC_",
            ..base(
                id.0,
                Some(name),
                BaseData::Actor(ActorBase {
                    entries: Vec::new(),
                    attributes: None,
                }),
            )
        }
    }

    fn item_base(id: FormId, name: &str, kind: ItemKind, value: i32) -> BaseForm {
        let mut data = item(kind);
        if let BaseData::Item(ref mut it) = data {
            it.value = Some(value);
            it.weight = Some(2.0);
        }
        base(id.0, Some(name), data)
    }

    #[test]
    fn empty_merchant_never_substitutes_player_stock() {
        let merchant = FormId(0x0001_5001);
        let merchant_base = FormId(0x0001_5101);
        let sword = FormId(0x0001_6001);
        let mut forms = FormStore::default();
        forms
            .bases
            .insert(FormId::PLAYER_BASE, actor_base(FormId::PLAYER_BASE, "Hero"));
        forms
            .bases
            .insert(merchant_base, actor_base(merchant_base, "Merchant"));
        forms.bases.insert(sword, item_base(sword, "Iron Longsword", ItemKind::Weapon, 40));
        let forms: &'static FormStore = Box::leak(Box::new(forms));
        let mut refs = RefTable::default();
        refs.refs.insert(
            merchant,
            PlacedRef {
                sig: *b"ACHR",
                ..placed(merchant.0, merchant_base.0, 0x200)
            },
        );
        let refs: &'static RefTable = Box::leak(Box::new(refs));
        let mut world = fnv_sim::World::new(forms, refs, SimConfig::default());
        world.add_item(FormId::PLAYER_REF, sword, 1).unwrap();
        let _ = world.get(merchant);
        let sim = SimState { forms, refs, world };

        let buy_rows = build_barter_rows(&sim, true, merchant, 25, 0, 800);
        assert!(
            buy_rows.is_empty(),
            "empty merchant stock must stay empty (never show player inventory)"
        );
        let sell_rows = build_barter_rows(&sim, false, merchant, 25, 0, 800);
        assert_eq!(sell_rows.len(), 1);
        assert_eq!(sell_rows[0].key.base_id, sword);
    }

    #[test]
    fn protected_first_stack_does_not_shift_sell_selection() {
        let merchant = FormId(40);
        let mut forms = FormStore::default();
        for id in [FormId::PLAYER_BASE, FormId(41)] {
            forms.bases.insert(id, actor_base(id, "Actor"));
        }
        for id in 1..=3 {
            forms.bases.insert(FormId(id), item_base(FormId(id), &format!("Row {id}"), ItemKind::Misc, 5));
        }
        let forms = Box::leak(Box::new(forms));
        let mut refs = RefTable::default();
        refs.refs.insert(merchant, PlacedRef { sig: *b"ACHR", ..placed(40, 41, 42) });
        let refs = Box::leak(Box::new(refs));
        let mut world = fnv_sim::World::new(forms, refs, SimConfig::default());
        for id in 1..=3 {
            world.add_item(FormId::PLAYER_REF, FormId(id), 1).unwrap();
        }
        world.set_quest_object(FormId(1), true);
        let mut sim = SimState { forms, refs, world };
        let shown = build_barter_rows(&sim, false, merchant, 25, 0, 800);
        assert_eq!(shown.len(), 2);
        for (index, expected) in [(1, FormId(3)), (0, FormId(2))] {
            let live = build_barter_rows(&sim, false, merchant, 25, 0, 800);
            let (_, row) = resolve_selected_barter_row(&live, Some(&shown[index].key), index).unwrap();
            assert_eq!(row.key.base_id, expected);
            assert_eq!(sim.world.transfer_exact(FormId::PLAYER_REF, merchant, row.key.base_id, 1, row.extra).unwrap(), 1);
        }
    }

    #[test]
    fn unsorted_mixed_stock_matches_draw_and_commit_identity_and_rejects_stale() {
        let merchant = FormId(0x0001_5002);
        let merchant_base = FormId(0x0001_5102);
        let misc_cup = FormId(0x0001_6010);
        let steel_sword = FormId(0x0001_6020);
        let mut forms = FormStore::default();
        forms
            .bases
            .insert(FormId::PLAYER_BASE, actor_base(FormId::PLAYER_BASE, "Hero"));
        forms
            .bases
            .insert(merchant_base, actor_base(merchant_base, "Merchant"));
        forms.bases.insert(misc_cup, item_base(misc_cup, "Pewter Cup", ItemKind::Misc, 5));
        forms.bases.insert(
            steel_sword,
            item_base(steel_sword, "Steel Longsword", ItemKind::Weapon, 100),
        );
        let forms: &'static FormStore = Box::leak(Box::new(forms));
        let mut refs = RefTable::default();
        refs.refs.insert(
            merchant,
            PlacedRef {
                sig: *b"ACHR",
                ..placed(merchant.0, merchant_base.0, 0x200)
            },
        );
        let refs: &'static RefTable = Box::leak(Box::new(refs));

        let mut world = fnv_sim::World::new(forms, refs, SimConfig::default());
        // Insert Misc BEFORE Weapon so raw iteration order differs from sorted section order!
        world.add_item(merchant, misc_cup, 2).unwrap();
        world.add_item(merchant, steel_sword, 1).unwrap();
        let mut sim = SimState { forms, refs, world };

        let rows = build_barter_rows(&sim, true, merchant, 25, 10, 800);
        assert_eq!(rows.len(), 2);
        // Weapons sort before Misc -> index 0 MUST be Steel Longsword, NOT Pewter Cup!
        assert_eq!(rows[0].key.base_id, steel_sword);
        assert_eq!(rows[1].key.base_id, misc_cup);
        assert_eq!(rows[0].item.value, rows[0].quote);

        let sword_key = rows[0].key.clone();
        let (_, resolved) = resolve_selected_barter_row(&rows, Some(&sword_key), 1).unwrap();
        assert_eq!(resolved.key.base_id, steel_sword);

        // Remove the sword from merchant stock -> stale key MUST be rejected (never silently buys cup!).
        let _ = sim.world.remove_item(merchant, steel_sword, 1);
        let rebuilt = build_barter_rows(&sim, true, merchant, 25, 10, 800);
        assert_eq!(rebuilt.len(), 1);
        assert!(
            resolve_selected_barter_row(&rebuilt, Some(&sword_key), 0).is_none(),
            "stale barter selection must be rejected"
        );
    }
}
