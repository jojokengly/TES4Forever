use super::*;
use nvf_play::phys::{cells::PhysCell, LoadCtx};

pub(super) fn route(
    grid: &PathGrids,
    nav: &NavGraph,
    phys: &mut PhysState,
    from: Place,
    goal: Place,
    params: &PathParams,
) -> Result<Path, crate::pilot::RouteFailure> {
    let mut cache = OblivionRuntimeNavCache::default();
    let result = crate::pilot::route_for_mode_with_portal_queue(
        &mut Default::default(),
        crate::nav::OblivionNavMode::Hybrid,
        grid,
        from,
        goal,
        params,
        nav,
        phys,
        Some(&mut cache),
        &[],
        &mut None,
    );
    result.map(|(p, _)| p)
}

#[test]
fn t138b_installed() {
    let Some(root) = std::env::var_os("NVF_OBLIVION_DATA") else {
        return;
    };
    use std::path::Path as FsPath;
    let dir = crate::test_fixtures::data_dir(&root);
    let schemas = FsPath::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    nvf_assets::data::set_oblivion_game(true);
    let names = ["Oblivion.esm", "Knights.esp", "DLCVileLair.esp"];
    if !names[1..].iter().all(|name| dir.join(name).is_file()) {
        return;
    }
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

    use crate::ai::*;
    use fnv_sim::FormId;
    let params = PathParams {
        max_expanded: 5000,
        ..default()
    };
    let make_phys = |space: Space, pos: Point| {
        let (world, interior) = match space {
            Space::Interior(c) => (60, Some(c)),
            Space::World(w) => (w, None),
        };
        let play = nvf_play::PlayData {
            lo,
            schema,
            index,
            world,
            interior,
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
        phys.world =
            nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(default()));
        if let Some(c) = interior {
            phys.reset(nvf_play::phys::cells::Space::Interior(c));
            phys.load(&ctx, PhysCell::Interior(c));
        } else {
            phys.set_world(&play, world);
            for (x, y) in nvf_play::phys::cells::wanted(fnv_world::cell_of(pos[0], pos[1])) {
                phys.load(&ctx, PhysCell::Exterior(x, y));
            }
        }
        phys.player = Some(phys.world.add_character(0, default(), pos));
        phys.world.update_queries();
        phys
    };

    for (space, pos, id) in [
        (
            Space::Interior(0x1001850),
            [4207.1655, 5163.938, 1295.7612],
            0x1001858,
        ),
        (Space::World(60), [121023.21, -182234.7, 269.79], 0x2001319),
        (Space::World(60), [139765., -59064., -102.], 0x366cd),
    ] {
        let mut phys = make_phys(space, pos);
        let from = Place { space, pos };
        let goal = Place {
            space,
            pos: sim.refs.get(FormId(id)).unwrap().pos,
        };
        let mut access = params.clone();
        if let Some(lock) = sim.world.lock_of(FormId(id)).filter(|l| l.locked) {
            assert!(route(&grid, &nav, &mut phys, from, goal, &access).is_err());
            access.keys.push(lock.key.expect("authored door key").0);
        }
        let p = route(&grid, &nav, &mut phys, from, goal, &access);
        {
            let path = p.unwrap_or_else(|e| panic!("{goal:?}: {e:?}"));
            if let Some(h) = path.legs[0].hops.first() {
                let a = path.legs[0].points[h.point];
                let b = path.legs[0].points[h.point + 1];
                assert!(shore::descent(&mut phys, grid.subspaces_in(space), a, b));
            }
            run_tail(&mut phys, &grid, &path, goal, id);
        }
    }
    let cell = 139906;
    let space = Space::Interior(cell);
    let mut sc = nvf_play::script::ScriptState::over_plugins(&plugins[..1]);
    let g = &mut sc.rt.as_mut().unwrap().game;
    g.cfg.package_interval = Some(1.);
    g.new_game();
    g.cfg.answer_ok_boxes = true;
    let q = FormId(0x2466e);
    g.start_quest(q);
    g.set_stage(q, 54);
    let player = [2880., 7870., -1248.];
    let mut phys = make_phys(space, player);
    g.set_loaded([FormId(cell)].into_iter().collect());
    let actors = [
        (FormId(0x32a16), [2831., 7472., -1184.]),
        (FormId(0x32a17), [2862., 7590., -1184.]),
        (FormId(0x32a18), [2862., 7634., -1184.]),
    ];
    let mut state = OblivionAiSystemState {
        player_space: Some(space),
        player_cell_id: cell,
        player_pos: player,
        ..default()
    };
    let raw = fnv_world::pathgrid::PathGrid::from_load_order(lo);
    state.pathgrids.insert(cell, raw[&cell].clone());
    for (id, pos) in actors.into_iter().chain([(FormId::PLAYER_REF, player)]) {
        let x = g.world.get(id).unwrap();
        x.cell = Some(FormId(cell));
        x.pos = pos;
    }
    for (id, pos) in actors {
        let mut npc = OblivionNpcAiState {
            form_id: id,
            pos,
            cell_id: cell,
            space: Some(space),
            move_speed: 73.,
            ..default()
        };
        sync_loaded_actor_profile(g, &mut npc, sim.refs.get(id).unwrap().base, false);
        let pid = g.evaluate_package(id);
        let pkg = pid.expect("installed package");
        let def = g.package_def(&pkg).unwrap();
        let loc = match def.location.map(|l| l.kind) {
            Some(fnv_game::package::LocationKind::NearReference(r)) => r,
            _ => None,
        };
        let (target, dest, _) =
            classify_package_refs(def.ty, follow_radius(def), g.package_target(id, def), loc);
        let end = dest.and_then(|r| {
            g.world
                .peek(r)
                .map(|v| v.pos)
                .or_else(|| sim.refs.get(r).map(|v| v.pos))
        });
        apply_authoritative_game_sync(
            &mut npc,
            pid,
            map_package_type(def.ty),
            target,
            Some(cell),
            end,
            None,
        );
        state.npcs.insert(id, npc);
    }
    assert_eq!(g.extra[&actors[0].0].current_package, Some(FormId(0x1d0ed)));
    let mut cache = OblivionRuntimeNavCache::default();
    for _ in 0..400 {
        sync_actor_packages(g, &mut state);
        step_scripted_ai_with_world_nav(
            &mut state,
            1. / 30.,
            |_| (false, false),
            crate::nav::OblivionNavMode::Hybrid,
            space,
            Some(&grid),
            Some(&mut phys),
            Some(&mut cache),
            |_| &[],
            |_| &[],
            |_| &[],
        );
        for (id, _) in actors {
            let npc = &state.npcs[&id];
            g.world.get(id).unwrap().pos = npc.pos;
        }
        let done = std::mem::take(&mut state.pending_completed_packages);
        commit_tes4_package_activations_and_completions(g, &mut state, vec![], done);
        if g.quest_state(q).stage() >= 56 {
            break;
        }
    }
    assert_eq!(g.quest_state(q).stage(), 56);
    let leader = &state.npcs[&actors[0].0];
    assert!(dist(leader.pos, sim.refs.get(FormId(0xbf05)).unwrap().pos) < 50.);
    assert!(dist(leader.pos, state.npcs[&actors[2].0].pos) <= 150.);
    use fnv_game::game::{event, InstKey, RunCtx};
    g.run_event(
        InstKey::Quest { quest: q },
        FormId(0x2480b),
        event::GAME_MODE,
        None,
        RunCtx {
            quest: Some(q),
            ..default()
        },
    );
    assert!(g.quest_state(q).stages_done.contains(&58));
    // A distinct installed NPC escort, with a wandering passenger.
    let (guard, prisoner, arrest) = (FormId(0x26d9c), FormId(0x26d9e), FormId(0x35ca8));
    g.start_quest(arrest);
    g.world.advance_to_hour(14.5).unwrap();
    g.set_stage(arrest, 91);
    let market = FormId(0x1bd20);
    let pos = [35147.9, 66890.7, 3618.];
    let mut ai = OblivionAiSystemState::default();
    for actor in [guard, prisoner] {
        g.set_actor_place(actor, Some(market), pos, 0.).unwrap();
        let pid = g.evaluate_package(actor).unwrap();
        let def = g.package_def(&pid).unwrap();
        let mut npc = OblivionNpcAiState {
            form_id: actor,
            cell_id: market.0,
            space: Some(cell_space(g, market.0)),
            pos,
            ..default()
        };
        apply_authoritative_game_sync(
            &mut npc,
            Some(pid),
            map_package_type(def.ty),
            g.package_target(actor, def),
            None,
            None,
            None,
        );
        ai.npcs.insert(actor, npc);
    }
    assert_eq!(
        ai.npcs[&guard].authoritative_package_id,
        Some(FormId(0x9de8a))
    );
    derive_npc_package_state(g, &mut ai);
    assert_eq!(ai.npcs[&prisoner].guided_by.map(|p| p.0), Some(guard));
    let wander = ai.npcs[&prisoner].authoritative_package_id;
    assert_eq!(
        ai.npcs[&prisoner].current_package,
        Some(fnv_game::oblivion_systems::OblivionPackageType::Wander)
    );
    ai.npcs.get_mut(&prisoner).unwrap().pos[0] -= 260.;
    for _ in 0..30 {
        step_scripted_ai(&mut ai, 0.05, |_| (false, false));
    }
    assert!(ai.npcs[&prisoner].pos[0] > pos[0] - 240.);
    apply_authoritative_game_sync(
        ai.npcs.get_mut(&guard).unwrap(),
        None,
        None,
        None,
        None,
        None,
        None,
    );
    derive_npc_package_state(g, &mut ai);
    assert!(ai.npcs[&prisoner].guided_by.is_none());
    assert_eq!(ai.npcs[&prisoner].authoritative_package_id, wander);
}

#[test]
fn t138b_submerged_detour_respects_water_and_walls() {
    use nvf_play::player::{swim_velocity, MoveIntent, SWIM_SPEEDS};
    for space in [Space::Interior(41370), Space::World(97122)] {
        let mut phys = PhysState::default();
        phys.world =
            nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(default()));
        let area = match space {
            Space::World(w) => {
                phys.worldspace = w;
                phys.cells.insert(PhysCell::Exterior(0, 0), default());
                fnv_phys::WaterArea::Exterior(0, 0)
            }
            Space::Interior(c) => {
                phys.reset(nvf_play::phys::cells::Space::Interior(c));
                fnv_phys::WaterArea::Interior
            }
        };
        let start = Place {
            space,
            pos: [720., 740., -160.],
        };
        let goal = Place {
            space,
            pos: [720., 740., -570.],
        };
        let grid = PathGrids::default();
        let nav = NavGraph::default();
        let params = PathParams {
            max_expanded: 500,
            ..default()
        };
        phys.player = Some(phys.world.add_character(0, default(), start.pos));
        phys.world
            .add_static_box(47, [720., 740., -260.], [130., 130., 18.]);
        phys.world.update_queries();
        for water in [None, Some(-700.)] {
            phys.world.set_water(area, water);
            assert!(route(&grid, &nav, &mut phys, start, goal, &params).is_err());
        }
        phys.world.set_water(area, Some(0.));
        let path = route(&grid, &nav, &mut phys, start, goal, &params).unwrap();
        assert!(path.legs[0].points.len() > 2);
        assert!(path.legs[0]
            .points
            .windows(2)
            .all(|w| swim(&mut phys, &grid, space, w[0], w[1])));
        let mut f = fnv_nav::Follower::new(path);
        let (mut hd, mut pitch) = (0., 0.);
        for _ in 0..900 {
            let c = phys.player.as_ref().unwrap();
            if dist(c.feet, goal.pos) < 12. {
                break;
            }
            let mut intent = MoveIntent::default();
            if c.swimming {
                (hd, pitch, intent.forward) =
                    swim_control(&phys, &mut f, c.feet, hd, pitch, 0.12).unwrap();
            }
            let [x, y, z] = swim_velocity(&intent, hd, pitch, SWIM_SPEEDS);
            phys.world.move_character(
                phys.player.as_mut().unwrap(),
                fnv_phys::CharacterInput {
                    velocity: [x, y],
                    vertical: z,
                    ..default()
                },
            );
        }
        assert!(dist(phys.player.as_ref().unwrap().feet, goal.pos) < 12.);
        phys.world
            .add_static_box(48, [720., 740., -260.], [8000., 8000., 18.]);
        phys.world.update_queries();
        assert!(route(&grid, &nav, &mut phys, start, goal, &params).is_err());
    }
}

pub(super) fn run_tail(phys: &mut PhysState, grid: &PathGrids, path: &Path, goal: Place, id: u32) {
    use nvf_play::player::{swim_velocity, MoveIntent, SWIM_SPEEDS};
    let points = &path.legs[0].points;
    let index = points
        .iter()
        .position(|&pos| submerged(phys, goal, Place { pos, ..goal }))
        .unwrap();
    let mut f = fnv_nav::Follower::new(path.clone());
    f.next = index + 1;
    let mut c = phys.player.take().unwrap();
    c.feet = points[index];
    c.grounded = false;
    c.swimming = true;
    phys.player = Some(c);
    let (mut hd, mut pitch) = (0., 0.);
    let end = *points.last().unwrap();
    for _ in 0..1600 {
        let c = phys.player.as_ref().unwrap();
        if dist(c.feet, end) < 14. {
            break;
        }
        let mut intent = MoveIntent::default();
        let Some((h, v, w)) = swim_control(phys, &mut f, c.feet, hd, pitch, 0.1) else {
            break;
        };
        (hd, pitch, intent.forward) = (h, v, w);
        let [x, y, z] = swim_velocity(&intent, hd, pitch, SWIM_SPEEDS);
        phys.world.move_character(
            phys.player.as_mut().unwrap(),
            fnv_phys::CharacterInput {
                velocity: [x, y],
                vertical: z,
                ..default()
            },
        );
    }
    let feet = phys.player.as_ref().unwrap().feet;
    assert!(dist(feet, end) < 14., "{feet:?} to {end:?}");
    if path.goal_snap > 0. {
        assert!(dist(feet, goal.pos) <= 128.);
        assert!(crate::steering::interaction_clear(
            phys,
            feet,
            goal.pos,
            Some(fnv_sim::FormId(id))
        ));
    } else {
        assert_eq!(
            swim_arrival(phys, grid, Place { pos: feet, ..goal }, goal, 24.),
            Some(true)
        );
    }
}

#[test]
fn t141d_installed_lower_bank() {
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
    let world = 60;
    let space = Space::World(world);
    let from = Place {
        space,
        pos: sim.refs.get(FormId(0x51f87)).unwrap().pos,
    };
    let id = FormId(0x191f4);
    let goal = Place {
        space,
        pos: sim.refs.get(id).unwrap().pos,
    };
    let play = nvf_play::PlayData {
        lo,
        schema,
        index,
        world,
        interior: None,
        eye: from.pos,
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
    for (x, y) in nvf_play::phys::cells::wanted(fnv_world::cell_of(from.pos[0], from.pos[1])) {
        phys.load(&ctx, PhysCell::Exterior(x, y));
    }
    phys.player = Some(phys.world.add_character(0, default(), from.pos));
    phys.world.update_queries();
    let p = route(&grid, &nav, &mut phys, from, goal, &params).unwrap();
    let points = &p.legs[0].points;
    assert!(
        points.iter().all(|p| p[2] < 250.),
        "overhead detour: {points:?}"
    );
    let end = *points.last().unwrap();
    assert!(
        dist(end, goal.pos) <= 34.
            && crate::steering::interaction_clear(&mut phys, end, goal.pos, Some(id)),
        "{points:?}"
    );
    assert!((p.goal_snap - dist(end, goal.pos)).abs() < 0.01);
    // Drive the actual collision controller along the returned segments, never
    // writing a waypoint into the actor's feet.
    let mut c = phys.player.clone().unwrap();
    c.grounded = true;
    for at in points.iter().skip(1) {
        for _ in 0..90 {
            let d = Vec3::from(*at) - Vec3::from(c.feet);
            if d.truncate().length() < 9. && d.z.abs() < c.params.stair_step_height {
                break;
            }
            phys.world.plan_move(
                &mut c,
                fnv_phys::CharacterInput {
                    velocity: (d.truncate().normalize_or_zero() * 110.).into(),
                    ..default()
                },
            );
            assert!(c.feet[2] < 250.);
        }
    }
    assert!(
        dist(c.feet, goal.pos) < 100.
            && crate::steering::interaction_clear(&mut phys, c.feet, goal.pos, Some(id)),
        "feet={:?} goal={goal:?}",
        c.feet
    );
}

#[test]
fn t141d_stacked_walk_rejects_unconnected_deck() {
    use fnv_world::pathgrid::{PathGrid, PathGridPoint};
    for world in [81, 942] {
        let space = Space::World(world);
        let grid = PathGrids::assemble(
            std::collections::BTreeMap::from([(
                7,
                PathGrid {
                    cell: 7,
                    form_id: world + 1000,
                    points: [
                        [500., 500., 0.],
                        [600., 500., 0.],
                        [500., 500., 320.],
                        [600., 500., 320.],
                    ]
                    .map(|pos| PathGridPoint {
                        pos,
                        connection_count: 1,
                        auto_generated: false,
                        enabled: true,
                    })
                    .to_vec(),
                    adjacency: vec![vec![1], vec![0], vec![3], vec![2]],
                    inter_cell: vec![],
                    ref_links: vec![],
                },
            )]),
            |_| Some(space),
        );
        let mut phys = PhysState::default();
        phys.world =
            nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(default()));
        phys.worldspace = world;
        phys.cells.insert(PhysCell::Exterior(0, 0), default());
        for z in [0., 320.] {
            assert!(phys.world.add_static_box(
                100 + z as u32,
                [900., 500., z - 10.],
                [650., 240., 10.]
            ));
        }
        phys.world.update_queries();
        let nav = NavGraph::default();
        for z in [0., 320.] {
            let start = Place {
                space,
                pos: [500., 500., z],
            };
            let goal = Place {
                space,
                pos: [1200., 500., z],
            };
            phys.player = Some(
                phys.world
                    .add_character(1000 + z as u32, default(), start.pos),
            );
            let p = route(&grid, &nav, &mut phys, start, goal, &PathParams::default()).unwrap();
            assert!(p.legs[0].points.iter().all(|pt| (pt[2] - z).abs() < 34.));
            let blocked = Place {
                space,
                pos: [1200., 500., 320. - z],
            };
            assert!(
                route(
                    &grid,
                    &nav,
                    &mut phys,
                    start,
                    blocked,
                    &PathParams::default()
                )
                .is_err(),
                "disconnected surfaces must not be joined"
            );
        }
    }
}
