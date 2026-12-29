//! TES4 spell merchant offers and atomic purchases shared by the live menu and runner.
use super::{OblivionMagicData, SpellType};
use crate::{game::Game, oblivion_scripts::GOLD_001, services::TES4_SPELLS};
use fnv_sim::{FormId, World};
use std::collections::BTreeSet;

const PLAYER: FormId = FormId::PLAYER_REF;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Quote {
    pub seller: FormId,
    pub serial: u32,
    pub spell: FormId,
    pub cost: i32,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Refusal {
    Changed,
    Known,
    Funds,
    Payment,
}

#[derive(Debug)]
pub struct Receipt {
    pub before: i32,
    pub after: i32,
}

/// A removed base spell remains unknown until legitimately relearned.
pub(crate) fn knows(g: &Game<'_>, id: FormId) -> bool {
    let extra = g.extra.get(&PLAYER);
    !extra.is_some_and(|e| e.removed_spells.contains(&id))
        && (g.player.oblivion.as_ref().is_some_and(|pc| pc.known_spells.contains(&id))
            || extra.is_some_and(|e| e.spells.contains(&id))
            || g.data.actors.get(&FormId::PLAYER_BASE).is_some_and(|a| a.spells.contains(&id)))
}

pub fn offers(g: &Game<'_>, world: &World<'_>, seller: FormId, magic: &OblivionMagicData) -> Vec<(FormId, String, i32)> {
    if !g.is_oblivion() || g.player.oblivion.is_none() || g.dialogue_actor() != Some(seller)
        || g.dialogue.as_ref().is_some_and(|d| d.ending)
        || seller == PLAYER || !world.present(seller) || g.is_dead(seller) || g.services(seller) & TES4_SPELLS == 0
    {
        return vec![];
    }
    let base = world.peek(seller).map(|r| r.base).or_else(|| world.placed.get(seller).map(|r| r.base));
    let Some(actor) = base.and_then(|b| g.data.actors.get(&b)) else { return vec![] };
    let mut seen = BTreeSet::new();
    let mut rows = vec![];
    for &id in &actor.spells {
        let Some(sp) = magic.spells.get(&id) else { continue };
        if !seen.insert(id) || id.0 == 0 || g.data.sig(id) != Some(*b"SPEL")
            || g.data.form_flags.get(&id).copied().unwrap_or_default() & fnv_esm::raw::record_flags::DELETED != 0
            || g.data.spell_types.get(&id) != Some(&0) || sp.spell_type != SpellType::Spell || sp.effects.is_empty()
        {
            continue;
        }
        // Preserve the live menu's pricing rule. Never wrap a plugin's quote.
        if let Some(cost) = i32::try_from(sp.cost.max(10)).ok().and_then(|c| c.checked_mul(3)) {
            rows.push((id, sp.name.clone(), cost));
        }
    }
    rows.sort_by(|a, b| a.1.cmp(&b.1));
    rows
}

pub fn select(rows: &[(FormId, String, i32)], magic: &OblivionMagicData, spell: Option<&str>, name: Option<&str>) -> Option<usize> {
    let mut found = rows.iter().enumerate().filter(|(_, (id, label, _))| match (spell, name) {
        (Some(key), None) if key.starts_with("0x") || key.starts_with("0X") => key.parse::<FormId>().ok() == Some(*id),
        (Some(key), None) if !key.is_empty() => magic.spells.get(id).is_some_and(|s| s.edid.eq_ignore_ascii_case(key)),
        (None, Some(key)) if !key.is_empty() => label == key,
        _ => false,
    });
    let (index, _) = found.next()?;
    found.next().is_none().then_some(index)
}

/// Revalidate against the current seller and authoritative world immediately
/// before committing. Live uses SimState, the headless game owns its own world.
pub fn purchase(g: &mut Game<'_>, live: Option<&mut World<'_>>, magic: &OblivionMagicData, quote: Quote) -> Result<Receipt, Refusal> {
    let Quote { seller, serial, spell, cost } = quote;
    if g.dialogue_serial != serial || !offers(g, live.as_deref().unwrap_or(&g.world), seller, magic)
        .iter().any(|row| row.0 == spell && row.2 == cost)
    {
        return Err(Refusal::Changed);
    }
    if knows(g, spell) {
        return Err(Refusal::Known);
    }
    let pc = g.player.oblivion.as_mut().ok_or(Refusal::Changed)?;
    let inventory = match live {
        Some(world) => world.inventory_mut(PLAYER),
        None => g.world.inventory_mut(PLAYER),
    }.map_err(|_| Refusal::Payment)?;
    let before = inventory.count(GOLD_001);
    if inventory.free_count(GOLD_001) < cost {
        return Err(Refusal::Funds);
    }
    // Removal can be partial. Publish the staged inventory only after verifying
    // the exact debit. Learning is a book update, never an effect application.
    let mut staged = inventory.clone();
    if staged.remove(GOLD_001, cost) != cost || staged.count(GOLD_001) != before - cost {
        return Err(Refusal::Payment);
    }
    *inventory = staged;
    let extra = g.extra.entry(PLAYER).or_default();
    extra.removed_spells.retain(|&id| id != spell);
    if !extra.spells.contains(&spell) {
        extra.spells.push(spell);
    }
    if !pc.known_spells.contains(&spell) {
        pc.known_spells.push(spell);
    }
    Ok(Receipt { before, after: before - cost })
}
