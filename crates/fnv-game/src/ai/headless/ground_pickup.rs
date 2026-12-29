//! Bounded headless TES4 NPC pickup of settled ground melee weapons (#107).
//!
//! Only runs under standalone TES4 with `headless_packages` and a `DropGeometry`
//! provider implementing `hand_contact`. Never modifies authored/NPC-dropped
//! loose references, live Bevy hosts, or F3/FNV/TTW. Equips are NOT forced
//! here: after a serialized `ActMode::Hand` activation (so `OnActivate` vetoes
//! and `OnAdd` run honestly), `Game::arm_by_style` runs immediately afterward
//! and performs the single eventful equip only if the weapon is still carried.

use super::Navigation;
use crate::awareness::State;
use crate::game::{ActMode, Game};
use crate::rearm::Rank;
use crate::style_weapon::{reach_of, Reach};
use fnv_sim::forms::ItemKind;
use fnv_sim::FormId;
use std::sync::Arc;

const MAX_ACTORS: usize = 8;
const MAX_CANDIDATES: usize = 16;

impl Game<'_> {
    fn ground_pickup_global_ok(&self) -> bool {
        self.is_oblivion()
            && self.cfg.headless_packages
            && !self.in_menu()
            && !self.loading
            && !self.gaps.jip3.time_frozen
            && !self.world_logic_off
    }

    fn ground_pickup_actor_cell(&mut self, actor: FormId) -> Option<FormId> {
        if actor == FormId::PLAYER_REF
            || !self.present(actor)
            || self.culled(actor)
            || self.is_dead(actor)
            || self.starts_dead(actor)
            || self.ai_off(actor)
            || !self.rearms(actor)
            || !self
                .traits_source(actor)
                .is_some_and(|(_, d)| &d.sig == b"NPC_")
            || self.awareness.state(actor) != State::Combat
            || self.combat_target_of(actor).is_none()
            || self.in_actor_conversation(actor)
            || self.dialogue_actor() == Some(actor)
            || self
                .extra
                .get(&actor)
                .is_some_and(|e| e.restrained || e.unconscious || e.knocked_out.is_some())
            || self.prevent_weapon_switch(actor)
            || self.no_weapon_search(actor)
            || self.rearms.put_away.contains_key(&actor)
        {
            return None;
        }
        let cell = self.loaded_pose(actor)?.cell;
        if self.held_weapon(actor).is_some() || self.best_carried(actor).is_some() {
            return None;
        }
        Some(cell)
    }

    fn ground_pickup_item_rank(&mut self, actor: FormId, cell: FormId, id: FormId) -> Option<Rank> {
        if self.world.placed.get(id).is_some()
            || !self.present(id)
            || self.culled(id)
            || self.loaded_pose(id).map(|p| p.cell) != Some(cell)
        {
            return None;
        }
        let (base, cond) = {
            let s = self.world.peek(id)?;
            if !s.player_drop || s.dropped_by.is_some() || s.count <= 0 {
                return None;
            }
            (s.base, s.extra.condition_or_whole())
        };
        if cond <= 0.0 || self.travel_deleted(base) {
            return None;
        }
        {
            let it = self.world.forms.item(base)?;
            if it.kind != ItemKind::Weapon || !it.drawable || it.not_for_npcs || !it.can_hurt() {
                return None;
            }
        }
        if reach_of(self.data.weapon_anim_types.get(&base).copied()) != Reach::Melee {
            return None;
        }
        if let Some(o) = self.ownership(id) {
            if !self.counts_as_owner(actor, &o) {
                return None;
            }
        }
        self.weapon_rank(actor, base, cond, true)
    }

    /// Bounded, deterministic TES4 headless pickup of settled dropped melee weapons.
    /// Must run immediately before [`Game::arm_by_style`].
    pub(crate) fn tick_ground_weapon_pickup(&mut self) {
        if !self.ground_pickup_global_ok() {
            return;
        }
        let Some(nav): Option<Arc<dyn Navigation>> = self.data.headless_navigation.clone() else {
            return;
        };
        if nav.drop_geometry().is_none() || self.fighting.is_empty() {
            return;
        }
        let mut fighters: Vec<FormId> = self.fighting.iter().copied().collect();
        fighters.sort_unstable();
        let astart = (self.frame as usize) % fighters.len();
        let mut checked = 0usize;
        let mut cell_buf = Vec::new();
        for offset in 0..fighters.len() {
            if checked >= MAX_ACTORS || !self.ground_pickup_global_ok() {
                break;
            }
            let actor = fighters[(astart + offset) % fighters.len()];
            let Some(cell) = self.ground_pickup_actor_cell(actor) else {
                continue;
            };
            checked += 1;
            cell_buf.clear();
            self.world.changed_in_cell(cell, &mut cell_buf);
            let mut cands: Vec<FormId> = cell_buf
                .iter()
                .copied()
                .filter(|&id| {
                    self.world.placed.get(id).is_none()
                        && self
                            .world
                            .peek(id)
                            .is_some_and(|s| s.player_drop && s.dropped_by.is_none() && s.count > 0)
                })
                .collect();
            if cands.is_empty() {
                continue;
            }
            cands.sort_unstable();
            let cstart = (self.frame as usize) % cands.len();
            let take = cands.len().min(MAX_CANDIDATES);
            let mut best: Option<(FormId, Rank)> = None;
            for i in 0..take {
                let id = cands[(cstart + i) % cands.len()];
                let Some(rank) = self.ground_pickup_item_rank(actor, cell, id) else {
                    continue;
                };
                let beats = match best {
                    None => true,
                    Some((prev_id, prev_rank)) => {
                        rank.beats(Some(prev_rank)) || (rank == prev_rank && id < prev_id)
                    }
                };
                if !beats {
                    continue;
                }
                if nav
                    .drop_geometry()
                    .and_then(|d| d.hand_contact(self, actor, id))
                    == Some(true)
                {
                    best = Some((id, rank));
                }
            }
            let Some((target, _)) = best else {
                continue;
            };
            // Revalidate every gate immediately before entering the VM / activation path
            // with zero physics or scene borrows held.
            if !self.ground_pickup_global_ok()
                || self.ground_pickup_actor_cell(actor) != Some(cell)
                || self.ground_pickup_item_rank(actor, cell, target).is_none()
                || nav
                    .drop_geometry()
                    .and_then(|d| d.hand_contact(self, actor, target))
                    != Some(true)
            {
                continue;
            }
            // ActMode::Hand ensures OnActivate scripts run and can veto pickup.
            // Default activation moves the weapon and runs OnAdd; arm_by_style()
            // immediately afterward performs the single eventful equip if still held.
            let _ = self.activate(actor, target, ActMode::Hand);
        }
    }
}
