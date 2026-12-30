//! The player's teammates: companions hired by the game's own scripts (docs/design/followers.md).
//!
//! Hiring is the companion's dialogue: a line's result script calls `SetPlayerTeammate 1`,
//! `SetIgnoreFriendlyHits 1`, sets the hire variables of the quest VNPCFollowers and
//! `ResetAI` [observed: FalloutNV.esm, Boone's INFO 0x0015F30D and 0x0015D162]. The
//! companion's Follow package (e.g. FollowersBooneFollowPlayerDEFAULT, conditioned on
//! `VNPCFollowers.bBooneHired == 1` and `CraigBooneREF.Waiting == 0`) and its Wait package
//! (a Guard package on `Waiting == 1`) are then chosen by the ordinary package choice
//! [observed]. What this module adds is what `SetPlayerTeammate` itself does [documented:
//! GECK wiki SetPlayerTeammate]:
//! - "Changing cells will teleport the teammate to the player" ([`Game::bring_teammates`];
//!   so does an actor following the player on a Follow package, owner decision 2026-10-23);
//! - "The actor will act and react as if he is in the player faction for the purposes of
//!   combat. Other actors will treat the actor as if he were in the player faction"
//!   (`Game::would_attack`, [`Game::teammates_assist`]);
//! - "Teammate state is cleared on death of the actor" (`Game::kill`);
//! - OpenTeammateContainer.
//!
//! Friendly fire is `crate::provocation`'s: a teammate is the player's ally, and the hire
//! scripts' `SetIgnoreFriendlyHits 1` makes it ignore every hit by the player.

use std::collections::BTreeMap;

use fnv_script::vm::Value;
use fnv_sim::FormId;

use crate::awareness::Cause;
use crate::combat_group::FAR_ALARM_RADIUS;
use crate::detection::Band;
use crate::functions::{Args, Ctx};
use crate::game::Game;
use crate::package::{PackageDef, PackageType};
use crate::provocation::Note;

/// Companion Nerve per point of the player's Charisma ([`Game::companion_nerve`]).
pub const COMPANION_NERVE_PER_CHARISMA: f64 = 0.05;

/// How far beside the player a teammate is put when the player changes cells, and the
/// step between several teammates. Through a load door the original put a following
/// Boone about 170 units to the player's left and 12 to 30 ahead, settling about 145 to
/// 155 left [observed: od_03_teammate_door 2026-10-18 and 2026-10-19, Novac's motel
/// door, owner-decision-captures.md §7]; was 64 to the right [design: the wiki says only
/// "teleport to the player"]. One door was measured: the side and distance may depend on
/// where the door's marker stands [hypothesis].
pub const BESIDE: f32 = 160.0;

/// How near the player's old place, outdoors, an actor following the player (not a
/// teammate) must be to come along when the player changes cells; indoors, the same cell
/// is enough [design: about the distance a follower falls behind and still catches up].
pub const FOLLOW_REACH: f32 = 4096.0;

impl Game<'_> {
    /// Whether `r` is the player's teammate now (SetPlayerTeammate 1 or mod companion, alive).
    pub fn is_teammate(&self, r: FormId) -> bool {
        self.has_teammate_flag(r) && !self.extra.get(&r).is_some_and(|e| e.dead)
    }

    /// Whether `actor` resolves to an `NPC_` record (including placed `LVLN` leveled NPCs,
    /// without following actor templates; same resolver as `live_reads::is_creature`).
    pub fn is_human_npc(&self, actor: FormId) -> bool {
        let Some(base) = crate::functions::base_of(self, actor) else { return false };
        self.template_source(base, actor, |_| false).is_some_and(|(_, d)| &d.sig == b"NPC_")
    }

    /// Companion Nerve of `actor`: for a teammate, the share its damage and armour go up
    /// by, 0.05 per point of the player's Charisma (0.25 at 5, 0.5 at 10) [hypothesis:
    /// observer check 9672-companion-nerve; no setting in the masters names it, observed];
    /// 0 for anyone else. The
    /// player's current Charisma within 1 to 10 [hypothesis: current, not permanent, as
    /// the other derived statistics here, docs/spec-notes/actor-values.md §1].
    pub fn companion_nerve(&mut self, actor: FormId) -> f64 {
        // In co-op the player is the other players' companion (`crate::coop_perks`).
        if actor == FormId::PLAYER_REF {
            return self.coop_from_others.nerve;
        }
        if !self.is_teammate(actor) {
            return 0.0;
        }
        COMPANION_NERVE_PER_CHARISMA * crate::functions::actor_value_capped(self, FormId::PLAYER_REF, crate::actor_values::CHARISMA)
    }

    /// The player's teammates, sorted by FormID.
    ///
    /// While the lazy `ExtraIndex` is up (`ExtraState::refresh_index`), only its
    /// teammates, the references written since it was refreshed and the mod companions
    /// are looked at, with the same test as the full walk below; otherwise every
    /// `RefExtra` is [observed: 2026-12-12, the script profiler on a 244-plugin load
    /// order, `getteammates` 90 µs a call; hypothesis: the walk of every `RefExtra`].
    pub fn teammates(&self) -> Vec<FormId> {
        let mods = &self.companions.mod_companions;
        if self.extra.index.initialized {
            let index = &self.extra.index;
            let candidates: std::collections::BTreeSet<FormId> =
                index.teammates.iter().chain(self.extra.dirty_refs()).chain(mods.keys()).copied().collect();
            // In FormID order already, each once: the same list the walk sorts.
            return candidates
                .into_iter()
                .filter(|r| {
                    *r != FormId::PLAYER_REF
                        && match self.extra.get(r) {
                            Some(e) => !e.dead && (e.teammate || mods.contains_key(r)),
                            None => mods.contains_key(r),
                        }
                })
                .collect();
        }
        let mut out: Vec<FormId> = self
            .extra
            .iter()
            .filter(|(r, e)| {
                !e.dead
                    && **r != FormId::PLAYER_REF
                    && (e.teammate || self.companions.mod_companions.contains_key(*r))
            })
            .map(|(r, _)| *r)
            .collect();
        for &r in self.companions.mod_companions.keys() {
            if r != FormId::PLAYER_REF && !self.extra.contains_key(&r) {
                out.push(r);
            }
        }
        out.sort_unstable();
        out
    }

    /// Whether `actor`'s current package is a Follow or Accompany package with the player
    /// as its target (a companion that is not told to wait).
    pub fn follows_player(&mut self, actor: FormId) -> bool {
        self.current_package(actor).and_then(|p| self.package_def(&p)).is_some_and(|d| self.package_def_follows_player(actor, d))
    }

    /// Whether `def`, run by `actor`, is a Follow or Accompany package whose target is the
    /// player: named, or `actor`'s linked reference when that is the player
    /// ([`Game::package_target`], as [`Game::followers_of`] and the AI's follow read it,
    /// #7369).
    pub(crate) fn package_def_follows_player(&self, actor: FormId, def: &PackageDef) -> bool {
        matches!(def.ty, PackageType::Follow | PackageType::Accompany) && self.package_target(actor, def) == Some(FormId::PLAYER_REF)
    }

    /// Pure read-only check of whether `actor`'s currently selected Oblivion package is a
    /// live, active Player-targeted `Escort` (not waiting, not in combat, not AI-off, alive,
    /// conscious, present, not restrained/in dialogue/teammate, and not an item-delivery
    /// cargo escort), returning its authored leash distance (`PTDT count_distance`,
    /// defaulting to `200.0`) [design].
    pub fn oblivion_live_escort_player_leash_peek(&self, actor: FormId) -> Option<f32> {
        if !self.is_oblivion()
            || actor == FormId::PLAYER_REF
            || !self.present(actor)
            || self.is_dead(actor)
            || self.starts_dead(actor)
            || self.is_out_cold(actor)
            || self.is_immobile(actor)
            || self.paralysis_holds(actor)
            || self.oblivion_world.dlc.staff.frozen_actors.contains(&actor)
            || self.ai_off(actor)
            || self.waits(actor)
            || self.awareness.state(actor).in_combat()
            || self.combat_target_of(actor).is_some()
            || self.dialogue_actor() == Some(actor)
            || self.is_teammate(actor)
            || self
                .extra
                .get(&actor)
                .is_some_and(|e| e.restrained || e.low_trip.is_some())
        {
            return None;
        }
        let pkg = self.extra.get(&actor).and_then(|e| e.current_package)?;
        let def = self.package_def(&pkg)?;
        if def.ty != PackageType::Escort {
            return None;
        }
        if let Some(crate::package::TargetKind::ObjectId(Some(base))) = def.target.map(|t| t.kind) {
            if self.world.forms.item(base).is_some() {
                return None;
            }
        }
        if self.package_target(actor, def) != Some(FormId::PLAYER_REF) {
            return None;
        }
        let distance = def.target.as_ref().map_or(0, |t| t.count_distance);
        Some(if distance > 0 { distance as f32 } else { 200.0 })
    }

    /// Evaluates `actor`'s live package and checks [`Self::oblivion_live_escort_player_leash_peek`],
    /// shared across cell-change follow, unspawned escort crossings, and bound migration [design].
    pub fn oblivion_live_escort_player_leash(&mut self, actor: FormId) -> Option<f32> {
        if !self.is_oblivion() || actor == FormId::PLAYER_REF {
            return None;
        }
        let _ = self.current_package(actor)?;
        self.oblivion_live_escort_player_leash_peek(actor)
    }

    /// Whether `actor` was within `leash` of `(from_cell, from_pos)` in the same nav space
    /// before the player changed cells (honoring explicit escort leashes even indoors).
    fn escort_was_near(&self, actor: FormId, from_cell: Option<FormId>, from_pos: [f32; 3], leash: f32) -> bool {
        let Some((cell, pos)) = self.world.peek(actor).map(|s| (s.cell, s.pos)).or_else(|| self.world.placed.get(actor).map(|p| (p.cell, p.pos))) else {
            return false;
        };
        let (Some(cell), Some(from_cell)) = (cell, from_cell) else { return false };
        let same_space = cell == from_cell
            || self.world.placed.world_of(cell).is_some_and(|w| self.world.placed.world_of(from_cell) == Some(w));
        if !same_space {
            return false;
        }
        let dist = (pos[0] - from_pos[0]).hypot(pos[1] - from_pos[1]).hypot(pos[2] - from_pos[2]);
        dist.is_finite() && dist <= leash
    }

    /// Whether an Oblivion `Escort` actor has an authorized, unlocked/keyed/owned and
    /// script-permitted `XTEL` load-door path (up to 4 hops) from `from_cell`'s space into
    /// the player's current space, so cell-change follow never bypasses locked or barred
    /// doors and never speculatively runs `OnActivate` scripts on unused branches [design].
    fn oblivion_escort_can_cross_to_player(
        &mut self,
        actor: FormId,
        from_cell: Option<FormId>,
        from_pos: [f32; 3],
    ) -> bool {
        use std::collections::{BTreeSet, HashMap, VecDeque};
        let Some(player_cell) = self.world.peek(FormId::PLAYER_REF).and_then(|p| p.cell) else {
            return false;
        };
        let Some(from_cell_id) = from_cell.or_else(|| self.cell_of(actor)) else {
            return false;
        };
        let from_space = self.world.placed.world_of(from_cell_id).unwrap_or(from_cell_id);
        let to_space = self.world.placed.world_of(player_cell).unwrap_or(player_cell);
        if from_space == to_space {
            return true;
        }
        if self.cant_open_doors(actor) {
            return false;
        }
        let _ = self.world.inventory_mut(actor);
        let collect_doors = |g: &Self, space: FormId| -> Vec<FormId> {
            let mut doors: Vec<FormId> = if let Some(indexed) = g.world.placed.indexed_teleport_refs() {
                indexed.get(&space).cloned().unwrap_or_default()
            } else {
                g.world
                    .placed
                    .iter()
                    .filter_map(|(&id, r)| {
                        r.teleport?;
                        let c = g.cell_of(id)?;
                        let sp = g.world.placed.world_of(c).unwrap_or(c);
                        (sp == space).then_some(id)
                    })
                    .collect()
            };
            // Include any door moved into `space` at runtime.
            for (id, st) in g.world.changed() {
                if !st.deleted()
                    && g.world.placed.get(id).is_some_and(|r| r.teleport.is_some())
                    && st.cell.is_some_and(|c| g.world.placed.world_of(c).unwrap_or(c) == space)
                    && !doors.contains(&id)
                {
                    doors.push(id);
                }
            }
            // Prefer unscripted exits first and deterministic FormID order otherwise so
            // pure route discovery never prefers a scripted door over an equal unscripted one.
            doors.sort_by_key(|&d| (g.door_has_activate_block(d), d));
            doors.dedup();
            doors
        };
        let pure_door_hop = |g: &Self, door: FormId, expected_space: FormId| -> Option<FormId> {
            let (src_cell, dest_cell, tp_door) = g.world.placed.get(door).and_then(|r| {
                let tp = r.teleport?;
                let partner = g.world.placed.get(tp.door)?;
                if g.world.forms.sig(r.base) != Some(*b"DOOR")
                    || g.world.forms.sig(partner.base) != Some(*b"DOOR")
                    || !tp.pos.iter().all(|v| v.is_finite())
                {
                    return None;
                }
                let src_cell = g.cell_of(door)?;
                let peer_cell = g.cell_of(tp.door)?;
                let dest_cell = g.world.placed.exterior_cell_at(peer_cell, tp.pos).unwrap_or(peer_cell);
                Some((src_cell, dest_cell, tp.door))
            })?;
            if g.world.placed.world_of(src_cell).unwrap_or(src_cell) != expected_space {
                return None;
            }
            if !g.present(door)
                || !g.present(tp_door)
                || g.parent_activate_only(door)
                || g.parent_activate_only(tp_door)
                || g.activation_refused(door)
                || g.activation_refused(tp_door)
                || g.npc_door_locked_against(actor, door)
            {
                return None;
            }
            Some(g.world.placed.world_of(dest_cell).unwrap_or(dest_cell))
        };

        let mut refused_doors: BTreeSet<FormId> = BTreeSet::new();
        for _ in 0..16 {
            // Pass 1 (100% pure): discover a concrete door chain to `to_space` without
            // running any `OnActivate` scripts on dead-end or unused branches.
            let mut seen = BTreeSet::from([from_space]);
            let mut parent: HashMap<FormId, (FormId, FormId)> = HashMap::new();
            let mut queue = VecDeque::from([(from_space, 0u8)]);
            let mut found = false;
            while let Some((space, hops)) = queue.pop_front() {
                for door in collect_doors(self, space) {
                    if refused_doors.contains(&door) {
                        continue;
                    }
                    let Some(next_space) = pure_door_hop(self, door, space) else {
                        continue;
                    };
                    if !seen.insert(next_space) {
                        continue;
                    }
                    parent.insert(next_space, (space, door));
                    if next_space == to_space {
                        found = true;
                        break;
                    }
                    if hops < 3 {
                        queue.push_back((next_space, hops + 1));
                    }
                }
                if found {
                    break;
                }
            }
            if !found {
                return false;
            }
            // Reconstruct the selected path `(hop_space, door, expected_next_space)`.
            let mut chain: Vec<(FormId, FormId, FormId)> = Vec::new();
            let mut cur = to_space;
            while cur != from_space {
                let &(prev, door) = parent.get(&cur).expect("bfs parent exists");
                chain.push((prev, door, cur));
                cur = prev;
            }
            chain.reverse();

            // Pass 2: walk the selected chain in order, re-verifying every hop against
            // post-script state without re-running earlier scripts.
            let mut chain_ok = true;
            let mut any_script_ran = false;
            for (hop_space, door, expected_next) in chain {
                if any_script_ran
                    && (self.cant_open_doors(actor)
                        || pure_door_hop(self, door, hop_space) != Some(expected_next))
                {
                    refused_doors.insert(door);
                    chain_ok = false;
                    break;
                }
                if self.door_has_activate_block(door) {
                    any_script_ran = true;
                    let allowed = matches!(
                        self.npc_door(actor, door),
                        crate::npc_doors::DoorAnswer::NoBlock | crate::npc_doors::DoorAnswer::Let
                    );
                    if !allowed {
                        refused_doors.insert(door);
                        chain_ok = false;
                        break;
                    }
                    // Re-verify post-script actor eligibility and the door's own authority.
                    let Some(leash) = self.oblivion_live_escort_player_leash(actor) else {
                        return false;
                    };
                    if !self.escort_was_near(actor, from_cell, from_pos, leash) {
                        return false;
                    }
                    if self.cant_open_doors(actor)
                        || pure_door_hop(self, door, hop_space) != Some(expected_next)
                    {
                        refused_doors.insert(door);
                        chain_ok = false;
                        break;
                    }
                }
            }
            if chain_ok {
                return self
                    .oblivion_live_escort_player_leash(actor)
                    .is_some_and(|leash| self.escort_was_near(actor, from_cell, from_pos, leash));
            }
        }
        false
    }

    /// Living, present actors whose currently chosen package is `Follow` or `Accompany`
    /// targeting `leader` (including via `TargetKind::LinkedReference`), sorted by FormID
    /// (`GetFollowers`). Pure read: does not evaluate unevaluated packages.
    ///
    /// While the lazy `ExtraIndex` is up (`ExtraState::refresh_index`), only the actors
    /// filed under a Follow or Accompany package (`ExtraIndex::by_package`, the package's
    /// type read now, so a script's change of the package counts) and the references
    /// written since the index was refreshed are tested, with the same test as the full
    /// walk; otherwise every `RefExtra` is [observed: 2026-12-12, the script profiler on
    /// a 244-plugin load order, `getfollowers` 80 to 90 µs a call, 1.3 calls a frame;
    /// hypothesis: nearly all of it the walk of every `RefExtra`, read from the code].
    pub fn followers_of(&self, leader: FormId) -> Vec<FormId> {
        let follows = |actor: FormId, e: &crate::game::RefExtra| -> bool {
            if actor == leader || actor == FormId::PLAYER_REF || e.dead {
                return false;
            }
            let Some(def) = e.current_package.and_then(|pkg| self.package_def(&pkg)) else { return false };
            if !matches!(def.ty, PackageType::Follow | PackageType::Accompany) {
                return false;
            }
            self.present(actor) && self.package_target(actor, def) == Some(leader)
        };
        let mut out: Vec<FormId> = if self.extra.index.initialized {
            let dirty = self.extra.dirty_refs();
            let mut candidates: Vec<FormId> = Vec::new();
            for (pkg, actors) in &self.extra.index.by_package {
                if self.package_def(pkg).is_some_and(|d| matches!(d.ty, PackageType::Follow | PackageType::Accompany)) {
                    // A written reference is taken from `dirty` below, as it is now.
                    candidates.extend(actors.iter().copied().filter(|a| !dirty.contains(a)));
                }
            }
            candidates.extend(dirty.iter().copied());
            candidates.retain(|a| self.extra.get(a).is_some_and(|e| follows(*a, e)));
            candidates
        } else {
            self.extra.iter().filter(|(actor, e)| follows(**actor, e)).map(|(actor, _)| *actor).collect()
        };
        out.sort_unstable();
        out.dedup();
        out
    }

    /// Whether `actor` is with the player: a teammate, or an actor whose package already
    /// chosen follows the player (`Game::package_follows_player`). Such an
    /// actor seeing the player does not count for the sneak word (#1159, owner's playtest
    /// 2026-10-31: a following companion set `[DETECTED]`) [hypothesis: that the original
    /// leaves companions out; observer-checks.md P3 16].
    pub fn with_player(&self, actor: FormId) -> bool {
        self.is_teammate(actor) || self.package_follows_player(actor)
    }

    /// Whether a teammate was told to wait, any of:
    /// - its current package is a Guard package (the companions' Wait packages are, chosen
    ///   by their `Waiting` variable) [hypothesis];
    /// - its script's `Waiting` variable is set, whatever package it runs: od_03's Boone,
    ///   on his PATROL package with `Waiting` 1, stayed behind at a load door, and came
    ///   through it with `Waiting` 0 [observed: owner-decision-captures.md §7,
    ///   npc-behaviour-compare.md §13; hypothesis: that the variable is what kept him]
    ///   (#7370);
    /// - it waits after the script function Wait ([`Game::waits`]) [documented: GECK wiki
    ///   Wait; design: a paused follower is not brought along] (#7370).
    pub fn told_to_wait(&mut self, actor: FormId) -> bool {
        // Chosen first, so `waits` compares the wait with the package now current.
        let guard = self.current_package(actor).and_then(|p| self.package_def(&p)).is_some_and(|d| d.ty == PackageType::Guard);
        guard || self.waits(actor) || self.ref_var_named(actor, crate::companion_wheel::var::WAITING).is_some_and(|v| v != 0.0)
    }

    /// The player has just changed cells (a load door, MoveTo, fast travel), from `from`
    /// (the player's cell and position before the move): every teammate not told to wait,
    /// and every other actor following the player from near where the player was
    /// ([`Game::follows_player`], [`FOLLOW_REACH`]), is put beside the player, in the
    /// player's cell, facing the player's way [documented: "Changing cells will teleport
    /// the teammate to the player"; observed: the original brought Boone along on his own
    /// PATROL package, not following, through a door and by MoveTo, and left him behind
    /// with `Waiting` 1 (od_03 and the `followers` campaign, owner-decision-captures.md §7,
    /// npc-behaviour-compare.md §13); hypothesis: that waiting is what kept him, read here
    /// by [`Game::told_to_wait`], and a follower paused by Wait stays too (#7370); owner decision 2026-10-23: an actor on a Follow package that is
    /// not a teammate (Deputy Beagle in the Primm hotel) comes along at once too, not on
    /// foot through the door seconds later]. They go to [`Game::teleported`] like a MoveTo
    /// and to [`Game::brought_along`] for the log. Returns them.
    pub fn bring_teammates(&mut self, from: Option<(Option<FormId>, [f32; 3])>) -> Vec<FormId> {
        let who = self.crossing_companions(from);
        self.place_beside_player(who)
    }

    fn crossing_companions(&mut self, from: Option<(Option<FormId>, [f32; 3])>) -> Vec<FormId> {
        if self.world.peek(FormId::PLAYER_REF).and_then(|p| p.cell).is_none() {
            return Vec::new();
        }
        // A companion a co-op guest leads goes with its leader, not with the host.
        let mut who: Vec<FormId> = self.teammates().into_iter().filter(|&t| self.present(t) && !self.coop_led(t) && !self.told_to_wait(t)).collect();
        if let Some((from_cell, from_pos)) = from {
            let candidates: Vec<FormId> = self
                .extra
                .iter()
                .filter(|(r, e)| **r != FormId::PLAYER_REF && e.current_package.is_some() && !e.dead && !self.has_teammate_flag(**r) && !self.coop_led(**r))
                .map(|(r, _)| *r)
                .collect();
            for r in candidates {
                // `follows_player` chooses the package first, so `waits` reads it (#7370).
                if self.is_oblivion() && (self.is_out_cold(r) || self.extra.get(&r).is_some_and(|e| e.restrained)) {
                    continue;
                }
                if !self.present(r) {
                    continue;
                }
                if self.follows_player(r) && !self.waits(r) && self.was_near(r, from_cell, from_pos) {
                    who.push(r);
                    continue;
                }
                if let Some(leash) = self.oblivion_live_escort_player_leash(r) {
                    if self.escort_was_near(r, from_cell, from_pos, leash)
                        && self.oblivion_escort_can_cross_to_player(r, from_cell, from_pos)
                    {
                        who.push(r);
                    }
                }
            }
        }
        who
    }

    /// Only a real TES4 player load door needs a deferred
    /// placement. Summons, pursuers, scripted moves and map travel stay separate.
    pub(crate) fn bring_door_companions(&mut self, door: FormId, from: Option<(Option<FormId>, [f32; 3])>) -> usize {
        if !self.is_oblivion() {
            return self.bring_teammates(from).len();
        }
        let Some((Some(destination), anchor, yaw)) = self.world.peek(FormId::PLAYER_REF)
            .map(|p| (p.cell, p.pos, p.rot[2])) else {
                self.oblivion_scripts.companion_arrivals.clear();
                return 0;
            };
        if !anchor.iter().all(|v| v.is_finite()) || !yaw.is_finite() {
            self.oblivion_scripts.companion_arrivals.clear();
            return 0;
        }
        let retained: Vec<(FormId, fnv_oblivion::script_state::CompanionArrival)> = self
            .oblivion_scripts
            .companion_arrivals
            .iter()
            .filter_map(|(&actor, a)| {
                let from_cell = from.and_then(|(c, _)| c)?;
                let from_space = self.world.placed.world_of(from_cell).unwrap_or(from_cell);
                let new_dest_space = self.world.placed.world_of(destination).unwrap_or(destination);
                let orig_cell = a.origin?;
                let orig_space = self.world.placed.world_of(orig_cell).unwrap_or(orig_cell);
                // Preserve an existing real crossing witness while the player walks between
                // other spaces away from the companion's witnessed origin (#154B).
                // Drop cleanly if the player returns to the companion's own space.
                (from_space != orig_space
                    && orig_space != new_dest_space
                    && self.world.peek(actor).is_some_and(|s| {
                        s.cell == a.origin && s.pos.map(f32::to_bits) == a.source_bits
                    })
                    && self.companion_arrival_actor_ready(actor, a))
                .then_some((actor, a.clone()))
            })
            .collect();
        self.oblivion_scripts.companion_arrivals.clear();
        for (actor, a) in retained {
            self.oblivion_scripts.companion_arrivals.insert(actor, a);
        }
        let mut who = self.crossing_companions(from);
        who.sort_unstable_by_key(|&actor| (!self.is_teammate(actor), actor));
        who.dedup();
        for (slot, actor) in who.into_iter().enumerate() {
            let Ok(source) = self.world.get(actor) else { continue };
            if source.cell == Some(destination) { continue; }
            let pending = fnv_oblivion::script_state::CompanionArrival {
                door, destination, slot, retry_ticks: 0,
                origin: source.cell,
                source_bits: source.pos.map(f32::to_bits),
                anchor_bits: anchor.map(f32::to_bits),
                yaw_bits: yaw.to_bits(),
                package: self.extra.get(&actor).and_then(|e| e.current_package),
            };
            if self.companion_arrival_valid(actor, &pending) {
                self.oblivion_scripts.companion_arrivals.insert(actor, pending);
            }
        }
        self.oblivion_scripts.companion_arrivals.len()
    }

    /// Shared actor/package readiness checks for a real `CompanionArrival` witness (#154B).
    /// Keeps `companion_arrival_valid`'s 1-hop destination checks byte-exact unchanged.
    pub(crate) fn companion_arrival_actor_ready(&self, actor: FormId, a: &fnv_oblivion::script_state::CompanionArrival) -> bool {
        self.is_oblivion()
            && self.present(actor) && !self.is_dead(actor) && !self.starts_dead(actor)
            && !self.is_out_cold(actor) && !self.waits(actor) && !self.coop_led(actor)
            && !self.is_immobile(actor) && !self.paralysis_holds(actor) && !self.ai_off(actor)
            && !self.extra.get(&actor).is_some_and(|e| e.restrained)
            && self.extra.get(&actor).and_then(|e| e.current_package) == a.package
            && (self.is_teammate(actor) || self.oblivion_live_escort_player_leash_peek(actor).is_some()
                || a.package.and_then(|p| self.package_def(&p)).is_some_and(|def| self.package_def_follows_player(actor, def)))
    }

    pub fn companion_arrival_valid(&self, actor: FormId, a: &fnv_oblivion::script_state::CompanionArrival) -> bool {
        let Some(tp) = self.world.placed.get(a.door).and_then(|r| r.teleport) else { return false };
        self.companion_arrival_actor_ready(actor, a)
            && self.cell_of(FormId::PLAYER_REF) == Some(a.destination)
            && self.space_of(tp.door) == Some(self.world.placed.world_of(a.destination).unwrap_or(a.destination))
            && self.present(a.door) && self.present(tp.door)
            && !self.npc_door_locked_against(actor, a.door)
            && !self.activation_refused(a.door) && !self.activation_refused(tp.door)
            && self.world.peek(actor).is_some_and(|s| s.cell == a.origin && s.pos.map(f32::to_bits) == a.source_bits)
    }

    /// Publish the validated landing through the normal relocation path.
    pub fn commit_companion_arrival(&mut self, actor: FormId, at: [f32; 3]) -> bool {
        let Some(a) = self.oblivion_scripts.companion_arrivals.remove(&actor) else { return false };
        if !self.companion_arrival_valid(actor, &a) || !at.iter().all(|v| v.is_finite()) { return false; }
        let cell = self.world.placed.exterior_cell_at(a.destination, at).unwrap_or(a.destination);
        let Ok(s) = self.world.get(actor) else { return false };
        (s.cell, s.pos, s.rot) = (Some(cell), at, [0., 0., f32::from_bits(a.yaw_bits)]);
        self.note_relocated(actor, Some(cell), at);
        self.leave_foes_behind(actor);
        self.brought_along.insert(actor);
        true
    }

    /// A teammate brought along into another cell or worldspace forgets the foes and the
    /// alarms it left in the one it came from, and with nothing it can still reach to fight
    /// or search for, leaves the fight and takes up its package [hypothesis, #2948: Rex,
    /// brought into the Jacobstown Lodge mid-search, kept looking about for a gecko left
    /// 121,561 units away in the Mojave and did not follow the player for a minute
    /// (observed)].
    pub fn leave_foes_behind(&mut self, actor: FormId) {
        let Some(here) = self.space_of(actor) else { return };
        let Some(a) = self.awareness.actors.get(&actor) else { return };
        let mut gone: Vec<FormId> = a.targets.keys().copied().chain(a.alarms.iter().map(|al| al.owner)).filter(|&o| o != actor && self.space_of(o).is_some_and(|s| s != here)).collect();
        gone.sort_unstable();
        gone.dedup();
        if gone.is_empty() {
            return;
        }
        let Some(a) = self.awareness.actors.get_mut(&actor) else { return };
        for o in &gone {
            a.forget(*o);
            // Nor what it last measured of them there (#8204).
            self.detection.pairs.remove(&(actor, *o));
        }
        if a.fighting.is_some_and(|f| gone.contains(&f)) {
            a.fighting = None;
        }
        let left = !a.targets.is_empty() || !a.alarms.is_empty();
        tracing::info!("followers: {actor:?} brought along: forgets {} foe(s) left in another space{}", gone.len(), if left { "" } else { ": leaves the fight" });
        if !left {
            self.stop_combat(actor);
        }
    }

    /// The player's Map Selectable Companions tweak: the teammates `who` (present ones only)
    /// are put beside the player as [`Game::bring_teammates`] puts them, wherever they were
    /// [design: docs/design/tweaks.md]. Returns them.
    pub fn summon_teammates(&mut self, who: &[FormId]) -> Vec<FormId> {
        let who: Vec<FormId> = who.iter().copied().filter(|&t| self.is_teammate(t) && self.present(t)).collect();
        self.place_beside_player(who)
    }

    /// Put `who` beside the player: to its left (as observed), then right, one step further
    /// for each, in the player's cell, facing the player's way.
    fn place_beside_player(&mut self, who: Vec<FormId>) -> Vec<FormId> {
        self.place_beside(FormId::PLAYER_REF, who)
    }

    /// [`Game::place_beside_player`] for the actor `anchor`: a co-op guest's stand-in that
    /// changed space brings the companions it leads (`crate::coop_companions`).
    pub(crate) fn place_beside(&mut self, anchor: FormId, who: Vec<FormId>) -> Vec<FormId> {
        let Some((Some(cell), pos, rot)) = self.world.peek(anchor).map(|p| (p.cell, p.pos, p.rot))
        else {
            return Vec::new();
        };
        let nav = self
            .is_oblivion()
            .then(|| self.data.headless_navigation.clone())
            .flatten();
        let mut out = Vec::new();
        for t in who {
            // To the player's left (as observed), then right, one step further for each.
            let n = out.len();
            let sign = if n % 2 == 0 { -1.0 } else { 1.0 };
            let ring = (1 + n / 2) as f32;
            let side = sign * BESIDE * ring;
            let h = rot[2];
            let default_at = [pos[0] + h.cos() * side, pos[1] - h.sin() * side, pos[2]];
            let (dest_cell, at) = if let Some(ref nav) = nav {
                let try_cand = |g: &Self, cand: [f32; 3]| -> Option<(FormId, [f32; 3])> {
                    if !cand.iter().all(|v| v.is_finite()) {
                        return None;
                    }
                    let c = g.world.placed.exterior_cell_at(cell, cand).unwrap_or(cell);
                    if !g.loaded_cells.is_empty() && !g.loaded_cells.contains(&c) {
                        return None;
                    }
                    if nav.landing_clear(g, t, c, cand) {
                        return Some((c, cand));
                    }
                    if let crate::ai::headless::Surface::Solid { z } =
                        nav.surface_below(g, t, c, cand)
                    {
                        if z.is_finite() && (z - pos[2]).abs() <= 160.0 && (z - cand[2]).abs() > 0.01
                        {
                            let snapped = [cand[0], cand[1], z];
                            if nav.landing_clear(g, t, c, snapped) {
                                return Some((c, snapped));
                            }
                        }
                    }
                    None
                };
                let mut picked = try_cand(self, default_at);
                if picked.is_none() {
                    let right = [h.cos(), -h.sin()];
                    let fwd = [h.sin(), h.cos()];
                    let diag = std::f32::consts::FRAC_1_SQRT_2;
                    let dirs = [
                        [-right[0] * sign, -right[1] * sign],
                        [right[0] * sign, right[1] * sign],
                        [-fwd[0], -fwd[1]],
                        [fwd[0], fwd[1]],
                        [(-fwd[0] + right[0]) * diag, (-fwd[1] + right[1]) * diag],
                        [(-fwd[0] - right[0]) * diag, (-fwd[1] - right[1]) * diag],
                        [(fwd[0] + right[0]) * diag, (fwd[1] + right[1]) * diag],
                        [(fwd[0] - right[0]) * diag, (fwd[1] - right[1]) * diag],
                    ];
                    'search: for r in [BESIDE * ring, 96.0, 64.0, 48.0] {
                        for d in dirs {
                            let cand = [pos[0] + d[0] * r, pos[1] + d[1] * r, pos[2]];
                            if let Some(hit) = try_cand(self, cand) {
                                picked = Some(hit);
                                break 'search;
                            }
                        }
                    }
                }
                if picked.is_none() {
                    picked = try_cand(self, pos);
                }
                match picked {
                    Some(hit) => hit,
                    None => {
                        let c = self
                            .world
                            .placed
                            .exterior_cell_at(cell, default_at)
                            .unwrap_or(cell);
                        if matches!(
                            nav.surface_below(self, t, c, default_at),
                            crate::ai::headless::Surface::Uncovered
                        ) {
                            (c, default_at)
                        } else {
                            continue;
                        }
                    }
                }
            } else {
                (
                    self.world
                        .placed
                        .exterior_cell_at(cell, default_at)
                        .unwrap_or(cell),
                    default_at,
                )
            };
            let Ok(s) = self.world.get(t) else { continue };
            (s.cell, s.pos, s.rot) = (Some(dest_cell), at, [0.0, 0.0, h]);
            self.note_relocated(t, Some(dest_cell), at);
            self.leave_foes_behind(t);
            self.brought_along.insert(t);
            out.push(t);
        }
        out
    }

    /// The space `r` is in: its cell's worldspace outdoors, the cell itself indoors (or
    /// when the cell's worldspace is not known).
    pub fn space_of(&self, r: FormId) -> Option<FormId> {
        self.cell_of(r).map(|c| self.world.placed.world_of(c).unwrap_or(c))
    }

    /// Whether the two are known to be in different spaces ([`Game::space_of`]). In the
    /// frame the player and its companions change space, the bodies drawn still stand in
    /// the old one: the engine measures no detection between two that are apart, whatever
    /// their bodies say [design, #8204: ED-E, brought into the silo, detected the coyote
    /// left in the Mojave again 20 ms after it had forgotten it, and fought and searched
    /// for it for half a minute (smoke `ede-commissary-silo01`, one run in four with other
    /// games running)].
    pub fn apart(&self, a: FormId, b: FormId) -> bool {
        matches!((self.space_of(a), self.space_of(b)), (Some(x), Some(y)) if x != y)
    }

    /// Whether `r` is a living actor known to be in another space than the player
    /// ([`Game::apart`]): it went through a load door, or a script moved it. The player's
    /// own hand cannot reach it, whatever still named it as the target [design, #10267: a
    /// player talked to a woman 0.3 s after she had left the house, and the conversation
    /// opened on an empty hall].
    pub fn left_the_player(&self, r: FormId) -> bool {
        r != FormId::PLAYER_REF
            && crate::functions::base_of(self, r).is_some_and(|b| crate::ai::is_actor_base(self.world.forms, b))
            && !self.is_dead(r)
            && self.apart(FormId::PLAYER_REF, r)
    }

    /// Whether an enabled reference is in the loaded area and, when known, in the
    /// requested space. Headless runs can supply positions before loading any cells.
    pub fn present_in_loaded_space(&self, r: FormId, space: Option<FormId>) -> bool {
        let Some(cell) = self.cell_of(r) else {
            let player = FormId::PLAYER_REF;
            // Script-only combat can involve the implicit player before it is placed.
            if r == player {
                return self.world.peek(r).is_none() || self.present(r);
            }
            // [design] PlaceAtMe can create an enabled actor beside the cell-less
            // player. That space exists for script combat before any cells load.
            return space.is_none() && self.loaded_cells.is_empty() && self.cell_of(player).is_none() && self.present(r);
        };
        (self.loaded_cells.is_empty() || self.loaded_cells.contains(&cell))
            && space.is_none_or(|s| self.world.placed.world_of(cell).unwrap_or(cell) == s)
            && self.present(r)
    }

    /// Whether `r` stands where the player was before a move: in the same cell, or in the
    /// same worldspace within [`FOLLOW_REACH`].
    fn was_near(&self, r: FormId, from_cell: Option<FormId>, from_pos: [f32; 3]) -> bool {
        let Some((cell, pos)) = self.world.peek(r).map(|s| (s.cell, s.pos)).or_else(|| self.world.placed.get(r).map(|p| (p.cell, p.pos))) else { return false };
        let (Some(cell), Some(from_cell)) = (cell, from_cell) else { return false };
        if cell == from_cell {
            return true;
        }
        let near = (pos[0] - from_pos[0]).hypot(pos[1] - from_pos[1]) <= FOLLOW_REACH;
        near && self.world.placed.world_of(cell).is_some_and(|w| self.world.placed.world_of(from_cell) == Some(w))
    }

    /// The player's teammates take up the player's fights: a teammate that perceives the
    /// player (band Detected) gets an alarm at each actor that has the player or another
    /// teammate on its target list (#7068) and that it has neither on its own list nor as an alarm already, so it
    /// goes Alert and fights once it detects that actor (`Game::would_attack`: whoever
    /// fights the player is a teammate's enemy) [documented: a teammate acts "as if he is
    /// in the player faction for the purposes of combat"; design: the alarm, as for an
    /// ally's assistance, without the Assistance check]. Called with
    /// `Game::call_allies`. Only foes it could know of count: in the teammate's own space
    /// (worldspace, or interior cell) and within [`FAR_ALARM_RADIUS`] of the teammate or of
    /// the player [design, #3456: the wiki gives no reach for a teammate's help; this was
    /// the reach within which comrades heard an actor's alarm until #8021 narrowed that
    /// one, kept here unchanged. Without it ED-E went Alert for a coyote
    /// left 89,686 units away in another worldspace and never walked to her Lonesome Road
    /// marker (observed: quest pilot, TTW sweep)]. Returns how many alarms were given.
    pub fn teammates_assist(&mut self) -> usize {
        let mates: Vec<FormId> = self
            .teammates()
            .into_iter()
            .filter(|&t| {
                // [design] A downed leader cannot call for help. A detected survivor
                // can, until the leader is back up.
                let leader = self.follow_target(t);
                let detected = |p| self.detection.pairs.get(&(t, p)).is_some_and(|(d, _)| d.band == Band::Detected);
                self.present(t) && if self.coop_game && self.is_dead(leader) {
                    self.living_players().any(detected)
                } else {
                    detected(leader)
                }
            })
            .collect();
        if mates.is_empty() {
            return 0;
        }
        let foes: BTreeMap<FormId, [f32; 3]> = self
            .awareness
            .actors
            .iter()
            .filter(|(id, a)| {
                a.state.in_combat() && a.targets.keys().any(|&t| self.on_players_side(t)) && self.present(**id) && !self.is_teammate(**id)
            })
            .filter_map(|(id, _)| {
                self.world
                    .peek(*id)
                    .map(|s| s.pos)
                    .or_else(|| self.world.placed.get(*id).map(|p| p.pos))
                    .map(|p| (*id, p))
            })
            .collect();
        let pos = |g: &Self, r: FormId| g.world.peek(r).map(|s| s.pos).or_else(|| g.world.placed.get(r).map(|p| p.pos));
        let within = |a: [f32; 3], b: [f32; 3]| (a[0] - b[0]).hypot(a[1] - b[1]) <= FAR_ALARM_RADIUS;
        let player_at = self.space_of(FormId::PLAYER_REF).zip(pos(self, FormId::PLAYER_REF));
        let mut given = 0;
        for t in mates {
            let (Some(here), Some(t_at)) = (self.space_of(t), pos(self, t)) else { continue };
            for (&foe, &at) in &foes {
                if foe == t || self.is_dead(foe) {
                    continue;
                }
                // Out of its reach: in another space, or far from it and from the player.
                let near_player = player_at.is_some_and(|(s, p)| s == here && within(at, p));
                if !self.present_in_loaded_space(foe, Some(here)) || !(within(at, t_at) || near_player) {
                    continue;
                }
                let knows = self.awareness.get(t).is_some_and(|a| a.targets.contains_key(&foe) || a.alarms.iter().any(|x| x.owner == foe));
                if knows || !self.would_attack(t, foe) {
                    continue;
                }
                let tm = self.awareness.timers.unwrap_or_default();
                let now = self.time;
                self.awareness.actors.entry(t).or_default().alarm(foe, at, 0.0, Cause::Ally, now, &tm);
                self.provocations.notes.push(Note::Assists { helper: t, victim: FormId::PLAYER_REF, attacker: foe });
                given += 1;
            }
        }
        given
    }
}

/// `actor.OpenTeammateContainer [ignoreTeammate]`: the container menu on the actor's
/// inventory, "which allows the player to freely swap inventory with the actor"; without
/// the flag only for the player's teammates [documented: GECK wiki
/// OpenTeammateContainer]. The engine shows it (`Game::teammate_containers`). From a result
/// script of a line of the player's conversation it opens when the line is over, over the
/// conversation, which goes on once it is closed ([`Game::open_held_container`], #10060).
pub fn open_teammate_container(g: &mut Game, ctx: &Ctx, a: &Args) -> Result<Value, String> {
    let r = ctx.subject()?;
    if a.num_or(0, 0.0) == 0.0 && !g.is_teammate(r) {
        return Ok(Value::NONE);
    }
    // A line that ends the conversation leaves the menu to open after it, over the world. A
    // talk the host runs for a guest (party mode) holds nothing: its lines are said at once.
    let ending = g.dialogue.as_ref().is_some_and(|c| c.ending);
    if (g.line_beginning || ending) && g.party.acting.is_none() {
        g.container_after_line.push(r);
        return Ok(Value::NONE);
    }
    g.teammate_containers.push(r);
    Ok(Value::NONE)
}
