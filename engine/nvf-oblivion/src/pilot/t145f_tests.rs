use super::*;
fn hold(menu: u16, now: f64, since: &mut Option<(u16, f64)>) -> UnattendedMenuAction {
    let action: fnv_game::runner::Action = serde_json::from_str(r#"{"op":"talk","actor":"Voyageur"}"#).unwrap();
    step_unattended_menu_timers(
        &[action],
        ModalBoxState { is_oblivion: true, in_walk_phase: true, ..default() },
        false,
        Some(menu),
        false,
        false,
        now,
        2.,
        20.,
        &mut None,
        &mut false,
        since,
    )
}
#[test]
fn t145f_walk_modal() {
    let mut since = None;
    let menu = nvf_play::lockpick::MENU_LOCKPICK;
    assert_eq!(hold(menu, 0., &mut since), UnattendedMenuAction::None);
    assert_eq!(hold(menu, 21., &mut since), UnattendedMenuAction::None);
    let mut clock = WalkMenuHold::default();
    assert_eq!(clock.poll(true, 0., 20.), WalkMenuAction::Yield);
    assert_eq!(clock.poll(true, 21., 20.), WalkMenuAction::Blocked);
    assert_eq!(clock.poll(false, 22., 20.), WalkMenuAction::Proceed);
    assert_eq!(clock.poll(true, 23., 20.), WalkMenuAction::Yield);
}
#[test]
fn t145f_installed() {
    let Some(root) = std::env::var_os("NVF_OBLIVION_DATA") else { return };
    let data = crate::test_fixtures::data_dir(root.to_str().unwrap());
    let schemas = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    nvf_assets::data::set_oblivion_game(true);
    let plugins = Box::leak(Box::new([fnv_esm::Plugin::open(&data.join("Oblivion.esm")).unwrap()]));
    let lo = Box::leak(Box::new(fnv_esm::LoadOrder::new(plugins).unwrap()));
    let schema = Box::leak(Box::new(fnv_esm::Schema::load_dir(schemas.join("oblivion")).unwrap()));
    let index = Box::leak(Box::new(fnv_world::WorldIndex::build(lo, schema)));
    let assets = nvf_assets::GameData::open_for_plugins(&data, &["Oblivion.esm"], &schemas.join("nif")).unwrap();
    let sim = nvf_play::sim::SimState::new_with_mod_roots(lo, schema, index, &[]);
    let mut sc = nvf_play::script::ScriptState::over_plugins(plugins);
    let g = &mut sc.rt.as_mut().unwrap().game;
    g.new_game();
    let player = FormId::PLAYER_REF;
    let load = |cell: u32, feet: [f32; 3]| {
        let play = nvf_play::PlayData {
            lo,
            schema,
            index,
            world: 60,
            interior: Some(cell),
            eye: feet,
            heading_deg: 0.,
            pitch_deg: 0.,
            auto_walk: 0.,
            start_at_cell_spot: false,
            packages: false,
        };
        let mut ph = PhysState::default();
        ph.reset(nvf_play::phys::cells::Space::Interior(cell));
        ph.load(
            &nvf_play::phys::LoadCtx { d: &play, sim: &sim, data: Some(&assets) },
            nvf_play::phys::cells::PhysCell::Interior(cell),
        );
        ph.world.update_queries();
        ph.place_player(feet, 25., 48.).unwrap();
        ph
    };
    let gate = FormId(0x517d2);
    let at = [-1524., 668., -1081.];
    let mut ph = load(0x517ae, at);
    g.set_actor_place(player, Some(FormId(0x517ae)), at, 0.).unwrap();
    let hit = forward_blocker_ref(&mut ph, at, [8., -187.]);
    let lock = g.world.lock_of(gate).unwrap();
    eprintln!("gate hit={hit:?} lock={lock:?} denied={} menu={:?}", g.door_locked_against(player, gate), g.menu);
    assert_eq!(lock.level, 30);
    assert_eq!(lock.key, Some(FormId(0x36261)));
    assert!(g.door_locked_against(player, gate));
    let result = g.activate(player, gate, fnv_game::game::ActMode::Hand);
    eprintln!("gate activation={result:?} menu={:?}", g.menu);
    let at = [475., -73., -244.];
    let book = FormId(0xb6c0b);
    let mut ph = load(0x2ad5a, at);
    g.set_actor_place(player, Some(FormId(0x2ad5a)), at, 0.).unwrap();
    let eye = [475., -73., -132.];
    let aim = nvf_play::activate::aim::samples(&mut ph, None, book.0, eye, None);
    let probe = target_reach_probe(g, book, at, 100.);
    eprintln!(
        "feet={:?} bounds={:?} aim={aim:?} probe={probe:?}",
        ph.player.as_ref().unwrap().feet,
        ph.world.ref_collision_box(book.0)
    );
    assert_eq!(hit, Some(gate.0));
    assert_eq!(result.unwrap()["result"], "locked");
    assert!(aim.is_empty());
    assert!(!probe.reached(&mut ph, book, at, eye));
    let mut nav = fnv_nav::NavGraph::default();
    let grid = fnv_nav::pathgrid::PathGrids::load(lo, schema, index, &mut nav);
    let here = Place { space: Space::Interior(0x2ad5a), pos: at };
    let goal = Place { pos: sim.refs.get(book).unwrap().pos, ..here };
    assert!(elevated_item_stance(&mut ph, &grid, here, goal, book, eye).is_none());
    // Independently authored geometry outside the installed room. No stairs,
    // no doors or other support between the two ends of the test corridor.
    let floor = [2000., 2000., 0.];
    let item = FormId(0x810080);
    assert!(ph.world.add_static_box(0x810081, floor, [320., 200., 5.]));
    let start = [1840., 2000., 7.];
    let high = [2060., 2000., 235.];
    assert!(ph.world.add_static_box(item.0, high, [4., 5., 3.]));
    ph.world.update_queries();
    ph.place_player(start, 12., 16.).unwrap();
    let start = ph.player.as_ref().unwrap().feet;
    let eye = [start[0], start[1], start[2] + 112.];
    let from = Place { pos: start, ..here };
    let high = Place { pos: high, ..here };
    let mut local = fnv_nav::pathgrid::PathGrids::default();
    let elsewhere = Place { space: Space::Interior(999), ..high };
    assert!(elevated_item_stance(&mut ph, &local, from, elsewhere, item, eye).is_none());
    let stand = elevated_item_stance(&mut ph, &local, from, high, item, eye).unwrap();
    assert!(safe_walk(&mut ph, start, stand.pos));
    let mut path = straight(start, stand.pos);
    path.legs[0].space = here.space;
    crate::navmesh::follow(&mut ph, path);
    let reached = ph.player.as_ref().unwrap().feet;
    assert!(item_visible(&mut ph, item, [reached[0], reached[1], reached[2] + 112.]));
    ph.place_player(start, 12., 16.).unwrap();
    assert!(stand.pos[2] < 10.);
    assert!(item_visible(&mut ph, item, [stand.pos[0], stand.pos[1], stand.pos[2] + 112.]));
    local.add_subspace(fnv_nav::pathgrid::SubSpaceVolume::from_placement(
        400, here.space, high.pos, [50.; 3], [0.; 3], 1.,
    ));
    assert!(elevated_item_stance(&mut ph, &local, from, high, item, eye).is_none());
    assert!(ph.world.add_static_box(0x810082, [1910., 2000., 140.], [8., 200., 140.]));
    ph.world.update_queries();
    assert!(elevated_item_stance(&mut ph, &default(), from, high, item, eye).is_none());
    use nvf_play::{
        lockpick::{run_open_for_test, LockpickScreen, OpenLockpick},
        pause::{Paused, PlayClock},
        PlayState,
    };
    let mut app = App::new();
    // Open the same gate through the lockpick system with a legitimate tool.
    g.set_actor_place(player, Some(FormId(0x517ae)), [-1524., 668., -1081.], 0.).unwrap();
    let mut sim = sim;
    sim.world = fnv_sim::World::restore(sim.forms, sim.refs, &g.snapshot().sim).unwrap();
    sim.world.add_item(player, fnv_game::lockpick::BOBBY_PIN, 1).unwrap();
    app.insert_resource(sc)
        .insert_resource(sim)
        .insert_resource(State::new(PlayState::Playing))
        .init_resource::<NextState<PlayState>>()
        .init_resource::<Paused>()
        .init_resource::<PlayClock>()
        .init_resource::<Time>()
        .init_resource::<nvf_play::bindings::Bindings>()
        .add_message::<OpenLockpick>()
        .add_message::<nvf_play::ui_sounds::UiSound>();
    let w = app.world_mut();
    w.write_message(OpenLockpick { reference: gate.0 });
    assert_eq!(run_open_for_test(w), 0);
    assert_eq!(w.resource::<LockpickScreen>().0.as_ref().unwrap().reference, gate);
    let menu = w.resource::<ScriptState>().rt.as_ref().unwrap().game.menu;
    assert_eq!(menu, Some(nvf_play::lockpick::MENU_LOCKPICK));
    let mut clock = WalkMenuHold::default();
    let mut since = None;
    let mut seen = (0., [-1524., 668., -1081.]);
    for second in 0..=20 {
        let now = second as f64;
        assert_eq!(hold(menu.unwrap(), now, &mut since), UnattendedMenuAction::None);
        match clock.poll(menu.is_some(), now, 20.) {
            WalkMenuAction::Proceed => seen.0 = now,
            WalkMenuAction::Yield => assert!(second < 20),
            WalkMenuAction::Blocked => assert_eq!(second, 20),
        }
    }
    assert_eq!(seen.0, 0.);
    assert_eq!(w.resource::<ScriptState>().rt.as_ref().unwrap().game.menu, menu);
    assert!(w.resource::<nvf_play::sim::SimState>().world.lock_of(gate).unwrap().locked);
}

#[test]
fn t145f_elevated_item() {
    for (offset, tes4, patch) in
        [(3210u32, true, false), (7500, true, false), (7500, true, true), (9210, false, false)]
    {
        let id = FormId(offset + 2);
        let cell = FormId(offset + 3);
        let plugin = |edited: bool| {
            let mut b = if edited { header(tes4, &["Books.esm"]) } else { header(tes4, &[]) };
            if !edited {
                b.extend(grup_top(
                    b"BOOK",
                    &rec(
                        b"BOOK",
                        offset,
                        &[sub(b"EDID", b"Manuel\0"), sub(b"FULL", b"Le voyage\0"), sub(b"DATA", &[0; 10])]
                            .concat(),
                        tes4,
                    ),
                    tes4,
                ));
            }
            let pose = [60f32, 0., if edited { 300. } else { 230. }, 0., 0., 1.57];
            let data = pose.into_iter().flat_map(f32::to_le_bytes).collect::<Vec<_>>();
            let placed =
                rec(b"REFR", id.0, &[sub(b"NAME", &offset.to_le_bytes()), sub(b"DATA", &data)].concat(), tes4);
            let mut content = rec(b"CELL", cell.0, &sub(b"EDID", b"Bibliotheque\0"), tes4);
            content.extend(group(cell.0, 6, &group(cell.0, 8, &placed, tes4), tes4));
            b.extend(grup_top(b"CELL", &content, tes4));
            fnv_esm::Plugin::parse(&b, if edited { "Patch.esp" } else { "Books.esm" }.into()).unwrap()
        };
        let mut files = vec![plugin(false)];
        if patch {
            files.push(plugin(true));
        }
        let mut sc = ScriptState::over_plugins(&files);
        let g = &mut sc.rt.as_mut().unwrap().game;
        let at = [0., 0., 3.];
        let eye = [0., 0., 115.];
        g.set_actor_place(FormId::PLAYER_REF, Some(cell), at, 0.).unwrap();
        let pos = g.world.placed.get(id).unwrap().pos;
        assert_eq!(pos[2], if patch { 300. } else { 230. });
        let mut ph = scene();
        ph.space = nvf_play::phys::cells::Space::Interior(cell.0);
        ph.player.as_mut().unwrap().grounded = true;
        assert!(ph.world.add_static_box(21, [0., 0., -5.], [300., 300., 5.]));
        assert!(ph.world.add_static_box(id.0, pos, [5., 4., 3.]));
        ph.world.update_queries();
        let check = |g: &Game, ph: &mut PhysState| target_reach_probe(g, id, at, 100.).reached(ph, id, at, eye);
        assert_eq!(check(g, &mut ph), tes4 && !patch);
        if tes4 && !patch {
            assert_eq!(target_reach_probe(g, FormId(offset + 10), at, 100.), ReachProbe::NotApplicable);
            g.world.set_enabled(id, false).unwrap();
            assert!(!check(g, &mut ph));
            g.world.set_enabled(id, true).unwrap();
            g.set_actor_place(FormId::PLAYER_REF, Some(FormId(offset + 77)), at, 0.).unwrap();
            assert!(!check(g, &mut ph));
            g.set_actor_place(FormId::PLAYER_REF, Some(cell), at, 0.).unwrap();
            assert!(check(g, &mut ph));
        }
        assert!(ph.world.add_static_box(22, [30., 0., 180.], [5., 100., 80.]));
        ph.world.update_queries();
        assert!(!check(g, &mut ph));
    }
}
