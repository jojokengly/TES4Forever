use super::{outcome, record_portal_travel, Effect, FormId};
use crate::script::ScriptState;

pub(super) fn field(sig: &[u8; 4], data: &[u8]) -> Vec<u8> {
    [sig.as_slice(), &(data.len() as u16).to_le_bytes(), data].concat()
}

pub(super) fn record(sig: &[u8; 4], id: u32, data: &[u8]) -> Vec<u8> {
    [
        sig.as_slice(),
        &(data.len() as u32).to_le_bytes(),
        &[0; 4],
        &id.to_le_bytes(),
        &[0; 4],
        data,
    ]
    .concat()
}

pub(super) fn group(label: &[u8; 4], kind: u32, data: &[u8]) -> Vec<u8> {
    [
        b"GRUP".as_slice(),
        &(20 + data.len() as u32).to_le_bytes(),
        label,
        &kind.to_le_bytes(),
        &[0; 4],
        data,
    ]
    .concat()
}

fn travel_plugin(door_flag: u8, plane_flag: u8) -> fnv_esm::Plugin {
    portal_plugin(door_flag, plane_flag, false)
}

pub(super) fn portal_plugin(door_flag: u8, plane_flag: u8, random: bool) -> fnv_esm::Plugin {
    portal_layout(door_flag, plane_flag, random, false)
}

fn portal_layout(door_flag: u8, plane_flag: u8, random: bool, twins: bool) -> fnv_esm::Plugin {
    let mut header = 1f32.to_le_bytes().to_vec();
    header.extend([0; 8]);
    let mut bytes = record(b"TES4", 0, &field(b"HEDR", &header));
    bytes.extend(group(
        b"NPC_",
        0,
        &record(b"NPC_", 7, &field(b"EDID", b"Rider\0")),
    ));
    let mut doors = vec![];
    for (id, dest) in [(0x7801, 0x7a00u32), (0x7802, 0x7900)] {
        let mut data = field(b"FNAM", &[door_flag]);
        data.extend(field(b"FULL", b"Portail\0"));
        if random {
            data.extend(field(b"TNAM", &0x7fff_u32.to_le_bytes()));
            data.extend(field(b"TNAM", &dest.to_le_bytes()));
        }
        doors.extend(record(b"DOOR", id, &data));
    }
    bytes.extend(group(b"DOOR", 0, &doors));
    bytes.extend(group(
        b"STAT",
        0,
        &record(b"STAT", 0x7803, &field(b"EDID", b"Repere\0")),
    ));
    let mut worlds = vec![];
    for id in [0x7900u32, 0x7a00] {
        let home = id == 0x7900;
        worlds.extend(record(
            b"WRLD",
            id,
            &field(b"DATA", &[if home { 0 } else { plane_flag }]),
        ));
        let cell = id + 1;
        let mut children = record(
            b"CELL",
            cell,
            &[field(b"DATA", &[0]), field(b"XCLC", &[0; 8])].concat(),
        );
        let mut fields = field(
            b"NAME",
            &(if home { 0x7801u32 } else { 0x7802 }).to_le_bytes(),
        );
        if random {
            fields.extend(field(b"XRTM", &(id + 3).to_le_bytes()));
        } else if home {
            let mut link = 0x7a02u32.to_le_bytes().to_vec();
            link.extend([0; 24]);
            fields.extend(field(b"XTEL", &link));
        }
        fields.extend(field(b"DATA", &[0; 24]));
        let mut refs = record(b"REFR", id + 2, &fields);
        if random {
            let mut pose = [0u8; 24];
            pose[..4].copy_from_slice(&(if home { 73f32 } else { 213. }).to_le_bytes());
            refs.extend(record(
                b"REFR",
                id + 3,
                &[
                    field(b"NAME", &0x7803u32.to_le_bytes()),
                    field(b"DATA", &pose),
                ]
                .concat(),
            ));
        }
        if twins {
            let base = if home { 0x7801u32 } else { 0x7802 };
            let mut pose = [0; 24];
            pose[..4].copy_from_slice(&(if home { 165f32 } else { 310. }).to_le_bytes());
            refs.extend(record(
                b"REFR",
                id + 8,
                &[
                    field(b"NAME", &base.to_le_bytes()),
                    field(b"XRTM", &(id + 9).to_le_bytes()),
                    field(b"DATA", &[0; 24]),
                ]
                .concat(),
            ));
            refs.extend(record(
                b"REFR",
                id + 9,
                &[
                    field(b"NAME", &0x7803u32.to_le_bytes()),
                    field(b"DATA", &pose),
                ]
                .concat(),
            ));
        }
        if home {
            refs.extend(record(
                b"ACHR",
                id + 6,
                &[
                    field(b"NAME", &7u32.to_le_bytes()),
                    field(b"DATA", &[0; 24]),
                ]
                .concat(),
            ));
            refs.extend(record(
                b"ACHR",
                FormId::PLAYER_REF.0,
                &[
                    field(b"NAME", &7u32.to_le_bytes()),
                    field(b"DATA", &[0; 24]),
                ]
                .concat(),
            ));
        }
        children.extend(group(
            &cell.to_le_bytes(),
            6,
            &group(&cell.to_le_bytes(), 8, &refs),
        ));
        // World children directly under WRLD are persistent cells.
        // XRTM arrivals must have a real exterior grid destination.
        worlds.extend(group(
            &id.to_le_bytes(),
            1,
            &group(&[0; 4], 4, &group(&[0; 4], 5, &children)),
        ));
    }
    bytes.extend(group(b"WRLD", 0, &worlds));
    fnv_esm::Plugin::parse(&bytes, "Dawn.esm".into()).unwrap()
}

#[test]
fn hand_travel_records_only_flagged_portals_after_xtel_resolution() {
    for (door, plane, expected) in [(1, 4, true), (0, 4, false), (1, 0, false)] {
        let plugins = [travel_plugin(door, plane)];
        let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
        let schema = fnv_esm::Schema::load_dir(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/oblivion"),
        )
        .unwrap();
        let index = fnv_world::WorldIndex::build(&lo, &schema);
        let mut state = ScriptState::over_plugins(&plugins);
        let g = &mut state.rt.as_mut().unwrap().game;
        let entry = FormId(0x7902);
        let player = FormId::PLAYER_REF;
        let pc = g.world.get(player).unwrap();
        pc.pos = [21., 34., 55.];
        let pose = (pc.cell, pc.pos, pc.rot);
        let source = g.world.worldspace_of(player);
        let hand = g.default_activation_by_hand(entry).unwrap().unwrap();
        assert!(g.oblivion_world.gates.return_anchor.is_none());
        let effects = outcome::effects(&hand.activation, entry.0, "Dawn", &index, |id| {
            id.to_string()
        });
        let destination = effects
            .iter()
            .find_map(|effect| match effect {
                Effect::Travel { world, .. } => *world,
                _ => None,
            })
            .expect("exterior travel");
        assert_eq!(destination, 0x7a00);
        assert_eq!(
            record_portal_travel(g, entry, FormId(0x7a02), FormId(destination), source, pose),
            expected
        );
        let gates = &g.oblivion_world.gates;
        assert_eq!(gates.active_gate_ref, expected.then_some(entry));
        assert_eq!(
            gates.return_anchor.map(|a| (a.world, a.cell, a.pos)),
            expected.then_some((source, pose.0, pose.1))
        );
    }
}

#[test]
fn t147a_pilot_fixed_anchor() {
    let mut sc = ScriptState::over_plugins(&[travel_plugin(1, 4)]);
    let rt = sc.rt.as_mut().unwrap();
    let player = FormId::PLAYER_REF;
    rt.game.world.get(player).unwrap().pos = [21., 34., 55.];
    rt.activate_as_player(FormId(0x7902)).unwrap();
    assert_eq!(rt.game.world.worldspace_of(player), Some(FormId(0x7a00)));
    assert_eq!(
        rt.game.oblivion_world.gates.return_anchor.unwrap().pos,
        [21., 34., 55.]
    );
}

#[test]
fn t147a_pilot_random_roundtrip() {
    let mut sc = ScriptState::over_plugins(&[portal_plugin(1, 4, true)]);
    let rt = sc.rt.as_mut().unwrap();
    let player = FormId::PLAYER_REF;
    let entry = FormId(0x7902);
    rt.activate_as_player(entry).unwrap();
    assert_eq!(rt.game.world.worldspace_of(player), Some(FormId(0x7a00)));
    assert_eq!(rt.game.world.peek(player).unwrap().pos, [213., 0., 0.]);
    rt.activate_as_player(FormId(0x7a02)).unwrap();
    assert_eq!(rt.game.world.peek(player).unwrap().pos, [73., 0., 0.]);
    assert!(rt.game.oblivion_world.gates.active_gate_ref.is_none());
}

#[test]
fn t147a_installed_scripted_gates() {
    let Some(root) = std::env::var_os("NVF_OBLIVION_DATA") else {
        return;
    };
    let mut dir = std::path::PathBuf::from(root);
    if !dir.join("Oblivion.esm").is_file() {
        dir.push("Data");
    }
    let plugins = [fnv_esm::Plugin::open(&dir.join("Oblivion.esm")).unwrap()];
    let mut sc = ScriptState::over_plugins(&plugins);
    let rt = sc.rt.as_mut().unwrap();
    let player = FormId::PLAYER_REF;
    for (gate, parent) in [(0x1e8a3, 0x91229), (0x645d6, 0x64531)] {
        let gate = FormId(gate);
        let g = &mut rt.game;
        g.world.set_enabled(FormId(parent), true).unwrap();
        let portal = g.world.placed.get(gate).unwrap();
        let mut start = portal.pos;
        start[1] += 24.;
        let cell = g
            .world
            .placed
            .exterior_cell_at(portal.cell.unwrap(), start)
            .unwrap();
        g.set_actor_place(player, Some(cell), start, 0.75).unwrap();
        assert!(g.world.present(gate));
        let _ = rt.activate_as_player(gate).unwrap();
        let g = &mut rt.game;
        eprintln!(
            "gate {gate:?} world {:?} gates {:?}",
            g.world.worldspace_of(player),
            g.oblivion_world.gates
        );
        assert_eq!(g.oblivion_world.gates.active_gate_ref, Some(gate));
        assert_ne!(g.world.worldspace_of(player), Some(FormId(60)));
        if gate == FormId(0x1e8a3) {
            // Replay the owned events at the tower. The fixture supplies the
            // trigger contact and animation completion, never a reward or stage.
            use fnv_game::game::event;
            let stone = FormId(0x32d44);
            let zone = FormId(0xc472f);
            let tower = g.world.placed.get(stone).unwrap();
            g.set_actor_place(player, tower.cell, tower.pos, 0.)
                .unwrap();
            let count = |g: &mut fnv_game::Game<'_>| {
                let data = g.data;
                g.world
                    .inventory_mut(player)
                    .unwrap()
                    .iter()
                    .filter(|(id, _)| data.sig(*id) == Some(*b"SGST"))
                    .map(|(_, n)| n)
                    .sum::<i32>()
            };
            let before = count(g);
            let fame = g.oblivion_scripts.fame;
            assert!(g.world.present(stone));
            g.activate(player, stone, fnv_game::game::ActMode::Hand)
                .unwrap();
            assert_eq!(count(g), before);
            g.anims.set_playing(stone, None);
            assert!(g.ref_event(stone, event::GAME_MODE, None, None));
            assert_eq!(count(g), before + 1);
            assert_eq!(g.oblivion_scripts.fame, fame + 1);
            assert_eq!(g.oblivion_world.gates.active_gate_ref, Some(gate));
            reload(g);
            assert!(g.ref_event(
                zone,
                event::ON_TRIGGER,
                Some(fnv_script::vm::Value::Ref(player.0)),
                Some(player)
            ));
            assert!(g.activation_refused(gate));
            assert_eq!(count(g), before + 1);
        }
        let ctx = fnv_game::functions::Ctx {
            unit: "fixture".into(),
            opcode: fnv_script::oblivion::OP_CLOSE_CURRENT_OBLIVION_GATE,
            on: Some(player),
            self_ref: None,
            action_ref: None,
            quest: None,
            inst: None,
            in_condition: false,
        };
        g.call_function(&ctx, &[]);
        let pc = g.world.peek(player).unwrap();
        assert_eq!((pc.cell, pc.pos, pc.rot[2]), (Some(cell), start, 0.75));
        assert!(g.activation_refused(gate));
    }
    // The Great Gate's OnActivate does not delegate before its quest
    // permits entry, even though the load door has a valid fixed XTEL.
    let gate = FormId(0x2756e);
    let g = &mut rt.game;
    g.world.set_enabled(FormId(0x2756d), true).unwrap();
    let portal = g.world.placed.get(gate).unwrap();
    assert!(portal.teleport.is_some());
    g.set_actor_place(player, portal.cell, portal.pos, 0.)
        .unwrap();
    let before = g.world.peek(player).unwrap().pos;
    assert!(g.world.present(gate));
    assert!(matches!(
        rt.activate_as_player(gate).unwrap(),
        crate::script::ByHand::Script
    ));
    assert_eq!(rt.game.world.peek(player).unwrap().pos, before);
    assert!(rt.game.oblivion_world.gates.active_gate_ref.is_none());
}

fn reload(g: &mut fnv_game::Game<'_>) {
    use fnv_game::snapshot_serde::{snapshot_from_slice, snapshot_to_vec};
    let snap = snapshot_from_slice(&snapshot_to_vec(&g.snapshot()).unwrap()).unwrap();
    let world = fnv_sim::World::restore(g.world.forms, g.world.placed, &snap.sim).unwrap();
    *g = fnv_game::Game::restore(g.data, world, g.cfg, &snap).unwrap();
}

#[test]
fn t147a_locks_cancellation_and_cold_pair() {
    let mut sc = ScriptState::over_plugins(&[portal_plugin(1, 4, true)]);
    let rt = sc.rt.as_mut().unwrap();
    let player = FormId::PLAYER_REF;
    let entry = FormId(0x7902);
    let marker = FormId(0x7a03);
    let exit = FormId(0x7a02);
    let original = [28., 44., 56.];
    let pc = rt.game.world.get(player).unwrap();
    pc.pos = original;
    pc.rot[2] = 1.25;
    let rng = rt.game.rng.get_word_pos();
    let npc = FormId(0x7906);
    rt.game.default_activation(npc, entry, true).unwrap();
    assert_eq!(rt.game.world.worldspace_of(npc), Some(FormId(0x7900)));
    rt.game.world.lock(entry, Some(100)).unwrap();
    rt.activate_as_player(entry).unwrap();
    rt.game.world.unlock(entry).unwrap();
    rt.game.world.set_enabled(marker, false).unwrap();
    rt.activate_as_player(entry).unwrap();
    rt.game.world.set_enabled(marker, true).unwrap();
    rt.game.oblivion_world.gates.crisis_ended = true;
    rt.activate_as_player(entry).unwrap();
    rt.game.oblivion_world.gates.crisis_ended = false;
    rt.game
        .default_activation_by_hand_with(entry, true)
        .unwrap()
        .unwrap();
    assert_eq!(rt.game.world.peek(player).unwrap().pos, original);
    assert_eq!(rt.game.rng.get_word_pos(), rng);
    assert!(rt.game.oblivion_world.gates.random_links.is_empty());
    assert!(rt.game.oblivion_world.gates.return_anchor.is_none());
    rt.activate_as_player(entry).unwrap();
    let g = &mut rt.game;
    assert_eq!(g.oblivion_world.gates.random_links[&entry], exit);
    let after = g.rng.get_word_pos();
    reload(g);
    assert_eq!(g.oblivion_world.gates.random_links[&entry], exit);
    rt.activate_as_player(exit).unwrap();
    assert_eq!(rt.game.world.peek(player).unwrap().pos, [73., 0., 0.]);
    assert!(rt.game.oblivion_world.gates.active_gate_ref.is_none());
    assert_eq!(rt.game.oblivion_scripts.current_gate_closed_count, 0);
    let pc = rt.game.world.get(player).unwrap();
    pc.pos = original;
    pc.rot[2] = 1.25;
    rt.activate_as_player(entry).unwrap();
    let g = &mut rt.game;
    assert_eq!(g.rng.get_word_pos(), after);
    assert_eq!(g.world.peek(player).unwrap().pos, [213., 0., 0.]);
    reload(g);
    let ctx = fnv_game::functions::Ctx {
        unit: "control".into(),
        opcode: fnv_script::oblivion::OP_CLOSE_OBLIVION_GATE,
        on: Some(entry),
        self_ref: None,
        action_ref: None,
        quest: None,
        inst: None,
        in_condition: false,
    };
    for _ in 0..2 {
        g.call_function(&ctx, &[]);
        let pc = g.world.peek(player).unwrap();
        assert_eq!((pc.pos, pc.rot[2]), (original, 1.25));
        assert_eq!(g.oblivion_scripts.current_gate_closed_count, 1);
        assert!(g.activation_refused(entry));
        assert!(g.world.present(entry));
        assert!(g.extra[&entry].destroyed);
        reload(g);
    }
}

fn replacement(target: Option<u32>) -> fnv_esm::Plugin {
    let mut header = field(b"HEDR", &[0; 12]);
    header.extend(field(b"MAST", b"Dawn.esm\0"));
    header.extend(field(b"DATA", &[0; 8]));
    let mut bytes = record(b"TES4", 0, &header);
    let mut door = field(b"FNAM", &[1]);
    door.extend(field(b"FULL", b"Puerta\0"));
    if let Some(id) = target {
        door.extend(field(b"TNAM", &id.to_le_bytes()));
    }
    bytes.extend(group(b"DOOR", 0, &record(b"DOOR", 0x7801, &door)));
    fnv_esm::Plugin::parse(&bytes, "Traduction.esp".into()).unwrap()
}

#[test]
fn t147a_winning_targets_and_absent_records() {
    for (override_world, expected) in [(Some(0x7a00), true), (Some(0x7bbb), false), (None, false)] {
        let plugins = [portal_plugin(1, 4, true), replacement(override_world)];
        let mut sc = ScriptState::over_plugins(&plugins);
        let rt = sc.rt.as_mut().unwrap();
        assert_eq!(rt.game.data.full_names[&FormId(0x7801)], "Puerta");
        rt.activate_as_player(FormId(0x7902)).unwrap();
        assert_eq!(
            rt.game.oblivion_world.gates.active_gate_ref.is_some(),
            expected
        );
        assert_eq!(
            rt.game.world.worldspace_of(FormId::PLAYER_REF),
            Some(FormId(if expected { 0x7a00 } else { 0x7900 }))
        );
    }
}

#[test]
fn t147a_pair_and_session_remap_together() {
    use fnv_game::snapshot_serde::{snapshot_from_value, snapshot_to_value};
    let mut sc = ScriptState::over_plugins(&[portal_plugin(1, 4, true)]);
    let rt = sc.rt.as_mut().unwrap();
    rt.activate_as_player(FormId(0x7902)).unwrap();
    let mut value = snapshot_to_value(&rt.game.snapshot()).unwrap();
    let names = |name: &str| fnv_save::PluginEntry {
        name: name.into(),
        size: 0,
    };
    let remap = fnv_save::PluginRemap::new(
        &[names("Dawn.esm")],
        &[names("Other.esm"), names("Dawn.esm")],
    );
    fnv_save::remap_json_with(&mut value, &remap, &fnv_game::game::SAVE_PAIR_FIELDS);
    let gates = snapshot_from_value(&value).unwrap().oblivion_world.gates;
    assert_eq!(gates.active_gate_ref, Some(FormId(0x01007902)));
    assert_eq!(gates.active_world, Some(FormId(0x01007a00)));
    assert_eq!(gates.return_anchor.unwrap().cell, Some(FormId(0x01007901)));
    assert_eq!(gates.random_links[&FormId(0x01007902)], FormId(0x01007a02));
}

#[test]
fn t147a_marker_override_changes_landing_and_broken_links_refuse() {
    for (marker, expected) in [
        (0x7a04u32, Some(378.)),
        (0x7a05, None),
        (0x7a06, None),
        (0x7a07, None),
    ] {
        let mut header = field(b"HEDR", &[0; 12]);
        header.extend(field(b"MAST", b"Dawn.esm\0"));
        header.extend(field(b"DATA", &[0; 8]));
        let mut bytes = record(b"TES4", 0, &header);
        let mut refs = record(
            b"REFR",
            0x7a02,
            &[
                field(b"NAME", &0x7802u32.to_le_bytes()),
                field(b"XRTM", &marker.to_le_bytes()),
                field(b"DATA", &[0; 24]),
            ]
            .concat(),
        );
        if marker != 0x7a07 {
            let mut pose = [0; 24];
            pose[..4]
                .copy_from_slice(&(if marker == 0x7a05 { f32::NAN } else { 378. }).to_le_bytes());
            let mut body = field(b"NAME", &0x7803u32.to_le_bytes());
            if marker != 0x7a06 {
                body.extend(field(b"DATA", &pose));
            }
            refs.extend(record(b"REFR", marker, &body));
        }
        let cell = &0x7a01u32.to_le_bytes();
        let world = group(
            &0x7a00u32.to_le_bytes(),
            1,
            &group(
                &[0; 4],
                4,
                &group(&[0; 4], 5, &group(cell, 6, &group(cell, 8, &refs))),
            ),
        );
        bytes.extend(group(b"WRLD", 0, &world));
        let plugins = [
            portal_plugin(1, 4, true),
            fnv_esm::Plugin::parse(&bytes, "Move.esp".into()).unwrap(),
        ];
        let mut sc = ScriptState::over_plugins(&plugins);
        let rt = sc.rt.as_mut().unwrap();
        rt.activate_as_player(FormId(0x7902)).unwrap();
        assert_eq!(
            rt.game.oblivion_world.gates.active_world.is_some(),
            expected.is_some()
        );
        assert_eq!(
            rt.game.world.peek(FormId::PLAYER_REF).unwrap().pos[0],
            expected.unwrap_or(0.)
        );
    }
}

#[test]
fn t147a_shared_plane_has_no_implicit_first_exit() {
    let mut sc = ScriptState::over_plugins(&[portal_layout(1, 4, true, true)]);
    let rt = sc.rt.as_mut().unwrap();
    let player = FormId::PLAYER_REF;
    for (entry, home) in [(FormId(0x7908), 165.), (FormId(0x7902), 73.)] {
        rt.activate_as_player(entry).unwrap();
        reload(&mut rt.game);
        let peer = rt.game.oblivion_world.gates.random_links[&entry];
        let other = if peer == FormId(0x7a02) {
            FormId(0x7a08)
        } else {
            FormId(0x7a02)
        };
        let feet = rt.game.world.peek(player).unwrap().pos;
        assert_eq!(feet[0], if peer == FormId(0x7a02) { 213. } else { 310. });
        rt.activate_as_player(other).unwrap();
        assert_eq!(rt.game.world.peek(player).unwrap().pos, feet);
        assert_eq!(rt.game.oblivion_world.gates.active_gate_ref, Some(entry));
        rt.activate_as_player(peer).unwrap();
        assert_eq!(rt.game.world.peek(player).unwrap().pos, [home, 0., 0.]);
        assert!(rt.game.oblivion_world.gates.return_anchor.is_none());
    }
    assert_eq!(rt.game.oblivion_world.gates.random_links.len(), 2);
}
