use super::*;
use fnv_game::Game;
use fnv_nav::Space;
use nvf_play::phys::{cells::PhysCell, PhysState};
#[test]
fn t78_installed() {
    let Ok(root) = std::env::var("NVF_OBLIVION_DATA") else {
        return;
    };
    nvf_assets::data::set_oblivion_game(true);
    let dir = std::path::Path::new(&root).join("Data");
    let schemas = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    let names = ["Oblivion.esm", "DLCShiveringIsles.esp"];
    let data =
        nvf_assets::data::GameData::open_for_plugins(&dir, &names, &schemas.join("nif")).unwrap();
    let plugins = Box::leak(Box::new(
        names.map(|n| fnv_esm::Plugin::open(&dir.join(n)).unwrap()),
    ));
    let lo = Box::leak(Box::new(fnv_esm::LoadOrder::new(plugins).unwrap()));
    let schema = Box::leak(Box::new(
        fnv_esm::Schema::load_dir(schemas.join("oblivion")).unwrap(),
    ));
    let index = Box::leak(Box::new(fnv_world::WorldIndex::build(lo, schema)));
    let mut sim = nvf_play::sim::SimState::new_with_mod_roots(lo, schema, index, &[]);

    let mut sc = nvf_play::script::ScriptState::over_plugins(plugins);
    let g = &mut sc.rt.as_mut().unwrap().game;
    g.new_game();

    for (id, world, entry, expected) in [
        (0x1da93, 180492, 0x2c3f2, [507.41418, 164.50726, -195.04301]),
        (0x11fc4, 73595, 0x120ab, [482.62723, 678.8036, -251.86395]),
    ] {
        let actor = FormId(id);
        let door = FormId(entry);
        let tp = sim.refs.get(door).unwrap().teleport.unwrap();
        let from = sim.refs.get(tp.door).unwrap().teleport.unwrap().pos;
        let dest = sim.refs.teleport_cell(&tp).unwrap();
        let src = sim.refs.world_cell_at(FormId(world), from).unwrap();
        let space = Space::World(world);
        assert_eq!(tp.pos, expected);
        // The local landing happens to index an unrelated exterior cell.
        assert!(sim.refs.world_cell_at(FormId(world), expected).is_some());
        let home = g.cell_of(actor).unwrap();
        assert_ne!(home, dest);
        assert_eq!(cell_space(g, home.0), Space::Interior(home.0));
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

        let (x, y) = fnv_world::cell_of(from[0], from[1]);
        phys.load(&ctx, PhysCell::Exterior(x, y));
        phys.world.update_queries();
        g.set_loaded([src, g.cell_of(door).unwrap()].into_iter().collect());
        g.set_actor_place(actor, Some(src), from, 0.).unwrap();
        let _ = g.world.inventory_mut(actor);
        if portal_locked(g, actor, door) {
            assert!(checked_portal(g, actor, src.0, door, &mut phys, space).is_none());
            let key = g.world.lock_of(door).unwrap().key.unwrap();
            g.world.add_item(actor, key, 1).unwrap();
        }
        assert_eq!(crate::pilot::route_pose(g, actor), Some((Some(src), from)));
        let portal = checked_portal(g, actor, src.0, door, &mut phys, space).unwrap();
        let mut n = OblivionNpcAiState {
            form_id: actor,
            space: Some(space),
            cell_id: src.0,
            pos: portal.from_pos,
            ..Default::default()
        };
        g.set_actor_place(actor, Some(src), n.pos, 0.).unwrap();
        assert!(confirm_portal_transition(
            Some(g),
            Some(&mut phys),
            Some(space),
            &mut n,
            door,
            portal.dest_cell,
            portal.to_pos
        ));
        assert_eq!(n.space, Some(Space::Interior(dest.0)));
        assert_eq!((n.cell_id, n.pos), (dest.0, expected));
        assert_eq!(
            crate::pilot::route_pose(g, actor),
            Some((Some(dest), expected))
        );
        let loaded = cold(g, &names, n);
        assert_eq!(
            (loaded.space, loaded.cell_id, loaded.pos),
            (Some(Space::Interior(dest.0)), dest.0, expected)
        );
        assert_eq!(
            crate::pilot::route_pose(g, actor),
            Some((Some(dest), expected))
        );
        let graph = fnv_game::quest_targets::DoorGraph::build(sim.refs);
        std::mem::swap(&mut sim.world, &mut g.world);
        let mark = |interior| {
            nvf_play::compass::quest_mark_at(
                &sim,
                None,
                &Default::default(),
                &nvf_play::Location { world, interior },
                &graph,
                &mut Default::default(),
                actor,
                None,
                false,
            )
        };
        assert_eq!(mark(None).unwrap().1, Some(door));
        assert_eq!(mark(Some(dest.0)), Some((expected, None)));
        std::mem::swap(&mut sim.world, &mut g.world);
    }
}

pub(crate) fn cold(
    g: &mut Game<'static>,
    names: &[&str],
    npc: OblivionNpcAiState,
) -> OblivionNpcAiState {
    use fnv_save::{EngineSnapshot, PluginEntry, SaveBody, SaveGameKind, SaveHeader, SaveKind};
    nvf_assets::data::set_oblivion_game(true);
    let id = npc.form_id;
    let hook = crate::oblivion_ai_save::hook::<OblivionAiSystemState>();
    let mut ecs = bevy::prelude::World::new();
    let mut state = OblivionAiSystemState::default();
    state.npcs.insert(id, npc);
    ecs.insert_resource(state);
    let mut engine = EngineSnapshot::new();
    engine
        .extra
        .insert(hook.key.to_string(), (hook.save)(&ecs).unwrap());
    let mut header = SaveHeader::new(SaveKind::Manual).with_game_kind(SaveGameKind::Oblivion);
    header.plugins = names
        .iter()
        .map(|n| PluginEntry {
            name: n.to_string(),
            size: 0,
        })
        .collect();
    let body =
        SaveBody::new(g.checked_snapshot().unwrap(), engine).with_game_kind(SaveGameKind::Oblivion);
    let bytes = fnv_game::snapshot_serde::save_body_to_vec(&body).unwrap();
    let path = std::env::temp_dir().join(format!("portal-{}-{}.nvfsave", std::process::id(), id.0));
    fnv_save::write(&path, &header, &[], &bytes, false).unwrap();
    let read = nvf_play::save::read_for_load(&path, &header.plugins);
    std::fs::remove_file(path).unwrap();
    let loaded = read.unwrap().1;
    let world = fnv_sim::World::restore(g.world.forms, g.world.placed, &loaded.game.sim).unwrap();
    *g = Game::restore(g.data, world, g.cfg, &loaded.game).unwrap();
    let mut ecs = bevy::prelude::World::new();
    ecs.insert_resource(OblivionAiSystemState::default());
    (hook.load)(&mut ecs, &loaded.engine.extra[hook.key]);
    let mut n = ecs
        .resource_mut::<OblivionAiSystemState>()
        .npcs
        .remove(&id)
        .unwrap();
    let r = g.world.peek(id).unwrap();
    let cell = r.cell.unwrap().0;
    sync_external_pose_in_space(&mut n, Some(cell_space(g, cell)), cell, r.pos);
    n
}
