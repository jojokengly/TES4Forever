use super::*;
use fnv_nav::{
    Follower, NavGraph,
    OblivionNavMode::{Hybrid, RuntimeNavMesh},
    PathGrids,
};
use fnv_world::pathgrid::{PathGrid, PathGridPoint, PathGridRefLink};

fn corridor(cell: u32, owner: u32) -> (PathGrids, Place, Place) {
    let space = Space::Interior(cell);
    let points = (0..5)
        .map(|i| PathGridPoint {
            pos: [i as f32 * 200., 0., 2.],
            enabled: true,
            auto_generated: false,
            connection_count: if i == 0 || i == 4 { 1 } else { 2 },
        })
        .collect();
    let grid = PathGrid {
        cell,
        form_id: cell + 1,
        points,
        adjacency: vec![vec![1], vec![0, 2], vec![1, 3], vec![2, 4], vec![3]],
        inter_cell: vec![],
        ref_links: vec![
            PathGridRefLink {
                reference: owner,
                points: vec![2],
            },
            PathGridRefLink {
                reference: owner + 1,
                points: vec![2],
            },
        ],
    };
    let mut grids = PathGrids::assemble([(cell, grid)].into(), |_| Some(space));
    grids.set_linked_points_enabled(owner, false);
    (
        grids,
        Place {
            space,
            pos: [0., 0., 2.],
        },
        Place {
            space,
            pos: [600., 0., 2.],
        },
    )
}

#[test]
fn t153f_stacked_corners() {
    for mode in [Hybrid, RuntimeNavMesh] {
        for (offset, dz) in [(101.78, -522.75), (-9.12, -364.98), (-9.12, 364.98)] {
            let mut path = straight([0., 0., 0.], [400., 0., 0.]);
            path.legs[0].points.insert(1, [100., 0., 0.]);
            let mut f = Follower::new(path);
            f.arrive_radius = 28.;
            let feet = [100. + offset, 0., dz];
            let mut phys = scene();
            let mut walk = Traversal::default();
            assert_eq!(walk.steer_player(mode, &mut f, &mut phys, feet, 0.1), None);
            assert_eq!(f.next, 1, "{mode:?} offset {offset} dz {dz}");
        }
    }
}

#[test]
fn t153f_runtime_disabled_link_deadline() {
    let (grid, from, goal) = corridor(771, 800);
    let (near, link) = grid.linked_frontier(from, goal, 4999).unwrap();
    let queue = PlannedPortalQueue {
        waiting_link: Some(link),
        link_generation: grid.toggle_generation(),
        ..default()
    };
    for rate in [5, 15, 60, 144] {
        let mut traversal = Traversal::default();
        let mut replans = 0;
        for frame in 0..rate * 60 {
            let result =
                traversal.linked_arrival(&queue, &grid, near, near, goal, 1. / rate as f32);
            match result {
                LinkAction::Hold => {}
                LinkAction::Replan => {
                    assert!((frame as f32 / rate as f32 - 30.).abs() < 0.3);
                    replans += 1;
                    traversal.install(
                        from,
                        goal,
                        RouteProgress::Complete(straight(from.pos, near.pos)),
                        false,
                    );
                }
                LinkAction::Exhausted => {
                    assert_eq!(replans, 1);
                    assert_eq!(traversal.retries(), 1);
                    break;
                }
            }
            assert!(
                frame + 1 < rate * 60,
                "still waiting after 60 active seconds"
            );
        }
        assert!(!grid.is_node_enabled(link));
    }
}

#[test]
fn t153f_linked_prefix_rejects_wrong_floor_seed() {
    let (grid, mut from, goal) = corridor(771, 800);
    from.pos[2] -= 365.;
    assert!(grid.linked_frontier(from, goal, 4999).is_some());
    let mut phys = scene();
    phys.world
        .add_static_box(8, [300., 0., from.pos[2] - 7.], [500., 100., 5.]);
    phys.world.update_queries();
    for mode in [Hybrid, RuntimeNavMesh] {
        let mut queue = PlannedPortalQueue::default();
        let result = route_for_mode_with_portal_queue(
            &mut queue,
            mode,
            &grid,
            from,
            goal,
            &default(),
            &NavGraph::default(),
            &mut phys,
            None,
            &[],
            &mut None,
        );
        assert!(
            result.is_err() && queue.waiting_link().is_none(),
            "{mode:?} {result:?}"
        );
    }
}

#[test]
fn t153f_rechecks_each_corner_and_resumes_from_support() {
    use fnv_nav::{OblivionNavMode::ClassicPgrd, Steer};
    for mode in [Hybrid, RuntimeNavMesh] {
        let mut phys = scene();
        let mut walk = Traversal::default();
        let mut path = straight([40., -60., 5.], [40., 300., 405.]);
        path.legs[0]
            .points
            .splice(1..1, [[40., 0., 5.], [40., 10., 370.], [40., 32., 394.]]);
        let mut f = Follower::new(path);
        f.arrive_radius = 28.;
        let mut old = f.clone();
        let feet = [40., 0.88, 5.02];
        assert!(walk
            .steer_player(mode, &mut f, &mut phys, feet, 0.2)
            .is_none());
        assert_eq!(f.next, 2);
        // A distinct policy must not alter classic, NPC or Fallout followers.
        let mut classic = old.clone();
        assert_eq!(
            walk.steer_player(ClassicPgrd, &mut classic, &mut phys, feet, 0.),
            Some(old.steer(feet))
        );
        assert_eq!(classic, old);
        assert_eq!(old.next, 3);
        let risen = [40., 29.78, 366.29];
        assert!(matches!(
            walk.steer_player(mode, &mut f, &mut phys, risen, 0.1),
            Some(Steer::Walk { .. })
        ));
        assert_eq!(f.next, 4);
        // Sheer drop without a hop or connecting support cannot be skipped.
        let mut falling = Follower::new(straight([0., 0., 300.], [200., 0., 0.]));
        falling.path.legs[0].points.insert(1, [5., 0., 0.]);
        for _ in 0..59 {
            assert_eq!(
                walk.steer_player(mode, &mut falling, &mut phys, [0., 0., 300.], 0.25),
                None
            );
        }
        assert_eq!(
            walk.steer_player(mode, &mut falling, &mut phys, [0., 0., 300.], 0.25),
            Some(Steer::OffPath)
        );
        assert_eq!(falling.next, 1);
        falling.path.legs[0].hops.push(fnv_nav::LedgeHop {
            point: 0,
            up: false,
        });
        assert!(matches!(
            walk.steer_player(mode, &mut falling, &mut phys, [0., 0., 300.], 0.1),
            Some(Steer::Walk { .. })
        ));
        assert_eq!(falling.next, 1);
    }
}

#[test]
fn t153f_link_rechecks_live_authority() {
    for (mode, cell, owner) in [(Hybrid, 121, 821), (RuntimeNavMesh, 951, 7820)] {
        let (mut grid, from, goal) = corridor(cell, owner);
        let (near, link) = grid.linked_frontier(from, goal, 4999).unwrap();
        let mut phys = scene();
        phys.space = nvf_play::phys::cells::Space::Interior(cell);
        phys.cells.insert(phys.cell_at(from.pos), default());
        phys.world
            .add_static_box(owner + 10, [300., 0., -5.], [500., 100., 5.]);
        phys.world.update_queries();
        let mut queue = PlannedPortalQueue::default();
        let nav = NavGraph::default();
        let plan = |queue: &mut PlannedPortalQueue, grid: &PathGrids, phys: &mut PhysState| {
            route_for_mode_with_portal_queue(
                queue,
                mode,
                grid,
                from,
                goal,
                &default(),
                &nav,
                phys,
                None,
                &[],
                &mut None,
            )
        };
        let (path, source) = plan(&mut queue, &grid, &mut phys).unwrap();
        assert_eq!(source, "linked_approach");
        assert_eq!(path.end(), Some(near.pos));
        assert_eq!(queue.waiting_link(), Some(link));
        let mut w = Traversal::default();
        for _ in 0..2000 {
            assert_eq!(
                w.linked_arrival(&queue, &grid, near, near, goal, 0.),
                LinkAction::Hold
            );
        }
        grid.set_linked_points_enabled(owner + 1, false);
        grid.set_linked_points_enabled(owner, true);
        assert!(!grid.is_node_enabled(link));
        plan(&mut queue, &grid, &mut phys).unwrap();
        for _ in 0..110 {
            assert_eq!(
                w.linked_arrival(&queue, &grid, near, near, goal, 0.25),
                LinkAction::Hold
            );
        }
        grid.set_linked_points_enabled(owner + 1, true);
        assert!(grid.is_node_enabled(link));
        assert_eq!(
            w.linked_arrival(&queue, &grid, near, near, goal, 0.25),
            LinkAction::Replan
        );
        assert!(grid.linked_frontier(from, goal, 4999).is_none());
        phys.world
            .add_static_box(owner + 11, [300., 0., 90.], [10., 150., 90.]);
        phys.world.update_queries();
        assert!(!safe_walk(&mut phys, near.pos, [400., 0., 2.]));
    }
}

#[test]
fn t153f_installed_link_and_moving_deck() {
    let Ok(root) = std::env::var("NVF_OBLIVION_DATA") else {
        return;
    };
    let dir = crate::test_fixtures::data_dir(&root);
    let schemas = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    let data =
        nvf_assets::GameData::open_for_plugins(&dir, &["Oblivion.esm"], &schemas.join("nif"))
            .unwrap();
    let plugins = Box::leak(Box::new([
        fnv_esm::Plugin::open(&dir.join("Oblivion.esm")).unwrap()
    ]));
    let lo = Box::leak(Box::new(fnv_esm::LoadOrder::new(plugins).unwrap()));
    let schema = Box::leak(Box::new(
        fnv_esm::Schema::load_dir(schemas.join("oblivion")).unwrap(),
    ));
    let index = Box::leak(Box::new(fnv_world::WorldIndex::build(lo, schema)));
    let sim = nvf_play::sim::SimState::new_with_mod_roots(lo, schema, index, &[]);
    let wall = FormId(0x4b800);
    let cell = sim.refs.get(wall).unwrap().cell.unwrap();
    let space = Space::Interior(cell.0);
    let from = Place {
        space,
        pos: [0., -208., -319.3],
    };
    let goal = Place {
        space,
        pos: sim.refs.get(FormId(0x4d48f)).unwrap().pos,
    };
    let d = nvf_play::PlayData {
        lo,
        schema,
        index,
        world: 0,
        interior: Some(cell.0),
        eye: from.pos,
        heading_deg: 0.,
        pitch_deg: 0.,
        auto_walk: 0.,
        start_at_cell_spot: false,
        packages: false,
    };
    let mut phys = scene();
    phys.space = nvf_play::phys::cells::Space::Interior(cell.0);
    phys.load(
        &nvf_play::phys::LoadCtx {
            d: &d,
            sim: &sim,
            data: Some(&data),
        },
        nvf_play::phys::cells::PhysCell::Interior(cell.0),
    );
    let mut nav = NavGraph::default();
    let mut grid = PathGrids::load(lo, schema, index, &mut nav);
    let mut script = ScriptState::over_plugins(plugins);
    let g = &mut script.rt.as_mut().unwrap().game;
    g.world.get(FormId::PLAYER_REF).unwrap().cell = Some(cell);
    g.set_loaded([cell].into_iter().collect());
    g.cfg.answer_ok_boxes = true;
    g.frames(3);
    assert_eq!(
        g.oblivion_scripts.linked_pathpoints_enabled.get(&wall),
        Some(&false)
    );
    let mut state = crate::ai::OblivionAiSystemState::default();
    crate::ai::sync_linked_pathpoints_with_world_grids(g, &mut state, Some(&mut grid));
    let (near, link) = grid.linked_frontier(from, goal, 4999).unwrap();
    assert!(grid.linked_points_for_ref(wall.0).contains(&link));
    assert!(distance(near.pos, [1070.26, -2202.59, -1256.]) < 1.);
    phys.world.update_queries();
    for mode in [Hybrid, RuntimeNavMesh] {
        let mut queue = PlannedPortalQueue::default();
        let (path, source) = route_for_mode_with_portal_queue(
            &mut queue,
            mode,
            &grid,
            from,
            goal,
            &default(),
            &nav,
            &mut phys,
            None,
            &[],
            &mut None,
        )
        .unwrap();
        assert_eq!(source, "linked_approach");
        let mut f = Follower::new(path);
        f.arrive_radius = 28.;
        let mut w = Traversal::default();
        for (point, feet) in [
            (
                [1024.3757, -38.32849, -1264.],
                [1025.1726, -140.10959, -1786.7512],
            ),
            (
                [1032.8779, -317.5605, -1256.],
                [1033.7603, -326.6423, -1620.9844],
            ),
        ] {
            let next = f.path.legs[0]
                .points
                .iter()
                .position(|p| distance(*p, point) < 1. && (p[2] - point[2]).abs() < 1.)
                .unwrap();
            f.next = next;
            phys.world
                .place_character(phys.player.as_mut().unwrap(), feet);
            phys.player.as_mut().unwrap().grounded = true;
            w.steer_player(mode, &mut f, &mut phys, feet, 0.1);
            assert_eq!(f.next, next);
        }
        let recovered = [1034.2897, -297.83438, -1259.7084];
        let before = f.next;
        w.steer_player(mode, &mut f, &mut phys, recovered, 0.1);
        assert_eq!(f.next, before + 1);
        phys.pose_animated(None, |id| (id == wall.0).then_some("Forward"));
        phys.world.update_queries();
        assert!(!grid.is_node_enabled(link));
        assert_eq!(
            w.linked_arrival(&queue, &grid, near, near, goal, 0.1),
            LinkAction::Hold
        );
    }
    use fnv_game::snapshot_serde::{snapshot_from_slice, snapshot_to_vec};
    let saved = snapshot_from_slice(&snapshot_to_vec(&g.snapshot()).unwrap()).unwrap();
    let world = fnv_sim::World::restore(g.world.forms, g.world.placed, &saved.sim).unwrap();
    let cold = fnv_game::Game::restore(g.data, world, g.cfg.clone(), &saved).unwrap();
    grid.clear_linked_point_toggle(wall.0);
    crate::ai::sync_linked_pathpoints_with_world_grids(&cold, &mut state, Some(&mut grid));
    assert!(!grid.is_node_enabled(link));
}

#[test]
fn t153f_replan_checks_live_alternate_and_holds_no_stale_index() {
    let (mut grid, from, goal) = corridor(515, 1003);
    let (near, link) = grid.linked_frontier(from, goal, 4999).unwrap();
    let queue = PlannedPortalQueue {
        waiting_link: Some(link),
        link_generation: grid.toggle_generation(),
        ..default()
    };
    let mut walk = Traversal::default();
    assert_eq!(
        walk.linked_arrival(&queue, &grid, near, near, goal, 1.),
        LinkAction::Hold
    );
    assert!(grid.link_points(near, goal));
    assert_eq!(
        walk.linked_arrival(&queue, &grid, near, near, goal, 1.),
        LinkAction::Replan
    );
    assert!(grid.linked_frontier(from, goal, 4999).is_none());
    assert!(!grid.is_node_enabled(link));
    assert_eq!(walk.retries(), 0);
    // Changed goal positions do not renew a disabled approach's deadline.
    let (grid, from, goal) = corridor(816, 1194);
    let (near, link) = grid.linked_frontier(from, goal, 4999).unwrap();
    let queue = PlannedPortalQueue {
        waiting_link: Some(link),
        link_generation: grid.toggle_generation(),
        ..default()
    };
    for frame in 0..120 {
        let moved = Place {
            pos: [600., frame as f32 * 0.1, 2.],
            ..goal
        };
        walk.linked_arrival(&queue, &grid, near, near, moved, 0.25);
    }
    assert_eq!(
        walk.linked_arrival(&queue, &grid, near, near, goal, 0.25),
        LinkAction::Exhausted
    );
}

#[test]
fn t153f_steps_and_terminal_semantics() {
    for mode in [Hybrid, RuntimeNavMesh] {
        let mut phys = scene();
        let mut path = straight([0., 0., 0.], [200., 0., 80.]);
        path.legs[0]
            .points
            .splice(1..1, [[40., 0., 20.], [80., 0., 40.], [120., 0., 60.]]);
        let mut f = Follower::new(path);
        let mut walk = Traversal::default();
        for (i, feet) in [[30., 0., 2.], [70., 0., 23.], [110., 0., 42.]]
            .into_iter()
            .enumerate()
        {
            assert!(matches!(
                walk.steer_player(mode, &mut f, &mut phys, feet, 0.1),
                Some(fnv_nav::Steer::Walk { .. })
            ));
            assert_eq!(f.next, i + 2);
        }
        // Keep the legacy terminal-height check, even at the exact goal XY.
        assert_eq!(
            walk.steer_player(mode, &mut f, &mut phys, [200., 0., -300.], 0.1),
            Some(fnv_nav::Steer::OffPath)
        );
    }
}
