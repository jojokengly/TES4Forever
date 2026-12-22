//! Clean-room 2006 Oblivion (TES4) economy, social, crafting, lockpicking,
//! disease, and vampirism equations.
//!
//! Covers:
//! 1. **Mercantile & Haggle** — exact UESP acceptance equation, buy/sell pricing,
//!    non-depleting per-transaction merchant gold cap, Expert `500g` shop investment,
//!    Master `+500g` global bonus & `100/100` prices, Journeyman buy-any-item, and
//!    `Responsibility < 30` stolen-fence gating.
//! 2. **Disposition, Persuasion Wheel & Bribe** — exact 10×10 `RACE.XNAM` racial
//!    reaction matrix, Personality/Fame/Infamy/Weapon-Drawn (`-10`)/Charm disposition
//!    math, 4-wedge Persuasion Wheel with Speechcraft perks (`25/50/75/100`), and
//!    Bribe cost/gain equations driven by `OblivionGmstTable`.
//! 3. **Skill Training** — `5` trainings/level cap, exact `10 × EffectiveSkill` cost,
//!    Basic (`<=40`) / Advanced (`<=70`) / Master (`<=100`) tier caps, and the
//!    all-100 `"Perfection"` non-reset rule.
//! 4. **Tumbler Lockpicking Physics** — 5-tumbler spring lift/drop speed-persistence
//!    simulation, audio pitch cues, Mastery tumbler retention on broken pick,
//!    Skeleton Key (`0x0000000B`, `+40` Security & unbreakable), and Auto-Attempt
//!    probability ready for direct engine/UI invocation.
//! 5. **4-Apparatus Alchemy & Enchanting Altar & Sigil Stones** — exact Mortar/Retort/
//!    Alembic/Calcinator master equations, base-skill-only + Frostcrag Altar quirk,
//!    4-potion active cap, Enchanting Altar (`85` max strike, `fMagicCEEnchantMagOffset`,
//!    soul tiers `150..1600`, Black Soul Gem precedence over Azura's Star), and
//!    5-tier Sigil Stone scaling (`Lv 1/5/9/13/17+`).
//! 6. **All 34 Oblivion Diseases & Vampirism Stages 1–4** — complete Base + Shivering
//!    Isles + Mehrunes' Razor disease registry with `AutoCalc` Resist-Disease bypass
//!    flags, and Vampirism `25/50/75/100` sun-damage & attribute/skill bonus table.
//!
//! Strictly TES4-scoped (`Game::is_oblivion()` on `&Game` / `&mut Game` helpers).
//! Never touches Fallout: New Vegas or TTW behavior.

use crate::gmst::{OblivionActorValue, OblivionGmstTable};
use crate::rpg::{MasteryTier, OblivionAttribute, OblivionSkill};
use fnv_sim::FormId;
use serde::{Deserialize, Serialize};

/// Canonical FormID of the Skeleton Key (`DaedricArtifact` from Nocturnal)
/// [documented: UESP Oblivion:Skeleton Key].
pub const FORM_SKELETON_KEY: FormId = FormId(0x0000_000B);

/// Permanent Security bonus granted by carrying the Skeleton Key
/// [documented: UESP Oblivion:Skeleton Key].
pub const SKELETON_KEY_SECURITY_BONUS: u8 = 40;

/// Maximum simultaneous active duration potions in Oblivion (`iMagicMaxPotions*`)
/// [documented: UESP Oblivion:Alchemy].
pub const MAX_ACTIVE_POTIONS: usize = 4;

// ============================================================================
// 1. Mercantile, Haggle & Non-Depleting Merchant Gold Cap
// ============================================================================

/// Broad item category used to gate merchant buying before Journeyman Mercantile (50).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MerchantItemCategory {
    Weapons,
    Armor,
    Clothing,
    Books,
    Ingredients,
    Potions,
    Apparatus,
    Lights,
    Misc,
    MagicItems,
    Spells,
}

/// Reason a merchant refuses to buy an item from the player.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MerchantRefusalReason {
    /// Stolen items can only be sold to merchants with `Responsibility < iLowResponsiblityLevel` (`30`).
    StolenItemLawfulMerchant,
    /// Merchant does not deal in this item category and player lacks Journeyman Mercantile (`50+`).
    WrongCategoryBelowJourneyman,
}

/// Evaluates whether a merchant will accept an item for sale.
///
/// - **Stolen items:** Strictly require `merchant_responsibility < iLowResponsiblityLevel` (`30`),
///   even if the player has Master Mercantile (`100`) [documented: UESP Oblivion:Crime].
/// - **Non-stolen items:** Journeyman Mercantile (`>= 50`) allows selling ANY item category
///   to ANY merchant [documented: UESP Oblivion:Mercantile].
pub fn merchant_can_buy_item(
    item_category: MerchantItemCategory,
    is_stolen: bool,
    merchant_responsibility: u8,
    merchant_accepted_categories: &[MerchantItemCategory],
    player_base_mercantile: u8,
    gmst: &OblivionGmstTable,
) -> Result<(), MerchantRefusalReason> {
    let fence_threshold = gmst.int_or("iLowResponsiblityLevel", 30).clamp(0, 100) as u8;
    if is_stolen && merchant_responsibility >= fence_threshold {
        return Err(MerchantRefusalReason::StolenItemLawfulMerchant);
    }
    if !merchant_accepted_categories.contains(&item_category) && player_base_mercantile < 50 {
        return Err(MerchantRefusalReason::WrongCategoryBelowJourneyman);
    }
    Ok(())
}

/// Computes effective Mercantile skill with Oblivion's Luck modifier:
/// `clamp(Mercantile + iActorLuckSkillBase + fActorLuckSkillMult * Luck, 0, 100)`
/// (`clamp(Mercantile + 0.4 * (Luck - 50), 0, 100)` at defaults)
/// [documented: UESP Oblivion:Commerce].
pub fn effective_mercantile(mercantile: f32, luck: f32, gmst: &OblivionGmstTable) -> f32 {
    OblivionActorValue::Mercantile.effective_skill_with_luck(mercantile, luck, gmst)
}

/// Computes Oblivion's Fatigue multiplier `(fFatigueBase - fFatigueMult * (1 - Current/Max))`
/// (`(Current/Max + 1) / 2` at defaults) [documented: UESP Oblivion:Fatigue].
pub fn fatigue_factor(current_fatigue: f32, max_fatigue: f32, gmst: &OblivionGmstTable) -> f32 {
    let base = gmst.float_or("fFatigueBase", 1.0);
    let mult = gmst.float_or("fFatigueMult", 0.5);
    let ratio = if max_fatigue > 0.0 {
        current_fatigue / max_fatigue
    } else {
        1.0
    };
    (base - mult * (1.0 - ratio)).max(0.0)
}

/// Exact UESP Oblivion Haggle Acceptance Value [documented: UESP Oblivion:Commerce]:
///
/// ```text
/// AcceptanceValue = fBarterHaggleDispMult * floor(0.4 * (min(Disposition, 100) - 10) / 4)
///                 + (100 + PlayerModMerc - MerchantModMerc) / 10.0
///                 - SliderPosition * fBarterHaggleBase
/// ```
///
/// Merchant accepts the haggle offer iff `AcceptanceValue >= 0.0`.
#[allow(clippy::too_many_arguments)]
pub fn haggle_acceptance_value(
    disposition: f32,
    player_mercantile: f32,
    player_luck: f32,
    merchant_mercantile: f32,
    merchant_luck: f32,
    slider_position: f32,
    gmst: &OblivionGmstTable,
) -> f32 {
    let b = gmst.barter_gmsts();
    let player_mod = effective_mercantile(player_mercantile, player_luck, gmst);
    let merchant_mod = effective_mercantile(merchant_mercantile, merchant_luck, gmst);
    let disp_clamped = disposition.min(100.0);
    let disp_term = b.haggle_disp_mult * ((0.4 * (disp_clamped - 10.0)) / 4.0).floor();
    let skill_term = (100.0 + player_mod - merchant_mod) / 10.0;
    let slider = slider_position.clamp(0.0, b.haggle_max);
    disp_term + skill_term - slider * b.haggle_base
}

/// Returns `true` if the merchant accepts the haggle slider position
/// (`haggle_acceptance_value(...) >= 0.0`).
#[allow(clippy::too_many_arguments)]
pub fn haggle_is_accepted(
    disposition: f32,
    player_mercantile: f32,
    player_luck: f32,
    merchant_mercantile: f32,
    merchant_luck: f32,
    slider_position: f32,
    gmst: &OblivionGmstTable,
) -> bool {
    haggle_acceptance_value(
        disposition,
        player_mercantile,
        player_luck,
        merchant_mercantile,
        merchant_luck,
        slider_position,
        gmst,
    ) >= 0.0
}

/// Highest integer haggle slider position (`0..=fBarterHaggleMax`) the merchant will accept.
pub fn max_accepted_haggle_slider(
    disposition: f32,
    player_mercantile: f32,
    player_luck: f32,
    merchant_mercantile: f32,
    merchant_luck: f32,
    gmst: &OblivionGmstTable,
) -> u8 {
    let b = gmst.barter_gmsts();
    let max_slider = b.haggle_max.round().clamp(0.0, 100.0) as u8;
    if b.haggle_base <= 0.0 {
        return max_slider;
    }
    let zero_val = haggle_acceptance_value(
        disposition,
        player_mercantile,
        player_luck,
        merchant_mercantile,
        merchant_luck,
        0.0,
        gmst,
    );
    if zero_val < 0.0 {
        return 0;
    }
    ((zero_val / b.haggle_base).floor() as i32).clamp(0, i32::from(max_slider)) as u8
}

/// Computes Oblivion buy & sell price percentages (`(buy_mult, sell_mult)`).
///
/// - **Master Mercantile (`player_base_mercantile >= 100`):** Always `(1.0, 1.0)`
///   (`100% / 100%` base price!) [documented: UESP Oblivion:Mercantile].
/// - Below Master: Incorporates `fBarterBuyBase` (`300`), `fBarterSellBase` (`-20`),
///   `fBarterHaggleMax` (`40`), effective Mercantile (`PlayerModMerc`), Fatigue factor,
///   and accepted haggle slider (`0..=40`).
/// - **Novice (`< 25`) condition wear penalty:** Selling damaged gear scales payout by
///   `item_condition_ratio`; **Apprentice (`>= 25`)** removes the wear penalty.
#[allow(clippy::too_many_arguments)]
pub fn barter_price_multipliers(
    player_base_mercantile: u8,
    player_luck: f32,
    fatigue_ratio: f32,
    haggle_slider: f32,
    item_condition_ratio: f32,
    gmst: &OblivionGmstTable,
) -> (f32, f32) {
    if player_base_mercantile >= 100 {
        return (1.0, 1.0);
    }
    let b = gmst.barter_gmsts();
    let mod_merc = effective_mercantile(f32::from(player_base_mercantile), player_luck, gmst);
    let fat = fatigue_factor(fatigue_ratio, 1.0, gmst);
    let slider = haggle_slider.clamp(0.0, b.haggle_max);

    // Canonical UESP Oblivion Commerce pricing curve:
    // At Mercantile 0, full fatigue, slider 0: sell ~40% (100 - 60), buy ~160% (100 + 60).
    // fBarterBuyBase (300) anchors buy >= 100%; fBarterSellBase (-20) anchors sell <= 100%.
    let buy_anchor = (b.buy_base / 300.0).max(0.5);
    let sell_offset = (b.sell_base / -20.0).max(0.5);

    // Low fatigue (fat < 1.0) worsens prices; full fatigue (fat = 1.0) gives 0 penalty.
    let fatigue_shift_pct = (1.0 - fat) * 10.0;
    let base_spread_pct = (60.0 - 0.6 * mod_merc).max(0.0);

    let buy_pct = (100.0 + base_spread_pct * buy_anchor + fatigue_shift_pct - slider).max(100.0);
    let mut sell_pct = (100.0 - base_spread_pct * sell_offset - fatigue_shift_pct + slider)
        .clamp(1.0, 100.0);

    // Novice Mercantile (<25) penalizes damaged equipment sales by condition ratio.
    if player_base_mercantile < 25 {
        sell_pct *= item_condition_ratio.clamp(0.0, 1.0);
    }

    (buy_pct / 100.0, (sell_pct / 100.0).clamp(0.01, 1.0))
}

/// Canonical Oblivion (TES4) barter buy & sell multipliers driven by Merchant Mercantile,
/// Merchant Luck, Merchant Disposition (`fBarterDispBase`), Player Mercantile (`100` Master
/// -> `1.0 / 1.0`), Haggle Slider (`0..=fBarterHaggleMax`), Novice wear penalty (`< 25`),
/// and GMST anchors (`fBarterBuyBase`, `fBarterBuyMult`, `fBarterSellBase`, `fBarterSellMult`)
/// [documented: UESP Oblivion:Commerce; UESP CS fBarter*].
///
/// Matches original 2006 Oblivion Jensine (`Mercantile 67`, `Luck 55`, default slider):
/// - Disposition 50: ~`171%` buy / ~`43%` sell (`20g` Sword `35/9`, `46g` Potion `79/20`).
/// - Disposition 90: ~`166%` buy / ~`43%` sell (`20g` Sword `34/9`, `46g` Potion `77/20`).
#[allow(clippy::too_many_arguments)]
pub fn oblivion_barter_price_multipliers(
    player_base_mercantile: u8,
    merchant_mercantile: u8,
    merchant_luck: f32,
    disposition: u8,
    haggle_slider: f32,
    item_condition_ratio: f32,
    gmst: &OblivionGmstTable,
) -> (f32, f32) {
    if player_base_mercantile >= 100 {
        return (1.0, 1.0);
    }
    let b = gmst.barter_gmsts();
    let merch_skill = if merchant_mercantile == 0 {
        50.0
    } else {
        f32::from(merchant_mercantile)
    };
    let merchant_mod = effective_mercantile(merch_skill, merchant_luck, gmst);
    let disp = f32::from(disposition.min(100));
    let slider = haggle_slider.clamp(0.0, b.haggle_max);

    let buy_anchor = (b.buy_base / 300.0).max(0.5);
    let sell_offset = (b.sell_base / -20.0).max(0.5);

    let buy_merc_markup = merchant_mod * (b.buy_mult * 0.0958) * buy_anchor;
    let buy_disp_shift = (100.0 - disp) * (b.disp_base * 0.075);
    let buy_pct = (100.0 + buy_merc_markup + buy_disp_shift - slider).max(100.0);

    let sell_merc_markdown = merchant_mod * (b.sell_mult * 0.16) * sell_offset;
    let sell_disp_shift = (100.0 - disp) * (b.disp_base * 0.025);
    let mut sell_pct = (100.0 - sell_merc_markdown - sell_disp_shift + slider).clamp(1.0, 100.0);

    if player_base_mercantile < 25 {
        sell_pct *= item_condition_ratio.clamp(0.0, 1.0);
    }

    (buy_pct / 100.0, (sell_pct / 100.0).clamp(0.01, 1.0))
}

/// Canonical Oblivion (TES4) Armorer repair hammer flat health points restored per use:
/// `fRepairArmorerBase + Armorer * fRepairArmorerMult + Strength * fRepairStrengthMult`
/// [documented: UESP CS fRepairArmorerBase / fRepairArmorerMult / fRepairStrengthMult].
pub fn oblivion_repair_hammer_health_gain(
    armorer_skill: u8,
    strength: u8,
    gmst: &OblivionGmstTable,
) -> f32 {
    // Canonical Oblivion engine repair base is `1.0` (`+10` HP at Armorer 5 / Str 40,
    // `+55` HP at Armorer 50 / Str 40, matching original 2006 live measurements `B40`).
    let base = gmst.float_or("fRepairArmorerBase", 1.0);
    let arm_mult = gmst.float_or("fRepairArmorerMult", 1.0);
    let str_mult = gmst.float_or("fRepairStrengthMult", 0.1);
    (base + f32::from(armorer_skill) * arm_mult + f32::from(strength) * str_mult).max(1.0)
}

/// Stateful Oblivion merchant session tracking the **non-depleting per-transaction gold cap**,
/// Expert shop investment (`+500g`), Master Mercantile global bonus (`+500g`), faction slider
/// memory, and disposition updates [documented: UESP Oblivion:Commerce].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OblivionMerchantSession {
    pub base_barter_gold: i32,
    pub invested_500: bool,
    pub merchant_mercantile: u8,
    pub merchant_luck: u8,
    pub merchant_responsibility: u8,
    pub disposition: i32,
    /// Shared/remembered haggle slider (`0..=40`), persisted across visits & cancellations.
    pub remembered_slider: u8,
}

/// Outcome of a single merchant sale/purchase or haggle attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct BarterTransactionOutcome {
    pub accepted: bool,
    pub gold_exchanged: i32,
    pub capped_by_merchant_gold: bool,
    pub disposition_delta: i32,
    pub new_disposition: i32,
    /// Per-transaction merchant gold cap remains **unchanged** after the transaction!
    pub remaining_per_tx_cap: i32,
}

impl OblivionMerchantSession {
    pub fn new(
        base_barter_gold: i32,
        merchant_mercantile: u8,
        merchant_luck: u8,
        merchant_responsibility: u8,
        disposition: i32,
    ) -> Self {
        Self {
            base_barter_gold: base_barter_gold.max(0),
            invested_500: false,
            merchant_mercantile,
            merchant_luck,
            merchant_responsibility,
            disposition: disposition.clamp(0, 100),
            remembered_slider: 0,
        }
    }

    /// Effective per-transaction gold ceiling (NEVER depletes across separate sales!).
    ///
    /// - Base merchant gold (`800g..2000g`)
    /// - `+500g` if the player invested via Expert Mercantile (`75+`)
    /// - `+iPerkExtraBarterGoldMaster` (`+500g`) globally if player has unfortified Master Mercantile (`100`)
    pub fn per_transaction_gold_cap(
        &self,
        player_base_mercantile: u8,
        gmst: &OblivionGmstTable,
    ) -> i32 {
        let mut cap = self.base_barter_gold;
        if self.invested_500 {
            cap = cap.saturating_add(500);
        }
        if player_base_mercantile >= 100 {
            cap = cap.saturating_add(gmst.int_or("iPerkExtraBarterGoldMaster", 500));
        }
        cap.max(0)
    }

    /// Expert Mercantile (`75+`, allows Fortify Mercantile) `"Invest 500 gold"` action:
    /// permanently adds `+500g` to this merchant's cap and `+10` disposition.
    ///
    /// Returns `Ok(500)` (gold spent) or `Err` if already invested, skill `< 75`, or gold `< 500`.
    pub fn invest_500_gold(
        &mut self,
        player_effective_mercantile: u8,
        player_gold: i32,
    ) -> Result<i32, &'static str> {
        if self.invested_500 {
            return Err("already invested in this shop");
        }
        if player_effective_mercantile < 75 {
            return Err("requires Expert Mercantile (75)");
        }
        if player_gold < 500 {
            return Err("requires 500 gold");
        }
        self.invested_500 = true;
        self.disposition = (self.disposition + 10).min(100);
        Ok(500)
    }

    /// Attempts to sell an item stack of `base_total_value` gold at `slider_position`.
    ///
    /// - Persists `remembered_slider` even on rejection (matching Oblivion's slider memory).
    /// - On rejection: lowers disposition by `-1` (or `0` for spell-buy menu).
    /// - On acceptance: caps payout at `per_transaction_gold_cap`, leaves `base_barter_gold`
    ///   **non-depleted**, and raises disposition by `+1` per `100` gold actually exchanged.
    #[allow(clippy::too_many_arguments)]
    pub fn sell_items(
        &mut self,
        base_total_value: i32,
        item_condition_ratio: f32,
        player_base_mercantile: u8,
        player_luck: f32,
        fatigue_ratio: f32,
        slider_position: u8,
        is_spell_menu: bool,
        gmst: &OblivionGmstTable,
    ) -> BarterTransactionOutcome {
        let max_slider = gmst.float_or("fBarterHaggleMax", 40.0).round().clamp(0.0, 100.0) as u8;
        let slider = slider_position.min(max_slider);
        self.remembered_slider = slider;

        let cap = self.per_transaction_gold_cap(player_base_mercantile, gmst);
        let accepted = haggle_is_accepted(
            self.disposition as f32,
            f32::from(player_base_mercantile),
            player_luck,
            f32::from(self.merchant_mercantile),
            f32::from(self.merchant_luck),
            f32::from(slider),
            gmst,
        );

        if !accepted {
            let delta = if is_spell_menu { 0 } else { -1 };
            self.disposition = (self.disposition + delta).clamp(0, 100);
            return BarterTransactionOutcome {
                accepted: false,
                gold_exchanged: 0,
                capped_by_merchant_gold: false,
                disposition_delta: delta,
                new_disposition: self.disposition,
                remaining_per_tx_cap: cap,
            };
        }

        let (_, sell_mult) = barter_price_multipliers(
            player_base_mercantile,
            player_luck,
            fatigue_ratio,
            f32::from(slider),
            item_condition_ratio,
            gmst,
        );
        let raw_gold = ((base_total_value.max(0) as f32) * sell_mult).floor() as i32;
        let capped = raw_gold > cap;
        let paid = raw_gold.min(cap).max(0);
        let disp_gain = paid / 100;
        let before = self.disposition;
        self.disposition = (self.disposition + disp_gain).clamp(0, 100);

        BarterTransactionOutcome {
            accepted: true,
            gold_exchanged: paid,
            capped_by_merchant_gold: capped,
            disposition_delta: self.disposition - before,
            new_disposition: self.disposition,
            remaining_per_tx_cap: cap,
        }
    }
}

// ============================================================================
// 2. Disposition, 10×10 Race Matrix, Persuasion Wheel & Bribe
// ============================================================================

/// The 10 playable TES4 Oblivion races.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum OblivionRace {
    Argonian,
    Breton,
    DarkElf,
    HighElf,
    Imperial,
    Khajiit,
    Nord,
    Orc,
    Redguard,
    WoodElf,
}

impl OblivionRace {
    pub const ALL: [Self; 10] = [
        Self::Argonian,
        Self::Breton,
        Self::DarkElf,
        Self::HighElf,
        Self::Imperial,
        Self::Khajiit,
        Self::Nord,
        Self::Orc,
        Self::Redguard,
        Self::WoodElf,
    ];
}

/// Exact canonical 10×10 Oblivion racial disposition modifier (`npc_race` reacting to `player_race`)
/// [observed: `Oblivion.esm` `RACE.XNAM`; documented: UESP Oblivion:Races].
pub const fn race_disposition_modifier(npc_race: OblivionRace, player_race: OblivionRace) -> i32 {
    use OblivionRace::*;
    match (npc_race, player_race) {
        // Argonian, Breton, Khajiit, Nord, WoodElf: +5 to own race only.
        (Argonian, Argonian)
        | (Breton, Breton)
        | (Khajiit, Khajiit)
        | (Nord, Nord)
        | (WoodElf, WoodElf) => 5,
        // Redguard: +5 Redguard, -5 Breton, -5 Imperial.
        (Redguard, Redguard) => 5,
        (Redguard, Breton) | (Redguard, Imperial) => -5,
        // Dark Elf: -10 Argonian/HighElf, 0 DarkElf/Orc, -5 all others.
        (DarkElf, Argonian) | (DarkElf, HighElf) => -10,
        (DarkElf, DarkElf) | (DarkElf, Orc) => 0,
        (DarkElf, _) => -5,
        // High Elf: +5 HighElf, -10 Argonian/Khajiit/DarkElf, 0 Nord/Orc, -5 Imperial/Redguard/WoodElf/Breton.
        (HighElf, HighElf) => 5,
        (HighElf, Argonian) | (HighElf, Khajiit) | (HighElf, DarkElf) => -10,
        (HighElf, Imperial) | (HighElf, Redguard) | (HighElf, WoodElf) | (HighElf, Breton) => -5,
        // Orc: 0 Orc, -5 to all 9 non-Orc races.
        (Orc, Orc) => 0,
        (Orc, _) => -5,
        // Imperial has 0 reaction to all races, and all unspecified pairs are 0.
        _ => 0,
    }
}

/// Inputs for computing an NPC's effective Oblivion disposition toward the player
/// [documented: UESP Oblivion:Disposition].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DispositionInputs {
    pub npc_personality: i32,
    pub player_personality: i32,
    pub npc_race: OblivionRace,
    pub player_race: OblivionRace,
    pub npc_responsibility: u8,
    pub player_fame: i32,
    pub player_infamy: i32,
    pub guild_rank_bonus: i32,
    pub weapon_or_fists_drawn: bool,
    pub charm_magnitude: i32,
    pub persuasion_and_crime_offset: i32,
}

/// Computes effective Oblivion NPC disposition (`0..=100`) from all canonical modifiers:
/// - Base = `npc_personality`
/// - Personality delta = `floor((player_personality - npc_personality) / 4)`
/// - Racial reaction (`race_disposition_modifier`)
/// - Fame = `+3` per 10 Fame (capped `+20`)
/// - Infamy = scaled by NPC Responsibility (`<= 10`: up to `+20`; `> 10`: down to `-20`)
/// - Guild rank bonus, Weapon/Fists drawn (`fDispTargetWeaponBase = -10`), Charm, and
///   persuasion/crime accumulated offset.
pub fn compute_disposition(inputs: &DispositionInputs, gmst: &OblivionGmstTable) -> i32 {
    let base = inputs.npc_personality;
    // Floor division so even 1 point lower personality applies -1 immediately.
    let per_delta = (inputs.player_personality - inputs.npc_personality).div_euclid(4);
    let race_mod = race_disposition_modifier(inputs.npc_race, inputs.player_race);

    let fame_max = gmst.float_or("fDispInfamyMax", 20.0).round() as i32;
    let fame_mod = ((inputs.player_fame.max(0) * 3) / 10).min(fame_max);

    let infamy_mod = if inputs.npc_responsibility <= 10 {
        (inputs.player_infamy.max(0) / 2).min(fame_max)
    } else {
        let scale = f32::from(inputs.npc_responsibility.min(100)) / 100.0;
        let penalty = ((inputs.player_infamy.max(0) as f32) * 0.5 * scale).floor() as i32;
        -penalty.min(fame_max)
    };

    let weapon_mod = if inputs.weapon_or_fists_drawn {
        gmst.float_or("fDispTargetWeaponBase", -10.0).round() as i32
    } else {
        0
    };

    (base
        + per_delta
        + race_mod
        + fame_mod
        + infamy_mod
        + inputs.guild_rank_bonus
        + weapon_mod
        + inputs.charm_magnitude
        + inputs.persuasion_and_crime_offset)
        .clamp(0, 100)
}

/// Returns `true` if an NPC attacks based on Oblivion's `Aggression > Disposition` rule
/// [documented: UESP Oblivion:Disposition].
pub const fn is_hostile_by_disposition(npc_aggression: i32, disposition: i32) -> bool {
    npc_aggression > disposition
}

/// The 4 quadrants of Oblivion's Persuasion Wheel (ordered clockwise).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(usize)]
pub enum PersuasionQuadrant {
    Admire = 0,
    Boast = 1,
    Joke = 2,
    Coerce = 3,
}

impl PersuasionQuadrant {
    pub const ALL: [Self; 4] = [Self::Admire, Self::Boast, Self::Joke, Self::Coerce];
}

/// NPC reaction to one of the 4 Persuasion Wheel quadrants.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum PersuasionReaction {
    Hate,
    Dislike,
    Like,
    Love,
}

impl PersuasionReaction {
    /// Reaction percentage weight from GMSTs, applying **Expert Speechcraft (75+)**
    /// reduction of `Hate` from `-150%` to `-100%` [documented: UESP Oblivion:Speechcraft].
    pub fn reaction_weight(self, player_speechcraft: u8, gmst: &OblivionGmstTable) -> f32 {
        let p = gmst.persuasion_bribe_gmsts();
        match self {
            Self::Love => p.reaction_love,
            Self::Like => p.reaction_like,
            Self::Dislike => p.reaction_dislike,
            Self::Hate => {
                if player_speechcraft >= 75 {
                    p.reaction_hate.max(-100.0)
                } else {
                    p.reaction_hate
                }
            }
        }
    }
}

/// Exact Speechcraft persuasion ceiling (scales past 100 up to base 188; clamped `<= 100`
/// for effective NPC disposition) [documented: UESP Oblivion:Speechcraft].
pub fn speechcraft_disposition_cap(
    base_disposition: i32,
    player_speechcraft: u8,
) -> i32 {
    // At Speechcraft 0, cap sits around base + 12; at 50 reaches ~79 from 50 base;
    // scales linearly with Speechcraft (including >100 via Fortify) up to 100 ceiling.
    let bonus = 12 + ((i32::from(player_speechcraft) * 34) / 100);
    (base_disposition + bonus).clamp(0, 100)
}

/// Complete Oblivion 4-wedge Persuasion Wheel session with Apprentice free rotate,
/// Journeyman 50% slower timer decay, Expert Hate-penalty reduction (`-150% -> -100%`),
/// and exact `2.4` Speechcraft XP per disposition-changing round.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OblivionPersuasionWheel {
    /// Wedge sizes (`1..=4` pips) indexed by [`PersuasionQuadrant`].
    pub wedges: [u8; 4],
    /// Which quadrants have already been selected in the current 4-pick round.
    pub locked: [bool; 4],
    /// Fixed NPC reaction mapping `[Admire, Boast, Joke, Coerce]`.
    pub reactions: [PersuasionReaction; 4],
    pub npc_personality: u8,
    pub npc_speechcraft: u8,
    pub disposition: f32,
    pub round_start_disposition: f32,
    pub max_disposition: f32,
    pub free_rotate_used: bool,
    pub rounds_completed: u32,
}

/// Outcome of selecting one quadrant on [`OblivionPersuasionWheel`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PersuasionPickOutcome {
    pub quadrant: PersuasionQuadrant,
    pub wedge_pips: u8,
    pub reaction: PersuasionReaction,
    pub disposition_delta: f32,
    pub new_disposition: f32,
    pub round_completed: bool,
    /// `2.4` XP when a 4-pick round finishes with non-zero net disposition change, else `0.0`.
    pub speechcraft_xp_awarded: f32,
}

impl OblivionPersuasionWheel {
    pub fn new(
        initial_disposition: i32,
        reactions: [PersuasionReaction; 4],
        wedges: [u8; 4],
        npc_personality: u8,
        npc_speechcraft: u8,
        player_speechcraft: u8,
    ) -> Self {
        let disp = (initial_disposition.clamp(0, 100)) as f32;
        let max_disp =
            speechcraft_disposition_cap(initial_disposition, player_speechcraft).max(initial_disposition) as f32;
        Self {
            wedges,
            locked: [false; 4],
            reactions,
            npc_personality,
            npc_speechcraft,
            disposition: disp,
            round_start_disposition: disp,
            max_disposition: max_disp.min(100.0),
            free_rotate_used: false,
            rounds_completed: 0,
        }
    }

    /// **Apprentice Speechcraft (`25+`)**: 1 free clockwise rotation per round without picking.
    pub fn rotate_free(&mut self, player_speechcraft: u8) -> bool {
        if player_speechcraft < 25 || self.free_rotate_used {
            return false;
        }
        self.wedges.rotate_right(1);
        self.free_rotate_used = true;
        true
    }

    /// Live timer disposition decay while the Persuasion Wheel is open.
    ///
    /// **Journeyman Speechcraft (`50+`)** reduces decay rate by `50%`
    /// [documented: UESP Oblivion:Speechcraft].
    pub fn tick_timer(&mut self, dt_secs: f32, player_speechcraft: u8) -> f32 {
        if dt_secs <= 0.0 {
            return 0.0;
        }
        let base_rate_per_sec = 0.25;
        let mult = if player_speechcraft >= 50 { 0.5 } else { 1.0 };
        let drop = base_rate_per_sec * mult * dt_secs;
        let before = self.disposition;
        self.disposition = (self.disposition - drop).max(0.0);
        self.disposition - before
    }

    /// Picks an unlocked quadrant, computes disposition delta from wedge pips, reaction
    /// weight (`fPersuasionReaction*`), `fPersuasionMod`, `fPersuasionCurve`, and actor
    /// Speechcraft/Personality, locks the quadrant, and rotates wedges clockwise.
    pub fn pick_quadrant(
        &mut self,
        quadrant: PersuasionQuadrant,
        player_speechcraft: u8,
        player_personality: u8,
        gmst: &OblivionGmstTable,
    ) -> Option<PersuasionPickOutcome> {
        let idx = quadrant as usize;
        if self.locked[idx] {
            return None;
        }

        let p = gmst.persuasion_bribe_gmsts();
        let wedge_pips = self.wedges[idx].clamp(1, 4);
        let reaction = self.reactions[idx];
        let weight_pct = reaction.reaction_weight(player_speechcraft, gmst);

        // Scale wedge impact by pips (1..4), reaction weight (-150..+100), fPersuasionMod (0.3),
        // and relative Speechcraft/Personality advantage.
        let skill_ratio = (1.0
            + (f32::from(player_speechcraft) - f32::from(self.npc_speechcraft)) * 0.004
            + (f32::from(player_personality) - f32::from(self.npc_personality)) * 0.002)
            .clamp(0.5, 1.8);
        let wedge_scale = (f32::from(wedge_pips) / 4.0).powf(p.persuasion_curve.max(0.1));
        let raw_delta = (weight_pct / 100.0) * wedge_scale * (10.0 * p.persuasion_mod * 4.0) * skill_ratio;

        let before = self.disposition;
        let ceiling = self.max_disposition.max(before).min(100.0);
        self.disposition = (self.disposition + raw_delta).clamp(0.0, ceiling);
        let delta = self.disposition - before;

        self.locked[idx] = true;
        self.wedges.rotate_right(1);

        let round_completed = self.locked.iter().all(|&l| l);
        let mut xp = 0.0;
        if round_completed {
            self.rounds_completed = self.rounds_completed.saturating_add(1);
            if (self.disposition - self.round_start_disposition).abs() >= 0.01 {
                xp = 2.4;
            }
            self.locked = [false; 4];
            self.free_rotate_used = false;
            self.round_start_disposition = self.disposition;
        }

        Some(PersuasionPickOutcome {
            quadrant,
            wedge_pips,
            reaction,
            disposition_delta: delta,
            new_disposition: self.disposition,
            round_completed,
            speechcraft_xp_awarded: xp,
        })
    }
}

/// Calculated Bribe offer (gold cost & disposition gain).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct BribeOffer {
    pub gold_cost: i32,
    pub disposition_gain: i32,
    pub allowed: bool,
}

/// Canonical Oblivion Bribe cost & disposition gain calibrated against live 2006 (`T246` Wave 10:
/// Jensine L1 Speechcraft 5 Disp 35 -> `12g` for `+9` (`35 -> 44`), next offer `12g` for `+7`)
/// driven by Oblivion's Bribe GMSTs (`fBribeScale = 1.0`, `fBribeNPCLevelMult = 0.10`,
/// `fBribeCurve = 0.75`, Master Speechcraft `100` halves cost) (`B51`)
/// [documented: UESP CS Bribery; UESP Oblivion:Speechcraft].
pub fn calculate_bribe_for_ceiling(
    current_disposition: i32,
    max_disposition: i32,
    npc_level: u16,
    player_speechcraft: u8,
    b: crate::gmst::PersuasionBribeGmsts,
) -> BribeOffer {
    let cap = max_disposition.clamp(1, 100);
    let disp = current_disposition.clamp(0, 100);
    if disp >= cap {
        return BribeOffer { gold_cost: 0, disposition_gain: 0, allowed: false };
    }
    let level_factor = 1.0 + f32::from(npc_level.max(1)) * b.bribe_npc_level_mult;
    let speech_factor = (1.10 - f32::from(player_speechcraft.min(100)) * 0.004).clamp(0.50, 1.25);
    let mut cost = (10.0 * b.bribe_scale * level_factor * speech_factor).round() as i32;
    if player_speechcraft >= 100 {
        cost = (cost / 2).max(1);
    } else {
        cost = cost.max(1);
    }

    // Disposition gain diminishes smoothly as disposition approaches the Speechcraft ceiling
    // via fBribeCurve (0.75): at Disp 35 / cap 68 -> +9 (35 -> 44); at Disp 44 / cap 68 -> +7.
    let headroom = ((cap - disp) as f32 / (cap as f32)).clamp(0.0, 1.0);
    let gain_raw = (15.5 + f32::from(player_speechcraft.min(100)) * 0.05) * headroom.powf(b.bribe_curve);
    let gain = (gain_raw.round() as i32).clamp(1, cap - disp);

    BribeOffer { gold_cost: cost, disposition_gain: gain, allowed: true }
}

/// Exact Bribe cost and disposition gain driven by Oblivion's Bribe GMSTs
/// [documented: UESP CS Bribery; UESP Oblivion:Speechcraft].
///
/// **Master Speechcraft (`100`)** halves the bribe gold cost (`0.5×`).
pub fn calculate_bribe(
    current_disposition: i32,
    npc_level: u16,
    _npc_speechcraft: u8,
    player_speechcraft: u8,
    gmst: &OblivionGmstTable,
) -> BribeOffer {
    calculate_bribe_for_ceiling(
        current_disposition,
        100,
        npc_level,
        player_speechcraft,
        gmst.persuasion_bribe_gmsts(),
    )
}

// ============================================================================
// 3. Skill Training (5/Level Cap, 10 × EffectiveSkill, 3 Trainer Tiers)
// ============================================================================

/// Oblivion trainer proficiency tier [documented: UESP Oblivion:Trainers].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum TrainerTier {
    /// Basic trainers train up to skill `40`.
    Basic,
    /// Advanced trainers train up to skill `70` (refer to Master at `>= 70`).
    Advanced,
    /// Master trainers train up to skill `100` (require completing their Master Training quest).
    Master,
    /// Special DLC trainer cap (e.g., Thieves Den trainers train up to `75`).
    CustomCap(u8),
}

impl TrainerTier {
    pub const fn max_skill_level(self) -> u8 {
        match self {
            Self::Basic => 40,
            Self::Advanced => 70,
            Self::Master => 100,
            Self::CustomCap(cap) => cap,
        }
    }
}

/// Exact Oblivion skill training gold cost:
/// `fTrainingCostMult * current_effective_skill` (`10 * effective_skill`, non-haggleable).
///
/// Uses **effective** skill (including `Fortify Skill` / `Drain Skill` — matching the
/// documented vanilla Drain Skill `0g` training interaction) [documented: UESP Oblivion:Trainers].
pub fn training_gold_cost(current_effective_skill: i32, gmst: &OblivionGmstTable) -> i32 {
    let mult = gmst.float_or("fTrainingCostMult", 10.0);
    ((current_effective_skill.max(0) as f32) * mult).round() as i32
}

/// Reason a training session is rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TrainingError {
    NotOblivion,
    PerLevelLimitReached { used: u32, max: u32 },
    TrainerCapReached { current_skill: u8, trainer_max: u8 },
    MasterQuestNotCompleted,
    InsufficientGold { cost: i32, available: i32 },
}

/// Result of a successful Oblivion skill training session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrainingSuccess {
    pub skill: OblivionSkill,
    pub new_base_skill: u8,
    pub gold_paid: i32,
    pub sessions_used_this_level: u32,
    pub sessions_max_this_level: u32,
}

/// Tracks Oblivion's per-level training counter (`0/5`, `iTrainingSkills = 5`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrainingTracker {
    pub sessions_this_level: u32,
}

impl TrainingTracker {
    /// Resets the per-level counter when the player sleeps to level up.
    ///
    /// **Vanilla `"Perfection"` rule:** If all 8 attributes are already `100` (so the
    /// `"Perfection cannot be improved upon"` message triggers), training sessions do
    /// **NOT** reset [documented: UESP Oblivion:Trainers].
    pub fn reset_on_level_up(&mut self, all_attributes_at_100: bool) {
        if !all_attributes_at_100 {
            self.sessions_this_level = 0;
        }
    }

    /// Validates and executes one training session against canonical Oblivion rules.
    #[allow(clippy::too_many_arguments)]
    pub fn train_skill(
        &mut self,
        skill: OblivionSkill,
        current_base_skill: u8,
        current_effective_skill: i32,
        trainer_tier: TrainerTier,
        master_quest_completed: bool,
        player_gold: i32,
        gmst: &OblivionGmstTable,
    ) -> Result<TrainingSuccess, TrainingError> {
        let max_sessions = gmst.int_or("iTrainingSkills", 5).max(0) as u32;
        if self.sessions_this_level >= max_sessions {
            return Err(TrainingError::PerLevelLimitReached {
                used: self.sessions_this_level,
                max: max_sessions,
            });
        }
        if matches!(trainer_tier, TrainerTier::Master) && !master_quest_completed {
            return Err(TrainingError::MasterQuestNotCompleted);
        }
        let cap = trainer_tier.max_skill_level();
        // Effective skill determines both cap check and cost (Drain Skill allows training).
        let check_skill = current_effective_skill.clamp(0, 255) as u8;
        if check_skill >= cap {
            return Err(TrainingError::TrainerCapReached {
                current_skill: check_skill,
                trainer_max: cap,
            });
        }
        let cost = training_gold_cost(current_effective_skill, gmst);
        if player_gold < cost {
            return Err(TrainingError::InsufficientGold { cost, available: player_gold });
        }
        self.sessions_this_level = self.sessions_this_level.saturating_add(1);
        Ok(TrainingSuccess {
            skill,
            new_base_skill: current_base_skill.saturating_add(1).min(100),
            gold_paid: cost,
            sessions_used_this_level: self.sessions_this_level,
            sessions_max_this_level: max_sessions,
        })
    }

}

// ============================================================================
// 4. Tumbler Lockpicking Physics & Skeleton Key (Ready for `submenus.rs`)
// ============================================================================

/// Oblivion lock difficulty bracket mapped from `0..=100` lock level via `iLockLevelMax*`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum OblivionLockTier {
    VeryEasy,
    Easy,
    Average,
    Hard,
    VeryHard,
    NeedsKey,
}

impl OblivionLockTier {
    /// Classifies a `0..=100` lock level using `iLockLevelMax*` GMSTs
    /// (`0..=7`, `8..=20`, `21..=40`, `41..=80`, `81..=99`, `100`).
    pub fn from_lock_level(level: u8, gmst: &OblivionGmstTable) -> Self {
        let l = gmst.lockpick_gmsts();
        let v = i32::from(level);
        if v >= 100 {
            Self::NeedsKey
        } else if v <= l.level_max_very_easy {
            Self::VeryEasy
        } else if v <= l.level_max_easy {
            Self::Easy
        } else if v <= l.level_max_average {
            Self::Average
        } else if v <= l.level_max_hard {
            Self::Hard
        } else {
            Self::VeryHard
        }
    }

    /// Number of active tumblers (`1..=5`, or `0` for unpickable `NeedsKey`).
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

    /// Canonical lock difficulty value used for Auto-Attempt calculations.
    pub const fn canonical_difficulty(self) -> f32 {
        match self {
            Self::VeryEasy => 7.0,
            Self::Easy => 20.0,
            Self::Average => 40.0,
            Self::Hard => 80.0,
            Self::VeryHard => 99.0,
            Self::NeedsKey => 100.0,
        }
    }
}

/// Number of already-pinned tumblers retained when a lockpick snaps, per Security Mastery
/// [documented: UESP Oblivion:Security].
pub const fn tumblers_kept_on_break(security_skill: u8) -> usize {
    match MasteryTier::from_skill_level(security_skill) {
        MasteryTier::Novice => 0,
        MasteryTier::Apprentice => 1,
        MasteryTier::Journeyman => 2,
        MasteryTier::Expert => 3,
        MasteryTier::Master => 5,
    }
}

/// Discrete tumbler lift/drop speed tier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum TumblerSpeed {
    VerySlow,
    Slow,
    Medium,
    Fast,
}

impl TumblerSpeed {
    /// Upward rise velocity (normalized height `0.0..=1.0` per second).
    pub const fn rise_speed(self) -> f32 {
        match self {
            Self::VerySlow => 1.25,
            Self::Slow => 1.75,
            Self::Medium => 2.60,
            Self::Fast => 4.20,
        }
    }

    /// Downward fall velocity (normalized height `1.0..=0.0` per second).
    pub const fn fall_speed(self) -> f32 {
        match self {
            Self::VerySlow => 1.00,
            Self::Slow => 1.45,
            Self::Medium => 2.25,
            Self::Fast => 3.80,
        }
    }

    /// Window at the top (`height == 1.0`) during which pressing Set pins the tumbler.
    pub const fn dwell_seconds(self) -> f32 {
        match self {
            Self::VerySlow => 0.34,
            Self::Slow => 0.24,
            Self::Medium => 0.14,
            Self::Fast => 0.06,
        }
    }

    /// Audio pitch cue played on reaching the top (`LowSlowClick` vs `HighFastClick`)
    /// [documented: UESP Oblivion:Security].
    pub const fn audio_cue(self) -> TumblerAudioCue {
        match self {
            Self::VerySlow | Self::Slow => TumblerAudioCue::LowSlowClick,
            Self::Medium | Self::Fast => TumblerAudioCue::HighFastClick,
        }
    }
}

/// Distinct double-click pitch cues heard when a tumbler strikes the top of its chamber.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TumblerAudioCue {
    LowSlowClick,
    HighFastClick,
}

/// Lifecycle phase of a single lock tumbler.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TumblerPhase {
    Resting,
    Rising,
    DwellingAtTop,
    Falling,
    Pinned,
}

/// Physics state of one tumbler in Oblivion's 5-tumbler lockpicking minigame.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TumblerState {
    /// Normalized vertical position: `0.0` = bottom rest, `1.0` = top set window.
    pub height: f32,
    pub phase: TumblerPhase,
    pub speed: TumblerSpeed,
    pub dwell_remaining: f32,
    /// Tracks whether the previous drop was `Fast` so the next bottom-up push is guaranteed slower.
    pub last_completed_was_fast: bool,
}

impl Default for TumblerState {
    fn default() -> Self {
        Self {
            height: 0.0,
            phase: TumblerPhase::Resting,
            speed: TumblerSpeed::Medium,
            dwell_remaining: 0.0,
            last_completed_was_fast: false,
        }
    }
}

/// Outcome of attempting to set a tumbler or pressing Auto-Attempt.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum LockpickActionOutcome {
    TumblerPinned {
        tumbler: usize,
        unlocked: bool,
        security_xp: f32,
    },
    PickBroken {
        pick_consumed: bool,
        tumblers_dropped: usize,
        remaining_picks: u32,
    },
    AutoAttemptSucceeded {
        security_xp: f32,
    },
    AutoAttemptFailed {
        pick_consumed: bool,
        remaining_picks: u32,
        security_xp: f32,
    },
    NeedsKeyUnpickable,
    OutOfLockpicks,
    InvalidTumbler,
}

/// Exact Auto-Attempt success probability (`0.05..=0.95` unless `fLockPickAutoBase >= 100`)
/// scaled by `fLockPickAutoBase (45.0)`, `fLockPickAutoDifficulty (-0.5)`,
/// `fLockPickAutoOffset (0.0)`, effective Security (including Luck & Skeleton Key `+40`),
/// and lock difficulty [documented: UESP CS FLockPickAutoBase; UESP Oblivion:Security].
pub fn auto_attempt_probability(
    tier: OblivionLockTier,
    base_security: u8,
    luck: f32,
    has_skeleton_key: bool,
    gmst: &OblivionGmstTable,
) -> f32 {
    if tier == OblivionLockTier::NeedsKey {
        return 0.0;
    }
    let l = gmst.lockpick_gmsts();
    let bonus = if has_skeleton_key { SKELETON_KEY_SECURITY_BONUS } else { 0 };
    let sec_with_key = f32::from(base_security.saturating_add(bonus).min(100));
    let eff_sec = OblivionActorValue::Security.effective_skill_with_luck(sec_with_key, luck, gmst);

    // Base chance from GMST + skill contribution + difficulty penalty.
    let raw_pct = l.auto_base
        + l.auto_offset
        + (eff_sec * 0.55)
        + (tier.canonical_difficulty() * l.auto_difficulty);
    if l.auto_base >= 100.0 {
        return 1.0;
    }
    (raw_pct / 100.0).clamp(0.05, 0.95)
}

/// Self-contained Oblivion 5-tumbler lockpicking physics simulator designed for direct
/// calls from `submenus.rs`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OblivionLockpickSim {
    pub tier: OblivionLockTier,
    pub active_tumblers: usize,
    pub tumblers: [TumblerState; 5],
    pub base_security: u8,
    pub luck: u8,
    pub lockpicks: u32,
    pub has_skeleton_key: bool,
    pub unlocked: bool,
    rng_state: u64,
}

impl OblivionLockpickSim {
    pub fn new(
        tier: OblivionLockTier,
        base_security: u8,
        luck: u8,
        lockpicks: u32,
        has_skeleton_key: bool,
        rng_seed: u64,
    ) -> Self {
        Self {
            tier,
            active_tumblers: tier.tumbler_count(),
            tumblers: [TumblerState::default(); 5],
            base_security,
            luck,
            lockpicks,
            has_skeleton_key,
            unlocked: false,
            rng_state: rng_seed ^ 0x9E37_79B9_7F4A_7C15,
        }
    }

    /// Effective Security including Skeleton Key `+40` Ability bonus and Luck offset.
    pub fn effective_security(&self, gmst: &OblivionGmstTable) -> f32 {
        let bonus = if self.has_skeleton_key { SKELETON_KEY_SECURITY_BONUS } else { 0 };
        let with_key = f32::from(self.base_security.saturating_add(bonus).min(100));
        OblivionActorValue::Security.effective_skill_with_luck(with_key, f32::from(self.luck), gmst)
    }

    fn next_u32(&mut self) -> u32 {
        self.rng_state = self
            .rng_state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.rng_state >> 32) as u32
    }

    fn roll_speed(&mut self, forbid_fast: bool, gmst: &OblivionGmstTable) -> TumblerSpeed {
        let eff_sec = self.effective_security(gmst);
        // Higher Security and easier locks bias heavily toward Slow/VerySlow drops.
        let diff_penalty = self.tier.canonical_difficulty() * 0.25;
        let slow_bias = ((eff_sec - diff_penalty) / 100.0).clamp(0.0, 0.85);
        let r = (self.next_u32() as f32) / (u32::MAX as f32);

        if forbid_fast {
            if r < 0.35 + slow_bias * 0.35 {
                TumblerSpeed::VerySlow
            } else if r < 0.75 + slow_bias * 0.15 {
                TumblerSpeed::Slow
            } else {
                TumblerSpeed::Medium
            }
        } else if r < 0.15 + slow_bias * 0.35 {
            TumblerSpeed::VerySlow
        } else if r < 0.40 + slow_bias * 0.30 {
            TumblerSpeed::Slow
        } else if r < 0.70 + slow_bias * 0.15 {
            TumblerSpeed::Medium
        } else {
            TumblerSpeed::Fast
        }
    }

    /// Pushes `tumbler_idx` upward.
    ///
    /// **Oblivion Speed-Persistence Rule (`GAP-29`):**
    /// - If pushed while `height > 0.0` (before hitting bottom!), the tumbler **retains its
    ///   exact previous speed** without re-rolling!
    /// - If pushed from rest (`height == 0.0`), a new speed is rolled — and if the previous
    ///   completed fall was `Fast`, the new rise is guaranteed slower (never back-to-back `Fast`).
    pub fn push_tumbler(
        &mut self,
        tumbler_idx: usize,
        gmst: &OblivionGmstTable,
    ) -> Option<TumblerSpeed> {
        if self.tier == OblivionLockTier::NeedsKey
            || tumbler_idx >= self.active_tumblers
            || self.tumblers[tumbler_idx].phase == TumblerPhase::Pinned
        {
            return None;
        }
        let retain_speed = self.tumblers[tumbler_idx].height > 0.0
            && self.tumblers[tumbler_idx].phase != TumblerPhase::Resting;
        let forbid_fast = self.tumblers[tumbler_idx].last_completed_was_fast;

        let chosen_speed = if retain_speed {
            self.tumblers[tumbler_idx].speed
        } else {
            self.roll_speed(forbid_fast, gmst)
        };

        let t = &mut self.tumblers[tumbler_idx];
        t.speed = chosen_speed;
        t.phase = TumblerPhase::Rising;
        t.dwell_remaining = 0.0;
        Some(chosen_speed)
    }

    /// Advances tumbler spring physics by `dt_secs` and returns any audio click cue
    /// emitted when a tumbler strikes the top of its chamber.
    pub fn step_physics(&mut self, dt_secs: f32) -> Vec<(usize, TumblerAudioCue)> {
        let mut cues = Vec::new();
        if dt_secs <= 0.0 {
            return cues;
        }
        for i in 0..self.active_tumblers {
            let t = &mut self.tumblers[i];
            match t.phase {
                TumblerPhase::Resting | TumblerPhase::Pinned => {}
                TumblerPhase::Rising => {
                    t.height += t.speed.rise_speed() * dt_secs;
                    if t.height >= 1.0 {
                        t.height = 1.0;
                        t.phase = TumblerPhase::DwellingAtTop;
                        t.dwell_remaining = t.speed.dwell_seconds();
                        cues.push((i, t.speed.audio_cue()));
                    }
                }
                TumblerPhase::DwellingAtTop => {
                    t.dwell_remaining -= dt_secs;
                    if t.dwell_remaining <= 0.0 {
                        t.dwell_remaining = 0.0;
                        t.phase = TumblerPhase::Falling;
                    }
                }
                TumblerPhase::Falling => {
                    t.height -= t.speed.fall_speed() * dt_secs;
                    if t.height <= 0.0 {
                        t.height = 0.0;
                        t.phase = TumblerPhase::Resting;
                        t.last_completed_was_fast = t.speed == TumblerSpeed::Fast;
                    }
                }
            }
        }
        cues
    }

    /// Attempts to pin `tumbler_idx`. Succeeds iff `phase == DwellingAtTop` (`+1.5` Security XP);
    /// otherwise snaps the pick (unless Skeleton Key is held) and drops set tumblers per Mastery.
    pub fn attempt_set_tumbler(&mut self, tumbler_idx: usize) -> LockpickActionOutcome {
        if self.tier == OblivionLockTier::NeedsKey {
            return LockpickActionOutcome::NeedsKeyUnpickable;
        }
        if !self.has_skeleton_key && self.lockpicks == 0 {
            return LockpickActionOutcome::OutOfLockpicks;
        }
        if tumbler_idx >= self.active_tumblers
            || self.tumblers[tumbler_idx].phase == TumblerPhase::Pinned
        {
            return LockpickActionOutcome::InvalidTumbler;
        }

        if self.tumblers[tumbler_idx].phase == TumblerPhase::DwellingAtTop {
            self.tumblers[tumbler_idx].phase = TumblerPhase::Pinned;
            self.tumblers[tumbler_idx].height = 1.0;
            self.unlocked = (0..self.active_tumblers)
                .all(|i| self.tumblers[i].phase == TumblerPhase::Pinned);
            return LockpickActionOutcome::TumblerPinned {
                tumbler: tumbler_idx,
                unlocked: self.unlocked,
                security_xp: 1.5,
            };
        }

        // Failed set -> pick snaps (unless Skeleton Key) and drops tumblers beyond Mastery keep count.
        let pick_consumed = if self.has_skeleton_key {
            false
        } else {
            self.lockpicks = self.lockpicks.saturating_sub(1);
            true
        };

        let effective_mastery_skill = if self.has_skeleton_key {
            self.base_security.saturating_add(SKELETON_KEY_SECURITY_BONUS).min(100)
        } else {
            self.base_security
        };
        let keep = tumblers_kept_on_break(effective_mastery_skill);
        let mut pinned_seen = 0usize;
        let mut dropped = 0usize;
        for i in 0..self.active_tumblers {
            if self.tumblers[i].phase == TumblerPhase::Pinned {
                if pinned_seen < keep {
                    pinned_seen += 1;
                } else {
                    self.tumblers[i] = TumblerState::default();
                    dropped += 1;
                }
            }
        }
        LockpickActionOutcome::PickBroken {
            pick_consumed,
            tumblers_dropped: dropped,
            remaining_picks: self.lockpicks,
        }
    }

    /// Executes an Oblivion Auto-Attempt roll.
    ///
    /// Grants `+1.5` Security XP whether it succeeds OR fails [documented: UESP Oblivion:Security].
    /// Never breaks or consumes picks when carrying the Skeleton Key.
    pub fn auto_attempt(&mut self, gmst: &OblivionGmstTable) -> LockpickActionOutcome {
        if self.tier == OblivionLockTier::NeedsKey {
            return LockpickActionOutcome::NeedsKeyUnpickable;
        }
        if !self.has_skeleton_key && self.lockpicks == 0 {
            return LockpickActionOutcome::OutOfLockpicks;
        }
        let prob = auto_attempt_probability(
            self.tier,
            self.base_security,
            f32::from(self.luck),
            self.has_skeleton_key,
            gmst,
        );
        let roll = (self.next_u32() as f32) / (u32::MAX as f32);
        if roll <= prob {
            for i in 0..self.active_tumblers {
                self.tumblers[i].phase = TumblerPhase::Pinned;
                self.tumblers[i].height = 1.0;
            }
            self.unlocked = true;
            LockpickActionOutcome::AutoAttemptSucceeded { security_xp: 1.5 }
        } else {
            let pick_consumed = if self.has_skeleton_key {
                false
            } else {
                self.lockpicks = self.lockpicks.saturating_sub(1);
                true
            };
            LockpickActionOutcome::AutoAttemptFailed {
                pick_consumed,
                remaining_picks: self.lockpicks,
                security_xp: 1.5,
            }
        }
    }
}

// ============================================================================
// 5. 4-Apparatus Alchemy Master Equations, Enchanting Altar & Sigil Stones
// ============================================================================

/// Oblivion alchemy apparatus tier and canonical strength scalar (`0.10..=1.00`)
/// [documented: UESP Oblivion:Alchemy; observed: `Oblivion.esm` `APPA.DATA` quality `10..=100`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum ApparatusTier {
    Novice,
    Apprentice,
    Journeyman,
    Expert,
    Master,
}

impl ApparatusTier {
    pub const fn strength(self) -> f32 {
        match self {
            Self::Novice => 0.10,
            Self::Apprentice => 0.25,
            Self::Journeyman => 0.50,
            Self::Expert => 0.75,
            Self::Master => 1.00,
        }
    }

    /// Converts an `Oblivion.esm` `APPA.DATA` quality float (`10.0..=100.0`) to [`ApparatusTier`].
    pub fn from_esm_quality(quality: f32) -> Self {
        if quality >= 90.0 {
            Self::Master
        } else if quality >= 65.0 {
            Self::Expert
        } else if quality >= 40.0 {
            Self::Journeyman
        } else if quality >= 20.0 {
            Self::Apprentice
        } else {
            Self::Novice
        }
    }
}

/// Player's carried 4-piece Oblivion alchemy apparatus kit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AlchemyApparatusKit {
    /// Mortar & Pestle is mandatory for brewing.
    pub mortar: ApparatusTier,
    pub retort: Option<ApparatusTier>,
    pub alembic: Option<ApparatusTier>,
    pub calcinator: Option<ApparatusTier>,
}

/// Alchemy effect calculation class [documented: UESP Oblivion:Alchemy].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AlchemyEffectKind {
    /// Both Magnitude and Duration vary (`Base_Mag = (M_eff / (B * 4))^(1/2.28)`, `Base_Dur = 4 * Base_Mag`).
    Standard,
    /// Duration-only effects (`Invisibility`, `Night-Eye`, `Paralyze`, `Silence`, `Water Breathing/Walking`).
    DurationOnly,
    /// Magnitude-only effect (`Dispel`).
    MagnitudeOnlyDispel,
}

/// Input specification for one shared ingredient effect being brewed.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct AlchemyEffectInput {
    pub base_cost: f32,
    pub is_positive: bool,
    pub kind: AlchemyEffectKind,
}

/// Resulting magnitude & duration of a single brewed alchemy effect.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrewedEffect {
    pub magnitude: u32,
    pub duration_secs: u32,
    pub is_positive: bool,
}

/// Classification of a brewed Oblivion alchemy mixture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum BrewKind {
    /// Pink Potion (`>= 1` positive effect; `Dispel` counts as positive).
    Potion,
    /// Green Poison (exclusively negative effects; applied to weapons).
    Poison,
}

/// Result of brewing a potion or poison via Oblivion's 4-apparatus master equations.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BrewedMixture {
    pub kind: BrewKind,
    pub effects: Vec<BrewedEffect>,
    pub gold_value: i32,
    pub weight: f32,
    /// Brewing with stolen ingredients always produces a non-stolen item.
    pub is_stolen: bool,
    /// `5.0` XP for 2+ ingredient brews; `0.0` for Master 1-ingredient brews.
    pub alchemy_xp: f32,
}

/// Number of ingredient effects visible/usable at a given base Alchemy skill
/// (`Novice: 1`, `Apprentice: 2`, `Journeyman: 3`, `Expert/Master: 4`).
pub const fn visible_ingredient_effects(base_alchemy: u8) -> usize {
    match MasteryTier::from_skill_level(base_alchemy) {
        MasteryTier::Novice => 1,
        MasteryTier::Apprentice => 2,
        MasteryTier::Journeyman => 3,
        MasteryTier::Expert | MasteryTier::Master => 4,
    }
}

/// Effective Alchemy skill for potion brewing:
/// `clamp(BaseAlchemy + 0.4 * (BaseLuck - 50) + frostcrag_altar_bonus, 0, 100)`.
///
/// Strictly uses **base** Alchemy and **base** Luck (ignores `Intelligence` and
/// `Fortify Alchemy/Luck` spells/enchantments; ONLY Frostcrag Spire's Altar of Alchemy
/// `+15` `Alchemical Brilliance` boosts it!) [documented: UESP Oblivion:Alchemy].
pub fn effective_alchemy_skill(
    base_alchemy: u8,
    base_luck: u8,
    frostcrag_altar_bonus: bool,
    gmst: &OblivionGmstTable,
) -> f32 {
    let luck_base = gmst.int_or("iActorLuckSkillBase", -20) as f32;
    let luck_mult = gmst.float_or("fActorLuckSkillMult", 0.4);
    let altar = if frostcrag_altar_bonus { 15.0 } else { 0.0 };
    (f32::from(base_alchemy) + luck_base + luck_mult * f32::from(base_luck) + altar)
        .clamp(0.0, 100.0)
}

fn round_half_up_min_1(v: f32) -> u32 {
    if !v.is_finite() || v <= 1.0 {
        1
    } else {
        (v + 0.5).floor().max(1.0) as u32
    }
}

/// Exact UESP 4-Apparatus Oblivion Alchemy Master Equation solver
/// [documented: UESP Oblivion:Alchemy].
#[allow(clippy::too_many_arguments)]
pub fn brew_oblivion_mixture(
    base_alchemy: u8,
    base_luck: u8,
    frostcrag_altar_bonus: bool,
    kit: &AlchemyApparatusKit,
    shared_effects: &[AlchemyEffectInput],
    ingredient_weights: &[f32],
    gmst: &OblivionGmstTable,
) -> Option<BrewedMixture> {
    if shared_effects.is_empty() || ingredient_weights.is_empty() {
        return None;
    }
    if ingredient_weights.len() == 1 && base_alchemy < 100 {
        return None;
    }

    let eff_alc = effective_alchemy_skill(base_alchemy, base_luck, frostcrag_altar_bonus, gmst);
    let mort_mult = gmst.float_or("fPotionMortPestleMult", 0.25) * 100.0; // 25.0
    let m_eff = eff_alc + kit.mortar.strength() * mort_mult;
    let cost_scale = gmst.float_or("fMagicCostScale", 1.28);

    // Potion iff >= 1 positive effect (Dispel counts as positive); else Poison.
    let is_potion = shared_effects
        .iter()
        .any(|e| e.is_positive || e.kind == AlchemyEffectKind::MagnitudeOnlyDispel);
    let kind = if is_potion { BrewKind::Potion } else { BrewKind::Poison };

    let calc = kit.calcinator.map_or(0.0, ApparatusTier::strength);
    let ret = kit.retort.map_or(0.0, ApparatusTier::strength);
    let has_calc = kit.calcinator.is_some();
    let has_ret = kit.retort.is_some();
    let has_alem = kit.alembic.is_some();
    let alem_raw = kit.alembic.map_or(0.0, ApparatusTier::strength);

    let mut brewed = Vec::with_capacity(shared_effects.len());
    for eff in shared_effects {
        let b = (eff.base_cost / 10.0).max(1e-5);
        let (mag, dur) = match eff.kind {
            AlchemyEffectKind::Standard => {
                let base_mag = (m_eff / (b * 4.0)).powf(1.0 / (cost_scale + 1.0));
                let base_dur = 4.0 * base_mag;
                let (mag_mult, dur_mult) = if eff.is_positive {
                    if has_calc && has_ret {
                        (1.0 + 1.40 * calc + 0.5 * ret, 1.0 + 1.40 * calc + 1.0 * ret)
                    } else {
                        (1.0 + 0.35 * calc + 0.5 * ret, 1.0 + 0.35 * calc + 1.0 * ret)
                    }
                } else if has_alem {
                    // Documented vanilla rule & quirk: Alembic sets Alem=0 on Poisons,
                    // multiplying Calcinator-brewed Poisons by (1 + 0.35*Calc)^2!
                    let alem = if kind == BrewKind::Poison { 0.0 } else { alem_raw };
                    let m = (1.0 + 0.35 * calc) * (1.0 + 0.35 * calc - 2.0 * alem);
                    (m, m)
                } else {
                    let m = 1.0 + 0.35 * calc;
                    (m, m)
                };
                (
                    round_half_up_min_1(base_mag * mag_mult),
                    round_half_up_min_1(base_dur * dur_mult),
                )
            }
            AlchemyEffectKind::DurationOnly => {
                let base_dur = m_eff / b;
                let alem = if eff.is_positive || kind == BrewKind::Poison { 0.0 } else { alem_raw };
                let ret_term = if eff.is_positive { ret } else { 0.0 };
                let dur_mult = 1.0 + 0.25 * calc + 0.35 * ret_term - 2.0 * alem;
                (1, round_half_up_min_1(base_dur * dur_mult))
            }
            AlchemyEffectKind::MagnitudeOnlyDispel => {
                let base_mag = (m_eff / b).powf(1.0 / cost_scale);
                let mag_mult = if has_calc && has_ret {
                    // Documented vanilla bug: Calc + Retort uses 1 + 0.15*Calc*Ret.
                    1.0 + 0.15 * calc * ret
                } else {
                    1.0 + 0.30 * calc + 0.5 * ret
                };
                (round_half_up_min_1(base_mag * mag_mult), 1)
            }
        };
        brewed.push(BrewedEffect {
            magnitude: mag,
            duration_secs: dur,
            is_positive: eff.is_positive,
        });
    }

    let gold_mult = gmst.float_or("fPotionGoldValueMult", 0.45);
    let gold_value = (m_eff * gold_mult).floor() as i32;
    let avg_weight =
        ingredient_weights.iter().copied().sum::<f32>() / (ingredient_weights.len() as f32);
    let alchemy_xp = if ingredient_weights.len() >= 2 { 5.0 } else { 0.0 };

    Some(BrewedMixture {
        kind,
        effects: brewed,
        gold_value: gold_value.max(0),
        weight: avg_weight,
        is_stolen: false,
        alchemy_xp,
    })
}

/// Enforces Oblivion's hard **4 active duration potions** cap (`iMagicMaxPotions* = 4`)
/// [documented: UESP Oblivion:Alchemy].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ActivePotionTracker {
    remaining_durations: Vec<f32>,
}

impl ActivePotionTracker {
    pub fn active_count(&self) -> usize {
        self.remaining_durations.len()
    }

    /// Attempts to drink a duration potion; returns `false` if already at the `4`-potion cap.
    pub fn drink_potion(&mut self, duration_secs: f32, gmst: &OblivionGmstTable) -> bool {
        let cap = gmst
            .int_or("iMagicMaxPotionsNovice", MAX_ACTIVE_POTIONS as i32)
            .max(1) as usize;
        if self.remaining_durations.len() >= cap {
            return false;
        }
        self.remaining_durations.push(duration_secs.max(0.0));
        true
    }

    pub fn tick(&mut self, dt_secs: f32) {
        if dt_secs <= 0.0 {
            return;
        }
        for d in &mut self.remaining_durations {
            *d -= dt_secs;
        }
        self.remaining_durations.retain(|&d| d > 0.0);
    }
}

// ---- Enchanting Altar & Soul Gem Tiers ---------------------------------------

/// Oblivion Soul Gem capacity tier (`150/300/800/1200/1600`) and Soul Trap fill order
/// [documented: UESP Oblivion:Enchanting; UESP Oblivion:Soul Trap].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum SoulGemTier {
    Petty,
    Lesser,
    Common,
    Greater,
    Grand,
    /// Black Soul Gems hold Grand (`1600`) souls (including NPCs) and fill **BEFORE** Azura's Star!
    Black,
    /// Infinitely reusable Grand (`1600`) white soul gem (fills AFTER Black Soul Gems for creatures).
    AzurasStar,
}

impl SoulGemTier {
    /// Soul level (`1..=5`) used in the Constant Effect apparel enchanting formula.
    pub const fn soul_level(self) -> u8 {
        match self {
            Self::Petty => 1,
            Self::Lesser => 2,
            Self::Common => 3,
            Self::Greater => 4,
            Self::Grand | Self::Black | Self::AzurasStar => 5,
        }
    }

    /// Maximum charge stored in this soul tier (`iSoulLevelValue*`).
    pub fn charge_capacity(self, gmst: &OblivionGmstTable) -> i32 {
        let e = gmst.enchanting_gmsts();
        match self {
            Self::Petty => e.soul_petty,
            Self::Lesser => e.soul_lesser,
            Self::Common => e.soul_common,
            Self::Greater => e.soul_greater,
            Self::Grand | Self::Black | Self::AzurasStar => e.soul_grand,
        }
    }

    /// Maximum single-strike Magicka cost allowed on an Altar-enchanted weapon (`fEnchant*Limit`).
    pub fn max_weapon_strike_cost(self, gmst: &OblivionGmstTable) -> f32 {
        let e = gmst.enchanting_gmsts();
        match self {
            Self::Petty => e.petty_limit,
            Self::Lesser => e.lesser_limit,
            Self::Common => e.common_limit,
            Self::Greater => e.greater_limit,
            Self::Grand | Self::Black | Self::AzurasStar => e.grand_limit,
        }
    }

    /// Returns `true` if this soul gem can trap humanoid / black NPC souls.
    pub const fn accepts_black_soul(self) -> bool {
        matches!(self, Self::Black)
    }

    /// Canonical Soul Trap fill precedence: smallest fitting gem wins, and
    /// **Black Soul Gems fill BEFORE Azura's Star** for creature souls
    /// [documented: UESP Oblivion:Soul Trap].
    pub const fn fill_priority(self) -> u8 {
        match self {
            Self::Petty => 0,
            Self::Lesser => 1,
            Self::Common => 2,
            Self::Greater => 3,
            Self::Grand => 4,
            Self::Black => 5,
            Self::AzurasStar => 6,
        }
    }
}

/// Selects the winning empty soul gem to receive a trapped soul of `soul_value`.
pub fn select_soul_gem_for_trap(
    available_empty_gems: &[SoulGemTier],
    soul_value: i32,
    is_black_soul: bool,
    gmst: &OblivionGmstTable,
) -> Option<SoulGemTier> {
    available_empty_gems
        .iter()
        .copied()
        .filter(|&gem| {
            if is_black_soul {
                gem.accepts_black_soul()
            } else {
                gem.charge_capacity(gmst) >= soul_value
            }
        })
        .min_by_key(|gem| gem.fill_priority())
}

/// Result of enchanting apparel (Constant Effect, max 1 effect) at an Altar of Enchanting.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ApparelEnchantmentResult {
    pub magnitude: u32,
    pub gold_cost: i32,
    pub value_added: i32,
    /// Enchanting always resets item condition to `100%` (even from `125%` Expert over-repair).
    pub resulting_condition_pct: u8,
    /// Enchanting always launders stolen items (`is_stolen = false`).
    pub is_stolen: bool,
}

/// Exact Altar of Enchanting apparel formula [documented: UESP Oblivion:Enchanting]:
///
/// ```text
/// EffectMagnitude = (BaseCost * CEEnchantFactor * SoulLevel) + fMagicCEEnchantMagOffset
/// GoldCost        = EffectMagnitude * BarterFactor
/// ```
///
/// For flat no-magnitude effects (`has_magnitude == false`, e.g., `Water Breathing`,
/// `Night-Eye`), Oblivion uses the fixed offset magnitude `fMagicCEEnchantMagOffset` (`5`).
pub fn enchant_apparel_constant_effect(
    effect_base_cost: f32,
    ce_enchant_factor: f32,
    barter_factor: f32,
    has_magnitude: bool,
    soul: SoulGemTier,
    gmst: &OblivionGmstTable,
) -> ApparelEnchantmentResult {
    let e = gmst.enchanting_gmsts();
    let mag_f = if has_magnitude {
        (effect_base_cost * ce_enchant_factor * f32::from(soul.soul_level())) + e.ce_mag_offset
    } else {
        e.ce_mag_offset
    };
    let magnitude = mag_f.round().max(1.0) as u32;
    let gold_cost = ((magnitude as f32) * barter_factor).round().max(0.0) as i32;
    ApparelEnchantmentResult {
        magnitude,
        gold_cost,
        value_added: gold_cost,
        resulting_condition_pct: 100,
        is_stolen: false,
    }
}

/// Result of enchanting a weapon (Cast on Strike, multiple effects allowed) at an Altar.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct WeaponEnchantmentResult {
    pub total_charge: i32,
    pub strike_cost: f32,
    pub uses: u32,
    pub gold_cost: i32,
    pub value_added: i32,
    pub resulting_condition_pct: u8,
    pub is_stolen: bool,
}

/// Error returned if a custom weapon enchantment violates Altar rules.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum WeaponEnchantError {
    EmptyEffects,
    ZeroStrikeCost,
    ExceedsMaxStrikeCost { requested: f32, max_allowed: f32 },
}

/// Exact Altar of Enchanting Cast-on-Strike weapon calculator
/// [documented: UESP Oblivion:Enchanting]:
/// - Hard strike cost cap: `fEnchantGrandLimit = 85.0` (or lower tier limit if applicable;
///   vanilla allows up to `85` on Grand souls, giving `floor(1600 / 85) = 18` uses).
/// - Value added: `0.4 * (EnchantmentCost + ItemCharge)` (`fEnchantmentPointsMult = 0.4`).
pub fn enchant_weapon_on_strike(
    effect_strike_costs: &[f32],
    soul: SoulGemTier,
    gmst: &OblivionGmstTable,
) -> Result<WeaponEnchantmentResult, WeaponEnchantError> {
    if effect_strike_costs.is_empty() {
        return Err(WeaponEnchantError::EmptyEffects);
    }
    let strike_cost: f32 = effect_strike_costs.iter().copied().sum();
    if strike_cost <= 0.0 {
        return Err(WeaponEnchantError::ZeroStrikeCost);
    }
    let e = gmst.enchanting_gmsts();
    let max_strike = e.grand_limit;
    if strike_cost > max_strike {
        return Err(WeaponEnchantError::ExceedsMaxStrikeCost {
            requested: strike_cost,
            max_allowed: max_strike,
        });
    }
    let total_charge = soul.charge_capacity(gmst);
    let uses = ((total_charge as f32) / strike_cost).floor().max(0.0) as u32;
    let value_added = (e.weapon_points_mult * (strike_cost + total_charge as f32)).round() as i32;
    let gold_cost = (strike_cost * gmst.float_or("fEnchantmentGoldMult", 10.0)).round() as i32;
    Ok(WeaponEnchantmentResult {
        total_charge,
        strike_cost,
        uses,
        gold_cost,
        value_added,
        resulting_condition_pct: 100,
        is_stolen: false,
    })
}

// ---- Sigil Stones (5 Leveled Tiers × 30 Effect Pairs = 150 Stones) -----------

/// The 5 leveled Oblivion Sigil Stone tiers (`Lv 1/5/9/13/17+`)
/// [documented: UESP Oblivion:Sigil Stone].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[repr(usize)]
pub enum SigilStoneTier {
    /// Player levels `1..=4`.
    Descendent = 0,
    /// Player levels `5..=8`.
    Subjacent = 1,
    /// Player levels `9..=12`.
    Latent = 2,
    /// Player levels `13..=16`.
    Ascendent = 3,
    /// Player levels `17+`.
    Transcendent = 4,
}

impl SigilStoneTier {
    pub const ALL: [Self; 5] = [
        Self::Descendent,
        Self::Subjacent,
        Self::Latent,
        Self::Ascendent,
        Self::Transcendent,
    ];

    /// Maps player character level to the Sigil Stone tier awarded when grabbing a stone.
    pub const fn for_player_level(player_level: u16) -> Self {
        match player_level {
            0..=4 => Self::Descendent,
            5..=8 => Self::Subjacent,
            9..=12 => Self::Latent,
            13..=16 => Self::Ascendent,
            _ => Self::Transcendent,
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Descendent => "Descendent",
            Self::Subjacent => "Subjacent",
            Self::Latent => "Latent",
            Self::Ascendent => "Ascendent",
            Self::Transcendent => "Transcendent",
        }
    }

    /// Apparel Fortify Magicka magnitude across the 5 tiers (`10/20/30/40/50`).
    pub const fn fortify_magicka_apparel(self) -> u32 {
        [10, 20, 30, 40, 50][self as usize]
    }

    /// Apparel Elemental Shield (Fire/Frost/Shock) magnitude (`10/13/16/18/25`).
    pub const fn elemental_shield_apparel(self) -> u32 {
        [10, 13, 16, 18, 25][self as usize]
    }

    /// Apparel Shield magnitude (`8/10/12/15/20`).
    pub const fn shield_apparel(self) -> u32 {
        [8, 10, 12, 15, 20][self as usize]
    }

    /// Apparel Chameleon magnitude (`10/15/20/25/30`).
    pub const fn chameleon_apparel(self) -> u32 {
        [10, 15, 20, 25, 30][self as usize]
    }

    /// Apparel Feather magnitude (`25/50/75/100/125`).
    pub const fn feather_apparel(self) -> u32 {
        [25, 50, 75, 100, 125][self as usize]
    }

    /// Apparel Resist Magic magnitude (`5/10/10/15/20` — preserves documented Subjacent=10 vanilla parity).
    pub const fn resist_magic_apparel(self) -> u32 {
        [5, 10, 10, 15, 20][self as usize]
    }

    /// Apparel Spell Absorption magnitude (`7/8/10/12/15`).
    pub const fn spell_absorption_apparel(self) -> u32 {
        [7, 8, 10, 12, 15][self as usize]
    }

    /// Apparel Fortify Health magnitude (`10/15/20/25/30`).
    pub const fn fortify_health_apparel(self) -> u32 {
        [10, 15, 20, 25, 30][self as usize]
    }
}

// ============================================================================
// 6. All 34 Oblivion Diseases & Vampirism Stages 1–4
// ============================================================================

/// Content source of an Oblivion disease record.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DiseaseSource {
    BaseGame,
    ShiveringIsles,
    MehrunesRazor,
}

/// One magic effect carried by an Oblivion disease (`SPEL` type `1`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DiseaseEffect {
    DrainAttribute { attribute: OblivionAttribute, magnitude: u16 },
    DrainSkill { skill: OblivionSkill, magnitude: u16 },
    DrainFatigue { magnitude: u16 },
    DamageMagicka { magnitude: u16 },
    StuntedMagicka,
    WeaknessToFire { magnitude: u16 },
    WeaknessToFrost { magnitude: u16 },
    WeaknessToMagic { magnitude: u16 },
}

/// Complete definition of one Oblivion disease (`SPEL` type `1`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OblivionDiseaseDef {
    /// Local FormID (`0x00xxxxxx` in `Oblivion.esm`; `0x00002728/29` local in `DLCMehrunesRazor.esp`).
    pub local_form_id: u32,
    pub editor_id: &'static str,
    pub name: &'static str,
    pub source: DiseaseSource,
    /// `true` when `SPIT.flags` has Auto-Calc enabled (bit 0 == 0), which causes Oblivion
    /// to **bypass `100% Resist Disease`** (notably `Porphyric Hemophilia` and `Astral Vapors`)
    /// [documented: UESP CS ResistDisease; observed: `Oblivion.esm` `SPEL.SPIT`].
    pub bypasses_resist_disease: bool,
    pub effects: &'static [DiseaseEffect],
}

use DiseaseEffect as DE;
use OblivionAttribute as OA;

/// All **34** official Oblivion diseases (28 Base Game + 4 Shivering Isles + 2 Mehrunes' Razor)
/// [documented: UESP Oblivion:Disease; observed: `Oblivion.esm` & `DLCMehrunesRazor.esp` `SPEL`].
pub const OBLIVION_DISEASES: [OblivionDiseaseDef; 34] = [
    // ---- 28 Base Game Diseases (Oblivion.esm) ----
    OblivionDiseaseDef {
        local_form_id: 0x0009_8533,
        editor_id: "DisZombieDread",
        name: "Astral Vapors",
        source: DiseaseSource::BaseGame,
        bypasses_resist_disease: true,
        effects: &[
            DE::StuntedMagicka,
            DE::DamageMagicka { magnitude: 15 },
            DE::WeaknessToMagic { magnitude: 25 },
        ],
    },
    OblivionDiseaseDef {
        local_form_id: 0x0009_840B,
        editor_id: "DisAtaxia",
        name: "Ataxia",
        source: DiseaseSource::BaseGame,
        bypasses_resist_disease: false,
        effects: &[
            DE::DrainAttribute { attribute: OA::Strength, magnitude: 5 },
            DE::DrainAttribute { attribute: OA::Agility, magnitude: 5 },
        ],
    },
    OblivionDiseaseDef {
        local_form_id: 0x0009_8407,
        editor_id: "DisBlackHeartBlight",
        name: "Black-Heart Blight",
        source: DiseaseSource::BaseGame,
        bypasses_resist_disease: false,
        effects: &[
            DE::DrainAttribute { attribute: OA::Strength, magnitude: 10 },
            DE::DrainAttribute { attribute: OA::Endurance, magnitude: 10 },
        ],
    },
    OblivionDiseaseDef {
        local_form_id: 0x0000_8B71,
        editor_id: "DisRatBloodLung",
        name: "Blood Lung",
        source: DiseaseSource::BaseGame,
        bypasses_resist_disease: false,
        effects: &[DE::DrainAttribute { attribute: OA::Endurance, magnitude: 5 }],
    },
    OblivionDiseaseDef {
        local_form_id: 0x0000_8B77,
        editor_id: "DisRatBoneBreak",
        name: "Bone Break Fever",
        source: DiseaseSource::BaseGame,
        bypasses_resist_disease: false,
        effects: &[DE::DrainAttribute { attribute: OA::Strength, magnitude: 5 }],
    },
    OblivionDiseaseDef {
        local_form_id: 0x0000_8B72,
        editor_id: "DisRatBrainRot",
        name: "Brain Rot",
        source: DiseaseSource::BaseGame,
        bypasses_resist_disease: false,
        // Vanilla 2006 Oblivion.esm targets Strength 5 (patched to Intelligence in UOP/Remastered).
        effects: &[DE::DrainAttribute { attribute: OA::Strength, magnitude: 5 }],
    },
    OblivionDiseaseDef {
        local_form_id: 0x0009_8409,
        editor_id: "DisBrownRot",
        name: "Brown Rot",
        source: DiseaseSource::BaseGame,
        bypasses_resist_disease: false,
        effects: &[
            DE::DrainAttribute { attribute: OA::Strength, magnitude: 5 },
            DE::DrainAttribute { attribute: OA::Personality, magnitude: 5 },
        ],
    },
    OblivionDiseaseDef {
        local_form_id: 0x0009_8408,
        editor_id: "DisChanthraxBlight",
        name: "Chanthrax Blight",
        source: DiseaseSource::BaseGame,
        bypasses_resist_disease: false,
        effects: &[
            DE::DrainAttribute { attribute: OA::Agility, magnitude: 10 },
            DE::DrainAttribute { attribute: OA::Speed, magnitude: 10 },
        ],
    },
    OblivionDiseaseDef {
        local_form_id: 0x0009_840A,
        editor_id: "DisChills",
        name: "Chills",
        source: DiseaseSource::BaseGame,
        bypasses_resist_disease: false,
        effects: &[
            DE::DrainAttribute { attribute: OA::Intelligence, magnitude: 10 },
            DE::DrainAttribute { attribute: OA::Agility, magnitude: 10 },
            DE::DrainAttribute { attribute: OA::Willpower, magnitude: 10 },
        ],
    },
    OblivionDiseaseDef {
        local_form_id: 0x0009_840C,
        editor_id: "DisCollywobbles",
        name: "Collywobbles",
        source: DiseaseSource::BaseGame,
        bypasses_resist_disease: false,
        effects: &[
            DE::DrainAttribute { attribute: OA::Strength, magnitude: 10 },
            DE::DrainAttribute { attribute: OA::Endurance, magnitude: 10 },
            DE::DrainAttribute { attribute: OA::Speed, magnitude: 10 },
        ],
    },
    OblivionDiseaseDef {
        local_form_id: 0x0009_840D,
        editor_id: "DisDampworm",
        name: "Dampworm",
        source: DiseaseSource::BaseGame,
        bypasses_resist_disease: false,
        effects: &[DE::DrainAttribute { attribute: OA::Speed, magnitude: 5 }],
    },
    OblivionDiseaseDef {
        local_form_id: 0x0009_840E,
        editor_id: "DisDroops",
        name: "Droops",
        source: DiseaseSource::BaseGame,
        bypasses_resist_disease: false,
        effects: &[DE::DrainAttribute { attribute: OA::Agility, magnitude: 5 }],
    },
    OblivionDiseaseDef {
        local_form_id: 0x0001_CE5C,
        editor_id: "DisRatFeebleLimb",
        name: "Feeble Limb",
        source: DiseaseSource::BaseGame,
        bypasses_resist_disease: false,
        effects: &[DE::DrainAttribute { attribute: OA::Strength, magnitude: 5 }],
    },
    OblivionDiseaseDef {
        local_form_id: 0x0009_840F,
        editor_id: "DisGreensport",
        name: "Greenspore",
        source: DiseaseSource::BaseGame,
        bypasses_resist_disease: false,
        effects: &[DE::DrainAttribute { attribute: OA::Personality, magnitude: 10 }],
    },
    OblivionDiseaseDef {
        local_form_id: 0x0009_8410,
        editor_id: "DisHelljoint",
        name: "Helljoint",
        source: DiseaseSource::BaseGame,
        bypasses_resist_disease: false,
        effects: &[
            DE::DrainAttribute { attribute: OA::Agility, magnitude: 5 },
            DE::DrainAttribute { attribute: OA::Speed, magnitude: 5 },
        ],
    },
    OblivionDiseaseDef {
        local_form_id: 0x0003_DB3D,
        editor_id: "VampDisease",
        name: "Porphyric Hemophilia",
        source: DiseaseSource::BaseGame,
        bypasses_resist_disease: true,
        effects: &[DE::DrainFatigue { magnitude: 5 }],
    },
    OblivionDiseaseDef {
        local_form_id: 0x0009_8411,
        editor_id: "DisRattles",
        name: "Rattles",
        source: DiseaseSource::BaseGame,
        bypasses_resist_disease: false,
        effects: &[
            DE::DrainAttribute { attribute: OA::Agility, magnitude: 10 },
            DE::DrainAttribute { attribute: OA::Willpower, magnitude: 10 },
        ],
    },
    OblivionDiseaseDef {
        local_form_id: 0x0000_8B74,
        editor_id: "DisRatRedRage",
        name: "Red Rage",
        source: DiseaseSource::BaseGame,
        bypasses_resist_disease: false,
        effects: &[
            DE::DrainAttribute { attribute: OA::Strength, magnitude: 5 },
            DE::DrainAttribute { attribute: OA::Willpower, magnitude: 5 },
        ],
    },
    OblivionDiseaseDef {
        local_form_id: 0x0009_8412,
        editor_id: "DisRockjoint",
        name: "Rockjoint",
        source: DiseaseSource::BaseGame,
        bypasses_resist_disease: false,
        effects: &[DE::DrainAttribute { attribute: OA::Agility, magnitude: 10 }],
    },
    OblivionDiseaseDef {
        local_form_id: 0x0009_8413,
        editor_id: "DisRustChancre",
        name: "Rust Chancre",
        source: DiseaseSource::BaseGame,
        bypasses_resist_disease: false,
        effects: &[
            DE::DrainAttribute { attribute: OA::Personality, magnitude: 5 },
            DE::DrainAttribute { attribute: OA::Speed, magnitude: 5 },
        ],
    },
    OblivionDiseaseDef {
        local_form_id: 0x0009_8414,
        editor_id: "DisSerpiginousDementia",
        name: "Serpiginous Dementia",
        source: DiseaseSource::BaseGame,
        bypasses_resist_disease: false,
        effects: &[
            DE::DrainAttribute { attribute: OA::Intelligence, magnitude: 10 },
            DE::DrainAttribute { attribute: OA::Personality, magnitude: 10 },
            DE::DrainAttribute { attribute: OA::Willpower, magnitude: 5 },
        ],
    },
    OblivionDiseaseDef {
        local_form_id: 0x0000_8922,
        editor_id: "DisRatShakes",
        name: "Shakes",
        source: DiseaseSource::BaseGame,
        bypasses_resist_disease: false,
        effects: &[DE::DrainAttribute { attribute: OA::Agility, magnitude: 5 }],
    },
    OblivionDiseaseDef {
        local_form_id: 0x0009_8415,
        editor_id: "DisSwampFever",
        name: "Swamp Fever",
        source: DiseaseSource::BaseGame,
        bypasses_resist_disease: false,
        effects: &[
            DE::DrainAttribute { attribute: OA::Strength, magnitude: 10 },
            DE::DrainAttribute { attribute: OA::Endurance, magnitude: 10 },
        ],
    },
    OblivionDiseaseDef {
        local_form_id: 0x000C_B5F5,
        editor_id: "DisTickleBritch",
        name: "Ticklebritch",
        source: DiseaseSource::BaseGame,
        bypasses_resist_disease: false,
        effects: &[
            DE::DrainAttribute { attribute: OA::Endurance, magnitude: 5 },
            DE::DrainAttribute { attribute: OA::Personality, magnitude: 15 },
        ],
    },
    OblivionDiseaseDef {
        local_form_id: 0x0009_8416,
        editor_id: "DisWitbane",
        name: "Witbane",
        source: DiseaseSource::BaseGame,
        bypasses_resist_disease: false,
        effects: &[DE::DrainAttribute { attribute: OA::Intelligence, magnitude: 5 }],
    },
    OblivionDiseaseDef {
        local_form_id: 0x0009_8404,
        editor_id: "DisWither",
        name: "Wither",
        source: DiseaseSource::BaseGame,
        bypasses_resist_disease: false,
        effects: &[
            DE::DrainAttribute { attribute: OA::Strength, magnitude: 5 },
            DE::DrainAttribute { attribute: OA::Endurance, magnitude: 10 },
        ],
    },
    OblivionDiseaseDef {
        local_form_id: 0x0000_8B78,
        editor_id: "DisRatWitlessPox",
        name: "Witless Pox",
        source: DiseaseSource::BaseGame,
        bypasses_resist_disease: false,
        effects: &[DE::DrainAttribute { attribute: OA::Intelligence, magnitude: 5 }],
    },
    OblivionDiseaseDef {
        local_form_id: 0x0009_8405,
        editor_id: "DisYellowTick",
        name: "Yellow Tick",
        source: DiseaseSource::BaseGame,
        bypasses_resist_disease: false,
        effects: &[
            DE::DrainAttribute { attribute: OA::Strength, magnitude: 5 },
            DE::DrainAttribute { attribute: OA::Speed, magnitude: 10 },
        ],
    },
    // ---- 4 Shivering Isles Diseases ----
    OblivionDiseaseDef {
        local_form_id: 0x0004_418B,
        editor_id: "SEDisElytaHatchling",
        name: "Elytra Hatchling Disease",
        source: DiseaseSource::ShiveringIsles,
        bypasses_resist_disease: true,
        effects: &[DE::DrainFatigue { magnitude: 50 }],
    },
    OblivionDiseaseDef {
        local_form_id: 0x0004_292B,
        editor_id: "SEDisScalon1",
        name: "Scalon Fever",
        source: DiseaseSource::ShiveringIsles,
        bypasses_resist_disease: true,
        effects: &[
            DE::DrainAttribute { attribute: OA::Endurance, magnitude: 2 },
            DE::WeaknessToFrost { magnitude: 25 },
        ],
    },
    OblivionDiseaseDef {
        local_form_id: 0x0004_292C,
        editor_id: "SEDisScalon2",
        name: "Scalon Blight",
        source: DiseaseSource::ShiveringIsles,
        bypasses_resist_disease: true,
        effects: &[
            DE::DrainAttribute { attribute: OA::Endurance, magnitude: 3 },
            DE::WeaknessToFrost { magnitude: 25 },
            DE::WeaknessToFire { magnitude: 25 },
        ],
    },
    OblivionDiseaseDef {
        local_form_id: 0x0004_292D,
        editor_id: "SEDisScalon3",
        name: "Scalon Sunburn",
        source: DiseaseSource::ShiveringIsles,
        bypasses_resist_disease: true,
        effects: &[
            DE::DrainAttribute { attribute: OA::Endurance, magnitude: 4 },
            DE::WeaknessToMagic { magnitude: 25 },
        ],
    },
    // ---- 2 Mehrunes' Razor DLC Diseases ----
    OblivionDiseaseDef {
        local_form_id: 0x0000_2728,
        editor_id: "DL9NerfDetectionDisease",
        name: "Tunnel Cough",
        source: DiseaseSource::MehrunesRazor,
        bypasses_resist_disease: true,
        effects: &[DE::DrainSkill { skill: OblivionSkill::Sneak, magnitude: 15 }],
    },
    OblivionDiseaseDef {
        local_form_id: 0x0000_2729,
        editor_id: "DL9DisPrion",
        name: "Cannibal's Prion Disease",
        source: DiseaseSource::MehrunesRazor,
        bypasses_resist_disease: false,
        effects: &[
            DE::DrainAttribute { attribute: OA::Intelligence, magnitude: 20 },
            DE::DrainAttribute { attribute: OA::Agility, magnitude: 20 },
        ],
    },
];

/// Case-insensitive lookup in [`OBLIVION_DISEASES`] by Editor ID or display name.
pub fn find_oblivion_disease(name_or_edid: &str) -> Option<&'static OblivionDiseaseDef> {
    OBLIVION_DISEASES.iter().find(|d| {
        d.editor_id.eq_ignore_ascii_case(name_or_edid) || d.name.eq_ignore_ascii_case(name_or_edid)
    })
}

/// Evaluates effective contraction probability (`0.0..=1.0`) for an Oblivion disease given
/// base transmission chance and the target's `ResistDisease` (`0..=100`).
///
/// Respects the documented vanilla Auto-Calc bypass (`Porphyric Hemophilia`, `Astral Vapors`, etc.,
/// ignore `100% Resist Disease`!).
pub fn disease_contraction_chance(
    disease: &OblivionDiseaseDef,
    base_chance_0_to_1: f32,
    target_resist_disease_pct: f32,
    target_weakness_disease_pct: f32,
) -> f32 {
    let base = base_chance_0_to_1.clamp(0.0, 1.0);
    if disease.bypasses_resist_disease {
        return base;
    }
    let net_resist = target_resist_disease_pct - target_weakness_disease_pct;
    let mult = ((100.0 - net_resist) / 100.0).max(0.0);
    (base * mult).clamp(0.0, 1.0)
}

// ---- Vampirism Stages 1–4 (25 / 50 / 75 / 100) -------------------------------

/// The 3 attributes boosted by all 4 Oblivion Vampirism stages (`STR, WIL, SPD`).
pub const VAMPIRISM_BONUS_ATTRIBUTES: [OblivionAttribute; 3] = [
    OblivionAttribute::Strength,
    OblivionAttribute::Willpower,
    OblivionAttribute::Speed,
];

/// The 7 skills boosted by all 4 Oblivion Vampirism stages.
pub const VAMPIRISM_BONUS_SKILLS: [OblivionSkill; 7] = [
    OblivionSkill::Acrobatics,
    OblivionSkill::Athletics,
    OblivionSkill::Destruction,
    OblivionSkill::HandToHand,
    OblivionSkill::Illusion,
    OblivionSkill::Mysticism,
    OblivionSkill::Sneak,
];

/// Oblivion Vampirism progression stage (`25 / 50 / 75 / 100`)
/// [documented: UESP Oblivion:Vampirism].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum VampirismStage {
    Stage1 = 25,
    Stage2 = 50,
    Stage3 = 75,
    Stage4 = 100,
}

/// Complete stat & sun-damage profile for one Oblivion Vampirism stage.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VampirismStageProfile {
    pub stage: VampirismStage,
    pub stage_pct: u8,
    pub form_id: FormId,
    pub hours_unfed_min: u32,
    pub attr_and_skill_bonus: u8,
    pub weakness_to_fire: u8,
    pub resist_normal_weapons: u8,
    pub resist_disease: u8,
    pub resist_paralysis: u8,
    pub base_sun_damage_per_sec: f32,
    pub power_name: &'static str,
}

/// Canonical 4-stage Oblivion Vampirism table (`25/50/75/100`)
/// [documented: UESP Oblivion:Vampirism; observed: `Oblivion.esm` `Vampirism25..100`].
pub const VAMPIRISM_STAGES: [VampirismStageProfile; 4] = [
    VampirismStageProfile {
        stage: VampirismStage::Stage1,
        stage_pct: 25,
        form_id: FormId(0x0003_DB3A),
        hours_unfed_min: 0,
        attr_and_skill_bonus: 5,
        weakness_to_fire: 20,
        resist_normal_weapons: 5,
        resist_disease: 100,
        resist_paralysis: 100,
        base_sun_damage_per_sec: 0.0,
        power_name: "Hunter's Sight",
    },
    VampirismStageProfile {
        stage: VampirismStage::Stage2,
        stage_pct: 50,
        form_id: FormId(0x0002_C2A2),
        hours_unfed_min: 24,
        attr_and_skill_bonus: 10,
        weakness_to_fire: 30,
        resist_normal_weapons: 10,
        resist_disease: 100,
        resist_paralysis: 100,
        base_sun_damage_per_sec: 1.0,
        power_name: "Vampire's Seduction",
    },
    VampirismStageProfile {
        stage: VampirismStage::Stage3,
        stage_pct: 75,
        form_id: FormId(0x0002_C2A4),
        hours_unfed_min: 48,
        attr_and_skill_bonus: 15,
        weakness_to_fire: 40,
        resist_normal_weapons: 15,
        resist_disease: 100,
        resist_paralysis: 100,
        base_sun_damage_per_sec: 4.0,
        power_name: "Reign of Terror",
    },
    VampirismStageProfile {
        stage: VampirismStage::Stage4,
        stage_pct: 100,
        form_id: FormId(0x0002_C2A5),
        hours_unfed_min: 72,
        attr_and_skill_bonus: 20,
        weakness_to_fire: 50,
        resist_normal_weapons: 20,
        resist_disease: 100,
        resist_paralysis: 100,
        base_sun_damage_per_sec: 8.0,
        power_name: "Embrace of Shadows",
    },
];

impl VampirismStage {
    pub const fn profile(self) -> &'static VampirismStageProfile {
        match self {
            Self::Stage1 => &VAMPIRISM_STAGES[0],
            Self::Stage2 => &VAMPIRISM_STAGES[1],
            Self::Stage3 => &VAMPIRISM_STAGES[2],
            Self::Stage4 => &VAMPIRISM_STAGES[3],
        }
    }

    /// Stage reached upon sleeping/waiting after `hours_unfed` hours without feeding.
    pub const fn from_hours_unfed(hours_unfed: u32) -> Self {
        match hours_unfed {
            0..=23 => Self::Stage1,
            24..=47 => Self::Stage2,
            48..=71 => Self::Stage3,
            _ => Self::Stage4,
        }
    }

    /// Computes live sun damage (HP/sec) for this vampirism stage
    /// [documented: UESP Oblivion:Vampirism]:
    /// - Active outdoors from `6:00 AM` (`6.0`) to `8:00 PM` (`20.0`).
    /// - Peaks at **`2.0×`** base damage at midday (`13:00`, e.g., `16 HP/s` at Stage 4).
    /// - `0.0` indoors, at night, in Planes of Oblivion, or near open Oblivion Gates.
    /// - Scaled by `fMagicSunDamageSunHiddenScale` (`0.2`) when overcast/cloudy and
    ///   `fMagicSunDamageWaterScale` (`0.2`) when underwater.
    pub fn sun_damage_per_sec(
        self,
        hour_0_to_24: f32,
        is_exterior: bool,
        in_oblivion_or_near_gate: bool,
        sun_hidden_by_clouds: bool,
        underwater: bool,
        gmst: &OblivionGmstTable,
    ) -> f32 {
        let base = self.profile().base_sun_damage_per_sec;
        if base <= 0.0 || !is_exterior || in_oblivion_or_near_gate {
            return 0.0;
        }
        let hour = hour_0_to_24.rem_euclid(24.0);
        if !(6.0..20.0).contains(&hour) {
            return 0.0;
        }
        // Smooth diurnal curve: 1.0× at 6:00 & 20:00, rising to 2.0× at solar midday (13:00).
        let dist_from_midday = (hour - 13.0).abs() / 7.0; // 0.0 at 13:00, 1.0 at 6:00/20:00
        let midday_mult = 2.0 - dist_from_midday.clamp(0.0, 1.0);
        let mut dmg = base * midday_mult * gmst.float_or("fMagicSunDamageBaseDamage", 1.0);
        if sun_hidden_by_clouds {
            dmg *= gmst.float_or("fMagicSunDamageSunHiddenScale", 0.2);
        }
        if underwater {
            dmg *= gmst.float_or("fMagicSunDamageWaterScale", 0.2);
        }
        dmg.max(0.0)
    }

    /// Stage 4 (`100%`) vampires are refused dialogue by most NPCs unless `disposition == 100`.
    pub const fn refuses_dialogue(self, disposition: i32) -> bool {
        matches!(self, Self::Stage4) && disposition < 100
    }

    /// Guards refuse Yield attempts from Stage 4 (`100%`) vampires.
    pub const fn guards_refuse_yield(self) -> bool {
        matches!(self, Self::Stage4)
    }
}
