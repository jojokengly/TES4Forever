//! Aimed TES4 Command affects only the recipient’s decision toward its caster.
use super::{EffectExecOutcome, MagicAiEvent, MgefKind};
use crate::game::Game;
use fnv_oblivion::script_state::HeadlessCommand;
use fnv_sim::FormId;
use std::time::Duration;

impl Game<'_> {
    pub(crate) fn command_effect(&self, source: FormId) -> Option<FormId> {
        let catalog = self.data.headless_magic.as_ref()?;
        let sig = catalog.spells.get(&source)?.effects.first()?.effect_sig;
        if !matches!(
            MgefKind::from_sig(sig),
            Some(MgefKind::CommandCreature | MgefKind::CommandHumanoid)
        ) || catalog.effect_by_sig(sig)?.sig != sig
        {
            return None;
        }
        self.direct_timed_effect(source, sig)
    }

    pub(crate) fn command_base(&self, target: FormId) -> Option<FormId> {
        let base = self.spell_actor_base(target)?;
        (target != FormId::PLAYER_REF
            && matches!(&self.data.sig(base)?, b"NPC_" | b"CREA")
            && !self.is_dead(target)
            && !self.starts_dead(target)
            && !self
                .data
                .form_flags
                .get(&target)
                .is_some_and(|f| f & fnv_esm::raw::record_flags::DELETED != 0))
        .then_some(base)
    }

    fn command_valid(&self, target: FormId, row: &HeadlessCommand) -> bool {
        if !self.is_oblivion()
            || row.caster != FormId::PLAYER_REF
            || row.remaining.is_zero()
            || self.is_dead(row.caster)
            || self.command_base(target) != Some(row.base)
            || self.command_effect(row.source) != Some(row.effect)
        {
            return false;
        }
        let slot = &self.data.effect_items[&row.source][0];
        let creature = self.data.sig(row.base) == Some(*b"CREA");
        let expected = if creature { b"COCR" } else { b"COHU" };
        self.data.mgef_by_fourcc.get(expected) == Some(&row.effect)
            && row.remaining <= Duration::from_secs(u64::from(slot.duration))
    }

    pub(crate) fn command_pair(&self, actor: FormId, other: FormId) -> bool {
        other == FormId::PLAYER_REF && self.active_command(actor).is_some()
    }

    pub(crate) fn active_command(&self, target: FormId) -> Option<&HeadlessCommand> {
        let row = self.oblivion_scripts.headless_commands.get(&target)?;
        self.command_valid(target, row).then_some(row)
    }

    /// Consume only a resolved aimed contact. Hostile overrides never reach here.
    pub(crate) fn command_contact(
        &mut self,
        source: FormId,
        caster: FormId,
        target: FormId,
        outcome: &EffectExecOutcome,
    ) -> Result<bool, &'static str> {
        let effect = self.command_effect(source).ok_or("invalid source")?;
        let base = self.command_base(target).ok_or("invalid recipient")?;
        if caster != FormId::PLAYER_REF || self.is_dead(caster) || !self.living_spell_actor(target)
        {
            return Err("unavailable");
        }
        let (ceiling, seconds) = match outcome.ai_event.as_ref() {
            Some(MagicAiEvent::CommandCreature {
                max_level,
                duration_secs,
            }) if self.data.sig(base) == Some(*b"CREA")
                && self.data.mgef_by_fourcc.get(b"COCR") == Some(&effect) =>
            {
                (*max_level, *duration_secs)
            }
            Some(MagicAiEvent::CommandHumanoid {
                max_level,
                duration_secs,
            }) if self.data.sig(base) == Some(*b"NPC_")
                && self.data.mgef_by_fourcc.get(b"COHU") == Some(&effect) =>
            {
                (*max_level, *duration_secs)
            }
            _ => return Err("wrong kind"),
        };
        let level = self.actor_level(target);
        if !level.is_finite() || level.max(1.) > f64::from(ceiling) {
            return Err("over level");
        }
        let remaining = Duration::try_from_secs_f32(seconds).map_err(|_| "invalid duration")?;
        let row = HeadlessCommand {
            caster,
            base,
            effect,
            source,
            remaining,
        };
        if !self.command_valid(target, &row) {
            return Err("invalid command");
        }
        self.oblivion_scripts.headless_commands.insert(target, row);
        Ok(self.on_magic_effect_hit_code(target, effect, Some(caster)))
    }

    pub(crate) fn dispel_command(&mut self, target: FormId, source: Option<FormId>) {
        let rows = &mut self.oblivion_scripts.headless_commands;
        if target == FormId::PLAYER_REF && self.extra.get(&target).is_some_and(|e| e.dead) {
            rows.clear();
            return;
        }
        if rows
            .get(&target)
            .is_some_and(|r| source.is_none_or(|s| s == r.source))
        {
            rows.remove(&target);
        }
    }

    pub(crate) fn tick_commands(&mut self, dt: f32) {
        if self.oblivion_scripts.headless_commands.is_empty() {
            return;
        }
        let Ok(step) = Duration::try_from_secs_f32(dt) else {
            return;
        };
        let mut rows = std::mem::take(&mut self.oblivion_scripts.headless_commands);
        rows.retain(|&target, row| {
            row.remaining = row.remaining.saturating_sub(step);
            self.command_valid(target, row)
        });
        self.oblivion_scripts.headless_commands = rows;
    }
}
