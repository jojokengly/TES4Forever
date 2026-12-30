use super::*;
use crate::nav::OblivionNavMode::Hybrid;
use crate::pilot::{PlannedPortalQueue, RouteProgress};
use fnv_sim::FormId;
use nvf_play::phys::{
    cells::{PhysCell, Space as Active},
    LoadCtx,
};

#[test]
fn t153d_installed() {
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
    let mut sim = nvf_play::sim::SimState::new_with_mod_roots(lo, schema, index, &[]);

    let params = PathParams {
        max_expanded: 5000,
        ..default()
    };

    let mut sc = nvf_play::script::ScriptState::over_plugins(plugins);

    for (interior, id, pos) in [
        (None, 0xa0d1, [136.19592, 62564.547, 1024.8876]),
        (Some(0x1498a), 0x26acf, [-2077.1445, 2617.9497, 662.0284]),
    ]
    .into_iter()
    .rev()
    {
        let world = 60;
        let id = FormId(id);
        let space = interior.map_or(Space::World(world), Space::Interior);
        let from = Place { pos, space };
        let raw = Place {
            space,
            pos: sim.refs.get(id).unwrap().pos,
        };
        if interior.is_some() {
            sim.world.set_enabled(id, true).unwrap();
        }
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
        let mut phys = scene();
        if let Some(cell) = interior {
            phys.reset(Active::Interior(cell));
            phys.load(&ctx, PhysCell::Interior(cell));
        } else {
            phys.set_world(&play, world);
            for (x, y) in nvf_play::phys::cells::wanted(fnv_world::cell_of(pos[0], pos[1])) {
                phys.load(&ctx, PhysCell::Exterior(x, y));
            }
        }
        phys.player = Some(phys.world.add_character(0, default(), pos));
        phys.world.update_queries();
        phys.route_water = nvf_play::radiation::WaterPolicy::for_player(
            index,
            &sc.rt.as_ref().unwrap().game,
            1,
            &phys,
        );
        let goal = aquatic_goal(&mut phys, &grid, raw).unwrap_or(raw);
        let body = phys.player.as_ref().unwrap().params;
        let mut filter = navmesh_bake_filter(&[]);
        filter.no_dynamic = false;
        let surface = phys.world.water_surface_for(goal.pos).unwrap();
        let hit = phys.world.queries_no_hitvol().sweep_capsule(
            [goal.pos[0], goal.pos[1], surface - body.float_depth],
            goal.pos,
            body.radius,
            body.height,
            &filter,
        );
        eprintln!("{space:?} raw={raw:?} goal={goal:?} dist={} loaded={} water={:?} safe={} box={:?} hit={hit:?} radius={} height={}",dist(pos,goal.pos),loaded(&phys,space,goal.pos),phys.world.water_surface_for(goal.pos),phys.water_safe(goal.pos,goal.pos),phys.world.ref_collision_box(id.0),body.radius,body.height);
        let mut queue = PlannedPortalQueue::default();
        let route = crate::pilot::route_with_portal_queue(
            &mut queue,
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
        eprintln!(
            "baseline={:?}",
            route
                .as_ref()
                .map(|(r, s)| (*s, r.path().end(), r.path().expanded))
        );
        if let Some(cell) = interior {
            assert!(route.is_err(), "the exact coordinate must stay blocked");
            let eye = [pos[0], pos[1], pos[2] + nvf_play::player::EYE_HEIGHT];
            let at = submerged_item(&phys, &sim, from, goal, id).expect("live submerged reference");
            let item = swim_use_path(&mut phys, &grid, &nav, from, at, id, eye, None, &params)
                .expect("usable dive");
            let game = &mut sc.rt.as_mut().unwrap().game;
            let player = FormId::PLAYER_REF;
            game.world.set_enabled(id, true).unwrap();
            game.set_loaded([FormId(cell)].into_iter().collect());
            let base = sim.refs.get(id).unwrap().base;
            let before = game.world.item_count(player, base).unwrap();
            follow(&mut phys, item, 10., game);
            let feet = phys.player.as_ref().unwrap().feet;
            eprintln!("arrived={feet:?}");
            restore(game, FormId(cell), feet);
            assert_eq!(game.world.item_count(player, base).unwrap(), before);
            assert!(swim_use_reached(
                &mut phys,
                &grid,
                Place { pos: feet, space },
                at,
                id,
                [feet[0], feet[1], feet[2] + nvf_play::player::EYE_HEIGHT],
                None
            ));
            let result = game
                .activate(player, id, fnv_game::game::ActMode::Hand)
                .unwrap();
            eprintln!(
                "activate={:?} delta={:?}",
                result["result"],
                game.world.item_count(player, base).unwrap() - before
            );
            assert_eq!(game.world.item_count(player, base).unwrap(), before + 1);
            continue;
        }
        assert!(dist(pos, goal.pos) > fnv_world::CELL_SIZE * 1.5 && loaded(&phys, space, goal.pos));
        assert!(matches!(route, Ok((RouteProgress::Frontier { .. }, _))));
        let mut result = route;
        for _ in 0..8 {
            let Ok((
                RouteProgress::Frontier {
                    path,
                    objective,
                    destination,
                },
                _,
            )) = result.as_ref()
            else {
                break;
            };
            assert_eq!(*destination, goal);
            follow(
                &mut phys,
                path.clone(),
                16.,
                &mut sc.rt.as_mut().unwrap().game,
            );
            let feet = phys.player.as_ref().unwrap().feet;
            eprintln!("frontier={objective:?} feet={feet:?}");
            let here = Place { space, pos: feet };
            let game = &mut sc.rt.as_mut().unwrap().game;
            let cell = game
                .world
                .placed
                .world_cell_at(FormId(world), feet)
                .unwrap();
            restore(game, cell, feet);
            queue = PlannedPortalQueue::default();
            phys.route_water = nvf_play::radiation::WaterPolicy::for_player(index, game, 2, &phys);
            result = crate::pilot::route_with_portal_queue(
                &mut queue,
                Hybrid,
                index,
                &grid,
                here,
                goal,
                &params,
                &nav,
                &mut phys,
                None,
                &[],
                &mut None,
            );
            eprintln!(
                "next={:?}",
                result.as_ref().map(|(r, s)| (*s, r.path().end()))
            );
        }
        if let Ok((RouteProgress::Complete(path), _)) = &result {
            follow(
                &mut phys,
                path.clone(),
                24.,
                &mut sc.rt.as_mut().unwrap().game,
            );
        }
        assert!(matches!(result, Ok((RouteProgress::Complete(_), _))));
        let c = phys.player.as_ref().unwrap();
        assert!(c.swimming && dist(c.feet, goal.pos) < 45.);
        eprintln!("final swim feet={:?}", c.feet);
        let shifted = Place {
            pos: [raw.pos[0] + 180., raw.pos[1], raw.pos[2]],
            ..raw
        };
        assert_ne!(aquatic_goal(&mut phys, &grid, shifted), Some(goal));
    }
}

fn restore(game: &mut fnv_game::Game<'_>, cell: FormId, feet: Point) {
    let player = FormId::PLAYER_REF;
    game.set_actor_place(player, Some(cell), feet, 0.).unwrap();
    let bytes = fnv_game::snapshot_serde::snapshot_to_vec(&game.snapshot()).unwrap();
    let snap = fnv_game::snapshot_serde::snapshot_from_slice(&bytes).unwrap();
    let world = fnv_sim::World::restore(game.world.forms, game.world.placed, &snap.sim).unwrap();
    *game = fnv_game::Game::restore(game.data, world, game.cfg, &snap).unwrap();
    assert_eq!(game.world.peek(player).unwrap().pos, feet);
}

fn scene() -> PhysState {
    let mut phys = PhysState::default();
    phys.world = nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(default()));
    phys
}

#[test]
fn t153d_loaded_horizon() {
    let grid = PathGrids::default();
    let nav = NavGraph::default();
    let params = PathParams {
        max_expanded: 5000,
        ..default()
    };
    let mut phys = scene();
    phys.worldspace = 712;
    let space = Space::World(712);
    let from = Place {
        space,
        pos: [400., 1400., 3.5],
    };
    let mut goal = Place {
        space,
        pos: [7500., 1400., 51.],
    };
    phys.player = Some(phys.world.add_character(0, default(), from.pos));
    for x in 0..=2 {
        phys.cells.insert(PhysCell::Exterior(x, 0), default());
        phys.world
            .set_water(fnv_phys::WaterArea::Exterior(x, 0), Some(0.));
    }
    phys.world
        .add_static_box(10, [400., 1400., -6.], [192., 600., 6.]);
    for j in 1..=4 {
        phys.world.add_static_box(
            10 + j,
            [560. + 64. * j as f32, 1400., -6. - 24. * j as f32],
            [32., 600., 6.],
        );
    }
    phys.world.update_queries();
    goal = aquatic_goal(&mut phys, &grid, goal).unwrap();
    let mut queue = PlannedPortalQueue::default();
    let result = crate::pilot::route_with_portal_queue(
        &mut queue,
        Hybrid,
        &fnv_world::WorldIndex::default(),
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
    eprintln!(
        "loaded={} dist={} result={:?}",
        loaded(&phys, space, goal.pos),
        dist(from.pos, goal.pos),
        result.as_ref().map(|(r, s)| (*s, r.path().end()))
    );
    assert!(matches!(result, Ok((RouteProgress::Complete(_), _))));
    goal.pos[0] += 1500.;
    let result = crate::pilot::route_with_portal_queue(
        &mut queue,
        Hybrid,
        &fnv_world::WorldIndex::default(),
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
    eprintln!(
        "extended dist={} result={:?}",
        dist(from.pos, goal.pos),
        result.as_ref().map(|(r, s)| (*s, r.path().end()))
    );
    assert!(matches!(result,Ok((RouteProgress::Frontier{destination,..},_)) if destination==goal));
}

#[test]
fn t153d_flooded_item() {
    let mut phys = scene();
    phys.reset(Active::Interior(81));
    let from = Place {
        space: Space::Interior(81),
        pos: [100., 200., -190.],
    };
    let goal = Place {
        pos: [400., 200., -330.],
        ..from
    };
    phys.world
        .set_water(fnv_phys::WaterArea::Interior, Some(0.));
    phys.player = Some(phys.world.add_character(0, default(), from.pos));
    phys.world.add_static_box(82, goal.pos, [14.; 3]);
    phys.world.update_queries();
    let grid = PathGrids::default();
    assert!(!swim(&mut phys, &grid, goal.space, from.pos, goal.pos));
    let path = swim_use_path(
        &mut phys,
        &grid,
        &NavGraph::default(),
        from,
        goal,
        FormId(82),
        [100., 200., -78.],
        None,
        &PathParams::default(),
    );
    let path = path.expect("reachable interaction surface");
    assert_ne!(path.end().unwrap(), goal.pos);
    assert!(path.legs[0]
        .points
        .windows(2)
        .all(|p| swim(&mut phys, &grid, from.space, p[0], p[1])));
    let mut blocked = PathGrids::default();
    blocked.add_subspace(fnv_nav::pathgrid::SubSpaceVolume::from_placement(
        300, from.space, goal.pos, [100.; 3], [0.; 3], 1.,
    ));
    assert!(swim_use_path(
        &mut phys,
        &blocked,
        &NavGraph::default(),
        from,
        goal,
        FormId(82),
        [100., 200., -78.],
        None,
        &PathParams::default()
    )
    .is_none());
}

fn follow(
    phys: &mut PhysState,
    path: fnv_nav::Path,
    reach: f32,
    game: &mut fnv_game::Game<'_>,
) {
    follow_to(phys, path, reach, game, None);
}

fn follow_to(
    phys: &mut PhysState,
    mut path: fnv_nav::Path,
    reach: f32,
    game: &mut fnv_game::Game<'_>,
    interaction: Option<FormId>,
) {
    assert!(crate::pilot::add_hinge_stop_with_game(
        &mut path,
        &game.world,
        Some(game),
        phys,
        &[]
    ));
    eprintln!("stops={:?}", path.legs[0].door_stops);
    use nvf_play::player::*;
    let goal = *path.legs[0].points.last().unwrap();
    let mut f = fnv_nav::Follower::new(path);
    f.arrive_radius = 28.;
    f.goal_radius = reach;
    let (mut heading, mut pitch) = (0., 0.);
    let mut avoid = crate::steering::AvoidState::default();
    // Allow long installed routes the same 150 units/s plus turns.
    let ticks = (f.path.length as usize).clamp(3600, 7200);
    let mut last = phys.player.as_ref().unwrap().feet;
    let mut age = 0;
    let mut traversal = crate::pilot::Traversal::default();

    for _ in 0..ticks {
        let c = phys.player.as_ref().unwrap();
        let feet = c.feet;
        let swim = c.swimming;
        if dist(feet, last) > 24. {
            last = feet;
            age = 0;
        }
        age += 1;
        assert!(
            age < 300,
            "stuck {feet:?} cursor={} target={:?} swimming={swim}",
            f.next,
            f.path.legs[0].points.get(f.next)
        );
        if let Some(id) = interaction {
            if !swim && c.grounded && distance_xy(feet,goal) <= reach
                && (feet[2]-goal[2]).abs()<160.
                && crate::steering::interaction_clear(phys,feet,goal,Some(id)) {
                return;
            }
        } else if (feet[0] - goal[0]).hypot(feet[1] - goal[1]) < reach && (feet[2] - goal[2]).abs() < 40. {
            return;
        }
        if let Some((h, p, forward)) = swim_control(phys, &mut f, feet, heading, pitch, 0.1) {
            heading = h;
            pitch = p;
            let mi = MoveIntent {
                forward,
                walk: swim_walk(&f, feet, 1. / 60.),
                ..default()
            };
            let [x, y, z] = swim_velocity(&mi, h, p, SWIM_SPEEDS);
            phys.world.move_character(
                phys.player.as_mut().unwrap(),
                fnv_phys::CharacterInput {
                    velocity: [x, y],
                    vertical: z,
                    ..default()
                },
            );
            continue;
        }
        prepare_climb(&mut f);
        let steer = if interaction.is_some() {
            traversal.steer_player(Hybrid,&mut f,phys,feet,1./60.).expect("wrong layer")
        } else { f.steer(feet) };
        let (dir, target) = match steer {
            fnv_nav::Steer::Walk { dir, target, .. } => (dir, target),
            fnv_nav::Steer::Door(_) if f.path.legs[0].door.is_some() => return,
            fnv_nav::Steer::OpenDoor { door, .. } => {
                crate::pilot::pilot_safety_tests::t145d_tests::activate_gate(phys, door, game);
                f.door_opened();
                continue;
            }
            step => panic!("lost route at {feet:?} toward {goal:?} {step:?}"),
        };
        let mut hd = dir[0].atan2(dir[1]);
        let mut mi = MoveIntent {
            forward: 1.,
            ..default()
        };
        if !climb_leg(&f) {
            crate::pilot::steer_pilot_walk_with_context(
                crate::nav::OblivionNavMode::Hybrid,
                feet,
                dir,
                target,
                phys,
                &[],
                &[],
                &mut avoid,
                1. / 60.,
                &None,
                0.,
                &mut mi,
                &mut hd,
            );
        }
        if !climb_input(phys, &f, hd, &[], &mut mi) {
            crate::pilot::constrain_route_intent(phys, feet, hd, &mut mi, Some(target), &[]);
        }
        let speeds = MoveSpeeds {
            walk: 86.,
            run: 150.,
        };
        heading = hd;
        let [x, y, z] = if swim {
            swim_velocity(
                &mi,
                hd,
                crate::pilot::swim_pitch_for_target(feet, target, true),
                SWIM_SPEEDS,
            )
        } else {
            let [x, y] = velocity(&mi, hd, speeds);
            [x, y, 0.]
        };
        phys.world.move_character(
            phys.player.as_mut().unwrap(),
            fnv_phys::CharacterInput {
                velocity: [x, y],
                vertical: z,
                jump: mi.jump,
                ..default()
            },
        );
    }
    panic!(
        "stalled {:?} toward {goal:?}",
        phys.player.as_ref().unwrap().feet
    );
}
#[test]
fn t153d_recheck_dynamic_surface_and_sealed_volume() {
    let grid = PathGrids::default();
    let nav = NavGraph::default();
    for (cell, id, axis, level) in [(860, 42, 0, -50.), (1004, 304, 1, 240.)] {
        let mut phys = scene();
        phys.reset(Active::Interior(cell));
        let from = Place {
            space: Space::Interior(cell),
            pos: [110., -100., level - 228.],
        };
        let mut goal = from;
        goal.pos[axis] += 320.;
        goal.pos[2] -= 64.;
        let eye = [from.pos[0], from.pos[1], from.pos[2] + 112.];
        phys.world
            .set_water(fnv_phys::WaterArea::Interior, Some(level));
        phys.player = Some(phys.world.add_character(0, default(), from.pos));
        phys.world.add_static_box(id, goal.pos, [18.; 3]);
        phys.world.update_queries();
        let solve = |p: &mut PhysState, target, params: &PathParams| {
            swim_use_path(
                p,
                &grid,
                &nav,
                from,
                goal,
                FormId(target),
                eye,
                None,
                params,
            )
        };
        let params = PathParams::default();
        assert!(solve(&mut phys, id + 1, &params).is_none());
        assert!(solve(
            &mut phys,
            id,
            &PathParams {
                max_expanded: 0,
                ..default()
            }
        )
        .is_none());
        assert!(solve(
            &mut phys,
            id,
            &PathParams {
                water: false,
                ..default()
            }
        )
        .is_none());
        let path = solve(&mut phys, id, &params).unwrap();
        let at = path.end().unwrap();
        assert_ne!(at, goal.pos);
        assert!(path.legs[0]
            .points
            .windows(2)
            .all(|p| swim(&mut phys, &grid, from.space, p[0], p[1])));
        let sees = |p: &mut PhysState| {
            swim_use_reached(
                p,
                &grid,
                Place { pos: at, ..from },
                goal,
                FormId(id),
                [at[0], at[1], at[2] + 112.],
                None,
            )
        };
        assert!(sees(&mut phys));
        let mut moved = goal.pos;
        moved[axis] += 300.;
        phys.world.add_static_box(id, moved, [18.; 3]);
        phys.world.update_queries();
        assert!(!sees(&mut phys));
        phys.world.add_static_box(id, goal.pos, [18.; 3]);
        let mut wall = goal.pos;
        wall[axis] -= 195.;
        let mut half = [10000.; 3];
        half[axis] = 10.;
        phys.world.add_static_box(id + 2, wall, half);
        phys.world.update_queries();
        assert!(solve(
            &mut phys,
            id,
            &PathParams {
                max_expanded: 128,
                ..default()
            }
        )
        .is_none());
        phys.world.set_water(fnv_phys::WaterArea::Interior, None);
        assert!(solve(&mut phys, id, &params).is_none());
    }
}

#[path = "t155a_tests.rs"]
mod t155a_tests;

#[path = "t157b_tests.rs"]
mod t157b_tests;
