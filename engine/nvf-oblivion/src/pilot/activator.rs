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

/// Raised exterior leaves and horizontally offset interior/exterior load doors
/// with a reciprocal landing need a separate terminal stance because the
/// reference origin does not coincide with the reachable door collision.
/// One-way doors and distant teleport shortcuts keep their ordinary contract.
pub fn door_hint(
    mode: crate::nav::OblivionNavMode,
    world: &fnv_sim::World<'_>,
    space: Space,
    id: FormId,
) -> Result<Option<[f32; 3]>, &'static str> {
    const MIN_HORIZONTAL_OFFSET: f32 = 128.0;
    const MAX_HORIZONTAL_OFFSET: f32 = 512.0;

    if mode != crate::nav::OblivionNavMode::Hybrid || !world.forms.is_tes4 {
        return Ok(None);
    }
    let Some(r) = world.placed.get(id) else {
        return Ok(None);
    };
    let Some(exit) = r.teleport else {
        return Ok(None);
    };
    let in_space = match space {
        Space::World(w) => r.cell.and_then(|c| world.placed.world_of(c)) == Some(FormId(w)),
        Space::Interior(c) => r.cell == Some(FormId(c)),
    };
    if world.forms.sig(r.base) != Some(*b"DOOR") || !in_space {
        return Ok(None);
    }
    let peer = world
        .placed
        .get(exit.door)
        .ok_or("missing load door peer")?;
    let Some(back) = peer.teleport.filter(|t| t.door == id) else {
        return Ok(None);
    };
    let horiz = (r.pos[0] - back.pos[0]).hypot(r.pos[1] - back.pos[1]);
    let offset_landing = horiz > MIN_HORIZONTAL_OFFSET && horiz <= MAX_HORIZONTAL_OFFSET;
    let raised_exterior = matches!(space, Space::World(_))
        && r.pos[2] - back.pos[2] > fnv_phys::CharacterParams::default().stair_step_height;
    if !raised_exterior && !offset_landing {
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
        || (matches!(from.space, Space::World(_))
            && separation(from, goal) > crate::navmesh::MAX_RUNTIME_EXTERIOR_RANGE)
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
    let min_floor_nz = body.max_slope_deg.to_radians().cos();
    let probe_stand = |phys: &mut nvf_play::phys::PhysState,
                       xy: Vec2,
                       start_z: f32,
                       down: f32|
     -> Option<Place> {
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
            // Tall interior doors/ladders can pierce an upper floor or ceiling;
            // when the top-down ray misses or lands above player headroom, also
            // probe downward from player headroom to find the current floor.
            let low_start = from.pos[2] + body.height;
            if hi.z > low_start && top_stand.is_none_or(|s| s.pos[2] > low_start) {
                let low_down = (from.pos[2] - lo.z).max(0.) + body.height * 2. + REACH;
                if let Some(stand) = probe_stand(phys, xy, low_start, low_down) {
                    if top_stand.is_none_or(|top| (stand.pos[2] - top.pos[2]).abs() > 1.) {
                        stands.push(stand);
                    }
                }
            }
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
            let (lo, hi) = (lo.min(hi), lo.max(hi));
            let center = (lo + hi) * 0.5;
            let half = (hi - lo) * 0.45;
            let inset = ((hi - lo) * 0.5).min(Vec3::splat(2.0));
            let inner_lo = (lo + inset).min(center);
            let inner_hi = (hi - inset).max(center);
            let nearest = Vec3::from(eye).clamp(inner_lo, inner_hi);
            let eye_level = Vec3::new(center.x, center.y, eye[2].clamp(inner_lo.z, inner_hi.z));
            if try_point(phys, nearest.to_array()) || try_point(phys, eye_level.to_array()) {
                return true;
            }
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

    /// Proposes a single short, controller-walkable sidestep (never a teleport)
    /// when a live actor intercepts the crosshair pick on a door or interactive
    /// target (`AimMiss::DifferentRef` hitting an actor) [design].
    ///
    /// Prioritizes lateral angles (`±90°`, `±67.5°`, `±112.5°`, `±45°`, ...)
    /// around the player-to-target axis, previews real physics motion via
    /// `plan_move`, validates `object_view_clear` + `water_safe` + zero actor
    /// capsule overlap at the landing, and requires an unobstructed live surface
    /// ray onto `target` (respecting `allow_door_behind` and `is_interactive`).
    #[allow(clippy::too_many_arguments)]
    pub fn actor_blocked_view_step(
        phys: &mut nvf_play::phys::PhysState,
        grid: &fnv_nav::pathgrid::PathGrids,
        here: Place,
        target: FormId,
        eye: [f32; 3],
        cross: Option<&nvf_play::control::Crosshair>,
        allow_door_behind: bool,
        is_interactive: impl Fn(u32) -> bool,
    ) -> Option<[f32; 3]> {
        let body = phys.player.as_ref()?.clone();
        if !loaded_space(phys, here.space)
            || !phys.ready_at(body.feet)
            || !body.grounded
            || body.swimming
        {
            return None;
        }
        let feet = Vec3::from(body.feet);
        let away = if let Some((lo, hi)) = phys.world.ref_collision_box(target.0) {
            let (lo, hi) = (Vec3::from(lo), Vec3::from(hi));
            let (lo, hi) = (lo.min(hi), lo.max(hi));
            let nearest = feet.clamp(lo, hi);
            let center = (lo + hi) * 0.5;
            (feet - nearest)
                .truncate()
                .try_normalize()
                .or_else(|| (feet - center).truncate().try_normalize())
                .unwrap_or(Vec2::X)
        } else if let Some(at) = phys
            .world
            .ragdoll_center(target.0)
            .or_else(|| phys.world.actor_aim_point(target.0))
        {
            (feet - Vec3::from(at))
                .truncate()
                .try_normalize()
                .unwrap_or(Vec2::X)
        } else {
            return None;
        };
        let cap = fnv_collide::Shape::Capsule {
            a: [0., 0., body.params.radius + 2. * body.params.skin],
            b: [0., 0., body.params.height - body.params.radius],
            radius: body.params.radius,
        };
        let overlap_filter = fnv_phys::Filter::excluding(body.key());
        const ANGLES: [f32; 16] = [
            90., -90., 67.5, -67.5, 112.5, -112.5, 45., -45., 135., -135., 22.5, -22.5, 157.5,
            -157.5, 0., 180.,
        ];
        const SCALES: [f32; 4] = [2.0, 1.25, 3.0, 4.0];
        for (scale, angle) in SCALES
            .into_iter()
            .flat_map(|s| ANGLES.into_iter().map(move |a| (s, a)))
        {
            let dir = Vec2::from_angle(angle.to_radians()).rotate(away);
            let desired = feet + (dir * body.params.radius * scale).extend(0.);
            if !phys.ready_at(desired.into()) {
                continue;
            }
            let mut trial = body.clone();
            for _ in 0..60 {
                let delta = (desired - Vec3::from(trial.feet)).truncate();
                if delta.length() <= 3. {
                    break;
                }
                phys.world.plan_move(
                    &mut trial,
                    fnv_phys::CharacterInput {
                        velocity: (delta.normalize() * 110.).into(),
                        ..default()
                    },
                );
            }
            let at = trial.feet;
            if (desired - Vec3::from(at)).truncate().length() > 3.
                || (Vec3::from(at) - feet).truncate().length() < 16.
                || trial.swimming
                || !trial.grounded
                || !phys.water_safe(here.pos, at)
                || !object_view_clear(phys, grid, here, at)
            {
                continue;
            }
            let pose = fnv_collide::Iso {
                translation: at,
                ..fnv_collide::Iso::IDENTITY
            };
            let occupied = phys
                .world
                .queries()
                .overlap(&cap, &pose, &overlap_filter)
                .ok()
                .is_none_or(|hits| {
                    hits.iter().any(|o| {
                        matches!(
                            o,
                            fnv_phys::Owner::Character { .. } | fnv_phys::Owner::Actor { .. }
                        )
                    })
                });
            if occupied {
                continue;
            }
            let shift = Vec3::from(at) - feet;
            let next_eye = (Vec3::from(eye) + shift).to_array();
            let next_cross = cross.copied().map(|mut c| {
                c.pivot = (Vec3::from(c.pivot) + shift).into();
                c
            });
            if has_surface_with_mode(
                phys,
                target,
                next_eye,
                next_cross.as_ref(),
                allow_door_behind,
                &is_interactive,
            ) {
                return Some(at);
            }
        }
        None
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

    fn t06_door_plugin(tes4: bool, base_id: u32, label: &str) -> fnv_esm::Plugin {
        let sub = |sig: &[u8; 4], data: &[u8]| -> Vec<u8> {
            let mut out = Vec::with_capacity(6 + data.len());
            out.extend_from_slice(sig);
            out.extend_from_slice(&(data.len() as u16).to_le_bytes());
            out.extend_from_slice(data);
            out
        };
        let rec = |sig: &[u8; 4], flags: u32, id: u32, body: &[u8]| -> Vec<u8> {
            let mut out = Vec::new();
            out.extend_from_slice(sig);
            out.extend_from_slice(&(body.len() as u32).to_le_bytes());
            out.extend_from_slice(&flags.to_le_bytes());
            out.extend_from_slice(&id.to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            if !tes4 {
                out.extend_from_slice(&0u32.to_le_bytes());
            }
            out.extend_from_slice(body);
            out
        };
        let grup = |label_bytes: &[u8; 4], kind: u32, body: &[u8]| -> Vec<u8> {
            let hdr_len = if tes4 { 20 } else { 24 };
            let mut out = Vec::new();
            out.extend_from_slice(b"GRUP");
            out.extend_from_slice(&((hdr_len + body.len()) as u32).to_le_bytes());
            out.extend_from_slice(label_bytes);
            out.extend_from_slice(&kind.to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            if !tes4 {
                out.extend_from_slice(&0u32.to_le_bytes());
            }
            out.extend_from_slice(body);
            out
        };
        let pose = |p: [f32; 3]| -> Vec<u8> {
            [p[0], p[1], p[2], 0., 0., 0.]
                .into_iter()
                .flat_map(f32::to_le_bytes)
                .collect()
        };
        let door_ref = |id: u32, base: u32, origin: [f32; 3], xtel: Option<(u32, [f32; 3])>| {
            let mut body = sub(b"NAME", &base.to_le_bytes());
            if let Some((peer, at)) = xtel {
                body.extend(sub(
                    b"XTEL",
                    &[peer.to_le_bytes().to_vec(), pose(at)].concat(),
                ));
            }
            body.extend(sub(b"DATA", &pose(origin)));
            rec(b"REFR", 0x0000_0400, id, &body)
        };

        let mut hedr = Vec::new();
        hedr.extend_from_slice(&(if tes4 { 1.0f32 } else { 1.34f32 }).to_le_bytes());
        hedr.extend_from_slice(&1u32.to_le_bytes());
        hedr.extend_from_slice(&0x0000_0800u32.to_le_bytes());
        let hedr_body = sub(b"HEDR", &hedr);
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"TES4");
        bytes.extend_from_slice(&(hedr_body.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&1u32.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        if !tes4 {
            bytes.extend_from_slice(&15u16.to_le_bytes());
            bytes.extend_from_slice(&0u16.to_le_bytes());
        }
        bytes.extend_from_slice(&hedr_body);

        let door_base = base_id + 1;
        let world_id = base_id + 2;
        let ext_cell = base_id + 3;
        let room_a = base_id + 4;
        let room_b = base_id + 5;
        let int_offset_door = base_id + 10;
        let int_offset_peer = base_id + 11;
        let int_near_door = base_id + 12;
        let int_near_peer = base_id + 13;
        let int_far_door = base_id + 14;
        let int_far_peer = base_id + 15;
        let int_oneway_door = base_id + 16;
        let int_oneway_peer = base_id + 17;
        let int_missing_door = base_id + 18;
        let ext_offset_door = base_id + 20;
        let ext_offset_peer = base_id + 21;

        let name_cstr = format!("{label}\0");
        bytes.extend(grup(
            b"DOOR",
            0,
            &rec(
                b"DOOR",
                0,
                door_base,
                &[
                    sub(b"EDID", name_cstr.as_bytes()),
                    sub(b"FULL", name_cstr.as_bytes()),
                ]
                .concat(),
            ),
        ));

        let room_a_refs = [
            door_ref(int_offset_door, door_base, [0., 0., 64.], Some((int_offset_peer, [0., 0., 0.]))),
            door_ref(int_near_door, door_base, [400., 0., 64.], Some((int_near_peer, [0., 0., 0.]))),
            door_ref(int_far_door, door_base, [800., 0., 64.], Some((int_far_peer, [0., 0., 0.]))),
            door_ref(int_oneway_door, door_base, [1200., 0., 64.], Some((int_oneway_peer, [0., 0., 0.]))),
            door_ref(int_missing_door, door_base, [1600., 0., 64.], Some((base_id + 99, [0., 0., 0.]))),
        ]
        .concat();
        let room_b_refs = [
            // 178u horizontal offset from [0, 0, 64].
            door_ref(int_offset_peer, door_base, [0., 0., 0.], Some((int_offset_door, [0., -178., 0.]))),
            // 64u horizontal offset (<= 128u ordinary interior door).
            door_ref(int_near_peer, door_base, [0., 0., 0.], Some((int_near_door, [400., -64., 0.]))),
            // 800u horizontal offset (> 512u distant shortcut).
            door_ref(int_far_peer, door_base, [0., 0., 0.], Some((int_far_door, [800., -800., 0.]))),
            // One-way peer without reciprocal XTEL.
            door_ref(int_oneway_peer, door_base, [0., 0., 0.], None),
            // Level exterior peer with 240u horizontal offset (dz == 0 <= stair_step_height).
            door_ref(ext_offset_peer, door_base, [0., 0., 0.], Some((ext_offset_door, [240., 0., 0.]))),
        ]
        .concat();

        let cells = [
            rec(b"CELL", 0, room_a, &sub(b"DATA", &[1])),
            grup(&room_a.to_le_bytes(), 6, &grup(&room_a.to_le_bytes(), 8, &room_a_refs)),
            rec(b"CELL", 0, room_b, &sub(b"DATA", &[1])),
            grup(&room_b.to_le_bytes(), 6, &grup(&room_b.to_le_bytes(), 8, &room_b_refs)),
        ]
        .concat();
        bytes.extend(grup(b"CELL", 0, &cells));

        let ext_refs = door_ref(
            ext_offset_door,
            door_base,
            [0., 0., 0.],
            Some((ext_offset_peer, [0., 0., 0.])),
        );
        let ext_cell_block = [
            rec(
                b"CELL",
                0,
                ext_cell,
                &[sub(b"DATA", &[0]), sub(b"XCLC", &[0; 8])].concat(),
            ),
            grup(&ext_cell.to_le_bytes(), 6, &grup(&ext_cell.to_le_bytes(), 8, &ext_refs)),
        ]
        .concat();
        bytes.extend(grup(
            b"WRLD",
            0,
            &[
                rec(b"WRLD", 0, world_id, &sub(b"EDID", b"SynthWorld\0")),
                grup(&world_id.to_le_bytes(), 1, &ext_cell_block),
            ]
            .concat(),
        ));

        fnv_esm::Plugin::parse(&bytes, "SynthDoors.esm".into()).unwrap()
    }

    #[test]
    fn t06_door_hint_accepts_offset_interior_and_exterior_doors_with_controls() {
        use crate::nav::OblivionNavMode::{ClassicPgrd, Hybrid, RuntimeNavMesh};
        use nvf_play::script::ScriptState;

        // Verify across remapped FormIDs and translated FULL names.
        for (base_id, label) in [(0x0007_1000u32, "Passage"), (0x0008_2200u32, "Passerelle")] {
            let plugin = t06_door_plugin(true, base_id, label);
            let mut script = ScriptState::over_plugins(&[plugin]);
            let g = &mut script.rt.as_mut().unwrap().game;

            let world = Space::World(base_id + 2);
            let room_a = Space::Interior(base_id + 4);
            let room_b = Space::Interior(base_id + 5);
            let int_offset_door = FormId(base_id + 10);
            let int_offset_peer = FormId(base_id + 11);
            let int_near_door = FormId(base_id + 12);
            let int_far_door = FormId(base_id + 14);
            let int_oneway_door = FormId(base_id + 16);
            let int_missing_door = FormId(base_id + 18);
            let ext_offset_door = FormId(base_id + 20);

            // Offset interior load door (178u horizontal offset) returns its reciprocal landing.
            assert_eq!(
                door_hint(Hybrid, &g.world, room_a, int_offset_door),
                Ok(Some([0., -178., 0.]))
            );
            // Level horizontally-offset exterior load door (240u, dz == 0) returns its landing.
            assert_eq!(
                door_hint(Hybrid, &g.world, world, ext_offset_door),
                Ok(Some([240., 0., 0.]))
            );

            // Negative controls: ordinary <=128u door, >512u distant shortcut, one-way door,
            // wrong cell/space, and non-Hybrid nav modes all stay Ok(None).
            assert_eq!(door_hint(Hybrid, &g.world, room_a, int_near_door), Ok(None));
            assert_eq!(door_hint(Hybrid, &g.world, room_a, int_far_door), Ok(None));
            assert_eq!(door_hint(Hybrid, &g.world, room_a, int_oneway_door), Ok(None));
            assert_eq!(door_hint(Hybrid, &g.world, room_b, int_offset_door), Ok(None));
            assert_eq!(door_hint(Hybrid, &g.world, world, int_offset_door), Ok(None));
            assert_eq!(door_hint(ClassicPgrd, &g.world, room_a, int_offset_door), Ok(None));
            assert_eq!(door_hint(RuntimeNavMesh, &g.world, room_a, int_offset_door), Ok(None));

            // Missing peer, disabled door, disabled peer, or relocated door must fail closed.
            assert!(door_hint(Hybrid, &g.world, room_a, int_missing_door).is_err());
            g.world.set_enabled(int_offset_peer, false).unwrap();
            assert!(door_hint(Hybrid, &g.world, room_a, int_offset_door).is_err());
            g.world.set_enabled(int_offset_peer, true).unwrap();
            g.world.set_enabled(int_offset_door, false).unwrap();
            assert!(door_hint(Hybrid, &g.world, room_a, int_offset_door).is_err());
            g.world.set_enabled(int_offset_door, true).unwrap();
            g.world.get(int_offset_door).unwrap().pos = [50., 0., 64.];
            assert!(door_hint(Hybrid, &g.world, room_a, int_offset_door).is_err());
        }

        // Non-TES4 sibling isolation control: must return Ok(None).
        let fnv = ScriptState::over_plugins(&[t06_door_plugin(false, 0x0007_5000, "Sibling")]);
        let fg = &fnv.rt.as_ref().unwrap().game;
        assert_eq!(
            door_hint(
                Hybrid,
                &fg.world,
                Space::Interior(0x0007_5004),
                FormId(0x0007_5010)
            ),
            Ok(None)
        );
        assert_eq!(
            door_hint(
                Hybrid,
                &fg.world,
                Space::World(0x0007_5002),
                FormId(0x0007_5020)
            ),
            Ok(None)
        );
    }

    #[test]
    fn t06_face_step_and_surface_stance_reach_offset_tall_interior_door_under_ceiling() {
        let mut phys = PhysState::default();
        phys.world = nvf_play::phys::deferred::DeferredWorld::new(
            fnv_phys::PhysWorld::new(Default::default()),
        );
        let cell = 0x0009_0200u32;
        phys.reset(Loaded::Interior(cell));
        phys.cells.insert(PhysCell::Interior(cell), default());
        let space = Space::Interior(cell);

        // Flat interior floor (z=0) and low ceiling slab (z=260..280).
        phys.world
            .add_static_box(cell + 1, [0., -100., -10.], [500., 500., 10.]);
        phys.world
            .add_static_box(cell + 2, [0., -100., 270.], [500., 500., 10.]);
        // Tall offset door/ladder collider piercing through the ceiling (y=-276..-240, z=95..473),
        // while the reference's scripting origin sits 258u away at [0, 0, 64].
        let door_id = FormId(cell + 3);
        phys.world
            .add_static_box(door_id.0, [0., -258., 284.], [32., 18., 189.]);

        let from = Place {
            space,
            pos: [120., -8., 1.],
        };
        let goal = Place {
            space,
            pos: [0., 0., 64.],
        };
        let landing = [0., -178., 1.];
        let mut c = phys.world.add_character(0, default(), from.pos);
        c.grounded = true;
        phys.player = Some(c);
        phys.world.update_queries();

        let grid = PathGrids::default();
        let nav = NavGraph::default();
        let params = PathParams::default();
        let eye = [from.pos[0], from.pos[1], from.pos[2] + 112.];

        // Standing near the distant scripting origin (248u from collision) must fail surface_stance.
        assert!(!surface_stance(
            &mut phys, &grid, from, goal, door_id, eye, None, true
        ));

        // 1. With reciprocal landing hint: physical_path walks to the lower floor in front of the collider.
        let mut cache = crate::navmesh::OblivionRuntimeNavCache::default();
        let path = physical_path(
            &mut phys,
            &grid,
            &nav,
            &params,
            from,
            goal,
            door_id,
            eye,
            None,
            &mut cache,
            true,
            Some(landing),
        )
        .expect("interior offset tall door should produce a floor-level approach path");
        let end = path.end().unwrap();
        assert!(end[2] < 10., "must stay on lower floor, got z={}", end[2]);
        phys.world
            .place_character(phys.player.as_mut().unwrap(), end);
        phys.player.as_mut().unwrap().grounded = true;
        phys.world.update_queries();
        assert!(surface_stance(
            &mut phys,
            &grid,
            Place { space, pos: end },
            goal,
            door_id,
            [end[0], end[1], end[2] + 112.],
            None,
            true,
        ));

        // 2. Without landing hint: ceiling-aware ring probe still finds a lower-floor stand
        // even though hi.z + body.height (601) lands on the ceiling slab (z=280).
        phys.world
            .place_character(phys.player.as_mut().unwrap(), from.pos);
        phys.player.as_mut().unwrap().grounded = true;
        phys.world.update_queries();
        let ring_path = physical_path(
            &mut phys,
            &grid,
            &nav,
            &params,
            from,
            goal,
            door_id,
            eye,
            None,
            &mut cache,
            true,
            None,
        )
        .expect("ceiling-aware ring probe should find a floor stand under the ceiling");
        assert!(ring_path.end().unwrap()[2] < 10.);

        // 3. Tall recessed door behind a thin non-interactive frame (within DOOR_SLACK) passes
        // has_surface_with_mode even when its AABB center is > REACH above eye level, while an
        // interactive blocker or thick wall fails closed.
        let frame_id = FormId(cell + 4);
        phys.world
            .add_static_box(frame_id.0, [0., -230., 200.], [40., 2., 200.]);
        phys.world.update_queries();
        let landing_eye = [landing[0], landing[1], landing[2] + 112.];
        assert!(has_surface_with_mode(
            &mut phys,
            door_id,
            landing_eye,
            None,
            true,
            |id| id == door_id.0,
        ));
        assert!(!has_surface_with_mode(
            &mut phys,
            door_id,
            landing_eye,
            None,
            true,
            |id| id == door_id.0 || id == frame_id.0,
        ));

        // 4. Negative control: solid wall occluding the door (at y=-210, between landing
        // y=-178 and collider y=-240, > DOOR_SLACK) makes surface_stance and physical_path fail closed.
        phys.world.remove_ref(frame_id.0);
        phys.world
            .add_static_box(cell + 5, [0., -210., 130.], [520., 8., 130.]);
        phys.world
            .place_character(phys.player.as_mut().unwrap(), landing);
        phys.player.as_mut().unwrap().grounded = true;
        phys.world.update_queries();
        assert!(!surface_stance(
            &mut phys,
            &grid,
            Place { space, pos: landing },
            goal,
            door_id,
            landing_eye,
            None,
            true,
        ));
        phys.world
            .place_character(phys.player.as_mut().unwrap(), from.pos);
        phys.player.as_mut().unwrap().grounded = true;
        phys.world.update_queries();
        assert!(physical_path(
            &mut phys,
            &grid,
            &nav,
            &params,
            from,
            goal,
            door_id,
            eye,
            None,
            &mut cache,
            true,
            Some(landing),
        )
        .is_none());
    }
}
