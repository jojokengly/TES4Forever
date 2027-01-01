//! Native Oblivion 3D magic visual consumers (`nvforever` ActorWorld/PlayerBody/WorldRoot host bridge).
//!
//! Pure constants, helpers, tracking resources, and unit tests live in `nvf_oblivion::magic_render`.

use std::sync::Arc;
use bevy::light::NotShadowCaster;
use bevy::prelude::*;
use fnv_combat::oblivion::AnimPerspective;
use fnv_game::oblivion_magic::{
    armor_spell_effectiveness, BoundSlot, CastDelivery, MagicAiEvent,
    MagicSchool, SummonTargetKind, UNITS_PER_FOOT,
};
use fnv_sim::FormId;
use nvf_assets::actor::{bind_clip, blend_player, spawn_actor, ActorCtx, ActorParts, PartUse};
use nvf_assets::anim_play::{BlendPlayer, BoundClip, Layer};
use nvf_assets::model::{Billboard, ModelCtx, PreparedModel};
use nvf_assets::nif_material::NifMaterial;
use nvf_play::combat::ActorStrike;
use nvf_play::control::{PlayerControl, Pov};
use nvf_play::hitvol::HitVolumes;
use nvf_play::activate::HudMessage;
use nvf_oblivion::oblivion_combat::{OblivionAnimRequest, OblivionCombatState};
use nvf_oblivion::oblivion_magic::{
    cast_with_owner, launch_actor_spell_projectile, SpellCaster, school_fail_sfx, MagicSfxKind,
    OblivionBoundEquipRequest, OblivionBoundExpireRequest, OblivionEfshVisualRequest,
    OblivionMagicActorEffects, OblivionMagicImpactEvent, OblivionMagicProjectileSpawn,
    OblivionMagicRuntime, OblivionMagicSfxRequest, OblivionSpellCastRequest,
    OblivionSummonDespawnRequest, OblivionSummonSpawnRequest, OblivionSummonSpawned,
    RuntimeCastError,
};
use nvf_play::phys::PhysState;
use nvf_play::sim::SimState;
use nvf_oblivion::oblivion_menu::OblivionMenuState;
use nvf_play::player::{MoveIntent, Player};
use nvf_play::script::ScriptState;
use nvf_play::sfx::PlaySoundPath;
use nvf_play::{space, PlaySet, PlayState};
use crate::actors::{part_uses, ActorStats, ActorWorld};
use crate::limbs::ActorRig;
use crate::oblivion_ai::OblivionAiSystemState;
use crate::oblivion_combat_render::PendingOblivionCombatAnims;
use crate::oblivion_world::OblivionWaterEnvState;
use crate::player_body::PlayerBody;
use crate::world::WorldRoot;

pub use nvf_oblivion::magic_render::*;

/// Marker component for a flying projectile entity.
#[derive(Component)]
struct OblivionMagicProjectileEntity;

/// Decaying temporary magic NIF flash (impact flash).
#[derive(Component)]
struct MagicFlash {
    remaining_secs: f32,
}

/// Decaying temporary magic `PointLight` pulse (cast, impact, summon burst).
#[derive(Component)]
struct MagicLightPulse {
    full_intensity: f32,
    age_secs: f32,
    duration_secs: f32,
}

/// Live AI-driven Conjuration summon state (`M4`: follows player, engages nearby hostiles,
/// plays idle/walk/attack `.kf` clips, attacks via `ActorStrike`, despawns cleanly on expiry).
#[derive(Component)]
struct ActiveSummonAi {
    key: SummonKey,
    caster: FormId,
    source_spell: FormId,
    target_form_id: FormId,
    position: [f32; 3],
    heading: f32,
    scale: f32,
    remaining_secs: f32,
    attack_cooldown: f32,
    attack_damage: f32,
    in_world_root: bool,
    idle_clip: Option<(Arc<BoundClip>, f32)>,
    walk_clip: Option<(Arc<BoundClip>, f32)>,
    attack_clip: Option<(Arc<BoundClip>, f32)>,
    active_mode: u8, // 0=idle, 1=walk, 2=attack
    attack_anim_secs: f32,
}

/// Fallback visual marker used only when a bound item spawns before `PlayerBody` is built.
#[derive(Component)]
struct BoundGearFallbackVisual {
    slot: BoundSlot,
    in_world_root: bool,
}

// ============================================================================
// Bevy Plugin & Schedule Registration
// ============================================================================

/// Plugin consuming all `nvf_oblivion::oblivion_magic` messages, wiring real `C`/`Shift+C`
/// casting through [`cast_with_owner`], driving live AI summons & bone-attached bound
/// gear, and applying core 145 MGEF visual/gameplay consumers.
pub struct OblivionMagicRenderPlugin;

impl Plugin for OblivionMagicRenderPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<ActiveOblivionProjectiles>()
            .init_resource::<ActiveOblivionSummons>()
            .init_resource::<ActiveOblivionBoundGear>()
            .init_resource::<OblivionNightEyeState>()
            .init_resource::<OblivionSpellLightState>()
            .init_resource::<OblivionTelekinesisState>()
            .init_resource::<OblivionMagicRenderStats>()
            .add_message::<OblivionSummonSpawned>()
            .add_systems(
                Update,
                live_cast_and_summon_hotkeys.run_if(nvf_oblivion::world_unheld)
                    .in_set(PlaySet::Input)
                    .run_if(in_state(PlayState::Playing))
                    .run_if(nvf_assets::data::oblivion_game),
            )
            .add_systems(
                Update,
                drive_npc_combat_spells
                    .run_if(nvf_oblivion::world_unheld)
                    .after(PlaySet::Scripts)
                    .before(consume_cast_requests)
                    .run_if(in_state(PlayState::Playing))
                    .run_if(nvf_assets::data::oblivion_game),
            )
            .add_systems(
                Update,
                (
                    consume_cast_requests,
                    consume_projectile_spawns,
                    consume_impact_events,
                    consume_summon_spawns,
                    consume_summon_despawns,
                    consume_bound_equips,
                    consume_bound_expires,
                    restore_magic_presentation_on_load,
                )
                    .chain()
                    .after(PlaySet::Activation)
                    .run_if(nvf_assets::data::oblivion_game)
                    .run_if(resource_exists::<nvf_assets::GameData>),
            )
            .add_systems(
                Update,
                (
                    consume_magic_sfx_requests,
                    consume_efsh_requests,
                    step_rendered_projectiles,
                    step_magic_flashes_and_lights,
                    step_live_summon_ai.run_if(nvf_oblivion::world_unheld),
                    sync_bound_gear_fallback_transforms.run_if(crate::pilot_frame::first_substep),
                    sync_oblivion_mgef_world_effects,
                )
                    .chain()
                    .after(consume_bound_expires)
                    .run_if(nvf_assets::data::oblivion_game),
            );
    }
}

// ============================================================================
// M1: Live `C` / `Shift+C` Casting via Real `cast_oblivion_spell`
// ============================================================================

/// Collects all spells known to the Oblivion player across all three authoritative
/// sources (`OblivionCharacterState::known_spells`, `extra[PLAYER_REF].spells`, and the
/// base `NPC_` record `SPLO` list), matching `oblivion_menu::magic::read_snapshot` (`B122`).
fn collect_known_spells_from(
    obl_spells: &[FormId],
    extra_spells: &[FormId],
    base_spells: &[FormId],
) -> Vec<FormId> {
    let mut ids: Vec<FormId> = Vec::new();
    for &id in obl_spells.iter().chain(extra_spells).chain(base_spells) {
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    ids
}

fn collect_player_known_spells(script: Option<&ScriptState>) -> Vec<FormId> {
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
    collect_known_spells_from(obl, extra, base)
}

/// Returns whether the Oblivion player is currently alive and eligible to spend magicka
/// and dispatch a spell cast (`B122`).
fn player_can_cast_now(game: &fnv_game::Game) -> bool {
    if game.is_dead(FormId::PLAYER_REF) {
        return false;
    }
    game.player
        .oblivion
        .as_ref()
        .is_some_and(|ch| ch.health.is_finite() && ch.health > 0.0)
}

/// Temporary input for exactly one invocation of the normal player cast system.
#[derive(Resource)]
struct SpellInput {
    spell: FormId,
    target: Option<FormId>,
    result: Result<Vec<u64>, String>,
}

pub(crate) fn cast_live_spell(world: &mut World, spell: FormId, target: Option<FormId>) -> Result<bool, String> {
    if !nvf_assets::data::oblivion_game() || !world.run_system_cached(nvf_oblivion::world_unheld).unwrap_or(false) {
        return Err("spell casting is unavailable".into());
    }
    world.insert_resource(SpellInput { spell, target, result: Err("requires a known, castable spell and enabled controls".into()) });
    let ran = world.run_system_cached(live_cast_and_summon_hotkeys);
    let input = world.remove_resource::<SpellInput>().ok_or("missing spell input")?;
    ran.map_err(|e| format!("casting unavailable: {e}"))?;
    let pending = input.result?;
    if let Some(id) = target.filter(|_| !pending.is_empty()) {
        world.insert_resource(nvf_oblivion::scroll::ScrollFlight::new(id, pending));
        return Ok(true);
    }
    Ok(false)
}

fn cast_binding_triggered(
    keys: &ButtonInput<KeyCode>,
    mouse: Option<&ButtonInput<MouseButton>>,
    extra: Option<&nvf_oblivion::oblivion_options::OblivionExtraSettings>,
) -> bool {
    let key_hit = match extra {
        Some(ex) => ex.cast_key.is_some_and(|k| keys.just_pressed(k)),
        None => keys.just_pressed(KeyCode::KeyC),
    };
    let mouse_hit = extra
        .and_then(|ex| ex.cast_mouse)
        .is_some_and(|btn| mouse.is_some_and(|m| m.just_pressed(btn)));
    key_hit || mouse_hit
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn live_cast_and_summon_hotkeys(
    mut request: Option<ResMut<SpellInput>>,
    keys: Res<ButtonInput<KeyCode>>,
    mouse: Option<Res<ButtonInput<MouseButton>>>,
    time: Res<Time>,
    (console, player, control, menu_state, extra_opts): (
        Option<Res<nvf_play::console::Console>>,
        Option<Res<Player>>,
        Option<Res<PlayerControl>>,
        Option<Res<OblivionMenuState>>,
        Option<Res<nvf_oblivion::oblivion_options::OblivionExtraSettings>>,
    ),
    (mut runtime, mut actor_effects, combat_state, mut phys, mut script, mut sim, mut hud, game_data): (
        Option<ResMut<OblivionMagicRuntime>>,
        Option<ResMut<OblivionMagicActorEffects>>,
        Option<Res<OblivionCombatState>>,
        Option<ResMut<PhysState>>,
        Option<ResMut<ScriptState>>,
        Option<ResMut<nvf_play::sim::SimState>>,
        Option<ResMut<HudMessage>>,
        Option<Res<nvf_assets::GameData>>,
    ),
    (mut stats, mut feedback, mut actor_hits): (
        Option<ResMut<nvf_play::combat::CombatStats>>,
        Option<ResMut<nvf_play::combat::HitFeedback>>,
        MessageWriter<nvf_play::combat::ActorHit>,
    ),
    (mut casts, mut projectiles, mut impacts, mut efsh_out): (
        MessageWriter<OblivionSpellCastRequest>,
        MessageWriter<OblivionMagicProjectileSpawn>,
        MessageWriter<OblivionMagicImpactEvent>,
        MessageWriter<OblivionEfshVisualRequest>,
    ),
    (mut summons, mut summon_despawns, mut bound_equips, mut sfx): (
        MessageWriter<OblivionSummonSpawnRequest>,
        MessageWriter<OblivionSummonDespawnRequest>,
        MessageWriter<OblivionBoundEquipRequest>,
        MessageWriter<OblivionMagicSfxRequest>,
    ),
) {
    if console.is_some_and(|c| c.open)
        || (request.is_none() && !cast_binding_triggered(&keys, mouse.as_deref(), extra_opts.as_deref()))
    {
        return;
    }
    let (Some(player), Some(rt_res)) = (player, runtime.as_deref_mut()) else {
        return;
    };
    if !nvf_oblivion::riding::cast_allowed(script.as_deref(), rt_res.state.paralyzed) {
        return;
    }
    let Some(data) = rt_res.data.clone() else {
        return;
    };
    if !script
        .as_deref()
        .and_then(|s| s.rt.as_ref())
        .is_some_and(|rt| player_can_cast_now(&rt.game))
    {
        return;
    }
    let shift_held = keys.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight]);
    let selected_id = request.as_deref().map(|r| r.spell).or_else(|| menu_state.as_deref().and_then(|m| m.active_spell));
    let known_spells = collect_player_known_spells(script.as_deref());
    let Some(spell) = select_live_spell(&data, selected_id, &known_spells, shift_held && request.is_none()).cloned() else {
        return;
    };

    let eye = player.eye();
    let mut look_dir = player.look_dir();
    if let Some(input) = request.as_deref_mut() {
        if spell.form_id != input.spell || !known_spells.contains(&input.spell) {
            return;
        }
        if let Some(id) = input.target {
            let Some(p) = phys.as_deref_mut() else { return };
            let Some(reach) = spell.effects.iter().filter_map(|effect| {
                let spec = fnv_game::oblivion_magic::resolve_delivery(effect, data.effect_by_sig(effect.effect_sig), false);
                match effect.delivery {
                    CastDelivery::OnSelf => None,
                    CastDelivery::OnTouch => Some(spec.touch_reach),
                    CastDelivery::OnTarget => Some(spec.projectile_speed * nvf_oblivion::oblivion_magic::MAX_PROJECTILE_LIFETIME_SECS),
                }
            }).reduce(f32::min) else { return };
            match nvf_oblivion::magic_contact::aim(p, eye, id, reach) {
                Ok(dir) => look_dir = dir,
                Err(e) => { input.result = Err(e); return; }
            }
        }
    }
    // A projectile must sweep from the eye like a scroll. The forward
    // placement offset for summons would skip near surfaces and thin walls.
    let origin = if spell.effects.iter().any(|e| e.delivery == CastDelivery::OnTarget) {
        eye
    } else {
        [
            eye[0] + look_dir[0] * LIVE_CAST_FORWARD_OFFSET,
            eye[1] + look_dir[1] * LIVE_CAST_FORWARD_OFFSET,
            eye[2] + look_dir[2] * LIVE_CAST_FORWARD_OFFSET - 8.0,
        ]
    };
    let perspective = control.as_ref().map_or(AnimPerspective::FirstPerson, |c| {
        if c.pov == Pov::First {
            AnimPerspective::FirstPerson
        } else {
            AnimPerspective::ThirdPerson
        }
    });

    // GAP-01 + GAP-11: Compute true Armor Spell Effectiveness (80-95%, shield with 2H/Bow/Unarmed exempt!).
    let effectiveness = combat_state.as_deref().map_or(1.0, |cs| {
        let (wears_heavy, wears_light) = cs.armor_classes_for_spell_effectiveness();
        armor_spell_effectiveness(
            wears_heavy,
            wears_light,
            cs.skills.heavy_armor,
            cs.skills.light_armor,
        )
    });

    // For OnTouch spells, raycast 128u ahead and build a real target snapshot (`P1-06`).
    let has_touch = spell.effects.iter().any(|e| e.delivery == CastDelivery::OnTouch);
    let touch = if has_touch {
        phys.as_deref_mut()
            .and_then(|p| nvf_oblivion::riding::touch_hit(p, eye, look_dir, script.as_deref()))
    } else {
        None
    };
    let direct_target = touch.filter(|(_, c)| c.direct.is_none()).map(|(id, _)| {
        nvf_oblivion::oblivion_magic::build_target_effect_snapshot_with_effects(
            id, sim.as_deref(), script.as_deref(), actor_effects.as_deref(),
        )
    });

    // Derive deterministic runtime rolls in [0.0, 1.0) rather than hardcoded 0.99 (`P1-06`).
    let tick_seed = (time.elapsed_secs_f64() * 1000.0) as u64 ^ u64::from(spell.form_id.0);
    let hash_roll = |s: u64| -> f32 {
        let mut z = s.wrapping_add(0x9E37_79B9_7F4A_7C15);
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        (((z ^ (z >> 31)) >> 40) as f32) / ((1u32 << 24) as f32)
    };
    let reflect_roll = hash_roll(tick_seed);
    let absorb_roll = hash_roll(tick_seed ^ 0xA5A5_5A5A);

    let cast_result = {
        let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) else { return };
        let Some(character) = rt.game.player.oblivion.as_ref() else { return };
        let vfs = game_data.as_deref().map(|gd| gd.vfs.as_ref());
        let magicka_before = character.magicka;
        let magicka_max = character.max_magicka();
        // AV change handlers must see the live simulation, including inventory.
        let mut cast = |rt: &mut nvf_play::script::Runtime| {
            cast_with_owner(
                rt_res, SpellCaster::Player(&mut rt.game), &spell, perspective, origin, look_dir,
                effectiveness, direct_target.as_ref(), vfs, reflect_roll, absorb_roll,
                touch.is_some_and(|(_, c)| c.direct.is_some()),
            )
        };
        let res = match sim.as_deref_mut() {
            Some(world) => nvf_play::script::with_world(rt, world, cast),
            None => cast(rt),
        };
        let magicka_after = rt.game.player.oblivion.as_ref().map_or(magicka_before, |ch| ch.magicka);
        (res, magicka_before, magicka_after, magicka_max)
    };

    match cast_result {
        (Ok((_outcome, events)), magicka_before, magicka_after, magicka_max) => {
            if let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) {
                nvf_oblivion::oblivion_magic::publish_magic_state(rt_res, &mut rt.game);
            }
            let mut landed = direct_target.is_some();
            if let (Some((_, contact)), Some(p), Some(s), Some(world)) =
                (touch, phys.as_deref_mut(), script.as_deref_mut(), sim.as_deref_mut())
            {
                for (i, effect) in spell.effects.iter().enumerate() {
                    if effect.delivery == CastDelivery::OnTouch {
                        landed |= contact.deliver(p, s, world, spell.form_id, FormId::PLAYER_REF, i, effect, &data);
                    }
                }
            }
            if let Some(input) = request {
                input.into_inner().result = if has_touch && !landed {
                    Err("spell missed touch target".into())
                } else {
                    Ok(events.projectile_spawns.iter().map(|p| p.projectile_id).collect())
                };
            }
            crate::__nvf_fast_log_info!(
                "oblivion magic render: live cast {} (0x{:08X}) magicka {:.1} -> {:.1} / {:.1}",
                spell.edid, spell.form_id.0, magicka_before, magicka_after, magicka_max
            );
            // P1-06 / B137: Commit every non-player target outcome atomically via the shared
            // authoritative helper BEFORE emitting visual impacts; for player targets
            // (self/reflected), still dispatch any pending indexed `SEFF` script effect.
            if let Some(ae) = actor_effects.as_deref_mut() {
                for ev in &events.impacts {
                    if ev.target == FormId(0) {
                        continue;
                    }
                    if ev.target == FormId::PLAYER_REF {
                        nvf_oblivion::oblivion_magic::dispatch_or_queue_script_effect(
                            ae, script.as_deref_mut(), ev.spell_id, ev.caster, ev.target, &ev.outcome,
                        );
                        continue;
                    }
                    nvf_oblivion::oblivion_magic::apply_magic_outcome_to_target_with_gmst(
                        ev.target,
                        ev.caster,
                        ev.spell_id,
                        ev.position,
                        &ev.outcome,
                        rt_res.difficulty_damage_mult,
                        ae,
                        script.as_deref_mut(),
                        sim.as_deref_mut(),
                        stats.as_deref_mut(),
                        feedback.as_deref_mut(),
                        hud.as_deref_mut(),
                        &mut actor_hits,
                    );
                }
            }
            for ev in events.cast_requests {
                casts.write(ev);
            }
            for ev in events.projectile_spawns {
                projectiles.write(ev);
            }
            for ev in events.impacts {
                impacts.write(ev);
            }
            for ev in events.efsh_requests {
                efsh_out.write(ev);
            }
            for ev in events.summon_spawns {
                summons.write(ev);
            }
            for ev in events.summon_despawns {
                summon_despawns.write(ev);
            }
            for ev in events.bound_equips {
                bound_equips.write(ev);
            }
            for ev in events.sfx_requests {
                sfx.write(ev);
            }
        }
        (Err(err), _, _, _) => {
            if let Some(input) = request {
                input.into_inner().result = Err(format!("spell cast refused: {err:?}"));
            }
            crate::__nvf_fast_log_info!(
                "oblivion magic render: live cast {} (0x{:08X}) blocked: {:?}",
                spell.edid, spell.form_id.0, err
            );
            let school = spell
                .effects
                .first()
                .and_then(|e| data.effect_by_sig(e.effect_sig))
                .map_or(MagicSchool::Destruction, |m| m.school);
            sfx.write(OblivionMagicSfxRequest {
                kind: MagicSfxKind::Fail,
                path: school_fail_sfx(school).to_owned(),
                at: Some(eye),
            });
            if let Some(h) = hud.as_deref_mut() {
                match err {
                    RuntimeCastError::Silenced => {
                        h.show("You are silenced and cannot cast spells.".to_string())
                    }
                    RuntimeCastError::PowerOnCooldown => {
                        h.show("Greater Powers can only be cast once per day.".to_string())
                    }
                    RuntimeCastError::Cast(fnv_game::oblivion_magic::CastError::MasteryTooLow {
                        required,
                        ..
                    }) => h.show(format!("Your skill level is too low ({required:?} required).")),
                    RuntimeCastError::Cast(
                        fnv_game::oblivion_magic::CastError::InsufficientMagicka { .. },
                    ) => h.show("Not enough Magicka.".to_string()),
                    _ => {}
                }
            }
        }
    }
}

// ============================================================================
// Message Consumers (8 + 1)
// ============================================================================

#[allow(clippy::too_many_arguments)]
fn spawn_prepared_model(
    commands: &mut Commands,
    parent: Option<Entity>,
    pm: &PreparedModel,
    place: Transform,
    particle_nif_path: Option<&str>,
    particle_sequences: Option<&[&str]>,
    prewarm_secs: f32,
    skip_area_effect_shapes: bool,
    materials: Option<&mut Assets<NifMaterial>>,
    emissive_boost: Option<[f32; 3]>,
) -> Entity {
    let mut ecmd = commands.spawn((place, Visibility::Inherited));
    if let Some(p) = parent {
        ecmd.insert(ChildOf(p));
    }
    if pm.particles {
        if let Some(path) = particle_nif_path {
            let mut em = crate::particles::ModelEmitter::new(path);
            if let Some(seqs) = particle_sequences {
                em = em.with_sequences(seqs);
            }
            if prewarm_secs > 0.0 {
                em = em.with_prewarm(prewarm_secs);
            }
            ecmd.insert(em);
        }
    }
    let holder = ecmd.id();
    let nodes: Vec<Entity> = pm
        .nodes
        .iter()
        .map(|n| {
            let t = Transform::from_matrix(Mat4::from(n.local));
            let mut ec = commands.spawn((t, Visibility::Inherited));
            if let Some(mode) = n.billboard {
                ec.insert(Billboard { mode, bind: t.rotation });
            }
            ec.id()
        })
        .collect();
    for (n, e) in pm.nodes.iter().zip(&nodes) {
        commands.entity(n.parent.map_or(holder, |p| nodes[p])).add_child(*e);
    }
    let mut mats = materials;
    for s in &pm.shapes {
        if skip_area_effect_shapes {
            let is_ae = s.name.as_deref().is_some_and(is_area_effect_shape_name)
                || s.ancestors.iter().any(|a| is_area_effect_shape_name(a));
            if is_ae {
                continue;
            }
        }
        let mat_handle = if let (Some(rgb), Some(mat_assets)) = (emissive_boost, mats.as_deref_mut()) {
            if let Some(base) = mat_assets.get(&s.material).cloned() {
                let mut boosted = base;
                boosted.base.emissive = LinearRgba::rgb(rgb[0] * 3.0, rgb[1] * 3.0, rgb[2] * 3.0);
                mat_assets.add(boosted)
            } else {
                s.material.clone()
            }
        } else {
            s.material.clone()
        };
        let shape_e = commands
            .spawn((
                Mesh3d(s.mesh.clone()),
                MeshMaterial3d(mat_handle),
                Transform::from_matrix(Mat4::from(s.own)),
                Visibility::Inherited,
                NotShadowCaster,
            ))
            .id();
        commands.entity(s.node.map_or(holder, |n| nodes[n])).add_child(shape_e);
    }
    holder
}

fn spawn_light_pulse(
    commands: &mut Commands,
    parent: Option<Entity>,
    pos_game: [f32; 3],
    rgb: [f32; 3],
    brightness: f32,
    range: f32,
    duration_secs: f32,
) -> Entity {
    let intensity = crate::lights::lumens(brightness.max(0.0), crate::sky::light_unit());
    let place = place_transform(pos_game, Quat::IDENTITY, parent.is_some());
    let mut ec = commands.spawn((
        PointLight {
            color: crate::lights::display_color(rgb),
            intensity,
            range: range.max(40.0),
            shadow_maps_enabled: false,
            ..default()
        },
        place,
        MagicLightPulse {
            full_intensity: intensity,
            age_secs: 0.0,
            duration_secs: duration_secs.max(0.05),
        },
    ));
    if let Some(p) = parent {
        ec.insert(ChildOf(p));
    }
    ec.id()
}

/// M6: Queues the spellcasting `.kf` clip (`castself.kf` / `casttouch.kf` / `casttarget.kf` /
/// `onehandcast*.kf`) onto [`PendingOblivionCombatAnims`] for live playback on the player rig
/// AND spawns the hand-cast `PointLight` pulse.
fn consume_cast_requests(
    mut commands: Commands,
    mut casts: MessageReader<OblivionSpellCastRequest>,
    player: Option<Res<Player>>,
    mut pending_anims: Option<ResMut<PendingOblivionCombatAnims>>,
    world_root: Query<Entity, With<WorldRoot>>,
    mut stats: ResMut<OblivionMagicRenderStats>,
) {
    let root = world_root.iter().next();
    for msg in casts.read() {
        stats.casts = stats.casts.saturating_add(1);
        crate::__nvf_fast_log_info!(
            "oblivion magic render: cast spell 0x{:08X} ({:?}, {:?}, caster=0x{:08X}, clip={}, cost={:.1})",
            msg.spell_id.0, msg.school, msg.delivery, msg.caster.0, msg.clip_path, msg.magicka_cost
        );
        if msg.caster == FormId::PLAYER_REF {
            if let Some(queue) = pending_anims.as_deref_mut() {
                queue.push(OblivionAnimRequest {
                    weapon_kind: None,
                    perspective: msg.perspective,
                    clip_path: msg.clip_path,
                    looping: false,
                });
            }
        }
        let flash_pos = msg.origin.or_else(|| {
            player.as_deref().map(|p| {
                let eye = p.eye();
                let fwd = p.look_dir();
                [
                    eye[0] + fwd[0] * 32.0,
                    eye[1] + fwd[1] * 32.0,
                    eye[2] + fwd[2] * 32.0 - 6.0,
                ]
            })
        });
        if let Some(pos) = flash_pos {
            spawn_light_pulse(
                &mut commands,
                root,
                pos,
                school_light_color(msg.school, None),
                school_brightness(msg.school),
                260.0,
                CAST_FLASH_DURATION_SECS,
            );
        }
    }
}

const NPC_SPELL_MIN_RANGE: f32 = 120.0;
const NPC_SPELL_MAX_RANGE: f32 = 2800.0;
const NPC_SPELL_COOLDOWN_SECS: f32 = 2.1;
const NPC_SPELL_START_OFFSET: f32 = 52.0;

/// Returns `true` when `spell` is a castable `OnTarget` hostile spell (driven purely by
/// loaded `SPEL`/`MGEF` records and flags — zero hardcoded spell IDs or names).
pub(crate) fn is_npc_offensive_target_spell(
    spell: &fnv_game::oblivion_magic::SpellDef,
    data: &fnv_game::oblivion_magic::OblivionMagicData,
) -> bool {
    if spell.spell_type != fnv_game::oblivion_magic::SpellType::Spell {
        return false;
    }
    spell.effects.iter().any(|eff| {
        eff.delivery == CastDelivery::OnTarget
            && data.effect_by_sig(eff.effect_sig).is_some_and(|mgef| {
                (mgef.flags & fnv_game::oblivion_magic::MGEF_FLAG_HOSTILE != 0)
                    || (mgef.flags & fnv_game::oblivion_magic::MGEF_FLAG_DETRIMENTAL != 0)
            })
    })
}

/// Drives generic combat spellcasting for any drawn, living Oblivion NPC in `State::Combat`
/// carrying offensive `OnTarget` `SPEL` records in its effective spell list (template +
/// authored `SPLO` + base additions + `extra.spells`, minus `extra.removed_spells`).
#[allow(clippy::too_many_arguments)]
fn drive_npc_combat_spells(
    time: Res<Time>,
    runtime: Option<ResMut<OblivionMagicRuntime>>,
    script: Option<Res<ScriptState>>,
    sim: Option<Res<nvf_play::sim::SimState>>,
    player: Option<Res<nvf_play::player::Player>>,
    mut phys: Option<ResMut<PhysState>>,
    actors: Query<(
        &ActorRig,
        &GlobalTransform,
        Has<crate::locomotion::Dying>,
        Has<crate::ragdoll::Corpse>,
    )>,
    mut cast_reqs: MessageWriter<OblivionSpellCastRequest>,
    mut proj_spawns: MessageWriter<OblivionMagicProjectileSpawn>,
    mut sfx_out: MessageWriter<OblivionMagicSfxRequest>,
    mut state: Local<std::collections::BTreeMap<u32, (f32, usize)>>,
) {
    let dt = time.delta_secs();
    if dt <= 0.0 || !dt.is_finite() {
        return;
    }
    let (Some(mut runtime), Some(rt), Some(sim)) = (
        runtime,
        script.as_deref().and_then(|s| s.rt.as_ref()),
        sim.as_deref(),
    ) else {
        return;
    };
    let Some(data) = runtime.data.clone() else {
        return;
    };
    let g = &rt.game;
    if g.time_held() || g.loading || g.toggles.actors_ai_off {
        return;
    }
    let mut positions = std::collections::BTreeMap::<u32, [f32; 3]>::new();
    let mut alive_ids = Vec::new();
    for (rig, gt, dying, corpse) in &actors {
        let id = rig.reference;
        if dying || corpse || g.is_dead(FormId(id)) {
            continue;
        }
        let pos = space::to_game(gt.translation());
        positions.insert(id, pos);
        alive_ids.push(id);
    }
    state.retain(|id, _| positions.contains_key(id));
    let los_filter = fnv_phys::Filter {
        no_actors: true,
        no_dynamic: true,
        exclude_layers: fnv_phys::layers::object_ignores().union(fnv_phys::layers::actor_volumes()),
        ..Default::default()
    };
    for id in alive_ids {
        let me = FormId(id);
        if g.ai_off(me) || g.is_out_cold(me) {
            continue;
        }
        let Some(aw) = g
            .awareness
            .get(me)
            .filter(|a| a.state == fnv_game::awareness::State::Combat)
        else {
            continue;
        };
        let Some((target, _)) = aw.combat_target() else {
            continue;
        };
        if target == FormId::PLAYER_REF && (g.toggles.detection_off || g.is_dead(FormId::PLAYER_REF)) {
            continue;
        }
        let Some(&my_pos) = positions.get(&id) else {
            continue;
        };
        let Some(target_pos) = (if target == FormId::PLAYER_REF {
            player.as_deref().map(|p| p.feet)
        } else {
            positions.get(&target.0).copied()
        }) else {
            continue;
        };
        let entry = state.entry(id).or_insert_with(|| {
            // Deterministic stagger so a group of mages casts organically across frames.
            let frac = ((id.wrapping_mul(0x9E37_79B9) >> 24) as f32) / 255.0;
            (frac * NPC_SPELL_COOLDOWN_SECS, (id as usize) % 7)
        });
        entry.0 -= dt;
        if entry.0 > 0.0 {
            continue;
        }
        let Some(raw_base) = sim
            .world
            .peek(me)
            .map(|s| s.base)
            .or_else(|| sim.refs.get(me).map(|r| r.base))
        else {
            continue;
        };
        let (seed, at) = sim.pick(g, me);
        let effective_base = g
            .runtime_template_source(raw_base, seed, at, |d| d.template_spells)
            .map_or(raw_base, |(src, _)| src);
        let base_spells = g.base_spell_list(effective_base);
        let extra = g.extra.get(&me);
        let extra_spells = extra.map_or(&[][..], |e| e.spells.as_slice());
        let removed_spells = extra.map_or(&[][..], |e| e.removed_spells.as_slice());
        let mut offensive = Vec::new();
        for &sid in base_spells.iter().chain(extra_spells) {
            if removed_spells.contains(&sid) {
                continue;
            }
            if let Some(sp) = data.spells.get(&sid) {
                if is_npc_offensive_target_spell(sp, &data)
                    && !offensive.iter().any(|s: &&fnv_game::oblivion_magic::SpellDef| s.form_id == sp.form_id)
                {
                    offensive.push(sp);
                }
            }
        }
        if offensive.is_empty() {
            entry.0 = NPC_SPELL_COOLDOWN_SECS;
            continue;
        }
        let chest = [my_pos[0], my_pos[1], my_pos[2] + 92.0];
        let aim = [target_pos[0], target_pos[1], target_pos[2] + 82.0];
        let diff = [aim[0] - chest[0], aim[1] - chest[1], aim[2] - chest[2]];
        let dist = (diff[0] * diff[0] + diff[1] * diff[1] + diff[2] * diff[2]).sqrt();
        if !(NPC_SPELL_MIN_RANGE..=NPC_SPELL_MAX_RANGE).contains(&dist) {
            entry.0 = 0.5;
            continue;
        }
        let dir = [diff[0] / dist, diff[1] / dist, diff[2] / dist];
        let start = [
            chest[0] + dir[0] * NPC_SPELL_START_OFFSET,
            chest[1] + dir[1] * NPC_SPELL_START_OFFSET,
            chest[2] + dir[2] * NPC_SPELL_START_OFFSET,
        ];
        if let Some(p) = phys.as_deref_mut() {
            if p.ray(start, dir, (dist - NPC_SPELL_START_OFFSET - 32.0).max(1.0), los_filter.clone())
                .is_some()
            {
                entry.0 = 0.6;
                continue;
            }
        }
        let spell = offensive[entry.1 % offensive.len()];
        entry.1 = entry.1.wrapping_add(1);
        let jitter = ((id.wrapping_add(entry.1 as u32).wrapping_mul(0x045D_9F3B)) & 0xFF) as f32 / 255.0;
        entry.0 = NPC_SPELL_COOLDOWN_SECS + jitter * 1.1;
        let (launched, events) = launch_actor_spell_projectile(
            &mut runtime,
            me,
            spell,
            start,
            dir,
            1.0,
            spell.cost as f32,
        );
        if launched > 0 {
            for req in events.cast_requests {
                cast_reqs.write(req);
            }
            for sp in events.projectile_spawns {
                proj_spawns.write(sp);
            }
            for sfx in events.sfx_requests {
                sfx_out.write(sfx);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn consume_projectile_spawns(
    mut commands: Commands,
    mut spawns: MessageReader<OblivionMagicProjectileSpawn>,
    mut models: ModelCtx,
    mut active: ResMut<ActiveOblivionProjectiles>,
    world_root: Query<Entity, With<WorldRoot>>,
    mut stats: ResMut<OblivionMagicRenderStats>,
) {
    let root = world_root.iter().next();
    let in_world_root = root.is_some();
    for msg in spawns.read() {
        let rot = if in_world_root {
            projectile_rotation_game(msg.velocity)
        } else {
            projectile_rotation_bevy(msg.velocity)
        };
        let place = if in_world_root {
            Transform {
                translation: Vec3::from_array(msg.origin),
                rotation: rot,
                scale: Vec3::ONE,
            }
        } else {
            Transform {
                translation: space::to_bevy(msg.origin),
                rotation: rot,
                scale: Vec3::ONE,
            }
        };

        let rgb = school_light_color(msg.school, Some(msg.effect_sig));
        let entity = if !msg.nif_path.is_empty() {
            if let Some(pm) = models.model(&msg.nif_path) {
                if pm.particles {
                    if let Some(pp) = models.particles(&msg.nif_path) {
                        let summary: Vec<String> = pp
                            .systems
                            .iter()
                            .map(|d| {
                                let seq_names: Vec<&str> =
                                    d.sequences.iter().map(|s| s.sequence.as_str()).collect();
                                let matched = OBLIVION_PROJECTILE_SEQUENCES
                                    .iter()
                                    .find_map(|want| d.sequence(want))
                                    .map_or("default", |s| s.sequence.as_str());
                                let rate = OBLIVION_PROJECTILE_SEQUENCES
                                    .iter()
                                    .find_map(|want| d.sequence(want))
                                    .map_or(d.rate, |s| s.rate_at(0.0));
                                format!(
                                    "{}(max={},rate={:.1},seq={},avail=[{}])",
                                    d.name,
                                    d.max,
                                    rate,
                                    matched,
                                    seq_names.join(",")
                                )
                            })
                            .collect();
                        crate::__nvf_fast_log_info!(
                            "oblivion magic render: projectile particles {} -> {} system(s) [{}]{}",
                            msg.nif_path,
                            pp.systems.len(),
                            summary.join("; "),
                            if pp.unread.is_empty() {
                                String::new()
                            } else {
                                format!(" unread=[{}]", pp.unread.join(","))
                            }
                        );
                    }
                }
                crate::__nvf_fast_log_info!(
                    "oblivion magic render: spawned projectile NIF {} (id={}, particles={}, shapes={})",
                    msg.nif_path,
                    msg.projectile_id,
                    pm.particles,
                    pm.shapes.len()
                );
                spawn_prepared_model(
                    &mut commands,
                    root,
                    &pm,
                    place,
                    Some(&msg.nif_path),
                    Some(OBLIVION_PROJECTILE_SEQUENCES),
                    PROJECTILE_PREWARM_SECS,
                    true,
                    Some(&mut models.materials),
                    Some(rgb),
                )
            } else {
                let mut ec = commands.spawn((place, Visibility::Inherited));
                if let Some(r) = root {
                    ec.insert(ChildOf(r));
                }
                ec.id()
            }
        } else {
            let mut ec = commands.spawn((place, Visibility::Inherited));
            if let Some(r) = root {
                ec.insert(ChildOf(r));
            }
            ec.id()
        };

        let (brightness, range) = projectile_light_params(msg.school, msg.area_radius);
        let intensity = crate::lights::lumens(brightness, crate::sky::light_unit());
        commands.entity(entity).insert(OblivionMagicProjectileEntity).with_child((
            PointLight {
                color: crate::lights::display_color(rgb),
                intensity,
                range,
                shadow_maps_enabled: false,
                ..default()
            },
            Transform::IDENTITY,
        ));

        if let Some(evicted) = active.push(ActiveProjectileEntry {
            projectile_id: msg.projectile_id,
            spell_id: msg.spell_id,
            entity,
            position: msg.origin,
            velocity: msg.velocity,
            age_secs: 0.0,
            in_world_root,
        }) {
            commands.entity(evicted).try_despawn();
        }
        stats.projectiles_spawned = stats.projectiles_spawned.saturating_add(1);
    }
}

#[allow(clippy::too_many_arguments)]
fn consume_impact_events(
    mut commands: Commands,
    mut impacts: MessageReader<OblivionMagicImpactEvent>,
    mut models: ModelCtx,
    mut active: ResMut<ActiveOblivionProjectiles>,
    world_root: Query<Entity, With<WorldRoot>>,
    mut stats: ResMut<OblivionMagicRenderStats>,
) {
    let root = world_root.iter().next();
    for msg in impacts.read() {
        if let Some(proj) = active.take_matching(msg.spell_id, msg.position) {
            commands.entity(proj.entity).try_despawn();
        }

        if !msg.nif_path.is_empty() {
            if let Some(pm) = models.model(&msg.nif_path) {
                let place = place_transform(msg.position, Quat::IDENTITY, root.is_some());
                let flash_e = spawn_prepared_model(
                    &mut commands,
                    root,
                    &pm,
                    place,
                    Some(&msg.nif_path),
                    Some(OBLIVION_IMPACT_SEQUENCES),
                    IMPACT_PREWARM_SECS,
                    false,
                    None,
                    None,
                );
                commands.entity(flash_e).insert(MagicFlash {
                    remaining_secs: IMPACT_FLASH_DURATION_SECS,
                });
            }
        }

        spawn_light_pulse(
            &mut commands,
            root,
            msg.position,
            school_light_color(msg.school, Some(msg.effect_sig)),
            school_brightness(msg.school) * 1.4,
            360.0,
            IMPACT_FLASH_DURATION_SECS,
        );
        stats.impacts_rendered = stats.impacts_rendered.saturating_add(1);
    }
}

fn load_bound_clip(
    ctx: &mut ActorCtx<'_, '_>,
    skel: &nvf_assets::actor::PreparedSkeleton,
    path: Option<&str>,
) -> Option<(Arc<BoundClip>, f32)> {
    let clip = ctx.clip(path?)?;
    let dur = (clip.length() / clip.frequency.max(1e-6)).max(0.15);
    Some((Arc::new(bind_clip(skel, clip)), dur))
}

/// Restores live visual presentation (summon actor & bone-attached bound gear)
/// after loading a save whose `OblivionMagicRuntime::state` still carries an active
/// summon or bound item whose 3D entities were discarded across save/load.
#[allow(clippy::too_many_arguments)]
fn restore_magic_presentation_on_load(
    mut runtime: Option<ResMut<OblivionMagicRuntime>>,
    active_summons: Res<ActiveOblivionSummons>,
    active_bound: Res<ActiveOblivionBoundGear>,
    game_data: Option<Res<nvf_assets::GameData>>,
    mut summons_out: MessageWriter<OblivionSummonSpawnRequest>,
    mut bound_out: MessageWriter<OblivionBoundEquipRequest>,
) {
    let Some(rt) = runtime.as_deref_mut() else {
        return;
    };
    let caster = FormId::PLAYER_REF;
    let needs_summon = rt.state.active_summon.is_some_and(|sum| {
        sum.remaining_secs > 0.0
            && !active_summons
                .entries
                .contains_key(&(caster, sum.source_spell, sum.creature_id))
    });
    let needs_bound = rt.state.bound_items.iter().any(|(&slot, bound)| {
        bound.remaining_secs > 0.0 && !active_bound.entries.contains_key(&(caster, slot))
    });
    if !needs_summon && !needs_bound {
        return;
    }
    let rt_ref = &mut *rt;
    let Some(data) = rt_ref.data.as_ref() else {
        return;
    };
    let vfs = game_data.as_deref().map(|gd| gd.vfs.as_ref());

    if needs_summon {
        if let Some(sum) = rt_ref.state.active_summon {
            if let Some(sref) = data.summon_targets.values().find(|t| t.form_id == sum.creature_id) {
                let anim_folder =
                    nvf_oblivion::oblivion_magic::resolve_summon_anim_folder(sum.target_kind, &sref.model_path);
                let kf_clips = vfs
                    .map(|v| nvf_oblivion::oblivion_magic::scan_creature_kf_clips(v, &anim_folder))
                    .unwrap_or_default();
                rt_ref.active_summon = Some(nvf_oblivion::oblivion_magic::OblivionSummonInstance {
                    caster,
                    source_spell: sum.source_spell,
                    target_kind: sum.target_kind,
                    target_form_id: sum.creature_id,
                    target_edid: sref.edid.clone(),
                    nif_path: sref.model_path.clone(),
                    anim_folder: anim_folder.clone(),
                    kf_clips: kf_clips.clone(),
                    remaining_secs: sum.remaining_secs,
                    allied_to_caster: true,
                });
                summons_out.write(OblivionSummonSpawnRequest {
                    cast_id: 0,
                    caster,
                    source_spell: sum.source_spell,
                    target_kind: sum.target_kind,
                    target_form_id: sum.creature_id,
                    target_edid: sref.edid.clone(),
                    nif_path: sref.model_path.clone(),
                    anim_folder,
                    kf_clips,
                    allied_to_caster: true,
                    duration_secs: sum.remaining_secs,
                });
            }
        }
    }

    if needs_bound {
        for (&slot, bound) in &rt_ref.state.bound_items {
            if bound.remaining_secs <= 0.0 {
                continue;
            }
            let key: BoundGearKey = (caster, slot);
            if active_bound.entries.contains_key(&key) {
                continue;
            }
            if let Some(bdef) = data.bound_items.values().find(|b| b.form_id == bound.item_id) {
                rt_ref.equipped_bound_nifs.insert(slot, bdef.model_paths.clone());
                bound_out.write(OblivionBoundEquipRequest {
                    caster,
                    source_spell: bound.source_spell,
                    slot,
                    item_form_id: bound.item_id,
                    item_edid: bdef.edid.clone(),
                    nif_paths: bdef.model_paths.clone(),
                    duration_secs: bound.remaining_secs,
                });
            }
        }
    }
}

/// M4: Spawns real animated `CREA`/`NPC_` summons equipped with [`ActiveSummonAi`]
/// (follows player, engages hostile living actors, attacks via `ActorStrike`, and
/// despawns cleanly with Conjuration flash on timer expiry!).
#[allow(clippy::too_many_arguments)]
fn consume_summon_spawns(
    mut commands: Commands,
    mut spawns: MessageReader<OblivionSummonSpawnRequest>,
    mut active: ResMut<ActiveOblivionSummons>,
    actor_world: Option<Res<ActorWorld>>,
    mut actor_parts: Option<ResMut<ActorParts>>,
    mut models: ModelCtx,
    player: Option<Res<Player>>,
    sim: Option<Res<SimState>>,
    world_root: Query<Entity, With<WorldRoot>>,
    mut stats: ResMut<OblivionMagicRenderStats>,
    mut spawned_out: MessageWriter<OblivionSummonSpawned>,
) {
    let root = world_root.iter().next();
    let in_world_root = root.is_some();
    let mut seen_keys = std::collections::BTreeSet::<SummonKey>::new();
    for msg in spawns.read() {
        let key: SummonKey = (msg.caster, msg.source_spell, msg.target_form_id);
        if !seen_keys.insert(key) {
            continue;
        }
        let Some((caster_feet, caster_heading)) = (if msg.caster == FormId::PLAYER_REF {
            player.as_deref().map(|p| (p.feet, p.heading))
        } else {
            sim.as_deref()
                .and_then(|s| s.world.peek(msg.caster))
                .map(|r| (r.pos, r.rot[2]))
        }) else {
            warn!(
                "oblivion magic render: skipping summon {} (caster 0x{:08X} pose unavailable)",
                msg.target_edid,
                msg.caster.0
            );
            continue;
        };
        if let Some(prev) = active.remove(&key) {
            commands.entity(prev).try_despawn();
        }
        let spawn_pos = summon_spawn_position(caster_feet, caster_heading);
        let heading = caster_heading + std::f32::consts::PI;
        let rot = Quat::from_rotation_z(-heading);
        let place = place_transform(spawn_pos, rot, in_world_root);
        crate::__nvf_fast_log_info!(
            "oblivion magic render: spawned summon {} NIF {} (clips={})",
            msg.target_edid,
            msg.nif_path,
            msg.kf_clips.len()
        );

        let mut spawned_entity: Option<Entity> = None;
        let mut rig_scale = 1.0f32;
        let mut idle_clip = None;
        let mut walk_clip = None;
        let mut attack_clip = None;

        let idle_path = pick_clip_by_keyword(&msg.kf_clips, &msg.anim_folder, &msg.nif_path, "idle");
        let walk_path = pick_clip_by_keyword(&msg.kf_clips, &msg.anim_folder, &msg.nif_path, "forward")
            .or_else(|| pick_clip_by_keyword(&msg.kf_clips, &msg.anim_folder, &msg.nif_path, "walk"));
        let attack_path = pick_clip_by_keyword(&msg.kf_clips, &msg.anim_folder, &msg.nif_path, "attack");

        if let (Some(aw), Some(parts)) = (actor_world.as_deref(), actor_parts.as_deref_mut()) {
            let mut ctx = ActorCtx { cache: parts, models: &mut models };
            if msg.target_kind == SummonTargetKind::Npc {
                if let Ok(app) = aw.resolve(msg.target_form_id.0, msg.target_form_id.0) {
                    if let Some(skel) = ctx.skeleton(&app.skeleton) {
                        let mut astats = ActorStats::default();
                        let (_, uses): (Vec<usize>, Vec<PartUse>) =
                            part_uses(&app, aw, &mut ctx, &mut astats).into_iter().unzip();
                        rig_scale = ((app.race_height * app.height) as f32).max(0.1);
                        let mut scaled_place = place;
                        scaled_place.scale = Vec3::splat(rig_scale);
                        let parent_e = root.unwrap_or_else(|| {
                            commands.spawn((Transform::IDENTITY, Visibility::Inherited)).id()
                        });
                        let spawned = spawn_actor(&mut commands, parent_e, scaled_place, &skel, &uses);
                        idle_clip = load_bound_clip(&mut ctx, &skel, idle_path.as_deref());
                        walk_clip = load_bound_clip(&mut ctx, &skel, walk_path.as_deref());
                        attack_clip = load_bound_clip(&mut ctx, &skel, attack_path.as_deref());
                        if let Some((ref clip, _)) = idle_clip {
                            let mut bp = blend_player(&spawned, &skel);
                            bp.layers[0] = Some(Layer { clip: clip.clone(), phase: 0.0, weight: 1.0 });
                            commands.entity(spawned.root).insert(bp);
                        }
                        spawned_entity = Some(spawned.root);
                    }
                }
            } else if let Ok(c) = aw.resolve_creature(msg.target_form_id.0, msg.target_form_id.0) {
                if let Some(skel) = ctx.skeleton(&c.skeleton) {
                    let mut uses = Vec::with_capacity(c.parts.len());
                    for p in &c.parts {
                        if let Some(part) = ctx.part(&p.model) {
                            let materials = part.shapes.iter().map(|s| s.material.clone()).collect();
                            let meshes = vec![None; part.shapes.len()];
                            uses.push(PartUse {
                                meshes,
                                part,
                                materials,
                                layers: Vec::new(),
                                hidden_shapes: Vec::new(),
                                by_ancestor: true,
                                no_shadow: false,
                                allow_partial_skin: false,
                                hidden_indices: Vec::new(),
                                shaped: Vec::new(),
                            });
                        }
                    }
                    rig_scale = (c.base_scale as f32).max(0.1);
                    let mut scaled_place = place;
                    scaled_place.scale = Vec3::splat(rig_scale);
                    let parent_e = root.unwrap_or_else(|| {
                        commands.spawn((Transform::IDENTITY, Visibility::Inherited)).id()
                    });
                    let spawned = spawn_actor(&mut commands, parent_e, scaled_place, &skel, &uses);
                    idle_clip = load_bound_clip(&mut ctx, &skel, idle_path.as_deref());
                    walk_clip = load_bound_clip(&mut ctx, &skel, walk_path.as_deref());
                    attack_clip = load_bound_clip(&mut ctx, &skel, attack_path.as_deref());
                    if let Some((ref clip, _)) = idle_clip {
                        let mut bp = blend_player(&spawned, &skel);
                        bp.layers[0] = Some(Layer { clip: clip.clone(), phase: 0.0, weight: 1.0 });
                        commands.entity(spawned.root).insert(bp);
                    }
                    spawned_entity = Some(spawned.root);
                }
            }
        }

        let entity = if let Some(e) = spawned_entity {
            e
        } else if !msg.nif_path.is_empty() {
            if let Some(pm) = models.model(&msg.nif_path) {
                spawn_prepared_model(&mut commands, root, &pm, place, Some(&msg.nif_path), None, 0.0, false, None, None)
            } else {
                let mut ec = commands.spawn((place, Visibility::Inherited));
                if let Some(r) = root {
                    ec.insert(ChildOf(r));
                }
                ec.id()
            }
        } else {
            let mut ec = commands.spawn((place, Visibility::Inherited));
            if let Some(r) = root {
                ec.insert(ChildOf(r));
            }
            ec.id()
        };

        let dur = msg.duration_secs.max(1.0);
        commands.entity(entity).insert((
            Name::new(format!("Summon {}", msg.target_edid)),
            ActiveSummonAi {
                key,
                caster: msg.caster,
                source_spell: msg.source_spell,
                target_form_id: msg.target_form_id,
                position: spawn_pos,
                heading,
                scale: rig_scale,
                remaining_secs: dur,
                attack_cooldown: 0.25,
                attack_damage: 14.0,
                in_world_root,
                idle_clip,
                walk_clip,
                attack_clip,
                active_mode: 0,
                attack_anim_secs: 0.0,
            },
        ));
        spawn_light_pulse(
            &mut commands,
            root,
            spawn_pos,
            school_light_color(MagicSchool::Conjuration, None),
            school_brightness(MagicSchool::Conjuration) * 1.5,
            380.0,
            SUMMON_BURST_DURATION_SECS,
        );

        active.insert(key, ActiveSummonEntry { entity, remaining_secs: dur });
        stats.summons_spawned = stats.summons_spawned.saturating_add(1);
        spawned_out.write(OblivionSummonSpawned {
            cast_id: msg.cast_id,
            caster: msg.caster,
            spell_id: msg.source_spell,
            creature_id: msg.target_form_id,
            summon_ref: None,
            spawn_pos: Vec3::from(spawn_pos),
        });
    }
}

fn consume_summon_despawns(
    mut commands: Commands,
    mut despawns: MessageReader<OblivionSummonDespawnRequest>,
    mut active: ResMut<ActiveOblivionSummons>,
    mut stats: ResMut<OblivionMagicRenderStats>,
) {
    for msg in despawns.read() {
        let key: SummonKey = (msg.caster, msg.source_spell, msg.target_form_id);
        let entities = active
            .remove(&key)
            .map(|e| vec![e])
            .unwrap_or_else(|| active.remove_by_spell(msg.caster, msg.source_spell));
        for e in entities {
            commands.entity(e).try_despawn();
            stats.summons_despawned = stats.summons_despawned.saturating_add(1);
        }
    }
}

/// M4: Attaches Bound Gear NIFs directly onto real player skeleton bones (`Weapon`/`Bip01 R Hand`,
/// `Shield`/`Bip01 L Forearm`, `Bip01 Head`/`Bip01 Spine2`/`Bip01 Pelvis`) instead of floating
/// disconnected 24u in front of the camera!
#[allow(clippy::too_many_arguments)]
fn consume_bound_equips(
    mut commands: Commands,
    mut equips: MessageReader<OblivionBoundEquipRequest>,
    mut active: ResMut<ActiveOblivionBoundGear>,
    mut models: ModelCtx,
    player_body: Option<Res<PlayerBody>>,
    player: Option<Res<Player>>,
    control: Option<Res<PlayerControl>>,
    world_root: Query<Entity, With<WorldRoot>>,
    mut stats: ResMut<OblivionMagicRenderStats>,
) {
    let root = world_root.iter().next();
    let in_world_root = root.is_some();
    let first_person = control.as_deref().is_none_or(|c| c.pov == Pov::First);

    for msg in equips.read() {
        let key: BoundGearKey = (msg.caster, msg.slot);
        for prev in active.remove(&key) {
            commands.entity(prev).try_despawn();
        }

        let bone_candidates = bound_slot_bone_candidates(msg.slot);
        let prefer_fp = first_person && matches!(msg.slot, BoundSlot::Weapon | BoundSlot::Shield);
        let attach_bone = player_body
            .as_deref()
            .and_then(|pb| pb.oblivion_attach_bone(bone_candidates, prefer_fp));

        let mut spawned = Vec::new();
        for nif in &msg.nif_paths {
            if nif.is_empty() {
                continue;
            }
            let Some(pm) = models.model(nif) else {
                continue;
            };
            let entity = if let Some(bone_e) = attach_bone {
                let e = spawn_prepared_model(&mut commands, Some(bone_e), &pm, Transform::IDENTITY, Some(nif), None, 0.0, false, None, None);
                commands.entity(e).insert(Name::new(format!("Bound {}", msg.item_edid)));
                e
            } else {
                // Only fall back to world-anchored follow if PlayerBody skeleton isn't spawned yet.
                let place = player.as_deref().map_or(Transform::IDENTITY, |p| {
                    place_transform(p.feet, Quat::from_rotation_z(-p.heading), in_world_root)
                });
                let e = spawn_prepared_model(&mut commands, root, &pm, place, Some(nif), None, 0.0, false, None, None);
                commands.entity(e).insert((
                    Name::new(format!("Bound {}", msg.item_edid)),
                    BoundGearFallbackVisual { slot: msg.slot, in_world_root },
                ));
                e
            };
            commands.entity(entity).with_child((
                PointLight {
                    color: crate::lights::display_color(school_light_color(MagicSchool::Conjuration, None)),
                    intensity: crate::lights::lumens(0.55, crate::sky::light_unit()),
                    range: 140.0,
                    shadow_maps_enabled: false,
                    ..default()
                },
                Transform::IDENTITY,
            ));
            spawned.push(entity);
        }

        active.insert(
            key,
            ActiveBoundGearEntry {
                entities: spawned,
                remaining_secs: msg.duration_secs.max(1.0),
            },
        );
        stats.bound_equipped = stats.bound_equipped.saturating_add(1);
    }
}

fn consume_bound_expires(
    mut commands: Commands,
    mut expires: MessageReader<OblivionBoundExpireRequest>,
    mut active: ResMut<ActiveOblivionBoundGear>,
    mut stats: ResMut<OblivionMagicRenderStats>,
) {
    for msg in expires.read() {
        let key: BoundGearKey = (msg.caster, msg.slot);
        for entity in active.remove(&key) {
            commands.entity(entity).try_despawn();
        }
        stats.bound_expired = stats.bound_expired.saturating_add(1);
    }
}

fn consume_magic_sfx_requests(
    mut requests: MessageReader<OblivionMagicSfxRequest>,
    mut path_sounds: MessageWriter<PlaySoundPath>,
    mut stats: ResMut<OblivionMagicRenderStats>,
) {
    for msg in requests.read() {
        if msg.path.trim().is_empty() {
            continue;
        }
        path_sounds.write(PlaySoundPath {
            path: msg.path.clone(),
            at: msg.at,
        });
        stats.sfx_forwarded = stats.sfx_forwarded.saturating_add(1);
    }
}

fn collect_descendant_entities(root: Entity, children_q: &Query<&Children>, out: &mut Vec<Entity>) {
    let mut stack = vec![root];
    while let Some(curr) = stack.pop() {
        out.push(curr);
        if let Ok(children) = children_q.get(curr) {
            for child in children.iter() {
                stack.push(child);
            }
        }
    }
}

type ShaderColors = ([u8; 4], [u8; 4]);
type ImpactTints = std::collections::BTreeMap<FormId, (f32, ShaderColors)>;

#[derive(Clone, Copy, Default, PartialEq)]
struct ActorVisual {
    shader: Option<ShaderColors>,
    impact: Option<ShaderColors>,
    alpha: Option<f32>,
}

struct AppliedVisual {
    original: Handle<NifMaterial>,
    displayed: Handle<NifMaterial>,
    visual: ActorVisual,
    seen: bool,
}

// Compose all three writers from the same original. Stopping a persistent shader
// during a hit flash must neither cancel the flash nor resurrect the shader later.
#[allow(clippy::too_many_arguments)]
fn consume_efsh_requests(
    time: Res<Time>,
    mut requests: MessageReader<OblivionEfshVisualRequest>,
    script: Option<Res<ScriptState>>,
    magic: Option<Res<OblivionMagicRuntime>>,
    body: Option<Res<PlayerBody>>,
    rigs: Query<(Entity, &ActorRig)>,
    children: Query<&Children>,
    mut handles: Query<&mut MeshMaterial3d<NifMaterial>>,
    materials: Option<ResMut<Assets<NifMaterial>>>,
    mut stats: ResMut<OblivionMagicRenderStats>,
    mut impacts: Local<ImpactTints>,
    mut applied: Local<std::collections::HashMap<Entity, AppliedVisual>>,
) {
    impacts.retain(|_, (left, _)| {
        *left -= time.delta_secs();
        *left > 0.0
    });
    for msg in requests.read() {
        impacts.insert(msg.target, (msg.duration_secs.max(0.1), (msg.fill_color, msg.edge_color)));
        stats.efsh_applied = stats.efsh_applied.saturating_add(1);
    }
    let Some(mut mats) = materials else { return };
    let mut wanted = std::collections::BTreeMap::<FormId, ActorVisual>::new();
    for (&target, &(_, colors)) in impacts.iter() {
        wanted.entry(target).or_default().impact = Some(colors);
    }
    if let Some(rt) = script.as_deref().and_then(|s| s.rt.as_ref()) {
        let state = &rt.game.oblivion_scripts;
        if let Some(data) = magic.as_deref().and_then(|m| m.data.as_ref()) {
            for (&target, shader) in &state.active_magic_shaders {
                if let Some(def) = data.effect_shaders.get(shader) {
                    wanted.entry(target).or_default().shader = Some((def.fill_color, def.edge_color));
                }
            }
        }
        for (&target, &bits) in &state.actor_refraction_bits {
            let strength = f32::from_bits(bits);
            if strength.is_finite() && strength > 0.0 {
                wanted.entry(target).or_default().alpha = Some(1.0 - 0.92 * strength.min(1.0));
            }
        }
    }
    if let Some(m) = magic.as_deref() {
        if m.state.invisible || m.state.chameleon > 0.0 {
            let alpha = if m.state.invisible { 0.14 } else {
                (1.0 - m.state.chameleon * 0.0085).clamp(0.15, 0.95)
            };
            let player = wanted.entry(FormId::PLAYER_REF).or_default();
            player.alpha = Some(alpha.min(player.alpha.unwrap_or(1.0)));
        }
    }
    if wanted.is_empty() && applied.is_empty() {
        return;
    }
    let mut descendants = Vec::new();
    let mut visit = |root, visual: ActorVisual| {
        collect_descendant_entities(root, &children, &mut descendants);
        for entity in descendants.drain(..) {
            let Ok(mut handle) = handles.get_mut(entity) else { continue };
            let mut original = handle.0.clone();
            if let Some(prev) = applied.get_mut(&entity) {
                if prev.displayed == handle.0 {
                    if prev.visual == visual {
                        prev.seen = true;
                        continue;
                    }
                    original = prev.original.clone();
                }
            }
            let Some(mut material) = mats.get(&original).cloned() else { continue };
            for (fill, edge) in [visual.shader, visual.impact].into_iter().flatten() {
                material = efsh_tinted_material(&material, fill, edge);
            }
            if let Some(alpha) = visual.alpha {
                material = stealth_cloak_material(&material, alpha);
            }
            handle.0 = mats.add(material);
            if visual.impact.is_some() { stats.impact_material_updates += 1; }
            applied.insert(entity, AppliedVisual {
                original, displayed: handle.0.clone(), visual, seen: true,
            });
        }
    };
    if let (Some(pb), Some(&visual)) = (body.as_deref(), wanted.get(&FormId::PLAYER_REF)) {
        for root in pb.oblivion_rig_roots() {
            visit(root, visual);
        }
    }
    for (entity, rig) in &rigs {
        if let Some(&visual) = wanted.get(&FormId(rig.reference)) {
            visit(entity, visual);
        }
    }
    applied.retain(|&entity, prev| {
        if std::mem::take(&mut prev.seen) {
            return true;
        }
        if let Ok(mut handle) = handles.get_mut(entity) {
            if handle.0 == prev.displayed {
                handle.0 = prev.original.clone();
            }
        }
        false
    });
}

fn step_rendered_projectiles(
    mut commands: Commands,
    time: Res<Time>,
    mut active: ResMut<ActiveOblivionProjectiles>,
    mut transforms: Query<&mut Transform, With<OblivionMagicProjectileEntity>>,
) {
    let expired = active.step(time.delta_secs());
    for e in expired {
        commands.entity(e).try_despawn();
    }
    for entry in &active.entries {
        if let Ok(mut tr) = transforms.get_mut(entry.entity) {
            if entry.in_world_root {
                tr.translation = Vec3::from_array(entry.position);
                tr.rotation = projectile_rotation_game(entry.velocity);
            } else {
                tr.translation = space::to_bevy(entry.position);
                tr.rotation = projectile_rotation_bevy(entry.velocity);
            }
        }
    }
}

fn step_magic_flashes_and_lights(
    mut commands: Commands,
    time: Res<Time>,
    mut flashes: Query<(Entity, &mut MagicFlash)>,
    mut pulses: Query<(Entity, &mut MagicLightPulse, &mut PointLight)>,
) {
    let dt = time.delta_secs();
    for (e, mut flash) in &mut flashes {
        flash.remaining_secs -= dt;
        if flash.remaining_secs <= 0.0 {
            commands.entity(e).try_despawn();
        }
    }
    for (e, mut pulse, mut light) in &mut pulses {
        pulse.age_secs += dt;
        if pulse.age_secs >= pulse.duration_secs {
            commands.entity(e).try_despawn();
        } else {
            let frac = 1.0 - (pulse.age_secs / pulse.duration_secs).clamp(0.0, 1.0);
            light.intensity = pulse.full_intensity * frac * frac;
        }
    }
}

/// M4: Live AI follower & combatant loop for Conjured Summons.
///
/// Ticks expiration timers, follows the player smoothly along ground terrain, engages
/// nearby living hostiles within [`SUMMON_AGGRO_RADIUS`], emits real [`ActorStrike`]
/// attacks (`1.0×` difficulty-exempt per `GAP-03`), and swaps idle/walk/attack `.kf` clips!
#[allow(clippy::too_many_arguments)]
fn step_live_summon_ai(
    mut commands: Commands,
    time: Res<Time>,
    player: Option<Res<Player>>,
    hitvols: Option<Res<HitVolumes>>,
    ai_sys: Option<Res<OblivionAiSystemState>>,
    mut phys: Option<ResMut<PhysState>>,
    mut active: ResMut<ActiveOblivionSummons>,
    mut stats: ResMut<OblivionMagicRenderStats>,
    world_root: Query<Entity, With<WorldRoot>>,
    mut summons: Query<(Entity, &mut ActiveSummonAi, Option<&mut BlendPlayer>)>,
    mut transforms: Query<&mut Transform>,
    mut strikes: MessageWriter<ActorStrike>,
    mut scratch: Local<Vec<(usize, Transform)>>,
) {
    let dt = time.delta_secs();
    if dt <= 0.0 || !dt.is_finite() {
        return;
    }
    let root = world_root.iter().next();
    let player_feet = player.as_deref().map(|p| p.feet);

    for (entity, mut ai, mut blend) in &mut summons {
        ai.remaining_secs -= dt;
        if ai.remaining_secs <= 0.0 {
            active.remove(&ai.key);
            spawn_light_pulse(
                &mut commands,
                root,
                ai.position,
                school_light_color(MagicSchool::Conjuration, None),
                school_brightness(MagicSchool::Conjuration),
                260.0,
                0.5,
            );
            commands.entity(entity).try_despawn();
            stats.summons_despawned = stats.summons_despawned.saturating_add(1);
            continue;
        }
        ai.attack_cooldown = (ai.attack_cooldown - dt).max(0.0);
        ai.attack_anim_secs = (ai.attack_anim_secs - dt).max(0.0);

        // P1-08: Restrict summon targeting strictly to actively hostile actors
        // (never followers, friendly NPCs, or non-hostile neutral guards).
        let nearest_enemy = hitvols.as_deref().and_then(|hv| {
            hv.living
                .iter()
                .filter(|&&(fid, _)| fid != FormId::PLAYER_REF.0 && fid != ai.caster.0 && fid != ai.target_form_id.0)
                .filter(|&&(fid, _)| {
                    ai_sys.as_deref().is_some_and(|sys| {
                        sys.npcs.get(&FormId(fid)).is_some_and(|n| {
                            n.escort_target != Some(FormId::PLAYER_REF)
                                && (n.current_disposition == nvf_oblivion::ai::OblivionCombatDisposition::Hostile
                                    || n.provoked)
                        })
                    })
                })
                .map(|&(fid, feet)| (fid, feet, dist_sq(ai.position, feet)))
                .filter(|&(_, _, d2)| d2 <= SUMMON_AGGRO_RADIUS * SUMMON_AGGRO_RADIUS)
                .min_by(|a, b| a.2.partial_cmp(&b.2).unwrap_or(std::cmp::Ordering::Equal))
        });

        let mut want_mode = 0u8; // 0=idle, 1=walk, 2=attack
        if let Some((enemy_fid, enemy_feet, d2)) = nearest_enemy {
            let dist = d2.sqrt();
            let dx = enemy_feet[0] - ai.position[0];
            let dy = enemy_feet[1] - ai.position[1];
            if dx * dx + dy * dy > 1e-4 {
                ai.heading = dx.atan2(dy);
            }
            if dist <= SUMMON_MELEE_REACH {
                if ai.attack_cooldown <= 0.0 {
                    ai.attack_cooldown = SUMMON_ATTACK_COOLDOWN_SECS;
                    ai.attack_anim_secs = 0.65;
                    let dir = [dx / dist.max(1e-4), dy / dist.max(1e-4), 0.0];
                    strikes.write(ActorStrike {
                        attacker: ai.target_form_id,
                        target: FormId(enemy_fid),
                        weapon: Some(ai.source_spell),
                        creature_damage: Some(ai.attack_damage),
                        anim: None,
                        point: [enemy_feet[0], enemy_feet[1], enemy_feet[2] + 64.0],
                        dir,
                    });
                }
                want_mode = 2;
            } else {
                let step = (SUMMON_MOVE_SPEED * dt).min(dist - SUMMON_MELEE_REACH * 0.85).max(0.0);
                ai.position[0] += (dx / dist) * step;
                ai.position[1] += (dy / dist) * step;
                want_mode = 1;
            }
        } else if let Some(pf) = player_feet {
            let dx = pf[0] - ai.position[0];
            let dy = pf[1] - ai.position[1];
            let dist = (dx * dx + dy * dy).sqrt();
            if dist > SUMMON_FOLLOW_DISTANCE {
                ai.heading = dx.atan2(dy);
                let step = (SUMMON_MOVE_SPEED * dt).min(dist - SUMMON_FOLLOW_DISTANCE * 0.85).max(0.0);
                ai.position[0] += (dx / dist) * step;
                ai.position[1] += (dy / dist) * step;
                want_mode = 1;
            }
        }

        // Ground height snap via `PhysState::ground_below` (or fallback to player Z).
        if let Some(hit) = phys
            .as_deref_mut()
            .and_then(|p| p.ground_below(ai.position, 96.0, 256.0))
        {
            ai.position[2] = hit.point[2];
        } else if let Some(pf) = player_feet {
            ai.position[2] = pf[2];
        }

        if ai.attack_anim_secs > 0.0 {
            want_mode = 2;
        }

        // Update root transform.
        if let Ok(mut tr) = transforms.get_mut(entity) {
            let mut next_tr = place_transform(
                ai.position,
                Quat::from_rotation_z(-ai.heading),
                ai.in_world_root,
            );
            next_tr.scale = Vec3::splat(ai.scale);
            *tr = next_tr;
        }

        // Drive `.kf` animation blending (idle / walk / attack).
        if let Some(ref mut bp) = blend {
            let clip_pair = match want_mode {
                2 => ai.attack_clip.as_ref().or(ai.idle_clip.as_ref()),
                1 => ai.walk_clip.as_ref().or(ai.idle_clip.as_ref()),
                _ => ai.idle_clip.as_ref(),
            }
            .map(|(clip, dur)| (Arc::clone(clip), *dur));
            if let Some((clip, dur)) = clip_pair {
                if ai.active_mode != want_mode || bp.layers[0].is_none() {
                    ai.active_mode = want_mode;
                    bp.layers[0] = Some(Layer { clip, phase: 0.0, weight: 1.0 });
                } else if let Some(layer) = bp.layers[0].as_mut() {
                    layer.phase = (layer.phase + dt / dur.max(0.1)).rem_euclid(1.0);
                }
                bp.pose(&mut scratch, &mut transforms);
            }
        }
    }
}

fn sync_bound_gear_fallback_transforms(
    player: Option<Res<Player>>,
    mut gear: Query<(&BoundGearFallbackVisual, &mut Transform)>,
) {
    let Some(p) = player.as_deref() else { return };
    let eye = p.eye();
    let fwd = p.look_dir();
    let right = [fwd[1], -fwd[0], 0.0];
    for (visual, mut tr) in &mut gear {
        let side = match visual.slot {
            BoundSlot::Weapon => 12.0,
            BoundSlot::Shield => -12.0,
            _ => 0.0,
        };
        let pos = [
            eye[0] + fwd[0] * 18.0 + right[0] * side,
            eye[1] + fwd[1] * 18.0 + right[1] * side,
            eye[2] - 12.0,
        ];
        *tr = place_transform(pos, Quat::from_rotation_z(-p.heading), visual.in_world_root);
    }
}

/// M3: Live Bevy gameplay & visual consumers for core 145 MGEF families:
/// - `Light` (`LGHT`) orbiting `PointLight`
/// - `Night-Eye` (`NEYE`) cool-blue ambient vision light
/// - `Detect Life` (`DTCT`) glowing purple-pink EFSH aura on living/undead/invisible actors in cell
/// - `Invisibility` (`INVI`) / `Chameleon` (`CHML`) non-destructive translucent material alpha fade
/// - `Water Breathing` (`WABR`) -> `OblivionWaterEnvState.has_water_breathing`
/// - `Water Walking` (`WAWA`) -> water surface elevation clamp (dive when looking down + forward)
/// - `Paralyze` (`PARA`) / `MagicAiEvent` (`CALM`/`FRNZ`/`DEMO`/`RALY`/`COCR`/`COHU`/`CHRM`/`TURN`) -> `OblivionAiSystemState` + EFSH
/// - `Telekinesis` (`TELE`) -> `OblivionTelekinesisState`
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn sync_oblivion_mgef_world_effects(
    mut commands: Commands,
    time: Res<Time>,
    (runtime, mut actor_effects, mut water_env, mut ai_sys): (
        Option<Res<OblivionMagicRuntime>>,
        Option<ResMut<OblivionMagicActorEffects>>,
        Option<ResMut<OblivionWaterEnvState>>,
        Option<ResMut<OblivionAiSystemState>>,
    ),
    (mut player, intent, phys, hitvols): (
        Option<ResMut<Player>>,
        Option<Res<MoveIntent>>,
        Option<Res<PhysState>>,
        Option<Res<HitVolumes>>,
    ),
    (mut night_eye, mut spell_light, mut telekinesis): (
        ResMut<OblivionNightEyeState>,
        ResMut<OblivionSpellLightState>,
        ResMut<OblivionTelekinesisState>,
    ),
    (world_root, mut transforms, mut efsh_out): (
        Query<Entity, With<WorldRoot>>,
        Query<&mut Transform>,
        MessageWriter<OblivionEfshVisualRequest>,
    ),
    mut ai_baselines: Local<std::collections::BTreeMap<FormId, (u8, u8, bool, Option<FormId>)>>,
    mut script: Option<ResMut<ScriptState>>,
) {
    let Some(rt) = runtime.as_deref() else {
        return;
    };
    let root = world_root.iter().next();
    let dt = time.delta_secs();

    // 1. Water Breathing (`WABR`) -> OblivionWaterEnvState.
    if let Some(we) = water_env.as_deref_mut() {
        we.has_water_breathing = rt.state.water_breathing;
    }

    // 2. Water Walking (`WAWA`): keep feet on water surface unless looking down + moving forward.
    if rt.state.water_walking {
        if let (Some(p), Some(ph)) = (player.as_deref_mut(), phys.as_deref()) {
            let diving = p.pitch < -0.55 && intent.as_deref().is_some_and(|i| i.forward > 0.25);
            if !diving {
                if let Some(surface_z) = ph.world.water_surface_for(p.feet) {
                    if p.feet[2] < surface_z {
                        p.feet[2] = surface_z;
                    }
                }
            }
        }
    }

    // 3. Telekinesis (`TELE`): expose extended grab reach in game units.
    telekinesis.extra_reach_units = (rt.actor.telekinesis_range.max(0.0)) * UNITS_PER_FOOT;

    // 4. Orbiting `Light` (`LGHT`) PointLight around player.
    let light_radius = rt.actor.light_radius;
    if light_radius > 0.0 {
        spell_light.phase_secs += dt;
        let p_eye = player.as_deref().map_or([0.0; 3], Player::eye);
        let angle = spell_light.phase_secs * 1.4;
        let orb_pos = [
            p_eye[0] + angle.cos() * 34.0,
            p_eye[1] + angle.sin() * 34.0,
            p_eye[2] + 24.0 + (angle * 2.0).sin() * 4.0,
        ];
        let range = (light_radius * UNITS_PER_FOOT).clamp(180.0, 2400.0);
        let intensity = crate::lights::lumens(2.2, crate::sky::light_unit());
        if let Some(e) = spell_light.light_entity {
            if let Ok(mut tr) = transforms.get_mut(e) {
                *tr = place_transform(orb_pos, Quat::IDENTITY, root.is_some());
            }
        } else {
            let mut ec = commands.spawn((
                PointLight {
                    color: crate::lights::display_color([1.0, 0.94, 0.78]),
                    intensity,
                    range,
                    shadow_maps_enabled: false,
                    ..default()
                },
                SpellLamp,
                place_transform(orb_pos, Quat::IDENTITY, root.is_some()),
            ));
            if let Some(r) = root {
                ec.insert(ChildOf(r));
            }
            spell_light.light_entity = Some(ec.id());
        }
    } else if let Some(e) = spell_light.light_entity.take() {
        commands.entity(e).try_despawn();
    }

    // 5. Night-Eye (`NEYE`): cool-blue low-light vision boost around player camera.
    night_eye.active = rt.state.night_eye;
    if rt.state.night_eye {
        let p_eye = player.as_deref().map_or([0.0; 3], Player::eye);
        if let Some(e) = night_eye.light_entity {
            if let Ok(mut tr) = transforms.get_mut(e) {
                *tr = place_transform(p_eye, Quat::IDENTITY, root.is_some());
            }
        } else {
            let mut ec = commands.spawn((
                PointLight {
                    color: crate::lights::display_color([0.36, 0.56, 1.0]),
                    intensity: crate::lights::lumens(1.85, crate::sky::light_unit()),
                    range: 1800.0,
                    shadow_maps_enabled: false,
                    ..default()
                },
                place_transform(p_eye, Quat::IDENTITY, root.is_some()),
            ));
            if let Some(r) = root {
                ec.insert(ChildOf(r));
            }
            night_eye.light_entity = Some(ec.id());
        }
    } else if let Some(e) = night_eye.light_entity.take() {
        commands.entity(e).try_despawn();
    }

    // 7. Detect Life (`DTCT`): glowing purple-pink EFSH aura on living actors within current cell (`GAP-18`).
    if rt.actor.detect_life_radius > 0.0 {
        if let (Some(p), Some(hv)) = (player.as_deref(), hitvols.as_deref()) {
            let max_r = rt.actor.detect_life_radius * UNITS_PER_FOOT;
            let max_r2 = max_r * max_r;
            for &(fid, feet) in &hv.living {
                if dist_sq(p.feet, feet) <= max_r2 {
                    efsh_out.write(OblivionEfshVisualRequest {
                        target: FormId(fid),
                        shader_id: FormId(0x0000_D7C7),
                        usage: nvf_oblivion::oblivion_magic::EfshUsage::Hit,
                        fill_texture: String::new(),
                        edge_texture: String::new(),
                        fill_color: [220, 70, 210, 180],
                        edge_color: [255, 110, 240, 230],
                        duration_secs: 0.4,
                    });
                }
            }
        }
    }

    // 8. Paralyze (`PARA`) & Illusion `MagicAiEvent` (`CALM`/`FRNZ`/`DEMO`/`RALY`/`COCR`/`COHU`/`CHRM`/`TURN`)
    // applied onto `OblivionAiSystemState` + yellow-green paralysis EFSH tint.
    if let Some(ae) = actor_effects.as_deref_mut() {
        for (&fid, &rem) in &ae.paralyzed {
            if rem > 0.0 {
                if let Some(ai_state) = ai_sys.as_deref_mut() {
                    if let Some(npc) = ai_state.npcs.get_mut(&fid) {
                        npc.unconscious_timer = npc.unconscious_timer.max(rem);
                    }
                }
                efsh_out.write(OblivionEfshVisualRequest {
                    target: fid,
                    shader_id: FormId(0x0000_BA4A),
                    usage: nvf_oblivion::oblivion_magic::EfshUsage::Hit,
                    fill_texture: String::new(),
                    edge_texture: String::new(),
                    fill_color: [160, 210, 50, 170],
                    edge_color: [210, 240, 80, 220],
                    duration_secs: 0.4,
                });
            }
        }
        if let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) {
            nvf_oblivion::oblivion_magic::sync_oblivion_frenzy_states(ae, &mut rt.game);
        }
        if let Some(ai_state) = ai_sys.as_deref_mut() {
            // P1-07: Restore saved baseline AI fields when Illusion effects expire.
            let expired: Vec<FormId> = ai_baselines
                .keys()
                .copied()
                .filter(|fid| !ae.ai_effects.contains_key(fid) && ae.active_frenzy_count(*fid) == 0)
                .collect();
            for fid in expired {
                if let Some((agg, conf, prov, esc)) = ai_baselines.remove(&fid) {
                    if let Some(npc) = ai_state.npcs.get_mut(&fid) {
                        npc.aggression = agg;
                        npc.confidence = conf;
                        npc.provoked = prov;
                        npc.escort_target = esc;
                    }
                }
            }
            for (&fid, list) in &ae.active_frenzies {
                if !list.is_empty() && !ae.ai_effects.contains_key(&fid) {
                    if let Some(npc) = ai_state.npcs.get_mut(&fid) {
                        ai_baselines
                            .entry(fid)
                            .or_insert((npc.aggression, npc.confidence, npc.provoked, npc.escort_target));
                        npc.aggression = 100;
                        npc.provoked = true;
                    }
                }
            }
            for (&fid, &(ev, _)) in &ae.ai_effects {
                if let Some(npc) = ai_state.npcs.get_mut(&fid) {
                    let (base_agg, base_conf, _base_prov, _base_esc) = *ai_baselines
                        .entry(fid)
                        .or_insert((npc.aggression, npc.confidence, npc.provoked, npc.escort_target));
                    match ev {
                        MagicAiEvent::Calm { .. } => {
                            npc.aggression = 0;
                            npc.provoked = false;
                        }
                        MagicAiEvent::Frenzy { .. } => {
                            npc.aggression = 100;
                            npc.provoked = true;
                        }
                        MagicAiEvent::Demoralize { .. } | MagicAiEvent::TurnUndead { .. } => {
                            npc.confidence = 0;
                        }
                        MagicAiEvent::Rally { confidence_bonus, .. } => {
                            // Frame-rate-independent: compute from saved baseline each frame.
                            npc.confidence = base_conf
                                .saturating_add(confidence_bonus.round() as u8)
                                .min(100);
                        }
                        MagicAiEvent::Charm { disposition_bonus, .. } => {
                            // Frame-rate-independent: compute from saved baseline each frame.
                            npc.provoked = false;
                            npc.aggression = base_agg
                                .saturating_sub(disposition_bonus.round() as u8);
                        }
                        MagicAiEvent::CommandCreature { .. } | MagicAiEvent::CommandHumanoid { .. } => {
                            npc.aggression = 5;
                            npc.provoked = false;
                            npc.escort_target = Some(FormId::PLAYER_REF);
                        }
                    }
                }
            }
            // P1-07: Wire Reanimate queue (Staff of Worms / Reanimate spell) onto AI state,
            // enforcing dead simulation state and `max_level` against the target actor's level.
            for (target_fid, max_level) in ae.pending_reanimates.drain(..) {
                let is_dead = script
                    .as_deref()
                    .and_then(|s| s.rt.as_ref())
                    .is_some_and(|rt| rt.game.is_dead(target_fid));
                if !is_dead {
                    crate::__nvf_fast_log_info!(
                        "oblivion magic render: reanimate ignored on living actor 0x{:08X}",
                        target_fid.0
                    );
                    continue;
                }
                let target_level = script
                    .as_deref()
                    .and_then(|s| s.rt.as_ref())
                    .and_then(|rt| {
                        let base = rt
                            .game
                            .world
                            .placed
                            .get(target_fid)
                            .map(|p| p.base)
                            .unwrap_or(target_fid);
                        let def = rt.game.data.actors.get(&base)?;
                        let raw = if def.pc_level_mult {
                            let plvl = rt
                                .game
                                .player
                                .oblivion
                                .as_ref()
                                .map_or(1u32, |o| o.level)
                                .max(1);
                            let scaled = (f64::from(plvl) * (def.level_raw as f64 / 1000.0))
                                .round() as i64;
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
                        Some(raw)
                    })
                    .unwrap_or(1);
                let within_cap = max_level == 0 || target_level <= max_level;
                if !within_cap {
                    crate::__nvf_fast_log_info!(
                        "oblivion magic render: reanimate resisted on 0x{:08X} (level={target_level} > max_level={max_level})",
                        target_fid.0
                    );
                    continue;
                }
                if let Some(npc) = ai_state.npcs.get_mut(&target_fid) {
                    npc.unconscious_timer = 0.0;
                    npc.hp_ratio = 1.0;
                    npc.provoked = false;
                    npc.escort_target = Some(FormId::PLAYER_REF);
                    crate::__nvf_fast_log_info!(
                        "oblivion magic render: reanimated 0x{:08X} (level={target_level}, max_level={max_level}) as player follower",
                        target_fid.0
                    );
                }
            }
        } else {
            ae.pending_reanimates.clear();
        }
        // P1-07 / B137: Drain queued indexed SEFF script effects with preserved
        // `(source, effect_index, caster, target)`. Retain entries when runtime is absent.
        if !ae.pending_script_effects.is_empty() {
            if let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) {
                for (source, effect_index, caster, target_id) in ae.pending_script_effects.drain(..) {
                    nvf_oblivion::oblivion_magic::dispatch_tes4_script_effect(
                        &mut rt.game,
                        source,
                        effect_index,
                        caster,
                        target_id,
                    );
                }
            }
        }
    }
}

// ============================================================================
// Unit Tests (zero GPU dependency; zero synthetic mesh primitives)
// ============================================================================


#[derive(Component)]
pub(crate) struct SpellLamp;

#[cfg(test)]
mod b122_cast_tests {
    use super::*;

    #[test]
    fn cast_binding_honors_custom_cast_key_and_defaults_to_c() {
        let mut keys = ButtonInput::<KeyCode>::default();
        keys.press(KeyCode::KeyC);
        assert!(cast_binding_triggered(&keys, None, None));

        let mut extra = nvf_oblivion::oblivion_options::OblivionExtraSettings::default();
        extra.cast_key = Some(KeyCode::KeyV);
        assert!(!cast_binding_triggered(&keys, None, Some(&extra)));

        let mut v_keys = ButtonInput::<KeyCode>::default();
        v_keys.press(KeyCode::KeyV);
        assert!(cast_binding_triggered(&v_keys, None, Some(&extra)));
    }

    #[test]
    fn collect_player_known_spells_includes_base_splo_and_extra_spells() {
        let sp_base = FormId(0x0002_0001);
        let sp_extra = FormId(0x0002_0002);
        let sp_obl = FormId(0x0002_0003);
        let ids = collect_known_spells_from(&[sp_obl], &[sp_extra, sp_obl], &[sp_base, sp_extra]);
        assert_eq!(ids, vec![sp_obl, sp_extra, sp_base]);

        let mut script = ScriptState::over_plugins(&[]);
        {
            let rt = script.rt.as_mut().unwrap();
            rt.game.extra.entry(FormId::PLAYER_REF).or_default().spells.push(sp_extra);
            let mut ch = fnv_game::oblivion_rpg::OblivionCharacterState::default();
            ch.known_spells.push(sp_obl);
            rt.game.player.oblivion = Some(ch);
        }
        let live_ids = collect_player_known_spells(Some(&script));
        assert!(live_ids.contains(&sp_obl));
        assert!(live_ids.contains(&sp_extra));
    }

    #[test]
    fn select_live_spell_rejects_disease_ability_and_poison_types() {
        use fnv_game::oblivion_magic::{EffectItemDef, OblivionMagicData, SpellDef, SpellType};
        let mut data = OblivionMagicData::default();
        let make = |id: u32, st: SpellType, sig: [u8; 4]| SpellDef {
            form_id: FormId(id),
            edid: format!("Synth{id:x}"),
            name: format!("Synth {id:x}"),
            spell_type: st,
            cost: 10,
            mastery: fnv_game::oblivion_rpg::MasteryTier::Novice,
            flags: 0,
            effects: vec![EffectItemDef {
                effect_sig: sig,
                magnitude: 5,
                area: 0,
                duration: 0,
                delivery: CastDelivery::OnSelf,
                actor_value: 0,
            }],
        };
        let sp_disease = make(0x0003_0001, SpellType::Disease, *b"ZSKE");
        let sp_ability = make(0x0003_0002, SpellType::Ability, *b"ZSKE");
        let sp_poison = make(0x0003_0003, SpellType::Poison, *b"ZSKE");
        let sp_cast = make(0x0003_0004, SpellType::Spell, *b"REHE");
        let sp_power = make(0x0003_0005, SpellType::Power, *b"REHE");
        let sp_lesser = make(0x0003_0006, SpellType::LesserPower, *b"REHE");
        for s in [&sp_disease, &sp_ability, &sp_poison, &sp_cast, &sp_power, &sp_lesser] {
            data.spells.insert(s.form_id, s.clone());
        }
        let passive_only = [sp_disease.form_id, sp_ability.form_id, sp_poison.form_id];
        for id in passive_only {
            assert!(
                select_live_spell(&data, Some(id), &passive_only, false).is_none(),
                "passive spell {id:?} must not be selected when explicitly targeted"
            );
        }
        assert!(
            select_live_spell(&data, None, &passive_only, false).is_none(),
            "passive-only list must select nothing"
        );
        assert!(
            select_live_spell(&data, None, &passive_only, true).is_none(),
            "passive summon-tagged records must not be selected on shift cast"
        );
        let mixed = [
            sp_disease.form_id,
            sp_ability.form_id,
            sp_poison.form_id,
            sp_cast.form_id,
        ];
        assert_eq!(
            select_live_spell(&data, Some(sp_ability.form_id), &mixed, false).map(|s| s.form_id),
            Some(sp_cast.form_id),
            "fallback must skip passive spells and pick castable Spell"
        );
        assert_eq!(
            select_live_spell(&data, Some(sp_power.form_id), &[sp_power.form_id], false)
                .map(|s| s.form_id),
            Some(sp_power.form_id)
        );
        assert_eq!(
            select_live_spell(&data, Some(sp_lesser.form_id), &[sp_lesser.form_id], false)
                .map(|s| s.form_id),
            Some(sp_lesser.form_id)
        );
    }

    #[test]
    fn dead_or_zero_health_player_cannot_cast_or_spend_magicka() {
        let mut script = ScriptState::over_plugins(&[]);
        let rt = script.rt.as_mut().unwrap();
        let mut ch = fnv_game::oblivion_rpg::OblivionCharacterState::default();
        ch.health = 0.0;
        ch.magicka = 100.0;
        rt.game.player.oblivion = Some(ch);
        assert!(
            !player_can_cast_now(&rt.game),
            "0-health player must not cast or spend magicka"
        );
        assert_eq!(rt.game.player.oblivion.as_ref().unwrap().magicka, 100.0);

        rt.game.player.oblivion.as_mut().unwrap().health = 50.0;
        assert!(player_can_cast_now(&rt.game), "living player may cast");

        rt.game.extra.entry(FormId::PLAYER_REF).or_default().dead = true;
        assert!(
            !player_can_cast_now(&rt.game),
            "dead-flagged player must not cast even with positive health"
        );
        assert_eq!(rt.game.player.oblivion.as_ref().unwrap().magicka, 100.0);
    }

    #[test]
    fn w7_r3_missing_caster_pose_preserves_existing_active_summon() {
        let mut app = App::new();
        app.init_resource::<ActiveOblivionSummons>()
            .init_resource::<OblivionMagicRenderStats>()
            .add_message::<OblivionSummonSpawnRequest>()
            .add_message::<OblivionSummonSpawned>()
            .add_systems(Update, consume_summon_spawns);

        let npc_caster = FormId(0x00AA_8001);
        let spell = FormId(0x00AA_8002);
        let creature = FormId(0x00AA_8003);
        let key: SummonKey = (npc_caster, spell, creature);
        let existing_entity = app.world_mut().spawn_empty().id();
        app.world_mut()
            .resource_mut::<ActiveOblivionSummons>()
            .insert(key, ActiveSummonEntry { entity: existing_entity, remaining_secs: 25.0 });

        // Send a replacement request for `npc_caster` while `SimState` is absent (no caster pose).
        app.world_mut().write_message(OblivionSummonSpawnRequest {
            cast_id: 901,
            caster: npc_caster,
            source_spell: spell,
            target_kind: SummonTargetKind::Creature,
            target_form_id: creature,
            target_edid: "SynthSummon".to_string(),
            nif_path: String::new(),
            anim_folder: String::new(),
            kf_clips: Vec::new(),
            allied_to_caster: true,
            duration_secs: 30.0,
        });

        app.update();

        // Existing active summon must remain intact and despawn must NOT have fired!
        let active = app.world().resource::<ActiveOblivionSummons>();
        assert!(
            active.contains(&key),
            "missing caster pose must not remove existing active summon entry"
        );
        assert!(
            app.world().get_entity(existing_entity).is_ok(),
            "missing caster pose must not despawn existing active summon entity"
        );
        assert_eq!(app.world().resource::<OblivionMagicRenderStats>().summons_spawned, 0);
        let spawned_events = app.world().resource::<Messages<OblivionSummonSpawned>>();
        assert_eq!(spawned_events.len(), 0);
    }
}
