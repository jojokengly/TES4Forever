//! Per-run policy for completed pilot actions. No state is saved in the game.
use bevy::prelude::{AppExit, Messages};
use serde_json::{json, Value};
use std::ffi::OsStr;

pub const FAILED_IN_A_ROW: u32 = 12;

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub enum FailFast {
    #[default]
    Off,
    Armed,
    Stopping,
}

impl FailFast {
    pub fn for_run(
        cli: bool,
        env: Option<&OsStr>,
        tes4: bool,
        chains: usize,
        campaign: bool,
        follow: bool,
        batch: bool,
    ) -> Self {
        if (cli || env == Some(OsStr::new("1")))
            && tes4
            && chains == 1
            && !campaign
            && !follow
            && !batch
        {
            Self::Armed
        } else {
            Self::Off
        }
    }

    /// `finish_stopped` must run in `Last` whenever either fail-fast is armed
    /// at startup or a supervised navigation policy is active (because
    /// `halt_invalidated_attempt` transitions `fail_fast` to `Stopping` even
    /// when `--pilot-fail-fast` was not enabled).
    pub fn should_install_finish_stopped(self, supervisor_active: bool) -> bool {
        self == Self::Armed || supervisor_active
    }

    /// Last runs after all deferred completions. Preserve any exit already issued.
    pub fn finalize(self, done: bool, exits: &mut Messages<AppExit>, publish: impl FnOnce()) {
        if self == Self::Stopping && !done {
            publish();
            if exits.is_empty() {
                exits.write(AppExit::Success);
            }
        }
    }
}

#[derive(Default)]
pub struct StepPolicy {
    pub fail_fast: FailFast,
    failed_in_a_row: u32,
    time_expired: bool,
}

impl StepPolicy {
    /// Mark that the wall-clock run deadline (`--pilot-minutes`) has fired so
    /// `drive` stops immediately on the same frame before `Last` writes the
    /// exit report via `report_on_exit`.
    pub fn mark_time_expired(&mut self) {
        self.time_expired = true;
    }

    pub fn time_expired(&self) -> bool {
        self.time_expired
    }
}

pub struct Step<'a> {
    pub chain: &'a str,
    pub index: usize,
    pub total: usize,
    pub op: &'a str,
    pub seconds: f64,
    pub error: Option<String>,
    pub passive: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Advance {
    Next,
    Abandon(usize),
    Stop(usize),
}

impl Advance {
    pub fn skipped(self) -> Option<String> {
        match self {
            Self::Stop(n) if n > 0 => Some(format!("Fail-fast. {n} remaining steps skipped.")),
            _ => None,
        }
    }
}

impl StepPolicy {
    /// Commit the original row before deciding whether another action may run.
    pub fn record(
        &mut self,
        steps: &mut Vec<Value>,
        findings: &mut [Value],
        step: Step<'_>,
    ) -> Advance {
        let Step {
            chain,
            index,
            total,
            op,
            seconds,
            error,
            passive,
        } = step;
        let left = total.saturating_sub(index.saturating_add(1));
        if self.fail_fast == FailFast::Stopping {
            return Advance::Stop(0);
        }
        let mut row =
            json!({"chain":chain, "step":index, "op":op, "seconds":(seconds * 10.).round() / 10.});
        let failed = error.is_some();
        if let Some(error) = error {
            row["error"] = Value::String(error);
            self.failed_in_a_row += 1;
        } else {
            if !passive {
                self.failed_in_a_row = 0;
            }
            for f in findings
                .iter_mut()
                .filter(|f| f["kind"] == "unreachable" && f["step"] == json!(index))
            {
                f["kind"] = json!("detour");
            }
        }
        steps.push(row);
        if failed && self.fail_fast == FailFast::Armed {
            self.fail_fast = FailFast::Stopping;
            Advance::Stop(left)
        } else if self.failed_in_a_row >= FAILED_IN_A_ROW {
            self.failed_in_a_row = 0;
            Advance::Abandon(left)
        } else {
            Advance::Next
        }
    }
}
