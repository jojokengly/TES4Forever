use super::*;

#[test]
fn t132_mounted_input() {
    let (mut app, _, _) = mounted_scene(12700, "Montura", 48, 1.);
    app.world_mut()
        .resource_mut::<nvf_play::control::PlayerControl>()
        .sneak = true;
    app.update();
    assert!(
        !app.world()
            .resource::<nvf_play::control::PlayerControl>()
            .sneak
    );
    assert!(!app.world().resource::<MoveIntent>().sneak);
}

#[test]
fn t132_mounted_attack() {
    use crate::oblivion_combat::{
        tests::{melee_app, swing},
        OblivionCombatSfxRequest,
    };
    let mut app = melee_app(true, true, false, FormId(801));
    nvf_assets::data::set_oblivion_game(true);
    let (sc, _, _) = fixture(12200, "Caballo", 50);
    app.insert_resource(sc);
    swing(&mut app);
    let sounds = app.world().resource::<Messages<OblivionCombatSfxRequest>>();
    assert!(sounds
        .get_cursor()
        .read(sounds)
        .any(|s| s.tag == "melee_hit"));
    assert!(mounted(Some(app.world().resource::<ScriptState>())).is_some());
}

#[test]
fn t132_rock() {
    let Ok(root) = std::env::var("NVF_OBLIVION_DATA") else {
        return;
    };
    let data = std::path::Path::new(&root).join("Data");
    let schemas = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    nvf_assets::data::set_oblivion_game(true);
    let plugins = Box::leak(Box::new([fnv_esm::Plugin::open(
        &data.join("Oblivion.esm"),
    )
    .unwrap()]));
    let lo = Box::leak(Box::new(fnv_esm::LoadOrder::new(plugins).unwrap()));
    let schema = Box::leak(Box::new(
        fnv_esm::Schema::load_dir(schemas.join("oblivion")).unwrap(),
    ));
    let index = Box::leak(Box::new(fnv_world::WorldIndex::build(lo, schema)));
    let assets =
        nvf_assets::GameData::open_for_plugins(&data, &["Oblivion.esm"], &schemas.join("nif"))
            .unwrap();
    let sim = SimState::new_with_mod_roots(lo, schema, index, &[]);
    let pos = [26796., 80343., 1454.];
    let play = nvf_play::PlayData {
        lo,
        schema,
        index,
        world: 60,
        interior: None,
        eye: pos,
        heading_deg: 0.,
        pitch_deg: 0.,
        auto_walk: 0.,
        start_at_cell_spot: false,
        packages: false,
    };
    let ctx = nvf_play::phys::LoadCtx {
        d: &play,
        sim: &sim,
        data: Some(&assets),
    };
    let mut ph = PhysState::default();
    ph.set_world(&play, 60);
    for (x, y) in nvf_play::phys::cells::wanted(fnv_world::cell_of(pos[0], pos[1])) {
        ph.load(&ctx, nvf_play::phys::cells::PhysCell::Exterior(x, y));
    }
    ph.world.update_queries();
    let q = ph.world.queries_no_hitvol();
    let filter = crate::locomotion::npc_movement_filter(&[]);
    let floor = |x, y| q.ray([x, y, pos[2] + 260.], [0., 0., -1.], 1100., &filter);
    let under = floor(pos[0], pos[1]).unwrap();
    // The HUD reports the camera, not the horse. Locate supported
    // footprints on nearby winning rock NIFs rather than spawning in air.
    assert!(pos[2] - under.point[2] > HORSE_MAX_STEP_DOWN);
    let mut checked = 0;
    let mut pins = Vec::new();

    for i in -20..=20 {
        for j in -20..=20 {
            let Some(h) = floor(pos[0] + i as f32 * 20., pos[1] + j as f32 * 20.) else {
                continue;
            };
            let fnv_phys::Owner::Ref { .. } = h.owner else {
                continue;
            };
            if h.normal[2] < HORSE_WALKABLE_NORMAL_Z {
                continue;
            }
            checked += 1;
            let mut exits = 0;
            for k in 0..8 {
                let yaw = k as f32 * std::f32::consts::TAU / 8.;
                let at = step_oblivion_horse_motion(
                    h.point,
                    yaw,
                    1.,
                    0.,
                    false,
                    1.5,
                    1. / 60.,
                    |a, b, r, h| {
                        q.sweep_capsule(a, b, r, h, &filter)
                            .map(|v| (v.fraction, v.normal))
                    },
                    |p| {
                        q.ray(p, [0., 0., -1.], HORSE_GROUND_PROBE_DIST, &filter)
                            .map(|v| (v.point[2], v.normal))
                    },
                )
                .0;
                if at != h.point {
                    exits += 1;
                }
            }
            if exits == 0 {
                pins.push(h.point);
            }
        }
    }
    assert!(checked > 0);
    eprintln!("supported rock samples {checked}, pinned {}", pins.len());
    assert!(pins.is_empty(), "{pins:?}");
}

#[test]
fn t132_mounted_shot() {
    use crate::oblivion_combat::{
        tests::melee_app, EquippedOblivionAmmo, OblivionArrowSpawnRequest, OblivionCombatState,
    };
    use nvf_play::control::PlayerControl;
    nvf_assets::data::set_oblivion_game(true);
    let (sc, _, _) = fixture(14200, "Jument", 50);
    let mut app = melee_app(true, true, false, FormId(801));
    app.insert_resource(sc);
    let mut st = app.world_mut().resource_mut::<OblivionCombatState>();
    st.weapon.as_mut().unwrap().kind = fnv_combat::oblivion::OblivionWeaponKind::Bow;
    st.ammo = Some(EquippedOblivionAmmo {
        form_id: FormId(7402),
        nif_path: "custom.nif".into(),
        base_damage: 2.,
        count: 2,
        bypasses_normal_resist: false,
        enchanted: false,
    });
    app.update();
    assert!(app
        .world()
        .resource::<OblivionCombatState>()
        .bow_draw_secs
        .is_some());
    app.world_mut().resource_mut::<PlayerControl>().trigger = false;
    app.update();
    assert_eq!(
        app.world()
            .resource::<OblivionCombatState>()
            .ammo
            .as_ref()
            .unwrap()
            .count,
        1
    );
    assert_eq!(
        app.world()
            .resource::<Messages<OblivionArrowSpawnRequest>>()
            .len(),
        1
    );
    assert!(mounted(Some(app.world().resource::<ScriptState>())).is_some());
}

#[test]
fn t132_separating_and_sliding() {
    let motion = |yaw: f32| {
        step_oblivion_horse_motion(
            [0.; 3],
            yaw,
            1.,
            0.,
            false,
            1.,
            0.05,
            |a, b, _, _| {
                if a[1] >= 0. && (a[1] == 0. || b[1] > 0.) {
                    Some((0., [0., -1., 0.]))
                } else {
                    None
                }
            },
            |_| Some((0., [0., 0., 1.])),
        )
    };
    assert!(motion(std::f32::consts::PI).0[1] < -5.);
    assert_eq!(motion(0.).0, [0.; 3]);
    let around = step_oblivion_horse_motion(
        [0.; 3],
        0.7,
        1.,
        0.,
        false,
        1.,
        0.05,
        |a, b, _, _| (b[1] > a[1]).then_some((0., [0., -1., 0.])),
        |_| Some((0., [0., 0., 1.])),
    )
    .0;
    assert!(around[0] > 1. && around[1].abs() < 0.01);
    for floor in [None, Some((-100., [0., 0., 1.])), Some((1., [1., 0., 0.]))] {
        let blocked = step_oblivion_horse_motion(
            [0.; 3],
            0.7,
            1.,
            0.,
            false,
            1.,
            0.05,
            |a, b, _, _| (b[1] > a[1]).then_some((0., [0., -1., 0.])),
            |_| floor,
        )
        .0;
        assert_eq!(blocked, [0.; 3]);
    }
}

#[test]
fn t132_jump_pose() {
    let Ok(root) = std::env::var("NVF_OBLIVION_DATA") else {
        return;
    };
    let assets = nvf_assets::GameData::open_for_plugins(
        &std::path::Path::new(&root).join("Data"),
        &["Oblivion.esm"],
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/nif"),
    )
    .unwrap();
    let sk = probe_skeleton(&assets, HORSE_SKELETON_NIF).unwrap();
    for path in [HORSE_JUMP_START_KF, HORSE_JUMP_LOOP_KF, HORSE_JUMP_LAND_KF] {
        assert!(read_game_clip(&assets, path).unwrap().length() > 0.);
    }
    for gait in [HORSE_IDLE_KF, HORSE_FAST_FORWARD_KF] {
        let mut h = OblivionHorseMountState::default();
        let mut bp = BlendPlayer::new(
            vec![Entity::PLACEHOLDER; sk.names.len()],
            Arc::new(sk.locals.clone()),
        );
        let load = |path: &str| {
            Arc::new(bind_clip(
                &sk,
                Arc::new(read_game_clip(&assets, path).unwrap()),
            ))
        };
        let base = load(gait);
        h.ride.phase = 0.85;
        pose_mount(&mut h, &mut bp, &sk, base.clone(), 0.016);
        h.airborne = true;
        let jump = load(HORSE_JUMP_START_KF);
        let mut last = 0.;
        for tick in 1..48 {
            h.ride.jump_time = tick as f32 / 60.;
            pose_mount(&mut h, &mut bp, &sk, jump.clone(), 1. / 60.);
            if tick == 1 {
                assert!(bp.layers[1].is_some() && h.ride.phase < 0.2);
            }
            assert!(h.ride.phase >= last);
            last = h.ride.phase;
        }
        assert!(last > 0.98);
        h.airborne = false;
        h.ride.jump_time = 0.;
        h.ride.landing = 0.15;
        pose_mount(&mut h, &mut bp, &sk, base, 1. / 60.);
        assert!(bp.layers[1].is_some() && h.ride.jump_blend < 0.2);
    }
}

#[test]
fn t132_free_camera_and_hud() {
    use crate::oblivion_options::{
        apply_option_command, snapshot_option, OblivionExtraSettings, OptionCommand, OptionId,
    };
    use nvf_play::control::{PlayerControl, Pov};
    for pov in [Pov::First, Pov::Third] {
        let (mut app, _, mount) = mounted_scene(16600, "Corcel", 57, 1.);
        app.init_resource::<OblivionExtraSettings>()
            .insert_resource(nvf_play::control::DetachedCamera {
                on: true,
                ..default()
            })
            .init_resource::<nvf_play::control::FreeTurn>()
            .init_resource::<nvf_play::control::FreeTurnStats>()
            .add_systems(
                Update,
                nvf_play::control::detach_camera
                    .after(PlaySet::Input)
                    .before(drive),
            );
        app.world_mut().resource_mut::<PlayerControl>().pov = pov;
        app.update();
        let option = OptionId::HorseSteering;
        use crate::oblivion_options::{
            remastered_rows, RemasteredRow, RemasteredTab, GAMEPLAY_OPTIONS,
        };
        assert!(GAMEPLAY_OPTIONS.contains(&option));
        assert!(remastered_rows(RemasteredTab::Gameplay)
            .iter()
            .any(|r| matches!(r, RemasteredRow::Setting(OptionId::HorseSteering))));
        let cmd = OptionCommand::Step(option, 1);
        assert_eq!(
            snapshot_option(app.world(), option).value_text,
            "Mouse Steering"
        );
        apply_option_command(app.world_mut(), cmd);
        assert_eq!(
            snapshot_option(app.world(), option).value_text,
            "WASD + Free Camera"
        );
        let start = app.world().resource::<Player>().feet;
        app.world_mut().resource_mut::<Player>().heading = 1.5;
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::KeyW);
        app.update();
        let p = app.world().resource::<Player>();
        assert!((p.feet[0] - start[0]).abs() < 0.01 && p.feet[1] > start[1]);
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::KeyD);
        for _ in 0..4 {
            app.update();
        }
        let p = app.world().resource::<Player>();
        assert_eq!(p.heading, 1.5);
        let yaw = app
            .world()
            .resource::<OblivionHorseMountState>()
            .last_mounted_pose
            .unwrap()
            .1;
        assert!(yaw > 0.1 && yaw < 0.4);
        let prompt = |app: &App| {
            crate::oblivion_hud::mounted_prompt(
                Some(
                    &app.world()
                        .resource::<ScriptState>()
                        .rt
                        .as_ref()
                        .unwrap()
                        .game,
                ),
                Some(app.world().resource::<SimState>()),
                Some(mount.0),
            )
        };
        assert_eq!(prompt(&app).unwrap().action, "Dismount");
        let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
        keys.reset_all();
        keys.press(KeyCode::KeyE);
        app.update();
        assert!(prompt(&app).is_none());
        assert!(!app.world().resource::<OblivionHorseMountState>().mounted);
    }
}

#[test]
fn t132_cast_and_control_locks() {
    use crate::oblivion_magic::{
        cast_oblivion_spell,
        tests::{make_runtime, make_spell},
    };
    use fnv_combat::oblivion::AnimPerspective;
    use fnv_game::oblivion_magic::CastDelivery;
    nvf_assets::data::set_oblivion_game(true);
    let (mut sc, _, _) = fixture(18200, "Cheval", 49);
    assert!(mounted(Some(&sc)).is_some());
    assert!(cast_allowed(Some(&sc), false));
    let (mut rt, mut ch) = make_runtime();
    let spell = make_spell(11044, *b"REHE", CastDelivery::OnSelf, 20, 1, 0);
    let (_, effects) = cast_oblivion_spell(
        &mut rt,
        &mut ch,
        &spell,
        AnimPerspective::ThirdPerson,
        [0., 0., 148.],
        [0., 1., 0.],
        1.,
        None,
        None,
        1.,
        1.,
    )
    .unwrap();
    assert_eq!(effects.cast_requests.len(), 1);
    assert!(!effects.impacts.is_empty());
    let bolt = make_spell(12055, *b"FIDG", CastDelivery::OnTarget, 25, 1, 10);
    let (_, launch) = cast_oblivion_spell(
        &mut rt,
        &mut ch,
        &bolt,
        AnimPerspective::ThirdPerson,
        [0., 0., 148.],
        [0., 1., 0.],
        1.,
        None,
        None,
        1.,
        1.,
    )
    .unwrap();
    assert_eq!(launch.projectile_spawns.len(), 1);
    let target = fnv_game::oblivion_magic::EffectActorSnapshot {
        form_id: FormId(12199),
        health: 100.,
        max_health: 100.,
        ..default()
    };
    let result = crate::oblivion_magic::advance_oblivion_projectiles(&mut rt, 0.2, Some(&target));
    assert_eq!(result.impacts[0].outcome.target_health_delta, -25.);
    assert!(mounted(Some(&sc)).is_some());
    assert!(!cast_allowed(Some(&sc), true));
    sc.rt.as_mut().unwrap().game.player.controls_disabled[1] = true;
    assert!(!cast_allowed(Some(&sc), false));
    nvf_assets::data::set_oblivion_game(false);
    assert!(mounted(Some(&sc)).is_none());
}

#[test]
fn t132_shot_ignores_only_the_riders_mount() {
    let mut ph = PhysState::default();
    ph.world = nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(default()));
    ph.reset(nvf_play::phys::cells::Space::Interior(42));
    for (id, y) in [(600, 15.), (601, 55.)] {
        assert!(ph.world.add_static_box(id, [0., y, 110.], [40., 4., 30.]));
    }
    ph.world.update_queries();
    let fire = |ph: &mut PhysState, mount| {
        let hit = crate::oblivion_actor_fire::raycast_arrow_segment(
            ph,
            [0., 0., 110.],
            [0., 1., 0.],
            100.,
            FormId::PLAYER_REF,
            None,
            mount,
        )
        .unwrap();
        hit.owner.key()
    };
    assert_eq!(fire(&mut ph, None), fnv_phys::Key::Ref(600));
    assert_eq!(fire(&mut ph, Some(600)), fnv_phys::Key::Ref(601));
}

#[test]
fn t132_low_riser_needs_headroom_and_support() {
    for (ceiling, height, expected) in [
        (false, 30., true),
        (true, 30., false),
        (false, 65., false),
        (false, 0., false),
    ] {
        let (end, _, _, _) = step_oblivion_horse_motion(
            [0.; 3],
            0.,
            1.,
            0.,
            false,
            1.,
            0.05,
            |a, b, _, _| {
                if ceiling && b[2] > a[2] {
                    Some((0.5, [0., 0., -1.]))
                } else if a[2] < 30. && b[1] > a[1] {
                    Some((0., [0., -1., 0.]))
                } else {
                    None
                }
            },
            |_| Some((height, [0., 0., 1.])),
        );
        assert_eq!(end[1] > 0., expected);
        if expected {
            assert_eq!(end[2], height);
        }
    }
}

#[test]
fn t132_touch_skips_only_the_current_mount() {
    nvf_assets::data::set_oblivion_game(true);
    let (script, _, _) = fixture(25100, "Montura", 45);
    let horse = mounted(Some(&script)).unwrap();
    let other = FormId(horse.0 + 2);
    let mut ph = PhysState::default();
    ph.world = nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(default()));
    ph.reset(nvf_play::phys::cells::Space::Interior(42));
    ph.world.set_actor_volume(
        horse.0,
        fnv_phys::HitVolume {
            feet: [0., 0., 0.],
            radius: 22.,
            height: 128.,
            dead: false,
        },
    );
    let ray = |ph: &mut PhysState, sc| touch_target(ph, [0., 0., 148.], [0., 0.4, -0.9165151], sc);
    // The same downward ray meets the horse's crown and a lower target.
    ph.world.set_actor_volume(
        other.0,
        fnv_phys::HitVolume {
            feet: [0., 44., 0.],
            radius: 12.,
            height: 112.,
            dead: false,
        },
    );
    ph.world.update_queries();
    assert_eq!(ray(&mut ph, None), Some(horse));
    assert_eq!(ray(&mut ph, Some(&script)), Some(other));
    assert!(ph.world.add_static_box(703, [0., 27., 85.], [30., 1., 30.]));
    ph.world.update_queries();
    // T141B reports the wall as a world contact. The actor behind it
    // must remain occluded and the mount must still be excluded.
    let wall = FormId(703);
    assert_eq!(ray(&mut ph, Some(&script)), Some(wall));
    let (target, hit) = touch_hit(
        &mut ph, [0., 0., 148.], [0., 0.4, -0.9165151], Some(&script),
    ).unwrap();
    assert_eq!(hit.direct, Some(wall));
    assert_eq!(hit.direct.is_none().then_some(target), None);
}

#[test]
fn t132_long_sprint_sweep_rejects_a_thin_wall() {
    let step = |back| {
        step_oblivion_horse_motion(
            [0.; 3],
            0.,
            1.,
            0.,
            false,
            2.25,
            0.1,
            |a, b, _, _| Some((if a[1] < b[1] { 0. } else { back }, [0., 1., 0.])),
            |_| Some((0., [0., 0., 1.])),
        )
        .0
    };
    assert_eq!(step(0.5), [0.; 3]);
    assert!(step(0.9)[1] > 50.);
}
