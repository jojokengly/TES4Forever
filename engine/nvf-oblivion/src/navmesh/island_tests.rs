use super::*;
use nvf_play::phys::PhysState;
#[test]
fn t88_installed() {
    let Ok(root) = std::env::var("NVF_OBLIVION_DATA") else {
        return;
    };
    let data = std::path::Path::new(&root).join("Data");
    let schemas = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    nvf_assets::data::set_oblivion_game(true);
    let plugins = Box::leak(Box::new([fnv_esm::Plugin::open(
        &data.join("Oblivion.esm"),
    )
    .unwrap()]));
    let lo = Box::leak(Box::new(fnv_esm::LoadOrder::new(plugins).unwrap()));
    let schema = Box::leak(Box::new(
        fnv_esm::Schema::load_dir(schemas.join("oblivion")).unwrap(),
    ));
    let index = Box::leak(Box::new(fnv_world::WorldIndex::build(lo, schema)));
    let assets = nvf_assets::data::GameData::open_for_plugins(
        &data,
        &["Oblivion.esm"],
        &schemas.join("nif"),
    )
    .unwrap();
    let mut nav = NavGraph::default();
    let grid = PathGrids::load(lo, schema, index, &mut nav);
    let sim = nvf_play::sim::SimState::new_with_mod_roots(lo, schema, index, &[]);

    let cell = 139912;
    let space = Space::Interior(cell);
    let start = Place {
        space,
        pos: [3195.9744, 3221.642, -766.4452],
    };
    let pl = |pos| Place { space, pos };
    let door = sim.refs.get(fnv_sim::FormId(0x17753)).unwrap();
    let mut phys = PhysState::default();
    phys.world =
        nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(Default::default()));
    let play = nvf_play::PlayData {
        lo,
        schema,
        index,
        world: 60,
        interior: Some(cell),
        eye: start.pos,
        heading_deg: 0.,
        pitch_deg: 0.,
        auto_walk: 0.,
        start_at_cell_spot: false,
        packages: false,
    };
    phys.reset(nvf_play::phys::cells::Space::Interior(cell));
    phys.load(
        &nvf_play::phys::LoadCtx {
            d: &play,
            sim: &sim,
            data: Some(&assets),
        },
        nvf_play::phys::cells::PhysCell::Interior(cell),
    );
    phys.world.update_queries();
    let raw = fnv_world::pathgrid::PathGrid::from_load_order(lo);
    let pg = &raw[&cell];
    phys.player = Some(phys.world.add_character(0, Default::default(), start.pos));
    let mut cache = OblivionRuntimeNavCache::default();
    let mut script = nvf_play::script::ScriptState::over_plugins(plugins);
    let game = &mut script.rt.as_mut().unwrap().game;
    // The actor changes cells during play. Replay the logged live pose,
    // not its initial placement in the master.
    assert!(sim.refs.get(fnv_sim::FormId(0x32a18)).is_some());
    let actor = pl([1561.0858, 4430.4834, -864.0388]);
    let gate = pl(door.pos);
    assert!(door.teleport.is_none() && game.ref_script(door.id).is_none());
    let lock = game.world.lock_of(door.id).unwrap();
    assert!(lock.locked && lock.level == 100 && lock.key.is_none());
    let params = PathParams::default();
    let route =
        |phys: &mut PhysState, cache: &mut OblivionRuntimeNavCache, goal, allowed: &[u32]| {
            crate::pilot::route_for_mode(
                crate::nav::OblivionNavMode::Hybrid,
                &grid,
                start,
                goal,
                &params,
                &nav,
                phys,
                Some(cache),
                allowed,
            )
            .map(|(path, _)| path.legs.into_iter().next().unwrap().points)
        };
    for goal in [gate, actor] {
        assert!(pg
            .shortest_path_indices(
                pg.nearest_point(start.pos).unwrap(),
                pg.nearest_point(goal.pos).unwrap()
            )
            .is_none());
        assert!(matches!(
            crate::pilot::route(&grid, start, goal, &params, &nav),
            Err(PathError::Unreachable { expanded: 23 })
        ));
    }
    let allowed = crate::pilot::collect_openable_doors(game, &phys);
    assert!(!allowed.contains(&door.id.0));
    assert!(route(&mut phys, &mut cache, gate, &allowed).is_err());
    let path = route(&mut phys, &mut cache, actor, &allowed).unwrap();
    assert_eq!(path.last(), Some(&actor.pos));
    // Counterfactual authorization in this isolated world, never a production unlock.
    game.world.unlock(door.id).unwrap();
    let allowed = crate::pilot::collect_openable_doors(game, &phys);
    assert!(allowed.contains(&door.id.0));
    let approach = route(&mut phys, &mut cache, gate, &allowed).unwrap();
    let end = *approach.last().unwrap();
    assert!((end[0] - gate.pos[0]).hypot(end[1] - gate.pos[1]) < 48.);
    assert!(crate::steering::interaction_clear(
        &mut phys,
        end,
        gate.pos,
        Some(door.id)
    ));
    for points in [&path, &approach] {
        assert_eq!(
            points
                .windows(2)
                .filter(|w| w[0][2] - w[1][2] > 100.
                    && (w[0][0] - w[1][0]).hypot(w[0][1] - w[1][1]) < 100.)
                .count(),
            2
        );
    }
    game.world
        .activate(fnv_sim::FormId::PLAYER_REF, door.id)
        .unwrap();
    assert!(game.world.peek(door.id).unwrap().open);
    // During animation the live pose system removes keyframed collision.
    phys.world.set_ref_keyframed_solid(door.id.0, false);
    phys.doors.get_mut(&door.id.0).unwrap().solid = Some(false);
    phys.world.update_queries();
    let opened = route(&mut phys, &mut cache, gate, &[]).unwrap();
    walk(&mut phys, &opened);
    phys.world.set_ref_keyframed_solid(door.id.0, true);
    phys.doors.get_mut(&door.id.0).unwrap().solid = Some(true);
    phys.world.update_queries();
    game.world.lock(door.id, Some(lock.level)).unwrap();
    let refused = crate::pilot::collect_openable_doors(game, &phys);
    assert!(route(&mut phys, &mut cache, gate, &refused).is_err());
    let player = phys.player.take().unwrap();
    phys.world.remove_character(player);
    phys.player = Some(phys.world.add_character(0, Default::default(), start.pos));
    walk(&mut phys, &path);
    phys.world
        .place_character(phys.player.as_mut().unwrap(), start.pos);
    live_walk(&mut phys, space, path.clone());
    for (at, end) in [
        ([2445., 3917., -565.], [1560., 5341., -946.]),
        ([2440., 3921., -565.], [1560., 4391., -864.]),
    ] {
        let c = phys.player.take().unwrap();
        phys.world.remove_character(c);
        phys.player = Some(phys.world.add_character(0, default(), at));
        let (p, _) = crate::pilot::route_for_mode(
            crate::nav::OblivionNavMode::Hybrid,
            &grid,
            pl(at),
            pl(end),
            &params,
            &nav,
            &mut phys,
            Some(&mut cache),
            &refused,
        )
        .unwrap();

        live_walk(&mut phys, space, p.legs[0].points.clone());
    }
}
fn fixture(
    id: u32,
    high: f32,
    gap: f32,
    barrier: bool,
) -> (
    PhysState,
    PathGrids,
    fnv_world::pathgrid::PathGrid,
    Place,
    Place,
) {
    use fnv_world::pathgrid::{PathGrid, PathGridPoint};
    let space = Space::Interior(id);
    let pos = |x, z| [x, 80., z];
    let start = Place {
        space,
        pos: pos(-280., high),
    };
    let goal = Place {
        space,
        pos: pos(280., 0.),
    };
    let raw = PathGrid {
        cell: id,
        form_id: id + 1,
        points: [start.pos, pos(-240., high), pos(240., 0.), goal.pos]
            .into_iter()
            .map(|pos| PathGridPoint {
                pos,
                enabled: true,
                connection_count: 1,
                auto_generated: false,
            })
            .collect(),
        adjacency: vec![vec![1], vec![0], vec![3], vec![2]],
        ref_links: vec![],
        inter_cell: vec![],
    };
    let grid = PathGrids::assemble([(id, raw.clone())].into(), |_| Some(space));
    let mut phys = PhysState::default();
    phys.world =
        nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(Default::default()));
    phys.reset(nvf_play::phys::cells::Space::Interior(id));
    assert!(phys.world.add_static_box(
        id + 2,
        [-160. - gap * 0.5, 80., high - 12.],
        [160., 140., 12.]
    ));
    assert!(phys
        .world
        .add_static_box(id + 3, [160. + gap * 0.5, 80., -12.], [160., 140., 12.]));
    if barrier {
        assert!(phys
            .world
            .add_static_box(id + 4, [0., 80., 100.], [5., 160., 260.]));
    }
    phys.player = Some(phys.world.add_character(0, Default::default(), start.pos));
    phys.world.update_queries();
    (phys, grid, raw, start, goal)
}

#[test]
fn t88_hybrid_islands() {
    use crate::nav::OblivionNavMode::Hybrid;
    for (id, high, gap, wall, ok) in [
        (901, 0., 0., false, true),
        (1400, 0., 0., true, false),
        (0x01001200, 120., 0., false, true),
        (3400, 120., 32., false, false),
        (4590, 120., 0., true, false),
        (6040, 400., 0., false, false),
    ] {
        let (mut phys, grid, raw, start, goal) = fixture(id, high, gap, wall);
        let nav = NavGraph::default();
        let params = PathParams::default();
        assert!(raw.shortest_path_indices(0, 3).is_none());
        assert!(grid.local_approach(start, goal, &params, &nav).is_err());
        let mut cache = OblivionRuntimeNavCache::default();
        let res = crate::pilot::route_for_mode(
            Hybrid,
            &grid,
            start,
            goal,
            &params,
            &nav,
            &mut phys,
            Some(&mut cache),
            &[],
        );
        assert_eq!(res.is_ok(), ok, "{id} {res:?}");
        let (npc, _) = crate::ai::plan_npc_route_with_mode(
            Hybrid,
            Some(&raw),
            start.space,
            start.pos,
            goal.pos,
            Some(&mut phys),
            Some(&mut cache),
            &[],
        );
        assert_eq!(npc.is_some(), ok && high == 0., "{id} {npc:?}");
        if high > 0. {
            assert!(crate::pilot::route_for_mode(
                Hybrid,
                &grid,
                goal,
                start,
                &params,
                &nav,
                &mut phys,
                Some(&mut cache),
                &[]
            )
            .is_err());
        }
    }
}

#[test]
fn t88_island_door_policy() {
    let (mut phys, _grid, _, from, to) = fixture(9721, 120., 0., false);
    let mut cache = OblivionRuntimeNavCache::default();
    let door = DoorPortalVolume {
        door_ref: 9821,
        pos: [0., 80., 60.],
        radius: 160.,
        half_height: 128.,
    };
    cache.set_space_door_volumes(from.space, vec![door]);
    for allowed in [false, true, false] {
        let keys = [door.door_ref];
        let result = cache.route_in_space_in_subspaces(
            from.space,
            from.pos,
            to.pos,
            &mut phys,
            if allowed { &keys } else { &[] },
            12000,
            &[],
        );
        assert_eq!(result.is_ok(), allowed, "{result:?}");
    }
}
fn walk(phys: &mut PhysState, points: &[[f32; 3]]) {
    for &dest in points.iter().skip(1) {
        for _ in 0..900 {
            let c = phys.player.as_ref().unwrap();
            let [x, y, z] = c.feet;
            let (dx, dy) = (dest[0] - x, dest[1] - y);
            let gap = dx.hypot(dy);
            if gap < 7. && (z - dest[2]).abs() < 36. && c.grounded {
                break;
            }
            let intent = nvf_play::player::MoveIntent {
                forward: if gap < 5. { 0. } else { 1. },
                ..default()
            };
            phys.world.move_character(
                phys.player.as_mut().unwrap(),
                fnv_phys::CharacterInput {
                    velocity: nvf_play::player::velocity(
                        &intent,
                        dx.atan2(dy),
                        nvf_play::player::MoveSpeeds {
                            walk: 86.,
                            run: 150.,
                        },
                    ),
                    ..default()
                },
            );
        }
        let at = phys.player.as_ref().unwrap().feet;
        assert!(
            (at[0] - dest[0]).hypot(at[1] - dest[1]) < 8. && (at[2] - dest[2]).abs() < 36.,
            "{at:?} -> {dest:?}"
        );
    }
}

#[test]
fn t88_package_requires_permission() {
    use crate::ai::{step_scripted_ai_with_world_nav, OblivionAiSystemState, OblivionNpcAiState};
    for patch in [false, true] {
        let (actor, package, allow_falls) =
            crate::same_cell_door_drop_tests::island_travel_policy(patch);
        assert_ne!(allow_falls, patch);
        let (mut phys, grid, raw, start, goal) = fixture(7701, 120., 0., false);
        let cell = raw.cell;
        let mut state = OblivionAiSystemState {
            player_cell_id: cell,
            player_space: Some(start.space),
            ..default()
        };
        state.pathgrids.insert(cell, raw);
        state.npcs.insert(
            actor,
            OblivionNpcAiState {
                form_id: actor,
                cell_id: cell,
                space: Some(start.space),
                pos: start.pos,
                authoritative_package_id: Some(package),
                current_package: Some(fnv_game::oblivion_systems::OblivionPackageType::Travel),
                package_target_cell: Some(cell),
                target_in_current_world: true,
                package_target_pos: Some(goal.pos),
                move_speed: 120.,
                allow_falls,
                ..default()
            },
        );
        let mut cache = OblivionRuntimeNavCache::default();
        let mut active = false;
        for _ in 0..360 {
            step_scripted_ai_with_world_nav(
                &mut state,
                1. / 30.,
                |_| (false, false),
                crate::nav::OblivionNavMode::Hybrid,
                start.space,
                Some(&grid),
                Some(&mut phys),
                Some(&mut cache),
                |_| &[],
                |_| &[],
                |_| &[],
            );
            let n = &state.npcs[&actor];
            active |= n.active_drop.is_some();
            if !allow_falls && n.path_waypoints.is_empty() {
                break;
            }
        }
        let n = &state.npcs[&actor];
        assert_eq!(
            active, allow_falls,
            "{:?} {:?} {:?}",
            n.pos, n.path_waypoints, n.planned_drops
        );
        if allow_falls {
            assert!(
                Vec3::from(n.pos).distance(goal.pos.into()) <= 48.,
                "{:?} {:?}",
                n.pos,
                n.path_waypoints
            );
        } else {
            assert!(n.pos[0] < 0. && n.pos[2] > 100.);
        }
    }
}

#[test]
fn t88_live_blocker_and_missing_support() {
    let (mut phys, _, _, from, to) = fixture(4500, 120., 0., false);
    let mut cache = OblivionRuntimeNavCache::default();
    let query = |cache: &mut OblivionRuntimeNavCache, phys: &mut PhysState| {
        cache.route_in_space_in_subspaces(from.space, from.pos, to.pos, phys, &[], 12000, &[])
    };
    let route = query(&mut cache, &mut phys).unwrap();
    assert_eq!(route.descents.len(), 1);
    let edge = route.descents[0];
    assert!(route.points.windows(2).any(|w| w == [edge.0, edge.1]));
    // Change collision without a cache invalidation. Previously accepted
    // drops must not be shared as permanent edges.
    assert!(phys
        .world
        .add_static_box(4510, [0., 80., 140.], [2., 240., 140.]));
    phys.world.update_queries();
    assert!(query(&mut cache, &mut phys).is_err());
    let mut empty = PhysState::default();
    assert!(query(&mut cache, &mut empty).is_err());
}

#[test]
fn t112_cistern() {
    let Ok(root) = std::env::var("NVF_OBLIVION_DATA") else {
        return;
    };
    let data = std::path::Path::new(&root).join("Data");
    let schemas = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    nvf_assets::data::set_oblivion_game(true);
    let plugins = Box::leak(Box::new([fnv_esm::Plugin::open(
        &data.join("Oblivion.esm"),
    )
    .unwrap()]));
    let lo = Box::leak(Box::new(fnv_esm::LoadOrder::new(plugins).unwrap()));
    let schema = Box::leak(Box::new(
        fnv_esm::Schema::load_dir(schemas.join("oblivion")).unwrap(),
    ));
    let index = Box::leak(Box::new(fnv_world::WorldIndex::build(lo, schema)));
    let assets = nvf_assets::data::GameData::open_for_plugins(
        &data,
        &["Oblivion.esm"],
        &schemas.join("nif"),
    )
    .unwrap();
    let mut nav = NavGraph::default();
    let grid = PathGrids::load(lo, schema, index, &mut nav);
    let sim = nvf_play::sim::SimState::new_with_mod_roots(lo, schema, index, &[]);

    for (cell, orig, id) in [
        (217769, [-6767.32, -3907.39, -12.72], 0x53fb5),
        (606191, [-2527.46, 2853.59, 6526.75], 0x6ba14),
    ] {
        let space = Space::Interior(cell);
        let start = Place { space, pos: orig };
        let mut phys = PhysState::default();
        phys.world = nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(
            Default::default(),
        ));
        let play = nvf_play::PlayData {
            lo,
            schema,
            index,
            world: 60,
            interior: Some(cell),
            eye: start.pos,
            heading_deg: 0.,
            pitch_deg: 0.,
            auto_walk: 0.,
            start_at_cell_spot: false,
            packages: false,
        };
        phys.reset(nvf_play::phys::cells::Space::Interior(cell));
        phys.load(
            &nvf_play::phys::LoadCtx {
                d: &play,
                sim: &sim,
                data: Some(&assets),
            },
            nvf_play::phys::cells::PhysCell::Interior(cell),
        );
        phys.world.update_queries();
        phys.player = Some(phys.world.add_character(0, Default::default(), start.pos));
        let mut cache = OblivionRuntimeNavCache::default();

        let door = sim.refs.get(fnv_sim::FormId(id)).unwrap();
        let end = door.pos;
        let reverse = sim
            .refs
            .get(door.teleport.unwrap().door)
            .unwrap()
            .teleport
            .unwrap()
            .pos;
        if cell == 217769 {
            use fnv_sim::FormId;
            let mut script = nvf_play::script::ScriptState::over_plugins(plugins);
            let g = &mut script.rt.as_mut().unwrap().game;
            let key = g.world.lock_of(door.id).unwrap().key.unwrap();
            assert_eq!(key, FormId(0x6b396));
            let goal = Place { space, pos: end };
            for keyed in [false, true] {
                if keyed {
                    g.world.add_item(FormId::PLAYER_REF, key, 1).unwrap();
                }
                let mut params = PathParams {
                    opens_doors: true,
                    ..default()
                };
                crate::pilot::exclude_unusable_oblivion_doors(
                    &grid,
                    &nav,
                    g,
                    start,
                    goal,
                    &[],
                    &mut params,
                );
                let allowed = crate::pilot::collect_openable_doors(g, &phys);
                let route = crate::pilot::route_for_mode(
                    crate::nav::OblivionNavMode::Hybrid,
                    &grid,
                    start,
                    goal,
                    &params,
                    &nav,
                    &mut phys,
                    Some(&mut cache),
                    &allowed,
                );
                assert_eq!(params.refused_doors.contains(&id), !keyed);
                if keyed {
                    assert!(route.is_ok());
                } else {
                    assert!(matches!(route, Err(crate::pilot::RouteFailure::Blocked { reason: "refused crossing", .. })));
                }
            }
        }
        if cell == 606191 {
            let exit = door.teleport.unwrap();
            let landing = sim.refs.get(exit.door).unwrap();
            let outside = Space::Interior(landing.cell.unwrap().0);
            for pos in [orig, [-2527., 2854., 6404.], [-2533., 2844., 6411.]] {
                let c = phys.player.take().unwrap();
                phys.world.remove_character(c);
                phys.player = Some(phys.world.add_character(0, default(), pos));
                let (route, _) = crate::pilot::route_for_mode(
                    crate::nav::OblivionNavMode::Hybrid,
                    &grid,
                    Place { space, pos },
                    Place {
                        space: outside,
                        pos: exit.pos,
                    },
                    &PathParams {
                        opens_doors: true,
                        ..default()
                    },
                    &nav,
                    &mut phys,
                    Some(&mut cache),
                    &[],
                )
                .unwrap();
                assert_eq!(route.legs[0].door.unwrap().door, id);
                follow(&mut phys, route);
                let at = phys.player.as_ref().unwrap().feet;
                assert!((at[0] - end[0]).hypot(at[1] - end[1]) <= 48.);
                assert!((at[2] - reverse[2]).abs() < 34.);
            }
        }
    }
}

fn live_walk(phys: &mut PhysState, space: Space, points: Vec<[f32; 3]>) {
    follow(
        phys,
        fnv_nav::Path {
            legs: vec![Leg {
                space,
                points,
                door: None,
                door_stops: vec![],
                hops: vec![],
                corridor: vec![],
            }],
            length: 0.,
            expanded: 0,
            start_snap: 0.,
            goal_snap: 0.,
        },
    );
}
pub(crate) fn follow(phys: &mut PhysState, path: fnv_nav::Path) {
    follow_to(phys, path, 30.);
}
pub(super) fn follow_to(phys: &mut PhysState, path: fnv_nav::Path, reach: f32) {
    use nvf_play::player::*;
    let goal = *path.legs[0].points.last().unwrap();
    let mut f = fnv_nav::Follower::new(path);
    f.arrive_radius = 28.;
    f.goal_radius = 28.;
    let mut avoid = crate::steering::AvoidState::default();
    // Allow long installed routes the same 150 units/s plus turns.
    let ticks = (f.path.length as usize).clamp(3600, 7200);
    for _ in 0..ticks {
        let c = phys.player.as_ref().unwrap();
        let feet = c.feet;
        let swim = c.swimming;
        if (feet[0] - goal[0]).hypot(feet[1] - goal[1]) < reach && (feet[2] - goal[2]).abs() < 40. {
            return;
        }
        prepare_climb(&mut f);
        let (dir, target) = match f.steer(feet) {
            fnv_nav::Steer::Walk { dir, target, .. } => (dir, target),
            fnv_nav::Steer::Door(_) if f.path.legs[0].door.is_some() => return,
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
fn t112_descent_rechecks_support_direction_and_walls() {
    for (id, high, gap, wall, ok) in [
        (1200, 170., 0., false, true),
        (0x2001034, 170., 0., false, true),
        (3000, 170., 32., false, false),
        (4100, 170., 0., true, false),
        (5800, 300., 0., false, false),
    ] {
        let (mut phys, _, _, _, _) = fixture(id, high, gap, wall);
        let feet = [-30., 80., high + 0.5];
        let c = phys.player.as_mut().unwrap();
        phys.world.place_character(c, feet);
        phys.world.move_character(c, default());
        assert!(c.grounded);
        let target = [60., 80., 0.];
        assert_eq!(
            descent_along_route(&mut phys, feet, std::f32::consts::FRAC_PI_2, target, &[]),
            ok
        );
        assert!(!descent_along_route(&mut phys, feet, 0., target, &[]));
    }
}

#[test]
fn t112_wet_exit_requires_clearance_water_and_dry_support() {
    for id in [8100, 0x03001800] {
        let mut phys = PhysState::default();
        phys.world =
            nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(default()));
        phys.reset(nvf_play::phys::cells::Space::Interior(id));
        let from = [0., 0., -104.];
        let to = [110., 0., 8.];
        phys.player = Some(phys.world.add_character(0, default(), from));
        phys.world
            .set_water(fnv_phys::WaterArea::Interior, Some(0.));
        phys.world.update_queries();
        phys.world
            .move_character(phys.player.as_mut().unwrap(), default());
        assert!(phys.player.as_ref().unwrap().swimming);
        let exit = |phys: &mut PhysState| crate::steering::swim_exit(phys, from, to);
        assert_eq!(exit(&mut phys), None);
        assert!(phys
            .world
            .add_static_box(id + 1, [110., 0., 0.], [42., 100., 8.]));
        phys.world.update_queries();
        assert_eq!(exit(&mut phys), Some(true));
        assert!(phys
            .world
            .add_static_box(id + 2, [50., 0., 0.], [3., 100., 220.]));
        phys.world.update_queries();
        assert_eq!(exit(&mut phys), None);
        phys.world.set_water(fnv_phys::WaterArea::Interior, None);
        assert_eq!(exit(&mut phys), None);
    }
}
