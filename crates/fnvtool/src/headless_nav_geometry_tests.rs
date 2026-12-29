use super::*;
use fnv_collide::Motion;

fn block(size: Pos) -> CollisionObject {
    CollisionObject {
        node: None,
        node_block: 0,
        node_transform: Iso::IDENTITY,
        body_transform: Iso::IDENTITY,
        motion: Motion::Static,
        layer: 1,
        mass: 0.,
        friction: 0.5,
        restitution: 0.,
        shape: Arc::new(Shape::Box { half_extents: size }),
        shell: 0.,
        material: None,
        wind: false,
    }
}

#[test]
fn remapped_rotated_wall_gap_and_deck() {
    for (base, origin, angle) in [
        (31, [0., 0., 0.], 0.),
        (0x3000100, [305., -512., 70.], std::f32::consts::FRAC_PI_2),
    ] {
        let transform = Iso {
            translation: origin,
            rotation: fnv_world::transform::ref_rotation([0., 0., angle]),
        };
        let mut w = PhysWorld::new(Default::default());
        let pose = |id, at| RefPose {
            form_id: base + id,
            position: transform.apply(at),
            rotation: transform.rotation,
            scale: 1.,
        };
        let a = transform.apply([-60., 0., 0.]);
        let b = transform.apply([60., 0., 0.]);
        let check = |w: &mut PhysWorld| clear(w, a, b, Body::walker(100., 1.), None);
        assert!(!check(&mut w));
        for (id, x) in [(1, -60.), (2, 60.)] {
            w.add_ref(&pose(id, [x, 0., -5.]), &[block([30., 80., 5.])]);
        }
        assert!(!check(&mut w), "unsupported midpoint");
        w.add_ref(&pose(3, [0., 0., -5.]), &[block([30., 80., 5.])]);
        assert!(check(&mut w));
        assert!(!clear(
            &mut w,
            a,
            b,
            Body::walker(100., 1.),
            Some(origin[2] + 1.)
        ));
        w.add_ref(&pose(4, [0., 0., 68.]), &[block([0.25, 90., 70.])]);
        assert!(!check(&mut w));
        w.remove_ref(base + 4);
        assert!(check(&mut w));
        w.add_ref(&pose(5, [0., 0., 70.]), &[block([120., 90., 1.])]);
        assert!(!check(&mut w));
    }
}
#[test]
fn missing_and_corrupt_models_are_not_decorations() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("meshes");
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(dir.join("broken.nif"), b"not a NIF").unwrap();
    let schema = fnv_nif::Schema::load_dir(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/nif"),
    )
    .unwrap();
    let vfs = Vfs::open(root.path(), &[]).unwrap();
    let mut models = Models {
        vfs: &vfs,
        schema: &schema,
        cache: HashMap::new(),
        water: HashMap::new(),
        doors: HashMap::new(),
        visual_only_static: HashSet::new(),
        errors: HashMap::new(),
    };
    assert!(models.objects("meshes\\missing.nif").is_err());
    assert!(models.objects("meshes\\broken.nif").is_err());
    assert!(models.cache.is_empty());
}

#[test]
fn sight_only_barrier_and_invalid_body() {
    let mut w = PhysWorld::new(Default::default());
    let pose = |form_id, z| RefPose {
        form_id,
        position: [0., 0., z],
        rotation: Iso::IDENTITY.rotation,
        scale: 1.,
    };
    w.add_ref(&pose(1, -4.), &[block([120., 120., 4.])]);
    let (a, b) = ([-44., 0., 0.], [44., 0., 0.]);
    assert!(!clear(&mut w, a, b, Body::walker(f32::NAN, 1.), None));
    assert!(!clear(&mut w, a, b, Body::walker(100., 0.), None));
    let mut screen = block([1., 44., 64.]);
    screen.layer = layers::LINE_OF_SIGHT;
    w.add_ref(&pose(2, 64.), &[screen]);
    assert!(!clear(&mut w, a, b, Body::walker(140., 1.), None));
}

#[path = "aimed_tests.rs"]
mod aimed_tests;

#[path = "crea_body_130_tests.rs"]
mod crea_body_130_tests;
#[path = "drop_geometry_tests.rs"]
mod drop_geometry_tests;
#[path = "headless_nav_slope_tests.rs"]
mod slope_tests;
#[path = "nav_cov_94d1_tests.rs"]
mod nav_cov_94d1_tests;
#[path = "targeted_scroll_134_tests.rs"]
mod targeted_scroll_134_tests;
#[path = "nav_cov_94d1n_tests.rs"]
mod nav_cov_94d1n_tests;
#[path = "ground_equip_107_tests.rs"]
mod ground_equip_107_tests;

#[path = "companion_handoff_95b2d_tests.rs"]
mod companion_handoff_95b2d_tests;
#[path = "nav_cov_94d1s2_tests.rs"]
mod nav_cov_94d1s2_tests;
#[path = "spell_multi_collider_140_tests.rs"]
mod spell_multi_collider_140_tests;

#[test]
fn seam95_coverage_corner_water_barrier_and_live_stamp() {
    use fnv_game::game::GameConfig;
    use fnv_sim::{SimConfig, World};
    for b in [4100, 7801] {
        let (data, forms, mut refs) = aimed_tests::scene(b, b"OPEN", 2, 40, false,
            Some(|_,_|Some(Body::walker(140.,1.))), 320.);
        let world = FormId(b + 30);
        let west = FormId(b + 31);
        let east = FormId(b + 32);
        let blocker = FormId(b + 3);
        let player = FormId::PLAYER_REF;
        let start = [-17., 640., 0.];
        let across = [26., 640., 0.];
        let space = Space::World(world.0);
        let mut cells = BTreeMap::new();
        for (id, xy) in [
            (west, (-1, 0)),
            (east, (0, 0)),
            (FormId(b + 33), (-1, -1)),
            (FormId(b + 34), (0, -1)),
        ] {
            refs.world_grid.entry(world).or_default().insert(xy, id);
            refs.cell_world.insert(id, world);
            cells.insert(
                id,
                Cell {
                    drops: None,
                    space,
                    land: Some((xy, vec![0.; 33 * 33])),
                    water: None,
                    entries: vec![],
                },
            );
        }
        // Keep the placement index live for actor coverage. Move the
        // obstacle via the runtime world instead of editing the ref table.
        let obstacle = refs.get(blocker).unwrap();
        let moved = [320., 640., 45.];
        cells.get_mut(&east).unwrap().entries.push(Entry {
            id: blocker,
            base: obstacle.base,
            pose: RefPose {
                form_id: blocker.0,
                position: moved,
                rotation: Iso::IDENTITY.rotation,
                scale: 1.,
            },
            door: None,
            speedtree: None,
            geometry: Some(fnv_phys::RefCollision {
                objects: vec![block([2., 22., 42.])],
                ..Default::default()
            }),
        });
        let mut g = Game::new(
            &data,
            World::new(&forms, &refs, SimConfig::default()),
            GameConfig::default(),
        );
        g.set_actor_place(blocker, Some(east), moved, 0.).unwrap();
        g.set_actor_place(player, Some(west), start, 0.).unwrap();
        g.set_loaded([west, east].into_iter().collect());
        let mut assets = Arc::new(Assets {
            cells,
            grids: BTreeMap::new(),
            spaces: HashMap::new(),
            beds: Default::default(),
            creatures: BTreeMap::new(),
            unknown: BTreeMap::new(),
            diagnostics: BTreeMap::new(),
        });
        let make = |assets: &Arc<Assets>| assets.new_case(|_, _| Some(Body::walker(140., 1.)));
        let nav = make(&assets);
        // Query the opposite landing before publishing any transport.
        assert!(nav.landing_clear(&g, player, east, [240., 640., 0.]));
        assert!(!nav.landing_clear(&g, player, east, [320., 640., 0.]));
        assert!(!nav.landing_clear(&g, player, east, [240., 640., 110.]));
        assert!(!nav.landing_clear(&g, player, east, [2., 640., 0.]));
        assert_eq!(live(&g, player), Some((west, start)));
        let near = [240., 640., 0.];
        g.set_actor_place(player, Some(east), near, 0.).unwrap();
        assert!(nav.door_contact(&g, player, blocker));
        // A target blocks normal walking but not its own animation. A
        // different actor remains solid even when the target is in reach.
        let plan=fnv_game::ai::headless::BedPlan {
            index:0,marker:1,entry:near,heading:0.,occupied:[320.,640.,0.],
            exit:near,enter_seconds:1.,exit_seconds:1.,
        };
        assert!(!nav.walkable(&g,player,near,plan.occupied));
        assert!(nav.bed_clear(&g,player,blocker,plan));
        assert!(!nav.bed_clear(&g,player,blocker,fnv_game::ai::headless::BedPlan{exit:plan.occupied,..plan}));
        assert!(!nav.bed_clear(&g,player,FormId(b+20),plan));
        let rival = FormId(b+10);
        g.set_actor_place(rival,Some(east),[315.,672.,0.],0.).unwrap();
        assert!(nav.door_contact(&g,player,blocker));
        assert!(!nav.bed_clear(&g,player,blocker,plan));
        g.set_actor_place(rival,Some(east),[280.,640.,0.],0.).unwrap();
        assert!(!nav.door_contact(&g,player,blocker));
        assert!(!nav.bed_clear(&g,player,blocker,plan));
        g.set_actor_place(rival,Some(FormId(b+1)),[160.,0.,0.],0.).unwrap();
        g.set_actor_place(player, Some(east), [160., 640., 0.], 0.).unwrap();
        assert!(!nav.door_contact(&g, player, blocker));
        g.set_actor_place(player, Some(west), start, 0.).unwrap();
        assert!(nav.walkable(&g, player, start, across));
        assert!(!nav.walkable(&g, player, across, start));
        g.world.get(blocker).unwrap().pos[0] = 2.;
        assert!(!nav.walkable(&g, player, start, start));
        g.world.get(blocker).unwrap().pos[0] = 320.;
        assert!(nav.walkable(&g, player, start, start));
        g.set_loaded([west].into_iter().collect());
        assert!(!nav.walkable(&g, player, start, start));
        let local = [-64., 640., 0.];
        g.set_actor_place(player, Some(west), local, 0.).unwrap();
        assert!(nav.walkable(&g, player, local, local));
        let corner = [-8., 8., 0.];
        g.set_actor_place(player, Some(west), corner, 0.).unwrap();
        g.set_loaded([west, east, FormId(b + 33)].into_iter().collect());
        assert!(!nav.walkable(&g, player, corner, corner));
        g.set_loaded(assets.cells.keys().copied().collect());
        assert!(nav.walkable(&g, player, corner, corner));
        drop(nav);
        g.set_actor_place(player, Some(west), start, 0.).unwrap();
        let pass = |a: &Arc<Assets>| make(a).walkable(&g, player, start, across);

        Arc::get_mut(&mut assets).unwrap().cells.get_mut(&east).unwrap().water = Some(10.);
        assert!(!pass(&assets));
        Arc::get_mut(&mut assets).unwrap().cells.get_mut(&east).unwrap().water = None;
        Arc::get_mut(&mut assets).unwrap().spaces.insert(
            space,
            vec![SubSpaceVolume::from_placement(
                b + 50,
                space,
                across,
                [20., 200., 200.],
                [0.; 3],
                1.,
            )],
        );
        assert!(!pass(&assets));
        Arc::get_mut(&mut assets).unwrap().spaces.clear();
        Arc::get_mut(&mut assets)
            .unwrap()
            .cells
            .get_mut(&east)
            .unwrap()
            .land
            .as_mut()
            .unwrap()
            .1
            .fill(128.);
        assert!(!pass(&assets));
        Arc::get_mut(&mut assets).unwrap().cells.get_mut(&east).unwrap().land = None;
        assert!(!pass(&assets));
    }
}

#[test]
fn remote_129a_checks_interior_support_and_current_occupancy() {
    use fnv_game::game::GameConfig;
    use fnv_sim::{SimConfig, World};
    let b = 5500;
    let (data, forms, refs) = aimed_tests::scene(
        b, b"SEFF", 2, 40, false, Some(|_, _| Some(Body::walker(140., 1.))), 320.,
    );
    let room = FormId(b + 1);
    let floor = FormId(b + 3);
    let actor = FormId(b + 17);
    let other = FormId(b + 10);
    let source = FormId(b + 30);
    let feet = [0.; 3];
    let cell = Cell {
        drops: None,
        space: Space::Interior(room.0),
        land: None,
        water: None,
        entries: vec![Entry {
            id: floor,
            base: FormId(b + 2),
            pose: RefPose { form_id: floor.0, position: [0., 0., -5.], rotation: Iso::IDENTITY.rotation, scale: 1. },
            door: None,
            speedtree: None,
            geometry: Some(fnv_phys::RefCollision {
                objects: vec![block([60., 60., 5.])],
                ..Default::default()
            }),
        }],
    };
    let assets = Arc::new(Assets {
        cells: BTreeMap::from([(room, cell)]),
        grids: BTreeMap::new(),
        spaces: HashMap::new(),
        beds: Default::default(),
        creatures: BTreeMap::new(),
        unknown: BTreeMap::new(),
        diagnostics: BTreeMap::new(),
    });
    let nav = assets.new_case(|_, _| Some(Body::walker(100., 1.)));
    let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
    for id in [actor, FormId::PLAYER_REF] {
        g.set_actor_place(id, Some(source), feet, 0.).unwrap();
    }
    g.set_loaded([source].into_iter().collect());
    let allows = |g: &Game<'_>| nav.remote_landing_clear(g, actor, room, feet);
    assert!(allows(&g));
    assert!(!nav.landing_clear(&g, actor, room, feet));
    assert!(!nav.remote_landing_clear(&g, actor, room, [0., 0., 100.]));
    assert!(!assets.new_case(|_, _| None).remote_landing_clear(&g, actor, room, feet));
    g.set_actor_place(other, Some(room), feet, 0.).unwrap();
    assert!(!allows(&g));
    g.extra.entry(other).or_default().dead = true;
    assert!(!allows(&g));
    g.set_actor_place(other, Some(source), feet, 0.).unwrap();
    assert!(allows(&g));
    let spawned = g.world.place(FormId(b + 9), Some(room), feet, feet, 1).unwrap();
    assert!(!allows(&g));
    g.world.set_enabled(spawned, false).unwrap();
    assert!(allows(&g));
    g.world.place(FormId(b + 2), Some(room), feet, feet, 1).unwrap();
    assert!(!allows(&g));
    assert_eq!(g.loaded_cells, [source].into_iter().collect());
}

#[test]
fn remote_129b_segment_clear_checks_obstacles_and_actors() {
    use fnv_game::game::GameConfig;
    use fnv_sim::{SimConfig, World};
    let b = 8200u32;
    let (mut data, forms, refs) = aimed_tests::scene(
        b,
        b"SEFF",
        2,
        40,
        false,
        Some(|_, _| Some(Body::walker(140., 1.))),
        320.,
    );
    let room = FormId(b + 1);
    let source = FormId(b + 30);
    let floor = FormId(b + 3);
    let other = FormId(b + 10);
    let start = [-60., 0., 0.];
    let end = [60., 0., 0.];
    let cell = Cell {
        space: Space::Interior(room.0),
        land: None,
        water: None,
        entries: vec![Entry {
            id: floor,
            base: FormId(b + 2),
            pose: RefPose {
                form_id: floor.0,
                position: [0., 0., -5.],
                rotation: Iso::IDENTITY.rotation,
                scale: 1.,
            },
            door: None,
            speedtree: None,
            geometry: Some(fnv_phys::RefCollision {
                objects: vec![block([120., 80., 5.])],
                ..Default::default()
            }),
        }],
        drops: None,
    };
    let mut cells = BTreeMap::new();
    cells.insert(room, cell);
    let assets = Arc::new(Assets {
        cells,
        grids: BTreeMap::new(),
        spaces: HashMap::new(),
        beds: Default::default(),
        creatures: BTreeMap::new(),
        unknown: BTreeMap::new(),
        diagnostics: BTreeMap::new(),
    });
    let nav = assets.new_case(|_, _| Some(Body::walker(140., 1.)));
    data.headless_navigation = Some(nav.clone());
    let mut g = Game::new(
        &data,
        World::new(&forms, &refs, SimConfig::default()),
        GameConfig::default(),
    );
    let actor = FormId::PLAYER_REF;
    g.set_loaded([source].into_iter().collect());
    g.set_actor_place(actor, Some(source), [0.; 3], 0.).unwrap();
    g.set_actor_place(other, Some(source), [0.; 3], 0.).unwrap();

    // Clear segment passes.
    assert!(nav.remote_segment_clear(&g, actor, room, start, end));
    // Floor tilted/moved out from under midpoint fails segment.
    g.world.get(floor).unwrap().pos = [0., 200., -5.];
    assert!(!nav.remote_segment_clear(&g, actor, room, start, end));
    g.world.get(floor).unwrap().pos = [0., 0., -5.];
    assert!(nav.remote_segment_clear(&g, actor, room, start, end));
    // Intervening NPC actor capsule mid-segment fails even though both endpoints are clear.
    g.set_actor_place(other, Some(room), [0., 0., 0.], 0.).unwrap();
    assert!(!nav.remote_segment_clear(&g, actor, room, start, end));
    g.set_actor_place(other, Some(source), [0.; 3], 0.).unwrap();
    assert!(nav.remote_segment_clear(&g, actor, room, start, end));
    // Unaccounted spawned ref fails closed.
    let spawned = g.world.place(FormId(b + 9), Some(room), [0.; 3], [0.; 3], 1).unwrap();
    assert!(!nav.remote_segment_clear(&g, actor, room, start, end));
    g.world.set_enabled(spawned, false).unwrap();
    assert!(nav.remote_segment_clear(&g, actor, room, start, end));
    // Default Navigation trait method returns false.
    struct Plain;
    impl Navigation for Plain {
        fn grid(&self, _: FormId) -> Option<&PathGrid> { None }
        fn speed(&self, _: &Game<'_>, _: FormId) -> f32 { 0. }
        fn walkable(&self, _: &Game<'_>, _: FormId, _: Pos, _: Pos) -> bool { false }
        fn contact(&self, _: &Game<'_>, _: FormId, _: FormId) -> bool { false }
    }
    assert!(!Plain.remote_segment_clear(&g, actor, room, start, end));
}
