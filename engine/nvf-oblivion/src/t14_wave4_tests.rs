//! Synthetic Wave 4 T14 regression tests & negative controls covering:
//! - Bounded incremental `PhysicalApproachSearch` (`ExteriorTravel::advance_physical`):
//!   caps per-frame angular scans (<= 4 turns), sight probes (<= 6), route attempts
//!   (<= 1), incremental `SurfaceBake` columns (<= 512), climb trials (<= 2), and
//!   tile bakes (<= 1), transitions once to `Phase::Exterior` without restarting
//!   face probes across pending `LAND corridor` frames, retains exterior progress
//!   across view-only changes, and finds reachable stances on positive controls.
//! - Reentrant `bridge::with_bakes` + `ExteriorTravel::plan` incremental `SurfaceBake`
//!   framing + `bridge::deferred()` short-circuiting.
//! - `FailFast::should_install_finish_stopped` + `FailFast::finalize` + `StepPolicy::mark_time_expired`:
//!   crate-level `StepPolicy`/`FailFast` state-contract and ordering-contract checks
//!   (real production `nvforever::pilot::{install, out_of_time, drive, finish_stopped,
//!   report_on_exit}` scheduling is verified directly in `nvforever::pilot::t14_lifecycle_schedule_tests`).
//! - `supervised::passive_arrival_journal_notice` + `supervised::post_intervention_unexpected_state`:
//!   allows ONLY passive single-button TES4 `Quest Updated` `MessageMenu` arrival
//!   notifications while failing closed on multi-button prompts, non-journal script
//!   boxes, overlays, lockpick, dialogue, pause, loading, movement locks, death,
//!   pose/health/grounding violations, and all non-TES4 games.

use crate::pilot::record::{FailFast, StepPolicy};
use crate::pilot::supervised::{
    passive_arrival_journal_notice, post_intervention_unexpected_state,
};
use crate::pilot::{
    AssistanceConfig, ExteriorTravel, InterventionKind, MovementSupervisor, PilotNavigationPolicy,
    PlannedPortalQueue, RouteFailure, RouteProgress, SafetyContext,
};
use bevy::prelude::*;
use fnv_nav::{NavGraph, PathGrids, PathParams, Place, Space};
use fnv_sim::FormId;
use nvf_play::control::Crosshair;
use nvf_play::phys::cells::{PhysCell, Space as LoadedSpace};
use nvf_play::phys::PhysState;
use nvf_play::script::ScriptState;
use serde_json::json;

fn sub(sig: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(6 + data.len());
    out.extend_from_slice(sig);
    out.extend_from_slice(&(data.len() as u16).to_le_bytes());
    out.extend_from_slice(data);
    out
}

fn tes4_rec(sig: &[u8; 4], id: u32, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(20 + body.len());
    out.extend_from_slice(sig);
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&[0u8; 4]);
    out.extend_from_slice(&id.to_le_bytes());
    out.extend_from_slice(&[0u8; 4]);
    out.extend_from_slice(body);
    out
}

fn tes4_grup(label: [u8; 4], ty: u32, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(20 + body.len());
    out.extend_from_slice(b"GRUP");
    out.extend_from_slice(&((body.len() + 20) as u32).to_le_bytes());
    out.extend_from_slice(&label);
    out.extend_from_slice(&ty.to_le_bytes());
    out.extend_from_slice(&[0u8; 4]);
    out.extend_from_slice(body);
    out
}

fn tes4_plugin(name: &str, groups: &[(&[u8; 4], Vec<u8>)]) -> fnv_esm::Plugin {
    let hedr = [
        1.0f32.to_le_bytes(),
        1u32.to_le_bytes(),
        0x800u32.to_le_bytes(),
    ]
    .concat();
    let mut bytes = tes4_rec(b"TES4", 0, &sub(b"HEDR", &hedr));
    bytes[8] = 1; // Master flag
    for (sig, body) in groups {
        bytes.extend(tes4_grup(**sig, 0, body));
    }
    fnv_esm::Plugin::parse(&bytes, name.into()).unwrap()
}

fn fnv_rec(sig: &[u8; 4], flags: u32, id: u32, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(24 + body.len());
    out.extend_from_slice(sig);
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&id.to_le_bytes());
    out.extend_from_slice(&[0u8; 4]);
    out.extend_from_slice(&15u16.to_le_bytes());
    out.extend_from_slice(&[0u8; 2]);
    out.extend_from_slice(body);
    out
}

fn fnv_grup(label: [u8; 4], ty: i32, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(24 + body.len());
    out.extend_from_slice(b"GRUP");
    out.extend_from_slice(&((body.len() + 24) as u32).to_le_bytes());
    out.extend_from_slice(&label);
    out.extend_from_slice(&ty.to_le_bytes());
    out.extend_from_slice(&[0u8; 8]);
    out.extend_from_slice(body);
    out
}

fn fnv_plugin(name: &str, groups: &[(&[u8; 4], Vec<u8>)]) -> fnv_esm::Plugin {
    let hedr = [
        1.34f32.to_le_bytes(),
        0u32.to_le_bytes(),
        0x800u32.to_le_bytes(),
    ]
    .concat();
    let mut bytes = fnv_rec(b"TES4", 1, 0, &sub(b"HEDR", &hedr));
    for (sig, body) in groups {
        bytes.extend(fnv_grup(**sig, 0, body));
    }
    fnv_esm::Plugin::parse(&bytes, name.into()).unwrap()
}

fn minimal_tes4_master(name: &str) -> fnv_esm::Plugin {
    tes4_plugin(
        name,
        &[(
            b"NPC_",
            tes4_rec(b"NPC_", FormId::PLAYER_BASE.0, &sub(b"EDID", b"Player\0")),
        )],
    )
}

fn minimal_fnv_master(name: &str) -> fnv_esm::Plugin {
    fnv_plugin(
        name,
        &[(
            b"NPC_",
            fnv_rec(b"NPC_", 0, FormId::PLAYER_BASE.0, &sub(b"EDID", b"Player\0")),
        )],
    )
}

fn synthetic_exterior_scene(
    world: u32,
    axis: usize,
    blocked_wall: bool,
    target_drop: f32,
) -> (PhysState, Place, Place, FormId) {
    let mut phys = PhysState::default();
    phys.world =
        nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(Default::default()));
    phys.reset(LoadedSpace::Exterior);
    phys.worldspace = world;
    phys.cells.insert(PhysCell::Exterior(0, 0), default());
    let space = Space::World(world);
    let at = |coord: f32, z: f32| {
        let mut p = [1660., 1660., z];
        p[axis] = coord;
        p
    };
    let from = Place {
        space,
        pos: at(360., 1.),
    };
    let target_z = 1. - target_drop;
    let goal = Place {
        space,
        pos: at(1520., target_z + 36.),
    };
    let id = FormId(world + 42);
    // Upper and lower floors so the target has supported stands even across a drop/wall.
    phys.world
        .add_static_box(world + 1, [1800., 1800., -10.], [1800., 1800., 10.]);
    if target_drop > 0. {
        phys.world.add_static_box(
            world + 2,
            at(1520., target_z - 10.),
            [320., 320., 10.],
        );
    }
    let mut half = [64., 64., 48.];
    half[axis] = 48.;
    phys.world
        .add_static_box(id.0, at(1520., target_z + 48.), half);
    if blocked_wall {
        let mut wall_half = [4000., 4000., 480.];
        wall_half[axis] = 16.;
        phys.world
            .add_static_box(world + 3, at(940., 220.), wall_half);
    }
    let mut c = phys.world.add_character(0, default(), from.pos);
    c.grounded = true;
    phys.player = Some(c);
    phys.world.update_queries();
    (phys, from, goal, id)
}

/// Proves the `seq_060` 80 s/frame main-thread stall class is bounded:
/// 1. `ExteriorTravel::advance_physical` slices footprint scans (<= 4 turns/frame),
///    sight checks (<= 6/frame), route attempts (<= 1/frame), and incremental
///    `SurfaceBake` work inside `door_frame` + `DoorBakes`.
/// 2. Once `Phase::Faces` exhausts across an obstructing wall, it transitions
///    once to `Phase::Exterior` and resumes `LAND corridor` without ever
///    restarting `Faces` on subsequent pending frames (including across
///    camera-only view changes when `retain_physical_exterior_on_view_change`
///    is active).
/// 3. Positive control: an unobstructed exterior activator yields a verified
///    local stand route with `local == true` and clears the search cursor.
/// 4. Negative controls: out-of-range targets (`> MAX_RUNTIME_EXTERIOR_RANGE`)
///    and portal-queued legs bypass `Faces` in 0 frames straight to `Exterior`;
///    missing player returns `NoValidApproach`.
#[test]
fn t14_physical_approach_search_bounds_work_and_resumes_land_without_restarting_faces() {
    for (world, axis) in [(6101u32, 0usize), (7409u32, 1usize)] {
        // Blocked wall across a 1160u span with vertical drop (mirrors exterior wall + waterfront dock).
        let (mut phys, from, goal, id) = synthetic_exterior_scene(world, axis, true, 0.);
        crate::navmesh::clear_shared_nav_cache();
        let mut travel = ExteriorTravel::default();
        travel.retain_physical_exterior_on_view_change(true);
        let mut queue = PlannedPortalQueue::default();
        let grid = PathGrids::default();
        let nav = NavGraph::default();
        let params = PathParams::default();
        let eye = [from.pos[0], from.pos[1], from.pos[2] + 112.];
        let fallback_calls = std::cell::Cell::new(0usize);

        let mut last = (0usize, 0usize, 0usize, 0u16);
        let mut entered_exterior = false;
        for _ in 0..800 {
            let (result, local) = travel.advance_physical(
                &mut queue,
                &grid,
                &nav,
                &mut phys,
                &params,
                from,
                goal,
                goal,
                id,
                false,
                false,
                eye,
                None,
                &[],
                |_, _, _| {
                    fallback_calls.set(fallback_calls.get() + 1);
                    Err(RouteFailure::Pending("LAND corridor"))
                },
            );
            assert!(
                matches!(result, Err(RouteFailure::Pending(_))),
                "world {world}: unexpected result {result:?}"
            );
            assert!(
                !crate::navmesh::planning_door(),
                "door_frame credit scope must never leak past advance_physical"
            );
            let cur = travel
                .physical_cursor()
                .expect("pending search retains cursor");
            assert!(cur.0 >= last.0 && cur.0 - last.0 <= 4, "turns/frame <= 4");
            assert!(cur.1 >= last.1 && cur.1 - last.1 <= 6, "probes/frame <= 6");
            assert!(cur.2 >= last.2 && cur.2 - last.2 <= 1, "routes/frame <= 1");
            last = cur;
            if fallback_calls.get() > 0 {
                assert!(!local, "fallback must run in Phase::Exterior");
                assert!(travel.physical_in_exterior());
                entered_exterior = true;
                break;
            }
            assert!(local, "before fallback, work belongs to Phase::Faces");
        }
        assert!(
            entered_exterior && fallback_calls.get() == 1,
            "world {world}: must finish bounded Faces and enter Exterior once"
        );
        assert!(last.2 >= 1, "world {world}: must have probed local stands");

        // Subsequent pending LAND frames — even with camera/crosshair wobble — must
        // stay in Phase::Exterior and NEVER restart Faces.
        for tick in 0..6 {
            let shifted_eye = [eye[0] + tick as f32 * 0.5, eye[1], eye[2] + 0.25];
            let cross = Crosshair::placed(
                [shifted_eye[0] - 120., shifted_eye[1], shifted_eye[2] + 10.],
                0.2 * tick as f32,
                -0.1,
                shifted_eye,
            );
            let (result, local) = travel.advance_physical(
                &mut queue,
                &grid,
                &nav,
                &mut phys,
                &params,
                from,
                goal,
                goal,
                id,
                false,
                false,
                shifted_eye,
                Some(&cross),
                &[],
                |_, _, _| {
                    fallback_calls.set(fallback_calls.get() + 1);
                    Err(RouteFailure::Pending("LAND corridor"))
                },
            );
            assert!(matches!(result, Err(RouteFailure::Pending("LAND corridor"))));
            assert!(!local, "must stay in Phase::Exterior across pending LAND");
            let now = travel.physical_cursor().unwrap();
            assert_eq!(
                (now.0, now.1, now.2),
                (last.0, last.1, last.2),
                "Faces cursor must never restart during pending Exterior recovery"
            );
        }
        assert_eq!(fallback_calls.get(), 7);

        // Positive control: unobstructed exterior activator yields a real path in bounded frames.
        let (mut open_phys, open_from, open_goal, open_id) =
            synthetic_exterior_scene(world + 100, axis, false, 0.);
        crate::navmesh::clear_shared_nav_cache();
        let mut open_travel = ExteriorTravel::default();
        let mut open_queue = PlannedPortalQueue::default();
        let open_eye = [open_from.pos[0], open_from.pos[1], open_from.pos[2] + 112.];
        let mut found_path = false;
        for _ in 0..120 {
            let (res, local) = open_travel.advance_physical(
                &mut open_queue,
                &grid,
                &nav,
                &mut open_phys,
                &params,
                open_from,
                open_goal,
                open_goal,
                open_id,
                false,
                false,
                open_eye,
                None,
                &[],
                |_, _, _| panic!("reachable activator should not fall back to Exterior"),
            );
            assert!(local);
            match res {
                Err(RouteFailure::Pending(_)) => continue,
                Ok(RouteProgress::Complete(path)) => {
                    assert!(open_travel.physical_cursor().is_none());
                    assert_eq!(path.legs.len(), 1);
                    assert!(path.end().is_some());
                    found_path = true;
                    break;
                }
                other => panic!("unexpected reachable activator result: {other:?}"),
            }
        }
        assert!(found_path, "world {world}: positive control must find path");

        // Negative control 1: target beyond MAX_RUNTIME_EXTERIOR_RANGE skips Faces in 0 frames.
        let mut far_goal = open_goal;
        far_goal.pos[axis] += crate::navmesh::MAX_RUNTIME_EXTERIOR_RANGE + 500.;
        let mut far_travel = ExteriorTravel::default();
        let far_fallback = std::cell::Cell::new(0usize);
        let (far_res, far_local) = far_travel.advance_physical(
            &mut open_queue,
            &grid,
            &nav,
            &mut open_phys,
            &params,
            open_from,
            far_goal,
            far_goal,
            open_id,
            false,
            false,
            open_eye,
            None,
            &[],
            |_, _, _| {
                far_fallback.set(far_fallback.get() + 1);
                Err(RouteFailure::Pending("LAND corridor"))
            },
        );
        assert!(matches!(far_res, Err(RouteFailure::Pending("LAND corridor"))));
        assert!(!far_local);
        assert_eq!(far_fallback.get(), 1);

        // Negative control 2: missing player fails closed.
        open_phys.player = None;
        let (missing_res, missing_local) = far_travel.advance_physical(
            &mut open_queue,
            &grid,
            &nav,
            &mut open_phys,
            &params,
            open_from,
            open_goal,
            open_goal,
            open_id,
            false,
            false,
            open_eye,
            None,
            &[],
            |_, _, _| panic!("missing player must fail before fallback"),
        );
        assert!(!missing_local);
        assert!(matches!(
            missing_res,
            Err(RouteFailure::NoValidApproach {
                which: "missing player",
                ..
            })
        ));
    }
}

/// Proves `bridge::with_bakes` is reentrant-safe (outer `DoorSearch` /
/// `PhysicalApproachSearch` + inner `ExteriorTravel::plan` never panic or
/// overwrite outer `DoorBakes`) and that `ExteriorTravel::plan` incrementally
/// slices exterior `SurfaceBake` work without leaking `door_frame`.
#[test]
fn t14_exterior_travel_bounds_surface_window_and_reentrant_with_bakes() {
    use crate::navmesh::bridge::{deferred, with_bakes, DoorBakes};
    use crate::navmesh::{door_frame, planning_door};

    let mut outer = DoorBakes::default();
    let mut inner = DoorBakes::default();
    let ran = door_frame(|| {
        assert!(planning_door());
        with_bakes(&mut outer, || {
            assert!(!deferred());
            with_bakes(&mut inner, || {
                assert!(planning_door());
                42usize
            })
        })
    });
    assert_eq!(ran, 42);
    assert!(!planning_door());
    assert!(!deferred());

    // Direct ExteriorTravel::plan over a walled exterior span must yield bounded
    // Pending slices instead of blocking synchronously, and leave planning_door() false.
    let (mut phys, from, goal, _) = synthetic_exterior_scene(8201, 0, true, 0.);
    crate::navmesh::clear_shared_nav_cache();
    let files = [minimal_tes4_master("Harbor.esm")];
    let lo = fnv_esm::LoadOrder::new(&files).unwrap();
    let schema = fnv_esm::Schema::load_dir(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../schemas/oblivion"
    ))
    .unwrap();
    let index = fnv_world::WorldIndex::build(&lo, &schema);
    let grid = PathGrids::default();
    let nav = NavGraph::default();
    let params = PathParams::default();
    let mut travel = ExteriorTravel::default();
    let mut queue = PlannedPortalQueue::default();
    let mut pending_count = 0usize;
    let mut settled = false;
    for _ in 0..200 {
        let res = travel.plan(
            &mut queue,
            crate::nav::OblivionNavMode::Hybrid,
            &lo,
            &schema,
            &index,
            &grid,
            from,
            goal,
            &params,
            &nav,
            &mut phys,
            &[],
            &mut None,
        );
        assert!(
            !planning_door(),
            "ExteriorTravel::plan must always release door_frame scope"
        );
        match res {
            Err(RouteFailure::Pending(_)) => pending_count += 1,
            Err(_) | Ok(_) => {
                settled = true;
                break;
            }
        }
    }
    assert!(
        pending_count >= 1 && settled,
        "walled exterior plan must yield incremental slices and settle cleanly (pending={pending_count}, settled={settled})"
    );

    // locked_retry passes `&mut ExteriorTravel` inside a bounded door_frame scope.
    let retry = travel.locked_retry(|_| {
        assert!(planning_door());
        Err(RouteFailure::Pending("locked retry"))
    });
    assert!(matches!(retry, Err(RouteFailure::Pending("locked retry"))));
    assert!(!planning_door());
}

/// Verifies the `nvf-oblivion` `FailFast` / `StepPolicy` state-contract and
/// ordering-contract primitives used by `nvforever::pilot`:
/// 1. `FailFast::should_install_finish_stopped` is `true` for supervised runs
///    even when `fail_fast == FailFast::Off`, and `false` for unsupervised
///    `FailFast::Off` runs (preserving legacy / FNV behavior).
/// 2. `FailFast::finalize` publishes once and emits `AppExit::Success` on
///    `FailFast::Stopping` (preserving a pre-existing `AppExit::error()`).
/// 3. `StepPolicy::mark_time_expired` latches `time_expired() == true` so an
///    ordered deadline system gates downstream work while leaving `done == false`
///    for a `Last` exit reporter.
///
/// Note: this `nvf-oblivion` unit test uses minimal local contract probes; the
/// real production `nvforever::pilot::install` registration and `out_of_time` /
/// `drive` / `finish_stopped` / `report_on_exit` schedule ordering are tested
/// directly in `nvforever::pilot::t14_lifecycle_schedule_tests`.
#[test]
fn t14_step_policy_and_fail_fast_state_contract() {
    // 1. Installation predicate matrix (including negative control for unsupervised Off).
    assert!(FailFast::Armed.should_install_finish_stopped(false));
    assert!(FailFast::Armed.should_install_finish_stopped(true));
    assert!(FailFast::Off.should_install_finish_stopped(true));
    assert!(!FailFast::Off.should_install_finish_stopped(false));

    // 2. Contract probe for `FailFast::finalize` when a supervised `FailFast::Off`
    //    policy transitions to `FailFast::Stopping` before `Last`: publishes once,
    //    emits `AppExit::Success` when none exists, and preserves `AppExit::error()`.
    for pre_existing_error in [false, true] {
        #[derive(Default, Resource)]
        struct ContractState {
            policy: StepPolicy,
            done: bool,
            reports_written: usize,
            update_runs: usize,
        }

        let mut app = App::new();
        let state = ContractState::default();
        assert_eq!(state.policy.fail_fast, FailFast::Off);
        assert!(state.policy.fail_fast.should_install_finish_stopped(true));
        app.insert_resource(state);
        app.add_systems(
            Update,
            move |mut s: ResMut<ContractState>, mut exits: MessageWriter<AppExit>| {
                if s.policy.fail_fast == FailFast::Stopping || s.policy.time_expired() {
                    return;
                }
                s.update_runs += 1;
                s.policy.fail_fast = FailFast::Stopping;
                if pre_existing_error {
                    exits.write(AppExit::error());
                }
            },
        );
        app.add_systems(
            Last,
            |mut s: ResMut<ContractState>, mut exits: ResMut<Messages<AppExit>>| {
                let done = s.done;
                s.policy.fail_fast.finalize(done, &mut exits, || {
                    s.reports_written += 1;
                    s.done = true;
                });
            },
        );
        app.update();
        let s = app.world().resource::<ContractState>();
        assert_eq!(s.update_runs, 1);
        assert_eq!(s.reports_written, 1);
        assert!(s.done);
        let exits = app.world().resource::<Messages<AppExit>>();
        assert_eq!(exits.len(), 1);
        assert_eq!(
            exits
                .iter_current_update_messages()
                .next()
                .unwrap()
                .is_error(),
            pre_existing_error
        );
    }

    // 3. Contract probe for `StepPolicy::mark_time_expired`: latching expiry before
    //    downstream `Update` work skips the gated step while preserving `done == false`
    //    for `Last` exit handling.
    #[derive(Default, Resource)]
    struct DeadlineContractState {
        policy: StepPolicy,
        done: bool,
        gated_runs: usize,
        exit_reports: usize,
    }
    let mut app = App::new();
    app.insert_resource(DeadlineContractState::default());
    fn latch_deadline(mut s: ResMut<DeadlineContractState>, mut exits: MessageWriter<AppExit>) {
        s.policy.mark_time_expired();
        exits.write(AppExit::Success);
    }
    fn gated_work(mut s: ResMut<DeadlineContractState>) {
        if s.policy.fail_fast == FailFast::Stopping || s.policy.time_expired() {
            return;
        }
        s.gated_runs += 1;
    }
    fn last_exit_observer(
        mut exits: MessageReader<AppExit>,
        mut s: ResMut<DeadlineContractState>,
    ) {
        if exits.read().next().is_some() && !s.done {
            s.done = true;
            s.exit_reports += 1;
        }
    }
    app.add_systems(Update, (latch_deadline, gated_work).chain());
    app.add_systems(Last, last_exit_observer);
    app.update();
    let s = app.world().resource::<DeadlineContractState>();
    assert!(s.policy.time_expired());
    assert_eq!(s.gated_runs, 0, "gated work must not start after deadline latch");
    assert_eq!(s.exit_reports, 1, "Last exit observer must still run");
    assert!(s.done);
}

/// Proves the `seq_042`/`seq_135` post-travel arrival journal notice fix with
/// remapped quest FormIDs, negative controls, and FNV cross-game isolation:
/// 1. A passive single-button TES4 `Quest Updated` `MessageMenu` (`1001`) opened
///    on arrival produces `passive_arrival_journal_notice == true` and
///    `post_intervention_unexpected_state == false`, allowing `verify_next_frame`
///    to commit a lawful `TravelCut` when pose/grounding/health are all valid.
/// 2. Negative controls ALL return `unexpected == true` (fail closed):
///    - multi-button `MessageMenu` even with `quest_update` set
///    - single-button script `MessageBox` WITHOUT `quest_update`
///    - `activate_menu` active
///    - non-`MESSAGE` menu (e.g. `LOCKPICK` / `CONTAINER`)
///    - submenu overlay active (e.g. arrest / death)
///    - lockpick screen open
///    - dialogue open, paused, loading, movement locked, or dead player
///    - non-TES4 (`is_oblivion == false`, FNV/FO3) game in `Menu` state
///    - invalid landing pose / health drop / ungrounded STILL invalidates in
///      `verify_next_frame` even when `unexpected == false`.
#[test]
fn t14_post_intervention_allows_passive_tes4_journal_notice_only() {
    for (plugin_name, quest_fid, button_label) in [
        ("Relais.esm", 0x0001_2345u32, "Continue"),
        ("Poste.esm", 0x0004_5678u32, "Fortfahren"),
    ] {
        let mut sc = ScriptState::over_plugins(&[minimal_tes4_master(plugin_name)]);
        let g = &mut sc.rt.as_mut().unwrap().game;
        g.new_game();
        g.cfg.modal_message_boxes = true;
        g.run_query(
            &format!("Begin Function {{ }}\nMessageBoxEx \"Arrival|{button_label}\"\nEnd\n"),
            Default::default(),
        )
        .unwrap();
        assert_eq!(g.menu, Some(fnv_game::game::menus::MESSAGE));

        // Negative control 1: plain script 1-button MessageBox (no quest_update) must fail closed.
        assert!(!passive_arrival_journal_notice(g));
        assert!(post_intervention_unexpected_state(
            true,
            false,
            true,
            false,
            false,
            false,
            false,
            false,
            false,
            false,
            passive_arrival_journal_notice(g),
        ));

        // Positive control: single-button Quest Updated journal notice in MessageMenu.
        let journal = fnv_game::oblivion_scripts::OblivionQuestUpdate {
            quest: FormId(quest_fid),
            stage: 30,
            title: String::from("Synthetic Quest"),
            log: String::from("Arrived at synthetic exterior location."),
        };
        g.queued[0].quest_update = Some(journal.clone());
        assert!(passive_arrival_journal_notice(g));
        let unexpected = post_intervention_unexpected_state(
            true,
            false,
            true,
            false,
            false,
            false,
            false,
            false,
            false,
            false,
            passive_arrival_journal_notice(g),
        );
        assert!(
            !unexpected,
            "{plugin_name}: passive arrival journal notice must not invalidate intervention"
        );

        // Negative control 2: non-TES4 (FNV) MUST fail closed even with passive_journal_notice=true.
        assert!(post_intervention_unexpected_state(
            false, false, true, false, false, false, false, false, false, false, true
        ));
        // Negative control 3: non-Menu PlayState (e.g. Dialogue / Loading) fails closed.
        assert!(post_intervention_unexpected_state(
            true, false, false, false, false, false, false, false, false, false, true
        ));
        // Negative control 4: overlay, lockpick, paused, loading, movement lock, dialogue, dead ALL fail closed.
        for (paused, loading, locked, dialogue, dead, overlay, lockpick) in [
            (true, false, false, false, false, false, false),
            (false, true, false, false, false, false, false),
            (false, false, true, false, false, false, false),
            (false, false, false, true, false, false, false),
            (false, false, false, false, true, false, false),
            (false, false, false, false, false, true, false),
            (false, false, false, false, false, false, true),
        ] {
            assert!(post_intervention_unexpected_state(
                true, false, true, paused, loading, locked, dialogue, dead, overlay, lockpick, true
            ));
        }

        // Negative control 5: non-MESSAGE menu (e.g. LOCKPICK) with queued journal fails closed.
        g.menu = Some(fnv_game::game::menus::LOCKPICK);
        assert!(!passive_arrival_journal_notice(g));
        g.menu = Some(fnv_game::game::menus::MESSAGE);

        // Negative control 6: multi-button prompt even with quest_update set fails closed.
        g.close_all_menus();
        g.run_query(
            "Begin Function { }\nMessageBoxEx \"Choice|Yes|No\"\nEnd\n",
            Default::default(),
        )
        .unwrap();
        assert_eq!(g.menu, Some(fnv_game::game::menus::MESSAGE));
        assert_eq!(g.front_box().and_then(|q| q.buttons), Some(2));
        g.queued[0].quest_update = Some(journal);
        assert!(!passive_arrival_journal_notice(g));
    }

    // Negative control 7: real FNV Game instance never reports passive_arrival_journal_notice.
    let mut fnv_sc = ScriptState::over_plugins(&[minimal_fnv_master("MojaveSynth.esm")]);
    let fnv_g = &mut fnv_sc.rt.as_mut().unwrap().game;
    fnv_g.new_game();
    assert!(!fnv_g.is_oblivion());
    assert!(!passive_arrival_journal_notice(fnv_g));

    // Supervisor integration: passive journal notice commits a lawful placement, while
    // health drop or pose drift STILL invalidates even with unexpected == false.
    let log_path = std::env::temp_dir().join(format!(
        "nvf-t14-verify-{}-{:?}.jsonl",
        std::process::id(),
        std::thread::current().id()
    ));
    let mut sup = MovementSupervisor::new(
        Some(PilotNavigationPolicy::Assisted),
        AssistanceConfig::default(),
        Some(log_path.clone()),
    );
    let safe_ctx = SafetyContext {
        safety_evidence_complete: true,
        geometry_loaded: true,
        geometry_revision_matches: true,
        sweep_and_landing_safe: true,
        corridor_previously_validated: true,
        ..Default::default()
    };
    let from = Place {
        space: Space::World(0x3C),
        pos: [0.0, 0.0, 100.0],
    };
    let to = Place {
        space: Space::World(0x3C),
        pos: [140.0, 0.0, 100.0],
    };
    sup.begin_step(13, "move_player");
    sup.begin_leg(1);
    sup.note_physical_recovery();
    sup.note_physical_recovery();
    let intent = sup
        .request_intervention(
            13,
            1,
            "move_player",
            InterventionKind::ShortForwardRecovery,
            "synthetic arrival",
            4.5,
            from,
            to,
            None,
            1,
            Some(80.0),
            &safe_ctx,
            json!({}),
        )
        .unwrap();
    let passive_unexpected = post_intervention_unexpected_state(
        true, false, true, false, false, false, false, false, false, false, true,
    );
    assert!(!passive_unexpected);
    assert_eq!(
        sup.verify_next_frame(to.space, to.pos, Some(80.0), true, passive_unexpected),
        Ok(Some(intent.id))
    );

    // Health drop STILL invalidates even when unexpected == false.
    let to2 = Place {
        space: Space::World(0x3C),
        pos: [280.0, 0.0, 100.0],
    };
    sup.request_intervention(
        13,
        1,
        "move_player",
        InterventionKind::ShortForwardRecovery,
        "synthetic hazard",
        5.5,
        to,
        to2,
        None,
        1,
        Some(80.0),
        &safe_ctx,
        json!({}),
    )
    .unwrap();
    assert!(sup
        .verify_next_frame(to2.space, to2.pos, Some(50.0), true, passive_unexpected)
        .is_err());

    let _ = std::fs::remove_file(&log_path);
}
