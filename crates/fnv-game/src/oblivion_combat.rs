//! Thin `Game::is_oblivion()`-gated combat XP and RPG integration layer.
//!
//! Pure Oblivion combat math (fatigue-scaled melee, directional power attacks,
//! block/recoil, bow draw tension, arrow ballistics, 0–85% Armor Rating,
//! durability degradation, repair hammers, and combat AI decisions) lives in
//! `fnv_combat::oblivion`. This module connects those combat actions to
//! [`Game::player`] (`OblivionCharacterState`) without modifying FNV/TTW.

use crate::game::Game;
use crate::oblivion_rpg::OblivionSkill;

/// Default base use-XP values per successful action (canonical `Oblivion.esm` `SKIL` scales).
pub const XP_BLADE_HIT: f32 = 0.5;
pub const XP_BLUNT_HIT: f32 = 0.5;
pub const XP_HAND_TO_HAND_HIT: f32 = 0.6;
pub const XP_BLOCK_HIT: f32 = 1.25;
pub const XP_MARKSMAN_HIT: f32 = 0.8;
pub const XP_HEAVY_ARMOR_HIT: f32 = 1.25;
pub const XP_LIGHT_ARMOR_HIT: f32 = 1.5;
pub const XP_ARMORER_REPAIR: f32 = 1.5;

/// Awards use-based XP to an Oblivion combat or smithing skill.
///
/// Strictly a no-op returning `0` when `!game.is_oblivion()` or when
/// `game.player.oblivion` is `None`.
pub fn award_combat_skill_xp(game: &mut Game<'_>, skill: OblivionSkill, amount: f32) -> u8 {
    if !game.is_oblivion() || amount <= 0.0 || !amount.is_finite() {
        return 0;
    }
    let Some(state) = game.player.oblivion.as_mut() else {
        return 0;
    };
    state.add_skill_xp(skill, amount)
}

/// Records XP for a successful melee or unarmed strike.
pub fn record_melee_hit_xp(game: &mut Game<'_>, skill: OblivionSkill) -> u8 {
    let xp = match skill {
        OblivionSkill::Blade => XP_BLADE_HIT,
        OblivionSkill::Blunt => XP_BLUNT_HIT,
        OblivionSkill::HandToHand => XP_HAND_TO_HAND_HIT,
        _ => return 0,
    };
    award_combat_skill_xp(game, skill, xp)
}

/// Records XP for successfully blocking an incoming blow.
pub fn record_block_xp(game: &mut Game<'_>) -> u8 {
    award_combat_skill_xp(game, OblivionSkill::Block, XP_BLOCK_HIT)
}

/// Records XP for landing a Marksman arrow hit.
pub fn record_marksman_hit_xp(game: &mut Game<'_>) -> u8 {
    award_combat_skill_xp(game, OblivionSkill::Marksman, XP_MARKSMAN_HIT)
}

/// Records XP when struck while wearing Heavy or Light armor.
pub fn record_armor_hit_xp(game: &mut Game<'_>, heavy_armor: bool) -> u8 {
    let (skill, xp) = if heavy_armor {
        (OblivionSkill::HeavyArmor, XP_HEAVY_ARMOR_HIT)
    } else {
        (OblivionSkill::LightArmor, XP_LIGHT_ARMOR_HIT)
    };
    award_combat_skill_xp(game, skill, xp)
}

/// Records XP for a successful Armorer repair-hammer action.
pub fn record_armorer_repair_xp(game: &mut Game<'_>) -> u8 {
    award_combat_skill_xp(game, OblivionSkill::Armorer, XP_ARMORER_REPAIR)
}

/// Returns whether the player's Oblivion state unlocks Journeyman+ repair of
/// enchanted items (`Armorer >= 50`). Always `false` for FNV.
pub fn can_repair_enchanted(game: &Game<'_>) -> bool {
    if !game.is_oblivion() {
        return false;
    }
    game.player.oblivion.as_ref().is_some_and(|s| s.skill(OblivionSkill::Armorer) >= 50)
}

/// Returns the maximum condition fraction reachable with a repair hammer
/// (`1.25` at Expert Armorer 75+, else `1.0`). Returns `1.0` for FNV.
pub fn max_hammer_repair_condition(game: &Game<'_>) -> f32 {
    if !game.is_oblivion() {
        return 1.0;
    }
    let armorer = game.player.oblivion.as_ref().map_or(0, |s| s.skill(OblivionSkill::Armorer));
    if armorer >= 75 { 1.25 } else { 1.0 }
}

/// Maps a TES4 `WEAP.DATA.type` code (`0..=5`) to its governing [`OblivionSkill`].
pub const fn skill_for_tes4_weapon_type(raw: u32) -> Option<OblivionSkill> {
    match raw {
        0 | 1 => Some(OblivionSkill::Blade),
        2 | 3 => Some(OblivionSkill::Blunt),
        5 => Some(OblivionSkill::Marksman),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::oblivion_rpg::OblivionCharacterState;

    #[test]
    fn tes4_weapon_type_maps_to_expected_oblivion_skills() {
        assert_eq!(skill_for_tes4_weapon_type(0), Some(OblivionSkill::Blade));
        assert_eq!(skill_for_tes4_weapon_type(1), Some(OblivionSkill::Blade));
        assert_eq!(skill_for_tes4_weapon_type(2), Some(OblivionSkill::Blunt));
        assert_eq!(skill_for_tes4_weapon_type(3), Some(OblivionSkill::Blunt));
        assert_eq!(skill_for_tes4_weapon_type(4), None);
        assert_eq!(skill_for_tes4_weapon_type(5), Some(OblivionSkill::Marksman));
        assert_eq!(skill_for_tes4_weapon_type(99), None);
    }

    #[test]
    fn oblivion_xp_constants_advance_character_state_skills() {
        let mut st = OblivionCharacterState::default();
        let start = st.skill(OblivionSkill::Blade);
        let needed = st.xp_for_next_skill_level(OblivionSkill::Blade);
        let swings = (needed / XP_BLADE_HIT).ceil() as usize;
        let mut gained = 0u8;
        for _ in 0..swings {
            gained += st.add_skill_xp(OblivionSkill::Blade, XP_BLADE_HIT);
        }
        assert!(gained >= 1);
        assert!(st.skill(OblivionSkill::Blade) > start);
    }
}
