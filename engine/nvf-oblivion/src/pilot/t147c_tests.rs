use super::*;
use fnv_nav::{pathgrid::PathGrids, NavGraph};
#[test]
fn t147c_installed_physical_approaches() {
    let Ok(root) = std::env::var("NVF_OBLIVION_DATA") else {
        return;
    };
    let data = crate::test_fixtures::data_dir(&root);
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

    use fnv_nav::Space::World;
    let mut failures = Vec::new();
    let mut exercised = 0;
    let sc = ScriptState::over_plugins(plugins);
    let initial = &sc.rt.as_ref().unwrap().game;
    for (raw_id, pos) in [
        (0x1c133, [-85903.97, 37665.234, 11478.516]),
        (0x26acd, [110554.25, -104302.445, 3556.0935]),
        (0x26ae6, [75965.09, -87947.47, 3369.0083]),
        (0x26b5b, [-202644.61, 10410.667, 5698.202]),
        (0x98206, [111068.65, 137197.75, 22142.078]),
        (0x1ec8a, [0.; 3]),
        (0x26b31, [0.; 3]),
        (0x1c13b, [0.; 3]),
        (0x26b56, [0.; 3]),
        (0x26b73, [0.; 3]),
        (0x2710b, [0.; 3]),
        (0x26f92, [0.; 3]),
        (0x1e70b, [0.; 3]),
        (0x1ecbf, [0.; 3]),
        (0x26b7a, [0.; 3]),
    ] {
        let world = 60;
        let dest = World(world);
        let id = FormId(raw_id);
        let to = sim.refs.get(id).unwrap().pos;
        let pos = if pos == [0.; 3] {
            grid.nearest_connected_in_space(
                Place {
                    space: dest,
                    pos: to,
                },
                1024.,
            )
            .unwrap()
            .pos
        } else {
            pos
        };
        let mut phys = PhysState::default();
        phys.world = nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(
            Default::default(),
        ));
        let play = nvf_play::PlayData {
            lo,
            schema,
            index,
            world,
            interior: None,
            eye: pos,
            heading_deg: 0.,
            pitch_deg: 0.,
            auto_walk: 0.,
            start_at_cell_spot: false,
            packages: false,
        };
        phys.set_world(&play, world);
        let ctx = nvf_play::phys::LoadCtx {
            d: &play,
            sim: &sim,
            data: Some(&assets),
        };

        for (x, y) in nvf_play::phys::cells::wanted(fnv_world::cell_of(pos[0], pos[1])) {
            phys.load(&ctx, nvf_play::phys::cells::PhysCell::Exterior(x, y));
        }
        phys.player = Some(phys.world.add_character(0, default(), pos));
        phys.world.update_queries();
        let start = Place {
            space: World(world),
            pos,
        };
        let goal = Place {
            space: dest,
            pos: to,
        };
        let params = fnv_nav::PathParams {
            opens_doors: true,
            max_expanded: 5000,
            ..default()
        };
        let mut cache = crate::navmesh::OblivionRuntimeNavCache::default();
        assert!(phys.world.fixed_bounds().is_some() && phys.ready_at(pos));

        let bounds = phys.world.ref_collision_box(raw_id);
        let floor = crate::locomotion::ground_feet(&mut phys, to, 16., 32., [0.; 2], &[])
            .map(|h| (h.owner, h.point));
        let eye = Vec3::from(pos) + Vec3::Z * nvf_play::player::EYE_HEIGHT;
        let hit = phys
            .ray(
                eye.to_array(),
                (Vec3::from(to) - eye).normalize().to_array(),
                1500.,
                default(),
            )
            .map(|h| (h.owner, h.point));
        let stance = crate::navmesh::interaction_approach(&mut phys, &grid, start, goal, id, 100.);
        let goal = stance.unwrap_or(goal);
        let result = route_for_mode_with_portal_queue(
            &mut Default::default(),
            crate::nav::OblivionNavMode::Hybrid,
            &grid,
            start,
            goal,
            &params,
            &nav,
            &mut phys,
            Some(&mut cache),
            &[],
            &mut None,
        );

        eprintln!("{raw_id:x} bounds={bounds:?} floor={floor:?} first={hit:?}");
        eprintln!(
            "{raw_id:x} pivot approach={stance:?} route={:?}",
            result.as_ref().map(|r| r.0.end())
        );
        let goal = Place {
            space: dest,
            pos: to,
        };
        for hz in [60, 30] {
            if let Some(c) = phys.player.take() {
                phys.world.remove_character(c);
            }
            phys.world.set_step(1. / hz as f32);
            phys.player = Some(phys.world.add_character(0, default(), pos));
            for _ in 0..hz * 2 {
                if phys
                    .world
                    .move_character(phys.player.as_mut().unwrap(), default())
                    .grounded
                {
                    break;
                }
            }
            let feet = phys.player.as_ref().unwrap().feet;
            let eye = (Vec3::from(feet) + Vec3::Z * nvf_play::player::EYE_HEIGHT).to_array();
            let start = Place { pos: feet, ..start };
            let view = shoulder(hz, eye);
            eprintln!("start {raw_id:x} {hz}Hz {feet:?}");
            if !in_reach(&mut phys, id, feet, eye, view.as_ref()) {
                let Some(path) = activator_path(
                    &mut phys,
                    &grid,
                    &nav,
                    &params,
                    start,
                    goal,
                    id,
                    eye,
                    view.as_ref(),
                    &mut cache,
                ) else {
                    eprintln!("no stance {raw_id:x} start={feet:?}");
                    failures.push(raw_id);
                    continue;
                };
                eprintln!("route {raw_id:x} {:?}", path.legs[0].points);
                if !walk_to_pick(&mut phys, path, hz, id) {
                    failures.push(raw_id);
                    continue;
                }
            }
            if hz == 30 {
                continue;
            }
            let feet = phys.player.as_ref().unwrap().feet;

            let player = FormId::PLAYER_REF;
            let cell = sim.refs.world_cell_at(FormId(world), feet).unwrap();
            let restore = |game: &fnv_game::Game<'static>| {
                use fnv_game::snapshot_serde::{snapshot_from_slice, snapshot_to_vec};
                let snap =
                    snapshot_from_slice(&snapshot_to_vec(&game.snapshot()).unwrap()).unwrap();
                let w = fnv_sim::World::restore(game.world.forms, game.world.placed, &snap.sim)
                    .unwrap();
                fnv_game::Game::restore(game.data, w, game.cfg.clone(), &snap).unwrap()
            };
            let mut g = restore(initial);
            g.set_actor_place(player, Some(cell), feet, 0.).unwrap();
            let mut g = restore(&g);
            assert_eq!(g.world.peek(player).unwrap().pos, feet);
            assert!(g.ref_script(id).is_some());
            let response = g
                .activate(player, id, fnv_game::game::ActMode::Hand)
                .unwrap();
            assert_eq!(response["result"], "script");
            let after = restore(&g);
            assert_eq!(after.cell_of(player), Some(cell));
            exercised += 1;
        }
    }
    assert!(failures.is_empty(), "{failures:x?}");
    assert_eq!(exercised, 15);
}

#[test]
fn t147c_translated_override_cold_and_isolation() {
    for (offset, tes4, patch) in [
        (3210u32, true, false),
        (7500, true, false),
        (7500, true, true),
        (9210, false, false),
    ] {
        let id = FormId(offset + 2);
        let cell = FormId(offset + 3);
        let plugin = |edited: bool| {
            let mut b = if edited {
                header(tes4, &["Machines.esm"])
            } else {
                header(tes4, &[])
            };
            if !edited {
                b.extend(grup_top(
                    b"ACTI",
                    &rec(
                        b"ACTI",
                        offset,
                        &[
                            sub(
                                b"EDID",
                                if offset == 3210 {
                                    b"ShrineDecoy\0"
                                } else {
                                    b"Machine\0"
                                },
                            ),
                            sub(b"FULL", b"Effigie\0"),
                            sub(b"DATA", &[0; 10]),
                        ]
                        .concat(),
                        tes4,
                    ),
                    tes4,
                ));
            }
            let pose = [60f32, 0., if edited { 540. } else { 380. }, 0., 0., 1.57];
            let data = pose
                .into_iter()
                .flat_map(f32::to_le_bytes)
                .collect::<Vec<_>>();
            let placed = rec(
                b"REFR",
                id.0,
                &[sub(b"NAME", &offset.to_le_bytes()), sub(b"DATA", &data)].concat(),
                tes4,
            );
            let mut content = rec(b"CELL", cell.0, &sub(b"EDID", b"Bibliotheque\0"), tes4);
            content.extend(group(cell.0, 6, &group(cell.0, 8, &placed, tes4), tes4));
            b.extend(grup_top(b"CELL", &content, tes4));
            fnv_esm::Plugin::parse(&b, if edited { "Patch.esp" } else { "Machines.esm" }.into())
                .unwrap()
        };
        let mut files = vec![plugin(false)];
        if patch {
            files.push(plugin(true));
        }
        let mut sc = ScriptState::over_plugins(&files);
        let g = &mut sc.rt.as_mut().unwrap().game;
        let at = [0., 0., 3.];
        let eye = [0., 0., 115.];
        g.set_actor_place(FormId::PLAYER_REF, Some(cell), at, 0.)
            .unwrap();
        let pos = g.world.placed.get(id).unwrap().pos;
        assert_eq!(pos[2], if patch { 540. } else { 380. });
        let mut ph = scene();
        ph.space = nvf_play::phys::cells::Space::Interior(cell.0);
        ph.player.as_mut().unwrap().grounded = true;
        assert!(ph.world.add_static_box(21, [0., 0., -5.], [300., 300., 5.]));
        assert!(ph
            .world
            .add_static_box(id.0, [pos[0], pos[1], pos[2] - 140.], [15., 20., 120.]));
        ph.world.update_queries();
        let check = |g: &Game, ph: &mut PhysState| {
            target_reach_probe(g, id, at, 100.).reached(ph, id, at, eye)
        };
        assert_eq!(check(g, &mut ph), tes4 && !patch);
        if tes4 && !patch {
            assert_eq!(
                target_reach_probe(g, FormId(offset + 10), at, 100.),
                ReachProbe::NotApplicable
            );
            g.world.set_enabled(id, false).unwrap();
            assert!(!check(g, &mut ph));
            let restore = |game: &fnv_game::Game<'static>| {
                use fnv_game::snapshot_serde::{snapshot_from_slice, snapshot_to_vec};
                let snap =
                    snapshot_from_slice(&snapshot_to_vec(&game.snapshot()).unwrap()).unwrap();
                let w = fnv_sim::World::restore(game.world.forms, game.world.placed, &snap.sim)
                    .unwrap();
                fnv_game::Game::restore(game.data, w, game.cfg.clone(), &snap).unwrap()
            };
            let cold = restore(g);
            assert!(!check(&cold, &mut ph));
            g.world.set_enabled(id, true).unwrap();
            assert!(check(&restore(g), &mut ph));
            g.set_actor_place(FormId::PLAYER_REF, Some(FormId(offset + 77)), at, 0.)
                .unwrap();
            assert!(!check(g, &mut ph));
            g.set_actor_place(FormId::PLAYER_REF, Some(cell), at, 0.)
                .unwrap();
            assert!(check(g, &mut ph));
        }
        assert!(ph
            .world
            .add_static_box(22, [30., 0., 135.], [5., 100., 130.]));
        ph.world.update_queries();
        assert!(!check(g, &mut ph));
    }
}
pub(super) fn walk_to_pick(phys: &mut PhysState, path: fnv_nav::Path, hz: usize, id: FormId) -> bool {
    use nvf_play::player::*;
    let mut f = fnv_nav::Follower::new(path);
    f.arrive_radius = 28.;
    f.goal_radius = PlannedPortalQueue::default().walk_goal_radius(&f, f.destination(), 100.);
    let mut avoid = crate::steering::AvoidState::default();
    for _ in 0..hz * (12 + (f.path.length / 85.).ceil() as usize) {
        let feet = phys.player.as_ref().unwrap().feet;
        let eye = (Vec3::from(feet) + Vec3::Z * EYE_HEIGHT).to_array();
        if in_reach(phys, id, feet, eye, shoulder(hz, eye).as_ref()) {
            eprintln!("picked {id:?} at {feet:?} {hz}Hz");
            return true;
        }
        crate::navmesh::prepare_climb(&mut f);
        let fnv_nav::Steer::Walk { dir, target, .. } = f.steer(feet) else {
            break;
        };
        let mut hd = dir[0].atan2(dir[1]);
        let mut mi = MoveIntent {
            forward: 1.,
            ..default()
        };
        if !crate::navmesh::climb_leg(&f) {
            crate::pilot::steer_pilot_walk_with_context(
                crate::nav::OblivionNavMode::Hybrid,
                feet,
                dir,
                target,
                phys,
                &[],
                &[],
                &mut avoid,
                1. / hz as f32,
                &None,
                0.,
                &mut mi,
                &mut hd,
            );
        }
        if !crate::navmesh::climb_input(phys, &f, hd, &[], &mut mi) {
            crate::pilot::constrain_route_intent(phys, feet, hd, &mut mi, Some(target), &[]);
        }
        let speeds = MoveSpeeds {
            walk: 86.,
            run: 150.,
        };
        phys.world.move_character(
            phys.player.as_mut().unwrap(),
            fnv_phys::CharacterInput {
                velocity: velocity(&mi, hd, speeds),
                jump: mi.jump,
                ..default()
            },
        );
    }
    eprintln!(
        "lost {id:?} {hz}Hz at {:?}",
        phys.player.as_ref().unwrap().feet
    );
    false
}

#[test]
fn t147c_rotated_scaled_footprint_requires_support_and_first_hit() {
    use nvf_play::phys::cells::{PhysCell, Space as Active};
    for (base, scale, turn) in [(801, 1., false), (0x0b001020, 1.5, true)] {
        let mut phys = scene();
        phys.reset(Active::Exterior);
        phys.worldspace = base;
        phys.cells.insert(PhysCell::Exterior(0, 0), default());
        let id = FormId(base + 1);
        let xy = |x: f32, y: f32, z: f32| {
            if turn {
                [2000. - y, 2000. + x, z]
            } else {
                [1000. + x, 1000. + y, z]
            }
        };
        let ext = |x: f32, y: f32, z: f32| if turn { [y, x, z] } else { [x, y, z] };
        let from = Place {
            space: Space::World(base),
            pos: xy(-520., 0., 3.),
        };
        let goal = Place {
            pos: xy(0., 0., 420.),
            ..from
        };
        let eye = xy(-520., 0., 115.);
        let run = |phys: &mut PhysState| {
            phys.world.update_queries();
            activator_path(
                phys,
                &PathGrids::default(),
                &NavGraph::default(),
                &default(),
                from,
                goal,
                id,
                eye,
                None,
                &mut crate::navmesh::OblivionRuntimeNavCache::default(),
            )
        };
        assert!(run(&mut phys).is_none());
        assert!(phys.world.add_static_box(
            id.0,
            xy(0., 0., 245.),
            ext(160. * scale, 84. * scale, 230.)
        ));
        assert!(run(&mut phys).is_none(), "no ground");
        assert!(phys
            .world
            .add_static_box(base + 2, xy(0., 0., -5.), [700., 700., 5.]));
        let end = run(&mut phys).expect("reachable side").end().unwrap();
        assert!(distance(end, goal.pos) > 150.);
        let mut partition = PathGrids::default();
        partition.add_subspace(fnv_nav::pathgrid::SubSpaceVolume::axis_aligned(
            base + 6,
            from.space,
            goal.pos,
            [60.; 3],
        ));
        assert!(activator_path(
            &mut phys,
            &partition,
            &NavGraph::default(),
            &default(),
            from,
            goal,
            id,
            eye,
            None,
            &mut crate::navmesh::OblivionRuntimeNavCache::default(),
        )
        .is_none());
        let look = if turn { [0., 1., 0.] } else { [1., 0., 0.] };
        for (gap, ok) in [(149., true), (151., false)] {
            let eye = xy(-160. * scale - gap, 0., 112.);
            assert_eq!(activator_pick(&mut phys, id, eye, look, None), ok);
        }
        let eye = (Vec3::from(end) + Vec3::Z * 112.).to_array();
        let cross = nvf_play::control::Crosshair {
            camera: eye,
            pivot: eye,
            dir: [0., 1., 0.],
            shoulder: [25., 8.],
        };
        assert!(
            !nvf_play::activate::aim::samples(&mut phys, None, id.0, eye, Some(&cross)).is_empty()
        );
        assert!(phys
            .world
            .add_static_box(base + 3, xy(-365., 0., 200.), ext(6., 700., 210.)));
        assert!(
            run(&mut phys).is_none(),
            "sealed approach or wrong first hit"
        );
        assert!(!activator_pick(
            &mut phys,
            id,
            xy(-370., 0., 112.),
            look,
            None
        ));
        phys.world.remove_ref(base + 3);
        phys.world.remove_ref(base + 2);
        assert!(phys
            .world
            .add_static_box(base + 2, xy(-560., 0., -5.), ext(100., 700., 5.)));
        assert!(phys
            .world
            .add_static_box(base + 4, xy(0., 0., -5.), ext(300., 700., 5.)));
        assert!(run(&mut phys).is_none(), "gap to isolated ledge");
        phys.cells.clear();
        assert!(run(&mut phys).is_none());
    }
}

use nvf_play::control::Crosshair;
fn shoulder(hz: usize, eye: [f32; 3]) -> Option<Crosshair> {
    (hz == 30).then_some(Crosshair {
        pivot: eye,
        camera: eye,
        dir: [0., 1., 0.],
        shoulder: [25., 8.],
    })
}

fn in_reach(
    phys: &mut PhysState,
    id: FormId,
    feet: [f32; 3],
    eye: [f32; 3],
    view: Option<&Crosshair>,
) -> bool {
    if !ReachProbe::Activator.reached(phys, id, feet, eye) {
        return false;
    }
    has_surface(phys, id, eye, view)
}
