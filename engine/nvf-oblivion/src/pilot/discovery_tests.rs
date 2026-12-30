use super::*;
use fnv_nav::{pathgrid::PathGrids, NavGraph};
#[test]
fn t57_installed() {
    let Ok(root) = std::env::var("NVF_OBLIVION_DATA") else {
        return;
    };
    let plugins = Box::leak(Box::new(["Oblivion.esm"].map(|n| {
        fnv_esm::Plugin::open(&std::path::Path::new(&root).join("Data").join(n)).unwrap()
    })));
    let lo = Box::leak(Box::new(fnv_esm::LoadOrder::new(plugins).unwrap()));
    let schema = Box::leak(Box::new(
        fnv_esm::Schema::load_dir(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/oblivion"),
        )
        .unwrap(),
    ));
    let ix = Box::leak(Box::new(fnv_world::WorldIndex::build(lo, schema)));
    let mut nav = NavGraph::default();
    let grid = PathGrids::load(lo, schema, ix, &mut nav);
    let sim = nvf_play::sim::SimState::new_with_mod_roots(lo, schema, ix, &[]);
    let script = nvf_play::script::ScriptState::over_plugins(plugins);
    let g = &script.rt.as_ref().unwrap().game;
    let markers = nvf_play::pipboy::data::read::markers(lo, schema, sim.refs);
    let id = FormId(0x3f27f);
    let marker = markers.iter().find(|m| m.form == id.0).unwrap();
    let feet = [-76376.695, 52490.348, 9354.104];
    let play = nvf_play::PlayData {
        lo,
        schema,
        index: ix,
        world: marker.world,
        interior: None,
        eye: feet,
        heading_deg: 0.,
        pitch_deg: 0.,
        auto_walk: 0.,
        start_at_cell_spot: false,
        packages: true,
    };
    let actor = FormId(0x2b735);
    let pkg = FormId(0x2ba59);
    assert_eq!(
        g.package_def(&pkg).unwrap().ty,
        fnv_game::package::PackageType::Follow
    );
    assert!(sim.refs.get(actor).is_some());
    assert_eq!((marker.flags, marker.kind), (0, 9));
    assert!(
        distance(feet, marker.pos) < sim.forms.setting_f32("iMapMarkerRevealDistance").unwrap()
    );
    let mut app = App::new();
    app.add_plugins(nvf_play::compass::CompassPlugin);
    let w = app.world_mut();
    w.insert_resource(nvf_play::PlayWorld(play));
    w.insert_resource(script);
    w.insert_resource(sim);
    w.init_resource::<DataState>();
    w.insert_resource(nvf_play::Location {
        world: marker.world,
        interior: None,
    });
    w.insert_resource(nvf_play::player::Player {
        feet,
        heading: 0.,
        pitch: 0.,
        eye_height: 90.,
        body_view: None,
        body_eye: None,
        placed: None,
    });
    use bevy::ecs::system::RunSystemOnce;
    let goal = Place {
        space: Space::World(marker.world),
        pos: marker.pos,
    };
    let here = Place {
        pos: w
            .resource::<nvf_play::sim::SimState>()
            .refs
            .get(FormId(0x20098))
            .unwrap()
            .pos,
        ..goal
    };
    let pick = |w: &World, map: &DataState| {
        let sim = w.resource::<nvf_play::sim::SimState>();
        let choices = candidate_markers(
            &markers,
            map,
            sim.refs,
            marker.world,
            here,
            goal,
            None,
            &[],
            None,
            w.get_resource::<nvf_play::script::ScriptState>(),
        );
        choose_landing(
            &grid,
            &nav,
            &sim.world,
            goal,
            &Default::default(),
            None,
            distance(here.pos, goal.pos),
            choices,
        )
        .map(|x| x.1)
    };
    let old = pick(w, w.resource());
    assert_eq!(old, Some(0x9de87));
    w.run_system_once(nvf_play::compass::discover).unwrap();
    let hook = w
        .resource::<nvf_play::save::SaveHooks>()
        .0
        .iter()
        .find(|h| h.key == "map_markers_found")
        .unwrap();
    let saved = (hook.save)(w).unwrap();
    let mut cold = World::new();
    (hook.load)(&mut cold, &saved);
    let new = pick(w, cold.resource());
    assert_eq!(new, Some(id.0));
    let discovered = w.resource::<DataState>().is_discovered(id.0);
    let sim = w.resource::<nvf_play::sim::SimState>();
    let pos = [-65280., 83153.1, 14306.5];
    nvf_assets::data::set_oblivion_game(true);
    let mut phys = nvf_play::phys::PhysState::default();
    phys.world =
        nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(Default::default()));
    phys.worldspace = marker.world;
    let data = nvf_assets::data::GameData::open_for_plugins(
        &std::path::Path::new(&root).join("Data"),
        &["Oblivion.esm"],
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/nif"),
    )
    .unwrap();
    let ctx = nvf_play::phys::LoadCtx {
        d: &play,
        sim,
        data: Some(&data),
    };
    // Simulate the follower falling outside the player stream. The report
    // preserves the step length but not the exact heading. Probe due south.
    let player = [pos[0], pos[1] - 4. * 4096., pos[2]];
    phys.load(&ctx, phys.cell_at(player));
    phys.world.update_queries();
    let dest = [pos[0], pos[1] - 8.97, pos[2]];
    let p = nvf_play::phys::npc_params(None);
    let out = crate::locomotion::step_npc_swept(&mut phys, pos, dest, p.radius, p.height, &[], &[]);
    assert!(discovered);
    assert!(out.blocked && out.hit_owner.is_none());
    let mut npc = crate::ai::OblivionNpcAiState {
        form_id: actor,
        current_package: Some(fnv_game::oblivion_systems::OblivionPackageType::Follow),
        authoritative_package_id: Some(pkg),
        space: Some(Space::World(marker.world)),
        path_waypoints: vec![player],
        ..default()
    };
    for _ in 0..14 {
        npc.pos = dest;
        crate::ai::apply_npc_live_steering_with_doors(
            crate::nav::OblivionNavMode::ClassicPgrd,
            &mut npc,
            pos,
            0.065,
            &mut phys,
            &[],
            &[],
            &[],
            0.,
            None,
            Space::World(marker.world),
            &[],
        );
        assert_eq!(npc.pos, pos);
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while !phys.ready_at(pos) && std::time::Instant::now() < deadline {
        phys.stream(&ctx, player, 12);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    phys.world.update_queries();
    assert!(phys.ready_at(pos));
    assert_eq!(npc.path_waypoints, [player]);
    assert!(npc.blocked_edges.is_empty());
    let out = crate::locomotion::step_npc_swept(&mut phys, pos, dest, p.radius, p.height, &[], &[]);
    assert!(!out.blocked && out.moved_dist > 8.);
    npc.pos = dest;
    crate::ai::apply_npc_live_steering_with_doors(
        crate::nav::OblivionNavMode::ClassicPgrd,
        &mut npc,
        pos,
        0.065,
        &mut phys,
        &[],
        &[],
        &[],
        0.,
        None,
        Space::World(marker.world),
        &[],
    );
    assert!(distance(pos, npc.pos) > 8.);
}
