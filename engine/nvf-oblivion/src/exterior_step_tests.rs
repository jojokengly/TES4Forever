use super::*;
use crate::nav::OblivionNavMode;
use nvf_play::phys::{cells::PhysCell, PhysState};
#[derive(Clone, Copy, PartialEq)]
enum Replay {
    Travel,
    Isles,
    Wander,
    Rock,
}
#[test]
fn t69_installed() {
    installed(None);
}
#[test]
fn t111_rock() {
    installed(Some(Replay::Rock));
}
#[test]
fn t79_travel() {
    installed(Some(Replay::Travel));
}
#[test]
fn t79_isles() {
    installed(Some(Replay::Isles));
}
#[test]
fn t79_wander() {
    installed(Some(Replay::Wander));
}
fn installed(case: Option<Replay>) {
    let Ok(root) = std::env::var("NVF_OBLIVION_DATA") else {
        return;
    };
    nvf_assets::data::set_oblivion_game(true);
    let dir = std::path::Path::new(&root).join("Data");
    let schemas = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    let mut names = vec!["Oblivion.esm"];
    if case == Some(Replay::Isles) {
        names.push("DLCShiveringIsles.esp");
    }
    let data =
        nvf_assets::data::GameData::open_for_plugins(&dir, &names, &schemas.join("nif")).unwrap();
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
    let sim = nvf_play::sim::SimState::new_with_mod_roots(lo, schema, index, &[]);
    let grid = fnv_nav::pathgrid::PathGrids::load(lo, schema, index, &mut Default::default());
    let raw = fnv_world::pathgrid::PathGrid::from_load_order(lo);

    let script = nvf_play::script::ScriptState::over_plugins(plugins);
    let g = &script.rt.as_ref().unwrap().game;
    let cases = [
        (
            0x1bc27,
            0x1bb41,
            0x1c1d6,
            [1065.3, 1172.3, 1299.5],
            [1024., 1280., 1304.],
            0x1bcc6,
        ),
        (
            0x13b78,
            0x12097,
            0x19ebb,
            [-39611.4, -2814.6, 297.8],
            [-39571., -2801., 231.],
            0x19ea6,
        ),
        (
            0x1d5bc,
            0x1bd92,
            0x1fe0b,
            [26552., 59741.4, 3460.],
            [26330., 59331., 3813.],
            0x1c1e8,
        ),
        (
            0x1bc27,
            0x1bb3e,
            0x1c1d6,
            [-7370.7, 4387.5, 52.1],
            [-7606., 4335., 42.],
            0x1bcc6,
        ),
    ];
    let mut runs = vec![
        (
            0xbc69,
            0xabe7,
            0x36638,
            [-194184.2, -28481.4, 492.1],
            [-194286., -28614., 540.],
            sim.refs.get(FormId(0x36639)).unwrap().pos,
            OblivionNavMode::Hybrid,
        ),
        (
            0x5617,
            0x5e10,
            0x362b9,
            [118115.7, 91625.4, 7171.],
            [118031., 91685., 7170.],
            [117332., 92317., 7168.],
            OblivionNavMode::ClassicPgrd,
        ),
        (
            0x5616,
            0x5e10,
            0xc84dd,
            [118751.3, 93007.6, 7026.6],
            [118750., 92936., 7013.],
            [117286., 92286., 7198.],
            OblivionNavMode::ClassicPgrd,
        ),
        (
            0x15dab,
            0x5e2f,
            0x983d3,
            [118571.9, 89357.5, 7045.3],
            [118512., 89426., 7060.],
            [117568., 86096., 7024.],
            OblivionNavMode::ClassicPgrd,
        ),
        (
            0x3642,
            0x5e10,
            0x6e6a9,
            [115198.5, 91547.5, 7131.4],
            [115029., 91498., 7139.],
            [115029., 91498., 7139.],
            OblivionNavMode::ClassicPgrd,
        ),
        (
            0x28c8e,
            0xf30c,
            0x1db97,
            [-54318.9, 86163.8, 13458.],
            [-54528., 86272., 13496.],
            [-56317., 87407., 13456.],
            OblivionNavMode::ClassicPgrd,
        ),
    ];
    if let Some(k) = case {
        let (id, cell, pkg, from, wp, target) = cases[k as usize];
        assert!(sim.refs.get(FormId(id)).is_some());
        runs = vec![(
            id,
            cell,
            pkg,
            from,
            wp,
            sim.refs.get(FormId(target)).unwrap().pos,
            OblivionNavMode::Hybrid,
        )];
    }
    for (id, cell, pkg, from, wp, goal, mode) in runs {
        let world = sim.refs.world_of(FormId(cell)).unwrap().0;
        let space = fnv_nav::Space::World(world);
        let play = nvf_play::PlayData {
            lo,
            schema,
            index,
            world,
            interior: None,
            eye: from,
            heading_deg: 0.,
            pitch_deg: 0.,
            auto_walk: 0.,
            start_at_cell_spot: false,
            packages: false,
        };
        let mut phys = PhysState::default();
        phys.world = nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(
            Default::default(),
        ));
        phys.set_world(&play, world);
        let ctx = nvf_play::phys::LoadCtx {
            d: &play,
            sim: &sim,
            data: Some(&data),
        };
        let sq = |v: f32| (v / 4096.).floor() as i32;
        for x in sq(from[0].min(goal[0]) - 400.)..=sq(from[0].max(goal[0]) + 400.) {
            for y in sq(from[1].min(goal[1]) - 400.)..=sq(from[1].max(goal[1]) + 400.) {
                phys.load(&ctx, PhysCell::Exterior(x, y));
            }
        }
        for x in sq(from[0]) - 1..=sq(from[0]) + 1 {
            for y in sq(from[1]) - 1..=sq(from[1]) + 1 {
                phys.load(&ctx, PhysCell::Exterior(x, y));
            }
        }
        phys.world.update_queries();
        let actor = FormId(id);
        let mut state = OblivionAiSystemState {
            player_in_exterior: true,
            player_space: Some(space),
            player_cell_id: cell,
            ..Default::default()
        };
        let mut npc = OblivionNpcAiState {
            form_id: actor,
            cell_id: cell,
            space: Some(space),
            pos: from,
            move_speed: 140.,
            ..Default::default()
        };
        apply_authoritative_game_sync(
            &mut npc,
            Some(FormId(pkg)),
            map_package_type(g.package_def(&FormId(pkg)).unwrap().ty),
            None,
            Some(cell),
            Some(goal),
            None,
        );
        npc.target_in_current_world = true;
        if let Some(pg) = raw.get(&cell) {
            state.pathgrids.insert(cell, pg.clone());
        }
        // Seed the logged intermediate leg for packages whose live target is a different cell or a random wander point.
        let travel =
            matches!(id, 0xbc69 | 0x5617) || matches!(case, Some(Replay::Travel | Replay::Rock));
        if !travel && case != Some(Replay::Isles) {
            npc.path_waypoints = vec![wp, goal];
        }
        state.npcs.insert(actor, npc);
        let mut cache = crate::navmesh::OblivionRuntimeNavCache::default();

        let mut moved = false;
        let budget = if matches!(case, Some(Replay::Travel | Replay::Rock)) {
            24000
        } else {
            1100
        };
        for i in 0..budget {
            // Stream collision around the actor as the complete route crosses tile boundaries.
            if matches!(case, Some(Replay::Travel | Replay::Rock)) {
                let at = state.npcs[&actor].pos;
                for x in sq(at[0] - 300.)..=sq(at[0] + 300.) {
                    for y in sq(at[1] - 300.)..=sq(at[1] + 300.) {
                        let tile = PhysCell::Exterior(x, y);
                        if !phys.cells.contains_key(&tile) {
                            phys.load(&ctx, tile);
                            phys.world.update_queries();
                        }
                    }
                }
            }
            let prev = state.npcs[&actor].pos;
            step_scripted_ai_with_world_nav(
                &mut state,
                1. / 60.,
                |_| (false, false),
                mode,
                space,
                Some(&grid),
                Some(&mut phys),
                Some(&mut cache),
                |_| &[],
                |_| &[],
                |_| &[],
            );
            let n = &state.npcs[&actor];
            assert!(
                (n.pos[0] - prev[0]).hypot(n.pos[1] - prev[1]) < 3.,
                "unexpected displacement {id:x}"
            );
            if i == 0 {
                match case {
                    Some(Replay::Rock) => assert_eq!(n.path_waypoints.len(), 20),
                    Some(Replay::Travel) => assert_eq!(n.path_waypoints.len(), 58),
                    Some(Replay::Isles) => assert_eq!(n.path_waypoints.len(), 17),
                    _ => {}
                }
                assert!(Vec3::from(wp).distance(n.path_waypoints[0].into()) < 1.);
            }
            if (n.pos[0] - from[0]).hypot(n.pos[1] - from[1]) >= 65. {
                moved = true;
            }
            if i == 210 {
                assert!(moved, "no sustained progress {id:x} {:?}", n.pos);
            }
            if !travel && moved {
                break;
            }
            if travel && !state.pending_completed_packages.is_empty() {
                break;
            }
        }
        assert!(moved, "{id:x}");
        if travel {
            let n = &state.npcs[&actor];
            if case.is_some() {
                let delta = Vec3::from(n.pos) - Vec3::from(goal);
                assert!(
                    delta.truncate().length() <= WAYPOINT_ARRIVAL_RADIUS && delta.z.abs() <= 96.
                );
            } else {
                assert!(Vec3::from(n.pos).distance(goal.into()) < 48., "{:?}", n.pos);
            }
            assert!(state
                .pending_completed_packages
                .contains(&(actor, FormId(pkg))));
        }
    }
}

fn step(npc: &mut OblivionNpcAiState, phys: &mut PhysState) {
    let prev = npc.pos;
    step_along_waypoints(
        &mut npc.pos,
        &npc.path_waypoints,
        &mut npc.waypoint_idx,
        120.,
        0.05,
        WAYPOINT_ARRIVAL_RADIUS,
    );
    apply_npc_live_steering_with_doors(
        OblivionNavMode::ClassicPgrd,
        npc,
        prev,
        0.05,
        phys,
        &[],
        &[],
        &[],
        0.,
        None,
        fnv_nav::Space::World(55),
        &[],
    );
    assert!((npc.pos[0] - prev[0]).hypot(npc.pos[1] - prev[1]) <= 6.01);
}

#[test]
fn t69_sidewalk_and_heading() {
    for (b, name) in [(6100u32, "Walker"), (9200, "Caminante")] {
        let actor = FormId(b + 1);
        let cell = (b + 2).to_le_bytes();
        let plugin = tes4_plugin(
            "District.esm",
            &[
                (b"NPC_", tes4_rec(b"NPC_", b, &sub(b"FULL", &cstr(name)))),
                (
                    b"CELL",
                    [
                        tes4_rec(b"CELL", b + 2, &sub(b"DATA", &[1])),
                        tes4_grup(
                            cell,
                            6,
                            &tes4_grup(
                                cell,
                                8,
                                &refr_rec(b"ACHR", actor.0, name, b, [1023.5, 1024., 0.]),
                            ),
                        ),
                    ]
                    .concat(),
                ),
            ],
        );
        let mut script = nvf_play::script::ScriptState::over_plugins(&[plugin]);
        let g = &mut script.rt.as_mut().unwrap().game;
        g.world.get(actor).unwrap().rot[2] = 2.7;
        for (rise, ceiling, allowed) in
            [(39., false, true), (42., false, false), (39., true, false)]
        {
            let mut phys = make_phys();
            let heights: Vec<_> = (0..33 * 33)
                .map(|i| ((i % 33) as f32 * 128. - 1024.) * 0.04)
                .collect();
            phys.world.add_terrain((0, 0), &heights);
            assert!(phys.world.add_static_box(
                b + 3,
                [1174., 1024., rise - 22.],
                [150., 180., 22.]
            ));
            if ceiling {
                assert!(phys
                    .world
                    .add_static_box(b + 4, [1024., 1024., 151.], [150., 150., 5.]));
            }
            phys.world.update_queries();
            let mut npc = OblivionNpcAiState {
                form_id: actor,
                current_package: Some(OblivionPackageType::Travel),
                pos: [1023.5, 1024., 0.],
                path_waypoints: vec![[1240., 1024., rise]],
                ..Default::default()
            };
            sync_loaded_actor_profile(g, &mut npc, FormId(b), false);
            assert!(npc.has_heading);
            assert!((step_heading(npc.heading, npc.has_heading, 0., 0.016) - 2.7).abs() < 0.15);
            for _ in 0..12 {
                step(&mut npc, &mut phys);
            }
            assert_eq!(
                npc.pos[0] > 1080.,
                allowed,
                "{rise} ceiling {ceiling}: {:?}",
                npc.pos
            );
        }
    }
}

#[test]
fn t69_walkers_detour_without_crossing_seals_or_drops() {
    for kind in [OblivionPackageType::Wander, OblivionPackageType::Eat] {
        for (wall, drop) in [(false, false), (true, false), (false, true)] {
            let mut phys = make_phys();
            assert!(phys.world.add_static_box(
                5,
                [-200., 0., -10.],
                [if drop { 224. } else { 650. }, 450., 10.]
            ));
            if !drop {
                assert!(phys.world.add_static_box(
                    6,
                    [88., 0., 90.],
                    [12., if wall { 450. } else { 28. }, 90.]
                ));
            }
            phys.world.update_queries();
            let mut npc = OblivionNpcAiState {
                form_id: FormId(702),
                current_package: Some(kind),
                path_waypoints: vec![[300., 0., 0.]],
                ..Default::default()
            };
            for _ in 0..160 {
                if npc.path_waypoints.is_empty() || npc.waypoint_idx >= npc.path_waypoints.len() {
                    break;
                }
                step(&mut npc, &mut phys);
            }
            if wall || drop {
                assert!(npc.pos[0] < 60.);
            } else {
                assert!(npc.pos[0] > 240., "{:?}", npc.pos);
            }
        }
    }
}
