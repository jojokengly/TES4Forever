//! Save hook for Radiant AI progress and transient NPC timers.
use crate::ai::{OblivionAiSystemState, OblivionNpcAiState};
use bevy::prelude::*;
use fnv_sim::FormId;
use crate::oblivion_ai_save::{hook, AiPayload, AiPersistence, NpcProgress};

pub struct AiSavePlugin;

impl Plugin for AiSavePlugin {
    fn build(&self, app: &mut App) {
        nvf_play::save::add_save_hook(app, hook::<OblivionAiSystemState>());
    }
}

impl AiPersistence for OblivionAiSystemState {
    fn save_payload(&self) -> AiPayload {
        let mut merged: std::collections::BTreeMap<FormId, NpcProgress> = self
            .dormant_npcs
            .iter()
            .map(|(&id, p)| {
                (
                    id,
                    NpcProgress {
                        id: p.id,
                        pos: p.pos,
                        completed: p.completed.clone(),
                        count: p.count,
                        unconscious: p.unconscious,
                        chatter: p.chatter,
                        provoked: p.provoked,
                    },
                )
            })
            .collect();
        for (&id, npc) in &self.npcs {
            merged.insert(
                id,
                NpcProgress {
                    id: id.0,
                    pos: npc.pos,
                    completed: npc.completed_daily_packages.iter().copied().collect(),
                    count: npc.packages_completed,
                    unconscious: npc.unconscious_timer,
                    chatter: npc.chatter_cooldown,
                    provoked: npc.provoked,
                },
            );
        }
        AiPayload {
            bounty: self.player_bounty,
            completed_day: self.completed_daily_day,
            npcs: merged.into_values().collect(),
        }
    }

    fn restore_payload(&mut self, payload: AiPayload) {
        *self = Self::default();
        self.player_bounty = payload.bounty;
        self.completed_daily_day = payload.completed_day;
        self.current_calendar_day = payload.completed_day;
        for saved in payload.npcs {
            let id = FormId(saved.id);
            self.npcs.insert(
                id,
                OblivionNpcAiState {
                    form_id: id,
                    pos: saved.pos,
                    completed_daily_packages: saved.completed.into_iter().collect(),
                    packages_completed: saved.count,
                    unconscious_timer: saved.unconscious,
                    chatter_cooldown: saved.chatter,
                    provoked: saved.provoked,
                    ..Default::default()
                },
            );
        }
    }
}
