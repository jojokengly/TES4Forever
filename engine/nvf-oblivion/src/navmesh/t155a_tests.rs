use super::*;
use fnv_phys::CharacterInput;
use nvf_play::player::{swim_velocity, velocity, MoveIntent, MoveSpeeds, SWIM_SPEEDS};

#[test]
fn t155a_installed_ramp() {
    installed(true, false);
}
#[test]
fn t155a_installed_shelf() {
    installed(false, false);
}

#[test]
fn t155a_installed_container() {
    installed(true, true);
}
#[test]
fn t155a_installed_second_shelf() {
    installed(false, true);
}

fn installed(cave: bool, second: bool) {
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

    let params = PathParams {
        max_expanded: 5000,
        ..default()
    };

    let mut sc = nvf_play::script::ScriptState::over_plugins(plugins);

    let world = 60;
    let interior = cave.then_some(0x1498a);
    let space = interior.map_or(Space::World(world), Space::Interior);
    let pos = if cave {
        [-602., 3412., -318.]
    } else if second {
        [-6261., 73514., -108.]
    } else {
        [-6209., 73452., -103.]
    };
    let from = Place { pos, space };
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

    let cell = interior
        .map(FormId)
        .unwrap_or_else(|| sim.refs.world_cell_at(FormId(world), pos).unwrap());
    restore(&mut sc.rt.as_mut().unwrap().game, cell, pos);
    let body = phys.player.as_mut().unwrap();
    body.swimming = cave;
    body.grounded = !cave;
    let ground = phys.ground_below(pos, 12., 128.);
    eprintln!(
        "start {pos:?} water={:?} ground={ground:?}",
        phys.world.water_surface_for(pos)
    );
    if cave {
        let id = FormId(if second { 0x1779bc } else { 0x150a6 });
        let goal = Place {
            space,
            pos: sim.refs.get(id).unwrap().pos,
        };
        let (progress, source) = crate::pilot::route_with_portal_queue(
            &mut default(),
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
        )
        .unwrap();
        let mut f = fnv_nav::Follower::new(progress.path().clone());
        eprintln!("route {source} {:?}", f.path.legs[0].points);
        let mut touch = Vec::new();
        for i in 0..240 {
            let feet = phys.player.as_ref().unwrap().feet;
            let Some((h, p, forward)) = swim_control(&phys, &mut f, feet, 0., 0., 10.) else {
                break;
            };
            let [x, y, vertical] = swim_velocity(
                &MoveIntent {
                    forward,
                    ..default()
                },
                h,
                p,
                SWIM_SPEEDS,
            );
            if i % 60 == 0 {
                let c = phys.player.as_ref().unwrap();
                let mut filter = navmesh_bake_filter(&[]);
                filter.no_dynamic = false;
                let hit = phys.world.queries_no_hitvol().sweep_capsule(
                    feet,
                    f.path.legs[0].points[f.next],
                    c.params.radius,
                    c.params.height,
                    &filter,
                );
                eprintln!(
                    "tick={i} feet={feet:?} next={} pitch={p} sweep={hit:?}",
                    f.next
                );
            }
            let step = phys.world.move_character(
                phys.player.as_mut().unwrap(),
                CharacterInput {
                    velocity: [x, y],
                    vertical,
                    ..default()
                },
            );
            touch = step.touched;
        }
        let feet = phys.player.as_ref().unwrap().feet;
        assert!(
            dist(pos, feet) < 24.,
            "expected the original collision {touch:?}"
        );
        let mut recovery = SwimRecovery::default();
        let suffix = f.path.legs[0].points[2..].to_vec();
        assert!(recovery.repair(Hybrid, &mut phys, &grid, &mut f));
        assert!(f.path.legs[0].points.ends_with(&suffix));
        eprintln!("repaired {:?}", f.path.legs[0].points);
        follow_to(
            &mut phys,
            f.path,
            100.,
            &mut sc.rt.as_mut().unwrap().game,
            Some(id),
        );
        let end = phys.player.as_ref().unwrap();
        assert!(end.grounded && !end.swimming && distance_xy(end.feet, goal.pos) <= 100.);
    } else {
        let id = FormId(if second { 0xa0c7 } else { 0xac544 });
        let goal = Place {
            space,
            pos: sim.refs.get(id).unwrap().pos,
        };
        // Replay the first live surface waypoint from the grounded contact.
        let target = if second {
            [-6224., 73552., -102.5]
        } else {
            [-6160., 73424., -102.5]
        };
        let mut mi = MoveIntent {
            forward: 1.,
            ..default()
        };
        let hd = (target[0] - pos[0]).atan2(target[1] - pos[1]);
        crate::pilot::constrain_route_intent(
            &mut phys,
            pos,
            hd,
            &mut mi,
            Some(target),
            grid.subspaces_in(space),
        );
        eprintln!("after safety {mi:?}");
        assert_eq!(mi.forward, 0.);
        assert!(wade_departure(
            Hybrid, &mut phys, &grid, space, hd, target, &mut mi
        ));
        for _ in 0..120 {
            let c = phys.player.as_ref().unwrap();
            let at = c.feet;
            if c.swimming && dist(at, target) < 10. {
                let prefix =
                    surface_prefix(&mut phys, &grid, Place { space, pos: at }, goal, &params)
                        .expect("swimmer joins installed surface window");
                let finish = *prefix.legs[0].points.last().unwrap();
                eprintln!("window {at:?} to {finish:?}");
                follow(&mut phys, prefix, 16., &mut sc.rt.as_mut().unwrap().game);
                assert!(dist(phys.player.as_ref().unwrap().feet, finish) < 45.);
                return;
            }
            let [x, y, z] = if c.swimming {
                swim_velocity(
                    &MoveIntent {
                        forward: 1.,
                        ..default()
                    },
                    hd,
                    0.,
                    SWIM_SPEEDS,
                )
            } else {
                if at != pos {
                    mi = MoveIntent {
                        forward: 1.,
                        ..default()
                    };
                    crate::pilot::constrain_route_intent(
                        &mut phys,
                        at,
                        hd,
                        &mut mi,
                        Some(target),
                        grid.subspaces_in(space),
                    );
                    if mi.forward == 0. {
                        assert!(
                            wade_departure(Hybrid, &mut phys, &grid, space, hd, target, &mut mi),
                            "at={at:?}"
                        );
                    }
                }
                assert!(crate::navmesh::water_stride_safe(
                    &phys,
                    hd,
                    0.,
                    &mi,
                    Some(target)
                ));
                let [x, y] = velocity(&mi, hd, MoveSpeeds::OBSERVED);
                [x, y, 0.]
            };
            let step = phys.world.move_character(
                phys.player.as_mut().unwrap(),
                CharacterInput {
                    velocity: [x, y],
                    vertical: z,
                    ..default()
                },
            );
            assert!(phys.water_safe(at, step.feet));
        }
        panic!(
            "failed to swim to {target:?} {:?}",
            phys.player.as_ref().unwrap().feet
        );
    }
}

#[test]
fn t155a_chamber_sweep_stops_and_missing_geometry() {
    use fnv_nav::{DoorStop, Follower, LedgeHop, OblivionNavMode::ClassicPgrd};
    for (cell, axis, level) in [(331, 0, 140.), (822, 1, -220.)] {
        let mut phys = scene();
        phys.reset(Active::Interior(cell));
        let space = Space::Interior(cell);
        let grid = PathGrids::default();
        let at = |d, z| {
            let mut p = [100., 200., level + z];
            p[axis] += d;
            p
        };
        let start = at(0., -300.);
        let end = at(180., -145.);
        let dry = at(300., 10.);
        phys.player = Some(phys.world.add_character(0, default(), start));
        phys.player.as_mut().unwrap().swimming = true;
        let mut f = Follower::new(path(
            space,
            vec![start, at(0., -230.), end, dry, at(360., 10.)],
            0,
        ));
        let base = f.clone();
        let attempt = |p: &mut PhysState, f: &mut Follower| {
            SwimRecovery::default().repair(Hybrid, p, &grid, f)
        };
        let mut half = [250., 250., 6.];
        half[axis] = 40.;
        phys.world.add_static_box(cell + 1, at(0., -160.), half);
        phys.world.update_queries();
        assert!(!attempt(&mut phys, &mut f));
        phys.world
            .set_water(fnv_phys::WaterArea::Interior, Some(level));
        assert!(!attempt(&mut phys, &mut f));
        phys.cells.insert(PhysCell::Interior(cell), default());
        assert!(!SwimRecovery::default().repair(ClassicPgrd, &mut phys, &grid, &mut f));
        f.path.legs[0].door_stops.push(DoorStop {
            door: cell + 2,
            point: 1,
        });
        assert!(!attempt(&mut phys, &mut f));
        f = base.clone();
        f.path.legs[0].hops.push(LedgeHop { point: 0, up: true });
        assert!(!attempt(&mut phys, &mut f));
        f = base.clone();
        f.path.legs[0].door_stops.push(DoorStop {
            door: cell + 2,
            point: 3,
        });
        f.path.legs[0].hops.push(LedgeHop {
            point: 3,
            up: false,
        });
        let mut recovery = SwimRecovery::default();
        assert!(recovery.repair(Hybrid, &mut phys, &grid, &mut f));
        assert_eq!(phys.player.as_ref().unwrap().feet, start);
        let leg = &f.path.legs[0];
        assert_eq!(leg.points[leg.door_stops[0].point], dry);
        assert_eq!(leg.points[leg.hops[0].point], dry);
        assert!(leg.points.ends_with(&[end, dry, at(360., 10.)]));
        assert!(!recovery.repair(Hybrid, &mut phys, &grid, &mut base.clone()));
        for ticks in [1, 2, 4] {
            let mut body = phys.player.clone().unwrap();
            let mut plan = f.clone();
            let (mut hd, mut pitch) = (0., 0.);
            for _ in 0..200 {
                let Some((h, p, forward)) =
                    swim_control(&phys, &mut plan, body.feet, hd, pitch, 0.1 * ticks as f32)
                else {
                    break;
                };
                (hd, pitch) = (h, p);
                let intent = MoveIntent {
                    forward,
                    walk: swim_walk(&plan, body.feet, ticks as f32 / 60.),
                    ..default()
                };
                let [x, y, vertical] = swim_velocity(&intent, h, p, SWIM_SPEEDS);
                for _ in 0..ticks {
                    let _ = phys.world.plan_move(
                        &mut body,
                        CharacterInput {
                            velocity: [x, y],
                            vertical,
                            ..default()
                        },
                    );
                }
            }
            assert!(
                dist(body.feet, end) <= 10.,
                "ticks={ticks} feet={:?} path={:?}",
                body.feet,
                leg.points
            );
        }
        phys.world
            .add_static_box(cell + 3, at(0., -160.), [4000., 4000., 6.]);
        phys.world.update_queries();
        f = base.clone();
        assert!(!attempt(&mut phys, &mut f));
        assert_eq!(base, f);
    }
}
