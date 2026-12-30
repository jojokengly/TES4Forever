//! Hybrid exterior only. Work and permissions are local to one live actor.
//! Nothing in this scheduler is save state or moves an actor.
use super::*;
use crate::{
    navmesh::{terrain::Reader, with_shared_nav_cache, MAX_RUNTIME_EXTERIOR_RANGE},
    pilot::{
        exterior::{ExteriorTravel, Guidance},
        regional::Regional,
        PlannedPortalQueue, RouteFailure, RouteProgress, Traversal,
    },
};
use fnv_nav::{NavGraph, PathGrids, PathParams, Place, Space};
use nvf_play::phys::PhysState;
use std::collections::VecDeque;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Task {
    Portal(FormId),
    Walk(FormId),
}
impl Task {
    fn actor(self) -> FormId {
        match self {
            Self::Portal(id) | Self::Walk(id) => id,
        }
    }
}

#[derive(Default)]
struct Work {
    land: ExteriorTravel,
    regional: Regional,
    selected: Option<FormId>,
    attempts: u16,
    sampled: usize,
    goal: Option<Place>,
}

#[derive(PartialEq, Clone, Copy)]
struct Intent {
    package: Option<FormId>,
    role: Option<OblivionPackageType>,
    target: Option<FormId>,
    cell: Option<u32>,
    leader: Option<FormId>,
    body: [u32; 2],
    falls: bool,
}

#[derive(Default)]
pub struct Fleet {
    epoch: Option<(u64, Space, u64, u64)>,
    data: Option<Reader<'static>>,
    queue: VecDeque<Task>,
    queued: BTreeSet<Task>,
    seen: BTreeSet<Task>,
    active: BTreeMap<Task, Work>,
    intents: BTreeMap<FormId, Intent>,
    flights: BTreeMap<FormId, (Traversal, Place)>,
    turn: Option<Task>,
    frame: Option<u32>,
    waiting_since: BTreeMap<Task, u32>,
    pub grants: u64,
    pub max_wait_frames: u32,
    deadline: Option<std::time::Instant>,
}

// Clones (including restored AI snapshots) cannot inherit a reservation or proof.
impl Clone for Fleet {
    fn clone(&self) -> Self {
        Self::default()
    }
}
impl std::fmt::Debug for Fleet {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Fleet")
            .field("queued", &self.queue.len())
            .finish()
    }
}

fn body(phys: &PhysState, id: FormId) -> fnv_phys::CharacterParams {
    let mut b = nvf_play::phys::npc_params(phys.actor_heights.get(&id.0).copied());
    b.radius = phys
        .actor_block_radii
        .get(&id.0)
        .copied()
        .unwrap_or(b.radius);
    b.height = b.height.max(2. * b.radius);
    b
}

impl Fleet {
    pub fn enabled(&self) -> bool {
        self.epoch.is_some()
    }
    pub(super) fn rotate(&mut self, frame: u32) {
        if self.frame == Some(frame) {
            return;
        }
        self.frame = Some(frame);
        self.queue.retain(|k| self.seen.contains(k));
        self.waiting_since.retain(|k, _| self.seen.contains(k));
        self.queued.retain(|k| self.seen.contains(k));
        self.active.retain(|k, _| self.seen.contains(k));
        self.seen.clear();
        // Give a nearby companion an occasional early turn while reserving
        // the other three frames in four for the oldest waiting task.
        let priority = (frame & 3 == 0)
            .then(|| {
                self.queue.iter().position(|k| {
                    self.intents
                        .get(&k.actor())
                        .is_some_and(|i| i.leader.is_some())
                })
            })
            .flatten();
        self.turn = self.queue.remove(priority.unwrap_or(0));
        if let Some(task) = self.turn {
            self.queued.remove(&task);
        }
        self.deadline = None;
    }

    // Admit one local proof OR one resumable macro slice per rendered frame.
    // Keep pending jobs at the tail. A full pool never evicts a live heap.
    fn grant(&mut self, k: Task) -> bool {
        if !self.seen.insert(k) {
            return false;
        }
        let frame = self.frame.unwrap_or_default();
        self.waiting_since.entry(k).or_insert(frame);
        if self.queued.insert(k) {
            self.queue.push_back(k);
        }
        if self.turn != Some(k) {
            return false;
        }
        self.turn = None;
        self.grants = self.grants.saturating_add(1);
        let since = self.waiting_since.insert(k, frame).unwrap_or(frame);
        self.max_wait_frames = self.max_wait_frames.max(frame.wrapping_sub(since));
        self.deadline = Some(std::time::Instant::now() + std::time::Duration::from_millis(2));
        true
    }

    fn work(&mut self, k: Task) -> Option<&mut Work> {
        if self.active.len() >= 4 && !self.active.contains_key(&k) {
            return None;
        }
        let w = self.active.entry(k).or_default();
        w.attempts += 1;
        Some(w)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn begin(
        &mut self,
        frame: u32,
        epoch: u64,
        space: Space,
        grid: &PathGrids,
        lo: &'static fnv_esm::LoadOrder<'static>,
        schema: &'static fnv_esm::Schema,
        index: &'static fnv_world::WorldIndex,
        npcs: &mut BTreeMap<FormId, OblivionNpcAiState>,
        phys: &PhysState,
    ) {
        let key = (epoch, space, grid.toggle_generation(), phys.travel_serial);
        if self.epoch != Some(key) {
            *self = Self {
                epoch: Some(key),
                data: Some(Reader { lo, schema, index, water: None }),
                ..Default::default()
            };
        }
        self.rotate(frame);
        self.intents.retain(|id, _| npcs.contains_key(id));
        self.flights.retain(|id, _| npcs.contains_key(id));
        for (&id, n) in npcs {
            let b = body(phys, id);
            let intent = Intent {
                package: n.authoritative_package_id,
                role: n.current_package,
                target: n.package_target_ref,
                cell: n.package_target_cell,
                leader: n.guided_by.map(|g| g.0).or(n.escort_target),
                body: [b.radius.to_bits(), b.height.to_bits()],
                falls: n.allow_falls,
            };
            if self.intents.insert(id, intent) != Some(intent)
                || n.is_dead
                || n.unconscious_timer > 0.
                || n.combat_route_active
                || n.space != Some(space)
            {
                self.active.retain(|k, _| k.actor() != id);
                self.flights.remove(&id);
                if n.last_route_source == "hybrid_frontier" {
                    n.path_waypoints.clear();
                    n.waypoint_idx = 0;
                }
            }
            if n.path_waypoints.is_empty() {
                if let Some((tr, goal)) = self.flights.get_mut(&id) {
                    if tr.intermediate() {
                        tr.acknowledge(
                            Place { space, pos: n.pos },
                            *goal,
                            &PlannedPortalQueue::default(),
                            None,
                        );
                    }
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn portal(
        &mut self,
        doors: &mut ActorDoorFrame<'_, '_>,
        n: &mut OblivionNpcAiState,
        portals: &[AccessiblePortal],
        grid: &PathGrids,
        exclude: &[u32],
    ) {
        let game = doors.game;
        let space = doors.space;
        let id = n.form_id;
        let Some(target) = n.package_target_cell else {
            doors.clear_package_portal(n);
            return;
        };
        let dest = cell_space(game, target);
        let k = Task::Portal(id);
        if dest == space || game.cant_open_doors(id) || !game.present(id) || game.waits(id) {
            doors.clear_package_portal(n);
            return;
        }
        // Do not poll or invalidate an in-flight remote approach while its
        // feet are still outside the departure cell.
        let refused = game.refused_doors(id);
        let allow = |door: FormId, s: Space| {
            !refused.contains(&door.0)
                && !n.refused_doors.contains(&door)
                && !reverse_for_same_goal(n, door)
                && accessible_exit(game, id, door, s).is_some()
        };
        if let Some(old) = n.cross_cell_door_ref {
            if let Some(&edge) = portals.iter().find(|p| {
                p.door_ref == old
                    && allow(old, space)
                    && Some(p.from_pos) == n.cross_cell_door_pos
                    && Some((p.dest_cell, p.to_pos)) == n.cross_cell_dest
            }) {
                if !n.path_waypoints.is_empty()
                    || Vec3::from(n.pos).distance(edge.from_pos.into()) <= 72.
                {
                    return;
                }
            } else {
                reset_portal_route(n);
                self.active.remove(&k);
                return;
            }
        }
        if !self.grant(k) {
            return;
        }
        let Some(w) = self.work(k) else { return };
        if w.attempts > 2048 {
            self.active.remove(&k);
            doors.clear_package_portal(n);
            return;
        }
        let from = Place { space, pos: n.pos };
        let goal = Place {
            space: dest,
            pos: n.package_target_pos.unwrap_or_default(),
        };
        let access = |a: &fnv_nav::pathgrid::PortalArc| {
            let door = FormId(a.door.door);
            allow(door, a.source.space)
                && exit_cell(game, door, a.source.space)
                    .is_some_and(|c| cell_space(game, c) == a.destination)
        };
        if w.goal.is_some_and(|p| {
            p.space != goal.space || Vec3::from(p.pos).distance(goal.pos.into()) > 96.
        }) {
            *w = Work::default();
        }
        let goal = *w.goal.get_or_insert(goal);
        if w.selected.is_none() {
            let result = w.regional.select_for(
                grid,
                &NavGraph::default(),
                from,
                goal,
                &PathParams {
                    open_locked: false,
                    water: false,
                    ..Default::default()
                },
                None,
                body(doors.phys, id),
                0,
                Some(&access),
            );
            match result {
                Err(RouteFailure::Pending(_)) => return,
                Ok(chain) => {
                    w.selected = chain.first().map(|a| FormId(a.door.door));
                    return;
                }
                Err(RouteFailure::SearchLimited { .. }) => {
                    self.active.remove(&k);
                    return;
                }
                // Moved/script-created links can be absent from the static topology.
                Err(_) => {}
            }
        }
        if let Some(door) = w.selected {
            if !allow(door, space) {
                self.active.remove(&k);
                doors.clear_package_portal(n);
                return;
            }
            if let Some(&edge) = portals.iter().find(|p| p.door_ref == door) {
                let (ok, pending) = with_shared_nav_cache(|cache| {
                    let mut guard = cache.scoped_frame_bake_budget(0.);
                    let ok = portal_approach_locally_reachable(
                        doors.phys,
                        Some(grid),
                        Some(&mut guard),
                        space,
                        id,
                        n.pos,
                        edge,
                        exclude,
                        true,
                    );
                    (ok, guard.last_query_bake_deferred())
                });
                if pending {
                    return;
                }
                if !ok {
                    w.selected = None;
                    if !w.regional.reject(door.0, grid) {
                        self.active.remove(&k);
                    }
                    doors.clear_package_portal(n);
                    return;
                }
                apply_selected_package_portal(game, n, Some(edge));
            } else {
                // Remote departure is a walking objective only. Never queue an
                // XTEL until its loaded geometry has been checked.
                let Some(r) = game.world.placed.get(door) else {
                    return;
                };
                let pos = game.world.peek(door).map_or(r.pos, |r| r.pos);
                if Vec3::from(pos).distance(n.pos.into()) <= 72. {
                    self.active.remove(&k);
                    doors.clear_package_portal(n);
                    return;
                }
                n.cross_cell_door_pos = Some(pos);
                n.cross_cell_dest = None;
                n.cross_cell_door_ref = None;
                n.target_in_current_world = false;
            }
        } else {
            let candidates: Vec<_> = portals
                .iter()
                .copied()
                .filter(|e| allow(e.door_ref, space))
                .collect();
            with_shared_nav_cache(|cache| {
                let mut guard = cache.scoped_frame_bake_budget(0.);
                doors.select_package_portal_with_grids(
                    n,
                    &candidates,
                    Some(grid),
                    exclude,
                    Some(&mut guard),
                );
            });
        }
        self.active.remove(&k);
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn plan(
        &mut self,
        id: FormId,
        grid: Option<&PathGrid>,
        wg: &PathGrids,
        space: Space,
        from: [f32; 3],
        to: [f32; 3],
        phys: &mut PhysState,
        exclude: &[u32],
        blocked: &[([f32; 3], [f32; 3], f32)],
        portals: &[AccessiblePortal],
        falls: bool,
        r: f32,
        h: f32,
        subs: &[fnv_nav::pathgrid::SubSpaceVolume],
    ) -> (Option<PortalRoute>, &'static str, [f32; 3], bool) {
        let k = Task::Walk(id);
        let pending = (None, "hybrid_deferred", to, true);
        if !self.grant(k) {
            return (None, "hybrid_hold", to, true);
        }
        let start = Place { space, pos: from };
        let goal = Place { space, pos: to };
        if self.flights.get(&id).is_some_and(|(tr, old)| {
            tr.retries() >= 4
                && old.space == space
                && Vec3::from(old.pos).distance(to.into()) <= 96.
        }) {
            self.flights.remove(&id);
            self.active.remove(&k);
            return (None, "hybrid_stalled", to, false);
        }
        let data = self.data;
        let deadline = self.deadline;
        let b = body(phys, id);
        if let Some(reader) =
            data.filter(|_| Vec3::from(from).distance(to.into()) > MAX_RUNTIME_EXTERIOR_RANGE)
        {
            let Some(w) = self.work(k) else {
                return pending;
            };
            // Chase a moving target with hysteresis. Never restart a
            // partially baked prefix for centimeter-scale animation noise.
            let goal = match w.goal {
                Some(old)
                    if old.space == space && Vec3::from(old.pos).distance(to.into()) <= 96. =>
                {
                    old
                }
                _ => {
                    w.goal = Some(goal);
                    goal
                }
            };
            let mut decodes = 1;
            let sampled = &mut w.sampled;
            let result = w.land.advance_for(
                start,
                goal,
                wg,
                &NavGraph::default(),
                &PathParams {
                    open_locked: false,
                    water: false,
                    max_expanded: 6000,
                    ..Default::default()
                },
                phys,
                None,
                Some(b),
                |heights, world, node| {
                    if *sampled >= 16384 || deadline.is_some_and(|t| std::time::Instant::now() >= t)
                    {
                        return None;
                    }
                    *sampled += 1;
                    heights.sample(&reader, world, node, b.swim_depth, false, &mut decodes)
                },
            );
            match result {
                Guidance::Pending if w.attempts < 256 && w.sampled < 16384 => return pending,
                Guidance::Prefix(path) => {
                    self.active.remove(&k);
                    let end = path.end().unwrap();
                    let (tr, old) = self
                        .flights
                        .entry(id)
                        .or_insert_with(|| (Traversal::default(), goal));
                    if *old != goal {
                        tr.redirect();
                        *old = goal;
                    }
                    let path = tr.install(
                        start,
                        goal,
                        RouteProgress::Frontier {
                            path,
                            objective: Place { space, pos: end },
                            destination: goal,
                        },
                        true,
                    );
                    let points = path.legs.into_iter().next().unwrap().points;
                    return (
                        Some(PortalRoute {
                            waypoints: points,
                            exit_door: None,
                            drops: vec![],
                        }),
                        "hybrid_frontier",
                        end,
                        false,
                    );
                }
                _ => {}
            }
        }
        self.active.remove(&k);
        let (route, src, deferred) = with_shared_nav_cache(|cache| {
            let mut guard = cache.scoped_frame_bake_budget(0.);
            plan_npc_route_with_memory(
                crate::nav::OblivionNavMode::Hybrid,
                grid,
                Some(wg),
                space,
                from,
                to,
                Some(phys),
                Some(&mut guard),
                exclude,
                blocked,
                portals,
                falls,
                r,
                h,
                subs,
            )
        });
        let end = route
            .as_ref()
            .filter(|_| src == "hybrid_frontier")
            .and_then(|p| p.waypoints.last())
            .copied()
            .unwrap_or(to);
        (route, src, end, deferred)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn nav6_hold_preserves_previous_leg_and_frontier_never_appends_final_goal() {
        let mut n = OblivionNpcAiState {
            path_waypoints: vec![[5., 1., 0.]],
            ..Default::default()
        };
        let end = [300., 1., 0.];
        let remote = [8000., 1., 0.];
        apply_planned_portal_route(&mut n, None, "hybrid_hold", remote, true, 8., true);
        assert_eq!(n.path_waypoints, vec![[5., 1., 0.]]);
        apply_planned_portal_route(
            &mut n,
            Some(PortalRoute {
                waypoints: vec![end],
                exit_door: None,
                drops: vec![],
            }),
            "hybrid_frontier",
            remote,
            true,
            8.,
            true,
        );
        assert_eq!(n.path_waypoints, vec![end]);
        apply_planned_portal_route(
            &mut n,
            Some(PortalRoute {
                waypoints: vec![end],
                exit_door: None,
                drops: vec![],
            }),
            "classic_pgrd",
            remote,
            true,
            8.,
            true,
        );
        assert_eq!(n.path_waypoints, vec![end, remote]);
    }

    #[test]
    fn nav6_fair_aggregate_budget_catchup_and_despawn() {
        for count in [1, 10, 50, 100] {
            let mut fleet = Fleet::default();
            let mut grants = BTreeMap::new();
            for frame in 0..=4 * count {
                let mut served = 0;
                for _ in 0..2 {
                    fleet.rotate(frame);
                    for id in 1..=count {
                        for task in [Task::Portal(FormId(id)), Task::Walk(FormId(id))] {
                            if fleet.grant(task) {
                                served += 1;
                                *grants.entry(task).or_insert(0) += 1;
                                fleet.work(task);
                            }
                        }
                    }
                }
                assert!(
                    served <= 1
                        && fleet.active.len() <= 4
                        && fleet.queue.len() <= 2 * count as usize
                );
            }
            assert!(fleet.max_wait_frames <= count * 2);
            assert_eq!(fleet.grants, u64::from(4 * count));
            assert_eq!(grants.len(), 2 * count as usize);
            assert!(grants.values().all(|&n| n == 2));
            fleet.rotate(999);
            fleet.rotate(1000);
            assert!(fleet.queue.is_empty() && fleet.active.is_empty());
        }
    }
}
