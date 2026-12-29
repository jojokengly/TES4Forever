//! `#131`: unit tests for `dialogue_clear_in_world` support and sight-ray invariants.
use super::{dialogue_clear_in_world, Body, Pos};
use fnv_collide::{CollisionObject, Iso, Motion, Shape};
use fnv_phys::{layers, CharacterParams, PhysWorld, RefPose};
use std::sync::Arc;

fn add_box(w: &mut PhysWorld, id: u32, pos: Pos, half: Pos, layer: u8) {
    let co = CollisionObject {
        node: None,
        node_block: 0,
        node_transform: Iso::IDENTITY,
        body_transform: Iso::IDENTITY,
        motion: Motion::Static,
        layer,
        mass: 0.0,
        friction: 0.5,
        restitution: 0.0,
        shape: Arc::new(Shape::Box { half_extents: half }),
        shell: 0.0,
        material: None,
        wind: false,
    };
    w.add_ref(
        &RefPose {
            form_id: id,
            position: pos,
            rotation: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
            scale: 1.0,
        },
        &[co],
    );
}

#[test]
fn dialogue_clear_accepts_grounded_clear_sight_and_refuses_all_blockers() {
    let body = Body::walker(140.0, 1.0);
    let a: Pos = [-80.0, 0.0, 0.0];
    let b: Pos = [80.0, 0.0, 0.0];

    // 1. Positive: both grounded on flat static floor with unobstructed torso/eye ray.
    let mut w = PhysWorld::new(Default::default());
    add_box(&mut w, 0x10, [0.0, 0.0, -20.0], [200.0, 100.0, 20.0], 1);
    w.update_queries();
    assert!(dialogue_clear_in_world(&mut w, a, b, body, body));

    // 2. Solid wall / closed door between speaker and listener -> refused.
    let mut w_wall = PhysWorld::new(Default::default());
    add_box(&mut w_wall, 0x10, [0.0, 0.0, -20.0], [200.0, 100.0, 20.0], 1);
    add_box(&mut w_wall, 0x11, [0.0, 0.0, 80.0], [4.0, 60.0, 80.0], 1);
    w_wall.update_queries();
    assert!(!dialogue_clear_in_world(&mut w_wall, a, b, body, body));

    // 3. LINE_OF_SIGHT-only barrier plane -> refused.
    let mut w_los = PhysWorld::new(Default::default());
    add_box(&mut w_los, 0x10, [0.0, 0.0, -20.0], [200.0, 100.0, 20.0], 1);
    add_box(&mut w_los, 0x12, [0.0, 0.0, 80.0], [2.0, 60.0, 80.0], layers::LINE_OF_SIGHT);
    w_los.update_queries();
    assert!(!dialogue_clear_in_world(&mut w_los, a, b, body, body));

    // 4. Third-party actor (e.g. PLAYER_REF) standing between speaker & listener -> refused.
    let mut w_mid = PhysWorld::new(Default::default());
    add_box(&mut w_mid, 0x10, [0.0, 0.0, -20.0], [200.0, 100.0, 20.0], 1);
    let cp = CharacterParams { radius: body.radius, height: body.height, ..Default::default() };
    w_mid.add_character(20, cp, [0.0, 0.0, 0.0]);
    w_mid.update_queries();
    assert!(!dialogue_clear_in_world(&mut w_mid, a, b, body, body));

    // 5. Third-party actor (PLAYER_REF) overlapping speaker's exact pose (0d90e9cb) -> refused.
    let mut w_ov = PhysWorld::new(Default::default());
    add_box(&mut w_ov, 0x10, [0.0, 0.0, -20.0], [200.0, 100.0, 20.0], 1);
    w_ov.add_character(20, cp, a);
    w_ov.update_queries();
    assert!(!dialogue_clear_in_world(&mut w_ov, a, b, body, body));

    // 6. Floating speaker or floating listener -> refused.
    assert!(!dialogue_clear_in_world(&mut w, [a[0], a[1], 20.0], b, body, body));
    assert!(!dialogue_clear_in_world(&mut w, a, [b[0], b[1], 20.0], body, body));

    // 7. Missing floor under one participant -> refused.
    let mut w_gap = PhysWorld::new(Default::default());
    add_box(&mut w_gap, 0x10, [-80.0, 0.0, -20.0], [40.0, 100.0, 20.0], 1);
    w_gap.update_queries();
    assert!(!dialogue_clear_in_world(&mut w_gap, a, b, body, body));
}
