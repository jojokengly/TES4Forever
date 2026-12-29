use super::*;
use nvf_play::phys::PhysState;
#[test]
fn t105_installed() {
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

    let mut sc = nvf_play::script::ScriptState::over_plugins(plugins);
    let game = &mut sc.rt.as_mut().unwrap().game;

    let door = sim.refs.get(fnv_sim::FormId(0x3037c)).unwrap().pos;
    for (cell, pos, dest) in [
        (197364, [217., -29., -78.], door),
        (197364, [240., 48., -134.], door),
        (227432, [1509., 2286., 6060.], [1118., 2446., 6465.]),
    ] {
        let space = Space::Interior(cell);
        let start = Place { space, pos };
        let mut phys = PhysState::default();
        phys.world = nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(
            Default::default(),
        ));
        let play = nvf_play::PlayData {
            lo,
            schema,
            index,
            world: 60,
            interior: Some(cell),
            eye: start.pos,
            heading_deg: 0.,
            pitch_deg: 0.,
            auto_walk: 0.,
            start_at_cell_spot: false,
            packages: false,
        };
        phys.reset(nvf_play::phys::cells::Space::Interior(cell));
        phys.load(
            &nvf_play::phys::LoadCtx {
                d: &play,
                sim: &sim,
                data: Some(&assets),
            },
            nvf_play::phys::cells::PhysCell::Interior(cell),
        );
        phys.world.update_queries();

        phys.world.oblivion_materials = true;
        let mut player = phys.world.add_character(0, Default::default(), pos);
        player.hold_when_stuck_same_input = true;
        player.free_when_pinned = true;
        player.passes_characters = true;
        phys.player = Some(player);
        phys.world.update_queries();
        let goal = Place { space, pos: dest };
        let mut cache = OblivionRuntimeNavCache::default();
        let params = PathParams::default();
        if cell == 227432 {
            let occupant = sim.refs.get(fnv_sim::FormId(0x127672)).unwrap().pos;
            // Keep the recorded first waypoint and check the same geometry
            // with the installed pose, logged exit pose and forced overlap.
            let wp = [1770., 2010., 6058.];
            for at in [occupant, [1481., 2321., 6055.], pos, [1510., 2285., 6060.]] {
                let other = phys.world.add_character(900, default(), at);
                phys.world.update_queries();
                for push in [false, true] {
                    let mut block = nvf_play::blocking::Block::character(900, at, 22., 128., push);
                    phys.world
                        .place_character(phys.player.as_mut().unwrap(), pos);

                    let mut clipped = 0;
                    for _ in 0..100 {
                        let feet = phys.player.as_ref().unwrap().feet;
                        let heading = (wp[0] - feet[0]).atan2(wp[1] - feet[1]);
                        let mut intent = nvf_play::player::MoveIntent {
                            forward: 1.,
                            ..default()
                        };
                        crate::pilot::constrain_intent(&mut phys, feet, heading, &mut intent);
                        assert!(
                            intent.forward > 0.,
                            "support veto at {feet:?} beside {at:?}"
                        );
                        let c = phys.player.as_mut().unwrap();
                        let v = nvf_play::player::velocity(
                            &intent,
                            heading,
                            nvf_play::player::MoveSpeeds {
                                run: 150.,
                                walk: 85.,
                            },
                        );
                        let velocity = nvf_play::blocking::clip(
                            nvf_play::blocking::PLAYER,
                            v,
                            feet,
                            c.params.radius,
                            c.params.height,
                            1. / 60.,
                            std::slice::from_mut(&mut block),
                            &mut vec![],
                        );
                        if v != velocity {
                            clipped += 1
                        }
                        phys.world.move_character(
                            c,
                            fnv_phys::CharacterInput {
                                velocity,
                                ..default()
                            },
                        );
                    }
                    let end = phys.player.as_ref().unwrap().feet;
                    assert!(
                        (end[0] - pos[0]).hypot(end[1] - pos[1]) > 100.,
                        "{at:?} {push} {end:?}"
                    );
                    if at[0] > pos[0] {
                        assert!(clipped > 0, "crowd blocking must still run");
                    }
                }
                phys.world.remove_character(other);
            }
            continue;
        }
        // The intervening rental hinge starts locked. A denied path
        // must fail. Also replay an authorized open swing using the
        // simulation activation and the live keyframed-solid policy.
        let local = fnv_sim::FormId(0x381b9);
        let mut closed = crate::pilot::route_for_mode(
            crate::nav::OblivionNavMode::ClassicPgrd,
            &grid,
            start,
            goal,
            &params,
            &nav,
            &mut phys,
            Some(&mut cache),
            &[],
        )
        .unwrap()
        .0;
        assert!(!crate::pilot::add_hinge_stop(
            &mut closed,
            &game.world,
            &mut phys,
            &[local.0]
        ));
        if !game.world.peek(local).is_some_and(|s| s.open) {
            assert!(game.world.lock_of(local).unwrap().locked);
            game.world.unlock(local).unwrap();
            game.world
                .activate(fnv_sim::FormId::PLAYER_REF, local)
                .unwrap();
            assert!(game.world.peek(local).unwrap().open);
        }
        phys.world.set_ref_keyframed_solid(local.0, false);
        phys.doors.get_mut(&local.0).unwrap().solid = Some(false);
        phys.world.update_queries();
        for mode in [
            crate::nav::OblivionNavMode::ClassicPgrd,
            crate::nav::OblivionNavMode::Hybrid,
        ] {
            let route = crate::pilot::route_for_mode(
                mode,
                &grid,
                start,
                goal,
                &params,
                &nav,
                &mut phys,
                Some(&mut cache),
                &[],
            )
            .unwrap()
            .0;
            let mut follow = fnv_nav::Follower::new(route);
            follow.arrive_radius = 28.;
            follow.goal_radius = 42.;
            phys.world
                .place_character(phys.player.as_mut().unwrap(), pos);
            for _ in 0..1200 {
                let feet = phys.player.as_ref().unwrap().feet;
                let fnv_nav::Steer::Walk { dir, .. } = follow.steer(feet) else {
                    break;
                };
                advance(&mut phys, dir[0].atan2(dir[1]));
            }
            let end = phys.player.as_ref().unwrap().feet;
            assert!(
                (end[0] - dest[0]).hypot(end[1] - dest[1]) < 60. && end[2] < pos[2] - 80.,
                "{mode:?} {pos:?} -> {end:?}"
            );
        }
    }
    nvf_assets::data::set_oblivion_game(false);
}

fn advance(phys: &mut PhysState, heading: f32) {
    let feet = phys.player.as_ref().unwrap().feet;
    let mut input = nvf_play::player::MoveIntent {
        forward: 1.,
        ..default()
    };
    crate::pilot::constrain_intent(phys, feet, heading, &mut input);
    let velocity = nvf_play::player::velocity(
        &input,
        heading,
        nvf_play::player::MoveSpeeds {
            run: 150.,
            walk: 85.,
        },
    );
    phys.world.move_character(
        phys.player.as_mut().unwrap(),
        fnv_phys::CharacterInput {
            velocity,
            ..default()
        },
    );
}

#[test]
fn t105_nearby_actor_does_not_make_a_wall_or_rail_passable() {
    for (id, height) in [(5001, 230.), (7302, 82.)] {
        let mut phys = PhysState::default();
        phys.world =
            nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(default()));
        phys.reset(nvf_play::phys::cells::Space::Interior(id));
        assert!(phys
            .world
            .add_static_box(id + 1, [0., 0., -10.], [500., 500., 10.]));
        assert!(phys.world.add_static_box(
            id + 2,
            [0., 80., height * 0.5],
            [240., 4., height * 0.5]
        ));
        let mut c = phys.world.add_character(0, default(), [0., 0., 1.]);
        c.passes_characters = true;
        phys.player = Some(c);
        let other = phys.world.add_character(id + 3, default(), [1., 0., 1.]);
        phys.world.update_queries();
        for _ in 0..90 {
            advance(&mut phys, 0.);
        }
        let at = phys.player.as_ref().unwrap().feet;
        assert!(at[1] > 30. && at[1] < 70., "{height} {at:?}");
        phys.world.remove_character(other);
    }
}

#[test]
fn t105_door_uses_its_entry_tread() {
    // A raised pivot and a distant mezzanine sharing the pivot's height.
    // Walk the authored stair, even when the two endpoints are in one cell.
    use fnv_world::pathgrid::{PathGrid, PathGridPoint};
    for (id, x) in [(7001u32, 0.), (41002, 430.)] {
        let space = Space::Interior(id);
        let coords = [
            [x, 0., 80.],
            [x, 160., 80.],
            [x + 100., 160., 40.],
            [x + 200., 160., 0.],
            [x + 200., 0., 0.],
        ];
        let raw = PathGrid {
            cell: id,
            form_id: id + 5,
            points: coords
                .into_iter()
                .map(|pos| PathGridPoint {
                    pos,
                    enabled: true,
                    auto_generated: false,
                    connection_count: 2,
                })
                .collect(),
            adjacency: vec![vec![1], vec![0, 2], vec![1, 3], vec![2, 4], vec![3]],
            inter_cell: vec![],
            ref_links: vec![],
        };
        let mut g = PathGrids::assemble(std::collections::BTreeMap::from([(id, raw)]), |_| {
            Some(space)
        });
        let start = Place {
            space,
            pos: coords[0],
        };
        let target = Place {
            space,
            pos: [x + 220., 0., 80.],
        };
        let nav = NavGraph::default();
        let params = PathParams::default();
        let plan = |grid: &PathGrids| {
            grid.local_approach(start, target, &params, &nav)
                .unwrap()
                .legs[0]
                .points
                .clone()
        };
        let original = plan(&g);
        let exit = Place {
            space: Space::World(id + 1),
            pos: [0.; 3],
        };
        g.connect(
            target,
            exit,
            fnv_nav::graph::DoorEdge {
                door: id + 2,
                to_door: id + 3,
                arrival: exit.pos,
                arrival_heading: 0.,
                to: 0,
                door_at: Some(target.pos),
            },
        );
        let route = plan(&g);
        assert!(!original.contains(&coords[4]));
        assert!(
            route.contains(&coords[2]) && route.contains(&coords[4]),
            "{route:?}"
        );
    }
}
