//! Native Oblivion (TES4) Bevy state, UI/HUD/Options/Pause/Title, combat, magic,
//! pure render/AI/world helpers, standalone systems, and unit tests decoupled from
//! monolithic `nvf-play` and `nvforever`.
//!
//! Keeping Oblivion Bevy state, UI, gameplay systems, helpers, and unit tests here
//! keeps `nvf-play` and `nvforever` lean and upstream-mergeable while making Oblivion
//! `cargo nextest -p nvf-oblivion` iteration fast.

pub mod ai;
pub mod magic_contact;
pub mod scroll;
pub mod resident_schedule;
pub mod locomotion;
pub mod nav;
pub mod navmesh;
pub mod pilot;
pub mod steering;
pub mod ai_save_plugin;
pub mod combat_render;
pub mod equipment_pose;
pub mod torch;
pub mod havok_objects;
pub mod landscape;
pub mod lighting;
pub mod magic_render;
pub mod moons;
pub mod oblivion_actor_fire;
pub mod oblivion_ai_save;
pub mod oblivion_combat;
pub mod oblivion_combat_hooks;
pub mod oblivion_death;
pub mod oblivion_draw_hooks;
pub mod oblivion_flip_anim;
pub mod oblivion_functional_probe;
pub mod oblivion_gmsts;
pub mod oblivion_hud;
pub mod oblivion_lip_sync;
pub mod oblivion_lockpick_input;
pub mod oblivion_magic;
pub mod oblivion_menu;
pub mod oblivion_options;
pub mod oblivion_pause;
pub mod oblivion_telemetry;
pub mod oblivion_test_aid;
pub mod oblivion_title;
pub mod oblivion_wait_controls;
pub mod player_pose_metrics;
#[cfg(test)]
pub(crate) mod test_fixtures;
#[cfg(test)]
mod playtest5_tests;
#[cfg(test)]
mod playtest6_tests;
#[cfg(test)]
mod playtest7_tests;
#[cfg(test)]
mod playtest8_tests;
#[cfg(test)]
mod playtest9_tests;
#[cfg(test)]
mod playtest10_tests;
#[cfg(test)]
mod playtest11_tests;
#[cfg(test)]
mod playtest12_tests;
#[cfg(test)]
mod playtest13_tests;
#[cfg(test)]
mod w13_wiring_tests;
#[cfg(test)]
mod generic_world_combat_ui_tests;
#[cfg(test)]
mod pathing_3modes_tests;
#[cfg(test)]
mod nav_ai_controls_tests;
#[cfg(test)]
mod same_cell_door_drop_tests;
#[cfg(test)]
mod wave6v_visual_parity_tests;
#[cfg(test)]
mod wave6v_p1_tests;

#[cfg(test)]
mod t149b_tests;
#[cfg(test)]
mod frenzy_sync_tests;
#[cfg(test)]
mod t14_wave4_tests;
#[cfg(test)]
mod t15_wave4_tests;
#[cfg(test)]
mod t16_wave4_tests;
#[cfg(test)]
mod t18_wave5_tests;
#[cfg(test)]
mod t19_wave5_tests;
#[cfg(test)]
mod t20_wave5_tests;
pub mod world;
pub mod riding;

pub use oblivion_flip_anim::OblivionFlipAnimPlugin;

use bevy::prelude::*;

/// Master Bevy plugin registering all Native Oblivion (TES4) play-mode gameplay,
/// UI, HUD, Options, Pause, Title, Combat, Magic, Lip-Sync, GMST, and test-aid
/// systems on top of `nvf_play::PlayPlugin`.
///
/// Every runtime system inside this plugin is strictly gated on
/// [`nvf_assets::data::oblivion_game`] so Fallout: New Vegas and TTW incur zero
/// behavior changes.
pub struct OblivionPlayPlugin;

impl Plugin for OblivionPlayPlugin {
    fn build(&self, app: &mut App) {
        app.add_message::<nvf_play::activate::OblivionActivateEvent>()
            .add_message::<nvf_play::ui_sounds::PlayOblivionUiSfx>();
        app.add_plugins((
            nav::OblivionNavPlugin,
            oblivion_gmsts::OblivionGmstsPlugin,
            oblivion_lip_sync::OblivionLipSyncPlugin,
            oblivion_combat::OblivionCombatPlugin,
            oblivion_magic::OblivionMagicPlugin,
        ));
        // `OblivionCombatRenderPlugin` registers `OblivionFlipAnimPlugin` unconditionally
        // for both play and non-play TES4 rendering; ensure it is also present for
        // standalone `OblivionPlayPlugin` setups without triggering Bevy's duplicate panic.
        ensure_flip_anim_plugin(app);
        app.add_systems(
            Update,
            lighting::sync_oblivion_dialogue_portrait_fill
                .after(nvf_play::PlaySet::Sync)
                .run_if(nvf_assets::data::oblivion_game),
        );
        oblivion_combat_hooks::install(app);
        app.configure_sets(Update, nvf_play::combat::CombatSteps.run_if(world_unheld));
        app.add_systems(
            Update,
            (
                ai::sync_prison_wall.run_if(nvf_assets::data::oblivion_game),
                pilot::auto_confirm_chargen_for_pilot
                    .after(nvf_play::chargen::ChargenSet)
                    .run_if(resource_exists::<pilot::PilotActive>),
            ),
        );
        oblivion_hud::add_systems(app);
        oblivion_menu::install(app);
        oblivion_pause::install(app);
        oblivion_death::install(app);
        oblivion_title::install(app);
        oblivion_lockpick_input::install(app);
        oblivion_draw_hooks::install(app);
        oblivion_telemetry::install(app);
        oblivion_test_aid::install(app);
        nvf_play::save::add_reset_hook(app, oblivion_ai_save::reset_runtime);
    }
}


/// Amortize Main/Update over up to four 60 Hz ticks. The fixed schedules and
/// the player physics stepper still consume the full duration. Keep loading,
/// menu input, and other games on single ticks.
pub fn pilot_ticks(world: &World, ticks: u32) -> impl Iterator<Item = u32> {
    let batch = nvf_assets::data::oblivion_game()
        && world.get_resource::<State<nvf_play::PlayState>>().is_some_and(|s| *s.get() == nvf_play::PlayState::Playing)
        && !world.get_resource::<nvf_play::loading::Loading>().is_some_and(|s| s.active());
    tick_groups(ticks, batch)
}

fn tick_groups(ticks: u32, batch: bool) -> impl Iterator<Item = u32> {
    let stride = if batch && ticks >= 4 { 4 } else { 1 };
    (0..ticks).step_by(stride).map(move |i| (ticks - i).min(stride as u32))
}

#[cfg(test)]
#[test]
fn pilot_preserves_fixed_tick_budget() {
    for ticks in 1..=12 {
        assert_eq!(tick_groups(ticks, true).sum::<u32>(), ticks);
        assert_eq!(tick_groups(ticks, false).count(), ticks as usize);
    }
    assert_eq!(tick_groups(8, true).collect::<Vec<_>>(), [4, 4]);
}


#[derive(Resource)]
struct FastExteriorPilot;

/// Keep shadow visibility and its caster filter on every Main update.
/// Streaming can retire meshes between pilot ticks and Bevy uses the
/// light scan to mark shadow-only meshes visible before extraction.
pub fn install_pilot_exterior(app: &mut App, speed: f64) {
    if speed > 1.0 && nvf_assets::data::oblivion_game() {
        app.insert_resource(FastExteriorPilot);
    }
}

pub fn exterior_visuals(world: &World, mut cadence: Local<u8>) -> bool {
    if world.contains_resource::<pilot::Turbo>() { return false; }
    let active = world.contains_resource::<FastExteriorPilot>()
        && world.get_resource::<nvf_play::Location>().is_some_and(|l| l.interior.is_none())
        && world.get_resource::<State<nvf_play::PlayState>>().is_some_and(|s| *s.get() == nvf_play::PlayState::Playing)
        && !world.get_resource::<nvf_play::loading::Loading>().is_some_and(|l| l.active());
    let first = world.get_resource::<bevy::pbr::FirstRenderSubstep>().is_none_or(|s| s.0);
    visual_due(active, first, &mut cadence)
}

fn visual_due(active: bool, first: bool, cadence: &mut u8) -> bool {
    if !active {
        *cadence = 0;
        return true;
    }
    if !first { return false; }
    let due = *cadence == 0;
    *cadence = (*cadence + 1) % 3;
    due
}

#[test]
fn fast_exterior_cadence_ignores_substeps_and_resets_on_travel() {
    let mut phase = 0;
    for expected in [true, false, false, true] {
        assert_eq!(visual_due(true, true, &mut phase), expected);
        assert!(!visual_due(true, false, &mut phase));
    }
    assert!(visual_due(false, false, &mut phase));
    assert!(visual_due(true, true, &mut phase));
}

/// Native character cards and Oblivion modal submenus (Enchanting, Spellmaking, Guard
/// Arrest, `B44`) are modal and must pause Oblivion combat and AI steps even on the frame
/// they open (`ExternalModalOverlay`). Leave input, UI and streaming running so Done and
/// load cleanup still work.
pub fn world_unheld(
    menus: Option<Res<nvf_play::chargen::ChargenMenus>>,
    external_modal: Option<Res<nvf_play::ExternalModalOverlay>>,
) -> bool {
    !matches!(
        menus.as_deref().and_then(|m| m.open.as_ref()),
        Some(nvf_play::chargen::OpenMenu::Oblivion(_))
    ) && !external_modal.is_some_and(|m| m.0)
}

#[cfg(test)]
mod t269_slice_a_tests;

#[cfg(test)]
mod speedtree_live_parity_tests;

#[cfg(test)]
mod lockpick_refusal_tests;

#[cfg(test)]
mod playtest_group2_tests;

#[cfg(test)]
mod early_stage_tests;
#[cfg(test)]
mod opening_tests;

#[cfg(test)]
mod riding_tests;

#[cfg(test)]
mod perf_sweep_tests;

#[cfg(test)]
mod t137a_ammo_pack_onadd_tests;

#[cfg(test)]
mod t08_wave2_tests;

#[cfg(test)]
mod t12_wave3_tests;

/// Adds [`OblivionFlipAnimPlugin`] if not already registered (e.g. by
/// `OblivionCombatRenderPlugin`, which installs it unconditionally for both play and
/// non-play TES4 rendering).
fn ensure_flip_anim_plugin(app: &mut App) {
    if !app.is_plugin_added::<OblivionFlipAnimPlugin>() {
        app.add_plugins(OblivionFlipAnimPlugin);
    }
}

#[cfg(test)]
mod flip_anim_registration_tests {
    use super::*;

    #[test]
    fn ensure_flip_anim_plugin_registers_once_and_skips_when_already_added() {
        let mut standalone = App::new();
        ensure_flip_anim_plugin(&mut standalone);
        assert!(standalone.is_plugin_added::<OblivionFlipAnimPlugin>());

        let mut with_combat_render = App::new();
        with_combat_render.add_plugins(OblivionFlipAnimPlugin);
        ensure_flip_anim_plugin(&mut with_combat_render);
        assert!(with_combat_render.is_plugin_added::<OblivionFlipAnimPlugin>());
    }
}
