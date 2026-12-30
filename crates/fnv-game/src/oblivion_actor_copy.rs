//! TES4 dynamic actor copies. Share the selected base, never the source's
//! running script, package, combat identity or inventory storage.
use crate::game::{Game, InstKey, RefExtra};
use crate::oblivion_rpg::{OblivionAttribute, OblivionAv, OblivionSkill};
use fnv_sim::FormId;

fn traits_of(g: &Game, actor: FormId) -> RefExtra {
    let mut e = RefExtra::default();
    if let Some(src) = g.extra.get(&actor) {
        e = RefExtra {
            actor_values: src.actor_values.clone(),
            av_permanent: src.av_permanent.clone(),
            av_damage: src.av_damage.clone(),
            av_temporary: src.av_temporary.clone(),
            obl_temp_damage: src.obl_temp_damage.clone(),
            ability_mods: src.ability_mods.clone(),
            abilities_given: src.abilities_given,
            ability_race: src.ability_race,
            ability_race_matches_base: src.ability_race_matches_base,
            dispelled: src.dispelled.clone(),
            worn_dispelled: src.worn_dispelled.clone(),
            factions: src.factions.clone(),
            spells: src.spells.clone(),
            removed_spells: src.removed_spells.clone(),
            perks: src.perks.clone(),
            weapon_out: src.weapon_out,
            held_weapon: src.held_weapon,
            combat_style: src.combat_style,
            race: src.race,
            female: src.female,
            level: src.level,
            ..Default::default()
        };
    }
    if actor == FormId::PLAYER_REF {
        e.spells = g.player_spell_set().into_iter().collect();
        e.race = g.player.race.or(e.race);
        e.female = g.player.female.or(e.female);
        e.level = g.player.level.or(e.level);
        if let Some(rpg) = &g.player.oblivion {
            e.level = Some(rpg.level as i32);
            // The player uses RPG storage, the duplicate is an ordinary NPC.
            // Keep pools' maxima and represent spent points as damage.
            let values = OblivionAttribute::ALL
                .into_iter()
                .map(OblivionAv::Attribute)
                .chain(OblivionSkill::ALL.into_iter().map(OblivionAv::Skill))
                .chain([OblivionAv::CarryWeight, OblivionAv::Health, OblivionAv::Magicka, OblivionAv::Fatigue]);
            for av in values {
                let code = av.to_game_av_code();
                let Some(base) = crate::oblivion_systems::read_oblivion_player_base_av(g, code) else { continue };
                let Some(live) = crate::oblivion_systems::read_oblivion_player_av(g, code) else { continue };
                e.actor_values.insert(code, base);
                let delta = live - base - crate::functions::actor::temporary(g, actor, code);
                e.av_permanent.insert(code, delta.max(0.));
                e.av_damage.insert(code, (-delta).max(0.));
            }
        }
    }
    e
}

pub(crate) fn create(g: &mut Game, actor: FormId) -> Option<FormId> {
    if actor == FormId::PLAYER_REF {
        g.world.get(actor).ok()?;
    }
    if !g.present(actor) || g.is_dead(actor) {
        return None;
    }
    let base = g.world.peek(actor).map(|s| s.base).or_else(|| g.world.placed.get(actor).map(|p| p.base))?;
    if !crate::ai::is_actor_base(g.world.forms, base) {
        return None;
    }
    let selected = g.template_source_id(base, actor, |_| false)?;
    let scale = crate::functions::scale_of(g, actor) as f32;
    let state = g.world.get(actor).ok()?;
    if !scale.is_finite() || !state.pos.iter().chain(&state.rot).all(|v| v.is_finite()) {
        return None;
    }
    let copy = g.world.place_actor_copy(actor, selected).ok()?;
    g.world.get(copy).ok()?.scale = Some(scale);
    let traits = traits_of(g, actor);
    g.extra.insert(copy, traits);
    let items: Vec<_> = g
        .instances
        .iter()
        .filter_map(|(key, inst)| match *key {
            InstKey::Item { holder, item } if holder == actor => {
                Some((InstKey::Item { holder: copy, item }, inst.clone()))
            }
            _ => None,
        })
        .collect();
    g.instances.extend(items);
    g.oblivion_scripts.actor_copies.insert(copy);
    crate::functions::objects::publish_created(g, copy);
    Some(copy)
}

pub(crate) fn delete(g: &mut Game, id: FormId) -> Result<(), String> {
    if !id.is_dynamic()
        || !g.oblivion_scripts.actor_copies.contains(&id)
        || !g.world.peek(id).is_some_and(|s| !s.deleted() && crate::ai::is_actor_base(g.world.forms, s.base))
    {
        return Ok(());
    }
    crate::functions::refs::disable_ref(g, id, false)?;
    crate::functions::refs::retire_reference(g, id)?;
    g.oblivion_scripts.actor_copies.remove(&id);
    g.stop_combat(id);
    let effects: Vec<_> = g.effects.iter().filter(|fx| fx.target == id).map(|fx| fx.id).collect();
    for effect in effects {
        g.finish_effect(effect, false);
    }
    g.awareness.unreachable_noticed.retain(|&(_, target), _| target != id);
    for other in g.awareness.actors.values_mut() {
        other.forget(id);
    }
    g.awareness.forced.retain(|&(_, target)| target != id);
    g.pending_onload.retain(|&r| r != id);
    g.queued_ref_events.retain(|&(r, _, _)| r != id);
    g.moved.remove(&id);
    g.turned.remove(&id);
    g.instances.retain(|key, _| {
        !matches!(key, InstKey::Ref { reference: r } | InstKey::Item { holder: r, .. } if *r == id)
    });
    g.extra.insert(id, RefExtra { marked_for_delete: true, ..Default::default() });
    Ok(())
}
