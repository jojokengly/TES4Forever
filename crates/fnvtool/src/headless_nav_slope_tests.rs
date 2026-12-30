use super::*;

fn ramp_mesh(a: Pos, b: Pos, half_width: f32) -> CollisionObject {
    let vertices = vec![
        [a[0], a[1] - half_width, a[2]],
        [a[0], a[1] + half_width, a[2]],
        [b[0], b[1] + half_width, b[2]],
        [b[0], b[1] - half_width, b[2]],
    ];
    let triangles = vec![[0, 3, 2], [0, 2, 1]];
    CollisionObject {
        node: None,
        node_block: 0,
        node_transform: Iso::IDENTITY,
        body_transform: Iso::IDENTITY,
        motion: fnv_collide::Motion::Static,
        layer: layers::STATIC,
        mass: 0.,
        friction: 0.5,
        restitution: 0.,
        shape: Arc::new(Shape::TriMesh {
            vertices,
            triangles,
            materials: vec![],
        }),
        shell: 0.,
        material: None,
        wind: false,
    }
}

#[test]
fn smooth_slope_ramp_passes_and_chapel_stairs_cliff_gap_wall_water_refuse() {
    let body = Body::walker(140., 1.);
    // 2 MS14 smooth slope geometry: xy=280.42, dz=+42.0, grade=0.1498 <= 0.25.
    let a = [0., 0., 378.];
    let b = [280.42, 0., 420.];
    let pose = |id, p| RefPose {
        form_id: id,
        position: p,
        rotation: Iso::IDENTITY.rotation,
        scale: 1.,
    };

    // Positive: continuous smooth ramp passes both ways with ov == 0 & walkable normal.
    let mut w = PhysWorld::new(Default::default());
    w.add_ref(&pose(1, [0.; 3]), &[ramp_mesh([-40., 0., 372.], [320., 0., 426.], 100.)]);
    assert!(clear(&mut w, a, b, body, None));
    assert!(clear(&mut w, b, a, body, None));

    // Negative: flooded floor rejects smooth ramp.
    assert!(!clear(&mut w, a, b, body, Some(400.)));

    // Negative: wall across midpoint blocks smooth ramp.
    w.add_ref(&pose(2, [140., 0., 460.]), &[block([4., 80., 80.])]);
    assert!(!clear(&mut w, a, b, body, None));
    w.remove_ref(2);
    assert!(clear(&mut w, a, b, body, None));

    // Negative: low ceiling blocks smooth ramp.
    w.add_ref(&pose(3, [140., 0., 495.]), &[block([60., 80., 4.])]);
    assert!(!clear(&mut w, a, b, body, None));

    // Negative: identical endpoints separated by 2-step sharp staircase lips
    // (mimics 69 MQ13 Chapel 3062D 7->9, 21u risers > 12u support margin).
    let mut stairs = PhysWorld::new(Default::default());
    stairs.add_ref(&pose(10, [40., 0., 373.]), &[block([60., 100., 5.])]);
    stairs.add_ref(&pose(11, [140., 0., 394.]), &[block([40., 100., 5.])]);
    stairs.add_ref(&pose(12, [240., 0., 415.]), &[block([60., 100., 5.])]);
    assert!(!clear(&mut stairs, a, b, body, None));
    assert!(!clear(&mut stairs, b, a, body, None));

    // Negative: gap/hole in the middle of the ramp.
    let mut gapped = PhysWorld::new(Default::default());
    gapped.add_ref(&pose(20, [0.; 3]), &[ramp_mesh([-40., 0., 372.], [100., 0., 393.], 100.)]);
    gapped.add_ref(&pose(21, [0.; 3]), &[ramp_mesh([180., 0., 405.], [320., 0., 426.], 100.)]);
    assert!(!clear(&mut gapped, a, b, body, None));

    // Negative: cliff/steep face exceeding ACTOR_MAX_SLOPE_DEG (56 deg).
    let mut steep = PhysWorld::new(Default::default());
    steep.add_ref(&pose(30, [0.; 3]), &[ramp_mesh([0., 0., 0.], [20., 0., 42.], 100.)]);
    assert!(!clear(&mut steep, [0., 0., 0.], [20., 0., 42.], body, None));

    // Opt-in flag check: Case opts in; default Navigation trait stays false.
    struct Plain;
    impl Navigation for Plain {
        fn grid(&self, _: FormId) -> Option<&PathGrid> { None }
        fn speed(&self, _: &Game<'_>, _: FormId) -> f32 { 0. }
        fn walkable(&self, _: &Game<'_>, _: FormId, _: Pos, _: Pos) -> bool { false }
        fn contact(&self, _: &Game<'_>, _: FormId, _: FormId) -> bool { false }
    }
    assert!(!Plain.supports_smooth_slopes());
}
