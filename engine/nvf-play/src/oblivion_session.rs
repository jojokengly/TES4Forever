use crate::{PlayState, script::ScriptState, wait::RestEnded};
use bevy::prelude::*;

fn capture_flag(arg: &str) -> bool {
    matches!(
        arg.split('=').next(),
        Some(
            "--screenshot"
                | "--run-seconds"
                | "--pilot"
                | "--pilot-batch"
                | "--pilot-follow"
                | "--timelapse"
                | "--frame-json"
        )
    )
}

/// The unattended capture policy (no mouse motion, no grabbed cursor, an unfocused
/// window): Oblivion runs under a capture flag or a test script only. New Vegas keeps its
/// own unattended rules (test_aid's `Unattended`), and `NVF_PLAY_HANDS_ON` (the smoke
/// runner's `--hands-on`) turns it off (TES4Forever #14). Asked after the game is known.
pub fn capture() -> bool {
    static ACTIVE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    nvf_assets::data::oblivion_game()
        && *ACTIVE.get_or_init(|| {
            let hands_on = std::env::var("NVF_PLAY_HANDS_ON").is_ok_and(|v| !v.is_empty() && v != "0");
            !hands_on
                && (std::env::var_os("NVF_PLAY_TEST_SCRIPT").is_some()
                    || std::env::args_os().any(|a| a.to_str().is_some_and(capture_flag)))
        })
}

/// Drop native motion before Bevy accumulates it for look, sway and free cameras.
pub fn install_capture_guard(app: &mut App) {
    if capture() {
        app.add_systems(PreUpdate, discard_motion.before(bevy::input::InputSystems));
    }
}

fn discard_motion(mut events: ResMut<Messages<bevy::input::mouse::MouseMotion>>) {
    events.clear();
}

fn eligible(rest: &RestEnded, player: &fnv_game::oblivion_rpg::OblivionCharacterState, threshold: u32) -> bool {
    rest.sleep && rest.hours > 0 && player.major_skill_ups_since_level >= threshold
}

pub(crate) fn after_sleep(
    mut ended: MessageReader<RestEnded>,
    mut sim: Option<ResMut<crate::sim::SimState>>,
    mut script: Option<ResMut<ScriptState>>,
    mut next: Option<ResMut<NextState<PlayState>>>,
) {
    let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) else {
        ended.clear();
        return;
    };
    if ended.is_empty() { return; }
    if !rt.game.is_oblivion() {
        ended.clear();
        return;
    }
    let threshold = if let Some(sim) = sim.as_deref_mut() {
        crate::script::with_world(rt, sim, |rt| fnv_game::oblivion_systems::major_skill_threshold(&rt.game))
    } else {
        fnv_game::oblivion_systems::major_skill_threshold(&rt.game)
    };
    let mut open = false;
    for rest in ended.read() {
        open |= rt
            .game
            .player
            .oblivion
            .as_ref()
            .is_some_and(|p| eligible(rest, p, threshold));
    }
    if open {
        rt.game.open_menu(fnv_game::game::menus::LEVEL_UP);
        if let Some(state) = next.as_deref_mut() {
            state.set(PlayState::Menu);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bed_only_after_ten_major_gains() {
        let mut p = fnv_game::oblivion_rpg::OblivionCharacterState {
            major_skill_ups_since_level: 9,
            ..default()
        };
        let bed = RestEnded {
            sleep: true,
            hours: 1,
        };
        assert!(!eligible(&bed, &p, 10));
        for gains in [10, 11] {
            p.major_skill_ups_since_level = gains;
            assert!(eligible(&bed, &p, 10));
            assert!(!eligible(
                &RestEnded {
                    sleep: false,
                    hours: 1
                },
                &p, 10
            ));
            assert!(!eligible(
                &RestEnded {
                    sleep: true,
                    hours: 0
                },
                &p, 10
            ));
        }
    }

    #[test]
    fn native_motion_never_reaches_accumulation() {
        use bevy::input::mouse::{AccumulatedMouseMotion, MouseMotion};
        let mut app = App::new();
        app.add_plugins(bevy::input::InputPlugin)
            .add_systems(PreUpdate, discard_motion.before(bevy::input::InputSystems));
        app.world_mut()
            .write_message(MouseMotion { delta: Vec2::ONE });
        app.update();
        assert_eq!(
            app.world().resource::<AccumulatedMouseMotion>().delta,
            Vec2::ZERO
        );
    }

    #[test]
    fn unattended_flags_are_exact() {
        for flag in [
            "--pilot",
            "--screenshot=x",
            "--run-seconds",
            "--pilot-batch",
        ] {
            assert!(capture_flag(flag));
        }
        assert!(!capture_flag("--play"));
        assert!(!capture_flag("--pilot-speed"));
    }

    #[test]
    fn misc_archive_is_base_only_in_tes4() {
        assert!(fnv_vfs::is_game_archive_for("Oblivion - Misc.bsa", true));
        assert!(!fnv_vfs::is_game_archive_for("Oblivion - Misc.bsa", false));
        assert!(!fnv_vfs::is_game_archive_for("CustomHUD.bsa", true));
    }
}

/// Residents::drive spawns TES4 actors when `all` is enabled, so the cell streamer
/// must stand down (`manage_actors = true`) to avoid spawning duplicate twins.
pub fn resident_owns_actors(_oblivion: bool, all: bool) -> bool {
    all
}

#[test]
fn imperial_dungeon_actors_stay_with_residents_when_all_packages_active() {
    assert!(resident_owns_actors(true, true));
    assert!(!resident_owns_actors(true, false));
    assert!(resident_owns_actors(false, true));
    assert!(!resident_owns_actors(false, false));
}

pub(crate) fn fallout_wheel(oblivion: bool) -> bool {
    !oblivion
}

#[test]
fn oblivion_wheel_excludes_amber_input() {
    assert!(!fallout_wheel(true));
    assert!(fallout_wheel(false));
}

/// Direct --new-game bypasses the title's PlayIntro event.
pub(crate) fn direct_intro(
    new_game: Option<Res<crate::script::NewGame>>,
    title: Option<Res<crate::main_menu::MainMenuStart>>,
    start: Res<crate::game_start::GameStart>,
    data: Option<Res<nvf_assets::GameData>>,
    mut paused: ResMut<crate::pause::Paused>,
    mut next: ResMut<NextState<PlayState>>,
    mut films: MessageWriter<crate::intro::PlayIntro>,
) {
    if new_game.is_some() && title.is_none()
        && start.intro.as_ref().is_some_and(|file| data.as_ref().is_some_and(|d| d.vfs.loose_path(file).is_some()))
    {
        paused.0 = true;
        next.set(PlayState::Menu);
        films.write(crate::intro::PlayIntro { asked_frame: 0 });
    }
}
