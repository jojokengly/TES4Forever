//! Data-driven dynamic clutter physics showcase staging for benchmark scenes.
//!
//! Spawns real load-order clutter references via `Game::create_at` (automatically drawn
//! by `nvf_play::dropped` and simulated as real dynamic Havok/Rapier rigid bodies by
//! `nvf_play::phys`) and fires scheduled radial impulses during `Phase::Measuring`.

use super::path::{ImpulseBlast, PhysicsShowcase, Scene, Spot};
use super::runtime::{Phase, Runtime};
use bevy::prelude::*;
use fnv_phys::{layers, Filter, RadialFalloff};
use fnv_sim::FormId;
use nvf_play::free_cam::FreeCam;
use nvf_play::phys::PhysState;
use nvf_play::player::Player;
use nvf_play::script::{with_world, ScriptState};
use nvf_play::sim::SimState;

const CELL: f32 = 4096.0;

#[derive(Debug, Clone)]
pub(super) struct StagedPhysics {
    pub spawned: Vec<FormId>,
    next_impulse_at: Vec<Option<f64>>,
    impulses_fired: u32,
}

fn resolve_ground_z(phys: &mut PhysState, x: f32, y: f32, explicit_z: Option<f32>, z_offset: f32) -> Option<f32> {
    if let Some(z) = explicit_z {
        return Some(z + z_offset);
    }
    if let Some(tz) = phys.terrain_z(x, y) {
        return Some(tz + z_offset);
    }
    let filter = Filter {
        no_actors: true,
        no_dynamic: true,
        exclude_layers: layers::object_ignores().union(layers::actor_volumes()),
        ..Default::default()
    };
    phys.ray([x, y, 20_000.0], [0.0, 0.0, -1.0], 40_000.0, filter)
        .map(|h| h.point[2] + z_offset)
}

fn stage_showcase(
    rt: &mut nvf_play::script::Runtime,
    sim: &mut SimState,
    phys: &mut PhysState,
    showcase: &PhysicsShowcase,
) -> Result<StagedPhysics, String> {
    with_world(rt, sim, |rt| {
        let g = &mut rt.game;
        let refs = g.world.placed;
        let world = phys.worldspace;
        // Validate every base before creating anything.
        let mut bases = Vec::with_capacity(showcase.stacks.len());
        for (i, st) in showcase.stacks.iter().enumerate() {
            let base = fnv_game::runner::resolve(g, &st.base)
                .map_err(|e| format!("stack {}: {e}", i + 1))?;
            bases.push(base);
        }
        let mut spawned = Vec::new();
        for (st, &base) in showcase.stacks.iter().zip(&bases) {
            let half_x = (st.cols.saturating_sub(1) as f32) * st.spacing_xy * 0.5;
            let half_y = (st.rows.saturating_sub(1) as f32) * st.spacing_xy * 0.5;
            for layer in 0..st.layers {
                for row in 0..st.rows {
                    for col in 0..st.cols {
                        let px = st.x - half_x + col as f32 * st.spacing_xy;
                        let py = st.y - half_y + row as f32 * st.spacing_xy;
                        let base_z = resolve_ground_z(phys, px, py, st.z, st.z_offset)
                            .ok_or_else(|| format!("no ground under clutter stack {} at ({px:.0}, {py:.0})", st.base))?;
                        let pz = base_z + layer as f32 * st.spacing_z;
                        let rot_z = (layer as f32 * 0.5 + row as f32 + col as f32) * st.rot_z_step;
                        let cell = if matches!(phys.space, nvf_play::phys::cells::Space::Interior(_)) {
                            g.world.peek(FormId::PLAYER_REF).and_then(|s| s.cell)
                        } else {
                            let (cx, cy) = ((px / CELL).floor() as i32, (py / CELL).floor() as i32);
                            refs.world_grid.get(&FormId(world)).and_then(|w| w.get(&(cx, cy))).copied()
                        };
                        let fid = g.create_at(base, cell, [px, py, pz], [0.0, 0.0, rot_z])?;
                        spawned.push(fid);
                    }
                }
            }
        }
        let next_impulse_at = showcase
            .impulses
            .iter()
            .map(|imp| Some(f64::from(imp.at_secs)))
            .collect();
        crate::__nvf_fast_log_info!(
            "benchmark physics: staged {} dynamic clutter objects across {} stacks ({} scheduled impulse(s))",
            spawned.len(),
            showcase.stacks.len(),
            showcase.impulses.len()
        );
        Ok(StagedPhysics {
            spawned,
            next_impulse_at,
            impulses_fired: 0,
        })
    })
}

fn fire_impulse(phys: &mut PhysState, imp: &ImpulseBlast) -> fnv_phys::RadialImpulseReport {
    let z = resolve_ground_z(phys, imp.x, imp.y, imp.z, imp.z_offset).unwrap_or(imp.z_offset);
    let hit = phys.codemod_apply_radial_impulse(
        [imp.x, imp.y, z],
        imp.radius,
        imp.force,
        RadialFalloff::Linear,
        imp.upward_lift,
        false,
    );
    crate::__nvf_fast_log_info!(
        "benchmark physics: radial impulse at ({:.0}, {:.0}, {z:.0}) r={:.0} f={:.0} lift={:.0} -> {} rigid bodies hit",
        imp.x, imp.y, imp.radius, imp.force, imp.upward_lift, hit.rigid_bodies_hit
    );
    hit
}

fn land(phys: &mut PhysState, player: &mut Player, spot: Spot) {
    match nvf_play::stress::land_player(phys, player, [spot.x, spot.y]) {
        Some(z) => crate::__nvf_fast_log_info!("benchmark physics: the player stands at ({:.0}, {:.0}, {z:.0})", spot.x, spot.y),
        None => crate::__nvf_fast_log_warn!("benchmark physics: no ground under player spot ({:.0}, {:.0})", spot.x, spot.y),
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn drive(
    mut run: ResMut<Runtime>,
    script: Option<ResMut<ScriptState>>,
    mut sim: Option<ResMut<SimState>>,
    phys: Option<ResMut<PhysState>>,
    player: Option<ResMut<Player>>,
    free: Option<ResMut<FreeCam>>,
    mut exit: MessageWriter<AppExit>,
    mut staged: Local<Option<StagedPhysics>>,
    mut clock_set: Local<bool>,
) {
    if run.done() {
        return;
    }
    let Some(mut script) = script else { return };
    let off = script.off.clone();
    let Some(rt) = script.rt.as_mut() else {
        if run.phase != Phase::Loading {
            let why = off.unwrap_or_else(|| "they did not start".into());
            run.fail(&mut exit, format!("physics: the game's scripts are not running ({why})"));
        }
        return;
    };
    rt.game.toggles.detection_off = true;
    rt.game.ui.camera.menus_hidden = true;
    if !*clock_set {
        if let Some(sim) = sim.as_mut() {
            *clock_set = true;
            let hour = run.scene().hour;
            if let Some((id, _)) = sim.world.forms.global_by_edid(fnv_sim::clock::GAME_HOUR) {
                if let Err(e) = sim.world.set_global(id, hour) {
                    crate::__nvf_fast_log_warn!("benchmark physics: game clock: {e}");
                }
            }
        }
    }
    if let Some(mut free) = free {
        if !free.on && rt.game.ui.camera.fly_toggles.is_empty() {
            rt.game.ui.camera.fly_toggles.push(0);
        }
        if free.on {
            free.scripted = true;
            let p = run.view;
            free.pos = crate::world::game_to_bevy().transform_point(Vec3::new(p.x, p.y, p.z));
            free.yaw = -p.yaw.to_radians();
            free.pitch = p.pitch.to_radians();
        }
    }
    let scene: Scene = run.scene().clone();
    let Some(showcase) = scene.physics.as_ref() else {
        return;
    };
    match run.phase {
        Phase::Warmup(_) if staged.is_none() => {
            let (Some(mut sim), Some(mut phys)) = (sim, phys) else {
                run.fail(&mut exit, "physics: the play mode's world is not running".into());
                return;
            };
            if let (Some(spot), Some(mut player)) = (scene.player_spot(), player) {
                land(&mut phys, &mut player, spot);
            }
            match stage_showcase(rt, &mut sim, &mut phys, showcase) {
                Ok(s) => {
                    run.physics_ready = true;
                    *staged = Some(s);
                }
                Err(e) => run.fail_or_skip(&mut exit, format!("physics {e}")),
            }
        }
        Phase::Measuring { start, .. } => {
            let elapsed = start.elapsed().as_secs_f64();
            if let (Some(st), Some(mut phys)) = (staged.as_mut(), phys) {
                for (i, imp) in showcase.impulses.iter().enumerate() {
                    if let Some(due) = st.next_impulse_at.get_mut(i) {
                        if let Some(t) = *due {
                            if elapsed >= t {
                                fire_impulse(&mut phys, imp);
                                st.impulses_fired += 1;
                                *due = imp.repeat_secs.map(|r| t + f64::from(r));
                            }
                        }
                    }
                }
            }
        }
        Phase::Drain { .. } => {
            if let Some(st) = staged.as_ref() {
                crate::__nvf_fast_log_info!(
                    "benchmark physics: measuring ended ({} objects staged, {} impulse(s) fired)",
                    st.spawned.len(),
                    st.impulses_fired
                );
            }
        }
        _ => {}
    }
}
