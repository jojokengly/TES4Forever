use super::exterior::Guidance;
use super::*;
use crate::navmesh::OblivionRuntimeNavCache;
use fnv_nav::{NavGraph, PathGrids, PathParams};
use nvf_play::phys::cells::{PhysCell, Space as Active};

pub(super) fn field(end: f32) -> (PhysState, Place, Place) {
    let mut phys = scene();
    phys.reset(Active::Exterior);
    phys.worldspace = 73;
    let start = Place {
        space: Space::World(phys.worldspace),
        pos: [512., 2048., 3.5],
    };
    let goal = Place {
        pos: [end + 512., 2048., 3.5],
        ..start
    };
    if let Some(c) = phys.player.take() {
        phys.world.remove_character(c);
    }
    phys.player = Some(phys.world.add_character(0, default(), start.pos));
    phys.cells.insert(PhysCell::Exterior(0, 0), default());
    assert!(phys.world.add_static_box(
        901,
        [end * 0.5 + 512., 2048., -20.],
        [end * 0.5 + 500., 2000., 20.]
    ));
    phys.world.update_queries();
    (phys, start, goal)
}

#[test]
fn nav3_gridless_exterior_walk() {
    gridless(false);
}

#[test]
fn nav5_stationary_window_is_not_progress() {
    gridless(true);
}

fn gridless(stationary: bool) {
    let (mut phys, start, goal) = field(93100.);
    let mut queue = PlannedPortalQueue::default();
    let result = route_for_mode_with_portal_queue(
        &mut queue,
        crate::nav::OblivionNavMode::Hybrid,
        &PathGrids::default(),
        start,
        goal,
        &PathParams::default(),
        &NavGraph::default(),
        &mut phys,
        Some(&mut OblivionRuntimeNavCache::default()),
        &[],
        &mut None,
    );
    assert!(result.is_err(), "authored route unexpectedly succeeded");
    let mut planner = ExteriorTravel::default();
    let files = [plugin(phys.worldspace, "Voie", false, 24)];
    let lo = fnv_esm::LoadOrder::new(&files).unwrap();
    let schema = fnv_esm::Schema::load_dir(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../schemas/oblivion"
    ))
    .unwrap();
    let index = fnv_world::WorldIndex::build(&lo, &schema);
    let mut nav = NavGraph::default();
    let grid = PathGrids::load(&lo, &schema, &index, &mut nav);
    assert!(!grid.has_space_pgrd(start.space));
    let mode = crate::nav::OblivionNavMode::Hybrid;
    let params = PathParams::default();
    assert!(planner
        .plan(
            &mut queue,
            crate::nav::OblivionNavMode::ClassicPgrd,
            &lo,
            &schema,
            &index,
            &grid,
            start,
            goal,
            &params,
            &nav,
            &mut phys,
            &[],
            &mut None
        )
        .is_err());
    let mut here = start;
    let mut execution = Traversal::default();
    let mut windows = 0;
    let mut pending = 0;
    for _ in 0..600 {
        let (x, y) = fnv_world::cell_of(here.pos[0], here.pos[1]);
        for dx in -1..=1 {
            phys.cells.insert(PhysCell::Exterior(x + dx, y), default());
        }
        let result = planner.plan(
            &mut queue,
            mode,
            &lo,
            &schema,
            &index,
            &grid,
            here,
            goal,
            &params,
            &nav,
            &mut phys,
            &[],
            &mut None,
        );
        if let Err(RouteFailure::Pending(reason)) = result {
            assert!(!reason.is_empty());
            assert!(execution.pending(reason));
            pending += 1;
            continue;
        }
        let progress = result.unwrap();
        let partial = matches!(progress, RouteProgress::Frontier { .. });
        assert_eq!(partial, queue.frontier_radius().is_some());
        if let RouteProgress::Frontier { path, objective, destination } = &progress {
            assert_eq!(*destination, goal);
            assert_eq!(Some(*objective), queue.surface_frontier());
            assert_eq!(path.end(), Some(objective.pos));
        }
        let path = execution.install(here, goal, progress, true);
        if partial {
            if stationary {
                let landed = planner.land_arrival(here);
                assert_eq!(landed, Some(false));
                assert!(!execution.acknowledge(here, goal, &queue, landed));
                assert_eq!(execution.retries(), 1);
                return;
            }
            windows += 1;
            assert_ne!(path.end(), Some(goal.pos));
            assert_eq!(queue.frontier_radius(), Some(16.));
            // The generic test helper stops at 30u. Use live LAND acceptance (16u).
            assert!(follow_frontier(&mut phys, path));
        } else {
            crate::navmesh::follow(&mut phys, path);
        }
        here.pos = phys.player.as_ref().unwrap().feet;
        if !partial {
            break;
        }
        assert!(execution.acknowledge(here, goal, &queue, planner.land_arrival(here)));
        assert_eq!(execution.retries(), 0);
        if windows == 37 {
            // Re-enter with the same destination from actual feet. No old
            // tile or request data may be required for progress.
            use fnv_game::snapshot_serde::{snapshot_from_slice, snapshot_to_vec};
            let mut sc = ScriptState::over_plugins(&files);
            let game = &mut sc.rt.as_mut().unwrap().game;
            let cell = index.worldspaces[&phys.worldspace].grid
                [&fnv_world::cell_of(here.pos[0], here.pos[1])];
            let player = FormId::PLAYER_REF;
            game.set_actor_place(player, Some(FormId(cell)), here.pos, 0.)
                .unwrap();
            let snapshot =
                snapshot_from_slice(&snapshot_to_vec(&game.snapshot()).unwrap()).unwrap();
            let world = fnv_sim::World::restore(game.world.forms, game.world.placed, &snapshot.sim)
                .unwrap();
            let restored = Game::restore(game.data, world, game.cfg.clone(), &snapshot).unwrap();
            let saved = restored.world.peek(player).unwrap().pos;
            assert_eq!(saved, here.pos);
            assert_eq!(restored.cell_of(player), Some(FormId(cell)));
            phys.world.remove_character(phys.player.take().unwrap());
            phys.player = Some(phys.world.add_character(0, default(), saved));
            phys.world.update_queries();
            phys.travel_serial += 1;
            planner = ExteriorTravel::default();
            execution = Traversal::default();
            queue.clear();
        }
    }
    assert!(
        windows > 32 && pending > 0 && separation(here, goal) < 32.,
        "{here:?} windows={windows} pending={pending}"
    );
}

use fnv_nav::terrain_corridor::Surface;
#[test]
fn nav3_pending_then_resume_and_world_isolation() {
    let (mut phys, start, goal) = field(6000.);
    let mut planner = ExteriorTravel::default();
    let mut cache = OblivionRuntimeNavCache::default();
    let grid = PathGrids::default();
    let nav = NavGraph::default();
    let params = PathParams::default();
    phys.cells.clear();
    let mut run = |phys: &mut PhysState, goal| {
        planner.advance(
            start,
            goal,
            &grid,
            &nav,
            &params,
            phys,
            Some(&mut cache),
            |_, w, _| {
                assert_eq!(w, 73);
                Some(Surface::Dry(0.))
            },
        )
    };
    assert!(matches!(
        run(
            &mut phys,
            Place {
                space: Space::World(74),
                ..goal
            }
        ),
        Guidance::Local
    ));
    assert!(matches!(run(&mut phys, goal), Guidance::Pending));
    phys.cells.insert(PhysCell::Exterior(0, 0), default());
    for _ in 0..40 {
        match run(&mut phys, goal) {
            Guidance::Prefix(path) => {
                assert!(path.end().unwrap()[0] > 1000.);
                return;
            }
            Guidance::Pending => {}
            _ => panic!("failed resumed walk"),
        }
    }
    panic!("never resumed");
}

#[test]
fn nav3_effective_land_override_seam_and_absence() {
    use crate::navmesh::terrain::{Heights, Reader};
    let schema = fnv_esm::Schema::load_dir(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../schemas/oblivion"
    ))
    .unwrap();
    for (world, title) in [(8001u32, "Marche"), (9407, "Hafen")] {
        for patch in [false, true] {
            let mut files = vec![plugin(world, title, false, 1)];
            if patch {
                files.push(plugin(world, title, true, 1));
            }
            let lo = fnv_esm::LoadOrder::new(&files).unwrap();
            let index = fnv_world::WorldIndex::build(&lo, &schema);
            let reader = Reader {
                water: None,
                lo: &lo,
                schema: &schema,
                index: &index,
            };
            let mut heights = Heights::default();
            let mut read =
                |world, x, b: &mut usize| heights.sample(&reader, world, [x, 0], 100., true, b);
            let mut budget = 0;
            assert!(read(world, 0, &mut budget).is_none());
            budget = 3;
            assert_eq!(read(world, -1, &mut budget).unwrap().z(), Some(16.));
            assert_eq!(
                read(world, 0, &mut budget).unwrap().z(),
                Some(if patch { 336. } else { 16. })
            );
            assert!(matches!(read(world,32,&mut budget),Some(Surface::Water(z)) if z==200.));
            assert_eq!(budget, 0);
            assert!(matches!(
                read(world, 64, &mut budget),
                Some(Surface::Missing)
            ));
            assert!(matches!(
                read(world + 1, 0, &mut budget),
                Some(Surface::Missing)
            ));
        }
    }
}

#[test]
fn nav3_walk_out_of_u_and_avoid_refused_barrier() {
    let (mut phys, start, goal) = field(7000.);
    for (id, at, size) in [
        (902, [1120., 2048., 180.], [20., 400., 180.]),
        (903, [704., 1648., 180.], [436., 20., 180.]),
        (904, [704., 2448., 180.], [436., 20., 180.]),
    ] {
        assert!(phys.world.add_static_box(id, at, size));
    }
    phys.world.update_queries();
    let mut planner = ExteriorTravel::default();
    let mut cache = OblivionRuntimeNavCache::default();
    let mut params = PathParams::default();
    params.refused_doors.extend([902, 950]);
    for _ in 0..80 {
        match planner.advance(
            start,
            goal,
            &PathGrids::default(),
            &NavGraph::default(),
            &params,
            &mut phys,
            Some(&mut cache),
            |_, _, _| Some(Surface::Dry(0.)),
        ) {
            Guidance::Pending => continue,
            Guidance::Prefix(path) => {
                let pts = &path.legs[0].points;
                assert!(pts.iter().any(|p| p[0] < start.pos[0] - 100.), "{pts:?}");
                assert!(!crosses_refusal(&mut phys, pts, &params.refused_doors));
                crate::navmesh::follow(&mut phys, path);
                return;
            }
            _ => panic!("detour lost"),
        }
    }
    panic!("detour never returned");
}

#[test]
fn nav3_bridge_over_water_and_deferred_tiles() {
    use crate::navmesh::terrain::{probe, Probe};
    let (mut phys, from, _) = field(6000.);
    phys.world
        .set_water(fnv_phys::WaterArea::Exterior(0, 0), Some(210.));
    assert!(phys
        .world
        .add_static_box(930, [1800., 2048., 400.], [1680., 300., 12.]));
    phys.world.update_queries();
    let start = Place {
        pos: [512., 2048., 415.],
        ..from
    };
    let mut cache = OblivionRuntimeNavCache::default();
    let mut query = |cache: &mut OblivionRuntimeNavCache| {
        probe(
            cache,
            &mut phys,
            &PathGrids::default(),
            start,
            [2400., 2048., 210.],
            &PathParams::default(),
            0,
        )
    };
    assert!(matches!(
        query(&mut cache.scoped_frame_bake_budget(0.)),
        Probe::Pending
    ));
    assert!(cache.total_budget_deferrals > 0);
    let Probe::Walk(upper) = query(&mut cache) else {
        panic!("lost deck")
    };
    assert!(upper.legs[0].points.iter().all(|p| p[2] > 400.));
    let swimmer = Place {
        pos: [512., 2048., 107.5],
        ..from
    };
    let lower = crate::navmesh::bridge::surface_prefix(
        &mut phys,
        &PathGrids::default(),
        swimmer,
        Place {
            pos: [6200., 2048., 110.],
            ..from
        },
        &PathParams::default(),
    )
    .unwrap();
    assert!(lower.legs[0].points.iter().all(|p| p[2] < 210.));
}

#[test]
fn nav3_portal_leg_stays_in_source_space() {
    let (_, start, door) = field(9000.);
    let dest = Place {
        space: Space::World(74),
        pos: start.pos,
    };
    let mut grid = PathGrids::default();
    let edge = fnv_nav::graph::DoorEdge {
        door: 813,
        to_door: 814,
        arrival: dest.pos,
        arrival_heading: 0.,
        to: 0,
        door_at: Some(door.pos),
    };
    let nav = NavGraph::default();
    let mut params = PathParams {
        opens_doors: true,
        ..default()
    };
    let leg = |grid: &PathGrids, p: &PathParams| exterior::legal_leg(start, dest, grid, &nav, p);
    assert!(leg(&grid, &params).is_none());
    grid.connect(door, dest, edge);
    assert_eq!(leg(&grid, &params), Some(door));
    params.refused_doors.push(871);
    assert_eq!(leg(&grid, &params), Some(door));
    params.refused_doors.push(edge.door);
    assert_eq!(leg(&grid, &params), None);
}

pub(super) fn plugin(world: u32, title: &str, patch: bool, extent: i32) -> fnv_esm::Plugin {
    let mut bytes = if patch {
        header(true, &["Route.esm"])
    } else {
        header(true, &[])
    };
    let wrld = rec(b"WRLD", world, &sub(b"FULL", title.as_bytes()), true);
    let mut cells = vec![];
    for x in -1i32..=extent {
        let cell = world + (x + 3) as u32;
        let flags = if x == 1 && extent == 1 { 2 } else { 0 };
        cells.extend(rec(
            b"CELL",
            cell,
            &[
                sub(b"DATA", &[flags]),
                sub(b"XCLC", &[x.to_le_bytes(), 0i32.to_le_bytes()].concat()),
                sub(b"XCLW", &200f32.to_le_bytes()),
            ]
            .concat(),
            true,
        ));
        let h = if patch && x == 0 {
            42f32
        } else if extent == 1 {
            2.
        } else {
            0.
        };
        let land = rec(
            b"LAND",
            cell + 50,
            &sub(b"VHGT", &[h.to_le_bytes().to_vec(), vec![0; 1092]].concat()),
            true,
        );
        cells.extend(group(cell, 6, &group(cell, 9, &land, true), true));
    }
    bytes.extend(grup_top(
        b"WRLD",
        &[
            wrld,
            group(
                world,
                1,
                &group(0, 4, &group(0, 5, &cells, true), true),
                true,
            ),
        ]
        .concat(),
        true,
    ));
    fnv_esm::Plugin::parse(
        &bytes,
        if patch { "Override.esp" } else { "Route.esm" }.into(),
    )
    .unwrap()
}

#[test]
fn nav3_handoff_to_terminal_pick() {
    let (mut phys, mut here, mut goal) = field(6400.);
    goal.pos[2] = 420.;
    let id = FormId(697);
    assert!(phys
        .world
        .add_static_box(id.0, [goal.pos[0], goal.pos[1], 245.], [160., 84., 230.]));
    phys.world.update_queries();
    let mut cache = OblivionRuntimeNavCache::default();
    let grid = PathGrids::default();
    let nav = NavGraph::default();
    let params = PathParams::default();
    let mut planner = ExteriorTravel::default();
    let mut queue = PlannedPortalQueue::default();
    let mut windows = 0;
    for _ in 0..120 {
        let eye = (Vec3::from(here.pos) + Vec3::Z * 112.).to_array();
        if let Some(path) = activator_path(
            &mut phys, &grid, &nav, &params, here, goal, id, eye, None, &mut cache,
        ) {
            queue.clear();
            let follower = fnv_nav::Follower::new(path.clone());
            assert_eq!(
                queue.walk_goal_radius(&follower, follower.destination(), 100.),
                4.
            );
            assert!(super::t147c_tests::walk_to_pick(&mut phys, path, 60, id));
            let at = phys.player.as_ref().unwrap().feet;
            let eye = (Vec3::from(at) + Vec3::Z * 112.).to_array();
            assert!(has_surface(&mut phys, id, eye, None));
            assert!(windows >= 2);
            return;
        }
        match planner.advance(
            here,
            goal,
            &grid,
            &nav,
            &params,
            &mut phys,
            Some(&mut cache),
            |_, _, _| Some(Surface::Dry(0.)),
        ) {
            Guidance::Pending => continue,
            Guidance::Prefix(path) => {
                queue.terrain_prefix(Place { pos: path.end().unwrap(), ..here });
                let f = fnv_nav::Follower::new(path.clone());
                assert_eq!(queue.walk_goal_radius(&f, Some(goal), 100.), 16.);
                if !follow_frontier(&mut phys, path) {
                    here.pos = phys.player.as_ref().unwrap().feet;
                    assert!(planner.stalled(&mut phys, here.pos));
                    continue;
                }
                here.pos = phys.player.as_ref().unwrap().feet;
                assert_eq!(planner.land_arrival(here), Some(true));
                windows += 1;
                phys.cells.insert(PhysCell::Exterior(1, 0), default());
            }
            _ => panic!("no terminal stance {here:?}"),
        }
    }
    panic!("no handoff");
}

#[test]
fn nav3_refusal_sealed_then_reopened() {
    let (mut phys, start, goal) = field(6500.);
    let mut cache = OblivionRuntimeNavCache::default();
    let grid = PathGrids::default();
    let nav = NavGraph::default();
    let mut params = PathParams::default();
    params.refused_doors.push(929);
    for y in [-1., 1.] {
        let id = if y > 0. { 932 } else { 933 };
        assert!(phys
            .world
            .add_static_box(id, [512., 2048. + y * 100., 180.], [130., 12., 180.]));
    }
    for (id, x) in [(929, 612.), (931, 412.)] {
        assert!(phys
            .world
            .add_static_box(id, [x, 2048., 180.], [12., 130., 180.]));
    }
    phys.world.update_queries();
    let mut planner = ExteriorTravel::default();
    let mut attempt = |phys: &mut PhysState| {
        planner.advance(
            start,
            goal,
            &grid,
            &nav,
            &params,
            phys,
            Some(&mut cache),
            |_, _, _| Some(Surface::Dry(0.)),
        )
    };
    let mut exhausted = false;
    for _ in 0..550 {
        match attempt(&mut phys) {
            Guidance::Pending => {}
            Guidance::Exhausted => {
                exhausted = true;
                break;
            }
            _ => panic!("escaped sealed wall"),
        }
    }
    assert!(exhausted);
    phys.world.remove_ref(929);
    phys.world.update_queries();
    phys.travel_serial += 1;
    for _ in 0..60 {
        if let Guidance::Prefix(p) = attempt(&mut phys) {
            assert!(p.end().unwrap()[0] > 1000.);
            return;
        }
    }
    panic!("stale denial");
}

// Exercise the live stall feedback rather than teleporting to a sampled span.
fn follow_frontier(phys: &mut PhysState, path: fnv_nav::Path) -> bool {
    follow_join(phys, path, &ExteriorTravel::default(), &[], 16.)
}

pub(super) fn follow_join(
    phys: &mut PhysState,
    path: fnv_nav::Path,
    planner: &ExteriorTravel,
    subs: &[fnv_nav::pathgrid::SubSpaceVolume],
    radius: f32,
) -> bool {
    use nvf_play::player::*;
    let mut f = fnv_nav::Follower::new(path);
    f.arrive_radius = 28.;
    f.goal_radius = radius;
    let mut avoid = crate::steering::AvoidState::default();
    let mut last = phys.player.as_ref().unwrap().feet;
    for frame in 1..=2400 {
        let feet = phys.player.as_ref().unwrap().feet;
        let (dir, target) = match f.steer(feet) {
            fnv_nav::Steer::Walk { dir, target, .. } => (dir, target),
            fnv_nav::Steer::Arrived => return true,
            other => panic!("lost {other:?}"),
        };
        let mut hd = dir[0].atan2(dir[1]);
        let mut mi = MoveIntent {
            forward: 1.,
            ..default()
        };
        steer_pilot_walk_with_context(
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
        planner.constrain_walk(phys, feet, hd, &mut mi, Some(target), subs);
        let step = phys.world.move_character(
            phys.player.as_mut().unwrap(),
            fnv_phys::CharacterInput {
                velocity: velocity(
                    &mi,
                    hd,
                    MoveSpeeds {
                        walk: 86.,
                        run: 150.,
                    },
                ),
                jump: mi.jump,
                ..default()
            },
        );
        if frame % 240 == 0 {
            if distance(feet, last) < 8. {
                eprintln!(
                    "stall {feet:?} to {target:?} input {:?} ground={} contacts={:?}",
                    mi.forward, step.grounded, step.touched
                );
                return false;
            }
            last = feet;
        }
    }
    false
}

#[test]
fn nav3_installed_long_land_only() {
    use crate::navmesh::terrain::{Heights, Reader};
    use fnv_nav::terrain_corridor::{node, Outcome, Search};
    let Ok(root) = std::env::var("NVF_OBLIVION_DATA") else {
        return;
    };
    let data = crate::test_fixtures::data_dir(&root);
    let schema = fnv_esm::Schema::load_dir(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../schemas/oblivion"
    ))
    .unwrap();
    let files = [fnv_esm::Plugin::open(&data.join("Oblivion.esm")).unwrap()];
    let lo = fnv_esm::LoadOrder::new(&files).unwrap();
    let index = fnv_world::WorldIndex::build(&lo, &schema);
    let reader = Reader {
        water: None,
        lo: &lo,
        schema: &schema,
        index: &index,
    };
    let body = fnv_phys::CharacterParams::default();
    let start = node([65906.86, -28276.396, 888.62]);
    let goal = node([158572.86, -18945., 1460.]);
    let mut heights = Heights::default();
    let mut search = Search::new(start, goal, body.max_slope_deg, &[]);
    for _ in 0..1800 {
        let mut budget = 2;
        match search.advance(256, |n| {
            heights.sample(&reader, 60, n, body.swim_depth, true, &mut budget)
        }) {
            Outcome::Pending => continue,
            Outcome::Exhausted => panic!("no guidance across installed terrain"),
            Outcome::Found(path) => {
                assert_eq!(path.first(), Some(&start));
                assert_eq!(path.last(), Some(&goal));
                assert!(path.iter().all(|&n| search.surface(n).z().is_some()));
                return;
            }
        }
    }
    panic!("unbounded planning");
}

#[test]
fn nav3_feedback_changes_the_next_crossing() {
    let (mut phys, start, goal) = field(6200.);
    let mut planner = ExteriorTravel::default();
    let mut cache = OblivionRuntimeNavCache::default();
    let mut next = |p: &mut ExteriorTravel, phys: &mut PhysState| {
        for _ in 0..100 {
            if let Guidance::Prefix(path) = p.advance(
                start,
                goal,
                &PathGrids::default(),
                &NavGraph::default(),
                &PathParams::default(),
                phys,
                Some(&mut cache),
                |_, _, _| Some(Surface::Dry(0.)),
            ) {
                return path.end().unwrap();
            }
        }
        panic!("no alternative")
    };
    let first = next(&mut planner, &mut phys);
    // Insert an obstacle after the route was handed to the controller.
    assert!(phys
        .world
        .add_static_box(954, [655., 2048., 110.], [12., 40., 110.]));
    phys.world.update_queries();
    assert!(planner.stalled(&mut phys, start.pos));
    let next = next(&mut planner, &mut phys);
    assert_ne!(first, next);
    assert!(
        (next[1] - start.pos[1]).abs() > 64.,
        "failed face repeated {next:?}"
    );
}

fn prefix(start: Place, objective: Place, destination: Place) -> RouteProgress {
    RouteProgress::Frontier {
        path: fnv_nav::Path {
            legs: vec![fnv_nav::path::Leg {
                space: start.space,
                points: vec![start.pos, objective.pos],
                door: None,
                corridor: vec![],
                door_stops: vec![],
                hops: vec![],
            }],
            length: distance(start.pos, objective.pos),
            expanded: 0,
            start_snap: 0.,
            goal_snap: 0.,
        },
        objective,
        destination,
    }
}

#[test]
fn nav5_rotated_remapped_progress_and_duplicate_failures() {
    for (axis, world) in [(0, 275), (1, 1327)] {
        let mut feet = Place { space: Space::World(world), pos: [-810., 1294., 5.] };
        let mut end = feet;
        end.pos[axis] += 12000.;
        let mut run = Traversal::default();
        let mut queue = PlannedPortalQueue::default();
        for _ in 0..48 {
            let mut next = feet;
            next.pos[axis] += 200.;
            queue.terrain_prefix(next);
            for attempt in 1..=3 {
                run.install(feet, end, prefix(feet, next, end), true);
                run.fail();
                run.fail();
                assert_eq!(run.retries(), attempt);
                assert!(run.pending("local tile bake"));
                assert!(run.pending("regional price"));
                assert_eq!(run.retries(), attempt);
            }
            run.install(feet, end, prefix(feet, next, end), true);
            assert!(run.intermediate());
            assert!(run.acknowledge(next, end, &queue, None));
            assert!(!run.acknowledge(next, end, &queue, None));
            assert_eq!(run.retries(), 0);
            feet = next;
        }
        let mut tried = vec![];
        for id in 1..=4 {
            run.install(feet, end, prefix(feet, end, end), true);
            assert_eq!(run.refuse(&mut tried, id, "denied", 3), id <= 3);
            run.fail();
            assert_eq!(run.retries(), id as u8);
        }
    }
}

#[test]
fn nav5_live_redirect_bank_and_landing() {
    let (_, start, end) = field(1500.);
    let mut queue = PlannedPortalQueue::default();
    let mut run = Traversal::default();
    let bank = Place { pos: [1000., 2048., 3.5], ..start };
    queue.pending_dive = Some(end);
    run.install(start, end, prefix(start, bank, end), true);
    assert!(run.acknowledge(Place { pos: [1022.,2048.,3.5], ..bank }, end, &queue, None));
    let room = Place { space: Space::Interior(222), ..start };
    run.install(start, end, prefix(start, bank, end), true);
    run.redirect();
    assert!(!run.acknowledge(bank, room, &queue, None));
    let mut walk = prefix(bank, end, room);
    walk.path_mut().legs[0].door = Some(fnv_nav::graph::DoorEdge {
        door: 123, to_door: 454, to: 0, arrival: room.pos, arrival_heading: 0., door_at: Some(end.pos),
    });
    walk.path_mut().legs.push(prefix(room, room, room).into_path().legs.remove(0));
    run.install(bank, room, walk, true);
    run.fail();
    assert_eq!(run.retries(), 1);
    run.crossed(Some(123), room.space);
    assert_eq!(run.retries(), 0);
    run.install(room, room, RouteProgress::Complete(prefix(room, room, room).into_path()), true);
    run.fail();
    run.crossed(Some(123), room.space);
    assert_eq!(run.retries(), 1);
    assert!(!run.intermediate());
    for _ in 0..900 {
        assert!(run.pending("LAND corridor"));
        assert!(run.pending("regional search"));
    }
    assert!(!run.pending("local tile bake"));
}

#[test]
fn nav5_legacy_and_stale_policies() {
    let (_, feet, goal) = field(1030.);
    let mut state = Traversal::default();
    let mut queue = PlannedPortalQueue::default();
    queue.terrain_prefix(goal);
    // Hybrid 16u excludes the same 22u offset accepted at a dive bank.
    state.install(feet, goal, prefix(feet, goal, goal), true);
    let mut outside = goal;
    outside.pos[0] -= 22.;
    assert!(!state.acknowledge(outside, goal, &queue, None));
    state.install(feet, goal, prefix(feet, goal, goal), true);
    assert!(!state.acknowledge(goal, outside, &queue, None));
    assert_eq!(state.retries(), 2);
    // Native/Classic followers keep their original per-observation counting.
    let mut native = Traversal::default();
    native.install(feet, goal, RouteProgress::Complete(prefix(feet, goal, goal).into_path()), false);
    native.fail();
    native.fail();
    assert!(!native.refuse(&mut vec![], 583, "locked", 3));
    assert_eq!(native.retries(), 3);
}

#[test]
fn nav6_gridless_actor_body_frontier_independent_of_player() {
    use crate::ai::{
        exterior::Fleet, step_scripted_ai_with_world_nav, OblivionAiSystemState, OblivionNpcAiState,
    };
    use fnv_sim::FormId;
    let schema = Box::leak(Box::new(
        fnv_esm::Schema::load_dir(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../schemas/oblivion"
        ))
        .unwrap(),
    ));
    for (world, label) in [(8001, "Marche"), (9407, "Hafen")] {
        let files = Box::leak(Box::new([plugin(world, label, false, 3)]));
        let lo = Box::leak(Box::new(fnv_esm::LoadOrder::new(files).unwrap()));
        let index = Box::leak(Box::new(fnv_world::WorldIndex::build(lo, schema)));
        let (mut phys, mut start, mut goal) = field(6000.);
        phys.worldspace = world;
        start.space = Space::World(world);
        goal.space = start.space;
        let player = phys.player.take().unwrap();
        phys.world.remove_character(player);
        let grid = PathGrids::default();
        let id = FormId(world + 100);
        let mut state = OblivionAiSystemState::default();
        state.npcs.insert(
            id,
            OblivionNpcAiState {
                form_id: id,
                cell_id: world + 3,
                space: Some(start.space),
                pos: start.pos,
                authoritative_package_id: Some(FormId(world + 101)),
                current_package: Some(fnv_oblivion::systems::OblivionPackageType::Travel),
                package_target_cell: Some(world + 3),
                package_target_pos: Some(goal.pos),
                move_speed: 160.,
                ..Default::default()
            },
        );
        state.exterior = Fleet::default();
        for frame in 0..150 {
            state.exterior.begin(
                frame,
                1,
                start.space,
                &grid,
                lo,
                schema,
                index,
                &mut state.npcs,
                &phys,
            );
            step_scripted_ai_with_world_nav(
                &mut state,
                1. / 30.,
                |_| (false, false),
                crate::nav::OblivionNavMode::Hybrid,
                start.space,
                Some(&grid),
                Some(&mut phys),
                None,
                |_| &[],
                |_| &[],
                |_| &[],
            );
            assert!(state.pending_completed_packages.is_empty());
            let n = &state.npcs[&id];
            if n.pos[0] > start.pos[0] + 50. {
                break;
            }
        }
        let n = &state.npcs[&id];
        assert_eq!(n.last_route_source, "hybrid_frontier");
        assert!(n.pos[0] > start.pos[0] + 50. && n.pos[0] < goal.pos[0]);
        assert!(n.path_waypoints.iter().all(|w| w[0] < 3000.));
    }
}

#[path = "t152a_water_tests.rs"]
mod t152a_water_tests;
