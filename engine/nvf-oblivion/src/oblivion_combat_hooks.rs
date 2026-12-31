//! Extracted Native Oblivion incoming NPC/creature melee & bow attack hooks.
//!
//! Moved out of `nvf-play/src/combat.rs` into `nvf-oblivion` so FNV combat stays lean.

use bevy::prelude::*;
use fnv_combat::oblivion::OblivionWeaponKind;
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

// [design] The damage payload is shared by humanoids and creatures. Only
// a winning WEAP supplies a weapon type and base damage. An unresolved reference has none.
fn classify_attacker_weapon(
    weapon: Option<FormId>,
    lo: Option<&fnv_esm::LoadOrder<'_>>,
) -> (OblivionWeaponKind, Option<f32>) {
    weapon
        .and_then(|id| crate::oblivion_combat::decode_tes4_weapon(lo?, id))
        .map_or((OblivionWeaponKind::HandToHand, None), |(kind, _, _, base_dmg, ..)| {
            (kind, Some(base_dmg))
        })
}

#[cfg(test)]
fn classify_attacker_weapon_kind(weapon: Option<FormId>, lo: Option<&fnv_esm::LoadOrder<'_>>) -> OblivionWeaponKind {
    classify_attacker_weapon(weapon, lo).0
}

/// Resolves TES4 humanoid raw melee damage from decoded weapon base damage (or unarmed
/// base) and resolved attacker combat skill instead of collapsing to a constant `10.0` (`B140`).
/// Creatures continue to pass their authored `creature_damage` directly.
pub fn resolve_tes4_raw_strike_damage(
    creature_damage: Option<f32>,
    weapon_base_damage: Option<f32>,
    attacker_skill: u8,
) -> f32 {
    if let Some(d) = creature_damage {
        return d.max(1.0);
    }
    // [design] Interpolate from half to full damage over 0..100 skill.
    let skill_scale = 0.5 + (f32::from(attacker_skill.min(100)) / 100.0) * 0.5;
    // [design] Use base damage 6 for unarmed humanoids.
    let base = weapon_base_damage.unwrap_or(6.0).max(1.0);
    (base * skill_scale).max(1.0)
}

// [observed: 2006 GOG GOTY v1.2.0416 combat/block oracle T270]
// [design] Explicit weapon strikes carry armed recoil even if the actor
// unequips before dispatch. Otherwise AI resolves creature vs humanoid.
fn block_recoil_reaction(
    attacker_knocked_down: bool,
    weapon: Option<FormId>,
    attacker_kind: OblivionWeaponKind,
) -> &'static str {
    if attacker_knocked_down {
        "knockdown"
    } else if weapon.is_some() || !matches!(attacker_kind, OblivionWeaponKind::HandToHand) {
        "recoil_armed"
    } else {
        "recoil"
    }
}

#[cfg(test)]
mod b140_damage_tests {
    use super::*;

    #[test]
    fn b140_humanoid_raw_strike_damage_uses_weapon_and_skill_not_constant_ten() {
        let low = resolve_tes4_raw_strike_damage(None, Some(3.0), 50);
        let high = resolve_tes4_raw_strike_damage(None, Some(47.0), 50);
        assert_ne!(low, high, "distinct humanoid weapon damages must not collapse to 10.0");
        assert!(low < 10.0 && high > 20.0, "got low={low} high={high}");

        // Creatures pass their authored creature_damage straight through.
        assert_eq!(resolve_tes4_raw_strike_damage(Some(3.0), None, 20), 3.0);
        assert_eq!(resolve_tes4_raw_strike_damage(Some(47.0), None, 20), 47.0);
    }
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
    (mut stats, mut feedback, mut hud, mut combat): (
        ResMut<CombatStats>,
        ResMut<HitFeedback>,
        Option<ResMut<HudMessage>>,
        Option<ResMut<Combat>>,
    ),
    (mut messages, mut forced, mut sfx, mut sparks): (
        MessageWriter<ActorHit>,
        MessageWriter<ForcedHitReaction>,
        MessageWriter<crate::oblivion_combat::OblivionCombatSfxRequest>,
        MessageWriter<crate::oblivion_combat::OblivionShieldSparkRequest>,
    ),
) {
    use fnv_combat::oblivion::OblivionWeaponMaterial;
    use fnv_game::oblivion_rpg::OblivionSkill;

    for b in blows.read() {
        stats.actor_strikes += 1;
        let incoming_power = b.anim.is_some();
        let (attacker_kind, weapon_base_damage) =
            classify_attacker_weapon(b.weapon, play_world.as_deref().map(|pw| pw.lo));
        if crate::oblivion_telemetry::is_enabled() {
            let attacker_edid = play_world
                .as_deref()
                .and_then(|pw| {
                    let base = sim.base_of(b.attacker.0)?;
                    Some(crate::oblivion_telemetry::actor_edid_from_load_order(pw.lo, base.0))
                })
                .unwrap_or_default();
            let unarmed = b.weapon.is_none()
                && matches!(attacker_kind, OblivionWeaponKind::HandToHand);
            crate::oblivion_telemetry::emit_ai_combat_strike(&attacker_edid, unarmed);
        }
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
        let raw_damage = resolve_tes4_raw_strike_damage(
            b.creature_damage,
            weapon_base_damage,
            attacker_skill,
        );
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
            // [design] The player's block is local. Armor impact stays at
            // the contact point even when one strike produces both sounds.
            if let Some(path) = res.block_sfx {
                sfx.write(crate::oblivion_combat::OblivionCombatSfxRequest {
                    path,
                    at: None,
                    tag: "block_clang",
                });
            }
            if let Some(path) = res.armor_sfx {
                sfx.write(crate::oblivion_combat::OblivionCombatSfxRequest {
                    path,
                    at: Some(b.point),
                    tag: "armor_hit",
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
                    by: block_recoil_reaction(res.attacker_knocked_down, b.weapon, attacker_kind),
                });
                if let Some(c) = combat.as_deref_mut() {
                    c.blocked_blows.push(nvf_play::combat::BlockedBlow {
                        attacker: b.attacker,
                        blocker: FormId::PLAYER_REF,
                        damage: raw_damage,
                        dealt: res.final_damage,
                    });
                }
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

#[cfg(test)]
mod incoming_block_tests {
    use super::*;
    use crate::ai::{OblivionAiSystemState, OblivionNpcAiState};
    use crate::oblivion_combat::{
        EquippedOblivionShield, EquippedOblivionWeapon, OblivionCombatSfxRequest, OblivionCombatState,
        OblivionIncomingHitResult, OblivionShieldSparkRequest,
    };
    use fnv_combat::oblivion::{
        armor_hit_sfx, block_clang_sfx, ArmorPiece, BlockKind, OblivionWeaponKind as Kind,
        OblivionWeaponMaterial as Material,
    };
    use fnv_esm::{LoadOrder, Plugin, Schema};

    const ATTACKER: FormId = FormId(0x7421);
    const WEAPON: FormId = FormId(0x7422);
    const POINT: [f32; 3] = [1., 2., 3.];

    fn field(tag: &[u8; 4], bytes: &[u8]) -> Vec<u8> {
        [tag.as_slice(), &(bytes.len() as u16).to_le_bytes(), bytes].concat()
    }

    fn weapon_plugin(name: &str, kind: u32, patch: bool, deleted: bool) -> Plugin {
        let record = |sig: &[u8; 4], id: u32, flags: u32, body: &[u8]| {
            [
                sig.as_slice(),
                &(body.len() as u32).to_le_bytes(),
                &flags.to_le_bytes(),
                &id.to_le_bytes(),
                &[0; 4],
                body,
            ]
            .concat()
        };
        let mut header = field(
            b"HEDR",
            &[1f32.to_le_bytes(), 1u32.to_le_bytes(), 0x800u32.to_le_bytes()].concat(),
        );
        if patch {
            header.extend(field(b"MAST", b"Forge.esm\0"));
            header.extend(field(b"DATA", &[0; 8]));
        }
        let mut bytes = record(b"TES4", 0, u32::from(!patch), &header);
        let mut data = [0; 30];
        data[..4].copy_from_slice(&kind.to_le_bytes());
        let mut body = field(b"FULL", format!("{name}\0").as_bytes());
        body.extend(field(b"DATA", &data));
        let flags = if deleted {
            fnv_esm::raw::record_flags::DELETED
        } else {
            0
        };
        let weapon = record(b"WEAP", WEAPON.0, flags, &body);
        bytes.extend(b"GRUP");
        bytes.extend((20 + weapon.len() as u32).to_le_bytes());
        bytes.extend(b"WEAP");
        bytes.extend([0; 8]);
        bytes.extend(weapon);
        Plugin::parse(&bytes, if patch { "Rework.esp" } else { "Forge.esm" }.into()).unwrap()
    }

    fn defender(block: BlockKind) -> OblivionCombatState {
        let mut state = OblivionCombatState {
            blocking: true,
            ..Default::default()
        };
        state.skills.block = 5;
        if block != BlockKind::HandToHand {
            state.weapon = Some(EquippedOblivionWeapon {
                form_id: FormId(0x7441),
                kind: Kind::Blade1H,
                material: Material::Normal,
                base_damage: 8.,
                weapon_weight: 2.,
                condition: 1.,
                max_health: 100,
                enchanted: false,
                unbreakable: false,
                poison: None,
            });
        }
        if block == BlockKind::Shield {
            state.shield = Some(EquippedOblivionShield {
                form_id: FormId(0x7442),
                heavy: true,
                base_ar: 2.,
                condition: 1.,
                max_health: 100,
                unbreakable: false,
                enchanted: false,
            });
        }
        state
    }

    fn hit(state: &mut OblivionCombatState, kind: Kind) -> OblivionIncomingHitResult {
        state.resolve_incoming_hit(32., 30, false, Material::Normal, kind, 0.99, 0.8)
    }

    #[test]
    fn fists_cannot_stop_an_armed_blow() {
        let mut state = defender(BlockKind::HandToHand);
        let before = state.fatigue;
        let result = hit(&mut state, Kind::Blade1H);
        assert!(!result.blocked, "{result:?}");
        assert_eq!(result.final_damage, 32.);
        assert_eq!(state.fatigue, before);
        assert!(!result.attacker_recoils && !result.shield_spark && result.sfx_paths.is_empty());
    }

    #[test]
    fn eligible_blocks_recoil_even_on_high_roll_and_only_novices_pay_fatigue() {
        for (block, kind) in [
            (BlockKind::HandToHand, Kind::HandToHand),
            (BlockKind::Weapon, Kind::Blade1H),
            (BlockKind::Shield, Kind::Blade1H),
        ] {
            for (skill, cost) in [(5, 19.8), (25, 0.)] {
                let mut state = defender(block);
                state.skills.block = skill;
                let before = state.fatigue;
                let result = hit(&mut state, kind);
                assert!(result.blocked && result.attacker_recoils, "{result:?}");
                assert!(result.final_damage < 32.);
                assert_eq!(result.shield_spark, block == BlockKind::Shield);
                assert_eq!(
                    result.sfx_paths,
                    [block_clang_sfx(block, block == BlockKind::Shield, 0)]
                );
                assert!((before - state.fatigue - cost).abs() < 0.001);
            }
        }
    }

    struct Feedback {
        sounds: Vec<OblivionCombatSfxRequest>,
        forced: Vec<ForcedHitReaction>,
        sparks: usize,
    }

    fn strike(plugins: Vec<Plugin>, weapon: Option<FormId>, state: OblivionCombatState) -> Feedback {
        let plugins = Box::leak(plugins.into_boxed_slice());
        let lo = Box::leak(Box::new(LoadOrder::new(plugins).unwrap()));
        let schema = Box::leak(Box::new(
            Schema::load_dir(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/oblivion")).unwrap(),
        ));
        let index = Box::leak(Box::new(fnv_world::WorldIndex::build(lo, schema)));
        let mut app = App::new();
        app.insert_resource(SimState::new_with_mod_roots(lo, schema, index, &[]))
            .insert_resource(PlayWorld(nvf_play::PlayData {
                lo,
                schema,
                index,
                world: 0,
                interior: None,
                eye: [0.; 3],
                heading_deg: 0.,
                pitch_deg: 0.,
                auto_walk: 0.,
                start_at_cell_spot: false,
                packages: false,
            }))
            .insert_resource(state)
            .init_resource::<CombatStats>()
            .init_resource::<HitFeedback>()
            .add_message::<ActorStrike>()
            .add_message::<ActorHit>()
            .add_message::<ForcedHitReaction>()
            .add_message::<OblivionCombatSfxRequest>()
            .add_message::<OblivionShieldSparkRequest>()
            .add_systems(Update, oblivion_actor_attacks);
        app.world_mut().write_message(ActorStrike {
            attacker: ATTACKER,
            target: FormId::PLAYER_REF,
            weapon,
            creature_damage: Some(32.),
            point: POINT,
            dir: [1., 0., 0.],
            anim: None,
        });
        app.update();
        let world = app.world_mut();
        assert_eq!(world.resource::<CombatStats>().actor_strikes, 1);
        Feedback {
            sounds: world
                .resource_mut::<Messages<OblivionCombatSfxRequest>>()
                .drain()
                .collect(),
            forced: world.resource_mut::<Messages<ForcedHitReaction>>().drain().collect(),
            sparks: world.resource::<Messages<OblivionShieldSparkRequest>>().len(),
        }
    }

    #[test]
    fn weapon_record_wins_over_damage_payload() {
        let result = strike(
            vec![weapon_plugin("Rive", 0, false, false)],
            Some(WEAPON),
            defender(BlockKind::HandToHand),
        );
        assert!(result.sounds.is_empty(), "{:?}", result.sounds);
        assert!(result.forced.is_empty());
        assert_eq!(result.sparks, 0);
    }

    #[test]
    fn winning_non_melee_type_bypasses_melee_reflection() {
        let mut state = defender(BlockKind::Shield);
        state.reflect_damage_pct = 100.;
        let base = weapon_plugin("Copper", 2, false, false);
        let patch = weapon_plugin("Cuivre", 5, true, false);
        let response = strike(vec![base, patch], Some(WEAPON), state);
        assert_eq!(
            response.sparks, 1,
            "winning bow must not be treated as a reflected punch"
        );
    }

    #[test]
    fn only_the_player_clang_is_non_spatial() {
        for block in [BlockKind::Shield, BlockKind::Weapon] {
            let mut state = defender(block);
            state.armor.push(ArmorPiece {
                base_ar: 7.,
                heavy: false,
                condition: 1.,
                max_health: 80,
                unbreakable: false,
            });
            let feedback = strike(vec![weapon_plugin("Silex", 0, false, false)], Some(WEAPON), state);
            assert_eq!(feedback.sparks, usize::from(block == BlockKind::Shield));
            assert_eq!(
                feedback.sounds,
                [
                    OblivionCombatSfxRequest {
                        path: block_clang_sfx(block, block == BlockKind::Shield, 0),
                        at: None,
                        tag: "block_clang"
                    },
                    OblivionCombatSfxRequest {
                        path: armor_hit_sfx(false, 0),
                        at: Some(POINT),
                        tag: "armor_hit"
                    },
                ]
            );
        }
    }

    #[test]
    fn reaction_messages_drive_the_ai_timer() {
        for (weapon, is_creature, by, seconds) in [
            (None, false, "recoil", 0.85),
            (None, true, "recoil", 1.53),
            (Some(WEAPON), false, "recoil_armed", 1.53),
        ] {
            let result = strike(
                vec![weapon_plugin("Mica", 0, false, false)],
                weapon,
                defender(BlockKind::Shield),
            );
            assert_eq!(result.forced.len(), 1);
            let event = result.forced[0];
            assert_eq!(event.form_id, ATTACKER.0);
            let mut ai = OblivionAiSystemState::default();
            ai.npcs.insert(
                ATTACKER,
                OblivionNpcAiState {
                    form_id: ATTACKER,
                    is_creature,
                    ..Default::default()
                },
            );
            assert!(ai.apply_npc_recoil(FormId(event.form_id), event.by));
            let npc = &ai.npcs[&ATTACKER];
            assert!(
                (npc.recoil_timer - seconds).abs() < 0.001,
                "{} produced {}s, expected {seconds}s",
                event.by,
                npc.recoil_timer
            );
            assert_eq!(event.by, by);
            assert!(npc.combat_attack_cooldown >= seconds);
        }
    }

    #[test]
    fn winning_weapon_kind_uses_type_and_handles_absent_or_deleted_records() {
        for (patch, expected) in [
            (None, Kind::Blunt1H),
            (Some(weapon_plugin("Cristal", 2, true, false)), Kind::Blunt1H),
            (Some(weapon_plugin("Cristal", 0, true, false)), Kind::Blade1H),
            (Some(weapon_plugin("Cristal", 0, true, true)), Kind::HandToHand),
        ] {
            let mut plugins = vec![weapon_plugin("Quartz", 2, false, false)];
            plugins.extend(patch);
            let lo = LoadOrder::new(&plugins).unwrap();
            assert_eq!(classify_attacker_weapon_kind(Some(WEAPON), Some(&lo)), expected);
            assert_eq!(classify_attacker_weapon_kind(None, Some(&lo)), Kind::HandToHand);
            assert_eq!(classify_attacker_weapon_kind(Some(FormId(0x7540)), Some(&lo)), Kind::HandToHand);
        }
        assert_eq!(classify_attacker_weapon_kind(Some(WEAPON), None), Kind::HandToHand);
    }

    #[test]
    fn knockdown_takes_priority_and_either_weapon_signal_is_sufficient() {
        assert_eq!(block_recoil_reaction(true, Some(WEAPON), Kind::Blade1H), "knockdown");
        assert_eq!(block_recoil_reaction(true, None, Kind::HandToHand), "knockdown");
        assert_eq!(block_recoil_reaction(false, None, Kind::Blunt1H), "recoil_armed");
        assert_eq!(block_recoil_reaction(false, Some(WEAPON), Kind::HandToHand), "recoil_armed");
    }

    #[test]
    fn ineligible_guard_preserves_the_normal_armor_hit() {
        let mut guard = defender(BlockKind::HandToHand);
        guard.armor.push(ArmorPiece {
            base_ar: 16.0,
            heavy: true,
            condition: 1.0,
            max_health: 50,
            unbreakable: false,
        });
        let mut unguarded = guard.clone();
        unguarded.blocking = false;
        let actual = hit(&mut guard, Kind::Blade1H);
        let expected = hit(&mut unguarded, Kind::Blade1H);
        assert_eq!(actual, expected);
        assert_eq!(actual.block_sfx, None);
        assert_eq!(actual.armor_sfx, Some(armor_hit_sfx(true, 0)));
        assert_eq!(guard.armor, unguarded.armor);
    }

    #[test]
    fn ranged_hits_keep_the_existing_block_calculation() {
        let mut state = defender(BlockKind::HandToHand);
        let before = state.fatigue;
        let result = hit(&mut state, Kind::Bow);
        let ranged = fnv_combat::oblivion::resolve_block(&fnv_combat::oblivion::BlockInput {
            incoming_damage: 32.0,
            block_kind: BlockKind::HandToHand,
            block_skill: state.skills.block,
            attacker_skill: 30,
            incoming_power: false,
            perk_roll: 0.8,
            recoil_roll: 0.99,
        });
        assert_eq!(result.final_damage, ranged.remaining_damage);
        assert_eq!(result.attacker_recoils, ranged.attacker_recoils);
        assert_eq!(state.fatigue, before - ranged.defender_fatigue_cost);
    }
}
