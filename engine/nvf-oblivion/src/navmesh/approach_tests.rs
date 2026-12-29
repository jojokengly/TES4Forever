use super::*;
use nvf_play::phys::PhysState;
#[test]
fn t53_installed_routes() {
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
    let raw = fnv_world::pathgrid::PathGrid::from_load_order(lo);
    let mut script = nvf_play::script::ScriptState::over_plugins(plugins);
    let g = &mut script.rt.as_mut().unwrap().game;
    let sim = nvf_play::sim::SimState::new_with_mod_roots(lo, schema, index, &[]);
    use fnv_sim::FormId;
    for (id, pos, target) in [
        (596806, [2053.6235, 3255.2986, 5743.2637], 0x91b75),
        (89657, [-62., -240., -135.], 0x18d931),
        (60, [-83448., 31207., 9461.], 0x187bb2),
    ] {
        let mut phys = PhysState::default();
        phys.world = nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(
            Default::default(),
        ));
        phys.worldspace = 60;
        let mut play = nvf_play::PlayData {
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
        play.interior = (id != 60).then_some(id);
        use nvf_play::phys::cells::PhysCell;
        let cell = if id == 60 {
            PhysCell::Exterior(-21, 7)
        } else {
            PhysCell::Interior(id)
        };
        if let PhysCell::Interior(cell_id) = cell {
            phys.reset(nvf_play::phys::cells::Space::Interior(cell_id));
        }
        phys.load(
            &nvf_play::phys::LoadCtx {
                d: &play,
                sim: &sim,
                data: Some(&assets),
            },
            cell,
        );
        phys.player = Some(phys.world.add_character(0, Default::default(), pos));
        phys.world.update_queries();
        let space = if id == 60 {
            Space::World(60)
        } else {
            Space::Interior(id)
        };
        let from = Place { space, pos };
        let dest = g.world.placed.get(FormId(target)).unwrap();
        let to = Place {
            space: Space::Interior(dest.cell.unwrap().0),
            pos: dest.pos,
        };
        let mut params = PathParams {
            opens_doors: true,
            ..Default::default()
        };
        crate::pilot::exclude_unusable_oblivion_doors(&grid, &nav, g, from, to, &[], &mut params);
        let route = |phys: &mut PhysState, params: &PathParams| {
            crate::pilot::route_for_mode_with_portal_queue(
                &mut Default::default(),
                crate::nav::OblivionNavMode::ClassicPgrd,
                &grid,
                from,
                to,
                params,
                &nav,
                phys,
                None,
                &[],
                &mut None,
            )
            .map(|x| x.0)
        };
        if id == 596806 {
            // The two scripted gates are distinct from the load door. Exercise
            // actual NIF end poses with the same refusal set throughout.
            let gates = [0x91b7f, 0x91b7e];
            for rid in gates {
                let gate = FormId(rid);
                let script = g.ref_script(gate).unwrap();
                assert!(g
                    .data
                    .script(script)
                    .unwrap()
                    .has_block(fnv_game::game::event::ON_ACTIVATE));
                g.activate(FormId::PLAYER_REF, gate, fnv_game::game::ActMode::Hand)
                    .unwrap();
                assert!(!g.world.peek(gate).is_some_and(|s| s.open));
                assert!(grid.linked_points_for_ref(rid).is_empty());
            }
            assert!(grid.subspaces_in(space).is_empty());
            assert!(raw[&id].adjacency[87].contains(&2));
            let mut denied = params.clone();
            denied.refused_doors.extend(gates);
            for count in 0..=2 {
                for (i, rid) in gates.into_iter().enumerate() {
                    let d = &phys.doors[&rid];
                    let mut group = nvf_play::phys::PosedGroup {
                        pose: d.pose.clone(),
                        bodies: d.bodies.clone(),
                        shown: None,
                    };
                    let clip = if i < count { "Open" } else { "Close" };
                    let (seq, time) =
                        nvf_play::phys::group_pose(&group.bodies.anim, None, Some(clip));
                    assert!(group.pose(&mut phys.world, seq, time));
                }
                phys.world.update_queries();
                let mut plan = route(&mut phys, &params).unwrap();
                assert!(crate::pilot::add_hinge_stop(
                    &mut plan,
                    &g.world,
                    &mut phys,
                    &[]
                ));
                assert_eq!(
                    plan.legs[0].door_stops.first().map(|s| s.door),
                    gates.get(count).copied()
                );
                let path = route(&mut phys, &denied);
                if count < 2 {
                    assert!(matches!(path, Err(crate::pilot::RouteFailure::Native(PathError::Unreachable { .. }))));
                } else {
                    let path = path.unwrap();
                    assert_eq!(path.legs[0].points.last(), Some(&to.pos));
                    for (a, b) in [(87, 2), (70, 71)] {
                        let pg = &raw[&id].points;
                        assert!(crate::steering::los_walkable_clear(
                            &mut phys,
                            pg[a].pos,
                            pg[b].pos,
                            &[]
                        ));
                    }
                }
            }
            continue;
        }
        // Replay the first walk input through the constrained controller.
        // Only real inputs, including the normal first dodge after a stall.
        let path = route(&mut phys, &params).unwrap();
        if id != 60 {
            assert_eq!(path.legs[0].door.unwrap().door, 0x56720);
            assert_eq!(path.legs[0].points[1], raw[&id].points[12].pos);
        }
        let mut follower = fnv_nav::Follower::new(path);
        follower.arrive_radius = 28.;
        let mut last = pos;
        let mut idle = 0;
        let mut attempts = 0;
        let mut dodge = None;
        for tick in 0..960 {
            let now = tick as f64 / 60.;
            let feet = phys.player.as_ref().unwrap().feet;
            let fnv_nav::Steer::Walk { dir, .. } = follower.steer(feet) else {
                panic!("walk interrupted at {feet:?}")
            };
            if follower.next > 2 {
                break;
            }
            let mut intent = nvf_play::player::MoveIntent {
                forward: 1.,
                ..Default::default()
            };
            if (last[0] - feet[0]).hypot(last[1] - feet[1]) > 4. {
                last = feet;
                idle = 0;
            } else {
                idle += 1;
            }
            if let Some((_, side)) = dodge.filter(|&(until, _)| now < until) {
                intent.right = side;
            }
            if idle == 240 {
                assert!(follower.next > 1, "no progress beyond initial snag");
                crate::pilot::unstick(&mut intent, &mut dodge, &mut attempts, 0, now);
            }
            crate::pilot::constrain_intent(&mut phys, feet, dir[0].atan2(dir[1]), &mut intent);
            let forward = bevy::prelude::Vec2::from_array(dir);
            let motion = (forward * intent.forward - forward.perp() * intent.right)
                .normalize_or_zero()
                * 150.;
            phys.world.move_character(
                phys.player.as_mut().unwrap(),
                fnv_phys::CharacterInput {
                    velocity: motion.to_array(),
                    jump: intent.jump,
                    ..Default::default()
                },
            );
        }
        assert!(
            follower.next > 2,
            "{id} stuck at {:?}, waypoint {}",
            phys.player.as_ref().unwrap().feet,
            follower.next
        );
    }
}
