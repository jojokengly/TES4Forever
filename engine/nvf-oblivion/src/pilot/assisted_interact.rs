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

use fnv_game::lockpick::{Level, BOBBY_PIN};
use fnv_game::oblivion_chargen::MISC_SKELETON_KEY;
use fnv_game::runner::{self, Action};
use fnv_game::Game;
use fnv_nav::Space;
use fnv_sim::forms::BaseData;
use fnv_sim::world::Outcome;
use fnv_sim::FormId;
use nvf_play::activate::aim::AimMiss;
use nvf_play::script::ByHand;

/// Minimum wait after activating an occluding non-load door so `Doors::follow_sim`,
/// `pose_doors`, and the crosshair picker observe the door opening.
pub const OCCLUDER_MIN_WAIT_SECS: f64 = 0.15;

/// Maximum wait after activating an occluding non-load door before restarting aim.
pub const OCCLUDER_MAX_WAIT_SECS: f64 = 1.2;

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
    /// Active post-activation wait for an occluding non-load door: (door, started, deadline).
    occluder_wait: Option<(FormId, f64, f64)>,
    /// Load door that already teleported the player into `dest_space` on the preceding
    /// `PlayerActivate` when the next substantive step is `PickLock`.
    entered_load_door: Option<EnteredLoadDoor>,
    /// Single-use duplicate re-entry skip armed when `PickLock` completed for an
    /// already-unlocked load door.
    skip_duplicate_door: Option<EnteredLoadDoor>,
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
        self.occluder_wait = None;
        self.entered_load_door = None;
        self.skip_duplicate_door = None;
    }

    /// Clear per-step aim/occluder state and drop cross-step door memory unless the next
    /// step is a trivial spacer or the expected paired follow-up action.
    pub fn on_step_advanced(&mut self, next: Option<&Action>) {
        self.occluders_opened.clear();
        self.occluder_wait = None;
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

/// Returns `Some(occluder)` when assisted Oblivion mode should activate a closed,
/// unlocked, non-load `DOOR` occluding a live `BaseData::Item(_)` during `PlayerActivate`.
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
    if !assisted_oblivion || !game.is_oblivion() {
        return None;
    }
    if !matches!(action, Action::PlayerActivate { .. }) {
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
    let target_is_item = base_of(target)
        .and_then(|b| game.world.activation_base(b))
        .is_some_and(|f| matches!(f.data, BaseData::Item(_)));
    if !target_is_item {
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
        || game.door_locked_against_in(&game.world, FormId::PLAYER_REF, occluder)
        || game.activation_refused(occluder)
        || game.player_interaction_disabled(occluder)
    {
        return None;
    }
    Some(occluder)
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
}
