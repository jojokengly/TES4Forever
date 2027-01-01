//! Native Oblivion Radiant AI Bevy host adapter (`nvforever` world/actor bridge).
//!
//! Pure AI state, PGRD routing, schedule evaluation, and unit tests live in `nvf_oblivion::ai`.

use crate::attack_anims::{Move as AttackMove, PlayAttack};
use crate::limbs::ActorRig;
use crate::locomotion::Locomotion;
use crate::sky::SkyState;
use crate::world::WorldData;
use bevy::prelude::*;
use fnv_game::oblivion_systems::OblivionPackageType;
use fnv_sim::FormId;
use fnv_world::pathgrid::PathGrid;
use nvf_play::combat::{ActorHit, ActorStrike, ForcedHitReaction};
use nvf_play::phys::PhysState;
use nvf_play::player::{Controls as PlayerControls, Player};
use nvf_play::script::ScriptState;
use nvf_play::sim::SimState;
use nvf_play::{space, Location};
use std::collections::BTreeMap;

pub use nvf_oblivion::ai::*;

/// Bevy plugin installing the Oblivion-gated AI update system.
pub struct OblivionAiPlugin;

impl Plugin for OblivionAiPlugin {
    fn build(&self, app: &mut App) {
        use nvf_play::PlaySet;
        nvf_play::save::add_save_hook(app, gravity::SAVE);
        nvf_play::save::add_reset_hook(app, |w| w.insert_resource(gravity::Gravity::default()));
        app.init_resource::<gravity::Gravity>().add_systems(Update, (
            begin_gravity.after(PlaySet::Input).before(PlaySet::Physics),
            publish_gravity.after(PlaySet::Physics).before(PlaySet::Activation),
        ).run_if(resource_exists::<nvf_play::falls::Falls>).run_if(resource_exists::<SimState>)
          .run_if(resource_exists::<PhysState>).run_if(resource_exists::<ScriptState>)
          .run_if(nvf_assets::data::oblivion_game));
        app.init_resource::<OblivionAiSystemState>().add_systems(
            Update,
            tick_oblivion_ai
                // Standalone viewer/screenshot runs have no play message queues or state.
                .run_if(resource_exists::<State<nvf_play::PlayState>>)
                .run_if(nvf_oblivion::world_unheld)
                .after(crate::residents::drive)
                .before(crate::locomotion::drive),
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn begin_gravity(
    mut gravity: ResMut<gravity::Gravity>, state: Res<OblivionAiSystemState>,
    mut p: ResMut<PhysState>, mut falls: ResMut<nvf_play::falls::Falls>,
    mut sim: ResMut<SimState>, mut script: ResMut<ScriptState>, actors: Query<&ActorRig>,
    blocks: Option<Res<nvf_play::blocking::ActorBlocks>>,
) {
    let mounted = nvf_oblivion::riding::mounted(Some(&script));
    let Some(rt) = script.rt.as_mut() else { return };
    let drawn = actors.iter().filter(|r| mounted != Some(FormId(r.reference))
        && !blocks.as_ref().is_some_and(|b| b.carried.contains(&r.reference)))
        .map(|r| FormId(r.reference)).collect();
    nvf_play::script::with_world(rt, &mut sim, |rt| {
        gravity.prepare(&rt.game, &state, &drawn, &mut p, &mut falls);
    });
}

fn publish_gravity(
    mut gravity: ResMut<gravity::Gravity>, mut state: ResMut<OblivionAiSystemState>,
    mut p: ResMut<PhysState>, mut falls: ResMut<nvf_play::falls::Falls>, mut sim: ResMut<SimState>,
) {
    gravity.publish(&mut p, &mut falls, &mut sim, &mut state);
}

/// Synchronizes a single NPC's authoritative package metadata from `Game::extra`,
/// applying [`sync_reported_goal_met`] strictly AFTER [`apply_authoritative_game_sync`]
/// so rehydration or cold restore of an already-met package never replays completion
/// effects (`H5`).
fn reconcile_npc_package_from_game(
    rt: &nvf_play::script::Runtime,
    sim_ref: Option<&SimState>,
    fid: FormId,
    entry: &mut OblivionNpcAiState,
    only_if_changed: bool,
) {
    if let Some(extra) = rt.game.extra.get(&fid) {
        if let Some(pid) = extra.current_package {
            if !only_if_changed
                || entry.authoritative_package_id != Some(pid)
                || matches!(
                    entry.current_package,
                    Some(OblivionPackageType::UseItemAt | OblivionPackageType::Find)
                )
            {
                if let Some(def) = rt.game.package_def(&pid) {
                    let mapped = map_package_type(def.ty);
                    entry.follow_radius = follow_radius(def);
                    entry.package_flags = def.flags;
                    entry.allow_falls = def.flags & fnv_game::package::flags::ALLOW_FALLS != 0;
                    let resolved =
                        resolve_package_target(rt, sim_ref, fid, entry.cell_id, entry.pos, def);
                    apply_authoritative_game_sync(
                        entry,
                        Some(pid),
                        mapped,
                        resolved.target_ref,
                        resolved.cell,
                        resolved.pos,
                        None,
                    );
                    entry.package_approach_pos = resolved.approach_pos;
                } else if entry.has_authored_packages {
                    entry.package_flags = 0;
                    entry.allow_falls = false;
                    // Package FormID is no longer resolvable in `Game`; clear stale escort/package state.
                    apply_authoritative_game_sync(entry, None, None, None, None, None, None);
                }
            }
            sync_reported_goal_met(entry, entry.authoritative_package_id, extra.package_goal_met);
        } else if entry.has_authored_packages {
            entry.package_flags = 0;
            entry.allow_falls = false;
            apply_authoritative_game_sync(entry, None, None, None, None, None, None);
        }
    } else if entry.has_authored_packages {
        entry.package_flags = 0;
        entry.allow_falls = false;
        apply_authoritative_game_sync(entry, None, None, None, None, None, None);
    }
}

fn resolve_player_cell_id(
    location: Option<&Location>,
    player: Option<&Player>,
    world: Option<&WorldData>,
) -> u32 {
    let Some(loc) = location else {
        return 0;
    };
    if let Some(interior) = loc.interior {
        return interior;
    }
    let Some(p) = player else {
        return loc.world;
    };
    let grid = fnv_world::cell_of(p.feet[0], p.feet[1]);
    world
        .and_then(|w| w.index.worldspaces.get(&loc.world))
        .and_then(|ws| ws.grid.get(&grid).copied())
        .unwrap_or(loc.world)
}

fn lookup_ref_cell_pos(
    rt: &nvf_play::script::Runtime,
    sim: Option<&SimState>,
    r: FormId,
) -> Option<(Option<u32>, [f32; 3])> {
    if let Some(st) = sim.and_then(|s| s.world.peek(r)) {
        return Some((st.cell.map(|c| c.0), st.pos));
    }
    if let Some(st) = rt.game.world.peek(r) {
        return Some((st.cell.map(|c| c.0), st.pos));
    }
    // A target that has never moved can still have a plugin placement.
    sim.and_then(|s| s.refs.get(r))
        .map(|p| (p.cell.map(|c| c.0), p.pos))
}

struct ResolvedPackageTarget {
    target_ref: Option<FormId>,
    cell: Option<u32>,
    pos: Option<[f32; 3]>,
    approach_pos: Option<[f32; 3]>,
}

fn resolve_package_target(
    rt: &nvf_play::script::Runtime,
    sim: Option<&SimState>,
    actor_id: FormId,
    actor_cell: u32,
    actor_pos: [f32; 3],
    def: &fnv_game::package::PackageDef,
) -> ResolvedPackageTarget {
    use fnv_game::package::LocationKind;
    let world = sim.map_or(&rt.game.world, |s| &s.world);
    let target_ref = rt.game.package_interaction_target_in(world, actor_id, def).or_else(|| {
        nvf_oblivion::ai::resolve_tes4_find_actor_target(
            &rt.game, world, actor_id, actor_cell, actor_pos, def,
        )
    });
    let (loc_ref, loc_cell, loc_pos_override) = match def.location.as_ref().map(|l| l.kind) {
        Some(LocationKind::NearReference(Some(r))) => (Some(r), None, None),
        Some(LocationKind::InCell(Some(c))) => (None, Some(c.0), None),
        Some(LocationKind::NearCurrent) => (None, Some(actor_cell), Some(actor_pos)),
        Some(LocationKind::NearEditor) => {
            if let Some(p) = sim.and_then(|s| s.refs.get(actor_id)) {
                (None, p.cell.map(|c| c.0), Some(p.pos))
            } else {
                (None, Some(actor_cell), Some(actor_pos))
            }
        }
        _ => (None, None, None),
    };
    let (chosen_ref, dest_ref, approach_ref) =
        nvf_oblivion::ai::classify_package_refs(def.ty, follow_radius(def), target_ref, loc_ref);
    let looked_up = dest_ref.and_then(|r| lookup_ref_cell_pos(rt, sim, r));
    let (resolved_cell, resolved_pos) = match looked_up {
        Some((cell, pos)) => (cell.or(loc_cell), Some(pos)),
        None => (loc_cell, loc_pos_override),
    };
    let approach_pos = approach_ref
        .and_then(|r| lookup_ref_cell_pos(rt, sim, r))
        .filter(|(c, _)| c.is_none() || resolved_cell.is_none() || *c == resolved_cell)
        .map(|(_, pos)| pos);
    ResolvedPackageTarget {
        target_ref: chosen_ref,
        cell: resolved_cell,
        pos: resolved_pos,
        approach_pos,
    }
}

fn actor_equipped_weapon(sim: &SimState, id: FormId) -> Option<FormId> {
    sim.world.equipment(id).and_then(|eq| {
        eq.iter()
            .copied()
            .find(|&item| sim.forms.item(item).is_some_and(|i| i.kind == fnv_sim::forms::ItemKind::Weapon))
    })
}

/// Clears lethal player-combat targeting from any non-resisting guard while the player
/// carries a bounty, ensuring `GuardArrest` runs before any lethal melee swing.
pub(crate) fn suppress_non_resisting_guard_combat(state: &mut OblivionAiSystemState) {
    if state.player_bounty <= 0 {
        return;
    }
    let suppressed: Vec<FormId> = state
        .npcs
        .iter()
        .filter(|(&id, npc)| {
            nvf_oblivion::oblivion_combat::should_suppress_guard_lethal_melee(
                true,
                npc.is_guard,
                state.player_bounty,
                state.resisting_guards.contains(&id),
            )
        })
        .map(|(&id, _)| id)
        .collect();
    for id in suppressed {
        state.awareness_player_combat.remove(&id);
        if let Some(npc) = state.npcs.get_mut(&id) {
            npc.combat_target_player = false;
            npc.attack_windup_active = false;
            npc.attack_windup_remaining = 0.0;
            npc.burst_swings_left = 0;
        }
    }
}

/// Tracks integer game-hour transitions (`0..=23`) so scheduled AI packages (such as
/// `Sleep` packages starting at `00:00`/`01:00`) are re-evaluated immediately when the
/// clock crosses an hour boundary or jumps via Wait/console.
pub(crate) fn should_reevaluate_packages_for_hour(
    last_eval_hour: &mut Option<i32>,
    current_hour: f64,
) -> bool {
    if !current_hour.is_finite() {
        return false;
    }
    let hour = current_hour.rem_euclid(24.0).floor() as i32;
    if *last_eval_hour != Some(hour) {
        *last_eval_hour = Some(hour);
        true
    } else {
        false
    }
}

/// Equips the highest-value weapon present in a humanoid actor's inventory when entering
/// combat unarmed (generic fallback after bound-gear conjuration).
fn equip_best_inventory_weapon_for_combat(sim: &mut SimState, actor: FormId) -> Option<FormId> {
    if actor_equipped_weapon(sim, actor).is_some() {
        return None;
    }
    let best = sim.world.peek(actor).and_then(|st| {
        let inv = st.inventory.as_ref()?;
        inv.iter()
            .filter(|&(_, count)| count > 0)
            .filter_map(|(item, _)| {
                let info = sim.forms.item(item)?;
                (info.kind == fnv_sim::forms::ItemKind::Weapon).then_some((item, info.value))
            })
            .max_by(|a, b| a.1.cmp(&b.1).then_with(|| b.0.cmp(&a.0)))
            .map(|(item, _)| item)
    })?;
    sim.world.equip(actor, best).ok().map(|_| best)
}

/// Finds a sensible entrance coordinate for a guard summoned to an interior crime scene:
/// prefers an exterior-exit load door (`XTEL`) inside `interior_cell`, falling back to a
/// nearby enabled PGRD node ~280 units away from the player.
fn find_interior_guard_spawn_pos(
    world_data: Option<&WorldData>,
    state: &OblivionAiSystemState,
    interior_cell: u32,
) -> [f32; 3] {
    if let Some(wd) = world_data {
        if let Some(cell) = wd.index.cells.get(&interior_cell) {
            for &ref_id in &cell.refs {
                if let Some(p) = wd.index.placement(wd.lo, wd.schema, ref_id) {
                    if p.teleport {
                        return p.position;
                    }
                }
            }
        }
    }
    if let Some(grid) = state.pathgrids.get(&interior_cell) {
        if let Some(pt) = grid
            .points
            .iter()
            .filter(|p| p.enabled)
            .max_by(|a, b| {
                let da = (a.pos[0] - state.player_pos[0]).hypot(a.pos[1] - state.player_pos[1]);
                let db = (b.pos[0] - state.player_pos[0]).hypot(b.pos[1] - state.player_pos[1]);
                let sa = (da - 320.0).abs();
                let sb = (db - 320.0).abs();
                sb.total_cmp(&sa)
            })
        {
            return pt.pos;
        }
    }
    [state.player_pos[0] + 220.0, state.player_pos[1], state.player_pos[2]]
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn tick_oblivion_ai(
    frame: Option<Res<bevy::diagnostic::FrameCount>>,
    time: Res<Time>,
    play_gate: (Option<Res<State<nvf_play::PlayState>>>, Option<Res<nvf_play::pause::Paused>>),
    mut state: ResMut<OblivionAiSystemState>,
    gravity: Res<gravity::Gravity>,
    world_ctx: (
        Option<Res<WorldData>>,
        Option<Res<crate::world::Streamer>>,
        Option<Res<SkyState>>,
        Option<Res<Player>>,
        Option<Res<PlayerControls>>,
        Option<Res<Location>>,
        Option<Res<nvf_oblivion::oblivion_magic::OblivionMagicRuntime>>,
        Option<Res<nvf_oblivion::oblivion_gmsts::OblivionGmsts>>,
        Option<ResMut<crate::nav::NavState>>,
        Option<Res<nvf_play::combat::Combat>>,
    ),
    mut phys: Option<ResMut<PhysState>>,
    mut script: Option<ResMut<ScriptState>>,
    mut sim: Option<ResMut<SimState>>,
    mut residents: Option<ResMut<crate::residents::Residents>>,
    io: (
        MessageReader<ActorHit>,
        MessageReader<ForcedHitReaction>,
        MessageWriter<PlayAttack>,
        MessageWriter<ActorStrike>,
        Option<MessageWriter<nvf_oblivion::oblivion_menu::live_submenus::OpenOblivionSubmenu>>,
    ),
    mut actors: Query<(&ActorRig, &GlobalTransform, &ChildOf, &mut Transform, &mut Locomotion)>,
    globals: Query<&GlobalTransform>,
    mut locals: Local<(
        BTreeMap<FormId, OblivionCombatDisposition>,
        nvf_oblivion::ai::DestroyedPackageRefusals,
        Option<u64>,
        Option<(u64, u64)>,
        BTreeMap<FormId, (Option<FormId>, [f32; 3], f32, f32)>,
        Option<i32>,
    )>,
) {
    let (
        ref mut last_dispositions,
        ref mut destroyed_refusals,
        ref mut last_session_epoch,
        ref mut lock_stamp,
        ref mut stall_trace,
        ref mut last_package_eval_hour,
    ) = *locals;
    let (play_state, paused) = play_gate;
    let (world_data, streamer, sky, player, player_controls, location, magic_rt, gmsts, mut nav_state, combat) = world_ctx;
    let (mut actor_hits, mut forced_reactions, mut play_attacks, mut actor_strikes, mut open_submenu) = io;
    if !nvf_assets::data::oblivion_game() {
        return;
    }
    if play_state.as_deref().is_some_and(|s| *s.get() != nvf_play::PlayState::Playing)
        || paused.as_deref().is_some_and(|p| p.0)
    {
        return;
    }
    let dt = time.delta_secs();

    // 1. Lazily load all TES4 PGRD pathgrids and FACT reactions once from WorldData.
    if !state.world_initialized {
        if let Some(p) = phys.as_deref_mut() {
            p.world.oblivion_materials = true;
        }
        if let Some(wd) = world_data.as_deref() {
            state.pathgrids.replace_all(PathGrid::from_load_order(wd.lo));
            state.subspaces =
                fnv_nav::pathgrid::PathGrids::load_subspaces(wd.lo, wd.schema, wd.index)
                    .into_iter()
                    .collect();
            state.faction_reactions = winning_faction_reactions(wd.lo);
            state.world_initialized = true;
            crate::__nvf_fast_log_info!(
                "oblivion_ai: initialized {} PGRD pathgrids, {} SBSP spaces, and {} FACT reactions",
                state.pathgrids.len(),
                state.subspaces.len(),
                state.faction_reactions.len()
            );
        }
    }

    // 2. Sync live clock (hour + authoritative calendar day for daily package rollover `P2-A2`),
    //    player pose/cell, bounty, and scripted linked-pathpoint toggles.
    if let Some(cal) = sim.as_deref().and_then(|s| s.world.calendar().ok()) {
        if cal.hour.is_finite() {
            state.clock.hour = f64::from(cal.hour);
        }
        state.clock.today.month = (cal.month as u8).min(11);
        state.clock.today.day = (cal.day as u8).max(1);
        if cal.days_passed.is_finite() {
            let day_index = cal.days_passed.floor() as i64;
            state.clock.today.day_of_week = day_index.rem_euclid(7) as u8;
            state.clock.yesterday.day_of_week = (day_index - 1).rem_euclid(7) as u8;
            state.clock.yesterday.month = state.clock.today.month;
            state.clock.yesterday.day = state.clock.today.day.saturating_sub(1).max(1);
            if state.sync_calendar_day(day_index) {
                if let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) {
                    rt.game.oblivion_scripts.completed_daily_packages.clear();
                }
            }
        }
    } else if let Some(s) = sky.as_deref() {
        if s.hour.is_finite() {
            state.clock.hour = f64::from(s.hour);
        }
    }
    if let Some(p) = player.as_deref() {
        state.player_pos = p.feet;
    }
    state.player_sneaking = player_controls.as_deref().is_some_and(|c| c.sneaking);
    state.player_cell_id =
        resolve_player_cell_id(location.as_deref(), player.as_deref(), world_data.as_deref());
    state.player_in_exterior = location.as_deref().is_some_and(|l| l.interior.is_none());
    state.loaded_exterior_cells.clear();
    if let Some(loc) = location.as_deref().filter(|l| l.interior.is_none()) {
        state.loaded_exterior_cells.insert(loc.world);
        if let (Some(wd), Some(st)) = (world_data.as_deref(), streamer.as_deref()) {
            if let Some(ws) = wd.index.worldspaces.get(&loc.world) {
                if let Some(pc) = ws.persistent_cell {
                    state.loaded_exterior_cells.insert(pc);
                }
                for grid in st.loaded.keys() {
                    if let Some(&cid) = ws.grid.get(grid) {
                        state.loaded_exterior_cells.insert(cid);
                    }
                }
            }
        }
    }
    let active_space = location
        .as_deref()
        .map(|l| l.interior.map_or(fnv_nav::Space::World(l.world), fnv_nav::Space::Interior))
        .unwrap_or(fnv_nav::Space::Interior(state.player_cell_id));
    state.player_space = location
        .as_deref()
        .map(|l| l.interior.map_or(fnv_nav::Space::World(l.world), fnv_nav::Space::Interior))
        .or_else(|| {
            world_data
                .as_deref()
                .and_then(|wd| crate::nav::space_of_cell(wd, state.player_cell_id))
        });
    state.auto_door_activate_distance = gmsts.as_deref().map(|g| {
        g.float_or(
            "fAutoDoorActivateDistance",
            DEFAULT_AUTO_DOOR_ACTIVATE_DISTANCE,
        )
    });

    // Propagate accepted standing-NPC physics pushes (including deltas <= 128u) once into
    // authoritative AI pose BEFORE external pose sync so pushed NPCs never snap back!
    let mut pushed_actors = std::collections::BTreeSet::new();
    if let Some(res) = residents.as_deref_mut() {
        for (fid, pos) in res.take_oblivion_pushes() {
            if nvf_oblivion::ai::apply_accepted_push(&mut state, fid, pos) {
                pushed_actors.insert(fid);
            }
        }
    }

    // Sync equipped-weapon state before recoil and AI stepping so the very first wind-up
    // and recoil after an equip/unequip transition reflect current live equipment.
    sync_npc_equipped_weapons(&mut state, |id| {
        sim.as_deref().is_some_and(|s| actor_equipped_weapon(s, id).is_some())
    });

    // Provoke NPCs/creatures struck by the player and alert nearby same-faction allies.
    for ev in forced_reactions.read() {
        let _ = state.apply_npc_recoil(FormId(ev.form_id), ev.by);
    }
    for hit in actor_hits.read() {
        if hit.by == Some(FormId::PLAYER_REF) {
            let victim_id = FormId(hit.form_id);
            let mut ally_factions: Vec<FormId> = Vec::new();
            let mut victim_cell = state.player_cell_id;
            let mut victim_space = state.player_space;
            let mut victim_pos = state.player_pos;
            let mut victim_was_guard = false;
            if let Some(victim) = state.npcs.get_mut(&victim_id) {
                victim.provoked = true;
                victim.combat_target_player = true;
                victim_was_guard = victim.is_guard;
                victim_cell = victim.cell_id;
                victim_space = victim.space;
                victim_pos = victim.pos;
                ally_factions = victim.factions.iter().map(|&(f, _)| f).collect();
            }
            if victim_was_guard {
                state.resisting_guards.insert(victim_id);
                if let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) {
                    rt.game.oblivion_scripts.hostile_guards.insert(victim_id);
                }
            }
            if !ally_factions.is_empty() {
                let candidate_ids: Vec<(FormId, [f32; 3])> = state
                    .npcs
                    .values()
                    .filter(|npc| {
                        npc.form_id != victim_id
                            && same_nav_space(npc.space, npc.cell_id, victim_space, victim_cell)
                            && !npc.is_dead
                            && !npc.provoked
                            && npc.factions.iter().any(|(f, _)| ally_factions.contains(f))
                            && (npc.pos[0] - victim_pos[0]).hypot(npc.pos[1] - victim_pos[1]) <= 900.0
                    })
                    .map(|npc| (npc.form_id, npc.pos))
                    .collect();
                // Require unobstructed line of sight when physics is loaded so enemies
                // behind solid dungeon walls or closed doors do not omni-aggro (`B127`).
                for (ally_id, ally_pos) in candidate_ids {
                    if ally_has_clear_assist_los(phys.as_deref_mut(), victim_pos, ally_pos) {
                        let mut ally_is_guard = false;
                        if let Some(ally) = state.npcs.get_mut(&ally_id) {
                            ally.provoked = true;
                            ally_is_guard = ally.is_guard;
                        }
                        if victim_was_guard && ally_is_guard {
                            state.resisting_guards.insert(ally_id);
                            if let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) {
                                rt.game.oblivion_scripts.hostile_guards.insert(ally_id);
                            }
                        }
                    }
                }
            }
        }
    }

    state.player_controls_disabled = false;
    if let (Some(rt), Some(sim_mut)) = (
        script.as_deref_mut().and_then(|s| s.rt.as_mut()),
        sim.as_deref_mut(),
    ) {
        let changed = nvf_play::script::with_world(rt, sim_mut, |rt| {
            state.player_bounty = rt.game.oblivion_scripts.crime_gold;
            state.player_controls_disabled =
                rt.game.controls_locked().iter().any(|&locked| locked);
            nvf_oblivion::ai::sync_linked_pathpoints_with_world_grids(
                &rt.game,
                &mut state,
                nav_state.as_deref_mut().and_then(|n| n.pathgrids.as_mut()),
            )
        });
        for space in changed {
            nvf_oblivion::navmesh::invalidate_shared_space(space);
        }
    }

    // Interior Crime Alarm -> Realistic Delayed Guard Response: when bounty rises inside an
    // interior shop/house with no awake, authoritatively present guard already in the cell,
    // queue a realistic alarm delay (`INTERIOR_CRIME_ALARM_DELAY_SECS`) before a guard enters.
    if state.player_bounty > state.last_synced_bounty {
        if let Some(interior_cell) = location.as_deref().and_then(|l| l.interior) {
            let guard_present = if let (Some(rt), Some(sim_mut)) = (
                script.as_deref_mut().and_then(|s| s.rt.as_mut()),
                sim.as_deref_mut(),
            ) {
                nvf_play::script::with_world(rt, sim_mut, |rt| {
                    let present = state.has_awake_alarm_guard_in_cell(interior_cell, |id| {
                        rt.game.present(id) && !rt.game.is_dead(id)
                    });
                    if present {
                        // Give nearby awake present living guards a brief reaction beat so arrest is never instant on the theft frame.
                        for npc in state.npcs.values_mut() {
                            if npc.is_guard
                                && npc.cell_id == interior_cell
                                && !npc.is_dead
                                && npc.unconscious_timer <= 0.0
                                && rt.game.present(npc.form_id)
                                && !rt.game.is_dead(npc.form_id)
                                && npc.guard_arrest_cooldown < 1.5
                            {
                                npc.guard_arrest_cooldown = 1.5;
                            }
                        }
                    }
                    present
                })
            } else {
                let present = state.has_awake_alarm_guard_in_cell(interior_cell, |id| {
                    sim.as_deref().is_some_and(|s| s.present(id.0))
                });
                if present {
                    let sim_ref = sim.as_deref();
                    for npc in state.npcs.values_mut() {
                        if npc.is_guard
                            && npc.cell_id == interior_cell
                            && !npc.is_dead
                            && npc.unconscious_timer <= 0.0
                            && sim_ref.is_some_and(|s| s.present(npc.form_id.0))
                            && npc.guard_arrest_cooldown < 1.5
                        {
                            npc.guard_arrest_cooldown = 1.5;
                        }
                    }
                }
                present
            };
            if !guard_present && state.pending_crime_alarm.is_none() {
                state.pending_crime_alarm = Some((interior_cell, INTERIOR_CRIME_ALARM_DELAY_SECS));
            }
        } else {
            let p_cell = state.player_cell_id;
            if let (Some(rt), Some(sim_mut)) = (
                script.as_deref_mut().and_then(|s| s.rt.as_mut()),
                sim.as_deref_mut(),
            ) {
                nvf_play::script::with_world(rt, sim_mut, |rt| {
                    for npc in state.npcs.values_mut() {
                        if npc.is_guard
                            && npc.cell_id == p_cell
                            && !npc.is_dead
                            && npc.unconscious_timer <= 0.0
                            && rt.game.present(npc.form_id)
                            && !rt.game.is_dead(npc.form_id)
                            && npc.guard_arrest_cooldown < 1.2
                        {
                            npc.guard_arrest_cooldown = 1.2;
                        }
                    }
                });
            } else {
                let sim_ref = sim.as_deref();
                for npc in state.npcs.values_mut() {
                    if npc.is_guard
                        && npc.cell_id == p_cell
                        && !npc.is_dead
                        && npc.unconscious_timer <= 0.0
                        && sim_ref.is_some_and(|s| s.present(npc.form_id.0))
                        && npc.guard_arrest_cooldown < 1.2
                    {
                        npc.guard_arrest_cooldown = 1.2;
                    }
                }
            }
        }
    }
    state.last_synced_bounty = state.player_bounty;

    let p_bounty = state.player_bounty;
    if let Some((alarm_cell, rem)) = state.pending_crime_alarm.as_mut() {
        let cur_interior = location.as_deref().and_then(|l| l.interior);
        if p_bounty <= 0 || cur_interior != Some(*alarm_cell) {
            state.pending_crime_alarm = None;
        } else {
            *rem -= dt.max(0.0);
            if *rem <= 0.0 {
                let interior_cell = *alarm_cell;
                state.pending_crime_alarm = None;
                let spawn_pos = find_interior_guard_spawn_pos(world_data.as_deref(), &state, interior_cell);
                if let (Some(rt), Some(sim_mut)) = (
                    script.as_deref_mut().and_then(|s| s.rt.as_mut()),
                    sim.as_deref_mut(),
                ) {
                    if let Some(guard_id) = nvf_play::script::with_world(rt, sim_mut, |rt| {
                        nvf_oblivion::ai::commit_interior_crime_alarm_guard(
                            &mut rt.game,
                            &mut state,
                            interior_cell,
                            spawn_pos,
                        )
                    }) {
                        crate::__nvf_fast_log_info!(
                            "oblivion_ai: interior crime alarm in 0x{interior_cell:08X} -> guard 0x{:08X} entered at {:?}",
                            guard_id.0, spawn_pos
                        );
                    }
                }
            }
        }
    }

    let ridden = nvf_oblivion::riding::mounted(script.as_deref());
    // 3. Register live spawned Oblivion ActorRig entities using authoritative `Game`
    //    transforms, factions, AIDT, and active `PACK` records.
    let mut prev_positions: BTreeMap<FormId, [f32; 3]> = BTreeMap::new();
    let mut spawned_this_tick: std::collections::BTreeSet<FormId> = std::collections::BTreeSet::new();
    let mut profiles = Vec::new();
    let p_cell_sync = state.player_cell_id;
    let p_pos_sync = state.player_pos;
    for (rig, global, parent, mut transform, _) in actors.iter_mut() {
        let fid = FormId(rig.reference);
        if fid == FormId::PLAYER_REF {
            continue;
        }
        spawned_this_tick.insert(fid);
        let game_pos = space::to_game(global.translation());
        let (resolved_cell, auth_pos, is_present, placed_pos) = sim
            .as_deref()
            .map(|s| {
                let placed = s.refs.get(fid).map(|p| (p.cell, p.pos));
                let live = s.world.peek(fid).map(|st| (st.cell, st.pos));
                let teleported = script
                    .as_deref()
                    .and_then(|sc| sc.rt.as_ref())
                    .is_some_and(|rt| rt.game.teleported.contains(&fid));
                let (cell, pos) = nvf_oblivion::pilot::resolve_actor_pos(live, placed, teleported)
                    .map(|(c, pos)| (c.map(|id| id.0), pos))
                    .unwrap_or((None, game_pos));
                (cell, pos, s.present(fid.0), placed.map(|(_, p)| p))
            })
            .unwrap_or((None, game_pos, false, None));
        let is_essential = script.as_deref().and_then(|s| s.rt.as_ref()).is_some_and(|rt| {
            let b = FormId(rig.base);
            let base_flag = rt
                .game
                .forms
                .essential
                .get(&b)
                .copied()
                .or_else(|| rt.game.data.actors.get(&b).map(|a| a.essential))
                .unwrap_or(false);
            base_flag || rt.game.extra.get(&fid).and_then(|e| e.essential).unwrap_or(false)
        });
        let is_guard = script.as_deref().and_then(|s| s.rt.as_ref()).is_some_and(|rt| {
            fnv_game::oblivion_systems::is_guard_actor(&rt.game, fid)
                || fnv_game::oblivion_systems::is_guard_actor(&rt.game, FormId(rig.base))
        });
        let npc_space = resolved_cell
            .and_then(|cid| world_data.as_deref().and_then(|wd| crate::nav::space_of_cell(wd, cid)));
        let entry = state.hydrate_or_insert_npc(fid, || OblivionNpcAiState {
            form_id: fid,
            cell_id: resolved_cell.unwrap_or(0),
            space: npc_space,
            pos: auth_pos,
            essential: is_essential,
            is_guard,
            last_imported_sim_pose: resolved_cell.map(|cid| (cid, npc_space, auth_pos)),
            ..Default::default()
        });
        if ridden == Some(fid) {
            entry.rigless_pose_pending_handoff = false;
            let heading = sim.as_deref().and_then(|s| s.world.peek(fid)).map_or(entry.heading, |s| s.rot[2]);
            nvf_oblivion::riding::hold_package(entry, auth_pos, heading);
            continue;
        }
        let is_poisoned = placed_pos
            .is_some_and(|p| nvf_oblivion::pilot::is_corrupted_origin_pose(entry.pos, p));
        let heading = entry.heading;
        let handoff_outcome = nvf_oblivion::ai::sync_drawn_actor_pose(
            entry,
            resolved_cell,
            npc_space,
            auth_pos,
            is_present,
            is_poisoned,
            |walked_cell, walked_space, walked_pos| {
                let sim_mut = sim.as_deref_mut().filter(|s| s.present(fid.0))?;
                let npc_world = sim_mut.world.get(fid).ok()?;
                npc_world.pos = walked_pos;
                npc_world.rot[2] = heading;
                let commit_cell = if let Some(fnv_nav::Space::World(world_id)) = walked_space {
                    let c = world_data
                        .as_deref()
                        .and_then(|wd| {
                            let grid_xy = fnv_world::cell_of(walked_pos[0], walked_pos[1]);
                            wd.index
                                .worldspaces
                                .get(&world_id)
                                .and_then(|ws| ws.grid.get(&grid_xy).copied())
                        })
                        .unwrap_or(walked_cell);
                    npc_world.cell = Some(FormId(c));
                    c
                } else {
                    walked_cell
                };
                Some(commit_cell)
            },
        );
        if matches!(
            handoff_outcome,
            nvf_oblivion::ai::DrawnPoseSyncOutcome::PublishedRiglessWalk
                | nvf_oblivion::ai::DrawnPoseSyncOutcome::AdoptedExternalMove
        ) {
            if let Ok(cell) = globals.get(parent.parent()) {
                nvf_oblivion::world::set_cell_actor_pose(&mut transform, cell, entry.pos, entry.heading);
            }
        }
        let sim_ref = sim.as_deref();
        entry.essential = is_essential;

        // Sync authoritative guard classification, authored `SNAM` factions & `AIDT` defaults
        // (preserving dynamic & magic overrides), and active `PACK` directly from `Game` (`P1-A1`).
        if let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) {
            entry.is_dead = rt.game.is_dead(fid);
            if entry.is_dead {
                entry.hp_ratio = 0.0;
            } else {
                let (cur_hp, max_hp) = rt.game.health_now_and_full(fid);
                entry.hp_ratio = (cur_hp / max_hp.max(1.0)).clamp(0.0, 1.0) as f32;
            }
            if sim.is_some() {
                profiles.push((fid, FormId(rig.base), is_guard));
            } else {
                sync_loaded_actor_profile(&rt.game, entry, FormId(rig.base), is_guard);
            }
            reconcile_npc_package_from_game(rt, sim_ref, fid, entry, false);
            if !entry.has_authored_packages && entry.packages.is_empty() {
                entry.packages = default_radiant_schedule(rig.reference);
            }
        } else if !entry.has_authored_packages && entry.packages.is_empty() {
            entry.packages = default_radiant_schedule(rig.reference);
        }
        // Bridge script `StartConversation` walk-up greets: steer speaker toward player until in talk range.
        if let Some(rt) = script.as_deref().and_then(|s| s.rt.as_ref()) {
            let pending_greet = rt.game.walk_up_greets.contains_key(&fid);
            entry.walk_up_greet_active = pending_greet;
            if pending_greet && same_nav_space(entry.space, entry.cell_id, Some(active_space), p_cell_sync) {
                entry.package_target_cell = Some(p_cell_sync);
                entry.package_target_pos = Some(p_pos_sync);
                entry.target_in_current_world = matches!(active_space, fnv_nav::Space::World(_));
            } else if !pending_greet {
                entry.walk_up_greet_elapsed = 0.0;
            }
            if rt.game.teleported.contains(&fid) {
                if let Some(st) = sim_ref.and_then(|s| s.world.peek(fid)) {
                    entry.pos = st.pos;
                    if let Some(c) = st.cell {
                        entry.cell_id = c.0;
                    }
                    entry.last_imported_sim_pose = Some((entry.cell_id, entry.space, entry.pos));
                    entry.path_waypoints.clear();
                    entry.waypoint_idx = 0;
                }
            }
        }
        prev_positions.insert(fid, entry.pos);
    }

    let mut disabled_npcs: std::collections::BTreeSet<FormId> = std::collections::BTreeSet::new();
    if let (Some(rt), Some(sim)) = (script.as_deref_mut().and_then(|s| s.rt.as_mut()), sim.as_deref_mut()) {
        let live_followers = nvf_play::script::with_world(rt, sim, |rt| {
            // Use the live encounter level and roll seed for each leveled actor.
            for (id, base, guard) in profiles {
                if let Some(entry) = state.npcs.get_mut(&id) {
                    sync_loaded_actor_profile(&rt.game, entry, base, guard);
                }
            }
            sync_actor_packages_with_los(&mut rt.game, &mut state, |from, to| {
                npc_combat_has_clear_los(phys.as_deref_mut(), from, to)
            });
            suppress_non_resisting_guard_combat(&mut state);
            // Re-evaluate scheduled AI packages across integer hour boundaries (e.g.
            // 18:00 -> 01:00 Sleep packages) so clock ticks and GameHour jumps take effect.
            if should_reevaluate_packages_for_hour(last_package_eval_hour, state.clock.hour) {
                let eval_ids: Vec<FormId> = state
                    .npcs
                    .keys()
                    .copied()
                    .filter(|&id| {
                        rt.game.present(id)
                            && !rt.game.ai_off(id)
                            && !rt.game.is_dead(id)
                            && !rt.game.awareness.state(id).in_combat()
                    })
                    .collect();
                for id in eval_ids {
                    rt.game.evaluate_package(id);
                }
            }
            if let Some(nav) = nav_state.as_deref_mut() {
                if let (Some(grid), Some(graph)) = (nav.pathgrids.as_ref(), std::sync::Arc::get_mut(&mut nav.graph)) {
                    nvf_oblivion::resident_schedule::sync_portal_locks(&rt.game, grid, graph, rt.session_epoch(), lock_stamp);
                }
            }
            OblivionAiSystemState::live_active_follower_ids(&rt.game, &spawned_this_tick)
        });
        // Wake OR refresh EVERY unspawned live follower (including cold-restored entries
        // already in `state.npcs` with default `cell_id == 0` / `space == None` or actors
        // moved off-screen) from authoritative `SimState` BEFORE parking (`H3a`), reconcile
        // authoritative packages (`H5`), derive package-dependent state (`H4`), and park
        // non-escorts & disabled actors using authoritative `game.present` (`H3b`).
        let sim_ref = Some(&*sim);
        let mut woken_profiles: Vec<(FormId, FormId, bool)> = Vec::new();
        for fid in live_followers {
            if spawned_this_tick.contains(&fid) {
                continue;
            }
            let placed = sim.refs.get(fid).map(|p| (p.cell, p.pos, p.base));
            let live = sim.world.peek(fid).map(|st| (st.cell, st.pos));
            let teleported = rt.game.teleported.contains(&fid);
            let (resolved_cell, auth_pos) = nvf_oblivion::pilot::resolve_actor_pos(
                live,
                placed.map(|(c, p, _)| (c, p)),
                teleported,
            )
            .map(|(c, p)| (c.map(|id| id.0), p))
            .unwrap_or((None, [0.0; 3]));
            let npc_space = resolved_cell.and_then(|cid| {
                world_data
                    .as_deref()
                    .and_then(|wd| crate::nav::space_of_cell(wd, cid))
            });
            let base = placed.map(|(_, _, b)| b);
            let is_essential = base
                .and_then(|b| {
                    rt.game
                        .forms
                        .essential
                        .get(&b)
                        .copied()
                        .or_else(|| rt.game.data.actors.get(&b).map(|a| a.essential))
                })
                .unwrap_or(false)
                || rt
                    .game
                    .extra
                    .get(&fid)
                    .and_then(|e| e.essential)
                    .unwrap_or(false);
            let is_guard = fnv_game::oblivion_systems::is_guard_actor(&rt.game, fid)
                || base.is_some_and(|b| fnv_game::oblivion_systems::is_guard_actor(&rt.game, b));
            state.hydrate_or_refresh_unspawned_follower(
                fid,
                resolved_cell,
                npc_space,
                auth_pos,
                is_essential,
                is_guard,
            );
            if let Some(b) = base {
                woken_profiles.push((fid, b, is_guard));
            }
        }
        for (&fid, entry) in state.npcs.iter_mut() {
            let only_if_changed = spawned_this_tick.contains(&fid);
            reconcile_npc_package_from_game(rt, sim_ref, fid, entry, only_if_changed);
        }
        nvf_play::script::with_world(rt, sim, |rt| {
            for (id, base, guard) in woken_profiles {
                if let Some(entry) = state.npcs.get_mut(&id) {
                    sync_loaded_actor_profile(&rt.game, entry, base, guard);
                }
            }
            for (&fid, entry) in state.npcs.iter_mut() {
                entry.is_dead = rt.game.is_dead(fid);
            }
            derive_npc_package_state(&rt.game, &mut state);
            state.park_unspawned_npcs_with_presence(&spawned_this_tick, active_space, |id| {
                rt.game.present(id)
            });
            for &fid in state.npcs.keys() {
                if !rt.game.present(fid) || rt.game.oblivion_scripts.companion_arrivals.contains_key(&fid) {
                    disabled_npcs.insert(fid);
                }
            }
        });
    } else if let Some(rt) = script.as_deref().and_then(|s| s.rt.as_ref()) {
        let sim_ref = sim.as_deref();
        for fid in OblivionAiSystemState::live_active_follower_ids(&rt.game, &spawned_this_tick) {
            if spawned_this_tick.contains(&fid) {
                continue;
            }
            let (resolved_cell, pos) = rt
                .game
                .world
                .peek(fid)
                .map(|st| (st.cell.map(|c| c.0), st.pos))
                .unwrap_or((None, [0.0; 3]));
            let npc_space = resolved_cell
                .and_then(|cid| world_data.as_deref().and_then(|wd| crate::nav::space_of_cell(wd, cid)));
            let is_essential = rt
                .game
                .extra
                .get(&fid)
                .and_then(|e| e.essential)
                .unwrap_or(false);
            let is_guard = fnv_game::oblivion_systems::is_guard_actor(&rt.game, fid);
            state.hydrate_or_refresh_unspawned_follower(
                fid,
                resolved_cell,
                npc_space,
                pos,
                is_essential,
                is_guard,
            );
        }
        for (&fid, entry) in state.npcs.iter_mut() {
            entry.is_dead = rt.game.is_dead(fid);
            let only_if_changed = spawned_this_tick.contains(&fid);
            reconcile_npc_package_from_game(rt, sim_ref, fid, entry, only_if_changed);
        }
        derive_npc_package_state(&rt.game, &mut state);
        state.park_unspawned_npcs_with_presence(&spawned_this_tick, active_space, |id| {
            rt.game.present(id)
        });
        for &fid in state.npcs.keys() {
            if !rt.game.present(fid) {
                disabled_npcs.insert(fid);
            }
        }
    } else {
        state.park_unspawned_npcs(&spawned_this_tick, active_space);
    }
    // Re-sync after actor registration and package updates so newly spawned NPCs, updated
    // `is_creature` flags, and package-equipped weapons take effect before stepping AI.
    sync_npc_equipped_weapons(&mut state, |id| {
        sim.as_deref().is_some_and(|s| actor_equipped_weapon(s, id).is_some())
    });
    nvf_oblivion::oblivion_actor_fire::sync_archers(
        &mut state, sim.as_deref(), combat.as_deref(),
        |from, to| actor_has_clear_los(phys.as_deref_mut(), from, to),
    );
    // 4. Advance AI schedules, mode-aware routing (Classic PGRD / Hybrid / Runtime NavMesh),
    //    essential recovery, chatter, and PLAYER_REF escorts.
    let nav_mode = nvf_oblivion::nav::current_oblivion_nav_mode();
    let world_grids_for_portals = nav_state.as_deref().and_then(|n| n.pathgrids.as_ref());
    let (actor_doors, shared_swinging_doors, actor_portals): (
        BTreeMap<FormId, Vec<u32>>,
        Vec<u32>,
        BTreeMap<FormId, Vec<AccessiblePortal>>,
    ) = match (
        script.as_deref_mut().and_then(|s| s.rt.as_mut()),
        sim.as_deref_mut(),
        phys.as_deref_mut(),
    ) {
        (Some(rt), Some(sim_mut), Some(p)) => {
            let loaded = location.is_some() && p.world.fixed_bounds().is_some();
            let player_pos_now = state.player_pos;
            let player_in_active_space = state.player_space == Some(active_space);
            nvf_play::script::with_world(rt, sim_mut, |rt| {
                // Before collecting active-space portals, let any unspawned Player-targeted
                // Escort leader in an unloaded space cross an authorized unlocked exit door
                // into `active_space` when the player is waiting within live leash at the
                // door's landing (enforcing unified live escort constraints and zero
                // speculative script execution).
                let unspawned_escorts: Vec<(FormId, f32)> = if player_in_active_space {
                    state
                        .npcs
                        .iter()
                        .filter_map(|(&id, npc)| {
                            if spawned_this_tick.contains(&id)
                                || disabled_npcs.contains(&id)
                                || npc.is_dead
                                || npc.unconscious_timer > 0.0
                                || npc.space == Some(active_space)
                                || npc.escort_target != Some(FormId::PLAYER_REF)
                            {
                                return None;
                            }
                            let (leash, _) = npc.escort_limits?;
                            Some((id, leash))
                        })
                        .collect()
                } else {
                    Vec::new()
                };
                for (escort_id, leash) in unspawned_escorts {
                    if let Some((door, dest_cell, _)) = state.npcs.get_mut(&escort_id).and_then(
                        |npc| {
                            nvf_oblivion::ai::advance_unspawned_escort_through_exit(
                                &mut rt.game,
                                npc,
                                active_space,
                                player_pos_now,
                                leash,
                            )
                        },
                    ) {
                        crate::__nvf_fast_log_info!(
                            "oblivion_ai: unspawned escort 0x{:08X} crossed authorized exit 0x{:08X} into 0x{:08X}",
                            escort_id.0, door.0, dest_cell
                        );
                    }
                }
                let mut doors_map = BTreeMap::new();
                let mut portals_map = BTreeMap::new();
                let epoch = rt.session_epoch();
                let portal_index = state.ensure_portal_index(&rt.game, epoch);
                let cached_local_doors = state
                    .ensure_local_door_candidates(&rt.game, p, epoch)
                    .to_vec();
                let floor_cache = state.take_portal_floor_cache(active_space, p);
                let mut fleet = std::mem::take(&mut state.exterior);
                if let (Some(wd), Some(grids), Some(frame), fnv_nav::Space::World(_), true) = (
                    world_data.as_deref(),
                    world_grids_for_portals,
                    frame.as_deref(),
                    active_space,
                    nav_mode == nvf_oblivion::nav::OblivionNavMode::Hybrid && rt.game.is_oblivion() && loaded,
                ) {
                    fleet.begin(
                        frame.0,
                        epoch,
                        active_space,
                        grids,
                        wd.lo,
                        wd.schema,
                        wd.index,
                        &mut state.npcs,
                        p,
                    );
                } else {
                    fleet = Default::default();
                }
                let mut doors = ActorDoorFrame::new_with_caches(
                    &rt.game,
                    p,
                    active_space,
                    portal_index,
                    &cached_local_doors,
                    floor_cache,
                );
                let swinging = doors.swinging_doors().to_vec();
                let is_interior = matches!(active_space, fnv_nav::Space::Interior(_));
                let hybrid = fleet.enabled();
                let runtime_ext_budgeted = !hybrid
                    && nav_mode == nvf_oblivion::nav::OblivionNavMode::RuntimeNavMesh
                    && matches!(active_space, fnv_nav::Space::World(_));
                let budget_frame_id = frame.as_deref().map_or_else(
                    || {
                        state.nav_budget_frame_seq = state.nav_budget_frame_seq.wrapping_add(1);
                        state.nav_budget_frame_seq
                    },
                    |f| u64::from(f.0),
                );
                let mut gather = |mut cache: Option<&mut nvf_oblivion::navmesh::OblivionRuntimeNavCache>| {
                    let npc_ids: Vec<FormId> = state.npcs.keys().copied().collect();
                    let n_npcs = npc_ids.len();
                    let start_idx = if runtime_ext_budgeted && n_npcs > 0 {
                        let idx = state.runtime_nav_rr_cursor % n_npcs;
                        state.runtime_nav_rr_cursor = idx.wrapping_add(2) % n_npcs;
                        idx
                    } else {
                        0
                    };
                    let gather_start = std::time::Instant::now();
                    let mut uncached_portal_tasks: usize = 0;
                    const RUNTIME_EXT_MAX_PORTAL_TASKS: usize = 2;
                    const RUNTIME_EXT_PORTAL_BUDGET_MS: f32 = 2.0;
                    for offset in 0..n_npcs {
                        let actor_id = npc_ids[(start_idx + offset) % n_npcs];
                        let Some(npc) = state.npcs.get_mut(&actor_id) else {
                            continue;
                        };
                        if npc.is_dead || npc.unconscious_timer > 0.0 {
                            continue;
                        }
                        let closed_doors = doors.closed_local_doors(actor_id, &npc.refused_doors);
                        let mut door_excludes = closed_doors.clone();
                        for &d in &swinging {
                            if !door_excludes.contains(&d) {
                                door_excludes.push(d);
                            }
                        }
                        if !closed_doors.is_empty() {
                            doors_map.insert(actor_id, closed_doors);
                        }
                        let need_portals = loaded
                            && (is_interior
                                || npc.guided_by.is_some()
                                || npc.cross_cell_door_ref.is_some()
                                || npc.same_cell_door.is_some()
                                || npc.package_target_cell.is_some_and(|t| t != npc.cell_id));
                        if need_portals {
                            let portals = doors.load_doors(actor_id, npc.cell_id);
                            if hybrid {
                                fleet.portal(
                                    &mut doors,
                                    npc,
                                    &portals,
                                    world_grids_for_portals.unwrap(),
                                    &door_excludes,
                                );
                            } else {
                                let has_cached_portal = npc.cross_cell_door_ref.is_some()
                                    && !npc.path_waypoints.is_empty();
                                let budget_exhausted = runtime_ext_budgeted
                                    && !has_cached_portal
                                    && (uncached_portal_tasks >= RUNTIME_EXT_MAX_PORTAL_TASKS
                                        || (uncached_portal_tasks > 0
                                            && gather_start.elapsed().as_secs_f32() * 1000.0
                                                >= RUNTIME_EXT_PORTAL_BUDGET_MS));
                                if !budget_exhausted {
                                    if runtime_ext_budgeted && !has_cached_portal {
                                        uncached_portal_tasks += 1;
                                    }
                                    doors.select_portal_for_mode(
                                        npc,
                                        &portals,
                                        world_grids_for_portals,
                                        &door_excludes,
                                        cache.as_deref_mut(),
                                        true,
                                    );
                                }
                            }
                            if !portals.is_empty() {
                                portals_map.insert(actor_id, portals);
                            }
                        } else {
                            doors.clear_package_portal(npc);
                        }
                    }
                };
                if hybrid {
                    gather(None)
                } else {
                    nvf_oblivion::navmesh::with_shared_nav_cache(|cache| {
                        gather(Some(&mut cache.scoped_frame_bake_budget_for_frame(budget_frame_id, 2.0)))
                    });
                }
                state.exterior = fleet;
                state.restore_portal_floor_cache(doors.into_portal_floor_cache());
                (doors_map, swinging, portals_map)
            })
        }
        _ => {state.exterior=Default::default(); (BTreeMap::new(), Vec::new(), BTreeMap::new())},
    };
    let conversation_holds: std::collections::BTreeSet<FormId> = script
        .as_deref()
        .and_then(|s| s.rt.as_ref())
        .map(|rt| {
            state
                .npcs
                .keys()
                .copied()
                .filter(|&id| {
                    !state.combatants.contains(&id)
                        && !rt.game.awareness.state(id).in_combat()
                        && rt.game.in_actor_conversation(id)
                        && !rt.game.conversation_moves(id)
                })
                .collect()
        })
        .unwrap_or_default();
    let mut social_facing_targets: BTreeMap<FormId, FormId> = BTreeMap::new();
    if let Some(rt) = script.as_deref().and_then(|s| s.rt.as_ref()) {
        for f in rt.game.facings() {
            if conversation_holds.contains(&f.who)
                || (f.speaking
                    && rt
                        .game
                        .speech
                        .iter()
                        .any(|s| s.speaker == f.who && s.hello))
            {
                social_facing_targets.entry(f.who).or_insert(f.to);
            }
        }
    }
    {
        let controls = |id| {
            let (off, freeze) = nvf_oblivion::riding::package_controls(script.as_deref(), id);
            (
                off || disabled_npcs.contains(&id)
                    || gravity.owns(id)
                    || conversation_holds.contains(&id),
                freeze,
            )
        };
        let world_grids = nav_state.as_deref().and_then(|n| n.pathgrids.as_ref());
        let hybrid = state.exterior.enabled();
        let step_budget_frame_id = frame
            .as_deref()
            .map_or(state.nav_budget_frame_seq, |f| u64::from(f.0));
        let mut step = |cache: Option<&mut nvf_oblivion::navmesh::OblivionRuntimeNavCache>| {
            nvf_oblivion::ai::step_scripted_ai_with_world_nav(
                &mut state,
                dt,
                controls,
                nav_mode,
                active_space,
                world_grids,
                phys.as_deref_mut(),
                cache,
                |id| actor_doors.get(&id).map_or(&[], Vec::as_slice),
                |_id| shared_swinging_doors.as_slice(),
                |id| actor_portals.get(&id).map_or(&[], Vec::as_slice),
            );
        };
        if hybrid {
            step(None)
        } else {
            nvf_oblivion::navmesh::with_shared_nav_cache(|cache| {
                step(Some(
                    &mut cache.scoped_frame_bake_budget_for_frame(step_budget_frame_id, 2.0),
                ))
            });
        }
    }

    if let (Some(rt), Some(sim), Some(p)) = (
        script.as_deref_mut().and_then(|s| s.rt.as_mut()), sim.as_deref_mut(), phys.as_deref_mut(),
    ) {
        nvf_play::script::with_world(rt, sim, |rt| update_wander_seats(&rt.game, &mut state, p));
    }

    // 4b. Consume pending cross-door escort transitions, combat dispositions,
    //     package completions, and chatter BEFORE pushing transforms to the renderer.
    let mut consumed = consume_pending_ai_outputs(&mut state);
    if !consumed.escort_transitions.is_empty() {
        let player_pos = state.player_pos;
        for (npc_id, from_cell, to_cell) in consumed.escort_transitions {
            // Resolve the actual escort target's position instead of unconditionally
            // teleporting non-player escorts to `player_pos`.
            let target_ref = state.npcs.get(&npc_id).and_then(|n| n.escort_target);
            let resolved_target_pos = match target_ref {
                Some(FormId::PLAYER_REF) => Some(player_pos),
                Some(other) => {
                    let sim_pose = sim.as_deref().and_then(|s| {
                        let live = s.world.peek(other).map(|st| (st.cell, st.pos));
                        let placed = s.refs.get(other).map(|p| (p.cell, p.pos));
                        let teleported = script
                            .as_deref()
                            .and_then(|sc| sc.rt.as_ref())
                            .is_some_and(|rt| rt.game.teleported.contains(&other));
                        nvf_oblivion::pilot::resolve_actor_pos(live, placed, teleported).map(
                            |(c, pos)| {
                                let cid = c.map(|id| id.0);
                                let sp = cid.and_then(|id| {
                                    world_data
                                        .as_deref()
                                        .and_then(|wd| crate::nav::space_of_cell(wd, id))
                                });
                                (cid, sp, pos)
                            },
                        )
                    });
                    nvf_oblivion::ai::resolve_nonplayer_escort_target_pos(
                        &state,
                        other,
                        spawned_this_tick.contains(&other),
                        sim_pose,
                    )
                }
                None => None,
            };
            let from_space = world_data
                .as_deref()
                .and_then(|wd| crate::nav::space_of_cell(wd, from_cell));
            let dest_space = world_data
                .as_deref()
                .and_then(|wd| crate::nav::space_of_cell(wd, to_cell));
            let actor_present = sim.as_deref().is_some_and(|s| s.present(npc_id.0));
            let target_present = match target_ref {
                Some(FormId::PLAYER_REF) => true,
                Some(other) => sim.as_deref().is_some_and(|s| s.present(other.0)),
                None => false,
            };
            let committed = actor_present
                && target_present
                && nvf_oblivion::ai::commit_escort_space_transition(
                    &mut state,
                    npc_id,
                    from_cell,
                    to_cell,
                    from_space,
                    dest_space,
                    resolved_target_pos,
                    |id, cell, pos| {
                        sim.as_deref_mut()
                            .filter(|s| s.present(id.0))
                            .and_then(|s| s.world.get(id).ok())
                            .is_some_and(|npc_world| {
                                npc_world.cell = Some(FormId(cell));
                                npc_world.pos = pos;
                                true
                            })
                    },
                );
            if committed {
                crate::__nvf_fast_log_info!(
                    "oblivion_ai: escort 0x{:08X} transitioned cross-door 0x{from_cell:08X} -> 0x{to_cell:08X} ({:?}, target={:?})",
                    npc_id.0, dest_space, target_ref
                );
            } else {
                crate::__nvf_fast_log_debug!(
                    "oblivion_ai: deferring escort 0x{:08X} transition 0x{from_cell:08X} -> 0x{to_cell:08X} (target={:?}, from_space={:?}, dest_space={:?}, pos_loaded={})",
                    npc_id.0, target_ref, from_space, dest_space, resolved_target_pos.is_some()
                );
            }
        }
    }
    for (npc_id, disp) in consumed.dispositions {
        if last_dispositions.insert(npc_id, disp) != Some(disp) {
            crate::__nvf_fast_log_info!(
                "oblivion_ai: disposition 0x{:08X} -> {disp:?}",
                npc_id.0
            );
        }
    }
    if let (Some(rt), Some(sim)) = (
        script.as_deref_mut().and_then(|s| s.rt.as_mut()),
        sim.as_deref_mut(),
    ) {
        nvf_play::script::with_world(rt, sim, |rt| {
            nvf_oblivion::ai::dispatch_local_doors_with_state(
                &mut rt.game,
                &mut state,
                consumed.door_activations,
            );
        });
    }
    // Dispatch package activations and tie required-use completions to accepted dispatch,
    // after confirming any same-cell portal transitions cleanly.
    for (id, cell, pos) in consumed.door_transitions {
        let Some(npc) = state.npcs.get_mut(&id) else { continue };
        let committed = match (
            script.as_deref_mut().and_then(|s| s.rt.as_mut()),
            sim.as_deref_mut(),
            consumed.door_transition_refs.get(&id),
        ) {
            (Some(rt), Some(sim), Some(&door)) => nvf_play::script::with_world(rt, sim, |rt| {
                confirm_portal_transition(
                    Some(&mut rt.game), phys.as_deref_mut(), location.as_ref().map(|_| active_space),
                    npc, door, cell, pos,
                )
            }),
            _ => false,
        };
        if !committed {
            reset_portal_route(npc);
        }
    }
    // Invalidate destroyed-target refusals every tick (even with empty queues) on target
    // repair, retargeting, package exit/reentry, or session/world replacement.
    if let Some(rt_ref) = script.as_deref().and_then(|s| s.rt.as_ref()) {
        let cur_epoch = rt_ref.session_epoch();
        if *last_session_epoch != Some(cur_epoch) {
            destroyed_refusals.clear();
            *last_session_epoch = Some(cur_epoch);
        }
        destroyed_refusals.retain_live(&state, &rt_ref.game);
    } else if last_session_epoch.take().is_some() {
        destroyed_refusals.clear();
    }
    if !consumed.package_activations.is_empty() || !consumed.completed_packages.is_empty() {
        destroyed_refusals.filter_queues(
            &mut consumed.package_activations,
            &mut consumed.completed_packages,
            &mut state,
        );
        if !consumed.package_activations.is_empty() || !consumed.completed_packages.is_empty() {
            if let (Some(rt_mut), Some(sim_mut)) = (
                script.as_deref_mut().and_then(|s| s.rt.as_mut()),
                sim.as_deref_mut(),
            ) {
                let completed_check: Vec<(FormId, FormId, bool)> = consumed
                    .completed_packages
                    .iter()
                    .map(|&(npc_id, pkg_id)| {
                        let already_met = rt_mut.game.extra.get(&npc_id).is_some_and(|e| {
                            e.current_package == Some(pkg_id) && e.package_goal_met
                        });
                        (npc_id, pkg_id, already_met)
                    })
                    .collect();
                let results = nvf_play::script::with_world(rt_mut, sim_mut, |rt| {
                    nvf_oblivion::ai::commit_tes4_package_activations_typed(
                        &mut rt.game,
                        &mut state,
                        consumed.package_activations,
                        consumed.completed_packages,
                    )
                });
                for (npc_id, pkg_id, already_met) in completed_check {
                    let now_met = rt_mut.game.extra.get(&npc_id).is_some_and(|e| {
                        e.current_package == Some(pkg_id) && e.package_goal_met
                    });
                    if !already_met && now_met {
                        crate::__nvf_fast_log_debug!(
                            "oblivion_ai: package 0x{:08X} completed for npc=0x{:08X}",
                            pkg_id.0, npc_id.0
                        );
                    }
                }
                for (actor_id, target_ref, pkg_id, outcome) in results {
                    if matches!(
                        outcome,
                        nvf_oblivion::ai::PackageActivationOutcome::RefusedDestroyed
                    ) {
                        destroyed_refusals.record_refused_destroyed(actor_id, pkg_id, target_ref);
                    }
                    crate::__nvf_fast_log_debug!(
                        "oblivion_ai: package activation actor=0x{:08X} pkg=0x{:08X} target=0x{:08X} -> {:?}",
                        actor_id.0,
                        pkg_id.0,
                        target_ref.0,
                        outcome
                    );
                }
            }
        }
    }
    // Complete script `StartConversation` walk-up greets once the speaker reaches the player
    // (or for any unwalked same-cell speaker already within `WALK_UP_REACH`), preventing
    // `DisablePlayerControls` force-greet softlocks.
    if let (Some(rt_mut), Some(sim_mut)) = (
        script.as_deref_mut().and_then(|s| s.rt.as_mut()),
        sim.as_deref_mut(),
    ) {
        let mut ready_speakers = consumed.walk_up_arrivals;
        for &speaker in rt_mut.game.walk_up_greets.keys() {
            if !ready_speakers.contains(&speaker)
                && !state.npcs.contains_key(&speaker)
                && !rt_mut.game.walk_up_far(speaker)
            {
                ready_speakers.push(speaker);
            }
        }
        if !ready_speakers.is_empty() {
            // Sync each arrived speaker's walked position into `SimState` before opening dialogue.
            for &speaker in &ready_speakers {
                if let Some(npc) = state.npcs.get(&speaker) {
                    if let Ok(st) = sim_mut.world.get(speaker) {
                        st.pos = npc.pos;
                        st.cell = Some(FormId(npc.cell_id));
                    }
                }
            }
            nvf_play::script::with_world(rt_mut, sim_mut, |rt| {
                for speaker in ready_speakers {
                    if let Some(line) = rt.game.walk_up_arrived(speaker) {
                        crate::__nvf_fast_log_info!(
                            "oblivion_ai: walk-up StartConversation arrived for 0x{:08X} (line=0x{:08X})",
                            speaker.0, line.0
                        );
                    }
                }
            });
        }
    }
    // Emit attack wind-up animations at swing onset, then deliver combat strikes only
    // when the wind-up completes so NPCs never instant-strike.
    // Suppress lethal swings from any guard prioritizing bounty arrest over combat.
    for windup in consumed.melee_windups {
        let is_guard = state.npcs.get(&windup.attacker).is_some_and(|n| n.is_guard);
        if nvf_oblivion::oblivion_combat::should_suppress_guard_lethal_melee(
            true,
            is_guard,
            state.player_bounty,
            state.resisting_guards.contains(&windup.attacker),
        ) {
            continue;
        }
        let weapon = if windup.is_creature {
            None
        } else {
            sim.as_deref().and_then(|s| actor_equipped_weapon(s, windup.attacker))
        };
        play_attacks.write(PlayAttack {
            actor: windup.attacker.0,
            weapon,
            melee: true,
            sights: false,
            kind: AttackMove::Attack,
            power: None,
            swing: None,
        });
    }
    for atk in consumed.melee_attacks {
        let is_guard = state.npcs.get(&atk.attacker).is_some_and(|n| n.is_guard);
        if nvf_oblivion::oblivion_combat::should_suppress_guard_lethal_melee(
            true,
            is_guard,
            state.player_bounty,
            state.resisting_guards.contains(&atk.attacker),
        ) {
            continue;
        }
        let weapon = if atk.is_creature {
            None
        } else {
            sim.as_deref().and_then(|s| actor_equipped_weapon(s, atk.attacker))
        };
        let attacker_pos = state.npcs.get(&atk.attacker).map_or(state.player_pos, |n| n.pos);
        let dx = state.player_pos[0] - attacker_pos[0];
        let dy = state.player_pos[1] - attacker_pos[1];
        let len = dx.hypot(dy).max(1.0);
        actor_strikes.write(ActorStrike {
            attacker: atk.attacker,
            target: FormId::PLAYER_REF,
            weapon,
            creature_damage: atk.is_creature.then_some(atk.damage),
            point: [state.player_pos[0], state.player_pos[1], state.player_pos[2] + 64.0],
            dir: [dx / len, dy / len, 0.0],
            anim: None,
        });
    }
    for intent in consumed.chatter {
        crate::__nvf_fast_log_debug!(
            "oblivion_ai: chatter pair candidate speaker=0x{:08X} listener=0x{:08X}",
            intent.speaker.0, intent.listener.0
        );
    }
    // Drive real TES4 ambient `HELLO` greetings, optional `IdleChatter`, and
    // NPC-to-NPC `HELLO` -> `TCLT`/`TCLF`/`GOODBYE` conversations directly on `Game`.
    if let (Some(rt_mut), Some(sim_mut)) = (
        script.as_deref_mut().and_then(|s| s.rt.as_mut()),
        sim.as_deref_mut(),
    ) {
        let is_interior = matches!(active_space, fnv_nav::Space::Interior(_));
        let epoch = rt_mut.session_epoch();
        let social_events = nvf_play::script::with_world(rt_mut, sim_mut, |rt| {
            nvf_oblivion::ai::social::tick_oblivion_social(
                &mut state,
                &mut rt.game,
                is_interior,
                Some(epoch),
                |a, b| actor_has_clear_los(phys.as_deref_mut(), a, b),
            )
        });
        for ev in social_events {
            match ev {
                nvf_oblivion::ai::social::OblivionSocialEvent::Hello {
                    speaker,
                    line,
                    distance,
                } => {
                    crate::__nvf_fast_log_info!(
                        "oblivion_social: hello speaker=0x{:08X} line=0x{:08X} dist={distance:.0}",
                        speaker.0, line.0
                    );
                }
                nvf_oblivion::ai::social::OblivionSocialEvent::ConversationStarted {
                    speaker,
                    listener,
                    line,
                    distance,
                } => {
                    crate::__nvf_fast_log_info!(
                        "oblivion_social: conversation started speaker=0x{:08X} listener=0x{:08X} line=0x{:08X} dist={distance:.0}",
                        speaker.0, listener.0, line.0
                    );
                }
                nvf_oblivion::ai::social::OblivionSocialEvent::IdleChatter {
                    speaker,
                    line,
                    distance,
                } => {
                    crate::__nvf_fast_log_info!(
                        "oblivion_social: idle chatter speaker=0x{:08X} line=0x{:08X} dist={distance:.0}",
                        speaker.0, line.0
                    );
                }
            }
        }
    }
    if let Some(&guard_id) = consumed.guard_arrests.first() {
        let bounty = state.player_bounty;
        let already_in_jail = script
            .as_deref()
            .and_then(|s| s.rt.as_ref())
            .is_some_and(|rt| rt.game.oblivion_scripts.player_in_jail);
        if bounty > 0 && !already_in_jail {
            let guard_name = sim
                .as_deref()
                .and_then(|s| s.name(guard_id).map(|n| n.into_owned()))
                .unwrap_or_default();
            crate::__nvf_fast_log_info!(
                "oblivion_ai: guard 0x{:08X} ({guard_name}) initiating arrest for bounty {bounty}g",
                guard_id.0
            );
            if let Some(writer) = open_submenu.as_mut() {
                writer.write(
                    nvf_oblivion::oblivion_menu::live_submenus::OpenOblivionSubmenu::GuardArrest {
                        guard: guard_id,
                        guard_name,
                        bounty,
                    },
                );
            }
        }
    }

    // Equip bound gear from authored actor spells on combat entry, persisting conjured
    // provenance in `fnv_game::RefExtra` so save/load, remap, and death-before-tick paths
    // strip only conjured copies and never lose provenance across sessions.
    if let (Some(rt_mut), Some(sim_mut)) = (
        script.as_deref_mut().and_then(|s| s.rt.as_mut()),
        sim.as_deref_mut(),
    ) {
        let epoch = rt_mut.session_epoch();
        if state.last_bound_gear_epoch != epoch {
            state.last_bound_gear_epoch = epoch;
            state.has_armed_bound_gear = rt_mut
                .game
                .extra
                .iter()
                .any(|(&fid, e)| fid != FormId::PLAYER_REF && !e.conjured_bound_items.is_empty());
        }
        if state.has_armed_bound_gear {
            let to_strip: Vec<(FormId, bool)> = rt_mut
                .game
                .extra
                .iter()
                .filter_map(|(&fid, e)| {
                    if fid == FormId::PLAYER_REF
                        || (e.conjured_bound_items.is_empty() && !e.bound_gear_armed)
                    {
                        return None;
                    }
                    let dead = e.dead || state.npcs.get(&fid).is_some_and(|n| n.is_dead);
                    if dead {
                        return Some((fid, true));
                    }
                    let npc = state.npcs.get(&fid)?;
                    let in_combat =
                        npc.combat_target_player || rt_mut.game.awareness.state(fid).in_combat();
                    (!in_combat).then_some((fid, false))
                })
                .collect();
            if !to_strip.is_empty() {
                nvf_play::script::with_world(rt_mut, sim_mut, |rt| {
                    for (fid, dead) in to_strip {
                        let removed = rt.game.strip_conjured_bound_items(fid);
                        if removed > 0 {
                            let reason = if dead { "dead" } else { "out-of-combat" };
                            crate::__nvf_fast_log_info!("oblivion_ai: stripped {removed} conjured bound item(s) from {reason} actor 0x{:08X}", fid.0);
                        }
                    }
                });
                state.has_armed_bound_gear = rt_mut
                    .game
                    .extra
                    .iter()
                    .any(|(&fid, e)| {
                        fid != FormId::PLAYER_REF
                            && (!e.conjured_bound_items.is_empty() || e.bound_gear_armed)
                    });
            }
        }
        if let Some(magic_data) = magic_rt.as_deref().and_then(|m| m.data.as_ref()) {
            let candidates: Vec<(FormId, Vec<FormId>, Vec<FormId>)> = state
                .npcs
                .iter()
                .filter_map(|(&fid, npc)| {
                    if fid == FormId::PLAYER_REF
                        || npc.is_dead
                        || npc.is_creature
                        || rt_mut.game.extra.get(&fid).is_some_and(|e| e.bound_gear_armed)
                    {
                        return None;
                    }
                    // Gate bound combat gear strictly on active combat, never on static
                    // negative faction disposition (sleeper agents must keep civilian attire
                    // until they actually enter combat).
                    let in_combat = npc.combat_target_player
                        || state.combatants.contains(&fid)
                        || rt_mut.game.awareness.state(fid).in_combat();
                    if !in_combat {
                        return None;
                    }
                    let base = sim_mut.base_of(fid.0);
                    let base_spells: Vec<FormId> = base
                        .and_then(|b| rt_mut.game.data.actors.get(&b))
                        .map_or_else(Vec::new, |a| a.spells.clone());
                    let extra_spells: Vec<FormId> = rt_mut
                        .game
                        .extra
                        .get(&fid)
                        .map_or_else(Vec::new, |e| e.spells.clone());
                    Some((fid, base_spells, extra_spells))
                })
                .collect();
            for (fid, base_spells, extra_spells) in candidates {
                let count = nvf_oblivion::ai::arm_bound_gear(
                    &mut rt_mut.game,
                    fid,
                    &base_spells,
                    &extra_spells,
                    magic_data,
                    sim_mut,
                );
                if count > 0 {
                    state.has_armed_bound_gear = true;
                    crate::__nvf_fast_log_info!("oblivion_ai: conjured and equipped {count} bound combat item(s) for 0x{:08X}", fid.0);
                }
            }
        }
        // Generic combat weapon-equip fallback: ensure any living humanoid combatant
        // carrying a weapon in inventory equips it when entering combat.
        let unarmed_combatants: Vec<FormId> = state
            .npcs
            .iter()
            .filter_map(|(&fid, npc)| {
                if fid == FormId::PLAYER_REF || npc.is_dead || npc.is_creature {
                    return None;
                }
                let in_combat = npc.combat_target_player
                    || state.combatants.contains(&fid)
                    || rt_mut.game.awareness.state(fid).in_combat();
                (in_combat && actor_equipped_weapon(sim_mut, fid).is_none()).then_some(fid)
            })
            .collect();
        for fid in unarmed_combatants {
            if let Some(weap) = equip_best_inventory_weapon_for_combat(sim_mut, fid) {
                crate::__nvf_fast_log_debug!(
                    "oblivion_ai: equipped inventory weapon 0x{:08X} for combatant 0x{:08X}",
                    weap.0, fid.0
                );
            }
        }
    }

    // 5. Push stepped mode-aware movement back into live Bevy Transform, Locomotion,
    //    AND commit authoritative position/heading back to SimState.
    let player_pos = state.player_pos;
    let live_actor_poses: Vec<(FormId, u32, [f32; 3])> = state
        .npcs
        .values()
        .filter(|n| !n.is_dead)
        .map(|n| (n.form_id, n.cell_id, n.pos))
        .collect();
    for (rig, _, parent, mut transform, mut locomotion) in actors.iter_mut() {
        let fid = FormId(rig.reference);
        if fid == FormId::PLAYER_REF {
            continue;
        }
        if ridden == Some(fid) {
            continue;
        }
        if gravity.owns(fid) {
            if let (Some(npc), Ok(cell)) = (state.npcs.get(&fid), globals.get(parent.parent())) {
                nvf_oblivion::world::set_cell_actor_pose(&mut transform, cell, npc.pos, npc.heading);
            }
            locomotion.velocity = [0.; 2];
            locomotion.turn = 0.;
            continue;
        }
        let ai_paused = script.as_deref().and_then(|s| s.rt.as_ref()).is_some_and(|rt| {
            let extra = rt.game.extra.get(&fid);
            nvf_oblivion::ai::npc_ai_paused_for_motion(
                rt.game.ai_off(fid),
                rt.game.oblivion_world.dlc.staff.frozen_actors.contains(&fid),
                extra.is_some_and(|e| e.restrained),
                extra.is_some_and(|e| e.unconscious),
            )
        });
        if ai_paused || disabled_npcs.contains(&fid) {
            locomotion.velocity = [0.0; 2];
            locomotion.turn = 0.0;
            continue;
        }
        let Some(npc) = state.npcs.get_mut(&fid) else {
            continue;
        };
        // A rig can outlive its source scene for a frame after XTEL. Its
        // destination pose is already committed and belongs to another space.
        if npc.is_dead || npc.recoil_timer > 0.0 || npc.space.is_some_and(|s| s != active_space) {
            locomotion.velocity = [0.0; 2];
            locomotion.turn = 0.0;
            continue;
        }
        let Some(&prev_pos) = prev_positions.get(&fid) else {
            continue;
        };
        let steered = npc.last_step_rejected;
        if nvf_oblivion::ai::ai_stall_trace_enabled() {
            let cur_pkg = npc.authoritative_package_id;
            let entry = stall_trace.entry(fid).or_insert((None, prev_pos, 0.0, 0.0));
            let pkg_changed = entry.0 != cur_pkg;
            if pkg_changed {
                entry.0 = cur_pkg;
                entry.1 = npc.pos;
                entry.2 = 0.0;
                entry.3 = 0.0;
            }
            let moved_from_anchor = (npc.pos[0] - entry.1[0]).hypot(npc.pos[1] - entry.1[1]);
            if moved_from_anchor >= 24.0 {
                entry.1 = npc.pos;
                entry.2 = 0.0;
            } else if dt.is_finite() && dt > 0.0 {
                entry.2 += dt;
            }
            if entry.3 > 0.0 && dt.is_finite() && dt > 0.0 {
                entry.3 = (entry.3 - dt).max(0.0);
            }
            let dist_to_target = npc.local_package_goal().map(|t| {
                ((t[0] - npc.pos[0]).powi(2) + (t[1] - npc.pos[1]).powi(2) + (t[2] - npc.pos[2]).powi(2)).sqrt()
            });
            let stalled = entry.2 >= 1.5
                && entry.3 <= 0.0
                && dist_to_target.is_some_and(|d| d > 40.0);
            if pkg_changed || stalled {
                if stalled {
                    entry.3 = 2.0;
                }
                let next_wp = npc.path_waypoints.get(npc.waypoint_idx).copied();
                crate::__nvf_fast_log_info!(
                    "ai_stall_trace: {} actor=0x{:08X} cell=0x{:08X} pkg={:?} type={:?} mode={:?} src={} wp={}/{} next_wp={:?} target_ref={:?} target_pos={:?} dist={:?} escort={:?} prev=[{:.1},{:.1},{:.1}] final=[{:.1},{:.1},{:.1}] rejected={} stall={:.2}s",
                    if pkg_changed { "pkg_change" } else { "stalled" },
                    fid.0,
                    npc.cell_id,
                    cur_pkg.map(|p| format!("0x{:08X}", p.0)),
                    npc.current_package,
                    nav_mode,
                    npc.last_route_source,
                    npc.waypoint_idx,
                    npc.path_waypoints.len(),
                    next_wp.map(|w| [w[0].round(), w[1].round(), w[2].round()]),
                    npc.package_target_ref.map(|r| format!("0x{:08X}", r.0)),
                    npc.local_package_goal().map(|t| [t[0].round(), t[1].round(), t[2].round()]),
                    dist_to_target.map(|d| (d * 10.0).round() / 10.0),
                    npc.escort_target.map(|e| format!("0x{:08X}", e.0)),
                    prev_pos[0], prev_pos[1], prev_pos[2],
                    npc.pos[0], npc.pos[1], npc.pos[2],
                    steered,
                    entry.2,
                );
            }
        }
        let game_ref = script.as_deref().and_then(|s| s.rt.as_ref()).map(|rt| &rt.game);
        let combat_target_pos = nvf_oblivion::ai::resolve_npc_combat_target_pos(
            fid,
            npc.combat_target_player,
            npc.visible_or_last_player_target_pos,
            game_ref,
            &live_actor_poses,
            npc.cell_id,
        ).filter(|_| !faces_travel(npc));
        let dx = npc.pos[0] - prev_pos[0];
        let dy = npc.pos[1] - prev_pos[1];
        let horiz = (dx * dx + dy * dy).sqrt();
        let was_pushed = pushed_actors.contains(&fid);
        let is_moving_pose = (horiz > 0.05 || npc.verified_vertical_pose || was_pushed)
            && dt.is_finite()
            && dt > 1e-4
            && npc.unconscious_timer <= 0.0;
        if is_moving_pose {
            let Ok(cell) = globals.get(parent.parent()) else { continue };
            // Ground NPC feet smoothly on stairs/floors using the canonical movement filter
            // (excluding loose dynamic clutter and TRIGGER volumes so feet never float or snap).
            if let Some(p) = phys.as_deref_mut().filter(|_| !npc.verified_vertical_pose) {
                if let Some(hit) = nvf_oblivion::locomotion::ground_feet(
                    p,
                    npc.pos,
                    48.0,
                    64.0,
                    [dx, dy],
                    &[],
                ) {
                    let floor_z = hit.point[2];
                    if (floor_z - npc.pos[2]).abs() <= 64.0 {
                        npc.pos[2] += (floor_z - npc.pos[2]) * (dt * 12.0).clamp(0.0, 1.0);
                    }
                }
            }
            // Update exterior NPC cell_id cleanly when crossing a 4096x4096 worldspace cell seam.
            if let (Some(fnv_nav::Space::World(world_id)), Some(wd)) = (npc.space, world_data.as_deref()) {
                let grid_xy = fnv_world::cell_of(npc.pos[0], npc.pos[1]);
                if let Some(&new_cell) = wd
                    .index
                    .worldspaces
                    .get(&world_id)
                    .and_then(|ws| ws.grid.get(&grid_xy))
                {
                    npc.cell_id = new_cell;
                }
            }
            let (placed_pos, sim_world) = match sim.as_deref_mut() {
                Some(sim_mut) => (sim_mut.refs.get(fid).map(|p| p.pos), Some(&mut sim_mut.world)),
                None => (None, None),
            };
            if let nvf_oblivion::ai::PostPlannerPoseOutcome::Moved { speed } =
                nvf_oblivion::ai::apply_post_planner_combat_pose(
                    npc,
                    nvf_oblivion::ai::PostPlannerPoseInput {
                        fid,
                        prev_pos,
                        dt,
                        was_pushed,
                        combat_target_pos,
                        placed_pos,
                    },
                    cell,
                    &mut transform,
                    sim_world,
                )
            {
                locomotion.velocity = [0.0, speed];
                locomotion.turn = 0.0;
            }
        } else if combat_target_pos.is_some() && npc.unconscious_timer <= 0.0 {
            // Keep fighting NPCs facing their active combat target (visibility-aware player
            // target OR another NPC) so melee swings land without tracking undetected players.
            if let Ok(cell) = globals.get(parent.parent()) {
                let sim_world = sim.as_deref_mut().map(|s| &mut s.world);
                let _ = nvf_oblivion::ai::apply_post_planner_combat_pose(
                    npc,
                    nvf_oblivion::ai::PostPlannerPoseInput {
                        fid,
                        prev_pos,
                        dt,
                        was_pushed: false,
                        combat_target_pos,
                        placed_pos: None,
                    },
                    cell,
                    &mut transform,
                    sim_world,
                );
            }
            // Preserve npc_combat's pursuit velocity when fighting another NPC while
            // oblivion_ai is not stepping a route (`!npc.combat_target_player && path_waypoints.is_empty()`).
            if npc.combat_target_player || !npc.path_waypoints.is_empty() {
                locomotion.velocity = [0.0, 0.0];
                locomotion.turn = 0.0;
            }
        } else if let Some(&to_id) = social_facing_targets
            .get(&fid)
            .filter(|_| npc.unconscious_timer <= 0.0 && (conversation_holds.contains(&fid) || horiz <= 0.05))
        {
            // Keep conversing NPCs stopped and smoothly facing each other; stationary
            // actors saying a proximity `HELLO` also turn smoothly toward the player.
            let tpos = if to_id == FormId::PLAYER_REF {
                Some(player_pos)
            } else {
                live_actor_poses
                    .iter()
                    .find(|(id, _, _)| *id == to_id)
                    .map(|(_, _, p)| *p)
            };
            if let (Some(tpos), Ok(cell)) = (tpos, globals.get(parent.parent())) {
                let want_heading = (tpos[0] - npc.pos[0]).atan2(tpos[1] - npc.pos[1]);
                npc.heading = step_heading(npc.heading, npc.has_heading, want_heading, dt);
                npc.has_heading = true;
                nvf_oblivion::world::set_cell_actor_pose(&mut transform, cell, npc.pos, npc.heading);
                if let Some(sim_mut) = sim.as_deref_mut() {
                    if let Ok(npc_world) = sim_mut.world.get(fid) {
                        npc_world.rot[2] = npc.heading;
                    }
                }
            }
            if conversation_holds.contains(&fid) {
                locomotion.velocity = [0.0, 0.0];
                locomotion.turn = 0.0;
            }
        } else if !npc.path_waypoints.is_empty() || matches!(npc.current_package, Some(OblivionPackageType::Sleep)) || npc.unconscious_timer > 0.0 {
            locomotion.velocity = [0.0, 0.0];
            locomotion.turn = 0.0;
        }
    }
}

/// Returns whether an ally at `ally_pos` has unobstructed line of sight to assist a
/// provoked actor at `victim_pos` (`B127`). When physics is available, walls and closed
/// doors block assist propagation so enemies in separate dungeon rooms behind unreached
/// traps do not omni-aggro through solid geometry. Without physics (headless unit tests),
/// falls back to the short same-room proximity check (`<= 220.0`).
pub(crate) fn ally_has_clear_assist_los(
    phys: Option<&mut PhysState>,
    victim_pos: [f32; 3],
    ally_pos: [f32; 3],
) -> bool {
    let dz = (ally_pos[2] - victim_pos[2]).abs();
    if !dz.is_finite() || dz > 260.0 {
        return false;
    }
    actor_has_clear_los(phys, victim_pos, ally_pos)
}

/// Checks unobstructed eye-level LOS between two NPCs before NPC-vs-NPC combat acquisition
/// or ally assist so actors behind solid dungeon rock, floors, or closed doors do not
/// omni-aggro. When `phys` is loaded, uses the 3D static geometry raycast directly so open
/// outdoor elevation differences still engage; headless callers without physics fall back to
/// [`ally_has_clear_assist_los`].
pub(crate) fn npc_combat_has_clear_los(
    phys: Option<&mut PhysState>,
    from_pos: [f32; 3],
    to_pos: [f32; 3],
) -> bool {
    if !(from_pos.iter().all(|v| v.is_finite()) && to_pos.iter().all(|v| v.is_finite())) {
        return false;
    }
    match phys {
        Some(p) => actor_has_clear_los(Some(p), from_pos, to_pos),
        None => ally_has_clear_assist_los(None, from_pos, to_pos),
    }
}

fn actor_has_clear_los(
    phys: Option<&mut PhysState>,
    victim_pos: [f32; 3],
    ally_pos: [f32; 3],
) -> bool {
    let from = [victim_pos[0], victim_pos[1], victim_pos[2] + 48.0];
    let to = [ally_pos[0], ally_pos[1], ally_pos[2] + 48.0];
    let delta = [to[0] - from[0], to[1] - from[1], to[2] - from[2]];
    let dist = (delta[0] * delta[0] + delta[1] * delta[1] + delta[2] * delta[2]).sqrt();
    if !dist.is_finite() {
        return false;
    }
    if dist <= 8.0 {
        return true;
    }
    let Some(p) = phys else {
        return dist <= 220.0;
    };
    let unit = [delta[0] / dist, delta[1] / dist, delta[2] / dist];
    let filter = fnv_phys::Filter { no_actors: true, ..Default::default() };
    p.ray(from, unit, dist, filter)
        .is_none_or(|hit| hit.distance + 8.0 >= dist)
}

#[cfg(test)]
mod b127_assist_los_tests {
    use super::*;

    #[test]
    fn ally_assist_rejects_different_floors_and_occluded_fallback_distance() {
        assert!(ally_has_clear_assist_los(None, [0.0, 0.0, 0.0], [100.0, 0.0, 0.0]));
        assert!(!ally_has_clear_assist_los(None, [0.0, 0.0, 0.0], [600.0, 0.0, 0.0]));
        assert!(!ally_has_clear_assist_los(None, [0.0, 0.0, 0.0], [100.0, 0.0, 320.0]));
        assert!(!ally_has_clear_assist_los(None, [0.0, 0.0, 0.0], [f32::NAN, 0.0, 0.0]));
        assert!(!ally_has_clear_assist_los(None, [0.0, 0.0, 0.0], [f32::INFINITY, 0.0, 0.0]));
        assert!(npc_combat_has_clear_los(None, [0.0, 0.0, 0.0], [100.0, 0.0, 0.0]));
        assert!(!npc_combat_has_clear_los(None, [0.0, 0.0, 0.0], [1100.0, 0.0, -350.0]));
        assert!(!npc_combat_has_clear_los(None, [f32::NAN, 0.0, 0.0], [100.0, 0.0, 0.0]));
    }

    #[test]
    fn guard_arrest_priority_suppresses_lethal_melee_until_resisted() {
        let guard = FormId(0x00FE_1001);
        let bandit = FormId(0x00FE_1002);

        // (a) Non-zero bounty + !resisted_arrest -> guard lethal melee suppressed.
        assert!(nvf_oblivion::oblivion_combat::should_suppress_guard_lethal_melee(true, true, 20, false));
        // (b) resisted_arrest == true -> guard lethal melee permitted.
        assert!(!nvf_oblivion::oblivion_combat::should_suppress_guard_lethal_melee(true, true, 20, true));
        // (c) Non-guard hostile actor -> unaffected.
        assert!(!nvf_oblivion::oblivion_combat::should_suppress_guard_lethal_melee(true, false, 20, false));
        // Zero bounty -> unaffected.
        assert!(!nvf_oblivion::oblivion_combat::should_suppress_guard_lethal_melee(true, true, 0, false));

        let mut state = OblivionAiSystemState::default();
        state.player_bounty = 20;
        state.npcs.insert(
            guard,
            OblivionNpcAiState {
                form_id: guard,
                is_guard: true,
                combat_target_player: true,
                attack_windup_active: true,
                attack_windup_remaining: 0.25,
                ..Default::default()
            },
        );
        state.npcs.insert(
            bandit,
            OblivionNpcAiState {
                form_id: bandit,
                is_guard: false,
                combat_target_player: true,
                attack_windup_active: true,
                attack_windup_remaining: 0.25,
                ..Default::default()
            },
        );
        state.awareness_player_combat.insert(guard);
        state.awareness_player_combat.insert(bandit);

        suppress_non_resisting_guard_combat(&mut state);
        assert!(!state.awareness_player_combat.contains(&guard));
        assert!(!state.npcs[&guard].combat_target_player);
        assert!(!state.npcs[&guard].attack_windup_active);
        // Non-guard bandit stays hostile.
        assert!(state.awareness_player_combat.contains(&bandit));
        assert!(state.npcs[&bandit].combat_target_player);

        // Once the guard is in resisting_guards, suppression no longer clears combat.
        state.resisting_guards.insert(guard);
        state.awareness_player_combat.insert(guard);
        state.npcs.get_mut(&guard).unwrap().combat_target_player = true;
        suppress_non_resisting_guard_combat(&mut state);
        assert!(state.awareness_player_combat.contains(&guard));
        assert!(state.npcs[&guard].combat_target_player);
    }

    #[test]
    fn hour_change_triggers_package_reevaluation_for_sleep_schedule() {
        let mut last = None;
        assert!(should_reevaluate_packages_for_hour(&mut last, 18.2));
        assert!(!should_reevaluate_packages_for_hour(&mut last, 18.9));
        assert!(should_reevaluate_packages_for_hour(&mut last, 1.0));
        assert!(!should_reevaluate_packages_for_hour(&mut last, 1.5));
        assert!(!should_reevaluate_packages_for_hour(&mut last, f64::NAN));
    }
}
