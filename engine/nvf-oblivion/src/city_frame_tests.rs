//! Opt-in CPU replay. Load collision from the reported city window and exercise
//! the same door, AI and script consumers at a controlled population. Times
//! exclude setup and reference comparisons. Rendering is outside the replay.
use super::*;
use crate::nav::OblivionNavMode;
use nvf_play::phys::{cells::PhysCell, PhysState};
use std::time::Instant;
#[test]
fn t84_city_frame() {
    let Ok(root) = std::env::var("NVF_OBLIVION_DATA") else {
        return;
    };
    nvf_assets::data::set_oblivion_game(true);
    let dir = std::path::Path::new(&root).join("Data");
    let schemas = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    let names = ["Oblivion.esm"];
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
    let mut script = nvf_play::script::ScriptState::over_plugins(plugins);
    let g = &mut script.rt.as_mut().unwrap().game;
    let from = [24982., 69987., 3648.];
    let district = sim.refs.cell_by_edid("ICElvenGardensDistrict02").unwrap();
    let world = sim.refs.world_of(district).unwrap().0;
    let space = fnv_nav::Space::World(world);
    let cells = &sim.refs.world_grid[&FormId(world)];
    let cell = cells[&(6, 17)].0;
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
    phys.world =
        nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(Default::default()));
    phys.set_world(&play, world);
    let ctx = nvf_play::phys::LoadCtx {
        d: &play,
        sim: &sim,
        data: Some(&data),
    };
    let mut loaded = std::collections::BTreeSet::new();
    for x in 4..=8 {
        for y in 15..=20 {
            if let Some(&id) = cells.get(&(x, y)) {
                loaded.insert(id);
            }
            phys.load(&ctx, PhysCell::Exterior(x, y));
        }
    }
    if let Some(c) = persistent_cell(g, space) {
        loaded.insert(c);
    }
    g.set_loaded(loaded.clone());
    phys.world.update_queries();
    let mut actors: Vec<_> = loaded
        .iter()
        .flat_map(|id| sim.refs.by_cell.get(id).into_iter().flatten())
        .copied()
        .filter(|id| sim.refs.get(*id).is_some_and(|p| p.sig == *b"ACHR"))
        .collect();
    actors.sort();
    actors.dedup();
    let natural = actors.len();
    let mut pool: Vec<_> = sim
        .refs
        .iter()
        .filter(|(_, p)| p.sig == *b"ACHR")
        .map(|(id, _)| *id)
        .collect();
    pool.sort_unstable();
    for id in pool {
        if actors.len() >= 41 {
            break;
        }
        if !actors.contains(&id) {
            actors.push(id);
        }
    }
    actors.truncate(41);
    let mut state = OblivionAiSystemState {
        player_in_exterior: true,
        player_space: Some(space),
        player_cell_id: cell,
        player_pos: from,
        ..Default::default()
    };
    let mut points: Vec<_> = grid
        .enabled_points()
        .filter(|p| p.space == space)
        .map(|p| p.pos)
        .collect();
    points.sort_by(|a, b| {
        a[0].total_cmp(&b[0])
            .then(a[1].total_cmp(&b[1]))
            .then(a[2].total_cmp(&b[2]))
    });
    assert_eq!(actors.len(), 41);
    assert!(!points.is_empty());
    for (idx, &id) in actors.iter().enumerate() {
        let pos = points[idx * points.len() / actors.len()];
        state.npcs.insert(
            id,
            OblivionNpcAiState {
                form_id: id,
                cell_id: cell,
                space: Some(space),
                pos,
                move_speed: 140.,
                ..Default::default()
            },
        );
    }
    let mut cache = crate::navmesh::OblivionRuntimeNavCache::default();
    eprintln!(
        "SCENE world={world} cells={} natural={natural} actors={} refs={} points={} stats={:?}",
        loaded.len(),
        actors.len(),
        phys.ref_cell.len(),
        points.len(),
        phys.world.stats()
    );
    for frame in 0..101 {
        let start = Instant::now();
        std::hint::black_box(phys.world.fixed_bounds().is_some());
        for (&id, n) in &mut state.npcs {
            sync_loaded_actor_profile(g, n, sim.refs.get(id).unwrap().base, false);
        }
        let profile = start.elapsed();
        let mut frame_doors = ActorDoorFrame::new(g, &mut phys, space);
        let mut doors = std::collections::BTreeMap::new();
        for (&id, n) in &state.npcs {
            doors.insert(id, frame_doors.local_doors(id, &n.refused_doors));
        }
        let local = start.elapsed();
        let mut portals = std::collections::BTreeMap::new();
        for (&id, n) in &mut state.npcs {
            let ps = frame_doors.load_doors(id, n.cell_id);
            select_package_portal(g, n, &ps);
            portals.insert(id, ps);
        }
        let loads = start.elapsed();
        step_scripted_ai_with_world_nav(
            &mut state,
            1. / 60.,
            |_| (false, false),
            OblivionNavMode::Hybrid,
            space,
            Some(&grid),
            Some(&mut phys),
            Some(&mut cache),
            |id| &doors[&id].0,
            |id| &doors[&id].1,
            |id| &portals[&id],
        );
        let ai = start.elapsed();
        g.frames(1);
        let scripts = start.elapsed();
        let end = [from[0] + (frame % 10) as f32 * 440., from[1], from[2]];
        std::hint::black_box(cache.ensure_baked(space, from, end, &mut phys, &[]));
        let total = start.elapsed();
        if frame == 0 {
            // Independent, direct per-actor checks against the live collision
            // snapshot. Every subsequent frame is free to see changed doors.
            assert!(!portals.values().all(Vec::is_empty));
            for (&id, npc) in &state.npcs {
                let mut expected: Vec<_> = loaded
                    .iter()
                    .flat_map(|c| sim.refs.by_cell.get(c).into_iter().flatten())
                    .copied()
                    .filter(|&r| sim.refs.get(r).is_some_and(|p| p.teleport.is_some()))
                    .filter_map(|door| checked_portal(g, id, cell, door, &mut phys, space))
                    .collect();
                expected.sort_by_key(|p| p.door_ref);
                assert_eq!(portals[&id], expected);
                let mut closed: Vec<_> = phys
                    .ref_cell
                    .keys()
                    .copied()
                    .filter(|r| {
                        !phys
                            .doors
                            .get(r)
                            .is_some_and(crate::navmesh::posed_door_is_passable)
                    })
                    .filter(|&r| {
                        !npc.refused_doors.contains(&FormId(r))
                            && actor_can_attempt_closed_local_door(g, id, FormId(r))
                    })
                    .collect();
                closed.sort_unstable();
                assert_eq!(doors[&id].0, closed);
            }
        }
        eprintln!(
            "FRAME {frame} {} {} {} {} {} {} {} {} {}",
            profile.as_micros(),
            (local - profile).as_micros(),
            (loads - local).as_micros(),
            (ai - loads).as_micros(),
            (scripts - ai).as_micros(),
            (total - scripts).as_micros(),
            total.as_micros(),
            portals.values().map(Vec::len).sum::<usize>(),
            cache.total_bakes
        );
    }
}
