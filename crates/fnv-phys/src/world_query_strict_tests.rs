use super::*;
use crate::{HitVolume, Key, PhysParams, PhysWorld, RefPose};
use fnv_collide::{CollisionObject, Motion};
use std::f32::consts::{PI, TAU};
fn scene() -> PhysWorld {
    PhysWorld::new(PhysParams {
        units_per_metre: 1.,
        ..Default::default()
    })
}
fn add(w: &mut PhysWorld, id: u32, position: [f32; 3], shape: Shape, motion: Motion) {
    let p = RefPose {
        form_id: id,
        position,
        rotation: Iso::IDENTITY.rotation,
        scale: 1.,
    };
    let obj = CollisionObject {
        node: None,
        node_block: 0,
        node_transform: Iso::IDENTITY,
        body_transform: Iso::IDENTITY,
        motion,
        layer: 1,
        mass: 1.,
        friction: 0.,
        restitution: 0.,
        shape: shape.into(),
        shell: 0.,
        material: None,
        wind: false,
    };
    let report = w.add_ref(&p, &[obj]);
    assert_eq!(report.colliders, 1);
}
fn spin(angle: f32) -> RigidSweep {
    RigidSweep {
        start: Iso::IDENTITY,
        pivot: [0.; 3],
        displacement: [0.; 3],
        angular: [0., 0., angle],
    }
}
fn rod() -> Shape {
    Shape::Box {
        half_extents: [4., 0.0625, 0.0625],
    }
}
fn bead() -> Shape {
    Shape::Sphere { radius: 0.0625 }
}
fn cast(w: &mut PhysWorld, m: &RigidSweep) -> Result<StrictToi, StrictQueryError> {
    w.queries().strict_rigid_toi(&rod(), m, &Filter::default())
}

#[test]
fn tip_crosses_with_clear_endpoints() {
    for id in [9, 74] {
        let mut w = scene();
        add(&mut w, id, [0., 3., 0.], bead(), Motion::Static);
        let f = Filter::default();
        assert!(w
            .queries()
            .sweep(&rod(), &Iso::IDENTITY, [0.; 3], &f)
            .unwrap()
            .is_none());
        let got = cast(&mut w, &spin(PI));
        let Ok(StrictToi::Hit {
            primitive,
            time:
                ContactTime::Impact {
                    lo,
                    hi,
                    point,
                    normal,
                },
        }) = got
        else {
            panic!("{got:?}")
        };
        let analytic = (std::f64::consts::FRAC_PI_2 - (0.125f64 / 3.).asin()) / f64::from(PI);
        assert!(f64::from(lo) < analytic && analytic <= f64::from(hi) && hi - lo <= WIDTH);
        assert_eq!(primitive.owner.key(), Key::Ref(id));
        assert!(point[1] > 2. && normal[0] > 0.);
        eprintln!("CERT {got:?}");
        assert_eq!(cast(&mut w, &spin(TAU)), Err(Indeterminate));
        assert_eq!(
            w.queries()
                .strict_rigid_toi(&rod(), &spin(PI), &Filter::excluding(Key::Ref(id))),
            Ok(StrictToi::Clear)
        );
    }
}
#[test]
fn ties_and_refusals_do_not_depend_on_order() {
    for ids in [[8, 3], [3, 8]] {
        let mut w = scene();
        for id in ids {
            add(&mut w, id, [0., 0., 0.], bead(), Motion::Static);
        }
        let got = cast(&mut w, &spin(PI)).unwrap();
        assert!(matches!(
            got,
            StrictToi::Hit {
                primitive: Primitive {
                    owner: Owner::Ref { form_id: 3, .. },
                    ..
                },
                time: ContactTime::InitialOverlap
            }
        ));
        let mut w = scene();
        for id in ids {
            add(&mut w, id, [0., 3., 0.], bead(), Motion::Static);
        }
        assert_eq!(cast(&mut w, &spin(PI)), Err(Indeterminate));
    }
}
#[test]
fn empty_invalid_and_filtered() {
    let mut w = scene();
    assert_eq!(cast(&mut w, &spin(PI)), Ok(StrictToi::Clear));
    let mut bad = spin(PI);
    bad.pivot[1] = f32::NAN;
    assert_eq!(cast(&mut w, &bad), Err(NonFinite));
    bad = spin(PI);
    bad.start.rotation = [0.; 9];
    assert!(cast(&mut w, &bad).is_err());
    assert_eq!(
        w.queries().strict_rigid_toi(
            &Shape::Compound { children: vec![] },
            &spin(0.),
            &Filter::default()
        ),
        Err(Unsupported)
    );
    assert_eq!(
        w.queries_no_hitvol()
            .strict_rigid_toi(&rod(), &spin(PI), &Filter::default()),
        Err(IncompleteScene)
    );
    w.set_actor_volume(
        67,
        HitVolume {
            feet: [0., 0., -2.],
            radius: 1.,
            height: 4.,
            dead: false,
        },
    );
    assert!(matches!(
        cast(&mut w, &spin(PI)),
        Ok(StrictToi::Hit {
            primitive: Primitive {
                owner: Owner::Actor { form_id: 67, .. },
                ..
            },
            ..
        })
    ));
    assert_eq!(
        w.queries().strict_rigid_toi(
            &rod(),
            &spin(PI),
            &Filter {
                no_actors: true,
                ..Default::default()
            }
        ),
        Ok(StrictToi::Clear)
    );
}
#[test]
fn certificate_and_limits() {
    let mut w = scene();
    add(&mut w, 7, [0., 0., 3.], bead(), Motion::Static);
    assert_eq!(cast(&mut w, &spin(PI)), Ok(StrictToi::Clear));
    let mut n = 0;
    assert_eq!(spend(&mut n), Err(BudgetExceeded));
    for i in 0..=MAX_COLLIDERS {
        add(&mut w, 100 + i as u32, [0.; 3], bead(), Motion::Static);
    }
    assert_eq!(cast(&mut w, &spin(PI)), Err(BudgetExceeded));
}

fn cube() -> Shape {
    Shape::ConvexHull {
        points: (0..8)
            .map(|i| std::array::from_fn(|j| if i & (1 << j) == 0 { 0.5 } else { -0.5 }))
            .collect(),
    }
}
fn slide() -> RigidSweep {
    let mut m = spin(0.);
    m.start.translation = [-4., 0., 0.];
    m.displacement = [8., 0., 0.];
    m
}
#[test]
fn bracket_and_failed_leaf_status() {
    let mut w = scene();
    let target = Shape::Capsule {
        a: [0., 0., -1.],
        b: [0., 0., 1.],
        radius: 0.5,
    };
    add(&mut w, 4, [0.; 3], target, Motion::Static);
    let query = |w: &mut PhysWorld| {
        w.queries()
            .strict_rigid_toi(&cube(), &slide(), &Filter::default())
    };
    let hit = query(&mut w);
    assert!(
        matches!(hit, Ok(StrictToi::Hit{time:ContactTime::Impact{lo,hi,..},..}) if lo<0.375 && hi>=0.375 && hi-lo<=WIDTH),
        "{hit:?}"
    );
    w.remove_ref(4);
    assert_eq!(query(&mut w), Ok(StrictToi::Clear));
    // The pinned nonlinear triangle/hull routine returns Failed even
    // when the estimated time happens to be exactly representable.
    add(
        &mut w,
        4,
        [0.; 3],
        Shape::TriMesh {
            vertices: vec![[0., -3., -3.], [0., 3., -3.], [0., 0., 3.]],
            triangles: vec![[0, 1, 2]],
            materials: vec![0],
        },
        Motion::Static,
    );
    assert_eq!(query(&mut w), Err(Indeterminate));
}
#[test]
fn unsupported_dominates_supported_hit() {
    use rapier3d::prelude::ColliderBuilder;
    for (bad, good) in [(3, 9), (9, 3)] {
        let mut w = scene();
        add(&mut w, good, [0., 3., 0.], bead(), Motion::Static);
        let owner = Owner::Ref {
            form_id: bad,
            object: 0,
            layer: 1,
        };
        let other = ColliderBuilder::compound(vec![(
            Pose::IDENTITY,
            rapier3d::prelude::SharedShape::ball(0.25),
        )])
        .user_data(owner.encode())
        .build();
        w.w.insert_collider(other, None);
        w.mark_dirty_bodies();
        assert_eq!(cast(&mut w, &spin(PI)), Err(Unsupported));
        let accepted =
            w.queries()
                .strict_rigid_toi(&rod(), &spin(PI), &Filter::excluding(Key::Ref(bad)));
        assert!(matches!(
            accepted,
            Ok(StrictToi::Hit {
                time: ContactTime::Impact { .. },
                ..
            })
        ));
    }
}
#[test]
fn stable_owners_and_filters() {
    for order in [[2, 3], [3, 2]] {
        let mut w = scene();
        for id in order {
            add(
                &mut w,
                id,
                [0.; 3],
                bead(),
                if id == 2 {
                    Motion::Dynamic
                } else {
                    Motion::Keyframed
                },
            );
        }
        let f = Filter {
            no_dynamic: true,
            ..Filter::default()
        };
        let got = w.queries().strict_rigid_toi(&rod(), &spin(0.), &f).unwrap();
        assert!(matches!(
            got,
            StrictToi::Hit {
                primitive: Primitive {
                    owner: Owner::Ref { form_id: 3, .. },
                    ..
                },
                time: ContactTime::InitialOverlap
            }
        ));
        let filtered = Filter {
            exclude_layers: crate::layers::LayerSet::from_layers(&[1]),
            ..Filter::default()
        };
        assert_eq!(
            w.queries().strict_rigid_toi(&rod(), &spin(0.), &filtered),
            Ok(StrictToi::Clear)
        );
    }
}
#[test]
fn stationary_land_and_initial_ties() {
    let mut w = scene();
    w.add_terrain((0, 0), &vec![0.; 33 * 33]);
    let mut m = spin(0.);
    m.start.translation = [20., 30., 0.];
    let q = |w: &mut PhysWorld, f: &Filter| w.queries().strict_rigid_toi(&bead(), &m, f);
    assert!(matches!(
        q(&mut w, &Filter::default()),
        Ok(StrictToi::Hit {
            primitive: Primitive {
                owner: Owner::Terrain { .. },
                triangle: Some(_),
                ..
            },
            time: ContactTime::InitialOverlap
        })
    ));
    assert_eq!(
        q(
            &mut w,
            &Filter {
                no_terrain: true,
                ..Filter::default()
            }
        ),
        Ok(StrictToi::Clear)
    );
}

#[test]
fn offset_arc_and_mixed_motion_never_claim_clear() {
    // A small orbiting sphere crosses the Y axis outside both endpoint boxes.
    let mut w = scene();
    add(&mut w, 91, [0., 3., 0.], bead(), Motion::Static);
    let mut path = spin(PI);
    path.start.translation = [3., 0., 0.];
    path.pivot = [-3., 0., 0.];
    for dx in [0., 0.125] {
        path.displacement = [dx, 0., 0.];
        let result = w
            .queries()
            .strict_rigid_toi(&bead(), &path, &Filter::default());
        assert!(
            matches!(
                result,
                Ok(StrictToi::Hit {
                    time: ContactTime::Impact { .. },
                    ..
                }) | Err(Indeterminate)
            ),
            "{result:?}"
        );
    }
    // Unsupported projections may not turn the same path into a miss.
    path.angular[2] = f32::INFINITY;
    assert_eq!(cast(&mut w, &path), Err(NonFinite));
}
#[test]
fn clear_prefix_is_required_even_when_backend_returns_none() {
    let fixed = NonlinearRigidMotion::constant_position(Pose::from_translation(Vector::Y * 3.));
    let obstacle = rapier3d::prelude::SharedShape::ball(0.0625);
    let probe = rapier3d::prelude::SharedShape::cuboid(4., 0.0625, 0.0625);
    let motion =
        NonlinearRigidMotion::new(Pose::IDENTITY, Vector::ZERO, Vector::ZERO, Vector::Z * PI);
    let bound = Bound::new(probe.as_ref(), &motion).unwrap();
    let path = Path {
        motion,
        shape: probe.as_ref(),
        bound,
    };
    let stationary = Bound::new(obstacle.as_ref(), &fixed).unwrap();
    let mut budget = Budget {
        leaves: 1,
        checks: MAX_CHECKS,
    };
    assert_eq!(
        path.certify(
            &fixed.start,
            obstacle.as_ref(),
            &stationary,
            1.,
            &mut budget
        ),
        Err(Indeterminate)
    );
    budget.checks = 0;
    assert_eq!(
        path.certify(
            &fixed.start,
            obstacle.as_ref(),
            &stationary,
            1.,
            &mut budget
        ),
        Err(BudgetExceeded)
    );
    budget.leaves = 0;
    assert_eq!(
        path.leaf(fixed.start, obstacle.as_ref(), &mut budget, 1.),
        Err(BudgetExceeded)
    );
}
#[test]
fn renamed_reordered_scene_rebuild_and_owner_reuse() {
    let run = |id, order: bool| {
        let mut w = scene();
        let mut defs = [(id, [0., 3., 0.]), (id + 1, [0., 0., 3.])];
        if order {
            defs.reverse()
        }
        for (i, position) in defs {
            add(&mut w, i, position, bead(), Motion::Static)
        }
        let result = cast(&mut w, &spin(PI)).unwrap();
        assert!(w.remove_ref(id));
        add(&mut w, id, [0., 0., 2.], bead(), Motion::Static);
        assert_eq!(cast(&mut w, &spin(PI)), Ok(StrictToi::Clear));
        let StrictToi::Hit { primitive, time } = result else {
            panic!()
        };
        assert_eq!(primitive.owner.key(), Key::Ref(id));
        eprintln!("REBUILD id={id} reverse={order} {time:?}");
        time
    };
    assert_eq!(run(11, false), run(11, true));
    assert_eq!(run(11, false), run(81, true));
}

#[test]
fn shape_caps_and_exhaustion_are_not_misses() {
    let mut w = scene();
    for (shape, error) in [
        (Shape::ConvexHull { points: vec![] }, InvalidInput),
        (
            Shape::ConvexHull {
                points: vec![[0.; 3]; MAX_VERTICES + 1],
            },
            BudgetExceeded,
        ),
        (Shape::Sphere { radius: f32::NAN }, NonFinite),
        (Shape::Sphere { radius: -1. }, Conversion),
    ] {
        assert_eq!(
            w.queries()
                .strict_rigid_toi(&shape, &spin(PI), &Filter::default()),
            Err(error)
        );
    }
}
#[test]
fn a_later_valid_hit_cannot_hide_a_failed_cast() {
    for id in [1, 12] {
        let mut w = scene();
        add(
            &mut w,
            7,
            [2., 0., 0.],
            Shape::Capsule {
                a: [0., 0., -1.],
                b: [0., 0., 1.],
                radius: 0.5,
            },
            Motion::Static,
        );
        let alone = w
            .queries()
            .strict_rigid_toi(&cube(), &slide(), &Filter::default());
        assert!(
            matches!(alone,Ok(StrictToi::Hit{time:ContactTime::Impact { lo,.. },..}) if lo>0.375),
            "{alone:?}"
        );
        add(
            &mut w,
            id,
            [0.; 3],
            Shape::Box {
                half_extents: [0.5; 3],
            },
            Motion::Static,
        );
        assert_eq!(
            w.queries()
                .strict_rigid_toi(&cube(), &slide(), &Filter::default()),
            Err(Indeterminate)
        );
    }
}
