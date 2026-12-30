//! Native Oblivion (TES4) quest / DLC type surface retained for save compatibility
//! and unowned engine compile compatibility.
//!
//! Loaded plugin records and scripts own every shrine prerequisite, offering, artifact
//! reward, guild penalty, Arena rule, Shivering Isles mechanic, and official-DLC effect.
//! This module carries no game data tables, thresholds, or formulas. It keeps only the
//! serde state shapes stored in `fnv-game`'s `OblivionDlcState`, the outcome / argument
//! types of the `fnv-game` no-op shims that unowned `engine/` code still calls, and the
//! single record ID still compared by unowned `engine/nvforever/src/oblivion_world.rs`.
//!
//! Zero dependency on `fnv-game` or engine crates.

use fnv_sim::FormId;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// Prince key enum (matched by unowned `engine/nvforever/src/oblivion_world.rs`
/// shrine dispatch, returned through `dispatch_shrine_activation`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum DaedricPrince {
    Azura,
    Boethia,
    ClavicusVile,
    HermaeusMora,
    Hircine,
    Malacath,
    Mephala,
    Meridia,
    MolagBal,
    Namira,
    Nocturnal,
    Peryite,
    Sanguine,
    Sheogorath,
    Vaermina,
}

impl DaedricPrince {
    pub const ALL: [Self; 15] = [
        Self::Azura,
        Self::Boethia,
        Self::ClavicusVile,
        Self::HermaeusMora,
        Self::Hircine,
        Self::Malacath,
        Self::Mephala,
        Self::Meridia,
        Self::MolagBal,
        Self::Namira,
        Self::Nocturnal,
        Self::Peryite,
        Self::Sanguine,
        Self::Sheogorath,
        Self::Vaermina,
    ];
}

/// Outcome type of the retired `dispatch_shrine_activation` shim.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DaedricShrineCheck {
    Eligible,
    AlreadyCompleted,
    LevelTooLow { required: u16, actual: u16 },
    WrongTimeOfDay,
    PersonalityTooHigh { max_allowed: i32, actual: i32 },
    MissingOtherDaedricQuests { completed: usize, required: usize },
    RequiresMq08Started,
    MissingOffering,
}

/// Weapon record ID compared by unowned `engine/nvforever/src/oblivion_world.rs`
/// (Phase 3B migration pending) [observed: Oblivion.esm].
pub const SI_STAFF_OF_SHEOGORATH: FormId = FormId(0x0004_FD09);

/// Save-state shape (`OblivionDlcState::staff`); `frozen_actors` is read by unowned
/// `engine/nvforever/src/oblivion_ai.rs`. No content-derived defaults.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct StaffOfSheogorathState {
    #[serde(default)]
    pub charge: f32,
    #[serde(default)]
    pub hold_active: bool,
    #[serde(default)]
    pub remaining_secs: f32,
    #[serde(default)]
    pub frozen_actors: BTreeSet<FormId>,
}

/// Argument type of the retired `cast_staff_of_sheogorath_on_game` shim.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StaffTargetCandidate {
    pub actor: FormId,
    pub distance_ft: f32,
    pub is_actively_fighting: bool,
    pub is_immune_boss: bool,
}

/// Outcome type of the retired `cast_staff_of_sheogorath_on_game` shim.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StaffCastResult {
    pub audio_cue: &'static str,
    pub newly_frozen: Vec<FormId>,
    pub targets_invulnerable: bool,
}

/// Save-state shape (`OblivionDlcState::minion`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DarkMinionState {
    #[serde(default)]
    pub out_on_run: bool,
    #[serde(default)]
    pub departure_day: Option<f32>,
    #[serde(default)]
    pub completed_runs: u32,
}

/// Outcome type of the retired `consume_beating_heart_on_game` shim.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BeatingHeartEffect {
    pub infamy_gain: i32,
    pub porphyric_hemophilia: FormId,
    pub secondary_disease: &'static str,
    pub secondary_disease_form_id: Option<FormId>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retained_state_shapes_round_trip_without_content_defaults() {
        let staff = StaffOfSheogorathState::default();
        assert_eq!(staff.charge, 0.0, "no content-derived default charge");
        let back: StaffOfSheogorathState =
            serde_json::from_str(&serde_json::to_string(&staff).unwrap()).unwrap();
        assert_eq!(back, staff);
        let legacy: StaffOfSheogorathState = serde_json::from_str("{}").unwrap();
        assert_eq!(legacy, StaffOfSheogorathState::default());

        let minion = DarkMinionState { out_on_run: true, departure_day: Some(2.0), completed_runs: 3 };
        let back: DarkMinionState =
            serde_json::from_str(&serde_json::to_string(&minion).unwrap()).unwrap();
        assert_eq!(back, minion);
    }
}
