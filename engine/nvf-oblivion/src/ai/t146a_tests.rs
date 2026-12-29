use super::*;
use fnv_game::game::Game;
use fnv_nav::{pathgrid::PathGrids, NavGraph, Space};
use nvf_play::phys::{cells::PhysCell, PhysState};

#[test]
fn t146a_installed() {
    installed(&["Oblivion.esm"]);
}
#[test]
fn t146a_installed_wave() {
    installed(&[
        "Oblivion.esm",
        "DLCShiveringIsles.esp",
        "Knights.esp",
        "DLCHorseArmor.esp",
        "DLCOrrery.esp",
        "DLCFrostcrag.esp",
        "DLCThievesDen.esp",
        "DLCVileLair.esp",
        "DLCMehrunesRazor.esp",
        "DLCSpellTomes.esp",
        "DLCBattlehornCastle.esp",
    ]);
}
fn installed(names: &[&str]) {
    let Ok(root) = std::env::var("NVF_OBLIVION_DATA") else {
        return;
    };
    let data = crate::test_fixtures::data_dir(&root);
    let schemas = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    nvf_assets::data::set_oblivion_game(true);
    let plugins = Box::leak(
        names
            .iter()
            .map(|n| fnv_esm::Plugin::open(&data.join(n)).unwrap())
            .collect::<Vec<_>>()
            .into_boxed_slice(),
    );
    let lo = Box::leak(Box::new(fnv_esm::LoadOrder::new(plugins).unwrap()));
    let schema = Box::leak(Box::new(
        fnv_esm::Schema::load_dir(schemas.join("oblivion")).unwrap(),
    ));
    let index = Box::leak(Box::new(fnv_world::WorldIndex::build(lo, schema)));
    let assets =
        nvf_assets::data::GameData::open_for_plugins(&data, names, &schemas.join("nif")).unwrap();
    let grid = PathGrids::load(lo, schema, index, &mut NavGraph::default());
    let sim = nvf_play::sim::SimState::new_with_mod_roots(lo, schema, index, &[]);
    let mut sc = nvf_play::script::ScriptState::over_plugins(plugins);
    let original = &mut sc.rt.as_mut().unwrap().game;
    let actor = FormId(0x35334);
    let pkg = FormId(0xa0f0);
    let cell = FormId(0x1c62c);
    let item = FormId(0x35e95);
    let box_id = FormId(0xa0ef);
    let landing = sim.refs.get(FormId(0x1c656)).unwrap().teleport.unwrap().pos;
    let space = Space::Interior(cell.0);
    let play = nvf_play::PlayData {
        lo,
        schema,
        index,
        world: 60,
        interior: Some(cell.0),
        eye: landing,
        heading_deg: 0.,
        pitch_deg: 0.,
        auto_walk: 0.,
        start_at_cell_spot: false,
        packages: false,
    };
    let ctx = nvf_play::phys::LoadCtx {
        d: &play,
        sim: &sim,
        data: Some(&assets),
    };
    let mut phys = PhysState::default();
    phys.world =
        nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(Default::default()));
    phys.reset(nvf_play::phys::cells::Space::Interior(cell.0));
    phys.load(&ctx, PhysCell::Interior(cell.0));
    phys.world.update_queries();
    let params = nvf_play::phys::npc_params(phys.actor_heights.get(&actor.0).copied());
    let radius = phys
        .actor_block_radii
        .get(&actor.0)
        .copied()
        .unwrap_or(params.radius);
    eprintln!(
        "loaded body {radius}x{} doors {:?}",
        params.height,
        phys.doors.keys()
    );
    original.start_quest(FormId(0x35de0));
    let set_time = |g: &mut Game<'static>, h: f32, d: f32| {
        for (key, val) in [("gamehour", h), ("gamedayspassed", d)] {
            let id = g.world.forms.by_edid(key).unwrap();
            g.world.set_global(id, val).unwrap();
        }
    };
    set_time(original, 23.74, 1.);
    // Run the installed setup result before taking the initial fixture snapshot.
    assert!(original.set_stage(FormId(0x35de0), 10));
    eprintln!(
        "setup actor={} box={}",
        original.world.item_count(actor, item).unwrap(),
        original.world.item_count(box_id, item).unwrap()
    );
    assert!(original.set_stage(FormId(0x35de0), 15));
    let restore = |g: &Game<'static>| {
        use fnv_game::snapshot_serde::{snapshot_from_slice, snapshot_to_vec};
        let snap = snapshot_from_slice(&snapshot_to_vec(&g.snapshot()).unwrap()).unwrap();
        let w = fnv_sim::World::restore(g.world.forms, g.world.placed, &snap.sim).unwrap();
        Game::restore(g.data, w, g.cfg.clone(), &snap).unwrap()
    };
    let mut fails = vec![];
    let mut state = OblivionAiSystemState::default();
    state
        .pathgrids
        .replace_all(fnv_world::pathgrid::PathGrid::from_load_order(lo));
    let mut cases = 0;
    for start in [[41., 3551.4, -62.7], [44.6, 3551.7, -62.7], landing] {
        // Static logged neighbours isolate crowd steering. The live variant
        // also steps the adjacent Sleep and Accompany packages.
        for crowd in 0..=2 {
            for hz in [60, 30] {
                // Restore collision poses too. Each landing must use its own live doors.
                if start == landing {
                    phys.reset(nvf_play::phys::cells::Space::Interior(cell.0));
                    phys.load(&ctx, PhysCell::Interior(cell.0));
                    phys.world.update_queries();
                }
                let mut g = restore(original);
                g.cfg.package_interval = Some(1.);
                g.set_loaded([cell].into_iter().collect());
                g.set_actor_place(actor, Some(cell), start, 0.).unwrap();
                assert_eq!(g.world.item_count(actor, item).unwrap(), 1);
                assert_eq!(g.world.item_count(box_id, item).unwrap(), 0);
                assert_eq!(g.evaluate_package(actor), Some(pkg));
                let def = g.package_def(&pkg).unwrap();
                let target = g.package_interaction_target_in(&g.world, actor, def);
                assert_eq!(target, Some(box_id));
                let fnv_game::package::LocationKind::NearReference(Some(marker)) =
                    def.location.as_ref().unwrap().kind
                else {
                    panic!()
                };
                let at = sim.refs.get(marker).unwrap().pos;
                let dest = sim.refs.get(box_id).unwrap().pos;
                let mut npc = OblivionNpcAiState {
                    form_id: actor,
                    cell_id: cell.0,
                    space: Some(space),
                    pos: start,
                    move_speed: 140.,
                    ..Default::default()
                };
                apply_authoritative_game_sync(
                    &mut npc,
                    Some(pkg),
                    map_package_type(def.ty),
                    target,
                    Some(cell.0),
                    Some(dest),
                    None,
                );
                npc.package_approach_pos = Some(at);
                state.npcs.clear();
                state.player_space = Some(space);
                state.player_cell_id = cell.0;
                state.npcs.insert(actor, npc);
                if crowd != 0 {
                    for (id, pos) in [
                        (0x35333, [-62.3, 3554.3, -62.7]),
                        (0x35336, [-5.4, 3512.6, -62.7]),
                    ] {
                        state.npcs.insert(
                            FormId(id),
                            OblivionNpcAiState {
                                form_id: FormId(id),
                                cell_id: cell.0,
                                space: Some(space),
                                pos,
                                ..Default::default()
                            },
                        );
                    }
                }
                if crowd == 2 {
                    for (id, pid, reference) in [
                        (0x35333, 0xace05, FormId(0x8b247)),
                        (0x35336, 0x359d5, actor),
                    ] {
                        let other = state.npcs.get_mut(&FormId(id)).unwrap();
                        let package = FormId(pid);
                        let kind = map_package_type(g.package_def(&package).unwrap().ty);
                        let goal = if reference == actor {
                            start
                        } else {
                            sim.refs.get(reference).unwrap().pos
                        };
                        apply_authoritative_game_sync(
                            other,
                            Some(package),
                            kind,
                            Some(reference),
                            Some(cell.0),
                            Some(goal),
                            None,
                        );
                    }
                }
                let mut cache = crate::navmesh::OblivionRuntimeNavCache::default();
                let (doors, swing) = collect_actor_nav_local_doors(&g, actor, &phys);
                set_time(&mut g, 0.08, 2.);
                assert_eq!(g.update_package(actor), Some(pkg));
                eprintln!("case {start:?} crowd={crowd} hz={hz} doors={doors:?}");
                let mut activated = false;
                let mut reports = 0;

                let mut first_stall = false;
                for frame in 0..hz * 50 {
                    let n = &state.npcs[&actor];
                    let last = n.pos;
                    if crowd == 2 {
                        state
                            .npcs
                            .get_mut(&FormId(0x35336))
                            .unwrap()
                            .package_target_pos = Some(last);
                    }
                    let n = &state.npcs[&actor];
                    let old = n.path_waypoints.get(n.waypoint_idx).copied();
                    let queries = cache.total_queries;
                    cache.begin_frame_bake_budget(2.);
                    step_scripted_ai_with_world_nav(
                        &mut state,
                        1. / hz as f32,
                        |id| (id != actor && crowd != 2, false),
                        crate::nav::OblivionNavMode::Hybrid,
                        space,
                        Some(&grid),
                        Some(&mut phys),
                        Some(&mut cache),
                        |_| &doors,
                        |_| &swing,
                        |_| &[],
                    );
                    cache.end_frame_bake_budget();
                    let n = &state.npcs[&actor];
                    let now = n.pos;
                    if n.last_step_rejected && reports < 3 {
                        let wp = n
                            .path_waypoints
                            .get(n.waypoint_idx)
                            .copied()
                            .unwrap_or(dest);
                        let dir = (Vec3::from(wp) - Vec3::from(last)).truncate().normalize();
                        let hit = crate::locomotion::step_npc_swept(
                            &mut phys,
                            last,
                            (Vec3::from(last) + (dir * 9.14).extend(0.)).into(),
                            radius,
                            params.height,
                            &[],
                            &doors,
                        );
                        eprintln!("rejected {frame} from {last:?} wp={wp:?} direct={:?} normal={:?} moved={}",hit.hit_owner,hit.hit_normal,hit.moved_dist);
                    }
                    if !first_stall
                        && (queries != cache.total_queries || !n.blocked_edges.is_empty())
                    {
                        eprintln!("stall frame={frame} {last:?} to {now:?} old={old:?} memory={:?} query={} deferred={} post={:?}",n.blocked_edges,cache.total_queries,cache.last_query_bake_deferred(),n.path_waypoints);
                        first_stall = true;
                    }
                    if old == Some(at) && n.interaction_recovery_active {
                        eprintln!(
                            "stand frame {frame} pos={now:?} verified={:?}",
                            n.path_waypoints
                        );
                    }
                    if reports < 10
                        && (frame == 0
                            || queries != cache.total_queries
                            || n.last_step_rejected && reports < 3
                            || old != n.path_waypoints.get(n.waypoint_idx).copied())
                    {
                        eprintln!("frame {frame} {last:?}->{now:?} old={old:?} idx={} path={:?} blocked={:?} rejected={} query {} deferred={}",n.waypoint_idx,n.path_waypoints,n.blocked_edges,n.last_step_rejected,cache.total_queries,cache.last_query_bake_deferred());
                        reports += 1;
                    }
                    g.set_actor_place(actor, Some(cell), now, 0.).unwrap();
                    let out = consume_pending_ai_outputs(&mut state);
                    for (id, door) in out.door_activations {
                        let result = g.activate(id, door, fnv_game::game::ActMode::Hand).unwrap();
                        eprintln!("door {door:?} {result:?}");
                        if g.world.peek(door).is_some_and(|s| s.open) {
                            let d = phys.doors.get_mut(&door.0).unwrap();
                            let time = d.timing().unwrap().open_end;
                            let anim = &d.bodies.anim;
                            let (open, _) = anim.door().unwrap();
                            for (object, block, body) in &d.bodies.objects {
                                let node = anim.node_to_root(Some(open), time, *block).unwrap();
                                phys.world
                                    .pose_ref_object(&d.pose, *object, &node.iso, body);
                            }
                            d.shown = Some((true, time));
                            phys.world.update_queries();
                        }
                    }
                    let results = commit_tes4_package_activations_typed(
                        &mut g,
                        &mut state,
                        out.package_activations,
                        out.completed_packages,
                    );
                    let results: Vec<_> = results.into_iter().filter(|r| r.0 == actor).collect();
                    if !results.is_empty() {
                        assert_eq!(results.len(), 1);
                        assert_eq!(results[0].1, box_id);
                        assert!(use_item_at_target_reached(now, dest));
                        eprintln!("activation frame {frame} {now:?} {results:?}");
                        activated = results[0].3.is_ok();
                        break;
                    }
                }
                cases += 1;
                if !activated {
                    let n = &state.npcs[&actor];
                    eprintln!(
                        "FAILCASE {start:?} {hz} {crowd} at {:?} idx={} path={:?} queries={}",
                        n.pos, n.waypoint_idx, n.path_waypoints, cache.total_queries
                    );
                    fails.push((start, crowd, hz));
                    continue;
                }
                assert!(g.extra[&actor].package_goal_met);
                assert_ne!(g.update_package(actor), Some(pkg));
                assert_eq!(g.world.item_count(actor, item).unwrap(), 0);
                assert_eq!(g.world.item_count(box_id, item).unwrap(), 1);
                let mut cold = restore(&g);
                assert_ne!(cold.update_package(actor), Some(pkg));
                assert_eq!(cold.world.item_count(actor, item).unwrap(), 0);
                assert_eq!(cold.world.item_count(box_id, item).unwrap(), 1);
            }
        }
    }
    assert!(fails.is_empty(), "{cases} cases failed={fails:?}");
}

#[test]
fn t146a_failed_join_is_not_an_authored_edge() {
    use fnv_world::pathgrid::PathGridPoint;
    for (base, sign) in [(0x8100, 1.), (0x9300, -1.)] {
        let at = |x: f32, y: f32| {
            if sign > 0. {
                [x + 80., y, 0.]
            } else {
                [y + 250., -x, 0.]
            }
        };
        let start = at(0., 0.);
        let bad = at(90., 0.);
        let alternate = at(0., 150.);
        let end = at(330., 150.);
        let grid = PathGrid {
            form_id: base,
            cell: base + 1,
            points: [bad, alternate, end]
                .map(|pos| PathGridPoint {
                    pos,
                    connection_count: 1,
                    auto_generated: false,
                    enabled: true,
                })
                .to_vec(),
            adjacency: vec![vec![2], vec![2], vec![]],
            inter_cell: vec![],
            ref_links: vec![],
        };
        let mut phys = PhysState::default();
        phys.world = nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(
            Default::default(),
        ));
        phys.reset(nvf_play::phys::cells::Space::Interior(base + 1));
        phys.world
            .add_static_box(base + 2, [200., 0., -8.], [600., 600., 8.]);
        phys.world.update_queries();
        let plan = |ttl, phys: &mut PhysState| {
            interior_route_in_subspaces(
                &grid,
                start,
                end,
                phys,
                &[],
                &[(start, bad, ttl)],
                &[],
                (22., 128.),
            )
        };
        assert_eq!(plan(0., &mut phys).unwrap()[0], bad);
        assert_eq!(plan(3., &mut phys).unwrap()[0], alternate);
        let mut npc = OblivionNpcAiState {
            cell_id: grid.cell,
            pos: start,
            ..Default::default()
        };
        record_blocked_edge(&mut npc, start, bad);
        assert!(recovering_connector(start, &npc.blocked_edges));
        sync_external_pose(&mut npc, grid.cell + 1, start);
        assert!(npc.blocked_edges.is_empty());
        let mut sealed = grid.clone();
        sealed.points[1].enabled = false;
        // No line to the goal past the sealed corridor.
        phys.world
            .add_static_box(base + 3, at(160., 90.), [44., 44., 90.]);
        phys.world.update_queries();
        assert!(interior_route_in_subspaces(
            &sealed,
            start,
            end,
            &mut phys,
            &[],
            &[(start, bad, 3.)],
            &[],
            (22., 128.)
        )
        .is_none());
    }
}

#[test]
fn t146a_elevated_hand_requires_supported_clear_first_hit() {
    for (base, rot) in [(8100, false), (9100, true)] {
        let at = |x: f32, z: f32| {
            if rot {
                [10., 400. - x, z]
            } else {
                [x - 10., 110., z]
            }
        };
        let mut phys = PhysState::default();
        phys.world = nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(
            Default::default(),
        ));
        let space = Space::Interior(base);
        phys.reset(nvf_play::phys::cells::Space::Interior(base));
        let id = FormId(base + 1);
        let target = at(86., 68.);
        let npc = OblivionNpcAiState {
            form_id: FormId(base + 2),
            cell_id: base,
            pos: at(0., 0.),
            package_target_pos: Some(target),
            package_target_ref: Some(id),
            ..Default::default()
        };
        phys.world.add_static_box(id.0, target, [6., 6., 6.]);
        phys.world.update_queries();
        assert!(hand_approach(&mut phys, &npc, &[]).is_none());
        phys.world
            .add_static_box(base + 3, at(0., -8.), [220., 220., 8.]);
        phys.world.update_queries();
        let stance = hand_approach(&mut phys, &npc, &[]).expect("supported hand approach");
        assert!(use_item_at_target_reached(stance, target));
        assert!(!raised_hand_clear(
            &mut phys,
            stance,
            target,
            FormId(base + 6),
            128.
        ));
        assert!(!raised_hand_clear(&mut phys, npc.pos, target, id, 128.));
        let sub = fnv_nav::pathgrid::SubSpaceVolume::from_placement(
            base + 4,
            space,
            at(24., 0.),
            [12., 12., 200.],
            [0.; 3],
            1.,
        );
        assert!(hand_approach(&mut phys, &npc, &[sub]).is_none());
        phys.world
            .add_static_box(base + 5, at(69., 64.), [5., 5., 86.]);
        phys.world.update_queries();
        assert!(!raised_hand_clear(&mut phys, stance, target, id, 128.));
        assert!(hand_approach(&mut phys, &npc, &[]).is_none());
    }
}
