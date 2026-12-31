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
