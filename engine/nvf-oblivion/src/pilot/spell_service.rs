use super::*;
use crate::oblivion_functional_probe::button;
use crate::oblivion_menu::{
    live_submenus::{
        actor_spell_list_for_sale, player_gold_peek, ServiceStatusTone, SPELL_PURCHASE_VISIBLE_ROWS,
    },
    submenus::{OblivionDialogServiceButton, OblivionServiceKind},
    OblivionMenuCache,
};
use nvf_play::{script::ScriptState, sim::SimState};

fn game(world: &World) -> Option<&fnv_game::game::Game<'static>> {
    Some(&world.get_resource::<ScriptState>()?.rt.as_ref()?.game)
}

fn merchant(world: &World) -> Option<FormId> {
    match world
        .get_resource::<OblivionSubmenuOverlay>()?
        .active
        .as_ref()?
    {
        ActiveOblivionSubmenu::SpellPurchase(sp) => Some(sp.actor),
        _ => None,
    }
}

impl MenuProgress {
    /// On timeout the UI might no longer have a clickable Exit button.
    /// Release only the bound merchant card, never a replacement service.
    pub fn close_spell_service(world: &mut World, actor: FormId) {
        if merchant(world) == Some(actor)
            && !button::<SubmenuAction>(world, |a| matches!(a, SubmenuAction::Close))
        {
            world.resource_mut::<OblivionSubmenuOverlay>().close();
        }
    }
}

pub(super) fn drive(
    world: &mut World,
    progress: &mut MenuProgress,
    spell: Option<&str>,
    name: Option<&str>,
) -> Option<Result<(), String>> {
    let result = step(world, progress, spell, name);
    if result.is_some() {
        if let MenuProgress::BuyingSpell { actor, .. } = progress {
            MenuProgress::close_spell_service(world, *actor);
        }
    }
    result
}

fn step(
    world: &mut World,
    progress: &mut MenuProgress,
    spell: Option<&str>,
    name: Option<&str>,
) -> Option<Result<(), String>> {
    if !game(world).is_some_and(|g| g.is_oblivion()) {
        return Some(Err("buy_spell requires live TES4 dialogue".into()));
    }
    if let Some(play) = world.get_resource::<nvf_play::PlayWorld>().copied() {
        if let Some(mut cache) = world.get_resource_mut::<OblivionMenuCache>() {
            cache.ensure_loaded(Some(&play));
        }
    }
    let g = game(world)?;
    let Some(actor) = g.dialogue_actor() else {
        return Some(Err("no spell merchant conversation".into()));
    };
    let Some(cache) = world.get_resource::<OblivionMenuCache>() else {
        return Some(Err("missing spell catalog".into()));
    };
    let sim = world.get_resource::<SimState>();
    let rows = actor_spell_list_for_sale(Some(g), sim, actor, &cache.magic);
    let Some(index) = fnv_game::oblivion_magic::purchase::select(&rows, &cache.magic, spell, name) else {
        return Some(Err("buy_spell requires exactly one matching merchant spell".into()));
    };
    let (id, _, cost) = rows[index];
    let serial = g.dialogue_serial;
    let active = world
        .get_resource::<OblivionSubmenuOverlay>()?
        .active
        .as_ref();
    if matches!(progress, MenuProgress::Ready) {
        if active.is_some() && merchant(world) != Some(actor) {
            return Some(Err("another service is active".into()));
        }
        if active.is_none()
            && !button::<OblivionDialogServiceButton>(world, |b| {
                b.enabled && b.actor == actor && b.kind == OblivionServiceKind::SpellMerchant
            })
        {
            return None;
        }
        *progress = MenuProgress::BuyingSpell {
            actor,
            serial,
            id,
            cost,
        };
        return None;
    }
    if !matches!(progress, MenuProgress::BuyingSpell { actor:a, serial:s, id:i, cost:c } if (*a,*s,*i,*c)==(actor,serial,id,cost))
    {
        return Some(Err("spell merchant or quote changed".into()));
    }
    let ActiveOblivionSubmenu::SpellPurchase(sp) = active? else {
        return Some(Err("spell service replaced".into()));
    };
    if sp.actor != actor {
        return Some(Err("spell merchant changed".into()));
    }
    let page = SPELL_PURCHASE_VISIBLE_ROWS;
    if !(sp.scroll_offset..sp.scroll_offset + page).contains(&index) {
        let direction = if index < sp.scroll_offset { -1 } else { 1 };
        button::<SubmenuAction>(
            world,
            |a| matches!(a, SubmenuAction::ScrollList { column:0, delta } if *delta == direction * page as i32),
        );
        return None;
    }
    // Pointer observers run synchronously. Never retry a dispatched purchase.
    let before = player_gold_peek(sim);
    if !button::<SubmenuAction>(
        world,
        |a| matches!(a, SubmenuAction::SpellBuy(q) if (q.seller,q.serial,q.spell,q.cost)==(actor,serial,id,cost)),
    ) {
        return None;
    }
    let after = player_gold_peek(world.get_resource::<SimState>());
    let status = world
        .get_resource::<OblivionSubmenuOverlay>()
        .and_then(|overlay| match overlay.active.as_ref()? {
            ActiveOblivionSubmenu::SpellPurchase(sp) => sp.status.as_ref(),
            _ => None,
        });
    let learned = game(world)
        .and_then(|g| g.player.oblivion.as_ref())
        .is_some_and(|pc| pc.known_spells.iter().filter(|s| **s == id).count() == 1);
    Some(match status {
        Some(r) if r.tone == ServiceStatusTone::Error => Err(r.message.clone()),
        Some(_) if learned && before.checked_sub(cost) == Some(after) => Ok(()),
        _ => Err("spell purchase was not confirmed".into()),
    })
}
