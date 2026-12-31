//! Oblivion (TES4) per-instance Repair (`P1-B5`) and per-item Recharge (`P1-B6`) rules & helpers.
//!
//! - **Repair (`P1-B5`)**: Converts condition fractions (`0.0..=1.25`) to Oblivion percentages
//!   (`0.0..=125.0`) at the boundary, enforces Journeyman (`50+`) enchanted eligibility,
//!   includes `100%` pristine gear when Expert (`75+`) over-repair is allowed (`100 -> 125%`),
//!   rolls hammer breakage per instance (stopping when hammers run out; Master `100` never
//!   breaks), and keeps NPC merchant repair pricing strictly separated (`100%` ceiling).
//! - **Recharge (`P1-B6`)**: Builds an enchanted-only charge-bearing instance list with
//!   individual `(current_charge, max_charge)` per item (never mundane weapons, never sharing
//!   one meter across all weapons), preserves selected identity across redraws, and commits
//!   charge + soul gem/gold consumption strictly against the selected instance.

use crate::oblivion_combat::{decode_tes4_armor, decode_tes4_weapon};
use crate::oblivion_magic::OblivionMagicRuntime;
use nvf_play::sim::SimState;
use fnv_game::oblivion_chargen::{
    perform_repair_hammer_with_max_health, perform_service_repair, RepairOutcome,
    MISC_REPAIR_HAMMER,
};
use fnv_game::oblivion_magic::{OblivionMagicData, SoulLevel};
use fnv_sim::forms::{BaseData, ItemKind};
use fnv_sim::inventory::Extra;
use fnv_sim::FormId;

/// One repairable weapon/armor instance in the player's inventory.
#[derive(Clone, Debug, PartialEq)]
pub struct RepairableItem {
    pub form_id: FormId,
    pub name: String,
    pub extra: Extra,
    /// Authoritative condition fraction (`0.0..=1.25`).
    pub condition: f32,
    /// Real TES4 `WEAP`/`ARMO` max durability health points (e.g., `140.0` for Iron Longsword).
    pub max_health: f32,
    pub enchanted: bool,
    pub base_value: i32,
}

/// Checks whether a weapon or armor FormID is enchanted (either via custom player enchanting,
/// equipped weapon enchantment, or TES4 `WEAP`/`ARMO` `ENAM`).
pub fn is_item_enchanted(
    form_id: FormId,
    magic_rt: Option<&OblivionMagicRuntime>,
    lo: Option<&fnv_esm::LoadOrder>,
) -> bool {
    if let Some(rt) = magic_rt {
        if rt.custom_item_enchants.contains_key(&form_id)
            || rt.equipped_apparel_enchants.contains_key(&form_id)
            || rt
                .equipped_weapon_enchant
                .as_ref()
                .is_some_and(|w| w.form_id == form_id)
        {
            return true;
        }
    }
    if let Some(lo) = lo {
        if let Some((_, _, _, _, _, _, ench)) = decode_tes4_weapon(lo, form_id) {
            return ench;
        }
        if let Some((_, _, _, _, ench)) = decode_tes4_armor(lo, form_id) {
            return ench;
        }
    }
    false
}

/// Collects all player weapons/armor eligible for display in Repair (`P1-B5`).
///
/// - Hammer repair with Expert Armorer (`>= 75`): ceiling is `1.25` (`125%`), so `100%`
///   gear IS included for over-repair!
/// - Hammer repair below Expert, or NPC merchant repair: ceiling is `1.0` (`100%`).
pub fn collect_repairable_items(
    sim: &SimState,
    is_merchant: bool,
    armorer_skill: u8,
    magic_rt: Option<&OblivionMagicRuntime>,
    lo: Option<&fnv_esm::LoadOrder>,
) -> Vec<RepairableItem> {
    let mut out = Vec::new();
    let Some(inv) = sim
        .world
        .peek(FormId::PLAYER_REF)
        .and_then(|r| r.inventory.as_ref())
    else {
        return out;
    };
    let ceiling = if !is_merchant && armorer_skill >= 75 {
        1.25f32
    } else {
        1.0f32
    };
    for (id, extra, count) in inv.groups() {
        if count <= 0 {
            continue;
        }
        let cond = extra.condition.unwrap_or(1.0);
        if cond >= ceiling - 1e-4 {
            continue;
        }
        let Some(base) = sim.forms.get(id) else {
            continue;
        };
        let BaseData::Item(it) = &base.data else {
            continue;
        };
        if !matches!(it.kind, ItemKind::Weapon | ItemKind::Armor) {
            continue;
        }
        let name = base
            .name
            .clone()
            .or_else(|| base.edid.clone())
            .unwrap_or_else(|| format!("{:08X}", id.0));
        let enchanted = is_item_enchanted(id, magic_rt, lo);
        let max_health = lo
            .and_then(|lo| {
                decode_tes4_weapon(lo, id)
                    .map(|(_, _, _, _, hp, _, _)| hp as f32)
                    .or_else(|| decode_tes4_armor(lo, id).map(|(_, _, _, hp, _)| hp as f32))
            })
            .filter(|&hp| hp.is_finite() && hp > 0.0)
            .unwrap_or(100.0);
        out.push(RepairableItem {
            form_id: id,
            name,
            extra,
            condition: cond,
            max_health,
            enchanted,
            base_value: it.value.unwrap_or(10).max(1),
        });
    }
    out.sort_by(|a, b| {
        a.name
            .cmp(&b.name)
            .then_with(|| a.form_id.0.cmp(&b.form_id.0))
            .then_with(|| a.condition.total_cmp(&b.condition))
    });
    out
}

/// Summary of a per-instance hammer repair pass (single item or Repair All).
#[derive(Debug, Default, Clone, PartialEq)]
pub struct HammerRepairBatchSummary {
    pub repaired_count: usize,
    pub hammers_broken: usize,
    pub skipped_enchanted: usize,
    pub stopped_no_hammers: bool,
    pub armorer_levels_gained: u8,
    /// Sum of actual condition fraction increases (`new_frac - old_frac`) across repaired items.
    pub total_condition_delta: f32,
}

/// Persists one item's Oblivion condition fraction (`0.0..=1.25`), preserving Expert
/// Armorer over-repair values (`> 1.0`) that `Inventory::set_condition_one` clamps to `None`.
fn set_oblivion_condition_one(
    inv: &mut fnv_sim::inventory::Inventory,
    form_id: FormId,
    from: Extra,
    new_frac: f32,
) -> bool {
    if new_frac <= 1.0 {
        return inv.set_condition_one(form_id, from, new_frac);
    }
    let taken = inv.take_at(
        form_id,
        1,
        fnv_sim::inventory::Pick::row(from.condition, from.mods),
    );
    let Some((ex, n)) = taken.into_iter().next() else {
        return false;
    };
    if n <= 0 {
        return false;
    }
    inv.add_extra(
        form_id,
        n,
        Extra {
            condition: Some(new_frac.clamp(0.0, 1.25)),
            ..ex
        },
    );
    true
}

/// Executes per-instance Oblivion hammer repair through `perform_repair_hammer`,
/// enforcing Journeyman enchanted eligibility, hammer break rolls, `100->125%` Expert
/// over-repair, and atomic condition readback onto `game.world` (`P1-B5`).
pub fn execute_hammer_repair_batch(
    game: &mut fnv_game::game::Game<'_>,
    items: &[RepairableItem],
    rng_seed: u64,
) -> HammerRepairBatchSummary {
    let mut summary = HammerRepairBatchSummary::default();
    let mut seed = rng_seed ^ 0xA5A5_5A5A_1234_5678;

    for item in items {
        let hammers_left = game
            .world
            .item_count(FormId::PLAYER_REF, MISC_REPAIR_HAMMER)
            .unwrap_or(0);
        if hammers_left <= 0 {
            summary.stopped_no_hammers = true;
            break;
        }
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        let rng_roll = ((seed >> 40) as f32) / ((1u64 << 24) as f32);

        let mut cond_pct = (item.condition * 100.0).clamp(0.0, 125.0);
        match perform_repair_hammer_with_max_health(
            game,
            &mut cond_pct,
            item.max_health,
            item.enchanted,
            rng_roll,
        ) {
            RepairOutcome::Repaired {
                new_condition,
                hammer_broke,
                armorer_levels_gained,
                ..
            } => {
                let new_frac = (new_condition / 100.0).clamp(0.0, 1.25);
                if let Ok(inv) = game.world.inventory_mut(FormId::PLAYER_REF) {
                    if set_oblivion_condition_one(inv, item.form_id, item.extra, new_frac) {
                        summary.repaired_count += 1;
                        summary.total_condition_delta += (new_frac - item.condition).max(0.0);
                    }
                }
                if hammer_broke {
                    summary.hammers_broken += 1;
                }
                summary.armorer_levels_gained =
                    summary.armorer_levels_gained.saturating_add(armorer_levels_gained);
            }
            RepairOutcome::RequiresJourneymanArmorer => {
                summary.skipped_enchanted += 1;
            }
            RepairOutcome::NoHammer => {
                summary.stopped_no_hammers = true;
                break;
            }
            RepairOutcome::AlreadyRepaired { .. }
            | RepairOutcome::NotOblivion
            | RepairOutcome::InsufficientGold { .. } => {}
        }
    }
    summary
}

/// Executes NPC merchant service repair per-instance (`100%` ceiling, gold priced via
/// `perform_service_repair`), strictly separated from player Repair Hammer rules (`P1-B5`).
pub fn execute_merchant_repair_batch(
    game: &mut fnv_game::game::Game<'_>,
    items: &[RepairableItem],
    merchant_mercantile: u8,
    disposition: u8,
) -> Result<(usize, i32), (i32, i32)> {
    execute_merchant_repair_batch_with_delta(game, items, merchant_mercantile, disposition)
        .map(|(repaired, paid, _)| (repaired, paid))
}

/// Same as [`execute_merchant_repair_batch`], also returning the actual summed condition delta.
pub fn execute_merchant_repair_batch_with_delta(
    game: &mut fnv_game::game::Game<'_>,
    items: &[RepairableItem],
    merchant_mercantile: u8,
    disposition: u8,
) -> Result<(usize, i32, f32), (i32, i32)> {
    let mut repaired = 0usize;
    let mut total_paid = 0i32;
    let mut total_cond_delta = 0.0f32;
    for item in items {
        if item.condition >= 1.0 - 1e-4 {
            continue;
        }
        let mut cond_pct = (item.condition * 100.0).clamp(0.0, 100.0);
        match perform_service_repair(
            game,
            &mut cond_pct,
            item.base_value,
            merchant_mercantile,
            disposition,
        ) {
            RepairOutcome::Repaired {
                new_condition,
                gold_paid,
                ..
            } => {
                let new_frac = (new_condition / 100.0).clamp(0.0, 1.0);
                if let Ok(inv) = game.world.inventory_mut(FormId::PLAYER_REF) {
                    if inv.set_condition_one(item.form_id, item.extra, new_frac) {
                        repaired += 1;
                        total_paid += gold_paid;
                        total_cond_delta += (new_frac - item.condition).max(0.0);
                    }
                }
            }
            RepairOutcome::InsufficientGold { cost, available } => {
                return Err((cost, available));
            }
            _ => {}
        }
    }
    Ok((repaired, total_paid, total_cond_delta))
}

/// Stable identity key for one charge-bearing enchanted item instance (`P1-B6`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RechargeItemKey {
    pub form_id: FormId,
    /// Per-instance discriminator (condition bits + equipped bit) so two enchanted copies
    /// of the same base weapon track independent charge levels.
    pub instance_key: u32,
}

impl RechargeItemKey {
    pub fn from_extra(form_id: FormId, extra: Extra) -> Self {
        let cond_bits = extra.condition.map_or(0xFFFF_FFFE, f32::to_bits);
        let inst = cond_bits ^ if extra.equipped { 1 } else { 0 };
        Self {
            form_id,
            instance_key: inst,
        }
    }
}

/// One genuinely enchanted, charge-bearing weapon in the player's inventory (`P1-B6`).
#[derive(Clone, Debug, PartialEq)]
pub struct RechargeableItem {
    pub key: RechargeItemKey,
    pub name: String,
    pub equipped: bool,
    pub current_charge: f32,
    pub max_charge: f32,
}

impl RechargeableItem {
    pub fn ratio(&self) -> f32 {
        if self.max_charge > 0.0 {
            (self.current_charge / self.max_charge).clamp(0.0, 1.0)
        } else {
            1.0
        }
    }
}

/// Resolves the maximum weapon charge for an enchanted weapon FormID, returning `None`
/// for mundane (unenchanted) weapons!
fn resolve_weapon_max_charge(
    form_id: FormId,
    magic_rt: Option<&OblivionMagicRuntime>,
    cache_magic: &OblivionMagicData,
    lo: Option<&fnv_esm::LoadOrder>,
) -> Option<f32> {
    if let Some(rt) = magic_rt {
        if let Some(eq) = rt
            .equipped_weapon_enchant
            .as_ref()
            .filter(|w| w.form_id == form_id && w.max_charge > 0.0)
        {
            return Some(eq.max_charge);
        }
        if let Some(att) = rt.custom_item_enchants.get(&form_id) {
            if let Some(en) = rt
                .custom_enchantments
                .get(&att.enchant_id)
                .or_else(|| cache_magic.enchantments.get(&att.enchant_id))
            {
                if en.charge_amount > 0 {
                    return Some(en.charge_amount as f32);
                }
            }
            return Some(SoulLevel::Common.charge_value() as f32);
        }
    }
    if let Some(lo) = lo {
        if let Some(defs) = lo.index.get(&form_id.0) {
            if let Some(last) = defs.last() {
                let rec = lo.records[last.plugin as usize][last.ordinal as usize];
                if &rec.header.sig == b"WEAP" {
                    if let Ok(subs) = rec.subrecords() {
                        let mut enam: Option<FormId> = None;
                        let mut eamt: Option<u16> = None;
                        for s in &subs {
                            if &s.sig == b"ENAM" && s.data.len() >= 4 {
                                let raw = u32::from_le_bytes([
                                    s.data[0], s.data[1], s.data[2], s.data[3],
                                ]);
                                if raw != 0 {
                                    enam = Some(FormId(raw));
                                }
                            } else if &s.sig == b"EAMT" && s.data.len() >= 2 {
                                eamt = Some(u16::from_le_bytes([s.data[0], s.data[1]]));
                            }
                        }
                        if let Some(eid) = enam {
                            let from_eamt = eamt.filter(|&v| v > 0).map(f32::from);
                            let from_ench = cache_magic
                                .enchantments
                                .get(&eid)
                                .filter(|e| e.charge_amount > 0)
                                .map(|e| e.charge_amount as f32);
                            return from_eamt.or(from_ench).or(Some(1000.0));
                        }
                    }
                }
            }
        }
    }
    None
}

/// Builds the charge-bearing enchanted item list for the Recharge panel (`P1-B6`).
///
/// Mundane weapons are strictly excluded. Each item reports its own individual
/// `(current_charge, max_charge)`.
pub fn collect_rechargeable_items(
    sim: &SimState,
    magic_rt: Option<&OblivionMagicRuntime>,
    cache_magic: &OblivionMagicData,
    lo: Option<&fnv_esm::LoadOrder>,
) -> Vec<RechargeableItem> {
    let mut out = Vec::new();
    let Some(inv) = sim
        .world
        .peek(FormId::PLAYER_REF)
        .and_then(|r| r.inventory.as_ref())
    else {
        return out;
    };
    for (id, extra, count) in inv.groups() {
        if count <= 0 {
            continue;
        }
        let Some(base) = sim.forms.get(id) else {
            continue;
        };
        let BaseData::Item(it) = &base.data else {
            continue;
        };
        if it.kind != ItemKind::Weapon {
            continue;
        }
        let Some(max_charge) = resolve_weapon_max_charge(id, magic_rt, cache_magic, lo) else {
            continue;
        };
        if max_charge <= 0.0 {
            continue;
        }
        let key = RechargeItemKey::from_extra(id, extra);
        let current_charge = if let Some(rt) = magic_rt {
            if let Some(&c) = rt.item_instance_charges.get(&(id, key.instance_key)) {
                c.clamp(0.0, max_charge)
            } else if extra.equipped
                && rt
                    .equipped_weapon_enchant
                    .as_ref()
                    .is_some_and(|w| w.form_id == id)
            {
                rt.equipped_weapon_enchant
                    .as_ref()
                    .map_or(max_charge, |w| w.current_charge.clamp(0.0, max_charge))
            } else {
                rt.instance_charge(id, key.instance_key, max_charge)
            }
        } else {
            max_charge
        };
        let name = base
            .name
            .clone()
            .or_else(|| base.edid.clone())
            .unwrap_or_else(|| format!("{:08X}", id.0));
        out.push(RechargeableItem {
            key,
            name,
            equipped: extra.equipped,
            current_charge,
            max_charge,
        });
    }
    out.sort_by(|a, b| {
        a.name
            .cmp(&b.name)
            .then_with(|| a.key.form_id.0.cmp(&b.key.form_id.0))
            .then_with(|| a.key.instance_key.cmp(&b.key.instance_key))
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_fixtures::{base, item};
    use crate::oblivion_magic::{
        hydrate_oblivion_magic_state, snapshot_oblivion_magic_state, CustomEnchantAttachment,
    };
    use fnv_game::oblivion_magic::{EnchantmentDef, EnchantmentType};
    use fnv_game::oblivion_rpg::{OblivionCharacterState, OblivionSkill};
    use fnv_sim::forms::{ActorBase, BaseData, BaseForm, FormStore, ItemKind};
    use fnv_sim::refs::RefTable;
    use fnv_sim::SimConfig;

    fn make_item(id: FormId, name: &str, kind: ItemKind, value: i32) -> BaseForm {
        let mut data = item(kind);
        if let BaseData::Item(ref mut it) = data {
            it.value = Some(value);
            it.weight = Some(5.0);
        }
        base(id.0, Some(name), data)
    }

    #[test]
    fn repair_rules_enforce_journeyman_enchanted_expert_125_and_hammer_break() {
        let mut forms = FormStore::default();
        forms.bases.insert(
            FormId::PLAYER_BASE,
            base(
                FormId::PLAYER_BASE.0,
                Some("Hero"),
                BaseData::Actor(ActorBase {
                    entries: Vec::new(),
                    attributes: None,
                }),
            ),
        );
        let sword = FormId(0x0005_0001);
        let ench_blade = FormId(0x0005_0002);
        forms
            .bases
            .insert(sword, make_item(sword, "Steel Longsword", ItemKind::Weapon, 100));
        forms
            .bases
            .insert(ench_blade, make_item(ench_blade, "Flameblade", ItemKind::Weapon, 300));
        forms.bases.insert(
            MISC_REPAIR_HAMMER,
            make_item(MISC_REPAIR_HAMMER, "Repair Hammer", ItemKind::Misc, 15),
        );
        let forms: &'static FormStore = Box::leak(Box::new(forms));
        let refs: &'static RefTable = Box::leak(Box::new(RefTable::default()));

        let mut world = fnv_sim::World::new(forms, refs, SimConfig::default());
        world.add_item(FormId::PLAYER_REF, sword, 1).unwrap();
        world.add_item(FormId::PLAYER_REF, ench_blade, 1).unwrap();
        world
            .add_item(FormId::PLAYER_REF, MISC_REPAIR_HAMMER, 1)
            .unwrap();
        // Set ench_blade to 50% damaged, sword to 100% pristine.
        let _ = world
            .inventory_mut(FormId::PLAYER_REF)
            .unwrap()
            .set_condition_one(ench_blade, Extra::default(), 0.5);

        let mut magic_rt = OblivionMagicRuntime::default();
        magic_rt.custom_item_enchants.insert(
            ench_blade,
            CustomEnchantAttachment {
                enchant_id: FormId(0xFD80_0001),
                max_charge: 500.0,
                is_apparel: false,
            },
        );

        let sim = SimState { forms, refs, world };

        // 1. Novice (Armorer 25): 100% sword is NOT listed; enchanted blade IS listed but REFUSED.
        let novice_items = collect_repairable_items(&sim, false, 25, Some(&magic_rt), None);
        assert_eq!(novice_items.len(), 1);
        assert_eq!(novice_items[0].form_id, ench_blade);
        assert!(novice_items[0].enchanted);

        let lo = fnv_esm::LoadOrder::new(&[]).unwrap();
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
        let schema = fnv_esm::schema::Schema::load_dir(root.join("oblivion")).unwrap();
        let functions = root.join("script/functions.json");
        let json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&functions).unwrap()).unwrap();
        let mut data = fnv_game::data::GameData::build(
            &lo,
            &schema,
            fnv_script::FunctionTable::load(&functions).unwrap(),
            &json,
            refs,
        );
        data.header_format = fnv_esm::raw::HeaderFormat::Tes4;
        let mut game_world = fnv_sim::World::new(forms, refs, SimConfig::default());
        game_world.add_item(FormId::PLAYER_REF, sword, 1).unwrap();
        game_world
            .add_item(FormId::PLAYER_REF, ench_blade, 1)
            .unwrap();
        game_world
            .add_item(FormId::PLAYER_REF, MISC_REPAIR_HAMMER, 1)
            .unwrap();
        let _ = game_world
            .inventory_mut(FormId::PLAYER_REF)
            .unwrap()
            .set_condition_one(ench_blade, Extra::default(), 0.5);
        let mut game =
            fnv_game::game::Game::new(&data, game_world, fnv_game::game::GameConfig::default());
        game.player.oblivion = Some(OblivionCharacterState::default());
        game.player.oblivion.as_mut().unwrap().skills[OblivionSkill::Armorer.index()] = 25;

        let novice_res = execute_hammer_repair_batch(&mut game, &novice_items, 42);
        assert_eq!(novice_res.repaired_count, 0);
        assert_eq!(novice_res.skipped_enchanted, 1);
        assert_eq!(
            game.world
                .peek(FormId::PLAYER_REF)
                .unwrap()
                .inventory
                .as_ref()
                .unwrap()
                .condition_in_use(ench_blade)
                .unwrap_or(1.0),
            0.5,
            "enchanted gear must stay untouched below Journeyman"
        );

        // 2. Expert (Armorer 75): 100% sword IS included and repairs above 100% (up to 125%)!
        let expert_items = collect_repairable_items(&sim, false, 75, Some(&magic_rt), None);
        assert_eq!(expert_items.len(), 2, "both 50% enchanted blade and 100% steel sword eligible");
        let sword_only: Vec<_> = expert_items
            .iter()
            .filter(|i| i.form_id == sword)
            .cloned()
            .collect();
        game.player.oblivion.as_mut().unwrap().skills[OblivionSkill::Armorer.index()] = 75;
        let expert_res = execute_hammer_repair_batch(&mut game, &sword_only, 99);
        assert_eq!(expert_res.repaired_count, 1);
        let after_cond = game
            .world
            .peek(FormId::PLAYER_REF)
            .unwrap()
            .inventory
            .as_ref()
            .unwrap()
            .groups()
            .find(|(id, _, _)| *id == sword)
            .and_then(|(_, ex, _)| ex.condition)
            .unwrap_or(1.0);
        assert!(
            after_cond > 1.0 && after_cond <= 1.25 + 1e-4,
            "Expert armorer must over-repair 100% gear up to 125%, got {after_cond}"
        );

        // 3. Master (Armorer 100): hammers NEVER break across many repairs.
        let _ = game.world.add_item(FormId::PLAYER_REF, MISC_REPAIR_HAMMER, 1);
        let hammers_before = game
            .world
            .item_count(FormId::PLAYER_REF, MISC_REPAIR_HAMMER)
            .unwrap_or(0);
        game.player.oblivion.as_mut().unwrap().skills[OblivionSkill::Armorer.index()] = 100;
        let ench_only: Vec<_> = expert_items
            .iter()
            .filter(|i| i.form_id == ench_blade)
            .cloned()
            .collect();
        let master_res = execute_hammer_repair_batch(&mut game, &ench_only, 0);
        assert_eq!(master_res.repaired_count, 1);
        assert_eq!(master_res.hammers_broken, 0);
        assert_eq!(
            game.world
                .item_count(FormId::PLAYER_REF, MISC_REPAIR_HAMMER)
                .unwrap_or(0),
            hammers_before
        );
    }

    #[test]
    fn recharge_tracks_per_item_instances_excludes_mundane_and_survives_reload() {
        let mut forms = FormStore::default();
        forms.bases.insert(
            FormId::PLAYER_BASE,
            base(
                FormId::PLAYER_BASE.0,
                Some("Hero"),
                BaseData::Actor(ActorBase {
                    entries: Vec::new(),
                    attributes: None,
                }),
            ),
        );
        let mundane = FormId(0x0006_0001);
        let ench_a = FormId(0x0006_0002);
        let ench_b = FormId(0x0006_0003);
        forms
            .bases
            .insert(mundane, make_item(mundane, "Iron Sword", ItemKind::Weapon, 20));
        forms
            .bases
            .insert(ench_a, make_item(ench_a, "Frostblade", ItemKind::Weapon, 200));
        forms
            .bases
            .insert(ench_b, make_item(ench_b, "Shockblade", ItemKind::Weapon, 200));
        let forms: &'static FormStore = Box::leak(Box::new(forms));
        let refs: &'static RefTable = Box::leak(Box::new(RefTable::default()));

        let mut world = fnv_sim::World::new(forms, refs, SimConfig::default());
        world.add_item(FormId::PLAYER_REF, mundane, 1).unwrap();
        world.add_item(FormId::PLAYER_REF, ench_a, 1).unwrap();
        world.add_item(FormId::PLAYER_REF, ench_b, 1).unwrap();
        let sim = SimState { forms, refs, world };

        let mut magic_rt = OblivionMagicRuntime::default();
        let e1 = FormId(0xFD80_0010);
        let e2 = FormId(0xFD80_0011);
        for (eid, weap, name) in [(e1, ench_a, "Frostblade"), (e2, ench_b, "Shockblade")] {
            magic_rt.custom_enchantments.insert(
                eid,
                EnchantmentDef {
                    form_id: eid,
                    edid: name.to_string(),
                    enchantment_type: EnchantmentType::Weapon,
                    charge_amount: 1000,
                    enchant_cost: 50,
                    flags: 0,
                    effects: Vec::new(),
                },
            );
            magic_rt.custom_item_enchants.insert(
                weap,
                CustomEnchantAttachment {
                    enchant_id: eid,
                    max_charge: 1000.0,
                    is_apparel: false,
                },
            );
        }
        let key_a = RechargeItemKey::from_extra(ench_a, Extra::default());
        let key_b = RechargeItemKey::from_extra(ench_b, Extra::default());
        magic_rt.set_instance_charge(ench_a, key_a.instance_key, 200.0, false);
        magic_rt.set_instance_charge(ench_b, key_b.instance_key, 500.0, false);

        let cache_magic = OblivionMagicData::default();
        let rows = collect_rechargeable_items(&sim, Some(&magic_rt), &cache_magic, None);
        assert_eq!(rows.len(), 2, "mundane Iron Sword must be excluded");
        assert_eq!(rows[0].key.form_id, ench_a);
        assert!((rows[0].current_charge - 200.0).abs() < 1e-3);
        assert_eq!(rows[1].key.form_id, ench_b);
        assert!((rows[1].current_charge - 500.0).abs() < 1e-3);

        // Recharge ONLY the second item (`ench_b`) -> `ench_a` remains 200.0!
        magic_rt.set_instance_charge(ench_b, key_b.instance_key, 900.0, false);
        let snap = snapshot_oblivion_magic_state(&magic_rt);
        let mut cold = OblivionMagicRuntime::default();
        hydrate_oblivion_magic_state(&mut cold, &snap);

        let after = collect_rechargeable_items(&sim, Some(&cold), &cache_magic, None);
        assert!((after[0].current_charge - 200.0).abs() < 1e-3, "other weapon charge must not change");
        assert!((after[1].current_charge - 900.0).abs() < 1e-3, "selected weapon charge persists across cold reload");
    }
}
