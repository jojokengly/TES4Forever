//! Standalone actor hits own only the on-strike magic. Physical damage and
//! OnHitWith remain in Game::hit, and live hosts resolve their own contacts.
use super::{self_cast::available, FormId, Game};
use crate::oblivion_magic::{CastDelivery, EnchantmentType};

const PLAYER: FormId = FormId::PLAYER_REF;

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Strike {
    weapon: FormId,
    source: FormId,
    target: FormId,
    cell: FormId,
}

impl Strike {
    pub(super) fn equipped(g: &Game<'_>, weapon: FormId, target: FormId) -> Option<Self> {
        let cell = g.cell_of(PLAYER)?;
        let base = g.unclone(weapon);
        if target == PLAYER
            || !g.present(PLAYER)
            || g.is_dead(PLAYER)
            || g.is_out_cold(PLAYER)
            || !g.living_spell_actor(target)
            || g.cell_of(target) != Some(cell)
            || g.is_immune(target)
            || !available(g, base)
            || g.data.sig(base) != Some(*b"WEAP")
            || !matches!(g.data.weapon_anim_types.get(&base), Some(1 | 2))
            || !g.world.forms.item(base)?.listed(true)
            || g.world.effective_non_playable(weapon)
        {
            return None;
        }
        let source = g.object_effect(weapon)?;
        let inventory = g.world.peek(PLAYER)?.inventory.as_ref()?;
        let mut worn = inventory
            .groups()
            .filter(|(id, extra, _)| extra.equipped && g.data.sig(g.unclone(*id)) == Some(*b"WEAP"));
        let (id, unit, count) = worn.next()?;
        let condition = unit.condition.unwrap_or(1.);
        (id == weapon && count == 1 && worn.next().is_none() && condition.is_finite() && condition > 0.).then_some(
            Self {
                weapon,
                source,
                target,
                cell,
            },
        )
    }

    pub(super) fn deliver(self, g: &mut Game<'_>) -> Result<(), &'static str> {
        let Self {
            source, target, weapon, ..
        } = self;
        let data = g.data;
        let catalog = data.headless_magic.as_deref().ok_or("missing magic catalog")?;
        let ench = catalog.enchantments.get(&source).ok_or("missing weapon enchantment")?;
        if !available(g, source)
            || data.sig(source) != Some(*b"ENCH")
            || data.enchantment_types.get(&source) != Some(&2)
            || ench.form_id != source
            || ench.enchantment_type != EnchantmentType::Weapon
        {
            return Err("invalid weapon enchantment");
        }
        // No persistent per-copy charge authority in this host. Never seed
        // a charge from the base weapon or pay for an attack with Magicka.
        if ench.enchant_cost != 0 {
            return Err("weapon strike requires persistent charge");
        }
        let slots = g.applied_effects(source);
        if slots.is_empty() || slots.len() != ench.effects.len() {
            return Err("incomplete weapon effects");
        }
        for (index, (slot, effect)) in slots.iter().zip(&ench.effects).enumerate() {
            if effect.delivery != CastDelivery::OnTouch
                || effect.area != 0
                || slot.area != 0
                || !slot.conditions.is_empty()
                || effect.effect_sig != *b"SEFF"
                || slot.duration != effect.duration
                || slot.magnitude != effect.magnitude
                || g.effect_removed(source, index)
                || g.gaps.effect_bases.contains_key(&(source, index))
                || (0..3).any(|field| g.effect_overrides.contains_key(&(source, index, field)))
                || !available(g, slot.effect)
                || data.sig(slot.effect) != Some(*b"MGEF")
                || data.mgef_by_fourcc.get(&effect.effect_sig) != Some(&slot.effect)
                || catalog.effect_by_sig(effect.effect_sig).map(|m| m.form_id) != Some(slot.effect)
            {
                return Err("unsupported weapon effect");
            }
            let sc = data
                .script_effects
                .get(&(source, index))
                .ok_or("missing strike script")?;
            if !available(g, sc.script) || data.enabled_script(sc.script).is_none() {
                return Err("invalid strike script");
            }
        }
        // OnHitWith and ability callbacks may remove the weapon or victim.
        if Self::equipped(g, weapon, target) != Some(self) {
            return Err("invalidated strike");
        }
        g.sync_actor_effects(target);
        let caster = g.spell_actor_snapshot(PLAYER, catalog).ok_or("missing attacker")?;
        let victim = g.spell_actor_snapshot(target, catalog).ok_or("missing recipient")?;
        let mut charge = 0.;
        let strike = g
            .player
            .oblivion_magic
            .as_ref()
            .ok_or("missing magic state")?
            .strike_with_enchanted_weapon(ench, &mut charge, catalog, &caster, &victim)
            .map_err(|_| "weapon strike rejected")?;
        for effect in &strike.outcomes {
            if Self::equipped(g, weapon, target) != Some(self) {
                return Err("invalidated strike");
            }
            g.apply_oblivion_actor_impact(source, PLAYER, target, effect);
        }
        Ok(())
    }
}
