use super::*;
use fnv_nav::{graph::DoorEdge, pathgrid::PathGrids, NavGraph, PathParams};

fn connect(grid: &mut PathGrids, id: u32, from: Place, to: Place) {
    grid.connect(
        from,
        to,
        DoorEdge {
            door: id,
            to_door: id + 100,
            arrival: to.pos,
            arrival_heading: 0.,
            to: 0,
            door_at: Some(from.pos),
        },
    );
}
fn at(space: Space, x: f32) -> Place {
    Place {
        space,
        pos: [x, 0., 0.],
    }
}
#[test]
fn b152_hub_is_not_a_destination() {
    let mut grid = PathGrids::default();
    let here = at(Space::World(7), 0.);
    let dest = at(Space::Interior(9), 0.);
    let entrance = at(here.space, 200000.);
    let hub = at(Space::Interior(8), 0.);
    connect(&mut grid, 1, at(here.space, 1000.), hub);
    connect(&mut grid, 2, hub, at(here.space, 199800.));
    connect(&mut grid, 3, entrance, dest);
    let nav = NavGraph::default();
    let params = PathParams::default();
    assert_eq!(
        outdoor_goal(&grid, &nav, here, dest, &params, &Default::default()),
        Some(entrance)
    );
}

#[test]
fn b151_installed_collision_and_b152_installed_city_approaches() {
    use nvf_play::phys::{prepare, PhysState, PosedGroup};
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
    let id = 0x1fc41;
    let pl = fnv_world::placed::placement(lo, schema, id).unwrap();
    let shapes = prepare::reference(&src, &pl, None, &mut Default::default());
    let mut phys = PhysState::default();
    phys.world =
        nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(Default::default()));
    phys.world.insert_ref(shapes.prepared.unwrap());
    let bodies = shapes.animated.expect("moving gate collision");
    phys.animated.insert(
        id,
        PosedGroup {
            pose: fnv_phys::RefPose::from_placement(&pl),
            bodies,
            shown: None,
        },
    );
    let refs = fnv_sim::RefTable::build(lo, schema);
    let forms = fnv_sim::FormStore::build(lo, schema);
    let game_data = fnv_game::data::GameData::build(
        lo,
        schema,
        fnv_script::FunctionTable::builtin().unwrap(),
        &serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).unwrap(),
        &refs,
    );
    let mut game = Game::new(
        &game_data,
        fnv_sim::World::new(&forms, &refs, Default::default()),
        Default::default(),
    );
    let blocked = |ph: &mut PhysState| {
        ph.world
            .queries_no_hitvol()
            .sweep_capsule(
                [707., 140., -70.],
                [707., 265., -70.],
                22.,
                110.,
                &Default::default(),
            )
            .is_some()
    };
    assert!(blocked(&mut phys));
    for open in [true, false, true] {
        assert!(game.set_ref_open(FormId(id), open).unwrap());
        phys.pose_scripted_groups(None, Some(&game));
        assert_eq!(blocked(&mut phys), !open);
        assert_eq!(
            default_grid_passage(&game, id, &phys.animated[&id].bodies.anim),
            !open
        );
        assert_eq!(is_physical_blocking_barrier(&game, id), !open);
        assert!(!phys.world.ref_bodies(id).is_empty());
    }
    let mut nav = NavGraph::default();
    let grid = PathGrids::load(lo, schema, index, &mut nav);
    let mut params = PathParams {
        open_locked: true,
        ..Default::default()
    };
    exclude_disabled(&grid, &nav, &game.world, &[], &mut params);
    let markers = nvf_play::pipboy::data::read::markers(lo, schema, &refs);
    let map = DataState::default();
    let start = Place {
        space: Space::World(60),
        pos: [28038.49, 146711.67, 25625.516],
    };
    let city = Place {
        space: Space::World(222014),
        pos: [-64640.684, 92030.66, 14184.0],
    };
    assert_eq!(map_root(&refs, 222014), Some(60));
    for (from, goal) in [
        (start, city),
        (
            city,
            Place {
                space: Space::Interior(177962),
                pos: [1102.0846, 2663.65, 6245.963],
            },
        ),
        (
            Place {
                space: Space::World(60),
                pos: [-181811., -30464., 599.],
            },
            at(Space::Interior(182471), 0.),
        ),
    ] {
        let anchor = outdoor_goal(&grid, &nav, from, goal, &params, &refs).unwrap();
        assert_eq!(anchor.space, Space::World(60));
        assert!(
            distance(from.pos, anchor.pos) > 61440.,
            "{from:?} {anchor:?}"
        );
        let options = candidate_markers(&markers, &map, &refs, 60, from, anchor, None, &[], None, None);
        let pick = options.iter().find(|(_, id, landing)| {
            game.world.present(FormId(*id))
                && route(&grid, *landing, goal, &params, &nav).is_ok_and(|p| {
                    route_improves_by(distance(from.pos, anchor.pos), p.length, FT_MIN_SAVINGS)
                })
        });
        assert!(
            pick.is_some_and(|(rem, _, _)| *rem < 61440.),
            "{from:?} {anchor:?} {pick:?}"
        );
    }
}

#[test]
fn b152_parent_gates_and_markers_follow_winning_links() {
    use nvf_play::pipboy::data::read::Marker;
    for shift in [0, 1 << 24] {
        let root = 70 + shift;
        let city = root + 1;
        let other = root + 2;
        let mut refs = fnv_sim::RefTable::default();
        refs.world_parents.insert(FormId(city), FormId(root));
        refs.world_parents.insert(FormId(other), FormId(root));
        let here = at(Space::World(other), 0.);
        let dest = at(Space::Interior(root + 3), 100.);
        let shop = at(Space::World(city), 100000.);
        let mut grid = PathGrids::default();
        let nav = NavGraph::default();
        let mut params = PathParams::default();
        assert_eq!(outdoor_goal(&grid, &nav, here, dest, &params, &refs), None);
        connect(&mut grid, 10, shop, dest);
        let near = at(Space::World(root), 99000.);
        let far = at(Space::World(root), 88000.);
        connect(&mut grid, 11, far, at(shop.space, 88000.));
        connect(&mut grid, 12, near, at(shop.space, 99000.));
        assert_eq!(
            outdoor_goal(&grid, &nav, here, dest, &params, &refs),
            Some(near)
        );
        params.refused_doors.push(12);
        assert_eq!(
            outdoor_goal(&grid, &nav, here, dest, &params, &refs),
            Some(far)
        );
        let map = DataState::default();
        let mut marker = Marker {
            name: if shift == 0 { "North" } else { "Norte" }.into(),
            form: root + 5,
            world: city,
            pos: shop.pos,
            kind: 0,
            flags: 3,
            radius: 0.,
            reputation: None,
        };
        let pick = |m: &Marker| {
            nearest_marker(std::slice::from_ref(m), &map, &refs, root, here, near, &[])
        };
        assert_eq!(pick(&marker).unwrap().1, marker.form);
        marker.world = root;
        assert!(pick(&marker).is_some());
        for flags in 0..3 {
            marker.flags = flags;
            assert_eq!(pick(&marker), None);
        }
        marker.flags = 3;
        marker.world = root + 9;
        assert_eq!(pick(&marker), None);
        refs.world_parents.insert(FormId(root), FormId(other));
        assert_eq!(map_root(&refs, city), None);
    }
}

#[test]
fn t37_installed_hall_hinges_and_child_city_travel() {
    let Ok(root) = std::env::var("NVF_OBLIVION_DATA") else {
        return;
    };
    let plugins = Box::leak(Box::new([fnv_esm::Plugin::open(
        &std::path::Path::new(&root).join("Data/Oblivion.esm"),
    )
    .unwrap()]));
    let lo = Box::leak(Box::new(fnv_esm::LoadOrder::new(plugins).unwrap()));
    let schema = Box::leak(Box::new(
        fnv_esm::Schema::load_dir(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/oblivion"),
        )
        .unwrap(),
    ));
    let ix = Box::leak(Box::new(fnv_world::WorldIndex::build(lo, schema)));
    let mut nav = NavGraph::default();
    let grid = PathGrids::load(lo, schema, ix, &mut nav);
    let refs = fnv_sim::RefTable::build(lo, schema);

    let fort = Space::Interior(0x3379a);
    let start = Place {
        space: fort,
        pos: [527.3486, -2099.0295, -783.30005],
    };
    let place = |id| {
        let r = refs.get(FormId(id)).unwrap();
        Place {
            space: Space::Interior(r.cell.unwrap().0),
            pos: r.pos,
        }
    };
    let coffin = place(0xc80dc);
    let inn = Space::Interior(refs.cell_by_edid("BrinaCrossInn").unwrap().0);
    let goal = place(0x2d06a);

    use nvf_play::phys::{cells::PhysCell, LoadCtx, PhysState};
    let mut phys = PhysState::default();
    phys.world =
        nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(Default::default()));
    let data = nvf_assets::data::GameData::open_for_plugins(
        &std::path::Path::new(&root).join("Data"),
        &["Oblivion.esm"],
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/nif"),
    )
    .unwrap();
    let d = nvf_play::PlayData {
        lo,
        schema,
        index: ix,
        world: 0,
        interior: Some(0x3379a),
        eye: start.pos,
        heading_deg: 0.,
        pitch_deg: 0.,
        auto_walk: 0.,
        start_at_cell_spot: false,
        packages: false,
    };
    let sim = nvf_play::sim::SimState::new_with_mod_roots(lo, schema, ix, &[]);
    let ctx = LoadCtx {
        d: &d,
        sim: &sim,
        data: Some(&data),
    };
    phys.load(&ctx, PhysCell::Interior(0x3379a));
    phys.player = Some(phys.world.add_character(0, Default::default(), start.pos));
    phys.world.update_queries();

    let mut script = nvf_play::script::ScriptState::over_plugins(plugins);
    let game = &mut script.rt.as_mut().unwrap().game;
    let player = FormId::PLAYER_REF;
    game.world.get(player).unwrap().cell = Some(FormId(0x3379a));
    game.set_loaded([FormId(0x3379a)].into_iter().collect());
    let openable = collect_openable_doors(game, &phys);
    let mut cache = crate::navmesh::OblivionRuntimeNavCache::default();
    let gate = FormId(0x3cd66);
    let key = game.world.lock_of(gate).unwrap().key.unwrap();
    let holder = FormId(0x3cd6a);
    assert!(requires_missing_key(game, gate.0));
    assert_eq!(game.world.item_count(holder, key).unwrap(), 1);
    let exit = place(0x3c041);
    let mut pr = PathParams {
        opens_doors: true,
        ..Default::default()
    };
    exclude_unusable_oblivion_doors(&grid, &nav, game, start, exit, &[], &mut pr);
    pr.refused_doors.push(gate.0);
    assert!(pr.refused_doors.contains(&0x3c040));
    let raw = fnv_world::pathgrid::PathGrid::from_load_order(lo);
    let pg = &raw[&0x3379a];
    assert_eq!(pg.adjacency[209], [104, 216]);
    assert!(grid.subspaces_in(fort).is_empty());
    for mode in [
        crate::nav::OblivionNavMode::ClassicPgrd,
        crate::nav::OblivionNavMode::Hybrid,
    ] {
        for forced in [false, true] {
            pr.open_locked = forced;
            assert!(route_for_mode(
                mode,
                &grid,
                start,
                coffin,
                &pr,
                &nav,
                &mut phys,
                Some(&mut cache),
                &openable
            )
            .is_err());
        }
        pr.open_locked = false;
        let (mut path, _) = route_for_mode(
            mode,
            &grid,
            start,
            exit,
            &pr,
            &nav,
            &mut phys,
            Some(&mut cache),
            &openable,
        )
        .unwrap();
        assert!(!crosses_refusal(&mut phys, &path.legs[0].points, &[gate.0]));
        assert!(add_hinge_stop(
            &mut path,
            &game.world,
            &mut phys,
            &pr.refused_doors
        ));
        // The refused leaf is behind us. A different key-only hinge is still ahead.
        let next = path.legs[0].door_stops[0].door;
        assert_eq!(next, 0xcf16);
        assert!(requires_missing_key(game, next));
        assert_ne!(game.world.lock_of(FormId(next)).unwrap().key, Some(key));
    }
    // Isolate real key possession from gameplay acquisition. Transfer the
    // authored inventory item, then let normal activation check the lock.
    assert_eq!(game.world.transfer(holder, player, key, 1).unwrap(), 1);
    assert_eq!(
        game.world.activate(player, gate).unwrap().unlocked_with,
        Some(key)
    );
    assert!(!requires_missing_key(game, gate.0));
    let openable = collect_openable_doors(game, &phys);
    for mode in [
        crate::nav::OblivionNavMode::ClassicPgrd,
        crate::nav::OblivionNavMode::Hybrid,
    ] {
        let (mut via, _) = route_for_mode(
            mode,
            &grid,
            start,
            coffin,
            &Default::default(),
            &nav,
            &mut phys,
            Some(&mut cache),
            &openable,
        )
        .unwrap();
        assert!(add_hinge_stop(&mut via, &game.world, &mut phys, &[]));
        assert!(!via.legs[0]
            .door_stops
            .iter()
            .any(|stop| stop.door == gate.0));
        assert_eq!(via.legs[0].points.last(), Some(&coffin.pos));
    }
    let (src, dst, edge) = grid
        .portal_edges(&Default::default(), &nav)
        .find(|(_, _, d)| d.door == 0x2edd9)
        .unwrap();
    assert_eq!(src, inn);
    let first = Place {
        space: inn,
        pos: [97.02405, 186.16568, 0.75010586],
    };
    let departure = route(&grid, first, goal, &PathParams::default(), &nav).unwrap();
    assert_eq!(departure.legs[0].door.unwrap().door, edge.door);
    assert_eq!(dst, Space::World(60));
    let here = Place {
        space: dst,
        pos: edge.arrival,
    };
    let mut w = World::new();
    w.insert_resource(nvf_play::PlayWorld(d));
    w.init_resource::<FastTravel>();
    w.init_resource::<DataState>();
    w.init_resource::<Messages<FastTravelAsk>>();
    w.init_resource::<Messages<FastTravelConfirmed>>();
    let mut aid = bevy::ecs::system::SystemState::<TravelAid>::new(&mut w);
    let mut travel = aid.get_mut(&mut w).unwrap();
    assert!(!travel.request(
        ((0, 0), 0., true),
        first,
        goal,
        &script,
        &sim,
        Some((&grid, &nav))
    ));
    assert!(travel.request(
        ((0, 0), 1., true),
        here,
        goal,
        &script,
        &sim,
        Some((&grid, &nav))
    ));
    let (id, _, _) = w.resource::<FastTravel>().pending.unwrap();
    assert_eq!(id, 0x20097);
    let marker = refs.get(FormId(id)).unwrap();
    let landing = Place {
        space: Space::World(refs.world_of(marker.cell.unwrap()).unwrap().0),
        pos: marker.pos,
    };
    let path = grid
        .route(landing, goal, &PathParams::default(), &nav)
        .unwrap();
    assert_eq!(path.legs.last().unwrap().points.last(), Some(&goal.pos));
}
#[test]
fn t37_only_reachable_destination_landings_survive_overrides() {
    use fnv_world::pathgrid::{PathGrid, PathGridPoint};
    use nvf_play::pipboy::data::read::Marker;
    for shift in [0, 1 << 24] {
        let root = shift + 85;
        let city = root + 1;
        let sibling = root + 2;
        let home = Space::World(root);
        let district = Space::World(city);
        let here = at(home, 0.);
        let entrance = at(district, 100.);
        let goal = at(Space::Interior(root + 3), 0.);
        let mut refs = fnv_sim::RefTable::default();
        refs.world_parents.insert(FormId(city), FormId(root));
        refs.world_parents.insert(FormId(sibling), FormId(root));
        let mut forms = fnv_sim::FormStore::default();
        let base = FormId(root + 5);
        forms.sigs.insert(base, *b"STAT");
        let mut sim = fnv_sim::World::new(&forms, &refs, Default::default());
        let mut marker = |world, x| {
            let pos = [x, 0., 0.];
            let form = sim.place(base, None, pos, [0.; 3], 1).unwrap().0;
            Marker {
                form,
                world,
                pos,
                flags: 3,
                name: if shift == 0 { "Harbor" } else { "Puerto" }.into(),
                kind: 0,
                radius: 0.,
                reputation: None,
            }
        };
        let good = marker(city, 500.);
        let wrong = marker(sibling, 80000.);
        let island = marker(city, 110.);
        let mut grid = PathGrids::assemble(
            std::collections::BTreeMap::from([(
                city,
                PathGrid {
                    cell: city,
                    form_id: city + 100,
                    points: [100., 500., 110., 120.]
                        .map(|x| PathGridPoint {
                            pos: [x, 0., 0.],
                            connection_count: 1,
                            enabled: true,
                            auto_generated: false,
                        })
                        .to_vec(),
                    adjacency: vec![vec![1], vec![0], vec![3], vec![2]],
                    inter_cell: vec![],
                    ref_links: vec![],
                },
            )]),
            |_| Some(district),
        );
        let mut nav = NavGraph::default();
        let params = PathParams::default();
        let map = DataState::default();
        let gate = at(home, 80000.);
        connect(&mut grid, 10, gate, entrance);
        assert!(travel_approach(&grid, &nav, here, goal, &params, &refs).is_none());
        connect(&mut grid, 11, entrance, goal);
        let pick = |sim: &fnv_sim::World<'_>, nav: &NavGraph, markers: &[Marker]| {
            let (anchor, child) = travel_approach(&grid, nav, here, goal, &params, &refs)?;
            let candidates = candidate_markers(
                markers,
                &map,
                &refs,
                root,
                here,
                anchor,
                child,
                &[],
                None,
                None,
            );
            choose_landing(&grid, nav, sim, goal, &params, child, 80000., candidates)
                .map(|(_, id)| id)
        };
        let mut markers = [wrong, island, good];
        assert_eq!(pick(&sim, &nav, &[]), None);
        assert_eq!(pick(&sim, &nav, &markers[..2]), None);
        assert_eq!(pick(&sim, &nav, &markers), Some(markers[2].form));
        markers[2].flags = 1;
        assert_eq!(pick(&sim, &nav, &markers), None);
        markers[2].flags = 3;
        sim.set_enabled(FormId(markers[2].form), false).unwrap();
        assert_eq!(pick(&sim, &nav, &markers), None);
        sim.set_enabled(FormId(markers[2].form), true).unwrap();
        nav.door_locks.insert(
            11,
            fnv_nav::graph::DoorLock {
                level: 100,
                key: None,
            },
        );
        assert_eq!(pick(&sim, &nav, &markers), None);
        nav.door_locks.clear();
        nav.disabled_doors.insert(11);
        assert_eq!(pick(&sim, &nav, &markers), None);
    }
}

#[test]
fn t47_installed_guild() {
    let Ok(root) = std::env::var("NVF_OBLIVION_DATA") else {
        return;
    };
    let plugins = Box::leak(Box::new(["Oblivion.esm", "DLCFrostcrag.esp"].map(|n| {
        fnv_esm::Plugin::open(&std::path::Path::new(&root).join("Data").join(n)).unwrap()
    })));
    let lo = Box::leak(Box::new(fnv_esm::LoadOrder::new(plugins).unwrap()));
    let schema = Box::leak(Box::new(
        fnv_esm::Schema::load_dir(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/oblivion"),
        )
        .unwrap(),
    ));
    let ix = Box::leak(Box::new(fnv_world::WorldIndex::build(lo, schema)));
    let mut nav = NavGraph::default();
    let grid = PathGrids::load(lo, schema, ix, &mut nav);
    let sim = nvf_play::sim::SimState::new_with_mod_roots(lo, schema, ix, &[]);
    let script = nvf_play::script::ScriptState::over_plugins(plugins);
    let g = &script.rt.as_ref().unwrap().game;
    let target = sim.refs.get(FormId(0x2d06a)).unwrap();
    let goal = Place {
        space: Space::Interior(target.cell.unwrap().0),
        pos: target.pos,
    };
    let here = Place {
        space: Space::World(60),
        pos: [92000., -142000., 100.],
    };
    // The additional master index used by the live run isn't part of the identity.
    let pad = FormId(0x0100_7b0f);
    let paired = sim.refs.get(pad).unwrap().teleport.unwrap().door;
    for id in [pad, paired] {
        let r = sim.refs.get(id).unwrap();
        assert!(sim.world.present(id));
        assert!(r.enable_parent.is_none() && g.ref_script(id).is_none());
        assert!(sim.world.lock_of(id).is_none());
        assert!(
            matches!(&sim.forms.get(r.base).unwrap().data,fnv_sim::forms::BaseData::Door(d) if d.minimal_use)
        );
    }
    let mut params = PathParams {
        open_locked: true,
        ..Default::default()
    };
    exclude_unusable_oblivion_doors(&grid, &nav, g, here, goal, &[], &mut params);
    let chain = crate::navmesh::find_portal_chain(&grid, &nav, here, goal, &params).unwrap();
    assert!(chain
        .iter()
        .all(|(_, edge)| edge.door != pad.0 && edge.door != paired.0));
    let city = travel_approach(&grid, &nav, here, goal, &params, sim.refs)
        .unwrap()
        .1
        .unwrap();
    let d = nvf_play::PlayData {
        lo,
        schema,
        index: ix,
        world: 60,
        interior: None,
        eye: here.pos,
        heading_deg: 0.,
        pitch_deg: 0.,
        auto_walk: 0.,
        start_at_cell_spot: false,
        packages: false,
    };
    let mut w = World::new();
    w.insert_resource(nvf_play::PlayWorld(d));
    w.init_resource::<FastTravel>();
    w.init_resource::<DataState>();
    w.init_resource::<Messages<FastTravelAsk>>();
    w.init_resource::<Messages<FastTravelConfirmed>>();
    let mut aid = bevy::ecs::system::SystemState::<TravelAid>::new(&mut w);
    assert!(aid.get_mut(&mut w).unwrap().request(
        ((0, 0), 1., true),
        here,
        goal,
        &script,
        &sim,
        Some((&grid, &nav))
    ));
    let id = w.resource::<FastTravel>().pending.unwrap().0;
    assert_eq!(id, 0x20097, "{id:x}");
    let marker = sim.refs.get(FormId(id)).unwrap();
    let landing = Place {
        space: Space::World(sim.refs.world_of(marker.cell.unwrap()).unwrap().0),
        pos: marker.pos,
    };
    assert_eq!(landing.space, city.space);
    params.open_locked = false;
    let local = grid.route(landing, goal, &params, &nav).unwrap();
    assert_eq!(local.legs.last().unwrap().points.last(), Some(&goal.pos));
    assert_eq!(
        local.legs.iter().filter(|leg| leg.door.is_some()).count(),
        1
    );
}

#[test]
fn t71_installed() {
    let Ok(root) = std::env::var("NVF_OBLIVION_DATA") else {
        return;
    };
    let data = std::path::Path::new(&root).join("Data");
    let mut plugins = vec![fnv_esm::Plugin::open(&data.join("Oblivion.esm")).unwrap()];
    let dlc = data.join("DLCOrrery.esp");
    if dlc.is_file() {
        plugins.push(fnv_esm::Plugin::open(&dlc).unwrap());
    }
    let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
    let schema = fnv_esm::Schema::load_dir(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/oblivion"),
    )
    .unwrap();
    let ix = fnv_world::WorldIndex::build(&lo, &schema);
    let mut nav = NavGraph::default();
    let grid = PathGrids::load(&lo, &schema, &ix, &mut nav);
    let mut script = nvf_play::script::ScriptState::over_plugins(&plugins);
    let g = &mut script.rt.as_mut().unwrap().game;
    g.world.advance_to_hour(11.22).unwrap();
    crate::resident_schedule::sync_portal_locks(g, &grid, &mut nav, 1, &mut None);
    for (world, xyz, cell, pos) in [
        (
            115483,
            [91020.32, -144742.63, 163.46],
            197934,
            [856., 244., 0.],
        ),
        (
            115485,
            [-69390.57, 293.5, 6750.15],
            163144,
            [170., -29., -812.],
        ),
        (
            115480,
            [27727.47, 146661.86, 25626.08],
            180595,
            [-804., 2349., -1336.],
        ),
    ] {
        if cell == 180595 && plugins.len() == 1 {
            continue;
        }
        let from = Place {
            space: Space::World(world),
            pos: xyz,
        };
        let goal = Place {
            space: Space::Interior(cell),
            pos,
        };
        let door = FormId(match cell {
            197934 => 0x33e23,
            163144 => 0x2fa65,
            _ => 0x865de,
        });
        let player = FormId::PLAYER_REF;
        let plan = |game: &fnv_game::Game<'_>, nav: &NavGraph| {
            let mut params = PathParams::default();
            exclude_unusable_oblivion_doors(&grid, nav, game, from, goal, &[], &mut params);
            route(&grid, from, goal, &params, nav)
        };
        let blocked = plan(g, &nav).unwrap_err();
        assert!(matches!(blocked, fnv_nav::PathError::Unreachable { expanded } if expanded > 0));
        let src = g.cell_of(door).unwrap();
        let space = crate::ai::cell_space(g, src.0);
        assert_eq!(crate::ai::accessible_exit(g, player, door, space), None);
        if let Some(key) = g.world.lock_of(door).unwrap().key {
            g.world.add_item(player, key, 1).unwrap();
        } else {
            g.world.unlock(door).unwrap();
            crate::resident_schedule::sync_portal_locks(g, &grid, &mut nav, 2, &mut None);
        }
        assert_eq!(
            crate::ai::accessible_exit(g, player, door, space),
            Some(cell)
        );
        let path = plan(g, &nav).unwrap();
        assert_eq!(path.legs.last().unwrap().space, goal.space);
        assert_eq!(
            path.legs.iter().rev().nth(1).unwrap().door.unwrap().door,
            door.0
        );
        for leg in &path.legs[..path.legs.len() - 1] {
            assert_eq!(leg.points.last().copied(), leg.door.unwrap().door_at);
        }
        if let Some(key) = g.world.lock_of(door).unwrap().key {
            g.world.remove_item(player, key, 1).unwrap();
            assert!(plan(g, &nav).is_err());
            let source = g.world.lock_source(door);
            g.world.unlock(source).unwrap();
            crate::resident_schedule::sync_portal_locks(g, &grid, &mut nav, 3, &mut None);
            assert!(plan(g, &nav).is_ok());
        }
    }
    // A live exterior cell cannot own the local pose of a resident behind a portal.
    for (actor, local) in [
        (FormId(0x1da93), [473., 250., -311.]),
        (FormId(0x11fc4), [483., 679., -252.]),
    ] {
        let interior = g.cell_of(actor).unwrap();
        let raw = PathParams {
            open_locked: true,
            through_disabled: true,
            through_minimal_use: true,
            ..Default::default()
        };
        let (source, _, door) = grid
            .portal_edges(&raw, &nav)
            .find(|(src, dst, _)| {
                matches!(src, Space::World(_)) && *dst == Space::Interior(interior.0)
            })
            .unwrap();
        let outside = g.cell_of(FormId(door.door)).unwrap();
        let resident = g.world.get(actor).unwrap();
        resident.pos = local;
        assert_eq!(route_pose(g, actor), Some((Some(interior), local)));
        g.world.get(actor).unwrap().cell = Some(outside);
        assert_eq!(route_pose(g, actor), None, "{actor:?} {source:?}");
        g.world.get(actor).unwrap().pos = door.door_at.unwrap();
        assert_eq!(
            route_pose(g, actor),
            Some((Some(outside), door.door_at.unwrap()))
        );
    }
}

#[test]
fn t71_locked_queue_must_not_relabel_another_rooms_coordinates() {
    for shift in [0, 1 << 24] {
        let here = at(Space::World(shift + 7), 40000.);
        let room = at(Space::Interior(shift + 9), 100.);
        let mut grid = PathGrids::default();
        let mut nav = NavGraph::default();
        let door = shift + 51;
        connect(&mut grid, door, at(here.space, 40020.), room);
        let mut queue = PlannedPortalQueue::default();
        let mut plan = |nav: &NavGraph, goal| {
            route_for_mode_with_portal_queue(
                &mut queue,
                crate::nav::OblivionNavMode::Hybrid,
                &grid,
                here,
                goal,
                &PathParams::default(),
                nav,
                &mut nvf_play::phys::PhysState::default(),
                None,
                &[],
                &mut None,
            )
        };
        let path = plan(&nav, room).unwrap().0;
        assert_eq!(path.legs[0].points.last(), Some(&[40020., 0., 0.]));
        assert!(plan(&nav, at(Space::Interior(shift + 10), 700.)).is_err());
        plan(&nav, room).unwrap();
        nav.set_door_lock(
            door + 100,
            Some(fnv_nav::graph::DoorLock {
                level: 50,
                key: None,
            }),
        );
        assert!(plan(&nav, room).is_err());
    }
}

#[test]
fn t71_missing_approach_cannot_borrow_interior_coordinates() {
    let from = at(Space::World(63), 20000.);
    let goal = at(Space::Interior(71), -34.);
    let mut grid = PathGrids::default();
    grid.connect(
        from,
        goal,
        DoorEdge {
            door: 21,
            to_door: 22,
            arrival: goal.pos,
            arrival_heading: 0.,
            to: 0,
            door_at: None,
        },
    );
    assert!(crate::navmesh::find_portal_chain(
        &grid,
        &NavGraph::default(),
        from,
        goal,
        &PathParams::default()
    )
    .is_none());
}
