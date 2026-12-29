//! Pure-Rust Native Oblivion gameplay systems: package types, crime/arrest types,
//! persuasion wheel, lockpicking physics, mercantile barter, sleep/wait types, horses,
//! and fast-travel eligibility checks.

use crate::rpg::{OblivionSkill, BASE_SKILL_MAX};

pub const BOUNTY_TRESPASS: i32 = 5;
pub const BOUNTY_PICKPOCKET: i32 = 25;
pub const BOUNTY_ASSAULT: i32 = 40;
pub const BOUNTY_JAILBREAK: i32 = 50;
pub const BOUNTY_HORSE_THEFT: i32 = 250;
pub const BOUNTY_MURDER: i32 = 1000;
pub const XP_LOCKPICK_SUCCESS: f32 = 6.0;
use fnv_sim::FormId;
use serde::{Deserialize, Serialize};

/// Oblivion CS `PACK` types (observed in `Oblivion.esm` `0..=11`, plus `Dialogue` / `CombatController`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum OblivionPackageType {
    Find,
    Follow,
    Escort,
    Eat,
    Sleep,
    Wander,
    Travel,
    Accompany,
    UseItemAt,
    Ambush,
    FleeNonCombat,
    CastMagic,
    CombatController,
    Dialogue,
}

impl OblivionPackageType {
    /// Maps a TES4 `PKDT.type` byte to an [`OblivionPackageType`].
    pub const fn from_oblivion_code(code: u8) -> Option<Self> {
        match code {
            0 => Some(Self::Find),
            1 => Some(Self::Follow),
            2 => Some(Self::Escort),
            3 => Some(Self::Eat),
            4 => Some(Self::Sleep),
            5 => Some(Self::Wander),
            6 => Some(Self::Travel),
            7 => Some(Self::Accompany),
            8 => Some(Self::UseItemAt),
            9 => Some(Self::Ambush),
            10 => Some(Self::FleeNonCombat),
            11 => Some(Self::CastMagic),
            12 | 16 => Some(Self::CombatController),
            15 => Some(Self::Dialogue),
            _ => None,
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Find => "Find",
            Self::Follow => "Follow",
            Self::Escort => "Escort",
            Self::Eat => "Eat",
            Self::Sleep => "Sleep",
            Self::Wander => "Wander",
            Self::Travel => "Travel",
            Self::Accompany => "Accompany",
            Self::UseItemAt => "UseItemAt",
            Self::Ambush => "Ambush",
            Self::FleeNonCombat => "FleeNonCombat",
            Self::CastMagic => "CastMagic",
            Self::CombatController => "CombatController",
            Self::Dialogue => "Dialogue",
        }
    }

    /// True for packages whose daily schedule commonly allows merchant/service offers.
    pub const fn allows_services(self) -> bool {
        matches!(self, Self::Wander | Self::Travel | Self::Eat | Self::UseItemAt | Self::Dialogue)
    }
}


/// Oblivion crime categories driving bounty amounts and faction crime counters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CrimeKind {
    Trespass,
    Pickpocket,
    Theft,
    Assault,
    Murder,
    HorseTheft,
    Jailbreak,
}

impl CrimeKind {
    /// Canonical Oblivion bounty added when this crime is witnessed.
    pub fn bounty(self, item_value: i32) -> i32 {
        match self {
            Self::Trespass => BOUNTY_TRESPASS,
            Self::Pickpocket => BOUNTY_PICKPOCKET,
            Self::Theft => (item_value.max(0) / 2).max(1),
            Self::Assault => BOUNTY_ASSAULT,
            Self::Murder => BOUNTY_MURDER,
            Self::HorseTheft => BOUNTY_HORSE_THEFT,
            Self::Jailbreak => BOUNTY_JAILBREAK,
        }
    }

    /// TES4 Oblivion `Begin OnAlarm` crime-type integer code
    /// `[documented: UESP CS OnAlarm]` (`0` Steal, `1` Pickpocket, `2` Trespass,
    /// `3` Attack, `4` Murder).
    pub const fn alarm_code(self) -> i32 {
        match self {
            Self::Theft | Self::HorseTheft => 0,
            Self::Pickpocket => 1,
            Self::Trespass | Self::Jailbreak => 2,
            Self::Assault => 3,
            Self::Murder => 4,
        }
    }
}

/// Guard arrest dialog response options.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ArrestChoice {
    PayGold,
    /// Thieves Guild half-bounty payoff (`0x107C` `PayFineThief`), keeping stolen goods.
    PayFineThief,
    GoToJail,
    ResistArrest,
    /// Block + Activate yield attempt during combat.
    Yield,
}

/// Result of resolving an Oblivion guard arrest interaction.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ArrestOutcome {
    NotOblivion,
    PaidFine {
        gold_paid: i32,
        stolen_confiscated: usize,
        half_bounty_thief: bool,
    },
    InsufficientGold {
        owed: i32,
        available: i32,
    },
    WentToJail {
        days_served: u32,
        bounty_cleared: i32,
        skills_lost: Vec<(OblivionSkill, u8)>,
        stolen_confiscated: usize,
    },
    ResistedArrest {
        hostile_guards: Vec<FormId>,
    },
    YieldSucceeded {
        guard: FormId,
    },
    YieldRefused {
        guard: FormId,
    },
}


/// Computes the probability (`0.0..=1.0`) that a guard accepts the player's Yield
/// (Block + Activate), scaled by guard disposition and bounty severity.
pub fn yield_chance(disposition: u8, bounty: i32, fame: i32, infamy: i32) -> f32 {
    let disp = f32::from(disposition.min(100));
    let severity_penalty = (bounty.max(0) as f32 / 1500.0).min(0.65);
    let rep_bonus = ((fame - infamy) as f32 / 500.0).clamp(-0.15, 0.15);
    let base = 0.25 + (disp / 100.0) * 0.70;
    (base - severity_penalty + rep_bonus).clamp(0.05, 0.98)
}

/// The 4 wedges of Oblivion's Persuasion Wheel (ordered clockwise).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(usize)]
pub enum PersuasionAction {
    Admire = 0,
    Joke = 1,
    Coerce = 2,
    Boast = 3,
}

impl PersuasionAction {
    pub const ALL: [Self; 4] = [Self::Admire, Self::Joke, Self::Coerce, Self::Boast];
}

/// An NPC's reaction to one of the four persuasion actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum ReactionLevel {
    Hate,
    Dislike,
    Like,
    Love,
}

impl ReactionLevel {
    pub const fn weight(self) -> i32 {
        match self {
            Self::Hate => -2,
            Self::Dislike => -1,
            Self::Like => 1,
            Self::Love => 2,
        }
    }
}

/// NPC likes/dislikes permutation mapping each [`PersuasionAction`] to a [`ReactionLevel`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct NpcPersonality {
    reactions: [ReactionLevel; 4],
}

impl NpcPersonality {
    pub const fn new(
        admire: ReactionLevel,
        joke: ReactionLevel,
        coerce: ReactionLevel,
        boast: ReactionLevel,
    ) -> Self {
        Self {
            reactions: [admire, joke, coerce, boast],
        }
    }

    pub const fn reaction_for(&self, action: PersuasionAction) -> ReactionLevel {
        self.reactions[action as usize]
    }
}

impl Default for NpcPersonality {
    fn default() -> Self {
        Self::new(
            ReactionLevel::Love,
            ReactionLevel::Like,
            ReactionLevel::Dislike,
            ReactionLevel::Hate,
        )
    }
}

/// Result of picking one wedge on the Oblivion Persuasion Wheel.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PersuasionStepResult {
    pub action: PersuasionAction,
    pub wedge_size: u8,
    pub reaction: ReactionLevel,
    pub disposition_delta: i32,
    pub new_disposition: u8,
    pub speechcraft_xp: f32,
}

/// Result of offering a bribe in Oblivion dialogue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct BribeResult {
    pub accepted: bool,
    pub gold_spent: i32,
    pub disposition_delta: i32,
    pub new_disposition: u8,
}

/// Canonical disposition ceiling reachable via Speechcraft / Personality.
pub fn dialogue_disposition_ceiling(speechcraft: u8, personality: u8) -> u8 {
    let cap = 60.0 + f32::from(speechcraft.min(100)) * 0.30 + f32::from(personality.min(100)) * 0.15;
    cap.round().clamp(50.0, 100.0) as u8
}

/// Price multiplier modifier derived from NPC disposition (`0..=100`).
/// High disposition improves prices (`< 1.0` for buying), low disposition worsens them.
pub fn disposition_price_modifier(disposition: u8) -> f32 {
    let d = f32::from(disposition.min(100));
    (1.25 - 0.005 * d).clamp(0.75, 1.25)
}

/// Oblivion 4-wedge Persuasion Wheel state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersuasionWheel {
    /// Wedge sizes (`1..=4`) indexed by [`PersuasionAction`] (`[Admire, Joke, Coerce, Boast]`).
    /// Rotates clockwise (`rotate_right(1)`) after every selection.
    pub wedges: [u8; 4],
    pub reactions: NpcPersonality,
    pub disposition: u8,
    pub min_disposition: u8,
    pub max_disposition: u8,
}

impl PersuasionWheel {
    pub fn new(disposition: u8, reactions: NpcPersonality, speechcraft: u8, personality: u8) -> Self {
        Self {
            wedges: [1, 2, 3, 4],
            reactions,
            disposition: disposition.min(100),
            min_disposition: 0,
            max_disposition: dialogue_disposition_ceiling(speechcraft, personality),
        }
    }

    pub fn wedge_size(&self, action: PersuasionAction) -> u8 {
        self.wedges[action as usize]
    }

    /// Selects a wedge, applies the disposition delta (clamped `0..=100` and ceiling),
    /// rotates the 4 wedges clockwise by 1 slot, and returns earned Speechcraft XP.
    pub fn pick(
        &mut self,
        action: PersuasionAction,
        speechcraft: u8,
        personality: u8,
    ) -> PersuasionStepResult {
        let wedge_size = self.wedges[action as usize];
        let reaction = self.reactions.reaction_for(action);
        let skill_factor = 0.65 + (f32::from(speechcraft.min(100)) * 0.008) + (f32::from(personality.min(100)) * 0.002);

        let raw_delta = if reaction.weight() > 0 {
            (f32::from(wedge_size) * (reaction.weight() as f32) * 1.5 * skill_factor).round() as i32
        } else {
            let mitigate = (1.5 - skill_factor * 0.45).clamp(0.55, 1.35);
            (f32::from(wedge_size) * (reaction.weight() as f32) * 1.5 * mitigate).round() as i32
        };

        let before = i32::from(self.disposition);
        let ceiling = i32::from(self.max_disposition.max(self.disposition).min(100));
        let floor = i32::from(self.min_disposition.min(100));
        let after = before.saturating_add(raw_delta).clamp(floor, ceiling);
        self.disposition = after as u8;

        // Rotate clockwise after each choice.
        self.wedges.rotate_right(1);

        let speechcraft_xp = 1.0 + f32::from(wedge_size) * 0.35;
        PersuasionStepResult {
            action,
            wedge_size,
            reaction,
            disposition_delta: after - before,
            new_disposition: self.disposition,
            speechcraft_xp,
        }
    }

    /// Offers a gold bribe raising disposition up to `max_disposition` (capped at `100`).
    pub fn bribe(&mut self, gold_available: i32, bribe_amount: i32, personality: u8) -> BribeResult {
        let cost = bribe_amount.max(10);
        if gold_available < cost || self.disposition >= self.max_disposition {
            return BribeResult {
                accepted: false,
                gold_spent: 0,
                disposition_delta: 0,
                new_disposition: self.disposition,
            };
        }
        let bonus = ((cost as f32 / 10.0) * (1.0 + f32::from(personality.min(100)) * 0.015)).round() as i32;
        let gain = bonus.clamp(4, 25);
        let before = i32::from(self.disposition);
        let after = before.saturating_add(gain).min(i32::from(self.max_disposition.min(100)));
        self.disposition = after as u8;
        BribeResult {
            accepted: true,
            gold_spent: cost,
            disposition_delta: after - before,
            new_disposition: self.disposition,
        }
    }
}


/// Oblivion lock difficulty tiers and tumbler counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum LockTier {
    VeryEasy,
    Easy,
    Average,
    Hard,
    VeryHard,
    NeedsKey,
}

impl LockTier {
    /// Maps a TES4 `XLOC.level` byte (`0..=100`, `255`) to an Oblivion [`LockTier`].
    pub const fn from_xloc_level(level: u8) -> Self {
        match level {
            0..=7 => Self::VeryEasy,
            8..=20 => Self::Easy,
            21..=40 => Self::Average,
            41..=80 => Self::Hard,
            81..=99 => Self::VeryHard,
            _ => Self::NeedsKey,
        }
    }

    pub const fn tumbler_count(self) -> usize {
        match self {
            Self::VeryEasy => 1,
            Self::Easy => 2,
            Self::Average => 3,
            Self::Hard => 4,
            Self::VeryHard => 5,
            Self::NeedsKey => 0,
        }
    }

    pub const fn difficulty_factor(self) -> f32 {
        match self {
            Self::VeryEasy => 1.0,
            Self::Easy => 1.25,
            Self::Average => 1.6,
            Self::Hard => 2.1,
            Self::VeryHard => 2.75,
            Self::NeedsKey => f32::INFINITY,
        }
    }
}

/// Outcome of a single tumbler timing attempt.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum TumblerResult {
    NeedsKey,
    NoPicksLeft,
    InvalidTumbler,
    AlreadySet,
    TumblerSet {
        index: usize,
        unlocked: bool,
        security_xp: f32,
    },
    Missed {
        index: usize,
        pick_broke: bool,
        picks_remaining: u32,
        tumblers_dropped: usize,
    },
}

/// Outcome of an Auto-Attempt lockpicking roll.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum AutoAttemptResult {
    NeedsKey,
    NoPicksLeft,
    Unlocked {
        chance_pct: f32,
        security_xp: f32,
    },
    Failed {
        chance_pct: f32,
        pick_broke: bool,
        picks_remaining: u32,
    },
}

/// Active Oblivion tumbler lockpicking session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LockpickSession {
    pub tier: LockTier,
    pub tumblers_set: Vec<bool>,
    pub has_skeleton_key: bool,
    pub picks_remaining: u32,
}

impl LockpickSession {
    pub fn new(tier: LockTier, picks_remaining: u32, has_skeleton_key: bool) -> Self {
        let count = tier.tumbler_count();
        Self {
            tier,
            tumblers_set: vec![false; count],
            has_skeleton_key,
            picks_remaining,
        }
    }

    /// Effective Security skill including the Skeleton Key's `+40` bonus (capped at `100`).
    pub fn effective_security(security: u8, has_skeleton_key: bool) -> u8 {
        let bonus = if has_skeleton_key { 40 } else { 0 };
        security.saturating_add(bonus).min(BASE_SKILL_MAX)
    }

    /// Timing window half-width (normalized `0.0..=1.0`) for catching a tumbler at its apex.
    pub fn timing_window(security: u8, has_skeleton_key: bool) -> f32 {
        let eff = f32::from(Self::effective_security(security, has_skeleton_key));
        (0.10 + eff * 0.004).clamp(0.10, 0.50)
    }

    /// Pick-break chance (`0.0..=1.0`) when missing a tumbler timing window.
    /// Always `0.0` when holding the Skeleton Key.
    pub fn break_chance(security: u8, tier: LockTier, has_skeleton_key: bool) -> f32 {
        if has_skeleton_key {
            return 0.0;
        }
        if tier == LockTier::NeedsKey {
            return 1.0;
        }
        let eff = f32::from(security.min(BASE_SKILL_MAX));
        let base = 0.72 - eff * 0.0055;
        (base * (tier.difficulty_factor() * 0.55)).clamp(0.08, 0.95)
    }

    /// Probability (`0.0..=100.0`) of an Auto-Attempt succeeding.
    pub fn auto_attempt_chance(security: u8, tier: LockTier, has_skeleton_key: bool, luck: u8) -> f32 {
        Self::auto_attempt_chance_with_gmst(
            security, tier, has_skeleton_key, luck, &crate::gmst::OblivionGmstTable::canonical_defaults(),
        )
    }

    /// Convert the shared TES4 probability to the menu's percentage scale.
    pub fn auto_attempt_chance_with_gmst(
        security: u8,
        tier: LockTier,
        has_skeleton_key: bool,
        luck: u8,
        gmst: &crate::gmst::OblivionGmstTable,
    ) -> f32 {
        use crate::economy_social::{auto_attempt_probability, OblivionLockTier as Tier};
        let difficulty = match tier {
            LockTier::VeryEasy => Tier::VeryEasy,
            LockTier::Easy => Tier::Easy,
            LockTier::Average => Tier::Average,
            LockTier::Hard => Tier::Hard,
            LockTier::VeryHard => Tier::VeryHard,
            LockTier::NeedsKey => Tier::NeedsKey,
        };
        let skill = Self::effective_security(security, has_skeleton_key);
        100.0 * auto_attempt_probability(difficulty, skill, 0, f32::from(luck), gmst)
    }

    pub fn is_unlocked(&self) -> bool {
        self.tier != LockTier::NeedsKey
            && !self.tumblers_set.is_empty()
            && self.tumblers_set.iter().all(|&set| set)
    }

    /// Attempts to snap tumbler `index` with normalized `timing_error` (`0.0` = dead center).
    /// `rng_roll` is a uniform sample in `[0.0, 1.0)`.
    pub fn attempt_tumbler(
        &mut self,
        index: usize,
        timing_error: f32,
        security: u8,
        rng_roll: f32,
    ) -> TumblerResult {
        if self.tier == LockTier::NeedsKey {
            return TumblerResult::NeedsKey;
        }
        if !self.has_skeleton_key && self.picks_remaining == 0 {
            return TumblerResult::NoPicksLeft;
        }
        let Some(&already) = self.tumblers_set.get(index) else {
            return TumblerResult::InvalidTumbler;
        };
        if already {
            return TumblerResult::AlreadySet;
        }

        let window = Self::timing_window(security, self.has_skeleton_key);
        if timing_error.abs() <= window {
            self.tumblers_set[index] = true;
            let unlocked = self.is_unlocked();
            let xp = if unlocked { XP_LOCKPICK_SUCCESS } else { 1.5 };
            return TumblerResult::TumblerSet {
                index,
                unlocked,
                security_xp: xp,
            };
        }

        let bc = Self::break_chance(security, self.tier, self.has_skeleton_key);
        let pick_broke = !self.has_skeleton_key && rng_roll < bc;
        let mut tumblers_dropped = 0usize;
        if pick_broke {
            self.picks_remaining = self.picks_remaining.saturating_sub(1);
            // Higher Security retains more already-set tumblers on a break (Master retains all).
            let max_drop = match security {
                100.. => 0,
                75..=99 => 1,
                50..=74 => 2,
                25..=49 => 3,
                _ => self.tumblers_set.len(),
            };
            for slot in self.tumblers_set.iter_mut().rev() {
                if tumblers_dropped >= max_drop {
                    break;
                }
                if *slot {
                    *slot = false;
                    tumblers_dropped += 1;
                }
            }
        }

        TumblerResult::Missed {
            index,
            pick_broke,
            picks_remaining: self.picks_remaining,
            tumblers_dropped,
        }
    }

    /// Executes an Auto-Attempt using `rng_roll` in `[0.0, 100.0)`.
    pub fn auto_attempt(
        &mut self,
        security: u8,
        luck: u8,
        rng_roll: f32,
    ) -> AutoAttemptResult {
        self.auto_attempt_with_gmst(
            security, luck, rng_roll, &crate::gmst::OblivionGmstTable::canonical_defaults(),
        )
    }

    pub fn auto_attempt_with_gmst(
        &mut self,
        security: u8,
        luck: u8,
        rng_roll: f32,
        gmst: &crate::gmst::OblivionGmstTable,
    ) -> AutoAttemptResult {
        if self.tier == LockTier::NeedsKey {
            return AutoAttemptResult::NeedsKey;
        }
        if !self.has_skeleton_key && self.picks_remaining == 0 {
            return AutoAttemptResult::NoPicksLeft;
        }
        let chance_pct = Self::auto_attempt_chance_with_gmst(
            security, self.tier, self.has_skeleton_key, luck, gmst,
        );
        if rng_roll < chance_pct {
            self.tumblers_set.fill(true);
            AutoAttemptResult::Unlocked {
                chance_pct,
                security_xp: XP_LOCKPICK_SUCCESS,
            }
        } else {
            let pick_broke = !self.has_skeleton_key;
            if pick_broke {
                self.picks_remaining = self.picks_remaining.saturating_sub(1);
            }
            AutoAttemptResult::Failed {
                chance_pct,
                pick_broke,
                picks_remaining: self.picks_remaining,
            }
        }
    }
}


/// Buy price multiplier (`>= 1.0` typically; clamped `[0.55, 2.50]`).
pub fn buy_price_mult(
    player_mercantile: u8,
    merchant_mercantile: u8,
    disposition: u8,
    haggle_pct: f32,
) -> f32 {
    let diff = f32::from(merchant_mercantile.min(100)) - f32::from(player_mercantile.min(100));
    let disp_mod = disposition_price_modifier(disposition);
    let base = (1.15 + diff * 0.005) * disp_mod;
    let haggle = 1.0 - (haggle_pct.clamp(-50.0, 50.0) / 100.0);
    (base * haggle).clamp(0.55, 2.50)
}

/// Sell price multiplier (clamped `[0.15, 1.00]`).
pub fn sell_price_mult(
    player_mercantile: u8,
    merchant_mercantile: u8,
    disposition: u8,
    haggle_pct: f32,
) -> f32 {
    let diff = f32::from(player_mercantile.min(100)) - f32::from(merchant_mercantile.min(100));
    let disp_mod = 2.0 - disposition_price_modifier(disposition);
    let base = (0.50 + diff * 0.0035) * disp_mod;
    let haggle = 1.0 + (haggle_pct.clamp(-50.0, 50.0) / 100.0);
    (base * haggle).clamp(0.15, 1.00)
}

/// Whether a merchant accepts a haggle slider percentage (`0..=50`%).
pub fn haggle_accepted(
    player_mercantile: u8,
    player_personality: u8,
    merchant_mercantile: u8,
    disposition: u8,
    haggle_pct: f32,
) -> bool {
    if haggle_pct <= 0.0 {
        return true;
    }
    let max_pct = (f32::from(player_mercantile.min(100)) * 0.35)
        + (f32::from(player_personality.min(100)) * 0.10)
        + (f32::from(disposition.min(100)) * 0.25)
        - (f32::from(merchant_mercantile.min(100)) * 0.30);
    haggle_pct <= max_pct.clamp(0.0, 50.0)
}

/// Evaluated Mercantile barter quote.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct BarterQuote {
    pub unit_price: i32,
    pub total_price: i32,
    pub multiplier: f32,
    pub accepted: bool,
    pub disposition_delta: i32,
    pub mercantile_xp: f32,
}

/// Evaluates a buy or sell barter transaction with the Oblivion haggle slider.
#[allow(clippy::too_many_arguments)]
pub fn evaluate_barter(
    base_value: i32,
    quantity: i32,
    is_buy: bool,
    player_mercantile: u8,
    player_personality: u8,
    merchant_mercantile: u8,
    disposition: u8,
    haggle_pct: f32,
) -> BarterQuote {
    let mult = if is_buy {
        buy_price_mult(player_mercantile, merchant_mercantile, disposition, haggle_pct)
    } else {
        sell_price_mult(player_mercantile, merchant_mercantile, disposition, haggle_pct)
    };
    let unit_price = (base_value.max(1) as f32 * mult).round().max(1.0) as i32;
    let total_price = unit_price.saturating_mul(quantity.max(1));
    let accepted = haggle_accepted(
        player_mercantile,
        player_personality,
        merchant_mercantile,
        disposition,
        haggle_pct,
    );
    let disposition_delta = if accepted { 0 } else { -2 };
    let mercantile_xp = if accepted { 1.0 + (quantity.max(1) as f32 * 0.1).min(3.0) } else { 0.0 };
    BarterQuote {
        unit_price,
        total_price,
        multiplier: mult,
        accepted,
        disposition_delta,
        mercantile_xp,
    }
}

/// Oblivion training gold cost scaled by the target skill level (`skill * 10..skill * 100` tiers).
pub const fn training_cost(current_skill: u8) -> i32 {
    let target = (current_skill as i32) + 1;
    let mult = match target {
        0..=24 => 10,
        25..=49 => 25,
        50..=74 => 50,
        75..=89 => 75,
        _ => 100,
    };
    target * mult
}

/// Outcome of requesting one skill training session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TrainingOutcome {
    NotOblivion,
    LevelCapReached { used: u8, max: u8 },
    TrainerCapReached { current_skill: u8, trainer_max: u8 },
    SkillMaxed,
    InsufficientGold { cost: i32, available: i32 },
    Trained {
        skill: OblivionSkill,
        new_level: u8,
        gold_paid: i32,
        sessions_used: u8,
    },
}


/// Parameters for an Oblivion Sleep or Wait action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SleepWaitRequest {
    pub hours: u32,
    pub is_sleep: bool,
    pub hostile_nearby: bool,
    pub bed_allows_sleep: bool,
    pub in_air_or_water: bool,
}

/// Result of executing an Oblivion Sleep or Wait action.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum SleepWaitResult {
    NotOblivion,
    BlockedHostiles,
    BlockedNotAllowed,
    Completed {
        hours_elapsed: u32,
        new_hour: f32,
        days_advanced: u32,
        health_restored: f32,
        magicka_restored: f32,
        fatigue_restored: f32,
        ready_to_level_up: bool,
    },
}


/// Mountable horse definition.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HorseDef {
    pub form_id: FormId,
    pub name: String,
    /// Relative movement speed multiplier (e.g., `1.8` Shadowmere / Paint Horse).
    pub speed_mult: f32,
}

/// Effective movement speed multiplier while riding a horse.
pub fn mounted_speed_multiplier(horse_speed_mult: f32, player_speed: u8) -> f32 {
    let base = horse_speed_mult.clamp(1.0, 3.0);
    let bonus = 1.0 + f32::from(player_speed.min(100)) * 0.002;
    base * bonus
}

/// Eligibility inputs for Oblivion fast travel.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FastTravelCheck {
    pub in_combat: bool,
    pub is_interior: bool,
    pub in_oblivion_gate_interior: bool,
    pub encumbered: bool,
    pub jumping_or_falling: bool,
    pub mounted: bool,
    pub cell_forbids_travel: bool,
}

/// Reasons Oblivion fast travel can be blocked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum FastTravelBlockReason {
    InCombat,
    Interior,
    OblivionGate,
    Encumbered,
    Airborne,
    CellForbidsTravel,
}

/// Evaluates Oblivion fast-travel eligibility. Riding a horse is explicitly permitted
/// (mounted fast travel transports the player's mount with them).
pub const fn can_fast_travel(check: &FastTravelCheck) -> Result<(), FastTravelBlockReason> {
    if check.in_oblivion_gate_interior {
        return Err(FastTravelBlockReason::OblivionGate);
    }
    if check.is_interior {
        return Err(FastTravelBlockReason::Interior);
    }
    if check.cell_forbids_travel {
        return Err(FastTravelBlockReason::CellForbidsTravel);
    }
    if check.in_combat {
        return Err(FastTravelBlockReason::InCombat);
    }
    if check.encumbered {
        return Err(FastTravelBlockReason::Encumbered);
    }
    if check.jumping_or_falling {
        return Err(FastTravelBlockReason::Airborne);
    }
    Ok(())
}

#[test]
fn t41_auto_attempt_matches_the_shared_probability_and_fails_honestly() {
    use crate::economy_social::{auto_attempt_probability, OblivionLockTier};
    use crate::gmst::{GmstValue, OblivionGmstTable};

    assert_eq!(LockTier::from_xloc_level(99), LockTier::VeryHard);
    assert_eq!(LockTier::from_xloc_level(100), LockTier::NeedsKey);
    let defaults = OblivionGmstTable::canonical_defaults();
    let tier = LockTier::VeryEasy;
    let chance = LockpickSession::auto_attempt_chance(9, tier, false, 50);
    assert_eq!(chance, 100.0 * auto_attempt_probability(OblivionLockTier::VeryEasy, 9, 0, 50., &defaults));
    let mut lock = LockpickSession::new(tier, 1, false);
    assert!(matches!(lock.auto_attempt(9, 50, chance), AutoAttemptResult::Failed {
        pick_broke: true, picks_remaining: 0, ..
    }));
    assert_eq!(lock.auto_attempt(9, 50, 0.), AutoAttemptResult::NoPicksLeft);

    let modified = OblivionGmstTable::from_esm_overrides([
        ("fLockPickAutoOffset".into(), GmstValue::Float(12.)),
        ("fLockPickAutoDifficulty".into(), GmstValue::Float(-0.25)),
    ]);
    let mut other = LockpickSession::new(tier, 1, false);
    assert!(matches!(
        other.auto_attempt_with_gmst(9, 50, chance, &modified),
        AutoAttemptResult::Unlocked { chance_pct, .. } if chance_pct > chance
    ));
}
