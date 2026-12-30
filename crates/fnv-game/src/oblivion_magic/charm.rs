//! Only aimed runner casts own these timers. Live magic publishes its
//! own projection and never enters this adapter.
use super::{CastDelivery, EffectExecOutcome, MagicAiEvent};
use crate::game::Game;
use fnv_oblivion::script_state::HeadlessCharm;
use fnv_sim::FormId;
use std::time::Duration;

impl Game<'_> {
    /// Require one winning non-hostile, timed, direct Charm slot on both
    /// admission and load. Save references use the normal FormId remapper.
    pub(crate) fn charm_effect(&self, source: FormId) -> Option<FormId> {
        self.direct_timed_effect(source, *b"CHRM")
    }

    pub(super) fn direct_timed_effect(&self, source: FormId, sig: [u8; 4]) -> Option<FormId> {
        let data = self.data;
        let catalog = data.headless_magic.as_ref()?;
        let spell = catalog.spells.get(&source)?;
        let [item] = spell.effects.as_slice() else {
            return None;
        };
        let [slot] = data.effect_items.get(&source)?.as_slice() else {
            return None;
        };
        let effect = catalog.effect_by_sig(sig)?;
        (self.is_oblivion()
            && spell.form_id == source
            && spell.spell_type.is_player_castable()
            && data.sig(source) == Some(*b"SPEL")
            && data.sig(slot.effect) == Some(*b"MGEF")
            && item.effect_sig == sig
            && effect.form_id == slot.effect
            && !effect.is_hostile()
            && data
                .magic_effects
                .get(&slot.effect)
                .is_some_and(|m| m.flags & super::MGEF_FLAG_HOSTILE == 0)
            && data.mgef_by_fourcc.get(&sig) == Some(&slot.effect)
            && matches!(
                item.delivery,
                CastDelivery::OnTouch | CastDelivery::OnTarget
            )
            && item.area == 0
            && slot.area == 0
            && item.duration > 0
            && item.duration == slot.duration
            && item.magnitude > 0
            && item.magnitude == slot.magnitude
            && slot.conditions.is_empty()
            && [source, slot.effect].iter().all(|id| {
                data.form_flags.get(id).copied().unwrap_or_default()
                    & fnv_esm::raw::record_flags::DELETED
                    == 0
            }))
        .then_some(slot.effect)
    }

    pub(super) fn charm_contact(
        &mut self,
        source: FormId,
        caster: FormId,
        target: FormId,
        effect: &EffectExecOutcome,
    ) -> Option<u8> {
        let MagicAiEvent::Charm {
            disposition_bonus,
            duration_secs,
        } = effect.ai_event.as_ref()?
        else {
            return None;
        };
        if caster != FormId::PLAYER_REF
            || target == caster
            || !self.living_spell_actor(target)
            || !disposition_bonus.is_finite()
            || *disposition_bonus <= 0.0
            || !duration_secs.is_finite()
            || *duration_secs <= 0.0
        {
            return None;
        }
        let mgef = self.charm_effect(source)?;
        let base = self.spell_actor_base(target)?;
        let remaining = Duration::try_from_secs_f32(duration_secs.max(1.)).ok()?;
        let bonus = disposition_bonus.round().clamp(0., 100.) as u8;
        if bonus == 0 {
            return None;
        }
        self.oblivion_scripts.headless_charms.insert(
            target,
            HeadlessCharm {
                base,
                caster,
                source,
                effect: mgef,
                remaining,
                bonus,
            },
        );
        self.oblivion_charms.insert(target, (caster, bonus));
        self.on_magic_effect_hit_code(target, mgef, Some(caster));
        Some(bonus)
    }

    pub(crate) fn dispel_headless_charm(&mut self, target: FormId, source: Option<FormId>) {
        let rows = &mut self.oblivion_scripts.headless_charms;
        if rows
            .get(&target)
            .is_some_and(|row| source.is_none_or(|id| id == row.source))
        {
            rows.remove(&target);
            self.oblivion_charms.remove(&target);
        }
    }

    pub(crate) fn tick_headless_charms(&mut self, dt: f32) {
        if self.oblivion_scripts.headless_charms.is_empty() {
            return;
        }
        let Ok(step) = Duration::try_from_secs_f32(dt) else {
            return;
        };
        self.oblivion_scripts.headless_charms.retain(|id, row| {
            row.remaining = row.remaining.saturating_sub(step);
            let keep = !row.remaining.is_zero()
                && !self.extra.get(id).is_some_and(|x| x.dead)
                && !self.world.peek(*id).is_some_and(|s| s.deleted());
            if !keep {
                self.oblivion_charms.remove(id);
            }
            keep
        });
    }

    pub(crate) fn restore_headless_charms(&mut self) {
        let mut rows = std::mem::take(&mut self.oblivion_scripts.headless_charms);
        rows.retain(|&target, row| {
            row.caster == FormId::PLAYER_REF
                && target != row.caster
                && (1..=100).contains(&row.bonus)
                && !row.remaining.is_zero()
                && !self.is_dead(target)
                && self.spell_actor_base(target) == Some(row.base)
                && self.charm_effect(row.source) == Some(row.effect)
                && self
                    .data
                    .effect_items
                    .get(&row.source)
                    .and_then(|slots| slots.first())
                    .is_some_and(|slot| {
                        row.remaining <= Duration::from_secs(u64::from(slot.duration))
                    })
        });
        self.oblivion_charms
            .extend(rows.iter().map(|(&id, row)| (id, (row.caster, row.bonus))));
        self.oblivion_scripts.headless_charms = rows;
    }
}
