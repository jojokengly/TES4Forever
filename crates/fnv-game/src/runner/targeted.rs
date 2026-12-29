//! Player-aimed TES4 world contacts. Geometry is supplied by the host.
//! Indexed actor scripts, fatigue restoration, timed Charm and bounded script splash.
use super::{frame, resolve, FormId, Game, Json, Map};
use crate::ai::headless::{SpellAim, SpellGeometry, SpellHit, SpellOwner, MAX_EXTENDED_RECIPIENTS};
use crate::oblivion_magic::{
    armor_spell_effectiveness, oblivion_cast_spell, resolve_delivery, CastDelivery, EffectItemDef, EnchantmentDef,
    MgefKind, OblivionMagicData, SpellDef, SpellType,
};
use crate::oblivion_magic::{
    resolve_hostile_magic_hit, spell_dominant_school_and_base_cost, HostileHitResolution, DEFAULT_TOUCH_REACH,
};
use crate::oblivion_rpg::OblivionAv;
use crate::oblivion_rpg::OblivionSkill;
use fnv_sim::forms::ArmorClass;
use serde_json::json;
const PLAYER: FormId = FormId::PLAYER_REF;
// Same flight cutoff as nvf-oblivion's MAX_PROJECTILE_LIFETIME_SECS.
const LIFETIME: f32 = 10.;

fn available(g: &Game<'_>, id: FormId) -> bool {
    id.0 != 0 && g.data.form_flags.get(&id).copied().unwrap_or_default() & fnv_esm::raw::record_flags::DELETED == 0
}

fn object(g: &Game<'_>, id: FormId, cell: FormId) -> Option<[u8; 4]> {
    if id == PLAYER || !g.present(id) || g.culled(id) || !g.loaded_cells.contains(&cell) || g.cell_of(id) != Some(cell) {
        return None;
    }
    let base = crate::functions::base_of(g, id)?;
    // Only placed world objects have geometry in this provider. An ACHR
    // or ACRE stays an interposer even if its base is a leveled list.
    let placed = g.world.placed.get(id)?;
    if placed.sig != *b"REFR"
        || placed.base != base
        || !available(g, base)
        || crate::functions::actor::is_actor_base(g, base)
    {
        return None;
    }
    g.data.sig(base)
}

// [design] At most eight contacts per recipient and 256 recipient
// applications per cast, including direct contacts and distinct slots.
const MAX_AREA_SLOTS: usize = 8;

fn extended_contacts(
    geometry: &dyn SpellGeometry, g: &Game<'_>, cell: FormId, hit: SpellHit, radius: f32, ignore_los: bool,
) -> Result<Vec<SpellOwner>, String> {
    let owners = geometry.extended_splash(g, cell, hit, radius, ignore_los)?;
    if owners.len() >= MAX_EXTENDED_RECIPIENTS {
        return Err("area recipient budget exceeded".into());
    }
    // Validate the entire owned snapshot before the first callback. No
    // script or game-state lookup runs inside the physics query.
    let catalog = g.data.headless_magic.as_deref().ok_or("missing spell catalog")?;
    for owner in &owners {
        match *owner {
            SpellOwner::Actor(id) if id != PLAYER && g.cell_of(id) == Some(cell)
                && g.living_spell_actor(id) && g.spell_actor_snapshot(id, catalog).is_some() => {}
            SpellOwner::Object(id) if object(g, id, cell).is_some() => {}
            _ => return Err("unavailable area recipient".into()),
        }
    }
    Ok(owners)
}

#[derive(Clone, Copy)]
enum CastSource<'a> {
    Spell(&'a SpellDef),
    Scroll(&'a EnchantmentDef),
}

impl<'a> CastSource<'a> {
    fn effects(self) -> &'a [EffectItemDef] {
        match self {
            Self::Spell(spell) => &spell.effects,
            Self::Scroll(ench) => &ench.effects,
        }
    }

    fn is_scroll(self) -> bool {
        matches!(self, Self::Scroll(_))
    }

    fn ignores_los(self) -> bool {
        match self {
            Self::Spell(spell) => spell.ignores_los(),
            Self::Scroll(_) => false,
        }
    }

    fn disables_absorb_reflect(self) -> bool {
        match self {
            Self::Spell(spell) => spell.disables_absorb_reflect(),
            Self::Scroll(_) => false,
        }
    }

    fn awards_xp(self) -> bool {
        match self {
            Self::Spell(spell) => spell.spell_type == SpellType::Spell,
            Self::Scroll(_) => false,
        }
    }

    fn touch_base_cost(self, catalog: &OblivionMagicData, fallback: f32) -> f32 {
        match self {
            Self::Spell(spell) => spell_dominant_school_and_base_cost(spell, catalog).1.max(fallback),
            Self::Scroll(_) => 0.0,
        }
    }
}

struct Cast<'a> {
    geometry: &'a dyn SpellGeometry,
    aim: SpellAim,
    source: FormId,
    target: FormId,
    effectiveness: f32,
    cost: f32,
    touch_rolls: (f32, f32),
    def: CastSource<'a>,
    extended: bool,
}

impl Cast<'_> {
    fn actor_slot(&self, g: &mut Game<'_>, id: FormId, index: usize, point: [f32; 3], age: Option<f32>) -> Json {
        let mut out = json!({"actor":id,"landed":false,"index":index});
        if !g.living_spell_actor(id) || g.cell_of(id) != Some(self.aim.cell) {
            out["reason"] = json!("unavailable");
            return out;
        }
        let item = &self.def.effects()[index];
        let drhe_dur0 = !self.def.is_scroll()
            && MgefKind::from_sig(item.effect_sig) == Some(MgefKind::DrainHealth)
            && item.duration == 0;
        if !matches!(
            MgefKind::from_sig(item.effect_sig),
            Some(MgefKind::ScriptEffect | MgefKind::RestoreFatigue | MgefKind::Charm | MgefKind::CommandCreature | MgefKind::CommandHumanoid)
        ) && !drhe_dur0 {
            out["reason"] = json!("obstructed");
            return out;
        }
        // Project the winning actor and current modifiers at impact, not
        // at aim time. Ability synchronization may itself run scripts.
        g.sync_actor_effects(id);
        let catalog = g.data.headless_magic.as_deref().expect("admitted catalog");
        let Some(target) = g
            .spell_actor_snapshot(id, catalog)
            .filter(|_| g.living_spell_actor(id) && g.cell_of(id) == Some(self.aim.cell))
        else {
            out["reason"] = json!("invalidated actor");
            return out;
        };
        let Some(caster) = g.spell_actor_snapshot(PLAYER, catalog) else {
            out["error"] = json!("missing caster");
            return out;
        };
        let (reflect, absorb) = age.map_or(self.touch_rolls, |age| {
            // Mirror the live projectile rolls using impact age and position.
            (
                ((age * 13.7 + point[0] * 0.017 + id.0 as f32 * 0.003).abs()).fract(),
                ((age * 29.3 + point[1] * 0.019 + id.0 as f32 * 0.007).abs()).fract(),
            )
        });
        let cost = if age.is_some() {
            self.cost
        } else {
            self.def.touch_base_cost(catalog, self.cost)
        };
        let resolution = resolve_hostile_magic_hit(
            index,
            item,
            catalog,
            &caster,
            &target,
            self.effectiveness,
            cost,
            self.def.disables_absorb_reflect(),
            reflect,
            absorb,
        );
        out["base"] = json!(g.spell_actor_base(id));
        out["landed"] = json!(id == self.target);
        let (who, by, effect) = match resolution {
            HostileHitResolution::Absorbed { magicka_restored, .. } => {
                out["absorbed"] = json!(g.restore_spell_pool(id, OblivionAv::Magicka, magicka_restored));
                return out;
            }
            HostileHitResolution::Reflected {
                caster_absorbed,
                caster_magicka_restored,
                outcome,
            } => {
                out["reflected"] = json!(true);
                if caster_absorbed {
                    out["absorbed"] = json!(g.restore_spell_pool(PLAYER, OblivionAv::Magicka, caster_magicka_restored));
                    return out;
                }
                (PLAYER, id, outcome)
            }
            HostileHitResolution::Applied { outcome } => (id, PLAYER, outcome),
        };
        out["recipient"] = json!(who);
        if matches!(effect.kind, Some(MgefKind::CommandCreature | MgefKind::CommandHumanoid)) {
            // Non-hostile direct spells use the shared hit resolver above.
            // [design] A paid contact earns XP only on effective control.
            out["caster"] = json!(by);
            out["source"] = json!(self.source);
            out["level"] = json!(g.actor_level(who));
            out["ceiling"] = json!(crate::oblivion_magic::mind_control_max_level(item.magnitude, self.effectiveness));
            out["kind"] = json!(String::from_utf8_lossy(&item.effect_sig));
            let result = g.command_contact(self.source, by, who, &effect);
            out["controlled"] = json!(result.is_ok());
            match result {
                Err(reason) => out["reason"] = json!(reason),
                Ok(listener) => {
                    out["listener"] = json!(listener);
                    out["reason"] = json!("applied");
                    out["remaining"] = json!(g.active_command(who).map_or(0., |row| row.remaining.as_secs_f32()));
                    if self.def.awards_xp() {
                        if let (Some(m), Some(pc)) = (catalog.effect_by_sig(item.effect_sig), g.player.oblivion.as_mut()) {
                            pc.add_skill_xp(m.school.as_skill(), m.school.cast_xp());
                        }
                    }
                }
            }
            return out;
        }
        use crate::oblivion_magic::ActorImpact;
        if effect.kind == Some(MgefKind::Charm) {
            out["disposition_before"] = json!(crate::oblivion_scripts::effective_disposition(g, who, by));
        }
        match g.apply_oblivion_actor_impact(self.source, by, who, &effect) {
            Some(ActorImpact::Script { started, listener }) => {
                out["started"] = json!(started);
                out["listener"] = json!(listener);
            }
            Some(ActorImpact::Fatigue(amount)) => out["restored"] = json!(amount),
            Some(ActorImpact::Charm(bonus)) => {
                out["bonus"] = json!(bonus);
                out["duration"] = json!(effect.duration_secs);
                out["disposition"] = json!(crate::oblivion_scripts::effective_disposition(g, who, by));
            }
            Some(ActorImpact::DrainHealthZero) => {
                out["health_delta"] = json!(0.0);
                out["duration"] = json!(0.0);
            }
            None => out["error"] = json!("unhandled actor impact"),
        }
        out
    }

    fn impact(&self, g: &mut Game<'_>, index: usize, hit: SpellHit, age: Option<f32>) -> Json {
        let item = &self.def.effects()[index];
        let catalog = g.data.headless_magic.as_deref().expect("admitted catalog");
        let mgef = catalog.effect_by_sig(item.effect_sig);
        let radius = resolve_delivery(item, mgef, self.def.ignores_los()).area_radius;
        let mut owners = vec![hit.owner];
        if radius > 0. {
            let candidates = if radius > DEFAULT_TOUCH_REACH {
                extended_contacts(self.geometry, g, self.aim.cell, hit, radius, self.def.ignores_los())
            } else {
                self.geometry.splash(g, self.aim.cell, hit, radius)
            };
            match candidates {
                Ok(extra) if self.extended && extra.len() >= MAX_EXTENDED_RECIPIENTS => {
                    return json!({"index":index,"landed":false,"error":"area recipient budget exceeded"});
                }
                Ok(extra) => owners.extend(extra),
                Err(e) => return json!({"index":index,"landed":false,"error":e}),
            }
        }
        // Own the complete contact set before any state change. As in
        // the live host, surface contacts precede living recipients.
        let mut direct = json!({"index":index,"landed":false,"reason":"obstructed","unlocked":false});
        let mut splash = Vec::new();
        let mut awarded = false;
        let mut seen = std::collections::BTreeSet::new();
        owners.sort_by_key(|owner| matches!(owner, SpellOwner::Actor(_)));
        for owner in owners {
            let id = match owner {
                SpellOwner::Object(id) | SpellOwner::Actor(id) => id,
                SpellOwner::Other => continue,
            };
            if !seen.insert(id) {
                continue;
            }
            // Keep the original set closed. A prior listener can remove a
            // recipient, move it out of range or shut a door. Never add
            // newly exposed targets to a partially dispatched slot.
            if radius > DEFAULT_TOUCH_REACH && seen.len() > 1 && owner != hit.owner {
                match extended_contacts(self.geometry, g, self.aim.cell, hit, radius, self.def.ignores_los()) {
                    Ok(current) if current.contains(&owner) => {}
                    Ok(_) => continue,
                    Err(e) => {
                        direct["error"] = json!(e);
                        break;
                    }
                }
            }
            let mut row = match owner {
                SpellOwner::Actor(_) => {
                    if age.is_some()
                        && !awarded
                        && g.living_spell_actor(id)
                        && self.def.awards_xp()
                        && matches!(MgefKind::from_sig(item.effect_sig), Some(MgefKind::ScriptEffect | MgefKind::Charm))
                    {
                        if let (Some(m), Some(pc)) = (mgef, g.player.oblivion.as_mut()) {
                            pc.add_skill_xp(m.school.as_skill(), m.school.cast_xp());
                        }
                        awarded = true;
                    }
                    self.actor_slot(g, id, index, hit.point, age)
                }
                SpellOwner::Object(_) => self.surface(g, index, id, age.is_some() && owner == hit.owner),
                SpellOwner::Other => continue,
            };
            row["effect"] = json!(g.data.effect_items[&self.source][index].effect);
            if owner == hit.owner {
                direct = row;
            } else {
                splash.push(row);
            }
        }
        direct["point"] = json!(hit.point);
        if radius > 0. {
            direct["radius"] = json!(radius);
            direct["splash"] = json!(splash);
        }
        direct
    }

    fn surface(&self, g: &mut Game<'_>, index: usize, id: FormId, projectile: bool) -> Json {
        let mut out = json!({"index":index,"object":id,"unlocked":false,"landed":false});
        if matches!(MgefKind::from_sig(self.def.effects()[index].effect_sig), Some(MgefKind::RestoreFatigue | MgefKind::Charm | MgefKind::CommandCreature | MgefKind::CommandHumanoid | MgefKind::DrainHealth)) {
            out["reason"] = json!("obstructed");
            return out;
        }
        let Some(sig) = object(g, id, self.aim.cell) else {
            out["reason"] = json!("unavailable");
            return out;
        };
        let slot = &g.data.effect_items[&self.source][index];
        let effect = slot.effect;
        let magnitude = slot.magnitude;
        let code = self.def.effects()[index].effect_sig;
        out["effect"] = json!(effect);
        out["landed"] = json!(id == self.target);
        // The host has returned owned hit data and released its scene lock.
        if &code == b"SEFF" {
            let (started, listener) = g.dispatch_oblivion_slot(self.source, index, Some(PLAYER), id);
            out["started"] = json!(started);
            out["listener"] = json!(listener);
            return out;
        }
        out["listener"] = json!(g.on_magic_effect_hit_code(id, effect, Some(PLAYER)));
        // Live projectile OPEN checks the actual direct lock after contact.
        // lock_of includes untouched XLOC state without seeding a runtime lock.
        let lockable = sig == *b"DOOR" || sig == *b"CONT";
        if projectile
            && MgefKind::from_sig(code) == Some(MgefKind::Open)
            && lockable
            && object(g, id, self.aim.cell) == Some(sig)
        {
            let power = (magnitude as f32 * self.effectiveness).floor() as u8;
            if let Some(lock) = g.world.lock_of(id).filter(|l| l.locked) {
                out["level"] = json!(lock.level);
                if lock.level < 100 && power >= lock.level {
                    match g.world.unlock(id) {
                        Ok(()) => out["unlocked"] = json!(true),
                        Err(e) => out["error"] = json!(e.to_string()),
                    }
                }
            }
        }
        out
    }

    fn projectiles(&self, g: &mut Game<'_>, speed: f32, count: usize) -> Vec<Json> {
        let mut out = vec![Json::Null; count];
        let mut elapsed = 0.;
        let mut from = self.aim.eye;
        let reason = loop {
            if g.paused() {
                break "interrupted";
            }
            let age = Some(elapsed);
            let dt = (g.cfg.frame_seconds as f32).min(LIFETIME - elapsed);
            frame(g);
            if g.paused() {
                break "interrupted";
            }
            let length = dt * speed;
            elapsed += dt;
            // Homogeneous slots travel together. Re-query after each
            // callback, as a script can disable the first obstacle.
            for (index, result) in out.iter_mut().enumerate() {
                if !result.is_null() {
                    continue;
                }
                if g.paused() {
                    break;
                }
                *result = match self.geometry.ray(g, self.aim, from, length) {
                    Ok(Some(hit)) => self.impact(g, index, hit, age),
                    Ok(None) => continue,
                    Err(e) => json!({"index":index,"landed":false,"error":e}),
                };
            }
            if out.iter().all(|v| !v.is_null()) {
                return out;
            }
            if elapsed >= LIFETIME {
                break "miss";
            }
            from = std::array::from_fn(|i| from[i] + length * self.aim.direction[i]);
        };
        for (index, result) in out.iter_mut().enumerate() {
            if result.is_null() {
                *result = json!({"index":index,"reason":reason,"landed":false});
            }
        }
        out
    }
}

struct PreparedCast {
    aim: SpellAim,
    target: FormId,
    actor_target: bool,
    speed: f32,
    extended: bool,
    touch: Option<SpellHit>,
    command: bool,
}

fn prepare_aim_and_contacts(
    g: &Game<'_>,
    geometry: &dyn SpellGeometry,
    catalog: &OblivionMagicData,
    def: CastSource<'_>,
    source_id: FormId,
    slots: &[crate::data::EffectItem],
    target: FormId,
    cell: FormId,
) -> Result<PreparedCast, String> {
    let data = g.data;
    let actor_target = target != PLAYER && g.living_spell_actor(target) && g.cell_of(target) == Some(cell);
    if !actor_target {
        object(g, target, cell).ok_or("requires a loaded non-actor target")?;
    }
    let effects = def.effects();
    let mut area = 0f32;
    let mut delivery = None;
    for (index, (item, slot)) in effects.iter().zip(slots).enumerate() {
        let base = catalog.effect_by_sig(item.effect_sig).ok_or("missing magic effect")?;
        if base.form_id != slot.effect
            || !available(g, slot.effect)
            || data.sig(slot.effect) != Some(*b"MGEF")
            || data.mgef_by_fourcc.get(&item.effect_sig) != Some(&slot.effect)
            || item.duration != slot.duration
            || item.magnitude != slot.magnitude
            || item.area != slot.area
            || !slot.conditions.is_empty()
        {
            return Err("unresolved or mismatched spell slot".into());
        }
        let kind = MgefKind::from_sig(item.effect_sig);
        let drhe_dur0 = !def.is_scroll() && kind == Some(MgefKind::DrainHealth) && item.duration == 0;
        if def.is_scroll() && matches!(kind, Some(MgefKind::Charm | MgefKind::CommandCreature | MgefKind::CommandHumanoid | MgefKind::DrainHealth)) {
            // `charm_effect` and `command_effect` are SPEL-only lookups; DRHE dur=0 is spell-only (#127B1).
            return Err("unsupported aimed scroll effect".into());
        }
        if actor_target && !drhe_dur0 && !matches!(kind, Some(MgefKind::ScriptEffect | MgefKind::RestoreFatigue | MgefKind::Charm | MgefKind::CommandCreature | MgefKind::CommandHumanoid)) {
            return Err(if kind == Some(MgefKind::DrainHealth) {
                "unsupported drain health duration"
            } else {
                "effect requires a non-actor target"
            }.into());
        }
        match kind {
            Some(MgefKind::DrainHealth) if drhe_dur0 => {}
            Some(MgefKind::DrainHealth) => return Err("unsupported drain health duration".into()),
            Some(MgefKind::CommandCreature | MgefKind::CommandHumanoid)
                if actor_target && g.command_effect(source_id).is_some() && g.command_base(target).is_some() => {}
            Some(MgefKind::Charm) if actor_target && g.charm_effect(source_id).is_some() => {}
            Some(MgefKind::RestoreFatigue)
                if actor_target && item.delivery == CastDelivery::OnTouch && item.duration == 0 =>
            {
                let value = crate::functions::actor::inspect_actor_value(g, target, OblivionAv::Fatigue.to_game_av_code())?;
                if !value.is_finite() {
                    return Err("unavailable actor fatigue".into());
                }
            }
            Some(MgefKind::ScriptEffect) => {
                let script = data.script_effects.get(&(source_id, index)).ok_or("missing script effect")?.script;
                if !available(g, script) || data.sig(script) != Some(*b"SCPT") || data.enabled_script(script).is_none() {
                    return Err("missing script effect program".into());
                }
            }
            Some(
                MgefKind::Open
                | MgefKind::FireDamage
                | MgefKind::FrostDamage
                | MgefKind::ShockDamage
                | MgefKind::DamageMagicka
                | MgefKind::FortifyMagicka,
            ) => {}
            _ => return Err("unsupported aimed effect".into()),
        }
        let spec = resolve_delivery(item, Some(base), def.ignores_los());
        let speed = spec.projectile_speed;
        let reach = match spec.delivery {
            CastDelivery::OnTarget => speed * LIFETIME,
            CastDelivery::OnTouch => spec.touch_reach,
            CastDelivery::OnSelf => return Err("self delivery cannot be aimed".into()),
        };
        // Resolve NoArea before choosing the provider contract.
        if spec.area_radius != 0. {
            if !(kind == Some(MgefKind::ScriptEffect) || drhe_dur0)
                || spec.delivery != CastDelivery::OnTarget
                || !spec.area_radius.is_finite()
                || spec.area_radius < 0.
            {
                return Err("unsupported area delivery".into());
            }
            area = area.max(spec.area_radius);
        }
        if !reach.is_finite() || reach <= 0. || delivery.is_some_and(|prior| prior != (speed, reach)) {
            return Err("unsupported area, mixed delivery or range".into());
        }
        delivery = Some((speed, reach));
    }
    let (speed, reach) = delivery.ok_or("empty spell")?;
    if !g.cfg.frame_seconds.is_finite() || g.cfg.frame_seconds < 0.0001 {
        return Err("unsupported frame duration".into());
    }
    let extended = area > DEFAULT_TOUCH_REACH;
    if extended {
        // One ray per active slot per frame, plus one rounding frame.
        let flight = (f64::from(LIFETIME) / g.cfg.frame_seconds).ceil() as usize + 1;
        if slots.len() > MAX_AREA_SLOTS || flight.saturating_mul(slots.len()) > 8192 {
            return Err("area slot or flight budget exceeded".into());
        }
    }
    let aim = geometry.aim(g, target, reach)?;
    if aim.cell != cell
        || !aim.eye.into_iter().chain(aim.direction).all(f32::is_finite)
        || (aim.direction.iter().map(|x| x * x).sum::<f32>() - 1.).abs() > 1e-4
    {
        return Err("invalid spell aim".into());
    }
    // An aimed Charm or Command requires a clear direct actor contact before payment.
    // Projectiles still resolve again against the actual scene in flight.
    let command = matches!(MgefKind::from_sig(effects[0].effect_sig),
        Some(MgefKind::CommandCreature | MgefKind::CommandHumanoid));
    if speed > 0. && (effects[0].effect_sig == *b"CHRM" || command)
        && geometry.ray(g, aim, aim.eye, reach)?.is_none_or(|h| h.owner != SpellOwner::Actor(target))
    {
        return Err(if command { "command requires a clear actor contact" } else { "charm requires a clear actor contact" }.into());
    }
    let mut recipients = vec![];
    if actor_target {
        recipients.push(target);
    }
    if area > 0. {
        let hit = geometry.ray(g, aim, aim.eye, reach)?.ok_or("missing initial area contact")?;
        if extended {
            let expected = if actor_target { SpellOwner::Actor(target) } else { SpellOwner::Object(target) };
            if hit.owner != expected {
                return Err("area contact changed before release".into());
            }
            // Distinct radii can have different recipients. Validate each
            // before paying, including local siblings with their original LOS.
            for item in effects {
                let delivery = resolve_delivery(item, catalog.effect_by_sig(item.effect_sig), def.ignores_los());
                if delivery.area_radius > DEFAULT_TOUCH_REACH {
                    extended_contacts(geometry, g, cell, hit, delivery.area_radius, delivery.ignores_los)?;
                } else if delivery.area_radius > 0. {
                    let local = geometry.splash(g, cell, hit, delivery.area_radius)?;
                    if local.len() >= MAX_EXTENDED_RECIPIENTS {
                        return Err("area recipient budget exceeded".into());
                    }
                    for owner in local {
                        if let SpellOwner::Actor(id) = owner {
                            recipients.push(id);
                        }
                    }
                }
            }
        } else {
            for owner in geometry.splash(g, cell, hit, area)? {
                if let SpellOwner::Actor(id) = owner {
                    recipients.push(id);
                }
            }
        }
    }
    for id in recipients {
        if !g.living_spell_actor(id) || g.cell_of(id) != Some(cell) || g.spell_actor_snapshot(id, catalog).is_none() {
            return Err("actor snapshot unavailable".into());
        }
    }
    // A touch makes one physical contact for all slots. A script can
    // remove the power or post a menu during slot zero. Neither cancels
    // the later slots of this paid contact. Revalidate each recipient.
    let touch = if speed == 0. {
        let hit = geometry.ray(g, aim, aim.eye, reach)?.ok_or("lost touch contact")?;
        let expected = if actor_target {
            SpellOwner::Actor(target)
        } else {
            SpellOwner::Object(target)
        };
        if hit.owner != expected {
            return Err("touch contact changed".into());
        }
        Some(hit)
    } else {
        None
    };
    Ok(PreparedCast {
        aim,
        target,
        actor_target,
        speed,
        extended,
        touch,
        command,
    })
}

fn touch_rolls(time: f64, source: FormId) -> (f32, f32) {
    let seed = (time * 1000.) as u64 ^ u64::from(source.0);
    let roll = |s: u64| {
        let mut z = s.wrapping_add(0x9E37_79B9_7F4A_7C15);
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        (((z ^ (z >> 31)) >> 40) as f32) / ((1u32 << 24) as f32)
    };
    (roll(seed), roll(seed ^ 0xA5A5_5A5A))
}

pub(super) fn cast_scroll(
    g: &mut Game<'_>,
    name: &str,
    requested: &str,
    obs: &mut Map<String, Json>,
) -> Result<(), String> {
    let data = g.data;
    let catalog = data.headless_magic.as_deref().ok_or("missing magic catalog")?;
    let geometry = data
        .headless_navigation
        .as_deref()
        .and_then(|n| n.spell_geometry())
        .ok_or("aimed spell geometry unavailable")?;
    let valid = super::scroll::validate_carried(g, name)?;
    let book = valid.book;
    let source = valid.source;
    let ench = valid.ench;
    let slot_count = valid.slots.len();
    let target = resolve(g, requested)?;
    let cell = g.cell_of(PLAYER).ok_or("missing caster cell")?;
    let prepared = prepare_aim_and_contacts(
        g,
        geometry,
        catalog,
        CastSource::Scroll(ench),
        source,
        valid.slots,
        target,
        cell,
    )?;
    super::scroll::consume(g, book)?;
    let cast = Cast {
        touch_rolls: touch_rolls(g.time, source),
        cost: 0.0,
        geometry,
        aim: prepared.aim,
        source,
        target: prepared.target,
        effectiveness: 1.0,
        def: CastSource::Scroll(ench),
        extended: prepared.extended,
    };
    let start = g.frame;
    let impacts = match prepared.touch {
        Some(hit) => (0..slot_count).map(|index| cast.impact(g, index, hit, None)).collect(),
        None => cast.projectiles(g, prepared.speed, slot_count),
    };
    obs.insert("item".into(), json!(book.to_string()));
    obs.insert("source".into(), json!(source.to_string()));
    obs.insert("target".into(), json!(prepared.target));
    obs.insert("magicka_cost".into(), json!(0.0));
    obs.insert("delivery".into(), json!(ench.effects[0].delivery));
    obs.insert("committed".into(), json!(true));
    obs.insert("frames".into(), json!(g.frame - start));
    obs.insert("impacts".into(), json!(impacts));
    Ok(())
}

pub(super) fn cast(g: &mut Game<'_>, name: &str, requested: &str, obs: &mut Map<String, Json>) -> Result<(), String> {
    let data = g.data;
    let catalog = data.headless_magic.as_deref().ok_or("TES4 spell catalog unavailable")?;
    let geometry = data
        .headless_navigation
        .as_deref()
        .and_then(|n| n.spell_geometry())
        .ok_or("aimed spell geometry unavailable")?;
    let id = resolve(g, name)?;
    let spell = catalog.spells.get(&id).ok_or("spell absent from TES4 catalog")?;
    if spell.form_id != id || !available(g, id) || data.sig(id) != Some(*b"SPEL") || !spell.spell_type.is_player_castable() {
        return Err("not a player-castable spell".into());
    }
    let target = resolve(g, requested)?;
    let pc = g.player.oblivion.as_ref().ok_or("no TES4 character")?;
    let state = g.player.oblivion_magic.as_ref().ok_or("no TES4 magic state")?;
    if g.paused()
        || g.is_dead(PLAYER)
        || !pc.health.is_finite()
        || pc.health <= 0.0
        || !pc.magicka.is_finite()
        || !pc.fatigue.is_finite()
        || g.player.controls_disabled[1]
        || g.oblivion_scripts.riding_horse
        || g.other.drivables.horses.mounted.is_some()
        || state.silenced
        || state.paralyzed
    {
        return Err("player cannot cast now".into());
    }
    let extra = g.extra.get(&PLAYER);
    if extra.is_some_and(|e| e.removed_spells.contains(&id))
        || !(pc.known_spells.contains(&id)
            || extra.is_some_and(|e| e.spells.contains(&id))
            || data.actors.get(&FormId::PLAYER_BASE).is_some_and(|a| a.spells.contains(&id)))
    {
        return Err("player does not know this spell".into());
    }
    if spell.spell_type == SpellType::Power && !state.can_use_greater_power(id) {
        return Err("power on cooldown".into());
    }

    let slots = data.effect_items.get(&id).ok_or("missing spell effects")?;
    if slots.is_empty() || slots.len() != spell.effects.len() {
        return Err("incomplete spell effects".into());
    }
    let mut heavy = false;
    let mut light = false;
    if let Some(inv) = g.world.peek(PLAYER).and_then(|s| s.inventory.as_ref()) {
        for item in inv.equipped_iter().filter(|&i| data.sig(i) == Some(*b"ARMO")) {
            if let Some(armor) = g.world.forms.item(item) {
                if armor.armor_class == ArmorClass::Heavy {
                    heavy = true;
                } else {
                    light = true;
                }
            }
        }
    }
    let effectiveness = if spell.spell_type == SpellType::Spell {
        armor_spell_effectiveness(
            heavy,
            light,
            pc.skill(OblivionSkill::HeavyArmor),
            pc.skill(OblivionSkill::LightArmor),
        )
    } else {
        1.0
    };

    let cell = g.cell_of(PLAYER).ok_or("missing caster cell")?;
    let def = CastSource::Spell(spell);
    let prepared = prepare_aim_and_contacts(g, geometry, catalog, def, id, slots, target, cell)?;
    // Commands award XP only after the actual recipient passes the level and kind checks.

    let paid = oblivion_cast_spell(
        g,
        spell,
        catalog,
        effectiveness,
        prepared.actor_target && prepared.speed == 0. && !prepared.command,
    )
    .map_err(|e| e.to_string())?;
    let state = g.player.oblivion_magic.as_mut().expect("validated magic state");
    state.break_invisibility_on_action(false);
    if spell.spell_type == SpellType::Power {
        state.trigger_greater_power(id);
    }
    let cast = Cast {
        touch_rolls: touch_rolls(g.time, id),
        cost: paid.magicka_cost,
        geometry,
        aim: prepared.aim,
        source: id,
        target: prepared.target,
        effectiveness: paid.effectiveness,
        def,
        extended: prepared.extended,
    };
    let start = g.frame;
    let impacts = match prepared.touch {
        Some(hit) => (0..slots.len()).map(|index| cast.impact(g, index, hit, None)).collect(),
        None => cast.projectiles(g, prepared.speed, slots.len()),
    };
    obs.insert("spell".into(), json!(id));
    obs.insert("target".into(), json!(prepared.target));
    obs.insert("magicka_cost".into(), json!(paid.magicka_cost));
    obs.insert("delivery".into(), json!(spell.effects[0].delivery));
    obs.insert("committed".into(), json!(true));
    obs.insert("frames".into(), json!(g.frame - start));
    obs.insert("impacts".into(), json!(impacts));
    Ok(())
}
