//! Shared pure TES4 spell defense resolution. Hosts supply rolls, then
//! apply only the returned branch to their authoritative simulation.
use super::{
    execute_effect, EffectActorSnapshot, EffectExecOutcome, EffectItemDef, MgefKind, OblivionMagicData,
    OblivionMagicEffectDef,
};

/// Result of routing a hostile magic hit through the single authoritative
/// Oblivion defense pipeline (`Reflect Spell -> Spell Absorption -> Resist Magic`).
#[derive(Debug, Clone)]
pub enum HostileHitResolution {
    /// Target reflected the effect back onto the original caster (unless the
    /// caster's 50% reflected Spell Absorption caught it).
    Reflected {
        caster_absorbed: bool,
        caster_magicka_restored: f32,
        outcome: EffectExecOutcome,
    },
    /// Target absorbed the spell effect, restoring `magicka_restored`.
    Absorbed {
        magicka_restored: f32,
        outcome: EffectExecOutcome,
    },
    /// Effect resolved normally against the target (with Resist Magic / Elemental Resist).
    Applied { outcome: EffectExecOutcome },
}

/// Authoritative hostile magic defense pipeline shared by both `OnTouch` and
/// `OnTarget` projectile impacts (`GAP-12`, `P1-06`):
/// 1. `Reflect Spell` (checks caster's 50% reflected Spell Absorption first).
/// 2. `Spell Absorption` (restores Base Magicka Cost up to target `max_magicka`).
/// 3. `execute_effect` (`Resist Magic` / elemental resistances / weaknesses).
#[allow(clippy::too_many_arguments)]
pub fn resolve_hostile_magic_hit(
    effect_index: usize,
    eff: &EffectItemDef,
    data: &OblivionMagicData,
    caster_snap: &EffectActorSnapshot,
    target_snap: &EffectActorSnapshot,
    effectiveness: f32,
    base_cost: f32,
    disable_reflect_absorb: bool,
    roll_reflect: f32,
    roll_absorb: f32,
) -> HostileHitResolution {
    let execute = |caster: &EffectActorSnapshot, target: &EffectActorSnapshot| {
        let mut exec = execute_effect(eff, data, caster, target, effectiveness);
        exec.script_effect_index = exec.script_effect_pending.then_some(effect_index);
        exec
    };
    let mgef = data.effect_by_sig(eff.effect_sig);
    let is_hostile = mgef.is_some_and(OblivionMagicEffectDef::is_hostile);
    if !disable_reflect_absorb && is_hostile {
        let target_refl = target_snap.resists.reflect_pct();
        if target_refl > 0.0 && roll_reflect * 100.0 < target_refl {
            // Reflected back onto original caster: check caster's 50% reflected Spell Absorption (`GAP-12`).
            let caster_refl_absorb = (caster_snap.resists.spell_absorb.max(0.0) * 0.5).clamp(0.0, 100.0);
            if caster_refl_absorb > 0.0 && roll_absorb * 100.0 < caster_refl_absorb {
                let raw_cost = base_cost.max(0.0);
                let restored = if caster_snap.max_magicka > 0.0 {
                    (caster_snap.magicka + raw_cost).min(caster_snap.max_magicka) - caster_snap.magicka
                } else {
                    raw_cost
                };
                let absorb_outcome = EffectExecOutcome {
                    kind: MgefKind::from_sig(eff.effect_sig),
                    sig: eff.effect_sig,
                    target_magicka_delta: restored,
                    vfx: data.effect_cues(eff.effect_sig),
                    ..Default::default()
                };
                return HostileHitResolution::Reflected {
                    caster_absorbed: true,
                    caster_magicka_restored: restored,
                    outcome: absorb_outcome,
                };
            }
            let reflected_exec = execute(target_snap, caster_snap);
            return HostileHitResolution::Reflected {
                caster_absorbed: false,
                caster_magicka_restored: 0.0,
                outcome: reflected_exec,
            };
        }
        let target_absorb = target_snap.resists.absorb_pct();
        if target_absorb > 0.0 && roll_absorb * 100.0 < target_absorb {
            let raw_cost = base_cost.max(0.0);
            let restored = if target_snap.max_magicka > 0.0 {
                (target_snap.magicka + raw_cost).min(target_snap.max_magicka) - target_snap.magicka
            } else {
                raw_cost
            };
            let absorb_outcome = EffectExecOutcome {
                kind: MgefKind::from_sig(eff.effect_sig),
                sig: eff.effect_sig,
                target_magicka_delta: restored,
                vfx: data.effect_cues(eff.effect_sig),
                ..Default::default()
            };
            return HostileHitResolution::Absorbed {
                magicka_restored: restored,
                outcome: absorb_outcome,
            };
        }
    }
    HostileHitResolution::Applied {
        outcome: execute(caster_snap, target_snap),
    }
}
