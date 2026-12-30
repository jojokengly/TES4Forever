//! #140 (`spell_geometry::direction_to` multi-collider / hollow-AABB fallback) controls.
use super::*;
use crate::headless_nav::spell_geometry::direction_to;
use fnv_collide::{CollisionObject, Iso, Motion, Shape};
use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_phys::{layers, Filter, PhysWorld, RefPose};
use std::path::Path;
use std::sync::Arc;

fn static_box(center: [f32; 3], half: [f32; 3]) -> CollisionObject {
    CollisionObject {
        node: None,
        node_block: 0,
        node_transform: Iso::IDENTITY,
        body_transform: Iso {
            translation: center,
            rotation: Iso::IDENTITY.rotation,
        },
        motion: Motion::Static,
        layer: layers::STATIC,
        mass: 0.0,
        friction: 0.5,
        restitution: 0.0,
        shape: Arc::new(Shape::Box { half_extents: half }),
        shell: 0.0,
        material: None,
        wind: false,
    }
}

fn identity_pose(form_id: u32, position: [f32; 3]) -> RefPose {
    RefPose {
        form_id,
        position,
        rotation: Iso::IDENTITY.rotation,
        scale: 1.0,
    }
}

fn hollow_ring(form_id: u32, origin: [f32; 3]) -> (RefPose, Vec<CollisionObject>) {
    // 4 separate panel colliders forming a hollow square ring around `origin`
    // (radius 100u, wall thickness 10u, height 200u, center is empty air).
    let objs = vec![
        static_box([100.0, 0.0, 100.0], [10.0, 100.0, 100.0]),
        static_box([-100.0, 0.0, 100.0], [10.0, 100.0, 100.0]),
        static_box([0.0, 100.0, 100.0], [100.0, 10.0, 100.0]),
        static_box([0.0, -100.0, 100.0], [100.0, 10.0, 100.0]),
    ];
    (identity_pose(form_id, origin), objs)
}

#[test]
fn spell_140_synthetic_hollow_ring_controls() {
    let f = Filter::default();

    // Control 6a: Eye inside hollow ring (union `near == eye` -> skipped, union `centre` is empty?
    // Offset eye slightly so a ray toward union centre hits no panel or stops short of panel).
    let mut w = PhysWorld::new(Default::default());
    let (pose, objs) = hollow_ring(0x5001, [0.0, 0.0, 0.0]);
    w.add_ref(&pose, &objs);
    w.update_queries();
    let eye_inside = [10.0, 0.0, 100.0];
    let dir_in = direction_to(&mut w, eye_inside, FormId(0x5001), 500.0)
        .expect("eye inside hollow multi-collider ring must hit a visible panel");
    let hit = w.queries().ray(eye_inside, dir_in, 500.0, &f).unwrap();
    assert!(matches!(hit.owner, fnv_phys::Owner::Ref { form_id: 0x5001, .. }));

    // Control 6b: Eye outside hollow ring with a narrow pillar occluding the union centre/level ray,
    // while the outer side panels remain clearly unobstructed.
    let mut w_pillar = PhysWorld::new(Default::default());
    let (pose, objs) = hollow_ring(0x5001, [0.0, 0.0, 0.0]);
    w_pillar.add_ref(&pose, &objs);
    // Narrow pillar directly between eye (-300, 0, 100) and (-100, 0, 100) near face center.
    w_pillar.add_ref(&identity_pose(0x5002, [-200.0, 0.0, 100.0]), &[static_box([0.0, 0.0, 0.0], [10.0, 20.0, 150.0])]);
    w_pillar.update_queries();
    let eye_out = [-300.0, 0.0, 100.0];
    let dir_out = direction_to(&mut w_pillar, eye_out, FormId(0x5001), 600.0)
        .expect("unoccluded outer panel of hollow ring must be hittable past center pillar");
    let hit_out = w_pillar.queries().ray(eye_out, dir_out, 600.0, &f).unwrap();
    assert!(matches!(hit_out.owner, fnv_phys::Owner::Ref { form_id: 0x5001, .. }));

    // Control 4 / Negative: solid wall blocking ALL 4 panels -> MUST return None.
    let mut w_wall = PhysWorld::new(Default::default());
    let (pose, objs) = hollow_ring(0x5001, [0.0, 0.0, 0.0]);
    w_wall.add_ref(&pose, &objs);
    w_wall.add_ref(&identity_pose(0x5003, [-200.0, 0.0, 100.0]), &[static_box([0.0, 0.0, 0.0], [10.0, 400.0, 400.0])]);
    w_wall.update_queries();
    assert!(direction_to(&mut w_wall, eye_out, FormId(0x5001), 600.0).is_none());

    // Range gate: all panels beyond reach -> MUST return None.
    assert!(direction_to(&mut w_pillar, eye_out, FormId(0x5001), 150.0).is_none());

    // Control 2 & 3: remapped FormID yields identical direction.
    let mut w_remap = PhysWorld::new(Default::default());
    let (pose_r, objs_r) = hollow_ring(0x0200_9999, [0.0, 0.0, 0.0]);
    w_remap.add_ref(&pose_r, &objs_r);
    w_remap.add_ref(&identity_pose(0x0200_999A, [-200.0, 0.0, 100.0]), &[static_box([0.0, 0.0, 0.0], [10.0, 20.0, 150.0])]);
    w_remap.update_queries();
    assert_eq!(direction_to(&mut w_remap, eye_out, FormId(0x0200_9999), 600.0), Some(dir_out));

    // Control 5: invalid eye / reach / zero-collider ref -> None.
    assert!(direction_to(&mut w, [f32::NAN, 0.0, 100.0], FormId(0x5001), 500.0).is_none());
    assert!(direction_to(&mut w, eye_inside, FormId(0x5001), 0.0).is_none());
    assert!(direction_to(&mut w, eye_inside, FormId(0x5001), -10.0).is_none());
    assert!(direction_to(&mut w, eye_inside, FormId(0x5001), f32::INFINITY).is_none());
    assert!(direction_to(&mut w, eye_inside, FormId(0x9999), 500.0).is_none());

    // Control 6c: single-collider target unchanged fast path.
    let mut w_single = PhysWorld::new(Default::default());
    w_single.add_ref(&identity_pose(0x5010, [0.0, 0.0, 100.0]), &[static_box([0.0, 0.0, 0.0], [20.0, 20.0, 20.0])]);
    w_single.update_queries();
    let d_single = direction_to(&mut w_single, [-200.0, 0.0, 100.0], FormId(0x5010), 400.0).unwrap();
    assert!((d_single[0] - 1.0).abs() < 1e-5);

    // Control 7: deterministic repeated calls.
    assert_eq!(direction_to(&mut w_pillar, eye_out, FormId(0x5001), 600.0), Some(dir_out));
}

#[test]
fn spell_140_installed_mg10_vahtacen_five_poses_diagnostic() {
    let Some(root) = std::env::var_os("NVF_OBLIVION_DATA") else {
        return;
    };
    let data_dir = Path::new(&root).join("Data");
    let schemas = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    let esm_schema = Schema::load_dir(schemas.join("oblivion")).unwrap();
    let plugins = [Plugin::open(data_dir.join("Oblivion.esm")).unwrap()];
    let lo = LoadOrder::new(&plugins).unwrap();
    let cell = FormId(0x0003_5EFC);
    let target = FormId(0x0004_CDE9);
    let assets = Assets::open(&lo, &esm_schema, &data_dir, &schemas.join("nif"), [cell]).unwrap();
    let data = assets.cells.get(&cell).expect("Vahtacen cell 0x00035EFC");
    let stamp: Vec<Stamp> = data
        .entries
        .iter()
        .map(|e| Stamp {
            dropped: None,
            id: e.id,
            pos: e.pose.position,
            rot: [0.0; 3],
            scale: e.pose.scale,
            open: false,
        })
        .collect();
    let mut world = data.build(&stamp).expect("build Vahtacen");
    // Read poses directly from the loaded placement positions.
    let poses = [0x0004_CDE9u32, 0x0003_5F53, 0x0007_0253, 0x0004_B77E, 0x0004_9786];
    let mut any_hit = false;
    for p in poses {
        let Some(pl) = fnv_world::placed::placement(&lo, &esm_schema, p) else {
            eprintln!("MG10 pose 0x{p:08X}: missing placement");
            continue;
        };
        let eye = [pl.position[0], pl.position[1], pl.position[2] + 112.0];
        let hit = direction_to(&mut world, eye, target, 4096.0);
        if let Some(dir) = hit {
            any_hit = true;
            let fhit = crate::headless_nav::spell_geometry::first(&mut world, eye, dir, 4096.0);
            eprintln!("MG10 pose 0x{p:08X} eye={eye:?}: HIT dir={dir:?} hit={fhit:?}");
        } else {
            let union_mid = world.ref_collision_middle(target.0);
            let union_box = world.ref_collision_box(target.0);
            eprintln!("MG10 pose 0x{p:08X} eye={eye:?}: MISS (union_mid={union_mid:?}, union_box={union_box:?})");
        }
    }
    eprintln!("MG10 summary: any_hit={any_hit}");
}
