use super::record::{Advance, FailFast, Step, StepPolicy};
use bevy::prelude::*;
use serde_json::{json, Value};
use std::ffi::OsStr;

#[test]
fn t151g_exact_opt_in_and_original_scope() {
    let mode = |cli, env: Option<&str>| {
        FailFast::for_run(cli, env.map(OsStr::new), true, 1, false, false, false)
    };
    for env in [
        None,
        Some(""),
        Some("0"),
        Some("true"),
        Some("01"),
        Some("1 "),
        Some(" 1"),
    ] {
        assert_eq!(mode(false, env), FailFast::Off);
        assert_eq!(mode(true, env), FailFast::Armed);
    }
    for cli in [false, true] {
        assert_eq!(mode(cli, Some("1")), FailFast::Armed);
        for (tes4, count, campaign, follow, batch) in [
            (false, 1, false, false, false),
            (true, 0, false, false, false),
            (true, 2, false, false, false),
            (true, 1, true, false, false),
            (true, 1, false, true, false),
            (true, 1, false, false, true),
        ] {
            assert_eq!(
                FailFast::for_run(
                    cli,
                    Some(OsStr::new("1")),
                    tes4,
                    count,
                    campaign,
                    follow,
                    batch
                ),
                FailFast::Off
            );
        }
    }
}

#[derive(Default, Resource)]
struct Run {
    policy: StepPolicy,
    steps: Vec<Value>,
    findings: Vec<Value>,
    writes: usize,
}

impl Run {
    fn commit(&mut self, index: usize, total: usize, op: &str, error: Option<&str>) -> Advance {
        self.record(index, total, op, error, false)
    }

    fn record(
        &mut self,
        index: usize,
        total: usize,
        op: &str,
        error: Option<&str>,
        passive: bool,
    ) -> Advance {
        self.policy.record(
            &mut self.steps,
            &mut self.findings,
            Step {
                chain: "Épreuve",
                index,
                total,
                op,
                seconds: 3.26,
                error: error.map(String::from),
                passive,
            },
        )
    }
}

#[test]
fn t151g_failure_keeps_first_record_and_skips_only_the_tail() {
    for (index, total, message) in [
        (0, 1, ""),
        (0, 2, "absent"),
        (1, 3, "拒否"),
        (6, 47, "blocked"),
        (63, 70, "timeout"),
    ] {
        let mut run = Run::default();
        run.policy.fail_fast = FailFast::Armed;
        run.findings
            .push(json!({"kind":"could_not_target","step":index}));
        let disposition = run.commit(index, total, "talk", Some(message));
        assert_eq!(disposition, Advance::Stop(total - index - 1));
        assert_eq!(disposition.skipped().is_some(), total > index + 1);
        if index == 6 {
            assert!(disposition.skipped().unwrap().contains("40"));
        }
        assert_eq!(run.policy.fail_fast, FailFast::Stopping);
        run.commit(total, total, "sentinel", Some("late"));
        assert_eq!(
            run.steps,
            vec![json!({"chain":"Épreuve","step":index,"op":"talk","seconds":3.3,"error":message})]
        );
        assert_eq!(run.findings.len(), 1);
    }
}

#[test]
fn t151g_legacy_threshold_passive_reads_and_diagnostic_success() {
    for reset in ["wait_frames", "dismiss_message_boxes"] {
        let mut run = Run::default();
        for i in 0..11 {
            assert_eq!(run.commit(i, 80, "walk", Some("x")), Advance::Next);
        }
        assert_eq!(run.commit(11, 80, reset, None), Advance::Next);
        for i in 12..23 {
            assert_eq!(run.commit(i, 80, "talk", Some("x")), Advance::Next);
        }
        for (i, op) in [
            "get_quest",
            "note",
            "advance_seconds",
            "wait_talk",
            "end_talk",
        ]
        .iter()
        .enumerate()
        {
            assert_eq!(run.record(23 + i, 80, op, None, true), Advance::Next);
        }
        assert_eq!(run.commit(28, 80, "talk", Some("x")), Advance::Abandon(51));
        assert_eq!(run.commit(29, 80, "talk", Some("x")), Advance::Next);
    }
    for armed in [false, true] {
        let mut run = Run::default();
        if armed {
            run.policy.fail_fast = FailFast::Armed;
        }
        run.findings.push(json!({"kind":"unreachable","step":0}));
        run.findings
            .push(json!({"kind":"could_not_target","step":0}));
        assert_eq!(run.commit(0, 2, "player_activate", None), Advance::Next);
        assert_eq!(run.findings[0]["kind"], "detour");
        assert_eq!(run.findings[1]["kind"], "could_not_target");
        assert!(run.steps[0].get("error").is_none());
        assert_eq!(
            run.commit(1, 2, "player_activate", Some("strict")),
            if armed {
                Advance::Stop(0)
            } else {
                Advance::Next
            }
        );
    }
}

#[test]
fn t151g_deferred_completion_before_exit_reporter() {
    for (op, pending_exit) in [
        ("buy_item", false),
        ("cast_spell", true),
        ("cast_scroll", false),
    ] {
        let mut app = App::new();
        let mut run = Run::default();
        run.policy.fail_fast = FailFast::Armed;
        run.commit(0, 3, "note", None);
        app.insert_resource(run);
        app.add_systems(Update, move |mut commands: Commands| {
            commands.queue(move |world: &mut World| {
                if pending_exit {
                    world.write_message(AppExit::error());
                }
                let mut run = world.resource_mut::<Run>();
                assert_eq!(run.commit(1, 3, op, Some("refused")), Advance::Stop(1));
            });
        });
        app.add_systems(
            Last,
            (
                |mut run: ResMut<Run>, mut exits: ResMut<Messages<AppExit>>| {
                    for _ in 0..2 {
                        run.policy
                            .fail_fast
                            .finalize(run.writes != 0, &mut exits, || run.writes += 1);
                    }
                },
                move |run: Res<Run>, exits: Res<Messages<AppExit>>| {
                    assert_eq!(run.writes, 1);
                    assert_eq!(run.steps.len(), 2);
                    assert_eq!(exits.len(), 1);
                    assert_eq!(
                        exits
                            .iter_current_update_messages()
                            .next()
                            .unwrap()
                            .is_error(),
                        pending_exit
                    );
                },
            )
                .chain(),
        );
        app.update();
    }
}

#[test]
fn t151g_fresh_runs_keep_success_rows_and_external_exit() {
    let mut normal = Run::default();
    let mut opted = Run::default();
    opted.policy.fail_fast = FailFast::Armed;
    // A failed prerequisite at 6 skips the remaining 40 even in a
    // single-frame burst. A new run starts from its own absolute offset.
    for index in 0..47 {
        let error = (index == 6).then_some("blocked");
        if opted.commit(index, 47, "talk", error) == Advance::Stop(40) {
            break;
        }
    }
    assert_eq!(opted.steps.len(), 7);
    assert_eq!(opted.steps[6]["error"], "blocked");
    let mut fresh = Run::default();
    fresh.policy.fail_fast = FailFast::Armed;
    for index in 6..70 {
        assert_eq!(fresh.commit(index, 70, "talk", None), Advance::Next);
        assert_eq!(normal.commit(index, 70, "talk", None), Advance::Next);
    }
    assert_eq!(fresh.steps, normal.steps);
    assert_eq!(fresh.steps[0]["step"], 6);
    let mut exits = Messages::<AppExit>::default();
    exits.write(AppExit::Success);
    fresh
        .policy
        .fail_fast
        .finalize(false, &mut exits, || panic!("no committed failure"));
    assert_eq!(exits.len(), 1);
}
