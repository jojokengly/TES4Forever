use super::*;
use crate::equipment_pose::{pitched_arms, BowMount};
use bevy::math::Affine3A;
use nvf_assets::{
    actor::{probe_skeleton, read_game_clip},
    anim_blend::{Animator, Mode},
};
use std::sync::Arc;
fn assets() -> Option<GameData> {
    let root = std::env::var("NVF_OBLIVION_DATA").ok()?;
    nvf_assets::data::set_oblivion_game(true);
    Some(
        GameData::open_for_plugins(
            &std::path::Path::new(&root).join("Data"),
            &["Oblivion.esm"],
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/nif"),
        )
        .unwrap(),
    )
}
fn pose(data: &GameData, rig: &str, clip: &str, phase: f32) -> Animator {
    let skel =
        Arc::new(probe_skeleton(data, &format!(r"meshes\characters\{rig}\skeleton.nif")).unwrap());
    let k = read_game_clip(data, &format!(r"meshes\characters\{rig}\{clip}.kf")).unwrap();
    let mut a = Animator::new(
        skel.clone(),
        vec![Entity::PLACEHOLDER; skel.names.len()],
        Some("Bip01"),
    );
    a.begin();
    let layer = a.want(&Arc::new(k), 1, 1., Mode::Once, 0.);
    a.layers[layer].time = phase * a.layers[layer].clip.length();
    a.end();
    a.pose();
    a
}
fn bone(a: &Animator, name: &str) -> Affine3A {
    a.model_space(a.skel.by_name[name])
}
#[test]
fn t82_installed_arms() {
    let Some(data) = assets() else { return };
    for k in ["onehandidle", "onehandattackright", "blockidle", "bowidle"] {
        let a = pose(&data, "_1stperson", k, 0.5);
        let camera = Vec3::from(bone(&a, "Camera01").translation);
        let root = Transform::from_xyz(15., 30., -11.)
            .with_rotation(Quat::from_rotation_z(0.71))
            .with_scale(Vec3::splat(1.1));
        let eye = root.transform_point(camera);
        for pitch in [35_f32.to_radians(), -35_f32.to_radians()] {
            let posed = pitched_arms(
                root,
                camera,
                pitch,
                true,
                a.skel.by_name.contains_key("Bip01 Looking"),
            );
            assert_eq!(pitched_arms(root, camera, pitch, false, false), root);
            assert_eq!(pitched_arms(root, camera, pitch, true, true), root);
            assert!(posed.transform_point(camera).distance(eye) < 0.001);
            for node in ["Weapon", "Bip01 L Forearm", "Bip01 L ForearmTwist", "Torch"] {
                let tip = bone(&a, node).transform_point3(Vec3::Y * 25.);
                let expected = eye
                    + Quat::from_axis_angle(root.rotation * Vec3::X, pitch)
                        * (root.transform_point(tip) - eye);
                assert!(
                    posed.transform_point(tip).distance(expected) < 0.001,
                    "{k} {node}"
                );
            }
        }
    }
}
type Object = (String, Vec<String>, Affine3A, Vec<Vec3>);
fn objects(
    data: &GameData,
    material: &str,
    key: &str,
) -> (Vec<Object>, Vec<nvf_assets::model::ModelNode>) {
    let bytes = data
        .read(&format!(r"meshes\weapons\{material}\{key}.nif"))
        .unwrap();
    let nf = fnv_nif::NifFile::parse(&bytes, Some(&data.schema)).unwrap();
    let dec = fnv_nif::scene::Decoded::new(&nf, &bytes, &data.schema);
    let scene = fnv_nif::scene::scene_objects(&nf, &dec);
    let objects = scene
        .iter()
        .map(|obj| {
            let mut at = Some(obj);
            let mut ancestors = vec![];
            let mut m = Affine3A::IDENTITY;
            while let Some(node) = at {
                if node.block != obj.block {
                    ancestors.extend(node.name.clone());
                }
                let t = node.transform;
                m = Affine3A::from_mat3_translation(
                    Mat3::from_cols_array(&t.rotation).transpose() * t.scale,
                    t.translation.into(),
                ) * m;
                at = node
                    .parent
                    .and_then(|p| scene.iter().find(|n| n.block == p));
            }
            let pts = dec
                .get(obj.block as i32)
                .and_then(|s| s.int("data"))
                .and_then(|k| dec.get(k as i32))
                .map(|s| {
                    fnv_nif::scene::mesh_data(s)
                        .positions
                        .into_iter()
                        .map(|p| m.transform_point3(p.into()))
                        .collect()
                })
                .unwrap_or_default();
            (obj.name.clone().unwrap_or_default(), ancestors, m, pts)
        })
        .collect();
    (objects, nvf_assets::model::model_nodes(&scene).0)
}
#[test]
fn t82_installed_pickup() {
    let Some(data) = assets() else { return };
    for m in ["iron", "steel"] {
        let (shapes, _) = objects(&data, m, "arrow");
        let rendered: Vec<_> = shapes
            .iter()
            .filter(|(name, parents, _, v)| {
                !v.is_empty() && nvf_play::dropped::visible_ammo_shape(true, Some(name), parents)
            })
            .collect();
        assert_eq!(rendered.len(), 1);
        let shaft = &rendered[0].3;
        assert!(shaft.iter().any(|p| p.y < -40.) && shaft.iter().any(|p| p.y > -1.));
        assert!(shapes.iter().filter(|x| !x.3.is_empty()).count() > 1);
    }
}
#[test]
fn t82_installed_grip() {
    let Some(data) = assets() else { return };
    for (clip, phase) in [("bowidle", 0.5), ("bowattack", 0.8)] {
        let a = pose(&data, "_male", clip, phase);
        let hand = bone(&a, "Bip01 L Hand");
        let palm = bone(&a, "Torch");
        let (mesh, nodes) = objects(&data, "iron", "bow");
        let socket = mesh.iter().find(|x| x.0 == "ArrowBone").unwrap().2;
        let bow = BowMount::from_nodes(&a.skel, None, &nodes);
        let mount = hand * bow.pose(&a, true, None).compute_affine();
        let center = mount.transform_point3(socket.translation.into());
        for finger in [
            "Bip01 L Finger1",
            "Bip01 L Finger12",
            "Bip01 L Finger4",
            "Bip01 L Finger42",
        ] {
            assert!(center.distance(bone(&a, finger).translation.into()) < 4.5);
        }
        let aim = Vec3::new(0.3, 0.8, 0.5).normalize();
        let aimed = hand * bow.pose(&a, true, Some(aim)).compute_affine() * socket;
        assert!(aimed.transform_vector3(Vec3::Y).normalize().dot(aim) > 0.999);

        assert!(
            mount
                .transform_vector3(Vec3::Y)
                .normalize()
                .dot(palm.transform_vector3(Vec3::Y).normalize())
                > 0.999
        );
    }
}
#[test]
fn t82_installed_holster() {
    let Some(data) = assets() else { return };
    let a = pose(&data, "_male", "idle", 0.5);
    for m in ["iron", "steel"] {
        let (shapes, nodes) = objects(&data, m, "bow");
        let bow = BowMount::from_nodes(&a.skel, Some(a.skel.by_name["BackWeapon"]), &nodes);
        let mount = bone(&a, "BackWeapon") * bow.pose(&a, false, None).compute_affine();
        let points = shapes
            .iter()
            .flat_map(|s| s.3.iter())
            .map(|&p| mount.transform_point3(p));
        let (min, max) = points.fold((f32::INFINITY, f32::NEG_INFINITY), |(l, h), p| {
            (l.min(p.z), h.max(p.z))
        });
        assert!(max - min > 55.);
        assert!(
            max < bone(&a, "Bip01 Head").translation.z + 24.,
            "{min} {max}"
        );
        assert!(
            (min + max) * 0.5 < bone(&a, "Bip01 Spine2").translation.z,
            "{min} {max}"
        );
    }
}

// Authored scene nodes at the NIF decoder boundary, without an archive.
fn node(
    id: usize,
    name: &str,
    parent: Option<usize>,
    children: Vec<usize>,
) -> fnv_nif::scene::SceneObject {
    fnv_nif::scene::SceneObject {
        block: id,
        type_name: "NiNode".into(),
        name: Some(name.into()),
        parent,
        children,
        transform: fnv_nif::scene::Transform::IDENTITY,
        is_node: true,
    }
}
#[test]
fn t82_projectile_subtrees() {
    let mut scene = [
        node(0, "Racine", None, vec![1, 2]),
        node(1, "Flèche", Some(0), vec![]),
        node(2, "ArrowQuiver", Some(0), vec![3, 4]),
        node(3, "Arrow1", Some(2), vec![]),
        node(4, "ArrowQuiver:0", Some(2), vec![]),
    ];
    for obj in scene.iter_mut().filter(|o| o.children.is_empty()) {
        obj.is_node = false;
        obj.type_name = "NiTriShape".into();
    }
    let rendered = |single| {
        scene
            .iter()
            .filter(|o| !o.is_node)
            .filter(|o| {
                let parents: Vec<_> = o
                    .parent
                    .and_then(|i| scene[i].name.clone())
                    .into_iter()
                    .collect();
                nvf_play::dropped::visible_ammo_shape(single, o.name.as_deref(), &parents)
            })
            .map(|o| o.block)
            .collect::<Vec<_>>()
    };
    assert_eq!(rendered(true), [1]);
    assert_eq!(rendered(false), [1, 3, 4]);
    assert!(!nvf_play::dropped::visible_ammo_shape(
        true,
        Some("ArrowQUIVER"),
        &[]
    ));
    assert!(nvf_play::dropped::visible_ammo_shape(true, None, &[]));
}
#[test]
fn t82_offset_model_and_modified_skeleton() {
    let mut skel = nvf_assets::actor::PreparedSkeleton::default();
    for (name, parent, pos) in [
        ("Root", None, Vec3::ZERO),
        ("Bip01 L Hand", Some(0), Vec3::new(-20., 4., 100.)),
        ("Torch", Some(1), Vec3::new(3., 8., -2.)),
        ("Bip01 Spine2", Some(0), Vec3::Z * 110.),
        ("Bip01 Pelvis", Some(0), Vec3::Z * 70.),
        ("BackWeapon", Some(0), Vec3::new(-18., -11., 135.)),
    ] {
        let i = skel.names.len();
        skel.by_name.insert(name.into(), i);
        skel.names.push(Some(name.into()));
        skel.parents.push(parent);
        skel.locals.push(Transform::from_translation(pos));
        skel.bind_world.push(Affine3A::from_translation(pos));
    }
    skel.locals[2].rotation = Quat::from_rotation_x(0.6);
    let a = Animator::new(Arc::new(skel), vec![Entity::PLACEHOLDER; 6], None);
    let mut scene = [
        node(0, "Arc", None, vec![1]),
        node(1, "Grip", Some(0), vec![2]),
        node(2, "ArrowBone", Some(1), vec![]),
    ];
    scene[1].transform.translation = [5., -7., 0.];
    scene[2].transform.translation = [0., 0., 4.];
    let (nodes, _) = nvf_assets::model::model_nodes(&scene);
    let bow = BowMount::from_nodes(&a.skel, Some(5), &nodes);
    let pivot = Vec3::new(5., -7., 4.);
    let drawn = bone(&a, "Bip01 L Hand") * bow.pose(&a, true, None).compute_affine();
    assert!(
        drawn
            .transform_point3(pivot)
            .distance(bone(&a, "Torch").translation.into())
            < 0.001
    );
    let back = bone(&a, "BackWeapon") * bow.pose(&a, false, None).compute_affine();
    assert!(
        back.transform_point3(pivot)
            .distance(Vec3::new(0., -11., 100.))
            < 0.001
    );
    assert!(
        drawn
            .transform_vector3(Vec3::Y)
            .normalize()
            .dot(bone(&a, "Torch").transform_vector3(Vec3::X).normalize())
            > 0.999
    );
}

#[test]
fn t83_installed_torch() {
    let Some(data) = assets() else { return };
    let root = std::env::var("NVF_OBLIVION_DATA").unwrap();
    let plugins =
        [fnv_esm::Plugin::open(&std::path::Path::new(&root).join("Data/Oblivion.esm")).unwrap()];
    let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
    let schema = fnv_esm::Schema::load_dir(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/oblivion"),
    )
    .unwrap();
    let mut script = nvf_play::script::ScriptState::over_plugins(&plugins);
    let game = &mut script.rt.as_mut().unwrap().game;
    game.new_game();
    let id = FormId(crate::world::TORCH02_FORM_ID);
    game.world.add_item(FormId::PLAYER_REF, id, 1).unwrap();
    game.world.equip(FormId::PLAYER_REF, id).unwrap();
    let held =
        crate::torch::resolve(&lo, &schema, crate::torch::equipped(&game.world).unwrap()).unwrap();
    assert_eq!(held.id, id);
    let bytes = data.read(&format!(r"meshes\{}", held.path)).unwrap();
    let nf = fnv_nif::NifFile::parse(&bytes, Some(&data.schema)).unwrap();
    let dec = fnv_nif::scene::Decoded::new(&nf, &bytes, &data.schema);
    let (nodes, _) = nvf_assets::model::model_nodes(&fnv_nif::scene::scene_objects(&nf, &dec));
    let tip = Vec3::from(nvf_assets::model::attach_light(&nodes).unwrap().translation);
    for rig in ["_male", "_1stperson"] {
        let mut a = pose(&data, rig, "idle", 0.5);
        let clip =
            read_game_clip(&data, crate::torch::clip_path(rig == "_1stperson", false)).unwrap();
        let other = a.locals[a.skel.by_name["Bip01 R Hand"]];
        assert!(crate::torch::pose(&mut a, &clip, 0.3).is_some());
        assert_eq!(other, a.locals[a.skel.by_name["Bip01 R Hand"]]);
        let torch = bone(&a, "Torch");
        let palm = bone(&a, "Bip01 L Hand");
        assert!(
            torch.translation.y > 12. && torch.translation.z > 80.,
            "{rig} {:?}",
            torch.translation
        );
        assert!(torch.translation.distance(palm.translation) < 10.);
        assert!(torch.matrix3.y_axis.z > 0.8);
        assert!(torch.transform_point3(tip).z > palm.translation.z + 20.);
        if rig == "_1stperson" {
            let eye = Vec3::from(bone(&a, "Camera01").translation);
            for pitch in [-0.6, 0.6] {
                let root = pitched_arms(Transform::IDENTITY, eye, pitch, true, false);
                let tip = torch.transform_point3(tip);
                assert!(
                    root.transform_point(tip)
                        .distance(eye + Quat::from_rotation_x(pitch) * (tip - eye))
                        < 0.001
                );
            }
        }
    }
}

#[test]
fn t83_custom_torch_chain() {
    use crate::playtest13_tests::make_test_clip;
    let mut skel = nvf_assets::actor::PreparedSkeleton::default();
    for (i, name) in [
        "Root",
        "Bip01 L Clavicle",
        "Bip01 L Hand",
        "Torch",
        "Weapon",
    ]
    .into_iter()
    .enumerate()
    {
        skel.by_name.insert(name.into(), i);
        skel.names.push(Some(name.into()));
        skel.parents
            .push(if i == 4 { Some(0) } else { i.checked_sub(1) });
        skel.locals.push(Transform::IDENTITY);
        skel.bind_world.push(Affine3A::IDENTITY);
    }
    let mut a = Animator::new(Arc::new(skel), vec![Entity::PLACEHOLDER; 5], None);
    let clip = make_test_clip(
        &[
            ("Bip01 L Hand", [3., 15., 25.], 0),
            ("Torch", [2., 1., 0.], 0),
            ("Weapon", [10., 0., 0.], 0),
        ],
        1.,
    );
    assert!(crate::torch::pose(&mut a, &clip, 0.1).is_some());
    assert_eq!(
        Vec3::from(bone(&a, "Torch").translation),
        Vec3::new(5., 16., 25.)
    );
    assert_eq!(bone(&a, "Weapon"), Affine3A::IDENTITY);
}

#[test]
fn t91_installed_swap() {
    let Some(data) = assets() else { return };
    let baseline = pose(&data, "_1stperson", "onehandidle", 0.5);
    for bow in ["bowidle", "bowattack"] {
        let mut a = pose(&data, "_1stperson", "onehandidle", 0.5);
        a.layers[0].tag = 40;
        if bow == "bowattack" {
            let torch = pose(&data, "_1stperson", "torchidle", 0.5);
            a.want(&torch.layers[0].clip, 45, 1., Mode::Loop, 0.);
        }
        crate::equipment_pose::reset_weapon_pose(&mut a, 40, 70, &[45, 46, 50, 60, 75]);
        let draw = pose(&data, "_1stperson", bow, 0.5);
        let bi = a.restart(&draw.layers[0].clip, 70, 1., Mode::Once, 0.);
        a.layers[bi].time = draw.layers[0].time;
        a.pose();
        a.layers[bi].rate = 0.;
        crate::equipment_pose::reset_weapon_pose(&mut a, 40, 70, &[45, 46, 50, 60, 75]);
        a.begin();
        let clip = baseline.layers[0].clip.clone();
        let idx = a.want(&clip, 40, 1., Mode::Loop, 0.);
        a.layers[idx].time = baseline.layers[0].time;
        a.end();
        a.pose();
        for name in ["Bip01 R Hand", "Weapon"] {
            assert!(
                bone(&a, name).abs_diff_eq(bone(&baseline, name), 0.001),
                "{bow} {name}"
            );
        }
    }
}

#[test]
fn t101_installed_swap_motion() {
    let Some(data) = assets() else { return };
    use crate::equipment_pose::weapon_stance;
    use fnv_combat::oblivion::OblivionWeaponKind as K;
    let model = fnv_sim::FormId(9300);
    assert_eq!(
        weapon_stance(Some(model), Some((fnv_sim::FormId(9200), K::Bow)), "1hm"),
        "1hm"
    );
    for (kind, new) in [
        (K::Blade1H, "onehandidle"),
        (K::Blunt1H, "onehandidle"),
        (K::Blade2H, "twohandidle"),
        (K::Blunt2H, "twohandidle"),
        (K::HandToHand, "handtohandidle"),
        (K::Staff, "staffidle"),
    ] {
        let prefix = weapon_stance(Some(model), Some((model, kind)), "2hm");
        let path = format!(
            "{}idle",
            fnv_actor::weapon::oblivion_stance_prefix(prefix).unwrap()
        );
        assert_eq!(path, new);
        let mut a = pose(&data, "_1stperson", "bowattack", 0.6);
        a.layers[0].tag = 70;
        a.layers[0].rate = 0.;
        let old = pose(&data, "_1stperson", "bowforward", 0.2);
        let movement = a.want(&old.layers[0].clip, 10, 1., Mode::Loop, 0.);
        a.layers[movement].rate = 0.;
        a.pose();
        crate::equipment_pose::reset_weapon_pose(&mut a, 40, 70, &[45, 46, 50, 60, 75]);
        let baseline = pose(&data, "_1stperson", &path, 0.4);
        a.begin();
        let i = a.want(&baseline.layers[0].clip, 40, 1., Mode::Loop, 0.);
        a.layers[i].time = baseline.layers[0].time;
        a.end();
        a.pose();
        assert!(
            a.layers.iter().all(|l| l.tag != 10),
            "old drawn movement layer survived {new}"
        );
        for n in ["Weapon", "Bip01 R Hand"] {
            assert!(
                bone(&a, n).abs_diff_eq(bone(&baseline, n), 0.001),
                "{new} {n}"
            );
        }
    }
}

#[test]
fn t101_installed_archer_mount_and_inventory() {
    use crate::equipment_pose::{resolved_hands, ActorBow};
    use fnv_actor::player_clips::{WeaponHands, WeaponPhase};
    let Some(data) = assets() else { return };
    let (mesh, nodes) = objects(&data, "iron", "bow");
    let arrow = mesh.iter().find(|o| o.0 == "ArrowBone").unwrap().2;
    for path in [
        r"meshes\creatures\skeleton\skeleton.nif",
        r"meshes\characters\_male\skeleton.nif",
    ] {
        let skel = probe_skeleton(&data, path).unwrap();
        let bow = ActorBow::new(&skel, &nodes, Affine3A::IDENTITY).unwrap();
        assert_eq!(bow.hand, skel.by_name["Bip01 L Hand"]);
        let grip = bow.drawn.compute_affine() * arrow;
        assert!(
            Vec3::from(grip.translation)
                .distance(crate::combat_render::oblivion_bow_grip_translation(&skel))
                < 0.1
        );
        if let Some(&socket) = skel.by_name.get("Torch") {
            let palm = skel.bind_world[bow.hand].inverse() * skel.bind_world[socket];
            assert!(
                grip.transform_vector3(Vec3::Y)
                    .normalize()
                    .dot(palm.transform_vector3(Vec3::X).normalize())
                    > 0.99
            );
        }
    }
    let (parts, _) = objects(&data, "iron", "longsword");
    assert!(parts
        .iter()
        .any(|(name, names, ..)| nvf_assets::actor::scabbard_node(name)
            || names.iter().any(|n| nvf_assets::actor::scabbard_node(n))));
    for out in [false, true] {
        let stale = WeaponHands {
            phase: WeaponPhase::Drawing,
            in_hand: !out,
            ..default()
        };
        let hand = resolved_hands(stale, out, true);
        assert_eq!(hand.in_hand, out);
        assert_eq!(
            nvf_assets::actor::weapon_part_visible(false, true, hand.in_hand, true),
            !out
        );
        assert_eq!(resolved_hands(stale, out, false).in_hand, !out);
    }
}

#[test]
fn t106_installed_staff_socket() {
    let Some(data) = assets() else { return };
    let skel = probe_skeleton(&data, r"meshes\characters\_male\skeleton.nif").unwrap();
    let bone = skel.by_name["BackWeapon"];
    let socket = skel.bind_world[bone];
    for path in [
        r"meshes\staffs\shamangoblinstaff.nif",
        r"meshes\weapons\skullofcorruption\staff.nif",
    ] {
        let bytes = data.read(path).unwrap();
        let file = fnv_nif::NifFile::parse(&bytes, Some(&data.schema)).unwrap();
        let dec = fnv_nif::scene::Decoded::new(&file, &bytes, &data.schema);
        let nodes = fnv_nif::scene::scene_objects(&file, &dec);
        let t = &nodes[0].transform;
        let root = Affine3A::from_mat3_translation(
            Mat3::from_cols_array(&t.rotation).transpose() * t.scale,
            t.translation.into(),
        );
        let mut lo = Vec3::splat(f32::MAX);
        let mut hi = Vec3::splat(f32::MIN);
        for (i, block) in dec.blocks.iter().enumerate() {
            if dec.is_a(i, "NiTriBasedGeomData") {
                for v in fnv_nif::scene::mesh_data(block.as_ref().unwrap()).positions {
                    let p = root.transform_point3(v.into());
                    lo = lo.min(p);
                    hi = hi.max(p);
                }
            }
        }
        let mount = crate::equipment_pose::StaffMount::new(&skel, bone, root, (lo, hi)).unwrap();
        let at = socket * mount.back.compute_affine();
        let head = at.transform_point3(Vec3::Y * hi.y);
        let tail = at.transform_point3(Vec3::Y * lo.y);
        let mid = (head + tail) * 0.5;
        assert!(
            head.z > socket.translation.z
                && tail.z < skel.bind_world[skel.by_name["Bip01 Pelvis"]].translation.z
        );
        assert!((head.x - tail.x).abs() > 20. && (mid.y - socket.translation.y).abs() < 1.);
        assert!((mid.z - 80.).abs() < 3.);
        assert!(mount.drawn.compute_affine().abs_diff_eq(root, 0.001));
    }
}

#[test]
fn t132_installed_seated_grips() {
    use crate::riding::{rider_layer, weapon_hold, Ride, SeatClip};
    let Some(data) = assets() else {
        return;
    };
    let (_, nodes) = objects(&data, "iron", "bow");
    let mut cache = SeatClip::default();
    let ride = Ride {
        phase: 0.45,
        ..default()
    };
    for path in [
        crate::world::HORSE_IDLE_KF,
        crate::world::HORSE_FAST_FORWARD_KF,
    ] {
        let gait = Arc::new(read_game_clip(&data, path).unwrap());
        for (slot, hand) in [
            ("onehandidle", "Bip01 R Hand"),
            ("twohandidle", "Bip01 R Hand"),
            ("bowidle", "Bip01 L Hand"),
            ("bowattack", "Bip01 R Hand"),
            ("castself", "Bip01 R Hand"),
        ] {
            let standing = pose(&data, "_male", slot, 0.5);
            let mut seated = Animator::new(
                standing.skel.clone(),
                vec![Entity::PLACEHOLDER; standing.skel.names.len()],
                Some("Bip01"),
            );
            let clips = cache.for_pose(gait.clone(), true);
            seated.begin();
            rider_layer(&mut seated, Some((&ride, &clips)));
            let weapon = Arc::new(weapon_hold(&standing.layers[0].clip));
            let i = seated.want(&weapon, 1, 1., Mode::Once, 0.);
            seated.layers[i].time = weapon.length() * 0.5;
            seated.end();
            seated.pose();
            let arm_frame = |a: &Animator| bone(a, "Bip01 Pelvis").inverse() * bone(a, hand);
            assert!(
                arm_frame(&standing).abs_diff_eq(arm_frame(&seated), 0.01),
                "{slot} {:?} {:?}",
                arm_frame(&standing),
                arm_frame(&seated)
            );
            if matches!(slot, "bowidle" | "bowattack") {
                let socket = |a: &Animator| bone(a, "Bip01 Pelvis").inverse() * bone(a, "Torch");
                assert!(
                    socket(&seated).abs_diff_eq(socket(&standing), 0.001),
                    "{path} {slot} socket"
                );
                let bow = BowMount::from_nodes(&standing.skel, None, &nodes);
                let grip = |a: &Animator| bow.pose(a, true, None).compute_affine();
                assert!(
                    grip(&seated).abs_diff_eq(grip(&standing), 0.001),
                    "{path} {slot} grip"
                );
            }
            let mut rest = Animator::new(
                standing.skel.clone(),
                vec![Entity::PLACEHOLDER; standing.skel.names.len()],
                Some("Bip01"),
            );
            rest.begin();
            rider_layer(&mut rest, Some((&ride, &gait)));
            rest.end();
            rest.pose();
            assert!(bone(&seated, "Bip01 Pelvis").abs_diff_eq(bone(&rest, "Bip01 Pelvis"), 0.01));
            assert!(
                bone(&seated, hand)
                    .translation
                    .distance(bone(&rest, hand).translation)
                    > 3.
            );
        }
    }
}

#[test]
fn t141p1_installed_armed_spine_tracks_base_idle() {
    use crate::riding::WeaponPose;
    let Some(data) = assets() else { return };
    let mut base = pose(&data, "_male", "idle", 0.);
    for name in ["onehandidle", "twohandidle", "bowidle"] {
        let stance = pose(&data, "_male", name, 0.);
        let grip = WeaponPose::Grip.clip(&stance.layers[0].clip);
        let mut armed = pose(&data, "_male", "idle", 0.);
        let hold = armed.want(&grip, 2, 1., Mode::Loop, 0.);
        assert!(!grip.tracks.is_empty());
        for i in 0..32 {
            let phase = i as f32 / 16.;
            base.layers[0].time = phase.fract() * base.layers[0].clip.length();
            armed.layers[0].time = base.layers[0].time;
            armed.layers[hold].time = phase * grip.length();
            base.pose();
            armed.pose();
            for node in ["Bip01 Spine", "Bip01 Spine2", "Bip01 Head"] {
                assert!(bone(&base, node).abs_diff_eq(bone(&armed, node), 0.001), "{name} {node} {phase}");
            }
        }
        assert!(WeaponPose::select(true, true, false, true, false).is_none());
        let aimed = WeaponPose::select(true, true, false, true, true).unwrap();
        assert!(Arc::ptr_eq(&aimed.clip(&stance.layers[0].clip), &stance.layers[0].clip));
    }
}
