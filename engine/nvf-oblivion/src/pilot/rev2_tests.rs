fn assisted_v2() -> MovementSupervisor {
    let mut sup = MovementSupervisor::new(
        Some(PilotNavigationPolicy::Assisted),
        Default::default(),
        Some(temp_log_path("rev2")),
    );
    sup.enable_rev2(true);
    sup
}

fn request_v2(
    sup: &mut MovementSupervisor,
    step: usize,
    leg: usize,
    kind: InterventionKind,
    to: Place,
    ctx: SafetyContext,
) -> Result<InterventionIntent, RefusalReason> {
    sup.request_intervention(
        step,
        leg,
        "move_player",
        kind,
        "missing path",
        2.,
        world_at(0., 0., 0.),
        to,
        Some(18000.),
        9,
        Some(100.),
        &ctx,
        json!({}),
    )
}

#[test]
fn rev2_destination_transactions_without_corridor() {
    for name in ["approach_relocation", "travel_cut", "stance_retry"] {
        let mut sup = assisted_v2();
        let kind = serde_json::from_value(json!(name)).unwrap();
        let to = world_at(15500., 0., 900.);
        let ctx = SafetyContext {
            corridor_previously_validated: false,
            ..safe_ctx()
        };
        let intent = request_v2(&mut sup, 0, 0, kind, to, ctx).unwrap();
        assert_eq!(
            sup.verify_next_frame(to.space, to.pos, Some(100.), true, false),
            Ok(Some(intent.id))
        );
    }
}

#[test]
fn rev2_unchanged_obstacle_reload_and_new_leg() {
    let mut sup = assisted_v2();
    let kind = InterventionKind::ShortForwardRecovery;
    for n in 1..=3 {
        sup.sync_leg(0, 0);
        sup.note_physical_recovery();
        sup.note_physical_recovery();
        let to = world_at(50. * n as f32, 0., 0.);
        let i = request_v2(&mut sup, 0, 0, kind, to, safe_ctx()).unwrap();
        assert_eq!(
            sup.verify_next_frame(to.space, to.pos, Some(100.), true, false),
            Ok(Some(i.id))
        );
    }
    let saved = serde_json::to_vec(&sup.snapshot_budgets()).unwrap();
    let mut restored = assisted_v2();
    restored.restore_budgets(&serde_json::from_slice(&saved).unwrap());
    restored.begin_step(0, "move_player");
    restored.note_physical_recovery();
    restored.note_physical_recovery();
    let to = world_at(199., 0., 0.);
    assert!(request_v2(&mut restored, 0, 0, kind, to, safe_ctx()).is_err());
    let i = request_v2(&mut restored, 0, 1, kind, to, safe_ctx()).unwrap();
    assert_eq!(i.id, 4);
}

#[test]
fn rev2_no_old_route_ceiling() {
    let mut sup = assisted_v2();
    for step in 0..15 {
        sup.sync_leg(step, 0);
        sup.note_physical_recovery();
        sup.note_physical_recovery();
        let to = world_at(100., 0., 0.);
        let i = request_v2(
            &mut sup,
            step,
            0,
            InterventionKind::ShortForwardRecovery,
            to,
            safe_ctx(),
        )
        .unwrap();
        sup.verify_next_frame(to.space, to.pos, Some(100.), true, false)
            .unwrap();
        assert_eq!(i.step, step);
    }
    for leg in 1..=5 {
        let to = world_at(15000., 0., 10.);
        let i = request_v2(
            &mut sup,
            15,
            leg,
            InterventionKind::TravelCut,
            to,
            safe_ctx(),
        )
        .unwrap();
        assert_eq!(i.policy_revision, Some(2));
        assert!(i.obstacle_id.is_some());
        sup.verify_next_frame(to.space, to.pos, Some(100.), true, false)
            .unwrap();
    }
    assert_eq!(sup.summary_json()["policy_revision"], 2);
}

use crate::pilot::rev2::{self, Clock, Reason};

#[test]
fn rev2_pending_and_snag_clocks_ignore_camera_and_pauses() {
    let mut clock = Clock::default();
    let a = [0.; 3];
    assert_eq!(
        clock.advance(1., 0., true, false, a, &Default::default()),
        None
    );
    assert_eq!(
        clock.advance(8., 8., false, false, a, &Default::default()),
        None
    );
    assert_eq!(
        clock.advance(1., 0., true, false, a, &Default::default()),
        Some(Reason::Pending)
    );
    let mut motion = Clock::default();
    assert_eq!(
        motion.advance(0., 2., true, true, a, &Default::default()),
        None
    );
    assert_eq!(
        motion.advance(0., 2., true, true, [23., 0., 0.], &Default::default()),
        Some(Reason::Snag)
    );
    let mut progress = Clock::default();
    progress.advance(0., 2., true, true, a, &Default::default());
    assert_eq!(
        progress.advance(0., 2., true, true, [24., 0., 0.], &Default::default()),
        None
    );
}

#[test]
fn rev2_travel_cut_route_tail_direct_and_boundary_fallback() {
    let a = world_at(0., 0., 0.);
    let b = world_at(14000., 0., 0.);
    let cfg = AssistanceConfig::default();
    assert!(rev2::long_leg(a, b, 0., &cfg));
    assert!(!rev2::long_leg(a, world_at(12000., 0., 0.), 0., &cfg));
    assert!(rev2::long_leg(a, a, 13000., &cfg));
    assert!(!rev2::long_leg(
        a,
        interior_at(20000., 0., 0.),
        15000.,
        &cfg
    ));
    assert_eq!(rev2::tail(&[a.pos, b.pos], 3000.), Some([11000., 0., 0.]));
    assert!(rev2::tail(&[], 3000.).is_none());
}

#[test]
fn rev2_obstacle_distinct_and_state_gates() {
    let k = InterventionKind::ApproachRelocation;
    let to = world_at(2100., 0., 500.);
    for update in [
        (|c: &mut SafetyContext| c.in_combat = true) as fn(&mut SafetyContext),
        |c| c.in_pursuit = true,
        |c| c.active_escort_or_follower = true,
        |c| c.timed_challenge = true,
        |c| c.criminal_interaction = true,
        |c| c.active_dialogue = true,
        |c| c.movement_locked = true,
        |c| c.in_menu = true,
        |c| c.dangerous_water_or_hazard = true,
        |c| c.geometry_revision_matches = false,
        |c| c.geometry_loaded = false,
        |c| c.sweep_and_landing_safe = false,
        |c| c.crosses_protected_boundary = true,
        |c| c.crosses_door_or_portal = true,
    ] {
        let mut ctx = safe_ctx();
        update(&mut ctx);
        assert!(request_v2(&mut assisted_v2(), 0, 0, k, to, ctx).is_err());
    }
    let mut sup = assisted_v2();
    assert!(request_v2(&mut sup, 0, 0, k, interior_at(0., 0., 0.), safe_ctx()).is_err());
    request_v2(&mut sup, 0, 0, k, to, safe_ctx()).unwrap();
    assert!(request_v2(&mut sup, 0, 0, k, to, safe_ctx()).is_err());
    sup.verify_next_frame(to.space, to.pos, Some(100.), true, false)
        .unwrap();
    assert!(request_v2(
        &mut sup,
        0,
        0,
        InterventionKind::StanceRetry,
        to,
        safe_ctx()
    )
    .is_err());
    assert_eq!(sup.summary_json()["counts"]["committed"], 1);
}

#[test]
fn rev2_strict_legacy_sibling_and_invalid_evidence() {
    for (tes4, policy) in [
        (true, None),
        (true, Some(PilotNavigationPolicy::Strict)),
        (false, Some(PilotNavigationPolicy::Assisted)),
    ] {
        let mut sup =
            MovementSupervisor::new(policy, Default::default(), Some(temp_log_path("isolation")));
        sup.enable_rev2(tes4);
        assert!(!sup.rev2_enabled());
        assert!(request_v2(
            &mut sup,
            0,
            0,
            InterventionKind::StanceRetry,
            world_at(90., 0., 0.),
            safe_ctx()
        )
        .is_err());
    }
    let mut sup = assisted_v2();
    assert!(!sup.authorize_legacy_put(0, 0, "move_player", "unlogged"));
    let mut missing = assisted_v2();
    missing.log_path = None;
    assert!(request_v2(
        &mut missing,
        0,
        0,
        InterventionKind::ApproachRelocation,
        world_at(80., 0., 0.),
        safe_ctx()
    )
    .is_err());
}

#[test]
fn rev2_trigger_landing_is_outside_and_gate_side_is_retained() {
    let trigger = nvf_play::script_events::TriggerShape {
        pos: [500., 0., 60.],
        rot: [1., 0., 0., 0., 1., 0., 0., 0., 1.],
        scale: 1.,
        kind: nvf_play::script_events::TriggerKind::Sphere { radius: 150. },
    };
    let near = rev2::trigger_edge(&trigger, [0.; 3]);
    assert!(near[0] < 500.);
    let margin = rev2::trigger_margin(22., 120.);
    assert!(swept_trigger_intersects(
        &trigger,
        [near[0] - 60., 0., 0.],
        [near[0] - 52., 0., 0.],
        22.,
        120.
    ));
    assert!(!swept_trigger_intersects(
        &trigger,
        [near[0] - margin, 0., 0.],
        [near[0] - margin + 8., 0., 0.],
        22.,
        120.
    ));
    assert!(rev2::near_side([0.; 3], [100., 0., 0.], [60., 20., 0.]));
    assert!(!rev2::near_side([0.; 3], [100., 0., 0.], [120., 0., 0.]));
}

#[test]
fn rev2_local_footing_without_navmesh_void_occupied_and_wrong_layer() {
    let mut phys = calibration_world();
    phys.world
        .add_static_box(33, [1600., 1600., -10.], [400., 400., 10.]);
    phys.world
        .add_static_box(34, [1400., 1400., 140.], [60., 60., 12.]);
    phys.world.update_queries();
    assert!(rev2::footing(&mut phys, [1600., 1600., 1.], 1., None).is_some());
    assert!(rev2::footing(&mut phys, [600., 600., 1.], 1., None).is_none());
    assert!(rev2::footing(&mut phys, [1400., 1400., 150.], 1., None).is_none());
    let mut pilot = assisted_v2();
    let here = Place {
        space: Space::World(7),
        pos: [200., 200., 1.],
    };
    let goal = rev2::Boundary {
        at: Place {
            pos: [1600., 1600., 1.],
            ..here
        },
        target: None,
        door: false,
        trigger: false,
        route_length: 18000.,
        tail: None,
    };
    pilot.rev2_frame(0.1, 0.1, true);
    for (why, kind) in [
        (Reason::Hard, InterventionKind::ApproachRelocation),
        (Reason::Long, InterventionKind::TravelCut),
        (Reason::Aim, InterventionKind::StanceRetry),
    ] {
        let result = pilot.destination(
            0,
            0,
            why,
            "no path",
            here,
            goal,
            &mut phys,
            None,
            &Default::default(),
        );
        let rev2::Decision::Place(proposal) = result else {
            panic!("{result:?}")
        };
        assert_eq!(proposal.kind, kind);
    }
    let missing = rev2::Boundary {
        at: Place {
            pos: [18000., 17000., 0.],
            ..here
        },
        ..goal
    };
    assert!(matches!(
        pilot.destination(
            0,
            0,
            Reason::Long,
            "stream",
            here,
            missing,
            &mut phys,
            None,
            &Default::default()
        ),
        rev2::Decision::Loading
    ));
    assert_eq!(phys.player.as_ref().unwrap().feet, here.pos);
    assert!(!pilot.has_unresolved_receipt());
    pilot.drop_cut();
    let unreachable_tail = rev2::Boundary {
        tail: Some([800., 800., 1.]),
        ..goal
    };
    let result = pilot.destination(
        0,
        0,
        Reason::Long,
        "tail",
        here,
        unreachable_tail,
        &mut phys,
        None,
        &Default::default(),
    );
    let rev2::Decision::Place(proposal) = result else {
        panic!("{result:?}")
    };
    assert_eq!(proposal.kind, InterventionKind::ApproachRelocation);
    let _other = phys
        .world
        .add_character(8, Default::default(), [1600., 1600., 1.]);
    phys.world.update_queries();
    assert!(rev2::footing(&mut phys, [1600., 1600., 1.], 1., None).is_none());
}

#[test]
fn rev2_r2_proactive_refusals_preserve_the_walk_and_budget() {
    let mut pilot = assisted_v2();
    for x in [50., 100., 150.] {
        let to = world_at(x, 0., 0.);
        request_v2(
            &mut pilot,
            0,
            0,
            InterventionKind::ApproachRelocation,
            to,
            safe_ctx(),
        )
        .unwrap();
        pilot
            .verify_next_frame(to.space, to.pos, Some(100.), true, false)
            .unwrap();
    }
    let before = pilot.snapshot_budgets();
    let here = world_at(150., 0., 0.);
    let goal = world_at(16000., 0., 0.);
    for (reason, wall, sim, moving) in [
        (Reason::Long, 0., 0., false),
        (Reason::Pending, 2., 0., false),
        (Reason::Snag, 0., 4., true),
    ] {
        pilot.rev2_frame(wall, sim, true);
        assert_eq!(
            pilot.rev2_reason(0, 0, here, goal, moving, true),
            Some(reason)
        );
        assert_eq!(pilot.walk_refusal(None, reason, "blocked".into()), None);
        pilot.rev2_frame(0.1, 0.1, true);
        assert_eq!(pilot.rev2_reason(0, 0, here, goal, moving, true), None);
        assert_eq!(pilot.snapshot_budgets(), before);
    }
    assert!(request_v2(
        &mut pilot,
        0,
        0,
        InterventionKind::StanceRetry,
        world_at(250., 0., 0.),
        safe_ctx()
    )
    .is_err());
    assert_eq!(
        pilot.walk_refusal(Some("no path"), Reason::Hard, "unsafe".into()),
        Some("unsafe".to_string())
    );
    // A hard request can finish loading on a later proactive poll.
    assert_eq!(
        pilot.walk_refusal(None, Reason::Hard, "unavailable".into()),
        None
    );
}

#[test]
fn rev2_r2_subwalk_holds_outer_pending_and_motion_clocks() {
    let here = interior_at(0., 0., 0.);
    let goal = interior_at(500., 0., 0.);
    for (side, step, exit) in [
        (true, false, false),
        (false, true, false),
        (false, false, true),
    ] {
        for moving in [false, true] {
            let mut pilot = assisted_v2();
            let owns = rev2::owns_walk_clock(false, side, step, exit);
            pilot.rev2_frame(2., 4., true);
            assert_eq!(pilot.rev2_reason(0, 0, here, goal, moving, owns), None);
            let child = rev2::owns_walk_clock(false, false, false, false);
            pilot.rev2_frame(0.1, 0.1, true);
            assert_eq!(pilot.rev2_reason(0, 0, here, goal, moving, child), None);
            pilot.rev2_frame(2., 4., true);
            assert_eq!(
                pilot.rev2_reason(0, 0, here, goal, moving, child),
                Some(if moving {
                    Reason::Snag
                } else {
                    Reason::Pending
                })
            );
        }
    }
}

#[test]
fn rev21_box_defers_only_long_until_clear() {
    let mut pilot = assisted_v2();
    let here = world_at(0., 0., 0.);
    let goal = world_at(18000., 0., 0.);
    for _ in 0..3 {
        pilot.rev2_frame(0.1, 0.1, true);
        assert_eq!(
            pilot.rev2_reason(0, 0, here, goal, false, true),
            Some(Reason::Long)
        );
        match rev2::waiting_box(Reason::Long) {
            Ok(rev2::Decision::Walk) => (),
            Err(e) => assert_eq!(pilot.walk_refusal(None, Reason::Long, e), None),
            other => panic!("{other:?}"),
        }
    }
    assert!(rev2::waiting_box(Reason::Hard).is_err());
    pilot.walk_refusal(None, Reason::Long, "gate".into());
    assert_eq!(pilot.rev2_reason(0, 0, here, goal, false, true), None);
}

fn calibration_world() -> nvf_play::phys::PhysState {
    use nvf_play::phys::{
        cells::{PhysCell, Space as Loaded},
        PhysState,
    };
    let mut phys = PhysState::default();
    phys.world =
        nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(Default::default()));
    phys.reset(Loaded::Exterior);
    phys.worldspace = 7;
    phys.cells
        .insert(PhysCell::Exterior(0, 0), Default::default());
    let mut body = phys
        .world
        .add_character(0, Default::default(), [200., 200., 1.]);
    body.grounded = true;
    phys.player = Some(body);

    phys
}

fn calibration_probe(
    phys: &mut nvf_play::phys::PhysState,
    z: f32,
    target: Option<fnv_sim::FormId>,
    door: bool,
    grid: Option<&fnv_nav::PathGrids>,
) -> rev2::Decision {
    let mut pilot = assisted_v2();
    pilot.rev2_frame(0.1, 0.1, true);
    let here = Place {
        space: match phys.space {
            nvf_play::phys::cells::Space::Exterior => Space::World(7),
            nvf_play::phys::cells::Space::Interior(id) => Space::Interior(id),
        },
        pos: [200., 200., 1.],
    };
    let goal = rev2::Boundary {
        at: Place {
            pos: [1600., 1600., z],
            ..here
        },
        target,
        door,
        trigger: false,
        route_length: 18000.,
        tail: None,
    };
    phys.world.update_queries();
    pilot.destination(
        0,
        0,
        Reason::Hard,
        "probe",
        here,
        goal,
        phys,
        grid,
        &Default::default(),
    )
}

#[test]
fn rev21_coordinate_center_and_buried_ray_preserve_occlusion() {
    let mut phys = calibration_world();
    phys.world
        .add_static_box(33, [1600., 1600., -10.], [400., 400., 10.]);
    for z in [1., -12.] {
        let d = calibration_probe(&mut phys, z, None, false, None);
        let rev2::Decision::Place(p) = d else {
            panic!("{d:?}")
        };
        assert_eq!(&p.at.pos[..2], &[1600., 1600.]);
    }
    phys.world
        .add_static_box(37, [1600., 1600., 50.], [24., 24., 50.]);
    for door in [true, false] {
        assert!(matches!(
            calibration_probe(&mut phys, 1., Some(fnv_sim::FormId(42)), door, None),
            rev2::Decision::Refuse(_)
        ));
    }
}

fn open_land() -> nvf_play::phys::PhysState {
    let mut phys = calibration_world();
    phys.world
        .add_terrain((0, 0), &vec![0.; fnv_world::land::SIDE.pow(2)]);
    phys
}

#[test]
fn rev21_open_terrain_bounded_height() {
    let mut phys = open_land();
    let door = calibration_probe(&mut phys, 64., Some(fnv_sim::FormId(42)), true, None);
    let rev2::Decision::Place(p) = door else {
        panic!("{door:?}")
    };
    assert!(rev2::near_side(
        [200., 200., 1.],
        [1600., 1600., 64.],
        p.at.pos
    ));
    for z in [96., -96.] {
        let d = calibration_probe(&mut phys, z, None, false, None);
        assert!(matches!(d, rev2::Decision::Place(_)), "{d:?}");
    }
    assert!(matches!(
        calibration_probe(&mut phys, 300., None, false, None),
        rev2::Decision::Refuse(_)
    ));
}

#[test]
fn rev21_protected_terrain_and_layer_controls() {
    use fnv_phys::Owner;
    assert!(!rev2::same_support(
        Owner::Terrain { x: 0, y: 0 },
        Owner::Terrain { x: 1, y: 0 }
    ));
    let mut phys = open_land();
    let mut grid = fnv_nav::PathGrids::default();
    grid.add_subspace(fnv_nav::pathgrid::SubSpaceVolume::from_placement(
        44,
        Space::World(7),
        [1600., 1600., 0.],
        [500., 500., 60.],
        [0.; 3],
        1.,
    ));
    assert!(matches!(
        calibration_probe(&mut phys, 96., None, false, Some(&grid)),
        rev2::Decision::Refuse(_)
    ));
    phys.world
        .set_water(fnv_phys::WaterArea::Exterior(0, 0), Some(200.));
    assert!(matches!(
        calibration_probe(&mut phys, 96., None, false, None),
        rev2::Decision::Refuse(_)
    ));
    phys.world
        .set_water(fnv_phys::WaterArea::Exterior(0, 0), None);
    phys.world
        .add_static_box(35, [1600., 1600., 145.], [400., 400., 5.]);
    assert!(matches!(
        calibration_probe(&mut phys, 96., None, false, None),
        rev2::Decision::Refuse(_)
    ));
    let mut interior = open_land();
    use nvf_play::phys::cells::{PhysCell, Space as Loaded};
    interior.space = Loaded::Interior(1);
    interior
        .cells
        .insert(PhysCell::Interior(1), Default::default());
    assert!(matches!(
        calibration_probe(&mut interior, 96., None, false, None),
        rev2::Decision::Refuse(_)
    ));
}

#[test]
fn rev21_void_has_rejection_counts() {
    let mut phys = calibration_world();
    let d = calibration_probe(&mut phys, 1., None, false, None);
    let rev2::Decision::Refuse(detail) = d else {
        panic!("{d:?}")
    };
    assert!(
        detail.contains("stand=") && detail.contains("owner=") && detail.contains("sight="),
        "{detail}"
    );
}

fn rev22_probe(
    phys: &mut nvf_play::phys::PhysState,
    why: Reason,
    distance: f32,
    z: f32,
    prior: bool,
) -> rev2::Decision {
    let mut pilot = assisted_v2();
    pilot.rev2_frame(0.1, 0.1, true);
    let here = Place {
        space: match phys.space {
            nvf_play::phys::cells::Space::Exterior => Space::World(7),
            nvf_play::phys::cells::Space::Interior(id) => Space::Interior(id),
        },
        pos: [1600. - distance, 1600., 1.],
    };
    if prior {
        pilot
            .rev2
            .as_mut()
            .unwrap()
            .record(0, 0, space_label(here.space), here.pos);
    }
    let goal = rev2::Boundary {
        at: Place {
            pos: [1600., 1600., z],
            ..here
        },
        target: Some(fnv_sim::FormId(42)),
        door: false,
        trigger: false,
        route_length: 0.,
        tail: None,
    };
    phys.world.update_queries();
    pilot.destination(
        0,
        0,
        why,
        "probe",
        here,
        goal,
        phys,
        Some(&fnv_nav::PathGrids::default()),
        &Default::default(),
    )
}

fn rev22_floor() -> nvf_play::phys::PhysState {
    let mut phys = calibration_world();
    phys.world
        .add_static_box(33, [1600., 1600., -10.], [400., 400., 10.]);
    phys
}

fn rev22_interior_floor() -> nvf_play::phys::PhysState {
    use nvf_play::phys::cells::{PhysCell, Space as Loaded};
    let mut phys = rev22_floor();
    phys.space = Loaded::Interior(7);
    phys.cells.insert(PhysCell::Interior(7), Default::default());
    phys
}

#[test]
fn rev22_pending_requires_progress_after_commit() {
    let mut phys = rev22_floor();
    assert!(matches!(
        rev22_probe(&mut phys, Reason::Pending, 40., 1., true),
        rev2::Decision::Refuse(_)
    ));
    assert!(matches!(
        rev22_probe(&mut phys, Reason::Pending, 100., 1., true),
        rev2::Decision::Place(_)
    ));
    assert!(matches!(
        rev22_probe(&mut phys, Reason::Hard, 40., 1., true),
        rev2::Decision::Place(_)
    ));
}

#[test]
fn rev22_interaction_hint_needs_real_support_and_target() {
    let mut phys = rev22_interior_floor();
    assert!(matches!(
        rev22_probe(&mut phys, Reason::Hard, 240., 64., false),
        rev2::Decision::Refuse(_)
    ));
    phys.world
        .add_static_box(42, [1600., 1600., 32.], [8., 8., 32.]);
    let d = rev22_probe(&mut phys, Reason::Hard, 240., 64., false);
    let rev2::Decision::Place(p) = d else {
        panic!("{d:?}")
    };
    assert!(p.at.pos[2] < 5.);
    assert_eq!(p.face, [1600., 1600., 64.]);
    // The overhead slab blocks standing clearance without supplying a floor
    // within the controller's stair tolerance of the target.
    phys.world
        .add_static_box(55, [1600., 1600., 116.], [250., 250., 4.]);
    assert!(matches!(
        rev22_probe(&mut phys, Reason::Hard, 240., 64., false),
        rev2::Decision::Refuse(_)
    ));
    // A real intermediate deck, more than one step from both the player
    // and the elevated pivot, cannot qualify as the known approach layer.
    let mut stacked = rev22_interior_floor();
    stacked
        .world
        .add_static_box(42, [1600., 1600., 50.], [8., 8., 50.]);
    stacked
        .world
        .add_static_box(55, [1600., 1600., 46.], [250., 250., 4.]);
    assert!(matches!(
        rev22_probe(&mut stacked, Reason::Hard, 240., 100., false),
        rev2::Decision::Refuse(_)
    ));
}

#[test]
fn rev22_aim_needs_exposed_first_hit() {
    let mut phys = rev22_floor();
    phys.world
        .add_static_box(51, [1600., 1600., 32.], [25., 25., 34.]);
    assert!(matches!(
        rev22_probe(&mut phys, Reason::Aim, 180., 60., false),
        rev2::Decision::Refuse(_)
    ));
    phys.world
        .add_static_box(42, [1600., 1600., 76.], [7., 7., 4.]);
    let d = rev22_probe(&mut phys, Reason::Aim, 180., 60., false);
    assert!(matches!(d, rev2::Decision::Place(_)), "{d:?}");
    phys.world
        .add_static_box(52, [1600., 1600., 86.], [25., 25., 21.]);
    assert!(matches!(
        rev22_probe(&mut phys, Reason::Aim, 180., 60., false),
        rev2::Decision::Refuse(_)
    ));
}

#[test]
fn rev22_refusal_distinguishes_side_subspace_and_height() {
    let mut phys = rev22_interior_floor();
    let d = calibration_probe(&mut phys, 90., Some(fnv_sim::FormId(42)), true, None);
    let rev2::Decision::Refuse(detail) = d else {
        panic!("{d:?}")
    };
    assert!(
        detail.contains("side=")
            && detail.contains("subspace=")
            && detail.contains("layer=")
            && detail.contains("anchor=door"),
        "{detail}"
    );
}

#[test]
fn rev22_reciprocal_door_seed_stays_on_near_side() {
    use fnv_sim::{refs::Teleport, FormId};
    use nvf_play::phys::cells::{PhysCell, Space as Loaded};
    let mut phys = rev22_floor();
    phys.space = Loaded::Interior(7);
    phys.cells.insert(PhysCell::Interior(7), Default::default());
    phys.world.update_queries();
    let mut forms = fnv_sim::forms::FormStore::default();
    forms.sigs.insert(FormId(51), *b"DOOR");
    let here = Place {
        space: Space::Interior(7),
        pos: [1300., 1600., 1.],
    };
    let at = Place {
        pos: [1600., 1600., 70.],
        ..here
    };
    for (x, reciprocal, allowed) in [
        (1520., true, true),
        (1680., true, false),
        (1520., false, false),
    ] {
        let mut refs = fnv_sim::RefTable::default();
        let mut source = crate::test_fixtures::placed(42, 51, 7);
        source.pos = at.pos;
        let mut peer = crate::test_fixtures::placed(43, 51, 8);
        source.teleport = Some(Teleport {
            door: peer.id,
            pos: peer.pos,
            rot: [0.; 3],
            no_alarm: false,
        });
        peer.teleport = reciprocal.then_some(Teleport {
            door: source.id,
            pos: [x, 1600., 1.],
            rot: [0.; 3],
            no_alarm: false,
        });
        let goal = rev2::Boundary {
            at,
            target: Some(source.id),
            door: true,
            trigger: false,
            route_length: 0.,
            tail: None,
        };
        refs.refs.insert(source.id, source);
        refs.refs.insert(peer.id, peer);
        let world = fnv_sim::World::new(&forms, &refs, Default::default());
        let mut pilot = assisted_v2();
        pilot.rev2_frame(0.1, 0.1, true);
        let d = pilot.destination_in_world(
            0,
            0,
            Reason::Hard,
            "door",
            here,
            goal,
            &mut phys,
            Some(&fnv_nav::PathGrids::default()),
            &Default::default(),
            Some(&world),
        );
        assert_eq!(matches!(d, rev2::Decision::Place(_)), allowed, "{d:?}");
    }
}

#[test]
fn t04_exterior_static_raised_floor_admitted_and_roofs_rejected() {
    let mut phys = rev22_floor();
    let door = calibration_probe(&mut phys, 90., Some(fnv_sim::FormId(42)), true, None);
    let rev2::Decision::Place(p) = door else {
        panic!("{door:?}")
    };
    assert!(p.at.pos[2] < 5.);
    let high = calibration_probe(&mut phys, 190., None, false, None);
    let rev2::Decision::Place(p) = high else {
        panic!("{high:?}")
    };
    assert!(p.at.pos[2] < 5.);
    assert!(matches!(
        calibration_probe(&mut phys, 300., None, false, None),
        rev2::Decision::Refuse(_)
    ));
    // An overhead roof slab above the anchor must reject both the covered floor
    // beneath it and snapping up onto the roof above the anchor.
    phys.world
        .add_static_box(55, [1600., 1600., 180.], [400., 400., 5.]);
    assert!(matches!(
        calibration_probe(&mut phys, 90., None, false, None),
        rev2::Decision::Refuse(_)
    ));
    // Close-range Aim keeps strict floor tolerance on static floors even in exterior worldspaces.
    let mut aim_phys = rev22_floor();
    assert!(matches!(
        rev22_probe(&mut aim_phys, Reason::Aim, 600., 90., false),
        rev2::Decision::Refuse(_)
    ));
}

#[test]
fn t04_exterior_slope_downward_and_upward_lifts() {
    let mut phys = open_land();
    for z in [200., -200.] {
        let d = calibration_probe(&mut phys, z, None, false, None);
        assert!(matches!(d, rev2::Decision::Place(_)), "z={z}: {d:?}");
    }
    assert!(matches!(
        calibration_probe(&mut phys, 280., None, false, None),
        rev2::Decision::Refuse(_)
    ));
    let mut interior = open_land();
    use nvf_play::phys::cells::{PhysCell, Space as Loaded};
    interior.space = Loaded::Interior(1);
    interior
        .cells
        .insert(PhysCell::Interior(1), Default::default());
    assert!(matches!(
        calibration_probe(&mut interior, 200., None, false, None),
        rev2::Decision::Refuse(_)
    ));
}

#[test]
fn t04_exterior_load_door_allows_front_porch_but_hinged_and_interior_stay_near_side() {
    use fnv_sim::{refs::Teleport, FormId};
    let mut forms = fnv_sim::forms::FormStore::default();
    forms.sigs.insert(FormId(51), *b"DOOR");
    let here_pos = [1300., 1600., 1.];
    let door_pos = [1600., 1600., 1.];
    let run_case = |interior: bool, has_teleport: bool, with_world: bool| {
        let mut phys = if interior {
            rev22_interior_floor()
        } else {
            rev22_floor()
        };
        // Wall blocking the entire rear (-X) side of the door from `here_pos`,
        // leaving only the front porch (+X) unobstructed.
        phys.world
            .add_static_box(60, [1570., 1600., 60.], [12., 240., 60.]);
        phys.world.update_queries();
        let space = if interior {
            Space::Interior(7)
        } else {
            Space::World(7)
        };
        let here = Place {
            space,
            pos: here_pos,
        };
        let at = Place {
            space,
            pos: door_pos,
        };
        let mut refs = fnv_sim::RefTable::default();
        let mut source = crate::test_fixtures::placed(42, 51, 7);
        source.pos = door_pos;
        if has_teleport {
            let peer = crate::test_fixtures::placed(43, 51, 8);
            source.teleport = Some(Teleport {
                door: peer.id,
                pos: peer.pos,
                rot: [0.; 3],
                no_alarm: false,
            });
            refs.refs.insert(peer.id, peer);
        }
        refs.refs.insert(source.id, source);
        let world = fnv_sim::World::new(&forms, &refs, Default::default());
        let goal = rev2::Boundary {
            at,
            target: Some(FormId(42)),
            door: true,
            trigger: false,
            route_length: 0.,
            tail: None,
        };
        let mut pilot = assisted_v2();
        pilot.rev2_frame(0.1, 0.1, true);
        pilot.destination_in_world(
            0,
            0,
            Reason::Hard,
            "door",
            here,
            goal,
            &mut phys,
            Some(&fnv_nav::PathGrids::default()),
            &Default::default(),
            with_world.then_some(&world),
        )
    };
    // Exterior load door resolves front porch (+X) even when approached from behind (-X).
    let ext_load = run_case(false, true, true);
    let rev2::Decision::Place(p) = ext_load else {
        panic!("{ext_load:?}")
    };
    assert!(p.at.pos[0] > door_pos[0], "{:?}", p.at.pos);
    // Exterior hinged door (no XTEL) still enforces near_side and refuses.
    assert!(matches!(
        run_case(false, false, true),
        rev2::Decision::Refuse(_)
    ));
    // Interior load door still enforces near_side and refuses.
    assert!(matches!(
        run_case(true, true, true),
        rev2::Decision::Refuse(_)
    ));
    // Missing world data fails closed and enforces near_side even on exterior doors.
    assert!(matches!(
        run_case(false, true, false),
        rev2::Decision::Refuse(_)
    ));
}

#[test]
fn t04_exterior_subspace_exits_origin_but_protects_destination_and_interior() {
    use nvf_play::phys::cells::{PhysCell, Space as Loaded};
    let mut phys = open_land();
    let mut grid = fnv_nav::PathGrids::default();
    // Origin lies inside an exterior SBSP box, while destination is in open worldspace.
    grid.add_subspace(fnv_nav::pathgrid::SubSpaceVolume::from_placement(
        44,
        Space::World(7),
        [200., 200., 0.],
        [300., 300., 120.],
        [0.; 3],
        1.,
    ));
    let d = calibration_probe(&mut phys, 1., None, false, Some(&grid));
    assert!(matches!(d, rev2::Decision::Place(_)), "{d:?}");
    // Destination subspace mismatch is still strictly rejected in exterior worldspaces.
    grid.add_subspace(fnv_nav::pathgrid::SubSpaceVolume::from_placement(
        45,
        Space::World(7),
        [1600., 1600., 0.],
        [500., 500., 60.],
        [0.; 3],
        1.,
    ));
    assert!(matches!(
        calibration_probe(&mut phys, 96., None, false, Some(&grid)),
        rev2::Decision::Refuse(_)
    ));
    // Interior subspace isolation remains strictly enforced against origin SBSP mismatch.
    let mut interior = open_land();
    interior.space = Loaded::Interior(7);
    interior
        .cells
        .insert(PhysCell::Interior(7), Default::default());
    let mut igrid = fnv_nav::PathGrids::default();
    igrid.add_subspace(fnv_nav::pathgrid::SubSpaceVolume::from_placement(
        46,
        Space::Interior(7),
        [200., 200., 0.],
        [300., 300., 120.],
        [0.; 3],
        1.,
    ));
    assert!(matches!(
        calibration_probe(&mut interior, 1., None, false, Some(&igrid)),
        rev2::Decision::Refuse(_)
    ));
}

#[test]
fn t04_local_mobility_tangent_fallback_and_cramped_pocket_refusal() {
    let probe_strip = |half_y: f32| {
        let mut phys = calibration_world();
        // Narrow walkway spanning x in [1520, 1529]: only (r=72, turn=0) at x=1528 lands on it,
        // and stepping 8u straight toward center (x=1536) falls off the edge.
        phys.world
            .add_static_box(33, [1524.5, 1600., -10.], [4.5, half_y, 10.]);
        phys.world.update_queries();
        let mut pilot = assisted_v2();
        pilot.rev2_frame(0.1, 0.1, true);
        let here = Place {
            space: Space::World(7),
            pos: [1400., 1600., 1.],
        };
        let goal = rev2::Boundary {
            at: Place {
                pos: [1600., 1600., 40.],
                ..here
            },
            target: Some(fnv_sim::FormId(42)),
            door: false,
            trigger: false,
            route_length: 0.,
            tail: None,
        };
        pilot.destination(
            0,
            0,
            Reason::Hard,
            "curb",
            here,
            goal,
            &mut phys,
            None,
            &Default::default(),
        )
    };
    // Open tangent walkway along Y succeeds even when forward -dir*8u steps off the curb.
    let ok = probe_strip(120.);
    assert!(matches!(ok, rev2::Decision::Place(_)), "{ok:?}");
    // Tiny cramped pillar where all 3 local 8u directions fail is still refused.
    let cramped = probe_strip(4.);
    assert!(matches!(cramped, rev2::Decision::Refuse(_)), "{cramped:?}");
}

#[test]
fn t04_recoverable_wait_exhausted_and_oscillating_snag_clock() {
    use crate::pilot::RouteFailure;
    let pending = RouteFailure::Pending("door landing");
    assert!(!rev2::recoverable(&pending));
    assert!(rev2::recoverable_wait_exhausted(&pending));
    let wrapped = RouteFailure::Recovery {
        original: Box::new(RouteFailure::Pending("door surface work")),
        outcome: "exhausted",
    };
    assert!(!rev2::recoverable(&wrapped));
    assert!(rev2::recoverable_wait_exhausted(&wrapped));
    let no_transition = RouteFailure::NoTransition {
        from: world_at(0., 0., 0.).space,
        to: interior_at(0., 0., 0.).space,
    };
    assert!(!rev2::recoverable(&no_transition));
    assert!(!rev2::recoverable_wait_exhausted(&no_transition));
    let limited = RouteFailure::SearchLimited {
        expanded: 100,
        budget: 100,
    };
    assert!(rev2::recoverable(&limited));
    assert!(rev2::recoverable_wait_exhausted(&limited));

    // Oscillating actionable / !actionable without 24u net movement still hits Snag at 4s.
    let mut clock = Clock::default();
    let cfg = Default::default();
    assert_eq!(clock.advance(1., 1., true, false, [0., 0., 0.], &cfg), None);
    assert_eq!(clock.advance(1., 1., true, true, [5., 0., 0.], &cfg), None);
    assert_eq!(
        clock.advance(1., 1., true, false, [10., 0., 0.], &cfg),
        None
    );
    assert_eq!(
        clock.advance(1., 1., true, true, [15., 0., 0.], &cfg),
        Some(Reason::Snag)
    );
    // Genuine >= 24u movement resets the snag clock even across !actionable replans.
    let mut moving = Clock::default();
    assert_eq!(
        moving.advance(1., 2., true, false, [0., 0., 0.], &cfg),
        None
    );
    assert_eq!(
        moving.advance(1., 2., true, true, [30., 0., 0.], &cfg),
        None
    );
}

#[test]
fn t07_rev2_interior_connected_subspace_allowed_while_sealed_chamber_rejected() {
    use fnv_nav::pathgrid::SubSpaceVolume;
    use fnv_world::pathgrid::{PathGrid, PathGridPoint, PathGridRefLink};
    use std::collections::BTreeMap;

    let space = Space::Interior(7);
    let gate_ref = 777u32;
    let build_grid = |connected: bool| {
        let points = [[200., 200., 1.], [900., 900., 1.], [1600., 1600., 1.]]
            .into_iter()
            .map(|pos| PathGridPoint {
                pos,
                connection_count: 1,
                auto_generated: false,
                enabled: true,
            })
            .collect();
        let adjacency = if connected {
            vec![vec![1], vec![0, 2], vec![1]]
        } else {
            vec![vec![], vec![], vec![]]
        };
        let mut grid = fnv_nav::PathGrids::assemble(
            BTreeMap::from([(
                7,
                PathGrid {
                    cell: 7,
                    form_id: 70,
                    points,
                    adjacency,
                    inter_cell: vec![],
                    ref_links: vec![PathGridRefLink {
                        reference: gate_ref,
                        points: vec![1],
                    }],
                },
            )]),
            |_| Some(space),
        );
        grid.add_subspace(SubSpaceVolume::from_placement(
            46,
            space,
            [200., 200., 0.],
            [300., 300., 120.],
            [0.; 3],
            1.,
        ));
        grid
    };

    let mut phys = rev22_interior_floor();
    let mut connected = build_grid(true);
    let d = calibration_probe(&mut phys, 1., None, false, Some(&connected));
    assert!(matches!(d, rev2::Decision::Place(_)), "{d:?}");

    // Disabling the ref-linked bridge node blocks crossing the interior SBSP boundary.
    connected.set_linked_points_enabled(gate_ref, false);
    assert!(matches!(
        calibration_probe(&mut phys, 1., None, false, Some(&connected)),
        rev2::Decision::Refuse(_)
    ));

    // Re-enabling restores access, while a destination vertical-storey SBSP mismatch
    // still fails closed via segment_respects_subspaces_places(landed, at).
    connected.set_linked_points_enabled(gate_ref, true);
    assert!(matches!(
        calibration_probe(&mut phys, 1., None, false, Some(&connected)),
        rev2::Decision::Place(_)
    ));
    connected.add_subspace(SubSpaceVolume::from_placement(
        47,
        space,
        [1600., 1600., 0.],
        [500., 500., 60.],
        [0.; 3],
        1.,
    ));
    assert!(matches!(
        calibration_probe(&mut phys, 96., None, false, Some(&connected)),
        rev2::Decision::Refuse(_)
    ));

    // A sealed/disconnected interior SBSP chamber with zero connecting edges stays refused.
    let sealed = build_grid(false);
    assert!(matches!(
        calibration_probe(&mut phys, 1., None, false, Some(&sealed)),
        rev2::Decision::Refuse(_)
    ));
}

#[test]
fn t10_tall_exterior_load_door_reciprocal_landing_and_archway_lintel() {
    use fnv_sim::{refs::Teleport, FormId};

    for base in [42u32, 8400u32] {
        let mut forms = fnv_sim::forms::FormStore::default();
        forms.sigs.insert(FormId(base + 50), *b"DOOR");
        let here_pos = [1320., 1600., 1.];
        let land_pos = [1528., 1600., 1.];

        let run_tall = |interior: bool,
                        door_z: f32,
                        reciprocal: bool,
                        coordinate_only: bool,
                        block_chest: bool,
                        low_ceiling: bool| {
            let mut phys = if interior {
                rev22_interior_floor()
            } else {
                rev22_floor()
            };
            let door_pos = [1600., 1600., door_z];
            // Full-height portcullis collider embedded in the archway (z in [0, 700]),
            // preventing a non-door coordinate at z=315 from landing on top of the gate leaf.
            phys.world
                .add_static_box(base, [1600., 1600., 350.], [8., 48., 350.]);
            // Overhead stone archway facade above the gate opening (z in [155, 700])
            // blocking the eye-to-pivot ray while leaving the chest-height activation
            // ray clear underneath (and preventing standing on top of the lintel).
            phys.world
                .add_static_box(base + 90, [1570., 1600., 427.5], [6., 60., 272.5]);
            if block_chest {
                phys.world
                    .add_static_box(base + 91, [1568., 1600., 350.], [4., 72., 350.]);
                phys.world
                    .add_static_box(base + 92, [1632., 1600., 350.], [4., 72., 350.]);
                phys.world
                    .add_static_box(base + 94, [1600., 1532., 350.], [36., 4., 350.]);
                phys.world
                    .add_static_box(base + 95, [1600., 1668., 350.], [36., 4., 350.]);
            }
            if low_ceiling {
                phys.world
                    .add_static_box(base + 93, [1600., 1600., 90.], [400., 400., 5.]);
            }
            phys.world.update_queries();

            let space = if interior {
                Space::Interior(7)
            } else {
                Space::World(7)
            };
            let cell_id = if interior { 7 } else { base + 70 };
            let mut refs = fnv_sim::RefTable::default();
            if !interior {
                refs.cell_world.insert(FormId(cell_id), FormId(7));
            }
            let mut source = crate::test_fixtures::placed(base, base + 50, cell_id);
            source.pos = door_pos;
            let mut peer = crate::test_fixtures::placed(base + 1, base + 50, base + 71);
            source.teleport = Some(Teleport {
                door: peer.id,
                pos: peer.pos,
                rot: [0.; 3],
                no_alarm: false,
            });
            peer.teleport = reciprocal.then_some(Teleport {
                door: source.id,
                pos: land_pos,
                rot: [0.; 3],
                no_alarm: false,
            });
            refs.refs.insert(source.id, source);
            refs.refs.insert(peer.id, peer);
            let world = fnv_sim::World::new(&forms, &refs, Default::default());

            let here = Place {
                space,
                pos: here_pos,
            };
            let goal = rev2::Boundary {
                at: Place {
                    space,
                    pos: door_pos,
                },
                target: (!coordinate_only).then_some(FormId(base)),
                door: !coordinate_only,
                trigger: false,
                route_length: 0.,
                tail: None,
            };
            let mut pilot = assisted_v2();
            pilot.rev2_frame(0.1, 0.1, true);
            pilot.destination_in_world(
                0,
                0,
                Reason::Hard,
                "tall_gate",
                here,
                goal,
                &mut phys,
                Some(&fnv_nav::PathGrids::default()),
                &Default::default(),
                Some(&world),
            )
        };

        // Positive control: tall exterior portcullis (rise = 314u > TERRAIN_RANGE) resolves
        // via winning reciprocal XTEL landing and aims chest-high onto the door leaf.
        let ok = run_tall(false, 315., true, false, false, false);
        let rev2::Decision::Place(p) = ok else {
            panic!("base={base}: {ok:?}")
        };
        assert!(p.at.pos[2] < 5., "{:?}", p.at.pos);
        assert!((p.at.pos[0] - 1528.).abs() <= 24., "{:?}", p.at.pos);
        assert_eq!(p.face, [1600., 1600., p.at.pos[2] + 60.]);

        // Negative controls: missing reciprocal XTEL, non-door coordinate at 315u,
        // interior door, rise > 560u, chest-height occluding walls, and low ceiling.
        assert!(matches!(
            run_tall(false, 315., false, false, false, false),
            rev2::Decision::Refuse(_)
        ));
        assert!(matches!(
            run_tall(false, 315., true, true, false, false),
            rev2::Decision::Refuse(_)
        ));
        assert!(matches!(
            run_tall(true, 315., true, false, false, false),
            rev2::Decision::Refuse(_)
        ));
        assert!(matches!(
            run_tall(false, 590., true, false, false, false),
            rev2::Decision::Refuse(_)
        ));
        assert!(matches!(
            run_tall(false, 315., true, false, true, false),
            rev2::Decision::Refuse(_)
        ));
        assert!(matches!(
            run_tall(false, 315., true, false, false, true),
            rev2::Decision::Refuse(_)
        ));
    }
}

#[test]
fn t10_non_door_exterior_ref_rejects_wrong_storey_and_preserves_upper_deck() {
    // Scenario A: exterior non-door reference 209u above floor is refused (exceeds
    // NON_DOOR_REF_MAX_DZ = 128u), while an exterior coordinate at 210u still resolves.
    let mut phys = rev22_floor();
    phys.world.update_queries();
    let here = Place {
        space: Space::World(7),
        pos: [1300., 1600., 1.],
    };
    let ref_goal = rev2::Boundary {
        at: Place {
            space: Space::World(7),
            pos: [1600., 1600., 210.],
        },
        target: Some(fnv_sim::FormId(42)),
        door: false,
        trigger: false,
        route_length: 0.,
        tail: None,
    };
    let mut pilot = assisted_v2();
    pilot.rev2_frame(0.1, 0.1, true);
    assert!(matches!(
        pilot.destination(
            0,
            0,
            Reason::Hard,
            "elevated_npc",
            here,
            ref_goal,
            &mut phys,
            None,
            &Default::default(),
        ),
        rev2::Decision::Refuse(_)
    ));
    let coord_goal = rev2::Boundary {
        target: None,
        ..ref_goal
    };
    let mut coord_pilot = assisted_v2();
    coord_pilot.rev2_frame(0.1, 0.1, true);
    assert!(matches!(
        coord_pilot.destination(
            0,
            0,
            Reason::Hard,
            "elevated_coord",
            here,
            coord_goal,
            &mut phys,
            None,
            &Default::default(),
        ),
        rev2::Decision::Place(_)
    ));

    // Scenario B: player on an upper deck (z = 181) targeting a wall activator (z = 170)
    // lands on the upper deck, and refuses dropping 170u onto lower ground when no deck
    // reaches the target.
    let dock_probe = |deck_max_x: f32| {
        let mut phys = calibration_world();
        phys.world
            .add_static_box(33, [1600., 1600., -10.], [400., 400., 10.]);
        let half_x = (deck_max_x - 1200.) * 0.5;
        let mid_x = 1200. + half_x;
        phys.world
            .add_static_box(34, [mid_x, 1600., 175.], [half_x, 150., 5.]);
        phys.world.update_queries();
        let mut pilot = assisted_v2();
        pilot.rev2_frame(0.1, 0.1, true);
        let dock_here = Place {
            space: Space::World(7),
            pos: [1420., 1600., 181.],
        };
        let poster_goal = rev2::Boundary {
            at: Place {
                space: Space::World(7),
                pos: [1600., 1600., 170.],
            },
            target: Some(fnv_sim::FormId(42)),
            door: false,
            trigger: false,
            route_length: 0.,
            tail: None,
        };
        pilot.destination(
            0,
            0,
            Reason::Hard,
            "upper_deck_poster",
            dock_here,
            poster_goal,
            &mut phys,
            None,
            &Default::default(),
        )
    };
    let on_deck = dock_probe(1560.);
    let rev2::Decision::Place(p) = on_deck else {
        panic!("{on_deck:?}")
    };
    assert!(p.at.pos[2] >= 175., "{:?}", p.at.pos);
    assert!(matches!(dock_probe(1440.), rev2::Decision::Refuse(_)));
}

#[test]
fn t10_per_target_obstacle_budget_anti_ping_pong_and_checkpoint_roundtrip() {
    let req = |sup: &mut MovementSupervisor, from: Place, to: Place, target: Option<u32>| {
        let witnesses = match target {
            Some(t) => json!({ "target_ref": t }),
            None => json!({}),
        };
        sup.request_intervention(
            0,
            0,
            "move_player",
            InterventionKind::ApproachRelocation,
            "blocked",
            2.,
            from,
            to,
            Some(1200.),
            9,
            Some(100.),
            &safe_ctx(),
            witnesses,
        )
    };

    // Per-target budget: each distinct target_ref gets up to 3 commits with its own
    // `:ref:XXXXXXXX` obstacle_id, bounded by the hard outer ceiling (3 * 3 = 9).
    let mut sup = assisted_v2();
    let mut slot = 1usize;
    for target in [0x1001u32, 0x1002u32, 0x1003u32] {
        for _ in 0..3 {
            let to = world_at(100. * slot as f32, 0., 0.);
            slot += 1;
            let intent = req(&mut sup, world_at(0., 0., 0.), to, Some(target)).unwrap();
            let suffix = format!(":ref:{target:08X}");
            assert!(
                intent
                    .obstacle_id
                    .as_deref()
                    .is_some_and(|id| id.ends_with(&suffix)),
                "{:?}",
                intent.obstacle_id
            );
            assert_eq!(
                sup.verify_next_frame(to.space, to.pos, Some(100.), true, false),
                Ok(Some(intent.id))
            );
        }
        // 4th commit on the same target is refused immediately.
        assert_eq!(
            req(&mut sup, world_at(0., 0., 0.), world_at(9500., 0., 0.), Some(target)).err(),
            Some(RefusalReason::LegBudgetExhausted)
        );
    }
    // 4th distinct target on the same (step, leg, space) hits the hard outer cap of 9.
    assert_eq!(
        req(
            &mut sup,
            world_at(0., 0., 0.),
            world_at(9600., 0., 0.),
            Some(0x1004)
        )
        .err(),
        Some(RefusalReason::LegBudgetExhausted)
    );

    // Anti-ping-pong: committing from A -> B on target T refuses bouncing back within 24u of A
    // for target T, while allowing forward progress or an unrelated target.
    let mut ping = assisted_v2();
    let first = req(
        &mut ping,
        world_at(100., 0., 0.),
        world_at(200., 0., 0.),
        Some(0x2001),
    )
    .unwrap();
    ping.verify_next_frame(world_at(200., 0., 0.).space, [200., 0., 0.], Some(100.), true, false)
        .unwrap();
    assert_eq!(first.id, 1);

    // Snapshot before any other target lands at 105 so checkpoint round-trip isolates `from`/`target`.
    let saved = serde_json::to_vec(&ping.snapshot_budgets()).unwrap();

    assert_eq!(
        req(
            &mut ping,
            world_at(200., 0., 0.),
            world_at(105., 0., 0.),
            Some(0x2001)
        )
        .err(),
        Some(RefusalReason::LegBudgetExhausted)
    );
    let other_target = req(
        &mut ping,
        world_at(200., 0., 0.),
        world_at(105., 0., 0.),
        Some(0x2002),
    )
    .unwrap();
    ping.verify_next_frame(world_at(105., 0., 0.).space, [105., 0., 0.], Some(100.), true, false)
        .unwrap();
    assert_eq!(other_target.id, 2);

    // Checkpoint round-trip preserves `from` and `target` anti-ping-pong enforcement.
    let mut restored = assisted_v2();
    restored.restore_budgets(&serde_json::from_slice(&saved).unwrap());
    assert_eq!(
        req(
            &mut restored,
            world_at(200., 0., 0.),
            world_at(105., 0., 0.),
            Some(0x2001)
        )
        .err(),
        Some(RefusalReason::LegBudgetExhausted)
    );
    let forward = req(
        &mut restored,
        world_at(200., 0., 0.),
        world_at(280., 0., 0.),
        Some(0x2001),
    )
    .unwrap();
    assert_eq!(forward.id, 2);
    restored
        .verify_next_frame(world_at(280., 0., 0.).space, [280., 0., 0.], Some(100.), true, false)
        .unwrap();
    let other_restored = req(
        &mut restored,
        world_at(280., 0., 0.),
        world_at(105., 0., 0.),
        Some(0x2002),
    )
    .unwrap();
    assert_eq!(other_restored.id, 3);

    // Legacy checkpoint entries lacking `from`/`target` deserialize cleanly and enforce the
    // 3-commit cap across both untargeted and targeted queries.
    let mut ckpt_json = serde_json::to_value(assisted_v2().snapshot_budgets()).unwrap();
    let sp = space_label(world_at(0., 0., 0.).space);
    ckpt_json["revision_two"] = json!([
        1,
        [
            {"step": 0, "leg": 0, "space": sp, "pos": [10.0f32.to_bits(), 0, 0]},
            {"step": 0, "leg": 0, "space": sp, "pos": [60.0f32.to_bits(), 0, 0]},
            {"step": 0, "leg": 0, "space": sp, "pos": [110.0f32.to_bits(), 0, 0]}
        ]
    ]);
    let legacy_ckpt: BudgetCheckpoint = serde_json::from_value(ckpt_json).unwrap();
    let mut legacy = assisted_v2();
    legacy.restore_budgets(&legacy_ckpt);
    assert_eq!(
        req(&mut legacy, world_at(0., 0., 0.), world_at(900., 0., 0.), None).err(),
        Some(RefusalReason::LegBudgetExhausted)
    );
    assert_eq!(
        req(
            &mut legacy,
            world_at(0., 0., 0.),
            world_at(900., 0., 0.),
            Some(0x3001)
        )
        .err(),
        Some(RefusalReason::LegBudgetExhausted)
    );
}

#[test]
fn t16_raised_interior_load_door_rings_sidestep_occupied_landing_and_preserve_side_control() {
    use fnv_sim::{refs::Teleport, FormId};

    for base in [0x0007_4000u32, 0x0008_6000u32] {
        let mut forms = fnv_sim::forms::FormStore::default();
        forms.sigs.insert(FormId(base + 50), *b"DOOR");
        let here_pos = [1350., 1600., 1.];
        let door_pos = [1600., 1600., 95.];

        let run_case = |land_x: f32, door_z: f32, reciprocal: bool, block_landing_with_guard: bool, occlude_wall: bool| {
            let mut phys = rev22_interior_floor();
            let dpos = [door_pos[0], door_pos[1], door_z];
            phys.world
                .add_static_box(base, [1600., 1600., 64.], [6., 40., 64.]);
            if block_landing_with_guard {
                let _guard = phys
                    .world
                    .add_character(base + 80, Default::default(), [land_x, 1600., 1.]);
            }
            if occlude_wall {
                phys.world
                    .add_static_box(base + 81, [1588., 1600., 64.], [6., 320., 80.]);
            }
            phys.world.update_queries();

            let mut refs = fnv_sim::RefTable::default();
            let mut source = crate::test_fixtures::placed(base, base + 50, 7);
            source.pos = dpos;
            let mut peer = crate::test_fixtures::placed(base + 1, base + 50, 8);
            source.teleport = Some(Teleport {
                door: peer.id,
                pos: peer.pos,
                rot: [0.; 3],
                no_alarm: false,
            });
            peer.teleport = reciprocal.then_some(Teleport {
                door: source.id,
                pos: [land_x, 1600., 1.],
                rot: [0.; 3],
                no_alarm: false,
            });
            refs.refs.insert(source.id, source);
            refs.refs.insert(peer.id, peer);
            let world = fnv_sim::World::new(&forms, &refs, Default::default());

            let here = Place {
                space: Space::Interior(7),
                pos: here_pos,
            };
            let goal = rev2::Boundary {
                at: Place {
                    space: Space::Interior(7),
                    pos: dpos,
                },
                target: Some(FormId(base)),
                door: true,
                trigger: false,
                route_length: 0.,
                tail: None,
            };
            let mut pilot = assisted_v2();
            pilot.rev2_frame(0.1, 0.1, true);
            pilot.destination_in_world(
                0,
                0,
                Reason::Hard,
                "raised_interior_door",
                here,
                goal,
                &mut phys,
                Some(&fnv_nav::PathGrids::default()),
                &Default::default(),
                Some(&world),
            )
        };

        // Positive control: raised interior load door whose single reciprocal landing is
        // occupied by a guard still resolves an unobstructed near-side floor stance.
        let ok = run_case(1528., 95., true, true, false);
        let rev2::Decision::Place(p) = ok else {
            panic!("base={base:#x}: {ok:?}");
        };
        assert!(p.at.pos[2] < 5., "{:?}", p.at.pos);
        assert!(rev2::near_side(here_pos, door_pos, p.at.pos), "{:?}", p.at.pos);
        assert!(
            (p.at.pos[0] - 1528.).hypot(p.at.pos[1] - 1600.) >= 40.,
            "must sidestep occupied guard landing: {:?}",
            p.at.pos
        );

        // Negative controls: far-side landing, one-way door, rise > 2 * body.height, solid wall.
        assert!(matches!(
            run_case(1672., 95., true, false, false),
            rev2::Decision::Refuse(_)
        ));
        assert!(matches!(
            run_case(1528., 95., false, false, false),
            rev2::Decision::Refuse(_)
        ));
        assert!(matches!(
            run_case(1528., 315., true, false, false),
            rev2::Decision::Refuse(_)
        ));
        assert!(matches!(
            run_case(1528., 95., true, false, true),
            rev2::Decision::Refuse(_)
        ));
    }
}

#[test]
fn t16_logical_actor_occupancy_skips_occupied_ring_and_picks_adjacent_stance() {
    use fnv_sim::FormId;

    for target_raw in [0x0007_4100u32, 0x0008_6100u32] {
        let mut phys = rev22_floor();
        phys.world.update_queries();
        let here = Place {
            space: Space::World(7),
            pos: [1300., 1600., 1.],
        };
        let goal = rev2::Boundary {
            at: Place {
                space: Space::World(7),
                pos: [1600., 1600., 1.],
            },
            target: Some(FormId(target_raw)),
            door: false,
            trigger: false,
            route_length: 16000.,
            tail: None,
        };
        let body = nvf_play::player::safe::params(&phys);
        let min_clear = body.radius * 2.;

        // Unspawned target actor + bystanders occupying the direct turn=0 stances at r=56/72:
        // search skips all occupied stances and chooses an unobstructed adjacent bearing.
        let actors = [
            [1600., 1600., 1.],
            [1544., 1600., 1.],
            [1528., 1600., 1.],
        ];
        let mut pilot = assisted_v2();
        pilot.rev2_frame(0.1, 0.1, true);
        let decision = pilot.destination_with_actors(
            0,
            0,
            Reason::Hard,
            "unspawned_npc",
            here,
            goal,
            &mut phys,
            None,
            &Default::default(),
            None,
            &actors,
        );
        let rev2::Decision::Place(p) = decision else {
            panic!("target={target_raw:#x}: {decision:?}");
        };
        for actor in actors {
            let d = (p.at.pos[0] - actor[0]).hypot(p.at.pos[1] - actor[1]);
            assert!(
                d >= min_clear,
                "placed too close to logical actor {actor:?}: dist={d} < {min_clear} at {:?}",
                p.at.pos
            );
        }

        // Negative control: small floor completely packed with logical actors refuses with occupied=.
        let mut tight = calibration_world();
        tight
            .world
            .add_static_box(33, [1544., 1600., -10.], [16., 16., 10.]);
        tight.world.update_queries();
        let mut cramped_pilot = assisted_v2();
        cramped_pilot.rev2_frame(0.1, 0.1, true);
        let refused = cramped_pilot.destination_with_actors(
            0,
            0,
            Reason::Hard,
            "packed_actors",
            here,
            goal,
            &mut tight,
            None,
            &Default::default(),
            None,
            &[[1544., 1600., 1.]],
        );
        let rev2::Decision::Refuse(detail) = refused else {
            panic!("expected refusal on packed platform: {refused:?}");
        };
        assert!(detail.contains("occupied="), "{detail}");
        assert!(!detail.contains("occupied=0 "), "{detail}");
    }
}

#[test]
fn t16_reason_aim_on_door_finds_lateral_stance_around_bystander_and_refuses_wall() {
    use fnv_sim::FormId;

    let door_id = FormId(0x0007_4200);
    let bystander_id = 0x0007_4201u32;
    let here = Place {
        space: Space::Interior(7),
        pos: [1460., 1600., 1.],
    };
    let goal = rev2::Boundary {
        at: Place {
            space: Space::Interior(7),
            pos: [1600., 1600., 95.],
        },
        target: Some(door_id),
        door: true,
        trigger: false,
        route_length: 0.,
        tail: None,
    };

    // Bystander stands directly between player and door.
    let mut phys = rev22_interior_floor();
    phys.world.set_standalone_hit_volumes(true);
    phys.world
        .add_static_box(door_id.0, [1600., 1600., 64.], [6., 44., 64.]);
    phys.world.set_actor_volume(
        bystander_id,
        fnv_phys::HitVolume {
            feet: [1530., 1600., 1.],
            radius: 18.,
            height: 128.,
            dead: false,
        },
    );
    phys.world.update_queries();

    let mut pilot = assisted_v2();
    pilot.rev2_frame(0.1, 0.1, true);
    let ok = pilot.destination_with_actors(
        0,
        0,
        Reason::Aim,
        "bystander_blocked_door",
        here,
        goal,
        &mut phys,
        Some(&fnv_nav::PathGrids::default()),
        &Default::default(),
        None,
        &[[1530., 1600., 1.]],
    );
    let rev2::Decision::Place(p) = ok else {
        panic!("expected lateral aim stance around bystander: {ok:?}");
    };
    assert!((p.at.pos[1] - 1600.).abs() >= 16., "must step laterally: {:?}", p.at.pos);
    assert!(p.at.pos[0] < 1600., "must stay on near side: {:?}", p.at.pos);

    // Negative control: solid wall spanning across the entire near side refuses Reason::Aim.
    let mut walled = rev22_interior_floor();
    walled
        .world
        .add_static_box(door_id.0, [1600., 1600., 64.], [6., 44., 64.]);
    walled
        .world
        .add_static_box(0x0007_4202, [1588., 1600., 64.], [6., 320., 80.]);
    walled.world.update_queries();
    let mut walled_pilot = assisted_v2();
    walled_pilot.rev2_frame(0.1, 0.1, true);
    assert!(matches!(
        walled_pilot.destination_with_actors(
            0,
            0,
            Reason::Aim,
            "walled_door",
            here,
            goal,
            &mut walled,
            Some(&fnv_nav::PathGrids::default()),
            &Default::default(),
            None,
            &[],
        ),
        rev2::Decision::Refuse(_)
    ));
}

#[test]
fn t16_submerged_interior_load_door_admits_safe_water_and_refuses_non_load_or_far_side() {
    use fnv_sim::{refs::Teleport, FormId};

    for base in [0x0007_4300u32, 0x0008_6300u32] {
        let mut forms = fnv_sim::forms::FormStore::default();
        forms.sigs.insert(FormId(base + 50), *b"DOOR");
        let here = Place {
            space: Space::Interior(7),
            pos: [1300., 1600., 1.],
        };
        let door_pos = [1600., 1600., 60.];

        let run_submerged = |is_door: bool, has_teleport: bool, land_x: f32| {
            let mut phys = rev22_interior_floor();
            phys.world
                .add_static_box(base, [1600., 1600., 60.], [6., 40., 60.]);
            phys.world
                .set_water(fnv_phys::WaterArea::Interior, Some(200.));
            phys.world.update_queries();

            let mut refs = fnv_sim::RefTable::default();
            let mut source = crate::test_fixtures::placed(base, base + 50, 7);
            source.pos = door_pos;
            if has_teleport {
                let mut peer = crate::test_fixtures::placed(base + 1, base + 50, 8);
                source.teleport = Some(Teleport {
                    door: peer.id,
                    pos: peer.pos,
                    rot: [0.; 3],
                    no_alarm: false,
                });
                peer.teleport = Some(Teleport {
                    door: source.id,
                    pos: [land_x, 1600., 1.],
                    rot: [0.; 3],
                    no_alarm: false,
                });
                refs.refs.insert(peer.id, peer);
            }
            refs.refs.insert(source.id, source);
            let world = fnv_sim::World::new(&forms, &refs, Default::default());

            let goal = rev2::Boundary {
                at: Place {
                    space: Space::Interior(7),
                    pos: door_pos,
                },
                target: is_door.then_some(FormId(base)),
                door: is_door,
                trigger: false,
                route_length: 0.,
                tail: None,
            };
            let mut pilot = assisted_v2();
            pilot.rev2_frame(0.1, 0.1, true);
            pilot.destination_in_world(
                0,
                0,
                Reason::Hard,
                "submerged_door",
                here,
                goal,
                &mut phys,
                Some(&fnv_nav::PathGrids::default()),
                &Default::default(),
                Some(&world),
            )
        };

        // Positive control: submerged interior load door in safe water resolves solid near-side footing.
        let ok = run_submerged(true, true, 1528.);
        let rev2::Decision::Place(p) = ok else {
            panic!("base={base:#x}: {ok:?}");
        };
        assert!(p.at.pos[2] < 5., "{:?}", p.at.pos);
        assert!(rev2::near_side(here.pos, door_pos, p.at.pos), "{:?}", p.at.pos);

        // Negative controls: submerged non-door coordinate, non-load hinged door, and far-side landing all refuse.
        assert!(matches!(
            run_submerged(false, false, 1528.),
            rev2::Decision::Refuse(_)
        ));
        assert!(matches!(
            run_submerged(true, false, 1528.),
            rev2::Decision::Refuse(_)
        ));
        assert!(matches!(
            run_submerged(true, true, 1672.),
            rev2::Decision::Refuse(_)
        ));
    }
}
