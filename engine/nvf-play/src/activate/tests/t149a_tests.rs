use super::*;
use crate::furniture::{set_use, PlayerSeat};
use crate::script::{with_world, ScriptState};
use fnv_actor::furniture::state;
use fnv_game::game::Game;
use fnv_game::runner::Action as Step;

fn sitting(g: &mut Game<'_>) -> f64 {
    let ctx = fnv_game::functions::Ctx {
        unit: "fixture".into(),
        opcode: 0x109f,
        on: Some(FormId::PLAYER_REF),
        self_ref: None,
        action_ref: None,
        quest: None,
        inst: None,
        in_condition: false,
    };
    g.call_function(&ctx, &[]).num()
}

fn sit(app: &mut App, chair: u32, feet: [f32; 3]) {
    let mut sc = app.world_mut().resource_mut::<ScriptState>();
    set_use(&mut sc, FormId::PLAYER_REF.0, Some((chair, 12, state::ON)));
    let mut seat = app.world_mut().resource_mut::<PlayerSeat>();
    seat.on = Some(chair);
    seat.hold = Some(feet);
    seat.seated = true;
}

fn pilot_click(app: &mut App, id: FormId) {
    let mut sc = app.world_mut().remove_resource::<ScriptState>().unwrap();
    let rt = sc.rt.as_mut().unwrap();
    let serial = rt.game.dialogue_serial;
    with_world(rt, &mut app.world_mut().resource_mut::<SimState>(), |rt| {
        rt.activate_as_player(id)
    })
    .unwrap();
    assert_eq!(rt.game.dialogue_serial, serial + 1);
    assert_eq!(sitting(&mut rt.game), 3.);
    app.insert_resource(sc);
}

fn hold(app: &App, wait: &mut aim::SeatEntryWait, now: f64) -> Result<bool, &'static str> {
    let mut intent = crate::player::MoveIntent { forward: 1., right: -1., jump: true, ..default() };
    let result = wait.pending(app.world().resource(), app.world().resource(), now, &mut intent);
    if result != Ok(false) {
        assert_eq!((intent.forward, intent.right, intent.jump), (0., 0., false));
    }
    result
}

fn turn(app: &mut App, id: u32) -> bool {
    app.init_resource::<aim::PickView>().init_resource::<bevy::diagnostic::FrameCount>();
    let eye = app.world().resource::<Player>().eye();
    let points = aim::samples(
        &mut app.world_mut().resource_mut::<PhysState>(),
        None,
        id,
        eye,
        None,
    );
    for point in points {
        let mut player = app.world_mut().resource_mut::<Player>();
        (player.heading, player.pitch) = crate::control::Crosshair::aim_at(None, eye, point);
        app.update();
        let Some(t) = app.world().resource::<Target>().0.clone() else {
            continue;
        };
        let look = app.world().resource::<Player>().look_dir();
        let view = *app.world().resource::<aim::PickView>();
        if aim::PickView::check(
            Some(view), &mut app.world_mut().resource_mut::<PhysState>(),
            Some(&t), id, eye, look, None,
        ).is_ok()
        {
            eprintln!(
                "eye={eye:?} target={id:x} hit={} point={point:?}",
                t.distance
            );
            return true;
        }
    }
    false
}

#[test]
fn t149a_installed_seat_and_greeting() {
    let Some(root) = std::env::var_os("NVF_OBLIVION_DATA") else {
        return;
    };
    let mut dir = std::path::PathBuf::from(root);
    if !dir.join("Oblivion.esm").exists() {
        dir.push("Data");
    }
    nvf_assets::data::set_oblivion_game(true);
    let schemas = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    let names = ["Oblivion.esm", "DLCShiveringIsles.esp"];
    let files = Box::leak(Box::new(
        names.map(|n| fnv_esm::Plugin::open(&dir.join(n)).unwrap()),
    ));
    let lo = Box::leak(Box::new(fnv_esm::LoadOrder::new(files).unwrap()));
    let schema = Box::leak(Box::new(
        fnv_esm::Schema::load_dir(schemas.join("oblivion")).unwrap(),
    ));
    let index = Box::leak(Box::new(WorldIndex::build(lo, schema)));
    let assets =
        nvf_assets::GameData::open_for_plugins(&dir, &names, &schemas.join("nif")).unwrap();
    let mut sim = SimState::new_with_mod_roots(lo, schema, index, &[]);
    let mut sc = ScriptState::over_plugins(files);
    let speaker = FormId(0x133d4);
    let chair = FormId(0x5c401);
    let quest = FormId(0x133bf);
    let pc = FormId::PLAYER_REF;
    let cell = sim.refs.get(chair).unwrap().cell.unwrap();
    let world = sim.refs.world_of(cell).unwrap().0;
    let feet = [-54730., -9197., 3166.];
    let other = [-54559., -9205., 3166.];
    let play = PlayData {
        lo,
        schema,
        index,
        world,
        eye: feet,
        ..play_data(index)
    };
    let mut phys = PhysState::default();
    phys.set_world(&play, world);
    let ctx = crate::phys::LoadCtx {
        d: &play,
        sim: &sim,
        data: Some(&assets),
    };
    phys.load(&ctx, crate::phys::cells::PhysCell::Exterior(-14, -3));
    // Live final XY and a controlled actor envelope matching the recorded
    // first-hit distance, not a claim to reproduce the animated skeleton.
    phys.world.set_actor_volume(
        speaker.0,
        fnv_phys::HitVolume {
            feet: other,
            height: 152.,
            radius: 41.,
            dead: false,
        },
    );
    phys.world.update_queries();
    with_world(sc.rt.as_mut().unwrap(), &mut sim, |rt| {
        let g = &mut rt.game;
        g.start_quest(quest);
        g.set_stage(quest, 20);
        g.close_menu();
        g.set_actor_place(pc, Some(cell), feet, 0.).unwrap();
        g.set_actor_place(speaker, Some(cell), other, 0.).unwrap();
        assert!(g.present(chair) && g.present(speaker));
    });
    let snapshot = with_world(sc.rt.as_mut().unwrap(), &mut sim, |rt| rt.game.snapshot());
    let mut app = scene(&[]);
    app.insert_resource(PlayWorld(play))
        .insert_resource(sim)
        .insert_resource(sc)
        .insert_resource(phys);
    let mut player = app.world_mut().resource_mut::<Player>();
    player.feet = feet;
    player.eye_height = 112.;
    // Test the real picker at the former cut-off, then advance the same
    // marker state machine as drive_player with a controlled clip length.
    let start = [-54762.4, -9109.79, 3163.4895];
    player.feet = start;
    let reference = app.world().resource::<SimState>().refs.get(chair).unwrap();
    let record = fnv_actor::furniture::furniture(lo, schema, &mut default()).into_iter()
        .find(|r| r.id == reference.base).unwrap();
    let bytes = assets.read(record.model.as_deref().unwrap()).unwrap();
    let file = fnv_nif::file::NifFile::parse(&bytes, Some(&assets.schema)).unwrap();
    let dec = fnv_nif::scene::Decoded::new(&file, &bytes, &assets.schema);
    use fnv_actor::furniture as furn;
    let points = furn::entry_points(&furn::markers(&file, &dec), reference.pos, reference.rot[2], 1.);
    let entry = crate::furniture::free_entry(&record, &points, start, &[], pc.0).unwrap();
    assert!(turn(&mut app, chair.0), "no chair pick from the frontier");
    press_e(&mut app);
    let uses = drain::<crate::furniture::UseFurniture>(&mut app);
    assert_eq!(uses.len(), 1);
    assert_eq!(uses[0].reference, chair.0);
    let mut usage = furn::Use::begin(chair, record.id, entry, 1.);
    let mut wait = aim::SeatEntryWait::default();
    for frame in 0..=10 {
        set_use(&mut app.world_mut().resource_mut::<ScriptState>(), pc.0, Some((chair.0,entry.marker_id,usage.state())));
        assert_eq!(hold(&app,&mut wait,frame as f64 * 0.1),Ok(frame < 10));
        if frame < 10 { usage.advance(0.1); }
    }
    assert_eq!(usage.state(), state::ON);
    app.world_mut().resource_mut::<Player>().feet = feet;
    assert!(wants_turn(&app, &steps(speaker.0)[1], speaker.0));
    assert!(turn(&mut app, speaker.0));
    pilot_click(&mut app, speaker);
    let mut sc = app.world_mut().remove_resource::<ScriptState>().unwrap();
    sc.rt.as_mut().unwrap().restore_save(&mut app.world_mut().resource_mut::<SimState>(), snapshot.clone()).unwrap();
    app.insert_resource(sc);
    // A standing click, a seated human click and both normal pilot
    // actions. Restore the pre-greeting state for independent opens.
    for attempt in 0..4 {
        let seated = attempt != 0;
        if seated {
            let mut sc = app.world_mut().remove_resource::<ScriptState>().unwrap();
            let mut sim = app.world_mut().remove_resource::<SimState>().unwrap();
            sc.rt
                .as_mut()
                .unwrap()
                .restore_save(&mut sim, snapshot.clone())
                .unwrap();
            app.insert_resource(sc).insert_resource(sim);
        }
        if seated {
            sit(&mut app, chair.0, feet);
        }
        let actions = steps(speaker.0);
        assert_eq!(wants_turn(&app, &actions[attempt % 2], speaker.0), seated);
        assert!(turn(&mut app, speaker.0));
        let hit = app.world().resource::<Target>().0.as_ref().unwrap();
        assert!(hit.distance > 100. && hit.distance <= REACH && matches!(hit.action, Action::Talk));
        if attempt < 2 {
            press_e(&mut app);
        } else {
            pilot_click(&mut app, speaker);
        }
        assert!(!app.world().resource::<PlayerSeat>().leave);
        let mut sc = app.world_mut().resource_mut::<ScriptState>();
        let g = &mut sc.rt.as_mut().unwrap().game;
        assert_eq!(sitting(g), if seated { 3. } else { 0. });
        if seated {
            let dialogue = g.dialogue.as_ref().expect("interactive greeting");
            assert_eq!(dialogue.actor, speaker);
            assert_eq!(dialogue.line.as_ref().unwrap().info, FormId(0x19d69));
            for _ in 0..20 {
                if g.dialogue.as_ref().is_none_or(|c| c.line.is_none()) {
                    break;
                }
                g.skip_response();
            }
            assert!(g.player.topics.contains(&FormId(0x133b9)));
        } else {
            assert!(g.dialogue.is_none());
            assert!(g.speech.iter().any(|s| s.info == FormId(0x5dd11)));
        }
    }
}

// Minimal independently authored room. The override changes only the
// target-side sitting comparison on the greeting.
fn room(id: u32, label: &str, patch: bool) -> fnv_esm::Plugin {
    let field = super::super::gate_tests::field;
    let rec = super::super::gate_tests::record;
    let group = super::super::gate_tests::group;
    let mut header = field(b"HEDR", &[0; 12]);
    if patch {
        header.extend(field(b"MAST", b"Room.esm\0"));
        header.extend(field(b"DATA", &[0; 8]));
    }
    let mut bytes = rec(b"TES4", 0, &header);
    let title = field(b"FULL", format!("{label}\0").as_bytes());
    if !patch {
        let actor = |n| rec(b"NPC_", n, &title);
        bytes.extend(group(b"NPC_", 0, &[actor(7), actor(id + 1)].concat()));
        bytes.extend(group(
            b"FURN",
            0,
            &rec(
                b"FURN",
                id + 2,
                &[title.clone(), field(b"MNAM", &0x40000002u32.to_le_bytes())].concat(),
            ),
        ));
        bytes.extend(group(b"ACTI", 0, &rec(b"ACTI", id + 3, &title)));
        let place = |tag: &[u8; 4], n, base: u32| {
            rec(
                tag,
                n,
                &[
                    field(b"NAME", &base.to_le_bytes()),
                    field(b"DATA", &[0; 24]),
                ]
                .concat(),
            )
        };
        let refs = [
            place(b"ACHR", FormId::PLAYER_REF.0, 7),
            place(b"ACHR", id + 4, id + 1),
            place(b"REFR", id + 5, id + 2),
            place(b"REFR", id + 6, id + 3),
        ]
        .concat();
        let cell = id.to_le_bytes();
        bytes.extend(group(
            b"CELL",
            0,
            &[
                rec(b"CELL", id, &field(b"DATA", &[1])),
                group(&cell, 6, &group(&cell, 8, &refs)),
            ]
            .concat(),
        ));
        bytes.extend(group(
            b"QUST",
            0,
            &rec(b"QUST", id + 7, &field(b"DATA", &[1, 70])),
        ));
    }
    if patch {
        bytes.extend(group(b"FURN", 0, &rec(
            b"FURN", id + 2,
            &[title.clone(), field(b"MNAM", &0x40000001u32.to_le_bytes())].concat(),
        )));
    }
    let mut dial = rec(
        b"DIAL",
        id + 8,
        &[
            field(b"EDID", b"GREETING\0"),
            field(b"QSTI", &(id + 7).to_le_bytes()),
            field(b"DATA", &[0]),
        ]
        .concat(),
    );
    let mut ctda = [0; 20];
    ctda[0] = 2;
    ctda[4..8].copy_from_slice(&(if patch { 0f32 } else { 3. }).to_le_bytes());
    ctda[8..10].copy_from_slice(&fnv_actor::furniture::func::GET_SITTING.to_le_bytes());
    let mut trdt = [0; 16];
    trdt[12] = 1;
    let info = rec(
        b"INFO",
        id + 9,
        &[
            field(b"DATA", &[0, 0, 0]),
            field(b"QSTI", &(id + 7).to_le_bytes()),
            field(b"TRDT", &trdt),
            field(b"NAM1", b"Quiet evening.\0"),
            field(b"CTDA", &ctda),
        ]
        .concat(),
    );
    dial.extend(group(&(id + 8).to_le_bytes(), 7, &info));
    bytes.extend(group(b"DIAL", 0, &dial));
    fnv_esm::Plugin::parse(&bytes, if patch { "Change.esp" } else { "Room.esm" }.into()).unwrap()
}

fn wants_turn(app: &App, step: &Step, id: u32) -> bool {
    let sim = app.world().resource::<SimState>();
    let script = app.world().resource::<ScriptState>();
    let mut input = crate::player::MoveIntent {
        forward: 1.,
        right: -1.,
        jump: true,
        ..default()
    };
    let turn = aim::seated_turn(sim, script, step, FormId(id), &mut input);
    if turn {
        assert_eq!((input.forward, input.right, input.jump), (0., 0., false));
    }
    turn
}

fn steps(id: u32) -> [Step; 2] {
    [
        Step::PlayerActivate {
            target: id.to_string(),
            actor: None,
            label: None,
        },
        Step::Talk {
            actor: id.to_string(),
            topic: None,
            label: None,
        },
    ]
}

#[test]
fn t149a_translated_rotated_and_overridden() {
    nvf_assets::data::set_oblivion_game(true);
    for (base, label, patch) in [
        (3100, "Musician", false),
        (8200, "Musicien", false),
        (8200, "Musicien", true),
    ] {
        let mut plugins = vec![room(base, label, false)];
        if patch {
            plugins.push(room(base, label, true));
        }
        let files = Box::leak(plugins.into_boxed_slice());
        let lo = Box::leak(Box::new(fnv_esm::LoadOrder::new(files).unwrap()));
        let schema = Box::leak(Box::new(
            fnv_esm::Schema::load_dir(
                std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/oblivion"),
            )
            .unwrap(),
        ));
        let index = Box::leak(Box::new(WorldIndex::build(lo, schema)));
        let seat_record = fnv_actor::furniture::furniture(lo, schema, &mut default())
            .into_iter().find(|r| r.id == FormId(base + 2)).unwrap();
        assert_eq!(seat_record.marker_enabled(0), patch);
        assert_eq!(seat_record.marker_enabled(1), !patch);
        check_restored_marker(&seat_record, base, patch);
        let mut sim = SimState::new_with_mod_roots(lo, schema, index, &[]);
        let mut sc = ScriptState::over_plugins(files);
        let mut app = scene(&[]);
        let speaker = base + 4;
        let chair = base + 5;
        let panel = base + 6;
        let pc = FormId::PLAYER_REF;
        let feet = [base as f32, 520., 0.];
        let at = |d: f32| {
            if base == 3100 {
                [feet[0] + d, feet[1], 0.]
            } else {
                [feet[0], feet[1] - d, 0.]
            }
        };
        let volume = |d| fnv_phys::HitVolume {
            feet: at(d),
            radius: 22.,
            height: 160.,
            dead: false,
        };
        with_world(sc.rt.as_mut().unwrap(), &mut sim, |rt| {
            rt.game.start_quest(FormId(base + 7));
            rt.game
                .set_actor_place(pc, Some(FormId(base)), feet, 0.)
                .unwrap();
            rt.game
                .set_actor_place(FormId(speaker), Some(FormId(base)), at(150.), 0.)
                .unwrap();
            rt.game.world.get(FormId(chair)).unwrap().pos = feet;
        });
        let mut ph = PhysState::default();
        ph.world = crate::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(default()));
        ph.reset(crate::phys::cells::Space::Interior(base));
        ph.world.set_actor_volume(speaker, volume(150.));
        let panel_at = [feet[0] - 118., feet[1] + 40., 100.];
        ph.world.add_static_box(panel, panel_at, [12.; 3]);
        ph.world
            .add_static_box(chair, [feet[0], feet[1], 40.], [16.; 3]);
        ph.world.update_queries();
        app.insert_resource(sc)
            .insert_resource(sim)
            .insert_resource(ph)
            .insert_resource(PlayWorld(PlayData {
                lo,
                schema,
                index,
                interior: Some(base),
                ..play_data(index)
            }));
        app.world_mut().resource_mut::<Player>().feet = feet;
        let actions = steps(speaker);
        assert!(!wants_turn(&app, &actions[0], speaker));
        set_use(&mut app.world_mut().resource_mut::<ScriptState>(), FormId::PLAYER_REF.0,
            Some((chair, 12, state::GETTING_ON)));
        let mut wait = aim::SeatEntryWait::default();
        assert_eq!(hold(&app, &mut wait, 1.), Ok(true));
        assert!(!wants_turn(&app, &actions[1], speaker));
        let mut stale = aim::SeatEntryWait::default();
        assert_eq!(hold(&app, &mut stale, 1.), Ok(true));
        assert!(hold(&app, &mut stale, 12.).is_err());
        set_use(&mut app.world_mut().resource_mut::<ScriptState>(), FormId::PLAYER_REF.0, None);
        assert!(hold(&app, &mut wait, 2.).is_err());
        for marker in [1, 22] {
            set_use(&mut app.world_mut().resource_mut::<ScriptState>(), FormId::PLAYER_REF.0,
                Some((chair, marker, state::GETTING_ON)));
            assert_eq!(hold(&app, &mut aim::SeatEntryWait::default(), 1.), Ok(false));
        }
        sit(&mut app, chair, feet);
        for step in &actions {
            assert!(wants_turn(&app, step, speaker));
        }
        assert!(wants_turn(&app, &steps(panel)[0], panel));
        assert!(turn(&mut app, panel));
        press_e(&mut app);
        assert!(!app.world().resource::<PlayerSeat>().leave);
        assert!(turn(&mut app, speaker));
        press_e(&mut app);
        let g = &app
            .world()
            .resource::<ScriptState>()
            .rt
            .as_ref()
            .unwrap()
            .game;
        assert_eq!(
            g.dialogue
                .as_ref()
                .and_then(|c| c.line.as_ref())
                .map(|l| l.info),
            (!patch).then_some(FormId(base + 9))
        );
        assert!(!app.world().resource::<PlayerSeat>().leave);
        let mut sc = app.world_mut().remove_resource::<ScriptState>().unwrap();
        let mut sim = app.world_mut().remove_resource::<SimState>().unwrap();
        let rt = sc.rt.as_mut().unwrap();
        let snap = with_world(rt, &mut sim, |rt| {
            rt.game.end_dialogue();
            rt.game.snapshot()
        });
        use fnv_game::snapshot_serde::{snapshot_from_slice, snapshot_to_vec};
        rt.restore_save(
            &mut sim,
            snapshot_from_slice(&snapshot_to_vec(&snap).unwrap()).unwrap(),
        )
        .unwrap();
        assert_eq!(sitting(&mut rt.game), 0.);
        assert_eq!(rt.restored_seat.take().map(|(u, _)| u.reference.0), Some(chair));
        app.insert_resource(sc).insert_resource(sim);
        assert!(!wants_turn(&app, &actions[1], speaker));
        app.insert_resource(PlayerSeat::default());
        assert!(turn(&mut app, chair));
        press_e(&mut app);
        let use_events = drain::<crate::furniture::UseFurniture>(&mut app);
        assert_eq!(use_events.len(), 1);
        assert_eq!(use_events[0].reference, chair);
        sit(&mut app, use_events[0].reference, feet);
        assert!(wants_turn(&app, &actions[1], speaker));
        if !patch {
            assert!(turn(&mut app, speaker));
            pilot_click(&mut app, FormId(speaker));
            let g = &app
                .world()
                .resource::<ScriptState>()
                .rt
                .as_ref()
                .unwrap()
                .game;
            assert_eq!(g.dialogue.as_ref().map(|c| c.actor), Some(FormId(speaker)));
        }
        for (id, phase) in [(1, 3), (22, 3), (12, 2), (12, 4)] {
            set_use(
                &mut app.world_mut().resource_mut::<ScriptState>(),
                pc.0,
                Some((chair, id, phase)),
            );
            assert!(!wants_turn(&app, &actions[1], speaker));
        }
        sit(&mut app, chair, feet);
        app.world_mut()
            .resource_mut::<SimState>()
            .world
            .set_enabled(FormId(chair), false)
            .unwrap();
        assert!(!wants_turn(&app, &actions[1], speaker));
        sit(&mut app, base + 111, feet);
        assert!(!wants_turn(&app, &actions[1], speaker));
        app.world_mut()
            .resource_mut::<SimState>()
            .world
            .set_enabled(FormId(chair), true)
            .unwrap();
        sit(&mut app, chair, feet);
        let mut ph = app.world_mut().resource_mut::<PhysState>();
        ph.world.set_actor_volume(speaker, volume(191.));
        ph.world.update_queries();
        assert!(!turn(&mut app, speaker));
        let mut ph = app.world_mut().resource_mut::<PhysState>();
        ph.world.set_actor_volume(speaker, volume(150.));
        let mut wall = at(70.);
        wall[2] = 95.;
        ph.world.add_static_box(base + 91, wall, [24., 24., 95.]);
        ph.world.update_queries();
        assert!(!turn(&mut app, speaker));
    }
}

#[test]
fn t149a_fallout_does_not_change_approach() {
    let mut app = scene(&[(NPC_REF, 127.)]);
    app.insert_resource(ScriptState::over_plugins(&[]));
    sit(&mut app, CHAIR_REF, [0.; 3]);
    for action in steps(NPC_REF) {
        assert!(!wants_turn(&app, &action, NPC_REF));
    }
}


#[test]
fn t151d_bench_live_reservation_and_winning_mask() {
    use crate::furniture::free_entry;
    use fnv_actor::furniture::{entry_points, Furniture, Marker};
    for (id, label, angle) in [(3128, "Bench", 0.), (6712, "Banc", 1.57)] {
        let mut record = Furniture {
            id: FormId(id), edid: None, name: Some(label.to_owned()),
            model: None, marker_flags: Some(0x40000003), has_script: false,
        };
        let marker = |x| Marker { offset: [x,0.,0.], orientation: 0, ref_1: 14, ref_2: 14 };
        let points = entry_points(&[marker(-40.),marker(40.)],[100.,200.,10.],angle,1.);
        let from = points[0].pos;
        let me = id + 1;
        let other = id + 2;
        assert_eq!(free_entry(&record,&points,from,&[],me).unwrap().index,0);
        assert_eq!(free_entry(&record,&points,from,&[(0,other)],me).unwrap().index,1);
        assert!(free_entry(&record,&points[..1],from,&[(0,other)],me).is_none());
        record.marker_flags = Some(0x40000001);
        assert!(free_entry(&record,&points,from,&[(0,other)],me).is_none());
        assert!(free_entry(&record,&points,from,&[(0,me)],me).is_some());
        record.marker_flags = Some(0x40000000);
        assert!(free_entry(&record,&points,from,&[],me).is_none());
    }
}

#[test]
fn t152b1_installed_collision_pick_then_empty() {
    let Some(root) = std::env::var_os("NVF_OBLIVION_DATA") else {
        return;
    };
    let mut dir = std::path::PathBuf::from(root);
    if !dir.join("Oblivion.esm").is_file() {
        dir.push("Data");
    }
    nvf_assets::data::set_oblivion_game(true);
    let files = Box::leak(Box::new([
        fnv_esm::Plugin::open(&dir.join("Oblivion.esm")).unwrap()
    ]));
    let lo = Box::leak(Box::new(fnv_esm::LoadOrder::new(files).unwrap()));
    let schema = Box::leak(Box::new(
        fnv_esm::Schema::load_dir(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../schemas/oblivion"
        ))
        .unwrap(),
    ));
    let index = Box::leak(Box::new(WorldIndex::build(lo, schema)));
    let mut sim = SimState::new_with_mod_roots(lo, schema, index, &[]);
    let mut sc = ScriptState::over_plugins(files);
    let id = FormId(0x23510);
    let cell = FormId(0x235de);
    assert_eq!(sim.base_of(id.0), Some(FormId(0x234c0)));
    // Controlled capsule and camera. The archive records distance and
    // collision owner but does not contain the animated body transforms.
    let feet = [-226., 242., -112.];
    let at = |x: f32| [feet[0] + x, feet[1], feet[2]];
    let volume = |x| fnv_phys::HitVolume {
        feet: at(x),
        radius: 22.,
        height: 160.,
        dead: false,
    };
    with_world(sc.rt.as_mut().unwrap(), &mut sim, |rt| {
        rt.game
            .set_actor_place(FormId::PLAYER_REF, Some(cell), feet, 0.)
            .unwrap();
        rt.game
            .set_actor_place(id, Some(cell), at(168.), 0.)
            .unwrap();
    });
    let mut ph = PhysState::default();
    ph.world = crate::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(default()));
    ph.reset(crate::phys::cells::Space::Interior(cell.0));
    ph.world.set_actor_volume(id.0, volume(168.));
    ph.world.update_queries();
    let mut app = scene(&[]);
    app.insert_resource(PlayWorld(PlayData {
        lo,
        schema,
        index,
        interior: Some(cell.0),
        ..play_data(index)
    }))
    .insert_resource(sim)
    .insert_resource(sc)
    .insert_resource(ph)
    .init_resource::<aim::PickView>()
    .init_resource::<bevy::diagnostic::FrameCount>();
    app.world_mut().resource_mut::<Player>().feet = feet;
    app.update();
    let hit = app.world().resource::<Target>().0.clone().unwrap();
    assert_eq!(hit.form_id, id.0);
    assert!((hit.distance - 146.).abs() < 0.1);
    let view = *app.world().resource::<aim::PickView>();
    let player = app.world().resource::<Player>();
    let (eye, look) = (player.eye(), player.look_dir());
    {
        let mut ph = app.world_mut().resource_mut::<PhysState>();
        aim::PickView::check(Some(view), &mut ph, Some(&hit), id.0, eye, look, None).unwrap();
        assert!(matches!(
            aim::PickView::check(Some(view), &mut ph, None, id.0, eye, look, None),
            Err(aim::AimMiss::None)
        ));
        ph.world.set_actor_volume(id.0, volume(302.));
        ph.world.update_queries();
        assert!(matches!(
            view.confirm(&mut ph, &hit, eye, look, None),
            Err(aim::AimMiss::StaleView)
        ));
    }
    app.update();
    assert!(app.world().resource::<Target>().0.is_none());
    let mut ph = app.world_mut().resource_mut::<PhysState>();
    ph.world.set_actor_volume(id.0, volume(120.));
    ph.world.update_queries();
    app.update();
    assert_eq!(target(&app).unwrap().0, id.0);
    let new_hit = app.world().resource::<Target>().0.clone().unwrap();
    let fresh = *app.world().resource::<aim::PickView>();
    let mut ph = app.world_mut().resource_mut::<PhysState>();
    aim::PickView::check(Some(fresh), &mut ph, Some(&new_hit), id.0, eye, look, None).unwrap();
    assert!(ph.world.remove_actor_volume(id.0));
    assert!(matches!(
        aim::PickView::check(Some(fresh), &mut ph, Some(&new_hit), id.0, eye, look, None),
        Err(aim::AimMiss::StaleView)
    ));
}

#[test]
fn t152b1_eye_distance_and_current_owner() {
    use aim::{AimMiss, PickView};
    for (id, side, dir) in [(101, 40., [1., 0., 0.]), (202, -40., [0., 1., 0.])] {
        let mut ph = PhysState::default();
        ph.world = crate::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(default()));
        let eye = [22., -61., 100.];
        let offset = Vec3::new(-dir[1], dir[0], 0.) * side;
        let origin = (Vec3::from(eye) + offset).to_array();
        let shoulder = crate::control::Crosshair {
            camera: origin,
            dir,
            pivot: eye,
            shoulder: [side, 0.],
        };
        let mut hit = Targeted {
            form_id: id,
            name: "Voyageur".into(),
            action: Action::Talk,
            distance: 146.,
            source: Source::Collision,
            crime: false,
            empty: false,
            through: None,
        };
        let view = PickView::capture(42, Some(&hit), origin, dir, Some(&ph));
        assert!(view.previous(44).is_none());
        assert!(
            matches!(PickView::check(Some(view),&mut ph,Some(&hit),id+1,eye,dir,Some(&shoulder)),Err(AimMiss::DifferentRef{id:other,..}) if other==id)
        );
        assert!(matches!(
            view.previous(43)
                .unwrap()
                .confirm(&mut ph, &hit, eye, dir, Some(&shoulder)),
            Err(AimMiss::MatchingOutOfEyeReach(_))
        ));
        assert!(matches!(
            view.confirm(&mut ph, &hit, eye, dir, None),
            Err(AimMiss::StaleView)
        ));
        hit.distance = 150.;
        let view = PickView::capture(2, Some(&hit), eye, dir, Some(&ph));
        view.confirm(&mut ph, &hit, eye, dir, None).unwrap();
        hit.distance = 150.01;
        assert!(!aim::reachable_pick(&mut ph, &hit, eye, dir, None));
        hit.distance = 150.;
        let at = (Vec3::from(eye) + Vec3::from(dir) * 72.).to_array();
        assert!(ph.world.add_static_box(id + 1, at, [10.; 3]));
        ph.world.update_queries();
        assert!(matches!(
            view.confirm(&mut ph, &hit, eye, dir, None),
            Err(AimMiss::MatchingBlocked)
        ));
        assert!(ph.world.remove_ref(id + 1));
        ph.world.set_actor_volume(
            id + 2,
            fnv_phys::HitVolume {
                feet: [at[0], at[1], 0.],
                radius: 24.,
                height: 160.,
                dead: false,
            },
        );
        ph.world.update_queries();
        assert!(matches!(
            view.confirm(&mut ph, &hit, eye, dir, None),
            Err(AimMiss::MatchingBlocked)
        ));
    }
}

#[test]
fn t152c_installed_reload() {
    let Some(root) = std::env::var_os("NVF_OBLIVION_DATA") else {
        return;
    };
    let mut dir = std::path::PathBuf::from(root);
    if !dir.join("Oblivion.esm").exists() {
        dir.push("Data");
    }
    nvf_assets::data::set_oblivion_game(true);
    let schemas = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    let names = ["Oblivion.esm", "DLCShiveringIsles.esp"];
    let files = Box::leak(Box::new(
        names.map(|n| fnv_esm::Plugin::open(&dir.join(n)).unwrap()),
    ));
    let lo = Box::leak(Box::new(fnv_esm::LoadOrder::new(files).unwrap()));
    let schema = Box::leak(Box::new(
        fnv_esm::Schema::load_dir(schemas.join("oblivion")).unwrap(),
    ));
    let index = Box::leak(Box::new(WorldIndex::build(lo, schema)));
    let assets =
        nvf_assets::GameData::open_for_plugins(&dir, &names, &schemas.join("nif")).unwrap();
    let mut sim = SimState::new_with_mod_roots(lo, schema, index, &[]);
    let mut sc = ScriptState::over_plugins(files);
    let chair = FormId(0x5c401);

    let cell = sim.refs.get(chair).unwrap().cell.unwrap();
    let world = sim.refs.world_of(cell).unwrap().0;
    let feet = [-54730., -9197., 3166.];

    let play = PlayData {
        lo,
        schema,
        index,
        world,
        eye: feet,
        ..play_data(index)
    };
    let mut phys = PhysState::default();
    phys.set_world(&play, world);
    let ctx = crate::phys::LoadCtx {
        d: &play,
        sim: &sim,
        data: Some(&assets),
    };
    phys.load(&ctx, crate::phys::cells::PhysCell::Exterior(-14, -3));

    let root = [-54729.73, -9197.059, 3165.7178];
    let pc = FormId::PLAYER_REF;
    let room = 0x5c3b2;
    let before = phys.world.ref_collision_box(room).unwrap();
    phys.pose_animated(None, |id| (id == room).then_some("Forward"));
    phys.world.update_queries();
    let after = phys.world.ref_collision_box(room).unwrap();
    eprintln!("room {before:?} -> {after:?}");
    assert!(before.1[2] > root[2] && after.1[2] < root[2]);
    phys.world.update_queries();
    set_use(&mut sc, pc.0, Some((chair.0, 12, state::ON)));
    let rt = sc.rt.as_mut().unwrap();
    let snap = with_world(rt, &mut sim, |rt| {
        rt.game.set_actor_place(pc, Some(cell), root, 0.).unwrap();
        rt.game.snapshot()
    });
    use fnv_game::snapshot_serde::{snapshot_from_slice, snapshot_to_vec};
    let saved = snapshot_from_slice(&snapshot_to_vec(&snap).unwrap()).unwrap();
    assert_eq!(saved.extra[&pc].furniture.unwrap().reference, chair);
    rt.restore_save(&mut sim, saved).unwrap();
    assert_eq!(sitting(&mut rt.game), 0.);
    let reference = sim.refs.get(chair).unwrap();
    use fnv_actor::furniture as furn;
    let record = furn::furniture(lo, schema, &mut default()).into_iter()
        .find(|r| r.id == reference.base).unwrap();
    let bytes = assets.read(record.model.as_deref().unwrap()).unwrap();
    let file = fnv_nif::file::NifFile::parse(&bytes, Some(&assets.schema)).unwrap();
    let dec = fnv_nif::scene::Decoded::new(&file, &bytes, &assets.schema);
    let points = furn::entry_points(&furn::markers(&file, &dec), reference.pos, reference.rot[2], 1.);
    let (hint, saved_root) = rt.restored_seat.take().unwrap();
    assert_eq!(saved_root, root);
    assert_eq!(hint.reference, chair);
    // A delayed script restore can find the controller already placed
    // on the seat. A normal standing save must keep that placement.
    let cushion = phys.place_player(root, 112., 100_000.).unwrap();
    assert!(matches!(cushion.owner, fnv_phys::Owner::Ref { form_id, .. } if form_id == chair.0));
    assert!(cushion.point[2] > root[2] + 30.);
    let at = crate::player::safe::chair_exit(&mut phys, root, hint, &record, &points, |_| true).unwrap();
    let hit = phys.place_player(at, 4., 8.).unwrap();
    assert!(rt.restored_seat.is_none());
    let standing = with_world(rt, &mut sim, |rt| rt.game.snapshot());
    rt.restore_save(&mut sim, standing).unwrap();
    assert!(rt.restored_seat.is_none());
    eprintln!("placement {:?} {:?}", hit.owner, phys.player.as_ref().unwrap().feet);
    assert!(hit.point[2] < root[2] + 5., "standing on seat");
}

#[test]
fn t152c_seated_move_before_planning() {
    let mut seat = PlayerSeat { hold: Some([50., 60., 1.]), seated: true, on: Some(42), ..default() };
    let mut gate = crate::furniture::Departure::default();
    let mut u = fnv_game::game::FurnitureUse { reference: FormId(42), marker_id: 12, state: state::ON };
    assert_eq!(gate.pending(&mut seat, Some(u), 0., true, |_| panic!()), Ok(true));
    assert!(!seat.leave);
    assert_eq!(gate.pending(&mut seat, Some(u), 1., false, |_| panic!()), Ok(true));
    assert!(seat.leave, "still held at route admission");
    seat.leave = false;
    assert_eq!(gate.pending(&mut seat, Some(u), 2., false, |_| panic!()), Ok(true));
    assert!(!seat.leave);
    u.state = state::GETTING_OFF;
    seat.getting_off = true;
    assert_eq!(gate.pending(&mut seat, Some(u), 3., false, |_| panic!()), Ok(true));
    seat = default();
    assert_eq!(gate.pending(&mut seat, None, 4., false, |_| false), Ok(true));
    assert_eq!(gate.pending(&mut seat, None, 5., false, |id| id == 42), Ok(false));
}

fn check_restored_marker(record: &fnv_actor::furniture::Furniture, base: u32, patch: bool) {
    use crate::player::safe::chair_exit;
    use fnv_actor::furniture::{Marker, entry_points};
    let id = base + 5;
    let mut phys = PhysState::default();
    phys.space = crate::phys::cells::Space::Interior(base);
    phys.cells.insert(crate::phys::cells::PhysCell::Interior(base), default());
    let mut u = fnv_game::game::FurnitureUse { reference: FormId(id), marker_id: 12, state: state::ON };
    let start = [base as f32, 520., 1.];
    let marker = |x, n| Marker { offset: [x, 0., 0.], orientation: 0, ref_1: n, ref_2: n };
    let angle = if base == 3100 { 0. } else { std::f32::consts::FRAC_PI_2 };
    let points = entry_points(&[marker(-65.,11),marker(65.,12)], start, angle, 1.);
    assert!(chair_exit(&mut phys,start,u,record,&points,|_| true).is_none());
    phys.world.add_static_box(base+20,[start[0],520.,-5.],[200.,200.,5.]);
    phys.world.add_static_box(id,[start[0],520.,28.],[20.,20.,4.]);
    assert!(chair_exit(&mut phys,start,u,record,&[],|_| true).is_none());
    let mut override_record = record.clone();
    override_record.marker_flags = Some(0x8000_0003);
    assert!(chair_exit(&mut phys,start,u,&override_record,&points,|_| true).is_none());
    assert!(chair_exit(&mut phys,start,u,record,&points,|_| false).is_none());
    assert_eq!(chair_exit(&mut phys,start,u,record,&points,|_| true).is_some(), !patch);
    if patch { u.marker_id = 11; }
    let at = chair_exit(&mut phys,start,u,record,&points,|_| true).unwrap();
    let expected = points[usize::from(!patch)].pos;
    assert_eq!(at[..2],expected[..2]);
    // A second author can use a shared seat marker without a chair model.
    let bench = [marker(-65.,14), marker(65.,14)];
    let entries = entry_points(&bench, start, angle, 1.);
    let bench_use = fnv_game::game::FurnitureUse { marker_id: 14, ..u };
    assert_eq!(chair_exit(&mut phys,start,bench_use,record,&entries,|_| true),Some(at));
    phys.world.add_static_box(base+21,[(start[0]+at[0])*0.5,(520.+at[1])*0.5,80.],[4.,4.,80.]);
    assert!(chair_exit(&mut phys,start,u,record,&points,|_| true).is_none());
}

#[test]
fn t152c_departure_refuses_stalled_or_changed_seats() {
    let mut gate = crate::furniture::Departure::default();
    let mut seat = PlayerSeat { on: Some(77), hold: Some([7.;3]), seated: true, game: true, ..default() };
    let mut u = fnv_game::game::FurnitureUse { reference: FormId(77), marker_id: 12, state: state::ON };
    for marker in [1,22] {
        assert_eq!(gate.pending(&mut seat, Some(fnv_game::game::FurnitureUse { marker_id: marker, ..u }), 0., false, |_| false), Ok(false));
    }
    assert_eq!(gate.pending(&mut seat, Some(u), 0., false, |_| false), Ok(true));
    assert!(!seat.leave);
    assert!(gate.pending(&mut seat, Some(u), 12., false, |_| false).is_err());
    u.reference = FormId(78);
    assert!(gate.pending(&mut seat, Some(u), 1., false, |_| false).is_err());
}
