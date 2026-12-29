use super::*;
use fnv_nav::{Place, Space};
use nvf_play::phys::PhysState;
use nvf_play::script::ScriptState;
fn scene() -> PhysState {
    let mut phys = PhysState::default();
    phys.world =
        nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(Default::default()));
    phys.player = Some(
        phys.world
            .add_character(0, Default::default(), [0., 0., 3.]),
    );
    phys
}
#[test]
fn t73_installed() {
    let Ok(root) = std::env::var("NVF_OBLIVION_DATA") else {
        return;
    };
    let dir = std::path::Path::new(&root).join("Data");
    let schemas = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/oblivion");
    let data = nvf_assets::data::GameData::open_for_plugins(
        &dir,
        &["Oblivion.esm"],
        &schemas.with_file_name("nif"),
    )
    .unwrap();
    let plugins = Box::leak(Box::new([
        fnv_esm::Plugin::open(&dir.join("Oblivion.esm")).unwrap()
    ]));
    let lo = Box::leak(Box::new(fnv_esm::LoadOrder::new(plugins).unwrap()));
    let schema = Box::leak(Box::new(fnv_esm::Schema::load_dir(&schemas).unwrap()));
    let index = Box::leak(Box::new(fnv_world::WorldIndex::build(lo, schema)));
    let sim = nvf_play::sim::SimState::new_with_mod_roots(lo, schema, index, &[]);
    let cell = 129977;
    let d = nvf_play::PlayData {
        lo,
        schema,
        index,
        world: 0,
        interior: Some(cell),
        eye: [0.; 3],
        heading_deg: 0.,
        pitch_deg: 0.,
        auto_walk: 0.,
        start_at_cell_spot: false,
        packages: false,
    };
    let ctx = nvf_play::phys::LoadCtx {
        d: &d,
        sim: &sim,
        data: Some(&data),
    };
    let mut phys = scene();
    phys.reset(nvf_play::phys::cells::Space::Interior(cell));
    phys.load(&ctx, nvf_play::phys::cells::PhysCell::Interior(cell));
    let mut nav = fnv_nav::NavGraph::default();
    let mut grid = fnv_nav::pathgrid::PathGrids::load(lo, schema, index, &mut nav);
    let space = Space::Interior(cell);

    let low = [-75.742584, 3391.5784, -831.33826];
    let high = [-315.13748, 3182.4895, -639.9781];
    let mut sc = ScriptState::over_plugins(plugins);
    let g = &mut sc.rt.as_mut().unwrap().game;
    let gr = PathGrid::from_load_order(lo).remove(&cell).unwrap();
    let pl = |pos| Place { space, pos };
    let actor = FormId(0x14a30);
    let target = FormId(0x32a16);
    // Replay the authored package completion that starts the confrontation.
    g.set_loaded([FormId(cell)].into_iter().collect());
    for (id, pos) in [(actor, high), (target, low), (FormId::PLAYER_REF, low)] {
        let live = g.world.get(id).unwrap();
        live.cell = Some(FormId(cell));
        live.pos = pos;
    }
    let travel = FormId(0x14a3e);
    g.package_event(actor, travel, 1);
    let quest = g.data.edids["charactergen"];
    assert_eq!(g.quest_state(quest).stage(), 23);
    assert_eq!(g.combat_target_of(actor), Some(target));
    // The first hit, not package completion, selects the next pursuit package.
    let hit = g.hit(
        actor,
        1.,
        fnv_game::combat::HitInfo {
            attacker: Some(target),
            ..Default::default()
        },
    );
    assert!(!hit.died);
    assert_eq!(g.quest_state(quest).stage(), 24);
    assert_eq!(g.combat_target_of(actor), Some(target));
    let package = g.select_package(actor).unwrap();
    let def = g.package_def(&package).unwrap();
    assert_eq!(g.package_target(actor, def), Some(target));
    let allow = def.has(fnv_game::package::flags::ALLOW_FALLS);
    assert!(allow);
    grid.set_linked_points_enabled(0x3e31c, false);
    assert!(matches!(
        grid.route(pl(low), pl(high), &Default::default(), &nav),
        Err(fnv_nav::PathError::Unreachable { expanded: 202 })
    ));
    // A center ray finds the floor but the actor's capsule clips the lip.
    let params = nvf_play::phys::npc_params(None);
    assert!(crate::locomotion::find_airborne_landing_z(
        &mut phys,
        high,
        params.radius,
        params.height,
        crate::steering::MAX_SAFE_DROP_HEIGHT,
        &[],
        grid.subspaces_in(space)
    )
    .is_none());
    let pos = pursue(
        &mut phys,
        &grid,
        &gr,
        actor,
        target,
        high,
        low,
        allow,
        Some(g),
    );
    assert!(Vec3::from(pos).distance(low.into()) <= 85., "{pos:?}");
    assert!((pos[2] - low[2]).abs() < 4., "{pos:?}");
}
#[allow(clippy::too_many_arguments)]
pub(crate) fn pursue(
    phys: &mut PhysState,
    grid: &fnv_nav::pathgrid::PathGrids,
    gr: &PathGrid,
    actor: FormId,
    target: FormId,
    high: [f32; 3],
    low: [f32; 3],
    allow: bool,
    game: Option<&mut fnv_game::Game<'_>>,
) -> [f32; 3] {
    let cell = gr.cell;
    let space = Space::Interior(cell);
    let mut state = OblivionAiSystemState {
        player_cell_id: cell,
        player_space: Some(space),
        player_pos: low,
        ..Default::default()
    };
    state.pathgrids.insert(cell, gr.clone());
    for (id, pos) in [(actor, high), (target, low)] {
        state.npcs.insert(
            id,
            OblivionNpcAiState {
                form_id: id,
                cell_id: cell,
                space: Some(space),
                pos,
                move_speed: 73.,
                confidence: 100,
                allow_falls: allow,
                ..Default::default()
            },
        );
    }
    if let Some(g) = game {
        g.awareness.engage.insert(actor, (80., 100.));
        sync_actor_packages(g, &mut state);
        assert_eq!(state.melee_pursuit.get(&actor), Some(&(target, 80.)));
    } else {
        state.melee_pursuit.insert(actor, (target, 80.));
    }
    let mut cache = crate::navmesh::OblivionRuntimeNavCache::default();
    let mut committed: Option<([f32; 3], [f32; 3])> = None;
    for i in 0..240 {
        step_scripted_ai_with_world_nav(
            &mut state,
            1. / 30.,
            |id| (id == target, false),
            crate::nav::OblivionNavMode::Hybrid,
            space,
            Some(grid),
            Some(phys),
            Some(&mut cache),
            |_| &[],
            |_| &[],
            |_| &[],
        );
        let n = &state.npcs[&actor];
        if let Some(edge) = committed {
            assert!(
                n.active_drop == Some(edge) || n.pos == edge.1,
                "interrupted drop at {:?}",
                n.pos
            );
        }
        committed = n.active_drop;
        if n.active_drop.is_none()
            && (n.pos[2] - low[2]).abs() < 4.
            && Vec3::from(n.pos).distance(low.into()) < 85.
        {
            break;
        }
        if i > 1 && n.path_waypoints.is_empty() && n.pos == high {
            break;
        }
    }
    state.npcs[&actor].pos
}

#[test]
fn t73_lip_recovery_needs_support_and_a_clear_sweep() {
    for (id, floor, wall) in [(17, true, false), (92, false, false), (381, true, true)] {
        let mut p = scene();
        assert!(p
            .world
            .add_static_box(id, [-80., 0., 172.], [80., 100., 8.]));
        if floor {
            assert!(p
                .world
                .add_static_box(id + 1, [100., 0., -8.], [200., 140., 8.]));
        }
        if wall {
            assert!(p
                .world
                .add_static_box(id + 2, [50., 0., 140.], [3., 100., 140.]));
        }
        p.world.update_queries();
        let pos = [15., 0., 180.];
        let step = clear_drop_lip(&mut p, pos, 22., 128., 5., &[]);
        if floor && !wall {
            let next = step.unwrap();
            assert!(next[0] > pos[0] && next[0] <= pos[0] + 5.01);
            assert_eq!(next[2], pos[2]);
        } else {
            assert!(step.is_none());
        }
        assert!(clear_drop_lip(&mut p, [-8., 0., 180.], 22., 128., 5., &[]).is_none());
    }
}
