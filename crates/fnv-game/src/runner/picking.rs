//! A headless pick continues one ordinary player hand activation. It never opens
//! the container or follows the teleport, even on a successful roll.
use super::{FormId, Game, Json};
use crate::awareness::position;
use crate::lockpick::{self, Level, Opening};
use crate::oblivion_gmst::{OblivionGmstGameExt, OblivionGmstTable};
use crate::oblivion_rpg::{OblivionAttribute, OblivionSkill};
use crate::oblivion_systems::{award_security_xp, AutoAttemptResult, LockTier, LockpickSession};
use rand_core::RngCore;
use serde_json::json;

const PLAYER: FormId = FormId::PLAYER_REF;

#[derive(PartialEq)]
pub(super) struct Pending {
    target: FormId,
    source: FormId,
    cell: FormId,
    player_pos: [f32; 3],
    target_pos: [f32; 3],
    serial: u64,
    presence: u64,
    level: u8,
}

impl Pending {
    pub(super) fn capture(g: &Game, target: FormId) -> Option<Self> {
        let source = g.world.lock_source(target);
        let cell = g.cell_of(target)?;
        let player_pos = position(g, PLAYER)?;
        let target_pos = position(g, target)?;
        let level = g.world.lock_of(target)?.level;
        let base = crate::functions::base_of(g, target)?;
        // Same conservative headless origin reach as bed confirmation.
        let distance_sq = (0..3)
            .map(|i| (player_pos[i] - target_pos[i]).powi(2))
            .sum::<f32>();
        if !g.is_oblivion()
            || g.loading
            || g.in_menu()
            || g.is_dead(PLAYER)
            || !matches!(g.data.sig(base).as_ref(), Some(b"DOOR" | b"CONT"))
            || !g.present(target)
            || !g.present(source)
            || g.activation_refused(target)
            || g.activation_refused(source)
            || !g.loaded_cells.contains(&cell)
            || g.cell_of(PLAYER) != Some(cell)
            || !distance_sq.is_finite()
            || distance_sq > 150.0 * 150.0
            || !g.world.locked_against(PLAYER, target)
            || g.script_locked(target)
            || g.npc_owned_door_authorized(PLAYER, target)
            || level >= 100
        {
            return None;
        }
        Some(Self {
            target,
            source,
            cell,
            player_pos,
            target_pos,
            serial: g.world.lock_serial(),
            presence: g.world.presence_serial(),
            level,
        })
    }

    pub(super) fn attempt(
        self,
        g: &mut Game,
        limit: u32,
        obs: &mut super::Map<String, Json>,
    ) -> Result<(), String> {
        if !(1..=128).contains(&limit) {
            return Err("pick_lock requires 1 to 128 attempts".into());
        }
        if Self::capture(g, self.target).as_ref() != Some(&self) {
            return Err("lock activation expired".into());
        }
        let pc = g.player.oblivion.as_ref().ok_or("missing TES4 character")?;
        let security = pc.skill(OblivionSkill::Security);
        let luck = pc.attribute(OblivionAttribute::Luck);
        let Opening::Pick { level, pins, .. } =
            lockpick::attempt_opening(g, self.target, f32::from(security), false)
        else {
            return Err("lock cannot be picked or no tools available".into());
        };
        let tier = match level {
            Level::VeryEasy => LockTier::VeryEasy,
            Level::Easy => LockTier::Easy,
            Level::Average => LockTier::Average,
            Level::Hard => LockTier::Hard,
            Level::VeryHard => LockTier::VeryHard,
            Level::RequiresKey => return Err("requires key".into()),
        };
        let mut session = LockpickSession::new(tier, pins.max(0) as u32, lockpick::skeleton_key(g));
        let settings = OblivionGmstTable::from_game(g).ok_or("missing TES4 settings")?;
        let mut broken = 0;
        for attempt in 1..=limit {
            let roll = (g.rng.next_u32() >> 8) as f32 / 16_777_216.0 * 100.0;
            match session.auto_attempt_with_gmst(security, luck, roll, &settings) {
                AutoAttemptResult::Unlocked { security_xp, .. } => {
                    award_security_xp(g, security_xp);
                    lockpick::opened(g, self.target, level, true);
                    g.player_opened_lock(self.target);
                    obs.insert("reference".into(), json!(self.target.to_string()));
                    obs.insert("source".into(), json!(self.source.to_string()));
                    obs.insert("attempts".into(), json!(attempt));
                    obs.insert("broken".into(), json!(broken));
                    obs.insert("unlocked".into(), json!(true));
                    return Ok(());
                }
                AutoAttemptResult::Failed {
                    pick_broke,
                    picks_remaining,
                    ..
                } => {
                    award_security_xp(g, 1.5);
                    if pick_broke {
                        lockpick::pin_broke(g, None);
                        broken += 1;
                    }
                    if attempt == limit || (pick_broke && picks_remaining == 0) {
                        return Err(format!(
                            "{} via {} remains locked, tries={attempt} broken={broken}",
                            self.target, self.source
                        ));
                    }
                }
                _ => return Err("lock requires a key or more picks".into()),
            }
        }
        Err("auto-attempt budget exhausted".into())
    }
}
