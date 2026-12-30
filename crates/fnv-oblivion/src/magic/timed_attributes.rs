//! Native timed self attributes. The stored character holds the effective
//! value. Each indexed row owns only the actual delta it contributed.
use super::{
    ActiveEffectRevert, ActiveEffectSourceKind, ActiveMagicEffect, EffectExecOutcome, MagicSchool, MgefKind,
    OblivionMagicState,
};
use crate::rpg::{OblivionAttribute, OblivionCharacterState, BASE_ATTRIBUTE_MAX};
use fnv_sim::FormId;

fn adjusted(value: u8, delta: f32) -> u8 {
    (f32::from(value) + delta).round().clamp(0., 255.) as u8
}

/// Return the requested rounded delta for legacy callers. Indexed
/// attributes separately track the setter's read-back after capping.
pub fn apply_attribute_delta(ch: &mut OblivionCharacterState, attr: OblivionAttribute, delta: f32) -> f32 {
    let old = ch.attribute(attr);
    let next = adjusted(old, delta);
    ch.set_attribute(attr, next);
    f32::from(next) - f32::from(old)
}

#[derive(Clone, Copy, Debug)]
pub struct TimedAttribute {
    attr: OblivionAttribute,
    delta: f32,
    sig: [u8; 4],
    seconds: f32,
}

impl TimedAttribute {
    /// Accept only the verified selector and a single reversible change.
    pub fn resolve(attr: OblivionAttribute, outcome: &EffectExecOutcome) -> Option<Self> {
        let &[(decoded, delta)] = outcome.attribute_deltas.as_slice() else {
            return None;
        };
        let seconds = outcome.duration_secs;
        if attr != decoded
            || !outcome.is_temporary_modifier
            || !seconds.is_finite()
            || seconds <= 0.
            || !delta.is_finite()
        {
            return None;
        }
        match MgefKind::from_sig(outcome.sig) {
            Some(MgefKind::FortifyAttribute) if delta >= 0. => {}
            Some(MgefKind::DrainAttribute) if delta <= 0. => {}
            _ => return None,
        }
        Some(Self {
            attr,
            delta,
            sig: outcome.sig,
            seconds,
        })
    }
}

impl ActiveMagicEffect {
    pub fn timed_spell_attribute(&self) -> bool {
        !self.permanent
            && matches!(
                self.source_kind,
                ActiveEffectSourceKind::Spell | ActiveEffectSourceKind::Power
            )
            && matches!(
                MgefKind::from_sig(self.effect_sig),
                Some(MgefKind::FortifyAttribute | MgefKind::DrainAttribute)
            )
    }
    pub(super) fn indexed_attribute(&self) -> bool {
        self.effect_index.is_some() && self.timed_spell_attribute()
    }
}

impl OblivionMagicState {
    /// Retire the old generation before the first new slot. A legacy row
    /// has no ordinal: never guess which sibling it used to represent.
    pub fn remove_timed_attributes(&mut self, ch: &mut OblivionCharacterState, source: Option<FormId>) {
        let removed: Vec<_> = self
            .active_effects
            .extract_if(.., |row| {
                row.timed_spell_attribute()
                    && (row.effect_index.is_some() || !row.is_hostile)
                    && source.is_none_or(|id| row.source == id)
            })
            .collect();
        self.revert_batch(&removed, Some(ch));
    }

    #[allow(clippy::too_many_arguments)]
    pub fn start_timed_attribute(
        &mut self,
        ch: &mut OblivionCharacterState,
        source: FormId,
        index: usize,
        kind: ActiveEffectSourceKind,
        school: MagicSchool,
        cost: f32,
        effect: TimedAttribute,
    ) {
        let old = ch.attribute(effect.attr);
        apply_attribute_delta(ch, effect.attr, effect.delta);
        let applied = f32::from(ch.attribute(effect.attr)) - f32::from(old);
        // Keep the attribute even at zero applied magnitude. Another
        // source can expire and release headroom while this slot survives.
        let revert = ActiveEffectRevert {
            attribute_deltas: vec![(effect.attr, applied)],
            ..Default::default()
        };
        self.append_effect(
            source,
            effect.sig,
            school,
            effect.delta.abs(),
            effect.seconds,
            false,
            false,
            -1,
            cost,
            kind,
            revert,
        );
        self.active_effects.last_mut().expect("just appended").effect_index = Some(index);
    }

    /// Expirations within one tick are simultaneous. Removing a drain
    /// and a fortification one at a time could clamp away the base.
    pub fn revert_batch(&mut self, removed: &[ActiveMagicEffect], mut ch: Option<&mut OblivionCharacterState>) {
        if removed.is_empty() {
            return;
        }
        if let Some(character) = ch.as_deref_mut() {
            self.rebase_removed_attributes(character, removed);
        }
        for row in removed.iter().filter(|r| !r.indexed_attribute()) {
            self.revert_expired_effect(row, ch.as_deref_mut());
        }
    }

    pub fn has_timed_slot(&self, attr: OblivionAttribute) -> bool {
        self.active_effects
            .iter()
            .any(|row| row.indexed_attribute() && row.revert.attribute_deltas.iter().any(|(a, _)| *a == attr))
    }

    pub fn attribute_without_timed_slots(&self, ch: &OblivionCharacterState, attr: OblivionAttribute) -> f32 {
        let delta: f32 = self
            .active_effects
            .iter()
            .filter(|row| row.indexed_attribute())
            .flat_map(|row| &row.revert.attribute_deltas)
            .filter(|(a, _)| *a == attr)
            .map(|(_, d)| *d)
            .sum();
        f32::from(ch.attribute(attr)) - delta
    }

    pub(super) fn rebase_removed_attributes(&mut self, ch: &mut OblivionCharacterState, removed: &[ActiveMagicEffect]) {
        for attr in OblivionAttribute::ALL {
            let mut delta = 0.;
            let mut affected = false;
            for row in removed.iter().filter(|row| row.indexed_attribute()) {
                for &(a, change) in &row.revert.attribute_deltas {
                    if a == attr {
                        affected = true;
                        delta += change;
                    }
                }
            }
            if affected {
                let base = self.attribute_without_timed_slots(ch, attr) - delta;
                self.reapply_attribute(ch, attr, base);
            }
        }
    }

    /// Re-evaluate survivors in application order. Do not expose an
    /// intermediate, temporarily depleted character to the pool clamps.
    pub fn reapply_attribute(&mut self, ch: &mut OblivionCharacterState, attr: OblivionAttribute, base: f32) {
        let mut value = base.round().clamp(0., 255.) as u8;
        for row in self.active_effects.iter_mut().filter(|r| r.indexed_attribute()) {
            let Some((_, actual)) = row.revert.attribute_deltas.iter_mut().find(|(a, _)| *a == attr) else {
                continue;
            };
            let delta = if MgefKind::from_sig(row.effect_sig) == Some(MgefKind::DrainAttribute) {
                -row.magnitude
            } else {
                row.magnitude
            };
            let next = adjusted(value, delta).min(BASE_ATTRIBUTE_MAX);
            *actual = f32::from(next) - f32::from(value);
            value = next;
        }
        // A pre-existing scripted base can itself exceed the progression cap.
        ch.attributes[attr.index()] = value;
        ch.clamp_pools();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn self_attr_capped_overlaps_cold_restore_and_legacy_expiry() {
        let attr = OblivionAttribute::Strength;
        let mut ch = OblivionCharacterState::default();
        let mut state = OblivionMagicState::default();
        let school = MagicSchool::Restoration;
        ch.set_attribute(attr, 98);
        for (source, seconds) in [(1, 1.), (2, 2.)] {
            let slot = TimedAttribute {
                attr,
                delta: 7.,
                sig: *b"FOAT",
                seconds,
            };
            state.start_timed_attribute(
                &mut ch,
                FormId(source),
                0,
                ActiveEffectSourceKind::Spell,
                school,
                3.,
                slot,
            );
        }
        assert_eq!(ch.attribute(attr), 100);
        assert_eq!(state.active_effects[0].revert.attribute_deltas, [(attr, 2.)]);
        assert_eq!(state.active_effects[1].revert.attribute_deltas, [(attr, 0.)]);
        state.add_or_refresh_effect_detailed(
            FormId(3),
            *b"FOAT",
            school,
            1.,
            4.,
            false,
            false,
            -1,
            0.,
            ActiveEffectSourceKind::Potion,
            Default::default(),
        );
        let mut state: OblivionMagicState = serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
        let first = state.tick_timed_attributes(1.);
        state.revert_batch(&first, Some(&mut ch));
        assert_eq!(ch.attribute(attr), 100);
        assert_eq!(state.attribute_without_timed_slots(&ch, attr), 98.);
        state.remove_timed_attributes(&mut ch, Some(FormId(2)));
        assert_eq!(ch.attribute(attr), 98);
        assert_eq!(state.active_effects.len(), 1);
        assert_eq!(state.active_effects[0].remaining_secs, 4.);

        ch.set_attribute(attr, 0);
        let revert = ActiveEffectRevert {
            attribute_deltas: vec![(attr, -9.)],
            ..Default::default()
        };
        state.add_or_refresh_effect_detailed(
            FormId(4),
            *b"DRAT",
            school,
            9.,
            1.,
            false,
            false,
            -1,
            0.,
            ActiveEffectSourceKind::Power,
            revert,
        );
        let old = serde_json::to_string(&state).unwrap();
        assert!(!old.contains("effect_index"));
        let mut state: OblivionMagicState = serde_json::from_str(&old).unwrap();
        let rows = state.tick_timed_attributes(1.);
        state.revert_batch(&rows, Some(&mut ch));
        assert_eq!(ch.attribute(attr), 9);
        assert!(state.tick_timed_attributes(1.).is_empty());
    }
}
