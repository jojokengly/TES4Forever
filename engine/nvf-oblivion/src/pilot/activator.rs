use super::*;

pub fn seat_target(
    mode: crate::nav::OblivionNavMode,
    sim: &nvf_play::sim::SimState,
    game: &Game<'_>,
    id: FormId,
) -> bool {
    use fnv_game::package::furniture::{SIT, SLEEP};
    mode == crate::nav::OblivionNavMode::Hybrid
        && sim.forms.is_tes4
        && game.is_oblivion()
        && sim.base_of(id.0).is_some_and(|base| {
            sim.forms.sig(base) == Some(*b"FURN")
                && game
                    .data
                    .furniture
                    .get(&base)
                    .is_some_and(|flags| flags & (SIT | SLEEP) == SIT)
        })
}

fn loaded_space(phys: &nvf_play::phys::PhysState, space: Space) -> bool {
    use nvf_play::phys::cells::Space as Loaded;
    match space {
        Space::World(id) => phys.space == Loaded::Exterior && phys.worldspace == id,
        Space::Interior(id) => phys.space == Loaded::Interior(id),
    }
}

/// Only a raised exterior leaf with a reciprocal landing needs a separate
/// terminal stance. A one-way door keeps its ordinary activation contract.
pub fn door_hint(
    mode: crate::nav::OblivionNavMode,
    world: &fnv_sim::World<'_>,
    space: Space,
    id: FormId,
) -> Result<Option<[f32; 3]>, &'static str> {
    if mode != crate::nav::OblivionNavMode::Hybrid || !world.forms.is_tes4 {
        return Ok(None);
    }
    let Space::World(w) = space else {
        return Ok(None);
    };
    let Some(r) = world.placed.get(id) else {
        return Ok(None);
    };
    let Some(exit) = r.teleport else {
        return Ok(None);
    };
    if world.forms.sig(r.base) != Some(*b"DOOR")
        || r.cell.and_then(|c| world.placed.world_of(c)) != Some(FormId(w))
    {
        return Ok(None);
    }
    let peer = world
        .placed
        .get(exit.door)
        .ok_or("missing load door peer")?;
    let Some(back) = peer.teleport.filter(|t| t.door == id) else {
        return Ok(None);
    };
    if r.pos[2] - back.pos[2] <= fnv_phys::CharacterParams::default().stair_step_height {
        return Ok(None);
    }
    if world.forms.sig(peer.base) != Some(*b"DOOR")
        || !world.present(id)
        || !world.present(exit.door)
        || world
            .peek(id)
            .is_some_and(|s| s.cell != r.cell || s.pos != r.pos)
        || world
            .peek(exit.door)
            .is_some_and(|s| s.cell != peer.cell || s.pos != peer.pos)
    {
        return Err("unavailable or relocated load door");
    }
    Ok(Some(back.pos))
}

/// Final surface use must not consume a queued transfer, a dive or a link.
/// A surface prefix is eligible only on the tick that the follower
/// acknowledges it, with a separate live interaction proof.
pub fn surface_handoff(queue: &PlannedPortalQueue, acknowledged: bool, visible: bool) -> bool {
    visible
        && queue.next_step().is_none()
        && queue.waiting_link().is_none()
        && queue.pending_dive().is_none()
        && (acknowledged || queue.surface_frontier().is_none())
}

/// A fresh interaction witness, including immediately after a road stop.
/// The final input still needs the live picker.
#[allow(clippy::too_many_arguments)]
pub fn surface_stance(
    phys: &mut nvf_play::phys::PhysState,
    grid: &fnv_nav::PathGrids,
    here: Place,
    goal: Place,
    id: FormId,
    eye: [f32; 3],
    cross: Option<&nvf_play::control::Crosshair>,
    door: bool,
) -> bool {
    surface_stance_inner(phys, grid, here, goal, id, eye, cross, door, false, |_| true)
}

#[allow(clippy::too_many_arguments)]
fn surface_stance_inner(
    phys: &mut nvf_play::phys::PhysState,
    grid: &fnv_nav::PathGrids,
    here: Place,
    goal: Place,
    id: FormId,
    eye: [f32; 3],
    cross: Option<&nvf_play::control::Crosshair>,
    door: bool,
    allow_door_behind: bool,
    is_interactive: impl Fn(u32) -> bool,
) -> bool {
    if here.space != goal.space
        || !loaded_space(phys, here.space)
        || !phys.ready_at(here.pos)
        || !phys.ready_at(goal.pos)
        || !grid.same_subspace_places(here, goal)
        || !grid.segment_respects_subspaces_places(here, goal)
    {
        return false;
    }
    let Some(body) = phys
        .player
        .as_ref()
        .filter(|c| c.grounded)
        .map(|c| c.params)
    else {
        return false;
    };
    // On a tread edge the capsule rests on the next riser while the
    // centre ray still sees the lower tread. Only accept that split
    // contact if the swept capsule independently agrees with live feet.
    let (floor, down) = match supported(phys, here.pos, 12., 12.) {
        Some(floor) => (floor, 12.),
        None if door && matches!(here.space, Space::World(_)) => {
            let Some(tread) = supported(phys, here.pos, 12., body.step_height) else {
                return false;
            };
            if (tread[2] - here.pos[2]).abs() > body.skin + 1. {
                return false;
            }
            (tread, body.step_height)
        }
        None => return false,
    };
    // The rounded foot may rest on the next riser. For a doorway,
    // verify the center tread and step-lifted headroom as portals do.
    let clear = if door {
        let filter = player_filter(phys);
        phys.ray(
            [here.pos[0], here.pos[1], here.pos[2] + 12.],
            [0., 0., -1.],
            12. + down,
            filter,
        )
        .is_some_and(|hit| {
            crate::steering::portal_landing_clear(
                phys,
                hit.point,
                body.radius,
                body.height,
                body.stair_step_height,
                &[],
            )
        })
    } else {
        crate::steering::landing_clear(phys, floor, body.radius, body.height, &[])
    };
    clear && has_surface_with_mode(phys, id, eye, cross, allow_door_behind, is_interactive)
}

/// The reference transform is a scripting origin. Find feet on the loaded
/// floor beside its actual collision and keep the pick separate from the walk.
#[allow(clippy::too_many_arguments)]
pub fn activator_path(
    phys: &mut nvf_play::phys::PhysState,
    grid: &fnv_nav::pathgrid::PathGrids,
    nav: &fnv_nav::NavGraph,
    params: &fnv_nav::PathParams,
    from: Place,
    goal: Place,
    id: FormId,
    eye: [f32; 3],
    cross: Option<&nvf_play::control::Crosshair>,
    cache: &mut crate::navmesh::OblivionRuntimeNavCache,
) -> Option<fnv_nav::Path> {
    physical_path(
        phys, grid, nav, params, from, goal, id, eye, cross, cache, false, None,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn seat_path(
    phys: &mut nvf_play::phys::PhysState,
    grid: &fnv_nav::pathgrid::PathGrids,
    nav: &fnv_nav::NavGraph,
    params: &fnv_nav::PathParams,
    from: Place,
    goal: Place,
    id: FormId,
    eye: [f32; 3],
    cross: Option<&nvf_play::control::Crosshair>,
    cache: &mut crate::navmesh::OblivionRuntimeNavCache,
) -> Option<fnv_nav::Path> {
    physical_path(
        phys, grid, nav, params, from, goal, id, eye, cross, cache, true, None,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn physical_path(
    phys: &mut nvf_play::phys::PhysState,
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
    landing: Option<[f32; 3]>,
) -> Option<fnv_nav::Path> {
    face_step(
        &mut Faces::default(),
        false,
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
        landing,
    )
    .ok()
    .flatten()
}

#[derive(Default)]
struct Faces {
    turn: usize,
    stands: Vec<Place>,
    next: usize,
    attempts: usize,
}

#[allow(clippy::too_many_arguments)]
fn face_step(
    cursor: &mut Faces,
    bounded: bool,
    phys: &mut nvf_play::phys::PhysState,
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
    landing: Option<[f32; 3]>,
) -> Result<Option<fnv_nav::Path>, RouteFailure> {
    use nvf_play::activate::pick::REACH;
    if from.space != goal.space
        || (!strict && !matches!(from.space, Space::World(_)))
        || !loaded_space(phys, from.space)
        || separation(from, goal) > crate::navmesh::MAX_RUNTIME_EXTERIOR_RANGE
        || !phys.ready_at(from.pos)
        || !phys.ready_at(goal.pos)
        || !grid.same_subspace_places(from, goal)
    {
        return Ok(None);
    }
    let Some(body) = phys.player.as_ref().map(|c| c.params) else {
        return Ok(None);
    };
    let Some((lo, hi)) = phys.world.ref_collision_box(id.0) else {
        return Ok(None);
    };
    let (lo, hi) = (Vec3::from(lo), Vec3::from(hi));
    let center = (lo + hi) * 0.5;
    let half = (hi - lo).truncate() * 0.5;
    let towards = (Vec3::from(from.pos) - center)
        .truncate()
        .normalize_or(Vec2::X);
    let stands = &mut cursor.stands;
    if cursor.turn == 0 {
        if let Some(pos) = landing
            .filter(|&at| phys.ready_at(at))
            .and_then(|at| supported(phys, at, body.stair_step_height, body.stair_step_height))
        {
            let stand = Place { pos, ..from };
            if grid.segment_respects_subspaces_places(stand, goal)
                && crate::steering::landing_clear(phys, pos, body.radius, body.height, &[])
            {
                stands.push(stand);
            }
        }
    }
    let stop = if bounded {
        (cursor.turn + 4).min(24)
    } else {
        24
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
            let top = xy.extend(hi.z + body.height).to_array();
            if !phys.ready_at(top) {
                continue;
            }
            let Some(floor) = crate::locomotion::ground_feet(
                phys,
                top,
                0.,
                hi.z - lo.z + body.height * 2. + REACH,
                [0.; 2],
                &[],
            ) else {
                continue;
            };
            if matches!(floor.owner,fnv_phys::Owner::Ref{form_id,..} if form_id==id.0)
                || floor.normal[2] < body.max_slope_deg.to_radians().cos()
            {
                continue;
            }
            let Some(pos) = supported(phys, floor.point, body.stair_step_height, body.skin + 2.)
            else {
                continue;
            };
            let stand = Place { pos, ..from };
            if !grid.segment_respects_subspaces_places(stand, goal)
                || !crate::steering::landing_clear(phys, pos, body.radius, body.height, &[])
            {
                continue;
            }
            stands.push(stand);
        }
    }
    if cursor.turn < 24 {
        cursor.turn = stop;
        if stop < 24 {
            return Err(RouteFailure::Pending("door footprint"));
        }
        stands.sort_by(|a, b| separation(from, *a).total_cmp(&separation(from, *b)));
        if bounded {
            let mut seen = std::collections::HashSet::new();
            stands.retain(|at| seen.insert(at.pos.map(f32::to_bits)));
            return Err(RouteFailure::Pending("door faces"));
        }
    }
    let mut probes = 0;
    let mut routes = 0;
    while cursor.next < stands.len() && cursor.attempts < 12 {
        if bounded && (probes == 6 || routes != 0) {
            return Err(RouteFailure::Pending("door face budget"));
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
        // Reserve stopping tolerance by checking a second eye position
        // slightly before the endpoint. This does not increase pick range.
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
            if let Some(path) = crate::navmesh::bridge::approach_descent(phys, grid, from, stand) {
                if !crosses_refusal(phys, &path.legs[0].points, &params.refused_doors) {
                    return Ok(Some(path));
                }
            }
        }
        // Stay below the portal/frontier planner. Reborrow the same
        // cache for every face, including refusal and obstacle retries.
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
            Err(err @ RouteFailure::Pending(_)) => {
                cursor.next -= 1;
                cursor.attempts -= 1;
                return Err(err);
            }
            // A blocked graph connector may never have reached the tiled
            // solver. Use its live layer instead of a cold one-off mesh.
            Err(e) if bounded && e.walk_miss() && cache.total_queries == queries => {
                use crate::navmesh::terrain::{probe_at, Probe};
                match probe_at(cache, phys, grid, from, stand.pos, params, body) {
                    Probe::Walk(path) => path,
                    Probe::Pending => {
                        cursor.next -= 1;
                        cursor.attempts -= 1;
                        return Err(RouteFailure::Pending("door tile"));
                    }
                    _ => continue,
                }
            }
            Err(_) => continue,
        };
        // Graph shortcuts can omit a sweep for short, nearly level links.
        // A projected stand has no authored connector. Verify it independently.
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
            return Ok(Some(path));
        }
    }
    Ok(None)
}

fn surface_pick_with_mode(
    phys: &mut nvf_play::phys::PhysState,
    id: FormId,
    eye: [f32; 3],
    look: [f32; 3],
    cross: Option<&nvf_play::control::Crosshair>,
    allow_door_behind: bool,
    is_interactive: impl Fn(u32) -> bool,
) -> bool {
    use nvf_play::activate::pick::{choose, DOOR_SLACK, REACH};
    let owner = |o| match o {
        fnv_phys::Owner::Ref { form_id, .. } | fnv_phys::Owner::Actor { form_id, .. } => {
            Some(form_id)
        }
        _ => None,
    };
    let (origin, dir) = nvf_play::control::Crosshair::ray(cross, eye, look);
    let mut filter = fnv_phys::Filter::default();
    filter.exclude_layers.insert(fnv_phys::layers::TRIGGER);
    filter
        .exclude_layers
        .insert(fnv_phys::layers::INVISIBLE_WALL);
    filter.exclude.extend(phys.world.held_key());
    let Some(first) = phys.ray(origin, dir, REACH, filter.clone()) else {
        return false;
    };
    let hit = if choose(
        Some(nvf_play::activate::pick::RayHit {
            form_id: owner(first.owner),
            distance: first.distance,
        }),
        [],
        REACH,
        |r| r == id.0,
    )
    .is_some()
    {
        first
    } else if allow_door_behind {
        let probe = (first.distance + DOOR_SLACK).min(REACH);
        let hits = phys.ray_all(origin, dir, probe, filter.clone());
        let Some(behind) = nvf_play::activate::probe_door_behind(
            first.distance,
            owner(first.owner),
            hits.iter().map(|h| (h.distance, owner(h.owner))),
            |r| r == id.0,
            &is_interactive,
        ) else {
            return false;
        };
        let Some(recessed) = hits.into_iter().find(|h| {
            owner(h.owner) == Some(id.0) && (h.distance - behind.distance).abs() <= 1e-4
        }) else {
            return false;
        };
        recessed
    } else {
        return false;
    };
    let delta = Vec3::from(hit.point) - Vec3::from(eye);
    let eye_len = delta.length();
    if !eye_len.is_finite() || eye_len > REACH {
        return false;
    }
    if cross.is_none() || eye_len <= 0.001 {
        return true;
    }
    let eye_dir: [f32; 3] = (delta / eye_len).into();
    match phys.ray(eye, eye_dir, eye_len, filter.clone()) {
        None => true,
        Some(h) if owner(h.owner) == Some(id.0) => true,
        Some(h) if allow_door_behind => {
            let probe = (h.distance + DOOR_SLACK).min(REACH);
            let hits = phys.ray_all(eye, eye_dir, probe, filter);
            nvf_play::activate::probe_door_behind(
                h.distance,
                owner(h.owner),
                hits.into_iter().map(|b| (b.distance, owner(b.owner))),
                |r| r == id.0,
                &is_interactive,
            )
            .is_some_and(|behind| behind.form_id == Some(id.0) && behind.distance <= REACH)
        }
        Some(_) => false,
    }
}

/// A visual bounds hit can precede a wall. Re-pick the actual surface on
/// the live crosshair and check the distance to that surface from the eye.
pub fn activator_pick(
    phys: &mut nvf_play::phys::PhysState,
    id: FormId,
    eye: [f32; 3],
    look: [f32; 3],
    cross: Option<&nvf_play::control::Crosshair>,
) -> bool {
    surface_pick_with_mode(phys, id, eye, look, cross, false, |_| true)
}

fn has_surface_with_mode(
    phys: &mut nvf_play::phys::PhysState,
    id: FormId,
    eye: [f32; 3],
    view: Option<&nvf_play::control::Crosshair>,
    allow_door_behind: bool,
    is_interactive: impl Fn(u32) -> bool,
) -> bool {
    use nvf_play::control::Crosshair;
    let try_point = |phys: &mut nvf_play::phys::PhysState, at: [f32; 3]| -> bool {
        let d = Vec3::from(at) - Vec3::from(eye);
        let len = d.length();
        if !len.is_finite() || len < 0.01 {
            return false;
        }
        let look = (d / len).to_array();
        let proposed = view.map(|v| {
            let (yaw, pitch) = Crosshair::aim_at(view, eye, at);
            let (_, cam) =
                nvf_play::control::third_person_spot(v.pivot, yaw, pitch, v.shoulder, 150.);
            Crosshair::placed(cam, yaw, pitch, v.pivot)
        });
        surface_pick_with_mode(
            phys,
            id,
            eye,
            look,
            proposed.as_ref(),
            allow_door_behind,
            &is_interactive,
        )
    };
    if nvf_play::activate::aim::samples(phys, None, id.0, eye, view)
        .into_iter()
        .any(|at| try_point(phys, at))
    {
        return true;
    }
    if allow_door_behind {
        if let Some((lo, hi)) = phys.world.ref_collision_box(id.0) {
            let (lo, hi) = (Vec3::from(lo), Vec3::from(hi));
            let center = (lo + hi) * 0.5;
            let half = (hi - lo) * 0.45;
            for offset in [
                Vec3::ZERO,
                Vec3::Z,
                -Vec3::Z,
                Vec3::X,
                -Vec3::X,
                Vec3::Y,
                -Vec3::Y,
            ] {
                if try_point(phys, (center + half * offset).to_array()) {
                    return true;
                }
            }
        }
    }
    false
}

pub fn has_surface(
    phys: &mut nvf_play::phys::PhysState,
    id: FormId,
    eye: [f32; 3],
    view: Option<&nvf_play::control::Crosshair>,
) -> bool {
    has_surface_with_mode(phys, id, eye, view, false, |_| true)
}

/// Reach the reciprocal side of an exterior door without treating the
/// transform as feet or the approach as permission to activate. The caller
/// has already attempted the full physical stance and validated the link.
#[allow(clippy::too_many_arguments)]
pub fn door_prefix(
    queue: &mut PlannedPortalQueue,
    index: &fnv_world::WorldIndex,
    grid: &fnv_nav::PathGrids,
    nav: &fnv_nav::NavGraph,
    phys: &mut nvf_play::phys::PhysState,
    params: &fnv_nav::PathParams,
    from: Place,
    goal: Place,
    id: FormId,
    landing: [f32; 3],
    eye: [f32; 3],
    cross: Option<&nvf_play::control::Crosshair>,
) -> Option<Result<RouteProgress, RouteFailure>> {
    use crate::nav::OblivionNavMode::Hybrid;
    if !matches!(from.space, Space::World(_))
        || from.space != goal.space
        || !loaded_space(phys, from.space)
        || !phys.ready_at(from.pos)
        || params.open_locked
        || params.through_disabled
        || params.refused_doors.contains(&id.0)
        || nav.disabled_doors.contains(&id.0)
        || queue.next_step().is_some()
        || queue.waiting_link().is_some()
        || queue.pending_dive().is_some()
        || !grid.same_subspace_places(from, goal)
    {
        return None;
    }
    let body = phys.player.as_ref()?.params;
    let loaded = phys.ready_at(landing) && phys.ready_at(goal.pos);
    let mut anchor = Place {
        pos: landing,
        ..goal
    };
    if loaded {
        // Height search only. A landing marker may span two treads;
        // execution still has to walk every rise at the normal step limit.
        let step = body.step_height * 2.;
        anchor.pos = supported(phys, landing, step, step)?;
        let shift = Vec3::from(anchor.pos) - Vec3::from(from.pos);
        let view = cross.copied().map(|mut c| {
            c.pivot = (Vec3::from(c.pivot) + shift).into();
            c
        });
        if !has_surface(phys, id, (Vec3::from(eye) + shift).into(), view.as_ref()) {
            return None;
        }
    }
    if !grid.segment_respects_subspaces_places(anchor, goal)
        || !grid.same_subspace_places(from, anchor)
        || separation(from, anchor) <= 16.
        || crate::navmesh::bridge::submerged(phys, from, anchor)
    {
        return None;
    }

    // The same Hybrid admission as a normal walk verifies every loaded
    // segment, retains real hinge stops and splits at streaming boundaries.
    let mut trial = queue.clone();
    let mut local = params.clone();
    local.doors = false;
    let result = route_with_portal_queue(
        &mut trial,
        Hybrid,
        index,
        grid,
        from,
        anchor,
        &local,
        nav,
        phys,
        None,
        &[],
        &mut None,
    );
    let progress = match result {
        Ok((progress, _)) => progress,
        Err(RouteFailure::Pending(reason)) => {
            queue.pending_frames = trial.pending_frames;
            return Some(Err(RouteFailure::Pending(reason)));
        }
        Err(_) => return None,
    };
    if trial.next_step().is_some()
        || trial.pending_dive().is_some()
        || trial.waiting_link().is_some()
    {
        return None;
    }
    let path = progress.path();
    let [leg] = path.legs.as_slice() else {
        return None;
    };
    let objective = Place {
        pos: path.end()?,
        ..from
    };
    if leg.door.is_some()
        || leg.space != from.space
        || !phys.ready_at(objective.pos)
        || separation(from, objective) <= 16.
        || queue
            .surface_frontier()
            .is_some_and(|last| separation(last, objective) <= 16.)
        || (loaded && objective != anchor)
        || (!loaded && matches!(progress, RouteProgress::Complete(_)))
    {
        return None;
    }
    trial.terrain_prefix(objective);
    *queue = trial;
    Some(Ok(RouteProgress::Frontier {
        path: progress.into_path(),
        objective,
        destination: goal,
    }))
}

// A single player request, never shared with other walkers. Only Pending
// retains the cursor. Completed paths are always checked by the live caller.
#[derive(Default)]
pub struct DoorSearch {
    req: Option<Box<DoorRequest>>,
    churn_target: Option<(Space, FormId, [u32; 3])>,
    churn_resets: u16,
    retain_exterior_on_view_change: bool,
}

#[derive(PartialEq)]
struct DoorKey {
    from: Place,
    goal: Place,
    route_goal: Place,
    id: FormId,
    landing: [f32; 3],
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

#[derive(Clone, Copy, Debug, PartialEq)]
enum Phase {
    Faces,
    Prefix,
    Exterior,
}

struct DoorRequest {
    key: DoorKey,
    faces: Faces,
    bakes: crate::navmesh::bridge::DoorBakes,
    retry: Option<RouteFailure>,
    phase: Phase,
    frames: u16,
}

impl DoorSearch {
    /// Keep legacy request identity unless the supervised TES4 pilot opts in.
    pub fn retain_exterior_on_view_change(&mut self, enabled: bool) {
        self.retain_exterior_on_view_change = enabled;
    }

    /// Re-pick a surface on the live crosshair, mirroring `TargetPicker::at`'s
    /// `BaseData::Door(_)` + `probe_door_behind` non-interactive first-hit rule
    /// only when `allow_door_behind` is true.
    pub fn surface_pick(
        phys: &mut nvf_play::phys::PhysState,
        id: FormId,
        eye: [f32; 3],
        look: [f32; 3],
        cross: Option<&nvf_play::control::Crosshair>,
        allow_door_behind: bool,
        is_interactive: impl Fn(u32) -> bool,
    ) -> bool {
        surface_pick_with_mode(phys, id, eye, look, cross, allow_door_behind, is_interactive)
    }

    /// Physical stance witness mirroring `TargetPicker::at`'s `probe_door_behind`
    /// non-interactive first-hit rule when `allow_door_behind` is true for a
    /// verified `BaseData::Door(_)` target.
    #[allow(clippy::too_many_arguments)]
    pub fn surface_stance(
        phys: &mut nvf_play::phys::PhysState,
        grid: &fnv_nav::PathGrids,
        here: Place,
        goal: Place,
        id: FormId,
        eye: [f32; 3],
        cross: Option<&nvf_play::control::Crosshair>,
        door: bool,
        allow_door_behind: bool,
        is_interactive: impl Fn(u32) -> bool,
    ) -> bool {
        surface_stance_inner(
            phys,
            grid,
            here,
            goal,
            id,
            eye,
            cross,
            door,
            allow_door_behind,
            is_interactive,
        )
    }

    pub fn reset(&mut self) {
        self.req = None;
        self.churn_target = None;
        self.churn_resets = 0;
    }

    pub fn cancel(&mut self, travel: &mut ExteriorTravel) {
        let had_req = self.req.is_some();
        self.reset();
        if had_req {
            travel.clear();
        }
    }

    pub fn locked_retry(
        &mut self,
        f: impl FnOnce() -> Result<RouteProgress, RouteFailure>,
    ) -> Result<RouteProgress, RouteFailure> {
        let Some(req) = self.req.as_mut() else {
            return f();
        };
        crate::navmesh::door_frame(|| crate::navmesh::bridge::with_bakes(&mut req.bakes, f))
    }

    pub fn retry_pending(&mut self, original: RouteFailure) {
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

    /// Resume the ordinary exterior planner after all local alternatives. A pending
    /// face keeps its position, and each phase ends the current frame.
    #[allow(clippy::too_many_arguments)]
    pub fn advance(
        &mut self,
        travel: &mut ExteriorTravel,
        queue: &mut PlannedPortalQueue,
        index: &fnv_world::WorldIndex,
        grid: &fnv_nav::PathGrids,
        nav: &fnv_nav::NavGraph,
        phys: &mut nvf_play::phys::PhysState,
        params: &fnv_nav::PathParams,
        from: Place,
        goal: Place,
        route_goal: Place,
        id: FormId,
        landing: [f32; 3],
        eye: [f32; 3],
        cross: Option<&nvf_play::control::Crosshair>,
        open: &[u32],
        fallback: impl FnOnce(
            &mut ExteriorTravel,
            &mut PlannedPortalQueue,
            &mut nvf_play::phys::PhysState,
        ) -> Result<RouteProgress, RouteFailure>,
    ) -> (Result<RouteProgress, RouteFailure>, bool) {
        use bevy::log::tracing;
        let Some(body) = phys.player.as_ref().map(|p| p.params) else {
            self.cancel(travel);
            return (
                Err(RouteFailure::NoValidApproach {
                    which: "missing player",
                    at: from.pos,
                }),
                false,
            );
        };
        let mut key = DoorKey {
            from,
            goal,
            route_goal,
            id,
            landing,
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
                .map(|(&id, d)| (id, crate::navmesh::posed_door_is_passable(d)))
                .collect(),
            water: phys.route_water,
            levels: phys.world.water().collect(),
            volumes: phys.world.placed_water().copied().collect(),
            policy: regional::Policy::new(grid, nav, params, phys.travel_serial, &[], body),
            params: params.clone(),
            open: open.to_vec(),
            owner: grid.subspace_at(from),
        };
        // The LAND fallback has no camera inputs. Keep its pending
        // request across view changes only. Local face and prefix probes
        // still use the live eye and crosshair, as does final activation.
        if let Some(req) = self.req.as_ref().filter(|r| {
            self.retain_exterior_on_view_change && r.phase == Phase::Exterior
        }) {
            key.eye = req.key.eye;
            key.shoulder = req.key.shoulder;
        }
        let target_id = (from.space, id, goal.pos.map(f32::to_bits));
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
            self.req = Some(Box::new(DoorRequest {
                key,
                faces: Faces::default(),
                bakes: default(),
                retry: None,
                phase,
                frames: 0,
            }));
        }
        let req = self.req.as_mut().expect("initialized door request");
        req.frames = req.frames.saturating_add(1);
        if req.frames > 1800 {
            return (
                Err(RouteFailure::NoValidApproach {
                    which: "door planning budget",
                    at: goal.pos,
                }),
                false,
            );
        }
        if let Some(original) = req.retry.take() {
            return (Err(original), false);
        }
        if queue.next_step().is_some()
            || queue.waiting_link().is_some()
            || queue.pending_dive().is_some()
            || params.refused_doors.contains(&id.0)
            || nav.disabled_doors.contains(&id.0)
        {
            req.phase = Phase::Exterior;
        }
        let mut phase = req.phase;
        let started = tracing::enabled!(tracing::Level::DEBUG).then(std::time::Instant::now);
        let before = req.faces.next;
        let start_turn = req.faces.turn;
        let start_attempts = req.faces.attempts;
        let result = crate::navmesh::door_frame(|| {
            let result = 'phase: {
                if phase == Phase::Faces {
                    let result = crate::navmesh::with_shared_nav_cache(|cache| {
                        face_step(
                            &mut req.faces,
                            true,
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
                            true,
                            Some(landing),
                        )
                    });
                    match result {
                        Ok(Some(path)) => {
                            queue.clear();
                            break 'phase Ok(RouteProgress::Complete(path));
                        }
                        Ok(None) => {
                            req.phase = Phase::Prefix;
                            let zero_work = req.faces.turn == start_turn
                                && req.faces.next == before
                                && req.faces.attempts == start_attempts;
                            if !zero_work {
                                break 'phase Err(RouteFailure::Pending("door landing"));
                            }
                            phase = Phase::Prefix;
                        }
                        Err(e) => break 'phase Err(e),
                    }
                }
                if phase == Phase::Prefix {
                    match crate::navmesh::bridge::with_bakes(&mut req.bakes, || {
                        door_prefix(
                            queue, index, grid, nav, phys, params, from, goal, id, landing, eye,
                            cross,
                        )
                    }) {
                        Some(result) => break 'phase result,
                        None => {
                            req.phase = Phase::Exterior;
                            let (c, cl, t) = crate::navmesh::door_work();
                            if c != 0 || cl != 0 || t != 0 {
                                break 'phase Err(RouteFailure::Pending("door exterior"));
                            }
                            phase = Phase::Exterior;
                        }
                    }
                }
                crate::navmesh::bridge::with_bakes(&mut req.bakes, || {
                    fallback(travel, queue, phys)
                })
            };
            if let Some(start) = started {
                let (columns, climbs, tiles) = crate::navmesh::door_work();
                let source = match &result {
                    Err(RouteFailure::Pending(reason)) => *reason,
                    Ok(RouteProgress::Frontier { .. }) => "frontier",
                    Ok(RouteProgress::Complete(_)) => "complete",
                    Err(_) => "failed",
                };
                let budget_used = columns
                    + climbs
                    + tiles
                    + (req.faces.next - before)
                    + (req.faces.turn - start_turn) * 5;
                tracing::debug!(
                    ?phase,
                    source,
                    attempt = req.frames,
                    budget_used,
                    columns,
                    climbs,
                    tiles,
                    turns = req.faces.turn,
                    routes = req.faces.attempts,
                    pending = matches!(result, Err(RouteFailure::Pending(_))),
                    elapsed_ms = start.elapsed().as_secs_f64() * 1000.,
                    "exterior door planning"
                );
            }
            result
        });
        // A diagnostic locked retry is another full route. Hand the
        // original failure back next frame, under the same identity check.
        if phase == Phase::Exterior
            && matches!(
                result,
                Err(RouteFailure::Blocked { .. } | RouteFailure::NoTransition { .. })
            )
        {
            req.retry = result.err();
            req.bakes = default();
            return (Err(RouteFailure::Pending("door access retry")), false);
        }
        if !matches!(&result, Err(RouteFailure::Pending(_))) {
            self.reset();
        }
        (result, phase != Phase::Exterior)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fnv_nav::{NavGraph, PathGrids, PathParams};
    use nvf_play::phys::{cells::{PhysCell, Space as Loaded}, PhysState};

    #[test]
    fn phase3a_v3_far_door_with_jittering_eye_advances_to_exterior_without_door_landing_loop() {
        let mut phys = PhysState::default();
        phys.world = nvf_play::phys::deferred::DeferredWorld::new(
            fnv_phys::PhysWorld::new(Default::default()),
        );
        phys.reset(Loaded::Exterior);
        let world = 9100_u32;
        phys.worldspace = world;
        phys.cells.insert(PhysCell::Exterior(0, 0), default());
        // Floor covers the player start only so landing at x=3420 returns None with zero bakes.
        phys.world
            .add_static_box(world + 1, [900., 1660., -10.], [900., 1660., 10.]);
        let space = Space::World(world);
        let from = Place {
            space,
            pos: [330., 1660., 1.],
        };
        let goal = Place {
            space,
            pos: [3500., 1660., 90.],
        };
        let landing = [3420., 1660., 1.];
        let mut c = phys.world.add_character(0, default(), from.pos);
        c.grounded = true;
        phys.player = Some(c);
        phys.world.update_queries();

        assert!(phys.ready_at(from.pos) && phys.ready_at(goal.pos) && phys.ready_at(landing));
        assert!(separation(from, goal) > crate::navmesh::MAX_RUNTIME_EXTERIOR_RANGE);

        let mut state = DoorSearch::default();
        let mut travel = ExteriorTravel::default();
        let mut queue = PlannedPortalQueue::default();
        let grid = PathGrids::default();
        let nav = NavGraph::default();
        let params = PathParams::default();
        let index = fnv_world::WorldIndex::default();
        let id = FormId(world + 2);
        let mut fallback_calls = 0usize;

        for i in 0..5 {
            let eye = [from.pos[0] + i as f32 * 0.25, from.pos[1], 113.];
            let (result, local) = state.advance(
                &mut travel,
                &mut queue,
                &index,
                &grid,
                &nav,
                &mut phys,
                &params,
                from,
                goal,
                goal,
                id,
                landing,
                eye,
                None,
                &[],
                |_, _, _| {
                    fallback_calls += 1;
                    Err(RouteFailure::Pending("LAND corridor"))
                },
            );
            assert!(!local, "frame {i} stayed local: {result:?}");
            assert_ne!(
                result.as_ref().err().and_then(|e| match e {
                    RouteFailure::Pending(reason) => Some(*reason),
                    _ => None,
                }),
                Some("door landing"),
                "frame {i} livelocked on door landing"
            );
        }
        assert_eq!(fallback_calls, 5);
    }

    #[test]
    fn phase3a_v4_near_door_key_churn_promotes_to_exterior_instead_of_footprint_loop() {
        let mut phys = PhysState::default();
        phys.world = nvf_play::phys::deferred::DeferredWorld::new(
            fnv_phys::PhysWorld::new(Default::default()),
        );
        phys.reset(Loaded::Exterior);
        let world = 9200_u32;
        phys.worldspace = world;
        phys.cells.insert(PhysCell::Exterior(0, 0), default());
        let space = Space::World(world);
        let from = Place {
            space,
            pos: [330., 1660., 1.],
        };
        let goal = Place {
            space,
            pos: [2280., 1660., 90.],
        };
        let landing = [2200., 1660., 1.];
        let id = FormId(world + 2);
        phys.world
            .add_static_box(world + 1, [1800., 1800., -10.], [1800., 1800., 10.]);
        phys.world
            .add_static_box(id.0, [2280., 1660., 100.], [6., 100., 100.]);
        let mut c = phys.world.add_character(0, default(), from.pos);
        c.grounded = true;
        phys.player = Some(c);
        phys.world.update_queries();

        assert!(phys.ready_at(from.pos) && phys.ready_at(goal.pos) && phys.ready_at(landing));
        assert!(separation(from, goal) <= crate::navmesh::MAX_RUNTIME_EXTERIOR_RANGE);

        let mut state = DoorSearch::default();
        let mut travel = ExteriorTravel::default();
        let mut queue = PlannedPortalQueue::default();
        let grid = PathGrids::default();
        let nav = NavGraph::default();
        let params = PathParams::default();
        let index = fnv_world::WorldIndex::default();
        let mut fallback_calls = 0usize;
        let mut tick = |state: &mut DoorSearch,
                        travel: &mut ExteriorTravel,
                        phys: &mut PhysState,
                        target: Place,
                        eye_x: f32,
                        fallback_calls: &mut usize| {
            state.advance(
                travel,
                &mut queue,
                &index,
                &grid,
                &nav,
                phys,
                &params,
                from,
                target,
                target,
                id,
                landing,
                [eye_x, from.pos[1], 113.],
                None,
                &[],
                |_, _, _| {
                    *fallback_calls += 1;
                    Err(RouteFailure::Pending("LAND corridor"))
                },
            )
        };

        // 1. Calls 1..=12 (0..=11 same-target invalidations) stay in Phase::Faces.
        for i in 0..12 {
            let (result, local) = tick(
                &mut state,
                &mut travel,
                &mut phys,
                goal,
                from.pos[0] + i as f32 * 0.05,
                &mut fallback_calls,
            );
            assert!(local, "call {} must remain local: {result:?}", i + 1);
            assert!(
                matches!(result, Err(RouteFailure::Pending("door footprint"))),
                "call {}: expected Pending(\"door footprint\"), got {result:?}",
                i + 1
            );
            assert_eq!(fallback_calls, 0, "call {} invoked fallback early", i + 1);
        }

        // 2. Call 13 (12th same-target invalidation -> churn_resets == 12) promotes to Exterior.
        let (result, local) = tick(
            &mut state,
            &mut travel,
            &mut phys,
            goal,
            from.pos[0] + 12.0 * 0.05,
            &mut fallback_calls,
        );
        assert!(!local, "call 13 must promote to exterior: {result:?}");
        assert_eq!(fallback_calls, 1, "call 13 must invoke fallback once");

        // A camera-only change must not discard the pending exterior planner.
        state.retain_exterior_on_view_change(true);
        let _ = tick(&mut state, &mut travel, &mut phys, goal, from.pos[0] + 0.7, &mut fallback_calls);
        assert_eq!(state.cursor().unwrap().3, 2);
        assert_eq!(fallback_calls, 2);
        state.retain_exterior_on_view_change(false);
        let _ = tick(&mut state, &mut travel, &mut phys, goal, from.pos[0] + 0.8, &mut fallback_calls);
        assert_eq!(state.cursor().unwrap().3, 1, "legacy request identity");
        state.retain_exterior_on_view_change(true);
        // A change in authorization or physics must still invalidate the cursor.
        state.req.as_mut().unwrap().key.params.refused_doors.push(id.0);
        let _ = tick(&mut state, &mut travel, &mut phys, goal, from.pos[0] + 0.7, &mut fallback_calls);
        assert_eq!(state.cursor().unwrap().3, 1);
        state.req.as_mut().unwrap().key.collision.0 ^= 1;
        let _ = tick(&mut state, &mut travel, &mut phys, goal, from.pos[0] + 0.7, &mut fallback_calls);
        assert_eq!(state.cursor().unwrap().3, 1);

        // 3. Switching to a different target resets churn_resets to 0 without incrementing it.
        let goal2 = Place {
            space,
            pos: [2280., 1660., 93.],
        };
        assert!(phys.ready_at(goal2.pos));
        assert!(separation(from, goal2) <= crate::navmesh::MAX_RUNTIME_EXTERIOR_RANGE);
        fallback_calls = 0;
        for i in 0..12 {
            let (result, local) = tick(
                &mut state,
                &mut travel,
                &mut phys,
                goal2,
                from.pos[0] + (100 + i) as f32 * 0.05,
                &mut fallback_calls,
            );
            assert!(
                local,
                "switched target call {} must remain local: {result:?}",
                i + 1
            );
            assert!(
                matches!(result, Err(RouteFailure::Pending("door footprint"))),
                "switched target call {}: expected Pending(\"door footprint\"), got {result:?}",
                i + 1
            );
            assert_eq!(
                fallback_calls, 0,
                "switched target call {} invoked fallback early",
                i + 1
            );
        }
        let (result, local) = tick(
            &mut state,
            &mut travel,
            &mut phys,
            goal2,
            from.pos[0] + 112.0 * 0.05,
            &mut fallback_calls,
        );
        assert!(
            !local,
            "switched target call 13 must promote to exterior: {result:?}"
        );
        assert_eq!(fallback_calls, 1);

        // 4a. reset() restores fresh churn_resets == 0.
        state.reset();
        fallback_calls = 0;
        let (result, local) = tick(
            &mut state,
            &mut travel,
            &mut phys,
            goal2,
            from.pos[0] + 20.0,
            &mut fallback_calls,
        );
        assert!(local, "post-reset call 1 must remain local: {result:?}");
        assert!(matches!(
            result,
            Err(RouteFailure::Pending("door footprint"))
        ));
        assert_eq!(fallback_calls, 0);

        // 4b. cancel() restores fresh churn_resets == 0 after promoting again.
        for i in 1..13 {
            let _ = tick(
                &mut state,
                &mut travel,
                &mut phys,
                goal2,
                from.pos[0] + (200 + i) as f32 * 0.05,
                &mut fallback_calls,
            );
        }
        assert_eq!(fallback_calls, 1);
        state.cancel(&mut travel);
        fallback_calls = 0;
        let (result, local) = tick(
            &mut state,
            &mut travel,
            &mut phys,
            goal2,
            from.pos[0] + 30.0,
            &mut fallback_calls,
        );
        assert!(local, "post-cancel call 1 must remain local: {result:?}");
        assert!(matches!(
            result,
            Err(RouteFailure::Pending("door footprint"))
        ));
        assert_eq!(fallback_calls, 0);
    }

    #[test]
    fn wave1_t02_door_surface_pick_accepts_recessed_door_and_rejects_interactive_or_walls() {
        let mut phys = PhysState::default();
        let frame_id = FormId(0x0009_0100);
        let door_id = FormId(0x0009_0101);
        let eye = [0.0, 0.0, 112.0];
        let look = [1.0, 0.0, 0.0];

        // Doorframe sits at x=116..118, recessed door slab at x=126..130 (gap 10 <= DOOR_SLACK 16).
        assert!(phys
            .world
            .add_static_box(frame_id.0, [117.0, 0.0, 112.0], [1.0, 40.0, 80.0]));
        assert!(phys
            .world
            .add_static_box(door_id.0, [128.0, 0.0, 112.0], [2.0, 40.0, 80.0]));
        phys.world.update_queries();

        // Recessed door behind non-interactive doorframe passes door-aware surface_pick and has_surface_with_mode.
        assert!(DoorSearch::surface_pick(
            &mut phys,
            door_id,
            eye,
            look,
            None,
            true,
            |id| id == door_id.0,
        ));
        assert!(has_surface_with_mode(
            &mut phys,
            door_id,
            eye,
            None,
            true,
            |id| id == door_id.0,
        ));

        // Negative control 1: verified door behind an INTERACTIVE blocker (NPC/container/door)
        // within DOOR_SLACK MUST fail closed.
        assert!(!DoorSearch::surface_pick(
            &mut phys,
            door_id,
            eye,
            look,
            None,
            true,
            |id| id == frame_id.0 || id == door_id.0,
        ));
        assert!(!has_surface_with_mode(
            &mut phys,
            door_id,
            eye,
            None,
            true,
            |id| id == frame_id.0 || id == door_id.0,
        ));

        // Negative control 2: non-door activator_pick stays strict and fails closed behind the frame.
        assert!(!activator_pick(&mut phys, door_id, eye, look, None));
        assert!(!DoorSearch::surface_pick(
            &mut phys,
            door_id,
            eye,
            look,
            None,
            false,
            |id| id == door_id.0,
        ));

        // Negative control 3: wall further than DOOR_SLACK (26 u before door) fails closed even for doors.
        phys.world.remove_ref(frame_id.0);
        assert!(phys
            .world
            .add_static_box(frame_id.0, [99.0, 0.0, 112.0], [1.0, 40.0, 80.0]));
        phys.world.update_queries();
        assert!(!DoorSearch::surface_pick(
            &mut phys,
            door_id,
            eye,
            look,
            None,
            true,
            |id| id == door_id.0,
        ));
        assert!(!has_surface_with_mode(
            &mut phys,
            door_id,
            eye,
            None,
            true,
            |id| id == door_id.0,
        ));

        // Negative control 4: 3rd-person shoulder ray sees the door directly while the eye ray hits
        // an INTERACTIVE blocker within DOOR_SLACK -> MUST fail closed.
        phys.world.remove_ref(frame_id.0);
        // Blocker at x=116..118, y=24..28 sits on the eye=[0,0]->hit=[126,30] ray (~10 u before door)
        // while staying clear of the shoulder camera ray at y=30.
        assert!(phys
            .world
            .add_static_box(frame_id.0, [117.0, 26.0, 112.0], [1.0, 2.0, 80.0]));
        phys.world.update_queries();
        let cross = nvf_play::control::Crosshair {
            camera: [0.0, 30.0, 112.0],
            dir: [1.0, 0.0, 0.0],
            pivot: eye,
            shoulder: [30.0, 0.0],
        };
        assert!(!DoorSearch::surface_pick(
            &mut phys,
            door_id,
            eye,
            look,
            Some(&cross),
            true,
            |id| id == frame_id.0 || id == door_id.0,
        ));
        // If that thin near-door frame is non-interactive, the eye ray passes via DOOR_SLACK.
        assert!(DoorSearch::surface_pick(
            &mut phys,
            door_id,
            eye,
            look,
            Some(&cross),
            true,
            |id| id == door_id.0,
        ));

        // Negative control 5: 3rd-person shoulder ray sees the door around a corner while eye ray is blocked by a wall.
        phys.world.remove_ref(frame_id.0);
        assert!(phys
            .world
            .add_static_box(frame_id.0, [50.0, 12.0, 112.0], [4.0, 8.0, 80.0]));
        phys.world.update_queries();
        assert!(!DoorSearch::surface_pick(
            &mut phys,
            door_id,
            eye,
            look,
            Some(&cross),
            true,
            |id| id == door_id.0,
        ));
        // Removing the corner wall makes the 3rd-person unobstructed hit pass cleanly.
        phys.world.remove_ref(frame_id.0);
        phys.world.update_queries();
        assert!(DoorSearch::surface_pick(
            &mut phys,
            door_id,
            eye,
            look,
            Some(&cross),
            true,
            |id| id == door_id.0,
        ));
    }
}
