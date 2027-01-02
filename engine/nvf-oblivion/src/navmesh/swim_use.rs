//! A submerged pickup needs a reachable eye ray, not a body at the pivot.
use super::*;
use fnv_sim::FormId;
use nvf_play::control::Crosshair;

/// Validate the live submerged link independently of the door's dry
/// reciprocal landing. A submerged link requires a fresh pick at use.
pub fn submerged_door(
    phys: &PhysState,
    sim: &nvf_play::sim::SimState,
    here: Place,
    id: FormId,
) -> Result<Option<Place>, &'static str> {
    let in_space = |cell: Option<FormId>| match here.space {
        Space::World(world) => cell.and_then(|c| sim.refs.world_of(c)) == Some(FormId(world)),
        Space::Interior(cell_id) => cell == Some(FormId(cell_id)),
    };
    let Some(r) = sim.refs.get(id) else {
        return Ok(None);
    };
    let Some(exit) = r.teleport else {
        return Ok(None);
    };
    if !sim.forms.is_tes4 || sim.forms.sig(r.base) != Some(*b"DOOR") || !in_space(r.cell) {
        return Ok(None);
    }
    let pos = sim.world.peek(id).map_or(r.pos, |s| s.pos);
    let at = Place { pos, ..here };
    if !submerged(phys, here, at) {
        return Ok(None);
    }
    if !sim.present(id.0)
        || !sim.present(exit.door.0)
        || sim
            .base_of(exit.door.0)
            .and_then(|base| sim.forms.sig(base))
            != Some(*b"DOOR")
        || sim
            .world
            .peek(id)
            .is_some_and(|s| s.cell != r.cell || s.pos != r.pos)
        || !phys.water_safe(pos, pos)
    {
        return Err("unavailable submerged load door");
    }
    Ok(Some(at))
}

pub fn submerged_item(
    phys: &PhysState,
    sim: &nvf_play::sim::SimState,
    from: Place,
    goal: Place,
    id: FormId,
) -> Option<Place> {
    if from.space != goal.space {
        return None;
    }
    let base = sim.base_of(id.0)?;
    // Exterior containers already use the dedicated top-surface approach.
    let interior_container =
        matches!(from.space, Space::Interior(_)) && sim.forms.sig(base) == Some(*b"CONT");
    if sim.forms.sig(base) == Some(*b"DOOR") {
        return submerged_door(phys, sim, from, id).ok().flatten();
    }
    if !matches!(sim.forms.get(base)?.data, fnv_sim::forms::BaseData::Item(_))
        && sim.forms.sig(base) != Some(*b"ACTI")
        && !interior_container
    {
        return None;
    }
    let pos = phys.ref_pose_now(id.0).map_or(goal.pos, |p| p.0);
    let at = Place { pos, ..goal };
    submerged(phys, from, at).then_some(at)
}

pub fn swim_use_reached(
    phys: &mut PhysState,
    grid: &PathGrids,
    from: Place,
    goal: Place,
    id: FormId,
    eye: Point,
    cross: Option<&Crosshair>,
) -> bool {
    submerged(phys, from, goal)
        && submerged(phys, from, from)
        && grid.segment_respects_subspaces_places(from, goal)
        && phys.water_safe(goal.pos, goal.pos)
        && phys.water_safe(from.pos, from.pos)
        && crate::pilot::has_surface(phys, id, eye, cross)
}

/// Where an interior passage descends beneath a ceiling the open water
/// can be far from the item. Follow the authored dry side to the first
/// submerged edge and join the swimming volume at the surface there.
fn entry(
    phys: &mut PhysState,
    grid: &PathGrids,
    nav: &NavGraph,
    from: Place,
    goal: Place,
    params: &PathParams,
) -> Option<Path> {
    if !matches!(from.space, Space::Interior(_)) {
        return None;
    }
    let mut local = params.clone();
    local.doors = false;
    let hint = crate::pilot::approach(grid, from, goal, &local, nav).ok()?;
    let pts = &hint.legs.first()?.points;
    let i = pts
        .iter()
        .position(|&pos| submerged(phys, from, Place { pos, ..goal }))?;
    let body = phys.player.as_ref()?.params;
    let mut water = pts[i];
    water[2] = phys.world.water_surface_for(water)? - body.float_depth;
    for &pos in pts[..i].iter().rev().take(4) {
        if !loaded(phys, from.space, pos) || pos[2] > water[2] + body.float_depth + body.height {
            continue;
        }
        let bank = Place { pos, ..from };
        let Ok(mut walk) = grid.route(from, bank, &local, nav) else {
            continue;
        };
        let [leg] = walk.legs.as_slice() else {
            continue;
        };
        // Never splice a swimming hop over a dry gate or a gap. The
        // regular hinge planner owns walks with unresolved door stops.
        if leg.points.is_empty()
            || leg.door.is_some()
            || !leg.hops.is_empty()
            || !leg.door_stops.is_empty()
            || leg.points.windows(2).any(|w| {
                !grid.segment_respects_subspaces_places(
                    Place { pos: w[0], ..from },
                    Place { pos: w[1], ..from },
                ) || !phys.water_safe(w[0], w[1])
                    || crate::steering::center_wall_blocked(phys, w[0], w[1], &[])
            })
            || crate::pilot::crosses_refusal(phys, &leg.points, &params.refused_doors)
        {
            continue;
        }
        let dir = (Vec3::from(water) - Vec3::from(pos))
            .truncate()
            .normalize_or(bevy::math::Vec2::X);
        let subs = grid.subspaces_in(from.space);
        for n in [0, 1, -1, 2, -2, 3, -3, 4, -4] {
            let bearing =
                bevy::math::Vec2::from_angle(n as f32 * std::f32::consts::TAU / 12.).rotate(dir);
            let aim = (Vec3::from(pos).truncate() + bearing * body.height * 4.)
                .extend(water[2])
                .to_array();
            let Some(at) = shore::water_entry(phys, subs, pos, aim) else {
                continue;
            };
            let Some(check) = shore::water_entry(phys, subs, pos, at) else {
                continue;
            };
            if dist(check, at) > body.radius
                || !swim(phys, grid, from.space, at, [at[0], at[1], at[2] + 0.5])
            {
                continue;
            }
            let leg = walk.legs.first_mut()?;
            leg.points.dedup();
            leg.hops.push(fnv_nav::LedgeHop {
                point: leg.points.len() - 1,
                up: false,
            });
            leg.points.push(at);
            return Some(walk);
        }
        let Some(tail) = surface_route(phys, grid, bank, water, params) else {
            continue;
        };
        let leg = walk.legs.first_mut()?;
        leg.points.extend(tail.points);
        leg.points.dedup();
        walk.expanded += tail.expanded;
        return Some(walk);
    }
    None
}

#[allow(clippy::too_many_arguments)]
pub fn swim_use_path(
    phys: &mut PhysState,
    grid: &PathGrids,
    nav: &NavGraph,
    from: Place,
    goal: Place,
    id: FormId,
    eye: Point,
    cross: Option<&Crosshair>,
    params: &PathParams,
) -> Option<Path> {
    if !params.water
        || params.max_expanded == 0
        || params.through_disabled
        || !loaded(phys, from.space, from.pos)
        || !submerged(phys, from, goal)
        || !grid.same_subspace_places(from, goal)
        || !phys.water_safe(goal.pos, goal.pos)
    {
        return None;
    }
    let (lo, hi) = phys.world.ref_collision_box(id.0)?;
    let center = (Vec3::from(lo) + Vec3::from(hi)) * 0.5;
    let body = phys.player.as_ref()?.params;
    let dir = (Vec3::from(from.pos) - center)
        .truncate()
        .normalize_or(bevy::math::Vec2::X);
    // A zero-length sweep does not establish clearance. Probe a short
    // vertical span, then require an independent, target-owned pick.
    let mut candidates = Vec::new();
    for n in 0..12 {
        let normal =
            bevy::math::Vec2::from_angle(n as f32 * std::f32::consts::TAU / 12.).rotate(dir);
        for radius in [body.radius * 2., body.radius * 3., body.radius * 4.] {
            for z in [
                hi[2] + body.skin * 2.,
                center.z,
                center.z - body.radius,
                center.z - body.height * 0.5,
            ] {
                let pos = (center.truncate() + normal * radius).extend(z).to_array();
                let shift = Vec3::from(pos) - Vec3::from(from.pos);
                let view = cross.copied().map(|mut c| {
                    c.pivot = (Vec3::from(c.pivot) + shift).into();
                    c
                });
                if swim(phys, grid, from.space, pos, [pos[0], pos[1], pos[2] + 0.5])
                    && swim_use_reached(
                        phys,
                        grid,
                        Place { pos, ..from },
                        goal,
                        id,
                        (Vec3::from(eye) + shift).into(),
                        view.as_ref(),
                    )
                {
                    candidates.push(pos);
                }
            }
        }
    }
    candidates.sort_by(|a, b| dist(*a, from.pos).total_cmp(&dist(*b, from.pos)));
    let &first = candidates.first()?;
    let mut walk = if submerged(phys, from, from) {
        path(from.space, vec![from.pos], 0)
    } else {
        entry(phys, grid, nav, from, goal, params).or_else(|| {
            // The closest visible face may be behind a lip. For a load
            // door retain the swept entry to its reachable side, then
            // solve the last metres to an independently picked stance.
            if matches!(from.space, Space::World(_))
                && grid
                    .outgoing(from.space, params, nav)
                    .any(|(_, d)| d.door == id.0)
            {
                return dive(grid, nav, from, goal, params, phys);
            }
            let at = Place { pos: first, ..goal };
            dive(grid, nav, from, at, params, phys)
        })?
    };
    let start = walk.end()?;
    let remaining = params.max_expanded.saturating_sub(walk.expanded);
    let (tail, count) = volume::to_stances(phys, grid, from.space, start, &candidates, remaining)?;
    let leg = walk.legs.first_mut()?;
    leg.points.extend(tail.into_iter().skip(1));
    walk.length = leg.points.windows(2).map(|p| dist(p[0], p[1])).sum();
    walk.expanded += count;
    // This path targets the exact picked stance, not the embedded pivot.
    if !candidates.contains(leg.points.last()?) {
        return None;
    }
    walk.goal_snap = 0.;
    if crate::pilot::crosses_refusal(phys, &leg.points, &params.refused_doors)
        || crate::pilot::check_water(phys, &walk).is_err()
    {
        return None;
    }
    Some(walk)
}
