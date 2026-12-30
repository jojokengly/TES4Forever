use super::*;
use nvf_play::phys::{prepare, PhysState};
#[test]
fn t31_installed_dungeons() {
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
    let src = prepare::Source {
        d: nvf_play::PlayData {
            lo,
            schema,
            index,
            world: 0,
            interior: None,
            eye: [0.; 3],
            heading_deg: 0.,
            pitch_deg: 0.,
            auto_walk: 0.,
            start_at_cell_spot: false,
            packages: false,
        },
        data: Some(
            nvf_assets::data::GameData::open_for_plugins(
                &data,
                &["Oblivion.esm"],
                &schemas.join("nif"),
            )
            .unwrap(),
        ),
        models: Default::default(),
        params: Default::default(),
    };

    let mut nav = NavGraph::default();
    let grid = PathGrids::load(lo, schema, index, &mut nav);
    let raw = fnv_world::pathgrid::PathGrid::from_load_order(lo);
    let refs = fnv_sim::RefTable::build(lo, schema);
    let forms = fnv_sim::FormStore::build(lo, schema);
    let mut world = fnv_sim::World::new(&forms, &refs, Default::default());
    let params = PathParams::default();
    let scene = |id| {
        let mut phys = PhysState::default();
        phys.world = nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(
            Default::default(),
        ));
        for &rid in &index.cells[&id].refs {
            let Some(pl) = fnv_world::placed::placement(lo, schema, rid) else {
                continue;
            };
            let fid = fnv_sim::FormId(rid);
            if pl.deleted() || pl.sig != *b"REFR" || !world.present(fid) {
                continue;
            }
            let shapes = prepare::reference(&src, &pl, None, &mut Default::default());
            if let Some(body) = shapes.prepared {
                phys.world.insert_ref(body);
            }
            if let Some(bodies) = shapes.door {
                phys.animated.insert(
                    rid,
                    nvf_play::phys::PosedGroup {
                        pose: fnv_phys::RefPose::from_placement(&pl),
                        bodies,
                        shown: None,
                    },
                );
            }
        }
        phys
    };
    // The destination is two load doors beyond the first mine, in its own space.
    let mine = Space::Interior(89138);
    let mut phys = scene(89138);
    let target = refs.get(fnv_sim::FormId(0x6709c)).unwrap();
    let goal = Place {
        space: Space::Interior(target.cell.unwrap().0),
        pos: target.pos,
    };
    assert_eq!(goal.space, Space::Interior(390285));
    let pg = &raw[&89138];
    assert!(pg.adjacency[0].contains(&3));
    for pos in [[-1492., 4., 385.], [-1468., 2., 374.]] {
        let start = Place { space: mine, pos };
        let path = crate::pilot::route(&grid, start, goal, &params, &nav).unwrap();
        assert_eq!(
            path.legs
                .iter()
                .filter_map(|l| l.door.map(|d| d.door))
                .collect::<Vec<_>>(),
            [0x8afb2, 0x8afb7]
        );
        let points = &path.legs[0].points;
        assert_eq!(points[0], pos);
        assert!(!crate::steering::los_walkable_clear(
            &mut phys,
            pos,
            pg.points[0].pos,
            &[]
        ));
        assert_eq!(points[1], pg.points[3].pos);
        assert!(crate::steering::los_walkable_clear(
            &mut phys,
            pos,
            points[1],
            &[]
        ));
    }
    // A refused in-place hinge vetoes the corridor even on a forced XTEL search.
    let mut phys = scene(84355);
    let space = Space::Interior(84355);
    let from = Place {
        space,
        pos: [3057.2095, 476.07983, 10.401827],
    };
    let to = Place {
        space,
        pos: [3100.9507, 1726.2622, 31.173473],
    };
    let hinge = fnv_sim::FormId(0x5b911);
    let player = fnv_sim::FormId::PLAYER_REF;
    let key = world.lock_of(hinge).unwrap().key.unwrap();
    assert!(world.locked_against(player, hinge));
    let mut path = grid
        .route(
            from,
            to,
            &PathParams {
                doors: false,
                ..Default::default()
            },
            &nav,
        )
        .unwrap();
    let [a, b] = [path.legs[0].points[1], path.legs[0].points[2]];
    assert!(!crate::steering::los_walkable_clear(&mut phys, a, b, &[]));
    phys.player = Some(phys.world.add_character(0, Default::default(), from.pos));
    assert!(crate::pilot::add_hinge_stop(
        &mut path,
        &world,
        &mut phys,
        &[]
    ));
    assert_eq!(path.legs[0].door_stops[0].door, hinge.0);
    for forced in [false, true] {
        let denied = PathParams {
            refused_doors: vec![hinge.0],
            open_locked: forced,
            ..Default::default()
        };
        assert!(matches!(
            crate::pilot::route_for_mode(
                crate::nav::OblivionNavMode::ClassicPgrd,
                &grid,
                from,
                to,
                &denied,
                &nav,
                &mut phys,
                None,
                &[]
            ),
            Err(crate::pilot::RouteFailure::Native(PathError::Unreachable { expanded: 0 }))
        ));
    }
    assert!(world
        .activate(player, hinge)
        .unwrap()
        .unlocked_with
        .is_none());
    assert!(world.locked_against(player, hinge));
    world.add_item(player, key, 1).unwrap();
    assert_eq!(
        world.activate(player, hinge).unwrap().unlocked_with,
        Some(key)
    );
    assert!(world.peek(hinge).unwrap().open);
    phys.pose_animated(None, |id| (id == hinge.0).then_some("Open"));
    assert!(crate::steering::los_walkable_clear(&mut phys, a, b, &[]));
}
