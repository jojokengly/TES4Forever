//! Inventory scrolls are paid in copies, independently of spell mastery.
use super::{
    resolve,
    self_cast::{available, check_player},
    EventKind, FormId, Game, Json, Map,
};
use crate::data::EffectItem;
use crate::oblivion_magic::{cast_scroll, CastDelivery, DeliverySpec, EnchantmentDef, EnchantmentType};
use serde_json::json;

const PLAYER: FormId = FormId::PLAYER_REF;

pub(super) struct ValidatedScroll<'a> {
    pub book: FormId,
    pub source: FormId,
    pub ench: &'a EnchantmentDef,
    pub deliveries: Vec<DeliverySpec>,
    pub slots: &'a [EffectItem],
}

/// Pre-commit validation shared by self and aimed scroll paths.
/// Borrows only `g.data` so callers may run geometry checks and consume later.
/// Zero scrolls, Magicka, or XP are consumed here (`item_count` never removes items).
pub(super) fn validate_carried<'a>(g: &mut Game<'a>, name: &str) -> Result<ValidatedScroll<'a>, String> {
    let data = g.data;
    let catalog = data
        .headless_magic
        .as_deref()
        .ok_or("missing magic catalog")?;
    check_player(g)?;
    let book = resolve(g, name)?;
    if !available(g, book)
        || data.sig(book) != Some(*b"BOOK")
        || !data.book_def(book).is_some_and(|b| b.scroll)
        || g.world.item_count(PLAYER, book).unwrap_or(0) < 1
    {
        return Err("a carried scroll is required".into());
    }
    let source = *data
        .book_enchantments
        .get(&book)
        .ok_or("missing scroll enchantment")?;
    let ench = catalog
        .enchantments
        .get(&source)
        .ok_or("unknown scroll enchantment")?;
    if !available(g, source)
        || data.sig(source) != Some(*b"ENCH")
        || ench.form_id != source
        || ench.enchantment_type != EnchantmentType::Scroll
        || data.enchantment_types.get(&source) != Some(&0)
    {
        return Err("invalid scroll enchantment".into());
    }
    let deliveries = cast_scroll(ench, catalog, false).map_err(|_| "empty scroll")?;
    let slots = data
        .effect_items
        .get(&source)
        .ok_or("missing scroll effects")?;
    if slots.len() != deliveries.len() || g.applied_effects(source).len() != slots.len() {
        return Err("incomplete scroll effects".into());
    }
    // Validate every slot before any copy is consumed (zero partial debit).
    for (index, slot) in slots.iter().enumerate() {
        let e = &ench.effects[index];
        if g.effect_removed(source, index) || !slot.conditions.is_empty() {
            return Err("unsupported scroll delivery or effect".into());
        }
        if !available(g, slot.effect)
            || data.sig(slot.effect) != Some(*b"MGEF")
            || catalog.effect_by_sig(e.effect_sig).map(|m| m.form_id) != Some(slot.effect)
            || data.mgef_by_fourcc.get(&e.effect_sig) != Some(&slot.effect)
            || slot.duration != e.duration
            || slot.magnitude != e.magnitude
            || slot.area != e.area
        {
            return Err("mismatched scroll effect".into());
        }
        if e.effect_sig == *b"SEFF" {
            let sc = data
                .script_effects
                .get(&(source, index))
                .ok_or("missing scroll script")?;
            if !available(g, sc.script)
                || data.sig(sc.script) != Some(*b"SCPT")
                || data.enabled_script(sc.script).is_none()
            {
                return Err("invalid scroll script".into());
            }
        }
    }
    Ok(ValidatedScroll {
        book,
        source,
        ench,
        deliveries,
        slots,
    })
}

/// Consume exactly one carried scroll copy with zero Magicka debit and zero XP.
pub(super) fn consume(g: &mut Game<'_>, book: FormId) -> Result<(), String> {
    if g.world
        .remove_item(PLAYER, book, 1)
        .map_err(|e| e.to_string())?
        != 1
    {
        return Err("scroll unavailable".into());
    }
    g.emit(EventKind::ItemRemoved {
        from: PLAYER,
        item: book,
        count: 1,
        silent: false,
    });
    g.player
        .oblivion_magic
        .as_mut()
        .expect("checked player")
        .break_invisibility_on_action(false);
    Ok(())
}

pub(super) fn cast(g: &mut Game, name: &str, obs: &mut Map<String, Json>) -> Result<(), String> {
    let valid = validate_carried(g, name)?;
    let book = valid.book;
    let source = valid.source;
    let slots = valid.slots;
    // No partial debit for a mixed scroll. Only scripted self slots have
    // a headless inventory consumer here.
    for (index, slot) in slots.iter().enumerate() {
        let e = &valid.ench.effects[index];
        if valid.deliveries[index].delivery != CastDelivery::OnSelf
            || e.area != 0
            || slot.area != 0
            || e.effect_sig != *b"SEFF"
        {
            return Err("unsupported scroll delivery or effect".into());
        }
    }
    consume(g, book)?;
    for (index, slot) in slots.iter().enumerate() {
        if !g.start_oblivion_script_effect(PLAYER, source, index, Some(PLAYER)) {
            return Err("scroll script could not start".into());
        }
        g.on_magic_effect_hit_code(PLAYER, slot.effect, Some(PLAYER));
    }
    obs.insert("item".into(), json!(book.to_string()));
    obs.insert("source".into(), json!(source.to_string()));
    obs.insert("effects".into(), json!(slots.len()));
    Ok(())
}
