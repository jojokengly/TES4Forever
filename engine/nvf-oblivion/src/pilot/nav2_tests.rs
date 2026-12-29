use super::routing::{executable, strict_retry};
use super::*;
use fnv_nav::{pathgrid::PathGrids, NavGraph, Path, PathParams};
use fnv_world::pathgrid::{PathGrid, PathGridPoint};
use nvf_play::phys::cells::{PhysCell, Space as Loaded};

#[test]
fn nav2_motion_requires_continuity() {
    let mut m = TargetMotion::default();
    let id = FormId(330);
    let sample = |x| Some((FormId(1), [x, 0., 2.]));
    assert!(!m.observe(id, sample(0.), 0.));
    for n in 1..10 {
        assert!(!m.observe(id, sample((n % 2) as f32), n as f64 * 0.1));
    }
    assert!(m.observe(id, sample(12.), 1.));
    assert!(m.observe(id, sample(12.), 1.3));
    assert!(!m.observe(id, sample(12.), 1.7));
    assert!(!m.observe(id, Some((FormId(1), [12., 0., 500.])), 1.8));
    assert!(!m.observe(id, sample(900.), 1.9));
    assert!(!m.observe(id, Some((FormId(2), [930., 0., 0.])), 2.));
    assert!(!m.observe(id, None, 2.1));
    assert!(!m.observe(id, sample(42.), 2.2));
    assert!(m.observe(id, sample(52.), 2.3));
    assert!(!m.observe(FormId(331), sample(54.), 2.4));
}

pub(super) fn graph(space: Space, points: Vec<[f32; 3]>, adjacency: Vec<Vec<u16>>) -> PathGrids {
    let nodes = points
        .into_iter()
        .zip(&adjacency)
        .map(|(pos, edges)| PathGridPoint {
            pos,
            connection_count: edges.len() as u8,
            auto_generated: false,
            enabled: true,
        })
        .collect();
    PathGrids::assemble(
        std::collections::BTreeMap::from([(
            45,
            PathGrid { cell: 45, form_id: 91, points: nodes, adjacency, inter_cell: vec![], ref_links: vec![] },
        )]),
        |_| Some(space),
    )
}

#[test]
fn nav2_astar_respects_budget_and_cost() {
    let space = Space::World(17122);
    let from = Place { space, pos: [-3900., -320., 0.] };
    let goal = Place { space, pos: [-900., -320., 0.] };
    let mut points = vec![from.pos];
    let mut edges = vec![vec![]];
    for x in 1..=30 {
        points.push([-3900. + x as f32 * 100., -320., 0.]);
        edges[x - 1].push(x as u16);
        edges.push(vec![]);
    }
    for i in 1..=80 {
        let j = points.len();
        points.push([-3900., -320. - i as f32 * 24., 0.]);
        edges[0].push(j as u16);
        edges.push(vec![]);
    }
    let grid = graph(space, points, edges);
    let nav = NavGraph::default();
    let params = PathParams { doors: true, max_expanded: 40, ..default() };
    let spatial = strict_retry(&grid, &nav, from, goal, &params, |_| true).unwrap();
    let oracle = grid
        .route_with_policy(
            from,
            goal,
            &PathParams { doors: false, max_expanded: 500, ..params.clone() },
            &nav,
            |_| (0, 0),
            |_, _| fnv_nav::pathgrid::EdgePolicy::Allow,
        )
        .unwrap();
    assert_eq!(spatial.length, oracle.length);
    assert!(spatial.expanded < oracle.expanded && spatial.expanded <= 40);
    assert!(matches!(
        strict_retry(&grid, &nav, from, goal, &PathParams { max_expanded: 0, ..params.clone() }, |_| true),
        Err(RouteFailure::SearchLimited { expanded: 1, budget: 0 })
    ));
    assert!(matches!(
        strict_retry(&grid, &nav, from, goal, &params, |_| false),
        Err(RouteFailure::Blocked { .. })
    ));
}

#[test]
fn nav2_complete_and_streamed_frontier() {
    let space = Space::World(881);
    let p = |x| Place { space, pos: [x, 480., 0.] };
    let mut phys = scene();
    phys.space = Loaded::Exterior;
    phys.worldspace = 881;
    phys.cells.insert(PhysCell::Exterior(-1, 0), default());
    assert!(phys.world.add_static_box(44, [-256., 480., -12.], [500., 140., 12.]));
    phys.world.update_queries();
    let from = p(-420.);
    let mid = p(-220.);
    let goal = p(-140.);
    let grid = graph(space, vec![from.pos, mid.pos], vec![vec![1], vec![0]]);
    let nav = NavGraph::default();
    let params = PathParams { opens_doors: true, ..default() };
    let path = |to| grid.local_approach(from, to, &params, &nav).unwrap();
    let mut queue = PlannedPortalQueue::default();
    let run = |phys: &mut PhysState, q: &mut PlannedPortalQueue, route: Path, to| {
        executable(q, route, from, to, &grid, &params, phys, &[])
    };
    assert!(matches!(run(&mut phys, &mut queue, path(goal), goal), Ok(RouteProgress::Complete(_))));
    assert!(phys.world.add_static_box(123, [-180., 480., 64.], [4., 120., 65.]));
    phys.world.update_queries();
    let mut prefix = path(goal);
    prefix.legs[0].points = vec![from.pos, mid.pos, goal.pos];
    let RouteProgress::Frontier { path: leg, objective, destination } =
        run(&mut phys, &mut queue, prefix, goal).unwrap()
    else {
        panic!()
    };
    assert_eq!(objective, mid);
    assert_eq!(destination, goal);
    assert_eq!(leg.end(), Some(mid.pos));
    assert_eq!(leg.length, 200.);
    let mut direct = path(goal);
    direct.legs[0].points = vec![from.pos, goal.pos];
    assert!(matches!(run(&mut phys, &mut queue, direct, goal), Err(RouteFailure::Blocked { .. })));
    phys.world.remove_ref(123);
    phys.world.update_queries();
    let remote = p(5000.);
    let mut tail = path(goal);
    tail.legs[0].points = vec![from.pos, mid.pos, remote.pos];
    assert!(
        matches!(run(&mut phys,&mut queue,tail,remote),Ok(RouteProgress::Frontier{objective,..}) if objective==mid)
    );
}

#[test]
fn nav2_pending_and_missing_routes() {
    use crate::nav::OblivionNavMode::Hybrid;
    let mut phys = scene();
    phys.space = Loaded::Exterior;
    phys.worldspace = 44;
    phys.cells.insert(PhysCell::Exterior(0, 0), default());
    let space = Space::World(44);
    let from = Place { space, pos: [400., 400., 0.] };
    let goal = Place { space, pos: [2000., 2000., 0.] };
    let grid = PathGrids::default();
    let nav = NavGraph::default();
    let params = PathParams { opens_doors: true, ..default() };
    let index = fnv_world::WorldIndex::default();
    let mut cache = crate::navmesh::OblivionRuntimeNavCache::default();
    let mut queue = PlannedPortalQueue::default();
    let plan = |q: &mut PlannedPortalQueue,
                phys: &mut PhysState,
                cache: &mut crate::navmesh::OblivionRuntimeNavCache,
                to| {
        route_with_portal_queue(
            q,
            Hybrid,
            &index,
            &grid,
            from,
            to,
            &params,
            &nav,
            phys,
            Some(cache),
            &[],
            &mut None,
        )
    };
    assert!(matches!(plan(&mut queue, &mut phys, &mut cache, goal), Err(RouteFailure::NoValidApproach { .. })));
    assert!(matches!(
        plan(&mut queue, &mut phys, &mut cache, Place { space: Space::Interior(18), ..goal }),
        Err(RouteFailure::NoTransition { .. })
    ));
    assert!(phys.world.add_static_box(1, [1536., 1536., -8.], [1536., 1536., 8.]));
    assert!(phys.world.add_static_box(2, [1050., 1050., 80.], [80., 80., 80.]));
    phys.world.update_queries();
    cache.begin_frame_bake_budget(0.);
    assert!(matches!(plan(&mut queue, &mut phys, &mut cache, goal), Err(RouteFailure::Pending(_))));
    assert_eq!(queue.pending_frames, 1);
    assert_eq!(queue.frontier_radius(), None);
    queue.pending_frames = 60;
    let mut uncached = crate::navmesh::OblivionRuntimeNavCache::default();
    uncached.begin_frame_bake_budget(0.);
    assert!(matches!(
        plan(&mut queue, &mut phys, &mut uncached, goal),
        Err(RouteFailure::Blocked { reason: "tile bake retry limit", .. })
    ));
    assert_eq!(queue.frontier_radius(), None);
}

/// A ridge between two flat anchors. The connected detour stays on the plain.
#[test]
fn nav2_terrain_alternate_checks_the_actual_crossing() {
    let space = Space::World(291);
    let from = Place { space, pos: [700., 740., 0.] };
    let goal = Place { space, pos: [1550., 740., 0.] };
    let floor = vec![from.pos, [700., 1300., 0.], [1550., 1300., 0.], goal.pos];
    let grid = graph(space, floor, vec![vec![1], vec![2], vec![3], vec![2]]);
    let nav = NavGraph::default();
    let params = PathParams { opens_doors: true, refused_doors: vec![717], ..default() };
    let mut path = grid.route(from, goal, &params, &nav).unwrap();
    path.legs[0].points = vec![from.pos, [1024., 740., 0.], [1152., 740., 256.], goal.pos];
    let mut phys = scene();
    phys.space = Loaded::Exterior;
    phys.worldspace = 291;
    phys.cells.insert(PhysCell::Exterior(0, 0), default());
    let heights = (0..33 * 33).map(|i| if i % 33 == 9 && i / 33 <= 8 { 256. } else { 0. }).collect::<Vec<_>>();
    phys.world.add_terrain((0, 0), &heights);
    phys.world.update_queries();
    let plan = |p: &mut PhysState| terrain_alternate(&path, &grid, &nav, from, goal, &params, p, &[717]);
    assert!(plan(&mut phys).is_some());
    assert!(phys.world.add_static_box(717, [1130., 1300., 65.], [6., 110., 80.]));
    phys.world.update_queries();
    assert!(plan(&mut phys).is_none());
}

#[test]
fn nav2_live_actor_wait_controls() {
    for (b, label) in [(0x1430u32, b"Patrouille\0".as_slice()), (0x2f50, b"Wache\0".as_slice())] {
        let mut bytes = header(true, &[]);
        let mut refs = vec![];
        let cell = b + 20;
        for (i, sig) in [b"NPC_", b"DOOR", b"ACTI", b"CONT", b"BOOK"].into_iter().enumerate() {
            let base = b + i as u32;
            bytes.extend(grup_top(sig, &rec(sig, base, &sub(b"FULL", label), true), true));
            let body = [sub(b"NAME", &base.to_le_bytes()), sub(b"DATA", &[0; 24])].concat();
            refs.extend(rec(if i == 0 { b"ACHR" } else { b"REFR" }, base + 10, &body, true));
        }
        bytes.extend(grup_top(
            b"CELL",
            &[rec(b"CELL", cell, &sub(b"DATA", &[1]), true), group(cell, 6, &group(cell, 8, &refs, true), true)]
                .concat(),
            true,
        ));
        let plugins = [fnv_esm::Plugin::parse(&bytes, "Independent.esm".into()).unwrap()];
        let mut script = ScriptState::over_plugins(&plugins);
        let g = &mut script.rt.as_mut().unwrap().game;
        let id = FormId(b + 10);
        let mut m = TargetMotion::default();
        assert!(moving_actor_pose(g, id).is_some());
        for i in 1..5 {
            assert!(moving_actor_pose(g, FormId(id.0 + i)).is_none());
        }
        assert!(!m.observe(id, moving_actor_pose(g, id), 0.));
        g.world.get(id).unwrap().pos[0] = 12.;
        assert!(m.observe(id, moving_actor_pose(g, id), 0.1));
        g.extra.entry(id).or_default().unconscious = true;
        assert!(!m.observe(id, moving_actor_pose(g, id), 0.2));
        g.extra.entry(id).or_default().unconscious = false;
        g.extra.entry(id).or_default().dead = true;
        assert!(moving_actor_pose(g, id).is_none());
        g.extra.entry(id).or_default().dead = false;
        g.world.set_enabled(id, false).unwrap();
        assert!(moving_actor_pose(g, id).is_none());
        assert!(moving_actor_pose(g, FormId(b + 38)).is_none());
    }
}
