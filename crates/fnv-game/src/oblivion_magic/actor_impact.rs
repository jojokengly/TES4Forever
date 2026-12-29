//! TES4 actor contacts. Only runtime references own effects and resource debt.
use super::{EffectActorSnapshot, OblivionMagicData, ResistKind, ResistProfile};
use crate::{
    functions::{actor, base_of},
    game::Game,
    oblivion_rpg::OblivionAv,
};
use fnv_sim::FormId;

fn add(profile: &mut ResistProfile, kind: ResistKind, amount: f32) {
    let value = match kind {
        ResistKind::Magic => &mut profile.magic,
        ResistKind::Fire => &mut profile.fire,
        ResistKind::Frost => &mut profile.frost,
        ResistKind::Shock => &mut profile.shock,
        ResistKind::Poison => &mut profile.poison,
        ResistKind::Disease => &mut profile.disease,
        ResistKind::Paralysis => &mut profile.paralysis,
    };
    *value += amount;
}

impl Game<'_> {
    /// Same list selection as a headless hit. A list with no pick has no body.
    pub fn spell_actor_base(&self, id: FormId) -> Option<FormId> {
        if !self.is_oblivion() || !self.present(id) || self.culled(id) {
            return None;
        }
        let base = base_of(self, id)?;
        let (selected, _) = self.leveled_spawn(base, self.pick_seed(id), self.leveled_at(id))?;
        let deleted = fnv_esm::raw::record_flags::DELETED;
        if [base, selected]
            .into_iter()
            .any(|f| self.data.form_flags.get(&f).is_some_and(|flags| flags & deleted != 0))
        {
            return None;
        }
        self.data.actors.contains_key(&selected).then_some(selected)
    }

    pub fn living_spell_actor(&self, id: FormId) -> bool {
        self.spell_actor_base(id).is_some()
            && !self.starts_dead(id)
            && !self.is_dead(id)
            && self.cell_of(id).is_some_and(|c| self.loaded_cells.contains(&c))
    }

    /// Shared application boundary for live and headless resolved contacts.
    /// None leaves unrelated families with their existing host consumers.
    pub fn apply_oblivion_actor_impact(
        &mut self,
        source: FormId,
        caster: FormId,
        target: FormId,
        effect: &super::EffectExecOutcome,
    ) -> Option<super::ActorImpact> {
        if !self.is_oblivion() {
            return None;
        }
        if let Some(index) = effect.script_effect_index.filter(|_| effect.script_effect_pending) {
            let (started, listener) = self.dispatch_oblivion_slot(source, index, Some(caster), target);
            return Some(super::ActorImpact::Script { started, listener });
        }
        if effect.kind == Some(super::MgefKind::Charm) {
            return self.charm_contact(source, caster, target, effect).map(super::ActorImpact::Charm);
        }
        if effect.kind == Some(super::MgefKind::RestoreFatigue) {
            return Some(super::ActorImpact::Fatigue(self.restore_spell_pool(
                target,
                OblivionAv::Fatigue,
                effect.target_fatigue_delta,
            )));
        }
        // P5v4_127B_STOCK_CAST: zero-duration DRHE leaves HP untouched with zero OnHit/OnMagicEffectHit/combat/crime.
        if effect.kind == Some(super::MgefKind::DrainHealth) && effect.duration_secs == 0. {
            return Some(super::ActorImpact::DrainHealthZero);
        }
        None
    }

    /// Commit exactly one SCIT slot and its matching listener. The source may
    /// have left the spellbook since launch. This also serves world contacts.
    pub fn dispatch_oblivion_slot(
        &mut self,
        source: FormId,
        index: usize,
        caster: Option<FormId>,
        target: FormId,
    ) -> (bool, bool) {
        let started = self.start_oblivion_script_effect(target, source, index, caster);
        let base = self.unclone(source);
        let effect = self
            .data
            .effect_items
            .get(&base)
            .and_then(|items| items.get(index))
            .map_or(base, |slot| slot.effect);
        (started, self.on_magic_effect_hit_code(target, effect, caster))
    }

    /// Restore only an existing deficit. Never store a positive offset in
    /// the transient actor-effects resource, including on a full target.
    pub fn restore_spell_pool(&mut self, target: FormId, av: OblivionAv, amount: f32) -> f32 {
        if !self.is_oblivion()
            || !amount.is_finite()
            || amount <= 0.
            || !matches!(av, OblivionAv::Fatigue | OblivionAv::Magicka)
        {
            return 0.;
        }
        if target == FormId::PLAYER_REF {
            let Some(p) = self.player.oblivion.as_mut() else { return 0. };
            let (value, max) = if av == OblivionAv::Fatigue {
                let max = p.max_fatigue();
                (&mut p.fatigue, max)
            } else {
                let max = p.max_magicka();
                (&mut p.magicka, max)
            };
            let delta = amount.min((max - *value).max(0.));
            *value += delta;
            return delta;
        }
        if !self.living_spell_actor(target) {
            return 0.;
        }
        let code = av.to_game_av_code();
        let debt = actor::damage(self, target, code);
        if debt > 0. {
            actor::restore(self, target, code, debt.min(f64::from(amount)));
        }
        (debt - actor::damage(self, target, code)) as f32
    }

    /// Project active spell, ability and worn slots from the VM. Do not
    /// maintain a shadow list, and do not count the player's native state twice.
    pub fn spell_actor_snapshot(&self, id: FormId, catalog: &OblivionMagicData) -> Option<EffectActorSnapshot> {
        let mut snap = EffectActorSnapshot {
            form_id: id,
            level: self.actor_level(id).clamp(1., u16::MAX as f64) as u16,
            ..Default::default()
        };
        if id == FormId::PLAYER_REF {
            let pc = self.player.oblivion.as_ref()?;
            let state = self.player.oblivion_magic.as_ref()?;
            snap.magicka = pc.magicka;
            snap.max_magicka = pc.max_magicka();
            snap.fatigue = pc.fatigue;
            snap.max_fatigue = pc.max_fatigue();
            snap.health = pc.health;
            snap.max_health = pc.max_health;
            snap.resists = state.resists;
            snap.weaknesses = state.weaknesses;
            return Some(snap);
        }
        let base = self.spell_actor_base(id)?;
        let def = self.stats_def(id).or_else(|| self.data.actors.get(&base))?;
        snap.is_ghost = self.is_ghost(id);
        snap.is_creature = def.sig == *b"CREA";
        snap.is_undead = snap.is_creature && def.creature_type == Some(2);
        for e in self.effects.iter().filter(|e| e.target == id && !e.inactive) {
            let Some(m) = catalog.magic_effects.get(&e.effect) else {
                continue;
            };
            let item = super::EffectItemDef {
                effect_sig: m.sig,
                magnitude: e.magnitude,
                area: 0,
                duration: 0,
                delivery: super::CastDelivery::OnSelf,
                actor_value: -1,
            };
            let delta = super::execute_effect(&item, catalog, &snap, &snap, 1.);
            snap.resists.spell_reflect += delta.reflect_spell_delta;
            snap.resists.spell_absorb += delta.absorb_spell_delta;
            for (k, v) in delta.resist_updates {
                add(&mut snap.resists, k, v);
            }
            for (k, v) in delta.weakness_updates {
                add(&mut snap.weaknesses, k, v);
            }
        }
        let pool = |av: OblivionAv| {
            let code = av.to_game_av_code();
            let debt = actor::damage(self, id, code);
            let current = actor::inspect_actor_value(self, id, code).ok()?;
            Some((current.max(0.) as f32, (current + debt).max(0.) as f32))
        };
        if let Some((v, m)) = pool(OblivionAv::Magicka) {
            snap.magicka = v;
            snap.max_magicka = m;
        } else if snap.resists.absorb_pct() > 0. {
            return None;
        }
        if let Some((v, m)) = pool(OblivionAv::Fatigue) {
            snap.fatigue = v;
            snap.max_fatigue = m;
        }
        if let Some((v, m)) = pool(OblivionAv::Health) {
            snap.health = v;
            snap.max_health = m;
        }
        Some(snap)
    }
}
