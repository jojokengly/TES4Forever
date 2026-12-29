//! Native Oblivion (TES4) NPC ranged attack (`ActorFire`) consumer and arrow impact routing.
//!
//! Strictly gated on [`nvf_assets::data::oblivion_game`]. Preserves FNV's early return in
//! `combat::actor_attacks` without touching Fallout: New Vegas gunfire.
//!
//! Responsibilities (`T141` / `P0-C1`):
//! - Consumes `MessageReader<ActorFire>` and drains `Combat::take_script_shots()` once.
//! - Resolves the shooter's equipped bow and carried arrow stack from the shooter's own inventory
//!   (never attributing NPC ammo consumption, damage, or Marksman XP to `PLAYER_REF`).
//! - Branches on TES4 weapon kind (admitting real bow releases; rejecting melee/non-ranged weapons).
//! - Carries `shooter`, `harmless`, `sure`, and `attacker_skill` through `OblivionArrowFlight`
//!   into `step_oblivion_arrows`.
//! - Routes NPC-to-Player arrow hits through [`OblivionCombatState::resolve_incoming_hit`]
//!   (incoming difficulty multiplier, Resist Normal Weapons, active Shield/Weapon/H2H block,
//!   0..=85% Armor Rating cap, shield wear, shield sparks, clang/armor SFX, stagger/recoil).
//! - Routes NPC-to-NPC arrow hits separately with difficulty-exempt `DamageSourceKind::NpcVsNpc`.

use bevy::prelude::*;
use fnv_combat::damage::AttackKind;
use fnv_combat::data::WeaponStats;
use fnv_combat::oblivion::{
    arrow_launch_speed, bow_impact_sfx, bow_release_sfx,
    difficulty_damage_mult_with_gmst, resolve_arrow_hit, ArrowHitInput, DamageSourceKind,
    OblivionWeaponKind, OblivionWeaponMaterial, ARROW_GRAVITY, DEFAULT_ARROW_NIF,
};
use fnv_phys::Owner;
use fnv_sim::forms::{BaseData, ItemKind};
use fnv_sim::FormId;

use nvf_play::activate::HudMessage;
use nvf_play::combat::{
    apply_hit, ActorFire, ActorHit, Combat, CombatStats, ForcedHitReaction, HitFeedback,
};
use crate::oblivion_combat::{
    decode_tes4_ammo, decode_tes4_weapon, OblivionActiveArrows, OblivionArrowFlight,
    OblivionArrowImpact, OblivionArrowSpawnRequest, OblivionCombatSfxRequest,
    OblivionCombatState, OblivionShieldSparkRequest,
};
use nvf_play::phys::PhysState;
use nvf_play::script::ScriptState;
use nvf_play::sim::SimState;
use nvf_play::PlayWorld;

/// Default effective range (game units) for TES4 bows in `npc_combat` `[design]`.
pub const TES4_BOW_RANGE: f32 = 2400.0;
/// Default full-draw arrow speed (units/s) used for NPC ballistic lead `[design]`.
pub const TES4_NPC_ARROW_SPEED: f32 = 1650.0;

/// Independent counters for TES4 NPC ranged attack consumption and impact routing.
#[derive(Resource, Debug, Default, Clone, PartialEq, Eq)]
pub struct OblivionActorFireStats {
    pub received: u64,
    pub launched: u64,
    pub scripted: u64,
    pub rejected_non_ranged: u64,
    pub rejected_no_ammo: u64,
    pub npc_hits_player: u64,
    pub npc_hits_npc: u64,
    pub blocked_hits: u64,
    pub harmless_hits: u64,
}

/// Returns `true` when `w` is a TES4 ranged weapon (Bow) that `npc_combat` should fire via
/// `ActorFire` rather than close to melee.
pub fn is_tes4_ranged_weapon(w: &WeaponStats) -> bool {
    AttackKind::of(w) == AttackKind::Gun && w.skill.as_deref() == Some("Marksman")
}

/// Returns `(speed, gravity)` ballistic lead parameters for TES4 NPC bows.
pub fn tes4_bow_ballistics(w: &WeaponStats) -> Option<(f32, f32)> {
    is_tes4_ranged_weapon(w).then_some((TES4_NPC_ARROW_SPEED, ARROW_GRAVITY))
}

/// Resolves an actor's combat skill level from `GameData::actors` (matching `oblivion_actor_attacks`).
fn resolve_npc_marksman_skill(
    shooter: FormId,
    sim: &SimState,
    script: Option<&ScriptState>,
) -> u8 {
    let Some(base) = sim.base_of(shooter.0) else {
        return 35;
    };
    let Some(rt) = script.and_then(|s| s.rt.as_ref()) else {
        return 35;
    };
    let Some(def) = rt.game.data.actors.get(&base) else {
        return 35;
    };
    if &def.sig == b"CREA" {
        if let Some(cs) = def.combat_skill {
            return cs.min(100);
        }
    }
    let lvl = if def.pc_level_mult {
        let plvl = rt
            .game
            .player
            .oblivion
            .as_ref()
            .map_or(1u32, |o| o.level)
            .max(1);
        let scaled = (f64::from(plvl) * (def.level_raw as f64 / 1000.0)).round() as i64;
        let lo = def.calc_min.max(1);
        let hi = if def.calc_max > 0 {
            def.calc_max.max(lo)
        } else {
            scaled.max(lo)
        };
        scaled.clamp(lo, hi) as u32
    } else {
        def.level_raw.max(1) as u32
    };
    (15u32 + lvl.saturating_mul(3)).min(100) as u8
}

/// Resolved bow metadata for an incoming TES4 `ActorFire` request.
struct ResolvedBow {
    base_damage: f32,
    condition: f32,
    material: OblivionWeaponMaterial,
}

fn resolve_shooter_bow(
    s: &ActorFire,
    combat: &Combat,
    sim: &SimState,
    play_world: Option<&PlayWorld>,
) -> Option<ResolvedBow> {
    let inv = sim.world.peek(s.shooter).and_then(|st| st.inventory.as_ref());
    let condition = inv
        .and_then(|i| i.condition_in_use(s.weapon))
        .unwrap_or(1.0)
        .clamp(0.0, 1.25);

    if let Some(pw) = play_world {
        if let Some((kind, _reach, _speed, base_damage, _max_health, material, _enchanted)) =
            decode_tes4_weapon(pw.lo, s.weapon)
        {
            if kind != OblivionWeaponKind::Bow {
                return None;
            }
            return Some(ResolvedBow {
                base_damage: base_damage.max(1.0),
                condition,
                material,
            });
        }
    }

    // Fallback when running with synthetic `WeaponStats` (e.g. headless unit tests).
    let ws = combat.forms.weapons.get(&s.weapon)?;
    if !is_tes4_ranged_weapon(ws) {
        return None;
    }
    Some(ResolvedBow {
        base_damage: (ws.base_damage.max(1)) as f32,
        condition,
        material: OblivionWeaponMaterial::Normal,
    })
}

/// Resolved arrow stack from the shooter's own inventory.
struct ResolvedAmmo {
    ammo_id: FormId,
    nif_path: String,
    base_damage: f32,
    bypasses_normal: bool,
    enchanted: bool,
    from_inventory: bool,
}

/// Use the same winning weapon classification and the shooter's own
/// inventory as the release consumer. No scripted ammo exemption here.
fn armed_archer(sim: &SimState, shooter: FormId, stats: &WeaponStats) -> bool {
    is_tes4_ranged_weapon(stats) && resolve_shooter_ammo(shooter, false, sim, None).is_some()
}

/// Rebuild from actual equipment after package updates. Keep creature
/// recoil policy separate from weapon choice. Test LOS only for nearby
/// archers in the player's space, never for unrelated remote residents.
pub fn sync_archers(
    state: &mut crate::ai::OblivionAiSystemState,
    sim: Option<&SimState>,
    combat: Option<&Combat>,
    mut clear: impl FnMut([f32; 3], [f32; 3]) -> bool,
) {
    state.loaded_bows.clear();
    let (Some(sim), Some(combat)) = (sim, combat) else {
        return;
    };
    let target = state.player_pos;
    for (&id, npc) in &state.npcs {
        if npc.is_dead
            || !crate::ai::same_space_as_player(state, npc.cell_id)
            || Vec3::from(npc.pos).distance_squared(target.into())
                > crate::ai::HOSTILE_PROVOKED_RANGE.powi(2)
        {
            continue;
        }
        let Some(stats) = sim
            .world
            .equipment(id)
            .and_then(|items| items.iter().find_map(|w| combat.forms.weapons.get(w)))
        else {
            continue;
        };
        if armed_archer(sim, id, stats) {
            state.loaded_bows.insert(id, clear(npc.pos, target));
        }
    }
}

fn resolve_shooter_ammo(
    shooter: FormId,
    scripted: bool,
    sim: &SimState,
    play_world: Option<&PlayWorld>,
) -> Option<ResolvedAmmo> {
    let inv = sim.world.peek(shooter).and_then(|st| st.inventory.as_ref());
    if let Some(inv) = inv {
        // Prefer an equipped arrow first, then any carried AMMO stack in the shooter's inventory.
        let mut best: Option<(bool, ResolvedAmmo)> = None;
        for (id, extra, count) in inv.groups() {
            if count <= 0 {
                continue;
            }
            let decoded = play_world
                .and_then(|pw| decode_tes4_ammo(pw.lo, id))
                .or_else(|| {
                    let base = sim.forms.get(id)?;
                    let BaseData::Item(it) = &base.data else {
                        return None;
                    };
                    (it.kind == ItemKind::Ammo).then(|| {
                        (DEFAULT_ARROW_NIF.to_string(), 8.0f32, false, false)
                    })
                });
            if let Some((nif_path, base_damage, bypasses_normal, enchanted)) = decoded {
                let cand = ResolvedAmmo {
                    ammo_id: id,
                    nif_path,
                    base_damage,
                    bypasses_normal,
                    enchanted,
                    from_inventory: true,
                };
                if extra.equipped {
                    return Some(cand);
                }
                if best.is_none() {
                    best = Some((false, cand));
                }
            }
        }
        if let Some((_, cand)) = best {
            return Some(cand);
        }
    }

    // [design] Scripted `FireWeapon` calls may fire without carried inventory ammo
    // (matching FNV `actor_attacks` scripted semantics). Use an explicit zero-FormID
    // scripted-shot sentinel (`FormId(0)`) with `0.0` bonus arrow damage so no
    // game-content FormID or fallback arrow damage is invented, and zero-FormID shots
    // are never looted or lodged into the world. Ordinary NPC releases strictly require
    // carried `AMMO` records from the shooter's inventory.
    if scripted {
        return Some(ResolvedAmmo {
            ammo_id: FormId(0),
            nif_path: DEFAULT_ARROW_NIF.to_string(),
            base_damage: 0.0,
            bypasses_normal: false,
            enchanted: false,
            from_inventory: false,
        });
    }
    None
}

/// TES4-only sibling reader for [`ActorFire`] and queued `Combat::script_shots`.
///
/// Registered alongside `oblivion_actor_attacks`, strictly gated on `oblivion_game()`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn oblivion_actor_fire(
    mut combat: ResMut<Combat>,
    mut sim: ResMut<SimState>,
    script: Option<Res<ScriptState>>,
    play_world: Option<Res<PlayWorld>>,
    mut shots: MessageReader<ActorFire>,
    mut stats: ResMut<CombatStats>,
    mut fire_stats: ResMut<OblivionActorFireStats>,
    mut active_arrows: ResMut<OblivionActiveArrows>,
    mut arrow_spawns: MessageWriter<OblivionArrowSpawnRequest>,
    mut sfx: MessageWriter<OblivionCombatSfxRequest>,
) {
    crate::oblivion_functional_probe::record_tes4_system_tick();
    let script_shots = combat.take_script_shots();
    for (s, scripted) in shots
        .read()
        .copied()
        .map(|s| (s, false))
        .chain(script_shots.into_iter().map(|s| (s, true)))
    {
        fire_stats.received += 1;
        if scripted {
            fire_stats.scripted += 1;
        }

        let Some(bow) = resolve_shooter_bow(&s, &combat, &sim, play_world.as_deref()) else {
            fire_stats.rejected_non_ranged += 1;
            continue;
        };

        let Some(ammo) = resolve_shooter_ammo(s.shooter, scripted, &sim, play_world.as_deref()) else {
            fire_stats.rejected_no_ammo += 1;
            continue;
        };

        // Consume 1 arrow strictly from the shooter's own inventory (never from PLAYER_REF
        // unless PLAYER_REF itself is the scripted shooter).
        if ammo.from_inventory
            && !scripted
            && !s.harmless
            && sim.world.remove_item(s.shooter, ammo.ammo_id, 1).ok() != Some(1)
        {
            fire_stats.rejected_no_ammo += 1;
            continue;
        }

        let origin = s.muzzle.unwrap_or(s.origin);
        let aim_len = (s.aim[0] * s.aim[0] + s.aim[1] * s.aim[1] + s.aim[2] * s.aim[2]).sqrt();
        let dir = if aim_len > 1e-4 && aim_len.is_finite() {
            [s.aim[0] / aim_len, s.aim[1] / aim_len, s.aim[2] / aim_len]
        } else {
            [0.0, 1.0, 0.0]
        };

        // NPC archers release at a full draw (`tension = 1.0`) with Oblivion arrow ballistics.
        let tension = 1.0f32;
        let speed = arrow_launch_speed(TES4_NPC_ARROW_SPEED, tension);
        let vel = [dir[0] * speed, dir[1] * speed, dir[2] * speed];
        let material = if ammo.bypasses_normal {
            OblivionWeaponMaterial::Magic
        } else {
            bow.material
        };
        let attacker_skill = resolve_npc_marksman_skill(s.shooter, &sim, script.as_deref());

        stats.actor_shots += 1;
        fire_stats.launched += 1;

        let req = OblivionArrowSpawnRequest {
            origin,
            velocity: vel,
            nif_path: ammo.nif_path.clone(),
            ammo_id: ammo.ammo_id,
            bow_damage: bow.base_damage,
            arrow_damage: ammo.base_damage,
            tension,
            sneak: false,
            material,
            poison: None,
        };
        active_arrows.arrows.push(OblivionArrowFlight {
            pos: origin,
            vel,
            nif_path: ammo.nif_path,
            ammo_id: ammo.ammo_id,
            bow_damage: bow.base_damage,
            arrow_damage: ammo.base_damage,
            bow_condition: bow.condition,
            bow_form_id: Some(s.weapon),
            tension,
            sneak: false,
            material,
            arrow_enchanted: ammo.enchanted,
            poison: None,
            age_secs: 0.0,
            shooter: s.shooter,
            harmless: s.harmless,
            sure: s.sure,
            attacker_skill,
        });
        arrow_spawns.write(req);
        sfx.write(OblivionCombatSfxRequest {
            path: bow_release_sfx(),
            at: Some(origin),
            tag: "npc_bow_release",
        });
        debug!(
            "oblivion actor fire: shooter={} weapon={} ammo={} speed={:.0} scripted={} harmless={}",
            s.shooter, s.weapon, ammo.ammo_id, speed, scripted, s.harmless
        );
    }
}

/// Raycasts a swept arrow segment while skipping the shooter's own body and respecting `sure`.
pub(crate) fn raycast_arrow_segment(
    phys: &mut PhysState,
    prev_pos: [f32; 3],
    dir: [f32; 3],
    seg_len: f32,
    shooter: FormId,
    sure: Option<FormId>,
    mount: Option<u32>,
) -> Option<fnv_phys::RayHit> {
    let mut start = prev_pos;
    let mut remaining = seg_len;
    for _ in 0..4 {
        if remaining <= 1e-4 {
            return None;
        }
        let hit = phys.ray(start, dir, remaining, crate::riding::attack_filter(mount))?;
        let skip = match hit.owner {
            Owner::Actor { form_id, .. } if form_id == shooter.0 => true,
            Owner::Actor { form_id, .. } if sure.is_some_and(|only| only.0 != form_id) => true,
            _ => false,
        };
        if !skip {
            return Some(hit);
        }
        let step = hit.distance + 1.0;
        if step >= remaining {
            return None;
        }
        start = [
            start[0] + dir[0] * step,
            start[1] + dir[1] * step,
            start[2] + dir[2] * step,
        ];
        remaining -= step;
    }
    None
}

/// Resolves an in-flight NPC arrow impact against `PLAYER_REF` or another NPC.
///
/// Never attributes NPC damage, Marksman XP, or ammo consumption to the player.
#[allow(clippy::too_many_arguments)]
pub(crate) fn resolve_npc_arrow_impact(
    arrow: &OblivionArrowFlight,
    hit_point: [f32; 3],
    hit_actor: Option<u32>,
    obl_combat: &mut OblivionCombatState,
    mut sim: Option<&mut SimState>,
    mut script: Option<&mut ScriptState>,
    lo: Option<&fnv_esm::LoadOrder>,
    actor_effects: Option<&mut crate::oblivion_magic::OblivionMagicActorEffects>,
    stats: Option<&mut CombatStats>,
    feedback: Option<&mut HitFeedback>,
    mut hud: Option<&mut HudMessage>,
    fire_stats: Option<&mut OblivionActorFireStats>,
    actor_hits: &mut MessageWriter<ActorHit>,
    forced: &mut MessageWriter<ForcedHitReaction>,
    impacts: &mut MessageWriter<OblivionArrowImpact>,
    sfx: &mut MessageWriter<OblivionCombatSfxRequest>,
    sparks: &mut MessageWriter<OblivionShieldSparkRequest>,
) -> Option<FormId> {
    let recovery_roll = ((arrow.age_secs * 17.31 + hit_point[0] * 0.013).abs()).fract();
    let perk_roll = ((arrow.age_secs * 31.7 + hit_point[1] * 0.019).abs()).fract();
    let outcome = resolve_arrow_hit(&ArrowHitInput {
        bow_base_damage: arrow.bow_damage,
        arrow_base_damage: arrow.arrow_damage,
        marksman_skill: arrow.attacker_skill,
        sneak_skill: 25,
        luck: 50,
        agility: 40,
        bow_condition: arrow.bow_condition,
        tension: arrow.tension,
        sneak: false,
        is_enchanted: arrow.arrow_enchanted,
        perk_roll,
        recovery_roll,
    });

    let mut final_damage = if arrow.harmless { 0.0 } else { outcome.damage };
    if arrow.harmless && hit_actor.is_some() {
        if let Some(fs) = fire_stats {
            fs.harmless_hits += 1;
        }
    } else if let Some(target_u32) = hit_actor {
        let target_fid = FormId(target_u32);
        let slider = crate::oblivion_magic::live_difficulty_slider();
        if target_fid == FormId::PLAYER_REF {
            let diff_in = difficulty_damage_mult_with_gmst(
                slider,
                DamageSourceKind::PlayerDirect,
                true,
                obl_combat.difficulty_damage_mult,
            );
            let recoil_roll = ((hit_point[0].abs() * 0.017 + hit_point[1].abs() * 0.031) % 1.0).abs();
            let res = obl_combat.resolve_incoming_hit(
                final_damage * diff_in,
                arrow.attacker_skill,
                false,
                arrow.material,
                OblivionWeaponKind::Bow,
                recoil_roll,
                perk_roll,
            );
            final_damage = res.final_damage;

            if let Some(fs) = fire_stats {
                fs.npc_hits_player += 1;
                if res.blocked {
                    fs.blocked_hits += 1;
                }
            }

            if let Some(sim_st) = sim.as_deref_mut() {
                // Persist degraded shield condition fraction back to authoritative inventory.
                if let Ok(inv) = sim_st.world.inventory_mut(FormId::PLAYER_REF) {
                    if let Some(sh) = obl_combat.shield.as_ref() {
                        let ratio = sh.condition.clamp(0.0, 1.25);
                        let ex = inv
                            .groups()
                            .find(|&(id, e, n)| id == sh.form_id && e.equipped && n > 0)
                            .map(|(_, e, _)| e);
                        if let Some(ex) = ex {
                            let _ = inv.set_condition_one(sh.form_id, ex, ratio);
                        }
                    }
                }
                if final_damage > 0.0 {
                    if let (Some(st), Some(fb)) = (stats, feedback) {
                        let info = fnv_game::combat::HitInfo {
                            attacker: Some(arrow.shooter),
                            weapon: arrow.bow_form_id,
                            hit_pos: Some(hit_point),
                            ..fnv_game::combat::HitInfo::default()
                        };
                        let _ = apply_hit(
                            script.as_deref_mut(),
                            sim_st,
                            FormId::PLAYER_REF,
                            final_damage,
                            info,
                            st,
                            fb,
                            hud.as_deref_mut(),
                            actor_hits,
                            &[],
                            false,
                            None,
                        );
                    }
                }
                if outcome.recoverable && arrow.ammo_id.0 != 0 {
                    let _ = sim_st.world.add_item(FormId::PLAYER_REF, arrow.ammo_id, 1);
                }
            }

            if res.defender_staggers {
                obl_combat.blocking = false;
                forced.write(ForcedHitReaction {
                    form_id: FormId::PLAYER_REF.0,
                    location: 0,
                    by: "stagger",
                });
            }
            for path in &res.sfx_paths {
                sfx.write(OblivionCombatSfxRequest {
                    path,
                    at: Some(hit_point),
                    tag: if res.blocked { "block_clang" } else { "armor_hit" },
                });
            }
            if res.shield_spark {
                sparks.write(OblivionShieldSparkRequest {
                    at: hit_point,
                    heavy: obl_combat.shield.as_ref().is_some_and(|s| s.heavy),
                    bash: false,
                });
            }
        } else {
            // NPC vs NPC: strictly difficulty-exempt (`DamageSourceKind::NpcVsNpc`),
            // never grants player Marksman XP.
            let diff_npc = difficulty_damage_mult_with_gmst(
                slider,
                DamageSourceKind::NpcVsNpc,
                false,
                obl_combat.difficulty_damage_mult,
            );
            let (after_resist, resisted, _, _) =
                crate::oblivion_combat::resolve_combat_hit_normal_weapon_defense(
                    sim.as_deref(),
                    script.as_deref_mut(),
                    lo,
                    actor_effects,
                    target_fid,
                    final_damage * diff_npc,
                    arrow.material,
                    OblivionWeaponKind::Bow,
                    arrow.attacker_skill,
                );
            final_damage = if resisted { 0.0 } else { after_resist };
            if let Some(fs) = fire_stats {
                fs.npc_hits_npc += 1;
            }
            if let Some(sim_st) = sim.as_deref_mut() {
                if final_damage > 0.0 {
                    if let (Some(st), Some(fb)) = (stats, feedback) {
                        let info = fnv_game::combat::HitInfo {
                            attacker: Some(arrow.shooter),
                            weapon: arrow.bow_form_id,
                            hit_pos: Some(hit_point),
                            ..fnv_game::combat::HitInfo::default()
                        };
                        let _ = apply_hit(
                            script,
                            sim_st,
                            target_fid,
                            final_damage,
                            info,
                            st,
                            fb,
                            hud,
                            actor_hits,
                            &[],
                            false,
                            None,
                        );
                    }
                }
            }
        }
    }

    // Shots recovered by the player on their own body were already credited above.
    let placed_ref = if !arrow.harmless && !arrow.arrow_enchanted && arrow.ammo_id.0 != 0
        && hit_actor != Some(FormId::PLAYER_REF.0) && (hit_actor.is_none() || outcome.recoverable)
    {
        sim.and_then(|s| crate::oblivion_combat::lodge_ammo(
            &mut s.world, arrow.shooter, arrow.ammo_id, hit_point, arrow.vel, hit_actor,
        ))
    } else { None };
    impacts.write(OblivionArrowImpact {
        velocity: arrow.vel,
        target: hit_actor,
        position: hit_point,
        damage: final_damage,
        knocked_down: !arrow.harmless && outcome.knocked_down,
        paralyzed: !arrow.harmless && outcome.paralyzed,
        recoverable: outcome.recoverable || placed_ref.is_some(),
        ammo_id: arrow.ammo_id,
        nif_path: arrow.nif_path.clone(),
        placed_ref,
    });
    sfx.write(OblivionCombatSfxRequest {
        path: bow_impact_sfx(if hit_actor.is_some() { 1 } else { 0 }),
        at: Some(hit_point),
        tag: "npc_arrow_impact",
    });
    placed_ref
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_fixtures::{base, item, placed};
    use bevy::ecs::system::RunSystemOnce;
    use fnv_combat::data::{CombatForms, WeaponStats};
    use fnv_sim::forms::{ActorBase, BaseData, BaseForm, FormStore, ItemKind};
    use fnv_sim::refs::{PlacedRef, RefTable};
    use fnv_sim::SimConfig;

    fn test_bow_stats() -> WeaponStats {
        WeaponStats {
            edid: Some("WeapIronBow".to_string()),
            name: Some("Iron Bow".to_string()),
            base_damage: 12,
            clip_size: 1,
            anim_type: Some("Rifle - Ballistic (2 Hand)".to_string()),
            skill: Some("Marksman".to_string()),
            ammo_use: 1,
            projectile_count: 1,
            ..Default::default()
        }
    }

    fn test_sword_stats() -> WeaponStats {
        WeaponStats {
            edid: Some("WeapIronLongsword".to_string()),
            name: Some("Iron Longsword".to_string()),
            base_damage: 10,
            anim_type: Some("Melee (1 Hand)".to_string()),
            skill: Some("Blade".to_string()),
            ..Default::default()
        }
    }

    fn make_sim_with_actors(
        shooter: FormId,
        target: FormId,
        bow_id: FormId,
        arrow_id: FormId,
        arrows: i32,
    ) -> SimState {
        let actor_form = |id: FormId, name: &str| BaseForm {
            sig: *b"NPC_",
            ..base(
                id.0,
                Some(name),
                BaseData::Actor(ActorBase {
                    entries: Vec::new(),
                    attributes: None,
                }),
            )
        };
        let mut forms = FormStore::default();
        forms
            .bases
            .insert(FormId::PLAYER_BASE, actor_form(FormId::PLAYER_BASE, "Hero"));
        let shooter_base = FormId(shooter.0 | 0x0010_0000);
        forms
            .bases
            .insert(shooter_base, actor_form(shooter_base, "Archer"));
        forms
            .bases
            .insert(bow_id, base(bow_id.0, Some("Iron Bow"), item(ItemKind::Weapon)));
        forms
            .bases
            .insert(arrow_id, base(arrow_id.0, Some("Iron Arrow"), item(ItemKind::Ammo)));
        let mut refs = RefTable::default();
        refs.refs.insert(
            shooter,
            PlacedRef {
                sig: *b"ACHR",
                ..placed(shooter.0, shooter_base.0, 0x200)
            },
        );
        if target != FormId::PLAYER_REF && target != shooter {
            let target_base = FormId(target.0 | 0x0010_0000);
            forms
                .bases
                .insert(target_base, actor_form(target_base, "TargetNpc"));
            refs.refs.insert(
                target,
                PlacedRef {
                    sig: *b"ACHR",
                    ..placed(target.0, target_base.0, 0x200)
                },
            );
        }
        let forms: &'static FormStore = Box::leak(Box::new(forms));
        let refs: &'static RefTable = Box::leak(Box::new(refs));
        let mut world = fnv_sim::World::new(forms, refs, SimConfig::default());
        world.add_item(shooter, bow_id, 1).unwrap();
        if arrows > 0 {
            world.add_item(shooter, arrow_id, arrows).unwrap();
        }
        world.add_item(FormId::PLAYER_REF, arrow_id, 20).unwrap();
        let _ = world.get(target);
        let _ = world.get(FormId::PLAYER_REF);
        SimState { forms, refs, world }
    }

    #[test]
    fn t101_archer_holds_clear_shot() {
        use crate::ai::*;
        for (offset, creature) in [(1500, false), (6600, true)] {
            let id = FormId(offset);
            let mut sim = make_sim_with_actors(
                id,
                FormId::PLAYER_REF,
                FormId(offset + 2),
                FormId(offset + 3),
                4,
            );
            let mut state = OblivionAiSystemState {
                player_cell_id: offset + 8,
                player_pos: [300., 0., 0.],
                ..Default::default()
            };
            let mut bow = test_bow_stats();
            bow.name = Some("Arc courbé".into());
            bow.edid = None;
            state.npcs.insert(
                id,
                OblivionNpcAiState {
                    form_id: id,
                    cell_id: offset + 8,
                    aggression: 90,
                    confidence: 100,
                    is_creature: creature,
                    has_equipped_weapon: !creature,
                    ..Default::default()
                },
            );
            assert!(armed_archer(&sim, id, &bow));
            assert!(!armed_archer(&sim, id, &test_sword_stats()));
            let empty = make_sim_with_actors(
                id,
                FormId::PLAYER_REF,
                FormId(offset + 2),
                FormId(offset + 3),
                0,
            );
            assert!(!armed_archer(&empty, id, &bow));
            // As in set_loaded, finish auto-outfitting before the explicit
            // choice. Otherwise equipment() previews the default kit.
            sim.world.outfit(id).unwrap();
            sim.world.equip(id, FormId(offset + 2)).unwrap();
            assert!(sim.world.equipment(id).unwrap().contains(&FormId(offset + 2)));
            let mut forms = CombatForms::default();
            forms.weapons.insert(FormId(offset + 2), bow);
            let mut combat = Combat::from_forms(forms);
            sync_archers(&mut state, Some(&sim), Some(&combat), |_, _| true);
            assert_eq!(state.loaded_bows.get(&id), Some(&true));
            step_oblivion_ai_state(&mut state, 0.5);
            assert!(state.npcs[&id].combat_target_player);
            assert_eq!(state.npcs[&id].pos, [0.; 3]);
            state.player_pos = [64., 0., 0.];
            for _ in 0..12 {
                step_oblivion_ai_state(&mut state, 0.25);
                assert!(
                    state.pending_melee_attacks.is_empty()
                        && state.pending_melee_windups.is_empty()
                );
            }
            state.player_pos = [300., 0., 0.];
            sync_archers(&mut state, Some(&sim), Some(&combat), |_, _| false);
            step_oblivion_ai_state(&mut state, 0.25);
            assert!(state.npcs[&id].pos[0] > 0.);
            combat
                .forms
                .weapons
                .insert(FormId(offset + 2), test_sword_stats());
            sync_archers(&mut state, Some(&sim), Some(&combat), |_, _| true);
            assert!(state.loaded_bows.is_empty());
            state.player_pos = state.npcs[&id].pos;
            assert!((0..12).any(|_| {
                step_oblivion_ai_state(&mut state, 0.25);
                !state.pending_melee_attacks.is_empty()
            }));
        }
    }

    #[test]
    fn tes4_ranged_weapon_detection_and_ballistics() {
        let bow = test_bow_stats();
        let sword = test_sword_stats();
        assert!(is_tes4_ranged_weapon(&bow));
        assert!(!is_tes4_ranged_weapon(&sword));
        assert_eq!(
            tes4_bow_ballistics(&bow),
            Some((TES4_NPC_ARROW_SPEED, ARROW_GRAVITY))
        );
        assert_eq!(tes4_bow_ballistics(&sword), None);
    }

    #[test]
    fn npc_bow_consumes_shooter_ammo_not_player_and_launches_once() {
        let shooter = FormId(0x0003_0001);
        let target = FormId::PLAYER_REF;
        let bow = FormId(0x0002_0001);
        let sword = FormId(0x0002_0002);
        let arrow = FormId(0x0002_0010);

        let mut app = App::new();
        let mut cforms = CombatForms::default();
        cforms.weapons.insert(bow, test_bow_stats());
        cforms.weapons.insert(sword, test_sword_stats());

        let mut combat = Combat::from_forms(cforms);
        combat.push_script_shot_for_test(ActorFire {
            shooter,
            weapon: bow,
            origin: [0.0, 0.0, 64.0],
            aim: [0.0, 1.0, 0.0],
            cone: 0.0,
            muzzle: None,
            harmless: false,
            sure: Some(target),
        });
        app.insert_resource(combat);
        app.insert_resource(make_sim_with_actors(shooter, target, bow, arrow, 5));
        app.insert_resource(CombatStats::default());
        app.insert_resource(OblivionActorFireStats::default());
        app.insert_resource(OblivionActiveArrows::default());
        app.add_message::<ActorFire>();
        app.add_message::<OblivionArrowSpawnRequest>();
        app.add_message::<OblivionCombatSfxRequest>();
        app.add_systems(Update, oblivion_actor_fire);

        // Emit one normal bow shot + one melee weapon rejection.
        app.world_mut().write_message(ActorFire {
            shooter,
            weapon: bow,
            origin: [0.0, 0.0, 64.0],
            aim: [0.0, 1.0, 0.0],
            cone: 0.0,
            muzzle: None,
            harmless: false,
            sure: None,
        });
        app.world_mut().write_message(ActorFire {
            shooter,
            weapon: sword,
            origin: [0.0, 0.0, 64.0],
            aim: [0.0, 1.0, 0.0],
            cone: 0.0,
            muzzle: None,
            harmless: false,
            sure: None,
        });
        app.update();

        let fire_stats = app.world().resource::<OblivionActorFireStats>();
        assert_eq!(fire_stats.received, 3);
        assert_eq!(fire_stats.launched, 2, "1 live bow + 1 scripted bow");
        assert_eq!(fire_stats.scripted, 1);
        assert_eq!(fire_stats.rejected_non_ranged, 1);

        let arrows = app.world().resource::<OblivionActiveArrows>();
        assert_eq!(arrows.arrows.len(), 2);
        assert_eq!(arrows.arrows[0].shooter, shooter);
        assert_eq!(arrows.arrows[1].shooter, shooter);
        assert_eq!(arrows.arrows[1].sure, Some(target));

        let mut sim = app.world_mut().resource_mut::<SimState>();
        assert_eq!(
            sim.world.item_count(shooter, arrow).unwrap_or(0),
            4,
            "live shot consumes 1 arrow from shooter; scripted shot consumes 0"
        );
        assert_eq!(
            sim.world.item_count(FormId::PLAYER_REF, arrow).unwrap_or(0),
            20,
            "player arrow count must never be touched by NPC fire"
        );
        assert_eq!(app.world().resource::<CombatStats>().actor_shots, 2);

        // Second update with no new ActorFire must NOT re-emit the drained scripted shot.
        app.update();
        assert_eq!(app.world().resource::<OblivionActorFireStats>().launched, 2);
    }

    #[test]
    fn npc_arrow_impact_routes_block_player_harmless_and_npc_vs_npc() {
        let shooter = FormId(0x0003_0001);
        let victim_npc = FormId(0x0003_0002);
        let bow = FormId(0x0002_0001);
        let arrow = FormId(0x0002_0010);

        let mut app = App::new();
        app.add_message::<ActorHit>();
        app.add_message::<ForcedHitReaction>();
        app.add_message::<OblivionArrowImpact>();
        app.add_message::<OblivionCombatSfxRequest>();
        app.add_message::<OblivionShieldSparkRequest>();

        let mut obl = OblivionCombatState { blocking: true, ..Default::default() };
        obl.skills.block = 75;
        obl.shield = Some(crate::oblivion_combat::EquippedOblivionShield {
            form_id: FormId(0x0002_0099),
            heavy: true,
            base_ar: 20.0,
            condition: 1.0,
            max_health: 200,
            unbreakable: false,
            enchanted: false,
        });
        let mut sim = make_sim_with_actors(shooter, victim_npc, bow, arrow, 5);
        let mut stats = CombatStats::default();
        let mut fb = HitFeedback::default();
        let mut fire_stats = OblivionActorFireStats::default();

        let make_arrow = move |harmless: bool| OblivionArrowFlight {
            pos: [0.0, 50.0, 64.0],
            vel: [0.0, 1000.0, 0.0],
            nif_path: DEFAULT_ARROW_NIF.to_string(),
            ammo_id: arrow,
            bow_damage: 14.0,
            arrow_damage: 8.0,
            bow_condition: 1.0,
            bow_form_id: Some(bow),
            tension: 1.0,
            sneak: false,
            material: OblivionWeaponMaterial::Normal,
            arrow_enchanted: false,
            poison: None,
            age_secs: 0.1,
            shooter,
            harmless,
            sure: None,
            attacker_skill: 50,
        };

        // 1. Blocked NPC arrow hitting PLAYER_REF.
        let blocked_arrow = make_arrow(false);
        app.world_mut().run_system_once(
            move |mut ah: MessageWriter<ActorHit>,
                  mut fr: MessageWriter<ForcedHitReaction>,
                  mut imp: MessageWriter<OblivionArrowImpact>,
                  mut sfx: MessageWriter<OblivionCombatSfxRequest>,
                  mut sp: MessageWriter<OblivionShieldSparkRequest>| {
                resolve_npc_arrow_impact(
                    &blocked_arrow,
                    [0.0, 50.0, 64.0],
                    Some(FormId::PLAYER_REF.0),
                    &mut obl,
                    Some(&mut sim),
                    None,
                    None,
                    None,
                    Some(&mut stats),
                    Some(&mut fb),
                    None,
                    Some(&mut fire_stats),
                    &mut ah,
                    &mut fr,
                    &mut imp,
                    &mut sfx,
                    &mut sp,
                );
                assert_eq!(fire_stats.npc_hits_player, 1);
                assert_eq!(fire_stats.blocked_hits, 1);

                // 2. Harmless NPC arrow deals zero damage.
                let harmless_arrow = make_arrow(true);
                resolve_npc_arrow_impact(
                    &harmless_arrow,
                    [0.0, 50.0, 64.0],
                    Some(FormId::PLAYER_REF.0),
                    &mut obl,
                    Some(&mut sim),
                    None,
                    None,
                    None,
                    Some(&mut stats),
                    Some(&mut fb),
                    None,
                    Some(&mut fire_stats),
                    &mut ah,
                    &mut fr,
                    &mut imp,
                    &mut sfx,
                    &mut sp,
                );
                assert_eq!(fire_stats.harmless_hits, 1);

                // 3. NPC vs NPC arrow routes separately.
                let npc_arrow = make_arrow(false);
                resolve_npc_arrow_impact(
                    &npc_arrow,
                    [0.0, 50.0, 64.0],
                    Some(victim_npc.0),
                    &mut obl,
                    Some(&mut sim),
                    None,
                    None,
                    None,
                    Some(&mut stats),
                    Some(&mut fb),
                    None,
                    Some(&mut fire_stats),
                    &mut ah,
                    &mut fr,
                    &mut imp,
                    &mut sfx,
                    &mut sp,
                );
                assert_eq!(fire_stats.npc_hits_npc, 1);
            },
        ).unwrap();
    }
}
