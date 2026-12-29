//! Oblivion (TES4) direct tumbler pin click input reducer (`T141` / `P1-C2`).
//!
//! Included as a submodule of `nvf_play::lockpick` so it distinguishes hovering/clicking
//! a tumbler pin (`OblivionTumblerPinHit`) from clicking Force / Auto-Attempt / Exit
//! (`screen::LockButton`), and routes a direct pin press through one deduplicated
//! command reducer (`select` + `push` when resting, or `set` when airborne/at apex).

use nvf_play::bindings::ControlInput;
use nvf_play::lockpick::{
    screen::LockButton, LockpickApplySet, LockpickInput, LockpickScreen, OblivionTumblerState,
    TumblerPhase,
};
use nvf_play::ui_pointer::PointerState;
use nvf_play::{PlaySet, PlayState};
use bevy::prelude::*;

fn no_picks_text(game: &fnv_game::Game<'_>) -> Option<String> {
    if !game.is_oblivion() {
        return Some(nvf_play::lockpick::refusal_line(fnv_game::lockpick::Refusal::NoPins));
    }
    // [observed: 2006 GOG GOTY Deluxe 1.2.0416] The ordinary no-pick GMST
    // is distinct from the combined pick/key refusal.
    match game.world.setting_value("sNoLockPick") {
        Some(fnv_sim::settings::Setting::Str(text)) if !text.trim().is_empty() => Some(text.clone()),
        _ => None,
    }
}

pub(crate) fn install(app: &mut App) {
    app.insert_resource(nvf_play::lockpick::NoPicksText(no_picks_text));
    app.add_systems(
        Update,
        oblivion_lockpick_mouse
            .before(LockpickApplySet)
            .in_set(PlaySet::Ui)
            .run_if(in_state(PlayState::Menu))
            .run_if(nvf_assets::data::oblivion_game),
    );
}

fn oblivion_lockpick_mouse(
    screen: Res<LockpickScreen>,
    over_button: Query<&PointerState, With<LockButton>>,
    pin_hits: Query<(&PointerState, &OblivionTumblerPinHit)>,
    mut out: MessageWriter<LockpickInput>,
    input: ControlInput,
) {
    let Some(s) = screen.0.as_ref() else { return };
    if s.leaving.is_some() || s.help.is_some() {
        return;
    }
    let Some(obl) = s.oblivion.as_ref() else { return };
    let on_control_button = over_button.iter().any(|i| *i != PointerState::None);
    emit_oblivion_mouse_input(
        obl,
        on_control_button,
        input.mouse.just_pressed(MouseButton::Left),
        input.mouse.just_pressed(MouseButton::Right),
        pin_hits.iter().map(|(st, hit)| (*st, hit.0)),
        &mut out,
    );
}

/// Hit-target component attached to each clickable Oblivion tumbler pin slot.
///
/// Intentionally distinct from `screen::LockButton` (Force / Auto-Attempt / Exit) so
/// hovering a pin never suppresses mouse push/set interactions.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub struct OblivionTumblerPinHit(pub usize);

/// Pure single-step reducer mapping a direct tumbler pin press into deduplicated
/// [`LockpickInput`] commands.
///
/// - Right-click on pin `index`: selects `index` (if needed) and pushes it upward.
/// - Left-click on pin `index`: selects `index` (if needed); if the pin is currently
///   resting at the bottom, lifts (`OblivionPush`) it; if it is already airborne
///   (`Rising`, `Dwelling` at apex, or `Falling`), attempts to set (`OblivionSet`) it.
/// - Returns empty if `index` is out of range or already set.
pub fn reduce_pin_press(
    obl: &OblivionTumblerState,
    index: usize,
    right_button: bool,
) -> Vec<LockpickInput> {
    if index >= obl.active_count() {
        return Vec::new();
    }
    let mut cmds = Vec::with_capacity(2);
    if obl.selected != index {
        cmds.push(LockpickInput::OblivionSelect(index));
    }
    if obl.session.tumblers_set.get(index).copied().unwrap_or(true) {
        return cmds;
    }
    if right_button {
        cmds.push(LockpickInput::OblivionPush);
    } else {
        match obl.pins[index].phase {
            TumblerPhase::Resting => cmds.push(LockpickInput::OblivionPush),
            TumblerPhase::Rising | TumblerPhase::Dwelling | TumblerPhase::Falling => {
                cmds.push(LockpickInput::OblivionSet);
            }
        }
    }
    cmds
}

/// Dispatches TES4 mouse & direct tumbler-pin input with single-frame deduplication.
///
/// - Control buttons (`Force` / `Exit` carrying `LockButton`) keep full priority:
///   when hovering any control button, pin and off-pin mouse actions are suppressed.
/// - Direct clicks on an `OblivionTumblerPinHit(idx)` route through [`reduce_pin_press`]
///   exactly once per click (never double-emitting an off-pin `OblivionSet` in the same frame).
/// - Off-pin clicks preserve Oblivion's classic mouse controls (Right = Push, Left = Set).
pub(crate) fn emit_oblivion_mouse_input(
    obl: &OblivionTumblerState,
    on_control_button: bool,
    left_just_pressed: bool,
    right_just_pressed: bool,
    pin_states: impl IntoIterator<Item = (PointerState, usize)>,
    out: &mut MessageWriter<LockpickInput>,
) {
    if on_control_button || (!left_just_pressed && !right_just_pressed) {
        return;
    }
    let hovered_pin = pin_states
        .into_iter()
        .find_map(|(st, idx)| (st != PointerState::None).then_some(idx));

    if let Some(pin_idx) = hovered_pin {
        for cmd in reduce_pin_press(obl, pin_idx, right_just_pressed && !left_just_pressed) {
            out.write(cmd);
        }
        return;
    }

    // Off-pin click: classic Oblivion controls for the currently selected pin.
    if right_just_pressed {
        out.write(LockpickInput::OblivionPush);
    }
    if left_just_pressed {
        out.write(LockpickInput::OblivionSet);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvf_play::lockpick::rules::Level;
    use bevy::ecs::system::RunSystemOnce;

    #[test]
    fn direct_pin_click_pushes_resting_and_sets_at_apex_without_duplicate() {
        let mut obl = OblivionTumblerState::new(Level::Easy, 50, 50, 10, false, 7);
        assert_eq!(obl.active_count(), 2);
        assert_eq!(obl.selected, 0);

        // 1. Left-click resting pin 1 -> selects pin 1 and pushes it upward (no set yet).
        let cmds = reduce_pin_press(&obl, 1, false);
        assert_eq!(
            cmds,
            vec![LockpickInput::OblivionSelect(1), LockpickInput::OblivionPush]
        );
        obl.select(1);
        assert!(obl.push_selected());
        assert_eq!(obl.pins[1].phase, TumblerPhase::Rising);

        // 2. Step physics until pin 1 reaches apex (`Dwelling`).
        for _ in 0..200 {
            obl.step_physics(0.016);
            if obl.pins[1].phase == TumblerPhase::Dwelling {
                break;
            }
        }
        assert_eq!(obl.pins[1].phase, TumblerPhase::Dwelling);

        // 3. Left-click pin 1 at apex -> emits ONLY `OblivionSet` and sets the tumbler cleanly!
        let set_cmds = reduce_pin_press(&obl, 1, false);
        assert_eq!(set_cmds, vec![LockpickInput::OblivionSet]);
        let res = obl.attempt_set_selected();
        assert!(
            matches!(
                res,
                fnv_game::oblivion_systems::TumblerResult::TumblerSet {
                    index: 1,
                    unlocked: false,
                    ..
                }
            ),
            "expected TumblerSet on apex click, got {res:?}"
        );
    }

    #[test]
    fn early_pin_click_misses_and_control_buttons_suppress_pin_input() {
        let mut obl = OblivionTumblerState::new(Level::VeryEasy, 10, 50, 5, false, 11);
        assert!(obl.push_selected());
        // Step just a tiny bit so height is far below apex (`timing_error > window`).
        obl.step_physics(0.02);
        assert!(obl.pins[0].height < 0.3);
        let early_cmds = reduce_pin_press(&obl, 0, false);
        assert_eq!(early_cmds, vec![LockpickInput::OblivionSet]);
        let res = obl.attempt_set_selected();
        assert!(
            matches!(res, fnv_game::oblivion_systems::TumblerResult::Missed { index: 0, .. }),
            "early click must miss, got {res:?}"
        );

        // Control buttons (Force / Exit) must suppress pin/off-pin mouse emissions.
        let mut app = App::new();
        app.add_message::<LockpickInput>();
        let obl_clone = obl.clone();
        app.world_mut()
            .run_system_once(move |mut out: MessageWriter<LockpickInput>| {
                emit_oblivion_mouse_input(
                    &obl_clone,
                    true,
                    true,
                    false,
                    [(PointerState::Pressed, 0)],
                    &mut out,
                );
            })
            .unwrap();
        let emitted: Vec<LockpickInput> = app
            .world_mut()
            .resource_mut::<Messages<LockpickInput>>()
            .drain()
            .collect();
        assert!(emitted.is_empty(), "Force/Exit hover must suppress pin click");

        // Off-pin left click emits exactly one OblivionSet.
        let obl_clone = obl.clone();
        app.world_mut()
            .run_system_once(move |mut out: MessageWriter<LockpickInput>| {
                emit_oblivion_mouse_input(
                    &obl_clone,
                    false,
                    true,
                    false,
                    [(PointerState::None, 0)],
                    &mut out,
                );
            })
            .unwrap();
        let off_pin: Vec<LockpickInput> = app
            .world_mut()
            .resource_mut::<Messages<LockpickInput>>()
            .drain()
            .collect();
        assert_eq!(off_pin, vec![LockpickInput::OblivionSet]);
    }
}
