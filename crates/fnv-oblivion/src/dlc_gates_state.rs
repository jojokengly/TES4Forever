//! Pure-data Oblivion (TES4) DLC, Gate, Arena, Housing, Dark Brotherhood, and Gray Cowl
//! serializable save-state types decoupled from `fnv-game`.
//!
//! Keeping these 30 `#[derive(Serialize, Deserialize)]` shapes in `fnv-oblivion`
//! (~3s Cranelift compile, cached in `kache`) avoids re-expanding ~14k lines of serde
//! derive code inside 318k-LOC `fnv-game` on every edit.

use crate::living_world::NineDivine;
use crate::quests_dlc::{DarkMinionState, StaffOfSheogorathState};
use fnv_sim::FormId;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

// ============================================================================
// 1. Official Oblivion DLC Save-State Types
// ============================================================================

/// Unified serializable runtime state for all 10 official Oblivion DLCs [design].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct OblivionDlcState {
    #[serde(default)]
    pub staff: StaffOfSheogorathState,
    #[serde(default)]
    pub minion: DarkMinionState,
    #[serde(default)]
    pub shivering_isles: ShiveringIslesState,
    #[serde(default)]
    pub knights: KnightsOfTheNineState,
    #[serde(default)]
    pub frostcrag: FrostcragState,
    #[serde(default)]
    pub battlehorn: BattlehornState,
    #[serde(default)]
    pub vile_lair: VileLairState,
    #[serde(default)]
    pub thieves_den: ThievesDenState,
    #[serde(default)]
    pub orrery: OrreryState,
    #[serde(default)]
    pub mehrunes_razor: MehrunesRazorState,
    #[serde(default)]
    pub spell_tomes: SpellTomesState,
    #[serde(default)]
    pub horse_armor: HorseArmorState,
}

/// Player's Shivering Isles Court alignment choice (retained for save compatibility).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SiCourtChoice {
    #[default]
    Undecided,
    Mania,
    Dementia,
}

/// Felldew (`0x00013186`) addiction phase (retained for save compatibility).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum FelldewPhase {
    #[default]
    None,
    Euphoria,
    Withdrawal,
    Cured,
}

/// Serializable Shivering Isles runtime state (retained for save compatibility) [design].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ShiveringIslesState {
    #[serde(default)]
    pub gatekeeper_defeated: bool,
    #[serde(default)]
    pub court_choice: SiCourtChoice,
    #[serde(default)]
    pub se_crime_gold: i32,
    #[serde(default)]
    pub obelisk_hearts: BTreeMap<FormId, u32>,
    #[serde(default)]
    pub deactivated_obelisks: BTreeSet<FormId>,
    #[serde(default)]
    pub felldew_phase: FelldewPhase,
    #[serde(default)]
    pub felldew_timer_secs: f32,
}

/// All 9 pilgrimage Wayshrines [observed: Oblivion.esm; Tiber Septim overridden by Knights.esp].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum WayshrineDeity {
    Akatosh,
    Arkay,
    Dibella,
    Julianos,
    Kynareth,
    Mara,
    Stendarr,
    TiberSeptim,
    Zenithar,
}

impl WayshrineDeity {
    pub const ALL: [Self; 9] = [
        Self::Akatosh,
        Self::Arkay,
        Self::Dibella,
        Self::Julianos,
        Self::Kynareth,
        Self::Mara,
        Self::Stendarr,
        Self::TiberSeptim,
        Self::Zenithar,
    ];
}

impl From<WayshrineDeity> for NineDivine {
    fn from(d: WayshrineDeity) -> Self {
        match d {
            WayshrineDeity::Akatosh => Self::Akatosh,
            WayshrineDeity::Arkay => Self::Arkay,
            WayshrineDeity::Dibella => Self::Dibella,
            WayshrineDeity::Julianos => Self::Julianos,
            WayshrineDeity::Kynareth => Self::Kynareth,
            WayshrineDeity::Mara => Self::Mara,
            WayshrineDeity::Stendarr => Self::Stendarr,
            WayshrineDeity::TiberSeptim => Self::Talos,
            WayshrineDeity::Zenithar => Self::Zenithar,
        }
    }
}

impl From<NineDivine> for WayshrineDeity {
    fn from(d: NineDivine) -> Self {
        match d {
            NineDivine::Akatosh => Self::Akatosh,
            NineDivine::Arkay => Self::Arkay,
            NineDivine::Dibella => Self::Dibella,
            NineDivine::Julianos => Self::Julianos,
            NineDivine::Kynareth => Self::Kynareth,
            NineDivine::Mara => Self::Mara,
            NineDivine::Stendarr => Self::Stendarr,
            NineDivine::Talos => Self::TiberSeptim,
            NineDivine::Zenithar => Self::Zenithar,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct KnightsOfTheNineState {
    #[serde(default)]
    pub prayed_wayshrines: BTreeSet<WayshrineDeity>,
    #[serde(default)]
    pub pilgrims_grace_granted: bool,
    #[serde(default)]
    pub relic_unequip_warnings: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AtronachKind {
    Flame,
    Frost,
    Storm,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrostcragState {
    #[serde(default)]
    pub purchased_upgrades: BTreeSet<FormId>,
    #[serde(default)]
    pub spellmaking_candles_lit: bool,
    #[serde(default)]
    pub enchanting_candles_lit: bool,
    #[serde(default)]
    pub active_atronach: Option<AtronachKind>,
    #[serde(default)]
    pub alchemy_buff_active: bool,
    #[serde(default)]
    pub bruma_telepad_unlocked: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BattlehornState {
    #[serde(default)]
    pub purchased_upgrades: BTreeSet<FormId>,
    #[serde(default)]
    pub trophies_mounted: BTreeSet<FormId>,
    #[serde(default)]
    pub forge_buff_active: bool,
    #[serde(default)]
    pub wines_dispensed: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct VileLairState {
    #[serde(default)]
    pub ichor_activated: bool,
    #[serde(default)]
    pub last_sithis_blessing_day: Option<f32>,
    #[serde(default)]
    pub vampirism_cured_count: u32,
    #[serde(default)]
    pub cattle_feed_count: u32,
    #[serde(default)]
    pub purchased_upgrades: BTreeSet<FormId>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ThievesDenState {
    #[serde(default)]
    pub skeletons_killed: u32,
    #[serde(default)]
    pub cave_cleared: bool,
    #[serde(default)]
    pub purchased_upgrades: BTreeSet<FormId>,
    #[serde(default)]
    pub pirates_out: bool,
    #[serde(default)]
    pub plunder_departure_day: Option<f32>,
    #[serde(default)]
    pub total_plunder_gold: i32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OrreryState {
    #[serde(default)]
    pub delivered_parts: BTreeSet<FormId>,
    #[serde(default)]
    pub repaired: bool,
    #[serde(default)]
    pub active_power: Option<FormId>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MehrunesRazorState {
    #[serde(default)]
    pub bezoar_placed: bool,
    #[serde(default)]
    pub soul_total: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpellTomesState {
    /// Per-tome-ref consumed flags retained for save compatibility.
    #[serde(default)]
    pub used_tomes: BTreeSet<FormId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum HorseArmorKind {
    Steel,
    Elven,
}

/// All 10 official horses supported by `DLCHorseArmor.esp` [observed: DLCHorseArmor.esp].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum ArmoredHorseSlot {
    BayBravil,
    Shadowmere,
    BlackCheydinhal,
    ChestnutChorrol,
    PaintBruma,
    WhiteAnvil,
    PaintWeynon,
    BaySkingrad,
    PaintLeyawiin,
    OldNag,
}

impl ArmoredHorseSlot {
    pub const ALL: [Self; 10] = [
        Self::BayBravil,
        Self::Shadowmere,
        Self::BlackCheydinhal,
        Self::ChestnutChorrol,
        Self::PaintBruma,
        Self::WhiteAnvil,
        Self::PaintWeynon,
        Self::BaySkingrad,
        Self::PaintLeyawiin,
        Self::OldNag,
    ];
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HorseArmorState {
    #[serde(default)]
    pub equipped_armor: BTreeMap<ArmoredHorseSlot, HorseArmorKind>,
}

// ============================================================================
// 2. Oblivion Gate, Arena, Housing, Dark Brotherhood, Gray Cowl Save-State Types
// ============================================================================

/// Saved Cyrodiil return anchor when entering an Oblivion Gate plane [design].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct GateReturnAnchor {
    pub world: Option<FormId>,
    pub cell: Option<FormId>,
    pub pos: [f32; 3],
    pub rot_z: f32,
}

/// Runtime state tracking active Oblivion Gate traversal and closed gates [design].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct OblivionGateState {
    #[serde(default)]
    pub active_gate_ref: Option<FormId>,
    /// Random entrance -> selected return reference. Revalidate against
    /// the current winning records every time the player crosses.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub random_links: BTreeMap<FormId, FormId>,
    #[serde(default)]
    pub active_world: Option<FormId>,
    #[serde(default)]
    pub return_anchor: Option<GateReturnAnchor>,
    #[serde(default)]
    pub closed_gates: BTreeSet<FormId>,
    #[serde(default)]
    pub sigil_stones_collected: u32,
    #[serde(default)]
    pub great_sigil_stone_taken: bool,
    #[serde(default)]
    pub crisis_ended: bool,
}

impl OblivionGateState {
    /// Leaving does not consume the pairing or close the gate.
    pub fn clear_visit(&mut self) {
        self.active_gate_ref = None;
        self.active_world = None;
        self.return_anchor = None;
    }
}

/// Outcome of the script-driven gate closure transaction.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum SigilCollapseOutcome {
    NotOblivion,
    NoActiveGate,
    AlreadyClosed(FormId),
    Collapsed {
        gate_ref: FormId,
        fame_awarded: i32,
        return_anchor: Option<GateReturnAnchor>,
        total_closed: u32,
    },
}

/// Rank enum retained solely for prior save compatibility.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum ArenaRank {
    #[default]
    PitDog = 0,
    Brawler = 1,
    Bloodletter = 2,
    Myrmidon = 3,
    Warrior = 4,
    Gladiator = 5,
    Hero = 6,
    Champion = 7,
    GrandChampion = 8,
}

/// Arena spectator team choice for Hundolin betting (`0x00029D75`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ArenaTeam {
    Yellow,
    Blue,
}

/// Active spectator bet placed with Hundolin (`25`, `50`, or `100` gold).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpectatorBet {
    pub team: ArenaTeam,
    pub wager: i32,
}

/// Adoring Fan (`0x000AED40`) follower state after attaining Grand Champion.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AdoringFanState {
    #[default]
    Locked,
    Following,
    Waiting,
}

/// Serializable Imperial City Arena runtime state [design].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ArenaState {
    #[serde(default)]
    pub rank: ArenaRank,
    #[serde(default)]
    pub matches_won: u32,
    #[serde(default)]
    pub match_active: bool,
    #[serde(default)]
    pub disqualified: bool,
    #[serde(default)]
    pub pit_gate_timer: f32,
    #[serde(default)]
    pub pit_gates_open: bool,
    #[serde(default)]
    pub active_bet: Option<SpectatorBet>,
    #[serde(default)]
    pub adoring_fan: AdoringFanState,
}

impl Default for ArenaState {
    fn default() -> Self {
        Self {
            rank: ArenaRank::PitDog,
            matches_won: 0,
            match_active: false,
            disqualified: false,
            pit_gate_timer: 0.0,
            pit_gates_open: false,
            active_bet: None,
            adoring_fan: AdoringFanState::Locked,
        }
    }
}

/// House key enum retained solely for prior save compatibility.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum PlayerHouseId {
    Anvil,
    Bravil,
    Bruma,
    Cheydinhal,
    Chorrol,
    ImperialCity,
    Leyawiin,
    Skingrad,
}

impl PlayerHouseId {
    pub const ALL: [Self; 8] = [
        Self::Anvil,
        Self::Bravil,
        Self::Bruma,
        Self::Cheydinhal,
        Self::Chorrol,
        Self::ImperialCity,
        Self::Leyawiin,
        Self::Skingrad,
    ];
}

/// Serializable state for owned player houses, purchased upgrades, and safe storage [design].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlayerHousingState {
    #[serde(default)]
    pub owned_houses: BTreeSet<PlayerHouseId>,
    #[serde(default)]
    pub enabled_upgrades: BTreeMap<PlayerHouseId, BTreeSet<FormId>>,
    /// Containers protected from the 73-hour cell respawn wipe.
    #[serde(default)]
    pub safe_storage_containers: BTreeSet<FormId>,
}

impl PlayerHousingState {
    /// Returns `true` when `container` is non-respawning safe player storage.
    pub fn is_safe_storage_container(&self, container: FormId) -> bool {
        self.safe_storage_containers.contains(&container)
    }

    /// Registers a player-owned container as non-respawning safe storage.
    pub fn register_safe_storage(&mut self, container: FormId) {
        self.safe_storage_containers.insert(container);
    }

    /// Returns `true` when `house` is owned by the player.
    pub fn owns_house(&self, house: PlayerHouseId) -> bool {
        self.owned_houses.contains(&house)
    }
}

/// Serializable initiation state retained solely for prior save compatibility [design].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DarkBrotherhoodState {
    #[serde(default)]
    pub murderer: bool,
    #[serde(default)]
    pub lachance_visited: bool,
    #[serde(default)]
    pub wake_player_requested: bool,
}

/// Identity-swap state retained solely for prior save compatibility [design].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GrayCowlState {
    #[serde(default)]
    pub equipped: bool,
    #[serde(default)]
    pub pc_crime_gold: i32,
    #[serde(default)]
    pub pc_fame: i32,
    #[serde(default)]
    pub pc_infamy: i32,
    #[serde(default)]
    pub gf_crime_gold: i32,
    #[serde(default)]
    pub gf_fame: i32,
    #[serde(default)]
    pub gf_infamy: i32,
    #[serde(default)]
    pub entered_se_cowl_on: bool,
    #[serde(default)]
    pub left_se_cowl_on: bool,
}
