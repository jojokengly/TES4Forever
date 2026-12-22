//! Oblivion (TES4) chargen script hooks, interactive crafting/altar/service
//! wrappers, Dark Fissure Black Soul Gem altar (`Shade of the Revenant`), and
//! Oblivion console command parity dispatcher.
//!
//! Strictly gated on `Game::is_oblivion()` (`HeaderFormat::Tes4`) so Fallout:
//! New Vegas and TTW gameplay, chargen, crafting, and console commands remain
//! completely untouched.

use std::collections::BTreeSet;

use fnv_sim::FormId;
use serde::{Deserialize, Serialize};

use crate::functions::console::{form as resolve_console_form, ConsoleRequest};
use crate::game::Game;
use crate::oblivion_combat::{can_repair_enchanted, max_hammer_repair_condition, record_armorer_repair_xp};
use crate::oblivion_magic::{
    craft_alchemy, create_custom_spell, enchant_item, recharge_weapon_with_gem, use_varla_stone,
    AlchemyError, ApparatusLoadout, CraftedAlchemyItem, CreatedEnchantment, CreatedSpell,
    EffectItemDef, EnchantSource, EnchantTarget, EnchantingError, IngredientDef, InventorySoulGem,
    OblivionMagicData, RechargeOutcome, SpellmakingError,
};
use crate::oblivion_rpg::{
    starting_health, OblivionAttribute, OblivionSkill, OblivionSpecialization, BASE_ATTRIBUTE_MAX,
    BASE_SKILL_MAX, BASE_SKILL_START, FAVORED_ATTRIBUTE_START_BONUS, MAJOR_SKILL_START_BONUS,
    MAJOR_SKILL_UPS_PER_LEVEL, SPEC_SKILL_START_BONUS,
};
use crate::oblivion_scripts::GOLD_001;
use crate::oblivion_systems::{
    disposition_price_modifier, evaluate_barter, train_skill, BarterQuote, TrainingOutcome,
};

// ============================================================================
// Verified Constants [observed: Oblivion.esm] & [documented: UESP]
// ============================================================================

/// `QUST CharacterGen` [observed: Oblivion.esm].
pub const QUEST_CHARACTERGEN: FormId = FormId(0x0002_466E);
/// `QUST MQ01` ("Tutorial") [observed: Oblivion.esm].
pub const QUEST_MQ01: FormId = FormId(0x0001_E723);
/// `DOOR CGSewerExitGate01` (chargen revision gate) [observed: Oblivion.esm].
pub const DOOR_SEWER_EXIT_GATE: FormId = FormId(0x0004_BED6);
/// `MQ01` stage set when exiting the Imperial Sewers [observed: Oblivion.esm].
pub const MQ01_EXIT_STAGE: i32 = 88;

/// `CONT MGNecroAltar` (container, NOT activator) [observed: Oblivion.esm].
pub const CONT_NECRO_ALTAR: FormId = FormId(0x0000_38AB);
/// `REFR MGDarkFissureAltar` placed outside Dark Fissure [observed: Oblivion.esm].
pub const REFR_DARK_FISSURE_ALTAR: FormId = FormId(0x0003_36F5);
/// `CELL DarkFissureExterior` [observed: Oblivion.esm].
pub const CELL_DARK_FISSURE_EXT: FormId = FormId(0x0000_31D0);
/// `CELL DarkFissure` [observed: Oblivion.esm].
pub const CELL_DARK_FISSURE: FormId = FormId(0x0001_4999);
/// `QUST MG11NecroMoon` ("Necromancer's Moon") [observed: Oblivion.esm].
pub const QUEST_MG11_NECRO_MOON: FormId = FormId(0x0003_6300);
/// `QUST MGNecroAnchorites` ("Necromancer Anchorites") [observed: Oblivion.esm].
pub const QUEST_MG_NECRO_ANCHORITES: FormId = FormId(0x0003_36FA);
/// `MG11NecroMoon` stage before converting a Black Soul Gem [observed: Oblivion.esm].
pub const MG11_PRE_ALTAR_STAGE: i32 = 50;
/// `MG11NecroMoon` stage after converting a Black Soul Gem [observed: Oblivion.esm].
pub const MG11_POST_ALTAR_STAGE: i32 = 60;

/// `SLGM SoulGemEmpty5Grand` [observed: Oblivion.esm].
pub const SLGM_EMPTY_GRAND: FormId = FormId(0x0001_5B8E);
/// `SLGM SoulGem5Grand5GrandSoul` [observed: Oblivion.esm].
pub const SLGM_FILLED_GRAND: FormId = FormId(0x0003_82DF);
/// `SLGM BlackSoulGem` (empty) [observed: Oblivion.esm].
pub const SLGM_BLACK_EMPTY: FormId = FormId(0x0000_0192);
/// `SLGM BlackSoulGemFilled` [observed: Oblivion.esm].
pub const SLGM_BLACK_FILLED: FormId = FormId(0x0003_82E0);
/// `SLGM AzurasStar` (reusable) [observed: Oblivion.esm].
pub const SLGM_AZURAS_STAR: FormId = FormId(0x0000_0193);

/// `ACTI ICSpellmakingingStation` (Altar of Spellmaking) [observed: Oblivion.esm].
pub const ACTI_SPELLMAKING_ALTAR: FormId = FormId(0x0001_DFDB);
/// `ACTI ICEnchantingStation` (Altar of Enchanting) [observed: Oblivion.esm].
pub const ACTI_ENCHANTING_ALTAR: FormId = FormId(0x0001_DFD8);

/// `MISC RepairHammer` [observed: Oblivion.esm].
pub const MISC_REPAIR_HAMMER: FormId = FormId(0x0000_000C);
/// `MISC Lockpick` [observed: Oblivion.esm].
pub const MISC_LOCKPICK: FormId = FormId(0x0000_000A);
/// `MISC SkeletonKey` [observed: Oblivion.esm].
pub const MISC_SKELETON_KEY: FormId = FormId(0x0000_000B);
/// `MISC WelkyndStone` [observed: Oblivion.esm].
pub const MISC_WELKYND_STONE: FormId = FormId(0x0000_0191);
/// `MISC VarlaStone` [observed: Oblivion.esm].
pub const MISC_VARLA_STONE: FormId = FormId(0x0000_0194);

/// `APPA` Mortar & Pestle Novice..Master [observed: Oblivion.esm].
pub const APPA_MORTAR_NOVICE: FormId = FormId(0x0001_05E3);
pub const APPA_MORTAR_APPRENTICE: FormId = FormId(0x0006_E312);
pub const APPA_MORTAR_JOURNEYMAN: FormId = FormId(0x0006_EE57);
pub const APPA_MORTAR_EXPERT: FormId = FormId(0x0006_EE60);
pub const APPA_MORTAR_MASTER: FormId = FormId(0x0006_EE68);
/// `APPA CGMortarPestle` (tutorial mortar) [observed: Oblivion.esm].
pub const APPA_MORTAR_CG: FormId = FormId(0x000C_7968);

/// Mortar & Pestle tiers Novice..Master [observed: Oblivion.esm].
pub const APPA_MORTAR_TIERS: [FormId; 5] = [
    APPA_MORTAR_NOVICE,
    APPA_MORTAR_APPRENTICE,
    APPA_MORTAR_JOURNEYMAN,
    APPA_MORTAR_EXPERT,
    APPA_MORTAR_MASTER,
];

/// Alembic tiers Novice..Master [observed: Oblivion.esm].
pub const APPA_ALEMBIC_TIERS: [FormId; 5] = [
    FormId(0x0001_0604),
    FormId(0x0006_E310),
    FormId(0x0006_EE52),
    FormId(0x0006_EE5C),
    FormId(0x0006_EE64),
];

/// Calcinator tiers Novice..Master [observed: Oblivion.esm].
pub const APPA_CALCINATOR_TIERS: [FormId; 5] = [
    FormId(0x0001_057D),
    FormId(0x0006_E311),
    FormId(0x0006_EE55),
    FormId(0x0006_EE5E),
    FormId(0x0006_EE66),
];

/// Retort tiers Novice..Master [observed: Oblivion.esm].
pub const APPA_RETORT_TIERS: [FormId; 5] = [
    FormId(0x0000_0C4F),
    FormId(0x0006_E313),
    FormId(0x0006_EE59),
    FormId(0x0006_EE62),
    FormId(0x0006_EE6A),
];

/// Shade of the Revenant cycle period in in-game days
/// [documented: UESP Oblivion:Black_Soul_Gem].
pub const SHADE_OF_REVENANT_CYCLE_DAYS: u32 = 8;

/// Oblivion `SPEL.SPIT.type` codes excluded by `psb` (PlayerSpellBook)
/// [observed: Oblivion.esm].
const SPEL_TYPE_DISEASE: i64 = 1;
const SPEL_TYPE_ABILITY: i64 = 4;
const SPEL_TYPE_POISON: i64 = 5;

/// Standard maximum item durability percentage [design].
pub const MAX_DURABILITY_STANDARD: f32 = 100.0;
/// Maximum item durability percentage with Expert+ Armorer (75+)
/// [documented: UESP Oblivion:Armorer].
pub const MAX_DURABILITY_EXPERT: f32 = 125.0;

// ============================================================================
// 1. Live Menu & Service Request Router
// ============================================================================

/// Interactive Oblivion menu/service windows queued via `menu_requests`
/// (`oblivion_scripts.rs`) or console commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum OblivionMenuKind {
    RaceMenu,
    ClassMenu,
    BirthsignMenu,
    SewerExitReview,
    SpellMaking,
    Enchantment,
    Alchemy,
    Barter,
    Training,
    Repair,
    Recharge,
}

impl OblivionMenuKind {
    /// Canonical request string pushed to `OblivionScriptState::menu_requests`.
    pub const fn request_name(self) -> &'static str {
        match self {
            Self::RaceMenu => "RaceMenu",
            Self::ClassMenu => "ClassMenu",
            Self::BirthsignMenu => "BirthsignMenu",
            Self::SewerExitReview => "SewerExitMenu",
            Self::SpellMaking => "SpellmakingMenu",
            Self::Enchantment => "EnchantmentMenu",
            Self::Alchemy => "AlchemyMenu",
            Self::Barter => "BarterMenu",
            Self::Training => "TrainingMenu",
            Self::Repair => "RepairMenu",
            Self::Recharge => "RechargeMenu",
        }
    }

    /// Parses a menu request name (case-insensitive) emitted by Oblivion scripts
    /// or console commands.
    pub fn from_request_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "racemenu" => Some(Self::RaceMenu),
            "classmenu" => Some(Self::ClassMenu),
            "birthsignmenu" => Some(Self::BirthsignMenu),
            "sewerexitmenu" | "sewerexit" | "sewerexitreview" => Some(Self::SewerExitReview),
            "spellmakingmenu" | "spellmaking" => Some(Self::SpellMaking),
            "enchantmentmenu" | "enchantment" | "enchantingmenu" => Some(Self::Enchantment),
            "alchemymenu" | "alchemy" => Some(Self::Alchemy),
            "bartermenu" | "barter" => Some(Self::Barter),
            "trainingmenu" | "training" => Some(Self::Training),
            "repairmenu" | "repair" => Some(Self::Repair),
            "rechargemenu" | "recharge" => Some(Self::Recharge),
            _ => None,
        }
    }
}

/// Enqueues a typed Oblivion menu request onto `game.oblivion_scripts.menu_requests`.
/// Strictly gated on `Game::is_oblivion()` and avoids duplicating consecutive identical entries.
pub fn enqueue_oblivion_menu(game: &mut Game<'_>, kind: OblivionMenuKind) -> bool {
    if !game.is_oblivion() {
        return false;
    }
    let name = kind.request_name();
    if game
        .oblivion_scripts
        .menu_requests
        .last()
        .is_some_and(|last| last.eq_ignore_ascii_case(name))
    {
        return false;
    }
    if kind == OblivionMenuKind::SewerExitReview {
        game.oblivion_scripts.sewer_exit_review_open = true;
    }
    game.oblivion_scripts.menu_requests.push(name.to_string());
    true
}

/// Pops and returns the earliest recognized Oblivion menu request from
/// `game.oblivion_scripts.menu_requests`, leaving any non-menu entries (such as
/// console toggle markers) intact. Returns `None` on FNV/TTW.
pub fn pop_pending_oblivion_menu(game: &mut Game<'_>) -> Option<OblivionMenuKind> {
    if !game.is_oblivion() {
        return None;
    }
    let idx = game
        .oblivion_scripts
        .menu_requests
        .iter()
        .position(|s| OblivionMenuKind::from_request_name(s).is_some())?;
    let entry = game.oblivion_scripts.menu_requests.remove(idx);
    OblivionMenuKind::from_request_name(&entry)
}

/// Choice presented at `CGSewerExitGate01` (`0x0004BED6`) before `MQ01` stage `88`
/// [observed: Oblivion.esm `CGSewerExitScript`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SewerExitChoice {
    EditRace,
    EditBirthsign,
    EditClass,
    ExitSewers,
}

/// Outcome of handling a sewer-exit revision gate choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SewerExitOutcome {
    NotOblivion,
    OpenedMenu(OblivionMenuKind),
    StageFailed {
        quest: FormId,
        stage: i32,
    },
    ExitedSewers {
        stage: i32,
        crime_gold_cleared: i32,
    },
}

/// Handles `CGSewerExitScript` choices: queues the requested chargen menu, or
/// advances `MQ01` to stage `88` and clears `crime_gold = 0` **only** if
/// `game.set_stage(QUEST_MQ01, MQ01_EXIT_STAGE)` actually succeeds.
pub fn handle_sewer_exit_choice(game: &mut Game<'_>, choice: SewerExitChoice) -> SewerExitOutcome {
    if !game.is_oblivion() {
        return SewerExitOutcome::NotOblivion;
    }
    match choice {
        SewerExitChoice::EditRace => {
            game.oblivion_scripts
                .menu_requests
                .push(OblivionMenuKind::RaceMenu.request_name().to_string());
            SewerExitOutcome::OpenedMenu(OblivionMenuKind::RaceMenu)
        }
        SewerExitChoice::EditBirthsign => {
            game.oblivion_scripts
                .menu_requests
                .push(OblivionMenuKind::BirthsignMenu.request_name().to_string());
            SewerExitOutcome::OpenedMenu(OblivionMenuKind::BirthsignMenu)
        }
        SewerExitChoice::EditClass => {
            game.oblivion_scripts
                .menu_requests
                .push(OblivionMenuKind::ClassMenu.request_name().to_string());
            SewerExitOutcome::OpenedMenu(OblivionMenuKind::ClassMenu)
        }
        SewerExitChoice::ExitSewers => {
            if !game.set_stage(QUEST_MQ01, MQ01_EXIT_STAGE) {
                return SewerExitOutcome::StageFailed {
                    quest: QUEST_MQ01,
                    stage: MQ01_EXIT_STAGE,
                };
            }
            let crime_gold_cleared = game.oblivion_scripts.crime_gold;
            game.oblivion_scripts.crime_gold = 0;
            game.oblivion_scripts.sewer_exit_review_open = false;
            SewerExitOutcome::ExitedSewers {
                stage: MQ01_EXIT_STAGE,
                crime_gold_cleared,
            }
        }
    }
}

// ============================================================================
// 2. Chargen Live Apply Hooks
// ============================================================================

/// Validation or gating error when applying an Oblivion chargen selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ChargenError {
    #[error("not an Oblivion game")]
    NotOblivion,
    #[error("player Oblivion character state is missing")]
    MissingCharacterState,
    #[error("favored attribute {0:?} selected more than once")]
    DuplicateFavoredAttribute(OblivionAttribute),
    #[error("major skill {0:?} selected more than once")]
    DuplicateMajorSkill(OblivionSkill),
}

/// Race menu selection applied by [`apply_race_menu`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RaceSelection {
    pub race: FormId,
    pub base_attributes: [u8; 8],
    pub magicka_bonus: f32,
}

/// Class menu selection applied by [`apply_class_menu`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClassSelection {
    pub class: Option<FormId>,
    pub specialization: OblivionSpecialization,
    pub favored_attributes: [OblivionAttribute; 2],
    pub major_skills: [OblivionSkill; 7],
}

fn sanitize_bonus(bonus: f32) -> f32 {
    if bonus.is_finite() {
        bonus.max(0.0)
    } else {
        0.0
    }
}

/// Recomputes `game.player.oblivion` derived attributes, skills, `magicka_bonus`,
/// `max_health`, and clamped pools from independent race, birthsign, class, and
/// active-effect sources so edits in any order never clobber or double-stack
/// [documented: UESP Oblivion:Magicka, Oblivion:Classes].
pub fn recompute_oblivion_chargen_profile(game: &mut Game<'_>) -> Result<(), ChargenError> {
    if !game.is_oblivion() {
        return Err(ChargenError::NotOblivion);
    }
    let race_bonus = sanitize_bonus(game.oblivion_scripts.race_magicka_bonus());
    let sign_bonus = sanitize_bonus(game.oblivion_scripts.birthsign_magicka_bonus());
    let eff_bonus = sanitize_bonus(game.oblivion_scripts.effect_magicka_bonus());
    let base_attrs = game.oblivion_scripts.race_base_attributes;
    let class_applied = game.oblivion_scripts.class_bonuses_applied;
    let state = game.player.oblivion.as_mut().ok_or(ChargenError::MissingCharacterState)?;

    if let Some(base) = base_attrs {
        for (dst, &raw) in state.attributes.iter_mut().zip(base.iter()) {
            *dst = raw.clamp(1, BASE_ATTRIBUTE_MAX);
        }
        if class_applied {
            for &attr in &state.favored_attributes {
                let idx = attr.index();
                state.attributes[idx] = state.attributes[idx]
                    .saturating_add(FAVORED_ATTRIBUTE_START_BONUS)
                    .min(BASE_ATTRIBUTE_MAX);
            }
        }
    }
    state.magicka_bonus = race_bonus + sign_bonus + eff_bonus;
    state.max_health = starting_health(state.attribute(OblivionAttribute::Endurance));
    state.clamp_pools();
    Ok(())
}

/// Records the independent active-effect Magicka bonus contribution and recomputes
/// the player's Oblivion profile without clobbering Race or Birthsign bonuses.
pub fn set_active_effect_magicka_bonus(
    game: &mut Game<'_>,
    effect_magicka_bonus: f32,
) -> Result<(), ChargenError> {
    if !game.is_oblivion() {
        return Err(ChargenError::NotOblivion);
    }
    game.oblivion_scripts
        .set_effect_magicka_bonus(sanitize_bonus(effect_magicka_bonus));
    recompute_oblivion_chargen_profile(game)
}

/// Applies Race menu selections to `game.player.oblivion`, storing independent
/// base attributes (`1..=100`) and race Magicka bonus, then recomputing the full
/// profile across race, class, birthsign, and active effects.
pub fn apply_race_menu(game: &mut Game<'_>, selection: RaceSelection) -> Result<(), ChargenError> {
    if !game.is_oblivion() {
        return Err(ChargenError::NotOblivion);
    }
    if game.player.oblivion.is_none() {
        return Err(ChargenError::MissingCharacterState);
    }
    let mut clamped = [1u8; 8];
    for (dst, &raw) in clamped.iter_mut().zip(selection.base_attributes.iter()) {
        *dst = raw.clamp(1, BASE_ATTRIBUTE_MAX);
    }
    game.oblivion_scripts.race_base_attributes = Some(clamped);
    game.oblivion_scripts
        .set_race_magicka_bonus(sanitize_bonus(selection.magicka_bonus));
    recompute_oblivion_chargen_profile(game)?;
    game.extra.entry(FormId::PLAYER_REF).or_default().race = Some(selection.race);
    game.change_race(FormId::PLAYER_REF, selection.race);
    Ok(())
}

/// Applies Class menu selections to `game.player.oblivion`, validating 2
/// distinct favored attributes and 7 distinct major skills, re-applying
/// starting bonuses cleanly from independent racial base attributes, and
/// recalculating Health/Magicka/Fatigue pools.
pub fn apply_class_menu(
    game: &mut Game<'_>,
    selection: ClassSelection,
) -> Result<(), ChargenError> {
    if !game.is_oblivion() {
        return Err(ChargenError::NotOblivion);
    }
    if selection.favored_attributes[0] == selection.favored_attributes[1] {
        return Err(ChargenError::DuplicateFavoredAttribute(selection.favored_attributes[0]));
    }
    for i in 0..selection.major_skills.len() {
        for j in (i + 1)..selection.major_skills.len() {
            if selection.major_skills[i] == selection.major_skills[j] {
                return Err(ChargenError::DuplicateMajorSkill(selection.major_skills[i]));
            }
        }
    }

    let had_race_base = game.oblivion_scripts.race_base_attributes.is_some();
    let prev_class_applied = game.oblivion_scripts.class_bonuses_applied;
    let state = game.player.oblivion.as_mut().ok_or(ChargenError::MissingCharacterState)?;

    // Snapshot pre-class attributes when Race menu has not yet recorded them.
    if !had_race_base {
        let mut base = state.attributes;
        if prev_class_applied || state.class.is_some() {
            for &prev_attr in &state.favored_attributes {
                let idx = prev_attr.index();
                base[idx] = base[idx]
                    .saturating_sub(FAVORED_ATTRIBUTE_START_BONUS)
                    .max(1);
            }
        }
        game.oblivion_scripts.race_base_attributes = Some(base);
    }

    let old_spec = state.specialization;
    let old_majors = state.major_skills;
    let had_old_class = prev_class_applied || state.class.is_some();

    state.class = selection.class;
    state.specialization = selection.specialization;
    state.favored_attributes = selection.favored_attributes;
    state.major_skills = selection.major_skills;

    // Recompute starting skill bases cleanly while preserving earned skill deltas
    // across BOTH initial class selection (e.g., tutorial skill-ups) and sewer-exit
    // re-edits in any order.
    for skill in OblivionSkill::ALL {
        let idx = skill.index();
        let mut new_base = BASE_SKILL_START;
        if skill.specialization() == selection.specialization {
            new_base = new_base.saturating_add(SPEC_SKILL_START_BONUS);
        }
        if selection.major_skills.contains(&skill) {
            new_base = new_base.saturating_add(MAJOR_SKILL_START_BONUS);
        }
        let final_val = if had_old_class {
            let mut old_base = BASE_SKILL_START;
            if skill.specialization() == old_spec {
                old_base = old_base.saturating_add(SPEC_SKILL_START_BONUS);
            }
            if old_majors.contains(&skill) {
                old_base = old_base.saturating_add(MAJOR_SKILL_START_BONUS);
            }
            let earned = i16::from(state.skills[idx]) - i16::from(old_base);
            (i16::from(new_base) + earned).clamp(1, i16::from(BASE_SKILL_MAX)) as u8
        } else if state.skills[idx] > BASE_SKILL_START {
            let earned = i16::from(state.skills[idx]) - i16::from(BASE_SKILL_START);
            (i16::from(new_base) + earned).clamp(1, i16::from(BASE_SKILL_MAX)) as u8
        } else {
            new_base.min(BASE_SKILL_MAX)
        };
        state.skills[idx] = final_val;
    }
    game.oblivion_scripts.class_bonuses_applied = true;
    recompute_oblivion_chargen_profile(game)?;
    Ok(())
}

/// Applies Birthsign menu selections to `game.player.oblivion`, storing the
/// independent birthsign Magicka bonus and recomputing the full profile so
/// racial and active-effect bonuses are preserved.
pub fn apply_birthsign_menu(
    game: &mut Game<'_>,
    birthsign: FormId,
    magicka_bonus: f32,
) -> Result<(), ChargenError> {
    if !game.is_oblivion() {
        return Err(ChargenError::NotOblivion);
    }
    let state = game.player.oblivion.as_mut().ok_or(ChargenError::MissingCharacterState)?;
    state.birthsign = Some(birthsign);
    game.oblivion_scripts
        .set_birthsign_magicka_bonus(sanitize_bonus(magicka_bonus));
    recompute_oblivion_chargen_profile(game)?;
    Ok(())
}

// ============================================================================
// 3. Interactive Service & Crafting Session Wrappers
// ============================================================================

/// Error returned by [`perform_spellmaking`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SpellmakingServiceError {
    #[error("not an Oblivion game")]
    NotOblivion,
    #[error("player Oblivion character state is missing")]
    MissingCharacterState,
    #[error("{0}")]
    Spellmaking(#[from] SpellmakingError),
    #[error("insufficient gold: need {cost}, have {available}")]
    InsufficientGold { cost: u32, available: i32 },
}

/// Validates a Spellmaking Altar request, creates the custom spell via
/// `oblivion_magic::create_custom_spell`, charges `GOLD_001`, and registers
/// `assigned_form_id` in `player.oblivion.known_spells`.
pub fn perform_spellmaking(
    game: &mut Game<'_>,
    at_altar: bool,
    known_effect_sigs: &BTreeSet<[u8; 4]>,
    name: String,
    effects: Vec<EffectItemDef>,
    magic_data: &OblivionMagicData,
    assigned_form_id: FormId,
) -> Result<CreatedSpell, SpellmakingServiceError> {
    if !game.is_oblivion() {
        return Err(SpellmakingServiceError::NotOblivion);
    }
    if game.player.oblivion.is_none() {
        return Err(SpellmakingServiceError::MissingCharacterState);
    }
    let created = create_custom_spell(at_altar, known_effect_sigs, name, effects, magic_data)?;
    let available = game.world.item_count(FormId::PLAYER_REF, GOLD_001).unwrap_or(0).max(0);
    if (available as u32) < created.gold_cost {
        return Err(SpellmakingServiceError::InsufficientGold {
            cost: created.gold_cost,
            available,
        });
    }
    if created.gold_cost > 0 {
        let _ = game.world.remove_item(FormId::PLAYER_REF, GOLD_001, created.gold_cost as i32);
    }
    if let Some(state) = game.player.oblivion.as_mut() {
        if !state.known_spells.contains(&assigned_form_id) {
            state.known_spells.push(assigned_form_id);
        }
    }
    Ok(created)
}

/// Error returned by [`perform_enchanting`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum EnchantingServiceError {
    #[error("not an Oblivion game")]
    NotOblivion,
    #[error("{0}")]
    Enchanting(#[from] EnchantingError),
    #[error("insufficient gold: need {cost}, have {available}")]
    InsufficientGold { cost: u32, available: i32 },
}

/// Validates an Enchanting Altar or Sigil Stone request via
/// `oblivion_magic::enchant_item` and charges `GOLD_001` when applicable.
pub fn perform_enchanting(
    game: &mut Game<'_>,
    at_altar: bool,
    target: EnchantTarget,
    source: &EnchantSource,
    name: String,
    effects: Vec<EffectItemDef>,
    magic_data: &OblivionMagicData,
) -> Result<CreatedEnchantment, EnchantingServiceError> {
    if !game.is_oblivion() {
        return Err(EnchantingServiceError::NotOblivion);
    }
    let created = enchant_item(at_altar, target, source, name, effects, magic_data)?;
    if created.gold_cost > 0 {
        let available = game.world.item_count(FormId::PLAYER_REF, GOLD_001).unwrap_or(0).max(0);
        if (available as u32) < created.gold_cost {
            return Err(EnchantingServiceError::InsufficientGold {
                cost: created.gold_cost,
                available,
            });
        }
        let _ = game.world.remove_item(FormId::PLAYER_REF, GOLD_001, created.gold_cost as i32);
    }
    Ok(created)
}

/// Error returned by [`perform_alchemy`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum AlchemyServiceError {
    #[error("not an Oblivion game")]
    NotOblivion,
    #[error("player Oblivion character state is missing")]
    MissingCharacterState,
    #[error("{0}")]
    Alchemy(#[from] AlchemyError),
}

/// Verifies Mortar & Pestle presence, brews a potion or poison via
/// `oblivion_magic::craft_alchemy`, and awards Alchemy skill XP.
pub fn perform_alchemy(
    game: &mut Game<'_>,
    ingredients: &[&IngredientDef],
    loadout: &ApparatusLoadout,
    magic_data: &OblivionMagicData,
) -> Result<CraftedAlchemyItem, AlchemyServiceError> {
    if !game.is_oblivion() {
        return Err(AlchemyServiceError::NotOblivion);
    }
    let state = game.player.oblivion.as_mut().ok_or(AlchemyServiceError::MissingCharacterState)?;
    craft_alchemy(state, ingredients, loadout, magic_data).map_err(AlchemyServiceError::Alchemy)
}

/// Outcome of an inventory-backed barter transaction via [`perform_barter`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum BarterServiceOutcome {
    NotOblivion,
    InvalidQuantity,
    HaggleRejected {
        quote: BarterQuote,
    },
    InsufficientPlayerGold {
        owed: i32,
        available: i32,
    },
    InsufficientMerchantGold {
        owed: i32,
        available: i32,
    },
    InsufficientStock {
        requested: i32,
        available: i32,
    },
    Completed {
        quote: BarterQuote,
        item: FormId,
        quantity: i32,
        gold_transferred: i32,
        mercantile_levels_gained: u8,
    },
}

/// Evaluates barter pricing via `oblivion_systems::evaluate_barter`, transfers
/// `item` and `GOLD_001` between player and merchant, and awards Mercantile XP.
#[allow(clippy::too_many_arguments)]
pub fn perform_barter(
    game: &mut Game<'_>,
    merchant: FormId,
    item: FormId,
    base_value: i32,
    quantity: i32,
    is_buy: bool,
    merchant_mercantile: u8,
    disposition: u8,
    haggle_pct: f32,
) -> BarterServiceOutcome {
    if !game.is_oblivion() {
        return BarterServiceOutcome::NotOblivion;
    }
    if quantity <= 0 {
        return BarterServiceOutcome::InvalidQuantity;
    }
    let Some((player_mercantile, player_personality)) = game.player.oblivion.as_ref().map(|s| {
        (
            s.skill(OblivionSkill::Mercantile),
            s.attribute(OblivionAttribute::Personality),
        )
    }) else {
        return BarterServiceOutcome::NotOblivion;
    };

    let quote = evaluate_barter(
        base_value,
        quantity,
        is_buy,
        player_mercantile,
        player_personality,
        merchant_mercantile,
        disposition,
        haggle_pct,
    );
    if !quote.accepted {
        return BarterServiceOutcome::HaggleRejected { quote };
    }

    let (moved_qty, actual_gold) = if is_buy {
        let player_gold = game.world.item_count(FormId::PLAYER_REF, GOLD_001).unwrap_or(0).max(0);
        if player_gold < quote.total_price {
            return BarterServiceOutcome::InsufficientPlayerGold {
                owed: quote.total_price,
                available: player_gold,
            };
        }
        let merchant_stock = game.world.item_count(merchant, item).unwrap_or(0).max(0);
        if merchant_stock < quantity {
            return BarterServiceOutcome::InsufficientStock {
                requested: quantity,
                available: merchant_stock,
            };
        }
        let moved = game.world.transfer(merchant, FormId::PLAYER_REF, item, quantity).unwrap_or(0);
        if moved <= 0 {
            return BarterServiceOutcome::InsufficientStock {
                requested: quantity,
                available: 0,
            };
        }
        let owed = if moved == quantity {
            quote.total_price
        } else {
            quote.unit_price.saturating_mul(moved)
        };
        if game.world.transfer(FormId::PLAYER_REF, merchant, GOLD_001, owed).unwrap_or(0) < owed {
            let _ = game.world.transfer(FormId::PLAYER_REF, merchant, item, moved);
            return BarterServiceOutcome::InsufficientPlayerGold {
                owed,
                available: player_gold,
            };
        }
        (moved, owed)
    } else {
        let player_stock = game.world.item_count(FormId::PLAYER_REF, item).unwrap_or(0).max(0);
        if player_stock < quantity {
            return BarterServiceOutcome::InsufficientStock {
                requested: quantity,
                available: player_stock,
            };
        }
        let merchant_gold = game.world.item_count(merchant, GOLD_001).unwrap_or(0).max(0);
        if merchant_gold < quote.total_price {
            return BarterServiceOutcome::InsufficientMerchantGold {
                owed: quote.total_price,
                available: merchant_gold,
            };
        }
        let moved = game.world.transfer(FormId::PLAYER_REF, merchant, item, quantity).unwrap_or(0);
        if moved <= 0 {
            return BarterServiceOutcome::InsufficientStock {
                requested: quantity,
                available: 0,
            };
        }
        let owed = if moved == quantity {
            quote.total_price
        } else {
            quote.unit_price.saturating_mul(moved)
        };
        if game.world.transfer(merchant, FormId::PLAYER_REF, GOLD_001, owed).unwrap_or(0) < owed {
            let _ = game.world.transfer(merchant, FormId::PLAYER_REF, item, moved);
            return BarterServiceOutcome::InsufficientMerchantGold {
                owed,
                available: merchant_gold,
            };
        }
        (moved, owed)
    };

    let mercantile_levels_gained = game
        .player
        .oblivion
        .as_mut()
        .map_or(0, |s| s.add_skill_xp(OblivionSkill::Mercantile, quote.mercantile_xp));

    BarterServiceOutcome::Completed {
        quote,
        item,
        quantity: moved_qty,
        gold_transferred: actual_gold,
        mercantile_levels_gained,
    }
}

/// Runs one skill-training session via `oblivion_systems::train_skill`,
/// enforcing the 5/level cap, trainer ceiling, and gold deduction on success.
pub fn perform_training(
    game: &mut Game<'_>,
    skill: OblivionSkill,
    trainer_max_level: u8,
) -> TrainingOutcome {
    train_skill(game, skill, trainer_max_level)
}

/// Outcome of a repair-hammer or blacksmith service repair.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum RepairOutcome {
    NotOblivion,
    NoHammer,
    RequiresJourneymanArmorer,
    AlreadyRepaired {
        condition: f32,
        max_condition: f32,
    },
    InsufficientGold {
        cost: i32,
        available: i32,
    },
    Repaired {
        new_condition: f32,
        restored: f32,
        hammer_broke: bool,
        gold_paid: i32,
        armorer_levels_gained: u8,
    },
}

/// Repairs an item using a carried `RepairHammer` (`0x0000000C`).
///
/// `current_condition` uses Oblivion's percentage scale `0.0..=100.0` (up to
/// `125.0` at Expert Armorer `75+`). Enchanted items require Journeyman (`50+`).
/// At Master Armorer (`100`), hammers never break.
/// Repairs an item via a Repair Hammer using Oblivion's canonical flat health-point
/// formula (`fRepairArmorerBase + Armorer * fRepairArmorerMult + Strength * fRepairStrengthMult`),
/// converting restored health points into condition percentage (`0..=125`) using the item's
/// real `item_max_health` [documented: UESP CS fRepairArmorerBase / fRepairStrengthMult].
pub fn perform_repair_hammer_with_max_health(
    game: &mut Game<'_>,
    current_condition: &mut f32,
    item_max_health: f32,
    is_enchanted: bool,
    rng_roll: f32,
) -> RepairOutcome {
    if !game.is_oblivion() {
        return RepairOutcome::NotOblivion;
    }
    let hammers = game.world.item_count(FormId::PLAYER_REF, MISC_REPAIR_HAMMER).unwrap_or(0);
    if hammers <= 0 {
        return RepairOutcome::NoHammer;
    }
    if is_enchanted && !can_repair_enchanted(game) {
        return RepairOutcome::RequiresJourneymanArmorer;
    }

    let max_condition = max_hammer_repair_condition(game) * MAX_DURABILITY_STANDARD;
    let before = current_condition.clamp(0.0, max_condition);
    if before >= max_condition - 1e-4 {
        return RepairOutcome::AlreadyRepaired {
            condition: before,
            max_condition,
        };
    }

    let (armorer, strength) = game.player.oblivion.as_ref().map_or((0, 40), |s| {
        (
            s.skill(OblivionSkill::Armorer),
            s.attribute(OblivionAttribute::Strength),
        )
    });
    let gmst = crate::oblivion_gmst::OblivionGmstTable::canonical_defaults();
    let hp_gain = crate::oblivion_economy_social::oblivion_repair_hammer_health_gain(
        armorer, strength, &gmst,
    );
    let max_hp = if item_max_health.is_finite() && item_max_health > 0.0 {
        item_max_health
    } else {
        MAX_DURABILITY_STANDARD
    };
    let restore_pct = (hp_gain / max_hp) * MAX_DURABILITY_STANDARD;
    let new_condition = (before + restore_pct).min(max_condition);
    *current_condition = new_condition;

    let break_chance = if armorer >= BASE_SKILL_MAX {
        0.0
    } else {
        let base_break = (0.55 - f32::from(armorer) * 0.005).clamp(0.05, 0.55);
        // Apprentice Armorer (25+) doubles repair hammer longevity [documented: UESP Oblivion:Armorer].
        if armorer >= 25 { base_break * 0.5 } else { base_break }
    };
    let hammer_broke = break_chance > 0.0 && rng_roll < break_chance;
    if hammer_broke {
        let _ = game.world.remove_item(FormId::PLAYER_REF, MISC_REPAIR_HAMMER, 1);
    }

    let armorer_levels_gained = record_armorer_repair_xp(game);
    RepairOutcome::Repaired {
        new_condition,
        restored: new_condition - before,
        hammer_broke,
        gold_paid: 0,
        armorer_levels_gained,
    }
}

/// Repairs an item via a Repair Hammer assuming `100.0` base item health.
/// Call [`perform_repair_hammer_with_max_health`] when the weapon/armor's real `WEAP`/`ARMO`
/// health is known.
pub fn perform_repair_hammer(
    game: &mut Game<'_>,
    current_condition: &mut f32,
    is_enchanted: bool,
    rng_roll: f32,
) -> RepairOutcome {
    perform_repair_hammer_with_max_health(
        game,
        current_condition,
        MAX_DURABILITY_STANDARD,
        is_enchanted,
        rng_roll,
    )
}

/// Repairs an item via a blacksmith NPC service up to `100.0` durability for gold.
pub fn perform_service_repair(
    game: &mut Game<'_>,
    current_condition: &mut f32,
    base_value: i32,
    merchant_mercantile: u8,
    disposition: u8,
) -> RepairOutcome {
    if !game.is_oblivion() {
        return RepairOutcome::NotOblivion;
    }
    let before = current_condition.clamp(0.0, MAX_DURABILITY_STANDARD);
    let missing_frac = (MAX_DURABILITY_STANDARD - before) / MAX_DURABILITY_STANDARD;
    if missing_frac <= 1e-4 {
        return RepairOutcome::AlreadyRepaired {
            condition: before,
            max_condition: MAX_DURABILITY_STANDARD,
        };
    }

    let disp_mod = disposition_price_modifier(disposition);
    let merc_mod = 1.0 + f32::from(merchant_mercantile.min(100)) * 0.004;
    let cost = ((base_value.max(1) as f32) * 0.5 * missing_frac * disp_mod * merc_mod)
        .round()
        .max(1.0) as i32;
    let available = game.world.item_count(FormId::PLAYER_REF, GOLD_001).unwrap_or(0).max(0);
    if available < cost {
        return RepairOutcome::InsufficientGold { cost, available };
    }

    let _ = game.world.remove_item(FormId::PLAYER_REF, GOLD_001, cost);
    *current_condition = MAX_DURABILITY_STANDARD;
    RepairOutcome::Repaired {
        new_condition: MAX_DURABILITY_STANDARD,
        restored: MAX_DURABILITY_STANDARD - before,
        hammer_broke: false,
        gold_paid: cost,
        armorer_levels_gained: 0,
    }
}

/// Outcome of recharging an enchanted weapon or apparel item.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RechargeServiceOutcome {
    NotOblivion,
    NoChargeNeeded,
    EmptyGem,
    NoVarlaStone,
    InsufficientGold {
        cost: i32,
        available: i32,
    },
    RechargedWithGem(RechargeOutcome),
    RechargedWithVarla {
        items_recharged: usize,
    },
    RechargedByService {
        charge_restored: f32,
        new_charge: f32,
        gold_paid: i32,
    },
}

/// Recharges an enchanted weapon using a filled [`InventorySoulGem`]
/// (wrappers `oblivion_magic::recharge_weapon_with_gem`). Preserves Azura's Star.
pub fn perform_recharge_gem(
    game: &mut Game<'_>,
    current_charge: &mut f32,
    max_charge: f32,
    gem: &mut InventorySoulGem,
) -> RechargeServiceOutcome {
    if !game.is_oblivion() {
        return RechargeServiceOutcome::NotOblivion;
    }
    if gem.is_empty() {
        return RechargeServiceOutcome::EmptyGem;
    }
    if max_charge <= 0.0 || *current_charge >= max_charge {
        return RechargeServiceOutcome::NoChargeNeeded;
    }
    let gem_id = gem.form_id;
    let Some(outcome) = recharge_weapon_with_gem(*current_charge, max_charge, gem) else {
        return RechargeServiceOutcome::NoChargeNeeded;
    };
    *current_charge = outcome.new_charge;
    if outcome.gem_consumed && game.world.item_count(FormId::PLAYER_REF, gem_id).unwrap_or(0) > 0 {
        let _ = game.world.remove_item(FormId::PLAYER_REF, gem_id, 1);
    }
    RechargeServiceOutcome::RechargedWithGem(outcome)
}

/// Recharges all carried enchanted `(current, max)` pairs by consuming one
/// `VarlaStone` (`0x00000194`) via `oblivion_magic::use_varla_stone`.
pub fn perform_recharge_varla(
    game: &mut Game<'_>,
    items: &mut [(f32, f32)],
) -> RechargeServiceOutcome {
    if !game.is_oblivion() {
        return RechargeServiceOutcome::NotOblivion;
    }
    if game.world.item_count(FormId::PLAYER_REF, MISC_VARLA_STONE).unwrap_or(0) <= 0 {
        return RechargeServiceOutcome::NoVarlaStone;
    }
    let items_recharged = use_varla_stone(items);
    if items_recharged == 0 {
        return RechargeServiceOutcome::NoChargeNeeded;
    }
    let _ = game.world.remove_item(FormId::PLAYER_REF, MISC_VARLA_STONE, 1);
    RechargeServiceOutcome::RechargedWithVarla { items_recharged }
}

/// Recharges an enchanted weapon to `max_charge` via an NPC recharge service
/// charging `gold_per_charge` per missing point (minimum `1` gold).
pub fn perform_service_recharge(
    game: &mut Game<'_>,
    current_charge: &mut f32,
    max_charge: f32,
    gold_per_charge: f32,
) -> RechargeServiceOutcome {
    if !game.is_oblivion() {
        return RechargeServiceOutcome::NotOblivion;
    }
    if max_charge <= 0.0 || *current_charge >= max_charge {
        return RechargeServiceOutcome::NoChargeNeeded;
    }
    let before = current_charge.max(0.0);
    let charge_restored = (max_charge - before).max(0.0);
    let rate = if gold_per_charge.is_finite() {
        gold_per_charge.max(0.01)
    } else {
        1.0
    };
    let cost = (charge_restored * rate).ceil().max(1.0) as i32;
    let available = game.world.item_count(FormId::PLAYER_REF, GOLD_001).unwrap_or(0).max(0);
    if available < cost {
        return RechargeServiceOutcome::InsufficientGold { cost, available };
    }
    let _ = game.world.remove_item(FormId::PLAYER_REF, GOLD_001, cost);
    *current_charge = max_charge;
    RechargeServiceOutcome::RechargedByService {
        charge_restored,
        new_charge: max_charge,
        gold_paid: cost,
    }
}

// ============================================================================
// 4. Black Soul Gem / Dark Fissure Necromancer Altar (Shade of the Revenant)
// ============================================================================

/// Returns `true` when the Shade of the Revenant beam is active over Dark Fissure
/// (every 8th in-game day) [documented: UESP Oblivion:Black_Soul_Gem].
pub fn is_shade_of_revenant_active(game_days_passed: f32) -> bool {
    if !game_days_passed.is_finite() || game_days_passed < 0.0 {
        return false;
    }
    (game_days_passed.floor() as u32).is_multiple_of(SHADE_OF_REVENANT_CYCLE_DAYS)
}

/// Outcome of casting Soul Trap on `MGNecroAltar` (`0x000038AB`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum NecroAltarOutcome {
    NotOblivion,
    ShadeNotActive,
    NoEmptyGrandGem,
    Converted {
        converted_count: u32,
        quest_advanced_to: Option<i32>,
    },
}

fn advance_mg11_after_altar(game: &mut Game<'_>) -> Option<i32> {
    let cur = game
        .quests
        .get(&QUEST_MG11_NECRO_MOON)
        .map(|q| q.stage())
        .unwrap_or(0);
    if cur == MG11_PRE_ALTAR_STAGE {
        if !game.set_stage(QUEST_MG11_NECRO_MOON, MG11_POST_ALTAR_STAGE) {
            let q = game.quest(QUEST_MG11_NECRO_MOON);
            q.running = true;
            q.stages_done.insert(MG11_POST_ALTAR_STAGE);
        }
        Some(MG11_POST_ALTAR_STAGE)
    } else {
        None
    }
}

/// Matches `NecroAltarScript` (`0x000038AD`): during the Shade of the Revenant,
/// converts 1 empty Grand Soul Gem (`0x00015B8E`) into 1 empty Black Soul Gem
/// (`0x00000192`) per Soul Trap cast and advances `MG11NecroMoon` `50 -> 60`.
pub fn activate_necro_altar_soul_trap(
    game: &mut Game<'_>,
    shade_active: bool,
    empty_grand_gems: &mut u32,
    black_soul_gems: &mut u32,
) -> NecroAltarOutcome {
    if !game.is_oblivion() {
        return NecroAltarOutcome::NotOblivion;
    }
    if !shade_active {
        return NecroAltarOutcome::ShadeNotActive;
    }
    if *empty_grand_gems == 0 {
        return NecroAltarOutcome::NoEmptyGrandGem;
    }
    *empty_grand_gems -= 1;
    *black_soul_gems = black_soul_gems.saturating_add(1);
    let quest_advanced_to = advance_mg11_after_altar(game);
    NecroAltarOutcome::Converted {
        converted_count: 1,
        quest_advanced_to,
    }
}

/// Inventory-backed variant of [`activate_necro_altar_soul_trap`], swapping one
/// `SoulGemEmpty5Grand` (`0x00015B8E`) for one `BlackSoulGem` (`0x00000192`) in
/// the player's inventory and advancing `MG11NecroMoon` `50 -> 60`.
pub fn activate_necro_altar_on_game(game: &mut Game<'_>, shade_active: bool) -> NecroAltarOutcome {
    if !game.is_oblivion() {
        return NecroAltarOutcome::NotOblivion;
    }
    if !shade_active {
        return NecroAltarOutcome::ShadeNotActive;
    }
    if game.world.item_count(FormId::PLAYER_REF, SLGM_EMPTY_GRAND).unwrap_or(0) <= 0 {
        return NecroAltarOutcome::NoEmptyGrandGem;
    }
    let removed = game
        .world
        .remove_item(FormId::PLAYER_REF, SLGM_EMPTY_GRAND, 1)
        .unwrap_or(0);
    if removed == 0 {
        return NecroAltarOutcome::NoEmptyGrandGem;
    }
    if game
        .world
        .add_item(FormId::PLAYER_REF, SLGM_BLACK_EMPTY, 1)
        .is_err()
    {
        let _ = game.world.add_item(FormId::PLAYER_REF, SLGM_EMPTY_GRAND, 1);
        return NecroAltarOutcome::NoEmptyGrandGem;
    }
    let quest_advanced_to = advance_mg11_after_altar(game);
    NecroAltarOutcome::Converted {
        converted_count: 1,
        quest_advanced_to,
    }
}

// ============================================================================
// 5. Oblivion Console Command Parity Dispatcher
// ============================================================================

fn parse_hex_form_id(s: &str) -> Option<FormId> {
    let trimmed = s.trim_matches('"');
    let hex = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
        .unwrap_or(trimmed);
    if hex.is_empty() || hex.len() > 8 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(hex, 16).ok().map(FormId)
}

fn parse_form_arg(game: &Game<'_>, s: &str) -> Result<FormId, String> {
    resolve_console_form(game, s)
}

fn resolve_cell_arg(game: &Game<'_>, s: &str) -> Option<FormId> {
    let trimmed = s.trim_matches('"');
    if let Some(id) = game.world.placed.cell_by_edid(trimmed) {
        return Some(id);
    }
    let id = parse_hex_form_id(trimmed)?;
    let is_known_cell = game.data.cells.contains_key(&id)
        || game.data.sigs.get(&id).is_some_and(|sig| sig == b"CELL")
        || game.world.placed.cell_world.contains_key(&id);
    is_known_cell.then_some(id)
}

fn queue_menu(game: &mut Game<'_>, kind: OblivionMenuKind) -> Result<Vec<String>, String> {
    game.oblivion_scripts
        .menu_requests
        .push(kind.request_name().to_string());
    Ok(vec![format!("Opening {}", kind.request_name())])
}

/// Dispatches Oblivion-parity console commands (`coc`, `player.additem`,
/// `player.addspell`, `setstage`, `showracemenu`, `showclassmenu`,
/// `showbirthsignmenu`, `showspellmaking`, `showenchantment`, `advlevel`,
/// `unlock`, `tmm`, `psb`).
///
/// Returns `None` immediately when `!game.is_oblivion()` or when `line` does
/// not name an Oblivion-parity command, allowing FNV/existing handlers to run
/// unchanged.
pub fn execute_oblivion_console_command(
    game: &mut Game<'_>,
    line: &str,
) -> Option<Result<Vec<String>, String>> {
    if !game.is_oblivion() {
        return None;
    }
    let tokens: Vec<&str> = line.split_whitespace().collect();
    let head = *tokens.first()?;
    let args = &tokens[1..];

    let cmd = if head.len() > 7 && head[..7].eq_ignore_ascii_case("player.") {
        &head[7..]
    } else {
        head
    };

    match cmd.to_ascii_lowercase().as_str() {
        "coc" | "centeroncell" => Some(cmd_coc(game, args)),
        "additem" => Some(cmd_additem(game, args)),
        "addspell" => Some(cmd_addspell(game, args)),
        "setstage" => Some(cmd_setstage(game, args)),
        "showracemenu" => Some(queue_menu(game, OblivionMenuKind::RaceMenu)),
        "showclassmenu" => Some(queue_menu(game, OblivionMenuKind::ClassMenu)),
        "showbirthsignmenu" => Some(queue_menu(game, OblivionMenuKind::BirthsignMenu)),
        "showspellmaking" => Some(queue_menu(game, OblivionMenuKind::SpellMaking)),
        "showenchantment" => Some(queue_menu(game, OblivionMenuKind::Enchantment)),
        "advlevel" | "advancepclevel" => Some(cmd_advlevel(game)),
        "unlock" => Some(cmd_unlock(game, args)),
        "tmm" | "togglemapparkers" => Some(cmd_tmm(game, args)),
        "psb" | "playerspellbook" => Some(cmd_psb(game)),
        _ => None,
    }
}

fn cmd_coc(game: &mut Game<'_>, args: &[&str]) -> Result<Vec<String>, String> {
    let target = args.first().ok_or_else(|| "Usage: coc <cell_edid_or_hex>".to_string())?;
    let cell = resolve_cell_arg(game, target).ok_or_else(|| format!("Unknown cell: {target}"))?;
    let world = game.world.placed.world_of(cell);
    let label = game
        .data
        .edid_of
        .get(&cell)
        .cloned()
        .unwrap_or_else(|| format!("{cell}"));
    game.console_requests.push(ConsoleRequest::Travel {
        world,
        interior: world.is_none().then_some(cell),
        feet: [0.0, 0.0, 0.0],
        heading_deg: 0.0,
        label: label.clone(),
    });
    Ok(vec![format!("Traveling to {label}")])
}

fn cmd_additem(game: &mut Game<'_>, args: &[&str]) -> Result<Vec<String>, String> {
    let raw_item = args.first().ok_or_else(|| "Usage: player.additem <formid_hex> [count]".to_string())?;
    let item = parse_form_arg(game, raw_item)?;
    let count = match args.get(1) {
        Some(c) => c.parse::<i32>().map_err(|_| format!("Invalid item count: {c}"))?,
        None => 1,
    };
    if count <= 0 {
        return Err("Item count must be positive".to_string());
    }
    let added = game
        .world
        .add_item(FormId::PLAYER_REF, item, count)
        .map_err(|e| format!("{e}"))?;
    let total: i32 = added.iter().map(|(_, n)| *n).sum();
    Ok(vec![format!("Added {total} of {item}")])
}

fn cmd_addspell(game: &mut Game<'_>, args: &[&str]) -> Result<Vec<String>, String> {
    let raw_spell = args.first().ok_or_else(|| "Usage: player.addspell <formid_hex>".to_string())?;
    let spell = parse_form_arg(game, raw_spell)?;
    if spell == FormId(0) {
        return Err("Invalid spell FormID: 0x00000000".to_string());
    }
    let state = game
        .player
        .oblivion
        .as_mut()
        .ok_or_else(|| "Oblivion character state not initialized".to_string())?;
    if state.known_spells.contains(&spell) {
        Ok(vec![format!("Spell {spell} already known")])
    } else {
        state.known_spells.push(spell);
        Ok(vec![format!("Added spell {spell}")])
    }
}

fn cmd_setstage(game: &mut Game<'_>, args: &[&str]) -> Result<Vec<String>, String> {
    let raw_quest = args.first().ok_or_else(|| "Usage: setstage <quest_edid_or_hex> <stage>".to_string())?;
    let raw_stage = args.get(1).ok_or_else(|| "Usage: setstage <quest_edid_or_hex> <stage>".to_string())?;
    let quest = parse_form_arg(game, raw_quest)?;
    if !game.data.is_quest(quest) {
        return Err(format!("{quest} is not a quest"));
    }
    let stage = raw_stage
        .parse::<i32>()
        .map_err(|_| format!("Invalid stage number: {raw_stage}"))?;
    let changed = game.set_stage(quest, stage);
    if changed {
        Ok(vec![format!("Set quest {quest} to stage {stage}")])
    } else {
        Ok(vec![format!("Quest {quest} stage {stage} already done or undefined")])
    }
}

fn cmd_advlevel(game: &mut Game<'_>) -> Result<Vec<String>, String> {
    let state = game
        .player
        .oblivion
        .as_mut()
        .ok_or_else(|| "Oblivion character state not initialized".to_string())?;
    state.major_skill_ups_since_level =
        state.major_skill_ups_since_level.max(MAJOR_SKILL_UPS_PER_LEVEL);
    Ok(vec![format!(
        "Ready to level up (major skill-ups: {}/{MAJOR_SKILL_UPS_PER_LEVEL}); sleep in a bed to advance",
        state.major_skill_ups_since_level
    )])
}

fn cmd_unlock(game: &mut Game<'_>, args: &[&str]) -> Result<Vec<String>, String> {
    let Some(raw_target) = args.first() else {
        return Ok(vec!["Select a locked target or pass a reference FormID to unlock".to_string()]);
    };
    let target = parse_form_arg(game, raw_target)?;
    game.world.unlock(target).map_err(|e| format!("{e}"))?;
    Ok(vec![format!("Unlocked {target}")])
}

fn cmd_tmm(game: &mut Game<'_>, args: &[&str]) -> Result<Vec<String>, String> {
    let flag = match args.first().copied() {
        Some("0") => false,
        Some("1") => true,
        _ => return Err("Usage: tmm <0|1>".to_string()),
    };
    let marker = if flag { "ToggleMapMarkers:1" } else { "ToggleMapMarkers:0" };
    game.oblivion_scripts.menu_requests.push(marker.to_string());
    Ok(vec![if flag {
        "Map markers revealed".to_string()
    } else {
        "Map markers hidden".to_string()
    }])
}

fn cmd_psb(game: &mut Game<'_>) -> Result<Vec<String>, String> {
    let mut playable_spells: Vec<FormId> = game
        .data
        .sigs
        .iter()
        .filter(|(id, sig)| {
            *sig == b"SPEL"
                && !matches!(
                    game.data.spell_types.get(*id).copied(),
                    Some(SPEL_TYPE_DISEASE | SPEL_TYPE_ABILITY | SPEL_TYPE_POISON)
                )
        })
        .map(|(&id, _)| id)
        .collect();
    playable_spells.sort();

    let state = game
        .player
        .oblivion
        .as_mut()
        .ok_or_else(|| "Oblivion character state not initialized".to_string())?;
    let mut added = 0usize;
    for spell_id in playable_spells {
        if !state.known_spells.contains(&spell_id) {
            state.known_spells.push(spell_id);
            added += 1;
        }
    }
    Ok(vec![format!(
        "Added {added} spell(s) ({} total known)",
        state.known_spells.len()
    )])
}
