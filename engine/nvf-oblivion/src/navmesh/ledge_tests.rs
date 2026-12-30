use nvf_play::phys::PhysState;
#[test]
fn t63_installed_drop() {
    let Ok(root) = std::env::var("NVF_OBLIVION_DATA") else {
        return;
    };
    let data = std::path::Path::new(&root).join("Data");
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
    let sim = nvf_play::sim::SimState::new_with_mod_roots(lo, schema, index, &[]);
    let desk = sim.refs.get(fnv_sim::FormId(0xa4ab7)).unwrap();
    let id = desk.cell.unwrap().0;
    let pos = [-50., 791., -60.];
    let dest = [-98., 720., -126.];
    let play = nvf_play::PlayData {
        lo,
        schema,
        index,
        world: 0,
        interior: Some(id),
        eye: pos,
        heading_deg: 0.,
        pitch_deg: 0.,
        auto_walk: 0.,
        start_at_cell_spot: false,
        packages: false,
    };
    let mut phys = PhysState::default();
    phys.world =
        nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(Default::default()));
    phys.reset(nvf_play::phys::cells::Space::Interior(id));
    phys.load(
        &nvf_play::phys::LoadCtx {
            d: &play,
            sim: &sim,
            data: Some(&assets),
        },
        nvf_play::phys::cells::PhysCell::Interior(id),
    );
    phys.player = Some(phys.world.add_character(0, Default::default(), pos));
    phys.world.update_queries();
    for tick in 0..240 {
        let feet = phys.player.as_ref().unwrap().feet;
        let dx = dest[0] - feet[0];
        let dy = dest[1] - feet[1];
        let gap = dx.hypot(dy);
        let mut intent = nvf_play::player::MoveIntent {
            forward: if tick < 15 || gap < 8. { 0. } else { 1. },
            ..Default::default()
        };
        crate::pilot::constrain_intent(&mut phys, feet, dx.atan2(dy), &mut intent);
        phys.world.move_character(
            phys.player.as_mut().unwrap(),
            fnv_phys::CharacterInput {
                velocity: nvf_play::player::velocity(
                    &intent,
                    dx.atan2(dy),
                    nvf_play::player::MoveSpeeds {
                        run: 150.,
                        walk: 86.,
                    },
                ),
                ..Default::default()
            },
        );
    }
    assert!(phys.player.as_ref().unwrap().grounded);
    let at = phys.player.as_ref().unwrap().feet;
    assert!(
        (at[0] - dest[0]).hypot(at[1] - dest[1]) < 9. && (at[2] - dest[2]).abs() < 15.,
        "{at:?}"
    );
}
