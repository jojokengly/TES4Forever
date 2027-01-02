#[path = "spell_service.rs"]
mod spell_service;
use bevy::prelude::*;
use fnv_game::{oblivion_systems::PersuasionAction, runner::Action};
use fnv_sim::FormId;

use crate::oblivion_menu::live_submenus::{
    ActiveOblivionSubmenu, OblivionSubmenuOverlay, SubmenuAction,
};
use nvf_play::menu::{
    model::{Command, Mode, Side},
    ActiveMenu, MenuInput,
};
use nvf_play::wait::{model as rest, WaitInput, WaitMenu};

/// Result of validating a TES4 live `attack` target before entering melee.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttackAdmission {
    /// Target is an eligible living (or remote pending-materialization) actor.
    Admit,
    /// Target is a concrete, present actor already defeated before the step began
    /// (e.g., slain by allied NPCs, world hazards, or prior combat in assisted mode).
    AlreadyDead,
    /// Target cannot be attacked (non-TES4, player, non-actor, deleted, disabled,
    /// unmaterialized local leveled list, or dead outside assisted mode).
    Refuse,
}

/// Classify a TES4 `attack` target using live simulation state.
///
/// Materialized TES4 `REFR -> LVLC` actors resolve their concrete `CREA`/`NPC_`
/// base via `game.world.peek(id)` (mirroring `SimState::materialized_lvlc_actor`)
/// instead of being rejected on the static `REFR`/`LVLC` placement record.
pub fn classify_attack_target(
    game: &fnv_game::Game<'_>,
    id: FormId,
    same_space: bool,
    assisted: bool,
) -> AttackAdmission {
    if !game.is_oblivion() || id == FormId::PLAYER_REF {
        return AttackAdmission::Refuse;
    }
    let placed = game.world.placed.get(id);
    let live = game.world.peek(id);
    if live.is_some_and(|s| s.deleted()) {
        return AttackAdmission::Refuse;
    }
    let live_sig = live.and_then(|s| game.world.forms.sig(s.base));
    let is_standard_actor = nvf_play::sim::actor_ref(placed.map(|r| r.sig), live_sig);
    let is_tes4_lvlc = placed.is_some_and(|p| {
        game.world.forms.is_tes4
            && &p.sig == b"REFR"
            && game.world.forms.sig(p.base) == Some(*b"LVLC")
    });
    let is_materialized_lvlc =
        is_tes4_lvlc && (live_sig == Some(*b"CREA") || live_sig == Some(*b"NPC_"));
    let is_remote_lvlc =
        !same_space && is_tes4_lvlc && live_sig.is_none_or(|sig| sig == *b"LVLC");

    let is_concrete_actor = is_standard_actor || is_materialized_lvlc;
    if !is_concrete_actor && !is_remote_lvlc {
        return AttackAdmission::Refuse;
    }
    if game.is_dead(id) {
        return if assisted && is_concrete_actor && game.present(id) {
            AttackAdmission::AlreadyDead
        } else {
            AttackAdmission::Refuse
        };
    }
    if game.present(id) || (is_standard_actor && !same_space) {
        AttackAdmission::Admit
    } else {
        AttackAdmission::Refuse
    }
}

/// A remote actor needs a walk before its live presence can be required.
pub fn attack_admitted(game: &fnv_game::Game<'_>, id: FormId, same_space: bool) -> bool {
    classify_attack_target(game, id, same_space, false) == AttackAdmission::Admit
}

/// [design] Losing an attack angle spends fight time, not navigation failures.
pub fn retry_melee_approach(radius: f32, reach: f32) -> f32 {
    (radius.min(reach) * 0.75).max(32.)
}

pub fn melee_available(state: Option<&crate::oblivion_combat::OblivionCombatState>) -> bool {
    melee_refusal(state, false).is_none()
}

/// Decide the next input after observing any kill or script-driven modal transition.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MeleeStep {
    Defeated,
    Wait,
    Refuse(&'static str),
    Ready,
}

impl MeleeStep {
    /// Admit a TES4 `attack` target before entering melee combat.
    ///
    /// Materialized `REFR -> LVLC` actors (and enabled remote unmaterialized
    /// `REFR -> LVLC` placements) map to [`MeleeStep::Ready`]; concrete, present
    /// actors already defeated before the step begins map to [`MeleeStep::Defeated`]
    /// when `assisted` is true; all other targets map to [`MeleeStep::Refuse`].
    pub fn admit_attack_target(
        game: &fnv_game::Game<'_>,
        id: FormId,
        same_space: bool,
        assisted: bool,
    ) -> Self {
        match classify_attack_target(game, id, same_space, assisted) {
            AttackAdmission::Admit => Self::Ready,
            AttackAdmission::AlreadyDead => Self::Defeated,
            AttackAdmission::Refuse => Self::Refuse("attack requires a live actor"),
        }
    }
}

pub fn melee_step(
    state: Option<&crate::oblivion_combat::OblivionCombatState>,
    target_defeated: bool,
    playing: bool,
    paralyzed: bool,
) -> MeleeStep {
    if target_defeated {
        return MeleeStep::Defeated;
    }
    if !playing {
        return MeleeStep::Wait;
    }
    melee_refusal(state, paralyzed).map_or(MeleeStep::Ready, MeleeStep::Refuse)
}

fn melee_refusal(
    state: Option<&crate::oblivion_combat::OblivionCombatState>,
    paralyzed: bool,
) -> Option<&'static str> {
    use fnv_combat::oblivion::OblivionWeaponKind::{Bow, Staff};
    if paralyzed {
        return Some("cannot attack while paralyzed");
    }
    let Some(state) = state else {
        return Some("melee combat state unavailable");
    };
    let weapon = state.weapon.as_ref()?;
    if !weapon.unbreakable && (!weapon.condition.is_finite() || weapon.condition <= 0.) {
        return Some("equipped weapon is broken");
    }
    match weapon.kind {
        Bow => Some("melee attack unavailable with a bow equipped"),
        Staff => Some("melee attack unavailable with a staff equipped"),
        _ => None,
    }
}

/// Use the same press/release cadence as normal pilot combat. TES4 commits
/// a melee swing on release and consumes its own cooldown and fatigue.
pub fn melee_input(control: &mut nvf_play::control::PlayerControl, elapsed: f64) {
    control.weapon_out = true;
    control.trigger = (elapsed * 6.0) as i64 % 2 == 0;
}

pub(super) fn active_arrest(game: &fnv_game::Game<'_>, overlay: Option<&OblivionSubmenuOverlay>) -> bool {
    let Some(ActiveOblivionSubmenu::GuardArrest(arrest)) = overlay.and_then(|o| o.active.as_ref())
    else {
        return false;
    };
    game.is_oblivion()
        && !game.oblivion_scripts.player_in_jail
        && !arrest.resolved
        && arrest.bounty > 0
        && arrest.bounty == game.oblivion_scripts.crime_gold
        && game.front_box().is_none()
        && game.dialogue.is_none()
}

/// These steps can run normally while a native arrest owns the screen.
/// Do not skip a read or scan ahead across actions. In particular, a
/// general script query can have effects and must not run here.
pub fn arrest_observation(
    game: &fnv_game::Game<'_>,
    overlay: Option<&OblivionSubmenuOverlay>,
    action: &Action,
) -> bool {
    active_arrest(game, overlay) && game.menu.is_none() && matches!(action,
        Action::GetItemCount { .. } | Action::GetDisabled { .. } | Action::GetGlobal { .. }
        | Action::GetQuest { .. } | Action::GetRef { .. } | Action::GetVar { .. }
        | Action::GetReputation { .. } | Action::GetAv { .. } | Action::GetMenus { .. }
        | Action::GetTagSkills { .. } | Action::Note { .. } | Action::WaitFrames { .. })
}

/// A guard's overlay can own PlayState::Menu without setting the script
/// menu code. Only the immediate, explicitly requested consumer may take
/// over. The actual choice still goes through the live button observer.
pub fn arrest_preempts(
    game: &fnv_game::Game<'_>,
    overlay: Option<&OblivionSubmenuOverlay>,
    actions: &[Action],
) -> bool {
    if !active_arrest(game, overlay) {
        return false;
    }
    let [Action::MovePlayer { .. } | Action::Talk { .. } | Action::PlayerActivate { .. }, next, ..] =
        actions
    else {
        return false;
    };
    match next {
        Action::ArrestChoice { .. } => game.menu.is_none(),
        Action::WaitMenu { menu, .. } => game.menu == Some(*menu),
        _ => false,
    }
}

/// Script CloseMenus cannot see the native merchant service. Only a
/// conversation-owned barter overlay may consume this action here.
pub fn close_barter_input(action: &Action, overlay: Option<&OblivionSubmenuOverlay>) -> bool {
    matches!(action, Action::CloseMenus { .. })
        && matches!(overlay.and_then(|o| o.active.as_ref()), Some(ActiveOblivionSubmenu::Barter(b)) if b.dialogue_owned)
}

/// Whether `action` is an explicit carried-book read (`use_item {"read": true}`),
/// independent of actor spelling so aliases such as `playerref` or hex player FormIDs
/// resolve through the common actor resolver inside the TES4 live path and non-player
/// actors are cleanly rejected rather than falling back to headless execution.
pub fn is_tes4_book_read(action: &Action) -> bool {
    matches!(
        action,
        Action::UseItem {
            read: fnv_game::runner::UseItemRead::Book(true),
            ..
        }
    )
}

/// Returns the sole actionable response for a waiting `MessageBox` iff it exposes at
/// most one visible button (`Some(None)` for implicit OK or sole button 0;
/// `Some(Some(idx))` when hidden buttons leave exactly one visible non-zero button).
/// Returns `None` if already pressed, if all buttons are hidden, or if `>= 2` visible
/// buttons present a real choice (`B293`).
pub fn single_actionable_notice(boxed: &fnv_game::game::MessageBox) -> Option<Option<i32>> {
    if !boxed.waiting() {
        return None;
    }
    if boxed.buttons == 0 {
        return Some(None);
    }
    let mut visible = (0..boxed.buttons).filter(|b| !boxed.hidden.contains(b));
    let first = visible.next()?;
    if visible.next().is_some() {
        return None;
    }
    if boxed.buttons == 1 && first == 0 {
        Some(None)
    } else {
        i32::try_from(first).ok().map(Some)
    }
}

/// How TES4 `Action::CloseMenus` should handle an open `MessageMenu` without ever
/// delegating a multi-choice prompt to label heuristics.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tes4CloseMenusMessage {
    WaitPressed,
    AnswerNotice(Option<i32>),
    LeaveChoiceOpen,
}

/// Classifies the front `MessageBox` for TES4 `CloseMenus`: waits if already pressed,
/// answers ONLY a waiting single actionable notice, and refuses to auto-pick any
/// multi-choice (`>= 2` visible buttons) or unanswerable prompt.
pub fn tes4_close_menus_message(
    boxed: Option<&fnv_game::game::MessageBox>,
) -> Tes4CloseMenusMessage {
    let Some(b) = boxed else {
        return Tes4CloseMenusMessage::LeaveChoiceOpen;
    };
    if b.pressed.is_some() {
        return Tes4CloseMenusMessage::WaitPressed;
    }
    match single_actionable_notice(b) {
        Some(choice) => Tes4CloseMenusMessage::AnswerNotice(choice),
        None => Tes4CloseMenusMessage::LeaveChoiceOpen,
    }
}

/// Snapshot of live modal state governing whether an unattended `MessageMenu` may be
/// auto-dismissed without ever touching multi-choice quest/arrest/barter/dialogue menus (`B293`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ModalBoxState {
    pub message_open: bool,
    pub box_waiting: bool,
    pub single_notice: bool,
    pub dialogue_open: bool,
    pub overlay_active: bool,
    pub is_oblivion: bool,
    pub in_walk_phase: bool,
    pub supervised_journal: bool,
}

impl ModalBoxState {
    /// Whether an open TES4 single-button `MessageMenu` (quest journal update,
    /// faction rank notice, or script OK notice — never a multi-choice prompt or
    /// perk activate menu) is waiting over an active dialogue.
    pub fn tes4_dialogue_notice_dismissible(game: &fnv_game::Game<'_>) -> bool {
        game.is_oblivion()
            && game.dialogue.is_some()
            && game.menu == Some(fnv_game::game::menus::MESSAGE)
            && game.activate_menu.is_none()
            && game
                .front_box_state()
                .is_some_and(|b| b.waiting() && single_actionable_notice(b).is_some())
    }

    /// Whether `Action::EndTalk` is held ONLY by a waiting TES4 single-button OK
    /// notice over active dialogue (e.g., a quest journal update queued by `OnAdd`
    /// during Barter right before `EndTalk`), with no submenu overlay active.
    /// Never true for multi-choice prompts, non-message menus, overlays, legacy
    /// runs, or non-Oblivion games (`T20` Cluster 20C-2).
    pub fn tes4_end_talk_notice_dismissible(
        supervised_journal: bool,
        game: &fnv_game::Game<'_>,
        overlay_active: bool,
    ) -> bool {
        supervised_journal
            && !overlay_active
            && Self::tes4_dialogue_notice_dismissible(game)
    }

    /// Computes whether downstream lookahead should reserve an open `MessageMenu`.
    ///
    /// When a TES4 single-button OK notice sits on top of dialogue in supervised mode:
    /// - if an active speech line is held (`dialogue_line_held`), neither `Choose` nor
    ///   `WaitTalk` can advance to any later `CloseMenus`/`WaitMenu` step until the
    ///   notice is dismissed;
    /// - during `EndTalk`, `Talk`, `PlayerActivate`, `in_walk_phase`, or any world-walk
    ///   step (`MovePlayer`/`GoToCell`/`TriggerEnter`/`Package`), neither leaving
    ///   dialogue nor dismissing an unsolicited bystander conversation can proceed until
    ///   the blocking single-button notice is dismissed (`T20` Cluster 20C-2 / Family C).
    ///
    /// Preserves `awaits_box` untouched for multi-choice prompts, explicit UI steps,
    /// overlays, legacy runs, and non-Oblivion games.
    pub fn effective_awaits_box(
        actions: &[Action],
        modal: Self,
        awaits_box: bool,
        dialogue_line_held: bool,
    ) -> bool {
        if awaits_box
            && modal.is_oblivion
            && modal.dialogue_open
            && modal.message_open
            && modal.box_waiting
            && modal.single_notice
            && modal.supervised_journal
            && !modal.overlay_active
            && ((dialogue_line_held
                && matches!(
                    actions.first(),
                    Some(Action::Choose { .. } | Action::WaitTalk { .. })
                ))
                || modal.in_walk_phase
                || actions.first().is_some_and(|a| {
                    is_world_walk_step(a)
                        || matches!(
                            a,
                            Action::EndTalk { .. }
                                | Action::Talk { .. }
                                | Action::PlayerActivate { .. }
                        )
                }))
        {
            return false;
        }
        awaits_box
    }
}

/// Whether `action` is a world-navigation step that stalls while a modal `MessageMenu`
/// freezes player movement.
pub fn is_world_walk_step(action: &Action) -> bool {
    matches!(
        action,
        Action::MovePlayer { .. }
            | Action::GoToCell { .. }
            | Action::TriggerEnter { .. }
            | Action::Package { .. }
    )
}

/// Decides whether an open modal `MessageMenu` is eligible for unattended pilot dismissal
/// given `awaits_box` (whether an explicit downstream step awaits or closes a box).
///
/// - Never auto-dismisses when a `GuardArrest`/`Barter` overlay owns the screen.
/// - During `dialogue_open`, TES4 allows dismissing only a waiting single-OK notice
///   during `Action::WaitTalk` (when `!awaits_box`), or when `supervised_journal` is
///   active during `Choose`, `EndTalk`, `Talk`, `PlayerActivate`, `in_walk_phase`, or
///   world-walk steps (`MovePlayer`/`GoToCell`/`TriggerEnter`/`Package`), so mid-dialogue
///   or unsolicited-bystander quest notices do not deadlock speech playback, leaving
///   dialogue, or bystander dismissal.
/// - Non-TES4 (Fallout/TTW) keeps the original `!awaits_box` reservation untouched.
/// - TES4 Oblivion requires a waiting single actionable notice (`box_waiting && single_notice`):
///   - Never auto-dismisses any multi-choice prompt (`>= 2` visible buttons), regardless of
///     owner signature or button labels.
///   - During any active walk (`in_walk_phase` or `is_world_walk_step`), a single-button OK
///     notice is eligible even when a downstream step inspects/closes menus later.
///   - Outside walking, respects `!awaits_box` so explicit button/dismiss steps own it.
pub fn box_auto_dismissible(
    actions: &[Action],
    modal: ModalBoxState,
    awaits_box: bool,
) -> bool {
    if !modal.message_open || modal.overlay_active {
        return false;
    }
    if modal.dialogue_open {
        return modal.is_oblivion
            && modal.box_waiting
            && modal.single_notice
            && !awaits_box
            && (matches!(actions.first(), Some(Action::WaitTalk { .. }))
                || (modal.supervised_journal
                    && (modal.in_walk_phase
                        || actions.first().is_some_and(|a| {
                            is_world_walk_step(a)
                                || matches!(
                                    a,
                                    Action::Choose { .. }
                                        | Action::EndTalk { .. }
                                        | Action::Talk { .. }
                                        | Action::PlayerActivate { .. }
                                )
                        }))));
    }
    if !modal.is_oblivion {
        return !awaits_box;
    }
    if !modal.box_waiting || !modal.single_notice {
        return false;
    }
    if modal.in_walk_phase || actions.first().is_some_and(is_world_walk_step) {
        return true;
    }
    !awaits_box
}

/// Result of advancing a TES4 `Action::CloseMenus` tick without ever auto-picking or
/// discarding a multi-choice `MessageMenu` (including at pass/time limits or after closing
/// `BOOK`/`TUTORIAL` with a queued choice underneath).
#[derive(Debug, PartialEq, Eq)]
pub enum Tes4CloseMenusStep {
    Pending,
    Done { leave_menu_state: bool },
    Fail(String),
}

/// Closes ONLY the top non-message, non-lockpick script menu in TES4 via `Game::close_menu()`
/// (never `Game::close_all_menus()`), so any queued `MessageMenu` revealed underneath `BOOK`
/// or `TUTORIAL` survives intact and `MENU_LOCKPICK` (`1014`) is never stripped out from
/// under Bevy's live `LockpickScreen` (`T20` Cluster 20C-1). Returns `true` iff no menu or
/// message box remains open.
pub fn close_top_tes4_menu_preserving_choices(
    script: &mut nvf_play::script::ScriptState,
    sim: &mut nvf_play::sim::SimState,
) -> bool {
    let Some(rt) = script.rt.as_mut() else {
        return true;
    };
    nvf_play::script::with_world(rt, sim, |rt| {
        rt.player_action(|g| {
            if g.menu.is_some_and(|m| {
                m != fnv_game::game::menus::MESSAGE && m != nvf_play::lockpick::MENU_LOCKPICK
            }) {
                g.close_menu();
            }
            g.menu.is_none() && g.front_box().is_none()
        })
    })
}

/// Advances one tick of TES4 `Action::CloseMenus` against `script` and `sim`.
///
/// Checks whether the front TES4 box is a multi-choice prompt BEFORE applying the 5 s /
/// 8-pass limits so neither limit nor fallback teardown ever calls `close_all_menus()` on
/// a choice (e.g., box #9 after 8 notices, an expired timer, or a queued post-book choice).
pub fn step_tes4_close_menus(
    script: &mut nvf_play::script::ScriptState,
    sim: &mut nvf_play::sim::SimState,
    step_idx: usize,
    elapsed: f64,
    part: &mut u8,
) -> Tes4CloseMenusStep {
    const MAX_PASSES: u8 = 8;
    const WAITING_DONE: u8 = 100;
    const LIMIT_SECS: f64 = 5.0;

    let Some(rt) = script.rt.as_mut() else {
        return Tes4CloseMenusStep::Done {
            leave_menu_state: true,
        };
    };
    let (menu, has_box, msg_action) = nvf_play::script::with_world(rt, sim, |rt| {
        rt.player_action(|g| {
            let menu = g.menu;
            let has_box = g.front_box().is_some();
            let act = (menu == Some(fnv_game::game::menus::MESSAGE)
                || (menu.is_none() && has_box))
                .then(|| tes4_close_menus_message(g.front_box_state()));
            (menu, has_box, act)
        })
    });
    if menu.is_none() && !has_box {
        return Tes4CloseMenusStep::Done {
            leave_menu_state: true,
        };
    }
    if matches!(msg_action, Some(Tes4CloseMenusMessage::LeaveChoiceOpen)) {
        return if *part == WAITING_DONE {
            Tes4CloseMenusStep::Done {
                leave_menu_state: false,
            }
        } else {
            Tes4CloseMenusStep::Fail(
                "CloseMenus refuses to auto-pick or discard a multi-choice TES4 message box".into(),
            )
        };
    }
    if elapsed > LIMIT_SECS || (*part != WAITING_DONE && *part >= MAX_PASSES) {
        if msg_action.is_some() {
            return Tes4CloseMenusStep::Fail(format!(
                "step {step_idx}: TES4 message box stayed open at CloseMenus limit"
            ));
        }
        let clear = close_top_tes4_menu_preserving_choices(script, sim);
        if clear {
            return Tes4CloseMenusStep::Done {
                leave_menu_state: true,
            };
        }
        let revealed_choice = script.rt.as_mut().is_some_and(|rt| {
            nvf_play::script::with_world(rt, sim, |rt| {
                rt.player_action(|g| {
                    matches!(
                        tes4_close_menus_message(g.front_box_state()),
                        Tes4CloseMenusMessage::LeaveChoiceOpen
                    )
                })
            })
        });
        return if revealed_choice && *part == WAITING_DONE {
            Tes4CloseMenusStep::Done {
                leave_menu_state: false,
            }
        } else {
            Tes4CloseMenusStep::Fail(format!(
                "step {step_idx}: menus stayed open after CloseMenus limit"
            ))
        };
    }
    if let Some(action) = msg_action {
        return match action {
            Tes4CloseMenusMessage::WaitPressed => Tes4CloseMenusStep::Pending,
            Tes4CloseMenusMessage::AnswerNotice(choice) => {
                if script.answer(choice, "quest pilot") {
                    *part = if *part == WAITING_DONE { 1 } else { *part + 1 };
                    Tes4CloseMenusStep::Pending
                } else {
                    Tes4CloseMenusStep::Fail(format!(
                        "step {step_idx}: TES4 message notice could not be answered"
                    ))
                }
            }
            Tes4CloseMenusMessage::LeaveChoiceOpen => unreachable!(),
        };
    }
    if *part == WAITING_DONE {
        return Tes4CloseMenusStep::Pending;
    }
    if *part == 0 && script.answer(None, "the quest pilot's Done") {
        *part = WAITING_DONE;
        return Tes4CloseMenusStep::Pending;
    }
    if close_top_tes4_menu_preserving_choices(script, sim) {
        Tes4CloseMenusStep::Done {
            leave_menu_state: true,
        }
    } else {
        Tes4CloseMenusStep::Fail(format!(
            "step {step_idx}: menus stayed open after CloseMenus fallback"
        ))
    }
}

/// Menus excluded from the pilot's generic unattended non-message timeout.
/// `MENU_LOCKPICK` protection is strictly TES4-gated so Fallout/TTW keeps its exact
/// 20-second unattended menu timeout (M2).
pub fn unattended_non_message_menu_protected(menu: u16, is_oblivion: bool) -> bool {
    matches!(
        menu,
        fnv_game::game::menus::MESSAGE
            | nvf_play::script::MENU_SLEEP_WAIT
            | nvf_play::terminal::MENU_HACKING
            | nvf_play::terminal::MENU_TERMINAL
    ) || (is_oblivion && menu == nvf_play::lockpick::MENU_LOCKPICK)
}

/// Decision produced by the pilot's two unattended modal timers (`BOX_SECS` and `MENU_SECS`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnattendedMenuAction {
    None,
    AnswerBox,
    FinishLevelUp,
    CloseMenu(u16),
}

/// Advances both the unattended message-box timer (`box_since`/`box_picked`) and the
/// unattended non-message menu timer (`menu_since`) for a single pilot tick.
#[allow(clippy::too_many_arguments)]
pub fn step_unattended_menu_timers(
    actions: &[Action],
    modal: ModalBoxState,
    awaits_box: bool,
    active_menu: Option<u16>,
    waited_for: bool,
    menu_coming: bool,
    now: f64,
    box_secs: f64,
    menu_secs: f64,
    box_since: &mut Option<f64>,
    box_picked: &mut bool,
    menu_since: &mut Option<(u16, f64)>,
) -> UnattendedMenuAction {
    let dismissible = box_auto_dismissible(actions, modal, awaits_box);
    let answer_box = match (dismissible, *box_since) {
        (true, None) => {
            *box_since = Some(now);
            false
        }
        (true, Some(t)) if !*box_picked && now - t > box_secs => true,
        // Still up long after the answer (another box in its place): looked at afresh.
        (true, Some(t)) if *box_picked && now - t > box_secs + 2.0 => {
            (*box_since, *box_picked) = (None, false);
            false
        }
        (false, _) => {
            (*box_since, *box_picked) = (None, false);
            false
        }
        _ => false,
    };
    let non_message_menu = active_menu.filter(|&m| {
        !unattended_non_message_menu_protected(m, modal.is_oblivion)
            && !waited_for
            && !menu_coming
    });
    let menu_action = match (non_message_menu, *menu_since) {
        (Some(m), Some((was, t))) if m == was => {
            let up = now - t;
            if m == fnv_game::game::menus::LEVEL_UP && up > box_secs {
                *menu_since = None;
                UnattendedMenuAction::FinishLevelUp
            } else if up > menu_secs {
                *menu_since = None;
                UnattendedMenuAction::CloseMenu(m)
            } else {
                UnattendedMenuAction::None
            }
        }
        (Some(m), _) => {
            *menu_since = Some((m, now));
            UnattendedMenuAction::None
        }
        (None, _) => {
            *menu_since = None;
            UnattendedMenuAction::None
        }
    };
    if answer_box {
        UnattendedMenuAction::AnswerBox
    } else {
        menu_action
    }
}

/// Carried books, drinks and spell purchasing use live TES4 controls only.
pub fn menu_input_for_game(action: &Action, is_oblivion: bool) -> bool {
    (is_oblivion
        && (is_tes4_book_read(action)
            || matches!(action, Action::BuySpell { .. } | Action::Consume { .. })))
        || matches!(
            action,
            Action::TakeAll {}
                | Action::EquipItem { .. }
                | Action::UnequipItem { .. }
                | Action::DropItem { .. }
                | Action::ArrestChoice { .. }
                | Action::Persuade { .. }
                | Action::BuyItem { .. }
                | Action::SellItem { .. }
                | Action::ConfirmSleep { .. }
                | Action::SaveGame { .. }
                | Action::PickLock { .. }
        )
}

/// Like [`menu_input_for_game`], and additionally routes TES4 `PutItem`,
/// `PickpocketItem`, and bare live `UseItem` (dispatched by record `ItemKind`:
/// `Book` -> read, `Aid` -> drink, `Weapon`/`Armor`/`Ammo`/`Light` -> equip)
/// through authentic live controls when an explicit navigation policy (`assisted`
/// or `strict`) is active.
pub fn menu_input_for_policy(action: &Action, is_oblivion: bool, policy_active: bool) -> bool {
    menu_input_for_game(action, is_oblivion)
        || (is_oblivion
            && policy_active
            && (matches!(action, Action::PutItem { .. } | Action::PickpocketItem { .. })
                || MenuProgress::is_tes4_live_use_item(action, true)))
}

/// Oblivion-mode shorthand for [`menu_input_for_game`].
pub fn menu_input(action: &Action) -> bool {
    menu_input_for_game(action, true)
}

#[derive(Default)]
pub enum MenuProgress {
    #[default]
    Ready,
    Drinking { receipt: crate::oblivion_magic::drink::Receipt, polls: u16 },
    WaitingForContainer(f64),
    WaitingForArrest {
        frames: u8,
        guard: Option<FormId>,
    },
    OpeningBarter(FormId),
    BuyingSpell { actor: FormId, serial: u32, id: FormId, cost: i32 },
    Persuading {
        actor: FormId,
        serial: u32,
        requested: bool,
        bribe_at: Option<u8>,
        waiting: u16,
    },
    Saving {
        path: std::path::PathBuf,
        replies: bevy::ecs::message::MessageCursor<nvf_play::save::SaveDone>,
    },
    TransitLock { door: FormId, opened: Option<u32>, inner: Box<MenuProgress> },
    OccluderLock { door: FormId, opened: Option<u32>, inner: Box<MenuProgress> },
    ClosingLockpick { frames: u16 },
    WaitingForLock(f64),
    Picking {
        reference: FormId,
        opened: f32,
        started: f64,
        pushes: u32,
        snapped: bool,
        outcome: Option<Result<(), String>>,
    },
    Taking(FormId),
    Moving {
        container: FormId,
        side: Side,
        item: FormId,
        prev_total: i64,
        expected_total: i64,
        remaining: u32,
        closing: bool,
        put: bool,
        waiting_frames: u8,
    },
    Sleeping,
    Trading {
        key: crate::oblivion_menu::barter_model::BarterRowKey,
        actor: FormId,
        remaining: u16,
    },
}

/// Score at most 24 visible wedge orders. Each click rotates the sizes one
/// position clockwise. No game state or hidden dialogue condition is sampled.
fn best_wedge(
    wedges: [u8; 4],
    reactions: fnv_game::oblivion_systems::NpcPersonality,
    used: [bool; 4],
) -> Option<(PersuasionAction, i32)> {
    PersuasionAction::ALL
        .into_iter()
        .filter(|a| !used[*a as usize])
        .map(|a| {
            let mut taken = used;
            taken[a as usize] = true;
            let score = i32::from(wedges[a as usize]) * reactions.reaction_for(a).weight();
            let mut next = wedges;
            next.rotate_right(1);
            let rest = best_wedge(next, reactions, taken).map_or(0, |(_, total)| total);
            (a, score + rest, score)
        })
        .max_by_key(|&(_, total, score)| (total, score))
        .map(|(a, total, _)| (a, total))
}

fn persuade(
    world: &mut World,
    progress: &mut MenuProgress,
    target: Option<i32>,
    rounds: u32,
    bribe: bool,
) -> Option<Result<(), String>> {
    use crate::oblivion_functional_probe::button;
    use crate::oblivion_menu::submenus::{OblivionDialogServiceButton, OblivionServiceKind};
    use nvf_play::{script::ScriptState, sim::SimState};
    if target.is_some_and(|t| !(0..=100).contains(&t)) {
        return Some(Err("target_disposition must be in 0..=100".into()));
    }
    let Some(g) = world
        .get_resource::<ScriptState>()
        .and_then(|s| s.rt.as_ref())
        .map(|rt| &rt.game)
    else {
        return Some(Err("persuade requires live dialogue".into()));
    };
    let Some(c) = g.dialogue.as_ref() else {
        return Some(Err("persuade requires live dialogue".into()));
    };
    let actor = c.actor;
    let serial = g.dialogue_serial;
    let Some(sim) = world.get_resource::<SimState>() else {
        return Some(Err("persuade requires a live simulation".into()));
    };
    let player = FormId::PLAYER_REF;
    if !g.is_oblivion()
        || !sim.present(actor.0)
        || sim.base_of(actor.0).and_then(|base| sim.forms.sig(base)) != Some(*b"NPC_")
        || [actor, player].into_iter().any(|id| {
            g.is_dead(id) || g.extra.get(&id).is_some_and(|extra| extra.out_cold())
        })
    {
        return Some(Err("persuade requires a living, conscious NPC and player".into()));
    }
    if g.controls_locked()[..3].iter().any(|held| *held)
        || world.get_resource::<nvf_play::control::ControlLocks>()
            .is_some_and(|l| l.movement || l.pipboy || l.fighting)
    {
        return Some(Err("persuade requires enabled player controls".into()));
    }
    // A different actor may still be searching for the player. Ambient
    // alerts and lost/dead targets can also outlive the speaker's fight.
    // Inspect this participant's live threats without changing awareness.
    let live_target = |id: FormId| {
        id == player || (sim.present(id.0) && !g.is_dead(id))
    };
    if g.hunts_player(actor)
        || g.awareness.forced.iter().any(|&(source, target)| source == actor && live_target(target))
        || g.combat_target_of(actor).is_some_and(live_target)
    {
        return Some(Err("the dialogue speaker is fighting or pursuing the player".into()));
    }
    if c.ending {
        return Some(Err("dialogue is ending".into()));
    }
    if c.line.is_some() {
        return None;
    }
    let live =
        fnv_game::oblivion_scripts::effective_disposition(g, actor, FormId::PLAYER_REF) as i32;
    let reached = target.is_some_and(|t| live >= t);
    let active = world
        .get_resource::<OblivionSubmenuOverlay>()
        .and_then(|m| m.active.as_ref());
    if matches!(progress, MenuProgress::Ready) {
        if reached {
            return Some(Ok(()));
        }
        if active.is_some() {
            return Some(Err("another submenu is open".into()));
        }
        *progress = MenuProgress::Persuading {
            actor,
            serial,
            requested: false,
            bribe_at: None,
            waiting: 0,
        };
    }
    let MenuProgress::Persuading {
        actor: owner,
        serial: started,
        requested,
        bribe_at,
        waiting,
    } = progress
    else {
        return Some(Err("invalid persuasion state".into()));
    };
    if *owner != actor || *started != serial {
        return Some(Err("persuasion speaker changed".into()));
    }
    *waiting += 1;
    if *waiting > 120 {
        return Some(Err("persuasion controls unavailable".into()));
    }
    if !*requested {
        *requested = button::<OblivionDialogServiceButton>(world, |b| {
            b.actor == actor && b.enabled && b.kind == OblivionServiceKind::Persuade
        });
        return None;
    }
    let ActiveOblivionSubmenu::Persuasion(p) = active? else {
        return Some(Err("unexpected submenu".into()));
    };
    if p.actor != actor {
        return Some(Err("wrong persuasion speaker".into()));
    }
    let refused = bribe_at.is_some_and(|before| p.wheel.disposition <= before);
    let capped = p.wheel.disposition >= p.wheel.max_disposition;
    let wheel_done = capped || p.rounds_completed >= rounds;
    let finish = reached || refused || (wheel_done && (!bribe || target.is_none()));
    let action = if finish {
        SubmenuAction::Close
    } else if wheel_done {
        SubmenuAction::PersuadeBribe
    } else if !p.started {
        SubmenuAction::PersuadeStart
    } else {
        let (wedge, _) = best_wedge(p.wheel.wedges, p.wheel.reactions, p.used_this_round)?;
        SubmenuAction::PersuadeWedge(wedge)
    };
    let before = p.wheel.disposition;
    if !button::<SubmenuAction>(world, |b| match (&action, b) {
        (SubmenuAction::Close, SubmenuAction::Close)
        | (SubmenuAction::PersuadeStart, SubmenuAction::PersuadeStart)
        | (SubmenuAction::PersuadeBribe, SubmenuAction::PersuadeBribe) => true,
        (SubmenuAction::PersuadeWedge(a), SubmenuAction::PersuadeWedge(b)) => a == b,
        _ => false,
    }) {
        return None;
    }
    *waiting = 0;
    if finish {
        return Some(if reached || target.is_none() {
            Ok(())
        } else {
            Err(format!("persuasion stopped at disposition {live}"))
        });
    }
    if matches!(action, SubmenuAction::PersuadeBribe) {
        *bribe_at = Some(before);
    }
    None
}

fn request_barter(world: &mut World, progress: &mut MenuProgress) -> Option<Result<(), String>> {
    use crate::oblivion_menu::submenus::{
        OblivionDialogServiceButton, OblivionDialogServices, OblivionServiceKind,
    };
    let Some((actor, mask)) = world
        .get_resource::<nvf_play::script::ScriptState>()
        .and_then(|s| s.rt.as_ref())
        .and_then(|rt| {
            let actor = rt.game.dialogue_actor()?;
            Some((actor, rt.game.services(actor)))
        })
    else {
        return Some(Err(
            "trade requires an open BarterMenu or merchant conversation".into(),
        ));
    };
    if !OblivionDialogServices::from_mask(actor, mask, true).offers_barter {
        return Some(Err("speaker does not offer barter".into()));
    }
    if let MenuProgress::OpeningBarter(requested) = progress {
        return (*requested != actor).then(|| Err("barter speaker changed".into()));
    }
    if matches!(progress, MenuProgress::Trading { .. }) {
        return Some(Err("barter closed during selection".into()));
    }
    if crate::oblivion_functional_probe::button::<OblivionDialogServiceButton>(world, |b| {
        b.actor == actor && b.enabled && b.kind == OblivionServiceKind::Barter
    }) {
        *progress = MenuProgress::OpeningBarter(actor);
    }
    None
}

fn checkpoint(
    world: &mut World,
    name: Option<&str>,
    progress: &mut MenuProgress,
) -> Option<Result<(), String>> {
    use nvf_play::save::{SaveConfig, SaveDone, SaveRequest};
    if let MenuProgress::Saving { path, replies } = progress {
        return replies
            .read(world.get_resource::<Messages<SaveDone>>()?)
            .find(|done| done.path == *path)
            .map(|done| done.result.clone());
    }
    let name = match fnv_save::check_manual_name(name.unwrap_or("pilot-checkpoint")) {
        Ok(name) => name,
        Err(e) => return Some(Err(e.to_string())),
    };
    // Leave through the same dialogue control as the player before requesting
    // a save. The save system owns all further admission and write decisions.
    if let Some(game) = world
        .get_resource::<nvf_play::script::ScriptState>()
        .and_then(|s| s.rt.as_ref())
        .map(|rt| &rt.game)
        .filter(|g| g.dialogue.is_some())
    {
        let list = nvf_play::dialogue::list_id(game);
        let mut input = world.get_resource_mut::<nvf_play::dialogue::ViewInput>()?;
        input.list = list;
        input.leave = true;
        return None;
    }
    if world
        .get_resource::<State<nvf_play::PlayState>>()
        .is_some_and(|s| *s.get() == nvf_play::PlayState::Dialogue)
    {
        return None;
    }
    let Some(cfg) = world.get_resource::<SaveConfig>() else {
        return Some(Err("save configuration unavailable".into()));
    };
    let path = match cfg.path_of(name) {
        Ok(path) => path,
        Err(e) => return Some(Err(e)),
    };
    let Some(messages) = world.get_resource::<Messages<SaveDone>>() else {
        return Some(Err("save completion channel unavailable".into()));
    };
    let replies = messages.get_cursor_current();
    if world
        .write_message(SaveRequest {
            name: name.into(),
            kind: fnv_save::SaveKind::Manual,
        })
        .is_none()
    {
        return Some(Err("save request channel unavailable".into()));
    }
    *progress = MenuProgress::Saving { path, replies };
    None
}

/// Emit at most one keyboard-equivalent input per pilot tick. The native
/// menu owns the spring, inventory, skill advancement and post-pick activation.
fn pick_lock(
    world: &mut World,
    progress: &mut MenuProgress,
    limit: u32,
) -> Option<Result<(), String>> {
    use fnv_game::lockpick::{Level, Phase, BOBBY_PIN};
    use nvf_play::{
        lockpick::{LockpickInput, LockpickScreen, TumblerPhase, MENU_LOCKPICK},
        sim::SimState,
        PlayState,
    };

    let now = world.resource::<Time<Real>>().elapsed_secs_f64();
    if matches!(progress, MenuProgress::Ready) {
        *progress = MenuProgress::WaitingForLock(now);
    }
    let active = world
        .get_resource::<State<PlayState>>()
        .is_some_and(|state| *state.get() == PlayState::Menu);
    let screen = world
        .get_resource::<LockpickScreen>()
        .and_then(|s| s.0.as_ref());
    if let MenuProgress::WaitingForLock(since) = *progress {
        let Some(s) = screen.filter(|_| active) else {
            return (now - since >= 2.).then(|| Err("no open LockpickMenu for pick_lock".into()));
        };
        if s.practice || s.oblivion.is_none() || s.ended.is_some() || s.leaving.is_some() {
            return Some(Err("pick_lock requires an active Oblivion lock".into()));
        }
        *progress = MenuProgress::Picking {
            reference: s.reference,
            opened: s.opened,
            started: now,
            pushes: 0,
            snapped: false,
            outcome: None,
        };
    }
    let MenuProgress::Picking {
        reference,
        opened,
        started,
        pushes,
        snapped,
        outcome,
    } = progress
    else {
        return Some(Err("invalid pick_lock state".into()));
    };
    let lock = world
        .get_resource::<SimState>()
        .and_then(|sim| sim.world.lock_of(*reference));
    let Some(s) = screen else {
        return Some(match outcome.take() {
            Some(Ok(())) if lock.is_some_and(|l| !l.locked) => Ok(()),
            Some(Err(e)) => Err(e),
            _ => Err("LockpickMenu closed without unlocking".into()),
        });
    };
    if s.reference != *reference || s.opened != *opened || s.practice {
        return Some(Err("LockpickMenu session changed".into()));
    }
    let Some(obl) = s.oblivion.as_ref() else {
        return Some(Err("LockpickMenu session changed".into()));
    };
    // Bound both a stalled spring and a menu that never finishes closing.
    if now - *started >= 32. {
        if active && s.leaving.is_none() {
            world.write_message(LockpickInput::Exit);
        }
        return Some(Err("LockpickMenu timed out".into()));
    }
    if outcome.is_some() || !active {
        return None;
    }
    if s.game.phase == Phase::Open && *snapped && lock.is_some_and(|l| !l.locked) {
        *outcome = Some(Ok(()));
        world.write_message(LockpickInput::Exit);
        return None;
    }
    if s.ended.is_some() || s.leaving.is_some() {
        *outcome = Some(Err("LockpickMenu ended without unlocking".into()));
        return None;
    }
    let live = world
        .get_resource::<nvf_play::script::ScriptState>()
        .and_then(|ss| ss.rt.as_ref())
        .is_some_and(|rt| rt.game.is_oblivion() && rt.game.menu == Some(MENU_LOCKPICK));
    let help = s.help.is_some();
    let valid = live
        && lock.is_some_and(|l| l.locked && Level::of_for_game(l.level, true) == s.game.level)
        && s.game.level != Level::RequiresKey;
    let pins = s.game.pins;
    let selected = obl.selected;
    let phase = obl.pins.get(selected).map(|pin| pin.phase);
    let unset = obl.session.tumblers_set.iter().position(|set| !set);
    let pinned = obl.session.tumblers_set.get(selected).copied().unwrap_or(true);
    let carried = world
        .get_resource_mut::<SimState>()
        .and_then(|mut sim| sim.world.item_count(FormId::PLAYER_REF, BOBBY_PIN).ok())
        .unwrap_or(0);
    let failure = if !valid {
        Some("lock unavailable or requires a key")
    } else if pins <= 0 || carried <= 0 {
        Some("no lockpicks remaining")
    } else if now - *started >= 30. {
        Some("tumbler picking timed out")
    } else if limit == 0 || (*pushes >= limit && phase == Some(TumblerPhase::Resting)) {
        Some("pick_lock push limit reached")
    } else {
        None
    };
    let input = if let Some(reason) = failure {
        *outcome = Some(Err(reason.into()));
        LockpickInput::Exit
    } else if help {
        LockpickInput::CloseHelp
    } else if pinned {
        LockpickInput::OblivionSelect(unset?)
    } else {
        // Budget pushes, not frames. The last permitted lift may still settle.
        match phase? {
            TumblerPhase::Resting => {
                *pushes += 1;
                LockpickInput::OblivionPush
            }
            TumblerPhase::Rising | TumblerPhase::Falling => return None,
            TumblerPhase::Dwelling => {
                *snapped = true;
                LockpickInput::OblivionSet
            }
        }
    };
    world.write_message(input);
    None
}

/// Replay the same Inventory commands as a hand drop. A small stack may
/// skip the quantity prompt, so repeat a single drop until the request is met.
fn drop_inventory_item(
    sim: &mut nvf_play::sim::SimState,
    id: FormId,
    count: i32,
) -> Result<Vec<FormId>, String> {
    use nvf_play::menu::model::MenuModel;
    if count <= 0 {
        return Err("drop_item needs a positive count".into());
    }
    if sim.world.is_quest_item(id) {
        return Err("cannot drop a quest item".into());
    }
    let mut menu = MenuModel::open_inventory(&mut sim.world).map_err(|e| e.to_string())?;
    let available: i64 = menu
        .list(Side::Player)
        .rows
        .iter()
        .filter(|r| r.item == id)
        .map(|r| i64::from(r.count))
        .sum();
    if available < i64::from(count) {
        return Err("not enough of that item in inventory".into());
    }
    let mut left = count;
    let mut dropped = Vec::new();
    let heading = sim.world.peek(FormId::PLAYER_REF).map_or(0., |s| s.rot[2]);
    while left > 0 {
        let (index, row) = menu
            .list(Side::Player)
            .rows
            .iter()
            .enumerate()
            .find(|(_, r)| r.item == id)
            .ok_or("inventory item no longer available")?;
        let cmd = if row.count <= left {
            Command::DropStack
        } else if left == 1 {
            Command::DropSingle
        } else {
            Command::Drop
        };
        if menu.selected[Side::Player as usize] != index {
            menu.apply(&mut sim.world, Command::Select(Side::Player, index));
        }
        let mut result = menu.apply(&mut sim.world, cmd);
        if menu.quantity.is_some() {
            menu.apply(&mut sim.world, Command::Amount(left));
            result = menu.apply(&mut sim.world, Command::AmountOk);
        }
        if result.created.is_empty() {
            return Err("inventory refused drop".into());
        }
        for r in result.created {
            let item = sim.world.get(r).map_err(|e| e.to_string())?;
            item.rot = [0., 0., heading];
            left -= item.count;
            dropped.push(r);
        }
    }
    Ok(dropped)
}

fn inventory_action(
    world: &mut World,
    actor: Option<&str>,
    item: &str,
    drop_count: Option<u16>,
    book_only: bool,
    require_remains_equipped: bool,
) -> Result<(), String> {
    use nvf_play::{
        control::ControlLocks,
        script::{with_world, ScriptState},
        sim::SimState,
        PlayState,
    };

    let op = if drop_count.is_some() {
        "drop_item"
    } else if book_only || !require_remains_equipped {
        "use_item"
    } else {
        "equip_item"
    };
    if world
        .get_resource::<State<PlayState>>()
        .is_none_or(|s| *s.get() != PlayState::Playing)
        || world
            .get_resource::<ControlLocks>()
            .is_none_or(ControlLocks::any)
        || world
            .get_resource::<ActiveMenu>()
            .is_some_and(|m| m.0.is_some())
        || world
            .get_resource::<WaitMenu>()
            .is_some_and(WaitMenu::is_open)
        || world
            .get_resource::<OblivionSubmenuOverlay>()
            .is_some_and(|m| m.active.is_some())
    {
        return Err(format!("{op} requires active play with controls enabled"));
    }
    if !world.contains_resource::<ScriptState>() {
        return Err(format!("{op} requires live inventory input"));
    }
    world.resource_scope(|world, mut script: Mut<ScriptState>| {
        let rt = script.rt.as_mut().ok_or("inventory scripts unavailable")?;
        let g = &rt.game;
        if !g.is_oblivion()
            || g.loading
            || g.in_menu()
            || g.dialogue.is_some()
            || g.is_dead(FormId::PLAYER_REF)
            || g.is_out_cold(FormId::PLAYER_REF)
            || !g
                .player
                .oblivion
                .as_ref()
                .is_some_and(|ch| ch.health.is_finite() && ch.health > 0.)
            || g.player.controls_disabled.iter().any(|&v| v)
        {
            return Err(format!("{op} requires a live player with controls enabled"));
        }
        if let Some(raw_actor) = actor {
            let who = fnv_game::runner::resolve(g, raw_actor)?;
            if who != FormId::PLAYER_REF {
                return Err(if book_only {
                    format!("{op} (read) only supports the player")
                } else {
                    format!("{op} only supports the player")
                });
            }
        }
        let id = fnv_game::runner::resolve(g, item)?;
        let mut sim = world
            .get_resource_mut::<SimState>()
            .ok_or("inventory unavailable")?;
        if let Some(count) = drop_count {
            if sim.world.is_quest_item(id) {
                return Err("cannot drop a quest item".into());
            }
            // Observe any changes that predate this input separately, then
            // let the runtime detect the new refs and fire OnDrop once.
            with_world(rt, &mut sim, |rt| rt.player_action(|_| ()));
            let created = drop_inventory_item(&mut sim, id, i32::from(count))?;
            with_world(rt, &mut sim, |rt| rt.player_action(|_| ()));
            for r in created {
                world.write_message(nvf_play::RefChanged::new(r.0));
            }
            return Ok(());
        }
        if !crate::oblivion_menu::inventory::show_quest_items_allows_row(
            g.oblivion_scripts.show_quest_items_override,
            g.player.show_quest_items,
            sim.world.is_quest_item(id),
        ) {
            return Err("item hidden from Inventory".into());
        }
        let is_book = sim
            .forms
            .item(id)
            .is_some_and(|it| it.kind == fnv_sim::forms::ItemKind::Book);
        if is_book || book_only {
            if !is_book {
                return Err(format!("{id} is not a readable book"));
            }
            if g.data.book_enchantments.contains_key(&id) {
                return Err("enchanted scrolls require live cast_scroll input".into());
            }
            // Use the exact same live Inventory book consumer as human click
            // (`dispatch_inventory_item_action`), opening BookMenu and running OnEquip.
            return with_world(rt, &mut sim, |rt| {
                rt.player_action(|g| g.read_inventory_book(id))
            });
        }
        if !crate::oblivion_menu::equip_inventory_item(&mut sim, id, false)? {
            return Ok(());
        }
        // Observe the menu change before the next pilot step. The runtime
        // dispatches OnUnequip before OnEquip and snapshots script changes.
        with_world(rt, &mut sim, |rt| {
            rt.player_action(|g| {
                if !require_remains_equipped
                    || g.world
                        .inspect_inventory(FormId::PLAYER_REF)
                        .is_ok_and(|inv| inv.is_equipped(id))
                {
                    Ok(())
                } else {
                    Err("item did not remain equipped after inventory scripts".into())
                }
            })
        })
    })
}

fn arrest_choice(
    world: &mut World,
    choice: &str,
    progress: &mut MenuProgress,
) -> Option<Result<(), String>> {
    use crate::oblivion_functional_probe::button;
    use fnv_game::oblivion_systems::ArrestChoice;
    use nvf_play::{script::ScriptState, sim::SimState, PlayState};

    let choice = match choice {
        "pay_fine" => ArrestChoice::PayGold,
        "go_to_jail" => ArrestChoice::GoToJail,
        "resist" => ArrestChoice::ResistArrest,
        _ => return Some(Err("unknown arrest choice".into())),
    };
    let Some(rt) = world
        .get_resource::<ScriptState>()
        .and_then(|s| s.rt.as_ref())
    else {
        return Some(Err("arrest_choice requires live arrest menu input".into()));
    };
    let g = &rt.game;
    let bounty = g.oblivion_scripts.crime_gold;
    if !g.is_oblivion() || bounty <= 0 || g.oblivion_scripts.player_in_jail {
        return Some(Err("no active Oblivion arrest".into()));
    }
    // Allow the guard request and button layout to arrive on successive frames.
    if matches!(progress, MenuProgress::Ready) {
        *progress = MenuProgress::WaitingForArrest {
            frames: 0,
            guard: None,
        };
    }
    let MenuProgress::WaitingForArrest { frames, guard } = progress else {
        return Some(Err("invalid arrest input state".into()));
    };
    if *frames >= 120 {
        return Some(Err("no open guard arrest menu for arrest_choice".into()));
    }
    *frames += 1;
    let active = world
        .get_resource::<OblivionSubmenuOverlay>()
        .and_then(|o| o.active.as_ref());
    let Some(ActiveOblivionSubmenu::GuardArrest(ga)) = active else {
        return (active.is_some() || guard.is_some())
            .then(|| Err("arrest menu unavailable".into()));
    };
    if ga.resolved || ga.bounty != bounty || guard.is_some_and(|id| id != ga.guard) {
        return Some(Err("arrest changed before input".into()));
    }
    *guard = Some(ga.guard);
    let actor = ga.guard;
    if world
        .get_resource::<State<PlayState>>()
        .is_none_or(|s| *s.get() != PlayState::Menu)
    {
        return None;
    }
    let Some(sim) = world.get_resource::<SimState>() else {
        return Some(Err("arrest requires a live simulation".into()));
    };
    if !sim.present(actor.0) || g.is_dead(actor) {
        return Some(Err("arresting guard unavailable".into()));
    }
    if choice == ArrestChoice::PayGold
        && sim
            .world
            .peek(FormId::PLAYER_REF)
            .and_then(|p| p.inventory.as_ref())
            .map_or(0, |inv| inv.count(fnv_game::oblivion_scripts::GOLD_001))
            < bounty
    {
        return Some(Err(format!("insufficient gold to pay {bounty}g fine")));
    }
    if !button::<SubmenuAction>(
        world,
        |a| matches!(a, SubmenuAction::GuardArrestChoice(c) if *c == choice),
    ) {
        return None;
    }
    // The pointer observer runs synchronously. Do not retry a committed click.
    let g = &world.resource::<ScriptState>().rt.as_ref().unwrap().game;
    let applied = match choice {
        ArrestChoice::PayGold => g.oblivion_scripts.crime_gold == 0,
        ArrestChoice::GoToJail => {
            g.oblivion_scripts.player_in_jail && g.oblivion_scripts.crime_gold == 0
        }
        ArrestChoice::ResistArrest => g.combat_target_of(actor) == Some(FormId::PLAYER_REF),
        _ => false,
    };
    let closed = !matches!(
        world.resource::<OblivionSubmenuOverlay>().active,
        Some(ActiveOblivionSubmenu::GuardArrest(_))
    );
    Some(if closed && applied {
        Ok(())
    } else {
        Err("arrest choice was not applied".into())
    })
}

fn unique_trade_row<'a>(
    text: &str,
    names: impl Iterator<Item = (usize, &'a str)> + Clone,
) -> Result<usize, &'static str> {
    let key = |s: &str| s.split_whitespace().collect::<String>().to_lowercase();
    let wanted = key(text);
    if wanted.is_empty() {
        return Err("empty barter name");
    }
    let mut exact = names
        .clone()
        .filter(|(_, name)| name.eq_ignore_ascii_case(text));
    let mut folded = names.filter(|(_, name)| key(name) == wanted);
    let ambiguous = "ambiguous barter row; select a visible index";
    if let Some((idx, _)) = exact.next() {
        return exact.next().is_none().then_some(idx).ok_or(ambiguous);
    }
    let (idx, _) = folded
        .next()
        .ok_or("no eligible barter row with this name")?;
    folded.next().is_none().then_some(idx).ok_or(ambiguous)
}

impl MenuProgress {
    /// Keep this exact activation pending only when its next substantive
    /// action is travel. A requested pick or other UI action owns its input.
    pub fn begin_transit_activation(
        &mut self,
        game: &fnv_game::Game<'_>,
        door: FormId,
        by: &nvf_play::script::ByHand,
        tail: &[Action],
    ) -> bool {
        if !game.is_oblivion() || !game.world.placed.get(door).is_some_and(|r|
            r.teleport.is_some() && game.world.forms.sig(r.base) == Some(*b"DOOR"))
            || !matches!(by, nvf_play::script::ByHand::Default(a)
                if matches!(a.outcome, fnv_sim::world::Outcome::Locked { .. }))
            || !super::assisted_interact::transit_lock_can_open(game, door)
        {
            return false;
        }
        self.reserve_transit_lock(door, tail)
    }

    pub(super) fn reserve_transit_lock(&mut self, door: FormId, tail: &[Action]) -> bool {
        let next = tail.iter().find(|a| {
            !matches!(
                a,
                Action::Note { .. }
                    | Action::WaitFrames { .. }
                    | Action::DismissMessageBoxes { .. }
                    | Action::GetItemCount { .. }
                    | Action::GetQuest { .. }
                    | Action::GetRef { .. }
                    | Action::GetVar { .. }
                    | Action::GetGlobal { .. }
                    | Action::GetAv { .. }
                    | Action::GetDisabled { .. }
                    | Action::GetMenus { .. }
                    | Action::GetReputation { .. }
                    | Action::GetTagSkills { .. }
            )
        });
        if !matches!(self, Self::Ready)
            || !matches!(
                next,
                Some(
                    Action::MovePlayer { .. }
                        | Action::Talk { .. }
                        | Action::PlayerActivate { .. }
                )
            )
        {
            return false;
        }
        *self = Self::TransitLock { door, opened: None, inner: Box::default() };
        true
    }

    pub fn owns_transit_activation(&self) -> bool {
        matches!(self, Self::TransitLock { .. })
    }

    /// Begin live `LockpickMenu` ownership for a locked non-load occluder door
    /// (`T20` Cluster 20A, e.g., a locked display case occluding an item inside).
    pub fn begin_occluder_lockpick(
        &mut self,
        game: &fnv_game::Game<'_>,
        door: FormId,
        by: &nvf_play::script::ByHand,
    ) -> bool {
        if !matches!(self, Self::Ready)
            || !game.is_oblivion()
            || !game.world.placed.get(door).is_some_and(|r| {
                r.teleport.is_none() && game.world.forms.sig(r.base) == Some(*b"DOOR")
            })
            || !matches!(
                by,
                nvf_play::script::ByHand::Default(a)
                    if matches!(a.outcome, fnv_sim::world::Outcome::Locked { .. })
            )
            || !super::assisted_interact::transit_lock_can_open(game, door)
        {
            return false;
        }
        *self = Self::OccluderLock {
            door,
            opened: None,
            inner: Box::default(),
        };
        true
    }

    pub fn owns_occluder_lockpick(&self) -> Option<FormId> {
        match self {
            Self::OccluderLock { door, .. } => Some(*door),
            _ => None,
        }
    }

    /// Whether `Action::CloseMenus` should exit an open Bevy `LockpickScreen` via real
    /// `LockpickInput::CloseHelp` / `LockpickInput::Exit` rather than clearing `g.menu`
    /// out from under `PlayState::Menu` (`T20` Cluster 20C-1).
    pub fn close_lockpick_input(
        action: &Action,
        screen: Option<&nvf_play::lockpick::LockpickScreen>,
    ) -> bool {
        matches!(action, Action::CloseMenus { .. }) && screen.is_some_and(|s| s.0.is_some())
    }

    pub fn owns_lockpick_close(&self) -> bool {
        matches!(self, Self::ClosingLockpick { .. })
    }

    pub fn is_drinking(&self) -> bool {
        matches!(self, Self::Drinking { .. })
    }

    /// Whether `action` is a TES4 `Action::UseItem` eligible for live inventory execution
    /// (`read: Book(true)` always; bare `use_item` without observation reads, `label`, or
    /// `stopwatch` when an explicit navigation policy is active) (`T20` Cluster 20C-3).
    pub fn is_tes4_live_use_item(action: &Action, policy_active: bool) -> bool {
        match action {
            Action::UseItem {
                read: fnv_game::runner::UseItemRead::Book(true),
                ..
            } => true,
            Action::UseItem {
                read: fnv_game::runner::UseItemRead::Book(false),
                label: None,
                stopwatch: false,
                ..
            } => policy_active,
            Action::UseItem {
                read: fnv_game::runner::UseItemRead::Observations(obs),
                label: None,
                stopwatch: false,
                ..
            } => policy_active && obs.is_empty(),
            _ => false,
        }
    }
}

pub(super) fn same_transit_lock(door: FormId, opened: Option<u32>, live: (FormId, u32)) -> bool {
    live.0 == door && opened.is_none_or(|bits| bits == live.1)
}

fn poll_transit_lock(
    world: &mut World,
    door: FormId,
    opened: &mut Option<u32>,
    inner: &mut MenuProgress,
) -> Option<Result<(), String>> {
    let screen = world.get_resource::<nvf_play::lockpick::LockpickScreen>()
        .and_then(|s| s.0.as_ref());
    if let Some(s) = screen {
        if s.practice || s.oblivion.is_none()
            || !same_transit_lock(door, *opened, (s.reference, s.opened.to_bits()))
        {
            return Some(Err("transit lock session changed".into()));
        }
        opened.get_or_insert(s.opened.to_bits());
    } else if opened.is_some() && !matches!(inner, MenuProgress::Picking { .. }) {
        return Some(Err("transit lock closed before acquisition".into()));
    }
    if world.get_resource::<OblivionSubmenuOverlay>().is_some_and(|o| o.active.is_some()) {
        return None;
    }
    {
        let mut script = world.get_resource_mut::<nvf_play::script::ScriptState>()?;
        let game = &mut script.rt.as_mut()?.game;
        if !game.is_oblivion() || game.dialogue.is_some() || game.activate_menu.is_some() {
            return None;
        }
        if game.front_box_state().is_some_and(|s| s.waiting()) {
            if opened.is_some() {
                game.acknowledge_lockpick_notice();
            }
            return None;
        }
    }
    pick_lock(world, inner, 20)
}

impl MenuProgress {
    pub fn drink_result(&self) -> Option<Result<usize, String>> {
        match self {
            Self::Drinking { receipt, .. } => receipt.get().cloned(),
            _ => None,
        }
    }

    /// Evaluates live TES4 `Action::SneakActivate` readiness and dispatch,
    /// mirroring `nvf_play::activate` (`Action::Steal` -> `OpenPickpocket`).
    ///
    /// - `Ok(None)`: wait for `enforce_locks` to confirm `game.is_sneaking(PLAYER_REF)`.
    /// - `Ok(Some(true))`: pickpocketable living actor — caller must emit
    ///   `OpenPickpocket { victim: target.0 }` (never dialogue).
    /// - `Ok(Some(false))`: non-actor or `Refusal::NotAllowed` — caller uses
    ///   ordinary crouched activation.
    /// - `Err(msg)`: sneaking is locked, live crouch timed out (`> 2.0` s), or
    ///   `Refusal::CaughtBefore`.
    pub fn sneak_activate_dispatch(
        game: &mut fnv_game::Game<'_>,
        is_actor: bool,
        target: FormId,
        sneak_locked: bool,
        elapsed: f64,
    ) -> Result<Option<bool>, String> {
        if sneak_locked {
            return Err("sneak_activate refused: sneaking is locked".into());
        }
        if !game.is_sneaking(FormId::PLAYER_REF) {
            if elapsed > 2.0 {
                return Err("sneak_activate timed out waiting for live crouch state".into());
            }
            return Ok(None);
        }
        if !is_actor {
            return Ok(Some(false));
        }
        match game.pickpocket_refusal(target) {
            None => Ok(Some(true)),
            Some(fnv_game::pickpocket::Refusal::CaughtBefore) => {
                Err("sneak_activate refused: target already caught player pickpocketing".into())
            }
            Some(fnv_game::pickpocket::Refusal::NotAllowed) => Ok(Some(false)),
        }
    }

    /// Clicks the live `GuardArrest` overlay button (`PayGold` or `ResistArrest` only)
    /// when assisted Oblivion mode encounters an unanticipated guard arrest with no
    /// `ArrestChoice` step in the remaining chain (`T11` Cluster 11A-2).
    ///
    /// Mirrors [`arrest_choice`] strictly through the real `SubmenuAction::GuardArrestChoice`
    /// pointer observer — never mutates crime/combat state directly and never chooses `GoToJail`.
    ///
    /// Returns:
    /// - `None`: overlay, `PlayState::Menu`, or live button not ready yet (retry next frame).
    /// - `Some(Ok(()))`: live button clicked, arrest overlay closed, and real game outcome verified.
    /// - `Some(Err(msg))`: preconditions no longer hold or click did not apply.
    pub fn resolve_unanticipated_arrest(
        world: &mut World,
        choice: fnv_game::oblivion_systems::ArrestChoice,
    ) -> Option<Result<(), String>> {
        use crate::oblivion_functional_probe::button;
        use fnv_game::oblivion_systems::ArrestChoice;
        use nvf_play::{script::ScriptState, sim::SimState, PlayState};

        if !matches!(choice, ArrestChoice::PayGold | ArrestChoice::ResistArrest) {
            return Some(Err(
                "unanticipated arrest only supports PayGold or ResistArrest".into(),
            ));
        }
        let actor = {
            let Some(rt) = world
                .get_resource::<ScriptState>()
                .and_then(|s| s.rt.as_ref())
            else {
                return Some(Err("unanticipated arrest requires a live game".into()));
            };
            let g = &rt.game;
            let bounty = g.oblivion_scripts.crime_gold;
            if !g.is_oblivion() || bounty <= 0 || g.oblivion_scripts.player_in_jail {
                return Some(Err("no active Oblivion arrest".into()));
            }
            if g.is_dead(FormId::PLAYER_REF)
                || g.menu.is_some()
                || g.front_box().is_some()
                || g.dialogue.is_some()
            {
                return Some(Err("unanticipated arrest preconditions changed".into()));
            }
            let Some(ActiveOblivionSubmenu::GuardArrest(ga)) = world
                .get_resource::<OblivionSubmenuOverlay>()
                .and_then(|o| o.active.as_ref())
            else {
                return None;
            };
            if ga.resolved || ga.bounty != bounty {
                return Some(Err("arrest changed before input".into()));
            }
            if world
                .get_resource::<State<PlayState>>()
                .is_none_or(|s| *s.get() != PlayState::Menu)
            {
                return None;
            }
            let Some(sim) = world.get_resource::<SimState>() else {
                return Some(Err("arrest requires a live simulation".into()));
            };
            if !sim.present(ga.guard.0) || g.is_dead(ga.guard) {
                return Some(Err("arresting guard unavailable".into()));
            }
            if choice == ArrestChoice::PayGold
                && sim
                    .world
                    .peek(FormId::PLAYER_REF)
                    .and_then(|p| p.inventory.as_ref())
                    .map_or(0, |inv| inv.count(fnv_game::oblivion_scripts::GOLD_001))
                    < bounty
            {
                return Some(Err(format!("insufficient gold to pay {bounty}g fine")));
            }
            ga.guard
        };
        if !button::<SubmenuAction>(
            world,
            |a| matches!(a, SubmenuAction::GuardArrestChoice(c) if *c == choice),
        ) {
            return None;
        }
        // The pointer observer runs synchronously. Verify both real state change and overlay close.
        let Some(rt) = world
            .get_resource::<ScriptState>()
            .and_then(|s| s.rt.as_ref())
        else {
            return Some(Err("arrest game state lost after input".into()));
        };
        let g = &rt.game;
        let applied = match choice {
            ArrestChoice::PayGold => g.oblivion_scripts.crime_gold == 0,
            ArrestChoice::ResistArrest => g.combat_target_of(actor) == Some(FormId::PLAYER_REF),
            _ => false,
        };
        let closed = !matches!(
            world
                .get_resource::<OblivionSubmenuOverlay>()
                .and_then(|o| o.active.as_ref()),
            Some(ActiveOblivionSubmenu::GuardArrest(_))
        );
        Some(if closed && applied {
            Ok(())
        } else {
            Err("unanticipated arrest choice was not applied".into())
        })
    }
}

fn poll_drink(progress: &mut MenuProgress) -> Option<Result<(), String>> {
    match progress {
        MenuProgress::Drinking { receipt, polls } => {
            if let Some(out) = receipt.get() {
                return Some(out.clone().map(|_| ()));
            }
            *polls += 1;
            if *polls >= 120 {
                *progress = MenuProgress::Ready;
                Some(Err("drink confirmation timed out".into()))
            } else {
                None
            }
        }
        _ => Some(Err("another inventory operation is pending".into())),
    }
}

fn drive_tes4_use_item(
    world: &mut World,
    action: &Action,
    actor: Option<&str>,
    item: &str,
    progress: &mut MenuProgress,
) -> Option<Result<(), String>> {
    use fnv_sim::forms::ItemKind;
    use nvf_play::{control::ControlLocks, script::ScriptState, sim::SimState, PlayState};

    if is_tes4_book_read(action) {
        return Some(inventory_action(world, actor, item, None, true, true));
    }
    if matches!(progress, MenuProgress::Drinking { .. }) {
        return poll_drink(progress);
    }
    if !matches!(progress, MenuProgress::Ready) {
        return Some(Err("another inventory operation is pending".into()));
    }
    if world
        .get_resource::<State<PlayState>>()
        .is_none_or(|s| *s.get() != PlayState::Playing)
        || world
            .get_resource::<ControlLocks>()
            .is_none_or(ControlLocks::any)
        || world
            .get_resource::<ActiveMenu>()
            .is_some_and(|m| m.0.is_some())
        || world
            .get_resource::<WaitMenu>()
            .is_some_and(WaitMenu::is_open)
        || world
            .get_resource::<OblivionSubmenuOverlay>()
            .is_some_and(|m| m.active.is_some())
    {
        return Some(Err(
            "use_item requires active play with controls enabled".into(),
        ));
    }
    let resolved = (|| -> Result<(FormId, Option<ItemKind>), String> {
        let rt = world
            .get_resource::<ScriptState>()
            .and_then(|s| s.rt.as_ref())
            .ok_or("use_item requires live inventory input")?;
        let g = &rt.game;
        if !g.is_oblivion()
            || g.loading
            || g.in_menu()
            || g.dialogue.is_some()
            || g.is_dead(FormId::PLAYER_REF)
            || g.is_out_cold(FormId::PLAYER_REF)
            || !g
                .player
                .oblivion
                .as_ref()
                .is_some_and(|ch| ch.health.is_finite() && ch.health > 0.)
            || g.player.controls_disabled.iter().any(|&v| v)
        {
            return Err("use_item requires a live player with controls enabled".into());
        }
        if let Some(raw_actor) = actor {
            let who = fnv_game::runner::resolve(g, raw_actor)?;
            if who != FormId::PLAYER_REF {
                return Err("use_item only supports the player".into());
            }
        }
        let id = fnv_game::runner::resolve(g, item)?;
        let sim = world
            .get_resource::<SimState>()
            .ok_or("inventory unavailable")?;
        Ok((id, sim.forms.item(id).map(|it| it.kind)))
    })();
    let (id, kind) = match resolved {
        Ok(pair) => pair,
        Err(e) => return Some(Err(e)),
    };
    match kind {
        Some(ItemKind::Book) => Some(inventory_action(world, actor, item, None, true, true)),
        Some(ItemKind::Aid) => match crate::oblivion_magic::drink::queue(world, actor, item) {
            Ok(receipt) => {
                *progress = MenuProgress::Drinking { receipt, polls: 0 };
                None
            }
            Err(e) => Some(Err(e)),
        },
        Some(ItemKind::Weapon | ItemKind::Armor | ItemKind::Ammo | ItemKind::Light) => {
            Some(inventory_action(world, actor, item, None, false, false))
        }
        _ => Some(Err(format!("{id} is not a usable live inventory item"))),
    }
}

fn close_lockpick_menu(
    world: &mut World,
    progress: &mut MenuProgress,
) -> Option<Result<(), String>> {
    use nvf_play::lockpick::{LockpickInput, LockpickScreen};
    use nvf_play::script::ScriptState;

    if matches!(progress, MenuProgress::Ready) {
        *progress = MenuProgress::ClosingLockpick { frames: 0 };
    }
    let MenuProgress::ClosingLockpick { frames } = progress else {
        return Some(Err("invalid lockpick close state".into()));
    };
    *frames = frames.saturating_add(1);
    if *frames > 300 {
        *progress = MenuProgress::Ready;
        return Some(Err("LockpickMenu did not close".into()));
    }
    let screen_state = world
        .get_resource::<LockpickScreen>()
        .and_then(|s| s.0.as_ref())
        .map(|s| (s.help.is_some(), s.leaving.is_some()));
    if let Some((has_help, leaving)) = screen_state {
        if has_help {
            world.write_message(LockpickInput::CloseHelp);
        } else if !leaving {
            world.write_message(LockpickInput::Exit);
        }
        return None;
    }
    let notice = world
        .get_resource::<ScriptState>()
        .and_then(|s| s.rt.as_ref())
        .and_then(|rt| {
            let g = &rt.game;
            (g.menu == Some(fnv_game::game::menus::MESSAGE)
                || (g.menu.is_none() && g.front_box().is_some()))
            .then(|| tes4_close_menus_message(g.front_box_state()))
        });
    match notice {
        Some(Tes4CloseMenusMessage::WaitPressed) => None,
        Some(Tes4CloseMenusMessage::AnswerNotice(choice)) => {
            if world
                .get_resource_mut::<ScriptState>()
                .is_some_and(|mut s| s.answer(choice, "quest pilot"))
            {
                None
            } else {
                *progress = MenuProgress::Ready;
                Some(Err("TES4 message notice could not be answered".into()))
            }
        }
        Some(Tes4CloseMenusMessage::LeaveChoiceOpen) | None => {
            *progress = MenuProgress::Ready;
            Some(Ok(()))
        }
    }
}

/// None waits for the menu or its response. Never retry a committed purchase.
pub fn drive_menu(
    world: &mut World,
    action: &Action,
    progress: &mut MenuProgress,
) -> Option<Result<(), String>> {
    if let (Action::PlayerActivate { .. }, MenuProgress::TransitLock { door, opened, inner }) =
        (action, &mut *progress)
    {
        return poll_transit_lock(world, *door, opened, inner);
    }
    if let (
        Action::PlayerActivate { .. } | Action::Talk { .. },
        MenuProgress::OccluderLock {
            door,
            opened,
            inner,
        },
    ) = (action, &mut *progress)
    {
        return poll_transit_lock(world, *door, opened, inner);
    }
    if let Action::Consume { actor, item, .. } = action {
        return match progress {
            MenuProgress::Ready => {
                match crate::oblivion_magic::drink::queue(world, actor.as_deref(), item) {
                    Ok(receipt) => {
                        *progress = MenuProgress::Drinking { receipt, polls: 0 };
                        None
                    }
                    Err(e) => Some(Err(e)),
                }
            }
            MenuProgress::Drinking { .. } => poll_drink(progress),
            _ => Some(Err("another inventory operation is pending".into())),
        };
    }
    if let Action::UseItem { actor, item, .. } = action {
        if MenuProgress::is_tes4_live_use_item(action, true) {
            return drive_tes4_use_item(world, action, actor.as_deref(), item, progress);
        }
    }
    if let Action::BuySpell { spell, name } = action {
        return spell_service::drive(world, progress, spell.as_deref(), name.as_deref());
    }
    let result = drive_menu_step(world, action, progress);
    if matches!(result, Some(Err(_)))
        && matches!(action, Action::BuyItem { .. } | Action::SellItem { .. })
        && world
            .get_resource::<OblivionSubmenuOverlay>()
            .is_some_and(|overlay| matches!(overlay.active, Some(ActiveOblivionSubmenu::Barter(_))))
    {
        crate::oblivion_functional_probe::button::<SubmenuAction>(world, |a| {
            matches!(a, SubmenuAction::Close)
        });
    }
    result
}

fn resolve_container_item(world: &World, item: &str) -> Result<FormId, String> {
    if let Some(g) = world
        .get_resource::<nvf_play::script::ScriptState>()
        .and_then(|s| s.rt.as_ref())
        .map(|rt| &rt.game)
    {
        return fnv_game::runner::resolve(g, item);
    }
    if let Some(id) = world
        .get_resource::<nvf_play::sim::SimState>()
        .and_then(|sim| sim.forms.by_edid(item))
    {
        return Ok(id);
    }
    if let Some(id) = (item.starts_with("0x") || item.starts_with("0X"))
        .then(|| item.parse::<FormId>().ok())
        .flatten()
    {
        return Ok(id);
    }
    Err(format!("cannot resolve container item {item:?}"))
}

fn container_item_total_and_row(
    model: &nvf_play::menu::model::MenuModel,
    side: Side,
    item: FormId,
) -> (i64, Option<(usize, i32)>) {
    let mut total = 0_i64;
    let mut first = None;
    for (idx, row) in model.list(side).rows.iter().enumerate() {
        if row.item == item && !row.live && row.folder.is_none() && row.count > 0 {
            total += i64::from(row.count);
            if first.is_none() {
                first = Some((idx, row.count));
            }
        }
    }
    (total, first)
}

fn move_container_item(
    world: &mut World,
    item: &str,
    count: u16,
    side: Side,
    put: bool,
    progress: &mut MenuProgress,
) -> Option<Result<(), String>> {
    let op = if put { "put_item" } else { "pickpocket_item" };
    if count == 0 {
        return Some(Err(format!("{op} needs a positive count")));
    }
    let menu = world
        .get_resource::<ActiveMenu>()
        .and_then(|m| m.0.as_ref());

    if let MenuProgress::Moving {
        container,
        side: moving_side,
        item: moving_item,
        prev_total,
        expected_total,
        remaining,
        closing,
        put: moving_put,
        waiting_frames,
    } = progress
    {
        if *moving_side != side || *moving_put != put {
            return Some(Err(format!("{op} state mismatch")));
        }
        let Some(m) = menu else {
            return Some(if *closing {
                Ok(())
            } else if put {
                Err("container closed before put_item completed".into())
            } else {
                Err("pickpocket menu closed (caught or interrupted)".into())
            });
        };
        if !matches!(m.mode, Mode::Container(c) if c == *container) {
            return Some(Err("container changed".into()));
        }
        if *closing {
            *waiting_frames = waiting_frames.saturating_add(1);
            return (*waiting_frames > 30)
                .then(|| Err(format!("container menu did not close after {op}")));
        }
        let (now_total, first_row) = container_item_total_and_row(m, side, *moving_item);
        if now_total == *prev_total {
            *waiting_frames = waiting_frames.saturating_add(1);
            return (*waiting_frames > 30)
                .then(|| Err(format!("container transfer was not applied for {op}")));
        }
        if now_total != *expected_total {
            return Some(Err(format!(
                "{op} moved unexpected quantity (expected {expected_total} left, saw {now_total})"
            )));
        }
        if *remaining == 0 {
            *closing = true;
            *waiting_frames = 0;
            world.write_message(MenuInput(Command::Close));
            return None;
        }
        let Some((row_idx, row_count)) = first_row else {
            return Some(Err(format!("{op} item no longer available in container menu")));
        };
        let can_stack = m.steal.is_none() && i64::from(row_count) <= i64::from(*remaining);
        let step = if can_stack { row_count as u32 } else { 1 };
        let cmd = if can_stack {
            Command::Stack
        } else {
            Command::OneSingle
        };
        *prev_total = now_total;
        *expected_total = now_total - i64::from(step);
        *remaining -= step;
        *waiting_frames = 0;
        world.write_message(MenuInput(Command::Hover(side, row_idx)));
        world.write_message(MenuInput(cmd));
        return None;
    }

    let Some((m, container)) = menu.and_then(|m| match m.mode {
        Mode::Container(id) => Some((m, id)),
        _ => None,
    }) else {
        let now = world
            .get_resource::<Time<Real>>()
            .map_or(0., Time::elapsed_secs_f64);
        if let MenuProgress::WaitingForContainer(start) = progress {
            if now - *start >= 2.0 {
                return Some(Err(format!("no open ContainerMenu for {op}")));
            }
        } else {
            *progress = MenuProgress::WaitingForContainer(now);
        }
        return None;
    };
    if !put && m.steal.is_none() {
        return Some(Err(
            "pickpocket_item requires an open pickpocket ContainerMenu".into(),
        ));
    }
    if m.quantity.is_some() {
        return Some(Err(format!("quantity prompt open during {op}")));
    }
    if m.transfer_off {
        return Some(Err(format!("container transfer disabled during {op}")));
    }
    let id = match resolve_container_item(world, item) {
        Ok(id) => id,
        Err(e) => return Some(Err(e)),
    };
    let (available, first_row) = container_item_total_and_row(m, side, id);
    if available < i64::from(count) {
        return Some(Err(format!(
            "insufficient {item} in container menu for {op} (have {available}, need {count})"
        )));
    }
    let Some((row_idx, row_count)) = first_row else {
        return Some(Err(format!("{item} not listed in container menu for {op}")));
    };
    let can_stack = m.steal.is_none() && i64::from(row_count) <= i64::from(count);
    let step = if can_stack { row_count as u32 } else { 1 };
    let cmd = if can_stack {
        Command::Stack
    } else {
        Command::OneSingle
    };
    *progress = MenuProgress::Moving {
        container,
        side,
        item: id,
        prev_total: available,
        expected_total: available - i64::from(step),
        remaining: u32::from(count) - step,
        closing: false,
        put,
        waiting_frames: 0,
    };
    world.write_message(MenuInput(Command::Hover(side, row_idx)));
    world.write_message(MenuInput(cmd));
    None
}

fn drive_menu_step(
    world: &mut World,
    action: &Action,
    progress: &mut MenuProgress,
) -> Option<Result<(), String>> {
    match action {
        Action::CloseMenus { .. } => {
            if close_barter_input(action, world.get_resource::<OblivionSubmenuOverlay>()) {
                if !crate::oblivion_functional_probe::button::<SubmenuAction>(world, |a| {
                    matches!(a, SubmenuAction::Close)
                }) {
                    return None;
                }
                return Some(
                    if close_barter_input(action, world.get_resource::<OblivionSubmenuOverlay>()) {
                        Err("barter exit was not applied".into())
                    } else {
                        Ok(())
                    },
                );
            }
            if matches!(progress, MenuProgress::ClosingLockpick { .. })
                || MenuProgress::close_lockpick_input(
                    action,
                    world.get_resource::<nvf_play::lockpick::LockpickScreen>(),
                )
            {
                return close_lockpick_menu(world, progress);
            }
            Some(Err("no dialogue barter service".into()))
        }
        Action::ArrestChoice { choice } => arrest_choice(world, choice, progress),
        Action::EquipItem { item } => Some(inventory_action(world, None, item, None, false, true)),
        Action::UnequipItem { .. } => Some(Err("unequip_item is headless only".into())),
        Action::DropItem { item, count } => {
            Some(inventory_action(world, None, item, Some(*count), false, true))
        }
        Action::Persuade {
            target_disposition,
            max_rounds,
            allow_bribe,
        } => persuade(
            world,
            progress,
            *target_disposition,
            max_rounds.unwrap_or(4).min(12),
            *allow_bribe,
        ),
        Action::SaveGame { name } => checkpoint(world, name.as_deref(), progress),
        Action::PickLock { max_attempts } => pick_lock(world, progress, max_attempts.unwrap_or(20)),
        Action::PutItem { item, count } => {
            move_container_item(world, item, *count, Side::Player, true, progress)
        }
        Action::PickpocketItem { item, count } => {
            move_container_item(world, item, *count, Side::Container, false, progress)
        }
        Action::TakeAll {} => {
            let menu = world
                .get_resource::<ActiveMenu>()
                .and_then(|m| m.0.as_ref());
            if let MenuProgress::Taking(id) = progress {
                let Some(m) = menu else { return Some(Ok(())) };
                if !matches!(m.mode, Mode::Container(c) if c == *id) {
                    return Some(Err("container changed".into()));
                }
                if !m.confirming_take_all() {
                    return Some(if m.list(Side::Container).rows.is_empty() {
                        Ok(())
                    } else {
                        Err("take all left items in the container".into())
                    });
                }
            }
            let Some((m, id)) = menu.and_then(|m| match m.mode {
                Mode::Container(id) => Some((m, id)),
                _ => None,
            }) else {
                // [design] Give a just-activated reference two real seconds to open.
                let now = world
                    .get_resource::<Time<Real>>()
                    .map_or(0., Time::elapsed_secs_f64);
                if let MenuProgress::WaitingForContainer(start) = progress {
                    if now - *start >= 2.0 {
                        return Some(Err("no open ContainerMenu for take_all".into()));
                    }
                } else {
                    *progress = MenuProgress::WaitingForContainer(now);
                }
                return None;
            };
            if m.steal.is_some() {
                return Some(Err("take all unavailable while stealing".into()));
            }
            *progress = MenuProgress::Taking(id);
            world.write_message(MenuInput(Command::TakeAll));
            None
        }
        Action::ConfirmSleep { hours } => {
            let menu = world.get_resource::<WaitMenu>().and_then(|m| m.0.as_ref());
            if matches!(progress, MenuProgress::Sleeping) {
                return match menu {
                    None => Some(Ok(())),
                    Some(m) if m.sleep && m.passing.is_some() => None,
                    _ => Some(Err("sleep not accepted".into())),
                };
            }
            let m = menu?;
            if !m.sleep || m.passing.is_some() {
                return Some(Err("expected an open bed confirmation".into()));
            }
            let hours = hours.unwrap_or(1);
            if !(1..=rest::MAX_HOURS).contains(&hours) {
                return Some(Err("invalid sleep duration".into()));
            }
            world.write_message(WaitInput(rest::Command::Hours(hours)));
            world.write_message(WaitInput(rest::Command::Accept));
            *progress = MenuProgress::Sleeping;
            None
        }
        Action::BuyItem { item, name, index }
        | Action::SellItem {
            item, name, index, ..
        } => {
            let buy = matches!(action, Action::BuyItem { .. });
            let requested = match action {
                Action::SellItem { count, .. } => count.unwrap_or(1),
                _ => 1,
            };
            if requested == 0 {
                return Some(Err("trade count must be positive".into()));
            }
            use crate::oblivion_functional_probe::button;
            use crate::oblivion_menu::barter_model::{live_rows, BarterPricingContext};
            use nvf_play::sim::SimState;
            let Some(ActiveOblivionSubmenu::Barter(b)) = world
                .get_resource::<OblivionSubmenuOverlay>()
                .and_then(|overlay| overlay.active.as_ref())
            else {
                return request_barter(world, progress);
            };
            if matches!(progress, MenuProgress::OpeningBarter(actor) | MenuProgress::Trading {actor,..} if *actor != b.actor)
            {
                return Some(Err("barter speaker changed".into()));
            }
            if b.buy_tab != buy {
                button::<SubmenuAction>(
                    world,
                    |a| matches!(a, SubmenuAction::BarterTab(tab) if *tab == buy),
                );
                return None;
            }
            let sim = world.get_resource::<SimState>()?;
            // Row order and keys are independent of the quote. The click handler
            // recalculates the live quote, checks funds and validates the key.
            let game = world
                .get_resource::<nvf_play::script::ScriptState>()
                .and_then(|sc| sc.rt.as_ref())
                .map(|rt| &rt.game);
            let gmst = world
                .get_resource::<crate::oblivion_gmsts::OblivionGmsts>()
                .and_then(|g| g.table())
                .unwrap_or_else(|| crate::oblivion_gmsts::canonical_default_table());
            let ctx = BarterPricingContext {
                player_mercantile: game
                    .and_then(|g| g.player.oblivion.as_ref())
                    .map_or(25, |o| {
                        o.skill(fnv_game::oblivion_rpg::OblivionSkill::Mercantile)
                    }),
                merchant_mercantile: b.merchant_mercantile,
                merchant_luck: b.merchant_luck,
                disposition: b.disposition,
                haggle_slider: b.haggle_slider,
                merchant_gold_cap: b.merchant_gold_cap,
            };
            let rows = live_rows(sim, buy, b.actor, ctx, gmst, game);
            let names = rows
                .iter()
                .enumerate()
                .map(|(idx, r)| (idx, r.item.name.as_str()));
            let selection = match (item, name, index) {
                (None, None, Some(idx)) => Ok(*idx),
                (Some(text), None, None) => match sim.forms.by_edid(text).or_else(|| {
                    (text.starts_with("0x") || text.starts_with("0X"))
                        .then(|| text.parse::<FormId>().ok()).flatten()
                }) {
                    Some(id) => {
                        let mut hits = rows.iter().enumerate().filter(|(_, r)| r.key.base_id == id);
                        match (hits.next(), hits.next()) {
                            (Some((idx, _)), None) => Ok(idx),
                            (None, _) if !buy => {
                                let carried = sim.world.peek(FormId::PLAYER_REF)
                                    .and_then(|r| r.inventory.as_ref())
                                    .map_or(0, |inv| inv.count(id));
                                return Some(Err(format!(
                                    "no eligible player sell row for {text} (carried {carried})"
                                )));
                            }
                            (None, _) => Err("item absent from eligible barter stock"),
                            _ => Err("ambiguous item stacks; select a visible index"),
                        }
                    }
                    None => unique_trade_row(text, names),
                },
                (None, Some(text), None) => unique_trade_row(text, names),
                _ => Err("specify exactly one barter item, name or index"),
            };
            let i = match selection {
                Ok(i) => i,
                Err(reason) => return Some(Err(reason.into())),
            };
            let Some(row) = rows.get(i) else {
                return Some(Err("barter row index out of range".into()));
            };
            let remaining = match progress {
                MenuProgress::Trading {
                    key,
                    actor,
                    remaining,
                } if *actor == b.actor && *key == row.key => *remaining,
                MenuProgress::Trading { .. } => {
                    return Some(Err("barter stock or actor changed".into()))
                }
                _ => requested,
            };
            if row.count < i32::from(remaining) {
                return Some(Err("insufficient barter quantity".into()));
            }
            *progress = MenuProgress::Trading {
                key: row.key.clone(),
                actor: b.actor,
                remaining,
            };
            if b.selected_key.as_ref() != Some(&row.key) {
                // Walk the visible rows toward an off-screen item, one click per frame.
                let selected = b.selected;
                let mut controls =
                    world.query::<(&SubmenuAction, &ComputedNode, &InheritedVisibility)>();
                let nearest = controls
                    .iter(world)
                    .filter_map(|(a, node, visible)| {
                        let SubmenuAction::BarterSelect(n) = *a else {
                            return None;
                        };
                        (visible.get()
                            && node.size().min_element() > 0.
                            && (n == i || n.abs_diff(i) < selected.abs_diff(i)))
                        .then_some(n)
                    })
                    .min_by_key(|n| n.abs_diff(i));
                let Some(nearest) = nearest else {
                    // The selected row can already be the last rendered
                    // slot. Re-clicking it never advances the viewport.
                    // Scroll through the same input as the native list,
                    // then resolve and click the visible row next frame.
                    use bevy::input::mouse::{MouseScrollUnit, MouseWheel};
                    let window = world.query_filtered::<Entity, With<bevy::window::PrimaryWindow>>()
                        .iter(world).next()?;
                    world.write_message(MouseWheel {
                        unit: MouseScrollUnit::Line,
                        phase: bevy::input::touch::TouchPhase::Moved,
                        x: 0.,
                        y: if i > selected { -1. } else { 1. }, window,
                    });
                    return None;
                };
                button::<SubmenuAction>(
                    world,
                    |a| matches!(a, SubmenuAction::BarterSelect(n) if *n == nearest),
                );
                return None;
            }
            let id = row.key.base_id;
            let count = |w: &mut World| {
                w.resource_mut::<SimState>()
                    .world
                    .item_count(FormId::PLAYER_REF, id)
                    .ok()
            };
            let before = count(world)?;
            if !button::<SubmenuAction>(world, |a| matches!(a, SubmenuAction::BarterTransact)) {
                return None;
            }
            if count(world) != before.checked_add(if buy { 1 } else { -1 }) {
                return Some(Err("merchant did not complete the trade".into()));
            }
            if remaining > 1 {
                if let MenuProgress::Trading { remaining, .. } = progress {
                    *remaining -= 1;
                }
                return None;
            }
            Some(Ok(()))
        }
        _ => Some(Err("not a menu input".into())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn equip104_live_unequip_is_not_an_inventory_toggle() {
        let mut world = World::new();
        let action = Action::UnequipItem { item: "Vest".into() };
        assert!(menu_input_for_game(&action, true));
        assert_eq!(
            drive_menu(&mut world, &action, &mut MenuProgress::default()),
            Some(Err("unequip_item is headless only".into()))
        );
        assert!(menu_input_for_game(&Action::EquipItem { item: "Vest".into() }, true));
    }

    #[test]
    fn t14_closed_menus_report_errors() {
        let mut world = World::new();
        world.insert_resource(Time::<Real>::default());
        let mut progress = MenuProgress::default();
        let action = Action::TakeAll {};
        assert!(drive_menu(&mut world, &action, &mut progress).is_none());
        world
            .resource_mut::<Time<Real>>()
            .advance_by(std::time::Duration::from_secs(2));
        assert_eq!(
            drive_menu(&mut world, &action, &mut progress),
            Some(Err("no open ContainerMenu for take_all".into()))
        );
    }

    #[test]
    fn t14_checkpoint_routes_once_and_waits_for_matching_writer_result() {
        use nvf_play::save::{SaveConfig, SaveDone, SaveRequest};
        let mut app = App::new();
        let dir = std::env::temp_dir().join("synthetic-home").join("saves");
        app.insert_resource(SaveConfig::with_dir(Some(dir.clone())))
            .add_message::<SaveRequest>()
            .add_message::<SaveDone>();
        let world = app.world_mut();
        for name in ["../escape", "CON", "autosave", "alias.nvfsave", "a:b", ""] {
            assert!(matches!(
                checkpoint(world, Some(name), &mut MenuProgress::default()),
                Some(Err(_))
            ));
        }
        assert!(world.resource::<Messages<SaveRequest>>().is_empty());
        for (name, expected) in [
            (None, Ok(())),
            (Some("Chapter 2"), Err("write refused".to_string())),
        ] {
            let path = fnv_save::path_of(&dir, name.unwrap_or("pilot-checkpoint")).unwrap();
            let mut progress = MenuProgress::default();
            world.write_message(SaveDone {
                path: path.clone(),
                result: Ok(()),
            });
            assert!(checkpoint(world, name, &mut progress).is_none());
            world.write_message(SaveDone {
                path: dir.join("other.nvfsave"),
                result: Ok(()),
            });
            assert!(checkpoint(world, name, &mut progress).is_none());
            let requests = world
                .resource_mut::<Messages<SaveRequest>>()
                .drain()
                .collect::<Vec<_>>();
            assert_eq!(requests.len(), 1);
            assert_eq!(requests[0].kind, fnv_save::SaveKind::Manual);
            assert_eq!(
                world
                    .resource::<SaveConfig>()
                    .path_of(&requests[0].name)
                    .unwrap(),
                path
            );
            world.write_message(SaveDone {
                path,
                result: expected.clone(),
            });
            assert_eq!(checkpoint(world, name, &mut progress), Some(expected));
        }
    }

    #[test]
    fn t330_bed_confirmation_drives_live_wait_input() {
        for (json, expected) in [
            (r#"{"op":"confirm_sleep"}"#, 1),
            (r#"{"op":"confirm_sleep","hours":4}"#, 4),
        ] {
            let action: Action = serde_json::from_str(json).unwrap();
            let mut app = App::new();
            app.insert_resource(WaitMenu(Some(rest::Model::open(true))))
                .init_resource::<NextState<nvf_play::PlayState>>()
                .add_message::<WaitInput>()
                .add_systems(Update, nvf_play::wait::apply);
            let mut progress = MenuProgress::default();
            assert!(drive_menu(app.world_mut(), &action, &mut progress).is_none());
            app.update();
            let model = app.world().resource::<WaitMenu>().0.as_ref().unwrap();
            assert!(model.sleep);
            assert_eq!(model.passing.as_ref().unwrap().asked, expected);
            assert!(drive_menu(app.world_mut(), &action, &mut progress).is_none());
        }
    }

    #[test]
    fn t330_take_all_dispatches_to_an_open_container() {
        use crate::test_fixtures::{base, placed};
        use fnv_sim::forms::{ActorBase, BaseData, FormStore};
        use fnv_sim::refs::RefTable;
        let actor = FormId(28);
        let mut forms = FormStore::default();
        for id in [FormId::PLAYER_BASE, actor] {
            forms.bases.insert(
                id,
                base(
                    id.0,
                    Some("Test"),
                    BaseData::Actor(ActorBase {
                        entries: vec![],
                        attributes: None,
                    }),
                ),
            );
        }
        let mut refs = RefTable::default();
        let container = FormId(35);
        refs.refs.insert(container, placed(container.0, actor.0, 6));
        let mut sim = fnv_sim::World::new(&forms, &refs, Default::default());
        let model = nvf_play::menu::model::MenuModel::open_container(&mut sim, container).unwrap();
        let mut app = App::new();
        app.insert_resource(ActiveMenu(Some(model)))
            .add_message::<MenuInput>();
        let action: Action = serde_json::from_str(r#"{"op":"take_all"}"#).unwrap();
        assert!(drive_menu(app.world_mut(), &action, &mut MenuProgress::default()).is_none());
        let mut events = app.world_mut().resource_mut::<Messages<MenuInput>>();
        assert!(matches!(
            events.drain().next(),
            Some(MenuInput(Command::TakeAll))
        ));
    }
    #[test]
    fn t330_buy_uses_live_barter_observer() {
        use crate::oblivion_menu::{
            live_submenus::{self, BarterLive},
            OblivionMenuCache,
        };
        use crate::test_fixtures::{base, item, placed};
        use bevy::ecs::system::RunSystemOnce;
        use fnv_game::oblivion_scripts::GOLD_001;
        use fnv_sim::forms::{ActorBase, BaseData, FormStore, ItemKind};
        use fnv_sim::refs::RefTable;
        use nvf_play::sim::SimState;
        let merchant = FormId(51);
        let stock = FormId(52);
        let mut forms = FormStore::default();
        for id in [FormId::PLAYER_BASE, FormId(55)] {
            forms.bases.insert(
                id,
                base(
                    id.0,
                    Some("Vendor"),
                    BaseData::Actor(ActorBase {
                        entries: vec![],
                        attributes: None,
                    }),
                ),
            );
        }
        forms
            .bases
            .insert(stock, base(stock.0, Some("Mariposa"), item(ItemKind::Misc)));
        forms.edids.insert("sample".into(), stock);
        forms.bases.insert(
            GOLD_001,
            base(GOLD_001.0, Some("Coin"), item(ItemKind::Misc)),
        );
        let mut refs = RefTable::default();
        refs.refs.insert(merchant, placed(merchant.0, 55, 6));
        let forms = Box::leak(Box::new(forms));
        let refs = Box::leak(Box::new(refs));
        let mut sim = fnv_sim::World::new(forms, refs, Default::default());
        sim.add_item(merchant, stock, 3).unwrap();
        sim.add_item(FormId::PLAYER_REF, GOLD_001, 5000).unwrap();
        let mut app = App::new();
        live_submenus::install(&mut app);
        app.init_resource::<UiScale>()
            .init_resource::<nvf_play::dialogue_menu::DialogueMenu>()
            .init_resource::<OblivionMenuCache>()
            .add_message::<nvf_play::ui_sounds::PlayOblivionUiSfx>()
            .insert_resource(SimState {
                forms,
                refs,
                world: sim,
            });
        let w = app.world_mut();
        w.resource_mut::<OblivionSubmenuOverlay>().active =
            Some(ActiveOblivionSubmenu::Barter(BarterLive {
                actor: merchant,
                dialogue_owned: false,
                merchant_name: String::new(),
                merchant_gold_cap: 200,
                merchant_mercantile: 10,
                merchant_luck: 10,
                buy_tab: true,
                haggle_slider: 0,
                selected: 0,
                selected_key: None,
                disposition: 90,
                status: None,
            }));
        let camera = w
            .spawn(bevy::camera::RenderTarget::None {
                size: UVec2::splat(64),
            })
            .id();
        let buttons = [
            SubmenuAction::BarterSelect(0),
            SubmenuAction::BarterTransact,
        ]
        .map(|action| {
            w.spawn((
                Node::default(),
                action,
                UiTargetCamera(camera),
                InheritedVisibility::VISIBLE,
            ))
            .id()
        });
        w.run_system_once(bevy::ui::update::propagate_ui_target_cameras)
            .unwrap();
        for id in buttons {
            let target = w
                .get::<bevy::app::Propagate<ComputedUiTargetCamera>>(id)
                .unwrap()
                .0;
            w.entity_mut(id).insert(target);
            w.get_mut::<ComputedNode>(id).unwrap().size = Vec2::splat(20.);
        }
        for json in [
            r#"{"op":"buy_item","item":"Sample"}"#,
            r#"{"op":"buy_item","name":"Mariposa"}"#,
            r#"{"op":"buy_item","index":0}"#,
        ] {
            let op = serde_json::from_str(json).unwrap();
            let mut progress = MenuProgress::default();
            let result = (0..3).find_map(|_| drive_menu(w, &op, &mut progress));
            assert_eq!(result, Some(Ok(())));
        }
        let mut sim = w.resource_mut::<SimState>();
        assert_eq!(sim.world.item_count(FormId::PLAYER_REF, stock).unwrap(), 3);
        assert_eq!(sim.world.item_count(merchant, stock).unwrap(), 0);
        assert!(sim.world.item_count(FormId::PLAYER_REF, GOLD_001).unwrap() < 5000);
    }

    fn pump_menu(world: &mut World) {
        let cmds: Vec<Command> = world
            .resource_mut::<Messages<MenuInput>>()
            .drain()
            .map(|m| m.0)
            .collect();
        let mut close = false;
        world.resource_scope(|world, mut active: Mut<ActiveMenu>| {
            let Some(model) = active.0.as_mut() else {
                return;
            };
            let mut sim = world.resource_mut::<nvf_play::sim::SimState>();
            for cmd in cmds {
                let applied = model.apply(&mut sim.world, cmd);
                if applied.close {
                    close = true;
                    break;
                }
            }
        });
        if close {
            world.resource_mut::<ActiveMenu>().0 = None;
        }
    }

    #[test]
    fn phase3a_put_item_and_pickpocket_item_drive_live_container_menu() {
        use crate::test_fixtures::{base, item, placed};
        use fnv_sim::forms::{ActorBase, BaseData, FormStore, ItemKind};
        use fnv_sim::refs::RefTable;
        use nvf_play::menu::model::{MenuModel, Steal};
        use nvf_play::sim::SimState;

        let container_base = FormId(71);
        let container_ref = FormId(72);
        let token = FormId(73);
        let mut forms = FormStore::default();
        for id in [FormId::PLAYER_BASE, container_base] {
            forms.bases.insert(
                id,
                base(
                    id.0,
                    Some("Actor"),
                    BaseData::Actor(ActorBase {
                        entries: vec![],
                        attributes: None,
                    }),
                ),
            );
        }
        forms
            .bases
            .insert(token, base(token.0, Some("Token"), item(ItemKind::Misc)));
        forms.edids.insert("token".into(), token);
        let mut refs = RefTable::default();
        refs.refs
            .insert(container_ref, placed(container_ref.0, container_base.0, 6));
        let forms = Box::leak(Box::new(forms));
        let refs = Box::leak(Box::new(refs));

        // Routing predicates: legacy omitted-policy stays false; active TES4 policy routes live.
        let put_op = Action::PutItem {
            item: "token".into(),
            count: 3,
        };
        let pick_op = Action::PickpocketItem {
            item: "token".into(),
            count: 2,
        };
        assert!(!menu_input_for_game(&put_op, true));
        assert!(!menu_input_for_policy(&put_op, true, false));
        assert!(menu_input_for_policy(&put_op, true, true));
        assert!(!menu_input_for_policy(&put_op, false, true));
        assert!(!menu_input_for_game(&pick_op, true));
        assert!(!menu_input_for_policy(&pick_op, true, false));
        assert!(menu_input_for_policy(&pick_op, true, true));
        assert!(!menu_input_for_policy(&pick_op, false, true));

        // PutItem partial stack (3 of 5) closes container cleanly.
        let mut sim = fnv_sim::World::new(forms, refs, Default::default());
        sim.add_item(FormId::PLAYER_REF, token, 5).unwrap();
        let model = MenuModel::open_container(&mut sim, container_ref).unwrap();
        let mut app = App::new();
        app.insert_resource(ActiveMenu(Some(model)))
            .insert_resource(SimState {
                forms,
                refs,
                world: sim,
            })
            .add_message::<MenuInput>();
        let w = app.world_mut();
        assert!(drive_menu(
            w,
            &Action::PutItem {
                item: "token".into(),
                count: 0,
            },
            &mut MenuProgress::default()
        )
        .unwrap()
        .is_err());

        let mut progress = MenuProgress::default();
        let res = (0..10).find_map(|_| {
            let out = drive_menu(w, &put_op, &mut progress);
            pump_menu(w);
            out
        });
        assert_eq!(res, Some(Ok(())));
        assert!(w.resource::<ActiveMenu>().0.is_none());
        let mut sim = w.resource_mut::<SimState>();
        assert_eq!(sim.world.item_count(FormId::PLAYER_REF, token).unwrap(), 2);
        assert_eq!(sim.world.item_count(container_ref, token).unwrap(), 3);
        drop(sim);

        // PickpocketItem refuses a non-steal container menu.
        let mut sim = fnv_sim::World::new(forms, refs, Default::default());
        sim.add_item(container_ref, token, 3).unwrap();
        let model = MenuModel::open_container(&mut sim, container_ref).unwrap();
        w.insert_resource(ActiveMenu(Some(model)));
        w.insert_resource(SimState {
            forms,
            refs,
            world: sim,
        });
        assert!(matches!(
            drive_menu(w, &pick_op, &mut MenuProgress::default()),
            Some(Err(msg)) if msg.contains("pickpocket")
        ));

        // PickpocketItem fails cleanly when caught (0% roll closes menu).
        w.resource_mut::<ActiveMenu>().0.as_mut().unwrap().steal = Some(Steal::new(
            container_ref,
            fnv_game::pickpocket::Rules {
                min_chance: 0.0,
                max_chance: 0.0,
                ..Default::default()
            },
            0.0,
            0.0,
            7,
        ));
        let mut progress = MenuProgress::default();
        let caught = (0..5).find_map(|_| {
            let out = drive_menu(w, &pick_op, &mut progress);
            pump_menu(w);
            out
        });
        assert!(matches!(caught, Some(Err(msg)) if msg.contains("caught")));
        assert!(w.resource::<ActiveMenu>().0.is_none());

        // PickpocketItem succeeds on a steal container menu (100% roll) and closes.
        let mut sim = fnv_sim::World::new(forms, refs, Default::default());
        sim.add_item(container_ref, token, 3).unwrap();
        let mut model = MenuModel::open_container(&mut sim, container_ref).unwrap();
        model.steal = Some(Steal::new(
            container_ref,
            fnv_game::pickpocket::Rules {
                min_chance: 100.0,
                max_chance: 100.0,
                ..Default::default()
            },
            0.0,
            0.0,
            7,
        ));
        w.insert_resource(ActiveMenu(Some(model)));
        w.insert_resource(SimState {
            forms,
            refs,
            world: sim,
        });
        let mut progress = MenuProgress::default();
        let res = (0..10).find_map(|_| {
            let out = drive_menu(w, &pick_op, &mut progress);
            pump_menu(w);
            out
        });
        assert_eq!(res, Some(Ok(())));
        assert!(w.resource::<ActiveMenu>().0.is_none());
        let mut sim = w.resource_mut::<SimState>();
        assert_eq!(sim.world.item_count(FormId::PLAYER_REF, token).unwrap(), 2);
        assert_eq!(sim.world.item_count(container_ref, token).unwrap(), 1);
    }

    #[test]
    fn phase3a_v2_wait_talk_dismisses_only_unawaited_tes4_single_ok_notice() {
        let wait_talk = [Action::WaitTalk {
            max_frames: 60,
            start: false,
            label: None,
        }];
        let choose = [Action::Choose {
            topic: None,
            prompt: None,
            index: Some(0),
            max_frames: 60,
            label: None,
        }];
        let end_talk = [Action::EndTalk {}];

        let ok_dialogue = ModalBoxState {
            message_open: true,
            box_waiting: true,
            single_notice: true,
            dialogue_open: true,
            overlay_active: false,
            is_oblivion: true,
            in_walk_phase: false,
            supervised_journal: false,
        };
        assert!(box_auto_dismissible(&wait_talk, ok_dialogue, false));
        assert!(!box_auto_dismissible(&wait_talk, ok_dialogue, true));
        assert!(!box_auto_dismissible(&choose, ok_dialogue, false));
        assert!(!box_auto_dismissible(&end_talk, ok_dialogue, false));
        assert!(!box_auto_dismissible(
            &wait_talk,
            ModalBoxState {
                single_notice: false,
                ..ok_dialogue
            },
            false
        ));
        assert!(!box_auto_dismissible(
            &wait_talk,
            ModalBoxState {
                overlay_active: true,
                ..ok_dialogue
            },
            false
        ));
        assert!(!box_auto_dismissible(
            &wait_talk,
            ModalBoxState {
                is_oblivion: false,
                ..ok_dialogue
            },
            false
        ));
    }

    #[test]
    fn wave1_t02_sneak_activate_dispatch_waits_for_crouch_and_routes_pickpocket() {
        use crate::same_cell_door_drop_tests::{sub, tes4_grup, tes4_plugin, tes4_rec};
        use nvf_play::script::ScriptState;

        let npc_base = FormId(0x0000_0801);
        let npc_ref = FormId(0x0000_0802);
        let cell_id = FormId(0x0000_0803);
        let plugin = tes4_plugin(
            "SneakTest.esm",
            &[],
            &[
                (
                    b"NPC_",
                    [
                        tes4_rec(b"NPC_", 0, FormId::PLAYER_BASE.0, &sub(b"EDID", b"Player\0")),
                        tes4_rec(b"NPC_", 0, npc_base.0, &sub(b"EDID", b"TestNpc\0")),
                    ]
                    .concat(),
                ),
                (
                    b"CELL",
                    tes4_grup(
                        0i32.to_le_bytes(),
                        2,
                        &tes4_grup(
                            0i32.to_le_bytes(),
                            3,
                            &[
                                tes4_rec(b"CELL", 0, cell_id.0, &sub(b"EDID", b"TestCell\0")),
                                tes4_grup(
                                    cell_id.0.to_le_bytes(),
                                    6,
                                    &tes4_grup(
                                        cell_id.0.to_le_bytes(),
                                        8,
                                        &tes4_rec(
                                            b"ACHR",
                                            0x0000_0400,
                                            npc_ref.0,
                                            &[
                                                sub(b"EDID", b"TestNpcRef\0"),
                                                sub(b"NAME", &npc_base.0.to_le_bytes()),
                                            ]
                                            .concat(),
                                        ),
                                    ),
                                ),
                            ]
                            .concat(),
                        ),
                    ),
                ),
            ],
        );
        let mut script = ScriptState::over_plugins(&[plugin]);
        let g = &mut script.rt.as_mut().unwrap().game;
        g.new_game();
        g.player_entered(Some(cell_id));

        // While standing (!is_sneaking): waits cleanly, errors when locked or timed out.
        assert_eq!(
            MenuProgress::sneak_activate_dispatch(g, true, npc_ref, false, 0.2),
            Ok(None)
        );
        assert!(MenuProgress::sneak_activate_dispatch(g, true, npc_ref, true, 0.2).is_err());
        assert!(MenuProgress::sneak_activate_dispatch(g, true, npc_ref, false, 2.5).is_err());

        // Once live simulation confirms crouching, living NPC routes to OpenPickpocket (Some(true)).
        let mut m = g.motion(FormId::PLAYER_REF);
        m.sneaking = true;
        g.set_motion(FormId::PLAYER_REF, m);
        // Newly asserted sneak lock must fail closed even when previous-frame crouch is still true.
        assert!(MenuProgress::sneak_activate_dispatch(g, true, npc_ref, true, 0.3).is_err());
        assert!(MenuProgress::sneak_activate_dispatch(g, false, npc_ref, true, 0.3).is_err());
        assert_eq!(
            MenuProgress::sneak_activate_dispatch(g, true, npc_ref, false, 0.3),
            Ok(Some(true))
        );

        // Non-actor target falls through to normal crouched activation (Some(false)).
        assert_eq!(
            MenuProgress::sneak_activate_dispatch(g, false, npc_ref, false, 0.3),
            Ok(Some(false))
        );

        // CaughtBefore victim refuses pickpocket without opening dialogue.
        g.extra.entry(npc_ref).or_default().caught_pickpocket = true;
        assert!(MenuProgress::sneak_activate_dispatch(g, true, npc_ref, false, 0.3).is_err());

        // Dead actor (Refusal::NotAllowed) falls through to normal loot activation (Some(false)).
        g.extra.entry(npc_ref).or_default().caught_pickpocket = false;
        g.extra.entry(npc_ref).or_default().dead = true;
        assert_eq!(
            MenuProgress::sneak_activate_dispatch(g, true, npc_ref, false, 0.3),
            Ok(Some(false))
        );
    }

    #[test]
    fn wave1_t02_dialogue_single_notice_unblocks_choose_and_preserves_multichoice() {
        use crate::same_cell_door_drop_tests::{sub, tes4_plugin, tes4_rec};
        use nvf_play::script::ScriptState;

        let plugin = tes4_plugin(
            "DialogueNotice.esm",
            &[],
            &[(
                b"NPC_",
                tes4_rec(b"NPC_", 0, FormId::PLAYER_BASE.0, &sub(b"EDID", b"Player\0")),
            )],
        );
        let mut script = ScriptState::over_plugins(&[plugin]);
        let g = &mut script.rt.as_mut().unwrap().game;
        g.new_game();
        g.cfg.modal_message_boxes = true;
        g.dialogue = Some(fnv_game::dialogue::Conversation {
            actor: FormId(0x99),
            through: None,
            line: None,
            choices: Vec::new(),
            topic_list: false,
            lines: 1,
            then: None,
            ending: false,
        });

        // Single-button non-journal script notice over active dialogue is dismissible.
        g.run_query(
            "Begin Function { }\nMessageBoxEx \"Rank updated.|OK\"\nEnd\n",
            Default::default(),
        )
        .unwrap();
        assert!(ModalBoxState::tes4_dialogue_notice_dismissible(g));

        // Multi-choice prompt (>= 2 buttons) over dialogue is NEVER auto-dismissible.
        g.close_all_menus();
        g.run_query(
            "Begin Function { }\nMessageBoxEx \"Choose?|Yes|No\"\nEnd\n",
            Default::default(),
        )
        .unwrap();
        assert!(!ModalBoxState::tes4_dialogue_notice_dismissible(g));

        // Held dialogue line during Choose/WaitTalk overrides downstream awaits_box lookahead,
        // while preserving multi-choice prompts, explicit UI steps, and non-held states.
        let choose = [
            Action::Choose {
                topic: Some("SyntheticTopic".into()),
                prompt: None,
                index: None,
                max_frames: 60,
                label: None,
            },
            Action::CloseMenus {},
        ];
        let modal = ModalBoxState {
            message_open: true,
            box_waiting: true,
            single_notice: true,
            dialogue_open: true,
            overlay_active: false,
            is_oblivion: true,
            in_walk_phase: false,
            supervised_journal: true,
        };
        let eff = ModalBoxState::effective_awaits_box(&choose, modal, true, true);
        assert!(!eff);
        assert!(box_auto_dismissible(&choose, modal, eff));

        // Negative control: not held -> awaits_box preserved.
        assert!(ModalBoxState::effective_awaits_box(&choose, modal, true, false));
        // Negative control: multi-choice -> awaits_box preserved and not dismissible.
        let multi = ModalBoxState {
            single_notice: false,
            ..modal
        };
        assert!(ModalBoxState::effective_awaits_box(&choose, multi, true, true));
        assert!(!box_auto_dismissible(&choose, multi, false));
        // Negative control: explicit DismissMessageBoxes step -> awaits_box preserved.
        let dismiss = [Action::DismissMessageBoxes {
            max: 1,
            wait_frames: 10,
            label: None,
        }];
        assert!(ModalBoxState::effective_awaits_box(&dismiss, modal, true, true));
        // Negative control: non-Oblivion -> awaits_box preserved.
        let fnv = ModalBoxState {
            is_oblivion: false,
            ..modal
        };
        assert!(ModalBoxState::effective_awaits_box(&choose, fnv, true, true));
    }

    fn t06_attack_plugin(
        tes4: bool,
        base_id: u32,
        label: &str,
        override_lvlc_to_stat: bool,
    ) -> Vec<fnv_esm::Plugin> {
        let sub = |sig: &[u8; 4], data: &[u8]| -> Vec<u8> {
            let mut out = Vec::with_capacity(6 + data.len());
            out.extend_from_slice(sig);
            out.extend_from_slice(&(data.len() as u16).to_le_bytes());
            out.extend_from_slice(data);
            out
        };
        let rec = |sig: &[u8; 4], flags: u32, id: u32, body: &[u8]| -> Vec<u8> {
            let mut out = Vec::new();
            out.extend_from_slice(sig);
            out.extend_from_slice(&(body.len() as u32).to_le_bytes());
            out.extend_from_slice(&flags.to_le_bytes());
            out.extend_from_slice(&id.to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            if !tes4 {
                out.extend_from_slice(&0u32.to_le_bytes());
            }
            out.extend_from_slice(body);
            out
        };
        let grup = |label_bytes: &[u8; 4], kind: u32, body: &[u8]| -> Vec<u8> {
            let hdr_len = if tes4 { 20 } else { 24 };
            let mut out = Vec::new();
            out.extend_from_slice(b"GRUP");
            out.extend_from_slice(&((hdr_len + body.len()) as u32).to_le_bytes());
            out.extend_from_slice(label_bytes);
            out.extend_from_slice(&kind.to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            if !tes4 {
                out.extend_from_slice(&0u32.to_le_bytes());
            }
            out.extend_from_slice(body);
            out
        };
        let header = |masters: &[&str]| -> Vec<u8> {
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
        };
        let edid = |suffix: &str| sub(b"EDID", format!("{label}{suffix}\0").as_bytes());
        let name_ref = |base: u32| [sub(b"NAME", &base.to_le_bytes()), sub(b"DATA", &[0; 24])].concat();

        let npc_base = base_id + 1;
        let crea_base = base_id + 2;
        let lvlc_base = base_id + 3;
        let stat_base = base_id + 4;
        let cell_id = base_id + 5;
        let achr_ref = base_id + 10;
        let acre_ref = base_id + 11;
        let lvlc_ref = base_id + 12;
        let disabled_lvlc_ref = base_id + 13;
        let disabled_achr_ref = base_id + 14;
        let stat_ref = base_id + 15;

        let mut master = header(&[]);
        master.extend(grup(
            b"NPC_",
            0,
            &[
                rec(b"NPC_", 0, FormId::PLAYER_BASE.0, &edid("Hero")),
                rec(b"NPC_", 0, npc_base, &edid("Fighter")),
            ]
            .concat(),
        ));
        master.extend(grup(b"CREA", 0, &rec(b"CREA", 0, crea_base, &edid("Beast"))));
        master.extend(grup(b"LVLC", 0, &rec(b"LVLC", 0, lvlc_base, &edid("List"))));
        master.extend(grup(b"STAT", 0, &rec(b"STAT", 0, stat_base, &edid("Prop"))));

        let placed = [
            rec(b"ACHR", 0x0000_0400, achr_ref, &name_ref(npc_base)),
            rec(b"ACRE", 0x0000_0400, acre_ref, &name_ref(crea_base)),
            rec(b"REFR", 0x0000_0400, lvlc_ref, &name_ref(lvlc_base)),
            rec(
                b"REFR",
                0x0000_0C00,
                disabled_lvlc_ref,
                &name_ref(lvlc_base),
            ),
            rec(
                b"ACHR",
                0x0000_0C00,
                disabled_achr_ref,
                &name_ref(npc_base),
            ),
            rec(b"REFR", 0x0000_0400, stat_ref, &name_ref(stat_base)),
        ]
        .concat();
        let mut cell_group = rec(b"CELL", 0, cell_id, &edid("Arena"));
        cell_group.extend(grup(
            &cell_id.to_le_bytes(),
            6,
            &grup(&cell_id.to_le_bytes(), 8, &placed),
        ));
        master.extend(grup(b"CELL", 0, &cell_group));

        let mut plugins = vec![fnv_esm::Plugin::parse(&master, "SynthCombat.esm".into()).unwrap()];
        if override_lvlc_to_stat {
            let mut patch = header(&["SynthCombat.esm"]);
            let override_placed = rec(b"REFR", 0x0000_0400, lvlc_ref, &name_ref(stat_base));
            let mut patch_cell = rec(b"CELL", 0, cell_id, &edid("Arena"));
            patch_cell.extend(grup(
                &cell_id.to_le_bytes(),
                6,
                &grup(&cell_id.to_le_bytes(), 8, &override_placed),
            ));
            patch.extend(grup(b"CELL", 0, &patch_cell));
            plugins.push(fnv_esm::Plugin::parse(&patch, "SynthOverride.esp".into()).unwrap());
        }
        plugins
    }

    #[test]
    fn t06_attack_admission_admits_materialized_and_remote_tes4_lvlc_with_controls() {
        use nvf_play::script::ScriptState;

        // Run under two distinct ID ranges and localized labels to prove ID/name independence.
        for (base_id, label) in [(0x0005_1000u32, "Arena"), (0x0006_2400u32, "Arene")] {
            let plugins = t06_attack_plugin(true, base_id, label, false);
            let mut script = ScriptState::over_plugins(&plugins);
            let g = &mut script.rt.as_mut().unwrap().game;
            g.new_game();

            let npc_base = FormId(base_id + 1);
            let crea_base = FormId(base_id + 2);
            let lvlc_base = FormId(base_id + 3);
            let stat_base = FormId(base_id + 4);
            let achr_ref = FormId(base_id + 10);
            let lvlc_ref = FormId(base_id + 12);
            let disabled_lvlc_ref = FormId(base_id + 13);
            let disabled_achr_ref = FormId(base_id + 14);
            let stat_ref = FormId(base_id + 15);

            // Unmaterialized REFR -> LVLC: admitted remotely when enabled, refused locally
            // (chance-none / unrolled spawn), and refused remotely when initially disabled.
            assert_eq!(
                classify_attack_target(g, lvlc_ref, false, false),
                AttackAdmission::Admit
            );
            assert!(attack_admitted(g, lvlc_ref, false));
            assert_eq!(
                classify_attack_target(g, lvlc_ref, true, true),
                AttackAdmission::Refuse
            );
            assert!(!attack_admitted(g, lvlc_ref, true));
            assert_eq!(
                classify_attack_target(g, disabled_lvlc_ref, false, true),
                AttackAdmission::Refuse
            );

            // Same-space disabled ACHR must fail closed (e.g., script-gated actor not yet enabled).
            assert_eq!(
                classify_attack_target(g, disabled_achr_ref, true, true),
                AttackAdmission::Refuse
            );
            assert_eq!(
                classify_attack_target(g, disabled_achr_ref, false, false),
                AttackAdmission::Admit
            );

            // Live base still LVLC in same space -> still refused (unmaterialized).
            g.world.get(lvlc_ref).unwrap().base = lvlc_base;
            assert_eq!(
                classify_attack_target(g, lvlc_ref, true, true),
                AttackAdmission::Refuse
            );
            assert_eq!(
                classify_attack_target(g, lvlc_ref, false, false),
                AttackAdmission::Admit
            );

            // Materialized REFR -> LVLC -> CREA or NPC_: admitted both locally and remotely.
            for concrete in [crea_base, npc_base] {
                g.world.get(lvlc_ref).unwrap().base = concrete;
                assert_eq!(
                    classify_attack_target(g, lvlc_ref, true, false),
                    AttackAdmission::Admit
                );
                assert_eq!(
                    classify_attack_target(g, lvlc_ref, false, true),
                    AttackAdmission::Admit
                );
                assert!(attack_admitted(g, lvlc_ref, true));
                assert_eq!(
                    MeleeStep::admit_attack_target(g, lvlc_ref, true, true),
                    MeleeStep::Ready
                );
            }

            // Disabled materialized LVLC refuses even remotely.
            g.world.set_enabled(lvlc_ref, false).unwrap();
            assert_eq!(
                classify_attack_target(g, lvlc_ref, true, true),
                AttackAdmission::Refuse
            );
            assert_eq!(
                classify_attack_target(g, lvlc_ref, false, true),
                AttackAdmission::Refuse
            );
            g.world.set_enabled(lvlc_ref, true).unwrap();

            // Mutating live base to a non-actor (STAT) refuses both locally and remotely.
            g.world.get(lvlc_ref).unwrap().base = stat_base;
            assert_eq!(
                classify_attack_target(g, lvlc_ref, true, true),
                AttackAdmission::Refuse
            );
            assert_eq!(
                classify_attack_target(g, lvlc_ref, false, true),
                AttackAdmission::Refuse
            );

            // Non-actor ref, player ref, absent ref, and deleted actor all refuse.
            assert_eq!(
                classify_attack_target(g, stat_ref, true, true),
                AttackAdmission::Refuse
            );
            assert_eq!(
                classify_attack_target(g, FormId::PLAYER_REF, true, true),
                AttackAdmission::Refuse
            );
            assert_eq!(
                classify_attack_target(g, FormId(base_id + 99), false, true),
                AttackAdmission::Refuse
            );
            g.world.set_deleted(achr_ref, true).unwrap();
            assert_eq!(
                classify_attack_target(g, achr_ref, true, true),
                AttackAdmission::Refuse
            );
        }

        // Winning override control: a patch replacing REFR -> LVLC with STAT must refuse
        // even if live state carries a CREA base.
        let patched_plugins = t06_attack_plugin(true, 0x0005_3000, "Override", true);
        let mut patched = ScriptState::over_plugins(&patched_plugins);
        let pg = &mut patched.rt.as_mut().unwrap().game;
        pg.new_game();
        let overridden_ref = FormId(0x0005_3000 + 12);
        let crea_base = FormId(0x0005_3000 + 2);
        assert_eq!(
            classify_attack_target(pg, overridden_ref, false, true),
            AttackAdmission::Refuse
        );
        pg.world.get(overridden_ref).unwrap().base = crea_base;
        assert_eq!(
            classify_attack_target(pg, overridden_ref, true, true),
            AttackAdmission::Refuse
        );

        // Non-Oblivion (FNV) sibling isolation control: must always refuse.
        let fnv_plugins = t06_attack_plugin(false, 0x0005_4000, "Sibling", false);
        let mut fnv = ScriptState::over_plugins(&fnv_plugins);
        let fg = &mut fnv.rt.as_mut().unwrap().game;
        fg.new_game();
        let fnv_lvlc = FormId(0x0005_4000 + 12);
        fg.world.get(fnv_lvlc).unwrap().base = FormId(0x0005_4000 + 2);
        assert_eq!(
            classify_attack_target(fg, FormId(0x0005_4000 + 10), true, true),
            AttackAdmission::Refuse
        );
        assert_eq!(
            classify_attack_target(fg, fnv_lvlc, true, true),
            AttackAdmission::Refuse
        );
    }

    #[test]
    fn t06_attack_admission_handles_already_dead_actors_only_in_assisted_mode() {
        use nvf_play::script::ScriptState;

        let base_id = 0x0005_5000u32;
        let plugins = t06_attack_plugin(true, base_id, "Skirmish", false);
        let mut script = ScriptState::over_plugins(&plugins);
        let g = &mut script.rt.as_mut().unwrap().game;
        g.new_game();

        let crea_base = FormId(base_id + 2);
        let achr_ref = FormId(base_id + 10);
        let acre_ref = FormId(base_id + 11);
        let lvlc_ref = FormId(base_id + 12);

        // Unmaterialized LVLC marked dead cannot be treated as AlreadyDead.
        g.extra.entry(lvlc_ref).or_default().dead = true;
        assert_eq!(
            classify_attack_target(g, lvlc_ref, false, true),
            AttackAdmission::Refuse
        );
        assert_eq!(
            classify_attack_target(g, lvlc_ref, true, true),
            AttackAdmission::Refuse
        );

        // Concrete actors (ACHR, ACRE, and materialized REFR -> LVLC) killed beforehand
        // return AlreadyDead / MeleeStep::Defeated ONLY when assisted && present && !deleted.
        g.world.get(lvlc_ref).unwrap().base = crea_base;
        for actor in [achr_ref, acre_ref, lvlc_ref] {
            g.extra.entry(actor).or_default().dead = true;
            assert_eq!(
                classify_attack_target(g, actor, true, true),
                AttackAdmission::AlreadyDead
            );
            assert_eq!(
                MeleeStep::admit_attack_target(g, actor, true, true),
                MeleeStep::Defeated
            );
            // Non-assisted / strict mode preserves refusal for dead targets.
            assert_eq!(
                classify_attack_target(g, actor, true, false),
                AttackAdmission::Refuse
            );
            assert!(!attack_admitted(g, actor, true));
            assert_eq!(
                MeleeStep::admit_attack_target(g, actor, true, false),
                MeleeStep::Refuse("attack requires a live actor")
            );
        }

        // Disabled dead actor refuses even in assisted mode.
        g.world.set_enabled(acre_ref, false).unwrap();
        assert_eq!(
            classify_attack_target(g, acre_ref, true, true),
            AttackAdmission::Refuse
        );
        assert_eq!(
            MeleeStep::admit_attack_target(g, acre_ref, true, true),
            MeleeStep::Refuse("attack requires a live actor")
        );

        // Deleted dead actor refuses even in assisted mode.
        g.world.set_deleted(achr_ref, true).unwrap();
        assert_eq!(
            classify_attack_target(g, achr_ref, true, true),
            AttackAdmission::Refuse
        );

        // Non-Oblivion dead actor refuses even in assisted mode.
        let fnv_plugins = t06_attack_plugin(false, 0x0005_6000, "SiblingDead", false);
        let mut fnv = ScriptState::over_plugins(&fnv_plugins);
        let fg = &mut fnv.rt.as_mut().unwrap().game;
        fg.new_game();
        let fnv_acre = FormId(0x0005_6000 + 11);
        fg.extra.entry(fnv_acre).or_default().dead = true;
        assert_eq!(
            classify_attack_target(fg, fnv_acre, true, true),
            AttackAdmission::Refuse
        );
    }

    #[test]
    fn t11_resolve_unanticipated_arrest_clicks_live_button_for_pay_gold_and_resist() {
        use crate::oblivion_menu::{
            live_submenus::{self, GuardArrestLive},
            OblivionMenuCache,
        };
        use crate::same_cell_door_drop_tests::{sub, tes4_grup, tes4_plugin, tes4_rec};
        use bevy::ecs::system::RunSystemOnce;
        use fnv_game::oblivion_scripts::GOLD_001;
        use fnv_game::oblivion_systems::ArrestChoice;
        use nvf_play::{script::ScriptState, sim::SimState, PlayState};

        let guard_base = FormId(0x0000_0901);
        let guard_ref = FormId(0x0000_0902);
        let cell_id = FormId(0x0000_0903);
        let plugin = tes4_plugin(
            "SynthArrestLive.esm",
            &[],
            &[
                (
                    b"NPC_",
                    [
                        tes4_rec(b"NPC_", 0, FormId::PLAYER_BASE.0, &sub(b"EDID", b"SynthHero\0")),
                        tes4_rec(b"NPC_", 0, guard_base.0, &sub(b"EDID", b"SynthWatch\0")),
                    ]
                    .concat(),
                ),
                (
                    b"MISC",
                    tes4_rec(
                        b"MISC",
                        0,
                        GOLD_001.0,
                        &[sub(b"EDID", b"SynthCoin\0"), sub(b"FULL", b"Coin\0")].concat(),
                    ),
                ),
                (
                    b"CELL",
                    tes4_grup(
                        0i32.to_le_bytes(),
                        2,
                        &tes4_grup(
                            0i32.to_le_bytes(),
                            3,
                            &[
                                tes4_rec(b"CELL", 0, cell_id.0, &sub(b"EDID", b"SynthPlaza\0")),
                                tes4_grup(
                                    cell_id.0.to_le_bytes(),
                                    6,
                                    &tes4_grup(
                                        cell_id.0.to_le_bytes(),
                                        8,
                                        &tes4_rec(
                                            b"ACHR",
                                            0x0000_0400,
                                            guard_ref.0,
                                            &[
                                                sub(b"EDID", b"SynthWatchRef\0"),
                                                sub(b"NAME", &guard_base.0.to_le_bytes()),
                                                sub(b"DATA", &[0u8; 24]),
                                            ]
                                            .concat(),
                                        ),
                                    ),
                                ),
                            ]
                            .concat(),
                        ),
                    ),
                ),
            ],
        );
        let mut script = ScriptState::over_plugins(&[plugin]);
        let (forms, refs) = {
            let g = &mut script.rt.as_mut().unwrap().game;
            g.new_game();
            g.player_entered(Some(cell_id));
            g.oblivion_scripts.crime_gold = 25;
            (g.world.forms, g.world.placed)
        };
        let mut sim_world = fnv_sim::World::new(forms, refs, Default::default());
        sim_world.add_item(FormId::PLAYER_REF, GOLD_001, 500).unwrap();

        let mut app = App::new();
        live_submenus::install(&mut app);
        app.init_resource::<UiScale>()
            .init_resource::<nvf_play::dialogue_menu::DialogueMenu>()
            .init_resource::<OblivionMenuCache>()
            .add_message::<nvf_play::ui_sounds::PlayOblivionUiSfx>()
            .insert_resource(State::new(PlayState::Menu))
            .insert_resource(script)
            .insert_resource(SimState {
                forms,
                refs,
                world: sim_world,
            });

        let w = app.world_mut();
        w.resource_mut::<OblivionSubmenuOverlay>().active =
            Some(ActiveOblivionSubmenu::GuardArrest(GuardArrestLive {
                guard: guard_ref,
                guard_name: "SynthWatch".into(),
                bounty: 25,
                resolved: false,
                status: None,
            }));
        let camera = w
            .spawn(bevy::camera::RenderTarget::None {
                size: UVec2::splat(64),
            })
            .id();
        let spawn_btn = |w: &mut World, action: SubmenuAction| {
            let id = w
                .spawn((
                    Node::default(),
                    action,
                    UiTargetCamera(camera),
                    InheritedVisibility::VISIBLE,
                ))
                .id();
            w.run_system_once(bevy::ui::update::propagate_ui_target_cameras)
                .unwrap();
            let target = w
                .get::<bevy::app::Propagate<ComputedUiTargetCamera>>(id)
                .unwrap()
                .0;
            w.entity_mut(id).insert(target);
            w.get_mut::<ComputedNode>(id).unwrap().size = Vec2::splat(20.);
            id
        };
        let pay_btn = spawn_btn(w, SubmenuAction::GuardArrestChoice(ArrestChoice::PayGold));
        let resist_btn = spawn_btn(
            w,
            SubmenuAction::GuardArrestChoice(ArrestChoice::ResistArrest),
        );

        // 1. GoToJail is strictly refused (never sends player to jail automatically).
        assert!(matches!(
            MenuProgress::resolve_unanticipated_arrest(w, ArrestChoice::GoToJail),
            Some(Err(_))
        ));
        assert!(matches!(
            w.resource::<OblivionSubmenuOverlay>().active,
            Some(ActiveOblivionSubmenu::GuardArrest(_))
        ));

        // 2. Non-Menu play state waits cleanly without clicking.
        w.insert_resource(State::new(PlayState::Playing));
        assert_eq!(
            MenuProgress::resolve_unanticipated_arrest(w, ArrestChoice::PayGold),
            None
        );
        w.insert_resource(State::new(PlayState::Menu));

        // 3. PayGold clicks the real live observer button, deducts gold, clears bounty, and closes overlay.
        assert_eq!(
            MenuProgress::resolve_unanticipated_arrest(w, ArrestChoice::PayGold),
            Some(Ok(()))
        );
        assert!(w.resource::<OblivionSubmenuOverlay>().active.is_none());
        assert_eq!(
            w.resource::<ScriptState>()
                .rt
                .as_ref()
                .unwrap()
                .game
                .oblivion_scripts
                .crime_gold,
            0
        );
        assert_eq!(
            w.resource::<SimState>()
                .world
                .peek(FormId::PLAYER_REF)
                .and_then(|p| p.inventory.as_ref())
                .map_or(0, |inv| inv.count(GOLD_001)),
            475
        );

        // 4. Insufficient gold for PayGold refuses; ResistArrest clicks live observer and starts combat.
        w.resource_mut::<ScriptState>()
            .rt
            .as_mut()
            .unwrap()
            .game
            .oblivion_scripts
            .crime_gold = 535;
        w.resource_mut::<OblivionSubmenuOverlay>().active =
            Some(ActiveOblivionSubmenu::GuardArrest(GuardArrestLive {
                guard: guard_ref,
                guard_name: "SynthWatch".into(),
                bounty: 535,
                resolved: false,
                status: None,
            }));
        assert!(matches!(
            MenuProgress::resolve_unanticipated_arrest(w, ArrestChoice::PayGold),
            Some(Err(msg)) if msg.contains("insufficient gold")
        ));
        assert_eq!(
            MenuProgress::resolve_unanticipated_arrest(w, ArrestChoice::ResistArrest),
            Some(Ok(()))
        );
        assert!(w.resource::<OblivionSubmenuOverlay>().active.is_none());
        let g = &w.resource::<ScriptState>().rt.as_ref().unwrap().game;
        assert_eq!(g.combat_target_of(guard_ref), Some(FormId::PLAYER_REF));
        assert!(g.oblivion_scripts.hostile_guards.contains(&guard_ref));
        assert_eq!(g.oblivion_scripts.crime_gold, 535);

        // 5. Negative controls: missing button waits (None), resolved overlay / script menu / FNV refuse.
        w.entity_mut(pay_btn).despawn();
        w.entity_mut(resist_btn).despawn();
        w.resource_mut::<OblivionSubmenuOverlay>().active =
            Some(ActiveOblivionSubmenu::GuardArrest(GuardArrestLive {
                guard: guard_ref,
                guard_name: "SynthWatch".into(),
                bounty: 535,
                resolved: false,
                status: None,
            }));
        assert_eq!(
            MenuProgress::resolve_unanticipated_arrest(w, ArrestChoice::ResistArrest),
            None
        );

        if let Some(ActiveOblivionSubmenu::GuardArrest(ga)) =
            w.resource_mut::<OblivionSubmenuOverlay>().active.as_mut()
        {
            ga.resolved = true;
        }
        assert!(matches!(
            MenuProgress::resolve_unanticipated_arrest(w, ArrestChoice::ResistArrest),
            Some(Err(_))
        ));

        if let Some(ActiveOblivionSubmenu::GuardArrest(ga)) =
            w.resource_mut::<OblivionSubmenuOverlay>().active.as_mut()
        {
            ga.resolved = false;
        }
        w.resource_mut::<ScriptState>()
            .rt
            .as_mut()
            .unwrap()
            .game
            .menu = Some(1008);
        assert!(matches!(
            MenuProgress::resolve_unanticipated_arrest(w, ArrestChoice::ResistArrest),
            Some(Err(_))
        ));

        let mut fnv_app = App::new();
        let fnv_plugins = t06_attack_plugin(false, 0x0005_9000, "SiblingArrest", false);
        let mut fnv_script = ScriptState::over_plugins(&fnv_plugins);
        fnv_script.rt.as_mut().unwrap().game.oblivion_scripts.crime_gold = 25;
        fnv_app
            .insert_resource(fnv_script)
            .insert_resource(State::new(PlayState::Menu));
        assert!(matches!(
            MenuProgress::resolve_unanticipated_arrest(
                fnv_app.world_mut(),
                ArrestChoice::ResistArrest,
            ),
            Some(Err(_))
        ));
    }
}

#[cfg(test)]
#[test]
fn t114_broken_melee() {
    use crate::oblivion_combat::{EquippedOblivionWeapon, OblivionCombatState};
    let mut st = OblivionCombatState::default();
    let Some(root) = std::env::var_os("NVF_OBLIVION_DATA") else {
        return;
    };
    let plugins =
        [fnv_esm::Plugin::open(&std::path::Path::new(&root).join("Data/Oblivion.esm")).unwrap()];
    let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
    let id = FormId(0xc0c);
    let (kind, _, _, base_damage, max_health, material, enchanted) =
        crate::oblivion_combat::decode_tes4_weapon(&lo, id).unwrap();
    assert!(melee_available(Some(&st)));
    st.weapon = Some(EquippedOblivionWeapon {
        form_id: id,
        kind,
        material,
        base_damage,
        max_health,
        enchanted,
        weapon_weight: 1.,
        condition: 1.,
        unbreakable: false,
        poison: None,
    });
    assert!(melee_available(Some(&st)));
    st.weapon.as_mut().unwrap().condition = 0.;
    assert!(!melee_available(Some(&st)));
    assert!(melee_refusal(Some(&st), true)
        .unwrap()
        .contains("paralyzed"));
    for kind in [
        fnv_combat::oblivion::OblivionWeaponKind::Bow,
        fnv_combat::oblivion::OblivionWeaponKind::Staff,
    ] {
        let w = st.weapon.as_mut().unwrap();
        w.condition = 1.;
        w.kind = kind;
        assert!(!melee_available(Some(&st)));
    }
}

#[cfg(test)]
#[test]
fn t114_trade_names_are_unambiguous() {
    let names = ["Hache de Fer", "Hache deFer", "Hâche bleue", "Hâche bleue"];
    let select = |s| unique_trade_row(s, names.iter().copied().enumerate());
    assert_eq!(select("hache de fer"), Ok(0));
    assert!(select("HachedeFer").is_err());
    assert!(select("Hâche bleue").is_err());
    assert!(select("").is_err());
    assert!(select("unavailable").is_err());
    assert_eq!(
        unique_trade_row("HÂCHEbleue", [(7, "Hâche bleue")].into_iter()),
        Ok(7)
    );
}

#[cfg(test)]
#[test]
fn t114_modal_attack() {
    let st = crate::oblivion_combat::OblivionCombatState::default();
    assert_eq!(melee_step(None, true, false, false), MeleeStep::Defeated);
    assert_eq!(melee_step(Some(&st), false, false, false), MeleeStep::Wait);
    assert_eq!(melee_step(Some(&st), false, true, false), MeleeStep::Ready);
    assert!(matches!(
        melee_step(None, false, true, false),
        MeleeStep::Refuse(_)
    ));
    assert!(matches!(
        melee_step(Some(&st), false, true, true),
        MeleeStep::Refuse(_)
    ));
}
