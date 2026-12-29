use super::*;

fn volume(ph: &mut PhysState, layer: u8) {
    use fnv_collide::{CollisionObject, Iso, Motion, Shape};
    let pose = fnv_phys::RefPose {
        form_id: 44001,
        position: [800., 800., 65.],
        rotation: Iso::IDENTITY.rotation,
        scale: 1.,
    };
    ph.world.add_ref(
        &pose,
        &[CollisionObject {
            node: None,
            node_block: 0,
            node_transform: Iso::IDENTITY,
            body_transform: Iso::IDENTITY,
            motion: Motion::Static,
            layer,
            mass: 0.,
            friction: 0.5,
            restitution: 0.1,
            shape: Arc::new(Shape::Box {
                half_extents: [160., 160., 64.],
            }),
            shell: 0.,
            material: None,
            wind: false,
        }],
    );
    ph.world.update_queries();
}

#[test]
fn t141p1_clear_ground_inside_trigger() {
    let (mut app, _, _) = mounted_scene(21000, "Brume", 51, 1.);
    app.update();
    volume(
        &mut app.world_mut().resource_mut::<PhysState>(),
        fnv_phys::layers::TRIGGER,
    );
    app.world_mut()
        .resource_mut::<ButtonInput<KeyCode>>()
        .press(KeyCode::KeyE);
    app.update();
    assert!(!app.world().resource::<OblivionHorseMountState>().mounted);
}

#[test]
fn t141p1_no_exit_into_deep_water() {
    let (mut app, _, _) = mounted_scene(21100, "Ciel", 51, 1.);
    app.update();
    let w = app.world_mut();
    let mut ph = w.remove_resource::<PhysState>().unwrap();
    ph.world
        .set_water(fnv_phys::WaterArea::Exterior(0, 0), Some(200.));
    let mut horse = w.resource_mut::<OblivionHorseMountState>();
    assert!(dismount(&mut horse, None, None, None, Some(&mut ph)).is_none());
    assert!(horse.mounted);
}

#[test]
fn t141p1_prompt_uses_full() {
    let (mut app, _, _) = mounted_scene(21200, "Brume", 51, 1.);
    app.update();
    let game = &app
        .world()
        .resource::<ScriptState>()
        .rt
        .as_ref()
        .unwrap()
        .game;
    assert_eq!(
        crate::oblivion_hud::mounted_prompt(
            Some(game),
            Some(app.world().resource::<SimState>()),
            Some(21201)
        )
        .unwrap()
        .name,
        "Brume"
    );
}

#[test]
fn t141p1_foot_idle_does_not_promote_spine() {
    let clip = crate::playtest13_tests::make_test_clip(
        &[("Bip01 Spine", [0., 0., 0.], 20), ("Weapon", [0.; 3], 20)],
        1.,
    );

    for _ in 0..2 {
        let grip = WeaponPose::select(true, true, false, false, false)
            .unwrap()
            .clip(&clip);
        assert_eq!(grip.tracks.len(), 1);
        assert_eq!(grip.tracks[0].0, "Weapon");
        assert_eq!(grip.priorities, [21]);
        assert!(WeaponPose::select(true, true, false, true, false).is_none());
        for moving in [true, false] {
            for aiming in [false, true] {
                let mounted = WeaponPose::select(true, true, true, moving, aiming)
                    .unwrap()
                    .clip(&clip);
                assert_eq!(mounted.priorities, [31, 31]);
                let other = WeaponPose::select(false, true, true, moving, aiming)
                    .unwrap()
                    .clip(&clip);
                assert!(Arc::ptr_eq(&other, &clip));
            }
            let aimed = WeaponPose::select(true, true, false, moving, true)
                .unwrap()
                .clip(&clip);
            assert!(Arc::ptr_eq(&aimed, &clip));
        }
    }
    assert_eq!(clip.priorities, [20, 20]);
}

#[test]
fn t141p1_prompt_ray_and_translation() {
    use nvf_play::activate::mount_in_view;
    nvf_assets::data::set_oblivion_game(true);
    for (base, label) in [(23000, "Zilver"), (25000, "Luna")] {
        let (s, sim, _) = fixture_with_patch(base, "Dawn", 55, Some(label));
        let id = base + 1;
        let mut ph = PhysState::default();
        ph.world =
            nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(default()));
        ph.world.set_actor_volume(
            id,
            fnv_phys::HitVolume {
                feet: [800., 800., 0.],
                radius: 25.,
                height: 120.,
                dead: false,
            },
        );
        ph.world.update_queries();
        let eye = [800., 800., 148.];
        let down = [0., 0., -1.];
        let prompt = |seen| {
            crate::oblivion_hud::mounted_prompt(
                Some(&s.rt.as_ref().unwrap().game),
                Some(&sim),
                seen,
            )
        };
        assert!(prompt(None).is_none());
        assert!(prompt(Some(id + 1)).is_none());
        assert!(mount_in_view(&mut ph, id, eye, eye, down, || None));
        assert_eq!(prompt(Some(id)).unwrap().name, label);
        assert!(!mount_in_view(&mut ph, id, eye, eye, [0., 0., 1.], || None));
        assert!(!mount_in_view(&mut ph, id, eye, eye, [1., 0., 0.], || None));
        let camera = [800., 600., 95.];
        let forward = [0., 1., 0.];
        assert!(mount_in_view(&mut ph, id, eye, camera, forward, || None));
        assert!(ph
            .world
            .add_static_box(id + 50, [800., 700., 95.], [40., 5., 80.]));
        ph.world.update_queries();
        assert!(!mount_in_view(&mut ph, id, eye, camera, forward, || Some(
            185.
        )));
        nvf_assets::data::set_oblivion_game(false);
        assert!(prompt(Some(id)).is_none());
        nvf_assets::data::set_oblivion_game(true);
    }
}

#[test]
fn t141p1_bound_input_release_and_reload() {
    use nvf_play::bindings::{Bindings, Control, Input};
    let (mut app, _, id) = mounted_scene(29000, "Plata", 50, 1.);
    app.update();
    reload(&mut app);
    app.update();
    let w = app.world_mut();
    let mut bindings = w.resource_mut::<Bindings>();
    bindings.rebind(Control::Activate, Input::Key(KeyCode::KeyF));
    assert_eq!(crate::oblivion_hud::activate_key(Some(&bindings)), "F");
    w.resource_mut::<ButtonInput<KeyCode>>()
        .press(KeyCode::KeyE);
    app.update();
    assert!(app.world().resource::<OblivionHorseMountState>().mounted);
    let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
    keys.reset_all();
    keys.press(KeyCode::KeyF);
    app.update();
    let w = app.world();
    let feet = w.resource::<Player>().feet;
    assert!(!w.resource::<OblivionHorseMountState>().mounted);
    assert!(mounted(Some(w.resource::<ScriptState>())).is_none());
    assert_eq!(w.resource::<PhysState>().prev_feet, feet);
    assert!(w.resource::<SimState>().present(id.0));
    assert_eq!(
        w.resource::<Messages<nvf_play::activate::OblivionActivateEvent>>()
            .iter_current_update_messages()
            .count(),
        1
    );
    reload(&mut app);
    app.world_mut()
        .resource_mut::<ButtonInput<KeyCode>>()
        .clear();
    app.update();
    assert!(mounted(Some(app.world().resource::<ScriptState>())).is_none());
    assert!(app.world().resource::<SimState>().present(id.0));
    assert_eq!(app.world().resource::<Player>().feet, feet);
}

#[test]
fn t141p1_solid_or_locked_exit_is_atomic() {
    for locked in [false, true] {
        let (mut app, _, id) = mounted_scene(32000, "Montura", 47, 1.);
        app.update();
        let before = app.world().resource::<Player>().feet;
        if locked {
            app.insert_resource(nvf_play::control::ControlLocks {
                movement: true,
                ..default()
            });
        } else {
            volume(
                &mut app.world_mut().resource_mut::<PhysState>(),
                fnv_phys::layers::STATIC,
            );
        }
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::KeyE);
        app.update();
        let w = app.world();
        assert_eq!(mounted(Some(w.resource::<ScriptState>())), Some(id));
        assert!(w.resource::<OblivionHorseMountState>().mounted);
        assert_eq!(w.resource::<Player>().feet, before);
        assert_eq!(
            w.resource::<Messages<nvf_play::activate::OblivionActivateEvent>>()
                .iter_current_update_messages()
                .count(),
            usize::from(!locked)
        );
    }
}
