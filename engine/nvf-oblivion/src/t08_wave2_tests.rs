//! Synthetic Wave 2 T08 regression tests & negative controls covering:
//! - Bug 8A-2: Oblivion `Cause::LostTarget` search expiry vs FNV preservation, GMST override,
//!   and `StartCombat` forced-order retention.
//! - Bug 8B-2: Same-frame batch `Take All` protection & Oblivion unaggressive civilian / guard
//!   theft reporting (bounty + `faction_steal`) vs aggressive witness and FNV controls.
//! - Bug 8B-3: Oblivion `Sleep`-package live detection state, closed-eyes visual suppression,
//!   `wake()` / distance / headless / FNV controls, and marker-anchored bed resolution.

use crate::ai::{
    apply_authoritative_game_sync, step_oblivion_ai_state, update_wander_seats,
    OblivionAiSystemState, OblivionNpcAiState,
};
use fnv_game::awareness::State;
use fnv_game::detection::{Band, Detection, Settings, Situation};
use fnv_game::oblivion_systems::{report_crime_note, OblivionPackageType};
use fnv_sim::FormId;
use nvf_play::phys::PhysState;

fn sub(sig: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(6 + data.len());
    out.extend_from_slice(sig);
    out.extend_from_slice(&(data.len() as u16).to_le_bytes());
    out.extend_from_slice(data);
    out
}

fn cstr(s: &str) -> Vec<u8> {
    [s.as_bytes(), &[0]].concat()
}

fn tes4_rec(sig: &[u8; 4], id: u32, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(20 + body.len());
    out.extend_from_slice(sig);
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&[0u8; 4]);
    out.extend_from_slice(&id.to_le_bytes());
    out.extend_from_slice(&[0u8; 4]);
    out.extend_from_slice(body);
    out
}

fn tes4_grup(label: [u8; 4], ty: u32, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(20 + body.len());
    out.extend_from_slice(b"GRUP");
    out.extend_from_slice(&((body.len() + 20) as u32).to_le_bytes());
    out.extend_from_slice(&label);
    out.extend_from_slice(&ty.to_le_bytes());
    out.extend_from_slice(&[0u8; 4]);
    out.extend_from_slice(body);
    out
}

fn tes4_plugin(name: &str, groups: &[(&[u8; 4], Vec<u8>)]) -> fnv_esm::Plugin {
    let hedr = [
        1.0f32.to_le_bytes(),
        1u32.to_le_bytes(),
        0x800u32.to_le_bytes(),
    ]
    .concat();
    let mut bytes = tes4_rec(b"TES4", 0, &sub(b"HEDR", &hedr));
    bytes[8] = 1; // Master flag
    for (sig, body) in groups {
        bytes.extend(tes4_grup(**sig, 0, body));
    }
    fnv_esm::Plugin::parse(&bytes, name.into()).unwrap()
}

fn fnv_rec(sig: &[u8; 4], flags: u32, id: u32, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(24 + body.len());
    out.extend_from_slice(sig);
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&id.to_le_bytes());
    out.extend_from_slice(&[0u8; 4]);
    out.extend_from_slice(&15u16.to_le_bytes());
    out.extend_from_slice(&[0u8; 2]);
    out.extend_from_slice(body);
    out
}

fn fnv_grup(label: [u8; 4], ty: i32, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(24 + body.len());
    out.extend_from_slice(b"GRUP");
    out.extend_from_slice(&((body.len() + 24) as u32).to_le_bytes());
    out.extend_from_slice(&label);
    out.extend_from_slice(&ty.to_le_bytes());
    out.extend_from_slice(&[0u8; 8]);
    out.extend_from_slice(body);
    out
}

fn fnv_plugin(name: &str, groups: &[(&[u8; 4], Vec<u8>)]) -> fnv_esm::Plugin {
    let hedr = [
        1.34f32.to_le_bytes(),
        0u32.to_le_bytes(),
        0x800u32.to_le_bytes(),
    ]
    .concat();
    let mut bytes = fnv_rec(b"TES4", 1, 0, &sub(b"HEDR", &hedr));
    for (sig, body) in groups {
        bytes.extend(fnv_grup(**sig, 0, body));
    }
    fnv_esm::Plugin::parse(&bytes, name.into()).unwrap()
}

fn pos6(pos: [f32; 3]) -> Vec<u8> {
    [pos[0], pos[1], pos[2], 0., 0., 0.]
        .iter()
        .flat_map(|v| v.to_le_bytes())
        .collect()
}

fn tes4_aidt(aggression: u8, responsibility: u8) -> Vec<u8> {
    let mut buf = [0u8; 12];
    buf[0] = aggression;
    buf[1] = 100;
    buf[2] = 50;
    buf[3] = responsibility;
    sub(b"AIDT", &buf)
}

fn tes4_class_data(flags: u32) -> Vec<u8> {
    let mut buf = vec![0u8; 48];
    buf[40..44].copy_from_slice(&flags.to_le_bytes());
    sub(b"DATA", &buf)
}

fn make_phys() -> PhysState {
    let mut phys = PhysState::default();
    phys.world = nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(
        Default::default(),
    ));
    phys
}

#[test]
fn t08_oblivion_lost_search_expires_without_300s_stall_and_preserves_fnv() {
    let cell = 0xD100u32;
    let npc_base = 0xD101u32;
    let npc_ref = 0xD102u32;
    let gmst_id = 0xD103u32;

    let build_tes4 = |override_forget: Option<f32>| {
        let mut groups: Vec<(&[u8; 4], Vec<u8>)> = Vec::new();
        if let Some(secs) = override_forget {
            groups.push((
                b"GMST",
                tes4_rec(
                    b"GMST",
                    gmst_id,
                    &[
                        sub(b"EDID", &cstr("fCombatTargetLostRemoveTime")),
                        sub(b"DATA", &secs.to_le_bytes()),
                    ]
                    .concat(),
                ),
            ));
        }
        groups.push((
            b"NPC_",
            tes4_rec(
                b"NPC_",
                npc_base,
                &[sub(b"EDID", &cstr("T08Brigand")), tes4_aidt(100, 50)].concat(),
            ),
        ));
        let achr = tes4_rec(
            b"ACHR",
            npc_ref,
            &[
                sub(b"NAME", &npc_base.to_le_bytes()),
                sub(b"DATA", &pos6([100., 0., 0.])),
            ]
            .concat(),
        );
        let cell_rec = [
            tes4_rec(b"CELL", cell, &sub(b"DATA", &[1])),
            tes4_grup(cell.to_le_bytes(), 6, &tes4_grup(cell.to_le_bytes(), 8, &achr)),
        ]
        .concat();
        groups.push((b"CELL", cell_rec));
        tes4_plugin("T08Lost.esm", &groups)
    };

    let det_seen = Detection {
        band: Band::Detected,
        value: 40.0,
        seen: true,
        clear: true,
        ..Default::default()
    };
    let det_hidden = Detection {
        band: Band::Hidden,
        value: -40.0,
        seen: false,
        clear: false,
        ..Default::default()
    };

    // 1. TES4 default timers (lost = 15s, forget_target = 30s): Lost expires at 30s, not 300s.
    {
        let plugins = [build_tes4(None)];
        let mut sc = nvf_play::script::ScriptState::over_plugins(&plugins);
        let g = &mut sc.rt.as_mut().unwrap().game;
        assert!(g.is_oblivion());
        g.set_actor_place(FormId::PLAYER_REF, Some(FormId(cell)), [0., 0., 0.], 0.)
            .unwrap();
        g.set_loaded([FormId(cell)].into_iter().collect());
        assert!(g.would_attack(FormId(npc_ref), FormId::PLAYER_REF));

        g.time = 0.0;
        g.observe_threat(FormId(npc_ref), FormId::PLAYER_REF, &det_seen, [0., 0., 0.]);
        g.settle_awareness();
        assert_eq!(g.awareness.state(FormId(npc_ref)), State::Combat);
        assert!(g.player_in_combat());

        g.time = 1.0;
        g.observe_threat(FormId(npc_ref), FormId::PLAYER_REF, &det_hidden, [0., 0., 0.]);
        g.settle_awareness();
        assert_eq!(g.awareness.state(FormId(npc_ref)), State::Combat);

        g.time = 16.5;
        g.settle_awareness();
        assert_eq!(g.awareness.state(FormId(npc_ref)), State::Lost);

        // Still searching before `forget_target` (30s after hidden_since = 1.0).
        g.time = 30.0;
        g.settle_awareness();
        assert_eq!(g.awareness.state(FormId(npc_ref)), State::Lost);

        // Once hidden for >= 30s, Oblivion gives up search without stalling for 300s.
        g.time = 31.5;
        g.settle_awareness();
        assert_eq!(g.awareness.state(FormId(npc_ref)), State::Normal);
        assert!(!g.player_in_combat());
    }

    // 2. Negative control: winning GMST override (`fCombatTargetLostRemoveTime = 45.0`)
    //    is honored verbatim (stays Lost at 35s, exits Lost at 46.5s).
    {
        let plugins = [build_tes4(Some(45.0))];
        let mut sc = nvf_play::script::ScriptState::over_plugins(&plugins);
        let g = &mut sc.rt.as_mut().unwrap().game;
        g.set_actor_place(FormId::PLAYER_REF, Some(FormId(cell)), [0., 0., 0.], 0.)
            .unwrap();
        g.set_loaded([FormId(cell)].into_iter().collect());
        assert!(g.would_attack(FormId(npc_ref), FormId::PLAYER_REF));

        g.time = 0.0;
        g.observe_threat(FormId(npc_ref), FormId::PLAYER_REF, &det_seen, [0., 0., 0.]);
        g.settle_awareness();
        g.time = 1.0;
        g.observe_threat(FormId(npc_ref), FormId::PLAYER_REF, &det_hidden, [0., 0., 0.]);
        g.time = 16.5;
        g.settle_awareness();
        assert_eq!(g.awareness.state(FormId(npc_ref)), State::Lost);

        g.time = 35.0;
        g.settle_awareness();
        assert_eq!(
            g.awareness.state(FormId(npc_ref)),
            State::Lost,
            "GMST override 45s must keep actor in Lost at 34s hidden"
        );

        g.time = 46.5;
        g.settle_awareness();
        assert_eq!(
            g.awareness.state(FormId(npc_ref)),
            State::Normal,
            "GMST override 45s must expire Lost after 45s hidden"
        );
    }

    // 3. Negative control: scripted `StartCombat` (`forced`) retains `Lost` past 30s.
    {
        let plugins = [build_tes4(None)];
        let mut sc = nvf_play::script::ScriptState::over_plugins(&plugins);
        let g = &mut sc.rt.as_mut().unwrap().game;
        g.set_actor_place(FormId::PLAYER_REF, Some(FormId(cell)), [0., 0., 0.], 0.)
            .unwrap();
        g.set_loaded([FormId(cell)].into_iter().collect());
        assert!(g.start_combat(FormId(npc_ref), FormId::PLAYER_REF));

        g.time = 0.0;
        g.observe_threat(FormId(npc_ref), FormId::PLAYER_REF, &det_seen, [0., 0., 0.]);
        g.settle_awareness();
        g.time = 1.0;
        g.observe_threat(FormId(npc_ref), FormId::PLAYER_REF, &det_hidden, [0., 0., 0.]);
        g.time = 16.5;
        g.settle_awareness();
        assert_eq!(g.awareness.state(FormId(npc_ref)), State::Lost);

        g.time = 60.0;
        g.settle_awareness();
        assert_eq!(
            g.awareness.state(FormId(npc_ref)),
            State::Lost,
            "StartCombat forced order must retain Lost past forget_target"
        );
    }

    // 4. Negative control: FNV (`!is_oblivion()`) is completely unchanged (stays Lost
    //    past 30s until `fnv_ai::alert` reports `searched_once` or 300s stall).
    {
        let achr = fnv_rec(
            b"ACHR",
            0,
            npc_ref,
            &[
                sub(b"NAME", &npc_base.to_le_bytes()),
                sub(b"DATA", &pos6([100., 0., 0.])),
            ]
            .concat(),
        );
        let cell_rec = [
            fnv_rec(b"CELL", 0, cell, &sub(b"DATA", &[1])),
            fnv_grup(
                cell.to_le_bytes(),
                6,
                &fnv_grup(cell.to_le_bytes(), 8, &achr),
            ),
        ]
        .concat();
        let plugins = [fnv_plugin(
            "T08FnvLost.esm",
            &[
                (
                    b"NPC_",
                    fnv_rec(b"NPC_", 0, npc_base, &sub(b"EDID", &cstr("T08Raider"))),
                ),
                (b"CELL", cell_rec),
            ],
        )];
        let mut sc = nvf_play::script::ScriptState::over_plugins(&plugins);
        let g = &mut sc.rt.as_mut().unwrap().game;
        assert!(!g.is_oblivion());
        g.set_actor_place(FormId::PLAYER_REF, Some(FormId(cell)), [0., 0., 0.], 0.)
            .unwrap();
        g.set_loaded([FormId(cell)].into_iter().collect());
        assert!(g.attacked_by(FormId(npc_ref), FormId::PLAYER_REF));

        g.time = 0.0;
        g.observe_threat(FormId(npc_ref), FormId::PLAYER_REF, &det_seen, [0., 0., 0.]);
        g.settle_awareness();
        g.time = 1.0;
        g.observe_threat(FormId(npc_ref), FormId::PLAYER_REF, &det_hidden, [0., 0., 0.]);
        g.time = 16.5;
        g.settle_awareness();
        assert_eq!(g.awareness.state(FormId(npc_ref)), State::Lost);

        g.time = 60.0;
        g.settle_awareness();
        assert_eq!(
            g.awareness.state(FormId(npc_ref)),
            State::Lost,
            "FNV must retain Lost until alert AI calls searched_once"
        );
    }
}

#[test]
fn t08_same_frame_take_all_and_oblivion_civilian_theft_reporting() {
    let cell = 0xD200u32;
    let guild_fact = 0xD201u32;
    let guard_clas = 0xD202u32;
    let civ_base = 0xD210u32;
    let guard_base = 0xD211u32;
    let aggr_base = 0xD212u32;
    let civ_ref = 0xD220u32;
    let guard_ref = 0xD221u32;
    let aggr_ref = 0xD222u32;
    let cont_base = 0xD230u32;
    let civ_chest = 0xD231u32;
    let guard_chest = 0xD232u32;
    let aggr_chest = 0xD233u32;
    let trinket_a = 0xD240u32;
    let trinket_b = 0xD241u32;
    let trinket_c = 0xD242u32;

    let snam = |fact: u32| sub(b"SNAM", &[fact.to_le_bytes(), [0; 4]].concat());
    let misc_data = [25i32.to_le_bytes(), 1.0f32.to_le_bytes()].concat();

    // 1. TES4 Oblivion: unaggressive civilian (aggression = 5) & guard (`CLASS_FLAG_GUARD`)
    //    report bounty + `faction_steal` without entering FNV `TakeBack` or lethal
    //    `crime_enemies`, while an aggressive non-guard (aggression = 50) treats same-frame
    //    batch `Take All` as one `TakeBack` and escalates only on a later subsequent theft.
    {
        let npcs = [
            tes4_rec(
                b"NPC_",
                FormId::PLAYER_BASE.0,
                &sub(b"EDID", &cstr("T08Player")),
            ),
            tes4_rec(
                b"NPC_",
                civ_base,
                &[
                    sub(b"EDID", &cstr("T08Civilian")),
                    snam(guild_fact),
                    tes4_aidt(5, 50),
                ]
                .concat(),
            ),
            tes4_rec(
                b"NPC_",
                guard_base,
                &[
                    sub(b"EDID", &cstr("T08Watchman")),
                    sub(b"CNAM", &guard_clas.to_le_bytes()),
                    tes4_aidt(20, 100),
                ]
                .concat(),
            ),
            tes4_rec(
                b"NPC_",
                aggr_base,
                &[sub(b"EDID", &cstr("T08Brawler")), tes4_aidt(50, 50)].concat(),
            ),
        ]
        .concat();
        let miscs = [trinket_a, trinket_b, trinket_c]
            .into_iter()
            .enumerate()
            .flat_map(|(i, id)| {
                tes4_rec(
                    b"MISC",
                    id,
                    &[
                        sub(b"EDID", &cstr(&format!("T08Trinket{i}"))),
                        sub(b"DATA", &misc_data),
                    ]
                    .concat(),
                )
            })
            .collect::<Vec<_>>();
        let chest = |id: u32, owner: u32, x: f32| {
            tes4_rec(
                b"REFR",
                id,
                &[
                    sub(b"NAME", &cont_base.to_le_bytes()),
                    sub(b"XOWN", &owner.to_le_bytes()),
                    sub(b"DATA", &pos6([x, 0., 0.])),
                ]
                .concat(),
            )
        };
        let refs = [
            tes4_rec(
                b"ACHR",
                FormId::PLAYER_REF.0,
                &[
                    sub(b"NAME", &FormId::PLAYER_BASE.0.to_le_bytes()),
                    sub(b"DATA", &pos6([0., 0., 0.])),
                ]
                .concat(),
            ),
            tes4_rec(
                b"ACHR",
                civ_ref,
                &[
                    sub(b"NAME", &civ_base.to_le_bytes()),
                    sub(b"DATA", &pos6([50., 0., 0.])),
                ]
                .concat(),
            ),
            tes4_rec(
                b"ACHR",
                guard_ref,
                &[
                    sub(b"NAME", &guard_base.to_le_bytes()),
                    sub(b"DATA", &pos6([150., 0., 0.])),
                ]
                .concat(),
            ),
            tes4_rec(
                b"ACHR",
                aggr_ref,
                &[
                    sub(b"NAME", &aggr_base.to_le_bytes()),
                    sub(b"DATA", &pos6([250., 0., 0.])),
                ]
                .concat(),
            ),
            chest(civ_chest, civ_base, 60.),
            chest(guard_chest, guard_base, 160.),
            chest(aggr_chest, aggr_base, 260.),
        ]
        .concat();
        let cell_rec = [
            tes4_rec(b"CELL", cell, &sub(b"DATA", &[1])),
            tes4_grup(cell.to_le_bytes(), 6, &tes4_grup(cell.to_le_bytes(), 8, &refs)),
        ]
        .concat();
        let plugins = [tes4_plugin(
            "T08Crime.esm",
            &[
                (
                    b"FACT",
                    tes4_rec(
                        b"FACT",
                        guild_fact,
                        &[sub(b"EDID", &cstr("T08Guild")), sub(b"DATA", &[0, 1, 0, 0])].concat(),
                    ),
                ),
                (
                    b"CLAS",
                    tes4_rec(
                        b"CLAS",
                        guard_clas,
                        &[
                            sub(b"EDID", &cstr("T08GuardClass")),
                            tes4_class_data(fnv_game::oblivion_rpg::CLASS_FLAG_GUARD),
                        ]
                        .concat(),
                    ),
                ),
                (
                    b"CONT",
                    tes4_rec(b"CONT", cont_base, &sub(b"EDID", &cstr("T08Coffer"))),
                ),
                (b"MISC", miscs),
                (b"NPC_", npcs),
                (b"CELL", cell_rec),
            ],
        )];
        let mut sc = nvf_play::script::ScriptState::over_plugins(&plugins);
        let g = &mut sc.rt.as_mut().unwrap().game;
        assert!(g.is_oblivion());
        g.set_actor_place(FormId::PLAYER_REF, Some(FormId(cell)), [0., 0., 0.], 0.)
            .unwrap();
        g.set_loaded([FormId(cell)].into_iter().collect());
        // Player shares `guild_fact` with `civ_base` so `faction_steal` must trigger.
        g.extra
            .entry(FormId::PLAYER_REF)
            .or_default()
            .factions
            .insert(FormId(guild_fact), 0);
        g.time = 10.0;
        let seen = Detection {
            band: Band::Detected,
            value: 50.0,
            seen: true,
            clear: true,
            ..Default::default()
        };
        for witness in [civ_ref, guard_ref, aggr_ref] {
            g.detection
                .record(FormId(witness), FormId::PLAYER_REF, seen, g.time);
        }

        // Same-frame 3-item `Take All` from civilian's coffer: reports bounty & guild theft
        // without turning unaggressive civilian into a permanent lethal crime enemy.
        for item in [trinket_a, trinket_b, trinket_c] {
            g.world.add_item(FormId::PLAYER_REF, FormId(item), 1).unwrap();
            assert!(g.player_transferred_theft(None, Some(FormId(civ_chest)), FormId(item), 1));
        }
        assert!(!g.taking_back(FormId(civ_ref)));
        assert!(!g.crime_enemy(FormId(civ_ref)));
        assert!(!g.would_attack(FormId(civ_ref), FormId::PLAYER_REF));
        for note in g.crimes.take_notes() {
            report_crime_note(g, &note);
        }
        assert!(
            g.oblivion_scripts.crime_gold > 0,
            "civilian-witnessed theft must still add Oblivion bounty"
        );
        assert_eq!(
            g.oblivion_scripts.faction_steal.get(&FormId(guild_fact)),
            Some(&1),
            "civilian-witnessed theft must still set shared faction_steal"
        );

        // Guard witness (`CLASS_FLAG_GUARD`, aggression = 20): also reports without lethal
        // `crime_enemies` lock-in.
        let bounty_before_guard = g.oblivion_scripts.crime_gold;
        g.world
            .add_item(FormId::PLAYER_REF, FormId(trinket_a), 1)
            .unwrap();
        assert!(g.player_transferred_theft(None, Some(FormId(guard_chest)), FormId(trinket_a), 1));
        assert!(!g.taking_back(FormId(guard_ref)));
        assert!(!g.crime_enemy(FormId(guard_ref)));
        for note in g.crimes.take_notes() {
            report_crime_note(g, &note);
        }
        assert!(g.oblivion_scripts.crime_gold > bounty_before_guard);

        // Negative control: aggressive non-guard witness (`aggression = 50`) treats a
        // single-event `with_theft_batch` `Take All` at frozen menu time as one `TakeBack`,
        // then turns hostile on a separate transfer EVEN AT THE EXACT SAME frozen `g.time`!
        g.with_theft_batch(|g| {
            for item in [trinket_a, trinket_b] {
                g.world.add_item(FormId::PLAYER_REF, FormId(item), 1).unwrap();
                assert!(g.player_transferred_theft(None, Some(FormId(aggr_chest)), FormId(item), 1));
            }
        });
        assert!(
            g.taking_back(FormId(aggr_ref)),
            "single-event Take All batch must not escalate on item #2"
        );
        assert!(!g.crime_enemy(FormId(aggr_ref)));

        // Frozen-clock regression: do NOT advance `g.time`; a second distinct transfer
        // transaction at identical `g.time = 10.0` MUST escalate `TakeBack -> crime_enemy`!
        g.with_theft_batch(|g| {
            g.world
                .add_item(FormId::PLAYER_REF, FormId(trinket_c), 1)
                .unwrap();
            assert!(g.player_transferred_theft(
                None,
                Some(FormId(aggr_chest)),
                FormId(trinket_c),
                1
            ));
        });
        assert!(!g.taking_back(FormId(aggr_ref)));
        assert!(
            g.crime_enemy(FormId(aggr_ref)),
            "distinct transfer at identical frozen g.time must escalate aggressive witness"
        );
    }

    // 2. Negative control: FNV (`!is_oblivion()`) single-event `with_theft_batch` `Take All`
    //    at frozen menu time stays in `TakeBack` without false escalation, whereas two
    //    separate transfers at the EXACT SAME frozen `g.time` (both batched and unbatched)
    //    MUST escalate `TakeBack -> crime_enemy`!
    {
        let refs = [
            fnv_rec(
                b"ACHR",
                0,
                FormId::PLAYER_REF.0,
                &[
                    sub(b"NAME", &FormId::PLAYER_BASE.0.to_le_bytes()),
                    sub(b"DATA", &pos6([0., 0., 0.])),
                ]
                .concat(),
            ),
            fnv_rec(
                b"ACHR",
                0,
                civ_ref,
                &[
                    sub(b"NAME", &civ_base.to_le_bytes()),
                    sub(b"DATA", &pos6([50., 0., 0.])),
                ]
                .concat(),
            ),
            fnv_rec(
                b"REFR",
                0,
                civ_chest,
                &[
                    sub(b"NAME", &cont_base.to_le_bytes()),
                    sub(b"XOWN", &civ_base.to_le_bytes()),
                    sub(b"DATA", &pos6([60., 0., 0.])),
                ]
                .concat(),
            ),
        ]
        .concat();
        let cell_rec = [
            fnv_rec(b"CELL", 0, cell, &sub(b"DATA", &[1])),
            fnv_grup(
                cell.to_le_bytes(),
                6,
                &fnv_grup(cell.to_le_bytes(), 8, &refs),
            ),
        ]
        .concat();
        let miscs = [trinket_a, trinket_b, trinket_c]
            .into_iter()
            .enumerate()
            .flat_map(|(i, id)| {
                fnv_rec(
                    b"MISC",
                    0,
                    id,
                    &[
                        sub(b"EDID", &cstr(&format!("T08FnvTrinket{i}"))),
                        sub(b"DATA", &misc_data),
                    ]
                    .concat(),
                )
            })
            .collect::<Vec<_>>();
        let plugins = [fnv_plugin(
            "T08FnvCrime.esm",
            &[
                (
                    b"CONT",
                    fnv_rec(b"CONT", 0, cont_base, &sub(b"EDID", &cstr("T08FnvCoffer"))),
                ),
                (b"MISC", miscs),
                (
                    b"NPC_",
                    [
                        fnv_rec(
                            b"NPC_",
                            0,
                            FormId::PLAYER_BASE.0,
                            &sub(b"EDID", &cstr("T08FnvPlayer")),
                        ),
                        fnv_rec(b"NPC_", 0, civ_base, &sub(b"EDID", &cstr("T08Merchant"))),
                    ]
                    .concat(),
                ),
                (b"CELL", cell_rec),
            ],
        )];
        let seen = Detection {
            band: Band::Detected,
            value: 50.0,
            seen: true,
            clear: true,
            ..Default::default()
        };

        // 2a. Single `Take All` batch stays in `TakeBack`, then a second distinct batch at
        //     identical frozen `g.time = 10.0` escalates to `crime_enemy`.
        {
            let mut sc = nvf_play::script::ScriptState::over_plugins(&plugins);
            let g = &mut sc.rt.as_mut().unwrap().game;
            assert!(!g.is_oblivion());
            g.set_actor_place(FormId::PLAYER_REF, Some(FormId(cell)), [0., 0., 0.], 0.)
                .unwrap();
            g.set_loaded([FormId(cell)].into_iter().collect());
            g.time = 10.0;
            g.detection
                .record(FormId(civ_ref), FormId::PLAYER_REF, seen, g.time);

            g.with_theft_batch(|g| {
                for item in [trinket_a, trinket_b] {
                    g.world.add_item(FormId::PLAYER_REF, FormId(item), 1).unwrap();
                    assert!(g.player_transferred_theft(
                        None,
                        Some(FormId(civ_chest)),
                        FormId(item),
                        1
                    ));
                }
            });
            assert!(
                g.taking_back(FormId(civ_ref)),
                "FNV single-event Take All batch must remain in TakeBack"
            );
            assert!(!g.crime_enemy(FormId(civ_ref)));

            // Do NOT advance `g.time`: a second manual transfer event at frozen menu time
            // gets a new batch ID and MUST escalate immediately.
            g.with_theft_batch(|g| {
                g.world
                    .add_item(FormId::PLAYER_REF, FormId(trinket_c), 1)
                    .unwrap();
                assert!(g.player_transferred_theft(
                    None,
                    Some(FormId(civ_chest)),
                    FormId(trinket_c),
                    1
                ));
            });
            assert!(!g.taking_back(FormId(civ_ref)));
            assert!(
                g.crime_enemy(FormId(civ_ref)),
                "FNV second transfer at identical frozen menu g.time must escalate to crime_enemy"
            );
        }

        // 2b. Two separate unbatched thefts at identical frozen `g.time = 10.0` MUST escalate.
        {
            let mut sc = nvf_play::script::ScriptState::over_plugins(&plugins);
            let g = &mut sc.rt.as_mut().unwrap().game;
            g.set_actor_place(FormId::PLAYER_REF, Some(FormId(cell)), [0., 0., 0.], 0.)
                .unwrap();
            g.set_loaded([FormId(cell)].into_iter().collect());
            g.time = 10.0;
            g.detection
                .record(FormId(civ_ref), FormId::PLAYER_REF, seen, g.time);

            g.world
                .add_item(FormId::PLAYER_REF, FormId(trinket_a), 1)
                .unwrap();
            assert!(g.player_transferred_theft(None, Some(FormId(civ_chest)), FormId(trinket_a), 1));
            assert!(g.taking_back(FormId(civ_ref)));

            g.world
                .add_item(FormId::PLAYER_REF, FormId(trinket_b), 1)
                .unwrap();
            assert!(g.player_transferred_theft(None, Some(FormId(civ_chest)), FormId(trinket_b), 1));
            assert!(!g.taking_back(FormId(civ_ref)));
            assert!(
                g.crime_enemy(FormId(civ_ref)),
                "two separate unbatched thefts at identical frozen g.time must escalate"
            );
        }
    }
}

#[test]
fn t08_oblivion_sleep_package_marks_asleep_and_closes_eyes_with_wake_and_fnv_controls() {
    let cell = 0xD300u32;
    let stat_base = 0xD301u32;
    let marker_ref = 0xD302u32;
    let pkg_sleep = 0xD303u32;
    let npc_base = 0xD304u32;
    let npc_ref = 0xD305u32;
    let other_owner = 0xD306u32;
    let chair_base = 0xD310u32;
    let chair_ref = 0xD311u32;
    let dead_bed_base = 0xD312u32;
    let dead_bed_ref = 0xD313u32;
    let good_bed_base = 0xD314u32;
    let good_bed_ref = 0xD315u32;
    let owned_bed_ref = 0xD316u32;
    let missing_ref = 0xD31Fu32;
    let pkg_unanchored = 0xD320u32;
    let pkg_missing_target = 0xD321u32;
    let pkg_chair = 0xD322u32;
    let pkg_dead_bed = 0xD323u32;
    let pkg_owned_bed = 0xD324u32;
    let pkg_good_bed = 0xD325u32;

    let sleep_pkdt = sub(b"PKDT", &[0, 0, 0, 0, 4, 0, 0, 0]);
    let sleep_psdt = sub(b"PSDT", &[255, 255, 0, 255, 0, 0, 0, 0]);
    let make_loc_pkg = |edid: &str, target: u32| {
        [
            sub(b"EDID", &cstr(edid)),
            sleep_pkdt.clone(),
            sub(
                b"PLDT",
                &[0u32.to_le_bytes(), target.to_le_bytes(), 128u32.to_le_bytes()].concat(),
            ),
            sleep_psdt.clone(),
        ]
        .concat()
    };
    let pkg_body = make_loc_pkg("T08SleepMarker", marker_ref);

    // 1. TES4 live Oblivion: valid present marker & eligible direct bed mark asleep with
    //    closed eyes, while disabled markers, unanchored/missing target-only packages,
    //    ineligible direct FURN beds, Travelling phase, headless mode, dialogue, and wake()
    //    all keep the NPC awake with full visual sight.
    {
        let refs = [
            tes4_rec(
                b"REFR",
                marker_ref,
                &[
                    sub(b"NAME", &stat_base.to_le_bytes()),
                    sub(b"DATA", &pos6([0., 0., 0.])),
                ]
                .concat(),
            ),
            tes4_rec(
                b"REFR",
                chair_ref,
                &[
                    sub(b"NAME", &chair_base.to_le_bytes()),
                    sub(b"DATA", &pos6([0., 0., 0.])),
                ]
                .concat(),
            ),
            tes4_rec(
                b"REFR",
                dead_bed_ref,
                &[
                    sub(b"NAME", &dead_bed_base.to_le_bytes()),
                    sub(b"DATA", &pos6([0., 0., 0.])),
                ]
                .concat(),
            ),
            tes4_rec(
                b"REFR",
                good_bed_ref,
                &[
                    sub(b"NAME", &good_bed_base.to_le_bytes()),
                    sub(b"DATA", &pos6([0., 0., 0.])),
                ]
                .concat(),
            ),
            tes4_rec(
                b"REFR",
                owned_bed_ref,
                &[
                    sub(b"NAME", &good_bed_base.to_le_bytes()),
                    sub(b"XOWN", &other_owner.to_le_bytes()),
                    sub(b"DATA", &pos6([0., 0., 0.])),
                ]
                .concat(),
            ),
            tes4_rec(
                b"ACHR",
                npc_ref,
                &[
                    sub(b"NAME", &npc_base.to_le_bytes()),
                    sub(b"DATA", &pos6([0., 0., 0.])),
                ]
                .concat(),
            ),
        ]
        .concat();
        let cell_rec = [
            tes4_rec(b"CELL", cell, &sub(b"DATA", &[1])),
            tes4_grup(cell.to_le_bytes(), 6, &tes4_grup(cell.to_le_bytes(), 8, &refs)),
        ]
        .concat();
        let packs = [
            tes4_rec(b"PACK", pkg_sleep, &pkg_body),
            tes4_rec(
                b"PACK",
                pkg_unanchored,
                &[
                    sub(b"EDID", &cstr("T08SleepNoLoc")),
                    sleep_pkdt.clone(),
                    sleep_psdt.clone(),
                ]
                .concat(),
            ),
            tes4_rec(
                b"PACK",
                pkg_missing_target,
                &[
                    sub(b"EDID", &cstr("T08SleepMissingTarget")),
                    sleep_pkdt.clone(),
                    // PTDT: Specific Reference (0) pointing to unplaced `missing_ref`.
                    sub(
                        b"PTDT",
                        &[0u32.to_le_bytes(), missing_ref.to_le_bytes(), 0u32.to_le_bytes()]
                            .concat(),
                    ),
                    sleep_psdt.clone(),
                ]
                .concat(),
            ),
            tes4_rec(b"PACK", pkg_chair, &make_loc_pkg("T08SleepChair", chair_ref)),
            tes4_rec(
                b"PACK",
                pkg_dead_bed,
                &make_loc_pkg("T08SleepDeadBed", dead_bed_ref),
            ),
            tes4_rec(
                b"PACK",
                pkg_owned_bed,
                &make_loc_pkg("T08SleepOwnedBed", owned_bed_ref),
            ),
            tes4_rec(
                b"PACK",
                pkg_good_bed,
                &make_loc_pkg("T08SleepGoodBed", good_bed_ref),
            ),
        ]
        .concat();
        let furns = [
            tes4_rec(
                b"FURN",
                chair_base,
                &[
                    sub(b"EDID", &cstr("T08Chair")),
                    sub(b"MNAM", &0x4000_0001u32.to_le_bytes()), // SIT only, not SLEEP
                ]
                .concat(),
            ),
            tes4_rec(
                b"FURN",
                dead_bed_base,
                &[
                    sub(b"EDID", &cstr("T08DisabledMarkerBed")),
                    sub(b"MNAM", &0x8000_0000u32.to_le_bytes()), // SLEEP bit, 0 enabled markers
                ]
                .concat(),
            ),
            tes4_rec(
                b"FURN",
                good_bed_base,
                &[
                    sub(b"EDID", &cstr("T08ValidBed")),
                    sub(b"MNAM", &0x8000_0001u32.to_le_bytes()), // SLEEP + marker 1 enabled
                ]
                .concat(),
            ),
        ]
        .concat();
        let plugins = [tes4_plugin(
            "T08Sleep.esm",
            &[
                (
                    b"STAT",
                    tes4_rec(b"STAT", stat_base, &sub(b"EDID", &cstr("T08SleepAnchor"))),
                ),
                (b"FURN", furns),
                (b"PACK", packs),
                (
                    b"NPC_",
                    [
                        tes4_rec(
                            b"NPC_",
                            npc_base,
                            &[
                                sub(b"EDID", &cstr("T08Sleeper")),
                                sub(b"PKID", &pkg_sleep.to_le_bytes()),
                            ]
                            .concat(),
                        ),
                        tes4_rec(b"NPC_", other_owner, &sub(b"EDID", &cstr("T08Owner"))),
                    ]
                    .concat(),
                ),
                (b"CELL", cell_rec),
            ],
        )];
        let mut sc = nvf_play::script::ScriptState::over_plugins(&plugins);
        let g = &mut sc.rt.as_mut().unwrap().game;
        assert!(g.is_oblivion());
        g.cfg.package_interval = Some(10.0);
        g.set_actor_place(FormId::PLAYER_REF, Some(FormId(cell)), [200., 0., 0.], 0.)
            .unwrap();
        g.set_loaded([FormId(cell)].into_iter().collect());
        assert_eq!(g.evaluate_package(FormId(npc_ref)), Some(FormId(pkg_sleep)));

        // At valid present sleep marker (0u <= 256u) in live mode -> asleep == true.
        assert!(g.asleep(FormId(npc_ref)));
        let settings = Settings::read(g);
        let base_sit = Situation {
            distance: 200.0,
            line_of_sight: true,
            in_view: true,
            light: 100.0,
            ..Default::default()
        };
        let sit_asleep = Situation {
            detector_asleep: g.asleep(FormId(npc_ref)),
            ..base_sit
        };
        let (det_asleep, _) = g.detect(&settings, FormId(npc_ref), FormId::PLAYER_REF, &sit_asleep);
        assert_eq!(
            det_asleep.visual, 0.0,
            "sleeping Oblivion NPC must have closed eyes (visual == 0)"
        );
        let (det_awake, _) = g.detect(
            &settings,
            FormId(npc_ref),
            FormId::PLAYER_REF,
            &Situation {
                detector_asleep: false,
                ..base_sit
            },
        );
        assert!(
            det_awake.visual > 0.0,
            "awake Oblivion NPC in full light must retain visual sight"
        );

        // Negative control: disabled marker -> asleep == false & full visual sight remains!
        g.world.set_enabled(FormId(marker_ref), false).unwrap();
        assert!(!g.asleep(FormId(npc_ref)), "disabled XMarker must NOT mark NPC asleep");
        let (det_disabled_marker, _) = g.detect(
            &settings,
            FormId(npc_ref),
            FormId::PLAYER_REF,
            &Situation {
                detector_asleep: g.asleep(FormId(npc_ref)),
                ..base_sit
            },
        );
        assert!(
            det_disabled_marker.visual > 0.0,
            "disabled marker must leave visual detection active"
        );
        g.world.set_enabled(FormId(marker_ref), true).unwrap();
        assert!(g.asleep(FormId(npc_ref)));

        // Negative control: Travelling phase -> not asleep.
        g.set_ai_phase(FormId(npc_ref), Some(fnv_game::ai::AiPhase::Travelling));
        assert!(!g.asleep(FormId(npc_ref)));
        g.set_ai_phase(FormId(npc_ref), Some(fnv_game::ai::AiPhase::There));
        assert!(g.asleep(FormId(npc_ref)));

        // Negative controls: unanchored Sleep package, missing target-only ref, non-sleep
        // chair FURN, bed with 0 enabled markers, and bed owned by another NPC all fail closed.
        for (bad_pkg, label) in [
            (pkg_unanchored, "unanchored Sleep package"),
            (pkg_missing_target, "missing target-only Sleep package"),
            (pkg_chair, "non-sleep chair FURN"),
            (pkg_dead_bed, "bed with disabled marker bits"),
            (pkg_owned_bed, "bed owned by another NPC"),
        ] {
            g.extra.entry(FormId(npc_ref)).or_default().current_package = Some(FormId(bad_pkg));
            assert!(!g.asleep(FormId(npc_ref)), "{label} must NOT mark NPC asleep");
        }

        // Valid eligible direct bed -> asleep == true; disabling that bed -> asleep == false.
        g.extra.entry(FormId(npc_ref)).or_default().current_package = Some(FormId(pkg_good_bed));
        assert!(g.asleep(FormId(npc_ref)), "eligible direct FURN bed must mark NPC asleep");
        g.world.set_enabled(FormId(good_bed_ref), false).unwrap();
        assert!(!g.asleep(FormId(npc_ref)), "disabled direct FURN bed must NOT mark NPC asleep");
        g.world.set_enabled(FormId(good_bed_ref), true).unwrap();
        g.extra.entry(FormId(npc_ref)).or_default().current_package = Some(FormId(pkg_sleep));

        // Negative control: far from sleep marker (> 256u) -> not asleep.
        g.set_actor_place(FormId(npc_ref), Some(FormId(cell)), [600., 0., 0.], 0.)
            .unwrap();
        assert!(!g.asleep(FormId(npc_ref)));
        g.set_actor_place(FormId(npc_ref), Some(FormId(cell)), [0., 0., 0.], 0.)
            .unwrap();
        assert!(g.asleep(FormId(npc_ref)));

        // Negative control: headless_packages mode keeps BOTH `asleep` and `detect` untouched.
        g.cfg.headless_packages = true;
        assert!(!g.asleep(FormId(npc_ref)));
        let (det_headless, _) = g.detect(
            &settings,
            FormId(npc_ref),
            FormId::PLAYER_REF,
            &Situation {
                detector_asleep: true,
                ..base_sit
            },
        );
        assert!(
            det_headless.visual > 0.0,
            "headless_packages mode must not alter Game::detect visual formula"
        );
        g.cfg.headless_packages = false;

        // Negative control: player dialogue clears asleep.
        g.dialogue = Some(fnv_game::dialogue::Conversation {
            actor: FormId(npc_ref),
            through: None,
            line: None,
            choices: vec![],
            topic_list: true,
            lines: 1,
            then: None,
            ending: false,
        });
        assert!(!g.asleep(FormId(npc_ref)));
        g.dialogue = None;

        // Negative control: waking the NPC clears asleep.
        g.wake(FormId(npc_ref));
        assert!(!g.asleep(FormId(npc_ref)));
    }

    // 2. Negative control: FNV (`!is_oblivion()`) does not treat marker Sleep package as
    //    asleep and does not zero visual detection.
    {
        let refs = [
            fnv_rec(
                b"REFR",
                0,
                marker_ref,
                &[
                    sub(b"NAME", &stat_base.to_le_bytes()),
                    sub(b"DATA", &pos6([0., 0., 0.])),
                ]
                .concat(),
            ),
            fnv_rec(
                b"ACHR",
                0,
                npc_ref,
                &[
                    sub(b"NAME", &npc_base.to_le_bytes()),
                    sub(b"DATA", &pos6([0., 0., 0.])),
                ]
                .concat(),
            ),
        ]
        .concat();
        let cell_rec = [
            fnv_rec(b"CELL", 0, cell, &sub(b"DATA", &[1])),
            fnv_grup(
                cell.to_le_bytes(),
                6,
                &fnv_grup(cell.to_le_bytes(), 8, &refs),
            ),
        ]
        .concat();
        let plugins = [fnv_plugin(
            "T08FnvSleep.esm",
            &[
                (
                    b"STAT",
                    fnv_rec(b"STAT", 0, stat_base, &sub(b"EDID", &cstr("T08FnvAnchor"))),
                ),
                (b"PACK", fnv_rec(b"PACK", 0, pkg_sleep, &pkg_body)),
                (
                    b"NPC_",
                    fnv_rec(
                        b"NPC_",
                        0,
                        npc_base,
                        &[
                            sub(b"EDID", &cstr("T08FnvSleeper")),
                            sub(b"PKID", &pkg_sleep.to_le_bytes()),
                        ]
                        .concat(),
                    ),
                ),
                (b"CELL", cell_rec),
            ],
        )];
        let mut sc = nvf_play::script::ScriptState::over_plugins(&plugins);
        let g = &mut sc.rt.as_mut().unwrap().game;
        assert!(!g.is_oblivion());
        g.cfg.package_interval = Some(10.0);
        g.set_actor_place(FormId::PLAYER_REF, Some(FormId(cell)), [200., 0., 0.], 0.)
            .unwrap();
        g.set_loaded([FormId(cell)].into_iter().collect());
        assert_eq!(g.evaluate_package(FormId(npc_ref)), Some(FormId(pkg_sleep)));
        assert!(!g.asleep(FormId(npc_ref)));
        let settings = Settings::read(g);
        let (det, _) = g.detect(
            &settings,
            FormId(npc_ref),
            FormId::PLAYER_REF,
            &Situation {
                distance: 200.0,
                line_of_sight: true,
                in_view: true,
                light: 100.0,
                detector_asleep: true,
                ..Default::default()
            },
        );
        assert!(
            det.visual > 0.0,
            "FNV detection formula must stay completely unchanged"
        );
    }
}

#[test]
fn t08_sleep_package_marker_resolves_nearby_bed_and_rejects_owned_or_far_beds() {
    let cell = 0xD400u32;
    let stat_base = 0xD401u32;
    let marker_ref = 0xD402u32;
    let furn_base = 0xD403u32;
    let bed_ref = 0xD404u32;
    let npc_base = 0xD405u32;
    let other_owner = 0xD406u32;
    let npc_ref = 0xD407u32;
    let pkg_marker = 0xD408u32;
    let pkg_missing = 0xD409u32;
    let missing_ref = 0xD40Au32;

    for (owned_by_other, bed_x, target_missing, expect_bed) in [
        (false, 60.0f32, false, true),  // nearby eligible unowned bed resolves
        (true, 60.0, false, false),     // owned by another NPC -> rejected
        (false, 350.0, false, false),   // outside marker/interaction radius -> rejected
        (false, 60.0, true, false),     // missing PLDT reference -> rejected
    ] {
        let mut bed_subs = vec![sub(b"NAME", &furn_base.to_le_bytes())];
        if owned_by_other {
            bed_subs.push(sub(b"XOWN", &other_owner.to_le_bytes()));
        }
        bed_subs.push(sub(b"DATA", &pos6([bed_x, 0., 0.])));
        let refs = [
            tes4_rec(
                b"REFR",
                marker_ref,
                &[
                    sub(b"NAME", &stat_base.to_le_bytes()),
                    sub(b"DATA", &pos6([0., 0., 0.])),
                ]
                .concat(),
            ),
            tes4_rec(b"REFR", bed_ref, &bed_subs.concat()),
            tes4_rec(
                b"ACHR",
                npc_ref,
                &[
                    sub(b"NAME", &npc_base.to_le_bytes()),
                    sub(b"DATA", &pos6([0., 0., 0.])),
                ]
                .concat(),
            ),
        ]
        .concat();
        let cell_rec = [
            tes4_rec(b"CELL", cell, &sub(b"DATA", &[1])),
            tes4_grup(cell.to_le_bytes(), 6, &tes4_grup(cell.to_le_bytes(), 8, &refs)),
        ]
        .concat();
        let make_sleep_pkg = |id: u32, edid: &str, target: u32| {
            tes4_rec(
                b"PACK",
                id,
                &[
                    sub(b"EDID", &cstr(edid)),
                    sub(b"PKDT", &[0, 0, 0, 0, 4, 0, 0, 0]),
                    sub(
                        b"PLDT",
                        &[0u32.to_le_bytes(), target.to_le_bytes(), 128u32.to_le_bytes()].concat(),
                    ),
                    sub(b"PSDT", &[255, 255, 0, 255, 0, 0, 0, 0]),
                ]
                .concat(),
            )
        };
        let plugins = [tes4_plugin(
            "T08MarkerBed.esm",
            &[
                (
                    b"STAT",
                    tes4_rec(b"STAT", stat_base, &sub(b"EDID", &cstr("T08BedMarker"))),
                ),
                (
                    b"FURN",
                    tes4_rec(
                        b"FURN",
                        furn_base,
                        &[
                            sub(b"EDID", &cstr("T08Bedroll")),
                            sub(b"FULL", &cstr("Bedroll")),
                            sub(b"MNAM", &0x8000_0001u32.to_le_bytes()),
                        ]
                        .concat(),
                    ),
                ),
                (
                    b"PACK",
                    [
                        make_sleep_pkg(pkg_marker, "T08SleepNearMarker", marker_ref),
                        make_sleep_pkg(pkg_missing, "T08SleepMissingRef", missing_ref),
                    ]
                    .concat(),
                ),
                (
                    b"NPC_",
                    [
                        tes4_rec(b"NPC_", npc_base, &sub(b"EDID", &cstr("T08Boarder"))),
                        tes4_rec(b"NPC_", other_owner, &sub(b"EDID", &cstr("T08Landlord"))),
                    ]
                    .concat(),
                ),
                (b"CELL", cell_rec),
            ],
        )];
        let mut sc = nvf_play::script::ScriptState::over_plugins(&plugins);
        let g = &mut sc.rt.as_mut().unwrap().game;
        let mut state = OblivionAiSystemState::default();
        let mut phys = make_phys();
        let pkg_id = if target_missing { pkg_missing } else { pkg_marker };
        let target_id = if target_missing { missing_ref } else { marker_ref };
        let mut npc = OblivionNpcAiState {
            form_id: FormId(npc_ref),
            cell_id: cell,
            pos: [0., 0., 0.],
            space: Some(fnv_nav::Space::Interior(cell)),
            ..Default::default()
        };
        apply_authoritative_game_sync(
            &mut npc,
            Some(FormId(pkg_id)),
            Some(OblivionPackageType::Sleep),
            Some(FormId(target_id)),
            Some(cell),
            Some([0., 0., 0.]),
            None,
        );
        npc.path_waypoints = vec![npc.pos];
        state.npcs.insert(FormId(npc_ref), npc);
        step_oblivion_ai_state(&mut state, 0.1);
        update_wander_seats(g, &mut state, &mut phys);
        assert_eq!(
            state.npcs[&FormId(npc_ref)].wander.seat(),
            expect_bed.then_some(FormId(bed_ref)),
            "owned_by_other={owned_by_other} bed_x={bed_x} target_missing={target_missing}"
        );
    }
}
