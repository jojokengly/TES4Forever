use bevy::prelude::*;
use fnv_sim::FormId;
use nvf_oblivion::ai::{OblivionAiSystemState, OblivionNpcAiState};
use nvf_oblivion::ai_save_plugin::AiSavePlugin;
use nvf_oblivion::oblivion_combat::{OblivionCombatPlugin, OblivionCombatState};
use nvf_oblivion::oblivion_magic::{OblivionMagicPlugin, OblivionMagicRuntime};
use nvf_oblivion::oblivion_menu::OblivionMenuState;
use nvf_play::save::SaveHooks;

fn session() -> App {
    let mut app = App::new();
    app.init_resource::<OblivionAiSystemState>()
        .init_resource::<OblivionMenuState>()
        .add_plugins((AiSavePlugin, OblivionCombatPlugin, OblivionMagicPlugin));
    app
}

#[test]
fn wave_h_live_ai_adapter() {
    let mut app = session();
    let id = FormId(0x01000001);
    let package = FormId(0x01000002);
    let world = app.world_mut();
    let mut state = world.resource_mut::<OblivionAiSystemState>();
    state.player_bounty = 55;
    state.npcs.insert(
        id,
        OblivionNpcAiState {
            form_id: id,
            completed_daily_packages: [package].into(),
            packages_completed: 4,
            ..Default::default()
        },
    );
    world.resource_mut::<OblivionCombatState>().blocking = true;
    world.resource_mut::<OblivionMenuState>().active_spell = Some(package);
    world
        .resource_mut::<OblivionMagicRuntime>()
        .item_charges
        .insert(id, 25.0);
    let hooks = &world.resource::<SaveHooks>().0;
    assert_eq!(hooks.len(), 3);
    nvf_assets::data::set_oblivion_game(false);
    assert!(hooks.iter().all(|h| (h.save)(world).is_none()));
    nvf_assets::data::set_oblivion_game(true);
    let mut cold = session();
    for hook in hooks {
        let payload = (hook.save)(world).unwrap();
        (hook.load)(cold.world_mut(), &payload);
    }
    nvf_assets::data::set_oblivion_game(false);
    let restored = cold.world();
    let ai = restored.resource::<OblivionAiSystemState>();
    assert_eq!(ai.player_bounty, 55);
    assert_eq!(ai.npcs[&id].packages_completed, 4);
    assert!(ai.npcs[&id].completed_daily_packages.contains(&package));
    assert!(restored.resource::<OblivionCombatState>().blocking);
    assert_eq!(
        restored.resource::<OblivionMenuState>().active_spell,
        Some(package)
    );
    assert_eq!(
        restored.resource::<OblivionMagicRuntime>().item_charges[&id],
        25.0
    );
}
