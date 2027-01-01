//! Native Oblivion world simulation types, BSA asset catalogs, torch/water/lava/weather/horse
//! state & formulas, progression/stealth/interactables runtime resources, and unit tests.

use bevy::asset::RenderAssetUsages;
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::prelude::*;
use fnv_game::oblivion_living_world::{
    can_reverse_pickpocket_item, effective_sneak_or_power_attack_multiplier,
    evaluate_mastery_perks, sneak_attack_multiplier, AyleidTrapState, AyleidWellTracker,
    CellRespawnTracker, DoomstoneTracker, FloraNode, HorseState, LeveledListDef, LeveledListKind,
    MasteryPerkEffects, NirnrootTracker, PickpocketCooldownTracker, RunestoneTracker,
    SleepLevelUpSession, SneakAttackKind, StealthAlertTier, StealthStatus,
};
use fnv_game::oblivion_rpg::{OblivionAttribute, OblivionCharacterState};
use fnv_sim::FormId;
use std::collections::{BTreeMap, BTreeSet};

/// Actor rigs inherit the root rotation and cell offset. Keep their scale intact.
pub fn set_cell_actor_pose(
    local: &mut Transform,
    cell: &GlobalTransform,
    pos: [f32; 3],
    heading: f32,
) {
    let origin = nvf_play::space::to_game(cell.translation());
    local.translation = Vec3::from(pos) - Vec3::from(origin);
    local.rotation = Quat::from_rotation_z(-heading);
}

pub const TORCH02_FORM_ID: u32 = 0x0002_CF9F;
pub const TORCH02_MESH_LIT: &str = "meshes\\lights\\torch02.nif";
pub const TORCH02_MESH_UNLIT: &str = "meshes\\lights\\torch02noflame.nif";
/// Verified flame texture inside `Oblivion - Textures - Compressed.bsa` (also referenced by `torch02.nif`).
pub const TORCH02_FLAME_TEXTURE: &str = "textures\\fire\\fireflameparticle.dds";
/// Default burn duration for a fresh `Torch02` in seconds.
pub const DEFAULT_TORCH_BURN_SECS: f32 = 1000.0;
pub const TORCH02_SFX_LOOP: &str = "sound\\fx\\itm\\itm_torchheld_lp.wav";
pub const TORCH02_SFX_EQUIP: &str = "sound\\fx\\itm\\itm_torchheld_equip.wav";
pub const TORCH02_SFX_EXTINGUISH: &str = "sound\\fx\\itm\\itm_torchheld_ext.wav";
#[allow(dead_code)]
pub const TORCH02_SFX_UNEQUIP: &str = "sound\\fx\\itm\\itm_torchheld_unequip.wav";
/// Verified `Torch02` (`0x0002CF9F`) radius, color, and flags [observed: `Oblivion.esm` LIGH].
pub const TORCH02_RADIUS: f32 = 768.0;
pub const TORCH02_COLOR_RGB: [u8; 3] = [184, 123, 69]; // #B87B45
pub const TORCH02_FLAGS: u32 = 0x0000_003B; // dynamic | can_carry | flicker | off_by_default
/// Handheld torch flicker intensity envelope [design].
pub const TORCH_FLICKER_MIN_RATIO: f32 = 0.72;
pub const TORCH_FLICKER_MAX_RATIO: f32 = 1.18;

/// Static + live light specification for Oblivion's handheld `Torch02`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TorchPointLightSpec {
    pub form_id: u32,
    pub mesh_path: &'static str,
    pub radius: f32,
    pub color_rgb: [u8; 3],
    pub flags: u32,
    pub intensity: f32,
    pub loop_sfx: &'static str,
    pub equip_sfx: &'static str,
    pub extinguish_sfx: &'static str,
}

/// Builds the point-light specification for a lit or unlit `Torch02`.
pub fn torch_point_light_spec(lit: bool, intensity: f32) -> TorchPointLightSpec {
    let clamped = if lit && intensity.is_finite() { intensity.max(0.0) } else { 0.0 };
    TorchPointLightSpec {
        form_id: TORCH02_FORM_ID,
        mesh_path: if lit { TORCH02_MESH_LIT } else { TORCH02_MESH_UNLIT },
        radius: TORCH02_RADIUS,
        color_rgb: TORCH02_COLOR_RGB,
        flags: TORCH02_FLAGS,
        intensity: clamped,
        loop_sfx: TORCH02_SFX_LOOP,
        equip_sfx: TORCH02_SFX_EQUIP,
        extinguish_sfx: TORCH02_SFX_EXTINGUISH,
    }
}

/// Smooth deterministic torch flame flicker bounded strictly to
/// `[base_intensity * TORCH_FLICKER_MIN_RATIO, base_intensity * TORCH_FLICKER_MAX_RATIO]`.
pub fn torch_flicker_intensity(time_secs: f32, base_intensity: f32) -> f32 {
    if !base_intensity.is_finite() || base_intensity <= 0.0 {
        return 0.0;
    }
    let t = if time_secs.is_finite() { time_secs } else { 0.0 };
    let wave = 0.50 * (t * 6.3).sin() + 0.30 * (t * 13.7 + 1.1).sin() + 0.20 * (t * 23.1 + 2.4).sin();
    let ratio = (0.95 + wave * 0.23).clamp(TORCH_FLICKER_MIN_RATIO, TORCH_FLICKER_MAX_RATIO);
    base_intensity * ratio
}

/// Runtime state of the player's left-hand equipped torch, tracking burn time per
/// torch instance so re-equipping an exhausted torch never refills it.
#[derive(Resource, Debug, Clone, PartialEq)]
pub struct OblivionTorchState {
    pub held: Option<crate::torch::HeldLight>,
    pub equipped_left_hand: bool,
    pub submerged_extinguished: bool,
    pub base_intensity: f32,
    pub current_intensity: f32,
    pub remaining_burn_secs: f32,
    pub active_instance_id: u32,
    pub remaining_by_instance: BTreeMap<u32, f32>,
    pub active_spec: TorchPointLightSpec,
    pub pending_sfx: Option<&'static str>,
}

impl Default for OblivionTorchState {
    fn default() -> Self {
        Self {
            held: None,
            equipped_left_hand: false,
            submerged_extinguished: false,
            base_intensity: 1.0,
            current_intensity: 0.0,
            remaining_burn_secs: DEFAULT_TORCH_BURN_SECS,
            active_instance_id: 0,
            remaining_by_instance: BTreeMap::new(),
            active_spec: torch_point_light_spec(false, 0.0),
            pending_sfx: None,
        }
    }
}

/// Switches the active torch instance while preserving per-instance burn time.
/// An exhausted instance (`<= 0.0` seconds left) is never refilled on re-equip.
pub fn equip_torch_instance(torch: &mut OblivionTorchState, instance_id: u32, eye_submerged: bool) {
    torch
        .remaining_by_instance
        .insert(torch.active_instance_id, torch.remaining_burn_secs.max(0.0));
    torch.active_instance_id = instance_id;
    let remaining = *torch
        .remaining_by_instance
        .entry(instance_id)
        .or_insert(DEFAULT_TORCH_BURN_SECS);
    torch.remaining_burn_secs = if remaining.is_finite() && remaining >= 0.0 {
        remaining
    } else {
        0.0
    };
    if !eye_submerged && torch.remaining_burn_secs > 0.0 {
        torch.submerged_extinguished = false;
    }
}

/// Clears water-extinguish state on re-equip outside water without refilling an
/// exhausted torch instance.
pub fn reset_fresh_torch(torch: &mut OblivionTorchState, eye_submerged: bool) {
    if !eye_submerged && torch.remaining_burn_secs > 0.0 {
        torch.submerged_extinguished = false;
    }
}

// ============================================================================
// 2. Footstep Material SFX & Generic Physics Collision SFX (verified BSA paths)
// ============================================================================

/// Surface and action footstep material categories verified in `Oblivion - Sounds.bsa`.
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OblivionSurfaceMaterial {
    Earth,
    Grass,
    Metal,
    Snow,
    Stone,
    Water,
    Wood,
    ArmorHeavy,
    ArmorLight,
    HorseRide,
    Dodge,
}

const FST_EARTH: [&str; 11] = [
    "sound\\fx\\fst\\earth\\fst_earth_01.wav",
    "sound\\fx\\fst\\earth\\fst_earth_02.wav",
    "sound\\fx\\fst\\earth\\fst_earth_03.wav",
    "sound\\fx\\fst\\earth\\fst_earth_04.wav",
    "sound\\fx\\fst\\earth\\fst_earth_05.wav",
    "sound\\fx\\fst\\earth\\fst_earth_06.wav",
    "sound\\fx\\fst\\earth\\fst_earth_07.wav",
    "sound\\fx\\fst\\earth\\fst_earth_08.wav",
    "sound\\fx\\fst\\earth\\fst_earth_09.wav",
    "sound\\fx\\fst\\earth\\fst_earth_10.wav",
    "sound\\fx\\fst\\earth\\fst_earth_11.wav",
];
const FST_EARTH_LAND: [&str; 2] = [
    "sound\\fx\\fst\\earthland\\fst_earthland_01.wav",
    "sound\\fx\\fst\\earthland\\fst_earthland_02.wav",
];
const FST_GRASS: [&str; 8] = [
    "sound\\fx\\fst\\grass\\fst_grass_01.wav",
    "sound\\fx\\fst\\grass\\fst_grass_02.wav",
    "sound\\fx\\fst\\grass\\fst_grass_03.wav",
    "sound\\fx\\fst\\grass\\fst_grass_04.wav",
    "sound\\fx\\fst\\grass\\fst_grass_05.wav",
    "sound\\fx\\fst\\grass\\fst_grass_06.wav",
    "sound\\fx\\fst\\grass\\fst_grass_07.wav",
    "sound\\fx\\fst\\grass\\fst_grass_08.wav",
];
const FST_GRASS_LAND: [&str; 2] = [
    "sound\\fx\\fst\\grassland\\fst_grassland_01.wav",
    "sound\\fx\\fst\\grassland\\fst_grassland_02.wav",
];
const FST_METAL: [&str; 8] = [
    "sound\\fx\\fst\\metal\\fst_metal_01.wav",
    "sound\\fx\\fst\\metal\\fst_metal_02.wav",
    "sound\\fx\\fst\\metal\\fst_metal_03.wav",
    "sound\\fx\\fst\\metal\\fst_metal_04.wav",
    "sound\\fx\\fst\\metal\\fst_metal_05.wav",
    "sound\\fx\\fst\\metal\\fst_metal_06.wav",
    "sound\\fx\\fst\\metal\\fst_metal_07.wav",
    "sound\\fx\\fst\\metal\\fst_metal_08.wav",
];
const FST_METAL_LAND: [&str; 2] = [
    "sound\\fx\\fst\\metalland\\fst_metalland_01.wav",
    "sound\\fx\\fst\\metalland\\fst_metalland_02.wav",
];
const FST_SNOW: [&str; 8] = [
    "sound\\fx\\fst\\snow\\fst_snow_01.wav",
    "sound\\fx\\fst\\snow\\fst_snow_02.wav",
    "sound\\fx\\fst\\snow\\fst_snow_03.wav",
    "sound\\fx\\fst\\snow\\fst_snow_04.wav",
    "sound\\fx\\fst\\snow\\fst_snow_05.wav",
    "sound\\fx\\fst\\snow\\fst_snow_06.wav",
    "sound\\fx\\fst\\snow\\fst_snow_07.wav",
    "sound\\fx\\fst\\snow\\fst_snow_08.wav",
];
const FST_SNOW_LAND: [&str; 2] = [
    "sound\\fx\\fst\\snowland\\fst_snowland_01.wav",
    "sound\\fx\\fst\\snowland\\fst_snowland_02.wav",
];
const FST_STONE: [&str; 8] = [
    "sound\\fx\\fst\\stone\\fst_stone_01.wav",
    "sound\\fx\\fst\\stone\\fst_stone_02.wav",
    "sound\\fx\\fst\\stone\\fst_stone_03.wav",
    "sound\\fx\\fst\\stone\\fst_stone_04.wav",
    "sound\\fx\\fst\\stone\\fst_stone_05.wav",
    "sound\\fx\\fst\\stone\\fst_stone_06.wav",
    "sound\\fx\\fst\\stone\\fst_stone_07.wav",
    "sound\\fx\\fst\\stone\\fst_stone_08.wav",
];
const FST_STONE_LAND: [&str; 2] = [
    "sound\\fx\\fst\\stoneland\\fst_stoneland_01.wav",
    "sound\\fx\\fst\\stoneland\\fst_stoneland_02.wav",
];
const FST_WATER: [&str; 8] = [
    "sound\\fx\\fst\\water\\fst_water_01.wav",
    "sound\\fx\\fst\\water\\fst_water_02.wav",
    "sound\\fx\\fst\\water\\fst_water_03.wav",
    "sound\\fx\\fst\\water\\fst_water_04.wav",
    "sound\\fx\\fst\\water\\fst_water_05.wav",
    "sound\\fx\\fst\\water\\fst_water_06.wav",
    "sound\\fx\\fst\\water\\fst_water_07.wav",
    "sound\\fx\\fst\\water\\fst_water_08.wav",
];
const FST_WATER_LAND: [&str; 2] = [
    "sound\\fx\\fst\\waterland\\fst_waterland_01.wav",
    "sound\\fx\\fst\\waterland\\fst_waterland_02.wav",
];
const FST_WOOD: [&str; 8] = [
    "sound\\fx\\fst\\wood\\fst_wood_01.wav",
    "sound\\fx\\fst\\wood\\fst_wood_02.wav",
    "sound\\fx\\fst\\wood\\fst_wood_03.wav",
    "sound\\fx\\fst\\wood\\fst_wood_04.wav",
    "sound\\fx\\fst\\wood\\fst_wood_05.wav",
    "sound\\fx\\fst\\wood\\fst_wood_06.wav",
    "sound\\fx\\fst\\wood\\fst_wood_07.wav",
    "sound\\fx\\fst\\wood\\fst_wood_08.wav",
];
const FST_WOOD_LAND: [&str; 2] = [
    "sound\\fx\\fst\\woodland\\fst_woodland_01.wav",
    "sound\\fx\\fst\\woodland\\fst_woodland_02.wav",
];
const FST_ARMOR_HEAVY: [&str; 8] = [
    "sound\\fx\\fst\\armorheavy\\fst_armorheavy_01.wav",
    "sound\\fx\\fst\\armorheavy\\fst_armorheavy_02.wav",
    "sound\\fx\\fst\\armorheavy\\fst_armorheavy_03.wav",
    "sound\\fx\\fst\\armorheavy\\fst_armorheavy_04.wav",
    "sound\\fx\\fst\\armorheavy\\fst_armorheavy_05.wav",
    "sound\\fx\\fst\\armorheavy\\fst_armorheavy_06.wav",
    "sound\\fx\\fst\\armorheavy\\fst_armorheavy_07.wav",
    "sound\\fx\\fst\\armorheavy\\fst_armorheavy_08.wav",
];
const FST_ARMOR_LIGHT: [&str; 8] = [
    "sound\\fx\\fst\\armorlight\\fst_armorlight_01.wav",
    "sound\\fx\\fst\\armorlight\\fst_armorlight_02.wav",
    "sound\\fx\\fst\\armorlight\\fst_armorlight_03.wav",
    "sound\\fx\\fst\\armorlight\\fst_armorlight_04.wav",
    "sound\\fx\\fst\\armorlight\\fst_armorlight_05.wav",
    "sound\\fx\\fst\\armorlight\\fst_armorlight_06.wav",
    "sound\\fx\\fst\\armorlight\\fst_armorlight_07.wav",
    "sound\\fx\\fst\\armorlight\\fst_armorlight_08.wav",
];
const FST_HORSERIDE: [&str; 8] = [
    "sound\\fx\\fst\\horseride\\fst_horseride_01.wav",
    "sound\\fx\\fst\\horseride\\fst_horseride_02.wav",
    "sound\\fx\\fst\\horseride\\fst_horseride_03.wav",
    "sound\\fx\\fst\\horseride\\fst_horseride_04.wav",
    "sound\\fx\\fst\\horseride\\fst_horseride_05.wav",
    "sound\\fx\\fst\\horseride\\fst_horseride_06.wav",
    "sound\\fx\\fst\\horseride\\fst_horseride_07.wav",
    "sound\\fx\\fst\\horseride\\fst_horseride_08.wav",
];
const FST_DODGE: [&str; 2] = [
    "sound\\fx\\fst\\dodge\\fst_dodge.wav",
    "sound\\fx\\fst\\dodge\\fst_dodgebackward.wav",
];

/// Returns a verified lowercase BSA footstep or landing SFX path for `mat`.
#[allow(dead_code)]
pub fn footstep_sfx_path(mat: OblivionSurfaceMaterial, landing: bool, variant_idx: usize) -> &'static str {
    let table: &[&str] = match (mat, landing) {
        (OblivionSurfaceMaterial::Earth, false) => &FST_EARTH,
        (OblivionSurfaceMaterial::Earth, true) => &FST_EARTH_LAND,
        (OblivionSurfaceMaterial::Grass, false) => &FST_GRASS,
        (OblivionSurfaceMaterial::Grass, true) => &FST_GRASS_LAND,
        (OblivionSurfaceMaterial::Metal, false) => &FST_METAL,
        (OblivionSurfaceMaterial::Metal, true) => &FST_METAL_LAND,
        (OblivionSurfaceMaterial::Snow, false) => &FST_SNOW,
        (OblivionSurfaceMaterial::Snow, true) => &FST_SNOW_LAND,
        (OblivionSurfaceMaterial::Stone, false) => &FST_STONE,
        (OblivionSurfaceMaterial::Stone, true) => &FST_STONE_LAND,
        (OblivionSurfaceMaterial::Water, false) => &FST_WATER,
        (OblivionSurfaceMaterial::Water, true) => &FST_WATER_LAND,
        (OblivionSurfaceMaterial::Wood, false) => &FST_WOOD,
        (OblivionSurfaceMaterial::Wood, true) => &FST_WOOD_LAND,
        (OblivionSurfaceMaterial::ArmorHeavy, _) => &FST_ARMOR_HEAVY,
        (OblivionSurfaceMaterial::ArmorLight, _) => &FST_ARMOR_LIGHT,
        (OblivionSurfaceMaterial::HorseRide, _) => &FST_HORSERIDE,
        (OblivionSurfaceMaterial::Dodge, _) => &FST_DODGE,
    };
    table[variant_idx % table.len()]
}

/// Generic physics collision material groups under `sound\fx\phy\genericcollisions\`.
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OblivionPhysicsMaterial {
    Chain,
    Cloth,
    Earth,
    Glass,
    Grass,
    Metal,
    Organic,
    Stone,
    Water,
    Wood,
}

/// Impact weight tier for physics item drop SFX.
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OblivionImpactWeight {
    Light,
    Medium,
    Heavy,
}

const PHY_CHAIN: [&str; 5] = [
    "sound\\fx\\phy\\genericcollisions\\chain\\phy_chain_01.wav",
    "sound\\fx\\phy\\genericcollisions\\chain\\phy_chain_02.wav",
    "sound\\fx\\phy\\genericcollisions\\chain\\phy_chain_03.wav",
    "sound\\fx\\phy\\genericcollisions\\chain\\phy_chain_04.wav",
    "sound\\fx\\phy\\genericcollisions\\chain\\phy_chain_05.wav",
];
const PHY_CLOTH_L: [&str; 2] = [
    "sound\\fx\\phy\\genericcollisions\\cloth\\light\\phy_cloth_l_01.wav",
    "sound\\fx\\phy\\genericcollisions\\cloth\\light\\phy_cloth_l_02.wav",
];
const PHY_CLOTH_M: [&str; 2] = [
    "sound\\fx\\phy\\genericcollisions\\cloth\\medium\\phy_cloth_m_01.wav",
    "sound\\fx\\phy\\genericcollisions\\cloth\\medium\\phy_cloth_m_02.wav",
];
const PHY_CLOTH_H: [&str; 2] = [
    "sound\\fx\\phy\\genericcollisions\\cloth\\heavy\\phy_cloth_h_01.wav",
    "sound\\fx\\phy\\genericcollisions\\cloth\\heavy\\phy_cloth_h_02.wav",
];
const PHY_EARTH_L: [&str; 2] = [
    "sound\\fx\\phy\\genericcollisions\\earth\\light\\phy_earth_l_01.wav",
    "sound\\fx\\phy\\genericcollisions\\earth\\light\\phy_earth_l_02.wav",
];
const PHY_EARTH_M: [&str; 2] = [
    "sound\\fx\\phy\\genericcollisions\\earth\\medium\\phy_earth_m_01.wav",
    "sound\\fx\\phy\\genericcollisions\\earth\\medium\\phy_earth_m_02.wav",
];
const PHY_EARTH_H: [&str; 1] = [
    "sound\\fx\\phy\\genericcollisions\\earth\\heavy\\phy_earth_h_01.wav",
];
const PHY_GLASS_L: [&str; 3] = [
    "sound\\fx\\phy\\genericcollisions\\glass\\light\\phy_glass_l_01.wav",
    "sound\\fx\\phy\\genericcollisions\\glass\\light\\phy_glass_l_02.wav",
    "sound\\fx\\phy\\genericcollisions\\glass\\light\\phy_glass_l_03.wav",
];
const PHY_GLASS_M: [&str; 3] = [
    "sound\\fx\\phy\\genericcollisions\\glass\\medium\\phy_glass_m_01.wav",
    "sound\\fx\\phy\\genericcollisions\\glass\\medium\\phy_glass_m_02.wav",
    "sound\\fx\\phy\\genericcollisions\\glass\\medium\\phy_glass_m_03.wav",
];
const PHY_GLASS_H: [&str; 1] = [
    "sound\\fx\\phy\\genericcollisions\\glass\\heavy\\phy_glass_h_01.wav",
];
const PHY_GRASS_L: [&str; 2] = [
    "sound\\fx\\phy\\genericcollisions\\grass\\light\\phy_grass_l_01.wav",
    "sound\\fx\\phy\\genericcollisions\\grass\\light\\phy_grass_l_02.wav",
];
const PHY_GRASS_M: [&str; 2] = [
    "sound\\fx\\phy\\genericcollisions\\grass\\medium\\phy_grass_m_01.wav",
    "sound\\fx\\phy\\genericcollisions\\grass\\medium\\phy_grass_m_02.wav",
];
const PHY_GRASS_H: [&str; 1] = [
    "sound\\fx\\phy\\genericcollisions\\grass\\heavy\\phy_grass_h_01.wav",
];
const PHY_METAL_L: [&str; 4] = [
    "sound\\fx\\phy\\genericcollisions\\metal\\light\\phy_metal_l_01.wav",
    "sound\\fx\\phy\\genericcollisions\\metal\\light\\phy_metal_l_02.wav",
    "sound\\fx\\phy\\genericcollisions\\metal\\light\\phy_metal_l_03.wav",
    "sound\\fx\\phy\\genericcollisions\\metal\\light\\phy_metal_l_04.wav",
];
const PHY_METAL_M: [&str; 4] = [
    "sound\\fx\\phy\\genericcollisions\\metal\\medium\\phy_metal_m_01.wav",
    "sound\\fx\\phy\\genericcollisions\\metal\\medium\\phy_metal_m_02.wav",
    "sound\\fx\\phy\\genericcollisions\\metal\\medium\\phy_metal_m_03.wav",
    "sound\\fx\\phy\\genericcollisions\\metal\\medium\\phy_metal_m_04.wav",
];
const PHY_METAL_H: [&str; 4] = [
    "sound\\fx\\phy\\genericcollisions\\metal\\heavy\\phy_metal_h_01.wav",
    "sound\\fx\\phy\\genericcollisions\\metal\\heavy\\phy_metal_h_02.wav",
    "sound\\fx\\phy\\genericcollisions\\metal\\heavy\\phy_metal_h_03.wav",
    "sound\\fx\\phy\\genericcollisions\\metal\\heavy\\phy_metal_h_04.wav",
];
const PHY_ORGANIC: [&str; 3] = [
    "sound\\fx\\phy\\genericcollisions\\organic\\phy_organic_m_01.wav",
    "sound\\fx\\phy\\genericcollisions\\organic\\phy_organic_m_02.wav",
    "sound\\fx\\phy\\genericcollisions\\organic\\phy_organic_m_03.wav",
];
const PHY_STONE_L: [&str; 3] = [
    "sound\\fx\\phy\\genericcollisions\\stone\\light\\phy_stone_l_01.wav",
    "sound\\fx\\phy\\genericcollisions\\stone\\light\\phy_stone_l_02.wav",
    "sound\\fx\\phy\\genericcollisions\\stone\\light\\phy_stone_l_03.wav",
];
const PHY_STONE_M: [&str; 3] = [
    "sound\\fx\\phy\\genericcollisions\\stone\\medium\\phy_stone_m_01.wav",
    "sound\\fx\\phy\\genericcollisions\\stone\\medium\\phy_stone_m_02.wav",
    "sound\\fx\\phy\\genericcollisions\\stone\\medium\\phy_stone_m_03.wav",
];
const PHY_STONE_H: [&str; 3] = [
    "sound\\fx\\phy\\genericcollisions\\stone\\heavy\\phy_stone_h_01.wav",
    "sound\\fx\\phy\\genericcollisions\\stone\\heavy\\phy_stone_h_02.wav",
    "sound\\fx\\phy\\genericcollisions\\stone\\heavy\\phy_stone_h_03.wav",
];
const PHY_WATER_L: [&str; 4] = [
    "sound\\fx\\phy\\genericcollisions\\water\\light\\phy_water_l_01.wav",
    "sound\\fx\\phy\\genericcollisions\\water\\light\\phy_water_l_02.wav",
    "sound\\fx\\phy\\genericcollisions\\water\\light\\phy_water_l_03.wav",
    "sound\\fx\\phy\\genericcollisions\\water\\light\\phy_water_l_04.wav",
];
const PHY_WATER_M: [&str; 2] = [
    "sound\\fx\\phy\\genericcollisions\\water\\medium\\phy_water_m_01.wav",
    "sound\\fx\\phy\\genericcollisions\\water\\medium\\phy_water_m_02.wav",
];
const PHY_WATER_H: [&str; 2] = [
    "sound\\fx\\phy\\genericcollisions\\water\\heavy\\phy_water_h_01.wav",
    "sound\\fx\\phy\\genericcollisions\\water\\heavy\\phy_water_h_02.wav",
];
const PHY_WOOD_L: [&str; 3] = [
    "sound\\fx\\phy\\genericcollisions\\wood\\light\\phy_wood_l_01.wav",
    "sound\\fx\\phy\\genericcollisions\\wood\\light\\phy_wood_l_02.wav",
    "sound\\fx\\phy\\genericcollisions\\wood\\light\\phy_wood_l_03.wav",
];
const PHY_WOOD_M: [&str; 3] = [
    "sound\\fx\\phy\\genericcollisions\\wood\\medium\\phy_wood_m_01.wav",
    "sound\\fx\\phy\\genericcollisions\\wood\\medium\\phy_wood_m_02.wav",
    "sound\\fx\\phy\\genericcollisions\\wood\\medium\\phy_wood_m_03.wav",
];
const PHY_WOOD_H: [&str; 4] = [
    "sound\\fx\\phy\\genericcollisions\\wood\\heavy\\phy_wood_h_01.wav",
    "sound\\fx\\phy\\genericcollisions\\wood\\heavy\\phy_wood_h_02.wav",
    "sound\\fx\\phy\\genericcollisions\\wood\\heavy\\phy_wood_h_03.wav",
    "sound\\fx\\phy\\genericcollisions\\wood\\heavy\\phy_wood_h_04.wav",
];

/// Returns a verified lowercase BSA physics item collision SFX path.
#[allow(dead_code)]
pub fn physics_collision_sfx_path(
    mat: OblivionPhysicsMaterial,
    weight: OblivionImpactWeight,
    variant_idx: usize,
) -> &'static str {
    let table: &[&str] = match (mat, weight) {
        (OblivionPhysicsMaterial::Chain, _) => &PHY_CHAIN,
        (OblivionPhysicsMaterial::Cloth, OblivionImpactWeight::Light) => &PHY_CLOTH_L,
        (OblivionPhysicsMaterial::Cloth, OblivionImpactWeight::Medium) => &PHY_CLOTH_M,
        (OblivionPhysicsMaterial::Cloth, OblivionImpactWeight::Heavy) => &PHY_CLOTH_H,
        (OblivionPhysicsMaterial::Earth, OblivionImpactWeight::Light) => &PHY_EARTH_L,
        (OblivionPhysicsMaterial::Earth, OblivionImpactWeight::Medium) => &PHY_EARTH_M,
        (OblivionPhysicsMaterial::Earth, OblivionImpactWeight::Heavy) => &PHY_EARTH_H,
        (OblivionPhysicsMaterial::Glass, OblivionImpactWeight::Light) => &PHY_GLASS_L,
        (OblivionPhysicsMaterial::Glass, OblivionImpactWeight::Medium) => &PHY_GLASS_M,
        (OblivionPhysicsMaterial::Glass, OblivionImpactWeight::Heavy) => &PHY_GLASS_H,
        (OblivionPhysicsMaterial::Grass, OblivionImpactWeight::Light) => &PHY_GRASS_L,
        (OblivionPhysicsMaterial::Grass, OblivionImpactWeight::Medium) => &PHY_GRASS_M,
        (OblivionPhysicsMaterial::Grass, OblivionImpactWeight::Heavy) => &PHY_GRASS_H,
        (OblivionPhysicsMaterial::Metal, OblivionImpactWeight::Light) => &PHY_METAL_L,
        (OblivionPhysicsMaterial::Metal, OblivionImpactWeight::Medium) => &PHY_METAL_M,
        (OblivionPhysicsMaterial::Metal, OblivionImpactWeight::Heavy) => &PHY_METAL_H,
        (OblivionPhysicsMaterial::Organic, _) => &PHY_ORGANIC,
        (OblivionPhysicsMaterial::Stone, OblivionImpactWeight::Light) => &PHY_STONE_L,
        (OblivionPhysicsMaterial::Stone, OblivionImpactWeight::Medium) => &PHY_STONE_M,
        (OblivionPhysicsMaterial::Stone, OblivionImpactWeight::Heavy) => &PHY_STONE_H,
        (OblivionPhysicsMaterial::Water, OblivionImpactWeight::Light) => &PHY_WATER_L,
        (OblivionPhysicsMaterial::Water, OblivionImpactWeight::Medium) => &PHY_WATER_M,
        (OblivionPhysicsMaterial::Water, OblivionImpactWeight::Heavy) => &PHY_WATER_H,
        (OblivionPhysicsMaterial::Wood, OblivionImpactWeight::Light) => &PHY_WOOD_L,
        (OblivionPhysicsMaterial::Wood, OblivionImpactWeight::Medium) => &PHY_WOOD_M,
        (OblivionPhysicsMaterial::Wood, OblivionImpactWeight::Heavy) => &PHY_WOOD_H,
    };
    table[variant_idx % table.len()]
}

// ============================================================================
// 3. Underwater / Swimming / Breath / Audio Muffle / Lava / Nirnroot
// ============================================================================

#[allow(dead_code)]
pub const NIRNROOT_HUM_SFX: &str = "sound\\fx\\ambient\\amb_nirnroot_lp.wav";
#[allow(dead_code)]
pub const LAVA_CAUSTICS_TEXTURE: &str = "textures\\fire\\lava\\caustics_001.dds";
#[allow(dead_code)]
pub const LAVA_CAUSTICS_GLOW_TEXTURE: &str = "textures\\fire\\lava\\caustics_001_g.dds";

/// Default breath, drowning, lava, and underwater audio/fog tuning [design].
pub const DEFAULT_BASE_BREATH_SECS: f32 = 15.0;
pub const DROWNING_DPS: f32 = 10.0;
pub const LAVA_DPS: f32 = 30.0;
pub const WATER_LOWPASS_MUFFLE_FACTOR: f32 = 0.25;
pub const WATER_FOG_COLOR_RGB: [u8; 3] = [28, 72, 92];
pub const WATER_FOG_DENSITY: f32 = 0.045;
pub const LAVA_FOG_COLOR_RGB: [u8; 3] = [196, 62, 18];
pub const LAVA_FOG_DENSITY: f32 = 0.14;

/// Maximum underwater breath capacity in seconds scaled by Endurance.
pub fn max_breath_for_endurance(endurance: f32) -> f32 {
    let e = if endurance.is_finite() { endurance.clamp(0.0, 100.0) } else { 40.0 };
    DEFAULT_BASE_BREATH_SECS + e * 0.25
}

/// Output produced each tick by [`tick_water_environment`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WaterEnvStep {
    pub swimming: bool,
    pub drowning: bool,
    pub drowning_damage: f32,
    pub lava_damage: f32,
    pub audio_muffle_factor: f32,
    pub fog_color_rgb: Option<[u8; 3]>,
    pub fog_density: f32,
    pub breath_ratio: f32,
}

/// Runtime water/lava environment state for the active player camera/body.
#[derive(Resource, Debug, Clone, PartialEq)]
pub struct OblivionWaterEnvState {
    pub breath_remaining_secs: f32,
    pub max_breath_secs: f32,
    pub swimming: bool,
    pub eye_submerged: bool,
    pub body_submerged: bool,
    pub in_lava: bool,
    pub has_water_breathing: bool,
    pub endurance: f32,
    pub audio_muffle_factor: f32,
    pub fog_color_rgb: Option<[u8; 3]>,
    pub fog_density: f32,
    pub last_step: WaterEnvStep,
}

impl Default for OblivionWaterEnvState {
    fn default() -> Self {
        let max_breath = max_breath_for_endurance(40.0);
        Self {
            breath_remaining_secs: max_breath,
            max_breath_secs: max_breath,
            swimming: false,
            eye_submerged: false,
            body_submerged: false,
            in_lava: false,
            has_water_breathing: false,
            endurance: 40.0,
            audio_muffle_factor: 1.0,
            fog_color_rgb: None,
            fog_density: 0.0,
            last_step: WaterEnvStep {
                swimming: false,
                drowning: false,
                drowning_damage: 0.0,
                lava_damage: 0.0,
                audio_muffle_factor: 1.0,
                fog_color_rgb: None,
                fog_density: 0.0,
                breath_ratio: 1.0,
            },
        }
    }
}

/// Advances underwater breath, drowning damage, audio low-pass muffle, record-driven
/// underwater fog, and `WATR` contact damage (`contact_dps` from `WATR.damage_per_sec`
/// when `causes_damage` is set, separated from fog presentation).
#[allow(clippy::too_many_arguments)]
pub fn tick_water_environment(
    state: &mut OblivionWaterEnvState,
    dt: f32,
    eye_submerged: bool,
    body_submerged: bool,
    contact_dps: f32,
    fog_rgb: Option<[u8; 3]>,
    has_water_breathing: bool,
    endurance: f32,
) -> WaterEnvStep {
    let step_dt = if dt.is_finite() && dt > 0.0 { dt } else { 0.0 };
    let dps = if contact_dps.is_finite() && contact_dps > 0.0 { contact_dps } else { 0.0 };
    state.max_breath_secs = max_breath_for_endurance(endurance);
    state.swimming = body_submerged || eye_submerged;
    state.eye_submerged = eye_submerged;
    state.body_submerged = body_submerged;
    state.in_lava = dps > 0.0;
    state.has_water_breathing = has_water_breathing;
    state.endurance = endurance;

    let mut drowning = false;
    let mut drowning_damage = 0.0;
    if eye_submerged && !has_water_breathing {
        state.breath_remaining_secs = (state.breath_remaining_secs - step_dt).max(0.0);
        if state.breath_remaining_secs <= 0.0 {
            drowning = true;
            drowning_damage = DROWNING_DPS * step_dt;
        }
    } else {
        state.breath_remaining_secs = state.max_breath_secs;
    }

    let lava_damage = dps * step_dt;

    // Environmental fog follows submersion and the winning WATR record's colour, never
    // hardcoding lava fog solely from `causes_damage`.
    let (audio_muffle_factor, fog_color_rgb, fog_density) = if eye_submerged {
        (
            WATER_LOWPASS_MUFFLE_FACTOR,
            Some(fog_rgb.unwrap_or(WATER_FOG_COLOR_RGB)),
            WATER_FOG_DENSITY,
        )
    } else {
        (1.0, None, 0.0)
    };

    state.audio_muffle_factor = audio_muffle_factor;
    state.fog_color_rgb = fog_color_rgb;
    state.fog_density = fog_density;

    let breath_ratio = if state.max_breath_secs > 0.0 {
        (state.breath_remaining_secs / state.max_breath_secs).clamp(0.0, 1.0)
    } else {
        0.0
    };

    let out = WaterEnvStep {
        swimming: state.swimming,
        drowning,
        drowning_damage,
        lava_damage,
        audio_muffle_factor,
        fog_color_rgb,
        fog_density,
        breath_ratio,
    };
    state.last_step = out;
    out
}

// ============================================================================
// 4. Weather / Sky / Secunda Second Moon / Thunder / Interior Light Flicker
// ============================================================================

#[allow(dead_code)]
pub const SKY_CLOUDS_OBLIVION_NIF: &str = "meshes\\sky\\clouds_oblivion.nif";
#[allow(dead_code)]
pub const SKY_STARS_OBLIVION_NIF: &str = "meshes\\sky\\stars_oblivion.nif";
pub const SKY_RAIN_LIGHT_NIF: &str = "meshes\\sky\\rainlight.nif";
pub const SKY_RAIN_HEAVY_NIF: &str = "meshes\\sky\\rainheavy.nif";
pub const SKY_SNOW_NIF: &str = "meshes\\sky\\snow.nif";
#[allow(dead_code)]
pub const MASSER_FULL_TEXTURE: &str = "textures\\sky\\masser_full.dds";

const AMB_WIND_LIGHT: [&str; 1] = ["sound\\fx\\ambient\\amb_windlight_lp.wav"];
const AMB_WIND_MEDIUM: [&str; 1] = ["sound\\fx\\ambient\\amb_windmedium_lp.wav"];
const AMB_RAIN: [&str; 2] = [
    "sound\\fx\\ambient\\amb_rain_lp.wav",
    "sound\\fx\\ambient\\amb_windmedium_lp.wav",
];
const AMB_THUNDERSTORM: [&str; 2] = [
    "sound\\fx\\ambient\\amb_rainstorm_lp.wav",
    "sound\\fx\\ambient\\amb_windheavy_lp.wav",
];
const AMB_THUNDER_CLOSE: [&str; 4] = [
    "sound\\fx\\ambient\\thunder\\amb_thunder_01.wav",
    "sound\\fx\\ambient\\thunder\\amb_thunder_02.wav",
    "sound\\fx\\ambient\\thunder\\amb_thunder_03.wav",
    "sound\\fx\\ambient\\thunder\\amb_thunder_04.wav",
];
const AMB_THUNDER_DISTANT: [&str; 4] = [
    "sound\\fx\\ambient\\thunderdistant\\amb_thunderdistant_01.wav",
    "sound\\fx\\ambient\\thunderdistant\\amb_thunderdistant_02.wav",
    "sound\\fx\\ambient\\thunderdistant\\amb_thunderdistant_03.wav",
    "sound\\fx\\ambient\\thunderdistant\\amb_thunderdistant_04.wav",
];

/// Oblivion weather archetypes mapped to verified precipitation meshes and ambient audio.
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OblivionWeatherKind {
    Clear,
    Cloudy,
    Overcast,
    Fog,
    Rain,
    Thunderstorm,
    Snow,
}

/// The 8 lunar phases of Secunda (Oblivion's smaller moon), verified in `Oblivion - Textures`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SecundaPhase {
    New,
    OneWax,
    HalfWax,
    ThreeWax,
    Full,
    ThreeWan,
    HalfWan,
    OneWan,
}

impl SecundaPhase {
    /// Returns the verified lowercase BSA texture path for this Secunda lunar phase.
    #[allow(dead_code)]
    pub const fn texture_path(self) -> &'static str {
        match self {
            Self::New => "textures\\sky\\secunda_new.dds",
            Self::OneWax => "textures\\sky\\secunda_one_wax.dds",
            Self::HalfWax => "textures\\sky\\secunda_half_wax.dds",
            Self::ThreeWax => "textures\\sky\\secunda_three_wax.dds",
            Self::Full => "textures\\sky\\secunda_full.dds",
            Self::ThreeWan => "textures\\sky\\secunda_three_wan.dds",
            Self::HalfWan => "textures\\sky\\secunda_half_wan.dds",
            Self::OneWan => "textures\\sky\\secunda_one_wan.dds",
        }
    }

    /// Maps an in-game day counter onto Secunda's 8-phase lunar cycle.
    pub const fn from_day_index(day: u32) -> Self {
        match day % 8 {
            0 => Self::New,
            1 => Self::OneWax,
            2 => Self::HalfWax,
            3 => Self::ThreeWax,
            4 => Self::Full,
            5 => Self::ThreeWan,
            6 => Self::HalfWan,
            _ => Self::OneWan,
        }
    }
}

/// Returns the verified sky precipitation NIF for `kind`, or `None` when dry.
pub const fn weather_precip_mesh(kind: OblivionWeatherKind) -> Option<&'static str> {
    match kind {
        OblivionWeatherKind::Rain => Some(SKY_RAIN_LIGHT_NIF),
        OblivionWeatherKind::Thunderstorm => Some(SKY_RAIN_HEAVY_NIF),
        OblivionWeatherKind::Snow => Some(SKY_SNOW_NIF),
        OblivionWeatherKind::Clear
        | OblivionWeatherKind::Cloudy
        | OblivionWeatherKind::Overcast
        | OblivionWeatherKind::Fog => None,
    }
}

/// Returns the verified looping ambient audio stems for `kind`.
pub fn weather_ambient_sfx(kind: OblivionWeatherKind) -> &'static [&'static str] {
    match kind {
        OblivionWeatherKind::Clear | OblivionWeatherKind::Cloudy | OblivionWeatherKind::Snow => {
            &AMB_WIND_LIGHT
        }
        OblivionWeatherKind::Overcast | OblivionWeatherKind::Fog => &AMB_WIND_MEDIUM,
        OblivionWeatherKind::Rain => &AMB_RAIN,
        OblivionWeatherKind::Thunderstorm => &AMB_THUNDERSTORM,
    }
}

/// Returns a verified close or distant thunder SFX path.
pub fn thunder_sfx_path(distant: bool, variant_idx: usize) -> &'static str {
    let table = if distant { &AMB_THUNDER_DISTANT } else { &AMB_THUNDER_CLOSE };
    table[variant_idx % table.len()]
}

/// Smooth bounded flicker multiplier for interior Oblivion candles/braziers/torches.
#[allow(dead_code)]
pub fn interior_light_flicker_factor(time_secs: f32, phase: f32, speed: f32) -> f32 {
    let t = if time_secs.is_finite() { time_secs } else { 0.0 };
    let p = if phase.is_finite() { phase } else { 0.0 };
    let s = if speed.is_finite() { speed.max(0.0) } else { 1.0 };
    let raw = 0.90 + 0.10 * (t * s * 5.0 + p).sin() + 0.05 * (t * s * 11.3 + p * 1.7).cos();
    raw.clamp(0.75, 1.15)
}

/// Runtime Oblivion weather, thunder cadence, and Secunda lunar phase state.
#[derive(Resource, Debug, Clone, PartialEq)]
pub struct OblivionWeatherState {
    pub kind: OblivionWeatherKind,
    pub secunda_phase: SecundaPhase,
    pub day_index: u32,
    pub thunder_timer_secs: f32,
    pub thunder_interval_secs: f32,
    pub thunder_counter: usize,
    pub pending_thunder_sfx: Option<&'static str>,
    pub precip_mesh: Option<&'static str>,
    pub active_ambient_sfx: &'static [&'static str],
}

impl Default for OblivionWeatherState {
    fn default() -> Self {
        Self {
            kind: OblivionWeatherKind::Clear,
            secunda_phase: SecundaPhase::from_day_index(0),
            day_index: 0,
            thunder_timer_secs: 0.0,
            thunder_interval_secs: 14.0,
            thunder_counter: 0,
            pending_thunder_sfx: None,
            precip_mesh: weather_precip_mesh(OblivionWeatherKind::Clear),
            active_ambient_sfx: weather_ambient_sfx(OblivionWeatherKind::Clear),
        }
    }
}

// ============================================================================
// 5. Horse Rig & Mount Hook (NO "Rider" node in horse skeleton.nif!)
// ============================================================================

#[allow(dead_code)]
pub const HORSE_SKELETON_NIF: &str = "meshes\\creatures\\horse\\skeleton.nif";
pub const HORSE_ATTACH_BONE: &str = "Bip02 Spine1";
#[allow(dead_code)]
pub const HORSE_FALLBACK_ATTACH_BONE: &str = "Bip02 Pelvis";
#[allow(dead_code)]
pub const HORSE_MOUNT_KF: &str = "meshes\\creatures\\horse\\idleanims\\horsemount.kf";
#[allow(dead_code)]
pub const HORSE_DISMOUNT_KF: &str = "meshes\\creatures\\horse\\idleanims\\horsedismount.kf";
pub const HORSE_IDLE_KF: &str = "meshes\\creatures\\horse\\idle.kf";
pub const HORSE_FORWARD_KF: &str = "meshes\\creatures\\horse\\forward.kf";
pub const HORSE_FAST_FORWARD_KF: &str = "meshes\\creatures\\horse\\fastforward.kf";
pub const HORSE_BACKWARD_KF: &str = "meshes\\creatures\\horse\\backward.kf";
pub const HORSE_JUMP_START_KF: &str = "meshes\\creatures\\horse\\jumpstart.kf";
pub const HORSE_JUMP_LOOP_KF: &str = "meshes\\creatures\\horse\\jumploop.kf";
#[allow(dead_code)]
pub const HORSE_JUMP_LAND_KF: &str = "meshes\\creatures\\horse\\jumpland.kf";
pub const HORSE_SWIM_BACKWARD_KF: &str = "meshes\\creatures\\horse\\swimbackward.kf";
pub const HORSE_SWIM_FORWARD_KF: &str = "meshes\\creatures\\horse\\swimforward.kf";
pub const HORSE_SWIM_IDLE_KF: &str = "meshes\\creatures\\horse\\swimidle.kf";

/// Official `DLCHorseArmor.bsa` armor variants.
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OblivionHorseArmorKind {
    None,
    Elven,
    Steel,
}

/// Verified body + bridle NIF paths for an armored horse.
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HorseArmorNifs {
    pub body: &'static str,
    pub bridle: &'static str,
}

/// Returns the verified `DLCHorseArmor.bsa` NIF pair for `armor_kind`, or `None` when unarmored.
#[allow(dead_code)]
pub const fn horse_armor_nifs(armor_kind: OblivionHorseArmorKind) -> Option<HorseArmorNifs> {
    match armor_kind {
        OblivionHorseArmorKind::None => None,
        OblivionHorseArmorKind::Elven => Some(HorseArmorNifs {
            body: "meshes\\creatures\\horse\\armorelven.nif",
            bridle: "meshes\\creatures\\horse\\bridleelven.nif",
        }),
        OblivionHorseArmorKind::Steel => Some(HorseArmorNifs {
            body: "meshes\\creatures\\horse\\armorsteel.nif",
            bridle: "meshes\\creatures\\horse\\bridlesteel.nif",
        }),
    }
}

/// Selects the verified horse creature KF animation path for the current movement state.
pub fn horse_locomotion_kf(speed_ratio: f32, airborne: bool, swimming: bool) -> &'static str {
    let s = if speed_ratio.is_finite() { speed_ratio } else { 0.0 };
    if swimming {
        return if s < -0.05 {
            HORSE_SWIM_BACKWARD_KF
        } else if s > 0.05 {
            HORSE_SWIM_FORWARD_KF
        } else {
            HORSE_SWIM_IDLE_KF
        };
    }
    if airborne {
        return if s.abs() > 0.15 {
            HORSE_JUMP_LOOP_KF
        } else {
            HORSE_JUMP_START_KF
        };
    }
    if s < -0.05 {
        HORSE_BACKWARD_KF
    } else if s > 0.65 {
        HORSE_FAST_FORWARD_KF
    } else if s > 0.05 {
        HORSE_FORWARD_KF
    } else {
        HORSE_IDLE_KF
    }
}

/// Picks the real attach bone from the horse skeleton (`Bip02 Spine1`, fallback `Bip02 Pelvis`).
#[allow(dead_code)]
pub fn resolve_horse_attach_bone(available_bones: &[&str]) -> &'static str {
    if available_bones.contains(&HORSE_ATTACH_BONE) {
        HORSE_ATTACH_BONE
    } else {
        HORSE_FALLBACK_ATTACH_BONE
    }
}

/// Seated rider eye height above horse ground origin when mounted (`B58`).
pub const HORSE_RIDER_SEATED_EYE_HEIGHT: f32 = 148.0;

/// Mounted steering turn speed in radians per second when steering with Left/Right (`A`/`D`).
pub const HORSE_TURN_RATE_RAD_PER_SEC: f32 = 2.2;

/// Vertical lift applied before horizontal capsule obstacle sweeps while mounted so flat
/// ground and gentle slopes never trigger immediate `fraction == 0.0` floor contact locks
/// [design: 24u clears step edges while staying well below low doorway lintels].
pub const HORSE_STEP_CLEARANCE: f32 = 24.0;

/// Minimum upward-facing surface normal Z (`cos(~49.5 deg)`) accepted as walkable ground for
/// mounted horse travel and dismount placement [design]. Downward ceilings (`normal.z < 0`)
/// and steep cliffs (`normal.z < 0.65`) are strictly rejected.
pub const HORSE_WALKABLE_NORMAL_Z: f32 = 0.65;

/// Horizontal obstacle sweep capsule radius (game units) while mounted [design].
pub const HORSE_SWEEP_RADIUS: f32 = 26.0;

/// Horizontal obstacle sweep capsule height (game units, starting at `pos[2] + HORSE_STEP_CLEARANCE`)
/// [design].
pub const HORSE_SWEEP_HEIGHT: f32 = 72.0;

/// Downward ground probe origin height and cast length (game units) while mounted [design].
pub const HORSE_GROUND_PROBE_UP: f32 = 48.0;
pub const HORSE_GROUND_PROBE_DIST: f32 = 128.0;

/// Allowed per-step elevation change (game units) for grounded horse locomotion [design].
pub const HORSE_MAX_STEP_DOWN: f32 = 64.0;
pub const HORSE_MAX_STEP_UP: f32 = 40.0;

/// Candidate lateral and longitudinal dismount offsets (game units) tested in order
/// (left flank, right flank, rear, front) so dismounting clears the horse's collision capsule
/// [design: horse capsule radius ~26u + standing player radius 16u + clearance margin].
pub const HORSE_DISMOUNT_LEFT_OFFSET: f32 = 54.0;
pub const HORSE_DISMOUNT_REAR_OFFSET: f32 = 72.0;
pub const HORSE_DISMOUNT_FRONT_OFFSET: f32 = 72.0;

/// Allowed vertical delta (game units) between the horse's ground Z and a validated dismount floor
/// [design].
pub const HORSE_DISMOUNT_MAX_STEP_DOWN: f32 = 48.0;
pub const HORSE_DISMOUNT_MAX_STEP_UP: f32 = 40.0;

/// Standing player capsule dimensions (game units) used for dismount clearance verification
/// [design: matches `nvf_play` player character capsule].
pub const HORSE_DISMOUNT_PLAYER_RADIUS: f32 = 16.0;
pub const HORSE_DISMOUNT_PLAYER_HEIGHT: f32 = 128.0;

/// Observed unarmed `idle.kf` track priority across all 73 male skeleton tracks
/// [observed: 2026-12-22, GOG GOTY Deluxe 1.2.0416 Oblivion - Meshes.bsa `idle.kf`].
pub const OBLIVION_UNARMED_IDLE_PRIORITY: i32 = 20;

/// Lifted upper-body track priority for Oblivion weapon stance idle (`EquipClip::Aim`) tracks
/// originally authored at priority 20 [design: +1 over `idle.kf` (20), strictly below observed
/// `onehandattackleft.kf` lower-body (25), `onehandblockidle.kf` lower-body (26),
/// `onehandblockhit.kf` lower-body (27), `sneakidle.kf` lower-body (28), locomotion (30),
/// `blockidle.kf` upper-body (46..66), attack/recoil upper-body (55), and stagger (70..90)].
pub const OBLIVION_STANCE_UPPER_PRIORITY: i32 = 21;

/// Marker component attached to the dedicated `Transform::IDENTITY` Oblivion NPC weapon mount
/// holder entity so every teardown path (broken weapon, outfit replacement, unequip, creature
/// rearming) despawns holders deterministically with zero leaked entities [design].
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
pub struct OblivionWeaponMount {
    pub reference: u32,
}

/// Maps generic sheathe node aliases (`WeaponHip` / `WeaponBack`) to Oblivion's actual
/// `characters\_male\skeleton.nif` mount bone names (`SideWeapon` / `BackWeapon`)
/// [observed: 2026-12-22, GOG GOTY Deluxe 1.2.0416 Oblivion - Meshes.bsa `skeleton.nif`].
#[inline]
pub fn oblivion_sheathe_bone_alias(node_name: &str) -> Option<&'static str> {
    if node_name.eq_ignore_ascii_case("WeaponHip") {
        Some("SideWeapon")
    } else if node_name.eq_ignore_ascii_case("WeaponBack") {
        Some("BackWeapon")
    } else {
        None
    }
}

/// Returns `true` for Oblivion skeleton upper-body, arm, hand, and weapon mount bones whose
/// priority-20 tracks in weapon stance idles (`onehandidle.kf`, `twohandidle.kf`, `bowidle.kf`,
/// `handtohandidle.kf`, `sneak*idle.kf`) conflict with unarmed `idle.kf` (also priority 20),
/// while excluding pelvis/root/leg bones (`Bip01`, `Bip01 NonAccum`, `Bip01 Pelvis`, thighs,
/// calves, feet, toes) so crouch/locomotion/combat lower-body precedence is preserved
/// [observed: 2026-12-22, GOG GOTY Deluxe 1.2.0416 Oblivion - Meshes.bsa].
pub fn is_oblivion_stance_upper_body_bone(bone_name: &str) -> bool {
    stance_bone(bone_name, true)
}

/// Only the arm chains and equipment sockets belong to a standing grip.
pub fn is_oblivion_grip_bone(bone_name: &str) -> bool {
    stance_bone(bone_name, false)
}

fn stance_bone(bone_name: &str, include_torso: bool) -> bool {
    if bone_name.eq_ignore_ascii_case("Weapon")
        || bone_name.eq_ignore_ascii_case("SideWeapon")
        || bone_name.eq_ignore_ascii_case("BackWeapon")
        || bone_name.eq_ignore_ascii_case("Quiver")
        || bone_name.eq_ignore_ascii_case("Shield")
        || bone_name.eq_ignore_ascii_case("Torch")
    {
        return true;
    }
    let Some(rest) = bone_name.strip_prefix("Bip01 ").or_else(|| {
        bone_name
            .get(..6)
            .filter(|p| p.eq_ignore_ascii_case("Bip01 "))
            .map(|_| &bone_name[6..])
    }) else {
        return false;
    };
    let lower = rest.to_ascii_lowercase();
    (include_torso && (lower.starts_with("spine") || lower.starts_with("neck") || lower.starts_with("head")))
        || lower.starts_with("l clavicle")
        || lower.starts_with("r clavicle")
        || lower.starts_with("l upperarm")
        || lower.starts_with("r upperarm")
        || lower.starts_with("l forearm")
        || lower.starts_with("r forearm")
        || lower.starts_with("l hand")
        || lower.starts_with("r hand")
        || lower.starts_with("l finger")
        || lower.starts_with("r finger")
        || lower.starts_with("l weapon")
        || lower.starts_with("r weapon")
}

/// Adjusts an Oblivion stance clip track priority safely: ONLY weapon stance idle clips
/// (`is_aim_idle_clip == true`) on upper-body/weapon bones authored at priority `20` are lifted
/// to `21`, leaving `Equip`/`Unequip`, lower-body/crouch tracks (`28`), locomotion (`30`),
/// attacks (`25`/`55`), blocks (`26`/`46..66`), block hits (`27`/`75`), recoil (`25`/`55`),
/// and stagger (`70`/`90`) strictly untouched [observed + design].
#[inline]
pub fn adjust_oblivion_stance_track_priority(
    is_aim_idle_clip: bool,
    bone_name: &str,
    authored_priority: i32,
) -> i32 {
    if is_aim_idle_clip
        && authored_priority == OBLIVION_UNARMED_IDLE_PRIORITY
        && is_oblivion_stance_upper_body_bone(bone_name)
    {
        OBLIVION_STANCE_UPPER_PRIORITY
    } else {
        authored_priority
    }
}

/// Authored `ActorParent` node offset (`[x, y, z]` in game units, child of `Bip02 Spine2`)
/// from `meshes\creatures\horse\skeleton.nif`
/// [observed: 2026-12-22, GOG GOTY Deluxe 1.2.0416 Oblivion - Meshes.bsa `horse\skeleton.nif`].
///
/// In 2006 Oblivion, the mounted player's actor world position (`Player::feet`) stays at
/// `horse_origin` (`delta = 0`), while the 3rd-person rider rig is mounted at `ActorParent`
/// (`z = +55.06u`) so `meshes\creatures\horse\*.kf`'s `Bip01 NonAccum` (`z = +71.51u`)
/// seats the rider's pelvis at `z = 126.57u` squarely on top of the saddle (`Bip02 Spine1`
/// spine centerline at `99.68u`), with legs straddling the flanks instead of clipping under
/// the horse's belly.
pub const HORSE_ACTOR_PARENT_OFFSET: [f32; 3] = [0.39, -0.01, 55.06];

/// Rotated `ActorParent` offset in game space (`+Z` up, heading clockwise from `+Y`) used
/// for both the 3P mounted rider root and the 1P mounted arms/camera rig so 1P eye height
/// (`~176u`) sits cleanly above the horse's neck/head (`Bip02 Head` at `139.59u`) and matches
/// the seated 3P rider's `Bip01 Head` (`171.60u`).
#[inline]
pub fn horse_actor_parent_world_offset(heading: f32) -> [f32; 3] {
    let v = Quat::from_rotation_z(-heading) * Vec3::from_array(HORSE_ACTOR_PARENT_OFFSET);
    v.to_array()
}

/// Computes the player root (`Player::feet`) world position when mounted on a horse
/// [observed: 2026-12-22, GOG GOTY Deluxe 1.2.0416 `creatures\horse\*.kf`].
#[inline]
pub const fn horse_rider_mount_position(horse_origin: [f32; 3]) -> [f32; 3] {
    horse_origin
}

/// Generic horse creature statistics decoded from the winning TES4 `CREA` record with zero
/// FormID identity special-cases [documented: `schemas/oblivion/gameplay.json` `CREA.DATA`,
/// `schemas/oblivion/common.json` `Tes4Acbs`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DecodedHorseRecordStats {
    pub base_health: f32,
    pub speed_mult: f32,
    pub is_essential: bool,
}

impl Default for DecodedHorseRecordStats {
    fn default() -> Self {
        Self {
            base_health: 300.0,
            speed_mult: 1.5,
            is_essential: false,
        }
    }
}

/// Maps a TES4 `CREA.DATA` Speed attribute (`0..=255`) to a clamped mounted movement speed
/// multiplier (`1.0..=3.0`) [design: maps observed `Oblivion.esm` horse speeds `23..=33`
/// proportionally to `1.28..=1.83`].
#[inline]
pub fn horse_speed_mult_from_attribute(speed_attr: u8) -> f32 {
    if speed_attr == 0 {
        return 1.5;
    }
    (f32::from(speed_attr) / 18.0).clamp(1.0, 3.0)
}

/// Decodes winning `CREA` record health (`DATA[6..8]`), speed attribute (`DATA[16]`), and
/// `Essential` flag (`ACBS[0..4] & 0x0002`) from `lo` with zero hardcoded FormID branches
/// [documented: `schemas/oblivion/gameplay.json` `CREA.DATA`, `schemas/oblivion/common.json`
/// `Tes4Acbs`].
pub fn decode_horse_creature_stats(
    lo: &fnv_esm::LoadOrder,
    base_form_id: FormId,
) -> DecodedHorseRecordStats {
    let mut stats = DecodedHorseRecordStats::default();
    let Some((_, rec)) = lo.winner(base_form_id.0) else {
        return stats;
    };
    if &rec.header.sig != b"CREA" {
        return stats;
    }
    let _ = rec.visit_subrecords(|sig, data| {
        if sig == b"ACBS" && data.len() >= 4 {
            let flags = u32::from_le_bytes([data[0], data[1], data[2], data[3]]);
            // [documented: schemas/oblivion/common.json Tes4Acbs flags bit 1 = Essential]
            stats.is_essential = (flags & 0x0002) != 0;
        } else if sig == b"DATA" && data.len() >= 17 {
            // [documented: schemas/oblivion/gameplay.json CREA.DATA bytes 6..8 = health (u16),
            // byte 16 = Tes4Attributes8.speed (u8)]
            let hp = u16::from_le_bytes([data[6], data[7]]);
            if hp > 0 {
                stats.base_health = f32::from(hp);
            }
            stats.speed_mult = horse_speed_mult_from_attribute(data[16]);
        }
    });
    stats
}

/// Resolves generic player ownership for a placed horse (`ACRE` or `REFR`) reference from
/// winning `XOWN`, live script ownership (`owned_horses`), or live reference owner
/// (`extra.owner`), honoring deleted-record (`0x0020`) flags and plugin FormID remapping
/// with zero FormID identity special-cases.
pub fn is_horse_player_owned(
    lo: Option<&fnv_esm::LoadOrder>,
    horse_ref: FormId,
    in_owned_horses: bool,
    live_extra_owner: Option<FormId>,
) -> bool {
    let winner = lo.and_then(|order| order.winner(horse_ref.0));
    if let Some((_, rec)) = winner {
        if (rec.header.flags & fnv_esm::raw::record_flags::DELETED) != 0 {
            return false;
        }
    }
    if let Some(owner) = live_extra_owner {
        return owner == FormId::PLAYER_REF || owner == FormId::PLAYER_BASE;
    }
    if in_owned_horses {
        return true;
    }
    let (Some(lo), Some((plugin, rec))) = (lo, winner) else {
        return false;
    };
    if !matches!(&rec.header.sig, b"ACRE" | b"REFR") {
        return false;
    }
    let Some(pi) = lo.plugins.iter().position(|p| std::ptr::eq(p, plugin)) else {
        return false;
    };
    let mut raw_owner: Option<u32> = None;
    let _ = rec.visit_subrecords(|sig, data| {
        if sig == b"XOWN" && data.len() >= 4 {
            raw_owner = Some(u32::from_le_bytes([data[0], data[1], data[2], data[3]]));
        }
    });
    raw_owner
        .and_then(|raw| lo.to_global(pi, raw))
        .map(FormId)
        .is_some_and(|owner| owner == FormId::PLAYER_REF || owner == FormId::PLAYER_BASE)
}

/// Effective mounting access classification for a horse reference.
/// Distinguishes public/unowned, player-owned, faction-authorized (legal without permanent
/// acquisition), foreign-owned (theft), and deleted references.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HorseMountAccess {
    Public,
    PlayerOwned,
    FactionAuthorized(FormId),
    ForeignOwned(FormId),
    Deleted,
}

impl HorseMountAccess {
    /// Returns `true` when mounting does not constitute theft.
    #[inline]
    pub const fn is_authorized(self) -> bool {
        matches!(self, Self::Public | Self::PlayerOwned | Self::FactionAuthorized(_))
    }
}

/// Resolves effective horse mount access using the engine's canonical `Game::ownership_in`
/// and `Game::counts_as_owner` checks (handling `ACRE`/`REFR` `XOWN`, cell inheritance,
/// `XRNK` faction rank, and live `extra.owner` overrides over `owned_horses`).
pub fn resolve_horse_mount_access(
    game: &fnv_game::Game<'_>,
    world: &fnv_sim::world::World<'_>,
    lo: Option<&fnv_esm::LoadOrder>,
    horse_ref: FormId,
) -> HorseMountAccess {
    if lo
        .and_then(|order| order.winner(horse_ref.0))
        .is_some_and(|(_, rec)| (rec.header.flags & fnv_esm::raw::record_flags::DELETED) != 0)
    {
        return HorseMountAccess::Deleted;
    }
    match nvf_play::activate::resolve_oblivion_horse_access(game, world, horse_ref) {
        nvf_play::activate::HorseAccess::Public => HorseMountAccess::Public,
        nvf_play::activate::HorseAccess::PlayerOwned => HorseMountAccess::PlayerOwned,
        nvf_play::activate::HorseAccess::FactionAuthorized(f) => {
            HorseMountAccess::FactionAuthorized(f)
        }
        nvf_play::activate::HorseAccess::ForeignOwned(o) => HorseMountAccess::ForeignOwned(o),
    }
}

/// Revalidates that a horse reference is still alive, enabled, undeleted, and a horse base
/// immediately before mutating mount state or crime bounty.
pub fn is_horse_mount_still_available(
    game: &fnv_game::Game<'_>,
    world: &fnv_sim::world::World<'_>,
    lo: Option<&fnv_esm::LoadOrder>,
    horse_ref: FormId,
    is_horse_base: bool,
) -> bool {
    if !is_horse_base || game.is_dead(horse_ref) {
        return false;
    }
    if !world.present_or(horse_ref, true) {
        return false;
    }
    if lo
        .and_then(|order| order.winner(horse_ref.0))
        .is_some_and(|(_, rec)| (rec.header.flags & fnv_esm::raw::record_flags::DELETED) != 0)
    {
        return false;
    }
    true
}

/// Reports horse theft only when `access` is [`HorseMountAccess::ForeignOwned`], at least
/// one live witness sees the player (`Game::crime_witnesses`), and theft from this exact
/// `(horse_ref, owner)` pair has not already been reported. Reads `iCrimeGoldStealHorse`
/// through `World::setting_value` (honoring live `SetNumericGameSetting` / `setgs` overrides
/// before loaded record values), falling back to `steal_horse_bounty()` when absent.
/// Unobserved attempts are never recorded. Returns the bounty added to
/// `game.oblivion_scripts.crime_gold`.
pub fn report_horse_theft_if_witnessed(
    game: &mut fnv_game::Game<'_>,
    horse_ref: FormId,
    access: HorseMountAccess,
    reported_thefts: &mut BTreeSet<(FormId, FormId)>,
) -> i32 {
    let HorseMountAccess::ForeignOwned(owner) = access else {
        return 0;
    };
    if reported_thefts.contains(&(horse_ref, owner)) {
        return 0;
    }
    let witnesses: Vec<FormId> = game
        .crime_witnesses()
        .into_iter()
        .filter(|&w| !game.is_dead(w) && !game.extra.get(&w).is_some_and(|e| e.ignore_crime))
        .collect();
    if witnesses.is_empty() {
        return 0;
    }
    let bounty = match game.world.setting_value("icrimegoldstealhorse") {
        Some(fnv_sim::settings::Setting::Int(v)) => (*v).max(0),
        Some(fnv_sim::settings::Setting::Float(v)) if v.is_finite() => (*v as i32).max(0),
        _ => fnv_game::oblivion_living_world::steal_horse_bounty().max(0),
    };
    let owner_faction = game
        .data
        .sig(owner)
        .is_some_and(|s| &s == b"FACT")
        .then_some(owner);
    reported_thefts.insert((horse_ref, owner));
    // Always route through the single canonical crime + faction + OnAlarm path using
    // the loaded horse bounty setting (`B139`).
    let _ = fnv_game::oblivion_systems::report_crime_with_alarm_value(
        game,
        fnv_game::oblivion_systems::CrimeKind::HorseTheft,
        FormId::PLAYER_REF,
        bounty,
        owner_faction,
        &witnesses,
    );
    crate::oblivion_telemetry::record_confirmed_witnessed_crime(
        "HorseTheft",
        Some(horse_ref),
        &witnesses,
    );
    bounty
}

/// Executes horse mounting, live witness checking, and theft bounty reporting against the
/// played `sim.world` via [`nvf_play::script::with_world`], returning `(mounted_ok, bounty)`.
pub fn try_mount_horse_and_report_theft(
    rt: &mut nvf_play::script::Runtime,
    sim: Option<&mut nvf_play::sim::SimState>,
    horse_ref: FormId,
    access: HorseMountAccess,
    hs: &mut HorseState,
    reported_thefts: &mut BTreeSet<(FormId, FormId)>,
) -> (bool, i32) {
    let mut run = |rt: &mut nvf_play::script::Runtime| {
        let ok = fnv_game::oblivion_living_world::try_mount_horse(&mut rt.game, hs);
        let added = if ok {
            report_horse_theft_if_witnessed(&mut rt.game, horse_ref, access, reported_thefts)
        } else {
            0
        };
        (ok, added)
    };
    match sim {
        Some(s) => nvf_play::script::with_world(rt, s, run),
        None => run(rt),
    }
}

/// Returns `true` when activating an unconscious essential mount should open that specific
/// horse reference's own simulation inventory (`sim.world`), strictly isolated per reference
/// (never copying any shared/global item map onto unrelated essential mounts).
#[inline]
pub const fn should_open_unconscious_horse_inventory(is_essential: bool, unconscious: bool) -> bool {
    is_essential && unconscious
}

/// Fail-closed standing occupancy gate for horse dismount: returns `false` whenever the
/// player collider is unavailable (e.g. during initialization/transitions) or when occupancy
/// validation at `(feet, radius, height)` reports an obstruction (walls, low ceilings, props,
/// or other actors).
#[inline]
pub fn validate_dismount_standing_occupancy(
    has_player_collider: bool,
    feet: [f32; 3],
    radius: f32,
    height: f32,
    mut check_occupancy: impl FnMut([f32; 3], f32, f32) -> bool,
) -> bool {
    if !has_player_collider
        || !feet.iter().all(|v| v.is_finite())
        || !radius.is_finite()
        || radius <= 0.0
        || !height.is_finite()
        || height <= 0.0
    {
        return false;
    }
    check_occupancy(feet, radius, height)
}

/// Computes the ordered dismount candidate `(x, y)` coordinates around a horse:
/// left flank, right flank, behind horse, in front of horse [design].
pub fn horse_dismount_candidates(horse_origin: [f32; 3], heading: f32) -> [[f32; 2]; 4] {
    let (sin, cos) = heading.sin_cos();
    // Compass heading is clockwise from +Y:
    // forward = (+sin, +cos), right = (+cos, -sin), left = (-cos, +sin).
    [
        [horse_origin[0] - cos * HORSE_DISMOUNT_LEFT_OFFSET, horse_origin[1] + sin * HORSE_DISMOUNT_LEFT_OFFSET],
        [horse_origin[0] + cos * HORSE_DISMOUNT_LEFT_OFFSET, horse_origin[1] - sin * HORSE_DISMOUNT_LEFT_OFFSET],
        [horse_origin[0] - sin * HORSE_DISMOUNT_REAR_OFFSET, horse_origin[1] - cos * HORSE_DISMOUNT_REAR_OFFSET],
        [horse_origin[0] + sin * HORSE_DISMOUNT_FRONT_OFFSET, horse_origin[1] + cos * HORSE_DISMOUNT_FRONT_OFFSET],
    ]
}

/// Validates and selects a safe standing dismount position around the horse.
///
/// Tests ordered candidates (left flank, right flank, rear, front). Every candidate must pass:
/// 1. Horizontal path clearance from the horse's origin (`horizontal_clear`),
/// 2. Upward-facing walkable supporting floor (`normal.z >= HORSE_WALKABLE_NORMAL_Z`) within
///    `[-HORSE_DISMOUNT_MAX_STEP_DOWN, +HORSE_DISMOUNT_MAX_STEP_UP]` (`floor_probe`),
/// 3. Unobstructed full standing player capsule occupancy at the resolved floor (`standing_clear`).
///
/// Returns `None` if no candidate is safe — callers MUST preserve the mounted state rather than
/// teleporting into a wall or dropping over a void/cliff [design].
pub fn resolve_safe_horse_dismount_position(
    horse_origin: [f32; 3],
    heading: f32,
    mut horizontal_clear: impl FnMut([f32; 3], [f32; 3], f32, f32) -> bool,
    mut floor_probe: impl FnMut([f32; 3]) -> Option<(f32, [f32; 3])>,
    mut standing_clear: impl FnMut([f32; 3], f32, f32) -> bool,
) -> Option<[f32; 3]> {
    let sweep_z = horse_origin[2] + HORSE_STEP_CLEARANCE;
    let sweep_height = (HORSE_DISMOUNT_PLAYER_HEIGHT - HORSE_STEP_CLEARANCE).max(32.0);
    let try_candidate = |cx: f32,
                         cy: f32,
                         require_sweep: bool,
                         max_down: f32,
                         max_up: f32,
                         horizontal_clear: &mut dyn FnMut([f32; 3], [f32; 3], f32, f32) -> bool,
                         floor_probe: &mut dyn FnMut([f32; 3]) -> Option<(f32, [f32; 3])>,
                         standing_clear: &mut dyn FnMut([f32; 3], f32, f32) -> bool|
     -> Option<[f32; 3]> {
        if require_sweep
            && !horizontal_clear(
                [horse_origin[0], horse_origin[1], sweep_z],
                [cx, cy, sweep_z],
                HORSE_DISMOUNT_PLAYER_RADIUS,
                sweep_height,
            )
        {
            return None;
        }
        let (floor_z, floor_normal) =
            floor_probe([cx, cy, horse_origin[2] + HORSE_GROUND_PROBE_UP])?;
        if !floor_z.is_finite()
            || !floor_normal[2].is_finite()
            || floor_normal[2] < HORSE_WALKABLE_NORMAL_Z
        {
            return None;
        }
        let dz = floor_z - horse_origin[2];
        if !(-max_down..=max_up).contains(&dz) {
            return None;
        }
        let candidate = [cx, cy, floor_z];
        standing_clear(candidate, HORSE_DISMOUNT_PLAYER_RADIUS, HORSE_DISMOUNT_PLAYER_HEIGHT)
            .then_some(candidate)
    };

    // Tier 1: standard 8-direction ring (cardinal + diagonal at 54u/72u).
    let exits = horse_dismount_candidates(horse_origin, heading);
    let diagonal = horse_dismount_candidates(horse_origin, heading + std::f32::consts::FRAC_PI_4);
    for [cx, cy] in exits.into_iter().chain(diagonal) {
        if let Some(pos) = try_candidate(
            cx,
            cy,
            true,
            HORSE_DISMOUNT_MAX_STEP_DOWN,
            HORSE_DISMOUNT_MAX_STEP_UP,
            &mut horizontal_clear,
            &mut floor_probe,
            &mut standing_clear,
        ) {
            return Some(pos);
        }
    }

    // Tier 2: tighter 16-direction ring (36u, 24u) with relaxed ±48u floor probe.
    for radius in [36.0f32, 24.0f32] {
        for step in 0..16 {
            let angle = heading - std::f32::consts::FRAC_PI_2
                + (step as f32) * (std::f32::consts::TAU / 16.0);
            let (s, c) = angle.sin_cos();
            let cx = horse_origin[0] + s * radius;
            let cy = horse_origin[1] + c * radius;
            if let Some(pos) = try_candidate(
                cx,
                cy,
                true,
                48.0,
                48.0,
                &mut horizontal_clear,
                &mut floor_probe,
                &mut standing_clear,
            ) {
                return Some(pos);
            }
        }
    }

    // Tier 3: safe horse-ground fallback so tight wedges never soft-lock the rider mounted
    // while still validating wall clearance, walkable floor support, and standing occupancy.
    let (s, c) = heading.sin_cos();
    let fallback_offsets = [
        [0.0, 0.0],
        [-c * 12.0, s * 12.0],
        [c * 12.0, -s * 12.0],
        [-s * 12.0, -c * 12.0],
        [s * 12.0, c * 12.0],
    ];
    for [ox, oy] in fallback_offsets {
        if let Some(pos) = try_candidate(
            horse_origin[0] + ox,
            horse_origin[1] + oy,
            true,
            48.0,
            48.0,
            &mut horizontal_clear,
            &mut floor_probe,
            &mut standing_clear,
        ) {
            return Some(pos);
        }
    }
    None
}

/// Steps mounted horse movement for one frame using a ground-clearance-lifted horizontal
/// obstacle sweep (`+HORSE_STEP_CLEARANCE` Z) and a downward walkable-floor probe.
///
/// Enforces strictly positive walkable surface normals (`normal.z >= HORSE_WALKABLE_NORMAL_Z`):
/// downward ceilings (`normal.z < 0`), steep slopes (`normal.z < 0.65`), vertical walls, thin
/// obstacles, and unsupported cliffs/voids (missing or out-of-range floor support) are cleanly
/// blocked instead of clipping or air-walking. Returns
/// `(next_pos, next_heading, forward_speed_units, effective_ratio)`.
#[allow(clippy::too_many_arguments)]
pub fn step_oblivion_horse_motion(
    pos: [f32; 3],
    heading: f32,
    forward_input: f32,
    right_input: f32,
    walk: bool,
    speed_mult: f32,
    dt: f32,
    mut sweep: impl FnMut([f32; 3], [f32; 3], f32, f32) -> Option<(f32, [f32; 3])>,
    mut ground_probe: impl FnMut([f32; 3]) -> Option<(f32, [f32; 3])>,
) -> ([f32; 3], f32, f32, f32) {
    let fwd = if forward_input.is_finite() { forward_input.clamp(-1.0, 1.0) } else { 0.0 };
    let right = if right_input.is_finite() { right_input.clamp(-1.0, 1.0) } else { 0.0 };
    let dt = if dt.is_finite() && dt > 0.0 { dt } else { 0.0 };
    let next_heading = heading + right * HORSE_TURN_RATE_RAD_PER_SEC * dt;
    let run_scale = if walk { 0.45 } else { 1.0 };
    let effective_ratio = fwd * run_scale;
    let speed_units = 260.0 * speed_mult.max(0.1) * effective_ratio;
    if speed_units.abs() <= 0.1 || dt <= 0.0 {
        return (pos, next_heading, 0.0, effective_ratio);
    }
    let desired_xy = [
        pos[0] + next_heading.sin() * speed_units * dt,
        pos[1] + next_heading.cos() * speed_units * dt,
    ];
    let sweep_from = [pos[0], pos[1], pos[2] + HORSE_STEP_CLEARANCE];
    let sweep_to = [desired_xy[0], desired_xy[1], pos[2] + HORSE_STEP_CLEARANCE];
    // At an existing overlap a shape cast can report zero in every
    // direction. Only release motion away from the contact, with a
    // reverse sweep from a clear capsule on the same side. The probe
    // never changes the length of the actual input step.
    let mut blocked = |from: [f32; 3], to: [f32; 3]| {
        let (fraction, normal) = sweep(from, to, HORSE_SWEEP_RADIUS, HORSE_SWEEP_HEIGHT)?;
        let n = Vec3::from(normal);
        if !n.is_finite() || !fraction.is_finite() {
            return Some((0., Vec3::ZERO));
        }
        if n.z >= HORSE_WALKABLE_NORMAL_Z {
            return None;
        }
        let delta = Vec3::from(to) - Vec3::from(from);
        let dir = delta.normalize_or_zero();
        if fraction <= f32::EPSILON && n.dot(dir) > 0.1 && n.z > -HORSE_WALKABLE_NORMAL_Z {
            let probe_len = delta.length().max(HORSE_SWEEP_RADIUS);
            let end = Vec3::from(from) + dir * probe_len;
            let reverse = sweep(end.into(), from, HORSE_SWEEP_RADIUS, HORSE_SWEEP_HEIGHT);
            if reverse.is_none_or(|(f, back)| {
                let back = Vec3::from(back);
                // The reverse cast must cover the entire gap beyond the
                // starting footprint even during a long sprint step.
                f > 0.05 && f * probe_len + HORSE_SWEEP_RADIUS >= probe_len
                    && back.dot(n) > 0.5 && back.dot(dir) > 0.1
            }) {
                return None;
            }
        }
        Some((fraction, n))
    };
    let mut next_xy = desired_xy;
    let mut needs_step = false;
    if let Some((fraction, normal)) = blocked(sweep_from, sweep_to) {
        let start = Vec3::from(sweep_from);
        let step = Vec3::from(sweep_to) - start;
        let fraction = (fraction - 0.05).clamp(0., 1.);
        let contact = start + step * fraction;
        let wall = normal.truncate().normalize_or_zero();
        let rest = step.truncate() * (1. - fraction);
        let slide = rest - wall * rest.dot(wall);
        let end = contact + slide.extend(0.);
        if wall != Vec2::ZERO && normal.z.abs() < HORSE_WALKABLE_NORMAL_Z
            && slide.length() > 0.01 && blocked(contact.into(), end.into()).is_none()
        {
            next_xy = [end.x, end.y];
        } else if fraction > 0. {
            next_xy = [contact.x, contact.y];
        } else if wall != Vec2::ZERO && normal.z >= 0. {
            // A low riser can block the level cast. Only a higher support
            // at the actual endpoint and clear lift + raised casts admit it.
            needs_step = true;
        } else {
            return (pos, next_heading, 0., 0.);
        }
    }
    // Require valid upward-facing walkable floor support within step bounds before committing
    // horizontal travel — never air-walk over cliffs/voids or climb sheer ledges.
    let Some((floor_z, floor_normal)) =
        ground_probe([next_xy[0], next_xy[1], pos[2] + HORSE_GROUND_PROBE_UP])
    else {
        return (pos, next_heading, 0.0, 0.0);
    };
    if !floor_z.is_finite()
        || !floor_normal[2].is_finite()
        || floor_normal[2] < HORSE_WALKABLE_NORMAL_Z
    {
        return (pos, next_heading, 0.0, 0.0);
    }
    let dz = floor_z - pos[2];
    if (needs_step && dz <= 1.) || !(-HORSE_MAX_STEP_DOWN..=HORSE_MAX_STEP_UP).contains(&dz) {
        return (pos, next_heading, 0.0, 0.0);
    }
    // If stepping upward onto a higher surface, verify the raised swept volume clears low ceilings.
    if dz > 1.0 {
        let raised_from = [pos[0], pos[1], floor_z + HORSE_STEP_CLEARANCE];
        let raised_to = [next_xy[0], next_xy[1], floor_z + HORSE_STEP_CLEARANCE];
        if (needs_step && blocked(sweep_from, raised_from).is_some()) || blocked(raised_from, raised_to).is_some() {
            return (pos, next_heading, 0.0, 0.0);
        }
    }
    ([next_xy[0], next_xy[1], floor_z], next_heading, speed_units, effective_ratio)
}

/// Authoritative inputs for per-frame Oblivion horse mount lifecycle reconciliation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OblivionMountLifecycleInput {
    pub is_oblivion: bool,
    /// `true` strictly in `PlayState::Playing` when not paused, loading, in dialogue/menu, or
    /// behind a modal overlay.
    pub in_active_gameplay: bool,
    pub player_dead: bool,
    /// Raw canonical script riding flag (`oblivion_scripts.riding_horse` or
    /// `other.drivables.horses.mounted.is_some()`), read independently of `player_dead` so
    /// death always clears canonical script mount state before revival.
    pub raw_script_riding: bool,
    /// Alive/usable mounted horse reference (`mounted_oblivion_horse_id`).
    pub script_horse_ref: Option<u32>,
    /// Mirror mount flag from `OblivionHorseMountState`.
    pub resource_mounted: bool,
    pub resource_horse_ref: Option<u32>,
    /// Whether the target horse's live `ActorRig` entity exists.
    pub live_rig_present: bool,
    /// Whether the target horse reference/rig is verified to belong to the active destination
    /// cell/space (preventing stale still-live rigs from a previous cell from resuming mount).
    pub rig_in_destination_cell: bool,
    pub horse_dead: bool,
    /// Active cell/worldspace identifier compared against the cell where the horse was last
    /// driven so cell/fast-travel transitions clear stale cached poses.
    pub current_cell_id: Option<u32>,
    pub last_mounted_cell_id: Option<u32>,
}

/// Lifecycle decision produced by [`evaluate_oblivion_mount_lifecycle`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OblivionMountLifecycleAction {
    /// Non-Oblivion or paused/menu/loading/modal: do not move mount or drop mount state.
    Inactive,
    /// Not mounted in either script state or mount resource; nothing to drive.
    Unmounted,
    /// Mount state is invalid (player dead, horse dead, rig missing/unloaded or outside the
    /// destination cell during active gameplay, or script/resource desync after external
    /// dismount): clear mount state and restore on-foot player control immediately before
    /// `PlaySet::Physics`.
    ClearAndRestoreOnFoot {
        clear_script_mount: bool,
        restore_standing_eye: bool,
    },
    /// Valid live mount in the destination cell during active gameplay: drive horse movement
    /// and sync rider pose.
    DriveMount {
        horse_ref: u32,
        reset_cached_pose: bool,
    },
}

/// Unified authoritative lifecycle evaluator shared between `sync_oblivion_horse_mount`
/// (before `PlaySet::Physics`) and `player::step` (during `PlaySet::Physics`).
pub fn evaluate_oblivion_mount_lifecycle(
    input: OblivionMountLifecycleInput,
) -> OblivionMountLifecycleAction {
    if !input.is_oblivion || !input.in_active_gameplay {
        return OblivionMountLifecycleAction::Inactive;
    }
    let any_mounted =
        input.raw_script_riding || input.script_horse_ref.is_some() || input.resource_mounted;
    if !any_mounted {
        return OblivionMountLifecycleAction::Unmounted;
    }
    if input.player_dead {
        return OblivionMountLifecycleAction::ClearAndRestoreOnFoot {
            clear_script_mount: input.raw_script_riding || input.script_horse_ref.is_some(),
            restore_standing_eye: true,
        };
    }
    // Authoritative script state says not riding (e.g. external script dismount) while resource
    // still thought it was mounted: reconcile to on-foot cleanly.
    let Some(horse_ref) = input.script_horse_ref else {
        return OblivionMountLifecycleAction::ClearAndRestoreOnFoot {
            clear_script_mount: input.raw_script_riding,
            restore_standing_eye: true,
        };
    };
    // Missing/unloaded, wrong-cell stale rig, or dead horse rig during active Playing gameplay:
    // never leave the player frozen on an absent or cross-cell mount — clear mount state and
    // restore normal on-foot physics!
    if !input.live_rig_present || !input.rig_in_destination_cell || input.horse_dead {
        return OblivionMountLifecycleAction::ClearAndRestoreOnFoot {
            clear_script_mount: true,
            restore_standing_eye: true,
        };
    }
    let cell_changed = input.last_mounted_cell_id.is_some()
        && input.current_cell_id.is_some()
        && input.last_mounted_cell_id != input.current_cell_id;
    let ref_changed =
        input.resource_horse_ref.is_some() && input.resource_horse_ref != Some(horse_ref);
    OblivionMountLifecycleAction::DriveMount {
        horse_ref,
        reset_cached_pose: cell_changed || ref_changed,
    }
}

/// Runtime player mount state tracking active horse animation, live entity binding,
/// verified `Bip02 Spine1` attachment, armor NIFs, and essential-mount unconscious storage.
#[derive(Resource, Debug, Clone, PartialEq)]
#[allow(dead_code)]
pub struct OblivionHorseMountState {
    pub mounted: bool,
    pub mount_form_id: Option<u32>,
    pub mounted_entity: Option<Entity>,
    /// Transient controller and animation sample. Rebound to the live rig on load.
    pub ride: crate::riding::Ride,
    pub attach_bone: &'static str,
    pub attach_bone_entity: Option<Entity>,
    pub armor_kind: OblivionHorseArmorKind,
    pub armor_attached_entity: Option<Entity>,
    pub horse_state: Option<HorseState>,
    pub shadowmere_storage: BTreeMap<FormId, u32>,
    pub shadowmere_storage_open: bool,
    pub speed_ratio: f32,
    pub airborne: bool,
    pub swimming: bool,
    pub active_kf: &'static str,
    /// Last live horse `(pos, heading)` observed in the current cell; cleared on dismount,
    /// death, fast travel / cell transition, save hydration, and full reset (never kept in a
    /// Bevy `Local` across save loads).
    pub last_mounted_pose: Option<([f32; 3], f32)>,
    /// Cell identifier where `last_mounted_pose` was recorded.
    pub mounted_cell_id: Option<u32>,
    /// Set of `(horse_ref, victim_owner)` thefts already reported while witnessed for this
    /// game/save lifetime so remounting or cycling owners (`A -> B -> A`) never charges
    /// the same `(horse_ref, owner)` pair twice. Persisted in `OblivionWorldCacheSnapshot`
    /// and cleared on New Game / profile reset.
    pub reported_horse_thefts: BTreeSet<(FormId, FormId)>,
}

impl OblivionHorseMountState {
    /// Uniformly clears active mount runtime fields while preserving persisted saddlebag
    /// storage (`shadowmere_storage`).
    pub fn clear_mount_runtime(&mut self, kf: &'static str) {
        self.mounted = false;
        self.mount_form_id = None;
        self.mounted_entity = None;
        self.ride = Default::default();
        self.attach_bone_entity = None;
        self.horse_state = None;
        self.speed_ratio = 0.0;
        self.airborne = false;
        self.swimming = false;
        self.active_kf = kf;
        self.last_mounted_pose = None;
        self.mounted_cell_id = None;
    }
}

impl Default for OblivionHorseMountState {
    fn default() -> Self {
        Self {
            mounted: false,
            mount_form_id: None,
            mounted_entity: None,
            ride: Default::default(),
            attach_bone: HORSE_ATTACH_BONE,
            attach_bone_entity: None,
            armor_kind: OblivionHorseArmorKind::None,
            armor_attached_entity: None,
            horse_state: None,
            shadowmere_storage: BTreeMap::new(),
            shadowmere_storage_open: false,
            speed_ratio: 0.0,
            airborne: false,
            swimming: false,
            active_kf: HORSE_IDLE_KF,
            last_mounted_pose: None,
            mounted_cell_id: None,
            reported_horse_thefts: BTreeSet::new(),
        }
    }
}

// ============================================================================
// 6. Live World Visual Markers, Leveled Cell Spawns, RPG/Stealth & Interactables
// ============================================================================

/// Marker on the spawned left-hand `Torch02` BSA NIF root entity.
#[derive(Component)]
pub struct OblivionTorchVisual {
    pub form: FormId,
    pub socket: Entity,
    pub lit: bool,
}

/// Marker on the additive billboard flame quad at the lit `Torch02` tip.
#[derive(Component)]
pub struct OblivionTorchFlameVisual;

/// Marker on the live Bevy `PointLight` paired with `Torch02`.
#[derive(Component)]
pub struct OblivionTorchLight;

/// Marker on the Secunda lunar billboard quad displaying verified `textures\sky\secunda_*.dds`.
#[derive(Component)]
pub struct OblivionSecundaMoonDisc {
    pub shown_phase: Option<SecundaPhase>,
}

/// Marker on the active BSA weather precipitation NIF (`rainlight.nif`/`rainheavy.nif`/`snow.nif`).
#[derive(Component)]
pub struct OblivionPrecipVisual {
    pub mesh_path: &'static str,
}

/// Marker on a spawned `DLCHorseArmor.bsa` barding mesh attached to a mounted horse.
#[derive(Component)]
pub struct OblivionHorseArmorVisual;

/// Resolved leveled entry spawned for a cell (`LVLC`/`LVLI`/`LVSP`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedLeveledSpawn {
    pub list_form_id: FormId,
    pub kind: LeveledListKind,
    pub resolved: Vec<(FormId, u16)>,
}

/// Hard maximum recursion depth for nested TES4 `LVLC`/`LVLI`/`LVSP` leveled lists.
pub const MAX_LEVELED_LIST_DEPTH: u32 = 16;
/// Hard total node-expansion step budget per top-level leveled-list resolution.
pub const MAX_LEVELED_LIST_STEPS: usize = 256;
/// Hard total resolved output entry budget per top-level leveled-list resolution.
pub const MAX_LEVELED_LIST_OUTPUTS: usize = 256;

/// Live `LVLC`/`LVLI`/`LVSP` registry and 73-hour cell respawn tracker.
#[derive(Resource, Debug, Default, Clone)]
pub struct OblivionLeveledWorldState {
    pub lists_loaded: bool,
    pub lists: BTreeMap<FormId, LeveledListDef>,
    pub respawn_tracker: CellRespawnTracker,
    pub active_cell_id: Option<u32>,
    pub cell_spawns: BTreeMap<u32, Vec<ResolvedLeveledSpawn>>,
    /// Placed reference FormIDs whose authoritative `LVLC` roll produced a concrete creature.
    pub lvlc_spawn_refs: BTreeSet<FormId>,
    /// Authoritative cached `LVLC -> Option<FormId>` decisions keyed by `(cell_id, ref_id)`.
    /// Caches both `Some(concrete_form)` and `None` (`chance_none` / empty) so
    /// `sync_oblivion_cell_leveled_spawns` and `residents.rs` always agree regardless of order.
    pub authoritative_lvlc: BTreeMap<(u32, FormId), Option<FormId>>,
}

impl OblivionLeveledWorldState {
    /// Returns `true` when `ref_id` was authoritatively resolved from a TES4 `LVLC` list.
    pub fn is_lvlc_spawn_ref(&self, ref_id: FormId) -> bool {
        self.lvlc_spawn_refs.contains(&ref_id)
    }

    /// Lazily decodes ONLY winning, non-deleted `LVLC`/`LVLI`/`LVSP` records from `lo`
    /// into `self.lists`. A winning `DELETED` override (even if it retains `LVLO` bytes) or
    /// an undecodable winning override fails closed and clears any earlier master definition.
    pub fn ensure_lists_loaded(&mut self, lo: &fnv_esm::LoadOrder<'_>) {
        if self.lists_loaded {
            return;
        }
        for (&global_id, defs) in &lo.index {
            let Some(winner) = defs.last() else {
                continue;
            };
            let pi = winner.plugin as usize;
            let rec = lo.records[pi][winner.ordinal as usize];
            if !matches!(&rec.header.sig, b"LVLC" | b"LVLI" | b"LVSP") {
                continue;
            }
            let fid = FormId(global_id);
            if rec.header.flags & fnv_esm::raw::record_flags::DELETED != 0 {
                self.lists.remove(&fid);
                continue;
            }
            match fnv_oblivion::living_world::decode_leveled_list_with_plugin_index(
                rec,
                Some(lo),
                Some(pi),
            ) {
                Some(def) => {
                    self.lists.insert(fid, def);
                }
                None => {
                    self.lists.remove(&fid);
                }
            }
        }
        self.lists_loaded = true;
    }

    /// Authoritative, cached `LVLC -> CREA/NPC_` resolution backed by `LoadOrder`.
    ///
    /// Single shared implementation used by both `oblivion_world::sync_oblivion_cell_leveled_spawns`
    /// and `residents::add_with_lvlc` (as well as unit tests), so every consumer observes the
    /// exact same winning-record roll (including `chance_none -> None` and winning `DELETED`
    /// overrides) until 73-hour cell respawn invalidates the cell.
    pub fn resolve_or_get_authoritative_lvlc(
        &mut self,
        lo: &fnv_esm::LoadOrder<'_>,
        cell_id: u32,
        ref_id: FormId,
        list_id: FormId,
        player_level: u16,
    ) -> Option<FormId> {
        self.ensure_lists_loaded(lo);
        let key = (cell_id, ref_id);
        if let Some(&cached) = self.authoritative_lvlc.get(&key) {
            return cached;
        }
        let resolved = self
            .lists
            .get(&list_id)
            .filter(|def| def.kind == LeveledListKind::Creature)
            .and_then(|def| {
                let seed = u64::from(ref_id.0) ^ (u64::from(cell_id) << 32);
                resolve_leveled_list_recursive(&self.lists, def, player_level, seed)
                    .into_iter()
                    .map(|(fid, _)| fid)
                    .find(|fid| {
                        lo.winner(fid.0).is_some_and(|(_, rec)| {
                            rec.header.flags & fnv_esm::raw::record_flags::DELETED == 0
                                && matches!(&rec.header.sig, b"CREA" | b"NPC_")
                        })
                    })
            });
        self.authoritative_lvlc.insert(key, resolved);
        if resolved.is_some() {
            self.lvlc_spawn_refs.insert(ref_id);
        } else {
            self.lvlc_spawn_refs.remove(&ref_id);
        }
        resolved
    }

    /// Invalidates cached spawns, authoritative `LVLC` decisions, and `lvlc_spawn_refs`
    /// when a cell undergoes 73-hour respawn.
    pub fn invalidate_cell_respawn(
        &mut self,
        cell_id: u32,
        cell_refs: Option<&std::collections::BTreeSet<u32>>,
    ) {
        self.cell_spawns.remove(&cell_id);
        let mut removed_refs = Vec::new();
        self.authoritative_lvlc.retain(|&(c, ref_id), _| {
            if c == cell_id {
                removed_refs.push(ref_id);
                false
            } else {
                true
            }
        });
        for r in removed_refs {
            self.lvlc_spawn_refs.remove(&r);
        }
        if let Some(refs) = cell_refs {
            for &r in refs {
                self.lvlc_spawn_refs.remove(&FormId(r));
            }
        }
    }
}

/// Recursively resolves a TES4 `LVLC`/`LVLI`/`LVSP` leveled list across nested sub-lists
/// while strictly enforcing `LVLO.level <= player_level.max(1)` and respecting `LVLF`
/// flags (`CALC_ALL_LEVELS`, `USE_ALL`, `CALC_EACH_ITEM`) and `chance_none` at every depth.
///
/// Enforces hard recursion depth ([`MAX_LEVELED_LIST_DEPTH`]), total expansion step
/// ([`MAX_LEVELED_LIST_STEPS`]), and total output ([`MAX_LEVELED_LIST_OUTPUTS`]) budgets,
/// varies the deterministic child seed across repeated count iterations, guards against
/// cyclic plugin definitions, and returns an empty `Vec` when no entry satisfies
/// `entry.level <= player_level` (never fabricating creatures).
pub fn resolve_leveled_list_recursive(
    lists: &BTreeMap<FormId, LeveledListDef>,
    def: &LeveledListDef,
    player_level: u16,
    seed: u64,
) -> Vec<(FormId, u16)> {
    #[allow(clippy::too_many_arguments)]
    fn recurse(
        lists: &BTreeMap<FormId, LeveledListDef>,
        def: &LeveledListDef,
        player_level: u16,
        seed: u64,
        depth: u32,
        remaining_steps: &mut usize,
        visited: &mut BTreeSet<FormId>,
        out: &mut Vec<(FormId, u16)>,
    ) {
        if depth >= MAX_LEVELED_LIST_DEPTH || out.len() >= MAX_LEVELED_LIST_OUTPUTS {
            return;
        }
        let Some(next_steps) = remaining_steps.checked_sub(1) else {
            return;
        };
        *remaining_steps = next_steps;
        if !visited.insert(def.form_id) {
            return;
        }
        let picks = fnv_oblivion::living_world::resolve_leveled_list(def, player_level, seed);
        for (idx, (fid, count)) in picks.into_iter().enumerate() {
            if *remaining_steps == 0 || out.len() >= MAX_LEVELED_LIST_OUTPUTS {
                break;
            }
            if let Some(nested) = lists.get(&fid) {
                let child_seed = seed
                    ^ ((u64::from(depth) + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15))
                    ^ (idx as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9);
                for iter_idx in 0..count.max(1) {
                    if *remaining_steps == 0 || out.len() >= MAX_LEVELED_LIST_OUTPUTS {
                        break;
                    }
                    let iter_seed = child_seed
                        .wrapping_mul(0x9E37_79B9_7F4A_7C15)
                        .wrapping_add(u64::from(iter_idx));
                    recurse(
                        lists,
                        nested,
                        player_level,
                        iter_seed,
                        depth + 1,
                        remaining_steps,
                        visited,
                        out,
                    );
                }
            } else {
                out.push((fid, count.max(1)));
            }
        }
        visited.remove(&def.form_id);
    }

    let clamped_level = player_level.max(1);
    let mut remaining_steps = MAX_LEVELED_LIST_STEPS;
    let mut visited = BTreeSet::new();
    let mut out = Vec::new();
    recurse(
        lists,
        def,
        clamped_level,
        seed,
        0,
        &mut remaining_steps,
        &mut visited,
        &mut out,
    );
    out
}

/// Live Oblivion 17-GMST Stealth Detection & sneak-attack state computed each frame.
#[derive(Resource, Debug, Clone, PartialEq)]
pub struct OblivionStealthState {
    pub detection_level: f32,
    pub status: StealthStatus,
    pub alert_tier: StealthAlertTier,
    pub sneaking: bool,
    pub current_light_level: f32,
    pub nearest_detector: Option<FormId>,
    pub last_sneak_mult: f32,
    pub pickpocket_cooldowns: PickpocketCooldownTracker,
}

impl Default for OblivionStealthState {
    fn default() -> Self {
        Self {
            detection_level: -25.0,
            status: StealthStatus::Hidden,
            alert_tier: StealthAlertTier::Unseen,
            sneaking: false,
            current_light_level: 25.0,
            nearest_detector: None,
            last_sneak_mult: 1.0,
            pickpocket_cooldowns: PickpocketCooldownTracker::default(),
        }
    }
}

/// Live GAP-09 movement speed & active 84 Mastery Perk runtime snapshot.
#[derive(Resource, Debug, Clone, PartialEq)]
pub struct OblivionProgressionRuntime {
    pub effective_speed: f32,
    pub over_encumbered: bool,
    pub worn_weight: f32,
    pub race_height: f32,
    pub perks: MasteryPerkEffects,
    pub air_time_secs: f32,
    pub was_jumping: bool,
    pub last_fall_damage: f32,
    pub last_jump_fatigue_cost: f32,
}

impl Default for OblivionProgressionRuntime {
    fn default() -> Self {
        let defaults = OblivionCharacterState::default();
        Self {
            effective_speed: 106.0,
            over_encumbered: false,
            worn_weight: 0.0,
            race_height: 1.0,
            perks: evaluate_mastery_perks(&defaults),
            air_time_secs: 0.0,
            was_jumping: false,
            last_fall_damage: 0.0,
            last_jump_fatigue_cost: 30.0,
        }
    }
}

/// Live world interactable states: Flora/Nirnroot, Beds -> Sleep-to-Level-Up, 35 Ayleid Wells,
/// 20 Doomstones, 3 Runestones, and timed Dungeon Traps.
#[derive(Resource, Debug, Default, Clone)]
pub struct OblivionInteractablesState {
    pub flora_nodes: BTreeMap<FormId, FloraNode>,
    pub nirnroot: NirnrootTracker,
    pub ayleid_wells: AyleidWellTracker,
    pub doomstones: DoomstoneTracker,
    pub runestones: RunestoneTracker,
    pub traps: BTreeMap<FormId, AyleidTrapState>,
    pub pending_sleep_level_up: Option<SleepLevelUpSession>,
    pub active_nirnroot_hum_sfx: Option<&'static str>,
    pub last_activated_summary: Option<String>,
    pub well_rng_counter: u64,
    pub harvested_refs: BTreeSet<u32>,
}

/// Entity-free snapshot of live Oblivion world caches persisted via
/// `nvforever::oblivion_world::SAVE_HOOK` (never captures Bevy `Entity` IDs).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct OblivionWorldCacheSnapshot {
    pub mounted_horse_ref: Option<u32>,
    pub horse_state: Option<HorseState>,
    pub shadowmere_storage: BTreeMap<FormId, u32>,
    pub reported_horse_thefts: BTreeSet<(FormId, FormId)>,
    pub respawn_tracker: CellRespawnTracker,
    pub active_cell_id: Option<u32>,
    pub flora_nodes: BTreeMap<FormId, FloraNode>,
    pub harvested_refs: BTreeSet<u32>,
    pub nirnroot: NirnrootTracker,
    pub ayleid_wells: AyleidWellTracker,
    pub doomstones: DoomstoneTracker,
    pub runestones: RunestoneTracker,
    pub traps: BTreeMap<FormId, AyleidTrapState>,
    pub well_rng_counter: u64,
    pub sneaking: bool,
    pub detection_level: f32,
    pub pickpocket_cooldowns: PickpocketCooldownTracker,
    pub torch_remaining_burn_secs: f32,
    pub torch_submerged_extinguished: bool,
    pub torch_active_instance_id: u32,
    pub torch_remaining_by_instance: BTreeMap<u32, f32>,
}

/// Captures `OblivionTorchState` burn/extinguish state into an existing snapshot.
pub fn snapshot_torch_into(snap: &mut OblivionWorldCacheSnapshot, torch: &OblivionTorchState) {
    snap.torch_remaining_burn_secs = torch.remaining_burn_secs;
    snap.torch_submerged_extinguished = torch.submerged_extinguished;
    snap.torch_active_instance_id = torch.active_instance_id;
    snap.torch_remaining_by_instance = torch.remaining_by_instance.clone();
    snap.torch_remaining_by_instance
        .insert(torch.active_instance_id, torch.remaining_burn_secs.max(0.0));
}

/// Restores `OblivionTorchState` burn/extinguish state from a loaded snapshot.
pub fn hydrate_torch_from(snap: &OblivionWorldCacheSnapshot, torch: &mut OblivionTorchState) {
    torch.active_instance_id = snap.torch_active_instance_id;
    torch.remaining_by_instance = snap
        .torch_remaining_by_instance
        .iter()
        .filter(|(_, v)| v.is_finite() && **v >= 0.0)
        .map(|(&k, &v)| (k, v))
        .collect();
    torch.remaining_burn_secs = if snap.torch_remaining_burn_secs.is_finite()
        && snap.torch_remaining_burn_secs >= 0.0
    {
        snap.torch_remaining_burn_secs
    } else {
        DEFAULT_TORCH_BURN_SECS
    };
    torch
        .remaining_by_instance
        .entry(torch.active_instance_id)
        .or_insert(torch.remaining_burn_secs);
    torch.submerged_extinguished = snap.torch_submerged_extinguished;
}

/// Captures a pure, entity-free snapshot of Oblivion world caches.
pub fn snapshot_oblivion_world_caches(
    horse: &OblivionHorseMountState,
    leveled: &OblivionLeveledWorldState,
    interactables: &OblivionInteractablesState,
    stealth: &OblivionStealthState,
) -> OblivionWorldCacheSnapshot {
    OblivionWorldCacheSnapshot {
        mounted_horse_ref: horse.mount_form_id,
        horse_state: horse.horse_state.clone(),
        shadowmere_storage: horse.shadowmere_storage.clone(),
        reported_horse_thefts: horse.reported_horse_thefts.clone(),
        respawn_tracker: leveled.respawn_tracker.clone(),
        active_cell_id: leveled.active_cell_id,
        flora_nodes: interactables.flora_nodes.clone(),
        harvested_refs: interactables.harvested_refs.clone(),
        nirnroot: interactables.nirnroot.clone(),
        ayleid_wells: interactables.ayleid_wells.clone(),
        doomstones: interactables.doomstones.clone(),
        runestones: interactables.runestones.clone(),
        traps: interactables.traps.clone(),
        well_rng_counter: interactables.well_rng_counter,
        sneaking: stealth.sneaking,
        detection_level: stealth.detection_level,
        pickpocket_cooldowns: stealth.pickpocket_cooldowns.clone(),
        torch_remaining_burn_secs: DEFAULT_TORCH_BURN_SECS,
        torch_submerged_extinguished: false,
        torch_active_instance_id: 0,
        torch_remaining_by_instance: BTreeMap::new(),
    }
}

/// Hydrates Oblivion world caches from a persisted snapshot, always clearing
/// disposable Bevy `Entity` handles so no stale entity IDs survive load.
pub fn hydrate_oblivion_world_caches(
    snap: &OblivionWorldCacheSnapshot,
    horse: &mut OblivionHorseMountState,
    leveled: &mut OblivionLeveledWorldState,
    interactables: &mut OblivionInteractablesState,
    stealth: &mut OblivionStealthState,
) {
    horse.mount_form_id = snap.mounted_horse_ref;
    horse.mounted = snap.mounted_horse_ref.is_some();
    horse.horse_state = snap.horse_state.clone();
    horse.shadowmere_storage = snap.shadowmere_storage.clone();
    horse.mounted_entity = None;
    horse.ride = Default::default();
    if horse.mounted { horse.ride.rebind = 2.; }
    horse.attach_bone_entity = None;
    horse.armor_attached_entity = None;
    horse.shadowmere_storage_open = false;
    horse.last_mounted_pose = None;
    horse.mounted_cell_id = None;
    horse.reported_horse_thefts = snap.reported_horse_thefts.clone();

    leveled.respawn_tracker = snap.respawn_tracker.clone();
    leveled.active_cell_id = snap.active_cell_id;
    leveled.cell_spawns.clear();
    leveled.lvlc_spawn_refs.clear();
    leveled.authoritative_lvlc.clear();

    interactables.flora_nodes = snap.flora_nodes.clone();
    interactables.harvested_refs = snap.harvested_refs.clone();
    interactables.nirnroot = snap.nirnroot.clone();
    interactables.ayleid_wells = snap.ayleid_wells.clone();
    interactables.doomstones = snap.doomstones.clone();
    interactables.runestones = snap.runestones.clone();
    interactables.traps = snap.traps.clone();
    interactables.well_rng_counter = snap.well_rng_counter;
    interactables.pending_sleep_level_up = None;

    stealth.sneaking = snap.sneaking;
    stealth.detection_level = snap.detection_level;
    stealth.pickpocket_cooldowns = snap.pickpocket_cooldowns.clone();
    stealth.nearest_detector = None;
}

/// Clears all stale Oblivion world caches on New Game, Load, or profile switch.
pub fn reset_oblivion_world_caches(
    horse: &mut OblivionHorseMountState,
    leveled: &mut OblivionLeveledWorldState,
    interactables: &mut OblivionInteractablesState,
    stealth: &mut OblivionStealthState,
) {
    *horse = OblivionHorseMountState::default();
    leveled.respawn_tracker = CellRespawnTracker::default();
    leveled.active_cell_id = None;
    leveled.cell_spawns.clear();
    leveled.lvlc_spawn_refs.clear();
    leveled.authoritative_lvlc.clear();
    *interactables = OblivionInteractablesState::default();
    *stealth = OblivionStealthState::default();
}

/// Builds a 4-vertex textured billboard quad mesh (no synthetic 3D Bevy primitives).
pub fn build_billboard_quad_mesh(size: f32) -> Mesh {
    let half = size * 0.5;
    let mut mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    );
    mesh.insert_attribute(
        Mesh::ATTRIBUTE_POSITION,
        vec![
            [-half, -half, 0.0],
            [half, -half, 0.0],
            [half, half, 0.0],
            [-half, half, 0.0],
        ],
    );
    mesh.insert_attribute(
        Mesh::ATTRIBUTE_NORMAL,
        vec![[0.0, 0.0, 1.0]; 4],
    );
    mesh.insert_attribute(
        Mesh::ATTRIBUTE_UV_0,
        vec![[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]],
    );
    mesh.insert_indices(Indices::U32(vec![0, 1, 2, 0, 2, 3]));
    mesh
}

/// Maps live `SkyState::weather` fields onto `OblivionWeatherKind`.
pub fn weather_kind_from_sky(weather: &fnv_world::sky::Weather) -> OblivionWeatherKind {
    if let Some(ref model) = weather.precipitation_model {
        let low = model.to_ascii_lowercase();
        if low.contains("snow") {
            return OblivionWeatherKind::Snow;
        }
        if low.contains("rainheavy") || weather.lightning_frequency > 0 {
            return OblivionWeatherKind::Thunderstorm;
        }
        if low.contains("rain") {
            return OblivionWeatherKind::Rain;
        }
    }
    if (weather.classification & 0x08) != 0 {
        return OblivionWeatherKind::Snow;
    }
    if (weather.classification & 0x04) != 0 || weather.rainy {
        return if weather.lightning_frequency > 0 {
            OblivionWeatherKind::Thunderstorm
        } else {
            OblivionWeatherKind::Rain
        };
    }
    if let Some(ref edid) = weather.edid {
        let low = edid.to_ascii_lowercase();
        if low.contains("fog") {
            return OblivionWeatherKind::Fog;
        }
        if low.contains("overcast") {
            return OblivionWeatherKind::Overcast;
        }
        if low.contains("cloud") {
            return OblivionWeatherKind::Cloudy;
        }
    }
    if (weather.classification & 0x02) != 0 {
        OblivionWeatherKind::Cloudy
    } else {
        OblivionWeatherKind::Clear
    }
}

/// Evaluates Oblivion's effective sneak or power-attack multiplier (`GAP-02`: 6x 1H/H2H,
/// 3x bow, 1x 2H/spells, `max(sneak, power_attack)` never stacks).
pub fn evaluate_oblivion_attack_multiplier(
    kind: SneakAttackKind,
    sneak_skill: u8,
    undetected: bool,
    power_attack_mult: f32,
) -> f32 {
    let sneak_mult = if undetected {
        sneak_attack_multiplier(kind, sneak_skill)
    } else {
        1.0
    };
    effective_sneak_or_power_attack_multiplier(sneak_mult, power_attack_mult)
}

/// Validates a reverse-pickpocket item placement (`GAP-24`: strictly 0-weight items only).
pub fn validate_oblivion_reverse_pickpocket(item_weight: f32) -> bool {
    can_reverse_pickpocket_item(item_weight)
}

/// Commits a pending Bed Sleep-to-Level-Up session on `game.player.oblivion`.
#[allow(dead_code)]
pub fn commit_pending_sleep_level_up(
    interactables: &mut OblivionInteractablesState,
    state: &mut OblivionCharacterState,
    chosen: [OblivionAttribute; 3],
) -> Option<u32> {
    let session = interactables.pending_sleep_level_up.as_ref()?;
    match session.commit(state, chosen) {
        Ok(new_level) => {
            interactables.pending_sleep_level_up = None;
            Some(new_level)
        }
        Err(_) => None,
    }
}

// ============================================================================
// Bevy Plugin & Gated Update Systems
// ============================================================================



pub fn step_torch_state(torch: &mut OblivionTorchState, elapsed_secs: f32, dt: f32, eye_submerged: bool) {
    torch.pending_sfx = None;
    let step_dt = if dt.is_finite() && dt > 0.0 { dt } else { 0.0 };
    if torch.equipped_left_hand && eye_submerged && !torch.submerged_extinguished {
        torch.submerged_extinguished = true;
        torch.pending_sfx = Some(TORCH02_SFX_EXTINGUISH);
    }
    let lit = torch.equipped_left_hand && !torch.submerged_extinguished && torch.remaining_burn_secs > 0.0;
    if lit {
        torch.remaining_burn_secs = (torch.remaining_burn_secs - step_dt).max(0.0);
        if torch.remaining_burn_secs <= 0.0 {
            torch.pending_sfx = Some(TORCH02_SFX_EXTINGUISH);
        }
    }
    if torch.equipped_left_hand {
        torch
            .remaining_by_instance
            .insert(torch.active_instance_id, torch.remaining_burn_secs.max(0.0));
    }
    let now_lit = torch.equipped_left_hand && !torch.submerged_extinguished && torch.remaining_burn_secs > 0.0;
    torch.current_intensity = if now_lit {
        torch_flicker_intensity(elapsed_secs, torch.base_intensity)
    } else {
        0.0
    };
    torch.active_spec = torch_point_light_spec(now_lit, torch.current_intensity);
}

pub fn step_weather_state(weather: &mut OblivionWeatherState, dt: f32) {
    weather.secunda_phase = SecundaPhase::from_day_index(weather.day_index);
    weather.precip_mesh = weather_precip_mesh(weather.kind);
    weather.active_ambient_sfx = weather_ambient_sfx(weather.kind);
    weather.pending_thunder_sfx = None;

    if weather.kind != OblivionWeatherKind::Thunderstorm {
        weather.thunder_timer_secs = 0.0;
        return;
    }
    let step_dt = if dt.is_finite() && dt > 0.0 { dt } else { 0.0 };
    if !weather.thunder_timer_secs.is_finite() || weather.thunder_timer_secs < 0.0 {
        weather.thunder_timer_secs = 0.0;
    }
    weather.thunder_timer_secs += step_dt;
    let interval = if weather.thunder_interval_secs.is_finite() {
        weather.thunder_interval_secs.max(1.0)
    } else {
        1.0
    };
    if weather.thunder_timer_secs >= interval {
        weather.thunder_timer_secs -= interval;
        let distant = weather.thunder_counter % 2 == 1;
        weather.pending_thunder_sfx = Some(thunder_sfx_path(distant, weather.thunder_counter));
        weather.thunder_counter = weather.thunder_counter.wrapping_add(1);
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    fn check_actor_pose(origin: Vec3, pos: [f32; 3]) {
        let root = GlobalTransform::from(Transform::from_rotation(Quat::from_rotation_x(
            -std::f32::consts::FRAC_PI_2,
        )));
        let cell = root * Transform::from_translation(origin);
        let mut local = Transform::from_scale(Vec3::splat(1.2));
        let heading = 0.73_f32;
        set_cell_actor_pose(&mut local, &cell, pos, heading);
        assert_eq!(local.scale, Vec3::splat(1.2));
        assert!((local.rotation * Vec3::Z).abs_diff_eq(Vec3::Z, 1e-6));
        let forward = Vec3::new(heading.sin(), heading.cos(), 0.0);
        assert!((local.rotation * Vec3::Y).abs_diff_eq(forward, 1e-6));
        let world = nvf_play::space::to_game((cell * local).translation());
        assert!(Vec3::from(world).abs_diff_eq(Vec3::from(pos), 0.002));
    }

    #[test]
    fn imperial_dungeon_actor_placements_survive_ai_registration() {
        // [observed: Oblivion.esm CELL 0001FBB9 ACHR DATA, rounded to game units]
        // Valen Dreth, Uriel Septim, Baurus, Glenroy and Renote respectively.
        // Single-owner actor spawning: residents::drive owns TES4 actors when
        // resident AI is active (`all == true`) so the cell streamer never spawns twins.
        assert!(nvf_play::oblivion_session::resident_owns_actors(true, true));
        for pos in [
            [-250., -69., -100.],
            [-535., 1157., 489.],
            [-513., 1195., 514.],
            [-504., 1093., 458.],
            [-477., 1144., 487.],
        ] {
            check_actor_pose(Vec3::ZERO, pos);
        }
    }

    #[test]
    fn interior_actor_pose_round_trip() {
        check_actor_pose(Vec3::ZERO, [119.1, -438.4, -189.5]);
    }

    #[test]
    fn exterior_actor_pose_round_trip() {
        check_actor_pose(Vec3::new(-4096.0, 8192.0, 0.0), [-3500.0, 8448.0, 123.5]);
    }

    #[test]
    fn torch02_spec_and_flicker_bounds() {
        let lit = torch_point_light_spec(true, 1.5);
        assert_eq!(lit.form_id, 0x0002_CF9F);
        assert_eq!(lit.mesh_path, "meshes\\lights\\torch02.nif");
        assert_eq!(lit.radius, 768.0);
        assert_eq!(lit.color_rgb, [184, 123, 69]);
        assert_eq!(lit.flags, 0x3B);
        assert_eq!(lit.loop_sfx, "sound\\fx\\itm\\itm_torchheld_lp.wav");
        assert_eq!(lit.equip_sfx, "sound\\fx\\itm\\itm_torchheld_equip.wav");
        assert_eq!(lit.extinguish_sfx, "sound\\fx\\itm\\itm_torchheld_ext.wav");

        let unlit = torch_point_light_spec(false, 1.5);
        assert_eq!(unlit.mesh_path, "meshes\\lights\\torch02noflame.nif");
        assert_eq!(unlit.intensity, 0.0);

        for i in 0..200 {
            let t = i as f32 * 0.13;
            let f = torch_flicker_intensity(t, 2.0);
            assert!(f >= 2.0 * TORCH_FLICKER_MIN_RATIO - 1e-4);
            assert!(f <= 2.0 * TORCH_FLICKER_MAX_RATIO + 1e-4);
        }
        assert_eq!(torch_flicker_intensity(1.0, 0.0), 0.0);
    }

    #[test]
    fn footstep_and_physics_collision_sfx_paths() {
        assert_eq!(footstep_sfx_path(OblivionSurfaceMaterial::Earth, false, 10), "sound\\fx\\fst\\earth\\fst_earth_11.wav");
        assert_eq!(footstep_sfx_path(OblivionSurfaceMaterial::Earth, true, 1), "sound\\fx\\fst\\earthland\\fst_earthland_02.wav");
        assert_eq!(footstep_sfx_path(OblivionSurfaceMaterial::Stone, false, 0), "sound\\fx\\fst\\stone\\fst_stone_01.wav");
        assert_eq!(footstep_sfx_path(OblivionSurfaceMaterial::HorseRide, false, 7), "sound\\fx\\fst\\horseride\\fst_horseride_08.wav");
        assert_eq!(footstep_sfx_path(OblivionSurfaceMaterial::Dodge, false, 0), "sound\\fx\\fst\\dodge\\fst_dodge.wav");
        assert_eq!(footstep_sfx_path(OblivionSurfaceMaterial::Dodge, false, 1), "sound\\fx\\fst\\dodge\\fst_dodgebackward.wav");

        assert_eq!(
            physics_collision_sfx_path(OblivionPhysicsMaterial::Chain, OblivionImpactWeight::Light, 0),
            "sound\\fx\\phy\\genericcollisions\\chain\\phy_chain_01.wav"
        );
        assert_eq!(
            physics_collision_sfx_path(OblivionPhysicsMaterial::Cloth, OblivionImpactWeight::Heavy, 1),
            "sound\\fx\\phy\\genericcollisions\\cloth\\heavy\\phy_cloth_h_02.wav"
        );
        assert_eq!(
            physics_collision_sfx_path(OblivionPhysicsMaterial::Metal, OblivionImpactWeight::Medium, 3),
            "sound\\fx\\phy\\genericcollisions\\metal\\medium\\phy_metal_m_04.wav"
        );
    }

    #[test]
    fn water_breath_muffle_and_record_driven_damage() {
        let mut water = OblivionWaterEnvState::default();
        // Non-damaging water with default fog.
        let step1 = tick_water_environment(&mut water, 2.0, true, true, 0.0, None, false, 40.0);
        assert!(step1.swimming);
        assert!(!step1.drowning);
        assert_eq!(step1.lava_damage, 0.0);
        assert_eq!(step1.audio_muffle_factor, WATER_LOWPASS_MUFFLE_FACTOR);
        assert_eq!(step1.fog_color_rgb, Some(WATER_FOG_COLOR_RGB));

        // Breath exhaustion triggers drowning.
        let step2 = tick_water_environment(&mut water, 30.0, true, true, 0.0, None, false, 40.0);
        assert!(step2.drowning);
        assert!(step2.drowning_damage > 0.0);

        // Damaging non-lava override (e.g. modded green acid pool at 12 DPS) uses exact
        // WATR damage_per_sec and preserves its own fog colour rather than forcing lava fog.
        let acid_rgb = [20, 180, 30];
        let acid = tick_water_environment(&mut water, 0.5, true, true, 12.0, Some(acid_rgb), true, 40.0);
        assert!(!acid.drowning);
        assert!((acid.lava_damage - 6.0).abs() < 1e-5);
        assert_eq!(acid.fog_color_rgb, Some(acid_rgb));

        // High-damage WATR (e.g. 5000 DPS) applies exact magnitude without forcing above-surface fog.
        let high = tick_water_environment(&mut water, 0.25, false, true, 5000.0, None, true, 40.0);
        assert!((high.lava_damage - 1250.0).abs() < 1e-3);
        assert_eq!(high.fog_color_rgb, None);
    }

    #[test]
    fn weather_secunda_thunder_and_flicker() {
        let phases = [
            SecundaPhase::New,
            SecundaPhase::OneWax,
            SecundaPhase::HalfWax,
            SecundaPhase::ThreeWax,
            SecundaPhase::Full,
            SecundaPhase::ThreeWan,
            SecundaPhase::HalfWan,
            SecundaPhase::OneWan,
        ];
        for (i, phase) in phases.iter().enumerate() {
            assert_eq!(SecundaPhase::from_day_index(i as u32), *phase);
            assert!(phase.texture_path().starts_with("textures\\sky\\secunda_"));
            assert!(phase.texture_path().ends_with(".dds"));
        }
        assert_eq!(weather_precip_mesh(OblivionWeatherKind::Rain), Some("meshes\\sky\\rainlight.nif"));
        assert_eq!(weather_precip_mesh(OblivionWeatherKind::Thunderstorm), Some("meshes\\sky\\rainheavy.nif"));
        assert_eq!(weather_precip_mesh(OblivionWeatherKind::Snow), Some("meshes\\sky\\snow.nif"));
        assert_eq!(weather_precip_mesh(OblivionWeatherKind::Clear), None);
        assert_eq!(thunder_sfx_path(false, 0), "sound\\fx\\ambient\\thunder\\amb_thunder_01.wav");
        assert_eq!(thunder_sfx_path(true, 3), "sound\\fx\\ambient\\thunderdistant\\amb_thunderdistant_04.wav");

        let f = interior_light_flicker_factor(3.7, 0.5, 1.2);
        assert!((0.75..=1.15).contains(&f));
    }

    #[test]
    fn horse_rig_uses_real_bip02_bones_and_kfs() {
        assert!(!HORSE_ATTACH_BONE.to_ascii_lowercase().contains("rider"));
        assert_eq!(HORSE_ATTACH_BONE, "Bip02 Spine1");
        assert_eq!(HORSE_FALLBACK_ATTACH_BONE, "Bip02 Pelvis");
        assert_eq!(resolve_horse_attach_bone(&["Bip02 Pelvis", "Bip02 Spine1"]), "Bip02 Spine1");
        assert_eq!(resolve_horse_attach_bone(&["Bip02 Pelvis"]), "Bip02 Pelvis");

        assert_eq!(horse_locomotion_kf(0.0, false, false), "meshes\\creatures\\horse\\idle.kf");
        assert_eq!(horse_locomotion_kf(0.4, false, false), "meshes\\creatures\\horse\\forward.kf");
        assert_eq!(horse_locomotion_kf(0.9, false, false), "meshes\\creatures\\horse\\fastforward.kf");
        assert_eq!(horse_locomotion_kf(-0.3, false, false), "meshes\\creatures\\horse\\backward.kf");
        assert_eq!(horse_locomotion_kf(0.0, true, false), "meshes\\creatures\\horse\\jumpstart.kf");
        assert_eq!(horse_locomotion_kf(0.5, true, false), "meshes\\creatures\\horse\\jumploop.kf");
        assert_eq!(horse_locomotion_kf(-0.2, false, true), "meshes\\creatures\\horse\\swimbackward.kf");

        let elven = horse_armor_nifs(OblivionHorseArmorKind::Elven);
        assert_eq!(
            elven.map(|a| (a.body, a.bridle)),
            Some(("meshes\\creatures\\horse\\armorelven.nif", "meshes\\creatures\\horse\\bridleelven.nif"))
        );
        let steel = horse_armor_nifs(OblivionHorseArmorKind::Steel);
        assert_eq!(
            steel.map(|a| (a.body, a.bridle)),
            Some(("meshes\\creatures\\horse\\armorsteel.nif", "meshes\\creatures\\horse\\bridlesteel.nif"))
        );
        assert_eq!(horse_armor_nifs(OblivionHorseArmorKind::None), None);
    }

    #[test]
    fn fnv_gate_default_is_false() {
        assert!(!nvf_assets::data::oblivion_game());
    }

    #[test]
    fn world_helpers_attack_mult_weather_and_quad_mesh() {
        // GAP-02: 6x 1H, 3x bow, 1x 2H/spells, max(sneak, power) never stacks.
        assert_eq!(evaluate_oblivion_attack_multiplier(SneakAttackKind::OneHandedMelee, 25, true, 3.0), 6.0);
        assert_eq!(evaluate_oblivion_attack_multiplier(SneakAttackKind::Bow, 25, true, 1.0), 3.0);
        assert_eq!(evaluate_oblivion_attack_multiplier(SneakAttackKind::TwoHandedMelee, 100, true, 2.5), 2.5);
        assert_eq!(evaluate_oblivion_attack_multiplier(SneakAttackKind::Spell, 100, true, 1.0), 1.0);
        assert!(validate_oblivion_reverse_pickpocket(0.0));
        assert!(!validate_oblivion_reverse_pickpocket(0.5));

        // Weather mapping from live SkyState::weather.
        let rain_w = fnv_world::sky::Weather {
            precipitation_model: Some("Sky\\RainLight.NIF".to_string()),
            classification: 4,
            ..Default::default()
        };
        assert_eq!(weather_kind_from_sky(&rain_w), OblivionWeatherKind::Rain);
        let storm_w = fnv_world::sky::Weather {
            precipitation_model: Some("Sky\\RainHeavy.NIF".to_string()),
            lightning_frequency: 120,
            classification: 4,
            ..Default::default()
        };
        assert_eq!(weather_kind_from_sky(&storm_w), OblivionWeatherKind::Thunderstorm);
        let snow_w = fnv_world::sky::Weather {
            precipitation_model: Some("Sky\\Snow.NIF".to_string()),
            classification: 8,
            ..Default::default()
        };
        assert_eq!(weather_kind_from_sky(&snow_w), OblivionWeatherKind::Snow);

        // Explicit 4-vertex billboard quad mesh (zero synthetic 3D Bevy primitives).
        let quad = build_billboard_quad_mesh(100.0);
        assert_eq!(quad.count_vertices(), 4);
    }

    #[test]
    fn p0_5_world_cache_snapshot_hydrate_and_reset_drops_entities() {
        let mut horse = OblivionHorseMountState {
            mounted: true,
            mount_form_id: Some(0x0003_2BF5),
            mounted_entity: Some(Entity::from_bits(42)),
            attach_bone_entity: Some(Entity::from_bits(43)),
            armor_attached_entity: Some(Entity::from_bits(44)),
            shadowmere_storage_open: true,
            ..Default::default()
        };
        horse.shadowmere_storage.insert(FormId(0x0000_000F), 250);

        let leveled = OblivionLeveledWorldState {
            active_cell_id: Some(0x1234),
            ..Default::default()
        };
        let mut interactables = OblivionInteractablesState {
            well_rng_counter: 9,
            ..Default::default()
        };
        interactables.harvested_refs.insert(0x0005_5555);
        let stealth = OblivionStealthState {
            sneaking: true,
            detection_level: 37.5,
            nearest_detector: Some(FormId(0x0002_0001)),
            ..Default::default()
        };

        let snap = snapshot_oblivion_world_caches(&horse, &leveled, &interactables, &stealth);
        let mut h2 = OblivionHorseMountState::default();
        let mut l2 = OblivionLeveledWorldState::default();
        let mut i2 = OblivionInteractablesState::default();
        let mut s2 = OblivionStealthState::default();
        hydrate_oblivion_world_caches(&snap, &mut h2, &mut l2, &mut i2, &mut s2);

        assert!(h2.mounted);
        assert_eq!(h2.mount_form_id, Some(0x0003_2BF5));
        assert_eq!(h2.mounted_entity, None);
        assert_eq!(h2.attach_bone_entity, None);
        assert_eq!(h2.armor_attached_entity, None);
        assert!(!h2.shadowmere_storage_open);
        assert_eq!(h2.shadowmere_storage.get(&FormId(0x0000_000F)), Some(&250));
        assert_eq!(l2.active_cell_id, Some(0x1234));
        assert!(i2.harvested_refs.contains(&0x0005_5555));
        assert_eq!(i2.well_rng_counter, 9);
        assert!(s2.sneaking);
        assert!((s2.detection_level - 37.5).abs() < 1e-4);
        assert_eq!(s2.nearest_detector, None);

        reset_oblivion_world_caches(&mut h2, &mut l2, &mut i2, &mut s2);
        assert!(!h2.mounted);
        assert!(h2.shadowmere_storage.is_empty());
        assert_eq!(l2.active_cell_id, None);
        assert!(i2.harvested_refs.is_empty());
        assert!(!s2.sneaking);
    }

    #[test]
    fn torch_burn_is_tracked_per_instance_and_never_refills_exhausted() {
        let mut torch = OblivionTorchState { equipped_left_hand: true, ..Default::default() };
        equip_torch_instance(&mut torch, 1, false);
        assert_eq!(torch.remaining_burn_secs, DEFAULT_TORCH_BURN_SECS);

        // Burn instance 1 down to exhaustion.
        step_torch_state(&mut torch, 1.0, DEFAULT_TORCH_BURN_SECS + 5.0, false);
        assert_eq!(torch.remaining_burn_secs, 0.0);
        assert_eq!(torch.active_spec.intensity, 0.0);
        assert_eq!(torch.pending_sfx, Some(TORCH02_SFX_EXTINGUISH));

        // Unequip and re-equip instance 1: must stay exhausted (no free refill).
        torch.equipped_left_hand = false;
        reset_fresh_torch(&mut torch, false);
        equip_torch_instance(&mut torch, 1, false);
        assert_eq!(torch.remaining_burn_secs, 0.0);

        // Switching to a brand-new instance 2 starts fresh while instance 1 remains exhausted.
        equip_torch_instance(&mut torch, 2, false);
        assert_eq!(torch.remaining_burn_secs, DEFAULT_TORCH_BURN_SECS);
        torch.equipped_left_hand = true;
        step_torch_state(&mut torch, 2.0, 12.5, false);
        assert!((torch.remaining_burn_secs - (DEFAULT_TORCH_BURN_SECS - 12.5)).abs() < 1e-3);

        // Round-trip snapshot preserves both instances.
        let mut snap = snapshot_oblivion_world_caches(
            &OblivionHorseMountState::default(),
            &OblivionLeveledWorldState::default(),
            &OblivionInteractablesState::default(),
            &OblivionStealthState::default(),
        );
        snapshot_torch_into(&mut snap, &torch);
        let mut restored = OblivionTorchState::default();
        hydrate_torch_from(&snap, &mut restored);
        assert_eq!(restored.active_instance_id, 2);
        assert_eq!(restored.remaining_by_instance.get(&1), Some(&0.0));
        assert!(
            (restored.remaining_by_instance[&2] - (DEFAULT_TORCH_BURN_SECS - 12.5)).abs() < 1e-3
        );
        equip_torch_instance(&mut restored, 1, false);
        assert_eq!(restored.remaining_burn_secs, 0.0);
    }
}

/// Interior floor fall-through guard for corpses when `terrain_z` is `None`.
/// Returns `true` when a ragdoll's lowest bone has dropped far below its actor root
/// (or turned non-finite), preventing corpses from falling into the void and stretching.
pub fn interior_corpse_fell_through(lowest_z: f32, root_z: f32) -> bool {
    !lowest_z.is_finite() || !root_z.is_finite() || lowest_z < root_z - 220.0
}

/// Clamps a ragdoll bone's local translation relative to its parent's bind offset so a
/// glitched physics body can never stretch skinned corpse vertices infinitely downward.
pub fn clamp_ragdoll_bone_translation(translation: Vec3, bind_offset: Vec3) -> Vec3 {
    if !translation.is_finite() {
        return bind_offset;
    }
    let delta = translation - bind_offset;
    let max_stretch = bind_offset.length().max(24.0) * 2.5 + 36.0;
    let len = delta.length();
    if len > max_stretch {
        bind_offset + delta * (max_stretch / len)
    } else {
        translation
    }
}

#[cfg(test)]
#[test]
fn ragdoll_interior_fall_and_stretch_guards_clamp_explosions() {
    assert!(!interior_corpse_fell_through(100.0, 120.0));
    assert!(!interior_corpse_fell_through(-80.0, 120.0));
    assert!(interior_corpse_fell_through(-150.0, 120.0));
    assert!(interior_corpse_fell_through(f32::NAN, 120.0));

    let bind = Vec3::new(0.0, 0.0, 18.0);
    let normal = Vec3::new(4.0, -3.0, 16.0);
    assert_eq!(clamp_ragdoll_bone_translation(normal, bind), normal);

    let exploded = Vec3::new(0.0, 0.0, -5000.0);
    let clamped = clamp_ragdoll_bone_translation(exploded, bind);
    assert!((clamped - bind).length() <= 24.0 * 2.5 + 36.0 + 1e-3);
    assert_eq!(clamp_ragdoll_bone_translation(Vec3::NAN, bind), bind);
}

/// Hanging / swinging fixtures (chains, signs, lamps, roots) are recognised only from
/// generic record and physics traits: a base record type that may carry a constrained
/// Havok rig (`havok_objects::is_oblivion_constrained_base`) whose model mixes at least one
/// fixed/keyframed anchor body with at least one dynamic body joined by at least one
/// Havok constraint (`bhkRagdollConstraint`, `bhkLimitedHingeConstraint`, ...). No FormID,
/// EditorID or model-path matching.
pub fn is_hanging_fixture(
    record_sig: &[u8; 4],
    dynamic_bodies: usize,
    anchor_bodies: usize,
    constraints: usize,
) -> bool {
    crate::havok_objects::is_oblivion_constrained_base(record_sig)
        && crate::havok_objects::should_auto_release_oblivion_rig(dynamic_bodies, anchor_bodies, constraints)
}

/// [`is_hanging_fixture`] read from a decoded model rig: dynamic bodies with mass, every
/// other body an anchor, and the rig's constraint count.
pub fn is_hanging_fixture_rig(record_sig: &[u8; 4], rig: &fnv_collide::ragdoll::Ragdoll) -> bool {
    let dynamic = rig
        .bodies
        .iter()
        .filter(|b| b.object.motion == fnv_collide::Motion::Dynamic && b.object.mass > 0.0)
        .count();
    is_hanging_fixture(record_sig, dynamic, rig.bodies.len() - dynamic, rig.joints.len())
}

/// Release decision for an Oblivion constrained Havok rig (`swing_traps.rs`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OblivionRigReleaseKind {
    /// Keep held in place (cocked scripted trap waiting for trigger, or non-fixture rig).
    Hold,
    /// Release as a triggered mechanical trap (`release_oblivion_trap_ragdoll`).
    TrapRelease,
    /// Auto-release on stream-in as an ambient hanging fixture (`prepare_oblivion_hanging_ragdoll`).
    AmbientHangingFixture,
}

/// Decides whether an Oblivion Havok rig should release as a triggered trap, auto-release
/// as an ambient hanging fixture, or stay held — strictly from verified engine script
/// trigger operations (`PlayGroup Unequip`, `SetDestroyed`), base record signature, and
/// Havok rig physics traits (ZERO model-path substrings and ZERO script-variable-name
/// heuristics).
///
/// - When an engine trigger operation (`unequip_asked || destroyed`) has fired and the rig
///   carries releasable positive-mass bodies, returns [`OblivionRigReleaseKind::TrapRelease`].
/// - Otherwise, when the rig carries cocked positive-mass `Motion::Keyframed` bodies,
///   returns [`OblivionRigReleaseKind::Hold`] until triggered.
/// - Otherwise, when a verified base record signature (`Some(sig)`) carries an anchored
///   dynamic Havok rig ([`is_hanging_fixture_rig`]), returns
///   [`OblivionRigReleaseKind::AmbientHangingFixture`], producing identical physics
///   regardless of NIF path or mod-authored script variable names.
/// - Unresolved/missing placed references or missing base records (`base_sig == None`)
///   return [`OblivionRigReleaseKind::Hold`] unless an explicit engine trigger authorized
///   release — never fabricating a synthetic `STAT` signature.
pub fn decide_oblivion_rig_release(
    base_sig: Option<&[u8; 4]>,
    rag: &fnv_collide::ragdoll::Ragdoll,
    unequip_asked: bool,
    destroyed: bool,
) -> OblivionRigReleaseKind {
    if (unequip_asked || destroyed)
        && crate::havok_objects::has_releasable_trap_bodies(rag)
    {
        return OblivionRigReleaseKind::TrapRelease;
    }
    let has_cocked_keyframed_mass = rag
        .bodies
        .iter()
        .any(|b| b.object.motion == fnv_collide::Motion::Keyframed && b.object.mass > 0.0);
    if !has_cocked_keyframed_mass
        && base_sig.is_some_and(|sig| is_hanging_fixture_rig(sig, rag))
    {
        return OblivionRigReleaseKind::AmbientHangingFixture;
    }
    OblivionRigReleaseKind::Hold
}

/// Evaluates the live release decision for a placed Oblivion Havok rig directly from
/// authoritative [`fnv_game::Game`] state (`PlayGroup Unequip` animation requests,
/// `SetDestroyed` flag, base record signature) and the decoded Havok [`fnv_collide::ragdoll::Ragdoll`].
///
/// Used directly by `nvforever::swing_traps::let_go`; never inspects model-path substrings,
/// mod-authored script variable identifiers, or fabricated fallback record signatures.
pub fn evaluate_oblivion_rig_release(
    game: &fnv_game::Game<'_>,
    fid: FormId,
    rag: &fnv_collide::ragdoll::Ragdoll,
) -> OblivionRigReleaseKind {
    let unequip_asked = game
        .anims
        .asked(fid)
        .is_some_and(|(_, n)| n.eq_ignore_ascii_case("Unequip"))
        || game.anims.requests.iter().any(|req| {
            req.on == fid
                && req
                    .name
                    .as_deref()
                    .is_some_and(|n| n.eq_ignore_ascii_case("Unequip"))
        });
    let destroyed = game.extra.get(&fid).is_some_and(|e| e.destroyed);
    let base_sig = game
        .world
        .placed
        .get(fid)
        .and_then(|r| game.world.forms.sig(r.base));
    decide_oblivion_rig_release(base_sig.as_ref(), rag, unequip_asked, destroyed)
}

/// Generic record + physics trap archetype classification.
///
/// Constrained Havok pendulum/hinge physics is a fixture property ([`is_hanging_fixture`]),
/// NOT evidence of a specific trap archetype (scripted hanging signs and lamps also carry
/// constrained dynamic rigs on `ACTI`). Without a verified trap-archetype subrecord, this
/// explicitly returns `None` rather than fabricating `SwingingBlade`; all Oblivion trap
/// damage and trigger semantics are driven by the winning `ACTI.SCRI` script and Havok
/// release.
pub fn classify_mechanical_trap_kind(
    _record_sig: &[u8; 4],
    _has_script: bool,
    _dynamic_bodies: usize,
    _anchor_bodies: usize,
    _constraints: usize,
) -> Option<fnv_game::oblivion_living_world::AyleidTrapKind> {
    None
}

/// [`classify_mechanical_trap_kind`] evaluated from a decoded NIF Havok rig.
pub fn classify_mechanical_trap_kind_rig(
    record_sig: &[u8; 4],
    has_script: bool,
    rig: &fnv_collide::ragdoll::Ragdoll,
) -> Option<fnv_game::oblivion_living_world::AyleidTrapKind> {
    let dynamic = rig
        .bodies
        .iter()
        .filter(|b| b.object.motion == fnv_collide::Motion::Dynamic && b.object.mass > 0.0)
        .count();
    classify_mechanical_trap_kind(
        record_sig,
        has_script,
        dynamic,
        rig.bodies.len().saturating_sub(dynamic),
        rig.joints.len(),
    )
}

/// Smooth underdamped pendulum integrator for hanging prison chains and hanging inn/shop signs.
/// Bounded to `±max_angle` with non-finite guards so chains/signs swing smoothly on bump and
/// damp gradually back to rest without snapping.
pub fn step_pendulum_sway(
    angle_rad: f32,
    ang_vel: f32,
    impulse: f32,
    dt: f32,
    max_angle: f32,
) -> (f32, f32) {
    if !angle_rad.is_finite() || !ang_vel.is_finite() || !dt.is_finite() || dt <= 0.0 {
        return (0.0, 0.0);
    }
    let step = dt.min(0.05);
    let limit = if max_angle.is_finite() && max_angle > 0.0 {
        max_angle.min(0.65)
    } else {
        0.42
    };
    let imp = if impulse.is_finite() { impulse.clamp(-3.0, 3.0) } else { 0.0 };
    // Natural pendulum frequency omega^2 = 8.5 (~0.46 Hz) with smooth underdamped drag (1.25,
    // zeta ≈ 0.21) so chains and hanging signs oscillate naturally 3–4 times before settling cleanly.
    let accel = -8.5 * angle_rad - 1.25 * ang_vel;
    let mut next_vel = (ang_vel + imp + accel * step).clamp(-3.6, 3.6);
    let mut next_angle = angle_rad + next_vel * step;
    if next_angle.abs() > limit {
        next_angle = next_angle.clamp(-limit, limit);
        next_vel *= -0.35;
    }
    if next_angle.abs() < 5e-4 && next_vel.abs() < 5e-4 {
        (0.0, 0.0)
    } else {
        (next_angle, next_vel)
    }
}

/// Damped pendulum integrator for hanging prison chains. Bounded to `±0.42 rad` (~24°)
/// with non-finite guards so chains sway smoothly on bump and settle cleanly to rest.
pub fn step_chain_sway(angle_rad: f32, ang_vel: f32, impulse: f32, dt: f32) -> (f32, f32) {
    step_pendulum_sway(angle_rad, ang_vel, impulse, dt, 0.42)
}

#[cfg(test)]
#[test]
fn hanging_fixture_traits_and_pendulum_sway_work_cleanly() {
    // Positive: an anchored dynamic rig with a constraint on a constrainable record type.
    assert!(is_hanging_fixture(b"STAT", 3, 1, 3));
    assert!(is_hanging_fixture(b"ACTI", 1, 1, 1));
    // Negative: no constraint, no anchor, no dynamic body, or a non-fixture record type.
    assert!(!is_hanging_fixture(b"STAT", 3, 1, 0));
    assert!(!is_hanging_fixture(b"STAT", 3, 0, 2));
    assert!(!is_hanging_fixture(b"ACTI", 0, 2, 1));
    assert!(!is_hanging_fixture(b"NPC_", 1, 1, 1));

    // Bump imparts sway, stays bounded, and decays cleanly over time.
    let (mut ang, mut vel) = step_chain_sway(0.0, 0.0, 2.2, 0.016);
    assert!(ang.abs() > 0.01 && ang.abs() <= 0.42);
    let peak = ang.abs();
    for _ in 0..400 {
        let (a, v) = step_chain_sway(ang, vel, 0.0, 0.016);
        assert!(a.abs() <= 0.42);
        ang = a;
        vel = v;
    }
    assert!(ang.abs() < peak * 0.25);
    assert_eq!(step_chain_sway(f32::NAN, 0.0, 1.0, 0.016), (0.0, 0.0));
}

/// Defaults are edge-triggered so manual door toggles survive subsequent frames.
/// Mass is stored on the same simulation reference for actors and movable objects.
pub fn apply_script_objects(
    ops: &fnv_game::oblivion_scripts::OblivionScriptState,
    applied: &mut BTreeMap<FormId, bool>,
    world: &mut fnv_sim::World<'_>,
    mut animate: impl FnMut(FormId, bool),
) {
    applied.retain(|id, _| ops.door_default_open.contains_key(id));
    for (&id, &open) in &ops.door_default_open {
        if applied.get(&id) == Some(&open) {
            continue;
        }
        if let Ok(st) = world.get(id) {
            st.open = open;
            animate(id, open);
            applied.insert(id, open);
        }
    }
    for &id in ops.rigid_body_mass_bits.keys() {
        let Some(mass) = ops.rigid_body_mass(id).filter(|m| m.is_finite() && *m >= 0.) else {
            continue;
        };
        if let Ok(st) = world.get(id) {
            if st.actor_values.get("mass") != Some(&mass) {
                st.actor_values.insert("mass".into(), mass);
            }
        }
    }
}

#[cfg(test)]
#[test]
fn scripted_objects_apply_once_and_reject_nonfinite_mass() {
    let forms = fnv_sim::FormStore::default();
    let refs = fnv_sim::RefTable::default();
    let mut world = fnv_sim::World::new(&forms, &refs, Default::default());
    let mut ops = fnv_game::oblivion_scripts::OblivionScriptState::default();
    let id = FormId::PLAYER_REF;
    ops.door_default_open.insert(id, true);
    ops.rigid_body_mass_bits.insert(id, 25_f32.to_bits());
    let mut applied = BTreeMap::new();
    let mut changes = Vec::new();
    apply_script_objects(&ops, &mut applied, &mut world, |_, open| changes.push(open));
    ops.rigid_body_mass_bits.insert(id, f32::NAN.to_bits());
    apply_script_objects(&ops, &mut applied, &mut world, |_, open| changes.push(open));
    ops.door_default_open.insert(id, false);
    apply_script_objects(&ops, &mut applied, &mut world, |_, open| changes.push(open));
    assert_eq!(changes, [true, false]);
    assert_eq!(world.peek(id).and_then(|s| s.actor_values.get("mass")), Some(&25.));
}

#[cfg(test)]
#[test]
fn horse_motion_enforces_positive_walkable_normals_and_valid_floor_support() {
    // 1. Positive flat/gentle ground contact (normal Z = +1.0, fraction = 0.0) advances cleanly.
    let (p1, h1, spd1, ratio1) = step_oblivion_horse_motion(
        [0.0, 0.0, 100.0],
        0.0,
        1.0,
        0.0,
        false,
        1.5,
        0.1,
        |from, to, _r, _h| {
            assert!(
                from[2] >= 100.0 + HORSE_STEP_CLEARANCE - 1e-3 && to[2] >= 100.0 + HORSE_STEP_CLEARANCE - 1e-3,
                "horizontal capsule sweep must be lifted off the ground by HORSE_STEP_CLEARANCE"
            );
            Some((0.0, [0.0, 0.0, 1.0]))
        },
        |_probe| Some((102.5, [0.0, 0.0, 1.0])),
    );
    assert!(p1[1] > 35.0, "horse must advance forward along +Y (got y={})", p1[1]);
    assert!((p1[2] - 102.5).abs() < 1e-3, "horse must follow gentle ground slope Z (got z={})", p1[2]);
    assert!((h1 - 0.0).abs() < 1e-5);
    assert!(spd1 > 300.0 && (ratio1 - 1.0).abs() < 1e-4);

    // 2. Steering with A/D turns heading smoothly.
    let (_, h_right, _, _) = step_oblivion_horse_motion(
        p1,
        0.0,
        0.0,
        1.0,
        false,
        1.5,
        0.5,
        |_, _, _, _| None,
        |_| Some((102.5, [0.0, 0.0, 1.0])),
    );
    assert!(
        (h_right - HORSE_TURN_RATE_RAD_PER_SEC * 0.5).abs() < 1e-4,
        "pressing right while mounted must turn horse heading"
    );

    // 3. Downward-facing ceiling normal (normal.z = -1.0) MUST be rejected, never treated as walkable!
    let (p_ceil, _, spd_ceil, ratio_ceil) = step_oblivion_horse_motion(
        [0.0, 0.0, 100.0],
        0.0,
        1.0,
        0.0,
        false,
        1.5,
        0.1,
        |_, _, _, _| Some((0.0, [0.0, 0.0, -1.0])),
        |_| Some((100.0, [0.0, 0.0, 1.0])),
    );
    assert_eq!(p_ceil, [0.0, 0.0, 100.0], "downward ceiling contact must block travel");
    assert_eq!(spd_ceil, 0.0);
    assert_eq!(ratio_ceil, 0.0);

    // 4. Missing floor (cliff/void) MUST NOT air-walk horizontally!
    let (p_void, _, spd_void, _) = step_oblivion_horse_motion(
        [0.0, 0.0, 100.0],
        0.0,
        1.0,
        0.0,
        false,
        1.5,
        0.1,
        |_, _, _, _| None,
        |_| None,
    );
    assert_eq!(p_void, [0.0, 0.0, 100.0], "missing floor over void must stop horizontal motion");
    assert_eq!(spd_void, 0.0);

    // 5. Steep drop beyond HORSE_MAX_STEP_DOWN (cliff edge) MUST NOT air-walk!
    let (p_cliff, _, _, _) = step_oblivion_horse_motion(
        [0.0, 0.0, 100.0],
        0.0,
        1.0,
        0.0,
        false,
        1.5,
        0.1,
        |_, _, _, _| None,
        |_| Some((10.0, [0.0, 0.0, 1.0])),
    );
    assert_eq!(p_cliff, [0.0, 0.0, 100.0], "cliff drop > HORSE_MAX_STEP_DOWN must stop motion");

    // 6. Steep unwalkable slope normal (normal.z = 0.4 < 0.65) MUST be rejected!
    let (p_steep, _, _, _) = step_oblivion_horse_motion(
        [0.0, 0.0, 100.0],
        0.0,
        1.0,
        0.0,
        false,
        1.5,
        0.1,
        |_, _, _, _| None,
        |_| Some((110.0, [0.0, -0.9165, 0.4])),
    );
    assert_eq!(p_steep, [0.0, 0.0, 100.0], "steep slope floor normal < 0.65 must reject travel");

    // 7. Thin vertical wall blocks forward motion safely at fraction - 0.05.
    let (p_wall, _, _, _) = step_oblivion_horse_motion(
        [0.0, 0.0, 100.0],
        0.0,
        1.0,
        0.0,
        false,
        1.5,
        0.1,
        |_, _, _, _| Some((0.25, [0.0, -1.0, 0.0])),
        |_| Some((100.0, [0.0, 0.0, 1.0])),
    );
    assert!(p_wall[1] > 0.0 && p_wall[1] < 10.0, "vertical wall must clamp travel safely (got y={})", p_wall[1]);

    // 8. Mounted 1P ActorParent lift clears horse head (139.59u) when added to standing 1P eye (~120u).
    let off = horse_actor_parent_world_offset(0.0);
    assert!((off[2] - HORSE_ACTOR_PARENT_OFFSET[2]).abs() < 1e-3);
    assert!(120.0 + off[2] > 170.0, "mounted 1P eye must clear horse neck/head (139.59u)");
}

#[cfg(test)]
#[test]
fn safe_horse_dismount_handles_walls_corridors_and_voids() {
    let origin = [10.0, 20.0, 100.0];
    let cands = horse_dismount_candidates(origin, 0.0);

    // 1. Wall blocking left flank -> automatically dismounts onto valid right flank.
    let right_pick = resolve_safe_horse_dismount_position(
        origin,
        0.0,
        |_from, to, _r, _h| to[0] > origin[0],
        |probe| Some((99.0, [0.0, 0.0, 1.0])).filter(|_| probe[0].is_finite()),
        |_pos, _r, _h| true,
    );
    assert_eq!(right_pick, Some([cands[1][0], cands[1][1], 99.0]));

    // 2. Enclosed corridor (both left and right flanks blocked by walls) -> falls back to rear!
    let rear_pick = resolve_safe_horse_dismount_position(
        origin,
        0.0,
        |_from, to, _r, _h| (to[0] - origin[0]).abs() < 1.0,
        |_| Some((100.5, [0.0, 0.0, 1.0])),
        |_pos, _r, _h| true,
    );
    assert_eq!(rear_pick, Some([cands[2][0], cands[2][1], 100.5]));

    // 3. Standing capsule blocked by low ceiling/prop everywhere -> cleanly refused (`None`)!
    let boxed = resolve_safe_horse_dismount_position(
        origin,
        0.0,
        |_, _, _, _| true,
        |_| Some((100.0, [0.0, 0.0, 1.0])),
        |_pos, _r, _h| false,
    );
    assert_eq!(boxed, None, "standing capsule collision must refuse dismount");

    // 4. Cliff / void (missing floor OR steep floor normal) -> cleanly refused (`None`), never
    //    falling back to horse origin Z!
    let void_refused = resolve_safe_horse_dismount_position(
        origin,
        0.0,
        |_, _, _, _| true,
        |_| None,
        |_, _, _| true,
    );
    assert_eq!(void_refused, None, "missing floor over void must refuse dismount");

    let steep_refused = resolve_safe_horse_dismount_position(
        origin,
        0.0,
        |_, _, _, _| true,
        |_| Some((100.0, [0.0, 0.9, 0.3])),
        |_, _, _| true,
    );
    assert_eq!(steep_refused, None, "unwalkable steep floor must refuse dismount");

    // 5. Missing player collider MUST fail closed (refuse dismount and stay mounted)!
    let missing_collider = resolve_safe_horse_dismount_position(
        origin,
        0.0,
        |_, _, _, _| true,
        |_| Some((100.0, [0.0, 0.0, 1.0])),
        |pos, r, h| validate_dismount_standing_occupancy(false, pos, r, h, |_, _, _| true),
    );
    assert_eq!(missing_collider, None, "absent player collider must fail closed");

    // 6. Low-ceiling obstruction at destination (ceiling Z = 210 < floor 100 + height 128)
    //    rejects dismount using supplied `(radius, height)`, whereas ceiling Z = 260 clears!
    let low_ceiling = resolve_safe_horse_dismount_position(
        origin,
        0.0,
        |_, _, _, _| true,
        |_| Some((100.0, [0.0, 0.0, 1.0])),
        |pos, r, h| {
            validate_dismount_standing_occupancy(true, pos, r, h, |p, _rad, height| {
                p[2] + height <= 210.0
            })
        },
    );
    assert_eq!(low_ceiling, None, "low ceiling obstructing standing capsule height must refuse dismount");

    let high_ceiling = resolve_safe_horse_dismount_position(
        origin,
        0.0,
        |_, _, _, _| true,
        |_| Some((100.0, [0.0, 0.0, 1.0])),
        |pos, r, h| {
            validate_dismount_standing_occupancy(true, pos, r, h, |p, _rad, height| {
                p[2] + height <= 260.0
            })
        },
    );
    assert_eq!(high_ceiling, Some([cands[0][0], cands[0][1], 100.0]));

    // 7. Horse boxed between walls within 50u -> Tier 2/3 fallback succeeds outside walls.
    let tight_box = resolve_safe_horse_dismount_position(
        origin,
        0.0,
        |_from, to, _r, _h| {
            (to[0] - origin[0]).abs() < 40.0 && (to[1] - origin[1]).abs() < 40.0
        },
        |_| Some((100.0, [0.0, 0.0, 1.0])),
        |pos, _r, _h| (pos[0] - origin[0]).abs() < 40.0 && (pos[1] - origin[1]).abs() < 40.0,
    );
    assert!(tight_box.is_some(), "tightly boxed horse must succeed via Tier 2/3 fallback");

    // 8. Lateral sweeps > 15u blocked (wedged), but horse's own 0-offset ground is clear -> Tier 3 succeeds.
    let wedged_ground = resolve_safe_horse_dismount_position(
        origin,
        0.0,
        |from, to, _, _| (to[0] - from[0]).hypot(to[1] - from[1]) <= 15.0,
        |_| Some((100.0, [0.0, 0.0, 1.0])),
        |_pos, _r, _h| true,
    );
    assert_eq!(wedged_ground, Some(origin));
}

#[cfg(test)]
#[test]
fn horse_mount_lifecycle_handles_pause_missing_rig_death_and_hydration() {
    let base = OblivionMountLifecycleInput {
        is_oblivion: true,
        in_active_gameplay: true,
        player_dead: false,
        raw_script_riding: true,
        script_horse_ref: Some(0x0003_2BF5),
        resource_mounted: true,
        resource_horse_ref: Some(0x0003_2BF5),
        live_rig_present: true,
        rig_in_destination_cell: true,
        horse_dead: false,
        current_cell_id: Some(0x100),
        last_mounted_cell_id: Some(0x100),
    };

    // 1. Active gameplay with live rig in destination cell drives mount normally.
    assert_eq!(
        evaluate_oblivion_mount_lifecycle(base),
        OblivionMountLifecycleAction::DriveMount {
            horse_ref: 0x0003_2BF5,
            reset_cached_pose: false,
        }
    );

    // 2. Pause / Menu / Loading / Modal blocks motion without falsely dropping mount state.
    assert_eq!(
        evaluate_oblivion_mount_lifecycle(OblivionMountLifecycleInput {
            in_active_gameplay: false,
            live_rig_present: false,
            rig_in_destination_cell: false,
            ..base
        }),
        OblivionMountLifecycleAction::Inactive
    );

    // 3. Missing / unloaded rig during active Playing gameplay clears mount & restores on-foot!
    assert_eq!(
        evaluate_oblivion_mount_lifecycle(OblivionMountLifecycleInput {
            live_rig_present: false,
            ..base
        }),
        OblivionMountLifecycleAction::ClearAndRestoreOnFoot {
            clear_script_mount: true,
            restore_standing_eye: true,
        }
    );

    // 4. Player death when `mounted_oblivion_horse_id` ALREADY returns `None` MUST STILL set
    //    `clear_script_mount: true` via `raw_script_riding` so canonical `riding_horse` is
    //    cleared and stays cleared after revival!
    assert_eq!(
        evaluate_oblivion_mount_lifecycle(OblivionMountLifecycleInput {
            player_dead: true,
            raw_script_riding: true,
            script_horse_ref: None,
            ..base
        }),
        OblivionMountLifecycleAction::ClearAndRestoreOnFoot {
            clear_script_mount: true,
            restore_standing_eye: true,
        }
    );

    // 5. Cell transition with a stale still-live rig from the old cell (`rig_in_destination_cell
    //    == false`) MUST clear mount state rather than resuming `DriveMount`!
    assert_eq!(
        evaluate_oblivion_mount_lifecycle(OblivionMountLifecycleInput {
            current_cell_id: Some(0x200),
            live_rig_present: true,
            rig_in_destination_cell: false,
            ..base
        }),
        OblivionMountLifecycleAction::ClearAndRestoreOnFoot {
            clear_script_mount: true,
            restore_standing_eye: true,
        }
    );

    // 6. Cell transition where the horse rig IS verified present in the destination cell resumes
    //    `DriveMount` and resets cached pose.
    assert_eq!(
        evaluate_oblivion_mount_lifecycle(OblivionMountLifecycleInput {
            current_cell_id: Some(0x200),
            live_rig_present: true,
            rig_in_destination_cell: true,
            ..base
        }),
        OblivionMountLifecycleAction::DriveMount {
            horse_ref: 0x0003_2BF5,
            reset_cached_pose: true,
        }
    );

    // 7. End-to-end death -> canonical clear -> revival on live `fnv_game::Game`:
    //    `riding_horse` and `mounted_oblivion_horse_id` stay cleared upon revival!
    {
        use fnv_esm::raw::{write_subrecords, Subrecord};
        use fnv_esm::Plugin;
        let sub = |sig: &[u8; 4], data: &[u8]| Subrecord { sig: *sig, data: data.to_vec(), extended: false };
        let rec20 = |sig: &[u8; 4], fid: u32, body: &[u8]| {
            let mut out = Vec::with_capacity(20 + body.len());
            out.extend_from_slice(sig);
            out.extend_from_slice(&(body.len() as u32).to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(&fid.to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(body);
            out
        };
        let hedr = [0.8f32.to_le_bytes().as_slice(), &0u32.to_le_bytes(), &0u32.to_le_bytes()].concat();
        let bytes = rec20(b"TES4", 0, &write_subrecords(&[sub(b"HEDR", &hedr)]));
        let mut script = nvf_play::script::ScriptState::over_plugins(&[
            Plugin::parse(&bytes, "DeathRevive.esm".into()).unwrap(),
        ]);
        let game = &mut script.rt.as_mut().unwrap().game;
        nvf_assets::data::set_oblivion_game(true);
        let horse_ref = FormId(0x0007_2222);
        game.oblivion_scripts.riding_horse = true;
        game.oblivion_scripts.last_ridden_horse = Some(horse_ref);
        game.other.drivables.horses.mounted = Some(horse_ref);
        assert_eq!(nvf_play::activate::mounted_oblivion_horse_id(game), Some(horse_ref.0));

        // Kill player: mounted_oblivion_horse_id becomes None while raw_script_riding is true!
        game.kill(FormId::PLAYER_REF, None);
        assert!(game.is_dead(FormId::PLAYER_REF));
        let raw_riding = game.oblivion_scripts.riding_horse || game.other.drivables.horses.mounted.is_some();
        let live_href = nvf_play::activate::mounted_oblivion_horse_id(game);
        assert!(raw_riding && live_href.is_none());
        let decision = evaluate_oblivion_mount_lifecycle(OblivionMountLifecycleInput {
            player_dead: true,
            raw_script_riding: raw_riding,
            script_horse_ref: live_href,
            ..base
        });
        assert_eq!(
            decision,
            OblivionMountLifecycleAction::ClearAndRestoreOnFoot {
                clear_script_mount: true,
                restore_standing_eye: true,
            }
        );
        // Apply canonical clear and revive player: must stay dismounted on revival!
        let _ = fnv_game::oblivion_systems::dismount_horse(game);
        game.oblivion_scripts.riding_horse = false;
        game.other.drivables.horses.mounted = None;
        game.resurrect(FormId::PLAYER_REF, false);
        assert!(!game.is_dead(FormId::PLAYER_REF));
        assert!(!game.oblivion_scripts.riding_horse);
        assert_eq!(nvf_play::activate::mounted_oblivion_horse_id(game), None);
        nvf_assets::data::set_oblivion_game(false);
    }

    // 8. Save hydration and full reset ALWAYS clear `last_mounted_pose` and `mounted_cell_id`.
    let mut horse = OblivionHorseMountState {
        mounted: true,
        mount_form_id: Some(0x0003_2BF5),
        last_mounted_pose: Some(([10.0, 20.0, 30.0], 1.2)),
        mounted_cell_id: Some(0x100),
        ..Default::default()
    };
    let snap = snapshot_oblivion_world_caches(
        &horse,
        &OblivionLeveledWorldState::default(),
        &OblivionInteractablesState::default(),
        &OblivionStealthState::default(),
    );
    let mut leveled = OblivionLeveledWorldState::default();
    let mut interactables = OblivionInteractablesState::default();
    let mut stealth = OblivionStealthState::default();
    hydrate_oblivion_world_caches(&snap, &mut horse, &mut leveled, &mut interactables, &mut stealth);
    assert_eq!(horse.last_mounted_pose, None);
    assert_eq!(horse.mounted_cell_id, None);
    horse.last_mounted_pose = Some(([5.0, 6.0, 7.0], 0.5));
    reset_oblivion_world_caches(&mut horse, &mut leveled, &mut interactables, &mut stealth);
    assert!(!horse.mounted);
    assert_eq!(horse.last_mounted_pose, None);
    assert_eq!(horse.mounted_cell_id, None);
}

#[cfg(test)]
#[test]
fn unconscious_essential_horses_keep_isolated_per_reference_inventories() {
    use fnv_esm::raw::{write_subrecords, Subrecord};
    use fnv_esm::Plugin;

    let sub = |sig: &[u8; 4], data: &[u8]| Subrecord { sig: *sig, data: data.to_vec(), extended: false };
    let rec20 = |sig: &[u8; 4], fid: u32, body: &[u8]| {
        let mut out = Vec::with_capacity(20 + body.len());
        out.extend_from_slice(sig);
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&fid.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(body);
        out
    };
    let grup = |label: [u8; 4], kind: u32, body: &[u8]| {
        let mut out = Vec::with_capacity(20 + body.len());
        out.extend_from_slice(b"GRUP");
        out.extend_from_slice(&((20 + body.len()) as u32).to_le_bytes());
        out.extend_from_slice(&label);
        out.extend_from_slice(&kind.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(body);
        out
    };
    let hedr = [0.8f32.to_le_bytes().as_slice(), &0u32.to_le_bytes(), &0u32.to_le_bytes()].concat();
    let mut bytes = rec20(b"TES4", 0, &write_subrecords(&[sub(b"HEDR", &hedr)]));
    let item_gold = FormId(0x0000_000F);
    let horse_base = 0x0000_9200u32;
    let horse_a = FormId(0x0000_9201);
    let horse_b = FormId(0x0000_9202);
    let cell_id = 0x0000_9250u32;
    let mut acbs = [0u8; 16];
    acbs[0..4].copy_from_slice(&0x0002u32.to_le_bytes());
    bytes.extend_from_slice(&grup(*b"MISC", 0, &rec20(b"MISC", item_gold.0, &write_subrecords(&[sub(b"EDID", b"Gold\0")]))));
    bytes.extend_from_slice(&grup(*b"CREA", 0, &rec20(b"CREA", horse_base, &write_subrecords(&[sub(b"ACBS", &acbs)]))));
    let cell_rec = rec20(b"CELL", cell_id, &write_subrecords(&[sub(b"EDID", b"StableCell\0"), sub(b"DATA", &[1u8])]));
    let mut acres = rec20(b"ACRE", horse_a.0, &write_subrecords(&[sub(b"NAME", &horse_base.to_le_bytes())]));
    acres.extend_from_slice(&rec20(b"ACRE", horse_b.0, &write_subrecords(&[sub(b"NAME", &horse_base.to_le_bytes())])));
    let cell_children = grup(cell_id.to_le_bytes(), 6, &grup(cell_id.to_le_bytes(), 8, &acres));
    let mut cell_pair = cell_rec;
    cell_pair.extend_from_slice(&cell_children);
    bytes.extend_from_slice(&grup(*b"CELL", 0, &grup(0u32.to_le_bytes(), 2, &grup(0u32.to_le_bytes(), 3, &cell_pair))));

    let plugins = [Plugin::parse(&bytes, "Horses.esm".into()).unwrap()];
    let mut script = nvf_play::script::ScriptState::over_plugins(&plugins);
    let world = &mut script.rt.as_mut().unwrap().game.world;

    assert!(should_open_unconscious_horse_inventory(true, true));
    assert!(!should_open_unconscious_horse_inventory(true, false));
    assert!(!should_open_unconscious_horse_inventory(false, true));

    // Store items on essential horse A only; unrelated essential horse B must stay empty (no
    // shared/global storage leakage between mounts!).
    world.add_item(horse_a, item_gold, 150).unwrap();
    assert_eq!(world.item_count(horse_a, item_gold).unwrap(), 150);
    assert_eq!(world.item_count(horse_b, item_gold).unwrap(), 0);
}

#[cfg(test)]
#[test]
fn mounted_oblivion_horse_id_gates_on_oblivion_riding_and_alive_state() {
    use fnv_esm::raw::{write_subrecords, Subrecord};
    use fnv_esm::Plugin;
    let sub = |sig: &[u8; 4], data: &[u8]| Subrecord { sig: *sig, data: data.to_vec(), extended: false };
    let rec20 = |sig: &[u8; 4], fid: u32, body: &[u8]| {
        let mut out = Vec::with_capacity(20 + body.len());
        out.extend_from_slice(sig);
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&fid.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(body);
        out
    };
    let hedr = [0.8f32.to_le_bytes().as_slice(), &0u32.to_le_bytes(), &0u32.to_le_bytes()].concat();
    let bytes = rec20(b"TES4", 0, &write_subrecords(&[sub(b"HEDR", &hedr)]));
    let mut script = nvf_play::script::ScriptState::over_plugins(&[
        Plugin::parse(&bytes, "HorseMount.esm".into()).unwrap(),
    ]);
    let game = &mut script.rt.as_mut().unwrap().game;

    let horse_ref = FormId(0x0007_1234);
    game.oblivion_scripts.riding_horse = true;
    game.oblivion_scripts.last_ridden_horse = Some(horse_ref);

    // Outside Oblivion (FNV/TTW): MUST always return None so FNV/TTW is untouched.
    nvf_assets::data::set_oblivion_game(false);
    assert_eq!(nvf_play::activate::mounted_oblivion_horse_id(game), None);

    // Inside Oblivion while alive & mounted: returns exact mounted horse ref.
    nvf_assets::data::set_oblivion_game(true);
    assert_eq!(nvf_play::activate::mounted_oblivion_horse_id(game), Some(horse_ref.0));

    // After dismount: returns None again so `[E] Ride` works when looking back at the horse.
    game.oblivion_scripts.riding_horse = false;
    assert_eq!(nvf_play::activate::mounted_oblivion_horse_id(game), None);

    nvf_assets::data::set_oblivion_game(false);
}

#[cfg(test)]
#[test]
fn oblivion_weapon_mount_holder_teardown_and_priority_ordering() {
    // 1. Sheathe alias maps synthetic WeaponHip/WeaponBack -> SideWeapon/BackWeapon.
    assert_eq!(oblivion_sheathe_bone_alias("WeaponHip"), Some("SideWeapon"));
    assert_eq!(oblivion_sheathe_bone_alias("WeaponBack"), Some("BackWeapon"));
    assert_eq!(oblivion_sheathe_bone_alias("Weapon"), None);

    // 2. Stance track priority lift constrains strictly to Aim idle upper-body priority-20 tracks
    //    so idle (20) < lifted stance upper (21) < attack lower (25) < block lower (26) <
    //    blockhit lower (27) < sneak lower (28) < locomotion (30) < block upper (46/56) <
    //    attack/recoil upper (55) < stagger (70/90).
    let idle = OBLIVION_UNARMED_IDLE_PRIORITY;
    let stance_upper = adjust_oblivion_stance_track_priority(true, "Bip01 R Hand", 20);
    let stance_weapon = adjust_oblivion_stance_track_priority(true, "Weapon", 20);
    let stance_lower = adjust_oblivion_stance_track_priority(true, "Bip01 Pelvis", 20);
    let sneak_lower = adjust_oblivion_stance_track_priority(true, "Bip01 L Thigh", 28);
    let equip_weapon = adjust_oblivion_stance_track_priority(false, "Weapon", 85);
    let equip_upper = adjust_oblivion_stance_track_priority(false, "Bip01 Spine", 55);
    assert_eq!(stance_upper, 21);
    assert_eq!(stance_weapon, 21);
    assert_eq!(stance_lower, 20, "lower body stance track must never be lifted");
    assert_eq!(sneak_lower, 28, "crouch lower body track must never be lifted above locomotion");
    assert_eq!(equip_weapon, 85, "Equip/Unequip tracks must never be lifted");
    assert_eq!(equip_upper, 55, "Equip/Unequip spine track must stay below block/recoil");
    assert!(idle < stance_upper);
    assert!(stance_upper < 25, "must stay strictly below light-attack lower-body priority 25");
    assert!(stance_upper < 26, "must stay strictly below block-idle lower-body priority 26");
    assert!(stance_upper < 27, "must stay strictly below block-hit lower-body priority 27");
    assert!(stance_upper < 30, "must stay strictly below locomotion priority 30");
    assert!(stance_upper < 46, "must stay strictly below block-idle upper-body priority 46");
    assert!(stance_upper < 55, "must stay strictly below attack/recoil upper-body priority 55");

    // 3. Repeated equip / draw / holster / swap / unequip cycles in a live Bevy World keep
    //    OblivionWeaponMount holder count <= 1 (and 0 after unequip) while keeping Weapon bone
    //    permanently parented under Bip01 R Hand.
    let mut world = World::new();
    let pelvis = world.spawn(Transform::IDENTITY).id();
    let side_weapon = world.spawn((Transform::IDENTITY, ChildOf(pelvis))).id();
    let r_hand = world.spawn(Transform::IDENTITY).id();
    let weapon_bone = world
        .spawn((Transform::from_rotation(Quat::from_rotation_x(88f32.to_radians())), ChildOf(r_hand)))
        .id();
    let actor_ref = 0x000A_1234u32;

    let count_holders = |w: &mut World| {
        w.query::<&OblivionWeaponMount>()
            .iter(w)
            .filter(|h| h.reference == actor_ref)
            .count()
    };
    let clear_holders = |w: &mut World| {
        let to_despawn: Vec<Entity> = w
            .query::<(Entity, &OblivionWeaponMount)>()
            .iter(w)
            .filter(|(_, h)| h.reference == actor_ref)
            .map(|(e, _)| e)
            .collect();
        for e in to_despawn {
            w.entity_mut(e).despawn();
        }
    };

    for _cycle in 0..4 {
        clear_holders(&mut world);
        assert_eq!(count_holders(&mut world), 0);
        // Equip: spawn one holder under Weapon with a child shape.
        let holder = world
            .spawn((
                OblivionWeaponMount { reference: actor_ref },
                Transform::IDENTITY,
                ChildOf(weapon_bone),
            ))
            .id();
        let _shape = world.spawn((Transform::IDENTITY, ChildOf(holder))).id();
        assert_eq!(count_holders(&mut world), 1);
        // Holster: move holder onto SideWeapon; Weapon stays under R Hand!
        world.entity_mut(side_weapon).add_child(holder);
        assert_eq!(world.get::<ChildOf>(holder).map(|c| c.parent()), Some(side_weapon));
        assert_eq!(world.get::<ChildOf>(weapon_bone).map(|c| c.parent()), Some(r_hand));
        // Draw: move holder onto Weapon; Weapon stays under R Hand!
        world.entity_mut(weapon_bone).add_child(holder);
        assert_eq!(world.get::<ChildOf>(holder).map(|c| c.parent()), Some(weapon_bone));
        assert_eq!(world.get::<ChildOf>(weapon_bone).map(|c| c.parent()), Some(r_hand));
        assert_eq!(count_holders(&mut world), 1);
    }
    // Unequip / break: centralized holder teardown leaves 0 holders!
    clear_holders(&mut world);
    assert_eq!(count_holders(&mut world), 0);
    assert_eq!(world.get::<ChildOf>(weapon_bone).map(|c| c.parent()), Some(r_hand));
}

#[cfg(test)]
#[test]
fn horse_stats_and_ownership_resolve_generically_from_winning_crea_records() {
    use fnv_esm::raw::{write_subrecords, Subrecord};
    use fnv_esm::{LoadOrder, Plugin};

    let sub = |sig: &[u8; 4], data: &[u8]| Subrecord { sig: *sig, data: data.to_vec(), extended: false };
    let rec20 = |sig: &[u8; 4], fid: u32, body: &[u8]| {
        let mut out = Vec::with_capacity(20 + body.len());
        out.extend_from_slice(sig);
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&fid.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(body);
        out
    };
    let make_crea = |fid: u32, essential: bool, health: u16, speed: u8| {
        let mut acbs = [0u8; 16];
        if essential {
            acbs[0..4].copy_from_slice(&0x0002u32.to_le_bytes());
        }
        let mut cdata = [0u8; 20];
        cdata[0] = 4; // Creature type: Horse
        cdata[6..8].copy_from_slice(&health.to_le_bytes());
        cdata[16] = speed;
        rec20(b"CREA", fid, &write_subrecords(&[sub(b"ACBS", &acbs), sub(b"DATA", &cdata)]))
    };
    let make_acre = |fid: u32, flags: u32, base_crea: u32, owner: Option<u32>| {
        let mut subs = vec![sub(b"NAME", &base_crea.to_le_bytes())];
        if let Some(o) = owner {
            subs.push(sub(b"XOWN", &o.to_le_bytes()));
        }
        let body = write_subrecords(&subs);
        let mut out = Vec::with_capacity(20 + body.len());
        out.extend_from_slice(b"ACRE");
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend_from_slice(&flags.to_le_bytes());
        out.extend_from_slice(&fid.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&body);
        out
    };
    let hedr = [0.8f32.to_le_bytes().as_slice(), &0u32.to_le_bytes(), &0u32.to_le_bytes()].concat();
    let tes4 = rec20(b"TES4", 0, &write_subrecords(&[sub(b"HEDR", &hedr)]));

    // Master plugin defines two synthetic CREA horses + ACRE placed creature refs.
    let horse_a = 0x0000_9001u32;
    let horse_b = 0x0000_9002u32;
    let foreign_owner = 0x0000_9999u32;
    let acre_owned = 0x0000_9101u32;
    let acre_unowned = 0x0000_9102u32;
    let acre_foreign = 0x0000_9103u32;
    let acre_deleted = 0x0000_9104u32;
    let mut base_bytes = tes4.clone();
    base_bytes.extend_from_slice(&make_crea(horse_a, false, 250, 26));
    base_bytes.extend_from_slice(&make_crea(horse_b, true, 500, 33));
    base_bytes.extend_from_slice(&make_acre(acre_owned, 0, horse_a, Some(FormId::PLAYER_BASE.0)));
    base_bytes.extend_from_slice(&make_acre(acre_unowned, 0, horse_a, None));
    base_bytes.extend_from_slice(&make_acre(acre_foreign, 0, horse_b, Some(foreign_owner)));
    base_bytes.extend_from_slice(&make_acre(acre_deleted, fnv_esm::raw::record_flags::DELETED, horse_a, Some(FormId::PLAYER_BASE.0)));

    let base_plugins = [Plugin::parse(&base_bytes, "Base.esm".into()).unwrap()];
    let base_lo = LoadOrder::new(&base_plugins).unwrap();
    let st_a = decode_horse_creature_stats(&base_lo, FormId(horse_a));
    let st_b = decode_horse_creature_stats(&base_lo, FormId(horse_b));
    assert_eq!(st_a.base_health, 250.0);
    assert!(!st_a.is_essential);
    assert!((st_a.speed_mult - horse_speed_mult_from_attribute(26)).abs() < 1e-4);
    assert_eq!(st_b.base_health, 500.0);
    assert!(st_b.is_essential);
    assert!(st_b.speed_mult > st_a.speed_mult);

    // Generic ACRE ownership: player ACRE.XOWN -> owned; absent/foreign/deleted -> not owned.
    assert!(is_horse_player_owned(Some(&base_lo), FormId(acre_owned), false, None));
    assert!(!is_horse_player_owned(Some(&base_lo), FormId(acre_unowned), false, None));
    assert!(is_horse_player_owned(Some(&base_lo), FormId(acre_unowned), true, None));
    assert!(!is_horse_player_owned(Some(&base_lo), FormId(acre_foreign), false, None));
    assert!(!is_horse_player_owned(Some(&base_lo), FormId(acre_deleted), false, None));
    assert!(!is_horse_player_owned(Some(&base_lo), FormId(acre_deleted), true, None));

    // Winning plugin override (Base.esm as master 0):
    // - changes horse_a's CREA health/speed/Essential
    // - flips acre_foreign from foreign -> player AND acre_owned from player -> foreign!
    let ov_tes4 = rec20(
        b"TES4",
        0,
        &write_subrecords(&[
            sub(b"HEDR", &hedr),
            sub(b"MAST", b"Base.esm\0"),
            sub(b"DATA", &[0u8; 8]),
        ]),
    );
    let mut ov_bytes = ov_tes4;
    ov_bytes.extend_from_slice(&make_crea(horse_a, true, 620, 36));
    ov_bytes.extend_from_slice(&make_acre(acre_foreign, 0, horse_b, Some(FormId::PLAYER_BASE.0)));
    ov_bytes.extend_from_slice(&make_acre(acre_owned, 0, horse_a, Some(foreign_owner)));
    let ov_plugins = [
        Plugin::parse(&base_bytes, "Base.esm".into()).unwrap(),
        Plugin::parse(&ov_bytes, "Override.esp".into()).unwrap(),
    ];
    let ov_lo = LoadOrder::new(&ov_plugins).unwrap();
    let st_a_ov = decode_horse_creature_stats(&ov_lo, FormId(horse_a));
    assert_eq!(st_a_ov.base_health, 620.0);
    assert!(st_a_ov.is_essential);
    assert!((st_a_ov.speed_mult - horse_speed_mult_from_attribute(36)).abs() < 1e-4);
    assert!(is_horse_player_owned(Some(&ov_lo), FormId(acre_foreign), false, None));
    assert!(!is_horse_player_owned(Some(&ov_lo), FormId(acre_owned), false, None));
}

#[cfg(test)]
#[test]
fn installed_bsa_mounted_1p_eye_clears_horse_head_and_side_weapon_clears_horizontal_axis() {
    use std::collections::HashMap;
    let Some(data_root) = std::env::var_os("NVF_OBLIVION_DATA") else {
        return;
    };
    let p = std::path::PathBuf::from(data_root);
    let data_dir = if p.join("Oblivion.esm").exists() { p } else { p.join("Data") };
    if !data_dir.join("Oblivion - Meshes.bsa").exists() {
        return;
    }
    nvf_assets::data::set_oblivion_game(true);
    let nif_schema_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/nif");
    let assets = nvf_assets::data::GameData::open_for_plugins(
        &data_dir,
        &["Oblivion.esm"],
        &nif_schema_dir,
    )
    .expect("open Oblivion BSAs");

    // 1. Verify mounted 1P eye height clears horse/skeleton.nif Bip02 Head Z (139.59u).
    let hbytes = assets.read(HORSE_SKELETON_NIF).expect("horse skeleton");
    let hfile = fnv_nif::NifFile::parse(&hbytes, Some(&assets.schema)).expect("parse");
    let hdec = fnv_nif::scene::Decoded::new(&hfile, &hbytes, &assets.schema);
    let hobjs = fnv_nif::scene::scene_objects(&hfile, &hdec);
    let hby: HashMap<usize, &fnv_nif::scene::SceneObject> = hobjs.iter().map(|o| (o.block, o)).collect();
    let world_z = |name: &str| -> f32 {
        let obj = hobjs.iter().find(|o| o.name.as_deref() == Some(name)).expect(name);
        let mut chain = Vec::new();
        let mut cur = Some(obj.block);
        while let Some(b) = cur {
            if let Some(&n) = hby.get(&b) { chain.push(n); cur = n.parent; } else { break; }
        }
        chain.reverse();
        let mut w = Mat4::IDENTITY;
        for n in &chain {
            let rm = n.transform.rotation;
            let r = Mat3::from_cols_array_2d(&[[rm[0], rm[3], rm[6]], [rm[1], rm[4], rm[7]], [rm[2], rm[5], rm[8]]]);
            w *= Mat4::from_translation(Vec3::from(n.transform.translation)) * Mat4::from_mat3(r) * Mat4::from_scale(Vec3::splat(n.transform.scale));
        }
        w.w_axis.z
    };
    let horse_head_z = world_z("Bip02 Head");
    let seated_1p_eye_z = 120.0 + horse_actor_parent_world_offset(0.0)[2];
    assert!(
        seated_1p_eye_z > horse_head_z + 25.0,
        "mounted 1P eye ({seated_1p_eye_z:.2}u) must sit cleanly above horse Bip02 Head ({horse_head_z:.2}u)"
    );

    // 2. Verify SideWeapon & BackWeapon +Y blade axes hang downward (|Y.z| > 0.7), whereas
    //    buggy SideWeapon * Weapon.local rotated the blade horizontally sideways (|Y.z| < 0.2)!
    let sbytes = assets.read(r"meshes\characters\_male\skeleton.nif").expect("male skeleton");
    let sfile = fnv_nif::NifFile::parse(&sbytes, Some(&assets.schema)).expect("parse");
    let sdec = fnv_nif::scene::Decoded::new(&sfile, &sbytes, &assets.schema);
    let sobjs = fnv_nif::scene::scene_objects(&sfile, &sdec);
    let sby: HashMap<usize, &fnv_nif::scene::SceneObject> = sobjs.iter().map(|o| (o.block, o)).collect();
    let world_mat = |name: &str| -> Mat4 {
        let obj = sobjs.iter().find(|o| o.name.as_deref() == Some(name)).expect(name);
        let mut chain = Vec::new();
        let mut cur = Some(obj.block);
        while let Some(b) = cur {
            if let Some(&n) = sby.get(&b) { chain.push(n); cur = n.parent; } else { break; }
        }
        chain.reverse();
        let mut w = Mat4::IDENTITY;
        for n in &chain {
            let rm = n.transform.rotation;
            let r = Mat3::from_cols_array_2d(&[[rm[0], rm[3], rm[6]], [rm[1], rm[4], rm[7]], [rm[2], rm[5], rm[8]]]);
            w *= Mat4::from_translation(Vec3::from(n.transform.translation)) * Mat4::from_mat3(r) * Mat4::from_scale(Vec3::splat(n.transform.scale));
        }
        w
    };
    let side_y = world_mat("SideWeapon").y_axis.truncate();
    let back_y = world_mat("BackWeapon").y_axis.truncate();
    assert!(side_y.z < -0.7, "SideWeapon +Y blade axis must angle down along hip (got {side_y:?})");
    assert!(back_y.z < -0.7, "BackWeapon +Y blade axis must angle down along back (got {back_y:?})");

    // 3. Verify real 2006 GOG `.kf` priority hierarchy after constrained stance lift:
    //    idle.kf (20) < lifted onehandidle.kf R Hand/Weapon (21) < attack/block/recoil/locomotion!
    let prio_of = |clip_name: &str, bone: &str, is_aim: bool| -> i32 {
        let clip = nvf_assets::actor::read_game_clip(&assets, &format!(r"meshes\characters\_male\{clip_name}"))
            .expect(clip_name);
        clip.tracks
            .iter()
            .zip(&clip.priorities)
            .find(|((n, _), _)| n.eq_ignore_ascii_case(bone))
            .map(|((n, _), &p)| adjust_oblivion_stance_track_priority(is_aim, n, p))
            .unwrap_or_else(|| panic!("{bone} missing from {clip_name}"))
    };
    let idle_hand = prio_of("idle.kf", "Bip01 R Hand", false);
    let stance_hand = prio_of("onehandidle.kf", "Bip01 R Hand", true);
    let stance_pelvis = prio_of("onehandidle.kf", "Bip01 Pelvis", true);
    let sneak_pelvis = prio_of("sneakonehandidle.kf", "Bip01 Pelvis", true);
    let walk_hand = prio_of("onehandforward.kf", "Bip01 R Hand", false);
    let atk_hand = prio_of("onehandattackleft.kf", "Bip01 R Hand", false);
    let atk_pelvis = prio_of("onehandattackleft.kf", "Bip01 Pelvis", false);
    let blk_hand = prio_of("onehandblockidle.kf", "Bip01 R Hand", false);
    let blk_pelvis = prio_of("onehandblockidle.kf", "Bip01 Pelvis", false);
    let hit_hand = prio_of("onehandblockhit.kf", "Bip01 R Hand", false);
    let recoil_hand = prio_of("onehandrecoil_01.kf", "Bip01 R Hand", false);
    assert!(idle_hand < stance_hand, "lifted stance hand ({stance_hand}) must beat idle ({idle_hand})");
    assert!(stance_pelvis < atk_pelvis, "stance pelvis ({stance_pelvis}) must stay below attack ({atk_pelvis})");
    assert!(stance_pelvis < blk_pelvis, "stance pelvis ({stance_pelvis}) must stay below block ({blk_pelvis})");
    assert!(sneak_pelvis < walk_hand, "crouch stance pelvis ({sneak_pelvis}) must stay below walk ({walk_hand})");
    assert!(stance_hand < walk_hand, "stance hand ({stance_hand}) must stay below walk ({walk_hand})");
    assert!(stance_hand < atk_hand, "stance hand ({stance_hand}) must stay below attack ({atk_hand})");
    assert!(stance_hand < blk_hand, "stance hand ({stance_hand}) must stay below block ({blk_hand})");
    assert!(stance_hand < hit_hand, "stance hand ({stance_hand}) must stay below blockhit ({hit_hand})");
    assert!(stance_hand < recoil_hand, "stance hand ({stance_hand}) must stay below recoil ({recoil_hand})");
}

#[test]
fn h1_horse_access_bounty_witness_override_and_remount_controls() {
    use fnv_esm::{LoadOrder, Plugin};
    use fnv_game::oblivion_living_world::{try_mount_horse, HorseState};
    use fnv_game::oblivion_systems::HorseDef;
    use fnv_sim::world::{SimConfig, World as SimWorld};
    use fnv_sim::FormId;

    fn sub(sig: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(6 + data.len());
        out.extend_from_slice(sig);
        out.extend_from_slice(&(data.len() as u16).to_le_bytes());
        out.extend_from_slice(data);
        out
    }
    fn rec20(sig: &[u8; 4], id: u32, flags: u32, body: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(20 + body.len());
        out.extend_from_slice(sig);
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend_from_slice(&flags.to_le_bytes());
        out.extend_from_slice(&id.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(body);
        out
    }
    fn grup(label: [u8; 4], kind: u32, payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(20 + payload.len());
        out.extend_from_slice(b"GRUP");
        out.extend_from_slice(&((20 + payload.len()) as u32).to_le_bytes());
        out.extend_from_slice(&label);
        out.extend_from_slice(&kind.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(payload);
        out
    }

    let horse_base = 0x0003_1001u32;
    let fact_id = 0x0003_1101u32;
    let owner_a = 0x0003_1201u32;
    let owner_b = 0x0003_1202u32;
    let witness_npc = 0x0003_1203u32;
    let cell_id = 0x0003_1301u32;
    let ref_public = 0x0003_1401u32;
    let ref_faction = 0x0003_1402u32;
    let ref_foreign = 0x0003_1403u32;
    let ref_refr_horse = 0x0003_1404u32;
    let ref_deleted = 0x0003_1405u32;
    let witness_ref = 0x0003_1406u32;
    let ref_foreign_2 = 0x0003_1407u32;

    let mut crea_data = vec![0u8; 17];
    crea_data[0] = fnv_sim::forms::TES4_CREATURE_TYPE_HORSE;
    let crea = rec20(b"CREA", horse_base, 0, &[sub(b"EDID", b"H1Horse\0"), sub(b"DATA", &crea_data)].concat());
    let make_placed = |sig: &[u8; 4], id: u32, flags: u32, owner: Option<(u32, Option<i32>)>| {
        let mut body = sub(b"NAME", &horse_base.to_le_bytes());
        if let Some((own, rank)) = owner {
            body.extend(sub(b"XOWN", &own.to_le_bytes()));
            if let Some(r) = rank {
                body.extend(sub(b"XRNK", &r.to_le_bytes()));
            }
        }
        body.extend(sub(b"DATA", &[0u8; 24]));
        rec20(sig, id, flags, &body)
    };
    let mut hedr = [0u8; 12];
    hedr[..4].copy_from_slice(&1.0f32.to_le_bytes());
    let mut base_bytes = rec20(b"TES4", 0, 0, &sub(b"HEDR", &hedr));
    base_bytes.extend(grup(
        *b"GMST",
        0,
        &rec20(
            b"GMST",
            0x0003_1099,
            0,
            &[sub(b"EDID", b"iCrimeGoldStealHorse\0"), sub(b"DATA", &375i32.to_le_bytes())].concat(),
        ),
    ));
    base_bytes.extend(grup(*b"FACT", 0, &rec20(b"FACT", fact_id, 0, &sub(b"EDID", b"H1Order\0"))));
    base_bytes.extend(grup(
        *b"NPC_",
        0,
        &[
            rec20(b"NPC_", owner_a, 0, &sub(b"EDID", b"H1OwnerA\0")),
            rec20(b"NPC_", owner_b, 0, &sub(b"EDID", b"H1OwnerB\0")),
            rec20(b"NPC_", witness_npc, 0, &sub(b"EDID", b"H1Witness\0")),
        ]
        .concat(),
    ));
    base_bytes.extend(grup(*b"CREA", 0, &crea));
    let mut refs = Vec::new();
    refs.extend(make_placed(b"ACRE", ref_public, 0, None));
    refs.extend(make_placed(b"ACRE", ref_faction, 0, Some((fact_id, Some(2)))));
    refs.extend(make_placed(b"ACRE", ref_foreign, 0, Some((owner_a, None))));
    refs.extend(make_placed(b"ACRE", ref_foreign_2, 0, Some((owner_a, None))));
    refs.extend(make_placed(b"REFR", ref_refr_horse, 0, Some((FormId::PLAYER_BASE.0, None))));
    refs.extend(make_placed(b"ACRE", ref_deleted, fnv_esm::raw::record_flags::DELETED, Some((owner_a, None))));
    refs.extend(rec20(b"ACHR", witness_ref, 0, &[sub(b"NAME", &witness_npc.to_le_bytes()), sub(b"DATA", &[0u8; 24])].concat()));
    let mut cell_block = rec20(b"CELL", cell_id, 0, &sub(b"EDID", b"H1Cell\0"));
    cell_block.extend(grup(cell_id.to_le_bytes(), 6, &grup(cell_id.to_le_bytes(), 9, &refs)));
    base_bytes.extend(grup(*b"CELL", 0, &cell_block));

    let plugins = [Plugin::parse(&base_bytes, "H1Base.esm".into()).unwrap()];
    let lo = LoadOrder::new(&plugins).unwrap();
    let mut script = nvf_play::script::ScriptState::over_plugins(&plugins);
    let rt = script.rt.as_mut().unwrap();
    let mut sim_world = SimWorld::new(rt.game.world.forms, rt.game.world.placed, SimConfig::default());
    let game = &mut rt.game;
    let mut reported = BTreeSet::new();

    // (a) Unowned/public horse: legal, 0 bounty even with witness, never added to owned_horses.
    game.detection.pairs.insert(
        (FormId(witness_ref), FormId::PLAYER_REF),
        (
            fnv_game::detection::Detection {
                band: fnv_game::detection::Band::Detected,
                ..Default::default()
            },
            game.time,
        ),
    );
    assert!(!game.crime_witnesses().is_empty(), "placed witness ACHR must be detected as a live witness");
    let pub_acc = resolve_horse_mount_access(game, &sim_world, Some(&lo), FormId(ref_public));
    assert_eq!(pub_acc, HorseMountAccess::Public);
    assert!(pub_acc.is_authorized());
    let mut pub_hs = HorseState::from_def(&HorseDef { form_id: FormId(ref_public), name: "Public".into(), speed_mult: 1.0 }, 200.0, false, false);
    assert!(try_mount_horse(game, &mut pub_hs));
    assert!(!game.oblivion_scripts.owned_horses.contains(&FormId(ref_public)));
    assert_eq!(report_horse_theft_if_witnessed(game, FormId(ref_public), pub_acc, &mut reported), 0);
    assert_eq!(game.oblivion_scripts.crime_gold, 0);

    // (b) Faction-rank authorized horse: legal, 0 bounty, NOT promoted to owned_horses.
    game.extra
        .entry(FormId::PLAYER_REF)
        .or_default()
        .factions
        .insert(FormId(fact_id), 2);
    let fac_acc = resolve_horse_mount_access(game, &sim_world, Some(&lo), FormId(ref_faction));
    assert_eq!(fac_acc, HorseMountAccess::FactionAuthorized(FormId(fact_id)));
    assert!(fac_acc.is_authorized());
    let mut fac_hs = HorseState::from_def(&HorseDef { form_id: FormId(ref_faction), name: "Faction".into(), speed_mult: 1.0 }, 200.0, false, false);
    assert!(try_mount_horse(game, &mut fac_hs));
    assert!(!game.oblivion_scripts.owned_horses.contains(&FormId(ref_faction)));
    assert_eq!(report_horse_theft_if_witnessed(game, FormId(ref_faction), fac_acc, &mut reported), 0);
    assert_eq!(game.oblivion_scripts.crime_gold, 0);

    // (c) Foreign-owned horse: unwitnessed = 0 bounty and NOT recorded in reported set.
    game.detection.pairs.clear();
    let for_acc = resolve_horse_mount_access(game, &sim_world, Some(&lo), FormId(ref_foreign));
    assert_eq!(for_acc, HorseMountAccess::ForeignOwned(FormId(owner_a)));
    assert_eq!(report_horse_theft_if_witnessed(game, FormId(ref_foreign), for_acc, &mut reported), 0);
    assert_eq!(game.oblivion_scripts.crime_gold, 0);
    assert!(
        !reported.contains(&(FormId(ref_foreign), FormId(owner_a))),
        "unwitnessed attempt must NOT be recorded in reported_horse_thefts"
    );
    game.detection.pairs.insert(
        (FormId(witness_ref), FormId::PLAYER_REF),
        (
            fnv_game::detection::Detection {
                band: fnv_game::detection::Band::Detected,
                ..Default::default()
            },
            game.time,
        ),
    );
    assert_eq!(report_horse_theft_if_witnessed(game, FormId(ref_foreign), for_acc, &mut reported), 375);
    assert_eq!(game.oblivion_scripts.crime_gold, 375);
    assert!(reported.contains(&(FormId(ref_foreign), FormId(owner_a))));

    // (d) Repeated dismount/remount on same foreign-owned horse charges 0 additional bounty.
    assert!(fnv_game::oblivion_living_world::try_mount_horse(game, &mut pub_hs));
    let _ = fnv_game::oblivion_living_world::try_dismount_horse(game, &mut pub_hs);
    assert_eq!(report_horse_theft_if_witnessed(game, FormId(ref_foreign), for_acc, &mut reported), 0);
    assert_eq!(game.oblivion_scripts.crime_gold, 375);

    // (e) A -> B -> A owner cycle on the same horse charges exactly twice (A once, B once, A again = 0).
    game.oblivion_scripts.owned_horses.insert(FormId(ref_foreign));
    sim_world.get(FormId(ref_foreign)).unwrap().extra.owner = Some(FormId(owner_b));
    let changed_acc = resolve_horse_mount_access(game, &sim_world, Some(&lo), FormId(ref_foreign));
    assert_eq!(changed_acc, HorseMountAccess::ForeignOwned(FormId(owner_b)));
    assert_eq!(report_horse_theft_if_witnessed(game, FormId(ref_foreign), changed_acc, &mut reported), 375);
    assert_eq!(game.oblivion_scripts.crime_gold, 750);
    // Cycle back to owner A on the same horse: must charge 0.
    sim_world.get(FormId(ref_foreign)).unwrap().extra.owner = Some(FormId(owner_a));
    let back_to_a = resolve_horse_mount_access(game, &sim_world, Some(&lo), FormId(ref_foreign));
    assert_eq!(back_to_a, HorseMountAccess::ForeignOwned(FormId(owner_a)));
    assert_eq!(report_horse_theft_if_witnessed(game, FormId(ref_foreign), back_to_a, &mut reported), 0);
    assert_eq!(game.oblivion_scripts.crime_gold, 750);

    // (e2) A second distinct horse owned by owner A still charges once.
    let horse2_acc = resolve_horse_mount_access(game, &sim_world, Some(&lo), FormId(ref_foreign_2));
    assert_eq!(horse2_acc, HorseMountAccess::ForeignOwned(FormId(owner_a)));
    assert_eq!(report_horse_theft_if_witnessed(game, FormId(ref_foreign_2), horse2_acc, &mut reported), 375);
    assert_eq!(game.oblivion_scripts.crime_gold, 1125);
    assert_eq!(report_horse_theft_if_witnessed(game, FormId(ref_foreign_2), horse2_acc, &mut reported), 0);
    assert_eq!(game.oblivion_scripts.crime_gold, 1125);

    // (e3) Snapshot/hydrate round-trip preserves reported_horse_thefts; reset clears it.
    {
        let mut h_src = OblivionHorseMountState::default();
        h_src.reported_horse_thefts = reported.clone();
        let snap = snapshot_oblivion_world_caches(
            &h_src,
            &OblivionLeveledWorldState::default(),
            &OblivionInteractablesState::default(),
            &OblivionStealthState::default(),
        );
        let mut h_dst = OblivionHorseMountState::default();
        let mut l_dst = OblivionLeveledWorldState::default();
        let mut i_dst = OblivionInteractablesState::default();
        let mut s_dst = OblivionStealthState::default();
        hydrate_oblivion_world_caches(&snap, &mut h_dst, &mut l_dst, &mut i_dst, &mut s_dst);
        assert_eq!(h_dst.reported_horse_thefts, reported);
        assert_eq!(report_horse_theft_if_witnessed(game, FormId(ref_foreign), back_to_a, &mut h_dst.reported_horse_thefts), 0);
        assert_eq!(report_horse_theft_if_witnessed(game, FormId(ref_foreign_2), horse2_acc, &mut h_dst.reported_horse_thefts), 0);
        reset_oblivion_world_caches(&mut h_dst, &mut l_dst, &mut i_dst, &mut s_dst);
        assert!(h_dst.reported_horse_thefts.is_empty());
    }

    // (e4) Stale stand-in world vs live sim.world witness & runtime GMST override via with_world.
    {
        let mut live_sim = nvf_play::sim::SimState {
            forms: rt.game.world.forms,
            refs: rt.game.world.placed,
            world: SimWorld::new(rt.game.world.forms, rt.game.world.placed, SimConfig::default()),
        };
        let mut hs_tmp = HorseState::from_def(
            &HorseDef { form_id: FormId(ref_foreign), name: "Foreign".into(), speed_mult: 1.0 },
            200.0,
            false,
            false,
        );
        // Stand-in world has witness present, live sim.world has witness disabled -> 0 bounty, not recorded.
        let mut live_reported = BTreeSet::new();
        rt.game.world.set_enabled(FormId(witness_ref), true).unwrap();
        live_sim.world.set_enabled(FormId(witness_ref), false).unwrap();
        let (ok, added) = try_mount_horse_and_report_theft(
            rt,
            Some(&mut live_sim),
            FormId(ref_foreign),
            HorseMountAccess::ForeignOwned(FormId(owner_a)),
            &mut hs_tmp,
            &mut live_reported,
        );
        assert!(ok);
        assert_eq!(added, 0, "witness disabled in live sim.world must NOT charge bounty");
        assert!(live_reported.is_empty(), "disabled-witness attempt must NOT be recorded");

        // Inverse: stand-in world has witness disabled, live sim.world has witness enabled -> charges 375!
        rt.game.world.set_enabled(FormId(witness_ref), false).unwrap();
        live_sim.world.set_enabled(FormId(witness_ref), true).unwrap();
        let (ok2, added2) = try_mount_horse_and_report_theft(
            rt,
            Some(&mut live_sim),
            FormId(ref_foreign),
            HorseMountAccess::ForeignOwned(FormId(owner_a)),
            &mut hs_tmp,
            &mut live_reported,
        );
        assert!(ok2);
        assert_eq!(added2, 375, "witness enabled in live sim.world MUST charge bounty");
        assert!(live_reported.contains(&(FormId(ref_foreign), FormId(owner_a))));

        // Runtime iCrimeGoldStealHorse = 0 override in live sim.world suppresses charge.
        live_sim
            .world
            .change_setting("iCrimeGoldStealHorse", fnv_sim::settings::Setting::Int(0))
            .expect("override iCrimeGoldStealHorse");
        let before_gold = rt.game.oblivion_scripts.crime_gold;
        let (ok3, added3) = try_mount_horse_and_report_theft(
            rt,
            Some(&mut live_sim),
            FormId(ref_foreign_2),
            HorseMountAccess::ForeignOwned(FormId(owner_b)),
            &mut hs_tmp,
            &mut live_reported,
        );
        assert!(ok3);
        assert_eq!(added3, 0, "runtime iCrimeGoldStealHorse=0 override must suppress charge");
        assert_eq!(rt.game.oblivion_scripts.crime_gold, before_gold);
    }

    let game = &mut rt.game;

    // (f) REFR-to-CREA ownership, deleted record, and availability revalidation.
    assert!(is_horse_player_owned(Some(&lo), FormId(ref_refr_horse), false, None));
    assert_eq!(
        resolve_horse_mount_access(game, &sim_world, Some(&lo), FormId(ref_refr_horse)),
        HorseMountAccess::PlayerOwned
    );
    assert_eq!(
        resolve_horse_mount_access(game, &sim_world, Some(&lo), FormId(ref_deleted)),
        HorseMountAccess::Deleted
    );
    assert!(is_horse_mount_still_available(game, &sim_world, Some(&lo), FormId(ref_public), true));
    assert!(!is_horse_mount_still_available(game, &sim_world, Some(&lo), FormId(ref_deleted), true));
    assert!(!is_horse_mount_still_available(game, &sim_world, Some(&lo), FormId(ref_public), false));
    game.extra.entry(FormId(ref_public)).or_default().dead = true;
    assert!(!is_horse_mount_still_available(game, &sim_world, Some(&lo), FormId(ref_public), true));
}

#[test]
fn h1_h2_combined_producer_to_consumer_disable_and_owner_change_scripts() {
    use fnv_esm::{LoadOrder, Plugin};
    use fnv_game::oblivion_living_world::HorseState;
    use fnv_game::oblivion_systems::HorseDef;
    use fnv_sim::world::{SimConfig, World as SimWorld};
    use fnv_sim::FormId;

    fn sub(sig: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(6 + data.len());
        out.extend_from_slice(sig);
        out.extend_from_slice(&(data.len() as u16).to_le_bytes());
        out.extend_from_slice(data);
        out
    }
    fn rec20(sig: &[u8; 4], id: u32, flags: u32, body: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(20 + body.len());
        out.extend_from_slice(sig);
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend_from_slice(&flags.to_le_bytes());
        out.extend_from_slice(&id.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(body);
        out
    }
    fn grup(label: [u8; 4], kind: u32, payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(20 + payload.len());
        out.extend_from_slice(b"GRUP");
        out.extend_from_slice(&((20 + payload.len()) as u32).to_le_bytes());
        out.extend_from_slice(&label);
        out.extend_from_slice(&kind.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(payload);
        out
    }

    let owner_a = 0x0003_2201u32;
    let witness_npc = 0x0003_2202u32;
    let cell_id = 0x0003_2301u32;
    let scpt_disable = 0x0003_2401u32;
    let scpt_foreign_own = 0x0003_2402u32;
    let scpt_player_own = 0x0003_2403u32;
    let base_disable = 0x0003_2501u32;
    let base_foreign_own = 0x0003_2502u32;
    let base_player_own = 0x0003_2503u32;
    let ref_disable = 0x0003_2601u32;
    let ref_foreign_own = 0x0003_2602u32;
    let ref_player_own = 0x0003_2603u32;
    let witness_ref = 0x0003_2604u32;

    let repo_root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap();
    let fn_table = fnv_script::FunctionTable::load(&repo_root.join("schemas/script/functions.json"))
        .expect("function table");

    struct OwnerEnv(u32);
    impl fnv_script::compile::Env for OwnerEnv {
        fn form(&self, name: &str) -> Option<fnv_script::compile::FormInfo> {
            name.eq_ignore_ascii_case("SynthNewOwner")
                .then_some(fnv_script::compile::FormInfo {
                    form: self.0,
                    sig: *b"NPC_",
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

    let compile_script = |id: u32, edid: &str, src: &str| -> Vec<u8> {
        let compiled = fnv_script::compile::compile(src, &fn_table, &OwnerEnv(owner_a), None);
        assert!(compiled.errors().next().is_none(), "{:?}", compiled.diags);
        let mut schr = [0u8; 20];
        schr[4..8].copy_from_slice(&(compiled.refs.len() as u32).to_le_bytes());
        schr[8..12].copy_from_slice(&(compiled.bytes.len() as u32).to_le_bytes());
        schr[12..16].copy_from_slice(&(compiled.variables.len() as u32).to_le_bytes());
        let mut ez = edid.as_bytes().to_vec();
        ez.push(0);
        let mut body = Vec::new();
        body.extend(sub(b"EDID", &ez));
        body.extend(sub(b"SCHR", &schr));
        body.extend(sub(b"SCDA", &compiled.bytes));
        body.extend(sub(b"SCTX", src.as_bytes()));
        for r in &compiled.refs {
            match r {
                fnv_script::unit::RefSlot::Form(f) | fnv_script::unit::RefSlot::Unmapped(f) => {
                    body.extend(sub(b"SCRO", &f.to_le_bytes()));
                }
                fnv_script::unit::RefSlot::Local(v) => {
                    body.extend(sub(b"SCRV", &v.to_le_bytes()));
                }
            }
        }
        rec20(b"SCPT", id, 0, &body)
    };

    let make_horse_crea = |id: u32, edid: &str, script: u32| -> Vec<u8> {
        let mut crea_data = vec![0u8; 17];
        crea_data[0] = fnv_sim::forms::TES4_CREATURE_TYPE_HORSE;
        let mut ez = edid.as_bytes().to_vec();
        ez.push(0);
        let mut body = Vec::new();
        body.extend(sub(b"EDID", &ez));
        body.extend(sub(b"FULL", b"Steed\0"));
        body.extend(sub(b"SCRI", &script.to_le_bytes()));
        body.extend(sub(b"DATA", &crea_data));
        rec20(b"CREA", id, 0, &body)
    };
    let make_acre = |id: u32, base: u32| -> Vec<u8> {
        let mut body = Vec::new();
        body.extend(sub(b"NAME", &base.to_le_bytes()));
        body.extend(sub(b"DATA", &[0u8; 24]));
        rec20(b"ACRE", id, 0, &body)
    };

    let mut hedr = [0u8; 12];
    hedr[..4].copy_from_slice(&1.0f32.to_le_bytes());
    let mut bytes = rec20(b"TES4", 0, 0, &sub(b"HEDR", &hedr));
    bytes.extend(grup(
        *b"GMST",
        0,
        &rec20(
            b"GMST",
            0x0003_2099,
            0,
            &[sub(b"EDID", b"iCrimeGoldStealHorse\0"), sub(b"DATA", &375i32.to_le_bytes())].concat(),
        ),
    ));
    bytes.extend(grup(
        *b"NPC_",
        0,
        &[
            rec20(b"NPC_", owner_a, 0, &sub(b"EDID", b"SynthNewOwner\0")),
            rec20(b"NPC_", witness_npc, 0, &sub(b"EDID", b"SynthWitness\0")),
        ]
        .concat(),
    ));
    bytes.extend(grup(
        *b"SCPT",
        0,
        &[
            compile_script(
                scpt_disable,
                "ScptDisableHorse",
                "scn ScptDisableHorse\nBegin OnActivate\n  Disable\n  Activate\nEnd\n",
            ),
            compile_script(
                scpt_foreign_own,
                "ScptForeignOwnHorse",
                "scn ScptForeignOwnHorse\nBegin OnActivate\n  SetOwnership SynthNewOwner\n  Activate\nEnd\n",
            ),
            compile_script(
                scpt_player_own,
                "ScptPlayerOwnHorse",
                "scn ScptPlayerOwnHorse\nBegin OnActivate\n  SetOwnership\n  Activate\nEnd\n",
            ),
        ]
        .concat(),
    ));
    bytes.extend(grup(
        *b"CREA",
        0,
        &[
            make_horse_crea(base_disable, "HDis", scpt_disable),
            make_horse_crea(base_foreign_own, "HFor", scpt_foreign_own),
            make_horse_crea(base_player_own, "HPla", scpt_player_own),
        ]
        .concat(),
    ));
    let mut refs = Vec::new();
    refs.extend(make_acre(ref_disable, base_disable));
    refs.extend(make_acre(ref_foreign_own, base_foreign_own));
    refs.extend(make_acre(ref_player_own, base_player_own));
    refs.extend(rec20(
        b"ACHR",
        witness_ref,
        0,
        &[sub(b"NAME", &witness_npc.to_le_bytes()), sub(b"DATA", &[0u8; 24])].concat(),
    ));
    let mut cell_block = rec20(b"CELL", cell_id, 0, &sub(b"EDID", b"CombinedStable\0"));
    cell_block.extend(grup(cell_id.to_le_bytes(), 6, &grup(cell_id.to_le_bytes(), 9, &refs)));
    bytes.extend(grup(*b"CELL", 0, &cell_block));

    let prev = nvf_assets::data::oblivion_game();
    nvf_assets::data::set_oblivion_game(true);

    let plugins = [Plugin::parse(&bytes, "SynthCombined.esm".into()).unwrap()];
    let lo = LoadOrder::new(&plugins).unwrap();
    let mut script = nvf_play::script::ScriptState::over_plugins(&plugins);
    let mut sim = {
        let rt = script.rt.as_ref().unwrap();
        nvf_play::sim::SimState {
            forms: rt.game.world.forms,
            refs: rt.game.world.placed,
            world: SimWorld::new(rt.game.world.forms, rt.game.world.placed, SimConfig::default()),
        }
    };
    {
        let rt = script.rt.as_mut().unwrap();
        rt.game.detection.pairs.insert(
            (FormId(witness_ref), FormId::PLAYER_REF),
            (
                fnv_game::detection::Detection {
                    band: fnv_game::detection::Band::Detected,
                    ..Default::default()
                },
                rt.game.time,
            ),
        );
    }
    let mut reported = BTreeSet::new();

    let run_pair = |script: &mut nvf_play::script::ScriptState,
                    sim: &mut nvf_play::sim::SimState,
                    reported: &mut BTreeSet<(FormId, FormId)>,
                    horse_ref: u32|
     -> (Result<bool, String>, Option<u32>, usize, i32, i32) {
        let delegated = nvf_play::script::script_activate_horse(Some(script), sim, horse_ref)
            .expect("scripted horse");
        let rt = script.rt.as_mut().unwrap();
        let fid = FormId(horse_ref);
        let base_fid = sim.base_of(horse_ref).unwrap();
        let is_horse = nvf_play::activate::is_oblivion_horse_base(sim, base_fid);
        let avail = is_horse_mount_still_available(&rt.game, &sim.world, Some(&lo), fid, is_horse);
        if delegated != Ok(true) || !avail {
            let witnesses = nvf_play::script::with_world(rt, sim, |rt| rt.game.crime_witnesses().len());
            return (delegated, None, witnesses, 0, rt.game.oblivion_scripts.crime_gold);
        }
        let access = resolve_horse_mount_access(&rt.game, &sim.world, Some(&lo), fid);
        let mut hs = HorseState::from_def(
            &HorseDef { form_id: fid, name: "Steed".into(), speed_mult: 1.0 },
            200.0,
            access == HorseMountAccess::PlayerOwned,
            false,
        );
        let witnesses = nvf_play::script::with_world(rt, sim, |rt| rt.game.crime_witnesses().len());
        let (ok, added) = try_mount_horse_and_report_theft(rt, Some(sim), fid, access, &mut hs, reported);
        let mounted = if ok { rt.game.other.drivables.horses.mounted.map(|f| f.0) } else { None };
        (delegated, mounted, witnesses, added, rt.game.oblivion_scripts.crime_gold)
    };

    // (1) Disabling OnActivate script: horse is disabled, blocked, not mounted, 0 bounty, nothing recorded.
    let (d1, m1, _w1, added1, gold1) = run_pair(&mut script, &mut sim, &mut reported, ref_disable);
    assert!(d1.is_ok(), "disabling OnActivate script must not error: {d1:?}");
    assert!(!sim.world.present_or(FormId(ref_disable), true), "OnActivate Disable must disable horse in live sim.world");
    assert!(
        !is_horse_mount_still_available(
            &script.rt.as_ref().unwrap().game,
            &sim.world,
            Some(&lo),
            FormId(ref_disable),
            true,
        ),
        "disabled horse must fail post-script availability revalidation"
    );
    assert_eq!(m1, None, "disabled horse must not mount");
    assert_eq!(added1, 0);
    assert_eq!(gold1, 0);
    assert!(reported.is_empty());

    // (2) Foreign-owner-changing OnActivate script: mounted exact ref, 1 live witness, +375 bounty once.
    let (d2, m2, w2, added2, gold2) = run_pair(&mut script, &mut sim, &mut reported, ref_foreign_own);
    assert_eq!(d2, Ok(true), "owner-changing script must delegate Activate");
    assert_eq!(m2, Some(ref_foreign_own), "must mount the exact activated horse ref");
    assert_eq!(w2, 1, "exactly one live witness must observe the theft");
    assert_eq!(added2, 375);
    assert_eq!(gold2, 375);
    assert!(reported.contains(&(FormId(ref_foreign_own), FormId(owner_a))));

    // (3) Player-granting OnActivate script: mounted exact ref, 0 additional bounty.
    let (d3, m3, w3, added3, gold3) = run_pair(&mut script, &mut sim, &mut reported, ref_player_own);
    assert_eq!(d3, Ok(true), "player-granting script must delegate Activate");
    assert_eq!(m3, Some(ref_player_own));
    assert_eq!(w3, 1);
    assert_eq!(added3, 0);
    assert_eq!(gold3, 375);

    nvf_assets::data::set_oblivion_game(prev);
}

#[cfg(test)]
mod w10_lvlc_tests {
    use super::*;

    #[test]
    fn w10_lvlc_level1_excludes_high_level_creatures() {
        use fnv_oblivion::living_world::{LeveledEntry, LeveledListFlags};

        let low_crea = FormId(0x0001_0001);
        let high_crea = FormId(0x0001_000C);
        let nested_high_list = FormId(0x0002_0002);
        let root_list = FormId(0x0002_0001);

        let nested_def = LeveledListDef {
            form_id: nested_high_list,
            kind: LeveledListKind::Creature,
            chance_none: 0,
            flags: LeveledListFlags::CALC_ALL_LEVELS,
            entries: vec![LeveledEntry {
                level: 12,
                form_id: high_crea,
                count: 1,
            }],
        };
        let root_def = LeveledListDef {
            form_id: root_list,
            kind: LeveledListKind::Creature,
            chance_none: 0,
            flags: LeveledListFlags::CALC_ALL_LEVELS,
            entries: vec![
                LeveledEntry {
                    level: 1,
                    form_id: low_crea,
                    count: 1,
                },
                LeveledEntry {
                    level: 12,
                    form_id: nested_high_list,
                    count: 1,
                },
            ],
        };

        let mut lists = BTreeMap::new();
        lists.insert(nested_high_list, nested_def.clone());
        lists.insert(root_list, root_def.clone());

        // Positive control: Level-1 player strictly excludes Level-12 entries across 64 seeds.
        for seed in 0..64u64 {
            let picks = resolve_leveled_list_recursive(&lists, &root_def, 1, seed);
            assert_eq!(
                picks,
                vec![(low_crea, 1)],
                "Level-1 player must resolve only Level-1 creature entry (seed={seed})"
            );
        }

        // Negative control: Level-12 player can resolve the nested Level-12 creature entry.
        let saw_high = (0..64u64).any(|seed| {
            resolve_leveled_list_recursive(&lists, &root_def, 12, seed)
                .iter()
                .any(|&(fid, _)| fid == high_crea)
        });
        assert!(saw_high, "Level-12 player must be able to resolve Level-12 nested LVLC entry");

        // Edge case: when all entries exceed player_level, return empty without fabricating a spawn.
        assert!(
            resolve_leveled_list_recursive(&lists, &nested_def, 1, 42).is_empty(),
            "LVLC with all entries above player_level must return empty"
        );
    }

    #[test]
    fn w10_r2_authoritative_lvlc_cache_matches_across_consumers_and_respawn() {
        use fnv_esm::{LoadOrder, Plugin};
        use fnv_oblivion::living_world::LeveledListFlags;

        fn push_sub(buf: &mut Vec<u8>, sig: &[u8; 4], data: &[u8]) {
            buf.extend_from_slice(sig);
            buf.extend_from_slice(&(data.len() as u16).to_le_bytes());
            buf.extend_from_slice(data);
        }
        fn push_rec(buf: &mut Vec<u8>, sig: &[u8; 4], flags: u32, form_id: u32, payload: &[u8]) {
            buf.extend_from_slice(sig);
            buf.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            buf.extend_from_slice(&flags.to_le_bytes());
            buf.extend_from_slice(&form_id.to_le_bytes());
            buf.extend_from_slice(&0u32.to_le_bytes());
            buf.extend_from_slice(payload);
        }
        fn mk_tes4_header(master: Option<&str>, rec_count: i32) -> Vec<u8> {
            let mut hpay = Vec::new();
            let mut hedr = Vec::new();
            hedr.extend_from_slice(&1.0f32.to_le_bytes());
            hedr.extend_from_slice(&rec_count.to_le_bytes());
            hedr.extend_from_slice(&0x800u32.to_le_bytes());
            push_sub(&mut hpay, b"HEDR", &hedr);
            if let Some(m) = master {
                let mut mast = m.as_bytes().to_vec();
                mast.push(0);
                push_sub(&mut hpay, b"MAST", &mast);
                push_sub(&mut hpay, b"DATA", &0u64.to_le_bytes());
            }
            let mut bytes = Vec::new();
            let flags = if master.is_none() { 1u32 } else { 0u32 };
            push_rec(&mut bytes, b"TES4", flags, 0, &hpay);
            bytes
        }
        fn push_crea(buf: &mut Vec<u8>, form_id: u32, edid: &str) {
            let mut pay = Vec::new();
            let mut e = edid.as_bytes().to_vec();
            e.push(0);
            push_sub(&mut pay, b"EDID", &e);
            push_rec(buf, b"CREA", 0, form_id, &pay);
        }
        fn push_lvlc(
            buf: &mut Vec<u8>,
            form_id: u32,
            rec_flags: u32,
            chance_none: u8,
            lvlf: u8,
            entries: &[(u16, u32, u16)],
        ) {
            let mut pay = Vec::new();
            push_sub(&mut pay, b"LVLD", &[chance_none]);
            push_sub(&mut pay, b"LVLF", &[lvlf]);
            for &(level, target, count) in entries {
                let mut lvlo = [0u8; 12];
                lvlo[0..2].copy_from_slice(&level.to_le_bytes());
                lvlo[4..8].copy_from_slice(&target.to_le_bytes());
                lvlo[8..10].copy_from_slice(&count.to_le_bytes());
                push_sub(&mut pay, b"LVLO", &lvlo);
            }
            push_rec(buf, b"LVLC", rec_flags, form_id, &pay);
        }

        let crea_a = FormId(0x0001_1001);
        let crea_b = FormId(0x0001_1002);
        let crea_nested = FormId(0x0001_1003);
        let list_multi = FormId(0x0002_1001);
        let list_chance_none = FormId(0x0002_1002);
        let list_nested_leaf = FormId(0x0002_1003);
        let list_nested_root = FormId(0x0002_1004);
        let list_root_deleted = FormId(0x0002_1005);
        let list_nested_deleted_leaf = FormId(0x0002_1006);
        let list_nested_deleted_root = FormId(0x0002_1007);
        let cell_id = 0x0003_0001u32;
        let ref_multi = FormId(0x0004_0001);
        let ref_none = FormId(0x0004_0002);
        let ref_nested = FormId(0x0004_0003);
        let ref_root_del = FormId(0x0004_0004);
        let ref_nested_del = FormId(0x0004_0005);

        // Plugin 0: Master defining creatures + leveled lists.
        let mut master_bytes = mk_tes4_header(None, 10);
        push_crea(&mut master_bytes, crea_a.0, "SynthCreaA");
        push_crea(&mut master_bytes, crea_b.0, "SynthCreaB");
        push_crea(&mut master_bytes, crea_nested.0, "SynthCreaNested");
        push_lvlc(
            &mut master_bytes,
            list_multi.0,
            0,
            0,
            LeveledListFlags::CALC_ALL_LEVELS,
            &[(1, crea_a.0, 1), (1, crea_b.0, 1)],
        );
        push_lvlc(
            &mut master_bytes,
            list_chance_none.0,
            0,
            100,
            0,
            &[(1, crea_a.0, 1)],
        );
        push_lvlc(
            &mut master_bytes,
            list_nested_leaf.0,
            0,
            0,
            0,
            &[(1, crea_nested.0, 1)],
        );
        push_lvlc(
            &mut master_bytes,
            list_nested_root.0,
            0,
            0,
            0,
            &[(1, list_nested_leaf.0, 1)],
        );
        push_lvlc(
            &mut master_bytes,
            list_root_deleted.0,
            0,
            0,
            0,
            &[(1, crea_a.0, 1)],
        );
        push_lvlc(
            &mut master_bytes,
            list_nested_deleted_leaf.0,
            0,
            0,
            0,
            &[(1, crea_nested.0, 1)],
        );
        push_lvlc(
            &mut master_bytes,
            list_nested_deleted_root.0,
            0,
            0,
            0,
            &[(1, list_nested_deleted_leaf.0, 1)],
        );

        // Plugin 1: Winning override marking BOTH root and nested-child LVLCs DELETED
        // even while retaining LVLO subrecords!
        let mut override_bytes = mk_tes4_header(Some("SynthMaster.esm"), 2);
        push_lvlc(
            &mut override_bytes,
            list_root_deleted.0,
            fnv_esm::raw::record_flags::DELETED,
            0,
            0,
            &[(1, crea_a.0, 1)],
        );
        push_lvlc(
            &mut override_bytes,
            list_nested_deleted_leaf.0,
            fnv_esm::raw::record_flags::DELETED,
            0,
            0,
            &[(1, crea_nested.0, 1)],
        );

        let plugins = [
            Plugin::parse(&master_bytes, "SynthMaster.esm".into()).expect("parse master"),
            Plugin::parse(&override_bytes, "SynthOverride.esp".into()).expect("parse override"),
        ];
        let lo = LoadOrder::new(&plugins).expect("build load order");
        let mut state = OblivionLeveledWorldState::default();

        // (a) Production resolver: multiple eligible entries return exact same FormId across both consumers.
        let pick_consumer_1 =
            state.resolve_or_get_authoritative_lvlc(&lo, cell_id, ref_multi, list_multi, 1);
        let pick_consumer_2 =
            state.resolve_or_get_authoritative_lvlc(&lo, cell_id, ref_multi, list_multi, 1);
        assert!(pick_consumer_1 == Some(crea_a) || pick_consumer_1 == Some(crea_b));
        assert_eq!(pick_consumer_1, pick_consumer_2);
        assert!(state.is_lvlc_spawn_ref(ref_multi));

        // (b) chance_none = 100%: authoritative None cached; lvlc_spawn_refs stays empty for it.
        assert_eq!(
            state.resolve_or_get_authoritative_lvlc(&lo, cell_id, ref_none, list_chance_none, 1),
            None
        );
        assert_eq!(state.authoritative_lvlc.get(&(cell_id, ref_none)), Some(&None));
        assert!(!state.is_lvlc_spawn_ref(ref_none));

        // (c) Nested LVLC -> LVLC -> CREA resolves authoritatively through LoadOrder.
        assert_eq!(
            state.resolve_or_get_authoritative_lvlc(&lo, cell_id, ref_nested, list_nested_root, 1),
            Some(crea_nested)
        );
        assert!(state.is_lvlc_spawn_ref(ref_nested));

        // (d) Winning DELETED override on root LVLC (retaining LVLO bytes) fails closed -> None.
        assert_eq!(
            state.resolve_or_get_authoritative_lvlc(&lo, cell_id, ref_root_del, list_root_deleted, 1),
            None,
            "deleted winning root LVLC must never resolve even if LVLO bytes remain"
        );
        assert!(!state.is_lvlc_spawn_ref(ref_root_del));

        // (e) Winning DELETED override on nested child LVLC fails closed -> None.
        assert_eq!(
            state.resolve_or_get_authoritative_lvlc(
                &lo,
                cell_id,
                ref_nested_del,
                list_nested_deleted_root,
                1
            ),
            None,
            "deleted winning nested child LVLC must fail closed"
        );
        assert!(!state.is_lvlc_spawn_ref(ref_nested_del));

        // (f) 73h cell respawn invalidates authoritative cache and lvlc_spawn_refs cleanly.
        let cell_refs: std::collections::BTreeSet<u32> = [
            ref_multi.0,
            ref_none.0,
            ref_nested.0,
            ref_root_del.0,
            ref_nested_del.0,
        ]
        .into_iter()
        .collect();
        state.invalidate_cell_respawn(cell_id, Some(&cell_refs));
        assert!(state.authoritative_lvlc.is_empty());
        assert!(!state.is_lvlc_spawn_ref(ref_multi));
        assert!(!state.is_lvlc_spawn_ref(ref_nested));
    }

    #[test]
    fn w10_r2_nested_high_count_leveled_list_is_bounded() {
        use fnv_oblivion::living_world::LeveledEntry;

        let leaf_crea = FormId(0x0001_9999);
        let l4 = FormId(0x0002_9004);
        let l3 = FormId(0x0002_9003);
        let l2 = FormId(0x0002_9002);
        let l1 = FormId(0x0002_9001);

        let mk_chain = |id: FormId, target: FormId| LeveledListDef {
            form_id: id,
            kind: LeveledListKind::Creature,
            chance_none: 0,
            flags: 0,
            entries: vec![LeveledEntry {
                level: 1,
                form_id: target,
                count: 100,
            }],
        };

        // 4-level acyclic chain with count=100 at every level (naive 100^4 = 100,000,000 expansions).
        let mut lists = BTreeMap::new();
        lists.insert(l4, mk_chain(l4, leaf_crea));
        lists.insert(l3, mk_chain(l3, l4));
        lists.insert(l2, mk_chain(l2, l3));
        let root = mk_chain(l1, l2);
        lists.insert(l1, root.clone());

        let outputs = resolve_leveled_list_recursive(&lists, &root, 1, 0xDEAD_BEEF);
        assert!(
            !outputs.is_empty() && outputs.len() <= MAX_LEVELED_LIST_OUTPUTS,
            "bounded recursive expansion must terminate promptly with <= {MAX_LEVELED_LIST_OUTPUTS} outputs, got {}",
            outputs.len()
        );
        assert!(outputs.iter().all(|&(fid, _)| fid == leaf_crea));
    }
}
