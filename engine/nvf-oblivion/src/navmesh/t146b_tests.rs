use super::*;
use nvf_play::phys::{cells::PhysCell, LoadCtx};

#[test]
fn t146b_installed_passage() {
    let Some(root) = std::env::var_os("NVF_OBLIVION_DATA") else {
        return;
    };
    use std::path::Path as FsPath;
    let dir = crate::test_fixtures::data_dir(&root);
    let schemas = FsPath::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    nvf_assets::data::set_oblivion_game(true);
    let names = ["Oblivion.esm"];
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

    use fnv_sim::FormId;
    let params = PathParams {
        max_expanded: 5000,
        ..default()
    };
    let space = Space::Interior(139906);
    let at = |pos| Place { space, pos };
    let from = at([3681.154, 9343.466, -1439.3273]);
    let goal = at(sim.refs.get(FormId(0x2282e)).unwrap().pos);
    let play = nvf_play::PlayData {
        lo,
        schema,
        index,
        world: 60,
        interior: Some(139906),
        eye: from.pos,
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
    let mut phys = PhysState::default();
    phys.world = nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(default()));
    phys.reset(nvf_play::phys::cells::Space::Interior(139906));
    phys.load(&ctx, PhysCell::Interior(139906));
    phys.player = Some(phys.world.add_character(0, default(), from.pos));
    let gate = 0x3f1b3;
    assert!(sim.world.lock_of(FormId(gate)).unwrap().locked);
    let mut params = params;
    params.refused_doors.push(gate);
    let a = at([3100., 10368.4, -1390.]);
    let b = at([3336.9, 10368.8, -1440.]);
    use fnv_game::snapshot_serde::{snapshot_from_slice, snapshot_to_vec};
    let mut game = nvf_play::script::ScriptState::over_plugins(plugins)
        .rt
        .unwrap()
        .game;
    let wall = FormId(0x531c1);
    let group = game.anim_group_code("Forward").unwrap();
    game.anims.show_asked(wall, group, "Forward".into());
    let snap = snapshot_from_slice(&snapshot_to_vec(&game.snapshot()).unwrap()).unwrap();
    let w = fnv_sim::World::restore(game.world.forms, game.world.placed, &snap.sim).unwrap();
    let restored = fnv_game::Game::restore(game.data, w, game.cfg, &snap).unwrap();
    // Synchronous cell loading alone leaves ONAM doors in bind pose.
    for (&id, door) in &mut phys.doors {
        let open = nvf_play::doors::initial_open(Some(&sim), id, door.open_by_default);
        let Some(timing) = door.timing() else {
            continue;
        };
        let time = if open {
            timing.open_end
        } else {
            timing.close_end
        };
        if open {
            let anim = &door.bodies.anim;
            let seq = anim.door().unwrap().0;
            for (obj, block, body) in &door.bodies.objects {
                if let Some(node) = anim.node_to_root(Some(seq), time, *block) {
                    phys.world
                        .pose_ref_object(&door.pose, *obj, &node.iso, body);
                }
            }
        }
        door.shown = Some((open, time));
    }
    phys.world.update_queries();
    assert!(
        super::super::t138b_tests::route(&grid, &nav, &mut phys, from, goal, &params).is_err(),
        "the closed passage must not be routed through"
    );
    phys.pose_scripted_groups(None, Some(&restored));
    phys.world.update_queries();
    let span = trial(&mut phys, grid.subspaces_in(space), a, b, 0., None);
    assert!(grid.interior_gaps(from, goal, 5000, &[]).is_none());
    assert_eq!(phys.doors[&gate].shown.map(|pose| pose.0), Some(false));
    assert!(span.is_some());
    let res = super::super::t138b_tests::route(&grid, &nav, &mut phys, from, goal, &params);
    let points = &res.as_ref().unwrap().legs[0].points;
    assert!(points.iter().any(|&p| dist(p, a.pos) < 2.));
    assert!(points.iter().any(|&p| dist(p, b.pos) < 2.));
    assert!(!crate::pilot::crosses_refusal(
        &mut phys,
        points,
        &params.refused_doors
    ));
    let mut f = fnv_nav::Follower::new(res.unwrap());
    f.arrive_radius = 28.;
    let mut anchor = from.pos;
    let mut last = 0;
    for tick in 0..2400 {
        let feet = phys.player.as_ref().unwrap().feet;
        if first_hit_door(&mut phys, feet, goal.pos, FormId(0x2282e)) {
            assert!(sim.world.lock_of(FormId(gate)).unwrap().locked);
            return;
        }
        let fnv_nav::Steer::Walk { dir, target, .. } = f.steer(feet) else {
            panic!("lost route at {feet:?}")
        };
        if dist(feet, anchor) > 24. {
            anchor = feet;
            last = tick;
        }
        assert!(
            tick - last < 120,
            "stalled at {feet:?} targeting {target:?}"
        );
        phys.world.move_character(
            phys.player.as_mut().unwrap(),
            fnv_phys::CharacterInput {
                velocity: [dir[0] * 150., dir[1] * 150.],
                ..default()
            },
        );
    }
    panic!("door is not in reach");
}
