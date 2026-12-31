use super::*;
use fnv_game::runner::Action;
use fnv_nav::{graph::DoorEdge, Follower, Leg, Path, Steer};
use nvf_play::control::Crosshair;

fn leg(space: Space, id: u32) -> Leg {
    Leg {
        space,
        points: vec![[0.; 3], [100., 0., 16.]],
        door: Some(DoorEdge {
            door: id,
            to_door: id + 10,
            to: 0,
            arrival: [0.; 3],
            arrival_heading: 0.,
            door_at: Some([180., 0., 90.]),
        }),
        corridor: vec![],
        door_stops: vec![],
        hops: vec![],
    }
}

#[test]
fn phase3a_v8_threshold_walks_to_verified_stance() {
    let mut f = Follower::new(Path {
        legs: vec![leg(Space::World(1), 7)],
        length: 100.,
        expanded: 0,
        start_snap: 0.,
        goal_snap: 0.,
    });
    let feet = [53., 0., 0.];
    let mut phys = nvf_play::phys::PhysState::default();
    phys.world = nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(default()));
    let pivot = [180., 0., 90.];
    let radius = f.door_radius;
    supervised::approach_threshold(&mut f, &mut phys, [0.; 3], Some((7, pivot)));
    assert_eq!(f.door_radius, radius, "distant");
    supervised::approach_threshold(&mut f, &mut phys, feet, None);
    assert_eq!(f.door_radius, radius, "ordinary door");
    supervised::approach_threshold(&mut f, &mut phys, feet, Some((7, pivot)));
    assert!(matches!(f.steer(feet), Steer::Walk { .. }));
    assert!(matches!(f.steer([99., 0., 16.]), Steer::Door(_)));
    assert!(!crate::navmesh::first_hit_door(
        &mut phys,
        feet,
        pivot,
        FormId(7)
    ));
}

#[test]
fn phase3a_v8_short_prefix_probes_before_request() {
    let feet = [0.; 3];
    let pts = [feet, [140., 0., 0.]];
    let (point, _) =
        corridor_short_step_candidate(feet, &pts, 1, 0, 200., 96., 64., Some([320., 0., 0.]))
            .unwrap();
    let clear = |p: [f32; 3]| p[0] < 80.;
    let from = Place {
        space: Space::World(1),
        pos: feet,
    };
    let to = Place { pos: point, ..from };
    let (short, ok) = supervised::preflight(from, to, |p| clear(p.pos), |ok| !ok);
    assert!(ok && short.pos[0] > 24. && short.pos[0] < 80.);
    assert_eq!(
        supervised::preflight(from, to, |_| false, |ok| !ok),
        (to, false)
    );
    let mut probes = 0;
    let stale = supervised::preflight(
        from,
        to,
        |_| {
            probes += 1;
            false
        },
        |_| false,
    );
    assert_eq!((probes, stale), (1, (to, false)));
    assert!(corridor_short_step_candidate(
        feet,
        &[feet, [80., 0., 300.]],
        1,
        0,
        200.,
        96.,
        64.,
        Some([320., 0., 0.])
    )
    .is_none());
    assert!(
        corridor_short_step_candidate(feet, &pts, 1, 0, 200., 96., 64., Some([90., 0., 0.]))
            .is_none()
    );
}

#[test]
fn phase3a_v8_choose_journal_ownership() {
    let choose = [Action::Choose {
        topic: None,
        prompt: None,
        index: Some(0),
        max_frames: 60,
        label: None,
    }];
    let modal = ModalBoxState {
        message_open: true,
        box_waiting: true,
        single_notice: true,
        dialogue_open: true,
        is_oblivion: true,
        supervised_journal: true,
        ..default()
    };
    assert!(box_auto_dismissible(&choose, modal, false));
    assert!(!box_auto_dismissible(&choose, modal, true));
    for blocked in [
        ModalBoxState {
            supervised_journal: false,
            ..modal
        },
        ModalBoxState {
            single_notice: false,
            ..modal
        },
        ModalBoxState {
            overlay_active: true,
            ..modal
        },
        ModalBoxState {
            is_oblivion: false,
            ..modal
        },
    ] {
        assert!(!box_auto_dismissible(&choose, blocked, false));
    }
}

#[test]
fn phase3a_v8_locked_activation_retains_ownership() {
    let actions = [
        Action::WaitFrames { frames: 12 },
        Action::MovePlayer {
            to: "destination".into(),
        },
    ];
    let mut progress = MenuProgress::Ready;
    assert!(!progress.reserve_transit_lock(FormId(7), &[Action::PickLock { max_attempts: None }]));
    assert!(progress.reserve_transit_lock(FormId(7), &actions));
    assert!(progress.owns_transit_activation());
    assert!(input::same_transit_lock(FormId(7), None, (FormId(7), 2)));
    assert!(!input::same_transit_lock(
        FormId(7),
        Some(2),
        (FormId(7), 3)
    ));
    assert!(!input::same_transit_lock(
        FormId(7),
        Some(2),
        (FormId(8), 2)
    ));
    assert!(!progress.reserve_transit_lock(FormId(8), &actions));
}

#[test]
fn phase3a_v8_bypass_does_not_reselect_a_returned_source() {
    let mut queue = PlannedPortalQueue {
        bypass_active: true,
        ..default()
    };
    let home = Space::World(1);
    let room = Space::Interior(2);
    let mut params = fnv_nav::PathParams::default();
    for (from_space, to_space, id) in [(home, room, 7), (room, home, 23)]
        .into_iter()
        .cycle()
        .take(4)
    {
        let door = leg(from_space, id).door.unwrap();
        queue.remaining.push_back(PlannedPortalStep {
            from_space,
            to_space,
            door,
        });
        queue.on_crossed(Some(id), to_space).unwrap();
        if queue.bypass_transitions() < 4 {
            queue.exclude_returned_sources(home, &mut params);
            assert!(params.refused_doors.is_empty(), "outbound only");
        }
    }
    queue.exclude_returned_sources(room, &mut params);
    assert!(params.refused_doors.is_empty());
    queue.exclude_returned_sources(home, &mut params);
    assert_eq!(params.refused_doors, [7]);
    assert_eq!(queue.bypass_transitions(), 4);
    queue.reset_bypass();
    let mut fresh = fnv_nav::PathParams::default();
    queue.exclude_returned_sources(home, &mut fresh);
    assert!(fresh.refused_doors.is_empty());
}

#[test]
fn phase3a_v8_aim_issues_camera_direction() {
    let eye = [0.; 3];
    let look = [1., 0., 0.];
    let cross = Crosshair::placed([0., -20., 0.], 0., 0., eye);
    let issued = supervised::issue_direction(eye, look, Some(&cross));
    assert_eq!(supervised::issue_direction(eye, look, None), look);
    use nvf_play::activate::aim::{Observation, PickWindow};
    let mut window = PickWindow::default();
    window.issue(1, issued);
    assert_eq!(
        window.poll(0., None, eye, look, Some(&cross)),
        Observation::Pending
    );
    window.issue(2, issued);
    assert_eq!(
        window.poll(2., None, eye, look, Some(&cross)),
        Observation::Expired
    );
    assert_eq!(issued, Crosshair::ray(Some(&cross), eye, look).1);
}

#[test]
fn phase3a_v8_protected_witness_never_shortens() {
    let mut witness = supervised::SegmentWitness {
        geometry_loaded: true,
        geometry_revision_matches: true,
        sweep_and_landing_safe: false,
        crosses_door_or_portal: false,
        crosses_protected_boundary: false,
        crosses_final_interaction_stance: false,
        dangerous_water_or_hazard: false,
        landing: Place {
            space: Space::Interior(2),
            pos: [0.; 3],
        },
    };
    assert!(witness.probe_shorter());
    for i in 0..7 {
        witness.geometry_loaded = i != 0;
        witness.geometry_revision_matches = i != 1;
        witness.sweep_and_landing_safe = i == 2;
        witness.crosses_door_or_portal = i == 3;
        witness.crosses_protected_boundary = i == 4;
        witness.crosses_final_interaction_stance = i == 5;
        witness.dangerous_water_or_hazard = i == 6;
        assert!(!witness.probe_shorter());
    }
}
