use super::*;
use nvf_play::phys::PhysState;
#[test]
fn t128_installed() {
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
    let mut sim = nvf_play::sim::SimState::new_with_mod_roots(lo, schema, index, &[]);
    use crate::nav::OblivionNavMode::Hybrid;
    use fnv_sim::FormId;
    use nvf_play::phys::cells::PhysCell;
    let mut sc = nvf_play::script::ScriptState::over_plugins(plugins);
    let player = FormId::PLAYER_REF;
    let item = FormId(0x4e940);

    for id in [FormId(0x71559), FormId(0x9403c)] {
        let before = sim.world.item_count(player, item).unwrap();
        nvf_play::script::activate_by_hand(Some(&mut sc), &mut sim, id.0).unwrap();
        let g = &mut sc.rt.as_mut().unwrap().game;
        assert!(g.oblivion_world.flora[&id].harvested);
        assert!(!sim.world.present_or(id, true));
        assert_eq!(sim.world.item_count(player, item).unwrap(), before + 1);
        assert_eq!(g.quest_state(g.data.edids["ms39"]).stage(), 10);
    }
    // Reproduce the post-pickup scene before constructing collision.
    sim.world.set_enabled(FormId(0xca102), false).unwrap();
    let mut failures = 0;
    for (cell, world, pos, target) in [
        (
            822451u32,
            0,
            [539.2064, 38.714867, -95.29999],
            [-176., 12., -96.],
        ),
        (
            0,
            180487,
            [36362.215, 49887.098, 3172.7002],
            [37222.6, 48589., 3216.7],
        ),
        (91716, 0, [-3208., 2135., -475.], [-3233., 1989., -456.]),
        (0, 60, [101828., -22636., 344.], [101922., -22352., 340.]),
        (0, 60, [101871., -22665., 334.], [101922., -22352., 340.]),
    ] {
        let mut phys = PhysState::default();
        phys.world =
            nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(default()));
        let play = nvf_play::PlayData {
            lo,
            schema,
            index,
            world,
            interior: (world == 0).then_some(cell),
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
        if world == 0 {
            phys.reset(nvf_play::phys::cells::Space::Interior(cell));
            phys.load(&ctx, PhysCell::Interior(cell));
        } else {
            phys.set_world(&play, world);
            let (x, y) = fnv_world::cell_of(pos[0], pos[1]);
            for (x, y) in nvf_play::phys::cells::wanted((x, y)) {
                phys.load(&ctx, PhysCell::Exterior(x, y));
            }
        }
        phys.world.update_queries();
        phys.player = Some(phys.world.add_character(0, default(), pos));

        phys.world.oblivion_materials = true;
        {
            let p = &mut phys.player.as_mut().unwrap().params;
            p.air_release_decay = false;
            p.air_move_base = sim
                .world
                .setting_f32(nvf_play::player::JUMP_MOVE_BASE_SETTING)
                .unwrap_or(p.air_move_base);
            p.air_move_mult = sim
                .world
                .setting_f32(nvf_play::player::JUMP_MOVE_MULT_SETTING)
                .unwrap_or(p.air_move_mult);
        }

        let dir = (Vec3::from(target) - Vec3::from(pos))
            .truncate()
            .normalize_or_zero();
        for jump in [false, true] {
            phys.world
                .place_character(phys.player.as_mut().unwrap(), pos);
            let mut avoid = crate::steering::AvoidState::default();
            let mut high = pos[2];
            for i in 0..100 {
                let mut hd = dir.x.atan2(dir.y);
                let feet = phys.player.as_ref().unwrap().feet;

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
                        &mut phys,
                        &[],
                        &[],
                        &mut avoid,
                        1. / 60.,
                        &None,
                        0.,
                        &mut mi,
                        &mut hd,
                    );
                    if jump && i == 20 {
                        mi.jump = true;
                    }
                    crate::pilot::constrain_route_intent(
                        &mut phys,
                        feet,
                        hd,
                        &mut mi,
                        Some(target),
                        &[],
                    );
                } else {
                    mi.forward = 0.;
                }
                let v = nvf_play::player::velocity(
                    &mi,
                    hd,
                    nvf_play::player::MoveSpeeds {
                        walk: 86.8,
                        run: 344.,
                    },
                );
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
                high = high.max(feet[2]);
            }
            let final_pos = phys.player.as_ref().unwrap().feet;

            let xy = (Vec3::from(final_pos) - Vec3::from(pos))
                .truncate()
                .length();
            eprintln!("POS {pos:?} {jump} peak {high} end {final_pos:?} xy {xy}");
            if xy <= 16. {
                failures += 1;
            }
        }
    }
    assert_eq!(failures, 0);
}

#[test]
fn t128_no_departure_over_void_or_through_barrier() {
    for base in [330u32, 0x0300_0310] {
        let mut phys = PhysState::default();
        phys.world =
            nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(default()));
        phys.reset(nvf_play::phys::cells::Space::Interior(base));
        let pos = [0., 0., 0.7];
        let mut ch = phys.world.add_character(0, default(), pos);
        ch.grounded = true;
        phys.player = Some(ch);
        let check = |phys: &mut PhysState| {
            let mut mi = nvf_play::player::MoveIntent::default();
            super::recover_departure(phys, 0., &mut mi, [0., 128., 0.], &[]);
            assert_eq!(phys.player.as_ref().unwrap().feet, pos);
            mi.forward
        };
        phys.world
            .add_static_box(base + 1, [0., -96., -4.], [140., 100., 4.]);
        phys.world.update_queries();
        assert_eq!(check(&mut phys), 0.);
        phys.world
            .add_static_box(base + 2, [0., 120., -4.], [140., 120., 4.]);
        phys.world
            .add_static_box(base + 3, [0., 26., 100.], [160., 3., 120.]);
        phys.world.update_queries();
        assert_eq!(check(&mut phys), 0.);
        assert!(phys.world.remove_ref(base + 3));
        phys.world.update_queries();
        assert!(check(&mut phys) > 0.);
    }
}
