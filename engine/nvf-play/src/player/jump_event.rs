use fnv_extender::traits::*;
use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use fnv_phys::character::CharacterStep;
use fnv_sim::FormId;

use crate::script::{with_world, ScriptState};
use crate::sim::SimState;

#[derive(Message)]
pub(super) struct JumpStarted(FormId);

#[derive(SystemParam)]
pub(super) struct JumpEvents<'w> {
    script: Option<Res<'w, ScriptState>>,
    out: MessageWriter<'w, JumpStarted>,
}

impl JumpEvents<'_> {
    pub(super) fn record(&mut self, actor: FormId, step: &CharacterStep) {
        let wants_oblivion = nvf_assets::data::oblivion_game() && actor == FormId::PLAYER_REF;
        if step.jump_started
            && (wants_oblivion
                || self.script.as_deref().and_then(|s| s.rt.as_ref()).is_some_and(|rt| {
                    rt.game.has_itr_jump_start_handlers()
                        || (actor == FormId::PLAYER_REF && rt.game.has_showoff_player_jump_handlers())
                }))
        {
            self.out.write(JumpStarted(actor));
        }
    }
}

pub(super) fn dispatch(mut jumps: MessageReader<JumpStarted>, mut script: Option<ResMut<ScriptState>>, mut sim: Option<ResMut<SimState>>) {
    for &JumpStarted(actor) in jumps.read() {
        if let (Some(rt), Some(sim)) = (script.as_deref_mut().and_then(|s| s.rt.as_mut()), sim.as_deref_mut()) {
            // Oblivion player jump drains fatigue once on real physics takeoff
            // (30.0 base, halved at Acrobatics >= 75) and awards Acrobatics jump XP.
            if nvf_assets::data::oblivion_game() && actor == FormId::PLAYER_REF {
                if let Some(obl) = rt.game.player.oblivion.as_mut() {
                    let cost = fnv_game::oblivion_living_world::acrobatics_jump_fatigue_cost(
                        obl.skill(fnv_game::oblivion_rpg::OblivionSkill::Acrobatics),
                    );
                    obl.fatigue = (obl.fatigue - cost).max(0.0);
                    let _ = fnv_game::oblivion_living_world::apply_skill_use_event(
                        obl,
                        fnv_game::oblivion_living_world::SkillUseEvent::AcrobaticsJump,
                    );
                }
            }
            with_world(rt, sim, |rt| {
                if rt.game.has_itr_jump_start_handlers() {
                    rt.game.itr_jump_start(actor);
                }
                if actor == FormId::PLAYER_REF && rt.game.has_showoff_player_jump_handlers() {
                    rt.game.showoff_player_jump();
                }
            });
        }
    }
}

#[cfg(test)]
mod tests;
