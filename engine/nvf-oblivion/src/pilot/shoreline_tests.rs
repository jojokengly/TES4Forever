use super::*;
use fnv_nav::{pathgrid::PathGrids, NavGraph};
#[test]
fn t59_installed_shoreline() {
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

    let pos = [-3437., 68000., 11.];
    let mut phys = PhysState::default();
    phys.world =
        nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(Default::default()));
    let play = nvf_play::PlayData {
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
    phys.set_world(&play, 60);
    let ctx = nvf_play::phys::LoadCtx {
        d: &play,
        sim: &sim,
        data: Some(&assets),
    };
    // Only the player stream at the start, without preloading remote cells.
    for y in 15..=17 {
        for x in -2..=0 {
            phys.load(&ctx, nvf_play::phys::cells::PhysCell::Exterior(x, y));
        }
    }
    for (start, goal) in [
        (pos, [-3422., 72859., 52.]),
        (pos, [-5372., 70763., 52.]),
        (pos, [-6634., 73379., 52.]),
        ([-2395.2107, 69294.15, -102.69075], [-3422., 72859., 52.]),
    ] {
        if let Some(previous) = phys.player.take() {
            phys.world.remove_character(previous);
        }
        phys.player = Some(phys.world.add_character(0, Default::default(), start));
        phys.world.update_queries();
        let path = plan(&mut phys, &grid, &nav, goal);
        assert!(walk(&mut phys, path, goal));
    }
}

fn walk(phys: &mut PhysState, path: fnv_nav::Path, goal: [f32; 3]) -> bool {
    use nvf_play::player::{swim_velocity, velocity, MoveIntent, MoveSpeeds};
    let mut follower = fnv_nav::Follower::new(path);
    follower.arrive_radius = 28.;
    follower.goal_radius = 48.;
    let speeds = MoveSpeeds {
        walk: 86.,
        run: 180.,
    };
    let mut swam = false;
    for _ in 0..3600 {
        let pc = phys.player.as_ref().unwrap();
        let feet = pc.feet;
        let swimming = pc.swimming;
        swam |= swimming;
        let gap = distance(feet, goal);
        if gap <= 48. && (feet[2] - goal[2]).abs() < 160. {
            return swam;
        }
        let step = follower.steer(feet);
        let fnv_nav::Steer::Walk { dir, target, .. } = step else {
            panic!("unexpected {step:?} at {feet:?}")
        };
        let heading = dir[0].atan2(dir[1]);
        let pitch = swim_pitch_for_target(feet, if gap <= 512. { goal } else { target }, swimming);
        let mut intent = MoveIntent {
            forward: 1.,
            ..Default::default()
        };
        constrain_intent(phys, feet, heading, &mut intent);
        let [x, y, z] = if swimming {
            swim_velocity(&intent, heading, pitch, speeds)
        } else {
            let [x, y] = velocity(&intent, heading, speeds);
            [x, y, 0.]
        };
        phys.world.move_character(
            phys.player.as_mut().unwrap(),
            fnv_phys::CharacterInput {
                velocity: [x, y],
                vertical: z,
                ..Default::default()
            },
        );
    }
    panic!(
        "stalled at {:?} toward {goal:?}",
        phys.player.as_ref().unwrap().feet
    )
}

fn plan(phys: &mut PhysState, grid: &PathGrids, nav: &NavGraph, goal: [f32; 3]) -> fnv_nav::Path {
    let start = phys.player.as_ref().unwrap().feet;
    let space = Space::World(phys.worldspace);
    let (path, source) = route_for_mode(
        crate::nav::OblivionNavMode::ClassicPgrd,
        grid,
        Place { space, pos: start },
        Place { space, pos: goal },
        &Default::default(),
        nav,
        phys,
        None,
        &[],
    )
    .unwrap();
    assert_eq!(source, "swim");
    assert_eq!(phys.player.as_ref().unwrap().feet, start);
    path
}

#[test]
fn t59_remapped_shore_round_trip_and_sealed_cliff() {
    for (id, name, level) in [(3200u32, "Bay", 0f32), (9100, "Baie", 270.)] {
        let mut plugin = header(true, &[]);
        let cell = id + 1;
        let start = [2048., 800., level + 12.];
        let goal = [2048., 2300., level - 190.];
        let mut data = [0u8; 24];
        for (chunk, v) in data.chunks_exact_mut(4).zip(goal) {
            chunk.copy_from_slice(&v.to_le_bytes());
        }
        let target = rec(
            b"REFR",
            id + 2,
            &[sub(b"NAME", &(id + 3).to_le_bytes()), sub(b"DATA", &data)].concat(),
            true,
        );
        plugin.extend(grup_top(
            b"STAT",
            &rec(
                b"STAT",
                id + 3,
                &sub(b"FULL", format!("{name}\0").as_bytes()),
                true,
            ),
            true,
        ));
        let mut cells = rec(
            b"CELL",
            cell,
            &[
                sub(b"FULL", format!("{name}\0").as_bytes()),
                sub(b"DATA", &[2]),
                sub(b"XCLC", &[0; 8]),
                sub(b"XCLW", &level.to_le_bytes()),
            ]
            .concat(),
            true,
        );
        cells.extend(group(cell, 6, &group(cell, 9, &target, true), true));
        let mut world = rec(
            b"WRLD",
            id,
            &sub(b"EDID", format!("{name}\0").as_bytes()),
            true,
        );
        world.extend(group(id, 1, &group(0, 4, &group(0, 5, &cells, true), true), true));
        plugin.extend(grup_top(b"WRLD", &world, true));
        let plugins = Box::leak(Box::new([fnv_esm::Plugin::parse(
            &plugin,
            "Coast.esm".into(),
        )
        .unwrap()]));
        let lo = Box::leak(Box::new(fnv_esm::LoadOrder::new(plugins).unwrap()));
        let schema = Box::leak(Box::new(
            fnv_esm::Schema::load_dir(
                std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/oblivion"),
            )
            .unwrap(),
        ));
        let index = Box::leak(Box::new(fnv_world::WorldIndex::build(lo, schema)));
        let sim = nvf_play::sim::SimState::new_with_mod_roots(lo, schema, index, &[]);
        let placed = sim.refs.get(FormId(id + 2)).unwrap();
        assert_eq!(placed.pos, goal);
        let play = nvf_play::PlayData {
            lo,
            schema,
            index,
            world: id,
            interior: None,
            eye: start,
            heading_deg: 0.,
            pitch_deg: 0.,
            auto_walk: 0.,
            start_at_cell_spot: false,
            packages: false,
        };
        let mut phys = scene();
        phys.worldspace = id;
        phys.load(
            &nvf_play::phys::LoadCtx {
                d: &play,
                sim: &sim,
                data: None,
            },
            nvf_play::phys::cells::PhysCell::Exterior(0, 0),
        );
        let heights: Vec<_> = (0..33 * 33)
            .map(|i| level + 10. - (((i / 33) as f32 * 128. - 900.) * 0.32).clamp(0., 360.))
            .collect();
        phys.world.add_terrain((0, 0), &heights);
        phys.world
            .place_character(phys.player.as_mut().unwrap(), start);
        phys.world.update_queries();
        let grid = PathGrids::default();
        let nav = NavGraph::default();
        assert_eq!(phys.world.water_surface_for(goal), Some(level));
        let path = plan(&mut phys, &grid, &nav, placed.pos);
        assert!(walk(&mut phys, path, goal));
        let swimmer = phys.player.as_ref().unwrap();
        assert!(swimmer.swimming && swimmer.feet[2] < level - 145.);
        let back = plan(&mut phys, &grid, &nav, start);
        assert!(walk(&mut phys, back, start));
        assert!(phys.player.as_ref().unwrap().grounded && !phys.player.as_ref().unwrap().swimming);
        let space = Space::World(id);
        let attempt = |phys: &mut PhysState| {
            swim_route(
                &grid,
                phys,
                Place { space, pos: start },
                Place { space, pos: goal },
            )
        };
        assert!(phys
            .world
            .add_static_box(id + 4, [2048., 1500., level], [2200., 30., 600.]));
        phys.world.update_queries();
        assert!(attempt(&mut phys).is_none(), "sealed water crossing");
        phys.world.remove_ref(id + 4);
        phys.world
            .set_water(fnv_phys::WaterArea::Exterior(0, 0), None);
        assert!(attempt(&mut phys).is_none(), "dry cell");
        phys.world
            .set_water(fnv_phys::WaterArea::Exterior(0, 0), Some(level));
        let cliff: Vec<_> = (0..33 * 33)
            .map(|i| {
                if i / 33 <= 8 {
                    level + 10.
                } else {
                    level - 550.
                }
            })
            .collect();
        phys.world.add_terrain((0, 0), &cliff);
        phys.world.update_queries();
        assert!(attempt(&mut phys).is_none(), "vertical bank");
    }
}
