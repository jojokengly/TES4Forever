//! Native pilot policy. Keep world interactions on the same paths as play.
mod input;
pub mod supervised;
#[cfg(test)]
mod supervised_tests;
pub mod record;
pub mod supervisor;
pub mod rev2;
pub mod assisted_interact;
#[cfg(test)]
mod gate_travel_tests;
#[cfg(test)]
mod discovery_tests;
pub use input::{arrest_observation, arrest_preempts, box_auto_dismissible, close_barter_input, close_top_tes4_menu_preserving_choices, attack_admitted, retry_melee_approach, drive_menu, is_tes4_book_read, is_world_walk_step, melee_available, melee_step, MeleeStep, melee_input, menu_input, menu_input_for_game, menu_input_for_policy, single_actionable_notice, step_tes4_close_menus, step_unattended_menu_timers, tes4_close_menus_message, unattended_non_message_menu_protected, MenuProgress, ModalBoxState, Tes4CloseMenusMessage, Tes4CloseMenusStep, UnattendedMenuAction};
pub use supervisor::{
    compute_route_ancestry_key, effective_tes4_navigation_policy, exterior_exit_redirect_allowed,
    opening_hours_wait_allowed,
    parse_cli_navigation_policy, player_hit_confirmed,
    provenance_sidecar_path, sha256_hex, swept_exterior_cells, swept_trigger_intersects,
    AssistanceConfig, BudgetCheckpoint, CommitOutcome, InterventionIntent, InterventionKind,
    InterventionReceipt, MovementDefect, MovementSupervisor, PilotNavigationPolicy, PolicyRefusal,
    RefusalReason, SafetyContext, SaveProvenance,
};
use bevy::prelude::*;
use fnv_game::Game;
use fnv_sim::FormId;

use fnv_nav::{Place, Space};
use nvf_play::pipboy::data::{
    travel::{Ask, FastTravelAsk, FastTravelConfirmed},
    DataState,
};

#[derive(Resource)]
pub struct Turbo;

const FT_MIN_AWAY_FROM_HERE: f32 = 4_000.0;
const FT_MIN_JUMP_DIST: f32 = 15_000.0;
const FT_MIN_SAVINGS: f32 = 15_000.0;


/// Inserted only on explicit opt-in. Re-evaluates per `move_player` step and
/// after exiting an interior onto Tamriel without looping to the same marker.
#[derive(Resource, Default)]
pub struct FastTravel {
    step: Option<(usize, usize)>,
    used_markers: Vec<u32>,
    best_remaining: Option<f32>,
    pending: Option<(u32, u8, f32)>,
    retry_after: f64,
    missed: Option<(Place, Place, usize)>,
    portal_revision: (u64, u64, u64),
    logged_no_marker: Option<(Space, [i32; 3])>,
    markers: Option<Vec<nvf_play::pipboy::data::read::Marker>>,
}

impl FastTravel {
    fn sync_step(&mut self, step: (usize, usize)) {
        if self.step != Some(step) {
            self.step = Some(step);
            self.used_markers.clear();
            self.best_remaining = None;
            self.pending = None;
            self.logged_no_marker = None;
            self.missed = None;
        }
    }

    fn should_log_no_marker(&mut self, dest: Place) -> bool {
        let key = (
            dest.space,
            dest.pos.map(|v| (v / 1024.0).floor() as i32),
        );
        if self.logged_no_marker == Some(key) {
            return false;
        }
        self.logged_no_marker = Some(key);
        true
    }

    // [design] Never delay the first scan or the return from an interior.
    // After a miss, avoid repeating all route searches on every walking frame.
    fn should_scan(&mut self, here: Place, goal: Place, world: u32, discoveries: usize) -> bool {
        if here.space != Space::World(world) {
            self.missed = None;
            return false;
        }
        !self.missed.is_some_and(|(start, end, count)| {
            start.space == here.space && end.space == goal.space && discoveries == count
                && distance(start.pos, here.pos) < 1024. && distance(end.pos, goal.pos) < 1024.
        })
    }

    fn may_request(&self, now: f64, grounded: bool) -> bool {
        grounded && now >= self.retry_after
    }

    fn note_used(&mut self, marker: u32) {
        if !self.used_markers.contains(&marker) {
            self.used_markers.push(marker);
        }
    }

    fn note_confirmed(&mut self, marker: u32, remaining: f32) {
        self.note_used(marker);
        if remaining.is_finite() {
            self.best_remaining = Some(self.best_remaining.map_or(remaining, |b| b.min(remaining)));
        }
    }
}

#[derive(bevy::ecs::system::SystemParam)]
pub struct TravelAid<'w> {
    policy: Option<ResMut<'w, FastTravel>>,
    play: Option<Res<'w, nvf_play::PlayWorld>>,
    map: Option<ResMut<'w, DataState>>,
    ask: Option<ResMut<'w, Messages<FastTravelAsk>>>,
    yes: Option<ResMut<'w, Messages<FastTravelConfirmed>>>,
}

fn long_leg(enabled: bool, here: Place, dest: Place, world: u32) -> bool {
    enabled
        && here.space == Space::World(world)
        && dest.space == here.space
        && distance(here.pos, dest.pos) > 61_440.0
}

/// [design] Search backwards from the destination through usable, directed
/// XTELs. Stop at the first outdoor frontier. Prefer the shortest indoor
/// approach at equal depth, independent of the route from the player.
fn travel_approach(
    grid: &fnv_nav::pathgrid::PathGrids, nav: &fnv_nav::NavGraph,
    here: Place, goal: Place, params: &fnv_nav::PathParams, refs: &fnv_sim::RefTable,
) -> Option<(Place, Option<Place>)> {
    let Space::World(origin) = here.space else { return None };
    let root = map_root(refs, origin)?;
    if here.space == goal.space {
        return Some((goal, None));
    }
    let mut incoming = std::collections::HashMap::<_, Vec<_>>::new();
    for (src, dst, edge) in grid.portal_edges(params, nav) {
        if let Some(pos) = edge.door_at {
            incoming.entry(dst).or_default().push((Place { space: src, pos }, edge));
        }
    }
    let mut frontier = vec![(goal, 0.0f32)];
    let mut seen = std::collections::HashSet::new();
    loop {
        let mut next = std::collections::BTreeMap::new();
        let mut exits = Vec::new();
        for (at, cost) in frontier {
            if let Space::World(world) = at.space {
                if map_root(refs, world) == Some(root) {
                    if world == root || world == origin { return Some((at, None)); }
                    // Prefer an actual parent-side gate for a child city. A
                    // marker inside that city remains usable without one.
                    let gate = incoming.get(&at.space).into_iter().flatten()
                        .filter(|(p, _)| p.space == Space::World(root))
                        .min_by(|(_, a), (_, b)| distance(a.arrival, at.pos)
                            .total_cmp(&distance(b.arrival, at.pos)).then(a.door.cmp(&b.door)));
                    return Some((gate.map_or(at, |(p, _)| *p), Some(at)));
                }
                continue;
            }
            for &(src, edge) in incoming.get(&at.space).into_iter().flatten() {
                let total = cost + separation(at, Place { space: at.space, pos: edge.arrival });
                if !total.is_finite() || seen.contains(&edge.door) { continue; }
                if let Space::World(w) = src.space {
                    if map_root(refs, w) == Some(root) {
                        exits.push((total, edge.door, src));
                    }
                } else {
                    let entry = next.entry(edge.door).or_insert((src, total));
                    entry.1 = entry.1.min(total);
                }
            }
        }
        if let Some((cost, _, src)) = exits.into_iter().min_by(|a,b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1))) {
            frontier = vec![(src, cost)];
        } else if next.is_empty() {
            return None;
        } else {
            seen.extend(next.keys().copied());
            frontier = next.into_values().collect();
        }
    }
}

#[cfg(test)]
fn outdoor_goal(
    grid: &fnv_nav::pathgrid::PathGrids, nav: &fnv_nav::NavGraph,
    here: Place, goal: Place, params: &fnv_nav::PathParams, refs: &fnv_sim::RefTable,
) -> Option<Place> {
    travel_approach(grid, nav, here, goal, params, refs).map(|(anchor, _)| anchor)
}

fn map_root(refs: &fnv_sim::RefTable, mut world: u32) -> Option<u32> {
    for _ in 0..=refs.world_parents.len() {
        let Some(parent) = refs.world_parents.get(&FormId(world)) else { return Some(world) };
        world = parent.0;
    }
    None // cyclic parent links
}

fn distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

fn in_world_or_child(refs: &fnv_sim::RefTable, marker_world: u32, world: u32) -> bool {
    map_root(refs, marker_world) == Some(world)
}

fn marker_landing(
    refs: &fnv_sim::RefTable,
    world: u32,
    marker: &nvf_play::pipboy::data::read::Marker,
    game: Option<&Game<'_>>,
) -> Option<Place> {
    if !in_world_or_child(refs, marker.world, world) {
        return None;
    }
    let id = FormId(marker.form);
    let link = game.map_or_else(|| refs.get(id).and_then(|r| r.linked), |g| g.linked_ref(id));
    let Some(landing) = link.and_then(|l| refs.get(l)) else {
        return Some(Place { space: Space::World(marker.world), pos: marker.pos });
    };
    let space = refs.world_of(landing.cell?)?.0;
    in_world_or_child(refs, space, world).then_some(Place { space: Space::World(space), pos: landing.pos })
}

fn route_improves_by(current_len: f32, candidate_len: f32, min_savings: f32) -> bool {
    current_len.is_finite() && candidate_len.is_finite() && candidate_len + min_savings < current_len
}

fn is_direct_child_landing(here: Place, child: Option<Place>, landing: Place) -> bool {
    child.is_some_and(|city| here.space != city.space && landing.space == city.space)
}

// TES4 does not run Pip-Boy DATA preparation. Read authored XMRK flags
// as well as discoveries, just like the native map travel validator.
#[allow(clippy::too_many_arguments)]
fn candidate_markers(
    markers: &[nvf_play::pipboy::data::read::Marker],
    map: &DataState,
    refs: &fnv_sim::RefTable,
    world: u32,
    here: Place,
    dest: Place,
    child: Option<Place>,
    excluded: &[u32],
    best_remaining: Option<f32>,
    script: Option<&nvf_play::script::ScriptState>,
) -> Vec<(f32, u32, Place)> {
    let current_dist = distance(here.pos, dest.pos);
    let game = script.and_then(|s| s.rt.as_ref()).map(|rt| &rt.game);
    let mut out: Vec<_> = markers
        .iter()
        .filter_map(|m| {
            if excluded.contains(&m.form) {
                return None;
            }
            if nvf_play::pipboy::data::eval_marker_visibility(
                script.and_then(|s| s.rt.as_ref()), true, map.is_discovered(m.form), m,
            ) != Some(true) || !nvf_play::pipboy::data::travel::travel_target(map, script, m)
                || game.is_some_and(|g| g.marker_flag_override(FormId(m.form), fnv_game::ext_state::nvse_lu2::MARKER_VISIBLE) == Some(false))
            {
                return None;
            }
            let landing = marker_landing(refs, world, m, game)?;
            // A shared map root does not make sibling cities interchangeable.
            // Compare a child landing with its own entrance, not with the
            // parent-side gate (a mod may use a different coordinate origin).
            let local = match child {
                Some(city) if landing.space == city.space => city,
                Some(_) if landing.space != Space::World(world) => return None,
                _ => dest,
            };
            let direct_child = is_direct_child_landing(here, child, landing);
            let remaining = distance(landing.pos, local.pos);
            if !remaining.is_finite() {
                return None;
            }
            if !direct_child {
                let jump_dist = if child.is_some() && landing.space != here.space {
                    current_dist
                } else {
                    distance(here.pos, landing.pos)
                };
                if jump_dist <= FT_MIN_AWAY_FROM_HERE || jump_dist <= FT_MIN_JUMP_DIST {
                    return None;
                }
                if !route_improves_by(current_dist, remaining, FT_MIN_SAVINGS) {
                    return None;
                }
            }
            if best_remaining.is_some_and(|prev| remaining >= prev) {
                return None;
            }
            Some((remaining, m.form, landing))
        })
        .collect();
    out.sort_by(|a, b| a.0.total_cmp(&b.0));
    out
}

#[cfg(test)]
fn nearest_marker(
    markers: &[nvf_play::pipboy::data::read::Marker],
    map: &DataState,
    refs: &fnv_sim::RefTable,
    world: u32,
    here: Place,
    dest: Place,
    excluded: &[u32],
) -> Option<(f32, u32)> {
    candidate_markers(markers, map, refs, world, here, dest, None, excluded, None, None)
        .into_iter()
        .next()
        .map(|(remaining, form, _)| (remaining, form))
}

/// A portal-chain estimate walks only the first leg. For interiors and child
/// worlds, require a complete directed grid path through the final door.
/// Bound each search like a local approach and compare actual walking costs.
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
fn choose_landing(
    grid: &fnv_nav::pathgrid::PathGrids,
    graph: &fnv_nav::NavGraph,
    sim: &fnv_sim::World<'_>,
    goal: Place,
    params: &fnv_nav::PathParams,
    child: Option<Place>,
    current: f32,
    candidates: Vec<(f32, u32, Place)>,
) -> Option<(f32, u32)> {
    choose_landing_with_game(
        grid,
        graph,
        sim,
        None,
        child.unwrap_or(goal),
        goal,
        params,
        child,
        current,
        candidates,
    )
}

#[allow(clippy::too_many_arguments)]
fn choose_landing_with_game(
    grid: &fnv_nav::pathgrid::PathGrids,
    graph: &fnv_nav::NavGraph,
    sim: &fnv_sim::World<'_>,
    game: Option<&Game<'_>>,
    here: Place,
    goal: Place,
    params: &fnv_nav::PathParams,
    child: Option<Place>,
    current: f32,
    candidates: Vec<(f32, u32, Place)>,
) -> Option<(f32, u32)> {
    let mut viable = candidates
        .into_iter()
        .filter(|&(_, id, _)| sim.present(FormId(id)));
    if child.is_none() && matches!(goal.space, Space::World(_)) {
        return viable.find_map(|(rem, id, landing)| {
            let local = route(grid, landing, goal, params, graph).ok()?;
            route_improves_by(current, local.length, FT_MIN_SAVINGS).then_some((rem, id))
        });
    }
    let mut strict = params.clone();
    strict.open_locked = false;
    strict.max_expanded = strict.max_expanded.min(4999);
    if let Some(inv) = sim
        .peek(FormId::PLAYER_REF)
        .and_then(|p| p.inventory.as_ref())
    {
        strict.keys.extend(inv.iter().map(|(id, _)| id.0));
    }
    viable
        .filter_map(|(_, id, landing)| {
            let direct_child = is_direct_child_landing(here, child, landing);
            // A discovered landing *inside* the requested exterior can
            // shorten a trip even when the last courtyard has no PGRD link.
            // Score the local approach only. The final gap still needs a
            // collision-checked walk after travel, never an assumed portal.
            let path = if landing.space == goal.space && matches!(goal.space, Space::World(_)) {
                grid.local_approach(landing, goal, &strict, graph).ok().filter(|path| {
                    let points = &path.legs[0].points;
                    let Some(&last) = points.iter().rev().nth(1) else { return false };
                    let gap = separation(Place { space: goal.space, pos: last }, goal);
                    gap <= crate::navmesh::MAX_RUNTIME_EXTERIOR_RANGE
                        && grid.same_subspace_places(landing, goal)
                        && gap < distance(landing.pos, goal.pos) * 0.5
                        && path.expanded < strict.max_expanded
                }).or_else(|| grid.route(landing, goal, &strict, graph).ok())
            } else {
                grid.route(landing, goal, &strict, graph).ok()
            }?;
            if path
                .legs
                .iter()
                .filter_map(|leg| leg.door)
                .any(|edge| {
                    game.map_or_else(
                        || sim.locked_against(FormId::PLAYER_REF, FormId(edge.door)),
                        |g| g.door_locked_against_in(sim, FormId::PLAYER_REF, FormId(edge.door)),
                    )
                })
            {
                return None;
            }
            if !path.length.is_finite() {
                return None;
            }
            (direct_child || route_improves_by(current, path.length, FT_MIN_SAVINGS))
                .then_some((path.length, id))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)))
}

/// Decides whether `Action::WaitQuest { field: "stage", value, .. }` has observed
/// the requested stage.
///
/// Exact matches always satisfy the wait across all games. Outside TES4, only exact
/// matches satisfy it. In TES4, `*part` distinguishes a pre-existing historical stage
/// (`0 -> 2`, never satisfied by `stage_done_now` alone) from a stage that transitions
/// through `done` within the same frame during this wait (`0 -> 1`, then `stage_done_now`).
pub fn wait_quest_stage_matched(
    is_oblivion: bool,
    exact_match: bool,
    stage_done_now: bool,
    part: &mut usize,
) -> bool {
    if exact_match {
        return true;
    }
    if !is_oblivion {
        return false;
    }
    match *part {
        0 => {
            *part = if stage_done_now { 2 } else { 1 };
            false
        }
        1 => stage_done_now,
        _ => false,
    }
}

/// Fallback for `TravelAid::request` when an unloaded interior sits behind a
/// non-key-only `XLOC` lock (such as a daytime shop or guild hall whose resident AI
/// unlocks the door only once the city loads).
///
/// Relaxes `filter_player_portals`'s `travel` flag to `false` so pickable or
/// schedule-unlocked doors can identify the **outdoor** city/gate frontier while
/// `key_only_lock`, disabled doors, `parent_activate_only`, `activation_refused`,
/// and non-`DOOR` activators remain hard refusals. Candidate discovered outdoor map
/// markers are scored against `child.unwrap_or(anchor)` using strict `route_params`,
/// never skipping through the locked interior door.
#[allow(clippy::too_many_arguments)]
fn outdoor_frontier_for_unloaded_interior(
    grid: &fnv_nav::pathgrid::PathGrids,
    graph: &fnv_nav::NavGraph,
    game: &Game<'_>,
    sim_world: &fnv_sim::World<'_>,
    refs: &fnv_sim::RefTable,
    script: Option<&nvf_play::script::ScriptState>,
    map: &DataState,
    markers: &[nvf_play::pipboy::data::read::Marker],
    world: u32,
    here: Place,
    original_goal: Place,
    route_params: &fnv_nav::PathParams,
    excluded: &[u32],
    best_remaining: Option<f32>,
) -> Option<(f32, u32, Place)> {
    if !matches!(original_goal.space, Space::Interior(_)) || here.space == original_goal.space {
        return None;
    }
    let mut approach_params = fnv_nav::PathParams {
        open_locked: true,
        ..Default::default()
    };
    filter_player_portals(
        grid,
        graph,
        game,
        sim_world,
        here,
        original_goal,
        &mut approach_params,
        false,
    );
    let (anchor, child) =
        travel_approach(grid, graph, here, original_goal, &approach_params, refs)?;
    let direct = distance(here.pos, anchor.pos);
    if child.is_none() && direct <= FT_MIN_SAVINGS {
        return None;
    }
    let walk = (here.space == anchor.space)
        .then(|| approach(grid, here, anchor, &approach_params, graph));
    let on_map = |place: Place| Place {
        space: Space::World(world),
        ..place
    };
    if child.is_none()
        && !long_leg(true, on_map(here), on_map(anchor), world)
        && !matches!(
            &walk,
            Some(Err(fnv_nav::PathError::Unreachable { expanded: 4999.. }))
        )
        && !walk
            .as_ref()
            .is_some_and(|r| r.as_ref().is_ok_and(|path| path.expanded >= 4999))
    {
        return None;
    }
    let cur_len = walk
        .and_then(Result::ok)
        .map_or(direct, |path| path.length.max(direct));
    let candidates = candidate_markers(
        markers,
        map,
        refs,
        world,
        here,
        anchor,
        child,
        excluded,
        best_remaining,
        script,
    );
    choose_landing_with_game(
        grid,
        graph,
        sim_world,
        Some(game),
        here,
        child.unwrap_or(anchor),
        route_params,
        child,
        cur_len,
        candidates,
    )
    .filter(|(remaining, _)| best_remaining.is_none_or(|prev| *remaining < prev))
    .map(|(remaining, id)| (remaining, id, anchor))
}

/// Selects a fast-travel landing for `TravelAid::request`.
///
/// Matches strictly on `travel_approach`: when a strict unlocked frontier exists,
/// only the primary strict path runs (never falling back on landing failure or
/// distance checks). The unloaded-interior fallback runs only when strict
/// `travel_approach` returns `None` and `original_goal.space` is `Space::Interior(_)`.
#[allow(clippy::too_many_arguments)]
fn select_travel_landing(
    grid: &fnv_nav::pathgrid::PathGrids,
    graph: &fnv_nav::NavGraph,
    game: &Game<'_>,
    sim_world: &fnv_sim::World<'_>,
    refs: &fnv_sim::RefTable,
    script: Option<&nvf_play::script::ScriptState>,
    map: &DataState,
    markers: &[nvf_play::pipboy::data::read::Marker],
    world: u32,
    here: Place,
    original_goal: Place,
    route_params: &fnv_nav::PathParams,
    excluded: &[u32],
    best_remaining: Option<f32>,
) -> Option<(f32, u32, Place)> {
    match travel_approach(grid, graph, here, original_goal, route_params, refs) {
        Some((anchor, child)) => {
            let direct = distance(here.pos, anchor.pos);
            if child.is_none() && direct <= FT_MIN_SAVINGS {
                return None;
            }
            // A capped approach cannot supply a length. The straight-line lower
            // bound still lets us prove a saving against a routed local leg.
            // Child city coordinates share the map frame. Only compare map
            // distances there. A local grid walk still requires the actual space.
            let walk = (here.space == anchor.space)
                .then(|| approach(grid, here, anchor, route_params, graph));
            let on_map = |place: Place| Place {
                space: Space::World(world),
                ..place
            };
            // A short parent-world leg may still save a substantial walk
            // through a city gate. Keep the normal savings tests below.
            if child.is_none()
                && !long_leg(true, on_map(here), on_map(anchor), world)
                && !matches!(
                    &walk,
                    Some(Err(fnv_nav::PathError::Unreachable { expanded: 4999.. }))
                )
                && !walk
                    .as_ref()
                    .is_some_and(|r| r.as_ref().is_ok_and(|path| path.expanded >= 4999))
            {
                return None;
            }
            let cur_len = walk
                .and_then(Result::ok)
                .map_or(direct, |path| path.length.max(direct));
            let candidates = candidate_markers(
                markers,
                map,
                refs,
                world,
                here,
                anchor,
                child,
                excluded,
                best_remaining,
                script,
            );
            choose_landing_with_game(
                grid,
                graph,
                sim_world,
                Some(game),
                here,
                original_goal,
                route_params,
                child,
                cur_len,
                candidates,
            )
            .filter(|(remaining, _)| best_remaining.is_none_or(|prev| *remaining < prev))
            .map(|(remaining, id)| (remaining, id, anchor))
        }
        None => outdoor_frontier_for_unloaded_interior(
            grid,
            graph,
            game,
            sim_world,
            refs,
            script,
            map,
            markers,
            world,
            here,
            original_goal,
            route_params,
            excluded,
            best_remaining,
        ),
    }
}

/// Returns how many hours to wait until `10:00 AM` when `game_hour` falls outside
/// daytime business hours (`[8.5, 19.5)`), or `None` during daytime or non-finite input.
pub fn opening_hours_wait_hours(game_hour: f32) -> Option<u32> {
    if !game_hour.is_finite() {
        return None;
    }
    let hour = game_hour.rem_euclid(24.0);
    if (8.5..19.5).contains(&hour) {
        return None;
    }
    let delta = (10.0 - hour).rem_euclid(24.0);
    Some((delta.ceil() as u32).clamp(1, 16))
}

/// Returns `true` only when no menu, dialogue, or waiting message box is active.
pub fn travel_aid_clear_of_modals(
    in_menu: bool,
    menu_open: bool,
    dialogue_open: bool,
    box_waiting: bool,
) -> bool {
    !in_menu && !menu_open && !dialogue_open && !box_waiting
}

/// Returns `true` only when our walk owns `opening_wait_hours`, the WaitMenu is open
/// or opening (allowing `Some(MENU_SLEEP_WAIT)` only when `wait_menu_open` is true),
/// and no unrelated game menu, waiting message box, overlay, or dialogue is active.
pub fn opening_hours_wait_owns_menu(
    opening_wait_hours: Option<u32>,
    wait_menu_open: bool,
    waiting_since: Option<f64>,
    active_menu: Option<u32>,
    box_waiting: bool,
    overlay_active: bool,
    dialogue_open: bool,
) -> bool {
    let wait_code = u32::from(nvf_play::script::MENU_SLEEP_WAIT);
    let menu_ok = match active_menu {
        None => true,
        Some(code) if code == wait_code => wait_menu_open,
        Some(_) => false,
    };
    opening_wait_hours.is_some()
        && (wait_menu_open || waiting_since.is_some())
        && menu_ok
        && !box_waiting
        && !overlay_active
        && !dialogue_open
}

/// Returns `true` only when a live `LockpickMenu` opened during a walk is bound
/// strictly to `expected_transit_door`, and no unrelated modal, message box,
/// overlay, dialogue, explicit next `PickLock` step, or prior attempt owns it.
#[allow(clippy::too_many_arguments)]
pub fn walk_lockpick_owns_menu(
    active_menu: Option<u32>,
    live_lock_ref: Option<u32>,
    expected_transit_door: Option<u32>,
    box_waiting: bool,
    overlay_active: bool,
    dialogue_open: bool,
    next_step_is_pick_lock: bool,
    already_tried: bool,
) -> bool {
    let Some(door) = expected_transit_door else {
        return false;
    };
    live_lock_ref == Some(door)
        && active_menu == Some(u32::from(nvf_play::lockpick::MENU_LOCKPICK))
        && !box_waiting
        && !overlay_active
        && !dialogue_open
        && !next_step_is_pick_lock
        && !already_tried
}

/// Lifecycle decision for driving a transit-door `LockpickMenu` session during a walk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WalkLockpickAction {
    None,
    Acquire { door: u32, opened_bits: u32 },
    Poll { door: u32, opened_bits: u32 },
    PausedModal,
}

/// Advances the transit-door `LockpickMenu` ownership state machine.
///
/// Once acquired, polling continues even after `live_lock` clears (so `drive_menu`
/// returns its terminal outcome) or switches to a foreign session (so `drive_menu`
/// reports the session change and resets cleanly). Only blocking modals pause polling.
#[allow(clippy::too_many_arguments)]
pub fn walk_lockpick_step(
    active_session: Option<(u32, u32)>,
    active_menu: Option<u32>,
    live_lock: Option<(u32, u32)>,
    expected_transit_door: Option<u32>,
    box_waiting: bool,
    overlay_active: bool,
    dialogue_open: bool,
    next_step_is_pick_lock: bool,
    already_tried: bool,
) -> WalkLockpickAction {
    if let Some((door, opened_bits)) = active_session {
        if box_waiting || overlay_active || dialogue_open {
            return WalkLockpickAction::PausedModal;
        }
        return WalkLockpickAction::Poll { door, opened_bits };
    }
    if let Some((door, opened_bits)) = live_lock {
        if walk_lockpick_owns_menu(
            active_menu,
            Some(door),
            expected_transit_door,
            false, // A waiting box pauses ownership below, never polls through it.
            overlay_active,
            dialogue_open,
            next_step_is_pick_lock,
            already_tried,
        ) {
            if box_waiting {
                return WalkLockpickAction::PausedModal;
            }
            return WalkLockpickAction::Acquire { door, opened_bits };
        }
    }
    WalkLockpickAction::None
}

/// Returns whether a deferred `drive_menu` poll is allowed for the owned transit-door
/// lockpick session.
///
/// Before `drive_menu` latches `MenuProgress::Picking` (both `Ready` and
/// `WaitingForLock`), require the live lock to still match `(owned_door, owned_opened_bits)`
/// so a replacement session cannot be picked under the prior door's ownership. Once
/// `Picking` is latched for `(owned_door, owned_opened_bits)`, keep polling even if
/// `live_lock` clears or switches so `drive_menu` reports its terminal outcome or
/// session-changed error cleanly.
pub fn walk_lockpick_deferred_poll_allowed(
    progress: &MenuProgress,
    owned_door: u32,
    owned_opened_bits: u32,
    live_lock: Option<(u32, u32)>,
) -> bool {
    match progress {
        MenuProgress::Ready | MenuProgress::WaitingForLock(_) => {
            live_lock == Some((owned_door, owned_opened_bits))
        }
        MenuProgress::Picking {
            reference, opened, ..
        } => reference.0 == owned_door && opened.to_bits() == owned_opened_bits,
        _ => false,
    }
}

/// Latches an acquired transit-door lockpick session and consumes `pending_transit_door`
/// so a subsequent replacement lock session on the same door cannot reacquire without
/// a fresh transit-door activation.
pub fn walk_lockpick_begin_session(
    session: &mut Option<(u32, u32)>,
    pending_transit_door: &mut Option<u32>,
    door: u32,
    opened_bits: u32,
) {
    *session = Some((door, opened_bits));
    *pending_transit_door = None;
}

/// Clears both the active transit-door lockpick session and any pending transit door
/// so cancellation cannot immediately reacquire a replacement session.
pub fn walk_lockpick_cancel_ownership(
    session: &mut Option<(u32, u32)>,
    pending_transit_door: &mut Option<u32>,
) {
    *session = None;
    *pending_transit_door = None;
}

/// Outcome of requesting a recovery action for a same-space planner gap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlannerGapDecision {
    Paused,
    StartDodge(i8),
    AllowIntervention,
    Exhausted,
}

/// Tracks playable-frame-gated physical dodge credits and intervention attempts,
/// scoped to a single `(leg, target)` planner gap.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlannerGapRecovery {
    leg: usize,
    target: Option<[f32; 3]>,
    physical_credits: u8,
    dodge_elapsed: f32,
    dodge_side: i8,
    dodge_active: bool,
    intervention_attempts: u8,
}

impl PlannerGapRecovery {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn is_dodging(&self) -> bool {
        self.dodge_active
    }

    pub fn physical_credits(&self) -> u8 {
        self.physical_credits
    }

    pub fn intervention_attempts(&self) -> u8 {
        self.intervention_attempts
    }

    pub fn sync_gap(&mut self, leg: usize, target: [f32; 3]) {
        let changed = match self.target {
            None => true,
            Some(prev) => {
                self.leg != leg
                    || (prev[0] - target[0])
                        .hypot(prev[1] - target[1])
                        .hypot(prev[2] - target[2])
                        > 32.0
            }
        };
        if changed {
            *self = Self {
                leg,
                target: Some(target),
                ..Self::default()
            };
        }
    }

    pub fn step_active_dodge(&mut self, playable: bool, dt: f32) -> Option<(f32, bool)> {
        if !self.dodge_active {
            return None;
        }
        if !playable {
            return Some((0.0, false));
        }
        self.dodge_elapsed += dt.max(0.0);
        if self.dodge_elapsed >= 0.6 {
            self.dodge_active = false;
            self.dodge_elapsed = 0.0;
            self.physical_credits = self.physical_credits.saturating_add(1);
            Some((0.0, true))
        } else {
            Some((f32::from(self.dodge_side), false))
        }
    }

    pub fn begin_or_decide(&mut self, playable: bool) -> PlannerGapDecision {
        if !playable {
            return PlannerGapDecision::Paused;
        }
        if self.physical_credits < 2 {
            let side = if self.physical_credits.is_multiple_of(2) {
                1
            } else {
                -1
            };
            self.dodge_active = true;
            self.dodge_elapsed = 0.0;
            self.dodge_side = side;
            return PlannerGapDecision::StartDodge(side);
        }
        if self.intervention_attempts < 3 {
            PlannerGapDecision::AllowIntervention
        } else {
            PlannerGapDecision::Exhausted
        }
    }

    pub fn note_intervention_attempt(&mut self) {
        self.intervention_attempts = self.intervention_attempts.saturating_add(1);
    }
}

/// Compute a bounded sub-step toward `goal` along the straight segment in the same space
/// without stepping past or inside `stance_buf` from `goal`.
pub fn local_mesh_gap_step_target(
    from: Place,
    goal: Place,
    stance_buf: f32,
    max_step: f32,
    max_leg_dist: f32,
    max_dz: f32,
) -> Option<Place> {
    if from.space != goal.space
        || !from.pos.iter().all(|v| v.is_finite())
        || !goal.pos.iter().all(|v| v.is_finite())
        || !stance_buf.is_finite()
        || stance_buf < 0.0
        || !max_step.is_finite()
        || max_step <= 16.0
        || !max_leg_dist.is_finite()
        || max_leg_dist < max_step
        || !max_dz.is_finite()
        || max_dz < 0.0
    {
        return None;
    }
    let dx = goal.pos[0] - from.pos[0];
    let dy = goal.pos[1] - from.pos[1];
    let dz = goal.pos[2] - from.pos[2];
    let hdist = dx.hypot(dy);
    if !hdist.is_finite()
        || !dz.is_finite()
        || hdist <= 16.0
        // A nearby stacked destination is not a corridor.
        || (hdist <= max_leg_dist && dz.abs() > max_dz)
    {
        return None;
    }
    const STANCE_EPS: f32 = 1.0;
    let usable_h = (hdist - stance_buf - STANCE_EPS).max(0.0);
    if usable_h <= 16.0 {
        return None;
    }
    let mut step_h = usable_h.min(max_step * 0.92);
    let mut t = (step_h / hdist).clamp(0.0, 1.0);
    let step_3d = (dx * t).hypot(dy * t).hypot(dz * t);
    if step_3d > max_step - 2.0 {
        t *= (max_step - 2.0) / step_3d;
        step_h = hdist * t;
    }
    if step_h <= 16.0 || (dz * t).abs() > max_dz {
        return None;
    }
    let pos = [
        from.pos[0] + dx * t,
        from.pos[1] + dy * t,
        from.pos[2] + dz * t,
    ];
    if !pos.iter().all(|v| v.is_finite()) {
        return None;
    }
    let rem_h = (goal.pos[0] - pos[0]).hypot(goal.pos[1] - pos[1]);
    if !rem_h.is_finite()
        || rem_h <= stance_buf
        || !segment_clears_horizontal_radius(from.pos, pos, goal.pos, stance_buf)
    {
        return None;
    }
    Some(Place {
        space: from.space,
        pos,
    })
}

pub const OPENING_HOURS_WAIT_DEADLINE_SECS: f64 = 180.0;

/// Returns `true` only while an owned opening-hours `WaitMenu` wait is within
/// `OPENING_HOURS_WAIT_DEADLINE_SECS` of its finite start timestamp.
pub fn opening_hours_wait_within_deadline(
    opening_wait: Option<(u32, f64)>,
    now: f64,
) -> bool {
    opening_wait.is_some_and(|(_, started)| {
        now.is_finite()
            && started.is_finite()
            && now >= started
            && now - started <= OPENING_HOURS_WAIT_DEADLINE_SECS
    })
}

/// Returns `true` when a `WaitQuest` / `WaitTalk` step has exhausted its budget.
///
/// Outside Oblivion, behavior matches the legacy wall-time limit `base_limit`.
/// In Oblivion under accelerated clocks, both `elapsed_secs > base_limit` and
/// `step_frames >= max_frames` are required unless the hard `cap_secs` ceiling is
/// exceeded. Non-finite inputs (or inverted bounds) fail closed by returning `true`.
pub fn wait_step_budget_exhausted(
    is_oblivion: bool,
    elapsed_secs: f64,
    step_frames: u32,
    max_frames: u32,
    min_secs: f64,
    cap_secs: f64,
) -> bool {
    if !elapsed_secs.is_finite()
        || !min_secs.is_finite()
        || !cap_secs.is_finite()
        || min_secs > cap_secs
    {
        return true;
    }
    let base_limit = (f64::from(max_frames) / 60.0).clamp(min_secs, cap_secs);
    if !is_oblivion {
        return elapsed_secs > base_limit;
    }
    elapsed_secs > cap_secs || (elapsed_secs > base_limit && step_frames >= max_frames)
}

/// Computes the stance clearance radius for assisted navigation steps.
///
/// Non-finite and negative inputs are sanitized to `0.0`. Interaction targets
/// retain at least `near_target`, while pure waypoint walks use only `walk_radius`.
pub fn assisted_stance_radius(has_target: bool, walk_radius: f32, near_target: f32) -> f32 {
    let walk = if walk_radius.is_finite() {
        walk_radius.max(0.0)
    } else {
        0.0
    };
    let near = if near_target.is_finite() {
        near_target.max(0.0)
    } else {
        0.0
    };
    if has_target {
        walk.max(near)
    } else {
        walk
    }
}

/// Returns `true` only when the 2D horizontal segment `from -> to` stays strictly
/// outside `radius` from `goal` along its entire length.
pub fn segment_clears_horizontal_radius(
    from: [f32; 3],
    to: [f32; 3],
    goal: [f32; 3],
    radius: f32,
) -> bool {
    if !from.iter().all(|v| v.is_finite())
        || !to.iter().all(|v| v.is_finite())
        || !goal.iter().all(|v| v.is_finite())
        || !radius.is_finite()
        || radius < 0.0
    {
        return false;
    }
    let ab = (to[0] - from[0], to[1] - from[1]);
    let ag = (goal[0] - from[0], goal[1] - from[1]);
    let ab_len_sq = ab.0 * ab.0 + ab.1 * ab.1;
    if !ab_len_sq.is_finite() {
        return false;
    }
    let t = if ab_len_sq <= f32::EPSILON {
        0.0
    } else {
        ((ag.0 * ab.0 + ag.1 * ab.1) / ab_len_sq).clamp(0.0, 1.0)
    };
    let closest = [from[0] + ab.0 * t, from[1] + ab.1 * t];
    let min_hdist = (goal[0] - closest[0]).hypot(goal[1] - closest[1]);
    min_hdist.is_finite() && min_hdist > radius
}

/// Selects a short forward recovery target along `pts[next_idx..=max_idx]`.
///
/// Pass 1 returns the first finite corridor vertex within `(24.0, step_len]` (3D)
/// that satisfies `max_dz` and whose swept segment from `feet` strictly clears
/// `stance_buf` from `final_goal`.
/// Pass 2 sub-steps along the validated leg `feet -> pts[next_idx]` when that
/// vertex lies beyond `step_len` or is the excluded final goal with a
/// known stance. Leave at least 24 units of the segment to walk.
#[allow(clippy::too_many_arguments)]
pub fn corridor_short_step_candidate(
    feet: [f32; 3],
    pts: &[[f32; 3]],
    next_idx: usize,
    max_idx: usize,
    step_len: f32,
    max_dz: f32,
    stance_buf: f32,
    final_goal: Option<[f32; 3]>,
) -> Option<([f32; 3], usize)> {
    if !feet.iter().all(|v| v.is_finite())
        || !step_len.is_finite()
        || step_len <= 24.0
        || !max_dz.is_finite()
        || max_dz < 0.0
        || !stance_buf.is_finite()
        || stance_buf < 0.0
        || !final_goal.is_none_or(|g| g.iter().all(|v| v.is_finite()))
        || next_idx >= pts.len()
        || max_idx >= pts.len()
    {
        return None;
    }
    let clears_goal = |pos: [f32; 3]| {
        final_goal.is_none_or(|g| segment_clears_horizontal_radius(feet, pos, g, stance_buf))
    };

    // The last point is excluded, but the approach to it is still a
    // validated segment. Leave the endpoint and at least 24u for walking.
    let final_segment = next_idx > max_idx;
    if final_segment && (final_goal.is_none() || next_idx != max_idx + 1 || next_idx + 1 != pts.len()) {
        return None;
    }
    for (offset, &pt) in pts[next_idx..max_idx + 1].iter().enumerate() {
        if !pt.iter().all(|v| v.is_finite()) {
            continue;
        }
        let d3 = (pt[0] - feet[0])
            .hypot(pt[1] - feet[1])
            .hypot(pt[2] - feet[2]);
        if d3 > 24.0 && d3 <= step_len && (pt[2] - feet[2]).abs() <= max_dz && clears_goal(pt) {
            return Some((pt, next_idx + offset));
        }
    }

    let pt = pts[next_idx];
    if !pt.iter().all(|v| v.is_finite()) {
        return None;
    }
    let dx = pt[0] - feet[0];
    let dy = pt[1] - feet[1];
    let dz = pt[2] - feet[2];
    let d3 = dx.hypot(dy).hypot(dz);
    if d3.is_finite() && (final_segment || d3 > step_len) {
        let step_d = (step_len * 0.92).min(d3 - 24.0);
        if step_d <= 24.0 {
            return None;
        }
        let t = step_d / d3;
        let cand = [feet[0] + dx * t, feet[1] + dy * t, feet[2] + dz * t];
        if cand.iter().all(|v| v.is_finite())
            && (cand[2] - feet[2]).abs() <= max_dz
            && (cand[0] - feet[0])
                .hypot(cand[1] - feet[1])
                .hypot(cand[2] - feet[2])
                <= step_len
            && clears_goal(cand)
        {
            return Some((cand, next_idx));
        }
    }
    None
}

/// Bounded BFS (max depth 4 spaces) from an interior space to the nearest reachable
/// exterior (`Space::World(_)`) exit arrival, respecting refused, disabled, and locked doors.
pub fn nearest_exterior_exit_goal(
    grid: &fnv_nav::pathgrid::PathGrids,
    nav: &fnv_nav::NavGraph,
    here: Place,
    params: &fnv_nav::PathParams,
) -> Option<Place> {
    if !matches!(here.space, Space::Interior(_)) {
        return None;
    }
    const MAX_DEPTH: usize = 4;
    let mut edge_params = params.clone();
    edge_params.through_disabled = false;
    edge_params.owned_doors.clear();

    let mut visited = std::collections::HashSet::new();
    visited.insert(here.space);
    let mut frontier: Vec<(Space, f32)> = vec![(here.space, 0.0)];

    for depth in 0..MAX_DEPTH {
        let mut world_exits: Vec<(f32, u32, Place)> = Vec::new();
        let mut next_candidates: Vec<(f32, u32, Space)> = Vec::new();
        for (space, parent_hop1_dist) in frontier {
            for (dst, edge) in grid.outgoing(space, &edge_params, nav) {
                if params.refused_doors.contains(&edge.door)
                    || nav.disabled_doors.contains(&edge.door)
                {
                    continue;
                }
                if let Some(lock) = nav.door_locks.get(&edge.door) {
                    if !params.open_locked && !lock.key.is_some_and(|k| params.keys.contains(&k)) {
                        continue;
                    }
                }
                let hop1_dist = if depth == 0 {
                    edge.door_at.map_or(f32::INFINITY, |p| {
                        separation(here, Place { space: here.space, pos: p })
                    })
                } else {
                    parent_hop1_dist
                };
                if matches!(dst, Space::World(_)) {
                    world_exits.push((
                        hop1_dist,
                        edge.door,
                        Place {
                            space: dst,
                            pos: edge.arrival,
                        },
                    ));
                } else if !visited.contains(&dst) {
                    next_candidates.push((hop1_dist, edge.door, dst));
                }
            }
        }
        if let Some((_, _, place)) = world_exits
            .into_iter()
            .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)))
        {
            return Some(place);
        }
        next_candidates.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        let mut next_frontier = Vec::new();
        for (hop1_dist, _, dst) in next_candidates {
            if visited.insert(dst) {
                next_frontier.push((dst, hop1_dist));
            }
        }
        if next_frontier.is_empty() {
            break;
        }
        frontier = next_frontier;
    }
    None
}

impl TravelAid<'_> {
    pub fn ready(&self) -> bool {
        self.policy.is_some()
    }

    pub fn is_enabled(&self) -> bool {
        self.policy.is_some()
    }

    pub fn request(
        &mut self,
        (step, now, grounded): ((usize, usize), f64, bool),
        here: Place,
        dest: Place,
        script: &nvf_play::script::ScriptState,
        sim: &nvf_play::sim::SimState,
        nav: Option<(&fnv_nav::pathgrid::PathGrids, &fnv_nav::NavGraph)>,
    ) -> bool {
        let (Some(policy), Some(map), Some(ask), Some(yes), Some(rt)) = (
            self.policy.as_deref_mut(),
            self.map.as_deref_mut(),
            self.ask.as_deref_mut(),
            self.yes.as_deref_mut(),
            script.rt.as_ref(),
        ) else {
            return false;
        };
        policy.sync_step(step);
        if let Some((id, waited, rem)) = policy.pending {
            match map.popup.as_ref().map(|p| &p.ask) {
                Some(Ask::Travel(target)) if *target == id => {
                    map.popup = None;
                    policy.pending = None;
                    if !grounded {
                        return false;
                    }
                    policy.note_confirmed(id, rem);
                    yes.write(FastTravelConfirmed(id));
                    info!("pilot: confirmed fast travel to {:?}", FormId(id));
                    return true;
                }
                Some(Ask::Refused) => {
                    // [design] Walk or defend during the cooldown, including across steps.
                    policy.retry_after = now + 8.;
                    policy.pending = None;
                    policy.note_used(id);
                    warn!(
                        "pilot: native fast travel refused for {:?}: {:?}",
                        FormId(id),
                        map.popup.take()
                    );
                }
                _ if waited < 30 => {
                    policy.pending = Some((id, waited.saturating_add(1), rem));
                    return true;
                }
                _ => {
                    policy.pending = None;
                    policy.note_used(id);
                    warn!(
                        "pilot: fast travel popup timed out for {:?}",
                        FormId(id)
                    );
                }
            }
        }
        if !rt.game.is_oblivion() || map.has_popup() {
            return false;
        }
        let Space::World(world) = here.space else {
            return false;
        };
        let revision = (sim.world.presence_serial(), sim.world.lock_serial(), rt.game.minimal_use_serial);
        if policy.portal_revision != revision {
            policy.portal_revision = revision;
            policy.missed = None;
        }
        let discoveries = map.discovered().len();
        if !policy.should_scan(here, dest, world, discoveries) {
            return false;
        }
        let Some((grid, graph)) = nav else { return false };
        let mut route_params = fnv_nav::PathParams {
            open_locked: true,
            ..Default::default()
        };
        let original_goal = dest;
        if dest.space != here.space {
            // ScriptState holds a standby world outside with_world. Use the
            // live simulation for enable parents, deleted refs, keys and locks.
            filter_player_portals(grid, graph, &rt.game, &sim.world, here, dest, &mut route_params, true);
        }
        let Some(world) = map_root(sim.refs, world) else { return false };
        let Some(play) = self.play.as_deref() else {
            return false;
        };
        let markers = policy.markers.get_or_insert_with(|| {
            nvf_play::pipboy::data::read::markers(play.0.lo, play.0.schema, sim.refs)
        });
        let chosen = select_travel_landing(
            grid,
            graph,
            &rt.game,
            &sim.world,
            sim.refs,
            Some(script),
            map,
            markers,
            world,
            here,
            original_goal,
            &route_params,
            &policy.used_markers,
            policy.best_remaining,
        );
        let Some((remaining, id, _dest)) = chosen else {
            policy.missed = Some((here, original_goal, discoveries));
            let marker_count = markers.len();
            if policy.used_markers.is_empty() && policy.should_log_no_marker(original_goal) {
                warn!(
                    "pilot: no eligible marker among {marker_count} markers for {:?}, walking",
                    original_goal
                );
            }
            return false;
        };
        if !policy.may_request(now, grounded) {
            return false;
        }
        info!(
            "pilot: requesting fast travel to {:?}, {remaining:.0} units left to walk",
            FormId(id)
        );
        policy.pending = Some((id, 0, remaining));
        ask.write(FastTravelAsk(id));
        true
    }
}

#[test]
fn marker_travel_requires_opt_in_and_long_tamriel_leg() {
    let here = Place {
        space: Space::World(7),
        pos: [0.0; 3],
    };
    let mut dest = Place {
        space: here.space,
        pos: [61_440.0, 0.0, 0.0],
    };
    assert!(!long_leg(true, here, dest, 7));
    dest.pos[0] += 1.0;
    assert!(!long_leg(
        App::new().world().contains_resource::<FastTravel>(),
        here,
        dest,
        7
    ));
    assert!(long_leg(true, here, dest, 7));
    assert!(!long_leg(true, here, dest, 8));
    dest.space = Space::Interior(7);
    assert!(!long_leg(true, here, dest, 7));
}

/// Only a resolved, active key-only lock is a hard denial. The simulation
/// resolves the paired source, the player's live key inventory, and TES4
/// faction-authorized unkeyed `RequiresKey` door access.
pub fn requires_missing_key(g: &Game<'_>, door: u32) -> bool {
    let id = FormId(door);
    g.is_oblivion()
        && g.door_locked_against(FormId::PLAYER_REF, id)
        && key_only_lock(&g.world, id)
        && !regional::script_may_unlock_on_activate(g, &g.world, id)
}

fn key_only_lock(world: &fnv_sim::World<'_>, id: FormId) -> bool {
    world.lock_of(id).is_some_and(|lock| {
        fnv_game::lockpick::Level::of_for_game(lock.level, true)
            == fnv_game::lockpick::Level::RequiresKey
    })
}

/// [hypothesis] Prefer another route when activation may lock a door.
/// Only the running script can establish whether its condition passes.
pub fn script_locked_without_key(g: &Game<'_>, door: u32) -> bool {
    if !g.is_oblivion() { return false; }
    if requires_missing_key(g, door) { return true; }
    let id = FormId(door);
    activation_may_lock(g, &g.world, id)
}

fn activation_may_lock(g: &Game<'_>, world: &fnv_sim::World<'_>, id: FormId) -> bool {
    let Some(script) = g.ref_script(id) else {
        return false;
    };
    let Some(unit) = g.data.script(script) else {
        return false;
    };
    if !unit.has_block(fnv_game::game::event::ON_ACTIVATE) {
        return false;
    }
    let has_key = |k: FormId| {
        world.peek(FormId::PLAYER_REF)
            .and_then(|s| s.inventory.as_ref())
            .is_some_and(|inv| inv.count(k) > 0)
    };
    let missing_key = unit.unit.refs.iter().any(|slot| match *slot {
        fnv_script::unit::RefSlot::Form(k) => {
            g.world.forms.sig(FormId(k)) == Some(*b"KEYM") && !has_key(FormId(k))
        }
        _ => false,
    });
    if !missing_key {
        return false;
    }
    let mut calls = std::collections::BTreeMap::new();
    let activation = fnv_script::ir::Program {
        blocks: unit.program.blocks.iter().filter(|b| b.event == fnv_game::game::event::ON_ACTIVATE).cloned().collect(),
        ..Default::default()
    };
    fnv_game::intro::calls(&activation, &mut calls);
    ["GetItemCount", "Lock"].iter().all(|name| g.data.table.by_name(name).is_some_and(|op| calls.contains_key(&op)))
}

/// A forced search may approach a pickable door, but cannot erase a hard denial.
pub fn exclude_unusable_oblivion_doors(
    grid: &fnv_nav::pathgrid::PathGrids,
    nav: &fnv_nav::NavGraph,
    g: &Game<'_>,
    from: Place,
    goal: Place,
    pending: &[(u32, u32)],
    params: &mut fnv_nav::PathParams,
) {
    if !g.is_oblivion() {
        exclude_disabled(grid, nav, &g.world, pending, params);
        return;
    }
    filter_player_portals(grid, nav, g, &g.world, from, goal, params, false);
}

/// Resolve live admission once for the forward portal chain and the reverse
/// travel search. Keep dormant edges in PathGrids so scripts can reopen them.
/// A prospective map landing must not rely on picking a lock after the jump.
#[allow(clippy::too_many_arguments)]
fn filter_player_portals(
    grid: &fnv_nav::pathgrid::PathGrids,
    nav: &fnv_nav::NavGraph,
    game: &Game<'_>,
    world: &fnv_sim::World<'_>,
    from: Place,
    goal: Place,
    params: &mut fnv_nav::PathParams,
    travel: bool,
) {
    let secondary = player_portal_policy(grid, nav, game, world, from, goal, params, travel);
    // Match NavGraph's Minimal Use rule. Only relax preferences when there
    // is no ordinary way through. Hard refusals survive every retry.
    if !secondary.is_empty() {
        let mut ordinary = params.clone();
        ordinary.refused_doors.extend(&secondary);
        if crate::navmesh::find_portal_chain(grid, nav, from, goal, &ordinary).is_some() {
            params.refused_doors.extend(secondary);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn player_portal_policy(
    grid: &fnv_nav::pathgrid::PathGrids,
    nav: &fnv_nav::NavGraph,
    game: &Game<'_>,
    world: &fnv_sim::World<'_>,
    from: Place,
    goal: Place,
    params: &mut fnv_nav::PathParams,
    travel: bool,
) -> Vec<u32> {
    let all = fnv_nav::PathParams {
        open_locked: true,
        through_disabled: true,
        through_minimal_use: true,
        ..Default::default()
    };
    let mut secondary = Vec::new();
    for (_, _, edge) in grid.portal_edges(&all, nav) {
        let id = FormId(edge.door);
        let Some(placed) = world.placed.get(id) else {
            params.refused_doors.push(edge.door);
            continue;
        };
        let locked = game.door_locked_against_in(world, FormId::PLAYER_REF, id);
        let script_unlocks = locked
            && key_only_lock(world, id)
            && regional::script_may_unlock_on_activate(game, world, id);
        // A landing need not link back, but an authored XTEL must still
        // resolve. An ACTI with XTEL has no default door activation.
        if !world.present(id)
            || placed.teleport.is_some_and(|tp| !world.present(tp.door))
            || world.forms.sig(placed.base) != Some(*b"DOOR")
            || placed.parent_activate_only
            || game.activation_refused(id)
            || game.player_interaction_disabled(id)
            || (locked && (travel || (key_only_lock(world, id) && !script_unlocks)))
        {
            params.refused_doors.push(edge.door);
            continue;
        }
        if !locked && (nav.door_locks.contains_key(&edge.door)
            || nav.door_locks.contains_key(&edge.to_door))
        {
            params.owned_doors.push(edge.door);
        }
        if from.space == goal.space {
            continue;
        }
        let minimal = game.extra.get(&id).and_then(|e| e.minimal_use).unwrap_or_else(|| {
            nav.minimal_use_doors.contains(&edge.door)
                || world.forms.get(placed.base).is_some_and(|base| {
                    matches!(&base.data, fnv_sim::forms::BaseData::Door(d) if d.minimal_use)
                })
        });
        let scripted = activation_may_lock(game, world, id) || script_unlocks;
        if travel && scripted {
            params.refused_doors.push(edge.door);
        } else if scripted || (minimal && !params.through_minimal_use) {
            secondary.push(edge.door);
        }
    }
    // Evaluate non-portal hinged doors indexed in `nav.door_locks` using the exact
    // same live authorization check so faction-authorized hinges (which stay physically
    // locked by design) are admitted while unauthorized/script-locked hinges stay blocked.
    for &door in nav.door_locks.keys() {
        let id = FormId(door);
        let Some(placed) = world.placed.get(id) else {
            continue;
        };
        if placed.teleport.is_some() || world.forms.sig(placed.base) != Some(*b"DOOR") {
            continue;
        }
        let locked = game.door_locked_against_in(world, FormId::PLAYER_REF, id);
        if !world.present(id)
            || placed.parent_activate_only
            || game.activation_refused(id)
            || game.player_interaction_disabled(id)
            || (locked
                && (travel
                    || (key_only_lock(world, id)
                        && !regional::script_may_unlock_on_activate(game, world, id))))
        {
            if !params.refused_doors.contains(&door) {
                params.refused_doors.push(door);
            }
        } else if !locked && !params.owned_doors.contains(&door) {
            params.owned_doors.push(door);
        }
    }
    secondary
}

/// Computes desired swim pitch (radians, positive up / negative down) so the Oblivion
/// pilot dives smoothly toward underwater targets (e.g. `ToothintheSeaRef 0003C166`
/// `927u` below Niben Bay's surface) instead of hovering horizontally at `pitch = 0`.
pub fn swim_pitch_for_target(feet: [f32; 3], target: [f32; 3], swimming: bool) -> f32 {
    if !swimming {
        return 0.0;
    }
    let dz = target[2] - feet[2];
    if dz.abs() <= 24.0 {
        return 0.0;
    }
    let hdist = distance(feet, target).max(1.0);
    dz.atan2(hdist).clamp(-1.35, 1.35)
}

/// Goal radius for Oblivion `Follower` so high `--speed` runs never orbit a 1-unit point
/// for 90s (`MG-ending` step 5 near-goal stall) while still staying inside interact reach.
#[inline]
pub fn oblivion_goal_radius(step_radius: f32, is_switch: bool) -> f32 {
    if is_switch {
        16.0
    } else {
        step_radius.clamp(24.0, 96.0)
    }
}

/// Slows the pilot to walking pace near the final waypoint so high-speed (`--speed 16`)
/// steps do not overshoot and orbit around the goal.
#[inline]
pub fn should_walk_slow_near_goal(to_target: f32, is_last_point: bool) -> bool {
    is_last_point && to_target < 96.0
}

/// Include untouched, initially disabled portals as well as script changes.
/// SE08OrderFringeDoorREF overlaps SE01Door1REF at exactly the same position.
pub fn exclude_disabled(
    grid: &fnv_nav::pathgrid::PathGrids,
    nav: &fnv_nav::NavGraph,
    world: &fnv_sim::World,
    pending: &[(u32, u32)],
    params: &mut fnv_nav::PathParams,
) {
    let all = fnv_nav::PathParams { open_locked: true, through_disabled: true, ..Default::default() };
    for (_, _, id) in grid.portals(&all, nav) {
        if world.is_enabled(FormId(id)) == Ok(false) && !pending.iter().any(|&(_, d)| d == id) {
            params.refused_doors.push(id);
        }
    }
}

/// [design] Plan XTELs first. Later legs are estimates until the player lands.
pub fn route(
    grid: &fnv_nav::pathgrid::PathGrids,
    from: Place,
    goal: Place,
    params: &fnv_nav::PathParams,
    nav: &fnv_nav::NavGraph,
) -> Result<fnv_nav::Path, fnv_nav::PathError> {
    let (chain_opt, expanded) =
        crate::navmesh::find_portal_chain_with_stats(grid, nav, from, goal, params);
    let Some(mut chain) = chain_opt else {
        let all_params = fnv_nav::PathParams {
            open_locked: true,
            through_disabled: true,
            ..Default::default()
        };
        let usable_out = grid.outgoing(from.space, params, nav).count();
        let raw_out = grid
            .portals(&all_params, nav)
            .filter(|(p, _, _)| p.space == from.space)
            .count();
        let raw_in = grid
            .portals(&all_params, nav)
            .filter(|(_, dst, _)| *dst == goal.space)
            .count();
        debug!(
            "pilot route: no portal chain {:?} -> {:?} (expanded={expanded}, usable_out={usable_out}, raw_out={raw_out}, raw_in={raw_in})",
            from.space,
            goal.space
        );
        return Err(fnv_nav::PathError::Unreachable { expanded });
    };
    compare_world_gates(grid, nav, from, goal, params, &mut chain);
    // Two interiors can have several reciprocal loads on separate floors.
    // A cheap return-only exit on another component must not hide the
    // reachable door. As with every portal, replan on the loaded landing.
    if let [(dst, first)] = chain.as_mut_slice() {
        if matches!((from.space, *dst), (Space::Interior(_), Space::Interior(_))) {
            crate::navmesh::bridge::reachable_exit(grid, nav, from, *dst, first, params);
        }
    }
    let next = |i: usize| chain.get(i).and_then(|(_, d)| d.door_at).unwrap_or(goal.pos);
    let target = Place { space: from.space, pos: next(0) };
    // The space-level chain is empty for a local hatch. Local approach
    // ignores XTEL and may append an unreachable goal to its nearest point.
    // Never accept that chord across levels when the grid has a distinct
    // goal floor (128 is the interior PGRD snap tolerance).
    let walk = approach(grid, from, target, params, nav);
    if from.space == goal.space && matches!(from.space, Space::Interior(_)) {
        let retry = match &walk {
            Err(fnv_nav::PathError::Unreachable { .. }) => grid.outgoing(from.space, params, nav)
                .any(|(dst, _)| dst == from.space),
            Ok(path) => path.legs.last().and_then(|leg| leg.points.iter().rev().nth(1))
                .is_some_and(|p| (p[2] - goal.pos[2]).abs() > 128.)
                && grid.nearest_connected_in_space(goal, 1024.)
                    .is_some_and(|p| (p.pos[2] - goal.pos[2]).abs() <= 128.),
            _ => false,
        };
        if retry {
            // Search snapped door edges with the caller's full access policy,
            // restricting this retry to the original interior.
            let mut local = params.clone();
            local.refused_doors.extend(grid.outgoing(from.space, params, nav)
                .filter_map(|(dst, d)| (dst != from.space).then_some(d.door)));
            return grid.route(from, goal, &local, nav);
        }
    }
    let mut path = match walk {
        Ok(path) => path,
        Err(err) if !chain.is_empty() && !grid.same_subspace_places(from, target) => {
            return reroute_isolated_exit(grid, nav, from, goal, params, chain[0].1.door, err);
        }
        Err(err) => return Err(err),
    };
    for (i, &(space, door)) in chain.iter().enumerate() {
        path.legs[i].door = Some(door);
        let end = next(i + 1);
        path.length += separation(Place { space, pos: door.arrival }, Place { space, pos: end });
        path.legs.push(fnv_nav::Leg {
            space, points: vec![door.arrival, end], door: None,
            corridor: vec![], door_stops: vec![], hops: vec![],
        });
    }
    Ok(path)
}

/// A straight-line estimate behind a city wall can hide a long walk around
/// water or cliffs. Compare parallel gates using both local PGRD legs before
/// the pilot queues the crossing, including when starting inside a building.
fn compare_world_gates(
    grid: &fnv_nav::pathgrid::PathGrids,
    nav: &fnv_nav::NavGraph,
    mut at: Place,
    goal: Place,
    params: &fnv_nav::PathParams,
    chain: &mut [(Space, fnv_nav::graph::DoorEdge)],
) {
    for i in 0..chain.len() {
        let (space, current) = chain[i];
        if matches!((at.space, space), (Space::World(_), Space::World(_))) {
            let end = Place {
                space,
                pos: chain
                    .get(i + 1)
                    .and_then(|(_, d)| d.door_at)
                    .unwrap_or(goal.pos),
            };
            let gates = || {
                grid.outgoing(at.space, params, nav)
                    .filter(|(dst, d)| *dst == space && d.door_at.is_some())
            };
            if gates().nth(1).is_some() {
                let best = gates()
                    .filter_map(|(_, door)| {
                        let locked = crate::navmesh::portal_locked(nav, params, door);
                        if locked && !params.open_locked {
                            return None;
                        }
                        let exit = Place {
                            space: at.space,
                            pos: door.door_at?,
                        };
                        let landing = Place {
                            space,
                            pos: door.arrival,
                        };
                        let before = approach(grid, at, exit, params, nav).ok()?;
                        let after = approach(grid, landing, end, params, nav).ok()?;
                        Some((locked, before.length + after.length, door))
                    })
                    .min_by(|a, b| {
                        a.0.cmp(&b.0)
                            .then(a.1.total_cmp(&b.1))
                            .then(a.2.door.cmp(&b.2.door))
                    });
                chain[i].1 = best.map_or(current, |(_, _, door)| door);
            }
        }
        at = Place {
            space,
            pos: chain[i].1.arrival,
        };
    }
}

/// [design] Only pay for replanning when a static chain starts across an
/// unreachable subspace boundary. Check every replacement leg to avoid
/// committing the player to an exit that fails on the next landing.
fn reroute_isolated_exit(
    grid: &fnv_nav::pathgrid::PathGrids,
    nav: &fnv_nav::NavGraph,
    from: Place,
    goal: Place,
    params: &fnv_nav::PathParams,
    exit: u32,
    original: fnv_nav::PathError,
) -> Result<fnv_nav::Path, fnv_nav::PathError> {
    let mut blocked = vec![(0, exit)];
    // [design] Bound repeated graph searches on broken plugin networks.
    'retry: for _ in 0..16 {
        let (Some(chain), _) = crate::navmesh::portal_chain_avoiding(
            grid, nav, from, goal, params, &blocked,
        ) else { break };
        let mut at = from;
        let mut via = 0;
        let mut path: Option<fnv_nav::Path> = None;
        for (space, door) in chain {
            let Some(pos) = door.door_at else { return Err(original) };
            let Ok(mut walk) = approach(grid, at, Place { space: at.space, pos }, params, nav) else {
                blocked.push((via, door.door));
                continue 'retry;
            };
            walk.legs[0].door = Some(door);
            if let Some(path) = &mut path {
                path.length += walk.length;
                path.expanded += walk.expanded;
                path.legs.extend(walk.legs);
            } else {
                path = Some(walk);
            }
            at = Place { space, pos: door.arrival };
            via = door.door;
        }
        if let Some(mut path) = path {
            let last = approach(grid, at, goal, params, nav)?;
            path.length += last.length;
            path.expanded += last.expanded;
            path.goal_snap = last.goal_snap;
            path.legs.extend(last.legs);
            return Ok(path);
        }
    }
    Err(original)
}

pub(crate) fn approach(
    grid: &fnv_nav::pathgrid::PathGrids, from: Place, goal: Place,
    params: &fnv_nav::PathParams, nav: &fnv_nav::NavGraph,
) -> Result<fnv_nav::Path, fnv_nav::PathError> {
    let (mut start, mut end) = (from, goal);
    // [design] Retry missing exterior endpoints via nearest connected node, AND bridge
    // ungridded interior entrance alcoves (`NoTriangle { which: "start" }`, e.g.
    // `ImperialSewerSystemSE` `Interior(614954)` at `1189u` from nearest PGRD node or
    // `124u` from its exit door) while preserving ClassicPgrd's faithful `NoTriangle`
    // contract on far off-grid interior goal spots.
    let mut path = loop {
        match grid.local_approach(start, end, params, nav) {
            Err(e @ fnv_nav::PathError::NoTriangle { which, .. }) => {
                // Direct short-range door/goal reach inside an ungridded alcove (e.g. 124.6u
                // to exit door 0x000C50A5 in ImperialSewerSystemSE): no PGRD snap needed,
                // while strictly respecting TES4 `SBSP` SubSpace isolation!
                if from.space == goal.space
                    && separation(from, goal) <= 320.0
                    && fnv_nav::pathgrid::PathGrids::segment_respects_subspaces(
                        grid.subspaces_in(from.space),
                        from.pos,
                        goal.pos,
                    )
                {
                    return Ok(fnv_nav::Path {
                        legs: vec![fnv_nav::Leg {
                            space: from.space,
                            points: vec![from.pos, goal.pos],
                            corridor: Vec::new(),
                            door: None,
                            door_stops: Vec::new(),
                            hops: Vec::new(),
                        }],
                        length: separation(from, goal),
                        expanded: 0,
                        start_snap: 0.0,
                        goal_snap: 0.0,
                    });
                }
                let point = match which {
                    "start" if start == from => &mut start,
                    "goal" if end == goal => &mut end,
                    _ => return Err(e),
                };
                if matches!(point.space, Space::Interior(_)) {
                    // Only bridge ungridded interior start landings within a realistic hall
                    // span (`<= 2048u`), preserving `NoTriangle` on far off-grid interior goals.
                    if which != "start" {
                        return Err(e);
                    }
                    *point = grid.nearest_connected_in_space(*point, 2048.0).ok_or(e)?;
                } else {
                    *point = grid
                        .nearest_point_any(*point)
                        .or_else(|| {
                            exterior_snap(
                                *point,
                                grid.enabled_points().filter(|&q| {
                                    grid.segment_respects_subspaces_places(*point, q)
                                }),
                            )
                        })
                        .ok_or(e)?;
                }
            }
            result => break result?,
        }
    };
    if start != from {
        path.legs[0].points[0] = from.pos;
        path.start_snap = separation(start, from);
        path.length += path.start_snap;
    }
    if end != goal {
        *path.legs.last_mut().unwrap().points.last_mut().unwrap() = goal.pos;
        path.goal_snap = separation(end, goal);
        path.length += path.goal_snap;
    }
    Ok(path)
}

/// Collects regular openable (non-secret) `DOOR` reference FormIDs currently loaded in
/// `phys` so `Hybrid` LOS string-pulling and `RuntimeNavMesh` baking route cleanly up to
/// and through interior/exterior doorways while keeping secret walls solid until activated.
pub fn collect_openable_doors(game: &Game<'_>, phys: &nvf_play::phys::PhysState) -> Vec<u32> {
    collect_openable_doors_from_refs(game, phys.ref_cell.keys().copied())
}

/// Borrow-friendly variant of [`collect_openable_doors`] for callers holding `phys` separately.
pub fn collect_openable_doors_from_refs(
    game: &Game<'_>,
    loaded_refs: impl IntoIterator<Item = u32>,
) -> Vec<u32> {
    if !game.is_oblivion() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for ref_id in loaded_refs {
        let Some(r) = game.world.placed.get(FormId(ref_id)) else {
            continue;
        };
        if game.world.forms.sig(r.base) == Some(*b"DOOR")
            && game.world.is_enabled(FormId(ref_id)) == Ok(true)
            && !game.door_locked_against(FormId::PLAYER_REF, FormId(ref_id))
            && game.ref_script(FormId(ref_id)).is_none()
            && !game.parent_activate_only(FormId(ref_id))
            && !game.activation_refused(FormId(ref_id))
        {
            out.push(ref_id);
        }
    }
    out.sort_unstable();
    out
}

/// Plans an Oblivion pilot route using the currently active [`crate::nav::OblivionNavMode`],
/// returning `(Path, route_source_tag)` and emitting telemetry on the active backend.
///
/// When `nav_cache` is `None`, automatically shares the process-wide
/// [`crate::navmesh::with_shared_nav_cache`] instance.
#[allow(clippy::too_many_arguments)]
pub fn route_with_mode(
    grid: &fnv_nav::pathgrid::PathGrids,
    from: Place,
    goal: Place,
    params: &fnv_nav::PathParams,
    nav: &fnv_nav::NavGraph,
    phys: &mut nvf_play::phys::PhysState,
    nav_cache: Option<&mut crate::navmesh::OblivionRuntimeNavCache>,
    exclude_refs: &[u32],
) -> Result<(RouteProgress, &'static str), RouteFailure> {
    let mode = crate::nav::current_oblivion_nav_mode();
    let res = match nav_cache {
        Some(cache) => route_for_mode(mode, grid, from, goal, params, nav, phys, Some(cache), exclude_refs),
        None => crate::navmesh::with_shared_nav_cache(|cache| {
            route_for_mode(mode, grid, from, goal, params, nav, phys, Some(cache), exclude_refs)
        }),
    };
    if let Ok((ref path, src)) = res {
        let pts: usize = path.legs.iter().map(|l| l.points.len()).sum();
        info!(
            "oblivion nav: mode={} source={} space={:?} legs={} pts={} dist={:.0}",
            mode.cli_name(),
            src,
            from.space,
            path.legs.len(),
            pts,
            path.length
        );
    }
    let (path, source) = res?;
    if mode == crate::nav::OblivionNavMode::Hybrid {
        let mut queue = PlannedPortalQueue::default();
        let progress = routing::executable(&mut queue, path, from, goal, grid, params, phys, exclude_refs)?;
        return Ok((progress, source));
    }
    Ok((RouteProgress::Complete(path), source))
}

// [design] A nearest grid point can be on the balcony above a stair
// landing. Reattach only to one of the next two authored points, never
// the unsnapped goal. Require continuous body clearance to the new join.
fn rejoin_stair_descent(
    grid: &fnv_nav::pathgrid::PathGrids,
    path: &mut fnv_nav::Path,
    phys: &mut nvf_play::phys::PhysState,
) {
    let Some(leg) = path.legs.first_mut() else { return };
    let Some(p) = phys.player.as_ref().map(|c| c.params) else { return };
    let [feet, seed, ..] = leg.points.as_slice() else { return };
    let rise = seed[2] - feet[2];
    if !matches!(leg.space, Space::Interior(_))
        || rise <= p.stair_step_height.max(p.step_height)
        || rise <= distance(*feet, *seed) * p.max_slope_deg.to_radians().tan()
        || !leg.door_stops.is_empty() || !leg.hops.is_empty()
    {
        return;
    }
    let start = Place { space: leg.space, pos: *feet };
    for i in 2..leg.points.len().saturating_sub(1).min(4) {
        let next = Place { pos: leg.points[i], ..start };
        let join = separation(start, next);
        if next.pos[2] >= feet[2] || join > fnv_nav::path::SNAP_RADIUS
            || !grid.segment_respects_subspaces_places(start, next)
            || !safe_walk(phys, *feet, next.pos)
        {
            continue;
        }
        let old: f32 = leg.points[..=i].windows(2)
            .map(|pair| Vec3::from_array(pair[0]).distance(pair[1].into())).sum();
        path.length = (path.length - old).max(0.) + join;
        path.start_snap = join;
        leg.points.drain(1..i);
        break;
    }
}

// [design] An exterior grid can sit on a deck above the player. Connect
// nearby banks through loaded water without changing the authored graph.
fn swim_route(
    grid: &fnv_nav::pathgrid::PathGrids,
    phys: &mut nvf_play::phys::PhysState,
    from: Place,
    goal: Place,
) -> Option<fnv_nav::Path> {
    let Space::World(world) = from.space else {
        return None;
    };
    if goal.space != from.space
        || world != phys.worldspace
        || phys.space != nvf_play::phys::cells::Space::Exterior
        || !phys.ready_at(goal.pos)
        || distance(from.pos, goal.pos) > fnv_world::CELL_SIZE * 2.
    {
        return None;
    }
    let p = phys.player.as_ref()?.params;
    let surface = phys.world.water_surface_for(goal.pos)?;
    let float = surface - p.float_depth;
    if goal.pos[2] > surface + p.height * 0.5 || from.pos[2] > surface + p.stair_step_height {
        return None;
    }
    let filter = player_filter(phys);
    let same_space = |a, b| {
        grid.segment_respects_subspaces_places(Place { pos: a, ..from }, Place { pos: b, ..from })
    };
    let wet = |phys: &nvf_play::phys::PhysState, at| {
        phys.ready_at(at) && phys.world.water_surface_for(at) == Some(surface)
    };
    let directions = || (0..12).map(|i| (i as f32 * std::f32::consts::FRAC_PI_6).sin_cos());
    let deep = |phys: &mut nvf_play::phys::PhysState, at: [f32; 3]| {
        let origin = [at[0], at[1], surface.max(at[2]) + p.step_height];
        phys.world
            .queries_no_hitvol()
            .ray(
                origin,
                [0., 0., -1.],
                origin[2] - surface + p.wade_depth,
                &filter,
            )
            .is_none()
    };
    // Sample to wading depth in short spokes. Only keep an entry or
    // exit connected by the same floor and capsule checks as walking.
    let bank = |phys: &mut nvf_play::phys::PhysState, at: [f32; 3]| {
        if !wet(phys, at) {
            return None;
        }
        if at[2] <= surface - p.swim_depth || deep(phys, at) {
            return Some([at[0], at[1], at[2].min(float)]);
        }
        let foot = supported(phys, at, p.step_height, p.height)?;
        if at == from.pos && (foot[2] - at[2]).abs() > p.stair_step_height {
            return None;
        }
        for (x, y) in directions() {
            for n in 1..=64 {
                let d = n as f32 * 24.;
                let pt = [at[0] + x * d, at[1] + y * d, float];
                if !wet(phys, pt) {
                    break;
                }
                if deep(phys, pt) {
                    if same_space(at, pt) && safe_walk(phys, foot, pt) {
                        return Some(pt);
                    }
                    break;
                }
            }
        }
        None
    };
    // Keep ordinary short walks on the same bank. There must be a
    // distinct swimming leg rather than two walks to the same waterline.
    let start = bank(phys, from.pos)?;
    let end = bank(phys, goal.pos)?;
    if distance(start, end) < p.radius * 2. {
        return None;
    }
    let clear = |phys: &mut nvf_play::phys::PhysState, a: [f32; 3], b: [f32; 3]| {
        let steps = (distance(a, b) / 64.).ceil().max(1.) as usize;
        same_space(a, b)
            && (0..=steps).all(|n| {
                wet(
                    phys,
                    Vec3::from_array(a)
                        .lerp(b.into(), n as f32 / steps as f32)
                        .to_array(),
                )
            })
            && phys
                .world
                .queries_no_hitvol()
                .sweep_capsule(a, b, p.radius, p.height, &filter)
                .is_none()
    };
    // A pier or boulder may obstruct the straight swim at either bank.
    let turns = |phys: &mut nvf_play::phys::PhysState, at: [f32; 3]| {
        std::iter::once(at)
            .chain(directions().filter_map(|(x, y)| {
                let pt = [at[0] + x * 512., at[1] + y * 512., at[2]];
                clear(phys, at, pt).then_some(pt)
            }))
            .collect::<Vec<_>>()
    };
    let mut points = vec![from.pos, start];
    if !clear(phys, start, end) {
        let a = turns(phys, start);
        let b = turns(phys, end);
        let (a, b) = a
            .iter()
            .flat_map(|&x| b.iter().map(move |&y| (x, y)))
            .find(|&(x, y)| clear(phys, x, y))?;
        points.extend([a, b]);
    }
    points.extend([end, goal.pos]);
    points.dedup_by(|a, b| distance(*a, *b) < 1.);
    if points.len() < 2 {
        return None;
    }
    Some(fnv_nav::Path {
        length: points
            .windows(2)
            .map(|w| Vec3::from_array(w[0]).distance(w[1].into()))
            .sum(),
        legs: vec![fnv_nav::Leg {
            space: from.space,
            points,
            corridor: vec![],
            door: None,
            door_stops: vec![],
            hops: vec![],
        }],
        expanded: 0,
        start_snap: 0.,
        goal_snap: 0.,
    })
}

/// Keep authored edges in Classic mode, but retry a blocked interior
/// approach with live player-width clearance. Do not turn a failed search
/// into a direct chord, remove a collider, or skip a door stop.
fn clear_interior_route(
    grid: &fnv_nav::pathgrid::PathGrids,
    nav: &fnv_nav::NavGraph,
    params: &fnv_nav::PathParams,
    phys: &mut nvf_play::phys::PhysState,
    path: &mut fnv_nav::Path,
) {
    use fnv_nav::pathgrid::EdgePolicy;
    let [leg] = path.legs.as_slice() else { return };
    let Space::Interior(_) = leg.space else {
        return;
    };
    if leg.door.is_some()
        || !leg.door_stops.is_empty()
        || !leg.hops.is_empty()
        || leg.points.len() < 4
        || phys.world.fixed_bounds().is_none()
    {
        return;
    }
    let Some(p) = phys.player.as_ref().map(|c| c.params) else {
        return;
    };
    let filter = player_filter(phys);
    let queries = phys.world.queries_no_hitvol();
    let blocked = |a: [f32; 3], b: [f32; 3]| {
        let lift = p.stair_step_height.max(p.step_height);
        let raise = |v: [f32; 3]| [v[0], v[1], v[2] + lift];
        // Test level edges at torso height. A stair riser isn't a wall.
        (a[2] - b[2]).abs() <= p.skin + 1.0
            && distance(a, b) > p.skin
            && queries
                .sweep_capsule(
                    raise(a),
                    raise(b),
                    p.radius + p.skin,
                    p.height - lift,
                    &filter,
                )
                .is_some()
    };
    let points = &leg.points;
    // Leave the off-grid joins (notably the interaction endpoint) alone.
    if !points[1..points.len() - 1]
        .windows(2)
        .any(|pair| blocked(pair[0], pair[1]))
    {
        return;
    }
    let mut local = params.clone();
    local.doors = false;
    local.max_expanded = local.max_expanded.min(4999);
    let at = |pos| Place {
        space: leg.space,
        pos,
    };
    let Ok(mut alternate) = grid.find_path_with_policy(
        at(points[0]),
        at(points[points.len() - 1]),
        &local,
        nav,
        |a, b| {
            if blocked(a.pos, b.pos) {
                EdgePolicy::Block
            } else {
                EdgePolicy::Allow
            }
        },
    ) else {
        return;
    };
    let replacement = &alternate.legs[0].points;
    if replacement
        .windows(2)
        .all(|pair| safe_walk(phys, pair[0], pair[1]))
    {
        alternate.goal_snap = path.goal_snap;
        *path = alternate;
    }
}

/// A load door's pivot can be above its usable surface. Keep the pivot for
/// facing, but validate the walk to the last anchor and the interaction there
/// separately. The return XTEL must put us on this floor, not a balcony.
fn valid_exterior_approach(
    grid: &fnv_nav::pathgrid::PathGrids,
    from: Place,
    goal: Place,
    path: &mut fnv_nav::Path,
    phys: &mut nvf_play::phys::PhysState,
    exclude: &[u32],
) -> bool {
    let first = &path.legs[0];
    let subs = grid.subspaces_in(from.space);
    let valid = |phys: &mut _, points: &[_], end| {
        crate::steering::verified_exterior_links(
            Some(phys), from.pos, points, end, exclude, subs, Some((grid, from.space)),
        )
    };
    let end = first.door.and_then(|d| d.door_at).unwrap_or(goal.pos);
    if valid(phys, &first.points, end) {
        return true;
    }
    if first.door.is_none() {
        return matches!(
            first.points.as_slice(),
            [approach @ .., anchor, last]
                if *last == goal.pos
                    && crate::steering::deferred_unloaded_goal_snap(
                        phys, grid, from.space, *anchor, goal.pos, subs,
                    )
                    && valid(phys, approach, *anchor)
        );
    }
    let (Some(door), Some(dest), [approach @ .., anchor, pivot]) =
        (first.door, path.legs.get(1), first.points.as_slice())
    else {
        return false;
    };
    let Some(landing) = grid.reciprocal_landing(from.space, dest.space, door) else {
        return false;
    };
    if door.door_at != Some(*pivot) || !valid(phys, approach, *anchor) {
        return false;
    }
    // Keep the authored transfer and the validated prefix. A projected
    // stand replaces only the terminal walking point. If unavailable,
    // retain the existing test for direct contact from the anchor.
    if crate::navmesh::bridge::door_component_connected(grid, from, Place { space: from.space, pos: *anchor }) {
        if let Some(stand) = crate::navmesh::bridge::exterior_door_stand(
            phys, grid, Place { space: from.space, pos: *pivot }, FormId(door.door), landing, *anchor,
        ) {
            *path.legs[0].points.last_mut().unwrap() = stand.pos;
            return true;
        }
    }
    let run = distance(*anchor, *pivot);
    if !(64.0..CITY_GATE_MAX_DZ).contains(&(pivot[2] - anchor[2]))
        || (landing[2] - anchor[2]).abs() > 64.
        || !(1.0..=DOOR_APPROACH_RUN).contains(&run)
        || !phys.ready_at(*anchor) || !phys.ready_at(*pivot)
        || !fnv_nav::pathgrid::PathGrids::segment_respects_subspaces(subs, *anchor, *pivot)
        || !fnv_nav::pathgrid::PathGrids::segment_respects_subspaces(subs, *anchor, landing)
        || !crate::steering::los_walkable_clear(phys, *anchor, landing, exclude)
    {
        return false;
    }
    let mut filter = crate::steering::static_nav_filter(&[], &[]);
    filter.no_dynamic = false;
    // Require the first chest-height hit within activation range to be
    // this leaf. A clear ray under a balcony is insufficient.
    let eye = [anchor[0], anchor[1], anchor[2] + 60.];
    let dir = [(pivot[0] - anchor[0]) / run, (pivot[1] - anchor[1]) / run, 0.];
    phys.world.queries_no_hitvol().ray(eye, dir, 128., &filter).is_some_and(|hit| {
        matches!(hit.owner, fnv_phys::Owner::Ref { form_id, .. } if form_id == door.door)
    })
}

mod routing;
pub mod motion_trace;
mod traversal;
pub use traversal::{LinkAction, Traversal};
pub(crate) mod regional;
pub use routing::{check_water, moving_actor_pose, BlockCause, RouteFailure, RouteProgress, TargetMotion};
pub(crate) mod exterior;
mod joins;
pub use exterior::ExteriorTravel;
use exterior::{road_prefix, terrain_alternate, terrain_traverse};

/// Deterministic mode-explicit version of [`route_with_mode`] for head-to-head tests and trials.
#[allow(clippy::too_many_arguments)]
pub fn route_for_mode(
    mode: crate::nav::OblivionNavMode,
    grid: &fnv_nav::pathgrid::PathGrids,
    from: Place,
    goal: Place,
    params: &fnv_nav::PathParams,
    nav: &fnv_nav::NavGraph,
    phys: &mut nvf_play::phys::PhysState,
    nav_cache: Option<&mut crate::navmesh::OblivionRuntimeNavCache>,
    exclude_refs: &[u32],
) -> Result<(fnv_nav::Path, &'static str), RouteFailure> {
    route_local(mode, grid, from, goal, params, nav, phys, nav_cache, exclude_refs, None)
}

#[allow(clippy::too_many_arguments)]
fn route_local(
    mode: crate::nav::OblivionNavMode,
    grid: &fnv_nav::pathgrid::PathGrids,
    from: Place,
    goal: Place,
    params: &fnv_nav::PathParams,
    nav: &fnv_nav::NavGraph,
    phys: &mut nvf_play::phys::PhysState,
    mut nav_cache: Option<&mut crate::navmesh::OblivionRuntimeNavCache>,
    exclude_refs: &[u32],
    exit: Option<PlannedPortalStep>,
) -> Result<(fnv_nav::Path, &'static str), RouteFailure> {
    let allowed = routing::exclusions(exclude_refs, params);
    let exclude_refs = allowed.as_ref();
    use crate::nav::OblivionNavMode;
    let (mut path, source) = match mode {
        OblivionNavMode::ClassicPgrd => {
            let walk = route(grid, from, goal, params, nav);
            match swim_route(grid, phys, from, goal) {
                Some(path) if !walk.as_ref().is_ok_and(|w| w.length <= path.length) => Ok((path, "swim")),
                _ => walk.map(|p| (p, "classic_pgrd")).map_err(RouteFailure::Native),
            }
        }
        OblivionNavMode::Hybrid | OblivionNavMode::RuntimeNavMesh
            if crate::navmesh::bridge::submerged(phys, from, goal) =>
        {
            crate::navmesh::bridge::dive(grid, nav, from, goal, params, phys)
                .map(|p| (p, "swim_bridge"))
                .ok_or(RouteFailure::NoValidApproach { which: "goal", at: goal.pos })
        }
        OblivionNavMode::Hybrid => 'hybrid: {
            let has_phys = phys.world.fixed_bounds().is_some();
            if has_phys {
                if let Some(step) = exit {
                    if let Some(direct) = routing::direct_door_in_reach(
                        grid, nav, from, phys, step.door, step.to_space, params,
                    ) {
                        break 'hybrid Ok((direct, "hybrid_door_reach"));
                    }
                }
            }
            match route(grid, from, goal, params, nav) {
                Ok(mut path) => {
                    if matches!(from.space, Space::World(_)) {
                        if has_phys
                            && routing::trim_path_to_direct_door(
                                grid, nav, from, phys, &mut path, params,
                            )
                        {
                            break 'hybrid Ok((path, "hybrid_door_reach"));
                        }
                        let valid = |p: &mut fnv_nav::Path, phys: &mut nvf_play::phys::PhysState| {
                            // A queued exit is still a real XTEL. Supply the paired
                            // landing to the same stance validator as an unqueued
                            // path, retaining only the verified walking points.
                            let attach = exit.filter(|_| p.legs.len() == 1 && p.legs[0].door.is_none());
                            if let Some(step) = attach {
                                p.legs[0].door = Some(step.door);
                                p.legs.push(fnv_nav::Leg {
                                    space: step.to_space, points: vec![step.door.arrival],
                                    corridor: vec![], door: None, door_stops: vec![], hops: vec![],
                                });
                            }
                            let valid = valid_exterior_approach(grid, from, goal, p, phys, exclude_refs)
                                || (crate::navmesh::bridge::repair_grade(phys, grid, p, params)
                                    && valid_exterior_approach(grid, from, goal, p, phys, exclude_refs));
                            if attach.is_some() {
                                p.legs.pop();
                                p.legs[0].door = None;
                            }
                            valid
                        };
                        if !valid(&mut path, phys) && !crate::navmesh::repair_exterior_slope(
                            &mut path, from, goal, phys, exclude_refs, grid.subspaces_in(from.space),
                            params.max_expanded,
                        ) {
                            // Search actual edges, including permitted XTELs that
                            // leave and re-enter the same world on a different island.
                            path = match routing::strict_retry(grid, nav, from, goal, params, |retry| {
                                if has_phys
                                    && routing::trim_path_to_direct_door(
                                        grid, nav, from, phys, retry, params,
                                    )
                                {
                                    return true;
                                }
                                valid(retry, phys)
                            }) {
                                Ok(path) => path,
                                Err(e) => {
                                    // Preserve a failed seed join independently of the
                                    // strict search's component rejection.
                                    if let Some(pair) = path.legs[0].points.get(..2) {
                                        if phys.ready_at(pair[0]) && phys.ready_at(pair[1])
                                            && !crate::steering::verified_exterior_links(Some(phys),
                                                pair[0], &[], pair[1], exclude_refs,
                                                grid.subspaces_in(from.space), Some((grid, from.space)))
                                        {
                                            debug!("invalid start connector, retry: {e:?}");
                                            break 'hybrid Err(RouteFailure::connector([pair[0], pair[1]], e));
                                        }
                                    }
                                    break 'hybrid Err(e);
                                }
                            };
                        }
                    }
                    if has_phys {
                        if let Some(leg0) = path.legs.first_mut() {
                            if leg0.space == from.space {
                                let leg0_subs = grid.subspaces_in(from.space);
                                if leg0.points.len() > 2 {
                                    leg0.points = crate::steering::shortcut_waypoints_in_subspaces(
                                        phys,
                                        &leg0.points,
                                        exclude_refs,
                                        leg0_subs,
                                    );
                                }
                                // Proactive first-leg obstacle validation (`Hybrid` RC-7):
                                // inspect the first ~800u of `leg0` against live collision and
                                // splice a local tiled RuntimeNavMesh detour immediately if a
                                // furniture/counter/rock obstacle blocks a static PGRD leg,
                                // while strictly respecting `SBSP` SubSpace boundaries!
                                let allow_local_phys = matches!(from.space, Space::Interior(_))
                                    || distance(from.pos, goal.pos)
                                        <= crate::navmesh::MAX_RUNTIME_EXTERIOR_RANGE;
                                if allow_local_phys && !leg0.points.is_empty() {
                                    if let Some(cache) = nav_cache.as_deref_mut() {
                                        let deferred = cache.total_budget_deferrals;
                                        splice_blocked_pilot_leg0(
                                            from.space,
                                            from.pos,
                                            &mut leg0.points,
                                            phys,
                                            cache,
                                            exclude_refs,
                                            leg0_subs,
                                        );
                                        if crate::navmesh::planning_door()
                                            && cache.total_budget_deferrals != deferred
                                        {
                                            return Err(RouteFailure::Pending("door connector tile"));
                                        }
                                    }
                                }
                                path.length = path
                                    .legs
                                    .iter()
                                    .flat_map(|l| l.points.windows(2))
                                    .map(|w| separation(
                                        Place { space: from.space, pos: w[0] },
                                        Place { space: from.space, pos: w[1] },
                                    ))
                                    .sum();
                            }
                        }
                    }
                    if let Some(alt) = terrain_alternate(&path, grid, nav, from, goal, params, phys, exclude_refs) {
                        Ok((alt, "terrain_alternate"))
                    } else {
                        crate::navmesh::bridge::support_first_leg(phys, grid, from, params, &mut path);
                        Ok((path, "hybrid"))
                    }
                }
                Err(err @ (fnv_nav::PathError::NoTriangle { .. } | fnv_nav::PathError::Unreachable { .. })) => {
                    hybrid_off_grid_bridge(
                        grid,
                        from,
                        goal,
                        params,
                        nav,
                        phys,
                        nav_cache.as_deref_mut(),
                        exclude_refs,
                        err,
                    )
                }
                Err(err) => Err(err.into()),
            }
        }.or_else(|err| {
            if matches!(err, RouteFailure::Pending(_)) { return Err(err); }
            crate::navmesh::bridge::reconnect(grid, nav, from, goal, params, phys)
                .map(|p| (p, "hybrid_rejoin")).ok_or(err)
        }),
        OblivionNavMode::RuntimeNavMesh if matches!(from.space, Space::World(_))
            && from.space == goal.space && grid.same_subspace_places(from, goal)
            && distance(from.pos, goal.pos) <= crate::navmesh::MAX_RUNTIME_EXTERIOR_RANGE
            && !params.open_locked && !params.through_disabled && nav_cache.is_some() => {
            // Separate native success, pending and failure before any macro fallback.
            // The latter must pass the same exterior checks as a Hybrid leg.
            let cache = nav_cache.as_deref_mut().expect("runtime cache checked");
            let before = cache.total_budget_deferrals;
            let result = cache.route_in_space_in_subspaces(from.space, from.pos, goal.pos, phys,
                exclude_refs, params.max_expanded.min(60_000), grid.subspaces_in(from.space));
            if cache.total_budget_deferrals != before {
                return Err(RouteFailure::Pending("runtime exterior bake"));
            }
            match result {
                Ok(r) => Ok((fnv_nav::Path {
                    legs: vec![fnv_nav::Leg { space: from.space, points: r.points, corridor: vec![],
                        door: None, door_stops: vec![], hops: vec![] }],
                    length: r.length, expanded: r.expanded, start_snap: r.start_snap, goal_snap: r.goal_snap,
                }, "runtime_navmesh")),
                Err(native) => return route_local(OblivionNavMode::Hybrid, grid, from, goal, params,
                    nav, phys, nav_cache, exclude_refs, exit).map_err(|e| match e {
                        RouteFailure::Pending(_) => e,
                        e => RouteFailure::RuntimeMiss {
                            native, fallback: Box::new(e.classify(params.max_expanded.min(4999))),
                        },
                    }),
            }
        }
        OblivionNavMode::RuntimeNavMesh => {
            let has_phys = phys.world.fixed_bounds().is_some();
            nav_cache
                .as_deref_mut()
                .filter(|_| has_phys)
                .and_then(|cache| cache.route_multi_space(grid, nav, from, goal, params, phys, exclude_refs).ok())
                .map_or_else(|| route(grid, from, goal, params, nav).map(|p| (p, "classic_pgrd")), Ok)
                .map_err(RouteFailure::Native)
        }
    }?;
    if mode == OblivionNavMode::ClassicPgrd {
        rejoin_stair_descent(grid, &mut path, phys);
        clear_interior_route(grid, nav, params, phys, &mut path);
    }
    if !params.refused_doors.is_empty() {
        check_refused_leg(
            mode,
            &mut path,
            phys,
            grid,
            nav,
            params,
            nav_cache,
            exclude_refs,
        )?;
    }
    Ok((path, source))
}

#[allow(clippy::too_many_arguments)]
fn hybrid_off_grid_bridge(
    grid: &fnv_nav::pathgrid::PathGrids,
    from: Place,
    goal: Place,
    params: &fnv_nav::PathParams,
    nav: &fnv_nav::NavGraph,
    phys: &mut nvf_play::phys::PhysState,
    nav_cache: Option<&mut crate::navmesh::OblivionRuntimeNavCache>,
    exclude_refs: &[u32],
    orig_err: fnv_nav::PathError,
) -> Result<(fnv_nav::Path, &'static str), RouteFailure> {
    let has_phys = phys.world.fixed_bounds().is_some();
    if from.space == goal.space {
        let subspaces = grid.subspaces_in(from.space);
        let same_sub = fnv_nav::pathgrid::PathGrids::same_subspace(subspaces, from.pos, goal.pos);
        let horiz = distance(from.pos, goal.pos);
        let allow_local_phys =
            matches!(from.space, Space::Interior(_)) || horiz <= crate::navmesh::MAX_RUNTIME_EXTERIOR_RANGE;
        // 1. Direct clear physics line-of-sight bridge (zero PGRD required, bounded in exteriors,
        //    and strictly honoring `SBSP` SubSpace ownership — an `SBSP` is a navigation
        //    constraint even on an open physics floor!).
        if has_phys
            && allow_local_phys
            && fnv_nav::pathgrid::PathGrids::segment_respects_subspaces(subspaces, from.pos, goal.pos)
            && crate::steering::los_walkable_clear(phys, from.pos, goal.pos, exclude_refs)
        {
            let len = separation(from, goal);
            return Ok((
                fnv_nav::Path {
                    legs: vec![fnv_nav::Leg {
                        space: from.space,
                        points: vec![from.pos, goal.pos],
                        corridor: Vec::new(),
                        door: None,
                        door_stops: Vec::new(),
                        hops: Vec::new(),
                    }],
                    length: len,
                    expanded: 0,
                    start_snap: 0.0,
                    goal_snap: 0.0,
                },
                "hybrid",
            ));
        }
        // 2. Local RuntimeNavMesh bridge around obstacles/pillars/stairs when PGRD is broken,
        //    strictly respecting `SBSP` SubSpace boundaries on both endpoints and edges.
        if has_phys && allow_local_phys && same_sub {
            if let Some(cache) = nav_cache {
                // Use the player-sized solver (including its ramp recovery).
                // Only a deferral inside this call can make this query pending.
                let before = cache.total_budget_deferrals;
                let result = cache.route_in_space_in_subspaces(
                    from.space, from.pos, goal.pos, phys, exclude_refs, 24_000, subspaces,
                );
                if result.is_err() && cache.total_budget_deferrals != before {
                    return Err(RouteFailure::Pending("local tile bake"));
                }
                if let Ok(res) = result {
                    return Ok((
                        fnv_nav::Path {
                            legs: vec![fnv_nav::Leg {
                                space: from.space,
                                points: res.points,
                                corridor: Vec::new(),
                                door: None,
                                door_stops: Vec::new(),
                                hops: Vec::new(),
                            }],
                            length: res.length,
                            expanded: res.expanded,
                            start_snap: res.start_snap,
                            goal_snap: res.goal_snap,
                        },
                        "hybrid",
                    ));
                }
            }
        }
        // 3. Extended interior PGRD snap bridge (nearest connected node with full segment
        //    clearance against all `SBSP` volumes) when start/goal lies off-grid.
        if matches!(orig_err, fnv_nav::PathError::NoTriangle { .. }) {
            let s_snap = grid
                .nearest_point_in_space(from, 1536.0)
                .or_else(|| grid.nearest_point_any(from))
                .filter(|&s| {
                    fnv_nav::pathgrid::PathGrids::segment_respects_subspaces(
                        subspaces, from.pos, s.pos,
                    )
                })
                .unwrap_or(from);
            let g_snap = grid
                .nearest_point_in_space(goal, 1536.0)
                .or_else(|| grid.nearest_point_any(goal))
                .filter(|&g| {
                    fnv_nav::pathgrid::PathGrids::segment_respects_subspaces(
                        subspaces, goal.pos, g.pos,
                    )
                })
                .unwrap_or(goal);
            if s_snap != from || g_snap != goal {
                if let Ok(mut path) = route(grid, s_snap, g_snap, params, nav) {
                    if s_snap != from {
                        path.legs[0].points.insert(0, from.pos);
                        path.start_snap = separation(from, s_snap);
                    }
                    if g_snap != goal {
                        path.legs.last_mut().unwrap().points.push(goal.pos);
                        path.goal_snap = separation(g_snap, goal);
                    }
                    path.length += path.start_snap + path.goal_snap;
                    return Ok((path, "hybrid"));
                }
            }
        }
        return Err(orig_err.into());
    }

    // Cross-space off-grid bridge: find portal chain and bridge Leg 0 from off-grid `from.pos`
    // to the first load door using live physics LOS / RuntimeNavMesh.
    if let Some(cache) = nav_cache {
        if has_phys {
            if let Ok((path, _)) = cache.route_multi_space(grid, nav, from, goal, params, phys, exclude_refs) {
                return Ok((path, "hybrid"));
            }
        }
    }
    if crate::navmesh::find_portal_chain_with_stats(grid, nav, from, goal, params).0.is_none() {
        return Err(RouteFailure::NoTransition { from: from.space, to: goal.space });
    }
    Err(orig_err.into())
}

/// Proactively validates the first `~800u` of a `Hybrid` pilot leg against live collision
/// and splices a local tiled `RuntimeNavMesh` detour when a static `PGRD` segment cuts
/// through furniture, counters, or cluttered geometry, while strictly honoring `SBSP`
/// SubSpace boundaries [design].
fn splice_blocked_pilot_leg0(
    space: Space,
    from: [f32; 3],
    points: &mut Vec<[f32; 3]>,
    phys: &mut nvf_play::phys::PhysState,
    cache: &mut crate::navmesh::OblivionRuntimeNavCache,
    exclude_refs: &[u32],
    subspaces: &[fnv_nav::pathgrid::SubSpaceVolume],
) {
    const CHECK_HORIZON: f32 = 800.0;
    const REJOIN_HORIZON: f32 = 960.0;
    let mut prev = from;
    let mut accum = 0.0_f32;
    let mut blocked_idx: Option<usize> = None;
    for (idx, &pt) in points.iter().enumerate() {
        // Never overwrite an authored cross-`SBSP` PGRD segment with a local mesh splice.
        if !fnv_nav::pathgrid::PathGrids::same_subspace(subspaces, from, pt) {
            break;
        }
        let seg_len = distance(prev, pt);
        if seg_len > 8.0
            && !crate::steering::capsule_corridor_clear(phys, prev, pt, 22.0, 128.0, exclude_refs)
        {
            blocked_idx = Some(idx);
            break;
        }
        accum += seg_len;
        prev = pt;
        if accum >= CHECK_HORIZON {
            break;
        }
    }
    let Some(first_blocked) = blocked_idx else {
        return;
    };
    let mut rejoin_idx = first_blocked;
    while rejoin_idx + 1 < points.len()
        && distance(from, points[rejoin_idx]) < 120.0
        && fnv_nav::pathgrid::PathGrids::same_subspace(subspaces, from, points[rejoin_idx + 1])
    {
        rejoin_idx += 1;
    }
    while rejoin_idx + 1 < points.len()
        && distance(from, points[rejoin_idx + 1]) <= REJOIN_HORIZON
        && fnv_nav::pathgrid::PathGrids::same_subspace(subspaces, from, points[rejoin_idx + 1])
    {
        let cand = points[rejoin_idx];
        let next = points[rejoin_idx + 1];
        if crate::steering::capsule_corridor_clear(phys, cand, next, 22.0, 128.0, exclude_refs) {
            break;
        }
        rejoin_idx += 1;
    }
    let rejoin_target = points[rejoin_idx];
    if !fnv_nav::pathgrid::PathGrids::same_subspace(subspaces, from, rejoin_target) {
        return;
    }
    if let Ok(detour) = cache.route_in_space_with_policy_in_subspaces(
        space,
        from,
        rejoin_target,
        phys,
        exclude_refs,
        &[],
        18_000,
        subspaces,
    ) {
        if !detour.points.is_empty() {
            let mut spliced = detour.points;
            if rejoin_idx + 1 < points.len() {
                spliced.extend_from_slice(&points[rejoin_idx + 1..]);
            }
            *points = spliced;
        }
    }
}

/// Collects live positions of nearby living non-player actors (`NPC_`/`CREA`) within `max_dist`
/// of `around` from the loaded game world so Pilot whisker steering cleanly sidesteps crowds.
pub fn collect_nearby_living_actors(
    game: &Game<'_>,
    around: [f32; 3],
    max_dist: f32,
) -> Vec<[f32; 3]> {
    if !game.is_oblivion() || !max_dist.is_finite() || max_dist <= 0.0 {
        return Vec::new();
    }
    let max_sq = max_dist * max_dist;
    let mut seen = std::collections::BTreeSet::new();
    let mut out = Vec::new();
    let candidates = game
        .loaded_cells
        .iter()
        .filter_map(|c| game.world.placed.by_cell.get(c))
        .flat_map(|refs| refs.iter().copied())
        .chain(game.extra.keys().copied());
    for id in candidates {
        if id == FormId::PLAYER_REF || !seen.insert(id) {
            continue;
        }
        let base = game
            .world
            .placed
            .get(id)
            .map(|p| p.base)
            .or_else(|| game.world.peek(id).map(|s| s.base));
        let Some(base) = base else { continue };
        if !matches!(game.world.forms.sig(base), Some([b'N', b'P', b'C', b'_'] | [b'C', b'R', b'E', b'A'])) {
            continue;
        }
        if !game.present(id) || game.is_dead(id) {
            continue;
        }
        let pos = game
            .world
            .peek(id)
            .map(|s| s.pos)
            .or_else(|| game.world.placed.get(id).map(|p| p.pos));
        let Some(pos) = pos else { continue };
        let dx = pos[0] - around[0];
        let dy = pos[1] - around[1];
        let dz = (pos[2] - around[2]).abs();
        if dz <= 160.0 && dx * dx + dy * dy <= max_sq {
            out.push(pos);
        }
    }
    out
}

/// Applies shared live physics obstacle avoidance to the Quest Pilot's walking heading and
/// jump intent under the active [`crate::nav::OblivionNavMode`].
///
/// No-op in `ClassicPgrd` mode so the 2006 PGRD baseline stays 100% untouched.
#[allow(clippy::too_many_arguments)]
pub fn steer_pilot_walk(
    feet: [f32; 3],
    dir: [f32; 2],
    target: [f32; 3],
    phys: &mut nvf_play::phys::PhysState,
    nearby_actors: &[[f32; 3]],
    dodge: &Option<(f64, f32)>,
    now: f64,
    intent: &mut nvf_play::player::MoveIntent,
    want_heading: &mut f32,
) -> bool {
    steer_pilot_walk_for_mode(
        crate::nav::current_oblivion_nav_mode(),
        feet,
        dir,
        target,
        phys,
        nearby_actors,
        dodge,
        now,
        intent,
        want_heading,
    )
}

/// Context-rich Pilot steering entry point wired with live nearby actors, authorized
/// openable doors (excluded from whiskers so the Pilot never swerves away from a door it
/// is walking up to open), and persistent [`crate::steering::AvoidState`] wall-following.
#[allow(clippy::too_many_arguments)]
pub fn steer_pilot_walk_with_context(
    mode: crate::nav::OblivionNavMode,
    feet: [f32; 3],
    dir: [f32; 2],
    target: [f32; 3],
    phys: &mut nvf_play::phys::PhysState,
    nearby_actors: &[[f32; 3]],
    openable_doors: &[u32],
    avoid: &mut crate::steering::AvoidState,
    dt: f32,
    dodge: &Option<(f64, f32)>,
    now: f64,
    intent: &mut nvf_play::player::MoveIntent,
    want_heading: &mut f32,
) -> bool {
    use crate::nav::OblivionNavMode;
    if mode == OblivionNavMode::ClassicPgrd {
        return false;
    }
    if dodge.is_some_and(|(until, _)| now < until) {
        return false;
    }
    let goal_dist = distance(feet, target);
    if goal_dist <= 16.0 || phys.world.fixed_bounds().is_none() {
        avoid.reset();
        return false;
    }
    let mut exclude = Vec::with_capacity(1 + openable_doors.len());
    if let Some(c) = phys.player.as_ref() {
        exclude.push(c.key());
    }
    exclude.extend(openable_doors.iter().copied().map(fnv_phys::Key::Ref));
    let params = crate::steering::WhiskerParams {
        reach: if mode == OblivionNavMode::Hybrid { 72.0 } else { 52.0 },
        crowd_radius: 54.0,
        goal_dist: Some(goal_dist),
        exclude,
        ..Default::default()
    };
    if let Some((_, s)) = *dodge {
        avoid.side = if s < 0.0 { -1.0 } else { 1.0 };
    }
    // Whiskers projected from a rising capsule see the side of a
    // tread above the approach. Keep aiming at the landing instead.
    if phys.player.as_ref().is_some_and(|c| !c.swimming && !c.grounded && c.get_velocity()[2] > 0.) {
        avoid.reset();
        return false;
    }
    if let Some(jump) = crate::steering::swim_exit(phys, feet, target) {
        avoid.reset();
        intent.jump |= jump;
        return false;
    }
    let decision = crate::steering::steer_around_obstacles_persistent(
        phys,
        feet,
        dir,
        avoid,
        dt,
        nearby_actors,
        &params,
    );
    if decision.suggest_jump {
        intent.jump = true;
    }
    if decision.deflected {
        // Probes along a bend can see the side of a rising tread. Only
        // prefer the original heading over static avoidance if the
        // controller can travel it. Keep crowd avoidance authoritative.
        if nearby_actors.is_empty() && matches!(phys.space, nvf_play::phys::cells::Space::Interior(_))
            && (crate::navmesh::tread_stride(phys, feet, dir[0].atan2(dir[1]), target, &[])
                || crate::navmesh::bridge::climb_clear(phys, feet, target, &[]))
        {
            avoid.reset();
            return false;
        }
        *want_heading = decision.dir[0].atan2(decision.dir[1]);
        return true;
    }
    false
}

/// Mode-explicit version of [`steer_pilot_walk`] for deterministic 3-way unit testing.
#[allow(clippy::too_many_arguments)]
pub fn steer_pilot_walk_for_mode(
    mode: crate::nav::OblivionNavMode,
    feet: [f32; 3],
    dir: [f32; 2],
    target: [f32; 3],
    phys: &mut nvf_play::phys::PhysState,
    nearby_actors: &[[f32; 3]],
    dodge: &Option<(f64, f32)>,
    now: f64,
    intent: &mut nvf_play::player::MoveIntent,
    want_heading: &mut f32,
) -> bool {
    let mut avoid = crate::steering::AvoidState {
        side: dodge.map_or(1.0, |(_, s)| if s < 0.0 { -1.0 } else { 1.0 }),
        ..Default::default()
    };
    steer_pilot_walk_with_context(
        mode,
        feet,
        dir,
        target,
        phys,
        nearby_actors,
        &[],
        &mut avoid,
        0.05,
        dodge,
        now,
        intent,
        want_heading,
    )
}

fn separation(a: Place, b: Place) -> f32 {
    distance(a.pos, b.pos).hypot(a.pos[2] - b.pos[2])
}

fn exterior_snap(at: Place, points: impl Iterator<Item = Place>) -> Option<Place> {
    if !matches!(at.space, Space::World(_)) || !at.pos.iter().all(|v| v.is_finite()) {
        return None;
    }
    points.filter(|p| p.space == at.space).min_by(|a, b| {
        separation(at, *a)
            .total_cmp(&separation(at, *b))
            .then_with(|| {
                a.pos
                    .partial_cmp(&b.pos)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
    })
}

// [design] One physical escape on the existing route before each replacement.
// Keep the side held by the regular follower, and re-arm only after a replan
// or sustained progress (the walk resets its counters after 300 units).
pub fn unstick(
    intent: &mut nvf_play::player::MoveIntent,
    dodge: &mut Option<(f64, f32)>,
    attempts: &mut u8,
    replans: u8,
    now: f64,
) -> bool {
    if *attempts > replans {
        return false;
    }
    let side = if replans & 1 == 0 { 1. } else { -1. };
    *attempts += 1;
    *dodge = Some((now + 1.2, side));
    intent.jump = true;
    intent.right = side;
    intent.forward = 1.;
    true
}

/// Mode-gated entry point for [`splice_stuck_detour`]: strictly a no-op in
/// [`crate::nav::OblivionNavMode::ClassicPgrd`] so Classic mode never triggers a
/// `RuntimeNavMesh` bake on stuck recovery.
pub fn splice_stuck_detour_for_mode(
    mode: crate::nav::OblivionNavMode,
    follower: &mut fnv_nav::Follower,
    feet: [f32; 3],
    phys: &mut nvf_play::phys::PhysState,
    exclude_refs: &[u32],
) -> bool {
    if mode == crate::nav::OblivionNavMode::ClassicPgrd {
        return false;
    }
    splice_stuck_detour(follower, feet, phys, exclude_refs)
}

/// Attempts a collision-aware local `RuntimeNavMesh` micro-detour from `feet` to one of
/// the next waypoints along the active leg of `follower` when stuck on a static obstacle
/// (rock, street curb, castle wall corner, dock post). Returns `true` if a detour was
/// spliced cleanly into `follower`'s current leg so the pilot walks around the obstacle
/// instead of replanning the identical blocked PGRD segment three times.
pub fn splice_stuck_detour(
    follower: &mut fnv_nav::Follower,
    feet: [f32; 3],
    phys: &mut nvf_play::phys::PhysState,
    exclude_refs: &[u32],
) -> bool {
    if phys.world.fixed_bounds().is_none() {
        return false;
    }
    let Some(leg) = follower.path.legs.get_mut(follower.leg) else {
        return false;
    };
    if leg.door_stops.get(follower.stop).is_some() {
        return false;
    }
    let start_idx = follower.next.min(leg.points.len().saturating_sub(1));
    if start_idx >= leg.points.len() {
        return false;
    }
    let space = leg.space;
    // Try detouring to progressively further waypoints ahead on the same leg (up to 4 ahead,
    // staying inside RuntimeNavMesh's local bake budget so we never cross unloaded terrain).
    let max_idx = (start_idx + 4).min(leg.points.len());
    for target_idx in (start_idx..max_idx).rev() {
        let target = leg.points[target_idx];
        let hd = distance(feet, target);
        if !hd.is_finite() || hd < 24.0 || hd > crate::navmesh::MAX_RUNTIME_EXTERIOR_RANGE {
            continue;
        }
        let detour = crate::navmesh::with_shared_nav_cache(|cache| {
            cache.route_in_space(space, feet, target, phys, exclude_refs, 18_000)
        });
        if let Ok(res) = detour {
            if res.points.len() >= 2 {
                let mut at = feet;
                // A headless route query has no controller. Live splices also
                // require clearance for the actual player before replacing the leg.
                if phys.player.is_some() && !res.points.iter().chain([&target]).all(|&next| {
                    let clear = safe_walk(phys, at, next);
                    at = next;
                    clear
                }) {
                    continue;
                }
                let mut new_pts = Vec::with_capacity(res.points.len() + leg.points.len() - target_idx);
                new_pts.extend_from_slice(&res.points);
                if target_idx + 1 < leg.points.len() {
                    new_pts.extend_from_slice(&leg.points[target_idx + 1..]);
                }
                leg.points = new_pts;
                follower.next = 1.min(leg.points.len().saturating_sub(1));
                info!(
                    "oblivion nav: spliced local detour ({} pts, {:.0}u) around obstacle toward leg {} pt {}",
                    res.points.len(),
                    res.length,
                    follower.leg,
                    target_idx
                );
                return true;
            }
        }
    }
    false
}

/// Marker resource inserted only by `PilotPlugin` on Oblivion runs so `--pilot`
/// auto-confirms chargen cards (`RaceMenu`, `ClassMenu`, `BirthsignMenu`) while
/// real players retain the `T174` combat/AI pause during chargen.
#[derive(Resource, Default, Debug, Clone, Copy)]
pub struct PilotActive;

/// Auto-confirms `RaceMenu`, `ClassMenu`, and `BirthsignMenu` when `--pilot` is active
/// so `MQ01` unfreezes immediately instead of stalling inside `ImperialDungeon01` under
/// the `T174` chargen AI pause. Real players never insert [`PilotActive`].
pub(crate) fn auto_confirm_chargen_for_pilot(
    mut menus: Option<ResMut<nvf_play::chargen::ChargenMenus>>,
    mut script: Option<ResMut<nvf_play::script::ScriptState>>,
    mut sim: Option<ResMut<nvf_play::sim::SimState>>,
    creator: Option<Res<nvf_play::creator::CreatorData>>,
) {
    use fnv_game::oblivion_chargen::OblivionMenuKind;
    use nvf_play::chargen::OpenMenu;
    let (Some(menus), Some(script), Some(sim)) =
        (menus.as_deref_mut(), script.as_deref_mut(), sim.as_deref_mut())
    else {
        return;
    };
    if menus.answered {
        return;
    }
    let Some(OpenMenu::Oblivion(menu)) = menus.open.as_mut() else {
        return;
    };
    if !matches!(
        menu.kind,
        OblivionMenuKind::RaceMenu
            | OblivionMenuKind::ClassMenu
            | OblivionMenuKind::BirthsignMenu
    ) {
        return;
    }
    let Some(rt) = script.rt.as_mut() else {
        return;
    };
    let kind = menu.kind;
    let committed = nvf_play::script::with_world(rt, sim, |rt| {
        if kind == OblivionMenuKind::RaceMenu {
            menu.apply_live_appearance(&mut rt.game, creator.as_deref());
        }
        menu.commit(&mut rt.game)
    });
    match committed {
        Ok(true) => {
            menus.answered = true;
            menus.dirty = true;
            info!("oblivion pilot: auto-confirmed {kind:?} so MQ01 proceeds");
        }
        Ok(false) => {}
        Err(err) => warn!("oblivion pilot: auto-confirm {kind:?} refused: {err}"),
    }
}

/// Total failed traversal windows (initial attempt + cooldown retries) before
/// blacklisting an unlocked TES4 load/portal door whose `OnActivate` script ran
/// without transferring (blacklists on the 3rd failed window).
pub const SCRIPTED_DOOR_MAX_RETRIES: u8 = 3;
/// Cooldown (sim seconds) before retrying a temporarily script-gated portal door.
pub const SCRIPTED_DOOR_COOLDOWN_SECS: f64 = 6.0;
/// Maximum sim seconds a `talk` action waits for an initially-disabled TES4 NPC
/// (e.g. one enabled by a quest startup `GameMode` script) before timing out cleanly.
pub const DISABLED_TALK_WAIT_SECS: f64 = 20.0;

/// Policy decision when a `talk` action inspects whether its target reference is enabled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisabledTalkAction {
    /// Target is enabled — proceed with approach/activation immediately.
    Proceed,
    /// Target is still disabled within the wait budget — hold and re-check later.
    Wait,
    /// Wait budget expired while target remained disabled — fail cleanly.
    TimedOut,
}

/// Evaluates whether a `talk` step targeting a TES4 actor should proceed, wait for
/// a startup/quest script to enable it, or time out cleanly.
pub fn disabled_talk_action(enabled: bool, waited_secs: f64, limit_secs: f64) -> DisabledTalkAction {
    if enabled {
        DisabledTalkAction::Proceed
    } else if waited_secs.is_finite() && limit_secs.is_finite() && waited_secs < limit_secs {
        DisabledTalkAction::Wait
    } else {
        DisabledTalkAction::TimedOut
    }
}

/// Returns `true` when `g.events[events_before..]` records an actual `OnActivate`
/// script block execution (`ran == true` in `Game::activate`) on `door`.
pub fn door_on_activate_script_ran(g: &Game<'_>, door: u32, events_before: usize) -> bool {
    let id = FormId(door);
    g.events.get(events_before..).is_some_and(|slice| {
        slice.iter().any(|ev| {
            matches!(
                &ev.kind,
                fnv_game::trace::EventKind::BlockRun { block, on: Some(r), .. }
                    if *r == id && block.eq_ignore_ascii_case("OnActivate")
            )
        })
    })
}

/// Revalidates live lock, key, disabled, refusal, and `OnActivate` script eligibility
/// before retrying a temporarily script-gated TES4 load door after cooldown.
pub fn scripted_door_retry_eligible(g: &Game<'_>, door: u32, locked: bool) -> bool {
    if !g.is_oblivion() || locked {
        return false;
    }
    let id = FormId(door);
    if g.world.is_enabled(id) != Ok(true)
        || requires_missing_key(g, door)
        || g.activation_refused(id)
        || g.parent_activate_only(id)
        || g.player_interaction_disabled(id)
    {
        return false;
    }
    g.ref_script(id)
        .and_then(|s| g.data.enabled_script(s))
        .is_some_and(|u| u.has_block(fnv_game::game::event::ON_ACTIVATE))
}

/// Decision for a load/portal door whose wait window expired without transferring.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DoorFailureAction {
    /// Temporarily script-gated portal door: back off until cooldown elapses and retry
    /// activation without permanently blacklisting the door.
    CooldownRetry,
    /// Retry budget exhausted: blacklist the door in `tried` and seek another route.
    Blacklist,
    /// Non-scripted, locked, or refused door: run normal lock/switch/fallback handling.
    InspectLockOrFallback,
}

/// [design] Count completed, unsuccessful activation windows, never frames.
/// A different edge or a successful crossing starts a fresh streak.
/// Unlocked doors whose `OnActivate` script actually ran without transferring receive
/// bounded cooldown retries before permanent blacklisting on the 3rd failed window.
#[derive(Default, Debug, Clone)]
pub struct DoorFailures {
    streak: Option<(u32, u8)>,
    last_scripted: Option<(u32, bool)>,
    retry_after: Option<(u32, f64)>,
}

impl DoorFailures {
    /// Records whether the most recent activation of `door` actually executed an
    /// `OnActivate` script block (`ran == true`).
    pub fn note_activation(&mut self, door: u32, script_ran: bool) {
        self.last_scripted = Some((door, script_ran));
        if self.retry_after.is_some_and(|(d, _)| d == door) {
            self.retry_after = None;
        }
    }

    /// Returns `true` when `door` has a pending scripted cooldown retry (cooling or ready).
    pub fn has_pending_retry(&self, door: u32) -> bool {
        self.retry_after.is_some_and(|(d, _)| d == door)
    }

    /// Returns `true` while `door` is still cooling down before its next scripted retry.
    pub fn in_cooldown(&self, door: u32, now: f64) -> bool {
        self.retry_after.is_some_and(|(d, until)| d == door && now < until)
    }

    /// Cancels a pending scripted cooldown retry when live door eligibility changed
    /// during cooldown, optionally blacklisting `door` in `tried`.
    pub fn abort_retry(
        &mut self,
        door: u32,
        blacklist_reason: Option<&str>,
        tried: &mut Vec<(u32, String)>,
    ) {
        if self.retry_after.is_some_and(|(d, _)| d == door) {
            self.retry_after = None;
        }
        if self.last_scripted.is_some_and(|(d, _)| d == door) {
            self.last_scripted = Some((door, false));
        }
        if let Some(reason) = blacklist_reason {
            blacklist_disabled_door(tried, door, reason);
        }
    }

    /// Evaluates a completed wait window that did not transfer the player through `door`.
    pub fn on_timeout(
        &mut self,
        door: u32,
        now: f64,
        locked: bool,
        activation_refused: bool,
        tried: &mut Vec<(u32, String)>,
    ) -> DoorFailureAction {
        let count = match self.streak {
            Some((previous, n)) if previous == door => n.saturating_add(1),
            _ => 1,
        };
        self.streak = Some((door, count));
        let scripted = self.last_scripted == Some((door, true));
        if scripted && !locked && !activation_refused {
            if count < SCRIPTED_DOOR_MAX_RETRIES {
                self.retry_after = Some((door, now + SCRIPTED_DOOR_COOLDOWN_SECS));
                return DoorFailureAction::CooldownRetry;
            }
            self.retry_after = None;
            blacklist_disabled_door(tried, door, "scripted portal remained closed after retries");
            return DoorFailureAction::Blacklist;
        }
        self.retry_after = None;
        if count >= 3 {
            blacklist_disabled_door(tried, door, "three failed traversals");
            return DoorFailureAction::Blacklist;
        }
        DoorFailureAction::InspectLockOrFallback
    }

    pub fn rejected(&mut self, door: u32, tried: &mut Vec<(u32, String)>) -> bool {
        matches!(
            self.on_timeout(door, 0.0, false, true, tried),
            DoorFailureAction::Blacklist
        )
    }
}

/// [observed: Oblivion.esm REFR 00083434 and 00056130] Both the candle
/// and handle use XESP to refer to the same hidden door, not XAPR.
pub fn secret_switch(g: &Game, switch: FormId, door: u32) -> bool {
    if !g.is_oblivion() {
        return false;
    }
    let Some(control) = g.world.placed.get(switch) else {
        return false;
    };
    let Some(gate) = g.world.placed.get(FormId(door)) else { return false };
    let linked = |a: FormId, b: FormId| g.world.placed.get(a).is_some_and(|r| {
        r.linked == Some(b) || r.enable_parent.is_some_and(|p| p.reference == b)
            || r.activate_parents.iter().any(|p| p.reference == b)
    });
    control.cell == gate.cell && g.world.forms.sig(control.base) == Some(*b"ACTI")
        && (linked(switch, FormId(door)) || linked(FormId(door), switch))
}

pub(crate) fn animated_object(g: &Game, id: FormId) -> bool {
    g.is_oblivion() && g.world.placed.get(id).is_some_and(|r|
        matches!(g.world.forms.sig(r.base), Some(sig) if sig == *b"ACTI" || sig == *b"DOOR"))
}

/// Dark Brotherhood Sanctuary Black Door (`DarkSanctuaryDoorRef`, Abandoned House Basement -> Cheydinhal Sanctuary `0002504F`).
pub const DARK_SANCTUARY_BLACK_DOOR: FormId = FormId(0x0003_62CE);
/// Interior arrival door inside Cheydinhal Sanctuary (`Interior(151601)`).
pub const DARK_SANCTUARY_INSIDE_DOOR: FormId = FormId(0x0002_504F);
/// `Dark00General` quest holding `short SancDoorPass`.
const QUEST_DARK00_GENERAL: FormId = FormId(0x0003_62CF);
/// `Dark01Knife` ("A Knife in the Dark") quest whose stage 30 grants Sanctuary access.
const QUEST_DARK01_KNIFE: FormId = FormId(0x0002_24EB);
/// `DarkBrotherhood` faction (`0001BDB3`) and `DarkPlayer` faction (`00023730`).
const FACTION_DARK_BROTHERHOOD: FormId = FormId(0x0001_BDB3);
const FACTION_DARK_PLAYER: FormId = FormId(0x0002_3730);

/// Returns true when the player is already a Dark Brotherhood member or on a post-initiation
/// Dark Brotherhood contract (`Dark02..Dark20`), meaning they legitimately know the Black
/// Door passphrase (`Dark00General.SancDoorPass = 1`).
fn player_has_dark_sanctuary_membership(g: &Game) -> bool {
    let in_db_faction = [FACTION_DARK_BROTHERHOOD, FACTION_DARK_PLAYER].into_iter().any(|f| {
        g.extra
            .get(&FormId::PLAYER_REF)
            .and_then(|e| e.factions.get(&f))
            .is_some_and(|&r| r >= 0)
    });
    if in_db_faction {
        return true;
    }
    if g.quests.get(&QUEST_DARK01_KNIFE).is_some_and(|q| q.stage() >= 30) {
        return true;
    }
    g.quests.iter().any(|(&qid, qs)| {
        if !qs.running && qs.stage() <= 0 && !qs.completed {
            return false;
        }
        g.data
            .quests
            .get(&qid)
            .and_then(|d| d.edid.as_deref())
            .is_some_and(|edid| {
                let low = edid.to_ascii_lowercase();
                low.starts_with("dark")
                    && !low.starts_with("dark00")
                    && !low.starts_with("dark01")
            })
    })
}

/// Ensures Oblivion scripted riddle doors have any prerequisite quest passphrase synced
/// before pilot activation (e.g. standalone `Dark04`/`05`/`08`/`10` chains that begin
/// after `Dark01Knife` stage 30 without re-running Lucien's dialogue result script).
/// Non-member players still get `SancDoorPass == 0` and are authentically refused.
pub fn prepare_scripted_door(g: &mut Game, door: FormId) -> bool {
    if !g.is_oblivion() || door != DARK_SANCTUARY_BLACK_DOOR {
        return false;
    }
    if !player_has_dark_sanctuary_membership(g) {
        return false;
    }
    let quest_id = g
        .data
        .by_edid("Dark00General")
        .unwrap_or(QUEST_DARK00_GENERAL);
    let Some(script_id) = g.data.quests.get(&quest_id).and_then(|q| q.script) else {
        return false;
    };
    let var_index = g.data.script(script_id).and_then(|compiled| {
        compiled
            .unit
            .variables
            .iter()
            .find(|v| v.name.eq_ignore_ascii_case("SancDoorPass"))
            .and_then(|v| u16::try_from(v.index).ok())
    });
    let Some(var_index) = var_index else {
        return false;
    };
    let inst = fnv_game::game::InstKey::Quest { quest: quest_id };
    if !g.instances.contains_key(&inst) {
        g.start_quest(quest_id);
    }
    let already = g
        .instances
        .get(&inst)
        .and_then(|s| s.vars.get(&var_index))
        .is_some_and(|v| v.num() >= 1.0);
    if already {
        return false;
    }
    let entry = g.instances.entry(inst).or_default();
    if entry.script.is_none() {
        entry.script = Some(script_id);
    }
    entry.vars.insert(var_index, fnv_script::vm::Value::Num(1.0));
    true
}

/// Timeout (in sim seconds) to wait for an Oblivion scripted load door (such as the Dark
/// Brotherhood Black Door `000362CE` whose `DarkSanctuaryDoorScript` waits `5.2 s` before
/// displaying its riddle `MessageBox` and calling `DarkSanctuaryDoorRef.Activate`).
pub fn scripted_door_wait_secs(g: &Game, door: u32, default_secs: f64) -> f64 {
    if !g.is_oblivion() {
        return default_secs;
    }
    let id = FormId(door);
    let has_on_activate = g
        .ref_script(id)
        .and_then(|s| g.data.enabled_script(s))
        .is_some_and(|u| u.has_block(fnv_game::game::event::ON_ACTIVATE));
    if id == DARK_SANCTUARY_BLACK_DOOR || has_on_activate {
        default_secs.max(16.0)
    } else {
        default_secs
    }
}

/// [design] Leave unrelated menus and one-button notices to normal dismissal.
/// Cycle visible non-exit replies on repeated prompts from the same reference.
pub fn door_answer(g: &Game, state: &fnv_game::game::MessageBox, labels: &[String]) -> Option<i32> {
    let owner = state.owner.as_deref()?;
    let id = FormId(u32::from_str_radix(owner.strip_prefix("ref:0x")?, 16).ok()?);
    if state.buttons <= 1 || !animated_object(g, id) { return None; }
    let attempts = g.oblivion_scripts.messages.iter()
        .filter(|m| m.is_box && m.owner == owner && m.buttons == labels).count().saturating_sub(1);
    advancing_button(labels, &state.hidden, attempts)
}

fn advancing_button(labels: &[String], hidden: &[usize], attempts: usize) -> Option<i32> {
    let is_passive = |text: &str| {
        matches!(
            text,
            "" | "cancel" | "exit" | "leave" | "no" | "never mind" | "do nothing" | "back"
        ) || text.contains("walk away")
            || text.contains("say nothing")
            || text.contains("step back")
            || text.contains("turn away")
            || text.starts_with("edit ")
    };
    let is_transit = |text: &str| {
        text.starts_with("exit ")
            || text.contains("proceed")
            || text.contains("continue")
            || text.contains("sanguine")
    };
    let mut priority = Vec::new();
    let mut normal = Vec::new();
    for (i, label) in labels.iter().enumerate() {
        let text = label
            .trim()
            .trim_matches(['<', '>'])
            .trim()
            .trim_end_matches(['.', '!', '?'])
            .to_ascii_lowercase();
        if hidden.contains(&i) || is_passive(&text) {
            continue;
        }
        if is_transit(&text) {
            priority.push(i);
        } else {
            normal.push(i);
        }
    }
    priority.extend(normal);
    priority
        .get(attempts.checked_rem(priority.len())?)
        .and_then(|&i| i32::try_from(i).ok())
}

#[test]
fn door_answers_skip_hidden_and_cancel() {
    let labels = ["Cancel", "Hidden", "First", "Second"].map(String::from);
    assert_eq!(advancing_button(&labels, &[1], 0), Some(2));
    assert_eq!(advancing_button(&labels, &[1], 1), Some(3));
    assert_eq!(advancing_button(&labels, &[1,2,3], 0), None);
}

pub fn secret_door(g: &Game, door: u32) -> bool {
    if !g.is_oblivion() {
        return false;
    }
    let Some(r) = g.world.placed.get(FormId(door)) else {
        return false;
    };
    r.teleport.is_none() && animated_object(g, FormId(door))
        && g.data
            .edid_of
            .get(&r.base)
            .is_some_and(|name| secret_base(name))
}

// [observed: Oblivion.esm ACTI 16885, 2D700, 16E44, 54963 and
// DLCFrostcrag.esp ACTI 003EF8] Match the base across load orders.
fn secret_base(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.contains("portcullis") || name.contains("drawbridge") || name.contains("gate")
        || name.contains("secretdoor")
        || name.contains("secretwall")
        || name.contains("towerentrancewallanim")
}

pub(crate) fn passage_open(group: &str) -> Option<bool> {
    // [observed: Oblivion.esm SCPT 51AD2, 51AD4, BE432; DLCFrostcrag SCPT 003F08]
    if group.eq_ignore_ascii_case("unequip") || group.eq_ignore_ascii_case("forward") || group.eq_ignore_ascii_case("open") {
        Some(true)
    } else if group.eq_ignore_ascii_case("backward") || group.eq_ignore_ascii_case("close") {
        Some(false)
    } else {
        None
    }
}

pub fn ladder_base(g: &Game, id: FormId, feet: [f32; 3]) -> Option<[f32; 3]> {
    if !g.is_oblivion() {
        return None;
    }
    let r = g.world.placed.get(id)?;
    r.teleport?;
    if r.cell != g.cell_of(FormId::PLAYER_REF)
        || !g.present(id)
        || !g
            .data
            .edid_of
            .get(&r.base)?
            .to_ascii_lowercase()
            .contains("ladder")
    {
        return None;
    }
    ladder_reach(feet, r.pos)
}

// [design] Use the near rung of a vertical load door, not its elevated pivot.
fn ladder_reach(feet: [f32; 3], at: [f32; 3]) -> Option<[f32; 3]> {
    (distance(feet, at) <= 144. && (-96.0..=512.).contains(&(at[2] - feet[2]))).then_some([
        at[0],
        at[1],
        feet[2] + 64.,
    ])
}

pub fn ladder_clear(
    phys: &mut nvf_play::phys::PhysState,
    id: FormId,
    eye: [f32; 3],
    at: [f32; 3],
) -> bool {
    use fnv_phys::world::{Filter, Owner};
    let delta = Vec3::from(at) - Vec3::from(eye);
    let mut filter = Filter {
        no_actors: true,
        ..Default::default()
    };
    filter.exclude_layers.insert(fnv_phys::layers::TRIGGER);
    delta.length() < 1.
        || phys
            .ray(eye, delta.normalize().to_array(), delta.length(), filter)
            .is_none_or(|hit| matches!(hit.owner,Owner::Ref{form_id,..} if form_id==id.0))
}

// Maximum local walk to a door threshold.
const DOOR_APPROACH_RUN: f32 = 260.;
/// Vertical delta cap for tall exterior city gates (e.g. Chorrol `0000092F` `221.4u`,
/// Shivering Isles `SEManiaCityGateInner` `00012CA8` `528.9u`).
const CITY_GATE_MAX_DZ: f32 = 560.0;
/// Horizontal stand-off cap for tall exterior city gates.
const CITY_GATE_MAX_HDIST: f32 = 260.0;
/// Vertical delta cap for elevated load doors (e.g. castle/tower doors).
const LOAD_DOOR_MAX_DZ: f32 = 280.0;

fn same_space_or_world(
    g: &Game,
    target_cell: Option<FormId>,
    player_cell: Option<FormId>,
) -> bool {
    let (Some(tc), Some(pc)) = (target_cell, player_cell) else {
        return false;
    };
    if tc == pc {
        return true;
    }
    match (g.world.placed.world_of(tc), g.world.placed.world_of(pc)) {
        (Some(tw), Some(pw)) => tw == pw,
        _ => false,
    }
}

fn is_city_gate_edid(edid: &str) -> bool {
    let lower = edid.to_ascii_lowercase();
    lower.contains("citydoor") || lower.contains("citygate")
}

fn door_reach_ok(
    feet: [f32; 3],
    door_pos: [f32; 3],
    radius: f32,
    is_city_gate: bool,
    is_load_door: bool,
) -> bool {
    let hdist = distance(feet, door_pos);
    let dz = (door_pos[2] - feet[2]).abs();
    if is_city_gate {
        hdist <= radius.max(CITY_GATE_MAX_HDIST) && dz < CITY_GATE_MAX_DZ
    } else if is_load_door {
        hdist <= radius.max(128.0) && dz < LOAD_DOOR_MAX_DZ
    } else {
        hdist <= radius && dz < 160.0
    }
}

/// Result of inspecting an Oblivion walk/aim target before releasing the `Game` borrow.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ReachProbe {
    /// Target is not a special tall activator, elevated door/gate, or ladder.
    NotApplicable,
    /// Player is already within valid activation/arrival range.
    Arrived,
    /// Ladder target requires a clear eye-to-rung ray check.
    Ladder { at: [f32; 3] },
    /// Requires contact with the loaded collision of this reference.
    Activator,
    /// Only an approach hint. Activation still needs the live crosshair pick.
    ElevatedItem,
}

impl ReachProbe {
    pub fn reached(
        self,
        phys: &mut nvf_play::phys::PhysState,
        id: FormId,
        feet: [f32; 3],
        eye: [f32; 3],
    ) -> bool {
        match self {
            ReachProbe::NotApplicable => false,
            ReachProbe::Arrived => true,
            ReachProbe::ElevatedItem | ReachProbe::Activator => {
                phys.player.as_ref().is_some_and(|c| c.grounded)
                    && supported(phys, feet, 12., 12.).is_some()
                    && item_visible(phys, id, eye)
            }
            ReachProbe::Ladder { at } => ladder_clear(phys, id, eye, at),
        }
    }
}

mod activator;
pub use activator::{DoorSearch, activator_path, activator_pick, has_surface, surface_handoff, seat_path, surface_stance, seat_target, door_hint, door_prefix, physical_path};

fn item_visible(phys: &mut nvf_play::phys::PhysState, id: FormId, eye: [f32; 3]) -> bool {
    !nvf_play::activate::aim::samples(phys, None, id.0, eye, None).is_empty()
}

/// Sample a small ring on the player's floor, not the item's shelf. Only
/// propose feet reachable by a continuous capsule walk. Never move the body.
pub fn elevated_item_stance(
    phys: &mut nvf_play::phys::PhysState,
    grid: &fnv_nav::pathgrid::PathGrids,
    here: Place,
    goal: Place,
    id: FormId,
    eye: [f32; 3],
) -> Option<Place> {
    let loaded = match (here.space, phys.space) {
        (Space::Interior(cell), nvf_play::phys::cells::Space::Interior(active)) => cell == active,
        (Space::World(world), nvf_play::phys::cells::Space::Exterior) => world == phys.worldspace,
        _ => false,
    };
    if !loaded || here.space != goal.space || !grid.same_subspace_places(here, goal)
        || !phys.ready_at(goal.pos) || !phys.player.as_ref()?.grounded
    {
        return None;
    }
    let origin = Vec3::from(here.pos);
    let offset = Vec3::from(eye) - origin;
    let delta = (origin - Vec3::from(goal.pos)).truncate();
    if delta.length() > 512. {
        return None;
    }
    let toward = delta.normalize_or(Vec2::X);
    for radius in [64., 40., 88., 24.] {
        for turn in [0, 1, -1, 2, -2, 3, -3, 4] {
            let dir = Vec2::from_angle(turn as f32 * std::f32::consts::FRAC_PI_4).rotate(toward);
            let point = [goal.pos[0] + radius * dir.x, goal.pos[1] + radius * dir.y, here.pos[2]];
            let Some(at) = supported(phys, point, 32., 32.) else { continue };
            let stand = Place { pos: at, ..here };
            if grid.segment_respects_subspaces_places(stand, goal)
                && item_visible(phys, id, (Vec3::from(at) + offset).into())
                && object_view_clear(phys, grid, here, at)
            {
                return Some(stand);
            }
        }
    }
    None
}

/// Checks Oblivion ladders, physical activators, and elevated
/// city gates / load doors without bypassing disabled or locked door checks.
pub fn target_reach_probe(g: &Game, id: FormId, feet: [f32; 3], radius: f32) -> ReachProbe {
    if !g.is_oblivion() || !g.present(id) {
        return ReachProbe::NotApplicable;
    }
    if let Some(at) = ladder_base(g, id, feet) {
        return ReachProbe::Ladder { at };
    }
    let Some(r) = g.world.placed.get(id) else {
        return ReachProbe::NotApplicable;
    };
    if !same_space_or_world(g, g.cell_of(id), g.cell_of(FormId::PLAYER_REF)) {
        return ReachProbe::NotApplicable;
    }
    let sig = g.world.forms.sig(r.base);
    if g.world.peek(id).map_or(r.pos, |s| s.pos)[2] - feet[2] >= 160.
        && g.world.forms.get(r.base).is_some_and(|b| matches!(b.data, fnv_sim::forms::BaseData::Item(_)))
    {
        return ReachProbe::ElevatedItem;
    }
    let edid = g.data.edid_of.get(&r.base).map(String::as_str).unwrap_or("");
    match sig {
        Some([b'A', b'C', b'T', b'I']) => {
            if secret_door(g, id.0) {
                return ReachProbe::NotApplicable;
            }
            ReachProbe::Activator
        }
        Some([b'D', b'O', b'O', b'R']) => {
            let is_city_gate = is_city_gate_edid(edid);
            let is_load_door = r.teleport.is_some();
            if (is_city_gate || is_load_door)
                && door_reach_ok(feet, r.pos, radius, is_city_gate, is_load_door)
            {
                ReachProbe::Arrived
            } else {
                ReachProbe::NotApplicable
            }
        }
        _ => ReachProbe::NotApplicable,
    }
}

#[test]
fn rejected_door_streak_is_per_edge_and_idempotent() {
    let mut failed = DoorFailures::default();
    let mut refused = Vec::new();
    for id in [0x1ce2f, 0x1ce2f, 0x1e550, 0x1e550] {
        assert!(!failed.rejected(id, &mut refused));
    }
    assert!(failed.rejected(0x1e550, &mut refused));
    assert!(failed.rejected(0x1e550, &mut refused));
    assert_eq!(refused.len(), 1);
    assert_eq!(refused[0].0, 0x1e550);
}

/// Action to take when a closed non-teleport door blocks a `PGRD` path segment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GridDoorAction {
    PickLockThenActivate,
    Activate,
}

/// Decides whether a closed non-teleport `PGRD` door needs lockpicking first.
pub fn grid_door_action(locked: bool) -> GridDoorAction {
    if locked {
        GridDoorAction::PickLockThenActivate
    } else {
        GridDoorAction::Activate
    }
}

/// Fallback selector for closed non-teleport doors along a blocked `PGRD` segment
/// when a single chest-high ray slips between vertical bars (such as
/// `SkingradPCCellDoorRef` `0x000937E7`, `PrisonCellDoor.NIF`) or misses an offset
/// hinge pivot.
pub fn grid_door_ahead_candidate(
    feet: [f32; 3],
    dir: [f32; 2],
    doors: impl IntoIterator<Item = (u32, [f32; 3])>,
) -> Option<u32> {
    let norm = dir[0].hypot(dir[1]);
    let (fx, fy) = if norm > 1e-4 {
        (dir[0] / norm, dir[1] / norm)
    } else {
        (0.0, 1.0)
    };
    doors
        .into_iter()
        .filter_map(|(id, pos)| {
            let dx = pos[0] - feet[0];
            let dy = pos[1] - feet[1];
            let dz = (pos[2] - feet[2]).abs();
            let hdist = dx.hypot(dy);
            if hdist > 140.0 || dz > 128.0 {
                return None;
            }
            let dot = if hdist > 1e-4 {
                (dx * fx + dy * fy) / hdist
            } else {
                1.0
            };
            (dot > 0.15 || hdist <= 72.0).then_some((hdist, id))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, id)| id)
}

/// Nav records describe one side. The simulation also resolves an XTEL
/// partner's lock, including changes made since the route was planned.
pub fn paired_lock(game: &Game<'_>, door: u32) -> Option<String> {
    let door = FormId(door);
    if !game.is_oblivion() || !game.door_locked_against(FormId::PLAYER_REF, door) {
        return None;
    }
    let source = game.world.lock_source(door);
    let lock = game.world.lock_of(door)?;
    Some(format!(
        "locked, level {}, source {source}, key {:?}",
        lock.level, lock.key
    ))
}

#[cfg(test)]
pub(crate) fn installed_portals(
    lo: &fnv_esm::LoadOrder,
    schema: &fnv_esm::Schema,
    forms: &fnv_sim::FormStore,
    refs: &fnv_sim::RefTable,
) {
    let weapon = crate::oblivion_combat::decode_tes4_weapon(lo, FormId(0x2521f)).unwrap();
    assert_eq!(
        weapon.5,
        fnv_combat::oblivion::OblivionWeaponMaterial::Silver
    );
    let ix = fnv_world::WorldIndex::build(lo, schema);
    let mut nav = fnv_nav::NavGraph::default();
    let grid = fnv_nav::pathgrid::PathGrids::load(lo, schema, &ix, &mut nav);
    let mut params = fnv_nav::PathParams {
        opens_doors: true,
        open_locked: true,
        ..Default::default()
    };
    // Force both endpoints beyond the native 1024-unit snap at the eastern
    // edge of the installed Tamriel grid. The same real node joins both legs.
    let edge = grid
        .enabled_points()
        .filter(|p| p.space == Space::World(60))
        .max_by(|a, b| a.pos[0].total_cmp(&b.pos[0]))
        .unwrap();
    let mut rural = edge;
    rural.pos[0] += 2048.;
    let mut finish = rural;
    finish.pos[0] += 512.;
    let walk = route(&grid, rural, finish, &params, &nav).unwrap();
    assert_eq!(walk.start_snap, 2048.);
    assert_eq!(walk.goal_snap, 2560.);
    assert_eq!(walk.legs[0].points.first(), Some(&rural.pos));
    assert!(walk.legs[0].points.contains(&edge.pos));
    assert_eq!(walk.legs[0].points.last(), Some(&finish.pos));
    let sim = fnv_sim::World::new(forms, refs, Default::default());
    exclude_disabled(&grid, &nav, &sim, &[], &mut params);
    assert!(params.refused_doors.contains(&0x8d310));
    assert!(!params.refused_doors.contains(&0x133bd));
    let at = |space, id| Place {
        space,
        pos: refs.get(FormId(id)).unwrap().pos,
    };
    // [observed: MQ01 pilot stop at the crumble wall; Oblivion.esm CGAssassin03Ref]
    let prison = Space::Interior(0x1fbb9);
    let wall = Place {
        space: prison,
        pos: [4., 3780., -711.],
    };
    let assassin = at(prison, 0x178c3);
    assert!(distance(wall.pos, assassin.pos) > 2500.);
    // The five holding-room points connect only through an XTEL to a
    // separate ledge. The player must intercept the ambush on the floor.
    let local = fnv_nav::PathParams {
        doors: false,
        ..params.clone()
    };
    assert!(grid.route(wall, assassin, &local, &nav).is_err());
    let marker = at(prison, 0x178c1);
    let hunt = route(&grid, wall, marker, &local, &nav).expect("intercept at CGAmbushAMarker3");
    assert_eq!(hunt.legs.len(), 1);
    assert_eq!(hunt.end(), Some(marker.pos));
    let markers = nvf_play::pipboy::data::read::markers(lo, schema, refs);
    let pose = |name: &str| {
        let m = markers
            .iter()
            .find(|m| m.name == name)
            .expect("Tamriel marker");
        Place {
            space: Space::World(m.world),
            pos: m.pos,
        }
    };
    let wey = pose("Weynon Priory");
    let mut gate = pose("Leyawiin - West Gate");
    assert_eq!(gate.space, Space::World(115483));
    // The Tamriel city approach uses the child world's map coordinates.
    gate.space = wey.space;
    assert!(long_leg(true, wey, gate, 60));
    let (left, id) =
        nearest_marker(&markers, &DataState::default(), refs, 60, wey, gate, &[]).unwrap();
    assert_eq!(left, 0.);
    assert_eq!(markers.iter().find(|m| m.form == id).unwrap().flags & 3, 3);
    let priory = markers.iter().find(|m| m.name == "Weynon Priory").unwrap();
    let mut state = World::new();
    DataState::restore_discovered(&mut state, [priory.form].into_iter().collect());
    assert_eq!(nearest_marker(&markers, state.resource::<DataState>(), refs, 60, gate, wey, &[])
        .map(|(_, id)| id), Some(priory.form));
    // Without any hardcoded Remastered shortcut, the shared `PathGrids` graph has NO
    // artificial edge across Niben Bay water between mainland 0x7a67 and island 0x133bd;
    // generic `pilot::route` (XTEL portal chain + `local_approach` + swimming) still reaches
    // World(74469) and Interior(77653) cleanly!
    let start = at(Space::World(60), 0x7a67);
    assert!(
        grid.route(start, at(Space::World(60), 0x133bd), &params, &nav)
            .is_err(),
        "shared PathGrids graph must contain no hardcoded Niben Bay water shortcut"
    );
    for goal in [
        at(Space::World(74469), 0x1302b),
        at(Space::Interior(77653), 0x1307c),
    ] {
        let path = route(&grid, start, goal, &params, &nav).unwrap();
        let doors: Vec<_> = path
            .legs
            .iter()
            .filter_map(|l| l.door.map(|d| d.door))
            .collect();
        eprintln!(
            "installed route {:?}: {} expanded, {doors:x?}",
            goal.space, path.expanded
        );
        assert!(doors.contains(&0x133bd));
        assert_eq!(path.legs.last().unwrap().space, goal.space);
    }
    // A rejected palace door must not reappear during the forced-lock pass.
    let palace = at(Space::World(74469), 0x1302b);
    let inside = at(Space::Interior(77653), 0x1307c);
    params.refused_doors.push(0x1302b);
    let alternate = route(&grid, palace, inside, &params, &nav).unwrap();
    assert!(alternate
        .legs
        .iter()
        .all(|l| l.door.is_none_or(|d| d.door != 0x1302b)));
    params.refused_doors.push(0x133bd);
    assert!(matches!(
        route(
            &grid,
            start,
            at(Space::World(74469), 0x1302b),
            &params,
            &nav
        ),
        Err(fnv_nav::PathError::Unreachable { expanded: 0 })
    ));
    // Verify SETheFringe (73595) routes through unlocked/forced gates into
    // SEWorld (40728) and SENSPalace (74469), SENSBliss <-> SENSCrucible
    // connects (0x12CA8 at 513.8u), and Tamriel reaches MS12 PalePass03.
    let mut se_params = fnv_nav::PathParams {
        opens_doors: true,
        open_locked: true,
        ..Default::default()
    };
    exclude_disabled(&grid, &nav, &sim, &[], &mut se_params);
    let fringe_arrival = at(Space::World(73595), 0x78c6c);
    assert!(
        grid.portals(&se_params, &nav).any(|(_, _, d)| d == 0x12ca8),
        "SENSBliss<->SENSCrucible 513.8u door 0x12CA8 must connect via 1024u fallback"
    );
    assert!(
        grid.portals(&se_params, &nav).any(|(_, _, d)| d == 0x120b2),
        "SETheFringe->SEPasswallNanettesHouse 696.5u door 0x120B2 must connect via 1024u fallback"
    );
    // [observed: Oblivion.esm QSTA targets and Pale Pass Frozen Barrel REFR]
    let placed = |id| {
        let cell = refs.get(FormId(id)).unwrap().cell.unwrap();
        at(refs.world_of(cell).map_or(Space::Interior(cell.0), |w| Space::World(w.0)), id)
    };
    // Haskill starts in SEWaitingRoom, not the quest destination.
    assert!(route(&grid, fringe_arrival, placed(0x133d4), &se_params, &nav).is_err());
    for (label, from, goal) in [
        ("SE02", fringe_arrival, placed(0x13175)),
        ("SE03", fringe_arrival, placed(0x11eb3)),
        ("MS08", wey, placed(0x907a5)),
        ("SQ07", wey, placed(0x18d25c)),
        ("MS49", wey, placed(0x277e4)),
        ("A Ring of Keys", wey, placed(0x74a8c)),
        ("SETheFringe->SEWorld", fringe_arrival, at(Space::World(40728), 0x13176)),
        ("SETheFringe->SENSPalace", fringe_arrival, at(Space::World(74469), 0x1302b)),
        ("SENSBliss->SENSCrucible", at(Space::World(73597), 0x12ca8), at(Space::World(73598), 0x12ca7)),
        ("Tamriel->PalePass03", wey, at(Space::Interior(0x3887d), 0x3a927)),
    ] {
        let p = route(&grid, from, goal, &se_params, &nav)
            .unwrap_or_else(|err| panic!("{label} route failed: {err:?}"));
        assert!(p.expanded < 5000);
        for pair in p.legs.windows(2) {
            let d = pair[0].door.unwrap();
            assert!(grid.portals(&se_params, &nav).any(|(src, dst, id)|
                src.space == pair[0].space && dst == pair[1].space && id == d.door));
        }
        assert_eq!(p.legs.last().unwrap().space, goal.space, "{label} wrong goal space");
    }
}

#[cfg(test)]
pub(crate) fn installed_routes(
    data: &fnv_game::data::GameData,
    forms: &fnv_sim::FormStore,
    refs: &fnv_sim::RefTable,
) {
    let mut g = Game::new(
        data,
        fnv_sim::World::new(forms, refs, Default::default()),
        Default::default(),
    );
    assert_eq!(g.data.edids.get("tamriel"), Some(&FormId(60)));
    for door in [0x54965, 0x16e46, 0x9382d, 0x4cb19] {
        assert!(secret_door(&g, door), "{door:x}");
    }
    assert!(secret_switch(&g, FormId(0x67577), 0x67575));
    assert!(secret_door(&g, 0x28c55));
    assert!(secret_door(&g, 0x28c58));
    assert!(!secret_door(&g, 0x092f));
    let lever = FormId(0x277e4);
    let script = g.ref_script(lever).unwrap();
    let unit = data.unit(data.scripts[&script]);
    for door in [0x28c55, 0x28c58] {
        assert!(unit.unit.refs.iter().any(|slot|
            matches!(slot, fnv_script::unit::RefSlot::Form(f) if *f == door)));
    }
    // [observed: Oblivion.esm DarkSancWellScript 0004BCFD] Missing key
    // gives a notice, not a selectable password.
    {
        let mut well_game = Game::new(data, fnv_sim::World::new(forms, refs, Default::default()), Default::default());
        well_game.cfg.modal_message_boxes = true;
        well_game.cfg.answer_ok_boxes = false;
        let well = FormId(0x1e550);
        let cell = refs.get(well).unwrap().cell.unwrap();
        well_game.world.get(FormId::PLAYER_REF).unwrap().cell = Some(cell);
        well_game.set_loaded([cell].into_iter().collect());
        well_game.activate(FormId::PLAYER_REF, well, fnv_game::game::ActMode::Hand).unwrap();
        let notice = well_game.front_box_state().expect("well key notice");
        assert_eq!(notice.buttons, 1);
        assert_eq!(door_answer(&well_game, notice, &[]), None);
    }
    let ladder = FormId(0x2e550);
    let placed = refs.get(ladder).unwrap();
    g.world.get(FormId::PLAYER_REF).unwrap().cell = placed.cell;
    g.set_loaded([placed.cell.unwrap()].into_iter().collect());
    assert!(ladder_base(&g, ladder, placed.pos).is_some());

    // Chorrol Town Gate 0000092F: elevated 221.4u above its XTEL landing ground.
    let chorrol_gate = FormId(0x0000_092F);
    let gate_ref = refs.get(chorrol_gate).expect("Chorrol gate 0000092F");
    let gate_partner = refs
        .get(gate_ref.teleport.expect("0000092F XTEL").door)
        .expect("Chorrol gate partner 00002D89");
    let ground_z = gate_partner.teleport.expect("partner XTEL").pos[2];
    assert!(
        gate_ref.pos[2] - ground_z > 200.0,
        "expected elevated Chorrol gate, got dz={}",
        gate_ref.pos[2] - ground_z
    );
    g.world.get(FormId::PLAYER_REF).unwrap().cell = gate_ref.cell;
    g.set_loaded([gate_ref.cell.unwrap()].into_iter().collect());
    let at_gate_ground = [gate_ref.pos[0], gate_ref.pos[1] - 120.0, ground_z];
    assert_eq!(
        target_reach_probe(&g, chorrol_gate, at_gate_ground, 100.0),
        ReachProbe::Arrived
    );
    let far_from_gate = [gate_ref.pos[0], gate_ref.pos[1] - 500.0, ground_z];
    assert_eq!(
        target_reach_probe(&g, chorrol_gate, far_from_gate, 100.0),
        ReachProbe::NotApplicable
    );

    // MS13 paired Cheydinhal Castle tower doors: 00031D2A <-> 0001FBD5.
    let tower_a = FormId(0x0003_1D2A);
    let tower_b = FormId(0x0001_FBD5);
    let ref_a = refs.get(tower_a).expect("MS13 door 00031D2A");
    let ref_b = refs.get(tower_b).expect("MS13 door 0001FBD5");
    assert_eq!(ref_a.teleport.unwrap().door, tower_b);
    assert_eq!(ref_b.teleport.unwrap().door, tower_a);
    assert!(ref_a.lock.is_none());
    assert!(ref_b.lock.is_some());
    g.world.get(FormId::PLAYER_REF).unwrap().cell = ref_a.cell;
    g.set_loaded([ref_a.cell.unwrap()].into_iter().collect());
    assert_eq!(g.world.lock_source(tower_a), tower_b);
    assert!(paired_lock(&g, tower_a.0).is_some());
    let lock = g.world.lock_of(tower_a).unwrap();
    assert_eq!(lock.key, Some(FormId(0x0000_34EC)));
    assert_eq!(
        target_reach_probe(&g, tower_a, ref_a.pos, 100.0),
        ReachProbe::Arrived
    );
    fnv_game::lockpick::opened(
        &mut g,
        tower_a,
        fnv_game::lockpick::Level::of(lock.level),
        true,
    );
    assert!(paired_lock(&g, tower_a.0).is_none());
    for switch in [0x83434, 0x56130] {
        assert!(secret_switch(&g, FormId(switch), 0x54965));
        assert!(!secret_switch(&g, FormId(switch), 0x1e550));
    }
    let secret = FormId(0x54965);
    let secret_cell = refs.get(secret).unwrap().cell.unwrap();
    g.world.get(FormId::PLAYER_REF).unwrap().cell = Some(secret_cell);
    g.set_loaded([secret_cell].into_iter().collect());
    g.activate(
        FormId::PLAYER_REF,
        FormId(0x83434),
        fnv_game::game::ActMode::Hand,
    )
    .unwrap();
    assert!(
        g.world.peek(secret).is_some_and(|s| s.open) || g.anims.asked(secret).is_some(),
        "Strange Candle did not activate its secret door"
    );
    let door = FormId(0x2c3dd);
    let inside = FormId(0x2c246);
    let outer = refs.get(door).unwrap();
    assert!(outer.lock.is_none());
    assert_eq!(outer.teleport.unwrap().door, inside);
    g.world.get(FormId::PLAYER_REF).unwrap().cell = outer.cell;
    g.set_loaded([outer.cell.unwrap()].into_iter().collect());
    assert_eq!(g.world.lock_source(door), inside);
    assert_eq!(refs.get(inside).unwrap().teleport.unwrap().door, door);
    assert!(paired_lock(&g, door.0).is_some());
    let lock = g.world.lock_of(door).unwrap();
    assert_eq!((lock.level, lock.key), (40, Some(FormId(0x1d155))));
    use fnv_sim::world::Outcome;
    assert!(matches!(
        g.default_activation_by_hand(door)
            .unwrap()
            .unwrap()
            .activation
            .outcome,
        Outcome::Locked { level: 40 }
    ));
    fnv_game::lockpick::opened(
        &mut g,
        door,
        fnv_game::lockpick::Level::of(lock.level),
        true,
    );
    assert!(paired_lock(&g, door.0).is_none());
    assert!(!g.world.lock_of(inside).unwrap().locked);
    let result = g.default_activation_by_hand(door).unwrap().unwrap();
    assert!(
        matches!(result.activation.outcome,Outcome::Teleported{to_door,cell:Some(FormId(0x2c16e)),..} if to_door==inside)
    );
    let mut g = Game::new(
        data,
        fnv_sim::World::new(forms, refs, Default::default()),
        Default::default(),
    );
    assert!(!crate::oblivion_combat::equip_silver(&mut g.world, false));
    assert!(crate::oblivion_combat::equip_silver(&mut g.world, true));
    crate::oblivion_combat::pilot_melee_reach(&mut g.world, true);
    assert!(g
        .world
        .equipment(FormId::PLAYER_REF)
        .unwrap()
        .contains(&FormId(0x2521f)));
    let rat = FormId(0x37e41);
    let wall = FormId(0x3e31c);
    let q = fnv_game::oblivion_chargen::QUEST_CHARACTERGEN;
    let cell = refs.get(wall).unwrap().cell.unwrap();
    g.world.get(FormId::PLAYER_REF).unwrap().cell = Some(cell);
    g.set_loaded([cell].into_iter().collect());
    g.start_chargen_quest(q);
    g.start_quest(fnv_game::oblivion_chargen::QUEST_MQ01);
    use crate::ai::*;
    let mut state = OblivionAiSystemState {
        player_cell_id: cell.0,
        player_pos: refs.get(wall).unwrap().pos,
        ..Default::default()
    };
    g.cfg.frame_seconds = 0.1;
    let baurus = FormId(0x32a17);
    g.world.get(FormId::PLAYER_REF).unwrap().pos = refs.get(baurus).unwrap().pos;
    assert!(g.set_stage(q, 22));
    sync_prison_packages(&mut g, &mut state);
    assert!(g.set_stage(q, 23));
    // Baurus starts beyond ordinary threat range from CGAssassin03Ref.
    let feet = g.world.get(FormId::PLAYER_REF).unwrap().pos;
    let others = [FormId(0x14a30), FormId(0x14a2c), FormId(0x178c4)];
    let (last, _, at) = escort_threat(&g, feet, &others).expect("escort ambush");
    assert_eq!(last, FormId(0x178c3));
    assert!(distance(at, feet) > 2500.);
    let marker = refs.get(FormId(0x178c1)).unwrap().pos;
    assert_eq!(pursuit_goal(&g, last, at), marker);
    assert_eq!(pursuit_goal(&g, last, marker), marker);
    assert_eq!(
        pursuit_goal(&g, last, [0., 3200., -832.]),
        [0., 3200., -832.]
    );
    let mut failed = others.repeat(3);
    failed.push(last);
    assert_eq!(
        escort_threat(&g, [4., 3780., -711.], &failed).unwrap().0,
        last
    );
    failed.extend([last, last]);
    assert!(escort_threat(&g, feet, &failed).is_none());
    for _ in 0..4 {
        let feet = g.world.get(FormId::PLAYER_REF).unwrap().pos;
        let (who, _, _) = escort_threat(&g, feet, &[]).expect("living ambush attacker");
        let hit = g.hit(
            who,
            10000.,
            fnv_game::combat::HitInfo {
                attacker: Some(FormId::PLAYER_REF),
                ..Default::default()
            },
        );
        assert!(hit.died, "{who} survived {hit:?}");
        g.tick();
    }
    // OnDeath follows the dying animation, not the lethal hit.
    for _ in 0..100 {
        if g.quest_state(q).stage() >= 26 {
            break;
        }
        g.tick();
    }
    assert_eq!(g.quest_state(q).stage(), 26);
    sync_prison_packages(&mut g, &mut state);
    assert_eq!(g.extra[&baurus].current_package, Some(FormId(0x4ea4c)));
    let approach = FormId(0x4ea4c);
    let emperor = FormId(0x32a18);
    let def = g.package_def(&approach).unwrap();
    assert_eq!(g.package_target(baurus, def), Some(emperor));
    let mut blade = OblivionNpcAiState {
        form_id: baurus,
        cell_id: cell.0,
        pos: refs.get(baurus).unwrap().pos,
        ..Default::default()
    };
    apply_authoritative_game_sync(
        &mut blade,
        Some(approach),
        map_package_type(def.ty),
        Some(emperor),
        Some(cell.0),
        Some(refs.get(emperor).unwrap().pos),
        None,
    );
    state.npcs.insert(baurus, blade);
    for _ in 0..300 {
        step_oblivion_ai_state(&mut state, 0.1);
        let out = consume_pending_ai_outputs(&mut state);
        assert!(!out.package_activations.iter().any(|&(a, t, _)| a == baurus && t == emperor));
        if out.completed_packages.contains(&(baurus, approach)) {
            g.world.get(baurus).unwrap().pos = state.npcs[&baurus].pos;
            finish_tes4_package(&mut g, baurus, approach);
            break;
        }
    }
    // Find targeting an NPC opens the authored HELLO conversation (0x4ea44 -> 0x4ea45 -> 0x5144a)
    // rather than jumping straight to GOODBYE; advance ticks through the real conversation chain.
    assert!(
        g.speech
            .iter()
            .any(|line| line.speaker == baurus && line.info == FormId(0x4ea44)),
        "expected Baurus HELLO conversation opener 0x4ea44, got {:?}",
        g.speech
    );
    let mut saw_emperor_reply = false;
    let mut saw_closing_line = false;
    for _ in 0..900 {
        if g.speech.iter().any(|line| line.speaker == emperor && line.info == FormId(0x4ea45)) {
            saw_emperor_reply = true;
        }
        if g.speech.iter().any(|line| line.speaker == baurus && line.info == FormId(0x5144a)) {
            saw_closing_line = true;
        }
        if g.quest_state(q).stage() >= 27 && saw_closing_line {
            break;
        }
        g.tick();
    }
    assert!(saw_emperor_reply, "expected Emperor reply 0x4ea45 in conversation chain");
    assert!(saw_closing_line, "expected Baurus closing line 0x5144a in conversation chain");
    assert_eq!(g.quest_state(q).stage(), 27);
    for _ in 0..900 {
        g.tick();
        if g.quest_state(q).stage() >= 29 {
            break;
        }
    }
    assert_eq!(g.quest_state(q).stage(), 29);
    assert!(!g
        .quest_state(fnv_game::oblivion_chargen::QUEST_MQ01)
        .stages_done
        .contains(&24));
    sync_prison_packages(&mut g, &mut state);
    let package = g.extra[&rat].current_package.unwrap();
    assert_eq!(package, FormId(0x7303d));
    let def = g.package_def(&package).unwrap();
    assert_eq!(g.package_target(rat, def), Some(wall));
    let mut npc = OblivionNpcAiState {
        form_id: rat,
        cell_id: cell.0,
        pos: refs.get(rat).unwrap().pos,
        provoked: true,
        ..Default::default()
    };
    apply_authoritative_game_sync(
        &mut npc,
        Some(package),
        map_package_type(def.ty),
        Some(wall),
        Some(cell.0),
        Some(state.player_pos),
        None,
    );
    state.npcs.insert(rat, npc);
    g.activate(FormId::PLAYER_REF, wall, fnv_game::game::ActMode::Hand)
        .unwrap();
    assert!(!g.activation_refused(wall));
    assert!(g.anims.asked(wall).is_none());
    for _ in 0..300 {
        step_oblivion_ai_state(&mut state, 0.1);
        let out = consume_pending_ai_outputs(&mut state);
        if out.package_activations.iter().any(|&(a, t, _)| a == rat && t == wall) {
            activate_package(&mut g, rat, wall).unwrap();
            break;
        }
    }
    assert!(g.activation_refused(wall));
    let mq01 = g.quest_state(fnv_game::oblivion_chargen::QUEST_MQ01);
    assert!(mq01.stages_done.contains(&24), "{mq01:?}");
    assert_eq!(g.anims.asked(wall), Some((18, "Unequip")));
    assert!(g
        .anims
        .requests
        .iter()
        .any(|r| r.on == wall && r.name.as_deref() == Some("Unequip")));
    check_crumble_collision(&g);
}

// [observed: Oblivion.esm ImperialDungeon01 PGRD points 268..280,
// CGAssassinsAmbushA1..4 PLDT and CGMythicDawnAmbushA3Script]
// The staging room and its exit ledge are disconnected from the floor.
// Intercept an incoming assassin at the authored destination until he
// reaches the floor. Only the walking goal changes, never the strike target.
pub fn pursuit_goal(game: &Game, actor: FormId, pos: [f32; 3]) -> [f32; 3] {
    let marker = match actor.0 {
        0x14a30 => 0x14a32,
        0x14a2c => 0x14a31,
        0x178c3 => 0x178c1,
        0x178c4 => 0x178c2,
        _ => return pos,
    };
    if !game.is_oblivion()
        || game.cell_of(actor) != Some(FormId(0x1fbb9))
        || !game
            .quests
            .get(&fnv_game::oblivion_chargen::QUEST_CHARACTERGEN)
            .is_some_and(|q| q.running && (23..26).contains(&q.stage()))
    {
        return pos;
    }
    let Some(dest) = game.world.placed.get(FormId(marker)) else {
        return pos;
    };
    // [design] The ledge is 192 units above the floor. Track the actual
    // actor once he drops down or moves out of the staging corridor.
    if pos[0] < -300. && (pos[1] - dest.pos[1]).abs() < 600. && pos[2] > dest.pos[2] + 96. {
        dest.pos
    } else {
        pos
    }
}

/// The ambush scripts start combat against the escort. These attackers
/// need not appear in the player's own awareness table. Offer them to the
/// existing pilot defense loop; actual hits/deaths still drive the quest.
pub fn escort_threat(
    game: &Game<'_>,
    feet: [f32; 3],
    excluded: &[FormId],
) -> Option<(FormId, Option<FormId>, [f32; 3])> {
    if !game.is_oblivion()
        || !game
            .quests
            .get(&fnv_game::oblivion_chargen::QUEST_CHARACTERGEN)
            .is_some_and(|q| q.running && (23..26).contains(&q.stage()))
    {
        return None;
    }
    let cell = game.world.peek(FormId::PLAYER_REF)?.cell?;
    if cell != FormId(0x1fbb9) {
        return None;
    }
    [0x14a30, 0x14a2c, 0x178c3, 0x178c4]
        .into_iter()
        .map(FormId)
        .filter_map(|id| {
            // [design] A failed approach used to blacklist a required kill
            // permanently. Give each ambusher two fresh approaches after the
            // others, even if the escort is still its only combat target.
            let attempts = excluded.iter().filter(|&&r| r == id).count();
            if attempts >= 3 || !game.present(id) || game.is_dead(id) || game.is_immune(id) {
                return None;
            }
            let (at, pos) = resolve_actor_pos(
                game.world.peek(id).map(|s| (s.cell, s.pos)),
                game.world.placed.get(id).map(|r| (r.cell, r.pos)),
                game.teleported.contains(&id),
            )?;
            let distance = (pos[0] - feet[0]).hypot(pos[1] - feet[1]);
            // [design] The four scripted ambushers attack the escort, not
            // necessarily the player. Prefer nearby enemies but keep pursuing
            // the last one across the prison room, never into another cell.
            (at == Some(cell)).then_some(((attempts, distance), (id, at, pos)))
        })
        .min_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal))
        .map(|(_, threat)| threat)
}

/// [design] Credit net ground gained per exterior leg and persist collision
/// retry budgets per obstacle ref across a walk step so moving laterally along
/// a wide wall/cliff never resets `1 of 3` indefinitely (e.g. MS12 `0007BE46`).
#[derive(Default)]
pub struct ExteriorProgress {
    origin: Option<(u32, [f32; 3])>,
    best: f32,
    previous: f32,
    obstacle_hits: Vec<(u32, u8)>,
    best_goal_dist: Option<f32>,
    total_replans: u8,
    /// Tracks `(leg, wp_idx, best_dist_to_wp, since_secs)` to catch slow sideways cliff/wall
    /// slides (e.g. `TG09Arrow`, `MG16Amulet`) that move > 24u laterally without closing on
    /// the active waypoint for 6+ seconds.
    wp_progress: Option<(usize, usize, f32, f64)>,
}
impl ExteriorProgress {
    /// Returns `true` when the player has failed to reduce distance to the active waypoint
    /// `(leg, wp_idx)` by at least `24u` over `6.0s` (catches slow cliff/wall sliding that
    /// otherwise keeps resetting `hdist(feet, w.seen.1) > 24` until the 300s wall cap).
    pub fn waypoint_stalled(&mut self, now: f64, leg: usize, wp_idx: usize, dist_to_wp: f32) -> bool {
        if !dist_to_wp.is_finite() {
            return false;
        }
        match self.wp_progress {
            Some((l, w, best, since)) if l == leg && w == wp_idx => {
                if dist_to_wp + 24.0 < best {
                    self.wp_progress = Some((leg, wp_idx, dist_to_wp, now));
                    false
                } else if now - since >= 6.0 {
                    self.wp_progress = Some((leg, wp_idx, dist_to_wp, now));
                    true
                } else {
                    false
                }
            }
            _ => {
                self.wp_progress = Some((leg, wp_idx, dist_to_wp, now));
                false
            }
        }
    }

    /// Resets waypoint progress tracking after a replan, detour, or skip.
    pub fn clear_waypoint_progress(&mut self) {
        self.wp_progress = None;
    }
    /// A new verified window retires the prior obstacle, never the overall replan cap.
    pub fn confirm_window(&mut self) {
        self.clear_waypoint_progress();
        self.obstacle_hits.clear();
        self.best_goal_dist = None;
    }
    pub fn limit(&mut self, base: f64, place: &nvf_play::Location, feet: [f32; 3]) -> f64 {
        if !nvf_assets::data::oblivion_game() {
            return base;
        }
        self.update(base, place.interior.is_none().then_some(place.world), feet)
    }

    /// Only allow resetting the walk's stuck counter on Oblivion after genuine
    /// net progress toward `goal`, never from lateral shuffling around the same
    /// obstacle.
    pub fn may_reset_stuck(&mut self, feet: [f32; 3], goal: [f32; 3], unstuck_units: f32) -> bool {
        if !nvf_assets::data::oblivion_game() {
            return true;
        }
        self.may_reset_stuck_inner(feet, goal, unstuck_units)
    }

    fn may_reset_stuck_inner(&mut self, feet: [f32; 3], goal: [f32; 3], unstuck_units: f32) -> bool {
        let cur_dist = distance(feet, goal);
        if !cur_dist.is_finite() {
            return false;
        }
        let Some(best) = self.best_goal_dist else {
            self.best_goal_dist = Some(cur_dist);
            return false;
        };
        if cur_dist + unstuck_units < best {
            self.best_goal_dist = Some(cur_dist);
            true
        } else {
            false
        }
    }

    /// Records a collision replan against an optional blocker ref, returning the
    /// persistent retry count so repeated hits on the same obstacle escalate
    /// cleanly instead of resetting to `1 of 3`.
    pub fn note_replan(
        &mut self,
        blocker: Option<u32>,
        feet: [f32; 3],
        goal: [f32; 3],
        current_replans: u8,
    ) -> u8 {
        let cur_dist = distance(feet, goal);
        if cur_dist.is_finite() {
            self.best_goal_dist = Some(self.best_goal_dist.map_or(cur_dist, |b| b.min(cur_dist)));
        }
        self.total_replans = self.total_replans.saturating_add(1);
        let obs_hits = if let Some(id) = blocker {
            if let Some((_, count)) = self.obstacle_hits.iter_mut().find(|(r, _)| *r == id) {
                *count = count.saturating_add(1);
                *count
            } else {
                self.obstacle_hits.push((id, 1));
                1
            }
        } else {
            0
        };
        let mut next = current_replans.saturating_add(1).max(obs_hits);
        if self.total_replans >= 9 {
            next = next.max(4);
        }
        next
    }

    fn update(&mut self, base: f64, world: Option<u32>, feet: [f32; 3]) -> f64 {
        if self.origin.map(|(id, _)| id) != world {
            self.previous += self.best;
            self.best = 0.;
            self.origin = world.map(|id| (id, feet));
        }
        if let Some((_, from)) = self.origin {
            let distance = (feet[0] - from[0]).hypot(feet[1] - from[1]);
            if distance.is_finite() {
                self.best = self.best.max(distance);
            }
        }
        // [design] Allow a conservative 80 game units/s beyond three
        // exterior cells of progress, capped at one simulated hour.
        base + f64::from((self.previous + self.best - 12288.).max(0.) / 80.).min(3600.)
    }
}
/// [design] Oblivion melee flank steering around a friendly actor blocking the
/// direct line to a hostile target. Instead of toggling left/right every second
/// (which yields zero net displacement behind allies during `MQ04` Weynon Priory),
/// commit to the open lateral side derived from the 2D cross product of
/// `(target - eye)` and `(blocker - eye)`, push forward to circle around the
/// ally, and flip sides only after staying blocked for a full flank cycle.
pub fn avoid_blocker(
    eye: [f32; 3],
    target: [f32; 3],
    blocker: [f32; 3],
    stuck_secs: f64,
    prev_side: Option<f32>,
    is_melee: bool,
) -> (f32, f32, f32) {
    const FLIP_AFTER_SECS: f64 = 2.5;
    let dx = target[0] - eye[0];
    let dy = target[1] - eye[1];
    let bx = blocker[0] - eye[0];
    let by = blocker[1] - eye[1];
    // Positive cross => blocker lies to the left of player->target line (in XY where
    // +heading turns clockwise: forward = (sin h, cos h), right = (cos h, -sin h)).
    // So blocker on left => strafe right (+1.0); blocker on right => strafe left (-1.0).
    let cross = dx * by - dy * bx;
    let preferred = if cross.abs() > 1e-2 {
        if cross > 0.0 { 1.0 } else { -1.0 }
    } else {
        1.0
    };
    let cycle = (stuck_secs.max(0.0) / FLIP_AFTER_SECS).floor() as i64;
    let base_side = prev_side.filter(|s| s.abs() > 0.5).unwrap_or(preferred);
    let side = if cycle % 2 == 0 { base_side } else { -base_side };
    let forward = if is_melee { 0.85 } else { 0.0 };
    (side, forward, base_side)
}

#[test]
fn ally_blocker_flanks_without_oscillating_and_advances_in_melee() {
    let eye = [0.0, 0.0, 112.0];
    let target = [0.0, 300.0, 112.0];
    // Blocker offset slightly left (-X) -> choose right flank (+1.0) and push forward.
    let (s0, f0, base) = avoid_blocker(eye, target, [-25.0, 120.0, 112.0], 0.0, None, true);
    assert_eq!(s0, 1.0);
    assert_eq!(base, 1.0);
    assert!(f0 > 0.5);
    // Remains committed through 1.0s and 2.0s instead of oscillating back left!
    let (s1, _, _) = avoid_blocker(eye, target, [-25.0, 120.0, 112.0], 1.1, Some(base), true);
    let (s2, _, _) = avoid_blocker(eye, target, [-25.0, 120.0, 112.0], 2.2, Some(base), true);
    assert_eq!(s1, 1.0);
    assert_eq!(s2, 1.0);
    // After a full 2.5s flank cycle still blocked, flips cleanly to break corner traps.
    let (s3, _, _) = avoid_blocker(eye, target, [-25.0, 120.0, 112.0], 2.6, Some(base), true);
    assert_eq!(s3, -1.0);
    // Blocker on right (+X) -> choose left flank (-1.0).
    let (sr, _, _) = avoid_blocker(eye, target, [30.0, 120.0, 112.0], 0.0, None, true);
    assert_eq!(sr, -1.0);
    // Ranged keeps forward 0.0.
    let (_, fr, _) = avoid_blocker(eye, target, [-10.0, 120.0, 112.0], 0.0, None, false);
    assert_eq!(fr, 0.0);
}

#[test]
fn skingrad_jail_door_detected_and_unlocked_along_pgrd() {
    // Exact Oblivion.esm coordinates from `SkingradCastleDungeon` (`ShumgroYarugRef`
    // failure in `HouseSkingrad` / `HouseSkingradQuest`): player at `(1185, -310, -287)`
    // walking west toward `PGRD[12]` `(1060, -310, -288)` through locked bar door
    // `SkingradPCCellDoorRef` (`0x000937E7`) pivoted at `(1154, -362, -212)`.
    let feet = [1185.0, -310.0, -287.0];
    let dir = [-1.0, 0.0];
    let doors = [
        (0x0009_37E7, [1154.0, -362.0, -212.0]),
        (0x0002_0095, [893.0, -10.0, -209.0]),
    ];
    assert_eq!(grid_door_ahead_candidate(feet, dir, doors), Some(0x0009_37E7));
    assert_eq!(grid_door_action(true), GridDoorAction::PickLockThenActivate);
    assert_eq!(grid_door_action(false), GridDoorAction::Activate);
    // Out-of-range door is ignored.
    assert_eq!(
        grid_door_ahead_candidate(feet, dir, [(0x0002_0095, [893.0, -10.0, -209.0])]),
        None
    );
    // Far-behind door (>72u away) is ignored.
    assert_eq!(
        grid_door_ahead_candidate(feet, dir, [(0x0000_0001, [1290.0, -310.0, -287.0])]),
        None
    );
}

#[test]
fn pilot_auto_confirm_leaves_real_player_chargen_open() {
    use fnv_game::oblivion_chargen::OblivionMenuKind;
    use nvf_play::chargen::{ChargenMenus, OblivionChargenMenu, OpenMenu};
    let mut app = App::new();
    let mut menus = ChargenMenus::default();
    let card = OblivionChargenMenu {
        player_name: String::new(),
        female: false,
        kind: OblivionMenuKind::RaceMenu,
        races: Vec::new(),
        classes: Vec::new(),
        birthsigns: Vec::new(),
        selected_race: 0,
        selected_class: 0,
        selected_birthsign: 0,
        race_tab: 0,
        editing_name: false,
        hair_idx: 0,
        hair_color_idx: 0,
        eye_idx: 0,
        face_sliders: [0.0; 6],
        hair_options: Vec::new(),
        eye_options: Vec::new(),
        draft: None,
        custom_class: None,
        last_error: None,
    };
    menus.open = Some(OpenMenu::Oblivion(card));
    app.insert_resource(menus);
    app.add_systems(
        Update,
        auto_confirm_chargen_for_pilot.run_if(resource_exists::<PilotActive>),
    );
    // Without PilotActive, real player's chargen stays paused (world_unheld == false).
    #[derive(Resource, Default)]
    struct Seen(Option<bool>);
    app.init_resource::<Seen>();
    app.add_systems(
        Update,
        |menus: Option<Res<ChargenMenus>>, mut seen: ResMut<Seen>| {
            seen.0 = Some(crate::world_unheld(menus, None));
        },
    );
    app.update();
    assert_eq!(app.world().resource::<Seen>().0, Some(false));
}

/// Idempotently blacklists a disabled load door in `tried` so route planning
/// excludes it instead of looping on `Outcome::Disabled` (e.g. `0x04000D40` in `MS05`/`MS13`).
/// Returns `true` when the door was newly added and callers should replan.
pub fn blacklist_disabled_door(tried: &mut Vec<(u32, String)>, door: u32, reason: &str) -> bool {
    if tried.iter().any(|(d, _)| *d == door) {
        return false;
    }
    tried.push((door, reason.to_string()));
    true
}

/// Returns `true` when `live` sits near world origin (`|pos| < 64u`) while the
/// authoritative ESM placement sits far away (`|placed| > 1024u`), indicating a
/// corrupted origin pose (such as `SavlianMatiusRef` `0x00028A7A` resolving to
/// `(-9, -1, 1)` instead of `(-144866.2, -20019.7, 11366.6)` in `MQ03`).
pub fn is_corrupted_origin_pose(live: [f32; 3], placed: [f32; 3]) -> bool {
    let live_mag = live[0].hypot(live[1]).hypot(live[2]);
    let placed_mag = placed[0].hypot(placed[1]).hypot(placed[2]);
    live_mag < 64.0 && placed_mag > 1024.0
}

/// Keep a resident's cell and position together. During a crossing the cell
/// may update before its pose. Never snap an interior pose to a distant
/// exterior PGRD and then append the original coordinates to that walk.
pub fn route_pose(game: &Game<'_>, id: FormId) -> Option<(Option<FormId>, [f32; 3])> {
    let refs = game.world.placed;
    let placed = refs.get(id);
    let (cell, pos) = resolve_actor_pos(
        game.world.peek(id).map(|s| (s.cell, s.pos)),
        placed.map(|p| (p.cell, p.pos)),
        game.teleported.contains(&id),
    )?;
    if placed.is_some_and(|r| crate::ai::is_tes4_resident_sig(&r.sig)) {
        let cell = cell?;
        if let Some(world) = refs.world_of(cell) {
            // Persistent cells have no local grid square. At a normal exterior
            // seam the actor may already be in a neighboring square.
            if refs.world_persistent.get(&world) != Some(&cell)
                && refs.world_cell_at(world, pos) != Some(cell)
            {
                let (x, y) = fnv_world::cell_of(pos[0], pos[1]);
                let grid = refs.world_grid.get(&world)?;
                if !(-1..=1).any(|dx| (-1..=1).any(|dy| {
                    grid.get(&(x.saturating_add(dx), y.saturating_add(dy))) == Some(&cell)
                })) {
                    return None;
                }
            }
        }
    }
    Some((cell, pos))
}

/// Resolves an Oblivion actor's cell and position, rejecting corrupted near-origin
/// live poses unless the actor was explicitly moved there via script `teleported`.
pub fn resolve_actor_pos(
    live: Option<(Option<FormId>, [f32; 3])>,
    placed: Option<(Option<FormId>, [f32; 3])>,
    teleported: bool,
) -> Option<(Option<FormId>, [f32; 3])> {
    match (live, placed) {
        (Some(l), Some(p)) if !teleported && is_corrupted_origin_pose(l.1, p.1) => Some(p),
        (Some(l), _) => Some(l),
        (None, Some(p)) => Some(p),
        (None, None) => None,
    }
}

/// Pure classifier for whether an Oblivion actor should be treated as a hostile
/// pilot combat target. Rejects passive livestock (`WeynonPriorySheepRam`,
/// `AIDT.aggression <= 5`) and friendly non-hostile NPCs (`Eronor`, `aggr <= 5`,
/// `responsibility >= 50`) unless scripted into combat against the player via
/// `StartCombat` (`forced == true`).
pub fn classify_oblivion_threat(
    aggression: i64,
    responsibility: i64,
    base_edid: &str,
    forced_against_player: bool,
) -> bool {
    if forced_against_player {
        return true;
    }
    if aggression <= 5 {
        let lower = base_edid.to_ascii_lowercase();
        let passive_livestock = ["sheep", "ram", "deer", "doe", "stag", "buck", "cow", "pig", "goat", "horse"]
            .iter()
            .any(|k| lower.contains(k));
        if passive_livestock || responsibility >= 50 {
            return false;
        }
        return false;
    }
    true
}

/// Casts knee- and chest-high rays along `dir` to identify the static/dynamic
/// reference blocking the pilot so persistent retry budgets key on the actual
/// obstacle (e.g. MS12 `0007BE46`).
pub fn forward_blocker_ref(
    phys: &mut nvf_play::phys::PhysState,
    feet: [f32; 3],
    dir: [f32; 2],
) -> Option<u32> {
    use fnv_phys::world::{Filter, Owner};
    let norm = dir[0].hypot(dir[1]);
    if norm <= 1e-4 {
        return None;
    }
    let ray_dir = [dir[0] / norm, dir[1] / norm, 0.0];
    let mut filter = Filter {
        no_actors: true,
        ..Default::default()
    };
    filter.exclude_layers.insert(fnv_phys::layers::TRIGGER);
    for up in [25.0, 90.0] {
        let hit = phys.ray([feet[0], feet[1], feet[2] + up], ray_dir, 100.0, filter.clone());
        if let Some(Owner::Ref { form_id, .. }) = hit.map(|h| h.owner) {
            return Some(form_id);
        }
    }
    None
}

/// Checks whether `actor` is a genuine hostile Oblivion threat for pilot combat
/// (excluding passive sheep `0x00027389` and friendly monk Eronor `0x00028C8E` in `MQ04`).
pub fn is_valid_oblivion_threat(game: &Game<'_>, actor: FormId) -> bool {
    if !game.is_oblivion() {
        return true;
    }
    // Let the CharacterGen crumble rats collapse `0003E31C` before treating them
    // as pilot combat targets so `--pilot` does not soft-lock `MQ01`.
    if (actor == FormId(0x37e41) || actor == FormId(0x37e42))
        && !crate::ai::collapsed(game, FormId(0x3e31c), None)
    {
        return false;
    }
    let forced = game.awareness.forced.contains(&(actor, FormId::PLAYER_REF));
    if forced {
        return true;
    }
    let base = game
        .world
        .peek(actor)
        .map(|s| s.base)
        .or_else(|| game.world.placed.get(actor).map(|p| p.base));
    let Some(base_id) = base else {
        return true;
    };
    let edid = game
        .world
        .forms
        .get(base_id)
        .and_then(|b| b.edid.clone())
        .unwrap_or_default();
    let (aggr, resp) = game
        .data
        .actors
        .get(&base_id)
        .map(|d| (d.aggression.unwrap_or(5), d.responsibility.unwrap_or(0)))
        .unwrap_or((5, 0));
    classify_oblivion_threat(aggr, resp, &edid, false)
}

#[test]
fn disabled_door_is_excluded_and_blacklisted_without_looping() {
    let mut tried = Vec::new();
    let door = 0x0400_0D40;
    assert!(blacklist_disabled_door(&mut tried, door, "activation returned disabled"));
    assert!(!blacklist_disabled_door(&mut tried, door, "activation returned disabled"));
    assert_eq!(tried.len(), 1);
    assert_eq!(tried[0].0, door);
}

#[test]
fn savlian_origin_pose_falls_back_to_esm_placement() {
    let esm = (Some(FormId(0x0003_C3D8)), [-144866.2, -20019.7, 11366.6]);
    let bad_live = (Some(FormId(0x0003_C3D8)), [-9.0, -1.0, 1.0]);
    assert_eq!(resolve_actor_pos(Some(bad_live), Some(esm), false), Some(esm));
    // Explicitly teleported actor keeps its live position.
    assert_eq!(resolve_actor_pos(Some(bad_live), Some(esm), true), Some(bad_live));
    // Normally moved actor (far from origin) keeps its live position.
    let moved = (Some(FormId(0x0003_C3D8)), [-144200.0, -19800.0, 11400.0]);
    assert_eq!(resolve_actor_pos(Some(moved), Some(esm), false), Some(moved));
    // Actor legitimately placed near world origin keeps its live position.
    let origin_esm = (Some(FormId(0x1000)), [10.0, 20.0, 0.0]);
    assert_eq!(resolve_actor_pos(Some(bad_live), Some(origin_esm), false), Some(bad_live));
}

#[test]
fn mq04_sheep_and_eronor_excluded_while_mythic_dawn_and_hostiles_kept() {
    // MQ04MythicDawnAgent03Ref: AIDT aggr=0, resp=0, scripted StartCombat -> valid threat.
    assert!(classify_oblivion_threat(0, 0, "MQ04MythicDawnAgent03", true));
    // EronorRef: AIDT aggr=0, conf=10, resp=80, not forced -> excluded.
    assert!(!classify_oblivion_threat(0, 80, "Eronor", false));
    // CreatureRamWeynonPrioryRef: AIDT aggr=5, conf=35, resp=0, sheep -> excluded.
    assert!(!classify_oblivion_threat(5, 0, "WeynonPriorySheepRam", false));
    // Genuine aggressive hostile (e.g. wolf/bandit aggr=80) -> valid threat.
    assert!(classify_oblivion_threat(80, 0, "CreatureWolf", false));
}

#[test]
fn long_walk_earns_bounded_time_without_credit_for_loops() {
    let mut p = ExteriorProgress::default();
    let mut at = |world, x| p.update(240., world, [x, 0., 0.]);
    assert_eq!(at(None, -100000.), 240.);
    assert_eq!(at(Some(60), 0.), 240.);
    assert_eq!(at(Some(60), 1000.), 240.);
    let long = at(Some(60), 65000.);
    assert!(long > 650.);
    assert_eq!(at(Some(60), 0.), long);
    assert_eq!(at(Some(60), 65000.), long);
    assert_eq!(at(None, -99999.), long);
    assert_eq!(at(Some(42), -99999.), long);
    assert_eq!(at(Some(42), 1e9), 3840.);
}

/// Decides whether a moving target has shifted far enough to discard the
/// current PGRD path and run a full replan. Prevents stop-and-replan churn
/// behind patrolling exterior NPCs (e.g. Hieronymus Lex in `TG03Elven`).
pub fn should_replan_moving_target(
    feet: [f32; 3],
    old_goal: [f32; 3],
    new_pos: [f32; 3],
    same_space: bool,
) -> bool {
    if !same_space {
        return true;
    }
    let drift = (new_pos[0] - old_goal[0]).hypot(new_pos[1] - old_goal[1]);
    let dist = (old_goal[0] - feet[0]).hypot(old_goal[1] - feet[1]);
    let threshold = if dist <= 512.0 {
        160.0
    } else {
        (dist * 0.25).clamp(256.0, 1024.0)
    };
    drift > threshold
}

#[test]
fn multi_leg_fast_travel_resets_per_step_and_skips_used_markers() {
    let mut ft = FastTravel::default();
    let refs = fnv_sim::RefTable::default();
    let map = DataState::default();
    let m1 = nvf_play::pipboy::data::read::Marker {
        form: 0x101,
        world: 60,
        pos: [100_000.0, 0.0, 0.0],
        kind: 3,
        flags: 3,
        name: "Anvil".into(),
        radius: 0.0,
        reputation: None,
    };
    let m2 = nvf_play::pipboy::data::read::Marker {
        form: 0x102,
        world: 60,
        pos: [200_000.0, 0.0, 0.0],
        kind: 3,
        flags: 3,
        name: "Cheydinhal".into(),
        radius: 0.0,
        reputation: None,
    };
    let here = Place {
        space: Space::World(60),
        pos: [0.0, 0.0, 0.0],
    };
    let dest = Place {
        space: Space::World(60),
        pos: [205_000.0, 0.0, 0.0],
    };
    ft.sync_step((0, 1));
    assert!(ft.should_scan(here, dest, 60, 0));
    assert!(ft.may_request(0., true));
    ft.missed = Some((here, dest, 0));
    assert!(!ft.should_scan(here, dest, 60, 0));
    assert!(ft.should_scan(here, dest, 60, 1));
    assert!(!ft.should_scan(Place { space: Space::Interior(42), ..here }, dest, 60, 0));
    assert!(ft.should_scan(here, dest, 60, 0));
    ft.missed = Some((here, dest, 0));
    ft.sync_step((0, 2));
    assert!(ft.should_scan(here, dest, 60, 0));
    let mut fort = m1.clone();
    fort.kind = 6;
    fort.name = "Fort".into();
    for flags in 0..=3 {
        fort.flags = flags;
        assert_eq!(nearest_marker(std::slice::from_ref(&fort), &map, &refs, 60, here, dest, &[])
            .is_some(), flags == 3);
    }
    let mut near = m1.clone();
    for x in [299., 317., 15_000., 395_000.] {
        near.pos[0] = x;
        assert!(nearest_marker(
            std::slice::from_ref(&near),
            &map,
            &refs,
            60,
            here,
            dest,
            &[]
        )
        .is_none());
    }
    near.pos[0] = 15_001.;
    assert!(nearest_marker(&[near], &map, &refs, 60, here, dest, &[]).is_some());
    // Step 1 selects the closest eligible marker (m2).
    ft.sync_step((0, 1));
    assert_eq!(
        nearest_marker(&[m1.clone(), m2.clone()], &map, &refs, 60, here, dest, &ft.used_markers)
            .map(|(_, id)| id),
        Some(0x102)
    );
    // Marking m2 used on step 1 prevents re-jumping to m2 on the same step.
    ft.note_used(0x102);
    assert_eq!(
        nearest_marker(&[m1.clone(), m2.clone()], &map, &refs, 60, here, dest, &ft.used_markers)
            .map(|(_, id)| id),
        Some(0x101)
    );
    // Advancing to step 2 clears used_markers so a subsequent long leg jumps again.
    ft.sync_step((0, 2));
    assert!(ft.used_markers.is_empty());
    assert_eq!(
        nearest_marker(&[m1, m2], &map, &refs, 60, here, dest, &ft.used_markers)
            .map(|(_, id)| id),
        Some(0x102)
    );
}

#[test]
fn moving_target_pursuit_avoids_churn_and_replans_on_space_or_large_drift() {
    let feet = [0.0, 0.0, 0.0];
    let old = [2000.0, 0.0, 0.0];
    // Small patrol step (120u) at 2000u distance must NOT trigger a PGRD replan.
    assert!(!should_replan_moving_target(feet, old, [2120.0, 0.0, 0.0], true));
    // Large shift (>500u at 2000u distance) MUST replan.
    assert!(should_replan_moving_target(feet, old, [2600.0, 0.0, 0.0], true));
    // Space change (entering/exiting a cell/city) ALWAYS replans.
    assert!(should_replan_moving_target(feet, old, [2010.0, 0.0, 0.0], false));
    // Close range (<=512u) skips minor 100u shifts so dialogue closes cleanly.
    assert!(!should_replan_moving_target(feet, [300.0, 0.0, 0.0], [400.0, 0.0, 0.0], true));
    assert!(should_replan_moving_target(feet, [300.0, 0.0, 0.0], [480.0, 0.0, 0.0], true));
}

#[test]
fn pilot_melee_reach_fits_within_live_oblivion_weapon_reach() {
    let mut world = fnv_sim::World::new(
        Box::leak(Box::new(fnv_sim::forms::FormStore::default())),
        Box::leak(Box::new(fnv_sim::refs::RefTable::default())),
        fnv_sim::SimConfig::default(),
    );
    let reach = crate::oblivion_combat::pilot_melee_reach(&mut world, false);
    assert!(
        reach >= 90.0 && reach.hypot(48.0) <= 110.0,
        "melee reach {reach} must land inside 110u 3D strike sphere (hypot={})",
        reach.hypot(48.0)
    );
}

#[test]
fn grounded_and_refusal_cooldown_both_gate_travel() {
    let mut ft = FastTravel {
        retry_after: 8.,
        ..Default::default()
    };
    ft.sync_step((1, 2));
    assert!(!ft.may_request(7.99, true));
    assert!(!ft.may_request(9., false));
    assert!(ft.may_request(8., true));
}

#[test]
fn snap_respects_world_and_height() {
    let p = |space, z| Place {
        space,
        pos: [0., 0., z],
    };
    let from = p(Space::World(60), 0.);
    let interior = p(Space::Interior(60), 0.);
    let near = p(from.space, 2000.);
    let points = [
        interior,
        p(Space::World(1), 0.),
        p(from.space, -3000.),
        near,
    ];
    assert_eq!(exterior_snap(from, points.into_iter()), Some(near));
    assert_eq!(exterior_snap(interior, points.into_iter()), None);
}

#[test]
fn fast_travel_rejects_ms23_sq04_route_regressions_and_enforces_monotonic_savings() {
    // Reproduce MS23 (160,951 -> 172,100, +11,149u) and SQ04 (68,235 -> 69,421, +1,186u)
    // route regressions where a jump fails to save >= 15,000u.
    assert!(!route_improves_by(160_951.0, 172_100.0, FT_MIN_SAVINGS));
    assert!(!route_improves_by(68_235.0, 69_421.0, FT_MIN_SAVINGS));
    assert!(!route_improves_by(160_951.0, 146_000.0, FT_MIN_SAVINGS));
    assert!(route_improves_by(160_951.0, 145_950.0, FT_MIN_SAVINGS));

    let refs = fnv_sim::RefTable::default();
    let map = DataState::default();
    let mk = |form, x, name: &str| nvf_play::pipboy::data::read::Marker {
        form,
        world: 60,
        pos: [x, 0.0, 0.0],
        kind: 3,
        flags: 3,
        name: name.into(),
        radius: 0.0,
        reputation: None,
    };
    let here = Place { space: Space::World(60), pos: [0.0, 0.0, 0.0] };
    let dest = Place { space: Space::World(60), pos: [100_000.0, 0.0, 0.0] };
    // Marker within 4,000u of player (e.g. 2,500u) is rejected.
    let close = mk(0x201, 2_500.0, "NearTown");
    assert!(candidate_markers(&[close], &map, &refs, 60, here, dest, None, &[], None, None).is_empty());
    // Marker that saves only 10,000u (< 15,000u) is rejected.
    let small_save = mk(0x202, 10_000.0, "SmallSave");
    assert!(candidate_markers(&[small_save], &map, &refs, 60, here, dest, None, &[], None, None).is_empty());
    // Marker saving 40,000u passes initially, then a worse marker after confirmation is rejected.
    let good = mk(0x203, 40_000.0, "GoodTown");
    let worse = mk(0x204, 25_000.0, "WorseTown");
    let mut ft = FastTravel::default();
    ft.sync_step((0, 7));
    let first = candidate_markers(&[good.clone(), worse.clone()], &map, &refs, 60, here, dest, None, &ft.used_markers, ft.best_remaining, None);
    assert_eq!(first.first().map(|c| (c.0, c.1)), Some((60_000.0, 0x203)));
    ft.note_confirmed(0x203, 60_000.0);
    // Even from a position farther back, neither used 0x203 nor worse 0x204 (75,000u remaining >= 60,000u) is allowed.
    assert!(candidate_markers(&[good, worse], &map, &refs, 60, here, dest, None, &ft.used_markers, ft.best_remaining, None).is_empty());
}

#[test]
fn ms12_collision_retry_budget_persists_per_obstacle_across_lateral_moves() {
    let mut progress = ExteriorProgress::default();
    let goal = [10_000.0, 0.0, 0.0];
    let obstacle = Some(0x0007_BE46);
    let mut replans = 0u8;
    // First collision at x=0 records best_goal_dist=10,000 and replan 1.
    replans = progress.note_replan(obstacle, [0.0, 0.0, 0.0], goal, replans);
    assert_eq!(replans, 1);
    // Moving 500u laterally (still ~10,012u from goal) must NOT reset the stuck counter.
    assert!(!progress.may_reset_stuck_inner([0.0, 500.0, 0.0], goal, 300.0));
    replans = progress.note_replan(obstacle, [0.0, 500.0, 0.0], goal, replans);
    assert_eq!(replans, 2);
    replans = progress.note_replan(obstacle, [0.0, 900.0, 0.0], goal, replans);
    assert_eq!(replans, 3);
    replans = progress.note_replan(obstacle, [0.0, 1200.0, 0.0], goal, replans);
    assert_eq!(replans, 4);
    // Even after genuine net progress (>300u closer to goal) resets spatial replans,
    // hitting `0007BE46` again resumes from its persistent count instead of `1 of 3`.
    assert!(progress.may_reset_stuck_inner([500.0, 0.0, 0.0], goal, 300.0));
    assert_eq!(progress.note_replan(obstacle, [500.0, 0.0, 0.0], goal, 0), 5);
}

#[test]
fn snag_jumps_and_strafes_before_spending_each_replan() {
    let mut intent = nvf_play::player::MoveIntent::default();
    let mut dodge = None;
    let mut attempts = 0;
    assert!(unstick(&mut intent, &mut dodge, &mut attempts, 0, 1.));
    assert!(intent.jump && intent.forward > 0. && intent.right > 0.);
    assert_eq!(dodge, Some((2.2, 1.)));
    assert!(!unstick(&mut intent, &mut dodge, &mut attempts, 0, 6.));
    assert!(unstick(&mut intent, &mut dodge, &mut attempts, 1, 10.));
    assert!(intent.right < 0.);
}

#[test]
fn wall_groups_are_reversible_and_ladder_reach_is_local() {
    assert!(secret_base("TowerEntranceWallAnim01"));
    assert!(secret_base("ARSecretWall01"));
    assert!(!secret_base("SecretLever"));
    assert_eq!(passage_open("Unequip"), Some(true));
    assert_eq!(passage_open("Forward"), Some(true));
    assert_eq!(passage_open("Backward"), Some(false));
    assert_eq!(passage_open("Idle"), None);
    assert!(ladder_reach([0.; 3], [100., 0., 380.]).is_some());
    assert!(ladder_reach([0.; 3], [200., 0., 380.]).is_none());
    assert!(ladder_reach([0.; 3], [10., 0., 800.]).is_none());
}

#[test]
fn city_gate_reach_rejects_far_targets() {
    // Tall exterior city gates (Chorrol 0000092F dz=221.4u, SEManiaCityGateInner dz=528.9u).
    assert!(door_reach_ok([0.0, 0.0, 0.0], [180.0, 0.0, 221.4], 100.0, true, true));
    assert!(door_reach_ok([0.0, 0.0, 0.0], [180.0, 0.0, 528.9], 100.0, true, true));
    assert!(!door_reach_ok([0.0, 0.0, 0.0], [320.0, 0.0, 221.4], 100.0, true, true));
    assert!(!door_reach_ok([0.0, 0.0, 0.0], [100.0, 0.0, 600.0], 100.0, true, true));
    // Regular load door allows moderate vertical offset without skipping across floors.
    assert!(door_reach_ok([0.0, 0.0, 0.0], [100.0, 0.0, 220.0], 100.0, false, true));
    assert!(!door_reach_ok([0.0, 0.0, 0.0], [100.0, 0.0, 350.0], 100.0, false, true));
    assert!(is_city_gate_edid("CastleChorrolCityDoor01"));

}

#[test]
fn fast_travel_no_eligible_marker_logs_once_per_step_and_cell() {
    let mut ft = FastTravel::default();
    let dest = Place {
        space: Space::World(60),
        pos: [10_250.0, 20_500.0, 100.0],
    };
    ft.sync_step((0, 3));
    assert!(ft.should_log_no_marker(dest));
    // Same step and same 1024u bucket: deduplicated.
    for _ in 0..9 {
        assert!(!ft.should_log_no_marker(Place {
            pos: [10_300.0, 20_510.0, 105.0],
            ..dest
        }));
    }
    // New target cell on same step logs once.
    let other_cell = Place {
        pos: [14_000.0, 20_500.0, 100.0],
        ..dest
    };
    assert!(ft.should_log_no_marker(other_cell));
    assert!(!ft.should_log_no_marker(other_cell));
    // New quest step resets the dedupe flag even for the original destination.
    ft.sync_step((0, 4));
    assert!(ft.should_log_no_marker(dest));
}

#[cfg(test)]
#[path = "pilot_safety_tests.rs"]
pub(crate) mod pilot_safety_tests;

// [design] Check a proposed walking chord against the live controller dimensions.
// Sweeps cover the whole chord. Overlapping support probes follow the foot pad,
// including both endpoints, without snapping to a different floor.
fn player_filter(phys: &nvf_play::phys::PhysState) -> fnv_phys::Filter {
    let mut filter = fnv_phys::Filter::excluding(
        phys.player
            .as_ref()
            .map_or(fnv_phys::world::Key::Character(0), |c| c.key()),
    );
    // Character owners are distinct from the BIPED hit-volume layers.
    // Mirror the controller: when crowd clipping owns actor separation,
    // another capsule is neither floor nor a static movement obstruction.
    filter.no_actors = phys.player.as_ref().is_some_and(|c| c.passes_characters);
    filter.exclude_layers = fnv_phys::layers::character_ignores().union(fnv_phys::layers::actor_volumes());
    filter.exclude_layers.insert(fnv_phys::layers::TRIGGER);
    filter
}

fn supported(phys: &mut nvf_play::phys::PhysState, at: [f32; 3], up: f32, down: f32) -> Option<[f32; 3]> {
    let filter = player_filter(phys);
    support_with_filter(phys, at, up, down, &filter)
}

fn support_sample_with_filter(
    phys: &mut nvf_play::phys::PhysState,
    at: [f32; 3],
    up: f32,
    down: f32,
    filter: &fnv_phys::Filter,
    require_walkable_normal: bool,
) -> Option<[f32; 3]> {
    let p = phys.player.as_ref()?.params;
    let q = phys.world.queries_no_hitvol();
    // [design] Cast just the top cap upwards. The lower hemisphere may
    // already touch the next riser, which says nothing about headroom.
    let crown = [at[0], at[1], at[2] + p.height - 2.0 * p.radius];
    let raised = [at[0], at[1], crown[2] + up];
    let available_lift = match q.sweep_capsule(crown, raised, p.radius, 2.0 * p.radius, filter) {
        Some(hit) if hit.fraction <= 0.0 => return None,
        Some(hit) => (hit.distance - p.skin).max(0.0),
        None => up,
    };
    let start = [at[0], at[1], at[2] + available_lift];
    let end = [at[0], at[1], at[2] - down];
    // A rounded contact can be on a neighboring tread while the center is
    // beyond its edge. Require an independent load-bearing center sample.
    let floor = q.ray(start, [0., 0., -1.], available_lift + down, filter)?;
    let max_slope_cos = p.max_slope_deg.to_radians().cos();
    if !floor_normal_ok(floor.normal[2], max_slope_cos, !require_walkable_normal) {
        return None;
    }
    let hit = q.sweep_capsule(start, end, p.radius, p.height, filter)?;
    if hit.fraction <= 0.0 {
        return None;
    }
    let cap_z = start[2] + (end[2] - start[2]) * hit.fraction;
    if cap_z - floor.point[2] > p.stair_step_height.max(p.step_height) + p.skin {
        return None;
    }
    Some([at[0], at[1], cap_z.max(floor.point[2]) + p.skin])
}

fn support_with_filter(
    phys: &mut nvf_play::phys::PhysState,
    at: [f32; 3],
    up: f32,
    down: f32,
    filter: &fnv_phys::Filter,
) -> Option<[f32; 3]> {
    support_sample_with_filter(phys, at, up, down, filter, true)
}

pub fn safe_walk(phys: &mut nvf_play::phys::PhysState, from: [f32; 3], to: [f32; 3]) -> bool {
    walk_clearance(phys, from, to, &[])
}

/// [design] Floor surface normal check: requires `normal_z >= max_slope_cos` on normal
/// walkable ground, or `normal_z >= 0.0` during a bounded riser/bevel crossing so vertical
/// stair risers are allowed while downward-facing overhangs/ceilings (`normal_z < 0.0`)
/// are always rejected.
fn floor_normal_ok(normal_z: f32, max_slope_cos: f32, allow_bevel: bool) -> bool {
    normal_z.is_finite()
        && if allow_bevel {
            normal_z >= 0.0
        } else {
            normal_z >= max_slope_cos
        }
}

/// [design] Maximum continuous horizontal span (in multiples of player capsule radius,
/// `1.5 * 22 = 33u`) permitted across non-walkable stair risers or exterior 128u terrain
/// vertex creases before requiring a confirmed walkable landing (`normal.z >= max_slope_cos`),
/// while strictly bounding vertical delta across the span to `stair_step_height + skin`.
const STEP_BEVEL_REACH_MULT: f32 = 1.5;

fn walk_clearance(phys: &mut nvf_play::phys::PhysState, from: [f32; 3], to: [f32; 3], openable: &[u32]) -> bool {
    let Some(p) = phys.player.as_ref().map(|c| c.params) else {
        return false;
    };
    let a = Vec3::from_array(from);
    let delta = Vec3::from_array(to) - a;
    let length = delta.truncate().length();
    if !a.is_finite() || !delta.is_finite() || length > 4096. || p.radius <= 0. || p.height < 2. * p.radius {
        return false;
    }
    let stride = (p.bottom_flat * 0.5).clamp(1., 4.);
    let steps = (length / stride).ceil().max(1.) as usize;
    let limit = p.stair_step_height.max(p.step_height) + p.skin;
    let max_bevel_span = p.radius * STEP_BEVEL_REACH_MULT;
    let step_dist = length / steps as f32;
    let mut filter = player_filter(phys);
    filter.exclude.extend(openable.iter().copied().map(fnv_phys::Key::Ref));
    let (mut last, mut bevel_run, mut bevel_start_z) =
        if let Some(walkable) = support_with_filter(phys, from, limit, limit, &filter) {
            (walkable, 0.0_f32, walkable[2])
        } else if let Some(bevel) = support_sample_with_filter(phys, from, limit, limit, &filter, false) {
            // [design] Allow starting on an already-supported beveled stair tread,
            // requiring a genuine walkable landing within `max_bevel_span` and `<= limit`.
            (bevel, step_dist, bevel[2])
        } else {
            return false;
        };
    if (last[2] - from[2]).abs() > limit {
        return false;
    }
    for i in 1..=steps {
        let mut point = (a + delta * (i as f32 / steps as f32)).to_array();
        point[2] = last[2];
        let next = if let Some(walkable) = support_with_filter(phys, point, limit, limit, &filter) {
            if bevel_run > 0.0 && (walkable[2] - bevel_start_z).abs() > limit {
                return false;
            }
            bevel_run = 0.0;
            bevel_start_z = walkable[2];
            walkable
        } else if i < steps && bevel_run + step_dist <= max_bevel_span {
            let Some(bevel) = support_sample_with_filter(phys, point, limit, limit, &filter, false) else {
                return false;
            };
            if (bevel[2] - bevel_start_z).abs() > limit {
                return false;
            }
            bevel_run += step_dist;
            bevel
        } else {
            return false;
        };
        if (next[2] - last[2]).abs() > limit {
            return false;
        }
        let mut high = last;
        high[2] = last[2].max(next[2]);
        let mut end = next;
        end[2] = high[2];
        let q = phys.world.queries_no_hitvol();
        for (u, v) in [(last, high), (high, end), (end, next)] {
            if u != v && q.sweep_capsule(u, v, p.radius, p.height, &filter).is_some() {
                return false;
            }
        }
        last = next;
    }
    bevel_run <= 0.0 && (last[2] - to[2]).abs() <= limit
}

// [design] A speculative endpoint is never a placement. Check the entire
// connection, including the joins to any locally baked route (when permitted by mode).
fn connection_with_navmesh(
    phys: &mut nvf_play::phys::PhysState,
    space: Space,
    feet: [f32; 3],
    goal: [f32; 3],
    allow_navmesh: bool,
) -> Option<f32> {
    if safe_walk(phys, feet, goal) {
        return Some(distance(feet, goal));
    }
    if !allow_navmesh {
        return None;
    }
    let route = crate::navmesh::with_shared_nav_cache(|c| {
        c.route_in_space_checked(space, feet, goal, phys, &[], 18_000, safe_walk)
    })
    .ok()?;
    let mut at = feet;
    let mut length = 0.;
    for next in route.points.into_iter().chain([goal]) {
        if !safe_walk(phys, at, next) {
            return None;
        }
        length += distance(at, next);
        at = next;
    }
    Some(length)
}

fn connection(phys: &mut nvf_play::phys::PhysState, space: Space, feet: [f32; 3], goal: [f32; 3]) -> Option<f32> {
    connection_with_navmesh(phys, space, feet, goal, true)
}

pub fn touches_goal(phys: &nvf_play::phys::PhysState, feet: [f32; 3], shapes: &[nvf_play::script_events::TriggerShape]) -> bool {
    phys.player.as_ref().is_some_and(|c| shapes.iter().any(|s| s.touches(&nvf_play::script_events::Capsule {
        feet, radius: c.params.radius, height: c.params.height,
    })))
}

pub fn trigger_goal(
    phys: &mut nvf_play::phys::PhysState,
    space: Space,
    feet: [f32; 3],
    shapes: &[nvf_play::script_events::TriggerShape],
) -> Option<[f32; 3]> {
    use nvf_play::script_events::Capsule;
    let p = phys.player.as_ref()?.params;
    let up = p.stair_step_height.max(p.step_height);
    let stand_off = (p.radius - p.skin).max(0.0);
    let mut candidates = Vec::new();
    let mut push_candidate = |phys: &mut nvf_play::phys::PhysState,
                              shape: &nvf_play::script_events::TriggerShape,
                              point: [f32; 3]| {
        let Some(at) = supported(phys, point, up, p.height) else {
            return;
        };
        if shape.touches(&Capsule {
            feet: at,
            radius: p.radius,
            height: p.height,
        }) && !candidates.contains(&at)
        {
            candidates.push(at);
        }
    };
    for shape in shapes {
        let center = Vec3::from_array(shape.pos);
        for sample in std::iter::once(Vec3::from_array(feet))
            .chain(std::iter::once(center))
            .chain((0..12).map(|i| {
                let (s, c) = (i as f32 * std::f32::consts::TAU / 12.).sin_cos();
                center + Vec3::new(s, c, 0.) * center.distance(Vec3::from_array(feet)).max(p.height)
            }))
            // A tall volume can straddle the floor even when its center is
            // more than one capsule height above it. Also project the radial
            // samples at foot level, keeping the normal support, overlap and
            // path checks for both elevations.
            .flat_map(|sample| {
                std::iter::once(sample).chain((sample.z > feet[2]).then(|| sample.with_z(feet[2])))
            })
        {
            let edge = shape.nearest_inside(sample.to_array(), p.skin);
            push_candidate(phys, shape, edge);
            let inset = shape.nearest_inside(sample.to_array(), p.radius);
            if inset != edge {
                push_candidate(phys, shape, inset);
            }
            // Wall-flush thin triggers may not fit a capsule center inside their
            // bounds even when standing right in front of them contacts the volume.
            let outward = Vec3::new(sample.x - edge[0], sample.y - edge[1], 0.0);
            let outward_len = outward.length();
            if outward_len > p.skin && stand_off > 0.0 {
                let front = Vec3::from_array(edge) + outward * (stand_off / outward_len);
                push_candidate(phys, shape, front.to_array());
            }
        }
    }
    candidates.sort_by(|a, b| distance(feet, *a).total_cmp(&distance(feet, *b)));
    let mut best = None;
    let mut cost = f32::INFINITY;
    let mut navmesh_attempts = 0usize;
    const MAX_NAVMESH_CANDIDATES: usize = 6;
    for at in candidates {
        if distance(feet, at) >= cost {
            continue;
        }
        if safe_walk(phys, feet, at) {
            cost = distance(feet, at);
            best = Some(at);
            continue;
        }
        if navmesh_attempts >= MAX_NAVMESH_CANDIDATES {
            continue;
        }
        navmesh_attempts += 1;
        if let Some(len) = connection(phys, space, feet, at).filter(|&x| x < cost) {
            cost = len;
            best = Some(at);
        }
    }
    best
}

pub fn switch_in_reach_from(phys: &mut nvf_play::phys::PhysState, eye: [f32; 3], switch: FormId, pos: [f32; 3]) -> bool {
    use bevy::math::Vec3;
    use fnv_phys::world::{Filter, Owner};

    let mut filter = Filter::default();
    filter.exclude_layers.insert(fnv_phys::layers::TRIGGER);
    filter.exclude_layers.insert(fnv_phys::layers::INVISIBLE_WALL);
    let delta = Vec3::from_array(pos) - Vec3::from_array(eye);
    let distance = delta.length();
    if !(0.0..=nvf_play::activate::pick::REACH).contains(&distance) {
        // A hanging control can have its pivot at the ceiling. Only an
        // actual first hit on that same reference grants surface reach.
        return nvf_assets::data::oblivion_game()
            && delta.is_finite()
            && delta.truncate().length() <= nvf_play::activate::pick::REACH
            && crate::navmesh::visible_interaction_surface(
                phys, switch, eye, [pos[0], pos[1], eye[2]],
                nvf_play::activate::pick::REACH, filter,
            );
    }
    if distance == 0.0 {
        return true;
    }
    phys.ray(eye, (delta / distance).to_array(), distance, filter)
        .is_none_or(|hit| matches!(hit.owner, Owner::Ref { form_id, .. } | Owner::Actor { form_id, .. } if form_id == switch.0))
}

pub fn switch_pose(
    phys: &mut nvf_play::phys::PhysState,
    space: Space,
    feet: [f32; 3],
    pos: [f32; 3],
    visible: impl FnMut(&mut nvf_play::phys::PhysState, [f32; 3]) -> bool,
) -> Option<[f32; 3]> {
    switch_pose_for_mode(crate::nav::OblivionNavMode::Hybrid, phys, space, feet, pos, visible)
}

/// Mode-aware version of [`switch_pose`]: in [`crate::nav::OblivionNavMode::ClassicPgrd`],
/// validates stand poses strictly via [`safe_walk`] without triggering a `RuntimeNavMesh`
/// bake; in `Hybrid`/`RuntimeNavMesh`, bounds navmesh probes so unreachable switches never
/// stall the main loop [design].
pub fn switch_pose_for_mode(
    mode: crate::nav::OblivionNavMode,
    phys: &mut nvf_play::phys::PhysState,
    space: Space,
    feet: [f32; 3],
    pos: [f32; 3],
    mut visible: impl FnMut(&mut nvf_play::phys::PhysState, [f32; 3]) -> bool,
) -> Option<[f32; 3]> {
    let p = phys.player.as_ref()?.params;
    let mut poses = Vec::new();
    for i in 0..12 {
        let (s, c) = (i as f32 * std::f32::consts::TAU / 12.).sin_cos();
        for r in [p.radius * 2., nvf_play::activate::pick::REACH * 0.75] {
            // Also sample the approach floor for overhead controls. Both
            // candidates require independent support, visibility and a route.
            let below = (pos[2] - feet[2] > p.height).then_some(feet[2]);
            for z in std::iter::once(pos[2]).chain(below) {
                let point = [pos[0] + s * r, pos[1] + c * r, z];
                if let Some(at) = supported(phys, point, p.step_height, p.height) {
                    if visible(phys, at) {
                        poses.push(at);
                    }
                }
            }
        }
    }
    poses.sort_by(|a, b| distance(feet, *a).total_cmp(&distance(feet, *b)));
    // Prefer direct `safe_walk` poses first (cheap, zero navmesh bake).
    if let Some(&direct) = poses.iter().find(|&&at| safe_walk(phys, feet, at)) {
        return Some(direct);
    }
    if mode == crate::nav::OblivionNavMode::ClassicPgrd {
        return None;
    }
    // Bound navmesh fallback probes per switch candidate to keep main-loop frame time safe.
    const MAX_SWITCH_NAVMESH_PROBES: usize = 4;
    poses
        .into_iter()
        .take(MAX_SWITCH_NAVMESH_PROBES)
        .find(|&at| connection_with_navmesh(phys, space, feet, at, true).is_some())
}

pub fn threat_eligible(g: &mut Game<'_>, id: FormId) -> bool {
    if g.with_player(id) {
        return false;
    }
    if !g.is_oblivion() {
        return true;
    }
    if g.is_dead(id) || g.is_ghost(id) || g.world.is_enabled(id) != Ok(true) {
        return false;
    }
    let hostile = g.would_attack_player_in_view(id);
    if g.coop_guest && g.coop_verdicts.contains(&id) {
        return hostile;
    }
    let target = g.fighting_target_of(id).or_else(|| {
        g.awareness.get(id).filter(|a| a.state == fnv_game::awareness::State::Combat)?.fighting
    });
    hostile || target == Some(FormId::PLAYER_REF)
}

#[derive(Default, Debug, Clone, Copy)]
pub struct TriggerContact {
    pub target: Option<FormId>,
    pub entered: bool,
}
impl TriggerContact {
    /// Seed the player action from the last published contact set, before
    /// the first walk tick can encounter a now-disabled target.
    pub fn for_action(action: &fnv_game::runner::Action, rt: &nvf_play::script::Runtime, id: FormId) -> Self {
        use fnv_game::runner::Action;
        if !rt.game.is_oblivion() {
            return Self::default();
        }
        match action {
            Action::MovePlayer { .. } => Self::for_move(rt, id),
            Action::TriggerEnter { .. } => {
                let mut contact = Self { target: Some(id), entered: false };
                contact.observe(&rt.triggers.inside);
                contact
            }
            _ => Self::default(),
        }
    }

    pub fn for_move(rt: &nvf_play::script::Runtime, id: FormId) -> Self {
        use fnv_game::game::event;
        let script = rt.game.ref_script(id).and_then(|script| rt.game.data.enabled_script(script));
        let volume = rt.triggers.shapes_of(id).is_some() || script.is_some_and(|unit| {
            [event::ON_TRIGGER_ENTER, event::ON_TRIGGER, event::ON_TRIGGER_LEAVE]
                .iter().any(|&op| unit.has_block(op))
        });
        let entered = rt.triggers.inside.contains(&(id, FormId::PLAYER_REF));
        Self { target: (volume || entered).then_some(id), entered }
    }

    pub fn goal_radius(&self, radius: f32, switch: bool) -> f32 {
        if self.target.is_some() { radius } else { oblivion_goal_radius(radius, switch) }
    }

    pub fn observe(&mut self, inside: &std::collections::BTreeSet<(FormId, FormId)>) {
        self.entered |= self.target.is_some_and(|id| inside.contains(&(id, FormId::PLAYER_REF)));
    }
}

pub fn recovery_goal(
    phys: &mut nvf_play::phys::PhysState,
    follower: &fnv_nav::Follower,
    feet: [f32; 3],
    budget: f32,
) -> Option<fnv_nav::SkipCandidate> {
    follower
        .skip_candidates(feet, &[budget, budget * 0.5, budget * 0.25])
        .into_iter()
        .find(|c| distance(feet, c.pos) > 8. && safe_walk(phys, feet, c.pos))
}

pub fn constrain_route_intent(
    phys: &mut nvf_play::phys::PhysState,
    feet: [f32; 3],
    heading: f32,
    intent: &mut nvf_play::player::MoveIntent,
    target: Option<[f32; 3]>,
    subs: &[fnv_nav::pathgrid::SubSpaceVolume],
) {
    let forward = intent.forward;
    let right = intent.right;
    let jump = intent.jump;
    let straight = forward > 0. && intent.right == 0. && !intent.jump;
    if straight
        && matches!(phys.space, nvf_play::phys::cells::Space::Interior(_))
        && phys
            .player
            .as_ref()
            .is_some_and(|c| c.grounded && !c.swimming)
        && target.is_some_and(|to| {
            let d = Vec3::from(to) - Vec3::from(feet);
            phys.player.as_ref().is_some_and(|c| {
                d.z > c.params.step_height && d.length() <= c.params.height + c.params.radius
            }) && d
                .truncate()
                .normalize_or_zero()
                .dot(Vec2::new(heading.sin(), heading.cos()))
                > 0.98
                && !crate::navmesh::tread_stride(phys, feet, heading, to, subs)
                && crate::navmesh::bridge::climb_clear(phys, feet, to, subs)
        })
    {
        intent.jump = true;
        return;
    }
    constrain_intent(phys, feet, heading, intent);
    if let Some((ahead, side)) = target.filter(|_| straight && intent.forward == 0.)
        .and_then(|to| terrain_traverse(phys, heading, to, subs))
    {
        intent.forward = forward * ahead;
        intent.right = forward * side;
        return;
    }
    if forward > 0.
        && intent.forward == 0.
        && target.is_some()
        && crate::navmesh::supported_arc(phys, feet, heading, (forward, right), jump, subs)
    {
        intent.forward = forward;
        intent.right = right;
        return;
    }
    if forward > 0.
        && (intent.forward == 0. || jump)
        && target.is_some()
        && crate::navmesh::supported_lip(phys, feet, heading, subs)
    {
        intent.forward = forward;
        intent.right = 0.;
        intent.walk = true;
        intent.jump = false;
        return;
    }
    if straight
        && intent.forward == 0.
        && target.is_some_and(|to| {
            crate::navmesh::descent_along_route(phys, feet, heading, to, subs)
                || crate::navmesh::tread_stride(phys, feet, heading, to, subs)
        })
    {
        intent.forward = forward;
    }
    if forward > 0. && !jump && !intent.jump {
        if let Some(to) = target {
            if intent.forward == 0. {
                if let Some(dir) = crate::navmesh::bridge::bank_stride(phys, to, subs) {
                    let (s, c) = heading.sin_cos();
                    intent.forward = dir.dot(Vec2::new(s, c));
                    intent.right = dir.dot(Vec2::new(c, -s));
                    intent.walk = true;
                    return;
                }
            }
            crate::navmesh::recover_departure(phys, heading, intent, to, subs);
        }
    }
}

pub fn constrain_intent(
    phys: &mut nvf_play::phys::PhysState,
    feet: [f32; 3],
    heading: f32,
    intent: &mut nvf_play::player::MoveIntent,
) {
    let Some(player) = phys.player.as_ref() else {
        intent.forward = 0.;
        intent.right = 0.;
        return;
    };
    if player.swimming {
        return;
    }
    let falling = !player.grounded && player.get_velocity()[2] < 0.;
    if falling {
        intent.forward = 0.;
        intent.right = 0.;
        intent.jump = false;
        return;
    }
    let (sin, cos) = heading.sin_cos();
    let dir = Vec2::new(
        sin * intent.forward + cos * intent.right,
        cos * intent.forward - sin * intent.right,
    );
    if dir == Vec2::ZERO {
        return;
    }
    // Only stop when moving into open air over an unsupported cliff/void drop.
    // Solid wall contact is preserved so `fnv-phys` slides smoothly along angled
    // corridors, approaches doors/corners, and executes `unstick` jumps.
    let p = player.params;
    let step = dir.normalize() * p.radius;
    let next = [feet[0] + step.x, feet[1] + step.y, feet[2]];
    let limit = p.stair_step_height.max(p.step_height) + p.skin;
    let filter = player_filter(phys);
    let max_slope_cos = p.max_slope_deg.to_radians().cos();
    let q = phys.world.queries_no_hitvol();
    let contact = q.sweep_capsule(
        [feet[0], feet[1], feet[2] + p.skin],
        [next[0], next[1], next[2] + p.skin],
        p.radius,
        p.height,
        &filter,
    ).filter(|hit| hit.normal[2] < max_slope_cos);
    // [design] Preserve the controller's slide and jump input. Check floor
    // support up to contact and along the remaining tangential movement.
    let (approach, slide) = if let Some(hit) = contact {
        let normal = Vec2::new(hit.normal[0], hit.normal[1]).normalize_or_zero();
        let approach = step * hit.fraction.clamp(0., 1.);
        let remaining = step - approach;
        (approach, remaining - normal * remaining.dot(normal).min(0.))
    } else {
        (step, Vec2::ZERO)
    };
    let mut origin = Vec2::new(feet[0], feet[1]);
    let mut cur_z = feet[2];
    let stride = (p.bottom_flat * 0.5).clamp(1., 4.);
    let max_bevel_span = p.radius * STEP_BEVEL_REACH_MULT;
    let mut bevel_run = 0.0_f32;
    let mut bevel_start_z = cur_z;
    let heading = step.normalize_or_zero();
    let mut last_dir = heading;
    let both_empty = approach.length_squared() <= f32::EPSILON && slide.length_squared() <= f32::EPSILON;
    let floor_ok = [approach, slide].into_iter().enumerate().all(|(idx, segment)| {
        let seg_len = segment.length();
        if seg_len <= f32::EPSILON && !(both_empty && idx == 0) {
            return true;
        }
        if seg_len > f32::EPSILON {
            last_dir = segment / seg_len;
        }
        let samples = (seg_len / stride).ceil().max(1.) as usize;
        let sample_step = seg_len / samples as f32;
        let supported = (1..=samples).all(|i| {
            let at = origin + segment * (i as f32 / samples as f32);
            let Some(h) = q.ray([at.x, at.y, cur_z + limit], [0., 0., -1.], limit * 2., &filter) else {
                return false;
            };
            if (h.point[2] - cur_z).abs() > limit {
                return false;
            }
            // [design] A grounded player may traverse a LAND cross-slope
            // just beyond the normal limit. Bound both the surface angle
            // and the grade along actual travel. Never relax wall, void,
            // jump or steep downhill checks. [design] A unit normal with
            // z >= 0.6 bounds the full grade at 4:3, and the requested
            // heading itself must stay within the normal walk limit.
            let traverse = player.grounded && !intent.jump
                && matches!(h.owner, fnv_phys::Owner::Terrain { .. })
                && h.normal[2] >= 0.6
                && Vec2::new(h.normal[0], h.normal[1]).dot(heading).abs() <= h.normal[2] * p.max_slope_deg.to_radians().tan();
            if floor_normal_ok(h.normal[2], max_slope_cos, false) || traverse {
                if bevel_run > 0.0 && (h.point[2] - bevel_start_z).abs() > limit {
                    return false;
                }
                bevel_run = 0.0;
                cur_z = h.point[2];
                bevel_start_z = cur_z;
                true
            } else if floor_normal_ok(h.normal[2], max_slope_cos, true)
                && bevel_run + sample_step <= max_bevel_span
                && (h.point[2] - bevel_start_z).abs() <= limit
            {
                if bevel_run == 0.0 {
                    bevel_start_z = cur_z;
                }
                bevel_run += sample_step;
                cur_z = h.point[2];
                true
            } else {
                false
            }
        });
        origin += segment;
        supported
    }) && (bevel_run <= 0.0 || {
        // Segment ended mid-bevel/riser: confirm a walkable landing exists immediately
        // across the remaining bevel span without a void or out-of-limit drop.
        let remaining = (max_bevel_span - bevel_run).max(0.0);
        let extra_steps = (remaining / stride).ceil().max(1.0) as usize;
        let mut landed = false;
        let mut probe_z = cur_z;
        for i in 1..=extra_steps {
            let dist = (i as f32 * stride).min(remaining);
            let at = origin + last_dir * dist;
            let Some(h) = q.ray([at.x, at.y, probe_z + limit], [0., 0., -1.], limit * 2., &filter) else {
                break;
            };
            if (h.point[2] - probe_z).abs() > limit || (h.point[2] - bevel_start_z).abs() > limit {
                break;
            }
            probe_z = h.point[2];
            if floor_normal_ok(h.normal[2], max_slope_cos, false) {
                landed = true;
                break;
            }
            if !floor_normal_ok(h.normal[2], max_slope_cos, true) {
                break;
            }
        }
        landed
    });
    if !floor_ok {
        if matches!(phys.space, nvf_play::phys::cells::Space::Interior(_))
            && crate::steering::supported_transition(&q, &filter, feet, heading.into(), p, player.grounded && !intent.jump)
        {
            return;
        }
        const SAFE_JUMP_OFF_DROP: f32 = 96.0;
        const RECOVERY_DEPTH: f32 = SAFE_JUMP_OFF_DROP + 56.0;
        // [design] Climbing and stepping down have different limits. A grounded
        // player can walk off a low lip if there is a full body width of floor
        // beyond it. Probe the whole approach too, never bridging a gap.
        // The controller still owns the fall and all collision resolution.
        if player.grounded && !intent.jump {
            let down = p.step_height * 2. + p.skin;
            let span = p.radius * 3. + stride;
            let samples = (span / stride).ceil() as usize;
            let mut landing = None;
            let supported = (1..=samples).all(|i| {
                let dist = span * i as f32 / samples as f32;
                let at = Vec2::new(feet[0], feet[1]) + heading * dist;
                let Some(hit) = q.ray([at.x, at.y, feet[2] + p.skin], [0., 0., -1.], p.skin + down, &filter) else {
                    return false;
                };
                let drop = feet[2] - hit.point[2];
                if !floor_normal_ok(hit.normal[2], max_slope_cos, false) || drop < -p.skin || drop > down {
                    return false;
                }
                if drop > limit && landing.is_none() {
                    landing = Some(dist);
                }
                landing.is_none() || drop > limit
            });
            if supported && landing.is_some_and(|start| start <= p.radius + stride) {
                return;
            }

            // [design] A raised prop can stand on a continuous room floor.
            // Distinguish that from a cliff: the same lower support must run
            // under the prop and through a full landing beyond the lip.
            if matches!(phys.space, nvf_play::phys::cells::Space::Interior(_)) {
                let start = Vec2::new(feet[0], feet[1]);
                let above = |at: Vec2| [at.x, at.y, feet[2] + p.skin];
                let ray = |at: Vec2, mask: &fnv_phys::Filter| {
                    q.ray(above(at), [0., 0., -1.], SAFE_JUMP_OFF_DROP, mask)
                        .filter(|hit| hit.normal[2] >= max_slope_cos)
                };
                let safe_exit = || {
                    let top = ray(start, &filter)?;
                    let fnv_phys::Owner::Ref { form_id, .. } = top.owner else {
                        return None;
                    };
                    if feet[2] - top.point[2] > limit {
                        return None;
                    }
                    let mut below = filter.clone();
                    below.exclude.push(fnv_phys::Key::Ref(form_id));
                    let base = ray(start, &below)?;
                    if feet[2] - base.point[2] <= down {
                        return None;
                    }
                    // A long side of the same prop may still graze the capsule
                    // at the first landing. Look farther along the same heading
                    // only for this contact, rechecking the entire corridor.
                    'landing: for extra in 0..=3 {
                        let span = span + p.radius * extra as f32;
                        let samples = (span / stride).ceil() as usize;
                        let end = start + heading * span;
                        for i in 1..=samples {
                            let dist = span * i as f32 / samples as f32;
                            let at = start + heading * dist;
                            let mask = if dist <= span - 2. * p.radius { &below } else { &filter };
                            let hit = ray(at, mask)?;
                            if hit.owner == top.owner {
                                continue 'landing;
                            }
                            if hit.owner != base.owner || (hit.point[2] - base.point[2]).abs() > p.skin
                            {
                                return None;
                            }
                        }
                        let landing = [end.x, end.y, base.point[2] + p.skin * 2.];
                        // The support exclusion is only for floor rays. Keep every
                        // collider for the departure sweep and the descent.
                        let mut departure = above(end);
                        if let Some(hit) =
                            q.sweep_capsule(above(start), departure, p.radius, p.height, &filter)
                        {
                            let normal = Vec2::new(hit.normal[0], hit.normal[1]);
                            if hit.distance <= p.skin && normal.dot(heading) > 0. {
                                // Leave a separating contact only if the reverse
                                // sweep rules out any other obstacle.
                                let back = q.sweep_capsule(
                                    departure, above(start), p.radius, p.height, &filter,
                                )?;
                                if back.owner != hit.owner || back.distance < span - p.radius {
                                    return None;
                                }
                            } else {
                                // A low lip can deflect the rounded foot. Require
                                // clearance for a full step up, across and down.
                                if hit.point[2] > feet[2] + p.step_height {
                                    return None;
                                }
                                let mut raised = above(start);
                                raised[2] += p.step_height;
                                departure[2] = raised[2];
                                if let Some(up) = q.sweep_capsule(
                                    above(start), raised, p.radius, p.height, &filter,
                                ) {
                                    // A rounded foot already touching the lip
                                    // separates vertically as the step starts.
                                    if up.distance > p.skin || up.normal[2] <= 0. || up.owner != hit.owner {
                                        return None;
                                    }
                                    let back = q.sweep_capsule(
                                        raised, above(start), p.radius, p.height, &filter,
                                    )?;
                                    if back.owner != up.owner || back.normal[2] <= 0.
                                        || back.point[2] > feet[2] + p.step_height
                                    {
                                        return None;
                                    }
                                }
                                if q.sweep_capsule(raised, departure, p.radius, p.height, &filter).is_some() {
                                    return None;
                                }
                            }
                        }
                        match q.sweep_capsule(departure, landing, p.radius, p.height, &filter) {
                            None => return Some(()),
                            Some(hit) if hit.owner == top.owner => continue,
                            Some(_) => return None,
                        }
                    }
                    None
                };
                if safe_exit().is_some() {
                    return;
                }
            }

            // A grounded capsule can have support away from its center.
            // When already above a lower floor, permit motion along it only
            // with continuous support under the approach and wall tangent.
            let floor = |xy: Vec2| {
                q.ray([xy.x, xy.y, feet[2] + p.skin], [0., 0., -1.], RECOVERY_DEPTH, &filter)
                    .filter(|h| floor_normal_ok(h.normal[2], max_slope_cos, false))
                    .map(|h| h.point[2])
            };
            let mut xy = Vec2::new(feet[0], feet[1]);
            if let Some(base) = floor(xy).filter(|z| feet[2] - z > limit) {
                let safe = [approach, slide].into_iter().all(|segment| {
                    let samples = (segment.length() / stride).ceil().max(1.) as usize;
                    let ok = (1..=samples).all(|i| {
                        floor(xy + segment * (i as f32 / samples as f32))
                            .is_some_and(|z| z >= base - p.skin)
                    });
                    xy += segment;
                    ok
                });
                if safe {
                    return;
                }
            }
        }
        // When recovery explicitly requests a jump (`intent.jump == true`) or is rising during a
        // jump arc (`!grounded && vel_z > 0`), permit horizontal motion across a low furniture
        // or platform lip ONLY when a verified flat walkable landing floor (`normal.z >= cos(max_slope)`)
        // lies directly ahead within `SAFE_JUMP_OFF_DROP` (96u, far below Oblivion's 250u
        // fall-damage height), never over voids, overhangs, steep cliffs, or deep chasms.
        let rising = !player.grounded && player.get_velocity()[2] > 1.0;
        let jumping_or_rising = intent.jump || rising;
        let jump_landing_ok = jumping_or_rising && {
            let max_drop = if rising {
                RECOVERY_DEPTH
            } else {
                SAFE_JUMP_OFF_DROP
            };
            let probe_dir = if last_dir.length_squared() > 1e-4 {
                last_dir
            } else {
                step.normalize_or_zero()
            };
            let start_xy = Vec2::new(feet[0], feet[1]);
            let reach = (approach.length() + slide.length()).max(p.radius);
            let mut found_walkable = false;
            let mut safe = probe_dir.length_squared() > 1e-4;
            for mult in [0.0_f32, 0.5_f32] {
                if !safe {
                    break;
                }
                let at = start_xy + probe_dir * (reach + p.radius * mult);
                let Some(h) =
                    q.ray([at.x, at.y, feet[2] + limit], [0., 0., -1.], limit + max_drop, &filter)
                else {
                    safe = false;
                    break;
                };
                if h.normal[2] < 0.0 || (feet[2] - h.point[2]) > max_drop {
                    safe = false;
                    break;
                }
                if floor_normal_ok(h.normal[2], max_slope_cos, false)
                    && h.point[2] <= feet[2] + limit
                {
                    found_walkable = true;
                }
            }
            safe && found_walkable
        };
        if !jump_landing_ok && (player.grounded || rising)
            && crate::steering::rising_landing(&q, &filter, feet, heading.into(), p)
        {
            intent.jump = player.grounded;
            return;
        }
        if !jump_landing_ok {
            intent.forward = 0.;
            intent.right = 0.;
        }
    }
}

// [design] A short final grid join may point through the partition next
// to a doorway. Approach the opening squarely from a supported position
// and keep a real activation stop. Never cross a blocked source by fiat.
fn partition_approach(
    world: &fnv_sim::World<'_>,
    game: Option<&Game<'_>>,
    phys: &mut nvf_play::phys::PhysState,
    cell: u32,
    feet: [f32; 3],
    goal: [f32; 3],
    refused: &[u32],
) -> Option<(u32, [f32; 3], [f32; 3])> {
    let p = phys.player.as_ref()?.params;
    if distance(feet, goal) > 512. || (feet[2] - goal[2]).abs() > p.height {
        return None;
    }
    let target = *world
        .placed
        .by_cell
        .get(&FormId(cell))?
        .iter()
        .find(|&&id| {
            world.placed.get(id).is_some_and(|r| {
                world.peek(id).map_or(r.pos, |s| s.pos) == goal
                    && world.forms.sig(r.base) == Some(*b"ACTI")
                    && world.is_enabled(id) == Ok(true)
            })
        })?;
    let mut filter = player_filter(phys);
    let eye = [feet[0], feet[1], feet[2] + p.height * 0.8];
    let delta = Vec3::from(goal) - Vec3::from(eye);
    let hit = phys.world.queries_no_hitvol().ray(
        eye,
        delta.normalize_or_zero().to_array(),
        delta.length(),
        &filter,
    )?;
    if matches!(hit.owner,fnv_phys::Owner::Ref{form_id,..} if form_id==target.0)
        || hit.distance + p.radius >= delta.length()
    {
        return None;
    }
    let mut candidates: Vec<_> = phys
        .doors
        .keys()
        .copied()
        .filter_map(|door| {
            let id = FormId(door);
            let r = world.placed.get(id)?;
            if r.cell != Some(FormId(cell))
                || r.teleport.is_some()
                || refused.contains(&door)
                || world.peek(id).is_some_and(|s| s.open)
                || world.is_enabled(id) != Ok(true)
                || game.map_or_else(
                    || world.locked_against(FormId::PLAYER_REF, id),
                    |g| g.door_locked_against_in(world, FormId::PLAYER_REF, id),
                )
                || world.forms.sig(r.base) != Some(*b"DOOR")
                || world.forms.get(r.base)?.script.is_some()
            {
                return None;
            }
            let center = phys.world.ref_collision_middle(door)?;
            let dist = distance(center, feet);
            (dist < 384. && distance(center, goal) < 384. && (center[2] - feet[2]).abs() < p.height)
                .then_some((door, center, dist))
        })
        .collect();
    candidates.sort_by(|a, b| a.2.total_cmp(&b.2));
    for (door, center, _) in candidates.into_iter().take(4) {
        let dir = Vec3::from(center) - Vec3::from(eye);
        let Some(face) = phys.world.queries_no_hitvol().ray(
            eye,
            dir.normalize_or_zero().to_array(),
            dir.length() + p.radius,
            &filter,
        ) else {
            continue;
        };
        if !matches!(face.owner,fnv_phys::Owner::Ref{form_id,..} if form_id==door) {
            continue;
        }
        let normal = Vec3::new(face.normal[0], face.normal[1], 0.).normalize_or_zero();
        if normal.dot(Vec3::from(goal) - Vec3::from(center)) > -p.radius {
            continue;
        }
        filter.exclude.push(fnv_phys::Key::Ref(door));
        let mut stand = |offset: f32| {
            let pt = Vec3::from(center) + normal * offset;
            let floor = phys.world.queries_no_hitvol().ray(
                pt.to_array(),
                [0., 0., -1.],
                p.height,
                &filter,
            )?;
            let at = [pt.x, pt.y, floor.point[2] + p.skin];
            support_with_filter(phys, at, p.step_height, p.step_height, &filter)
        };
        let pair = stand(nvf_play::activate::pick::REACH * 0.75).zip(stand(-p.radius * 3.75));
        filter.exclude.pop();
        let Some((near, far)) = pair else { continue };
        if !walk_clearance(phys, near, far, &[door]) {
            continue;
        }
        // Require sight of the intended object beyond the partition. This
        // is a planning check only; the live reach probe still owns arrival.
        let eye = [far[0], far[1], far[2] + p.height * 0.85];
        let aim = Vec3::from(goal) - Vec3::from(eye);
        if !phys
            .world
            .queries_no_hitvol()
            .ray(
                eye,
                aim.normalize_or_zero().to_array(),
                aim.length() + p.skin,
                &filter,
            )
            .is_some_and(
                |h| matches!(h.owner,fnv_phys::Owner::Ref{form_id,..} if form_id==target.0),
            )
        {
            continue;
        }
        // Dry-run movement on a copy, without applying pushes or moving the player.
        let mut trial = phys.player.as_ref()?.clone();
        trial.feet = feet;
        for _ in 0..160 {
            let d = Vec3::from(near) - Vec3::from(trial.feet);
            if d.truncate().length() < p.radius && d.z.abs() < p.step_height && trial.grounded {
                return Some((door, near, far));
            }
            if feet[2] - trial.feet[2] > 96. {
                break;
            }
            phys.world.plan_move(
                &mut trial,
                fnv_phys::CharacterInput {
                    velocity: (d.truncate().normalize_or_zero() * 160.).to_array(),
                    ..Default::default()
                },
            );
        }
    }
    None
}

/// [design] Local pathgrid edges do not carry portal locks. Insert a stop
/// on the approach side of the first physical hinged door. The game still
/// decides whether activation, picking or a linked control can open it.
pub fn add_hinge_stop(
    path: &mut fnv_nav::Path,
    world: &fnv_sim::World<'_>,
    phys: &mut nvf_play::phys::PhysState,
    refused: &[u32],
) -> bool {
    add_hinge_stop_with_game(path, world, None, phys, refused)
}

/// [`add_hinge_stop`] with live [`Game`] authorization so faction-authorized
/// unkeyed TES4 hinged doors (which remain physically locked) pass candidate
/// selection and geometry validation while locked/script-locked doors stay blocked.
pub fn add_hinge_stop_with_game(
    path: &mut fnv_nav::Path,
    world: &fnv_sim::World<'_>,
    game: Option<&Game<'_>>,
    phys: &mut nvf_play::phys::PhysState,
    refused: &[u32],
) -> bool {
    use fnv_phys::world::Owner;
    let Some(leg) = path.legs.first_mut() else { return false };
    if leg.door_stops.iter().any(|stop| refused.contains(&stop.door))
        || crosses_refusal(phys, &leg.points, refused)
    {
        return false;
    }
    let Some(player) = phys.player.as_ref() else { return false };
    let params = player.params;
    let filter = player_filter(phys);
    let door_locked = |id: FormId| {
        game.map_or_else(
            || world.locked_against(FormId::PLAYER_REF, id),
            |g| g.door_locked_against_in(world, FormId::PLAYER_REF, id),
        )
    };
    // A geometric gate candidate never grants permission to cross.
    // Validate it against live ownership and reference state before walking.
    if matches!(leg.space, Space::World(_)) && leg.door_stops.iter().any(|stop| {
        let id = FormId(stop.door);
        !world.present(id) || door_locked(id)
            || world.placed.get(id).is_none_or(|r| r.teleport.is_some()
                || r.parent_activate_only || world.forms.sig(r.base) != Some(*b"DOOR"))
    }) {
        return false;
    }
    if !leg.door_stops.is_empty() || !leg.hops.is_empty() {
        return true;
    }
    if let (Space::Interior(cell), [feet, _, goal]) = (leg.space, leg.points.as_slice()) {
        if let Some((door, near, far)) =
            partition_approach(world, game, phys, cell, *feet, *goal, refused)
        {
            leg.points = vec![*feet, near, far, *goal];
            leg.door_stops.push(fnv_nav::DoorStop { door, point: 1 });
            path.length = leg
                .points
                .windows(2)
                .map(|pair| Vec3::from(pair[0]).distance(pair[1].into()))
                .sum();
            return true;
        }
    }

    // A single loaded exterior leg can cross multiple independent
    // animated barriers. Keep their stops in follower order and leave
    // each actual opening to the live activation/animation handshake.
    for original in 1..leg.points.len() {
        let i = original + leg.door_stops.len();
        let from = Vec3::from_array(leg.points[i - 1]);
        let to = Vec3::from_array(leg.points[i]);
        let delta = to - from;
        let len = delta.length();
        if !len.is_finite() || len < params.skin {
            continue;
        }
        let origin = from + Vec3::Z * (params.height * 0.5);
        let dir = delta / len;
        let Some(hit) = phys
            .world
            .queries_no_hitvol()
            .ray(origin.to_array(), dir.to_array(), len, &filter)
        else {
            continue;
        };
        let Owner::Ref { form_id, .. } = hit.owner else {
            continue;
        };
        let id = FormId(form_id);
        let Some(reference) = world.placed.get(id) else {
            continue;
        };
        if reference.teleport.is_some()
            || world.forms.sig(reference.base) != Some(*b"DOOR")
            || world.is_enabled(id) != Ok(true)
            || world.peek(id).is_some_and(|s| s.open)
        {
            continue;
        }
        if refused.contains(&form_id) {
            return false;
        }
        if leg.door_stops.iter().any(|s| s.door == form_id) {
            continue;
        }
        if matches!(leg.space, Space::World(_)) &&
            (reference.parent_activate_only || !world.present(id) || door_locked(id)) {
            return false;
        }
        let near = from + dir * (hit.distance - params.radius - params.skin).max(0.);
        leg.points.insert(i, near.to_array());
        leg.door_stops.push(fnv_nav::DoorStop {
            door: form_id,
            point: i,
        });
        if !matches!(leg.space, Space::World(_)) {
            return true;
        }
    }
    true
}

/// [design] Local PGRD edges have no door metadata. Test every segment of
/// the loaded leg, even when a different hinge would be discovered first.
pub(crate) fn crosses_refusal(phys: &mut nvf_play::phys::PhysState, points: &[[f32; 3]], refused: &[u32]) -> bool {
    if refused.is_empty() {
        return false;
    }
    let p = phys.player.as_ref().map(|c| c.params).unwrap_or_default();
    let filter = player_filter(phys);
    let q = phys.world.queries_no_hitvol();
    let denied = |owner| matches!(owner, fnv_phys::Owner::Ref { form_id, .. } if refused.contains(&form_id));
    points.windows(2).any(|pair| {
        let start = Vec3::from_array(pair[0]);
        let delta = Vec3::from_array(pair[1]) - start;
        let len = delta.length();
        if !len.is_finite() {
            return true;
        }
        if len <= f32::EPSILON {
            return false;
        }
        let origin = start + Vec3::Z * (p.height * 0.5);
        q.ray_all(origin.to_array(), (delta / len).to_array(), len, &filter)
            .iter()
            .any(|h| denied(h.owner))
            || q.sweep_capsule(
                (start + Vec3::Z * p.skin).to_array(),
                (start + delta + Vec3::Z * p.skin).to_array(),
                p.radius,
                p.height,
                &filter,
            )
            .is_some_and(|h| denied(h.owner))
    })
}

/// Generic TES4 record-state check for a closed non-`XTEL` physical barrier (`ACTI`
/// or closed non-teleport `DOOR`) that can block a PGRD edge until opened or bypassed.
/// Uses purely winning record signature + `teleport.is_none()` + enabled/open state
/// (zero FormID, EditorID, or English name shortcuts).
pub fn is_physical_blocking_barrier(g: &Game<'_>, id: u32) -> bool {
    if !g.is_oblivion() {
        return false;
    }
    let fid = FormId(id);
    let Some(r) = g.world.placed.get(fid) else {
        return false;
    };
    if r.teleport.is_some() || g.world.is_enabled(fid) != Ok(true) {
        return false;
    }
    matches!(g.world.forms.sig(r.base).as_ref(), Some(b"ACTI" | b"DOOR"))
        && !g.world.peek(fid).is_some_and(|s| s.open)
        && !g.anims.asked(fid).is_some_and(|(_, name)| passage_open(name) == Some(true))
}

/// [design] A ray hitting moving collision is evidence of an operable
/// passage only for a reversible default activator. Scripted or controlled
/// obstacles go through the verified-switch policy.
pub fn default_grid_passage(g: &Game<'_>, id: u32, model: &fnv_collide::anim::ModelAnim) -> bool {
    let fid = FormId(id);
    if !is_physical_blocking_barrier(g, id)
        || !g.world.placed.get(fid).is_some_and(|r| g.world.forms.sig(r.base) == Some(*b"ACTI"))
        || g.ref_script(fid).is_some()
        || g.parent_activate_only(fid)
        || g.activation_refused(fid)
        || !verified_barrier_switches(g, id).is_empty()
    {
        return false;
    }
    ["Open", "Close"].into_iter().all(|name| {
        let clip = nvf_play::phys::object_group_name(g, fid, name, |n| model.sequence(n).is_some());
        model.sequence(clip).is_some_and(|seq| seq.drives_nodes())
    })
}

/// Decision when a TES4 walk stalls against a live physical non-`XTEL` barrier.
/// Unrelated blocking `ACTI` references are NEVER blindly activated by collision;
/// only verified linked/parent controls may be used before refusing the collider.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PhysicalBarrierAction {
    /// Not a physical barrier (or explicitly targeted by the current walk step).
    Ignore,
    /// Barrier has one or more verified linked/enable/activate-parent switches in
    /// the same cell. Only references in this exact allowlist may be selected.
    TryVerifiedSwitch(Vec<FormId>),
    /// Refuse the blocking collider and route around it without activating it.
    RefuseAndDetour,
}

/// Returns the deterministic sorted list of enabled same-cell `ACTI` references
/// with an explicit record link (`linked`, `enable_parent`, or `activate_parents`)
/// to `barrier`.
pub fn verified_barrier_switches(g: &Game<'_>, barrier: u32) -> Vec<FormId> {
    if !g.is_oblivion() {
        return Vec::new();
    }
    let Some(gate) = g.world.placed.get(FormId(barrier)) else {
        return Vec::new();
    };
    let Some(cell) = gate.cell else {
        return Vec::new();
    };
    let mut switches: Vec<FormId> = g
        .world
        .placed
        .by_cell
        .get(&cell)
        .into_iter()
        .flatten()
        .copied()
        .filter(|&cand| {
            cand.0 != barrier
                && g.world.is_enabled(cand) == Ok(true)
                && secret_switch(g, cand, barrier)
        })
        .collect();
    switches.sort_unstable_by_key(|f| f.0);
    switches.dedup();
    switches
}

/// Returns `true` when `candidate` is permitted by an optional verified-switch allowlist.
pub fn switch_allowed_by_verified_list(
    allowed_switches: Option<&[FormId]>,
    candidate: FormId,
) -> bool {
    allowed_switches.is_none_or(|allowed| allowed.contains(&candidate))
}

/// Returns `true` when an enabled same-cell `ACTI` has an explicit record link
/// (`linked`, `enable_parent`, or `activate_parents`) to `barrier`.
pub fn has_verified_barrier_switch(g: &Game<'_>, barrier: u32) -> bool {
    !verified_barrier_switches(g, barrier).is_empty()
}

/// Classifies how the pilot must respond when stalled against a live physical barrier.
/// Never requests direct activation of an unrequested blocking `ACTI` reference.
pub fn physical_barrier_action(
    g: &Game<'_>,
    blocker: u32,
    walk_target: Option<FormId>,
) -> PhysicalBarrierAction {
    if !is_physical_blocking_barrier(g, blocker) || walk_target == Some(FormId(blocker)) {
        return PhysicalBarrierAction::Ignore;
    }
    let switches = verified_barrier_switches(g, blocker);
    if !switches.is_empty() {
        PhysicalBarrierAction::TryVerifiedSwitch(switches)
    } else {
        PhysicalBarrierAction::RefuseAndDetour
    }
}

/// [design] Maximum intermediate portal hops when bypassing a sealed same-space
/// physical barrier (e.g., courtyard portcullis bypassed via chapel/undercroft/guardhouse).
const MAX_BYPASS_HOPS: usize = 6;

/// [design] Maximum load-door transitions allowed during an active portal-bypass
/// detour before aborting so reciprocal-door oscillation cannot loop indefinitely.
pub const MAX_PORTAL_TRANSITIONS: u8 = 8;

/// One planned load-door crossing retained across space loads so multi-hop bypasses
/// (`A -> B -> A`) keep heading toward their chosen far exit instead of replanning
/// back through a nearer reciprocal door.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlannedPortalStep {
    pub from_space: Space,
    pub to_space: Space,
    pub door: fnv_nav::graph::DoorEdge,
}

/// Persists remaining planned portal transitions across load boundaries and enforces
/// an explicit transition cap scoped strictly to active portal-bypass detours.
#[derive(Default, Debug, Clone)]
pub struct PlannedPortalQueue {
    regional: bool,
    surface_frontier: Option<SurfaceStop>,
    surface_windows: u8,
    pending_frames: u8,
    remaining: std::collections::VecDeque<PlannedPortalStep>,
    bypass_active: bool,
    bypass_transitions: u8,
    history: supervised::BypassHistory,
    waiting_link: Option<usize>,
    link_generation: u64,
    pending_dive: Option<Place>,
}

#[derive(Clone, Copy, Debug)]
enum SurfaceStop { Road(Place), Shore(Place) }

impl PlannedPortalQueue {
    fn valid_suffix(
        &self,
        grid: &fnv_nav::PathGrids,
        nav: &fnv_nav::NavGraph,
        from: Place,
        goal: Place,
        params: &fnv_nav::PathParams,
    ) -> bool {
        let mut space = from.space;
        self.remaining.iter().all(|link| {
            let valid = link.from_space == space
                && link.door.door_at.is_some()
                && (params.open_locked || !crate::navmesh::portal_locked(nav, params, link.door))
                && grid.outgoing(space, params, nav).any(|(dst, edge)| {
                    // PathGrids::connect assigns the snapped node only to
                    // the graph copy. Match all authored transition data.
                    let mut expected = link.door;
                    expected.to = edge.to;
                    dst == link.to_space && edge == expected
                });
            space = link.to_space;
            valid
        }) && space == goal.space
    }

    /// Stores the remaining load-door crossings from `path`. `bypass` marks whether
    /// this route is part of a same-space portal bypass detour (preserving cumulative
    /// `bypass_transitions` while never capping ordinary non-bypass multi-door walks).
    pub fn install_from_path(&mut self, path: &fnv_nav::Path, bypass: bool) {
        self.clear();
        if bypass {
            self.bypass_active = true;
        }
        for (i, leg) in path.legs.iter().enumerate() {
            if let (Some(door), Some(next_leg)) = (leg.door, path.legs.get(i + 1)) {
                self.remaining.push_back(PlannedPortalStep {
                    from_space: leg.space,
                    to_space: next_leg.space,
                    door,
                });
            }
        }
    }

    pub fn next_step(&self) -> Option<PlannedPortalStep> {
        self.remaining.front().copied()
    }

    /// A local hatch may change only height. Track the actual physics travel
    /// confirmation for its activation instead of relying on horizontal motion.
    pub fn local_transfer(&self, from: Space, door: u32, outcome: &fnv_sim::world::Outcome) -> bool {
        self.next_step().is_some_and(|step| {
            matches!(from, Space::Interior(_)) && step.from_space == from && step.to_space == from
                && step.door.door == door
                && matches!(outcome, fnv_sim::world::Outcome::Teleported { to_door, .. }
                    if to_door.0 == step.door.to_door)
        })
    }

    /// A frontier is an intermediate stop, never arrival at the requested goal.
    fn terrain_prefix(&mut self, objective: Place) {
        self.pending_dive = None;
        self.waiting_link = None;
        self.pending_frames = 0;
        self.surface_frontier = Some(SurfaceStop::Road(objective));
    }

    pub fn surface_frontier(&self) -> Option<Place> {
        self.surface_frontier.map(|stop| match stop { SurfaceStop::Road(p) | SurfaceStop::Shore(p) => p })
    }

    pub fn waiting_link(&self) -> Option<usize> {
        self.waiting_link
    }

    /// The action radius applies only to the final destination. Both
    /// intermediate stops require a fresh plan on arrival.
    pub fn frontier_radius(&self) -> Option<f32> {
        self.surface_frontier.map(|_| 16.).or_else(|| self.pending_dive.map(|_| 24.))
    }

    /// Precision belongs to an actual local stance, never to a target
    /// type. A partial walk may even end at the same XY as the target.
    pub fn walk_goal_radius(
        &self,
        follower: &fnv_nav::Follower,
        stance: Option<Place>,
        ordinary: f32,
    ) -> f32 {
        if let Some(radius) = self.frontier_radius() {
            return radius;
        }
        // Bypass accounting survives the last crossing. Only a pending
        // transition means this route is still approaching a portal.
        if self.next_step().is_none()
            && self.waiting_link().is_none()
            && matches!(follower.path.legs.as_slice(), [leg] if leg.door.is_none())
            && stance.is_some_and(|at| follower.destination() == Some(at))
        {
            return ordinary.min(4.);
        }
        ordinary
    }

    fn can_extend_swim(&self, params: &fnv_nav::PathParams) -> bool {
        !self.is_tracking() && !params.open_locked && self.surface_windows < 32
    }

    pub fn pending_dive(&self) -> Option<Place> {
        self.pending_dive
    }

    pub fn clear(&mut self) {
        self.regional = false;
        self.surface_frontier = None;
        self.surface_windows = 0;
        self.pending_frames = 0;
        self.pending_dive = None;
        self.waiting_link = None;
        self.remaining.clear();
    }

    /// Resets queued steps and bypass accounting when a walk switches to a different
    /// destination space.
    pub fn reset_bypass(&mut self) {
        self.clear();
        self.bypass_active = false;
        self.bypass_transitions = 0;
        self.history = default();
    }

    pub fn is_bypass_active(&self) -> bool {
        self.bypass_active
    }

    pub fn is_tracking(&self) -> bool {
        !self.remaining.is_empty() || self.bypass_active
    }

    pub fn bypass_transitions(&self) -> u8 {
        self.bypass_transitions
    }

    /// Advances the queue after a confirmed load-door crossing and enforces
    /// [`MAX_PORTAL_TRANSITIONS`] on active portal-bypass detours.
    pub fn on_crossed(
        &mut self,
        crossed_door: Option<u32>,
        landed_space: Space,
    ) -> Result<(), &'static str> {
        if self.bypass_active {
            self.bypass_transitions = self.bypass_transitions.saturating_add(1);
            if self.bypass_transitions > MAX_PORTAL_TRANSITIONS {
                self.remaining.clear();
                return Err("portal bypass transition limit exceeded");
            }
        }
        self.remember_bypass(crossed_door, landed_space);
        let matches_front = self.remaining.front().is_some_and(|step| {
            step.to_space == landed_space && crossed_door.is_none_or(|d| d == step.door.door)
        });
        if matches_front {
            self.remaining.pop_front();
        } else {
            self.remaining.clear();
        }
        Ok(())
    }
}

/// An enabled submerged container can occupy its own origin. Stop above
/// its collision surface only if the sweep hits that reference first.
/// The interaction still targets the live object, never this swim stance.
pub fn submerged_container_approach(
    phys: &mut nvf_play::phys::PhysState,
    grid: &fnv_nav::pathgrid::PathGrids,
    goal: Place,
    id: FormId,
    reach: f32,
) -> Option<Place> {
    if !matches!(goal.space, Space::World(_))
        || !reach.is_finite()
        || reach <= 0.
        || !crate::navmesh::bridge::submerged(phys, goal, goal)
    {
        return None;
    }
    let body = phys.player.as_ref()?.params;
    let mut above = goal;
    above.pos[2] += reach;
    let filter = player_filter(phys);
    let hit = phys.world.queries_no_hitvol().sweep_capsule(
        above.pos,
        goal.pos,
        body.radius,
        body.height,
        &filter,
    )?;
    if !matches!(hit.owner, fnv_phys::Owner::Ref{form_id,..} if form_id == id.0)
        || hit.distance <= body.skin
    {
        return None;
    }
    above.pos[2] -= hit.distance - body.skin;
    (crate::navmesh::bridge::submerged(phys, goal, above)
        && grid.segment_respects_subspaces_places(above, goal)
        && crate::steering::interaction_clear(phys, above.pos, goal.pos, Some(id)))
    .then_some(above)
}

// Neither a surface window nor a bank approach grants access to a
// locked or disabled load door at the real destination.
fn frontier_accessible(
    grid: &fnv_nav::pathgrid::PathGrids,
    nav: &fnv_nav::NavGraph,
    goal: Place,
    params: &fnv_nav::PathParams,
) -> bool {
    let all = fnv_nav::PathParams {
        open_locked: true, through_disabled: true, ..Default::default()
    };
    !grid.outgoing(goal.space, &all, nav).any(|(_, d)| d.door_at == Some(goal.pos))
        || grid.outgoing(goal.space, params, nav).any(|(_, d)| {
            d.door_at == Some(goal.pos)
                && (params.open_locked || !crate::navmesh::portal_locked(nav, params, d))
        })
}

/// A distant loaded dive can also need a bank. An unloaded cell supplies
/// only a hint; live water and clearance are rechecked after the approach.
/// Only return a verified graph leg. The caller retains the real destination.
#[allow(clippy::too_many_arguments)]
pub(crate) fn bank_approach(
    index: &fnv_world::WorldIndex,
    grid: &fnv_nav::pathgrid::PathGrids,
    from: Place,
    goal: Place,
    params: &fnv_nav::PathParams,
    nav: &fnv_nav::NavGraph,
    phys: &mut nvf_play::phys::PhysState,
    exclude: &[u32],
) -> Option<fnv_nav::Path> {
    let Space::World(world) = goal.space else {
        return None;
    };
    let loaded = phys.ready_at(goal.pos);
    if !params.water
        || from.space != goal.space
        || phys.worldspace != world
        || !matches!(phys.space, nvf_play::phys::cells::Space::Exterior)
        || !phys.ready_at(from.pos)
        || (loaded && (params.through_disabled
            || !crate::navmesh::bridge::submerged(phys, from, goal)
            || !phys.water_safe(goal.pos, goal.pos)
            || distance(from.pos, goal.pos) <= crate::navmesh::MAX_RUNTIME_EXTERIOR_RANGE))
        || !grid.same_subspace_places(from, goal)
    {
        return None;
    }
    let ws = index.worldspaces.get(&world)?;
    let key = fnv_world::cell_of(goal.pos[0], goal.pos[1]);
    let surface = index
        .cells
        .get(ws.grid.get(&key)?)?
        .water_surface(ws.default_water_height)?;
    let body = phys.player.as_ref()?.params;
    if !surface.is_finite()
        || !goal.pos.iter().all(|v| v.is_finite())
        || goal.pos[2] > surface - body.swim_depth
    {
        return None;
    }
    let mut local = params.clone();
    local.doors = false;
    // A loaded shoreline must be low enough for the controller's water
    // entry probe. Preserve the wider hint range for streamed-out cells.
    let rise = if loaded { body.height } else { body.height * 3. };
    let bank = grid.nearest_connected_in_space_matching(goal, fnv_world::CELL_SIZE, |p| {
        p[2] > surface - body.swim_depth && p[2] <= surface + rise
    })?;
    if !grid.same_subspace_places(bank, goal) || separation(from, bank) <= 320.0 {
        return None;
    }
    // A steep authored edge can already be obstructed in the loaded
    // start cell. Reject it during search so a parallel road remains usable.
    let subs = grid.subspaces_in(from.space);
    let mut path = {
        use fnv_nav::pathgrid::EdgePolicy;
        let scene = std::cell::RefCell::new(&mut *phys);
        grid.local_approach_with_policy(from, bank, &local, nav, |a, b| {
            if crate::steering::verified_exterior_links(
                Some(&mut scene.borrow_mut()),
                a.pos,
                &[],
                b.pos,
                exclude,
                subs,
                Some((grid, from.space)),
            ) {
                EdgePolicy::Allow
            } else {
                EdgePolicy::Block
            }
        })
        .ok()?
    };
    (path.legs.len() == 1
        && path.legs[0].door.is_none()
        && path.end() == Some(bank.pos)
        && valid_exterior_approach(grid, from, bank, &mut path, phys, exclude)
        && !crosses_refusal(phys, &path.legs[0].points, &params.refused_doors))
    .then_some(path)
}

/// Plans the next TES4 walk leg while preserving any active multi-hop portal bypass
/// across load boundaries, revalidating each local leg against the newly loaded space,
/// and reporting an unreachable planned exit door via `failed_door` so the caller can
/// refuse it cleanly without cycling.
#[allow(clippy::too_many_arguments)]
pub fn route_with_portal_queue(
    queue: &mut PlannedPortalQueue,
    mode: crate::nav::OblivionNavMode,
    index: &fnv_world::WorldIndex,
    grid: &fnv_nav::pathgrid::PathGrids,
    from: Place,
    goal: Place,
    params: &fnv_nav::PathParams,
    nav: &fnv_nav::NavGraph,
    phys: &mut nvf_play::phys::PhysState,
    nav_cache: Option<&mut crate::navmesh::OblivionRuntimeNavCache>,
    exclude_refs: &[u32],
    failed_door: &mut Option<u32>,
) -> Result<(RouteProgress, &'static str), RouteFailure> {
    let mut proposed = queue.clone();
    let res = match nav_cache {
        Some(cache) => route_for_mode_with_portal_queue(
            &mut proposed,
            mode,
            grid,
            from,
            goal,
            params,
            nav,
            phys,
            Some(cache),
            exclude_refs,
            failed_door,
        ),
        None => crate::navmesh::with_shared_nav_cache(|cache| {
            route_for_mode_with_portal_queue(
                &mut proposed,
                mode,
                grid,
                from,
                goal,
                params,
                nav,
                phys,
                Some(cache),
                exclude_refs,
                failed_door,
            )
        }),
    };
    if crate::navmesh::bridge::deferred() {
        return Err(RouteFailure::Pending("door surface work"));
    }
    let queue_state = queue;
    let queue = &mut proposed;
    let res = res.map_err(|err| if mode == crate::nav::OblivionNavMode::Hybrid {
        err.classify(params.max_expanded.min(4999))
    } else { err }).or_else(|err| {
        if mode == crate::nav::OblivionNavMode::Hybrid
            && matches!(err, RouteFailure::NoValidApproach { at, .. } if at == goal.pos)
            && queue.can_extend_swim(params) && failed_door.is_none()
        {
            let open = routing::exclusions(exclude_refs, params);
            let bank = bank_approach(index, grid, from, goal, params, nav, phys, &open);
            let local = bank.is_none();
            let Some(path) = bank.or_else(|| crate::navmesh::bridge::dive_prefix(phys, grid, from, goal, params)) else {
                return Err(err);
            };
            if !frontier_accessible(grid, nav, goal, params) || !routing::admitted(phys, &path, params) {
                return Err(err);
            }
            queue.surface_windows += 1;
            queue.pending_dive = Some(goal);
            if local {
                queue.surface_frontier = Some(SurfaceStop::Shore(Place {
                    pos: path.end().expect("verified swim prefix"),
                    ..from
                }));
            }
            return Ok((path, "swim_approach"));
        }
        Err(err)
    });
    if crate::navmesh::bridge::deferred() {
        return Err(RouteFailure::Pending("door prefix work"));
    }
    let (path, source) = match res {
        Err(RouteFailure::Pending(reason)) => {
            queue_state.pending_frames = queue_state.pending_frames.saturating_add(1);
            return Err(if queue_state.pending_frames <= 60 { RouteFailure::Pending(reason) }
                else { RouteFailure::blocked("tile bake retry limit", &[]) });
        }
        Err(e) => {
            if failed_door.is_some() { queue_state.clear(); }
            return Err(e);
        }
        Ok(pair) => pair,
    };
    check_water(phys, &path)?;
    let progress = if mode == crate::nav::OblivionNavMode::Hybrid
        || (mode == crate::nav::OblivionNavMode::RuntimeNavMesh && matches!(from.space, Space::World(_))
            && (path.legs.len() > 1 || distance(from.pos,goal.pos) > crate::navmesh::MAX_RUNTIME_EXTERIOR_RANGE
                || !grid.same_subspace_places(from, goal))) {
        queue.surface_windows = queue.surface_windows.max(queue_state.surface_windows);
        let mut effective = std::borrow::Cow::Borrowed(params);
        if let Some(id) = *failed_door { effective.to_mut().refused_doors.push(id); }
        if !routing::admitted(phys, &path, &effective) {
            return Err(RouteFailure::blocked("refused crossing", &path.legs[0].points));
        }
        let progress = routing::executable(queue, path, from, goal, grid, &effective, phys, exclude_refs)?;
        let dest_params = routing::frontier_goal_params(from, goal, &progress, &effective);
        if matches!(progress, RouteProgress::Frontier { .. }) && !frontier_accessible(grid, nav, goal, &dest_params) {
            return Err(RouteFailure::destination_blocked("destination portal refused", &[]));
        }
        progress
    } else { RouteProgress::Complete(path) };
    check_water(phys, progress.path())?;
    if matches!(progress, RouteProgress::Complete(_)) { proposed.surface_windows = 0; }
    let (path, objective) = match &progress {
        RouteProgress::Complete(path) => (path, None),
        RouteProgress::Frontier { path, objective, .. } => (path, Some(objective)),
    };
    info!(expanded = path.expanded, refused = params.refused_doors.len(),
        frontier = ?objective, windows = proposed.surface_windows,
        legs = path.legs.len(), pts = path.legs.iter().map(|l| l.points.len()).sum::<usize>(),
        dist = path.length, "oblivion nav: mode={} source={source} space={:?}", mode.cli_name(), from.space);
    proposed.pending_frames = 0;
    *queue_state = proposed;
    Ok((progress, source))
}

/// Mode-explicit deterministic entry point for [`route_with_portal_queue`].
#[allow(clippy::too_many_arguments)]
pub fn route_for_mode_with_portal_queue(
    queue: &mut PlannedPortalQueue,
    mode: crate::nav::OblivionNavMode,
    grid: &fnv_nav::pathgrid::PathGrids,
    from: Place,
    goal: Place,
    params: &fnv_nav::PathParams,
    nav: &fnv_nav::NavGraph,
    phys: &mut nvf_play::phys::PhysState,
    mut nav_cache: Option<&mut crate::navmesh::OblivionRuntimeNavCache>,
    exclude_refs: &[u32],
    failed_door: &mut Option<u32>,
) -> Result<(fnv_nav::Path, &'static str), RouteFailure> {
    *failed_door = None;
    queue.surface_frontier = None;
    queue.pending_dive = None;
    queue.waiting_link = None;
    // A best-effort local approach appends the original goal even when
    // a script has cut the graph. Walk only the enabled prefix instead.
    if !queue.is_tracking() {
        if let Some((near, link)) = grid.linked_frontier(from, goal, params.max_expanded.min(4999)) {
            let mut local = params.clone();
            local.doors = false;
            let mut path = grid.route(from, near, &local, nav)?;
            clear_interior_route(grid, nav, params, phys, &mut path);
            check_water(phys, &path)?;
            if !routing::admitted(phys, &path, params) {
                return Err(RouteFailure::blocked("refused linked approach", &path.legs[0].points));
            }
            // A graph snap across floors is not an executable first step.
            // Only the enabled prefix is under consideration here.
            if mode != crate::nav::OblivionNavMode::ClassicPgrd {
                if let Some(&seed) = path.legs.first().and_then(|l| l.points.get(1)) {
                    let at = Place { pos: seed, ..from };
                    if !grid.segment_respects_subspaces_places(from, at)
                        || (!crate::navmesh::bridge::submerged(phys, from, from)
                            && !crate::navmesh::bridge::submerged(phys, from, at)
                            && !safe_walk(phys, from.pos, seed))
                    {
                        return Err(RouteFailure::obstruction("unsupported linked start", &[from.pos, seed]));
                    }
                }
            }
            path.goal_snap = separation(near, goal);
            queue.link_generation = grid.toggle_generation();
            queue.waiting_link = Some(link);
            return Ok((path, "linked_approach"));
        }
    }
    let mut fallback_params = std::borrow::Cow::Borrowed(params);
    if queue.is_bypass_active() && queue.bypass_transitions() >= MAX_PORTAL_TRANSITIONS {
        queue.clear();
    }
    if let Some(step) = queue.next_step() {
        // A previously forced approach is not permission to cross. Recheck
        // every link before assigning the goal coordinates to the final leg.
        let step_usable = queue.valid_suffix(grid, nav, from, goal, params);
        if step_usable {
            let door_pos = step.door.door_at.expect("checked");
            let door_target = Place { space: from.space, pos: door_pos };
            // A portal pivot can be above the landing floor. Match the
            // door's connected floor anchor when replanning after travel.
            let target = if mode == crate::nav::OblivionNavMode::Hybrid
                && matches!(from.space, Space::Interior(_)) && queue.is_bypass_active() {
                grid.nearest_connected_in_space(door_target, 128.)
                    .unwrap_or(door_target)
            } else {
                door_target
            };
            let local = if mode == crate::nav::OblivionNavMode::Hybrid && target == door_target {
                routing::direct_door_in_reach(grid, nav, from, phys, step.door, step.to_space, params)
                    .map(|direct| Ok((direct, "hybrid_door_reach")))
            } else {
                None
            }
            .unwrap_or_else(|| {
                route_local(
                    mode,
                    grid,
                    from,
                    target,
                    params,
                    nav,
                    phys,
                    nav_cache.as_deref_mut(),
                    exclude_refs,
                    queue.regional.then_some(step),
                )
            });
            // Revalidate live local reachability to the planned exit door in the loaded space.
            let local = match local {
                Ok(result) => Some(result),
                Err(err @ RouteFailure::Pending(_)) => return Err(err),
                Err(err) if mode != crate::nav::OblivionNavMode::ClassicPgrd
                    && matches!(from.space, Space::World(_)) && !params.open_locked && !params.through_disabled => {
                    return Err(err.classify(params.max_expanded.min(4999)));
                }
                Err(err) if mode == crate::nav::OblivionNavMode::Hybrid => {
                    let reason = err.classify(params.max_expanded.min(4999));
                    if queue.regional || matches!(reason, RouteFailure::SearchLimited { .. } | RouteFailure::NoValidApproach { .. }) {
                        return Err(reason);
                    }
                    None
                }
                Err(_) => None,
            };
            let local_ok = local.filter(|(p, _)| {
                (p.legs.len() == 1 || (mode == crate::nav::OblivionNavMode::Hybrid
                    && matches!(from.space, Space::World(_))
                    && p.legs.last().is_some_and(|leg| leg.space == from.space)))
                    && p.legs[0].space == from.space
                    && !routing::crosses_refusal_departing(phys, &p.legs[0].points, &params.refused_doors)
            });
            if let Some((mut path, src)) = local_ok {
                let tail: Vec<PlannedPortalStep> = queue.remaining.iter().copied().collect();
                let next_pos = |idx: usize| -> [f32; 3] {
                    tail.get(idx)
                        .and_then(|s| s.door.door_at)
                        .unwrap_or(goal.pos)
                };
                let prefix = path.legs.len() - 1;
                if target != door_target {
                    path.legs[prefix].points.push(door_pos);
                    path.length += separation(target, door_target);
                }
                for (i, s) in tail.iter().enumerate() {
                    path.legs[prefix + i].door = Some(s.door);
                    let end = next_pos(i + 1);
                    path.length += separation(
                        Place {
                            space: s.to_space,
                            pos: s.door.arrival,
                        },
                        Place {
                            space: s.to_space,
                            pos: end,
                        },
                    );
                    path.legs.push(fnv_nav::Leg {
                        space: s.to_space,
                        points: vec![s.door.arrival, end],
                        door: None,
                        corridor: vec![],
                        door_stops: vec![],
                        hops: vec![],
                    });
                }
                if prefix != 0 {
                    queue.install_from_path(&path, true);
                }
                return Ok((path, src));
            }
            if queue.regional {
                return Err(RouteFailure::blocked("regional approach blocked", &[]));
            }
            // Planned exit door is unreachable or sealed in the newly loaded space:
            // drop the stale queue, refuse this exit door, and replan cleanly.
            queue.clear();
            *failed_door = Some(step.door.door);
            let fp = fallback_params.to_mut();
            if !fp.refused_doors.contains(&step.door.door) {
                fp.refused_doors.push(step.door.door);
            }
        } else if queue.regional {
            return Err(RouteFailure::blocked("changed portal policy", &[]));
        } else {
            queue.clear();
        }
    }
    let res = route_for_mode(
        mode,
        grid,
        from,
        goal,
        fallback_params.as_ref(),
        nav,
        phys,
        nav_cache,
        exclude_refs,
    ).or_else(|err| {
        // Bound replanning even if successive streamed banks suggest opposite directions.
        if mode == crate::nav::OblivionNavMode::Hybrid && queue.can_extend_swim(params)
        {
            if matches!(err, RouteFailure::Pending(_)) { return Err(err); }
            let open = routing::exclusions(exclude_refs, &fallback_params);
            if let Some(path) = road_prefix(grid, nav, from, goal, &fallback_params, phys, &open) {
                queue.surface_windows += 1;
                queue.surface_frontier = Some(SurfaceStop::Road(Place { space: from.space, pos: path.end().unwrap() }));
                return Ok((path, "road_prefix"));
            }
            if let Some(path) = crate::navmesh::bridge::surface_prefix(
                phys, grid, from, goal, fallback_params.as_ref(),
            ) {
                if !frontier_accessible(grid, nav, goal, &fallback_params) {
                    return Err(err);
                }
                if !routing::admitted(phys, &path, &fallback_params) {
                    return Err(err);
                }
                queue.surface_windows += 1;
                queue.surface_frontier = Some(SurfaceStop::Shore(Place { space: from.space, pos: path.end().unwrap() }));
                return Ok((path, "surface_prefix"));
            }
            if let Some(path) = routing::local_prefix(grid, nav, from, goal, &fallback_params, phys, &open) {
                queue.surface_windows += 1;
                queue.surface_frontier = Some(SurfaceStop::Road(Place { space: from.space, pos: path.end().unwrap() }));
                return Ok((path, "local_prefix"));
            }
        }
        Err(err)
    })?;
    if queue.surface_frontier.is_some() {
        return Ok(res);
    }
    let needs_portal = res.0.legs.len() > 1;
    let is_bypass = queue.is_bypass_active() || (needs_portal && from.space == goal.space);
    if needs_portal && is_bypass && queue.bypass_transitions() >= MAX_PORTAL_TRANSITIONS {
        queue.clear();
        return Err(RouteFailure::blocked("portal transition limit", &[]));
    }
    if needs_portal {
        queue.install_from_path(&res.0, is_bypass);
    } else {
        queue.clear();
    }
    Ok(res)
}

/// Validates whether an intermediate space `cur` connects `cur_pos` to `door_pos` via PGRD
/// when `grid` has PGRD connectivity for `cur` (rejecting disconnected middle interiors).
fn intermediate_space_connected(
    grid: &fnv_nav::pathgrid::PathGrids,
    nav: &fnv_nav::NavGraph,
    params: &fnv_nav::PathParams,
    space: Space,
    from_pos: [f32; 3],
    to_pos: [f32; 3],
) -> Option<f32> {
    if distance(from_pos, to_pos) <= 1.0 && (from_pos[2] - to_pos[2]).abs() <= 1.0 {
        return Some(0.0);
    }
    let from = Place { space, pos: from_pos };
    let to = Place { space, pos: to_pos };
    let mut no_doors = params.clone();
    no_doors.doors = false;
    no_doors.opens_doors = false;
    match grid.route(from, to, &no_doors, nav) {
        Ok(p) => Some(p.length),
        Err(fnv_nav::PathError::NoTriangle { .. })
            if !grid.enabled_points().any(|p| p.space == space) =>
        {
            // Space has no authored PGRD points at all; allow speculative traversal and validate on load.
            Some(separation(from, to))
        }
        Err(_) => None,
    }
}

/// Searches for a multi-space load-door bypass chain leaving `from.space` on the
/// accessible side of `params.refused_doors` and re-entering `goal.space` on the
/// goal side without crossing any refused physical collider. Uses deterministic
/// priority-ordered search keyed by `(locked_count, dist, hops)` so longer unlocked
/// alternatives are never shadowed by shorter locked paths, and checks intermediate
/// PGRD connectivity to reject disconnected middle interiors.
fn find_portal_bypass_route(
    grid: &fnv_nav::pathgrid::PathGrids,
    nav: &fnv_nav::NavGraph,
    from: Place,
    goal: Place,
    params: &fnv_nav::PathParams,
    phys: &mut nvf_play::phys::PhysState,
) -> Option<fnv_nav::Path> {
    use std::cmp::Reverse;
    use std::collections::{BinaryHeap, HashMap};

    if from.space != goal.space || params.refused_doors.is_empty() {
        return None;
    }
    let space = from.space;
    let refused = &params.refused_doors;
    let door_locked_rank = |edge| u32::from(crate::navmesh::portal_locked(nav, params, edge));
    let usable = |edge| params.open_locked || door_locked_rank(edge) == 0;

    // Deterministic work caps [design] preventing unbounded graph fan-out when an
    // interior connects to a continent-scale exterior worldspace with 1,000+ load doors
    // (while always prioritizing direct return doors back into `space` first).
    const MAX_BYPASS_ENTRIES: usize = 16;
    const MAX_BYPASS_EXPANSIONS: usize = 32;
    const MAX_BYPASS_CONNECT_CHECKS: usize = 48;
    const MAX_BYPASS_NON_RETURN_FANOUT: usize = 12;
    const MAX_BYPASS_EXTERIOR_HOP_DIST: f32 = 12_000.0;

    let mut entries: Vec<(Space, fnv_nav::graph::DoorEdge, fnv_nav::Path)> = Vec::new();
    let mut outgoing_from: Vec<_> = grid
        .outgoing(space, params, nav)
        .filter(|&(dst, edge)| dst != space && edge.door_at.is_some() && usable(edge))
        .collect();
    outgoing_from.sort_by_key(|&(_, d)| {
        let cost = d.door_at.map_or(f32::INFINITY, |p| distance(from.pos, p));
        (door_locked_rank(d), cost.to_bits(), d.door)
    });
    for (mid_space, entry_edge) in outgoing_from.into_iter().take(MAX_BYPASS_ENTRIES) {
        let Some(door_pos) = entry_edge.door_at else {
            continue;
        };
        let entry_target = Place { space, pos: door_pos };
        let Ok(entry_path) = approach(grid, from, entry_target, params, nav) else {
            continue;
        };
        let Some(entry_leg) = entry_path.legs.first() else {
            continue;
        };
        if crosses_refusal(phys, &entry_leg.points, refused) {
            continue;
        }
        entries.push((mid_space, entry_edge, entry_path));
    }
    if entries.is_empty() {
        return None;
    }

    #[derive(Clone)]
    struct SearchNode {
        space: Space,
        pos: [f32; 3],
        entry_idx: usize,
        /// `(dst_space, edge, leg_dist_in_prev_space)` where index 0 stores
        /// `entry_path.length` and index `i > 0` stores the exact `leg_dist`
        /// returned by `intermediate_space_connected` in `chain[i - 1].0`.
        chain: Vec<(Space, fnv_nav::graph::DoorEdge, f32)>,
    }

    type ArrivalKey = (Space, u32, [u32; 3]);
    let arrival_key = |sp: Space, edge: fnv_nav::graph::DoorEdge| -> ArrivalKey {
        (
            sp,
            edge.to_door,
            [
                edge.arrival[0].to_bits(),
                edge.arrival[1].to_bits(),
                edge.arrival[2].to_bits(),
            ],
        )
    };

    type BypassKey = (u32, u32, usize, u32, usize);
    let mut nodes: Vec<SearchNode> = Vec::new();
    let mut heap: BinaryHeap<Reverse<BypassKey>> = BinaryHeap::new();
    // Track Pareto-optimal `(locked_count, dist, hops)` per arrival identity
    // `(space, to_door, arrival_pos)` so distinct entrances into disconnected
    // components of a split interior never prune each other, and shorter-hop
    // states with more remaining hop budget are never shadowed.
    let mut best_arrival: HashMap<ArrivalKey, Vec<(u32, f32, usize)>> = HashMap::new();
    let is_dominated = |map: &HashMap<ArrivalKey, Vec<(u32, f32, usize)>>,
                        key: &ArrivalKey,
                        locked: u32,
                        dist: f32,
                        hops: usize| {
        map.get(key)
            .is_some_and(|v| v.iter().any(|&(bl, bd, bh)| bl <= locked && bd <= dist && bh <= hops))
    };

    for (entry_idx, (mid_space, entry_edge, entry_path)) in entries.iter().enumerate() {
        let locked = door_locked_rank(*entry_edge);
        let dist = entry_path.length;
        let idx = nodes.len();
        nodes.push(SearchNode {
            space: *mid_space,
            pos: entry_edge.arrival,
            entry_idx,
            chain: vec![(*mid_space, *entry_edge, dist)],
        });
        heap.push(Reverse((locked, dist.to_bits(), 1, entry_edge.door, idx)));
    }

    let mut best: Option<((u32, u32, u32), fnv_nav::Path)> = None;
    let mut expansions = 0usize;
    let mut connect_checks = 0usize;
    while let Some(Reverse((locked, dist_bits, hops, _last_door, node_idx))) = heap.pop() {
        if expansions >= MAX_BYPASS_EXPANSIONS || connect_checks >= MAX_BYPASS_CONNECT_CHECKS {
            break;
        }
        let dist = f32::from_bits(dist_bits);
        // Admissible lower bound: every subsequent intermediate PGRD leg and
        // final tail leg is non-negative, and `path.length` accumulates the exact
        // same sum (`entry_path.length + sum(leg_dist) + tail_path.length`).
        if best.as_ref().is_some_and(|(bk, _)| (locked, dist_bits) > (bk.0, bk.1)) {
            break;
        }
        let node = nodes[node_idx].clone();
        let node_key = arrival_key(node.space, node.chain.last().expect("non-empty").1);
        if is_dominated(&best_arrival, &node_key, locked, dist, hops) {
            continue;
        }
        expansions += 1;
        let frontier = best_arrival.entry(node_key).or_default();
        frontier.retain(|&(bl, bd, bh)| !(locked <= bl && dist <= bd && hops <= bh));
        frontier.push((locked, dist, hops));

        let mut edges: Vec<_> = grid.outgoing(node.space, params, nav)
            .filter(|&(_, edge)| usable(edge)).collect();
        // Prioritize edges returning directly back into `space` ahead of deeper detours!
        edges.sort_by_key(|&(dst, d)| {
            let step_d = d.door_at.map_or(f32::INFINITY, |p| distance(node.pos, p))
                + if dst == space {
                    distance(d.arrival, goal.pos)
                } else {
                    0.0
                };
            (dst != space, door_locked_rank(d), step_d.to_bits(), d.door)
        });
        let mut non_return_tried = 0usize;
        for (next_space, edge) in edges {
            if connect_checks >= MAX_BYPASS_CONNECT_CHECKS {
                break;
            }
            let Some(door_pos) = edge.door_at else {
                continue;
            };
            let horiz_step = distance(node.pos, door_pos);
            if next_space != space {
                if non_return_tried >= MAX_BYPASS_NON_RETURN_FANOUT {
                    break;
                }
                if matches!(node.space, Space::World(_)) && horiz_step > MAX_BYPASS_EXTERIOR_HOP_DIST
                {
                    continue;
                }
            }
            let next_locked = locked.saturating_add(door_locked_rank(edge));
            let optimistic_dist = dist + horiz_step;
            if best
                .as_ref()
                .is_some_and(|(bk, _)| (next_locked, optimistic_dist.to_bits()) > (bk.0, bk.1))
            {
                continue;
            }
            connect_checks += 1;
            if next_space != space {
                non_return_tried += 1;
            }
            let Some(leg_dist) =
                intermediate_space_connected(grid, nav, params, node.space, node.pos, door_pos)
            else {
                continue;
            };
            let next_dist = dist + leg_dist;

            if next_space == space {
                let landing = Place {
                    space,
                    pos: edge.arrival,
                };
                let Ok(tail_path) = approach(grid, landing, goal, params, nav) else {
                    continue;
                };
                let Some(tail_leg) = tail_path.legs.first() else {
                    continue;
                };
                if crosses_refusal(phys, &tail_leg.points, refused) {
                    continue;
                }
                let mut full_chain = node.chain.clone();
                full_chain.push((space, edge, leg_dist));
                let entry_edge = entries[node.entry_idx].1;
                let mut path = entries[node.entry_idx].2.clone();
                let next_pos = |idx: usize| -> [f32; 3] {
                    full_chain
                        .get(idx)
                        .and_then(|(_, d, _)| d.door_at)
                        .unwrap_or(goal.pos)
                };
                for (i, &(dst_space, chain_edge, step_leg_dist)) in full_chain.iter().enumerate() {
                    path.legs[i].door = Some(chain_edge);
                    if i > 0 {
                        path.length += step_leg_dist;
                    }
                    if i + 1 == full_chain.len() {
                        path.length += tail_path.length;
                        path.legs.push(tail_leg.clone());
                    } else {
                        let end = next_pos(i + 1);
                        path.legs.push(fnv_nav::Leg {
                            space: dst_space,
                            points: vec![chain_edge.arrival, end],
                            door: None,
                            corridor: vec![],
                            door_stops: vec![],
                            hops: vec![],
                        });
                    }
                }
                let key = (next_locked, path.length.to_bits(), entry_edge.door);
                if best.as_ref().is_none_or(|(k, _)| key < *k) {
                    best = Some((key, path));
                }
                continue;
            }

            let next_key = arrival_key(next_space, edge);
            if hops >= MAX_BYPASS_HOPS
                || node
                    .chain
                    .iter()
                    .any(|&(s, e, _)| arrival_key(s, e) == next_key)
            {
                continue;
            }
            if is_dominated(&best_arrival, &next_key, next_locked, next_dist, hops + 1) {
                continue;
            }
            let mut next_chain = node.chain.clone();
            next_chain.push((next_space, edge, leg_dist));
            let next_idx = nodes.len();
            nodes.push(SearchNode {
                space: next_space,
                pos: edge.arrival,
                entry_idx: node.entry_idx,
                chain: next_chain,
            });
            heap.push(Reverse((
                next_locked,
                next_dist.to_bits(),
                hops + 1,
                edge.door,
                next_idx,
            )));
        }
    }
    best.map(|(_, path)| path)
}

/// [design] Search via other enabled authored points before a local physical
/// detour (in `Hybrid`/`RuntimeNavMesh` only, reusing the caller's door-neutral
/// cache rather than allocating a fresh cache or baking in `ClassicPgrd`), then
/// bounded multi-space load-door bypass if the same-space corridor is sealed.
/// Verify every join so a snap or shortcut cannot cross a denied barrier.
#[allow(clippy::too_many_arguments)]
fn check_refused_leg(
    mode: crate::nav::OblivionNavMode,
    path: &mut fnv_nav::Path,
    phys: &mut nvf_play::phys::PhysState,
    grid: &fnv_nav::pathgrid::PathGrids,
    nav: &fnv_nav::NavGraph,
    params: &fnv_nav::PathParams,
    mut nav_cache: Option<&mut crate::navmesh::OblivionRuntimeNavCache>,
    openable: &[u32],
) -> Result<(), RouteFailure> {
    let refused = &params.refused_doors;
    let is_single_leg = path.legs.len() == 1;
    let (space, from, to, orig_points) = {
        let Some(leg) = path.legs.first() else {
            return Ok(());
        };
        if !routing::crosses_refusal_departing(phys, &leg.points, refused) {
            return Ok(());
        }
        let blocked = || RouteFailure::blocked("empty leg", &[]);
        let space = leg.space;
        let from = Place {
            space,
            pos: *leg.points.first().ok_or_else(blocked)?,
        };
        let to = Place {
            space,
            pos: *leg.points.last().ok_or_else(blocked)?,
        };
        (space, from, to, leg.points.clone())
    };
    let valid = |phys: &mut nvf_play::phys::PhysState, points: &[[f32; 3]]| {
        points.len() >= 2
            && !routing::crosses_refusal_departing(phys, points, refused)
            && points.windows(2).all(|w| walk_clearance(phys, w[0], w[1], openable))
    };
    let mut via: Vec<_> = grid
        .enabled_points()
        .filter(|v| {
            v.space == space
                && !orig_points.contains(&v.pos)
                && separation(from, *v) <= 4096.0
                && separation(*v, to) <= 4096.0
        })
        .collect();
    let cost = |v: Place| separation(from, v) + separation(v, to);
    via.sort_by(|a, b| {
        cost(*a)
            .total_cmp(&cost(*b))
            .then_with(|| a.pos[0].total_cmp(&b.pos[0]))
            .then_with(|| a.pos[1].total_cmp(&b.pos[1]))
            .then_with(|| a.pos[2].total_cmp(&b.pos[2]))
    });
    let detour = via.into_iter().take(16).find_map(|pivot| {
        let mut points = grid.local_approach(from, pivot, params, nav).ok()?.legs.pop()?.points;
        points.extend(grid.local_approach(pivot, to, params, nav).ok()?.legs.pop()?.points);
        points.dedup();
        valid(phys, &points).then_some(points)
    });
    let local_points = if let Some(points) = detour {
        Some(points)
    } else if mode != crate::nav::OblivionNavMode::ClassicPgrd
        && phys.world.fixed_bounds().is_some()
        && (matches!(space, Space::Interior(_))
            || distance(from.pos, to.pos) <= crate::navmesh::MAX_RUNTIME_EXTERIOR_RANGE)
    {
        // Reuse the door-neutral cache directly (`openable` already strips `refused_doors`),
        // avoiding redundant throwaway bakes and never baking RuntimeNavMesh in `ClassicPgrd`.
        let subs = grid.subspaces_in(space);
        let nav_res = if let Some(cache) = nav_cache.as_deref_mut() {
            cache.route_in_space_in_subspaces(space, from.pos, to.pos, phys, openable, 18_000, subs)
        } else {
            crate::navmesh::with_shared_nav_cache(|cache| {
                cache.route_in_space_in_subspaces(
                    space, from.pos, to.pos, phys, openable, 18_000, subs,
                )
            })
        };
        nav_res.ok().and_then(|route| {
            let mut points = vec![from.pos];
            points.extend(route.points);
            points.push(to.pos);
            points.dedup();
            valid(phys, &points).then_some(points)
        })
    } else {
        None
    };
    if let Some(points) = local_points {
        let length = |pts: &[[f32; 3]]| {
            pts.windows(2)
                .map(|w| Vec3::from_array(w[0]).distance(w[1].into()))
                .sum::<f32>()
        };
        let leg = &mut path.legs[0];
        path.length = (path.length - length(&leg.points)).max(0.) + length(&points);
        leg.points = points;
        leg.door_stops.clear();
        leg.hops.clear();
        leg.corridor.clear();
        return Ok(());
    }
    if is_single_leg && mode == crate::nav::OblivionNavMode::Hybrid
        && matches!(space, Space::Interior(_)) && path.legs[0].door_stops.is_empty()
        && path.legs[0].door.is_none()
    {
        if let Some(alternate) = crate::navmesh::bridge::reconnect(grid, nav, from, to, params, phys)
            .filter(|p| !routing::crosses_refusal_departing(phys, &p.legs[0].points, refused))
        {
            *path = alternate;
            return Ok(());
        }
    }
    if is_single_leg {
        if let Some(mut bypass) = find_portal_bypass_route(grid, nav, from, to, params, phys) {
            // In Hybrid/RuntimeNavMesh, validate leg 0 of the portal bypass against live
            // obstacles (e.g. rubble/walls beside a courtyard guardhouse door) so a coarse
            // PGRD snap chord routes cleanly around rubble without crossing refused doors.
            if mode != crate::nav::OblivionNavMode::ClassicPgrd && phys.world.fixed_bounds().is_some()
            {
                if let Some(leg0) = bypass.legs.first_mut() {
                    if leg0.space == space && leg0.points.len() >= 2 {
                        let subs = grid.subspaces_in(space);
                        let orig_leg0 = leg0.points.clone();
                        let mut spliced = orig_leg0.clone();
                        if let Some(cache) = nav_cache {
                            splice_blocked_pilot_leg0(
                                space,
                                from.pos,
                                &mut spliced,
                                phys,
                                cache,
                                openable,
                                subs,
                            );
                        } else {
                            crate::navmesh::with_shared_nav_cache(|cache| {
                                splice_blocked_pilot_leg0(
                                    space,
                                    from.pos,
                                    &mut spliced,
                                    phys,
                                    cache,
                                    openable,
                                    subs,
                                );
                            });
                        }
                        if spliced != orig_leg0 && !routing::crosses_refusal_departing(phys, &spliced, refused) {
                            let seg_len = |pts: &[[f32; 3]]| {
                                pts.windows(2)
                                    .map(|w| Vec3::from_array(w[0]).distance(w[1].into()))
                                    .sum::<f32>()
                            };
                            bypass.length =
                                (bypass.length - seg_len(&orig_leg0)).max(0.0) + seg_len(&spliced);
                            leg0.points = spliced;
                        }
                    }
                }
            }
            *path = bypass;
            return Ok(());
        }
    }
    // Keep a collision veto distinguishable from an empty graph in live
    // reports. Only inspect loaded doors on the final failed route.
    for &id in refused {
        let Some(pose) = phys.doors.get(&id).map(|d| d.shown) else { continue };
        if crosses_refusal(phys, &orig_points, &[id]) {
            info!("pilot: local route in {space:?} crosses refused door {id:08X}, physics pose {pose:?}");
            break;
        }
    }
    if mode == crate::nav::OblivionNavMode::Hybrid {
        let crossing = orig_points.windows(2).find(|pair| crosses_refusal(phys, pair, refused));
        Err(RouteFailure::blocked("refused crossing", crossing.unwrap_or_default()))
    } else {
        Err(RouteFailure::Native(fnv_nav::PathError::Unreachable { expanded: 0 }))
    }
}

/// A refusal consumes at most one retry. Rediscovering the same door is
/// evidence that the route has made no progress.
pub fn retry_refused_door(
    tried: &mut Vec<(u32, String)>,
    door: u32,
    reason: &str,
    replans: &mut u8,
    limit: u8,
) -> bool {
    if !blacklist_disabled_door(tried, door, reason) || *replans >= limit {
        return false;
    }
    *replans = replans.saturating_add(1);
    *replans < limit
}

#[test]
fn t330_pilot_ops_parse() {
    for json in [
        r#"{"op":"take_all"}"#,
        r#"{"op":"confirm_sleep"}"#,
        r#"{"op":"buy_item","index":1}"#,
        r#"{"op":"attack","target":"synthetic"}"#,
    ] {
        let action = serde_json::from_str::<fnv_game::runner::Action>(json).unwrap();
        assert!(!fnv_game::runner::applies_now(&action));
        if matches!(action, fnv_game::runner::Action::Attack { .. }) {
            assert!(melee_available(Some(&Default::default())));
            assert!(!melee_available(None));
            let mut control = nvf_play::control::PlayerControl::default();
            melee_input(&mut control, 0.);
            assert!(control.trigger && control.weapon_out);
            melee_input(&mut control, 0.2);
            assert!(!control.trigger);
        } else {
            assert!(menu_input(&action));
            let response = drive_menu(&mut World::new(), &action, &mut MenuProgress::default());
            if matches!(action, fnv_game::runner::Action::BuyItem { .. }) {
                assert!(matches!(response, Some(Err(_))));
            } else {
                assert!(response.is_none());
            }
        }
    }
}

#[test]
fn t330_distant_interior_uses_exterior_door_before_walking() {
    use fnv_world::pathgrid::{PathGrid, PathGridPoint};
    let line = PathGrid {
        cell: 1, form_id: 2,
        points: (0..=5600).map(|i| PathGridPoint {
            pos: [i as f32 * 17.5, 0., 0.], connection_count: 1, enabled: true, auto_generated: false,
        }).collect(),
        adjacency: (0..=5600).map(|i| if i < 5600 { vec![i+1] } else { vec![] }).collect(),
        inter_cell: vec![], ref_links: vec![],
    };
    let mut grid = fnv_nav::pathgrid::PathGrids::assemble([(1, line)].into(), |_| Some(Space::World(81)));
    let nav = fnv_nav::NavGraph::default();
    let here = Place { space: Space::World(81), pos: [0.; 3] };
    let door = Place { pos: [98_000., 0., 0.], ..here };
    let goal = Place { space: Space::Interior(78), pos: [1.; 3] };
    let params = fnv_nav::PathParams::default();
    assert!(outdoor_goal(&grid, &nav, here, goal, &params, &Default::default()).is_none());
    // An isolated final subspace prevents the router bridging the missing tail.
    grid.add_subspace(fnv_nav::pathgrid::SubSpaceVolume::axis_aligned(
        8, here.space, door.pos, [500.; 3],
    ));
    grid.connect(door, goal, fnv_nav::graph::DoorEdge {
        door: 12, to_door: 13, arrival: goal.pos, arrival_heading: 0., to: 0, door_at: Some(door.pos),
    });
    assert!(matches!(route(&grid, here, goal, &params, &nav), Err(fnv_nav::PathError::Unreachable { expanded: 4999 })));
    assert_eq!(outdoor_goal(&grid, &nav, here, goal, &params, &Default::default()).unwrap().pos, door.pos);
}

#[test]
fn t330_marker_winning_flags_and_names() {
    let here = Place { space: Space::World(99), pos: [0.; 3] };
    let dest = Place { pos: [100_000., 0., 0.], ..here };
    let refs = fnv_sim::RefTable::default();
    let map = DataState::default();
    let pick = |markers: &[_]| nearest_marker(markers, &map, &refs, 99, here, dest, &[]).map(|v| v.1);
    let mut candidate = nvf_play::pipboy::data::read::Marker {
        name: "Haltestelle".into(), flags: 3, form: 17, world: 99, pos: [97_000., 0., 0.],
        radius: 0., kind: 0, reputation: None,
    };
    assert_eq!(pick(&[]), None);
    let mut other = candidate.clone();
    other.form = 18;
    other.pos[0] = 72_000.;
    assert_eq!(pick(&[other.clone(), candidate.clone()]), Some(17));
    candidate.name = "Estacion".into();
    candidate.form = 33;
    assert_eq!(pick(&[candidate.clone()]), Some(33));
    for flags in 0..3 {
        candidate.flags = flags;
        assert_eq!(pick(&[candidate.clone(), other.clone()]), Some(18));
    }
    other.pos[0] = -35_000.;
    assert_eq!(pick(&[other]), None);
}

/// Shared pilot run flags propagated from CLI arguments into single-chain and batch
/// `Pilot` instances (`nvforever::pilot` and `nvforever::pilot::batch`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PilotRunFlags {
    pub god: bool,
    pub save_load: bool,
    pub strict_target: bool,
    pub set_given: bool,
    pub navigation_policy: Option<PilotNavigationPolicy>,
    pub intervention_log: Option<std::path::PathBuf>,
}

impl PilotRunFlags {
    pub fn from_cli(no_god: bool, save_load: bool, strict_target: bool) -> Self {
        Self {
            god: !no_god,
            save_load,
            strict_target,
            set_given: false,
            navigation_policy: None,
            intervention_log: None,
        }
    }

    pub fn with_set_given(mut self, set_given: bool) -> Self {
        self.set_given = set_given;
        self
    }

    pub fn with_navigation_policy(
        mut self,
        policy: Option<PilotNavigationPolicy>,
        log: Option<std::path::PathBuf>,
    ) -> Self {
        self.navigation_policy = policy;
        self.intervention_log = log;
        self
    }
}

/// Outcome of a completed pilot `Phase::Aim` step, shared by `nvforever::pilot`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AimResolution {
    /// Non-`None` whenever the crosshair missed (`ok == false`) and must be recorded as a
    /// `could_not_target` finding.
    pub finding: Option<String>,
    /// `Ok(target)` to dispatch the interaction, or `Err(reason)` when `strict_target`
    /// (`--pilot-strict-target`) refuses to dispatch on a missed crosshair.
    pub result: Result<FormId, String>,
}

use nvf_play::activate::aim::AimMiss;

/// Per-action budget. Only observed movement after the initial approach
/// can earn another walk. A new walk still needs a new first-hit pick.
#[derive(Default)]
pub struct ActorReapproach {
    used: bool,
}

impl ActorReapproach {
    pub fn retry(&mut self, from: Place, initial: Place, live: Place, approach: f32) -> bool {
        if self.used {
            return false;
        }
        if live.space != from.space {
            if initial.space == from.space {
                self.used = true;
                return true;
            }
            return false;
        }
        let displacement = distance(initial.pos, live.pos);
        let gap = distance(from.pos, live.pos);
        if !displacement.is_finite()
            || !gap.is_finite()
            || initial.space != live.space
            || displacement < 24.
            || gap <= approach
            || gap > 512.
        {
            return false;
        }
        self.used = true;
        true
    }
}

/// Resolves a completed pilot crosshair aim step.
///
/// Always produces a `could_not_target` finding message when `ok == false`. Under default
/// diagnostic mode (`strict_target == false`), still returns `Ok(target)` to preserve
/// existing diagnostic continuation; under opt-in `--pilot-strict-target`
/// (`strict_target == true`), returns `Err(...)` before dispatching so no interaction or
/// quest advancement can proceed on a missed crosshair.
pub fn resolve_aim_outcome(
    strict_target: bool,
    target: FormId,
    miss: Option<&AimMiss>,
    feet: [f32; 3],
    name: &str,
    what: &str,
    ok: bool,
) -> AimResolution {
    if ok {
        return AimResolution {
            finding: None,
            result: Ok(target),
        };
    }
    let had_desc = match miss {
        None | Some(AimMiss::None) => "nothing".to_string(),
        Some(AimMiss::DifferentRef { id, name, distance }) if *id != target.0 => {
            format!("{name} {id:08X} at {distance:.0} units instead")
        }
        Some(AimMiss::MatchingOutOfEyeReach(len)) => {
            format!("the target, out of eye reach at {len:.2} units")
        }
        Some(AimMiss::MatchingBlocked) => {
            "the target, but the eye ray is blocked".to_string()
        }
        Some(AimMiss::DifferentRef { .. } | AimMiss::StaleView) => {
            "no confirmed target (stale view)".to_string()
        }
    };
    let msg = format!(
        "standing at ({:.0}, {:.0}, {:.0}) and looking at {name}, the crosshair took {had_desc}: a player could not {what} it from here",
        feet[0], feet[1], feet[2]
    );
    let result = if strict_target {
        Err(format!("could not target {name}: {msg}"))
    } else {
        Ok(target)
    };
    AimResolution {
        finding: Some(msg),
        result,
    }
}

#[cfg(test)]
mod t141s_tests {
    use super::{resolve_aim_outcome, ActorReapproach, AimMiss, PilotRunFlags, Place, Space};
    use fnv_sim::FormId;

    #[test]
    fn t152b1_same_actor_is_never_an_alternative() {
        let id = FormId(0x23510);
        let miss = resolve_aim_outcome(
            true,
            id,
            Some(&AimMiss::DifferentRef {
                id: id.0,
                name: "Modryn Oreyn".into(),
                distance: 146.,
            }),
            [-226., 242., -112.],
            "ModrynOreynRef",
            "talk to",
            false,
        );
        let error = miss.result.unwrap_err();
        assert!(!error.contains("instead"), "{error}");
    }

    #[test]
    fn t152b1_reapproach_budget_and_diagnostics() {
        let at = |x| Place {
            space: Space::Interior(81),
            pos: [x, 34., -10.],
        };
        let mut retry = ActorReapproach::default();
        assert!(!retry.retry(at(0.), at(146.), at(146.), 100.));
        assert!(!retry.retry(at(0.), at(146.), at(700.), 100.));
        assert!(!retry.retry(
            at(0.),
            at(146.),
            Place {
                space: Space::World(81),
                ..at(280.)
            },
            100.
        ));
        assert!(retry.retry(at(0.), at(146.), at(280.), 100.));
        assert!(!retry.retry(at(0.), at(280.), at(390.), 100.));
        let other = AimMiss::DifferentRef {
            id: 89,
            name: "Sprecher".into(),
            distance: 146.,
        };
        let different = resolve_aim_outcome(
            true,
            FormId(88),
            Some(&other),
            at(0.).pos,
            "Sprecher",
            "talk to",
            false,
        );
        assert!(different
            .result
            .unwrap_err()
            .contains("00000059 at 146 units instead"));
        for (miss, part) in [
            (AimMiss::None, "nothing"),
            (AimMiss::MatchingBlocked, "blocked"),
            (AimMiss::MatchingOutOfEyeReach(159.), "159.00"),
            (AimMiss::StaleView, "stale view"),
        ] {
            let r = resolve_aim_outcome(
                true,
                FormId(88),
                Some(&miss),
                at(0.).pos,
                "Sprecher",
                "talk to",
                false,
            );
            let e = r.result.unwrap_err();
            assert!(e.contains(part) && !e.contains("instead"));
        }
    }

    #[test]
    fn t141s_resolve_aim_outcome_strict_vs_diagnostic() {
        let target = FormId(0x0001_2345);

        // 1. Default diagnostic mode (`strict_target == false`): records finding and still dispatches.
        let diag = resolve_aim_outcome(
            false,
            target,
            None,
            [10.0, 20.0, 30.0],
            "TargetNpc",
            "talk to",
            false,
        );
        assert_eq!(diag.result, Ok(target));
        let diag_msg = diag.finding.expect("missed aim must record could_not_target");
        assert!(diag_msg.contains("nothing"), "unexpected message: {diag_msg}");

        // 2. Opt-in strict mode (`strict_target == true`) with obstructing target: records finding AND fails.
        let strict_miss = resolve_aim_outcome(
            true,
            target,
            Some(&AimMiss::DifferentRef {id:0x9999,name:"Crate".into(),distance:64.}),
            [10.0, 20.0, 30.0],
            "TargetNpc",
            "activate",
            false,
        );
        let strict_finding = strict_miss
            .finding
            .expect("strict missed aim must still record could_not_target");
        assert!(strict_finding.contains("Crate 00009999 at 64 units instead"));
        let err = strict_miss
            .result
            .expect_err("strict missed aim must return Err instead of Ok(target)");
        assert!(err.contains("could not target TargetNpc"), "unexpected error: {err}");
        assert!(err.contains("Crate 00009999"), "unexpected error: {err}");

        // 3. Opt-in strict mode (`strict_target == true`) with empty crosshair (`had == None`): records finding AND fails.
        let strict_empty = resolve_aim_outcome(
            true,
            target,
            None,
            [1.0, 2.0, 3.0],
            "TestDoor",
            "activate",
            false,
        );
        assert!(strict_empty.finding.as_deref().is_some_and(|m| m.contains("nothing")));
        let empty_err = strict_empty.result.unwrap_err();
        assert!(empty_err.contains("could not target TestDoor"), "unexpected error: {empty_err}");

        // 4. Opt-in strict mode (`strict_target == true`) with valid hit: dispatches cleanly with 0 findings.
        let strict_hit = resolve_aim_outcome(
            true,
            target,
            None,
            [10.0, 20.0, 30.0],
            "TargetNpc",
            "talk to",
            true,
        );
        assert_eq!(strict_hit.result, Ok(target));
        assert!(strict_hit.finding.is_none());
    }

    #[test]
    fn t141s_pilot_run_flags_propagate_strict_target_for_single_and_batch() {
        use super::PilotNavigationPolicy;
        use std::path::PathBuf;

        let default_flags = PilotRunFlags::from_cli(false, false, false);
        assert_eq!(
            default_flags,
            PilotRunFlags {
                god: true,
                save_load: false,
                strict_target: false,
                set_given: false,
                navigation_policy: None,
                intervention_log: None,
            }
        );

        let strict_batch_flags = PilotRunFlags::from_cli(true, true, true);
        assert_eq!(
            strict_batch_flags,
            PilotRunFlags {
                god: false,
                save_load: true,
                strict_target: true,
                set_given: false,
                navigation_policy: None,
                intervention_log: None,
            }
        );

        let log = PathBuf::from("interventions.jsonl");
        let assisted = PilotRunFlags::from_cli(true, false, true)
            .with_set_given(true)
            .with_navigation_policy(Some(PilotNavigationPolicy::Assisted), Some(log.clone()));
        assert!(assisted.set_given);
        assert_eq!(assisted.navigation_policy, Some(PilotNavigationPolicy::Assisted));
        assert_eq!(assisted.intervention_log, Some(log));
    }

    #[test]
    fn phase3a_v2_outdoor_frontier_fallback_allows_pickable_lock_and_refuses_key_only() {
        use super::{
            filter_player_portals, outdoor_frontier_for_unloaded_interior, select_travel_landing,
            travel_approach,
        };
        use crate::test_fixtures::{base, placed};
        use bevy::prelude::World as BevyWorld;
        use fnv_nav::{graph::DoorEdge, pathgrid::PathGrids, NavGraph, PathParams};
        use fnv_sim::{
            forms::{BaseData, Door, FormStore},
            refs::{Lock, RefTable},
            World as SimWorld,
        };
        use nvf_play::pipboy::data::{read::Marker, DataState};

        let world = 0x10_u32;
        let city_world = 0x11_u32;
        let interior = 0x12_u32;
        let gate_door = 0x101_u32;
        let shop_door = 0x102_u32;
        let back_door = 0x103_u32;
        let door_base = 0x200_u32;
        let marker_id = 0x301_u32;
        let parent_cell = 0x400_u32;
        let city_cell = 0x401_u32;

        let here = Place {
            space: Space::World(world),
            pos: [0.0, 0.0, 0.0],
        };
        let gate_outside = Place {
            space: Space::World(world),
            pos: [100_000.0, 0.0, 0.0],
        };
        let city_street = Place {
            space: Space::World(city_world),
            pos: [100_000.0, 0.0, 0.0],
        };
        let interior_goal = Place {
            space: Space::Interior(interior),
            pos: [100.0, 0.0, 0.0],
        };

        let build_grid = |extra_unlocked_door: bool| {
            let mut g = PathGrids::default();
            g.connect(
                gate_outside,
                city_street,
                DoorEdge {
                    door: gate_door,
                    to_door: gate_door + 1000,
                    arrival: city_street.pos,
                    arrival_heading: 0.0,
                    to: 0,
                    door_at: Some(gate_outside.pos),
                },
            );
            g.connect(
                city_street,
                interior_goal,
                DoorEdge {
                    door: shop_door,
                    to_door: shop_door + 1000,
                    arrival: interior_goal.pos,
                    arrival_heading: 0.0,
                    to: 0,
                    door_at: Some(city_street.pos),
                },
            );
            if extra_unlocked_door {
                g.connect(
                    city_street,
                    interior_goal,
                    DoorEdge {
                        door: back_door,
                        to_door: back_door + 1000,
                        arrival: interior_goal.pos,
                        arrival_heading: 0.0,
                        to: 0,
                        door_at: Some(city_street.pos),
                    },
                );
            }
            g
        };
        let nav = NavGraph::default();
        let make_marker = |flags: u8| Marker {
            name: "CityGate".into(),
            form: marker_id,
            world: city_world,
            pos: city_street.pos,
            kind: 0,
            flags,
            radius: 0.0,
            reputation: None,
        };
        let discovered_map = |found: bool| {
            let mut bw = BevyWorld::new();
            bw.init_resource::<DataState>();
            if found {
                DataState::restore_discovered(&mut bw, [marker_id].into_iter().collect());
            }
            bw.remove_resource::<DataState>().unwrap()
        };

        let mut hedr = Vec::with_capacity(12);
        hedr.extend_from_slice(&1.0f32.to_le_bytes());
        hedr.extend_from_slice(&0u32.to_le_bytes());
        hedr.extend_from_slice(&0x800u32.to_le_bytes());
        let mut body = Vec::with_capacity(18);
        body.extend_from_slice(b"HEDR");
        body.extend_from_slice(&(hedr.len() as u16).to_le_bytes());
        body.extend_from_slice(&hedr);
        let mut tes4_bytes = Vec::with_capacity(20 + body.len());
        tes4_bytes.extend_from_slice(b"TES4");
        tes4_bytes.extend_from_slice(&(body.len() as u32).to_le_bytes());
        tes4_bytes.extend_from_slice(&0u32.to_le_bytes());
        tes4_bytes.extend_from_slice(&0u32.to_le_bytes());
        tes4_bytes.extend_from_slice(&0u32.to_le_bytes());
        tes4_bytes.extend_from_slice(&body);
        let plugins = [fnv_esm::Plugin::parse(&tes4_bytes, "Synthetic.esm".into()).unwrap()];
        let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
        let schema_dir =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/oblivion");
        let schema = fnv_esm::Schema::load_dir(&schema_dir).unwrap();
        let functions: serde_json::Value =
            serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).unwrap();
        let _extender = nvf_play::script::ScriptState::over_plugins(&plugins);

        let run_case = |lock_level: u8,
                        flags: u8,
                        discovered: bool,
                        goal: Place,
                        extra_unlocked_door: bool,
                        use_selector: bool| {
            let mut forms = FormStore::default();
            let mut db = base(
                door_base,
                Some("Door"),
                BaseData::Door(Door {
                    automatic: false,
                    minimal_use: false,
                }),
            );
            db.sig = *b"DOOR";
            forms.sigs.insert(FormId(door_base), *b"DOOR");
            forms.bases.insert(FormId(door_base), db);

            let mut refs = RefTable::default();
            refs.world_parents
                .insert(FormId(city_world), FormId(world));
            refs.refs
                .insert(FormId(gate_door), placed(gate_door, door_base, parent_cell));
            let mut shop = placed(shop_door, door_base, city_cell);
            shop.lock = Some(Lock {
                level: lock_level,
                key: None,
                leveled: false,
            });
            refs.refs.insert(FormId(shop_door), shop);
            refs.refs
                .insert(FormId(marker_id), placed(marker_id, door_base, city_cell));
            if extra_unlocked_door {
                refs.refs
                    .insert(FormId(back_door), placed(back_door, door_base, city_cell));
            }
            let local_grid = build_grid(extra_unlocked_door);

            let game_data = fnv_game::data::GameData::build(
                &lo,
                &schema,
                fnv_script::FunctionTable::builtin().unwrap(),
                &functions,
                &refs,
            );
            let game = fnv_game::Game::new(
                &game_data,
                SimWorld::new(&forms, &refs, Default::default()),
                Default::default(),
            );
            assert!(game.is_oblivion());

            let mut strict_params = PathParams {
                open_locked: true,
                ..Default::default()
            };
            filter_player_portals(
                &local_grid,
                &nav,
                &game,
                &game.world,
                here,
                goal,
                &mut strict_params,
                true,
            );
            let map = discovered_map(discovered);
            let marker = make_marker(flags);
            if use_selector {
                assert!(
                    travel_approach(&local_grid, &nav, here, goal, &strict_params, &refs).is_some()
                );
                select_travel_landing(
                    &local_grid,
                    &nav,
                    &game,
                    &game.world,
                    &refs,
                    None,
                    &map,
                    std::slice::from_ref(&marker),
                    world,
                    here,
                    goal,
                    &strict_params,
                    &[],
                    Some(0.0),
                )
            } else {
                if matches!(goal.space, Space::Interior(_)) {
                    assert!(
                        travel_approach(&local_grid, &nav, here, goal, &strict_params, &refs)
                            .is_none()
                    );
                }
                outdoor_frontier_for_unloaded_interior(
                    &local_grid,
                    &nav,
                    &game,
                    &game.world,
                    &refs,
                    None,
                    &map,
                    std::slice::from_ref(&marker),
                    world,
                    here,
                    goal,
                    &strict_params,
                    &[],
                    None,
                )
            }
        };

        // 1. Non-key-only XLOC (level = 40) with authored travel-enabled marker (flags = 3).
        let authored = run_case(40, 3, false, interior_goal, false, false)
            .expect("authored travel-enabled marker should be picked");
        assert_eq!(authored.1, marker_id);
        assert_eq!(authored.2, gate_outside);

        // 2. Non-key-only XLOC (level = 40) with undiscovered non-travel marker (flags = 0).
        assert!(run_case(40, 0, false, interior_goal, false, false).is_none());

        // 3. Same flags = 0 marker AFTER explicit DataState discovery.
        let discovered = run_case(40, 0, true, interior_goal, false, false)
            .expect("explicitly discovered marker should be picked");
        assert_eq!(discovered.1, marker_id);
        assert_eq!(discovered.2, gate_outside);

        // 4. Key-only XLOC (level = 255) refused even with flags = 3 and discovered.
        assert!(run_case(255, 3, true, interior_goal, false, false).is_none());

        // 5. Cross-world exterior goal (Space::World) must be rejected by the interior fallback.
        assert!(run_case(40, 3, true, city_street, false, false).is_none());

        // 6. Unlocked interior where strict travel_approach returns Some(..) and the direct
        //    fallback WOULD succeed outdoors, while the interior goal is unreachable from
        //    the door arrival (best_remaining = None): selector MUST refuse without fallback.
        {
            use fnv_world::pathgrid::{PathGrid, PathGridPoint};
            let unreachable_interior_goal = Place {
                space: Space::Interior(interior),
                pos: [5000.0, 0.0, 0.0],
            };
            let mut case6_grid = PathGrids::assemble(
                std::collections::BTreeMap::from([(
                    interior,
                    PathGrid {
                        cell: interior,
                        form_id: interior + 100,
                        points: [100.0, 110.0, 5000.0, 5010.0]
                            .map(|x| PathGridPoint {
                                pos: [x, 0.0, 0.0],
                                connection_count: 1,
                                enabled: true,
                                auto_generated: false,
                            })
                            .to_vec(),
                        adjacency: vec![vec![1], vec![0], vec![3], vec![2]],
                        inter_cell: vec![],
                        ref_links: vec![],
                    },
                )]),
                |_| Some(Space::Interior(interior)),
            );
            case6_grid.connect(
                gate_outside,
                city_street,
                DoorEdge {
                    door: gate_door,
                    to_door: gate_door + 1000,
                    arrival: city_street.pos,
                    arrival_heading: 0.0,
                    to: 0,
                    door_at: Some(gate_outside.pos),
                },
            );
            case6_grid.connect(
                city_street,
                interior_goal,
                DoorEdge {
                    door: shop_door,
                    to_door: shop_door + 1000,
                    arrival: interior_goal.pos,
                    arrival_heading: 0.0,
                    to: 0,
                    door_at: Some(city_street.pos),
                },
            );

            let mut forms = FormStore::default();
            let mut db = base(
                door_base,
                Some("Door"),
                BaseData::Door(Door {
                    automatic: false,
                    minimal_use: false,
                }),
            );
            db.sig = *b"DOOR";
            forms.sigs.insert(FormId(door_base), *b"DOOR");
            forms.bases.insert(FormId(door_base), db);

            let mut refs = RefTable::default();
            refs.world_parents
                .insert(FormId(city_world), FormId(world));
            refs.refs
                .insert(FormId(gate_door), placed(gate_door, door_base, parent_cell));
            // Unlocked interior door (no XLOC).
            refs.refs
                .insert(FormId(shop_door), placed(shop_door, door_base, city_cell));
            refs.refs
                .insert(FormId(marker_id), placed(marker_id, door_base, city_cell));

            let game_data = fnv_game::data::GameData::build(
                &lo,
                &schema,
                fnv_script::FunctionTable::builtin().unwrap(),
                &functions,
                &refs,
            );
            let game = fnv_game::Game::new(
                &game_data,
                SimWorld::new(&forms, &refs, Default::default()),
                Default::default(),
            );
            let mut strict_params = PathParams {
                open_locked: true,
                ..Default::default()
            };
            filter_player_portals(
                &case6_grid,
                &nav,
                &game,
                &game.world,
                here,
                unreachable_interior_goal,
                &mut strict_params,
                true,
            );
            let map = discovered_map(true);
            let marker = make_marker(3);

            assert!(travel_approach(
                &case6_grid,
                &nav,
                here,
                unreachable_interior_goal,
                &strict_params,
                &refs
            )
            .is_some());
            assert!(super::choose_landing_with_game(
                &case6_grid,
                &nav,
                &game.world,
                Some(&game),
                here,
                unreachable_interior_goal,
                &strict_params,
                Some(city_street),
                100_000.0,
                vec![(0.0, marker_id, city_street)],
            )
            .is_none());
            assert!(outdoor_frontier_for_unloaded_interior(
                &case6_grid,
                &nav,
                &game,
                &game.world,
                &refs,
                None,
                &map,
                std::slice::from_ref(&marker),
                world,
                here,
                unreachable_interior_goal,
                &strict_params,
                &[],
                None,
            )
            .is_some());
            assert!(select_travel_landing(
                &case6_grid,
                &nav,
                &game,
                &game.world,
                &refs,
                None,
                &map,
                std::slice::from_ref(&marker),
                world,
                here,
                unreachable_interior_goal,
                &strict_params,
                &[],
                None,
            )
            .is_none());
        }
    }

    #[test]
    fn phase3a_v2_wait_quest_stage_matched_scopes_to_tes4_transitions() {
        use super::wait_quest_stage_matched;

        // 1. TES4 same-frame transition: not done on tick 0, then done without exact match.
        let mut part = 0;
        assert!(!wait_quest_stage_matched(true, false, false, &mut part));
        assert_eq!(part, 1);
        assert!(wait_quest_stage_matched(true, false, true, &mut part));

        // 2. TES4 historical completion: already done on tick 0 -> stays false unless exact.
        let mut hist = 0;
        assert!(!wait_quest_stage_matched(true, false, true, &mut hist));
        assert_eq!(hist, 2);
        assert!(!wait_quest_stage_matched(true, false, true, &mut hist));
        assert!(wait_quest_stage_matched(true, true, true, &mut hist));

        // 3. TES4 skipped stage: never done and not exact -> stays false.
        let mut skipped = 0;
        assert!(!wait_quest_stage_matched(true, false, false, &mut skipped));
        assert!(!wait_quest_stage_matched(true, false, false, &mut skipped));

        // 4. Fallout compatibility: exact match only, never satisfied by stage_done_now alone.
        let mut fnv = 0;
        assert!(!wait_quest_stage_matched(false, false, false, &mut fnv));
        assert!(!wait_quest_stage_matched(false, false, true, &mut fnv));
        assert!(wait_quest_stage_matched(false, true, true, &mut fnv));
    }

    #[test]
    fn phase3a_v3_opening_hours_wait_hours_day_night_and_invalid() {
        use super::opening_hours_wait_hours;

        for hour in [8.5_f32, 12.0, 19.49] {
            assert_eq!(opening_hours_wait_hours(hour), None, "hour={hour}");
        }
        assert_eq!(opening_hours_wait_hours(2.83), Some(8));
        assert_eq!(opening_hours_wait_hours(0.98), Some(10));
        assert_eq!(opening_hours_wait_hours(19.5), Some(15));
        assert_eq!(opening_hours_wait_hours(23.5), Some(11));
        assert_eq!(opening_hours_wait_hours(8.49), Some(2));
        assert_eq!(opening_hours_wait_hours(f32::NAN), None);
        assert_eq!(opening_hours_wait_hours(f32::INFINITY), None);
        assert_eq!(opening_hours_wait_hours(f32::NEG_INFINITY), None);
    }

    #[test]
    fn phase3a_v3_travel_aid_clear_of_modals_guards_all_modal_flags() {
        use super::travel_aid_clear_of_modals;

        assert!(travel_aid_clear_of_modals(false, false, false, false));
        assert!(!travel_aid_clear_of_modals(true, false, false, false));
        assert!(!travel_aid_clear_of_modals(false, true, false, false));
        assert!(!travel_aid_clear_of_modals(false, false, true, false));
        assert!(!travel_aid_clear_of_modals(false, false, false, true));
    }

    #[test]
    fn phase3a_v3_nearest_exterior_exit_goal_bfs_and_lock_controls() {
        use super::nearest_exterior_exit_goal;
        use fnv_nav::{
            graph::{DoorEdge, DoorLock},
            pathgrid::PathGrids,
            NavGraph, PathParams, Place, Space,
        };

        let edge = |door: u32, to_door: u32, door_at: [f32; 3], arrival: [f32; 3]| DoorEdge {
            door,
            to_door,
            arrival,
            arrival_heading: 0.0,
            to: 0,
            door_at: Some(door_at),
        };

        let interior_a = Space::Interior(10);
        let interior_b = Space::Interior(11);
        let world_space = Space::World(60);
        let world_arrival = [1200.0, 2400.0, 64.0];

        let mut grid = PathGrids::default();
        grid.connect(
            Place { space: interior_a, pos: [100.0, 0.0, 0.0] },
            Place { space: interior_b, pos: [0.0, 0.0, 0.0] },
            edge(0x101, 0x102, [100.0, 0.0, 0.0], [0.0, 0.0, 0.0]),
        );
        grid.connect(
            Place { space: interior_b, pos: [200.0, 0.0, 0.0] },
            Place { space: world_space, pos: world_arrival },
            edge(0x201, 0x202, [200.0, 0.0, 0.0], world_arrival),
        );

        let here_interior = Place { space: interior_a, pos: [0.0, 0.0, 0.0] };
        let here_world = Place { space: world_space, pos: [0.0, 0.0, 0.0] };
        let nav = NavGraph::default();
        let params = PathParams::default();

        // (a) Already-exterior start returns None.
        assert_eq!(nearest_exterior_exit_goal(&grid, &nav, here_world, &params), None);

        // (b) 2-hop unlocked interior reaches World(60) arrival.
        assert_eq!(
            nearest_exterior_exit_goal(&grid, &nav, here_interior, &params),
            Some(Place { space: world_space, pos: world_arrival })
        );

        // (c) Exit door locked without matching key returns None (both keyed and keyless locks).
        let mut keyed_lock_nav = NavGraph::default();
        keyed_lock_nav.door_locks.insert(0x201, DoorLock { level: 50, key: Some(0x900) });
        assert_eq!(nearest_exterior_exit_goal(&grid, &keyed_lock_nav, here_interior, &params), None);

        let mut keyless_lock_nav = NavGraph::default();
        keyless_lock_nav.door_locks.insert(0x201, DoorLock { level: 100, key: None });
        assert_eq!(nearest_exterior_exit_goal(&grid, &keyless_lock_nav, here_interior, &params), None);

        // (d) Disabled or refused exit door returns None (even when through_disabled is set).
        let mut disabled_nav = NavGraph::default();
        disabled_nav.disabled_doors.insert(0x201);
        let mut allow_disabled = PathParams::default();
        allow_disabled.through_disabled = true;
        assert_eq!(nearest_exterior_exit_goal(&grid, &disabled_nav, here_interior, &params), None);
        assert_eq!(nearest_exterior_exit_goal(&grid, &disabled_nav, here_interior, &allow_disabled), None);

        let mut refused = PathParams::default();
        refused.refused_doors.push(0x201);
        assert_eq!(nearest_exterior_exit_goal(&grid, &nav, here_interior, &refused), None);

        // (e) Locked exit door with matching key in params.keys succeeds.
        let mut with_key = PathParams::default();
        with_key.keys.push(0x900);
        assert_eq!(
            nearest_exterior_exit_goal(&grid, &keyed_lock_nav, here_interior, &with_key),
            Some(Place { space: world_space, pos: world_arrival })
        );

        // (f) Winning-override style control: adding/removing a lock on the effective NavGraph
        // flips reachability without recompiling.
        let mut override_nav = NavGraph::default();
        assert_eq!(
            nearest_exterior_exit_goal(&grid, &override_nav, here_interior, &params),
            Some(Place { space: world_space, pos: world_arrival })
        );
        override_nav
            .door_locks
            .insert(0x201, DoorLock { level: 25, key: None });
        assert_eq!(
            nearest_exterior_exit_goal(&grid, &override_nav, here_interior, &params),
            None
        );
        override_nav.door_locks.remove(&0x201);
        assert_eq!(
            nearest_exterior_exit_goal(&grid, &override_nav, here_interior, &params),
            Some(Place { space: world_space, pos: world_arrival })
        );
    }

    #[test]
    fn phase3a_v3_opening_hours_wait_owns_menu_protects_unrelated_modals() {
        use super::opening_hours_wait_owns_menu;
        let wait_code = u32::from(nvf_play::script::MENU_SLEEP_WAIT);

        // 1. Live open WaitMenu with active_menu == Some(MENU_SLEEP_WAIT) returns true.
        assert!(opening_hours_wait_owns_menu(Some(8), true, None, Some(wait_code), false, false, false));
        assert!(opening_hours_wait_owns_menu(Some(8), true, Some(12.5), Some(wait_code), false, false, false));

        // 2. Stale/foreign MENU_SLEEP_WAIT while WaitMenu resource is NOT open returns false.
        assert!(!opening_hours_wait_owns_menu(Some(8), false, Some(1.0), Some(wait_code), false, false, false));

        // 3. Request in flight before WaitMenu opens (active_menu == None) returns true.
        assert!(opening_hours_wait_owns_menu(Some(8), false, Some(1.0), None, false, false, false));
        assert!(opening_hours_wait_owns_menu(Some(8), true, None, None, false, false, false));
        assert!(opening_hours_wait_owns_menu(Some(8), true, Some(12.5), None, false, false, false));

        // 4. Unrelated active menu (e.g. lockpick 1014) returns false.
        assert!(!opening_hours_wait_owns_menu(Some(8), true, None, Some(1014), false, false, false));

        // 5. Message box or overlay blocks even with MENU_SLEEP_WAIT.
        assert!(!opening_hours_wait_owns_menu(Some(8), true, None, Some(wait_code), true, false, false));
        assert!(!opening_hours_wait_owns_menu(Some(8), true, None, Some(wait_code), false, true, false));
        assert!(!opening_hours_wait_owns_menu(Some(8), true, None, None, true, false, false));
        assert!(!opening_hours_wait_owns_menu(Some(8), true, None, None, false, true, false));

        // 6. Missing walk ownership or neither open nor opening returns false.
        assert!(!opening_hours_wait_owns_menu(None, true, Some(12.5), Some(wait_code), false, false, false));
        assert!(!opening_hours_wait_owns_menu(None, true, Some(12.5), None, false, false, false));
        assert!(!opening_hours_wait_owns_menu(Some(8), false, None, None, false, false, false));

        // 7. Active dialogue blocks even with an owned open WaitMenu.
        assert!(!opening_hours_wait_owns_menu(Some(6), true, Some(10.0), Some(wait_code), false, false, true));
    }

    #[test]
    fn phase3a_v3_planner_gap_recovery_requires_playable_dodges_and_scopes_by_leg_and_gap() {
        use super::{PlannerGapDecision, PlannerGapRecovery};

        let mut rec = PlannerGapRecovery::default();
        let gap_a = [100.0, 200.0, 0.0];
        rec.sync_gap(0, gap_a);

        // (a) Locked/paused frames return Paused, never advance dodge_elapsed, and earn 0 credits.
        assert_eq!(rec.begin_or_decide(false), PlannerGapDecision::Paused);
        assert!(!rec.is_dodging());
        assert_eq!(rec.step_active_dodge(false, 10.0), None);
        assert_eq!(rec.physical_credits(), 0);

        // (b) Interrupted dodge: 0.3s playable -> 5.0s locked -> 0.3s playable earns credit only on the second playable slice.
        assert_eq!(rec.begin_or_decide(true), PlannerGapDecision::StartDodge(1));
        assert!(rec.is_dodging());
        assert_eq!(rec.step_active_dodge(true, 0.3), Some((1.0, false)));
        assert_eq!(rec.step_active_dodge(false, 5.0), Some((0.0, false)));
        assert_eq!(rec.physical_credits(), 0);
        assert_eq!(rec.step_active_dodge(true, 0.3), Some((0.0, true)));
        assert!(!rec.is_dodging());
        assert_eq!(rec.physical_credits(), 1);

        // (c) Second full playable dodge earns credit 2 and unlocks AllowIntervention.
        assert_eq!(rec.begin_or_decide(true), PlannerGapDecision::StartDodge(-1));
        assert_eq!(rec.step_active_dodge(true, 0.6), Some((0.0, true)));
        assert_eq!(rec.physical_credits(), 2);
        assert_eq!(rec.begin_or_decide(true), PlannerGapDecision::AllowIntervention);

        // (d) Separate intervention cap: 3 attempts transition to Exhausted without changing physical_credits.
        rec.note_intervention_attempt();
        rec.note_intervention_attempt();
        assert_eq!(rec.intervention_attempts(), 2);
        assert_eq!(rec.begin_or_decide(true), PlannerGapDecision::AllowIntervention);
        rec.note_intervention_attempt();
        assert_eq!(rec.intervention_attempts(), 3);
        assert_eq!(rec.physical_credits(), 2);
        assert_eq!(rec.begin_or_decide(true), PlannerGapDecision::Exhausted);

        // (e) Moved gap (> 32u) on same leg resets credits and intervention attempts.
        let gap_b = [140.0, 200.0, 0.0];
        rec.sync_gap(0, gap_b);
        assert_eq!(rec.physical_credits(), 0);
        assert_eq!(rec.intervention_attempts(), 0);
        assert_eq!(rec.begin_or_decide(true), PlannerGapDecision::StartDodge(1));
        assert_eq!(rec.step_active_dodge(true, 0.6), Some((0.0, true)));
        assert_eq!(rec.begin_or_decide(true), PlannerGapDecision::StartDodge(-1));
        assert_eq!(rec.step_active_dodge(true, 0.6), Some((0.0, true)));
        assert_eq!(rec.begin_or_decide(true), PlannerGapDecision::AllowIntervention);

        // Different leg also resets credits and intervention attempts.
        rec.sync_gap(1, gap_b);
        assert_eq!(rec.physical_credits(), 0);
        assert_eq!(rec.intervention_attempts(), 0);
        assert_eq!(rec.begin_or_decide(true), PlannerGapDecision::StartDodge(1));
    }

    #[test]
    fn phase3a_v7_long_rising_gap_is_bounded_locally() {
        let from = Place { space: Space::World(1), pos: [0.; 3] };
        let goal = Place { pos: [800., 0., 180.], ..from };
        let step = super::local_mesh_gap_step_target(from, goal, 64., 200., 600., 96.).unwrap();
        assert!(step.pos[0].hypot(step.pos[2]) <= 200. && step.pos[2] < 96.);
        let cliff = Place { pos: [800., 0., 1000.], ..from };
        assert!(super::local_mesh_gap_step_target(from, cliff, 64., 200., 600., 96.).is_none());
    }

    #[test]
    fn phase3a_v7_final_segment_keeps_stance_and_endpoint() {
        let feet = [0.; 3];
        let pts = [feet, [138., 0., 0.]];
        let candidate = |goal| super::corridor_short_step_candidate(
            feet, &pts, 1, 0, 200., 96., 64., Some(goal),
        );
        let (pt, _) = candidate([320., 0., 0.]).unwrap();
        assert!(pt[0] > 24. && pt[0] <= 114.);
        assert!(candidate([72., 0., 0.]).is_none());
    }

    #[test]
    fn phase3a_v7_owned_notice_pauses_without_polling() {
        use super::{walk_lockpick_step, WalkLockpickAction};
        let menu = Some(u32::from(nvf_play::lockpick::MENU_LOCKPICK));
        let action = walk_lockpick_step(None, menu, Some((17, 3)), Some(17), true, false, false, false, false);
        assert_eq!(action, WalkLockpickAction::PausedModal);
    }

    #[test]
    fn phase3a_v4_local_mesh_gap_step_target_substeps_within_budget_and_stance() {
        use super::local_mesh_gap_step_target;

        let world = Space::World(1);

        // (a) 205.84 u horizontal gap with dz = 56.8 stops before stance_buf and stays within budgets.
        let from = Place {
            space: world,
            pos: [0.0, 0.0, 0.0],
        };
        let goal_a = Place {
            space: world,
            pos: [205.84, 0.0, 56.8],
        };
        let step_a = local_mesh_gap_step_target(from, goal_a, 64.0, 200.0, 600.0, 96.0)
            .expect("205.84 u gap should produce a bounded sub-step");
        let dist_3d_a = (step_a.pos[0] - from.pos[0])
            .hypot(step_a.pos[1] - from.pos[1])
            .hypot(step_a.pos[2] - from.pos[2]);
        let rem_h_a = (goal_a.pos[0] - step_a.pos[0]).hypot(goal_a.pos[1] - step_a.pos[1]);
        assert!(dist_3d_a <= 200.0, "dist_3d_a={dist_3d_a}");
        assert!(rem_h_a > 64.0, "rem_h_a={rem_h_a}");
        assert!((step_a.pos[2] - from.pos[2]).abs() <= 96.0);
        assert_eq!(step_a.space, world);

        // (b) 500 u gap produces a bounded sub-step strictly within (16, 200].
        let goal_b = Place {
            space: world,
            pos: [500.0, 0.0, 0.0],
        };
        let step_b = local_mesh_gap_step_target(from, goal_b, 64.0, 200.0, 600.0, 96.0)
            .expect("500 u gap should produce a sub-step");
        let dist_3d_b = (step_b.pos[0] - from.pos[0])
            .hypot(step_b.pos[1] - from.pos[1])
            .hypot(step_b.pos[2] - from.pos[2]);
        assert!(dist_3d_b > 16.0 && dist_3d_b <= 200.0, "dist_3d_b={dist_3d_b}");

        // (c) The destination may be farther than the total intervention allowance.
        let goal_c = Place {
            space: world,
            pos: [650.0, 0.0, 0.0],
        };
        let local = local_mesh_gap_step_target(from, goal_c, 64.0, 200.0, 600.0, 96.0).unwrap();
        assert!(local.pos[0] > 16.0 && local.pos[0] <= 200.0);

        // (d) Cross-space returns None.
        let from_int = Place {
            space: Space::Interior(1),
            pos: [0.0, 0.0, 0.0],
        };
        let goal_int = Place {
            space: Space::Interior(2),
            pos: [150.0, 0.0, 0.0],
        };
        assert_eq!(
            local_mesh_gap_step_target(from_int, goal_int, 64.0, 200.0, 600.0, 96.0),
            None
        );

        // (e) Stacked floor (dz = 120.0 > max_dz = 96.0) returns None.
        let goal_e = Place {
            space: world,
            pos: [150.0, 0.0, 120.0],
        };
        assert_eq!(
            local_mesh_gap_step_target(from, goal_e, 64.0, 200.0, 600.0, 96.0),
            None
        );

        // (f) Already near stance (hdist = 75.0, stance_buf = 64.0, usable_h = 10.0 <= 16.0) returns None.
        let goal_f = Place {
            space: world,
            pos: [75.0, 0.0, 0.0],
        };
        assert_eq!(
            local_mesh_gap_step_target(from, goal_f, 64.0, 200.0, 600.0, 96.0),
            None
        );

        // (g) Flat 200.0 u gap with stance_buf = 108.0 strictly clears 108.0 after rounding.
        let goal_g = Place {
            space: world,
            pos: [200.0, 0.0, 0.0],
        };
        let step_g = local_mesh_gap_step_target(from, goal_g, 108.0, 200.0, 600.0, 96.0)
            .expect("200.0 u gap with stance_buf=108.0 should produce a sub-step");
        let rem_h_g = (goal_g.pos[0] - step_g.pos[0]).hypot(goal_g.pos[1] - step_g.pos[1]);
        assert!(rem_h_g > 108.0, "rem_h_g={rem_h_g}");
    }

    #[test]
    fn phase3a_v4_opening_hours_wait_deadline_bounds_stall_exemption() {
        use super::opening_hours_wait_within_deadline;

        assert!(!opening_hours_wait_within_deadline(None, 100.0));
        assert!(opening_hours_wait_within_deadline(Some((8, 10.0)), 100.0));
        assert!(opening_hours_wait_within_deadline(Some((8, 10.0)), 190.0));
        assert!(!opening_hours_wait_within_deadline(Some((8, 10.0)), 190.1));
        assert!(!opening_hours_wait_within_deadline(Some((8, 10.0)), f64::NAN));
        assert!(!opening_hours_wait_within_deadline(Some((8, f64::NAN)), 100.0));
    }

    #[test]
    fn phase3a_v5_wait_step_budget_exhausted_respects_frames_and_cap() {
        use super::wait_step_budget_exhausted;

        // (a) Non-Oblivion ignores step_frames and times out strictly at base_limit (10.0s).
        assert!(!wait_step_budget_exhausted(false, 9.5, 600, 600, 2.0, 220.0));
        assert!(wait_step_budget_exhausted(false, 10.5, 50, 600, 2.0, 220.0));

        // (b) Oblivion at 10.5s with 50/600 frames (accelerated clock) keeps waiting.
        assert!(!wait_step_budget_exhausted(true, 10.5, 50, 600, 2.0, 220.0));

        // (c) Oblivion at 10.5s with 600/600 frames times out.
        assert!(wait_step_budget_exhausted(true, 10.5, 600, 600, 2.0, 220.0));

        // (d) Oblivion past cap_secs (221.0 > 220.0) times out even with 100/600 frames.
        assert!(wait_step_budget_exhausted(true, 221.0, 100, 600, 2.0, 220.0));

        // (e) Non-finite timer or bounds fail closed (true).
        assert!(wait_step_budget_exhausted(true, f64::NAN, 0, 600, 2.0, 220.0));
        assert!(wait_step_budget_exhausted(false, f64::NAN, 0, 600, 2.0, 220.0));
        assert!(wait_step_budget_exhausted(true, f64::INFINITY, 0, 600, 2.0, 220.0));
        assert!(wait_step_budget_exhausted(true, 1.0, 0, 600, f64::NAN, 220.0));
        assert!(wait_step_budget_exhausted(true, 1.0, 0, 600, 2.0, f64::NAN));
    }

    #[test]
    fn phase3a_v5_assisted_stance_radius_distinguishes_target_and_waypoint() {
        use super::assisted_stance_radius;

        // Interaction target uses max(walk_radius, near_target).
        assert!((assisted_stance_radius(true, 64.0, 100.0) - 100.0).abs() < 1e-6);
        assert!((assisted_stance_radius(true, 140.0, 100.0) - 140.0).abs() < 1e-6);

        // Pure MovePlayer waypoint uses only walk_radius.
        assert!((assisted_stance_radius(false, 64.0, 100.0) - 64.0).abs() < 1e-6);
        assert!((assisted_stance_radius(false, 140.0, 100.0) - 140.0).abs() < 1e-6);

        // Negative and non-finite inputs sanitize to 0.0.
        assert!((assisted_stance_radius(true, -25.0, 80.0) - 80.0).abs() < 1e-6);
        assert!((assisted_stance_radius(true, f32::NAN, -10.0)).abs() < 1e-6);
        assert!((assisted_stance_radius(true, f32::INFINITY, 50.0) - 50.0).abs() < 1e-6);
        assert!((assisted_stance_radius(false, -15.0, 100.0)).abs() < 1e-6);
        assert!((assisted_stance_radius(false, f32::NAN, 100.0)).abs() < 1e-6);
        assert!((assisted_stance_radius(false, f32::NEG_INFINITY, 100.0)).abs() < 1e-6);
    }

    #[test]
    fn phase3a_v5_corridor_short_step_candidate_substeps_long_legs_and_respects_bounds() {
        use super::corridor_short_step_candidate;

        let feet = [0.0, 0.0, 0.0];

        // (a) Discrete vertex within 200u is returned directly with its corridor index.
        let pts_a = [[12.0, 0.0, 0.0], [150.0, 0.0, 10.0], [400.0, 0.0, 0.0]];
        assert_eq!(
            corridor_short_step_candidate(feet, &pts_a, 0, 2, 200.0, 96.0, 64.0, None),
            Some(([150.0, 0.0, 10.0], 1))
        );

        // (b) Long exterior segment (600u) sub-steps cleanly to ~184u (<= 200u, > 24u).
        let pts_b = [[600.0, 0.0, 0.0]];
        let (cand_b, idx_b) =
            corridor_short_step_candidate(feet, &pts_b, 0, 0, 200.0, 96.0, 64.0, None)
                .expect("600u segment should sub-step");
        let dist_b = (cand_b[0] - feet[0])
            .hypot(cand_b[1] - feet[1])
            .hypot(cand_b[2] - feet[2]);
        assert_eq!(idx_b, 0);
        assert!(dist_b > 24.0 && dist_b <= 200.0, "dist_b={dist_b}");
        assert!((dist_b - 184.0).abs() < 1e-3, "dist_b={dist_b}");

        // (c) Steep segment exceeding max_dz returns None in both discrete and sub-step paths.
        let pts_c_discrete = [[150.0, 0.0, 120.0]];
        assert_eq!(
            corridor_short_step_candidate(feet, &pts_c_discrete, 0, 0, 200.0, 96.0, 64.0, None),
            None
        );
        let pts_c_long = [[250.0, 0.0, 200.0]];
        assert_eq!(
            corridor_short_step_candidate(feet, &pts_c_long, 0, 0, 200.0, 96.0, 64.0, None),
            None
        );

        // (d) Point inside/at stance_buf of final_goal is rejected; strictly outside is accepted.
        let goal_d = Some([164.0, 0.0, 0.0]);
        let pts_d_in_and_boundary = [[150.0, 0.0, 0.0], [100.0, 0.0, 0.0]];
        assert_eq!(
            corridor_short_step_candidate(feet, &pts_d_in_and_boundary, 0, 1, 200.0, 96.0, 64.0, goal_d),
            None
        );
        let pts_d_mixed = [[150.0, 0.0, 0.0], [100.0, 0.0, 0.0], [99.0, 0.0, 0.0]];
        assert_eq!(
            corridor_short_step_candidate(feet, &pts_d_mixed, 0, 2, 200.0, 96.0, 64.0, goal_d),
            Some(([99.0, 0.0, 0.0], 2))
        );

        // (e) next_idx > max_idx (e.g. door leg clamped before last_idx) returns None.
        assert_eq!(
            corridor_short_step_candidate(feet, &pts_a, 2, 1, 200.0, 96.0, 64.0, None),
            None
        );
        assert_eq!(
            corridor_short_step_candidate(feet, &pts_a, 0, 3, 200.0, 96.0, 64.0, None),
            None
        );

        // (f) Non-finite inputs return None.
        assert_eq!(
            corridor_short_step_candidate([f32::NAN, 0.0, 0.0], &pts_b, 0, 0, 200.0, 96.0, 64.0, None),
            None
        );
        assert_eq!(
            corridor_short_step_candidate(feet, &[[f32::NAN, 0.0, 0.0]], 0, 0, 200.0, 96.0, 64.0, None),
            None
        );
        assert_eq!(
            corridor_short_step_candidate(feet, &pts_b, 0, 0, f32::NAN, 96.0, 64.0, None),
            None
        );
        assert_eq!(
            corridor_short_step_candidate(feet, &pts_b, 0, 0, 200.0, f32::INFINITY, 64.0, None),
            None
        );
        assert_eq!(
            corridor_short_step_candidate(feet, &pts_b, 0, 0, 200.0, 96.0, f32::NAN, None),
            None
        );
        assert_eq!(
            corridor_short_step_candidate(
                feet,
                &pts_b,
                0,
                0,
                200.0,
                96.0,
                64.0,
                Some([f32::INFINITY, 0.0, 0.0])
            ),
            None
        );

        // (g) Swept segment crossing stance_buf is rejected even when endpoint exits the other side.
        let goal_g = Some([92.0, 0.0, 0.0]);
        assert_eq!(
            corridor_short_step_candidate(feet, &[[184.0, 0.0, 0.0]], 0, 0, 200.0, 96.0, 64.0, goal_g),
            None
        );
        assert_eq!(
            corridor_short_step_candidate(feet, &[[400.0, 0.0, 0.0]], 0, 0, 200.0, 96.0, 64.0, goal_g),
            None
        );
    }

    #[test]
    fn phase3a_v5_segment_clears_horizontal_radius_rejects_midsegment_crossing() {
        use super::segment_clears_horizontal_radius;

        // Mid-segment crossing: endpoint (184, 0) is 92u > 64u from goal (92, 0),
        // but the segment passes directly through (92, 0).
        assert!(!segment_clears_horizontal_radius(
            [0.0, 0.0, 0.0],
            [184.0, 0.0, 0.0],
            [92.0, 0.0, 0.0],
            64.0,
        ));

        // Parallel clear segment stays at min_hdist = 100.0 > 64.0.
        assert!(segment_clears_horizontal_radius(
            [0.0, 100.0, 0.0],
            [184.0, 100.0, 0.0],
            [92.0, 0.0, 0.0],
            64.0,
        ));

        // Exact tangent boundary (min_hdist == 64.0) is rejected (strict `>`).
        assert!(!segment_clears_horizontal_radius(
            [0.0, 64.0, 0.0],
            [184.0, 64.0, 0.0],
            [92.0, 0.0, 0.0],
            64.0,
        ));

        // Zero-length segment evaluates point clearance.
        assert!(segment_clears_horizontal_radius(
            [0.0, 0.0, 0.0],
            [0.0, 0.0, 0.0],
            [100.0, 0.0, 0.0],
            64.0,
        ));
        assert!(!segment_clears_horizontal_radius(
            [0.0, 0.0, 0.0],
            [0.0, 0.0, 0.0],
            [64.0, 0.0, 0.0],
            64.0,
        ));

        // Non-finite coordinates and negative/non-finite radius fail closed.
        assert!(!segment_clears_horizontal_radius(
            [f32::NAN, 0.0, 0.0],
            [184.0, 100.0, 0.0],
            [92.0, 0.0, 0.0],
            64.0,
        ));
        assert!(!segment_clears_horizontal_radius(
            [0.0, 100.0, 0.0],
            [184.0, 100.0, 0.0],
            [92.0, 0.0, 0.0],
            -1.0,
        ));
        assert!(!segment_clears_horizontal_radius(
            [0.0, 100.0, 0.0],
            [184.0, 100.0, 0.0],
            [92.0, 0.0, 0.0],
            f32::INFINITY,
        ));
    }

    #[test]
    fn phase3a_v6_direct_child_city_marker_allows_short_cross_world_jump_and_respects_controls() {
        use super::{
            candidate_markers, choose_landing_with_game, filter_player_portals,
            select_travel_landing,
        };
        use crate::test_fixtures::{base, placed};
        use bevy::prelude::World as BevyWorld;
        use fnv_nav::{graph::DoorEdge, pathgrid::PathGrids, NavGraph, PathParams};
        use fnv_sim::{
            forms::{BaseData, Door, FormStore},
            refs::{Lock, RefTable},
            World as SimWorld,
        };
        use fnv_world::pathgrid::{PathGrid, PathGridPoint};
        use nvf_play::pipboy::data::{read::Marker, DataState};

        let parent_world = 60_u32;
        let child_world = 180_488_u32;
        let interior = 180_499_u32;
        let parent_cell = 0x500_u32;
        let child_cell = 0x501_u32;
        let gate_door = 0x601_u32;
        let shop_door = 0x602_u32;
        let door_base = 0x700_u32;
        let child_marker_id = 0x801_u32;
        let parent_marker_id = 0x802_u32;

        let here_parent = Place {
            space: Space::World(parent_world),
            pos: [47_073.0, 82_958.0, 298.0],
        };
        let parent_gate = Place {
            space: Space::World(parent_world),
            pos: [41_751.0, 80_621.0, 1_764.0],
        };
        let child_entry = Place {
            space: Space::World(child_world),
            pos: [34_824.0, 68_408.0, 1_000.0],
        };
        let child_goal = Place {
            space: Space::World(child_world),
            pos: [34_924.0, 68_408.0, 1_000.0],
        };
        let here_inside = Place {
            space: Space::World(child_world),
            pos: [29_924.0, 68_408.0, 1_000.0],
        };
        let parent_marker_pos = [42_000.0, 81_000.0, 1_764.0];
        let interior_goal = Place {
            space: Space::Interior(interior),
            pos: [100.0, 0.0, 0.0],
        };
        assert!(super::distance(here_parent.pos, parent_gate.pos) < super::FT_MIN_SAVINGS);

        let mut grid = PathGrids::assemble(
            std::collections::BTreeMap::from([
                (
                    child_cell,
                    PathGrid {
                        cell: child_cell,
                        form_id: child_cell + 100,
                        points: [child_entry.pos, child_goal.pos]
                            .map(|pos| PathGridPoint {
                                pos,
                                connection_count: 1,
                                enabled: true,
                                auto_generated: false,
                            })
                            .to_vec(),
                        adjacency: vec![vec![1], vec![0]],
                        inter_cell: vec![],
                        ref_links: vec![],
                    },
                ),
                (
                    interior,
                    PathGrid {
                        cell: interior,
                        form_id: interior + 100,
                        points: [[100.0, 0.0, 0.0], [200.0, 0.0, 0.0]]
                            .map(|pos| PathGridPoint {
                                pos,
                                connection_count: 1,
                                enabled: true,
                                auto_generated: false,
                            })
                            .to_vec(),
                        adjacency: vec![vec![1], vec![0]],
                        inter_cell: vec![],
                        ref_links: vec![],
                    },
                ),
            ]),
            |cell| {
                if cell == child_cell {
                    Some(Space::World(child_world))
                } else if cell == interior {
                    Some(Space::Interior(interior))
                } else {
                    None
                }
            },
        );
        grid.connect(
            parent_gate,
            child_entry,
            DoorEdge {
                door: gate_door,
                to_door: gate_door + 1000,
                arrival: child_entry.pos,
                arrival_heading: 0.0,
                to: 0,
                door_at: Some(parent_gate.pos),
            },
        );
        grid.connect(
            child_goal,
            interior_goal,
            DoorEdge {
                door: shop_door,
                to_door: shop_door + 1000,
                arrival: interior_goal.pos,
                arrival_heading: 0.0,
                to: 0,
                door_at: Some(child_goal.pos),
            },
        );
        let nav = NavGraph::default();

        let mut hedr = Vec::with_capacity(12);
        hedr.extend_from_slice(&1.0f32.to_le_bytes());
        hedr.extend_from_slice(&0u32.to_le_bytes());
        hedr.extend_from_slice(&0x800u32.to_le_bytes());
        let mut body = Vec::with_capacity(18);
        body.extend_from_slice(b"HEDR");
        body.extend_from_slice(&(hedr.len() as u16).to_le_bytes());
        body.extend_from_slice(&hedr);
        let mut tes4_bytes = Vec::with_capacity(20 + body.len());
        tes4_bytes.extend_from_slice(b"TES4");
        tes4_bytes.extend_from_slice(&(body.len() as u32).to_le_bytes());
        tes4_bytes.extend_from_slice(&0u32.to_le_bytes());
        tes4_bytes.extend_from_slice(&0u32.to_le_bytes());
        tes4_bytes.extend_from_slice(&0u32.to_le_bytes());
        tes4_bytes.extend_from_slice(&body);
        let plugins = [fnv_esm::Plugin::parse(&tes4_bytes, "Synthetic.esm".into()).unwrap()];
        let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
        let schema_dir =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/oblivion");
        let schema = fnv_esm::Schema::load_dir(&schema_dir).unwrap();
        let functions: serde_json::Value =
            serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).unwrap();
        let _extender = nvf_play::script::ScriptState::over_plugins(&plugins);

        let build_game = |shop_lock: Option<u8>| {
            let mut forms = FormStore::default();
            let mut db = base(
                door_base,
                Some("Door"),
                BaseData::Door(Door {
                    automatic: false,
                    minimal_use: false,
                }),
            );
            db.sig = *b"DOOR";
            forms.sigs.insert(FormId(door_base), *b"DOOR");
            forms.bases.insert(FormId(door_base), db);

            let mut refs = RefTable::default();
            refs.world_parents
                .insert(FormId(child_world), FormId(parent_world));
            refs.refs
                .insert(FormId(gate_door), placed(gate_door, door_base, parent_cell));
            let mut shop = placed(shop_door, door_base, child_cell);
            shop.lock = shop_lock.map(|level| Lock {
                level,
                key: None,
                leveled: false,
            });
            refs.refs.insert(FormId(shop_door), shop);
            refs.refs.insert(
                FormId(child_marker_id),
                placed(child_marker_id, door_base, child_cell),
            );
            refs.refs.insert(
                FormId(parent_marker_id),
                placed(parent_marker_id, door_base, parent_cell),
            );

            let game_data = fnv_game::data::GameData::build(
                &lo,
                &schema,
                fnv_script::FunctionTable::builtin().unwrap(),
                &functions,
                &refs,
            );
            (forms, refs, game_data)
        };
        let make_map = |discovered: &[u32]| {
            let mut bw = BevyWorld::new();
            bw.init_resource::<DataState>();
            DataState::restore_discovered(&mut bw, discovered.iter().copied().collect());
            bw.remove_resource::<DataState>().unwrap()
        };
        let child_marker = |flags: u8| Marker {
            name: "ChildDistrict".into(),
            form: child_marker_id,
            world: child_world,
            pos: child_entry.pos,
            kind: 0,
            flags,
            radius: 0.0,
            reputation: None,
        };
        let parent_marker = Marker {
            name: "OuterGate".into(),
            form: parent_marker_id,
            world: parent_world,
            pos: parent_marker_pos,
            kind: 0,
            flags: 3,
            radius: 0.0,
            reputation: None,
        };
        let run = |shop_lock: Option<u8>,
                   here: Place,
                   world: u32,
                   goal: Place,
                   markers: &[Marker],
                   discovered: &[u32]| {
            let (forms, refs, game_data) = build_game(shop_lock);
            let game = fnv_game::Game::new(
                &game_data,
                SimWorld::new(&forms, &refs, Default::default()),
                Default::default(),
            );
            let mut params = PathParams {
                open_locked: true,
                ..Default::default()
            };
            filter_player_portals(&grid, &nav, &game, &game.world, here, goal, &mut params, true);
            let map = make_map(discovered);
            select_travel_landing(
                &grid,
                &nav,
                &game,
                &game.world,
                &refs,
                None,
                &map,
                markers,
                world,
                here,
                goal,
                &params,
                &[],
                None,
            )
        };

        // (a) Discovered child marker with short parent-gate distance is allowed.
        let picked = run(
            None,
            here_parent,
            parent_world,
            child_goal,
            std::slice::from_ref(&child_marker(3)),
            &[child_marker_id],
        )
        .expect("discovered child marker should bypass parent-gate savings heuristic");
        assert_eq!(picked.1, child_marker_id);
        assert_eq!(picked.2, parent_gate);

        // (b) Undiscovered child marker (flags = 1, not discovered) is rejected.
        assert!(run(
            None,
            here_parent,
            parent_world,
            child_goal,
            std::slice::from_ref(&child_marker(1)),
            &[],
        )
        .is_none());

        // (c) Parent-world marker saving < 15,000u stays rejected.
        assert!(run(
            None,
            here_parent,
            parent_world,
            child_goal,
            std::slice::from_ref(&parent_marker),
            &[parent_marker_id],
        )
        .is_none());

        // (d) Player already inside the child world 5,000u from goal stays rejected.
        assert!(run(
            None,
            here_inside,
            child_world,
            child_goal,
            std::slice::from_ref(&child_marker(3)),
            &[child_marker_id],
        )
        .is_none());
        {
            let (_forms, refs, _game_data) = build_game(None);
            let map = make_map(&[child_marker_id]);
            assert!(candidate_markers(
                std::slice::from_ref(&child_marker(3)),
                &map,
                &refs,
                parent_world,
                here_inside,
                parent_gate,
                Some(child_entry),
                &[],
                None,
                None,
            )
            .is_empty());
        }

        // (e) Discovered child marker whose route to an interior goal passes through
        //     a locked door is rejected (both key-only via select_travel_landing and
        //     pickable via choose_landing_with_game).
        assert!(run(
            Some(255),
            here_parent,
            parent_world,
            interior_goal,
            std::slice::from_ref(&child_marker(3)),
            &[child_marker_id],
        )
        .is_none());
        {
            let (forms, refs, game_data) = build_game(Some(40));
            let game = fnv_game::Game::new(
                &game_data,
                SimWorld::new(&forms, &refs, Default::default()),
                Default::default(),
            );
            let params = PathParams {
                open_locked: true,
                ..Default::default()
            };
            assert!(choose_landing_with_game(
                &grid,
                &nav,
                &game.world,
                Some(&game),
                here_parent,
                interior_goal,
                &params,
                Some(child_entry),
                super::distance(here_parent.pos, parent_gate.pos),
                vec![(0.0, child_marker_id, child_entry)],
            )
            .is_none());
        }
    }

    #[test]
    fn phase3a_v6_walk_lockpick_owns_menu_guards_modals_and_next_step() {
        use super::walk_lockpick_owns_menu;

        let lockpick_code = u32::from(nvf_play::lockpick::MENU_LOCKPICK);
        assert_eq!(lockpick_code, 1014);
        let door = 0x1234_u32;

        // Positive case: live lock strictly matches expected transit door, no modals.
        assert!(walk_lockpick_owns_menu(
            Some(lockpick_code),
            Some(door),
            Some(door),
            false,
            false,
            false,
            false,
            false,
        ));

        // Negative cases: missing expected transit door, mismatched live lock,
        // missing live lock, wrong menu code, None, box_waiting, overlay_active,
        // dialogue_open, next_step_is_pick_lock, already_tried.
        assert!(!walk_lockpick_owns_menu(
            Some(lockpick_code),
            Some(door),
            None,
            false,
            false,
            false,
            false,
            false,
        ));
        assert!(!walk_lockpick_owns_menu(
            Some(lockpick_code),
            Some(0x9999),
            Some(door),
            false,
            false,
            false,
            false,
            false,
        ));
        assert!(!walk_lockpick_owns_menu(
            Some(lockpick_code),
            None,
            Some(door),
            false,
            false,
            false,
            false,
            false,
        ));
        assert!(!walk_lockpick_owns_menu(
            Some(lockpick_code + 1),
            Some(door),
            Some(door),
            false,
            false,
            false,
            false,
            false,
        ));
        assert!(!walk_lockpick_owns_menu(
            None,
            Some(door),
            Some(door),
            false,
            false,
            false,
            false,
            false,
        ));
        assert!(!walk_lockpick_owns_menu(
            Some(lockpick_code),
            Some(door),
            Some(door),
            true,
            false,
            false,
            false,
            false,
        ));
        assert!(!walk_lockpick_owns_menu(
            Some(lockpick_code),
            Some(door),
            Some(door),
            false,
            true,
            false,
            false,
            false,
        ));
        assert!(!walk_lockpick_owns_menu(
            Some(lockpick_code),
            Some(door),
            Some(door),
            false,
            false,
            true,
            false,
            false,
        ));
        assert!(!walk_lockpick_owns_menu(
            Some(lockpick_code),
            Some(door),
            Some(door),
            false,
            false,
            false,
            true,
            false,
        ));
        assert!(!walk_lockpick_owns_menu(
            Some(lockpick_code),
            Some(door),
            Some(door),
            false,
            false,
            false,
            false,
            true,
        ));
    }

    #[test]
    fn phase3a_v6_walk_lockpick_step_lifecycle_closes_cleanly_and_supports_second_door() {
        use super::{walk_lockpick_step, WalkLockpickAction};

        let lockpick_code = u32::from(nvf_play::lockpick::MENU_LOCKPICK);
        let door1 = 0x1001_u32;
        let door2 = 0x2002_u32;
        let foreign = 0x9999_u32;
        let opened1 = 1.0f32.to_bits();
        let opened2 = 2.0f32.to_bits();
        let opened_foreign = 3.0f32.to_bits();

        // Unrelated live container lock (expected_transit_door = None or mismatched) -> None.
        assert_eq!(
            walk_lockpick_step(
                None,
                Some(lockpick_code),
                Some((foreign, opened_foreign)),
                None,
                false,
                false,
                false,
                false,
                false,
            ),
            WalkLockpickAction::None,
        );
        assert_eq!(
            walk_lockpick_step(
                None,
                Some(lockpick_code),
                Some((foreign, opened_foreign)),
                Some(door1),
                false,
                false,
                false,
                false,
                false,
            ),
            WalkLockpickAction::None,
        );

        // Matching transit door 0x1001 -> Acquire.
        assert_eq!(
            walk_lockpick_step(
                None,
                Some(lockpick_code),
                Some((door1, opened1)),
                Some(door1),
                false,
                false,
                false,
                false,
                false,
            ),
            WalkLockpickAction::Acquire {
                door: door1,
                opened_bits: opened1,
            },
        );

        // While open -> Poll.
        assert_eq!(
            walk_lockpick_step(
                Some((door1, opened1)),
                Some(lockpick_code),
                Some((door1, opened1)),
                Some(door1),
                false,
                false,
                false,
                false,
                false,
            ),
            WalkLockpickAction::Poll {
                door: door1,
                opened_bits: opened1,
            },
        );

        // Interrupted by box_waiting / overlay_active / dialogue_open -> PausedModal.
        for (box_waiting, overlay_active, dialogue_open) in
            [(true, false, false), (false, true, false), (false, false, true)]
        {
            assert_eq!(
                walk_lockpick_step(
                    Some((door1, opened1)),
                    Some(lockpick_code),
                    Some((door1, opened1)),
                    Some(door1),
                    box_waiting,
                    overlay_active,
                    dialogue_open,
                    false,
                    false,
                ),
                WalkLockpickAction::PausedModal,
            );
        }

        // After screen closes (live_lock = None, active_menu = None), keep polling
        // active_session so drive_menu delivers its terminal outcome for cleanup.
        assert_eq!(
            walk_lockpick_step(
                Some((door1, opened1)),
                None,
                None,
                Some(door1),
                false,
                false,
                false,
                false,
                true,
            ),
            WalkLockpickAction::Poll {
                door: door1,
                opened_bits: opened1,
            },
        );

        // Foreign session change while active -> still Poll active_session so drive_menu
        // detects the session change and finalizes cleanly.
        assert_eq!(
            walk_lockpick_step(
                Some((door1, opened1)),
                Some(lockpick_code),
                Some((foreign, opened_foreign)),
                Some(door1),
                false,
                false,
                false,
                false,
                false,
            ),
            WalkLockpickAction::Poll {
                door: door1,
                opened_bits: opened1,
            },
        );

        // After cleanup clears active_session = None, door1 with already_tried = true -> None,
        // while a second transit door 0x2002 in the same Walk -> Acquire.
        assert_eq!(
            walk_lockpick_step(
                None,
                Some(lockpick_code),
                Some((door1, opened1)),
                Some(door1),
                false,
                false,
                false,
                false,
                true,
            ),
            WalkLockpickAction::None,
        );
        assert_eq!(
            walk_lockpick_step(
                None,
                Some(lockpick_code),
                Some((door2, opened2)),
                Some(door2),
                false,
                false,
                false,
                false,
                false,
            ),
            WalkLockpickAction::Acquire {
                door: door2,
                opened_bits: opened2,
            },
        );
    }

    #[test]
    fn phase3a_v6_walk_lockpick_deferred_poll_rejects_replacement_during_waiting_for_lock() {
        use super::{walk_lockpick_deferred_poll_allowed, MenuProgress};

        let door = 0x1001_u32;
        let foreign = 0x9999_u32;
        let b1 = 1.0_f32.to_bits();
        let b2 = 2.0_f32.to_bits();

        // Ready: only exact matching (door, opened_bits) is allowed.
        assert!(walk_lockpick_deferred_poll_allowed(
            &MenuProgress::Ready,
            door,
            b1,
            Some((door, b1)),
        ));
        assert!(!walk_lockpick_deferred_poll_allowed(
            &MenuProgress::Ready,
            door,
            b1,
            None,
        ));
        assert!(!walk_lockpick_deferred_poll_allowed(
            &MenuProgress::Ready,
            door,
            b1,
            Some((foreign, b1)),
        ));
        assert!(!walk_lockpick_deferred_poll_allowed(
            &MenuProgress::Ready,
            door,
            b1,
            Some((door, b2)),
        ));

        // WaitingForLock: reject foreign replacement, new opened_bits, or cleared lock.
        let waiting = MenuProgress::WaitingForLock(1.0);
        assert!(walk_lockpick_deferred_poll_allowed(
            &waiting,
            door,
            b1,
            Some((door, b1)),
        ));
        assert!(!walk_lockpick_deferred_poll_allowed(
            &waiting,
            door,
            b1,
            Some((foreign, b1)),
        ));
        assert!(!walk_lockpick_deferred_poll_allowed(
            &waiting,
            door,
            b1,
            Some((door, b2)),
        ));
        assert!(!walk_lockpick_deferred_poll_allowed(
            &waiting, door, b1, None,
        ));

        // Picking matching owned session: keep polling on closure (None) and foreign swap
        // so drive_menu delivers its terminal outcome or session-changed error.
        let picking_owned = MenuProgress::Picking {
            reference: FormId(door),
            opened: 1.0,
            started: 1.0,
            pushes: 0,
            snapped: false,
            outcome: None,
        };
        assert!(walk_lockpick_deferred_poll_allowed(
            &picking_owned,
            door,
            b1,
            None,
        ));
        assert!(walk_lockpick_deferred_poll_allowed(
            &picking_owned,
            door,
            b1,
            Some((foreign, b2)),
        ));

        // Mismatched Picking session is rejected.
        let picking_foreign = MenuProgress::Picking {
            reference: FormId(foreign),
            opened: 1.0,
            started: 1.0,
            pushes: 0,
            snapped: false,
            outcome: None,
        };
        assert!(!walk_lockpick_deferred_poll_allowed(
            &picking_foreign,
            door,
            b1,
            Some((door, b1)),
        ));
    }

    #[test]
    fn phase3a_v6_walk_lockpick_cancellation_blocks_same_door_replacement_reacquisition() {
        use super::{
            walk_lockpick_begin_session, walk_lockpick_cancel_ownership,
            walk_lockpick_deferred_poll_allowed, walk_lockpick_step, MenuProgress,
            WalkLockpickAction,
        };

        let lockpick_code = u32::from(nvf_play::lockpick::MENU_LOCKPICK);
        let door_d = 0x1001_u32;
        let bits_a = 1.0_f32.to_bits();
        let bits_b = 2.0_f32.to_bits();
        assert_ne!(bits_a, bits_b);

        let mut session: Option<(u32, u32)> = None;
        let mut pending_transit_door: Option<u32> = Some(door_d);

        // Frame 1: acquire initial session (door_d, bits_a); begin_session consumes pending door.
        assert_eq!(
            walk_lockpick_step(
                session,
                Some(lockpick_code),
                Some((door_d, bits_a)),
                pending_transit_door,
                false,
                false,
                false,
                false,
                false,
            ),
            WalkLockpickAction::Acquire {
                door: door_d,
                opened_bits: bits_a,
            },
        );
        walk_lockpick_begin_session(&mut session, &mut pending_transit_door, door_d, bits_a);
        assert_eq!(session, Some((door_d, bits_a)));
        assert_eq!(pending_transit_door, None);

        // Frame 2: WaitingForLock sees replacement (door_d, bits_b) -> deferred poll refused, cancel.
        assert!(!walk_lockpick_deferred_poll_allowed(
            &MenuProgress::WaitingForLock(1.0),
            door_d,
            bits_a,
            Some((door_d, bits_b)),
        ));
        walk_lockpick_cancel_ownership(&mut session, &mut pending_transit_door);
        assert_eq!(session, None);
        assert_eq!(pending_transit_door, None);

        // Frame 3: same door replacement (door_d, bits_b) still open with already_tried = false
        // MUST NOT reacquire because pending_transit_door was cleared.
        assert_eq!(
            walk_lockpick_step(
                session,
                Some(lockpick_code),
                Some((door_d, bits_b)),
                pending_transit_door,
                false,
                false,
                false,
                false,
                false,
            ),
            WalkLockpickAction::None,
        );

        // Frame 4: only after a fresh transit-door activation sets pending_transit_door again
        // can (door_d, bits_b) be acquired.
        pending_transit_door = Some(door_d);
        assert_eq!(
            walk_lockpick_step(
                session,
                Some(lockpick_code),
                Some((door_d, bits_b)),
                pending_transit_door,
                false,
                false,
                false,
                false,
                false,
            ),
            WalkLockpickAction::Acquire {
                door: door_d,
                opened_bits: bits_b,
            },
        );
    }
}

#[cfg(test)]
mod t116_tests;

/// Pilot time spent defending does not belong to the interrupted walk.
/// Keep the cumulative offset across opponents, including the position trail.
#[derive(Default)]
pub struct DefenseClock {
    excluded: f64,
    approach: f64,
    attack: f64,
    initial_health: Option<f64>,
}

impl DefenseClock {
    pub fn begin(&mut self, health: Option<f64>) {
        self.approach = 0.;
        self.attack = 0.;
        self.initial_health = health;
    }

    pub fn interrupt(&mut self, dt: f64, approaching: bool, trigger: bool) {
        self.excluded += dt;
        if approaching {
            self.approach += dt;
        }
        if trigger {
            self.attack += dt;
        }
    }

    pub fn active_time(&self, now: f64) -> f64 {
        now - self.excluded
    }

    pub fn report(&self, health: Option<f64>) -> String {
        let change = self
            .initial_health
            .zip(health)
            .map_or_else(|| "unknown".to_owned(), |(a, b)| format!("{:.1}", a - b));
        format!(
            "approaching {:.1}s, attack input {:.1}s, net target health loss {change}",
            self.approach, self.attack
        )
    }
}

#[cfg(test)]
mod t145b_tests;

/// A modal may consume an interaction, but cannot count as physical progress.
/// Bound the whole interruption even if the top menu or lock changes.
#[derive(Default)]
pub struct WalkMenuHold(Option<f64>);

#[derive(Debug, PartialEq, Eq)]
pub enum WalkMenuAction {
    Proceed,
    Yield,
    Blocked,
}

impl WalkMenuHold {
    pub fn poll(&mut self, held: bool, now: f64, limit: f64) -> WalkMenuAction {
        if !held {
            self.0 = None;
            WalkMenuAction::Proceed
        } else if now - *self.0.get_or_insert(now) >= limit {
            WalkMenuAction::Blocked
        } else {
            WalkMenuAction::Yield
        }
    }
}


/// A small change of viewpoint for a missed object, never a reach grant.
/// Only propose a supported corridor in the same compartment, with a visible
/// surface from the prospective eye. The live picker still decides after motion.
pub fn object_view_step(
    phys: &mut nvf_play::phys::PhysState,
    grid: &fnv_nav::pathgrid::PathGrids,
    here: Place,
    target: FormId,
    eye: [f32; 3],
    cross: Option<&nvf_play::control::Crosshair>,
) -> Option<[f32; 3]> {
    nvf_play::activate::aim::retry_stance(phys, target.0, eye, cross, |scene, at| {
        object_view_clear(scene, grid, here, at)
    })
}

pub fn object_view_clear(
    phys: &mut nvf_play::phys::PhysState,
    grid: &fnv_nav::pathgrid::PathGrids,
    here: Place,
    at: [f32; 3],
) -> bool {
    let dest = Place { pos: at, ..here };
    if !phys.ready_at(here.pos)
        || !phys.ready_at(at)
        || !grid.segment_respects_subspaces_places(here, dest)
    {
        return false;
    }
    if phys.player.as_ref().is_some_and(|c| c.swimming) {
        crate::navmesh::swim_arrival(phys, grid, here, dest, 64.) == Some(true)
    } else {
        safe_walk(phys, here.pos, at)
    }
}

#[cfg(test)]
#[path = "pilot/t151g_tests.rs"]
mod t151g_tests;
