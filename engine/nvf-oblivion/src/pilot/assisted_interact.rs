//! Assisted-mode TES4 world-interaction helpers for Ticket T03:
//!
//! - **3A (Occluding non-load door):** When `PlayerActivate` aims at a live item
//!   (`BaseData::Item(_)`) and the crosshair hits a closed, unlocked, non-load `DOOR`
//!   (`teleport.is_none()`, `!open`, `!locked`, `!parent_activate_only`, not refused or
//!   disabled), admit activating that occluding door once through the real player hand,
//!   waiting briefly for it to open, and restarting aim on the item.
//! - **3B (Already-unlocked load-door `PickLock`, locked-door audio, transit lockpick):**
//!   - Pure activation-sound predicate matching `nvf_play::activate` so `Outcome::Locked`
//!     never emits `world_sounds::Activated` (preventing bogus load-door open audio).
//!   - Read-only `transit_lock_can_open` check so `MenuProgress::begin_transit_activation`
//!     never enters `TransitLock` when `LockpickMenu` will be refused (0 lockpicks without
//!     Skeleton Key, `RequiresKey`, or broken lock).
//!   - Assisted-only state machine completing `PickLock` when the immediately preceding
//!     `PlayerActivate` already teleported through an unlocked load door into its
//!     destination space, and skipping the immediately following duplicate re-entry
//!     `PlayerActivate` on that same door while still inside its destination space.
//! - **3C (Forced-choice `EndTalk` yield -> offered `Talk` choice):**
//!   - Strictly in assisted Oblivion mode, yield `EndTalk` on a forced-choice dialogue
//!     screen (`!topic_list`, no goodbye choice) only when the next substantive step is
//!     `Talk { actor, topic: Some(next_topic) }` for the SAME active dialogue actor where
//!     `next_topic` is already an offered visible choice, and allow `Talk` to select that
//!     offered choice on the active conversation instead of no-oping.
//! - **T11 (Wave 3 Menu & Dialogue Hardening — Clusters 11A & 11B):**
//!   - **11A-1 (Dead-player post-death halt & campaign save skip):** Strictly on Oblivion,
//!     halt post-death defense/errand activity at chain end and skip the impossible
//!     dead-player campaign `SaveRequest` so `player_died` completes cleanly instead of
//!     hanging 120 s behind `OblivionDeathMenu` or tripping `halt_invalidated_attempt`.
//!   - **11A-2 (Unanticipated `GuardArrest` overlay in assisted mode):** Strictly in assisted
//!     Oblivion mode when a `GuardArrest` overlay owns `PlayState::Menu` (`game.menu == None`)
//!     and no `ArrestChoice` step exists in the remaining route, select `PayGold` (iff live
//!     `GOLD_001` covers bounty and zero confiscatable stolen items are carried) or
//!     `ResistArrest` otherwise, dispatched through the real live button observer.
//!   - **11B-1 (Assisted bystander dialogue dismissal during `approach()`):** Strictly in
//!     assisted Rev2 Oblivion mode, dismiss an unheld conversation with a different speaker
//!     blocking `Talk` / `PlayerActivate` via data-driven precedence (advance active line ->
//!     ordinary `nvf_play::dialogue::end_talk` -> verified safe `goodbye && choices.is_empty()`
//!     exit -> verified safe sole forced continuation -> refuse unguided multi-choice),
//!     with zero English-name heuristics and zero `TalkExit::GoAlong`.
//!   - **11B-2 (Assisted forced-choice `EndTalk` progression via real `Game::choose()`):**
//!     Strictly in assisted Oblivion mode, advance safe non-branching sole forced choices
//!     (`visible.len() == 1`) or next-`Talk`-guided multi-choice branches whose winning
//!     `INFO` graph (`NAME` `add_topics` + non-goodbye `TCLT` `choices`) reaches the next
//!     `Talk` step's requested topic, while strictly refusing missing `INFO` metadata,
//!     uninspectable/raw scripts, ordinary or extended IR hostile/lethal calls, unguided
//!     multi-choice screens, cycles, and strict/FNV runs.

use std::collections::{HashSet, VecDeque};

use crate::oblivion_menu::live_submenus::{ActiveOblivionSubmenu, OblivionSubmenuOverlay};
use fnv_game::lockpick::{Level, BOBBY_PIN};
use fnv_game::oblivion_chargen::MISC_SKELETON_KEY;
use fnv_game::oblivion_scripts::GOLD_001;
use fnv_game::oblivion_systems::ArrestChoice;
use fnv_game::runner::{self, Action};
use fnv_game::Game;
use fnv_nav::Space;
use fnv_script::ir::{Arg, Expr, FuncId, Program, Stmt, Token, XCall, XExpr};
use fnv_sim::forms::BaseData;
use fnv_sim::world::Outcome;
use fnv_sim::FormId;
use nvf_play::activate::aim::AimMiss;
use nvf_play::script::ByHand;

/// Maximum forced-choice selections allowed during a single assisted `EndTalk` or
/// bystander-dismissal step.
pub const MAX_FORCED_EXIT_PICKS: usize = 6;

/// Maximum topic-graph BFS depth when searching for a forced-choice branch that
/// unlocks or leads to the next substantive `Action::Talk`'s requested topic.
pub const MAX_TOPIC_GRAPH_DEPTH: usize = 4;

/// Canonical `StartCombat` opcode (`crates/fnv-game/src/functions/mod.rs`).
const OP_START_COMBAT: u16 = 0x1016;

/// Canonical `KillActor` / `Kill` opcode (`crates/fnv-game/src/functions/mod.rs`).
const OP_KILL_ACTOR: u16 = 0x108B;

/// Decision for an assisted Oblivion `Action::EndTalk` on a forced-choice dialogue screen
/// (`!topic_list`, no visible goodbye-only choice) (`T11` Cluster 11B-2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ForcedEndTalkAction {
    /// Do not intervene: fall through to authentic `nvf_play::dialogue::end_talk`.
    Refuse,
    /// Next substantive step is `Action::Talk` for the same speaker requesting a topic
    /// already offered on this forced-choice screen (`T03` 3C).
    YieldToNextTalk,
    /// Advance the forced-choice chain by selecting a real visible choice through
    /// `Game::choose(source_index)`.
    PickChoice {
        source_index: usize,
        topic: FormId,
        info: FormId,
    },
}

/// Decision for dismissing an unrelated bystander conversation blocking `approach()`
/// strictly in assisted Rev2 Oblivion mode (`T11` Cluster 11B-1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BystanderDismissAction {
    /// Do not intervene: not assisted Oblivion, target is the active speaker,
    /// conversation is held, or unguided substantive multi-choice dialogue with
    /// no verified safe goodbye exit.
    Refuse,
    /// Bystander is currently speaking or ending a line: advance/wait for the
    /// active line without touching choices.
    AdvanceLine,
    /// Ordinary legal exit via `nvf_play::dialogue::end_talk` (`topic_list` or
    /// visible `choice_only_leaves` harmless goodbye).
    EndTalk,
    /// Select a verified safe, unvisited visible goodbye exit (`goodbye && choices.is_empty()`)
    /// or sole forced continuation (`visible.len() == 1`) through real `Game::choose`.
    PickChoice {
        source_index: usize,
        topic: FormId,
        info: FormId,
    },
}

/// Minimum wait after activating an occluding non-load door so `Doors::follow_sim`,
/// `pose_doors`, and the crosshair picker observe the door opening.
pub const OCCLUDER_MIN_WAIT_SECS: f64 = 0.15;

/// Maximum wait after activating an occluding non-load door before restarting aim.
pub const OCCLUDER_MAX_WAIT_SECS: f64 = 2.0;

/// State of the brief post-activation wait while an occluding non-load door opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OccluderWait {
    Idle,
    Waiting,
    /// The occluding door was confirmed open (`doors.is_open(door) == Some(true)`).
    Opened(FormId),
    /// The wait window elapsed before the door confirmed open.
    TimedOut(FormId),
}

/// Action plan for a closed non-load `DOOR` occluding a live interaction target in
/// assisted Oblivion mode (`T20` Cluster 20A).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OccluderDoorPlan {
    /// Door is unlocked, faction-authorized, or locked with an `XLOC` key the player
    /// genuinely carries (`!door_locked_against_in`): activate directly to unlock/open.
    Open(FormId),
    /// Door is locked without a carried key, not `RequiresKey`, not broken, and the
    /// player carries at least one lockpick or the Skeleton Key (`transit_lock_can_open`):
    /// activate to open real `LockpickMenu`, pick it via live tumbler inputs, then open.
    PickAndOpen(FormId),
}

impl OccluderDoorPlan {
    pub const fn door(self) -> FormId {
        match self {
            Self::Open(id) | Self::PickAndOpen(id) => id,
        }
    }
}

/// Result of recording one activation attempt on an occluding non-load door.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OccluderAttemptOutcome {
    /// Activation succeeded and the post-open wait window is armed.
    WaitOpen,
    /// Locked door activation returned `Outcome::Locked` for `PickAndOpen`; caller
    /// hands off to live `LockpickMenu` (`MenuProgress::begin_occluder_lockpick`).
    PickLockStarted,
    /// First activation unlocked a previously locked door without swinging it open yet
    /// (e.g., a scripted key-unlock); caller may activate the unlocked door once more.
    RetryOpenAfterUnlock,
    /// Activation failed, was refused, or exhausted retries; door is marked done for this step.
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct EnteredLoadDoor {
    door: FormId,
    dest_space: Space,
}

/// Per-chain assisted interaction state carried by the pilot.
/// All assisted transitions remain strictly gated on `oblivion && rev2_enabled && active`.
#[derive(Debug, Default)]
pub struct AssistedInteractState {
    /// Non-load doors already attempted as occluders during the current step.
    occluders_opened: Vec<FormId>,
    /// Non-load doors that transitioned locked -> unlocked while still closed on their
    /// first attempt, granting at most one follow-up activation to swing open.
    occluders_unlocked_once: Vec<FormId>,
    /// Active post-activation wait for an occluding non-load door: (door, started, deadline).
    occluder_wait: Option<(FormId, f64, f64)>,
    /// Bounded count of assisted cross-space actor re-approaches triggered from `Phase::Aim`
    /// during the current step (`T20` Cluster 20A).
    cross_space_aim_reapproaches: u8,
    /// Load door that already teleported the player into `dest_space` on the preceding
    /// `PlayerActivate` when the next substantive step is `PickLock`.
    entered_load_door: Option<EnteredLoadDoor>,
    /// Single-use duplicate re-entry skip armed when `PickLock` completed for an
    /// already-unlocked load door.
    skip_duplicate_door: Option<EnteredLoadDoor>,
    /// `INFO` FormIDs already selected during the current assisted `EndTalk` step's
    /// forced-choice traversal (cycle and pick-cap guard, cleared on step advance / reset).
    forced_exit_picks: Vec<FormId>,
    /// `INFO` FormIDs already selected while dismissing an unrelated bystander conversation
    /// during the current step's `approach()` (cycle and pick-cap guard).
    bystander_exit_picks: Vec<FormId>,
}

fn is_trivial_between(action: &Action) -> bool {
    matches!(
        action,
        Action::Note { .. } | Action::WaitFrames { .. } | Action::DismissMessageBoxes { .. }
    )
}

fn next_substantive(tail: &[Action]) -> Option<&Action> {
    tail.iter().find(|a| !is_trivial_between(a))
}

impl AssistedInteractState {
    /// Clear all state when starting a new chain.
    pub fn reset(&mut self) {
        self.occluders_opened.clear();
        self.occluders_unlocked_once.clear();
        self.occluder_wait = None;
        self.cross_space_aim_reapproaches = 0;
        self.entered_load_door = None;
        self.skip_duplicate_door = None;
        self.forced_exit_picks.clear();
        self.bystander_exit_picks.clear();
    }

    /// Clear per-step aim/occluder/dialogue-exit state and drop cross-step door memory
    /// unless the next step is a trivial spacer or the expected paired follow-up action.
    pub fn on_step_advanced(&mut self, next: Option<&Action>) {
        self.occluders_opened.clear();
        self.occluders_unlocked_once.clear();
        self.occluder_wait = None;
        self.cross_space_aim_reapproaches = 0;
        self.forced_exit_picks.clear();
        self.bystander_exit_picks.clear();
        let keep_entered = next.is_some_and(|a| {
            is_trivial_between(a) || matches!(a, Action::PickLock { .. })
        });
        if !keep_entered {
            self.entered_load_door = None;
        }
        let keep_skip = next.is_some_and(|a| {
            is_trivial_between(a) || matches!(a, Action::PlayerActivate { .. })
        });
        if !keep_skip {
            self.skip_duplicate_door = None;
        }
    }

    /// Record an activation attempt on occluding non-load `door`.
    ///
    /// Always records `door` in the once-per-step guard so failed or refused doors are
    /// never retried in a loop. Arms the post-open wait window and returns `true` ONLY
    /// when [`occluder_activation_succeeded`] confirms a real open/scripted outcome.
    pub fn record_occluder_activation(
        &mut self,
        door: FormId,
        done: Option<&Result<ByHand, String>>,
        now: f64,
    ) -> bool {
        if !self.occluders_opened.contains(&door) {
            self.occluders_opened.push(door);
        }
        if occluder_activation_succeeded(done) {
            self.occluder_wait = Some((door, now, now + OCCLUDER_MAX_WAIT_SECS));
            true
        } else {
            false
        }
    }

    /// Record one activation attempt for an [`OccluderDoorPlan`] (`T20` Cluster 20A).
    ///
    /// Supports:
    /// - One-shot unlock + open (`Outcome::DoorToggled { open: true }`) -> `WaitOpen`.
    /// - Two-activate unlock then open (door transitioned locked -> unlocked while still
    ///   closed on attempt 1) -> `RetryOpenAfterUnlock` (at most once per door per step).
    /// - Lockpick handoff (`PickAndOpen` returning `Outcome::Locked`) -> `PickLockStarted`.
    /// - Failure / refusal -> marks `door` exhausted for the step so it never loops.
    #[allow(clippy::too_many_arguments)]
    pub fn record_occluder_door_attempt(
        &mut self,
        plan: OccluderDoorPlan,
        was_locked: bool,
        is_locked_now: bool,
        is_open_now: bool,
        done: Option<&Result<ByHand, String>>,
        now: f64,
    ) -> OccluderAttemptOutcome {
        let door = plan.door();
        if matches!(plan, OccluderDoorPlan::PickAndOpen(_))
            && matches!(
                done,
                Some(Ok(ByHand::Default(a))) if matches!(a.outcome, Outcome::Locked { .. })
            )
        {
            return OccluderAttemptOutcome::PickLockStarted;
        }
        if occluder_activation_succeeded(done) {
            let toggled_open = matches!(
                done,
                Some(Ok(ByHand::Default(a))) if matches!(a.outcome, Outcome::DoorToggled { open: true })
            );
            if was_locked
                && !is_locked_now
                && !is_open_now
                && !toggled_open
                && !self.occluders_unlocked_once.contains(&door)
            {
                self.occluders_unlocked_once.push(door);
                return OccluderAttemptOutcome::RetryOpenAfterUnlock;
            }
            if !self.occluders_opened.contains(&door) {
                self.occluders_opened.push(door);
            }
            self.occluder_wait = Some((door, now, now + OCCLUDER_MAX_WAIT_SECS));
            return OccluderAttemptOutcome::WaitOpen;
        }
        if !self.occluders_opened.contains(&door) {
            self.occluders_opened.push(door);
        }
        OccluderAttemptOutcome::Failed
    }

    /// Complete an assisted occluder `LockpickMenu` session (`T20` Cluster 20A).
    ///
    /// When `unlocked` is `true`, arms the post-open wait window so `Phase::Aim` lets
    /// `ActivateNext` finish swinging the newly unlocked door open (and permits at most
    /// one unlocked open activation if the door remained closed). When `unlocked` is
    /// `false`, marks `door` exhausted for this step so lockpicking never loops.
    pub fn finish_occluder_lockpick(&mut self, door: FormId, unlocked: bool, now: f64) {
        if unlocked {
            if !self.occluders_unlocked_once.contains(&door) {
                self.occluders_unlocked_once.push(door);
            }
            self.occluder_wait = Some((door, now, now + OCCLUDER_MAX_WAIT_SECS));
        } else if !self.occluders_opened.contains(&door) {
            self.occluders_opened.push(door);
        }
    }

    /// Bounded allowance for transitioning back from `Phase::Aim` to `Phase::Walk` when a
    /// live actor target is already in a different cell/space (`T20` Cluster 20A).
    ///
    /// Covers actors who step through a load door right as `Phase::Walk` hands off to
    /// `Phase::Aim` (where `a.initial_actor.space != here.space` caused `ActorReapproach`
    /// to refuse). Strictly gated on `assisted_oblivion` and capped at 2 retries per step.
    pub fn allow_cross_space_aim_reapproach(
        &mut self,
        assisted_oblivion: bool,
        here_space: Space,
        live_space: Space,
    ) -> bool {
        const MAX_CROSS_SPACE_REAPPROACHES: u8 = 2;
        if !assisted_oblivion
            || here_space == live_space
            || self.cross_space_aim_reapproaches >= MAX_CROSS_SPACE_REAPPROACHES
        {
            return false;
        }
        self.cross_space_aim_reapproaches += 1;
        true
    }

    /// Poll whether an opened occluding non-load door has confirmed open or timed out.
    pub fn poll_occluder_wait(
        &mut self,
        now: f64,
        door_is_open: impl FnOnce(FormId) -> Option<bool>,
    ) -> OccluderWait {
        let Some((door, started, deadline)) = self.occluder_wait else {
            return OccluderWait::Idle;
        };
        let elapsed = now - started;
        if elapsed >= OCCLUDER_MIN_WAIT_SECS && door_is_open(door) == Some(true) {
            self.occluder_wait = None;
            OccluderWait::Opened(door)
        } else if now >= deadline {
            self.occluder_wait = None;
            OccluderWait::TimedOut(door)
        } else {
            OccluderWait::Waiting
        }
    }

    /// Record an unlocked load door that immediately teleported the player into
    /// `dest_space` on `PlayerActivate`, iff the next substantive step is `PickLock`.
    pub fn note_player_activate_outcome(
        &mut self,
        assisted_oblivion: bool,
        door: FormId,
        by: &ByHand,
        dest_space: Option<Space>,
        tail: &[Action],
    ) {
        self.entered_load_door = None;
        if !assisted_oblivion {
            return;
        }
        let Some(dest_space) = dest_space else {
            return;
        };
        if !matches!(
            by,
            ByHand::Default(a) if matches!(a.outcome, Outcome::Teleported { .. })
        ) {
            return;
        }
        if matches!(next_substantive(tail), Some(Action::PickLock { .. })) {
            self.entered_load_door = Some(EnteredLoadDoor { door, dest_space });
        }
    }

    /// Decide whether `Action::PickLock` can complete cleanly because the immediately
    /// preceding `PlayerActivate` already crossed an unlocked load door into `here_space`.
    ///
    /// Never admits when strict/legacy/non-Oblivion, when a live `LockpickScreen` is open,
    /// when the player is not in the destination space, or when the door is still locked.
    pub fn admit_already_unlocked_pick_lock(
        &mut self,
        assisted_oblivion: bool,
        live_lock_open: bool,
        here_space: Space,
        is_unlocked_load_door: impl FnOnce(FormId) -> bool,
    ) -> Option<FormId> {
        let entered = self.entered_load_door?;
        if !assisted_oblivion || live_lock_open || !is_unlocked_load_door(entered.door) {
            self.entered_load_door = None;
            return None;
        }
        // Preserve across a pre-loading frame before `Location` reflects `dest_space`.
        if here_space != entered.dest_space {
            return None;
        }
        self.entered_load_door = None;
        self.skip_duplicate_door = Some(entered);
        Some(entered.door)
    }

    /// Consume the single-use duplicate re-entry skip for an immediately following
    /// `PlayerActivate` targeting the exact unlocked load door already crossed into
    /// `here_space`. Refuses when a live `LockpickScreen` (or menu) is open.
    pub fn consume_duplicate_door_activate(
        &mut self,
        assisted_oblivion: bool,
        live_lock_open: bool,
        target: FormId,
        here_space: Space,
        is_unlocked_load_door: impl FnOnce(FormId) -> bool,
    ) -> bool {
        let Some(entered) = self.skip_duplicate_door.take() else {
            return false;
        };
        assisted_oblivion
            && !live_lock_open
            && entered.door == target
            && here_space == entered.dest_space
            && is_unlocked_load_door(entered.door)
    }

    /// Plans how assisted Oblivion `Action::EndTalk` should handle a forced-choice dialogue
    /// screen (`!topic_list` with no visible goodbye-only choice) (`T11` Cluster 11B-2).
    ///
    /// Pure read-only policy — never mutates dialogue state directly:
    /// - Preserves `T03` 3C (`YieldToNextTalk`) when the next substantive step is
    ///   `Action::Talk` for the same active speaker requesting an already-offered topic.
    /// - Rule 1 (non-branching sole forced choice): when `visible.len() == 1` and the choice
    ///   is unvisited and does not run a hostile/lethal result script, picks it.
    /// - Rule 2 (next-`Talk`-guided multi-choice convergence): when `visible.len() >= 2` AND
    ///   the next substantive step is `Action::Talk { actor: same, topic: Some(wanted) }`,
    ///   runs bounded BFS (`<= MAX_TOPIC_GRAPH_DEPTH`) over winning `INFO` `add_topics` and
    ///   non-goodbye `choices` edges and picks the shortest safe unvisited path to `wanted`.
    /// - Refuses all unguided multi-choice screens, hostile/lethal scripts, cycles, pick-cap
    ///   exhaustion, held/speaking/ending/`topic_list`/plain-goodbye screens, strict mode,
    ///   and non-Oblivion games.
    pub fn plan_forced_choice_end_talk(
        &self,
        assisted_oblivion: bool,
        game: &Game<'_>,
        tail: &[Action],
    ) -> ForcedEndTalkAction {
        if !assisted_oblivion || !game.is_oblivion() {
            return ForcedEndTalkAction::Refuse;
        }
        let Some(c) = game.dialogue.as_ref() else {
            return ForcedEndTalkAction::Refuse;
        };
        if nvf_play::dialogue::held(game) || c.line.is_some() || c.ending {
            return ForcedEndTalkAction::Refuse;
        }
        if c.topic_list
            || game
                .visible_dialogue_choices()
                .any(|(_, ch)| game.choice_only_leaves(ch))
        {
            return ForcedEndTalkAction::Refuse;
        }
        if end_talk_yields_to_next_talk_choice(assisted_oblivion, game, tail) {
            return ForcedEndTalkAction::YieldToNextTalk;
        }
        if self.forced_exit_picks.len() >= MAX_FORCED_EXIT_PICKS {
            return ForcedEndTalkAction::Refuse;
        }
        let visible: Vec<(usize, FormId, FormId, bool)> = game
            .visible_dialogue_choices()
            .map(|(idx, ch)| (idx, ch.topic, ch.info, ch.darkened))
            .collect();
        if visible.is_empty() {
            return ForcedEndTalkAction::Refuse;
        }
        let is_safe_unvisited = |info: FormId| -> bool {
            !self.forced_exit_picks.contains(&info)
                && !choice_runs_hostile_or_lethal_script(game, info)
        };

        if visible.len() == 1 {
            let (source_index, topic, info, _) = visible[0];
            return if is_safe_unvisited(info) {
                ForcedEndTalkAction::PickChoice {
                    source_index,
                    topic,
                    info,
                }
            } else {
                ForcedEndTalkAction::Refuse
            };
        }

        let Some(Action::Talk {
            actor,
            topic: Some(next_topic),
            ..
        }) = next_substantive(tail)
        else {
            return ForcedEndTalkAction::Refuse;
        };
        let active_ref = c.through.unwrap_or(c.actor);
        if runner::resolve(game, actor).ok() != Some(active_ref) {
            return ForcedEndTalkAction::Refuse;
        }
        let Ok(wanted_topic) = runner::resolve(game, next_topic) else {
            return ForcedEndTalkAction::Refuse;
        };

        let best = visible
            .into_iter()
            .filter(|&(_, _, info, _)| is_safe_unvisited(info))
            .filter_map(|(source_index, topic, info, darkened)| {
                let hops = shortest_topic_hops(game, info, wanted_topic)?;
                let ends_forced = game
                    .data
                    .infos
                    .get(&info)
                    .is_some_and(|d| d.choices.is_empty());
                Some((
                    (hops, darkened, !ends_forced, source_index),
                    ForcedEndTalkAction::PickChoice {
                        source_index,
                        topic,
                        info,
                    },
                ))
            })
            .min_by_key(|(rank, _)| *rank);

        best.map_or(ForcedEndTalkAction::Refuse, |(_, pick)| pick)
    }

    /// Executes [`Self::plan_forced_choice_end_talk`], clicking any planned choice through
    /// real [`Game::choose`] (never bypassing via `end_dialogue`) and recording its `INFO`
    /// FormID in the cycle/pick-cap guard.
    pub fn apply_forced_choice_end_talk(
        &mut self,
        assisted_oblivion: bool,
        game: &mut Game<'_>,
        tail: &[Action],
    ) -> Result<ForcedEndTalkAction, String> {
        let plan = self.plan_forced_choice_end_talk(assisted_oblivion, game, tail);
        if let ForcedEndTalkAction::PickChoice {
            source_index,
            info,
            ..
        } = plan
        {
            game.choose(source_index)?;
            self.forced_exit_picks.push(info);
        }
        Ok(plan)
    }

    /// Plans strictly data-driven dismissal of an unrelated bystander conversation
    /// blocking `approach()` during `Action::Talk` or `Action::PlayerActivate`
    /// (`T11` Cluster 11B-1).
    ///
    /// Strictly gated on active assisted Rev2 Oblivion mode (`assisted_oblivion && game.is_oblivion()`),
    /// with zero English-name heuristics and zero `TalkExit::GoAlong` fallback:
    /// 1. Speaking/ending line -> [`BystanderDismissAction::AdvanceLine`].
    /// 2. Match `nvf_play::dialogue::end_talk` (`resolve_visible`) row-selection order:
    ///    - If any visible `choice_only_leaves` row exists, inspect that exact FIRST row
    ///      through the fail-closed script safety filter before returning `EndTalk` (catches
    ///      recognized `GOODBYE` topics carrying non-empty hostile/lethal/uninspectable
    ///      scripts on BOTH `!c.topic_list` and `c.topic_list` screens!).
    ///    - Otherwise, if `c.topic_list` is true, `end_talk` executes `LeaveTopicList`
    ///      directly with zero choice scripts -> [`BystanderDismissAction::EndTalk`].
    /// 3. Forced-choice screen (`!c.topic_list`, no visible `choice_only_leaves`):
    ///    - Prefer any verified safe, unvisited `goodbye && choices.is_empty()` exit
    ///      (ranked by `!darkened`, scriptless, `add_topics.is_empty()`, lowest index).
    ///    - Else if `visible.len() == 1` and verified safe & unvisited -> advance sole
    ///      forced continuation.
    ///    - Else (unguided substantive multi-choice with no safe goodbye) -> `Refuse`.
    pub fn plan_bystander_dismissal(
        &self,
        assisted_oblivion: bool,
        action: &Action,
        game: &Game<'_>,
        target: FormId,
    ) -> BystanderDismissAction {
        if !unrelated_dialogue_blocks_approach(assisted_oblivion, action, game, target) {
            return BystanderDismissAction::Refuse;
        }
        let Some(c) = game.dialogue.as_ref() else {
            return BystanderDismissAction::Refuse;
        };
        if c.line.is_some() || c.ending {
            return BystanderDismissAction::AdvanceLine;
        }
        // `nvf_play::dialogue::end_talk` (`resolve_visible`) always selects the FIRST
        // visible `choice_only_leaves` row via `Game::choose` before considering
        // `LeaveTopicList`. Because `Game::choice_only_leaves` admits a recognized
        // `GOODBYE` topic even with non-empty scripts, inspect that exact row before
        // ever returning `EndTalk` (on both `!c.topic_list` and `c.topic_list` screens).
        if let Some(exit_info) = game
            .visible_dialogue_choices()
            .find_map(|(_, ch)| game.choice_only_leaves(ch).then_some(ch.info))
        {
            return if choice_runs_hostile_or_lethal_script(game, exit_info) {
                BystanderDismissAction::Refuse
            } else {
                BystanderDismissAction::EndTalk
            };
        }
        if c.topic_list {
            return BystanderDismissAction::EndTalk;
        }
        if self.bystander_exit_picks.len() >= MAX_FORCED_EXIT_PICKS {
            return BystanderDismissAction::Refuse;
        }
        let visible: Vec<(usize, FormId, FormId, bool)> = game
            .visible_dialogue_choices()
            .map(|(idx, ch)| (idx, ch.topic, ch.info, ch.darkened))
            .collect();
        if visible.is_empty() {
            return BystanderDismissAction::Refuse;
        }
        let is_safe_unvisited = |info: FormId| -> bool {
            !self.bystander_exit_picks.contains(&info)
                && !choice_runs_hostile_or_lethal_script(game, info)
        };

        let safe_goodbye = visible
            .iter()
            .copied()
            .filter(|&(_, _, info, _)| is_safe_unvisited(info))
            .filter_map(|(source_index, topic, info, darkened)| {
                let def = game.data.infos.get(&info)?;
                if !def.goodbye || !def.choices.is_empty() {
                    return None;
                }
                let has_script = def.begin.is_some() || def.end.is_some();
                let adds_topics = !def.add_topics.is_empty();
                Some((
                    (darkened, has_script, adds_topics, source_index),
                    BystanderDismissAction::PickChoice {
                        source_index,
                        topic,
                        info,
                    },
                ))
            })
            .min_by_key(|(rank, _)| *rank);
        if let Some((_, pick)) = safe_goodbye {
            return pick;
        }

        if visible.len() == 1 {
            let (source_index, topic, info, _) = visible[0];
            return if is_safe_unvisited(info) {
                BystanderDismissAction::PickChoice {
                    source_index,
                    topic,
                    info,
                }
            } else {
                BystanderDismissAction::Refuse
            };
        }

        BystanderDismissAction::Refuse
    }

    /// Executes [`Self::plan_bystander_dismissal`] through the real dialogue consumers
    /// (`nvf_play::dialogue::end_talk` or `Game::choose`), never bypassing forced-choice
    /// enforcement and never selecting unguided substantive branches.
    pub fn apply_bystander_dismissal(
        &mut self,
        assisted_oblivion: bool,
        action: &Action,
        game: &mut Game<'_>,
        target: FormId,
    ) -> Result<BystanderDismissAction, String> {
        let plan = self.plan_bystander_dismissal(assisted_oblivion, action, game, target);
        match plan {
            BystanderDismissAction::Refuse | BystanderDismissAction::AdvanceLine => {}
            BystanderDismissAction::EndTalk => {
                let _ = nvf_play::dialogue::end_talk(game)?;
            }
            BystanderDismissAction::PickChoice {
                source_index,
                info,
                ..
            } => {
                game.choose(source_index)?;
                self.bystander_exit_picks.push(info);
            }
        }
        Ok(plan)
    }
}

fn is_hostile_or_lethal_opcode(game: &Game<'_>, opcode: u16) -> bool {
    matches!(opcode, OP_START_COMBAT | OP_KILL_ACTOR)
        || [
            game.data.table.by_name("startcombat"),
            game.data.table.by_name("killactor"),
            game.data.table.by_name("kill"),
            game.data.table.by_name("killallactors"),
            game.data.table.by_name("killall"),
        ]
        .contains(&Some(opcode))
}

fn arg_is_raw(arg: &Arg) -> bool {
    match arg {
        Arg::Raw(_) => true,
        Arg::FormatVars(inner) => inner.iter().any(arg_is_raw),
        Arg::Int(_)
        | Arg::Float(_)
        | Arg::Ref(_)
        | Arg::Var(_)
        | Arg::Enum(_)
        | Arg::Axis(_)
        | Arg::String(_)
        | Arg::Int32(_) => false,
    }
}

fn xcall_is_unsafe(game: &Game<'_>, call: &XCall) -> bool {
    match &call.func {
        FuncId::Opcode(op) => is_hostile_or_lethal_opcode(game, *op),
        FuncId::Name(name) => match game.data.table.by_name(name) {
            Some(op) => is_hostile_or_lethal_opcode(game, op),
            // Unnumbered (e.g., KillAllActors / KillAll) or unknown extender call:
            // fail closed because hostile/lethal effects cannot be ruled out.
            None => true,
        },
    }
}

fn xexpr_is_unsafe(game: &Game<'_>, root: &XExpr) -> bool {
    let mut stack = vec![root];
    while let Some(expr) = stack.pop() {
        match expr {
            XExpr::Call { call } => {
                if xcall_is_unsafe(game, call) {
                    return true;
                }
                if let Some(on) = call.on.as_deref() {
                    stack.push(on);
                }
                for arg in &call.args {
                    stack.push(arg);
                }
            }
            XExpr::Unary { e, .. } => stack.push(e),
            XExpr::Binary { l, r, .. } => {
                stack.push(l);
                stack.push(r);
            }
            XExpr::Member { l, .. } => stack.push(l),
            XExpr::Assign { target, value, .. } => {
                stack.push(target);
                stack.push(value);
            }
            XExpr::Lambda { body, value, .. } => {
                if stmts_are_unsafe(game, body) {
                    return true;
                }
                if let Some(v) = value.as_deref() {
                    stack.push(v);
                }
            }
            XExpr::Num { .. }
            | XExpr::Str { .. }
            | XExpr::Var { .. }
            | XExpr::Ref { .. }
            | XExpr::Enum { .. }
            | XExpr::Axis { .. } => {}
        }
    }
    false
}

fn expr_is_unsafe(game: &Game<'_>, expr: &Expr) -> bool {
    expr.0.iter().any(|token| match token {
        Token::Call { call } => {
            is_hostile_or_lethal_opcode(game, call.opcode) || call.args.iter().any(arg_is_raw)
        }
        Token::X { e } => xexpr_is_unsafe(game, e),
        Token::Raw { .. } => true,
        Token::Num { .. } | Token::Var { .. } | Token::Ref { .. } | Token::Op { .. } => false,
    })
}

fn stmts_are_unsafe(game: &Game<'_>, stmts: &[Stmt]) -> bool {
    stmts.iter().any(|stmt| match stmt {
        Stmt::Set { expr, .. } => expr_is_unsafe(game, expr),
        Stmt::If { arms, otherwise } => {
            arms.iter()
                .any(|arm| expr_is_unsafe(game, &arm.cond) || stmts_are_unsafe(game, &arm.body))
                || otherwise
                    .as_deref()
                    .is_some_and(|body| stmts_are_unsafe(game, body))
        }
        Stmt::Call { call } => {
            is_hostile_or_lethal_opcode(game, call.opcode) || call.args.iter().any(arg_is_raw)
        }
        Stmt::Unmatched { cond, .. } => cond.as_ref().is_some_and(|c| expr_is_unsafe(game, c)),
        Stmt::Let { expr } | Stmt::Eval { expr } | Stmt::GoToExpr { expr } => {
            xexpr_is_unsafe(game, expr)
        }
        Stmt::While { cond, body } => xexpr_is_unsafe(game, cond) || stmts_are_unsafe(game, body),
        Stmt::ForEach { head, body } => {
            xexpr_is_unsafe(game, &head.var)
                || xexpr_is_unsafe(game, &head.source)
                || stmts_are_unsafe(game, body)
        }
        Stmt::Raw { .. } => true,
        Stmt::Return
        | Stmt::Label { .. }
        | Stmt::GoTo { .. }
        | Stmt::Break
        | Stmt::Continue => false,
    })
}

fn has_non_comment_source(source: Option<&str>) -> bool {
    source.is_some_and(|s| {
        s.lines().any(|line| {
            let trimmed = line.trim();
            !trimmed.is_empty() && !trimmed.starts_with(';')
        })
    })
}

fn program_is_unsafe_or_uninspectable(game: &Game<'_>, program: &Program) -> bool {
    stmts_are_unsafe(game, &program.top)
        || program
            .blocks
            .iter()
            .any(|block| stmts_are_unsafe(game, &block.body))
}

fn unit_is_unsafe_or_uninspectable(game: &Game<'_>, unit_id: fnv_game::data::UnitId) -> bool {
    let compiled = game.data.unit(unit_id);
    let empty_ast = compiled.program.top.is_empty() && compiled.program.blocks.is_empty();
    if compiled.raw > 0
        || (empty_ast
            && (!compiled.unit.bytes.is_empty()
                || has_non_comment_source(compiled.unit.source.as_deref())))
    {
        return true;
    }
    program_is_unsafe_or_uninspectable(game, &compiled.program)
}

/// Fail-closed script safety filter for assisted forced-choice / bystander dialogue choices.
///
/// Returns `true` (unsafe / refuse) whenever:
/// - `info` is absent from `game.data.infos` (missing metadata cannot be verified safe);
/// - any `begin` or `end` result script contains undecoded/raw bytecode or non-empty
///   unparsed script payload; or
/// - any ordinary (`Stmt`/`Expr`/`Token`) or extended (`Let`/`Eval`/`While`/`ForEach`/
///   `GoToExpr`/`Token::X`/`XExpr::Call`/`XExpr::Lambda`) IR node invokes a hostile/lethal
///   or unverified named command (`StartCombat`, `KillActor`, `Kill`, `KillAllActors`,
///   `KillAll`, or unnumbered/unknown extender name).
fn choice_runs_hostile_or_lethal_script(game: &Game<'_>, info: FormId) -> bool {
    let Some(def) = game.data.infos.get(&info) else {
        return true;
    };
    def.begin
        .into_iter()
        .chain(def.end)
        .any(|unit_id| unit_is_unsafe_or_uninspectable(game, unit_id))
}

fn shortest_topic_hops(
    game: &Game<'_>,
    start_info: FormId,
    wanted_topic: FormId,
) -> Option<usize> {
    let start_def = game.data.infos.get(&start_info)?;
    let mut visited_topics = HashSet::new();
    let mut queue = VecDeque::new();

    for &t in &start_def.add_topics {
        if t == wanted_topic {
            return Some(1);
        }
        if visited_topics.insert(t) {
            queue.push_back((t, 1));
        }
    }
    if !start_def.goodbye {
        for &t in &start_def.choices {
            if t == wanted_topic {
                return Some(1);
            }
            if visited_topics.insert(t) {
                queue.push_back((t, 1));
            }
        }
    }

    while let Some((topic, depth)) = queue.pop_front() {
        if depth >= MAX_TOPIC_GRAPH_DEPTH {
            continue;
        }
        let Some(info_ids) = game.data.topics.get(&topic) else {
            continue;
        };
        for &info_id in info_ids {
            let Some(info_def) = game.data.infos.get(&info_id) else {
                continue;
            };
            for &next_t in &info_def.add_topics {
                if next_t == wanted_topic {
                    return Some(depth + 1);
                }
                if visited_topics.insert(next_t) {
                    queue.push_back((next_t, depth + 1));
                }
            }
            if !info_def.goodbye {
                for &next_t in &info_def.choices {
                    if next_t == wanted_topic {
                        return Some(depth + 1);
                    }
                    if visited_topics.insert(next_t) {
                        queue.push_back((next_t, depth + 1));
                    }
                }
            }
        }
    }
    None
}

/// Returns `true` strictly for Oblivion when the player is dead and the chain has
/// already been truncated to its end, preventing stale defense fights or errands from
/// running between death and `OblivionDeathMenu` opening (`T11` Cluster 11A-1).
pub fn tes4_halt_post_death_activity(
    is_oblivion: bool,
    player_dead: bool,
    at_chain_end: bool,
) -> bool {
    is_oblivion && player_dead && at_chain_end
}

/// Returns `true` strictly for Oblivion when a dead player must skip the post-chain
/// campaign `SaveRequest` that `nvf_play::save` refuses ("not now: the player is dead"),
/// preserving a clean `player_died` finding instead of tripping `halt_invalidated_attempt`
/// (`T11` Cluster 11A-1).
pub fn tes4_skip_dead_campaign_save(is_oblivion: bool, player_dead: bool) -> bool {
    is_oblivion && player_dead
}

/// Returns `true` iff the player currently carries at least one non-quest item tracked
/// in either TES4 stolen-item ledger (`oblivion_scripts.stolen_items` or
/// `oblivion_world.stolen_inventory`), mirroring `confiscate_stolen_to_evidence`.
///
/// Reads live inventory and quest-item flags from `world` (`&sim.world`) because
/// callers outside `with_world` keep live player inventory in `SimState::world`.
pub fn player_has_confiscatable_stolen_items(
    game: &Game<'_>,
    world: &fnv_sim::World<'_>,
) -> bool {
    if !game.is_oblivion() {
        return false;
    }
    let Some(inv) = world
        .peek(FormId::PLAYER_REF)
        .and_then(|s| s.inventory.as_ref())
    else {
        return false;
    };
    let confiscatable = |item: FormId| inv.count(item) > 0 && !world.is_quest_item(item);
    game.oblivion_scripts
        .stolen_items
        .iter()
        .any(|(&item, &cnt)| cnt > 0 && confiscatable(item))
        || game
            .oblivion_world
            .stolen_inventory
            .iter()
            .any(|(&item, &cnt)| cnt > 0 && confiscatable(item))
}

/// Selects the live `GuardArrest` response (`PayGold` or `ResistArrest`) strictly in
/// assisted Oblivion mode when a guard arrest overlay owns `PlayState::Menu`
/// (`game.menu == None`) and the remaining route contains NO `ArrestChoice` step
/// (`T11` Cluster 11A-2).
///
/// Pure generic live inventory/bounty check — zero quest, NPC, item, or FormID switches:
/// - `PayGold` iff live `GOLD_001` in `world` covers `bounty` and the player carries
///   zero confiscatable stolen items.
/// - `ResistArrest` otherwise (preserves stolen items and transitions cleanly into live
///   combat via the real button observer; never selects `GoToJail`).
pub fn unanticipated_arrest_choice(
    assisted_oblivion: bool,
    game: &Game<'_>,
    world: &fnv_sim::World<'_>,
    overlay: Option<&OblivionSubmenuOverlay>,
    actions: &[Action],
) -> Option<ArrestChoice> {
    if !assisted_oblivion || !game.is_oblivion() {
        return None;
    }
    if game.menu.is_some() || game.is_dead(FormId::PLAYER_REF) {
        return None;
    }
    if !super::input::active_arrest(game, overlay) {
        return None;
    }
    let current = actions.first()?;
    if super::input::arrest_observation(game, overlay, current)
        || super::input::arrest_preempts(game, overlay, actions)
    {
        return None;
    }
    if actions
        .iter()
        .any(|a| matches!(a, Action::ArrestChoice { .. }))
    {
        return None;
    }
    if matches!(
        current,
        Action::Consume { .. }
            | Action::EndTalk { .. }
            | Action::EquipItem { .. }
            | Action::ArrestChoice { .. }
            | Action::WaitMenu { .. }
    ) || super::input::is_tes4_book_read(current)
    {
        return None;
    }
    if matches!(
        next_substantive(actions.get(1..).unwrap_or_default()),
        Some(Action::WaitMenu { .. })
    ) {
        return None;
    }
    let Some(ActiveOblivionSubmenu::GuardArrest(arrest)) =
        overlay.and_then(|o| o.active.as_ref())
    else {
        return None;
    };
    let gold = world
        .peek(FormId::PLAYER_REF)
        .and_then(|p| p.inventory.as_ref())
        .map_or(0, |inv| inv.count(GOLD_001));
    if !player_has_confiscatable_stolen_items(game, world) && gold >= arrest.bounty {
        Some(ArrestChoice::PayGold)
    } else {
        Some(ArrestChoice::ResistArrest)
    }
}

/// Returns `true` strictly in assisted Rev2 Oblivion mode when an unheld conversation
/// with a different speaker blocks `approach()` (`p.picker_frame.is_none()`) during
/// `Action::Talk` or `Action::PlayerActivate` (`T11` Cluster 11B-1).
///
/// Preserves strict/legacy mode, non-Oblivion games, active conversations with the
/// intended `target` (including talking activators where `c.through == Some(target)`),
/// held conversations, and non-approach actions.
pub fn unrelated_dialogue_blocks_approach(
    assisted_oblivion: bool,
    action: &Action,
    game: &Game<'_>,
    target: FormId,
) -> bool {
    if !assisted_oblivion || !game.is_oblivion() {
        return false;
    }
    if !matches!(
        action,
        Action::Talk { .. } | Action::PlayerActivate { .. }
    ) {
        return false;
    }
    if nvf_play::dialogue::held(game) {
        return false;
    }
    game.dialogue
        .as_ref()
        .is_some_and(|c| c.through.unwrap_or(c.actor) != target)
}

/// Returns `true` only when activating an occluding non-load door produced a real
/// opening or scripted activation outcome (never `None`, `Err`, `ByHand::Refused`,
/// `Outcome::Locked`, `Outcome::Disabled`, or closing the door).
pub fn occluder_activation_succeeded(done: Option<&Result<ByHand, String>>) -> bool {
    match done {
        Some(Ok(ByHand::Script)) => true,
        Some(Ok(ByHand::Default(a))) => {
            matches!(a.outcome, Outcome::DoorToggled { open: true } | Outcome::Activated)
        }
        _ => false,
    }
}

/// Returns `true` iff `door` is a placed load `DOOR` (`teleport.is_some()`,
/// `BaseData::Door(_)`) that is currently unlocked against the player.
pub fn is_unlocked_load_door(game: &Game<'_>, door: FormId) -> bool {
    let Some(placed) = game.world.placed.get(door) else {
        return false;
    };
    let base = game.world.peek(door).map_or(placed.base, |s| s.base);
    placed.teleport.is_some()
        && game
            .world
            .activation_base(base)
            .is_some_and(|f| matches!(f.data, BaseData::Door(_)))
        && !game.door_locked_against_in(&game.world, FormId::PLAYER_REF, door)
}

/// Returns `false` when `target_space` is known to differ from `here_space`, preventing
/// `oblivion_hooks::retry_pick` from burning `StanceRetry` commits aiming at an intervening
/// load door instead of letting `Phase::Aim` re-approach across spaces (`T20` Cluster 20A).
pub fn retry_pick_allowed_in_space(here_space: Space, target_space: Option<Space>) -> bool {
    target_space.is_none_or(|s| s == here_space)
}

/// Plans assisted Oblivion handling of a closed non-load `DOOR` occluding a live
/// interaction target during `PlayerActivate` or `Talk` (`T20` Cluster 20A).
///
/// - Admits `Action::PlayerActivate` targeting live `Item | Container | Activator |
///   Furniture | Actor` and `Action::Talk` targeting live `Actor | Activator`.
/// - Returns [`OccluderDoorPlan::Open`] when the closed non-load door is unlocked,
///   faction-authorized, OR locked with an `XLOC` key the player genuinely carries in
///   inventory (`!game.door_locked_against_in(...)`).
/// - Returns [`OccluderDoorPlan::PickAndOpen`] when the door is locked without a carried
///   key, not `RequiresKey`, not broken, not already lockpick-attempted this step, and the
///   player carries at least one lockpick or the Skeleton Key (`transit_lock_can_open`).
/// - Strictly refuses load doors (`teleport.is_some()`), `parent_activate_only`, already
///   open doors, `RequiresKey` without key, broken locks, 0 lockpicks, `activation_refused`,
///   `player_interaction_disabled`, strict/legacy runs, and non-Oblivion games.
pub fn plan_occluding_non_load_door(
    state: &AssistedInteractState,
    assisted_oblivion: bool,
    action: &Action,
    target: FormId,
    miss: &AimMiss,
    game: &Game<'_>,
) -> Option<OccluderDoorPlan> {
    if !assisted_oblivion || !game.is_oblivion() {
        return None;
    }
    let AimMiss::DifferentRef { id, .. } = miss else {
        return None;
    };
    let occluder = FormId(*id);
    if occluder == target || state.occluders_opened.contains(&occluder) {
        return None;
    }
    let target_present = !game.world.peek(target).is_some_and(|s| s.deleted())
        && game.world.is_enabled(target).unwrap_or(true);
    if !target_present {
        return None;
    }
    let base_of = |id: FormId| {
        game.world
            .peek(id)
            .map(|s| s.base)
            .or_else(|| game.world.placed.get(id).map(|p| p.base))
    };
    let target_ok = match action {
        Action::PlayerActivate { .. } => base_of(target)
            .and_then(|b| game.world.activation_base(b))
            .is_some_and(|f| {
                matches!(
                    f.data,
                    BaseData::Item(_)
                        | BaseData::Container(_)
                        | BaseData::Activator
                        | BaseData::Furniture
                        | BaseData::Actor(_)
                )
            }),
        Action::Talk { .. } => base_of(target)
            .and_then(|b| game.world.activation_base(b))
            .is_some_and(|f| matches!(f.data, BaseData::Actor(_) | BaseData::Activator)),
        _ => false,
    };
    if !target_ok {
        return None;
    }
    let placed = game.world.placed.get(occluder)?;
    if placed.teleport.is_some() || placed.parent_activate_only {
        return None;
    }
    let occluder_is_door = base_of(occluder)
        .and_then(|b| game.world.activation_base(b))
        .is_some_and(|f| matches!(f.data, BaseData::Door(_)));
    if !occluder_is_door {
        return None;
    }
    let open = game
        .world
        .peek(occluder)
        .map_or(placed.open_by_default, |s| s.open);
    if open
        || game.activation_refused(occluder)
        || game.player_interaction_disabled(occluder)
    {
        return None;
    }
    if !game.door_locked_against_in(&game.world, FormId::PLAYER_REF, occluder) {
        Some(OccluderDoorPlan::Open(occluder))
    } else if !state.occluders_unlocked_once.contains(&occluder)
        && transit_lock_can_open(game, occluder)
    {
        Some(OccluderDoorPlan::PickAndOpen(occluder))
    } else {
        None
    }
}

/// Returns `Some(occluder)` when assisted Oblivion mode should activate a closed,
/// unlocked (or key-held), non-load `DOOR` occluding a live `BaseData::Item(_)` during
/// `PlayerActivate`.
///
/// Purely generic on record types, flags, and live simulation state — zero name,
/// EditorID, FormID, or quest assumptions.
pub fn occluding_non_load_door_to_open(
    state: &AssistedInteractState,
    assisted_oblivion: bool,
    action: &Action,
    target: FormId,
    miss: &AimMiss,
    game: &Game<'_>,
) -> Option<FormId> {
    if !matches!(action, Action::PlayerActivate { .. }) {
        return None;
    }
    let target_base = game
        .world
        .peek(target)
        .map(|s| s.base)
        .or_else(|| game.world.placed.get(target).map(|p| p.base));
    let target_is_item = target_base
        .and_then(|b| game.world.activation_base(b))
        .is_some_and(|f| matches!(f.data, BaseData::Item(_)));
    if !target_is_item {
        return None;
    }
    match plan_occluding_non_load_door(state, assisted_oblivion, action, target, miss, game) {
        Some(OccluderDoorPlan::Open(door)) => Some(door),
        _ => None,
    }
}

/// Whether a by-hand activation result should emit `nvf_play::world_sounds::Activated`.
///
/// Mirrors `nvf_play::activate` (#6980): a locked or disabled default activation (or a
/// refused activation) did not open or traverse the object and must not play the
/// load-door open or activation sound.
pub fn activation_emits_world_sound(done: &Result<ByHand, String>) -> bool {
    match done {
        Ok(ByHand::Default(a)) => {
            !matches!(a.outcome, Outcome::Locked { .. } | Outcome::Disabled)
        }
        Ok(ByHand::Refused) | Err(_) => false,
        Ok(_) => true,
    }
}

/// Read-only mirror of Oblivion `LockpickMenu` admission (`fnv_game::lockpick::rules`).
///
/// Returns `true` only when activating locked `door` can actually open `LockpickMenu`
/// (locked, not faction-authorized, not `RequiresKey`, not broken, and the player carries
/// at least one lockpick or the Skeleton Key). Prevents `MenuProgress::begin_transit_activation`
/// from spinning up `TransitLock` when the engine immediately refuses the menu.
pub fn transit_lock_can_open(game: &Game<'_>, door: FormId) -> bool {
    if !game.is_oblivion() {
        return false;
    }
    let Some(lock) = game.world.lock_of(door).filter(|l| l.locked) else {
        return false;
    };
    if game.faction_door_authorized(FormId::PLAYER_REF, door) {
        return false;
    }
    let source = game.world.lock_source(door);
    if Level::of_for_game(lock.level, true) == Level::RequiresKey {
        return false;
    }
    if game.locks.broken.contains(&source) {
        return false;
    }
    let inv = game
        .world
        .peek(FormId::PLAYER_REF)
        .and_then(|s| s.inventory.as_ref());
    let pins = inv.map_or(0, |i| i.count(BOBBY_PIN));
    let has_skeleton = inv.is_some_and(|i| i.count(MISC_SKELETON_KEY) > 0);
    pins > 0 || has_skeleton
}

/// Returns `true` strictly in assisted Oblivion mode when `Action::EndTalk` is on a
/// forced-choice dialogue screen (`!topic_list` with no goodbye choice) AND the next
/// substantive step is `Action::Talk { actor, topic: Some(next_topic) }` for the SAME
/// active dialogue actor where `next_topic` is already an offered visible choice.
pub fn end_talk_yields_to_next_talk_choice(
    assisted_oblivion: bool,
    game: &Game<'_>,
    tail: &[Action],
) -> bool {
    if !assisted_oblivion || !game.is_oblivion() {
        return false;
    }
    let Some(c) = game.dialogue.as_ref() else {
        return false;
    };
    if nvf_play::dialogue::held(game) || c.line.is_some() || c.ending {
        return false;
    }
    // Only apply on a forced-choice screen where unforced Tab cannot leave.
    if c.topic_list
        || game
            .visible_dialogue_choices()
            .any(|(_, ch)| game.choice_only_leaves(ch))
    {
        return false;
    }
    let Some(Action::Talk {
        actor,
        topic: Some(next_topic),
        ..
    }) = next_substantive(tail)
    else {
        return false;
    };
    let active_ref = c.through.unwrap_or(c.actor);
    let Ok(next_actor) = runner::resolve(game, actor) else {
        return false;
    };
    if next_actor != active_ref {
        return false;
    }
    let Ok(wanted_topic) = runner::resolve(game, next_topic) else {
        return false;
    };
    game.visible_dialogue_choices()
        .any(|(_, ch)| ch.topic == wanted_topic)
}

/// Strictly in assisted Oblivion mode, when `Action::Talk { actor, topic: Some(topic) }`
/// runs while already in an unheld, finished conversation with `actor`, select `topic` if
/// it is already an offered visible choice instead of no-oping.
///
/// Returns `Ok(true)` if the choice was selected, `Ok(false)` if not applicable.
pub fn pick_offered_choice_in_active_talk(
    assisted_oblivion: bool,
    game: &mut Game<'_>,
    actor: &str,
    topic: Option<&str>,
) -> Result<bool, String> {
    if !assisted_oblivion || !game.is_oblivion() {
        return Ok(false);
    }
    let Some(topic_str) = topic else {
        return Ok(false);
    };
    let Some(c) = game.dialogue.as_ref() else {
        return Ok(false);
    };
    if nvf_play::dialogue::held(game) || c.line.is_some() || c.ending {
        return Ok(false);
    }
    let active_ref = c.through.unwrap_or(c.actor);
    if runner::resolve(game, actor).ok() != Some(active_ref) {
        return Ok(false);
    }
    let Ok(wanted_topic) = runner::resolve(game, topic_str) else {
        return Ok(false);
    };
    let Some(source_idx) = game
        .visible_dialogue_choices()
        .find_map(|(idx, ch)| (ch.topic == wanted_topic).then_some(idx))
    else {
        return Ok(false);
    };
    game.choose(source_idx)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use fnv_esm::Plugin;
    use fnv_game::dialogue::{Choice, Conversation, Line};
    use fnv_sim::refs::Teleport;
    use fnv_sim::world::Activation;
    use nvf_play::script::ScriptState;
    use nvf_play::sim::test_world::{door_base, item_base, placed, sim};

    fn sub(sig: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(6 + data.len());
        out.extend_from_slice(sig);
        out.extend_from_slice(&(data.len() as u16).to_le_bytes());
        out.extend_from_slice(data);
        out
    }

    fn rec(sig: &[u8; 4], id: u32, body: &[u8], tes4: bool) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(sig);
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&id.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        if !tes4 {
            out.extend_from_slice(&0u32.to_le_bytes());
        }
        out.extend_from_slice(body);
        out
    }

    fn grup_top(label: &[u8; 4], body: &[u8], tes4: bool) -> Vec<u8> {
        let hdr_len = if tes4 { 20 } else { 24 };
        let mut out = Vec::new();
        out.extend_from_slice(b"GRUP");
        out.extend_from_slice(&((hdr_len + body.len()) as u32).to_le_bytes());
        out.extend_from_slice(label);
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        if !tes4 {
            out.extend_from_slice(&0u32.to_le_bytes());
        }
        out.extend_from_slice(body);
        out
    }

    fn header(tes4: bool) -> Vec<u8> {
        let mut hedr = Vec::new();
        hedr.extend_from_slice(&(if tes4 { 1.0f32 } else { 1.34f32 }).to_le_bytes());
        hedr.extend_from_slice(&1u32.to_le_bytes());
        hedr.extend_from_slice(&0x0000_0800u32.to_le_bytes());
        let body = sub(b"HEDR", &hedr);
        let mut out = Vec::new();
        out.extend_from_slice(b"TES4");
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend_from_slice(&1u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        if !tes4 {
            out.extend_from_slice(&15u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
        }
        out.extend_from_slice(&body);
        out
    }

    fn synthetic_plugin(tes4: bool) -> Plugin {
        let mut bytes = header(tes4);
        bytes.extend(grup_top(
            b"NPC_",
            &rec(
                b"NPC_",
                FormId::PLAYER_BASE.0,
                &sub(b"EDID", b"TestHero\0"),
                tes4,
            ),
            tes4,
        ));
        let miscs = [
            rec(b"MISC", BOBBY_PIN.0, &sub(b"EDID", b"TestPick\0"), tes4),
            rec(
                b"MISC",
                MISC_SKELETON_KEY.0,
                &sub(b"EDID", b"TestSkeleton\0"),
                tes4,
            ),
        ]
        .concat();
        bytes.extend(grup_top(b"MISC", &miscs, tes4));
        bytes.extend(grup_top(
            b"DOOR",
            &rec(b"DOOR", 0x0C00, &sub(b"EDID", b"TestPortal\0"), tes4),
            tes4,
        ));
        Plugin::parse(&bytes, "AssistedInteractTest.esm".into()).unwrap()
    }

    fn tes4_door_base(id: u32) -> fnv_sim::forms::BaseForm {
        let mut b = door_base(id);
        b.sig = *b"DOOR";
        b
    }

    fn activator_base(id: u32) -> fnv_sim::forms::BaseForm {
        let mut b = door_base(id);
        b.sig = *b"ACTI";
        b.data = BaseData::Activator;
        b
    }

    fn diff_ref(id: u32) -> AimMiss {
        AimMiss::DifferentRef {
            id,
            name: "Occluder".into(),
            distance: 64.0,
        }
    }

    fn activate_action(target: &str) -> Action {
        Action::PlayerActivate {
            target: target.into(),
            actor: None,
            label: None,
        }
    }

    #[test]
    fn t03_3a_closed_unlocked_non_load_door_occluding_item_admitted_once_and_guards_refuse() {
        const ITEM_BASE: u32 = 0x1001;
        const DOOR_BASE: u32 = 0x1002;
        const ACTI_BASE: u32 = 0x1003;
        const ITEM_REF: u32 = 0x2001;
        const ACTI_REF: u32 = 0x2002;
        const LID_REF: u32 = 0x2010;
        const LOAD_DOOR_REF: u32 = 0x2011;
        const PARENT_ONLY_REF: u32 = 0x2012;
        const OPEN_DEFAULT_REF: u32 = 0x2013;

        let build_sim = || {
            let mut load_door = placed(LOAD_DOOR_REF, DOOR_BASE);
            load_door.teleport = Some(Teleport {
                door: FormId(0x2099),
                pos: [0.0; 3],
                rot: [0.0; 3],
                no_alarm: false,
            });
            let mut parent_only = placed(PARENT_ONLY_REF, DOOR_BASE);
            parent_only.parent_activate_only = true;
            let mut open_default = placed(OPEN_DEFAULT_REF, DOOR_BASE);
            open_default.open_by_default = true;
            sim(
                vec![
                    item_base(ITEM_BASE),
                    tes4_door_base(DOOR_BASE),
                    activator_base(ACTI_BASE),
                ],
                vec![
                    placed(ITEM_REF, ITEM_BASE),
                    placed(ACTI_REF, ACTI_BASE),
                    placed(LID_REF, DOOR_BASE),
                    load_door,
                    parent_only,
                    open_default,
                ],
            )
        };
        let script_tes4 = ScriptState::over_plugins(&[synthetic_plugin(true)]);
        let mut game = Game::new(
            script_tes4.rt.as_ref().unwrap().game.data,
            build_sim().world,
            Default::default(),
        );
        let mut state = AssistedInteractState::default();
        let act = activate_action("0x00002001");

        // 1. Unlocked closed non-load door occluding a live item -> admitted.
        assert_eq!(
            occluding_non_load_door_to_open(
                &state,
                true,
                &act,
                FormId(ITEM_REF),
                &diff_ref(LID_REF),
                &game,
            ),
            Some(FormId(LID_REF))
        );

        // 2. Strict/legacy mode -> refused.
        assert_eq!(
            occluding_non_load_door_to_open(
                &state,
                false,
                &act,
                FormId(ITEM_REF),
                &diff_ref(LID_REF),
                &game,
            ),
            None
        );

        // 3. Non-Oblivion game -> refused even if flag true.
        let script_fnv = ScriptState::over_plugins(&[synthetic_plugin(false)]);
        let fnv_game = Game::new(
            script_fnv.rt.as_ref().unwrap().game.data,
            build_sim().world,
            Default::default(),
        );
        assert_eq!(
            occluding_non_load_door_to_open(
                &state,
                true,
                &act,
                FormId(ITEM_REF),
                &diff_ref(LID_REF),
                &fnv_game,
            ),
            None
        );

        // 4. Load door (teleport.is_some()) -> refused.
        assert_eq!(
            occluding_non_load_door_to_open(
                &state,
                true,
                &act,
                FormId(ITEM_REF),
                &diff_ref(LOAD_DOOR_REF),
                &game,
            ),
            None
        );

        // 5. parent_activate_only -> refused.
        assert_eq!(
            occluding_non_load_door_to_open(
                &state,
                true,
                &act,
                FormId(ITEM_REF),
                &diff_ref(PARENT_ONLY_REF),
                &game,
            ),
            None
        );

        // 6. Open-by-default door -> refused.
        assert_eq!(
            occluding_non_load_door_to_open(
                &state,
                true,
                &act,
                FormId(ITEM_REF),
                &diff_ref(OPEN_DEFAULT_REF),
                &game,
            ),
            None
        );

        // 7. Non-item target (activator) -> refused.
        assert_eq!(
            occluding_non_load_door_to_open(
                &state,
                true,
                &act,
                FormId(ACTI_REF),
                &diff_ref(LID_REF),
                &game,
            ),
            None
        );

        // 8. Locked non-load door -> refused.
        game.world.lock(FormId(LID_REF), Some(20)).unwrap();
        assert_eq!(
            occluding_non_load_door_to_open(
                &state,
                true,
                &act,
                FormId(ITEM_REF),
                &diff_ref(LID_REF),
                &game,
            ),
            None
        );
        game.world.get(FormId(LID_REF)).unwrap().lock = None;

        // 9. Already-open door in runtime world -> refused.
        game.world.get(FormId(LID_REF)).unwrap().open = true;
        assert_eq!(
            occluding_non_load_door_to_open(
                &state,
                true,
                &act,
                FormId(ITEM_REF),
                &diff_ref(LID_REF),
                &game,
            ),
            None
        );
        game.world.get(FormId(LID_REF)).unwrap().open = false;

        // 10. activation_refused & player_interaction_disabled -> refused.
        game.oblivion_scripts.closed_gates.insert(FormId(LID_REF));
        assert_eq!(
            occluding_non_load_door_to_open(
                &state,
                true,
                &act,
                FormId(ITEM_REF),
                &diff_ref(LID_REF),
                &game,
            ),
            None
        );
        game.oblivion_scripts.closed_gates.remove(&FormId(LID_REF));
        game.gaps.interaction_disabled.insert(FormId(LID_REF));
        assert_eq!(
            occluding_non_load_door_to_open(
                &state,
                true,
                &act,
                FormId(ITEM_REF),
                &diff_ref(LID_REF),
                &game,
            ),
            None
        );
        game.gaps.interaction_disabled.remove(&FormId(LID_REF));

        // 11. Non-DifferentRef misses (None, StaleView, MatchingBlocked, OutOfEyeReach)
        // are strictly rejected — never nominate an occluder from stale or empty picks.
        for non_diff in [
            AimMiss::None,
            AimMiss::StaleView,
            AimMiss::MatchingBlocked,
            AimMiss::MatchingOutOfEyeReach(200.0),
        ] {
            assert_eq!(
                occluding_non_load_door_to_open(
                    &state,
                    true,
                    &act,
                    FormId(ITEM_REF),
                    &non_diff,
                    &game,
                ),
                None
            );
        }

        // 12. Failed/refused/locked activation does NOT arm wait, returns false, and
        // STILL records the door in the once-per-step guard so it never loops.
        let locked_res = Ok(ByHand::Default(Activation {
            outcome: Outcome::Locked { level: 40 },
            unlocked_with: None,
            script: None,
        }));
        let closed_res = Ok(ByHand::Default(Activation {
            outcome: Outcome::DoorToggled { open: false },
            unlocked_with: None,
            script: None,
        }));
        let opened_res = Ok(ByHand::Default(Activation {
            outcome: Outcome::DoorToggled { open: true },
            unlocked_with: None,
            script: None,
        }));
        assert!(!occluder_activation_succeeded(None));
        assert!(!occluder_activation_succeeded(Some(&Err("denied".into()))));
        assert!(!occluder_activation_succeeded(Some(&Ok(ByHand::Refused))));
        assert!(!occluder_activation_succeeded(Some(&locked_res)));
        assert!(!occluder_activation_succeeded(Some(&closed_res)));
        assert!(occluder_activation_succeeded(Some(&opened_res)));
        assert!(occluder_activation_succeeded(Some(&Ok(ByHand::Script))));

        let mut fail_state = AssistedInteractState::default();
        assert!(!fail_state.record_occluder_activation(FormId(LID_REF), Some(&locked_res), 10.0));
        assert_eq!(
            fail_state.poll_occluder_wait(10.5, |_| Some(true)),
            OccluderWait::Idle
        );
        assert_eq!(
            occluding_non_load_door_to_open(
                &fail_state,
                true,
                &act,
                FormId(ITEM_REF),
                &diff_ref(LID_REF),
                &game,
            ),
            None
        );

        // 13. Successful activation arms wait, refuses repeats on the same step, and
        // distinguishes confirmed Opened from TimedOut.
        assert!(state.record_occluder_activation(FormId(LID_REF), Some(&opened_res), 10.0));
        assert_eq!(
            occluding_non_load_door_to_open(
                &state,
                true,
                &act,
                FormId(ITEM_REF),
                &diff_ref(LID_REF),
                &game,
            ),
            None
        );
        assert_eq!(
            state.poll_occluder_wait(10.05, |_| Some(true)),
            OccluderWait::Waiting
        );
        assert_eq!(
            state.poll_occluder_wait(10.20, |_| Some(false)),
            OccluderWait::Waiting
        );
        assert_eq!(
            state.poll_occluder_wait(10.20, |_| Some(true)),
            OccluderWait::Opened(FormId(LID_REF))
        );
        assert_eq!(
            state.poll_occluder_wait(10.25, |_| Some(true)),
            OccluderWait::Idle
        );

        // Timeout without confirmed opening returns TimedOut (not Opened).
        let mut timeout_state = AssistedInteractState::default();
        assert!(timeout_state.record_occluder_activation(FormId(LID_REF), Some(&opened_res), 20.0));
        assert_eq!(
            timeout_state.poll_occluder_wait(20.0 + OCCLUDER_MAX_WAIT_SECS, |_| Some(false)),
            OccluderWait::TimedOut(FormId(LID_REF))
        );
        assert_eq!(
            timeout_state.poll_occluder_wait(25.0, |_| Some(false)),
            OccluderWait::Idle
        );
    }

    #[test]
    fn t03_3b_activation_sound_suppresses_locked_and_disabled() {
        let locked = Ok(ByHand::Default(Activation {
            outcome: Outcome::Locked { level: 60 },
            unlocked_with: None,
            script: None,
        }));
        let disabled = Ok(ByHand::Default(Activation {
            outcome: Outcome::Disabled,
            unlocked_with: None,
            script: None,
        }));
        let teleported = Ok(ByHand::Default(Activation {
            outcome: Outcome::Teleported {
                to_door: FormId(2),
                cell: Some(FormId(3)),
                pos: [0.0; 3],
                rot: [0.0; 3],
            },
            unlocked_with: None,
            script: None,
        }));
        assert!(!activation_emits_world_sound(&locked));
        assert!(!activation_emits_world_sound(&disabled));
        assert!(!activation_emits_world_sound(&Ok(ByHand::Refused)));
        assert!(!activation_emits_world_sound(&Err("fail".into())));
        assert!(activation_emits_world_sound(&teleported));
        assert!(activation_emits_world_sound(&Ok(ByHand::Script)));
    }

    #[test]
    fn t03_3b_transit_lock_can_open_checks_pins_skeleton_key_and_key_only() {
        let mut script = ScriptState::over_plugins(&[synthetic_plugin(true)]);
        let game = &mut script.rt.as_mut().unwrap().game;
        let door = game
            .world
            .place(FormId(0x0C00), None, [0.0; 3], [0.0; 3], 1)
            .unwrap();
        // Unlocked -> false.
        assert!(!transit_lock_can_open(game, door));

        // Locked (level 60) with 0 lockpicks -> false (matches seq_087 refusal).
        game.world.lock(door, Some(60)).unwrap();
        assert!(!transit_lock_can_open(game, door));

        // With 1 lockpick -> true.
        game.world.add_item(FormId::PLAYER_REF, BOBBY_PIN, 1).unwrap();
        assert!(transit_lock_can_open(game, door));

        // Key-only lock (level 100 in Oblivion) -> false even with lockpicks.
        game.world.lock(door, Some(100)).unwrap();
        assert!(!transit_lock_can_open(game, door));

        // Broken lock -> false even with lockpicks.
        game.world.lock(door, Some(40)).unwrap();
        game.locks.broken.insert(game.world.lock_source(door));
        assert!(!transit_lock_can_open(game, door));
        game.locks.broken.clear();

        // Skeleton Key with 0 lockpicks -> true.
        game.world.remove_item(FormId::PLAYER_REF, BOBBY_PIN, 1).unwrap();
        assert!(!transit_lock_can_open(game, door));
        game.world
            .add_item(FormId::PLAYER_REF, MISC_SKELETON_KEY, 1)
            .unwrap();
        assert!(transit_lock_can_open(game, door));
    }

    #[test]
    fn t03_3b_already_unlocked_load_door_pick_lock_and_duplicate_activate_skip() {
        let mut state = AssistedInteractState::default();
        let door = FormId(0x3001);
        let other = FormId(0x3002);
        let inside = Space::Interior(0x4001);
        let outside = Space::World(0x003C);
        let teleported = ByHand::Default(Activation {
            outcome: Outcome::Teleported {
                to_door: FormId(0x3099),
                cell: Some(FormId(0x4001)),
                pos: [0.0; 3],
                rot: [0.0; 3],
            },
            unlocked_with: None,
            script: None,
        });
        let pick_action = Action::PickLock {
            max_attempts: Some(20),
        };
        let dup_activate = activate_action("0x00003001");

        // Strict mode never records or skips.
        state.note_player_activate_outcome(false, door, &teleported, Some(inside), &[pick_action.clone()]);
        assert_eq!(
            state.admit_already_unlocked_pick_lock(false, false, inside, |_| true),
            None
        );

        // Assisted mode: unlocked load door teleported into `inside` before `PickLock`.
        state.note_player_activate_outcome(
            true,
            door,
            &teleported,
            Some(inside),
            &[pick_action.clone(), dup_activate.clone()],
        );
        state.on_step_advanced(Some(&pick_action));
        // If LockpickMenu is actually open -> refuse skip!
        assert_eq!(
            state.admit_already_unlocked_pick_lock(true, true, inside, |_| true),
            None
        );

        // Re-arm and test still-locked door -> refuse skip!
        state.note_player_activate_outcome(true, door, &teleported, Some(inside), &[pick_action.clone()]);
        assert_eq!(
            state.admit_already_unlocked_pick_lock(true, false, inside, |_| false),
            None
        );

        // Re-arm and test wrong space -> refuse skip (preserving until arrival in `inside`)!
        state.note_player_activate_outcome(true, door, &teleported, Some(inside), &[pick_action.clone()]);
        assert_eq!(
            state.admit_already_unlocked_pick_lock(true, false, outside, |_| true),
            None
        );
        // Once the loading screen completes and player is in `inside`, it admits cleanly.
        assert_eq!(
            state.admit_already_unlocked_pick_lock(true, false, inside, |_| true),
            Some(door)
        );
        state.reset();

        // Happy path: completes PickLock and arms single-use duplicate activate skip.
        state.note_player_activate_outcome(
            true,
            door,
            &teleported,
            Some(inside),
            &[pick_action.clone(), dup_activate.clone()],
        );
        state.on_step_advanced(Some(&pick_action));
        assert_eq!(
            state.admit_already_unlocked_pick_lock(true, false, inside, |d| d == door),
            Some(door)
        );
        state.on_step_advanced(Some(&dup_activate));
        // Different target fails closed (and consumes the single-use slot).
        assert!(!state.consume_duplicate_door_activate(true, false, other, inside, |_| true));

        // Open LockpickScreen refuses duplicate door skip (parity with PickLock guard).
        state.note_player_activate_outcome(true, door, &teleported, Some(inside), &[pick_action.clone()]);
        assert_eq!(
            state.admit_already_unlocked_pick_lock(true, false, inside, |_| true),
            Some(door)
        );
        state.on_step_advanced(Some(&dup_activate));
        assert!(!state.consume_duplicate_door_activate(true, true, door, inside, |_| true));

        // Re-arm happy path and verify exact duplicate door activate skips once.
        state.note_player_activate_outcome(true, door, &teleported, Some(inside), &[pick_action.clone()]);
        assert_eq!(
            state.admit_already_unlocked_pick_lock(true, false, inside, |_| true),
            Some(door)
        );
        state.on_step_advanced(Some(&dup_activate));
        assert!(state.consume_duplicate_door_activate(true, false, door, inside, |_| true));
        // Second call is consumed and returns false.
        assert!(!state.consume_duplicate_door_activate(true, false, door, inside, |_| true));
    }

    #[test]
    fn t03_3c_end_talk_yields_and_active_talk_selects_offered_forced_choice() {
        let mut script = ScriptState::over_plugins(&[synthetic_plugin(true)]);
        let game = &mut script.rt.as_mut().unwrap().game;
        let speaker = FormId(0x5101);
        let other_actor = FormId(0x5102);
        let offered_topic = FormId(0x5201);
        let unoffered_topic = FormId(0x5202);
        let info_id = FormId(0x5301);
        let speaker_hex = format!("0x{:08X}", speaker.0);
        let other_actor_hex = format!("0x{:08X}", other_actor.0);
        let offered_hex = format!("0x{:08X}", offered_topic.0);
        let unoffered_hex = format!("0x{:08X}", unoffered_topic.0);

        let forced_conv = || Conversation {
            actor: speaker,
            through: None,
            line: None,
            choices: vec![Choice {
                topic: offered_topic,
                info: info_id,
                chars: 18,
                prompt: false,
                goodbye: false,
                darkened: false,
                challenge: None,
                dumb: false,
            }],
            topic_list: false,
            lines: 1,
            then: None,
            ending: false,
        };
        let next_matching_talk = [Action::Talk {
            actor: speaker_hex.clone(),
            topic: Some(offered_hex.clone()),
            label: None,
        }];
        let next_attack = [Action::Attack {
            target: speaker_hex.clone(),
        }];
        let next_other_actor = [Action::Talk {
            actor: other_actor_hex,
            topic: Some(offered_hex.clone()),
            label: None,
        }];
        let next_other_topic = [Action::Talk {
            actor: speaker_hex.clone(),
            topic: Some(unoffered_hex),
            label: None,
        }];

        game.dialogue = Some(forced_conv());

        // Forced-choice screen + next matching Talk choice -> yields in assisted mode.
        assert!(end_talk_yields_to_next_talk_choice(true, game, &next_matching_talk));
        // Strict/legacy mode -> refused.
        assert!(!end_talk_yields_to_next_talk_choice(false, game, &next_matching_talk));
        // Next step Attack -> refused.
        assert!(!end_talk_yields_to_next_talk_choice(true, game, &next_attack));
        // Different actor -> refused.
        assert!(!end_talk_yields_to_next_talk_choice(true, game, &next_other_actor));
        // Topic not offered -> refused.
        assert!(!end_talk_yields_to_next_talk_choice(true, game, &next_other_topic));

        // Active speech line -> refused.
        game.dialogue.as_mut().unwrap().line = Some(Line {
            topic: FormId(0xC8),
            info: FormId(0x10),
            response: 0,
            remaining: 1.0,
        });
        assert!(!end_talk_yields_to_next_talk_choice(true, game, &next_matching_talk));
        assert_eq!(
            pick_offered_choice_in_active_talk(true, game, &speaker_hex, Some(&offered_hex)),
            Ok(false)
        );
        game.dialogue.as_mut().unwrap().line = None;

        // Held by another menu -> refused.
        game.menu = Some(1008);
        assert!(!end_talk_yields_to_next_talk_choice(true, game, &next_matching_talk));
        assert_eq!(
            pick_offered_choice_in_active_talk(true, game, &speaker_hex, Some(&offered_hex)),
            Ok(false)
        );
        game.menu = None;

        // Topic list (not forced choice) -> EndTalk does not yield (normal Tab handles it).
        game.dialogue.as_mut().unwrap().topic_list = true;
        assert!(!end_talk_yields_to_next_talk_choice(true, game, &next_matching_talk));
        game.dialogue.as_mut().unwrap().topic_list = false;

        // Selecting the offered choice on the active conversation succeeds in assisted mode
        // and emits ChoiceMade; strict mode returns Ok(false).
        assert_eq!(
            pick_offered_choice_in_active_talk(false, game, &speaker_hex, Some(&offered_hex)),
            Ok(false)
        );
        let events_before = game.events.len();
        assert_eq!(
            pick_offered_choice_in_active_talk(true, game, &speaker_hex, Some(&offered_hex)),
            Ok(true)
        );
        assert!(game.events[events_before..].iter().any(|e| matches!(
            e.kind,
            fnv_game::trace::EventKind::ChoiceMade { actor, topic, info, .. }
                if actor == speaker && topic == offered_topic && info == info_id
        )));
    }

    fn grup_typed(label: &[u8; 4], group_type: u32, body: &[u8], tes4: bool) -> Vec<u8> {
        let hdr_len = if tes4 { 20 } else { 24 };
        let mut out = Vec::new();
        out.extend_from_slice(b"GRUP");
        out.extend_from_slice(&((hdr_len + body.len()) as u32).to_le_bytes());
        out.extend_from_slice(label);
        out.extend_from_slice(&group_type.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        if !tes4 {
            out.extend_from_slice(&0u32.to_le_bytes());
        }
        out.extend_from_slice(body);
        out
    }

    fn header_with_masters(tes4: bool, masters: &[&str]) -> Vec<u8> {
        let mut hedr = Vec::new();
        hedr.extend_from_slice(&(if tes4 { 1.0f32 } else { 1.34f32 }).to_le_bytes());
        hedr.extend_from_slice(&1u32.to_le_bytes());
        hedr.extend_from_slice(&0x0000_0800u32.to_le_bytes());
        let mut body = sub(b"HEDR", &hedr);
        for m in masters {
            let mut s = m.as_bytes().to_vec();
            s.push(0);
            body.extend_from_slice(&sub(b"MAST", &s));
            body.extend_from_slice(&sub(b"DATA", &0u64.to_le_bytes()));
        }
        let flags = u32::from(masters.is_empty());
        let mut out = Vec::new();
        out.extend_from_slice(b"TES4");
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend_from_slice(&flags.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        if !tes4 {
            out.extend_from_slice(&15u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
        }
        out.extend_from_slice(&body);
        out
    }

    fn info_result_script_subs(opcode: u16) -> Vec<u8> {
        let scda = [
            opcode.to_le_bytes()[0],
            opcode.to_le_bytes()[1],
            0u8,
            0u8,
        ];
        let mut schr = Vec::with_capacity(20);
        schr.extend_from_slice(&0u32.to_le_bytes());
        schr.extend_from_slice(&0u32.to_le_bytes());
        schr.extend_from_slice(&(scda.len() as u32).to_le_bytes());
        schr.extend_from_slice(&0u32.to_le_bytes());
        schr.extend_from_slice(&0u16.to_le_bytes());
        schr.extend_from_slice(&1u16.to_le_bytes());
        [sub(b"SCHR", &schr), sub(b"SCDA", &scda)].concat()
    }

    #[allow(clippy::too_many_arguments)]
    fn synth_info_rec(
        tes4: bool,
        info_id: u32,
        quest_id: u32,
        goodbye: bool,
        choices: &[u32],
        add_topics: &[u32],
        script_opcode: Option<u16>,
    ) -> Vec<u8> {
        let flags1 = u8::from(goodbye);
        let data = if tes4 {
            vec![0u8, 0u8, flags1]
        } else {
            vec![0u8, 0u8, flags1, 0u8]
        };
        let mut body = Vec::new();
        body.extend(sub(b"DATA", &data));
        body.extend(sub(b"QSTI", &quest_id.to_le_bytes()));
        body.extend(sub(b"NAM1", b"Synthetic dialogue response.\0"));
        for &c in choices {
            body.extend(sub(b"TCLT", &c.to_le_bytes()));
        }
        for &t in add_topics {
            body.extend(sub(b"NAME", &t.to_le_bytes()));
        }
        if let Some(op) = script_opcode {
            body.extend(info_result_script_subs(op));
        }
        rec(b"INFO", info_id, &body, tes4)
    }

    fn synth_dial_with_infos(
        tes4: bool,
        dial_id: u32,
        edid: &str,
        full: &str,
        quest_id: u32,
        infos: &[u8],
    ) -> Vec<u8> {
        let mut body = Vec::new();
        body.extend(sub(b"EDID", format!("{edid}\0").as_bytes()));
        body.extend(sub(b"QSTI", &quest_id.to_le_bytes()));
        body.extend(sub(b"FULL", format!("{full}\0").as_bytes()));
        body.extend(sub(b"DATA", if tes4 { &[0u8][..] } else { &[0u8, 0u8][..] }));
        let mut out = rec(b"DIAL", dial_id, &body, tes4);
        if !infos.is_empty() {
            out.extend(grup_typed(&dial_id.to_le_bytes(), 7, infos, tes4));
        }
        out
    }

    #[test]
    fn t11_11a_dead_player_skips_campaign_save_and_halts_post_death_only_on_tes4() {
        assert!(tes4_skip_dead_campaign_save(true, true));
        assert!(!tes4_skip_dead_campaign_save(false, true));
        assert!(!tes4_skip_dead_campaign_save(true, false));
        assert!(!tes4_skip_dead_campaign_save(false, false));

        assert!(tes4_halt_post_death_activity(true, true, true));
        assert!(!tes4_halt_post_death_activity(true, true, false));
        assert!(!tes4_halt_post_death_activity(true, false, true));
        assert!(!tes4_halt_post_death_activity(false, true, true));
    }

    #[test]
    fn t11_11a_unanticipated_arrest_choice_selects_pay_or_resist_and_respects_all_guards() {
        use crate::oblivion_menu::live_submenus::GuardArrestLive;

        let loot_id = FormId(0x0000_0D10);
        let quest_item_id = FormId(0x0000_0D11);
        let guard_ref = FormId(0x0000_0D20);

        let build_plugin = |tes4: bool| {
            let mut bytes = header(tes4);
            bytes.extend(grup_top(
                b"NPC_",
                &rec(
                    b"NPC_",
                    FormId::PLAYER_BASE.0,
                    &sub(b"EDID", b"SynthHero\0"),
                    tes4,
                ),
                tes4,
            ));
            let miscs = [
                rec(b"MISC", GOLD_001.0, &sub(b"EDID", b"SynthCoin\0"), tes4),
                rec(b"MISC", loot_id.0, &sub(b"EDID", b"SynthLoot\0"), tes4),
                rec(
                    b"MISC",
                    quest_item_id.0,
                    &sub(b"EDID", b"SynthRelic\0"),
                    tes4,
                ),
            ]
            .concat();
            bytes.extend(grup_top(b"MISC", &miscs, tes4));
            Plugin::parse(&bytes, "SynthArrestPolicy.esm".into()).unwrap()
        };

        let mut script = ScriptState::over_plugins(&[build_plugin(true)]);
        let g = &mut script.rt.as_mut().unwrap().game;
        g.new_game();
        g.oblivion_scripts.crime_gold = 25;

        // Separate live SimState world (with gold) while `g.world` has 0 gold: proves
        // `unanticipated_arrest_choice` consults live `&sim.world` outside `with_world`.
        let mut live_world =
            fnv_sim::World::new(g.world.forms, g.world.placed, Default::default());
        live_world
            .add_item(FormId::PLAYER_REF, GOLD_001, 200)
            .unwrap();

        let make_overlay = |bounty: i32, resolved: bool| OblivionSubmenuOverlay {
            active: Some(ActiveOblivionSubmenu::GuardArrest(GuardArrestLive {
                guard: guard_ref,
                guard_name: "SynthWatch".into(),
                bounty,
                resolved,
                status: None,
            })),
            ..Default::default()
        };
        let overlay = make_overlay(25, false);
        let move_chain = [Action::MovePlayer {
            to: "0x00000D99".into(),
        }];

        // 1. Sufficient live gold + zero stolen items -> PayGold.
        assert_eq!(
            unanticipated_arrest_choice(true, g, &live_world, Some(&overlay), &move_chain),
            Some(ArrestChoice::PayGold)
        );

        // 2. Insufficient live gold -> ResistArrest (e.g. 1g bounty with 0g carried).
        let empty_world = fnv_sim::World::new(g.world.forms, g.world.placed, Default::default());
        assert_eq!(
            unanticipated_arrest_choice(true, g, &empty_world, Some(&overlay), &move_chain),
            Some(ArrestChoice::ResistArrest)
        );

        // 3. Stolen non-quest item in `oblivion_scripts.stolen_items` -> ResistArrest
        // even when gold >= bounty (preserves stolen inventory from confiscation).
        live_world.add_item(FormId::PLAYER_REF, loot_id, 2).unwrap();
        g.oblivion_scripts.stolen_items.insert(loot_id, 2);
        assert!(player_has_confiscatable_stolen_items(g, &live_world));
        assert_eq!(
            unanticipated_arrest_choice(true, g, &live_world, Some(&overlay), &move_chain),
            Some(ArrestChoice::ResistArrest)
        );
        g.oblivion_scripts.stolen_items.clear();

        // 4. Stolen non-quest item ONLY in `oblivion_world.stolen_inventory` -> ResistArrest.
        g.oblivion_world.stolen_inventory.add(loot_id, 1);
        assert!(player_has_confiscatable_stolen_items(g, &live_world));
        assert_eq!(
            unanticipated_arrest_choice(true, g, &live_world, Some(&overlay), &move_chain),
            Some(ArrestChoice::ResistArrest)
        );
        g.oblivion_world.stolen_inventory.remove(loot_id, 1);

        // 5. Quest-flagged stolen item is NOT confiscatable -> PayGold remains allowed!
        live_world
            .add_item(FormId::PLAYER_REF, quest_item_id, 1)
            .unwrap();
        live_world.set_quest_object(quest_item_id, true);
        g.oblivion_scripts.stolen_items.insert(quest_item_id, 1);
        assert!(!player_has_confiscatable_stolen_items(g, &live_world));
        assert_eq!(
            unanticipated_arrest_choice(true, g, &live_world, Some(&overlay), &move_chain),
            Some(ArrestChoice::PayGold)
        );
        // Clearing quest-item flag restores confiscation protection -> ResistArrest.
        live_world.set_quest_object(quest_item_id, false);
        assert!(player_has_confiscatable_stolen_items(g, &live_world));
        assert_eq!(
            unanticipated_arrest_choice(true, g, &live_world, Some(&overlay), &move_chain),
            Some(ArrestChoice::ResistArrest)
        );
        g.oblivion_scripts.stolen_items.clear();

        // 6. Negative controls: strict/legacy mode, FNV, explicit ArrestChoice anywhere in route,
        // WaitMenu, arrest_observation, modal-sensitive steps, script menu, resolved/dead state.
        assert_eq!(
            unanticipated_arrest_choice(false, g, &live_world, Some(&overlay), &move_chain),
            None
        );

        let mut fnv_script = ScriptState::over_plugins(&[build_plugin(false)]);
        let fg = &mut fnv_script.rt.as_mut().unwrap().game;
        fg.oblivion_scripts.crime_gold = 25;
        assert_eq!(
            unanticipated_arrest_choice(true, fg, &live_world, Some(&overlay), &move_chain),
            None
        );

        let with_later_arrest_choice = [
            Action::MovePlayer {
                to: "0x00000D99".into(),
            },
            Action::WaitFrames { frames: 5 },
            Action::ArrestChoice {
                choice: "pay_fine".into(),
            },
        ];
        assert_eq!(
            unanticipated_arrest_choice(
                true,
                g,
                &live_world,
                Some(&overlay),
                &with_later_arrest_choice,
            ),
            None
        );

        let with_next_wait_menu = [
            Action::MovePlayer {
                to: "0x00000D99".into(),
            },
            Action::Note {
                text: "spacer".into(),
            },
            Action::WaitMenu {
                menu: 1001,
                max_frames: 60,
                label: String::new(),
                stopwatch: false,
            },
        ];
        assert_eq!(
            unanticipated_arrest_choice(true, g, &live_world, Some(&overlay), &with_next_wait_menu),
            None
        );

        for refused_action in [
            Action::WaitFrames { frames: 1 },
            Action::Note {
                text: "obs".into(),
            },
            Action::Consume {
                actor: None,
                item: "SynthLoot".into(),
                label: None,
            },
            Action::EndTalk {},
            Action::EquipItem {
                item: "SynthLoot".into(),
            },
            Action::UseItem {
                actor: Some("player".into()),
                item: "SynthLoot".into(),
                read: fnv_game::runner::UseItemRead::Book(true),
                label: None,
                stopwatch: false,
            },
            Action::WaitMenu {
                menu: 1001,
                max_frames: 60,
                label: String::new(),
                stopwatch: false,
            },
        ] {
            let slice = [refused_action];
            assert_eq!(
                unanticipated_arrest_choice(true, g, &live_world, Some(&overlay), &slice),
                None
            );
        }

        let resolved_overlay = make_overlay(25, true);
        assert_eq!(
            unanticipated_arrest_choice(
                true,
                g,
                &live_world,
                Some(&resolved_overlay),
                &move_chain,
            ),
            None
        );
        assert_eq!(
            unanticipated_arrest_choice(true, g, &live_world, None, &move_chain),
            None
        );

        g.menu = Some(1008);
        assert_eq!(
            unanticipated_arrest_choice(true, g, &live_world, Some(&overlay), &move_chain),
            None
        );
        g.menu = None;

        g.extra.entry(FormId::PLAYER_REF).or_default().dead = true;
        assert_eq!(
            unanticipated_arrest_choice(true, g, &live_world, Some(&overlay), &move_chain),
            None
        );
    }

    #[test]
    fn t11_11b_unrelated_dialogue_blocks_approach_and_preserves_target_and_held() {
        let mut script_tes4 = ScriptState::over_plugins(&[synthetic_plugin(true)]);
        let g = &mut script_tes4.rt.as_mut().unwrap().game;
        let target = FormId(0x6101);
        let bystander = FormId(0x6102);
        let voice = FormId(0x6103);

        let talk = Action::Talk {
            actor: format!("0x{:08X}", target.0),
            topic: None,
            label: None,
        };
        let activate = activate_action(&format!("0x{:08X}", target.0));
        let end_talk = Action::EndTalk {};

        // No conversation -> false.
        assert!(!unrelated_dialogue_blocks_approach(true, &talk, g, target));

        // Bystander force-greet blocks both Talk and PlayerActivate on Oblivion.
        g.dialogue = Some(Conversation {
            actor: bystander,
            through: None,
            line: None,
            choices: Vec::new(),
            topic_list: false,
            lines: 1,
            then: None,
            ending: false,
        });
        assert!(unrelated_dialogue_blocks_approach(true, &talk, g, target));
        assert!(unrelated_dialogue_blocks_approach(
            true, &activate, g, target
        ));
        assert!(!unrelated_dialogue_blocks_approach(
            false, &talk, g, target
        ));
        assert!(!unrelated_dialogue_blocks_approach(
            true, &end_talk, g, target
        ));

        // Held by an open menu -> false.
        g.menu = Some(1008);
        assert!(!unrelated_dialogue_blocks_approach(true, &talk, g, target));
        g.menu = None;

        // Conversation with intended target -> false.
        g.dialogue.as_mut().unwrap().actor = target;
        assert!(!unrelated_dialogue_blocks_approach(true, &talk, g, target));

        // Talking activator whose `through` matches target -> false; different `through` -> true.
        g.dialogue.as_mut().unwrap().actor = voice;
        g.dialogue.as_mut().unwrap().through = Some(target);
        assert!(!unrelated_dialogue_blocks_approach(true, &talk, g, target));
        g.dialogue.as_mut().unwrap().through = Some(bystander);
        assert!(unrelated_dialogue_blocks_approach(true, &talk, g, target));

        // Non-Oblivion (FNV) -> false even when flag is true.
        let mut script_fnv = ScriptState::over_plugins(&[synthetic_plugin(false)]);
        let fg = &mut script_fnv.rt.as_mut().unwrap().game;
        fg.dialogue = g.dialogue.clone();
        assert!(!unrelated_dialogue_blocks_approach(
            true, &talk, fg, target
        ));
    }

    #[test]
    fn t11_11b_forced_choice_end_talk_advances_sole_choice_and_guided_convergence_with_controls() {
        // Run under two distinct FormID bases and localized names to prove zero ID/name coupling.
        for (base, lang) in [(0x0000_6000u32, "En"), (0x0000_7400u32, "Fr")] {
            let quest_id = base + 1;
            let speaker_base = base + 2;
            let speaker_ref = base + 3;
            let other_ref = base + 4;
            let cell_id = base + 5;

            // Case A topics/infos: sole forced-choice chain Step1 -> Step2 -> Step3 (Goodbye + benign script).
            let dial_s1 = base + 0x10;
            let info_s1 = base + 0x11;
            let dial_s2 = base + 0x12;
            let info_s2 = base + 0x13;
            let dial_s3 = base + 0x14;
            let info_s3 = base + 0x15;

            // Case B topics/infos: 2-choice screen where BranchUnlock adds WantedTopic and chains to FollowSole.
            let dial_unlock = base + 0x20;
            let info_unlock = base + 0x21;
            let dial_dead_end = base + 0x22;
            let info_dead_end = base + 0x23;
            let dial_follow_sole = base + 0x24;
            let info_follow_sole = base + 0x25;
            let dial_wanted = base + 0x26;
            let info_wanted = base + 0x27;

            // Case C topics/infos: 2-choice screen where ShortBranch reaches DeepWanted in 2 hops
            // (NAME -> HubTopic -> TCLT DeepWanted) vs LongBranch in 3 hops (TCLT -> ShortBranch).
            let dial_long = base + 0x30;
            let info_long = base + 0x31;
            let dial_short = base + 0x32;
            let info_short = base + 0x33;
            let dial_hub = base + 0x34;
            let info_hub = base + 0x35;
            let dial_deep = base + 0x36;
            let info_deep = base + 0x37;

            // Negative-control hostile / lethal script choices + plain goodbye.
            let dial_hostile = base + 0x40;
            let info_hostile = base + 0x41;
            let dial_lethal = base + 0x42;
            let info_lethal = base + 0x43;
            let dial_plain_bye = base + 0x44;
            let info_plain_bye = base + 0x45;

            let build_plugins = |tes4: bool, strip_unlock_override: bool| -> Vec<Plugin> {
                let mut bytes = header_with_masters(tes4, &[]);
                bytes.extend(grup_top(
                    b"NPC_",
                    &[
                        rec(
                            b"NPC_",
                            FormId::PLAYER_BASE.0,
                            &sub(b"EDID", format!("Hero{lang}\0").as_bytes()),
                            tes4,
                        ),
                        rec(
                            b"NPC_",
                            speaker_base,
                            &sub(b"EDID", format!("Speaker{lang}\0").as_bytes()),
                            tes4,
                        ),
                    ]
                    .concat(),
                    tes4,
                ));
                bytes.extend(grup_top(
                    b"QUST",
                    &rec(
                        b"QUST",
                        quest_id,
                        &[
                            sub(b"EDID", format!("SynthQ{lang}\0").as_bytes()),
                            sub(b"DATA", &[1u8, 50u8]),
                        ]
                        .concat(),
                        tes4,
                    ),
                    tes4,
                ));
                let placed_actors = [
                    rec(
                        b"ACHR",
                        speaker_ref,
                        &[
                            sub(b"EDID", format!("SpeakerRef{lang}\0").as_bytes()),
                            sub(b"NAME", &speaker_base.to_le_bytes()),
                            sub(b"DATA", &[0u8; 24]),
                        ]
                        .concat(),
                        tes4,
                    ),
                    rec(
                        b"ACHR",
                        other_ref,
                        &[
                            sub(b"EDID", format!("OtherRef{lang}\0").as_bytes()),
                            sub(b"NAME", &speaker_base.to_le_bytes()),
                            sub(b"DATA", &[0u8; 24]),
                        ]
                        .concat(),
                        tes4,
                    ),
                ]
                .concat();
                let cell_body = [
                    rec(
                        b"CELL",
                        cell_id,
                        &sub(b"EDID", format!("Hall{lang}\0").as_bytes()),
                        tes4,
                    ),
                    grup_typed(
                        &cell_id.to_le_bytes(),
                        6,
                        &grup_typed(&cell_id.to_le_bytes(), 8, &placed_actors, tes4),
                        tes4,
                    ),
                ]
                .concat();
                bytes.extend(grup_top(
                    b"CELL",
                    &grup_typed(
                        &0i32.to_le_bytes(),
                        2,
                        &grup_typed(&0i32.to_le_bytes(), 3, &cell_body, tes4),
                        tes4,
                    ),
                    tes4,
                ));

                // Benign non-empty script opcode `0x1017` (StopCombat) makes `choice_only_leaves == false`.
                const OP_STOP_COMBAT: u16 = 0x1017;
                let dials = [
                    synth_dial_with_infos(
                        tes4,
                        dial_s1,
                        &format!("Step1{lang}"),
                        &format!("First {lang}"),
                        quest_id,
                        &synth_info_rec(tes4, info_s1, quest_id, false, &[dial_s2], &[], None),
                    ),
                    synth_dial_with_infos(
                        tes4,
                        dial_s2,
                        &format!("Step2{lang}"),
                        &format!("Second {lang}"),
                        quest_id,
                        &synth_info_rec(tes4, info_s2, quest_id, false, &[dial_s3], &[], None),
                    ),
                    synth_dial_with_infos(
                        tes4,
                        dial_s3,
                        &format!("Step3{lang}"),
                        &format!("Final {lang}"),
                        quest_id,
                        &synth_info_rec(
                            tes4,
                            info_s3,
                            quest_id,
                            true,
                            &[],
                            &[],
                            Some(OP_STOP_COMBAT),
                        ),
                    ),
                    synth_dial_with_infos(
                        tes4,
                        dial_unlock,
                        &format!("Unlock{lang}"),
                        &format!("Inquire {lang}"),
                        quest_id,
                        &synth_info_rec(
                            tes4,
                            info_unlock,
                            quest_id,
                            false,
                            &[dial_follow_sole],
                            &[dial_wanted],
                            None,
                        ),
                    ),
                    synth_dial_with_infos(
                        tes4,
                        dial_dead_end,
                        &format!("DeadEnd{lang}"),
                        &format!("Dismiss {lang}"),
                        quest_id,
                        &synth_info_rec(tes4, info_dead_end, quest_id, false, &[], &[], None),
                    ),
                    synth_dial_with_infos(
                        tes4,
                        dial_follow_sole,
                        &format!("FollowSole{lang}"),
                        &format!("Continue {lang}"),
                        quest_id,
                        &synth_info_rec(tes4, info_follow_sole, quest_id, false, &[], &[], None),
                    ),
                    synth_dial_with_infos(
                        tes4,
                        dial_wanted,
                        &format!("Wanted{lang}"),
                        &format!("Subject {lang}"),
                        quest_id,
                        &synth_info_rec(tes4, info_wanted, quest_id, false, &[], &[], None),
                    ),
                    synth_dial_with_infos(
                        tes4,
                        dial_long,
                        &format!("Long{lang}"),
                        &format!("Detour {lang}"),
                        quest_id,
                        &synth_info_rec(tes4, info_long, quest_id, false, &[dial_short], &[], None),
                    ),
                    synth_dial_with_infos(
                        tes4,
                        dial_short,
                        &format!("Short{lang}"),
                        &format!("Direct {lang}"),
                        quest_id,
                        &synth_info_rec(tes4, info_short, quest_id, false, &[], &[dial_hub], None),
                    ),
                    synth_dial_with_infos(
                        tes4,
                        dial_hub,
                        &format!("Hub{lang}"),
                        &format!("Hub {lang}"),
                        quest_id,
                        &synth_info_rec(tes4, info_hub, quest_id, false, &[dial_deep], &[], None),
                    ),
                    synth_dial_with_infos(
                        tes4,
                        dial_deep,
                        &format!("Deep{lang}"),
                        &format!("Target {lang}"),
                        quest_id,
                        &synth_info_rec(tes4, info_deep, quest_id, false, &[], &[], None),
                    ),
                    synth_dial_with_infos(
                        tes4,
                        dial_hostile,
                        &format!("Hostile{lang}"),
                        &format!("Provoke {lang}"),
                        quest_id,
                        &synth_info_rec(
                            tes4,
                            info_hostile,
                            quest_id,
                            false,
                            &[],
                            &[dial_wanted],
                            Some(OP_START_COMBAT),
                        ),
                    ),
                    synth_dial_with_infos(
                        tes4,
                        dial_lethal,
                        &format!("Lethal{lang}"),
                        &format!("Strike {lang}"),
                        quest_id,
                        &synth_info_rec(
                            tes4,
                            info_lethal,
                            quest_id,
                            false,
                            &[],
                            &[],
                            Some(OP_KILL_ACTOR),
                        ),
                    ),
                    synth_dial_with_infos(
                        tes4,
                        dial_plain_bye,
                        &format!("PlainBye{lang}"),
                        &format!("Farewell {lang}"),
                        quest_id,
                        &synth_info_rec(tes4, info_plain_bye, quest_id, true, &[], &[], None),
                    ),
                ]
                .concat();
                bytes.extend(grup_top(b"DIAL", &dials, tes4));
                let mut plugins = vec![Plugin::parse(&bytes, "SynthDial.esm".into()).unwrap()];
                if strip_unlock_override {
                    let mut patch = header_with_masters(tes4, &["SynthDial.esm"]);
                    let patched_dial = synth_dial_with_infos(
                        tes4,
                        dial_unlock,
                        &format!("Unlock{lang}"),
                        &format!("Inquire {lang}"),
                        quest_id,
                        &synth_info_rec(tes4, info_unlock, quest_id, false, &[], &[], None),
                    );
                    patch.extend(grup_top(b"DIAL", &patched_dial, tes4));
                    plugins.push(Plugin::parse(&patch, "SynthDialOverride.esp".into()).unwrap());
                }
                plugins
            };

            let mk_choice = |topic: u32, info: u32, goodbye: bool| Choice {
                topic: FormId(topic),
                info: FormId(info),
                chars: 12,
                prompt: false,
                goodbye,
                darkened: false,
                challenge: None,
                dumb: false,
            };
            let mk_conv = |choices: Vec<Choice>| Conversation {
                actor: FormId(speaker_ref),
                through: None,
                line: None,
                choices,
                topic_list: false,
                lines: 1,
                then: None,
                ending: false,
            };

            let speaker_hex = format!("0x{speaker_ref:08X}");
            let other_hex = format!("0x{other_ref:08X}");
            let wanted_hex = format!("0x{dial_wanted:08X}");
            let deep_hex = format!("0x{dial_deep:08X}");
            let next_attack = [Action::Attack {
                target: speaker_hex.clone(),
            }];

            let plugins = build_plugins(true, false);
            let mut script = ScriptState::over_plugins(&plugins);
            let g = &mut script.rt.as_mut().unwrap().game;
            g.new_game();
            let mut state = AssistedInteractState::default();

            // --- Case A: Sole forced-choice linear chain ending in scripted Goodbye ---
            g.dialogue = Some(mk_conv(vec![mk_choice(dial_s1, info_s1, false)]));
            assert!(nvf_play::dialogue::end_talk(g).is_err());
            assert_eq!(
                state.apply_forced_choice_end_talk(true, g, &next_attack),
                Ok(ForcedEndTalkAction::PickChoice {
                    source_index: 0,
                    topic: FormId(dial_s1),
                    info: FormId(info_s1),
                })
            );
            while g.skip_response() {}
            // Next forced screen offers sole choice Step2.
            assert_eq!(
                state.apply_forced_choice_end_talk(true, g, &next_attack),
                Ok(ForcedEndTalkAction::PickChoice {
                    source_index: 0,
                    topic: FormId(dial_s2),
                    info: FormId(info_s2),
                })
            );
            while g.skip_response() {}
            // Step3 has Goodbye + non-empty benign script so authentic `end_talk` still refuses.
            assert!(nvf_play::dialogue::end_talk(g).is_err());
            assert_eq!(
                state.apply_forced_choice_end_talk(true, g, &next_attack),
                Ok(ForcedEndTalkAction::PickChoice {
                    source_index: 0,
                    topic: FormId(dial_s3),
                    info: FormId(info_s3),
                })
            );
            while g.skip_response() {}
            assert!(g.dialogue.is_none());
            state.on_step_advanced(None);

            // --- Case B: Multi-choice 1-hop AddTopic + sole follow-up -> topic_list -> end_talk ---
            let tail_wanted = [
                Action::WaitFrames { frames: 2 },
                Action::Talk {
                    actor: speaker_hex.clone(),
                    topic: Some(wanted_hex.clone()),
                    label: None,
                },
            ];
            g.dialogue = Some(mk_conv(vec![
                mk_choice(dial_dead_end, info_dead_end, false),
                mk_choice(dial_unlock, info_unlock, false),
            ]));
            assert_eq!(
                state.apply_forced_choice_end_talk(true, g, &tail_wanted),
                Ok(ForcedEndTalkAction::PickChoice {
                    source_index: 1,
                    topic: FormId(dial_unlock),
                    info: FormId(info_unlock),
                })
            );
            while g.skip_response() {}
            // Sole continuation FollowSole advances into topic_list.
            assert_eq!(
                state.apply_forced_choice_end_talk(true, g, &tail_wanted),
                Ok(ForcedEndTalkAction::PickChoice {
                    source_index: 0,
                    topic: FormId(dial_follow_sole),
                    info: FormId(info_follow_sole),
                })
            );
            while g.skip_response() {}
            assert!(g.dialogue.as_ref().is_some_and(|c| c.topic_list));
            assert_eq!(
                state.plan_forced_choice_end_talk(true, g, &tail_wanted),
                ForcedEndTalkAction::Refuse
            );
            assert_eq!(nvf_play::dialogue::end_talk(g), Ok(true));
            assert!(g.dialogue.is_none());
            state.on_step_advanced(None);

            // --- Case C: Multi-choice 2-hop (AddTopic -> HubTopic -> TCLT DeepWanted) beats 3-hop ---
            let tail_deep = [Action::Talk {
                actor: speaker_hex.clone(),
                topic: Some(deep_hex.clone()),
                label: None,
            }];
            g.dialogue = Some(mk_conv(vec![
                mk_choice(dial_long, info_long, false),
                mk_choice(dial_short, info_short, false),
            ]));
            assert_eq!(
                state.apply_forced_choice_end_talk(true, g, &tail_deep),
                Ok(ForcedEndTalkAction::PickChoice {
                    source_index: 1,
                    topic: FormId(dial_short),
                    info: FormId(info_short),
                })
            );
            while g.skip_response() {}
            assert!(g.dialogue.as_ref().is_some_and(|c| c.topic_list));
            assert_eq!(nvf_play::dialogue::end_talk(g), Ok(true));
            state.on_step_advanced(None);

            // --- Case D: Direct T03 3C yield when wanted topic is already offered ---
            g.dialogue = Some(mk_conv(vec![
                mk_choice(dial_dead_end, info_dead_end, false),
                mk_choice(dial_wanted, info_wanted, false),
            ]));
            let ev_before = g.events.len();
            assert_eq!(
                state.apply_forced_choice_end_talk(true, g, &tail_wanted),
                Ok(ForcedEndTalkAction::YieldToNextTalk)
            );
            assert_eq!(g.events.len(), ev_before);

            // --- Case E: Negative controls (ALL MUST refuse without choosing) ---
            // 1. Unguided multi-choice (empty tail or Attack or different speaker or unreachable topic).
            g.dialogue = Some(mk_conv(vec![
                mk_choice(dial_dead_end, info_dead_end, false),
                mk_choice(dial_unlock, info_unlock, false),
            ]));
            assert_eq!(
                state.plan_forced_choice_end_talk(true, g, &[]),
                ForcedEndTalkAction::Refuse
            );
            assert_eq!(
                state.plan_forced_choice_end_talk(true, g, &next_attack),
                ForcedEndTalkAction::Refuse
            );
            let tail_other_actor = [Action::Talk {
                actor: other_hex.clone(),
                topic: Some(wanted_hex.clone()),
                label: None,
            }];
            assert_eq!(
                state.plan_forced_choice_end_talk(true, g, &tail_other_actor),
                ForcedEndTalkAction::Refuse
            );
            let tail_absent = [Action::Talk {
                actor: speaker_hex.clone(),
                topic: Some(format!("0x{:08X}", base + 0x99)),
                label: None,
            }];
            assert_eq!(
                state.plan_forced_choice_end_talk(true, g, &tail_absent),
                ForcedEndTalkAction::Refuse
            );

            // 2. Hostile (StartCombat) and lethal (KillActor) scripts refused on BOTH sole and multi-choice screens.
            assert!(choice_runs_hostile_or_lethal_script(g, FormId(info_hostile)));
            assert!(choice_runs_hostile_or_lethal_script(g, FormId(info_lethal)));
            assert!(!choice_runs_hostile_or_lethal_script(g, FormId(info_s3)));
            g.dialogue = Some(mk_conv(vec![mk_choice(dial_hostile, info_hostile, false)]));
            assert_eq!(
                state.plan_forced_choice_end_talk(true, g, &[]),
                ForcedEndTalkAction::Refuse
            );
            g.dialogue = Some(mk_conv(vec![mk_choice(dial_lethal, info_lethal, false)]));
            assert_eq!(
                state.plan_forced_choice_end_talk(true, g, &[]),
                ForcedEndTalkAction::Refuse
            );
            g.dialogue = Some(mk_conv(vec![
                mk_choice(dial_dead_end, info_dead_end, false),
                mk_choice(dial_hostile, info_hostile, false),
            ]));
            assert_eq!(
                state.plan_forced_choice_end_talk(true, g, &tail_wanted),
                ForcedEndTalkAction::Refuse
            );

            // 3. Plain goodbye (`choice_only_leaves == true`) falls through to authentic `end_talk`.
            g.dialogue = Some(mk_conv(vec![mk_choice(dial_plain_bye, info_plain_bye, true)]));
            assert_eq!(
                state.plan_forced_choice_end_talk(true, g, &[]),
                ForcedEndTalkAction::Refuse
            );

            // 4. Cycle guard & pick-cap guard refuse repeats and excess depth; `on_step_advanced` resets.
            g.dialogue = Some(mk_conv(vec![mk_choice(dial_s1, info_s1, false)]));
            state.forced_exit_picks.push(FormId(info_s1));
            assert_eq!(
                state.plan_forced_choice_end_talk(true, g, &[]),
                ForcedEndTalkAction::Refuse
            );
            state.forced_exit_picks = (0..MAX_FORCED_EXIT_PICKS)
                .map(|i| FormId(0x9000 + i as u32))
                .collect();
            assert_eq!(
                state.plan_forced_choice_end_talk(true, g, &[]),
                ForcedEndTalkAction::Refuse
            );
            state.on_step_advanced(None);
            assert_eq!(
                state.plan_forced_choice_end_talk(true, g, &[]),
                ForcedEndTalkAction::PickChoice {
                    source_index: 0,
                    topic: FormId(dial_s1),
                    info: FormId(info_s1),
                }
            );

            // 5. Strict/legacy mode and non-Oblivion (FNV) refuse.
            assert_eq!(
                state.plan_forced_choice_end_talk(false, g, &[]),
                ForcedEndTalkAction::Refuse
            );
            let fnv_plugins = build_plugins(false, false);
            let mut fnv_script = ScriptState::over_plugins(&fnv_plugins);
            let fg = &mut fnv_script.rt.as_mut().unwrap().game;
            fg.dialogue = Some(mk_conv(vec![mk_choice(dial_s1, info_s1, false)]));
            assert_eq!(
                state.plan_forced_choice_end_talk(true, fg, &[]),
                ForcedEndTalkAction::Refuse
            );

            // 6. Winning plugin override removing `add_topics` disables guided choice cleanly.
            let overridden = build_plugins(true, true);
            let mut ov_script = ScriptState::over_plugins(&overridden);
            let og = &mut ov_script.rt.as_mut().unwrap().game;
            og.new_game();
            og.dialogue = Some(mk_conv(vec![
                mk_choice(dial_dead_end, info_dead_end, false),
                mk_choice(dial_unlock, info_unlock, false),
            ]));
            assert_eq!(
                state.plan_forced_choice_end_talk(true, og, &tail_wanted),
                ForcedEndTalkAction::Refuse
            );
        }
    }

    #[test]
    fn t11_11b_bystander_dismissal_prefers_harmless_goodbye_over_substantive_branch_and_guards() {
        const OP_STOP_COMBAT: u16 = 0x1017;

        for (base, lang) in [(0x0000_8000u32, "En"), (0x0000_9200u32, "De")] {
            let quest_id = base + 1;
            let speaker_base = base + 2;
            let bystander_ref = base + 3;
            let target_ref = base + 4;
            let cell_id = base + 5;

            let dial_sub_a = base + 0x10;
            let info_sub_a = base + 0x11;
            let dial_sub_b = base + 0x12;
            let info_sub_b = base + 0x13;
            let dial_harmless_bye = base + 0x14;
            let info_harmless_bye = base + 0x15;
            let dial_scripted_bye = base + 0x16;
            let info_scripted_bye = base + 0x17;
            let dial_hostile_bye = base + 0x18;
            let info_hostile_bye = base + 0x19;
            let dial_sole_lead = base + 0x1A;
            let info_sole_lead = base + 0x1B;

            let build_plugin = |tes4: bool| -> Plugin {
                let mut bytes = header_with_masters(tes4, &[]);
                bytes.extend(grup_top(
                    b"NPC_",
                    &[
                        rec(
                            b"NPC_",
                            FormId::PLAYER_BASE.0,
                            &sub(b"EDID", format!("HeroB{lang}\0").as_bytes()),
                            tes4,
                        ),
                        rec(
                            b"NPC_",
                            speaker_base,
                            &sub(b"EDID", format!("Passerby{lang}\0").as_bytes()),
                            tes4,
                        ),
                    ]
                    .concat(),
                    tes4,
                ));
                bytes.extend(grup_top(
                    b"QUST",
                    &rec(
                        b"QUST",
                        quest_id,
                        &[
                            sub(b"EDID", format!("SynthBystanderQ{lang}\0").as_bytes()),
                            sub(b"DATA", &[1u8, 50u8]),
                        ]
                        .concat(),
                        tes4,
                    ),
                    tes4,
                ));
                let actors = [
                    rec(
                        b"ACHR",
                        bystander_ref,
                        &[
                            sub(b"EDID", format!("BystanderRef{lang}\0").as_bytes()),
                            sub(b"NAME", &speaker_base.to_le_bytes()),
                            sub(b"DATA", &[0u8; 24]),
                        ]
                        .concat(),
                        tes4,
                    ),
                    rec(
                        b"ACHR",
                        target_ref,
                        &[
                            sub(b"EDID", format!("TargetRef{lang}\0").as_bytes()),
                            sub(b"NAME", &speaker_base.to_le_bytes()),
                            sub(b"DATA", &[0u8; 24]),
                        ]
                        .concat(),
                        tes4,
                    ),
                ]
                .concat();
                let cell_body = [
                    rec(
                        b"CELL",
                        cell_id,
                        &sub(b"EDID", format!("Square{lang}\0").as_bytes()),
                        tes4,
                    ),
                    grup_typed(
                        &cell_id.to_le_bytes(),
                        6,
                        &grup_typed(&cell_id.to_le_bytes(), 8, &actors, tes4),
                        tes4,
                    ),
                ]
                .concat();
                bytes.extend(grup_top(
                    b"CELL",
                    &grup_typed(
                        &0i32.to_le_bytes(),
                        2,
                        &grup_typed(&0i32.to_le_bytes(), 3, &cell_body, tes4),
                        tes4,
                    ),
                    tes4,
                ));
                let dials = [
                    synth_dial_with_infos(
                        tes4,
                        dial_sub_a,
                        &format!("BranchAlpha{lang}"),
                        &format!("Accept {lang}"),
                        quest_id,
                        &synth_info_rec(
                            tes4,
                            info_sub_a,
                            quest_id,
                            false,
                            &[],
                            &[],
                            Some(OP_STOP_COMBAT),
                        ),
                    ),
                    synth_dial_with_infos(
                        tes4,
                        dial_sub_b,
                        &format!("BranchBeta{lang}"),
                        &format!("Decline {lang}"),
                        quest_id,
                        &synth_info_rec(
                            tes4,
                            info_sub_b,
                            quest_id,
                            false,
                            &[],
                            &[],
                            Some(OP_STOP_COMBAT),
                        ),
                    ),
                    synth_dial_with_infos(
                        tes4,
                        dial_harmless_bye,
                        &format!("ExitPlain{lang}"),
                        &format!("Leave {lang}"),
                        quest_id,
                        &synth_info_rec(tes4, info_harmless_bye, quest_id, true, &[], &[], None),
                    ),
                    synth_dial_with_infos(
                        tes4,
                        dial_scripted_bye,
                        &format!("ExitSafeScript{lang}"),
                        &format!("Depart {lang}"),
                        quest_id,
                        &synth_info_rec(
                            tes4,
                            info_scripted_bye,
                            quest_id,
                            true,
                            &[],
                            &[],
                            Some(OP_STOP_COMBAT),
                        ),
                    ),
                    synth_dial_with_infos(
                        tes4,
                        dial_hostile_bye,
                        &format!("ExitHostile{lang}"),
                        &format!("Fight {lang}"),
                        quest_id,
                        &synth_info_rec(
                            tes4,
                            info_hostile_bye,
                            quest_id,
                            true,
                            &[],
                            &[],
                            Some(OP_START_COMBAT),
                        ),
                    ),
                    synth_dial_with_infos(
                        tes4,
                        dial_sole_lead,
                        &format!("SoleCont{lang}"),
                        &format!("Acknowledge {lang}"),
                        quest_id,
                        &synth_info_rec(
                            tes4,
                            info_sole_lead,
                            quest_id,
                            false,
                            &[dial_harmless_bye],
                            &[],
                            None,
                        ),
                    ),
                ]
                .concat();
                bytes.extend(grup_top(b"DIAL", &dials, tes4));
                Plugin::parse(&bytes, "SynthBystander.esm".into()).unwrap()
            };

            let mk_choice = |topic: u32, info: u32, goodbye: bool| Choice {
                topic: FormId(topic),
                info: FormId(info),
                chars: 12,
                prompt: false,
                goodbye,
                darkened: false,
                challenge: None,
                dumb: false,
            };
            let mk_conv = |actor: u32, choices: Vec<Choice>, topic_list: bool| Conversation {
                actor: FormId(actor),
                through: None,
                line: None,
                choices,
                topic_list,
                lines: 1,
                then: None,
                ending: false,
            };

            let talk_target = Action::Talk {
                actor: format!("0x{target_ref:08X}"),
                topic: None,
                label: None,
            };
            let activate_target = activate_action(&format!("0x{target_ref:08X}"));

            let mut script = ScriptState::over_plugins(&[build_plugin(true)]);
            let g = &mut script.rt.as_mut().unwrap().game;
            g.new_game();
            let mut state = AssistedInteractState::default();

            // 1. Substantive branch at index 0 + harmless `choice_only_leaves` goodbye at index 1:
            //    MUST take index 1 via `end_talk` and NEVER execute index 0.
            g.dialogue = Some(mk_conv(
                bystander_ref,
                vec![
                    mk_choice(dial_sub_a, info_sub_a, false),
                    mk_choice(dial_harmless_bye, info_harmless_bye, true),
                ],
                false,
            ));
            let ev_before = g.events.len();
            assert_eq!(
                state.apply_bystander_dismissal(true, &talk_target, g, FormId(target_ref)),
                Ok(BystanderDismissAction::EndTalk)
            );
            assert!(g.events[ev_before..].iter().any(|e| matches!(
                e.kind,
                fnv_game::trace::EventKind::ChoiceMade { index: 1, info, .. }
                    if info == FormId(info_harmless_bye)
            )));
            assert!(!g.events[ev_before..].iter().any(|e| matches!(
                e.kind,
                fnv_game::trace::EventKind::ChoiceMade { info, .. }
                    if info == FormId(info_sub_a)
            )));
            // While speaking the goodbye line, planner returns AdvanceLine without touching choices.
            assert_eq!(
                state.plan_bystander_dismissal(true, &talk_target, g, FormId(target_ref)),
                BystanderDismissAction::AdvanceLine
            );
            while g.skip_response() {}
            assert!(g.dialogue.is_none());

            // 2. Topic list (`c.topic_list == true`): closes directly via `EndTalk` without choosing.
            g.dialogue = Some(mk_conv(
                bystander_ref,
                vec![mk_choice(dial_sub_a, info_sub_a, false)],
                true,
            ));
            let ev_before = g.events.len();
            assert_eq!(
                state.apply_bystander_dismissal(true, &activate_target, g, FormId(target_ref)),
                Ok(BystanderDismissAction::EndTalk)
            );
            assert!(g.dialogue.is_none());
            assert!(!g.events[ev_before..]
                .iter()
                .any(|e| matches!(e.kind, fnv_game::trace::EventKind::ChoiceMade { .. })));

            // 3. Substantive index 0 + safe scripted `goodbye && choices.is_empty()` index 1:
            //    `end_talk` refuses (scripted goodbye is not `choice_only_leaves`), so dismissal
            //    picks safe index 1 and NEVER executes index 0.
            g.dialogue = Some(mk_conv(
                bystander_ref,
                vec![
                    mk_choice(dial_sub_a, info_sub_a, false),
                    mk_choice(dial_scripted_bye, info_scripted_bye, true),
                ],
                false,
            ));
            assert!(nvf_play::dialogue::end_talk(g).is_err());
            let ev_before = g.events.len();
            assert_eq!(
                state.apply_bystander_dismissal(true, &talk_target, g, FormId(target_ref)),
                Ok(BystanderDismissAction::PickChoice {
                    source_index: 1,
                    topic: FormId(dial_scripted_bye),
                    info: FormId(info_scripted_bye),
                })
            );
            assert!(!g.events[ev_before..].iter().any(|e| matches!(
                e.kind,
                fnv_game::trace::EventKind::ChoiceMade { info, .. }
                    if info == FormId(info_sub_a)
            )));
            while g.skip_response() {}
            assert!(g.dialogue.is_none());
            state.on_step_advanced(None);

            // 4. Substantive index 0 + HOSTILE goodbye index 1 -> REFUSE (executes neither).
            g.dialogue = Some(mk_conv(
                bystander_ref,
                vec![
                    mk_choice(dial_sub_a, info_sub_a, false),
                    mk_choice(dial_hostile_bye, info_hostile_bye, true),
                ],
                false,
            ));
            assert_eq!(
                state.plan_bystander_dismissal(true, &talk_target, g, FormId(target_ref)),
                BystanderDismissAction::Refuse
            );

            // 5. Unguided substantive multi-choice with NO goodbye -> REFUSE (never executes either).
            g.dialogue = Some(mk_conv(
                bystander_ref,
                vec![
                    mk_choice(dial_sub_a, info_sub_a, false),
                    mk_choice(dial_sub_b, info_sub_b, false),
                ],
                false,
            ));
            let ev_before = g.events.len();
            assert_eq!(
                state.apply_bystander_dismissal(true, &talk_target, g, FormId(target_ref)),
                Ok(BystanderDismissAction::Refuse)
            );
            assert_eq!(g.events.len(), ev_before);

            // 6. Non-branching sole forced continuation -> advances to harmless goodbye and exits.
            g.dialogue = Some(mk_conv(
                bystander_ref,
                vec![mk_choice(dial_sole_lead, info_sole_lead, false)],
                false,
            ));
            assert_eq!(
                state.apply_bystander_dismissal(true, &talk_target, g, FormId(target_ref)),
                Ok(BystanderDismissAction::PickChoice {
                    source_index: 0,
                    topic: FormId(dial_sole_lead),
                    info: FormId(info_sole_lead),
                })
            );
            while g.skip_response() {}
            assert_eq!(
                state.apply_bystander_dismissal(true, &talk_target, g, FormId(target_ref)),
                Ok(BystanderDismissAction::EndTalk)
            );
            while g.skip_response() {}
            assert!(g.dialogue.is_none());

            // Cycle & pick-cap guards refuse repeated INFOs; `on_step_advanced` resets.
            g.dialogue = Some(mk_conv(
                bystander_ref,
                vec![mk_choice(dial_sole_lead, info_sole_lead, false)],
                false,
            ));
            assert_eq!(
                state.plan_bystander_dismissal(true, &talk_target, g, FormId(target_ref)),
                BystanderDismissAction::Refuse
            );
            state.on_step_advanced(None);
            assert_eq!(
                state.plan_bystander_dismissal(true, &talk_target, g, FormId(target_ref)),
                BystanderDismissAction::PickChoice {
                    source_index: 0,
                    topic: FormId(dial_sole_lead),
                    info: FormId(info_sole_lead),
                }
            );

            // 7. Strict/legacy mode, intended target, held menu, non-approach step, and FNV refuse.
            assert_eq!(
                state.plan_bystander_dismissal(false, &talk_target, g, FormId(target_ref)),
                BystanderDismissAction::Refuse
            );
            g.dialogue = Some(mk_conv(
                target_ref,
                vec![mk_choice(dial_harmless_bye, info_harmless_bye, true)],
                false,
            ));
            assert_eq!(
                state.plan_bystander_dismissal(true, &talk_target, g, FormId(target_ref)),
                BystanderDismissAction::Refuse
            );
            g.dialogue = Some(mk_conv(
                bystander_ref,
                vec![mk_choice(dial_harmless_bye, info_harmless_bye, true)],
                false,
            ));
            g.menu = Some(1008);
            assert_eq!(
                state.plan_bystander_dismissal(true, &talk_target, g, FormId(target_ref)),
                BystanderDismissAction::Refuse
            );
            g.menu = None;
            assert_eq!(
                state.plan_bystander_dismissal(true, &Action::EndTalk {}, g, FormId(target_ref)),
                BystanderDismissAction::Refuse
            );

            let mut fnv_script = ScriptState::over_plugins(&[build_plugin(false)]);
            let fg = &mut fnv_script.rt.as_mut().unwrap().game;
            fg.dialogue = Some(mk_conv(
                bystander_ref,
                vec![mk_choice(dial_harmless_bye, info_harmless_bye, true)],
                false,
            ));
            assert_eq!(
                state.plan_bystander_dismissal(true, &talk_target, fg, FormId(target_ref)),
                BystanderDismissAction::Refuse
            );
        }
    }

    #[test]
    fn t11_11b_script_safety_filter_fails_closed_on_missing_info_and_extended_ir() {
        use fnv_script::ir::{Arm, Call, XAssign, XForEach};

        const OP_STOP_COMBAT: u16 = 0x1017;
        let quest_id = 0x0000_A001u32;
        let speaker_ref = 0x0000_A002u32;
        let target_ref = 0x0000_A003u32;
        let dial_eval_combat = 0x0000_A010u32;
        let info_eval_combat = 0x0000_A011u32;
        let dial_let_killall = 0x0000_A012u32;
        let info_let_killall = 0x0000_A013u32;
        let dial_if_xkill = 0x0000_A014u32;
        let info_if_xkill = 0x0000_A015u32;
        let dial_lambda_hostile = 0x0000_A016u32;
        let info_lambda_hostile = 0x0000_A017u32;
        let dial_raw_unparsed = 0x0000_A018u32;
        let info_raw_unparsed = 0x0000_A019u32;
        let dial_benign_xcall = 0x0000_A01Au32;
        let info_benign_xcall = 0x0000_A01Bu32;
        let missing_topic = 0x0000_A0F0u32;
        let missing_info = 0x0000_A0F1u32;

        let mut bytes = header_with_masters(true, &[]);
        bytes.extend(grup_top(
            b"NPC_",
            &rec(
                b"NPC_",
                FormId::PLAYER_BASE.0,
                &sub(b"EDID", b"SynthHeroIR\0"),
                true,
            ),
            true,
        ));
        bytes.extend(grup_top(
            b"QUST",
            &rec(
                b"QUST",
                quest_id,
                &[sub(b"EDID", b"SynthIRQ\0"), sub(b"DATA", &[1u8, 50u8])].concat(),
                true,
            ),
            true,
        ));
        let dials = [
            (dial_eval_combat, info_eval_combat, "EvalCombat"),
            (dial_let_killall, info_let_killall, "LetKillAll"),
            (dial_if_xkill, info_if_xkill, "IfXKill"),
            (dial_lambda_hostile, info_lambda_hostile, "LambdaHostile"),
            (dial_raw_unparsed, info_raw_unparsed, "RawUnparsed"),
            (dial_benign_xcall, info_benign_xcall, "BenignXCall"),
        ]
        .into_iter()
        .flat_map(|(d, i, edid)| {
            synth_dial_with_infos(
                true,
                d,
                edid,
                edid,
                quest_id,
                &synth_info_rec(true, i, quest_id, true, &[], &[], Some(OP_STOP_COMBAT)),
            )
        })
        .collect::<Vec<_>>();
        bytes.extend(grup_top(b"DIAL", &dials, true));
        let plugin = Plugin::parse(&bytes, "SynthExtendedIR.esm".into()).unwrap();

        let mut script = ScriptState::over_plugins_with(&[plugin], |data| {
            let set_prog = |data: &mut fnv_game::GameData, info_id: u32, top: Vec<Stmt>, raw: usize| {
                let u = data.infos[&FormId(info_id)].begin.unwrap();
                data.units[u].program.top = top;
                data.units[u].raw = raw;
            };
            // Extended `Eval` statement calling StartCombat by opcode.
            set_prog(
                data,
                info_eval_combat,
                vec![Stmt::Eval {
                    expr: XExpr::Call {
                        call: XCall {
                            on: None,
                            func: FuncId::Opcode(OP_START_COMBAT),
                            args: Vec::new(),
                        },
                    },
                }],
                0,
            );
            // Extended `Let` assignment invoking unnumbered `KillAllActors` by name.
            set_prog(
                data,
                info_let_killall,
                vec![Stmt::Let {
                    expr: XExpr::Assign {
                        op: XAssign::Set,
                        target: Box::new(XExpr::Num {
                            value: 0.0,
                            text: "0".into(),
                        }),
                        value: Box::new(XExpr::Call {
                            call: XCall {
                                on: None,
                                func: FuncId::Name("KillAllActors".into()),
                                args: Vec::new(),
                            },
                        }),
                        classic: false,
                    },
                }],
                0,
            );
            // Ordinary `If` condition containing `Token::X` calling `KillActor`.
            set_prog(
                data,
                info_if_xkill,
                vec![Stmt::If {
                    arms: vec![Arm {
                        cond: Expr(vec![Token::X {
                            e: XExpr::Call {
                                call: XCall {
                                    on: None,
                                    func: FuncId::Opcode(OP_KILL_ACTOR),
                                    args: Vec::new(),
                                },
                            },
                        }]),
                        body: Vec::new(),
                    }],
                    otherwise: None,
                }],
                0,
            );
            // Extended `ForEach` carrying a Lambda whose body calls `StartCombat`.
            set_prog(
                data,
                info_lambda_hostile,
                vec![Stmt::ForEach {
                    head: XForEach {
                        var: XExpr::Num {
                            value: 0.0,
                            text: "0".into(),
                        },
                        source: XExpr::Lambda {
                            params: Vec::new(),
                            body: vec![Stmt::Call {
                                call: Call {
                                    on: None,
                                    opcode: OP_START_COMBAT,
                                    has_params: false,
                                    args: Vec::new(),
                                },
                            }],
                            value: None,
                            index: 0,
                        },
                    },
                    body: Vec::new(),
                }],
                0,
            );
            // Uninspectable / raw script (`raw > 0` and `Stmt::Raw`).
            set_prog(
                data,
                info_raw_unparsed,
                vec![Stmt::Raw {
                    opcode: 0x1234,
                    body: vec![0xAA],
                }],
                1,
            );
            // Benign extended `Eval` calling `StopCombat` by name (resolves via `FunctionTable`).
            set_prog(
                data,
                info_benign_xcall,
                vec![Stmt::Eval {
                    expr: XExpr::Call {
                        call: XCall {
                            on: None,
                            func: FuncId::Name("StopCombat".into()),
                            args: Vec::new(),
                        },
                    },
                }],
                0,
            );
        });
        let g = &mut script.rt.as_mut().unwrap().game;
        g.new_game();
        let state = AssistedInteractState::default();
        let talk_target = Action::Talk {
            actor: format!("0x{target_ref:08X}"),
            topic: None,
            label: None,
        };
        let mk_conv = |topic: u32, info: u32| Conversation {
            actor: FormId(speaker_ref),
            through: None,
            line: None,
            choices: vec![Choice {
                topic: FormId(topic),
                info: FormId(info),
                chars: 10,
                prompt: false,
                goodbye: true,
                darkened: false,
                challenge: None,
                dumb: false,
            }],
            topic_list: false,
            lines: 1,
            then: None,
            ending: false,
        };

        // 1. Missing INFO metadata MUST fail closed across BOTH EndTalk and bystander dismissal.
        assert!(choice_runs_hostile_or_lethal_script(g, FormId(missing_info)));
        g.dialogue = Some(mk_conv(missing_topic, missing_info));
        assert_eq!(
            state.plan_forced_choice_end_talk(true, g, &[]),
            ForcedEndTalkAction::Refuse
        );
        assert_eq!(
            state.plan_bystander_dismissal(true, &talk_target, g, FormId(target_ref)),
            BystanderDismissAction::Refuse
        );

        // 2. Every extended-IR hostile/lethal or raw/uninspectable INFO MUST fail closed.
        for (dial, info) in [
            (dial_eval_combat, info_eval_combat),
            (dial_let_killall, info_let_killall),
            (dial_if_xkill, info_if_xkill),
            (dial_lambda_hostile, info_lambda_hostile),
            (dial_raw_unparsed, info_raw_unparsed),
        ] {
            assert!(choice_runs_hostile_or_lethal_script(g, FormId(info)));
            g.dialogue = Some(mk_conv(dial, info));
            assert_eq!(
                state.plan_forced_choice_end_talk(true, g, &[]),
                ForcedEndTalkAction::Refuse
            );
            assert_eq!(
                state.plan_bystander_dismissal(true, &talk_target, g, FormId(target_ref)),
                BystanderDismissAction::Refuse
            );
        }

        // 3. Positive control: benign extended-IR `StopCombat` is verified safe and admitted.
        assert!(!choice_runs_hostile_or_lethal_script(
            g,
            FormId(info_benign_xcall)
        ));
        g.dialogue = Some(mk_conv(dial_benign_xcall, info_benign_xcall));
        assert_eq!(
            state.plan_forced_choice_end_talk(true, g, &[]),
            ForcedEndTalkAction::PickChoice {
                source_index: 0,
                topic: FormId(dial_benign_xcall),
                info: FormId(info_benign_xcall),
            }
        );
        assert_eq!(
            state.plan_bystander_dismissal(true, &talk_target, g, FormId(target_ref)),
            BystanderDismissAction::PickChoice {
                source_index: 0,
                topic: FormId(dial_benign_xcall),
                info: FormId(info_benign_xcall),
            }
        );
    }

    #[test]
    fn t11_11b_bystander_dismissal_refuses_hostile_recognized_goodbye_on_forced_and_topic_list() {
        const OP_STOP_COMBAT: u16 = 0x1017;
        let quest_id = 0x0000_B001u32;
        let speaker_base = 0x0000_B002u32;
        let bystander_ref = 0x0000_B003u32;
        let target_ref = 0x0000_B004u32;
        let cell_id = 0x0000_B005u32;
        let dial_goodbye = 0x0000_B010u32;
        let info_goodbye_combat = 0x0000_B011u32;
        let info_goodbye_kill = 0x0000_B012u32;
        let info_goodbye_safe = 0x0000_B013u32;
        let info_goodbye_plain = 0x0000_B014u32;
        let dial_substantive = 0x0000_B020u32;
        let info_substantive = 0x0000_B021u32;

        let mut bytes = header_with_masters(true, &[]);
        bytes.extend(grup_top(
            b"NPC_",
            &[
                rec(
                    b"NPC_",
                    FormId::PLAYER_BASE.0,
                    &sub(b"EDID", b"SynthHeroBye\0"),
                    true,
                ),
                rec(
                    b"NPC_",
                    speaker_base,
                    &sub(b"EDID", b"SynthPasserbyBye\0"),
                    true,
                ),
            ]
            .concat(),
            true,
        ));
        bytes.extend(grup_top(
            b"QUST",
            &rec(
                b"QUST",
                quest_id,
                &[sub(b"EDID", b"SynthByeQ\0"), sub(b"DATA", &[1u8, 50u8])].concat(),
                true,
            ),
            true,
        ));
        let actors = [
            rec(
                b"ACHR",
                bystander_ref,
                &[
                    sub(b"EDID", b"SynthBystanderByeRef\0"),
                    sub(b"NAME", &speaker_base.to_le_bytes()),
                    sub(b"DATA", &[0u8; 24]),
                ]
                .concat(),
                true,
            ),
            rec(
                b"ACHR",
                target_ref,
                &[
                    sub(b"EDID", b"SynthTargetByeRef\0"),
                    sub(b"NAME", &speaker_base.to_le_bytes()),
                    sub(b"DATA", &[0u8; 24]),
                ]
                .concat(),
                true,
            ),
        ]
        .concat();
        let cell_body = [
            rec(b"CELL", cell_id, &sub(b"EDID", b"SynthByeCell\0"), true),
            grup_typed(
                &cell_id.to_le_bytes(),
                6,
                &grup_typed(&cell_id.to_le_bytes(), 8, &actors, true),
                true,
            ),
        ]
        .concat();
        bytes.extend(grup_top(
            b"CELL",
            &grup_typed(
                &0i32.to_le_bytes(),
                2,
                &grup_typed(&0i32.to_le_bytes(), 3, &cell_body, true),
                true,
            ),
            true,
        ));

        let goodbye_infos = [
            synth_info_rec(
                true,
                info_goodbye_combat,
                quest_id,
                true,
                &[],
                &[],
                Some(OP_START_COMBAT),
            ),
            synth_info_rec(
                true,
                info_goodbye_kill,
                quest_id,
                true,
                &[],
                &[],
                Some(OP_KILL_ACTOR),
            ),
            synth_info_rec(
                true,
                info_goodbye_safe,
                quest_id,
                true,
                &[],
                &[],
                Some(OP_STOP_COMBAT),
            ),
            synth_info_rec(true, info_goodbye_plain, quest_id, true, &[], &[], None),
        ]
        .concat();
        let dials = [
            synth_dial_with_infos(
                true,
                dial_goodbye,
                "GOODBYE",
                "Farewell",
                quest_id,
                &goodbye_infos,
            ),
            synth_dial_with_infos(
                true,
                dial_substantive,
                "SynthSubstantive",
                "Substantive",
                quest_id,
                &synth_info_rec(
                    true,
                    info_substantive,
                    quest_id,
                    false,
                    &[],
                    &[],
                    Some(OP_STOP_COMBAT),
                ),
            ),
        ]
        .concat();
        bytes.extend(grup_top(b"DIAL", &dials, true));
        let plugin = Plugin::parse(&bytes, "SynthRecognizedGoodbye.esm".into()).unwrap();

        let mut script = ScriptState::over_plugins(&[plugin]);
        let g = &mut script.rt.as_mut().unwrap().game;
        g.new_game();
        assert_eq!(g.data.goodbye, Some(FormId(dial_goodbye)));

        let mut state = AssistedInteractState::default();
        let talk_target = Action::Talk {
            actor: format!("0x{target_ref:08X}"),
            topic: None,
            label: None,
        };
        let mk_choice = |topic: u32, info: u32, goodbye: bool| Choice {
            topic: FormId(topic),
            info: FormId(info),
            chars: 10,
            prompt: false,
            goodbye,
            darkened: false,
            challenge: None,
            dumb: false,
        };
        let mk_conv = |choices: Vec<Choice>, topic_list: bool| Conversation {
            actor: FormId(bystander_ref),
            through: None,
            line: None,
            choices,
            topic_list,
            lines: 1,
            then: None,
            ending: false,
        };

        // Confirm `Game::choice_only_leaves` returns `true` for recognized `GOODBYE`
        // EVEN WHEN carrying hostile/lethal non-empty scripts (`dialogue.rs:1966-1972`).
        let sub_choice = mk_choice(dial_substantive, info_substantive, false);
        let hostile_combat_choice = mk_choice(dial_goodbye, info_goodbye_combat, true);
        let hostile_kill_choice = mk_choice(dial_goodbye, info_goodbye_kill, true);
        let safe_scripted_choice = mk_choice(dial_goodbye, info_goodbye_safe, true);
        let plain_goodbye_choice = mk_choice(dial_goodbye, info_goodbye_plain, true);
        assert!(g.choice_only_leaves(&hostile_combat_choice));
        assert!(g.choice_only_leaves(&hostile_kill_choice));
        assert!(g.choice_only_leaves(&safe_scripted_choice));
        assert!(g.choice_only_leaves(&plain_goodbye_choice));

        // 1. Hostile (`StartCombat`) and lethal (`KillActor`) recognized `GOODBYE` MUST refuse
        //    on BOTH forced-choice (`topic_list = false`) AND `topic_list = true` screens,
        //    emitting zero `ChoiceMade` events and causing zero combat/death effects.
        for topic_list in [false, true] {
            for hostile_choice in [&hostile_combat_choice, &hostile_kill_choice] {
                g.dialogue = Some(mk_conv(
                    vec![sub_choice.clone(), hostile_choice.clone()],
                    topic_list,
                ));
                let ev_before = g.events.len();
                assert_eq!(
                    state.plan_bystander_dismissal(true, &talk_target, g, FormId(target_ref)),
                    BystanderDismissAction::Refuse
                );
                assert_eq!(
                    state.apply_bystander_dismissal(true, &talk_target, g, FormId(target_ref)),
                    Ok(BystanderDismissAction::Refuse)
                );
                assert!(g.dialogue.is_some());
                assert_eq!(g.events.len(), ev_before);
                assert_eq!(g.combat_target_of(FormId(bystander_ref)), None);
                assert!(!g.is_dead(FormId::PLAYER_REF));
                assert!(!g.is_dead(FormId(bystander_ref)));
            }
        }

        // 2. Positive controls: safe scripted and scriptless recognized `GOODBYE` exit cleanly
        //    on BOTH `!topic_list` and `topic_list` screens without executing index 0.
        for topic_list in [false, true] {
            for (safe_choice, expected_info) in [
                (&safe_scripted_choice, info_goodbye_safe),
                (&plain_goodbye_choice, info_goodbye_plain),
            ] {
                g.dialogue = Some(mk_conv(
                    vec![sub_choice.clone(), safe_choice.clone()],
                    topic_list,
                ));
                let ev_before = g.events.len();
                assert_eq!(
                    state.apply_bystander_dismissal(true, &talk_target, g, FormId(target_ref)),
                    Ok(BystanderDismissAction::EndTalk)
                );
                assert!(g.events[ev_before..].iter().any(|e| matches!(
                    e.kind,
                    fnv_game::trace::EventKind::ChoiceMade { index: 1, info, .. }
                        if info == FormId(expected_info)
                )));
                assert!(!g.events[ev_before..].iter().any(|e| matches!(
                    e.kind,
                    fnv_game::trace::EventKind::ChoiceMade { info, .. }
                        if info == FormId(info_substantive)
                )));
                while g.skip_response() {}
                assert!(g.dialogue.is_none());
            }
        }

        // 3. `topic_list = true` with NO `choice_only_leaves` row still exits via `LeaveTopicList`
        //    with zero `ChoiceMade` events.
        g.dialogue = Some(mk_conv(vec![sub_choice], true));
        let ev_before = g.events.len();
        assert_eq!(
            state.apply_bystander_dismissal(true, &talk_target, g, FormId(target_ref)),
            Ok(BystanderDismissAction::EndTalk)
        );
        assert!(g.dialogue.is_none());
        assert!(!g.events[ev_before..]
            .iter()
            .any(|e| matches!(e.kind, fnv_game::trace::EventKind::ChoiceMade { .. })));
    }
}
