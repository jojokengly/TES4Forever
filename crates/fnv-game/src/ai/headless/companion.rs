//! Single-leg detached companion door handoff across residency changes (#95B.2d Stage 1).
//! Never modifies `Game.loaded_cells`. `CompanionArrival` is a candidate, never a grant.
use super::{
    anchor, distance, enabled_grid, next_clear_point, on_edge_interior, Game, Navigation,
    PackageCheck, PackageType, Pose,
};
use fnv_sim::FormId;

const MAX_DETACHED_RETRIES: u32 = 60;
const MULTIHOP_CAP: usize = 4;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct HandoffState {
    door: FormId,
    origin: FormId,
    destination: FormId,
    package: FormId,
    generation: u64,
    retries: u32,
    visited: Vec<FormId>,
}

#[derive(Clone, Debug, PartialEq)]
struct DetachedRequest {
    actor: FormId,
    package: FormId,
    generation: u64,
    from: Pose,
    door: FormId,
    peer: FormId,
    approach: Pose,
    end: Pose,
    raw_edge: (FormId, FormId, Pose, Pose),
    player: Pose,
    leash: Option<f32>,
    is_final: bool,
    player_space: FormId,
}

enum RequestOutcome {
    Ready(DetachedRequest),
    Retire,
    Skip,
}

impl Game<'_> {
    fn physical_pose(&self, mut p: Pose) -> Option<Pose> {
        if self.world.placed.world_of(p.cell).is_some() {
            p.cell = self.world.placed.exterior_cell_at(p.cell, p.pos)?;
        }
        Some(p)
    }

    fn door_blocked(&self, actor: FormId, door: FormId, peer: FormId) -> bool {
        self.npc_door_locked_against(actor, door)
            || self.npc_door_locked_against(actor, peer)
            || [door, peer].into_iter().any(|id| {
                self.activation_refused(id)
                    || !self.present(id)
                    || self.parent_activate_only(id)
                    || self.door_has_activate_block(id)
            })
    }

    fn retire_detached(&mut self, actor: FormId) {
        self.detached_handoffs.remove(&actor);
        self.oblivion_scripts.companion_arrivals.remove(&actor);
    }

    fn note_detached_retry(&mut self, actor: FormId, req: &DetachedRequest) {
        let state = self.detached_handoffs.entry(actor).or_insert(HandoffState {
            door: req.door,
            origin: req.from.cell,
            destination: req.end.cell,
            package: req.package,
            generation: req.generation,
            retries: 0,
            visited: Vec::new(),
        });
        state.retries = state.retries.saturating_add(1);
        let retries = state.retries;
        if let Some(a) = self.oblivion_scripts.companion_arrivals.get_mut(&actor) {
            a.retry_ticks = a.retry_ticks.saturating_add(1).min(MAX_DETACHED_RETRIES as u8);
        }
        if retries >= MAX_DETACHED_RETRIES {
            self.retire_detached(actor);
        }
    }

    /// Update the real `CompanionArrival` witness and non-serialized `HandoffState`
    /// after an intermediate hop succeeds (`end.cell != player.cell`) so cold `SaveLoad`
    /// mid-route resumes cleanly with zero save-schema changes (#154B).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn advance_companion_hop(
        &mut self,
        actor: FormId,
        package: FormId,
        generation: u64,
        from_cell: FormId,
        end: Pose,
        player: Pose,
        mut visited: Vec<FormId>,
        slot: usize,
        yaw_bits: u32,
    ) -> bool {
        let from_space = self.travel_space(from_cell);
        if !visited.contains(&from_space) {
            visited.push(from_space);
        }
        if visited.len() >= MULTIHOP_CAP {
            self.retire_detached(actor);
            return false;
        }
        let player_space = self.travel_space(player.cell);
        self.ensure_low_travel_index();
        let next_hop = self
            .next_exit_to_space(actor, end, player_space, &visited, &mut Default::default())
            .ok()
            .and_then(|(nd, _np, _na, ne)| {
                let ne_phys = self.physical_pose(ne)?;
                Some((nd, ne_phys))
            });
        let (door, destination, anchor_bits) = match next_hop {
            Some((nd, ne)) => (nd, ne.cell, ne.pos.map(f32::to_bits)),
            None => {
                // Next hop currently unavailable (e.g. locked/non-reciprocal): retain actor's
                // real arrival witness in `end` so subsequent ticks fail closed in `end`
                // without dropping the crossing witness or fabricating a move.
                let fallback_door = self.oblivion_scripts.companion_arrivals.get(&actor).map_or(FormId(0), |a| a.door);
                (fallback_door, end.cell, end.pos.map(f32::to_bits))
            }
        };
        let pending = fnv_oblivion::script_state::CompanionArrival {
            door,
            destination,
            origin: Some(end.cell),
            source_bits: end.pos.map(f32::to_bits),
            anchor_bits,
            yaw_bits,
            package: Some(package),
            slot,
            retry_ticks: 0,
        };
        self.oblivion_scripts.companion_arrivals.insert(actor, pending);
        self.detached_handoffs.insert(
            actor,
            HandoffState {
                door,
                origin: end.cell,
                destination,
                package,
                generation,
                retries: 0,
                visited,
            },
        );
        true
    }

    fn prune_detached_handoffs(&mut self) {
        let tracked: Vec<(FormId, HandoffState)> = self
            .detached_handoffs
            .iter()
            .map(|(&id, state)| (id, state.clone()))
            .collect();
        for (actor, state) in tracked {
            let Some(pending) = self.oblivion_scripts.companion_arrivals.get(&actor).copied()
            else {
                self.detached_handoffs.remove(&actor);
                continue;
            };
            let from = self.travel_pose(actor).and_then(|p| self.physical_pose(p));
            if from.is_some_and(|p| self.loaded_cells.contains(&p.cell)) {
                self.detached_handoffs.remove(&actor);
                continue;
            }
            let extra = self.extra.get(&actor);
            let pkg = extra.and_then(|e| e.current_package);
            let gen = extra.map(|e| e.package_activation_gen);
            let dest = self
                .physical_pose(Pose {
                    cell: pending.destination,
                    pos: pending.anchor_bits.map(f32::from_bits),
                    heading: 0.,
                })
                .map(|p| p.cell);
            let same_binding = pending.door == state.door
                && from.is_some_and(|p| p.cell == state.origin)
                && dest == Some(state.destination)
                && pkg == Some(state.package)
                && pending.package == Some(state.package)
                && gen == Some(state.generation);
            if !same_binding {
                self.retire_detached(actor);
            }
        }
    }

    fn detached_request(&mut self, actor: FormId) -> RequestOutcome {
        if !self.is_oblivion()
            || !self.cfg.headless_packages
            || self.in_menu()
            || actor == FormId::PLAYER_REF
        {
            return RequestOutcome::Skip;
        }
        let Some(pending) = self.oblivion_scripts.companion_arrivals.get(&actor).copied() else {
            return RequestOutcome::Skip;
        };
        let Some(from_raw) = self.travel_pose(actor) else {
            return RequestOutcome::Retire;
        };
        let Some(from) = self.physical_pose(from_raw) else {
            return RequestOutcome::Retire;
        };
        // Loaded companions belong strictly to the loaded pass; never double-tick.
        if self.loaded_cells.contains(&from.cell) {
            return RequestOutcome::Skip;
        }
        if !self.companion_arrival_actor_ready(actor, &pending)
            || !self.walker_ready(actor)
            || self.sleepers.contains_key(&actor)
            || self.in_actor_conversation(actor)
            || self.travel_deleted(actor)
            || !crate::functions::base_of(self, actor)
                .is_some_and(|b| super::super::is_actor_base(self.world.forms, b) && !self.travel_deleted(b))
        {
            return RequestOutcome::Retire;
        }
        let Some(extra) = self.extra.get(&actor) else {
            return RequestOutcome::Retire;
        };
        let Some(package) = extra.current_package else {
            return RequestOutcome::Retire;
        };
        if pending.package != Some(package)
            || extra.package_goal_met
            || extra.package_invalidated
            || extra.low_trip.is_some()
            || self.travel_deleted(package)
        {
            return RequestOutcome::Retire;
        }
        let generation = extra.package_activation_gen;
        let Some(player) = self.loaded_pose(FormId::PLAYER_REF) else {
            return RequestOutcome::Retire;
        };
        let Some(anchor_pose) = self.physical_pose(Pose {
            cell: pending.destination,
            pos: pending.anchor_bits.map(f32::from_bits),
            heading: 0.,
        }) else {
            return RequestOutcome::Retire;
        };
        let dest_space = self.travel_space(anchor_pose.cell);
        let player_space = self.travel_space(player.cell);
        let from_space = self.travel_space(from.cell);
        if from_space == player_space {
            return RequestOutcome::Retire;
        }
        let one_hop_direct = from_space != dest_space
            && player_space == dest_space
            && (self.world.placed.world_of(anchor_pose.cell).is_none()
                && player.cell == anchor_pose.cell
                || self.world.placed.world_of(anchor_pose.cell).is_some())
            && self.companion_arrival_valid(actor, &pending);
        if !one_hop_direct {
            // Multi-hop path (#154B): require real `companion_arrivals` actor readiness
            // and matching persisted origin/source_bits (never trigger on MoveTo alone).
            let same_origin = pending
                .origin
                .and_then(|c| {
                    self.physical_pose(Pose {
                        cell: c,
                        pos: pending.source_bits.map(f32::from_bits),
                        heading: 0.,
                    })
                })
                .is_some_and(|exp| {
                    exp.cell == from.cell && from.pos.map(f32::to_bits) == pending.source_bits
                });
            if !same_origin {
                return RequestOutcome::Retire;
            }
        }
        let Some(def) = self.package_def(&package) else {
            return RequestOutcome::Retire;
        };
        let (escort_goal, leash) = match def.ty {
            PackageType::Follow => {
                if self.package_target(actor, def) != Some(FormId::PLAYER_REF)
                    || super::follow_distance(def.target).is_none()
                {
                    return RequestOutcome::Retire;
                }
                (None, None)
            }
            PackageType::Escort => {
                if self.package_target(actor, def) != Some(FormId::PLAYER_REF) {
                    return RequestOutcome::Retire;
                }
                let Some(leash) = self.escort_leash(actor, FormId::PLAYER_REF, def) else {
                    return RequestOutcome::Retire;
                };
                let Some((dest, _)) = self.travel_goal(def) else {
                    return RequestOutcome::Retire;
                };
                let Some(goal_pose) = self.destination_pose(actor, dest) else {
                    return RequestOutcome::Retire;
                };
                (Some(goal_pose), Some(leash))
            }
            _ => return RequestOutcome::Retire,
        };
        if self.check_package(actor, package) != PackageCheck::Valid {
            return RequestOutcome::Retire;
        }
        if self.world.inventory_mut(actor).is_err() {
            return RequestOutcome::Skip;
        }
        let visited = self
            .detached_handoffs
            .get(&actor)
            .filter(|s| s.package == package && s.generation == generation)
            .map(|s| s.visited.clone())
            .unwrap_or_default();
        let (raw_edge @ (door, edge_peer, _approach_raw, _end_raw), approach, end, is_final) =
            if one_hop_direct {
                if let Some(state) = self.detached_handoffs.get(&actor) {
                    if state.door != pending.door
                        || state.origin != from.cell
                        || state.destination != anchor_pose.cell
                        || state.package != package
                        || state.generation != generation
                    {
                        return RequestOutcome::Retire;
                    }
                }
                let Some(raw_edge @ (door, _edge_peer, approach_raw, end_raw)) =
                    self.permitted_exit(actor, pending.door, &mut Default::default())
                else {
                    return RequestOutcome::Retire;
                };
                let Some(approach) = self.physical_pose(approach_raw) else {
                    return RequestOutcome::Retire;
                };
                let Some(end) = self.loaded_physical_pose(end_raw) else {
                    return RequestOutcome::Retire;
                };
                if door != pending.door
                    || approach.cell != from.cell
                    || end.cell != anchor_pose.cell
                    || end.pos.map(f32::to_bits) != pending.anchor_bits
                {
                    return RequestOutcome::Retire;
                }
                (raw_edge, approach, end, true)
            } else {
                if visited.len() >= MULTIHOP_CAP {
                    return RequestOutcome::Retire;
                }
                self.ensure_low_travel_index();
                let Ok(raw_edge @ (_door, _edge_peer, approach_raw, end_raw)) =
                    self.next_exit_to_space(
                        actor,
                        from,
                        player_space,
                        &visited,
                        &mut Default::default(),
                    )
                else {
                    return RequestOutcome::Retire;
                };
                let Some(approach) = self.physical_pose(approach_raw) else {
                    return RequestOutcome::Retire;
                };
                let Some(end) = self.physical_pose(end_raw) else {
                    return RequestOutcome::Retire;
                };
                let end_space = self.travel_space(end.cell);
                let is_final = end_space == player_space
                    && (self.world.placed.world_of(end.cell).is_some() || end.cell == player.cell);
                if approach.cell != from.cell || (!is_final && visited.contains(&end_space)) {
                    return RequestOutcome::Retire;
                }
                if is_final && self.loaded_physical_pose(end_raw) != Some(end) {
                    return RequestOutcome::Retire;
                }
                (raw_edge, approach, end, is_final)
            };
        // Reciprocal XTEL required for detached handoff.
        let Some(tp) = self.world.placed.get(door).and_then(|r| r.teleport) else {
            return RequestOutcome::Retire;
        };
        let peer = tp.door;
        if peer != edge_peer
            || self
                .world
                .placed
                .get(peer)
                .and_then(|r| r.teleport)
                .is_none_or(|rev| rev.door != door)
            || self.door_blocked(actor, door, peer)
        {
            return RequestOutcome::Retire;
        }
        if is_final {
            if let Some(goal_pose) = escort_goal {
                self.ensure_low_travel_index();
                let Ok(escort_edge) =
                    self.next_exit(actor, from, goal_pose, &[], &mut Default::default())
                else {
                    return RequestOutcome::Retire;
                };
                if escort_edge.0 != door
                    || escort_edge.1 != peer
                    || self.physical_pose(escort_edge.2) != Some(approach)
                    || self.loaded_physical_pose(escort_edge.3) != Some(end)
                {
                    return RequestOutcome::Retire;
                }
            }
        }
        RequestOutcome::Ready(DetachedRequest {
            actor,
            package,
            generation,
            from,
            door,
            peer,
            approach,
            end,
            raw_edge,
            player,
            leash,
            is_final,
            player_space,
        })
    }

    /// Return reciprocal peer's authored floor-level `XTEL` landing on `req.from.cell`
    /// only when `req.door` is unmoved and the back-link is reciprocal and finite (#147).
    fn detached_reciprocal_approach_pos(&self, req: &DetachedRequest) -> Option<[f32; 3]> {
        let placed_door = self.world.placed.get(req.door)?;
        let live_door = self.travel_pose(req.door).and_then(|p| self.physical_pose(p))?;
        if live_door.cell != req.from.cell || live_door.pos != placed_door.pos {
            return None;
        }
        let rev = self
            .world
            .placed
            .get(req.peer)?
            .teleport
            .filter(|rev| rev.door == req.door && rev.pos.iter().chain(&rev.rot).all(|v| v.is_finite()))?;
        let cell = self.world.placed.teleport_cell(&rev)?;
        let landing = self.physical_pose(Pose {
            cell,
            pos: rev.pos,
            heading: rev.rot[2],
        })?;
        (landing.cell == req.from.cell).then_some(landing.pos)
    }

    /// [design] #95B.2f + #147: prefer the reciprocal partner's authored XTEL landing
    /// on the source side (floor Z) when anchoring a PGRD path, because
    /// `low_travel::static_exit` returns `DOOR.DATA` (mid-height mesh pivot).
    /// Accept `stop` when `stance` has direct door contact (#95B.2f) OR when
    /// `stance -> rev_XTEL` is bounded (<= 128u, |dz| <= 30u) and walkable so
    /// `on_final_leg` can advance to `rev_XTEL` (#147).
    fn detached_approach_stop(
        &self,
        nav: &dyn Navigation,
        req: &DetachedRequest,
        grid: &fnv_world::pathgrid::PathGrid,
    ) -> Option<usize> {
        if let Some(rev_pos) = self.detached_reciprocal_approach_pos(req) {
            if let Some(stop) = anchor(grid, rev_pos) {
                let stance = grid.points[stop].pos;
                if nav.detached_door_contact(self, req.actor, req.from.cell, stance, req.door)
                    || (distance(stance, rev_pos) <= 128.0
                        && (rev_pos[2] - stance[2]).abs() <= 30.0
                        && nav.detached_walkable(self, req.actor, req.from.cell, stance, rev_pos))
                {
                    return Some(stop);
                }
            }
        }
        anchor(grid, req.approach.pos)
    }

    pub(super) fn tick_detached_companions(&mut self, nav: &dyn Navigation, dt: f32) {
        if !self.is_oblivion()
            || !self.cfg.headless_packages
            || self.in_menu()
            || !dt.is_finite()
            || dt <= 0.
        {
            return;
        }
        self.prune_detached_handoffs();
        if self.oblivion_scripts.companion_arrivals.is_empty() {
            return;
        }
        let mut candidates: Vec<FormId> = self
            .oblivion_scripts
            .companion_arrivals
            .keys()
            .copied()
            .filter(|&actor| {
                self.travel_pose(actor)
                    .and_then(|p| self.physical_pose(p))
                    .is_none_or(|p| !self.loaded_cells.contains(&p.cell))
            })
            .collect();
        if candidates.is_empty() {
            return;
        }
        candidates.sort_unstable();
        let actor = candidates[(self.frame as usize) % candidates.len()];
        self.step_detached_companion(nav, actor, dt);
    }

    fn step_detached_companion(&mut self, nav: &dyn Navigation, actor: FormId, dt: f32) {
        let req = match self.detached_request(actor) {
            RequestOutcome::Ready(req) => req,
            RequestOutcome::Retire => {
                self.retire_detached(actor);
                return;
            }
            RequestOutcome::Skip => return,
        };
        self.detached_handoffs
            .entry(actor)
            .or_insert(HandoffState {
                door: req.door,
                origin: req.from.cell,
                destination: req.end.cell,
                package: req.package,
                generation: req.generation,
                retries: self
                    .oblivion_scripts
                    .companion_arrivals
                    .get(&actor)
                    .map_or(0, |a| u32::from(a.retry_ticks)),
                visited: Vec::new(),
            });
        let Some(grid) = nav
            .grid(req.from.cell)
            .filter(|g| g.cell == req.from.cell.0)
            .and_then(|g| enabled_grid(self, g))
        else {
            self.retire_detached(actor);
            return;
        };
        let rev_pos = self.detached_reciprocal_approach_pos(&req);
        let (Some(start), Some(stop)) = (
            anchor(&grid, req.from.pos),
            self.detached_approach_stop(nav, &req, &grid),
        ) else {
            self.retire_detached(actor);
            return;
        };
        let stance = grid.points[stop].pos;
        let stride = nav.speed(self, actor) * dt;
        if !stride.is_finite() || stride <= 0. {
            self.note_detached_retry(actor, &req);
            return;
        }
        // Port #147 `on_final_leg` BEFORE the PGRD walk block so a detached companion
        // mid-way along `stance -> rev_XTEL` (including after cold SaveLoad) advances
        // monotonically toward `rev_XTEL` without snapping back to `stance`.
        let on_final_leg = rev_pos.is_some_and(|rp| {
            distance(stance, rp) <= 128.0
                && (rp[2] - stance[2]).abs() <= 30.0
                && (req.from.pos == rp || on_edge_interior(stance, rp, req.from.pos))
        });
        if req.from.pos != stance && !on_final_leg {
            let next = match next_clear_point(
                &grid,
                start,
                stop,
                req.from.pos,
                stance,
                |_, next| {
                    let length = distance(req.from.pos, next);
                    length > 0.
                        && length.is_finite()
                        && (next[2] - req.from.pos[2]).abs() <= 30.
                        && nav.detached_walkable(self, actor, req.from.cell, req.from.pos, next)
                },
                |u, v| {
                    let length = distance(u, v);
                    length > 0.
                        && length.is_finite()
                        && (v[2] - u[2]).abs() <= 30.
                        && nav.detached_walkable(self, actor, req.from.cell, u, v)
                },
            ) {
                Ok(Some(next)) => next,
                Ok(None) => {
                    self.note_detached_retry(actor, &req);
                    return;
                }
                Err(()) => {
                    self.retire_detached(actor);
                    return;
                }
            };
            let length = distance(req.from.pos, next);
            let pos = if stride >= length {
                next
            } else {
                std::array::from_fn(|i| {
                    req.from.pos[i] + (next[i] - req.from.pos[i]) * (stride / length)
                })
            };
            if self
                .physical_pose(Pose { pos, ..req.from })
                .is_none_or(|p| p.cell != req.from.cell)
                || (req.is_final
                    && req.leash.is_some_and(|leash| {
                        distance(pos, req.approach.pos) + distance(req.end.pos, req.player.pos) > leash
                    }))
                || !nav.detached_walkable(self, actor, req.from.cell, req.from.pos, pos)
            {
                self.note_detached_retry(actor, &req);
                return;
            }
            let heading = (next[0] - req.from.pos[0]).atan2(next[1] - req.from.pos[1]);
            if self
                .set_actor_place(actor, Some(req.from.cell), pos, heading)
                .is_ok()
            {
                if let Some(a) = self.oblivion_scripts.companion_arrivals.get_mut(&actor) {
                    a.origin = Some(req.from.cell);
                    a.source_bits = pos.map(f32::to_bits);
                }
                self.set_ai_phase(actor, Some(super::AiPhase::Travelling));
            } else {
                self.note_detached_retry(actor, &req);
            }
            return;
        }
        if (req.from.pos == stance || on_final_leg)
            && !nav.detached_door_contact(self, actor, req.from.cell, req.from.pos, req.door)
        {
            let Some(rp) = rev_pos else {
                self.note_detached_retry(actor, &req);
                return;
            };
            let length = distance(req.from.pos, rp);
            if length <= 0.0
                || !length.is_finite()
                || distance(stance, rp) > 128.0
                || (rp[2] - stance[2]).abs() > 30.0
                || (rp[2] - req.from.pos[2]).abs() > 30.0
                || !nav.detached_walkable(self, actor, req.from.cell, req.from.pos, rp)
            {
                self.note_detached_retry(actor, &req);
                return;
            }
            let pos = if stride >= length {
                rp
            } else {
                std::array::from_fn(|i| {
                    req.from.pos[i] + (rp[i] - req.from.pos[i]) * (stride / length)
                })
            };
            if self
                .physical_pose(Pose { pos, ..req.from })
                .is_none_or(|p| p.cell != req.from.cell)
                || (req.is_final
                    && req.leash.is_some_and(|leash| {
                        distance(pos, req.approach.pos) + distance(req.end.pos, req.player.pos) > leash
                    }))
                || !nav.detached_walkable(self, actor, req.from.cell, req.from.pos, pos)
            {
                self.note_detached_retry(actor, &req);
                return;
            }
            let heading = (rp[0] - req.from.pos[0]).atan2(rp[1] - req.from.pos[1]);
            if self
                .set_actor_place(actor, Some(req.from.cell), pos, heading)
                .is_ok()
            {
                if let Some(a) = self.oblivion_scripts.companion_arrivals.get_mut(&actor) {
                    a.origin = Some(req.from.cell);
                    a.source_bits = pos.map(f32::to_bits);
                }
                self.set_ai_phase(actor, Some(super::AiPhase::Travelling));
            } else {
                self.note_detached_retry(actor, &req);
            }
            return;
        }
        if req.is_final
            && req.leash.is_some_and(|leash| {
                distance(req.from.pos, req.approach.pos) + distance(req.end.pos, req.player.pos) > leash
            })
        {
            self.note_detached_retry(actor, &req);
            return;
        }
        let clear = |g: &Self| {
            let landing_ok = if g.loaded_cells.contains(&req.end.cell) {
                nav.landing_clear(g, actor, req.end.cell, req.end.pos)
            } else {
                nav.remote_landing_clear(g, actor, req.end.cell, req.end.pos)
            };
            nav.detached_door_contact(g, actor, req.from.cell, req.from.pos, req.door) && landing_ok
        };
        if !clear(self) {
            self.note_detached_retry(actor, &req);
            return;
        }
        // Release all scene borrows before any VM callback.
        if !self.activation_begins(actor, req.door) {
            self.retire_detached(actor);
            return;
        }
        if self.in_menu()
            || self.check_package(actor, req.package) != PackageCheck::Valid
            || self.cant_open_doors(actor)
            || !matches!(self.detached_request(actor), RequestOutcome::Ready(after) if after == req)
            || self.permitted_exit(actor, req.door, &mut Default::default()) != Some(req.raw_edge)
            || self.door_blocked(actor, req.door, req.peer)
        {
            self.retire_detached(actor);
            return;
        }
        if !clear(self) {
            self.note_detached_retry(actor, &req);
            return;
        }
        let relocated = self.extra[&actor].package_relocated;
        let prev_visited = self
            .detached_handoffs
            .get(&actor)
            .map(|s| s.visited.clone())
            .unwrap_or_default();
        let (prev_slot, prev_yaw_bits) = self
            .oblivion_scripts
            .companion_arrivals
            .get(&actor)
            .map_or((0, 0), |a| (a.slot, a.yaw_bits));
        // Consume handoff before activation so re-entrant callbacks cannot double-fire.
        self.retire_detached(actor);
        let Ok(result) = self.default_activation(actor, req.door, true) else {
            return;
        };
        let arrived = if req.is_final {
            self.loaded_pose(actor) == Some(req.end)
        } else {
            self.travel_pose(actor).and_then(|p| self.physical_pose(p)) == Some(req.end)
        };
        if result["result"] == "teleported" && result["to_door"] == req.peer.to_string() && arrived {
            if let Some(e) = self.extra.get_mut(&actor).filter(|e| {
                e.current_package == Some(req.package)
                    && e.package_activation_gen == req.generation
                    && !e.package_invalidated
                    && !e.package_goal_met
            }) {
                e.package_relocated = relocated;
                self.set_ai_phase(actor, Some(super::AiPhase::Travelling));
                if !req.is_final {
                    let cur_player = self.loaded_pose(FormId::PLAYER_REF).unwrap_or(req.player);
                    if self.travel_space(cur_player.cell) == req.player_space {
                        self.advance_companion_hop(
                            actor,
                            req.package,
                            req.generation,
                            req.from.cell,
                            req.end,
                            cur_player,
                            prev_visited,
                            prev_slot,
                            prev_yaw_bits,
                        );
                    }
                }
            }
        }
    }
}
