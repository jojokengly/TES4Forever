//! TES4 standalone barter. A theft alarm alone is never a receipt.
use super::{
    json, menus, merchandise, merchant_stats, select_stock, sort_stock, FormId, Game, Json, Map,
};
use crate::oblivion_gmst::{OblivionGmstGameExt, OblivionGmstTable};
use crate::oblivion_rpg::OblivionSkill;
use crate::oblivion_scripts::{base_disposition, effective_disposition, GOLD_001};
use fnv_sim::inventory::Extra;
const PC: FormId = FormId::PLAYER_REF;

pub(super) struct Pickup {
    source: FormId,
    item: FormId,
    owner: FormId,
    count: i32,
    start: usize,
}

impl Pickup {
    pub(super) fn hand(g: &Game, source: FormId) -> Option<Self> {
        if !g.present(source) {
            return None;
        }
        let item = crate::functions::base_of(g, source)?;
        g.world.forms.item(item)?;
        let owner = g.owned_by_other(source)?.owner;
        let count = g.world.inspect_inventory(PC).map_or(0, |i| i.count(item));
        Some(Self {
            source,
            item,
            owner,
            count,
            start: g.events.len(),
        })
    }

    pub(super) fn finish(self, g: &mut Game, outcome: &Json, receipts: &mut Receipts) {
        // The outer hand activation must have transferred this item. Nested
        // scripted Activate and grants have a different outer result.
        if outcome["result"] != "picked_up" || outcome["item"] != self.item.to_string() {
            return;
        }
        let Some(n) = outcome["count"]
            .as_i64()
            .and_then(|v| i32::try_from(v).ok())
            .filter(|n| *n > 0)
        else {
            return;
        };
        if g.world
            .inspect_inventory(PC)
            .is_ok_and(|inv| inv.count(self.item) - self.count == n)
            && g.owned_by_other(self.source)
                .is_some_and(|o| o.owner == self.owner)
        {
            // A scripted removal or second addition during the hand callback
            // prevents attributing the surviving copy to this transfer.
            let mut changes = g.events[self.start..]
                .iter()
                .filter(|e| inventory_change(&e.kind) == Some(self.item));
            if matches!(changes.next().map(|e|&e.kind),Some(super::EventKind::ItemAdded{count,..}) if *count == n)
                && changes.next().is_none()
            {
                receipts.record(g, Some(self.source), None, self.item, n);
            }
        }
    }
}

fn inventory_change(kind: &super::EventKind) -> Option<FormId> {
    match kind {
        super::EventKind::ItemAdded { to: PC, item, .. }
        | super::EventKind::ItemRemoved { from: PC, item, .. } => Some(*item),
        _ => None,
    }
}

// Keep acquisition evidence separate from XOWN. A chest or cell owner
// does not become the item's owner for equipment, dropping or deposits.
// SaveLoad retains this runner session, while both actual ledgers must
// survive the snapshot independently. Unknown or mixed copies fail closed.
#[derive(Default)]
pub(super) struct Receipts(std::collections::BTreeMap<FormId, (i32, usize)>);

impl Receipts {
    pub(super) fn record(
        &mut self,
        g: &mut Game,
        reference: Option<FormId>,
        container: Option<FormId>,
        item: FormId,
        n: i32,
    ) {
        let cursor = g.events.len();
        if g.player_transferred_theft(reference, container, item, n) {
            let prior = self.0.get(&item).map_or(0, |r| r.0);
            if let Some(total) = prior.checked_add(n).filter(|&total| {
                g.world
                    .inspect_inventory(PC)
                    .is_ok_and(|inv| inv.count(item) == total)
            }) {
                self.0.insert(item, (total, cursor));
            }
        }
    }

    pub(super) fn reconcile(&mut self, g: &Game) {
        if self.0.is_empty() {
            return;
        }
        let Ok(inv) = g.world.inspect_inventory(PC) else {
            self.0.clear();
            return;
        };
        self.0.retain(|&item, (n, cursor)| {
            let fresh = inv.count(item) == *n
                && g.events[*cursor..]
                    .iter()
                    .all(|e| inventory_change(&e.kind) != Some(item));
            *cursor = g.events.len();
            fresh
        });
    }
}

fn speaker(g: &Game) -> Result<FormId, String> {
    let merchant = match g.menu {
        Some(menus::BARTER) => g
            .barter_requests
            .last()
            .filter(|r| r.opened_in_game)
            .map(|r| r.merchant),
        Some(menus::DIALOGUE) | None => g.dialogue_actor(),
        _ => None,
    }
    .ok_or("sell_item requires an active merchant")?;
    if g.dialogue_actor().is_some_and(|a| a != merchant)
        || g.starts_dead(merchant)
        || merchant == PC
        || g.loading
        || [merchant, PC]
            .iter()
            .any(|&id| !g.present(id) || g.is_dead(id) || g.is_out_cold(id))
        || g.services(merchant) & crate::services::TES4_GOODS == 0
    {
        return Err("barter unavailable".into());
    }
    let cell = g.cell_of(merchant).ok_or("merchant missing cell")?;
    let in_reach = crate::awareness::position(g, PC)
        .zip(crate::awareness::position(g, merchant))
        .is_some_and(|(a, b)| (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f32>() <= 150.0 * 150.0);
    if !in_reach || g.cell_of(PC) != Some(cell) || !g.loaded_cells.contains(&cell) {
        return Err("merchant outside current scene".into());
    }
    Ok(merchant)
}

fn foreign(g: &Game, e: Extra) -> bool {
    e.owner.is_some_and(|owner| {
        !g.counts_as_owner(
            PC,
            &crate::crime::Ownership {
                owner,
                rank: None,
                from_cell: false,
            },
        )
    })
}

pub(super) fn sell(
    g: &mut Game,
    receipts: &mut Receipts,
    item: Option<&str>,
    name: Option<&str>,
    index: Option<usize>,
    count: u16,
    obs: &mut Map<String, Json>,
) -> Result<(), String> {
    if count == 0 {
        return Err("positive sale count required".into());
    }
    let n = i32::from(count);
    let merchant = speaker(g)?;
    let base = crate::functions::base_of(g, merchant).ok_or("missing merchant base")?;
    if g.world.forms.item(GOLD_001).is_none()
        || [base, merchant, GOLD_001].iter().any(|id| {
            g.data
                .form_flags
                .get(id)
                .is_some_and(|flags| flags & fnv_esm::raw::record_flags::DELETED != 0)
        })
    {
        return Err("unavailable merchant or currency".into());
    }
    let actor = g.data.actors.get(&base).ok_or("missing merchant")?;
    let gold = actor
        .tes4_stats
        .as_ref()
        .and_then(|s| s.barter_gold)
        .filter(|v| *v > 0)
        .ok_or("merchant has no barter cap")?;
    let settings = OblivionGmstTable::from_game(g).ok_or("missing barter settings")?;
    let gmst = settings.barter_gmsts();
    let fence = actor
        .responsibility
        .is_some_and(|v| v < i64::from(gmst.low_responsibility_level));
    let skill = OblivionSkill::Mercantile;
    let mut pc = g.player.oblivion.clone();
    let initial = pc.as_ref().map_or(25, |p| p.skill(skill));
    let services = if initial >= 50 {
        crate::services::TES4_GOODS
    } else {
        g.services(merchant)
    };
    let mut player = g
        .world
        .inspect_inventory(PC)
        .map_err(|e| e.to_string())?
        .clone();
    let mut rows = Vec::new();
    for (id, e, qty) in player.groups() {
        if qty <= 0
            || id == GOLD_001
            || g.world.is_quest_item(id)
            || (!fence && (foreign(g, e) || g.oblivion_scripts.stolen_items.contains_key(&id)))
        {
            continue;
        }
        if let Some(row) = merchandise(g, PC, id, e, services) {
            rows.push(row);
        }
    }
    sort_stock(&mut rows);
    let row = select_stock(g, &rows, item, name, index)?;
    let id = row.item;
    if row.extra.equipped
        || row.extra.live
        || row.extra.condition.is_some_and(|c| !c.is_finite())
        || g.world.effective_non_playable(id)
        || g.data
            .form_flags
            .get(&id)
            .is_some_and(|flags| flags & fnv_esm::raw::record_flags::DELETED != 0)
    {
        return Err("unavailable sale row".into());
    }
    let stolen = receipts.0.contains_key(&id);
    let total = player.count(id);
    let ledger = g
        .oblivion_scripts
        .stolen_items
        .get(&id)
        .copied()
        .unwrap_or(0);
    // A base-only counter cannot prove which copy of a mixed stack was stolen.
    let expected = if stolen { total } else { 0 };
    if stolen && (!fence || receipts.0[&id].0 != total)
        || ledger != expected
        || g.oblivion_world.stolen_inventory.count(id) != ledger as u32
        || player
            .groups()
            .any(|(i, e, _)| i == id && e.owner.is_some() && foreign(g, e) != stolen)
    {
        return Err("mixed or unproven ownership".into());
    }
    // Inventory locals are stored by ordinal, not by condition or owner.
    if g.data.script_of_base(id).is_some()
        && player.groups().filter(|(i, _, _)| *i == id).count() != 1
    {
        return Err("ambiguous scripted stock".into());
    }
    if player
        .take_exact(id, n, row.extra)
        .iter()
        .map(|(_, qty)| qty)
        .sum::<i32>()
        != n
    {
        return Err("insufficient matching stock".into());
    }
    let (merc, luck) = merchant_stats(g, merchant);
    let shown = effective_disposition(g, merchant, PC);
    let mut disposition = shown.round().clamp(0., 100.) as u8;
    let mut paid = 0i32;
    // One accepted default-slider order, priced as consecutive live units.
    // No script can run while the two inventories are being prepared.
    for _ in 0..n {
        let level = pc.as_ref().map_or(initial, |p| p.skill(skill));
        let bonus = if level >= 100 {
            gmst.extra_barter_gold_master.max(0)
        } else {
            0
        };
        let cap = i32::from(gold)
            .checked_add(g.oblivion_scripts.investment_gold.max(0))
            .and_then(|c| c.checked_add(bonus))
            .ok_or("barter cap overflow")?;
        let price = row
            .quote(level, merc, luck, disposition, &settings, false)
            .min(cap);
        paid = paid.checked_add(price).ok_or("sale total overflow")?;
        disposition = disposition
            .saturating_add((price / 100).min(100) as u8)
            .min(100);
        if let Some(state) = pc.as_mut() {
            state.add_skill_xp(skill, 1.5);
        }
    }
    let proceeds = player
        .count(GOLD_001)
        .checked_add(paid)
        .ok_or("gold overflow")?;
    if player.add(GOLD_001, paid) != proceeds {
        return Err("incomplete payment".into());
    }
    let credit = if stolen { paid } else { 0 };
    let next = g
        .oblivion_scripts
        .amount_sold_stolen
        .checked_add(credit)
        .ok_or("fencing total overflow")?;
    let mut stock = g
        .world
        .inventory_mut(merchant)
        .map_err(|e| e.to_string())?
        .clone();
    let capacity = stock
        .count(id)
        .checked_add(n)
        .ok_or("merchant stock full")?;
    if stock.add_extra(
        id,
        n,
        Extra {
            owner: None,
            ..row.extra
        },
    ) != capacity
    {
        return Err("incomplete delivery".into());
    }
    let adjusted =
        (base_disposition(g, merchant, PC) + f64::from(disposition) - shown).clamp(0., 100.);
    // Both inventories are materialized and distinct. No mutation of the
    // world between these two replacements can invalidate the second handle.
    *g.world.inventory_mut(merchant).map_err(|e| e.to_string())? = stock;
    *g.world
        .inventory_mut(PC)
        .expect("validated player inventory") = player;
    g.player.oblivion = pc;
    g.extra
        .entry(merchant)
        .or_default()
        .dispositions
        .insert(PC, adjusted);
    g.oblivion_scripts.service_refusal_reason = 0;
    if stolen {
        if ledger == n {
            receipts.0.remove(&id);
            g.oblivion_scripts.stolen_items.remove(&id);
        } else {
            receipts.0.insert(id, (ledger - n, g.events.len()));
            g.oblivion_scripts.stolen_items.insert(id, ledger - n);
        }
        g.oblivion_world.stolen_inventory.remove(id, n as u32);
        g.oblivion_scripts.amount_sold_stolen = next;
    }
    g.transferred_item_events(PC, merchant, id, n);
    g.on_sell(merchant, id);
    obs.insert("merchant".into(), json!(merchant.to_string()));
    obs.insert("item".into(), json!(id.to_string()));
    obs.insert("count".into(), json!(n));
    obs.insert("price".into(), json!(paid));
    obs.insert("stolen_count".into(), json!(if stolen { n } else { 0 }));
    obs.insert("stolen_gold".into(), json!(credit));
    Ok(())
}
