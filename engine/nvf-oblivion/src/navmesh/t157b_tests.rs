use super::*;
#[test]
fn t157b_installed() {
    let Some(root) = std::env::var_os("NVF_OBLIVION_DATA") else {
        return;
    };
    use std::path::Path as FsPath;
    let dir = crate::test_fixtures::data_dir(&root);
    let schemas = FsPath::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    nvf_assets::data::set_oblivion_game(true);
    let names = ["Oblivion.esm", "DLCShiveringIsles.esp", "Knights.esp"];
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

    let params = PathParams {
        max_expanded: 5000,
        ..default()
    };

    let mut sc = nvf_play::script::ScriptState::over_plugins(plugins);

    let g = &mut sc.rt.as_mut().unwrap().game;
    let (&npc, _) = sim
        .refs
        .iter()
        .find(|(r, p)| sim.forms.sig(p.base) == Some(*b"NPC_") && g.present(**r) && !g.flies(**r))
        .unwrap();
    assert!(!swimming_target(g, npc));
    let mut motion = g.motion(npc);
    motion.swimming = true;
    g.set_motion(npc, motion);
    assert!(swimming_target(g, npc));
    g.forget_motion(npc);
    assert!(!swimming_target(g, npc));
    assert!(!swimming_target(g, FormId(u32::MAX)));
    let mut results = Vec::new();
    for (id, pos) in [
        (0xa0cb, [918., 64741., 864.]),
        (0xa0cc, [918., 64741., 864.]),
        (0xa0ce, [0., 0., -102.5]),
        (0x020026a4, [58639.113, 32512.258, -78.42478]),
    ] {
        let world = 60;
        let id = FormId(id);
        let space = Space::World(world);
        let raw = Place {
            space,
            pos: sim.refs.get(id).unwrap().pos,
        };
        let pos = if id.0 == 0xa0ce {
            [raw.pos[0] + 13.35, raw.pos[1], pos[2]]
        } else {
            pos
        };
        let from = Place { space, pos };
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
        let mut phys = scene();
        phys.set_world(&play, world);
        for (x, y) in nvf_play::phys::cells::wanted(fnv_world::cell_of(pos[0], pos[1])) {
            phys.load(&ctx, PhysCell::Exterior(x, y));
        }
        phys.player = Some(phys.world.add_character(0, default(), pos));
        phys.world.update_queries();
        phys.route_water = nvf_play::radiation::WaterPolicy::for_player(
            index,
            &sc.rt.as_ref().unwrap().game,
            1,
            &phys,
        );

        let game = &mut sc.rt.as_mut().unwrap().game;
        let eye = [pos[0], pos[1], pos[2] + nvf_play::player::EYE_HEIGHT];
        let projected = swimmer_goal(&mut phys, &grid, raw)
            .or_else(|| aquatic_hint(&phys, &grid, lo, schema, index, raw));
        let mut bank = None;
        if let Some(goal) = projected {
            let p = crate::pilot::route_with_portal_queue(
                &mut PlannedPortalQueue::default(),
                Hybrid,
                index,
                &grid,
                from,
                goal,
                &params,
                &nav,
                &mut phys,
                None,
                &[],
                &mut None,
            );
            let (r, _) = p.as_ref().unwrap();
            if !loaded(&phys, space, raw.pos) {
                assert!(matches!(r, RouteProgress::Frontier { .. }));
                bank = r.path().end();
            }
            eprintln!("projected route={:?}", p.map(|(r, _)| r.path().end()));
        }
        let wet = submerged_item(&phys, &sim, from, raw, id);
        let route = crate::pilot::route_with_portal_queue(
            &mut PlannedPortalQueue::default(),
            Hybrid,
            index,
            &grid,
            from,
            raw,
            &params,
            &nav,
            &mut phys,
            None,
            &[],
            &mut None,
        );
        eprintln!("id={id:?} base={:?} aquatic={} raw={raw:?} loaded={} water={:?} box={:?} projected={projected:?} wet={wet:?} raw_route={:?}",sim.base_of(id.0),game.aquatic_actor(id),loaded(&phys,space,raw.pos),phys.world.water_surface_for(raw.pos),phys.world.ref_collision_box(id.0),route.as_ref().map(|(r,_)|r.path().end()));
        if id.0 == 0x020026a4 {
            assert!(route.is_err());
            assert_eq!(submerged_door(&phys, &sim, from, id), Ok(Some(raw)));
            let raw_dive = dive(&grid, &nav, from, raw, &params, &mut phys);
            assert!(raw_dive
                .as_ref()
                .is_some_and(|p| p.goal_snap > 0. && p.end() != Some(raw.pos)));
            eprintln!("raw dive={:?}", raw_dive.map(|p| (p.end(), p.goal_snap)));
            let path = swim_use_path(&mut phys, &grid, &nav, from, raw, id, eye, None, &params);
            eprintln!("stance={:?}", path.as_ref().map(|p| (p.end(), p.expanded)));
            let path = path.expect("picked door stance");
            assert_ne!(path.end(), Some(raw.pos));
            assert_eq!(path.goal_snap, 0.);

            follow(&mut phys, path, 4., game);
            let feet = phys.player.as_ref().unwrap().feet;
            let eye = [feet[0], feet[1], feet[2] + nvf_play::player::EYE_HEIGHT];
            eprintln!("door feet={feet:?}");
            assert!(swim_use_reached(
                &mut phys,
                &grid,
                Place { space, pos: feet },
                raw,
                id,
                eye,
                None
            ));
            let cell = game
                .world
                .placed
                .world_cell_at(FormId(world), feet)
                .unwrap();
            restore(game, cell, feet);
            game.world.lock(id, Some(100)).unwrap();
            assert_eq!(
                game.activate(FormId::PLAYER_REF, id, fnv_game::game::ActMode::Hand)
                    .unwrap()["result"],
                "locked"
            );
            assert_eq!(game.cell_of(FormId::PLAYER_REF), Some(cell));
            game.world.unlock(id).unwrap();
            let result = game
                .activate(FormId::PLAYER_REF, id, fnv_game::game::ActMode::Hand)
                .unwrap();
            eprintln!(
                "transfer={result:?} cell={:?}",
                game.cell_of(FormId::PLAYER_REF)
            );
            assert_eq!(game.cell_of(FormId::PLAYER_REF), Some(FormId(0x02001850)));
            let pc = FormId::PLAYER_REF;
            let after = game.world.peek(pc).unwrap().pos;
            restore(game, FormId(0x02001850), after);
            assert_eq!(game.cell_of(pc), game.cell_of(FormId(0x02001858)));
            results.push(wet.is_some());
        } else {
            game.world.set_enabled(id, true).unwrap();
            assert!(sim.is_actor(id.0) && swimming_target(game, id));
            let base = sim.base_of(id.0).unwrap();
            let selected = game
                .data
                .template_source(base, id, |d| d.template_model)
                .unwrap()
                .0;
            game.other.acbs_flags.insert(selected, 0);
            assert!(!swimming_target(game, id));
            game.other.acbs_flags.remove(&selected);
            assert!(swimming_target(game, id));
            game.world.set_enabled(id, false).unwrap();
            assert!(!swimming_target(game, id));
            game.world.set_enabled(id, true).unwrap();
            if !loaded(&phys, space, raw.pos) {
                for (x, y) in
                    nvf_play::phys::cells::wanted(fnv_world::cell_of(raw.pos[0], raw.pos[1]))
                {
                    if !phys.cells.contains_key(&PhysCell::Exterior(x, y)) {
                        phys.load(&ctx, PhysCell::Exterior(x, y));
                    }
                }
                phys.world.update_queries();
            }
            let live = swimmer_goal(&mut phys, &grid, raw);
            eprintln!("loaded={live:?} from={from:?}");
            assert_eq!(live, projected);
            assert_ne!(
                swimmer_goal(
                    &mut phys,
                    &grid,
                    Place {
                        pos: [raw.pos[0] + 110., raw.pos[1], raw.pos[2]],
                        space
                    }
                ),
                live
            );
            if let Some(bank) = bank {
                let cell = game
                    .world
                    .placed
                    .world_cell_at(FormId(world), bank)
                    .unwrap();
                restore(game, cell, bank);
                phys.world
                    .place_character(phys.player.as_mut().unwrap(), bank);
                let next = crate::pilot::route_with_portal_queue(
                    &mut PlannedPortalQueue::default(),
                    Hybrid,
                    index,
                    &grid,
                    Place { space, pos: bank },
                    live.unwrap(),
                    &params,
                    &nav,
                    &mut phys,
                    None,
                    &[],
                    &mut None,
                );
                eprintln!(
                    "bank={bank:?} final={:?}",
                    next.as_ref().map(|(r, _)| r.path().end())
                );
                let (r, _) = next.unwrap();
                follow(&mut phys, r.path().clone(), 24., game);
                let feet = phys.player.as_ref().unwrap().feet;
                assert!(aquatic_arrival(
                    &mut phys,
                    &grid,
                    Place { space, pos: feet },
                    live.unwrap(),
                    64.
                ));
            }
            results.push(
                projected.is_some()
                    && live.is_some_and(|at| {
                        id.0 != 0xa0ce || aquatic_arrival(&mut phys, &grid, from, at, 64.)
                    }),
            );
        }
    }
    assert_eq!(results, [true; 4]);
}
#[test]
fn t157b_surface_column_and_rotated_interaction() {
    let grid = PathGrids::default();
    for (world, axis, level) in [(1701, 0, -321.), (3304, 1, 543.)] {
        let mut phys = scene();
        phys.worldspace = world;
        let space = Space::World(world);
        phys.cells.insert(PhysCell::Exterior(0, 0), default());
        let area = fnv_phys::WaterArea::Exterior(0, 0);
        let mut target = Place {
            space,
            pos: [900., 840., level + 147.14],
        };
        target.pos[axis] += 360.;
        phys.player = Some(
            phys.world
                .add_character(0, default(), [900., 840., level + 22.]),
        );
        assert!(swimmer_goal(&mut phys, &grid, target).is_none());
        phys.world.set_water(area, Some(level));
        phys.world.update_queries();
        let projected =
            swimmer_goal(&mut phys, &grid, target).expect("clear deep surface from bank");
        assert_eq!(
            projected.pos[2],
            level - phys.player.as_ref().unwrap().params.float_depth
        );
        phys.world.set_water(area, Some(level - 50.));
        assert!(swimmer_goal(&mut phys, &grid, target).is_none());
        phys.world.set_water(area, Some(level));
        let mut rock = target.pos;
        rock[2] = level - 80.;
        phys.world
            .add_static_box(world + 27, rock, [100., 100., 12.]);
        phys.world.update_queries();
        assert!(swimmer_goal(&mut phys, &grid, target).is_none());
    }
}
#[test]
fn t157b_offset_approach_is_owner_and_obstruction_sensitive() {
    let grid = PathGrids::default();
    let nav = NavGraph::default();
    for (world, axis, level) in [(4051, 0, -300.), (7063, 1, 610.)] {
        let mut phys = scene();
        phys.worldspace = world;
        let space = Space::World(world);
        phys.cells.insert(PhysCell::Exterior(0, 0), default());
        phys.world
            .set_water(fnv_phys::WaterArea::Exterior(0, 0), Some(level));
        let from = Place {
            space,
            pos: [820., 900., level - 320.],
        };
        let mut at = from.pos;
        at[axis] += 390.;
        at[2] -= 30.;
        let id = FormId(world + 1);
        let goal = Place { space, pos: at };
        phys.player = Some(phys.world.add_character(0, default(), from.pos));
        let eye = [
            from.pos[0],
            from.pos[1],
            from.pos[2] + nvf_play::player::EYE_HEIGHT,
        ];
        let solve = |p: &mut PhysState, id| {
            swim_use_path(
                p,
                &grid,
                &nav,
                from,
                goal,
                id,
                eye,
                None,
                &PathParams {
                    max_expanded: 256,
                    ..default()
                },
            )
        };
        phys.world.add_static_box(id.0, at, [24., 24., 65.]);
        let mut roof = at;
        roof[2] += 165.;
        phys.world
            .add_static_box(world + 2, roof, [140., 140., 12.]);
        phys.world.update_queries();
        assert!(solve(&mut phys, FormId(world + 3)).is_none());
        let path = solve(&mut phys, id).unwrap();
        let end = path.end().unwrap();
        assert_ne!(end, at);
        let end_eye = [end[0], end[1], end[2] + nvf_play::player::EYE_HEIGHT];
        assert!(swim_use_reached(
            &mut phys,
            &grid,
            Place { space, pos: end },
            goal,
            id,
            end_eye,
            None
        ));
        let mut wall = at;
        wall[axis] -= 200.;
        let mut half = [4000.; 3];
        half[axis] = 8.;
        phys.world.add_static_box(world + 3, wall, half);
        phys.world.update_queries();
        assert!(solve(&mut phys, id).is_none());
        wall[axis] = at[axis] - 32.;
        phys.world.add_static_box(world + 4, wall, half);
        phys.world.update_queries();
        assert!(!swim_use_reached(
            &mut phys,
            &grid,
            Place { space, pos: end },
            goal,
            id,
            end_eye,
            None
        ));
    }
}
