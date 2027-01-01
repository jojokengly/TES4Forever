//! Correlate player casts and impacts using their spell IDs.
use super::*;
use crate::oblivion_combat::{OblivionArrowImpact, OblivionArrowSpawnRequest};
use crate::oblivion_magic::{
    OblivionMagicImpactEvent, OblivionMagicRuntime, OblivionSpellCastRequest,
};
use fnv_game::oblivion_magic::{MagicSchool, OblivionMagicData, SpellDef};

/// Pre-cast / post-cast active player effect entry used to verify that a cast spell
/// genuinely added or refreshed its own effect rather than matching an unrelated
/// pre-existing active effect.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct ActiveEffectSnap {
    pub(super) id: u64,
    pub(super) source: FormId,
    pub(super) effect_sig: [u8; 4],
    pub(super) remaining_secs: f32,
}

fn snapshot_active_effects(rt: &OblivionMagicRuntime) -> Vec<ActiveEffectSnap> {
    rt.state
        .active_effects
        .iter()
        .map(|ef| ActiveEffectSnap {
            id: ef.id,
            source: ef.source,
            effect_sig: ef.effect_sig,
            remaining_secs: ef.remaining_secs,
        })
        .collect()
}

/// Returns `true` iff `after` contains an active effect originating from `cast_spell_id`
/// (with `remaining_secs > 0.0` and matching `expected_effect_sig` when specified) that
/// was newly added (new `id` / not present in `before`) OR had its `remaining_secs`
/// strictly refreshed relative to `before`. Unrelated or unrefreshed pre-existing effects
/// never qualify.
pub(super) fn has_newly_applied_or_refreshed_spell_effect(
    cast_spell_id: FormId,
    expected_effect_sig: Option<[u8; 4]>,
    before: &[ActiveEffectSnap],
    after: &[ActiveEffectSnap],
) -> bool {
    after.iter().any(|ef| {
        if ef.source != cast_spell_id || ef.remaining_secs <= 0.0 {
            return false;
        }
        if let Some(sig) = expected_effect_sig {
            if ef.effect_sig != sig {
                return false;
            }
        }
        match before.iter().find(|prev| {
            prev.id == ef.id && prev.source == ef.source && prev.effect_sig == ef.effect_sig
        }) {
            None => true,
            Some(prev) => ef.remaining_secs > prev.remaining_secs,
        }
    })
}

/// Collects all spells known to the player across all three authoritative sources
/// (`known_spells`, `extra[PLAYER_REF].spells`, and `data.actors[PLAYER_BASE].spells`),
/// matching `oblivion_magic_render::collect_player_known_spells`.
fn collect_probe_known_spells(script: Option<&nvf_play::script::ScriptState>) -> Vec<FormId> {
    let Some(rt) = script.and_then(|s| s.rt.as_ref()) else {
        return Vec::new();
    };
    let obl = rt
        .game
        .player
        .oblivion
        .as_ref()
        .map_or(&[][..], |ch| ch.known_spells.as_slice());
    let extra = rt
        .game
        .extra
        .get(&FormId::PLAYER_REF)
        .map_or(&[][..], |e| e.spells.as_slice());
    let base = rt
        .game
        .data
        .actors
        .get(&FormId::PLAYER_BASE)
        .map_or(&[][..], |a| a.spells.as_slice());
    let mut ids = Vec::new();
    for &id in obl.iter().chain(extra).chain(base) {
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    ids
}

/// Select a playable spell in `school` generically by lowest positive cost.
/// In zero-bypass mode (`allow_unknown == false`), strictly filters to spells in `known`
/// so an unknown spell is never assigned to `active_spell`; only diagnostic mode
/// (`allow_unknown == true`) falls back to an unknown school spell.
fn select_probe_spell<'a>(
    data: &'a OblivionMagicData,
    known: &[FormId],
    school: &str,
    allow_unknown: bool,
) -> Option<&'a SpellDef> {
    let matches_school = |s: &&SpellDef| {
        if !allow_unknown && !known.contains(&s.form_id) {
            return false;
        }
        s.cost > 0
            && s.spell_type == fnv_game::oblivion_magic::SpellType::Spell
            && s.effects
                .first()
                .and_then(|e| data.effect_by_sig(e.effect_sig))
                .is_some_and(|m| format!("{:?}", m.school) == school)
    };
    data.spells
        .values()
        .filter(matches_school)
        .min_by_key(|s| {
            let first_eff = s.effects.first();
            let prefer_on_self = school == "Alteration"
                && first_eff.is_some_and(|e| {
                    e.delivery == fnv_game::oblivion_magic::CastDelivery::OnSelf
                });
            let prefer_rehe = school == "Restoration"
                && first_eff.is_some_and(|e| {
                    e.delivery == fnv_game::oblivion_magic::CastDelivery::OnSelf
                        && e.effect_sig == *b"REHE"
                });
            (
                !known.contains(&s.form_id),
                !prefer_rehe,
                !prefer_on_self,
                s.cost,
                s.form_id.0,
            )
        })
}

/// Selects a qualifying owned 1H blade (`OblivionWeaponKind::Blade1H`), preferring one
/// already equipped and never accepting a bow, axe, or 2H blade.
/// Returns `Some((blade_id, already_equipped))`, or `None` if no `Blade1H` is owned.
fn select_owned_blade_1h(
    owned: &[(FormId, bool)],
    is_blade_1h: impl Fn(FormId) -> bool,
) -> Option<(FormId, bool)> {
    if let Some(&(k, _)) = owned.iter().find(|&&(k, eq)| eq && is_blade_1h(k)) {
        return Some((k, true));
    }
    owned
        .iter()
        .find(|&&(k, _)| is_blade_1h(k))
        .map(|&(k, _)| (k, false))
}

/// Unequips any non-`Blade1H` weapons and any already-equipped broken `Blade1H`, equips and
/// verifies a usable (positive-condition) `Blade1H` via the real `fnv_sim::World` equip/unequip
/// consumers, and fails closed if any equip/unequip fails or no sound `Blade1H` is actually
/// equipped afterward (preventing broken blades or lingering bows/axes/2H blades from reaching
/// `sword` or `melee` execution).
pub(super) fn equip_and_verify_blade_1h(
    world: &mut fnv_sim::World,
    is_blade_1h: impl Fn(FormId) -> bool,
) -> Result<FormId, String> {
    let player = FormId::PLAYER_REF;
    let read_owned = |w: &fnv_sim::World| -> Vec<(FormId, bool)> {
        w.peek(player)
            .and_then(|r| r.inventory.as_ref())
            .map(|inv| {
                inv.groups()
                    .filter(|(_, _, c)| *c > 0)
                    .map(|(k, ex, _)| (k, ex.equipped))
                    .collect()
            })
            .unwrap_or_default()
    };
    let is_sound_in_use = |w: &fnv_sim::World, k: FormId| -> bool {
        w.peek(player)
            .and_then(|r| r.inventory.as_ref())
            .and_then(|inv| inv.condition_in_use(k))
            .is_some_and(|c| c > 0.0)
    };
    let owned = read_owned(world);
    let mut errors: Vec<String> = Vec::new();
    for &(k, eq) in &owned {
        if eq && world.forms.sig(k) == Some(*b"WEAP") {
            let sound_blade = is_blade_1h(k) && is_sound_in_use(world, k);
            if !sound_blade {
                if is_blade_1h(k) {
                    errors.push(format!("equipped Blade1H {:08X} is broken (condition<=0)", k.0));
                }
                if let Err(err) = world.unequip(player, k) {
                    errors.push(format!("unequip {:08X}: {err:?}", k.0));
                }
            }
        }
    }
    let post_unequip = read_owned(world);
    let already_sound_blade = select_owned_blade_1h(&post_unequip, &is_blade_1h)
        .filter(|&(k, eq)| eq && is_sound_in_use(world, k))
        .map(|(k, _)| k);
    if already_sound_blade.is_none() {
        let candidates: Vec<FormId> = post_unequip
            .iter()
            .filter(|(k, eq)| !*eq && is_blade_1h(*k))
            .map(|(k, _)| *k)
            .collect();
        for blade in candidates {
            match world.equip(player, blade) {
                Ok(_) => {
                    if is_sound_in_use(world, blade) {
                        break;
                    }
                    errors.push(format!("equipped Blade1H {:08X} is broken (condition<=0)", blade.0));
                    if let Err(err) = world.unequip(player, blade) {
                        errors.push(format!("unequip {:08X}: {err:?}", blade.0));
                    }
                }
                Err(err) => errors.push(format!("equip {:08X}: {err:?}", blade.0)),
            }
        }
    }
    let verified = read_owned(world);
    let lingering_non_blade = verified
        .iter()
        .find(|(k, eq)| *eq && world.forms.sig(*k) == Some(*b"WEAP") && !is_blade_1h(*k))
        .map(|(k, _)| *k);
    let equipped_blade = verified
        .iter()
        .find(|(k, eq)| *eq && is_blade_1h(*k))
        .map(|(k, _)| *k);
    if let Some(non_blade) = lingering_non_blade {
        return Err(format!(
            "sword setup failed: non-Blade1H weapon {:08X} remained equipped ({})",
            non_blade.0,
            if errors.is_empty() {
                "unequip did not take effect".to_string()
            } else {
                errors.join("; ")
            }
        ));
    }
    match equipped_blade {
        Some(blade) if is_sound_in_use(world, blade) => Ok(blade),
        Some(blade) => Err(format!(
            "sword setup failed: unavailable_prerequisite: equipped Blade1H {:08X} is broken{}",
            blade.0,
            if errors.is_empty() {
                String::new()
            } else {
                format!(" ({})", errors.join("; "))
            }
        )),
        None => Err(format!(
            "sword setup failed: unavailable_prerequisite: no usable Blade1H equipped{}",
            if errors.is_empty() {
                String::new()
            } else {
                format!(" ({})", errors.join("; "))
            }
        )),
    }
}

/// Equips and verifies an owned bow via `fnv_sim::World::equip` and binds a carried
/// `AMMO` stack (`count > 0`) onto `OblivionCombatState::equipped_ammo` WITHOUT calling
/// `World::equip` on `ItemKind::Ammo` (which `fnv_sim::World::equip` always rejects with
/// `SimError::NotEquippable`). Fails closed when no bow can be equipped or carried ammo
/// count is 0.
pub(super) fn equip_and_verify_bow_with_ammo(
    world: &mut fnv_sim::World,
    combat: &mut crate::oblivion_combat::OblivionCombatState,
    is_bow: impl Fn(FormId) -> bool,
) -> Result<(FormId, FormId), String> {
    let player = FormId::PLAYER_REF;
    let read_owned = |w: &fnv_sim::World| -> Vec<(FormId, bool, i32)> {
        w.peek(player)
            .and_then(|r| r.inventory.as_ref())
            .map(|inv| {
                inv.groups()
                    .filter(|(_, _, c)| *c > 0)
                    .map(|(k, ex, c)| (k, ex.equipped, c))
                    .collect()
            })
            .unwrap_or_default()
    };
    let owned = read_owned(world);
    if !owned.iter().any(|(k, eq, _)| *eq && is_bow(*k)) {
        if let Some((bow, _, _)) = owned.iter().find(|(k, _, _)| is_bow(*k)) {
            if let Err(err) = world.equip(player, *bow) {
                return Err(format!(
                    "bow setup failed: equip bow {:08X} failed: {err:?}",
                    bow.0
                ));
            }
        }
    }
    let verified = read_owned(world);
    let equipped_bow = verified
        .iter()
        .find(|(k, eq, _)| *eq && is_bow(*k))
        .map(|(k, _, _)| *k);
    let carried_ammo = verified
        .iter()
        .find(|(k, _, c)| *c > 0 && world.forms.sig(*k) == Some(*b"AMMO"))
        .map(|&(k, _, c)| (k, c));
    match (equipped_bow, carried_ammo) {
        (Some(bow), Some((ammo, count))) => {
            if let Some(existing) = combat.ammo.as_mut().filter(|a| a.form_id == ammo) {
                existing.count = count.max(0) as u32;
            } else {
                combat.ammo = Some(crate::oblivion_combat::EquippedOblivionAmmo {
                    form_id: ammo,
                    nif_path: String::new(),
                    base_damage: 1.0,
                    count: count.max(0) as u32,
                    bypasses_normal_resist: false,
                    enchanted: false,
                });
            }
            Ok((bow, ammo))
        }
        (bow, ammo) => {
            combat.ammo = None;
            Err(format!(
                "bow setup failed: bow_equipped={}, ammo_carried={}",
                bow.is_some(),
                ammo.is_some()
            ))
        }
    }
}

/// Ensures the player can honestly execute the requested school cast through the
/// real `live_cast_and_summon_hotkeys` -> `cast_oblivion_spell` pipeline:
/// - closes any open menus so `PlayState::Playing` and `world_unheld` are true;
/// - ensures a real `Oblivion.esm` spell for `school` is in `known_spells`;
/// - ensures sufficient magicka and mastery for that real spell;
/// - wounds the player before `cast_Restoration` so healing produces `hp_delta > 0`;
/// - stages a real `CreatureRat` ahead if needed for `cast_Destruction`.
pub(super) fn prepare(world: &mut World, id: &str, interventions: &mut Vec<String>) -> Option<String> {
    if matches!(id, "sword" | "melee") {
        super::close_all_menus(world);
        super::maybe_diagnostic_mutate(
            world,
            interventions,
            id,
            "grant_and_equip_sword_shield",
            |world| {
                super::interactions::live(world, |g| {
                    let player = FormId::PLAYER_REF;
                    if let Some(sword) = g.world.forms.by_edid("WeapIronLongsword") {
                        if g.world.item_count(player, sword).unwrap_or(0) == 0 {
                            let _ = g.world.add_item(player, sword, 1);
                        }
                        let _ = g.world.equip(player, sword);
                    }
                    if let Some(shield) = g
                        .world
                        .forms
                        .by_edid("ArmorIronShield")
                        .or_else(|| g.world.forms.by_edid("ArmorSteelShield"))
                    {
                        if g.world.item_count(player, shield).unwrap_or(0) == 0 {
                            let _ = g.world.add_item(player, shield, 1);
                        }
                        let _ = g.world.equip(player, shield);
                    }
                });
            },
        );
        // In default zero-bypass mode, strictly select, equip, and verify a usable 1H blade
        // (`OblivionWeaponKind::Blade1H`) and shield the player ALREADY owns in inventory
        // via the real `GameWorld::equip` / `unequip` consumers — failing closed if a broken
        // blade is rejected or a non-Blade1H weapon cannot be unequipped.
        let lo = world
            .get_resource::<nvf_play::PlayWorld>()
            .map(|pw| pw.0.lo);
        let sword_setup_result: Result<FormId, String> = super::interactions::live(world, |g| {
            let player = FormId::PLAYER_REF;
            let is_blade_1h = |k: FormId| {
                lo.is_some_and(|lo| {
                    matches!(
                        crate::oblivion_combat::decode_tes4_weapon(lo, k),
                        Some((fnv_combat::oblivion::OblivionWeaponKind::Blade1H, ..))
                    )
                })
            };
            let blade = equip_and_verify_blade_1h(&mut g.world, is_blade_1h)?;
            let owned: Vec<(FormId, bool)> = g
                .world
                .peek(player)
                .and_then(|r| r.inventory.as_ref())
                .map(|inv| {
                    inv.groups()
                        .filter(|(_, _, c)| *c > 0)
                        .map(|(k, ex, _)| (k, ex.equipped))
                        .collect()
                })
                .unwrap_or_default();
            let is_shield = |k: FormId| {
                g.world.forms.item(k).is_some_and(|item| {
                    item.kind == fnv_sim::forms::ItemKind::Armor
                        && item.slots.is_some_and(|bits| bits & (1 << 13) != 0)
                })
            };
            let has_equipped_shield = owned.iter().any(|(k, eq)| *eq && is_shield(*k));
            if !has_equipped_shield {
                if let Some((shield, _)) = owned.iter().find(|(k, _)| is_shield(*k)) {
                    if let Err(err) = g.world.equip(player, *shield) {
                        warn!("functional probe: {id} shield equip {:08X} failed: {err:?}", shield.0);
                    }
                }
            }
            Ok(blade)
        })
        .unwrap_or_else(|| Err("sword setup failed: simulation world unavailable".to_string()));
        match sword_setup_result {
            Ok(_) => {
                if let Some(mut ctrl) = world.get_resource_mut::<nvf_play::control::PlayerControl>() {
                    ctrl.pov = nvf_play::control::Pov::First;
                    ctrl.weapon_out = true;
                }
                return None;
            }
            Err(err) => {
                warn!("functional probe: {id} {err}");
                return Some(err);
            }
        }
    }
    if matches!(id, "draw" | "release") {
        super::close_all_menus(world);
        super::maybe_diagnostic_mutate(
            world,
            interventions,
            id,
            "grant_and_equip_bow_arrows",
            |world| {
                let player_pos = world
                    .get_resource::<nvf_play::player::Player>()
                    .map(|p| (p.feet, p.heading));
                let staged = super::interactions::live(world, |g| {
                    let player = FormId::PLAYER_REF;
                    if let Some(bow) = g
                        .world
                        .forms
                        .by_edid("WeapIronBow")
                        .or_else(|| g.world.forms.by_edid("WeapSteelBow"))
                    {
                        if g.world.item_count(player, bow).unwrap_or(0) == 0 {
                            let _ = g.world.add_item(player, bow, 1);
                        }
                        let _ = g.world.equip(player, bow);
                    }
                    if let Some(arrow) = g
                        .world
                        .forms
                        .by_edid("Arrow1Iron")
                        .or_else(|| g.world.forms.by_edid("Arrow2Steel"))
                    {
                        if g.world.item_count(player, arrow).unwrap_or(0) < 10 {
                            let _ = g.world.add_item(player, arrow, 10);
                        }
                        let _ = g.world.equip(player, arrow);
                    }
                    if id == "release" {
                        let (feet, heading) = player_pos?;
                        let (s, c) = heading.sin_cos();
                        let rat_base = g.world.forms.by_edid("CreatureRat")?;
                        let cell = g.world.peek(player)?.cell?;
                        let pos = [feet[0] + s * 140., feet[1] + c * 140., feet[2]];
                        let actor = g.world.place(rat_base, Some(cell), pos, [0.; 3], 1).ok()?;
                        return Some((actor, pos));
                    }
                    None
                })
                .flatten();
                if let Some((rat, pos)) = staged {
                    world.write_message(nvf_play::RefChanged::new(rat.0));
                    if let Some(mut p) = world.get_resource_mut::<nvf_play::player::Player>() {
                        let (h, pitch) =
                            nvf_play::dialogue_look::aim(p.eye(), [pos[0], pos[1], pos[2] + 18.]);
                        p.heading = h;
                        p.pitch = pitch;
                    }
                }
            },
        );
        // In default zero-bypass mode, equip any bow the player ALREADY owns in inventory
        // via `GameWorld::equip` and bind carried `AMMO` (`count > 0`) on
        // `OblivionCombatState::equipped_ammo` without calling `World::equip` on `ItemKind::Ammo`.
        let lo = world
            .get_resource::<nvf_play::PlayWorld>()
            .map(|pw| pw.0.lo);
        let bow_setup_result: Result<(FormId, FormId), String> = super::interactions::live(world, |g| {
            let is_bow = |k: FormId| {
                lo.is_some_and(|lo| {
                    matches!(
                        crate::oblivion_combat::decode_tes4_weapon(lo, k),
                        Some((fnv_combat::oblivion::OblivionWeaponKind::Bow, ..))
                    )
                })
            };
            let mut tmp_combat = crate::oblivion_combat::OblivionCombatState::default();
            equip_and_verify_bow_with_ammo(&mut g.world, &mut tmp_combat, is_bow)
        })
        .unwrap_or_else(|| Err("bow setup failed: simulation world unavailable".to_string()));
        match bow_setup_result {
            Ok((_bow, ammo)) => {
                if let Some(mut combat) =
                    world.get_resource_mut::<crate::oblivion_combat::OblivionCombatState>()
                {
                    if combat.ammo.as_ref().is_none_or(|a| a.form_id != ammo) {
                        combat.ammo = Some(crate::oblivion_combat::EquippedOblivionAmmo {
                            form_id: ammo,
                            nif_path: String::new(),
                            base_damage: 1.0,
                            count: 1,
                            bypasses_normal_resist: false,
                            enchanted: false,
                        });
                    }
                }
                if let Some(mut ctrl) = world.get_resource_mut::<nvf_play::control::PlayerControl>() {
                    ctrl.pov = nvf_play::control::Pov::First;
                    ctrl.weapon_out = true;
                }
                return None;
            }
            Err(err) => {
                warn!("functional probe: {id} {err}");
                return Some(err);
            }
        }
    }
    if id == "npc_bow" {
        super::close_all_menus(world);
        let lo = world.get_resource::<nvf_play::PlayWorld>().map(|pw| pw.0.lo);
        let archer_info = super::interactions::live(world, |g| {
            let player = FormId::PLAYER_REF;
            let is_bow = |k: FormId| {
                lo.is_some_and(|lo| {
                    matches!(
                        crate::oblivion_combat::decode_tes4_weapon(lo, k),
                        Some((fnv_combat::oblivion::OblivionWeaponKind::Bow, ..))
                    )
                })
            };
            let mut best_bow_npc = None;
            let mut best_any_npc = None;
            for cell in &g.loaded_cells {
                for &cid in g.world.placed.by_cell.get(cell).into_iter().flatten() {
                    if cid == player || g.is_dead(cid) || !g.present(cid) {
                        continue;
                    }
                    let Some(placed) = g.world.placed.get(cid) else { continue };
                    if placed.sig != *b"ACHR" {
                        continue;
                    }
                    let pos = g.world.peek(cid).map_or(placed.pos, |v| v.pos);
                    let has_bow = g
                        .world
                        .peek(cid)
                        .and_then(|r| r.inventory.as_ref())
                        .is_some_and(|inv| inv.groups().any(|(k, _, c)| c > 0 && is_bow(k)));
                    if has_bow {
                        best_bow_npc = Some((cid, pos));
                        break;
                    } else if best_any_npc.is_none() {
                        best_any_npc = Some((cid, pos));
                    }
                }
                if best_bow_npc.is_some() {
                    break;
                }
            }
            let (archer, pos) = best_bow_npc.or(best_any_npc)?;
            // Unequip any melee weapons on the staged archer so bow AI is not overridden by melee.
            let melee_to_unequip: Vec<FormId> = g
                .world
                .peek(archer)
                .and_then(|r| r.inventory.as_ref())
                .map(|inv| {
                    inv.groups()
                        .filter(|&(k, ex, c)| {
                            c > 0
                                && ex.equipped
                                && g.world.forms.sig(k) == Some(*b"WEAP")
                                && !is_bow(k)
                        })
                        .map(|(k, _, _)| k)
                        .collect()
                })
                .unwrap_or_default();
            for melee in melee_to_unequip {
                let _ = g.world.unequip(archer, melee);
            }
            if best_bow_npc.is_none() {
                // Equip a generic bow + stock carried arrows on the loaded NPC so real archer combat runs.
                if let Some(bow) = super::discover_generic_item(g.world.forms, *b"WEAP", is_bow) {
                    if g.world.item_count(archer, bow).unwrap_or(0) == 0 {
                        let _ = g.world.add_item(archer, bow, 1);
                    }
                    let _ = g.world.equip(archer, bow);
                }
            }
            let has_ammo = g
                .world
                .peek(archer)
                .and_then(|r| r.inventory.as_ref())
                .is_some_and(|inv| {
                    inv.groups()
                        .any(|(k, _, c)| c > 0 && g.world.forms.sig(k) == Some(*b"AMMO"))
                });
            if !has_ammo {
                if let Some(ammo) = super::discover_generic_item(g.world.forms, *b"AMMO", |_| true)
                {
                    let _ = g.world.add_item(archer, ammo, 20);
                }
            }
            g.start_combat(archer, player);
            Some((archer, pos))
        })
        .flatten();
        if let Some((_archer, npc_pos)) = archer_info {
            let origin = Vec3::from(npc_pos);
            let mut placed_pos = None;
            if let Some(mut phys) = world.get_resource_mut::<nvf_play::phys::PhysState>() {
                'dist: for range in [300.0_f32, 260.0, 220.0] {
                    for angle in [0.0_f32, 0.7, -0.7, 1.5, -1.5, 2.3, -2.3, std::f32::consts::PI] {
                        let dir = Vec3::new(angle.sin(), angle.cos(), 0.0);
                        let mut cand = origin + dir * range;
                        let Some(floor) = phys.ground_below(cand.into(), 64.0, 150.0) else {
                            continue;
                        };
                        cand.z = floor.point[2];
                        if (cand.z - origin.z).abs() > 64.0 {
                            continue;
                        }
                        let delta = cand - origin;
                        let dist = delta.length();
                        if dist < 64.0 {
                            continue;
                        }
                        if phys
                            .ray(
                                (origin + Vec3::Z * 54.0).into(),
                                (delta / dist).into(),
                                dist - 16.0,
                                fnv_phys::Filter {
                                    no_actors: true,
                                    ..default()
                                },
                            )
                            .is_none()
                        {
                            phys.place_player(cand.into(), 64.0, 150.0);
                            placed_pos = Some(phys.prev_feet);
                            break 'dist;
                        }
                    }
                }
            }
            if let (Some(feet), Some(mut player)) =
                (placed_pos, world.get_resource_mut::<nvf_play::player::Player>())
            {
                player.feet = feet;
                let (h, p) = nvf_play::dialogue_look::aim(
                    player.eye(),
                    [origin.x, origin.y, origin.z + 54.0],
                );
                player.heading = h;
                player.pitch = p;
            }
        }
        return None;
    }
    let school = id.strip_prefix("cast_")?;
    super::close_all_menus(world);
    let Some(data) = world
        .get_resource::<OblivionMagicRuntime>()
        .and_then(|m| m.data.clone())
    else {
        warn!("functional probe: {id} skipped, OblivionMagicRuntime data not loaded");
        return None;
    };
    let known = collect_probe_known_spells(world.get_resource::<nvf_play::script::ScriptState>());
    let allow_unknown = super::diagnostic_repair_enabled();
    let Some(spell) = select_probe_spell(&data, &known, school, allow_unknown).cloned() else {
        warn!("functional probe: {id} found no eligible spell in school {school} (allow_unknown={allow_unknown})");
        return None;
    };
    let dom_school = spell
        .effects
        .first()
        .and_then(|e| data.effect_by_sig(e.effect_sig))
        .map(|m| m.school)
        .unwrap_or(MagicSchool::Destruction);
    let req_skill = match spell.mastery {
        fnv_game::oblivion_rpg::MasteryTier::Novice => 5,
        fnv_game::oblivion_rpg::MasteryTier::Apprentice => 25,
        fnv_game::oblivion_rpg::MasteryTier::Journeyman => 50,
        fnv_game::oblivion_rpg::MasteryTier::Expert => 75,
        fnv_game::oblivion_rpg::MasteryTier::Master => 100,
    };
    let needed_mp = (spell.cost as f32).max(40.0) + 10.0;
    super::maybe_diagnostic_mutate(
        world,
        interventions,
        id,
        "grant_spell_cast_prerequisites",
        |world| {
            let player_pos = world
                .get_resource::<nvf_play::player::Player>()
                .map(|p| (p.feet, p.heading));
            let staged_rat = super::interactions::live(world, |g| {
                if let Some(o) = g.player.oblivion.as_mut() {
                    if !o.known_spells.contains(&spell.form_id) {
                        o.known_spells.push(spell.form_id);
                    }
                    let sk = dom_school.as_skill();
                    if o.skill(sk) < req_skill {
                        o.skills[sk.index()] = req_skill;
                    }
                    let max_mp = o.max_magicka();
                    if max_mp < needed_mp {
                        o.magicka_bonus += needed_mp - max_mp;
                    }
                    o.magicka = o.max_magicka();
                    if school == "Restoration" {
                        let target_hp = (o.max_health * 0.5).max(1.0);
                        if o.health > target_hp {
                            o.health = target_hp;
                        }
                    }
                }
                if school == "Destruction" {
                    let (feet, heading) = player_pos?;
                    let (s, c) = heading.sin_cos();
                    let rat_base = g.world.forms.by_edid("CreatureRat")?;
                    let cell = g.world.peek(FormId::PLAYER_REF)?.cell?;
                    let actor = g
                        .world
                        .place(
                            rat_base,
                            Some(cell),
                            [feet[0] + s * 110., feet[1] + c * 110., feet[2]],
                            [0.; 3],
                            1,
                        )
                        .ok()?;
                    return Some((actor, [feet[0] + s * 110., feet[1] + c * 110., feet[2]]));
                }
                None
            })
            .flatten();
            if let Some((rat, pos)) = staged_rat {
                world.write_message(nvf_play::RefChanged::new(rat.0));
                if let Some(mut p) = world.get_resource_mut::<nvf_play::player::Player>() {
                    let (h, pitch) =
                        nvf_play::dialogue_look::aim(p.eye(), [pos[0], pos[1], pos[2] + 32.]);
                    p.heading = h;
                    p.pitch = pitch;
                }
            }
        },
    );
    if let Some(mut menu) = world.get_resource_mut::<crate::oblivion_menu::OblivionMenuState>() {
        menu.active_spell = Some(spell.form_id);
    }
    None
}

fn should_hold_bow_input(current_id: &str, stage: StepStage, ticks: u16, bow_setup_ready: bool) -> bool {
    if !bow_setup_ready {
        return false;
    }
    (current_id == "draw"
        && matches!(
            stage,
            StepStage::Drive | StepStage::Observe | StepStage::AwaitScreenshot
        ))
        || (current_id == "release" && stage == StepStage::Drive && ticks < 25)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn keys(
    r: Option<Res<ProbeRunner>>,
    play: Option<Res<State<nvf_play::PlayState>>>,
    script: Option<Res<nvf_play::script::ScriptState>>,
    mut keys: ResMut<ButtonInput<KeyCode>>,
    mut mouse: ResMut<ButtonInput<MouseButton>>,
    runtime: Option<Res<OblivionMagicRuntime>>,
    menu: Option<ResMut<crate::oblivion_menu::OblivionMenuState>>,
    mut sent: Local<bool>,
    mut bow_held: Local<bool>,
) {
    if std::mem::take(&mut *sent) {
        keys.release(KeyCode::KeyC);
    }
    let current_id = r
        .as_deref()
        .and_then(|r| r.request.steps.get(r.cursor))
        .map(|s| s.id.as_str())
        .unwrap_or("");
    let want_bow_hold = r
        .as_deref()
        .is_some_and(|r| should_hold_bow_input(current_id, r.stage, r.ticks, r.bow_setup_ready));
    if want_bow_hold && !*bow_held {
        mouse.press(MouseButton::Left);
        *bow_held = true;
    } else if !want_bow_hold && *bow_held {
        mouse.release(MouseButton::Left);
        *bow_held = false;
    }
    let Some(r) = r.filter(|r| {
        r.stage == StepStage::Drive
            && !r.step_fields.contains_key("spell")
            && (r.ticks == 0 || (r.ticks <= 30 && r.ticks % 10 == 0))
    }) else {
        return;
    };
    if play.is_some_and(|p| *p.get() != nvf_play::PlayState::Playing) {
        return;
    }
    let Some(school) = r.request.steps[r.cursor].id.strip_prefix("cast_") else {
        return;
    };
    let Some(data) = runtime.as_deref().and_then(|m| m.data.as_ref()) else {
        return;
    };
    let Some(mut menu) = menu else { return };
    let live_known = collect_probe_known_spells(script.as_deref());
    let allow_unknown = super::diagnostic_repair_enabled();
    let known = effective_drive_known_spells(&live_known, &r.before.spells, allow_unknown);
    if let Some(spell) = select_probe_spell(data, known, school, allow_unknown) {
        menu.active_spell = Some(spell.form_id);
        keys.press(KeyCode::KeyC);
        *sent = true;
    } else if r.ticks == 0 {
        warn!("functional probe: cast_{school} has no castable spell (allow_unknown={allow_unknown})");
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn results(
    r: Option<ResMut<ProbeRunner>>,
    script: Option<Res<nvf_play::script::ScriptState>>,
    magic_rt: Option<Res<OblivionMagicRuntime>>,
    mut casts: MessageReader<OblivionSpellCastRequest>,
    mut impacts: MessageReader<OblivionMagicImpactEvent>,
    mut arrows: MessageReader<OblivionArrowSpawnRequest>,
    mut hits: MessageReader<OblivionArrowImpact>,
) {
    let Some(mut r) = r.filter(|r| r.stage == StepStage::Drive) else {
        casts.clear();
        impacts.clear();
        arrows.clear();
        hits.clear();
        return;
    };
    let id = &r.request.steps[r.cursor].id;
    if id.starts_with("cast_") {
        let cur_mp = script
            .as_deref()
            .and_then(|s| s.rt.as_ref())
            .and_then(|rt| rt.game.player.oblivion.as_ref())
            .map(|o| f64::from(o.magicka));
        if !r.step_fields.contains_key("spell") {
            if let Some(mp) = cur_mp {
                r.pre_cast_mp = Some(r.pre_cast_mp.map_or(mp, |prev| prev.max(mp)));
            }
            if let Some(rt) = magic_rt.as_deref() {
                r.before_active_effects = Some(snapshot_active_effects(rt));
            }
        }
        for e in casts.read().filter(|e| e.caster == FormId::PLAYER_REF) {
            r.step_fields
                .insert("school".into(), json!(format!("{:?}", e.school)));
            r.step_fields.insert("spell".into(), json!(e.spell_id.0));
        }
        if r.step_fields.contains_key("spell") {
            if let (Some(pre), Some(cur)) = (r.pre_cast_mp, cur_mp) {
                if cur < pre {
                    let drop = pre - cur;
                    r.observed_magicka_spent =
                        Some(r.observed_magicka_spent.unwrap_or(0.0).max(drop));
                }
            }
        }
        for e in impacts.read() {
            if e.caster != FormId::PLAYER_REF
                || r.step_fields.get("spell") != Some(&json!(e.spell_id.0))
            {
                continue;
            }
            let prev_hp = r
                .step_fields
                .get("hp_delta")
                .and_then(Value::as_f64)
                .unwrap_or(0.0);
            if prev_hp == 0.0 || e.outcome.target_health_delta.abs() > 0.0 {
                r.step_fields
                    .insert("hp_delta".into(), json!(e.outcome.target_health_delta));
            }
            let effect_applied = (e.outcome.effective_magnitude > 0. && e.outcome.kind.is_some())
                || (e.target == FormId::PLAYER_REF
                    && r.before_active_effects
                        .as_deref()
                        .zip(magic_rt.as_deref())
                        .is_some_and(|(before, rt)| {
                            let after = snapshot_active_effects(rt);
                            has_newly_applied_or_refreshed_spell_effect(
                                e.spell_id,
                                Some(e.effect_sig),
                                before,
                                &after,
                            )
                        }));
            let already_altered = r
                .step_fields
                .get("altered")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            r.step_fields
                .insert("altered".into(), json!(already_altered || effect_applied));
        }
    } else if id == "release" {
        if !r.bow_setup_ready {
            arrows.clear();
            hits.clear();
            r.step_fields
                .insert("bow_setup_ready".into(), json!(false));
            if let Some(err) = r.bow_setup_error.clone() {
                r.step_fields.insert("error".into(), json!(err));
            }
            return;
        }
        if arrows.read().count() > 0 {
            r.step_fields.insert("projectile".into(), json!(true));
        }
        for e in hits.read() {
            r.step_fields
                .insert("hit".into(), json!(e.target.is_some() && e.damage > 0.));
            r.step_fields
                .insert("impact_damage".into(), json!(e.damage));
        }
    }
}

#[cfg(test)]
#[test]
fn w8_r3_m5_failed_bow_setup_suppresses_input_and_rejects_release_evidence() {
    assert!(!should_hold_bow_input("draw", StepStage::Drive, 5, false));
    assert!(!should_hold_bow_input("release", StepStage::Drive, 5, false));
    assert!(should_hold_bow_input("draw", StepStage::Drive, 5, true));
    assert!(should_hold_bow_input("release", StepStage::Drive, 5, true));

    let mut app = App::new();
    app.add_message::<OblivionSpellCastRequest>();
    app.add_message::<OblivionMagicImpactEvent>();
    app.add_message::<OblivionArrowSpawnRequest>();
    app.add_message::<OblivionArrowImpact>();
    app.init_resource::<ButtonInput<KeyCode>>();
    app.init_resource::<ButtonInput<MouseButton>>();

    let mut runner = ProbeRunner::new(ProofRequest {
        version: 1,
        run: "test".into(),
        phase: "story".into(),
        steps: vec![ProofStep {
            id: "release".into(),
            action: "release".into(),
            after: None,
        }],
    });
    runner.stage = StepStage::Drive;
    runner.ticks = 5;
    runner.bow_setup_ready = false;
    runner.bow_setup_error = Some("bow setup failed: bow_equipped=false, ammo_equipped=false".into());
    runner
        .step_fields
        .insert("bow_setup_ready".into(), json!(false));
    runner.step_fields.insert(
        "error".into(),
        json!("bow setup failed: bow_equipped=false, ammo_equipped=false"),
    );
    app.insert_resource(runner);
    app.add_systems(Update, (keys, results));

    app.world_mut().write_message(OblivionArrowSpawnRequest {
        origin: [0.0; 3],
        velocity: [0.0, 1500.0, 0.0],
        nif_path: String::new(),
        ammo_id: FormId(0x100),
        bow_damage: 10.0,
        arrow_damage: 5.0,
        tension: 1.0,
        sneak: false,
        material: fnv_combat::oblivion::OblivionWeaponMaterial::Normal,
        poison: None,
    });
    app.world_mut().write_message(OblivionArrowImpact {
        velocity: [0.0, 1500.0, 0.0],
        target: Some(0x200),
        position: [0.0; 3],
        damage: 10.0,
        knocked_down: false,
        paralyzed: false,
        recoverable: true,
        ammo_id: FormId(0x100),
        nif_path: String::new(),
        placed_ref: None,
    });
    app.update();

    let mouse = app.world().resource::<ButtonInput<MouseButton>>();
    assert!(!mouse.pressed(MouseButton::Left), "failed bow setup must suppress MouseLeft draw/release input");
    let r = app.world().resource::<ProbeRunner>();
    assert_eq!(r.step_fields.get("bow_setup_ready"), Some(&json!(false)));
    assert_eq!(
        r.step_fields.get("error"),
        Some(&json!("bow setup failed: bow_equipped=false, ammo_equipped=false"))
    );
    assert!(!r.step_fields.contains_key("projectile"), "failed bow setup must reject projectile evidence");
    assert!(!r.step_fields.contains_key("hit"), "failed bow setup must reject hit evidence");
    assert!(!r.step_fields.contains_key("impact_damage"), "failed bow setup must reject impact_damage evidence");
}

#[cfg(test)]
#[test]
fn select_probe_spell_prefers_known_and_falls_back_to_school_spell() {
    use fnv_game::oblivion_magic::{CastDelivery, EffectItemDef, OblivionMagicEffectDef, SpellType};
    use fnv_game::oblivion_rpg::MasteryTier;
    let mut data = OblivionMagicData::default();
    for (fid, edid, sig, school) in [
        (0x1872, "FIDG", *b"FIDG", MagicSchool::Destruction),
        (0x188c, "REHE", *b"REHE", MagicSchool::Restoration),
        (0x189c, "SHLD", *b"SHLD", MagicSchool::Alteration),
        (0x18bc, "ZSKE", *b"ZSKE", MagicSchool::Conjuration),
    ] {
        data.magic_effects_by_sig.insert(sig, FormId(fid));
        data.magic_effects.insert(
            FormId(fid),
            OblivionMagicEffectDef {
                form_id: FormId(fid),
                edid: edid.into(),
                sig,
                name: edid.into(),
                description: String::new(),
                model_path: String::new(),
                icon_path: String::new(),
                flags: 0,
                base_cost: 1.0,
                associated_item: FormId(0),
                school,
                resist_value: -1,
                counter_effect_count: 0,
                counter_effects: Vec::new(),
                light_id: FormId(0),
                projectile_speed: 0.0,
                enchant_effect_id: FormId(0),
                enchant_shader_id: FormId(0),
                casting_sound_id: FormId(0),
                bolt_sound_id: FormId(0),
                hit_sound_id: FormId(0),
                area_sound_id: FormId(0),
                ce_enchant_factor: 1.0,
                ce_barter_factor: 1.0,
            },
        );
    }
    let mk = |fid, edid: &str, sig, cost, delivery| SpellDef {
        form_id: FormId(fid),
        edid: edid.into(),
        name: edid.into(),
        spell_type: SpellType::Spell,
        cost,
        mastery: MasteryTier::Novice,
        flags: 0,
        effects: vec![EffectItemDef {
            effect_sig: sig,
            magnitude: 10,
            area: 0,
            duration: 10,
            delivery,
            actor_value: -1,
        }],
    };
    data.spells.insert(
        FormId(0xa97df),
        mk(0xa97df, "Flare", *b"FIDG", 11, CastDelivery::OnTarget),
    );
    data.spells.insert(
        FormId(0x27442),
        mk(0x27442, "Heal", *b"REHE", 14, CastDelivery::OnSelf),
    );
    data.spells.insert(
        FormId(0xa97a7),
        mk(0xa97a7, "Protect", *b"SHLD", 10, CastDelivery::OnSelf),
    );
    data.spells.insert(
        FormId(0xaa05f),
        mk(0xaa05f, "SummonSkel", *b"ZSKE", 45, CastDelivery::OnSelf),
    );
    data.spells.insert(
        FormId(0),
        mk(0, "ExcludedZeroCost", *b"REHE", 0, CastDelivery::OnSelf),
    );
    let known = [FormId(0xa97df), FormId(0)];
    // (a) Zero-bypass mode (`allow_unknown == false`): excludes zero-cost spells and
    // returns None when no known playable spell exists in that school (never assigns an
    // unknown spell to `active_spell`).
    assert_eq!(select_probe_spell(&data, &known, "Restoration", false), None);
    assert_eq!(select_probe_spell(&data, &known, "Alteration", false), None);
    assert_eq!(select_probe_spell(&data, &known, "Conjuration", false), None);

    // Low-cost playable spells (`cost > 0`, e.g. 9) ARE admitted when known, never when unknown.
    data.spells.insert(
        FormId(9),
        mk(9, "LowCostHeal", *b"REHE", 9, CastDelivery::OnSelf),
    );
    assert_eq!(select_probe_spell(&data, &known, "Restoration", false), None);
    assert_eq!(
        select_probe_spell(&data, &[FormId(0), FormId(9)], "Restoration", false)
            .unwrap()
            .form_id,
        FormId(9),
        "known positive-cost spell (cost=9) must be selectable"
    );

    // (b) Zero-bypass mode (`allow_unknown == false`): selects the lowest-cost known spell
    // in the requested school.
    data.spells.insert(
        FormId(0xbb001),
        mk(0xbb001, "SynthFireHigh", *b"FIDG", 43, CastDelivery::OnTarget),
    );
    assert_eq!(
        select_probe_spell(&data, &[FormId(0xa97df), FormId(0xbb001)], "Destruction", false)
            .unwrap()
            .form_id,
        FormId(0xa97df),
        "zero-bypass must select lowest-cost known spell in school"
    );
    assert_eq!(
        select_probe_spell(&data, &[FormId(0xbb001)], "Destruction", false)
            .unwrap()
            .form_id,
        FormId(0xbb001),
        "zero-bypass must ignore cheaper unknown spell when only 0xbb001 is known"
    );

    // (c) Diagnostic mode (`allow_unknown == true`): falls back to lowest-cost school spell.
    assert_eq!(
        select_probe_spell(&data, &known, "Destruction", true)
            .unwrap()
            .form_id,
        FormId(0xa97df)
    );
    assert_eq!(
        select_probe_spell(&data, &known, "Restoration", true)
            .unwrap()
            .form_id,
        FormId(9)
    );
    data.spells.remove(&FormId(9));
    assert_eq!(
        select_probe_spell(&data, &known, "Restoration", true)
            .unwrap()
            .form_id,
        FormId(0x27442)
    );
    assert_eq!(
        select_probe_spell(&data, &known, "Alteration", true)
            .unwrap()
            .form_id,
        FormId(0xa97a7)
    );
    assert_eq!(
        select_probe_spell(&data, &known, "Conjuration", true)
            .unwrap()
            .form_id,
        FormId(0xaa05f)
    );

    // Zero-bypass Drive path must NEVER fall back to stale Prepare snapshot spells when
    // the spell was removed between Prepare and Drive (live_known is empty).
    let before_snapshot = [FormId(0xa97df)];
    let live_after_removal: [FormId; 0] = [];
    let effective_zero_bypass =
        effective_drive_known_spells(&live_after_removal, &before_snapshot, false);
    assert!(effective_zero_bypass.is_empty());
    assert!(
        select_probe_spell(&data, effective_zero_bypass, "Destruction", false).is_none(),
        "zero-bypass drive must fail closed when live membership is empty despite stale Prepare snapshot"
    );
}

/// Authoritative known-spell slice for Drive-time spell selection: in ordinary zero-bypass
/// mode (`allow_unknown == false`), uses live membership exclusively and never falls back to
/// a stale Prepare-time snapshot if a spell was removed between Prepare and Drive.
fn effective_drive_known_spells<'a>(
    live_known: &'a [FormId],
    before_spells: &'a [FormId],
    allow_unknown: bool,
) -> &'a [FormId] {
    if !allow_unknown {
        live_known
    } else if live_known.is_empty() {
        before_spells
    } else {
        live_known
    }
}

/// The restore system rehydrates render summons from the casting state.
/// Clear both copies before despawning every player-owned render root.
pub(super) fn dismiss_summons(world: &mut World) {
    use crate::magic_render::ActiveOblivionSummons;
    if let Some(mut magic) = world.get_resource_mut::<OblivionMagicRuntime>() {
        magic.state.active_summon = None;
        magic.active_summon = None;
    }
    let mut roots = Vec::new();
    if let Some(mut active) = world.get_resource_mut::<ActiveOblivionSummons>() {
        active.entries.retain(|(caster, _, _), entry| {
            if *caster != FormId::PLAYER_REF {
                return true;
            }
            roots.push(entry.entity);
            false
        });
    }
    info!(
        "functional probe: dismissing {} player summons",
        roots.len()
    );
    for entity in roots {
        if let Ok(e) = world.get_entity_mut(entity) {
            e.despawn();
        }
    }
}

#[test]
fn dismissal_removes_all_player_summon_roots() {
    use crate::magic_render::{ActiveOblivionSummons, ActiveSummonEntry};
    let mut world = World::new();
    let mut active = ActiveOblivionSummons::default();
    let mut roots = Vec::new();
    for id in 1..=3 {
        let caster = if id == 3 {
            FormId(9)
        } else {
            FormId::PLAYER_REF
        };
        let entity = world.spawn_empty().id();
        roots.push(entity);
        active.insert(
            (caster, FormId(id), FormId(4)),
            ActiveSummonEntry {
                entity,
                remaining_secs: 10.,
            },
        );
    }
    world.insert_resource(active);
    dismiss_summons(&mut world);
    assert_eq!(world.resource::<ActiveOblivionSummons>().entries.len(), 1);
    assert!(world.get_entity(roots[0]).is_err());
    assert!(world.get_entity(roots[1]).is_err());
    assert!(world.get_entity(roots[2]).is_ok());
}

#[test]
fn destruction_projectile_speed_and_results_emit_hp_delta() {
    use fnv_game::oblivion_magic::{
        resolve_delivery, CastDelivery, EffectExecOutcome, EffectItemDef, OblivionMagicEffectDef,
        DEFAULT_PROJECTILE_SPEED,
    };
    // Real Oblivion.esm FIDG stores projectile_speed = 1.0 (a multiplier on fMagicProjectileBaseSpeed).
    let fidg = OblivionMagicEffectDef {
        form_id: FormId(0x1872),
        edid: "FIDG".into(),
        sig: *b"FIDG",
        name: "Fire Damage".into(),
        description: String::new(),
        model_path: String::new(),
        icon_path: String::new(),
        flags: 0,
        base_cost: 1.0,
        associated_item: FormId(0),
        school: MagicSchool::Destruction,
        resist_value: -1,
        counter_effect_count: 0,
        counter_effects: Vec::new(),
        light_id: FormId(0),
        projectile_speed: 1.0,
        enchant_effect_id: FormId(0),
        enchant_shader_id: FormId(0),
        casting_sound_id: FormId(0),
        bolt_sound_id: FormId(0),
        hit_sound_id: FormId(0),
        area_sound_id: FormId(0),
        ce_enchant_factor: 1.0,
        ce_barter_factor: 1.0,
    };
    let eff = EffectItemDef {
        effect_sig: *b"FIDG",
        magnitude: 20,
        area: 0,
        duration: 0,
        delivery: CastDelivery::OnTarget,
        actor_value: -1,
    };
    let spec = resolve_delivery(&eff, Some(&fidg), false);
    assert!(
        (spec.projectile_speed - DEFAULT_PROJECTILE_SPEED).abs() < 1e-4,
        "expected multiplier 1.0 -> {DEFAULT_PROJECTILE_SPEED} u/s, got {}",
        spec.projectile_speed
    );

    // Verify combat::results records school, spell, hp_delta = -20.0, and altered = true.
    let mut app = App::new();
    app.add_message::<OblivionSpellCastRequest>()
        .add_message::<OblivionMagicImpactEvent>()
        .add_message::<OblivionArrowSpawnRequest>()
        .add_message::<OblivionArrowImpact>()
        .add_systems(Update, results);
    let mut runner = ProbeRunner::new(ProofRequest {
        version: 1,
        run: "unit".into(),
        phase: "functional".into(),
        steps: vec![ProofStep {
            id: "cast_Destruction".into(),
            action: String::new(),
            after: None,
        }],
    });
    runner.stage = StepStage::Drive;
    app.insert_resource(runner);
    let spell_id = FormId(0x000A_97E0);
    app.world_mut().write_message(OblivionSpellCastRequest {
        cast_id: 1,
        caster: FormId::PLAYER_REF,
        spell_id,
        school: MagicSchool::Destruction,
        delivery: CastDelivery::OnTarget,
        perspective: fnv_combat::oblivion::AnimPerspective::FirstPerson,
        clip_path: "",
        cast_sound_path: String::new(),
        magicka_cost: 43.0,
        origin: None,
    });
    app.world_mut().write_message(OblivionMagicImpactEvent {
        cast_id: 1,
        caster: FormId::PLAYER_REF,
        target: FormId(0x5555),
        spell_id,
        position: [0.0; 3],
        effect_sig: *b"FIDG",
        school: MagicSchool::Destruction,
        nif_path: String::new(),
        efsh: None,
        hit_sound_path: String::new(),
        area_sound_path: String::new(),
        outcome: EffectExecOutcome {
            kind: Some(fnv_game::oblivion_magic::MgefKind::FireDamage),
            effective_magnitude: 20.0,
            target_health_delta: -20.0,
            ..Default::default()
        },
    });
    app.update();
    let fields = &app.world().resource::<ProbeRunner>().step_fields;
    assert_eq!(fields.get("school"), Some(&json!("Destruction")));
    assert_eq!(fields.get("spell"), Some(&json!(spell_id.0)));
    assert_eq!(fields.get("hp_delta"), Some(&json!(-20.0)));
    assert_eq!(fields.get("altered"), Some(&json!(true)));
}

#[cfg(test)]
#[test]
fn w9_r3_sword_selection_picks_blade1h_over_bow_and_blade2h_and_replaces_equipped_non_blade1h() {
    let bow = FormId(0x1001);
    let blade_2h = FormId(0x1002);
    let blade_1h = FormId(0x1003);
    let is_blade_1h = |k: FormId| k == blade_1h;

    // (1) Mixed unequipped inventory (bow + Blade2H + Blade1H) selects Blade1H.
    let mixed = [(bow, false), (blade_2h, false), (blade_1h, false)];
    assert_eq!(
        select_owned_blade_1h(&mixed, is_blade_1h),
        Some((blade_1h, false))
    );

    // (2) Previously equipped bow or Blade2H with Blade1H in pack selects Blade1H for switch.
    let eq_bow = [(bow, true), (blade_2h, false), (blade_1h, false)];
    assert_eq!(
        select_owned_blade_1h(&eq_bow, is_blade_1h),
        Some((blade_1h, false))
    );
    let eq_2h = [(bow, false), (blade_2h, true), (blade_1h, false)];
    assert_eq!(
        select_owned_blade_1h(&eq_2h, is_blade_1h),
        Some((blade_1h, false))
    );

    // (3) Already-equipped Blade1H is retained without re-equip.
    let eq_1h = [(bow, false), (blade_1h, true)];
    assert_eq!(
        select_owned_blade_1h(&eq_1h, is_blade_1h),
        Some((blade_1h, true))
    );

    // (4) Negative control: inventory with only bow + Blade2H returns None.
    let no_1h = [(bow, true), (blade_2h, false)];
    assert_eq!(select_owned_blade_1h(&no_1h, is_blade_1h), None);
}

#[cfg(test)]
#[test]
fn w9_r4_equip_and_verify_blade_1h_rejects_broken_blade_and_unequips_non_blade_and_blocks_melee() {
    use crate::test_fixtures::{base, item};
    use fnv_sim::forms::{ActorBase, BaseData, FormStore, ItemKind};
    use fnv_sim::{SimConfig, World as SimWorld};

    let axe = FormId(0x0088_A001);
    let broken_blade = FormId(0x0088_A002);
    let healthy_blade = FormId(0x0088_A003);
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
    for (id, name) in [
        (axe, "Synth Battle Axe"),
        (broken_blade, "Synth Broken Blade"),
        (healthy_blade, "Synth Sound Blade"),
    ] {
        let mut b = base(id.0, Some(name), item(ItemKind::Weapon));
        b.sig = *b"WEAP";
        forms.bases.insert(id, b);
        forms.sigs.insert(id, *b"WEAP");
    }
    let forms: &'static FormStore = Box::leak(Box::new(forms));
    let refs: &'static fnv_sim::refs::RefTable =
        Box::leak(Box::new(fnv_sim::refs::RefTable::default()));
    let mut sim_world = SimWorld::new(forms, refs, SimConfig::default());
    sim_world
        .add_item(FormId::PLAYER_REF, axe, 1)
        .expect("add axe");
    sim_world
        .equip(FormId::PLAYER_REF, axe)
        .expect("equip non-blade axe");
    sim_world
        .add_item(FormId::PLAYER_REF, broken_blade, 1)
        .expect("add broken blade");
    assert!(
        sim_world
            .inventory_mut(FormId::PLAYER_REF)
            .expect("player inv")
            .set_condition_one(broken_blade, default(), 0.0),
        "break blade condition to 0.0"
    );

    let is_blade_1h = |k: FormId| k == broken_blade || k == healthy_blade;

    // (1) Previously equipped axe + only a broken Blade1H:
    //     must unequip the axe, catch SimError::Broken on broken_blade, verify no weapon equipped,
    //     and return Err (blocking `sword` / `melee` from running on the wrong weapon).
    let err = equip_and_verify_blade_1h(&mut sim_world, is_blade_1h)
        .expect_err("broken Blade1H must fail sword/melee setup");
    assert!(
        err.contains("unavailable_prerequisite") && err.contains("Broken"),
        "expected unavailable_prerequisite + Broken diagnostic, got: {err}"
    );
    let inv = sim_world
        .peek(FormId::PLAYER_REF)
        .and_then(|r| r.inventory.as_ref())
        .expect("player inv");
    assert!(
        !inv.is_equipped(axe),
        "previously equipped non-Blade1H axe must be unequipped even when Blade1H fails"
    );
    assert!(!inv.is_equipped(broken_blade));

    // (2) Already-equipped broken Blade1H ONLY (equipped while sound, then broken in-place):
    //     must detect condition_in_use <= 0, unequip it, and return Err instead of Ok.
    let eq_broken_only = FormId(0x0088_A004);
    {
        let mut forms2 = FormStore::default();
        forms2.bases.insert(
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
        for (id, name) in [
            (eq_broken_only, "Synth Worn Blade"),
            (healthy_blade, "Synth Fresh Blade"),
        ] {
            let mut b = base(id.0, Some(name), item(ItemKind::Weapon));
            b.sig = *b"WEAP";
            forms2.bases.insert(id, b);
            forms2.sigs.insert(id, *b"WEAP");
        }
        let forms2: &'static FormStore = Box::leak(Box::new(forms2));
        let refs2: &'static fnv_sim::refs::RefTable =
            Box::leak(Box::new(fnv_sim::refs::RefTable::default()));
        let mut w2 = SimWorld::new(forms2, refs2, SimConfig::default());
        w2.add_item(FormId::PLAYER_REF, eq_broken_only, 1)
            .expect("add blade");
        w2.equip(FormId::PLAYER_REF, eq_broken_only)
            .expect("equip blade while sound");
        // Break the equipped blade in-place (preserving equipped=true).
        assert!(
            w2.inventory_mut(FormId::PLAYER_REF)
                .expect("player inv")
                .set_condition_one(
                    eq_broken_only,
                    fnv_sim::inventory::Extra {
                        equipped: true,
                        ..default()
                    },
                    0.0,
                ),
            "break equipped blade in-place"
        );
        let is_b = |k: FormId| k == eq_broken_only || k == healthy_blade;
        let err_eq = equip_and_verify_blade_1h(&mut w2, is_b)
            .expect_err("already-equipped broken Blade1H must NOT pass verification");
        assert!(err_eq.contains("broken"), "got: {err_eq}");
        assert!(
            !w2.peek(FormId::PLAYER_REF)
                .and_then(|r| r.inventory.as_ref())
                .unwrap()
                .is_equipped(eq_broken_only),
            "broken equipped Blade1H must be unequipped"
        );

        // (3) Already-equipped broken Blade1H + healthy Blade1H alternative:
        //     must unequip the broken blade and equip + verify the healthy Blade1H.
        assert!(
            w2.inventory_mut(FormId::PLAYER_REF)
                .expect("player inv")
                .set_condition_one(
                    eq_broken_only,
                    fnv_sim::inventory::Extra {
                        condition: Some(0.0),
                        ..default()
                    },
                    1.0,
                ),
            "restore temporarily to re-equip"
        );
        w2.equip(FormId::PLAYER_REF, eq_broken_only)
            .expect("re-equip blade");
        assert!(
            w2.inventory_mut(FormId::PLAYER_REF)
                .expect("player inv")
                .set_condition_one(
                    eq_broken_only,
                    fnv_sim::inventory::Extra {
                        equipped: true,
                        ..default()
                    },
                    0.0,
                ),
            "break equipped blade again"
        );
        w2.add_item(FormId::PLAYER_REF, healthy_blade, 1)
            .expect("add healthy alternative");
        let chosen_alt = equip_and_verify_blade_1h(&mut w2, is_b)
            .expect("must switch from already-equipped broken blade to healthy Blade1H");
        assert_eq!(chosen_alt, healthy_blade);
        let inv_alt = w2
            .peek(FormId::PLAYER_REF)
            .and_then(|r| r.inventory.as_ref())
            .unwrap();
        assert!(inv_alt.is_equipped(healthy_blade));
        assert!(!inv_alt.is_equipped(eq_broken_only));
    }

    // (4) Re-equip axe and also carry a healthy Blade1H:
    //     must unequip axe, skip rejected broken blade, equip & verify healthy Blade1H.
    sim_world
        .equip(FormId::PLAYER_REF, axe)
        .expect("re-equip axe");
    sim_world
        .add_item(FormId::PLAYER_REF, healthy_blade, 1)
        .expect("add healthy blade");
    let chosen = equip_and_verify_blade_1h(&mut sim_world, is_blade_1h)
        .expect("healthy Blade1H must succeed after skipping broken blade");
    assert_eq!(chosen, healthy_blade);
    let inv2 = sim_world
        .peek(FormId::PLAYER_REF)
        .and_then(|r| r.inventory.as_ref())
        .expect("player inv");
    assert!(inv2.is_equipped(healthy_blade));
    assert!(!inv2.is_equipped(axe));

    // (5) Consumer-level `melee` & `sword` gate through Drive AND Observe with a stale
    //     Blade1H OblivionCombatState: receipts::observe must NOT overwrite failed setup fields!
    for step_name in ["melee", "sword"] {
        let mut world = World::new();
        let mut stale_combat = crate::oblivion_combat::OblivionCombatState::default();
        stale_combat.weapon = Some(crate::oblivion_combat::EquippedOblivionWeapon {
            form_id: healthy_blade,
            kind: fnv_combat::oblivion::OblivionWeaponKind::Blade1H,
            material: fnv_combat::oblivion::OblivionWeaponMaterial::Normal,
            base_damage: 10.0,
            weapon_weight: 5.0,
            condition: 1.0,
            max_health: 100,
            enchanted: false,
            unbreakable: false,
            poison: None,
        });
        world.insert_resource(stale_combat);
        let mut runner = ProbeRunner::new(ProofRequest {
            version: 1,
            run: format!("w9_r5_{step_name}"),
            phase: "story".into(),
            steps: vec![ProofStep {
                id: step_name.into(),
                action: step_name.into(),
                after: None,
            }],
        });
        runner.stage = if step_name == "melee" {
            StepStage::Drive
        } else {
            StepStage::Observe
        };
        runner.sword_setup_ready = false;
        runner.sword_setup_error = Some(err.clone());
        world.insert_resource(runner);
        if step_name == "melee" {
            // Tick 1: Drive skips melee attack and transitions to Observe.
            super::step_probe_world(&mut world);
            assert_eq!(world.resource::<ProbeRunner>().stage, StepStage::Observe);
        }
        // Tick 2: Observe runs receipts::observe (seeing stale Blade1H!) and must STILL preserve
        // failed setup fields at the end of Observe.
        super::step_probe_world(&mut world);
        let r = world.resource::<ProbeRunner>();
        assert_eq!(r.stage, StepStage::AwaitScreenshot);
        assert_eq!(r.step_fields.get("sword_setup_ready"), Some(&json!(false)));
        assert_eq!(
            r.step_fields.get("sword"),
            Some(&json!(false)),
            "{step_name}: stale Blade1H combat state must NOT overwrite sword=false after Observe"
        );
        if step_name == "melee" {
            assert_eq!(r.step_fields.get("hit"), Some(&json!(false)));
            assert_eq!(r.step_fields.get("hp_delta"), Some(&json!(0.0)));
        }
        assert_eq!(r.step_fields.get("error"), Some(&json!(err)));
    }

    // (6) Positive control: successful `sword` and `melee` setup (`sword_setup_ready == true`)
    //     whose Prepare cleared `step_fields` MUST still emit `sword_setup_ready == true`
    //     in the completed post-Observe receipt.
    for step_name in ["sword", "melee"] {
        let mut world = World::new();
        let mut combat_ok = crate::oblivion_combat::OblivionCombatState::default();
        combat_ok.weapon = Some(crate::oblivion_combat::EquippedOblivionWeapon {
            form_id: healthy_blade,
            kind: fnv_combat::oblivion::OblivionWeaponKind::Blade1H,
            material: fnv_combat::oblivion::OblivionWeaponMaterial::Normal,
            base_damage: 10.0,
            weapon_weight: 5.0,
            condition: 1.0,
            max_health: 100,
            enchanted: false,
            unbreakable: false,
            poison: None,
        });
        world.insert_resource(combat_ok);
        let mut runner = ProbeRunner::new(ProofRequest {
            version: 1,
            run: format!("w9_r6_ok_{step_name}"),
            phase: "story".into(),
            steps: vec![ProofStep {
                id: step_name.into(),
                action: step_name.into(),
                after: None,
            }],
        });
        // Simulate end-of-Prepare state (`step_fields` cleared, `sword_setup_ready == true`)
        // entering Observe directly.
        runner.stage = StepStage::Observe;
        runner.sword_setup_ready = true;
        runner.step_fields.clear();
        world.insert_resource(runner);
        super::step_probe_world(&mut world);
        let r = world.resource::<ProbeRunner>();
        assert_eq!(r.stage, StepStage::AwaitScreenshot);
        assert_eq!(
            r.step_fields.get("sword_setup_ready"),
            Some(&json!(true)),
            "{step_name}: successful setup must emit sword_setup_ready=true after Observe"
        );
        assert_eq!(
            r.step_fields.get("sword"),
            Some(&json!(true)),
            "{step_name}: healthy Blade1H must emit sword=true"
        );
    }
}

#[cfg(test)]
#[test]
fn w10_bow_setup_selects_carried_ammo_without_world_equip() {
    use crate::test_fixtures::{base, item};
    use fnv_sim::forms::{ActorBase, BaseData, FormStore, ItemKind};
    use fnv_sim::refs::RefTable;

    let bow = FormId(0x0010_B001);
    let ammo = FormId(0x0010_A001);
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
    let mut bow_form = base(bow.0, Some("SynthBow"), item(ItemKind::Weapon));
    bow_form.sig = *b"WEAP";
    forms.bases.insert(bow, bow_form);
    forms.sigs.insert(bow, *b"WEAP");
    let mut ammo_form = base(ammo.0, Some("SynthArrow"), item(ItemKind::Ammo));
    ammo_form.sig = *b"AMMO";
    forms.bases.insert(ammo, ammo_form);
    forms.sigs.insert(ammo, *b"AMMO");
    let forms: &'static FormStore = Box::leak(Box::new(forms));
    let refs: &'static RefTable = Box::leak(Box::new(RefTable::default()));

    let mut world = World::new();
    world.insert_resource(nvf_play::sim::SimState {
        forms,
        refs,
        world: fnv_sim::World::new(forms, refs, fnv_sim::SimConfig::default()),
    });
    world.insert_resource(super::minimal_tes4_script_state());

    super::interactions::live(&mut world, |g| {
        let player = FormId::PLAYER_REF;
        g.world.add_item(player, bow, 1).expect("add synth bow");

        // Negative control: 0 arrows fails closed (`Err`, `combat.ammo == None`).
        let mut combat = crate::oblivion_combat::OblivionCombatState::default();
        let neg = equip_and_verify_bow_with_ammo(&mut g.world, &mut combat, |k| k == bow);
        assert!(neg.is_err(), "0 carried arrows must fail closed");
        assert!(combat.ammo.is_none());

        // Positive control: adding carried AMMO succeeds without calling `World::equip(ammo)`
        // (which always returns `Err(NotEquippable)` for `ItemKind::Ammo`), and binds
        // `OblivionCombatState::ammo` to `ammo`.
        g.world
            .add_item(player, ammo, 10)
            .expect("add carried arrows");
        assert!(
            g.world.equip(player, ammo).is_err(),
            "sanity: World::equip rejects ItemKind::Ammo"
        );
        let ok = equip_and_verify_bow_with_ammo(&mut g.world, &mut combat, |k| k == bow);
        assert_eq!(ok, Ok((bow, ammo)));
        assert_eq!(combat.ammo.as_ref().map(|a| a.form_id), Some(ammo));
        assert_eq!(combat.ammo.as_ref().map(|a| a.count), Some(10));
    })
    .expect("live TES4 runtime");
}

#[cfg(test)]
#[test]
fn w10_r2_alteration_rejects_preexisting_unrelated_effect_and_accepts_newly_applied_spell_effect() {
    let target_spell = FormId(0x000A_97A7);
    let unrelated_spell = FormId(0x000A_1111);
    let other_alt_spell = FormId(0x000A_2222);

    let preexisting = vec![
        ActiveEffectSnap {
            id: 1,
            source: unrelated_spell,
            effect_sig: *b"REHE",
            remaining_secs: 30.0,
        },
        ActiveEffectSnap {
            id: 2,
            source: other_alt_spell,
            effect_sig: *b"SHLD",
            remaining_secs: 25.0,
        },
    ];

    // Negative control 1: pre-existing unrelated effect (remaining > 0) + no new effect
    // from target_spell MUST return false.
    assert!(
        !has_newly_applied_or_refreshed_spell_effect(
            target_spell,
            Some(*b"SHLD"),
            &preexisting,
            &preexisting,
        ),
        "pre-existing unrelated effect must never satisfy altered=true"
    );

    // Negative control 2: pre-existing Alteration effect from a different spell (even with
    // matching SHLD sig) or an unrefreshed same-spell effect ticking down MUST return false.
    let same_spell_before = vec![ActiveEffectSnap {
        id: 7,
        source: target_spell,
        effect_sig: *b"SHLD",
        remaining_secs: 20.0,
    }];
    let same_spell_ticked_down = vec![ActiveEffectSnap {
        id: 7,
        source: target_spell,
        effect_sig: *b"SHLD",
        remaining_secs: 19.5,
    }];
    assert!(
        !has_newly_applied_or_refreshed_spell_effect(
            target_spell,
            Some(*b"SHLD"),
            &same_spell_before,
            &same_spell_ticked_down,
        ),
        "unrefreshed pre-existing effect ticking down must not satisfy altered=true"
    );

    // Positive control A: newly applied active effect matching target_spell + SHLD -> true.
    let mut after_new = preexisting.clone();
    after_new.push(ActiveEffectSnap {
        id: 3,
        source: target_spell,
        effect_sig: *b"SHLD",
        remaining_secs: 30.0,
    });
    assert!(
        has_newly_applied_or_refreshed_spell_effect(
            target_spell,
            Some(*b"SHLD"),
            &preexisting,
            &after_new,
        ),
        "newly applied effect from cast Alteration spell must return true"
    );

    // Positive control B: refreshing remaining_secs on existing target_spell effect -> true.
    let same_spell_refreshed = vec![ActiveEffectSnap {
        id: 7,
        source: target_spell,
        effect_sig: *b"SHLD",
        remaining_secs: 30.0,
    }];
    assert!(
        has_newly_applied_or_refreshed_spell_effect(
            target_spell,
            Some(*b"SHLD"),
            &same_spell_before,
            &same_spell_refreshed,
        ),
        "refreshed duration on cast Alteration spell effect must return true"
    );
}
