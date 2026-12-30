use super::*;
use nvf_play::script::ScriptState;

#[test]
fn t77_installed() {
    let Ok(root) = std::env::var("NVF_OBLIVION_DATA") else {
        return;
    };
    let plugins =
        [fnv_esm::Plugin::open(&std::path::Path::new(&root).join("Data/Oblivion.esm")).unwrap()];
    let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
    let mut sc = ScriptState::over_plugins(&plugins);
    let g = &mut sc.rt.as_mut().unwrap().game;
    g.new_game();
    let data = g.data;
    let cell = FormId(227432);
    g.world.get(FormId::PLAYER_REF).unwrap().cell = Some(cell);
    g.set_loaded([cell].into_iter().collect());
    let mut ai = OblivionAiSystemState {
        faction_reactions: winning_faction_reactions(&lo),
        ..Default::default()
    };
    let fighter = FormId(0x146840);
    let trainers = [FormId(0x127672), FormId(0x37cde)];
    let player = FormId::PLAYER_REF;
    let gate = FormId(0x127670);
    let exit = FormId(0x127671);
    assert!(g.world.placed.get(gate).unwrap().teleport.is_none());
    assert!(g.world.placed.get(exit).unwrap().teleport.is_some());
    for id in [fighter, trainers[0], trainers[1]] {
        let r = g.world.placed.get(id).unwrap();
        let mut npc = OblivionNpcAiState {
            form_id: id,
            cell_id: cell.0,
            pos: r.pos,
            ..Default::default()
        };
        sync_loaded_actor_profile(g, &mut npc, r.base, false);
        ai.npcs.insert(id, npc);
    }
    // Replay the installed ready, payout and next-ready results. This isolates
    // gate behavior from the earlier dialogue and fight prerequisites.
    let speaker = trainers[0];
    let run = |game: &mut fnv_game::Game<'_>, id| {
        let def = &game.data.infos[&FormId(id)];
        game.run_info_result(speaker, def.begin.unwrap(), def.quest);
    };
    let gold = FormId(0xf);
    let count = |game: &fnv_game::Game<'_>| {
        game.world
            .peek(player)
            .and_then(|r| r.inventory.as_ref())
            .map_or(0, |inv| inv.count(gold))
    };
    let initial = count(g);
    run(g, 0xc0d0);
    assert!(g.world.get(gate).unwrap().open);
    run(g, 0x27668);
    assert_eq!(count(g), initial + 50);
    assert!(!g.world.get(gate).unwrap().open);
    assert!(g.world.locked_against(player, gate));
    let mut snap = fnv_game::snapshot_serde::snapshot_from_slice(
        &fnv_game::snapshot_serde::snapshot_to_vec(&g.snapshot()).unwrap(),
    )
    .unwrap();
    let world = fnv_sim::World::restore(g.world.forms, g.world.placed, &snap.sim).unwrap();
    *g = fnv_game::Game::restore(data, world, g.cfg, &snap).unwrap();
    g.set_loaded([cell].into_iter().collect());
    run(g, 0xc0e6);
    assert!(g.world.get(gate).unwrap().open);
    assert!(!g.world.locked_against(player, gate));
    // Model the legacy payout state independently. Activate toggles an
    // already-open local door shut even after its lock has been removed.
    snap.sim.refs.get_mut(&gate).unwrap().open = true;
    let old_world = fnv_sim::World::restore(g.world.forms, g.world.placed, &snap.sim).unwrap();
    let mut old = fnv_game::Game::restore(data, old_world, g.cfg, &snap).unwrap();
    old.set_loaded([cell].into_iter().collect());
    assert!(old.world.get(gate).unwrap().open);
    assert!(old.world.locked_against(player, gate));
    run(&mut old, 0xc0e6);
    assert!(!old.world.get(gate).unwrap().open);
    assert!(!old.world.locked_against(player, gate));
    for id in trainers {
        assert!(g.hostility_reason(fighter, id).is_none());
        g.start_dialogue(id, None).unwrap();
        g.end_dialogue();
    }
    assert_eq!(ai.npcs[&fighter].aggression, 5);
    for id in trainers {
        assert!(faction_link(
            &ai.npcs[&fighter].factions,
            &ai.npcs[&id].factions,
            &ai.faction_reactions
        )
        .is_some_and(|v| v < 0));
    }
    let hp = trainers.map(|id| g.health_now_and_full(id).0);
    for _ in 0..10 {
        sync_actor_packages(g, &mut ai);
        for id in [fighter, trainers[0], trainers[1]] {
            assert_eq!(g.combat_target_of(id), None);
            assert!(!g.awareness.state(id).in_combat());
        }
        assert!(ai.melee_pursuit.is_empty());
        g.frames(2);
    }
    for (i, id) in trainers.into_iter().enumerate() {
        assert_eq!(g.combat_target_of(id), None);
        assert_eq!(g.health_now_and_full(id).0, hp[i]);
        assert!(g.extra.get(&id).is_none_or(|e| e.last_hit.is_none()));
        g.start_dialogue(id, None).unwrap();
        g.end_dialogue();
    }
}

#[test]
fn t77_passive_rivals_and_winning_override() {
    for (base, label) in [(4100u32, "Coach"), (8500, "Entraîneur")] {
        let club = base + 1;
        let team = base + 2;
        let location = base + 3;
        let faction = |reaction: i32| {
            tes4_rec(
                b"FACT",
                team,
                &[
                    sub(b"FULL", &cstr(label)),
                    sub(
                        b"XNAM",
                        &[club.to_le_bytes(), reaction.to_le_bytes()].concat(),
                    ),
                ]
                .concat(),
            )
        };
        let mut actors = vec![];
        let mut placed = vec![];
        for i in 0..4 {
            let mut actor = sub(b"FULL", &cstr(label));
            actor.extend(sub(b"SNAM", &[club.to_le_bytes(), [0; 4]].concat()));
            if i == 0 || i == 3 {
                actor.extend(sub(b"SNAM", &[team.to_le_bytes(), [0; 4]].concat()));
            }
            let mut ai = [0; 12];
            ai[0] = if i == 3 { 6 } else { 5 };
            ai[1] = 100;
            actor.extend(sub(b"AIDT", &ai));
            actors.extend(tes4_rec(b"NPC_", base + 10 + i, &actor));
            placed.extend(refr_rec(
                b"ACHR",
                base + 20 + i,
                &format!("Visitor{i}"),
                base + 10 + i,
                [if i == 3 { 92. } else { i as f32 * 90. }, 0., 0.],
            ));
        }
        let room = [
            tes4_rec(b"CELL", location, &sub(b"DATA", &[1])),
            tes4_grup(
                location.to_le_bytes(),
                6,
                &tes4_grup(location.to_le_bytes(), 8, &placed),
            ),
        ]
        .concat();
        let mut plugins = vec![
            tes4_plugin("Early.esm", &[]),
            tes4_plugin(
                "Club.esm",
                &[
                    (
                        b"FACT",
                        [tes4_rec(b"FACT", club, &sub(b"DATA", &[0])), faction(-100)].concat(),
                    ),
                    (b"NPC_", actors),
                    (b"CELL", room),
                ],
            ),
        ];
        let id = |local| FormId((1 << 24) | local);
        let [rival, coach, partner] = [base + 20, base + 21, base + 22].map(id);
        for patched in [false, true] {
            if patched {
                let mut header = tes4_header()[20..].to_vec();
                header.extend(sub(b"MAST", b"Club.esm\0"));
                header.extend(sub(b"DATA", &[0; 8]));
                plugins.push(
                    fnv_esm::Plugin::parse(
                        &[
                            tes4_rec(b"TES4", 0, &header),
                            tes4_grup(*b"FACT", 0, &faction(25)),
                        ]
                        .concat(),
                        "Change.esp".into(),
                    )
                    .unwrap(),
                );
            }
            let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
            let mut sc = ScriptState::over_plugins(&plugins);
            let g = &mut sc.rt.as_mut().unwrap().game;
            let mut state = OblivionAiSystemState {
                faction_reactions: winning_faction_reactions(&lo),
                ..Default::default()
            };
            assert_eq!(
                state.faction_reactions[&(id(team), id(club))],
                if patched { 25 } else { -100 }
            );
            let hostile = id(base + 23);
            for who in [rival, coach, partner, hostile] {
                let r = g.world.placed.get(who).unwrap();
                let mut npc = OblivionNpcAiState {
                    form_id: who,
                    cell_id: id(location).0,
                    pos: r.pos,
                    ..Default::default()
                };
                sync_loaded_actor_profile(g, &mut npc, r.base, false);
                assert_eq!(npc.aggression, if who == hostile { 6 } else { 5 });
                state.npcs.insert(who, npc);
            }
            // Load the hostile actor only after the isolated sparring pair.
            let attacker = state.npcs.remove(&hostile).unwrap();
            sync_actor_packages(g, &mut state);
            assert_eq!(g.combat_target_of(rival), None);
            let reactions = &state.faction_reactions;
            let mut npc = state.npcs[&rival].clone();
            assert_ne!(
                evaluate_npc_combat_disposition(&npc, &[(id(club), 0)], reactions, 0),
                OblivionCombatDisposition::Hostile
            );
            npc.provoked = true;
            assert_eq!(
                evaluate_npc_combat_disposition(&npc, &[(id(club), 0)], reactions, 0),
                OblivionCombatDisposition::Hostile
            );
            assert!(g.start_combat(rival, partner));
            sync_actor_packages(g, &mut state);
            assert_eq!(g.combat_target_of(coach), None);
            assert_eq!(g.combat_target_of(rival), Some(partner));
            g.stop_combat(rival);
            state.npcs.insert(hostile, attacker);
            sync_actor_packages(g, &mut state);
            assert_eq!(g.combat_target_of(hostile), (!patched).then_some(coach));
        }
    }
}
