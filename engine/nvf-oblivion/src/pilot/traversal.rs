//! Request-local execution evidence. No world, clock or input ownership.
use super::{distance, Place, PlannedPortalQueue, RouteProgress};

impl RouteProgress {
    pub fn path(&self) -> &fnv_nav::Path {
        match self {
            Self::Complete(p) | Self::Frontier { path: p, .. } => p,
        }
    }
    pub fn path_mut(&mut self) -> &mut fnv_nav::Path {
        match self {
            Self::Complete(p) | Self::Frontier { path: p, .. } => p,
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
enum Phase {
    #[default]
    Plan,
    Waiting(&'static str),
    Follow {
        start: Place,
        objective: Place,
        destination: Place,
        goal: Place,
    },
    Cross(u32, super::Space),
    Verify,
}

#[derive(Default)]
pub struct Traversal {
    phase: Phase,
    token: u64,
    charged: Option<u64>,
    waits: u16,
    blocked_link: Option<LinkWait>,
    layer_wait: f64,
    recent: std::collections::VecDeque<Place>,
    retries: u8,
    hybrid: bool,
}

/// Active movement seconds, independent of frame rate and the tile-bake
/// budget. Allow a full moving-support cycle before requesting a new route.
const LINK_SECONDS: f64 = 30.;
const LAYER_SECONDS: f64 = 15.;

struct LinkWait {
    near: Place,
    goal: Place,
    elapsed: f64,
    retried: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum LinkAction {
    Hold,
    Replan,
    Exhausted,
}

impl Traversal {
    pub fn stall_evidence(&self, follower: Option<&fnv_nav::Follower>) -> String {
        let cursor = follower.map(|f| (f.leg, f.next, f.path.legs.get(f.leg).map(|l| l.points.len())));
        format!("phase={:?} pending_frames={} retries={} follower={cursor:?}", self.phase, self.waits, self.retries)
    }

    /// The index belongs only to this proposal. Keep the deadline on the
    /// physical objective so reinstallation cannot restart the same wait.
    pub fn linked_arrival(
        &mut self,
        queue: &PlannedPortalQueue,
        grid: &fnv_nav::PathGrids,
        here: Place,
        near: Place,
        goal: Place,
        dt: f32,
    ) -> LinkAction {
        let Some(link) = queue.waiting_link() else {
            return LinkAction::Replan;
        };
        if here.space != near.space || goal.space != here.space {
            return LinkAction::Replan;
        }
        if grid.is_node_enabled(link) {
            self.blocked_link = None;
            return LinkAction::Replan;
        }
        if self.blocked_link.as_ref().is_some_and(|w| w.near != near) {
            self.blocked_link = None;
        }
        let wait = self.blocked_link.get_or_insert(LinkWait {
            near,
            goal,
            elapsed: 0.,
            retried: false,
        });
        wait.elapsed += f64::from(dt.max(0.));
        if wait.elapsed >= LINK_SECONDS {
            if wait.retried {
                return LinkAction::Exhausted;
            }
            wait.retried = true;
            // Spend one ordinary retry, never a door refusal. A fresh
            // permitted route may now exist; the same cut must fail closed.
            self.fail();
            return LinkAction::Replan;
        }
        // Reacquiring a moving target cannot buy time at the same cut.
        if wait.goal != goal
            || queue.link_generation != grid.toggle_generation()
            || distance(here.pos, near.pos).hypot(here.pos[2] - near.pos[2]) > 48.
        {
            wait.goal = goal;
            return LinkAction::Replan;
        }
        LinkAction::Hold
    }

    /// Dry TES4 player execution only. Keep approaching real stairs and
    /// authored hop landings, but never advance a corner on another layer.
    pub fn steer_player(
        &mut self,
        mode: fnv_nav::OblivionNavMode,
        f: &mut fnv_nav::Follower,
        phys: &mut nvf_play::phys::PhysState,
        feet: [f32; 3],
        dt: f32,
    ) -> Option<fnv_nav::Steer> {
        if mode == fnv_nav::OblivionNavMode::ClassicPgrd
            || phys.player.as_ref().is_some_and(|c| c.swimming)
        {
            return Some(f.steer(feet));
        }
        let step = phys
            .player
            .as_ref()
            .map(|c| c.params.step_height.max(c.params.stair_step_height) + c.params.skin);
        let mut mismatch = None;
        let steer = f.steer_checked(feet, |point| {
            let fits = step.is_some_and(|limit| (feet[2] - point[2]).abs() <= limit);
            if !fits {
                mismatch = Some(point);
            }
            fits
        });
        if let Some(point) = mismatch {
            if f.hop().is_none() && !super::safe_walk(phys, feet, point) {
                self.layer_wait += f64::from(dt.max(0.));
                if self.layer_wait < LAYER_SECONDS {
                    return None;
                }
                self.layer_wait = 0.;
                return Some(fnv_nav::Steer::OffPath);
            }
        }
        self.layer_wait = 0.;
        Some(steer)
    }

    pub fn pending(&mut self, reason: &'static str) -> bool {
        if !matches!(self.phase, Phase::Waiting(prev) if prev == reason) {
            self.phase = Phase::Waiting(reason);
        }
        self.waits = self.waits.saturating_add(1);
        self.waits <= 1800
    }

    pub fn redirect(&mut self) {
        self.phase = Phase::Plan;
        self.recent.clear();
    }

    pub fn install(
        &mut self,
        start: Place,
        goal: Place,
        progress: RouteProgress,
        hybrid: bool,
    ) -> fnv_nav::Path {
        self.hybrid = hybrid;
        self.token += 1;
        self.waits = 0;
        match progress {
            RouteProgress::Complete(path) => {
                self.phase = Phase::Verify;
                path
            }
            RouteProgress::Frontier {
                path,
                objective,
                destination,
            } => {
                self.phase = if let (Some(door), Some(next)) =
                    (path.legs.first().and_then(|leg| leg.door), path.legs.get(1))
                {
                    Phase::Cross(door.door, next.space)
                } else {
                    Phase::Follow {
                        start,
                        objective,
                        destination,
                        goal,
                    }
                };
                path
            }
        }
    }

    pub fn intermediate(&self) -> bool {
        matches!(self.phase, Phase::Follow { .. } | Phase::Cross(..))
    }

    pub fn crossed(&mut self, door: Option<u32>, space: super::Space) -> bool {
        let matched = matches!(self.phase, Phase::Cross(id, to) if Some(id) == door && to == space);
        if matched {
            self.progress();
        }
        self.redirect();
        matched
    }

    pub fn retries(&self) -> u8 {
        self.retries
    }

    pub fn progress(&mut self) {
        self.retries = 0;
    }

    // The sole discretionary debit. Multiple failure observations on the
    // same installed leg (including a spliced detour) spend one attempt.
    pub fn fail(&mut self) {
        self.debit(self.retries.saturating_add(1));
    }

    /// Collision history can impose a tighter bound, never an extra debit.
    pub fn debit(&mut self, next: u8) {
        if self.can_splice() {
            self.charged = Some(self.token);
            self.retries = next;
        }
    }

    pub fn can_splice(&self) -> bool {
        !self.hybrid || self.charged != Some(self.token)
    }

    pub fn refuse(
        &mut self,
        tried: &mut Vec<(u32, String)>,
        id: u32,
        why: &str,
        limit: u8,
    ) -> bool {
        if !self.hybrid {
            return super::retry_refused_door(tried, id, why, &mut self.retries, limit);
        }
        if !super::blacklist_disabled_door(tried, id, why) {
            return false;
        }
        self.fail();
        self.retries <= limit
    }

    /// Acknowledge only a fresh window at the committed objective.
    /// The LAND cursor additionally owns corridor-specific cycle checks.
    pub fn acknowledge(
        &mut self,
        here: Place,
        goal: Place,
        queue: &PlannedPortalQueue,
        land: Option<bool>,
    ) -> bool {
        let Phase::Follow {
            start,
            objective,
            destination,
            goal: expected,
        } = self.phase
        else {
            if self.intermediate() {
                self.fail();
            }
            return false;
        };
        self.phase = Phase::Plan;
        let radius = queue.frontier_radius().unwrap_or(16.);
        let [dx, dy, dz] = std::array::from_fn(|i| here.pos[i] - objective.pos[i]);
        if expected != goal
            || destination.space != goal.space
            || here.space != objective.space
            || land == Some(false)
            || !(dx.hypot(dy) <= radius + 0.001
                && dz.abs() <= 64.
                && distance(start.pos, here.pos) > 1.)
            || self
                .recent
                .iter()
                .any(|p| p.space == here.space && distance(p.pos, here.pos) <= radius)
        {
            self.fail();
            return false;
        }
        if self.recent.len() == 32 {
            self.recent.pop_front();
        }
        self.recent.push_back(here);
        self.progress();
        true
    }
}
