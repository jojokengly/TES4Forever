use super::*;
use fnv_sim::FormId;
use nvf_play::{phys::cells::Space as Active, radiation::WaterPolicy};

#[derive(Clone, Copy)]
enum Patch {
    Water(u8, u16),
    World,
    Cell,
    Missing,
}

fn setup(
    id: u32,
    name: &str,
    patch: Option<Patch>,
) -> (
    PhysState,
    crate::navmesh::terrain::Reader<'static>,
    ScriptState,
) {
    let water = id + 6;
    let base = |flag: u8, rate: u16| {
        rec(
            b"WATR",
            water,
            &[
                sub(b"EDID", format!("{name}\0").as_bytes()),
                sub(b"FNAM", &[flag]),
                sub(b"DATA", &rate.to_le_bytes()),
            ]
            .concat(),
            true,
        )
    };
    let mut bytes = header(true, &[]);
    bytes.extend(grup_top(
        b"WATR",
        &[
            base(1, 3),
            rec(
                b"WATR",
                water + 1,
                &[sub(b"FNAM", &[0]), sub(b"DATA", &99u16.to_le_bytes())].concat(),
                true,
            ),
        ]
        .concat(),
        true,
    ));
    let mut cells = Vec::new();
    for x in -1i32..=1 {
        let c = id + (x + 2) as u32;
        let mut body = [
            sub(b"DATA", &[2]),
            sub(b"XCLC", &[x.to_le_bytes(), 0i32.to_le_bytes()].concat()),
            sub(b"XCLW", &0f32.to_le_bytes()),
        ]
        .concat();
        if x != 0 {
            body.extend(sub(b"XCWT", &(water + 1).to_le_bytes()));
        }
        cells.extend(rec(b"CELL", c, &body, true));
        let land = rec(
            b"LAND",
            c + 30,
            &sub(
                b"VHGT",
                &[(-30f32).to_le_bytes().to_vec(), vec![0; 1092]].concat(),
            ),
            true,
        );
        cells.extend(group(c, 6, &group(c, 9, &land, true), true));
    }
    bytes.extend(grup_top(
        b"WRLD",
        &[
            rec(b"WRLD", id, &sub(b"NAM2", &water.to_le_bytes()), true),
            group(id, 1, &group(0, 4, &group(0, 5, &cells, true), true), true),
        ]
        .concat(),
        true,
    ));
    let mut files = vec![fnv_esm::Plugin::parse(&bytes, "Pool.esm".into()).unwrap()];
    if let Some(patch) = patch {
        let winning = match patch {
            Patch::Water(flag, rate) => grup_top(b"WATR", &base(flag, rate), true),
            Patch::World | Patch::Missing => {
                let target = if matches!(patch, Patch::World) {
                    water + 1
                } else {
                    water + 2
                };
                grup_top(
                    b"WRLD",
                    &rec(b"WRLD", id, &sub(b"NAM2", &target.to_le_bytes()), true),
                    true,
                )
            }
            Patch::Cell => {
                let body = [
                    sub(b"DATA", &[2]),
                    sub(b"XCLC", &[0; 8]),
                    sub(b"XCLW", &[0; 4]),
                    sub(b"XCWT", &(water + 1).to_le_bytes()),
                ]
                .concat();
                let cell = rec(b"CELL", id + 2, &body, true);
                grup_top(
                    b"WRLD",
                    &[
                        rec(b"WRLD", id, &sub(b"NAM2", &water.to_le_bytes()), true),
                        group(id, 1, &group(0, 4, &group(0, 5, &cell, true), true), true),
                    ]
                    .concat(),
                    true,
                )
            }
        };
        files.push(
            fnv_esm::Plugin::parse(
                &[header(true, &["Pool.esm"]), winning].concat(),
                "New.esp".into(),
            )
            .unwrap(),
        );
    }
    let files = Box::leak(files.into_boxed_slice());
    let sc = nvf_play::script::ScriptState::over_plugins(files);
    let lo = Box::leak(Box::new(fnv_esm::LoadOrder::new(files).unwrap()));
    let schema = Box::leak(Box::new(
        fnv_esm::Schema::load_dir(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../schemas/oblivion"
        ))
        .unwrap(),
    ));
    let index = Box::leak(Box::new(fnv_world::WorldIndex::build(lo, schema)));
    let mut phys = scene();
    phys.reset(Active::Exterior);
    phys.worldspace = id;
    for x in -1..=1 {
        phys.cells.insert(PhysCell::Exterior(x, 0), default());
        phys.world
            .set_water(fnv_phys::WaterArea::Exterior(x, 0), Some(0.));
    }
    if let Some(c) = phys.player.take() {
        phys.world.remove_character(c);
    }
    phys.player = Some(phys.world.add_character(0, default(), [500., 500., -102.5]));
    phys.world.update_queries();
    let water = WaterPolicy::for_player(index, &sc.rt.as_ref().unwrap().game, 1, &phys);
    phys.route_water = water;
    (
        phys,
        crate::navmesh::terrain::Reader {
            lo,
            schema,
            index,
            water,
        },
        sc,
    )
}

#[test]
fn t152a_policy_remap_override_and_dry_layers() {
    use crate::navmesh::{bridge, terrain::Heights};
    use fnv_nav::terrain_corridor::Surface;
    let mut travel = crate::pilot::exterior::ExteriorTravel::default();
    for (world, label) in [(4600, "Canal"), (8192, "Riviere")] {
        for patch in [None, Some((0, 30)), Some((1, 0)), Some((1, 4))] {
            let (mut phys, data, sc) = setup(
                world,
                label,
                patch.map(|(flag, rate)| Patch::Water(flag, rate)),
            );
            let game = &sc.rt.as_ref().unwrap().game;
            use crate::nav::OblivionNavMode::{ClassicPgrd, Hybrid, RuntimeNavMesh};
            for mode in [ClassicPgrd, Hybrid, RuntimeNavMesh] {
                assert_eq!(
                    crate::navmesh::player_water_policy(mode, data.index, game, 1, &phys).is_some(),
                    mode != ClassicPgrd && !game.data.water_damage.is_empty()
                );
            }
            let hazard = patch.is_none() || patch == Some((1, 4));
            let from = Place {
                space: Space::World(world),
                pos: [500., 500., -102.5],
            };
            let goal = Place {
                pos: [7600., 500., 120.],
                ..from
            };
            let mut heights = Heights::default();
            let mut budget = 3;
            assert_eq!(
                matches!(
                    heights.sample(&data, world, [4, 4], 100., true, &mut budget),
                    Some(Surface::Hazard(_))
                ),
                hazard
            );
            assert!(matches!(
                heights.sample(&data, world, [-4, 4], 100., true, &mut budget),
                Some(Surface::Water(_))
            ));
            assert!(matches!(
                heights.sample(&data, world, [140, 4], 100., true, &mut budget),
                Some(Surface::Missing)
            ));
            assert_eq!(
                phys.water_safe([10., 500., -0.01], [12., 500., -0.01]),
                !hazard
            );
            assert!(phys.water_safe([10., 500., 0.], [12., 500., 0.]));
            assert!(phys.water_safe([-23., 500., -120.], [-2., 500., -120.]));
            assert_eq!(
                phys.water_safe([-1., 500., -120.], [4100., 500., -120.]),
                !hazard
            );
            let params = PathParams::default();
            let grid = PathGrids::default();
            assert_eq!(
                bridge::surface_prefix(&mut phys, &grid, from, goal, &params).is_some(),
                !hazard
            );
            assert_eq!(
                game.data.water_damage.contains_key(&FormId(world + 6)),
                hazard
            );
            travel.bind_water(data.water);
            assert!(!travel.bind_water(data.water));
            if hazard {
                assert!(travel.bind_water(WaterPolicy::for_player(data.index, game, 2, &phys)));
                assert!(phys
                    .world
                    .add_static_box(721, [900., 500., -9.], [840., 180., 8.]));
                phys.world.update_queries();
                let shallow = Place {
                    pos: [500., 500., -1.],
                    ..from
                };
                assert!(bridge::surface_route(
                    &mut phys,
                    &grid,
                    shallow,
                    [1200., 500., -1.],
                    &params
                )
                .is_none());
                assert!(phys
                    .world
                    .add_static_box(722, [900., 500., 152.], [840., 180., 8.]));
                phys.world.update_queries();
                let dry = Place {
                    pos: [500., 500., 160.],
                    ..from
                };
                assert!(
                    bridge::surface_route(&mut phys, &grid, dry, [1200., 500., 160.], &params)
                        .is_some()
                );
                let mut c = phys.world.add_character(901, default(), dry.pos);
                for _ in 0..90 {
                    phys.world.plan_move(
                        &mut c,
                        fnv_phys::CharacterInput {
                            velocity: [150., 0.],
                            ..default()
                        },
                    );
                    assert!(c.feet[2] >= 160. && !c.swimming);
                }
                assert!(c.feet[0] > dry.pos[0] + 50.);
            }
        }
    }
}

#[test]
fn t152a_clipped_volume_crossing_and_follower_revalidation() {
    let (mut phys, data, _) = setup(6000, "Bassin", None);
    let policy = data.water.unwrap();
    let volume = fnv_phys::PlacedWater {
        form_id: 88,
        centre: [199.4, 233., 20.],
        rotation: [0., -1., 0., 1., 0., 0., 0., 0., 1.],
        half: [72., 0.5, 3.],
        surface: 23.,
    };
    let surface = |x, y| volume.covers(x, y).then_some(volume.surface);
    let a = [133., 233., 10.];
    let b = [352., 233., 10.];
    assert!(!volume.holds_below([199.4, 233., 10.]));
    assert!(!policy.safe([&volume].into_iter(), surface, a, b));
    assert!(policy.safe(
        [&volume].into_iter(),
        surface,
        [133., 233., 24.],
        [352., 233., 24.]
    ));
    let here = Place {
        space: Space::World(6000),
        pos: [200., 233., -10.],
    };
    let to = Place {
        pos: [280., 233., -10.],
        ..here
    };
    let mut path = super::prefix(here, to, to);
    let params = PathParams::default();
    assert!(!crate::pilot::routing::admitted(
        &mut phys,
        path.path(),
        &params
    ));
    assert_eq!(
        crate::navmesh::swim_arrival(
            &mut phys,
            &PathGrids::default(),
            Place {
                pos: [200., 233., -150.],
                ..here
            },
            Place {
                pos: [220., 233., -150.],
                ..here
            },
            80.
        ),
        Some(false)
    );
    let intent = nvf_play::player::MoveIntent {
        forward: 1.,
        ..default()
    };
    assert!(!crate::navmesh::water_stride_safe(
        &phys,
        0.,
        0.,
        &intent,
        Some(to.pos)
    ));
    phys.world
        .set_water(fnv_phys::WaterArea::Exterior(0, 0), None);
    assert!(crate::pilot::routing::admitted(
        &mut phys,
        path.path(),
        &params
    ));
    phys.world
        .set_water(fnv_phys::WaterArea::Exterior(0, 0), Some(0.));
    let mut other = path.path().legs[0].clone();
    other.space = Space::Interior(901);
    for p in &mut path.path_mut().legs[0].points {
        p[2] = 30.;
    }
    path.path_mut().legs.push(other);
    assert!(crate::pilot::check_water(&phys, path.path()).is_ok());
    phys.route_water = None;
    assert!(phys.water_safe(here.pos, to.pos));
}

#[test]
fn t152a_winning_world_cell_and_absent_type() {
    let mut travel = ExteriorTravel::default();
    for patch in [
        None,
        Some(Patch::Cell),
        Some(Patch::World),
        Some(Patch::Missing),
        None,
    ] {
        let (phys, data, _) = setup(4800, "Bassin", patch);
        assert!(travel.bind_water(data.water));
        assert_eq!(
            phys.water_safe([24., 25., -1.], [100., 25., -1.]),
            patch.is_some()
        );
        let policy = data.water.unwrap();
        assert!(!policy.damaging(4800, Active::Interior(4801), 9., 10.));
        assert!(!policy.damaging(9111, Active::Exterior, 24., 25.));
    }
}

/// Exercise the same loaded destination with and without the winning
/// damage flag, even when the host protects the player from exposure.
#[test]
fn t153d_winning_water_controls_dive_and_staging() {
    use crate::navmesh::bridge;
    for (world, label) in [(6700, "Lac"), (9100, "Canal")] {
        for patch in [None, Some(Patch::Water(0, 50)), Some(Patch::Water(1, 8))] {
            let (mut phys, data, mut sc) = setup(world, label, patch);
            let game = &mut sc.rt.as_mut().unwrap().game;
            let harmful = game.data.water_damage.contains_key(&FormId(world + 6));
            let from = Place {
                space: Space::World(world),
                pos: [-3950., 500., -102.5],
            };
            let goal = Place {
                pos: [3500., 500., -102.5],
                ..from
            };
            let grid = PathGrids::default();
            let params = PathParams::default();
            for god in [true, false] {
                game.toggles.god_mode = god;
                phys.route_water = WaterPolicy::for_player(data.index, game, 2, &phys);
                assert_eq!(
                    bridge::dive_prefix(&mut phys, &grid, from, goal, &params).is_some(),
                    !harmful
                );
                let at = Place {
                    pos: [200., 500., -102.5],
                    ..from
                };
                assert_eq!(
                    bridge::dive(&grid, &NavGraph::default(), at, goal, &params, &mut phys)
                        .is_some(),
                    !harmful
                );
            }
        }
    }
}

#[test]
fn t155a_winning_water_limits_wading() {
    use fnv_nav::OblivionNavMode::{ClassicPgrd, Hybrid};
    use nvf_play::player::MoveIntent;
    let grid = PathGrids::default();
    for (id, label, axis) in [(7320, "Lagoon", 0), (8110, "Lagune", 1)] {
        let space = Space::World(id);
        let start = [500., 500., -104.];
        let mut end = start;
        end[axis] += 95.;
        end[2] = -102.5;
        let hd = if axis == 0 {
            std::f32::consts::FRAC_PI_2
        } else {
            0.
        };
        for patch in [None, Some(Patch::Water(0, 50)), Some(Patch::Water(1, 5))] {
            let (mut phys, data, mut sc) = setup(id, label, patch);
            let g = &mut sc.rt.as_mut().unwrap().game;
            let dry = |p: &mut PhysState, mode| {
                crate::navmesh::wade_departure(
                    mode,
                    p,
                    &grid,
                    space,
                    hd,
                    end,
                    &mut MoveIntent::default(),
                )
            };
            let c = phys.player.as_mut().unwrap();
            phys.world.place_character(c, start);
            c.grounded = true;
            assert!(!dry(&mut phys, Hybrid));
            let mut center = [500., 500., -110.];
            center[axis] -= 80.;
            phys.world.add_static_box(id + 53, center, [100., 100., 5.]);
            phys.world.update_queries();
            assert!(!dry(&mut phys, ClassicPgrd));
            for god in [true, false] {
                g.toggles.god_mode = god;
                phys.route_water = WaterPolicy::for_player(data.index, g, 1, &phys);
                let allowed = matches!(patch, Some(Patch::Water(0, _)));
                assert_eq!(dry(&mut phys, Hybrid), allowed, "id={id} god={god}");
                assert_eq!(phys.player.as_ref().unwrap().feet, start);
                assert!(!phys.player.as_ref().unwrap().swimming);
            }
            // Changing the relative water level outside the grounding band
            // must leave both ordinary walking and deep entry alone.
            for surface in [-6., 12.] {
                phys.world.set_water(fnv_phys::WaterArea::Exterior(0, 0), Some(surface));
                assert!(!dry(&mut phys, Hybrid));
            }
            phys.world
                .set_water(fnv_phys::WaterArea::Exterior(0, 0), None);
            assert!(!dry(&mut phys, Hybrid));
            phys.world
                .set_water(fnv_phys::WaterArea::Exterior(0, 0), Some(0.));
            let mut barrier = start;
            barrier[axis] += 50.;
            let mut half = [200.; 3];
            half[axis] = 5.;
            phys.world.add_static_box(id + 54, barrier, half);
            phys.world.update_queries();
            assert!(!dry(&mut phys, Hybrid));
        }
    }
}

#[test]
fn t157b_winning_water_controls_remote_and_loaded_swimmer() {
    use crate::navmesh::{aquatic_hint, swimmer_goal};
    for (world, label) in [(4802, "Estuary"), (7421, "Estuaire")] {
        for (patch, safe) in [
            (None, false),
            (Some(Patch::Water(0, 50)), true),
            (Some(Patch::Water(1, 50)), false),
        ] {
            let (mut phys, data, _) = setup(world, label, patch);
            let grid = PathGrids::default();
            let goal = Place {
                space: Space::World(world),
                pos: [400., 520., 147.],
            };
            assert_eq!(swimmer_goal(&mut phys, &grid, goal).is_some(), safe);
            phys.cells.remove(&PhysCell::Exterior(0, 0));
            assert!(swimmer_goal(&mut phys, &grid, goal).is_none());
            let hint = |at| aquatic_hint(&phys, &grid, data.lo, data.schema, data.index, at);
            assert_eq!(hint(goal).is_some(), safe);
            assert!(hint(Place {
                pos: [9700., 100., 90.],
                ..goal
            })
            .is_none());
            assert!(hint(Place {
                space: Space::World(world + 1),
                ..goal
            })
            .is_none());
        }
    }
}

#[test]
fn t160a_water_change_and_missing_collision_reset() {
    use crate::pilot::DoorSearch;
    let world = 5711;
    let (mut ph, data, _) = setup(world, "Estuary", None);
    let grid = PathGrids::default();
    let nav = NavGraph::default();
    let mut travel = ExteriorTravel::default();
    let mut queue = PlannedPortalQueue::default();
    let from = Place {
        space: Space::World(world),
        pos: [500., 500., -102.5],
    };
    let goal = Place {
        pos: [800., 500., 89.],
        ..from
    };
    let mut state = DoorSearch::default();
    let mut run = |p: &mut PhysState| {
        let (r, _) = state.advance(
            &mut travel,
            &mut queue,
            data.index,
            &grid,
            &nav,
            p,
            &default(),
            from,
            goal,
            goal,
            FormId(world + 55),
            [732., 500., 0.],
            [500., 500., 10.],
            None,
            &[],
            |_, _, _| Err(RouteFailure::Pending("missing collision")),
        );
        assert!(matches!(r, Err(RouteFailure::Pending(_))));
        state.cursor().unwrap().3
    };
    assert!(ph.route_water.is_some());
    assert_eq!(run(&mut ph), 1);
    assert_eq!(run(&mut ph), 2);
    ph.route_water = None;
    assert_eq!(run(&mut ph), 1);
}
