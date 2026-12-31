//! Native Oblivion world Bevy host adapter (`nvforever` scene/model/actor bridge).
//!
//! Pure world state, asset catalogs, formulas, and unit tests live in `nvf_oblivion::world`.

use crate::limbs::ActorRig;
use crate::locomotion::Locomotion;
use crate::oblivion_ai::OblivionAiSystemState;
use crate::sky::SkyState;
use crate::water::DistantWater;
use crate::world::WorldData;
use bevy::light::{NotShadowCaster, NotShadowReceiver};
use bevy::prelude::*;
use fnv_game::oblivion_living_world::{
    acrobatics_jump_fatigue_cost, apply_skill_use_event, can_mount_while_encumbered,
    compute_oblivion_movement_speed, compute_stealth_detection,
    decode_leveled_list_with_plugin_index, evaluate_mastery_perks,
    pickpocket_effective_chance, record_oblivion_skill_xp_on_game,
    resolve_leveled_list, stealth_alert_tier,
    tick_oblivion_vitals_guarded,
    AyleidTrapState, FloraNode, HorseState, NirnrootTracker,
    OblivionMovementInputs, SkillUseEvent, SneakAttackKind,
    StealthEyeInputs, StealthStatus, DEFAULT_HOURS_TO_RESPAWN_CELL,
};
use fnv_game::oblivion_rpg::{OblivionAttribute, OblivionCharacterState, OblivionSkill};
use fnv_game::oblivion_systems::HorseDef;
use fnv_sim::FormId;
use nvf_assets::model::ModelCtx;
use nvf_play::activate::{HudMessage, OblivionActivateEvent, OblivionActivateKind};
use nvf_play::drowning::PlayerBreath;
use nvf_oblivion::oblivion_magic::OblivionMagicRuntime;
use nvf_play::phys::PhysState;
use nvf_play::player::{MoveIntent, Player};
use nvf_play::script::ScriptState;
use nvf_play::sfx::{LoopSound, PlaySoundPath, ScriptSounds};
use nvf_play::sim::SimState;
use nvf_play::wait::OpenWait;
use nvf_play::{space, Location, OpenContainer, RefChanged};

pub use nvf_oblivion::world::*;

/// Bevy plugin registering Oblivion world-environment resources and live update systems.
pub struct OblivionWorldPlugin;

/// JSON wire format for `oblivion_world_v1` save hook (zero Bevy `Entity` IDs).
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
struct SavedOblivionWorldCaches {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mounted_horse_ref: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    horse_state: Option<HorseState>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    shadowmere_storage: std::collections::BTreeMap<FormId, u32>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    reported_horse_thefts: std::collections::BTreeSet<(FormId, FormId)>,
    #[serde(default)]
    respawn_tracker: fnv_game::oblivion_living_world::CellRespawnTracker,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    active_cell_id: Option<u32>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    flora_nodes: std::collections::BTreeMap<FormId, FloraNode>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    harvested_refs: std::collections::BTreeSet<u32>,
    #[serde(default)]
    nirnroot: NirnrootTracker,
    #[serde(default)]
    ayleid_wells: fnv_game::oblivion_living_world::AyleidWellTracker,
    #[serde(default)]
    doomstones: fnv_game::oblivion_living_world::DoomstoneTracker,
    #[serde(default)]
    runestones: fnv_game::oblivion_living_world::RunestoneTracker,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    traps: std::collections::BTreeMap<FormId, AyleidTrapState>,
    #[serde(default)]
    well_rng_counter: u64,
    #[serde(default)]
    sneaking: bool,
    #[serde(default)]
    detection_level: f32,
    #[serde(default)]
    pickpocket_cooldowns: fnv_game::oblivion_living_world::PickpocketCooldownTracker,
    #[serde(default = "default_torch_burn_secs")]
    torch_remaining_burn_secs: f32,
    #[serde(default)]
    torch_submerged_extinguished: bool,
    #[serde(default)]
    torch_active_instance_id: u32,
    #[serde(default)]
    torch_remaining_by_instance: std::collections::BTreeMap<u32, f32>,
}

const fn default_torch_burn_secs() -> f32 {
    DEFAULT_TORCH_BURN_SECS
}

impl From<OblivionWorldCacheSnapshot> for SavedOblivionWorldCaches {
    fn from(s: OblivionWorldCacheSnapshot) -> Self {
        Self {
            mounted_horse_ref: s.mounted_horse_ref,
            horse_state: s.horse_state,
            shadowmere_storage: s.shadowmere_storage,
            reported_horse_thefts: s.reported_horse_thefts,
            respawn_tracker: s.respawn_tracker,
            active_cell_id: s.active_cell_id,
            flora_nodes: s.flora_nodes,
            harvested_refs: s.harvested_refs,
            nirnroot: s.nirnroot,
            ayleid_wells: s.ayleid_wells,
            doomstones: s.doomstones,
            runestones: s.runestones,
            traps: s.traps,
            well_rng_counter: s.well_rng_counter,
            sneaking: s.sneaking,
            detection_level: s.detection_level,
            pickpocket_cooldowns: s.pickpocket_cooldowns,
            torch_remaining_burn_secs: s.torch_remaining_burn_secs,
            torch_submerged_extinguished: s.torch_submerged_extinguished,
            torch_active_instance_id: s.torch_active_instance_id,
            torch_remaining_by_instance: s.torch_remaining_by_instance,
        }
    }
}

impl From<SavedOblivionWorldCaches> for OblivionWorldCacheSnapshot {
    fn from(s: SavedOblivionWorldCaches) -> Self {
        Self {
            mounted_horse_ref: s.mounted_horse_ref,
            horse_state: s.horse_state,
            shadowmere_storage: s.shadowmere_storage,
            reported_horse_thefts: s.reported_horse_thefts,
            respawn_tracker: s.respawn_tracker,
            active_cell_id: s.active_cell_id,
            flora_nodes: s.flora_nodes,
            harvested_refs: s.harvested_refs,
            nirnroot: s.nirnroot,
            ayleid_wells: s.ayleid_wells,
            doomstones: s.doomstones,
            runestones: s.runestones,
            traps: s.traps,
            well_rng_counter: s.well_rng_counter,
            sneaking: s.sneaking,
            detection_level: s.detection_level,
            pickpocket_cooldowns: s.pickpocket_cooldowns,
            torch_remaining_burn_secs: s.torch_remaining_burn_secs,
            torch_submerged_extinguished: s.torch_submerged_extinguished,
            torch_active_instance_id: s.torch_active_instance_id,
            torch_remaining_by_instance: s.torch_remaining_by_instance,
        }
    }
}

/// Save hook persisting live Oblivion world caches (horse, respawn timers,
/// flora/harvested refs, traps, Nirnroot/wells/doomstones/runestones, stealth, torch burn).
/// Strictly gated on `oblivion_game()` and never serializes Bevy `Entity` IDs.
pub const SAVE_HOOK: nvf_play::save::SaveHook = nvf_play::save::SaveHook {
    key: "oblivion_world_v1",
    save: save_oblivion_world_hook,
    load: load_oblivion_world_hook,
    remap: Some(remap_oblivion_world_hook),
};

fn remap_form_str(v: &mut serde_json::Value, r: &fnv_save::PluginRemap) -> bool {
    if let Some(s) = v.as_str() {
        if let Ok(fid) = s.parse::<FormId>() {
            if let Some(mapped) = r.map(fid.0) {
                *v = serde_json::Value::from(FormId(mapped).to_string());
                return true;
            }
            return false;
        }
    }
    true
}

fn remap_form_map_keys(obj: &mut serde_json::Map<String, serde_json::Value>, r: &fnv_save::PluginRemap) {
    let entries = std::mem::take(obj);
    for (k, val) in entries {
        if let Ok(fid) = k.parse::<FormId>() {
            if let Some(mapped) = r.map(fid.0) {
                obj.insert(FormId(mapped).to_string(), val);
            }
        } else {
            obj.insert(k, val);
        }
    }
}

fn remap_form_array(arr: &mut Vec<serde_json::Value>, r: &fnv_save::PluginRemap) {
    arr.retain_mut(|item| remap_form_str(item, r));
}

fn remap_oblivion_world_hook(v: &mut serde_json::Value, r: &fnv_save::PluginRemap) {
    let Some(root) = v.as_object_mut() else {
        return;
    };
    if let Some(u) = root.get("mounted_horse_ref").and_then(serde_json::Value::as_u64) {
        match r.map(u as u32) {
            Some(m) => {
                root.insert("mounted_horse_ref".to_string(), serde_json::Value::from(m));
            }
            None => {
                root.remove("mounted_horse_ref");
                root.remove("horse_state");
            }
        }
    }
    if let Some(hs) = root.get_mut("horse_state").and_then(serde_json::Value::as_object_mut) {
        if let Some(fid_v) = hs.get_mut("form_id") {
            let _ = remap_form_str(fid_v, r);
        }
    }
    if let Some(u) = root.get("active_cell_id").and_then(serde_json::Value::as_u64) {
        match r.map(u as u32) {
            Some(m) => {
                root.insert("active_cell_id".to_string(), serde_json::Value::from(m));
            }
            None => {
                root.remove("active_cell_id");
            }
        }
    }
    if let Some(m) = root.get_mut("shadowmere_storage").and_then(serde_json::Value::as_object_mut) {
        remap_form_map_keys(m, r);
    }
    if let Some(arr) = root
        .get_mut("reported_horse_thefts")
        .and_then(serde_json::Value::as_array_mut)
    {
        arr.retain_mut(|entry| {
            let Some(pair) = entry.as_array_mut() else {
                return false;
            };
            if pair.len() != 2 {
                return false;
            }
            remap_form_str(&mut pair[0], r) && remap_form_str(&mut pair[1], r)
        });
    }
    if let Some(rt) = root.get_mut("respawn_tracker").and_then(serde_json::Value::as_object_mut) {
        for key in ["last_visited_hour", "last_departed_hour"] {
            if let Some(m) = rt.get_mut(key).and_then(serde_json::Value::as_object_mut) {
                remap_form_map_keys(m, r);
            }
        }
        if let Some(arr) = rt.get_mut("cleared_cells").and_then(serde_json::Value::as_array_mut) {
            remap_form_array(arr, r);
        }
    }
    if let Some(fnodes) = root.get_mut("flora_nodes").and_then(serde_json::Value::as_object_mut) {
        remap_form_map_keys(fnodes, r);
        for val in fnodes.values_mut() {
            if let Some(node) = val.as_object_mut() {
                if let Some(fid_v) = node.get_mut("form_id") {
                    let _ = remap_form_str(fid_v, r);
                }
                if let Some(ing_v) = node.get_mut("ingredient") {
                    let _ = remap_form_str(ing_v, r);
                }
            }
        }
    }
    if let Some(arr) = root.get_mut("harvested_refs").and_then(serde_json::Value::as_array_mut) {
        *arr = arr
            .iter()
            .filter_map(|x| x.as_u64().and_then(|n| r.map(n as u32)).map(serde_json::Value::from))
            .collect();
    }
    if let Some(nirn) = root.get_mut("nirnroot").and_then(serde_json::Value::as_object_mut) {
        if let Some(arr) = nirn.get_mut("collected").and_then(serde_json::Value::as_array_mut) {
            remap_form_array(arr, r);
        }
    }
    if let Some(wells) = root.get_mut("ayleid_wells").and_then(serde_json::Value::as_object_mut) {
        if let Some(m) = wells.get_mut("last_used_day").and_then(serde_json::Value::as_object_mut) {
            remap_form_map_keys(m, r);
        }
    }
    if let Some(m) = root.get_mut("traps").and_then(serde_json::Value::as_object_mut) {
        remap_form_map_keys(m, r);
    }
    if let Some(pp) = root.get_mut("pickpocket_cooldowns").and_then(serde_json::Value::as_object_mut) {
        if let Some(m) = pp.get_mut("caught_on_day").and_then(serde_json::Value::as_object_mut) {
            remap_form_map_keys(m, r);
        }
    }
}

fn save_oblivion_world_hook(world: &World) -> Option<serde_json::Value> {
    if !nvf_assets::data::oblivion_game() {
        return None;
    }
    let horse = world.get_resource::<OblivionHorseMountState>()?;
    let leveled = world.get_resource::<OblivionLeveledWorldState>()?;
    let interactables = world.get_resource::<OblivionInteractablesState>()?;
    let stealth = world.get_resource::<OblivionStealthState>()?;
    let mut snap = snapshot_oblivion_world_caches(horse, leveled, interactables, stealth);
    if let Some(torch) = world.get_resource::<OblivionTorchState>() {
        snapshot_torch_into(&mut snap, torch);
    }
    let wire = SavedOblivionWorldCaches::from(snap);
    serde_json::to_value(wire).ok()
}

fn load_oblivion_world_hook(world: &mut World, value: &serde_json::Value) {
    if !nvf_assets::data::oblivion_game() {
        return;
    }
    let Ok(wire) = serde_json::from_value::<SavedOblivionWorldCaches>(value.clone()) else {
        return;
    };
    let snap = OblivionWorldCacheSnapshot::from(wire);
    let mut horse = world.get_resource::<OblivionHorseMountState>().cloned().unwrap_or_default();
    let mut leveled = world.get_resource::<OblivionLeveledWorldState>().cloned().unwrap_or_default();
    let mut interactables = world.get_resource::<OblivionInteractablesState>().cloned().unwrap_or_default();
    let mut stealth = world.get_resource::<OblivionStealthState>().cloned().unwrap_or_default();
    hydrate_oblivion_world_caches(&snap, &mut horse, &mut leveled, &mut interactables, &mut stealth);
    if let Some(mut r) = world.get_resource_mut::<OblivionTorchState>() {
        hydrate_torch_from(&snap, &mut r);
    }
    if let Some(mut r) = world.get_resource_mut::<OblivionHorseMountState>() {
        *r = horse;
    }
    if let Some(mut r) = world.get_resource_mut::<OblivionLeveledWorldState>() {
        *r = leveled;
    }
    if let Some(mut r) = world.get_resource_mut::<OblivionInteractablesState>() {
        *r = interactables;
    }
    if let Some(mut r) = world.get_resource_mut::<OblivionStealthState>() {
        *r = stealth;
    }
}

fn reset_oblivion_world_hook(world: &mut World) {
    if !nvf_assets::data::oblivion_game() {
        return;
    }
    let mut horse = world.get_resource::<OblivionHorseMountState>().cloned().unwrap_or_default();
    let mut leveled = world.get_resource::<OblivionLeveledWorldState>().cloned().unwrap_or_default();
    let mut interactables = world.get_resource::<OblivionInteractablesState>().cloned().unwrap_or_default();
    let mut stealth = world.get_resource::<OblivionStealthState>().cloned().unwrap_or_default();
    reset_oblivion_world_caches(&mut horse, &mut leveled, &mut interactables, &mut stealth);
    if let Some(mut r) = world.get_resource_mut::<OblivionHorseMountState>() {
        *r = horse;
    }
    if let Some(mut r) = world.get_resource_mut::<OblivionLeveledWorldState>() {
        *r = leveled;
    }
    if let Some(mut r) = world.get_resource_mut::<OblivionInteractablesState>() {
        *r = interactables;
    }
    if let Some(mut r) = world.get_resource_mut::<OblivionStealthState>() {
        *r = stealth;
    }
}

impl Plugin for OblivionWorldPlugin {
    fn finish(&self, app: &mut App) {
        // The standalone host installs the combat and magic render plugins too.
        // Their readers/writers need empty queues even with no gameplay producers.
        // Check after all plugins build, since PlayPlugin is registered later.
        if !nvf_assets::data::oblivion_game() || app.world().contains_resource::<State<nvf_play::PlayState>>() {
            return;
        }
        use nvf_oblivion::oblivion_combat::{
            OblivionAnimRequest, OblivionArrowImpact, OblivionArrowSpawnRequest,
            OblivionCombatSfxRequest, OblivionShieldSparkRequest,
        };
        use nvf_oblivion::oblivion_magic::{
            OblivionBoundEquipRequest, OblivionBoundExpireRequest, OblivionEfshVisualRequest,
            OblivionMagicImpactEvent, OblivionMagicProjectileSpawn, OblivionMagicSfxRequest,
            OblivionSpellCastRequest, OblivionSummonDespawnRequest, OblivionSummonSpawnRequest,
        };
        app.add_message::<PlaySoundPath>()
            .add_message::<nvf_play::combat::ActorStrike>()
            .add_message::<OblivionAnimRequest>()
            .add_message::<OblivionArrowImpact>()
            .add_message::<OblivionArrowSpawnRequest>()
            .add_message::<OblivionCombatSfxRequest>()
            .add_message::<OblivionShieldSparkRequest>()
            .add_message::<OblivionBoundEquipRequest>()
            .add_message::<OblivionBoundExpireRequest>()
            .add_message::<OblivionEfshVisualRequest>()
            .add_message::<OblivionMagicImpactEvent>()
            .add_message::<OblivionMagicProjectileSpawn>()
            .add_message::<OblivionMagicSfxRequest>()
            .add_message::<OblivionSpellCastRequest>()
            .add_message::<OblivionSummonDespawnRequest>()
            .add_message::<OblivionSummonSpawnRequest>();
    }

    fn build(&self, app: &mut App) {
        nvf_play::save::add_save_hook(app, SAVE_HOOK);
        nvf_play::save::add_reset_hook(app, reset_oblivion_world_hook);
        app.init_resource::<OblivionTorchState>()
            .init_resource::<OblivionWaterEnvState>()
            .init_resource::<OblivionWeatherState>()
            .init_resource::<OblivionHorseMountState>()
            .init_resource::<OblivionLeveledWorldState>()
            .init_resource::<OblivionStealthState>()
            .init_resource::<OblivionProgressionRuntime>()
            .init_resource::<OblivionInteractablesState>()
            .add_systems(
                Update,
                (sync_oblivion_torch_visuals, sync_oblivion_torch_light)
                    .chain()
                    .after(tick_oblivion_world)
                    .after(nvf_play::player::BodySet)
                    .run_if(nvf_assets::data::oblivion_game)
                    .run_if(resource_exists::<State<nvf_play::PlayState>>),
            )
            .add_systems(
                Update,
                (
                    tick_oblivion_world,
                    sync_oblivion_sky_and_weather_vfx.run_if(crate::pilot_frame::first_substep),
                    sync_oblivion_cell_leveled_spawns,
                    tick_oblivion_rpg_and_stealth,
                    tick_live_contacts,
                )
                    .chain()
                    // Standalone screenshots have no play message queues or state.
                    .run_if(resource_exists::<State<nvf_play::PlayState>>),
            )
            .add_systems(
                Update,
                (
                    handle_oblivion_world_activations,
                    handle_oblivion_jail_sleep_release,
                    sync_flora_visibility.run_if(crate::pilot_frame::first_substep),
                )
                    .chain()
                    // Run strictly after `PlaySet::Activation` so `OblivionActivateEvent`
                    // emitted on `[E]` press (horses, flora, beds, stones) is consumed on
                    // the exact same frame instead of racing or delaying across frames.
                    .after(nvf_play::PlaySet::Activation)
                    .run_if(resource_exists::<State<nvf_play::PlayState>>),
            )
            .add_systems(
                Update,
                (nvf_oblivion::riding::reconcile::<ActorRig>, sync_oblivion_horse_mount, nvf_oblivion::riding::drive, pose_mounted_horse)
                    .chain()
                    .after(nvf_play::player::MoveStep::Costs)
                    .run_if(|gate: OblivionPlayGate| gate.is_playing() && nvf_assets::data::oblivion_game())
                    .after(nvf_play::PlaySet::Input)
                    .before(nvf_play::PlaySet::Physics)
                    .run_if(resource_exists::<State<nvf_play::PlayState>>),
            );
    }
}

fn sync_flora_visibility(
    state: Res<OblivionInteractablesState>,
    mut plants: Query<(&crate::world::FloraVisual, &mut Visibility)>,
) {
    for (plant, mut visibility) in &mut plants {
        visibility.set_if_neq(if state.harvested_refs.contains(&plant.0) || state.nirnroot.is_collected(FormId(plant.0)) {
            Visibility::Hidden
        } else {
            Visibility::Inherited
        });
    }
}

/// Disjoint synthetic `SOUN` FormID range for Oblivion looping ambient/torch beds.
/// Disjoint from plugin indices (`0x00..=0xFD`), JG9 (`0xFFF0_0000..`), and `PlaySoundPath` (`0xFFF1_0000..`).
const OBLIVION_LOOP_SOUND_BASE: u32 = 0xFFF2_0000;
const OBLIVION_TORCH_LOOP_ID: FormId = FormId(OBLIVION_LOOP_SOUND_BASE);
const OBLIVION_WEATHER_LOOP_BASE: u32 = OBLIVION_LOOP_SOUND_BASE + 16;

fn play_sfx_write(writer: &mut MessageWriter<PlaySoundPath>, raw: &str) {
    writer.write(PlaySoundPath {
        path: strip_sound_prefix(raw),
        at: None,
    });
}

fn strip_sound_prefix(raw: &str) -> String {
    let lower = raw.to_ascii_lowercase();
    lower
        .strip_prefix("data\\sound\\")
        .or_else(|| lower.strip_prefix("sound\\"))
        .unwrap_or(&lower)
        .to_string()
}

#[derive(Default)]
struct OblivionWorldAudioLocals {
    last_weather_beds: Vec<&'static str>,
    weather_loop_ids: std::collections::BTreeMap<String, FormId>,
    registered_loops: std::collections::BTreeSet<FormId>,
    torch_loop_on: bool,
}

#[derive(bevy::ecs::system::SystemParam)]
struct OblivionPlayGate<'w> {
    play_state: Option<Res<'w, State<nvf_play::PlayState>>>,
    paused: Option<Res<'w, nvf_play::pause::Paused>>,
    loading: Option<Res<'w, nvf_play::loading::Loading>>,
    external_modal: Option<Res<'w, nvf_play::ExternalModalOverlay>>,
}

impl OblivionPlayGate<'_> {
    fn is_playing(&self) -> bool {
        self.play_state
            .as_deref()
            .is_none_or(|s| *s.get() == nvf_play::PlayState::Playing)
            && !self.paused.as_deref().is_some_and(|p| p.0)
            && !self.loading.as_deref().is_some_and(|l| l.active())
            && !self.external_modal.as_deref().is_some_and(|m| m.0)
    }
}

#[derive(bevy::ecs::system::SystemParam)]
struct OblivionActivationPlayerCtx<'w> {
    controls: Option<ResMut<'w, nvf_play::control::PlayerControl>>,
    movement: Option<ResMut<'w, nvf_play::player::MoveIntent>>,
    player: Option<ResMut<'w, Player>>,
    phys: Option<ResMut<'w, PhysState>>,
}

#[derive(bevy::ecs::system::SystemParam)]
struct OblivionWorldAudio<'w, 's> {
    script_sounds: Option<ResMut<'w, ScriptSounds>>,
    play_sfx: MessageWriter<'w, PlaySoundPath>,
    loop_sfx: MessageWriter<'w, LoopSound>,
    locals: Local<'s, OblivionWorldAudioLocals>,
}

#[derive(bevy::ecs::system::SystemParam)]
struct OblivionWaterSources<'w> {
    breath: Option<Res<'w, PlayerBreath>>,
    phys: Option<Res<'w, PhysState>>,
    world_data: Option<Res<'w, WorldData>>,
    distant_water: Option<ResMut<'w, DistantWater>>,
    location: Option<Res<'w, Location>>,
}

/// Evaluates `(body_submerged, eye_submerged, in_lava)` from the player's actual feet/eye
/// coordinates against the live cell's water/lava surface (`CELL` water height + `WATR`).
fn sample_live_water_contact(
    player: Option<&Player>,
    sources: &mut OblivionWaterSources<'_>,
) -> (bool, bool, f32, Option<[u8; 3]>) {
    let Some(p) = player else {
        return (false, false, 0.0, None);
    };
    let feet_z = p.feet[2];
    let eye_z = p.eye()[2];
    let phys_swimming = sources
        .phys
        .as_deref()
        .and_then(|ph| ph.player.as_ref())
        .is_some_and(|c| c.swimming);
    let breath_under = sources.breath.as_deref().is_some_and(|b| b.under());

    let mut surface_info: Option<(f32, u32)> = None;
    if let (Some(wd), Some(loc)) = (sources.world_data.as_deref(), sources.location.as_deref()) {
        if let Some(interior_id) = loc.interior {
            if let Some(cell) = wd.index.cells.get(&interior_id) {
                if let (Some(h), Some(wid)) = (cell.water_surface(None), cell.water_type) {
                    surface_info = Some((h, wid));
                }
            }
        } else {
            let g = fnv_world::cell_of(p.feet[0], p.feet[1]);
            if let Some(dw) = sources.distant_water.as_deref_mut() {
                surface_info = dw.near_surface(wd, g);
            }
        }
    }

    if let Some((surface_z, wid)) = surface_info {
        let water_rec = sources
            .world_data
            .as_deref()
            .and_then(|wd| fnv_world::sky::water(wd.lo, wd.schema, wid));
        let body_sub = phys_swimming || feet_z < surface_z - 12.0;
        let eye_sub = breath_under || eye_z < surface_z;
        let in_contact = feet_z <= surface_z + 8.0 || eye_sub;
        let contact_dps = water_rec
            .as_ref()
            .filter(|w| in_contact && w.causes_damage)
            .map_or(0.0, |w| f32::from(w.damage_per_sec));
        let fog_rgb = water_rec.as_ref().and_then(|w| {
            if w.shallow != [0, 0, 0] {
                Some(w.shallow)
            } else if w.deep != [0, 0, 0] {
                Some(w.deep)
            } else {
                None
            }
        });
        (body_sub, eye_sub, contact_dps, fog_rgb)
    } else {
        (phys_swimming, breath_under, 0.0, None)
    }
}

#[allow(clippy::too_many_arguments)]
fn tick_oblivion_world(
    time: Res<Time>,
    play_state: Option<Res<State<nvf_play::PlayState>>>,
    paused: Option<Res<nvf_play::pause::Paused>>,
    mut torch: ResMut<OblivionTorchState>,
    mut water: ResMut<OblivionWaterEnvState>,
    mut weather: ResMut<OblivionWeatherState>,
    mut horse: ResMut<OblivionHorseMountState>,
    mut interactables: ResMut<OblivionInteractablesState>,
    sky: Option<Res<SkyState>>,
    magic: Option<Res<OblivionMagicRuntime>>,
    player: Option<Res<Player>>,
    sim: Option<Res<SimState>>,
    mut script: Option<ResMut<ScriptState>>,
    mut water_sources: OblivionWaterSources,
    mut audio: OblivionWorldAudio,
) {
    if !nvf_assets::data::oblivion_game() {
        return;
    }
    if play_state.as_deref().is_some_and(|s| *s.get() != nvf_play::PlayState::Playing)
        || paused.as_deref().is_some_and(|p| p.0)
    {
        return;
    }
    let elapsed = time.elapsed_secs();
    let dt = time.delta_secs();

    // Single water-breathing writer in `oblivion_world.rs` via `tick_water_environment`
    // (includes Argonian innate water breathing; note `oblivion_magic_render.rs:1566` should
    // stop writing `has_water_breathing` in the Desktop slice).
    let has_water_breathing = magic
        .as_deref()
        .map_or(water.has_water_breathing, |m| {
            m.state.water_breathing || m.state.innate_water_breathing
        });
    if let Some(obl) = script
        .as_deref()
        .and_then(|s| s.rt.as_ref())
        .and_then(|rt| rt.game.player.oblivion.as_ref())
    {
        water.endurance = f32::from(obl.attribute(OblivionAttribute::Endurance));
    }

    // Compute real water submersion & record-driven WATR damage/fog from live geometry/WATR records.
    let (body_submerged, eye_submerged, water_contact_dps, water_fog_rgb) =
        sample_live_water_contact(player.as_deref(), &mut water_sources);

    // Resolve only an equipped carryable light, using the winning record.
    let equipped = sim.as_deref().and_then(|s| nvf_oblivion::torch::equipped(&s.world));
    if equipped != torch.held.as_ref().map(|l| l.id) {
        torch.held = equipped.and_then(|id| {
            let world = water_sources.world_data.as_deref()?;
            nvf_oblivion::torch::resolve(world.lo, world.schema, id)
        });
        if let Some(id) = torch.held.as_ref().map(|l| l.id) {
            equip_torch_instance(&mut torch, id.0, eye_submerged);
            play_sfx_write(&mut audio.play_sfx, TORCH02_SFX_EQUIP);
        }
    }
    torch.equipped_left_hand = torch.held.is_some();
    // Sync weather kind and day index from live SkyState.
    if let Some(s) = sky.as_deref() {
        weather.kind = weather_kind_from_sky(&s.weather);
        if s.days_passed.is_finite() && s.days_passed >= 0.0 {
            weather.day_index = s.days_passed.floor() as u32;
        }
    }

    let endurance = water.endurance;
    let water_step = tick_water_environment(
        &mut water,
        dt,
        eye_submerged,
        body_submerged,
        water_contact_dps,
        water_fog_rgb,
        has_water_breathing,
        endurance,
    );
    // Apply drowning & lava hazard damage directly onto authoritative player health.
    let hazard_dmg = water_step.drowning_damage + water_step.lava_damage;
    if hazard_dmg > 0.0 {
        if let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) {
            let obl = rt
                .game
                .player
                .oblivion
                .get_or_insert_with(OblivionCharacterState::default);
            obl.health = (obl.health - hazard_dmg).max(0.0);
        }
    }

    step_torch_state(&mut torch, elapsed, dt, water.eye_submerged);
    if let Some(ext_path) = torch.pending_sfx.take() {
        audio.play_sfx.write(PlaySoundPath {
            path: strip_sound_prefix(ext_path),
            at: None,
        });
    }
    let want_torch_loop = torch.active_spec.intensity > 0.0;
    if want_torch_loop != audio.locals.torch_loop_on {
        if want_torch_loop && audio.locals.registered_loops.insert(OBLIVION_TORCH_LOOP_ID) {
            if let Some(ss) = audio.script_sounds.as_deref_mut() {
                ss.paths.push((
                    OBLIVION_TORCH_LOOP_ID,
                    TORCH02_SFX_LOOP.to_string(),
                    true,
                ));
            }
        }
        audio.loop_sfx.write(LoopSound {
            sound: OBLIVION_TORCH_LOOP_ID,
            on: want_torch_loop,
        });
        audio.locals.torch_loop_on = want_torch_loop;
    }

    step_weather_state(&mut weather, dt);

    // P2-22 / T103 M3: Play real mixer one-shot SFX for thunder and ambient weather loop beds
    // using verified BSA paths (zero log-only stubs).
    if let Some(thunder_path) = weather.pending_thunder_sfx.take() {
        audio.play_sfx.write(PlaySoundPath {
            path: strip_sound_prefix(thunder_path),
            at: None,
        });
    }
    if audio.locals.last_weather_beds.as_slice() != weather.active_ambient_sfx {
        let next_beds: Vec<&'static str> = weather.active_ambient_sfx.to_vec();
        for old_path in audio.locals.last_weather_beds.iter() {
            if !next_beds.contains(old_path) {
                if let Some(&id) = audio.locals.weather_loop_ids.get(*old_path) {
                    audio.loop_sfx.write(LoopSound { sound: id, on: false });
                }
            }
        }
        for new_path in &next_beds {
            if !audio.locals.last_weather_beds.contains(new_path) {
                let next_idx = audio.locals.weather_loop_ids.len() as u32;
                let id = *audio
                    .locals
                    .weather_loop_ids
                    .entry((*new_path).to_string())
                    .or_insert_with(|| FormId(OBLIVION_WEATHER_LOOP_BASE + next_idx));
                if audio.locals.registered_loops.insert(id) {
                    if let Some(ss) = audio.script_sounds.as_deref_mut() {
                        ss.paths.push((id, (*new_path).to_string(), true));
                    }
                }
                audio.loop_sfx.write(LoopSound { sound: id, on: true });
            }
        }
        audio.locals.last_weather_beds = next_beds;
    }

    // Advance timed Dungeon Traps reset timers (ambient world/flora sounds run through
    // generic placed SOUN records and FLOR scripts via sfx.rs / script.rs).
    for trap in interactables.traps.values_mut() {
        let _ = trap.tick_reset(dt);
    }

    // The mounted controller owns the exact clip and shared phase. Do
    // not replace takeoff with a different gait between horse and rider.
    if !horse.mounted {
        horse.active_kf = HORSE_IDLE_KF;
    }
}

type HorseClipCache = std::collections::HashMap<
    (u32, &'static str),
    Option<std::sync::Arc<nvf_assets::anim_play::BoundClip>>,
>;

/// Computes the world-space Bevy position of a held left-hand carryable `LIGH` relative to
/// the player's eye when the 1P/3P skeleton rig is hidden or unmounted (e.g. 1P holstered
/// torch in `148-ref_39`).
pub(crate) fn fallback_torch_world_pos(player: &Player) -> Vec3 {
    let eye = player.eye();
    let (sh, ch) = player.heading.sin_cos();
    let (sp, cp) = player.pitch.sin_cos();
    let fwd = [sh * cp, ch * cp, sp];
    let left = [-ch, sh, 0.0];
    let pos_game = [
        eye[0] + fwd[0] * 34.0 + left[0] * 20.0,
        eye[1] + fwd[1] * 34.0 + left[1] * 20.0,
        eye[2] + fwd[2] * 34.0 - 8.0,
    ];
    space::to_bevy(pos_game)
}

#[allow(clippy::too_many_arguments)]
fn sync_oblivion_torch_light(
    mut commands: Commands,
    torch: Res<OblivionTorchState>,
    player: Option<Res<Player>>,
    control: Option<Res<nvf_play::control::PlayerControl>>,
    combat: Option<Res<nvf_oblivion::oblivion_combat::OblivionCombatState>>,
    visuals: Query<(&GlobalTransform, &InheritedVisibility), With<OblivionTorchVisual>>,
    mut lights: Query<(Entity, &mut PointLight, &mut Transform, &mut Visibility), With<OblivionTorchLight>>,
) {
    use bevy::camera::visibility::RenderLayers;
    use nvf_oblivion::torch::free_hand;

    let drawn = control.as_deref().is_some_and(|c| c.weapon_out);
    let lit = torch.current_intensity > 0.0;
    let active = torch
        .held
        .as_ref()
        .filter(|_| lit && torch.equipped_left_hand && free_hand(drawn, combat.as_deref()));

    let Some(light) = active else {
        for (entity, _, _, _) in &lights {
            commands.entity(entity).try_despawn();
        }
        return;
    };

    let lumens = crate::lights::lumens(torch.current_intensity * 1.85, crate::sky::light_unit());
    let color = crate::lights::display_color(light.rgb.map(|v| f32::from(v) / 255.0));
    let world_pos = visuals
        .iter()
        .find_map(|(gt, vis)| {
            let t = gt.translation();
            (vis.get() && t.is_finite()).then_some(t + Vec3::Y * 22.0)
        })
        .or_else(|| player.as_deref().map(fallback_torch_world_pos))
        .unwrap_or(Vec3::ZERO);

    let mut existing = lights.iter_mut();
    if let Some((_, mut point, mut xf, mut vis)) = existing.next() {
        point.color = color;
        point.intensity = lumens;
        point.range = light.radius;
        xf.translation = world_pos;
        vis.set_if_neq(Visibility::Visible);
        for (dup, _, _, _) in existing {
            commands.entity(dup).try_despawn();
        }
    } else {
        commands.spawn((
            Name::new("Held light point"),
            OblivionTorchLight,
            PointLight {
                color,
                intensity: lumens,
                range: light.radius,
                shadow_maps_enabled: false,
                ..default()
            },
            Transform::from_translation(world_pos),
            Visibility::Visible,
            RenderLayers::from_layers(&[0, crate::sky::ARMS_LAYER, crate::sky::BODY_LAYER]),
        ));
    }
}

#[allow(clippy::too_many_arguments)]
fn sync_oblivion_torch_visuals(
    mut commands: Commands,
    torch: Res<OblivionTorchState>,
    time: Res<Time>,
    player_state: Option<Res<Player>>,
    mut body: Option<ResMut<crate::player_body::PlayerBody>>,
    mut parts: Option<ResMut<nvf_assets::actor::ActorParts>>,
    control: Option<Res<nvf_play::control::PlayerControl>>,
    combat: Option<Res<nvf_oblivion::oblivion_combat::OblivionCombatState>>,
    mut models: ModelCtx,
    mut std_materials: ResMut<Assets<StandardMaterial>>,
    visuals: Query<(Entity, &OblivionTorchVisual)>,
    mut transforms: Query<&mut Transform>,
    flames: Query<&MeshMaterial3d<StandardMaterial>, With<OblivionTorchFlameVisual>>,
) {
    use bevy::camera::visibility::RenderLayers;
    use nvf_assets::actor::ActorCtx;
    use nvf_oblivion::torch::{clip_path, free_hand};
    let drawn = control.as_deref().is_some_and(|c| c.weapon_out);
    let active = torch
        .held
        .as_ref()
        .filter(|_| torch.equipped_left_hand && free_hand(drawn, combat.as_deref()));
    let mount = active.and_then(|light| {
        let third_visible = body
            .as_deref()
            .and_then(|b| b.third_shapes())
            .is_some_and(|(_, seen, _)| seen);
        let first_drawn = body.as_deref().is_some_and(|b| b.first_person_drawn());
        if !first_drawn && !third_visible {
            // 1P camera with holstered weapon & 1P body OFF: both 1P and 3P rig roots are
            // `Visibility::Hidden`, so parenting to a bone hides the torch and flame (`148-ref_39`).
            // Mount the held light directly in camera-relative ARMS_LAYER space instead.
            return Some((
                light,
                Entity::PLACEHOLDER,
                true,
                RenderLayers::layer(crate::sky::ARMS_LAYER),
            ));
        }
        let player = body.as_deref_mut()?;
        let mut ctx = ActorCtx {
            cache: parts.as_deref_mut()?,
            models: &mut models,
        };
        let clip = ctx
            .clip(clip_path(first_drawn, drawn))
            .or_else(|| ctx.clip(clip_path(first_drawn, false)))?;
        let socket = player.pose_torch(first_drawn, &clip, time.elapsed_secs(), &mut transforms)?;
        let layers = if first_drawn {
            RenderLayers::layer(crate::sky::ARMS_LAYER)
        } else {
            player.third_person_layer()
        };
        Some((light, socket, first_drawn, layers))
    });
    let lit = torch.current_intensity > 0.;
    let mut retained = None;
    for (entity, visual) in &visuals {
        if mount.as_ref().is_some_and(|(l, s, _, _)| {
            visual.socket == *s && visual.form == l.id && visual.lit == lit
        }) {
            retained = Some(entity);
        } else {
            commands.entity(entity).try_despawn();
        }
    }
    let Some((light, socket, first, layers)) = mount else {
        return;
    };
    let intensity = torch.current_intensity;
    let glow = LinearRgba::rgb(2.2 * intensity, 1.1 * intensity, 0.35);
    if let Some(root_entity) = retained {
        if socket == Entity::PLACEHOLDER {
            if let (Some(p), Ok(mut xf)) = (player_state.as_deref(), transforms.get_mut(root_entity)) {
                xf.translation = fallback_torch_world_pos(p) - Vec3::Y * 18.0;
                xf.rotation = Quat::from_rotation_y(-p.heading)
                    * Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2);
            }
        }
        for handle in &flames {
            if let Some(mut mat) = std_materials.get_mut(&handle.0) {
                mat.emissive = glow;
            }
        }
        return;
    }
    let mesh_path = fnv_actor::resolve::mesh_path(&light.path);
    let Some(pm) = models.model(&mesh_path) else {
        return;
    };
    let root_xf = if socket == Entity::PLACEHOLDER {
        player_state
            .as_deref()
            .map(|p| {
                Transform::from_translation(fallback_torch_world_pos(p) - Vec3::Y * 18.0)
                    .with_rotation(
                        Quat::from_rotation_y(-p.heading)
                            * Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2),
                    )
            })
            .unwrap_or(Transform::IDENTITY)
    } else {
        Transform::IDENTITY
    };
    let mut root_cmd = commands.spawn((
        Name::new("Held light"),
        OblivionTorchVisual {
            lit,
            form: light.id,
            socket,
        },
        root_xf,
        Visibility::Visible,
    ));
    if socket != Entity::PLACEHOLDER {
        root_cmd.insert((Visibility::Inherited, ChildOf(socket)));
    }
    let root = root_cmd.id();
    let has_flip_flame = pm.shapes.iter().any(|s| {
        models
            .materials
            .get(&s.material)
            .is_some_and(|m| m.extension.oblivion_flip.is_some())
    });
    if let Some(rig) = pm.rig.as_ref() {
        let (_rig_root, drawn, _, _) = rig.spawn_indexed(
            &mut commands,
            root,
            Transform::IDENTITY,
            &mesh_path,
            0.0,
            rig.idle.as_ref(),
        );
        for (entity, shape) in drawn.into_iter().zip(&rig.shapes) {
            let mut cmd = commands.entity(entity);
            cmd.insert(layers.clone());
            if first {
                let material = crate::player_body::arms_material(&mut models.materials, &shape.material);
                cmd.insert((MeshMaterial3d(material), NotShadowCaster));
            }
        }
    } else {
        let mut boards = nvf_assets::model::BakedBillboards::default();
        for shape in &pm.shapes {
            let material = if first {
                crate::player_body::arms_material(&mut models.materials, &shape.material)
            } else {
                shape.material.clone()
            };
            let (parent, xf) = boards
                .place(&mut commands, root, &pm, bevy::math::Affine3A::IDENTITY, shape, ())
                .unwrap_or((root, shape.transform));
            let mut part = commands.spawn((
                Mesh3d(shape.mesh.clone()),
                MeshMaterial3d(material),
                Transform::from_matrix(Mat4::from(xf)),
                layers.clone(),
                ChildOf(parent),
            ));
            if first {
                part.insert(NotShadowCaster);
            }
        }
    }
    if !lit {
        return;
    }
    if pm.particles {
        commands.entity(root).insert(crate::particles::ModelEmitter::attached(
            mesh_path.clone(),
            FormId::PLAYER_REF.0,
            Some(layers.clone()),
            None,
        ));
    }
    let tip = nvf_assets::model::attach_light(&pm.nodes).map_or_else(
        || pm.bounds.map_or(Vec3::ZERO, |(_, high)| Vec3::Y * high.y),
        |at| Vec3::from(at.translation),
    );
    if !has_flip_flame && !pm.particles {
        let tex = models.textures.get(
            TORCH02_FLAME_TEXTURE,
            true,
            &models.data,
            &mut models.images,
            None,
        );
        let mesh = models.meshes.add(build_billboard_quad_mesh(20.0));
        let mat = std_materials.add(StandardMaterial {
            base_color: Color::srgb(1., 0.8, 0.34),
            base_color_texture: tex,
            emissive: glow,
            alpha_mode: AlphaMode::Add,
            unlit: true,
            cull_mode: None,
            ..default()
        });
        commands.spawn((
            OblivionTorchFlameVisual,
            nvf_assets::model::Billboard {
                mode: 5,
                bind: Quat::IDENTITY,
            },
            Mesh3d(mesh),
            MeshMaterial3d(mat),
            Transform::from_translation(tip),
            layers,
            ChildOf(root),
            NotShadowCaster,
            NotShadowReceiver,
        ));
    }
}

/// Updates verified BSA Rain/Snow weather VFX NIFs (`rainlight.nif`/`rainheavy.nif`/`snow.nif`).
/// Lunar discs (`Masser` & `Secunda`) are owned exclusively by the canonical `sky::MoonDisc`
/// pipeline (`sky.rs` + `nvf_oblivion::moons`); any legacy `OblivionSecundaMoonDisc` entity is
/// despawned so climate `CLMT.TNAM` flags remain the sole source of truth.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn sync_oblivion_sky_and_weather_vfx(
    mut commands: Commands,
    weather: Res<OblivionWeatherState>,
    sky: Option<Res<SkyState>>,
    player: Option<Res<Player>>,
    mut models: ModelCtx,
    secunda_q: Query<Entity, With<OblivionSecundaMoonDisc>>,
    mut precip_q: Query<(Entity, &OblivionPrecipVisual, &mut Transform), Without<OblivionSecundaMoonDisc>>,
) {
    if !nvf_assets::data::oblivion_game() {
        return;
    }
    for e in secunda_q.iter() {
        commands.entity(e).despawn();
    }
    let outdoors = sky.as_deref().is_none_or(|s| s.interior.is_none());
    let cam_bevy = player
        .as_deref()
        .map_or(Vec3::ZERO, |p| space::to_bevy(p.eye()));

    // Rain / Snow precipitation NIF attached around camera when outdoors.
    let wanted_precip = if outdoors { weather.precip_mesh } else { None };
    let mut has_wanted = false;
    for (e, vis, mut tr) in precip_q.iter_mut() {
        if Some(vis.mesh_path) == wanted_precip {
            tr.translation = cam_bevy;
            has_wanted = true;
        } else {
            commands.entity(e).despawn();
        }
    }
    if let (false, Some(nif_path)) = (has_wanted, wanted_precip) {
        if let Some(pm) = models.model(nif_path) {
            let root = commands
                .spawn((
                    Name::new("OblivionWeatherPrecip"),
                    OblivionPrecipVisual {
                        mesh_path: nif_path,
                    },
                    Transform::from_translation(cam_bevy),
                    Visibility::Inherited,
                ))
                .id();
            let _ = crate::shot_fx::spawn_model(&mut commands, root, &pm, Transform::IDENTITY);
        }
    }
}

/// Lazily decodes `LVLC`/`LVLI`/`LVSP` lists from `WorldData` and resolves live cell
/// spawns on cell entry + 73-hour next-whole-hour cell respawn.
#[allow(clippy::too_many_arguments)]
fn sync_oblivion_cell_leveled_spawns(
    mut leveled: ResMut<OblivionLeveledWorldState>,
    mut interactables: ResMut<OblivionInteractablesState>,
    world_data: Option<Res<WorldData>>,
    location: Option<Res<Location>>,
    player: Option<Res<Player>>,
    script: Option<Res<ScriptState>>,
    sim: Option<Res<SimState>>,
    sky: Option<Res<SkyState>>,
) {
    if !nvf_assets::data::oblivion_game() {
        return;
    }
    if !leveled.lists_loaded {
        if let Some(wd) = world_data.as_deref() {
            for (pi, recs) in wd.lo.records.iter().enumerate() {
                for &rec in recs {
                    if matches!(&rec.header.sig, b"LVLC" | b"LVLI" | b"LVSP") {
                        if let Some(def) =
                            decode_leveled_list_with_plugin_index(rec, Some(wd.lo), Some(pi))
                        {
                            leveled.lists.insert(def.form_id, def);
                        }
                    }
                }
            }
            leveled.lists_loaded = true;
            crate::__nvf_fast_log_info!(
                "oblivion_world: decoded {} LVLC/LVLI/LVSP leveled lists",
                leveled.lists.len()
            );
        }
    }

    let Some(loc) = location.as_deref() else {
        return;
    };
    let cell_id = if let Some(int_id) = loc.interior {
        int_id
    } else if let (Some(p), Some(wd)) = (player.as_deref(), world_data.as_deref()) {
        let grid = fnv_world::cell_of(p.feet[0], p.feet[1]);
        wd.index
            .worldspaces
            .get(&loc.world)
            .and_then(|ws| ws.grid.get(&grid).copied())
            .unwrap_or(loc.world)
    } else {
        loc.world
    };
    if leveled.active_cell_id == Some(cell_id) {
        return;
    }
    let game_hours = sky.as_deref().map_or(0.0, |s| {
        f64::from(s.days_passed.max(0.0)) * 24.0 + f64::from(s.hour.rem_euclid(24.0))
    });
    // P1-16: Stamp departure time on the cell we are exiting so respawn counts from departure.
    if let Some(prev_cell) = leveled.active_cell_id {
        leveled.respawn_tracker.mark_departed(FormId(prev_cell), game_hours);
    }
    leveled.active_cell_id = Some(cell_id);

    let cell_fid = FormId(cell_id);
    if leveled
        .respawn_tracker
        .should_respawn_after_departure(cell_fid, game_hours, f64::from(DEFAULT_HOURS_TO_RESPAWN_CELL))
    {
        leveled.cell_spawns.remove(&cell_id);
        leveled.respawn_tracker.mark_respawned(cell_fid, game_hours);
        // Scope non-Nirnroot flora respawn reset strictly to references owned by this cell.
        let cell_refs: Option<std::collections::BTreeSet<u32>> = world_data
            .as_deref()
            .and_then(|wd| wd.index.cells.get(&cell_id))
            .map(|cell| cell.refs.iter().copied().collect());
        if let Some(refs) = cell_refs {
            let mut reset_refs = Vec::new();
            for (&flora_ref, node) in interactables.flora_nodes.iter_mut() {
                if refs.contains(&flora_ref.0)
                    && !node.is_nirnroot
                    && node.respawn_hour.is_some_and(|at| game_hours >= at)
                {
                    node.harvested = false;
                    node.respawn_hour = None;
                    reset_refs.push(flora_ref.0);
                }
            }
            for r in reset_refs {
                interactables.harvested_refs.remove(&r);
            }
        }
        crate::__nvf_fast_log_info!("oblivion_world: 73h respawn triggered for cell 0x{cell_id:08X}");
    } else {
        leveled.respawn_tracker.mark_visited(cell_fid, game_hours);
    }

    let player_level = script
        .as_deref()
        .and_then(|s| s.rt.as_ref())
        .and_then(|rt| rt.game.player.oblivion.as_ref())
        .map_or(1u16, |c| c.level.clamp(1, u32::from(u16::MAX)) as u16);

    let exterior_center = if loc.interior.is_none() {
        player.as_deref().map(|p| fnv_world::cell_of(p.feet[0], p.feet[1]))
    } else {
        None
    };

    if let (Some(wd), Some(s)) = (world_data.as_deref(), sim.as_deref()) {
        let ws = wd.index.worldspaces.get(&loc.world);
        let unresolved_cells = unresolved_leveled_spawn_cells(
            cell_id,
            exterior_center,
            |gx, gy| ws.and_then(|w| w.grid.get(&(gx, gy)).copied()),
            |cid| leveled.cell_spawns.contains_key(&cid),
        );
        for cid in unresolved_cells {
            let mut resolved_spawns = Vec::new();
            if let Some(cell) = wd.index.cells.get(&cid) {
                for &ref_id in &cell.refs {
                    let Some(placed) = s.refs.get(FormId(ref_id)) else {
                        continue;
                    };
                    let base_fid = placed.base;
                    if let Some(def) = leveled.lists.get(&base_fid) {
                        let seed = u64::from(ref_id) ^ (u64::from(cid) << 32);
                        let picks = resolve_leveled_list(def, player_level, seed);
                        if !picks.is_empty() {
                            resolved_spawns.push(ResolvedLeveledSpawn {
                                list_form_id: base_fid,
                                kind: def.kind,
                                resolved: picks,
                            });
                        }
                    }
                }
            }
            if !resolved_spawns.is_empty() {
                crate::__nvf_fast_log_info!(
                    "oblivion_world: resolved {} LVLC/LVLI/LVSP spawns in cell 0x{cid:08X} at L{player_level}",
                    resolved_spawns.len()
                );
            }
            leveled.cell_spawns.insert(cid, resolved_spawns);
        }
    }
}

/// Collects deduplicated candidate cells for leveled spawn resolution (`center_id` plus its
/// 3×3 exterior neighborhood when `exterior_center` is `Some`), filtering out cells already
/// present in the spawn cache so `A -> B -> C` transitions always resolve newly adjacent
/// outer-strip cells without re-resolving cached ones.
fn unresolved_leveled_spawn_cells(
    center_id: u32,
    exterior_center: Option<(i32, i32)>,
    lookup_grid: impl Fn(i32, i32) -> Option<u32>,
    is_cached: impl Fn(u32) -> bool,
) -> Vec<u32> {
    let mut candidate_cells = vec![center_id];
    if let Some((gx, gy)) = exterior_center {
        for dy in -1..=1 {
            for dx in -1..=1 {
                if let Some(adj_id) = lookup_grid(gx + dx, gy + dy) {
                    if !candidate_cells.contains(&adj_id) {
                        candidate_cells.push(adj_id);
                    }
                }
            }
        }
    }
    candidate_cells.into_iter().filter(|&cid| !is_cached(cid)).collect()
}

/// Live 21-skill XP mutations onto `game.player.oblivion`, GAP-19 vitals (zero passive HP
/// regen, constant 10/s Fatigue regen), GAP-09 movement speed (`WornWeight` + `RaceHeight`),
/// 84 Mastery Perk runtime consumers, and GAP-23 17-GMST Stealth Detection.
#[allow(clippy::too_many_arguments)]
fn tick_oblivion_rpg_and_stealth(
    time: Res<Time>,
    gate: OblivionPlayGate,
    mut script: Option<ResMut<ScriptState>>,
    intent: Option<Res<MoveIntent>>,
    player: Option<Res<Player>>,
    player_control: Option<Res<nvf_play::control::PlayerControl>>,
    water: Res<OblivionWaterEnvState>,
    torch: Res<OblivionTorchState>,
    horse: Res<OblivionHorseMountState>,
    sky: Option<Res<SkyState>>,
    magic: Option<Res<OblivionMagicRuntime>>,
    ai: Option<Res<OblivionAiSystemState>>,
    sim: Option<Res<SimState>>,
    mut progression: ResMut<OblivionProgressionRuntime>,
    mut stealth: ResMut<OblivionStealthState>,
    mut vitals_clock: Local<(f64, Option<f64>)>,
) {
    if !nvf_assets::data::oblivion_game() || !gate.is_playing() {
        return;
    }
    let dt = time.delta_secs();
    if !dt.is_finite() || dt <= 0.0 {
        return;
    }
    // Pause-aware monotonic simulation clock: only advances during active play so
    // resuming from menus/pause never triggers a giant vitals regen spike.
    vitals_clock.0 += f64::from(dt);
    let now_secs = vitals_clock.0;
    let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) else {
        return;
    };

    let moving = intent
        .as_deref()
        .is_some_and(|i| i.forward.abs() > 0.05 || i.right.abs() > 0.05);
    let sneaking = intent.as_deref().is_some_and(|i| i.sneak);
    let running = moving && !intent.as_deref().is_some_and(|i| i.walk) && !sneaking;
    let stunted_magicka = magic.as_deref().is_some_and(|m| m.state.stunted_magicka);

    // 1. P1-13: Single monotonic simulation clock owner for vitals regen
    //    (`tick_oblivion_vitals_guarded`), preventing duplicate HP/Magicka/Fatigue regen.
    {
        let obl = rt
            .game
            .player
            .oblivion
            .get_or_insert_with(OblivionCharacterState::default);
        let _ = tick_oblivion_vitals_guarded(
            obl,
            &mut vitals_clock.1,
            now_secs,
            running && !horse.mounted,
            stunted_magicka,
        );
        // Jump fatigue drain and Acrobatics jump XP are owned exclusively by
        // `nvf_play::player::jump_event::dispatch` on actual physics `JumpStarted`
        // impulses (and landing fall damage by `nvf_play::falls`), avoiding duplicate
        // jump fatigue drain and bogus key-hold fall timers.
        progression.last_jump_fatigue_cost =
            acrobatics_jump_fatigue_cost(obl.skill(OblivionSkill::Acrobatics));
        progression.air_time_secs = 0.0;
        progression.was_jumping = false;
    }

    // Athletics running/swimming continuous XP (0 while sneaking or mounted).
    if moving && !sneaking && !horse.mounted {
        if water.swimming {
            let _ = record_oblivion_skill_xp_on_game(
                &mut rt.game,
                SkillUseEvent::AthleticsSwimTick,
                dt,
            );
        } else if running {
            let _ = record_oblivion_skill_xp_on_game(
                &mut rt.game,
                SkillUseEvent::AthleticsRunTick,
                dt,
            );
        }
    }

    // 2. Live 84 Mastery Perk runtime snapshot + GAP-09 WornWeight/RaceHeight speed.
    let (carry_weight, worn_light, worn_heavy, worn_other, boot_weight, wearing_boots) = sim
        .as_deref()
        .and_then(|s| s.world.peek(FormId::PLAYER_REF).and_then(|p| p.inventory.as_ref().map(|inv| (s, inv))))
        .map(|(s, inv)| {
            let total_w = s
                .world
                .inspect_carried_weight(FormId::PLAYER_REF)
                .unwrap_or(0.0) as f32;
            let mut light_w = 0.0_f32;
            let mut heavy_w = 0.0_f32;
            let mut other_w = 0.0_f32;
            let mut boots_w = 0.0_f32;
            let mut has_boots = false;
            for (fid, extra, count) in inv.groups() {
                if count <= 0 || !extra.equipped {
                    continue;
                }
                let Some(it) = s.forms.item(fid) else { continue };
                let w = it.weight.unwrap_or(0.0).max(0.0);
                if it.kind == fnv_sim::forms::ItemKind::Armor {
                    match it.armor_class {
                        fnv_sim::forms::ArmorClass::Heavy => heavy_w += w,
                        fnv_sim::forms::ArmorClass::Light | fnv_sim::forms::ArmorClass::Medium => {
                            light_w += w
                        }
                    }
                    // Foot slot bit (TES4 biped foot slot bit 5 = 0x20).
                    if it.slots.is_some_and(|sl| (sl & 0x20) != 0) {
                        boots_w += w;
                        has_boots = true;
                    }
                } else if it.kind != fnv_sim::forms::ItemKind::Ammo {
                    other_w += w;
                }
            }
            (total_w, light_w, heavy_w, other_w, boots_w, has_boots)
        })
        .unwrap_or((0.0, 0.0, 0.0, 0.0, 0.0, false));

    let (obl_perks, speed_inputs, sneak_skill) = {
        let obl = rt
            .game
            .player
            .oblivion
            .get_or_insert_with(OblivionCharacterState::default);
        let perks = evaluate_mastery_perks(obl);
        let inputs = OblivionMovementInputs {
            speed: f32::from(obl.attribute(OblivionAttribute::Speed)),
            athletics: f32::from(obl.skill(OblivionSkill::Athletics)),
            strength: f32::from(obl.attribute(OblivionAttribute::Strength)),
            carry_weight,
            worn_light_weight: worn_light,
            worn_heavy_weight: worn_heavy,
            worn_other_weight: worn_other,
            light_armor_skill: obl.skill(OblivionSkill::LightArmor),
            heavy_armor_skill: obl.skill(OblivionSkill::HeavyArmor),
            weapon_drawn: player_control.as_deref().is_some_and(|c| c.weapon_out),
            sneaking,
            running,
            swimming: water.swimming,
            race_height: progression.race_height,
        };
        (perks, inputs, obl.skill(OblivionSkill::Sneak))
    };
    progression.perks = obl_perks;
    progression.effective_speed = compute_oblivion_movement_speed(&speed_inputs);
    progression.over_encumbered = progression.effective_speed == 0.0;
    progression.worn_weight = fnv_game::oblivion_living_world::effective_worn_weight(
        worn_light,
        worn_heavy,
        worn_other,
        speed_inputs.light_armor_skill,
        speed_inputs.heavy_armor_skill,
    );

    // 3. Live GAP-23 17-GMST Stealth Detection against nearby Oblivion AI NPCs.
    let exterior = sky.as_deref().is_some_and(|s| s.interior.is_none());
    let base_light: f32 = if exterior {
        let h = sky.as_deref().map_or(12.0, |s| s.hour.rem_euclid(24.0));
        if (6.0..=19.0).contains(&h) { 70.0 } else { 20.0 }
    } else {
        35.0
    };
    let torch_light: f32 = if torch.active_spec.intensity > 0.0 { 45.0 } else { 0.0 };
    let light_level = (base_light + torch_light).clamp(0.0, 100.0);
    let chameleon_pct = magic.as_deref().map_or(0.0, |m| m.state.chameleon);
    let target_invisible = magic.as_deref().is_some_and(|m| m.state.invisible);

    stealth.sneaking = sneaking;
    stealth.current_light_level = light_level;
    let mut worst_score = -25.0_f32;
    let mut worst_status = StealthStatus::Hidden;
    let mut worst_detector = None;
    let mut any_near_actor = false;
    let p_pos = player.as_deref().map_or([0.0; 3], |p| p.feet);

    if let Some(ai_state) = ai.as_deref() {
        for (&npc_id, npc) in &ai_state.npcs {
            if npc.cell_id != ai_state.player_cell_id {
                continue;
            }
            let dx = npc.pos[0] - p_pos[0];
            let dy = npc.pos[1] - p_pos[1];
            let dz = npc.pos[2] - p_pos[2];
            let dist = (dx * dx + dy * dy + dz * dz).sqrt();
            let max_range = if exterior { 3000.0 } else { 1500.0 };
            if dist <= max_range {
                any_near_actor = true;
                let inputs = StealthEyeInputs {
                    light_level,
                    boot_weight,
                    wearing_boots,
                    moving,
                    running,
                    sneaking,
                    target_sleeping: matches!(
                        npc.current_package,
                        Some(fnv_game::oblivion_systems::OblivionPackageType::Sleep)
                    ),
                    target_in_combat: npc.provoked,
                    distance: dist,
                    has_los: dist < max_range * 0.75,
                    sneak_skill,
                    chameleon_pct,
                    exterior,
                    target_swimming: water.swimming,
                    target_invisible,
                    detector_sneak: 15,
                    ..Default::default()
                };
                let (score, status) = compute_stealth_detection(&inputs);
                // Align detector identity with the NPC producing the highest threat score.
                if score > worst_score || worst_detector.is_none() {
                    worst_score = score;
                    worst_status = status;
                    worst_detector = Some(npc_id);
                }
            }
        }
    }
    stealth.detection_level = worst_score;
    stealth.status = worst_status;
    stealth.alert_tier = stealth_alert_tier(worst_score);
    stealth.nearest_detector = worst_detector;
    stealth.last_sneak_mult = evaluate_oblivion_attack_multiplier(
        SneakAttackKind::OneHandedMelee,
        sneak_skill,
        sneaking && worst_status == StealthStatus::Hidden,
        1.0,
    );

    // Sneak movement XP near an actor while undetected (0.75 XP/sec).
    if sneaking && moving && any_near_actor && worst_status == StealthStatus::Hidden {
        let _ = record_oblivion_skill_xp_on_game(&mut rt.game, SkillUseEvent::SneakAvoidTick, dt);
    }
}

/// Consumes `OblivionActivateEvent` from `nvf_play::activate` for Flora, Beds -> Sleep-to-Level-Up,
/// Horses, Welkynd/Varla stones, 35 Ayleid Wells, 20 Doomstones, 3 Runestones, Dungeon Traps,
/// and Oblivion Pickpocketing.
/// Extracts winning TES4 `FLOR.PFIG` yield ingredient FormID resolved to the load order.
fn resolve_flora_ingredient(world_data: Option<&WorldData>, base_fid: FormId) -> Option<FormId> {
    let wd = world_data?;
    let (plugin, rec) = wd.lo.winner(base_fid.0)?;
    if &rec.header.sig != b"FLOR" {
        return None;
    }
    let pi = wd.lo.plugins.iter().position(|p| std::ptr::eq(p, plugin))?;
    let mut raw_pfig: Option<u32> = None;
    let _ = rec.visit_subrecords(|sig, data| {
        if sig == b"PFIG" && data.len() >= 4 {
            raw_pfig = Some(u32::from_le_bytes([data[0], data[1], data[2], data[3]]));
        }
    });
    let raw = raw_pfig?;
    wd.lo.to_global(pi, raw).map(FormId)
}

fn player_inventory_carry_weight(sim: Option<&SimState>) -> f32 {
    sim.and_then(|s| s.world.inspect_carried_weight(FormId::PLAYER_REF).ok())
        .unwrap_or(0.0) as f32
}

#[allow(clippy::too_many_arguments)]
fn handle_oblivion_world_activations(
    mut events: MessageReader<OblivionActivateEvent>,
    mut interactables: ResMut<OblivionInteractablesState>,
    mut horse: ResMut<OblivionHorseMountState>,
    mut stealth: ResMut<OblivionStealthState>,
    mut script: Option<ResMut<ScriptState>>,
    mut sim: Option<ResMut<SimState>>,
    mut hud: Option<ResMut<HudMessage>>,
    mut open_wait: MessageWriter<OpenWait>,
    mut open_container: MessageWriter<OpenContainer>,
    mut ref_changed: MessageWriter<RefChanged>,
    world_data: Option<Res<WorldData>>,
    sky: Option<Res<SkyState>>,
    _magic: Option<ResMut<OblivionMagicRuntime>>,
    mut player_ctx: OblivionActivationPlayerCtx,
    progression: Res<OblivionProgressionRuntime>,
) {
    if !nvf_assets::data::oblivion_game() {
        events.clear();
        return;
    }
    let game_hour = sky.as_deref().map_or(12.0, |s| s.hour.rem_euclid(24.0));
    let current_day = sky
        .as_deref()
        .map_or(0u32, |s| s.days_passed.max(0.0).floor() as u32);
    let total_hours = f64::from(current_day) * 24.0 + f64::from(game_hour);
    let p_pos = player_ctx.player.as_deref().map_or([0.0; 3], |p| p.feet);

    for ev in events.read() {
        let fid = FormId(ev.reference);
        let base_fid = FormId(ev.base);
        match ev.kind {
            OblivionActivateKind::Flora => {
                // With a VM, run OnActivate and any nested default immediately.
                // Only mirror a committed yield here, never add it a second time.
                let committed = if let Some(sc) = script.as_deref_mut().filter(|s| s.rt.is_some()) {
                    let Some(sim) = sim.as_deref_mut() else { continue };
                    if interactables.harvested_refs.contains(&ev.reference)
                        || sc.rt.as_ref().is_some_and(|rt| rt.game.oblivion_world.flora.get(&fid).is_some_and(|node| node.harvested))
                    {
                        continue;
                    }
                    if let Err(e) = nvf_play::script::activate_by_hand(Some(sc), sim, ev.reference) {
                        crate::__nvf_fast_log_warn!("flora activation failed: {e}");
                        continue;
                    }
                    let Some((ingredient, _)) = sc.rt.as_ref()
                        .filter(|rt| rt.game.oblivion_world.flora.get(&fid).is_some_and(|node| node.harvested))
                        .and_then(|rt| rt.game.data.flora.get(&base_fid))
                    else { continue };
                    Some(*ingredient)
                } else {
                    None
                };
                let ref_pos = sim
                    .as_deref()
                    .and_then(|s| {
                        s.world
                            .peek(fid)
                            .map(|st| st.pos)
                            .or_else(|| s.refs.get(fid).map(|r| r.pos))
                    })
                    .unwrap_or(p_pos);
                // Require a valid TES4 `PFIG` ingredient; never fall back to inserting a `FLOR` base record.
                let Some(resolved_ingr) = committed.or_else(|| resolve_flora_ingredient(world_data.as_deref(), base_fid)) else {
                    crate::__nvf_fast_log_debug!(
                        "oblivion flora: skipping harvest for 0x{:08X} (base 0x{:08X} has no valid PFIG ingredient)",
                        ev.reference, base_fid.0
                    );
                    continue;
                };
                let nirn_already_collected = false;
                let node = interactables.flora_nodes.entry(fid).or_insert_with(|| FloraNode {
                    form_id: base_fid,
                    ingredient: resolved_ingr,
                    is_nirnroot: false,
                    harvested: false,
                    respawn_hour: None,
                    position: ref_pos,
                });
                node.position = ref_pos;
                if node.ingredient != resolved_ingr {
                    node.ingredient = resolved_ingr;
                }
                let can_harvest = !node.harvested && !nirn_already_collected;
                if can_harvest {
                    let ingr = node.ingredient;
                    let prev_harvested = node.harvested;
                    let prev_respawn = node.respawn_hour;
                    if node
                        .harvest(total_hours, f64::from(DEFAULT_HOURS_TO_RESPAWN_CELL))
                        .is_some()
                    {
                        let added = committed.is_some() || sim.as_deref_mut()
                            .is_some_and(|s| s.world.add_item(FormId::PLAYER_REF, ingr, 1).is_ok());
                        if added {
                            interactables.harvested_refs.insert(ev.reference);
                            ref_changed.write(RefChanged::new(ev.reference));
                            let msg = format!("Harvested {}", ev.name);
                            interactables.last_activated_summary = Some(msg.clone());
                            if let Some(h) = hud.as_deref_mut() {
                                h.show(msg);
                            }
                        } else {
                            node.harvested = prev_harvested;
                            node.respawn_hour = prev_respawn;
                        }
                    }
                }
            }
            OblivionActivateKind::Bed => {
                // B44: Activating a jail cell bed while imprisoned serves the sentence and
                // releases the player directly to the hold's prison exterior marker!
                let released_from_jail = if let (Some(rt), Some(s)) = (
                    script.as_deref_mut().and_then(|sc| sc.rt.as_mut()),
                    sim.as_deref_mut(),
                ) {
                    if rt.game.oblivion_scripts.player_in_jail {
                        nvf_play::script::with_world(rt, s, |rt| {
                            fnv_game::oblivion_systems::release_player_from_jail(&mut rt.game)
                        })
                    } else {
                        false
                    }
                } else {
                    false
                };
                if released_from_jail {
                    let msg = "You have served your sentence and been released from prison.".to_string();
                    interactables.last_activated_summary = Some(msg.clone());
                    if let Some(h) = hud.as_deref_mut() {
                        h.show(msg);
                    }
                } else {
                    // Delegate sleep & post-sleep Level-Up strictly to `wait.rs` + `levelup.rs`
                    // (never stage a separate 1-hour sleep session outside the Sleep/Wait flow).
                    open_wait.write(OpenWait {
                        sleep: Some(true),
                        unchecked: false,
                        hours: None,
                        bed: None,
                    });
                }
            }
            OblivionActivateKind::Horse => {
                let script_mounted_here = script
                    .as_deref()
                    .and_then(|s| s.rt.as_ref())
                    .is_some_and(|rt| {
                        nvf_play::activate::mounted_oblivion_horse_id(&rt.game)
                            == Some(ev.reference)
                    });
                if (horse.mounted && horse.mount_form_id == Some(ev.reference)) || script_mounted_here {
                    if !horse.mounted || horse.mount_form_id != Some(ev.reference) {
                        horse.mounted = true;
                        horse.mount_form_id = Some(ev.reference);
                    }
                    let safe_pos = nvf_oblivion::riding::dismount(
                        &mut horse, script.as_deref_mut(), sim.as_deref_mut(),
                        player_ctx.player.as_deref_mut(), player_ctx.phys.as_deref_mut(),
                    );
                    let Some(dismount_pos) = safe_pos else {
                        let msg = "There is not enough room to dismount here.".to_string();
                        crate::__nvf_fast_log_info!(
                            "oblivion horse: dismount refused for 0x{:08X} ({}) — no clear standing spot",
                            ev.reference, ev.name
                        );
                        interactables.last_activated_summary = Some(msg.clone());
                        if let Some(h) = hud.as_deref_mut() {
                            h.show(msg);
                        }
                        continue;
                    };
                    let msg = format!("Dismounted {}", ev.name);
                    crate::__nvf_fast_log_info!(
                        "oblivion horse: dismounted 0x{:08X} ({}) to ({:.1}, {:.1}, {:.1})",
                        ev.reference, ev.name, dismount_pos[0], dismount_pos[1], dismount_pos[2]
                    );
                    interactables.last_activated_summary = Some(msg.clone());
                    if let Some(h) = hud.as_deref_mut() {
                        h.show(msg);
                    }
                } else {
                    // Revalidate live availability and ownership right before mutating mount
                    // state or crime bounty (guards against scripts killing, disabling, or
                    // transferring ownership between crosshair pick and mount handling).
                    let lo_opt = world_data.as_deref().map(|wd| wd.lo);
                    let is_horse_base = sim
                        .as_deref()
                        .is_some_and(|s| nvf_play::activate::is_oblivion_horse_base(s, base_fid));
                    let (still_available, access, unconscious) = if let Some(rt) =
                        script.as_deref().and_then(|s| s.rt.as_ref())
                    {
                        let world_ref = sim.as_deref().map(|s| &s.world).unwrap_or(&rt.game.world);
                        let avail = nvf_oblivion::world::is_horse_mount_still_available(
                            &rt.game,
                            world_ref,
                            lo_opt,
                            fid,
                            is_horse_base,
                        );
                        let acc = nvf_oblivion::world::resolve_horse_mount_access(
                            &rt.game, world_ref, lo_opt, fid,
                        );
                        (avail, acc, rt.game.knockout(fid).is_some())
                    } else {
                        (
                            false,
                            nvf_oblivion::world::HorseMountAccess::Deleted,
                            false,
                        )
                    };
                    if !still_available || access == nvf_oblivion::world::HorseMountAccess::Deleted {
                        let msg = "You cannot mount this horse right now.".to_string();
                        crate::__nvf_fast_log_info!(
                            "oblivion horse: mount refused for 0x{:08X} ({}) — unavailable or deleted",
                            ev.reference, ev.name
                        );
                        interactables.last_activated_summary = Some(msg.clone());
                        if let Some(h) = hud.as_deref_mut() {
                            h.show(msg);
                        }
                        continue;
                    }
                    // Decode horse health, speed multiplier, and Essential flag generically from
                    // the winning `CREA` record (zero FormID branches).
                    let crea_stats = world_data
                        .as_deref()
                        .map(|wd| decode_horse_creature_stats(wd.lo, base_fid))
                        .unwrap_or_default();
                    let is_player_owned =
                        access == nvf_oblivion::world::HorseMountAccess::PlayerOwned;
                    let mut hs = HorseState::from_def(
                        &HorseDef {
                            form_id: fid,
                            name: ev.name.clone(),
                            speed_mult: crea_stats.speed_mult,
                        },
                        crea_stats.base_health,
                        is_player_owned,
                        crea_stats.is_essential,
                    );
                    // Horse armor is not keyed to horse identities here: an armored horse is
                    // its own winning `CREA` record (model and stats), swapped in by scripts.
                    if should_open_unconscious_horse_inventory(hs.is_essential, unconscious) {
                        // Open ONLY this specific horse reference's own simulation inventory;
                        // never copy or materialize shared storage across unrelated mounts.
                        open_container.write(OpenContainer { container: fid.0 });
                        let msg = format!("Opened {} inventory", ev.name);
                        interactables.last_activated_summary = Some(msg.clone());
                        if let Some(h) = hud.as_deref_mut() {
                            h.show(msg);
                        }
                        continue;
                    }
                    let strength = script
                        .as_deref()
                        .and_then(|s| s.rt.as_ref())
                        .and_then(|rt| rt.game.player.oblivion.as_ref())
                        .map_or(40.0, |o| f32::from(o.attribute(OblivionAttribute::Strength)));
                    let carry_weight = player_inventory_carry_weight(sim.as_deref());
                    if progression.over_encumbered || !can_mount_while_encumbered(carry_weight, strength) {
                        let msg = "You are over-encumbered and cannot mount.".to_string();
                        crate::__nvf_fast_log_info!(
                            "oblivion horse: mount refused for 0x{:08X} ({}) — over-encumbered (carry={:.1}, str={:.1})",
                            ev.reference, ev.name, carry_weight, strength
                        );
                        interactables.last_activated_summary = Some(msg.clone());
                        if let Some(h) = hud.as_deref_mut() {
                            h.show(msg);
                        }
                        continue;
                    }
                    let mounted_ok = if let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) {
                        let (ok, added) = nvf_oblivion::world::try_mount_horse_and_report_theft(
                            rt,
                            sim.as_deref_mut(),
                            fid,
                            access,
                            &mut hs,
                            &mut horse.reported_horse_thefts,
                        );
                        if added > 0 {
                            crate::__nvf_fast_log_info!(
                                "oblivion horse: witnessed theft of 0x{:08X} ({}) added {added} bounty",
                                ev.reference, ev.name
                            );
                        }
                        ok
                    } else {
                        false
                    };
                    if !mounted_ok {
                        let msg = "You cannot mount this horse right now.".to_string();
                        crate::__nvf_fast_log_info!(
                            "oblivion horse: mount refused for 0x{:08X} ({}) — try_mount_horse returned false",
                            ev.reference, ev.name
                        );
                        interactables.last_activated_summary = Some(msg.clone());
                        if let Some(h) = hud.as_deref_mut() {
                            h.show(msg);
                        }
                        continue;
                    }
                    if is_player_owned {
                        if let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) {
                            rt.game.oblivion_scripts.last_ridden_horse = Some(fid);
                        }
                    }
                    if let Some(control) = player_ctx.controls.as_deref_mut() {
                        control.sneak = false;
                    }
                    if let Some(intent) = player_ctx.movement.as_deref_mut() {
                        intent.sneak = false;
                    }
                    horse.mounted = true;
                    horse.mount_form_id = Some(ev.reference);
                    horse.horse_state = Some(hs);
                    // Seat immediately in the looping mounted idle clip so the rider sits
                    // cleanly in the saddle on frame 1 instead of looping a mount-up clip.
                    horse.active_kf = HORSE_IDLE_KF;
                    if let Some(p) = player_ctx.player.as_deref_mut() {
                        p.eye_height = nvf_oblivion::world::HORSE_RIDER_SEATED_EYE_HEIGHT;
                        if let Some(horse_pos) = sim
                            .as_deref()
                            .and_then(|s| s.world.peek(fid).map(|st| st.pos).or_else(|| s.refs.get(fid).map(|r| r.pos)))
                        {
                            let rider_pos = nvf_oblivion::world::horse_rider_mount_position(horse_pos);
                            p.feet = rider_pos;
                            if let Some(ph) = player_ctx.phys.as_deref_mut() {
                                if let Some(mut c) = ph.player.take() {
                                    ph.world.place_character(&mut c, rider_pos);
                                    c.grounded = true;
                                    c.ground_gap = Some(0.0);
                                    ph.player = Some(c);
                                }
                                ph.prev_feet = rider_pos;
                                ph.player_lift.reset();
                            }
                        }
                    }
                    let msg = format!("Mounted {}", ev.name);
                    crate::__nvf_fast_log_info!(
                        "oblivion horse: mounted 0x{:08X} ({}) access={access:?}",
                        ev.reference, ev.name
                    );
                    interactables.last_activated_summary = Some(msg.clone());
                    if let Some(h) = hud.as_deref_mut() {
                        h.show(msg);
                    }
                }
            }
            OblivionActivateKind::Pickpocket => {
                stealth.pickpocket_cooldowns.clear_expired(current_day);
                if stealth
                    .pickpocket_cooldowns
                    .is_blocked_until_midnight(fid, current_day)
                {
                    let msg = format!("{} will not let you pickpocket until midnight.", ev.name);
                    interactables.last_activated_summary = Some(msg.clone());
                    if let Some(h) = hud.as_deref_mut() {
                        h.show(msg);
                    }
                } else if let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) {
                    let is_essential = rt
                        .game
                        .forms
                        .essential
                        .get(&base_fid)
                        .copied()
                        .or_else(|| rt.game.data.actors.get(&base_fid).map(|a| a.essential))
                        .unwrap_or(false)
                        || rt.game.extra.get(&fid).and_then(|e| e.essential).unwrap_or(false);
                    let is_ragdolled = rt.game.knockout(fid).is_some();
                    let chance = {
                        let obl = rt
                            .game
                            .player
                            .oblivion
                            .get_or_insert_with(OblivionCharacterState::default);
                        let sneak_lvl = obl.skill(OblivionSkill::Sneak);
                        let c = pickpocket_effective_chance(
                            sneak_lvl,
                            15,
                            25,
                            1.0,
                            false,
                            is_ragdolled,
                            is_essential,
                        );
                        let _ = apply_skill_use_event(obl, SkillUseEvent::SneakPickpocket);
                        c
                    };
                    // P1-14: Separate pickpocket open from caught!
                    // Opening the pocket menu is NOT a theft crime and must not fine the player
                    // (actual caught theft rolls report crime once in `nvf_play::pickpocket::results`).
                    let reverse_eligible = sim
                        .as_deref()
                        .and_then(|s| {
                            s.world.peek(FormId::PLAYER_REF).and_then(|p| {
                                p.inventory.as_ref().map(|inv| {
                                    inv.iter()
                                        .filter(|&(item_id, count)| {
                                            count > 0
                                                && s.forms.item(item_id).is_some_and(|it| {
                                                    validate_oblivion_reverse_pickpocket(
                                                        it.weight.unwrap_or(0.0),
                                                    )
                                                })
                                        })
                                        .count()
                                })
                            })
                        })
                        .unwrap_or(0);
                    let msg = format!(
                        "Pickpocket {} ({chance:.0}% chance; {reverse_eligible} zero-weight reverse-plant item(s))",
                        ev.name
                    );
                    interactables.last_activated_summary = Some(msg);
                }
            }
        }
    }
}

type MountedHorseRig = (
    Entity,
    &'static ActorRig,
    Option<&'static mut Locomotion>,
    Option<&'static mut nvf_assets::anim_play::BlendPlayer>,
);

impl nvf_oblivion::riding::MountRig for ActorRig {
    fn mount_reference(&self) -> u32 { self.reference }
}

fn sync_oblivion_horse_mount(
    mut commands: Commands,
    mut horse: ResMut<OblivionHorseMountState>,
    mut models: ModelCtx,
    horses: Query<(Entity, &ActorRig)>,
    armor_vis: Query<Entity, With<OblivionHorseArmorVisual>>,
) {
    let Some(target_ref) = horse.mount_form_id else {
        for e in armor_vis.iter() {
            commands.entity(e).despawn();
        }
        horse.armor_attached_entity = None;
        return;
    };
    // No identity-keyed horse armor overlay: the mounted horse's winning `CREA` record
    // already carries its own (armored or plain) model.
    horse.armor_kind = OblivionHorseArmorKind::None;
    // Bind live ActorRig entity & real Bip02 Spine1 / Bip02 Pelvis bone entity.
    for (entity, rig) in &horses {
        if rig.reference != target_ref {
            continue;
        }
        horse.mounted_entity = Some(entity);
        let bone_names: Vec<&str> = rig
            .skel
            .names
            .iter()
            .filter_map(|n| n.as_deref())
            .collect();
        let chosen_bone = resolve_horse_attach_bone(&bone_names);
        horse.attach_bone = chosen_bone;
        let bone_idx = rig
            .skel
            .names
            .iter()
            .position(|n| n.as_deref().is_some_and(|s| s.eq_ignore_ascii_case(chosen_bone)));
        horse.attach_bone_entity = bone_idx.and_then(|idx| rig.nodes.get(idx).copied());

        // Attach DLCHorseArmor NIFs onto the live horse entity if armored.
        if let Some(armor_nifs) = horse_armor_nifs(horse.armor_kind) {
            if horse.armor_attached_entity.is_none() {
                if let Some(pm) = models.model(armor_nifs.body) {
                    let holder = commands
                        .spawn((
                            Name::new("OblivionHorseArmor"),
                            OblivionHorseArmorVisual,
                            Transform::IDENTITY,
                            Visibility::Inherited,
                            ChildOf(entity),
                        ))
                        .id();
                    let _ = crate::shot_fx::spawn_model(&mut commands, holder, &pm, Transform::IDENTITY);
                    if let Some(bridle_pm) = models.model(armor_nifs.bridle) {
                        let _ = crate::shot_fx::spawn_model(
                            &mut commands,
                            holder,
                            &bridle_pm,
                            Transform::IDENTITY,
                        );
                    }
                    horse.armor_attached_entity = Some(holder);
                }
            }
        }

        break;
    }
}

fn pose_mounted_horse(
    time: Res<Time>,
    mut horse: ResMut<OblivionHorseMountState>,
    mut parts: Option<ResMut<nvf_assets::actor::ActorParts>>,
    mut models: ModelCtx,
    mut horses: Query<MountedHorseRig>,
    mut clip_cache: Local<HorseClipCache>,
    (player, intent): (Option<ResMut<Player>>, Option<Res<MoveIntent>>),
) {
    let Some(entity) = horse.mounted_entity else { return };
    let Ok((_, rig, loco, blend_player)) = horses.get_mut(entity) else { return };
    if let Some(mut loco) = loco {
        loco.velocity = [0., horse.ride.speed];
        loco.turn = -intent.as_deref().map_or(0., |mi| mi.right) * HORSE_TURN_RATE_RAD_PER_SEC;
        loco.in_air = horse.airborne;
        let _ = loco.set_swimming(horse.swimming);
    }
    if let Some(mut bp) = blend_player {
        let kf_path = horse.active_kf;
        let key = (rig.base, kf_path);
        let bound_opt = if let Some(cached) = clip_cache.get(&key) {
            cached.clone()
        } else {
            let loaded = parts.as_deref_mut().and_then(|cache| {
                let mut ctx = nvf_assets::actor::ActorCtx {
                    cache,
                    models: &mut models,
                };
                nvf_assets::actor::ClipSource::clip(&mut ctx, kf_path).map(|clip| {
                    std::sync::Arc::new(nvf_assets::actor::bind_clip(&rig.skel, clip))
                })
            });
            clip_cache.insert(key, loaded.clone());
            loaded
        };
        if let Some(bound) = bound_opt {
            nvf_oblivion::riding::pose_mount(&mut horse, &mut bp, &rig.skel, bound, time.delta_secs());
            if let Some(mut p) = player {
                p.eye_height = (HORSE_RIDER_SEATED_EYE_HEIGHT + horse.ride.pad) * horse.ride.scale;
            }
        }
    }
}

/// B44 safety net: if a player finishes sleeping in any bed (`RestEnded { sleep: true }`)
/// while still marked `player_in_jail`, cleanly release them to the prison exterior marker.
fn handle_oblivion_jail_sleep_release(
    mut ended: MessageReader<nvf_play::wait::RestEnded>,
    mut script: Option<ResMut<ScriptState>>,
    mut sim: Option<ResMut<SimState>>,
    mut hud: Option<ResMut<nvf_play::activate::HudMessage>>,
) {
    if !nvf_assets::data::oblivion_game() {
        ended.clear();
        return;
    }
    let slept = ended.read().any(|r| r.sleep && r.hours > 0);
    if !slept {
        return;
    }
    let released = if let (Some(rt), Some(s)) = (
        script.as_deref_mut().and_then(|sc| sc.rt.as_mut()),
        sim.as_deref_mut(),
    ) {
        if rt.game.oblivion_scripts.player_in_jail {
            nvf_play::script::with_world(rt, s, |rt| {
                fnv_game::oblivion_systems::release_player_from_jail(&mut rt.game)
            })
        } else {
            false
        }
    } else {
        false
    };
    if released {
        if let Some(h) = hud.as_deref_mut() {
            h.show("You have served your sentence and been released from prison.".to_string());
        }
    }
}

/// Applies the script-driven door and object operations (`oblivion_scripts`) each frame.
///
/// Trap contact, trap damage, trap sounds and DLC fixture proximity are deliberately not
/// decided here. A scripted trigger volume (`nvf_play::script_trigger`, built from the
/// reference's model phantoms or solid bounds) delivers `OnTrigger*` to the activator's own
/// script, and that script decides what happens (damage, sounds, linked activations). An
/// activator that merely carries an `ACTI.SNAM` looping sound is never treated as a trap.
fn tick_live_contacts(
    gate: OblivionPlayGate,
    mut door_cache: Local<std::collections::BTreeMap<FormId, bool>>,
    sim: Option<ResMut<SimState>>,
    script: Option<ResMut<ScriptState>>,
    mut doors: Option<ResMut<nvf_play::doors::Doors>>,
) {
    if !nvf_assets::data::oblivion_game() || !gate.is_playing() {
        return;
    }
    let (Some(mut sim), Some(mut script)) = (sim, script) else {
        return;
    };
    let Some(rt) = script.rt.as_mut() else { return };
    apply_script_objects(&rt.game.oblivion_scripts, &mut door_cache, &mut sim.world, |id, open| {
        if let Some(d) = doors.as_deref_mut() {
            d.set_open(id.0, open);
        }
    });
}

#[cfg(test)]
mod horse_mount_sync_tests {
    use super::*;
    use std::sync::Arc;
    use std::time::Duration;

    fn test_horse_app(horse_ref: u32) -> (App, Entity) {
        let tmp = std::env::temp_dir().join(format!("nvf_horse_mount_test_{horse_ref}"));
        let _ = std::fs::create_dir_all(&tmp);
        let vfs = Arc::new(fnv_vfs::Vfs::open(&tmp, &[]).unwrap());
        let schema = Arc::new(fnv_nif::Schema::default());
        let mut app = App::new();
        app.insert_resource(State::new(nvf_play::PlayState::Playing))
            .init_resource::<Time>()
            .init_resource::<MoveIntent>()
            .init_resource::<OblivionHorseMountState>()
            .init_resource::<nvf_play::phys::PhysState>()
            .insert_resource(nvf_play::Location { world: 0x3C, interior: None })
            .insert_resource(Player {
                heading: 0.0,
                pitch: 0.0,
                eye_height: nvf_play::player::EYE_HEIGHT,
                feet: [0.0, 0.0, 0.0],
                body_eye: None,
                body_view: None,
                placed: None,
            })
            .insert_resource(nvf_assets::GameData::new(vfs, schema))
            .init_resource::<Assets<Mesh>>()
            .init_resource::<Assets<Image>>()
            .init_resource::<Assets<nvf_assets::NifMaterial>>()
            .init_resource::<Assets<bevy::mesh::skinning::SkinnedMeshInverseBindposes>>()
            .init_resource::<nvf_assets::model::ModelCache>()
            .init_resource::<nvf_assets::TextureCache>();

        let mut script = ScriptState::over_plugins(&[]);
        {
            let rt = script.rt.as_mut().unwrap();
            rt.game.oblivion_scripts.riding_horse = true;
            rt.game.other.drivables.horses.mounted = Some(FormId(horse_ref));
        }
        app.insert_resource(script);

        let mut horse_state = app.world_mut().resource_mut::<OblivionHorseMountState>();
        horse_state.mounted = true;
        horse_state.mount_form_id = Some(horse_ref);
        horse_state.mounted_cell_id = Some(0x3C);

        let cell_root = app
            .world_mut()
            .spawn((Transform::IDENTITY, GlobalTransform::IDENTITY))
            .id();
        let skel = Arc::new(nvf_assets::actor::PreparedSkeleton {
            names: vec![Some("Bip02 Spine1".to_string())],
            ..Default::default()
        });
        let horse_entity = app
            .world_mut()
            .spawn((
                ActorRig {
                    reference: horse_ref,
                    base: 0x100,
                    body: 0,
                    skeleton: String::new(),
                    skel,
                    nodes: vec![cell_root],
                    base_scale: 1.0,
                },
                Transform::IDENTITY,
                GlobalTransform::IDENTITY,
                ChildOf(cell_root),
            ))
            .id();
        app.add_systems(Update, (nvf_oblivion::riding::reconcile::<ActorRig>, sync_oblivion_horse_mount, nvf_oblivion::riding::drive, pose_mounted_horse).chain());
        (app, horse_entity)
    }

    #[test]
    fn stationary_horse_not_in_phys_npcs_stays_mounted_and_moves_forward() {
        let prev = nvf_assets::data::oblivion_game();
        nvf_assets::data::set_oblivion_game(true);
        const HORSE_REF: u32 = 0x0000_7701;
        let (mut app, _horse_e) = test_horse_app(HORSE_REF);
        assert!(
            !app.world().resource::<nvf_play::phys::PhysState>().npcs.contains_key(&HORSE_REF),
            "stationary horse starts absent from phys.npcs"
        );
        app.world_mut().resource_mut::<MoveIntent>().forward = 1.0;

        for _ in 0..12 {
            app.world_mut().resource_mut::<Time>().advance_by(Duration::from_secs_f32(1.0 / 60.0));
            app.update();
        }

        let horse = app.world().resource::<OblivionHorseMountState>();
        assert!(horse.mounted, "stationary horse without phys.npcs or Locomotion must stay mounted");
        assert_eq!(horse.mount_form_id, Some(HORSE_REF));
        let feet = app.world().resource::<Player>().feet;
        assert!(feet[1] > 10.0, "mounted horse must advance forward along +Y, got {feet:?}");

        // Negative control 1: interior cell transition cleanly dismounts.
        app.world_mut().resource_mut::<nvf_play::Location>().interior = Some(0x9999);
        app.world_mut().resource_mut::<Time>().advance_by(Duration::from_secs_f32(1.0 / 60.0));
        app.update();
        assert!(
            !app.world().resource::<OblivionHorseMountState>().mounted,
            "interior cell transition must dismount"
        );
        nvf_assets::data::set_oblivion_game(prev);
    }

    #[test]
    fn dead_mounted_horse_dismounts_cleanly() {
        let prev = nvf_assets::data::oblivion_game();
        nvf_assets::data::set_oblivion_game(true);
        const HORSE_REF: u32 = 0x0000_7702;
        let (mut app, _horse_e) = test_horse_app(HORSE_REF);
        app.world_mut()
            .resource_mut::<ScriptState>()
            .rt
            .as_mut()
            .unwrap()
            .game
            .extra
            .entry(FormId(HORSE_REF))
            .or_default()
            .dead = true;
        app.world_mut().resource_mut::<Time>().advance_by(Duration::from_secs_f32(1.0 / 60.0));
        app.update();
        assert!(
            !app.world().resource::<OblivionHorseMountState>().mounted,
            "dead horse must dismount cleanly"
        );
        nvf_assets::data::set_oblivion_game(prev);
    }

    #[test]
    fn stationary_horse_mounted_through_activation_entry_stays_mounted_and_moves_forward() {
        let prev = nvf_assets::data::oblivion_game();
        nvf_assets::data::set_oblivion_game(true);
        const HORSE_REF: u32 = 0x0000_7703;
        const HORSE_BASE: u32 = 0x0000_0100;
        let (mut app, _horse_e) = test_horse_app(HORSE_REF);

        // Reset all pre-seeded mount state and install a real TES4 ScriptState so mounting
        // enters strictly via the live activation handler!
        {
            let mut hs = app.world_mut().resource_mut::<OblivionHorseMountState>();
            hs.mounted = false;
            hs.mount_form_id = None;
            hs.mounted_cell_id = None;
            hs.horse_state = None;
        }
        {
            let mut hedr = Vec::new();
            hedr.extend_from_slice(&1.0f32.to_le_bytes());
            hedr.extend_from_slice(&0u32.to_le_bytes());
            hedr.extend_from_slice(&0x0000_0800u32.to_le_bytes());
            let mut body = Vec::new();
            body.extend_from_slice(b"HEDR");
            body.extend_from_slice(&(hedr.len() as u16).to_le_bytes());
            body.extend_from_slice(&hedr);
            let mut raw = Vec::new();
            raw.extend_from_slice(b"TES4");
            raw.extend_from_slice(&(body.len() as u32).to_le_bytes());
            raw.extend_from_slice(&0u32.to_le_bytes());
            raw.extend_from_slice(&0u32.to_le_bytes());
            raw.extend_from_slice(&0u32.to_le_bytes());
            raw.extend_from_slice(&body);
            let plugin = fnv_esm::Plugin::parse(&raw, "HorseMountTest.esm".into()).unwrap();
            let script = ScriptState::over_plugins(&[plugin]);
            app.insert_resource(script);
        }
        app.add_message::<OblivionActivateEvent>()
            .add_message::<OpenWait>()
            .add_message::<OpenContainer>()
            .add_message::<RefChanged>()
            .init_resource::<OblivionInteractablesState>()
            .init_resource::<OblivionStealthState>()
            .init_resource::<OblivionProgressionRuntime>()
            .add_systems(
                Update,
                handle_oblivion_world_activations.before(nvf_oblivion::riding::reconcile::<ActorRig>),
            );

        app.world_mut().write_message(OblivionActivateEvent {
            reference: HORSE_REF,
            base: HORSE_BASE,
            kind: OblivionActivateKind::Horse,
            name: "Synthetic Steed".to_string(),
        });
        app.world_mut().resource_mut::<MoveIntent>().forward = 1.0;

        for _ in 0..12 {
            app.world_mut()
                .resource_mut::<Time>()
                .advance_by(Duration::from_secs_f32(1.0 / 60.0));
            app.update();
        }

        let horse = app.world().resource::<OblivionHorseMountState>();
        assert!(
            horse.mounted,
            "activation-entered mount on stationary horse without phys.npcs must remain mounted"
        );
        assert_eq!(horse.mount_form_id, Some(HORSE_REF));
        let rt = app.world().resource::<ScriptState>().rt.as_ref().unwrap();
        assert!(rt.game.oblivion_scripts.riding_horse, "activation entry must set canonical riding_horse state");
        assert_eq!(
            rt.game.other.drivables.horses.mounted,
            Some(FormId(HORSE_REF)),
            "activation entry must sync canonical other.drivables.horses.mounted"
        );
        assert_eq!(
            nvf_play::activate::mounted_oblivion_horse_id(&rt.game),
            Some(HORSE_REF)
        );
        let feet = app.world().resource::<Player>().feet;
        assert!(
            feet[1] > 10.0,
            "activation-mounted stationary horse must advance forward along +Y, got {feet:?}"
        );
        assert!(
            (app.world().resource::<Player>().eye_height - nvf_oblivion::world::HORSE_RIDER_SEATED_EYE_HEIGHT).abs() < 1e-3,
            "mounted player must hold seated horse eye height"
        );
        nvf_assets::data::set_oblivion_game(prev);
    }

    #[test]
    fn held_carryable_light_spawns_visible_top_level_point_light_and_despawns_when_extinguished() {
        let mut app = App::new();
        app.insert_resource(Player {
            feet: [100.0, 200.0, 50.0],
            heading: 0.0,
            pitch: 0.0,
            ..Default::default()
        });
        app.insert_resource(OblivionTorchState {
            held: Some(nvf_oblivion::torch::HeldLight {
                id: FormId(0x00FE_0101),
                path: r"lights\synthetic_lantern.nif".into(),
                radius: 512.0,
                rgb: [255, 190, 96],
                flags: 2,
            }),
            equipped_left_hand: true,
            current_intensity: 1.0,
            ..Default::default()
        });
        app.add_systems(Update, sync_oblivion_torch_light);

        // Even with no mounted skeleton rig (1P holstered / hidden 3P rig), the PointLight
        // must spawn top-level with Visibility::Visible and record-driven range/color/intensity.
        app.update();
        let mut q = app.world_mut().query::<(&OblivionTorchLight, &PointLight, &Visibility, &Transform, Option<&ChildOf>)>();
        let items: Vec<_> = q.iter(app.world()).collect();
        assert_eq!(items.len(), 1, "expected 1 top-level OblivionTorchLight");
        let (_, light, vis, xf, parent) = items[0];
        assert!(parent.is_none(), "OblivionTorchLight must be top-level so hidden rigs never extinguish it");
        assert_eq!(*vis, Visibility::Visible);
        assert!((light.range - 512.0).abs() < 1e-3);
        assert!(light.intensity > 0.0);
        let expected_pos = fallback_torch_world_pos(app.world().resource::<Player>());
        assert!(xf.translation.distance(expected_pos) < 1e-3);

        // Negative control: extinguished torch (intensity == 0) must despawn the PointLight.
        app.world_mut().resource_mut::<OblivionTorchState>().current_intensity = 0.0;
        app.update();
        assert_eq!(q.iter(app.world()).count(), 0, "extinguished torch must despawn OblivionTorchLight");
    }

    #[test]
    fn exterior_leveled_neighborhood_expands_on_a_b_c_skips_cached_on_return_and_reresolves_on_clear() {
        use std::collections::{BTreeMap, BTreeSet};

        // Synthetic 5x3 exterior grid: x in -1..=3, y in -1..=1.
        let mut grid = BTreeMap::new();
        let mut next_id = 0x00FE_2000u32;
        for y in -1..=1 {
            for x in -1..=3 {
                grid.insert((x, y), next_id);
                next_id += 1;
            }
        }
        let lookup = |x: i32, y: i32| grid.get(&(x, y)).copied();
        let mut cache: BTreeSet<u32> = BTreeSet::new();

        // Enter A = (0, 0): resolves full 3x3 around (0, 0) = 9 unique cells (includes B = (1, 0)).
        let a_id = grid[&(0, 0)];
        let batch_a = unresolved_leveled_spawn_cells(a_id, Some((0, 0)), lookup, |c| cache.contains(&c));
        assert_eq!(batch_a.len(), 9);
        assert_eq!(batch_a.iter().copied().collect::<BTreeSet<_>>().len(), 9);
        cache.extend(batch_a);
        assert!(cache.contains(&grid[&(1, 0)]), "entering A caches adjacent B");

        // Transition A -> B = (1, 0): B is already cached, yet B's new eastern strip x=2 (3 cells) MUST resolve.
        let b_id = grid[&(1, 0)];
        let batch_b = unresolved_leveled_spawn_cells(b_id, Some((1, 0)), lookup, |c| cache.contains(&c));
        assert_eq!(batch_b.len(), 3, "B must resolve its 3 newly adjacent x=2 outer-strip cells");
        for y in -1..=1 {
            assert!(batch_b.contains(&grid[&(2, y)]));
        }
        cache.extend(batch_b);

        // Transition B -> C = (2, 0): C's new eastern strip x=3 (3 cells) resolves with zero duplicates.
        let c_id = grid[&(2, 0)];
        let batch_c = unresolved_leveled_spawn_cells(c_id, Some((2, 0)), lookup, |c| cache.contains(&c));
        assert_eq!(batch_c.len(), 3, "C must resolve its 3 newly adjacent x=3 outer-strip cells");
        for y in -1..=1 {
            assert!(batch_c.contains(&grid[&(3, y)]));
        }
        cache.extend(batch_c);

        // Return traversal C -> B -> A skips all already-cached cells cleanly.
        assert!(unresolved_leveled_spawn_cells(b_id, Some((1, 0)), lookup, |c| cache.contains(&c)).is_empty());
        assert!(unresolved_leveled_spawn_cells(a_id, Some((0, 0)), lookup, |c| cache.contains(&c)).is_empty());

        // Respawn / cache-clear on B re-resolves B cleanly.
        cache.remove(&b_id);
        let batch_respawn = unresolved_leveled_spawn_cells(b_id, Some((1, 0)), lookup, |c| cache.contains(&c));
        assert_eq!(batch_respawn, vec![b_id]);
    }
}
