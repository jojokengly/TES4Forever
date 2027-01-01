//! Inventory and live pilot share validation and payment. Delivery is
//! single-recipient only. Aimed casts must hit through the live projectile system.
use crate::oblivion_magic::OblivionMagicRuntime;
use crate::oblivion_magic::{
    apply_magic_outcome_to_target_with_gmst, build_target_effect_snapshot_with_effects,
    launch_projectile, MagicCastEvents, OblivionMagicActorEffects, OblivionMagicProjectileSpawn,
    OblivionMagicSfxRequest, ProjectileCast, MAX_PROJECTILE_LIFETIME_SECS,
};
use bevy::prelude::*;
use fnv_game::oblivion_magic::{EffectItemDef, MagicSchool, DEFAULT_TOUCH_REACH};
use fnv_game::{
    oblivion_magic::{
        cast_scroll, execute_effect, ActiveEffectSourceKind, CastDelivery, EnchantmentType,
    },
    trace::EventKind,
    Game,
};
use fnv_sim::FormId;
use nvf_play::{
    combat::{ActorHit, CombatStats, HitFeedback},
    phys::PhysState,
    player::Player,
    script::{with_world, ScriptState},
    sim::SimState,
};

struct ScrollCast {
    source: FormId,
    effects: Vec<(EffectItemDef, MagicSchool)>,
}

fn consume_scroll(
    g: &mut Game<'_>,
    runtime: &mut OblivionMagicRuntime,
    book: FormId,
    delivery: CastDelivery,
) -> Result<ScrollCast, String> {
    let player = FormId::PLAYER_REF;
    let data = g.data;
    if !g.is_oblivion()
        || !data.book_def(book).is_some_and(|b| b.scroll)
        || g.world.item_count(player, book).unwrap_or(0) < 1
    {
        return Err("a carried scroll is required".into());
    }
    if g.is_dead(player)
        || !g
            .player
            .oblivion
            .as_ref()
            .is_some_and(|ch| ch.health.is_finite() && ch.health > 0.0)
        || g.player.controls_disabled[1]
        || g.oblivion_scripts.riding_horse
        || g.other.drivables.horses.mounted.is_some()
        || runtime.state.paralyzed
        || runtime.state.silenced
    {
        return Err("player cannot cast now".into());
    }
    let magic = runtime.data.as_ref().ok_or("magic data unavailable")?;
    let &source = data
        .book_enchantments
        .get(&book)
        .ok_or("missing scroll enchantment")?;
    let ench = magic
        .enchantments
        .get(&source)
        .ok_or("unknown scroll enchantment")?;
    if [book, source].iter().any(|id| {
        data.form_flags
            .get(id)
            .is_some_and(|f| f & fnv_esm::raw::record_flags::DELETED != 0)
    }) || ench.enchantment_type != EnchantmentType::Scroll
        || data.enchantment_types.get(&source) != Some(&0)
    {
        return Err("invalid scroll enchantment".into());
    }
    let deliveries = cast_scroll(ench, magic, false).map_err(|_| "empty scroll")?;
    if deliveries.iter().any(|d| {
        d.delivery != delivery || (delivery == CastDelivery::OnSelf && d.area_radius > 0.0)
    }) {
        return Err(
            "scroll delivery does not match the requested target or requires area delivery".into(),
        );
    }
    if data.effect_items.get(&source).map(Vec::len) != Some(deliveries.len()) {
        return Err("incomplete scroll effects".into());
    }
    let mut effects = Vec::with_capacity(deliveries.len());
    for (i, e) in ench.effects.iter().enumerate() {
        let base = magic
            .effect_by_sig(e.effect_sig)
            .ok_or("missing scroll effect")?;
        if base.form_id != data.effect_items[&source][i].effect
            || (e.effect_sig == *b"SEFF"
                && data
                    .script_effects
                    .get(&(source, i))
                    .and_then(|sc| data.enabled_script(sc.script))
                    .is_none())
        {
            return Err("unresolved scroll effect".into());
        }
        effects.push((*e, base.school));
    }
    if g.world
        .remove_item(player, book, 1)
        .map_err(|e| e.to_string())?
        != 1
    {
        return Err("scroll unavailable".into());
    }
    g.emit(EventKind::ItemRemoved {
        from: player,
        item: book,
        count: 1,
        silent: false,
    });
    runtime.state.break_invisibility_on_action(false);
    Ok(ScrollCast { source, effects })
}

pub fn cast_inventory_scroll(
    g: &mut Game<'_>,
    runtime: &mut OblivionMagicRuntime,
    book: FormId,
) -> Result<(), String> {
    let player = FormId::PLAYER_REF;
    let data = g.data;
    let ScrollCast { source, effects } = consume_scroll(g, runtime, book, CastDelivery::OnSelf)?;
    // Match live spells: SCIT owns scripted slots. Native slots use the
    // character runtime and its timed reversions, never a second VM cast.
    for (index, (effect, school)) in effects.iter().enumerate() {
        if effect.effect_sig == *b"SEFF" {
            crate::oblivion_magic::dispatch_tes4_script_effect(
                g,
                source,
                index,
                Some(player),
                player,
            );
        } else if let Some(ch) = g.player.oblivion.as_mut() {
            runtime.sync_actor_from_character(ch);
            let outcome = execute_effect(
                effect,
                runtime.data.as_ref().unwrap(),
                &runtime.actor,
                &runtime.actor,
                1.0,
            );
            crate::oblivion_magic::apply_self_effect_outcome(
                runtime,
                ch,
                source,
                *school,
                0.0,
                ActiveEffectSourceKind::Scroll,
                &outcome,
                true,
            );
            let _ = g.on_magic_effect_hit_code(
                player,
                data.effect_items[&source][index].effect,
                Some(player),
            );
        }
    }
    Ok(())
}

#[derive(bevy::ecs::system::SystemParam)]
pub(crate) struct InventoryAim<'w, 's> {
    commands: Commands<'w, 's>,
}

impl InventoryAim<'_, '_> {
    pub(crate) fn queue_aimed(
        &mut self,
        game: &Game<'_>,
        runtime: &OblivionMagicRuntime,
        book: FormId,
    ) -> bool {
        let Some(delivery) = delivery(game, runtime, book) else {
            return false;
        };
        match delivery {
            CastDelivery::OnTarget => self.commands.queue(move |world: &mut World| {
                if let Err(error) = fire_scroll(world, book, None) {
                    debug!("scroll: {error}");
                }
            }),
            CastDelivery::OnTouch => self.commands.queue(move |world: &mut World| {
                if let Err(error) = touch_scroll(world, book, None) {
                    debug!("scroll: {error}");
                }
            }),
            CastDelivery::OnSelf => return false,
        }
        true
    }
}

fn delivery(game: &Game<'_>, runtime: &OblivionMagicRuntime, book: FormId) -> Option<CastDelivery> {
    let source = game.data.book_enchantments.get(&book)?;
    Some(
        runtime
            .data
            .as_ref()?
            .enchantments
            .get(source)?
            .effects
            .first()?
            .delivery,
    )
}

/// Only pilot casts wait. IDs are removed exclusively by the real impact
/// system after applying the slot to the intended target.
#[derive(Resource)]
pub struct ScrollFlight {
    target: FormId,
    pending: Vec<u64>,
}

impl ScrollFlight {
    pub fn new(target: FormId, pending: Vec<u64>) -> Self {
        Self { target, pending }
    }

    pub(crate) fn applied(&mut self, id: u64, target: FormId) {
        if self.target == target {
            self.pending.retain(|&pending| pending != id);
        }
    }
}

/// Returns true when the pilot must wait for impact.
pub fn start_scroll(
    world: &mut World,
    book: FormId,
    target: Option<FormId>,
) -> Result<bool, String> {
    if let Some(id) = target {
        return start_targeted_scroll(world, book, id);
    }

    let rt = world
        .resource::<ScriptState>()
        .rt
        .as_ref()
        .ok_or("no live game")?;
    let magic = world.resource::<OblivionMagicRuntime>();
    match delivery(&rt.game, magic, book) {
        Some(CastDelivery::OnTarget) => {
            let (id, pending) = fire_scroll(world, book, None)?;
            world.insert_resource(ScrollFlight::new(id, pending));
            Ok(true)
        }
        Some(CastDelivery::OnTouch) => touch_scroll(world, book, None).map(|()| false),
        _ => world.resource_scope(|world, mut runtime: Mut<OblivionMagicRuntime>| {
            world.resource_scope(|world, mut script: Mut<ScriptState>| {
                let rt = script.rt.as_mut().ok_or("no live game")?;
                with_world(rt, &mut world.resource_mut::<SimState>(), |rt| {
                    rt.player_action(|g| cast_inventory_scroll(g, &mut runtime, book))
                })
                .map(|()| false)
            })
        }),
    }
}

pub fn start_targeted_scroll(
    world: &mut World,
    book: FormId,
    target: FormId,
) -> Result<bool, String> {
    let rt = world
        .get_resource::<ScriptState>()
        .and_then(|s| s.rt.as_ref())
        .ok_or("no live game")?;
    let runtime = world
        .get_resource::<OblivionMagicRuntime>()
        .ok_or("magic unavailable")?;
    if delivery(&rt.game, runtime, book) == Some(CastDelivery::OnTarget) {
        let (_, pending) = fire_scroll(world, book, Some(target))?;
        world.insert_resource(ScrollFlight { target, pending });
        Ok(true)
    } else {
        cast_touch_scroll(world, book, target)?;
        Ok(false)
    }
}

pub fn poll_scroll(world: &mut World, elapsed: f64) -> Option<Result<(), String>> {
    let Some(wait) = world.get_resource::<ScrollFlight>() else {
        return Some(Err("lost scroll flight".into()));
    };
    let result = if wait.pending.is_empty() {
        Ok(())
    } else if elapsed > f64::from(MAX_PROJECTILE_LIFETIME_SECS) + 2. {
        Err("scroll flight timed out".into())
    } else if world
        .get_resource::<OblivionMagicRuntime>()
        .is_some_and(|rt| rt.projectiles.iter().any(|p| wait.pending.contains(&p.id)))
    {
        return None;
    } else {
        Err("scroll missed its intended target".into())
    };
    world.remove_resource::<ScrollFlight>();
    Some(result)
}

pub(crate) fn fire_scroll(
    world: &mut World,
    book: FormId,
    aim: Option<FormId>,
) -> Result<(FormId, Vec<u64>), String> {
    world
        .run_system_cached_with(launch_scroll, (book, aim))
        .map_err(|e| format!("projectile casting unavailable: {e}"))?
}

fn launch_scroll(
    In((book, aim)): In<(FormId, Option<FormId>)>,
    mut player: ResMut<Player>,
    mut phys: ResMut<PhysState>,
    mut script: ResMut<ScriptState>,
    mut sim: ResMut<SimState>,
    mut runtime: ResMut<OblivionMagicRuntime>,
    (mut spawns, mut sounds): (
        MessageWriter<OblivionMagicProjectileSpawn>,
        MessageWriter<OblivionMagicSfxRequest>,
    ),
) -> Result<(FormId, Vec<u64>), String> {
    let rt = script.rt.as_mut().ok_or("no live game")?;
    let origin = player.eye();
    let magic = runtime.data.as_ref().ok_or("missing magic data")?;
    let source = rt
        .game
        .data
        .book_enchantments
        .get(&book)
        .ok_or("missing book enchantment")?;
    let ench = magic
        .enchantments
        .get(source)
        .ok_or("unknown enchantment")?;
    let mut range = f32::INFINITY;
    for spec in cast_scroll(ench, magic, false).map_err(|_| "empty scroll")? {
        if spec.delivery != CastDelivery::OnTarget
            || !spec.projectile_speed.is_finite()
            || spec.projectile_speed <= 0.
        {
            return Err("expected a projectile scroll".into());
        }
        range = range.min(spec.projectile_speed * MAX_PROJECTILE_LIFETIME_SECS);
    }
    let dir = if let Some(target) = aim {
        crate::magic_contact::aim(&mut phys, origin, target, range)?
    } else {
        player.look_dir()
    };
    if !Vec3::from(origin).is_finite() || !Vec3::from(dir).is_finite() || !range.is_finite() {
        return Err("invalid scroll aim".into());
    }
    let target = match phys
        .ray(origin, dir, range, Default::default())
        .map(|h| h.owner)
    {
        Some(fnv_phys::Owner::Actor { form_id, .. })
            if sim.is_actor(form_id)
                && !phys.world.actor_volume(form_id).is_some_and(|v| v.dead) =>
        {
            FormId(form_id)
        }
        Some(fnv_phys::Owner::Ref { form_id, .. }) if !sim.is_actor(form_id) => FormId(form_id),
        _ => return Err("no clear scroll shot".into()),
    };
    if aim.is_some_and(|id| id != target) || target == FormId::PLAYER_REF {
        return Err("scroll shot obstructed".into());
    }
    let cast = with_world(rt, &mut sim, |rt| {
        rt.player_action(|g| -> Result<_, String> {
            validate_recipient(g, target)?;
            let cast = consume_scroll(g, &mut runtime, book, CastDelivery::OnTarget)?;
            runtime.sync_actor_from_character(g.player.oblivion.as_ref().unwrap());
            Ok(cast)
        })
    })?;
    if aim.is_some() {
        player.heading = dir[0].atan2(dir[1]);
        player.pitch = dir[2].clamp(-1., 1.).asin();
    }
    let launch = ProjectileCast {
        cast_id: crate::oblivion_magic::next_oblivion_cast_id(),
        caster: FormId::PLAYER_REF,
        source: cast.source,
        kind: ActiveEffectSourceKind::Scroll,
        origin,
        look_dir: dir,
        effectiveness: 1.,
        ignores_los: false,
        disable_reflect_absorb: false,
        magicka_cost: 0.,
    };
    let mut events = MagicCastEvents::default();
    for (index, (effect, school)) in cast.effects.iter().enumerate() {
        launch_projectile(&mut runtime, &mut events, &launch, effect, index, *school);
    }
    let ids = events
        .projectile_spawns
        .iter()
        .map(|p| p.projectile_id)
        .collect();
    spawns.write_batch(events.projectile_spawns);
    sounds.write_batch(events.sfx_requests);
    Ok((target, ids))
}

fn validate_recipient(g: &Game<'_>, target: FormId) -> Result<(), String> {
    let cell = g.cell_of(FormId::PLAYER_REF).ok_or("player has no cell")?;
    if !g.loaded_cells.contains(&cell)
        || g.cell_of(target) != Some(cell)
        || !g.present(target)
        || g.is_dead(target)
    {
        return Err("scroll requires an available target in the loaded player cell".into());
    }
    Ok(())
}

/// Run after the caller releases its Bevy resource borrows. The live
/// simulation, including any moved actors, owns both validation and debit.
pub fn cast_touch_scroll(world: &mut World, book: FormId, target: FormId) -> Result<(), String> {
    touch_scroll(world, book, Some(target))
}

fn touch_scroll(world: &mut World, book: FormId, target: Option<FormId>) -> Result<(), String> {
    world
        .run_system_cached_with(deliver_touch, (book, target))
        .map_err(|e| format!("touch casting unavailable: {e}"))?
}

#[allow(clippy::too_many_arguments)]
fn deliver_touch(
    In((book, aim)): In<(FormId, Option<FormId>)>,
    view: Option<Res<Player>>,
    mut phys: Option<ResMut<PhysState>>,
    mut script: ResMut<ScriptState>,
    mut sim: ResMut<SimState>,
    mut runtime: ResMut<OblivionMagicRuntime>,
    mut actors: ResMut<OblivionMagicActorEffects>,
    mut stats: ResMut<CombatStats>,
    mut feedback: ResMut<HitFeedback>,
    mut hits: MessageWriter<ActorHit>,
) -> Result<(), String> {
    let player = FormId::PLAYER_REF;
    let (target, contact) = if let (Some(view), Some(p)) = (view, phys.as_deref_mut()) {
        let eye = view.eye();
        let dir = match aim {
            Some(target) => crate::magic_contact::aim(p, eye, target, DEFAULT_TOUCH_REACH)?,
            None => view.look_dir(),
        };
        let (target, c) =
            crate::riding::touch_hit(p, eye, dir, Some(&script)).ok_or("no touch contact")?;
        if aim.is_some_and(|id| id != target) || sim.is_actor(target.0) != c.direct.is_none() {
            return Err("wrong touch body".into());
        }
        (target, Some(c))
    } else {
        let id = aim
            .filter(|id| sim.is_actor(id.0))
            .ok_or("touch requires live collision")?;
        (id, None)
    };
    if target == player {
        return Err("touch requires another target".into());
    }
    let actor = sim.is_actor(target.0);
    let rt = script.rt.as_mut().ok_or("no live game")?;
    let (cast, pos) = with_world(rt, &mut sim, |rt| {
        rt.player_action(|g| -> Result<_, String> {
            validate_recipient(g, target)?;
            let from = g.world.get(player).map_err(|e| e.to_string())?.pos;
            let pos = g.world.get(target).map_err(|e| e.to_string())?.pos;
            let distance = Vec3::from(from).distance(Vec3::from(pos));
            if !distance.is_finite() || (actor && distance > DEFAULT_TOUCH_REACH) {
                return Err("actor outside touch reach".into());
            }
            let cast = consume_scroll(g, &mut runtime, book, CastDelivery::OnTouch)?;
            runtime.sync_actor_from_character(g.player.oblivion.as_ref().unwrap());
            Ok((cast, pos))
        })
    })?;
    if let (Some(contact), Some(mut p)) = (contact, phys) {
        for (index, (effect, _)) in cast.effects.iter().enumerate() {
            contact.deliver(
                &mut p,
                &mut script,
                &mut sim,
                cast.source,
                player,
                index,
                effect,
                runtime.data.as_ref().unwrap(),
            );
        }
    }
    if !actor {
        return Ok(());
    }
    let snapshot =
        build_target_effect_snapshot_with_effects(target, Some(&sim), Some(&script), Some(&actors));
    for (index, (effect, _)) in cast.effects.iter().enumerate() {
        if effect.effect_sig != *b"SEFF" {
            let outcome = execute_effect(
                effect,
                runtime.data.as_ref().unwrap(),
                &runtime.actor,
                &snapshot,
                1.,
            );
            apply_magic_outcome_to_target_with_gmst(
                target,
                player,
                cast.source,
                pos,
                &outcome,
                runtime.difficulty_damage_mult,
                &mut actors,
                Some(&mut script),
                Some(&mut sim),
                Some(&mut stats),
                Some(&mut feedback),
                None,
                &mut hits,
            );
        }
        with_world(script.rt.as_mut().unwrap(), &mut sim, |rt| {
            let g = &mut rt.game;
            if effect.effect_sig == *b"SEFF" {
                crate::oblivion_magic::dispatch_tes4_script_effect(
                    g,
                    cast.source,
                    index,
                    Some(player),
                    target,
                );
            } else {
                let _ = g.on_magic_effect_hit_code(
                    target,
                    g.data.effect_items[&cast.source][index].effect,
                    Some(player),
                );
            }
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn t18_installed_rumor_followup_and_scroll_effect() {
        let Ok(root) = std::env::var("NVF_OBLIVION_DATA") else {
            return;
        };
        let plugins =
            [
                fnv_esm::Plugin::open(&std::path::Path::new(&root).join("Data/Oblivion.esm"))
                    .unwrap(),
            ];
        let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
        let mut script = nvf_play::script::ScriptState::over_plugins(&plugins);
        let g = &mut script.rt.as_mut().unwrap().game;
        g.new_game();
        let data = g.data;
        let actor = g.world.placed.by_edid("DerveraRomalenRef").unwrap();
        let cell = g.cell_of(actor).unwrap();
        g.world.get(FormId::PLAYER_REF).unwrap().cell = Some(cell);
        g.set_loaded([cell].into_iter().collect());
        let topic = data.edids["infogeneral"];
        let fines = data.edids["fines"];
        let book = data.edids["ms47reverseinvisibilityscroll"];

        g.start_dialogue(actor, None).unwrap();
        while g.skip_response() {}

        let quest = data.edids["ms10"];
        assert!(!g.player.topics.contains(&fines));
        assert!(g.quest_state(quest).stages_done.is_empty());
        for _ in 0..128 {
            let choice = g
                .visible_dialogue_choices()
                .find(|(_, c)| c.topic == topic)
                .unwrap()
                .0;
            g.choose(choice).unwrap();
            while g.skip_response() {}
            if g.player.topics.contains(&fines) {
                break;
            }
        }
        assert!(g.player.topics.contains(&fines));
        let choice = g
            .visible_dialogue_choices()
            .find(|(_, c)| c.topic == fines)
            .expect("the learned topic should be offered")
            .0;
        g.choose(choice).unwrap();
        while g.skip_response() {}
        assert!(!g.quest_state(quest).stages_done.is_empty());
        g.end_dialogue();

        let mut runtime = OblivionMagicRuntime::default();
        runtime.ensure_loaded(&lo);
        let player = FormId::PLAYER_REF;
        let source = data.book_enchantments[&book];
        g.player.oblivion.get_or_insert_default().health = 50.0;
        g.world.add_item(player, book, 1).unwrap();
        let before = g.events.len();
        cast_inventory_scroll(g, &mut runtime, book).unwrap();
        assert_eq!(g.world.item_count(player, book).unwrap(), 0);
        let starts = g.events[before..].iter().filter(|e| {
            matches!(e.kind, EventKind::EffectStarted { target, source: s, .. }
                if target == player && s == source)
        });
        assert_eq!(starts.count(), 1);
        assert!(!g.events[before..]
            .iter()
            .any(|e| matches!(e.kind, EventKind::ScriptError { .. })));
        assert!(cast_inventory_scroll(g, &mut runtime, book).is_err());
    }
    #[test]
    fn t18_cast_scroll_requires_live_input() {
        let action: fnv_game::runner::Action =
            serde_json::from_str(r#"{"op":"cast_scroll","item":"Synthetic"}"#).unwrap();
        assert!(!fnv_game::runner::applies_now(&action));
    }
}
