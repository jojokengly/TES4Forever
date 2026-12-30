//! [design] Headless TES4 departure scheduling. The engine runs the original
//! GameMode block, never a synthesized transition or a quest result.
use super::{event, FormId, Game, InstKey};
use std::collections::BTreeMap;
use std::ops::Bound::{Excluded, Unbounded};

type Residents = BTreeMap<FormId, FormId>;

#[derive(Default)]
pub(super) struct Roster {
    // Index during ordinary loaded execution. Detachment moves an entire
    // cell's map without enumerating its residents.
    loaded: BTreeMap<FormId, Residents>,
    away: BTreeMap<FormId, Residents>,
    cursor: Option<(FormId, FormId)>,
    guards: BTreeMap<(FormId, FormId), bool>,
}

impl Roster {
    pub(super) fn change(&mut self, left: &[FormId], entered: &[FormId]) {
        for cell in left {
            if let Some(group) = self.loaded.remove(cell) {
                self.away.insert(*cell, group);
            }
        }
        for cell in entered {
            if let Some(group) = self.away.remove(cell) {
                self.loaded.insert(*cell, group);
            }
        }
    }

    fn next(&self) -> Option<(FormId, FormId, FormId)> {
        if let Some((cell, actor)) = self.cursor {
            if let Some((&r, &s)) = self.away.get(&cell).and_then(|group| group.range((Excluded(actor), Unbounded)).next()) {
                return Some((cell, r, s));
            }
            if let Some((&c, group)) = self.away.range((Excluded(cell), Unbounded)).next() {
                let (&r, &s) = group.first_key_value()?;
                return Some((c, r, s));
            }
        }
        let (&c, group) = self.away.first_key_value()?;
        let (&r, &s) = group.first_key_value()?;
        Some((c, r, s))
    }
}

impl Game<'_> {
    pub(super) fn tracks_departures(&self) -> bool {
        self.cfg.headless_departures && self.is_oblivion() && !self.coop_guest && !self.world_logic_off
    }

    pub(super) fn eligible_departure(&self, actor: FormId, script: FormId) -> bool {
        self.tracks_departures() && self.cell_of(actor).is_some_and(|cell| {
            self.departures.away.get(&cell).and_then(|group| group.get(&actor)) == Some(&script)
                && self.data.enabled_script(script).is_some_and(|u| u.tests_player_outside(self.data, cell))
        })
    }

    fn persistent_actor(&self, r: FormId) -> bool {
        r != FormId::PLAYER_REF && self.world.placed.get(r).is_some_and(|p| {
            p.sig == *b"ACHR" && (p.flags & fnv_sim::refs::FLAG_PERSISTENT != 0 || p.in_persistent_group)
        })
    }

    pub(super) fn remember_resident(&mut self, r: FormId, script: FormId) {
        if !self.persistent_actor(r) {
            return;
        }
        let Some(cell) = self.cell_of(r) else { return };
        let data = self.data;
        let eligible = *self.departures.guards.entry((script, cell)).or_insert_with(|| {
            data.enabled_script(script).is_some_and(|u| u.tests_player_outside(data, cell))
        });
        if eligible && self.loaded_cells.contains(&cell) && self.present(r) && !self.is_dead(r) {
            self.departures.loaded.entry(cell).or_default().insert(r, script);
        }
    }

    pub(super) fn rebuild_departures(&mut self) {
        if !self.tracks_departures() {
            return;
        }
        // A materialized local alone is not evidence of past GameMode execution.
        for (&key, instance) in &self.instances {
            let (InstKey::Ref { reference: r }, Some(script), Some(_)) = (key, instance.script, instance.run_last) else { continue };
            let Some(cell) = self.cell_of(r) else { continue };
            if !self.persistent_actor(r) || self.ref_script(r) != Some(script)
                || !self.present(r) || self.is_dead(r)
                || !self.data.enabled_script(script).is_some_and(|u| u.tests_player_outside(self.data, cell))
            {
                continue;
            }
            let roster = if self.loaded_cells.contains(&cell) { &mut self.departures.loaded } else { &mut self.departures.away };
            roster.entry(cell).or_default().insert(r, script);
        }
    }

    pub(super) fn tick_departures(&mut self, loaded_pass: &[FormId]) {
        // [design] Soft cadence, hard aggregate work limits. Skip anything
        // already owned by this frame's sorted loaded pass, even after MoveTo.
        let mut visited = Vec::new();
        let mut dispatched = 0;
        for _ in 0..16 {
            if dispatched == 4 || self.paused() || self.toggles.scripts_off || self.gaps.jip3.time_frozen || !self.tracks_departures() {
                break;
            }
            let Some((cell, r, script)) = self.departures.next() else { break };
            if visited.contains(&(cell, r)) {
                break;
            }
            self.departures.cursor = Some((cell, r));
            visited.push((cell, r));
            if self.cell_of(r) != Some(cell) || self.ref_script(r) != Some(script) || !self.persistent_actor(r)
                || !self.present(r) || self.is_dead(r)
                || self.instances.get(&InstKey::Ref { reference: r }).is_none_or(|i| i.script != Some(script) || i.run_last.is_none())
            {
                if let Some(group) = self.departures.away.get_mut(&cell) {
                    group.remove(&r);
                    if group.is_empty() {
                        self.departures.away.remove(&cell);
                    }
                }
                continue;
            }
            if self.cell_of(FormId::PLAYER_REF).is_none_or(|pc| pc == cell)
                || loaded_pass.binary_search(&r).is_ok() || self.scripts_held.contains(&r)
                || self.host_runs_script_of(r, event::GAME_MODE) || self.loaded_cells.contains(&cell)
            {
                continue;
            }
            dispatched += 1;
            self.run_far_frame(r);
        }
    }
}
