use super::*;
#[test]
fn t146c_installed_button_corridor() {
    let Some(root) = std::env::var_os("NVF_OBLIVION_DATA") else { return };
    let dir = crate::test_fixtures::data_dir(root);
    let names = ["Oblivion.esm", "DLCOrrery.esp"];
    let schemas = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    nvf_assets::data::set_oblivion_game(true);
    let files = Box::leak(Box::new(names.map(|n| fnv_esm::Plugin::open(&dir.join(n)).unwrap())));
    let lo = Box::leak(Box::new(fnv_esm::LoadOrder::new(files).unwrap()));
    let schema = Box::leak(Box::new(fnv_esm::Schema::load_dir(schemas.join("oblivion")).unwrap()));
    let index = Box::leak(Box::new(fnv_world::WorldIndex::build(lo, schema)));
    let assets = nvf_assets::GameData::open_for_plugins(&dir, &names, &schemas.join("nif")).unwrap();
    let sim = nvf_play::sim::SimState::new_with_mod_roots(lo, schema, index, &[]);
    let grid = fnv_nav::pathgrid::PathGrids::load(lo, schema, index, &mut default());
    let feet = [289., -611., -594.];
    let id = FormId(0x1121792);
    let cell = sim.refs.get(id).unwrap().cell.unwrap().0;
    let d = nvf_play::PlayData {
        lo,
        schema,
        index,
        world: 60,
        interior: Some(cell),
        eye: feet,
        heading_deg: 0.,
        pitch_deg: 0.,
        auto_walk: 0.,
        start_at_cell_spot: false,
        packages: false,
    };
    let mut ph = PhysState::default();
    ph.reset(nvf_play::phys::cells::Space::Interior(cell));
    ph.load(
        &nvf_play::phys::LoadCtx { d: &d, sim: &sim, data: Some(&assets) },
        nvf_play::phys::cells::PhysCell::Interior(cell),
    );
    ph.world.update_queries();
    ph.place_player(feet, 18., 48.).expect("support");
    let start = ph.player.as_ref().unwrap().feet;
    let here = Place { space: Space::Interior(cell), pos: start };
    let eye = [start[0], start[1], start[2] + 112.];
    // The recessed control is hidden at this start. A neighboring activator
    // with the same script is not evidence that the button was picked.
    assert!(nvf_play::activate::aim::samples(&mut ph, None, id.0, eye, None).is_empty());
    assert!(object_view_step(&mut ph, &grid, here, id, eye, None).is_none());
    // An independent open, loaded floor with an out-of-range dead volume.
    // The old retreat-only fan could never put this actor in reach.
    let id = FormId(7422);
    ph.world.add_static_box(7423, [2000., 2000., -5.], [320., 320., 5.]);
    ph.world.set_actor_volume(
        id.0,
        fnv_phys::HitVolume { feet: [2170., 2000., 0.], height: 50., radius: 12., dead: true },
    );
    ph.world.update_queries();
    ph.place_player([2000., 2000., 2.], 12., 15.).unwrap();
    let start = ph.player.as_ref().unwrap().feet;
    let here = Place { pos: start, ..here };
    let eye = [start[0], start[1], start[2] + 112.];
    assert!(nvf_play::activate::aim::samples(&mut ph, None, id.0, eye, None).is_empty());
    let at = object_view_step(&mut ph, &grid, here, id, eye, None).expect("reachable actor stance");
    assert!(object_view_clear(&mut ph, &grid, here, at));
    assert!(at[0] > start[0]);
    assert!(!nvf_play::activate::aim::samples(&mut ph, None, id.0, [at[0], at[1], at[2] + 112.], None).is_empty());
    let wall = (Vec3::from(start) + Vec3::from(at)) * 0.5 + Vec3::Z * 45.;
    ph.world.add_static_box(7233, wall.into(), [8., 300., 90.]);
    ph.world.update_queries();
    assert!(!object_view_clear(&mut ph, &grid, here, at));
    assert!(object_view_step(&mut ph, &grid, here, id, eye, None).is_none());
}
