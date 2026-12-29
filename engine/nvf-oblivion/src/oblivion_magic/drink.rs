//! A pilot owns only its receipt. Dropping the step cancels undelivered input.
//! Human and scripted inventory input commit through the same magic system.
use super::*;
use crate::oblivion_menu::live_submenus::OblivionSubmenuOverlay;
use bevy::ecs::system::SystemParam;
use nvf_play::{
    control::ControlLocks, loading::Loading, menu::ActiveMenu, pause::Paused, wait::WaitMenu,
};
use std::sync::{Arc, OnceLock, Weak};

pub type Receipt = Arc<OnceLock<Result<usize, String>>>;

#[derive(Message)]
pub(super) struct CheckedDrink {
    pub(super) request: OblivionPotionDrinkRequest,
    pub(super) epoch: u64,
    pub(super) reply: Weak<OnceLock<Result<usize, String>>>,
}

#[derive(SystemParam)]
pub(super) struct Admission<'w> {
    state: Option<Res<'w, State<PlayState>>>,
    locks: Option<Res<'w, ControlLocks>>,
    active: Option<Res<'w, ActiveMenu>>,
    wait: Option<Res<'w, WaitMenu>>,
    overlay: Option<Res<'w, OblivionSubmenuOverlay>>,
    modal: Option<Res<'w, nvf_play::ExternalModalOverlay>>,
    paused: Option<Res<'w, Paused>>,
    loading: Option<Res<'w, Loading>>,
}

impl Admission<'_> {
    pub(super) fn allowed(&self) -> bool {
        self.state
            .as_deref()
            .is_some_and(|s| *s.get() == PlayState::Playing)
            && self.locks.as_deref().is_some_and(|c| !c.any())
            && !self.active.as_deref().is_some_and(|m| m.0.is_some())
            && !self.wait.as_deref().is_some_and(WaitMenu::is_open)
            && !self.overlay.as_deref().is_some_and(|m| m.active.is_some())
            && !self.modal.as_deref().is_some_and(|m| m.0)
            && !self.paused.as_deref().is_some_and(|p| p.0)
            && !self.loading.as_deref().is_some_and(Loading::active)
    }
}

pub(super) fn player_ready(g: &fnv_game::Game<'_>) -> bool {
    g.is_oblivion()
        && !g.loading
        && !g.in_menu()
        && g.dialogue.is_none()
        && !g.is_dead(FormId::PLAYER_REF)
        && !g.is_out_cold(FormId::PLAYER_REF)
        && g.player
            .oblivion
            .as_ref()
            .is_some_and(|ch| ch.health.is_finite() && ch.health > 0.)
        && !g.player.controls_disabled.iter().any(|&v| v)
}

// Classification at both inventory entry points depends on the resolved
// effects and food bit. Translated display strings carry no type information.
pub(crate) fn poison(p: &PotionDef, d: &OblivionMagicData) -> bool {
    !p.is_food()
        && !p.effects.is_empty()
        && p.effects.iter().all(|e| {
            d.effect_by_sig(e.effect_sig)
                .is_some_and(OblivionMagicEffectDef::is_harmful)
        })
}

pub(crate) fn request(
    sim: &SimState,
    data: &OblivionMagicData,
    id: FormId,
) -> Result<OblivionPotionDrinkRequest, String> {
    let pot = data.potions.get(&id).ok_or("expected a drinkable potion")?;
    if pot.form_id != id
        || sim.forms.sig(id).is_some_and(|sig| sig != *b"ALCH")
        || pot.effects.is_empty()
        || poison(pot, data)
    {
        return Err("not a drinkable potion".into());
    }
    if sim
        .world
        .inspect_inventory(FormId::PLAYER_REF)
        .map(|i| i.count(id))
        .unwrap_or(0)
        < 1
    {
        return Err("drink is not carried".into());
    }
    Ok(OblivionPotionDrinkRequest { potion_id: id })
}

pub(crate) fn queue(world: &mut World, actor: Option<&str>, item: &str) -> Result<Receipt, String> {
    let allowed = world
        .run_system_cached(|gate: Admission| gate.allowed())
        .unwrap_or(false);
    if !allowed {
        return Err("consume requires active play and controls".into());
    }
    let (epoch, id) = world
        .get_resource::<ScriptState>()
        .and_then(|s| s.rt.as_ref())
        .ok_or("consume requires live scripts")
        .and_then(|rt| -> Result<_, &str> {
            let g = &rt.game;
            if !player_ready(g) {
                return Err("consume requires a live TES4 player");
            }
            if let Some(raw) = actor {
                if fnv_game::runner::resolve(g, raw).ok() != Some(FormId::PLAYER_REF) {
                    return Err("consume only supports the player");
                }
            }
            Ok((
                rt.session_epoch(),
                fnv_game::runner::resolve(g, item).map_err(|_| "unknown drink")?,
            ))
        })?;
    if let Some(lo) = world.get_resource::<PlayWorld>().map(|pw| pw.lo) {
        if let Some(mut runtime) = world.get_resource_mut::<OblivionMagicRuntime>() {
            runtime.ensure_loaded(lo);
        }
    }
    let sim = world
        .get_resource::<SimState>()
        .ok_or("inventory unavailable")?;
    let data = world
        .get_resource::<OblivionMagicRuntime>()
        .and_then(|r| r.data.as_deref())
        .ok_or("magic catalog unavailable")?;
    let request = request(sim, data, id)?;
    let receipt = Receipt::default();
    world
        .write_message(CheckedDrink {
            request,
            epoch,
            reply: Arc::downgrade(&receipt),
        })
        .ok_or("drink consumer unavailable")?;
    Ok(receipt)
}
