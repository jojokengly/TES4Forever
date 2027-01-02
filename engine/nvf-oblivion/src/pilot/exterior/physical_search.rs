//! Bounded, incremental physical-approach planner for exterior activators and
//! chairs (`ACTI` / `FURN`), mirroring `DoorSearch`'s per-frame work budgets so
//! non-door surface approaches never stall the main thread or restart face
//! probes on every pending `ExteriorTravel` frame [design].
use super::super::*;
use crate::navmesh::bridge::DoorBakes;
use nvf_play::phys::PhysState;

fn loaded_space(phys: &PhysState, space: Space) -> bool {
    use nvf_play::phys::cells::Space as Loaded;
    match space {
        Space::World(id) => phys.space == Loaded::Exterior && phys.worldspace == id,
        Space::Interior(id) => phys.space == Loaded::Interior(id),
    }
}

#[derive(Default)]
struct Faces {
    turn: usize,
    stands: Vec<Place>,
    next: usize,
    attempts: usize,
}

#[derive(PartialEq)]
struct PhysicalKey {
    from: Place,
    goal: Place,
    route_goal: Place,
    id: FormId,
    strict: bool,
    bounds: Option<([f32; 3], [f32; 3])>,
    body: fnv_phys::CharacterParams,
    eye: [f32; 3],
    shoulder: Option<([f32; 3], [f32; 2])>,
    collision: (u64, u64),
    refs: (u64, u64),
    cells: Vec<nvf_play::phys::cells::PhysCell>,
    water: Option<nvf_play::radiation::WaterPolicy>,
    levels: Vec<(fnv_phys::WaterArea, f32)>,
    volumes: Vec<fnv_phys::PlacedWater>,
    policy: regional::Policy,
    params: fnv_nav::PathParams,
    open: Vec<u32>,
    owner: Option<u32>,
    passable: Vec<(u32, bool)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Faces,
    Exterior,
}

enum FaceStep {
    Path(fnv_nav::Path),
    Done,
    Pending(&'static str),
    ResetBakes(&'static str),
}

struct PhysicalRequest {
    key: PhysicalKey,
    faces: Faces,
    bakes: DoorBakes,
    phase: Phase,
    frames: u16,
    retry: Option<RouteFailure>,
}

/// Request-local incremental search state for non-door physical targets
/// (`ACTI` activators and `FURN` seats) in `Hybrid` mode.
///
/// Mirrors `DoorSearch`'s per-frame caps: at most 4 angular turns, 6 surface
/// sight checks, 1 route attempt, 512 incremental `SurfaceBake` columns, 2
/// climb trials, and 1 tiled navmesh bake per frame. Once local face attempts
/// complete without a direct path, transitions once to `Phase::Exterior` and
/// resumes `ExteriorTravel` without ever restarting face probes while the key
/// remains valid [design].
#[derive(Default)]
pub(crate) struct PhysicalApproachSearch {
    req: Option<Box<PhysicalRequest>>,
    churn_target: Option<(Space, FormId, [u32; 3], bool)>,
    churn_resets: u16,
    retain_exterior_on_view_change: bool,
}

impl PhysicalApproachSearch {
    pub(crate) fn retain_exterior_on_view_change(&mut self, enabled: bool) {
        self.retain_exterior_on_view_change = enabled;
    }

    pub(crate) fn reset(&mut self) {
        self.req = None;
        self.churn_target = None;
        self.churn_resets = 0;
    }

    pub(crate) fn has_active_request(&self) -> bool {
        self.req.is_some()
    }

    pub(crate) fn locked_retry(
        &mut self,
        f: impl FnOnce() -> Result<RouteProgress, RouteFailure>,
    ) -> Result<RouteProgress, RouteFailure> {
        let Some(req) = self.req.as_mut() else {
            return f();
        };
        crate::navmesh::door_frame(|| crate::navmesh::bridge::with_bakes(&mut req.bakes, f))
    }

    pub(crate) fn retry_pending(&mut self, original: RouteFailure) {
        if let Some(req) = &mut self.req {
            req.retry = Some(original);
        }
    }

    #[cfg(test)]
    pub(crate) fn cursor(&self) -> Option<(usize, usize, usize, u16)> {
        self.req
            .as_ref()
            .map(|r| (r.faces.turn, r.faces.next, r.faces.attempts, r.frames))
    }

    #[cfg(test)]
    pub(crate) fn in_exterior_phase(&self) -> bool {
        self.req
            .as_ref()
            .is_some_and(|r| r.phase == Phase::Exterior)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn advance(
        &mut self,
        travel: &mut ExteriorTravel,
        queue: &mut PlannedPortalQueue,
        grid: &fnv_nav::pathgrid::PathGrids,
        nav: &fnv_nav::NavGraph,
        phys: &mut PhysState,
        params: &fnv_nav::PathParams,
        from: Place,
        goal: Place,
        route_goal: Place,
        id: FormId,
        strict: bool,
        skip_faces: bool,
        eye: [f32; 3],
        cross: Option<&nvf_play::control::Crosshair>,
        open: &[u32],
        fallback: impl FnOnce(
            &mut ExteriorTravel,
            &mut PlannedPortalQueue,
            &mut PhysState,
        ) -> Result<RouteProgress, RouteFailure>,
    ) -> (Result<RouteProgress, RouteFailure>, bool) {
        let Some(body) = phys.player.as_ref().map(|p| p.params) else {
            let had_req = self.req.is_some();
            self.reset();
            if had_req {
                travel.clear();
            }
            return (
                Err(RouteFailure::NoValidApproach {
                    which: "missing player",
                    at: from.pos,
                }),
                false,
            );
        };
        let key_params = super::exterior_policy_params(params);
        let mut key = PhysicalKey {
            from,
            goal,
            route_goal,
            id,
            strict,
            body,
            eye,
            shoulder: cross.map(|c| (c.pivot, c.shoulder)),
            bounds: phys.world.ref_collision_box(id.0),
            collision: phys.collision_rev(),
            refs: (phys.refs_built, phys.ref_cell_or_created_rev()),
            cells: phys.cells.keys().copied().collect(),
            passable: phys
                .doors
                .iter()
                .map(|(&door_id, d)| (door_id, crate::navmesh::posed_door_is_passable(d)))
                .collect(),
            water: phys.route_water,
            levels: phys.world.water().collect(),
            volumes: phys.world.placed_water().copied().collect(),
            policy: regional::Policy::new(grid, nav, &key_params, phys.travel_serial, &[], body),
            params: key_params,
            open: open.to_vec(),
            owner: grid.subspace_at(from),
        };
        if let Some(req) = self.req.as_ref().filter(|r| {
            self.retain_exterior_on_view_change && r.phase == Phase::Exterior
        }) {
            key.eye = req.key.eye;
            key.shoulder = req.key.shoulder;
        }
        let target_id = (from.space, id, goal.pos.map(f32::to_bits), strict);
        let same_target = self.churn_target == Some(target_id);
        if !same_target {
            self.churn_target = Some(target_id);
            self.churn_resets = 0;
        }
        if self.req.as_ref().is_none_or(|r| r.key != key) {
            if self.req.is_some() {
                travel.clear();
                if same_target {
                    self.churn_resets = self.churn_resets.saturating_add(1);
                }
            }
            let phase = if self.churn_resets >= 12 {
                Phase::Exterior
            } else {
                Phase::Faces
            };
            self.req = Some(Box::new(PhysicalRequest {
                key,
                faces: Faces::default(),
                bakes: default(),
                phase,
                frames: 0,
                retry: None,
            }));
        }
        let req = self.req.as_mut().expect("initialized physical request");
        req.frames = req.frames.saturating_add(1);
        if req.frames > 1800 {
            self.req = None;
            return (
                Err(RouteFailure::NoValidApproach {
                    which: "physical planning budget",
                    at: goal.pos,
                }),
                false,
            );
        }
        if let Some(original) = req.retry.take() {
            return (Err(original), false);
        }
        if req.phase != Phase::Exterior
            && (skip_faces
                || queue.next_step().is_some()
                || queue.waiting_link().is_some()
                || queue.pending_dive().is_some())
        {
            req.phase = Phase::Exterior;
            req.bakes = default();
        }
        let mut phase = req.phase;
        let start_turn = req.faces.turn;
        let start_next = req.faces.next;
        let start_attempts = req.faces.attempts;
        let result = crate::navmesh::door_frame(|| {
            if phase == Phase::Faces {
                let face_res = crate::navmesh::bridge::with_bakes(&mut req.bakes, || {
                    crate::navmesh::with_shared_nav_cache(|cache| {
                        face_step(
                            &mut req.faces,
                            phys,
                            grid,
                            nav,
                            params,
                            from,
                            goal,
                            id,
                            eye,
                            cross,
                            cache,
                            strict,
                        )
                    })
                });
                match face_res {
                    FaceStep::Path(path) => {
                        queue.clear();
                        return Ok(RouteProgress::Complete(path));
                    }
                    FaceStep::Done => {
                        req.phase = Phase::Exterior;
                        req.bakes = default();
                        let (c, cl, t) = crate::navmesh::door_work();
                        let zero_work = req.faces.turn == start_turn
                            && req.faces.next == start_next
                            && req.faces.attempts == start_attempts
                            && c == 0
                            && cl == 0
                            && t == 0;
                        if !zero_work {
                            return Err(RouteFailure::Pending("physical exterior"));
                        }
                        phase = Phase::Exterior;
                    }
                    FaceStep::Pending(reason) => return Err(RouteFailure::Pending(reason)),
                    FaceStep::ResetBakes(reason) => {
                        req.bakes = default();
                        return Err(RouteFailure::Pending(reason));
                    }
                }
            }
            crate::navmesh::bridge::with_bakes(&mut req.bakes, || fallback(travel, queue, phys))
        });
        let local = phase == Phase::Faces;
        if phase == Phase::Exterior
            && matches!(
                result,
                Err(RouteFailure::Blocked { .. } | RouteFailure::NoTransition { .. })
            )
        {
            req.retry = result.err();
            req.bakes = default();
            return (Err(RouteFailure::Pending("physical access retry")), false);
        }
        if !matches!(result, Err(RouteFailure::Pending(_))) {
            self.reset();
        }
        (result, local)
    }
}

#[allow(clippy::too_many_arguments)]
fn face_step(
    cursor: &mut Faces,
    phys: &mut PhysState,
    grid: &fnv_nav::pathgrid::PathGrids,
    nav: &fnv_nav::NavGraph,
    params: &fnv_nav::PathParams,
    from: Place,
    goal: Place,
    id: FormId,
    eye: [f32; 3],
    cross: Option<&nvf_play::control::Crosshair>,
    cache: &mut crate::navmesh::OblivionRuntimeNavCache,
    strict: bool,
) -> FaceStep {
    use nvf_play::activate::pick::REACH;
    if from.space != goal.space
        || (!strict && !matches!(from.space, Space::World(_)))
        || !loaded_space(phys, from.space)
        || (matches!(from.space, Space::World(_))
            && separation(from, goal) > crate::navmesh::MAX_RUNTIME_EXTERIOR_RANGE)
        || !phys.ready_at(from.pos)
        || !phys.ready_at(goal.pos)
        || !grid.same_subspace_places(from, goal)
    {
        return FaceStep::Done;
    }
    let Some(body) = phys.player.as_ref().map(|c| c.params) else {
        return FaceStep::Done;
    };
    let Some((lo, hi)) = phys.world.ref_collision_box(id.0) else {
        return FaceStep::Done;
    };
    let (lo, hi) = (Vec3::from(lo), Vec3::from(hi));
    let center = (lo + hi) * 0.5;
    let half = (hi - lo).truncate() * 0.5;
    let towards = (Vec3::from(from.pos) - center)
        .truncate()
        .normalize_or(Vec2::X);
    let stands = &mut cursor.stands;
    let stop = (cursor.turn + 4).min(24);
    let min_floor_nz = body.max_slope_deg.to_radians().cos();
    let probe_stand = |phys: &mut PhysState, xy: Vec2, start_z: f32, down: f32| -> Option<Place> {
        let top = xy.extend(start_z).to_array();
        if !phys.ready_at(top) {
            return None;
        }
        let floor = crate::locomotion::ground_feet(phys, top, 0., down, [0.; 2], &[])?;
        if matches!(floor.owner, fnv_phys::Owner::Ref { form_id, .. } if form_id == id.0)
            || floor.normal[2] < min_floor_nz
        {
            return None;
        }
        let pos = supported(phys, floor.point, body.stair_step_height, body.skin + 2.)?;
        let stand = Place { pos, ..from };
        (grid.segment_respects_subspaces_places(stand, goal)
            && crate::steering::landing_clear(phys, pos, body.radius, body.height, &[]))
        .then_some(stand)
    };
    for turn in cursor.turn..stop {
        let normal = Vec2::from_angle(turn as f32 * std::f32::consts::TAU / 24.).rotate(towards);
        let extent = (half / normal.abs().max(Vec2::splat(0.001))).min_element();
        for gap in [
            REACH * 0.65,
            body.radius * 2.,
            body.radius,
            0.,
            -extent * 0.25,
        ] {
            let xy = center.truncate() + normal * (extent + gap);
            let top_stand = probe_stand(
                phys,
                xy,
                hi.z + body.height,
                hi.z - lo.z + body.height * 2. + REACH,
            );
            if let Some(stand) = top_stand {
                stands.push(stand);
            }
            let low_start = from.pos[2] + body.height;
            if hi.z > low_start && top_stand.is_none_or(|s| s.pos[2] > low_start) {
                let low_down = (from.pos[2] - lo.z).max(0.) + body.height * 2. + REACH;
                if let Some(stand) = probe_stand(phys, xy, low_start, low_down)
                    .filter(|stand| top_stand.is_none_or(|top| (stand.pos[2] - top.pos[2]).abs() > 1.))
                {
                    stands.push(stand);
                }
            }
        }
    }
    if cursor.turn < 24 {
        cursor.turn = stop;
        if stop < 24 {
            return FaceStep::Pending("physical footprint");
        }
        stands.sort_by(|a, b| separation(from, *a).total_cmp(&separation(from, *b)));
        let mut seen = std::collections::HashSet::new();
        stands.retain(|at| seen.insert(at.pos.map(f32::to_bits)));
        return FaceStep::Pending("physical faces");
    }
    let mut probes = 0;
    let mut routes = 0;
    while cursor.next < stands.len() && cursor.attempts < 12 {
        if probes == 6 || routes != 0 {
            return FaceStep::ResetBakes("physical face budget");
        }
        let stand = stands[cursor.next];
        cursor.next += 1;
        probes += 1;
        let shift = Vec3::from(stand.pos) - Vec3::from(from.pos);
        let view = cross.copied().map(|mut c| {
            c.pivot = (Vec3::from(c.pivot) + shift).into();
            c
        });
        let proposed = (Vec3::from(eye) + shift + Vec3::Z * body.skin).to_array();
        if !has_surface(phys, id, proposed, view.as_ref()) {
            continue;
        }
        let back = -shift.truncate().normalize_or_zero().extend(0.) * 8.;
        let early = view.map(|mut v| {
            v.pivot = (Vec3::from(v.pivot) + back).into();
            v
        });
        if !has_surface(
            phys,
            id,
            (Vec3::from(proposed) + back).into(),
            early.as_ref(),
        ) {
            continue;
        }

        routes += 1;
        cursor.attempts += 1;
        if !strict {
            if let Some(path) = crate::navmesh::bridge::approach_descent(phys, grid, from, stand)
                .filter(|path| !crosses_refusal(phys, &path.legs[0].points, &params.refused_doors))
            {
                return FaceStep::Path(path);
            }
        }
        let queries = cache.total_queries;
        let path = match route_for_mode(
            crate::nav::OblivionNavMode::Hybrid,
            grid,
            from,
            stand,
            params,
            nav,
            phys,
            Some(&mut *cache),
            &[],
        ) {
            Ok((path, _)) => path,
            Err(RouteFailure::Pending(reason)) => {
                cursor.next -= 1;
                cursor.attempts -= 1;
                return FaceStep::Pending(reason);
            }
            Err(_) if crate::navmesh::bridge::deferred() => {
                cursor.next -= 1;
                cursor.attempts -= 1;
                return FaceStep::Pending("physical surface work");
            }
            Err(e) if e.walk_miss() && cache.total_queries == queries => {
                use crate::navmesh::terrain::{probe_at, Probe};
                match probe_at(cache, phys, grid, from, stand.pos, params, body) {
                    Probe::Walk(path) => path,
                    Probe::Pending => {
                        cursor.next -= 1;
                        cursor.attempts -= 1;
                        return FaceStep::Pending("physical tile");
                    }
                    _ => continue,
                }
            }
            Err(_) => continue,
        };
        if strict
            && (!routing::admitted(phys, &path, params)
                || !path.legs.iter().all(|leg| {
                    leg.space == from.space
                        && leg.door.is_none()
                        && leg.points.windows(2).all(|w| {
                            grid.segment_respects_subspaces_places(
                                Place { pos: w[0], ..from },
                                Place { pos: w[1], ..from },
                            ) && (crate::steering::los_walkable_clear(phys, w[0], w[1], &[])
                                || walk_clearance(phys, w[0], w[1], &[]))
                        })
                }))
        {
            continue;
        }
        if path.legs.len() == 1
            && path.end() == Some(stand.pos)
            && path.legs[0]
                .points
                .windows(2)
                .next_back()
                .is_some_and(|pair| {
                    let (a, b) = (pair[0], pair[1]);
                    let subs = grid.subspaces_in(from.space);
                    fnv_nav::pathgrid::PathGrids::segment_respects_subspaces(subs, a, b)
                        && (crate::steering::capsule_corridor_clear(
                            phys,
                            a,
                            b,
                            body.radius,
                            body.height,
                            &[],
                        ) || crate::navmesh::ramp_profile(
                            phys,
                            a,
                            b,
                            (body.radius, body.height),
                            &[],
                            subs,
                            64,
                        )
                        .is_some())
                })
        {
            return FaceStep::Path(path);
        }
    }
    FaceStep::Done
}
