//! Interactive TES4 benchmark running live AI, combat, magic, physics, and wind
//! against transactionally swapped disposable world resources with strict save isolation.
use super::{
    battle,
    path::{ImpulseBlast, PhysicsShowcase, Scene, Suite, Waypoint},
    report, runtime, validate_scene,
};
use crate::{
    fly::{FlyCam, WorldCamera},
    graphics::{Graphics, Preset},
    residents::{Clock, Residents},
    sky::SkyState,
    world::{Streamer, WorldData},
};
use bevy::{ecs::system::SystemParam, prelude::*};
use fnv_phys::{layers, Filter, RadialFalloff};
use fnv_sim::FormId;
use nvf_oblivion::oblivion_options::{
    benchmark::{Look, Request, Session, Timing},
    OblivionOptionsRoot,
};
use nvf_play::{
    doors::Doors,
    main_menu::MenuRoot,
    phys::{cells::PhysCell, LoadCtx, PhysState},
    sim::SimState,
    Location, PlayState, Travel,
};
use std::{collections::VecDeque, time::Instant};

const CELL_SIZE: f32 = 4096.0;

#[derive(Resource, Default)]
pub(crate) struct RenderTravel(pub Option<Travel>);

#[derive(Resource, Default)]
struct Driver {
    run: Option<Run>,
    original: Option<OriginalWorld>,
}

/// Snapshot of the player's live world resources stashed for the duration of an
/// interactive benchmark and restored verbatim on finish or `Esc` cancel.
struct OriginalWorld {
    residents: Residents,
    game: Option<fnv_game::Game<'static>>,
    sim: Option<SimState>,
    phys: Option<PhysState>,
    oblivion_ai: Option<nvf_oblivion::ai::OblivionAiSystemState>,
    magic_rt: Option<nvf_oblivion::oblivion_magic::OblivionMagicRuntime>,
    magic_effects: Option<nvf_oblivion::oblivion_magic::OblivionMagicActorEffects>,
    fighters: Option<crate::npc_combat::Fighters>,
    location: Option<Location>,
}

struct Run {
    world: u32,
    interior: Option<u32>,
    transform: Transform,
    yaw: f32,
    pitch: f32,
    sky: SkyState,
    graphics: Graphics,
    fade: f32,
    doors: Doors,
    queue: VecDeque<(Look, Scene)>,
    entering: bool,
    view: Waypoint,
    time: Timing,
    released: bool,
    last: Instant,
    gate: u32,
    results: Vec<Sample>,
    next_impulse_at: Vec<Option<f64>>,
}

#[derive(serde::Serialize)]
struct Sample {
    scene: String,
    preset: String,
    stats: report::Stats,
    frame_ns: Vec<u64>,
}

impl Run {
    fn summary(&self) -> String {
        let mut lines = Vec::new();
        for look in ["Current", "Vanilla", "Enhanced"] {
            let stats = report::Stats::from_frames(
                self.results
                    .iter()
                    .filter(|r| r.preset == look)
                    .flat_map(|r| r.frame_ns.iter().copied()),
            );
            if let (Some(avg), Some(low), Some(tail)) =
                (stats.avg_fps, stats.low_1_fps, stats.low_0_1_fps)
            {
                lines.push(format!(
                    "{look}   {avg:.1} FPS   1% low {low:.1}   0.1% low {tail:.1}   p99 {:.1} ms",
                    stats.p99_ms
                ));
            }
        }
        match self.export() {
            Ok(folder) => lines.push(format!("benchmarks/{folder}/live.json")),
            Err(e) => lines.push(format!("Report unavailable — {e}")),
        }
        lines.join("\n")
    }

    fn export(&self) -> Result<String, String> {
        let folder = format!("live-{}", uuid::Uuid::new_v4());
        let out = fnv_install::EngineHome::default_root()
            .ok_or("no engine home")?
            .join("benchmarks")
            .join(&folder);
        fnv_install::guard_write(&out, None).map_err(|e| e.to_string())?;
        std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
        report::write_json(&out.join("live.json"), &self.results)?;
        Ok(folder)
    }
}

fn resolve_ground_z(
    phys: &mut PhysState,
    x: f32,
    y: f32,
    explicit_z: Option<f32>,
    z_offset: f32,
) -> Option<f32> {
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

fn stage_live_physics(
    game: &mut fnv_game::Game<'static>,
    phys: &mut PhysState,
    showcase: &PhysicsShowcase,
) -> Result<Vec<Option<f64>>, String> {
    let refs = game.world.placed;
    let world = phys.worldspace;
    let mut bases = Vec::with_capacity(showcase.stacks.len());
    for (i, st) in showcase.stacks.iter().enumerate() {
        let base = fnv_game::runner::resolve(game, &st.base)
            .map_err(|e| format!("stack {}: {e}", i + 1))?;
        bases.push(base);
    }
    for (st, &base) in showcase.stacks.iter().zip(&bases) {
        let half_x = (st.cols.saturating_sub(1) as f32) * st.spacing_xy * 0.5;
        let half_y = (st.rows.saturating_sub(1) as f32) * st.spacing_xy * 0.5;
        for layer in 0..st.layers {
            for row in 0..st.rows {
                for col in 0..st.cols {
                    let px = st.x - half_x + col as f32 * st.spacing_xy;
                    let py = st.y - half_y + row as f32 * st.spacing_xy;
                    let base_z = resolve_ground_z(phys, px, py, st.z, st.z_offset).ok_or_else(
                        || format!("no ground under clutter stack {} at ({px:.0}, {py:.0})", st.base),
                    )?;
                    let pz = base_z + layer as f32 * st.spacing_z;
                    let rot_z = (layer as f32 * 0.5 + row as f32 + col as f32) * st.rot_z_step;
                    let cell = if matches!(phys.space, nvf_play::phys::cells::Space::Interior(_)) {
                        game.world.peek(FormId::PLAYER_REF).and_then(|s| s.cell)
                    } else {
                        let (cx, cy) = (
                            (px / CELL_SIZE).floor() as i32,
                            (py / CELL_SIZE).floor() as i32,
                        );
                        refs.world_grid
                            .get(&FormId(world))
                            .and_then(|w| w.get(&(cx, cy)))
                            .copied()
                    };
                    let _ = game.create_at(base, cell, [px, py, pz], [0.0, 0.0, rot_z])?;
                }
            }
        }
    }
    Ok(showcase
        .impulses
        .iter()
        .map(|imp| Some(f64::from(imp.at_secs)))
        .collect())
}

fn fire_live_impulse(phys: &mut PhysState, imp: &ImpulseBlast) {
    let z = resolve_ground_z(phys, imp.x, imp.y, imp.z, imp.z_offset).unwrap_or(imp.z_offset);
    let _ = phys.codemod_apply_radial_impulse(
        [imp.x, imp.y, z],
        imp.radius,
        imp.force,
        RadialFalloff::Linear,
        imp.upward_lift,
        false,
    );
}

pub(crate) fn install(app: &mut App) {
    app.init_resource::<Session>()
        .init_resource::<Driver>()
        .init_resource::<RenderTravel>()
        .add_systems(
            PreUpdate,
            nvf_oblivion::oblivion_options::benchmark::cancel.after(bevy::input::InputSystems),
        )
        .add_systems(
            Update,
            drive
                .run_if(|session: Res<Session>| session.active)
                .after(crate::worldspace::switch)
                .before(crate::world::travel)
                .before(crate::residents::drive),
        )
        .add_systems(
            Update,
            suppress_player_controls
                .run_if(|session: Res<Session>| session.active)
                .after(nvf_play::PlaySet::Input)
                .before(nvf_play::PlaySet::Physics),
        )
        .add_systems(PostUpdate, present.before(TransformSystems::Propagate))
        .add_systems(
            PostUpdate,
            hide_player.before(bevy::camera::visibility::VisibilitySystems::VisibilityPropagate),
        );
}

fn suppress_player_controls(mut controls: Option<ResMut<nvf_play::player::Controls>>) {
    if let Some(c) = controls.as_deref_mut() {
        *c = Default::default();
    }
}

#[derive(SystemParam)]
struct Context<'w, 's> {
    commands: Commands<'w, 's>,
    world: ResMut<'w, WorldData>,
    sky: ResMut<'w, SkyState>,
    lod: ResMut<'w, crate::lod::LodState>,
    water: ResMut<'w, crate::water::DistantWater>,
    entities: Query<'w, 's, Entity, crate::worldspace::SkyEntity>,
    data: Res<'w, nvf_assets::GameData>,
    args: Res<'w, crate::Args>,
    graphics: ResMut<'w, Graphics>,
    streamer: ResMut<'w, Streamer>,
    doors: ResMut<'w, Doors>,
    camera: Query<'w, 's, (&'static mut Transform, &'static mut FlyCam), WorldCamera>,
    travel: ResMut<'w, RenderTravel>,
    gate: Res<'w, crate::pipeline_gate::PipelineGate>,
    sim: Res<'w, SimState>,
    script: ResMut<'w, nvf_play::script::ScriptState>,
    phys: ResMut<'w, PhysState>,
    play: Res<'w, nvf_play::PlayWorld>,
    paused: ResMut<'w, nvf_play::pause::Paused>,
    next_play_state: ResMut<'w, NextState<PlayState>>,
}

impl Context<'_, '_> {
    fn begin(&mut self, request: Request) -> Result<Run, String> {
        nvf_oblivion::oblivion_options::benchmark::check_master(self.args.data())?;
        let scenes = Suite::select(request.selection, None)?.scenes;
        let looks = if request.look == Look::Both {
            vec![Look::Vanilla, Look::Enhanced]
        } else {
            vec![request.look]
        };
        let queue: VecDeque<_> = looks
            .into_iter()
            .flat_map(|look| scenes.iter().cloned().map(move |scene| (look, scene)))
            .collect();
        let view = queue.front().ok_or("No scenes")?.1.waypoints[0];
        let (camera, fly) = self.camera.single().map_err(|e| e.to_string())?;
        if self.script.rt.is_none() {
            return Err("Game records are still loading".into());
        }
        let run = Run {
            world: self.world.world,
            interior: self.streamer.interior,
            transform: *camera,
            yaw: fly.yaw,
            pitch: fly.pitch,
            sky: self.sky.clone(),
            graphics: *self.graphics,
            doors: std::mem::take(&mut *self.doors),
            fade: self.streamer.fade_secs,
            queue,
            entering: true,
            view,
            time: Timing::default(),
            released: false,
            last: Instant::now(),
            gate: 0,
            results: Vec::new(),
            next_impulse_at: Vec::new(),
        };
        self.streamer.fade_secs = 0.;
        // Unpause into live `PlayState::Playing` so `Time<Virtual>`, tree wind,
        // locomotion, AI, combat, magic, and physics all advance live while
        // `Session::active` keeps saves/INI and player controls strictly isolated.
        self.paused.0 = false;
        self.next_play_state.set(PlayState::Playing);
        Ok(run)
    }

    fn switch(
        &mut self,
        to: u32,
        make_sky: impl FnOnce(&WorldData, &SkyState) -> Result<SkyState, String>,
    ) -> Result<(), String> {
        crate::worldspace::switch_to(
            &mut self.commands,
            to,
            &mut self.world,
            &mut self.sky,
            &mut self.lod,
            &mut self.water,
            &self.entities,
            &self.data,
            &self.args,
            false,
            make_sky,
        )
    }

    fn enter(&mut self, look: Look, scene: &Scene, current: Graphics) -> Result<Vec<Option<f64>>, String> {
        let to = self
            .world
            .index
            .world_by_name(&scene.world)
            .ok_or("Missing scene world")?
            .form_id;
        let interior = self
            .world
            .index
            .cell_by_name(&scene.cell)
            .filter(|c| c.world.is_none())
            .map(|c| c.form_id);
        let day = self.args.sky_day;
        // Validate before replacing the sky. switch_to's non-strict mode permits
        // the same optional LOD generator fallback as ordinary door travel.
        let previous = self.world.world;
        self.world.set_world(to);
        let result = validate_scene(&self.world, scene)
            .and_then(|()| runtime::scene_sky(&self.world, &self.sky, scene, None, day));
        self.world.set_world(previous);
        let sky = result?;
        self.switch(to, |_, _| Ok(sky))?;
        *self.graphics = match look {
            Look::Vanilla => Graphics::preset(Preset::Vanilla),
            Look::Enhanced => Graphics::preset(Preset::Enhanced),
            _ => current,
        };
        let game_data = self.script.rt.as_ref().ok_or("Game unavailable")?.game.data;
        let mut bench_sim = nvf_play::live_benchmark::disposable_sim(&self.sim);
        let mut bench_game = nvf_play::live_benchmark::disposable_game(&bench_sim, game_data);
        bench_game.toggles.actors_ai_off = true;
        let location = Location {
            world: to,
            interior,
        };
        let mut bench_phys = self.phys.staged_like(&self.play.0, location);
        let ctx = LoadCtx {
            d: &self.play.0,
            sim: &bench_sim,
            data: None,
        };
        let anchor = scene
            .player_spot()
            .map(|s| (s.x, s.y))
            .unwrap_or((scene.waypoints[0].x, scene.waypoints[0].y));
        if let Some(cell) = interior {
            bench_phys.load(&ctx, PhysCell::Interior(cell));
        } else {
            let (gx, gy) = fnv_world::cell_of(anchor.0, anchor.1);
            for x in gx - 1..=gx + 1 {
                for y in gy - 1..=gy + 1 {
                    bench_phys.load(&ctx, PhysCell::Exterior(x, y));
                }
            }
        }
        if scene.battle.is_some() {
            let groups = battle::groups(scene);
            let (_, targets) =
                nvf_play::stress::stage_in_game(&mut bench_game, &bench_phys, &groups, battle::STAGING)?;
            if targets != groups.iter().map(|g| g.count).sum::<usize>() {
                return Err("Incomplete battle staging".into());
            }
        }
        let next_impulse_at = if let Some(showcase) = scene.physics.as_ref() {
            stage_live_physics(&mut bench_game, &mut bench_phys, showcase)?
        } else {
            Vec::new()
        };
        // Copy staged world mutations into the live disposable `SimState` so `with_world`
        // and `Residents` see every staged battle actor and clutter object, then stamp the
        // scene's clock onto the final staged world (working identically whether launched
        // from a fresh game or a loaded save with `restored_from_save = true`).
        std::mem::swap(&mut bench_sim.world, &mut bench_game.world);
        nvf_play::live_benchmark::apply_scene_clock(&mut bench_sim.world, scene.hour, scene.day);
        nvf_play::live_benchmark::apply_scene_clock(&mut bench_game.world, scene.hour, scene.day);
        let actors = Residents::build_with_refs(
            &self.world,
            &["all".into()],
            Clock {
                hour: Some(scene.hour),
                days_passed: Some(scene.day),
                rate: 0.,
            },
            self.args.npc_speed,
            true,
            bench_sim.refs,
        )?;
        self.commands.queue(move |w: &mut World| {
            let need_stash = w.resource::<Driver>().original.is_none();
            if need_stash {
                let mut old_res = w.remove_resource::<Residents>();
                if let Some(r) = old_res.as_mut() {
                    r.clear_pilot_draws(w);
                }
                let old_game = w
                    .get_resource_mut::<nvf_play::script::ScriptState>()
                    .and_then(|mut s| s.rt.as_mut().map(|rt| std::mem::replace(&mut rt.game, bench_game)));
                let old_sim = w.remove_resource::<SimState>();
                let old_phys = w.remove_resource::<PhysState>();
                let old_ai = w.remove_resource::<nvf_oblivion::ai::OblivionAiSystemState>();
                let magic_data = w
                    .get_resource::<nvf_oblivion::oblivion_magic::OblivionMagicRuntime>()
                    .and_then(|m| m.data.clone());
                let old_magic_rt = w.remove_resource::<nvf_oblivion::oblivion_magic::OblivionMagicRuntime>();
                let old_magic_effects =
                    w.remove_resource::<nvf_oblivion::oblivion_magic::OblivionMagicActorEffects>();
                let old_fighters = w.remove_resource::<crate::npc_combat::Fighters>();
                let old_location = w.remove_resource::<Location>();
                if let Some(residents) = old_res {
                    w.resource_mut::<Driver>().original = Some(OriginalWorld {
                        residents,
                        game: old_game,
                        sim: old_sim,
                        phys: old_phys,
                        oblivion_ai: old_ai,
                        magic_rt: old_magic_rt,
                        magic_effects: old_magic_effects,
                        fighters: old_fighters,
                        location: old_location,
                    });
                }
                w.insert_resource(nvf_oblivion::oblivion_magic::OblivionMagicRuntime {
                    data: magic_data,
                    load_attempted: true,
                    ..Default::default()
                });
            } else {
                if let Some(mut old_res) = w.remove_resource::<Residents>() {
                    old_res.clear_pilot_draws(w);
                }
                if let Some(mut s) = w.get_resource_mut::<nvf_play::script::ScriptState>() {
                    if let Some(rt) = s.rt.as_mut() {
                        rt.game = bench_game;
                    }
                }
                let magic_data = w
                    .get_resource::<nvf_oblivion::oblivion_magic::OblivionMagicRuntime>()
                    .and_then(|m| m.data.clone());
                w.insert_resource(nvf_oblivion::oblivion_magic::OblivionMagicRuntime {
                    data: magic_data,
                    load_attempted: true,
                    ..Default::default()
                });
            }
            w.insert_resource(bench_sim);
            w.insert_resource(bench_phys);
            w.insert_resource(nvf_oblivion::ai::OblivionAiSystemState::default());
            w.insert_resource(nvf_oblivion::oblivion_magic::OblivionMagicActorEffects::default());
            w.insert_resource(crate::npc_combat::Fighters::default());
            w.insert_resource(location);
            w.insert_resource(actors);
        });
        let key = scene.waypoints[0];
        self.travel.0 = Some(Travel {
            world: interior.is_none().then_some(to),
            interior,
            feet: [key.x, key.y, key.z],
            heading_deg: key.yaw,
            pitch_deg: Some(key.pitch),
        });
        Ok(next_impulse_at)
    }

    fn restore(&mut self, run: Run) {
        let _ = self.switch(run.world, |_, _| Ok(run.sky));
        *self.graphics = run.graphics;
        *self.doors = run.doors;
        self.streamer.fade_secs = run.fade;
        if let Ok((mut camera, mut fly)) = self.camera.single_mut() {
            *camera = run.transform;
            fly.yaw = run.yaw;
            fly.pitch = run.pitch;
        }
        let p = crate::world::bevy_to_game(run.transform.translation);
        self.travel.0 = Some(Travel {
            world: run.interior.is_none().then_some(run.world),
            interior: run.interior,
            feet: p.to_array(),
            heading_deg: -run.yaw.to_degrees(),
            pitch_deg: Some(run.pitch.to_degrees()),
        });
        self.paused.0 = true;
        self.next_play_state.set(PlayState::Menu);
        self.commands.queue(|w: &mut World| {
            if let Some(original) = w.resource_mut::<Driver>().original.take() {
                if let Some(mut old) = w.remove_resource::<Residents>() {
                    old.clear_pilot_draws(w);
                }
                if let (Some(orig_game), Some(mut s)) = (
                    original.game,
                    w.get_resource_mut::<nvf_play::script::ScriptState>(),
                ) {
                    if let Some(rt) = s.rt.as_mut() {
                        rt.game = orig_game;
                    }
                }
                if let Some(sim) = original.sim {
                    w.insert_resource(sim);
                }
                if let Some(phys) = original.phys {
                    w.insert_resource(phys);
                }
                if let Some(ai) = original.oblivion_ai {
                    w.insert_resource(ai);
                }
                if let Some(magic_rt) = original.magic_rt {
                    w.insert_resource(magic_rt);
                }
                if let Some(magic_effects) = original.magic_effects {
                    w.insert_resource(magic_effects);
                }
                if let Some(fighters) = original.fighters {
                    w.insert_resource(fighters);
                }
                if let Some(location) = original.location {
                    w.insert_resource(location);
                }
                w.insert_resource(original.residents);
            }
        });
    }
}

fn drive(
    mut session: ResMut<Session>,
    mut driver: ResMut<Driver>,
    mut ctx: Context,
    residents: Option<Res<Residents>>,
) {
    if let Some(request) = session.request.take() {
        if residents.is_none() {
            session.finish("Enable residents to run this benchmark".into());
            return;
        }
        match ctx.begin(request) {
            Ok(run) => driver.run = Some(run),
            Err(e) => {
                session.finish(e);
                return;
            }
        }
    }
    let Some(run) = driver.run.as_mut() else {
        return;
    };
    let result = (|| -> Result<Option<String>, String> {
        if session.cancel {
            return Ok(Some("Benchmark cancelled".into()));
        }
        let Some((look, scene)) = run.queue.front() else {
            return Ok(Some(run.summary()));
        };
        if run.entering {
            let next_impulse_at = ctx.enter(*look, scene, run.graphics)?;
            run.entering = false;
            run.gate = ctx.gate.frames();
            run.view = scene.waypoints[0];
            run.time = Timing::default();
            run.released = false;
            run.last = Instant::now();
            run.next_impulse_at = next_impulse_at;
            return Ok(None);
        }
        let now = Instant::now();
        let delta = now.duration_since(run.last);
        run.last = now;
        let ready = ctx.streamer.settled
            && ctx.gate.frames().saturating_sub(run.gate) >= 2
            && ctx.gate.busy() == 0;
        let finished = run
            .time
            .step(delta, ready, scene.warmup_secs, scene.duration())?;
        if !run.released && !run.time.frames.is_empty() {
            run.released = true;
            if let Some(rt) = ctx.script.rt.as_mut() {
                rt.game.toggles.actors_ai_off = false;
            }
        }
        if run.released {
            if let Some(showcase) = scene.physics.as_ref() {
                for (i, imp) in showcase.impulses.iter().enumerate() {
                    if let Some(due) = run.next_impulse_at.get_mut(i) {
                        if let Some(t) = *due {
                            if run.time.elapsed >= t {
                                fire_live_impulse(&mut ctx.phys, imp);
                                *due = imp.repeat_secs.map(|r| t + f64::from(r));
                            }
                        }
                    }
                }
            }
        }
        run.view = scene.pose(run.time.elapsed);
        if finished {
            let stats = report::Stats::from_frames(run.time.frames.iter().copied());
            run.results.push(Sample {
                scene: scene.id.clone(),
                preset: format!("{look:?}"),
                stats,
                frame_ns: std::mem::take(&mut run.time.frames),
            });
            run.queue.pop_front();
            run.entering = true;
        }
        Ok(None)
    })();
    let message = match result {
        Ok(None) => return,
        Ok(Some(m)) | Err(m) => m,
    };
    if let Some(run) = driver.run.take() {
        ctx.restore(run);
    }
    session.finish(message);
}

fn hide_player(
    driver: Res<Driver>,
    player: Option<Res<crate::player_body::PlayerBody>>,
    mut visibility: Query<&mut Visibility>,
    mut previous: Local<std::collections::HashMap<Entity, Visibility>>,
) {
    if driver.run.is_some() {
        if let Some(player) = player {
            for e in player.roots() {
                if let Ok(mut value) = visibility.get_mut(e) {
                    previous.entry(e).or_insert(*value);
                    value.set_if_neq(Visibility::Hidden);
                }
            }
        }
    } else {
        for (e, before) in previous.drain() {
            if let Ok(mut value) = visibility.get_mut(e) {
                *value = before;
            }
        }
    }
}

type MenuNodes<'w, 's> =
    Query<'w, 's, (Entity, &'static mut Node), Or<(With<MenuRoot>, With<OblivionOptionsRoot>)>>;

fn present(
    driver: Res<Driver>,
    mut camera: Query<(&mut Transform, &mut FlyCam), WorldCamera>,
    mut menus: MenuNodes,
    mut hidden: Local<std::collections::HashMap<Entity, Display>>,
) {
    if let Some(run) = &driver.run {
        if let Ok((mut t, mut fly)) = camera.single_mut() {
            runtime::pose(&mut t, &mut fly, run.view);
        }
        for (e, mut node) in &mut menus {
            hidden.entry(e).or_insert(node.display);
            node.display = Display::None;
        }
    } else if !hidden.is_empty() {
        for (e, mut node) in &mut menus {
            if let Some(display) = hidden.remove(&e) {
                node.display = display;
            }
        }
        hidden.clear();
    }
}
