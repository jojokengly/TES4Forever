//! Native Oblivion economy, training, lockpicking, persuasion, and disease parity (`Game` bridge).
//!
//! Pure-Rust implementation lives in `fnv_oblivion::economy_social`.

use crate::game::Game;
use crate::oblivion_gmst::OblivionGmstTable;
use crate::oblivion_rpg::OblivionSkill;

pub use fnv_oblivion::economy_social::*;

/// `Game`-gated extension for [`TrainingTracker`].
pub trait TrainingTrackerGameExt {
    /// Game-gated wrapper that refuses execution on FNV/TTW sessions.
    #[allow(clippy::too_many_arguments)]
    fn train_skill_in_game(
        &mut self,
        game: &Game<'_>,
        skill: OblivionSkill,
        current_base_skill: u8,
        current_effective_skill: i32,
        trainer_tier: TrainerTier,
        master_quest_completed: bool,
        player_gold: i32,
        gmst: &OblivionGmstTable,
    ) -> Result<TrainingSuccess, TrainingError>;
}

impl TrainingTrackerGameExt for TrainingTracker {
    fn train_skill_in_game(
        &mut self,
        game: &Game<'_>,
        skill: OblivionSkill,
        current_base_skill: u8,
        current_effective_skill: i32,
        trainer_tier: TrainerTier,
        master_quest_completed: bool,
        player_gold: i32,
        gmst: &OblivionGmstTable,
    ) -> Result<TrainingSuccess, TrainingError> {
        if !game.is_oblivion() {
            return Err(TrainingError::NotOblivion);
        }
        self.train_skill(
            skill,
            current_base_skill,
            current_effective_skill,
            trainer_tier,
            master_quest_completed,
            player_gold,
            gmst,
        )
    }
}
