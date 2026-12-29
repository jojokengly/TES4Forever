use super::*;
use nvf_play::phys::PhysState;
#[test]
fn t65_installed_vertical() {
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
    let mut sim = nvf_play::sim::SimState::new_with_mod_roots(lo, schema, index, &[]);

    let pos = [-48082.1, 84256.5, 10675.];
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

    let raw = fnv_world::pathgrid::PathGrid::from_load_order(lo);
    let space = Space::Interior(155737);
    let start = Place {
        space,
        pos: [96.09, 931.10, 527.13],
    };
    let goal = Place {
        space,
        pos: sim.refs.get(fnv_sim::FormId(0x348e0)).unwrap().pos,
    };
    let params = PathParams::default();
    assert!(matches!(
        grid.local_approach(start, goal, &params, &nav),
        Err(PathError::Unreachable { expanded: 6 })
    ));
    let path = crate::pilot::route(&grid, start, goal, &params, &nav).unwrap();
    assert_eq!(path.legs.len(), 2);
    let edge = path.legs[0].door.unwrap();
    assert_eq!((edge.door, edge.to_door), (0x27854, 0x277ec));
    assert_eq!(path.legs[1].points[0], edge.arrival);
    assert_eq!(path.legs[1].points.last(), Some(&goal.pos));
    assert!(edge.arrival[2] < goal.pos[2]);
    let mut queue = crate::pilot::PlannedPortalQueue::default();
    queue.install_from_path(&path, true);
    let activated = sim
        .world
        .activate(fnv_sim::FormId::PLAYER_REF, fnv_sim::FormId(edge.door))
        .unwrap();
    assert!(
        queue.local_transfer(space, edge.door, &activated.outcome),
        "{activated:?}"
    );
    let ctx = nvf_play::phys::LoadCtx {
        d: &play,
        sim: &sim,
        data: Some(&assets),
    };
    let pg = raw.values().find(|p| p.form_id == 0x5dc73).unwrap();
    let wp = pg.points[73].pos;
    phys.load(&ctx, nvf_play::phys::cells::PhysCell::Exterior(-12, 20));
    phys.world.update_queries();
    let actor = sim.refs.get(fnv_sim::FormId(0x28be4)).unwrap();
    let mut npc = crate::ai::OblivionNpcAiState {
        form_id: fnv_sim::FormId(0x28be4),
        cell_id: actor.cell.unwrap().0,
        current_package: Some(fnv_game::oblivion_systems::OblivionPackageType::Travel),
        pos,
        path_waypoints: vec![wp, sim.refs.get(fnv_sim::FormId(0x28be5)).unwrap().pos],
        ..Default::default()
    };
    for _ in 0..5 {
        tick(&mut npc, &mut phys, 60);
    }
    assert_eq!(npc.waypoint_idx, 1);
    assert!(npc.pos[0] > pos[0] + 15. && !npc.last_step_rejected);
}

fn tick(npc: &mut crate::ai::OblivionNpcAiState, phys: &mut PhysState, world: u32) {
    let prev = npc.pos;
    crate::ai::step_along_waypoints(
        &mut npc.pos,
        &npc.path_waypoints,
        &mut npc.waypoint_idx,
        150.,
        0.04,
        32.,
    );
    crate::ai::apply_npc_live_steering_with_doors(
        crate::nav::OblivionNavMode::ClassicPgrd,
        npc,
        prev,
        0.04,
        phys,
        &[],
        &[],
        &[],
        0.,
        None,
        Space::World(world),
        &[],
    );
}

#[test]
fn t65_grounded_classic_points_respect_solid_levels() {
    for (rise, slab, terrain) in [
        (40., false, true),
        (100., false, true),
        (97., true, true),
        (300., true, true),
        (97., false, false),
    ] {
        let mut phys = PhysState::default();
        phys.world = nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(
            Default::default(),
        ));
        if terrain {
            phys.world.add_terrain((0, 0), &vec![0.; 33 * 33]);
        }
        if slab {
            assert!(phys
                .world
                .add_static_box(21, [900., 900., rise - 6.], [200., 200., 6.]));
        }
        phys.world.update_queries();
        let pos = [900., 900., 0.];
        let mut npc = crate::ai::OblivionNpcAiState {
            pos,
            path_waypoints: vec![[900.5, 900., rise], [1080., 900., 0.]],
            ..Default::default()
        };
        tick(&mut npc, &mut phys, 782);
        if slab || !terrain {
            assert_eq!(npc.waypoint_idx, 0);
            npc.pos = pos;
            npc.path_waypoints[0][0] = pos[0];
            for _ in 0..20 {
                tick(&mut npc, &mut phys, 782);
                assert_eq!(npc.pos, pos);
                assert_eq!(npc.waypoint_idx, 0);
            }
        } else {
            for _ in 0..40 {
                if npc.waypoint_idx == 2 {
                    break;
                }
                tick(&mut npc, &mut phys, 782);
            }
            assert_eq!(npc.waypoint_idx, 2);
            assert!(npc.pos[0] > 1040. && npc.pos[2].abs() < 3.);
        }
    }
}

#[test]
fn t65_disconnected_floors_require_an_allowed_local_transfer() {
    use fnv_world::pathgrid::{PathGrid, PathGridPoint};
    for (id, isolated) in [(3000, false), (0x0100_1200u32, true)] {
        let space = Space::Interior(id);
        let at = |x, z| Place {
            space,
            pos: [x, 90., z],
        };
        let (start, upper, lower, goal) = (at(0., 510.), at(200., 510.), at(200., 0.), at(0., 0.));
        let raw = PathGrid {
            cell: id,
            form_id: id + 1,
            points: [start, upper, lower, goal]
                .into_iter()
                .map(|p| PathGridPoint {
                    pos: p.pos,
                    enabled: true,
                    connection_count: 1,
                    auto_generated: false,
                })
                .collect(),
            adjacency: vec![vec![1], vec![0], vec![3], vec![2]],
            ref_links: vec![],
            inter_cell: vec![],
        };
        let mut grid = PathGrids::assemble([(id, raw)].into(), |_| Some(space));
        if isolated {
            grid.add_subspace(fnv_nav::pathgrid::SubSpaceVolume::from_placement(
                id + 10,
                space,
                lower.pos,
                [800., 800., 220.],
                [0.; 3],
                1.,
            ));
        }
        let mut nav = NavGraph::default();
        let mut params = PathParams::default();
        let route = |grid: &PathGrids, nav: &NavGraph, params: &PathParams| {
            crate::pilot::route(grid, start, goal, params, nav)
        };
        assert!(route(&grid, &nav, &params).is_err());
        let door = id + 2;
        grid.connect(
            upper,
            lower,
            DoorEdge {
                door,
                to_door: id + 3,
                door_at: Some(upper.pos),
                arrival: lower.pos,
                arrival_heading: 0.,
                to: 0,
            },
        );
        nav.disabled_doors.insert(door);
        assert!(route(&grid, &nav, &params).is_err());
        nav.disabled_doors.remove(&door);
        nav.door_locks.insert(
            door,
            fnv_nav::graph::DoorLock {
                level: 80,
                key: Some(id + 4),
            },
        );
        assert!(route(&grid, &nav, &params).is_err());
        params.keys.push(id + 4);
        let mut queue = crate::pilot::PlannedPortalQueue::default();
        let mut phys = PhysState::default();
        let (path, _) = crate::pilot::route_for_mode_with_portal_queue(
            &mut queue,
            crate::nav::OblivionNavMode::ClassicPgrd,
            &grid,
            start,
            goal,
            &params,
            &nav,
            &mut phys,
            None,
            &[],
            &mut None,
        )
        .unwrap();
        assert_eq!(path.legs.len(), 2);
        let teleport = fnv_sim::world::Outcome::Teleported {
            to_door: fnv_sim::FormId(id + 3),
            cell: Some(fnv_sim::FormId(id)),
            pos: lower.pos,
            rot: [0.; 3],
        };
        assert!(queue.local_transfer(space, door, &teleport));
        assert!(!queue.local_transfer(space, door, &fnv_sim::world::Outcome::Activated));
        assert!(!queue.local_transfer(space, door + 1, &teleport));
        queue.on_crossed(Some(door), space).unwrap();
        assert!(queue.next_step().is_none());
        params.refused_doors.push(door);
        assert!(route(&grid, &nav, &params).is_err());
    }
}

#[test]
fn t122_installed_overhead_wander() {
    overhead_wander(false);
}

#[test]
fn t129_streamed_overhead_wander() {
    overhead_wander(true);
}

fn overhead_wander(streamed: bool) {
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

    let pos = [34427.1, 68001.2, 3520.3];
    let mut phys = PhysState::default();
    phys.world =
        nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(Default::default()));
    let play = nvf_play::PlayData {
        lo,
        schema,
        index,
        world: 0x2c108,
        interior: None,
        eye: pos,
        heading_deg: 0.,
        pitch_deg: 0.,
        auto_walk: 0.,
        start_at_cell_spot: false,
        packages: false,
    };
    phys.set_world(&play, play.world);

    use crate::ai::*;
    use fnv_sim::FormId;
    let cell = 0x1bd20;
    let raw = fnv_world::pathgrid::PathGrid::from_load_order(lo);
    let pg = &raw[&cell];
    let wp = pg.points[27].pos;
    let ctx = nvf_play::phys::LoadCtx {
        d: &play,
        sim: &sim,
        data: Some(&assets),
    };
    let player = if streamed { [28513., 70765., 3657.] } else { [34409., 68049., 3585.] };
    for (x, y) in nvf_play::phys::cells::wanted(fnv_world::cell_of(player[0], player[1])) {
        phys.load(&ctx, nvf_play::phys::cells::PhysCell::Exterior(x, y));
    }
    assert_eq!(phys.ready_at(pos), !streamed);
    if streamed {
        phys.player = Some(phys.world.add_character(0, default(), player));
    }
    phys.world.oblivion_materials = true;
    phys.world.update_queries();
    let id = FormId(0x26d9e);
    let space = Space::World(play.world);
    let mut failed = 0;
    for height in [128., 96., 94., 87., 72.] {
        phys.actor_heights.insert(id.0, height);
        let mut ai = OblivionAiSystemState {
            player_cell_id: cell,
            player_space: Some(space),
            player_in_exterior: true,
            player_pos: player,
            ..default()
        };
        ai.loaded_exterior_cells.insert(cell);
        ai.pathgrids.insert(cell, pg.clone());
        let mut waypoints = vec![wp];
        waypoints.extend(
            pg.adjacency[27]
                .iter()
                .take(5)
                .map(|&j| pg.points[j as usize].pos),
        );
        ai.npcs.insert(
            id,
            OblivionNpcAiState {
                form_id: id,
                cell_id: cell,
                space: Some(space),
                pos,
                current_package: Some(fnv_game::oblivion_systems::OblivionPackageType::Wander),
                authoritative_package_id: Some(FormId(0x26dc0)),
                package_target_ref: Some(FormId(0x26da6)),
                package_target_pos: Some([35090., 66985., 3657.]),
                package_target_cell: Some(cell),
                move_speed: 140.,
                path_waypoints: waypoints,
                ..default()
            },
        );
        for _ in 0..if streamed { 600 } else { 8 } {
            if streamed {
                phys.stream(&ctx, player, 4);
                phys.world.update_queries();
                std::thread::sleep(std::time::Duration::from_millis(3));
            }
            step_scripted_ai_with_world_nav(
                &mut ai,
                1. / 15.,
                |_| (false, false),
                crate::nav::OblivionNavMode::Hybrid,
                space,
                Some(&grid),
                Some(&mut phys),
                None,
                |_| &[],
                |_| &[],
                |_| &[],
            );
            let actor = &ai.npcs[&id];
            if actor.verified_vertical_pose {
                break;
            }
        }
        let actor = &ai.npcs[&id];
        eprintln!(
            "height {height} pos {:?} idx {} rejected {} verified {}",
            actor.pos, actor.waypoint_idx, actor.last_step_rejected, actor.verified_vertical_pose
        );
        if !actor.verified_vertical_pose || actor.last_step_rejected {
            failed += 1;
        }
    }
    assert_eq!(failed, 0);
}

#[test]
fn t122_overhead_waypoint_requires_embedded_body_and_clear_column() {
    use crate::ai::{apply_npc_live_steering_with_doors, OblivionNpcAiState};
    use fnv_nav::pathgrid::SubSpaceVolume;
    use nvf_play::phys::cells::PhysCell;
    for (id, height, barrier, allow) in [
        (4200u32, 88., 0, true),
        (0x0400_1234, 90., 0, true),
        (6000, 42., 0, false),
        (6200, 88., 1, false),
        (6300, 88., 2, false),
        (6400, 88., 3, false),
        (6500, 88., 4, false),
    ] {
        let mut p = PhysState::default();
        p.world = nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(default()));
        let space = Space::World(id);
        p.worldspace = id;
        p.cells.insert(PhysCell::Exterior(0, 0), default());
        p.world.add_terrain((0, 0), &vec![0.; 33 * 33]);
        p.actor_heights.insert(id + 1, height);
        let prev = [880., 730., 0.];
        let wp = [880.05, 730.25, 67.];
        assert!(p
            .world
            .add_static_box(id + 2, [880., 730., 60.], [130., 130., 4.]));
        let mut subs = Vec::new();
        let mut doors = Vec::new();
        match barrier {
            1 => assert!(p
                .world
                .add_static_box(id + 3, [880., 730., 120.], [100., 100., 3.])),
            2 => assert!(p
                .world
                .add_static_box(id + 3, [891., 730., 72.], [4., 100., 100.])),
            3 => subs.push(SubSpaceVolume::from_placement(
                id + 3,
                space,
                [880., 730., 64.],
                [200., 200., 40.],
                [0.; 3],
                1.,
            )),
            4 => {
                assert!(p
                    .world
                    .add_static_box(id + 3, [880., 730., 30.], [100., 100., 3.]));
                doors.push(id + 3);
            }
            _ => {}
        }
        p.world.update_queries();
        let mut npc = OblivionNpcAiState {
            form_id: fnv_sim::FormId(id + 1),
            pos: [880., 730.02, 5.],
            path_waypoints: vec![wp, [980., 730., 64.]],
            ..default()
        };
        apply_npc_live_steering_with_doors(
            crate::nav::OblivionNavMode::Hybrid,
            &mut npc,
            prev,
            0.05,
            &mut p,
            &[],
            &doors,
            &[],
            100.,
            None,
            space,
            &subs,
        );
        assert_eq!(npc.verified_vertical_pose, allow, "{id}");
        assert_eq!(npc.waypoint_idx, usize::from(allow));
        assert!(npc.tentative_arrival.is_none());
        if allow {
            assert!((npc.pos[2] - 64.).abs() < 0.1);
        } else {
            assert_eq!(npc.pos, prev);
        }
    }
}
