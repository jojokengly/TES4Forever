//! Opt-in TES4 headless airborne actor gravity and fall-impact damage (#135).
//!
//! Host `Navigation` implementations default to [`Surface::Uncovered`] (fail closed):
//! when ground/water coverage is absent, actors are never moved, damaged, or killed.
//! Transient fall state is kept strictly in memory with zero save-schema changes.

use crate::actor_values::HEALTH;
use crate::functions::actor;
use crate::game::Game;
use crate::oblivion_rpg::{OblivionAv, OblivionSkill};
use fnv_combat::oblivion::{
    fall_damage_oblivion_height_with_gmst, FallDamageGmst, OBLIVION_FALL_GRAVITY,
};
use fnv_sim::FormId;
use std::collections::BTreeSet;

/// Downward vertical support reported by the host beneath an actor in a covered cell.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Surface {
    /// Terrain, static geometry, or an elevated platform top at world `z`.
    Solid { z: f32 },
    /// Water plane at world `z`; landing in water suppresses fall-impact damage.
    Water { z: f32 },
    /// Missing or uncertified cell/column coverage. Engine fails closed.
    Uncovered,
}

/// Non-serialized airborne integration state for one actor.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct FallState {
    pub start_z: f32,
    pub vy: f32,
    pub time_secs: f32,
}

/// Tolerance (in game units) within which a standing actor is treated as grounded.
const GROUNDED_EPS: f32 = 2.0;

fn resolve_fall_gmst(game: &Game<'_>) -> FallDamageGmst {
    let d = FallDamageGmst::default();
    let read = |name: &str, fallback: f32| {
        game.world
            .setting_f32(name)
            .filter(|v| v.is_finite())
            .unwrap_or(fallback)
    };
    FallDamageGmst {
        time_min: read("fJumpFallTimeMin", d.time_min),
        time_mult: read("fJumpFallTimeMult", d.time_mult),
        velocity_min: read("fJumpFallVelocityMin", d.velocity_min),
        skill_base: read("fJumpFallSkillBase", d.skill_base),
        skill_mult: read("fJumpFallSkillMult", d.skill_mult),
    }
}

fn acrobatics_of(game: &Game<'_>, actor: FormId) -> u8 {
    let code = OblivionAv::Skill(OblivionSkill::Acrobatics).to_game_av_code();
    actor::inspect_actor_value(game, actor, code)
        .ok()
        .filter(|v| v.is_finite())
        .map(|v| v.clamp(0.0, 100.0).floor() as u8)
        .unwrap_or(0)
}

impl Game<'_> {
    fn fall_eligible(&self, actor: FormId) -> bool {
        actor != FormId::PLAYER_REF
            && self.present(actor)
            && !self.culled(actor)
            && !self.is_dead(actor)
            && !self.travel_deleted(actor)
            && !self.flies(actor)
            && !self.aquatic_actor(actor)
            && !self.is_immobile(actor)
            && !self.motion(actor).swimming
            && !self.sleepers.contains_key(&actor)
            && crate::functions::base_of(self, actor).is_some_and(|base| {
                crate::ai::is_actor_base(self.world.forms, base) && !self.travel_deleted(base)
            })
    }

    pub(crate) fn tick_headless_actor_falls(&mut self, dt: f64) {
        if !self.is_oblivion() || self.in_menu() || !dt.is_finite() || dt <= 0.0 {
            return;
        }
        let Some(nav) = self.data.headless_navigation.as_deref() else {
            return;
        };
        let dt_f = dt as f32;
        if !dt_f.is_finite() || dt_f <= 0.0 {
            return;
        }
        let mut candidates = BTreeSet::new();
        if let Some(actors) = self.world.placed.actor_refs() {
            for &id in actors {
                if self.loaded_pose(id).is_some() {
                    candidates.insert(id);
                }
            }
        }
        // Always revisit active falling actors so they prune cleanly if unloaded/disabled.
        for &id in self.actor_falls.keys() {
            candidates.insert(id);
        }
        if candidates.is_empty() {
            return;
        }

        for actor in candidates {
            if !self.fall_eligible(actor) {
                self.actor_falls.remove(&actor);
                continue;
            }
            let Some(pose) = self.loaded_pose(actor) else {
                self.actor_falls.remove(&actor);
                continue;
            };
            if !self.loaded_cells.contains(&pose.cell) || !pose.pos.iter().all(|v| v.is_finite()) {
                self.actor_falls.remove(&actor);
                continue;
            }
            let surface = nav.surface_below(self, actor, pose.cell, pose.pos);
            let (surface_z, is_water) = match surface {
                Surface::Uncovered => {
                    self.actor_falls.remove(&actor);
                    continue;
                }
                Surface::Solid { z } if z.is_finite() => (z, false),
                Surface::Water { z } if z.is_finite() => (z, true),
                Surface::Solid { .. } | Surface::Water { .. } => {
                    self.actor_falls.remove(&actor);
                    continue;
                }
            };
            let above = pose.pos[2] - surface_z;
            let mut state = match self.actor_falls.get(&actor).copied() {
                Some(s) => s,
                None if above > GROUNDED_EPS => FallState {
                    start_z: pose.pos[2],
                    vy: 0.0,
                    time_secs: 0.0,
                },
                None => continue,
            };
            state.vy += OBLIVION_FALL_GRAVITY * dt_f;
            state.time_secs += dt_f;
            let next_z = pose.pos[2] - state.vy * dt_f;
            if next_z > surface_z {
                let next_pos = [pose.pos[0], pose.pos[1], next_z];
                if self
                    .set_actor_place(actor, Some(pose.cell), next_pos, pose.heading)
                    .is_ok()
                {
                    self.actor_falls.insert(actor, state);
                } else {
                    self.actor_falls.remove(&actor);
                }
                continue;
            }

            // Impact: clear transient fall state BEFORE callbacks so OnDeath or repeated
            // ticks can never re-apply damage or double-fire death attribution.
            self.actor_falls.remove(&actor);
            let landed_pos = [pose.pos[0], pose.pos[1], surface_z];
            if self
                .set_actor_place(actor, Some(pose.cell), landed_pos, pose.heading)
                .is_err()
            {
                continue;
            }
            if is_water {
                continue;
            }
            let height = (state.start_z - surface_z).max(0.0);
            let gmst = resolve_fall_gmst(self);
            let acrobatics = acrobatics_of(self, actor);
            let raw = f64::from(fall_damage_oblivion_height_with_gmst(height, acrobatics, &gmst));
            if raw <= 0.0 {
                continue;
            }
            let damage = self.landing_damage(actor, raw);
            if !damage.is_finite() || damage <= 0.0 {
                continue;
            }
            let damage = self.itr_health_damage(actor, None, damage);
            if damage <= 0.0 {
                continue;
            }
            actor::add_damage(self, actor, HEALTH, damage);
            self.jip_event(
                "healthdamage",
                Some(actor),
                vec![
                    fnv_script::vm::XVal::Num(-damage),
                    fnv_script::vm::XVal::Ref(0),
                ],
            );
            // Routes lethal damage to kill(actor, None) or essential knockout.
            self.health_lowered(actor);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai::headless::Navigation;
    use crate::data::GameData;
    use crate::game::{event, GameConfig};
    use crate::runner;
    use fnv_esm::{LoadOrder, Plugin, Schema};
    use fnv_sim::{FormStore, RefTable};
    use fnv_world::pathgrid::PathGrid;
    use serde_json::{json, Value};
    use std::path::Path;
    use std::sync::{Arc, Mutex};

    struct FixedSurfaceNav {
        surface: Mutex<Surface>,
    }

    impl Navigation for FixedSurfaceNav {
        fn grid(&self, _cell: FormId) -> Option<&PathGrid> {
            None
        }
        fn speed(&self, _game: &Game<'_>, _actor: FormId) -> f32 {
            100.0
        }
        fn walkable(&self, _game: &Game<'_>, _actor: FormId, _from: [f32; 3], _to: [f32; 3]) -> bool {
            false
        }
        fn contact(&self, _game: &Game<'_>, _actor: FormId, _target: FormId) -> bool {
            false
        }
        fn surface_below(&self, _game: &Game<'_>, _actor: FormId, _cell: FormId, _feet: [f32; 3]) -> Surface {
            *self.surface.lock().unwrap()
        }
    }

    struct DefaultUncoveredNav;

    impl Navigation for DefaultUncoveredNav {
        fn grid(&self, _cell: FormId) -> Option<&PathGrid> {
            None
        }
        fn speed(&self, _game: &Game<'_>, _actor: FormId) -> f32 {
            100.0
        }
        fn walkable(&self, _game: &Game<'_>, _actor: FormId, _from: [f32; 3], _to: [f32; 3]) -> bool {
            false
        }
        fn contact(&self, _game: &Game<'_>, _actor: FormId, _target: FormId) -> bool {
            false
        }
    }

    fn sub(k: &[u8; 4], v: &[u8]) -> Vec<u8> {
        [k.as_slice(), &(v.len() as u16).to_le_bytes(), v].concat()
    }

    fn rec(k: &[u8; 4], id: u32, flags: u32, v: &[u8]) -> Vec<u8> {
        [
            k.as_slice(),
            &(v.len() as u32).to_le_bytes(),
            &flags.to_le_bytes(),
            &id.to_le_bytes(),
            &[0; 4],
            v,
        ]
        .concat()
    }

    fn group(k: &[u8; 4], kind: u32, v: &[u8]) -> Vec<u8> {
        [
            b"GRUP".as_slice(),
            &((v.len() + 20) as u32).to_le_bytes(),
            k,
            &kind.to_le_bytes(),
            &[0; 4],
            v,
        ]
        .concat()
    }

    fn tes4_hdr(masters: &[&str]) -> Vec<u8> {
        let mut body = sub(
            b"HEDR",
            &[1f32.to_le_bytes(), 12u32.to_le_bytes(), 0x9000u32.to_le_bytes()].concat(),
        );
        for m in masters {
            body.extend(sub(b"MAST", format!("{m}\0").as_bytes()));
            body.extend(sub(b"DATA", &[0; 8]));
        }
        rec(b"TES4", 0, u32::from(masters.is_empty()), &body)
    }

    fn on_death_script(id: u32, quest: u32) -> Vec<u8> {
        // Begin OnDeath / SetStage <quest> 10 / End.
        let mut code = vec![29, 0, 0, 0, 16, 0, 6, 0];
        code.extend(event::ON_DEATH.to_le_bytes());
        code.extend([
            14, 0, 0, 0, 0x39, 0x10, 10, 0, 2, 0, b'r', 1, 0, b'n', 10, 0, 0, 0, 17, 0, 0, 0,
        ]);
        let mut h = [0u8; 20];
        h[4] = 1;
        h[8] = code.len() as u8;
        h[18] = 1;
        rec(
            b"SCPT",
            id,
            0,
            &[
                sub(b"EDID", format!("FallDeath{id}\0").as_bytes()),
                sub(b"SCHR", &h),
                sub(b"SCDA", &code),
                sub(b"SCRO", &quest.to_le_bytes()),
            ]
            .concat(),
        )
    }

    struct FallScene {
        base: u32,
        acbs_flags: u32,
        hp: u16,
        start_z: f32,
        disabled: bool,
        is_npc: bool,
        actor_name: &'static str,
        cell_name: &'static str,
        gmst_override: Option<(&'static str, f32)>,
        hp_override: Option<u16>,
    }

    fn build_fall_game(
        spec: &FallScene,
        nav: Option<Arc<dyn Navigation>>,
    ) -> (GameData, FormStore, RefTable) {
        let b = spec.base;
        let room = b + 1;
        let actor_base = b + 2;
        let actor_ref = b + 3;
        let script_id = b + 4;
        let quest_id = b + 5;

        let mut raw = tes4_hdr(&[]);
        raw.extend(group(
            b"NPC_",
            0,
            &rec(b"NPC_", 7, 0, &sub(b"EDID", b"Player\0")),
        ));
        raw.extend(group(
            b"QUST",
            0,
            &rec(
                b"QUST",
                quest_id,
                0,
                &[sub(b"EDID", b"FallQ\0"), sub(b"INDX", &10u16.to_le_bytes())].concat(),
            ),
        ));
        raw.extend(group(b"SCPT", 0, &on_death_script(script_id, quest_id)));

        let mut acbs = [0u8; 16];
        acbs[..4].copy_from_slice(&spec.acbs_flags.to_le_bytes());
        acbs[4..6].copy_from_slice(&50u16.to_le_bytes()); // fatigue
        if spec.is_npc {
            // TES4 NPC_ DATA: skills[21], base_health u16 (21..23), unused[2], attributes[8].
            let mut npc_data = [20u8; 33];
            npc_data[21..23].copy_from_slice(&spec.hp.to_le_bytes());
            raw.extend(group(
                b"NPC_",
                0,
                &rec(
                    b"NPC_",
                    actor_base,
                    0,
                    &[
                        sub(b"EDID", b"FallNpc\0"),
                        sub(b"FULL", format!("{}\0", spec.actor_name).as_bytes()),
                        sub(b"ACBS", &acbs),
                        sub(b"DATA", &npc_data),
                        sub(b"SCRI", &script_id.to_le_bytes()),
                    ]
                    .concat(),
                ),
            ));
        } else {
            // TES4 CREA DATA: unknown/skills[4], soul[1], unused[1], health u16 (6..8), unused2[2], damage[2], attributes[8].
            let mut crea_data = [0u8; 20];
            crea_data[6..8].copy_from_slice(&spec.hp.to_le_bytes());
            raw.extend(group(
                b"CREA",
                0,
                &rec(
                    b"CREA",
                    actor_base,
                    0,
                    &[
                        sub(b"EDID", b"FallCrea\0"),
                        sub(b"FULL", format!("{}\0", spec.actor_name).as_bytes()),
                        sub(b"ACBS", &acbs),
                        sub(b"DATA", &crea_data),
                        sub(b"SCRI", &script_id.to_le_bytes()),
                    ]
                    .concat(),
                ),
            ));
        }

        let mut pos = [0u8; 24];
        pos[8..12].copy_from_slice(&spec.start_z.to_le_bytes());
        let tag = if spec.is_npc { b"ACHR" } else { b"ACRE" };
        let flags = if spec.disabled { 0x800 } else { 0 };
        let mut refs = rec(
            b"ACHR",
            20,
            0,
            &[sub(b"NAME", &7u32.to_le_bytes()), sub(b"DATA", &[0; 24])].concat(),
        );
        refs.extend(rec(
            tag,
            actor_ref,
            flags,
            &[sub(b"NAME", &actor_base.to_le_bytes()), sub(b"DATA", &pos)].concat(),
        ));
        raw.extend(group(
            b"CELL",
            0,
            &[
                rec(
                    b"CELL",
                    room,
                    0,
                    &[
                        sub(b"FULL", format!("{}\0", spec.cell_name).as_bytes()),
                        sub(b"DATA", &[1]),
                    ]
                    .concat(),
                ),
                group(&room.to_le_bytes(), 6, &group(&room.to_le_bytes(), 8, &refs)),
            ]
            .concat(),
        ));

        let mut plugins = vec![Plugin::parse(&raw, "FallTest.esm".into()).unwrap()];
        if spec.gmst_override.is_some() || spec.hp_override.is_some() {
            let mut ov = tes4_hdr(&["FallTest.esm"]);
            if let Some((name, val)) = spec.gmst_override {
                ov.extend(group(
                    b"GMST",
                    0,
                    &rec(
                        b"GMST",
                        0x0100_0500,
                        0,
                        &[sub(b"EDID", format!("{name}\0").as_bytes()), sub(b"DATA", &val.to_le_bytes())].concat(),
                    ),
                ));
            }
            if let Some(hp) = spec.hp_override {
                let mut crea_data = [0u8; 20];
                crea_data[6..8].copy_from_slice(&hp.to_le_bytes());
                ov.extend(group(
                    b"CREA",
                    0,
                    &rec(
                        b"CREA",
                        actor_base,
                        0,
                        &[
                            sub(b"EDID", b"FallCrea\0"),
                            sub(b"FULL", format!("{}\0", spec.actor_name).as_bytes()),
                            sub(b"ACBS", &acbs),
                            sub(b"DATA", &crea_data),
                            sub(b"SCRI", &script_id.to_le_bytes()),
                        ]
                        .concat(),
                    ),
                ));
            }
            plugins.push(Plugin::parse(&ov, "FallOverride.esp".into()).unwrap());
        }

        let lo = LoadOrder::new(&plugins).unwrap();
        let schema = Schema::load_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/oblivion")).unwrap();
        let forms = FormStore::build(&lo, &schema);
        let refs = RefTable::build(&lo, &schema);
        let mut data = GameData::build(
            &lo,
            &schema,
            fnv_script::FunctionTable::builtin().unwrap(),
            &serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).unwrap(),
            &refs,
        );
        data.headless_navigation = nav;
        (data, forms, refs)
    }

    fn run_fall(f: &(GameData, FormStore, RefTable), b: u32, seconds: f64, save_reload: bool) -> Value {
        let mut actions = vec![
            json!({"op":"load_cell","cell":FormId(b+1).to_string()}),
            json!({"op":"advance_seconds","seconds":seconds}),
        ];
        if save_reload {
            actions.push(json!({"op":"save_load"}));
            actions.push(json!({"op":"advance_seconds","seconds":1.0}));
        }
        let input = runner::parse_input_value(&json!({
            "format": runner::ACTIONS_FORMAT,
            "frame_seconds": 1.0 / 60.0,
            "given": [{"kind":"place","ref":"player","cell":FormId(b+1).to_string(),"pos":[0,0,0]}],
            "actions": actions,
        }))
        .unwrap();
        let t = runner::run(&f.0, &f.1, &f.2, &input).unwrap();
        assert_eq!(t["given_errors"], json!([]));
        t
    }

    fn step_game(f: &(GameData, FormStore, RefTable), b: u32, frames: usize) -> Game<'_> {
        let cfg = GameConfig {
            headless_packages: true,
            package_interval: Some(0.1),
            frame_seconds: 1.0 / 60.0,
            ..GameConfig::default()
        };
        let mut g = Game::new(&f.0, fnv_sim::World::new(&f.1, &f.2, fnv_sim::SimConfig::default()), cfg);
        let cell = FormId(b + 1);
        g.loaded_cells.insert(cell);
        let _ = g.set_actor_place(FormId::PLAYER_REF, Some(cell), [0.0, 0.0, 0.0], 0.0);
        for _ in 0..frames {
            g.tick();
        }
        g
    }

    #[test]
    fn high_drop_kills_once_and_low_drop_water_and_uncovered_do_no_damage() {
        // Controls 1, 2, 3, 6, 7: lethal high drop on renamed/remapped creature (hp=3, z=1500 -> 0)
        // kills through standard death path, fires OnDeath once, stays dead after repeated ticks.
        let b = 0x5100;
        let f_lethal = build_fall_game(
            &FallScene {
                base: b,
                acbs_flags: 0x340,
                hp: 3,
                start_z: 1500.0,
                disabled: false,
                is_npc: false,
                actor_name: "Uebersetzte Kreatur",
                cell_name: "Testfeld",
                gmst_override: None,
                hp_override: None,
            },
            Some(Arc::new(FixedSurfaceNav {
                surface: Mutex::new(Surface::Solid { z: 0.0 }),
            })),
        );
        let g = step_game(&f_lethal, b, 240);
        let actor = FormId(b + 3);
        assert!(g.is_dead(actor), "high drop must kill 3 HP creature");
        let z = g.loaded_pose(actor).unwrap().pos[2];
        assert!((z - 0.0).abs() <= 1e-3, "must clamp to solid z=0, got {z}");
        assert!(g.actor_falls.is_empty());
        let stage_sets = g
            .events
            .iter()
            .filter(|e| matches!(e.kind, crate::trace::EventKind::StageSet { .. }))
            .count();
        assert_eq!(stage_sets, 1, "OnDeath must fire exactly once; events={:?}", g.events);
        // Verify runner cold SaveLoad preserves dead state & grounded z without double-firing.
        let t = run_fall(&f_lethal, b, 4.0, true);
        let runner_stages = t["events"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["kind"] == "stage_set")
            .count();
        assert_eq!(runner_stages, 1, "OnDeath must fire once across cold SaveLoad: {:?}", t["events"]);

        // Low drop (300u < ~354u safe threshold): lands at z=0 with 0 damage, alive.
        let b_low = 0x5200;
        let f_low = build_fall_game(
            &FallScene {
                base: b_low,
                acbs_flags: 0x340,
                hp: 3,
                start_z: 300.0,
                disabled: false,
                is_npc: false,
                actor_name: "LowDrop",
                cell_name: "LowCell",
                gmst_override: None,
                hp_override: None,
            },
            Some(Arc::new(FixedSurfaceNav {
                surface: Mutex::new(Surface::Solid { z: 0.0 }),
            })),
        );
        let g_low = step_game(&f_low, b_low, 120);
        assert!(!g_low.is_dead(FormId(b_low + 3)));
        assert_eq!(actor::damage(&g_low, FormId(b_low + 3), HEALTH), 0.0);
        assert!((g_low.loaded_pose(FormId(b_low + 3)).unwrap().pos[2] - 0.0).abs() <= 1e-3);

        // Water landing from high drop: clamps to water z=100, 0 damage, alive.
        let b_water = 0x5300;
        let f_water = build_fall_game(
            &FallScene {
                base: b_water,
                acbs_flags: 0x340,
                hp: 3,
                start_z: 2000.0,
                disabled: false,
                is_npc: false,
                actor_name: "WaterDrop",
                cell_name: "WaterCell",
                gmst_override: None,
                hp_override: None,
            },
            Some(Arc::new(FixedSurfaceNav {
                surface: Mutex::new(Surface::Water { z: 100.0 }),
            })),
        );
        let g_water = step_game(&f_water, b_water, 300);
        assert!(!g_water.is_dead(FormId(b_water + 3)));
        assert_eq!(actor::damage(&g_water, FormId(b_water + 3), HEALTH), 0.0);
        assert!((g_water.loaded_pose(FormId(b_water + 3)).unwrap().pos[2] - 100.0).abs() <= 1e-3);

        // Default Navigation::surface_below is Uncovered -> fails closed (no move, no damage, alive).
        let b_unc = 0x5400;
        let f_unc = build_fall_game(
            &FallScene {
                base: b_unc,
                acbs_flags: 0x340,
                hp: 3,
                start_z: 1500.0,
                disabled: false,
                is_npc: false,
                actor_name: "Uncovered",
                cell_name: "UncoveredCell",
                gmst_override: None,
                hp_override: None,
            },
            Some(Arc::new(DefaultUncoveredNav)),
        );
        let g_unc = step_game(&f_unc, b_unc, 240);
        assert!(!g_unc.is_dead(FormId(b_unc + 3)));
        assert_eq!(actor::damage(&g_unc, FormId(b_unc + 3), HEALTH), 0.0);
        assert_eq!(g_unc.loaded_pose(FormId(b_unc + 3)).unwrap().pos[2], 1500.0);
    }

    #[test]
    fn essential_knockout_flying_aquatic_disabled_and_gmst_hp_overrides() {
        // Essential NPC knocked unconscious (NOT dead) on lethal fall!
        let b_ess = 0x6100;
        let f_ess = build_fall_game(
            &FallScene {
                base: b_ess,
                acbs_flags: 1 << crate::actor_values::acbs::ESSENTIAL,
                hp: 50,
                start_z: 2000.0,
                disabled: false,
                is_npc: true,
                actor_name: "EssentialFaller",
                cell_name: "EssCell",
                gmst_override: None,
                hp_override: None,
            },
            Some(Arc::new(FixedSurfaceNav {
                surface: Mutex::new(Surface::Solid { z: 0.0 }),
            })),
        );
        let g_ess = step_game(&f_ess, b_ess, 240);
        let ess = FormId(b_ess + 3);
        assert!(!g_ess.is_dead(ess), "essential actor must NOT die from fall");
        assert!(g_ess.knockout(ess).is_some(), "essential actor must be knocked out unconscious");
        assert!((g_ess.loaded_pose(ess).unwrap().pos[2] - 0.0).abs() <= 1e-3);

        // Flying creature (acbs::FLIES) stays airborne with 0 damage.
        let b_fly = 0x6200;
        let f_fly = build_fall_game(
            &FallScene {
                base: b_fly,
                acbs_flags: 1 << crate::actor_values::acbs::FLIES,
                hp: 3,
                start_z: 1500.0,
                disabled: false,
                is_npc: false,
                actor_name: "Flyer",
                cell_name: "SkyCell",
                gmst_override: None,
                hp_override: None,
            },
            Some(Arc::new(FixedSurfaceNav {
                surface: Mutex::new(Surface::Solid { z: 0.0 }),
            })),
        );
        let g_fly = step_game(&f_fly, b_fly, 240);
        assert!(!g_fly.is_dead(FormId(b_fly + 3)));
        assert_eq!(g_fly.loaded_pose(FormId(b_fly + 3)).unwrap().pos[2], 1500.0);

        // Aquatic creature (acbs::SWIMS) does not fall.
        let b_swim = 0x6300;
        let f_swim = build_fall_game(
            &FallScene {
                base: b_swim,
                acbs_flags: 1 << crate::actor_values::acbs::SWIMS,
                hp: 3,
                start_z: 1500.0,
                disabled: false,
                is_npc: false,
                actor_name: "Swimmer",
                cell_name: "PoolCell",
                gmst_override: None,
                hp_override: None,
            },
            Some(Arc::new(FixedSurfaceNav {
                surface: Mutex::new(Surface::Solid { z: 0.0 }),
            })),
        );
        let g_swim = step_game(&f_swim, b_swim, 240);
        assert!(!g_swim.is_dead(FormId(b_swim + 3)));
        assert_eq!(g_swim.loaded_pose(FormId(b_swim + 3)).unwrap().pos[2], 1500.0);

        // Disabled actor stays untouched with 0 damage and no OnDeath.
        let b_dis = 0x6400;
        let f_dis = build_fall_game(
            &FallScene {
                base: b_dis,
                acbs_flags: 0x340,
                hp: 3,
                start_z: 1500.0,
                disabled: true,
                is_npc: false,
                actor_name: "Disabled",
                cell_name: "DisCell",
                gmst_override: None,
                hp_override: None,
            },
            Some(Arc::new(FixedSurfaceNav {
                surface: Mutex::new(Surface::Solid { z: 0.0 }),
            })),
        );
        let g_dis = step_game(&f_dis, b_dis, 240);
        assert!(!g_dis.is_dead(FormId(b_dis + 3)));
        assert_eq!(actor::damage(&g_dis, FormId(b_dis + 3), HEALTH), 0.0);

        // Control 4a: winning GMST override fJumpFallTimeMult = 1000.0 makes medium drop (500u) lethal.
        // Without override, 500u deals ~21 HP (survivable for 100 HP creature).
        let b_gmst = 0x6500;
        let f_base = build_fall_game(
            &FallScene {
                base: b_gmst,
                acbs_flags: 0x340,
                hp: 100,
                start_z: 500.0,
                disabled: false,
                is_npc: false,
                actor_name: "MediumDrop",
                cell_name: "GmstCell",
                gmst_override: None,
                hp_override: None,
            },
            Some(Arc::new(FixedSurfaceNav {
                surface: Mutex::new(Surface::Solid { z: 0.0 }),
            })),
        );
        let g_base = step_game(&f_base, b_gmst, 180);
        assert!(!g_base.is_dead(FormId(b_gmst + 3)));
        let base_dmg = actor::damage(&g_base, FormId(b_gmst + 3), HEALTH);
        assert!(base_dmg > 10.0 && base_dmg < 50.0, "expected ~21 dmg, got {base_dmg}");

        let f_gmst = build_fall_game(
            &FallScene {
                base: b_gmst,
                acbs_flags: 0x340,
                hp: 100,
                start_z: 500.0,
                disabled: false,
                is_npc: false,
                actor_name: "MediumDrop",
                cell_name: "GmstCell",
                gmst_override: Some(("fJumpFallTimeMult", 1000.0)),
                hp_override: None,
            },
            Some(Arc::new(FixedSurfaceNav {
                surface: Mutex::new(Surface::Solid { z: 0.0 }),
            })),
        );
        let g_gmst = step_game(&f_gmst, b_gmst, 180);
        assert!(g_gmst.is_dead(FormId(b_gmst + 3)), "overridden fJumpFallTimeMult=1000 must kill 100 HP actor");

        // Control 4b: elevated platform at z=300 catches fall from z=500 -> height=200 -> 0 damage.
        let b_plat = 0x6600;
        let f_plat = build_fall_game(
            &FallScene {
                base: b_plat,
                acbs_flags: 0x340,
                hp: 3,
                start_z: 500.0,
                disabled: false,
                is_npc: false,
                actor_name: "PlatformDrop",
                cell_name: "PlatCell",
                gmst_override: None,
                hp_override: None,
            },
            Some(Arc::new(FixedSurfaceNav {
                surface: Mutex::new(Surface::Solid { z: 300.0 }),
            })),
        );
        let g_plat = step_game(&f_plat, b_plat, 180);
        assert!(!g_plat.is_dead(FormId(b_plat + 3)));
        assert_eq!(actor::damage(&g_plat, FormId(b_plat + 3), HEALTH), 0.0);
        assert!((g_plat.loaded_pose(FormId(b_plat + 3)).unwrap().pos[2] - 300.0).abs() <= 1e-3);

        // Control 4c: winning HP override makes 500u drop lethal (hp 100 -> 10).
        let f_hp = build_fall_game(
            &FallScene {
                base: b_gmst,
                acbs_flags: 0x340,
                hp: 100,
                start_z: 500.0,
                disabled: false,
                is_npc: false,
                actor_name: "MediumDrop",
                cell_name: "GmstCell",
                gmst_override: None,
                hp_override: Some(10),
            },
            Some(Arc::new(FixedSurfaceNav {
                surface: Mutex::new(Surface::Solid { z: 0.0 }),
            })),
        );
        let g_hp = step_game(&f_hp, b_gmst, 180);
        assert!(g_hp.is_dead(FormId(b_gmst + 3)), "HP override to 10 must make 500u drop lethal");
    }
}
