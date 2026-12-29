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
fn t129_installed() {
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

    for (cell, pos, end) in [
        (0x1001e1a, [1954., -2268., -93.], [-545., -608., 12.]),
        (0x10024be, [-1584., 936., -112.], [-304., -1376., 272.]),
        (0x1d35f, [465., -30., 269.], [365.7, 0.6, 268.6]),
    ] {
        let space = Space::Interior(cell);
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

        if cell == 0x1d35f {
            use crate::oblivion_combat::detect_melee_target;
            let mut alive = nvf_play::hitvol::HitVolumes::default();
            phys.world.set_standalone_hit_volumes(true);
            for (id, feet) in [(0x1d41b, [423.2, 17.6, 268.6]), (0x1d41c, end)] {
                alive.living.push((id, feet));
                phys.world.set_actor_volume(
                    id,
                    fnv_phys::HitVolume {
                        feet,
                        radius: 26.,
                        height: 128.,
                        dead: false,
                    },
                );
            }
            for corpse in [false, true] {
                if corpse {
                    phys.world.set_actor_volume(
                        0x1d41a,
                        fnv_phys::HitVolume {
                            feet: [442., -20., 268.6],
                            radius: 26.,
                            height: 128.,
                            dead: true,
                        },
                    );
                }
                phys.world.update_queries();
                for id in [0x1d41b, 0x1d41c] {
                    let at = phys.world.actor_aim_point(id).unwrap();
                    let eye = [pos[0], pos[1], pos[2] + 110.];
                    let look = (Vec3::from(at) - Vec3::from(eye)).normalize().to_array();
                    let hit = detect_melee_target(
                        eye,
                        look,
                        110.,
                        Some(&mut phys),
                        Some(&alive),
                        None,
                        None,
                    )
                    .expect("a fallen body must not shield the remaining attackers");
                    assert_ne!(hit.0, fnv_sim::FormId(0x1d41a));
                }
            }
            continue;
        }

        let planned = result.expect("dry traversal");
        assert!(!planned.legs[0].hops.is_empty());
        for hop in &planned.legs[0].hops {
            let mut follower = fnv_nav::Follower::new(planned.clone());
            follower.next = hop.point + 1;
            let takeoff = follower.take_off().unwrap();
            let delta = Vec3::from(follower.hop().unwrap().1) - Vec3::from(takeoff);
            let mut intent = nvf_play::player::MoveIntent {
                forward: 1.,
                ..default()
            };
            let c = phys.player.as_mut().unwrap();
            c.grounded = true;
            c.feet = takeoff;
            assert!(
                climb_input(
                    &mut phys,
                    &follower,
                    delta.x.atan2(delta.y),
                    &[],
                    &mut intent
                ) && intent.jump,
                "launch at {takeoff:?} toward {delta:?}"
            );
        }
        if cell == 0x1001e1a {
            let wall = fnv_sim::FormId(0x1001e1e);
            assert!(sim.world.present(wall));
            assert!(phys.world.ref_collision_box(wall.0).is_some());
            let pl = |id| Place {
                space,
                pos: sim.refs.get(fnv_sim::FormId(id)).unwrap().pos,
            };
            let skeleton = pl(0x1001e21);
            let to_upper = pl(0x1001e29);
            let upper = route(&grid, &nav, &mut phys, skeleton, to_upper, &params);
            assert!(upper.is_ok(), "alternate exit from the lower floor");
            assert!(route(&grid, &nav, &mut phys, skeleton, pl(0x1001e24), &params).is_ok());
            assert_eq!(
                sim.refs
                    .get(fnv_sim::FormId(0x1001e29))
                    .unwrap()
                    .teleport
                    .unwrap()
                    .door,
                fnv_sim::FormId(0x10024c2)
            );
            assert_eq!(
                sim.refs
                    .get(fnv_sim::FormId(0x10024bf))
                    .unwrap()
                    .teleport
                    .unwrap()
                    .door,
                fnv_sim::FormId(0x1001e27)
            );
            let high = Place {
                space,
                pos: sim
                    .refs
                    .get(fnv_sim::FormId(0x10024bf))
                    .unwrap()
                    .teleport
                    .unwrap()
                    .pos,
            };
            assert!(route(&grid, &nav, &mut phys, high, pl(0x1001e22), &params).is_ok());
        }
    }
}
#[test]
fn t129_dry_components_require_support() {
    use fnv_world::pathgrid::{PathGrid, PathGridPoint};
    for (cell, height, wall, void, pass) in [
        (918, 48., false, false, true),
        (18402, -170., false, false, true),
        (895, 48., true, false, false),
        (2020, 0., false, true, false),
        (2100, 350., false, false, false),
    ] {
        let space = Space::Interior(cell);
        let place = |x, z| Place {
            space,
            pos: [x, 0., z],
        };
        let from = place(0., 0.);
        let goal = place(360., height);
        let raw = PathGrid {
            cell,
            form_id: cell + 1,
            points: [from.pos, [70., 0., 0.], [290., 0., height], goal.pos]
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
        let grid = PathGrids::assemble([(cell, raw)].into(), |_| Some(space));
        let mut phys = PhysState::default();
        phys.world =
            nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(default()));
        phys.reset(nvf_play::phys::cells::Space::Interior(cell));
        let wide = if void { 50. } else { 135. };
        phys.world
            .add_static_box(cell + 2, [35., 0., -5.], [wide, 600., 5.]);
        phys.world
            .add_static_box(cell + 3, [305., 0., height - 5.], [wide, 600., 5.]);
        if height == 48. {
            phys.world
                .add_static_box(cell + 4, [155., 0., 12.], [40., 600., 12.]);
        }
        if wall {
            phys.world
                .add_static_box(cell + 5, [180., 0., 90.], [8., 600., 380.]);
        }
        phys.player = Some(phys.world.add_character(0, default(), from.pos));
        phys.world.update_queries();
        let nav = NavGraph::default();
        let params = PathParams::default();
        assert!(grid.route(from, goal, &params, &nav).is_err());
        let walk = rubble::route(&mut phys, &grid, &nav, from, goal, &params);
        assert_eq!(walk.is_some(), pass, "cell {cell}");
        if let Some(path) = walk {
            super::super::island_tests::follow_to(&mut phys, path, 42.);
        }
    }
}
