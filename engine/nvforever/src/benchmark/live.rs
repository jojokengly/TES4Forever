//! Interactive TES4 benchmark. The normal pause/menu remains in force.
//! Renderer-only travel does not deliver gameplay travel or run a save/load.
use super::{
    battle,
    path::{Scene, Suite, Waypoint},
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
use nvf_oblivion::oblivion_options::{
    benchmark::{Look, Request, Session, Timing},
    OblivionOptionsRoot,
};
use nvf_play::{
    doors::Doors,
    main_menu::MenuRoot,
    phys::{cells::PhysCell, LoadCtx, PhysState},
    sim::SimState,
    Travel,
};
use std::{collections::VecDeque, time::Instant};

#[derive(Resource, Default)]
pub(crate) struct RenderTravel(pub Option<Travel>);

#[derive(Resource, Default)]
struct Driver {
    run: Option<Run>,
    original: Option<Residents>,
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
        .add_systems(PostUpdate, present.before(TransformSystems::Propagate))
        .add_systems(
            PostUpdate,
            hide_player.before(bevy::camera::visibility::VisibilitySystems::VisibilityPropagate),
        );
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
    script: Res<'w, nvf_play::script::ScriptState>,
    phys: Res<'w, PhysState>,
    play: Res<'w, nvf_play::PlayWorld>,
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
        };
        self.streamer.fade_secs = 0.;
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

    fn enter(&mut self, look: Look, scene: &Scene, current: Graphics) -> Result<(), String> {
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
        let rt = self.script.rt.as_ref().ok_or("Game unavailable")?;
        let mut actors = Residents::benchmark(
            &self.world,
            &self.sim,
            rt.game.data,
            Clock {
                hour: Some(scene.hour),
                days_passed: Some(scene.day),
                rate: 0.,
            },
            self.args.npc_speed,
        )?;
        if let Some(spot) = scene.battle.as_ref().and_then(|_| scene.player_spot()) {
            let location = nvf_play::Location {
                world: to,
                interior,
            };
            let mut phys = self.phys.staged_like(&self.play.0, location);
            let ctx = LoadCtx {
                d: &self.play.0,
                sim: &self.sim,
                data: None,
            };
            let (gx, gy) = fnv_world::cell_of(spot.x, spot.y);
            for x in gx - 1..=gx + 1 {
                for y in gy - 1..=gy + 1 {
                    phys.load(&ctx, PhysCell::Exterior(x, y));
                }
            }
            let game = actors.own_game().ok_or("Missing benchmark game")?;
            let groups = battle::groups(scene);
            let (_, targets) =
                nvf_play::stress::stage_in_game(game, &phys, &groups, battle::STAGING)?;
            if targets != groups.iter().map(|g| g.count).sum::<usize>() {
                return Err("Incomplete battle staging".into());
            }
            game.toggles.actors_ai_off = true;
        }
        self.commands.queue(move |w: &mut World| {
            if let Some(mut old) = w.remove_resource::<Residents>() {
                old.clear_pilot_draws(w);
                let mut driver = w.resource_mut::<Driver>();
                if driver.original.is_none() {
                    driver.original = Some(old);
                }
            }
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
        Ok(())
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
        self.commands.queue(|w: &mut World| {
            if let Some(original) = w.resource_mut::<Driver>().original.take() {
                if let Some(mut old) = w.remove_resource::<Residents>() {
                    old.clear_pilot_draws(w);
                }
                w.insert_resource(original);
            }
        });
    }
}

fn drive(
    mut session: ResMut<Session>,
    mut driver: ResMut<Driver>,
    mut ctx: Context,
    mut residents: Option<ResMut<Residents>>,
    paused: Res<nvf_play::pause::Paused>,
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
        if session.cancel || !paused.0 {
            return Ok(Some("Benchmark cancelled".into()));
        }
        let Some((look, scene)) = run.queue.front() else {
            return Ok(Some(run.summary()));
        };
        if run.entering {
            ctx.enter(*look, scene, run.graphics)?;
            run.entering = false;
            run.gate = ctx.gate.frames();
            run.view = scene.waypoints[0];
            run.time = Timing::default();
            run.released = false;
            run.last = Instant::now();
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
            if let Some(game) = residents.as_deref_mut().and_then(Residents::own_game) {
                game.toggles.actors_ai_off = false;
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
