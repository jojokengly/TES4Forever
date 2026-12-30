use super::fixture_in_order;
use crate::ai::{
    step_oblivion_ai_state, sync_actor_packages, sync_loaded_actor_profile, OblivionAiSystemState,
    OblivionNpcAiState,
};
use crate::oblivion_combat::{OblivionCombatSfxRequest, OblivionShieldSparkRequest};
use bevy::prelude::*;
use fnv_game::{
    detection::{Settings, Situation},
    runner::call_value,
    Game,
};
use fnv_sim::FormId;
use nvf_play::{
    combat::{ActorHit, ActorStrike, CombatStats, ForcedHitReaction, HitFeedback},
    script::{with_world, ScriptState},
    sim::SimState,
};

fn reload(g: &mut Game<'static>) {
    use fnv_game::snapshot_serde::{snapshot_from_slice, snapshot_to_vec};
    let snap = snapshot_from_slice(&snapshot_to_vec(&g.snapshot()).unwrap()).unwrap();
    let world = fnv_sim::World::restore(g.world.forms, g.world.placed, &snap.sim).unwrap();
    *g = Game::restore(g.data, world, Default::default(), &snap).unwrap();
}
fn measure(g: &mut Game<'_>, a: FormId, b: FormId, missing: bool) {
    g.time += 0.2;
    let settings = Settings::read(g);
    g.begin_detection_round();
    g.prepare_round_hostility(&[a, b]);
    if !missing {
        for (one, two) in [(a, b), (b, a)] {
            let at = g.world.get(two).unwrap().pos;
            let dist = Vec3::from(at).distance(g.world.get(one).unwrap().pos.into());
            let det = g
                .detect(
                    &settings,
                    one,
                    two,
                    &Situation {
                        distance: dist.into(),
                        line_of_sight: true,
                        in_view: true,
                        light: 95.,
                        moving: true,
                        ..Default::default()
                    },
                )
                .0;
            g.observe_threat(one, two, &det, at);
        }
    }
    let mut loaded = std::collections::BTreeSet::from([a, FormId::PLAYER_REF]);
    if !missing {
        loaded.insert(b);
    }
    g.lose_unmeasured(&loaded);
    g.end_detection_hostility();
    g.call_allies();
    g.settle_awareness();
    g.end_detection_round();
}

fn duel(
    mut script: ScriptState,
    a: FormId,
    b: FormId,
    quest: Option<FormId>,
    play: Option<nvf_play::PlayWorld>,
) {
    let g = &mut script.rt.as_mut().unwrap().game;
    let cell = g.cell_of(b).unwrap();
    let mut ai = OblivionAiSystemState::default();
    for id in [a, b] {
        let r = g.world.get(id).unwrap();
        let mut npc = OblivionNpcAiState {
            form_id: id,
            cell_id: cell.0,
            pos: r.pos,
            energy: 80,
            ..Default::default()
        };
        let base = r.base;
        sync_loaded_actor_profile(g, &mut npc, base, false);
        ai.npcs.insert(id, npc);
    }
    measure(g, a, b, false);
    reload(g);
    g.set_loaded([cell].into_iter().collect());
    for missing in [true, false, false, false, false] {
        measure(g, a, b, missing);
        for (one, two) in [(a, b), (b, a)] {
            assert_eq!(g.combat_target_of(one), Some(two));
            assert!(g.wants_weapon_out(one));
        }
    }
    // Supply the shared fighter's stop/strike band; the live TES4
    // package consumer owns movement. No player attacks or provocation.
    for id in [a, b] {
        g.awareness.engage.insert(id, (80., 100.));
    }
    sync_actor_packages(g, &mut ai);
    assert_eq!(ai.melee_pursuit.len(), 2);
    let weapon = play.as_ref().map(|world| {
        let inv = g.world.inspect_inventory(b).unwrap();
        let equipped = inv
            .equipped_iter()
            .find(|&item| crate::oblivion_combat::decode_tes4_weapon(world.0.lo, item).is_some())
            .expect("defender must equip an authored weapon");
        equipped
    });
    let mut pending = vec![];
    let mut blows = vec![];
    let mut cooldown = 0.;
    for _ in 0..300 {
        let dt = 1. / 60.;
        step_oblivion_ai_state(&mut ai, dt);
        assert!(ai.pending_chatter.is_empty());
        assert!(ai.pending_melee_attacks.is_empty());
        let delta = Vec3::from(ai.npcs[&a].pos) - Vec3::from(ai.npcs[&b].pos);
        let near = delta.truncate().length() <= g.awareness.engage[&b].1;
        cooldown -= dt;
        for (_, blow) in ActorStrike::take_due(&mut pending, dt) {
            if near {
                blows.push(blow);
            }
        }
        if ActorStrike::decision_due(g.wants_weapon_out(b), near, false, delta.z, cooldown) {
            cooldown = 0.5;
            pending.push((
                0.2,
                ActorStrike {
                    attacker: b,
                    target: a,
                    weapon,
                    creature_damage: None,
                    point: ai.npcs[&a].pos,
                    dir: delta.normalize_or_zero().to_array(),
                    anim: None,
                },
            ));
        }
    }
    assert!(!blows.is_empty());
    let before = g.health_now_and_full(a).0;
    let forms = g.world.forms;
    let refs = g.world.placed;
    let sim = SimState {
        forms,
        refs,
        world: std::mem::replace(
            &mut g.world,
            fnv_sim::World::new(forms, refs, Default::default()),
        ),
    };
    let mut app = App::new();
    app.insert_resource(script)
        .insert_resource(sim)
        .init_resource::<CombatStats>()
        .init_resource::<HitFeedback>()
        .add_message::<ActorStrike>()
        .add_message::<ActorHit>()
        .add_message::<ForcedHitReaction>()
        .add_message::<OblivionCombatSfxRequest>()
        .add_message::<OblivionShieldSparkRequest>()
        .add_systems(Update, crate::oblivion_combat_hooks::oblivion_actor_attacks);
    if let Some(play) = play {
        app.insert_resource(play);
    }
    for blow in blows {
        app.world_mut().write_message(blow);
        app.update();
        let dead = app
            .world_mut()
            .resource_scope(|w, mut s: Mut<ScriptState>| {
                with_world(
                    s.rt.as_mut().unwrap(),
                    &mut w.resource_mut::<SimState>(),
                    |rt| rt.game.is_dead(a),
                )
            });
        if dead {
            break;
        }
    }
    assert!(app.world().resource::<CombatStats>().actor_strikes > 0);
    app.world_mut()
        .resource_scope(|w, mut s: Mut<ScriptState>| {
            with_world(
                s.rt.as_mut().unwrap(),
                &mut w.resource_mut::<SimState>(),
                |rt| {
                    let g = &mut rt.game;
                    assert!(g.health_now_and_full(a).0 < before);
                    g.settle_awareness();
                    if let Some(q) = quest {
                        assert!(
                            g.is_dead(a),
                            "expected real lethal strikes, health {:?}",
                            g.health_now_and_full(a)
                        );
                        // Allow the normal dying timer to deliver OnDeath.
                        for _ in 0..300 {
                            if !g.is_dying(a) {
                                break;
                            }
                            g.tick();
                        }
                        assert_eq!(g.quests[&q].stage(), 50);
                    }
                    if g.is_dead(a) {
                        assert!(g.combat_target_of(b).is_none());
                        assert!(!g.awareness.forced.contains(&(b, a)));
                    }
                },
            )
        });
}

#[test]
fn t56_installed() {
    installed(false);
}

#[test]
fn t68_installed_retaliation() {
    installed(true);
}

fn installed(interrupted: bool) {
    let Ok(root) = std::env::var("NVF_OBLIVION_DATA") else {
        return;
    };
    let plugins =
        [fnv_esm::Plugin::open(&std::path::Path::new(&root).join("Data/Oblivion.esm")).unwrap()];
    let mut script = ScriptState::over_plugins(&plugins);
    let g = &mut script.rt.as_mut().unwrap().game;
    let a = g.world.placed.by_edid("AldosOthranRef").unwrap();
    let b = g.world.placed.by_edid("MS10CHG01Ref").unwrap();
    let cell = g.cell_of(b).unwrap();
    g.world.get(FormId::PLAYER_REF).unwrap().cell = Some(cell);
    g.set_loaded([cell].into_iter().collect());
    for (id, pos) in [(a, [122956., 89503., 7195.]), (b, [122838., 89493., 7186.])] {
        let r = g.world.get(id).unwrap();
        r.cell = Some(cell);
        r.pos = pos;
    }
    let q = g.data.edids["ms10"];
    // Replay the prerequisite stage results, including the authored change
    // to essential status. Starting at the confrontation alone omits it.
    g.start_quest(q);
    for stage in [10, 20, 40] {
        assert!(g.set_stage(q, stage));
    }
    assert!(!fnv_game::functions::essential(g, a));
    // The preceding conversation has completed six lines. Let the seventh
    // line evaluate its conditions and signal the actor's GameMode script.
    g.store(
        fnv_game::InstKey::Quest { quest: q },
        g.data.quests[&q].script,
        1,
        fnv_script::vm::Value::Num(6.),
        "fixture",
        true,
    );
    assert!(g.combat_target_of(a).is_none());
    g.run_info(FormId(0x3C2B7), Some(a), false).unwrap();
    g.ref_event(a, fnv_game::game::event::GAME_MODE, None, None);
    assert_eq!(g.combat_target_of(a), Some(b));
    if interrupted {
        // An essential knockout clears only the victim's outgoing order.
        let blow = || fnv_game::combat::HitInfo {
            attacker: Some(a),
            ..Default::default()
        };
        let hp = g.health_now_and_full(b).0;
        assert!(g.hit(b, f64::from(hp) + 1., blow()).knocked_out);
        g.settle_awareness();
        assert!(g.awareness.forced.contains(&(a, b)));
        assert!(!g.awareness.forced.contains(&(b, a)));
        for _ in 0..300 {
            if g.knockout(b).is_none() {
                break;
            }
            g.time += 0.1;
            g.tick_knockouts(0.1);
        }
        assert!(g.knockout(b).is_none());
        measure(g, a, b, false);
        assert_eq!(g.combat_target_of(a), Some(b));
        assert_eq!(g.combat_target_of(b), None);
        let hit = g.hit(b, 1., blow());
        assert!(hit.dealt > 0. && !hit.knocked_out, "{hit:?}");
        receive_hit(g, a, b);
    }
    assert_eq!(g.combat_target_of(b), Some(a));
    let play = interrupted.then(|| {
        let plugins = Box::leak(Box::new(plugins));
        let lo = Box::leak(Box::new(fnv_esm::LoadOrder::new(plugins).unwrap()));
        let schemas =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/oblivion");
        let schema = Box::leak(Box::new(fnv_esm::Schema::load_dir(schemas).unwrap()));
        let index = Box::leak(Box::new(fnv_world::WorldIndex::build(lo, schema)));
        nvf_play::PlayWorld(nvf_play::PlayData {
            lo,
            schema,
            index,
            world: g.world.placed.world_of(cell).unwrap().0,
            interior: None,
            eye: g.world.get(b).unwrap().pos,
            heading_deg: 0.,
            pitch_deg: 0.,
            auto_walk: 0.,
            start_at_cell_spot: false,
            packages: true,
        })
    });
    duel(script, a, b, Some(q), play);
}

#[test]
fn t56_remapped_stop_and_damage() {
    for (base, name, shift) in [(6100, "Witness", 0), (7400, "Testigo", 1 << 24)] {
        let mut script = fixture_in_order(true, base, name, false, shift != 0);
        let g = &mut script.rt.as_mut().unwrap().game;
        let a = FormId(shift + base + 5);
        let b = FormId(a.0 + 1);
        for (id, x) in [(a, 0.), (b, 360.)] {
            g.world.get(id).unwrap().pos = [x, 0., 0.];
            g.extra
                .entry(id)
                .or_default()
                .factions
                .insert(FormId(shift + base + 20), 0);
        }
        let start = format!("0x{:08X}.StartCombat 0x{:08X}", a.0, b.0);
        call_value(g, &start).unwrap();
        assert_eq!(g.combat_target_of(b), Some(a));
        call_value(g, &format!("0x{:08X}.StopCombat", a.0)).unwrap();
        g.settle_awareness();
        assert_eq!(g.combat_target_of(a), None);
        assert_eq!(g.combat_target_of(b), None);
        assert!(g.awareness.forced.is_empty());
        g.world.set_enabled(b, false).unwrap();
        call_value(g, &start).unwrap();
        assert!(g.awareness.forced.is_empty());
        g.world.set_enabled(b, true).unwrap();
        call_value(g, &start).unwrap();
        duel(script, a, b, None, None);
    }
}

#[test]
fn t56_winning_disabled_reference_and_absent_target_refuse() {
    use super::{group, grup_top, header, rec, sub};
    for disabled in [false, true] {
        let mut plugins = vec![];
        for patch in [false, true] {
            let mut data = header(true, if patch { &["Town.esm"] } else { &[] });
            if !patch {
                for id in [3300, 3301] {
                    data.extend(grup_top(
                        b"NPC_",
                        &rec(b"NPC_", id, &sub(b"FULL", b"Citizen\0"), true),
                        true,
                    ));
                }
            }
            let mut refs = vec![];
            for id in [3300u32, 3301] {
                if patch && id == 3300 {
                    continue;
                }
                let mut row = rec(
                    b"ACHR",
                    id + 10,
                    &[sub(b"NAME", &id.to_le_bytes()), sub(b"DATA", &[0; 24])].concat(),
                    true,
                );
                if patch && disabled {
                    row[8..12].copy_from_slice(&0x800u32.to_le_bytes());
                }
                refs.extend(row);
            }
            let room = [
                rec(b"CELL", 3320, &sub(b"DATA", &[1]), true),
                group(3320, 6, &group(3320, 9, &refs, true), true),
            ]
            .concat();
            data.extend(grup_top(b"CELL", &room, true));
            plugins.push(
                fnv_esm::Plugin::parse(&data, if patch { "Change.esp" } else { "Town.esm" }.into())
                    .unwrap(),
            );
        }
        let mut script = ScriptState::over_plugins(&plugins);
        let g = &mut script.rt.as_mut().unwrap().game;
        let (a, b) = (FormId(3310), FormId(3311));
        assert_eq!(g.present(b), !disabled);
        call_value(g, "0xCEE.StartCombat 0xFFFF").unwrap();
        assert!(g.awareness.forced.is_empty());
        call_value(g, "0xCEE.StartCombat 0xCEF").unwrap();
        assert_eq!(g.combat_target_of(a), (!disabled).then_some(b));
        assert_eq!(g.combat_target_of(b), (!disabled).then_some(a));
        call_value(g, "0xCEF.StopCombat").unwrap();
        g.settle_awareness();
        assert!(g.awareness.forced.is_empty());
        assert_eq!(g.combat_target_of(a), None);
    }
}

fn receive_hit(g: &mut Game<'_>, a: FormId, b: FormId) {
    use fnv_game::provocation::Note;
    let at = g.world.get(a).unwrap().pos;
    assert!(g.comrades(a, b));
    assert!(g.awareness.forced.contains(&(a, b)));
    g.provocations.take_notes();
    let engaged = g.combat_target_of(b) == Some(a);
    g.attacked_by(b, a);
    let hurt = g.hurt_by(b, a, at);
    g.call_allies();
    g.settle_awareness();
    let notes = g.provocations.take_notes();
    assert!(
        !notes
            .iter()
            .any(|n| matches!(n, Note::Ignored { actor, by, .. } if *actor == b && *by == a)),
        "{notes:?}"
    );
    assert_eq!(
        notes
            .iter()
            .filter(|n| matches!(n, Note::Assaulted { actor, by, .. } if *actor == b && *by == a))
            .count(),
        usize::from(!engaged)
    );
    assert!(hurt);
    assert_eq!(
        g.awareness
            .get(b)
            .and_then(|aw| aw.combat_target())
            .map(|(id, _)| id),
        Some(a)
    );
    assert!(g.wants_weapon_out(b));
}

#[test]
fn t68_one_way_order_and_stray_hits() {
    for (base, name, shift) in [(6100, "Witness", 0), (7400, "Testigo", 1 << 24)] {
        let mut script = fixture_in_order(true, base, name, false, shift != 0);
        let g = &mut script.rt.as_mut().unwrap().game;
        let a = FormId(shift + base + 5);
        let b = FormId(a.0 + 1);
        for id in [a, b] {
            g.extra
                .entry(id)
                .or_default()
                .factions
                .insert(FormId(shift + base + 20), 0);
        }
        assert!(g.comrades(a, b));
        stray(g, a, b);
        assert!(g.start_combat(a, FormId::PLAYER_REF));
        stray(g, a, b);
        g.stop_combat(a);
        assert!(g.start_combat(a, b));
        call_value(g, &format!("0x{:08X}.SetRestrained 1", b.0)).unwrap();
        g.attacked_by(b, a);
        assert!(g.combat_target_of(b).is_none());
        call_value(g, &format!("0x{:08X}.SetRestrained 0", b.0)).unwrap();
        receive_hit(g, a, b);
        receive_hit(g, a, b);
        call_value(g, &format!("0x{:08X}.StopCombat", a.0)).unwrap();
        g.settle_awareness();
        stray(g, a, b);
        assert!(!g.would_attack(b, a));
        assert!(g.combat_target_of(b).is_none());
        assert!(g.awareness.forced.is_empty());
    }
}

fn stray(g: &mut Game<'_>, a: FormId, b: FormId) {
    g.provocations.take_notes();
    assert!(!g.attacked_by(b, a));
    use fnv_game::provocation::Note;
    assert!(g.provocations.take_notes().iter().any(|n| {
        matches!(n, Note::Ignored { actor, by, why: "a stray hit by an ally or friend" } if *actor == b && *by == a)
    }));
    assert!(g.combat_target_of(b).is_none());
}

#[test]
fn t68_fallout_keeps_friendly_fire_rules() {
    let mut script = fixture_in_order(false, 6100, "Neighbour", false, false);
    let g = &mut script.rt.as_mut().unwrap().game;
    let a = FormId(6100 + 5);
    let b = FormId(a.0 + 1);
    assert!(!g.is_oblivion());
    assert!(g.comrades(a, b));
    assert!(g.start_combat(a, b));
    stray(g, a, b);
}
