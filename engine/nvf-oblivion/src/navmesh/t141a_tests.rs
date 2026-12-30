use super::*;
use nvf_play::phys::PhysState;

#[test]
fn t141a_installed_ledge() {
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
    use nvf_play::phys::cells::PhysCell;

    let cell = 0x15e44;

    let pos = [2926., 968., 369.];
    let mut phys = PhysState::default();
    phys.world = nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(default()));
    let play = nvf_play::PlayData {
        lo,
        schema,
        index,
        world: 0,
        interior: Some(cell),
        eye: pos,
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

    phys.reset(nvf_play::phys::cells::Space::Interior(cell));
    phys.load(&ctx, PhysCell::Interior(cell));
    phys.world.update_queries();
    phys.world.oblivion_materials = true;

    phys.player = Some(phys.world.add_character(0, default(), pos));
    let live = crate::oblivion_gmsts::compute_live_oblivion_move_speeds(
        None,
        Some(&sim),
        None,
        false,
        None,
    );
    let ch = phys.player.as_mut().unwrap();
    ch.params.air_move_base = sim
        .world
        .setting_f32(nvf_play::player::JUMP_MOVE_BASE_SETTING)
        .unwrap_or(ch.params.air_move_base);
    ch.params.air_move_mult = sim
        .world
        .setting_f32(nvf_play::player::JUMP_MOVE_MULT_SETTING)
        .unwrap_or(ch.params.air_move_mult);

    for run in [344., 250., live.run] {
        for pos in [pos, [2920., 967., 362.], [2929., 969., 369.]] {
            let end = walk(&mut phys, pos, [2928., 1173., 368.], run);
            assert!(
                end[1] > 1150. && (end[2] - 368.).abs() <= 16.,
                "{pos:?} at {run}: {end:?}"
            );
            assert!(phys.player.as_ref().unwrap().grounded);
        }
    }
}

fn walk(phys: &mut PhysState, pos: [f32; 3], target: [f32; 3], run: f32) -> [f32; 3] {
    use crate::nav::OblivionNavMode::Hybrid;
    if let Some(ch) = phys.player.as_mut() {
        phys.world.place_character(ch, pos);
    } else {
        phys.player = Some(phys.world.add_character(0, default(), pos));
    }
    phys.player.as_mut().unwrap().params.air_release_decay = false;
    let mut avoid = crate::steering::AvoidState::default();
    let mut low = pos[2];
    let mut crossed = false;
    let along = (Vec3::from(target) - Vec3::from(pos))
        .truncate()
        .normalize();
    for i in 0..150 {
        let feet = phys.player.as_ref().unwrap().feet;
        let delta = (Vec3::from(target) - Vec3::from(feet)).truncate();
        // Advance the route when the XY waypoint is reached. Turning back
        // toward an already crossed lip in midair is not forward traversal.
        crossed |= delta.length() < 12. || delta.dot(along) <= 0.;
        if crossed && phys.player.as_ref().unwrap().grounded {
            eprintln!("start={pos:?} run={run} min_z={low} end={feet:?}");
            break;
        }
        let dir = if crossed { along } else { delta.normalize() };
        let mut hd = dir.x.atan2(dir.y);
        let mut mi = nvf_play::player::MoveIntent {
            forward: 1.,
            ..default()
        };
        if i >= 20 {
            crate::pilot::steer_pilot_walk_with_context(
                Hybrid,
                feet,
                dir.into(),
                target,
                phys,
                &[],
                &[],
                &mut avoid,
                1. / 60.,
                &None,
                0.,
                &mut mi,
                &mut hd,
            );
            crate::pilot::constrain_route_intent(phys, feet, hd, &mut mi, Some(target), &[]);
            low = low.min(feet[2]);
            if i == 20 {
                assert!(!mi.jump, "unexpected launch at {feet:?}");
            }
            assert!(feet[2] >= pos[2] - 16., "lost footing {feet:?} at {run}");
        } else {
            mi.forward = 0.;
        }
        let v =
            nvf_play::player::velocity(&mi, hd, nvf_play::player::MoveSpeeds { walk: 86.8, run });
        phys.world.move_character(
            phys.player.as_mut().unwrap(),
            fnv_phys::CharacterInput {
                velocity: v,
                jump: mi.jump,
                view: Some([hd.sin(), hd.cos()]),
                ..default()
            },
        );
        phys.world.step();
    }
    phys.player.as_ref().unwrap().feet
}

#[test]
fn t141a_ledge_or_broken_span() {
    for (base, offset, bridge, wall) in [
        (701, -42., true, false),
        (812, 42., true, false),
        (934, -42., false, false),
        (1076, 42., true, true),
    ] {
        let mut phys = PhysState::default();
        phys.world =
            nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(default()));
        phys.reset(nvf_play::phys::cells::Space::Interior(base));
        phys.world.oblivion_materials = true;
        phys.world
            .add_static_box(base + 1, [100., -120., 36.], [100., 60., 4.]);
        phys.world
            .add_static_box(base + 2, [100., 372., 36.], [100., 300., 4.]);
        if bridge {
            phys.world
                .add_static_box(base + 3, [100. + offset, 6., 36.], [26., 66., 4.]);
        }
        if wall {
            phys.world
                .add_static_box(base + 4, [100., 6., 120.], [140., 6., 90.]);
        }
        phys.world.update_queries();
        let end = walk(&mut phys, [100., -92., 40.7], [100., 110., 40.], 344.);
        if bridge && !wall {
            assert!(end[1] > 96., "{base}: {end:?}");
        } else {
            assert!(end[1] < 0., "{base}: {end:?}");
        }
    }
}
