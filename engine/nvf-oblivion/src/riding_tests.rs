use crate::{ai::*, riding::*, world::*};
use bevy::prelude::*;
use fnv_sim::FormId;
use nvf_assets::{
    actor::{bind_clip, probe_skeleton, read_game_clip},
    anim_blend::Animator,
    anim_play::BlendPlayer,
};
use nvf_play::{
    phys::PhysState,
    player::{MoveIntent, Player},
    script::ScriptState,
    sim::SimState,
    PlaySet,
};
use std::sync::Arc;

fn fixture(base: u32, label: &str, speed: u8) -> (ScriptState, SimState, OblivionHorseMountState) {
    fixture_with_patch(base, label, speed, None)
}

fn fixture_with_patch(
    base: u32,
    label: &str,
    speed: u8,
    rename: Option<&str>,
) -> (ScriptState, SimState, OblivionHorseMountState) {
    fn sub(sig: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(6 + data.len());
        out.extend_from_slice(sig);
        out.extend_from_slice(&(data.len() as u16).to_le_bytes());
        out.extend_from_slice(data);
        out
    }
    fn rec20(sig: &[u8; 4], id: u32, flags: u32, body: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(20 + body.len());
        out.extend_from_slice(sig);
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend_from_slice(&flags.to_le_bytes());
        out.extend_from_slice(&id.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(body);
        out
    }
    fn grup(label: [u8; 4], kind: u32, payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(20 + payload.len());
        out.extend_from_slice(b"GRUP");
        out.extend_from_slice(&((20 + payload.len()) as u32).to_le_bytes());
        out.extend_from_slice(&label);
        out.extend_from_slice(&kind.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(payload);
        out
    }

    let id = FormId(base + 1);
    let cell = base + 2;
    let mut data = [0u8; 20];
    data[0] = fnv_sim::forms::TES4_CREATURE_TYPE_HORSE;
    data[6..8].copy_from_slice(&125u16.to_le_bytes());
    data[16] = speed;
    let mut bytes = rec20(
        b"TES4",
        0,
        0,
        &sub(b"HEDR", &[1f32.to_le_bytes().as_slice(), &[0; 8]].concat()),
    );
    bytes.extend(grup(
        *b"CREA",
        0,
        &rec20(
            b"CREA",
            base,
            0,
            &[
                sub(b"FULL", format!("{label}\0").as_bytes()),
                sub(b"DATA", &data),
            ]
            .concat(),
        ),
    ));
    let placed = rec20(
        b"ACRE",
        id.0,
        0,
        &[sub(b"NAME", &base.to_le_bytes()), sub(b"DATA", &[0; 24])].concat(),
    );
    bytes.extend(grup(
        *b"CELL",
        0,
        &[
            rec20(b"CELL", cell, 0, &sub(b"DATA", &[1])),
            grup(cell.to_le_bytes(), 6, &grup(cell.to_le_bytes(), 9, &placed)),
        ]
        .concat(),
    ));
    let mut plugins = vec![fnv_esm::Plugin::parse(&bytes, "Stable.esm".into()).unwrap()];
    if let Some(name) = rename {
        let mut patch = rec20(
            b"TES4",
            0,
            0,
            &[
                sub(b"HEDR", &[0; 12]),
                sub(b"MAST", b"Stable.esm\0"),
                sub(b"DATA", &[0; 8]),
            ]
            .concat(),
        );
        patch.extend(grup(
            *b"CREA",
            0,
            &rec20(
                b"CREA",
                base,
                0,
                &[
                    sub(b"FULL", format!("{name}\0").as_bytes()),
                    sub(b"DATA", &data),
                ]
                .concat(),
            ),
        ));
        plugins.push(fnv_esm::Plugin::parse(&patch, "Translation.esp".into()).unwrap());
    }
    let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
    let mut script = ScriptState::over_plugins(&plugins);
    let rt = script.rt.as_mut().unwrap();
    let forms = rt.game.world.forms;
    let refs = rt.game.world.placed;
    let mut sim = SimState {
        forms,
        refs,
        world: fnv_sim::World::new(forms, refs, default()),
    };
    sim.world.get(id).unwrap().pos = [800., 800., 0.];
    let stats = decode_horse_creature_stats(&lo, FormId(base));
    let mut hs = fnv_game::oblivion_living_world::HorseState::from_def(
        &fnv_game::oblivion_systems::HorseDef {
            form_id: id,
            name: label.into(),
            speed_mult: stats.speed_mult,
        },
        stats.base_health,
        false,
        stats.is_essential,
    );
    assert!(nvf_play::activate::is_oblivion_horse_base(
        &sim,
        FormId(base)
    ));
    assert!(
        try_mount_horse_and_report_theft(
            rt,
            Some(&mut sim),
            id,
            HorseMountAccess::Public,
            &mut hs,
            &mut default()
        )
        .0
    );
    let horse = OblivionHorseMountState {
        mounted: true,
        mount_form_id: Some(id.0),
        horse_state: Some(hs),
        ..default()
    };
    (script, sim, horse)
}

fn activation(
    mut events: MessageReader<nvf_play::activate::OblivionActivateEvent>,
    mut s: ResMut<ScriptState>,
    mut sim: ResMut<SimState>,
    mut p: ResMut<Player>,
    mut ph: ResMut<PhysState>,
    mut h: ResMut<OblivionHorseMountState>,
) {
    for ev in events.read() {
        assert_eq!(ev.kind, nvf_play::activate::OblivionActivateKind::Horse);
        assert_eq!(h.mount_form_id, Some(ev.reference));
        dismount(
            &mut h,
            Some(&mut s),
            Some(&mut sim),
            Some(&mut p),
            Some(&mut ph),
        );
    }
}

fn packages(mut ai: ResMut<OblivionAiSystemState>, script: Res<ScriptState>, sim: Res<SimState>) {
    let id = mounted(Some(&script));
    if let Some(actor) = id {
        let live = sim.world.peek(actor).unwrap();
        hold_package(ai.npcs.get_mut(&actor).unwrap(), live.pos, live.rot[2]);
    }
    step_scripted_ai(&mut ai, 0.1, |r| package_controls(Some(&script), r));
}
impl MountRig for nvf_play::RefVisual {
    fn mount_reference(&self) -> u32 {
        self.0
    }
}
fn mounted_scene(base: u32, label: &str, speed: u8, scale: f32) -> (App, Entity, FormId) {
    nvf_assets::data::set_oblivion_game(true);
    let (script, sim, horse) = fixture(base, label, speed);
    let mut app = App::new();
    let start = [800., 800., 0.];
    let root = app
        .world_mut()
        .spawn((
            nvf_play::RefVisual(base + 1),
            Transform::from_scale(Vec3::splat(scale)),
            GlobalTransform::IDENTITY,
        ))
        .id();
    let id = FormId(base + 1);
    let mut ai = OblivionAiSystemState::default();
    for actor in [id, FormId(base + 3)] {
        ai.npcs.insert(
            actor,
            OblivionNpcAiState {
                form_id: actor,
                pos: start,
                cell_id: base + 2,
                is_creature: true,
                current_package: Some(fnv_game::oblivion_systems::OblivionPackageType::Travel),
                path_waypoints: vec![[2000., 800., 0.]],
                ..default()
            },
        );
    }
    let mut ph = PhysState::default();
    ph.world = nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(default()));
    ph.world.add_terrain((0, 0), &vec![0.; 33 * 33]);
    ph.player = Some(ph.world.add_character(0, default(), start));
    ph.world.update_queries();
    let mut time = Time::<()>::default();
    time.advance_by(std::time::Duration::from_secs_f32(0.025));
    app.insert_resource(time)
        .insert_resource(State::new(nvf_play::PlayState::Playing))
        .init_resource::<ButtonInput<KeyCode>>()
        .init_resource::<ButtonInput<MouseButton>>()
        .init_resource::<nvf_play::bindings::Bindings>()
        .init_resource::<nvf_play::control::PlayerControl>()
        .init_resource::<nvf_play::furniture::PlayerSeat>()
        .init_resource::<MoveIntent>()
        .insert_resource(Player {
            heading: 0.,
            pitch: 0.,
            feet: start,
            eye_height: 0.,
            body_eye: None,
            body_view: None,
            placed: None,
        })
        .insert_resource(script)
        .insert_resource(sim)
        .insert_resource(ph)
        .insert_resource(ai)
        .insert_resource(horse)
        .configure_sets(
            Update,
            (
                PlaySet::Input,
                PlaySet::Physics,
                PlaySet::Activation,
                PlaySet::Scripts,
            )
                .chain(),
        )
        .add_systems(Update, nvf_play::player::read_input.in_set(PlaySet::Input))
        .add_systems(
            Update,
            (reconcile::<nvf_play::RefVisual>, drive)
                .chain()
                .after(PlaySet::Input)
                .before(PlaySet::Physics),
        )
        .init_resource::<nvf_play::activate::Target>()
        .init_resource::<nvf_play::activate::HudMessage>()
        .insert_resource(nvf_play::PlayWorld(nvf_play::PlayData {
            lo: Box::leak(Box::new(fnv_esm::LoadOrder::new(&[]).unwrap())),
            schema: Box::leak(Box::default()),
            index: Box::leak(Box::default()),
            world: 0,
            interior: None,
            eye: start,
            heading_deg: 0.,
            pitch_deg: 0.,
            auto_walk: 0.,
            start_at_cell_spot: false,
            packages: false,
        }))
        .add_message::<nvf_play::loading::TravelRequest>()
        .add_message::<nvf_play::OpenContainer>()
        .add_message::<nvf_play::RefChanged>()
        .add_message::<nvf_play::furniture::UseFurniture>()
        .add_message::<nvf_play::world_sounds::Activated>()
        .add_message::<nvf_play::terminal::OpenTerminal>()
        .add_message::<nvf_play::lockpick::OpenLockpick>()
        .add_message::<nvf_play::pickpocket::OpenPickpocket>()
        .add_message::<nvf_play::ui_sounds::UiSound>()
        .add_message::<nvf_play::activate::OblivionActivateEvent>()
        .add_systems(
            Update,
            (nvf_play::activate::activation_input(), activation)
                .chain()
                .in_set(PlaySet::Activation),
        )
        .add_systems(Update, packages.after(PlaySet::Scripts));
    (app, root, id)
}

#[test]
fn t70_mounted_package() {
    let mut distances = vec![];
    for (base, label, speed, scale) in [(4200, "Bay", 20, 1.), (7300, "Caballo", 70, 1.2)] {
        let (mut app, root, id) = mounted_scene(base, label, speed, scale);
        let start = app.world().resource::<Player>().feet;
        for _ in 0..6 {
            app.update();
        }
        let ai = app.world().resource::<OblivionAiSystemState>();
        assert_eq!(ai.npcs[&id].pos, start);
        assert_ne!(ai.npcs[&FormId(base + 3)].pos, start);
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::KeyW);
        for _ in 0..6 {
            app.update();
        }
        let p = app.world().resource::<Player>();
        assert!(p.feet[1] > start[1]);
        distances.push(p.feet[1] - start[1]);
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::KeyD);
        for _ in 0..5 {
            app.update();
        }
        let p = app.world().resource::<Player>();
        assert!(p.heading > 0. && p.feet[0] > start[0]);
        assert_eq!(
            p.feet,
            app.world()
                .resource::<SimState>()
                .world
                .peek(id)
                .unwrap()
                .pos
        );
        assert_eq!(
            p.feet,
            app.world()
                .get::<Transform>(root)
                .unwrap()
                .translation
                .to_array()
        );
        assert_eq!(
            p.feet,
            app.world().resource::<OblivionAiSystemState>().npcs[&id].pos
        );
        let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
        keys.reset_all();
        keys.press(KeyCode::KeyS);
        app.update();
        assert!(app.world().resource::<OblivionHorseMountState>().ride.speed < 0.);
        let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
        keys.reset_all();
        keys.press(KeyCode::KeyE);
        app.update();
        let w = app.world_mut();
        assert!(!w.resource::<OblivionHorseMountState>().mounted);
        assert!(mounted(Some(w.resource::<ScriptState>())).is_none());
        let p = w.resource::<Player>();
        assert_eq!(p.eye_height, nvf_play::player::EYE_HEIGHT);
        let at = w.resource::<SimState>().world.peek(id).unwrap().pos;
        assert!(Vec3::from(at).distance(p.feet.into()) > 40.);
        app.update();
        assert_ne!(
            app.world().resource::<OblivionAiSystemState>().npcs[&id].pos,
            at
        );
    }
    assert!(distances[1] > distances[0]);
}

fn installed_mount(root: &std::ffi::OsStr) -> (App, Entity, FormId) {
    let (mut app, entity, old) = mounted_scene(8200, "Roan", 40, 1.17);
    let plugins =
        [fnv_esm::Plugin::open(&std::path::Path::new(root).join("Data/Oblivion.esm")).unwrap()];
    let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
    let mut script = ScriptState::over_plugins(&plugins);
    let rt = script.rt.as_mut().unwrap();
    let forms = rt.game.world.forms;
    let refs = rt.game.world.placed;
    let mut sim = SimState {
        forms,
        refs,
        world: fnv_sim::World::new(forms, refs, default()),
    };
    let (&id, placed) = refs
        .iter()
        .find(|(id, r)| {
            nvf_play::activate::is_oblivion_horse_base(&sim, r.base)
                && sim.world.present(**id)
                && !rt.game.is_dead(**id)
        })
        .unwrap();
    let stats = decode_horse_creature_stats(&lo, placed.base);
    let mut hs = fnv_game::oblivion_living_world::HorseState::from_def(
        &fnv_game::oblivion_systems::HorseDef {
            form_id: id,
            name: String::new(),
            speed_mult: stats.speed_mult,
        },
        stats.base_health,
        false,
        stats.is_essential,
    );
    sim.world.get(id).unwrap().pos = [800., 800., 0.];
    let access = resolve_horse_mount_access(&rt.game, &sim.world, Some(&lo), id);
    assert!(
        try_mount_horse_and_report_theft(rt, Some(&mut sim), id, access, &mut hs, &mut default()).0
    );
    let mut ai = app.world_mut().resource_mut::<OblivionAiSystemState>();
    let mut npc = ai.npcs.remove(&old).unwrap();
    npc.form_id = id;
    ai.npcs.insert(id, npc);
    app.world_mut()
        .entity_mut(entity)
        .insert(nvf_play::RefVisual(id.0));
    app.insert_resource(sim)
        .insert_resource(script)
        .insert_resource(OblivionHorseMountState {
            mounted: true,
            mount_form_id: Some(id.0),
            horse_state: Some(hs),
            ..default()
        });
    (app, entity, id)
}

#[test]
fn t70_installed_pose() {
    let Ok(root) = std::env::var("NVF_OBLIVION_DATA") else {
        return;
    };
    let (mut app, entity, _) = installed_mount(root.as_ref());
    let assets = nvf_assets::data::GameData::open_for_plugins(
        &std::path::Path::new(&root).join("Data"),
        &["Oblivion.esm"],
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/nif"),
    )
    .unwrap();
    let rider = Arc::new(probe_skeleton(&assets, r"meshes\characters\_male\skeleton.nif").unwrap());
    let horse = Arc::new(probe_skeleton(&assets, HORSE_SKELETON_NIF).unwrap());
    // Measure the seat surface under ActorParent in the installed saddle's
    // bind space. Carry its clearance relative to the animated back.
    let saddle = assets.read(r"meshes\creatures\horse\saddle.nif").unwrap();
    let nif = fnv_nif::NifFile::parse(&saddle, Some(&assets.schema)).unwrap();
    let dec = fnv_nif::scene::Decoded::new(&nif, &saddle, &assets.schema);
    let pivot = Vec3::from(horse.bind_world[horse.by_name["ActorParent"]].translation);
    let mut top = f32::NEG_INFINITY;
    for obj in fnv_nif::scene::scene_objects(&nif, &dec) {
        let Some(raw) = dec
            .get(obj.block as i32)
            .and_then(|s| s.int("data"))
            .and_then(|id| dec.get(id as i32))
        else {
            continue;
        };
        let tr = obj.transform;
        let rot = Mat3::from_cols_array(&tr.rotation).transpose();
        let mesh = fnv_nif::scene::mesh_data(raw);
        for triangle in mesh.triangles {
            let [a, b, c] = triangle.map(|i| {
                Vec3::from(tr.translation) + rot * Vec3::from(mesh.positions[i as usize]) * tr.scale
            });
            let uv = Mat2::from_cols((b - a).truncate(), (c - a).truncate());
            if uv.determinant().abs() < 1e-5 {
                continue;
            }
            let w = uv.inverse() * (pivot - a).truncate();
            if w.min_element() >= 0. && w.x + w.y <= 1. {
                top = top.max(a.z + w.x * (b.z - a.z) + w.y * (c.z - a.z));
            }
        }
    }
    let seat_above_spine = top
        - horse.bind_world[horse.by_name["Bip02 Spine1"]]
            .translation
            .z;
    assert!(seat_above_spine.is_finite());
    let mut anim = Animator::new(
        rider.clone(),
        vec![Entity::PLACEHOLDER; rider.names.len()],
        Some("Bip01"),
    );
    let mut bp = BlendPlayer::new(
        vec![Entity::PLACEHOLDER; horse.names.len()],
        Arc::new(horse.locals.clone()),
    );
    let clips = [
        HORSE_IDLE_KF,
        HORSE_FORWARD_KF,
        HORSE_FAST_FORWARD_KF,
        HORSE_BACKWARD_KF,
        HORSE_JUMP_START_KF,
        HORSE_JUMP_LOOP_KF,
    ]
    .map(|key| {
        let clip = Arc::new(read_game_clip(&assets, key).unwrap());
        (key, Arc::new(bind_clip(&horse, clip)))
    });
    let mut seat_cache = SeatClip::default();
    let pelvis = rider.by_name["Bip01 Pelvis"];
    let head = rider.by_name["Bip01 Head"];
    let root_idx = rider.by_name["Bip01"];
    app.add_systems(
        Update,
        (move |mut h: ResMut<OblivionHorseMountState>,
               p: Res<Player>,
               roots: Query<&Transform>| {
            anim.begin();
            if !h.mounted {
                rider_layer(&mut anim, None);
                anim.end();
                anim.pose();
                assert!(anim.locals[root_idx].translation.length() < 0.01);
                assert!(!anim.layers.iter().any(|l| l.tag == RIDER_TAG));
                return;
            }
            let bound = clips
                .iter()
                .find(|(k, _)| *k == h.active_kf)
                .unwrap()
                .1
                .clone();
            pose_mount(&mut h, &mut bp, &horse, bound.clone(), 0.025);
            let clip = &bound.clip;
            seat_cache.pose(&mut anim, Some(&h.ride), false, |key| {
                clips.iter().find(|(path, _)| *path == key).map(|(_, c)| c.clip.clone())
            }).unwrap();
            anim.end();
            anim.advance(0.025, 1.);
            anim.pose();
            let tr = roots.get(entity).unwrap();
            let seat = tr.transform_point(h.ride.seat);
            let offset = rider_offset(&h.ride, p.heading, 1., Some(clip));
            let facing = Quat::from_rotation_z(-p.heading);
            let at = |i| {
                Vec3::from(p.feet) + offset + facing * Vec3::from(anim.model_space(i).translation)
            };
            let delta = (tr.rotation.inverse() * (at(pelvis) - seat)) / tr.scale.z;
            assert!(
                (58.0..85.).contains(&delta.z) && delta.y.abs() < 16. && delta.x.abs() < 16.,
                "{} {delta:?}",
                h.active_kf
            );
            assert!(
                (tr.rotation * Vec3::Y)
                    .dot(facing * Vec3::from(anim.model_space(pelvis).matrix3.y_axis))
                    > 0.8
            );
            // Compare against animated animal bones, not just the rider's
            // own offset. Verify that the legs straddle the moving saddle.
            let mut samples = Vec::new();
            bp.sample(&mut samples);
            let horse_at = |name: &str| {
                let mut node = Some(horse.by_name[name]);
                let mut point = Vec3::ZERO;
                while let Some(i) = node {
                    point = samples
                        .iter()
                        .find(|(k, _)| *k == i)
                        .map_or(&horse.locals[i], |(_, local)| local)
                        .transform_point(point);
                    node = horse.parents[i];
                }
                tr.transform_point(point)
            };
            let spine = horse_at("Bip02 Spine1");
            let above = at(pelvis).z - spine.z;
            assert!((8.0..60.0).contains(&above), "{} {above}", h.active_kf);
            let gap = above / tr.scale.z - seat_above_spine;
            if h.airborne {
                assert_eq!(h.ride.pad, 0.);
                assert!((11.0..31.0).contains(&gap), "{} gap={gap}", h.active_kf);
            } else {
                assert!((11.0..17.0).contains(&gap), "{} gap={gap}", h.active_kf);
            }
            let foot = |name: &str| tr.rotation.inverse() * (at(rider.by_name[name]) - seat);
            let left = foot("Bip01 L Foot");
            let right = foot("Bip01 R Foot");
            assert!(left.x * right.x < 0. && left.z < delta.z && right.z < delta.z);
            assert!(at(head).z > seat.z + 80.);
            assert!(
                at(head).z > horse_at("Bip02 Head").z,
                "{} head gap={}, saddle gap={gap}",
                h.active_kf,
                at(head).z - horse_at("Bip02 Head").z
            );
            assert!(
                (Vec3::from(p.feet) + offset + Vec3::Z * nvf_play::player::EYE_HEIGHT).z
                    > seat.z + 80.
            );
        })
        .in_set(PlaySet::Physics),
    );
    for keys in [
        vec![],
        vec![KeyCode::KeyW, KeyCode::KeyD],
        vec![KeyCode::KeyW, KeyCode::ShiftLeft],
        vec![KeyCode::KeyS],
        vec![KeyCode::KeyW, KeyCode::Space],
        vec![],
        vec![],
        vec![],
        vec![],
        vec![], // land before requesting dismount
        vec![KeyCode::KeyE],
    ] {
        let mut input = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
        input.reset_all();
        for key in keys {
            input.press(key);
        }
        for _ in 0..8 {
            app.update();
            app.world_mut()
                .resource_mut::<ButtonInput<KeyCode>>()
                .clear();
        }
    }
    assert!(!app.world().resource::<OblivionHorseMountState>().mounted);
}

fn reload(app: &mut App) {
    let world = app.world_mut();
    let mut script = world.remove_resource::<ScriptState>().unwrap();
    let rt = script.rt.as_mut().unwrap();
    let mut sim = world.resource_mut::<SimState>();
    nvf_play::script::with_world(rt, &mut sim, |rt| {
        let g = &mut rt.game;
        let bytes =
            fnv_game::snapshot_serde::snapshot_to_vec(&g.checked_snapshot().unwrap()).unwrap();
        let snap = fnv_game::snapshot_serde::snapshot_from_slice(&bytes).unwrap();
        let restored = fnv_sim::World::restore(g.world.forms, g.world.placed, &snap.sim).unwrap();
        *g = fnv_game::Game::restore(g.data, restored, g.cfg, &snap).unwrap();
    });
    world.insert_resource(script);
    let snap = snapshot_oblivion_world_caches(
        world.resource::<OblivionHorseMountState>(),
        &default(),
        &default(),
        &default(),
    );
    let mut horse = OblivionHorseMountState::default();
    hydrate_oblivion_world_caches(
        &snap,
        &mut horse,
        &mut default(),
        &mut default(),
        &mut default(),
    );
    assert!(horse.mounted_entity.is_none());
    world.insert_resource(horse);
}
#[test]
fn t70_restore_and_removed_rig() {
    for deleted in [true, false] {
        let (mut app, root, id) = mounted_scene(5000, "Cobre", 50, 1.);
        app.update();
        reload(&mut app);
        let g = &app
            .world()
            .resource::<ScriptState>()
            .rt
            .as_ref()
            .unwrap()
            .game;
        assert!(!g.is_dead(id));
        assert!(g.oblivion_scripts.riding_horse);
        assert_eq!(
            mounted(Some(app.world().resource::<ScriptState>())),
            Some(id)
        );
        assert!(app.world().resource::<SimState>().world.present(id));
        assert_eq!(
            app.world()
                .resource::<OblivionHorseMountState>()
                .mount_form_id,
            Some(id.0)
        );
        app.world_mut()
            .entity_mut(root)
            .remove::<nvf_play::RefVisual>();
        app.update();
        assert!(app.world().resource::<OblivionHorseMountState>().mounted);
        app.world_mut()
            .entity_mut(root)
            .insert(nvf_play::RefVisual(id.0));
        app.update();
        assert_eq!(
            app.world()
                .resource::<OblivionHorseMountState>()
                .mounted_entity,
            Some(root)
        );
        if deleted {
            app.world_mut()
                .resource_mut::<SimState>()
                .world
                .set_deleted(id, true)
                .unwrap();
        } else {
            app.world_mut().despawn(root);
        }
        app.update();
        assert!(!app.world().resource::<OblivionHorseMountState>().mounted);
        assert!(mounted(Some(app.world().resource::<ScriptState>())).is_none());
    }
}
#[test]
fn t70_jump_turn_wall_and_on_foot_restore() {
    let (mut app, _, id) = mounted_scene(6500, "Chestnut", 62, 1.);
    app.update();
    let mut ph = app.world_mut().resource_mut::<PhysState>();
    assert!(ph
        .world
        .add_static_box(727, [800., 910., 80.], [400., 6., 100.]));
    ph.world.update_queries();
    let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
    keys.press(KeyCode::KeyW);
    for _ in 0..28 {
        app.update();
    }
    let at = app.world().resource::<Player>().feet;
    assert!(at[1] > 810. && at[1] < 890., "{at:?}");
    let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
    keys.reset_all();
    keys.press(KeyCode::KeyA);
    keys.press(KeyCode::Space);
    app.update();
    app.world_mut()
        .resource_mut::<ButtonInput<KeyCode>>()
        .reset_all();
    for _ in 0..8 {
        app.update();
    }
    let p = app.world().resource::<Player>();
    assert!(p.heading < 0. && p.feet[2] > 10., "{:?}", p.feet);
    for _ in 0..32 {
        app.update();
    }
    assert!(!app.world().resource::<OblivionHorseMountState>().airborne);
    app.world_mut()
        .resource_mut::<ButtonInput<KeyCode>>()
        .press(KeyCode::KeyE);
    app.update();
    reload(&mut app);
    assert!(mounted(Some(app.world().resource::<ScriptState>())).is_none());
    assert!(!app.world().resource::<OblivionHorseMountState>().mounted);
    assert!(app.world().resource::<SimState>().world.present(id));
}

#[test]
fn t70_synthetic_scaled_seat_and_dismount() {
    use crate::playtest13_tests::make_test_clip;
    let names = ["Bip01", "Bip01 NonAccum", "Bip01 Pelvis"];
    let sk = Arc::new(nvf_assets::actor::PreparedSkeleton {
        parents: vec![None, Some(0), Some(1)],
        locals: vec![
            Transform::from_xyz(0., 0., 50.),
            Transform::IDENTITY,
            Transform::IDENTITY,
        ],
        bind_world: vec![bevy::math::Affine3A::IDENTITY; 3],
        by_name: names
            .iter()
            .enumerate()
            .map(|(i, n)| (n.to_string(), i))
            .collect(),
        ..default()
    });
    let mut animator = Animator::new(sk, vec![Entity::PLACEHOLDER; 3], Some("Bip01"));
    let seated = make_test_clip(&[("Bip01 NonAccum", [0., 0., 65.], 0)], 1.);
    let standing = make_test_clip(&[("Bip01 NonAccum", [0., 0., 47.], 25)], 1.);
    for scale in [0.8, 1.3] {
        let ride = Ride {
            seat: Vec3::new(0., 14., 45.),
            scale,
            ..default()
        };
        let yaw = std::f32::consts::FRAC_PI_2;
        animator.begin();
        animator.want(&standing, 1, 1., nvf_assets::anim_blend::Mode::Loop, 0.);
        rider_layer(&mut animator, Some((&ride, &seated)));
        animator.end();
        animator.pose();
        let at = rider_offset(&ride, yaw, 1., Some(&seated))
            + Quat::from_rotation_z(-yaw) * Vec3::from(animator.model_space(2).translation);
        assert!(
            at.distance(Vec3::new(14., 0., 110.) * scale) < 0.01,
            "{at:?}"
        );
        let padded = Ride { pad: 8., ..ride };
        let lifted = rider_offset(&padded, yaw, 1., Some(&seated));
        assert!(
            (lifted.z - rider_offset(&ride, yaw, 1., Some(&seated)).z - 8. * scale).abs() < 0.001
        );
        rider_layer(&mut animator, None);
        animator.pose();
        assert_eq!(animator.model_space(2).translation.z, 47.);
    }
}

#[test]
fn t91_dismount_releases_a_supported_character() {
    let (mut app, _, id) = mounted_scene(8400, "Monture", 40, 1.25);
    app.update();
    let at = app.world().resource::<Player>().feet;
    {
        let mut p = app.world_mut().resource_mut::<PhysState>();
        let ch = p.world.add_character(id.0, default(), at);
        let standing_height = ch.params.height;
        p.npcs.insert(
            id.0,
            nvf_play::phys::NpcBody {
                ch,
                prev_feet: at,
                velocity: [0.; 2],
                script_vel: Default::default(),
                jump: false,
                sink: 0.,
                lift: default(),
                standing_height,
                sneak_crouch: false,
            },
        );
    }
    app.update();
    {
        let mut p = app.world_mut().resource_mut::<PhysState>();
        let body = p.npcs.get_mut(&id.0).unwrap();
        body.ch.grounded = false;
        body.ch.ground_gap = None;
        body.ch.vertical_speed = -100.;
    }
    app.world_mut()
        .resource_mut::<ButtonInput<KeyCode>>()
        .press(KeyCode::KeyE);
    app.update();
    assert!(!app.world().resource::<OblivionHorseMountState>().mounted);
    let ch = &app.world().resource::<PhysState>().npcs[&id.0].ch;
    assert!(ch.grounded);
    assert_eq!(ch.ground_gap, Some(0.));
    assert_eq!(ch.vertical_speed, 0.);
}

#[test]
fn t101_dismount_during_hop() {
    let (mut app, _, _) = mounted_scene(7100, "Éclair", 58, 1.);
    app.update();
    app.world_mut()
        .resource_mut::<ButtonInput<KeyCode>>()
        .press(KeyCode::Space);
    app.update();
    assert!(app.world().resource::<OblivionHorseMountState>().airborne);
    let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
    keys.reset_all();
    keys.press(KeyCode::KeyE);
    app.update();
    assert!(!app.world().resource::<OblivionHorseMountState>().mounted);
}

#[test]
fn t101_installed_idle_ancestry() {
    nvf_assets::data::set_oblivion_game(true);
    let Ok(root) = std::env::var("NVF_OBLIVION_DATA") else {
        return;
    };
    let plugins =
        [fnv_esm::Plugin::open(&std::path::Path::new(&root).join("Data/Oblivion.esm")).unwrap()];
    let mut script = ScriptState::over_plugins(&plugins);
    let game = &mut script.rt.as_mut().unwrap().game;
    let sim = SimState {
        forms: game.world.forms,
        refs: game.world.placed,
        world: fnv_sim::World::new(game.world.forms, game.world.placed, default()),
    };
    let id = *game
        .world
        .placed
        .iter()
        .find(|(id, r)| {
            nvf_play::activate::is_oblivion_horse_base(&sim, r.base)
                && sim.world.present(**id)
                && !game.is_dead(**id)
        })
        .unwrap()
        .0;
    let root = FormId(0x8b876);
    let recovery = FormId(0x8b880);
    let pick = game.standing_idle(id, r"creatures\horse");
    assert_ne!(pick, Some(recovery));
    assert_eq!(game.idle_def(recovery).unwrap().parent, Some(root));
    assert_eq!(game.idle_def(recovery).unwrap().section, 4);
    assert!(!game.idle_allowed(id, root));
    assert_eq!(
        game.idle_def(recovery).unwrap().previous,
        Some(FormId(0x8b881))
    );
    nvf_assets::data::set_oblivion_game(false);
}

#[test]
fn t101_angled_exit_without_crossing_a_wall() {
    let exit = |sealed: bool| {
        resolve_safe_horse_dismount_position(
            [0., 0., 0.],
            0.,
            |_, to, _, _| !sealed && to[0].abs() > 20. && to[1].abs() > 20.,
            |_| Some((0., [0., 0., 1.])),
            |_, _, _| true,
        )
    };
    assert!(exit(false).is_some());
    assert_eq!(exit(true), None);
}

#[test]
fn t101_blocked_descent_returns_to_last_supported_pose() {
    exercise_landing(mounted_scene(8100, "Jument", 51, 1.).0);
    if let Some(root) = std::env::var_os("NVF_OBLIVION_DATA") {
        exercise_landing(installed_mount(&root).0);
    }
}

fn exercise_landing(mut app: App) {
    app.update();
    app.world_mut()
        .resource_mut::<ButtonInput<KeyCode>>()
        .press(KeyCode::Space);
    app.update();
    app.world_mut()
        .resource_mut::<ButtonInput<KeyCode>>()
        .reset_all();
    for _ in 0..14 {
        app.update();
    }
    let mut ph = app.world_mut().resource_mut::<PhysState>();
    // A rock edge only touches the elevated sweep when the mount comes down.
    assert!(ph
        .world
        .add_static_box(882, [814., 800., 17.], [10., 25., 17.]));
    ph.world.update_queries();
    for _ in 0..37 {
        app.update();
    }
    let horse = app.world().resource::<OblivionHorseMountState>();
    assert!(!horse.airborne && horse.ride.lift == 0. && horse.ride.jump_time == 0.);
    assert_eq!(horse.active_kf, HORSE_IDLE_KF);
    app.world_mut()
        .resource_mut::<ButtonInput<KeyCode>>()
        .press(KeyCode::KeyE);
    app.update();
    assert!(!app.world().resource::<OblivionHorseMountState>().mounted);
}

#[path = "riding/t132_tests.rs"]
mod t132_tests;

#[path = "riding/t141p1_tests.rs"]
mod t141p1_tests;

#[test]
fn t141p2_ground_crossfade() {
    use crate::playtest13_tests::make_test_clip;
    let mut sk = nvf_assets::actor::PreparedSkeleton::default();
    sk.locals.push(Transform::IDENTITY);
    sk.names.push(None);
    sk.bind_world.push(bevy::math::Affine3A::IDENTITY);
    sk.locals.push(Transform::IDENTITY);
    sk.parents.push(None);
    sk.parents.push(Some(0));
    sk.by_name.insert("ActorParent".into(), 1);
    sk.names.push(Some("ActorParent".into()));
    sk.bind_world.push(bevy::math::Affine3A::IDENTITY);
    let clip = |z, len, priority| {
        Arc::new(bind_clip(
            &sk,
            make_test_clip(&[("ActorParent", [0., 0., z], priority)], len),
        ))
    };
    let a = clip(10., 1., 17);
    let b = clip(40., 2., 31);
    for hz in [30., 60., 120.] {
        let dt = 1. / hz;
        let mut h = OblivionHorseMountState::default();
        let mut bp = BlendPlayer::new(vec![Entity::PLACEHOLDER; 2], Arc::new(sk.locals.clone()));
        pose_mount(&mut h, &mut bp, &sk, a.clone(), dt);
        let before = h.ride.phase;
        pose_mount(&mut h, &mut bp, &sk, b.clone(), dt);
        assert!(bp.layers[1].as_ref().is_some_and(|l| l.phase > before));
        assert!((10.01..20.).contains(&h.ride.seat.z));
        let initial = h.ride.seat.z;
        pose_mount(&mut h, &mut bp, &sk, a.clone(), dt);
        assert!((h.ride.seat.z - initial).abs() < 4.);
        for _ in 0..hz as usize {
            pose_mount(&mut h, &mut bp, &sk, b.clone(), dt);
            let sum = bp.layers.iter().flatten().map(|l| l.weight).sum::<f32>();
            assert!((sum - 1.).abs() < 1e-5);
        }
        assert_eq!(h.ride.seat.z, 40.);
        assert!(bp.layers[1].is_none());
    }
}

#[test]
fn t141p2_rider_samples_and_resets() {
    use crate::playtest13_tests::make_test_clip;
    let names = ["Root", "ActorParent", "Bip01 NonAccum", "Bip01 Spine"];
    let sk = Arc::new(nvf_assets::actor::PreparedSkeleton {
        parents: vec![None, Some(0), Some(0), Some(2)],
        names: names.iter().map(|n| Some(n.to_string())).collect(),
        locals: vec![Transform::IDENTITY; 4],
        bind_world: vec![bevy::math::Affine3A::IDENTITY; 4],
        by_name: names
            .iter()
            .enumerate()
            .map(|(i, n)| (n.to_string(), i))
            .collect(),
        ..default()
    });
    let clips = ["repos", "marche", "galop", "recul", "nage"].map(|key| {
        let z = key.len() as f32 * 10.;
        let c = make_test_clip(
            &[
                ("ActorParent", [0., 0., z], 12),
                ("Bip01 NonAccum", [0., 0., z], z as i32),
                ("Bip01 Spine", [1., 0., 0.], 20),
            ],
            z / 30.,
        );
        (key, Arc::new(bind_clip(&sk, c)))
    });
    let mut horse = OblivionHorseMountState::default();
    let mut bp = BlendPlayer::new(vec![Entity::PLACEHOLDER; 4], Arc::new(sk.locals.clone()));
    let mut anim = Animator::new(sk.clone(), vec![Entity::PLACEHOLDER; 4], None);
    let mut cache = SeatClip::default();
    for k in [0, 1, 2, 3, 0, 4, 1] {
        horse.active_kf = clips[k].0;
        horse.swimming = k == 4;
        pose_mount(&mut horse, &mut bp, &sk, clips[k].1.clone(), 0.025);
        anim.begin();
        cache
            .pose(&mut anim, Some(&horse.ride), k % 2 == 0, |key| {
                clips
                    .iter()
                    .find(|(name, _)| *name == key)
                    .map(|(_, c)| c.clip.clone())
            })
            .unwrap();
        anim.end();
        anim.pose();
        assert_eq!(anim.layers.len(), bp.layers.iter().flatten().count());
        assert!((anim.locals[2].translation.z - horse.ride.seat.z).abs() < 1e-3);
        assert!((anim.locals[2].translation.z - horse.ride.pelvis.unwrap()).abs() < 1e-3);
        if k % 2 == 0 {
            assert_eq!(anim.locals[3], Transform::IDENTITY);
        }
    }
    assert!(cache
        .pose(&mut anim, Some(&horse.ride), true, |_| None)
        .is_none());
    assert!(anim.layers.is_empty());
    horse.ride = default();
    horse.active_kf = clips[0].0;
    pose_mount(&mut horse, &mut bp, &sk, clips[0].1.clone(), 0.01);
    assert_eq!(bp.layers.iter().flatten().count(), 1);
    pose_mount(&mut horse, &mut bp, &sk, clips[2].1.clone(), 1.);
    assert_eq!(bp.layers[0].as_ref().unwrap().weight, 1.);
}
