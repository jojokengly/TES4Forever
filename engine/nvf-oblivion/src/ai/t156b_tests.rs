use super::*;
use fnv_nav::Space;
use nvf_play::phys::{cells::PhysCell, PhysState};
fn scene() -> PhysState {
    let mut p = PhysState::default();
    p.world = nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(default()));
    p.reset(nvf_play::phys::cells::Space::Interior(72));
    p.cells.insert(PhysCell::Interior(72), default());
    p
}
#[test]
fn t156b_idle_high() {
    let mut p = scene();
    p.world
        .add_static_box(90, [0., 0., -10.], [500., 500., 10.]);
    p.world.update_queries();
    let pos = [0., 0., 10500.];
    let id = FormId(123);
    let space = Space::Interior(72);
    let mut state = OblivionAiSystemState {
        player_space: Some(space),
        player_cell_id: 72,
        ..default()
    };
    state.npcs.insert(
        id,
        OblivionNpcAiState {
            form_id: id,
            cell_id: 72,
            space: Some(space),
            pos,
            ..default()
        },
    );
    for _ in 0..10 {
        step_scripted_ai_with_world_nav(
            &mut state,
            1. / 60.,
            |_| (false, false),
            crate::nav::OblivionNavMode::Hybrid,
            space,
            None,
            Some(&mut p),
            None,
            |_| &[],
            |_| &[],
            |_| &[],
        );
    }
    eprintln!(
        "ready={} floor={:?} feet={:?}",
        p.ready_at(pos),
        p.ground_below(pos, 0., 11000.),
        state.npcs[&id].pos
    );
    let mut falls = nvf_play::falls::Falls::default();
    let (sc, _, _, actor) = fixture(122, "Height", pos[2], None);
    let mut air = gravity::Gravity::default();
    air.prepare(
        &sc.rt.as_ref().unwrap().game,
        &state,
        &[actor].into(),
        &mut p,
        &mut falls,
    );
    assert!(p.npcs.contains_key(&id.0), "missing airborne controller");
}

use nvf_play::script::ScriptState;
use std::path::Path;
#[test]
fn t156b_installed_sky() {
    let Some(root) = std::env::var_os("NVF_OBLIVION_DATA") else {
        return;
    };
    let dir = crate::test_fixtures::data_dir(&root);
    let names = ["Oblivion.esm"];
    nvf_assets::data::set_oblivion_game(true);
    let plugins = Box::leak(
        names
            .iter()
            .map(|n| fnv_esm::Plugin::open(&dir.join(n)).unwrap())
            .collect::<Vec<_>>()
            .into_boxed_slice(),
    );
    let schemas = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    let lo = Box::leak(Box::new(fnv_esm::LoadOrder::new(plugins).unwrap()));
    let schema = Box::leak(Box::new(
        fnv_esm::Schema::load_dir(schemas.join("oblivion")).unwrap(),
    ));
    let index = Box::leak(Box::new(fnv_world::WorldIndex::build(lo, schema)));
    let data = nvf_assets::GameData::open_for_plugins(&dir, &names, &schemas.join("nif")).unwrap();

    let mut sim = nvf_play::sim::SimState::new_with_mod_roots(lo, schema, index, &[]);
    let mut sc = ScriptState::over_plugins(plugins);
    let id = FormId(0x26b86);
    let pos = sim.refs.get(id).unwrap().pos;
    let space = Space::World(60);
    let cell = sim.refs.get(id).unwrap().cell.unwrap();
    assert!(!sim.present(id.0));
    nvf_play::script::with_world(sc.rt.as_mut().unwrap(), &mut sim, |rt| {
        let g = &mut rt.game;
        g.cfg.answer_ok_boxes = true;
        let marker = fnv_game::runner::resolve(g, "BorderWatchMapMarker").unwrap();
        let at = g.world.get(marker).unwrap().pos;
        g.set_actor_place(FormId::PLAYER_REF, Some(cell), at, 0.)
            .unwrap();
        g.set_loaded([cell].into());
        // Fixture prerequisite only. Let the actual quest detect proximity,
        // lock controls, time the weather and enable the linked actors.
        g.start_quest(FormId(0x146ad));
        g.set_stage(FormId(0x146ad), 65);
        for _ in 0..3000 {
            g.tick();
            if g.present(id) {
                break;
            }
        }
        eprintln!(
            "present={} controls={} stage={} timer={:?} weather={:?} menu={:?} pos={at:?}",
            g.present(id),
            g.player.controls_disabled[0],
            g.quest_state(FormId(0x146ad)).stage(),
            fnv_game::runner::quest_field(g, "DASheogorath", "var.timer"),
            fnv_game::runner::quest_field(g, "DASheogorath", "var.weatherOnce"),
            g.menu
        );
        assert!(g.present(id) && g.player.controls_disabled[0]);
        assert_eq!(g.quest_state(FormId(0x146ad)).stage(), 65);
    });
    assert!(sim.present(0x8c263));
    let play = nvf_play::PlayData {
        lo,
        schema,
        index,
        world: 60,
        interior: None,
        eye: pos,
        heading_deg: 0.,
        pitch_deg: 0.,
        auto_walk: 0.,
        start_at_cell_spot: false,
        packages: false,
    };
    let mut p = scene();
    p.reset(nvf_play::phys::cells::Space::Exterior);
    p.set_world(&play, 60);
    for (x, y) in nvf_play::phys::cells::wanted(fnv_world::cell_of(pos[0], pos[1])) {
        p.load(
            &nvf_play::phys::LoadCtx {
                d: &play,
                sim: &sim,
                data: Some(&data),
            },
            PhysCell::Exterior(x, y),
        );
    }
    p.world.update_queries();
    let mut state = OblivionAiSystemState {
        player_space: Some(space),
        player_in_exterior: true,
        ..default()
    };
    state.npcs.insert(
        id,
        OblivionNpcAiState {
            form_id: id,
            cell_id: cell.0,
            space: Some(space),
            pos,
            is_creature: true,
            ..default()
        },
    );
    nvf_play::script::with_world(sc.rt.as_mut().unwrap(), &mut sim, |rt| {
        assert!(rt.game.present(id) && rt.game.keeps_out_of_water(id) && !rt.game.flies(id));
        eprintln!(
            "sky {pos:?} ready={} ground={:?}",
            p.ready_at(pos),
            p.ground_below(pos, 0., 20000.)
        );
    });
    step_scripted_ai_with_world_nav(
        &mut state,
        1. / 60.,
        |_| (false, false),
        crate::nav::OblivionNavMode::Hybrid,
        space,
        None,
        Some(&mut p),
        None,
        |_| &[],
        |_| &[],
        |_| &[],
    );
    let drawn: BTreeSet<_> = [
        0x26b86, 0x26b89, 0x26b8a, 0x26b88, 0xc4ef, 0xc4f0, 0xc4f1, 0xc4f2, 0xc4f3, 0xc4f4, 0xc4f5,
        0xc4f6, 0xc4f7, 0x8c263, 0x8c264, 0x8c265, 0x8c266, 0x8c267, 0x897c4, 0x897c5, 0x897c6,
        0x897c7, 0x897c8, 0x897c9, 0x897ca, 0x897cb, 0x897cc, 0x897cd, 0x897ce, 0x897cf,
    ]
    .into_iter()
    .map(FormId)
    .collect();
    for &r in &drawn {
        let at = sim.refs.get(r).unwrap();
        assert_eq!(at.base, FormId(0x26b84));
        state.npcs.insert(
            r,
            OblivionNpcAiState {
                form_id: r,
                cell_id: at.cell.unwrap().0,
                space: Some(space),
                pos: at.pos,
                is_creature: true,
                ..default()
            },
        );
    }
    let mut air = gravity::Gravity::default();
    let mut falls = nvf_play::falls::Falls::default();
    nvf_play::script::with_world(sc.rt.as_mut().unwrap(), &mut sim, |rt| {
        let g = &mut rt.game;

        eprintln!("cell={cell:?} space={:?} present={} off={} immobile={} dead={} creature={} ready={} actors={}",cell_space(g,cell.0),g.present(id),g.ai_off(id),g.is_immobile(id),g.is_dead(id),g.keeps_out_of_water(id),p.ready_at(pos),drawn.len());
        air.prepare(g, &state, &drawn, &mut p, &mut falls);
    });
    assert!(p.npcs.contains_key(&id.0), "missing airborne controller");
    assert_eq!(p.npcs.len(), drawn.len());
    let mut events = vec![];
    for tick in 0..1300 {
        if tick % 4 == 0 {
            nvf_play::script::with_world(sc.rt.as_mut().unwrap(), &mut sim, |rt| {
                air.prepare(&rt.game, &state, &drawn, &mut p, &mut falls);
            });
        }
        for &r in &drawn {
            if let Some(b) = p.npcs.get_mut(&r.0) {
                let z = b.ch.feet[2];
                let step = p.world.move_character(&mut b.ch, default());
                if let Some((height, air_time)) = falls.step(r.0, z, &step, p.world.params.dt) {
                    events.push(nvf_play::falls::Fell {
                        actor: r,
                        height,
                        air_time,
                        feet: step.feet,
                    });
                }
            }
        }
        air.publish(&mut p, &mut falls, &mut sim, &mut state);
        if p.npcs.is_empty() {
            break;
        }
    }
    assert_eq!(
        events.len(),
        drawn.len(),
        "still falling {:?}",
        p.npcs.keys()
    );
    let mut app = App::new();
    app.add_plugins(nvf_play::falls::FallsPlugin)
        .insert_resource(falls)
        .insert_resource(sim)
        .insert_resource(sc)
        .init_resource::<nvf_play::combat::CombatStats>()
        .init_resource::<nvf_play::combat::HitFeedback>()
        .add_message::<nvf_play::combat::ActorHit>()
        .add_message::<nvf_play::sfx::PlaySound>();
    for e in events {
        assert!(e.height > 1000. && e.air_time > 0.);
        assert_eq!(state.npcs[&e.actor].pos, e.feet);
        app.world_mut().write_message(e);
    }
    app.update();
    app.update();
    let mut sim = app
        .world_mut()
        .remove_resource::<nvf_play::sim::SimState>()
        .unwrap();
    let mut sc = app.world_mut().remove_resource::<ScriptState>().unwrap();
    nvf_play::script::with_world(sc.rt.as_mut().unwrap(), &mut sim, |rt| {
        let g = &mut rt.game;
        g.run_held_deaths();
        assert_eq!(drawn.iter().filter(|&&r| g.is_dead(r)).count(), drawn.len());
        eprintln!("dying={} script={:?}", g.is_dying(id), g.ref_script(id));
        g.frames(300);
        eprintln!(
            "stage={} counter={:?}",
            g.quest_state(FormId(0x146ad)).stage(),
            fnv_game::runner::quest_field(g, "DASheogorath", "var.dogsdead")
        );
        assert_eq!(
            fnv_game::runner::quest_field(g, "DASheogorath", "var.dogsdead")
                .unwrap()
                .as_f64(),
            Some(30.)
        );
        g.frames(300);
        assert_eq!(
            fnv_game::runner::quest_field(g, "DASheogorath", "var.dogsdead")
                .unwrap()
                .as_f64(),
            Some(30.)
        );
        assert!(g.quest_state(FormId(0x146ad)).stage() >= 70);
        assert!(!g.player.controls_disabled[0]);
    });
}

// Winning reference height, independent of labels and slot numbers.
fn fixture(
    seed: u32,
    label: &str,
    z: f32,
    flags: Option<u32>,
) -> (ScriptState, OblivionAiSystemState, PhysState, FormId) {
    use crate::same_cell_door_drop_tests::{sub, tes4_grup, tes4_plugin, tes4_rec};
    let cell = 72u32;
    let actor = FormId(seed + 1);
    let base = seed + 2;
    let mut body = sub(b"FULL", format!("{label}\0").as_bytes());
    let mut acbs = [0; 16];
    acbs[..4].copy_from_slice(&flags.unwrap_or(0).to_le_bytes());
    body.extend(sub(b"ACBS", &acbs));
    let sig = if flags.is_some() { b"CREA" } else { b"NPC_" };
    let refs = |height: f32| {
        let mut pose = [0; 24];
        pose[8..12].copy_from_slice(&height.to_le_bytes());
        let item = tes4_rec(
            if flags.is_some() { b"ACRE" } else { b"ACHR" },
            0x400,
            actor.0,
            &[sub(b"NAME", &base.to_le_bytes()), sub(b"DATA", &pose)].concat(),
        );
        [
            tes4_rec(b"CELL", 0, cell, &sub(b"DATA", &[1])),
            tes4_grup(
                cell.to_le_bytes(),
                6,
                &tes4_grup(cell.to_le_bytes(), 8, &item),
            ),
        ]
        .concat()
    };
    let plugins = [
        tes4_plugin(
            "Tower.esm",
            &[],
            &[(sig, tes4_rec(sig, 0, base, &body)), (b"CELL", refs(7.))],
        ),
        tes4_plugin("Height.esp", &["Tower.esm"], &[(b"CELL", refs(z))]),
    ];
    let sc = ScriptState::over_plugins(&plugins);
    let pos = sc
        .rt
        .as_ref()
        .unwrap()
        .game
        .world
        .placed
        .get(actor)
        .unwrap()
        .pos;
    assert_eq!(pos[2], z);
    let mut state = OblivionAiSystemState::default();
    state.npcs.insert(
        actor,
        OblivionNpcAiState {
            form_id: actor,
            cell_id: cell,
            space: Some(Space::Interior(cell)),
            pos,
            is_creature: flags.is_some(),
            ..default()
        },
    );
    let mut p = scene();
    p.world
        .add_static_box(seed + 7, [0., 0., -10.], [500., 500., 10.]);
    p.world.update_queries();
    (sc, state, p, actor)
}

#[test]
fn t156b_winning_height_and_exclusions() {
    for (seed, label, height, flags, expect) in [
        (8000, "East", 0., None, false),
        (9400, "Est", 12., None, false),
        (10300, "Ost", 155., None, true),
        (12500, "Est", 2400., Some(0x40), true),
        (15000, "Fly", 2400., Some(0x20), false),
        (16000, "Swim", 2400., Some(0x10), false),
        (18300, "Est", 2400., None, true),
    ] {
        let (mut sc, mut state, mut p, id) = fixture(seed, label, height, flags);
        let g = &mut sc.rt.as_mut().unwrap().game;
        let mut air = gravity::Gravity::default();
        let mut falls = nvf_play::falls::Falls::default();
        let drawn = [id].into();
        air.prepare(g, &state, &drawn, &mut p, &mut falls);
        assert_eq!(air.owns(id), expect, "{seed}");
        if !expect {
            continue;
        }
        g.world.set_enabled(id, false).unwrap();
        air.prepare(g, &state, &drawn, &mut p, &mut falls);
        assert!(!air.owns(id) && p.npcs.is_empty() && falls.interval(id.0).is_none());
        g.world.set_enabled(id, true).unwrap();
        let npc = state.npcs.get_mut(&id).unwrap();
        npc.active_drop = Some((npc.pos, [0.; 3]));
        air.prepare(g, &state, &drawn, &mut p, &mut falls);
        assert!(!air.owns(id));
        state.npcs.get_mut(&id).unwrap().active_drop = None;
        g.extra.entry(id).or_default().unconscious = true;
        air.prepare(g, &state, &drawn, &mut p, &mut falls);
        assert!(!air.owns(id));
        g.extra.entry(id).or_default().unconscious = false;
        g.extra.entry(id).or_default().restrained = true;
        air.prepare(g, &state, &drawn, &mut p, &mut falls);
        assert!(!air.owns(id));
        g.extra.entry(id).or_default().restrained = false;
        let mut empty = scene();
        air.prepare(g, &state, &drawn, &mut empty, &mut falls);
        assert!(!air.owns(id));
        p.cells.clear();
        air.prepare(g, &state, &drawn, &mut p, &mut falls);
        assert!(!air.owns(id));
        p.cells.insert(PhysCell::Interior(72), default());
        air.prepare(g, &state, &drawn, &mut p, &mut falls);
        assert!(air.owns(id));
        g.world.get(id).unwrap().pos = [0.; 3];
        air.prepare(g, &state, &drawn, &mut p, &mut falls);
        assert!(!air.owns(id) && p.npcs.is_empty());
    }
}

fn descend(restore: bool, water: bool, roof: bool) -> Option<(f32, f32)> {
    let (mut sc, mut state, mut p, id) = fixture(9420, "Plateau", 2500., None);
    let rt = sc.rt.as_mut().unwrap();
    let forms = rt.game.world.forms;
    let refs = rt.game.world.placed;
    let mut sim = nvf_play::sim::SimState {
        forms,
        refs,
        world: fnv_sim::World::new(forms, refs, default()),
    };
    let mut air = gravity::Gravity::default();
    let mut falls = nvf_play::falls::Falls::default();
    let mut loaded = false;
    if water {
        p.world
            .set_water(fnv_phys::WaterArea::Interior, Some(1100.));
    }
    if roof {
        p.world
            .add_static_box(303, [0., 0., 2290.], [500., 500., 10.]);
        p.world.update_queries();
    }
    for _ in 0..900 {
        nvf_play::script::with_world(rt, &mut sim, |rt| {
            air.prepare(&rt.game, &state, &[id].into(), &mut p, &mut falls)
        });
        let b = p.npcs.get_mut(&id.0).unwrap();
        let z = b.ch.feet[2];
        let step = p.world.move_character(&mut b.ch, default());
        let impact = falls.step(id.0, z, &step, p.world.params.dt);
        air.publish(&mut p, &mut falls, &mut sim, &mut state);
        if step.grounded || step.swimming {
            assert_eq!(step.swimming, water);
            assert!(p.npcs.is_empty() && falls.interval(id.0).is_none());
            assert_eq!(loaded, restore);
            if let Some((height, _)) = impact {
                nvf_play::script::with_world(rt, &mut sim, |rt| {
                    let game = &mut rt.game;
                    assert!(game.ref_script(id).is_none());
                    game.extra.entry(id).or_default().essential = Some(restore);
                    let damage =
                        fnv_combat::oblivion::fall_damage_oblivion_height(height, 5, false);
                    if damage > 0. {
                        let result = game.hit(id, f64::from(damage), default());
                        assert_eq!(result.died, !restore);
                        assert_eq!(game.is_out_cold(id), restore);
                    }
                });
            }
            return impact;
        }
        if restore && !loaded && step.feet[2] < 165. {
            let speed = p.npcs[&id.0].ch.vertical_speed;
            let interval = falls.interval(id.0);
            let mut w = bevy::prelude::World::new();
            w.insert_resource(air);
            let payload = (gravity::SAVE.save)(&w).unwrap();
            let mut fresh = bevy::prelude::World::new();
            fresh.init_resource::<gravity::Gravity>();
            (gravity::SAVE.load)(&mut fresh, &payload);
            air = fresh.remove_resource::<gravity::Gravity>().unwrap();
            nvf_play::script::with_world(rt, &mut sim, |rt| {
                let g = &mut rt.game;
                let bytes = fnv_game::snapshot_serde::snapshot_to_vec(&g.snapshot()).unwrap();
                let snap = fnv_game::snapshot_serde::snapshot_from_slice(&bytes).unwrap();
                let world = fnv_sim::World::restore(forms, refs, &snap.sim).unwrap();
                *g = fnv_game::Game::restore(g.data, world, g.cfg, &snap).unwrap();
            });
            p = scene();
            p.world
                .add_static_box(321, [0., 0., -10.], [500., 500., 10.]);
            p.world.update_queries();
            falls = default();
            // First frames can precede rig and AI registration.
            nvf_play::script::with_world(rt, &mut sim, |rt| {
                air.prepare(&rt.game, &default(), &default(), &mut p, &mut falls)
            });
            assert!(p.npcs.is_empty());
            nvf_play::script::with_world(rt, &mut sim, |rt| {
                air.prepare(&rt.game, &state, &[id].into(), &mut p, &mut falls)
            });
            assert_eq!(speed, p.npcs[&id.0].ch.vertical_speed);
            assert_eq!(interval, falls.interval(id.0));
            loaded = true;
        }
    }
    panic!("no contact")
}

#[test]
fn t156b_cold_fall_water_and_roof() {
    let full = descend(false, false, false).unwrap();
    assert!(full.0 > 2400.);
    assert_eq!(descend(true, false, false), Some(full));
    assert!(descend(false, true, false).is_none());
    let short = descend(false, false, true).unwrap();
    assert!((190.0..210.0).contains(&short.0));
    assert_eq!(
        fnv_combat::oblivion::fall_damage_oblivion_height(short.0, 5, false),
        0.
    );
}

#[test]
fn t156b_nested_spawn_and_save_remap() {
    for (seed, label) in [(3251, "Tour"), (7711, "Turm")] {
        let (mut sc, mut state, mut p, root) = fixture(seed, label, 1700., None);
        let g = &mut sc.rt.as_mut().unwrap().game;
        let mut air = gravity::Gravity::default();
        let mut falls = nvf_play::falls::Falls::default();
        let mut parent = root;
        for x in [120., 240.] {
            let pos = [x, 0., 2500.];
            let child = g
                .world
                .place(FormId(seed + 2), Some(FormId(72)), pos, [0.; 3], 1)
                .unwrap();
            g.world.set_enable_parent(child, Some(parent));
            let mut npc = state.npcs[&root].clone();
            npc.form_id = child;
            npc.pos = pos;
            state.npcs.insert(child, npc);
            parent = child;
        }
        let drawn = state.npcs.keys().copied().collect();
        for enabled in [false, true, false, true] {
            g.world.set_enabled(root, enabled).unwrap();
            air.prepare(g, &state, &drawn, &mut p, &mut falls);
            assert_eq!(p.npcs.len(), if enabled { 3 } else { 0 });
            assert_eq!(air.owns(parent), enabled);
        }
        let mut w = World::new();
        w.insert_resource(air);
        let mut value = (gravity::SAVE.save)(&w).unwrap();
        let saved = [fnv_save::PluginEntry {
            name: "Tower.esm".into(),
            size: 1,
        }];
        let remap =
            fnv_save::PluginRemap::from_names(&saved, &["Other.esm".into(), "Tower.esm".into()]);
        let mut missing = value.clone();
        gravity::SAVE.remap.unwrap()(
            &mut missing,
            &fnv_save::PluginRemap::from_names(&saved, &[]),
        );
        assert_eq!(missing.as_object().unwrap().len(), 0);
        gravity::SAVE.remap.unwrap()(&mut value, &remap);
        assert_eq!(
            value[(root.0 + (1 << 24)).to_string()]["cell"],
            72 + (1 << 24)
        );
        assert_eq!(value[parent.0.to_string()]["cell"], 72 + (1 << 24));
    }
}
