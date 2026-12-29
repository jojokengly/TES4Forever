use super::*;

#[test]
fn t152a_installed_water_prefix() {
    let Some(root) = std::env::var_os("NVF_OBLIVION_DATA") else {
        return;
    };
    use std::path::Path as FsPath;
    let dir = crate::test_fixtures::data_dir(&root);
    let schemas = FsPath::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    nvf_assets::data::set_oblivion_game(true);
    let names = ["Oblivion.esm"];
    let plugins = Box::leak(
        names
            .iter()
            .map(|name| fnv_esm::Plugin::open(&dir.join(name)).unwrap())
            .collect::<Vec<_>>()
            .into_boxed_slice(),
    );
    let lo = Box::leak(Box::new(fnv_esm::LoadOrder::new(plugins).unwrap()));
    let schema = Box::leak(Box::new(
        fnv_esm::Schema::load_dir(schemas.join("oblivion")).unwrap(),
    ));
    let index = Box::leak(Box::new(fnv_world::WorldIndex::build(lo, schema)));
    let assets =
        nvf_assets::GameData::open_for_plugins(&dir, &names, &schemas.join("nif")).unwrap();
    let mut nav = NavGraph::default();
    let grid = PathGrids::load(lo, schema, index, &mut nav);
    let sim = nvf_play::sim::SimState::new_with_mod_roots(lo, schema, index, &[]);

    use fnv_sim::FormId;
    let params = PathParams {
        max_expanded: 5000,
        ..default()
    };

    let world = 118972;
    let space = Space::World(world);
    let pos = [1247., 1637., -51.];
    let play = nvf_play::PlayData {
        lo,
        schema,
        index,
        world,
        interior: None,
        eye: pos,
        heading_deg: 0.,
        pitch_deg: 0.,
        auto_walk: 0.,
        start_at_cell_spot: false,
        packages: false,
    };
    let ctx = LoadCtx {
        d: &play,
        sim: &sim,
        data: Some(&assets),
    };
    let mut phys = PhysState::default();
    phys.world = nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(default()));
    phys.set_world(&play, world);
    phys.player = Some(phys.world.add_character(0, default(), pos));

    for (x, y) in nvf_play::phys::cells::wanted((0, 0)) {
        phys.load(&ctx, PhysCell::Exterior(x, y));
    }
    phys.world.update_queries();
    let sc = nvf_play::script::ScriptState::over_plugins(plugins);
    let data = sc.rt.as_ref().unwrap().game.data;
    let ws = &index.worldspaces[&world];
    let cell = &index.cells[&ws.grid[&(0, 0)]];
    let water = FormId(cell.water_type.or(ws.water).unwrap());
    assert_eq!(data.water_damage[&water], 50.);
    let from = Place { space, pos };
    let goal = Place {
        space,
        pos: sim.refs.get(FormId(0x3444a)).unwrap().pos,
    };
    phys.route_water = nvf_play::radiation::WaterPolicy::for_player(
        index,
        &sc.rt.as_ref().unwrap().game,
        1,
        &phys,
    );
    let path = surface_prefix(&mut phys, &grid, from, goal, &params);
    eprintln!(
        "water={water:?}, feet={pos:?}, surface={:?} prefix={:?}",
        phys.world.water_surface_at(pos[0], pos[1]),
        path.as_ref().map(|p| (p.end(), p.legs[0].points.len()))
    );
    assert!(path.is_none(), "dangerous swim departure admitted");
    // The preceding player activation delivered the player to this dry XTEL.
    // A partial detour is legal only while every span remains safe.
    let landing = sim
        .refs
        .get(FormId(0x1e8a3))
        .unwrap()
        .teleport
        .as_ref()
        .unwrap()
        .pos;
    assert!(phys.water_safe(landing, landing));
    let dry = Place {
        pos: landing,
        space,
    };
    phys.player.as_mut().unwrap().feet = landing;
    let path = surface_prefix(&mut phys, &grid, dry, goal, &params);
    eprintln!(
        "arrival={landing:?} dry prefix={:?}",
        path.as_ref().map(|p| p.end())
    );
    if let Some(path) = path {
        assert!(crate::pilot::check_water(&phys, &path).is_ok());
    }
}

#[test]
fn t152a_god_mode_water() {
    let Ok(dir) = std::env::var("NVF_OBLIVION_DATA") else {
        return;
    };
    let plugins =
        [
            fnv_esm::Plugin::open(&crate::test_fixtures::data_dir(&dir).join("Oblivion.esm"))
                .unwrap(),
        ];
    let mut sc = nvf_play::script::ScriptState::over_plugins(&plugins);
    let g = &mut sc.rt.as_mut().unwrap().game;
    g.new_game();
    let w = fnv_sim::FormId(0x39d98);
    assert_eq!(g.data.water_damage[&w], 50.);
    let player = fnv_sim::FormId::PLAYER_REF;
    let hp = fnv_game::functions::actor_health(g, player).unwrap();
    g.toggles.god_mode = true;
    g.cfg.frame_seconds = 1.25;
    g.set_player_water(Some(fnv_game::radiation::WaterContact {
        water: w,
        swimming: false,
    }));
    g.tick();
    let e = g.radiation();
    eprintln!("exposure {e:?}");
    assert_eq!(e.water_damage, 50.);
    assert_eq!(e.water_hits, 0);
    assert_eq!(e.water_clock, 0.);
    assert_eq!(fnv_game::functions::actor_health(g, player).unwrap(), hp);
    assert!(!g.is_dead(player));
    let bytes = fnv_game::snapshot_serde::snapshot_to_vec(&g.snapshot()).unwrap();
    let snap = fnv_game::snapshot_serde::snapshot_from_slice(&bytes).unwrap();
    let world = fnv_sim::World::restore(g.world.forms, g.world.placed, &snap.sim).unwrap();
    *g = fnv_game::Game::restore(g.data, world, g.cfg, &snap).unwrap();
    let mut step = |protected, dt| {
        g.toggles.god_mode = protected;
        g.cfg.frame_seconds = dt;
        g.set_player_water(Some(fnv_game::radiation::WaterContact {
            water: w,
            swimming: true,
        }));
        g.tick();
        let exposure = g.radiation();
        (exposure.water_hits, exposure.water_clock)
    };
    assert_eq!(step(false, 0.99).0, 0);
    assert_eq!(step(true, 2.25), (0, 0.));
    assert_eq!(step(false, 0.25), (0, 0.25));
    assert_eq!(step(false, 1.), (1, 0.25));
    assert_eq!(step(true, 1.), (1, 0.));
    assert_eq!(step(false, 2.25), (3, 0.25));
    assert!(fnv_game::functions::actor_health(g, player).unwrap() < hp);
    for _ in 0..20 {
        if g.is_dead(player) {
            break;
        }
        g.tick();
    }
    assert!(
        g.is_dead(player),
        "ordinary damaging water must remain lethal"
    );
}
