use super::*;
use fnv_nav::{pathgrid::PathGrids, NavGraph};
#[test]
fn t74_installed_waterfront() {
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

    let pos = [21263., 45554., 308.];
    let mut phys = PhysState::default();
    phys.world =
        nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(Default::default()));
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
    phys.set_world(&play, 60);
    let ctx = nvf_play::phys::LoadCtx {
        d: &play,
        sim: &sim,
        data: Some(&assets),
    };
    // Load the exterior corridor and its immediate collision neighbours.
    for y in 10..=12 {
        for x in 2..=6 {
            phys.load(&ctx, nvf_play::phys::cells::PhysCell::Exterior(x, y));
        }
    }

    phys.world.update_queries();
    let space = Space::World(60);
    let goal = Place {
        space,
        pos: [14621., 46350., 296.],
    };
    let start = Place { space, pos };
    let params = fnv_nav::PathParams::default();
    let mut cache = crate::navmesh::OblivionRuntimeNavCache::default();

    let strict = grid.route(
        start,
        goal,
        &fnv_nav::PathParams {
            doors: false,
            ..params.clone()
        },
        &nav,
    );
    // Component rejection may prove disconnection before expanding any nodes.
    assert!(matches!(
        strict,
        Err(fnv_nav::PathError::Unreachable { .. })
    ));
    let raw = route(&grid, start, goal, &params, &nav).unwrap();
    assert_eq!(raw.legs[0].points.len(), 3);
    // The live walk already had a later door queued after leaving the first
    // interior. Keep it after inserting a round trip through the island exit.
    let indoor = Place {
        space: Space::Interior(217749),
        pos: [2335., 2083., 7003.],
    };
    let original = route(&grid, start, indoor, &params, &nav).unwrap();
    let mut queued = PlannedPortalQueue::default();
    queued.install_from_path(&original, false);
    let wanted = queued.next_step().unwrap();
    let (replanned, _) = route_for_mode_with_portal_queue(
        &mut queued,
        crate::nav::OblivionNavMode::Hybrid,
        &grid,
        start,
        indoor,
        &params,
        &nav,
        &mut phys,
        Some(&mut cache),
        &[],
        &mut None,
    )
    .unwrap();
    assert_eq!(replanned.legs.len(), 4, "{:?}", replanned.legs);
    assert_eq!(replanned.legs[2].door, Some(wanted.door));
    let exit = queued.next_step().unwrap();
    assert_eq!(Some(exit.door), replanned.legs[0].door);
    let mut refused = params.clone();
    refused.refused_doors.push(exit.door.door);
    assert!(route_for_mode(
        crate::nav::OblivionNavMode::Hybrid,
        &grid,
        start,
        goal,
        &refused,
        &nav,
        &mut phys,
        Some(&mut cache),
        &[]
    )
    .is_err());

    let mut queue = PlannedPortalQueue::default();
    let mut here = start;
    let mut interior = PhysState::default();
    interior.world =
        nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(Default::default()));
    let mut world = fnv_sim::World::new(sim.forms, sim.refs, Default::default());
    for leg in 0..3 {
        let current = match here.space {
            Space::World(_) => &mut phys,
            Space::Interior(id) => {
                interior.reset(nvf_play::phys::cells::Space::Interior(id));
                interior.load(&ctx, nvf_play::phys::cells::PhysCell::Interior(id));
                &mut interior
            }
        };
        if let Some(c) = current.player.take() {
            current.world.remove_character(c);
        }
        current.player = Some(current.world.add_character(0, Default::default(), here.pos));
        current.world.update_queries();
        let (path, _) = route_for_mode_with_portal_queue(
            &mut queue,
            crate::nav::OblivionNavMode::Hybrid,
            &grid,
            here,
            goal,
            &params,
            &nav,
            current,
            Some(&mut cache),
            &[],
            &mut None,
        )
        .unwrap();
        let door = path.legs[0].door;
        let end = door.and_then(|d| d.door_at).unwrap_or(goal.pos);
        assert!(path.legs[0]
            .points
            .windows(2)
            .all(|w| distance(w[0], w[1]) <= 1024.));
        // Only the first leg is live. Replan after each actual XTEL activation.
        walk(current, path, end);
        let Some(d) = door else {
            assert_eq!(here.space, space);
            assert_eq!(leg, 2);
            return;
        };
        let result = world
            .activate(fnv_sim::FormId::PLAYER_REF, fnv_sim::FormId(d.door))
            .unwrap();
        let fnv_sim::world::Outcome::Teleported { to_door, pos, .. } = result.outcome else {
            panic!("{result:?}")
        };
        assert_eq!(to_door.0, d.to_door);
        here = Place {
            space: queue.next_step().unwrap().to_space,
            pos,
        };
        queue.on_crossed(Some(d.door), here.space).unwrap();
    }
    panic!("did not reach target");
}
fn walk(phys: &mut PhysState, path: fnv_nav::Path, goal: [f32; 3]) {
    use nvf_play::player::{swim_velocity, velocity, MoveIntent, MoveSpeeds};
    let mut follower = fnv_nav::Follower::new(path);
    follower.arrive_radius = 28.;
    follower.goal_radius = 48.;
    let speeds = MoveSpeeds {
        walk: 86.,
        run: 180.,
    };
    let door = follower.path.legs[0].door;
    let mut last = [0.; 3];
    for tick in 0..6000 {
        let pc = phys.player.as_ref().unwrap();
        let feet = pc.feet;
        let swimming = pc.swimming;
        let gap = distance(feet, goal);
        let step = follower.steer(feet);
        if matches!(step, fnv_nav::Steer::Arrived | fnv_nav::Steer::Door(_)) {
            assert_eq!(door.is_some(), matches!(step, fnv_nav::Steer::Door(_)));
            assert!(
                gap <= 48.1 && (feet[2] - goal[2]).abs() <= 96.,
                "{feet:?} -> {goal:?}"
            );
            return;
        }
        let fnv_nav::Steer::Walk { dir, target, .. } = step else {
            panic!("unexpected {step:?} at {feet:?}")
        };
        if tick % 120 == 0 {
            assert!(
                distance(last, feet) > 1.,
                "stalled {feet:?} toward {target:?}"
            );
            last = feet;
        }
        let heading = dir[0].atan2(dir[1]);
        let pitch = swim_pitch_for_target(feet, if gap <= 512. { goal } else { target }, swimming);
        let mut intent = MoveIntent {
            forward: 1.,
            ..Default::default()
        };
        constrain_intent(phys, feet, heading, &mut intent);
        let [x, y, z] = if swimming {
            swim_velocity(&intent, heading, pitch, speeds)
        } else {
            let [x, y] = velocity(&intent, heading, speeds);
            [x, y, 0.]
        };
        phys.world.move_character(
            phys.player.as_mut().unwrap(),
            fnv_phys::CharacterInput {
                velocity: [x, y],
                vertical: z,
                ..Default::default()
            },
        );
    }
    panic!(
        "stalled at {:?} toward {goal:?}",
        phys.player.as_ref().unwrap().feet
    )
}

pub(super) fn course(id: u32, pts: &[[f32; 3]]) -> fnv_world::pathgrid::PathGrid {
    use fnv_world::pathgrid::{PathGrid, PathGridPoint};
    let adjacency: Vec<Vec<u16>> = (0..pts.len())
        .map(|i| {
            (0..pts.len())
                .filter(|j| i.abs_diff(*j) == 1)
                .map(|j| j as u16)
                .collect()
        })
        .collect();
    PathGrid {
        cell: id,
        form_id: id + 1,
        points: pts
            .iter()
            .enumerate()
            .map(|(i, &pos)| PathGridPoint {
                pos,
                connection_count: adjacency[i].len() as u8,
                auto_generated: false,
                enabled: true,
            })
            .collect(),
        adjacency,
        ref_links: vec![],
        inter_cell: vec![],
    }
}

#[test]
fn t74_hybrid_corners_and_false_exterior_joins() {
    use crate::nav::OblivionNavMode::Hybrid;
    for id in [1030, 0x1005600u32] {
        let space = Space::World(id);
        let mut phys = PhysState::default();
        phys.world = nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(
            Default::default(),
        ));
        assert!(phys
            .world
            .add_static_box(id + 2, [2100., 900., -8.], [2200., 1000., 8.]));
        phys.world.update_queries();
        let pts = [
            [100., 800., 0.],
            [600., 800., 0.],
            [600., 1500., 0.],
            [1400., 1500., 0.],
            [1700., 1100., 0.],
            [1700., 300., 0.],
            [2600., 300., 0.],
            [3100., 800., 0.],
            [3700., 800., 0.],
        ];
        let start = Place { space, pos: pts[0] };
        let end = Place {
            space,
            pos: *pts.last().unwrap(),
        };
        let connected = course(id, &pts);
        let direct = course(id, &[start.pos, end.pos]);
        let mut split = course(id, &[pts[0], pts[1], pts[7], pts[8]]);
        split.adjacency[1].retain(|&n| n == 0);
        split.adjacency[2].retain(|&n| n == 3);
        let plan = |pg: &fnv_world::pathgrid::PathGrid, ph: &mut PhysState| {
            let grids = PathGrids::assemble([(id, pg.clone())].into(), |_| Some(space));
            route_for_mode(
                Hybrid,
                &grids,
                start,
                end,
                &Default::default(),
                &NavGraph::default(),
                ph,
                None,
                &[],
            )
        };
        let npc = |pg: &fnv_world::pathgrid::PathGrid, ph: &mut PhysState| {
            crate::ai::plan_npc_route_with_mode(
                Hybrid,
                Some(pg),
                space,
                start.pos,
                end.pos,
                Some(ph),
                None,
                &[],
            )
            .0
        };
        let straight = course(
            id,
            &(0..=9)
                .map(|i| [100. + 400. * i as f32, 800., 0.])
                .collect::<Vec<_>>(),
        );
        assert!(plan(&straight, &mut phys).unwrap().0.legs[0].points.len() <= 6);
        assert!(npc(&direct, &mut phys).is_some());
        assert!(plan(&split, &mut phys).is_ok());
        phys.world
            .set_water(fnv_phys::WaterArea::Exterior(0, 0), Some(240.));
        assert!(plan(&split, &mut phys).is_err());
        assert!(npc(&direct, &mut phys).is_none());
        phys.world
            .set_water(fnv_phys::WaterArea::Exterior(0, 0), None);
        assert!(phys
            .world
            .add_static_box(id + 3, [1000., 600., 130.], [160., 600., 130.]));
        assert!(phys
            .world
            .add_static_box(id + 4, [2200., 1200., 130.], [160., 600., 130.]));
        phys.world.update_queries();
        for route in [
            plan(&connected, &mut phys).unwrap().0.legs.remove(0).points,
            npc(&connected, &mut phys).unwrap(),
        ] {
            assert!(route.len() > 3);
            assert!(route
                .windows(2)
                .all(|w| crate::steering::los_walkable_clear(&mut phys, w[0], w[1], &[])));
        }
        assert!(phys
            .world
            .add_static_box(id + 5, [2850., 900., 130.], [40., 1600., 130.]));
        phys.world.update_queries();
        assert!(plan(&split, &mut phys).is_err());
        assert!(npc(&direct, &mut phys).is_none());
        // Reject a lone barrier as well as the two-building course.
        let mut sealed = PhysState::default();
        sealed.world = nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(
            Default::default(),
        ));
        assert!(sealed
            .world
            .add_static_box(id + 6, [2000., 900., -8.], [2200., 1000., 8.]));
        assert!(sealed
            .world
            .add_static_box(id + 7, [1900., 900., 140.], [25., 1600., 140.]));
        sealed.world.update_queries();
        assert!(plan(&split, &mut sealed).is_err());
        assert!(npc(&direct, &mut sealed).is_none());
        let mut empty = PhysState::default();
        assert!(plan(&split, &mut empty).is_err());
        assert!(npc(&direct, &mut empty).is_none());

        // The package consumer used to append the direct destination again
        // when the Hybrid planner declined the island-to-island link.
        use crate::ai::{
            step_scripted_ai_with_world_nav, OblivionAiSystemState, OblivionNpcAiState,
        };
        let actor = fnv_sim::FormId(id + 9);
        let grids = PathGrids::assemble([(id, split)].into(), |_| Some(space));
        let mut state = OblivionAiSystemState {
            player_in_exterior: true,
            player_cell_id: id,
            player_space: Some(space),
            ..default()
        };
        state.loaded_exterior_cells.insert(id);
        state.npcs.insert(
            actor,
            OblivionNpcAiState {
                form_id: actor,
                cell_id: id,
                space: Some(space),
                pos: start.pos,
                current_package: Some(fnv_game::oblivion_systems::OblivionPackageType::Travel),
                package_target_cell: Some(id),
                package_target_pos: Some(end.pos),
                target_in_current_world: true,
                ..default()
            },
        );
        step_scripted_ai_with_world_nav(
            &mut state,
            0.05,
            |_| (false, false),
            Hybrid,
            space,
            Some(&grids),
            Some(&mut phys),
            None,
            |_| &[],
            |_| &[],
            |_| &[],
        );
        assert_eq!(state.npcs[&actor].pos, start.pos);
        assert!(state.npcs[&actor].path_waypoints.is_empty());
    }
}

#[test]
fn t74_overhanging_floor_cannot_certify_an_unloaded_cell() {
    use nvf_play::phys::cells::PhysCell;
    let mut phys = PhysState::default();
    phys.world =
        nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(Default::default()));
    assert!(phys
        .world
        .add_static_box(561, [6200., 900., -8.], [3500., 300., 8.]));
    phys.world.update_queries();
    let a = [3700., 900., 0.];
    let b = [8700., 900., 0.];
    phys.cells.insert(PhysCell::Exterior(0, 0), default());
    phys.cells.insert(PhysCell::Exterior(2, 0), default());
    let valid = |ph: &mut PhysState| {
        crate::steering::verified_exterior_links(Some(ph), a, &[b], b, &[], &[], None)
    };
    assert!(!valid(&mut phys));
    phys.cells.insert(PhysCell::Exterior(1, 0), default());
    assert!(valid(&mut phys));
    phys.world
        .set_water(fnv_phys::WaterArea::Exterior(1, 0), Some(250.));
    assert!(!valid(&mut phys));
}
