use super::*;
use crate::control::{third_person_spot, Crosshair, PlayerControl};
use bevy::ecs::system::RunSystemOnce;

fn pick_at(app: &mut App, feet: [f32; 3], point: [f32; 3], side: f32) -> Option<u32> {
    let pivot = [feet[0], feet[1], feet[2] + 117.];
    let eye = [feet[0], feet[1], feet[2] + 112.];
    let shoulder = [side, -10.];
    let view = Crosshair {
        camera: pivot,
        dir: [0., 1., 0.],
        pivot,
        shoulder,
    };
    let (h, p) = Crosshair::aim_at(Some(&view), eye, point);
    let p = p.clamp(-crate::player::MAX_PITCH, crate::player::MAX_PITCH);
    let (_, camera) = third_person_spot(pivot, h, p, shoulder, 160.);
    app.insert_resource(Player {
        feet,
        heading: h,
        pitch: p,
        eye_height: 112.,
        body_eye: None,
        body_view: None,
        placed: None,
    });
    let cross = Crosshair::placed(camera, h, p, pivot);
    let (start, dir) = Crosshair::ray(Some(&cross), eye, cross.dir);
    app.insert_resource(PlayerControl {
        crosshair: Some(cross),
        ..default()
    });
    let hit =
        app.world_mut()
            .resource_mut::<PhysState>()
            .ray(start, dir, pick::REACH, Filter::default());
    eprintln!("first={:?}", hit.map(|h| (h.owner, h.distance)));
    app.update();
    let got = app
        .world_mut()
        .run_system_once(
            |mut ph: ResMut<PhysState>,
             picked: Res<Target>,
             player: Res<Player>,
             control: Res<PlayerControl>| {
                picked
                    .0
                    .as_ref()
                    .filter(|t| {
                        aim::reachable_pick(
                            &mut ph,
                            t,
                            player.eye(),
                            player.look_dir(),
                            control.crosshair.as_ref(),
                        )
                    })
                    .map(|t| t.form_id)
            },
        )
        .unwrap();
    eprintln!("feet={feet:?} point={point:?} ray={start:?}/{dir:?} selected={got:?}");
    got
}
fn samples(app: &mut App, id: u32, feet: [f32; 3], at: [f32; 3]) -> bool {
    let bounds = app
        .world()
        .resource::<PhysState>()
        .world
        .ref_collision_box(id);
    eprintln!("id={id:X} bounds={bounds:?}");
    if [80., 40., 110., 8., 0.]
        .iter()
        .any(|up| pick_at(app, feet, [at[0], at[1], at[2] + up], 40.) == Some(id))
    {
        return true;
    }
    hints(app, id, feet)
}
fn hints(app: &mut App, id: u32, feet: [f32; 3]) -> bool {
    let pivot = [feet[0], feet[1], feet[2] + 117.];
    let eye = [feet[0], feet[1], feet[2] + 112.];
    let view = Crosshair {
        camera: pivot,
        dir: [0., 1., 0.],
        pivot,
        shoulder: [40., -10.],
    };
    let points = aim::samples(
        &mut app.world_mut().resource_mut::<PhysState>(),
        None,
        id,
        eye,
        Some(&view),
    );
    points
        .into_iter()
        .any(|point| pick_at(app, feet, point, 40.) == Some(id))
}
#[test]
fn t145b_installed_picker() {
    use crate::phys::{
        cells::{PhysCell, Space},
        LoadCtx,
    };
    let Some(dir) = std::env::var_os("NVF_OBLIVION_DATA") else {
        return;
    };
    let mut dir = std::path::PathBuf::from(dir);
    if !dir.join("Oblivion.esm").exists() {
        dir.push("Data");
    }
    let schemas = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    nvf_assets::data::set_oblivion_game(true);
    let plugins = Box::leak(Box::new([
        fnv_esm::Plugin::open(&dir.join("Oblivion.esm")).unwrap()
    ]));
    let lo = Box::leak(Box::new(fnv_esm::LoadOrder::new(plugins).unwrap()));
    let schema = Box::leak(Box::new(
        fnv_esm::Schema::load_dir(schemas.join("oblivion")).unwrap(),
    ));
    let index = Box::leak(Box::new(WorldIndex::build(lo, schema)));
    let assets =
        nvf_assets::GameData::open_for_plugins(&dir, &["Oblivion.esm"], &schemas.join("nif"))
            .unwrap();
    let mut sc = crate::script::ScriptState::over_plugins(plugins);
    let g = &mut sc.rt.as_mut().unwrap().game;
    g.start_quest(FormId(0x33e93));
    g.set_stage(FormId(0x33e93), 20);
    let mut results = Vec::new();
    for (id, feet, interior, enabled) in [
        (0x60902, [1570., 1791., 6870.], Some(0x30425), true),
        (0x366cd, [139778., -59036., -545.], None, false),
        (0x366cd, [139778., -59036., -545.], None, true),
    ] {
        if interior.is_none() && enabled {
            assert!(g
                .run_info(FormId(0x366cb), Some(FormId(0x366b8)), false)
                .unwrap());
        }
        let mut sim = SimState::new_with_mod_roots(lo, schema, index, &[]);
        sim.world = World::restore(sim.forms, sim.refs, &g.snapshot().sim).unwrap();
        assert_eq!(sim.present(id), enabled);
        if interior.is_none() {
            assert_eq!(
                g.quest_state(FormId(0x33e93)).stage(),
                if enabled { 100 } else { 20 }
            );
        }
        let at = sim.refs.get(FormId(id)).unwrap().pos;
        let play = PlayData {
            lo,
            schema,
            index,
            world: 60,
            interior,
            eye: feet,
            heading_deg: 0.,
            pitch_deg: 0.,
            auto_walk: 0.,
            start_at_cell_spot: false,
            packages: false,
        };
        let ctx = LoadCtx {
            d: &play,
            sim: &sim,
            data: Some(&assets),
        };
        let mut ph = PhysState::default();
        ph.world = PhysWorld::new(default()).into();
        if let Some(c) = interior {
            ph.reset(Space::Interior(c));
            ph.load(&ctx, PhysCell::Interior(c));
        } else {
            ph.set_world(&play, 60);
            ph.load(&ctx, PhysCell::Exterior(34, -15));
        }
        ph.player = Some(ph.world.add_character(0, default(), feet));
        ph.world.update_queries();
        let mut app = scene(&[]);
        app.insert_resource(sim)
            .insert_resource(PlayWorld(play))
            .insert_resource(ph);
        eprintln!(
            "described={:?}",
            describe(app.world().resource::<SimState>(), index, id)
        );
        let mut selected = samples(&mut app, id, feet, at);
        if interior.is_some() {
            assert!(!selected, "shelf must occlude the initial ray");
            let mut ph = app.world_mut().resource_mut::<PhysState>();
            ph.player.as_mut().unwrap().grounded = true;
            let pivot = [feet[0], feet[1], feet[2] + 117.];
            let eye = [feet[0], feet[1], feet[2] + 112.];
            let view = Crosshair {
                camera: pivot,
                dir: [0., 1., 0.],
                pivot,
                shoulder: [40., -10.],
            };
            let stand = aim::retry_stance(&mut ph, id, eye, Some(&view), |_, _| true)
                .expect("reachable adjacent view");
            let ph = &mut *ph;
            for _ in 0..60 {
                let delta =
                    (Vec3::from(stand) - Vec3::from(ph.player.as_ref().unwrap().feet)).truncate();
                if delta.length() <= 3. {
                    break;
                }
                ph.world.move_character(
                    ph.player.as_mut().unwrap(),
                    fnv_phys::CharacterInput {
                        velocity: (delta.normalize() * 110.).into(),
                        ..default()
                    },
                );
            }
            let actual = ph.player.as_ref().unwrap().feet;
            eprintln!("stance {stand:?} reached {actual:?}");
            selected = hints(&mut app, id, actual);
        }
        results.push(selected);
    }
    assert_eq!(results, [true, false, true]);
}
#[test]
fn t145b_inside_shoulder() {
    let mut app = scene(&[]);
    let mut ph = app.world_mut().resource_mut::<PhysState>();
    ph.world
        .add_static_box(CHEST_REF, [30., 0., 14.], [12., 8., 8.]);
    ph.world.update_queries();
    assert!(hints(&mut app, CHEST_REF, [0.; 3]));
    assert!(samples(&mut app, CHEST_REF, [0.; 3], [30., 0., 10.]));
}

#[test]
fn t145b_offset_thin() {
    let mut app = scene(&[]);
    let mut ph = app.world_mut().resource_mut::<PhysState>();
    let mut shape = boxed(1.);
    shape.shape = Shape::Box {
        half_extents: [8., 3., 1.],
    }
    .into();
    let (s, c) = 0.7_f32.sin_cos();
    ph.world.add_ref(
        &RefPose {
            form_id: CHEST_REF,
            position: [84., 12., 94.],
            rotation: [c, -s, 0., s, c, 0., 0., 0., 1.],
            scale: 1.,
        },
        &[shape],
    );
    ph.world.update_queries();
    assert!(samples(&mut app, CHEST_REF, [0.; 3], [84., 12., 80.]));
    let mut ph = app.world_mut().resource_mut::<PhysState>();
    ph.world
        .add_static_box(CHEST_REF, [85., -20., 90.], [5., 4., 1.]);
    ph.world.update_queries();
    assert!(hints(&mut app, CHEST_REF, [0.; 3]));
    app.world_mut()
        .resource_mut::<SimState>()
        .world
        .set_enabled(FormId(CHEST_REF), false)
        .unwrap();
    assert!(!hints(&mut app, CHEST_REF, [0.; 3]));
}

#[test]
fn t145b_wall_range_and_visual() {
    let mut app = scene(&[]);
    let id = CHEST_REF;
    {
        let ph = &mut *app.world_mut().resource_mut::<PhysState>();
        ph.world
            .add_static_box(id, [90., 0., 100.], [10., 10., 10.]);
        ph.world
            .add_static_box(9001, [50., 0., 100.], [4., 200., 150.]);
        ph.world.update_queries();
    }
    assert!(!samples(&mut app, id, [0.; 3], [90., 0., 100.]));
    let mut far = scene(&[(id, 180.)]);
    assert!(!samples(&mut far, id, [0.; 3], [180., 0., 100.]));
    let mut drawn = scene(&[]);
    visual(&mut drawn, id, [84., 12., 92.]);
    let eye = [0., 0., 112.];
    let points = drawn
        .world_mut()
        .run_system_once(move |mut phys: ResMut<PhysState>, q: crate::PickVisuals| {
            aim::samples(&mut phys, Some(&q), id, eye, None)
        })
        .unwrap();
    assert!(points
        .into_iter()
        .any(|p| pick_at(&mut drawn, [0.; 3], p, 40.) == Some(id)));
}
