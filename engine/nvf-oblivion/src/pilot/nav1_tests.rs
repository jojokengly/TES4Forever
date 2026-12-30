use super::*;
use fnv_nav::{pathgrid::PathGrids, Follower, NavGraph};

#[test]
fn nav1_only_a_verified_terminal_stance_tightens_arrival() {
    let stand = Place {
        space: Space::World(17),
        pos: [300., 20., 0.],
    };
    let mut queue = PlannedPortalQueue::default();
    let mut follower = Follower::new(fnv_nav::Path {
        legs: vec![fnv_nav::Leg {
            space: stand.space,
            points: vec![[0., 20., 0.], stand.pos],
            corridor: vec![],
            door: None,
            door_stops: vec![],
            hops: vec![],
        }],
        length: 300.,
        expanded: 0,
        start_snap: 0.,
        goal_snap: 0.,
    });
    let radius = |q: &PlannedPortalQueue, stance| q.walk_goal_radius(&follower, stance, 100.);
    assert_eq!(radius(&queue, None), 100.);
    assert_eq!(
        radius(
            &queue,
            Some(Place {
                pos: [301., 20., 0.],
                ..stand
            })
        ),
        100.
    );
    assert_eq!(
        radius(
            &queue,
            Some(Place {
                space: Space::World(18),
                ..stand
            })
        ),
        100.
    );
    queue.surface_frontier = Some(SurfaceStop::Road(stand));
    assert_eq!(radius(&queue, Some(stand)), 16.);
    queue.clear();
    queue.pending_dive = Some(stand);
    assert_eq!(radius(&queue, Some(stand)), 24.);
    queue.clear();
    queue.waiting_link = Some(1);
    assert_eq!(radius(&queue, Some(stand)), 100.);
    queue.clear();
    queue.bypass_active = true;
    queue.remaining.push_back(PlannedPortalStep {
        from_space: Space::Interior(11),
        to_space: stand.space,
        door: fnv_nav::graph::DoorEdge {
            door: 12,
            to_door: 13,
            arrival: stand.pos,
            arrival_heading: 0.,
            to: 0,
            door_at: Some([0.; 3]),
        },
    });
    assert_eq!(radius(&queue, Some(stand)), 100.);
    queue.on_crossed(Some(12), stand.space).unwrap();
    queue.clear();
    assert!(queue.is_bypass_active());
    assert_eq!(queue.bypass_transitions(), 1);
    assert_eq!(radius(&queue, Some(stand)), 4.);
    assert_eq!(queue.walk_goal_radius(&follower, Some(stand), 2.), 2.);
    follower.goal_radius = radius(&queue, Some(stand));
    assert!(matches!(
        follower.steer([290., 20., 0.]),
        fnv_nav::Steer::Walk { .. }
    ));
    queue.surface_frontier = Some(SurfaceStop::Shore(stand));
    follower.goal_radius = queue.walk_goal_radius(&follower, Some(stand), 100.);
    assert!(matches!(
        follower.steer([290., 20., 0.]),
        fnv_nav::Steer::Arrived
    ));
}

#[test]
fn nav1_blocked_stances_share_one_cache_without_lock_reentry() {
    // The wall blocks direct movement to every visible stance. No grid
    // edges can rescue the walk, so Hybrid must query the tiled cache.
    let (send, recv) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        use nvf_play::phys::cells::{PhysCell, Space as Active};
        let mut phys = scene();
        phys.reset(Active::Exterior);
        phys.worldspace = 23;
        phys.cells.insert(PhysCell::Exterior(0, 0), default());
        let from = Place {
            space: Space::World(23),
            pos: [504., 1024., 3.],
        };
        let goal = Place {
            pos: [1024., 1024., 420.],
            ..from
        };
        let id = FormId(601);
        assert!(phys
            .world
            .add_static_box(id.0, [1024., 1024., 245.], [100., 84., 230.]));
        assert!(phys
            .world
            .add_static_box(602, [1024., 1024., -5.], [750., 750., 5.]));
        assert!(phys
            .world
            .add_static_box(603, [760., 1024., 200.], [6., 750., 210.]));
        phys.world.update_queries();
        crate::navmesh::with_shared_nav_cache(|cache| {
            let mut probe = |cache: &mut crate::navmesh::OblivionRuntimeNavCache| {
                activator_path(
                    &mut phys,
                    &PathGrids::default(),
                    &NavGraph::default(),
                    &default(),
                    from,
                    goal,
                    id,
                    [504., 1024., 115.],
                    None,
                    cache,
                )
            };
            let before = (cache.total_queries, cache.total_bakes);
            assert!(probe(cache).is_none());
            let warm = (cache.total_queries, cache.total_bakes);
            assert!(warm.0 > before.0 && warm.1 > before.1);
            assert!(probe(cache).is_none());
            assert!(cache.total_queries > warm.0);
            assert_eq!(cache.total_bakes, warm.1);
        });
        send.send(()).unwrap();
    });
    recv.recv_timeout(std::time::Duration::from_secs(60))
        .expect("cache probe did not return under a single borrow");
    worker.join().unwrap();
}
