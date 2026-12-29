use fnv_esm::Plugin;
use fnv_game::lockpick::Refusal;
use fnv_sim::settings::Setting;
use nvf_play::script::ScriptState;
fn sub(sig: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(6 + data.len());
    out.extend_from_slice(sig);
    out.extend_from_slice(&(data.len() as u16).to_le_bytes());
    out.extend_from_slice(data);
    out
}

fn rec(sig: &[u8; 4], id: u32, body: &[u8], tes4: bool) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(sig);
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&id.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    if !tes4 {
        out.extend_from_slice(&0u32.to_le_bytes());
    }
    out.extend_from_slice(body);
    out
}

fn grup_top(label: &[u8; 4], body: &[u8], tes4: bool) -> Vec<u8> {
    let hdr_len = if tes4 { 20 } else { 24 };
    let mut out = Vec::new();
    out.extend_from_slice(b"GRUP");
    out.extend_from_slice(&((hdr_len + body.len()) as u32).to_le_bytes());
    out.extend_from_slice(label);
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    if !tes4 {
        out.extend_from_slice(&0u32.to_le_bytes());
    }
    out.extend_from_slice(body);
    out
}

fn header(tes4: bool, masters: &[&str]) -> Vec<u8> {
    let mut body = Vec::new();
    let mut hedr = Vec::new();
    hedr.extend_from_slice(&(if tes4 { 1.0f32 } else { 1.34f32 }).to_le_bytes());
    hedr.extend_from_slice(&1u32.to_le_bytes());
    hedr.extend_from_slice(&0x0000_0800u32.to_le_bytes());
    body.extend_from_slice(&sub(b"HEDR", &hedr));
    for m in masters {
        let mut s = m.as_bytes().to_vec();
        s.push(0);
        body.extend_from_slice(&sub(b"MAST", &s));
        body.extend_from_slice(&sub(b"DATA", &0u64.to_le_bytes()));
    }
    let flags = u32::from(masters.is_empty());
    let mut out = Vec::new();
    out.extend_from_slice(b"TES4");
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    if !tes4 {
        out.extend_from_slice(&15u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
    }
    out.extend_from_slice(&body);
    out
}

fn settings(name: &str, masters: &[&str], text: Option<&str>) -> Plugin {
    let mut bytes = header(true, masters);
    if let Some(text) = text {
        let body = [
            sub(b"EDID", b"sNoLockPick\0"),
            sub(b"DATA", format!("{text}\0").as_bytes()),
        ]
        .concat();
        bytes.extend(grup_top(b"GMST", &rec(b"GMST", 3101, &body, true), true));
    }
    Plugin::parse(&bytes, name.into()).unwrap()
}
fn lookup(game: &fnv_game::Game<'_>) -> Option<String> {
    let mut app = bevy::prelude::App::new();
    crate::oblivion_lockpick_input::install(&mut app);
    (app.world().resource::<nvf_play::lockpick::NoPicksText>().0)(game)
}
#[test]
fn lockpick_winning_setting_and_runtime_change() {
    let first = settings("First.esm", &[], Some("Missing tool"));
    let later = settings("Second.esp", &["First.esm"], Some("  Outil requis  "));
    let mut state = ScriptState::over_plugins(&[first, later]);
    let game = &mut state.rt.as_mut().unwrap().game;
    assert_eq!(lookup(game).as_deref(), Some("  Outil requis  "));
    game.world
        .change_setting("sNoLockPick", Setting::Str("Nouveau".into()))
        .unwrap();
    assert_eq!(lookup(game).as_deref(), Some("Nouveau"));
    game.world
        .change_setting("sNoLockPick", Setting::Str("   ".into()))
        .unwrap();
    assert_eq!(lookup(game), None);
}
#[test]
fn lockpick_missing_or_wrong_type_never_uses_fallout_text() {
    let state = ScriptState::over_plugins(&[settings("Absent.esm", &[], None)]);
    let game = &state.rt.as_ref().unwrap().game;
    assert_eq!(lookup(game), None);
    let mut forms = fnv_sim::FormStore::default();
    forms.settings.insert("snolockpick".into(), Setting::Int(7));
    let refs = fnv_sim::RefTable::default();
    let wrong = fnv_game::Game::new(
        game.data,
        fnv_sim::World::new(&forms, &refs, Default::default()),
        Default::default(),
    );
    assert_eq!(lookup(&wrong), None);
    let fallout = ScriptState::over_plugins(&[]);
    assert_eq!(
        lookup(&fallout.rt.as_ref().unwrap().game),
        Some(nvf_play::lockpick::refusal_line(Refusal::NoPins))
    );
}

#[test]
fn lockpick_request_reaches_live_messages_sound_and_stats() {
    use bevy::prelude::*;
    use nvf_play::{
        bindings::Bindings,
        corner_messages::CornerMessages,
        lockpick::{run_open_for_test, OpenLockpick},
        pause::{Paused, PlayClock},
        sim::SimState,
        ui_sounds::{UiEvent, UiMenu, UiSound},
        PlayState,
    };
    struct RestoreMode(bool);
    impl Drop for RestoreMode {
        fn drop(&mut self) {
            nvf_assets::data::set_oblivion_game(self.0);
        }
    }
    let _restore = RestoreMode(nvf_assets::data::oblivion_game());
    for (tes4, text) in [
        (true, Some("Outil absent")),
        (true, None),
        (true, Some("   ")),
        (false, None),
    ] {
        let mut bytes = header(tes4, &[]);
        bytes.extend(grup_top(
            b"DOOR",
            &rec(b"DOOR", 3200, &sub(b"EDID", b"Portal\0"), tes4),
            tes4,
        ));
        if tes4 && text.is_some() {
            bytes.extend(grup_top(
                b"GMST",
                &rec(
                    b"GMST",
                    3101,
                    &[sub(b"EDID", b"sNoLockPick\0"), sub(b"DATA", b"Earlier\0")].concat(),
                    true,
                ),
                true,
            ));
        }
        let mut plugins = vec![fnv_esm::Plugin::parse(&bytes, "Doors.esm".into()).unwrap()];
        if text.is_some() {
            plugins.push(settings("Override.esp", &["Doors.esm"], text));
        }
        let script = ScriptState::over_plugins(&plugins);
        let original = &script.rt.as_ref().unwrap().game.world;
        let mut sim = SimState {
            forms: original.forms,
            refs: original.placed,
            world: fnv_sim::World::new(original.forms, original.placed, Default::default()),
        };
        let door = sim
            .world
            .place(fnv_sim::FormId(3200), None, [0.; 3], [0.; 3], 1)
            .unwrap();
        // Level zero passes the skill gate in both games, isolating the missing tool.
        sim.world.lock(door, Some(0)).unwrap();
        let mut app = App::new();
        crate::oblivion_lockpick_input::install(&mut app);
        app.insert_resource(script)
            .insert_resource(sim)
            .insert_resource(State::new(PlayState::Playing))
            .init_resource::<NextState<PlayState>>()
            .init_resource::<Paused>()
            .init_resource::<PlayClock>()
            .init_resource::<Time>()
            .init_resource::<Bindings>()
            .init_resource::<CornerMessages>()
            .add_message::<OpenLockpick>()
            .add_message::<UiSound>();
        let world = app.world_mut();
        world.write_message(OpenLockpick { reference: door.0 });
        nvf_assets::data::set_oblivion_game(tes4);
        let refused = run_open_for_test(world);
        nvf_assets::data::set_oblivion_game(_restore.0);
        assert_eq!(refused, 1);
        let sounds = world.resource::<Messages<UiSound>>();
        let mut cursor = sounds.get_cursor();
        let mut events = cursor.read(sounds);
        assert!(matches!(
            events.next(),
            Some(UiSound {
                menu: UiMenu::Lockpick,
                event: UiEvent::Refused
            })
        ));
        assert!(events.next().is_none());
        let mut corner = world.resource_mut::<CornerMessages>();
        corner.step(0.);
        let expected = if tes4 {
            text.filter(|s| !s.trim().is_empty()).map(str::to_owned)
        } else {
            Some(nvf_play::lockpick::refusal_line(Refusal::NoPins))
        };
        assert_eq!(corner.showing().map(|n| n.text.as_str()), expected.as_deref());
        assert_eq!(corner.waiting(), 0);
    }
}

#[test]
fn t30_missing_lockpick_menu_has_two_second_grace() {
    use crate::pilot::{drive_menu, menu_input, MenuProgress};
    use bevy::prelude::*;
    let action = serde_json::from_str(r#"{"op":"pick_lock"}"#).unwrap();
    assert!(menu_input(&action));
    let mut world = World::new();
    world.init_resource::<Time<Real>>();
    let mut progress = MenuProgress::default();
    for millis in [0, 1999] {
        world
            .resource_mut::<Time<Real>>()
            .advance_by(std::time::Duration::from_millis(millis));
        assert!(drive_menu(&mut world, &action, &mut progress).is_none());
    }
    world
        .resource_mut::<Time<Real>>()
        .advance_by(std::time::Duration::from_millis(1));
    assert_eq!(
        drive_menu(&mut world, &action, &mut progress),
        Some(Err("no open LockpickMenu for pick_lock".into()))
    );
}

fn locked_fixture(id: u32, name: &str, patch: Option<u8>) -> Plugin {
    let mut bytes = header(true, if patch.is_some() { &["Chest.esm"] } else { &[] });
    if patch.is_none() {
        bytes.extend(grup_top(
            b"CONT",
            &rec(
                b"CONT",
                id,
                &sub(b"FULL", format!("{name}\0").as_bytes()),
                true,
            ),
            true,
        ));
        bytes.extend(grup_top(
            b"MISC",
            &rec(
                b"MISC",
                fnv_game::lockpick::BOBBY_PIN.0,
                &sub(b"EDID", b"Tool\0"),
                true,
            ),
            true,
        ));
        bytes.extend(grup_top(
            b"NPC_",
            &rec(
                b"NPC_",
                fnv_sim::FormId::PLAYER_BASE.0,
                &sub(b"EDID", b"Hero\0"),
                true,
            ),
            true,
        ));
    }
    let cell = id + 1;
    let group = |kind: u32, data: &[u8]| {
        let mut out = grup_top(&cell.to_le_bytes(), data, true);
        out[12..16].copy_from_slice(&kind.to_le_bytes());
        out
    };
    let mut lock = [0; 12];
    lock[0] = patch.unwrap_or(5);
    let placed = rec(
        b"REFR",
        id + 2,
        &[
            sub(b"NAME", &id.to_le_bytes()),
            sub(b"XLOC", &lock),
            sub(b"DATA", &[0; 24]),
        ]
        .concat(),
        true,
    );
    bytes.extend(grup_top(
        b"CELL",
        &[
            rec(b"CELL", cell, &sub(b"DATA", &[1]), true),
            group(6, &group(9, &placed)),
        ]
        .concat(),
        true,
    ));
    Plugin::parse(
        &bytes,
        if patch.is_some() {
            "Override.esp"
        } else {
            "Chest.esm"
        }
        .into(),
    )
    .unwrap()
}

enum Change {
    Drain,
    Relock,
    Stall,
    Falling,
    Auto,
}

#[test]
fn t41_tumbler_budget_and_winning_lock_levels() {
    for (id, name, level, picks, limit, won, change) in [
        (3200, "Box", None, 1, Some(1), true, None),
        (4700, "Coffre", Some(20), 1, Some(2), true, None),
        (4800, "Truhe", Some(40), 2, Some(3), true, None),
        (3200, "Box", Some(80), 1, Some(4), true, None),
        (4900, "Crate", Some(99), 1, None, true, None),
        (3200, "Box", Some(100), 1, Some(4), false, None),
        (5100, "Strongbox", Some(255), 1, Some(2), false, None),
        (5200, "Cabinet", None, 0, Some(2), false, None),
        (5400, "Desk", Some(80), 1, Some(3), false, None),
        (5500, "Case", None, 3, Some(0), false, None),
        (5600, "Caisse", None, 3, None, false, Some(Change::Drain)),
        (5700, "Vault", None, 3, None, false, Some(Change::Relock)),
        (5800, "Stall", None, 1, None, false, Some(Change::Stall)),
        (5900, "Falling", None, 1, Some(1), true, Some(Change::Falling)),
    ] {
        let mut plugins = vec![locked_fixture(id, name, None)];
        if level.is_some() {
            plugins.push(locked_fixture(id, name, level));
        }
        exercise(
            &plugins,
            id + 2,
            level.unwrap_or(5),
            picks,
            limit,
            won,
            change,
        );
    }
}

#[test]
fn t41_installed_tumblers() {
    let Ok(root) = std::env::var("NVF_OBLIVION_DATA") else {
        return;
    };
    let plugins = [Plugin::open(&std::path::Path::new(&root).join("Data/Oblivion.esm")).unwrap()];
    for (reference, level) in [(0x552E, 20), (0x884D, 7)] {
        exercise(&plugins, reference, level, 4, None, true, None);
    }
}

#[test]
fn t41_winning_gmst_controls_manual_auto_display_and_roll() {
    let mut bytes = header(true, &["Chest.esm"]);
    let setting = [
        sub(b"EDID", b"fLockPickAutoBase\0"),
        sub(b"DATA", &100_f32.to_le_bytes()),
    ]
    .concat();
    bytes.extend(grup_top(
        b"GMST",
        &rec(b"GMST", 0x0100_0810, &setting, true),
        true,
    ));
    let plugins = [
        locked_fixture(6400, "Locker", None),
        Plugin::parse(&bytes, "Chance.esp".into()).unwrap(),
    ];
    exercise(&plugins, 6402, 5, 1, None, true, Some(Change::Auto));
}

fn exercise(
    plugins: &[Plugin],
    reference: u32,
    effective: u8,
    picks: i32,
    limit: Option<u32>,
    won: bool,
    change: Option<Change>,
) {
    use crate::pilot::{drive_menu, MenuProgress};
    use bevy::prelude::*;
    use fnv_game::{lockpick::BOBBY_PIN, oblivion_rpg::OblivionSkill};
    use fnv_sim::FormId;
    use nvf_play::{
        bindings::Bindings,
        lockpick::{
            LockOpened, LockpickInput, LockpickPlugin, LockpickScreen, OpenLockpick, OpenedBy,
            TumblerPhase,
        },
        pause::{Paused, PlayClock},
        sim::SimState,
        ui_sounds::UiSound,
        PlayState,
    };
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            nvf_assets::data::set_oblivion_game(self.0);
        }
    }
    let _restore = Restore(nvf_assets::data::oblivion_game());
    nvf_assets::data::set_oblivion_game(true);
    let mut script = ScriptState::over_plugins(plugins);
    let rt = script.rt.as_mut().unwrap();
    let player = FormId::PLAYER_REF;
    let target = FormId(reference);
    let skill = OblivionSkill::Security.index();
    let security = if effective == 99 { 5 } else { 9 };
    rt.game.player.oblivion.get_or_insert_default().skills[skill] = security;
    let mut expected = rt.game.player.oblivion.clone().unwrap();
    rt.game.world.get(player).unwrap().cell = rt.game.cell_of(target);
    if picks > 0 {
        rt.game.world.add_item(player, BOBBY_PIN, picks).unwrap();
    }

    assert_eq!(rt.game.world.item_count(player, BOBBY_PIN).unwrap(), picks);
    assert_eq!(rt.game.world.lock_of(target).unwrap().level, effective);
    use fnv_game::oblivion_gmst::{OblivionGmstGameExt, OblivionGmstTable};
    let gmsts = OblivionGmstTable::from_game(&rt.game).unwrap();
    let nvf_play::script::ByHand::Default(activation) = rt.activate_as_player(target).unwrap()
    else {
        panic!("expected a default activation");
    };
    assert!(matches!(
        activation.outcome,
        fnv_sim::world::Outcome::Locked { .. }
    ));
    let forms = rt.game.world.forms;
    let refs = rt.game.world.placed;
    let sim = SimState {
        forms,
        refs,
        world: std::mem::replace(
            &mut rt.game.world,
            fnv_sim::World::new(forms, refs, Default::default()),
        ),
    };
    let mut app = App::new();
    app.add_plugins(bevy::state::app::StatesPlugin)
        .init_state::<PlayState>()
        .init_resource::<Time>()
        .init_resource::<Time<Real>>()
        .init_resource::<PlayClock>()
        .init_resource::<Bindings>()
        .init_resource::<Paused>()
        .init_resource::<ButtonInput<KeyCode>>()
        .init_resource::<ButtonInput<MouseButton>>()
        .add_message::<UiSound>()
        .insert_resource(script)
        .insert_resource(sim)
        .add_plugins(LockpickPlugin);
    app.world_mut().write_message(OpenLockpick {
        reference: target.0,
    });
    app.update();
    app.update();
    let refused = picks == 0 || effective >= 100;
    let screen = app.world().resource::<LockpickScreen>();
    assert_eq!(screen.0.is_none(), refused, "{target:?}");
    let count = match effective {
        0..=7 => 1,
        8..=20 => 2,
        21..=40 => 3,
        41..=80 => 4,
        81..=99 => 5,
        _ => 0,
    };
    let auto = matches!(change, Some(Change::Auto));
    if let Some(s) = screen.0.as_ref() {
        let ob = s.oblivion.as_ref().unwrap();
        assert_eq!(ob.security, security);
        assert_eq!(ob.active_count(), count);
        let tier = fnv_oblivion::economy_social::OblivionLockTier::from_lock_level(effective, &gmsts);
        let chance = fnv_oblivion::economy_social::auto_attempt_probability(
            tier, security, 0, f32::from(ob.luck), &gmsts,
        );
        assert_eq!(ob.auto_chance(), 100. * chance);
        if auto {
            assert_eq!(ob.auto_chance(), 100.);
        }
    }
    // Let a real lift miss its window before handing control to the pilot.
    if matches!(change, Some(Change::Falling)) {
        let w = app.world_mut();
        w.write_message(LockpickInput::CloseHelp);
        w.write_message(LockpickInput::OblivionPush);
        for _ in 0..60 {
            let dt = std::time::Duration::from_millis(33);
            app.world_mut().resource_mut::<Time>().advance_by(dt);
            app.world_mut().resource_mut::<Time<Real>>().advance_by(dt);
            app.update();
            let session = app.world().resource::<LockpickScreen>().0.as_ref().unwrap();
            if session.oblivion.as_ref().unwrap().pins[0].phase == TumblerPhase::Falling {
                break;
            }
        }
    }
    // The gameplay world may change after the menu captured the lock.
    let mut sim = app.world_mut().resource_mut::<SimState>();
    match change {
        Some(Change::Drain) => {
            sim.world.remove_item(player, BOBBY_PIN, picks).unwrap();
        }
        Some(Change::Relock) => sim.world.lock(target, Some(100)).unwrap(),
        _ => {}
    }
    let before = sim.world.item_count(player, BOBBY_PIN).unwrap();
    let mut cursor = app.world().resource::<Messages<LockOpened>>().get_cursor();
    let mut opened = vec![];
    let mut progress = MenuProgress::default();
    let action = fnv_game::runner::Action::PickLock {
        max_attempts: limit,
    };
    let mut events = app
        .world()
        .resource::<Messages<LockpickInput>>()
        .get_cursor_current();
    let mut pushes = 0;
    let mut sets = 0;
    let mut rising = false;
    let mut forced = false;
    let result = (0..400)
        .find_map(|frame| {
            let world = app.world_mut();
            let screen = world.resource::<LockpickScreen>().0.as_ref();
            let phase = screen
                .and_then(|s| s.oblivion.as_ref())
                .map(|ob| ob.pins[ob.selected].phase);
            if frame == 0 && matches!(change, Some(Change::Falling)) {
                assert_eq!(phase, Some(TumblerPhase::Falling));
            }
            rising |= phase == Some(TumblerPhase::Rising);
            let result = if auto {
                if let Some(s) = screen {
                    if s.help.is_some() {
                        world.write_message(LockpickInput::CloseHelp);
                    } else if !forced {
                        world.write_message(LockpickInput::Force(None));
                        forced = true;
                    }
                    None
                } else {
                    Some(Ok(()))
                }
            } else {
                drive_menu(world, &action, &mut progress)
            };
            for cmd in events.read(world.resource::<Messages<LockpickInput>>()) {
                match cmd {
                    LockpickInput::OblivionPush => {
                        assert_eq!(phase, Some(TumblerPhase::Resting));
                        pushes += 1;
                    }
                    LockpickInput::OblivionSet => {
                        assert_eq!(phase, Some(TumblerPhase::Dwelling));
                        sets += 1;
                    }
                    LockpickInput::Force(_) => assert!(auto, "pilot forced the lock"),
                    _ => {}
                }
            }
            let dt = std::time::Duration::from_millis(33);
            world.resource_mut::<Time>().advance_by(dt);
            let elapsed = if frame == 1 && matches!(change, Some(Change::Stall)) {
                std::time::Duration::from_secs(30)
            } else {
                dt
            };
            world.resource_mut::<Time<Real>>().advance_by(elapsed);
            app.update();
            opened.extend(
                cursor
                    .read(app.world().resource::<Messages<LockOpened>>())
                    .map(|ev| (ev.reference, ev.how)),
            );
            result
        })
        .expect("bounded response");
    assert_eq!(result.is_ok(), won, "{target:?} {result:?}");
    let world = app.world_mut();
    assert_eq!(
        *world.resource::<State<PlayState>>().get(),
        PlayState::Playing
    );
    assert!(world.resource::<LockpickScreen>().0.is_none());
    assert_eq!(
        nvf_play::lockpick::picked_and_broken(world),
        (u32::from(won && !auto), 0)
    );
    let mut sim = world.resource_mut::<SimState>();
    assert_eq!(sim.world.item_count(player, BOBBY_PIN).unwrap(), before);
    assert_eq!(sim.world.lock_of(target).unwrap().locked, !won);
    assert_eq!(
        opened,
        if won {
            vec![(
                reference,
                if auto {
                    OpenedBy::Forced
                } else {
                    OpenedBy::Picked
                },
            )]
        } else {
            vec![]
        }
    );
    if won && !auto {
        assert!(rising);
        assert_eq!((pushes, sets), (count, count));
    }
    if effective == 80 && !won {
        assert_eq!((pushes, sets), (3, 3));
    }
    for index in 0..sets {
        expected.add_skill_xp(
            OblivionSkill::Security,
            if index + 1 == count { 6. } else { 1.5 },
        );
    }
    if auto {
        expected.add_skill_xp(OblivionSkill::Security, 6.);
    }
    world.resource_scope(|w, mut script: Mut<ScriptState>| {
        nvf_play::script::with_world(
            script.rt.as_mut().unwrap(),
            &mut w.resource_mut::<SimState>(),
            |rt| {
                let g = &rt.game;
                let check = |g: &fnv_game::Game<'_>| {
                    let state = g.player.oblivion.as_ref().unwrap();
                    assert_eq!(state.skills[skill], expected.skills[skill]);
                    assert_eq!(state.skill_xp[skill], expected.skill_xp[skill]);
                    assert_eq!(g.world.lock_of(target).unwrap().locked, !won);
                };
                check(g);
                if won {
                    use fnv_game::snapshot_serde::{snapshot_from_slice, snapshot_to_vec};
                    let snap =
                        snapshot_from_slice(&snapshot_to_vec(&g.snapshot()).unwrap()).unwrap();
                    let restored =
                        fnv_sim::World::restore(g.world.forms, g.world.placed, &snap.sim).unwrap();
                    let cold = fnv_game::Game::restore(g.data, restored, Default::default(), &snap)
                        .unwrap();
                    check(&cold);
                }
            },
        )
    });
}
