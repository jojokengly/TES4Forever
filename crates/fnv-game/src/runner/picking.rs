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
/// Standard standing actor eye height (world units) for activation reach checks.
const PLAYER_EYE_HEIGHT: f32 = 120.0;
/// Documented engine fallback when `iActivatePickLength` is absent from the load order.
const DEFAULT_ACTIVATE_PICK_LENGTH: f32 = 150.0;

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
        if !g.is_oblivion() {
            return None;
        }
        let source = g.world.lock_source(target);
        let cell = g.cell_of(target)?;
        let player_pos = position(g, PLAYER)?;
        let target_pos = position(g, target)?;
        let level = g.world.lock_of(target)?.level;
        let base = crate::functions::base_of(g, target)?;
        let reach = match g.world.setting_value("iActivatePickLength") {
            Some(fnv_sim::settings::Setting::Int(v)) => *v as f32,
            Some(fnv_sim::settings::Setting::Float(v)) => *v,
            _ => DEFAULT_ACTIVATE_PICK_LENGTH,
        };
        let eye_z = target_pos[2].clamp(player_pos[2], player_pos[2] + PLAYER_EYE_HEIGHT);
        let dx = player_pos[0] - target_pos[0];
        let dy = player_pos[1] - target_pos[1];
        let dz = eye_z - target_pos[2];
        let distance_sq = dx * dx + dy * dy + dz * dz;
        if g.loading
            || g.in_menu()
            || g.is_dead(PLAYER)
            || !matches!(g.data.sig(base).as_ref(), Some(b"DOOR" | b"CONT"))
            || !g.present(target)
            || !g.present(source)
            || g.activation_refused(target)
            || g.activation_refused(source)
            || !g.loaded_cells.contains(&cell)
            || g.cell_of(PLAYER) != Some(cell)
            || !reach.is_finite()
            || reach <= 0.0
            || !distance_sq.is_finite()
            || distance_sq > reach * reach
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::GameData;
    use crate::game::GameConfig;
    use fnv_esm::{raw::HeaderFormat, LoadOrder, Schema};
    use fnv_script::FunctionTable;
    use fnv_sim::{settings::Setting, FormStore, RefTable, SimConfig, World};

    fn make_door_game(format: HeaderFormat, reach_gmst: Option<Setting>, door_pos: [f32; 3]) -> (GameData, FormStore, RefTable, FormId, FormId, [f32; 3]) {
        let plugins: &[fnv_esm::Plugin] = &[];
        let lo = LoadOrder::new(plugins).unwrap();
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
        let schema = Schema::load_dir(root.join("fnv")).unwrap();
        let path = root.join("script/functions.json");
        let catalog: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let mut forms = FormStore::build(&lo, &schema);
        let refs = RefTable::build(&lo, &schema);
        let mut data = GameData::build(&lo, &schema, FunctionTable::load(&path).unwrap(), &catalog, &refs);
        data.header_format = format;

        let cell = FormId(0xE101);
        let door_base = FormId(0xE102);
        data.sigs.insert(door_base, *b"DOOR");
        forms.sigs.insert(door_base, *b"DOOR");
        forms.sigs.insert(FormId::PLAYER_BASE, *b"NPC_");
        if let Some(val) = reach_gmst {
            forms.settings.insert("iactivatepicklength".into(), val);
        }
        (data, forms, refs, cell, door_base, door_pos)
    }

    fn capture_at(format: HeaderFormat, reach_gmst: Option<Setting>, door_pos: [f32; 3]) -> bool {
        let (data, forms, refs, cell, door_base, pos) = make_door_game(format, reach_gmst, door_pos);
        let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
        g.loaded_cells.insert(cell);
        g.set_actor_place(FormId::PLAYER_REF, Some(cell), [0.0, 0.0, 0.0], 0.0).unwrap();
        let door = g.create_at(door_base, Some(cell), pos, [0.0; 3]).unwrap();
        g.world.lock(door, Some(25)).unwrap();
        Pending::capture(&g, door).is_some()
    }

    #[test]
    fn pick_lock_reach_uses_eye_segment_and_iactivatepicklength_gmst() {
        // Positive control: feet-to-origin is 154.6 (>150), eye-segment distance is 100.0 (<=150).
        assert!(
            capture_at(HeaderFormat::Tes4, None, [100.0, 0.0, 118.0]),
            "elevated door within eye-segment reach must be eligible"
        );

        // Negative control 1: horizontal out of reach (160 > 150).
        assert!(
            !capture_at(HeaderFormat::Tes4, None, [160.0, 0.0, 100.0]),
            "horizontally out-of-reach door must be rejected"
        );

        // Negative control 2: vertical out of reach above eye height (280 - 120 = 160 > 150).
        assert!(
            !capture_at(HeaderFormat::Tes4, None, [0.0, 0.0, 280.0]),
            "vertically out-of-reach door must be rejected"
        );

        // Negative control 3: GMST override iActivatePickLength=80 rejects (100, 0, 118) without recompiling.
        assert!(
            !capture_at(HeaderFormat::Tes4, Some(Setting::Int(80)), [100.0, 0.0, 118.0]),
            "GMST override iActivatePickLength=80 must reject door at 100 units"
        );

        // FNV isolation: Pending::capture remains Oblivion-gated and returns None for FNV.
        assert!(
            !capture_at(HeaderFormat::Fallout, None, [10.0, 0.0, 0.0]),
            "FNV must remain isolated from TES4 headless pick_lock capture"
        );
    }
}
