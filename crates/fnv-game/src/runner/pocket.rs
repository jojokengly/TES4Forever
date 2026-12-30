//! One adjacent, standalone TES4 selection. No host menu or saved session.
use super::{json, FormId, Game, Json, Map};
use crate::awareness::position;
use crate::oblivion_systems::{report_player_incident, CrimeKind};
use fnv_sim::{forms::ItemKind, settings::Setting, Inventory, Pick};

const PLAYER: FormId = FormId::PLAYER_REF;

pub(super) fn crouched<T>(
    g: &mut Game<'_>,
    f: impl FnOnce(&mut Game<'_>) -> Result<T, String>,
) -> Result<T, String> {
    let prior = g.senses.motion.get(&PLAYER).copied();
    let mut motion = prior.unwrap_or_default();
    motion.sneaking = true;
    g.set_motion(PLAYER, motion);
    let result = f(g);
    match prior {
        Some(m) => g.set_motion(PLAYER, m),
        None => g.forget_motion(PLAYER),
    }
    result
}

#[derive(PartialEq)]
struct Contact {
    cell: FormId,
    base: FormId,
    actor: [f32; 3],
    player: [f32; 3],
}

fn contact(g: &mut Game<'_>, v: FormId) -> Result<Contact, String> {
    if g.loading
        || g.in_menu()
        || g.dialogue_actor().is_some()
        || g.rest.time_passing()
        || g.controls_locked().into_iter().any(|x| x)
        || !g.present(PLAYER)
        || g.is_dead(PLAYER)
        || g.is_out_cold(PLAYER)
        || g.player
            .oblivion
            .as_ref()
            .is_none_or(|pc| !pc.health.is_finite() || pc.health <= 0.)
        || g.player_in_combat()
        || !g.living_spell_actor(v)
        || g.is_out_cold(v)
        || g.extra
            .get(&v)
            .is_some_and(|e| e.destroyed || e.unconscious)
        || g.awareness.get(v).is_some_and(|a| a.state.in_combat())
        || g.pickpocket_refusal(v).is_some()
    {
        return Err("pickpocket unavailable".into());
    }
    let cell = g.cell_of(PLAYER).ok_or("player has no cell")?;
    let player = position(g, PLAYER).ok_or("missing player pose")?;
    let actor = position(g, v).ok_or("missing actor pose")?;
    let Some(Setting::Int(reach)) = g.world.setting_value("iActivatePickLength") else {
        return Err("missing activation reach".into());
    };
    let distance = (0..3)
        .map(|i| (actor[i] - player[i]).powi(2))
        .sum::<f32>()
        .sqrt();
    if g.cell_of(v) != Some(cell)
        || *reach <= 0
        || !distance.is_finite()
        || distance > *reach as f32
        || !g
            .data
            .headless_navigation
            .as_ref()
            .is_some_and(|nav| nav.contact(g, PLAYER, v))
    {
        return Err("no supported pickpocket contact".into());
    }
    Ok(Contact {
        cell,
        player,
        actor,
        base: g.spell_actor_base(v).ok_or("missing actor")?,
    })
}

pub(super) struct Opening {
    victim: FormId,
    at: Contact,
    inventory: Inventory,
}

pub(super) fn open(g: &mut Game<'_>, victim: FormId) -> Result<Opening, String> {
    let at = contact(g, victim)?;
    g.pocket_hand(victim)?;
    if at != contact(g, victim)? {
        return Err("activation moved".into());
    }
    let inventory = g
        .world
        .inventory_mut(victim)
        .map_err(|e| e.to_string())?
        .clone();
    Ok(Opening {
        victim,
        at,
        inventory,
    })
}

impl Opening {
    pub(super) fn take(
        self,
        g: &mut Game<'_>,
        item: FormId,
        obs: &mut Map<String, Json>,
    ) -> Result<(), String> {
        let v = self.victim;
        if contact(g, v)? != self.at
            || g.world.inspect_inventory(v).map_err(|e| e.to_string())? != &self.inventory
        {
            return Err("stale pocket".into());
        }
        let forms = g.world.forms;
        let def = forms.item(item).ok_or("missing inventory item")?;
        if !def.listed(false)
            || g.world.effective_non_playable(item)
            || g.world.is_quest_item(item)
            || g.data
                .form_flags
                .get(&item)
                .is_some_and(|flags| flags & fnv_esm::raw::record_flags::DELETED != 0)
            || forms
                .get(item)
                .is_none_or(|b| b.name.as_deref().is_none_or(|n| n.trim().is_empty()))
        {
            return Err("unavailable pocket item".into());
        }
        // Match the live row key. A base-only request cannot choose among distinct rows.
        let mut row = None;
        let mut worn = false;
        for (_, extra, _) in self
            .inventory
            .groups()
            .filter(|(id, _, n)| *id == item && *n > 0)
        {
            let condition = matches!(def.kind, ItemKind::Weapon | ItemKind::Armor)
                .then(|| extra.condition_or_whole());
            let pick = Pick::row(condition, extra.mods);
            if extra.live || row.is_some_and(|r| r != pick) {
                return Err("ambiguous or live pocket row".into());
            }
            row = Some(pick);
            worn |= extra.equipped;
        }
        let pick = row.ok_or("missing pocket row")?;
        if self.inventory.count_at(item, pick) <= 0 {
            return Err("no transferable units".into());
        }
        if worn && !g.pickpocket_worn(v) {
            return Err("worn pocket row".into());
        }
        let value = f64::from(def.worth().unwrap_or(0).max(0));
        let weight = f64::from(def.weight.unwrap_or(0.).max(0.));
        let crime_value = def.value.unwrap_or(0).max(0);
        let rules = g.pickpocket_settings();
        let (thief, target) = g.pickpocket_skills(v);
        let chance = match g.pickpocket_overhaul(v) {
            Some(o) => o.chance(&rules, value, weight, worn),
            None => rules.chance(thief, target, value),
        };
        // Same strict comparison as Steal::unnoticed, with the saved game stream.
        // Match SplitMix::next_f32 precision using one saved ChaCha word.
        use rand_core::RngCore;
        let uniform = (g.rng.next_u32() >> 8) as f32 / (1u32 << 24) as f32;
        let roll = uniform * 100.;
        let success = roll < chance as f32;
        if success {
            let count = g
                .world
                .transfer_at(v, PLAYER, item, 1, pick)
                .map_err(|e| e.to_string())?;
            if count != 1 {
                return Err("pocket transfer failed".into());
            }
            g.transferred_item_events(v, PLAYER, item, 1);
            g.pickpocket_took(v, item, 1);
            if g.tweaks.pickpocket_overhaul && g.tweaks.pp_reward_xp {
                let xp = g
                    .pickpocket_overhaul(v)
                    .map_or(0., |o| o.xp(f64::from(crime_value), weight));
                if xp > 0. {
                    crate::experience::award(g, crate::experience::Source::Pickpocket, xp);
                }
            }
        } else {
            g.pickpocket_caught(v);
            if !g.is_dead(v) && !g.extra.get(&v).is_some_and(|e| e.ignore_crime) {
                report_player_incident(g, CrimeKind::Pickpocket, crime_value, Some(v), &[v]);
            }
        }
        obs.insert(
            "outcome".into(),
            json!(if success { "taken" } else { "caught" }),
        );
        obs.insert("victim".into(), json!(v));
        obs.insert("item".into(), json!(item));
        obs.insert("chance".into(), json!(chance));
        obs.insert("roll".into(), json!(roll));
        obs.insert("transferred".into(), json!(u8::from(success)));
        obs.insert("remaining".into(), json!(g.world.item_count(v, item).ok()));
        obs.insert(
            "carried".into(),
            json!(g.world.item_count(PLAYER, item).ok()),
        );
        Ok(())
    }
}
