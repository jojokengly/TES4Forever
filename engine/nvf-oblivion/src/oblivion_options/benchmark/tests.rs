use super::*;
use bevy::picking::{
    backend::HitData,
    events::Pointer,
    pointer::{Location, PointerButton, PointerId},
};
use nvf_play_photo::camera_path::{pose_eased, Waypoint};

#[test]
fn catalog_matches_selector_and_finishes_every_camera_path() {
    let catalog: serde_json::Value = serde_json::from_str(CATALOG).unwrap();
    assert_eq!(catalog["schema_version"], 1);
    let scenes = catalog["scenes"].as_array().unwrap();
    assert_eq!(scenes.len() + 1, ROUTES.len());
    for (scene, (id, _)) in scenes.iter().zip(&ROUTES[1..]) {
        assert_eq!(scene["id"], *id);
        assert!(is_tes4(id));
        let keys: Vec<Waypoint> = serde_json::from_value(scene["waypoints"].clone()).unwrap();
        assert_eq!(keys[0].duration_secs, 0.);
        assert!(keys[1..].iter().all(|k| k.duration_secs > 0.));
        let end = keys.iter().map(|p| p.duration_secs).sum::<f64>();
        assert_eq!(pose_eased(&keys, 0.).x, keys[0].x);
        assert_ne!(pose_eased(&keys, end / 2.).x, keys[0].x);
        assert_eq!(pose_eased(&keys, end + 1.).x, keys.last().unwrap().x);
    }
    for other in [
        "all",
        "default",
        "ttw",
        "torture",
        "oblivion-missing",
        "goodsprings-day",
    ] {
        assert!(!is_tes4(other));
    }
}

fn click(world: &mut World, entity: Entity) {
    world.trigger(PointerClick {
        entity,
        pointer: Pointer::new(
            PointerId::Mouse,
            Location {
                target: bevy::camera::NormalizedRenderTarget::None {
                    width: 1280,
                    height: 720,
                },
                position: Vec2::ZERO,
            },
        ),
        button: PointerButton::Primary,
        hit: HitData::new(entity, 0., None, None),
        duration: std::time::Duration::ZERO,
        count: 1,
    });
}

#[test]
fn both_layouts_click_through_options_to_benchmark() {
    for layout in [OblivionUiLayout::Classic, OblivionUiLayout::Remastered] {
        let mut app = App::new();
        app.init_resource::<Assets<Image>>()
            .add_message::<PlayOblivionUiSfx>()
            .init_resource::<Page>();
        let mut state = OblivionOptionsState::default();
        state.open_from(OptionsOrigin::PauseMenu, layout);
        let bsa = OblivionBsaAssets::default();
        let world = app.world_mut();
        match layout {
            OblivionUiLayout::Classic => draw_classic_options(&mut world.commands(), &bsa, &state),
            OblivionUiLayout::Remastered => {
                draw_remastered_options(None, &mut world.commands(), &bsa, &state)
            }
        }
        world.insert_resource(state);
        world.flush();
        let button = world
            .query::<(Entity, &OptBtn)>()
            .iter(world)
            .find(|(_, b)| matches!(b, OptBtn::Bench(Action::Open)))
            .unwrap()
            .0;
        click(world, button);
        let state = world.remove_resource::<OblivionOptionsState>().unwrap();
        assert!(state.bench.open);
        draw(&mut world.commands(), &state.bench, layout, &bsa);
        world.flush();
        assert_eq!(
            world
                .query::<&OptBtn>()
                .iter(world)
                .filter(|b| matches!(b, OptBtn::Bench(_)))
                .count(),
            5
        );
        world.insert_resource(state);
        world.init_resource::<Session>();
        let run = world
            .query::<(Entity, &OptBtn)>()
            .iter(world)
            .find(|(_, btn)| matches!(btn, OptBtn::Bench(Action::Run)))
            .unwrap()
            .0;
        click(world, run);
        assert_eq!(
            world.resource_mut::<Session>().request.take(),
            Some(Request {
                selection: "oblivion",
                look: Look::Current
            })
        );
        assert!(world.resource::<Session>().active);
        world.resource_mut::<Session>().finish("Complete".into());
        app.add_systems(Update, poll);
        app.update();
        let state = app.world().resource::<OblivionOptionsState>();
        assert!(state.open && state.bench.open && !state.bench.running);
        assert_eq!(state.bench.status, "Complete");
        assert_eq!(state.origin, OptionsOrigin::PauseMenu);
    }
}

#[test]
fn t106_request_cycle_completion_and_unavailable_renderer() {
    let mut session = Session::default();
    let mut panel = Panel::default();
    for (id, _) in ROUTES {
        for (_, look) in LOOKS {
            panel.act(Action::Run, Some(&mut session));
            assert_eq!(
                session.request.take(),
                Some(Request {
                    selection: id,
                    look
                })
            );
            assert!(session.active && panel.running);
            panel.act(Action::Run, Some(&mut session));
            assert!(session.request.is_none());
            session.cancel = true;
            session.finish("Cancelled".into());
            assert!(!session.active && !session.cancel);
            panel.running = false;
            panel.act(Action::Graphics, None);
        }
        panel.act(Action::Scene, None);
    }
    assert_eq!((panel.route, panel.look), (0, 0));
    panel.act(Action::Run, None);
    assert!(!panel.running && panel.status.contains("unavailable"));
}

#[test]
fn t106_title_has_no_benchmark() {
    let mut world = World::new();
    world.init_resource::<Page>();
    world.init_resource::<OblivionOptionsState>();
    crate::oblivion_title::spawn(
        &mut world.commands(),
        None,
        &MainMenu::default(),
        None,
        &mut Assets::<Image>::default(),
        false,
    );
    world.flush();
    assert!(!world
        .query::<&SerifLabel>()
        .iter(&world)
        .any(|l| l.text == "Benchmark"));
}

#[test]
fn t106_options_never_start_a_second_executable() {
    assert!(!include_str!("../benchmark.rs").contains("Command::new"));
}

#[test]
fn installed_master_resolves_every_benchmark_input() {
    let Some(root) = std::env::var_os("NVF_OBLIVION_DATA") else {
        return;
    };
    use nvf_play::phys::{cells::PhysCell, LoadCtx, PhysState};
    use nvf_play::stress::{stage_battle, Group, Staging};
    check_master(&Path::new(&root).join("Data")).unwrap();
    let plugins = Box::leak(Box::new([fnv_esm::Plugin::open(
        &Path::new(&root).join("Data/Oblivion.esm"),
    )
    .unwrap()]));
    let lo = Box::leak(Box::new(fnv_esm::LoadOrder::new(plugins).unwrap()));
    let schema = Box::leak(Box::new(
        fnv_esm::Schema::load_dir(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/oblivion"),
        )
        .unwrap(),
    ));
    let index = Box::leak(Box::new(fnv_world::WorldIndex::build(lo, schema)));
    let mut sim = nvf_play::sim::SimState::new_with_mod_roots(lo, schema, index, &[]);
    let mut script = nvf_play::script::ScriptState::over_plugins(plugins);
    let rt = script.rt.as_mut().unwrap();
    let lookup = |sig: &[u8; 4], name: &str| {
        lo.records[0]
            .iter()
            .find_map(|r| {
                if &r.header.sig != sig {
                    return None;
                }
                let fields = fnv_world::fields::Fields::new(r, 0, schema).ok()?;
                fields
                    .string(b"EDID")?
                    .eq_ignore_ascii_case(name)
                    .then_some(r.header.form_id)
            })
            .unwrap_or_else(|| panic!("unresolved {name}"))
    };
    let catalog: serde_json::Value = serde_json::from_str(CATALOG).unwrap();
    for scene in catalog["scenes"].as_array().unwrap() {
        let space = index
            .world_by_name(scene["world"].as_str().unwrap())
            .unwrap();
        let weather = lookup(b"WTHR", scene["weather"].as_str().unwrap());
        assert!(fnv_world::sky::weather(lo, schema, weather).is_some());
        let points: Vec<Waypoint> = serde_json::from_value(scene["waypoints"].clone()).unwrap();
        let cell = scene["cell"].as_str().unwrap();
        if let Some((x, y)) = cell.split_once(',') {
            let first = (x.parse().unwrap(), y.parse().unwrap());
            assert_eq!(first, fnv_world::cell_of(points[0].x, points[0].y));
            let duration = points.iter().map(|p| p.duration_secs).sum::<f64>();
            for frame in 0..=1000 {
                let p = pose_eased(&points, duration * f64::from(frame) / 1000.);
                assert!(space.grid.contains_key(&fnv_world::cell_of(p.x, p.y)));
            }
        } else {
            let room = index.cell_by_name(cell).unwrap();
            assert!(room.world.is_none());
            let placements: Vec<_> = room
                .refs
                .iter()
                .filter_map(|&id| fnv_world::placed::placement(lo, schema, id))
                .collect();
            let lights = placements
                .iter()
                .filter_map(|p| lo.winner(p.base?))
                .filter(|(_, r)| &r.header.sig == b"LIGH")
                .count();
            assert!(lights >= 4);
            for point in &points {
                for (i, v) in [point.x, point.y, point.z].into_iter().enumerate() {
                    assert!(
                        placements.iter().any(|p| p.position[i] <= v)
                            && placements.iter().any(|p| p.position[i] >= v)
                    );
                }
            }
        }
        if let Some(sides) = scene["battle"]["sides"].as_array() {
            let xy = |s: &serde_json::Value| {
                [
                    s["x"].as_f64().unwrap() as f32,
                    s["y"].as_f64().unwrap() as f32,
                ]
            };
            let [x, y] = xy(&scene["battle"]["player"]);
            let play = nvf_play::PlayData {
                lo,
                schema,
                index,
                world: space.form_id,
                interior: None,
                eye: [x, y, points[0].z],
                heading_deg: 0.,
                pitch_deg: 0.,
                auto_walk: 0.,
                start_at_cell_spot: false,
                packages: true,
            };
            let mut phys = PhysState::default();
            phys.world = nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(
                Default::default(),
            ));
            phys.set_world(&play, space.form_id);
            let ctx = LoadCtx {
                d: &play,
                sim: &sim,
                data: None,
            };
            let (gx, gy) = fnv_world::cell_of(x, y);
            for cx in gx - 1..=gx + 1 {
                for cy in gy - 1..=gy + 1 {
                    phys.load(&ctx, PhysCell::Exterior(cx, cy));
                }
            }
            assert!(phys.terrain_z(x, y).is_some());
            let mut roles = Vec::new();
            let mut groups = Vec::new();
            for side in sides {
                groups.push(Group {
                    at: xy(side),
                    count: side["count"].as_u64().unwrap() as usize,
                    base: side["base"].as_str().unwrap().to_owned(),
                    team: side["team"].as_u64().map(|t| t as u32),
                });
                let id = lookup(b"NPC_", side["base"].as_str().unwrap());
                let (_, base) = lo.winner(id).unwrap();
                let mut gear = Vec::new();
                for sub in base.subrecords().unwrap() {
                    if matches!(&sub.sig, b"CNTO" | b"SPLO") {
                        let link = u32::from_le_bytes(sub.data[..4].try_into().unwrap());
                        if let Some((_, r)) = lo.winner(link) {
                            gear.push(r.header.sig);
                        }
                    }
                }
                roles.push(gear);
            }
            let how = Staging {
                strict: true,
                label: "benchmark",
                group: "side",
            };
            let expected = groups.iter().map(|g| g.count).sum::<usize>();
            let valid = std::mem::replace(&mut groups[0].base, "AbsentSyntheticActor".into());
            assert!(stage_battle(rt, &mut sim, &phys, &groups, how).is_err());
            groups[0].base = valid;
            let before = rt.game.created_actors();
            // Exercise the same isolated game constructor and battle stager used
            // by the live driver. Compare both halves of the paused simulation.
            let game_before = fnv_game::snapshot_serde::snapshot_to_value(&rt.game.snapshot()).unwrap();
            let sim_before = sim.world.snapshot();
            for cancelled in [false, true] {
                let mut session = Session::default();
                let mut panel = Panel::default();
                panel.act(Action::Run, Some(&mut session));
                assert!(!pause_blur(true, false, Some(&session)));
                let mut disposable = nvf_play::live_benchmark::disposable_game(&sim, rt.game.data);
                let (_, assigned) = nvf_play::stress::stage_in_game(&mut disposable, &phys, &groups, how).unwrap();
                assert_eq!(assigned, expected);
                assert_eq!(disposable.created_actors().len(), expected);
                assert!(sim.world.snapshot() == sim_before);
                assert!(fnv_game::snapshot_serde::snapshot_to_value(&rt.game.snapshot()).unwrap() == game_before);
                drop(disposable);
                session.cancel = cancelled;
                session.finish(if cancelled { "Cancelled" } else { "Complete" }.into());
                assert!(pause_blur(true, false, Some(&session)));
                assert!(sim.world.snapshot() == sim_before);
                assert!(fnv_game::snapshot_serde::snapshot_to_value(&rt.game.snapshot()).unwrap() == game_before);
            }
            assert_eq!(rt.game.created_actors(), before);
            let (staged, targets) = stage_battle(rt, &mut sim, &phys, &groups, how).unwrap();
            assert_eq!(targets, expected);
            assert_eq!(staged.iter().map(|s| s.made.len()).sum::<usize>(), expected);
            assert!(
                roles.iter().any(|s| s.contains(b"SPEL")),
                "battle scene {} must include spellcasters",
                scene["id"]
            );
            if scene["id"] == "oblivion-skirmish" || scene["id"] == "oblivion-stress" {
                assert!(roles
                    .iter()
                    .any(|s| s.contains(b"WEAP") && s.contains(b"AMMO")));
                assert!(roles
                    .iter()
                    .any(|s| s.contains(b"WEAP") && !s.contains(b"AMMO")));
            }
        }
        if let Some(stacks) = scene["physics"]["stacks"].as_array() {
            let nif_schema_dir =
                Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/nif");
            nvf_assets::data::set_oblivion_game(true);
            let assets = nvf_assets::GameData::open_for_plugins(
                &Path::new(&root).join("Data"),
                &["Oblivion.esm"],
                &nif_schema_dir,
            )
            .unwrap();
            let probe = PhysState::default();
            for stack in stacks {
                let name = stack["base"].as_str().unwrap();
                let found = lo
                    .records[0]
                    .iter()
                    .find_map(|r| {
                        let f = fnv_world::fields::Fields::new(r, 0, schema).ok()?;
                        f.string(b"EDID")?
                            .eq_ignore_ascii_case(name)
                            .then_some(r)
                    })
                    .unwrap_or_else(|| panic!("unresolved physics base {name}"));
                let modl = fnv_world::fields::Fields::new(found, 0, schema)
                    .unwrap()
                    .string(b"MODL")
                    .unwrap_or_else(|| panic!("physics base {name} lacks MODL"));
                let path = format!("meshes\\{}", modl.to_ascii_lowercase());
                let objs = probe.model_objects_now(Some(&assets), &path);
                assert!(
                    objs.iter().any(|o| o.motion == fnv_collide::Motion::Dynamic),
                    "physics base {name} ({path}) must contain a Dynamic Havok body"
                );
            }
        }
    }
}

#[test]
fn installed_master_routes_have_zero_collision_hits() {
    let Some(root) = std::env::var_os("NVF_OBLIVION_DATA") else {
        return;
    };
    let data_dir = Path::new(&root).join("Data");
    let schema_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/oblivion");
    let nif_schema_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/nif");
    nvf_assets::data::set_oblivion_game(true);
    let assets = nvf_assets::GameData::open_for_plugins(&data_dir, &["Oblivion.esm"], &nif_schema_dir)
        .expect("open GameData");
    let plugins = Box::leak(Box::new([fnv_esm::Plugin::open(&data_dir.join("Oblivion.esm")).unwrap()]));
    let lo = Box::leak(Box::new(fnv_esm::LoadOrder::new(plugins).unwrap()));
    let schema = Box::leak(Box::new(fnv_esm::Schema::load_dir(&schema_dir).unwrap()));
    let index = Box::leak(Box::new(fnv_world::WorldIndex::build(lo, schema)));
    let sim = nvf_play::sim::SimState::new_with_mod_roots(lo, schema, index, &[]);

    use fnv_phys::{layers, Filter};
    use nvf_play::phys::{cells::PhysCell, LoadCtx, PhysState};
    let static_filter = Filter {
        no_actors: true,
        no_dynamic: true,
        exclude_layers: layers::object_ignores().union(layers::actor_volumes()),
        ..Default::default()
    };
    let catalog: serde_json::Value = serde_json::from_str(CATALOG).unwrap();
    for scene in catalog["scenes"].as_array().unwrap() {
        let sid = scene["id"].as_str().unwrap();
        let wname = scene["world"].as_str().unwrap();
        let cname = scene["cell"].as_str().unwrap();
        let space = index.world_by_name(wname).unwrap();
        let points: Vec<Waypoint> = serde_json::from_value(scene["waypoints"].clone()).unwrap();
        let is_ext = cname.contains(',');
        let interior = if is_ext { None } else { index.cell_by_name(cname).map(|c| c.form_id) };
        let play = nvf_play::PlayData {
            lo,
            schema,
            index,
            world: space.form_id,
            interior,
            eye: [points[0].x, points[0].y, points[0].z],
            heading_deg: 0.,
            pitch_deg: 0.,
            auto_walk: 0.,
            start_at_cell_spot: false,
            packages: true,
        };
        let mut phys = PhysState::default();
        phys.world = nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(Default::default()));
        phys.set_world(&play, space.form_id);
        let ctx = LoadCtx { d: &play, sim: &sim, data: Some(&assets) };
        let duration = points.iter().map(|p| p.duration_secs).sum::<f64>();
        if let Some(int_id) = interior {
            phys.load(&ctx, PhysCell::Interior(int_id));
        } else {
            let mut cells = std::collections::BTreeSet::new();
            for i in 0..=200 {
                let p = pose_eased(&points, duration * f64::from(i) / 200.0);
                let (gx, gy) = fnv_world::cell_of(p.x, p.y);
                for dx in -1..=1 {
                    for dy in -1..=1 {
                        cells.insert((gx + dx, gy + dy));
                    }
                }
            }
            for (gx, gy) in cells {
                phys.load(&ctx, PhysCell::Exterior(gx, gy));
            }
        }
        let mut prev = pose_eased(&points, 0.0);
        let samples = 400;
        let mut hits = Vec::new();
        let mut min_clr = f32::INFINITY;
        for s in 1..=samples {
            let cur = pose_eased(&points, duration * f64::from(s) / f64::from(samples));
            let d = [cur.x - prev.x, cur.y - prev.y, cur.z - prev.z];
            let len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
            if len > 1e-2 {
                let dir = [d[0] / len, d[1] / len, d[2] / len];
                if let Some(h) = phys.ray([prev.x, prev.y, prev.z], dir, len, static_filter.clone()) {
                    hits.push(format!(
                        "t={:.2}s hit {:?} at ({:.0},{:.0},{:.0})",
                        duration * f64::from(s) / f64::from(samples),
                        h.owner,
                        h.point[0],
                        h.point[1],
                        h.point[2]
                    ));
                }
            }
            if is_ext {
                if let Some(tz) = phys.terrain_z(cur.x, cur.y) {
                    min_clr = min_clr.min(cur.z - tz);
                }
            }
            prev = cur;
        }
        assert!(
            hits.is_empty(),
            "scene {sid} has {} camera-path collision hit(s): {hits:?}",
            hits.len()
        );
        if is_ext {
            assert!(
                min_clr >= 150.0,
                "scene {sid} dips too close to terrain (min clearance {min_clr:.1}u)"
            );
        }
    }
}

#[test]
fn absent_or_replaced_master_is_rejected() {
    let dir = std::env::temp_dir().join(format!("tes4-benchmark-test-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let file = dir.join("Oblivion.esm");
    assert!(check_master(&dir).is_err());
    std::fs::write(&file, b"synthetic replacement").unwrap();
    assert!(check_master(&dir).is_err());
    std::fs::remove_file(file).unwrap();
    std::fs::remove_dir(dir).unwrap();
}

#[test]
fn t106_clock_omits_warmup_and_keeps_measured_stalls() {
    use std::time::Duration;
    let mut t = Timing::default();
    for _ in 0..4 {
        assert!(!t.step(Duration::from_millis(250), false, 0.5, 1.).unwrap());
    }
    for _ in 0..2 {
        assert!(!t.step(Duration::from_millis(250), true, 0.5, 1.).unwrap());
    }
    assert!(t.frames.is_empty());
    assert!(!t.step(Duration::from_millis(10), true, 0.5, 1.).unwrap());
    assert!(t.step(Duration::from_millis(990), false, 0.5, 1.).unwrap());
    assert_eq!(t.frames, [10_000_000, 990_000_000]);
    assert!(Timing::default()
        .step(Duration::from_secs(150), false, 1., 1.)
        .is_err());
}

#[test]
fn t106_escape_belongs_to_live_run_only() {
    let mut app = App::new();
    app.init_resource::<Session>()
        .init_resource::<ButtonInput<KeyCode>>()
        .add_systems(Update, cancel);
    app.world_mut()
        .resource_mut::<ButtonInput<KeyCode>>()
        .press(KeyCode::Escape);
    app.update();
    assert!(!app.world().resource::<Session>().cancel);
    assert!(app
        .world()
        .resource::<ButtonInput<KeyCode>>()
        .just_pressed(KeyCode::Escape));
    app.world_mut().resource_mut::<Session>().active = true;
    app.update();
    assert!(app.world().resource::<Session>().cancel);
    assert!(!app
        .world()
        .resource::<ButtonInput<KeyCode>>()
        .just_pressed(KeyCode::Escape));
}

#[test]
fn t130_blur_is_scoped_to_live_run() {
    assert!(pause_blur(true, false, None));
    assert!(!pause_blur(true, true, None));
    let mut session = Session::default();
    Panel::default().act(Action::Run, Some(&mut session));
    assert!(!pause_blur(true, false, Some(&session)));
    session.finish(String::new());
    assert!(pause_blur(true, false, Some(&session)));
}
