//! Extracted Native Oblivion incoming NPC/creature melee & bow attack hooks.
//!
//! Moved out of `nvf-play/src/combat.rs` into `nvf-oblivion` so FNV combat stays lean.

use bevy::prelude::*;
use fnv_game::combat::HitInfo;
use fnv_sim::FormId;
use nvf_play::activate::HudMessage;
use nvf_play::combat::{
    apply_hit, melee, ActorHit, ActorStrike, Combat, CombatStats, CombatSteps, ForcedHitReaction,
    HitFeedback,
};
use nvf_play::script::ScriptState;
use nvf_play::sim::SimState;
use nvf_play::PlayWorld;

pub(crate) fn install(app: &mut App) {
    app.init_resource::<crate::oblivion_actor_fire::OblivionActorFireStats>()
        .add_systems(
            Update,
            (
                oblivion_actor_attacks,
                crate::oblivion_actor_fire::oblivion_actor_fire,
            )
                .after(melee)
                .in_set(CombatSteps)
                .run_if(nvf_assets::data::oblivion_game)
                .run_if(nvf_play::coop_hold::world_steps)
                .run_if(nvf_play::seamless::world_runs)
                .run_if(resource_exists::<Combat>),
        );
}

/// Routes NPC/creature strikes against `PLAYER_REF` through [`OblivionCombatState::resolve_incoming_hit`]
/// (Resist Normal Weapons, `Reflect Damage` BEFORE Armor, active Shield/Weapon/H2H block,
/// 0..=85% Armor Rating cap, 6-slot wear, shield sparks, clang/armor SFX, attacker recoil/disarm),
/// and routes NPC/summon vs NPC strikes cleanly with difficulty exemption (`GAP-03`).
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub(crate) fn oblivion_actor_attacks(
    mut blows: MessageReader<ActorStrike>,
    mut obl_combat: Option<ResMut<crate::oblivion_combat::OblivionCombatState>>,
    play_world: Option<Res<PlayWorld>>,
    mut sim: ResMut<SimState>,
    mut script: Option<ResMut<ScriptState>>,
    (mut stats, mut feedback, mut hud): (ResMut<CombatStats>, ResMut<HitFeedback>, Option<ResMut<HudMessage>>),
    (mut messages, mut forced, mut sfx, mut sparks): (
        MessageWriter<ActorHit>,
        MessageWriter<ForcedHitReaction>,
        MessageWriter<crate::oblivion_combat::OblivionCombatSfxRequest>,
        MessageWriter<crate::oblivion_combat::OblivionShieldSparkRequest>,
    ),
) {
    use fnv_combat::oblivion::{OblivionWeaponKind, OblivionWeaponMaterial};
    use fnv_game::oblivion_rpg::OblivionSkill;

    for b in blows.read() {
        stats.actor_strikes += 1;
        let raw_damage = b.creature_damage.unwrap_or(10.0).max(1.0);
        let incoming_power = b.anim.is_some();
        let attacker_kind = if b.creature_damage.is_some() {
            OblivionWeaponKind::HandToHand
        } else {
            b.weapon
                .and_then(|wid| {
                    play_world
                        .as_deref()
                        .and_then(|pw| crate::oblivion_combat::decode_tes4_weapon(pw.lo, wid))
                        .map(|(k, ..)| k)
                })
                .unwrap_or_else(|| OblivionWeaponKind::from_tes4_type_or_unarmed(None))
        };
        let attacker_skill: u8 = attacker_kind
            .governing_skill_av()
            .and_then(|av| {
                let base = sim.base_of(b.attacker.0)?;
                let rt = script.as_deref().and_then(|s| s.rt.as_ref())?;
                let def = rt.game.data.actors.get(&base)?;
                // Prefer CREA decoded combat_skill; for NPC_ scale from resolved actor level
                // until TES4 NPC_ skill arrays are decoded in GameData (`P1-11`).
                let _ = av;
                if &def.sig == b"CREA" {
                    if let Some(cs) = def.combat_skill {
                        return Some(cs.min(100));
                    }
                }
                let lvl = if def.pc_level_mult {
                    let plvl = rt.game.player.oblivion.as_ref().map_or(1u32, |o| o.level).max(1);
                    let scaled = (f64::from(plvl) * (def.level_raw as f64 / 1000.0)).round() as i64;
                    let lo = def.calc_min.max(1);
                    let hi = if def.calc_max > 0 { def.calc_max.max(lo) } else { scaled.max(lo) };
                    scaled.clamp(lo, hi) as u32
                } else {
                    def.level_raw.max(1) as u32
                };
                Some((15u32 + lvl.saturating_mul(3)).min(100) as u8)
            })
            .unwrap_or(35);
        // Creature attacks always bypass Resist Normal Weapons (`01-combat-formulas.md §9`).
        let material = if b.creature_damage.is_some() {
            OblivionWeaponMaterial::Magic
        } else {
            OblivionWeaponMaterial::Normal
        };

        if b.target == FormId::PLAYER_REF {
            let Some(obl) = obl_combat.as_deref_mut() else { continue };
            let recoil_roll = ((b.point[0].abs() * 0.017 + b.point[1].abs() * 0.031) % 1.0).abs();
            let perk_roll = ((b.point[2].abs() * 0.023 + raw_damage * 0.07) % 1.0).abs();
            let slider = crate::oblivion_magic::live_difficulty_slider();
            let diff_in = fnv_combat::oblivion::difficulty_damage_mult_with_gmst(
                slider,
                fnv_combat::oblivion::DamageSourceKind::PlayerDirect,
                true,
                obl.difficulty_damage_mult,
            );
            let res = obl.resolve_incoming_hit(
                raw_damage * diff_in,
                attacker_skill,
                incoming_power,
                material,
                attacker_kind,
                recoil_roll,
                perk_roll,
            );
            // Persist degraded shield & armor condition fractions back to authoritative inventory.
            if let Ok(inv) = sim.world.inventory_mut(FormId::PLAYER_REF) {
                if let Some(sh) = obl.shield.as_ref() {
                    let ratio = sh.condition.clamp(0.0, 1.25);
                    let ex = inv
                        .groups()
                        .find(|&(id, e, n)| id == sh.form_id && e.equipped && n > 0)
                        .map(|(_, e, _)| e);
                    if let Some(ex) = ex {
                        let _ = inv.set_condition_one(sh.form_id, ex, ratio);
                    }
                }
                for (piece, &armor_id) in obl.armor.iter().zip(obl.armor_form_ids.iter()) {
                    let ratio = piece.condition.clamp(0.0, 1.25);
                    let ex = inv
                        .groups()
                        .find(|&(id, e, n)| id == armor_id && e.equipped && n > 0)
                        .map(|(_, e, _)| e);
                    if let Some(ex) = ex {
                        let _ = inv.set_condition_one(armor_id, ex, ratio);
                    }
                }
            }
            if res.defender_staggers {
                obl.blocking = false;
                forced.write(ForcedHitReaction {
                    form_id: FormId::PLAYER_REF.0,
                    location: 0,
                    by: "stagger",
                });
            }
            for path in &res.sfx_paths {
                sfx.write(crate::oblivion_combat::OblivionCombatSfxRequest {
                    path,
                    at: Some(b.point),
                    tag: if res.blocked { "block_clang" } else { "armor_hit" },
                });
            }
            if res.shield_spark {
                sparks.write(crate::oblivion_combat::OblivionShieldSparkRequest {
                    at: b.point,
                    heavy: obl.shield.as_ref().is_some_and(|s| s.heavy),
                    bash: false,
                });
            }
            if res.attacker_recoils || res.attacker_knocked_down {
                forced.write(ForcedHitReaction {
                    form_id: b.attacker.0,
                    location: 0,
                    by: if res.attacker_knocked_down { "knockdown" } else { "recoil" },
                });
            }
            // GAP-05: Apply reflected melee damage back onto the attacker!
            if res.reflected_damage > 0.0 && b.attacker != FormId::PLAYER_REF {
                let refl_info = HitInfo {
                    attacker: Some(FormId::PLAYER_REF),
                    hit_pos: Some(b.point),
                    ..HitInfo::default()
                };
                let _ = apply_hit(
                    script.as_deref_mut(),
                    &mut sim,
                    b.attacker,
                    res.reflected_damage,
                    refl_info,
                    &mut stats,
                    &mut feedback,
                    hud.as_deref_mut(),
                    &mut messages,
                    &[],
                    false,
                    None,
                );
            }
            if res.final_damage > 0.0 {
                let info = HitInfo {
                    attacker: Some(b.attacker),
                    weapon: b.weapon,
                    blocking: res.blocked,
                    hit_pos: Some(b.point),
                    ..HitInfo::default()
                };
                let _ = apply_hit(
                    script.as_deref_mut(),
                    &mut sim,
                    FormId::PLAYER_REF,
                    res.final_damage,
                    info,
                    &mut stats,
                    &mut feedback,
                    hud.as_deref_mut(),
                    &mut messages,
                    &[],
                    false,
                    None,
                );
            }
            // Sync player HP/Fatigue + award Block/Armor XP (unless negated by 100% Reflect Damage).
            if let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) {
                let auth_hp = fnv_game::functions::actor_health(&mut rt.game, FormId::PLAYER_REF);
                if let Some(ch) = rt.game.player.oblivion.as_mut() {
                    ch.health = auth_hp
                        .map(|h| (h as f32).clamp(0.0, ch.max_health))
                        .unwrap_or_else(|_| (ch.health - res.final_damage).max(0.0));
                    ch.fatigue = obl.fatigue;
                    if res.blocked {
                        let _ = ch.add_skill_xp(OblivionSkill::Block, 0.5);
                    } else if obl.reflect_damage_pct < 100.0 && !obl.armor.is_empty() {
                        let heavy = obl.armor.iter().any(|p| p.heavy && p.condition > 0.0);
                        let armor_skill = if heavy { OblivionSkill::HeavyArmor } else { OblivionSkill::LightArmor };
                        let _ = ch.add_skill_xp(armor_skill, 1.0);
                    }
                }
            }
        } else {
            // Summon-vs-NPC or NPC-vs-NPC blow (`GAP-03`: exempt from player Difficulty Slider).
            let info = HitInfo {
                attacker: Some(b.attacker),
                weapon: b.weapon,
                hit_pos: Some(b.point),
                ..HitInfo::default()
            };
            let _ = apply_hit(
                script.as_deref_mut(),
                &mut sim,
                b.target,
                raw_damage,
                info,
                &mut stats,
                &mut feedback,
                hud.as_deref_mut(),
                &mut messages,
                &[],
                false,
                None,
            );
        }
    }
}
