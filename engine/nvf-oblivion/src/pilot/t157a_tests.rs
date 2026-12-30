use super::*;
use fnv_nav::{pathgrid::PathGrids, NavGraph};
#[test]
fn t157a_installed() {
    let Ok(root) = std::env::var("NVF_OBLIVION_DATA") else {
        return;
    };
    let data = crate::test_fixtures::data_dir(&root);
    let schemas = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    nvf_assets::data::set_oblivion_game(true);
    let names = ["Oblivion.esm", "DLCShiveringIsles.esp"];
    let plugins = Box::leak(Box::new(
        names.map(|n| fnv_esm::Plugin::open(&data.join(n)).unwrap()),
    ));
    let lo = Box::leak(Box::new(fnv_esm::LoadOrder::new(plugins).unwrap()));
    let schema = Box::leak(Box::new(
        fnv_esm::Schema::load_dir(schemas.join("oblivion")).unwrap(),
    ));
    let index = Box::leak(Box::new(fnv_world::WorldIndex::build(lo, schema)));
    let assets =
        nvf_assets::data::GameData::open_for_plugins(&data, &names, &schemas.join("nif")).unwrap();
    let mut nav = NavGraph::default();
    let grid = PathGrids::load(lo, schema, index, &mut nav);
    let sim = nvf_play::sim::SimState::new_with_mod_roots(lo, schema, index, &[]);

    use crate::nav::OblivionNavMode::Hybrid;
    let sc = nvf_play::script::ScriptState::over_plugins(plugins);
    let initial = &sc.rt.as_ref().unwrap().game;
    let mut count = 0;
    for (raw, mut pos) in [
        (0x253fb, [0.; 3]),
        (0x12f78, [46108.113, 12435.123, 1307.5624]),
        (0x2ff9c, [61943.926, -34055.12, 620.70886]),
        (0x308d5, [-188637.72, -30415.252, 298.21487]),
    ] {
        let id = FormId(raw);
        let door = sim.refs.get(id).unwrap();
        let world = sim.refs.world_of(door.cell.unwrap()).unwrap().0;
        let peer = door.teleport.unwrap().door;
        let landing = sim.refs.get(peer).unwrap().teleport.unwrap().pos;
        let space = Space::World(world);
        let goal = Place {
            space,
            pos: door.pos,
        };
        let balcony = raw == 0x253fb;
        if balcony {
            pos = landing;
        }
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

        if balcony {
            let street = phys
                .ground_below([pos[0], pos[1], pos[2] - 80.], 0., 2000.)
                .unwrap();
            pos = street.point;
            pos[2] += 1.;
            phys.world
                .place_character(phys.player.as_mut().unwrap(), pos);
        }
        phys.player.as_mut().unwrap().grounded = true;
        let here = Place { space, pos };
        let eye = (Vec3::from(pos) + Vec3::Z * 112.).to_array();
        let selected =
            crate::navmesh::load_door_approach(&sim.world, &mut phys, &grid, here, goal, id);
        let mut queue = PlannedPortalQueue::default();
        queue.terrain_prefix(here);
        let visible = surface_stance(&mut phys, &grid, here, goal, id, eye, None, true);
        let at_face = has_surface(&mut phys, id, eye, None);
        eprintln!("{id:?} feet={pos:?} landing={landing:?} pivot={goal:?} selected={selected:?} bounds={:?} visible={visible} face={at_face} queue={queue:?}",phys.world.ref_collision_box(raw));
        let floor = supported(&mut phys, pos, 12., 12.);
        let ray = phys.ground_below(pos, 12., 48.);
        let cp = phys.player.as_ref().unwrap().params;
        eprintln!(
            "floor={floor:?} ground={ray:?} clearance={} present={} peer={} LOS={} ",
            ray.is_some_and(|r| crate::steering::portal_landing_clear(
                &mut phys,
                r.point,
                cp.radius,
                cp.height,
                cp.stair_step_height,
                &[]
            )),
            sim.present(raw),
            sim.present(peer.0),
            crate::steering::diagnose_los_walkable_failure(&mut phys, pos, door.pos, &[])
        );
        let hint = door_hint(Hybrid, &sim.world, space, id).unwrap().unwrap();
        assert_eq!(hint, landing);
        if balcony {
            assert!(!visible);
            assert!(physical_path(
                &mut phys,
                &grid,
                &nav,
                &default(),
                here,
                goal,
                id,
                eye,
                None,
                &mut default(),
                true,
                Some(hint)
            )
            .is_none());
            continue;
        }
        let params = fnv_nav::PathParams {
            opens_doors: true,
            max_expanded: 5000,
            ..default()
        };
        let raw_route = route_with_portal_queue(
            &mut default(),
            Hybrid,
            index,
            &grid,
            here,
            goal,
            &params,
            &nav,
            &mut phys,
            Some(&mut default()),
            &[],
            &mut None,
        );
        assert!(matches!(raw_route, Err(RouteFailure::Blocked { .. })));
        let pc = FormId::PLAYER_REF;
        let cell = sim.refs.world_cell_at(FormId(world), pos).unwrap();
        let cold = |g: &fnv_game::Game<'static>| {
            use fnv_game::snapshot_serde::{snapshot_from_slice, snapshot_to_vec};
            let snap = snapshot_from_slice(&snapshot_to_vec(&g.snapshot()).unwrap()).unwrap();
            let w = fnv_sim::World::restore(g.world.forms, g.world.placed, &snap.sim).unwrap();
            fnv_game::Game::restore(g.data, w, g.cfg, &snap).unwrap()
        };
        let mut g = cold(initial);
        g.set_actor_place(pc, Some(cell), pos, 0.).unwrap();
        let mut g = cold(&g);
        assert_eq!(door_hint(Hybrid, &g.world, space, id).unwrap(), Some(hint));
        let ack = acknowledge(here, goal, &queue);
        assert!(ack && !surface_handoff(&queue, false, visible));
        let loaded = Place {
            space,
            pos: g.world.peek(pc).unwrap().pos,
        };
        assert_eq!(loaded, here);
        let visible = surface_stance(&mut phys, &grid, loaded, goal, id, eye, None, true);
        assert!(surface_handoff(&queue, ack, visible));
        assert!(surface_handoff(&default(), false, visible));
        queue.waiting_link = Some(1);
        assert!(!surface_handoff(&queue, true, visible));
        queue.waiting_link = None;
        queue.pending_dive = Some(goal);
        assert!(!surface_handoff(&queue, true, visible));
        queue.pending_dive = None;
        queue.remaining.push_back(PlannedPortalStep {
            from_space: space,
            to_space: Space::Interior(1),
            door: fnv_nav::graph::DoorEdge {
                door: raw,
                to_door: peer.0,
                arrival: landing,
                arrival_heading: 0.,
                to: 0,
                door_at: Some(goal.pos),
            },
        });
        assert!(!surface_handoff(&queue, true, visible));
        for mode in [
            crate::nav::OblivionNavMode::ClassicPgrd,
            crate::nav::OblivionNavMode::RuntimeNavMesh,
        ] {
            assert_eq!(door_hint(mode, &g.world, space, id), Ok(None));
        }
        let mut denied = cold(&g);
        denied.world.lock(id, Some(100)).unwrap();
        let refusal = denied
            .activate(pc, id, fnv_game::game::ActMode::Hand)
            .unwrap();
        assert_eq!(refusal["result"], "locked");
        assert_eq!(denied.cell_of(pc), Some(cell));
        denied.world.set_enabled(id, false).unwrap();
        assert!(door_hint(Hybrid, &denied.world, space, id).is_err());
        denied.world.set_enabled(id, true).unwrap();
        denied.world.set_enabled(peer, false).unwrap();
        assert!(door_hint(Hybrid, &denied.world, space, id).is_err());
        assert_eq!(
            door_hint(Hybrid, &denied.world, space, FormId(u32::MAX)),
            Ok(None)
        );
        assert_eq!(g.cell_of(pc), Some(cell));
        count += 1;
        let answer = g.activate(pc, id, fnv_game::game::ActMode::Hand).unwrap();
        eprintln!("{id:?} activation={answer:?}");
        if raw != 0x308d5 {
            assert_eq!(answer["result"], "teleported");
            assert_eq!(answer["to_door"], format!("0x{:08X}", peer.0));
            let g = cold(&g);
            assert_eq!(g.cell_of(pc), g.cell_of(peer));
        } else {
            assert_eq!(g.cell_of(pc), Some(cell));
            assert_eq!(answer["result"], "locked");
            assert_eq!(answer["level"], 90);
        }
    }
    assert_eq!(count, 3, "supported door handoffs");
}

fn acknowledge(here: Place, goal: Place, queue: &PlannedPortalQueue) -> bool {
    let mut start = here;
    start.pos[0] += 48.;
    let path = fnv_nav::Path {
        length: 48.,
        expanded: 0,
        start_snap: 0.,
        goal_snap: 0.,
        legs: vec![fnv_nav::Leg {
            space: here.space,
            points: vec![start.pos, here.pos],
            door: None,
            corridor: vec![],
            door_stops: vec![],
            hops: vec![],
        }],
    };
    let mut run = Traversal::default();
    run.install(
        start,
        goal,
        RouteProgress::Frontier {
            path,
            objective: here,
            destination: goal,
        },
        true,
    );
    run.acknowledge(here, goal, queue, None)
}

#[test]
fn t157a_rotated_faces_and_balcony() {
    use crate::nav::OblivionNavMode::Hybrid;
    use nvf_play::phys::cells::{PhysCell, Space as Loaded};
    let fallout = fixture(false, 8200, "Entrance", false);
    assert_eq!(
        door_hint(
            Hybrid,
            &fallout.rt.as_ref().unwrap().game.world,
            Space::World(8201),
            FormId(8204)
        ),
        Ok(None)
    );
    for (world, rotate, label) in [(791u32, false, "Atelier"), (8601, true, "Werkstatt")] {
        let mut ph = scene();
        ph.reset(Loaded::Exterior);
        ph.worldspace = world;
        let cell = PhysCell::Exterior(0, 0);
        ph.cells.insert(cell, default());
        let space = Space::World(world);
        let id = FormId(world + 2);
        let at = |x: f32, z: f32| {
            if rotate {
                [910., 2180. + x, z]
            } else {
                [1800. + x, 1300., z]
            }
        };
        let size = |x, y, z| if rotate { [y, x, z] } else { [x, y, z] };
        let goal = Place {
            space,
            pos: at(0., 330.),
        };
        let records = |override_leaf: bool, peer: bool| {
            let master = leaf(world, label, goal.pos, at(-300., 0.), peer, false);
            let mut files = vec![master];
            if override_leaf {
                files.push(leaf(world, label, goal.pos, at(-300., 0.), peer, true));
            }
            ScriptState::over_plugins(&files)
        };
        let mut data = records(false, true);
        let game = &mut data.rt.as_mut().unwrap().game;
        let hint = door_hint(Hybrid, &game.world, space, id).unwrap().unwrap();
        assert_eq!(hint, at(-300., 0.));
        let missing = records(false, false);
        assert!(door_hint(Hybrid, &missing.rt.as_ref().unwrap().game.world, space, id).is_err());
        let grid = PathGrids::default();
        let mut body = ph.world.add_character(0, default(), at(-104., 1.));
        body.grounded = true;
        ph.player = Some(body);
        let stand = |p: &mut PhysState, x, z| {
            let here = Place {
                space,
                pos: at(x, z),
            };
            p.world
                .place_character(p.player.as_mut().unwrap(), here.pos);
            p.player.as_mut().unwrap().grounded = true;
            p.world.update_queries();
            surface_stance(p, &grid, here, goal, id, at(x, z + 112.), None, true)
        };
        ph.world
            .add_static_box(world + 1, at(0., -8.), [700., 700., 8.]);
        assert!(!stand(&mut ph, -104., 1.));
        ph.world
            .add_static_box(id.0, at(0., 113.), size(4., 90., 113.));
        assert!(stand(&mut ph, -153., 1.));
        assert!(!stand(&mut ph, -155., 1.));
        ph.cells.clear();
        assert!(!stand(&mut ph, -104., 1.));
        ph.cells.insert(cell, default());
        let from = Place {
            space,
            pos: at(-400., 1.),
        };
        let plan = |p: &mut PhysState| {
            p.world
                .place_character(p.player.as_mut().unwrap(), from.pos);
            p.player.as_mut().unwrap().grounded = true;
            p.world.update_queries();
            physical_path(
                p,
                &grid,
                &NavGraph::default(),
                &default(),
                from,
                goal,
                id,
                at(-400., 113.),
                None,
                &mut default(),
                true,
                Some(hint),
            )
        };
        let route = plan(&mut ph).expect("connected approach");
        let end = route.end().unwrap();
        assert!(end[2] < 5.);
        let follower = fnv_nav::Follower::new(route);
        assert_eq!(
            PlannedPortalQueue::default().walk_goal_radius(
                &follower,
                Some(Place { space, pos: end }),
                128.
            ),
            4.
        );
        ph.world
            .add_static_box(world + 3, at(-40., 110.), size(6., 800., 160.));
        assert!(!stand(&mut ph, -104., 1.));
        assert!(plan(&mut ph).is_none());
        ph.world.remove_ref(world + 3);
        let changed = records(true, true);
        let patched = &changed.rt.as_ref().unwrap().game;
        let scale = patched.world.placed.get(id).unwrap().scale.unwrap();
        assert_eq!(scale, 2.);
        assert!(patched.world.lock_of(id).unwrap().locked);
        assert_eq!(
            door_hint(Hybrid, &patched.world, space, id).unwrap(),
            Some(hint)
        );
        game.set_actor_place(FormId::PLAYER_REF, Some(FormId(world + 6)), end, 0.)
            .unwrap();
        let result = game
            .activate(FormId::PLAYER_REF, id, fnv_game::game::ActMode::Hand)
            .unwrap();
        assert_eq!(result["result"], "teleported");
        assert_eq!(game.cell_of(FormId::PLAYER_REF), Some(FormId(world + 7)));

        ph.world.remove_ref(id.0);
        ph.world
            .add_static_box(id.0, at(0., 413.), size(6. * scale, 80. * scale, 113.));
        ph.world
            .add_static_box(world + 4, at(0., 290.), size(120., 200., 10.));
        assert!(!stand(&mut ph, -150., 1.));
        assert!(plan(&mut ph).is_none());
        assert!(stand(&mut ph, -90., 301.));
    }
}

pub(super) fn leaf(
    world: u32,
    label: &str,
    goal: [f32; 3],
    landing: [f32; 3],
    peer: bool,
    patch: bool,
) -> fnv_esm::Plugin {
    linked_leaf(world, label, goal, landing, peer, patch, true)
}

pub(super) fn linked_leaf(
    world: u32,
    label: &str,
    goal: [f32; 3],
    landing: [f32; 3],
    peer: bool,
    patch: bool,
    reciprocal: bool,
) -> fnv_esm::Plugin {
    let base = world + 5;
    let door = world + 2;
    let room = world + 7;
    let cell = world + 6;
    let other = world + 8;
    let mut bytes = if patch {
        header(true, &["Test.esm"])
    } else {
        header(true, &[])
    };
    if !patch {
        let name = format!("{label}\0");
        bytes.extend(grup_top(
            b"DOOR",
            &rec(
                b"DOOR",
                base,
                &[sub(b"EDID", name.as_bytes()), sub(b"FULL", name.as_bytes())].concat(),
                true,
            ),
            true,
        ));
    }
    let pose = |p: [f32; 3]| {
        [p[0], p[1], p[2], 0., 0., 0.]
            .into_iter()
            .flat_map(f32::to_le_bytes)
            .collect::<Vec<_>>()
    };
    let placed = |c: u32, id: u32, origin, partner: u32, at| {
        let mut body = [
            sub(b"NAME", &base.to_le_bytes()),
            if id == door || reciprocal {
                sub(b"XTEL", &[partner.to_le_bytes().to_vec(), pose(at)].concat())
            } else {
                Vec::new()
            },
        ]
        .concat();
        if patch {
            body.extend(sub(b"XSCL", &2f32.to_le_bytes()));
            body.extend(sub(b"XLOC", &[90, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]));
        }
        body.extend(sub(b"DATA", &pose(origin)));
        group(
            c,
            6,
            &group(c, 8, &rec(b"REFR", id, &body, true), true),
            true,
        )
    };
    let exterior = [
        rec(
            b"CELL",
            cell,
            &[sub(b"DATA", &[0]), sub(b"XCLC", &[0; 8])].concat(),
            true,
        ),
        placed(cell, door, goal, other, [0.; 3]),
    ]
    .concat();
    bytes.extend(grup_top(
        b"WRLD",
        &[
            rec(b"WRLD", world, &sub(b"EDID", b"Place\0"), true),
            group(world, 1, &exterior, true),
        ]
        .concat(),
        true,
    ));
    if peer && !patch {
        bytes.extend(grup_top(
            b"CELL",
            &[
                rec(b"CELL", room, &sub(b"DATA", &[1]), true),
                placed(room, other, [0.; 3], door, landing),
            ]
            .concat(),
            true,
        ));
    }
    fnv_esm::Plugin::parse(&bytes, if patch { "Alter.esp" } else { "Test.esm" }.into()).unwrap()
}
