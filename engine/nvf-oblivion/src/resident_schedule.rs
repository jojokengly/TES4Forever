//! TES4 resident scheduling. Package choice and results stay in Game.
use crate::ai::{accessible_exit, cell_space};
use fnv_game::{
    ai::AiPhase,
    package::{LocationKind, PackageType},
    Game,
};
use fnv_nav::{pathgrid::PathGrids, NavGraph, PathParams, Place, Space};
use fnv_sim::FormId;

#[derive(Clone, Copy)]
pub struct Resident {
    pub actor: FormId,
    pub speed: f32,
    pub drawn: bool,
    pub held: bool,
}

#[derive(Default)]
pub struct Schedule {
    epoch: Option<u64>,
    clocks: std::collections::HashMap<FormId, Progress>,
    /// Fair rotating round-robin cursor across due undrawn residents so hour-rollover
    /// and steady-state pathfinding bursts amortize smoothly across frames with zero
    /// starvation [design].
    cursor_actor: Option<FormId>,
    cursor_index: usize,
}

const FAILED_WALK_RETRY_SECS: f32 = 4.0;
/// Main-thread frame budget for real-time undrawn resident scheduling (`trip_hours == None`).
/// Always services at least one due undrawn resident per frame so no actor can starve.
const DEFAULT_FRAME_BUDGET: std::time::Duration = std::time::Duration::from_millis(2);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FailedWalkKey {
    pkg: FormId,
    actor_cell: Option<FormId>,
    actor_pos: Option<[u32; 3]>,
    dest_cell: Option<FormId>,
    dest_pos: Option<[u32; 3]>,
    lock_serial: u64,
    presence_serial: u64,
    refused_hash: u64,
    keys_hash: u64,
    linked_hash: u64,
    grid_gen: u64,
}

/// Snapshot of world calendar and simulation clock captured when a deferred step
/// became due so chronological replay evaluates holds, script conditions, and arrival
/// timestamps identically to unbounded service.
#[derive(Clone, Copy)]
struct TimeSnapshot {
    calendar: Option<fnv_sim::clock::Calendar>,
    game_time: f64,
}

/// Snapshot of a package activation's completion/phase state captured when a
/// `DeferredStep::Walk` is enqueued so replaying a prior package across a same-hour
/// external switch preserves activation identity (never re-firing `OnPackageDone` on an
/// already-completed activation and never letting a stale pre-activation timestamp mask
/// a newly completed deferred arrival).
#[derive(Clone, Copy)]
struct ActivationSnapshot {
    activation_gen: u64,
    goal_met: bool,
    reached: bool,
    ai_phase: Option<AiPhase>,
    goal_met_at: Option<f64>,
}

impl ActivationSnapshot {
    fn from_extra(extra: Option<&fnv_game::game::RefExtra>) -> Self {
        extra.map_or(
            Self {
                activation_gen: 0,
                goal_met: false,
                reached: false,
                ai_phase: None,
                goal_met_at: None,
            },
            |e| Self {
                activation_gen: e.package_activation_gen,
                goal_met: e.package_goal_met,
                reached: e.package_reached,
                ai_phase: e.ai_phase,
                goal_met_at: e.package_goal_met_at,
            },
        )
    }

    fn same_as(self, other: Self) -> bool {
        self.activation_gen == other.activation_gen
            && self.goal_met == other.goal_met
            && self.reached == other.reached
            && self.ai_phase == other.ai_phase
            && self.goal_met_at.map(f64::to_bits) == other.goal_met_at.map(f64::to_bits)
    }
}

fn calendar_bits_eq(
    a: Option<fnv_sim::clock::Calendar>,
    b: Option<fnv_sim::clock::Calendar>,
) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => {
            x.year.to_bits() == y.year.to_bits()
                && x.month.to_bits() == y.month.to_bits()
                && x.day.to_bits() == y.day.to_bits()
                && x.hour.to_bits() == y.hour.to_bits()
                && x.days_passed.to_bits() == y.days_passed.to_bits()
        }
        _ => false,
    }
}

/// Run `f` with both `game.time` and the world calendar globals scoped to `time`,
/// then restore the live simulation clock and any calendar globals not intentionally
/// modified by scripts executed inside `f`.
fn with_time_snapshot<R>(
    game: &mut Game<'_>,
    time: TimeSnapshot,
    f: impl FnOnce(&mut Game<'_>) -> R,
) -> R {
    let saved_time = game.time;
    let saved_cal = game.world.calendar().ok();
    let swap_cal = time
        .calendar
        .filter(|snap| !calendar_bits_eq(saved_cal, Some(*snap)));
    if let Some(snap) = swap_cal {
        let _ = game.world.set_calendar(snap);
    }
    game.time = time.game_time;
    let out = f(game);
    game.time = saved_time;
    if let (Some(snap), Some(saved)) = (swap_cal, saved_cal) {
        if let Ok(after) = game.world.calendar() {
            let merged = fnv_sim::clock::Calendar {
                year: if after.year.to_bits() == snap.year.to_bits() {
                    saved.year
                } else {
                    after.year
                },
                month: if after.month.to_bits() == snap.month.to_bits() {
                    saved.month
                } else {
                    after.month
                },
                day: if after.day.to_bits() == snap.day.to_bits() {
                    saved.day
                } else {
                    after.day
                },
                hour: if after.hour.to_bits() == snap.hour.to_bits() {
                    saved.hour
                } else {
                    after.hour
                },
                days_passed: if after.days_passed.to_bits() == snap.days_passed.to_bits() {
                    saved.days_passed
                } else {
                    after.days_passed
                },
            };
            let _ = game.world.set_calendar(merged);
        }
    }
    out
}

/// One unsettled real-time undrawn simulation step for a resident deferred by
/// `frame_budget`, stored in strict chronological FIFO order so walks, boundary
/// refreshes, mandatory package holds, speed changes, and same-hour external package
/// switches replay identically to unbounded service before any draw handoff, trip,
/// or newer interval.
enum DeferredStep {
    /// Authoritative boundary refresh (`Game::sync_resident_package_at`) queued behind
    /// earlier unsettled walks so prior movement and arrivals settle BEFORE
    /// `update_package` evaluates holds (`Must Reach Location`, `Must Complete`) and
    /// package switches.
    Refresh { time: TimeSnapshot },
    /// Undrawn walk interval preserving its exact per-interval `speed`, `seconds`,
    /// timestamp (calendar + `game.time`), activation snapshot, and resolved package
    /// (`None` when queued behind a pending `Refresh` so it uses whichever package that
    /// authoritative `Refresh` actually chooses).
    Walk {
        package: Option<FormId>,
        seconds: f32,
        speed: f32,
        clear_failed_walk: bool,
        time: TimeSnapshot,
        activation: Option<ActivationSnapshot>,
    },
}

#[derive(Default)]
struct Progress {
    seen: Option<(Option<FormId>, bool, Option<u8>)>,
    elapsed: f32,
    /// Separate wake deadline so deterministic phase stagger spreads undrawn 1s ticks
    /// across frames without synthesizing extra walking distance into `elapsed`.
    next_tick: f32,
    leg: Option<LocalLeg>,
    /// Bounded retry cache `(key, remaining_secs)` keyed to the actual resolved walk goal,
    /// endpoint poses, authorization state, and linked pathpoint toggles.
    failed_walk: Option<(FailedWalkKey, f32)>,
    /// Ordered FIFO queue of package-tagged undrawn intervals deferred from earlier
    /// due frames.
    deferred: std::collections::VecDeque<DeferredStep>,
}

// [design] Carry only a verified local path. Recheck XTEL access and
// destination on each step, including the frame that crosses the door.
struct LocalLeg {
    package: FormId,
    linked_hash: u64,
    grid_gen: u64,
    from: Place,
    to: Place,
    points: std::collections::VecDeque<[f32; 3]>,
}

impl Schedule {
    /// Settles any pending `T131` deferred FIFO steps for `actor` in exact chronological
    /// order BEFORE deciding behind-loading-screen bound placement, then refreshes only
    /// stale walk-leg caches if placement succeeds without discarding queued history [design].
    ///
    /// Returns `(settled_moved, placement)` so callers know when world state changed even
    /// if settling made bound placement unnecessary.
    pub fn place_bound_resident_after_settling(
        &mut self,
        game: &mut Game<'_>,
        grid: &PathGrids,
        nav: &NavGraph,
        actor: FormId,
    ) -> (bool, Option<BoundPlacement>) {
        let mut settled_moved = false;
        let grid_gen = grid.toggle_generation();
        let mut linked_hash = compute_linked_hash(game);
        if let Some(clock) = self
            .clocks
            .get_mut(&actor)
            .filter(|c| !c.deferred.is_empty())
        {
            settled_moved = settle_deferred_queue(
                game,
                Some(grid),
                nav,
                actor,
                grid_gen,
                &mut linked_hash,
                clock,
            );
        }
        let placed = place_bound_resident(game, grid, nav, actor);
        if let Some(ref p) = placed {
            let hour = game.world.calendar().ok().map(|c| c.hour.floor() as u8);
            let loaded = game.loaded_cells.contains(&p.to_cell);
            let clock = self.clocks.entry(actor).or_default();
            clock.leg = None;
            clock.failed_walk = None;
            clock.elapsed = 0.;
            clock.next_tick = 0.;
            clock.seen = Some((Some(p.to_cell), loaded, hour));
        }
        (settled_moved, placed)
    }

    /// [design] Reconcile newly joined residents and cell entries immediately.
    /// The loaded rig owns ordinary visible motion. Batch undrawn simulation
    /// into one-second steps so path searches do not run at render frequency.
    pub fn tick(
        &mut self,
        game: &mut Game<'_>,
        grid: Option<&PathGrids>,
        nav: &NavGraph,
        residents: impl IntoIterator<Item = Resident>,
        dt: f32,
        trip_hours: Option<f64>,
    ) -> usize {
        self.tick_with_budget(
            game,
            grid,
            nav,
            residents,
            dt,
            trip_hours,
            Some(DEFAULT_FRAME_BUDGET),
        )
    }

    /// Like [`Self::tick`], with an explicit per-frame main-thread time budget for real-time
    /// (`trip_hours == None`) undrawn resident simulation. Passing `None` runs unbounded;
    /// `trip_hours.is_some()` always drains completely.
    #[allow(clippy::too_many_arguments)]
    pub fn tick_with_budget(
        &mut self,
        game: &mut Game<'_>,
        grid: Option<&PathGrids>,
        nav: &NavGraph,
        residents: impl IntoIterator<Item = Resident>,
        dt: f32,
        trip_hours: Option<f64>,
        frame_budget: Option<std::time::Duration>,
    ) -> usize {
        if !game.is_oblivion() || !game.runs_packages() || game.loading || game.time_held() {
            return 0;
        }
        let epoch = game.world.presence_epoch();
        if self.epoch != Some(epoch) {
            self.clocks.clear();
            self.cursor_actor = None;
            self.cursor_index = 0;
            self.epoch = Some(epoch);
        }
        let trip = trip_hours.filter(|h| h.is_finite() && *h > 0.);
        let scale = game.time_scale();
        let hour = game.package_clock().map(|clock| clock.hour as u8);
        let grid_gen = grid.map_or(0, PathGrids::toggle_generation);
        let all_residents: Vec<Resident> = residents.into_iter().collect();
        let mut moved = 0;
        let mut linked_hash = compute_linked_hash(game);

        // Unbounded trip path (`trip.is_some()`): preserve exact original single-pass
        // resident iterator order (for shared door/script effects), settling any prior
        // deferred real-time debt BEFORE clearing `elapsed` and executing the trip.
        if let Some(hours) = trip {
            for Resident {
                actor,
                speed,
                drawn,
                held,
            } in all_residents
            {
                if actor == FormId::PLAYER_REF || held {
                    self.clocks.remove(&actor);
                    continue;
                }
                let mut actor_moved = false;
                if self
                    .clocks
                    .get(&actor)
                    .is_some_and(|c| !c.deferred.is_empty())
                {
                    let clock = self.clocks.entry(actor).or_default();
                    if settle_deferred_queue(
                        game,
                        grid,
                        nav,
                        actor,
                        grid_gen,
                        &mut linked_hash,
                        clock,
                    ) {
                        actor_moved = true;
                    }
                }
                let cell = game.cell_of(actor);
                let loaded = cell.is_some_and(|c| game.loaded_cells.contains(&c));
                let seen = Some((cell, loaded, hour));
                let clock = self.clocks.entry(actor).or_default();
                clock.seen = seen;
                clock.elapsed = 0.;
                clock.next_tick = 0.;
                clock.leg = None;
                clock.failed_walk = None;
                if !eligible(game, actor) {
                    clock.seen = None;
                    moved += usize::from(actor_moved);
                    continue;
                }
                let package = game.sync_resident_package(actor);
                linked_hash = compute_linked_hash(game);
                if drawn {
                    moved += usize::from(actor_moved);
                    continue;
                }
                let (Some(pkg), Some(grid)) = (package, grid) else {
                    moved += usize::from(actor_moved);
                    continue;
                };
                if !speed.is_finite()
                    || speed <= 0.
                    || !eligible(game, actor)
                    || game.extra.get(&actor).is_some_and(|e| e.package_goal_met)
                {
                    moved += usize::from(actor_moved);
                    continue;
                }
                let elapsed = game
                    .package_def(&pkg)
                    .and_then(|def| def.schedule.hours_in(game.package_clock()?.hour));
                let seconds = (hours.min(elapsed.unwrap_or(hours)) * 3600. / scale) as f32;
                if seconds <= 0. {
                    moved += usize::from(actor_moved);
                    continue;
                }
                match walk(
                    game,
                    grid,
                    nav,
                    actor,
                    pkg,
                    speed * seconds,
                    linked_hash,
                    grid_gen,
                    &mut clock.leg,
                ) {
                    Some(true) => {
                        sync_unloaded_walk_cell(game, actor, clock);
                        linked_hash = compute_linked_hash(game);
                        clock.failed_walk = None;
                        actor_moved = true;
                    }
                    Some(false) | None => {
                        linked_hash = compute_linked_hash(game);
                        if !game.extra.get(&actor).is_some_and(|e| e.package_goal_met) {
                            let post_key =
                                failed_walk_key(game, actor, pkg, linked_hash, grid_gen);
                            clock.failed_walk = Some((post_key, FAILED_WALK_RETRY_SECS));
                        }
                    }
                }
                moved += usize::from(actor_moved);
            }
            self.cursor_actor = None;
            self.cursor_index = 0;
            return moved;
        }

        // Real-time Phase A: settle all deferred package-tagged intervals before a
        // drawn handoff, update every resident's real-time accumulator, and reconcile
        // drawn refreshes immediately.
        struct DueUndrawn {
            idx: usize,
            resident: Resident,
            seen: Option<(Option<FormId>, bool, Option<u8>)>,
            refresh: bool,
            live_due: bool,
        }
        let mut due_undrawn: Vec<DueUndrawn> = Vec::new();
        for (idx, resident) in all_residents.iter().copied().enumerate() {
            let Resident {
                actor,
                speed: _,
                drawn,
                held,
            } = resident;
            if actor == FormId::PLAYER_REF || held {
                self.clocks.remove(&actor);
                continue;
            }
            // Settle ALL deferred steps in chronological order immediately before a
            // drawn handoff (affects only actors entering the loaded bubble). For undrawn
            // actors, keep `deferred` intact so Phase B settles every older step in FIFO
            // order under the 2 ms frame budget without stalling hour rollovers!
            if drawn
                && self
                    .clocks
                    .get(&actor)
                    .is_some_and(|c| !c.deferred.is_empty())
            {
                let clock = self.clocks.entry(actor).or_default();
                if settle_deferred_queue(
                    game,
                    grid,
                    nav,
                    actor,
                    grid_gen,
                    &mut linked_hash,
                    clock,
                ) {
                    moved += 1;
                }
            }
            // Re-read cell/loaded after any settled debt in case the resident crossed a door.
            let cell = game.cell_of(actor);
            let loaded = cell.is_some_and(|c| game.loaded_cells.contains(&c));
            let seen = Some((cell, loaded, hour));
            let clock = self.clocks.entry(actor).or_default();
            let refresh = clock.seen != seen;
            if drawn {
                clock.elapsed = 0.;
                clock.next_tick = 0.;
                clock.leg = None;
                clock.failed_walk = None;
                clock.seen = seen;
                if !refresh {
                    continue;
                }
                if !eligible(game, actor) {
                    clock.leg = None;
                    clock.seen = None;
                    clock.next_tick = 0.;
                    clock.failed_walk = None;
                    continue;
                }
                let _ = game.sync_resident_package(actor);
                linked_hash = compute_linked_hash(game);
                continue;
            }
            if dt.is_finite() && dt > 0. {
                if clock.next_tick <= 0. {
                    // Spread undrawn 1-second ticks deterministically across frames using a
                    // separate wake deadline in [0.05, 1.0] while keeping `elapsed` equal to
                    // exact real time so walking distance is never synthesized [design].
                    let phase = ((actor.0.wrapping_mul(2_654_435_761) >> 24) as f32) / 256.0;
                    clock.next_tick = 0.05 + phase * 0.95;
                }
                clock.elapsed += dt;
            }
            let live_due = refresh || (clock.next_tick > 0. && clock.elapsed >= clock.next_tick);
            if !live_due && clock.deferred.is_empty() {
                continue;
            }
            due_undrawn.push(DueUndrawn {
                idx,
                resident,
                seen,
                refresh,
                live_due,
            });
        }

        if due_undrawn.is_empty() {
            return moved;
        }

        // Phase B: Fair rotating cursor over due undrawn residents. When `frame_budget`
        // stops early, capture each remaining resident's due seconds into the ordered
        // `deferred` queue so future drawn handoffs, trips, hour boundaries, and
        // same-hour package switches settle every interval in exact chronological order.
        let budget = frame_budget;
        let start_pos = if budget.is_some() && !all_residents.is_empty() {
            let start_idx = self
                .cursor_actor
                .and_then(|last| all_residents.iter().position(|r| r.actor == last))
                .map(|p| (p + 1) % all_residents.len())
                .unwrap_or_else(|| self.cursor_index % all_residents.len());
            due_undrawn
                .iter()
                .position(|entry| entry.idx >= start_idx)
                .unwrap_or(0)
        } else {
            0
        };
        if start_pos > 0 {
            due_undrawn.rotate_left(start_pos);
        }

        let started = std::time::Instant::now();
        let mut serviced_heavy = 0usize;
        let mut deferred = false;
        let mut iter = due_undrawn.into_iter().enumerate();

        while let Some((serviced_any, entry)) = iter.next() {
            if let Some(limit) = budget {
                if (serviced_heavy > 0 || (serviced_any > 0 && serviced_any.is_multiple_of(32)))
                    && started.elapsed() >= limit
                {
                    deferred = true;
                    let defer_time = TimeSnapshot {
                        calendar: game.world.calendar().ok(),
                        game_time: game.time,
                    };
                    let record_deferred = |game: &mut Game<'_>,
                                           clocks: &mut std::collections::HashMap<FormId, Progress>,
                                           linked_hash: &mut u64,
                                           pending: DueUndrawn| {
                        if !pending.live_due {
                            // Only queued to drain earlier `deferred` steps; `clock.elapsed`
                            // is still below `next_tick`, so keep both intact.
                            return;
                        }
                        let actor = pending.resident.actor;
                        let interval_speed = pending.resident.speed;
                        let clock = clocks.entry(actor).or_default();
                        let live = std::mem::take(&mut clock.elapsed);
                        if !pending.refresh {
                            clock.next_tick = 1.0;
                        }
                        clock.seen = pending.seen;

                        let is_eligible = eligible(game, actor);
                        if !is_eligible {
                            if clock.deferred.is_empty() {
                                clock.leg = None;
                                clock.failed_walk = None;
                            }
                            // Never merge or enqueue movement across an ineligible tick,
                            // and clear `seen` / `next_tick` so re-becoming eligible
                            // triggers a fresh refresh just like unbounded service.
                            clock.seen = None;
                            clock.next_tick = 0.;
                            return;
                        }

                        if pending.refresh {
                            if clock.deferred.is_empty() {
                                let pkg = game.sync_resident_package(actor);
                                *linked_hash = compute_linked_hash(game);
                                if let Some(package) = pkg {
                                    let snap = ActivationSnapshot::from_extra(game.extra.get(&actor));
                                    if snap.goal_met {
                                        return;
                                    }
                                    if live > 0.0
                                        && interval_speed.is_finite()
                                        && interval_speed > 0.0
                                    {
                                        clock.deferred.push_back(DeferredStep::Walk {
                                            package: Some(package),
                                            seconds: live,
                                            speed: interval_speed,
                                            clear_failed_walk: true,
                                            time: defer_time,
                                            activation: Some(snap),
                                        });
                                    } else {
                                        clock.failed_walk = None;
                                    }
                                }
                            } else {
                                // Earlier steps are still unsettled: queue an authoritative
                                // `Refresh` at `defer_time` AFTER them so prior walks and
                                // arrivals settle BEFORE `update_package` checks holds
                                // (`Must Reach Location`, `Must Complete`), then queue this
                                // frame's walk under whichever package `Refresh` chooses.
                                clock
                                    .deferred
                                    .push_back(DeferredStep::Refresh { time: defer_time });
                                if live > 0.0
                                    && interval_speed.is_finite()
                                    && interval_speed > 0.0
                                {
                                    clock.deferred.push_back(DeferredStep::Walk {
                                        package: None,
                                        seconds: live,
                                        speed: interval_speed,
                                        clear_failed_walk: false,
                                        time: defer_time,
                                        activation: None,
                                    });
                                }
                            }
                            return;
                        }

                        if live <= 0.0 || !interval_speed.is_finite() || interval_speed <= 0.0 {
                            return;
                        }
                        let has_pending_refresh = clock
                            .deferred
                            .iter()
                            .any(|s| matches!(s, DeferredStep::Refresh { .. }));
                        let (step_pkg, step_activation) = if has_pending_refresh {
                            (None, None)
                        } else {
                            let Some(package) =
                                game.extra.get(&actor).and_then(|e| e.current_package)
                            else {
                                return;
                            };
                            let snap = ActivationSnapshot::from_extra(game.extra.get(&actor));
                            if snap.goal_met {
                                // Unbounded service skips walking an already-completed
                                // activation; never enqueue a redundant walk that could
                                // replay `OnPackageDone` if an external switch follows!
                                return;
                            }
                            (Some(package), Some(snap))
                        };
                        // Coalesce consecutive `Walk` steps ONLY when package, exact speed
                        // bits, simulation clock, calendar globals, and activation state all
                        // match (never merge across rate, package, refresh, hour, or
                        // activation boundaries!).
                        if let Some(DeferredStep::Walk {
                            package: prev_pkg,
                            seconds,
                            speed: prev_speed,
                            time: prev_time,
                            activation: prev_activation,
                            ..
                        }) = clock.deferred.back_mut()
                        {
                            let activation_matches = match (*prev_activation, step_activation) {
                                (None, None) => true,
                                (Some(a), Some(b)) => a.same_as(b),
                                _ => false,
                            };
                            if *prev_pkg == step_pkg
                                && prev_speed.to_bits() == interval_speed.to_bits()
                                && prev_time.game_time.to_bits() == defer_time.game_time.to_bits()
                                && calendar_bits_eq(prev_time.calendar, defer_time.calendar)
                                && activation_matches
                            {
                                *seconds += live;
                                return;
                            }
                        }
                        clock.deferred.push_back(DeferredStep::Walk {
                            package: step_pkg,
                            seconds: live,
                            speed: interval_speed,
                            clear_failed_walk: false,
                            time: defer_time,
                            activation: step_activation,
                        });
                    };
                    record_deferred(game, &mut self.clocks, &mut linked_hash, entry);
                    for (_, rem) in iter {
                        record_deferred(game, &mut self.clocks, &mut linked_hash, rem);
                    }
                    break;
                }
            }
            let DueUndrawn {
                idx,
                resident:
                    Resident {
                        actor,
                        speed,
                        ..
                    },
                seen: _,
                refresh,
                live_due,
            } = entry;
            self.cursor_actor = Some(actor);
            self.cursor_index = (idx + 1) % all_residents.len().max(1);

            let mut already_moved = false;
            if self
                .clocks
                .get(&actor)
                .is_some_and(|c| !c.deferred.is_empty())
            {
                serviced_heavy += 1;
                let clock = self.clocks.entry(actor).or_default();
                if settle_deferred_queue(
                    game,
                    grid,
                    nav,
                    actor,
                    grid_gen,
                    &mut linked_hash,
                    clock,
                ) {
                    moved += 1;
                    already_moved = true;
                }
            }
            // Re-read cell/loaded in case settling deferred steps crossed a door.
            let cell = game.cell_of(actor);
            let loaded = cell.is_some_and(|c| game.loaded_cells.contains(&c));
            let post_seen = Some((cell, loaded, hour));
            let clock = self.clocks.entry(actor).or_default();
            let refresh = refresh || clock.seen != post_seen;
            let live_due = live_due || refresh;
            if !live_due {
                // Only earlier deferred steps were due on this frame; preserve any
                // sub-threshold `clock.elapsed` until `next_tick`.
                continue;
            }
            clock.seen = post_seen;
            let live = std::mem::take(&mut clock.elapsed);
            if !refresh {
                clock.next_tick = 1.0;
            }
            if !eligible(game, actor) {
                clock.leg = None;
                clock.seen = None;
                clock.next_tick = 0.;
                clock.failed_walk = None;
                continue;
            }
            serviced_heavy += 1;
            let package = if refresh {
                let p = game.sync_resident_package(actor);
                linked_hash = compute_linked_hash(game);
                p
            } else {
                game.extra.get(&actor).and_then(|e| e.current_package)
            };
            let (Some(pkg), Some(grid)) = (package, grid) else {
                continue;
            };
            if !speed.is_finite()
                || speed <= 0.
                || (refresh && !eligible(game, actor))
                || game.extra.get(&actor).is_some_and(|e| e.package_goal_met)
            {
                continue;
            }
            if live <= 0. {
                if refresh {
                    clock.failed_walk = None;
                }
                continue;
            }
            let fail_key = failed_walk_key(game, actor, pkg, linked_hash, grid_gen);
            if refresh {
                clock.failed_walk = None;
            } else if let Some((cached_key, remaining)) = &mut clock.failed_walk {
                if *cached_key == fail_key && *remaining > live {
                    *remaining -= live;
                    continue;
                }
                clock.failed_walk = None;
            }
            match walk(
                game,
                grid,
                nav,
                actor,
                pkg,
                speed * live,
                linked_hash,
                grid_gen,
                &mut clock.leg,
            ) {
                Some(true) => {
                    sync_unloaded_walk_cell(game, actor, clock);
                    linked_hash = compute_linked_hash(game);
                    clock.failed_walk = None;
                    if !already_moved {
                        moved += 1;
                    }
                }
                Some(false) | None => {
                    linked_hash = compute_linked_hash(game);
                    // Bounded retry cache keyed to the resolved goal, endpoint poses,
                    // locks, presence, refused doors, key inventory, and linked pathpoints.
                    if !game.extra.get(&actor).is_some_and(|e| e.package_goal_met) {
                        let post_key = failed_walk_key(game, actor, pkg, linked_hash, grid_gen);
                        clock.failed_walk = Some((post_key, FAILED_WALK_RETRY_SECS));
                    }
                }
            }
        }
        if !deferred {
            self.cursor_actor = None;
            self.cursor_index = 0;
        }
        moved
    }
}

/// Keep `clock.seen` aligned with an unloaded actor's own cross-cell walk so crossing an
/// interior load door on an active leg does not force a spurious `refresh = true` package
/// re-evaluation on the next 1-second tick. Entering a loaded cell, hour rollovers, and
/// external `MoveTo`s still trigger a full refresh [design].
fn sync_unloaded_walk_cell(game: &Game<'_>, actor: FormId, clock: &mut Progress) {
    let post_cell = game.cell_of(actor);
    let post_loaded = post_cell.is_some_and(|c| game.loaded_cells.contains(&c));
    if !post_loaded {
        if let Some((seen_cell, seen_loaded, _)) = &mut clock.seen {
            *seen_cell = post_cell;
            *seen_loaded = false;
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn settle_deferred_queue(
    game: &mut Game<'_>,
    grid: Option<&PathGrids>,
    nav: &NavGraph,
    actor: FormId,
    grid_gen: u64,
    linked_hash: &mut u64,
    clock: &mut Progress,
) -> bool {
    let mut any_moved = false;
    // Track completion state `(package, activation_gen, goal_met, reached, ai_phase)`
    // across consecutive deferred steps of a prior package activation that was externally
    // switched away (including `A -> B -> A` reactivations before the FIFO drains!) so
    // each activation's arrival fires identically to unbounded service and strictly at
    // most once without contaminating a newer live activation of the same FormID.
    let mut prior_state: Option<(FormId, u64, bool, bool, Option<AiPhase>)> = None;
    let mut last_settled_goal_met_at: Option<f64> = None;
    while let Some(step) = clock.deferred.pop_front() {
        match step {
            DeferredStep::Refresh { time } => {
                prior_state = None;
                if !eligible(game, actor) {
                    clock.leg = None;
                    clock.seen = None;
                    clock.next_tick = 0.;
                    clock.failed_walk = None;
                    continue;
                }
                let _ = game.sync_resident_package_at(actor, time.calendar, time.game_time);
                *linked_hash = compute_linked_hash(game);
                clock.failed_walk = None;
            }
            DeferredStep::Walk {
                package,
                seconds,
                speed,
                clear_failed_walk,
                time,
                activation,
            } => {
                if clear_failed_walk {
                    clock.failed_walk = None;
                }
                let (live_pkg, live_gen) = game.extra.get(&actor).map_or((None, 0), |e| {
                    (e.current_package, e.package_activation_gen)
                });
                let Some(pkg) = package.or(live_pkg) else {
                    continue;
                };
                let switched_away = package.is_some()
                    && (live_pkg != Some(pkg)
                        || activation.is_some_and(|s| s.activation_gen != live_gen));
                if settle_walk_step(
                    game,
                    grid,
                    nav,
                    actor,
                    speed,
                    pkg,
                    seconds,
                    time,
                    activation,
                    switched_away,
                    &mut prior_state,
                    &mut last_settled_goal_met_at,
                    grid_gen,
                    linked_hash,
                    clock,
                ) {
                    any_moved = true;
                }
            }
        }
    }
    any_moved
}

#[allow(clippy::too_many_arguments)]
fn settle_walk_step(
    game: &mut Game<'_>,
    grid: Option<&PathGrids>,
    nav: &NavGraph,
    actor: FormId,
    speed: f32,
    package: FormId,
    seconds: f32,
    time: TimeSnapshot,
    activation: Option<ActivationSnapshot>,
    switched_away: bool,
    prior_state: &mut Option<(FormId, u64, bool, bool, Option<AiPhase>)>,
    last_settled_goal_met_at: &mut Option<f64>,
    grid_gen: u64,
    linked_hash: &mut u64,
    clock: &mut Progress,
) -> bool {
    let Some(grid) = grid else {
        return false;
    };
    if !eligible(game, actor)
        || !speed.is_finite()
        || speed <= 0.
        || !seconds.is_finite()
        || seconds <= 0.
    {
        return false;
    }
    let step_gen = activation.map_or(0, |s| s.activation_gen);
    if switched_away {
        let already_met = prior_state.is_some_and(|(p, gen_id, goal_met, _, _)| {
            p == package && gen_id == step_gen && goal_met
        }) || activation.is_some_and(|s| s.goal_met);
        if already_met {
            return false;
        }
    } else if game
        .extra
        .get(&actor)
        .is_some_and(|e| e.current_package == Some(package) && e.package_goal_met)
    {
        return false;
    }
    let fail_key = failed_walk_key(game, actor, package, *linked_hash, grid_gen);
    if let Some((cached_key, remaining)) = &mut clock.failed_walk {
        if *cached_key == fail_key && *remaining > seconds {
            *remaining -= seconds;
            return false;
        }
        clock.failed_walk = None;
    }

    if !switched_away {
        let outcome = with_time_snapshot(game, time, |game| {
            walk(
                game,
                grid,
                nav,
                actor,
                package,
                speed * seconds,
                *linked_hash,
                grid_gen,
                &mut clock.leg,
            )
        });
        return match outcome {
            Some(true) => {
                sync_unloaded_walk_cell(game, actor, clock);
                *linked_hash = compute_linked_hash(game);
                clock.failed_walk = None;
                true
            }
            Some(false) | None => {
                *linked_hash = compute_linked_hash(game);
                if !game.extra.get(&actor).is_some_and(|e| e.package_goal_met) {
                    let post_key = failed_walk_key(game, actor, package, *linked_hash, grid_gen);
                    clock.failed_walk = Some((post_key, FAILED_WALK_RETRY_SECS));
                }
                false
            }
        };
    }

    // An external caller switched `actor` to another package (or reactivated the same
    // FormID under a newer `package_activation_gen`) while this earlier activation's
    // deferred walk had not yet settled. Temporarily evaluate the prior walk under its
    // exact recorded activation state and `TimeSnapshot` (calendar + `game.time`) so
    // `arrive()`'s active-package guard stays intact while `Game::package_goal_met`,
    // `package_goal_met_at`, location doors, and `OnPackageDone` fire identically to
    // unbounded service, then restore the live activation state cleanly uncontaminated.
    let saved = game.extra.get(&actor).map(|e| {
        (
            e.current_package,
            e.script_package,
            e.package_activation_gen,
            e.package_goal_met,
            e.package_goal_met_at,
            e.package_reached,
            e.package_invalidated,
            e.package_relocated,
            e.ai_phase,
        )
    });
    let (prior_goal_met, prior_reached, prior_phase) = match *prior_state {
        Some((p, gen_id, gm, reached, phase)) if p == package && gen_id == step_gen => {
            (gm, reached, phase)
        }
        _ => activation.map_or((false, false, None), |s| (s.goal_met, s.reached, s.ai_phase)),
    };
    let activation_goal_met_at = activation.and_then(|s| s.goal_met_at);
    {
        let e = game.extra.entry(actor).or_default();
        e.current_package = Some(package);
        e.package_activation_gen = step_gen;
        e.package_goal_met = prior_goal_met;
        e.package_goal_met_at = None;
        e.package_reached = prior_reached;
        e.package_invalidated = false;
        e.package_relocated = false;
        e.ai_phase = prior_phase;
    }
    let outcome = with_time_snapshot(game, time, |game| {
        walk(
            game,
            grid,
            nav,
            actor,
            package,
            speed * seconds,
            *linked_hash,
            grid_gen,
            &mut clock.leg,
        )
    });
    let (after_goal_met, after_reached, after_phase, after_goal_met_at) = game
        .extra
        .get(&actor)
        .map_or((false, false, None, None), |e| {
            (
                e.package_goal_met,
                e.package_reached,
                e.ai_phase,
                e.package_goal_met_at,
            )
        });
    let newly_completed = !prior_goal_met && after_goal_met;
    *prior_state = Some((package, step_gen, after_goal_met, after_reached, after_phase));
    if let Some((
        saved_current,
        saved_script,
        saved_activation_gen,
        saved_goal_met,
        saved_goal_met_at,
        saved_reached,
        saved_invalidated,
        saved_relocated,
        saved_phase,
    )) = saved
    {
        let e = game.extra.entry(actor).or_default();
        e.current_package = saved_current;
        e.script_package = saved_script;
        e.package_activation_gen = saved_activation_gen;
        e.package_goal_met = saved_goal_met;
        // Preserve a genuinely later external completion (`saved_goal_met` or a timestamp
        // written AFTER this deferred activation and NOT by an earlier step in this FIFO),
        // while letting a newly completed deferred arrival supersede stale pre-activation
        // or earlier-FIFO history.
        let external_recorded_newer = saved_goal_met
            || saved_goal_met_at.is_some_and(|saved_t| {
                let same_as_seed = activation_goal_met_at
                    .is_some_and(|seed_t| seed_t.to_bits() == saved_t.to_bits());
                let same_as_earlier_step = last_settled_goal_met_at
                    .is_some_and(|prev_t| prev_t.to_bits() == saved_t.to_bits());
                !same_as_seed && !same_as_earlier_step
            });
        e.package_goal_met_at = if newly_completed && !external_recorded_newer {
            if after_goal_met_at.is_some() {
                *last_settled_goal_met_at = after_goal_met_at;
            }
            after_goal_met_at.or(saved_goal_met_at)
        } else {
            saved_goal_met_at.or(after_goal_met_at)
        };
        e.package_reached = saved_reached;
        e.package_invalidated = saved_invalidated;
        e.package_relocated = saved_relocated;
        e.ai_phase = saved_phase;
    }
    match outcome {
        Some(true) => {
            sync_unloaded_walk_cell(game, actor, clock);
            *linked_hash = compute_linked_hash(game);
            clock.failed_walk = None;
            true
        }
        Some(false) | None => {
            *linked_hash = compute_linked_hash(game);
            if !after_goal_met {
                let post_key = failed_walk_key(game, actor, package, *linked_hash, grid_gen);
                clock.failed_walk = Some((post_key, FAILED_WALK_RETRY_SECS));
            }
            false
        }
    }
}

fn eligible_base(game: &Game<'_>, actor: FormId) -> bool {
    !game.oblivion_scripts.companion_arrivals.contains_key(&actor)
        && game.present(actor)
        && nvf_play::activate::mounted_oblivion_horse_id(game) != Some(actor.0)
        && !game.unloaded_without_low_level(actor)
        && !game.ai_off(actor)
        && !game.waits(actor)
        && !game.is_dead(actor)
        && !game.starts_dead(actor)
        && !game.is_immobile(actor)
        && !game.is_out_cold(actor)
        && !game.paralysis_holds(actor)
        && !game.oblivion_world.dlc.staff.frozen_actors.contains(&actor)
        && !game.awareness.state(actor).in_combat()
        && game.combat_target_of(actor).is_none()
        && game.dialogue_actor() != Some(actor)
        && !game.is_teammate(actor)
        && !game.extra.get(&actor).is_some_and(|e| e.restrained)
}

fn eligible(game: &Game<'_>, actor: FormId) -> bool {
    eligible_base(game, actor)
        && !game.extra.get(&actor).is_some_and(|e| e.low_trip.is_some())
}

/// Behind-loading-screen bound placement may hand off an unloaded resident with an
/// active `low_trip` once full authorized portal and `PGRD` connectivity into the
/// newly loaded destination cell is proved; `low_trip` is cleared strictly on commit
/// so refused or failed placements leave any in-progress low trip untouched [design].
fn eligible_for_bound_placement(game: &Game<'_>, actor: FormId) -> bool {
    eligible_base(game, actor)
}

/// Resolves the cells a package's locations lie in (`NearReference` / `InCell`).
///
/// In TES4 Oblivion (`is_oblivion == true`), exterior persistent `NearReference` markers
/// use their live world-grid cell via `RefTable::exterior_cell_at`; in sibling games
/// (Fallout/TTW, `is_oblivion == false`), the reference's stored `p.cell` is preserved
/// unchanged [design].
pub fn package_location_cells(
    def: &fnv_game::package::PackageDef,
    refs: &fnv_sim::refs::RefTable,
    is_oblivion: bool,
) -> Vec<FormId> {
    [def.location, def.location2]
        .into_iter()
        .flatten()
        .filter_map(|l| match l.kind {
            LocationKind::NearReference(Some(r)) => refs.get(r).and_then(|p| {
                p.cell.map(|c| {
                    if is_oblivion {
                        refs.exterior_cell_at(c, p.pos).unwrap_or(c)
                    } else {
                        c
                    }
                })
            }),
            LocationKind::InCell(Some(c)) => Some(c),
            _ => None,
        })
        .collect()
}

/// Hourly processing for the host's existing resident set, including far script ticks.
pub fn pass_hour(
    game: &mut Game<'_>,
    grid: Option<&PathGrids>,
    nav: &NavGraph,
    residents: impl IntoIterator<Item = (FormId, f32, bool, bool)>,
    seconds: f32,
) -> usize {
    if !game.is_oblivion() || !seconds.is_finite() || seconds <= 0. {
        return 0;
    }
    let mut walked = 0;
    for (actor, speed, far, held) in residents {
        if actor == FormId::PLAYER_REF || game.unloaded_without_low_level(actor)
            || nvf_play::activate::mounted_oblivion_horse_id(game) == Some(actor.0) {
            continue;
        }
        if far {
            game.run_far_frame(actor);
        }
        let Some(grid) = grid else { continue };
        if held
            || !speed.is_finite()
            || speed <= 0.
            || !game.present(actor)
            || game.ai_off(actor)
            || game.waits(actor)
            || game.is_dead(actor)
            || game.is_out_cold(actor)
            || game.awareness.state(actor).in_combat()
            || game
                .extra
                .get(&actor)
                .is_some_and(|e| e.restrained || e.low_trip.is_some() || e.package_goal_met)
        {
            continue;
        }
        // choose_packages_now covers already running and loaded residents.
        let package = game
            .extra
            .get(&actor)
            .and_then(|e| e.current_package)
            .or_else(|| game.update_package(actor));
        if let Some(pkg) = package {
            let linked_hash = compute_linked_hash(game);
            let grid_gen = grid.toggle_generation();
            walked += usize::from(
                walk(
                    game,
                    grid,
                    nav,
                    actor,
                    pkg,
                    speed * seconds,
                    linked_hash,
                    grid_gen,
                    &mut None,
                )
                .unwrap_or(false),
            );
        }
    }
    walked
}

fn pose(game: &Game<'_>, id: FormId) -> Option<(FormId, [f32; 3])> {
    let pos = game
        .world
        .peek(id)
        .map(|s| s.pos)
        .or_else(|| game.world.placed.get(id).map(|p| p.pos))?;
    pos.iter()
        .all(|n| n.is_finite())
        .then_some((game.cell_of(id)?, pos))
}

/// Continuous packages reach a location without completing the package or
/// synthesizing a use-item, dialogue or cast event.
pub(crate) fn arrived_in_cell(game: &mut Game<'_>, actor: FormId) {
    let Some(pkg) = game.extra.get(&actor).and_then(|e| e.current_package) else {
        return;
    };
    let Some(def) = game.package_def(&pkg) else {
        return;
    };
    if matches!(def.location.map(|l| l.kind), Some(LocationKind::InCell(Some(cell))) if game.cell_of(actor) == Some(cell))
    {
        arrive(game, actor, pkg, def.ty);
    }
}

fn arrive(game: &mut Game<'_>, actor: FormId, pkg: FormId, ty: PackageType) {
    if game.extra.get(&actor).and_then(|e| e.current_package) != Some(pkg) {
        return;
    }
    game.set_ai_phase(actor, Some(AiPhase::There));
    if !ty.has_done_state() || ty == PackageType::Travel {
        game.package_goal_met(actor);
    }
}

fn pos_bits(p: [f32; 3]) -> [u32; 3] {
    [p[0].to_bits(), p[1].to_bits(), p[2].to_bits()]
}

fn is_actor_reference(game: &Game<'_>, r: FormId) -> bool {
    r == FormId::PLAYER_REF
        || game
            .world
            .placed
            .get(r)
            .is_some_and(|p| {
                matches!(&p.sig, b"ACHR" | b"ACRE")
                    || matches!(
                        game.world.forms.sig(p.base).as_ref(),
                        Some(b"NPC_" | b"CREA" | b"LVLC")
                    )
            })
        || game
            .world
            .peek(r)
            .is_some_and(|s| {
                matches!(
                    game.world.forms.sig(s.base).as_ref(),
                    Some(b"NPC_" | b"CREA" | b"LVLC")
                )
            })
}

fn is_deleted_reference(game: &Game<'_>, r: FormId) -> bool {
    game.world.peek(r).is_some_and(|s| s.deleted())
        || game
            .data
            .form_flags
            .get(&r)
            .is_some_and(|f| f & fnv_esm::raw::record_flags::DELETED != 0)
}

fn door_allows_npc_traversal(game: &mut Game<'_>, actor: FormId, door: FormId) -> bool {
    if !game.door_has_activate_block(door) {
        return true;
    }
    matches!(
        game.npc_door(actor, door),
        fnv_game::npc_doors::DoorAnswer::NoBlock | fnv_game::npc_doors::DoorAnswer::Let
    )
}

fn resolve_walk_location(
    game: &Game<'_>,
    actor: FormId,
    pkg: FormId,
) -> Option<(PackageType, FormId, Option<[f32; 3]>, f32)> {
    let def = game.package_def(&pkg)?;
    let ty = def.ty;
    if let Some(marker) = game.player_meeting_marker(def) {
        if !game.present(marker) { return None; }
        let (cell, pos) = pose(game, marker)?;
        return Some((ty, cell, Some(pos), crate::ai::WAYPOINT_ARRIVAL_RADIUS));
    }
    if ty == PackageType::Find {
        let target = game.find_actor_goal(actor, def)?;
        let (cell, pos) = pose(game, target)?;
        let radius = (def.target?.count_distance as f32).max(crate::ai::WAYPOINT_ARRIVAL_RADIUS);
        return Some((ty, cell, Some(pos), radius));
    }
    let escort_leash = if ty == PackageType::Escort {
        if game.extra.get(&actor).and_then(|e| e.current_package) != Some(pkg) {
            return None;
        }
        Some(game.oblivion_live_escort_player_leash_peek(actor)?)
    } else {
        None
    };
    if escort_leash.is_none()
        && !matches!(
            ty,
            PackageType::Wander
                | PackageType::Travel
                | PackageType::Eat
                | PackageType::Sleep
                | PackageType::UseItemAt
        )
    {
        return None;
    }
    // Undrawn UseItemAt walks to PLDT only when its base selector resolves.
    // Hand off the actual action to the loaded, collision-checked consumer.
    if ty == PackageType::UseItemAt
        && matches!(def.target.map(|t| t.kind), Some(fnv_game::package::TargetKind::ObjectId(Some(b))) if game.world.forms.sig(b) == Some(*b"CONT"))
    {
        game.package_interaction_target_in(&game.world, actor, def)?;
    }
    let loc = def.location?;
    let (cell, point) = match loc.kind {
        LocationKind::InCell(Some(c)) => (c, None),
        LocationKind::NearEditor => {
            let r = game.world.placed.get(actor)?;
            (r.cell?, Some(r.pos))
        }
        LocationKind::NearLinked => {
            let r = game.linked_ref(actor)?;
            if is_deleted_reference(game, r) || (is_actor_reference(game, r) && !game.present(r)) {
                return None;
            }
            let (c, p) = pose(game, r)?;
            (c, Some(p))
        }
        LocationKind::NearReference(Some(r)) => {
            if is_deleted_reference(game, r) || (is_actor_reference(game, r) && !game.present(r)) {
                return None;
            }
            let (c, p) = pose(game, r)?;
            (c, Some(p))
        }
        _ => return None,
    };
    let radius = crate::ai::travel_point_radius(game, def)
        .unwrap_or_else(|| (loc.radius as f32).max(crate::ai::WAYPOINT_ARRIVAL_RADIUS));
    // An off-screen Escort targeting the player only relocates/walks to its destination
    // when the player is already in the destination space within the authored leash or
    // destination radius (never accepting a far same-cell player or silently expanding
    // small leashes across cells) [design].
    if let Some(leash) = escort_leash {
        let (p_cell, p_pos) = pose(game, FormId::PLAYER_REF)?;
        if cell_space(game, p_cell.0) != cell_space(game, cell.0) {
            return None;
        }
        let at_dest = match point {
            Some(pt) => distance(p_pos, pt) <= leash.max(radius),
            None => p_cell == cell,
        };
        if !at_dest {
            return None;
        }
    }
    Some((ty, cell, point, radius))
}

fn compute_linked_hash(game: &Game<'_>) -> u64 {
    let mut linked_hash = 0xcbf2_9ce4_8422_2325u64;
    for (&r, &on) in &game.oblivion_scripts.linked_pathpoints_enabled {
        linked_hash ^= (u64::from(r.0) << 1) | u64::from(on);
        linked_hash = linked_hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    linked_hash
}

fn failed_walk_key(
    game: &Game<'_>,
    actor: FormId,
    pkg: FormId,
    linked_hash: u64,
    grid_gen: u64,
) -> FailedWalkKey {
    let (actor_cell, actor_pos) = match pose(game, actor) {
        Some((c, p)) => (Some(c), Some(pos_bits(p))),
        None => (game.cell_of(actor), None),
    };
    let (dest_cell, dest_pos) = match resolve_walk_location(game, actor, pkg) {
        Some((_, c, p, _)) => (Some(c), p.map(pos_bits)),
        None => (None, None),
    };
    let mut refused = game.refused_doors(actor);
    refused.sort_unstable();
    let mut refused_hash = 0xcbf2_9ce4_8422_2325u64;
    for d in refused {
        refused_hash ^= u64::from(d);
        refused_hash = refused_hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    let mut keys_hash = 0u64;
    let mut key_count = 0u64;
    if let Ok(inv) = game.world.inspect_inventory(actor) {
        for (item, count) in inv.iter() {
            if count > 0 && game.world.forms.sig(item) == Some(*b"KEYM") {
                let mix = u64::from(item.0)
                    .wrapping_mul(0x9e37_79b9_7f4a_7c15)
                    .rotate_left(13);
                keys_hash = keys_hash.wrapping_add(mix);
                key_count += 1;
            }
        }
    }
    keys_hash ^= key_count.rotate_left(29);
    FailedWalkKey {
        pkg,
        actor_cell,
        actor_pos,
        dest_cell,
        dest_pos,
        lock_serial: game.world.lock_serial(),
        presence_serial: game.world.presence_serial(),
        refused_hash,
        keys_hash,
        linked_hash,
        grid_gen,
    }
}

#[allow(clippy::too_many_arguments)]
fn walk(
    game: &mut Game<'_>,
    grid: &PathGrids,
    nav: &NavGraph,
    actor: FormId,
    pkg: FormId,
    mut budget: f32,
    linked_hash: u64,
    grid_gen: u64,
    leg: &mut Option<LocalLeg>,
) -> Option<bool> {
    let (ty, cell, point, radius) = resolve_walk_location(game, actor, pkg)?;
    let (mut current, mut pos) = pose(game, actor)?;
    let dest = cell_space(game, cell.0);
    let mut at = Place {
        space: cell_space(game, current.0),
        pos,
    };
    let mut heading = game.world.get(actor).ok()?.rot[2];
    if ty == PackageType::Find && at.space == dest && distance(pos, point?) <= radius {
        // Only the interaction controller can finish a Find.
        return Some(false);
    }
    if current == cell && point.is_none_or(|goal| distance(goal, pos) <= radius) {
        arrive(game, actor, pkg, ty);
        return Some(false);
    }
    if !budget.is_finite() || budget <= 0. {
        return None;
    }
    let _ = game.world.inventory_mut(actor);
    // [design] Probe topology, validate every candidate against live state, then
    // retry without a refused exit. Never use the permissive policy to cross.
    let mut params = PathParams {
        open_locked: true,
        refused_doors: game.refused_doors(actor),
        ..Default::default()
    };
    let local = PathParams {
        doors: false,
        ..Default::default()
    };
    let goal = Place {
        space: dest,
        pos: point.unwrap_or(pos),
    };
    let mut moved = false;
    let mut crossed = false;
    let mut reached = false;
    for _ in 0..16 {
        let edge = if at.space == dest {
            None
        } else {
            // A later inaccessible destination must not undo a verified exit.
            let Some(chain) = crate::navmesh::find_portal_chain(grid, nav, at, goal, &params)
            else {
                break;
            };
            let (next, door) = *chain.first()?;
            let id = FormId(door.door);
            let tp = game.world.placed.get(id)?.teleport?;
            // Route discovery is 100% pure: check locks, presence, and parent flags only.
            // `OnActivate` door scripts run strictly when the actor actually reaches `door`
            // with movement budget to cross it.
            if accessible_exit(game, actor, id, at.space).is_none()
                || game.parent_activate_only(tp.door)
                || tp.door.0 != door.to_door
            {
                params.refused_doors.push(door.door);
                continue;
            }
            let landing = game.world.placed.teleport_cell(&tp)?;
            if cell_space(game, landing.0) != next {
                return None;
            }
            Some((door, landing, tp))
        };
        let end = match edge {
            Some((door, _, _)) => door.door_at?,
            None if point.is_none() => {
                reached = current == cell;
                break;
            }
            None => point?,
        };
        let to = Place {
            space: at.space,
            pos: end,
        };
        let mut points = if let Some(saved) = leg.take().filter(|l| {
            l.package == pkg
                && l.from == at
                && l.to == to
                && l.linked_hash == linked_hash
                && l.grid_gen == grid_gen
        }) {
            saved.points
        } else {
            let Ok(path) = grid.route(at, to, &local, nav) else {
                if let Some((door, _, _)) = edge {
                    params.refused_doors.push(door.door);
                    continue;
                }
                break;
            };
            path.legs
                .into_iter()
                .next()?
                .points
                .into_iter()
                .skip(1)
                .collect()
        };
        while let Some(&p) = points.front() {
            let len = distance(pos, p);
            if !len.is_finite() {
                return None;
            }
            // Stop on the verified final segment at PTDT distance. A Find
            // approaches a live actor, never the exact centre of their body.
            if ty == PackageType::Find && edge.is_none() && p == end && len <= budget + radius {
                if len > radius {
                    pos = std::array::from_fn(|i| p[i] + (pos[i] - p[i]) * (radius / len));
                    moved = true;
                }
                break;
            }
            if len > budget {
                // Stop along the verified segment. Do not cross its door yet.
                if budget > 0. {
                    pos = std::array::from_fn(|i| pos[i] + (p[i] - pos[i]) * (budget / len));
                    moved = true;
                }
                *leg = Some(LocalLeg {
                    package: pkg,
                    linked_hash,
                    grid_gen,
                    from: Place {
                        space: at.space,
                        pos,
                    },
                    to,
                    points,
                });
                break;
            }
            points.pop_front();
            budget -= len;
            moved |= len > 0.;
            pos = p;
        }
        if pos != end {
            break;
        }
        if let Some((door, landing, tp)) = edge {
            let id = FormId(door.door);
            // Re-verify pure door authority at the moment of crossing, then persist any
            // verified prior-hop movement before evaluating an `OnActivate` block so the
            // script observes the actor's authoritative cell/position and earlier hops
            // are never lost on refusal or script mutation (`H1`).
            if accessible_exit(game, actor, id, at.space) != Some(landing.0)
                || game.parent_activate_only(tp.door)
            {
                params.refused_doors.push(door.door);
                continue;
            }
            if game.door_has_activate_block(id) {
                if moved {
                    if let Space::World(w) = at.space {
                        current = game.world.placed.world_cell_at(FormId(w), pos)?;
                    }
                    game.set_ai_phase(actor, Some(AiPhase::Travelling));
                    game.set_actor_place(actor, Some(current), pos, heading)
                        .ok()?;
                    game.moved.insert(actor);
                    if crossed {
                        game.teleported.insert(actor);
                    }
                }
                let pre_pose = (current, pos);
                let allowed = door_allows_npc_traversal(game, actor, id);
                let post_pose = pose(game, actor);
                let script_moved_actor = post_pose.is_none_or(|(c, p)| {
                    c != pre_pose.0 || distance(p, pre_pose.1) > 1e-3
                });
                let goal_unchanged = resolve_walk_location(game, actor, pkg).is_some_and(
                    |(new_ty, new_cell, new_point, new_radius)| {
                        new_ty == ty
                            && new_cell == cell
                            && (new_radius - radius).abs() <= 1e-3
                            && match (point, new_point) {
                                (Some(a), Some(b)) => distance(a, b) <= 1e-3,
                                (None, None) => true,
                                _ => false,
                            }
                    },
                );
                if !eligible(game, actor)
                    || game.extra.get(&actor).and_then(|e| e.current_package) != Some(pkg)
                    || script_moved_actor
                    || !goal_unchanged
                {
                    return Some(moved);
                }
                if !allowed
                    || accessible_exit(game, actor, id, at.space) != Some(landing.0)
                    || game.parent_activate_only(tp.door)
                {
                    params.refused_doors.push(door.door);
                    continue;
                }
            }
            current = landing;
            pos = tp.pos;
            heading = tp.rot[2];
            at = Place {
                space: cell_space(game, current.0),
                pos,
            };
            crossed = true;
            moved = true;
        } else {
            current = cell;
            reached = true;
            break;
        }
    }
    if !moved {
        return Some(false);
    }
    if let Space::World(w) = at.space {
        current = game.world.placed.world_cell_at(FormId(w), pos)?;
    }
    game.set_ai_phase(actor, Some(AiPhase::Travelling));
    game.set_actor_place(actor, Some(current), pos, heading)
        .ok()?;
    game.moved.insert(actor);
    if crossed {
        game.teleported.insert(actor);
    }
    if reached {
        arrive(game, actor, pkg, ty);
    }
    Some(true)
}

fn distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1]).hypot(a[2] - b[2])
}

/// Summary of an off-screen Oblivion resident placed at its active package's loaded
/// destination behind a loading screen ([`place_bound_resident`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BoundPlacement {
    pub package: FormId,
    pub from_cell: FormId,
    pub from_pos: [f32; 3],
    pub to_cell: FormId,
    pub to_pos: [f32; 3],
    pub hops: usize,
}

fn placed_on_an_actor(game: &Game<'_>, actor: FormId, pkg: FormId) -> bool {
    let Some(def) = game.package_def(&pkg) else {
        return true;
    };
    if def.ty == PackageType::Find {
        return true;
    }
    match def.location.map(|l| l.kind) {
        Some(LocationKind::NearReference(Some(r))) => is_actor_reference(game, r),
        Some(LocationKind::NearLinked) => game
            .linked_ref(actor)
            .is_some_and(|r| is_actor_reference(game, r)),
        _ => false,
    }
}

/// Whether `grid` proves a directed PGRD path from `from` to `to` within a single space
/// without crossing doors. Never treats an absent space grid or a capped `TooFar` search
/// as proved connectivity [design].
fn local_space_reachable(grid: &PathGrids, _nav: &NavGraph, from: Place, to: Place) -> bool {
    let max_expanded = if matches!(from.space, Space::World(_)) {
        25_000
    } else {
        PathParams::default().max_expanded
    };
    grid.is_locally_reachable(from, to, max_expanded)
}

/// Maximum PGRD snap radius used strictly for behind-loading-screen bound placement
/// onto a `FURN` (`PLDT` `NearReference` / `NearLinked`) destination, matching real
/// 2006 Oblivion furniture placements on daises, thrones, and chapel pews (493/513
/// `FURN` `PLDT` targets in `Oblivion.esm` exceed `48 u`, max `270.8 u`; `288 u` =
/// 6× `WAYPOINT_ARRIVAL_RADIUS`) while keeping non-`FURN` targets fail-closed at their
/// authored radius [design].
const FURN_BOUND_SNAP_RADIUS: f32 = 288.0;

fn is_furniture_destination(game: &Game<'_>, actor: FormId, pkg: FormId) -> bool {
    let Some(def) = game.package_def(&pkg) else {
        return false;
    };
    if def.ty == PackageType::Find || game.player_meeting_marker(def).is_some() {
        return false;
    }
    let target_ref = match def.location.map(|l| l.kind) {
        Some(LocationKind::NearReference(Some(r))) => r,
        Some(LocationKind::NearLinked) => match game.linked_ref(actor) {
            Some(r) => r,
            None => return false,
        },
        _ => return false,
    };
    let Some(base) = game
        .world
        .peek(target_ref)
        .map(|s| s.base)
        .or_else(|| game.world.placed.get(target_ref).map(|p| p.base))
    else {
        return false;
    };
    game.world.forms.sig(base) == Some(*b"FURN")
}

fn bound_point_snap_radius(game: &Game<'_>, actor: FormId, pkg: FormId, radius: f32) -> f32 {
    let base = radius.max(crate::ai::WAYPOINT_ARRIVAL_RADIUS);
    if is_furniture_destination(game, actor, pkg) {
        base.max(FURN_BOUND_SNAP_RADIUS)
    } else {
        base
    }
}

/// Places an unloaded, out-of-sight Oblivion resident at its active package's destination
/// in a currently loaded cell once a real, authorized, unlocked/keyed/owned and
/// script-permitted portal chain AND supported final destination pose have been proved via
/// [`PathGrids`] and live [`Game`] state [design].
///
/// Never moves an actor that is dead, disabled (direct or `XESP` enable-parent), waiting,
/// in combat, AI-off, `NoLowLevelProcessing`, already in a loaded cell, missing a loaded
/// supported destination, or blocked behind a locked/script-refused/disconnected/uncertain
/// door or graph leg. Never runs speculative door scripts before connectivity and final
/// pose are proved, and re-verifies every remaining hop against post-script state.
pub fn place_bound_resident(
    game: &mut Game<'_>,
    grid: &PathGrids,
    nav: &NavGraph,
    actor: FormId,
) -> Option<BoundPlacement> {
    if !game.is_oblivion() || !game.runs_packages() || actor == FormId::PLAYER_REF {
        return None;
    }
    if !eligible_for_bound_placement(game, actor) {
        return None;
    }
    let (from_cell, from_pos) = pose(game, actor)?;
    // Never teleport an actor already standing in a loaded cell.
    if game.loaded_cells.contains(&from_cell) {
        return None;
    }
    let mut pkg = game.sync_resident_package(actor)?;
    // If an older save left this unloaded resident holding an unfinished same-cell local
    // Travel package (e.g. a Must Complete room errand whose target is right in `from_cell`)
    // while a higher-priority package leads into the loaded cell, let it finish that
    // legitimate same-cell walk first so OnPackageDone scripts run normally before
    // re-evaluating. Never bypass a hold whose goal cannot genuinely be reached!
    if game.extra.get(&actor).is_none_or(|e| e.low_trip.is_none())
        && resolve_walk_location(game, actor, pkg)
            .is_some_and(|(ty, c, _, _)| ty == PackageType::Travel && c == from_cell)
        && game.package_held(actor).is_some()
    {
        let linked_hash = compute_linked_hash(game);
        let grid_gen = grid.toggle_generation();
        let _ = walk(game, grid, nav, actor, pkg, 4096.0, linked_hash, grid_gen, &mut None);
        if !eligible_for_bound_placement(game, actor) {
            return None;
        }
        pkg = game.sync_resident_package(actor)?;
    }
    if game.extra.get(&actor).is_some_and(|e| e.package_goal_met)
        || placed_on_an_actor(game, actor, pkg)
    {
        return None;
    }
    let (ty, dest_cell, dest_point, radius) = resolve_walk_location(game, actor, pkg)?;
    let snap_radius = bound_point_snap_radius(game, actor, pkg, radius);
    // Require the package's resolved destination cell to be currently loaded.
    let resolved_dest_cell = if let Some(pt) = dest_point {
        game.world
            .placed
            .exterior_cell_at(dest_cell, pt)
            .unwrap_or(dest_cell)
    } else {
        dest_cell
    };
    if !game.loaded_cells.contains(&dest_cell) && !game.loaded_cells.contains(&resolved_dest_cell) {
        return None;
    }
    let (cur_cell, cur_pos) = pose(game, actor)?;
    if game.loaded_cells.contains(&cur_cell) {
        return None;
    }
    let start_space = cell_space(game, cur_cell.0);
    let dest_space = cell_space(game, resolved_dest_cell.0);
    if !grid.has_space_pgrd(start_space) || !grid.has_space_pgrd(dest_space) {
        return None;
    }
    // Validate supported connected destination pose inside a loaded cell BEFORE running
    // any door scripts (never falling back to an unsupported raw marker).
    let validated_point_pose = if let Some(pt) = dest_point {
        let snapped = grid
            .nearest_connected_in_space_matching(
                Place {
                    space: dest_space,
                    pos: pt,
                },
                snap_radius,
                |pos| match dest_space {
                    Space::World(w) => game
                        .world
                        .placed
                        .world_cell_at(FormId(w), pos)
                        .is_some_and(|c| game.loaded_cells.contains(&c)),
                    Space::Interior(c) => game.loaded_cells.contains(&FormId(c)),
                },
            )
            .map(|p| p.pos)?;
        let cell = match dest_space {
            Space::World(w) => game.world.placed.world_cell_at(FormId(w), snapped)?,
            Space::Interior(c) => FormId(c),
        };
        if !game.loaded_cells.contains(&cell) {
            return None;
        }
        let h = game.world.peek(actor).map_or(0.0, |s| s.rot[2]);
        Some((cell, snapped, h))
    } else {
        None
    };
    let dest_pos = validated_point_pose.map_or(cur_pos, |(_, p, _)| p);
    let _ = game.world.inventory_mut(actor);
    let mut params = PathParams {
        open_locked: true,
        refused_doors: game.refused_doors(actor),
        ..Default::default()
    };
    let start_place = Place {
        space: start_space,
        pos: cur_pos,
    };
    let goal_place = Place {
        space: dest_space,
        pos: dest_pos,
    };

    let mut verified_hops = 0usize;
    let final_pose: (FormId, [f32; 3], f32) = if start_space == dest_space {
        let (to_cell, to_pos, heading) = validated_point_pose?;
        if !local_space_reachable(grid, nav, start_place, Place { space: dest_space, pos: to_pos }) {
            return None;
        }
        (to_cell, to_pos, heading)
    } else {
        let mut chosen_pose: Option<(FormId, [f32; 3], f32)> = None;
        for _ in 0..16 {
            let chain =
                crate::navmesh::find_portal_chain(grid, nav, start_place, goal_place, &params)?;
            if chain.is_empty() {
                return None;
            }
            let mut cursor = start_place;
            let mut failed_door: Option<u32> = None;
            let mut last_landing: Option<(FormId, [f32; 3], f32)> = None;
            let mut hop_plan: Vec<(Space, FormId, FormId, FormId)> = Vec::with_capacity(chain.len());
            // Pass 1 (100% pure): verify locks, presence, parent flags, and proved PGRD
            // connectivity across EVERY hop AND the final pose BEFORE running any scripts.
            for &(next_space, door) in &chain {
                let id = FormId(door.door);
                let Some(dep) = door.door_at else {
                    failed_door = Some(door.door);
                    break;
                };
                let Some(tp) = game.world.placed.get(id).and_then(|r| r.teleport) else {
                    failed_door = Some(door.door);
                    break;
                };
                if accessible_exit(game, actor, id, cursor.space).is_none()
                    || game.parent_activate_only(tp.door)
                    || tp.door.0 != door.to_door
                {
                    failed_door = Some(door.door);
                    break;
                }
                let Some(landing_cell) = game.world.placed.teleport_cell(&tp) else {
                    failed_door = Some(door.door);
                    break;
                };
                if cell_space(game, landing_cell.0) != next_space {
                    failed_door = Some(door.door);
                    break;
                }
                if !local_space_reachable(
                    grid,
                    nav,
                    cursor,
                    Place {
                        space: cursor.space,
                        pos: dep,
                    },
                ) {
                    failed_door = Some(door.door);
                    break;
                }
                hop_plan.push((cursor.space, id, tp.door, landing_cell));
                cursor = Place {
                    space: next_space,
                    pos: tp.pos,
                };
                last_landing = Some((landing_cell, tp.pos, tp.rot[2]));
            }
            if let Some(bad) = failed_door {
                if !params.refused_doors.contains(&bad) {
                    params.refused_doors.push(bad);
                }
                continue;
            }
            let candidate_pose = if let Some((to_cell, to_pos, heading)) = validated_point_pose {
                if !local_space_reachable(
                    grid,
                    nav,
                    cursor,
                    Place {
                        space: dest_space,
                        pos: to_pos,
                    },
                ) {
                    if let Some(&(_, last_door)) = chain.last() {
                        if !params.refused_doors.contains(&last_door.door) {
                            params.refused_doors.push(last_door.door);
                        }
                        continue;
                    }
                    return None;
                }
                (to_cell, to_pos, heading)
            } else if let Some((landing_cell, lp, lh)) = last_landing {
                let landing_supported = game.loaded_cells.contains(&landing_cell)
                    && grid
                        .nearest_connected_in_space(
                            Place {
                                space: dest_space,
                                pos: lp,
                            },
                            crate::ai::WAYPOINT_ARRIVAL_RADIUS,
                        )
                        .is_some();
                if !landing_supported {
                    if let Some(&(_, last_door)) = chain.last() {
                        if !params.refused_doors.contains(&last_door.door) {
                            params.refused_doors.push(last_door.door);
                        }
                        continue;
                    }
                    return None;
                }
                (landing_cell, lp, lh)
            } else {
                return None;
            };

            // Pass 2: walk the proved chain hop-by-hop, re-verifying every remaining hop
            // against live post-script state without re-running earlier scripts, and
            // aborting immediately if a script moves the actor or the resolved goal (`H2`).
            let post_script_context_unchanged = |game: &Game<'_>| -> bool {
                if !eligible_for_bound_placement(game, actor)
                    || game.extra.get(&actor).and_then(|e| e.current_package) != Some(pkg)
                {
                    return false;
                }
                let Some((live_cell, live_pos)) = pose(game, actor) else {
                    return false;
                };
                if live_cell != cur_cell
                    || distance(live_pos, cur_pos) > 1e-3
                    || game.loaded_cells.contains(&live_cell)
                {
                    return false;
                }
                let Some((post_ty, post_dest_cell, post_dest_point, post_radius)) =
                    resolve_walk_location(game, actor, pkg)
                else {
                    return false;
                };
                if post_ty != ty
                    || (post_radius - radius).abs() > 1e-3
                    || (bound_point_snap_radius(game, actor, pkg, post_radius) - snap_radius).abs()
                        > 1e-3
                {
                    return false;
                }
                let post_resolved_cell = post_dest_point
                    .and_then(|pt| game.world.placed.exterior_cell_at(post_dest_cell, pt))
                    .unwrap_or(post_dest_cell);
                if post_resolved_cell != resolved_dest_cell {
                    return false;
                }
                match (dest_point, post_dest_point) {
                    (Some(a), Some(b)) => distance(a, b) <= 1e-3,
                    (None, None) => true,
                    _ => false,
                }
            };
            let mut any_script_ran = false;
            for &(hop_space, id, tp_door, expected_landing) in &hop_plan {
                if any_script_ran {
                    let still_valid = accessible_exit(game, actor, id, hop_space)
                        == Some(expected_landing.0)
                        && !game.parent_activate_only(tp_door)
                        && game
                            .world
                            .placed
                            .get(id)
                            .and_then(|r| r.teleport)
                            .is_some_and(|tp| tp.door == tp_door);
                    if !still_valid {
                        failed_door = Some(id.0);
                        break;
                    }
                }
                if game.door_has_activate_block(id) {
                    any_script_ran = true;
                    let allowed = door_allows_npc_traversal(game, actor, id);
                    // Re-verify live actor eligibility, pose, package ownership, and live
                    // resolved goal immediately after running the script.
                    if !post_script_context_unchanged(game) {
                        return None;
                    }
                    let own_still_valid = accessible_exit(game, actor, id, hop_space)
                        == Some(expected_landing.0)
                        && !game.parent_activate_only(tp_door);
                    if !allowed || !own_still_valid {
                        failed_door = Some(id.0);
                        break;
                    }
                }
            }
            if let Some(bad) = failed_door {
                if !params.refused_doors.contains(&bad) {
                    params.refused_doors.push(bad);
                }
                continue;
            }
            if any_script_ran && !post_script_context_unchanged(game) {
                return None;
            }
            verified_hops = chain.len();
            chosen_pose = Some(candidate_pose);
            break;
        }
        chosen_pose?
    };

    // Re-check eligibility, live actor pose, live package ownership, live resolved goal,
    // and loaded destination before committing the placement.
    let (to_cell, to_pos, heading) = final_pose;
    let live_goal_ok = resolve_walk_location(game, actor, pkg).is_some_and(
        |(post_ty, post_dest_cell, post_dest_point, post_radius)| {
            let post_resolved_cell = post_dest_point
                .and_then(|pt| game.world.placed.exterior_cell_at(post_dest_cell, pt))
                .unwrap_or(post_dest_cell);
            post_ty == ty
                && post_resolved_cell == resolved_dest_cell
                && (post_radius - radius).abs() <= 1e-3
                && (bound_point_snap_radius(game, actor, pkg, post_radius) - snap_radius).abs()
                    <= 1e-3
                && match (dest_point, post_dest_point) {
                    (Some(a), Some(b)) => distance(a, b) <= 1e-3,
                    (None, None) => true,
                    _ => false,
                }
        },
    );
    if !eligible_for_bound_placement(game, actor)
        || game.extra.get(&actor).and_then(|e| e.current_package) != Some(pkg)
        || pose(game, actor)
            .is_none_or(|(c, p)| c != cur_cell || distance(p, cur_pos) > 1e-3)
        || !live_goal_ok
        || !game.loaded_cells.contains(&to_cell)
    {
        return None;
    }
    game.set_actor_place(actor, Some(to_cell), to_pos, heading)
        .ok()?;
    if let Some(e) = game.extra.get_mut(&actor) {
        e.low_trip = None;
    }
    game.moved.insert(actor);
    game.teleported.insert(actor);
    arrive(game, actor, pkg, ty);
    Some(BoundPlacement {
        package: pkg,
        from_cell,
        from_pos,
        to_cell,
        to_pos,
        hops: verified_hops,
    })
}
/// Refresh authored load-door costs after script or package lock changes.
/// Keep the same single source leaf used by World::lock_source and B146.
pub fn sync_portal_locks(
    game: &Game<'_>,
    grid: &PathGrids,
    nav: &mut NavGraph,
    epoch: u64,
    last: &mut Option<(u64, u64)>,
) {
    let stamp = (epoch, game.world.lock_serial());
    if !game.is_oblivion() || *last == Some(stamp) {
        return;
    }
    let raw = PathParams {
        open_locked: true,
        through_disabled: true,
        ..Default::default()
    };
    let updates: Vec<_> = grid
        .portal_edges(&raw, nav)
        // A one-way XTEL can inherit XLOC from a landing with no outgoing edge.
        .flat_map(|(_, _, edge)| [edge.door, edge.to_door])
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .map(|door| {
            let id = FormId(door);
            let lock = game
                .world
                .lock_of(id)
                .filter(|l| l.locked && game.world.lock_source(id) == id)
                .map(|l| fnv_nav::graph::DoorLock {
                    level: l.level,
                    key: l.key.map(|k| k.0),
                });
            (door, lock)
        })
        .collect();
    for (door, lock) in updates {
        nav.set_door_lock(door, lock);
    }
    *last = Some(stamp);
}

#[cfg(test)]
mod tests {
    use fnv_game::package::flags;
    use fnv_sim::FormId;
    fn sub(tag: &[u8; 4], data: &[u8]) -> Vec<u8> {
        [tag.as_slice(), &(data.len() as u16).to_le_bytes(), data].concat()
    }
    fn rec(tag: &[u8; 4], id: u32, data: &[u8]) -> Vec<u8> {
        [
            tag.as_slice(),
            &(data.len() as u32).to_le_bytes(),
            &[0; 4],
            &id.to_le_bytes(),
            &[0; 4],
            data,
        ]
        .concat()
    }
    fn group(label: [u8; 4], kind: u32, data: &[u8]) -> Vec<u8> {
        [
            b"GRUP".as_slice(),
            &((20 + data.len()) as u32).to_le_bytes(),
            &label,
            &kind.to_le_bytes(),
            &[0; 4],
            data,
        ]
        .concat()
    }
    fn fixture(
        b: u32,
        title: &str,
        patch: bool,
        flags: u32,
        cell: u32,
        hour: u8,
    ) -> fnv_esm::Plugin {
        let mut h = sub(
            b"HEDR",
            &[
                1f32.to_le_bytes(),
                1u32.to_le_bytes(),
                4096u32.to_le_bytes(),
            ]
            .concat(),
        );
        if patch {
            h.extend(sub(b"MAST", b"Shift.esm\0"));
            h.extend(sub(b"DATA", &[0; 8]));
        }
        let mut data = rec(b"TES4", 0, &h);
        if !patch {
            data[8] = 1;
            let mut npc = sub(b"FULL", format!("{title}\0").as_bytes());
            npc.extend(sub(b"PKID", &(b + 2).to_le_bytes()));
            data.extend(group(*b"NPC_", 0, &rec(b"NPC_", b, &npc)));
            data.extend(group(
                *b"DOOR",
                0,
                &rec(b"DOOR", b + 1, &sub(b"FULL", b"Entrance\0")),
            ));
            let mut placed = vec![];
            for id in [b + 3, b + 4, b + 5, b + 6] {
                let mut body = sub(
                    b"NAME",
                    &(if id == b + 3 { b } else { b + 1 }).to_le_bytes(),
                );
                if id != b + 3 {
                    if id != b + 5 {
                        body.extend(sub(b"XOWN", &b.to_le_bytes()));
                    }
                    let mut lock = [0; 12];
                    lock[0] = if id == b + 6 { 100 } else { 12 };
                    body.extend(sub(b"XLOC", &lock));
                }
                body.extend(sub(b"DATA", &[0; 24]));
                placed.extend(rec(if id == b + 3 { b"ACHR" } else { b"REFR" }, id, &body));
            }
            let room = b + 7;
            let mut cells = rec(b"CELL", room, &sub(b"DATA", &[1]));
            cells.extend(group(
                room.to_le_bytes(),
                6,
                &group(room.to_le_bytes(), 9, &placed),
            ));
            cells.extend(rec(b"CELL", b + 8, &sub(b"DATA", &[1])));
            data.extend(group(*b"CELL", 0, &cells));
        }
        let mut body = sub(b"PKDT", &[flags.to_le_bytes(), [5, 0, 0, 0]].concat());
        body.extend(sub(
            b"PLDT",
            &[1u32.to_le_bytes(), cell.to_le_bytes(), [0; 4]].concat(),
        ));
        body.extend(sub(b"PSDT", &[255, 255, 0, hour, 4, 0, 0, 0]));
        let mut packs = rec(b"PACK", b + 2, &body);
        if !patch {
            packs.extend(rec(b"PACK", b + 9, &sub(b"PKDT", &[0, 0, 5, 0])));
        }
        data.extend(group(*b"PACK", 0, &packs));
        fnv_esm::Plugin::parse(
            &data,
            if patch { "Schedule.esp" } else { "Shift.esm" }.into(),
        )
        .unwrap()
    }

    #[test]
    fn t15_package_doors_respect_authority_and_winning_location() {
        for (b, title) in [(4100, "Resident"), (8500, "Vecino")] {
            let actor = FormId(b + 3);
            for patch in [false, true] {
                let mut plugins = vec![fixture(
                    b,
                    title,
                    false,
                    flags::LOCK_DOORS_AT_LOCATION,
                    b + 8,
                    16,
                )];
                if patch {
                    plugins.push(fixture(
                        b,
                        title,
                        true,
                        flags::UNLOCK_DOORS_AT_LOCATION,
                        b + 7,
                        8,
                    ));
                }
                let mut script = nvf_play::script::ScriptState::over_plugins(&plugins);
                let game = &mut script.rt.as_mut().unwrap().game;
                game.cfg.package_interval = Some(1.);
                let pkg = FormId(b + 2);
                assert_eq!(
                    game.package_def(&pkg).unwrap().schedule.hour,
                    if patch { 8 } else { 16 }
                );
                game.extra.entry(actor).or_default().script_package = Some(pkg);
                assert_eq!(game.evaluate_package(actor), Some(pkg));
                assert_eq!(game.world.lock_of(FormId(b + 4)).unwrap().locked, !patch);
                for id in [b + 5, b + 6] {
                    assert!(
                        game.world.lock_of(FormId(id)).unwrap().locked,
                        "unrelated or protected lock {id}"
                    );
                }
            }
        }
    }

    #[test]
    fn t15_start_end_and_location_flags_are_distinct() {
        use fnv_game::ai::AiPhase;
        let base = 6300;
        let actor = FormId(base + 3);
        let door = FormId(base + 4);
        for (bits, unlock, at_end, at_location) in [
            (0x08, false, false, false),
            (0x10, false, true, false),
            (0x20, false, false, true),
            (0x40, true, false, false),
            (0x80, true, true, false),
            (0x100, true, false, true),
        ] {
            let mut script = nvf_play::script::ScriptState::over_plugins(&[fixture(
                base,
                "Visiteur",
                false,
                bits,
                base + 7,
                8,
            )]);
            let g = &mut script.rt.as_mut().unwrap().game;
            g.cfg.package_interval = Some(1.);
            if !unlock {
                g.world.unlock(door).unwrap();
            }
            let pkg = FormId(base + 2);
            g.set_ai_phase(actor, Some(AiPhase::Travelling));
            g.extra.entry(actor).or_default().script_package = Some(pkg);
            assert_eq!(g.evaluate_package(actor), Some(pkg));
            let locked = |g: &fnv_game::Game<'_>| g.world.lock_of(door).unwrap().locked;
            assert_eq!(
                locked(g),
                if at_end || at_location {
                    unlock
                } else {
                    !unlock
                },
                "start {bits:#x}"
            );
            g.set_ai_phase(actor, Some(AiPhase::There));
            assert_eq!(
                locked(g),
                if at_end { unlock } else { !unlock },
                "arrival {bits:#x}"
            );
            g.extra.entry(actor).or_default().script_package = Some(FormId(base + 9));
            g.evaluate_package(actor);
            assert_eq!(locked(g), !unlock, "end {bits:#x}");
            assert_eq!(g.package_door_notes.len(), 1);
            assert!(g.world.lock_of(FormId(base + 5)).unwrap().locked);
            assert!(g.world.lock_of(FormId(base + 6)).unwrap().locked);
        }
    }

    #[test]
    fn t15_absent_cell_does_not_grant_access() {
        let base = 8700;
        let actor = FormId(base + 3);
        let mut script = nvf_play::script::ScriptState::over_plugins(&[fixture(
            base,
            "Guest",
            false,
            flags::UNLOCK_DOORS_AT_LOCATION,
            base + 99,
            9,
        )]);
        let g = &mut script.rt.as_mut().unwrap().game;
        g.cfg.package_interval = Some(1.);
        g.extra.entry(actor).or_default().script_package = Some(FormId(base + 2));
        g.evaluate_package(actor);
        assert!(g.world.lock_of(FormId(base + 4)).unwrap().locked);
        assert_eq!(
            super::pass_hour(
                g,
                Some(&Default::default()),
                &Default::default(),
                [(actor, 100., false, false)],
                120.
            ),
            0
        );
        assert_eq!(g.cell_of(actor), Some(FormId(base + 7)));
    }

    #[test]
    fn t108_delivery_winning_count_and_radius() {
        use crate::ai::*;
        for (b, label, count, radius) in [(2400u32, "Guide", 1i32, 0i32), (8100, "Courrier", 2, 60)] {
            let actor = FormId(b + 3);
            let pkg = FormId(b + 2);
            let cell = b + 7;
            let item = FormId(b + 12);
            let mut h = sub(b"HEDR", &[1f32.to_le_bytes(), 2u32.to_le_bytes(), 4096u32.to_le_bytes()].concat());
            h.extend(sub(b"MAST", b"Shift.esm\0"));
            h.extend(sub(b"DATA", &[0; 8]));
            let mut patch = rec(b"TES4", 0, &h);
            let mut pack = sub(b"PKDT", &[0, 0, 0, 0, 2, 0, 0, 0]);
            pack.extend(sub(b"PLDT", &[[0; 4], (b + 4).to_le_bytes(), radius.to_le_bytes()].concat()));
            pack.extend(sub(b"PTDT", &[1u32.to_le_bytes(), item.0.to_le_bytes(), count.to_le_bytes()].concat()));
            pack.extend(sub(b"PSDT", &[255, 255, 0, 255, 0, 0, 0, 0]));
            patch.extend(group(*b"PACK", 0, &rec(b"PACK", pkg.0, &pack)));
            patch.extend(group(*b"MISC", 0, &rec(b"MISC", item.0, &sub(b"DATA", &[0; 8]))));
            let plugins = [
                fixture(b, label, false, 0, cell, 8),
                fnv_esm::Plugin::parse(&patch, "Delivery.esp".into()).unwrap(),
            ];
            let mut script = nvf_play::script::ScriptState::over_plugins(&plugins);
            let g = &mut script.rt.as_mut().unwrap().game;
            g.set_loaded([FormId(cell)].into_iter().collect());
            g.extra.entry(actor).or_default().current_package = Some(pkg);
            g.world.add_item(actor, item, 3).unwrap();
            let mut npc = OblivionNpcAiState {
                form_id: actor, cell_id: cell, pos: [39., 0., 0.], ..Default::default()
            };
            apply_authoritative_game_sync(&mut npc, Some(pkg), map_package_type(g.package_def(&pkg).unwrap().ty),
                None, Some(cell), Some([0.; 3]), None);
            let mut state = OblivionAiSystemState { player_cell_id: cell, ..Default::default() };
            state.npcs.insert(actor, npc);
            sync_actor_packages(g, &mut state);
            step_oblivion_ai_state(&mut state, 0.006);
            assert_eq!(state.pending_completed_packages.is_empty(), radius == 0);
            for _ in 0..60 {
                if !state.pending_completed_packages.is_empty() { break; }
                step_oblivion_ai_state(&mut state, 0.016);
            }
            let out = consume_pending_ai_outputs(&mut state);
            assert_eq!(out.completed_packages, [(actor, pkg)]);
            commit_tes4_package_activations_typed(g, &mut state, vec![], out.completed_packages);
            finish_tes4_package(g, actor, pkg);
            assert_eq!(g.world.item_count(actor, item).unwrap(), 3 - count);
        }
    }

    #[test]
    fn t49_escort_winning_condition_separation_and_marker_radius() {
        use crate::ai::*;
        for (b, label) in [(2200u32, "Guide"), (8400, "Guia")] {
            let pkg = FormId(b + 2);
            let actor = FormId(b + 3);
            let cell = b + 7;
            for allowed in [false, true] {
                let mut hdr = sub(
                    b"HEDR",
                    &[
                        1f32.to_le_bytes(),
                        1u32.to_le_bytes(),
                        4096u32.to_le_bytes(),
                    ]
                    .concat(),
                );
                hdr.extend(sub(b"MAST", b"Shift.esm\0"));
                hdr.extend(sub(b"DATA", &[0; 8]));
                let mut bytes = rec(b"TES4", 0, &hdr);
                let mut data = sub(b"PKDT", &[0, 0, 0, 0, 2, 0, 0, 0]);
                data.extend(sub(
                    b"PLDT",
                    &[[0; 4], (b + 4).to_le_bytes(), 96u32.to_le_bytes()].concat(),
                ));
                data.extend(sub(
                    b"PTDT",
                    &[
                        [0; 4],
                        FormId::PLAYER_REF.0.to_le_bytes(),
                        180u32.to_le_bytes(),
                    ]
                    .concat(),
                ));
                data.extend(sub(b"PSDT", &[255, 255, 0, 255, 0, 0, 0, 0]));
                // GetIsID == 1. The losing condition names an unrelated base.
                data.extend(sub(
                    b"CTDA",
                    &[
                        [0; 4],
                        1f32.to_le_bytes(),
                        72u32.to_le_bytes(),
                        (b + u32::from(!allowed)).to_le_bytes(),
                        [0; 4],
                        [0; 4],
                    ]
                    .concat(),
                ));
                bytes.extend(group(*b"PACK", 0, &rec(b"PACK", pkg.0, &data)));
                let plugins = [
                    fixture(b, label, false, 0, cell, 8),
                    fnv_esm::Plugin::parse(&bytes, "Guide.esp".into()).unwrap(),
                ];
                let mut script = nvf_play::script::ScriptState::over_plugins(&plugins);
                let g = &mut script.rt.as_mut().unwrap().game;
                g.cfg.package_interval = Some(1.);
                g.world.get(FormId::PLAYER_REF).unwrap().cell = Some(FormId(cell));
                g.set_loaded([FormId(cell)].into_iter().collect());
                let selected = g.evaluate_package(actor);
                assert_eq!(selected == Some(pkg), allowed);
                if !allowed {
                    continue;
                }
                let def = g.package_def(&pkg).unwrap();
                let mut npc = OblivionNpcAiState {
                    form_id: actor,
                    cell_id: cell,
                    space: Some(fnv_nav::Space::Interior(cell)),
                    pos: [80., 0., 0.],
                    ..Default::default()
                };
                apply_authoritative_game_sync(
                    &mut npc,
                    selected,
                    map_package_type(def.ty),
                    g.package_target(actor, def),
                    Some(cell),
                    Some([0.; 3]),
                    None,
                );
                let mut state = OblivionAiSystemState {
                    player_cell_id: cell,
                    player_space: npc.space,
                    player_pos: [261., 0., 0.],
                    ..Default::default()
                };
                state.npcs.insert(actor, npc);
                sync_actor_packages(g, &mut state);
                step_oblivion_ai_state(&mut state, 0.1);
                assert_eq!(state.npcs[&actor].pos, [80., 0., 0.]);
                assert!(state.pending_completed_packages.is_empty());
                state.player_space = Some(fnv_nav::Space::Interior(cell + 1));
                state.player_cell_id = cell + 1;
                state.player_pos = [80., 0., 0.];
                step_oblivion_ai_state(&mut state, 0.1);
                assert!(state.pending_completed_packages.is_empty());
                assert!(state.pending_escort_transitions.is_empty());
                state.player_cell_id = cell;
                state.player_space = Some(fnv_nav::Space::Interior(cell));
                step_oblivion_ai_state(&mut state, 0.1);
                assert_eq!(state.pending_completed_packages, [(actor, pkg)]);
                let out = consume_pending_ai_outputs(&mut state);
                commit_tes4_package_activations_typed(
                    g,
                    &mut state,
                    out.package_activations,
                    out.completed_packages,
                );
                assert!(g.extra[&actor].package_goal_met);
                step_oblivion_ai_state(&mut state, 0.1);
                assert!(state.pending_completed_packages.is_empty());
            }
        }
    }

    #[test]
    fn t49_installed_escort_and_world_gates() {
        installed(|mut g, grid, nav| {
            use crate::ai::*;
            use fnv_nav::{PathParams, Place, Space};
            let refs = g.world.placed;
            let home = Space::Interior(refs.cell_by_edid("AnvilGogansHouse").unwrap().0);
            let bowl = Space::Interior(refs.cell_by_edid("AnvilTheFlowingBowl").unwrap().0);
            // Read the outdoor landing only. The actual walk starts outside.
            let p = PathParams {
                open_locked: true,
                ..Default::default()
            };
            let (out, edge) = grid
                .outgoing(home, &p, &nav)
                .find(|(dst, _)| matches!(dst, Space::World(_)))
                .unwrap();
            let from = Place {
                space: out,
                pos: edge.arrival,
            };
            let inn = grid
                .portal_edges(&p, &nav)
                .find(|(src, dst, _)| *dst == bowl && matches!(src, Space::World(_)))
                .unwrap()
                .2
                .door;
            for (id, gate, max) in [(0x92637, 0x6b98, 45000.), (inn, 0x6b97, 6000.)] {
                let r = refs.get(FormId(id)).unwrap();
                let goal = Place {
                    space: Space::World(refs.world_of(r.cell.unwrap()).unwrap().0),
                    pos: r.pos,
                };
                let mut policy = PathParams::default();
                crate::pilot::exclude_unusable_oblivion_doors(
                    &grid,
                    &nav,
                    &g,
                    from,
                    goal,
                    &[],
                    &mut policy,
                );
                let route = crate::pilot::route(&grid, from, goal, &policy, &nav).unwrap();
                let d = route.legs[0].door.unwrap();
                let walk = crate::pilot::approach(
                    &grid,
                    Place {
                        space: goal.space,
                        pos: d.arrival,
                    },
                    goal,
                    &policy,
                    &nav,
                )
                .unwrap();
                assert_eq!(d.door, gate);
                let city_walk = crate::pilot::approach(
                    &grid,
                    from,
                    Place {
                        space: out,
                        pos: d.door_at.unwrap(),
                    },
                    &policy,
                    &nav,
                )
                .unwrap();
                assert!(city_walk.length + walk.length < max);
            }
            let actor = refs.by_edid("AldosOthranRef").unwrap();
            let q = g.data.edids["ms10"];
            let pkg = g.data.edids["ms10aldosescortplayer"];
            let player = FormId::PLAYER_REF;
            let at = refs.get(actor).unwrap();
            let cell = at.cell.unwrap();
            let space = cell_space(&g, cell.0);
            g.world.get(player).unwrap().cell = Some(cell);
            g.world.get(player).unwrap().pos = at.pos;
            g.set_loaded([cell].into_iter().collect());
            g.start_quest(q);
            g.cfg.answer_ok_boxes = true;
            g.set_stage(q, 30);
            assert!(!g.package_conditions_pass(actor, pkg));
            let topic = g.data.edids["ulrichlelandtopic"];
            g.player.topics.insert(topic);
            g.start_dialogue(actor, None).unwrap();
            while g.skip_response() {}
            let idx = g
                .dialogue_choices()
                .iter()
                .position(|c| c.topic == topic)
                .unwrap();
            g.choose(idx).unwrap();
            while g.skip_response() {}
            g.end_dialogue();
            assert_eq!(g.quest_state(q).stage(), 40);
            assert_eq!(g.extra[&actor].current_package, Some(pkg));
            let def = g.package_def(&pkg).unwrap();
            let fnv_game::package::LocationKind::NearReference(Some(marker)) =
                def.location.unwrap().kind
            else {
                panic!()
            };
            let dest = refs.get(marker).unwrap();
            let mut npc = OblivionNpcAiState {
                form_id: actor,
                cell_id: cell.0,
                space: Some(space),
                pos: at.pos,
                move_speed: 160.,
                ..Default::default()
            };
            let target = g.package_target(actor, def);
            assert_eq!(target, Some(player));
            let (chosen, goal, _) =
                classify_package_refs(def.ty, follow_radius(def), target, Some(marker));
            assert_eq!(goal, Some(marker));
            apply_authoritative_game_sync(
                &mut npc,
                Some(pkg),
                map_package_type(def.ty),
                chosen,
                dest.cell.map(|c| c.0),
                Some(dest.pos),
                None,
            );
            select_package_portal(&g, &mut npc, &[]);
            let mut state = OblivionAiSystemState {
                player_cell_id: cell.0,
                player_space: Some(space),
                player_in_exterior: true,
                player_pos: at.pos,
                ..Default::default()
            };
            state.npcs.insert(actor, npc);
            let k = fnv_game::InstKey::Quest { quest: q };
            assert_eq!(g.var(k, 20), fnv_script::vm::Value::Num(1.));
            // Follow within the authored distance, outside follower pursuit range.
            for _ in 0..500 {
                state.player_pos = state.npcs[&actor].pos;
                state.player_pos[1] -= 220.;
                g.world.get(player).unwrap().pos = state.player_pos;
                sync_actor_packages(&mut g, &mut state);
                step_scripted_ai_with_world_nav(
                    &mut state,
                    0.1,
                    |_| (false, false),
                    crate::nav::OblivionNavMode::ClassicPgrd,
                    space,
                    Some(&grid),
                    None,
                    None,
                    |_| &[],
                    |_| &[],
                    |_| &[],
                );
                g.world.get(actor).unwrap().pos = state.npcs[&actor].pos;
                let out = consume_pending_ai_outputs(&mut state);
                if !out.completed_packages.is_empty() {
                    assert_eq!(out.completed_packages, [(actor, pkg)]);
                    commit_tes4_package_activations_typed(
                        &mut g,
                        &mut state,
                        out.package_activations,
                        out.completed_packages,
                    );
                    break;
                }
            }
            assert!(super::distance(state.npcs[&actor].pos, dest.pos) <= WAYPOINT_ARRIVAL_RADIUS);
            // Only the winning actor script's filtered package-end block advances this variable.
            assert_eq!(g.var(k, 20), fnv_script::vm::Value::Num(2.));
        });
    }

    fn installed(
        check: impl FnOnce(fnv_game::Game<'_>, fnv_nav::pathgrid::PathGrids, fnv_nav::NavGraph),
    ) {
        let Ok(root) = std::env::var("NVF_OBLIVION_DATA") else {
            return;
        };
        let plugins =
            [
                fnv_esm::Plugin::open(&std::path::Path::new(&root).join("Data/Oblivion.esm"))
                    .unwrap(),
            ];
        let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
        let schema = fnv_esm::Schema::load_dir(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/oblivion"),
        )
        .unwrap();
        let index = fnv_world::WorldIndex::build(&lo, &schema);
        let mut nav = fnv_nav::NavGraph::default();
        let grid = fnv_nav::pathgrid::PathGrids::load(&lo, &schema, &index, &mut nav);
        let refs = fnv_sim::RefTable::build(&lo, &schema);
        let forms = fnv_sim::FormStore::build(&lo, &schema);
        let data = fnv_game::data::GameData::build(
            &lo,
            &schema,
            fnv_script::FunctionTable::builtin().unwrap(),
            &serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).unwrap(),
            &refs,
        );
        let mut game = fnv_game::Game::new(
            &data,
            fnv_sim::World::new(&forms, &refs, Default::default()),
            Default::default(),
        );
        game.cfg.package_interval = Some(1.);
        check(game, grid, nav);
    }

    #[test]
    fn t15_installed_residents() {
        installed(check_wait);
    }

    fn check_wait(
        mut game: fnv_game::Game<'_>,
        grid: fnv_nav::pathgrid::PathGrids,
        mut nav: fnv_nav::NavGraph,
    ) {
        let refs = game.world.placed;
        let data = game.data;
        let actor = refs.by_edid("FalcarRef").unwrap();
        let pkg = data.edids["mg02falcarwanderbasement"];
        let current = game.cell_of(actor).unwrap();
        game.set_loaded([current].into_iter().collect());
        game.world.advance_to_hour(13.25).unwrap();
        assert_ne!(game.select_package(actor), Some(pkg));
        // Isolated fixture reproduces the observed quest prerequisite. The real
        // scheduler must choose the basement package and perform the journey.
        game.set_stage(data.edids["mg02alter"], 10);
        game.choose_packages_now();
        assert_eq!(game.extra[&actor].current_package, Some(pkg));
        let Some(fnv_game::package::LocationKind::InCell(Some(dest))) =
            game.package_def(&pkg).unwrap().location.map(|l| l.kind)
        else {
            panic!("expected a cell location")
        };
        let (id, tp) = refs.by_cell[&current]
            .iter()
            .find_map(|&id| {
                let tp = refs.get(id)?.teleport?;
                (refs.teleport_cell(&tp) == Some(dest)).then_some((id, tp))
            })
            .unwrap();
        assert!(!crate::ai::portal_locked(&game, actor, id));
        let mut state = crate::ai::OblivionAiSystemState::default();
        state.npcs.insert(
            actor,
            crate::ai::OblivionNpcAiState {
                form_id: actor,
                cell_id: current.0,
                pos: refs.get(id).unwrap().pos,
                authoritative_package_id: Some(pkg),
                current_package: Some(fnv_oblivion::systems::OblivionPackageType::Wander),
                package_target_cell: Some(dest.0),
                cross_cell_door_pos: Some(refs.get(id).unwrap().pos),
                cross_cell_door_ref: Some(id),
                cross_cell_dest: Some((dest.0, tp.pos)),
                ..Default::default()
            },
        );
        crate::ai::step_oblivion_ai_state(&mut state, 0.016);
        assert_eq!(state.pending_door_transition_refs.get(&actor), Some(&id));
        let pass = |g: &mut fnv_game::Game<'_>, seconds| {
            super::pass_hour(g, Some(&grid), &nav, [(actor, 100., false, false)], seconds)
        };
        let initial = game.world.get(actor).unwrap().pos;
        assert_eq!(pass(&mut game, 0.01), 1);
        assert!(super::distance(initial, game.world.get(actor).unwrap().pos) <= 1.01);
        assert_eq!(game.cell_of(actor), Some(current));
        assert_eq!(pass(&mut game, 120.), 1);
        assert_eq!(game.cell_of(actor), Some(dest));
        assert_eq!(game.world.peek(actor).unwrap().pos, tp.pos);
        assert_eq!(pass(&mut game, 120.), 0);
        assert!(game.extra[&actor].package_reached);
        // An unrelated resident's actual morning package carries unlock-at-location.
        let resident = refs.by_edid("MaelonaRef").unwrap();
        let room = game.cell_of(resident).unwrap();
        let entrance = refs.by_cell[&room]
            .iter()
            .copied()
            .find(|&id| {
                refs.get(id).unwrap().teleport.is_some() && game.world.lock_of(id).is_some()
            })
            .unwrap();
        game.set_loaded([room].into_iter().collect());
        game.world.advance_to_hour(8.5).unwrap();
        assert!(game.world.lock_of(entrance).unwrap().locked);
        game.choose_packages_now();
        let active = game.extra[&resident].current_package.unwrap();
        assert!(game
            .package_def(&active)
            .unwrap()
            .has(flags::UNLOCK_DOORS_AT_LOCATION));
        assert!(!game.world.lock_of(entrance).unwrap().locked);
        let source = game.world.lock_source(entrance);
        assert!(nav.door_locks.contains_key(&source.0));
        super::sync_portal_locks(&game, &grid, &mut nav, 0, &mut None);
        assert!(!nav.door_locks.contains_key(&source.0));
        for id in [FormId(0x2c40c), FormId(0x124b0)] {
            assert!(game.world.lock_of(id).unwrap().locked);
        }
    }
    #[test]
    fn t29_entry_and_trip_respect_winning_doors_and_holds() {
        for (b, title) in [(4200, "Visitor"), (13900, "Visitante")] {
            for patch in [false, true] {
                for trip in [None, Some(0.25)] {
                    let mut plugins = vec![fixture(
                        b,
                        title,
                        false,
                        flags::UNLOCK_DOORS_AT_LOCATION,
                        b + 99,
                        8,
                    )];
                    if patch {
                        plugins.push(fixture(
                            b,
                            title,
                            true,
                            flags::UNLOCK_DOORS_AT_LOCATION,
                            b + 7,
                            8,
                        ));
                    }
                    let mut script = nvf_play::script::ScriptState::over_plugins(&plugins);
                    let g = &mut script.rt.as_mut().unwrap().game;
                    let actor = FormId(b + 3);
                    let door = FormId(b + 4);
                    let pkg = FormId(b + 2);
                    let mut schedule = super::Schedule::default();
                    let mut member = super::Resident {
                        actor,
                        speed: 100.,
                        held: true,
                        drawn: true,
                    };
                    let nav = fnv_nav::NavGraph::default();
                    // Restore an already-selected package without replaying Begin.
                    g.cfg.package_interval = None;
                    g.extra.entry(actor).or_default().script_package = Some(pkg);
                    assert_eq!(g.evaluate_package(actor), Some(pkg));
                    g.cfg.package_interval = Some(1.);
                    g.set_loaded([FormId(b + 7)].into_iter().collect());
                    schedule.tick(g, None, &nav, [member], 0., trip);
                    assert!(g.world.lock_of(door).unwrap().locked);
                    member.held = false;
                    schedule.tick(g, None, &nav, [member], 0., trip);
                    assert_eq!(g.world.lock_of(door).unwrap().locked, !patch);
                    schedule.tick(g, None, &nav, [member], 1., None);
                    assert_eq!(g.package_door_notes.len(), usize::from(patch));
                    // Reload a cell with the same running package. A location
                    // action may reapply, but the start event must not replay.
                    if patch {
                        g.set_loaded(Default::default());
                        schedule.tick(g, None, &nav, [member], 0., None);
                        g.world.lock(door, None).unwrap();
                        g.set_loaded([FormId(b + 7)].into_iter().collect());
                        schedule.tick(g, None, &nav, [member], 0., None);
                        assert!(!g.world.lock_of(door).unwrap().locked);
                        assert_eq!(g.package_door_notes.len(), 2);
                    }
                    for id in [b + 5, b + 6] {
                        assert!(g.world.lock_of(FormId(id)).unwrap().locked);
                    }
                }
            }
        }
    }

    #[test]
    fn t60_installed() {
        installed(|mut g, grid, nav| {
            use super::*;
            let a = FormId(0x1fc58);
            let q = g.data.edids["ms29"];
            let pkg = FormId(0x1fc83);
            g.cfg.answer_ok_boxes = true;
            g.start_quest(q);
            assert!(g.set_stage(q, 20));
            let def = g.package_def(&pkg).unwrap();
            let LocationKind::NearReference(Some(marker)) = def.location.unwrap().kind else {
                panic!()
            };
            let (cell, pos) = pose(&g, marker).unwrap();
            let (home, _) = pose(&g, a).unwrap();
            g.world.get(FormId::PLAYER_REF).unwrap().cell = Some(cell);
            g.set_loaded([cell].into_iter().collect());
            g.world.advance_to_hour(2.362).unwrap();
            let u = g.data.script(g.data.quests[&q].script.unwrap()).unwrap();
            let idx = u
                .unit
                .variables
                .iter()
                .find(|v| v.name.eq_ignore_ascii_case("talkonce"))
                .unwrap()
                .index as u16;
            let k = fnv_game::InstKey::Quest { quest: q };
            assert_eq!(g.select_package(a), Some(pkg));
            assert_ne!(home, cell);
            let exit = FormId(0x2c27c);
            let landing = g.world.placed.get(exit).unwrap().teleport.unwrap().door;
            assert!(!g.door_has_activate_block(exit) && g.door_has_activate_block(landing));
            assert!(g.world.lock_of(exit).unwrap().locked);
            let mut schedule = Schedule::default();
            let resident = Resident {
                actor: a,
                speed: 100.,
                drawn: false,
                held: false,
            };
            // The first participant arrives through the same scheduler.
            // Only the two filtered package results can advance the counter.
            let other = Resident {
                actor: FormId(0x1d15d),
                ..resident
            };
            assert_eq!(g.var(k, idx), fnv_script::vm::Value::Num(0.));
            schedule.tick(&mut g, Some(&grid), &nav, [other], 0., Some(5.));
            assert_eq!(g.var(k, idx), fnv_script::vm::Value::Num(1.));
            assert_eq!(
                schedule.tick(&mut g, Some(&grid), &nav, [resident], 0., Some(5.)),
                1
            );
            assert_eq!(g.cell_of(a), Some(cell));
            assert!(distance(pose(&g, a).unwrap().1, pos) <= crate::ai::WAYPOINT_ARRIVAL_RADIUS);
            assert!(g.world.lock_of(exit).unwrap().locked);
            assert_eq!(g.var(k, idx), fnv_script::vm::Value::Num(2.));
            schedule.tick(&mut g, Some(&grid), &nav, [other, resident], 1., None);
            assert_eq!(g.var(k, idx), fnv_script::vm::Value::Num(2.));
        });
    }

    fn arrival_plugin(
        b: u32,
        title: &str,
        patch: bool,
        missing: bool,
        gated: bool,
    ) -> fnv_esm::Plugin {
        use fnv_game::game::event;
        let mut h = sub(
            b"HEDR",
            &[
                1f32.to_le_bytes(),
                1u32.to_le_bytes(),
                4096u32.to_le_bytes(),
            ]
            .concat(),
        );
        if patch {
            h.extend(sub(b"MAST", b"Route.esm\0"));
            h.extend(sub(b"DATA", &[0; 8]));
        }
        let mut bytes = rec(b"TES4", 0, &h);
        if !patch {
            bytes[8] = 1;
            let script = |id, ev: u16| {
                // ScriptName, Begin event, End. Record actual VM BlockRun events below.
                let code = [0x1du16, 0, 0x10, 6, ev, 4, 0, 0x11, 0]
                    .into_iter()
                    .flat_map(u16::to_le_bytes)
                    .collect::<Vec<_>>();
                let mut head = [0; 20];
                head[8] = code.len() as u8;
                rec(
                    b"SCPT",
                    id,
                    &[sub(b"SCHR", &head), sub(b"SCDA", &code)].concat(),
                )
            };
            bytes.extend(group(
                *b"SCPT",
                0,
                &[
                    script(b + 1, event::ON_PACKAGE_DONE),
                    script(b + 2, event::ON_ACTIVATE),
                ]
                .concat(),
            ));
            let npc = [
                sub(b"FULL", format!("{title}\0").as_bytes()),
                sub(b"SCRI", &(b + 1).to_le_bytes()),
                sub(b"PKID", &(b + 3).to_le_bytes()),
            ]
            .concat();
            bytes.extend(group(*b"NPC_", 0, &rec(b"NPC_", b, &npc)));
            let pack = [
                sub(b"PKDT", &[0, 0, 0, 0, 6, 0, 0, 0]),
                sub(b"PLDT", &[[0; 4], (b + 16).to_le_bytes(), [0; 4]].concat()),
                sub(b"PSDT", &[255, 255, 0, 255, 0, 0, 0, 0]),
            ]
            .concat();
            bytes.extend(group(*b"PACK", 0, &rec(b"PACK", b + 3, &pack)));
            bytes.extend(group(
                *b"DOOR",
                0,
                &[
                    rec(b"DOOR", b + 4, &sub(b"FULL", b"Plain\0")),
                    rec(b"DOOR", b + 5, &sub(b"SCRI", &(b + 2).to_le_bytes())),
                ]
                .concat(),
            ));
            bytes.extend(group(
                *b"STAT",
                0,
                &rec(b"STAT", b + 6, &sub(b"FULL", b"Finish\0")),
            ));
        }
        let mut cells = vec![];
        for i in 0..3 {
            if patch && i != 1 {
                continue;
            }
            let cell = b + 20 + i;
            let mut children = vec![];
            let mut place = |id: u32, base: u32, x: f32, other: Option<u32>| {
                let mut body = sub(b"NAME", &base.to_le_bytes());
                if let Some(target) = other {
                    body.extend(sub(
                        b"XTEL",
                        &[&target.to_le_bytes()[..], &[0; 24]].concat(),
                    ));
                    if patch {
                        let mut lock = [0; 12];
                        lock[0] = 40;
                        body.extend(sub(b"XLOC", &lock));
                    }
                }
                let mut pose = [0; 24];
                pose[..4].copy_from_slice(&x.to_le_bytes());
                body.extend(sub(b"DATA", &pose));
                children.extend(rec(if base == b { b"ACHR" } else { b"REFR" }, id, &body));
            };
            if i == 0 {
                place(b + 10, b, 0., None);
            }
            if i < 2 {
                place(
                    b + 11 + 2 * i,
                    if gated && i == 0 { b + 5 } else { b + 4 },
                    200.,
                    Some(b + 12 + 2 * i),
                );
            }
            if i > 0 && !patch {
                place(b + 10 + 2 * i, b + 5, 0., Some(b + 9 + 2 * i));
            }
            if i == 2 && !missing {
                place(b + 16, b + 6, 200., None);
                place(b + 17, b + 6, 145., None);
            }
            if !patch {
                let mut points = [0; 32];
                points[12] = 1;
                points[28] = 1;
                points[16..20].copy_from_slice(&200f32.to_le_bytes());
                let pg = [
                    sub(b"DATA", &[2, 0]),
                    sub(b"PGRP", &points),
                    sub(b"PGRR", &[1, 0, 0, 0]),
                ]
                .concat();
                children.extend(rec(b"PGRD", b + 30 + i, &pg));
            }
            cells.extend(rec(b"CELL", cell, &sub(b"DATA", &[1])));
            cells.extend(group(
                cell.to_le_bytes(),
                6,
                &group(cell.to_le_bytes(), 9, &children),
            ));
        }
        bytes.extend(group(*b"CELL", 0, &cells));
        fnv_esm::Plugin::parse(&bytes, if patch { "Lock.esp" } else { "Route.esm" }.into()).unwrap()
    }


    #[test]
    fn t125_travel_marker_tolerance_and_winning_radius() {
        use crate::ai::*;
        for (b, label, radius, missing) in [
            (4100u32, "Port", 0i32, false),
            (8500, "Puerto", 12, false),
            (9100, "Quai", 80, false),
            (9400, "Rive", 0, true),
        ] {
            let actor = FormId(b + 10);
            let pkg = FormId(b + 3);
            let marker = FormId(b + if radius == 12 { 17 } else { 16 });
            let cell = b + 22;
            let mut plugins = vec![arrival_plugin(b, label, false, missing, false)];
            if radius > 0 {
                let mut h = sub(
                    b"HEDR",
                    &[
                        1f32.to_le_bytes(),
                        1u32.to_le_bytes(),
                        4096u32.to_le_bytes(),
                    ]
                    .concat(),
                );
                h.extend(sub(b"MAST", b"Route.esm\0"));
                h.extend(sub(b"DATA", &[0; 8]));
                let mut patch = rec(b"TES4", 0, &h);
                let pack = [
                    sub(b"PKDT", &[0, 0, 0, 0, 6, 0, 0, 0]),
                    sub(
                        b"PLDT",
                        &[[0; 4], marker.0.to_le_bytes(), radius.to_le_bytes()].concat(),
                    ),
                ]
                .concat();
                patch.extend(group(*b"PACK", 0, &rec(b"PACK", pkg.0, &pack)));
                plugins.push(fnv_esm::Plugin::parse(&patch, "Radius.esp".into()).unwrap());
            }
            let mut sc = nvf_play::script::ScriptState::over_plugins(&plugins);
            let g = &mut sc.rt.as_mut().unwrap().game;
            let def = g.package_def(&pkg).unwrap();
            assert_eq!(def.location.unwrap().radius, radius);
            if missing {
                assert!(super::resolve_walk_location(g, actor, pkg).is_none());
                continue;
            }
            let (.., Some(goal), _) = super::resolve_walk_location(g, actor, pkg).unwrap() else { panic!() };
            assert_eq!(goal, g.world.placed.get(marker).unwrap().pos);
            g.cfg.package_interval = Some(1.);
            let pos = [goal[0] - 44., goal[1], goal[2]];
            g.set_actor_place(actor, Some(FormId(cell)), pos, 0.)
                .unwrap();
            g.extra.entry(actor).or_default().current_package = Some(pkg);
            g.set_loaded([FormId(cell)].into_iter().collect());
            let mut npc = OblivionNpcAiState {
                form_id: actor,
                cell_id: cell,
                pos,
                move_speed: 120.,
                ..Default::default()
            };
            apply_authoritative_game_sync(
                &mut npc,
                Some(pkg),
                map_package_type(def.ty),
                Some(marker),
                Some(cell),
                Some(goal),
                None,
            );
            let mut state = OblivionAiSystemState {
                player_cell_id: cell,
                ..Default::default()
            };
            state.npcs.insert(actor, npc);
            sync_actor_packages(g, &mut state);
            // The approach node and the actual PLDT marker both fit inside
            // the ordinary waypoint tolerance on the first update.
            state.npcs.get_mut(&actor).unwrap().path_waypoints = vec![
                [pos[0] + 4., pos[1] + 16., pos[2]], goal,
            ];
            step_oblivion_ai_state(&mut state, 0.01);
            assert_eq!(state.pending_completed_packages.is_empty(), radius < 44);
            let mut completed = std::mem::take(&mut state.pending_completed_packages);
            for _ in 0..50 {
                step_oblivion_ai_state(&mut state, 0.02);
                completed.append(&mut state.pending_completed_packages);
            }
            assert_eq!(
                completed,
                [(actor, pkg)],
                "{label} at {:?}, {:?}",
                state.npcs[&actor].pos,
                state.npcs[&actor].travel_radius
            );
            assert!(super::distance(state.npcs[&actor].pos, goal) <= radius.max(8) as f32);
            g.world.get(actor).unwrap().pos = state.npcs[&actor].pos;
            let runs = |g: &fnv_game::Game<'_>| g.events.iter().filter(|e| matches!(
                &e.kind, fnv_game::trace::EventKind::BlockRun { block, on: Some(id), .. }
                if *id == actor && block.eq_ignore_ascii_case("OnPackageDone")
            )).count();
            for _ in 0..2 {
                commit_tes4_package_activations_and_completions(g, &mut state, vec![], completed.clone());
            }
            assert_eq!(runs(g), 1);
            use fnv_game::snapshot_serde::{snapshot_from_slice, snapshot_to_vec};
            let snap = snapshot_from_slice(&snapshot_to_vec(&g.snapshot()).unwrap()).unwrap();
            let world = fnv_sim::World::restore(g.world.forms, g.world.placed, &snap.sim).unwrap();
            let mut restored = fnv_game::Game::restore(g.data, world, g.cfg, &snap).unwrap();
            assert!(restored.extra[&actor].package_goal_met);
            commit_tes4_package_activations_and_completions(&mut restored, &mut state, vec![], completed);
            assert_eq!(runs(&restored), 0);
        }
    }

    #[test]
    fn t60_offcell_script_direction_and_restore() {
        use super::*;
        use fnv_game::snapshot_serde::{snapshot_from_slice, snapshot_to_vec};
        let schema = fnv_esm::Schema::load_dir(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/oblivion"),
        )
        .unwrap();
        for (b, title, lock, missing, gated) in [
            (6100, "Guide", false, false, false),
            (8100, "Guía", false, false, false),
            (8100, "Guía", true, false, false),
            (8100, "Guía", false, true, false),
            (8100, "Guía", false, false, true),
        ] {
            let mut plugins = vec![arrival_plugin(b, title, false, missing, gated)];
            if lock {
                plugins.push(arrival_plugin(b, title, true, false, false));
            }
            let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
            let mut nav = NavGraph::default();
            let grid = PathGrids::load(
                &lo,
                &schema,
                &fnv_world::WorldIndex::build(&lo, &schema),
                &mut nav,
            );
            let mut script = nvf_play::script::ScriptState::over_plugins(&plugins);
            let g = &mut script.rt.as_mut().unwrap().game;
            let actor = FormId(b + 10);
            let dest = FormId(b + 22);
            g.set_loaded([dest].into_iter().collect());
            g.cfg.package_interval = Some(1.);
            let member = Resident {
                actor,
                speed: 100.,
                drawn: false,
                held: false,
            };
            let mut schedule = Schedule::default();
            assert!(g.door_has_activate_block(FormId(b + 12)));
            assert_eq!(
                g.world.lock_of(FormId(b + 13)).is_some_and(|l| l.locked),
                lock
            );
            let runs = |game: &Game<'_>| {
                game.events
                    .iter()
                    .filter(|ev| {
                        matches!(
                            &ev.kind,
                            fnv_game::trace::EventKind::BlockRun { block, on: Some(r), .. }
                                if *r == actor && block.eq_ignore_ascii_case("OnPackageDone")
                        )
                    })
                    .count()
            };
            // A single update cannot spend more than the movement budget.
            schedule.tick(g, Some(&grid), &nav, [member], 1., None);
            assert_eq!(g.cell_of(actor), Some(FormId(b + 20)));
            assert_eq!(runs(g), 0);
            for _ in 0..9 {
                schedule.tick(g, Some(&grid), &nav, [member], 1., None);
            }
            let expected = if missing || gated {
                b + 20
            } else if lock {
                b + 21
            } else {
                b + 22
            };
            assert_eq!(
                g.cell_of(actor),
                Some(FormId(expected)),
                "{title} {lock} {missing} {gated}"
            );
            assert_eq!(runs(g), usize::from(expected == dest.0));
            if expected != dest.0 {
                continue;
            }
            let snap = snapshot_from_slice(&snapshot_to_vec(&g.snapshot()).unwrap()).unwrap();
            let world = fnv_sim::World::restore(g.world.forms, g.world.placed, &snap.sim).unwrap();
            let mut restored = Game::restore(g.data, world, Default::default(), &snap).unwrap();
            restored.cfg.package_interval = Some(1.);
            restored.set_loaded([dest].into_iter().collect());
            Schedule::default().tick(&mut restored, Some(&grid), &nav, [member], 1., None);
            assert_eq!(restored.cell_of(actor), Some(dest));
            assert!(restored.extra[&actor].package_goal_met);
            assert_eq!(runs(&restored), 0);
        }
    }
    #[test]
    fn t29_installed_arrival() {
        installed(check_arrival);
    }

    fn check_arrival(
        mut game: fnv_game::Game<'_>,
        grid: fnv_nav::pathgrid::PathGrids,
        nav: fnv_nav::NavGraph,
    ) {
        let refs = game.world.placed;
        let actor = refs.by_edid("ReynaldJemaneRef").unwrap();
        let room = game.cell_of(actor).unwrap();
        game.world.advance_to_hour(23.07).unwrap();
        game.world.advance_hours(10.22).unwrap();
        game.pass_hours(10.22, false);
        let selected = game.select_package(actor).unwrap();
        let Some(fnv_game::package::LocationKind::NearReference(Some(target))) = game
            .package_def(&selected)
            .unwrap()
            .location
            .map(|l| l.kind)
        else {
            panic!("expected reference destination")
        };
        let dest = game.cell_of(target).unwrap();
        let mut schedule = super::Schedule::default();
        let member = |actor| super::Resident {
            actor,
            speed: 100.,
            held: false,
            drawn: false,
        };
        let moved = schedule.tick(
            &mut game,
            Some(&grid),
            &nav,
            [member(actor)],
            0.,
            Some(10.22),
        );
        assert_eq!(moved, 1);
        assert_ne!(game.cell_of(actor), Some(room));
        assert_eq!(
            game.cell_of(actor).and_then(|cell| refs.world_of(cell)),
            Some(FormId(222014))
        );
        // The next entrance is independently locked in the unplayed master.
        // Preserve the verified exit without inventing access to the inn.
        assert_ne!(game.cell_of(actor), Some(dest));
        assert_eq!(game.extra[&actor].current_package, Some(selected));
        assert!(!game.extra[&actor].package_goal_met);
        assert!(game.world.lock_of(FormId(0x342b6)).unwrap().locked);
        assert!((game.package_clock().unwrap().hour - 9.29).abs() < 0.001);
        let resident = refs.by_edid("MaelonaRef").unwrap();
        let home = game.cell_of(resident).unwrap();
        game.set_loaded([home].into_iter().collect());
        let entrance = FormId(0x3094b);
        // The earlier package unlocks this door. At eleven the next package
        // locks it and its keyholder can still walk out.
        game.world.advance_to_hour(8.5).unwrap();
        assert!(game.world.lock_of(entrance).unwrap().locked);
        schedule.tick(&mut game, Some(&grid), &nav, [member(resident)], 0., None);
        assert!(!game.world.lock_of(entrance).unwrap().locked);
        game.world.advance_to_hour(11.).unwrap();
        let selected = game.select_package(resident).unwrap();
        assert!(game
            .package_def(&selected)
            .unwrap()
            .has(flags::LOCK_DOORS_AT_START));
        schedule.tick(&mut game, Some(&grid), &nav, [member(resident)], 0., None);
        assert_eq!(game.extra[&resident].current_package, Some(selected));
        assert!(game.world.lock_of(entrance).unwrap().locked);
        let before = super::pose(&game, resident);
        schedule.tick(
            &mut game,
            Some(&grid),
            &nav,
            [super::Resident {
                drawn: true,
                ..member(resident)
            }],
            1.,
            None,
        );
        assert_eq!(super::pose(&game, resident), before);
        for _ in 0..120 {
            schedule.tick(&mut game, Some(&grid), &nav, [member(resident)], 1., None);
            if game.cell_of(resident) != Some(home) {
                break;
            }
        }
        assert_ne!(game.cell_of(resident), Some(home));
        // The earlier packages can themselves authorize access. Do not
        // substitute the later dinner schedule or the player's keyring.
        for (name, hour, id, flag, locked) in [
            (
                "QuillWeaveRef",
                15.701,
                0x308d7,
                flags::UNLOCK_DOORS_AT_LOCATION,
                false,
            ),
            (
                "MaevatheBuxomRef",
                16.080,
                0x3141e,
                flags::LOCK_DOORS_AT_START,
                true,
            ),
        ] {
            let id = FormId(id);
            let npc = refs.by_edid(name).unwrap();
            game.world.advance_to_hour(hour).unwrap();
            let package = game.select_package(npc);
            assert!(game.world.lock_of(id).unwrap().locked);
            schedule.tick(&mut game, Some(&grid), &nav, [member(npc)], 0., None);
            assert_eq!(
                game.extra.get(&npc).and_then(|e| e.current_package),
                package
            );
            let pkg = package.unwrap();
            let def = game.package_def(&pkg).unwrap();
            let source = game.world.lock_source(id);
            let lock = game.world.lock_of(id).unwrap();
            let authorized = game
                .ownership(source)
                .is_some_and(|owner| game.counts_as_owner(npc, &owner))
                || lock
                    .key
                    .is_some_and(|key| game.world.item_count(npc, key).unwrap_or_default() > 0);
            assert!(authorized && def.has(flag), "{name}");
            assert_eq!(lock.locked, locked, "{name}");
        }
        for id in [FormId(0x2c40c), FormId(0x124b0)] {
            assert!(game.world.lock_of(id).unwrap().locked);
        }
    }

    #[test]
    fn t94_staggered_phase_never_synthesizes_extra_walking_distance() {
        use super::*;
        let schema = fnv_esm::Schema::load_dir(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/oblivion"),
        )
        .unwrap();
        let b = 0x9100u32;
        let h = sub(
            b"HEDR",
            &[1f32.to_le_bytes(), 1u32.to_le_bytes(), 4096u32.to_le_bytes()].concat(),
        );
        let mut bytes = rec(b"TES4", 0, &h);
        bytes[8] = 1;
        // Two NPCs with distinct FormIDs (different stagger phases) sharing one Travel package
        // along a 1000-unit straight corridor in a single cell.
        let pkg_body = [
            sub(b"PKDT", &[0, 0, 0, 0, 6, 0, 0, 0]),
            sub(b"PLDT", &[[0; 4], (b + 16).to_le_bytes(), [0; 4]].concat()),
            sub(b"PSDT", &[255, 255, 0, 255, 0, 0, 0, 0]),
        ]
        .concat();
        bytes.extend(group(*b"PACK", 0, &rec(b"PACK", b + 3, &pkg_body)));
        bytes.extend(group(
            *b"NPC_",
            0,
            &rec(b"NPC_", b, &sub(b"PKID", &(b + 3).to_le_bytes())),
        ));
        bytes.extend(group(*b"STAT", 0, &rec(b"STAT", b + 6, &sub(b"FULL", b"Goal\0"))));
        let cell = b + 20;
        let mut children = vec![];
        let mut place = |id: u32, base: u32, x: f32, is_npc: bool| {
            let mut pose = [0; 24];
            pose[..4].copy_from_slice(&x.to_le_bytes());
            let body = [sub(b"NAME", &base.to_le_bytes()), sub(b"DATA", &pose)].concat();
            children.extend(rec(if is_npc { b"ACHR" } else { b"REFR" }, id, &body));
        };
        let a1 = FormId(b + 10);
        let a2 = FormId(b + 11);
        place(a1.0, b, 0., true);
        place(a2.0, b, 0., true);
        place(b + 16, b + 6, 1000., false);
        let mut points = [0u8; 32];
        points[12] = 1;
        points[28] = 1;
        points[16..20].copy_from_slice(&1000f32.to_le_bytes());
        let pg = [
            sub(b"DATA", &[2, 0]),
            sub(b"PGRP", &points),
            sub(b"PGRR", &[1, 0, 0, 0]),
        ]
        .concat();
        children.extend(rec(b"PGRD", b + 30, &pg));
        let mut cells = rec(b"CELL", cell, &sub(b"DATA", &[1]));
        cells.extend(group(
            cell.to_le_bytes(),
            6,
            &group(cell.to_le_bytes(), 9, &children),
        ));
        bytes.extend(group(*b"CELL", 0, &cells));
        let plugins = [fnv_esm::Plugin::parse(&bytes, "Stagger.esm".into()).unwrap()];
        let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
        let mut nav = NavGraph::default();
        let grid = PathGrids::load(
            &lo,
            &schema,
            &fnv_world::WorldIndex::build(&lo, &schema),
            &mut nav,
        );
        let mut script = nvf_play::script::ScriptState::over_plugins(&plugins);
        let g = &mut script.rt.as_mut().unwrap().game;
        g.cfg.package_interval = Some(1.);
        let mut schedule = Schedule::default();
        let mk = |actor, drawn| Resident {
            actor,
            speed: 100.,
            drawn,
            held: false,
        };
        // Initial refresh with dt=0.0.
        schedule.tick(g, Some(&grid), &nav, [mk(a1, false), mk(a2, false)], 0., None);

        // Run 40 steps of dt = 0.05s (2.0s total) plus repeated drawn/undrawn resets.
        let mut total_undrawn_secs = 0.0f32;
        for step in 0..40 {
            let dt = 0.05f32;
            total_undrawn_secs += dt;
            schedule.tick(g, Some(&grid), &nav, [mk(a1, false), mk(a2, false)], dt, None);
            let x1 = pose(g, a1).unwrap().1[0];
            let x2 = pose(g, a2).unwrap().1[0];
            let max_allowed = 100.0 * total_undrawn_secs + 0.01;
            assert!(
                x1 <= max_allowed && x2 <= max_allowed,
                "step {step}: synthetic phase must never exceed real elapsed distance: x1={x1}, x2={x2}, max={max_allowed}"
            );
            if step == 19 {
                // Toggle drawn=true then back to false: must not re-arm phantom distance!
                schedule.tick(g, Some(&grid), &nav, [mk(a1, true), mk(a2, true)], dt, None);
            }
        }
        let x1 = pose(g, a1).unwrap().1[0];
        let x2 = pose(g, a2).unwrap().1[0];
        assert!(x1 > 50.0 && x2 > 50.0, "both actors must make real walking progress: x1={x1}, x2={x2}");
        // Difference between two staggered actors at any common timestamp is bounded by 1 tick (100 units),
        // never inflated by phantom distance.
        assert!((x1 - x2).abs() <= 100.01, "x1={x1}, x2={x2}");
    }

    #[test]
    fn t94_failed_walk_invalidates_on_same_cell_move_cross_cell_location_key_and_linked_node() {
        use super::*;
        let schema = fnv_esm::Schema::load_dir(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/oblivion"),
        )
        .unwrap();
        let b = 0x9200u32;
        let h = sub(
            b"HEDR",
            &[1f32.to_le_bytes(), 1u32.to_le_bytes(), 4096u32.to_le_bytes()].concat(),
        );
        let mut bytes = rec(b"TES4", 0, &h);
        bytes[8] = 1;
        let key_base = b + 8;
        bytes.extend(group(*b"KEYM", 0, &rec(b"KEYM", key_base, &sub(b"FULL", b"DoorKey\0"))));
        bytes.extend(group(*b"DOOR", 0, &rec(b"DOOR", b + 4, &sub(b"FULL", b"LockDoor\0"))));
        bytes.extend(group(*b"STAT", 0, &rec(b"STAT", b + 6, &sub(b"FULL", b"Marker\0"))));
        // Package has NearReference location (b+16) and NO package target field!
        let pkg_body = [
            sub(b"PKDT", &[0, 0, 0, 0, 6, 0, 0, 0]),
            sub(b"PLDT", &[[0; 4], (b + 16).to_le_bytes(), [0; 4]].concat()),
            sub(b"PSDT", &[255, 255, 0, 255, 0, 0, 0, 0]),
        ]
        .concat();
        bytes.extend(group(*b"PACK", 0, &rec(b"PACK", b + 3, &pkg_body)));
        bytes.extend(group(
            *b"NPC_",
            0,
            &rec(b"NPC_", b, &sub(b"PKID", &(b + 3).to_le_bytes())),
        ));

        let cell_a = b + 20;
        let cell_b = b + 21;
        let door_ab = b + 11;
        let door_ba = b + 12;
        let actor = FormId(b + 10);
        let marker = FormId(b + 16);

        let build_cell = |cid: u32, children: &[u8]| {
            [
                rec(b"CELL", cid, &sub(b"DATA", &[1])),
                group(
                    cid.to_le_bytes(),
                    6,
                    &group(cid.to_le_bytes(), 9, children),
                ),
            ]
            .concat()
        };
        let make_ref = |id: u32, base: u32, x: f32, is_npc: bool, xtel: Option<u32>, lock_key: Option<u32>| {
            let mut pose = [0u8; 24];
            pose[..4].copy_from_slice(&x.to_le_bytes());
            let mut body = [sub(b"NAME", &base.to_le_bytes()), sub(b"DATA", &pose)].concat();
            if let Some(t) = xtel {
                body.extend(sub(b"XTEL", &[&t.to_le_bytes()[..], &[0; 24]].concat()));
            }
            if let Some(k) = lock_key {
                let mut xloc = [0u8; 12];
                xloc[0] = 50;
                xloc[4..8].copy_from_slice(&k.to_le_bytes());
                body.extend(sub(b"XLOC", &xloc));
            }
            rec(if is_npc { b"ACHR" } else { b"REFR" }, id, &body)
        };
        // Cell A: actor at x=0, isolated marker initially at x=5000 (unreachable off-grid!),
        // locked door at x=200 requiring `key_base`.
        let mut ch_a = Vec::new();
        ch_a.extend(make_ref(actor.0, b, 0., true, None, None));
        ch_a.extend(make_ref(marker.0, b + 6, 5000., false, None, None));
        ch_a.extend(make_ref(door_ab, b + 4, 200., false, Some(door_ba), Some(key_base)));
        let mut pts_a = [0u8; 32];
        pts_a[12] = 1;
        pts_a[28] = 1;
        pts_a[16..20].copy_from_slice(&200f32.to_le_bytes());
        ch_a.extend(rec(
            b"PGRD",
            b + 30,
            &[sub(b"DATA", &[2, 0]), sub(b"PGRP", &pts_a), sub(b"PGRR", &[1, 0, 0, 0])].concat(),
        ));

        let mut ch_b = Vec::new();
        ch_b.extend(make_ref(door_ba, b + 4, 0., false, Some(door_ab), None));
        let mut pts_b = [0u8; 32];
        pts_b[12] = 1;
        pts_b[28] = 1;
        pts_b[16..20].copy_from_slice(&200f32.to_le_bytes());
        ch_b.extend(rec(
            b"PGRD",
            b + 31,
            &[sub(b"DATA", &[2, 0]), sub(b"PGRP", &pts_b), sub(b"PGRR", &[1, 0, 0, 0])].concat(),
        ));

        bytes.extend(group(
            *b"CELL",
            0,
            &[build_cell(cell_a, &ch_a), build_cell(cell_b, &ch_b)].concat(),
        ));
        let plugins = [fnv_esm::Plugin::parse(&bytes, "FailWalk.esm".into()).unwrap()];
        let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
        let mut nav = NavGraph::default();
        let grid = PathGrids::load(
            &lo,
            &schema,
            &fnv_world::WorldIndex::build(&lo, &schema),
            &mut nav,
        );
        let mut script = nvf_play::script::ScriptState::over_plugins(&plugins);
        let g = &mut script.rt.as_mut().unwrap().game;
        g.cfg.package_interval = Some(1.);
        let member = Resident {
            actor,
            speed: 100.,
            drawn: false,
            held: false,
        };
        let mut schedule = Schedule::default();

        // 1. Initial tick fails to route to isolated same-cell marker at x=5000 (off-grid).
        schedule.tick(g, Some(&grid), &nav, [member], 0., None);
        assert_eq!(schedule.tick(g, Some(&grid), &nav, [member], 1., None), 0);
        assert!(schedule.clocks[&actor].failed_walk.is_some());

        // 2. Control A (same-cell movement): move marker onto reachable floor (x=200) in the SAME cell.
        // Lock/presence serials did NOT change, yet next 1s tick must invalidate and walk immediately!
        g.set_actor_place(marker, Some(FormId(cell_a)), [200., 0., 0.], 0.).unwrap();
        assert_eq!(
            schedule.tick(g, Some(&grid), &nav, [member], 1., None),
            1,
            "same-cell NearReference movement must immediately invalidate failed_walk"
        );
        assert!(pose(g, actor).unwrap().1[0] > 50.0);

        // 3. Control B (cross-cell location move without package target) + Control C (key acquired):
        // Reset actor to x=0, move marker to cell_b (locked door_ab blocks access without key).
        g.set_actor_place(actor, Some(FormId(cell_a)), [0., 0., 0.], 0.).unwrap();
        g.set_actor_place(marker, Some(FormId(cell_b)), [200., 0., 0.], 0.).unwrap();
        assert_eq!(schedule.tick(g, Some(&grid), &nav, [member], 1., None), 0);
        assert!(schedule.clocks[&actor].failed_walk.is_some());
        let key_before = schedule.clocks[&actor].failed_walk.unwrap().0;

        // Give matching key WITHOUT editing the lock serial: key hash changes -> actor crosses immediately!
        g.world.add_item(actor, FormId(key_base), 1).unwrap();
        assert_ne!(
            failed_walk_key(
                g,
                actor,
                FormId(b + 3),
                compute_linked_hash(g),
                grid.toggle_generation(),
            ),
            key_before
        );
        let moved = schedule.tick(g, Some(&grid), &nav, [member], 1., None);
        assert_eq!(moved, 1, "acquiring matching KEYM must immediately invalidate failed_walk");

        // 4. Control D (linked pathpoint toggle change): verify failed_walk_key observes linked_pathpoints_enabled.
        let k0 = failed_walk_key(
            g,
            actor,
            FormId(b + 3),
            compute_linked_hash(g),
            grid.toggle_generation(),
        );
        g.oblivion_scripts
            .linked_pathpoints_enabled
            .insert(FormId(b + 77), true);
        let k1 = failed_walk_key(
            g,
            actor,
            FormId(b + 3),
            compute_linked_hash(g),
            grid.toggle_generation(),
        );
        assert_ne!(k0, k1, "re-enabling a linked pathpoint must invalidate failed_walk_key");
    }

    #[test]
    fn t94_c2_drawn_non_refresh_preserves_seen_and_skips_bookkeeping() {
        use super::*;
        let schema = fnv_esm::Schema::load_dir(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/oblivion"),
        )
        .unwrap();
        let b = 0x9300u32;
        let h = sub(
            b"HEDR",
            &[1f32.to_le_bytes(), 1u32.to_le_bytes(), 4096u32.to_le_bytes()].concat(),
        );
        let mut bytes = rec(b"TES4", 0, &h);
        bytes[8] = 1;
        let pkg_body = [
            sub(b"PKDT", &[0, 0, 0, 0, 6, 0, 0, 0]),
            sub(b"PLDT", &[[0; 4], (b + 16).to_le_bytes(), [0; 4]].concat()),
            sub(b"PSDT", &[255, 255, 0, 255, 0, 0, 0, 0]),
        ]
        .concat();
        bytes.extend(group(*b"PACK", 0, &rec(b"PACK", b + 3, &pkg_body)));
        bytes.extend(group(
            *b"NPC_",
            0,
            &rec(b"NPC_", b, &sub(b"PKID", &(b + 3).to_le_bytes())),
        ));
        bytes.extend(group(*b"STAT", 0, &rec(b"STAT", b + 6, &sub(b"FULL", b"Mark\0"))));
        let cell = b + 20;
        let actor = FormId(b + 10);
        let mut children = Vec::new();
        for (id, base, x, is_npc) in [(actor.0, b, 0.0f32, true), (b + 16, b + 6, 5000.0, false)] {
            let mut pose = [0u8; 24];
            pose[..4].copy_from_slice(&x.to_le_bytes());
            let body = [sub(b"NAME", &base.to_le_bytes()), sub(b"DATA", &pose)].concat();
            children.extend(rec(if is_npc { b"ACHR" } else { b"REFR" }, id, &body));
        }
        let mut cells = rec(b"CELL", cell, &sub(b"DATA", &[1]));
        cells.extend(group(
            cell.to_le_bytes(),
            6,
            &group(cell.to_le_bytes(), 9, &children),
        ));
        bytes.extend(group(*b"CELL", 0, &cells));
        let plugins = [fnv_esm::Plugin::parse(&bytes, "DrawnSkip.esm".into()).unwrap()];
        let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
        let mut nav = NavGraph::default();
        let grid = PathGrids::load(
            &lo,
            &schema,
            &fnv_world::WorldIndex::build(&lo, &schema),
            &mut nav,
        );
        let mut script = nvf_play::script::ScriptState::over_plugins(&plugins);
        let g = &mut script.rt.as_mut().unwrap().game;
        g.set_loaded([FormId(cell)].into_iter().collect());
        g.cfg.package_interval = Some(1.);

        let drawn_member = Resident {
            actor,
            speed: 100.,
            drawn: true,
            held: false,
        };
        let mut schedule = Schedule::default();

        // 1. Initial refresh tick for drawn resident records `seen` and runs package sync.
        assert_eq!(schedule.tick(g, Some(&grid), &nav, [drawn_member], 0.016, None), 0);
        let initial_seen = schedule.clocks[&actor].seen;
        assert!(initial_seen.is_some());
        assert!(schedule.clocks[&actor].failed_walk.is_none());

        // 2. Ordinary non-refresh drawn tick while temporarily ineligible (`ai_off` via restrained/combat):
        // must skip BEFORE eligibility & failed_walk_key, preserving `seen` (not clearing it to None!).
        g.extra.entry(actor).or_default().ai_off = true;
        assert_eq!(schedule.tick(g, Some(&grid), &nav, [drawn_member], 0.016, None), 0);
        assert_eq!(
            schedule.clocks[&actor].seen, initial_seen,
            "drawn non-refresh frame must preserve seen even while actor is temporarily ineligible"
        );
        assert!(
            schedule.clocks[&actor].failed_walk.is_none(),
            "drawn non-refresh frame must not compute or arm failed_walk"
        );

        // 3. Undrawn zero-time non-refresh tick must also skip without entering eligibility.
        let undrawn_member = Resident {
            drawn: false,
            ..drawn_member
        };
        assert_eq!(schedule.tick(g, Some(&grid), &nav, [undrawn_member], 0.0, None), 0);
        assert_eq!(
            schedule.clocks[&actor].seen, initial_seen,
            "zero-time non-refresh tick must not enter eligibility or clear seen"
        );
        assert!(schedule.clocks[&actor].failed_walk.is_none());
    }

    #[test]
    fn t97_installed_package_sight() {
        installed(|mut g, _, _| {
            use fnv_game::detection::{Settings, Situation};
            let actor = FormId(0xbc69);
            let q = g.data.edids["fgc01rats"];
            g.cfg.answer_ok_boxes = true;
            g.start_quest(q);
            assert!(g.set_stage(q, 70));
            let (cell, pos) = super::pose(&g, FormId(0x36639)).unwrap();
            g.set_loaded([cell].into_iter().collect());
            g.set_actor_place(actor, Some(cell), pos, 0.).unwrap();
            let player = g.world.get(FormId::PLAYER_REF).unwrap();
            player.cell = Some(cell);
            player.pos = [pos[0], pos[1] - 120., pos[2]];
            let settings = Settings::read(&g);
            for clear in [false, true] {
                let e = g.extra.entry(actor).or_default();
                e.current_package = Some(FormId(0x36638));
                e.package_goal_met = false;
                g.package_goal_met(actor);
                assert_eq!(g.extra[&actor].current_package, Some(FormId(0x4ed9f)));
                g.detect(
                    &settings,
                    FormId::PLAYER_REF,
                    actor,
                    &Situation {
                        distance: 120.,
                        in_view: true,
                        line_of_sight: clear,
                        camera_sight: Some(false),
                        ..Default::default()
                    },
                );
                g.package_goal_met(actor);
                assert_eq!(g.quest_state(q).stage(), if clear { 80 } else { 70 });
            }
        });
    }

    #[test]
    fn t97_installed_find() {
        installed(|mut g, grid, nav| {
            use super::*;
            let q = g.data.edids["ms26"];
            g.cfg.answer_ok_boxes = true;
            g.start_quest(q);
            for stage in [70, 75, 80] {
                assert!(g.set_stage(q, stage));
            }
            g.world.advance_to_hour(8.95).unwrap();
            let target = FormId(0x26d9c);
            let to = [27679., 68796., 3608.];
            let dst = g.world.placed.world_cell_at(FormId(180491), to).unwrap();
            g.set_actor_place(target, Some(dst), to, 0.).unwrap();
            g.world.get(FormId::PLAYER_REF).unwrap().cell = Some(dst);
            g.set_loaded([dst].into_iter().collect());
            let origin = Space::World(180492);
            // Stable start on the authored district exit rather than
            // depending on which HashMap entry happens to be enumerated first.
            let from = grid
                .outgoing(origin, &PathParams::default(), &nav)
                .find(|(_, edge)| edge.door == 0x2c38f)
                .unwrap()
                .1
                .door_at
                .unwrap();
            let src = g.world.placed.world_cell_at(FormId(180492), from).unwrap();
            for (actor, pkg) in [(0x1da90, 0x363d0), (0x1da93, 0x363cf)] {
                let actor = FormId(actor);
                g.set_actor_place(actor, Some(src), from, 0.).unwrap();
                assert_eq!(g.select_package(actor), Some(FormId(pkg)));
                let resident = Resident {
                    actor,
                    speed: 150.,
                    drawn: false,
                    held: false,
                };
                let mut schedule = Schedule::default();
                // Model one elapsed interval within the active hour. The route
                // crosses several districts, so a single short step is insufficient.
                assert_eq!(schedule.tick(&mut g, Some(&grid), &nav, [resident], 0., Some(0.95)), 1);
                assert_eq!(
                    cell_space(&g, g.cell_of(actor).unwrap().0),
                    Space::World(180491)
                );
                assert!(g.teleported.contains(&actor));
                assert!(!g.extra[&actor].package_goal_met);
                let remaining = distance(pose(&g, actor).unwrap().1, to);
                assert!(remaining > 0. && remaining <= 193., "{remaining}");
            }
        });
    }

    #[test]
    fn t97_installed_escort() {
        installed(|mut g, _, _| {
            use crate::ai::*;
            use fnv_phys::{PhysParams, PhysWorld};
            let q = g.data.edids["ms05"];
            let actor = FormId(0x2f07f);
            let door = FormId(0x4ec68);
            let pkg = FormId(0x2d053);
            let (goal, marker) = super::pose(&g, FormId(0x14c465)).unwrap();
            let source = g.cell_of(door).unwrap();
            let space = cell_space(&g, source.0);
            let at = g
                .world
                .placed
                .get(FormId(0x4ec65))
                .unwrap()
                .teleport
                .unwrap()
                .pos;
            let mut phys = nvf_play::phys::PhysState::default();
            phys.world =
                nvf_play::phys::deferred::DeferredWorld::new(PhysWorld::new(PhysParams::default()));
            assert!(phys
                .world
                .add_static_box(1, [at[0], at[1], at[2] - 8.], [150., 150., 8.]));
            phys.world.update_queries();
            g.cfg.answer_ok_boxes = true;
            g.start_quest(q);
            g.set_loaded([source, FormId(0x661c)].into_iter().collect());
            g.set_actor_place(actor, Some(FormId(0x661c)), at, 0.)
                .unwrap();
            let player = g.world.get(FormId::PLAYER_REF).unwrap();
            player.cell = Some(source);
            player.pos = at;
            assert!(portal_locked(&g, actor, door));
            assert!(g.set_stage(q, 25));
            assert!(!g.world.locked_against(actor, door));
            assert_eq!(g.evaluate_package(actor), Some(pkg));
            let mut npc = OblivionNpcAiState {
                form_id: actor,
                pos: at,
                cell_id: 0x661c,
                space: Some(space),
                ..Default::default()
            };
            apply_authoritative_game_sync(
                &mut npc,
                Some(pkg),
                map_package_type(g.package_def(&pkg).unwrap().ty),
                Some(FormId::PLAYER_REF),
                Some(goal.0),
                Some(marker),
                None,
            );
            let index = std::sync::Arc::new(SpacePortalIndex::build(&g));
            let mut frame = ActorDoorFrame::new_with_index(&g, &mut phys, space, index);
            let portals = frame.load_doors(actor, npc.cell_id);
            frame.select_package_portal(&mut npc, &portals);
            assert_eq!(npc.cross_cell_door_ref, Some(door));
            let mut state = OblivionAiSystemState {
                player_cell_id: source.0,
                player_pos: at,
                player_space: Some(space),
                ..Default::default()
            };
            state.npcs.insert(actor, npc);
            sync_actor_packages(&mut g, &mut state);
            step_oblivion_ai_state(&mut state, 0.1);
            let out = consume_pending_ai_outputs(&mut state);
            let (_, cell, pos) = out.door_transitions[0];
            // A late lock must invalidate the selected departure at commit.
            g.world.lock(door, Some(100)).unwrap();
            assert!(!confirm_portal_transition(
                Some(&mut g),
                Some(&mut phys),
                Some(space),
                state.npcs.get_mut(&actor).unwrap(),
                door,
                cell,
                pos
            ));
            assert_eq!(g.cell_of(actor), Some(FormId(0x661c)));
            g.world.unlock(door).unwrap();
            assert!(confirm_portal_transition(
                Some(&mut g),
                Some(&mut phys),
                Some(space),
                state.npcs.get_mut(&actor).unwrap(),
                door,
                cell,
                pos
            ));
            assert_eq!(g.cell_of(actor), Some(goal));
        });
    }
    #[test]
    fn t97_escort_approach_uses_only_local_coordinates() {
        use crate::ai::*;
        use fnv_nav::Space;
        for offset in [0, 0x0200_0000] {
            let actor = FormId(offset + 300);
            let cell = offset + 200;
            let space = Some(Space::World(offset + 201));
            let mut state = OblivionAiSystemState {
                player_space: space,
                player_cell_id: cell,
                player_pos: [9990., 0., 0.],
                ..Default::default()
            };
            let mut npc = OblivionNpcAiState {
                form_id: actor,
                cell_id: cell,
                pos: [10000., 0., 0.],
                space,
                move_speed: 100.,
                ..Default::default()
            };
            apply_authoritative_game_sync(
                &mut npc,
                Some(FormId(offset + 310)),
                map_package_type(fnv_game::package::PackageType::Escort),
                Some(FormId::PLAYER_REF),
                Some(cell + 1),
                Some([0., 0., 0.]),
                None,
            );
            npc.escort_limits = Some((500., 48.));
            npc.cross_cell_door_ref = Some(FormId(offset + 311));
            npc.cross_cell_door_pos = Some([10030., 0., 0.]);
            npc.cross_cell_dest = Some((cell + 1, [50., 0., 0.]));
            npc.path_waypoints = vec![[10030., 0., 0.]];
            state.npcs.insert(actor, npc);
            step_oblivion_ai_state(&mut state, 0.01);
            assert!(state.npcs[&actor].path_waypoints.is_empty());
            assert!(consume_pending_ai_outputs(&mut state)
                .completed_packages
                .is_empty());
            step_oblivion_ai_state(&mut state, 0.01);
            assert_eq!(
                consume_pending_ai_outputs(&mut state)
                    .door_transitions
                    .len(),
                1
            );
            let n = state.npcs.get_mut(&actor).unwrap();
            reset_portal_route(n);
            let pos = n.pos;
            step_oblivion_ai_state(&mut state, 0.1);
            assert_eq!(state.npcs[&actor].pos, pos);
            assert!(consume_pending_ai_outputs(&mut state)
                .door_transitions
                .is_empty());
        }
    }

    #[test]
    fn t131_budgeted_schedule_fair_round_robin_zero_starvation_and_preserves_elapsed() {
        use super::*;
        let schema = fnv_esm::Schema::load_dir(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/oblivion"),
        )
        .unwrap();
        let b = 0xD100u32;
        let h = sub(
            b"HEDR",
            &[1f32.to_le_bytes(), 1u32.to_le_bytes(), 4096u32.to_le_bytes()].concat(),
        );
        let mut bytes = rec(b"TES4", 0, &h);
        bytes[8] = 1;
        let cell_a = b + 20;
        let marker = b + 21;
        let pkg_id = b + 3;
        let pkg_body = [
            sub(b"EDID", b"T131WalkPkg\0"),
            sub(b"PKDT", &[0, 0, 0, 0, 6, 0, 0, 0]),
            sub(b"PLDT", &[[0; 4], marker.to_le_bytes(), [0; 4]].concat()),
            sub(b"PSDT", &[255, 255, 0, 255, 0, 0, 0, 0]),
        ]
        .concat();
        let mut npcs = Vec::new();
        let mut refs_chunk = Vec::new();
        let mut actor_ids = Vec::new();
        for i in 0..6u32 {
            let base = b + 40 + i;
            let a = b + 60 + i;
            actor_ids.push(FormId(a));
            npcs.extend(rec(
                b"NPC_",
                base,
                &[sub(b"EDID", format!("T131Npc{i}\0").as_bytes()), sub(b"PKID", &pkg_id.to_le_bytes())].concat(),
            ));
            let pos = [0f32.to_le_bytes(), 0f32.to_le_bytes(), 0f32.to_le_bytes(), 0f32.to_le_bytes(), 0f32.to_le_bytes(), 0f32.to_le_bytes()].concat();
            refs_chunk.extend(rec(b"ACHR", a, &[sub(b"NAME", &base.to_le_bytes()), sub(b"DATA", &pos)].concat()));
        }
        bytes.extend(group(*b"STAT", 0, &rec(b"STAT", b + 5, &sub(b"EDID", b"T131Mark\0"))));
        bytes.extend(group(*b"PACK", 0, &rec(b"PACK", pkg_id, &pkg_body)));
        bytes.extend(group(*b"NPC_", 0, &npcs));
        let marker_pos = [600f32.to_le_bytes(), 0f32.to_le_bytes(), 0f32.to_le_bytes(), 0f32.to_le_bytes(), 0f32.to_le_bytes(), 0f32.to_le_bytes()].concat();
        refs_chunk.extend(rec(b"REFR", marker, &[sub(b"NAME", &(b + 5).to_le_bytes()), sub(b"DATA", &marker_pos)].concat()));
        let mut pts = [0u8; 32];
        pts[12] = 1;
        pts[28] = 1;
        pts[16..20].copy_from_slice(&600f32.to_le_bytes());
        let pgrd = rec(
            b"PGRD",
            b + 30,
            &[sub(b"DATA", &[2, 0]), sub(b"PGRP", &pts), sub(b"PGRR", &[1, 0, 0, 0])].concat(),
        );
        let cell = [
            rec(b"CELL", cell_a, &[sub(b"EDID", b"T131Cell\0"), sub(b"DATA", &[1])].concat()),
            group(cell_a.to_le_bytes(), 6, &[group(cell_a.to_le_bytes(), 9, &refs_chunk), pgrd].concat()),
        ]
        .concat();
        bytes.extend(group(*b"CELL", 0, &cell));

        let plugins = [fnv_esm::Plugin::parse(&bytes, "T131Sched.esm".into()).unwrap()];
        let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
        let mut nav = NavGraph::default();
        let mut grid = PathGrids::load(
            &lo,
            &schema,
            &fnv_world::WorldIndex::build(&lo, &schema),
            &mut nav,
        );
        let mut script = nvf_play::script::ScriptState::over_plugins(&plugins);
        let g = &mut script.rt.as_mut().unwrap().game;
        g.cfg.package_interval = Some(1.);
        let residents: Vec<Resident> = actor_ids
            .iter()
            .copied()
            .map(|actor| Resident {
                actor,
                speed: 100.,
                drawn: false,
                held: false,
            })
            .collect();
        let mut schedule = Schedule::default();

        // With `Duration::ZERO` budget, strictly 1 eligible undrawn resident advances per frame
        // in fair round-robin order; deferred residents preserve real accumulated `elapsed`!
        for frame in 0..6usize {
            let moved = schedule.tick_with_budget(
                g,
                Some(&grid),
                &nav,
                residents.iter().copied(),
                0.25,
                None,
                Some(std::time::Duration::ZERO),
            );
            assert_eq!(moved, 1, "frame {frame} must advance exactly 1 resident under zero budget");
            assert!(
                pose(g, actor_ids[frame]).unwrap().1[0] > 0.0,
                "resident {frame} must have been serviced on frame {frame} (fair round-robin)"
            );
            for later in (frame + 1)..6 {
                assert_eq!(
                    pose(g, actor_ids[later]).unwrap().1[0],
                    0.0,
                    "later resident {later} must still be deferred on frame {frame}"
                );
            }
        }
        // Resident 5 waited 6 frames * 0.25s = 1.5s total: its due intervals already
        // walked (`x5`) plus any sub-`next_tick` remainder still in `clock.elapsed` MUST
        // preserve all 1.5s (150u) with ZERO lost dt AND match unbounded service exactly!
        let mut script_unb = nvf_play::script::ScriptState::over_plugins(&plugins);
        let g_unb = &mut script_unb.rt.as_mut().unwrap().game;
        g_unb.cfg.package_interval = Some(1.);
        let mut sched_unb = Schedule::default();
        for _ in 0..6usize {
            sched_unb.tick_with_budget(
                g_unb,
                Some(&grid),
                &nav,
                residents.iter().copied(),
                0.25,
                None,
                None,
            );
        }
        let x0 = pose(g, actor_ids[0]).unwrap().1[0];
        let x5 = pose(g, actor_ids[5]).unwrap().1[0];
        let x5_unb = pose(g_unb, actor_ids[5]).unwrap().1[0];
        let rem5 = schedule.clocks[&actor_ids[5]].elapsed;
        assert!((x0 - 25.0).abs() < 2.0, "actor 0 expected ~25u, got {x0}");
        assert!(
            (x5 - x5_unb).abs() < 1e-3,
            "actor 5 bounded position ({x5}) must match unbounded ({x5_unb}) exactly"
        );
        assert!(
            ((x5 + 100.0 * rem5) - 150.0).abs() < 2.0,
            "actor 5 walked ({x5}) + pending elapsed ({rem5}s) must preserve all 150u, got {}",
            x5 + 100.0 * rem5
        );

        // Control: unrelated presence_serial bump must NOT invalidate saved `LocalLeg`, while
        // a real `PathGrids::connect` topology mutation MUST advance `toggle_generation` and
        // invalidate BOTH saved `LocalLeg` AND cached `failed_walk` WITHOUT any trip reset!
        assert!(schedule.clocks[&actor_ids[5]].leg.is_some());
        let leg_gen_before = schedule.clocks[&actor_ids[5]].leg.as_ref().unwrap().grid_gen;
        g.world.set_enabled(FormId(marker), true).unwrap();
        assert_eq!(leg_gen_before, grid.toggle_generation());
        let gen_before_connect = grid.toggle_generation();
        grid.connect(
            Place { space: Space::Interior(cell_a), pos: [0., 0., 0.] },
            Place { space: Space::Interior(b + 99), pos: [0., 0., 0.] },
            fnv_nav::graph::DoorEdge {
                door: b + 95,
                to_door: b + 96,
                arrival: [0., 0., 0.],
                arrival_heading: 0.,
                door_at: Some([0., 0., 0.]),
                to: 0,
            },
        );
        assert!(
            grid.toggle_generation() > gen_before_connect,
            "PathGrids::connect must advance toggle_generation (including early exits)"
        );
        assert_ne!(
            schedule.clocks[&actor_ids[5]].leg.as_ref().unwrap().grid_gen,
            grid.toggle_generation(),
            "saved LocalLeg grid_gen must be stale after real PathGrids::connect"
        );

        // Control: `trip_hours: Some(1.0)` bypasses the real-time frame budget and drains ALL 6!
        let moved_trip = schedule.tick_with_budget(
            g,
            Some(&grid),
            &nav,
            residents.iter().copied(),
            0.0,
            Some(1.0),
            Some(std::time::Duration::ZERO),
        );
        assert_eq!(moved_trip, 6, "trip_hours must drain every resident regardless of frame budget");
    }

    #[test]
    fn t131_c2_h2_deferred_debt_matches_unbounded_across_draw_trip_and_hour_switch() {
        use super::{pose, NavGraph, PathGrids, Resident, Schedule};
        let schema = fnv_esm::Schema::load_dir(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/oblivion"),
        )
        .unwrap();
        let sub = |sig: &[u8; 4], data: &[u8]| {
            let mut v = sig.to_vec();
            v.extend((data.len() as u16).to_le_bytes());
            v.extend(data);
            v
        };
        let rec = |sig: &[u8; 4], id: u32, body: &[u8]| {
            let mut v = sig.to_vec();
            v.extend((body.len() as u32).to_le_bytes());
            v.extend([0u8; 4]);
            v.extend(id.to_le_bytes());
            v.extend([0u8; 4]);
            v.extend(body);
            v
        };
        let group = |label: [u8; 4], ty: u32, body: &[u8]| {
            let mut v = b"GRUP".to_vec();
            v.extend(((body.len() + 20) as u32).to_le_bytes());
            v.extend(label);
            v.extend(ty.to_le_bytes());
            v.extend([0u8; 4]);
            v.extend(body);
            v
        };
        let b = 0xE200u32;
        let cell_a = b + 10;
        let marker_a = b + 20;
        let marker_b = b + 21;
        let pkg_h8 = b + 1; // hour 8..9: travel to marker_a at x=25 (expiring meeting!)
        let pkg_h9 = b + 2; // hour 9..10: travel to marker_b at y=500
        let h = sub(
            b"HEDR",
            &[1f32.to_le_bytes(), 1u32.to_le_bytes(), 4096u32.to_le_bytes()].concat(),
        );
        let mut bytes = rec(b"TES4", 0, &h);
        bytes[8] = 1;
        // Include calendar globals so `package_clock()` and `advance_hours(1.0)` genuinely
        // transition across the hour-8 -> hour-9 schedule boundary!
        let mut globs = Vec::new();
        for (i, (name, val)) in [
            ("GameYear\0", 433f32),
            ("GameMonth\0", 7.0),
            ("GameDay\0", 27.0),
            ("GameDaysPassed\0", 1.0),
            ("GameHour\0", 8.2),
        ]
        .into_iter()
        .enumerate()
        {
            globs.extend(rec(
                b"GLOB",
                b + 80 + i as u32,
                &[
                    sub(b"EDID", name.as_bytes()),
                    sub(b"FNAM", b"f"),
                    sub(b"FLTV", &val.to_le_bytes()),
                ]
                .concat(),
            ));
        }
        bytes.extend(group(*b"GLOB", 0, &globs));
        // PSDT: [month=255, dow=255, date=0, time=hour, duration=1 (u32 LE)]
        let make_pkg = |marker_id: u32, start_hour: u8, dur: u32| {
            let mut psdt = [255u8, 255, 0, start_hour, 0, 0, 0, 0];
            psdt[4..8].copy_from_slice(&dur.to_le_bytes());
            [
                sub(b"EDID", format!("T131H2Pkg{start_hour}\0").as_bytes()),
                sub(b"PKDT", &[0, 0, 0, 0, 6, 0, 0, 0]),
                sub(b"PLDT", &[[0; 4], marker_id.to_le_bytes(), [0; 4]].concat()),
                sub(b"PSDT", &psdt),
            ]
            .concat()
        };
        let mut npcs = Vec::new();
        let mut refs_chunk = Vec::new();
        let mut actor_ids = Vec::new();
        for i in 0..2u32 {
            let base = b + 40 + i;
            let a = b + 60 + i;
            actor_ids.push(FormId(a));
            npcs.extend(rec(
                b"NPC_",
                base,
                &[
                    sub(b"EDID", format!("T131H2Npc{i}\0").as_bytes()),
                    sub(b"PKID", &pkg_h8.to_le_bytes()),
                    sub(b"PKID", &pkg_h9.to_le_bytes()),
                ]
                .concat(),
            ));
            let pos = [0f32; 6].iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<_>>();
            refs_chunk.extend(rec(b"ACHR", a, &[sub(b"NAME", &base.to_le_bytes()), sub(b"DATA", &pos)].concat()));
        }
        bytes.extend(group(*b"STAT", 0, &rec(b"STAT", b + 5, &sub(b"EDID", b"T131H2Mark\0"))));
        bytes.extend(group(
            *b"PACK",
            0,
            &[
                rec(b"PACK", pkg_h8, &make_pkg(marker_a, 8, 1)),
                rec(b"PACK", pkg_h9, &make_pkg(marker_b, 9, 1)),
            ]
            .concat(),
        ));
        bytes.extend(group(*b"NPC_", 0, &npcs));
        let ma_pos = [25f32, 0., 0., 0., 0., 0.].iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<_>>();
        let mb_pos = [0f32, 500., 0., 0., 0., 0.].iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<_>>();
        refs_chunk.extend(rec(b"REFR", marker_a, &[sub(b"NAME", &(b + 5).to_le_bytes()), sub(b"DATA", &ma_pos)].concat()));
        refs_chunk.extend(rec(b"REFR", marker_b, &[sub(b"NAME", &(b + 5).to_le_bytes()), sub(b"DATA", &mb_pos)].concat()));
        // 3 PGRD points: 0=(0,0,0), 1=(25,0,0), 2=(0,500,0); edges 0<->1, 0<->2, 1<->2.
        let mut pts = [0u8; 48];
        pts[12] = 2; // pt 0: 2 connections
        pts[16..20].copy_from_slice(&25f32.to_le_bytes());
        pts[28] = 2; // pt 1: 2 connections
        pts[36..40].copy_from_slice(&500f32.to_le_bytes());
        pts[44] = 2; // pt 2: 2 connections
        let pgrr: Vec<u8> = [1u16, 2, 0, 2, 0, 1].iter().flat_map(|v| v.to_le_bytes()).collect();
        let pgrd = rec(
            b"PGRD",
            b + 30,
            &[sub(b"DATA", &[3, 0]), sub(b"PGRP", &pts), sub(b"PGRR", &pgrr)].concat(),
        );
        let cell = [
            rec(b"CELL", cell_a, &[sub(b"EDID", b"T131H2Cell\0"), sub(b"DATA", &[1])].concat()),
            group(cell_a.to_le_bytes(), 6, &[group(cell_a.to_le_bytes(), 9, &refs_chunk), pgrd].concat()),
        ]
        .concat();
        bytes.extend(group(*b"CELL", 0, &cell));

        let plugins = [fnv_esm::Plugin::parse(&bytes, "T131H2.esm".into()).unwrap()];
        let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
        let mut nav = NavGraph::default();
        let grid = PathGrids::load(
            &lo,
            &schema,
            &fnv_world::WorldIndex::build(&lo, &schema),
            &mut nav,
        );

        let make_game = || {
            let mut script = nvf_play::script::ScriptState::over_plugins(&plugins);
            let g = &mut script.rt.as_mut().unwrap().game;
            g.cfg.package_interval = Some(1.);
            // Set GameHour to 8.0 so `pkg_h8` (8..9) is active.
            let cur_h = g.package_clock().map_or(0.0, |c| c.hour);
            let delta = (8.2 - cur_h).rem_euclid(24.0);
            if delta > 0.0 {
                let _ = g.world.advance_hours(delta);
            }
            script
        };

        let make_res = |drawn1: bool| {
            [
                Resident { actor: actor_ids[0], speed: 100., drawn: false, held: false },
                Resident { actor: actor_ids[1], speed: 100., drawn: drawn1, held: false },
            ]
        };

        // Case (a): Undrawn -> Drawn handoff after budget deferral MUST preserve exact 25u movement!
        let mut s_unb = make_game();
        let mut s_def = make_game();
        let mut sch_unb = Schedule::default();
        let mut sch_def = Schedule::default();
        {
            let g_unb = &mut s_unb.rt.as_mut().unwrap().game;
            let g_def = &mut s_def.rt.as_mut().unwrap().game;
            sch_unb.tick_with_budget(g_unb, Some(&grid), &nav, make_res(false), 0.25, None, None);
            sch_def.tick_with_budget(g_def, Some(&grid), &nav, make_res(false), 0.25, None, Some(std::time::Duration::ZERO));
            // Actor 1 was deferred on frame 0 under budget=0.
            assert_eq!(pose(g_def, actor_ids[1]).unwrap().1[0], 0.0);
            // Frame 1: Actor 1 becomes DRAWN! Debt MUST settle before drawn handoff.
            sch_unb.tick_with_budget(g_unb, Some(&grid), &nav, make_res(true), 0.0, None, None);
            sch_def.tick_with_budget(g_def, Some(&grid), &nav, make_res(true), 0.0, None, Some(std::time::Duration::ZERO));
            assert_eq!(
                pose(g_def, actor_ids[1]).unwrap().1,
                pose(g_unb, actor_ids[1]).unwrap().1,
                "Case (a): deferred undrawn -> drawn handoff must match unbounded position exactly"
            );
            assert!(
                (pose(g_def, actor_ids[1]).unwrap().1[0] - 25.0).abs() < 1e-3,
                "Case (a): actor 1 must have reached x=25 before drawn handoff"
            );
            assert!(
                g_def.extra.get(&actor_ids[1]).is_some_and(|e| e.package_goal_met),
                "Case (a): actor 1 arrival at marker_a must fire before drawn handoff"
            );
        }

        // Case (b): Intervening trip arrival MUST settle deferred debt before trip runs!
        let mut s_unb = make_game();
        let mut s_def = make_game();
        let mut sch_unb = Schedule::default();
        let mut sch_def = Schedule::default();
        {
            let g_unb = &mut s_unb.rt.as_mut().unwrap().game;
            let g_def = &mut s_def.rt.as_mut().unwrap().game;
            sch_unb.tick_with_budget(g_unb, Some(&grid), &nav, make_res(false), 0.25, None, None);
            sch_def.tick_with_budget(g_def, Some(&grid), &nav, make_res(false), 0.25, None, Some(std::time::Duration::ZERO));
            // Advance into hour 9 and run a short trip (0.001h -> tiny trip budget, so only
            // settling the hour-8 debt reaches marker_a at x=25!).
            let _ = g_unb.world.advance_hours(1.0);
            let _ = g_def.world.advance_hours(1.0);
            sch_unb.tick_with_budget(g_unb, Some(&grid), &nav, make_res(false), 0.0, Some(0.002), None);
            sch_def.tick_with_budget(g_def, Some(&grid), &nav, make_res(false), 0.0, Some(0.002), Some(std::time::Duration::ZERO));
            assert_eq!(
                pose(g_def, actor_ids[1]).unwrap().1,
                pose(g_unb, actor_ids[1]).unwrap().1,
                "Case (b): deferred debt before intervening trip must match unbounded position exactly"
            );
        }

        // Case (c): Hour-boundary package switch MUST settle hour-8 debt under pkg_h8
        // (reaching marker_a at x=25!) and charge ONLY hour-9 dt (0.25s = 25u) to pkg_h9!
        let mut s_unb = make_game();
        let mut s_def = make_game();
        let mut sch_unb = Schedule::default();
        let mut sch_def = Schedule::default();
        {
            let g_unb = &mut s_unb.rt.as_mut().unwrap().game;
            let g_def = &mut s_def.rt.as_mut().unwrap().game;
            sch_unb.tick_with_budget(g_unb, Some(&grid), &nav, make_res(false), 0.25, None, None);
            sch_def.tick_with_budget(g_def, Some(&grid), &nav, make_res(false), 0.25, None, Some(std::time::Duration::ZERO));
            // Roll across hour 8 -> hour 9 (`pkg_h8` expires, `pkg_h9` starts!).
            let _ = g_unb.world.advance_hours(1.0);
            let _ = g_def.world.advance_hours(1.0);
            sch_unb.tick_with_budget(g_unb, Some(&grid), &nav, make_res(false), 0.25, None, None);
            sch_def.tick_with_budget(g_def, Some(&grid), &nav, make_res(false), 0.25, None, None);
            let p_unb = pose(g_unb, actor_ids[1]).unwrap().1;
            let p_def = pose(g_def, actor_ids[1]).unwrap().1;
            assert_eq!(
                g_def.extra.get(&actor_ids[1]).and_then(|e| e.current_package),
                Some(FormId(pkg_h9)),
                "Case (c): hour 9 must activate pkg_h9"
            );
            assert_eq!(
                p_def, p_unb,
                "Case (c): hour-boundary deferred debt must settle under pkg_h8 and charge only hour-9 dt to pkg_h9 (def={p_def:?} unb={p_unb:?})"
            );
            assert!(
                p_def[0] > 20.0 && p_def[1] > 20.0 && p_def[1] < 35.0,
                "Case (c): actor 1 must have reached x=25 under pkg_h8 then walked ~25u (NOT 50u!) toward y=500 under pkg_h9, got {p_def:?}"
            );
        }
    }

    #[test]
    fn t131_c2_m1_connect_invalidates_cached_failed_walk_and_local_leg_without_trip() {
        use super::{pose, NavGraph, PathGrids, Place, Resident, Schedule, Space};
        let sub = |sig: &[u8; 4], data: &[u8]| {
            let mut v = sig.to_vec();
            v.extend((data.len() as u16).to_le_bytes());
            v.extend(data);
            v
        };
        let rec = |sig: &[u8; 4], id: u32, body: &[u8]| {
            let mut v = sig.to_vec();
            v.extend((body.len() as u32).to_le_bytes());
            v.extend([0u8; 4]);
            v.extend(id.to_le_bytes());
            v.extend([0u8; 4]);
            v.extend(body);
            v
        };
        let group = |label: [u8; 4], ty: u32, body: &[u8]| {
            let mut v = b"GRUP".to_vec();
            v.extend(((body.len() + 20) as u32).to_le_bytes());
            v.extend(label);
            v.extend(ty.to_le_bytes());
            v.extend([0u8; 4]);
            v.extend(body);
            v
        };
        let b = 0xE400u32;
        let cell_a = b + 10;
        let cell_b = b + 11;
        let door_base = b + 4;
        let door_ab = b + 12;
        let door_ba = b + 13;
        let marker_b = b + 20;
        let pkg_id = b + 1;
        let base_npc = b + 40;
        let actor = b + 60;
        let h = sub(
            b"HEDR",
            &[1f32.to_le_bytes(), 1u32.to_le_bytes(), 4096u32.to_le_bytes()].concat(),
        );
        let mut bytes = rec(b"TES4", 0, &h);
        bytes[8] = 1;
        let pkg_body = [
            sub(b"EDID", b"T131M1Pkg\0"),
            sub(b"PKDT", &[0, 0, 0, 0, 6, 0, 0, 0]),
            sub(b"PLDT", &[[0; 4], marker_b.to_le_bytes(), [0; 4]].concat()),
            sub(b"PSDT", &[255, 255, 0, 255, 0, 0, 0, 0]),
        ]
        .concat();
        bytes.extend(group(*b"DOOR", 0, &rec(b"DOOR", door_base, &sub(b"EDID", b"T131M1Door\0"))));
        bytes.extend(group(*b"STAT", 0, &rec(b"STAT", b + 5, &sub(b"EDID", b"T131M1Mark\0"))));
        bytes.extend(group(*b"PACK", 0, &rec(b"PACK", pkg_id, &pkg_body)));
        bytes.extend(group(
            *b"NPC_",
            0,
            &rec(b"NPC_", base_npc, &[sub(b"EDID", b"T131M1Npc\0"), sub(b"PKID", &pkg_id.to_le_bytes())].concat()),
        ));
        let zpos = [0f32; 6].iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<_>>();
        let d_pos = [100f32, 0., 0., 0., 0., 0.].iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<_>>();
        let xtel_ab = [&door_ba.to_le_bytes()[..], &zpos[..]].concat();
        let xtel_ba = [&door_ab.to_le_bytes()[..], &d_pos[..]].concat();
        let refs_a = [
            rec(b"ACHR", actor, &[sub(b"NAME", &base_npc.to_le_bytes()), sub(b"DATA", &zpos)].concat()),
            rec(b"REFR", door_ab, &[sub(b"NAME", &door_base.to_le_bytes()), sub(b"DATA", &d_pos), sub(b"XTEL", &xtel_ab)].concat()),
        ]
        .concat();
        let refs_b = [
            rec(b"REFR", marker_b, &[sub(b"NAME", &(b + 5).to_le_bytes()), sub(b"DATA", &d_pos)].concat()),
            rec(b"REFR", door_ba, &[sub(b"NAME", &door_base.to_le_bytes()), sub(b"DATA", &zpos), sub(b"XTEL", &xtel_ba)].concat()),
        ]
        .concat();
        // Give cell_a a 2-point PGRD (0,0)->(100,0); leave cell_b PGRD-less (virtual anchor on connect).
        let mut pts = [0u8; 32];
        pts[12] = 1;
        pts[28] = 1;
        pts[16..20].copy_from_slice(&100f32.to_le_bytes());
        let pgrd_a = rec(b"PGRD", b + 30, &[sub(b"DATA", &[2, 0]), sub(b"PGRP", &pts), sub(b"PGRR", &[1, 0, 0, 0])].concat());
        let cell_a_rec = [
            rec(b"CELL", cell_a, &[sub(b"EDID", b"T131M1A\0"), sub(b"DATA", &[1])].concat()),
            group(cell_a.to_le_bytes(), 6, &[group(cell_a.to_le_bytes(), 9, &refs_a), pgrd_a].concat()),
        ]
        .concat();
        let cell_b_rec = [
            rec(b"CELL", cell_b, &[sub(b"EDID", b"T131M1B\0"), sub(b"DATA", &[1])].concat()),
            group(cell_b.to_le_bytes(), 6, &group(cell_b.to_le_bytes(), 9, &refs_b)),
        ]
        .concat();
        bytes.extend(group(*b"CELL", 0, &[cell_a_rec, cell_b_rec].concat()));

        let plugins = [fnv_esm::Plugin::parse(&bytes, "T131M1.esm".into()).unwrap()];
        let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
        let nav = NavGraph::default();
        // Assemble PathGrids WITHOUT connecting doors first so the first walk FAILS and caches `failed_walk`!
        let raw_grids = fnv_world::pathgrid::PathGrid::from_load_order(&lo);
        let mut grid = PathGrids::assemble(raw_grids, |cid| Some(Space::Interior(cid)));
        let mut script = nvf_play::script::ScriptState::over_plugins(&plugins);
        let g = &mut script.rt.as_mut().unwrap().game;
        g.cfg.package_interval = Some(1.);
        let member = Resident { actor: FormId(actor), speed: 100., drawn: false, held: false };
        let mut schedule = Schedule::default();

        // Tick 0: walk fails (no portal connected yet) and caches `failed_walk` (4s retry window)!
        assert_eq!(schedule.tick_with_budget(g, Some(&grid), &nav, [member], 1.0, None, None), 0);
        assert!(schedule.clocks[&FormId(actor)].failed_walk.is_some());
        let gen0 = grid.toggle_generation();

        // Real `PathGrids::connect` adds the portal WITHOUT any trip reset or presence_serial bump!
        grid.connect(
            Place { space: Space::Interior(cell_a), pos: [100., 0., 0.] },
            Place { space: Space::Interior(cell_b), pos: [0., 0., 0.] },
            fnv_nav::graph::DoorEdge {
                door: door_ab,
                to_door: door_ba,
                arrival: [0., 0., 0.],
                arrival_heading: 0.,
                door_at: Some([100., 0., 0.]),
                to: 0,
            },
        );
        assert!(grid.toggle_generation() > gen0, "connect must advance toggle_generation");

        // Tick 1 (1s later, well inside 4s failed_walk cooldown, NO trip reset!):
        // Changed `grid_gen` immediately invalidates `failed_walk` and actor crosses into cell_b!
        let moved = schedule.tick_with_budget(g, Some(&grid), &nav, [member], 1.0, None, None);
        assert_eq!(moved, 1, "connect advancing toggle_generation must immediately invalidate failed_walk");
        assert_eq!(pose(g, FormId(actor)).unwrap().0, FormId(cell_b));
    }

    /// T131 Cycle-3 H2 regression: 3 actors across 2 consecutive zero-budget frames
    /// (`0.25s` at hour 8, `0.25s` at hour 9) so actor 3 accumulates TWO separate
    /// deferred intervals before frame 2. Proves bit-for-bit parity against unbounded
    /// service across ALL FOUR variants:
    /// 1. `draw` handoff at frame 2 (`dt = 0.0`)
    /// 2. `trip` (`0.0001` hours) at frame 2
    /// 3. `stay` undrawn at frame 2
    /// 4. Same-hour active-package switch under deferral (plus 3-hour multi-rollover control!)
    #[test]
    fn t131_c3_h2_three_actor_multi_defer_draw_trip_stay_and_same_hour_switch() {
        use super::{pose, NavGraph, PathGrids, Resident, Schedule};
        let sub = |sig: &[u8; 4], data: &[u8]| {
            let mut v = sig.to_vec();
            v.extend((data.len() as u16).to_le_bytes());
            v.extend(data);
            v
        };
        let rec = |sig: &[u8; 4], id: u32, body: &[u8]| {
            let mut v = sig.to_vec();
            v.extend((body.len() as u32).to_le_bytes());
            v.extend([0u8; 4]);
            v.extend(id.to_le_bytes());
            v.extend([0u8; 4]);
            v.extend(body);
            v
        };
        let group = |label: [u8; 4], ty: u32, body: &[u8]| {
            let mut v = b"GRUP".to_vec();
            v.extend(((body.len() + 20) as u32).to_le_bytes());
            v.extend(label);
            v.extend(ty.to_le_bytes());
            v.extend([0u8; 4]);
            v.extend(body);
            v
        };
        let b = 0xE600u32;
        let cell_a = b + 10;
        let marker_a = b + 20; // (25, 0, 0)
        let marker_b = b + 21; // (0, 500, 0)
        let marker_c = b + 22; // (500, 500, 0)
        let pkg_h8 = b + 1; // Travel to marker_a, hour 8..9
        let pkg_h9 = b + 2; // Travel to marker_b, hour 9..10
        let pkg_h10 = b + 3; // Travel to marker_c, hour 10..11
        let pkg_alt_h8 = b + 4; // Travel to marker_b, hour 8..9 (script-switched same-hour pkg)
        let schema = fnv_esm::Schema::load_dir(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/oblivion"),
        )
        .unwrap();
        let h = sub(
            b"HEDR",
            &[1f32.to_le_bytes(), 1u32.to_le_bytes(), 4096u32.to_le_bytes()].concat(),
        );
        let mut bytes = rec(b"TES4", 0, &h);
        bytes[8] = 1;
        let make_glob = |id: u32, edid: &[u8], val: f32| {
            rec(
                b"GLOB",
                id,
                &[sub(b"EDID", edid), sub(b"FNAM", b"f"), sub(b"FLTV", &val.to_le_bytes())].concat(),
            )
        };
        bytes.extend(group(
            *b"GLOB",
            0,
            &[
                make_glob(b + 80, b"GameYear\0", 433.0),
                make_glob(b + 81, b"GameMonth\0", 7.0),
                make_glob(b + 82, b"GameDay\0", 27.0),
                make_glob(b + 83, b"GameDaysPassed\0", 1.0),
                make_glob(b + 84, b"GameHour\0", 8.2),
            ]
            .concat(),
        ));
        let make_pkg = |marker: u32, start_hour: u8, dur: u8| {
            [
                sub(b"EDID", format!("T131C3Pkg{start_hour}_{marker:X}\0").as_bytes()),
                sub(b"PKDT", &[0, 0, 0, 0, 6, 0, 0, 0]),
                sub(b"PLDT", &[[0; 4], marker.to_le_bytes(), [0; 4]].concat()),
                sub(b"PSDT", &[255, 255, 0, start_hour, dur, 0, 0, 0]),
            ]
            .concat()
        };
        let zpos = [0f32; 6].iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<_>>();
        let mut npcs = Vec::new();
        let mut refs_chunk = Vec::new();
        let mut actor_ids = Vec::new();
        for i in 0..3u32 {
            let base = b + 40 + i;
            let actor = b + 60 + i;
            actor_ids.push(FormId(actor));
            npcs.extend(rec(
                b"NPC_",
                base,
                &[
                    sub(b"EDID", format!("T131C3Npc{i}\0").as_bytes()),
                    sub(b"PKID", &pkg_h8.to_le_bytes()),
                    sub(b"PKID", &pkg_h9.to_le_bytes()),
                    sub(b"PKID", &pkg_h10.to_le_bytes()),
                ]
                .concat(),
            ));
            refs_chunk.extend(rec(
                b"ACHR",
                actor,
                &[sub(b"NAME", &base.to_le_bytes()), sub(b"DATA", &zpos)].concat(),
            ));
        }
        bytes.extend(group(*b"STAT", 0, &rec(b"STAT", b + 5, &sub(b"EDID", b"T131C3Mark\0"))));
        bytes.extend(group(
            *b"PACK",
            0,
            &[
                rec(b"PACK", pkg_h8, &make_pkg(marker_a, 8, 1)),
                rec(b"PACK", pkg_h9, &make_pkg(marker_b, 9, 1)),
                rec(b"PACK", pkg_h10, &make_pkg(marker_c, 10, 1)),
                rec(b"PACK", pkg_alt_h8, &make_pkg(marker_b, 8, 1)),
            ]
            .concat(),
        ));
        bytes.extend(group(*b"NPC_", 0, &npcs));
        let ma_pos = [25f32, 0., 0., 0., 0., 0.].iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<_>>();
        let mb_pos = [0f32, 500., 0., 0., 0., 0.].iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<_>>();
        let mc_pos = [500f32, 500., 0., 0., 0., 0.].iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<_>>();
        refs_chunk.extend(rec(b"REFR", marker_a, &[sub(b"NAME", &(b + 5).to_le_bytes()), sub(b"DATA", &ma_pos)].concat()));
        refs_chunk.extend(rec(b"REFR", marker_b, &[sub(b"NAME", &(b + 5).to_le_bytes()), sub(b"DATA", &mb_pos)].concat()));
        refs_chunk.extend(rec(b"REFR", marker_c, &[sub(b"NAME", &(b + 5).to_le_bytes()), sub(b"DATA", &mc_pos)].concat()));
        // 4 PGRD points: 0=(0,0,0), 1=(25,0,0), 2=(0,500,0), 3=(500,500,0); complete graph K4.
        let mut pts = [0u8; 64];
        pts[12] = 3; // pt 0
        pts[16..20].copy_from_slice(&25f32.to_le_bytes());
        pts[28] = 3; // pt 1
        pts[36..40].copy_from_slice(&500f32.to_le_bytes());
        pts[44] = 3; // pt 2
        pts[48..52].copy_from_slice(&500f32.to_le_bytes());
        pts[52..56].copy_from_slice(&500f32.to_le_bytes());
        pts[60] = 3; // pt 3
        let pgrr: Vec<u8> = [1u16, 2, 3, 0, 2, 3, 0, 1, 3, 0, 1, 2]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        let pgrd = rec(
            b"PGRD",
            b + 30,
            &[sub(b"DATA", &[4, 0]), sub(b"PGRP", &pts), sub(b"PGRR", &pgrr)].concat(),
        );
        let cell = [
            rec(b"CELL", cell_a, &[sub(b"EDID", b"T131C3Cell\0"), sub(b"DATA", &[1])].concat()),
            group(cell_a.to_le_bytes(), 6, &[group(cell_a.to_le_bytes(), 9, &refs_chunk), pgrd].concat()),
        ]
        .concat();
        bytes.extend(group(*b"CELL", 0, &cell));

        let plugins = [fnv_esm::Plugin::parse(&bytes, "T131C3.esm".into()).unwrap()];
        let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
        let mut nav = NavGraph::default();
        let grid = PathGrids::load(
            &lo,
            &schema,
            &fnv_world::WorldIndex::build(&lo, &schema),
            &mut nav,
        );

        let make_game = || {
            let mut script = nvf_play::script::ScriptState::over_plugins(&plugins);
            let g = &mut script.rt.as_mut().unwrap().game;
            g.cfg.package_interval = Some(1.);
            let cur_h = g.package_clock().map_or(0.0, |c| c.hour);
            let delta = (8.2 - cur_h).rem_euclid(24.0);
            if delta > 0.0 {
                let _ = g.world.advance_hours(delta);
            }
            script
        };
        let make_res = |drawn2: bool| {
            [
                Resident { actor: actor_ids[0], speed: 100., drawn: false, held: false },
                Resident { actor: actor_ids[1], speed: 100., drawn: false, held: false },
                Resident { actor: actor_ids[2], speed: 100., drawn: drawn2, held: false },
            ]
        };

        // Helper: run frames 0 (hour 8, 0.25s) and 1 (hour 9, 0.25s) with budget=0 on
        // bounded and budget=None on unbounded, proving actor 2 enters frame 2 with BOTH
        // hour-8 and hour-9 intervals still queued!
        let run_two_deferred_frames = |g_unb: &mut fnv_game::Game<'_>,
                                       g_def: &mut fnv_game::Game<'_>,
                                       sch_unb: &mut Schedule,
                                       sch_def: &mut Schedule| {
            sch_unb.tick_with_budget(g_unb, Some(&grid), &nav, make_res(false), 0.25, None, None);
            sch_def.tick_with_budget(
                g_def,
                Some(&grid),
                &nav,
                make_res(false),
                0.25,
                None,
                Some(std::time::Duration::ZERO),
            );
            let _ = g_unb.world.advance_hours(1.0);
            let _ = g_def.world.advance_hours(1.0);
            sch_unb.tick_with_budget(g_unb, Some(&grid), &nav, make_res(false), 0.25, None, None);
            sch_def.tick_with_budget(
                g_def,
                Some(&grid),
                &nav,
                make_res(false),
                0.25,
                None,
                Some(std::time::Duration::ZERO),
            );
            // Actor 2 was deferred on BOTH frame 0 (hour 8) and frame 1 (hour 9):
            // queue carries [Walk(h8), Refresh(h9), Walk(h9)]!
            assert_eq!(pose(g_def, actor_ids[2]).unwrap().1, [0.0, 0.0, 0.0]);
            assert_eq!(sch_def.clocks[&actor_ids[2]].deferred.len(), 3);
            assert_eq!(sch_def.clocks[&actor_ids[2]].elapsed, 0.0);
        };

        // Variant 1: `draw` handoff at frame 2 (`dt = 0.0`).
        {
            let mut s_unb = make_game();
            let mut s_def = make_game();
            let mut sch_unb = Schedule::default();
            let mut sch_def = Schedule::default();
            let g_unb = &mut s_unb.rt.as_mut().unwrap().game;
            let g_def = &mut s_def.rt.as_mut().unwrap().game;
            run_two_deferred_frames(g_unb, g_def, &mut sch_unb, &mut sch_def);
            sch_unb.tick_with_budget(g_unb, Some(&grid), &nav, make_res(true), 0.0, None, None);
            sch_def.tick_with_budget(
                g_def,
                Some(&grid),
                &nav,
                make_res(true),
                0.0,
                None,
                Some(std::time::Duration::ZERO),
            );
            assert_eq!(
                pose(g_def, actor_ids[2]).unwrap().1,
                pose(g_unb, actor_ids[2]).unwrap().1,
                "Variant 1 (draw): actor 2 must settle BOTH hour-8 and hour-9 intervals in order"
            );
            assert_eq!(
                g_def.extra.get(&actor_ids[2]).and_then(|e| e.current_package),
                Some(FormId(pkg_h9))
            );
            assert!(sch_def.clocks[&actor_ids[2]].deferred.is_empty());
        }

        // Variant 2: `trip` (`0.0001` hours) at frame 2.
        {
            let mut s_unb = make_game();
            let mut s_def = make_game();
            let mut sch_unb = Schedule::default();
            let mut sch_def = Schedule::default();
            let g_unb = &mut s_unb.rt.as_mut().unwrap().game;
            let g_def = &mut s_def.rt.as_mut().unwrap().game;
            run_two_deferred_frames(g_unb, g_def, &mut sch_unb, &mut sch_def);
            sch_unb.tick_with_budget(g_unb, Some(&grid), &nav, make_res(false), 0.0, Some(0.0001), None);
            sch_def.tick_with_budget(
                g_def,
                Some(&grid),
                &nav,
                make_res(false),
                0.0,
                Some(0.0001),
                Some(std::time::Duration::ZERO),
            );
            assert_eq!(
                pose(g_def, actor_ids[2]).unwrap().1,
                pose(g_unb, actor_ids[2]).unwrap().1,
                "Variant 2 (trip): actor 2 must settle BOTH hour-8 and hour-9 intervals before trip"
            );
            assert_eq!(
                g_def.extra.get(&actor_ids[2]).and_then(|e| e.current_package),
                Some(FormId(pkg_h9))
            );
            assert!(sch_def.clocks[&actor_ids[2]].deferred.is_empty());
        }

        // Variant 3: `stay` undrawn at frame 2 (`dt = 0.0`, actor 2's turn under cursor!).
        {
            let mut s_unb = make_game();
            let mut s_def = make_game();
            let mut sch_unb = Schedule::default();
            let mut sch_def = Schedule::default();
            let g_unb = &mut s_unb.rt.as_mut().unwrap().game;
            let g_def = &mut s_def.rt.as_mut().unwrap().game;
            run_two_deferred_frames(g_unb, g_def, &mut sch_unb, &mut sch_def);
            sch_unb.tick_with_budget(g_unb, Some(&grid), &nav, make_res(false), 0.0, None, None);
            sch_def.tick_with_budget(
                g_def,
                Some(&grid),
                &nav,
                make_res(false),
                0.0,
                None,
                Some(std::time::Duration::ZERO),
            );
            assert_eq!(
                pose(g_def, actor_ids[2]).unwrap().1,
                pose(g_unb, actor_ids[2]).unwrap().1,
                "Variant 3 (stay): actor 2 must settle BOTH hour-8 and hour-9 intervals identically"
            );
            assert_eq!(
                g_def.extra.get(&actor_ids[2]).and_then(|e| e.current_package),
                Some(FormId(pkg_h9))
            );
            assert!(sch_def.clocks[&actor_ids[2]].deferred.is_empty());
        }

        // Variant 4: Same-hour active-package switch under deferral (NO hour change!).
        // Frame 0 (hour 8, dt=0.25): actor 2 deferred under `pkg_h8` (marker_a at x=25).
        // Between Frame 0 and Frame 1 (STILL hour 8): script switches actor 2 to `pkg_alt_h8`
        // (marker_b at y=500).
        // Frame 1 (hour 8, dt=1.0, STILL budget=0): actor 2 deferred AGAIN under `pkg_alt_h8`!
        // Frame 2 (draw): MUST settle 0.25s under `pkg_h8` (reaching x=25) AND THEN 1.0s under
        // `pkg_alt_h8` (walking 100u toward y=500) — matching unbounded bit-for-bit!
        {
            let mut s_unb = make_game();
            let mut s_def = make_game();
            let mut sch_unb = Schedule::default();
            let mut sch_def = Schedule::default();
            let g_unb = &mut s_unb.rt.as_mut().unwrap().game;
            let g_def = &mut s_def.rt.as_mut().unwrap().game;
            sch_unb.tick_with_budget(g_unb, Some(&grid), &nav, make_res(false), 0.25, None, None);
            sch_def.tick_with_budget(
                g_def,
                Some(&grid),
                &nav,
                make_res(false),
                0.25,
                None,
                Some(std::time::Duration::ZERO),
            );
            // Same-hour external script package switch on actor 2 (hour remains 8!):
            // use real `script_package` + `evaluate_package` (exact `AddScriptPackage` path).
            g_unb.extra.entry(actor_ids[2]).or_default().script_package = Some(FormId(pkg_alt_h8));
            assert_eq!(g_unb.evaluate_package(actor_ids[2]), Some(FormId(pkg_alt_h8)));
            g_def.extra.entry(actor_ids[2]).or_default().script_package = Some(FormId(pkg_alt_h8));
            assert_eq!(g_def.evaluate_package(actor_ids[2]), Some(FormId(pkg_alt_h8)));
            // Frame 1 (STILL hour 8, dt=1.0 so actor 2 is due again, STILL budget=0 -> A1 serviced, A2 deferred!).
            sch_unb.tick_with_budget(g_unb, Some(&grid), &nav, make_res(false), 1.0, None, None);
            sch_def.tick_with_budget(
                g_def,
                Some(&grid),
                &nav,
                make_res(false),
                1.0,
                None,
                Some(std::time::Duration::ZERO),
            );
            // Actor 2 must carry TWO separate package-tagged steps (`pkg_h8` then `pkg_alt_h8`)!
            assert_eq!(sch_def.clocks[&actor_ids[2]].deferred.len(), 2);
            // Frame 2 (draw handoff): both steps settle in exact order!
            sch_unb.tick_with_budget(g_unb, Some(&grid), &nav, make_res(true), 0.0, None, None);
            sch_def.tick_with_budget(
                g_def,
                Some(&grid),
                &nav,
                make_res(true),
                0.0,
                None,
                Some(std::time::Duration::ZERO),
            );
            let p_unb = pose(g_unb, actor_ids[2]).unwrap().1;
            let p_def = pose(g_def, actor_ids[2]).unwrap().1;
            assert_eq!(
                p_def, p_unb,
                "Variant 4 (same-hour package switch): bounded must match unbounded bit-for-bit (def={p_def:?} unb={p_unb:?})"
            );
            assert_eq!(
                g_def.extra.get(&actor_ids[2]).and_then(|e| e.package_goal_met_at),
                g_unb.extra.get(&actor_ids[2]).and_then(|e| e.package_goal_met_at),
                "Variant 4: prior package arrival timestamp must match unbounded"
            );
            assert!(
                g_def.extra.get(&actor_ids[2]).and_then(|e| e.package_goal_met_at).is_some(),
                "Variant 4: prior arrival record must not be lost across same-hour switch"
            );
            assert!(
                p_def[0] > 15.0 && p_def[1] > 90.0,
                "Variant 4: actor 2 must have walked x=25 under pkg_h8 then 100u toward y=500 under pkg_alt_h8, got {p_def:?}"
            );
        }

        // Bonus control: 3-hour rollover (`hour 8 -> 9 -> 10`) with two consecutive deferred
        // frames followed by hour-10 settlement proves chronological `Refresh` replay
        // preserves hour-9 work even after the calendar has already advanced to hour 10!
        {
            let mut s_unb = make_game();
            let mut s_def = make_game();
            let mut sch_unb = Schedule::default();
            let mut sch_def = Schedule::default();
            let g_unb = &mut s_unb.rt.as_mut().unwrap().game;
            let g_def = &mut s_def.rt.as_mut().unwrap().game;
            run_two_deferred_frames(g_unb, g_def, &mut sch_unb, &mut sch_def);
            let _ = g_unb.world.advance_hours(1.0);
            let _ = g_def.world.advance_hours(1.0);
            sch_unb.tick_with_budget(g_unb, Some(&grid), &nav, make_res(false), 0.25, None, None);
            sch_def.tick_with_budget(g_def, Some(&grid), &nav, make_res(false), 0.25, None, None);
            assert_eq!(
                pose(g_def, actor_ids[2]).unwrap().1,
                pose(g_unb, actor_ids[2]).unwrap().1,
                "3-hour rollover control: hour-8, hour-9, and hour-10 intervals must all match unbounded"
            );
            assert_eq!(
                g_def.extra.get(&actor_ids[2]).and_then(|e| e.current_package),
                Some(FormId(pkg_h10))
            );
        }
    }

    /// T131 Cycle-4 H2a + H2b + M4 regression: exact Codex counterexamples comparing
    /// `budget = Duration::ZERO` vs `budget = None` on position, `current_package`,
    /// `package_held`, `package_goal_met_at`, and real `OnPackageDone` VM `BlockRun` count:
    /// 1. `H2a`: `Must Reach Location` (`flags = 2`) and `Must Complete` (`flags = 4`) across
    ///    slow 3-actor 3-hour rollover (`0.05s/frame`, 2 zero-budget frames -> settlement),
    ///    plus `flags = 0` control!
    /// 2. `H2b`: Same-hour external package switch with real `OnPackageDone` actor script
    ///    asserting exact coordinates, `package_goal_met_at == Some(...)`, and `OnPackageDone`
    ///    firing strictly ONCE (`== 1`, matching unbounded!).
    /// 3. `M4`: Speed change (`40 u/s` for `0.25s`, then `100 u/s` + `0 dt` draw handoff)
    ///    asserting actor 3 stops at `x = 10.0` with `package_goal_met_at == None` and
    ///    `OnPackageDone == 0`, matching unbounded!
    #[test]
    fn t131_c4_h2_holds_same_hour_end_events_and_per_interval_speed_match_unbounded() {
        use super::{pose, NavGraph, PathGrids, Resident, Schedule};
        let schema = fnv_esm::Schema::load_dir(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/oblivion"),
        )
        .unwrap();
        let sub = |sig: &[u8; 4], data: &[u8]| {
            let mut v = sig.to_vec();
            v.extend((data.len() as u16).to_le_bytes());
            v.extend(data);
            v
        };
        let rec = |sig: &[u8; 4], id: u32, body: &[u8]| {
            let mut v = sig.to_vec();
            v.extend((body.len() as u32).to_le_bytes());
            v.extend([0u8; 4]);
            v.extend(id.to_le_bytes());
            v.extend([0u8; 4]);
            v.extend(body);
            v
        };
        let group = |label: [u8; 4], ty: u32, body: &[u8]| {
            let mut v = b"GRUP".to_vec();
            v.extend(((body.len() + 20) as u32).to_le_bytes());
            v.extend(label);
            v.extend(ty.to_le_bytes());
            v.extend([0u8; 4]);
            v.extend(body);
            v
        };

        let build_fixture = |pkg_h8_flags: u32| {
            let b = 0xE700u32;
            let cell_a = b + 10;
            let marker_a = b + 20; // (25, 0, 0)
            let marker_b = b + 21; // (0, 500, 0)
            let marker_c = b + 22; // (500, 500, 0)
            let pkg_h8 = b + 1;
            let pkg_h9 = b + 2;
            let pkg_h10 = b + 3;
            let pkg_alt_h8 = b + 4;
            let done_script = b + 7;
            let h = sub(
                b"HEDR",
                &[1f32.to_le_bytes(), 1u32.to_le_bytes(), 4096u32.to_le_bytes()].concat(),
            );
            let mut bytes = rec(b"TES4", 0, &h);
            bytes[8] = 1;
            let make_glob = |id: u32, edid: &[u8], val: f32| {
                rec(
                    b"GLOB",
                    id,
                    &[sub(b"EDID", edid), sub(b"FNAM", b"f"), sub(b"FLTV", &val.to_le_bytes())].concat(),
                )
            };
            bytes.extend(group(
                *b"GLOB",
                0,
                &[
                    make_glob(b + 80, b"GameYear\0", 433.0),
                    make_glob(b + 81, b"GameMonth\0", 7.0),
                    make_glob(b + 82, b"GameDay\0", 27.0),
                    make_glob(b + 83, b"GameDaysPassed\0", 1.0),
                    make_glob(b + 84, b"GameHour\0", 8.2),
                ]
                .concat(),
            ));
            // Real actor SCPT with an `OnPackageDone` block so `Game::package_goal_met`
            // emits real VM `EventKind::BlockRun { block: "OnPackageDone", .. }` events!
            let code = [0x1du16, 0, 0x10, 6, fnv_game::game::event::ON_PACKAGE_DONE, 4, 0, 0x11, 0]
                .into_iter()
                .flat_map(u16::to_le_bytes)
                .collect::<Vec<_>>();
            let mut head = [0u8; 20];
            head[8] = code.len() as u8;
            bytes.extend(group(
                *b"SCPT",
                0,
                &rec(
                    b"SCPT",
                    done_script,
                    &[sub(b"EDID", b"T131C4DoneScpt\0"), sub(b"SCHR", &head), sub(b"SCDA", &code)].concat(),
                ),
            ));
            let make_pkg = |marker: u32, start_hour: u8, dur: u8, flags: u32| {
                let mut pkdt = [0u8; 8];
                pkdt[0..4].copy_from_slice(&flags.to_le_bytes());
                pkdt[4] = 6; // Travel
                [
                    sub(b"EDID", format!("T131C4Pkg{start_hour}_{marker:X}_{flags}\0").as_bytes()),
                    sub(b"PKDT", &pkdt),
                    sub(b"PLDT", &[[0; 4], marker.to_le_bytes(), [0; 4]].concat()),
                    sub(b"PSDT", &[255, 255, 0, start_hour, dur, 0, 0, 0]),
                ]
                .concat()
            };
            let zpos = [0f32; 6].iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<_>>();
            let mut npcs = Vec::new();
            let mut refs_chunk = Vec::new();
            let mut actor_ids = Vec::new();
            for i in 0..3u32 {
                let base = b + 40 + i;
                let actor = b + 60 + i;
                actor_ids.push(FormId(actor));
                npcs.extend(rec(
                    b"NPC_",
                    base,
                    &[
                        sub(b"EDID", format!("T131C4Npc{i}\0").as_bytes()),
                        sub(b"SCRI", &done_script.to_le_bytes()),
                        sub(b"PKID", &pkg_h8.to_le_bytes()),
                        sub(b"PKID", &pkg_h9.to_le_bytes()),
                        sub(b"PKID", &pkg_h10.to_le_bytes()),
                    ]
                    .concat(),
                ));
                refs_chunk.extend(rec(
                    b"ACHR",
                    actor,
                    &[sub(b"NAME", &base.to_le_bytes()), sub(b"DATA", &zpos)].concat(),
                ));
            }
            bytes.extend(group(*b"STAT", 0, &rec(b"STAT", b + 5, &sub(b"EDID", b"T131C4Mark\0"))));
            bytes.extend(group(
                *b"PACK",
                0,
                &[
                    rec(b"PACK", pkg_h8, &make_pkg(marker_a, 8, 1, pkg_h8_flags)),
                    rec(b"PACK", pkg_h9, &make_pkg(marker_b, 9, 1, 0)),
                    rec(b"PACK", pkg_h10, &make_pkg(marker_c, 10, 1, 0)),
                    rec(b"PACK", pkg_alt_h8, &make_pkg(marker_b, 8, 1, 0)),
                ]
                .concat(),
            ));
            bytes.extend(group(*b"NPC_", 0, &npcs));
            let ma_pos = [25f32, 0., 0., 0., 0., 0.].iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<_>>();
            let mb_pos = [0f32, 500., 0., 0., 0., 0.].iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<_>>();
            let mc_pos = [500f32, 500., 0., 0., 0., 0.].iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<_>>();
            refs_chunk.extend(rec(b"REFR", marker_a, &[sub(b"NAME", &(b + 5).to_le_bytes()), sub(b"DATA", &ma_pos)].concat()));
            refs_chunk.extend(rec(b"REFR", marker_b, &[sub(b"NAME", &(b + 5).to_le_bytes()), sub(b"DATA", &mb_pos)].concat()));
            refs_chunk.extend(rec(b"REFR", marker_c, &[sub(b"NAME", &(b + 5).to_le_bytes()), sub(b"DATA", &mc_pos)].concat()));
            let mut pts = [0u8; 64];
            pts[12] = 3;
            pts[16..20].copy_from_slice(&25f32.to_le_bytes());
            pts[28] = 3;
            pts[36..40].copy_from_slice(&500f32.to_le_bytes());
            pts[44] = 3;
            pts[48..52].copy_from_slice(&500f32.to_le_bytes());
            pts[52..56].copy_from_slice(&500f32.to_le_bytes());
            pts[60] = 3;
            let pgrr: Vec<u8> = [1u16, 2, 3, 0, 2, 3, 0, 1, 3, 0, 1, 2]
                .iter()
                .flat_map(|v| v.to_le_bytes())
                .collect();
            let pgrd = rec(
                b"PGRD",
                b + 30,
                &[sub(b"DATA", &[4, 0]), sub(b"PGRP", &pts), sub(b"PGRR", &pgrr)].concat(),
            );
            let cell = [
                rec(b"CELL", cell_a, &[sub(b"EDID", b"T131C4Cell\0"), sub(b"DATA", &[1])].concat()),
                group(cell_a.to_le_bytes(), 6, &[group(cell_a.to_le_bytes(), 9, &refs_chunk), pgrd].concat()),
            ]
            .concat();
            bytes.extend(group(*b"CELL", 0, &cell));
            let plugin = fnv_esm::Plugin::parse(&bytes, "T131C4.esm".into()).unwrap();
            (plugin, actor_ids, FormId(pkg_h8), FormId(pkg_h10), FormId(pkg_alt_h8))
        };

        let done_runs = |g: &fnv_game::Game<'_>, actor: FormId| {
            g.events
                .iter()
                .filter(|ev| {
                    matches!(
                        &ev.kind,
                        fnv_game::trace::EventKind::BlockRun { block, on: Some(r), .. }
                            if *r == actor && block.eq_ignore_ascii_case("OnPackageDone")
                    )
                })
                .count()
        };

        // 1. H2a: `flags = 0` (control), `flags = 2` (Must Reach Location), `flags = 4` (Must Complete)
        //    under slow 3-actor 3-hour rollover (`0.05s/frame`, 2 zero-budget frames -> settlement).
        for (flags, expected_hold) in [
            (0u32, None),
            (2u32, Some("must reach location")),
            (4u32, Some("must complete")),
        ] {
            let (plugin, actor_ids, pkg_h8, pkg_h10, _) = build_fixture(flags);
            let plugins = [plugin];
            let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
            let mut nav = NavGraph::default();
            let grid = PathGrids::load(
                &lo,
                &schema,
                &fnv_world::WorldIndex::build(&lo, &schema),
                &mut nav,
            );
            let make_game = || {
                let mut script = nvf_play::script::ScriptState::over_plugins(&plugins);
                let g = &mut script.rt.as_mut().unwrap().game;
                g.cfg.package_interval = Some(1.);
                let cur_h = g.package_clock().map_or(0.0, |c| c.hour);
                let delta = (8.2 - cur_h).rem_euclid(24.0);
                if delta > 0.0 {
                    let _ = g.world.advance_hours(delta);
                }
                script
            };
            let res = [
                Resident { actor: actor_ids[0], speed: 100., drawn: false, held: false },
                Resident { actor: actor_ids[1], speed: 100., drawn: false, held: false },
                Resident { actor: actor_ids[2], speed: 100., drawn: false, held: false },
            ];
            let mut s_unb = make_game();
            let mut s_def = make_game();
            let mut sch_unb = Schedule::default();
            let mut sch_def = Schedule::default();
            let g_unb = &mut s_unb.rt.as_mut().unwrap().game;
            let g_def = &mut s_def.rt.as_mut().unwrap().game;

            // Frame 0 (hour 8.2, dt=0.05) + Frame 1 (hour 9.2, dt=0.05) with budget=0
            sch_unb.tick_with_budget(g_unb, Some(&grid), &nav, res, 0.05, None, None);
            sch_def.tick_with_budget(g_def, Some(&grid), &nav, res, 0.05, None, Some(std::time::Duration::ZERO));
            let _ = g_unb.world.advance_hours(1.0);
            let _ = g_def.world.advance_hours(1.0);
            sch_unb.tick_with_budget(g_unb, Some(&grid), &nav, res, 0.05, None, None);
            sch_def.tick_with_budget(g_def, Some(&grid), &nav, res, 0.05, None, Some(std::time::Duration::ZERO));
            // Frame 2 (hour 10.2, dt=0.05) unbounded settlement
            let _ = g_unb.world.advance_hours(1.0);
            let _ = g_def.world.advance_hours(1.0);
            sch_unb.tick_with_budget(g_unb, Some(&grid), &nav, res, 0.05, None, None);
            sch_def.tick_with_budget(g_def, Some(&grid), &nav, res, 0.05, None, None);

            let a2 = actor_ids[2];
            assert_eq!(
                pose(g_def, a2).unwrap().1,
                pose(g_unb, a2).unwrap().1,
                "H2a flags={flags}: bounded position must match unbounded"
            );
            assert_eq!(
                g_def.extra.get(&a2).and_then(|e| e.current_package),
                g_unb.extra.get(&a2).and_then(|e| e.current_package),
                "H2a flags={flags}: active package must match unbounded"
            );
            assert_eq!(
                g_def.package_held(a2),
                g_unb.package_held(a2),
                "H2a flags={flags}: package_held must match unbounded"
            );
            assert_eq!(g_def.package_held(a2), expected_hold);
            if flags != 0 {
                assert_eq!(g_def.extra.get(&a2).and_then(|e| e.current_package), Some(pkg_h8));
                assert!((pose(g_def, a2).unwrap().1[0] - 15.0).abs() < 1e-3);
            } else {
                assert_eq!(g_def.extra.get(&a2).and_then(|e| e.current_package), Some(pkg_h10));
            }
        }

        // 2. H2b: Same-hour external switch preserves `package_goal_met_at` AND fires
        //    real `OnPackageDone` strictly ONCE (`== 1`), matching unbounded!
        {
            let (plugin, actor_ids, _, _, pkg_alt_h8) = build_fixture(0);
            let plugins = [plugin];
            let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
            let mut nav = NavGraph::default();
            let grid = PathGrids::load(
                &lo,
                &schema,
                &fnv_world::WorldIndex::build(&lo, &schema),
                &mut nav,
            );
            let make_game = || {
                let mut script = nvf_play::script::ScriptState::over_plugins(&plugins);
                let g = &mut script.rt.as_mut().unwrap().game;
                g.cfg.package_interval = Some(1.);
                let cur_h = g.package_clock().map_or(0.0, |c| c.hour);
                let delta = (8.2 - cur_h).rem_euclid(24.0);
                if delta > 0.0 {
                    let _ = g.world.advance_hours(delta);
                }
                script
            };
            let make_res = |drawn2: bool| {
                [
                    Resident { actor: actor_ids[0], speed: 100., drawn: false, held: false },
                    Resident { actor: actor_ids[1], speed: 100., drawn: false, held: false },
                    Resident { actor: actor_ids[2], speed: 100., drawn: drawn2, held: false },
                ]
            };
            let mut s_unb = make_game();
            let mut s_def = make_game();
            let mut sch_unb = Schedule::default();
            let mut sch_def = Schedule::default();
            let g_unb = &mut s_unb.rt.as_mut().unwrap().game;
            let g_def = &mut s_def.rt.as_mut().unwrap().game;
            let a2 = actor_ids[2];

            // Frame 0 (hour 8.2, dt=0.25): actor 2 deferred under `pkg_h8` (reaches x=25).
            sch_unb.tick_with_budget(g_unb, Some(&grid), &nav, make_res(false), 0.25, None, None);
            sch_def.tick_with_budget(g_def, Some(&grid), &nav, make_res(false), 0.25, None, Some(std::time::Duration::ZERO));
            // External same-hour switch to `pkg_alt_h8` via real `script_package` + `evaluate_package`.
            g_unb.extra.entry(a2).or_default().script_package = Some(pkg_alt_h8);
            assert_eq!(g_unb.evaluate_package(a2), Some(pkg_alt_h8));
            g_def.extra.entry(a2).or_default().script_package = Some(pkg_alt_h8);
            assert_eq!(g_def.evaluate_package(a2), Some(pkg_alt_h8));
            // Frame 1 (hour 8.2, dt=1.0, STILL budget=0): actor 2 deferred again under `pkg_alt_h8`.
            sch_unb.tick_with_budget(g_unb, Some(&grid), &nav, make_res(false), 1.0, None, None);
            sch_def.tick_with_budget(g_def, Some(&grid), &nav, make_res(false), 1.0, None, Some(std::time::Duration::ZERO));
            // Frame 2 (draw handoff): settle both in order.
            sch_unb.tick_with_budget(g_unb, Some(&grid), &nav, make_res(true), 0.0, None, None);
            sch_def.tick_with_budget(g_def, Some(&grid), &nav, make_res(true), 0.0, None, Some(std::time::Duration::ZERO));

            assert_eq!(pose(g_def, a2).unwrap().1, pose(g_unb, a2).unwrap().1);
            assert_eq!(g_def.extra.get(&a2).and_then(|e| e.current_package), Some(pkg_alt_h8));
            assert_eq!(
                g_def.extra.get(&a2).and_then(|e| e.package_goal_met_at),
                g_unb.extra.get(&a2).and_then(|e| e.package_goal_met_at),
                "H2b: package_goal_met_at must match unbounded after same-hour switch"
            );
            assert_eq!(g_def.extra.get(&a2).and_then(|e| e.package_goal_met_at), Some(0.0));
            assert_eq!(done_runs(g_unb, a2), 1, "H2b control: unbounded OnPackageDone runs once");
            assert_eq!(done_runs(g_def, a2), 1, "H2b: deferred OnPackageDone must fire strictly once");
        }

        // 3. M4: Speed change (`40 u/s` for `0.25s`, then `100 u/s` + `0 dt` draw handoff)
        //    must use the interval's recorded `40 u/s` speed, stopping at `x = 10.0` with
        //    `package_goal_met_at == None` and `OnPackageDone == 0`!
        {
            let (plugin, actor_ids, pkg_h8, _, _) = build_fixture(0);
            let plugins = [plugin];
            let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
            let mut nav = NavGraph::default();
            let grid = PathGrids::load(
                &lo,
                &schema,
                &fnv_world::WorldIndex::build(&lo, &schema),
                &mut nav,
            );
            let make_game = || {
                let mut script = nvf_play::script::ScriptState::over_plugins(&plugins);
                let g = &mut script.rt.as_mut().unwrap().game;
                g.cfg.package_interval = Some(1.);
                let cur_h = g.package_clock().map_or(0.0, |c| c.hour);
                let delta = (8.2 - cur_h).rem_euclid(24.0);
                if delta > 0.0 {
                    let _ = g.world.advance_hours(delta);
                }
                script
            };
            let make_res = |speed2: f32, drawn2: bool| {
                [
                    Resident { actor: actor_ids[0], speed: 100., drawn: false, held: false },
                    Resident { actor: actor_ids[1], speed: 100., drawn: false, held: false },
                    Resident { actor: actor_ids[2], speed: speed2, drawn: drawn2, held: false },
                ]
            };
            let mut s_unb = make_game();
            let mut s_def = make_game();
            let mut sch_unb = Schedule::default();
            let mut sch_def = Schedule::default();
            let g_unb = &mut s_unb.rt.as_mut().unwrap().game;
            let g_def = &mut s_def.rt.as_mut().unwrap().game;
            let a2 = actor_ids[2];

            // Frame 0: `speed = 40.0`, `dt = 0.25` -> 10u (NOT arriving at x=25!).
            sch_unb.tick_with_budget(g_unb, Some(&grid), &nav, make_res(40.0, false), 0.25, None, None);
            sch_def.tick_with_budget(
                g_def,
                Some(&grid),
                &nav,
                make_res(40.0, false),
                0.25,
                None,
                Some(std::time::Duration::ZERO),
            );
            // Frame 1: `speed = 100.0`, `dt = 0.0`, `drawn = true` handoff!
            sch_unb.tick_with_budget(g_unb, Some(&grid), &nav, make_res(100.0, true), 0.0, None, None);
            sch_def.tick_with_budget(
                g_def,
                Some(&grid),
                &nav,
                make_res(100.0, true),
                0.0,
                None,
                Some(std::time::Duration::ZERO),
            );

            assert_eq!(pose(g_def, a2).unwrap().1, pose(g_unb, a2).unwrap().1);
            assert!((pose(g_def, a2).unwrap().1[0] - 10.0).abs() < 1e-3, "M4: actor 2 must stop at x=10.0, got {:?}", pose(g_def, a2));
            assert_eq!(g_def.extra.get(&a2).and_then(|e| e.current_package), Some(pkg_h8));
            assert_eq!(g_def.extra.get(&a2).and_then(|e| e.package_goal_met_at), None);
            assert_eq!(done_runs(g_def, a2), 0, "M4: must not falsely trigger arrival at settlement speed");
        }
    }

    /// T131 Cycle-5 H2a + H2b regression covering all 3 exact Cycle-4 Codex findings:
    /// 1. Already-completed activation (`OnPackageDone == 1`) followed by deferred `1.0s` +
    ///    external script-package switch + `draw` MUST NOT re-fire `OnPackageDone` (`== 1`,
    ///    never `2`), AND legitimate later reactivation MUST fire `OnPackageDone` (`== 2`)!
    /// 2. Seeded stale pre-activation `package_goal_met_at = Some(0.5)` with current
    ///    activation incomplete -> deferred `0.25s` at `game.time = 1.0` -> external switch
    ///    -> `draw`: newly completed deferred arrival MUST supersede `Some(0.5)` with
    ///    `Some(1.0)` (matching unbounded), while a genuinely later external completion
    ///    (`Some(2.0)`) is preserved!
    /// 3. Hour-sensitive `OnPackageDone` script reading `GameHour` under BOTH `draw` and
    ///    `trip` across `8.2 -> 9.2` MUST observe `8.2` (identical to uncapped, NOT `9.2`),
    ///    restore live `GameHour == 9.2`, AND preserve an intentional `set GameHour to 15.0`
    ///    write made inside `OnPackageDone`!
    #[test]
    fn t131_c5_h2_completed_activation_stale_timestamp_and_arrival_calendar_scope() {
        use super::{pose, NavGraph, PathGrids, Resident, Schedule};
        let schema = fnv_esm::Schema::load_dir(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/oblivion"),
        )
        .unwrap();
        let fn_table = fnv_script::FunctionTable::oblivion_builtin().unwrap();
        let sub = |sig: &[u8; 4], data: &[u8]| {
            let mut v = sig.to_vec();
            v.extend((data.len() as u16).to_le_bytes());
            v.extend(data);
            v
        };
        let rec = |sig: &[u8; 4], id: u32, body: &[u8]| {
            let mut v = sig.to_vec();
            v.extend((body.len() as u32).to_le_bytes());
            v.extend([0u8; 4]);
            v.extend(id.to_le_bytes());
            v.extend([0u8; 4]);
            v.extend(body);
            v
        };
        let group = |label: [u8; 4], ty: u32, body: &[u8]| {
            let mut v = b"GRUP".to_vec();
            v.extend(((body.len() + 20) as u32).to_le_bytes());
            v.extend(label);
            v.extend(ty.to_le_bytes());
            v.extend([0u8; 4]);
            v.extend(body);
            v
        };

        struct GlobEnv(Vec<(&'static str, u32)>);
        impl fnv_script::compile::Env for GlobEnv {
            fn form(&self, name: &str) -> Option<fnv_script::compile::FormInfo> {
                self.0
                    .iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case(name))
                    .map(|(_, id)| fnv_script::compile::FormInfo {
                        form: *id,
                        sig: *b"GLOB",
                    })
            }
            fn info(&self, _: u32) -> Option<fnv_script::compile::FormInfo> {
                None
            }
            fn editor_id(&self, _: u32) -> Option<String> {
                None
            }
            fn local_form(&self, _: u32) -> Option<u32> {
                None
            }
            fn script_vars(&self, _: u32) -> Option<Vec<fnv_script::VarDecl>> {
                None
            }
        }

        let build_fixture = |script_src: &str| {
            let b = 0xE800u32;
            let cell_a = b + 10;
            let marker_a = b + 20; // (25, 0, 0)
            let marker_b = b + 21; // (0, 500, 0)
            let pkg_h8 = b + 1;
            let pkg_h9 = b + 2;
            let pkg_alt_h8 = b + 4;
            let done_script = b + 7;
            let game_hour_glob = b + 84;
            let seen_hour_glob = b + 85;

            let h = sub(
                b"HEDR",
                &[1f32.to_le_bytes(), 1u32.to_le_bytes(), 4096u32.to_le_bytes()].concat(),
            );
            let mut bytes = rec(b"TES4", 0, &h);
            bytes[8] = 1;
            let make_glob = |id: u32, edid: &[u8], val: f32| {
                rec(
                    b"GLOB",
                    id,
                    &[
                        sub(b"EDID", edid),
                        sub(b"FNAM", b"f"),
                        sub(b"FLTV", &val.to_le_bytes()),
                    ]
                    .concat(),
                )
            };
            bytes.extend(group(
                *b"GLOB",
                0,
                &[
                    make_glob(b + 80, b"GameYear\0", 433.0),
                    make_glob(b + 81, b"GameMonth\0", 7.0),
                    make_glob(b + 82, b"GameDay\0", 27.0),
                    make_glob(b + 83, b"GameDaysPassed\0", 1.0),
                    make_glob(game_hour_glob, b"GameHour\0", 8.2),
                    make_glob(seen_hour_glob, b"T131C5SeenHour\0", -1.0),
                ]
                .concat(),
            ));

            let env = GlobEnv(vec![
                ("GameHour", game_hour_glob),
                ("T131C5SeenHour", seen_hour_glob),
            ]);
            let compiled = fnv_script::compile::compile(script_src, &fn_table, &env, None);
            assert!(
                compiled.errors().next().is_none(),
                "script compile errors: {:?}",
                compiled.diags
            );
            let mut schr = [0u8; 20];
            schr[4..8].copy_from_slice(&(compiled.refs.len() as u32).to_le_bytes());
            schr[8..12].copy_from_slice(&(compiled.bytes.len() as u32).to_le_bytes());
            schr[12..16].copy_from_slice(&(compiled.variables.len() as u32).to_le_bytes());
            let mut scpt_body = Vec::new();
            scpt_body.extend(sub(b"EDID", b"T131C5DoneScpt\0"));
            scpt_body.extend(sub(b"SCHR", &schr));
            scpt_body.extend(sub(b"SCDA", &compiled.bytes));
            scpt_body.extend(sub(b"SCTX", script_src.as_bytes()));
            for r in &compiled.refs {
                match r {
                    fnv_script::unit::RefSlot::Form(f)
                    | fnv_script::unit::RefSlot::Unmapped(f) => {
                        scpt_body.extend(sub(b"SCRO", &f.to_le_bytes()));
                    }
                    fnv_script::unit::RefSlot::Local(v) => {
                        scpt_body.extend(sub(b"SCRV", &v.to_le_bytes()));
                    }
                }
            }
            bytes.extend(group(*b"SCPT", 0, &rec(b"SCPT", done_script, &scpt_body)));

            let make_pkg = |marker: u32, start_hour: u8, dur: u8| {
                let mut pkdt = [0u8; 8];
                pkdt[4] = 6; // Travel
                [
                    sub(b"EDID", format!("T131C5Pkg{start_hour}_{marker:X}\0").as_bytes()),
                    sub(b"PKDT", &pkdt),
                    sub(b"PLDT", &[[0; 4], marker.to_le_bytes(), [0; 4]].concat()),
                    sub(b"PSDT", &[255, 255, 0, start_hour, dur, 0, 0, 0]),
                ]
                .concat()
            };
            let zpos = [0f32; 6].iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<_>>();
            let mut npcs = Vec::new();
            let mut refs_chunk = Vec::new();
            let mut actor_ids = Vec::new();
            for i in 0..3u32 {
                let base = b + 40 + i;
                let actor = b + 60 + i;
                actor_ids.push(FormId(actor));
                let mut npc_body = vec![
                    sub(b"EDID", format!("T131C5Npc{i}\0").as_bytes()),
                    sub(b"PKID", &pkg_h8.to_le_bytes()),
                    sub(b"PKID", &pkg_h9.to_le_bytes()),
                ];
                if i == 2 {
                    npc_body.push(sub(b"SCRI", &done_script.to_le_bytes()));
                }
                npcs.extend(rec(b"NPC_", base, &npc_body.concat()));
                refs_chunk.extend(rec(
                    b"ACHR",
                    actor,
                    &[sub(b"NAME", &base.to_le_bytes()), sub(b"DATA", &zpos)].concat(),
                ));
            }
            bytes.extend(group(*b"STAT", 0, &rec(b"STAT", b + 5, &sub(b"EDID", b"T131C5Mark\0"))));
            bytes.extend(group(
                *b"PACK",
                0,
                &[
                    rec(b"PACK", pkg_h8, &make_pkg(marker_a, 8, 1)),
                    rec(b"PACK", pkg_h9, &make_pkg(marker_b, 9, 1)),
                    rec(b"PACK", pkg_alt_h8, &make_pkg(marker_b, 8, 1)),
                ]
                .concat(),
            ));
            bytes.extend(group(*b"NPC_", 0, &npcs));
            let ma_pos = [25f32, 0., 0., 0., 0., 0.].iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<_>>();
            let mb_pos = [0f32, 500., 0., 0., 0., 0.].iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<_>>();
            refs_chunk.extend(rec(b"REFR", marker_a, &[sub(b"NAME", &(b + 5).to_le_bytes()), sub(b"DATA", &ma_pos)].concat()));
            refs_chunk.extend(rec(b"REFR", marker_b, &[sub(b"NAME", &(b + 5).to_le_bytes()), sub(b"DATA", &mb_pos)].concat()));
            let mut pts = [0u8; 48];
            pts[12] = 2;
            pts[16..20].copy_from_slice(&25f32.to_le_bytes());
            pts[28] = 2;
            pts[36..40].copy_from_slice(&500f32.to_le_bytes());
            pts[44] = 2;
            let pgrr: Vec<u8> = [1u16, 2, 0, 2, 0, 1]
                .iter()
                .flat_map(|v| v.to_le_bytes())
                .collect();
            let pgrd = rec(
                b"PGRD",
                b + 30,
                &[sub(b"DATA", &[3, 0]), sub(b"PGRP", &pts), sub(b"PGRR", &pgrr)].concat(),
            );
            let cell = [
                rec(b"CELL", cell_a, &[sub(b"EDID", b"T131C5Cell\0"), sub(b"DATA", &[1])].concat()),
                group(cell_a.to_le_bytes(), 6, &[group(cell_a.to_le_bytes(), 9, &refs_chunk), pgrd].concat()),
            ]
            .concat();
            bytes.extend(group(*b"CELL", 0, &cell));
            let plugin = fnv_esm::Plugin::parse(&bytes, "T131C5.esm".into()).unwrap();
            (
                plugin,
                actor_ids,
                FormId(pkg_h8),
                FormId(pkg_alt_h8),
                FormId(game_hour_glob),
                FormId(seen_hour_glob),
            )
        };

        let done_runs = |g: &fnv_game::Game<'_>, actor: FormId| {
            g.events
                .iter()
                .filter(|ev| {
                    matches!(
                        &ev.kind,
                        fnv_game::trace::EventKind::BlockRun { block, on: Some(r), .. }
                            if *r == actor && block.eq_ignore_ascii_case("OnPackageDone")
                    )
                })
                .count()
        };

        let observe_src = "scn T131C5DoneScpt\nBegin OnPackageDone\nset T131C5SeenHour to GameHour\nEnd\n";
        let write_src = "scn T131C5DoneScpt\nBegin OnPackageDone\nset T131C5SeenHour to GameHour\nset GameHour to 15.0\nEnd\n";

        // 1. H2b (double-fire bug + legitimate later reactivation control):
        //    Service 0.25s uncapped (actor 2 completes at x=25, OnPackageDone == 1),
        //    defer 1.0s with budget=0, switch via script_package + evaluate_package, draw at dt=0.
        //    OnPackageDone MUST stay 1 (never 2); then reactivate pkg_h8 and prove it fires (== 2)!
        {
            let (plugin, actor_ids, pkg_h8, pkg_alt_h8, _, _) = build_fixture(observe_src);
            let plugins = [plugin];
            let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
            let mut nav = NavGraph::default();
            let grid = PathGrids::load(
                &lo,
                &schema,
                &fnv_world::WorldIndex::build(&lo, &schema),
                &mut nav,
            );
            let make_game = || {
                let mut script = nvf_play::script::ScriptState::over_plugins(&plugins);
                let g = &mut script.rt.as_mut().unwrap().game;
                g.cfg.package_interval = Some(1.);
                let cur_h = g.package_clock().map_or(0.0, |c| c.hour);
                let delta = (8.2 - cur_h).rem_euclid(24.0);
                if delta > 0.0 {
                    let _ = g.world.advance_hours(delta);
                }
                script
            };
            let make_res = |drawn2: bool| {
                [
                    Resident { actor: actor_ids[0], speed: 100., drawn: false, held: false },
                    Resident { actor: actor_ids[1], speed: 100., drawn: false, held: false },
                    Resident { actor: actor_ids[2], speed: 100., drawn: drawn2, held: false },
                ]
            };
            let mut s_unb = make_game();
            let mut s_def = make_game();
            let mut sch_unb = Schedule::default();
            let mut sch_def = Schedule::default();
            let g_unb = &mut s_unb.rt.as_mut().unwrap().game;
            let g_def = &mut s_def.rt.as_mut().unwrap().game;
            let a2 = actor_ids[2];

            // Frame 0 uncapped: all 3 actors complete pkg_h8 at x=25 (`OnPackageDone == 1`).
            sch_unb.tick_with_budget(g_unb, Some(&grid), &nav, make_res(false), 0.25, None, None);
            sch_def.tick_with_budget(g_def, Some(&grid), &nav, make_res(false), 0.25, None, None);
            assert_eq!(done_runs(g_unb, a2), 1);
            assert_eq!(done_runs(g_def, a2), 1);

            // Frame 1: defer 1.0s with budget=0 (already completed activation!), then switch to pkg_alt_h8, then draw dt=0.
            sch_unb.tick_with_budget(g_unb, Some(&grid), &nav, make_res(false), 1.0, None, None);
            sch_def.tick_with_budget(g_def, Some(&grid), &nav, make_res(false), 1.0, None, Some(std::time::Duration::ZERO));
            g_unb.extra.entry(a2).or_default().script_package = Some(pkg_alt_h8);
            assert_eq!(g_unb.evaluate_package(a2), Some(pkg_alt_h8));
            g_def.extra.entry(a2).or_default().script_package = Some(pkg_alt_h8);
            assert_eq!(g_def.evaluate_package(a2), Some(pkg_alt_h8));
            sch_unb.tick_with_budget(g_unb, Some(&grid), &nav, make_res(true), 0.0, None, None);
            sch_def.tick_with_budget(g_def, Some(&grid), &nav, make_res(true), 0.0, None, Some(std::time::Duration::ZERO));
            assert_eq!(done_runs(g_unb, a2), 1);
            assert_eq!(done_runs(g_def, a2), 1, "H2b: already-completed activation must NEVER re-fire OnPackageDone");

            // Control: legitimate later reactivation of `pkg_h8` (switch back from `pkg_alt_h8`,
            // undrawn + deferred 1.0s + switch away + draw) MUST fire OnPackageDone a second time (`== 2`)!
            g_unb.extra.entry(a2).or_default().script_package = Some(pkg_h8);
            assert_eq!(g_unb.evaluate_package(a2), Some(pkg_h8));
            g_def.extra.entry(a2).or_default().script_package = Some(pkg_h8);
            assert_eq!(g_def.evaluate_package(a2), Some(pkg_h8));
            // Switch back to undrawn with 1.0s due so actor 2 is deferred under the fresh activation of pkg_h8.
            sch_unb.tick_with_budget(g_unb, Some(&grid), &nav, make_res(false), 1.0, None, None);
            sch_def.tick_with_budget(g_def, Some(&grid), &nav, make_res(false), 1.0, None, Some(std::time::Duration::ZERO));
            g_unb.extra.entry(a2).or_default().script_package = Some(pkg_alt_h8);
            assert_eq!(g_unb.evaluate_package(a2), Some(pkg_alt_h8));
            g_def.extra.entry(a2).or_default().script_package = Some(pkg_alt_h8);
            assert_eq!(g_def.evaluate_package(a2), Some(pkg_alt_h8));
            sch_unb.tick_with_budget(g_unb, Some(&grid), &nav, make_res(true), 0.0, None, None);
            sch_def.tick_with_budget(g_def, Some(&grid), &nav, make_res(true), 0.0, None, Some(std::time::Duration::ZERO));
            assert_eq!(done_runs(g_unb, a2), 2);
            assert_eq!(done_runs(g_def, a2), 2, "H2b control: legitimate reactivation must fire OnPackageDone");
        }

        // 2. H2b (stale pre-activation timestamp `Some(0.5)` superseded by new deferred
        //    arrival `Some(1.0)`, while a genuinely later external completion `Some(2.0)` is preserved!):
        {
            let (plugin, actor_ids, _, pkg_alt_h8, _, _) = build_fixture(observe_src);
            let plugins = [plugin];
            let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
            let mut nav = NavGraph::default();
            let grid = PathGrids::load(
                &lo,
                &schema,
                &fnv_world::WorldIndex::build(&lo, &schema),
                &mut nav,
            );
            let make_game = || {
                let mut script = nvf_play::script::ScriptState::over_plugins(&plugins);
                let g = &mut script.rt.as_mut().unwrap().game;
                g.cfg.package_interval = Some(1.);
                let cur_h = g.package_clock().map_or(0.0, |c| c.hour);
                let delta = (8.2 - cur_h).rem_euclid(24.0);
                if delta > 0.0 {
                    let _ = g.world.advance_hours(delta);
                }
                g.time = 1.0;
                script
            };
            let make_res = |drawn2: bool| {
                [
                    Resident { actor: actor_ids[0], speed: 100., drawn: false, held: false },
                    Resident { actor: actor_ids[1], speed: 100., drawn: false, held: false },
                    Resident { actor: actor_ids[2], speed: 100., drawn: drawn2, held: false },
                ]
            };
            let a2 = actor_ids[2];

            // Subcase 2a: stale `Some(0.5)` must be superseded by new arrival `Some(1.0)`.
            let mut s_unb = make_game();
            let mut s_def = make_game();
            let mut sch_unb = Schedule::default();
            let mut sch_def = Schedule::default();
            let g_unb = &mut s_unb.rt.as_mut().unwrap().game;
            let g_def = &mut s_def.rt.as_mut().unwrap().game;
            g_unb.extra.entry(a2).or_default().package_goal_met_at = Some(0.5);
            g_def.extra.entry(a2).or_default().package_goal_met_at = Some(0.5);
            sch_unb.tick_with_budget(g_unb, Some(&grid), &nav, make_res(false), 0.25, None, None);
            sch_def.tick_with_budget(g_def, Some(&grid), &nav, make_res(false), 0.25, None, Some(std::time::Duration::ZERO));
            g_unb.extra.entry(a2).or_default().script_package = Some(pkg_alt_h8);
            assert_eq!(g_unb.evaluate_package(a2), Some(pkg_alt_h8));
            g_def.extra.entry(a2).or_default().script_package = Some(pkg_alt_h8);
            assert_eq!(g_def.evaluate_package(a2), Some(pkg_alt_h8));
            sch_unb.tick_with_budget(g_unb, Some(&grid), &nav, make_res(true), 0.0, None, None);
            sch_def.tick_with_budget(g_def, Some(&grid), &nav, make_res(true), 0.0, None, Some(std::time::Duration::ZERO));
            assert_eq!(g_unb.extra.get(&a2).and_then(|e| e.package_goal_met_at), Some(1.0));
            assert_eq!(
                g_def.extra.get(&a2).and_then(|e| e.package_goal_met_at),
                Some(1.0),
                "H2b: deferred arrival at t=1.0 must supersede stale pre-activation Some(0.5)"
            );
            assert_eq!(done_runs(g_unb, a2), 1);
            assert_eq!(done_runs(g_def, a2), 1);

            // Subcase 2b: genuinely later external completion (`Some(2.0)`) MUST be preserved!
            let mut s_ext = make_game();
            let mut sch_ext = Schedule::default();
            let g_ext = &mut s_ext.rt.as_mut().unwrap().game;
            g_ext.extra.entry(a2).or_default().package_goal_met_at = Some(0.5);
            sch_ext.tick_with_budget(g_ext, Some(&grid), &nav, make_res(false), 0.25, None, Some(std::time::Duration::ZERO));
            g_ext.time = 2.0;
            g_ext.extra.entry(a2).or_default().script_package = Some(pkg_alt_h8);
            assert_eq!(g_ext.evaluate_package(a2), Some(pkg_alt_h8));
            g_ext.package_goal_met(a2);
            assert_eq!(g_ext.extra.get(&a2).and_then(|e| e.package_goal_met_at), Some(2.0));
            sch_ext.tick_with_budget(g_ext, Some(&grid), &nav, make_res(true), 0.0, None, Some(std::time::Duration::ZERO));
            assert_eq!(
                g_ext.extra.get(&a2).and_then(|e| e.package_goal_met_at),
                Some(2.0),
                "H2b control: genuinely later external completion Some(2.0) must be preserved"
            );
        }

        // 3. H2a (calendar globals scoped around BOTH walk branches: hour-sensitive
        //    OnPackageDone script observes GameHour == 8.2 under draw AND trip across
        //    8.2 -> 9.2, restores live GameHour == 9.2, AND preserves intentional
        //    `set GameHour to 15.0` writes!):
        for use_trip in [false, true] {
            let (plugin, actor_ids, _, _, game_hour_glob, seen_hour_glob) = build_fixture(observe_src);
            let plugins = [plugin];
            let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
            let mut nav = NavGraph::default();
            let grid = PathGrids::load(
                &lo,
                &schema,
                &fnv_world::WorldIndex::build(&lo, &schema),
                &mut nav,
            );
            let make_game = || {
                let mut script = nvf_play::script::ScriptState::over_plugins(&plugins);
                let g = &mut script.rt.as_mut().unwrap().game;
                g.cfg.package_interval = Some(1.);
                let cur_h = g.package_clock().map_or(0.0, |c| c.hour);
                let delta = (8.2 - cur_h).rem_euclid(24.0);
                if delta > 0.0 {
                    let _ = g.world.advance_hours(delta);
                }
                g.time = 1.0;
                script
            };
            let make_res = |drawn2: bool| {
                [
                    Resident { actor: actor_ids[0], speed: 100., drawn: false, held: false },
                    Resident { actor: actor_ids[1], speed: 100., drawn: false, held: false },
                    Resident { actor: actor_ids[2], speed: 100., drawn: drawn2, held: false },
                ]
            };
            let mut s_unb = make_game();
            let mut s_def = make_game();
            let mut sch_unb = Schedule::default();
            let mut sch_def = Schedule::default();
            let g_unb = &mut s_unb.rt.as_mut().unwrap().game;
            let g_def = &mut s_def.rt.as_mut().unwrap().game;

            // Frame 0 at GameHour 8.2: actor 2 arrives uncapped, deferred capped.
            sch_unb.tick_with_budget(g_unb, Some(&grid), &nav, make_res(false), 0.25, None, None);
            sch_def.tick_with_budget(g_def, Some(&grid), &nav, make_res(false), 0.25, None, Some(std::time::Duration::ZERO));
            // Advance GameHour 8.2 -> 9.2 before settlement via draw or trip!
            let _ = g_unb.world.advance_hours(1.0);
            let _ = g_def.world.advance_hours(1.0);
            if use_trip {
                sch_unb.tick_with_budget(g_unb, Some(&grid), &nav, make_res(false), 0.0, Some(0.0001), None);
                sch_def.tick_with_budget(g_def, Some(&grid), &nav, make_res(false), 0.0, Some(0.0001), Some(std::time::Duration::ZERO));
            } else {
                sch_unb.tick_with_budget(g_unb, Some(&grid), &nav, make_res(true), 0.0, None, None);
                sch_def.tick_with_budget(g_def, Some(&grid), &nav, make_res(true), 0.0, None, Some(std::time::Duration::ZERO));
            }

            let seen_unb = g_unb.world.global(seen_hour_glob).unwrap();
            let seen_def = g_def.world.global(seen_hour_glob).unwrap();
            assert!((seen_unb - 8.2).abs() < 1e-3, "control: uncapped OnPackageDone saw {seen_unb}");
            assert!(
                (seen_def - 8.2).abs() < 1e-3,
                "H2a (trip={use_trip}): deferred OnPackageDone must observe recorded GameHour 8.2, got {seen_def}"
            );
            let live_h = g_def.world.global(game_hour_glob).unwrap();
            assert!(
                (live_h - 9.2).abs() < 1e-3,
                "H2a (trip={use_trip}): live GameHour must restore cleanly to 9.2, got {live_h}"
            );
            assert_eq!(pose(g_def, actor_ids[2]).unwrap().1, pose(g_unb, actor_ids[2]).unwrap().1);
        }

        // Control: intentional script write (`set GameHour to 15.0` inside OnPackageDone)
        // during deferred settlement MUST be preserved (NOT overwritten back to 9.2)!
        {
            let (plugin, actor_ids, _, _, game_hour_glob, seen_hour_glob) = build_fixture(write_src);
            let plugins = [plugin];
            let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
            let mut nav = NavGraph::default();
            let grid = PathGrids::load(
                &lo,
                &schema,
                &fnv_world::WorldIndex::build(&lo, &schema),
                &mut nav,
            );
            let mut script = nvf_play::script::ScriptState::over_plugins(&plugins);
            let g = &mut script.rt.as_mut().unwrap().game;
            g.cfg.package_interval = Some(1.);
            let cur_h = g.package_clock().map_or(0.0, |c| c.hour);
            let delta = (8.2 - cur_h).rem_euclid(24.0);
            if delta > 0.0 {
                let _ = g.world.advance_hours(delta);
            }
            let make_res = |drawn2: bool| {
                [
                    Resident { actor: actor_ids[0], speed: 100., drawn: false, held: false },
                    Resident { actor: actor_ids[1], speed: 100., drawn: false, held: false },
                    Resident { actor: actor_ids[2], speed: 100., drawn: drawn2, held: false },
                ]
            };
            let mut sch = Schedule::default();
            sch.tick_with_budget(g, Some(&grid), &nav, make_res(false), 0.25, None, Some(std::time::Duration::ZERO));
            let _ = g.world.advance_hours(1.0); // 8.2 -> 9.2
            sch.tick_with_budget(g, Some(&grid), &nav, make_res(true), 0.0, None, Some(std::time::Duration::ZERO));
            let seen = g.world.global(seen_hour_glob).unwrap();
            let after_h = g.world.global(game_hour_glob).unwrap();
            assert!((seen - 8.2).abs() < 1e-3, "script must observe 8.2 before writing, got {seen}");
            assert!(
                (after_h - 15.0).abs() < 1e-3,
                "H2a control: intentional OnPackageDone write to GameHour=15.0 must be preserved, got {after_h}"
            );
        }

        // 4. T131 Cycle-6 H2b (`A -> B -> A` reactivation with NO intervening flush!):
        //    Exact Codex `repeat.rs` (continuous `Duration::ZERO`) AND `aba.rs` (uncapped frame 2)
        //    differential test: 3 undrawn residents, third actor, hour 8.2, speed 100, times 1/2/3,
        //    dt = 0.25/1.0/1.0; switch to `pkg_alt_h8` (B) before tick 2 and reactivate `pkg_h8` (A)
        //    before tick 3 with NO intervening flush! Must match unbounded on ALL 4 fields:
        //    `OnPackageDone == 2`, pose == `[25.0, 0.0, 0.0]`, `package_goal_met_at == Some(3.0)`,
        //    `deferred.len() == 0`!
        for uncapped_frame2 in [false, true] {
            let (plugin, actor_ids, pkg_h8, pkg_alt_h8, _, _) = build_fixture(observe_src);
            let plugins = [plugin];
            let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
            let mut nav = NavGraph::default();
            let grid = PathGrids::load(
                &lo,
                &schema,
                &fnv_world::WorldIndex::build(&lo, &schema),
                &mut nav,
            );
            let make_game = || {
                let mut script = nvf_play::script::ScriptState::over_plugins(&plugins);
                let g = &mut script.rt.as_mut().unwrap().game;
                g.cfg.package_interval = Some(1.);
                let cur_h = g.package_clock().map_or(0.0, |c| c.hour);
                let delta = (8.2 - cur_h).rem_euclid(24.0);
                if delta > 0.0 {
                    let _ = g.world.advance_hours(delta);
                }
                script
            };
            let res = [
                Resident { actor: actor_ids[0], speed: 100., drawn: false, held: false },
                Resident { actor: actor_ids[1], speed: 100., drawn: false, held: false },
                Resident { actor: actor_ids[2], speed: 100., drawn: false, held: false },
            ];
            let mut s_unb = make_game();
            let mut s_def = make_game();
            let mut sch_unb = Schedule::default();
            let mut sch_def = Schedule::default();
            let g_unb = &mut s_unb.rt.as_mut().unwrap().game;
            let g_def = &mut s_def.rt.as_mut().unwrap().game;
            let a2 = actor_ids[2];

            // Tick 0 (`time = 1.0`, `dt = 0.25`): actor 2 deferred under A (gen 1), debt == 1.
            g_unb.time = 1.0;
            g_def.time = 1.0;
            sch_unb.tick_with_budget(g_unb, Some(&grid), &nav, res, 0.25, None, None);
            sch_def.tick_with_budget(g_def, Some(&grid), &nav, res, 0.25, None, Some(std::time::Duration::ZERO));
            assert_eq!(sch_def.clocks[&a2].deferred.len(), 1);

            // Switch to B (`pkg_alt_h8`, gen 2) with NO intervening flush!
            g_unb.extra.entry(a2).or_default().script_package = Some(pkg_alt_h8);
            assert_eq!(g_unb.evaluate_package(a2), Some(pkg_alt_h8));
            g_def.extra.entry(a2).or_default().script_package = Some(pkg_alt_h8);
            assert_eq!(g_def.evaluate_package(a2), Some(pkg_alt_h8));

            // Tick 1 (`time = 2.0`, `dt = 1.0`): actor 2 deferred under B (gen 2), debt == 2.
            g_unb.time = 2.0;
            g_def.time = 2.0;
            sch_unb.tick_with_budget(g_unb, Some(&grid), &nav, res, 1.0, None, None);
            sch_def.tick_with_budget(g_def, Some(&grid), &nav, res, 1.0, None, Some(std::time::Duration::ZERO));
            assert_eq!(sch_def.clocks[&a2].deferred.len(), 2);

            // Reactivate A (`pkg_h8`, gen 3) with NO intervening flush!
            g_unb.extra.entry(a2).or_default().script_package = Some(pkg_h8);
            assert_eq!(g_unb.evaluate_package(a2), Some(pkg_h8));
            g_def.extra.entry(a2).or_default().script_package = Some(pkg_h8);
            assert_eq!(g_def.evaluate_package(a2), Some(pkg_h8));

            // Tick 2 (`time = 3.0`, `dt = 1.0`): actor 2's turn under cursor (or uncapped)!
            g_unb.time = 3.0;
            g_def.time = 3.0;
            let frame2_budget = (!uncapped_frame2).then_some(std::time::Duration::ZERO);
            sch_unb.tick_with_budget(g_unb, Some(&grid), &nav, res, 1.0, None, None);
            sch_def.tick_with_budget(g_def, Some(&grid), &nav, res, 1.0, None, frame2_budget);

            assert_eq!(
                pose(g_def, a2).unwrap().1,
                pose(g_unb, a2).unwrap().1,
                "C6 A->B->A (uncapped_frame2={uncapped_frame2}): pose must match unbounded"
            );
            assert_eq!(pose(g_def, a2).unwrap().1, [25.0, 0.0, 0.0]);
            assert_eq!(
                g_def.extra.get(&a2).and_then(|e| e.current_package),
                Some(pkg_h8)
            );
            assert!(g_def.extra.get(&a2).is_some_and(|e| e.package_goal_met));
            assert_eq!(
                g_def.extra.get(&a2).and_then(|e| e.package_goal_met_at),
                Some(3.0),
                "C6 A->B->A (uncapped_frame2={uncapped_frame2}): package_goal_met_at must be Some(3.0)"
            );
            assert_eq!(
                g_unb.extra.get(&a2).and_then(|e| e.package_goal_met_at),
                Some(3.0)
            );
            assert_eq!(done_runs(g_unb, a2), 2);
            assert_eq!(
                done_runs(g_def, a2),
                2,
                "C6 A->B->A (uncapped_frame2={uncapped_frame2}): OnPackageDone must fire twice"
            );
            assert_eq!(sch_def.clocks[&a2].deferred.len(), 0);
        }
    }

    #[test]
    fn t08_undrawn_cross_cell_walk_does_not_ping_pong_random_package() {
        use super::{pose, NavGraph, PathGrids, Resident, Schedule};
        let schema = fnv_esm::Schema::load_dir(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/oblivion"),
        )
        .unwrap();
        let sub = |sig: &[u8; 4], data: &[u8]| {
            let mut v = sig.to_vec();
            v.extend((data.len() as u16).to_le_bytes());
            v.extend(data);
            v
        };
        let rec = |sig: &[u8; 4], id: u32, body: &[u8]| {
            let mut v = sig.to_vec();
            v.extend((body.len() as u32).to_le_bytes());
            v.extend([0u8; 4]);
            v.extend(id.to_le_bytes());
            v.extend([0u8; 4]);
            v.extend(body);
            v
        };
        let group = |label: [u8; 4], ty: u32, body: &[u8]| {
            let mut v = b"GRUP".to_vec();
            v.extend(((body.len() + 20) as u32).to_le_bytes());
            v.extend(label);
            v.extend(ty.to_le_bytes());
            v.extend([0u8; 4]);
            v.extend(body);
            v
        };

        let b = 0xE600u32;
        let cell_a = b + 10;
        let cell_b = b + 11;
        let door_base = b + 2;
        let stat_base = b + 3;
        let door_ab = b + 20;
        let door_ba = b + 21;
        let marker_a = b + 22;
        let marker_b = b + 23;
        let pkg_rand = b + 30;
        let pkg_fallback = b + 31;
        let npc_base = b + 40;
        let dummy_base = b + 41;
        let actor = b + 60;
        let dummy_actor = b + 61;

        let h = sub(
            b"HEDR",
            &[1f32.to_le_bytes(), 1u32.to_le_bytes(), 4096u32.to_le_bytes()].concat(),
        );
        let mut bytes = rec(b"TES4", 0, &h);
        bytes[8] = 1;
        let mut globs = Vec::new();
        for (i, (name, val)) in [
            ("GameYear\0", 433f32),
            ("GameMonth\0", 7.0),
            ("GameDay\0", 27.0),
            ("GameDaysPassed\0", 1.0),
            ("GameHour\0", 21.0),
        ]
        .into_iter()
        .enumerate()
        {
            globs.extend(rec(
                b"GLOB",
                b + 80 + i as u32,
                &[
                    sub(b"EDID", name.as_bytes()),
                    sub(b"FNAM", b"f"),
                    sub(b"FLTV", &val.to_le_bytes()),
                ]
                .concat(),
            ));
        }
        bytes.extend(group(*b"GLOB", 0, &globs));
        bytes.extend(group(
            *b"DOOR",
            0,
            &rec(b"DOOR", door_base, &sub(b"EDID", b"T08Door\0")),
        ));
        bytes.extend(group(
            *b"STAT",
            0,
            &rec(b"STAT", stat_base, &sub(b"EDID", b"T08Mark\0")),
        ));

        // CTDA: GetRandomPercent (index 77) >= 50.0 (Cmp::Ge = 3 << 5).
        let mut ctda = [0u8; 24];
        ctda[0] = 3u8 << 5;
        ctda[4..8].copy_from_slice(&50.0f32.to_le_bytes());
        ctda[8..10].copy_from_slice(&77u16.to_le_bytes());
        let mut psdt_evening = [255u8, 255, 0, 20, 0, 0, 0, 0];
        psdt_evening[4..8].copy_from_slice(&4u32.to_le_bytes());
        let pkg_rand_body = [
            sub(b"EDID", b"T08PkgRand\0"),
            sub(b"PKDT", &[0, 0, 0, 0, 6, 0, 0, 0]),
            sub(b"PLDT", &[[0; 4], marker_b.to_le_bytes(), [0; 4]].concat()),
            sub(b"PSDT", &psdt_evening),
            sub(b"CTDA", &ctda),
        ]
        .concat();
        let pkg_fallback_body = [
            sub(b"EDID", b"T08PkgFallback\0"),
            sub(b"PKDT", &[0, 0, 0, 0, 6, 0, 0, 0]),
            sub(b"PLDT", &[[0; 4], marker_a.to_le_bytes(), [0; 4]].concat()),
            sub(b"PSDT", &[255, 255, 0, 255, 0, 0, 0, 0]),
        ]
        .concat();
        bytes.extend(group(
            *b"PACK",
            0,
            &[
                rec(b"PACK", pkg_rand, &pkg_rand_body),
                rec(b"PACK", pkg_fallback, &pkg_fallback_body),
            ]
            .concat(),
        ));
        bytes.extend(group(
            *b"NPC_",
            0,
            &[
                rec(
                    b"NPC_",
                    npc_base,
                    &[
                        sub(b"EDID", b"T08Scholar\0"),
                        sub(b"PKID", &pkg_rand.to_le_bytes()),
                        sub(b"PKID", &pkg_fallback.to_le_bytes()),
                    ]
                    .concat(),
                ),
                rec(
                    b"NPC_",
                    dummy_base,
                    &[
                        sub(b"EDID", b"T08Sentinel\0"),
                        sub(b"PKID", &pkg_fallback.to_le_bytes()),
                    ]
                    .concat(),
                ),
            ]
            .concat(),
        ));

        let pos_bytes = |x: f32| {
            [x, 0., 0., 0., 0., 0.]
                .iter()
                .flat_map(|v| v.to_le_bytes())
                .collect::<Vec<_>>()
        };
        let zpos = pos_bytes(0.);
        let dpos = pos_bytes(20.);
        let far_pos = pos_bytes(200.);
        let xtel_ab = [&door_ba.to_le_bytes()[..], &zpos[..]].concat();
        let xtel_ba = [&door_ab.to_le_bytes()[..], &dpos[..]].concat();
        let refs_a = [
            rec(
                b"ACHR",
                actor,
                &[sub(b"NAME", &npc_base.to_le_bytes()), sub(b"DATA", &zpos)].concat(),
            ),
            rec(
                b"ACHR",
                dummy_actor,
                &[sub(b"NAME", &dummy_base.to_le_bytes()), sub(b"DATA", &zpos)].concat(),
            ),
            rec(
                b"REFR",
                marker_a,
                &[sub(b"NAME", &stat_base.to_le_bytes()), sub(b"DATA", &zpos)].concat(),
            ),
            rec(
                b"REFR",
                door_ab,
                &[
                    sub(b"NAME", &door_base.to_le_bytes()),
                    sub(b"DATA", &dpos),
                    sub(b"XTEL", &xtel_ab),
                ]
                .concat(),
            ),
        ]
        .concat();
        let refs_b = [
            rec(
                b"REFR",
                marker_b,
                &[
                    sub(b"NAME", &stat_base.to_le_bytes()),
                    sub(b"DATA", &far_pos),
                ]
                .concat(),
            ),
            rec(
                b"REFR",
                door_ba,
                &[
                    sub(b"NAME", &door_base.to_le_bytes()),
                    sub(b"DATA", &zpos),
                    sub(b"XTEL", &xtel_ba),
                ]
                .concat(),
            ),
        ]
        .concat();

        let make_pgrd = |id: u32, x1: f32| {
            let mut pts = [0u8; 32];
            pts[12] = 1;
            pts[28] = 1;
            pts[16..20].copy_from_slice(&x1.to_le_bytes());
            rec(
                b"PGRD",
                id,
                &[
                    sub(b"DATA", &[2, 0]),
                    sub(b"PGRP", &pts),
                    sub(b"PGRR", &[1, 0, 0, 0]),
                ]
                .concat(),
            )
        };
        let cell_a_rec = [
            rec(
                b"CELL",
                cell_a,
                &[sub(b"EDID", b"T08Hall\0"), sub(b"DATA", &[1])].concat(),
            ),
            group(
                cell_a.to_le_bytes(),
                6,
                &[
                    group(cell_a.to_le_bytes(), 9, &refs_a),
                    make_pgrd(b + 50, 20.),
                ]
                .concat(),
            ),
        ]
        .concat();
        let cell_b_rec = [
            rec(
                b"CELL",
                cell_b,
                &[sub(b"EDID", b"T08Cellar\0"), sub(b"DATA", &[1])].concat(),
            ),
            group(
                cell_b.to_le_bytes(),
                6,
                &[
                    group(cell_b.to_le_bytes(), 9, &refs_b),
                    make_pgrd(b + 51, 200.),
                ]
                .concat(),
            ),
        ]
        .concat();
        bytes.extend(group(*b"CELL", 0, &[cell_a_rec, cell_b_rec].concat()));

        let plugins = [fnv_esm::Plugin::parse(&bytes, "T08CrossCell.esm".into()).unwrap()];
        let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
        let mut nav = NavGraph::default();
        let grid = PathGrids::load(
            &lo,
            &schema,
            &fnv_world::WorldIndex::build(&lo, &schema),
            &mut nav,
        );

        let dummy = Resident {
            actor: FormId(dummy_actor),
            speed: 40.,
            drawn: false,
            held: false,
        };
        let member = Resident {
            actor: FormId(actor),
            speed: 40.,
            drawn: false,
            held: false,
        };
        let roster = [dummy, member];
        // Compare unbounded and budget-deferred service across the cross-cell door walk.
        for budget in [None, Some(std::time::Duration::ZERO)] {
            let mut script = nvf_play::script::ScriptState::over_plugins(&plugins);
            let g = &mut script.rt.as_mut().unwrap().game;
            g.cfg.package_interval = Some(10.);
            g.fixed_random_percent = Some(75);
            let mut sched = Schedule::default();

            // Tick 1: actor picks `pkg_rand` (75 >= 50), crosses door into unloaded `cell_b`.
            // Under `budget = Some(Duration::ZERO)`, `dummy` consumes the frame budget so
            // `actor` defers into `DeferredStep::Walk` and settles through `settle_walk_step`!
            sched.tick_with_budget(g, Some(&grid), &nav, roster, 1.0, None, budget);
            if budget.is_some() {
                assert!(
                    !sched.clocks[&FormId(actor)].deferred.is_empty(),
                    "budget=0 must defer second resident to exercise settle_walk_step"
                );
                sched.tick_with_budget(g, Some(&grid), &nav, roster, 0.0, None, budget);
            }
            assert_eq!(
                g.extra.get(&FormId(actor)).and_then(|e| e.current_package),
                Some(FormId(pkg_rand)),
                "budget={budget:?}: initial walk must pick random package"
            );
            let (c1, p1) = pose(g, FormId(actor)).unwrap();
            assert_eq!(c1, FormId(cell_b), "budget={budget:?}: must cross into cell_b");
            assert!(
                (p1[0] - 20.0).abs() < 1e-3,
                "budget={budget:?}: expected x=20 inside cell_b, got {}",
                p1[0]
            );

            // Flip GetRandomPercent below threshold: next 1s tick in unloaded `cell_b`
            // MUST NOT spuriously refresh and ping-pong back to `cell_a`!
            g.fixed_random_percent = Some(10);
            sched.tick_with_budget(g, Some(&grid), &nav, roster, 1.0, None, budget);
            if budget.is_some() && pose(g, FormId(actor)).unwrap().1[0] <= 20.0 {
                sched.tick_with_budget(g, Some(&grid), &nav, roster, 0.0, None, budget);
            }
            assert_eq!(
                g.extra.get(&FormId(actor)).and_then(|e| e.current_package),
                Some(FormId(pkg_rand)),
                "budget={budget:?}: cross-cell walk must NOT trigger a 1s random re-roll"
            );
            let (c2, p2) = pose(g, FormId(actor)).unwrap();
            assert_eq!(c2, FormId(cell_b));
            assert!(
                p2[0] > 50.0,
                "budget={budget:?}: actor must keep advancing in cell_b, got x={}",
                p2[0]
            );

            // Control 1: `sync_resident_package` pushes `package_due` forward via
            // `package_chosen`, preventing an immediate re-roll on the next `tick_packages`.
            g.time = 5.0;
            g.fixed_random_percent = Some(80);
            g.extra.entry(FormId(actor)).or_default().package_due = Some(5.0);
            assert_eq!(g.sync_resident_package(FormId(actor)), Some(FormId(pkg_rand)));
            assert!(
                g.extra[&FormId(actor)]
                    .package_due
                    .is_some_and(|due| due >= 14.9),
                "sync_resident_package must advance package_due by the Oblivion cadence"
            );

            // Control 2: genuine hour rollover STILL refreshes and evaluates `GetRandomPercent`.
            g.fixed_random_percent = Some(10);
            let _ = g.world.advance_hours(1.0);
            sched.tick_with_budget(g, Some(&grid), &nav, [member], 1.0, None, None);
            assert_eq!(
                g.extra.get(&FormId(actor)).and_then(|e| e.current_package),
                Some(FormId(pkg_fallback)),
                "hour rollover must still refresh package conditions"
            );

            // Control 3: external MoveTo into `cell_a` (different cell from `cell_b`) STILL
            // refreshes, while `dt = 0.1` keeps the actor inside `cell_a` (`x = 4.0`).
            g.fixed_random_percent = Some(80);
            g.set_actor_place(FormId(actor), Some(FormId(cell_a)), [0., 0., 0.], 0.)
                .unwrap();
            sched.tick_with_budget(g, Some(&grid), &nav, [member], 0.1, None, None);
            assert_eq!(
                g.extra.get(&FormId(actor)).and_then(|e| e.current_package),
                Some(FormId(pkg_rand)),
                "external MoveTo must still trigger a schedule refresh"
            );

            // Control 4: loading `cell_a` STILL triggers a loaded-cell refresh.
            g.fixed_random_percent = Some(10);
            g.set_loaded([FormId(cell_a)].into_iter().collect());
            sched.tick_with_budget(g, Some(&grid), &nav, [member], 0.1, None, None);
            assert_eq!(
                g.extra.get(&FormId(actor)).and_then(|e| e.current_package),
                Some(FormId(pkg_fallback)),
                "loading the actor's cell must still trigger a schedule refresh"
            );
        }
    }
}
