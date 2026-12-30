//! Bounded headless TES4 NPC melee combat swing tick (#155).
//!
//! Only runs under standalone TES4 with `headless_packages` and a `Navigation`
//! provider. Never modifies live Bevy hosts, save schemas, or F3/FNV/TTW.
//! Routes every swing through `Game::apply_hit_effect` (if enchanted) and
//! `Game::hit` so `OnHit`, `OnHitWith`, difficulty scaling, essential knockouts,
//! and death all execute through the real production combat pipeline.

use super::{distance, Navigation};
use crate::awareness::State;
use crate::combat::{self, HitInfo};
use crate::game::Game;
use crate::style_weapon::{reach_of, Reach};
use fnv_sim::forms::ItemKind;
use fnv_sim::FormId;
use std::sync::Arc;

const MAX_ACTORS: usize = 8;
const MAX_COOLDOWN_ENTRIES: usize = 256;
const DEFAULT_COMBAT_DISTANCE: f64 = 128.0;
const MIN_REACH: f32 = 64.0;
const MAX_REACH: f32 = 256.0;
// [design] Default swing cadence is 1.0s / speed (clamped to [0.5, 2.0]s) so
// headless NPCs never hit at 60Hz and scripts have GameMode frames to react.
const MIN_COOLDOWN_SECS: f64 = 0.5;
const MAX_COOLDOWN_SECS: f64 = 2.0;

struct SwingPlan {
    target: FormId,
    weapon: FormId,
    damage: f64,
    cooldown: f64,
    enchant: Option<FormId>,
}

impl Game<'_> {
    fn headless_melee_global_ok(&self) -> bool {
        self.is_oblivion()
            && self.cfg.headless_packages
            && !self.in_menu()
            && !self.loading
            && !self.gaps.jip3.time_frozen
            && !self.world_logic_off
    }

    fn headless_melee_plan(&mut self, actor: FormId, nav: &dyn Navigation) -> Option<SwingPlan> {
        if actor == FormId::PLAYER_REF
            || !self.present(actor)
            || self.culled(actor)
            || self.is_dead(actor)
            || self.starts_dead(actor)
            || self.ai_off(actor)
            || self.is_ghost(actor)
            || self.in_actor_conversation(actor)
            || self.dialogue_actor() == Some(actor)
            || self
                .extra
                .get(&actor)
                .is_some_and(|e| e.restrained || e.unconscious || e.knocked_out.is_some())
            || self.awareness.state(actor) != State::Combat
        {
            return None;
        }
        let target = self.combat_target_of(actor)?;
        if target == actor
            || !self.present(target)
            || self.culled(target)
            || self.is_dead(target)
            || self.starts_dead(target)
            || self.is_ghost(target)
        {
            return None;
        }
        let (a_pose, t_pose) = (self.loaded_pose(actor)?, self.loaded_pose(target)?);
        if self.travel_space(a_pose.cell) != self.travel_space(t_pose.cell) {
            return None;
        }
        if let Some(&until) = self.headless_melee_cooldowns.get(&actor) {
            if self.time < until && until - self.time <= MAX_COOLDOWN_SECS {
                return None;
            }
        }
        let (weapon, cond) = self.held_weapon(actor)?;
        if !cond.is_finite() || cond <= 0.0 {
            return None;
        }
        let base = self.unclone(weapon);
        if self.travel_deleted(base)
            || reach_of(self.data.weapon_anim_types.get(&base).copied()) != Reach::Melee
        {
            return None;
        }
        let base_damage = {
            let it = self.world.forms.item(base)?;
            if it.kind != ItemKind::Weapon || !it.can_hurt() {
                return None;
            }
            f64::from(it.weapon_damage.unwrap_or(0.0))
        };
        let enchant = self.object_effect(weapon);
        let weap_mult = combat::setting(self, "fDamageWeaponMult", 1.0);
        let damage = (base_damage * weap_mult).max(0.0);
        if damage <= 0.0 && enchant.is_none() {
            return None;
        }
        let (a_pos, t_pos) = (a_pose.pos, t_pose.pos);
        if !a_pos.into_iter().chain(t_pos).all(f32::is_finite) {
            return None;
        }
        let base_reach = combat::setting(self, "fCombatDistance", DEFAULT_COMBAT_DISTANCE) as f32;
        let weap_reach = crate::live_reads::record_value(self, base, "DATA", "reach")
            .and_then(|v| v.num().ok())
            .unwrap_or(1.0) as f32;
        let reach = (base_reach * weap_reach.max(0.5)).clamp(MIN_REACH, MAX_REACH);
        if !distance(a_pos, t_pos).is_finite() || distance(a_pos, t_pos) > reach {
            return None;
        }
        if !nav.contact(self, actor, target) {
            return None;
        }
        let speed = crate::live_reads::record_value(self, base, "DATA", "speed")
            .and_then(|v| v.num().ok())
            .unwrap_or(1.0);
        let cooldown = (1.0 / speed.max(0.5)).clamp(MIN_COOLDOWN_SECS, MAX_COOLDOWN_SECS);
        Some(SwingPlan {
            target,
            weapon: base,
            damage,
            cooldown,
            enchant,
        })
    }

    /// Bounded, deterministic TES4 headless melee combat swing pass.
    /// Must run immediately after [`Game::arm_by_style`].
    pub(crate) fn tick_headless_melee_combat(&mut self) {
        if !self.headless_melee_global_ok() {
            return;
        }
        let Some(nav): Option<Arc<dyn Navigation>> = self.data.headless_navigation.clone() else {
            return;
        };
        if self.fighting.is_empty() {
            self.headless_melee_cooldowns.clear();
            return;
        }
        if self.headless_melee_cooldowns.len() > MAX_COOLDOWN_ENTRIES {
            let fighting = &self.fighting;
            self.headless_melee_cooldowns.retain(|k, _| fighting.contains(k));
        }
        let mut fighters: Vec<FormId> = self.fighting.iter().copied().collect();
        fighters.sort_unstable();
        let astart = (self.frame as usize) % fighters.len();
        let mut checked = 0usize;
        for offset in 0..fighters.len() {
            if checked >= MAX_ACTORS || !self.headless_melee_global_ok() {
                break;
            }
            let actor = fighters[(astart + offset) % fighters.len()];
            let Some(plan) = self.headless_melee_plan(actor, nav.as_ref()) else {
                continue;
            };
            checked += 1;
            // Record cooldown before invoking VM/hit callbacks so re-entrant
            // OnHit scripts cannot trigger a second swing in the same frame.
            self.headless_melee_cooldowns
                .insert(actor, self.time + plan.cooldown);
            if let Some(ench) = plan.enchant {
                self.apply_hit_effect(plan.target, ench, Some(actor));
            }
            if !self.is_dead(plan.target) {
                let info = HitInfo {
                    attacker: Some(actor),
                    weapon: Some(plan.weapon),
                    location: -1,
                    ..Default::default()
                };
                self.hit(plan.target, plan.damage, info);
            }
        }
    }
}
