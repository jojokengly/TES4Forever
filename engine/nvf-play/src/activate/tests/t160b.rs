use super::*;
use aim::{AimMiss, PickView};
use bevy::diagnostic::FrameCount;

fn observed(app: &mut App, frame: u32, id: u32) -> Result<(), AimMiss> {
    let player = app.world().resource::<Player>();
    let (eye, look) = (player.eye(), player.look_dir());
    let picked = app.world().resource::<Target>().0.clone();
    let view = app.world().resource::<PickView>().previous(frame);
    PickView::check(
        view,
        &mut app.world_mut().resource_mut::<PhysState>(),
        picked.as_ref(),
        id,
        eye,
        look,
        None,
    )
}

#[test]
fn t160b_modal_no_publication_is_not_an_empty_ray() {
    for id in [NPC_REF, LEVER_REF] {
        let mut app = scene(&[(id, 139.)]);
        app.init_resource::<PickView>()
            .init_resource::<FrameCount>();
        // No Activation while a menu is held, including the answer update.
        for frame in 100..=241 {
            assert!(matches!(
                observed(&mut app, frame, id),
                Err(AimMiss::StaleView)
            ));
        }
        app.world_mut().resource_mut::<FrameCount>().0 = 242;
        app.update();
        assert_eq!(target(&app), Some((id, Source::Collision)));
        observed(&mut app, 243, id).unwrap();
        assert!(matches!(
            observed(&mut app, 244, id),
            Err(AimMiss::StaleView)
        ));
    }
}

#[test]
fn t160b_empty_ray_belongs_to_the_view_that_issued_it() {
    let mut app = scene(&[(LEVER_REF, 190.)]);
    app.init_resource::<PickView>()
        .init_resource::<FrameCount>();
    app.update();
    assert!(matches!(
        observed(&mut app, 1, LEVER_REF),
        Err(AimMiss::None)
    ));
    app.world_mut().resource_mut::<Player>().heading = 0.;
    assert!(matches!(
        observed(&mut app, 1, LEVER_REF),
        Err(AimMiss::StaleView)
    ));
}

#[test]
fn t160b_first_hit_range_and_wrong_angle() {
    for geometry in [
        vec![],
        vec![(LEVER_REF, 180.)],
        vec![(CHEST_REF, 40.), (LEVER_REF, 120.)],
    ] {
        let mut app = scene(&geometry);
        app.init_resource::<PickView>()
            .init_resource::<FrameCount>();
        app.update();
        assert!(observed(&mut app, 1, LEVER_REF).is_err());
    }
    let mut app = scene(&[(LEVER_REF, 120.)]);
    app.init_resource::<PickView>()
        .init_resource::<FrameCount>();
    app.world_mut().resource_mut::<Player>().heading = 0.;
    app.update();
    assert!(matches!(
        observed(&mut app, 1, LEVER_REF),
        Err(AimMiss::None)
    ));
}

// The same current step can be reached after another action finishes in Input.
// A requested NextState has no effect on admission until the state changes.
#[test]
fn t160b_admission_follows_current_state_and_current_step() {
    use crate::PlayState::*;
    use aim::picker_held;
    use fnv_game::runner::Action as Step;
    for step in [
        Step::Talk {
            actor: "人物".into(),
            topic: None,
            label: Some("bonjour".into()),
        },
        Step::PlayerActivate {
            target: "0x040000aa".into(),
            actor: None,
            label: None,
        },
    ] {
        for _ in 0..150 {
            assert!(picker_held(true, Menu, &step, 0));
        }
        assert!(picker_held(true, Dialogue, &step, 0));
        assert!(!picker_held(true, Playing, &step, 0));
        assert!(!picker_held(false, Menu, &step, 0));
    }
    let talk = Step::Talk {
        actor: "x".into(),
        topic: None,
        label: None,
    };
    assert!(!picker_held(true, Dialogue, &talk, 2));
    assert!(!picker_held(
        true,
        Menu,
        &Step::DismissMessageBoxes {
            max: 1,
            wait_frames: 1,
            label: None
        },
        0
    ));
}

#[test]
fn t160b_resume_requires_issued_ray_and_never_reuses_old_publication() {
    use aim::{Observation, PickWindow};
    for (id, label, dir) in [
        (101, "Viaje", [1., 0., 0.]),
        (0x04000311, "旅", [0., 1., 0.]),
    ] {
        let mut app = scene(&[]);
        let mut ph = app.world_mut().resource_mut::<PhysState>();
        let eye = [40., 56., 120.];
        let hit = Targeted {
            form_id: id,
            name: label.into(),
            action: Action::Talk,
            distance: 129.,
            source: Source::Collision,
            crime: false,
            empty: false,
            through: None,
        };
        let mut window = PickWindow::default();
        let old = PickView::capture(9, Some(&hit), eye, dir, None);
        assert_eq!(
            window.poll(0., Some(old), eye, dir, None),
            Observation::Pending
        );
        window.issue(10, dir);
        assert_eq!(
            window.poll(0.1, Some(old), eye, dir, None),
            Observation::Pending
        );
        let wrong = PickView::capture(10, None, eye, [0., 0., 1.], None);
        assert_eq!(
            window.poll(0.2, Some(wrong), eye, dir, None),
            Observation::Pending
        );
        assert_eq!(window.poll(4., None, eye, dir, None), Observation::Expired);
        // Cold start or interruption discards the issuance even if the frame number repeats.
        let mut resumed = PickWindow::default();
        let fresh = PickView::capture(10, Some(&hit), eye, dir, None);
        assert_eq!(
            resumed.poll(5., Some(fresh), eye, dir, None),
            Observation::Pending
        );
        resumed.issue(10, dir);
        assert_eq!(
            resumed.poll(5.01, Some(fresh), eye, dir, None),
            Observation::Ready
        );
        PickView::check(Some(fresh), &mut ph, Some(&hit), id, eye, dir, None).unwrap();
        resumed.issue(11, dir);
        let empty = PickView::capture(11, None, eye, dir, None);
        assert_eq!(
            resumed.poll(5.02, Some(empty), eye, dir, None),
            Observation::Ready
        );
        assert!(matches!(
            PickView::check(Some(empty), &mut ph, None, id, eye, dir, None),
            Err(AimMiss::None)
        ));
    }
}

#[test]
fn t160b_resume_one_live_activation_after_queued_answer() {
    use crate::PlayState;
    use aim::{Observation, PickWindow};
    let mut app = scene(&[(CHEST_REF, 139.)]);
    app.init_resource::<PickView>()
        .init_resource::<FrameCount>();
    let step = fnv_game::runner::Action::PlayerActivate {
        target: CHEST_REF.to_string(),
        actor: None,
        label: None,
    };
    let mut window = PickWindow::default();
    let player = app.world().resource::<Player>();
    let (eye, dir) = (player.eye(), player.look_dir());
    for _ in 0..160 {
        assert!(aim::picker_held(true, PlayState::Menu, &step, 0));
    }
    assert!(drain::<OpenContainer>(&mut app).is_empty());
    assert_eq!(window.poll(3., None, eye, dir, None), Observation::Pending);
    window.issue(161, dir);
    app.world_mut().resource_mut::<FrameCount>().0 = 161;
    app.update();
    let view = app.world().resource::<PickView>().previous(162);
    assert_eq!(window.poll(3.02, view, eye, dir, None), Observation::Ready);
    observed(&mut app, 162, CHEST_REF).unwrap();
    press_e(&mut app);
    assert_eq!(drain::<OpenContainer>(&mut app).len(), 1);
    app.update();
    assert!(drain::<OpenContainer>(&mut app).is_empty());
}

#[test]
fn t160b_changed_scene_invalidates_an_old_hit() {
    // The same target was visible before the interruption. The live world
    // wins over the saved Target resource, even before the next picker runs.
    let mut app = scene(&[(CHEST_REF, 120.)]);
    app.init_resource::<PickView>()
        .init_resource::<FrameCount>();
    app.update();
    observed(&mut app, 1, CHEST_REF).unwrap();
    let mut ph = app.world_mut().resource_mut::<PhysState>();
    ph.world
        .add_static_box(0x999, [55., 0., 100.], [10., 40., 40.]);
    ph.world.update_queries();
    assert!(matches!(
        observed(&mut app, 1, CHEST_REF),
        Err(AimMiss::MatchingBlocked)
    ));
    app.world_mut().resource_mut::<FrameCount>().0 = 200;
    app.update();
    assert!(observed(&mut app, 201, CHEST_REF).is_err());
    assert!(drain::<OpenContainer>(&mut app).is_empty());

    let mut app = scene(&[(LEVER_REF, 120.)]);
    app.init_resource::<PickView>()
        .init_resource::<FrameCount>();
    app.update();
    observed(&mut app, 1, LEVER_REF).unwrap();
    let mut sim = app.world_mut().resource_mut::<SimState>();
    sim.world.set_enabled(FormId(LEVER_REF), false).unwrap();
    assert!(!sim.present(LEVER_REF));
    assert!(matches!(
        observed(&mut app, 2, LEVER_REF),
        Err(AimMiss::StaleView)
    ));
}
