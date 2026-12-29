//! `#132 Stage B`: bounded controller-backed sharp-lip stair verifier tests.
//! Covers all 4 positive controls, all 10 safety negatives (including `90u` cliff and
//! kinematic mover stepped via `PhysWorld::step()`), Chapel-like 2-lip descent with
//! cone-bottom audit, and exact parameter / fail-closed invariants.
use super::{actor_stair_params, verify_stair_edge, Body, Pos};
use fnv_collide::{CollisionObject, Iso, Motion, Shape};
use fnv_phys::{PhysWorld, RefPose};
use std::sync::Arc;

fn add_box(w: &mut PhysWorld, id: &mut u32, pos: Pos, half: Pos, ang_rad: f32) {
    *id += 1;
    let rot = [
        ang_rad.cos(),
        0.0,
        -ang_rad.sin(),
        0.0,
        1.0,
        0.0,
        ang_rad.sin(),
        0.0,
        ang_rad.cos(),
    ];
    let co = CollisionObject {
        node: None,
        node_block: 0,
        node_transform: Iso::IDENTITY,
        body_transform: Iso::IDENTITY,
        motion: Motion::Static,
        layer: 1,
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
            form_id: *id,
            position: pos,
            rotation: rot,
            scale: 1.0,
        },
        &[co],
    );
}

#[test]
fn stair_stage_b_positives_and_all_ten_safety_negatives() {
    let body = Body::walker(140.0, 1.0);
    let params = actor_stair_params(body);
    let dt = 1.0 / 60.0;

    // Verify no 34u allowance and actor slope limit (not player 47 deg).
    assert_eq!(params.step_height, 24.0);
    assert_eq!(params.stair_step_height, 24.0);
    assert_eq!(params.max_slope_deg, fnv_phys::character::ACTOR_MAX_SLOPE_DEG);

    let cases = [
        ("flat", true),
        ("up", true),
        ("down", true),
        ("ramp", true),
        ("chapel_like", true),
        ("high", false),
        ("gap", false),
        ("cliff", false),
        ("wall", false),
        ("overhang", false),
        ("low", false),
        ("water", false),
        ("moving", false),
        ("steep", false),
        ("budget", false),
    ];

    for (name, expect_pass) in cases {
        let mut w = PhysWorld::new(Default::default());
        let mut n = 200u32;
        let mut start = [0.0f32; 3];
        let mut end = [200.0f32, 0.0, 0.0];
        let mut water = None;
        let mut movers = Vec::new();

        match name {
            "up" | "down" => {
                for i in 0..=2 {
                    add_box(&mut w, &mut n, [100.0 * i as f32, 0.0, 18.0 * i as f32 - 20.0], [50.0, 100.0, 20.0], 0.0);
                }
                end[2] = 36.0;
                if name == "down" {
                    std::mem::swap(&mut start, &mut end);
                }
            }
            "chapel_like" => {
                // Two legal <24u drops matching 3062D 7->9 geometry (23.78u + 21.31u).
                add_box(&mut w, &mut n, [0.0, 0.0, -20.0], [45.0, 100.0, 20.0], 0.0);
                add_box(&mut w, &mut n, [70.0, 0.0, -23.78 - 20.0], [25.0, 100.0, 20.0], 0.0);
                add_box(&mut w, &mut n, [195.0, 0.0, -45.09 - 20.0], [100.0, 100.0, 20.0], 0.0);
                end = [276.0, 0.0, -45.09];
            }
            "steep" | "ramp" => {
                let angle = if name == "steep" { 65.0f32 } else { 12.0f32 }.to_radians();
                let x = 100.0;
                let z = x * angle.tan();
                add_box(
                    &mut w,
                    &mut n,
                    [x + 8.0 * angle.sin(), 0.0, z - 8.0 * angle.cos()],
                    [150.0 / angle.cos(), 120.0, 8.0],
                    angle,
                );
                end[2] = 2.0 * z;
                start[2] = 22.0 * (1.0 / angle.cos() - 1.0);
            }
            _ => {
                let z = match name {
                    "high" => 32.0,
                    "cliff" => -90.0,
                    _ => 0.0,
                };
                end[2] = z;
                if name == "gap" {
                    add_box(&mut w, &mut n, [0.0, 0.0, -25.0], [50.0, 100.0, 25.0], 0.0);
                    add_box(&mut w, &mut n, [200.0, 0.0, -25.0], [50.0, 100.0, 25.0], 0.0);
                } else {
                    add_box(&mut w, &mut n, [0.0, 0.0, -25.0], [100.0, 100.0, 25.0], 0.0);
                    add_box(&mut w, &mut n, [200.0, 0.0, z - 25.0], [100.0, 100.0, 25.0], 0.0);
                }
                match name {
                    "wall" => add_box(&mut w, &mut n, [100.0, 0.0, 90.0], [3.0, 100.0, 90.0], 0.0),
                    "low" => add_box(&mut w, &mut n, [100.0, 0.0, 120.0], [45.0, 100.0, 8.0], 0.0),
                    "overhang" => add_box(&mut w, &mut n, [107.0, 0.0, 115.0], [4.0, 100.0, 18.0], 0.0),
                    "budget" => {
                        add_box(&mut w, &mut n, [1600.0, 0.0, -25.0], [1300.0, 100.0, 25.0], 0.0);
                        end[0] = 2500.0;
                    }
                    "water" => {
                        w.set_water(fnv_phys::WaterArea::Interior, Some(130.0));
                        water = Some(130.0);
                    }
                    "moving" => {
                        movers.push((w.add_character(99, params, [100.0, 60.0, 0.0]), [0.0, -60.0], 62));
                    }
                    _ => {}
                }
            }
        }

        let got = verify_stair_edge(&mut w, &mut movers, 1, body, params, dt, start, start, end, water);
        assert_eq!(
            got.is_some(),
            expect_pass,
            "case `{name}`: expected pass={expect_pass}, got={got:?}"
        );
    }
}

#[test]
fn stair_stage_b_rejects_invalid_inputs_and_preserves_grounded_step_bound() {
    let body = Body::walker(140.0, 1.0);
    let params = actor_stair_params(body);
    let mut w = PhysWorld::new(Default::default());
    let mut n = 10u32;
    add_box(&mut w, &mut n, [0.0, 0.0, -20.0], [150.0, 100.0, 20.0], 0.0);
    let mut movers = Vec::new();
    assert!(verify_stair_edge(&mut w, &mut movers, 1, body, params, 0.0, [0.0; 3], [0.0; 3], [100.0, 0.0, 0.0], None).is_none());
    assert!(verify_stair_edge(&mut w, &mut movers, 1, body, params, f32::NAN, [0.0; 3], [0.0; 3], [100.0, 0.0, 0.0], None).is_none());
    assert!(verify_stair_edge(&mut w, &mut movers, 1, body, params, 1.0 / 60.0, [0.0; 3], [0.0; 3], [0.0, 0.0, -40.0], None).is_none());
    // Horizontal advance bounded by single tick `speed * dt`.
    let got = verify_stair_edge(&mut w, &mut movers, 1, body, params, 1.0 / 60.0, [0.0; 3], [0.0; 3], [100.0, 0.0, 0.0], None).unwrap();
    assert!(got[0] <= body.speed / 60.0 + 0.05, "step exceeded single-tick speed*dt: {got:?}");
    // Floating spawn > 4u above floor must fail closed (cannot drop from high air into a stair edge).
    assert!(verify_stair_edge(&mut w, &mut movers, 1, body, params, 1.0 / 60.0, [0.0, 0.0, 40.0], [0.0; 3], [100.0, 0.0, 0.0], None).is_none());
}

#[test]
fn stair_stage_b_mid_stair_override_wall_and_lip_step_bound() {
    let body = Body::walker(140.0, 1.0);
    let params = actor_stair_params(body);
    let dt = 1.0 / 60.0;
    let start: Pos = [0.0, 0.0, 0.0];
    let end: Pos = [276.0, 0.0, -45.09];

    // Step through Chapel-like 2-lip geometry verifying grounded-only commits and speed bound.
    let mut from = start;
    let mut lip_commits = 0usize;
    for _ in 0..200 {
        let mut w = PhysWorld::new(Default::default());
        let mut n = 200u32;
        add_box(&mut w, &mut n, [0.0, 0.0, -20.0], [45.0, 100.0, 20.0], 0.0);
        add_box(&mut w, &mut n, [70.0, 0.0, -23.78 - 20.0], [25.0, 100.0, 20.0], 0.0);
        add_box(&mut w, &mut n, [195.0, 0.0, -45.09 - 20.0], [100.0, 100.0, 20.0], 0.0);
        let mut movers = Vec::new();
        let next = verify_stair_edge(&mut w, &mut movers, 1, body, params, dt, from, start, end, None)
            .expect("chapel_like step must succeed");
        let drop = from[2] - next[2];
        assert!(drop <= 24.5, "single commit dropped too far: {drop}");
        let horiz = (next[0] - from[0]).hypot(next[1] - from[1]);
        assert!(horiz <= 10.0 * body.speed * dt + 0.05, "atomic lip exceeded 10-tick speed bound: {horiz}");
        if drop > 10.0 {
            lip_commits += 1;
        }
        from = next;
        if (from[0] - end[0]).hypot(from[1] - end[1]) <= 4.0 {
            break;
        }
    }
    assert_eq!(lip_commits, 2, "expected exactly 2 atomic grounded lip commits");
    assert!((from[0] - end[0]).hypot(from[1] - end[1]) <= 4.0);
    assert!((from[2] - end[2]).abs() <= 12.0);

    // Winning override placing a wall mid-stair immediately fails closed on the next tick.
    let mut w = PhysWorld::new(Default::default());
    let mut n = 200u32;
    add_box(&mut w, &mut n, [0.0, 0.0, -20.0], [45.0, 100.0, 20.0], 0.0);
    add_box(&mut w, &mut n, [70.0, 0.0, -23.78 - 20.0], [25.0, 100.0, 20.0], 0.0);
    add_box(&mut w, &mut n, [195.0, 0.0, -45.09 - 20.0], [100.0, 100.0, 20.0], 0.0);
    add_box(&mut w, &mut n, [130.0, 0.0, 45.0], [3.0, 100.0, 90.0], 0.0);
    let mut movers = Vec::new();
    assert!(verify_stair_edge(&mut w, &mut movers, 1, body, params, dt, [70.0, 0.0, -23.28], start, end, None).is_none());
}

#[test]
fn stair_132d_riser_grazing_passes_and_invalid_ground_support_refuses() {
    let body = Body::walker(140.0, 1.0);
    let params = actor_stair_params(body);
    let dt = 1.0 / 60.0;

    // 1. Direct unit checks for `walkable_ground_support` (Guardrail #1: strict fail-closed).
    use super::walkable_ground_support;
    use fnv_phys::movement_mod::GroundInfo;
    use fnv_phys::Owner;

    let max_deg = fnv_phys::character::ACTOR_MAX_SLOPE_DEG;
    let ref_owner = Some(Owner::Ref { form_id: 0x10, object: 0, layer: 1 });
    let terrain_owner = Some(Owner::Terrain { x: 0, y: 0 });
    let char_owner = Some(Owner::Character { id: 42 });
    let actor_owner = Some(Owner::Actor { form_id: 0x20, layer: 8, part: 0 });
    let gi = |grounded, support_owner, slope_angle_deg| GroundInfo {
        grounded,
        slope_angle_deg,
        surface_material: None,
        support_owner,
        ground_distance: Some(0.0),
        wall_contact_normal: None,
    };

    assert!(walkable_ground_support(gi(true, ref_owner, 0.0)));
    assert!(walkable_ground_support(gi(true, terrain_owner, max_deg)));
    assert!(!walkable_ground_support(gi(false, ref_owner, 0.0)));
    assert!(!walkable_ground_support(gi(true, None, 0.0)));
    assert!(!walkable_ground_support(gi(true, char_owner, 0.0)));
    assert!(!walkable_ground_support(gi(true, actor_owner, 0.0)));
    assert!(!walkable_ground_support(gi(true, ref_owner, max_deg + 0.01)));
    assert!(!walkable_ground_support(gi(true, ref_owner, -0.01)));
    assert!(!walkable_ground_support(gi(true, ref_owner, f32::NAN)));
    assert!(!walkable_ground_support(gi(true, ref_owner, f32::INFINITY)));

    // 2. Real PhysWorld sharp-corner staircase across 6 sub-step X offsets (all hit
    //    `gi.support_owner == None` during autostep and pass via `#132D` Option A's
    //    bounded 5-ray footprint probe), plus an explicit 88-deg riser-face case verifying
    //    `nz < min_nz` on the center-line downward ray still passes cleanly.
    let ignore = fnv_phys::layers::character_ignores();
    let min_nz = fnv_phys::character::ACTOR_MAX_SLOPE_DEG.to_radians().cos();
    for x_off in [0.0f32, 0.4, 0.8, 1.2, 1.6, 2.0] {
        let mut w = PhysWorld::new(Default::default());
        let mut n = 300u32;
        for i in 0..=2 {
            add_box(&mut w, &mut n, [100.0 * i as f32, 0.0, 18.0 * i as f32 - 20.0], [50.0, 100.0, 20.0], 0.0);
        }
        let mut movers = Vec::new();
        assert!(
            verify_stair_edge(&mut w, &mut movers, 1, body, params, dt, [x_off, 0.0, 0.0], [x_off, 0.0, 0.0], [200.0, 0.0, 36.0], None).is_some(),
            "sharp-corner stair failed at x_off={x_off}"
        );
    }
    let riser_ang = 88.0f32.to_radians();
    let mut w_riser = PhysWorld::new(Default::default());
    let mut nr = 400u32;
    add_box(&mut w_riser, &mut nr, [0.0, 0.0, -20.0], [50.0, 100.0, 20.0], 0.0);
    add_box(&mut w_riser, &mut nr, [110.8, 0.0, 16.0 - 20.0], [60.0, 100.0, 20.0], 0.0);
    let r_half = 8.0 / riser_ang.sin();
    let r_thick = 0.08;
    add_box(
        &mut w_riser,
        &mut nr,
        [50.52 + r_thick * riser_ang.sin(), 0.0, 8.0 - r_thick * riser_ang.cos()],
        [r_half, 100.0, r_thick],
        riser_ang,
    );
    let q = w_riser.queries();
    let clip_hit = q
        .ray([50.5, 0.0, 20.0], [0.0, 0.0, -1.0], 32.0, &fnv_phys::Filter { exclude_layers: ignore, ..Default::default() })
        .expect("riser ray must hit");
    assert!(clip_hit.normal[2] < min_nz, "fixture must expose nz < min_nz on center-line ray: {}", clip_hit.normal[2]);
    let mut movers = Vec::new();
    assert!(
        verify_stair_edge(&mut w_riser, &mut movers, 1, body, params, dt, [0.0, 0.0, 0.0], [0.0, 0.0, 0.0], [155.0, 0.0, 16.0], None).is_some(),
        "stair edge with 88-deg riser strip must pass"
    );

    // 3. Unwalkable steep ramp just above ACTOR_MAX_SLOPE_DEG must still be strictly rejected.
    let mut w_steep = PhysWorld::new(Default::default());
    let mut ns = 500u32;
    let angle = (max_deg + 4.0).to_radians();
    let x = 100.0;
    let z = x * angle.tan();
    add_box(
        &mut w_steep,
        &mut ns,
        [x + 8.0 * angle.sin(), 0.0, z - 8.0 * angle.cos()],
        [150.0 / angle.cos(), 120.0, 8.0],
        angle,
    );
    let mut movers = Vec::new();
    let start_s = [0.0, 0.0, 22.0 * (1.0 / angle.cos() - 1.0)];
    let end_s = [200.0, 0.0, 2.0 * z];
    assert!(verify_stair_edge(&mut w_steep, &mut movers, 1, body, params, dt, start_s, start_s, end_s, None).is_none());

    // 4. Standing purely on another character (no static floor) must be strictly rejected.
    let mut w_char = PhysWorld::new(Default::default());
    let mut nc = 600u32;
    add_box(&mut w_char, &mut nc, [0.0, 0.0, -20.0], [20.0, 100.0, 20.0], 0.0);
    add_box(&mut w_char, &mut nc, [200.0, 0.0, -20.0], [20.0, 100.0, 20.0], 0.0);
    let mut c_movers = vec![(w_char.add_character(77, params, [100.0, 0.0, 0.0]), [0.0, 0.0], 0)];
    assert!(verify_stair_edge(&mut w_char, &mut c_movers, 1, body, params, dt, [0.0, 0.0, 0.0], [0.0, 0.0, 0.0], [200.0, 0.0, 0.0], None).is_none());
}
