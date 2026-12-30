use super::*;
use nvf_play::phys::{cells::PhysCell, LoadCtx};

fn route(
    grid: &PathGrids,
    nav: &NavGraph,
    phys: &mut PhysState,
    from: Place,
    goal: Place,
    params: &PathParams,
) -> Result<Path, crate::pilot::RouteFailure> {
    let mut cache = OblivionRuntimeNavCache::default();
    let result = crate::pilot::route_for_mode_with_portal_queue(
        &mut Default::default(),
        crate::nav::OblivionNavMode::Hybrid,
        grid,
        from,
        goal,
        params,
        nav,
        phys,
        Some(&mut cache),
        &[],
        &mut None,
    );
    result.map(|(p, _)| p)
}

#[test]
fn t127_installed() {
    let Some(root) = std::env::var_os("NVF_OBLIVION_DATA") else {
        return;
    };
    use std::path::Path as FsPath;
    let dir = FsPath::new(&root).join("Data");
    let schemas = FsPath::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    nvf_assets::data::set_oblivion_game(true);
    let mut names = vec!["Oblivion.esm"];
    if dir.join("Knights.esp").is_file() {
        names.push("Knights.esp");
    }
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

    if names.len() < 2 {
        return;
    }
    let params = PathParams {
        max_expanded: 5000,
        ..default()
    };
    for (cell, steps) in [
        (0x1001850, vec![(0x1857, 0x1856)]),
        (
            0x1001e1a,
            vec![
                (0x1e25, 0x1e21),
                (0x1e21, 0x1e22),
                (0x1e21, 0x1e24),
                (0x1e21, 0x1e29),
                (0x1e27, 0x1e22),
            ],
        ),
        (0x10024be, vec![(0x24c2, 0x24bf)]),
    ] {
        let space = Space::Interior(cell);
        let rf = |id: u32| sim.refs.get(fnv_sim::FormId(0x1000000 + id)).unwrap();
        let stance = |id| {
            let r = rf(id);
            r.teleport.map_or(r.pos, |t| {
                sim.refs.get(t.door).unwrap().teleport.unwrap().pos
            })
        };
        for (first, last) in steps {
            let pos = stance(first);
            let end = stance(last);
            let world = 60;
            let interior = Some(cell);
            let mut phys = PhysState::default();
            phys.world =
                nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(default()));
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

            phys.reset(nvf_play::phys::cells::Space::Interior(cell));
            phys.load(&ctx, PhysCell::Interior(cell));
            phys.player = Some(phys.world.add_character(0, default(), pos));
            phys.world.update_queries();

            let start = Place { space, pos };
            let goal = Place { space, pos: end };
            let result = route(&grid, &nav, &mut phys, start, goal, &params);
            match first {
                0x1857 => {
                    assert_eq!(phys.world.water_surface_for(pos), Some(660.));
                    let lower = Place {
                        space,
                        pos: [5190.4, 514.4, 996.],
                    };
                    let upper = Place {
                        space,
                        pos: [5170.2, 514.4, 1304.],
                    };
                    assert!(!submerged(&phys, start, lower));
                    assert!(!swim(&mut phys, &grid, space, lower.pos, upper.pos));
                    assert!(result.is_err());
                    // Only the lower, actually flooded portion is swimmable.
                    let wet = grid
                        .enabled_points()
                        .filter(|p| p.space == space && p.pos[2] < 530.)
                        .any(|p| {
                            let a = [p.pos[0], p.pos[1], p.pos[2] + 6.];
                            let b = [a[0], a[1], 550.];
                            dist(a, b) > 50. && swim(&mut phys, &grid, space, a, b)
                        });
                    assert!(wet);
                    assert_eq!(rf(first).teleport.unwrap().door, rf(0x1e25).id);
                    assert_eq!(rf(last).teleport.unwrap().door, rf(0x1e24).id);
                }
                _ => {
                    assert_eq!(phys.world.water_surface_for(pos), None);
                    assert!(volume::volume(&mut phys, &grid, space, pos, end, 128, None).is_none());
                    if matches!(last, 0x1e24) || first == 0x1e27 {
                        assert!(result.is_ok());
                    }
                    if first == 0x1e25 {
                        let wall = rf(0x1e1e);
                        assert!(sim.world.present(wall.id));
                        assert!(phys.world.ref_collision_box(wall.id.0).is_some());
                        use fnv_sim::FormId;
                        // Both result scripts require the other milestone.
                        // Exercise each ordering with the real skeleton activation.
                        for helm_first in [false, true] {
                            let mut sc = nvf_play::script::ScriptState::over_plugins(plugins);
                            let g = &mut sc.rt.as_mut().unwrap().game;
                            g.cfg.answer_ok_boxes = true;
                            g.world.get(FormId::PLAYER_REF).unwrap().cell = Some(FormId(cell));
                            g.set_loaded([FormId(cell)].into_iter().collect());
                            let helm = FormId(0x1002d40);
                            let diary = FormId(0x1002d3f);
                            g.start_quest(helm);
                            g.set_stage(helm, 5);
                            if helm_first {
                                g.activate(
                                    FormId::PLAYER_REF,
                                    rf(0x1e22).id,
                                    fnv_game::game::ActMode::Hand,
                                )
                                .unwrap();
                                assert!(g.quest_state(helm).stages_done.contains(&50));
                            }
                            assert!(g.present(wall.id));
                            g.activate(
                                FormId::PLAYER_REF,
                                rf(last).id,
                                fnv_game::game::ActMode::Hand,
                            )
                            .unwrap();
                            assert!(g.quest_state(diary).stages_done.contains(&5));
                            assert_eq!(g.present(wall.id), !helm_first);
                            if !helm_first {
                                g.activate(
                                    FormId::PLAYER_REF,
                                    rf(0x1e22).id,
                                    fnv_game::game::ActMode::Hand,
                                )
                                .unwrap();
                                assert!(g.quest_state(helm).stages_done.contains(&50));
                            }
                            assert!(!g.present(wall.id));
                        }
                        // The dry rubble passage is now routed independently
                        // of the secret shortcut. Neither planning nor a wet
                        // shortcut is allowed to change its active collider.
                        assert!(result.is_ok());
                        assert!(sim.world.present(wall.id));
                        assert!(phys.world.ref_collision_box(wall.id.0).is_some());
                    }
                }
            }
        }
    }
}

fn chamber(cell: u32) -> (PhysState, PathGrids, Place, Place) {
    use fnv_world::pathgrid::{PathGrid, PathGridPoint};
    let mut phys = PhysState::default();
    phys.world = nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(default()));
    phys.reset(nvf_play::phys::cells::Space::Interior(cell));
    phys.world
        .set_water(fnv_phys::WaterArea::Interior, Some(500.));
    phys.world
        .add_static_box(cell + 2, [0., 0., 0.], [170., 2000., 24.]);
    let from = Place {
        space: Space::Interior(cell),
        pos: [0., 0., -220.],
    };
    let goal = Place {
        pos: [0., 0., 140.],
        ..from
    };
    phys.player = Some(phys.world.add_character(0, default(), from.pos));
    phys.world.update_queries();
    let raw = PathGrid {
        cell,
        form_id: cell + 1,
        points: [from.pos, [64., 0., -220.], [64., 0., 140.], goal.pos]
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
    let grid = PathGrids::assemble([(cell, raw)].into(), |_| Some(from.space));
    (phys, grid, from, goal)
}

#[test]
fn t127_shaft() {
    use nvf_play::player::*;
    for id in [813, 9018] {
        let (mut phys, grid, start, goal) = chamber(id);
        let params = PathParams::default();
        let nav = NavGraph::default();
        assert!(grid.route(start, goal, &params, &nav).is_err());
        for (from, to) in [(start, goal), (goal, start)] {
            let path = route(&grid, &nav, &mut phys, from, to, &params).unwrap();
            assert!(path.legs[0].points.len() > 2);
            assert!(path.legs[0]
                .points
                .windows(2)
                .all(|w| swim(&mut phys, &grid, from.space, w[0], w[1])));
            let mut f = fnv_nav::Follower::new(path);
            let (mut hd, mut pitch) = (0., 0.);
            for _ in 0..1600 {
                let c = phys.player.as_ref().unwrap();
                let feet = c.feet;
                if dist(feet, to.pos) < 12. {
                    break;
                }
                let mut intent = MoveIntent::default();
                if c.swimming {
                    let output = swim_control(&phys, &mut f, feet, hd, pitch, 0.1)
                        .expect("submerged waypoint");
                    (hd, pitch, intent.forward) = output;
                }
                let [x, y, z] = swim_velocity(&intent, hd, pitch, SWIM_SPEEDS);
                phys.world.move_character(
                    phys.player.as_mut().unwrap(),
                    fnv_phys::CharacterInput {
                        velocity: [x, y],
                        vertical: z,
                        ..default()
                    },
                );
            }
            let c = phys.player.as_ref().unwrap();
            assert!(
                dist(c.feet, to.pos) < 12.,
                "{:?} toward {:?} via {:?}",
                c.feet,
                to.pos,
                f.path.legs[0].points
            );
        }
    }
}

#[test]
fn t127_refusals() {
    let (mut phys, grid, start, goal) = chamber(2990);
    let nav = NavGraph::default();
    let p = PathParams {
        max_expanded: 300,
        ..default()
    };
    let blocked =
        |phys: &mut PhysState, p: &PathParams| route(&grid, &nav, phys, start, goal, p).is_err();
    assert!(blocked(
        &mut phys,
        &PathParams {
            water: false,
            ..p.clone()
        }
    ));
    for level in [None, Some(-300.)] {
        phys.world.set_water(fnv_phys::WaterArea::Interior, level);
        assert!(blocked(&mut phys, &p));
    }
    phys.world
        .set_water(fnv_phys::WaterArea::Interior, Some(500.));
    phys.world
        .add_static_box(101, [0., 0., 0.], [5000., 5000., 30.]);
    phys.world.update_queries();
    assert!(blocked(&mut phys, &p));
}

#[test]
fn t127_short_vertical_arrival() {
    let (mut phys, grid, from, _) = chamber(1706);
    let at = |dz: f32| Place {
        pos: [0., 0., from.pos[2] + dz],
        ..from
    };
    assert_eq!(
        swim_arrival(&mut phys, &grid, from, at(138.), 100.),
        Some(false)
    );
    assert_eq!(
        swim_arrival(&mut phys, &grid, from, at(-60.), 100.),
        Some(true)
    );
    phys.world
        .add_static_box(300, [0., 0., -244.], [500., 500., 4.]);
    phys.world.update_queries();
    assert_eq!(
        swim_arrival(&mut phys, &grid, from, at(-60.), 100.),
        Some(false)
    );
    phys.world.set_water(fnv_phys::WaterArea::Interior, None);
    assert_eq!(swim_arrival(&mut phys, &grid, from, at(-60.), 100.), None);
}
