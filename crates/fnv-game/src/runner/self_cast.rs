//! TES4 headless player casting. Only delivery slots with an implemented
//! self consumer are admitted. The live pilot continues to own live casts.

use super::{resolve, FormId, Game, Json, Map};
use crate::oblivion_magic::{
    armor_spell_effectiveness, execute_effect, oblivion_cast_spell, ActiveEffectSourceKind, CastDelivery, MgefKind,
    SpellType, SummonSpawnRequest, TimedAttribute,
};
use crate::oblivion_rpg::{OblivionAttribute, OblivionAv, OblivionSkill};
use fnv_sim::forms::ArmorClass;
use serde_json::json;

const PLAYER: FormId = FormId::PLAYER_REF;

impl Game<'_> {
    /// Called at the game-time boundary, including ticks in nested runner
    /// waits. SCIT instances have their own VM clock and never tick here.
    pub(crate) fn tick_headless_magic(&mut self, dt: f32) {
        self.tick_headless_charms(dt);
        self.tick_commands(dt);
        let scale = self.time_scale() as f32;
        let Some(state) = self.player.oblivion_magic.as_mut() else {
            return;
        };
        if !state.power_cooldowns.is_empty() {
            state.tick_power_cooldowns(dt * scale);
        }
        if state.active_summon.is_none() && !state.active_effects.iter().any(|e| e.timed_spell_attribute()) {
            return;
        }
        let expired = if state.active_summon.is_some() {
            state.tick_timers(dt).expired_effects
        } else {
            state.tick_timed_attributes(dt)
        };
        state.revert_batch(&expired, self.player.oblivion.as_mut());
    }

    pub(crate) fn clear_headless_attributes(&mut self, source: Option<FormId>) {
        if self.is_oblivion() && self.data.headless_magic.is_some() {
            if let (Some(magic), Some(character)) = (&mut self.player.oblivion_magic, &mut self.player.oblivion) {
                magic.remove_timed_attributes(character, source);
            }
        }
    }

    pub(crate) fn dispel_headless_summon(&mut self, source: Option<FormId>) {
        if self.data.headless_magic.is_none() || !self.is_oblivion() {
            return;
        }
        let Some(state) = self.player.oblivion_magic.as_mut() else {
            return;
        };
        let Some(old) = state.active_summon.as_ref() else {
            return;
        };
        let id = old.source_spell;
        if source.is_some_and(|s| s != id) {
            return;
        }
        state.active_summon = None;
        state
            .active_effects
            .retain(|e| e.source != id || !MgefKind::from_sig(e.effect_sig).is_some_and(|kind| kind.is_summon()));
    }
}

pub(super) fn available(g: &Game<'_>, id: FormId) -> bool {
    id.0 != 0 && g.data.form_flags.get(&id).copied().unwrap_or_default() & fnv_esm::raw::record_flags::DELETED == 0
}

pub(super) fn check_player<'a>(
    g: &'a Game,
) -> Result<
    (
        &'a crate::oblivion_rpg::OblivionCharacterState,
        &'a crate::oblivion_magic::OblivionMagicState,
    ),
    String,
> {
    let pc = g.player.oblivion.as_ref().ok_or("no TES4 character")?;
    let state = g.player.oblivion_magic.as_ref().ok_or("no TES4 magic state")?;
    if g.paused()
        || g.is_dead(PLAYER)
        || !pc.health.is_finite()
        || pc.health <= 0.0
        || !pc.magicka.is_finite()
        || !pc.fatigue.is_finite()
        || g.player.controls_disabled[1]
        || g.oblivion_scripts.riding_horse
        || g.other.drivables.horses.mounted.is_some()
        || state.silenced
        || state.paralyzed
    {
        return Err("player cannot cast now".into());
    }
    Ok((pc, state))
}

enum Slot {
    Script,
    Summon(SummonSpawnRequest, f32),
    TimedAttribute(TimedAttribute),
}

pub(super) fn cast(g: &mut Game<'_>, name: &str, target: Option<&str>, obs: &mut Map<String, Json>) -> Result<(), String> {
    let data = g.data;
    let catalog = data.headless_magic.as_deref().ok_or("TES4 spell catalog unavailable")?;
    if target.is_some() {
        return Err("self cast does not accept an aimed target".into());
    }
    let id = resolve(g, name)?;
    let spell = catalog.spells.get(&id).ok_or("spell absent from TES4 catalog")?;
    if spell.form_id != id || !available(g, id) || data.sig(id) != Some(*b"SPEL") || !spell.spell_type.is_player_castable() {
        return Err("not a player-castable spell".into());
    }
    let (pc, state) = check_player(g)?;
    if !crate::oblivion_magic::purchase::knows(g, id) {
        return Err("player does not know this spell".into());
    }
    if spell.spell_type == SpellType::Power && !state.can_use_greater_power(id) {
        return Err("power on cooldown".into());
    }

    let slots = data.effect_items.get(&id).ok_or("missing spell effects")?;
    if slots.is_empty() || slots.len() != spell.effects.len() {
        return Err("incomplete spell effects".into());
    }
    let mut heavy = false;
    let mut light = false;
    if let Some(inv) = g.world.peek(PLAYER).and_then(|s| s.inventory.as_ref()) {
        for item in inv.equipped_iter().filter(|&i| data.sig(i) == Some(*b"ARMO")) {
            if let Some(armor) = g.world.forms.item(item) {
                if armor.armor_class == ArmorClass::Heavy {
                    heavy = true;
                } else {
                    light = true;
                }
            }
        }
    }
    let effectiveness = if spell.spell_type == SpellType::Spell {
        armor_spell_effectiveness(
            heavy,
            light,
            pc.skill(OblivionSkill::HeavyArmor),
            pc.skill(OblivionSkill::LightArmor),
        )
    } else {
        1.0
    };
    let actor = g.spell_actor_snapshot(PLAYER, catalog).ok_or("no TES4 caster snapshot")?;
    let mut resolved = Vec::new();
    for (index, (item, slot)) in spell.effects.iter().zip(slots).enumerate() {
        if item.delivery != CastDelivery::OnSelf || item.area != 0 || !slot.conditions.is_empty() {
            return Err("requires unsupported delivery, area or conditions".into());
        }
        let base = catalog.effect_by_sig(item.effect_sig).ok_or("missing magic effect")?;
        if base.form_id != slot.effect
            || !available(g, slot.effect)
            || data.sig(slot.effect) != Some(*b"MGEF")
            || data.mgef_by_fourcc.get(&item.effect_sig) != Some(&slot.effect)
            || item.area != slot.area
            || item.duration != slot.duration
            || item.magnitude != slot.magnitude
        {
            return Err("unresolved or mismatched magic effect".into());
        }
        // Validate EFIT before execute_effect's compatibility fallback.
        let attribute = if matches!(
            MgefKind::from_sig(item.effect_sig),
            Some(MgefKind::FortifyAttribute | MgefKind::DrainAttribute)
        ) {
            let attr = OblivionAttribute::from_av(item.actor_value).ok_or("invalid attribute selector")?;
            if slot.actor_value != Some(OblivionAv::Attribute(attr).to_game_av_code()) || item.duration == 0 {
                return Err("inconsistent attribute or unsupported instant effect".into());
            }
            Some(attr)
        } else {
            None
        };
        let outcome = execute_effect(item, catalog, &actor, &actor, effectiveness);
        let plan = if let Some(attr) = attribute {
            Slot::TimedAttribute(TimedAttribute::resolve(attr, &outcome).ok_or("invalid timed attribute")?)
        } else if outcome.script_effect_pending {
            let script = data.script_effects.get(&(id, index)).ok_or("missing script effect")?.script;
            if !available(g, script) || data.enabled_script(script).is_none() {
                return Err("missing script effect program".into());
            }
            Slot::Script
        } else if let Some(req) = outcome.summon_request {
            if !available(g, req.target_form_id)
                || !available(g, base.associated_item)
                || !matches!(data.sig(req.target_form_id).as_ref(), Some(b"CREA" | b"NPC_"))
                || req.duration_secs <= 0.0
            {
                return Err("unresolved summon or invalid duration".into());
            }
            Slot::Summon(req, outcome.effective_magnitude)
        } else {
            return Err("unsupported headless self effect".into());
        };
        resolved.push((base.school, plan));
    }
    // All slots are supported. Exactly one native cast owns mastery,
    // Magicka, fatigue and school XP. No per-effect payment.
    let cast = oblivion_cast_spell(g, spell, catalog, effectiveness, false).map_err(|e| e.to_string())?;
    let state = g.player.oblivion_magic.as_mut().expect("validated magic state");
    state.break_invisibility_on_action(false);
    if spell.spell_type == SpellType::Power {
        state.trigger_greater_power(id);
    }
    let kind = if spell.spell_type == SpellType::Spell {
        ActiveEffectSourceKind::Spell
    } else {
        ActiveEffectSourceKind::Power
    };
    if resolved.iter().any(|(_, slot)| matches!(slot, Slot::TimedAttribute(_))) {
        g.clear_headless_attributes(Some(id));
    }
    for (index, (school, effect)) in resolved.into_iter().enumerate() {
        match effect {
            Slot::TimedAttribute(change) => {
                let state = g.player.oblivion_magic.as_mut().expect("validated magic state");
                let ch = g.player.oblivion.as_mut().expect("validated character");
                state.start_timed_attribute(ch, id, index, kind, school, cast.magicka_cost, change);
            }
            Slot::Summon(req, magnitude) => {
                g.dispel_headless_summon(None);
                let state = g.player.oblivion_magic.as_mut().expect("validated magic state");
                state.summon_target(req.target_kind, req.target_form_id, id, req.duration_secs);
                state.add_or_refresh_effect_detailed(
                    id,
                    req.mgef_sig,
                    school,
                    magnitude,
                    req.duration_secs,
                    false,
                    false,
                    -1,
                    cast.magicka_cost,
                    kind,
                    Default::default(),
                );
            }
            Slot::Script => {
                g.start_oblivion_script_effect(PLAYER, id, index, Some(PLAYER));
            }
        }
        g.on_magic_effect_hit_code(PLAYER, slots[index].effect, Some(PLAYER));
    }
    obs.insert("spell".into(), json!(id));
    obs.insert("magicka_cost".into(), json!(cast.magicka_cost));
    obs.insert("effects".into(), json!(slots.len()));
    Ok(())
}
