use super::*;
use fnv_nav::{pathgrid::PathGrids, NavGraph};
#[test]
fn t145d_installed() {
    let Ok(root) = std::env::var("NVF_OBLIVION_DATA") else {
        return;
    };
    let data = std::path::Path::new(&root).to_path_buf();
    let data = if data.join("Oblivion.esm").is_file() {
        data
    } else {
        data.join("Data")
    };
    let schemas = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    nvf_assets::data::set_oblivion_game(true);
    let plugins = Box::leak(Box::new([
        fnv_esm::Plugin::open(&data.join("Oblivion.esm")).unwrap(),
        fnv_esm::Plugin::open(&data.join("DLCFrostcrag.esp")).unwrap(),
    ]));
    let lo = Box::leak(Box::new(fnv_esm::LoadOrder::new(plugins).unwrap()));
    let schema = Box::leak(Box::new(
        fnv_esm::Schema::load_dir(schemas.join("oblivion")).unwrap(),
    ));
    let index = Box::leak(Box::new(fnv_world::WorldIndex::build(lo, schema)));
    let assets = nvf_assets::data::GameData::open_for_plugins(
        &data,
        &["Oblivion.esm", "DLCFrostcrag.esp"],
        &schemas.join("nif"),
    )
    .unwrap();
    let mut nav = NavGraph::default();
    let grid = PathGrids::load(lo, schema, index, &mut nav);
    let sim = nvf_play::sim::SimState::new_with_mod_roots(lo, schema, index, &[]);

    use fnv_nav::Space::World;
    let world = 60;
    let at = |id| sim.refs.get(FormId(id)).unwrap().pos;
    let reported = [119681.9, 80685.52, 6732.9233];
    let far = [114441.5, 91858.555, 7101.533];
    let near = [125966., 43043., 1730.];
    let mine = at(0x17553);
    let mt = at(0x188f45);
    let spire = at(0x1000d51);
    let sc = nvf_play::script::ScriptState::over_plugins(plugins);
    let initial = &sc.rt.as_ref().unwrap().game;
    let mut failures = vec![];
    for (pos, to) in [
        (reported, at(0x177b1)),
        (far, at(0x177b1)),
        (far, at(0x31422)),
        (near, at(0x177b1)),
        (near, at(0x31422)),
        (mine, mt),
        (mt, spire),
        ([47585., 154740., 28797.], mt),
        ([47622., 154740., 28837.], spire),
    ] {
        use fnv_game::snapshot_serde::{snapshot_from_slice, snapshot_to_vec};
        let snap = snapshot_from_slice(&snapshot_to_vec(&initial.snapshot()).unwrap()).unwrap();
        let w =
            fnv_sim::World::restore(initial.world.forms, initial.world.placed, &snap.sim).unwrap();
        let game =
            &mut fnv_game::Game::restore(initial.data, w, initial.cfg.clone(), &snap).unwrap();
        let dest = World(world);
        let mut phys = PhysState::default();
        phys.world = nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(
            Default::default(),
        ));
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
        phys.set_world(&play, world);
        let ctx = nvf_play::phys::LoadCtx {
            d: &play,
            sim: &sim,
            data: Some(&assets),
        };

        for (x, y) in nvf_play::phys::cells::wanted(fnv_world::cell_of(pos[0], pos[1])) {
            phys.load(&ctx, nvf_play::phys::cells::PhysCell::Exterior(x, y));
        }
        phys.player = Some(phys.world.add_character(0, default(), pos));
        phys.world.update_queries();
        let start = Place {
            space: World(world),
            pos,
        };
        let goal = Place {
            space: dest,
            pos: to,
        };
        let params = fnv_nav::PathParams {
            opens_doors: true,
            max_expanded: 5000,
            ..default()
        };
        let mut cache = crate::navmesh::OblivionRuntimeNavCache::default();
        assert!(phys.world.fixed_bounds().is_some() && phys.ready_at(pos));

        let mut queue = Default::default();
        if pos == far || to == at(0x177b1) {
            let mut live = params.clone();
            let open = collect_openable_doors(game, &phys);
            exclude_unusable_oblivion_doors(&grid, &nav, game, start, goal, &[], &mut live);
            let mut q = PlannedPortalQueue::default();
            let mut failed = None;
            let plan = route_for_mode_with_portal_queue(
                &mut q, crate::nav::OblivionNavMode::Hybrid, &grid, start, goal,
                &live, &nav, &mut phys, Some(&mut cache), &open, &mut failed,
            );
            eprintln!("NAV2 from={pos:?} goal={to:?} refused={} target_refused={} open={} failed={failed:?} live={:?}",
                live.refused_doors.len(), live.refused_doors.contains(&0x177b1), open.len(),
                plan.as_ref().map(|(p,s)| (s,p.end(),p.expanded)));
            assert!(!live.refused_doors.is_empty());
            if pos == far { assert_eq!(plan.unwrap().1,"road_prefix"); }
            let floor = phys.ground_below(pos, 48., 512.);
            let raw = grid.local_approach(start,goal,&live,&nav).unwrap();
            let mut q=PlannedPortalQueue::default();
            let actual = route_with_portal_queue(&mut q,crate::nav::OblivionNavMode::Hybrid,index,&grid,start,goal,&live,&nav,&mut phys,Some(&mut cache),&open,&mut None);
            eprintln!("NAV2 floor={:?} start={:?} terminal={:?}",floor.map(|f|(f.owner,f.point)),raw.legs[0].points.iter().take(4).collect::<Vec<_>>(),actual.as_ref().map(|(p,src)| (src,match p {
                RouteProgress::Frontier{objective,..}=>Some(*objective),RouteProgress::Complete(_)=>None,
            })));
            if pos == far {
                let (progress,source)=actual.as_ref().unwrap();
                assert_eq!(*source,"road_prefix");
                let RouteProgress::Frontier{objective,destination,path}=progress else {panic!("missing admitted road")};
                assert_eq!(destination,&goal);
                assert_eq!(path.end(),Some(objective.pos));
                assert!(phys.ready_at(objective.pos));
                assert!(distance(objective.pos,to)+512.<distance(pos,to));
            }
            if pos == reported {
                assert!(matches!(actual,Err(RouteFailure::Blocked { .. } | RouteFailure::NoValidApproach { .. }) | Ok((RouteProgress::Frontier { .. },_))));
                continue;
            }
        }
        let result = route_for_mode_with_portal_queue(
            &mut queue,
            crate::nav::OblivionNavMode::Hybrid,
            &grid,
            start,
            goal,
            &params,
            &nav,
            &mut phys,
            Some(&mut cache),
            &[],
            &mut None,
        );
        eprintln!(
            "{pos:?}->{to:?} {:?} frontier={:?}",
            result.as_ref().map(|(p, s)| (
                s,
                p.end(),
                p.legs[0].points.iter().take(7).collect::<Vec<_>>()
            )),
            queue.frontier_radius()
        );
        let Ok((mut path, _)) = result else {
            failures.push(pos);
            continue;
        };
        if pos == far {
            let mut end = path.end().unwrap();
            assert!(queue.frontier_radius().is_some());
            // Each endpoint is a fresh planner fixture. No inference that
            // unloaded intercell travel physically completed in this test.
            assert_eq!(queue.surface_frontier().unwrap().pos, end);
            for _ in 0..10 {
                if distance(end, to) < 2400. {
                    break;
                }
                for (x, y) in nvf_play::phys::cells::wanted(fnv_world::cell_of(end[0], end[1])) {
                    phys.load(&ctx, nvf_play::phys::cells::PhysCell::Exterior(x, y));
                }
                phys.world.update_queries();
                phys.world
                    .place_character(phys.player.as_mut().unwrap(), end);
                let again = route_for_mode_with_portal_queue(
                    &mut queue,
                    crate::nav::OblivionNavMode::Hybrid,
                    &grid,
                    Place { pos: end, ..start },
                    goal,
                    &params,
                    &nav,
                    &mut phys,
                    Some(&mut cache),
                    &[],
                    &mut None,
                );
                eprintln!(
                    "replan {end:?} {:?}",
                    again.as_ref().map(|(p, s)| (p.end(), s))
                );
                let Ok((p, _)) = again else {
                    break;
                };
                end = p.end().unwrap();
            }
            if distance(end, to) > 2400. {
                failures.push(pos);
            }

            if distance(path.end().unwrap(), to) + 4096. > distance(pos, to) {
                failures.push(pos);
            }
        }
        if pos == near {
            assert!(add_hinge_stop_with_game(
                &mut path,
                &sim.world,
                None,
                &mut phys,
                &[]
            ));
            if to == at(0x177b1) {
                let stops = &path.legs[0].door_stops;
                assert_eq!(
                    stops.iter().map(|d| d.door).collect::<Vec<_>>(),
                    [0x955fb, 0x18919a]
                );
                let mut refused = path.clone();
                assert!(!add_hinge_stop_with_game(
                    &mut refused,
                    &sim.world,
                    Some(game),
                    &mut phys,
                    &[stops[1].door]
                ));
            }
            if !track(&mut phys, path.clone(), 60, game) {
                failures.push(pos);
                continue;
            }
            if to == at(0x177b1) {
                let feet = phys.player.as_ref().unwrap().feet;
                let door = FormId(0x31422);
                let mut now = Place { pos: feet, ..start };
                let pivot = Place {
                    pos: at(door.0),
                    ..start
                };
                let stance = crate::navmesh::load_door_approach(
                    &sim.world, &mut phys, &grid, now, pivot, door,
                )
                .unwrap_or(pivot);
                let next = route_for_mode_with_portal_queue(
                    &mut queue,
                    crate::nav::OblivionNavMode::Hybrid,
                    &grid,
                    now,
                    stance,
                    &params,
                    &nav,
                    &mut phys,
                    Some(&mut cache),
                    &[],
                    &mut None,
                );
                eprintln!(
                    "house from {feet:?} to {stance:?} {:?}",
                    next.as_ref().map(|(p, s)| (p.end(), s))
                );
                if let Ok((p, _)) = next {
                    if !track(&mut phys, p, 60, game) {
                        failures.push(pos);
                        continue;
                    }
                }
                now.pos = phys.player.as_ref().unwrap().feet;
                eprintln!(
                    "house feet {:?} hit {}",
                    now.pos,
                    crate::navmesh::first_hit_door(&mut phys, now.pos, pivot.pos, door)
                );
                if !crate::navmesh::first_hit_door(&mut phys, now.pos, pivot.pos, door) {
                    failures.push(pos);
                    continue;
                }
                let cell = sim.refs.world_cell_at(FormId(world), now.pos).unwrap();
                game.set_actor_place(FormId::PLAYER_REF, Some(cell), now.pos, 0.)
                    .unwrap();
                assert_eq!(
                    game.activate(FormId::PLAYER_REF, door, fnv_game::game::ActMode::Hand)
                        .unwrap()["result"],
                    "teleported"
                );
            }
        }
        if pos[1] > 150000. || pos == mine {
            assert_eq!(path.end(), Some(goal.pos));
            if pos != mt {
                assert!(path.legs[0]
                    .points
                    .iter()
                    .all(|q| distance(*q, [47709.93, 154724.59, 28930.]) > 1.));
            }

            for hz in [60, 30] {
                if let Some(c) = phys.player.take() {
                    phys.world.remove_character(c);
                }
                phys.world.set_step(1. / hz as f32);
                phys.player = Some(phys.world.add_character(0, default(), pos));
                phys.world.update_queries();
                if !track(&mut phys, path.clone(), hz, game) {
                    failures.push(pos);
                }
            }
        }
    }
    assert!(failures.is_empty(), "{failures:?}");
}
// Long alternates are verified through the first streamed cell handoff,
// separately from the exact end-of-route assertion. No simulation of
// arrival or goal effects at the handoff.
fn track(
    phys: &mut PhysState,
    path: fnv_nav::Path,
    hz: usize,
    game: &mut fnv_game::Game<'_>,
) -> bool {
    use crate::navmesh::{climb_input, climb_leg, prepare_climb};
    use nvf_play::player::*;
    let goal = *path.legs[0].points.last().unwrap();
    let mut f = fnv_nav::Follower::new(path);
    f.arrive_radius = 28.;
    f.goal_radius = 28.;
    let mut avoid = crate::steering::AvoidState::default();
    // Allow long installed routes the same 150 units/s plus turns.
    let ticks = hz * 150;
    let reach = if f.path.length < 300. { 30. } else { 100. };
    let mut prev = phys.player.as_ref().unwrap().feet;
    let mut stalled = 0;
    for frame in 0..ticks {
        let c = phys.player.as_ref().unwrap();
        let feet = c.feet;
        let swim = c.swimming;
        if (feet[0] - goal[0]).hypot(feet[1] - goal[1]) < reach && (feet[2] - goal[2]).abs() < 40. {
            return true;
        }
        if !phys.ready_at(feet) {
            eprintln!("stream boundary {feet:?}");
            return false;
        }
        if f.path.length > 40000.
            && frame > 0
            && fnv_world::cell_of(feet[0], feet[1])
                != fnv_world::cell_of(f.path.legs[0].points[0][0], f.path.legs[0].points[0][1])
        {
            eprintln!("alternate: walked loaded departure to {feet:?}");
            return true;
        }
        prepare_climb(&mut f);
        let (dir, target) = match f.steer(feet) {
            fnv_nav::Steer::Walk { dir, target, .. } => (dir, target),
            fnv_nav::Steer::Door(_) if f.path.legs[0].door.is_some() => return true,
            fnv_nav::Steer::OpenDoor { door, .. } => {
                activate_gate(phys, door, game);
                f.door_opened();
                continue;
            }
            other => {
                eprintln!("lost {other:?} at {feet:?}");
                return false;
            }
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
                1. / hz as f32,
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
        let step = phys.world.move_character(
            phys.player.as_mut().unwrap(),
            fnv_phys::CharacterInput {
                velocity: [x, y],
                vertical: z,
                jump: mi.jump,
                ..default()
            },
        );

        if frame < 2 {
            eprintln!(
                "{hz} frame {frame} {feet:?} target {target:?} velocity {x},{y} to {:?} grounded={} sliding={}",
                step.feet, step.grounded, step.sliding
            );
        }
        if frame % hz == hz - 1 {
            if distance(prev, feet) < 8. {
                stalled += 1;
            } else {
                stalled = 0;
            }
            if stalled >= 3 {
                let filter = player_filter(phys);
                let hit = phys.world.queries_no_hitvol().ray(
                    [feet[0], feet[1], feet[2] + 45.],
                    [0., 0., -1.],
                    100.,
                    &filter,
                );
                eprintln!(
                    "pin {hz} frame {frame} feet={feet:?} target={target:?} steer={dir:?} velocity={x},{y} step={:?} grounded={} sliding={} touched={:?} floor={hit:?}",
                    step.feet, step.grounded, step.sliding, step.touched
                );
                return false;
            }
            prev = feet;
        }
    }
    false
}
pub(crate) fn activate_gate(phys: &mut PhysState, id: u32, game: &mut fnv_game::Game<'_>) {
    let gate = FormId(id);
    let feet = phys.player.as_ref().unwrap().feet;
    let p = FormId::PLAYER_REF;
    let cell = game.world.placed.world_cell_at(FormId(60), feet).unwrap();
    game.set_actor_place(p, Some(cell), feet, 0.).unwrap();
    assert!(distance(feet, game.world.placed.get(gate).unwrap().pos) < 150.);
    assert!(!game.door_locked_against(p, gate));
    let result = game
        .activate(p, gate, fnv_game::game::ActMode::Hand)
        .unwrap();
    assert!(game.world.peek(gate).is_some_and(|s| s.open), "{result:?}");
    // Sample the winning animation at the end of opening, with collision solid.
    let d = phys.doors.get_mut(&id).unwrap();
    let time = d.timing().unwrap().open_end;
    let anim = &d.bodies.anim;
    let (open, _) = anim.door().unwrap();
    for (object, block, body) in &d.bodies.objects {
        let node = anim.node_to_root(Some(open), time, *block).unwrap();
        phys.world
            .pose_ref_object(&d.pose, *object, &node.iso, body);
    }
    d.shown = Some((true, time));
    phys.world.update_queries();
}
#[test]
fn t145d_remapped_split_road_requires_live_continuation() {
    use fnv_world::pathgrid::{PathGrid, PathGridPoint};
    use nvf_play::phys::cells::{PhysCell, Space as Live};
    for (world, axis) in [(701, 0), (2753, 1)] {
        let space = Space::World(world);
        let at = |x: f32| {
            let mut pos = [x, 800., 0.];
            pos.swap(0, axis);
            Place { space, pos }
        };
        let from = at(1024.);
        let goal = at(8448.);
        let road = |enabled| {
            let points = (0..=15)
                .map(|i| PathGridPoint {
                    pos: at(1024. + i as f32 * 512.).pos,
                    connection_count: 1,
                    auto_generated: false,
                    enabled: enabled || i != 6,
                })
                .collect();
            let adjacency = (0..=15)
                .map(|i| match i {
                    13 => vec![12],
                    15 => vec![14],
                    _ => vec![i + 1],
                })
                .collect();
            PathGrids::assemble(
                std::collections::BTreeMap::from([(
                    world + 1,
                    PathGrid {
                        cell: world + 1,
                        form_id: world + 2,
                        points,
                        adjacency,
                        inter_cell: vec![],
                        ref_links: vec![],
                    },
                )]),
                |_| Some(space),
            )
        };
        let mut phys = scene();
        phys.space = Live::Exterior;
        phys.worldspace = world;
        phys.cells.insert(PhysCell::Exterior(0, 0), default());
        let params = fnv_nav::PathParams {
            opens_doors: true,
            max_expanded: 5000,
            ..default()
        };
        let nav = NavGraph::default();
        let grid = road(true);
        let plan = |phys: &mut PhysState, g: &PathGrids, p: &fnv_nav::PathParams| {
            road_prefix(g, &nav, from, goal, p, phys, &[])
        };
        let prefix = plan(&mut phys, &grid, &params).unwrap();
        assert_eq!(prefix.end(), Some(at(7680.).pos));
        assert_ne!(prefix.end(), Some(goal.pos));
        assert!(plan(&mut phys, &road(false), &params).is_none());
        let id = world + 3;
        let denied = fnv_nav::PathParams { refused_doors: vec![id], ..params.clone() };
        let mut distant = at(1600.).pos;
        distant[1-axis] += 400.;
        distant[2] += 60.;
        assert!(phys.world.add_static_box(id, distant, [40., 40., 70.]));
        phys.world.update_queries();
        let open = plan(&mut phys, &grid, &denied).expect("unrelated refusal");
        assert_eq!(open.end(), prefix.end());
        phys.world.remove_ref(id);
        let mut across = at(1300.).pos;
        across[2] += 60.;
        assert!(phys.world.add_static_box(id, across, [40., 40., 70.]));
        phys.world.update_queries();
        assert!(road_prefix(&grid, &nav, from, goal, &denied, &mut phys, &[id]).is_none());
        let (x, y) = fnv_world::cell_of(goal.pos[0], goal.pos[1]);
        phys.cells.insert(PhysCell::Exterior(x, y), default());
        assert!(plan(&mut phys, &grid, &params).is_none());
    }
}
#[test]
fn t145d_traverse_needs_relief_and_clearance() {
    use nvf_play::phys::cells::{PhysCell, Space as Live};
    for axis in [0, 1] {
        let at = |x: f32, y: f32, z: f32| {
            let mut a = [x, y, z];
            a.swap(0, axis);
            a
        };
        let feet = at(2016., 2016., 6.);
        let target = at(2200., 2016., 190.);
        let heading = if axis == 0 {
            std::f32::consts::FRAC_PI_2
        } else {
            0.
        };
        let build = |relief: bool| {
            let mut phys = scene();
            phys.space = Live::Exterior;
            phys.cells.insert(PhysCell::Exterior(0, 0), default());
            let heights = (0..33 * 33)
                .map(|i| {
                    let [x, y, _] = at((i % 33) as f32 * 128., (i / 33) as f32 * 128., 0.);
                    (x - 2016.) * (if relief && y >= 2176. { 0.97 } else { 1.12 })
                })
                .collect::<Vec<_>>();
            phys.world.add_terrain((0, 0), &heights);
            phys.world
                .place_character(phys.player.as_mut().unwrap(), feet);
            phys.player.as_mut().unwrap().grounded = true;
            phys.world.update_queries();
            phys
        };
        let mut phys = build(true);
        assert!(terrain_traverse(&mut phys, heading, target, &[]).is_some());
        assert_eq!(phys.player.as_ref().unwrap().feet, feet);
        assert!(terrain_traverse(&mut build(false), heading, target, &[]).is_none());
        // Replace the clear relief strip with a sealed lateral wall.
        let mut wall = build(true);
        wall.world
            .add_static_box(19, at(2016., 2060., 60.), at(450., 5., 500.));
        wall.world.update_queries();
        assert!(terrain_traverse(&mut wall, heading, target, &[]).is_none());
        phys.space = Live::Interior(123);
        assert!(terrain_traverse(&mut phys, heading, target, &[]).is_none());
        assert!(terrain_traverse(&mut scene(), heading, target, &[]).is_none());
    }
}

#[test]
fn t145d_two_hinges_use_winning_access() {
    for (base, title, dir) in [(0x4200u32, "Yard", 1.), (0x6900, "Hof", -1.)] {
        let at = |x: f32| [1500. + dir * x, 1100., 0.];
        let cell = base + 1;
        let world = base + 2;
        let ids = [base + 3, base + 4];
        let plugin = |patch: bool| {
            let mut data = if patch {
                header(true, &["Field.esm"])
            } else {
                header(true, &[])
            };
            let mut refs = Vec::new();
            for (i, id) in ids.into_iter().enumerate() {
                if patch && i == 0 {
                    continue;
                }
                let [x, y, z] = at(100. + 200. * i as f32);
                let mut body = sub(b"NAME", &base.to_le_bytes());
                body.extend(sub(
                    b"DATA",
                    &[x, y, z, 0., 0., 0.]
                        .into_iter()
                        .flat_map(f32::to_le_bytes)
                        .collect::<Vec<_>>(),
                ));
                if patch {
                    let mut lock = [0; 12];
                    lock[0] = 100;
                    body.extend(sub(b"XLOC", &lock));
                }
                refs.extend(rec(b"REFR", id, &body, true));
            }
            if !patch {
                data.extend(grup_top(
                    b"DOOR",
                    &rec(
                        b"DOOR",
                        base,
                        &sub(b"FULL", format!("{title}\0").as_bytes()),
                        true,
                    ),
                    true,
                ));
            }
            let placed = group(cell, 6, &group(cell, 8, &refs, true), true);
            let exterior = [
                rec(
                    b"CELL",
                    cell,
                    &[sub(b"DATA", &[0]), sub(b"XCLC", &[0; 8])].concat(),
                    true,
                ),
                placed,
            ]
            .concat();
            data.extend(grup_top(
                b"WRLD",
                &[
                    rec(b"WRLD", world, &sub(b"EDID", b"Field\0"), true),
                    group(world, 1, &exterior, true),
                ]
                .concat(),
                true,
            ));
            fnv_esm::Plugin::parse(&data, if patch { "Patch.esp" } else { "Field.esm" }.into())
                .unwrap()
        };
        let path = || fnv_nav::Path {
            legs: vec![fnv_nav::Leg {
                space: Space::World(world),
                points: vec![at(0.), at(200.), at(400.)],
                corridor: vec![],
                door: None,
                door_stops: vec![],
                hops: vec![],
            }],
            length: 400.,
            expanded: 0,
            start_snap: 0.,
            goal_snap: 0.,
        };
        let mut phys = scene();
        for (i, id) in ids.into_iter().enumerate() {
            let [x, y, _] = at(100. + i as f32 * 200.);
            phys.world.add_static_box(id, [x, y, 80.], [4., 70., 80.]);
        }
        phys.world.update_queries();
        for patch in [false, true] {
            let mut plugins = vec![plugin(false)];
            if patch {
                plugins.push(plugin(true));
            }
            let sc = ScriptState::over_plugins(&plugins);
            let game = &sc.rt.as_ref().unwrap().game;
            let mut p = path();
            assert_eq!(game.world.lock_of(FormId(ids[1])).is_some(), patch);
            assert_eq!(
                add_hinge_stop_with_game(&mut p, &game.world, Some(game), &mut phys, &[]),
                !patch
            );
            if !patch {
                assert_eq!(
                    p.legs[0]
                        .door_stops
                        .iter()
                        .map(|s| s.door)
                        .collect::<Vec<_>>(),
                    ids
                );
                assert!(!add_hinge_stop(
                    &mut path(),
                    &game.world,
                    &mut phys,
                    &ids[1..]
                ));
            }
        }
    }
}
