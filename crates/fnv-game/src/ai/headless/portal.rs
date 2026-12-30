//! A portal is one package leg. Only the ordinary goal consumer can finish it.
use super::{
    anchor, distance, enabled_grid, next_clear_point, on_edge_interior, Destination, Game,
    LocationKind, Navigation, PackageCheck, PackageType, Pose,
};
use fnv_sim::FormId;

/// Typed destination descriptor shared across #129B B1 (InCell) and B2
/// (landing-qualified stationary STAT marker). Separate from Travel's Pose.
#[derive(Clone, Copy, PartialEq)]
enum WanderGoal {
    InteriorCell(FormId),
    StationaryMarker {
        reference: FormId,
        base: FormId,
        pose: Pose,
        radius: f32,
    },
}

impl WanderGoal {
    fn dest_cell(self) -> FormId {
        match self {
            Self::InteriorCell(cell) => cell,
            Self::StationaryMarker { pose, .. } => pose.cell,
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum RemoteTarget {
    Travel { base: FormId, target: FormId },
    Wander { base: FormId, goal: WanderGoal },
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Request {
    actor: FormId,
    package: FormId,
    generation: u64,
    from: Pose,
    dest_cell: FormId,
    participant: Option<(FormId, Pose, f32)>,
    crossing: Option<FormId>,
    remote: Option<RemoteTarget>,
}

impl Game<'_> {
    // Fixed placed marker in an unloaded interior or exterior cell (#154A).
    // Persistent exterior markers bind through worldspace membership + world_cell_at.
    fn departure_goal(&self, actor: FormId, package: FormId, target: FormId) -> Option<(FormId, Pose)> {
        let def = self.package_def(&package)?;
        let placed = self.world.placed;
        let npc = placed.get(actor)?;
        let marker = placed.get(target)?;
        let goal = self.destination_pose(actor, Destination::Reference(target))?;
        let goal_ok = match def.ty {
            PackageType::Travel => {
                matches!(self.travel_goal(def)?, (Destination::Reference(id), _) if id == target)
            }
            PackageType::Ambush => self.meeting(actor, def).is_some_and(|m| m.marker == target),
            _ => return None,
        };
        let marker_in_goal_cell = match placed.world_of(goal.cell) {
            None => marker.cell == Some(goal.cell),
            Some(world) => {
                marker.cell.is_some_and(|mc| placed.world_of(mc) == Some(world))
                    && placed.world_cell_at(world, goal.pos) == Some(goal.cell)
            }
        };
        if !self.is_oblivion() || !self.cfg.headless_packages || actor == FormId::PLAYER_REF
            || !goal_ok || target == FormId::PLAYER_REF
            || self.no_low_level_processing(actor) || !self.resident_can_walk(actor)
            || self.in_actor_conversation(actor) || self.travel_deleted(actor) || self.sleepers.contains_key(&actor)
            || &npc.sig != b"ACHR" || self.world.forms.sig(npc.base) != Some(*b"NPC_")
            || crate::functions::base_of(self, actor) != Some(npc.base) || self.travel_deleted(npc.base)
            || crate::functions::base_of(self, target) != Some(marker.base)
            || !marker_in_goal_cell || marker.pos != goal.pos
            || !goal.pos.iter().all(|v| v.is_finite())
            || self.travel_deleted(goal.cell)
            || self.loaded_cells.contains(&goal.cell) || self.cell_of(FormId::PLAYER_REF) == Some(goal.cell)
            || !self.world.calendar().is_ok_and(|c| c.days_passed.is_finite() && c.hour.is_finite())
        {
            return None;
        }
        Some((npc.base, goal))
    }

    // #129B B1 (InCell interior) and B2 (stationary placed STAT marker in an interior).
    // Never casts Wander to Travel, never accepts exterior destinations or PTDT.
    fn departure_wander(&self, actor: FormId, package: FormId) -> Option<(FormId, WanderGoal)> {
        let def = self.package_def(&package)?;
        let placed = self.world.placed;
        let npc = placed.get(actor)?;
        let loc = def.location?;
        if !self.is_oblivion()
            || !self.cfg.headless_packages
            || actor == FormId::PLAYER_REF
            || def.ty != PackageType::Wander
            || def.target.is_some()
            || loc.radius < 0
            || self.no_low_level_processing(actor)
            || !self.resident_can_walk(actor)
            || self.in_actor_conversation(actor)
            || self.travel_deleted(actor)
            || self.sleepers.contains_key(&actor)
            || &npc.sig != b"ACHR"
            || self.world.forms.sig(npc.base) != Some(*b"NPC_")
            || crate::functions::base_of(self, actor) != Some(npc.base)
            || self.travel_deleted(npc.base)
            || !self.world.calendar().is_ok_and(|c| c.days_passed.is_finite() && c.hour.is_finite())
        {
            return None;
        }
        let goal = match loc.kind {
            LocationKind::InCell(Some(cell)) => {
                if !placed.by_cell.contains_key(&cell)
                    || placed.world_of(cell).is_some()
                    || self.travel_deleted(cell)
                    || self.loaded_cells.contains(&cell)
                    || self.cell_of(FormId::PLAYER_REF) == Some(cell)
                {
                    return None;
                }
                WanderGoal::InteriorCell(cell)
            }
            LocationKind::NearReference(Some(target)) => {
                if target == FormId::PLAYER_REF
                    || !self.present(target)
                    || self.culled(target)
                    || self.travel_deleted(target)
                {
                    return None;
                }
                let marker = placed.get(target)?;
                if self.world.forms.sig(marker.base) != Some(*b"STAT")
                    || self.travel_deleted(marker.base)
                    || crate::functions::base_of(self, target) != Some(marker.base)
                {
                    return None;
                }
                let pose = self.destination_pose(actor, Destination::Reference(target))?;
                if marker.cell != Some(pose.cell)
                    || marker.pos != pose.pos
                    || !pose.pos.iter().all(|v| v.is_finite())
                    || self.world.peek(target).is_some_and(|s| s.pos != marker.pos || s.cell != marker.cell)
                    || placed.world_of(pose.cell).is_some()
                    || self.travel_deleted(pose.cell)
                    || self.loaded_cells.contains(&pose.cell)
                    || self.cell_of(FormId::PLAYER_REF) == Some(pose.cell)
                {
                    return None;
                }
                WanderGoal::StationaryMarker {
                    reference: target,
                    base: marker.base,
                    pose,
                    radius: loc.radius as f32,
                }
            }
            _ => return None,
        };
        Some((npc.base, goal))
    }

    pub(super) fn portal_request(&self, actor: FormId) -> Option<Request> {
        let extra = self.extra.get(&actor)?;
        let package = extra.current_package?;
        let def = self.package_def(&package)?;
        let from = self.loaded_pose(actor)?;
        let mut participant = None;
        let (dest_cell, remote) = if def.ty == PackageType::Wander {
            let (base, goal) = self.departure_wander(actor, package)?;
            (goal.dest_cell(), Some(RemoteTarget::Wander { base, goal }))
        } else {
            let target = match def.ty {
                PackageType::Follow => {
                    let who = self.package_target(actor, def)?;
                    super::follow_distance(def.target)?;
                    self.participant(actor, who)?;
                    Some(who)
                }
                PackageType::Travel | PackageType::Escort => {
                    let target = match self.travel_goal(def)?.0 {
                        Destination::Editor => None,
                        Destination::Reference(id) => Some(id),
                    };
                    if def.ty == PackageType::Escort {
                        let who = self.package_target(actor, def)?;
                        let pose = self.participant(actor, who)?;
                        let leash = self.escort_leash(actor, who, def)?;
                        if pose.cell == from.cell && distance(from.pos, pose.pos) > leash {
                            return None;
                        }
                        participant = Some((who, pose, leash));
                    }
                    target
                }
                PackageType::Ambush => {
                    let m = self.meeting(actor, def)?;
                    Some(m.marker)
                }
                _ => return None,
            };
            match self.loaded_goal(
                actor,
                target.map_or(Destination::Editor, Destination::Reference),
            ) {
                Some(goal) => (goal.cell, None),
                None => {
                    let id = target?;
                    let (base, goal) = self.departure_goal(actor, package, id)?;
                    (goal.cell, Some(RemoteTarget::Travel { base, target: id }))
                }
            }
        };
        if self.travel_space(from.cell) == self.travel_space(dest_cell)
            || !self.walker_ready(actor)
            || self.in_actor_conversation(actor)
            || self.travel_deleted(actor)
            || self.travel_deleted(package)
            || extra.package_goal_met
            || extra.package_invalidated
            || extra.low_trip.is_some()
        {
            return None;
        }
        // A player crossing is witnessed by the existing deferred arrival,
        // never by the coordinates of a MoveTo. An escort waits on its side.
        let crossing = if (def.ty == PackageType::Follow && participant.is_none() && self.package_target(actor, def) == Some(FormId::PLAYER_REF))
            || participant.is_some_and(|(_, pose, _)| pose.cell != from.cell)
        {
            if participant.is_some_and(|(who, _, _)| who != FormId::PLAYER_REF) {
                return None;
            }
            let a = self.oblivion_scripts.companion_arrivals.get(&actor)?;
            let one_hop_ok = self.companion_arrival_valid(actor, a);
            let multihop_ok = !one_hop_ok
                && self.companion_arrival_actor_ready(actor, a)
                && self.world.peek(actor).is_some_and(|s| {
                    s.cell == a.origin && s.pos.map(f32::to_bits) == a.source_bits
                });
            if !one_hop_ok && !multihop_ok {
                return None;
            }
            one_hop_ok.then_some(a.door)
        } else {
            if !self.resident_can_walk(actor) {
                return None;
            }
            None
        };
        Some(Request {
            actor,
            package,
            generation: extra.package_activation_gen,
            from,
            dest_cell,
            participant,
            crossing,
            remote,
        })
    }

    /// Return the reciprocal peer's authored floor-level `XTEL` landing only when
    /// `door` is unmoved and the back-link is reciprocal, finite, and lands in
    /// `from_cell`. Never returns the `DOOR.DATA` mid-height fallback (`#147`).
    fn reciprocal_portal_approach_pos(
        &self,
        door: FormId,
        peer: FormId,
        from_cell: FormId,
    ) -> Option<[f32; 3]> {
        let placed_door = self.world.placed.get(door)?;
        let live_door = self.travel_pose(door)?;
        if live_door.cell != from_cell || live_door.pos != placed_door.pos {
            return None;
        }
        let peer_tp = self.world.placed.get(peer)?.teleport?;
        if peer_tp.door != door
            || self.world.placed.teleport_cell(&peer_tp) != Some(from_cell)
            || !peer_tp.pos.iter().all(|v| v.is_finite())
        {
            return None;
        }
        Some(peer_tp.pos)
    }

    pub(super) fn step_portal(&mut self, nav: &dyn Navigation, req: Request, dt: f32) {
        let Request {
            actor,
            from,
            dest_cell,
            participant,
            crossing,
            ..
        } = req;
        if self.check_package(actor, req.package) != PackageCheck::Valid
            || self.portal_request(actor) != Some(req)
        {
            return;
        }
        // The shared permission query reads materialized inventory.
        if self.world.inventory_mut(actor).is_err() {
            return;
        }
        let goal_space = self.travel_space(dest_cell);
        let Ok(edge @ (door, peer, approach, end)) =
            self.next_exit_to_space(actor, from, goal_space, &[], &mut Default::default())
        else {
            return;
        };
        let blocked = |g: &Self| {
            g.npc_door_locked_against(actor, peer)
                || [door, peer].into_iter().any(|id| {
                    g.activation_refused(id)
                        || !g.present(id)
                        || g.parent_activate_only(id)
                        || g.door_has_activate_block(id)
                })
        };
        let multihop_companion = req.remote.is_none()
            && crossing.is_none()
            && self
                .oblivion_scripts
                .companion_arrivals
                .contains_key(&actor)
            && self.travel_space(end.cell) != goal_space;
        // Multi-hop Travel/Ambush toward an already-loaded destination cell (#159):
        // intermediate unloaded hop reuses remote_landing_clear + continue_from_portal.
        let loaded_multihop_target = if req.remote.is_none()
            && crossing.is_none()
            && participant.is_none()
            && !self.loaded_cells.contains(&end.cell)
            && self.travel_space(end.cell) != goal_space
            && self.travel_space(end.cell) != self.travel_space(from.cell)
        {
            self.package_def(&req.package).and_then(|def| match def.ty {
                PackageType::Travel => match self.travel_goal(def)?.0 {
                    Destination::Reference(target) => Some(target),
                    Destination::Editor => None,
                },
                PackageType::Ambush => self.meeting(actor, def).map(|m| m.marker),
                _ => None,
            })
        } else {
            None
        };
        let multihop_loaded_goal = loaded_multihop_target.is_some();
        let peer_matches = |g: &Self| {
            if let Some(remote) = req.remote {
                let peer_ok = g.travel_pose(peer).is_some_and(|p| p.cell == end.cell)
                    && g.world.placed.get(peer).and_then(|r| r.teleport).is_some_and(|tp| tp.door == door);
                if !peer_ok {
                    return false;
                }
                match remote {
                    RemoteTarget::Wander {
                        goal: WanderGoal::StationaryMarker { pose, radius, .. },
                        ..
                    } => end.cell == dest_cell && distance(end.pos, pose.pos) <= radius,
                    RemoteTarget::Wander { .. } => end.cell == dest_cell,
                    RemoteTarget::Travel { .. } => {
                        if end.cell == dest_cell {
                            true
                        } else {
                            let end_space = g.travel_space(end.cell);
                            let from_space = g.travel_space(from.cell);
                            end_space != from_space
                                && goal_space != from_space
                                && g.next_exit_to_space(
                                    actor,
                                    from,
                                    goal_space,
                                    &[],
                                    &mut Default::default(),
                                ) == Ok(edge)
                        }
                    }
                }
            } else if multihop_companion {
                g.travel_pose(peer).is_some_and(|p| p.cell == end.cell)
                    && g.world
                        .placed
                        .get(peer)
                        .and_then(|r| r.teleport)
                        .is_some_and(|tp| tp.door == door)
                    && g.travel_space(end.cell) != g.travel_space(from.cell)
            } else if multihop_loaded_goal {
                let end_space = g.travel_space(end.cell);
                let from_space = g.travel_space(from.cell);
                g.travel_pose(peer).is_some_and(|p| p.cell == end.cell)
                    && g.world
                        .placed
                        .get(peer)
                        .and_then(|r| r.teleport)
                        .is_some_and(|tp| tp.door == door)
                    && end_space != from_space
                    && goal_space != from_space
                    && g.next_exit_to_space(
                        actor,
                        from,
                        goal_space,
                        &[],
                        &mut Default::default(),
                    ) == Ok(edge)
            } else {
                g.loaded_physical_pose(end) == Some(end)
                    && g.loaded_pose(peer).is_some_and(|p| p.cell == end.cell)
            }
        };
        if approach.cell != from.cell
            || crossing.is_some_and(|d| d != door)
            || !peer_matches(self)
            || blocked(self)
            || (crossing.is_some()
                && self
                    .oblivion_scripts
                    .companion_arrivals
                    .get(&actor)
                    .is_some_and(|a| {
                        a.destination != end.cell || a.anchor_bits != end.pos.map(f32::to_bits)
                    }))
        {
            return;
        }
        let Some(grid) = nav
            .grid(from.cell)
            .filter(|g| g.cell == from.cell.0)
            .and_then(|g| enabled_grid(self, g))
        else {
            return;
        };
        let rev_pos = self.reciprocal_portal_approach_pos(door, peer, from.cell);
        let approach_pos = rev_pos.unwrap_or(approach.pos);
        let (Some(start), Some(stop)) = (anchor(&grid, from.pos), anchor(&grid, approach_pos))
        else {
            return;
        };
        let stance = grid.points[stop].pos;
        let stride = nav.speed(self, actor) * dt;
        if !stride.is_finite() || stride <= 0. {
            return;
        }
        // Compute `on_final_leg` BEFORE the PGRD walk block so an actor mid-way along
        // `stance -> rev_XTEL` (including after cold SaveLoad) never snaps back to `stance`.
        let on_final_leg = rev_pos.is_some_and(|rp| {
            distance(stance, rp) <= 128.0
                && (rp[2] - stance[2]).abs() <= 30.0
                && (from.pos == rp || on_edge_interior(stance, rp, from.pos))
        });
        if from.pos != stance && !on_final_leg {
            let Ok(Some(next)) = next_clear_point(
                &grid,
                start,
                stop,
                from.pos,
                stance,
                |_, next| {
                    let length = distance(from.pos, next);
                    length > 0.
                        && length.is_finite()
                        && (next[2] - from.pos[2]).abs() <= 30.
                        && nav.walkable(self, actor, from.pos, next)
                },
                |u, v| {
                    let length = distance(u, v);
                    length > 0.
                        && length.is_finite()
                        && (v[2] - u[2]).abs() <= 30.
                        && nav.segment_walkable(self, actor, from.cell, u, v)
                },
            ) else {
                return;
            };
            let length = distance(from.pos, next);
            let pos = if stride >= length {
                next
            } else {
                std::array::from_fn(|i| from.pos[i] + (next[i] - from.pos[i]) * (stride / length))
            };
            if self
                .loaded_physical_pose(Pose { pos, ..from })
                .is_none_or(|p| p.cell != from.cell)
                || !nav.walkable(self, actor, from.pos, pos)
                || (!multihop_companion
                    && participant.is_some_and(|(_, p, leash)| {
                        if p.cell == from.cell {
                            distance(pos, p.pos) > leash
                        } else {
                            p.cell != end.cell
                                || distance(pos, approach.pos) + distance(end.pos, p.pos) > leash
                        }
                    }))
            {
                return;
            }
            let heading = (next[0] - from.pos[0]).atan2(next[1] - from.pos[1]);
            if self
                .set_actor_place(actor, Some(from.cell), pos, heading)
                .is_ok()
            {
                if let Some(a) = self.oblivion_scripts.companion_arrivals.get_mut(&actor) {
                    a.source_bits = pos.map(f32::to_bits);
                }
                self.set_ai_phase(actor, Some(super::AiPhase::Travelling));
            }
            return;
        }
        if (from.pos == stance || on_final_leg) && !nav.door_contact(self, actor, door) {
            let Some(rp) = rev_pos else { return };
            let length = distance(from.pos, rp);
            if length <= 0.0
                || !length.is_finite()
                || distance(stance, rp) > 128.0
                || (rp[2] - stance[2]).abs() > 30.0
                || (rp[2] - from.pos[2]).abs() > 30.0
                || !nav.walkable(self, actor, from.pos, rp)
            {
                return;
            }
            let pos = if stride >= length {
                rp
            } else {
                std::array::from_fn(|i| from.pos[i] + (rp[i] - from.pos[i]) * (stride / length))
            };
            if self
                .loaded_physical_pose(Pose { pos, ..from })
                .is_none_or(|p| p.cell != from.cell)
                || !nav.walkable(self, actor, from.pos, pos)
                || (!multihop_companion
                    && participant.is_some_and(|(_, p, leash)| {
                        if p.cell == from.cell {
                            distance(pos, p.pos) > leash
                        } else {
                            p.cell != end.cell
                                || distance(pos, approach.pos) + distance(end.pos, p.pos) > leash
                        }
                    }))
            {
                return;
            }
            let heading = (rp[0] - from.pos[0]).atan2(rp[1] - from.pos[1]);
            if self
                .set_actor_place(actor, Some(from.cell), pos, heading)
                .is_ok()
            {
                if let Some(a) = self.oblivion_scripts.companion_arrivals.get_mut(&actor) {
                    a.source_bits = pos.map(f32::to_bits);
                }
                self.set_ai_phase(actor, Some(super::AiPhase::Travelling));
            }
            return;
        }
        if !multihop_companion
            && participant.is_some_and(|(_, p, leash)| {
                p.cell != end.cell
                    || distance(from.pos, approach.pos) + distance(end.pos, p.pos) > leash
            })
        {
            return;
        }
        let clear = |g: &Self| {
            nav.door_contact(g, actor, door) && match req.remote {
                Some(RemoteTarget::Wander {
                    goal: WanderGoal::StationaryMarker { reference, pose, .. },
                    ..
                }) => {
                    peer_matches(g)
                        && g.present(reference)
                        && nav.remote_landing_clear(g, actor, end.cell, end.pos)
                        && nav.remote_segment_clear(g, actor, end.cell, end.pos, pose.pos)
                }
                Some(_) => peer_matches(g) && nav.remote_landing_clear(g, actor, end.cell, end.pos),
                None if multihop_companion || multihop_loaded_goal => {
                    peer_matches(g)
                        && if g.loaded_cells.contains(&end.cell) {
                            nav.landing_clear(g, actor, end.cell, end.pos)
                        } else {
                            nav.remote_landing_clear(g, actor, end.cell, end.pos)
                        }
                }
                None => nav.landing_clear(g, actor, end.cell, end.pos),
            }
        };
        // Pre-activation callbacks can replace the package, door or obstacle.
        // Recheck the same directed edge after all physics borrows have ended.
        if !clear(self)
            || !self.activation_begins(actor, door)
            || self.in_menu()
            || self.check_package(actor, req.package) != PackageCheck::Valid
            || self.portal_request(actor) != Some(req)
            || self.cant_open_doors(actor)
            || self.permitted_exit(actor, door, &mut Default::default()) != Some(edge)
            || blocked(self)
            || !clear(self)
        {
            return;
        }
        let relocated = self.extra[&actor].package_relocated;
        if let Some(remote) = req.remote {
            if self.next_exit_to_space(actor, from, goal_space, &[], &mut Default::default()) != Ok(edge) {
                return;
            }
            let Ok(result) = self.default_activation(actor, door, true) else { return };
            if result["result"] != "teleported" || result["to_door"] != peer.to_string()
                || self.travel_pose(actor) != Some(end)
                || !self.extra.get(&actor).is_some_and(|e| {
                    e.current_package == Some(req.package) && e.package_activation_gen == req.generation
                        && !e.package_invalidated && !e.package_goal_met && e.low_trip.is_none()
                })
            {
                return;
            }
            // note_relocated cleared any old trip. Restore only the unchanged
            // activation's relocation bit before testing the held package.
            self.extra.get_mut(&actor).unwrap().package_relocated = relocated;
            match remote {
                RemoteTarget::Travel { base, target } => {
                    if let Some((now_base, goal)) = self.departure_goal(actor, req.package, target) {
                        if now_base == base
                            && goal.cell == dest_cell
                            && self.check_package(actor, req.package) == PackageCheck::Valid
                            && self.package_def(&req.package).is_some_and(|d| {
                                d.ty != PackageType::Ambush
                                    || self.meeting(actor, d).is_some_and(|m| m.marker == target)
                            })
                        {
                            self.set_ai_phase(actor, Some(super::AiPhase::Travelling));
                            self.continue_from_portal(actor, from.cell, target, goal);
                        }
                    }
                }
                RemoteTarget::Wander { base, goal } => {
                    if self.departure_wander(actor, req.package) == Some((base, goal))
                        && self.check_package(actor, req.package) == PackageCheck::Valid
                        && !self.package_has_done_state(req.package)
                    {
                        self.set_ai_phase_quiet(actor, Some(super::AiPhase::There));
                        self.package_goal_met(actor);
                    }
                }
            }
            return;
        }
        if multihop_companion {
            let (prev_slot, prev_yaw_bits) = self
                .oblivion_scripts
                .companion_arrivals
                .get(&actor)
                .map_or((0, 0), |a| (a.slot, a.yaw_bits));
            let Ok(result) = self.default_activation(actor, door, true) else {
                return;
            };
            if result["result"] == "teleported"
                && result["to_door"] == peer.to_string()
                && self.travel_pose(actor) == Some(end)
            {
                if let Some(e) = self.extra.get_mut(&actor).filter(|e| {
                    e.current_package == Some(req.package)
                        && e.package_activation_gen == req.generation
                        && !e.package_invalidated
                        && !e.package_goal_met
                }) {
                    e.package_relocated = relocated;
                    self.set_ai_phase(actor, Some(super::AiPhase::Travelling));
                    if let Some(player) = self.loaded_pose(FormId::PLAYER_REF) {
                        self.advance_companion_hop(
                            actor,
                            req.package,
                            req.generation,
                            from.cell,
                            end,
                            player,
                            Vec::new(),
                            prev_slot,
                            prev_yaw_bits,
                        );
                    }
                }
            }
            return;
        }
        if let Some(target) = loaded_multihop_target {
            let Ok(result) = self.default_activation(actor, door, true) else {
                return;
            };
            if result["result"] != "teleported"
                || result["to_door"] != peer.to_string()
                || self.travel_pose(actor) != Some(end)
                || !self.extra.get(&actor).is_some_and(|e| {
                    e.current_package == Some(req.package)
                        && e.package_activation_gen == req.generation
                        && !e.package_invalidated
                        && !e.package_goal_met
                        && e.low_trip.is_none()
                })
            {
                return;
            }
            self.extra.get_mut(&actor).unwrap().package_relocated = relocated;
            if self.check_package(actor, req.package) == PackageCheck::Valid {
                if let Some(goal) = self
                    .loaded_goal(actor, Destination::Reference(target))
                    .filter(|g| g.cell == dest_cell)
                {
                    let still_valid = self.package_def(&req.package).is_some_and(|d| {
                        d.ty != PackageType::Ambush
                            || self.meeting(actor, d).is_some_and(|m| m.marker == target)
                    });
                    if still_valid {
                        self.set_ai_phase(actor, Some(super::AiPhase::Travelling));
                        self.continue_from_portal(actor, from.cell, target, goal);
                    }
                }
            }
            return;
        }
        if self.default_activation(actor, door, true).is_ok()
            && self.loaded_pose(actor) == Some(end)
        {
            // An AI stride is not a script MoveTo releasing Must Complete.
            if let Some(e) = self.extra.get_mut(&actor).filter(|e| {
                e.current_package == Some(req.package) && e.package_activation_gen == req.generation
            }) {
                e.package_relocated = relocated;
                self.set_ai_phase(actor, Some(super::AiPhase::Travelling));
            }
        }
    }
}
